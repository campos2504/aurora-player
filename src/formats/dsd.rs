//! DSD (Direct Stream Digital, 1 bit): leitura de DSF e DFF/DSDIFF e conversão para PCM.
//!
//! A conversão é um FIR passa-baixa dizimador (sinc janelado, Blackman) aplicado direto
//! ao fluxo de 1 bit. Como cada bit vale ±1, a contribuição de um byte inteiro (8 bits)
//! na posição `k` da janela é pré-calculada numa tabela de 256 entradas: cada amostra PCM
//! custa só `taps / 8` consultas e somas (a mesma ideia do dsd2pcm usado no foobar/sox).
//!
//! Saída: DSD64 (2,8224 MHz) ÷ 32 → 88,2 kHz; DSD128 ÷ 64 e DSD256 ÷ 128 também dão
//! 88,2 kHz (famílias de 48 kHz dão 96 kHz). Ganho unitário: modulação total (±1) vira
//! ±1,0 em PCM, então o "0 dB" do SACD (50% de modulação) fica em −6 dBFS — a convenção
//! usual, que deixa folga para os picos do DSD sem saturar.
//!
//! Limitações: DST (DFF comprimido) não é suportado; não há saída DSD nativa nem DoP.

use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZero;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use rodio::source::SeekError;
use rodio::{ChannelCount, SampleRate, Source};

use crate::library::Track;

/// Taxa do DSD64 (64 × 44,1 kHz).
pub const DSD64_RATE: u32 = 2_822_400;
/// Ganho aplicado à saída (veja o comentário do módulo).
const GAIN: f32 = 1.0;
/// Frequência de corte do passa-baixa. Com a janela usada, a banda passante vai até ~22 kHz
/// e a rejeição (≈ −74 dB) começa por volta de 38 kHz, antes do ruído do DSD subir.
const CUTOFF_HZ: f64 = 30_000.0;
/// Tamanho da janela do filtro, em períodos da saída (32 → 1024 coeficientes no DSD64).
const SPAN_OUTPUT_PERIODS: usize = 32;
/// Bytes lidos por canal a cada vez (DSD64: ~23 ms de áudio). Pedaços pequenos mantêm
/// curto o trabalho feito dentro de uma única chamada da thread de áudio.
const CHUNK_BYTES: u64 = 8192;
/// Padrão de silêncio do DSD (bits equilibrados).
const SILENCE: u8 = 0x69;

pub fn is_dsd(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dsf") || e.eq_ignore_ascii_case("dff"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Dsf,
    Dff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DsdInfo {
    pub container: Container,
    pub channels: u16,
    /// Taxa do fluxo de 1 bit, em Hz (2 822 400 no DSD64).
    pub rate: u32,
    /// Início dos dados de áudio no arquivo.
    pub data_offset: u64,
    /// Bytes válidos de áudio por canal.
    pub bytes_per_channel: u64,
    /// Amostras de 1 bit por canal.
    pub samples: u64,
    /// DSF guarda o bit mais antigo no bit menos significativo; DFF, no mais significativo.
    pub lsb_first: bool,
    /// DSF: bytes por canal em cada bloco intercalado (4096). DFF: 1 (bytes intercalados).
    pub block_size: u32,
    /// Onde começa a tag ID3v2, se houver.
    pub metadata_offset: Option<u64>,
}

impl DsdInfo {
    pub fn duration(&self) -> Duration {
        Duration::from_nanos((self.samples as u128 * 1_000_000_000 / self.rate.max(1) as u128) as u64)
    }

    /// 64, 128, 256…
    pub fn multiple(&self) -> u32 {
        if self.rate.is_multiple_of(44_100) { self.rate / 44_100 } else { self.rate / 48_000 }
    }

    /// "DSD64", "DSD128"…
    pub fn label(&self) -> String {
        format!("DSD{}", self.multiple())
    }
}

/// Rótulo do DSD a partir da taxa (para o selo de qualidade).
pub fn rate_label(rate: u32) -> String {
    let multiple = if rate.is_multiple_of(44_100) { rate / 44_100 } else { rate / 48_000 };
    format!("DSD{multiple} · {:.1} MHz", rate as f64 / 1_000_000.0)
}

fn read_bytes<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn le_u32(r: &mut impl Read) -> io::Result<u32> {
    read_bytes::<4>(r).map(u32::from_le_bytes)
}

fn le_u64(r: &mut impl Read) -> io::Result<u64> {
    read_bytes::<8>(r).map(u64::from_le_bytes)
}

fn be_u64(r: &mut impl Read) -> io::Result<u64> {
    read_bytes::<8>(r).map(u64::from_be_bytes)
}

/// Lê o cabeçalho de um DSF ou DFF (detectado pela assinatura).
pub fn probe<R: Read + Seek>(r: &mut R) -> Result<DsdInfo> {
    r.seek(SeekFrom::Start(0))?;
    let magic = read_bytes::<4>(r)?;
    let info = match &magic {
        b"DSD " => probe_dsf(r)?,
        b"FRM8" => probe_dff(r)?,
        _ => bail!("não é um arquivo DSD"),
    };
    if info.channels == 0 || info.channels > 8 {
        bail!("DSD com {} canais não suportado", info.channels);
    }
    if info.rate < DSD64_RATE / 2 {
        bail!("taxa DSD inválida: {} Hz", info.rate);
    }
    Ok(info)
}

pub fn probe_path(path: &Path) -> Option<DsdInfo> {
    let mut file = std::fs::File::open(path).ok()?;
    probe(&mut file).map_err(|e| log::debug!("DSD {}: {e}", path.display())).ok()
}

fn probe_dsf<R: Read + Seek>(r: &mut R) -> Result<DsdInfo> {
    let dsd_size = le_u64(r)?;
    let _file_size = le_u64(r)?;
    let metadata = le_u64(r)?;
    r.seek(SeekFrom::Start(dsd_size))?;
    if &read_bytes::<4>(r)? != b"fmt " {
        bail!("DSF sem bloco fmt");
    }
    let fmt_size = le_u64(r)?;
    let _version = le_u32(r)?;
    let format_id = le_u32(r)?;
    if format_id != 0 {
        bail!("DSF com formato {format_id} não suportado");
    }
    let _channel_type = le_u32(r)?;
    let channels = le_u32(r)?;
    let rate = le_u32(r)?;
    let bits = le_u32(r)?;
    let samples = le_u64(r)?;
    let block_size = le_u32(r)?;
    if block_size == 0 || block_size > 1 << 20 {
        bail!("DSF com bloco inválido ({block_size})");
    }
    let lsb_first = match bits {
        1 => true,
        8 => false,
        _ => bail!("DSF com {bits} bits por amostra não suportado"),
    };
    r.seek(SeekFrom::Start(dsd_size + fmt_size))?;
    if &read_bytes::<4>(r)? != b"data" {
        bail!("DSF sem bloco data");
    }
    let data_size = le_u64(r)?;
    let data_offset = dsd_size + fmt_size + 12;
    let channels = u16::try_from(channels).map_err(|_| anyhow!("canais demais"))?;
    let capacity = data_size.saturating_sub(12) / channels.max(1) as u64;
    let bytes_per_channel = (samples / 8).min(capacity);
    Ok(DsdInfo {
        container: Container::Dsf,
        channels,
        rate,
        data_offset,
        bytes_per_channel,
        samples: samples.min(bytes_per_channel * 8),
        lsb_first,
        block_size,
        metadata_offset: (metadata > 0).then_some(metadata),
    })
}

fn probe_dff<R: Read + Seek>(r: &mut R) -> Result<DsdInfo> {
    let form_size = be_u64(r)?;
    if &read_bytes::<4>(r)? != b"DSD " {
        bail!("DFF sem forma DSD");
    }
    let form_end = 12 + form_size;
    let (mut rate, mut channels, mut data) = (None, None, None);
    let mut metadata = None;
    let mut pos = 16u64;
    while pos + 12 <= form_end {
        r.seek(SeekFrom::Start(pos))?;
        let Ok(id) = read_bytes::<4>(r) else { break };
        let size = be_u64(r)?;
        let body = pos + 12;
        match &id {
            b"PROP" => {
                if &read_bytes::<4>(r)? != b"SND " {
                    bail!("DFF com PROP desconhecido");
                }
                let prop_end = body + size;
                let mut sub = body + 4;
                while sub + 12 <= prop_end {
                    r.seek(SeekFrom::Start(sub))?;
                    let sid = read_bytes::<4>(r)?;
                    let ssize = be_u64(r)?;
                    match &sid {
                        b"FS  " => rate = Some(read_bytes::<4>(r).map(u32::from_be_bytes)?),
                        b"CHNL" => channels = Some(read_bytes::<2>(r).map(u16::from_be_bytes)?),
                        b"CMPR" => {
                            let kind = read_bytes::<4>(r)?;
                            if &kind != b"DSD " {
                                bail!(
                                    "DFF comprimido ({}) não suportado",
                                    String::from_utf8_lossy(&kind).trim()
                                );
                            }
                        }
                        _ => {}
                    }
                    sub += 12 + ssize + (ssize & 1);
                }
            }
            b"DSD " => data = Some((body, size)),
            b"DST " => bail!("DFF comprimido (DST) não suportado"),
            b"ID3 " => metadata = Some(body),
            _ => {}
        }
        pos = body + size + (size & 1);
    }
    let rate = rate.ok_or_else(|| anyhow!("DFF sem taxa (FS)"))?;
    let channels = channels.ok_or_else(|| anyhow!("DFF sem canais (CHNL)"))?;
    let (data_offset, data_size) = data.ok_or_else(|| anyhow!("DFF sem dados DSD"))?;
    let bytes_per_channel = data_size / channels.max(1) as u64;
    Ok(DsdInfo {
        container: Container::Dff,
        channels,
        rate,
        data_offset,
        bytes_per_channel,
        samples: bytes_per_channel * 8,
        lsb_first: false,
        block_size: 1,
        metadata_offset: metadata,
    })
}

/// Completa os dados técnicos de uma faixa DSD (as tags vêm do lofty).
pub fn fill_track(path: &Path, track: &mut Track) {
    let Some(info) = probe_path(path) else { return };
    track.sample_rate = Some(info.rate);
    track.bit_depth = Some(1);
    track.channels = u8::try_from(info.channels).ok();
    track.bitrate = None;
    track.duration_ms = info.duration().as_millis() as u64;
}

// ───────────────────────────── filtro ─────────────────────────────

/// Tabelas do FIR: `tables[k][byte]` = soma dos 8 coeficientes da posição `k` com o sinal
/// de cada bit do byte (bit mais significativo = mais antigo). O filtro é simétrico, então
/// a posição `len − 1 − k` usa a mesma tabela com o byte espelhado: guardamos só metade
/// (no DSD256 são 256 KB em vez de 512 KB, o que cabe melhor no cache).
struct Filter {
    tables: Vec<[f32; 256]>,
    len_bytes: usize,
}

impl Filter {
    fn design(rate: u32, step_bytes: usize) -> Filter {
        let len_bytes = step_bytes * SPAN_OUTPUT_PERIODS;
        let taps = len_bytes * 8;
        let fc = CUTOFF_HZ / rate as f64;
        let center = (taps - 1) as f64 / 2.0;
        let mut h: Vec<f64> = (0..taps)
            .map(|n| {
                let x = n as f64 - center;
                let sinc = if x == 0.0 {
                    2.0 * fc
                } else {
                    (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
                };
                let w = 2.0 * std::f64::consts::PI * n as f64 / (taps - 1) as f64;
                let blackman = 0.42 - 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                sinc * blackman
            })
            .collect();
        let sum: f64 = h.iter().sum();
        for c in &mut h {
            *c /= sum;
        }
        let tables = (0..len_bytes / 2)
            .map(|k| {
                let mut t = [0f32; 256];
                for (byte, slot) in t.iter_mut().enumerate() {
                    let mut acc = 0.0;
                    for bit in 0..8 {
                        let one = (byte >> (7 - bit)) & 1 == 1;
                        let c = h[k * 8 + bit];
                        acc += if one { c } else { -c };
                    }
                    *slot = (acc * GAIN as f64) as f32;
                }
                t
            })
            .collect();
        Filter { tables, len_bytes }
    }

    /// Filtro compartilhado por todas as faixas com a mesma taxa.
    fn shared(rate: u32, step_bytes: usize) -> Arc<Filter> {
        type Cache = Mutex<Vec<(u32, Arc<Filter>)>>;
        static CACHE: OnceLock<Cache> = OnceLock::new();
        let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, f)) = cache.iter().find(|(r, _)| *r == rate) {
            return f.clone();
        }
        let f = Arc::new(Filter::design(rate, step_bytes));
        cache.push((rate, f.clone()));
        f
    }

    fn len_bytes(&self) -> usize {
        self.len_bytes
    }

    /// Uma amostra PCM a partir de `len_bytes` bytes consecutivos de um canal.
    #[inline]
    fn apply(&self, window: &[u8]) -> f32 {
        let rev = bit_reverse_table();
        let half = self.tables.len();
        let (old, new) = window.split_at(half);
        let mut acc = [0f32; 4];
        // `new` é percorrido de trás para frente: b[3] é o último byte da janela (k = 0).
        let tables = self.tables.as_chunks::<4>().0.iter();
        for ((t, a), b) in tables.zip(old.as_chunks::<4>().0).zip(new.as_rchunks::<4>().1.iter().rev()) {
            acc[0] += t[0][a[0] as usize] + t[0][rev[b[3] as usize] as usize];
            acc[1] += t[1][a[1] as usize] + t[1][rev[b[2] as usize] as usize];
            acc[2] += t[2][a[2] as usize] + t[2][rev[b[1] as usize] as usize];
            acc[3] += t[3][a[3] as usize] + t[3][rev[b[0] as usize] as usize];
        }
        (acc[0] + acc[1]) + (acc[2] + acc[3])
    }
}

fn bit_reverse_table() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| (i as u8).reverse_bits()))
}

// ───────────────────────────── decodificador ─────────────────────────────

/// Fonte rodio que lê DSD e entrega PCM f32 intercalado.
pub struct DsdSource<R> {
    reader: R,
    info: DsdInfo,
    filter: Arc<Filter>,
    /// Bytes de DSD por canal consumidos a cada quadro de saída.
    step: usize,
    out_rate: u32,
    /// Por canal: histórico do filtro seguido dos bytes ainda não processados (MSB = mais antigo).
    history: Vec<Vec<u8>>,
    raw: Vec<u8>,
    /// Próximo byte (por canal) a ler do arquivo.
    next_byte: u64,
    out: Vec<f32>,
    out_pos: usize,
}

impl<R: Read + Seek> DsdSource<R> {
    pub fn new(mut reader: R) -> Result<Self> {
        let info = probe(&mut reader)?;
        let multiple = ((info.rate as f64 / DSD64_RATE as f64).round() as usize).max(1);
        let step = 4 * multiple;
        if !(info.rate as usize).is_multiple_of(8 * step) {
            bail!("taxa DSD não suportada: {} Hz", info.rate);
        }
        let out_rate = info.rate / (8 * step) as u32;
        let filter = Filter::shared(info.rate, step);
        let mut source = DsdSource {
            reader,
            history: vec![Vec::new(); info.channels as usize],
            info,
            filter,
            step,
            out_rate,
            raw: Vec::new(),
            next_byte: 0,
            out: Vec::new(),
            out_pos: 0,
        };
        source.reset_history();
        Ok(source)
    }

    pub fn info(&self) -> &DsdInfo {
        &self.info
    }

    fn reset_history(&mut self) {
        let keep = self.filter.len_bytes() - self.step;
        for h in &mut self.history {
            h.clear();
            h.resize(keep, SILENCE);
        }
    }

    /// Lê o próximo pedaço do arquivo para o histórico de cada canal. `false` no fim.
    fn read_chunk(&mut self) -> io::Result<bool> {
        let total = self.info.bytes_per_channel;
        if self.next_byte >= total {
            return Ok(false);
        }
        let ch = self.info.channels as usize;
        let bs = self.info.block_size as u64;
        let (start, per_channel) = if self.info.container == Container::Dsf {
            // Blocos de `bs` bytes por canal, um canal depois do outro.
            let block = self.next_byte / bs;
            let blocks = (total.div_ceil(bs) - block).min((CHUNK_BYTES / bs).max(1));
            (self.info.data_offset + block * bs * ch as u64, blocks * bs)
        } else {
            let n = (total - self.next_byte).min(CHUNK_BYTES);
            (self.info.data_offset + self.next_byte * ch as u64, n)
        };
        self.raw.resize(per_channel as usize * ch, 0);
        self.reader.seek(SeekFrom::Start(start))?;
        let got = read_full(&mut self.reader, &mut self.raw)?;
        self.raw[got..].fill(SILENCE);

        let rev = self.info.lsb_first.then(bit_reverse_table);
        let fix = |b: u8| rev.map_or(b, |t| t[b as usize]);
        if self.info.container == Container::Dsf {
            let first_block = self.next_byte / bs;
            let blocks = per_channel / bs;
            for g in 0..blocks {
                let block_start = (first_block + g) * bs;
                let from = self.next_byte.saturating_sub(block_start).min(bs) as usize;
                let to = (total - block_start).min(bs) as usize;
                for (c, h) in self.history.iter_mut().enumerate() {
                    let base = ((g as usize * ch) + c) * bs as usize;
                    h.extend(self.raw[base + from..base + to].iter().map(|&b| fix(b)));
                }
            }
            self.next_byte = ((first_block + blocks) * bs).min(total);
        } else {
            for (c, h) in self.history.iter_mut().enumerate() {
                h.extend(self.raw.iter().skip(c).step_by(ch).map(|&b| fix(b)));
            }
            self.next_byte += per_channel;
        }
        Ok(got > 0)
    }

    /// Converte o que houver de DSD acumulado em PCM. `false` quando não há mais nada.
    fn refill(&mut self) -> bool {
        self.out.clear();
        self.out_pos = 0;
        let ch = self.info.channels as usize;
        let len = self.filter.len_bytes();
        let keep = len - self.step;
        loop {
            match self.read_chunk() {
                Ok(true) => {}
                Ok(false) => return false,
                Err(err) => {
                    log::warn!("erro lendo DSD: {err}");
                    self.next_byte = self.info.bytes_per_channel;
                    return false;
                }
            }
            let available = self.history[0].len().saturating_sub(keep);
            let frames = available / self.step;
            if frames == 0 {
                continue;
            }
            self.out.resize(frames * ch, 0.0);
            for (c, h) in self.history.iter().enumerate() {
                for f in 0..frames {
                    let at = f * self.step;
                    self.out[f * ch + c] = self.filter.apply(&h[at..at + len]);
                }
            }
            for h in &mut self.history {
                h.drain(..frames * self.step);
            }
            return true;
        }
    }

    fn total_frames(&self) -> u64 {
        self.info.bytes_per_channel / self.step as u64
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

impl<R: Read + Seek> Iterator for DsdSource<R> {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.out_pos >= self.out.len() && !self.refill() {
            return None;
        }
        let s = self.out[self.out_pos];
        self.out_pos += 1;
        Some(s)
    }
}

impl<R: Read + Seek> Source for DsdSource<R> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        NonZero::new(self.info.channels).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> SampleRate {
        NonZero::new(self.out_rate).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(self.info.duration())
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let ch = self.info.channels as usize;
        // Mantém o canal corrente, como o decodificador do rodio.
        let phase = self.out_pos % ch;
        let frame = super::segment::frame_at(pos, self.out_rate).min(self.total_frames());
        self.next_byte = frame * self.step as u64;
        self.reset_history();
        self.out.clear();
        self.out_pos = 0;
        if self.refill() {
            self.out_pos = phase.min(self.out.len());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Modulador sigma-delta de 2ª ordem: devolve bits (true = +1) a `rate` Hz.
    fn modulate(rate: u32, secs: f64, freq: f64, amp: f64) -> Vec<bool> {
        let n = (rate as f64 * secs) as usize;
        let (mut i1, mut i2, mut y) = (0.0f64, 0.0f64, 0.0f64);
        (0..n)
            .map(|i| {
                let x = amp * (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin();
                i1 += x - y;
                i2 += i1 - y;
                y = if i2 >= 0.0 { 1.0 } else { -1.0 };
                y > 0.0
            })
            .collect()
    }

    fn pack(bits: &[bool], lsb_first: bool) -> Vec<u8> {
        bits.chunks(8)
            .map(|c| {
                let mut b = 0u8;
                for (i, &bit) in c.iter().enumerate() {
                    if bit {
                        b |= if lsb_first { 1 << i } else { 0x80 >> i };
                    }
                }
                b
            })
            .collect()
    }

    /// DSF com os canais dados (bits por canal), blocos de 4096 bytes e uma "tag" no fim.
    fn make_dsf(rate: u32, channels: &[Vec<bool>]) -> Vec<u8> {
        let bs = 4096usize;
        let samples = channels[0].len() as u64;
        let packed: Vec<Vec<u8>> = channels.iter().map(|c| pack(c, true)).collect();
        let blocks = packed[0].len().div_ceil(bs);
        let mut data = Vec::new();
        for b in 0..blocks {
            for p in &packed {
                let mut block = p[(b * bs).min(p.len())..((b + 1) * bs).min(p.len())].to_vec();
                block.resize(bs, 0);
                data.extend(block);
            }
        }
        let mut f = Vec::new();
        let data_chunk = 12 + data.len() as u64;
        let total = 28 + 52 + data_chunk + 10;
        f.extend(b"DSD ");
        f.extend(28u64.to_le_bytes());
        f.extend(total.to_le_bytes());
        f.extend((28 + 52 + data_chunk).to_le_bytes());
        f.extend(b"fmt ");
        f.extend(52u64.to_le_bytes());
        for v in [1u32, 0, 2, channels.len() as u32, rate, 1] {
            f.extend(v.to_le_bytes());
        }
        f.extend(samples.to_le_bytes());
        f.extend((bs as u32).to_le_bytes());
        f.extend(0u32.to_le_bytes());
        f.extend(b"data");
        f.extend(data_chunk.to_le_bytes());
        f.extend(data);
        f.extend(b"ID3\x04\0\0\0\0\0\0");
        f
    }

    fn make_dff(rate: u32, channels: &[Vec<bool>], compression: &[u8; 4]) -> Vec<u8> {
        let packed: Vec<Vec<u8>> = channels.iter().map(|c| pack(c, false)).collect();
        let mut data = Vec::new();
        for i in 0..packed[0].len() {
            for p in &packed {
                data.push(p[i]);
            }
        }
        let chunk = |id: &[u8; 4], body: &[u8]| {
            let mut c = id.to_vec();
            c.extend((body.len() as u64).to_be_bytes());
            c.extend(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let mut chnl = (channels.len() as u16).to_be_bytes().to_vec();
        for i in 0..channels.len() {
            chnl.extend(if i == 0 { b"SLFT" } else { b"SRGT" });
        }
        let mut cmpr = compression.to_vec();
        cmpr.extend([14u8]);
        cmpr.extend(b"not compressed");
        let mut prop = b"SND ".to_vec();
        prop.extend(chunk(b"FS  ", &rate.to_be_bytes()));
        prop.extend(chunk(b"CHNL", &chnl));
        prop.extend(chunk(b"CMPR", &cmpr));
        let mut form = b"DSD ".to_vec();
        form.extend(chunk(b"FVER", &0x0105_0000u32.to_be_bytes()));
        form.extend(chunk(b"PROP", &prop));
        form.extend(chunk(b"DSD ", &data));
        form.extend(chunk(b"ID3 ", b"ID3\x04\0\0\0\0\0\0"));
        chunk(b"FRM8", &form)
    }

    /// Amplitude e fase (relativas a uma senoide em `freq`) por correlação.
    fn fit(samples: &[f32], rate: u32, freq: f64) -> (f64, f64) {
        let (mut s, mut c) = (0.0, 0.0);
        for (i, &x) in samples.iter().enumerate() {
            let w = 2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64;
            s += x as f64 * w.sin();
            c += x as f64 * w.cos();
        }
        let n = samples.len() as f64;
        let (a, b) = (2.0 * s / n, 2.0 * c / n);
        let amp = (a * a + b * b).sqrt();
        let residual: f64 = samples
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let w = 2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64;
                let e = x as f64 - (a * w.sin() + b * w.cos());
                e * e
            })
            .sum::<f64>()
            / n;
        (amp, residual.sqrt())
    }

    #[test]
    fn parses_dsf_header() {
        let bits = vec![vec![true; 8 * 5000], vec![false; 8 * 5000]];
        let file = make_dsf(DSD64_RATE, &bits);
        let info = probe(&mut Cursor::new(&file)).unwrap();
        assert_eq!(info.container, Container::Dsf);
        assert_eq!(info.channels, 2);
        assert_eq!(info.rate, DSD64_RATE);
        assert_eq!(info.samples, 8 * 5000);
        assert_eq!(info.bytes_per_channel, 5000);
        assert_eq!(info.block_size, 4096);
        assert_eq!(info.data_offset, 28 + 52 + 12);
        assert!(info.lsb_first);
        assert_eq!(info.label(), "DSD64");
        assert_eq!(info.metadata_offset, Some((28 + 52 + 12 + 2 * 2 * 4096) as u64));
        assert_eq!(&file[info.metadata_offset.unwrap() as usize..][..3], b"ID3");
    }

    #[test]
    fn parses_dff_header_and_rejects_dst() {
        let bits = vec![vec![true; 8 * 3001]; 2];
        let file = make_dff(DSD64_RATE * 2, &bits, b"DSD ");
        let info = probe(&mut Cursor::new(&file)).unwrap();
        assert_eq!(info.container, Container::Dff);
        assert_eq!(info.channels, 2);
        assert_eq!(info.rate, DSD64_RATE * 2);
        assert_eq!(info.bytes_per_channel, 3001);
        assert!(!info.lsb_first);
        assert_eq!(info.label(), "DSD128");
        assert_eq!(&file[info.metadata_offset.unwrap() as usize..][..3], b"ID3");
        assert_eq!(rate_label(info.rate), "DSD128 · 5.6 MHz");

        let dst = make_dff(DSD64_RATE, &bits, b"DST ");
        let err = probe(&mut Cursor::new(&dst)).unwrap_err().to_string();
        assert!(err.contains("DST"), "{err}");
        assert!(probe(&mut Cursor::new(b"RIFF\0\0\0\0WAVE".to_vec())).is_err());
    }

    #[test]
    fn converts_sigma_delta_sine_to_pcm() {
        // 1 kHz a −6 dB (metade da modulação) no canal esquerdo; 3 kHz mais baixo no direito.
        let left = modulate(DSD64_RATE, 0.6, 1000.0, 0.5);
        let right = modulate(DSD64_RATE, 0.6, 3000.0, 0.25);
        for file in [make_dsf(DSD64_RATE, &[left.clone(), right.clone()]), make_dff(DSD64_RATE, &[left, right], b"DSD ")]
        {
            let src = DsdSource::new(Cursor::new(file)).unwrap();
            assert_eq!(src.sample_rate().get(), 88_200);
            assert_eq!(src.channels().get(), 2);
            let pcm: Vec<f32> = src.collect();
            assert_eq!(pcm.len(), 2 * (0.6 * 88_200.0) as usize);
            // Meio segundo exato (500 períodos de 1 kHz), depois de o filtro estabilizar.
            let skip = 4410;
            let l: Vec<f32> = pcm.iter().step_by(2).skip(skip).take(44_100).copied().collect();
            let r: Vec<f32> = pcm.iter().skip(1).step_by(2).skip(skip).take(44_100).copied().collect();
            let (amp_l, noise_l) = fit(&l, 88_200, 1000.0);
            let (amp_r, noise_r) = fit(&r, 88_200, 3000.0);
            assert!((amp_l - 0.5 * GAIN as f64).abs() < 0.01, "amplitude esquerda {amp_l}");
            assert!((amp_r - 0.25 * GAIN as f64).abs() < 0.01, "amplitude direita {amp_r}");
            // Ruído residual (dentro de 30 kHz) bem abaixo do sinal: SNR > 40 dB.
            assert!(noise_l < 0.005 && noise_r < 0.005, "ruído {noise_l} {noise_r}");
            // A outra frequência não vaza entre canais.
            assert!(fit(&l, 88_200, 3000.0).0 < 0.002);
        }
    }

    #[test]
    fn seeks_to_block_and_keeps_signal() {
        let left = modulate(DSD64_RATE, 1.0, 1000.0, 0.5);
        let right = modulate(DSD64_RATE, 1.0, 2500.0, 0.3);
        let file = make_dsf(DSD64_RATE, &[left, right]);
        let full: Vec<f32> = DsdSource::new(Cursor::new(file.clone())).unwrap().collect();
        let mut src = DsdSource::new(Cursor::new(file)).unwrap();
        assert_eq!(src.total_duration(), Some(Duration::from_secs(1)));
        // 700 ms cai no meio de um bloco de 4096 bytes do DSF.
        src.try_seek(Duration::from_millis(700)).unwrap();
        let seeked: Vec<f32> = src.collect();
        let at = 2 * 61_740;
        assert_eq!(seeked.len(), full.len() - at);
        // Depois de a janela do filtro se encher de dados reais (32 quadros), é idêntico.
        let warm = 2 * 40;
        for (i, (a, b)) in seeked[warm..].iter().zip(&full[at + warm..]).enumerate() {
            assert!((a - b).abs() < 1e-5, "amostra {i}: {a} vs {b}");
        }
        // E o canal continua alinhado (esquerdo = 1 kHz).
        let l: Vec<f32> = seeked.iter().step_by(2).skip(100).take(8820).copied().collect();
        assert!((fit(&l, 88_200, 1000.0).0 - 0.5).abs() < 0.02);
    }

    /// `cargo test --release --lib dsd_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dsd_speed() {
        for multiple in [1u32, 2, 4] {
            let rate = DSD64_RATE * multiple;
            let secs = 20.0;
            let mut state = 0x1234_5678u32;
            let bytes = (rate as f64 * secs / 8.0) as usize;
            let mut channel = || {
                (0..bytes * 8)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 17;
                        state ^= state << 5;
                        state & 1 == 1
                    })
                    .collect::<Vec<bool>>()
            };
            let file = make_dsf(rate, &[channel(), channel()]);
            let start = std::time::Instant::now();
            let src = DsdSource::new(Cursor::new(file)).unwrap();
            let n = src.count();
            let elapsed = start.elapsed().as_secs_f64();
            println!("DSD{}: {secs} s em {:.3} s → {:.0}× tempo real ({n} amostras)", 64 * multiple, elapsed, secs / elapsed);
            // Sem otimização (debug) o código do próprio crate fica ~20× mais lento.
            if multiple == 1 && !cfg!(debug_assertions) {
                assert!(secs / elapsed > 20.0);
            }
        }
    }
}

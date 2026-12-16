//! Velocidade de reprodução sem mudar o tom (time-stretch por WSOLA).
//!
//! WSOLA ("waveform similarity overlap-add"): a saída é feita de trechos curtos da entrada,
//! colhidos a cada `velocidade × passo` e emendados com um crossfade curto. Antes de cada emenda,
//! procura-se numa janela pequena o ponto da entrada mais parecido com o fim do trecho anterior,
//! para as ondas se encaixarem em fase (sem o "chiado" de um overlap-add cego). Funciona bem para
//! voz e para música, roda no tempo do sinal (sem FFT) e não acrescenta latência.
//!
//! Todos os canais usam o mesmo deslocamento (buscado na soma dos canais), então a imagem estéreo
//! não se desfaz. Em 1.0× a fonte passa intacta, amostra por amostra.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rodio::Source;
use rodio::source::SeekError;

use crate::dsp::DspParams;

pub const MIN_SPEED: f32 = 0.25;
pub const MAX_SPEED: f32 = 3.0;

/// Crossfade entre trechos (fixo, para a troca de velocidade em andamento não quebrar a emenda).
const OVERLAP_MS: f64 = 10.0;
/// Tamanho do trecho e da janela de busca: mais longos em velocidades baixas, mais curtos nas altas
/// (o mesmo critério do SoundTouch). Valores para 0.5× e 2.0×, interpolados entre eles.
const SEQUENCE_MS: (f64, f64) = (90.0, 40.0);
const SEEK_MS: (f64, f64) = (20.0, 15.0);
/// A busca grossa testa um deslocamento a cada `rate / COARSE_HZ` quadros.
const COARSE_HZ: u32 = 11_025;
/// A posição publicada é atualizada a cada tantos quadros (~3 ms).
const PUBLISH_FRAMES: usize = 128;

/// Posição da faixa no tempo do conteúdo (não do relógio), publicada pela thread de áudio.
#[derive(Default)]
pub struct Progress(AtomicU64);

impl Progress {
    pub fn get(&self) -> Duration {
        Duration::from_micros(self.0.load(Ordering::Relaxed))
    }

    fn set(&self, secs: f64) {
        self.0.store((secs.max(0.0) * 1e6) as u64, Ordering::Relaxed);
    }
}

/// Núcleo do WSOLA sobre quadros intercalados, sem nada de rodio.
struct Wsola {
    channels: usize,
    rate: u32,
    overlap: usize,
    /// Pesos do crossfade (sobem de 0 a 1; o trecho anterior usa o complemento).
    fade: Vec<f32>,
    /// Entrada ainda útil; o quadro 0 é o quadro absoluto `input_abs`.
    input: Vec<f32>,
    input_abs: u64,
    /// Início nominal da próxima busca (índice de quadro em `input`).
    nominal: usize,
    frac: f64,
    /// Fim do último trecho tocado; `tail` é a parte dele ainda não tocada (sai no próximo crossfade).
    tail: Vec<f32>,
    tail_mono: Vec<f32>,
    tail_abs: u64,
    cont: usize,
    region_mono: Vec<f32>,
}

impl Wsola {
    fn new(channels: usize, rate: u32) -> Self {
        let overlap = ms_to_frames(OVERLAP_MS, rate).max(8);
        let fade = (0..overlap)
            .map(|i| {
                let x = (i as f32 + 0.5) / overlap as f32 * std::f32::consts::FRAC_PI_2;
                x.sin() * x.sin()
            })
            .collect();
        Self {
            channels: channels.max(1),
            rate,
            overlap,
            fade,
            input: Vec::new(),
            input_abs: 0,
            nominal: 0,
            frac: 0.0,
            tail: Vec::new(),
            tail_mono: Vec::new(),
            tail_abs: 0,
            cont: 0,
            region_mono: Vec::new(),
        }
    }

    /// Recomeça a partir do quadro absoluto `abs` (o próximo a ser empurrado).
    fn reset(&mut self, abs: u64) {
        self.input.clear();
        self.input_abs = abs;
        self.nominal = 0;
        self.frac = 0.0;
        self.tail.clear();
        self.tail_mono.clear();
        self.cont = 0;
    }

    fn frames(&self) -> usize {
        self.input.len() / self.channels
    }

    fn push_frame(&mut self, frame: &[f32]) {
        self.input.extend_from_slice(frame);
    }

    /// (trecho, janela de busca) em quadros para a velocidade `tempo`.
    fn lengths(&self, tempo: f64) -> (usize, usize) {
        let t = ((tempo - 0.5) / 1.5).clamp(0.0, 1.0);
        let lerp = |(a, b): (f64, f64)| a + (b - a) * t;
        let sequence = ms_to_frames(lerp(SEQUENCE_MS), self.rate).max(3 * self.overlap);
        (sequence, ms_to_frames(lerp(SEEK_MS), self.rate).max(1))
    }

    /// Quantos quadros ainda faltam empurrar antes de `process` poder rodar.
    fn missing(&self, tempo: f64) -> usize {
        let needed = if self.tail.is_empty() {
            self.overlap
        } else {
            let (sequence, seek) = self.lengths(tempo);
            self.nominal + seek + sequence
        };
        needed.saturating_sub(self.frames())
    }

    /// Gera o próximo trecho em `out` e devolve (quadro absoluto do conteúdo no início dele).
    /// Chame só quando `missing(tempo) == 0`.
    fn process(&mut self, tempo: f64, out: &mut Vec<f32>) -> u64 {
        let ch = self.channels;
        if self.tail.is_empty() {
            // Primeiro trecho: o "fim anterior" é o próprio começo, que casa com deslocamento 0.
            self.set_tail(0);
            self.nominal = 0;
            if self.missing(tempo) > 0 {
                return self.tail_abs;
            }
        }
        let (sequence, seek) = self.lengths(tempo);
        let start = self.nominal + self.best_offset(seek);
        let o = self.overlap;
        for f in 0..o {
            let w = self.fade[f];
            for c in 0..ch {
                let a = self.tail[f * ch + c];
                let b = self.input[(start + f) * ch + c];
                out.push(a + (b - a) * w);
            }
        }
        out.extend_from_slice(&self.input[(start + o) * ch..(start + sequence - o) * ch]);
        self.set_tail(start + sequence - o);
        let abs = self.input_abs + start as u64;

        self.frac += tempo * (sequence - o) as f64;
        let step = self.frac.floor();
        self.frac -= step;
        self.nominal += step as usize;
        self.compact();
        abs
    }

    fn set_tail(&mut self, at: usize) {
        let ch = self.channels;
        let o = self.overlap;
        self.tail.clear();
        self.tail.extend_from_slice(&self.input[at * ch..(at + o) * ch]);
        self.tail_mono.clear();
        self.tail_mono.extend(self.tail.chunks_exact(ch).map(|f| f.iter().sum::<f32>()));
        self.tail_abs = self.input_abs + at as u64;
        self.cont = at + o;
    }

    /// Deslocamento (0..seek) em que a entrada mais se parece com o fim do trecho anterior:
    /// correlação normalizada sobre a soma dos canais, primeiro grossa e depois refinada.
    fn best_offset(&mut self, seek: usize) -> usize {
        let ch = self.channels;
        let o = self.overlap;
        let base = self.nominal;
        self.region_mono.clear();
        self.region_mono
            .extend(self.input[base * ch..(base + seek + o) * ch].chunks_exact(ch).map(|f| f.iter().sum::<f32>()));
        let coarse = (self.rate / COARSE_HZ).max(1) as usize;
        let stride = coarse.div_ceil(2);
        let score = |offset: usize, stride: usize| {
            let (mut corr, mut energy) = (0.0f32, 1e-9f32);
            for i in (0..o).step_by(stride) {
                let x = self.region_mono[offset + i];
                corr += self.tail_mono[i] * x;
                energy += x * x;
            }
            corr / energy.sqrt()
        };
        let pick = |offsets: &mut dyn Iterator<Item = usize>, stride: usize| {
            offsets.map(|k| (k, score(k, stride))).fold((0, f32::MIN), |best, s| if s.1 > best.1 { s } else { best })
        };
        let (rough, _) = pick(&mut (0..seek).step_by(coarse), stride);
        let fine = rough.saturating_sub(coarse)..(rough + coarse + 1).min(seek);
        pick(&mut fine.into_iter(), 1).0
    }

    /// Descarta a entrada que nenhum trecho futuro vai usar.
    fn compact(&mut self) {
        let drop = self.nominal.min(self.cont);
        if drop >= 4096 || drop * 2 >= self.frames() {
            self.input.drain(..drop * self.channels);
            self.input_abs += drop as u64;
            self.nominal -= drop;
            self.cont -= drop;
        }
    }

    /// Termina a emenda sem cortes: o fim do último trecho segue com a entrada logo depois dele,
    /// que é a continuação natural do sinal. Devolve o quadro absoluto do início do que saiu.
    fn flush(&mut self, out: &mut Vec<f32>) -> u64 {
        let ch = self.channels;
        let (from, abs) = if self.tail.is_empty() { (0, self.input_abs) } else { (self.cont, self.tail_abs) };
        out.extend_from_slice(&self.tail);
        if from < self.frames() {
            out.extend_from_slice(&self.input[from * ch..]);
        }
        let next = self.input_abs + self.frames() as u64;
        self.reset(next);
        abs
    }
}

fn ms_to_frames(ms: f64, rate: u32) -> usize {
    (ms * rate as f64 / 1000.0).round() as usize
}

/// Fonte que aplica a velocidade de `params` preservando o tom e publica a posição em `progress`.
pub struct TimeStretch<S: Source> {
    inner: S,
    params: Arc<DspParams>,
    progress: Arc<Progress>,
    wsola: Option<Wsola>,
    /// Saída já pronta (do WSOLA ou da emenda de volta para 1.0×).
    out: Vec<f32>,
    out_pos: usize,
    /// Quadro absoluto do conteúdo no início de `out` e quanto ele anda por quadro de saída.
    out_abs: u64,
    out_tempo: f64,
    stretching: bool,
    /// Quadros lidos de `inner` desde o último seek (contados a partir de `base`).
    read: u64,
    base: Duration,
    frame: Vec<f32>,
    channel: usize,
    channels: usize,
    rate: u32,
    since_publish: usize,
}

impl<S: Source> TimeStretch<S> {
    pub fn new(inner: S, params: Arc<DspParams>, progress: Arc<Progress>) -> Self {
        let channels = inner.channels().get() as usize;
        let rate = inner.sample_rate().get();
        progress.set(0.0);
        Self {
            inner,
            params,
            progress,
            wsola: None,
            out: Vec::new(),
            out_pos: 0,
            out_abs: 0,
            out_tempo: 1.0,
            stretching: false,
            read: 0,
            base: Duration::ZERO,
            frame: Vec::with_capacity(channels),
            channel: 0,
            channels,
            rate,
            since_publish: 0,
        }
    }

    fn publish(&self, abs: f64) {
        self.progress.set(self.base.as_secs_f64() + abs / self.rate.max(1) as f64);
    }

    /// Lê um quadro inteiro de `inner` para `self.frame`; `false` no fim (ou se o formato mudou).
    fn read_frame(&mut self) -> bool {
        if self.inner.channels().get() as usize != self.channels || self.inner.sample_rate().get() != self.rate {
            return false;
        }
        self.frame.clear();
        for _ in 0..self.channels {
            match self.inner.next() {
                Some(s) => self.frame.push(s),
                None => return false,
            }
        }
        self.read += 1;
        true
    }

    /// Prepara o próximo bloco de `out` enquanto estiver esticando. Ao voltar para 1.0× (ou no fim
    /// da faixa), entrega o resto do WSOLA emendado na continuação natural e volta a só repassar.
    fn refill(&mut self) {
        self.out.clear();
        self.out_pos = 0;
        if !self.stretching {
            return;
        }
        let Some(mut wsola) = self.wsola.take() else { return };
        let tempo = self.params.speed() as f64;
        let mut finish = tempo == 1.0;
        while !finish && self.out.is_empty() {
            let missing = wsola.missing(tempo);
            if missing == 0 {
                self.out_abs = wsola.process(tempo, &mut self.out);
                self.out_tempo = tempo;
                continue;
            }
            for _ in 0..missing {
                if !self.read_frame() {
                    finish = true;
                    break;
                }
                wsola.push_frame(&self.frame);
            }
        }
        if finish {
            self.out_abs = wsola.flush(&mut self.out);
            self.out_tempo = 1.0;
            self.stretching = false;
        }
        self.wsola = Some(wsola);
    }

    fn start_stretching(&mut self) {
        self.channels = self.inner.channels().get() as usize;
        self.rate = self.inner.sample_rate().get();
        let mut wsola = match self.wsola.take() {
            Some(w) if w.channels == self.channels && w.rate == self.rate => w,
            _ => Wsola::new(self.channels, self.rate),
        };
        wsola.reset(self.read);
        self.wsola = Some(wsola);
        self.stretching = true;
        self.refill();
    }
}

impl<S: Source> Iterator for TimeStretch<S> {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(&s) = self.out.get(self.out_pos) {
            if self.out_pos.is_multiple_of(self.channels * PUBLISH_FRAMES) {
                self.publish(self.out_abs as f64 + (self.out_pos / self.channels) as f64 * self.out_tempo);
            }
            self.out_pos += 1;
            if self.out_pos == self.out.len() {
                self.refill();
            }
            return Some(s);
        }
        if self.channel == 0 {
            if self.params.speed() != 1.0 {
                self.start_stretching();
                if !self.out.is_empty() {
                    return self.next();
                }
            }
            self.channels = self.inner.channels().get() as usize;
            self.rate = self.inner.sample_rate().get();
            if self.since_publish == 0 {
                self.publish(self.read as f64);
                self.since_publish = PUBLISH_FRAMES;
            }
            self.since_publish -= 1;
            self.read += 1;
        }
        let sample = self.inner.next()?;
        self.channel += 1;
        if self.channel >= self.channels {
            self.channel = 0;
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.out.len() - self.out_pos, None)
    }
}

impl<S: Source> Source for TimeStretch<S> {
    crate::formats::delegate_source!(inner: channels, sample_rate, total_duration);

    fn current_span_len(&self) -> Option<usize> {
        // Consultado sempre no limite de um quadro; o bloco pronto tem quadros inteiros.
        match self.out.len() - self.out_pos {
            0 => self.inner.current_span_len(),
            pending => Some(pending),
        }
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(pos)?;
        self.out.clear();
        self.out_pos = 0;
        self.stretching = false;
        self.channel = 0;
        self.read = 0;
        self.since_publish = 0;
        self.base = pos;
        self.publish(0.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::num::NonZero;

    use rodio::buffer::SamplesBuffer;
    use rustfft::num_complex::Complex;

    use super::*;

    fn stretch(
        samples: Vec<f32>,
        channels: u16,
        rate: u32,
        speed: f32,
    ) -> (TimeStretch<SamplesBuffer>, Arc<DspParams>) {
        let params = Arc::new(DspParams::new());
        params.set_speed(speed);
        let source = SamplesBuffer::new(NonZero::new(channels).unwrap(), NonZero::new(rate).unwrap(), samples);
        (TimeStretch::new(source, params.clone(), Arc::new(Progress::default())), params)
    }

    fn sine(freq: f32, rate: u32, secs: f32, channels: usize) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n).flat_map(|i| std::iter::repeat_n((TAU * freq * i as f32 / rate as f32).sin() * 0.8, channels)).collect()
    }

    fn noise(len: usize) -> Vec<f32> {
        let mut x = 0x1234_5678u32;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32) * 2.0 - 1.0
            })
            .collect()
    }

    /// Frequência dominante (canal 0) por FFT com interpolação parabólica do pico.
    fn dominant_hz(samples: &[f32], channels: usize, rate: u32) -> f32 {
        let n = 1 << 15;
        let mono: Vec<f32> = samples.chunks_exact(channels).map(|f| f[0]).collect();
        let start = mono.len().saturating_sub(n) / 2;
        let mut buf: Vec<Complex<f32>> = (0..n)
            .map(|i| {
                let w = 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos();
                Complex::new(mono.get(start + i).copied().unwrap_or(0.0) * w, 0.0)
            })
            .collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut buf);
        let mag: Vec<f32> = buf[..n / 2].iter().map(|c| c.norm()).collect();
        let k = (1..mag.len() - 1).max_by(|&a, &b| mag[a].total_cmp(&mag[b])).unwrap();
        let (a, b, c) = (mag[k - 1], mag[k], mag[k + 1]);
        let delta = 0.5 * (a - c) / (a - 2.0 * b + c);
        (k as f32 + delta) * rate as f32 / n as f32
    }

    #[test]
    fn unit_speed_is_bit_identical() {
        let input = noise(44_100 * 2);
        let (s, _) = stretch(input.clone(), 2, 44_100, 1.0);
        let out: Vec<f32> = s.collect();
        assert!(out.iter().zip(&input).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert_eq!(out.len(), input.len());
    }

    #[test]
    fn pitch_is_preserved_and_duration_scales() {
        for rate in [44_100, 48_000] {
            for speed in [2.0f32, 0.5, 1.5, 3.0] {
                let input = sine(440.0, rate, 4.0, 2);
                let (s, _) = stretch(input.clone(), 2, rate, speed);
                let out: Vec<f32> = s.collect();
                // 4 s de música; o fim (menos de 0.15 s) sai em 1× para emendar sem corte.
                let secs = out.len() as f32 / 2.0 / rate as f32;
                assert!((secs - 4.0 / speed).abs() < 0.15, "{rate} Hz, {speed}×: {secs} s");
                let hz = dominant_hz(&out, 2, rate);
                assert!((hz - 440.0).abs() < 3.0, "{rate} Hz, {speed}×: {hz} Hz");
            }
        }
    }

    #[test]
    fn output_is_finite_and_never_louder() {
        let mut input = noise(48_000 * 2);
        for (i, s) in input.iter_mut().enumerate() {
            *s = (*s * 0.5 + (TAU * 220.0 * (i / 2) as f32 / 48_000.0).sin() * 0.49).clamp(-0.99, 0.99);
        }
        for speed in [0.25, 0.5, 2.0, 3.0] {
            let (s, _) = stretch(input.clone(), 2, 48_000, speed);
            assert!(s.into_iter().all(|x| x.is_finite() && x.abs() <= 0.99 + 1e-6), "{speed}×");
        }
    }

    #[test]
    fn channels_share_the_same_alignment() {
        // Esquerdo e direito em oposição de fase (e um terceiro canal em silêncio): qualquer
        // deslocamento diferente entre canais quebraria a relação amostra a amostra.
        let input: Vec<f32> = noise(48_000 * 2).into_iter().flat_map(|x| [x, -x, 0.0]).collect();
        let (s, _) = stretch(input, 3, 48_000, 2.0);
        let out: Vec<f32> = s.collect();
        assert!(out.as_chunks::<3>().0.iter().all(|f| f[0] == -f[1] && f[2] == 0.0));
    }

    #[test]
    fn speed_changes_are_smooth_and_return_to_passthrough() {
        let rate = 44_100;
        let input = sine(300.0, rate, 6.0, 1);
        let (mut s, params) = stretch(input.clone(), 1, rate, 1.0);
        let mut out = Vec::new();
        for (secs, speed) in [(0.5, 2.0), (0.7, 0.5), (0.5, 3.0), (0.5, 1.0)] {
            out.extend(s.by_ref().take((secs * rate as f32) as usize));
            params.set_speed(speed);
        }
        out.extend(s.by_ref());
        // Maior salto natural de uma senoide de 300 Hz com amplitude 0.8.
        let natural = 0.8 * TAU * 300.0 / rate as f32;
        let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < natural * 1.5, "salto de {worst} (natural {natural})");
        // De volta a 1.0×, o fim sai idêntico à entrada.
        let tail = rate as usize;
        assert_eq!(out[out.len() - tail..], input[input.len() - tail..]);
    }

    #[test]
    fn progress_follows_content_time_and_seek() {
        let rate = 48_000;
        let (mut s, params) = stretch(sine(440.0, rate, 10.0, 2), 2, rate, 2.0);
        let progress = s.progress.clone();
        s.by_ref().take(rate as usize * 2).for_each(drop);
        let pos = progress.get().as_secs_f32();
        assert!((pos - 2.0).abs() < 0.05, "1 s real em 2× = 2 s de música, veio {pos}");

        s.try_seek(Duration::from_secs(5)).unwrap();
        assert_eq!(progress.get(), Duration::from_secs(5));
        params.set_speed(0.5);
        s.by_ref().take(rate as usize * 2).for_each(drop);
        let pos = progress.get().as_secs_f32();
        assert!((pos - 5.5).abs() < 0.05, "1 s real em 0.5× depois do seek para 5 s, veio {pos}");

        params.set_speed(1.0);
        s.by_ref().take(rate as usize * 2).for_each(drop);
        let pos = progress.get().as_secs_f32();
        assert!((pos - 6.5).abs() < 0.05, "mais 1 s em 1×, veio {pos}");
    }

    #[test]
    fn short_and_odd_inputs_finish_cleanly() {
        for len in [0, 1, 100, 1000] {
            let (s, _) = stretch(noise(len * 2), 2, 22_050, 2.0);
            let out: Vec<f32> = s.collect();
            assert_eq!(out.len() % 2, 0);
            assert!(out.len() <= len * 2);
        }
    }

    /// Custo de CPU por segundo de áudio (rode em release):
    /// `cargo test --release --lib timestretch::tests::realtime_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn realtime_cost() {
        for rate in [44_100, 48_000] {
            let input: Vec<f32> = noise(rate as usize * 2 * 60);
            for speed in [1.0, 0.5, 1.5, 2.0, 3.0] {
                let (s, _) = stretch(input.clone(), 2, rate, speed);
                let t = std::time::Instant::now();
                let mut frames = 0usize;
                let mut acc = 0.0f32;
                for x in s {
                    acc += x;
                    frames += 1;
                }
                let elapsed = t.elapsed().as_secs_f64();
                let secs = frames as f64 / 2.0 / rate as f64;
                println!(
                    "{rate} Hz estéreo, {speed:.2}×: {:.3} ms de CPU por segundo de áudio ({:.2}% de um núcleo) [{acc:.0}]",
                    elapsed * 1000.0 / secs,
                    elapsed / secs * 100.0
                );
            }
        }
    }

    fn write_wav(path: &std::path::Path, samples: &[f32], channels: u16, rate: u32) {
        let data = (samples.len() * 2) as u32;
        let mut d = Vec::with_capacity(44 + data as usize);
        d.extend_from_slice(b"RIFF");
        d.extend_from_slice(&(36 + data).to_le_bytes());
        d.extend_from_slice(b"WAVEfmt ");
        d.extend_from_slice(&16u32.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&channels.to_le_bytes());
        d.extend_from_slice(&rate.to_le_bytes());
        d.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        d.extend_from_slice(&(channels * 2).to_le_bytes());
        d.extend_from_slice(&16u16.to_le_bytes());
        d.extend_from_slice(b"data");
        d.extend_from_slice(&data.to_le_bytes());
        for s in samples {
            d.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(path, d).unwrap();
    }

    /// Antes/depois em 2× para ouvir: `AURORA_STRETCH_DEMO=<pasta> [AURORA_STRETCH_IN=<arquivo>]`.
    /// "Antes" reamostra como o `Player::set_speed` do rodio (voz de esquilo).
    #[test]
    #[ignore]
    fn render_demo() {
        let dir = std::path::PathBuf::from(std::env::var("AURORA_STRETCH_DEMO").expect("AURORA_STRETCH_DEMO"));
        let (input, channels, rate, name) = match std::env::var("AURORA_STRETCH_IN") {
            Ok(path) => {
                let file = std::fs::File::open(&path).unwrap();
                let decoder = rodio::Decoder::try_from(file).unwrap();
                let (channels, rate) = (decoder.channels().get(), decoder.sample_rate().get());
                let stem = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
                (decoder.collect::<Vec<f32>>(), channels, rate, stem)
            }
            Err(_) => {
                // "Música" sintética: arpejo com harmônicos sobre um bumbo, em estéreo.
                let rate = 44_100u32;
                let notes = [220.0f32, 277.18, 329.63, 440.0, 329.63, 277.18];
                let samples = (0..rate as usize * 8)
                    .flat_map(|i| {
                        let t = i as f32 / rate as f32;
                        let (beat, step) = (t % 0.5, (t / 0.25) as usize);
                        let f = notes[step % notes.len()];
                        let env = (-(t % 0.25) * 6.0).exp();
                        let tone: f32 =
                            (1..6).map(|h| (TAU * f * h as f32 * t).sin() / h as f32).sum::<f32>() * env * 0.25;
                        let kick =
                            (TAU * (50.0 + 120.0 * (-beat * 30.0).exp()) * beat).sin() * (-beat * 12.0).exp() * 0.5;
                        [tone + kick, tone * 0.8 + kick]
                    })
                    .collect();
                (samples, 2, rate, "music".to_string())
            }
        };
        std::fs::create_dir_all(&dir).unwrap();
        let ch = channels as usize;
        write_wav(&dir.join(format!("{name}-original.wav")), &input, channels, rate);
        let resampled: Vec<f32> = input.chunks_exact(ch).step_by(2).flatten().copied().collect();
        write_wav(&dir.join(format!("{name}-2x-before-resampled.wav")), &resampled, channels, rate);
        let (s, _) = stretch(input, channels, rate, 2.0);
        write_wav(&dir.join(format!("{name}-2x-after-pitch-preserved.wav")), &s.collect::<Vec<_>>(), channels, rate);
    }
}

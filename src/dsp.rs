//! Processamento de sinal: equalizador paramétrico de 10 bandas (biquads RBJ),
//! ganho (pré-amplificação / ReplayGain), limitador suave e analisador de espectro.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQS: [f32; EQ_BANDS] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
pub const EQ_LABELS: [&str; EQ_BANDS] = ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];
pub const EQ_MAX_DB: f32 = 12.0;

/// Presets clássicos do equalizador (ganho em dB por banda).
pub const EQ_PRESETS: &[(&str, [f32; EQ_BANDS])] = &[
    ("Flat", [0.0; EQ_BANDS]),
    ("Bass Boost", [6.0, 5.0, 4.0, 2.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Treble Boost", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 4.0, 5.0, 6.0]),
    ("Rock", [4.5, 3.5, 2.0, -0.5, -1.0, 0.5, 2.0, 3.0, 3.5, 4.0]),
    ("Pop", [-1.0, 0.5, 2.5, 3.5, 3.5, 2.0, 0.5, -0.5, -1.0, -1.0]),
    ("Jazz", [3.0, 2.0, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0]),
    ("Clássica", [3.5, 2.5, 2.0, 1.5, -1.0, -1.0, 0.0, 2.0, 2.5, 3.0]),
    ("Eletrônica", [5.0, 4.0, 1.5, 0.0, -1.5, 1.5, 0.5, 1.5, 4.0, 5.0]),
    ("Hip-Hop", [5.0, 4.5, 2.0, 2.5, -1.0, -1.0, 1.0, -0.5, 1.5, 2.5]),
    ("Vocal", [-2.0, -2.5, -1.0, 1.5, 3.5, 3.5, 3.0, 1.5, 0.0, -1.5]),
    ("Acústico", [4.0, 3.5, 2.5, 1.0, 1.5, 1.5, 2.5, 3.0, 3.0, 2.0]),
    ("Loudness", [5.0, 3.5, 0.0, 0.0, -1.5, 0.0, -0.5, -4.0, 4.0, 1.5]),
    ("Noturno", [-3.0, -2.0, -1.0, 0.0, 1.0, 1.5, 1.0, 0.0, -1.0, -2.0]),
];

fn f32_atomic(v: f32) -> AtomicU32 {
    AtomicU32::new(v.to_bits())
}

/// Parâmetros de DSP compartilhados entre a interface (escrita) e a thread de áudio (leitura).
pub struct DspParams {
    pub eq_enabled: AtomicBool,
    gains: [AtomicU32; EQ_BANDS],
    preamp_db: AtomicU32,
    /// Velocidade de reprodução (o tom é preservado em [`crate::timestretch`]).
    speed: AtomicU32,
    version: AtomicU64,
}

impl Default for DspParams {
    fn default() -> Self {
        Self::new()
    }
}

impl DspParams {
    pub fn new() -> Self {
        Self {
            eq_enabled: AtomicBool::new(false),
            gains: std::array::from_fn(|_| f32_atomic(0.0)),
            preamp_db: f32_atomic(0.0),
            speed: f32_atomic(1.0),
            version: AtomicU64::new(1),
        }
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.eq_enabled.store(enabled, Ordering::Relaxed);
        self.bump();
    }

    pub fn enabled(&self) -> bool {
        self.eq_enabled.load(Ordering::Relaxed)
    }

    pub fn set_gain(&self, band: usize, db: f32) {
        if let Some(g) = self.gains.get(band) {
            g.store(db.clamp(-EQ_MAX_DB, EQ_MAX_DB).to_bits(), Ordering::Relaxed);
            self.bump();
        }
    }

    pub fn gain(&self, band: usize) -> f32 {
        self.gains.get(band).map_or(0.0, |g| f32::from_bits(g.load(Ordering::Relaxed)))
    }

    pub fn set_preamp(&self, db: f32) {
        self.preamp_db.store(db.clamp(-EQ_MAX_DB, EQ_MAX_DB).to_bits(), Ordering::Relaxed);
        self.bump();
    }

    pub fn preamp(&self) -> f32 {
        f32::from_bits(self.preamp_db.load(Ordering::Relaxed))
    }

    pub fn set_speed(&self, speed: f32) {
        let speed = speed.clamp(crate::timestretch::MIN_SPEED, crate::timestretch::MAX_SPEED);
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

pub fn db_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[derive(Clone, Copy, Default)]
struct Coeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coeffs {
    /// Filtro "peaking" do Audio EQ Cookbook (Robert Bristow-Johnson).
    fn peaking(freq: f32, q: f32, gain_db: f32, sample_rate: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * (freq / sample_rate).min(0.49);
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cos) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cos) / a0,
            a2: (1.0 - alpha / a) / a0,
        }
    }

    fn shelf(freq: f32, gain_db: f32, sample_rate: f32, high: bool) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * (freq / sample_rate).min(0.49);
        let cos = w0.cos();
        let alpha = w0.sin() / 2.0 * std::f32::consts::SQRT_2;
        let sq = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = if high {
            (
                a * ((a + 1.0) + (a - 1.0) * cos + sq),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - sq),
                (a + 1.0) - (a - 1.0) * cos + sq,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - sq,
            )
        } else {
            (
                a * ((a + 1.0) - (a - 1.0) * cos + sq),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sq),
                (a + 1.0) + (a - 1.0) * cos + sq,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sq,
            )
        };
        Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

const MAX_CHANNELS: usize = 8;

/// Estado de processamento vivo dentro da thread de áudio, um por faixa.
pub struct Processor {
    params: Arc<DspParams>,
    analyzer: Arc<Analyzer>,
    deck: u8,
    /// Ganho fixo desta faixa (normalização de volume).
    track_gain: f32,
    seen_version: u64,
    sample_rate: u32,
    coeffs: [Coeffs; EQ_BANDS],
    active: [bool; EQ_BANDS],
    state: Vec<[BiquadState; EQ_BANDS]>,
    eq_on: bool,
    gain: f32,
    mono_acc: f32,
    scratch: Vec<f32>,
}

impl Processor {
    pub fn new(params: Arc<DspParams>, analyzer: Arc<Analyzer>, track_gain_db: Option<f32>, deck: u8) -> Self {
        Self {
            params,
            analyzer,
            deck,
            track_gain: track_gain_db.map_or(1.0, db_to_linear),
            seen_version: 0,
            sample_rate: 44_100,
            coeffs: [Coeffs::default(); EQ_BANDS],
            active: [false; EQ_BANDS],
            state: vec![[BiquadState::default(); EQ_BANDS]; MAX_CHANNELS],
            eq_on: false,
            gain: 1.0,
            mono_acc: 0.0,
            scratch: Vec::with_capacity(512),
        }
    }

    fn refresh(&mut self, sample_rate: u32) {
        let version = self.params.version();
        if version == self.seen_version && sample_rate == self.sample_rate {
            return;
        }
        self.seen_version = version;
        self.sample_rate = sample_rate;
        self.eq_on = self.params.enabled();
        let preamp = if self.eq_on { db_to_linear(self.params.preamp()) } else { 1.0 };
        self.gain = preamp * self.track_gain;
        let sr = sample_rate as f32;
        for band in 0..EQ_BANDS {
            let g = self.params.gain(band);
            self.active[band] = self.eq_on && g.abs() > 0.05;
            let f = EQ_FREQS[band];
            self.coeffs[band] = match band {
                0 => Coeffs::shelf(f * 1.4, g, sr, false),
                b if b == EQ_BANDS - 1 => Coeffs::shelf(f * 0.75, g, sr, true),
                _ => Coeffs::peaking(f, 1.41, g, sr),
            };
        }
    }

    /// Processa uma amostra do canal `channel`; `channels` é o total de canais do fluxo.
    #[inline]
    pub fn process(&mut self, sample: f32, channel: usize, channels: usize, sample_rate: u32) -> f32 {
        if channel == 0 {
            self.refresh(sample_rate);
        }
        let mut x = sample;
        if self.eq_on {
            let state = &mut self.state[channel.min(MAX_CHANNELS - 1)];
            for band in 0..EQ_BANDS {
                if !self.active[band] {
                    continue;
                }
                let c = self.coeffs[band];
                let s = &mut state[band];
                let y = c.b0 * x + c.b1 * s.x1 + c.b2 * s.x2 - c.a1 * s.y1 - c.a2 * s.y2;
                s.x2 = s.x1;
                s.x1 = x;
                s.y2 = s.y1;
                s.y1 = y;
                x = y;
            }
        }
        x *= self.gain;
        // Limitador suave: transparente até ~-1 dBFS, depois satura sem estalar.
        if x.abs() > 0.89 {
            x = x.signum() * (0.89 + (1.0 - 0.89) * ((x.abs() - 0.89) / (1.0 - 0.89)).tanh());
        }
        self.observe(x, channel, channels, sample_rate);
        x
    }

    /// Só alimenta o analisador, sem tocar na amostra (modo bit-perfect).
    #[inline]
    pub fn observe(&mut self, x: f32, channel: usize, channels: usize, sample_rate: u32) {
        self.mono_acc += x;
        if channel + 1 >= channels {
            self.scratch.push(self.mono_acc / channels.max(1) as f32);
            self.mono_acc = 0.0;
            if self.scratch.len() >= 256 {
                self.analyzer.push(&self.scratch, sample_rate, self.deck);
                self.scratch.clear();
            }
        }
    }

    pub fn reset_filters(&mut self) {
        for ch in &mut self.state {
            *ch = [BiquadState::default(); EQ_BANDS];
        }
    }
}

/// Envelope de volume de um deck, usado no crossfade e em fades curtos de seek/pausa.
/// A interface define o alvo e a duração; a thread de áudio anda linearmente até ele.
pub struct Fader {
    target: AtomicU32,
    /// Variação de ganho por segundo.
    rate: AtomicU32,
    current: AtomicU32,
}

impl Fader {
    pub fn new(initial: f32) -> Self {
        Self { target: f32_atomic(initial), rate: f32_atomic(1000.0), current: f32_atomic(initial) }
    }

    /// Vai até `target` em `secs` segundos (0 = imediato).
    pub fn fade_to(&self, target: f32, secs: f32) {
        let from = self.gain();
        let rate = if secs <= 0.0 { 1000.0 } else { ((target - from).abs() / secs).max(1e-4) };
        self.rate.store(rate.to_bits(), Ordering::Relaxed);
        self.target.store(target.to_bits(), Ordering::Relaxed);
    }

    pub fn set(&self, gain: f32) {
        self.current.store(gain.to_bits(), Ordering::Relaxed);
        self.target.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.current.load(Ordering::Relaxed))
    }

    pub fn target(&self) -> f32 {
        f32::from_bits(self.target.load(Ordering::Relaxed))
    }

    /// Avança `frames` quadros de áudio e devolve o ganho no início e no fim do bloco.
    #[inline]
    pub fn advance(&self, frames: u32, sample_rate: u32) -> (f32, f32) {
        let from = self.gain();
        let target = self.target();
        if from == target {
            return (from, from);
        }
        let step = f32::from_bits(self.rate.load(Ordering::Relaxed)) * frames as f32 / sample_rate.max(1) as f32;
        let to = if target > from { (from + step).min(target) } else { (from - step).max(target) };
        self.current.store(to.to_bits(), Ordering::Relaxed);
        (from, to)
    }
}

pub const ANALYZER_SIZE: usize = 4096;

/// Buffer circular com as últimas amostras tocadas (mono), lido pelo visualizador.
pub struct Analyzer {
    inner: Mutex<AnalyzerBuf>,
    sample_rate: AtomicU32,
    /// Só o deck ativo alimenta o visualizador (durante o crossfade há dois tocando).
    active_deck: std::sync::atomic::AtomicU8,
}

struct AnalyzerBuf {
    data: Vec<f32>,
    write: usize,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(AnalyzerBuf { data: vec![0.0; ANALYZER_SIZE], write: 0 }),
            sample_rate: AtomicU32::new(44_100),
            active_deck: std::sync::atomic::AtomicU8::new(0),
        }
    }

    pub fn set_active_deck(&self, deck: u8) {
        self.active_deck.store(deck, Ordering::Relaxed);
    }

    fn push(&self, samples: &[f32], sample_rate: u32, deck: u8) {
        if deck != self.active_deck.load(Ordering::Relaxed) {
            return;
        }
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        // Nunca bloqueia a thread de áudio: se a UI estiver lendo, descartamos o bloco.
        if let Ok(mut buf) = self.inner.try_lock() {
            for &s in samples {
                let w = buf.write;
                buf.data[w] = s;
                buf.write = (w + 1) % ANALYZER_SIZE;
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.data.iter_mut().for_each(|s| *s = 0.0);
        }
    }

    pub fn snapshot(&self, out: &mut [f32]) -> u32 {
        if let Ok(buf) = self.inner.lock() {
            let n = out.len().min(ANALYZER_SIZE);
            let start = (buf.write + ANALYZER_SIZE - n) % ANALYZER_SIZE;
            for (i, o) in out.iter_mut().take(n).enumerate() {
                *o = buf.data[(start + i) % ANALYZER_SIZE];
            }
        }
        self.sample_rate.load(Ordering::Relaxed)
    }
}

/// Converte as amostras recentes em barras de espectro (0..1) com escala logarítmica.
pub struct Spectrum {
    fft: Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    samples: Vec<f32>,
    buffer: Vec<rustfft::num_complex::Complex<f32>>,
    pub bars: Vec<f32>,
    pub peak: f32,
}

pub const FFT_SIZE: usize = 2048;

impl Spectrum {
    pub fn new(bar_count: usize) -> Self {
        let mut planner = rustfft::FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE as f32 - 1.0)).cos())
            .collect();
        Self {
            fft,
            window,
            samples: vec![0.0; FFT_SIZE],
            buffer: vec![rustfft::num_complex::Complex::new(0.0, 0.0); FFT_SIZE],
            bars: vec![0.0; bar_count],
            peak: 0.0,
        }
    }

    /// Atualiza as barras. `active == false` faz as barras caírem suavemente até zero.
    pub fn update(&mut self, analyzer: &Analyzer, active: bool) {
        if !active {
            for b in &mut self.bars {
                *b *= 0.85;
            }
            self.peak *= 0.85;
            return;
        }
        let sample_rate = analyzer.snapshot(&mut self.samples) as f32;
        let mut peak = 0.0f32;
        for (i, c) in self.buffer.iter_mut().enumerate() {
            let s = self.samples[i];
            peak = peak.max(s.abs());
            *c = rustfft::num_complex::Complex::new(s * self.window[i], 0.0);
        }
        self.peak = self.peak.max(peak) * 0.9 + peak * 0.1;
        self.fft.process(&mut self.buffer);

        let n = self.bars.len();
        let (f_min, f_max) = (35.0f32, 16_000.0f32.min(sample_rate / 2.0));
        let bin_hz = sample_rate / FFT_SIZE as f32;
        for (b, bar) in self.bars.iter_mut().enumerate() {
            let lo = f_min * (f_max / f_min).powf(b as f32 / n as f32);
            let hi = f_min * (f_max / f_min).powf((b + 1) as f32 / n as f32);
            let lo_bin = ((lo / bin_hz) as usize).clamp(1, FFT_SIZE / 2 - 1);
            let hi_bin = ((hi / bin_hz) as usize).clamp(lo_bin + 1, FFT_SIZE / 2);
            let mag = self.buffer[lo_bin..hi_bin].iter().fold(0.0f32, |m, c| m.max(c.norm()));
            let db = 20.0 * (mag / (FFT_SIZE as f32 / 4.0) + 1e-9).log10();
            // Inclinação suave para compensar o "rosa" natural da música.
            let tilt = 3.0 * (b as f32 / n as f32);
            let level = ((db + tilt + 60.0) / 60.0).clamp(0.0, 1.0);
            *bar = if level > *bar { *bar * 0.35 + level * 0.65 } else { *bar * 0.82 + level * 0.18 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_eq_is_transparent() {
        let params = Arc::new(DspParams::new());
        params.set_enabled(true);
        let analyzer = Arc::new(Analyzer::new());
        let mut p = Processor::new(params, analyzer, None, 0);
        for i in 0..1000 {
            let s = ((i as f32) * 0.05).sin() * 0.5;
            let out = p.process(s, 0, 1, 44_100);
            assert!((out - s).abs() < 1e-4, "{out} vs {s}");
        }
    }

    #[test]
    fn limiter_never_exceeds_full_scale() {
        let params = Arc::new(DspParams::new());
        params.set_enabled(true);
        params.set_preamp(12.0);
        let mut p = Processor::new(params, Arc::new(Analyzer::new()), None, 0);
        for i in 0..2000 {
            let s = ((i as f32) * 0.03).sin();
            assert!(p.process(s, 0, 1, 48_000).abs() <= 1.0);
        }
    }

    #[test]
    fn fader_ramps_linearly() {
        let f = Fader::new(1.0);
        f.fade_to(0.0, 2.0);
        let (a, b) = f.advance(48_000, 48_000);
        assert_eq!(a, 1.0);
        assert!((b - 0.5).abs() < 1e-4);
        f.advance(96_000, 48_000);
        assert_eq!(f.gain(), 0.0);
    }

    #[test]
    fn analyzer_ignores_inactive_deck() {
        let a = Analyzer::new();
        a.push(&[0.5; 256], 44_100, 1);
        let mut out = [0.0f32; 4];
        a.snapshot(&mut out);
        assert_eq!(out, [0.0; 4]);
        a.set_active_deck(1);
        a.push(&[0.5; 256], 44_100, 1);
        a.snapshot(&mut out);
        assert_eq!(out, [0.5; 4]);
    }

    #[test]
    fn spectrum_detects_tone() {
        let analyzer = Analyzer::new();
        let tone: Vec<f32> = (0..ANALYZER_SIZE)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44_100.0).sin() * 0.8)
            .collect();
        analyzer.push(&tone, 44_100, 0);
        let mut spectrum = Spectrum::new(32);
        for _ in 0..10 {
            spectrum.update(&analyzer, true);
        }
        let (max_i, _) =
            spectrum.bars.iter().enumerate().fold((0, 0.0), |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc });
        // 1 kHz fica no meio da escala logarítmica 35 Hz–16 kHz.
        assert!((12..=22).contains(&max_i), "pico na barra {max_i}");
    }
}

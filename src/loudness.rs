//! Medição de loudness (EBU R128) para normalizar o volume entre faixas,
//! do mesmo jeito que o ReplayGain 2.0 / Sound Check / Plexamp.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use ebur128::{EbuR128, Mode};
use rodio::{Decoder, Source};

/// Referência do ReplayGain 2.0.
pub const TARGET_LUFS: f32 = -18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    /// Loudness integrada, em LUFS.
    pub lufs: f32,
    /// Maior amostra absoluta (0..1+).
    pub peak: f32,
}

/// Decodifica o arquivo inteiro e mede a loudness. Pesado: rode fora da thread da interface.
pub fn analyze(path: &Path) -> Option<Measurement> {
    let file = File::open(path).ok()?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut builder = Decoder::builder().with_data(BufReader::with_capacity(256 * 1024, file)).with_byte_len(len);
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        builder = builder.with_hint(&ext.to_ascii_lowercase());
    }
    let decoder = builder.build().ok()?;
    measure(decoder)
}

pub fn measure<S: Source>(mut source: S) -> Option<Measurement> {
    let channels = source.channels().get() as u32;
    let rate = source.sample_rate().get();
    let mut meter = EbuR128::new(channels, rate, Mode::I | Mode::SAMPLE_PEAK).ok()?;
    let mut buf: Vec<f32> = Vec::with_capacity(8192 * channels as usize);
    loop {
        buf.clear();
        for _ in 0..8192 * channels as usize {
            match source.next() {
                Some(s) => buf.push(s),
                None => break,
            }
        }
        // Só frames completos.
        let usable = buf.len() - buf.len() % channels as usize;
        if usable > 0 {
            meter.add_frames_f32(&buf[..usable]).ok()?;
        }
        if buf.len() < 8192 * channels as usize {
            break;
        }
    }
    let lufs = meter.loudness_global().ok()?;
    if !lufs.is_finite() {
        return None;
    }
    let peak = (0..channels).filter_map(|c| meter.sample_peak(c).ok()).fold(0.0f64, f64::max);
    Some(Measurement { lufs: lufs as f32, peak: peak as f32 })
}

/// Ganho (dB) para levar `lufs` até a referência, sem deixar o pico passar de 0 dBFS.
pub fn gain_for(lufs: f32, peak: Option<f32>) -> f32 {
    let mut gain = TARGET_LUFS - lufs;
    if let Some(peak) = peak.filter(|p| *p > 0.0) {
        let headroom = -20.0 * peak.log10();
        gain = gain.min(headroom);
    }
    gain.clamp(-24.0, 12.0)
}

/// Loudness de um álbum a partir das faixas: média de energia, não média aritmética.
pub fn album_lufs(tracks: impl IntoIterator<Item = (f32, u64)>) -> Option<f32> {
    let (mut energy, mut weight) = (0.0f64, 0.0f64);
    for (lufs, duration_ms) in tracks {
        let w = duration_ms.max(1) as f64;
        energy += 10f64.powf(lufs as f64 / 10.0) * w;
        weight += w;
    }
    (weight > 0.0).then(|| (10.0 * (energy / weight).log10()) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::num::NonZero;

    fn sine(amplitude: f32, secs: f32) -> SamplesBuffer {
        let rate = 48_000;
        let samples: Vec<f32> = (0..(rate as f32 * secs) as usize)
            .flat_map(|i| {
                let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin() * amplitude;
                [s, s]
            })
            .collect();
        SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(rate).unwrap(), samples)
    }

    #[test]
    fn louder_signal_measures_louder() {
        let loud = measure(sine(0.5, 3.0)).unwrap();
        let quiet = measure(sine(0.05, 3.0)).unwrap();
        // 20 dB de diferença de amplitude.
        assert!((loud.lufs - quiet.lufs - 20.0).abs() < 0.5, "{loud:?} {quiet:?}");
        assert!((loud.peak - 0.5).abs() < 0.01);
    }

    #[test]
    fn gain_respects_peak() {
        assert_eq!(gain_for(-18.0, None), 0.0);
        assert_eq!(gain_for(-8.0, None), -10.0);
        // Faixa baixa com pico em 0.9: só pode subir ~0.9 dB.
        let g = gain_for(-30.0, Some(0.9));
        assert!((g - 0.915).abs() < 0.01, "{g}");
    }

    #[test]
    fn album_average_is_energy_based() {
        let a = album_lufs([(-10.0, 1000), (-20.0, 1000)]).unwrap();
        assert!(a > -15.0 && a < -12.0, "{a}");
        assert_eq!(album_lufs(std::iter::empty()), None);
    }
}

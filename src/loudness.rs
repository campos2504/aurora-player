//! Medição de loudness (EBU R128) para normalizar o volume entre faixas,
//! do mesmo jeito que o ReplayGain 2.0 / Sound Check / Plexamp.

use ebur128::{EbuR128, Mode};
use rodio::Source;

use crate::formats::{self, Media};
use crate::library::{Library, Track, TrackIx};
use crate::state::Normalization;

/// Referência do ReplayGain 2.0.
pub const TARGET_LUFS: f32 = -18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    /// Loudness integrada, em LUFS.
    pub lufs: f32,
    /// Maior amostra absoluta (0..1+).
    pub peak: f32,
}

/// Decodifica o arquivo (ou o trecho, nas faixas de CUE) e mede a loudness.
/// Pesado: rode fora da thread da interface.
pub fn analyze(media: impl Into<Media>) -> Option<Measurement> {
    measure(formats::open(&media.into()).ok()?)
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

/// Ganho de normalização (dB) da faixa `idx` no modo escolhido. Prefere as tags ReplayGain;
/// sem elas, usa a loudness medida pelo Aurora. No modo álbum, sem tag de álbum, usa a média
/// do álbum se todas as faixas já foram medidas, senão cai no ganho da faixa.
pub fn normalization_gain(lib: &Library, mode: Normalization, idx: TrackIx) -> Option<f32> {
    let t = lib.get(idx)?;
    match mode {
        Normalization::Off => None,
        Normalization::Track => track_gain(t),
        Normalization::Album => t.replay_gain_album_db.or_else(|| album_gain(lib, idx)).or_else(|| track_gain(t)),
    }
}

fn track_gain(t: &Track) -> Option<f32> {
    t.replay_gain_db.or_else(|| t.loudness_lufs.map(|l| gain_for(l, t.peak)))
}

/// Ganho do álbum da faixa `idx` a partir das medições (todas as faixas precisam estar medidas);
/// o maior pico do álbum limita o ganho.
fn album_gain(lib: &Library, idx: TrackIx) -> Option<f32> {
    let key = lib.get(idx)?.album_key();
    let album = lib.albums.iter().find(|a| a.tracks.contains(&idx))?;
    let members = album.tracks.iter().map(|&i| &lib.tracks[i]).filter(|t| t.album_key() == key);
    let measured: Vec<(f32, u64, Option<f32>)> =
        members.filter_map(|t| t.loudness_lufs.map(|l| (l, t.duration_ms, t.peak))).collect();
    if measured.len() < album.tracks.len() {
        return None;
    }
    let lufs = album_lufs(measured.iter().map(|&(l, d, _)| (l, d)))?;
    let peak = measured.iter().filter_map(|m| m.2).fold(None, |acc: Option<f32>, p| Some(acc.map_or(p, |a| a.max(p))));
    Some(gain_for(lufs, peak))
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

    fn track(name: &str, album: &str, lufs: Option<f32>, peak: Option<f32>) -> Track {
        Track {
            path: format!("/m/{album}/{name}.flac").into(),
            title: name.into(),
            artist: "A".into(),
            album: album.into(),
            duration_ms: 60_000,
            loudness_lufs: lufs,
            peak,
            ..Default::default()
        }
    }

    fn idx(lib: &Library, name: &str) -> TrackIx {
        TrackIx::new(lib.tracks.iter().position(|t| t.title == name).unwrap())
    }

    #[test]
    fn track_mode_prefers_replaygain_tag() {
        let mut tagged = track("t", "X", Some(-8.0), None);
        tagged.replay_gain_db = Some(-3.5);
        let lib = Library::from_tracks(vec![tagged, track("m", "X", Some(-8.0), None), track("n", "X", None, None)]);
        assert_eq!(normalization_gain(&lib, Normalization::Track, idx(&lib, "t")), Some(-3.5));
        // Sem tag: loudness medida → −18 LUFS.
        assert_eq!(normalization_gain(&lib, Normalization::Track, idx(&lib, "m")), Some(-10.0));
        assert_eq!(normalization_gain(&lib, Normalization::Track, idx(&lib, "n")), None);
        assert_eq!(normalization_gain(&lib, Normalization::Off, idx(&lib, "t")), None);
        assert_eq!(normalization_gain(&lib, Normalization::Track, TrackIx::new(99)), None);
    }

    #[test]
    fn measured_gain_is_peak_limited() {
        let lib = Library::from_tracks(vec![track("q", "X", Some(-30.0), Some(0.9))]);
        let g = normalization_gain(&lib, Normalization::Track, TrackIx::new(0)).unwrap();
        assert!((g - 0.915).abs() < 0.01, "{g}");
    }

    #[test]
    fn album_mode_uses_album_tag_then_full_measurement() {
        let mut a1 = track("a1", "Alb", Some(-10.0), Some(0.5));
        a1.replay_gain_album_db = Some(-6.0);
        let lib = Library::from_tracks(vec![a1, track("a2", "Alb", Some(-20.0), Some(0.25))]);
        assert_eq!(normalization_gain(&lib, Normalization::Album, idx(&lib, "a1")), Some(-6.0));
        // a2: sem tag de álbum; as duas faixas medidas → média de energia do álbum (≈ −12,6 LUFS),
        // mas o maior pico (0,5) limita o ganho a ~6 dB e o alvo pede ~ −5,4 dB.
        let g = normalization_gain(&lib, Normalization::Album, idx(&lib, "a2")).unwrap();
        let expected = gain_for(album_lufs([(-10.0, 60_000), (-20.0, 60_000)]).unwrap(), Some(0.5));
        assert!((g - expected).abs() < 1e-4, "{g} {expected}");
        assert!(g < 0.0);
    }

    #[test]
    fn album_mode_falls_back_to_track_until_album_is_measured() {
        let lib = Library::from_tracks(vec![track("b1", "B", Some(-8.0), None), track("b2", "B", None, None)]);
        // b2 não foi medida: sem média do álbum, b1 usa o próprio ganho.
        assert_eq!(normalization_gain(&lib, Normalization::Album, idx(&lib, "b1")), Some(-10.0));
        assert_eq!(normalization_gain(&lib, Normalization::Album, idx(&lib, "b2")), None);
    }

    #[test]
    fn album_peak_limits_quiet_album() {
        // Álbum baixo (−30 LUFS) com um pico alto numa faixa: o ganho fica abaixo de 0,5 dB.
        let lib = Library::from_tracks(vec![
            track("c1", "C", Some(-30.0), Some(0.2)),
            track("c2", "C", Some(-30.0), Some(0.95)),
        ]);
        let g = normalization_gain(&lib, Normalization::Album, idx(&lib, "c1")).unwrap();
        assert!((g - -20.0 * 0.95f32.log10()).abs() < 1e-4, "{g}");
    }
}

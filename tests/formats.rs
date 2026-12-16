//! Formatos extras de ponta a ponta: DSF gerado por um modulador sigma-delta e CUE sheets
//! (varredura da biblioteca, trecho tocado pelo motor, posição relativa, gapless e loudness).
//! Os testes que tocam som são ignorados automaticamente em máquinas sem saída de áudio.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aurora_player::audio::{AudioEngine, EngineEvent};
use aurora_player::formats::Media;
use aurora_player::library::{self, ScanProgress};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aurora-formats-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_wav(path: &Path, secs: f32, amplitude: f32) {
    let rate = 44_100u32;
    let n = (rate as f32 * secs) as u32;
    let mut data = Vec::with_capacity(44 + n as usize * 4);
    let push32 = |d: &mut Vec<u8>, v: u32| d.extend_from_slice(&v.to_le_bytes());
    let push16 = |d: &mut Vec<u8>, v: u16| d.extend_from_slice(&v.to_le_bytes());
    data.extend_from_slice(b"RIFF");
    push32(&mut data, 36 + n * 4);
    data.extend_from_slice(b"WAVEfmt ");
    push32(&mut data, 16);
    push16(&mut data, 1);
    push16(&mut data, 2);
    push32(&mut data, rate);
    push32(&mut data, rate * 4);
    push16(&mut data, 4);
    push16(&mut data, 16);
    data.extend_from_slice(b"data");
    push32(&mut data, n * 4);
    for i in 0..n {
        let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin() * amplitude;
        let v = (s * i16::MAX as f32) as i16 as u16;
        push16(&mut data, v);
        push16(&mut data, v);
    }
    std::fs::write(path, data).unwrap();
}

/// DSF estéreo DSD64 com uma senoide de 1 kHz modulada em sigma-delta de 2ª ordem.
fn write_dsf(path: &Path, secs: f64, amplitude: f64) {
    let rate = 2_822_400u32;
    let n = (rate as f64 * secs) as usize;
    let (mut i1, mut i2, mut y) = (0.0f64, 0.0f64, 0.0f64);
    let mut bytes = vec![0u8; n / 8];
    for i in 0..n / 8 * 8 {
        let x = amplitude * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / rate as f64).sin();
        i1 += x - y;
        i2 += i1 - y;
        y = if i2 >= 0.0 { 1.0 } else { -1.0 };
        if y > 0.0 {
            bytes[i / 8] |= 1 << (i % 8); // LSB primeiro
        }
    }
    let bs = 4096;
    let mut data = Vec::new();
    for block in bytes.chunks(bs) {
        for _channel in 0..2 {
            let mut b = block.to_vec();
            b.resize(bs, 0x69);
            data.extend(b);
        }
    }
    let mut f = Vec::new();
    let data_chunk = 12 + data.len() as u64;
    f.extend(b"DSD ");
    f.extend(28u64.to_le_bytes());
    f.extend((28 + 52 + data_chunk).to_le_bytes());
    f.extend(0u64.to_le_bytes());
    f.extend(b"fmt ");
    f.extend(52u64.to_le_bytes());
    for v in [1u32, 0, 2, 2, rate, 1] {
        f.extend(v.to_le_bytes());
    }
    f.extend(((n / 8 * 8) as u64).to_le_bytes());
    f.extend((bs as u32).to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(b"data");
    f.extend(data_chunk.to_le_bytes());
    f.extend(data);
    std::fs::write(path, f).unwrap();
}

fn engine() -> Option<AudioEngine> {
    let mut engine = AudioEngine::new();
    if engine.device_error.is_some() {
        eprintln!("sem dispositivo de áudio ({:?}); teste ignorado", engine.device_error);
        return None;
    }
    engine.set_volume(0.0);
    Some(engine)
}

fn wait_event(engine: &mut AudioEngine, secs: f64) -> Option<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < deadline {
        if let Some(e) = engine.poll() {
            return Some(e);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn segment(file: &Path, start_ms: u64, end_ms: Option<u64>) -> Media {
    Media {
        file: file.to_path_buf(),
        start: Duration::from_millis(start_ms),
        end: end_ms.map(Duration::from_millis),
    }
}

#[test]
fn scan_splits_cue_into_virtual_tracks() {
    let dir = temp_dir("scan");
    // SAFETY: os testes deste arquivo só leem essa variável (o cache de capas vai para o temporário).
    unsafe { std::env::set_var("AURORA_DATA_DIR", dir.join("data")) };
    let wav = dir.join("CDImage.wav");
    write_wav(&wav, 3.0, 0.3);
    write_wav(&dir.join("avulsa.wav"), 0.5, 0.3);
    std::fs::write(
        dir.join("CDImage.cue"),
        "PERFORMER \"Banda\"\nTITLE \"Disco\"\nREM DATE 1999\nFILE \"CDImage.wav\" WAVE\n\
         TRACK 01 AUDIO\n TITLE \"Um\"\n INDEX 01 00:00:00\n\
         TRACK 02 AUDIO\n TITLE \"Dois\"\n INDEX 00 00:00:60\n INDEX 01 00:01:00\n\
         TRACK 03 AUDIO\n TITLE \"Três\"\n INDEX 01 00:02:00\n",
    )
    .unwrap();

    let tracks = library::scan(std::slice::from_ref(&dir), &HashMap::new(), Arc::new(ScanProgress::default()));
    assert_eq!(tracks.len(), 4, "{:?}", tracks.iter().map(|t| &t.path).collect::<Vec<_>>());
    let lib = library::Library::from_tracks(tracks.clone());
    assert!(!lib.by_path.contains_key(&wav), "o arquivo inteiro não deve aparecer");
    let two = &lib.tracks[lib.by_path[&dir.join("CDImage.wav#02")]];
    assert_eq!(two.title, "Dois");
    assert_eq!(two.artist, "Banda");
    assert_eq!(two.album, "Disco");
    assert_eq!(two.year, Some(1999));
    assert_eq!(two.track_no, Some(2));
    assert_eq!(two.file_path(), wav);
    assert_eq!((two.cue_start_ms, two.cue_end_ms, two.duration_ms), (Some(1000), Some(2000), 1000));
    let three = &lib.tracks[lib.by_path[&dir.join("CDImage.wav#03")]];
    assert_eq!((three.cue_start_ms, three.cue_end_ms, three.duration_ms), (Some(2000), None, 1000));

    // Segunda varredura reaproveita as faixas (inclusive dados medidos depois).
    let mut previous: HashMap<PathBuf, _> = tracks.into_iter().map(|t| (t.path.clone(), t)).collect();
    previous.get_mut(&dir.join("CDImage.wav#02")).unwrap().loudness_lufs = Some(-20.0);
    let again = library::scan(std::slice::from_ref(&dir), &previous, Arc::new(ScanProgress::default()));
    assert_eq!(again.len(), 4);
    assert!(again.iter().any(|t| t.loudness_lufs == Some(-20.0)));

    // Sem o .cue, o arquivo volta a ser uma faixa só.
    std::fs::remove_file(dir.join("CDImage.cue")).unwrap();
    let previous: HashMap<PathBuf, _> = again.into_iter().map(|t| (t.path.clone(), t)).collect();
    let plain = library::scan(std::slice::from_ref(&dir), &previous, Arc::new(ScanProgress::default()));
    assert_eq!(plain.len(), 2);
    assert!(plain.iter().any(|t| t.path == wav && !t.is_cue()));

    // Loudness de um trecho: mede só o trecho.
    let m = aurora_player::loudness::analyze(segment(&wav, 1000, Some(2000))).unwrap();
    let whole = aurora_player::loudness::analyze(&wav).unwrap();
    assert!((m.lufs - whole.lufs).abs() < 0.5, "{m:?} {whole:?}");
}

#[test]
fn dsf_metadata_and_loudness() {
    let dir = temp_dir("dsf-meta");
    let dsf = dir.join("faixa.dsf");
    write_dsf(&dsf, 1.0, 0.5);
    let track = library::read_track(&dsf, 0, &dir, &mut HashMap::new());
    assert_eq!(track.format, "DSF");
    assert_eq!(track.sample_rate, Some(2_822_400));
    assert_eq!(track.channels, Some(2));
    assert_eq!(track.duration_ms, 1000);
    assert_eq!(track.quality_label(), "DSF · DSD64 · 2.8 MHz");
    assert!(library::is_audio(&dsf));

    // Mesma senoide em PCM e em DSD: loudness praticamente igual.
    let wav = dir.join("ref.wav");
    write_wav(&wav, 1.0, 0.5);
    let d = aurora_player::loudness::analyze(&dsf).unwrap();
    let w = aurora_player::loudness::analyze(&wav).unwrap();
    assert!((d.lufs - w.lufs).abs() < 0.5, "DSD {d:?} vs PCM {w:?}");
}

#[test]
fn dsf_plays_seeks_and_finishes() {
    let Some(mut engine) = engine() else { return };
    let dir = temp_dir("dsf-play");
    let dsf = dir.join("faixa.dsf");
    write_dsf(&dsf, 1.5, 0.5);
    engine.load(&dsf, Duration::ZERO, false, None).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(engine.position() > Duration::from_millis(100), "{:?}", engine.position());
    engine.seek(Duration::from_millis(1200));
    std::thread::sleep(Duration::from_millis(50));
    assert!(engine.position() >= Duration::from_millis(1100), "{:?}", engine.position());
    assert_eq!(wait_event(&mut engine, 3.0), Some(EngineEvent::Ended));
}

#[test]
fn cue_segment_position_is_relative_and_stops_at_end() {
    let Some(mut engine) = engine() else { return };
    let dir = temp_dir("cue-play");
    let wav = dir.join("img.wav");
    write_wav(&wav, 4.0, 0.3);
    engine.load(segment(&wav, 1000, Some(2500)), Duration::ZERO, false, None).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let pos = engine.position();
    assert!(pos > Duration::from_millis(100) && pos < Duration::from_millis(800), "posição relativa: {pos:?}");

    // Seek relativo ao início da faixa: 1,0 s da faixa = 2,0 s do arquivo; sobra 0,5 s.
    engine.seek(Duration::from_millis(1000));
    let sought = Instant::now();
    std::thread::sleep(Duration::from_millis(50));
    let pos = engine.position();
    assert!(pos >= Duration::from_millis(950) && pos < Duration::from_millis(1400), "{pos:?}");
    assert_eq!(wait_event(&mut engine, 3.0), Some(EngineEvent::Ended));
    // Parou no fim do trecho, não no fim do arquivo (que estaria 2 s adiante).
    assert!(sought.elapsed() < Duration::from_millis(1300), "{:?}", sought.elapsed());

    // Começar no meio da faixa (retomar a sessão) também é relativo.
    engine.load(segment(&wav, 1000, Some(2500)), Duration::from_millis(1200), false, None).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let pos = engine.position();
    assert!(pos >= Duration::from_millis(1150) && pos < Duration::from_millis(1500), "{pos:?}");
}

#[test]
fn consecutive_cue_tracks_are_gapless() {
    let Some(mut engine) = engine() else { return };
    let dir = temp_dir("cue-gapless");
    let wav = dir.join("img.wav");
    write_wav(&wav, 2.0, 0.3);
    engine.load(segment(&wav, 0, Some(700)), Duration::ZERO, false, None).unwrap();
    engine.queue_gapless(segment(&wav, 700, None), None).unwrap();
    let started = Instant::now();
    assert_eq!(wait_event(&mut engine, 3.0), Some(EngineEvent::Advanced));
    assert!(started.elapsed() < Duration::from_millis(1000), "{:?}", started.elapsed());
    assert!(engine.position() < Duration::from_millis(400), "{:?}", engine.position());
    assert_eq!(wait_event(&mut engine, 3.0), Some(EngineEvent::Ended));
    // A segunda faixa vai até o fim do arquivo (1,3 s).
    assert!(started.elapsed() > Duration::from_millis(1700), "{:?}", started.elapsed());
}

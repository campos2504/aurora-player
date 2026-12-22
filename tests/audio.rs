//! Toca arquivos WAV gerados na hora, com volume zero, e confere posição, seek, fim de faixa,
//! gapless, crossfade, velocidade e a medição de loudness.
//! É ignorado automaticamente em máquinas sem dispositivo de saída (ex.: CI).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use aurora_player::audio::{AudioEngine, EngineEvent};

fn write_wav(name: &str, secs: f32, amplitude: f32) -> PathBuf {
    let path = std::env::temp_dir().join(format!("aurora-test-{}-{name}.wav", std::process::id()));
    let rate = 44_100u32;
    let n = (rate as f32 * secs) as u32;
    let mut data = Vec::with_capacity(44 + n as usize * 2);
    let push32 = |d: &mut Vec<u8>, v: u32| d.extend_from_slice(&v.to_le_bytes());
    let push16 = |d: &mut Vec<u8>, v: u16| d.extend_from_slice(&v.to_le_bytes());
    data.extend_from_slice(b"RIFF");
    push32(&mut data, 36 + n * 2);
    data.extend_from_slice(b"WAVEfmt ");
    push32(&mut data, 16);
    push16(&mut data, 1);
    push16(&mut data, 1);
    push32(&mut data, rate);
    push32(&mut data, rate * 2);
    push16(&mut data, 2);
    push16(&mut data, 16);
    data.extend_from_slice(b"data");
    push32(&mut data, n * 2);
    for i in 0..n {
        let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin() * amplitude;
        push16(&mut data, (s * i16::MAX as f32) as i16 as u16);
    }
    std::fs::write(&path, data).unwrap();
    path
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

fn wait_event(engine: &mut AudioEngine, secs: u64) -> Option<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if let Some(e) = engine.poll() {
            return Some(e);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

#[test]
fn plays_seeks_and_finishes() {
    let Some(mut engine) = engine() else { return };
    let path = write_wav("basic", 1.5, 0.3);
    engine.load(&path, Duration::ZERO, false, None).unwrap();
    assert!(engine.is_loaded());
    let d = engine.current_duration().expect("duração do decodificador");
    assert!(d.abs_diff(Duration::from_millis(1500)) < Duration::from_millis(20), "{d:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(engine.position() > Duration::from_millis(100), "posição não avançou: {:?}", engine.position());

    engine.seek(Duration::from_millis(1200));
    std::thread::sleep(Duration::from_millis(50));
    assert!(engine.position() >= Duration::from_millis(1100));

    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Ended));
    assert!(!engine.is_loaded());
    assert_eq!(engine.current_duration(), None);
}

#[test]
fn speed_keeps_position_in_track_time() {
    let Some(mut engine) = engine() else { return };
    let path = write_wav("speed", 6.0, 0.3);
    engine.load(&path, Duration::ZERO, false, None).unwrap();
    engine.set_speed(2.0);
    std::thread::sleep(Duration::from_millis(500));
    let pos = engine.position();
    // Meio segundo real em 2× é ~1 s da faixa (a barra de progresso e o scrobble contam isso).
    assert!(pos > Duration::from_millis(800) && pos < Duration::from_millis(1300), "{pos:?}");

    engine.seek(Duration::from_secs(4));
    std::thread::sleep(Duration::from_millis(50));
    assert!(engine.position() >= Duration::from_millis(4000), "{:?}", engine.position());
    let start = Instant::now();
    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Ended));
    // Os 2 s restantes em 2× acabam em ~1 s.
    assert!(start.elapsed() < Duration::from_millis(1600), "{:?}", start.elapsed());
}

#[test]
fn gapless_advances_without_ending() {
    let Some(mut engine) = engine() else { return };
    let a = write_wav("gap-a", 0.6, 0.3);
    let b = write_wav("gap-b", 0.6, 0.3);
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    engine.queue_gapless(&b, Some(-3.0)).unwrap();
    assert!(engine.has_queued());
    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Advanced));
    assert!(engine.is_loaded());
    assert!(
        engine.current_duration().is_some_and(|d| d.abs_diff(Duration::from_millis(600)) < Duration::from_millis(20))
    );
    // A posição recomeça para a faixa nova.
    assert!(engine.position() < Duration::from_millis(400), "{:?}", engine.position());
    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Ended));
}

/// O mixer do rodio não relê a taxa na emenda: outra taxa precisa de um `load` novo.
#[test]
fn gapless_refuses_a_different_sample_rate() {
    let Some(mut engine) = engine() else { return };
    let a = write_wav("rate-a", 0.5, 0.3);
    let b = write_wav("rate-b", 0.5, 0.3);
    let mut data = std::fs::read(&b).unwrap();
    data[24..28].copy_from_slice(&48_000u32.to_le_bytes());
    data[28..32].copy_from_slice(&96_000u32.to_le_bytes());
    std::fs::write(&b, data).unwrap();
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    assert!(!engine.queue_gapless(&b, None).unwrap());
    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Ended));
    // Depois de um crossfade, vale o formato da faixa que entrou.
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    engine.crossfade_to(&b, 0.1, None).unwrap();
    assert!(!engine.queue_gapless(&a, None).unwrap());
    assert!(engine.queue_gapless(&b, None).unwrap());
    engine.stop();
}

#[test]
fn crossfade_switches_tracks() {
    let Some(mut engine) = engine() else { return };
    let a = write_wav("xf-a", 2.0, 0.3);
    let b = write_wav("xf-b", 1.2, 0.3);
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    engine.crossfade_to(&b, 0.5, None).unwrap();
    // A duração passa a ser a da faixa que entrou.
    assert!(
        engine.current_duration().is_some_and(|d| d.abs_diff(Duration::from_millis(1200)) < Duration::from_millis(20))
    );
    std::thread::sleep(Duration::from_millis(150));
    assert!(engine.is_loaded());
    // A posição agora é a da faixa que entrou.
    assert!(engine.position() < Duration::from_millis(400), "{:?}", engine.position());
    // A faixa que saiu não gera evento; só o fim da nova.
    assert_eq!(wait_event(&mut engine, 4), Some(EngineEvent::Ended));
}

#[test]
fn measures_loudness_of_files() {
    let loud = write_wav("lufs-loud", 3.0, 0.5);
    let quiet = write_wav("lufs-quiet", 3.0, 0.05);
    let l = aurora_player::loudness::analyze(&loud).unwrap();
    let q = aurora_player::loudness::analyze(&quiet).unwrap();
    assert!((l.lufs - q.lufs - 20.0).abs() < 0.6, "{l:?} {q:?}");
    let gain = aurora_player::loudness::gain_for(q.lufs, Some(q.peak));
    assert!(gain > 0.0, "faixa baixa deve ganhar volume: {gain}");
}

#[test]
fn cancelled_gapless_track_never_plays() {
    let Some(mut engine) = engine() else { return };
    let a = write_wav("cancel-a", 0.5, 0.3);
    let b = write_wav("cancel-b", 0.5, 0.3);
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    engine.queue_gapless(&b, None).unwrap();
    engine.cancel_queued();
    assert!(!engine.has_queued());
    // Sem a faixa enfileirada, o fim da atual é um `Ended` (o app escolhe a próxima).
    assert_eq!(wait_event(&mut engine, 3), Some(EngineEvent::Ended));
}

#[test]
fn late_poll_reports_advance_before_end() {
    let Some(mut engine) = engine() else { return };
    let a = write_wav("late-a", 0.3, 0.3);
    let b = write_wav("late-b", 0.05, 0.3);
    engine.load(&a, Duration::ZERO, false, None).unwrap();
    engine.queue_gapless(&b, None).unwrap();
    // Simula a interface travada: só consulta depois que as duas faixas acabaram.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(engine.poll(), Some(EngineEvent::Advanced));
    assert_eq!(engine.poll(), Some(EngineEvent::Ended));
    assert_eq!(engine.poll(), None);
}

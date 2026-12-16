//! Toca um arquivo WAV gerado na hora, com volume zero, e confere posição, seek e fim da faixa.
//! É ignorado automaticamente em máquinas sem dispositivo de saída (ex.: CI).

use std::time::{Duration, Instant};

use aurora_player::audio::AudioEngine;

fn write_wav(path: &std::path::Path, secs: f32) {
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
        let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin() * 0.3;
        push16(&mut data, (s * i16::MAX as f32) as i16 as u16);
    }
    std::fs::write(path, data).unwrap();
}

#[test]
fn plays_seeks_and_finishes() {
    let mut engine = AudioEngine::new();
    if engine.device_error.is_some() {
        eprintln!("sem dispositivo de áudio; teste ignorado");
        return;
    }
    let path = std::env::temp_dir().join(format!("aurora-test-{}.wav", std::process::id()));
    write_wav(&path, 1.5);

    engine.set_volume(0.0);
    engine.load(&path, Duration::ZERO, false).unwrap();
    assert!(engine.is_loaded());
    std::thread::sleep(Duration::from_millis(300));
    assert!(engine.position() > Duration::from_millis(100), "posição não avançou: {:?}", engine.position());

    engine.seek(Duration::from_millis(1200));
    std::thread::sleep(Duration::from_millis(50));
    assert!(engine.position() >= Duration::from_millis(1100));

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut finished = false;
    while Instant::now() < deadline {
        if engine.take_finished() {
            finished = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(finished, "fim da faixa não detectado");
    let _ = std::fs::remove_file(path);
}

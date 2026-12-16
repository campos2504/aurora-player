//! Saída de áudio com dispositivo real: modo bit-perfect (stream na taxa da faixa) e volta ao
//! padrão quando o dispositivo escolhido não existe. Ignorado em máquinas sem saída (ex.: CI).

use std::path::PathBuf;
use std::time::Duration;

use aurora_player::audio::AudioEngine;
use rodio::cpal::traits::{DeviceTrait, HostTrait};

/// Os testes rodam em série: no macOS, mudar a taxa do aparelho (bit-perfect) invalida os
/// outros streams abertos nele.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn write_wav(name: &str, rate: u32, secs: f32) -> PathBuf {
    let path = std::env::temp_dir().join(format!("aurora-out-{}-{name}.wav", std::process::id()));
    let n = (rate as f32 * secs) as u32;
    let mut d = Vec::new();
    let p32 = |d: &mut Vec<u8>, v: u32| d.extend_from_slice(&v.to_le_bytes());
    let p16 = |d: &mut Vec<u8>, v: u16| d.extend_from_slice(&v.to_le_bytes());
    d.extend_from_slice(b"RIFF");
    p32(&mut d, 36 + n * 4);
    d.extend_from_slice(b"WAVEfmt ");
    p32(&mut d, 16);
    p16(&mut d, 1);
    p16(&mut d, 2);
    p32(&mut d, rate);
    p32(&mut d, rate * 4);
    p16(&mut d, 4);
    p16(&mut d, 16);
    d.extend_from_slice(b"data");
    p32(&mut d, n * 4);
    d.resize(d.len() + n as usize * 4, 0);
    std::fs::write(&path, d).unwrap();
    path
}

fn default_supports(rate: u32) -> bool {
    rodio::cpal::default_host()
        .default_output_device()
        .and_then(|d| d.supported_output_configs().ok())
        .is_some_and(|mut c| c.any(|r| r.min_sample_rate() <= rate && rate <= r.max_sample_rate() && r.channels() >= 2))
}

#[test]
fn bit_perfect_follows_track_rate() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut engine = AudioEngine::with_output(None, true);
    if engine.device_error.is_some() {
        eprintln!("sem dispositivo de áudio; teste ignorado");
        return;
    }
    engine.set_volume(0.0);
    for rate in [44_100, 48_000] {
        let path = write_wav(&format!("bp-{rate}"), rate, 0.5);
        engine.load(&path, Duration::ZERO, false, None).unwrap();
        let out = engine.output().expect("saída aberta").clone();
        if default_supports(rate) {
            assert_eq!(out.sample_rate, rate, "stream deveria abrir em {rate} Hz: {out:?}");
            assert!(engine.is_bit_perfect_now());
        } else {
            eprintln!("dispositivo padrão não aceita {rate} Hz; seguindo com {out:?}");
            assert!(!engine.is_bit_perfect_now());
        }
        std::thread::sleep(Duration::from_millis(150));
        assert!(engine.position() > Duration::ZERO);
    }
}

#[test]
fn missing_device_falls_back_to_default() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut engine = AudioEngine::with_output(Some("Aurora — dispositivo que não existe".into()), false);
    if engine.device_error.is_some() {
        eprintln!("sem dispositivo de áudio; teste ignorado");
        return;
    }
    assert!(engine.output().is_some_and(|o| o.fell_back));
    engine.set_volume(0.0);
    let path = write_wav("fallback", 44_100, 0.5);
    engine.load(&path, Duration::ZERO, false, None).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert!(engine.position() > Duration::ZERO);

    // Voltar para o padrão do sistema reabre sem a marca de troca.
    engine.set_output(None, false).unwrap();
    assert!(engine.output().is_some_and(|o| !o.fell_back));
    assert!(!engine.is_loaded(), "trocar de saída descarta a faixa; o app a recarrega");
}

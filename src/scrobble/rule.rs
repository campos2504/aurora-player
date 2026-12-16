//! Regra de scrobble (padrão do Last.fm, também usada pelo ListenBrainz): a faixa precisa ter
//! mais de 30 s e ter sido ouvida por metade da duração ou 4 minutos, o que vier primeiro.
//!
//! Conta o tempo realmente ouvido: a cada tick soma o quanto a posição andou, desde que o
//! avanço seja compatível com o tempo que passou. Saltos para frente (busca) e o tempo em pausa
//! não contam.

use std::time::Instant;

use super::{Scrobble, TrackInfo};

/// Faixas com até 30 s nunca contam.
pub const MIN_TRACK_MS: u64 = 30_000;
/// Teto do tempo exigido (4 minutos).
pub const MAX_REQUIRED_MS: u64 = 240_000;
/// Avanço máximo da posição por unidade de tempo real (velocidade máxima de reprodução é 3×).
const MAX_RATE: u64 = 4;
/// Folga para atrasos do tick e atualizações da posição do Chromecast.
const SLACK_MS: u64 = 300;
/// Um tick nunca vale mais que isso (ex.: o computador dormiu tocando).
const MAX_TICK_MS: u64 = 2_000;

/// Quanto é preciso ouvir de uma faixa com essa duração (`None` = nunca conta).
/// Sem duração conhecida, exige os 4 minutos.
pub fn required_ms(duration_ms: u64) -> Option<u64> {
    match duration_ms {
        0 => Some(MAX_REQUIRED_MS),
        d if d <= MIN_TRACK_MS => None,
        d => Some((d / 2).min(MAX_REQUIRED_MS)),
    }
}

/// Acompanha uma reprodução da faixa atual.
#[derive(Debug)]
pub struct PlayTracker {
    pub track: TrackInfo,
    /// Início da reprodução (segundos Unix).
    pub started_at: u64,
    listened_ms: u64,
    last_pos_ms: Option<u64>,
    last_tick: Option<Instant>,
    submitted: bool,
}

impl PlayTracker {
    pub fn new(track: TrackInfo, started_at: u64) -> Self {
        Self { track, started_at, listened_ms: 0, last_pos_ms: None, last_tick: None, submitted: false }
    }

    pub fn listened_ms(&self) -> u64 {
        self.listened_ms
    }

    pub fn submitted(&self) -> bool {
        self.submitted
    }

    /// Versão com relógio real de [`Self::advance`].
    pub fn tick(&mut self, pos_ms: u64, playing: bool) -> Option<Scrobble> {
        let now = Instant::now();
        let elapsed = self.last_tick.map_or(0, |t| now.duration_since(t).as_millis() as u64);
        self.last_tick = Some(now);
        self.advance(pos_ms, playing, elapsed)
    }

    /// Registra a posição atual; `elapsed_ms` é o tempo real desde a chamada anterior.
    /// Devolve o scrobble (uma única vez) quando a regra for cumprida.
    pub fn advance(&mut self, pos_ms: u64, playing: bool, elapsed_ms: u64) -> Option<Scrobble> {
        if playing && let Some(last) = self.last_pos_ms {
            let delta = pos_ms.saturating_sub(last);
            let allowed = elapsed_ms.min(MAX_TICK_MS) * MAX_RATE + SLACK_MS;
            if delta <= allowed {
                self.listened_ms += delta;
            }
        }
        self.last_pos_ms = Some(pos_ms);
        if self.submitted {
            return None;
        }
        let required = required_ms(self.track.duration_ms)?;
        if self.listened_ms >= required {
            self.submitted = true;
            return Some(Scrobble { track: self.track.clone(), listened_at: self.started_at });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(duration_ms: u64) -> TrackInfo {
        TrackInfo {
            artist: "Artista".into(),
            title: "Faixa".into(),
            album: String::new(),
            album_artist: String::new(),
            duration_ms,
            track_no: None,
        }
    }

    /// Toca de `from` por `secs` segundos em ticks de 33 ms; devolve o scrobble, se houver.
    fn play(t: &mut PlayTracker, from: u64, secs: u64) -> (u64, Option<Scrobble>) {
        let mut pos = from;
        let mut out = None;
        let _ = t.advance(pos, true, 0);
        for _ in 0..(secs * 1000 / 33) {
            pos += 33;
            if let Some(s) = t.advance(pos, true, 33) {
                out = Some(s);
            }
        }
        (pos, out)
    }

    #[test]
    fn required_time() {
        assert_eq!(required_ms(30_000), None);
        assert_eq!(required_ms(20_000), None);
        assert_eq!(required_ms(60_000), Some(30_000));
        assert_eq!(required_ms(600_000), Some(240_000));
        assert_eq!(required_ms(0), Some(240_000));
    }

    #[test]
    fn half_of_short_track() {
        let mut t = PlayTracker::new(info(100_000), 1_700_000_000);
        let (_, s) = play(&mut t, 0, 49);
        assert!(s.is_none());
        let (_, s) = play(&mut t, 49 * 1000, 2);
        let s = s.expect("deveria contar com metade da faixa");
        assert_eq!(s.listened_at, 1_700_000_000);
        // Só uma vez.
        let (_, again) = play(&mut t, 60_000, 30);
        assert!(again.is_none());
        assert!(t.submitted());
    }

    #[test]
    fn four_minutes_cap() {
        let mut t = PlayTracker::new(info(20 * 60_000), 0);
        let (_, s) = play(&mut t, 0, 239);
        assert!(s.is_none());
        let (_, s) = play(&mut t, 239_000, 2);
        assert!(s.is_some());
    }

    #[test]
    fn short_tracks_never_count() {
        let mut t = PlayTracker::new(info(29_000), 0);
        let (_, s) = play(&mut t, 0, 29);
        assert!(s.is_none());
        assert!(t.listened_ms() > 28_000);
    }

    #[test]
    fn seeking_forward_does_not_count() {
        let mut t = PlayTracker::new(info(200_000), 0);
        let (pos, _) = play(&mut t, 0, 10);
        // Busca para 150 s: o salto não é tempo ouvido.
        assert!(t.advance(150_000, true, 33).is_none());
        assert!(t.listened_ms() < 11_000, "ouvido: {}", t.listened_ms());
        let (_, s) = play(&mut t, 150_000, 20);
        assert!(s.is_none(), "só ~30 s ouvidos de 100 s exigidos (pos antes da busca: {pos})");
        // Voltar também não soma nada.
        assert!(t.advance(5_000, true, 33).is_none());
        let before = t.listened_ms();
        let (_, s) = play(&mut t, 5_000, 75);
        assert!(s.is_some());
        assert!(t.listened_ms() >= before + 70_000);
    }

    #[test]
    fn pause_does_not_count() {
        let mut t = PlayTracker::new(info(100_000), 0);
        play(&mut t, 0, 20);
        let listened = t.listened_ms();
        // Pausado por muito tempo (posição parada); depois uma busca durante a pausa.
        for _ in 0..1000 {
            assert!(t.advance(20_000, false, 33).is_none());
        }
        assert!(t.advance(90_000, false, 33).is_none());
        assert_eq!(t.listened_ms(), listened);
        // Retomar a partir da nova posição conta normalmente.
        let (_, s) = play(&mut t, 90_000, 10);
        assert!(s.is_none());
        assert!(t.listened_ms() >= listened + 9_900);
    }

    #[test]
    fn faster_speed_counts_content_time() {
        let mut t = PlayTracker::new(info(100_000), 0);
        let mut pos = 0;
        t.advance(pos, true, 0);
        let mut got = None;
        // 2×: 66 ms de música por tick de 33 ms; 25 s reais = 50 s de música.
        for _ in 0..(25_500 / 33) {
            pos += 66;
            got = got.or(t.advance(pos, true, 33));
        }
        assert!(got.is_some());
    }

    #[test]
    fn stalled_ui_tick_is_capped() {
        let mut t = PlayTracker::new(info(100_000), 0);
        t.advance(0, true, 0);
        // Um tick que demorou 1 s de verdade, com a posição andando 1 s: conta.
        t.advance(1_000, true, 1_000);
        assert_eq!(t.listened_ms(), 1_000);
        // Um "tick" de 1 h (o computador dormiu) com salto de 60 s: não conta.
        t.advance(61_000, true, 3_600_000);
        assert_eq!(t.listened_ms(), 1_000);
    }
}

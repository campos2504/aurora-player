//! Reprodução sem interface: fila, faixa atual, transições (gapless e crossfade), timer de sono
//! e as decisões de "próxima faixa". O som sai por um [`Output`] (o [`AudioEngine`] no app,
//! um falso nos testes); o que muda para a interface volta como [`PlaybackEvent`].

use std::time::{Duration, Instant};

use anyhow::Result;

use crate::audio::{AudioEngine, EngineEvent};
use crate::formats::Media;
use crate::library::{Library, TrackIx, TrackRemap};
use crate::loudness;
use crate::queue::Queue;
use crate::state::{Normalization, PersistedState};

/// Tentativas seguidas de faixas que não abrem antes de desistir de pular para a próxima.
pub const MAX_FAILURES: usize = 5;
/// "Anterior" depois de tanto tempo de faixa volta ao começo dela.
pub const RESTART_AFTER_MS: u64 = 3000;
/// Janela antes do fim em que a próxima faixa é preparada (gapless).
const GAPLESS_WINDOW_MS: u64 = 6_000;

/// Saída de áudio vista pela reprodução.
pub trait Output {
    fn load(&mut self, media: Media, start: Duration, paused: bool, gain_db: Option<f32>) -> Result<()>;
    /// Enfileira a próxima faixa no mesmo deck; `false` se não deu (formato diferente etc.).
    fn queue_gapless(&mut self, media: Media, gain_db: Option<f32>) -> Result<bool>;
    fn cancel_queued(&mut self);
    fn crossfade_to(&mut self, media: Media, secs: f32, gain_db: Option<f32>) -> Result<()>;
    fn poll(&mut self) -> Option<EngineEvent>;
    fn play(&mut self);
    fn pause(&mut self);
    fn stop(&mut self);
    fn seek(&mut self, pos: Duration);
    fn position(&self) -> Duration;
    fn current_duration(&self) -> Option<Duration>;
    fn is_loaded(&self) -> bool;
    fn is_paused(&self) -> bool;
}

impl Output for AudioEngine {
    fn load(&mut self, media: Media, start: Duration, paused: bool, gain_db: Option<f32>) -> Result<()> {
        AudioEngine::load(self, media, start, paused, gain_db)
    }
    fn queue_gapless(&mut self, media: Media, gain_db: Option<f32>) -> Result<bool> {
        AudioEngine::queue_gapless(self, media, gain_db)
    }
    fn cancel_queued(&mut self) {
        AudioEngine::cancel_queued(self)
    }
    fn crossfade_to(&mut self, media: Media, secs: f32, gain_db: Option<f32>) -> Result<()> {
        AudioEngine::crossfade_to(self, media, secs, gain_db)
    }
    fn poll(&mut self) -> Option<EngineEvent> {
        AudioEngine::poll(self)
    }
    fn play(&mut self) {
        AudioEngine::play(self)
    }
    fn pause(&mut self) {
        AudioEngine::pause(self)
    }
    fn stop(&mut self) {
        AudioEngine::stop(self)
    }
    fn seek(&mut self, pos: Duration) {
        AudioEngine::seek(self, pos)
    }
    fn position(&self) -> Duration {
        AudioEngine::position(self)
    }
    fn current_duration(&self) -> Option<Duration> {
        AudioEngine::current_duration(self)
    }
    fn is_loaded(&self) -> bool {
        AudioEngine::is_loaded(self)
    }
    fn is_paused(&self) -> bool {
        AudioEngine::is_paused(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SleepTimer {
    At(Instant),
    EndOfTrack,
}

/// O que já foi preparado para a troca de faixa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// Próxima faixa enfileirada no mesmo deck.
    Gapless(TrackIx),
    /// Não deu para preparar; a troca acontece normalmente no fim.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NowPlaying {
    pub track: TrackIx,
    /// A reprodução desta vez já entrou nas estatísticas.
    pub counted: bool,
}

/// Ajustes do usuário que a reprodução consulta.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaybackConfig {
    pub normalization: Normalization,
    pub crossfade_secs: f32,
    pub crossfade_skip_album: bool,
    pub bit_perfect: bool,
    /// Velocidade da reprodução (1.0 no bit-perfect).
    pub speed: f32,
}

impl PlaybackConfig {
    pub fn from_state(st: &PersistedState) -> Self {
        Self {
            normalization: st.normalization,
            crossfade_secs: st.crossfade_secs,
            crossfade_skip_album: st.crossfade_skip_album,
            bit_perfect: st.bit_perfect,
            speed: if st.bit_perfect { 1.0 } else { st.speed },
        }
    }
}

/// Mudanças que a interface precisa refletir.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    /// Uma faixa virou a atual (carregada, por crossfade ou pela fila gapless).
    TrackChanged { track: TrackIx, start: Duration, playing: bool },
    /// Uma faixa não abriu.
    Failed { title: String, error: String },
}

/// O que fazer quando a faixa atual termina.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackEnd {
    /// O timer de sono pedia para parar no fim desta faixa (e foi desligado).
    SleepStop,
    /// Tocar esta faixa (a seguinte, ou a mesma com repetir-uma).
    Play(TrackIx),
    /// Fim da fila.
    Finished,
}

pub struct Playback<O: Output = AudioEngine> {
    pub output: O,
    pub queue: Queue,
    pub now: Option<NowPlaying>,
    pub transition: Option<Transition>,
    pub sleep: Option<SleepTimer>,
    failures: usize,
}

impl<O: Output> Playback<O> {
    pub fn new(output: O, queue: Queue) -> Self {
        Self { output, queue, now: None, transition: None, sleep: None, failures: 0 }
    }

    pub fn current(&self) -> Option<TrackIx> {
        self.now.as_ref().map(|n| n.track)
    }

    /// Tocando de verdade na saída local (carregada e não pausada).
    pub fn is_playing_locally(&self) -> bool {
        self.output.is_loaded() && !self.output.is_paused()
    }

    pub fn position_ms(&self) -> u64 {
        self.output.position().as_millis() as u64
    }

    /// Mais uma faixa que não abriu; `true` enquanto ainda vale pular para a próxima.
    pub fn note_failure(&mut self) -> bool {
        self.failures += 1;
        self.failures < MAX_FAILURES
    }

    pub fn reset_failures(&mut self) {
        self.failures = 0;
    }

    /// A faixa vira a atual (ainda não contada nas estatísticas).
    pub fn set_current(&mut self, track: TrackIx) {
        self.now = Some(NowPlaying { track, counted: false });
    }

    /// Carrega e (se não `paused`) toca a faixa. Se ela não abrir, pula para as seguintes
    /// (até [`MAX_FAILURES`] seguidas).
    pub fn start_track(
        &mut self,
        lib: &Library,
        cfg: &PlaybackConfig,
        track: TrackIx,
        start: Duration,
        paused: bool,
    ) -> Vec<PlaybackEvent> {
        let mut events = Vec::new();
        let (mut next, mut start) = (Some(track), start);
        while let Some(idx) = next.take() {
            let Some(t) = lib.get(idx) else { break };
            self.transition = None;
            let gain = loudness::normalization_gain(lib, cfg.normalization, idx);
            match self.output.load(t.media(), start, paused, gain) {
                Ok(()) => {
                    self.failures = 0;
                    self.set_current(idx);
                    events.push(PlaybackEvent::TrackChanged { track: idx, start, playing: !paused });
                }
                Err(err) => {
                    log::error!("{err:#}");
                    events.push(PlaybackEvent::Failed { title: t.title.clone(), error: err.to_string() });
                    // As faixas puladas começam do início.
                    if self.note_failure() && !paused {
                        next = self.queue.next(true);
                        start = Duration::ZERO;
                    }
                }
            }
        }
        events
    }

    /// Perto do fim da faixa, prepara a troca: crossfade (outro deck) ou gapless (fila do
    /// mesmo deck). Chame a cada quadro enquanto toca localmente.
    pub fn plan_transition(&mut self, lib: &Library, cfg: &PlaybackConfig) -> Vec<PlaybackEvent> {
        if self.transition.is_some() || self.sleep == Some(SleepTimer::EndOfTrack) {
            return Vec::new();
        }
        let Some(now) = self.current() else { return Vec::new() };
        // A duração das tags erra em MP3 VBR sem cabeçalho Xing: prefere a do decodificador.
        let tagged = lib.get(now).map_or(0, |t| t.duration_ms);
        let duration = self.output.current_duration().map_or(tagged, |d| d.as_millis() as u64);
        if duration == 0 {
            return Vec::new();
        }
        let remaining = duration.saturating_sub(self.position_ms());
        // Longe do fim não há nada a preparar: evita clonar a fila a cada quadro.
        // O fade corre em tempo real e as posições em tempo da música: em 2×, um fade de 6 s
        // consome 12 s da faixa.
        let window_ms = (cfg.crossfade_secs * 1000.0 * cfg.speed).max(GAPLESS_WINDOW_MS as f32) as u64;
        if remaining > window_ms {
            return Vec::new();
        }
        let mut peek = self.queue.clone();
        let Some(next) = peek.next(false) else { return Vec::new() };
        let Some(next_track) = lib.get(next) else { return Vec::new() };
        let same_album =
            !next_track.album.is_empty() && lib.get(now).is_some_and(|t| t.album_key() == next_track.album_key());
        // Bit-perfect não mistura duas faixas: só gapless.
        let cf = if cfg.bit_perfect { 0.0 } else { cfg.crossfade_secs };
        let fade_ms = cf * 1000.0 * cfg.speed;
        let use_crossfade = cf > 0.0
            && !(cfg.crossfade_skip_album && same_album)
            && next != now
            && duration as f32 > fade_ms * 2.5
            && next_track.duration_ms as f32 > fade_ms * 2.5;
        let gain = loudness::normalization_gain(lib, cfg.normalization, next);

        if use_crossfade {
            if remaining as f32 > fade_ms {
                return Vec::new();
            }
            match self.output.crossfade_to(next_track.media(), cf, gain) {
                Ok(()) => {
                    self.queue = peek;
                    self.set_current(next);
                    // A faixa nova já está tocando; nada pendente.
                    self.transition = None;
                    return vec![PlaybackEvent::TrackChanged { track: next, start: Duration::ZERO, playing: true }];
                }
                Err(err) => {
                    log::warn!("crossfade falhou: {err:#}");
                    self.transition = Some(Transition::Failed);
                }
            }
        } else if remaining < GAPLESS_WINDOW_MS {
            self.transition = Some(match self.output.queue_gapless(next_track.media(), gain) {
                Ok(true) => Transition::Gapless(next),
                Ok(false) => Transition::Failed,
                Err(err) => {
                    log::warn!("não foi possível pré-carregar a próxima faixa: {err:#}");
                    Transition::Failed
                }
            });
        }
        Vec::new()
    }

    /// Chame depois de qualquer mudança na fila: se a próxima faixa já estava pré-carregada
    /// e deixou de ser a próxima, ela é descartada (e a transição será planejada de novo).
    /// Também depois de mudar o timer de sono: "ao fim da faixa" não pode emendar a seguinte.
    pub fn queue_changed(&mut self) {
        if let Some(Transition::Gapless(planned)) = self.transition {
            let mut peek = self.queue.clone();
            if self.sleep == Some(SleepTimer::EndOfTrack) || peek.next(false) != Some(planned) {
                self.output.cancel_queued();
                self.transition = None;
            }
        }
    }

    /// A faixa pré-carregada começou a tocar (sem pausa).
    pub fn on_gapless_advance(&mut self) -> Vec<PlaybackEvent> {
        let Some(Transition::Gapless(idx)) = self.transition.take() else { return Vec::new() };
        self.queue.next(false);
        if self.queue.current() != Some(idx)
            && let Some(p) = self.queue.items.iter().position(|&i| i == idx)
        {
            if self.queue.shuffle && self.queue.pos == Some(0) {
                // Deu a volta e reembaralhou numa ordem diferente da planejada: a pré-carregada
                // vai para o começo, senão as que ficaram antes dela não tocariam neste ciclo.
                self.queue.items.swap(0, p);
            } else {
                self.queue.pos = Some(p);
            }
        }
        self.set_current(idx);
        vec![PlaybackEvent::TrackChanged { track: idx, start: Duration::ZERO, playing: true }]
    }

    /// A faixa atual terminou (sem transição preparada): decide o que vem depois.
    pub fn on_track_end(&mut self) -> TrackEnd {
        self.transition = None;
        if self.sleep == Some(SleepTimer::EndOfTrack) {
            self.sleep = None;
            return TrackEnd::SleepStop;
        }
        match self.queue.next(false) {
            Some(idx) => TrackEnd::Play(idx),
            None => TrackEnd::Finished,
        }
    }

    /// Converte para uma biblioteca nova a fila, a faixa atual e a transição preparada
    /// (a pré-carregada que sumiu vira falha: a troca acontece normalmente no fim).
    pub fn remap_tracks(&mut self, map: &TrackRemap) {
        self.queue.remap(|i| map.get(i));
        self.now = self.now.take().and_then(|n| map.get(n.track).map(|track| NowPlaying { track, ..n }));
        if let Some(Transition::Gapless(i)) = self.transition
            && map.get(i).is_none()
        {
            self.output.cancel_queued();
        }
        self.transition = match self.transition {
            Some(Transition::Gapless(i)) => Some(map.get(i).map_or(Transition::Failed, Transition::Gapless)),
            other => other,
        };
    }

    /// "Anterior" deve voltar ao começo da faixa atual (em vez de ir para a anterior).
    pub fn should_restart(&self) -> bool {
        self.output.is_loaded() && self.position_ms() > RESTART_AFTER_MS
    }

    /// O timer de sono com hora marcada venceu (e foi desligado).
    pub fn sleep_expired(&mut self, now: Instant) -> bool {
        if let Some(SleepTimer::At(at)) = self.sleep
            && now >= at
        {
            self.sleep = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::path::PathBuf;

    use super::*;
    use crate::library::Track;
    use crate::queue::Repeat;

    /// Saída falsa: registra as chamadas e deixa o teste controlar posição e duração.
    #[derive(Default)]
    struct FakeOutput {
        calls: RefCell<Vec<String>>,
        loaded: bool,
        paused: bool,
        position: Duration,
        duration: Option<Duration>,
        /// Arquivos que não abrem.
        broken: HashSet<PathBuf>,
        gapless_ok: bool,
    }

    impl FakeOutput {
        fn log(&self, s: String) {
            self.calls.borrow_mut().push(s);
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
        fn name(media: &Media) -> String {
            media.file.file_stem().unwrap().to_string_lossy().into_owned()
        }
    }

    impl Output for FakeOutput {
        fn load(&mut self, media: Media, start: Duration, paused: bool, _: Option<f32>) -> Result<()> {
            self.log(format!(
                "load {} {}ms{}",
                Self::name(&media),
                start.as_millis(),
                if paused { " pausada" } else { "" }
            ));
            if self.broken.contains(&media.file) {
                anyhow::bail!("arquivo corrompido");
            }
            self.loaded = true;
            self.paused = paused;
            self.position = start;
            Ok(())
        }
        fn queue_gapless(&mut self, media: Media, _: Option<f32>) -> Result<bool> {
            self.log(format!("gapless {}", Self::name(&media)));
            Ok(self.gapless_ok)
        }
        fn cancel_queued(&mut self) {
            self.log("cancel".into());
        }
        fn crossfade_to(&mut self, media: Media, secs: f32, _: Option<f32>) -> Result<()> {
            self.log(format!("crossfade {} {secs}s", Self::name(&media)));
            Ok(())
        }
        fn poll(&mut self) -> Option<EngineEvent> {
            None
        }
        fn play(&mut self) {
            self.paused = false;
        }
        fn pause(&mut self) {
            self.paused = true;
        }
        fn stop(&mut self) {
            self.loaded = false;
        }
        fn seek(&mut self, pos: Duration) {
            self.log(format!("seek {}ms", pos.as_millis()));
            self.position = pos;
        }
        fn position(&self) -> Duration {
            self.position
        }
        fn current_duration(&self) -> Option<Duration> {
            self.duration
        }
        fn is_loaded(&self) -> bool {
            self.loaded
        }
        fn is_paused(&self) -> bool {
            self.paused
        }
    }

    /// Biblioteca: álbum "A" (a1, a2, a3) e álbum "B" (b1), 60 s cada.
    fn library() -> Library {
        let t = |name: &str, album: &str| Track {
            path: PathBuf::from(format!("/m/{name}.flac")),
            title: name.into(),
            artist: "X".into(),
            album: album.into(),
            duration_ms: 60_000,
            ..Default::default()
        };
        Library::from_tracks(vec![t("a1", "A"), t("a2", "A"), t("a3", "A"), t("b1", "B")])
    }

    fn ix(lib: &Library, name: &str) -> TrackIx {
        lib.ix_of(&PathBuf::from(format!("/m/{name}.flac"))).unwrap()
    }

    fn cfg(crossfade: f32) -> PlaybackConfig {
        PlaybackConfig {
            normalization: Normalization::Off,
            crossfade_secs: crossfade,
            crossfade_skip_album: true,
            bit_perfect: false,
            speed: 1.0,
        }
    }

    #[test]
    fn end_of_track_timer_cancels_the_queued_track() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.output.duration = Some(Duration::from_secs(60));
        pb.output.position = Duration::from_secs(58);
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&lib, "a2"))));
        pb.sleep = Some(SleepTimer::EndOfTrack);
        pb.queue_changed();
        assert_eq!(pb.transition, None);
        assert!(pb.output.calls().contains(&"cancel".to_string()));
        assert_eq!(pb.on_track_end(), TrackEnd::SleepStop);
    }

    #[test]
    fn shuffled_wrap_plays_the_whole_queue_again() {
        let tracks = (0..20).map(|i| Track { path: format!("/m/{i}.flac").into(), ..Default::default() });
        let lib = Library::from_tracks(tracks.collect());
        for _ in 0..20 {
            let mut queue = Queue::default();
            queue.restore(lib.ixs().collect(), Some(19));
            (queue.shuffle, queue.repeat) = (true, Repeat::All);
            let mut pb = Playback::new(FakeOutput::default(), queue);
            let planned = pb.queue.clone().next(false).unwrap();
            pb.transition = Some(Transition::Gapless(planned));
            pb.on_gapless_advance();
            assert_eq!((pb.queue.pos, pb.queue.current()), (Some(0), Some(planned)));
        }
    }

    #[test]
    fn crossfade_follows_playback_speed() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.duration = Some(Duration::from_secs(60));
        pb.output.position = Duration::from_secs(52);
        assert!(pb.plan_transition(&lib, &cfg(5.0)).is_empty(), "em 1×, faltam 8 s para um fade de 5 s");
        let events = pb.plan_transition(&lib, &PlaybackConfig { speed: 2.0, ..cfg(5.0) });
        assert_eq!(events.len(), 1, "em 2×, o fade consome 10 s da faixa");
    }

    /// Reprodução tocando `first`, com a fila `order`.
    fn playing(lib: &Library, order: &[&str], first: usize) -> Playback<FakeOutput> {
        let mut queue = Queue::default();
        queue.set(order.iter().map(|n| ix(lib, n)).collect(), first);
        let mut pb = Playback::new(FakeOutput { gapless_ok: true, ..Default::default() }, queue);
        let start = pb.queue.current().unwrap();
        pb.start_track(lib, &cfg(0.0), start, Duration::ZERO, false);
        pb.output.duration = Some(Duration::from_secs(60));
        pb.output.calls.borrow_mut().clear();
        pb
    }

    #[test]
    fn start_track_loads_and_reports() {
        let lib = library();
        let mut pb = Playback::new(FakeOutput::default(), Queue::default());
        let a2 = ix(&lib, "a2");
        let ev = pb.start_track(&lib, &cfg(0.0), a2, Duration::from_secs(9), true);
        assert_eq!(ev, vec![PlaybackEvent::TrackChanged { track: a2, start: Duration::from_secs(9), playing: false }]);
        assert_eq!(pb.output.calls(), vec!["load a2 9000ms pausada"]);
        assert_eq!(pb.now, Some(NowPlaying { track: a2, counted: false }));
    }

    #[test]
    fn gapless_is_prepared_only_near_the_end() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.position = Duration::from_secs(30);
        assert!(pb.plan_transition(&lib, &cfg(0.0)).is_empty());
        assert_eq!(pb.transition, None);
        assert!(pb.output.calls().is_empty(), "longe do fim nada é preparado");

        pb.output.position = Duration::from_secs(55);
        assert!(pb.plan_transition(&lib, &cfg(0.0)).is_empty());
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&lib, "b1"))));
        assert_eq!(pb.output.calls(), vec!["gapless b1"]);
        // Já preparada: não prepara de novo.
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.output.calls().len(), 1);

        // A saída recusa (formato diferente): fica marcada como falha, sem nova tentativa.
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.gapless_ok = false;
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.transition, Some(Transition::Failed));
    }

    #[test]
    fn crossfade_between_albums_but_not_inside_one() {
        let lib = library();
        // a1 → b1: álbuns diferentes, crossfade de 4 s quando faltam 4 s.
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.position = Duration::from_secs(55);
        assert!(pb.plan_transition(&lib, &cfg(4.0)).is_empty(), "ainda faltam 5 s");
        pb.output.position = Duration::from_millis(56_500);
        let ev = pb.plan_transition(&lib, &cfg(4.0));
        let b1 = ix(&lib, "b1");
        assert_eq!(ev, vec![PlaybackEvent::TrackChanged { track: b1, start: Duration::ZERO, playing: true }]);
        assert_eq!(pb.output.calls(), vec!["crossfade b1 4s"]);
        assert_eq!(pb.queue.current(), Some(b1));
        assert_eq!(pb.current(), Some(b1));
        assert_eq!(pb.transition, None);

        // a1 → a2: mesmo álbum com "sem crossfade no álbum": emenda gapless.
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.output.position = Duration::from_millis(56_500);
        assert!(pb.plan_transition(&lib, &cfg(4.0)).is_empty());
        assert_eq!(pb.output.calls(), vec!["gapless a2"]);
        // Bit-perfect nunca mistura faixas.
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.position = Duration::from_millis(56_500);
        pb.plan_transition(&lib, &PlaybackConfig { bit_perfect: true, ..cfg(4.0) });
        assert_eq!(pb.output.calls(), vec!["gapless b1"]);
    }

    #[test]
    fn queue_change_cancels_prepared_track() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2", "a3"], 0);
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&lib, "a2"))));
        // Mudança que não afeta a próxima: nada acontece.
        pb.queue.append([ix(&lib, "b1")]);
        pb.queue_changed();
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&lib, "a2"))));
        // "Tocar em seguida" outra faixa: a pré-carregada é descartada.
        pb.queue.play_next(ix(&lib, "b1"));
        pb.queue_changed();
        assert_eq!(pb.transition, None);
        assert_eq!(pb.output.calls(), vec!["gapless a2", "cancel"]);
    }

    #[test]
    fn gapless_advance_moves_queue_and_reports() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        assert!(pb.on_gapless_advance().is_empty(), "sem nada preparado, nada muda");
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        let a2 = ix(&lib, "a2");
        assert_eq!(
            pb.on_gapless_advance(),
            vec![PlaybackEvent::TrackChanged { track: a2, start: Duration::ZERO, playing: true }]
        );
        assert_eq!(pb.queue.current(), Some(a2));
        assert_eq!(pb.current(), Some(a2));
        assert_eq!(pb.transition, None);
    }

    #[test]
    fn track_end_follows_queue_repeat_and_sleep() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.transition = Some(Transition::Failed);
        assert_eq!(pb.on_track_end(), TrackEnd::Play(ix(&lib, "a2")));
        assert_eq!(pb.transition, None);
        assert_eq!(pb.on_track_end(), TrackEnd::Finished);

        // Repetir esta faixa: a mesma de novo.
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.queue.repeat = Repeat::One;
        assert_eq!(pb.on_track_end(), TrackEnd::Play(ix(&lib, "a1")));

        // Timer "ao fim da faixa": para, desliga o timer e não prepara transição antes.
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.sleep = Some(SleepTimer::EndOfTrack);
        pb.output.position = Duration::from_secs(58);
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.transition, None);
        assert_eq!(pb.on_track_end(), TrackEnd::SleepStop);
        assert_eq!(pb.sleep, None);
        assert_eq!(pb.queue.current(), Some(ix(&lib, "a1")), "a fila não anda");
    }

    #[test]
    fn broken_tracks_are_skipped_up_to_the_limit() {
        let lib = library();
        let mut out = FakeOutput::default();
        out.broken.insert(PathBuf::from("/m/a1.flac"));
        out.broken.insert(PathBuf::from("/m/a2.flac"));
        let mut queue = Queue::default();
        queue.set(lib.ixs().collect(), 0);
        let mut pb = Playback::new(out, queue);
        let ev = pb.start_track(&lib, &cfg(0.0), ix(&lib, "a1"), Duration::from_secs(3), false);
        assert_eq!(ev.len(), 3);
        assert!(matches!(&ev[0], PlaybackEvent::Failed { title, .. } if title == "a1"));
        assert!(matches!(&ev[1], PlaybackEvent::Failed { title, .. } if title == "a2"));
        assert_eq!(ev[2], PlaybackEvent::TrackChanged { track: ix(&lib, "a3"), start: Duration::ZERO, playing: true });
        assert_eq!(pb.output.calls(), vec!["load a1 3000ms", "load a2 0ms", "load a3 0ms"]);

        // Tudo quebrado (com repetir tudo, a fila nunca acaba): para depois de 5 tentativas.
        let out = FakeOutput { broken: lib.tracks.iter().map(|t| t.path.clone()).collect(), ..Default::default() };
        let mut queue = Queue::default();
        queue.set(lib.ixs().collect(), 0);
        queue.repeat = Repeat::All;
        let mut pb = Playback::new(out, queue);
        let ev = pb.start_track(&lib, &cfg(0.0), ix(&lib, "a1"), Duration::ZERO, false);
        assert_eq!(ev.len(), MAX_FAILURES);
        assert!(ev.iter().all(|e| matches!(e, PlaybackEvent::Failed { .. })));
        assert_eq!(pb.output.calls().len(), MAX_FAILURES);

        // Pausada (restaurando a sessão), uma falha não pula para a próxima.
        let mut out = FakeOutput::default();
        out.broken.insert(PathBuf::from("/m/a1.flac"));
        let mut queue = Queue::default();
        queue.set(lib.ixs().collect(), 0);
        let mut pb = Playback::new(out, queue);
        assert_eq!(pb.start_track(&lib, &cfg(0.0), ix(&lib, "a1"), Duration::ZERO, true).len(), 1);
    }

    #[test]
    fn previous_restarts_after_three_seconds() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2"], 1);
        pb.output.position = Duration::from_secs(4);
        assert!(pb.should_restart());
        pb.output.position = Duration::from_secs(2);
        assert!(!pb.should_restart());
        pb.output.stop();
        pb.output.position = Duration::from_secs(10);
        assert!(!pb.should_restart(), "sem faixa carregada não há o que reiniciar");
    }

    #[test]
    fn remap_follows_tracks_into_new_library() {
        let lib = library();
        let mut pb = playing(&lib, &["a1", "a2", "b1"], 1);
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&lib, "b1"))));
        pb.now.as_mut().unwrap().counted = true;
        // Biblioteca nova sem a2 e com uma faixa a mais no começo.
        let t = |name: &str| Track {
            path: PathBuf::from(format!("/m/{name}.flac")),
            title: name.into(),
            artist: "X".into(),
            ..Default::default()
        };
        let new = Library::from_tracks(vec![t("0"), t("a1"), t("b1")]);
        let map = new.remap_from(&lib);
        pb.remap_tracks(&map);
        assert_eq!(pb.queue.items, vec![ix(&new, "a1"), ix(&new, "b1")]);
        assert_eq!(pb.now, None, "a faixa atual saiu da biblioteca");
        assert_eq!(pb.queue.current(), None);
        // Transição pré-carregada para uma faixa que continua: segue o índice novo.
        let mut pb = playing(&lib, &["a1", "b1"], 0);
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        pb.now.as_mut().unwrap().counted = true;
        pb.remap_tracks(&map);
        assert_eq!(pb.transition, Some(Transition::Gapless(ix(&new, "b1"))));
        assert_eq!(pb.now, Some(NowPlaying { track: ix(&new, "a1"), counted: true }));
        assert_eq!(pb.queue.current(), Some(ix(&new, "a1")));
        // Pré-carregada que sumiu: vira falha.
        let mut pb = playing(&lib, &["a1", "a2"], 0);
        pb.output.position = Duration::from_secs(55);
        pb.plan_transition(&lib, &cfg(0.0));
        pb.remap_tracks(&map);
        assert_eq!(pb.transition, Some(Transition::Failed));
    }

    #[test]
    fn sleep_timer_expires_once() {
        let lib = library();
        let mut pb = playing(&lib, &["a1"], 0);
        let now = Instant::now();
        pb.sleep = Some(SleepTimer::At(now + Duration::from_secs(60)));
        assert!(!pb.sleep_expired(now));
        assert!(pb.sleep_expired(now + Duration::from_secs(61)));
        assert_eq!(pb.sleep, None);
        assert!(!pb.sleep_expired(now + Duration::from_secs(62)));
    }
}

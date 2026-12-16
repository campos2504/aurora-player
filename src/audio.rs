//! Motor de áudio: saída via rodio/cpal, decodificação via symphonia e a cadeia de DSP.
//!
//! Há dois "decks" (players) ligados ao mesmo mixer:
//! - **gapless**: a próxima faixa entra na fila do deck ativo antes da atual acabar,
//!   então a troca acontece na amostra seguinte, sem silêncio;
//! - **crossfade**: a próxima faixa começa no outro deck subindo de volume enquanto
//!   a atual desce, e os papéis se invertem.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source};

use crate::dsp::{Analyzer, DspParams, Fader, Processor};

/// Fonte que passa cada amostra pelo equalizador/ganho, aplica o fader do deck
/// e alimenta o analisador.
struct DspSource<S: Source> {
    inner: S,
    processor: Processor,
    fader: Arc<Fader>,
    /// Faixa pré-carregada que deixou de ser a próxima: termina na hora, sem tocar nada.
    cancelled: Arc<AtomicBool>,
    channel: usize,
    gain: f32,
    gain_step: f32,
    frames_left: u32,
}

const FADE_BLOCK: u32 = 64;

impl<S: Source> Iterator for DspSource<S> {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let sample = self.inner.next()?;
        let channels = self.inner.channels().get() as usize;
        let rate = self.inner.sample_rate().get();
        if self.channel >= channels {
            self.channel = 0;
        }
        if self.channel == 0 {
            // O fader anda em blocos; dentro do bloco o ganho é interpolado por quadro.
            if self.frames_left == 0 {
                let (from, to) = self.fader.advance(FADE_BLOCK, rate);
                self.gain = from;
                self.gain_step = (to - from) / FADE_BLOCK as f32;
                self.frames_left = FADE_BLOCK;
            }
            self.gain += self.gain_step;
            self.frames_left -= 1;
        }
        let out = self.processor.process(sample, self.channel, channels, rate) * self.gain;
        self.channel = (self.channel + 1) % channels.max(1);
        Some(out)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S: Source> Source for DspSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let result = self.inner.try_seek(pos);
        self.processor.reset_filters();
        self.channel = 0;
        result
    }
}

/// Eventos que o motor devolve a cada `poll`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// A faixa enfileirada (gapless) começou a tocar.
    Advanced,
    /// Acabou tudo o que estava carregado.
    Ended,
}

struct Deck {
    player: Player,
    fader: Arc<Fader>,
}

#[derive(Clone)]
struct Item {
    generation: u64,
    cancelled: Arc<AtomicBool>,
}

pub struct AudioEngine {
    // Precisa ficar vivo enquanto houver som: é o dono do stream do dispositivo.
    _sink: Option<MixerDeviceSink>,
    decks: Vec<Deck>,
    active: usize,
    pub params: Arc<DspParams>,
    pub analyzer: Arc<Analyzer>,
    next_generation: u64,
    current: Option<Item>,
    queued: Option<Item>,
    finished: Arc<AtomicU64>,
    /// Deck que está saindo num crossfade; é limpo quando o fade chega a zero.
    fading_out: Option<usize>,
    /// Evento já detectado mas ainda não entregue (ex.: `Ended` logo após `Advanced`).
    pending: Option<EngineEvent>,
    volume: f32,
    speed: f32,
    pub device_error: Option<String>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let (sink, decks, device_error) = match open_output() {
            Ok(mut sink) => {
                sink.log_on_drop(false);
                let decks = (0..2)
                    .map(|_| Deck { player: Player::connect_new(sink.mixer()), fader: Arc::new(Fader::new(1.0)) })
                    .collect();
                (Some(sink), decks, None)
            }
            Err(err) => {
                log::error!("sem dispositivo de áudio: {err}");
                (None, Vec::new(), Some(err.to_string()))
            }
        };
        Self {
            _sink: sink,
            decks,
            active: 0,
            params: Arc::new(DspParams::new()),
            analyzer: Arc::new(Analyzer::new()),
            next_generation: 1,
            current: None,
            queued: None,
            finished: Arc::new(AtomicU64::new(0)),
            fading_out: None,
            pending: None,
            volume: 1.0,
            speed: 1.0,
            device_error,
        }
    }

    fn decode(path: &Path) -> Result<Decoder<BufReader<File>>> {
        let file = File::open(path).with_context(|| format!("abrindo {}", path.display()))?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut builder = Decoder::builder()
            .with_data(BufReader::with_capacity(256 * 1024, file))
            .with_byte_len(len)
            .with_seekable(true)
            .with_gapless(true);
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            builder = builder.with_hint(&ext.to_ascii_lowercase());
        }
        builder.build().map_err(|e| anyhow!("formato não suportado: {e}"))
    }

    /// Coloca a faixa no fim da fila do deck, seguida do aviso de término.
    fn append(&mut self, deck: usize, path: &Path, gain_db: Option<f32>) -> Result<Item> {
        let decoder = Self::decode(path)?;
        let generation = self.next_generation;
        self.next_generation += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        let d = &self.decks[deck];
        d.player.append(DspSource {
            inner: decoder,
            processor: Processor::new(self.params.clone(), self.analyzer.clone(), gain_db, deck as u8),
            fader: d.fader.clone(),
            cancelled: cancelled.clone(),
            channel: 0,
            gain: d.fader.gain(),
            gain_step: 0.0,
            frames_left: 0,
        });
        let finished = self.finished.clone();
        d.player.append(rodio::source::EmptyCallback::new(Box::new(move || {
            finished.fetch_max(generation, Ordering::AcqRel);
        })));
        Ok(Item { generation, cancelled })
    }

    fn deck(&self) -> Option<&Deck> {
        self.decks.get(self.active)
    }

    fn set_active(&mut self, deck: usize) {
        self.active = deck;
        self.analyzer.set_active_deck(deck as u8);
    }

    /// Carrega e começa a tocar um arquivo (troca seca: limpa os dois decks).
    pub fn load(&mut self, path: &Path, start: Duration, paused: bool, gain_db: Option<f32>) -> Result<()> {
        if self.decks.is_empty() {
            return Err(anyhow!("nenhum dispositivo de áudio disponível"));
        }
        // Decodifica antes de parar o que está tocando: se o arquivo falhar, nada muda.
        Self::decode(path)?;
        for d in &self.decks {
            d.player.clear();
            d.fader.set(1.0);
        }
        self.fading_out = None;
        self.pending = None;
        self.cancel_queued();
        self.analyzer.clear();
        let deck = self.active;
        let item = self.append(deck, path, gain_db)?;
        self.current = Some(item);
        let player = &self.decks[deck].player;
        player.set_volume(perceptual(self.volume));
        player.set_speed(self.speed);
        if start > Duration::from_millis(500) {
            let _ = player.try_seek(start);
        }
        if paused {
            player.pause();
        } else {
            player.play();
        }
        Ok(())
    }

    /// Enfileira a próxima faixa no deck ativo para tocar sem nenhuma pausa.
    pub fn queue_gapless(&mut self, path: &Path, gain_db: Option<f32>) -> Result<()> {
        if self.current.is_none() || self.queued.is_some() {
            return Ok(());
        }
        let deck = self.active;
        self.queued = Some(self.append(deck, path, gain_db)?);
        Ok(())
    }

    pub fn has_queued(&self) -> bool {
        self.queued.is_some()
    }

    /// Começa a próxima faixa no outro deck, fazendo o crossfade em `secs` segundos.
    pub fn crossfade_to(&mut self, path: &Path, secs: f32, gain_db: Option<f32>) -> Result<()> {
        if self.decks.len() < 2 {
            return self.load(path, Duration::ZERO, false, gain_db);
        }
        let old = self.active;
        let new = 1 - old;
        let incoming = &self.decks[new];
        incoming.player.clear();
        incoming.fader.set(0.0);
        let item = self.append(new, path, gain_db)?;
        let incoming = &self.decks[new];
        incoming.player.set_volume(perceptual(self.volume));
        incoming.player.set_speed(self.speed);
        incoming.player.play();
        incoming.fader.fade_to(1.0, secs);

        // Curva de potência constante aproximada: quem sai desce um pouco mais devagar.
        self.decks[old].fader.fade_to(0.0, secs * 1.1);
        self.fading_out = Some(old);
        self.cancel_queued();
        self.current = Some(item);
        self.set_active(new);
        Ok(())
    }

    /// Verifica fim de faixa e limpa decks que terminaram o fade. Chame com frequência.
    pub fn poll(&mut self) -> Option<EngineEvent> {
        if let Some(deck) = self.fading_out {
            // Pelo ganho real (não pelo relógio): pausar ou mudar a velocidade no meio
            // do crossfade não corta a faixa que está saindo antes da hora.
            let d = &self.decks[deck];
            if (d.fader.gain() <= 0.0 && d.fader.target() <= 0.0) || d.player.empty() {
                d.player.clear();
                d.fader.set(1.0);
                self.fading_out = None;
            }
        }
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        let done = self.finished.load(Ordering::Acquire);
        let current = self.current.clone()?;
        if done < current.generation {
            return None;
        }
        match self.queued.take() {
            Some(next) => {
                self.current = Some(next.clone());
                // A próxima também já acabou (faixa curtíssima ou UI travada): entrega os
                // dois eventos em ordem, para a fila andar uma vez antes de terminar.
                if done >= next.generation {
                    self.current = None;
                    self.pending = Some(EngineEvent::Ended);
                }
                Some(EngineEvent::Advanced)
            }
            None => {
                self.current = None;
                Some(EngineEvent::Ended)
            }
        }
    }

    /// Desiste da faixa pré-carregada (a fila mudou). Ela termina sem tocar e o app
    /// escolhe a próxima de novo quando a atual acabar.
    pub fn cancel_queued(&mut self) {
        if let Some(item) = self.queued.take() {
            item.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn play(&self) {
        for (i, d) in self.decks.iter().enumerate() {
            if i == self.active || self.fading_out == Some(i) {
                d.player.play();
            }
        }
    }

    pub fn pause(&self) {
        for d in &self.decks {
            d.player.pause();
        }
    }

    pub fn stop(&mut self) {
        for d in &self.decks {
            d.player.clear();
            d.fader.set(1.0);
        }
        self.analyzer.clear();
        self.current = None;
        self.cancel_queued();
        self.fading_out = None;
        self.pending = None;
    }

    pub fn is_loaded(&self) -> bool {
        self.current.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.deck().is_none_or(|d| d.player.is_paused())
    }

    pub fn position(&self) -> Duration {
        self.deck().map(|d| d.player.get_pos()).unwrap_or_default()
    }

    pub fn seek(&mut self, pos: Duration) {
        // Durante um crossfade, buscar encerra a faixa que está saindo.
        if let Some(deck) = self.fading_out.take() {
            self.decks[deck].player.clear();
            self.decks[deck].fader.set(1.0);
        }
        if let Some(d) = self.deck() {
            d.fader.set(1.0);
            if let Err(err) = d.player.try_seek(pos) {
                log::warn!("seek falhou: {err}");
            }
        }
    }

    /// Volume de 0.0 a 1.0 (curva perceptual aplicada internamente).
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        for d in &self.decks {
            d.player.set_volume(perceptual(self.volume));
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.25, 3.0);
        for d in &self.decks {
            d.player.set_speed(self.speed);
        }
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Abre a saída padrão respeitando a faixa de buffer que o dispositivo aceita.
/// O rodio pede ~50 ms (2048 quadros a 44,1 kHz), mas alguns DACs/caixas USB só aceitam
/// até 1024 — nesse caso a abertura falharia em todos os dispositivos.
fn open_output() -> Result<MixerDeviceSink, rodio::DeviceSinkError> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    use rodio::cpal::{BufferSize, SupportedBufferSize};

    let attempt = |buffer: Option<BufferSize>| -> Option<MixerDeviceSink> {
        let device = rodio::cpal::default_host().default_output_device()?;
        let range = device.default_output_config().ok().map(|c| *c.buffer_size());
        let preferred = buffer.unwrap_or(match range {
            Some(SupportedBufferSize::Range { min, max }) => BufferSize::Fixed(2048u32.clamp(min, max)),
            _ => BufferSize::Default,
        });
        DeviceSinkBuilder::from_device(device).ok()?.with_buffer_size(preferred).open_stream().ok()
    };
    let attempt = || attempt(None).or_else(|| attempt(Some(BufferSize::Default)));
    match attempt() {
        Some(sink) => Ok(sink),
        None => DeviceSinkBuilder::open_default_sink(),
    }
}

fn perceptual(v: f32) -> f32 {
    v * v
}

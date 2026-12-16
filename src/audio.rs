//! Motor de áudio: saída via rodio/cpal, decodificação via symphonia e a cadeia de DSP.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source};

use crate::dsp::{Analyzer, DspParams, Processor};

/// Fonte que passa cada amostra pelo equalizador/ganho e alimenta o analisador.
struct DspSource<S: Source> {
    inner: S,
    processor: Processor,
    channel: usize,
}

impl<S: Source> Iterator for DspSource<S> {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.inner.next()?;
        let channels = self.inner.channels().get() as usize;
        let rate = self.inner.sample_rate().get();
        if self.channel >= channels {
            self.channel = 0;
        }
        let out = self.processor.process(sample, self.channel, channels, rate);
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

pub struct AudioEngine {
    // Precisa ficar vivo enquanto houver som: é o dono do stream do dispositivo.
    _sink: Option<MixerDeviceSink>,
    player: Option<Player>,
    pub params: Arc<DspParams>,
    pub analyzer: Arc<Analyzer>,
    generation: u64,
    finished: Arc<AtomicU64>,
    loaded: bool,
    volume: f32,
    speed: f32,
    pub device_error: Option<String>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let (sink, player, device_error) = match DeviceSinkBuilder::open_default_sink() {
            Ok(mut sink) => {
                sink.log_on_drop(false);
                let player = Player::connect_new(sink.mixer());
                (Some(sink), Some(player), None)
            }
            Err(err) => {
                log::error!("sem dispositivo de áudio: {err}");
                (None, None, Some(err.to_string()))
            }
        };
        Self {
            _sink: sink,
            player,
            params: Arc::new(DspParams::new()),
            analyzer: Arc::new(Analyzer::new()),
            generation: 0,
            finished: Arc::new(AtomicU64::new(0)),
            loaded: false,
            volume: 1.0,
            speed: 1.0,
            device_error,
        }
    }

    /// Carrega e começa a tocar um arquivo, opcionalmente a partir de `start`.
    pub fn load(&mut self, path: &Path, start: Duration, paused: bool) -> Result<()> {
        let player = self.player.as_ref().ok_or_else(|| anyhow!("nenhum dispositivo de áudio disponível"))?;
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
        let decoder = builder.build().map_err(|e| anyhow!("formato não suportado: {e}"))?;

        player.clear();
        self.analyzer.clear();
        self.generation += 1;
        let generation = self.generation;
        let finished = self.finished.clone();

        let source = DspSource {
            inner: decoder,
            processor: Processor::new(self.params.clone(), self.analyzer.clone()),
            channel: 0,
        };
        player.append(source);
        player.append(rodio::source::EmptyCallback::new(Box::new(move || {
            finished.store(generation, Ordering::Release);
        })));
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
        self.loaded = true;
        Ok(())
    }

    /// `true` uma única vez quando a faixa atual chega ao fim.
    pub fn take_finished(&mut self) -> bool {
        if self.loaded && self.finished.load(Ordering::Acquire) == self.generation {
            self.loaded = false;
            return true;
        }
        false
    }

    pub fn play(&self) {
        if let Some(p) = &self.player {
            p.play();
        }
    }

    pub fn pause(&self) {
        if let Some(p) = &self.player {
            p.pause();
        }
    }

    pub fn stop(&mut self) {
        if let Some(p) = &self.player {
            p.clear();
        }
        self.analyzer.clear();
        self.loaded = false;
        self.generation += 1;
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn is_paused(&self) -> bool {
        self.player.as_ref().is_none_or(|p| p.is_paused())
    }

    pub fn position(&self) -> Duration {
        self.player.as_ref().map(|p| p.get_pos()).unwrap_or_default()
    }

    pub fn seek(&self, pos: Duration) {
        if let Some(p) = &self.player
            && let Err(err) = p.try_seek(pos)
        {
            log::warn!("seek falhou: {err}");
        }
    }

    /// Volume de 0.0 a 1.0 (curva perceptual aplicada internamente).
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(p) = &self.player {
            p.set_volume(perceptual(self.volume));
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.25, 3.0);
        if let Some(p) = &self.player {
            p.set_speed(self.speed);
        }
    }
}

fn perceptual(v: f32) -> f32 {
    v * v
}

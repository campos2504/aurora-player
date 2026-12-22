//! Motor de áudio: saída via rodio/cpal, decodificação via symphonia e a cadeia de DSP.
//!
//! Há dois "decks" (players) ligados ao mesmo mixer:
//! - **gapless**: a próxima faixa entra na fila do deck ativo antes da atual acabar,
//!   então a troca acontece na amostra seguinte, sem silêncio;
//! - **crossfade**: a próxima faixa começa no outro deck subindo de volume enquanto
//!   a atual desce, e os papéis se invertem.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use rodio::mixer::Mixer;
use rodio::queue::SourcesQueueOutput;
use rodio::{ChannelCount, MixerDeviceSink, Player, SampleRate, Source};

use crate::dsp::{Analyzer, DspParams, Fader, Processor};
use crate::formats::{self, BoxedSource, Media};
use crate::output::{self, OutputInfo};
use crate::timestretch::{Progress, TimeStretch};

/// Fonte que passa cada amostra pelo equalizador/ganho, aplica o fader do deck
/// e alimenta o analisador. A velocidade (com o tom preservado) vem antes, em `inner`.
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
    /// Modo bit-perfect: a amostra passa intacta (só alimenta o visualizador).
    bypass: bool,
}

const FADE_BLOCK: u32 = 64;

/// Ganho enquanto o sistema pede para abaixar o volume (≈ −14 dB, como o "duck" do Android).
const DUCK_GAIN: f32 = 0.2;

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
        if self.bypass {
            self.processor.observe(sample, self.channel, channels, rate);
            self.channel = (self.channel + 1) % channels.max(1);
            return Some(sample);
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
    formats::delegate_source!(inner: current_span_len, channels, sample_rate, total_duration);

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
    /// Saída da fila, guardada até a primeira faixa entrar (ver [`Deck::connect`]).
    output: Option<SourcesQueueOutput>,
}

impl Deck {
    fn new() -> Self {
        let (player, output) = Player::new();
        Self { player, fader: Arc::new(Fader::new(1.0)), output: Some(output) }
    }

    /// Liga o deck ao mixer (só na primeira vez). O mixer fixa a taxa e os canais no instante em
    /// que recebe a fila: vazia, ela se diz mono em 48 kHz e as primeiras ~512 amostras da faixa
    /// sairiam nesse formato (um estalo). Por isso, chame só depois do primeiro `append`, já com
    /// volume, pausa e fader definidos: ao converter a taxa, ele lê o começo da faixa aqui mesmo.
    fn connect(&mut self, mixer: &Mixer) {
        if let Some(output) = self.output.take() {
            mixer.add(WholeFrames(output));
        }
    }
}

/// Fila do deck com blocos de quadros inteiros. Antes da primeira amostra o rodio anuncia um bloco
/// de 512, que não é múltiplo de 6: em 5.1 o mixer cortaria um quadro ao meio e os canais ficariam
/// trocados pelo resto da faixa. Em mono e estéreo nada muda.
struct WholeFrames(SourcesQueueOutput);

impl Iterator for WholeFrames {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl Source for WholeFrames {
    fn channels(&self) -> ChannelCount {
        self.0.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.0.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.0.total_duration()
    }

    fn current_span_len(&self) -> Option<usize> {
        let channels = self.0.channels().get() as usize;
        // Um bloco menor que um quadro (fonte truncada) passa como está: zero significaria "acabou".
        self.0.current_span_len().map(|len| if len > channels { len - len % channels } else { len })
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.0.try_seek(pos)
    }
}

#[derive(Clone)]
struct Item {
    generation: u64,
    cancelled: Arc<AtomicBool>,
    /// Duração informada pelo decodificador (mais confiável que a das tags em MP3 VBR).
    duration: Option<Duration>,
    /// Posição no tempo da música (em 2× ela anda dois segundos por segundo real).
    progress: Arc<Progress>,
}

pub struct AudioEngine {
    // Precisa ficar vivo enquanto houver som: é o dono do stream do dispositivo.
    _sink: Option<MixerDeviceSink>,
    decks: Vec<Deck>,
    active: usize,
    params: Arc<DspParams>,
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
    /// Volume abaixado temporariamente a pedido do sistema (outro app falando por cima).
    ducked: bool,
    speed: f32,
    pub device_error: Option<String>,
    /// Dispositivo escolhido pelo usuário (`None` = padrão do sistema).
    device: Option<String>,
    bit_perfect: bool,
    /// Como o stream atual foi aberto.
    output: Option<OutputInfo>,
    /// Formato (taxa, canais) pedido na última abertura do stream; `None` = padrão do dispositivo.
    opened_for: Option<(u32, u16)>,
    /// Formato da faixa carregada por último.
    track_format: Option<(u32, u16)>,
    /// Geração do stream que avisou que o dispositivo sumiu (0 = nenhum aviso).
    lost: Arc<AtomicU64>,
    stream_generation: u64,
    /// Mixer do stream atual (decks novos são ligados nele).
    mixer: Option<Mixer>,
    /// Último instante (ms desde `epoch`) em que a thread de áudio puxou amostras do mixer.
    heartbeat: Arc<AtomicU64>,
    epoch: Instant,
    opened_at: Instant,
}

impl AudioEngine {
    pub fn new() -> Self {
        Self::with_output(None, false)
    }

    /// Abre o dispositivo `device` (ou o padrão, se `None` ou ausente).
    pub fn with_output(device: Option<String>, bit_perfect: bool) -> Self {
        let mut engine = Self::without_stream(device, bit_perfect);
        let _ = engine.open_stream(None);
        engine
    }

    fn without_stream(device: Option<String>, bit_perfect: bool) -> Self {
        Self {
            _sink: None,
            decks: Vec::new(),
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
            ducked: false,
            speed: 1.0,
            device_error: None,
            device,
            bit_perfect,
            output: None,
            opened_for: None,
            track_format: None,
            lost: Arc::new(AtomicU64::new(0)),
            stream_generation: 0,
            mixer: None,
            heartbeat: Arc::new(AtomicU64::new(0)),
            epoch: Instant::now(),
            opened_at: Instant::now(),
        }
    }

    /// Cria os decks de `mixer` (cada um é ligado ao receber uma faixa) e liga o batimento que prova
    /// que a thread de áudio está viva.
    fn attach(&mut self, mixer: Mixer, format: (ChannelCount, SampleRate)) {
        self.heartbeat.store(0, Ordering::Relaxed);
        self.opened_at = Instant::now();
        mixer.add(Heartbeat::new(format, self.heartbeat.clone(), self.epoch));
        self.decks = (0..2).map(|_| Deck::new()).collect();
        self.mixer = Some(mixer);
    }

    /// Esvazia o deck sem bloquear: `Player::clear()` espera a thread de áudio consumir a fila
    /// (`sleep_until_end`) e trava a interface para sempre se o dispositivo morreu. Trocar o
    /// `Player` por um novo só marca o antigo como parado (o `Drop` dele não espera nada).
    fn reset_deck(&mut self, deck: usize) {
        if let Some(d) = self.decks.get_mut(deck) {
            *d = Deck::new();
        }
    }

    /// A thread de áudio está consumindo o mixer: sem aviso de perda e com batimento recente
    /// (logo depois de abrir, ainda sem batimento, damos um segundo de tolerância).
    /// Parâmetros de DSP lidos pela thread de áudio (para o [`crate::equalizer::Equalizer`]).
    pub fn dsp_params(&self) -> Arc<DspParams> {
        self.params.clone()
    }

    pub fn stream_alive(&self) -> bool {
        let lost = self.lost.load(Ordering::Acquire);
        if self.mixer.is_none() || (lost != 0 && lost == self.stream_generation) {
            return false;
        }
        let beat = self.heartbeat.load(Ordering::Acquire);
        let now = self.epoch.elapsed().as_millis() as u64;
        if beat == 0 { self.opened_at.elapsed() < Duration::from_secs(1) } else { now.saturating_sub(beat) < 500 }
    }

    /// `Player::try_seek` espera a resposta da thread de áudio; com o stream morto isso nunca
    /// chega. Só busca quando o stream está vivo (após a reabertura, a faixa é recarregada na posição).
    fn seek_player(player: &Player, pos: Duration) {
        if let Err(err) = player.try_seek(pos) {
            log::warn!("seek falhou: {err}");
        }
    }

    /// (Re)abre o stream de saída e recria os decks. Descarta o que estava carregado.
    fn open_stream(&mut self, target: Option<(u32, u16)>) -> Result<()> {
        // Solta o stream antigo antes de abrir o novo (soltar `Player`/stream não bloqueia): no macOS
        // a abertura pode mudar a taxa do mesmo aparelho, e os dois não podem disputar o relógio.
        self.decks.clear();
        self.mixer = None;
        self._sink = None;
        self.current = None;
        self.queued = None;
        self.pending = None;
        self.fading_out = None;
        self.analyzer.clear();
        self.set_active(0);
        self.opened_for = None;
        self.stream_generation += 1;
        let generation = self.stream_generation;
        let lost = self.lost.clone();
        let on_error = move |err: rodio::cpal::Error| {
            use rodio::cpal::ErrorKind;
            match err.kind() {
                ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
                    log::warn!("saída de áudio perdida: {err}");
                    lost.store(generation, Ordering::Release);
                }
                _ => log::debug!("aviso do stream de áudio: {err}"),
            }
        };
        match output::open_sink(self.device.as_deref(), target, on_error) {
            Ok((mut sink, info)) => {
                sink.log_on_drop(false);
                log::info!("saída: {} · {} canais · {:?}", info.device, info.channels, sink.config());
                self.attach(sink.mixer().clone(), (sink.config().channel_count(), sink.config().sample_rate()));
                self._sink = Some(sink);
                self.output = Some(info);
                self.opened_for = target;
                self.device_error = None;
                Ok(())
            }
            Err(err) => {
                log::error!("sem dispositivo de áudio: {err}");
                self.output = None;
                self.device_error = Some(err.to_string());
                Err(anyhow!("nenhum dispositivo de áudio disponível: {err}"))
            }
        }
    }

    /// Troca o dispositivo e/ou o modo bit-perfect, reabrindo o stream. O que estava tocando é
    /// descartado: quem chama recarrega a faixa (posição e pausa) com `load`.
    pub fn set_output(&mut self, device: Option<String>, bit_perfect: bool) -> Result<()> {
        self.device = device;
        self.bit_perfect = bit_perfect;
        self.params.set_speed(self.player_speed());
        let target = if bit_perfect { self.track_format } else { None };
        self.open_stream(target)
    }

    /// Reabre o stream com as escolhas atuais (ex.: depois que o dispositivo sumiu).
    pub fn reopen(&mut self) -> Result<()> {
        self.set_output(self.device.clone(), self.bit_perfect)
    }

    /// `true` uma vez depois que o stream atual avisou que o dispositivo sumiu ou foi invalidado.
    pub fn take_device_lost(&self) -> bool {
        let generation = self.lost.swap(0, Ordering::AcqRel);
        generation != 0 && generation == self.stream_generation
    }

    pub fn output(&self) -> Option<&OutputInfo> {
        self.output.as_ref()
    }

    pub fn bit_perfect(&self) -> bool {
        self.bit_perfect
    }

    /// Modo bit-perfect ligado e o stream no formato exato da faixa atual.
    pub fn is_bit_perfect_now(&self) -> bool {
        self.bit_perfect
            && self.track_format.zip(self.output.as_ref()).is_some_and(|((rate, ch), out)| out.matches(rate, ch))
    }

    fn player_volume(&self) -> f32 {
        // Bit-perfect: ganho exatamente 1.0 (o volume fica no DAC); só o mudo continua valendo.
        let volume = if self.bit_perfect { if self.volume > 0.0 { 1.0 } else { 0.0 } } else { perceptual(self.volume) };
        if self.ducked { volume * DUCK_GAIN } else { volume }
    }

    fn player_speed(&self) -> f32 {
        if self.bit_perfect { 1.0 } else { self.speed }
    }

    /// Decodificador certo para o formato (rodio/symphonia, DSD) e, nas faixas de CUE, o trecho.
    fn decode(media: &Media) -> Result<BoxedSource> {
        formats::open(media)
    }

    /// Coloca a faixa no fim da fila do deck, seguida do aviso de término. Num deck recém-criado
    /// ela só toca depois de [`Self::connect_deck`].
    fn append(&mut self, deck: usize, decoder: BoxedSource, gain_db: Option<f32>) -> Item {
        let duration = decoder.total_duration().filter(|d| !d.is_zero());
        let generation = self.next_generation;
        self.next_generation += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::default());
        let d = &self.decks[deck];
        d.player.append(DspSource {
            inner: TimeStretch::new(decoder, self.params.clone(), progress.clone()),
            processor: Processor::new(self.params.clone(), self.analyzer.clone(), gain_db, deck as u8),
            fader: d.fader.clone(),
            cancelled: cancelled.clone(),
            channel: 0,
            gain: d.fader.gain(),
            gain_step: 0.0,
            frames_left: 0,
            bypass: self.bit_perfect,
        });
        let finished = self.finished.clone();
        d.player.append(rodio::source::EmptyCallback::new(Box::new(move || {
            finished.fetch_max(generation, Ordering::AcqRel);
        })));
        Item { generation, cancelled, duration, progress }
    }

    fn connect_deck(&mut self, deck: usize) {
        if let Some((mixer, d)) = self.mixer.as_ref().zip(self.decks.get_mut(deck)) {
            d.connect(mixer);
        }
    }

    fn deck(&self) -> Option<&Deck> {
        self.decks.get(self.active)
    }

    fn set_active(&mut self, deck: usize) {
        self.active = deck;
        self.analyzer.set_active_deck(deck as u8);
    }

    /// Carrega e começa a tocar um arquivo (troca seca: limpa os dois decks).
    pub fn load(&mut self, media: impl Into<Media>, start: Duration, paused: bool, gain_db: Option<f32>) -> Result<()> {
        let media = &media.into();
        // Decodifica antes de parar o que está tocando: se o arquivo falhar, nada muda.
        let decoder = Self::decode(media)?;
        let format = source_format(&decoder);
        self.track_format = Some(format);
        // Bit-perfect: reabre o stream na taxa nativa da faixa (sem reamostragem).
        if self.bit_perfect && self.opened_for != Some(format) {
            let _ = self.open_stream(Some(format));
        }
        if self.decks.is_empty() {
            return Err(anyhow!("nenhum dispositivo de áudio disponível"));
        }
        for deck in 0..self.decks.len() {
            self.reset_deck(deck);
        }
        self.fading_out = None;
        self.pending = None;
        self.cancel_queued();
        self.analyzer.clear();
        let deck = self.active;
        let item = self.append(deck, decoder, gain_db);
        self.current = Some(item);
        let seek = start > Duration::from_millis(500) && self.stream_alive();
        let player = &self.decks[deck].player;
        player.set_volume(self.player_volume());
        // Com busca, entra pausado: o começo do arquivo não pode soar antes de chegar à posição.
        if paused || seek {
            player.pause();
        }
        self.connect_deck(deck);
        let player = &self.decks[deck].player;
        if seek {
            // Só depois de ligado: quem responde à busca é a thread de áudio.
            Self::seek_player(player, start);
        }
        if !paused {
            player.play();
        }
        Ok(())
    }

    /// Enfileira a próxima faixa no deck ativo para tocar sem nenhuma pausa.
    /// `false` quando não dá para emendar uma faixa com outra taxa ou outros canais: o mixer do
    /// rodio só relê o formato no fim de cada bloco (depois de DSD, nunca) e ela tocaria na
    /// velocidade errada; no bit-perfect, o stream precisa reabrir. A troca é feita no fim, com `load`.
    pub fn queue_gapless(&mut self, media: impl Into<Media>, gain_db: Option<f32>) -> Result<bool> {
        let media = &media.into();
        if self.current.is_none() || self.queued.is_some() {
            return Ok(true);
        }
        let decoder = Self::decode(media)?;
        if Some(source_format(&decoder)) != self.track_format {
            return Ok(false);
        }
        let deck = self.active;
        self.queued = Some(self.append(deck, decoder, gain_db));
        Ok(true)
    }

    pub fn has_queued(&self) -> bool {
        self.queued.is_some()
    }

    /// Começa a próxima faixa no outro deck, fazendo o crossfade em `secs` segundos.
    pub fn crossfade_to(&mut self, media: impl Into<Media>, secs: f32, gain_db: Option<f32>) -> Result<()> {
        let media = media.into();
        if self.decks.len() < 2 || self.bit_perfect {
            return self.load(media, Duration::ZERO, false, gain_db);
        }
        let decoder = Self::decode(&media)?;
        self.track_format = Some(source_format(&decoder));
        let old = self.active;
        let new = 1 - old;
        self.reset_deck(new);
        self.decks[new].fader.set(0.0);
        let item = self.append(new, decoder, gain_db);
        let incoming = &self.decks[new];
        incoming.player.set_volume(self.player_volume());
        incoming.fader.fade_to(1.0, secs);
        self.connect_deck(new);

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
                self.reset_deck(deck);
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
        for deck in 0..self.decks.len() {
            self.reset_deck(deck);
            self.decks[deck].player.pause();
        }
        self.analyzer.clear();
        self.current = None;
        self.cancel_queued();
        self.fading_out = None;
        self.pending = None;
    }

    /// Duração da faixa atual segundo o decodificador, quando ele sabe.
    pub fn current_duration(&self) -> Option<Duration> {
        self.current.as_ref().and_then(|i| i.duration)
    }

    pub fn is_loaded(&self) -> bool {
        self.current.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.deck().is_none_or(|d| d.player.is_paused())
    }

    /// Posição da faixa atual no tempo da música (não muda de escala com a velocidade).
    pub fn position(&self) -> Duration {
        self.current.as_ref().map(|i| i.progress.get()).unwrap_or_default()
    }

    pub fn seek(&mut self, pos: Duration) {
        // Durante um crossfade, buscar encerra a faixa que está saindo.
        if let Some(deck) = self.fading_out.take() {
            self.reset_deck(deck);
        }
        if !self.stream_alive() {
            log::warn!("seek ignorado: a saída de áudio não está respondendo");
            return;
        }
        if let Some(d) = self.deck() {
            d.fader.set(1.0);
            Self::seek_player(&d.player, pos);
        }
    }

    /// Volume de 0.0 a 1.0 (curva perceptual aplicada internamente).
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        for d in &self.decks {
            d.player.set_volume(self.player_volume());
        }
    }

    /// Abaixa (ou devolve) o volume temporariamente, sem mexer no volume escolhido pelo usuário.
    pub fn set_ducked(&mut self, ducked: bool) {
        log::info!("saída: volume {}", if ducked { "abaixado (duck)" } else { "normal" });
        self.ducked = ducked;
        for d in &self.decks {
            d.player.set_volume(self.player_volume());
        }
    }

    /// Velocidade de reprodução sem mudar o tom; o `Player` do rodio fica sempre em 1.0 (ele
    /// reamostra, e a voz fica fina). A troca vale na hora, inclusive no meio da faixa.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(crate::timestretch::MIN_SPEED, crate::timestretch::MAX_SPEED);
        self.params.set_speed(self.player_speed());
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Fonte silenciosa e infinita no mixer: a cada bloco puxado pela thread de áudio, registra o
/// instante. Se o dispositivo morrer (o cpal pausa o stream), o batimento para. Somar 0.0 às
/// amostras não altera nenhuma delas (o modo bit-perfect continua exato).
struct Heartbeat {
    channels: ChannelCount,
    rate: SampleRate,
    beat: Arc<AtomicU64>,
    epoch: Instant,
    countdown: u32,
}

impl Heartbeat {
    fn new(format: (ChannelCount, SampleRate), beat: Arc<AtomicU64>, epoch: Instant) -> Self {
        Self { channels: format.0, rate: format.1, beat, epoch, countdown: 0 }
    }
}

impl Iterator for Heartbeat {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.countdown == 0 {
            self.countdown = 2048;
            // `max(1)`: 0 significa "nunca bateu".
            self.beat.store((self.epoch.elapsed().as_millis() as u64).max(1), Ordering::Release);
        }
        self.countdown -= 1;
        Some(0.0)
    }
}

impl Source for Heartbeat {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Taxa e canais que a fonte entrega.
fn source_format<S: Source>(source: &S) -> (u32, u16) {
    (source.sample_rate().get(), source.channels().get())
}

fn perceptual(v: f32) -> f32 {
    v * v
}

#[cfg(test)]
mod tests {
    use std::num::NonZero;
    use std::sync::mpsc;

    use super::*;

    fn wav(name: &str, secs: f32) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("aurora-unit-{}-{name}.wav", std::process::id()));
        let (rate, n) = (44_100u32, (44_100.0 * secs) as u32);
        let mut d = Vec::new();
        d.extend_from_slice(b"RIFF");
        d.extend_from_slice(&(36 + n * 2).to_le_bytes());
        d.extend_from_slice(b"WAVEfmt ");
        d.extend_from_slice(&16u32.to_le_bytes());
        for v in [1u16, 1] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&rate.to_le_bytes());
        d.extend_from_slice(&(rate * 2).to_le_bytes());
        for v in [2u16, 16] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(b"data");
        d.extend_from_slice(&(n * 2).to_le_bytes());
        d.resize(d.len() + n as usize * 2, 0);
        std::fs::write(&path, d).unwrap();
        path
    }

    /// Motor ligado a um mixer que ninguém consome — como o stream que o cpal pausa quando o
    /// dispositivo some. Nenhuma operação pode bloquear a thread que chama.
    fn run_with_dead_mixer(f: impl FnOnce(&mut AudioEngine) + Send + 'static) -> bool {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mixer, _source) = rodio::mixer::mixer(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap());
            let mut engine = AudioEngine::without_stream(None, false);
            engine.stream_generation = 1;
            engine.attach(mixer, (NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap()));
            engine.opened_at = Instant::now() - Duration::from_secs(2);
            f(&mut engine);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    const LEFT: f32 = 0.5;
    const RIGHT: f32 = -0.25;

    /// WAV estéreo de 16 bits; `frame` diz os dois canais de cada quadro.
    fn stereo_wav(name: &str, rate: u32, frames: u32, frame: impl Fn(u32) -> (f32, f32)) -> std::path::PathBuf {
        wav_frames(name, rate, frames, |i| <[f32; 2]>::from(frame(i)))
    }

    fn wav_frames<const N: usize>(
        name: &str,
        rate: u32,
        frames: u32,
        frame: impl Fn(u32) -> [f32; N],
    ) -> std::path::PathBuf {
        let align = N as u32 * 2;
        let path = std::env::temp_dir().join(format!("aurora-unit-{}-{name}.wav", std::process::id()));
        let mut d = Vec::new();
        d.extend_from_slice(b"RIFF");
        d.extend_from_slice(&(36 + frames * align).to_le_bytes());
        d.extend_from_slice(b"WAVEfmt ");
        d.extend_from_slice(&16u32.to_le_bytes());
        d.extend_from_slice(&[1, 0, N as u8, 0]);
        d.extend_from_slice(&rate.to_le_bytes());
        d.extend_from_slice(&(rate * align).to_le_bytes());
        d.extend_from_slice(&[align as u8, 0, 16, 0]);
        d.extend_from_slice(b"data");
        d.extend_from_slice(&(frames * align).to_le_bytes());
        for i in 0..frames {
            for v in frame(i) {
                d.extend_from_slice(&((v * 32768.0) as i16).to_le_bytes());
            }
        }
        std::fs::write(&path, d).unwrap();
        path
    }

    /// Motor ligado a um mixer estéreo que o próprio teste consome, amostra por amostra.
    fn engine_with_mixer(rate: u32) -> (AudioEngine, rodio::mixer::MixerSource) {
        let format = (NonZero::new(2).unwrap(), NonZero::new(rate).unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        let mut engine = AudioEngine::without_stream(None, false);
        engine.attach(mixer, format);
        (engine, source)
    }

    fn frames(source: &mut rodio::mixer::MixerSource, n: usize) -> Vec<(f32, f32)> {
        (0..n).map(|_| (source.next().unwrap(), source.next().unwrap())).collect()
    }

    /// O mixer fixa taxa e canais ao receber a fila; se ela chega vazia (mono, 48 kHz), o começo
    /// de uma faixa estéreo sai com os canais embaralhados e na velocidade errada.
    #[test]
    fn track_starts_with_its_own_channels_and_rate() {
        let silent = stereo_wav("start-silent", 48_000, 48_000, |_| (0.0, 0.0));
        for output in [48_000, 44_100] {
            for rate in [48_000, 44_100] {
                let path = stereo_wav(&format!("start-{output}-{rate}"), rate, rate / 2, |_| (LEFT, RIGHT));
                let (mut engine, mut source) = engine_with_mixer(output);
                // Volume menor que 1: a primeira amostra já tem que sair com ele.
                engine.set_volume(0.5);
                let gain = perceptual(0.5);
                let check = |got: Vec<(f32, f32)>, what: &str| {
                    for (i, (l, r)) in got.into_iter().enumerate() {
                        assert!(
                            (l - LEFT * gain).abs() < 1e-3 && (r - RIGHT * gain).abs() < 1e-3,
                            "{what}, faixa {rate} Hz em saída {output} Hz, quadro {i}: ({l}, {r})"
                        );
                    }
                };
                engine.load(&path, Duration::ZERO, false, None).unwrap();
                check(frames(&mut source, 2000), "load");
                // Troca seca no meio de outra faixa (muda, porque a antiga ainda soa por até 5 ms).
                engine.load(&silent, Duration::ZERO, false, None).unwrap();
                frames(&mut source, 2000);
                engine.load(&path, Duration::ZERO, false, None).unwrap();
                check(frames(&mut source, 2000), "segundo load");
            }
        }
    }

    #[test]
    fn surround_track_keeps_its_front_channels() {
        let path = wav_frames("surround", 48_000, 24_000, |_| [LEFT, RIGHT, 0.1, 0.05, -0.1, -0.05]);
        for output in [48_000, 44_100] {
            let (mut engine, mut source) = engine_with_mixer(output);
            engine.load(&path, Duration::ZERO, false, None).unwrap();
            for (i, (l, r)) in frames(&mut source, 20_000).into_iter().enumerate() {
                assert!(
                    (l - LEFT).abs() < 1e-3 && (r - RIGHT).abs() < 1e-3,
                    "saída {output} Hz, quadro {i}: ({l}, {r})"
                );
            }
        }
    }

    #[test]
    fn crossfade_starts_with_the_right_channels() {
        let silent = stereo_wav("xf-silent", 48_000, 48_000, |_| (0.0, 0.0));
        let path = stereo_wav("xf-in", 48_000, 48_000, |_| (LEFT, RIGHT));
        let (mut engine, mut source) = engine_with_mixer(48_000);
        engine.load(&silent, Duration::ZERO, false, None).unwrap();
        frames(&mut source, 1000);
        engine.crossfade_to(&path, 0.1, None).unwrap();
        let got = frames(&mut source, 6000);
        for (i, (l, r)) in got.iter().enumerate() {
            assert!((l * RIGHT - r * LEFT).abs() < 1e-3 && *l >= 0.0, "quadro {i}: ({l}, {r})");
        }
        assert!(got[0].0 < 0.01, "a faixa que entra parte do silêncio: {:?}", got[0]);
        assert!((got[5999].0 - LEFT).abs() < 1e-3, "o fade terminou: {:?}", got[5999]);
    }

    #[test]
    fn paused_load_is_silent_and_resumes_from_the_first_sample() {
        let path = stereo_wav("paused", 48_000, 4_800, |i| if i < 100 { (LEFT, RIGHT) } else { (0.1, 0.1) });
        let (mut engine, mut source) = engine_with_mixer(48_000);
        engine.load(&path, Duration::ZERO, true, None).unwrap();
        assert!(frames(&mut source, 2000).iter().all(|f| *f == (0.0, 0.0)));
        engine.play();
        let got = frames(&mut source, 2000);
        assert_eq!(got.iter().filter(|f| (f.0 - LEFT).abs() < 1e-3 && (f.1 - RIGHT).abs() < 1e-3).count(), 100);
    }

    /// Retomar no meio: o começo do arquivo não pode vazar antes da busca.
    #[test]
    fn load_with_start_never_plays_the_beginning() {
        let path = stereo_wav("resume", 48_000, 96_000, |i| if i < 24_000 { (LEFT, LEFT) } else { (0.1, 0.1) });
        let (mut engine, mut source) = engine_with_mixer(48_000);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let audio = std::thread::spawn(move || {
            let mut peak = 0.0f32;
            while !stopped.load(Ordering::Relaxed) {
                peak = source.by_ref().take(256).fold(peak, |p, s| p.max(s.abs()));
                std::thread::sleep(Duration::from_millis(1));
            }
            peak
        });
        engine.load(&path, Duration::from_secs(1), false, None).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(engine.position() >= Duration::from_secs(1), "{:?}", engine.position());
        stop.store(true, Ordering::Relaxed);
        let peak = audio.join().unwrap();
        assert!((peak - 0.1).abs() < 0.01, "pico {peak}");
    }

    #[test]
    fn ducking_lowers_gain_without_touching_volume() {
        let mut engine = AudioEngine::without_stream(None, false);
        engine.set_volume(0.8);
        let normal = engine.player_volume();
        engine.set_ducked(true);
        assert!((engine.player_volume() - normal * DUCK_GAIN).abs() < 1e-6);
        assert_eq!(engine.volume, 0.8);
        engine.set_ducked(false);
        assert_eq!(engine.player_volume(), normal);
    }

    #[test]
    fn rodio_clear_blocks_on_dead_mixer() {
        // Documenta o comportamento do rodio que motivou `reset_deck`.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mixer, _source) = rodio::mixer::mixer(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap());
            let player = Player::connect_new(&mixer);
            player.append(rodio::source::Zero::new(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap()));
            player.clear();
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn load_seek_stop_do_not_block_on_dead_stream() {
        let a = wav("dead-a", 2.0);
        let b = wav("dead-b", 2.0);
        let finished = run_with_dead_mixer(move |e| {
            assert!(!e.stream_alive());
            e.load(&a, Duration::ZERO, false, None).unwrap();
            e.load(&a, Duration::from_secs(1), false, None).unwrap();
            e.seek(Duration::from_millis(1500));
            e.queue_gapless(&b, None).unwrap();
            e.crossfade_to(&b, 2.0, None).unwrap();
            e.seek(Duration::from_millis(500));
            e.load(&b, Duration::ZERO, true, None).unwrap();
            e.stop();
            assert!(!e.is_loaded());
        });
        assert!(finished, "uma operação do motor bloqueou com o stream parado");
    }

    #[test]
    fn device_lost_flag_is_per_stream() {
        let finished = run_with_dead_mixer(|e| {
            e.opened_at = Instant::now();
            assert!(e.stream_alive(), "recém-aberto, ainda sem batimento: tolerado");
            // Aviso de um stream antigo (já substituído) é ignorado.
            e.lost.store(e.stream_generation + 7, Ordering::Release);
            assert!(!e.take_device_lost());
            // O callback de erro do stream atual marca a perda: seek vira no-op e o app é avisado uma vez.
            e.lost.store(e.stream_generation, Ordering::Release);
            assert!(!e.stream_alive());
            assert!(e.take_device_lost());
            assert!(!e.take_device_lost());
        });
        assert!(finished);
    }

    #[test]
    fn heartbeat_marks_stream_alive() {
        let finished = run_with_dead_mixer(|e| {
            let beat = e.heartbeat.clone();
            let mut hb = Heartbeat::new((NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap()), beat, e.epoch);
            assert_eq!(hb.next(), Some(0.0));
            assert!(e.stream_alive());
        });
        assert!(finished);
    }
}

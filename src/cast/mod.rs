//! Transmissão para Chromecast / Google Cast: descoberta via mDNS, servidor HTTP da faixa
//! atual e sessão CASTV2 (TLS) com o Default Media Receiver.
//!
//! Tudo que bloqueia roda em threads próprias; a interface só troca mensagens por canais,
//! consultados no `tick` do app.

pub mod device;
pub mod protocol;
pub mod server;
pub mod session;

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

pub use device::{Device, Discovery, DiscoveryEvent};
pub use server::MediaServer;
pub use session::{Command, Event, LoadRequest, PlayerState};

/// Estado de transmissão do app: aparelhos encontrados, servidor HTTP e sessão ativa.
#[derive(Default)]
pub struct CastState {
    pub devices: Vec<Device>,
    pub discovery: Option<Discovery>,
    pub server: Option<Arc<MediaServer>>,
    pub session: Option<CastSession>,
}

impl CastState {
    /// Começa a procurar aparelhos (só na primeira vez; depois segue procurando em segundo plano).
    pub fn ensure_discovery(&mut self) -> anyhow::Result<()> {
        if self.discovery.is_none() {
            self.discovery = Some(Discovery::start()?);
        }
        Ok(())
    }

    /// Aplica os eventos de descoberta; devolve os ids de aparelhos que sumiram.
    pub fn poll_discovery(&mut self) -> (bool, Vec<String>) {
        let Some(discovery) = &self.discovery else { return (false, Vec::new()) };
        let events = discovery.poll();
        let changed = !events.is_empty();
        let mut removed = Vec::new();
        for ev in events {
            match ev {
                DiscoveryEvent::Found(d) => match self.devices.iter_mut().find(|x| x.id == d.id) {
                    Some(existing) => *existing = d,
                    None => self.devices.push(d),
                },
                DiscoveryEvent::Removed(id) => {
                    self.devices.retain(|d| d.id != id);
                    removed.push(id);
                }
            }
        }
        if changed {
            self.devices.sort_by_key(|d| d.name.to_lowercase());
        }
        (changed, removed)
    }

    /// Servidor de mídia escutando em `ip` (o endereço local que alcança o aparelho).
    pub fn ensure_server(&mut self, ip: IpAddr) -> std::io::Result<Arc<MediaServer>> {
        if let Some(s) = self.server.as_ref().filter(|s| s.ip() == ip) {
            return Ok(s.clone());
        }
        self.server = None;
        let server = Arc::new(MediaServer::start(ip)?);
        self.server = Some(server.clone());
        Ok(server)
    }
}

/// Lado da interface de uma sessão: guarda o último estado conhecido e interpola a posição.
pub struct CastSession {
    pub device: Device,
    link: session::Link,
    pub connected: bool,
    pub state: PlayerState,
    time_ms: u64,
    time_at: Instant,
    /// Ignora posições vindas do aparelho logo após uma busca local (respostas atrasadas).
    hold_until: Option<Instant>,
    pub duration_ms: Option<u64>,
    pub volume: f32,
    pub muted: bool,
    /// Endereço deste computador visto pelo aparelho (usado nas URLs de mídia).
    pub local_ip: IpAddr,
}

impl CastSession {
    pub fn connect(device: Device, local_ip: IpAddr) -> Self {
        let link = session::spawn(device.addr);
        Self {
            device,
            link,
            connected: false,
            state: PlayerState::Idle,
            time_ms: 0,
            time_at: Instant::now(),
            hold_until: None,
            duration_ms: None,
            volume: 1.0,
            muted: false,
            local_ip,
        }
    }

    pub fn send(&mut self, cmd: Command) {
        let now = Instant::now();
        match &cmd {
            Command::Load(req) => {
                self.state = PlayerState::Buffering;
                self.time_ms = (req.start_secs * 1000.0) as u64;
                self.time_at = now;
                self.duration_ms = req.duration_secs.map(|d| (d * 1000.0) as u64);
                self.hold_until = Some(now + Duration::from_millis(1500));
            }
            Command::Play => {
                self.time_ms = self.position_ms();
                self.time_at = now;
                self.state = PlayerState::Playing;
            }
            Command::Pause => {
                self.time_ms = self.position_ms();
                self.time_at = now;
                self.state = PlayerState::Paused;
            }
            Command::Seek(secs) => {
                self.time_ms = (secs * 1000.0) as u64;
                self.time_at = now;
                self.hold_until = Some(now + Duration::from_millis(1500));
            }
            Command::SetVolume(v) => {
                self.volume = v.clamp(0.0, 1.0);
                self.muted = false;
            }
            Command::SetMuted(m) => self.muted = *m,
            Command::Stop => {}
        }
        let _ = self.link.commands.send(cmd);
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.state, PlayerState::Playing | PlayerState::Buffering)
    }

    pub fn position_ms(&self) -> u64 {
        let mut pos = self.time_ms;
        if self.state == PlayerState::Playing {
            pos += self.time_at.elapsed().as_millis() as u64;
        }
        match self.duration_ms {
            Some(d) if d > 0 => pos.min(d),
            _ => pos,
        }
    }

    /// Lê os eventos da thread da sessão, atualiza o estado e devolve os que a interface
    /// precisa tratar (`Connected`, `Finished`, `Failed`, `Disconnected`).
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            let ev = match self.link.events.try_recv() {
                Ok(ev) => ev,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    out.push(Event::Disconnected(None));
                    break;
                }
            };
            match ev {
                Event::Status { state, time_ms, duration_ms } => {
                    let held = self.hold_until.is_some_and(|t| Instant::now() < t);
                    if !held {
                        self.hold_until = None;
                        self.state = state;
                        self.time_ms = time_ms;
                        self.time_at = Instant::now();
                    }
                    if duration_ms.is_some() {
                        self.duration_ms = duration_ms;
                    }
                }
                Event::Volume { level, muted } => {
                    self.volume = level;
                    self.muted = muted;
                }
                Event::Connected => {
                    self.connected = true;
                    out.push(ev);
                }
                Event::Disconnected(_) => {
                    out.push(ev);
                    break;
                }
                Event::Finished | Event::Failed(_) => out.push(ev),
            }
        }
        out
    }
}

//! Sessão CASTV2 com um aparelho: uma thread dedicada mantém a conexão TLS, abre o
//! Default Media Receiver, executa os comandos vindos da interface e devolve o estado.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde_json::{Value, json};

use super::protocol::{
    CastMessage, FrameReader, NS_CONNECTION, NS_HEARTBEAT, NS_MEDIA, NS_RECEIVER, RECEIVER_ID,
};

/// Receptor de mídia padrão do Google Cast.
pub const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";

const POLL: Duration = Duration::from_millis(100);
const STATUS_EVERY: Duration = Duration::from_secs(1);
const PING_EVERY: Duration = Duration::from_secs(5);
const DEAD_AFTER: Duration = Duration::from_secs(20);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
const CLOSED_BY_DEVICE: &str = "a transmissão foi encerrada no dispositivo";

#[derive(Clone, Debug, PartialEq)]
pub struct LoadRequest {
    pub url: String,
    pub content_type: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub start_secs: f64,
    pub autoplay: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Load(Box<LoadRequest>),
    Play,
    Pause,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
    /// Fecha o receptor no aparelho e encerra a sessão.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Buffering,
    Playing,
    Paused,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected,
    Status { state: PlayerState, time_ms: u64, duration_ms: Option<u64> },
    Volume { level: f32, muted: bool },
    /// A faixa carregada chegou ao fim (IDLE / FINISHED), uma vez por `Load`.
    Finished,
    /// O receptor não conseguiu tocar a faixa carregada, uma vez por `Load`.
    Failed(String),
    Disconnected(Option<String>),
}

/// Canais para conversar com a thread da sessão. Soltar `commands` encerra a sessão.
pub struct Link {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

pub fn spawn(addr: SocketAddr) -> Link {
    spawn_with(move || Conn::open(addr))
}

fn spawn_with(open: impl FnOnce() -> Result<Conn> + Send + 'static) -> Link {
    let (commands, command_rx) = mpsc::channel();
    let (event_tx, events) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("cast-session".into()).spawn(move || {
        let result = open()
            .and_then(|conn| Worker::connect(conn, &event_tx))
            .and_then(|mut w| w.run(&command_rx, &event_tx));
        if let Err(err) = &result {
            log::warn!("cast: sessão encerrada: {err:#}");
        }
        let _ = event_tx.send(Event::Disconnected(result.err().map(|e| format!("{e:#}"))));
    });
    if let Err(err) = spawned {
        log::error!("cast: não foi possível criar a thread: {err}");
    }
    Link { commands, events }
}

/// Mantém só o que importa de uma rajada de comandos: o último `Load` (e o que veio depois),
/// o último volume e a última busca.
pub fn coalesce(mut batch: Vec<Command>) -> Vec<Command> {
    if batch.contains(&Command::Stop) {
        return vec![Command::Stop];
    }
    if let Some(i) = batch.iter().rposition(|c| matches!(c, Command::Load(_))) {
        batch.drain(..i);
    }
    let last_volume = batch.iter().rposition(|c| matches!(c, Command::SetVolume(_)));
    let last_seek = batch.iter().rposition(|c| matches!(c, Command::Seek(_)));
    batch
        .into_iter()
        .enumerate()
        .filter(|(i, c)| match c {
            Command::SetVolume(_) => Some(*i) == last_volume,
            Command::Seek(_) => Some(*i) == last_seek,
            _ => true,
        })
        .map(|(_, c)| c)
        .collect()
}

trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

struct Conn {
    stream: Box<dyn Transport>,
    reader: FrameReader,
    request_id: u64,
    last_rx: Instant,
}

impl Conn {
    fn open(addr: SocketAddr) -> Result<Self> {
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).context("sem conexão com o dispositivo")?;
        tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
        let _ = tcp.set_nodelay(true);
        // Mesmo provedor do `online.rs` (ring compila sem CMake/NASM); a falta de troca de chaves
        // pós-quântica, motivo da depreciação, não importa numa conexão local com o aparelho.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider.signature_verification_algorithms)))
            .with_no_client_auth();
        let conn = ClientConnection::new(Arc::new(config), ServerName::IpAddress(addr.ip().into()))?;
        let mut stream = StreamOwned::new(conn, tcp);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock).context("falha no TLS")?;
        }
        // Leituras curtas: o laço alterna entre comandos da interface e mensagens do aparelho.
        stream.sock.set_read_timeout(Some(POLL))?;
        Ok(Self::new(stream))
    }

    fn new(stream: impl Transport + 'static) -> Self {
        Self { stream: Box::new(stream), reader: FrameReader::default(), request_id: 0, last_rx: Instant::now() }
    }

    fn send(&mut self, destination: &str, namespace: &str, payload: Value) -> Result<()> {
        let msg = CastMessage::new(destination, namespace, payload.to_string());
        self.stream.write_all(&msg.encode())?;
        self.stream.flush()?;
        Ok(())
    }

    fn request(&mut self, destination: &str, namespace: &str, mut payload: Value) -> Result<()> {
        self.request_id += 1;
        payload["requestId"] = json!(self.request_id);
        self.send(destination, namespace, payload)
    }

    /// Próxima mensagem, esperando no máximo `POLL`.
    fn recv(&mut self) -> Result<Option<CastMessage>> {
        if let Some(msg) = self.reader.next_message() {
            return msg.map(Some);
        }
        let mut buf = [0u8; 16 * 1024];
        match self.stream.read(&mut buf) {
            Ok(0) => bail!("o dispositivo fechou a conexão"),
            Ok(n) => {
                self.last_rx = Instant::now();
                self.reader.push(&buf[..n]);
                self.reader.next_message().transpose()
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Responde PING; devolve `true` se a mensagem era de heartbeat.
    fn heartbeat(&mut self, msg: &CastMessage) -> Result<bool> {
        if msg.namespace != NS_HEARTBEAT {
            return Ok(false);
        }
        if json_type(msg) == "PING" {
            self.send(&msg.source, NS_HEARTBEAT, json!({"type": "PONG"}))?;
        }
        Ok(true)
    }
}

/// Os aparelhos usam certificados autoassinados (de uma CA do Google, sem nome de host):
/// aceita qualquer certificado, mas ainda confere as assinaturas do handshake.
#[derive(Debug)]
struct AnyCertificate(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

fn parse(msg: &CastMessage) -> Value {
    serde_json::from_str(&msg.payload).unwrap_or(Value::Null)
}

fn json_type(msg: &CastMessage) -> String {
    parse(msg)["type"].as_str().unwrap_or("").to_string()
}

fn volume_event(status: &Value) -> Option<Event> {
    let v = &status["volume"];
    let level = v["level"].as_f64()?;
    Some(Event::Volume { level: level as f32, muted: v["muted"].as_bool().unwrap_or(false) })
}

struct Worker {
    conn: Conn,
    transport: String,
    session_id: String,
    media_session: Option<i64>,
    duration_ms: Option<u64>,
    /// Um `Load` foi enviado e o receptor ainda não confirmou a mídia nova.
    awaiting_load: bool,
    /// `contentId` e `requestId` do último LOAD: identificam o status da mídia nova.
    load_url: String,
    load_request: u64,
    load_seq: u64,
    /// `load_seq` cujo evento final (`Finished`/`Failed`) já foi enviado.
    reported_seq: u64,
    /// Comandos que dependem do `mediaSessionId` da mídia que ainda está carregando.
    pending: Vec<Command>,
    last_ping: Instant,
    last_status: Instant,
}

impl Worker {
    fn connect(mut conn: Conn, events: &Sender<Event>) -> Result<Self> {
        conn.send(RECEIVER_ID, NS_CONNECTION, json!({"type": "CONNECT"}))?;
        conn.request(RECEIVER_ID, NS_RECEIVER, json!({"type": "LAUNCH", "appId": DEFAULT_MEDIA_RECEIVER}))?;
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        let (transport, session_id) = loop {
            if Instant::now() > deadline {
                bail!("o dispositivo não abriu o receptor de mídia");
            }
            let Some(msg) = conn.recv()? else { continue };
            if conn.heartbeat(&msg)? || msg.namespace != NS_RECEIVER {
                continue;
            }
            let v = parse(&msg);
            match v["type"].as_str() {
                Some("RECEIVER_STATUS") => {
                    if let Some(ev) = volume_event(&v["status"]) {
                        let _ = events.send(ev);
                    }
                    let apps = v["status"]["applications"].as_array().cloned().unwrap_or_default();
                    if let Some(app) = apps.iter().find(|a| a["appId"] == DEFAULT_MEDIA_RECEIVER)
                        && let (Some(t), Some(s)) = (app["transportId"].as_str(), app["sessionId"].as_str())
                    {
                        break (t.to_string(), s.to_string());
                    }
                }
                Some("LAUNCH_ERROR") => {
                    bail!("o dispositivo recusou o receptor de mídia ({})", v["reason"].as_str().unwrap_or("?"))
                }
                _ => {}
            }
        };
        conn.send(&transport, NS_CONNECTION, json!({"type": "CONNECT"}))?;
        let _ = events.send(Event::Connected);
        let now = Instant::now();
        Ok(Self {
            conn,
            transport,
            session_id,
            media_session: None,
            duration_ms: None,
            awaiting_load: false,
            load_url: String::new(),
            load_request: 0,
            load_seq: 0,
            reported_seq: 0,
            pending: Vec::new(),
            last_ping: now,
            last_status: now,
        })
    }

    fn run(&mut self, commands: &Receiver<Command>, events: &Sender<Event>) -> Result<()> {
        loop {
            let mut batch = Vec::new();
            loop {
                match commands.try_recv() {
                    Ok(c) => batch.push(c),
                    Err(TryRecvError::Empty) => break,
                    // A interface soltou a sessão (app fechando ou outro aparelho escolhido).
                    Err(TryRecvError::Disconnected) => {
                        batch = vec![Command::Stop];
                        break;
                    }
                }
            }
            for cmd in coalesce(batch) {
                if cmd == Command::Stop {
                    self.stop_app();
                    return Ok(());
                }
                self.execute(cmd)?;
            }

            while let Some(msg) = self.conn.recv()? {
                self.handle(msg, events)?;
            }

            let now = Instant::now();
            if now.duration_since(self.conn.last_rx) > DEAD_AFTER {
                bail!("o dispositivo parou de responder");
            }
            if now.duration_since(self.last_ping) >= PING_EVERY {
                self.last_ping = now;
                self.conn.send(RECEIVER_ID, NS_HEARTBEAT, json!({"type": "PING"}))?;
            }
            if now.duration_since(self.last_status) >= STATUS_EVERY
                && (self.media_session.is_some() || self.awaiting_load)
            {
                self.last_status = now;
                let transport = self.transport.clone();
                self.conn.request(&transport, NS_MEDIA, json!({"type": "GET_STATUS"}))?;
            }
        }
    }

    fn stop_app(&mut self) {
        let session = self.session_id.clone();
        let transport = self.transport.clone();
        let _ = self.conn.request(RECEIVER_ID, NS_RECEIVER, json!({"type": "STOP", "sessionId": session}));
        let _ = self.conn.send(&transport, NS_CONNECTION, json!({"type": "CLOSE"}));
        let _ = self.conn.send(RECEIVER_ID, NS_CONNECTION, json!({"type": "CLOSE"}));
    }

    fn execute(&mut self, cmd: Command) -> Result<()> {
        let transport = self.transport.clone();
        match cmd {
            Command::Load(req) => {
                let mut metadata = json!({
                    "metadataType": 3,
                    "title": req.title,
                    "artist": req.artist,
                    "albumName": req.album,
                });
                if let Some(url) = &req.cover_url {
                    metadata["images"] = json!([{ "url": url }]);
                }
                let mut media = json!({
                    "contentId": req.url,
                    "contentUrl": req.url,
                    "contentType": req.content_type,
                    "streamType": "BUFFERED",
                    "metadata": metadata,
                });
                if let Some(d) = req.duration_secs {
                    media["duration"] = json!(d);
                }
                let payload = json!({
                    "type": "LOAD",
                    "sessionId": self.session_id,
                    "media": media,
                    "autoplay": req.autoplay,
                    "currentTime": req.start_secs,
                });
                self.load_seq += 1;
                self.awaiting_load = true;
                self.duration_ms = req.duration_secs.map(|d| (d * 1000.0) as u64);
                self.pending.clear();
                self.load_url = req.url.clone();
                self.conn.request(&transport, NS_MEDIA, payload)?;
                self.load_request = self.conn.request_id;
            }
            Command::Play | Command::Pause | Command::Seek(_) => {
                let Some(msid) = self.media_session.filter(|_| !self.awaiting_load) else {
                    self.pending.push(cmd);
                    return Ok(());
                };
                let payload = match cmd {
                    Command::Play => json!({"type": "PLAY", "mediaSessionId": msid}),
                    Command::Pause => json!({"type": "PAUSE", "mediaSessionId": msid}),
                    Command::Seek(secs) => json!({"type": "SEEK", "mediaSessionId": msid, "currentTime": secs}),
                    _ => unreachable!(),
                };
                self.conn.request(&transport, NS_MEDIA, payload)?;
                self.last_status = Instant::now() - STATUS_EVERY;
            }
            Command::SetVolume(level) => {
                let level = level.clamp(0.0, 1.0);
                self.conn.request(RECEIVER_ID, NS_RECEIVER, json!({"type": "SET_VOLUME", "volume": {"level": level}}))?;
            }
            Command::SetMuted(muted) => {
                self.conn.request(RECEIVER_ID, NS_RECEIVER, json!({"type": "SET_VOLUME", "volume": {"muted": muted}}))?;
            }
            Command::Stop => {}
        }
        Ok(())
    }

    fn fail_load(&mut self, events: &Sender<Event>, reason: &str) {
        self.awaiting_load = false;
        self.pending.clear();
        if self.reported_seq != self.load_seq {
            self.reported_seq = self.load_seq;
            let _ = events.send(Event::Failed(reason.to_string()));
        }
    }

    fn handle(&mut self, msg: CastMessage, events: &Sender<Event>) -> Result<()> {
        if self.conn.heartbeat(&msg)? {
            return Ok(());
        }
        let v = parse(&msg);
        let kind = v["type"].as_str().unwrap_or("");
        match msg.namespace.as_str() {
            NS_CONNECTION if kind == "CLOSE" && msg.source == self.transport => bail!(CLOSED_BY_DEVICE),
            NS_RECEIVER if kind == "RECEIVER_STATUS" => {
                if let Some(ev) = volume_event(&v["status"]) {
                    let _ = events.send(ev);
                }
                let apps = v["status"]["applications"].as_array().cloned().unwrap_or_default();
                if !apps.iter().any(|a| a["sessionId"] == self.session_id.as_str()) {
                    bail!(CLOSED_BY_DEVICE);
                }
            }
            NS_MEDIA => match kind {
                "MEDIA_STATUS" => {
                    let entries = v["status"].as_array().cloned().unwrap_or_default();
                    if let Some(entry) = entries.first() {
                        self.media_status(entry, v["requestId"].as_u64().unwrap_or(0), events)?;
                    }
                }
                "LOAD_FAILED" => {
                    if self.awaiting_load {
                        self.fail_load(events, "o Chromecast não conseguiu carregar a faixa");
                    }
                }
                "INVALID_REQUEST" | "INVALID_PLAYER_STATE" => {
                    log::warn!("cast: pedido recusado: {}", msg.payload);
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn media_status(&mut self, entry: &Value, request_id: u64, events: &Sender<Event>) -> Result<()> {
        let msid = entry["mediaSessionId"].as_i64();
        let state = match entry["playerState"].as_str().unwrap_or("IDLE") {
            "PLAYING" => PlayerState::Playing,
            "PAUSED" => PlayerState::Paused,
            "BUFFERING" | "LOADING" => PlayerState::Buffering,
            _ => PlayerState::Idle,
        };
        let idle_reason = entry["idleReason"].as_str().unwrap_or("");

        if self.awaiting_load {
            // Uma resposta a um GET_STATUS enviado antes do LOAD ainda descreve a mídia anterior:
            // adotá-la prenderia a sessão no `mediaSessionId` antigo e o `Finished` nunca viria.
            // Só vale o status que responde ao LOAD, que traz a URL nova (token único) ou,
            // sem `media`, um `mediaSessionId` diferente do anterior.
            let content = entry["media"]["contentId"].as_str();
            let for_load = (self.load_request != 0 && request_id == self.load_request)
                || match content {
                    Some(url) => url == self.load_url,
                    None => msid.is_some() && msid != self.media_session,
                };
            let stale = !for_load && (content.is_some() || (msid.is_some() && msid == self.media_session));
            if state == PlayerState::Idle {
                if idle_reason == "ERROR" && !stale {
                    self.fail_load(events, "o Chromecast não conseguiu tocar a faixa");
                }
                // Senão é o fim da mídia anterior (INTERRUPTED/FINISHED): ignora.
                return Ok(());
            }
            if !for_load {
                return Ok(());
            }
            self.awaiting_load = false;
            self.media_session = msid;
            for cmd in std::mem::take(&mut self.pending) {
                self.execute(cmd)?;
            }
        } else if msid.is_some() && self.media_session.is_some() && msid != self.media_session {
            return Ok(());
        }

        if let Some(d) = entry["media"]["duration"].as_f64().filter(|d| *d > 0.0) {
            self.duration_ms = Some((d * 1000.0) as u64);
        }
        if state == PlayerState::Idle && self.reported_seq != self.load_seq {
            match idle_reason {
                "FINISHED" => {
                    self.reported_seq = self.load_seq;
                    let _ = events.send(Event::Finished);
                }
                "ERROR" => self.fail_load(events, "o Chromecast não conseguiu tocar a faixa"),
                _ => {}
            }
        }
        let time_ms = (entry["currentTime"].as_f64().unwrap_or(0.0).max(0.0) * 1000.0) as u64;
        let _ = events.send(Event::Status { state, time_ms, duration_ms: self.duration_ms });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(n: u8) -> Command {
        Command::Load(Box::new(LoadRequest {
            url: format!("http://x/{n}"),
            content_type: "audio/mpeg".into(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            cover_url: None,
            duration_secs: None,
            start_secs: 0.0,
            autoplay: true,
        }))
    }

    /// Aparelho falso (sem TLS) que segue o roteiro do Default Media Receiver.
    struct FakeDevice {
        stream: TcpStream,
        reader: FrameReader,
    }

    impl FakeDevice {
        fn send(&mut self, source: &str, ns: &str, payload: Value) {
            let mut msg = CastMessage::new("sender-0", ns, payload.to_string());
            msg.source = source.into();
            self.stream.write_all(&msg.encode()).unwrap();
        }

        /// Próxima mensagem do tipo `kind`, ignorando GET_STATUS e heartbeats.
        fn expect(&mut self, kind: &str) -> (CastMessage, Value) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                assert!(Instant::now() < deadline, "esperava {kind}");
                if let Some(msg) = self.reader.next_message() {
                    let msg = msg.unwrap();
                    let v = parse(&msg);
                    let t = v["type"].as_str().unwrap_or("").to_string();
                    if t == kind {
                        return (msg, v);
                    }
                    assert!(matches!(t.as_str(), "GET_STATUS" | "PING" | "PONG"), "inesperado: {}", msg.payload);
                    continue;
                }
                let mut buf = [0u8; 4096];
                match self.stream.read(&mut buf) {
                    Ok(0) => panic!("conexão fechada esperando {kind}"),
                    Ok(n) => self.reader.push(&buf[..n]),
                    Err(_) => {}
                }
            }
        }

        fn media_status(&mut self, entry: Value) {
            self.send("t1", NS_MEDIA, json!({"type": "MEDIA_STATUS", "status": [entry], "requestId": 0}));
        }
    }

    fn next_event(link: &Link) -> Event {
        loop {
            match link.events.recv_timeout(Duration::from_secs(5)).expect("evento") {
                Event::Status { .. } | Event::Volume { .. } => continue,
                ev => return ev,
            }
        }
    }

    #[test]
    fn session_against_fake_device() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let device = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let mut d = FakeDevice { stream, reader: FrameReader::default() };
            let (msg, _) = d.expect("CONNECT");
            assert_eq!(msg.destination, RECEIVER_ID);
            let (_, v) = d.expect("LAUNCH");
            assert_eq!(v["appId"], DEFAULT_MEDIA_RECEIVER);
            d.send(RECEIVER_ID, NS_RECEIVER, json!({"type": "RECEIVER_STATUS", "status": {
                "applications": [{"appId": DEFAULT_MEDIA_RECEIVER, "sessionId": "s1", "transportId": "t1"}],
                "volume": {"level": 0.4, "muted": false}}}));
            let (msg, _) = d.expect("CONNECT");
            assert_eq!(msg.destination, "t1");

            // Rajadas de comandos podem ou não ser agrupadas: vale o último LOAD.
            let (msg, v) = loop {
                let (msg, v) = d.expect("LOAD");
                if v["media"]["contentId"] == "http://x/2" {
                    break (msg, v);
                }
            };
            assert_eq!(msg.destination, "t1");
            assert_eq!(v["sessionId"], "s1");
            assert_eq!(v["media"]["contentId"], "http://x/2");
            assert_eq!(v["media"]["metadata"]["metadataType"], 3);
            // O volume não depende da mídia: sai na hora; PAUSE/SEEK esperam o `mediaSessionId`.
            let (msg, v) = d.expect("SET_VOLUME");
            assert_eq!(msg.destination, RECEIVER_ID);
            assert_eq!(v["volume"]["level"], 0.25);
            // Fim da mídia anterior chegando atrasado: não pode virar `Finished`.
            d.media_status(json!({"mediaSessionId": 1, "playerState": "IDLE", "idleReason": "FINISHED"}));
            d.media_status(json!({"mediaSessionId": 2, "playerState": "PLAYING", "currentTime": 5.0}));

            let (_, v) = d.expect("PAUSE");
            assert_eq!(v["mediaSessionId"], 2);
            let (_, v) = d.expect("SEEK");
            assert_eq!(v["currentTime"], 42.0);

            d.send(RECEIVER_ID, NS_HEARTBEAT, json!({"type": "PING"}));
            d.expect("PONG");
            for _ in 0..2 {
                d.media_status(json!({"mediaSessionId": 2, "playerState": "IDLE", "idleReason": "FINISHED"}));
            }
            // Segunda faixa: o receptor não consegue baixá-la.
            d.expect("LOAD");
            d.send("t1", NS_MEDIA, json!({"type": "LOAD_FAILED"}));
            d.media_status(json!({"mediaSessionId": 3, "playerState": "IDLE", "idleReason": "ERROR"}));

            let (_, v) = d.expect("STOP");
            assert_eq!(v["sessionId"], "s1");
        });

        let link = spawn_with(move || {
            let stream = TcpStream::connect(addr)?;
            stream.set_read_timeout(Some(POLL))?;
            Ok(Conn::new(stream))
        });
        assert_eq!(next_event(&link), Event::Connected);
        link.commands.send(load(1)).unwrap();
        link.commands.send(load(2)).unwrap();
        link.commands.send(Command::Pause).unwrap();
        link.commands.send(Command::Seek(42.0)).unwrap();
        link.commands.send(Command::SetVolume(0.25)).unwrap();
        assert_eq!(next_event(&link), Event::Finished);
        link.commands.send(load(3)).unwrap();
        assert!(matches!(next_event(&link), Event::Failed(_)));
        // Nenhum `Finished`/`Failed` repetido.
        let extra = link.events.recv_timeout(Duration::from_millis(400));
        assert!(!matches!(extra, Ok(Event::Finished | Event::Failed(_))), "{extra:?}");
        drop(link.commands);
        device.join().unwrap();
        assert!(matches!(link.events.recv_timeout(Duration::from_secs(5)), Ok(Event::Disconnected(None))));
    }

    /// Status atrasado da mídia anterior (resposta a um GET_STATUS de antes do LOAD) não pode
    /// ser adotado como a mídia nova: senão a fila para de avançar.
    #[test]
    fn stale_status_after_load_does_not_stall_queue() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (step_tx, step_rx) = mpsc::channel::<()>();
        let device = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let mut d = FakeDevice { stream, reader: FrameReader::default() };
            d.expect("CONNECT");
            d.expect("LAUNCH");
            d.send(RECEIVER_ID, NS_RECEIVER, json!({"type": "RECEIVER_STATUS", "status": {
                "applications": [{"appId": DEFAULT_MEDIA_RECEIVER, "sessionId": "s1", "transportId": "t1"}]}}));
            d.expect("CONNECT");

            // Primeira faixa: reconhecida pela URL.
            let (_, v) = d.expect("LOAD");
            assert_eq!(v["media"]["contentId"], "http://x/1");
            d.media_status(json!({"mediaSessionId": 1, "playerState": "PLAYING",
                "media": {"contentId": "http://x/1"}}));
            step_tx.send(()).unwrap();

            // Segunda faixa: o status velho (mídia 1) chega depois do LOAD; a resposta ao LOAD
            // vem sem `media`, identificada pelo `requestId`.
            let (_, v) = d.expect("LOAD");
            assert_eq!(v["media"]["contentId"], "http://x/2");
            let load_id = v["requestId"].as_u64().unwrap();
            d.media_status(json!({"mediaSessionId": 1, "playerState": "PLAYING", "currentTime": 200.0,
                "media": {"contentId": "http://x/1"}}));
            d.send("t1", NS_MEDIA, json!({"type": "MEDIA_STATUS", "requestId": load_id,
                "status": [{"mediaSessionId": 2, "playerState": "BUFFERING"}]}));
            d.media_status(json!({"mediaSessionId": 2, "playerState": "PLAYING"}));
            d.media_status(json!({"mediaSessionId": 2, "playerState": "IDLE", "idleReason": "FINISHED"}));

            // Terceira faixa: status velho sem `media` (mesmo `mediaSessionId` da anterior).
            let (_, v) = d.expect("LOAD");
            assert_eq!(v["media"]["contentId"], "http://x/3");
            d.media_status(json!({"mediaSessionId": 2, "playerState": "PLAYING"}));
            d.media_status(json!({"mediaSessionId": 3, "playerState": "PLAYING",
                "media": {"contentId": "http://x/3"}}));
            d.media_status(json!({"mediaSessionId": 3, "playerState": "IDLE", "idleReason": "FINISHED"}));
            d.expect("STOP");
        });

        let link = spawn_with(move || {
            let stream = TcpStream::connect(addr)?;
            stream.set_read_timeout(Some(POLL))?;
            Ok(Conn::new(stream))
        });
        assert_eq!(next_event(&link), Event::Connected);
        link.commands.send(load(1)).unwrap();
        step_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Garante que o status da faixa 1 foi processado antes do próximo LOAD.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(link.events.recv_timeout(Duration::from_secs(5)), Ok(Event::Status { .. })) {
            assert!(Instant::now() < deadline);
        }
        link.commands.send(load(2)).unwrap();
        assert_eq!(next_event(&link), Event::Finished);
        link.commands.send(load(3)).unwrap();
        assert_eq!(next_event(&link), Event::Finished);
        drop(link.commands);
        device.join().unwrap();
    }

    #[test]
    fn coalesces_bursts() {
        use Command::*;
        let out = coalesce(vec![SetVolume(0.1), load(1), Pause, load(2), Seek(1.0), SetVolume(0.2), Seek(2.0), SetVolume(0.3)]);
        assert_eq!(out, vec![load(2), Seek(2.0), SetVolume(0.3)]);
        assert_eq!(coalesce(vec![Play, Stop, load(1)]), vec![Stop]);
        assert_eq!(coalesce(vec![Play, Pause]), vec![Play, Pause]);
    }
}

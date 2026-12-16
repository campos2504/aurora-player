//! Servidor HTTP mínimo que entrega ao Chromecast só a faixa transmitida no momento (e a capa),
//! em URLs com token aleatório. Suporta `Range`, que o receptor usa para buscar posições.

use std::io::{self, Read, Seek, SeekFrom};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tiny_http::{Header, Method, Request, Response, StatusCode};

struct Served {
    token: String,
    audio: PathBuf,
    audio_type: &'static str,
    cover: Option<(PathBuf, &'static str)>,
}

/// Pedidos atendidos ao mesmo tempo; o receptor usa poucas conexões, o resto recebe 503.
const MAX_HANDLERS: usize = 8;

pub struct MediaServer {
    server: Arc<tiny_http::Server>,
    ip: IpAddr,
    port: u16,
    current: Arc<Mutex<Option<Served>>>,
}

impl MediaServer {
    /// Escuta só no endereço local que alcança o aparelho, numa porta livre qualquer.
    pub fn start(ip: IpAddr) -> io::Result<Self> {
        Self::bind(SocketAddr::new(ip, 0))
    }

    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Self::bind_limited(addr, MAX_HANDLERS)
    }

    fn bind_limited(addr: SocketAddr, max_handlers: usize) -> io::Result<Self> {
        let server = Arc::new(tiny_http::Server::http(addr).map_err(io::Error::other)?);
        let bound = server.server_addr().to_ip();
        let port = bound.map_or(0, |a| a.port());
        let current: Arc<Mutex<Option<Served>>> = Arc::default();
        let active = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new().name("cast-http".into()).spawn({
            let server = server.clone();
            let current = current.clone();
            move || {
                for request in server.incoming_requests() {
                    let slot = Slot::take(&active);
                    if active.load(Ordering::Acquire) > max_handlers {
                        let _ = request.respond(Response::empty(StatusCode(503)));
                        continue;
                    }
                    let current = current.clone();
                    // Uma thread por pedido: o receptor abre conexões paralelas e longas.
                    let _ = std::thread::Builder::new().name("cast-http-req".into()).spawn(move || {
                        let _slot = slot;
                        handle(request, &current);
                    });
                }
            }
        })?;
        Ok(Self { server, ip: bound.map_or(addr.ip(), |a| a.ip()), port, current })
    }

    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Passa a servir `audio` (e a capa) sob um token novo; o anterior deixa de valer.
    pub fn serve(&self, audio: &Path, audio_type: &'static str, cover: Option<&Path>) -> String {
        let token = format!("{:032x}", rand::random::<u128>());
        let cover = cover.and_then(|c| image_type(c).map(|t| (c.to_path_buf(), t)));
        *self.current.lock().unwrap() =
            Some(Served { token: token.clone(), audio: audio.to_path_buf(), audio_type, cover });
        token
    }

    pub fn clear(&self) {
        *self.current.lock().unwrap() = None;
    }
}

/// Vaga de atendimento: liberada quando o pedido termina (inclusive em pânico).
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(active: &Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self(active.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for MediaServer {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

/// Tipo MIME aceito pelo Default Media Receiver, ou `None` se o formato não toca no Chromecast.
pub fn content_type(path: &Path) -> Option<&'static str> {
    let ext = crate::formats::extension(path)?;
    match ext.as_str() {
        "mp3" => Some("audio/mpeg"),
        "flac" => Some("audio/flac"),
        "m4a" | "m4b" | "mp4" => {
            // ALAC em contêiner MP4 não é decodificado pelo receptor.
            if is_alac(path) { None } else { Some("audio/mp4") }
        }
        "aac" => Some("audio/aac"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "webm" => Some("audio/webm"),
        "wav" | "wave" => Some("audio/wav"),
        _ => None,
    }
}

pub fn image_type(path: &Path) -> Option<&'static str> {
    let ext = crate::formats::extension(path)?;
    match ext.as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn is_alac(path: &Path) -> bool {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::mp4::{Mp4Codec, Mp4File};
    let Ok(file) = crate::library_source::open_file(path) else { return false };
    let mut reader = io::BufReader::new(file);
    let options = ParseOptions::new().read_tags(false).read_cover_art(false);
    Mp4File::read_from(&mut reader, options).is_ok_and(|f| f.properties().codec() == Some(Mp4Codec::ALAC))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteRange {
    Full,
    /// Intervalo inclusivo `[início, fim]`.
    Partial(u64, u64),
    Unsatisfiable,
}

/// Interpreta um cabeçalho `Range: bytes=…` (apenas um intervalo; múltiplos viram resposta completa).
pub fn parse_range(header: Option<&str>, len: u64) -> ByteRange {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else { return ByteRange::Full };
    if spec.contains(',') {
        return ByteRange::Full;
    }
    let Some((start, end)) = spec.trim().split_once('-') else { return ByteRange::Full };
    let (start, end) = (start.trim(), end.trim());
    let parsed = if start.is_empty() {
        // Sufixo: os últimos N bytes.
        match end.parse::<u64>() {
            Ok(0) => return ByteRange::Unsatisfiable,
            Ok(n) => Some((len.saturating_sub(n), len.saturating_sub(1))),
            Err(_) => None,
        }
    } else {
        match (start.parse::<u64>(), end) {
            (Ok(s), "") => Some((s, len.saturating_sub(1))),
            (Ok(s), e) => e.parse::<u64>().ok().filter(|&e| e >= s).map(|e| (s, e.min(len.saturating_sub(1)))),
            _ => None,
        }
    };
    match parsed {
        None => ByteRange::Full,
        Some((s, _)) if s >= len => ByteRange::Unsatisfiable,
        Some((s, e)) => ByteRange::Partial(s, e),
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("cabeçalho ASCII")
}

fn handle(request: Request, current: &Mutex<Option<Served>>) {
    let status = |code: u16| Response::empty(StatusCode(code)).with_header(header("Access-Control-Allow-Origin", "*"));
    if !matches!(request.method(), Method::Get | Method::Head) {
        let _ = request.respond(status(405));
        return;
    }
    let path = request.url().split(['?', '#']).next().unwrap_or("").to_string();
    let target = {
        let current = current.lock().unwrap();
        let mut parts = path.trim_start_matches('/').split('/');
        match (parts.next(), parts.next(), parts.next(), parts.next(), current.as_ref()) {
            (Some("t"), Some(token), Some(kind), None, Some(served)) if token == served.token => match kind {
                "audio" => Some((served.audio.clone(), served.audio_type)),
                "cover" => served.cover.clone(),
                _ => None,
            },
            _ => None,
        }
    };
    let Some((file_path, mime)) = target else {
        let _ = request.respond(status(404));
        return;
    };
    let Ok(mut file) = crate::library_source::open_file(&file_path) else {
        let _ = request.respond(status(404));
        return;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let range = request.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.as_str().to_string());

    let mut headers = vec![
        header("Content-Type", mime),
        header("Accept-Ranges", "bytes"),
        header("Access-Control-Allow-Origin", "*"),
        header("Cache-Control", "no-store"),
    ];
    let (code, start, count) = match parse_range(range.as_deref(), len) {
        ByteRange::Full => (200, 0, len),
        ByteRange::Partial(s, e) => {
            headers.push(header("Content-Range", &format!("bytes {s}-{e}/{len}")));
            (206, s, e - s + 1)
        }
        ByteRange::Unsatisfiable => {
            let _ = request.respond(status(416).with_header(header("Content-Range", &format!("bytes */{len}"))));
            return;
        }
    };
    if file.seek(SeekFrom::Start(start)).is_err() {
        let _ = request.respond(status(500));
        return;
    }
    // Sem `chunked`: o receptor espera `Content-Length` exato nas respostas parciais.
    let response = Response::new(StatusCode(code), headers, file.take(count), Some(count as usize), None)
        .with_chunked_threshold(usize::MAX);
    // Erros aqui são normais: o receptor cancela conexões ao buscar outra posição.
    let _ = request.respond(response);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::net::TcpStream;
    use std::time::Duration;

    #[test]
    fn range_parsing() {
        use ByteRange::*;
        assert_eq!(parse_range(None, 100), Full);
        assert_eq!(parse_range(Some("bytes=0-"), 100), Partial(0, 99));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Partial(10, 19));
        assert_eq!(parse_range(Some("bytes=90-500"), 100), Partial(90, 99));
        assert_eq!(parse_range(Some("bytes=-30"), 100), Partial(70, 99));
        assert_eq!(parse_range(Some("bytes=-300"), 100), Partial(0, 99));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=20-10"), 100), Full);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), Full);
        assert_eq!(parse_range(Some("items=0-1"), 100), Full);
        assert_eq!(parse_range(Some("bytes=abc"), 100), Full);
    }

    #[test]
    fn content_types() {
        let ct = |p: &str| content_type(Path::new(p));
        assert_eq!(ct("a.MP3"), Some("audio/mpeg"));
        assert_eq!(ct("a.flac"), Some("audio/flac"));
        assert_eq!(ct("/não/existe.m4a"), Some("audio/mp4"));
        assert_eq!(ct("a.aac"), Some("audio/aac"));
        assert_eq!(ct("a.ogg"), Some("audio/ogg"));
        assert_eq!(ct("a.opus"), Some("audio/ogg"));
        assert_eq!(ct("a.wav"), Some("audio/wav"));
        for unsupported in ["a.aiff", "a.aif", "a.caf", "a.mka", "a.alac", "a.ape", "a.wv", "a.dsf", "a.DFF", "a.flac#03", "sem-extensão"] {
            assert_eq!(ct(unsupported), None, "{unsupported}");
        }
        assert_eq!(image_type(Path::new("c.JPG")), Some("image/jpeg"));
        assert_eq!(image_type(Path::new("c.png")), Some("image/png"));
        assert_eq!(image_type(Path::new("c.bmp")), None);
    }

    /// Faz um pedido HTTP/1.1 cru e devolve (status, cabeçalhos em minúsculas, corpo).
    fn get(port: u16, method: &str, path: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
        if let Some(r) = range {
            req.push_str(&format!("Range: {r}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]).to_lowercase();
        let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, head, raw[split + 4..].to_vec())
    }

    #[test]
    fn serves_ranges_and_rejects_unknown_tokens() {
        let dir = std::env::temp_dir().join(format!("aurora-cast-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("faixa.flac");
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&audio, &data).unwrap();
        let cover = dir.join("capa.png");
        std::fs::write(&cover, b"PNGDATA").unwrap();

        let server = MediaServer::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = server.port();
        assert_ne!(port, 0);
        assert_eq!(get(port, "GET", "/t/qualquer/audio", None).0, 404);

        let token = server.serve(&audio, "audio/flac", Some(&cover));
        assert_eq!(token.len(), 32);
        let url = format!("/t/{token}/audio");

        let (code, head, body) = get(port, "GET", &url, None);
        assert_eq!(code, 200);
        assert!(head.contains("content-type: audio/flac"), "{head}");
        assert!(head.contains("accept-ranges: bytes"));
        assert!(head.contains("content-length: 10000"));
        assert!(!head.contains("chunked"));
        assert_eq!(body, data);

        let (code, head, body) = get(port, "GET", &url, Some("bytes=100-199"));
        assert_eq!(code, 206);
        assert!(head.contains("content-range: bytes 100-199/10000"), "{head}");
        assert!(head.contains("content-length: 100"));
        assert_eq!(body, &data[100..200]);

        let (code, _, body) = get(port, "GET", &url, Some("bytes=9990-"));
        assert_eq!(code, 206);
        assert_eq!(body, &data[9990..]);

        let (code, _, body) = get(port, "GET", &url, Some("bytes=-5"));
        assert_eq!(code, 206);
        assert_eq!(body, &data[9995..]);

        let (code, head, _) = get(port, "GET", &url, Some("bytes=20000-"));
        assert_eq!(code, 416);
        assert!(head.contains("content-range: bytes */10000"));

        let (code, head, body) = get(port, "HEAD", &url, None);
        assert_eq!(code, 200);
        assert!(head.contains("content-length: 10000"));
        assert!(body.is_empty());

        let (code, head, body) = get(port, "GET", &format!("/t/{token}/cover?x=1"), None);
        assert_eq!(code, 200);
        assert!(head.contains("content-type: image/png"));
        assert_eq!(body, b"PNGDATA");

        assert_eq!(get(port, "GET", &format!("/t/{token}/outro"), None).0, 404);
        assert_eq!(get(port, "GET", &format!("/t/{token}x/audio"), None).0, 404);
        assert_eq!(get(port, "GET", "/", None).0, 404);
        assert_eq!(get(port, "POST", &url, None).0, 405);

        // Token antigo deixa de valer quando outra faixa é servida.
        let token2 = server.serve(&audio, "audio/flac", None);
        assert_ne!(token, token2);
        assert_eq!(get(port, "GET", &url, None).0, 404);
        assert_eq!(get(port, "GET", &format!("/t/{token2}/cover"), None).0, 404);
        server.clear();
        assert_eq!(get(port, "GET", &format!("/t/{token2}/audio"), None).0, 404);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_concurrent_handlers_and_stops_on_drop() {
        let dir = std::env::temp_dir().join(format!("aurora-cast-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Arquivo esparso grande: o cliente que não lê prende a vaga escrevendo no socket.
        let audio = dir.join("grande.flac");
        File::create(&audio).unwrap().set_len(1 << 30).unwrap();

        let server = MediaServer::bind_limited("127.0.0.1:0".parse().unwrap(), 1).unwrap();
        assert_eq!(server.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
        let port = server.port();
        let token = server.serve(&audio, "audio/flac", None);
        let mut busy = TcpStream::connect(("127.0.0.1", port)).unwrap();
        busy.write_all(format!("GET /t/{token}/audio HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).unwrap();
        let mut first = [0u8; 12];
        busy.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"HTTP/1.1 200");
        assert_eq!(get(port, "GET", &format!("/t/{token}/audio"), Some("bytes=0-9")).0, 503);
        drop(busy);
        // Vaga liberada quando o primeiro pedido termina (o envio falha com o cliente fechado).
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while get(port, "GET", &format!("/t/{token}/audio"), Some("bytes=0-9")).0 != 206 {
            assert!(std::time::Instant::now() < deadline, "vaga não foi liberada");
            std::thread::sleep(Duration::from_millis(20));
        }

        drop(server);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(std::time::Instant::now() < deadline, "servidor seguiu escutando");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

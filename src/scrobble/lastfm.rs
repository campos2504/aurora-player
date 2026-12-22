//! Last.fm (https://www.last.fm/api): exige API key + shared secret do aplicativo e uma chave
//! de sessão por usuário, obtida pelo fluxo de autorização no navegador.
//!
//! A chave do aplicativo vem das variáveis de compilação `AURORA_LASTFM_API_KEY` e
//! `AURORA_LASTFM_SECRET`, ou dos ajustes (usuários avançados).

use md5::{Digest, Md5};
use serde_json::Value;

use super::{Scrobble, SendError, TrackInfo, is_transient_status, read_body};
use crate::online::agent;

pub const API: &str = "https://ws.audioscrobbler.com/2.0/";
/// Máximo de scrobbles por requisição.
pub const BATCH: usize = 50;
/// O Last.fm recusa scrobbles com mais de 14 dias.
pub const MAX_AGE_SECS: u64 = 14 * 24 * 60 * 60;

pub const BUILTIN_API_KEY: Option<&str> = option_env!("AURORA_LASTFM_API_KEY");
pub const BUILTIN_SECRET: Option<&str> = option_env!("AURORA_LASTFM_SECRET");

/// Credenciais do aplicativo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppKey {
    pub api_key: String,
    pub secret: String,
}

impl AppKey {
    /// A chave dos ajustes tem prioridade sobre a embutida (precisa das duas partes).
    pub fn resolve(custom_key: &str, custom_secret: Option<&str>) -> Option<Self> {
        let custom_key = custom_key.trim();
        if let Some(secret) = custom_secret.map(str::trim).filter(|s| !s.is_empty())
            && !custom_key.is_empty()
        {
            return Some(Self { api_key: custom_key.to_string(), secret: secret.to_string() });
        }
        match (BUILTIN_API_KEY, BUILTIN_SECRET) {
            (Some(k), Some(s)) if !k.trim().is_empty() && !s.trim().is_empty() => {
                Some(Self { api_key: k.trim().to_string(), secret: s.trim().to_string() })
            }
            _ => None,
        }
    }

    pub fn auth_url(&self, token: &str) -> String {
        format!("https://www.last.fm/api/auth/?api_key={}&token={}", self.api_key, token)
    }
}

/// `api_sig`: MD5 de `nome+valor` de todos os parâmetros em ordem alfabética (sem `format` e
/// `callback`), seguido do shared secret.
pub fn sign(params: &[(String, String)], secret: &str) -> String {
    let mut sorted: Vec<&(String, String)> = params.iter().filter(|(k, _)| k != "format" && k != "callback").collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Md5::new();
    for (k, v) in sorted {
        hasher.update(k.as_bytes());
        hasher.update(v.as_bytes());
    }
    hasher.update(secret.as_bytes());
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn p(k: impl Into<String>, v: impl Into<String>) -> (String, String) {
    (k.into(), v.into())
}

/// Parâmetros completos (com `api_key`, `api_sig` e `format=json`) de um método.
pub fn signed_params(method: &str, mut params: Vec<(String, String)>, key: &AppKey) -> Vec<(String, String)> {
    params.push(p("method", method));
    params.push(p("api_key", &key.api_key));
    let sig = sign(&params, &key.secret);
    params.push(p("api_sig", sig));
    params.push(p("format", "json"));
    params
}

fn track_params(t: &TrackInfo, suffix: &str) -> Vec<(String, String)> {
    let mut out = vec![p(format!("artist{suffix}"), &t.artist), p(format!("track{suffix}"), &t.title)];
    if !t.album.is_empty() {
        out.push(p(format!("album{suffix}"), &t.album));
    }
    if !t.album_artist.is_empty() && t.album_artist != t.artist {
        out.push(p(format!("albumArtist{suffix}"), &t.album_artist));
    }
    if let Some(n) = t.track_no {
        out.push(p(format!("trackNumber{suffix}"), n.to_string()));
    }
    if t.duration_ms >= 1000 {
        out.push(p(format!("duration{suffix}"), (t.duration_ms / 1000).to_string()));
    }
    out
}

pub fn now_playing_params(t: &TrackInfo, session: &str, key: &AppKey) -> Vec<(String, String)> {
    let mut params = track_params(t, "");
    params.push(p("sk", session));
    signed_params("track.updateNowPlaying", params, key)
}

/// Parâmetros de `track.scrobble` (até [`BATCH`] itens, com índices `[i]`).
pub fn scrobble_params(items: &[Scrobble], session: &str, key: &AppKey) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (i, s) in items.iter().take(BATCH).enumerate() {
        let suffix = format!("[{i}]");
        params.extend(track_params(&s.track, &suffix));
        params.push(p(format!("timestamp{suffix}"), s.listened_at.to_string()));
    }
    params.push(p("sk", session));
    signed_params("track.scrobble", params, key)
}

/// Classifica os códigos de erro do Last.fm (https://www.last.fm/api/errorcodes).
pub fn classify_error(code: i64, message: &str) -> SendError {
    let msg = format!("Last.fm: {message} ({code})");
    match code {
        // Falha de autenticação, sessão inválida, API key inválida/suspensa, token expirado.
        4 | 9 | 10 | 15 | 26 => SendError::Auth(msg),
        // Operação falhou, serviço fora do ar, erro temporário, limite de requisições.
        8 | 11 | 16 | 29 => SendError::Retry(msg),
        _ => SendError::Rejected(msg),
    }
}

fn post(params: &[(String, String)]) -> Result<Value, SendError> {
    let res = agent()
        .post(API)
        .config()
        .http_status_as_error(false)
        .build()
        .send_form(params.iter().map(|(k, v)| (k.as_str(), v.as_str())))?;
    let (status, body) = read_body(res)?;
    let json: Option<Value> = serde_json::from_str(&body).ok();
    if let Some(err) = json.as_ref().and_then(|v| v.get("error")).and_then(Value::as_i64) {
        let message = json.as_ref().and_then(|v| v.get("message")).and_then(Value::as_str).unwrap_or("erro");
        return Err(classify_error(err, message));
    }
    if is_transient_status(status) {
        return Err(SendError::Retry(format!("Last.fm respondeu {status}")));
    }
    match json {
        Some(v) if (200..300).contains(&status) => Ok(v),
        Some(_) => Err(SendError::Rejected(format!("Last.fm respondeu {status}"))),
        // Sem JSON não é resposta da API (proxy, portal de Wi-Fi…): recusar descartaria a fila.
        None => Err(SendError::Retry(format!("Last.fm respondeu {status} sem JSON"))),
    }
}

/// Primeiro passo da autorização: um token para o usuário aprovar no navegador.
pub fn get_token(key: &AppKey) -> Result<String, SendError> {
    let v = post(&signed_params("auth.getToken", Vec::new(), key))?;
    v.get("token").and_then(Value::as_str).map(str::to_string).ok_or_else(|| SendError::Rejected("sem token".into()))
}

/// Depois que o usuário aprovou: troca o token por (usuário, chave de sessão).
/// O erro 14 (token ainda não autorizado) volta como `Rejected`.
pub fn get_session(key: &AppKey, token: &str) -> Result<(String, String), SendError> {
    let v = post(&signed_params("auth.getSession", vec![p("token", token)], key))?;
    let s = v.get("session").ok_or_else(|| SendError::Rejected("sem sessão".into()))?;
    let name = s.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
    let sk = s.get("key").and_then(Value::as_str).ok_or_else(|| SendError::Rejected("sem chave de sessão".into()))?;
    Ok((name, sk.to_string()))
}

pub fn update_now_playing(key: &AppKey, session: &str, t: &TrackInfo) -> Result<(), SendError> {
    post(&now_playing_params(t, session, key)).map(|_| ())
}

pub fn scrobble(key: &AppKey, session: &str, items: &[Scrobble]) -> Result<(), SendError> {
    if items.is_empty() {
        return Ok(());
    }
    post(&scrobble_params(items, session, key)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> AppKey {
        AppKey { api_key: "K".into(), secret: "S".into() }
    }

    fn get<'a>(params: &'a [(String, String)], k: &str) -> Option<&'a str> {
        params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn signature_known_value() {
        // md5("api_keyb25b…026methodauth.getSessiontokenR9pk…zVpsecret123"), calculado à parte.
        let params = vec![
            p("token", "R9pkTxDCdBQHfx2Kp7sH1lJ5mQaJHzVp"),
            p("method", "auth.getSession"),
            p("api_key", "b25b959554ed76058ac220b7b2e0a026"),
            p("format", "json"),
        ];
        assert_eq!(sign(&params, "secret123"), "696ff2a1f8fd80f402a3dcb62810e7ed");
    }

    #[test]
    fn signature_indexed_params_sorted_bytewise() {
        let params = vec![
            p("track[1]", "U"),
            p("artist[0]", "X"),
            p("timestamp[1]", "200"),
            p("method", "track.scrobble"),
            p("album[0]", "A"),
            p("track[0]", "T"),
            p("artist[1]", "Y"),
            p("sk", "SK"),
            p("timestamp[0]", "100"),
            p("api_key", "K"),
        ];
        assert_eq!(sign(&params, "S"), "e1ee214f333d9194a8d3e35a6d300839");
    }

    #[test]
    fn now_playing_params_signed_with_utf8() {
        let t = TrackInfo {
            artist: "Elis Regina".into(),
            title: "Águas de Março".into(),
            album: "Águas de Março".into(),
            album_artist: "Elis Regina".into(),
            duration_ms: 500,
            track_no: None,
        };
        let params = now_playing_params(&t, "SK", &key());
        assert_eq!(get(&params, "method"), Some("track.updateNowPlaying"));
        assert_eq!(get(&params, "format"), Some("json"));
        // Igual ao artista e duração < 1 s: não entram.
        assert_eq!(get(&params, "albumArtist"), None);
        assert_eq!(get(&params, "duration"), None);
        assert_eq!(get(&params, "api_sig"), Some("a11ea9561461934b5830e4b42b332e14"));
    }

    #[test]
    fn scrobble_params_indexed_and_capped() {
        let one = |i: u64| Scrobble {
            track: TrackInfo {
                artist: format!("A{i}"),
                title: format!("T{i}"),
                album: String::new(),
                album_artist: "Vários".into(),
                duration_ms: 180_500,
                track_no: Some(3),
            },
            listened_at: 1000 + i,
        };
        let items: Vec<Scrobble> = (0..60).map(one).collect();
        let params = scrobble_params(&items, "SK", &key());
        assert_eq!(get(&params, "artist[0]"), Some("A0"));
        assert_eq!(get(&params, "timestamp[49]"), Some("1049"));
        assert_eq!(get(&params, "artist[50]"), None);
        assert_eq!(get(&params, "duration[1]"), Some("180"));
        assert_eq!(get(&params, "trackNumber[2]"), Some("3"));
        assert_eq!(get(&params, "albumArtist[0]"), Some("Vários"));
        assert_eq!(get(&params, "album[0]"), None);
        let sig = get(&params, "api_sig").unwrap().to_string();
        let unsigned: Vec<_> = params.iter().filter(|(k, _)| k != "api_sig").cloned().collect();
        assert_eq!(sign(&unsigned, "S"), sig);
    }

    #[test]
    fn error_codes() {
        assert!(matches!(classify_error(9, "x"), SendError::Auth(_)));
        assert!(matches!(classify_error(29, "x"), SendError::Retry(_)));
        assert!(matches!(classify_error(6, "x"), SendError::Rejected(_)));
    }

    #[test]
    fn custom_key_needs_both_parts() {
        let k = AppKey::resolve("abc", Some("def")).unwrap();
        assert_eq!(k, AppKey { api_key: "abc".into(), secret: "def".into() });
        assert_eq!(AppKey::resolve("abc", None), AppKey::resolve("", None));
        assert!(k.auth_url("tok").ends_with("api_key=abc&token=tok"));
    }
}

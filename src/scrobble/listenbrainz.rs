//! ListenBrainz (https://listenbrainz.org): autenticação por token do usuário.
//! Documentação: https://listenbrainz.readthedocs.io/en/latest/users/api/core.html

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Scrobble, SendError, TrackInfo, is_transient_status, read_body};
use crate::online::agent;

pub const API: &str = "https://api.listenbrainz.org";
pub const SETTINGS_URL: &str = "https://listenbrainz.org/settings/";
/// Limite de escutas por requisição `import` usado pelo Aurora (a API aceita bem mais).
pub const BATCH: usize = 50;

/// Que tipo de envio é.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenType {
    PlayingNow,
    Single,
    Import,
}

impl ListenType {
    fn as_str(self) -> &'static str {
        match self {
            ListenType::PlayingNow => "playing_now",
            ListenType::Single => "single",
            ListenType::Import => "import",
        }
    }
}

fn track_metadata(t: &TrackInfo) -> Value {
    let mut info = serde_json::Map::new();
    if t.duration_ms > 0 {
        info.insert("duration_ms".into(), json!(t.duration_ms));
    }
    if let Some(n) = t.track_no {
        info.insert("tracknumber".into(), json!(n));
    }
    info.insert("media_player".into(), json!("Aurora"));
    info.insert("submission_client".into(), json!("Aurora"));
    info.insert("submission_client_version".into(), json!(env!("CARGO_PKG_VERSION")));
    let mut meta = serde_json::Map::new();
    meta.insert("artist_name".into(), json!(t.artist));
    meta.insert("track_name".into(), json!(t.title));
    if !t.album.is_empty() {
        meta.insert("release_name".into(), json!(t.album));
    }
    meta.insert("additional_info".into(), Value::Object(info));
    Value::Object(meta)
}

/// Corpo de "tocando agora" (sem `listened_at`).
pub fn playing_now_payload(t: &TrackInfo) -> Value {
    json!({ "listen_type": ListenType::PlayingNow.as_str(), "payload": [{ "track_metadata": track_metadata(t) }] })
}

/// Corpo de envio de escutas: `single` para uma, `import` para várias (fila offline).
pub fn listens_payload(items: &[Scrobble]) -> Value {
    let kind = if items.len() == 1 { ListenType::Single } else { ListenType::Import };
    let payload: Vec<Value> = items
        .iter()
        .map(|s| json!({ "listened_at": s.listened_at, "track_metadata": track_metadata(&s.track) }))
        .collect();
    json!({ "listen_type": kind.as_str(), "payload": payload })
}

#[derive(Debug, Deserialize)]
struct Validation {
    #[serde(default)]
    valid: bool,
    #[serde(default)]
    user_name: Option<String>,
}

/// Confere o token. `Ok(Some(usuário))` se válido, `Ok(None)` se inválido.
pub fn validate_token(token: &str) -> Result<Option<String>, SendError> {
    let res = agent()
        .get(format!("{API}/1/validate-token"))
        .header("Authorization", format!("Token {}", token.trim()))
        .config()
        .http_status_as_error(false)
        .build()
        .call()?;
    let (status, body) = read_body(res)?;
    if is_transient_status(status) {
        return Err(SendError::Retry(format!("ListenBrainz respondeu {status}")));
    }
    if status == 401 || status == 400 {
        return Ok(None);
    }
    let v: Validation = serde_json::from_str(&body).map_err(|e| SendError::Retry(format!("resposta inválida: {e}")))?;
    Ok(if v.valid { Some(v.user_name.unwrap_or_default()) } else { None })
}

fn submit(token: &str, body: &Value) -> Result<(), SendError> {
    let res = agent()
        .post(format!("{API}/1/submit-listens"))
        .header("Authorization", format!("Token {}", token.trim()))
        .header("Content-Type", "application/json")
        .config()
        .http_status_as_error(false)
        .build()
        .send(body.to_string())?;
    let (status, text) = read_body(res)?;
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(SendError::Auth(error_message(&text, status))),
        // Só estes dizem que o conteúdo é inválido; o resto (404 de um proxy etc.) espera, porque
        // um item recusado sai da fila.
        400 | 413 => Err(SendError::Rejected(error_message(&text, status))),
        _ => Err(SendError::Retry(error_message(&text, status))),
    }
}

fn error_message(body: &str, status: u16) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| format!("ListenBrainz respondeu {status}"))
}

pub fn playing_now(token: &str, t: &TrackInfo) -> Result<(), SendError> {
    submit(token, &playing_now_payload(t))
}

pub fn submit_listens(token: &str, items: &[Scrobble]) -> Result<(), SendError> {
    if items.is_empty() {
        return Ok(());
    }
    submit(token, &listens_payload(items))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Scrobble {
        Scrobble {
            track: TrackInfo {
                artist: "Caetano Veloso".into(),
                title: "Sozinho".into(),
                album: "Prenda Minha".into(),
                album_artist: String::new(),
                duration_ms: 214_000,
                track_no: Some(7),
            },
            listened_at: 1_765_000_000,
        }
    }

    #[test]
    fn single_listen_payload() {
        let v = listens_payload(&[sample()]);
        assert_eq!(v["listen_type"], "single");
        let item = &v["payload"][0];
        assert_eq!(item["listened_at"], 1_765_000_000u64);
        let meta = &item["track_metadata"];
        assert_eq!(meta["artist_name"], "Caetano Veloso");
        assert_eq!(meta["track_name"], "Sozinho");
        assert_eq!(meta["release_name"], "Prenda Minha");
        let info = &meta["additional_info"];
        assert_eq!(info["duration_ms"], 214_000u64);
        assert_eq!(info["tracknumber"], 7);
        assert_eq!(info["media_player"], "Aurora");
        assert_eq!(info["submission_client"], "Aurora");
        assert_eq!(info["submission_client_version"], env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn import_and_playing_now_payloads() {
        let mut b = sample();
        b.listened_at += 300;
        b.track.album.clear();
        b.track.track_no = None;
        b.track.duration_ms = 0;
        let v = listens_payload(&[sample(), b]);
        assert_eq!(v["listen_type"], "import");
        assert_eq!(v["payload"].as_array().unwrap().len(), 2);
        let meta = &v["payload"][1]["track_metadata"];
        assert!(meta.get("release_name").is_none());
        assert!(meta["additional_info"].get("duration_ms").is_none());
        assert!(meta["additional_info"].get("tracknumber").is_none());

        let now = playing_now_payload(&sample().track);
        assert_eq!(now["listen_type"], "playing_now");
        assert!(now["payload"][0].get("listened_at").is_none());
        assert_eq!(now["payload"][0]["track_metadata"]["track_name"], "Sozinho");
    }

    /// Prova a conectividade: um token inválido precisa voltar como inválido.
    #[test]
    #[ignore = "acessa a internet"]
    fn validate_invalid_token_online() {
        let r = validate_token("00000000-0000-0000-0000-000000000000").expect("rede");
        assert_eq!(r, None);
    }
}

//! Scrobbling: registra as músicas ouvidas no ListenBrainz e no Last.fm.
//!
//! - [`rule`]: quando uma reprodução conta como "ouvida" (regra padrão do Last.fm).
//! - [`queue`]: fila offline persistida em `scrobbles.json`, com novas tentativas e espera crescente.
//! - [`listenbrainz`] e [`lastfm`]: montagem das requisições e chamadas HTTP (bloqueantes —
//!   rodam no executor de segundo plano).
//! - [`secrets`]: token/chaves de sessão no cofre do sistema (com arquivo 0600 como alternativa).

pub mod lastfm;
pub mod listenbrainz;
pub mod queue;
pub mod rule;
pub mod secrets;

use serde::{Deserialize, Serialize};

use crate::library::Track;

pub use queue::{ScrobbleQueue, Service};
pub use rule::PlayTracker;

/// Ajustes persistidos em `PersistedState` (os segredos ficam em [`secrets`]).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrobbleSettings {
    /// Avisar os serviços da faixa que começou a tocar.
    pub now_playing: bool,
    /// Usuário do ListenBrainz (só para exibir; o token fica no cofre).
    pub listenbrainz_user: Option<String>,
    /// Usuário do Last.fm (só para exibir; a chave de sessão fica no cofre).
    pub lastfm_user: Option<String>,
    /// API key do Last.fm informada pelo usuário (substitui a embutida na compilação).
    pub lastfm_api_key: String,
    /// Dono da fila de cada serviço guardada ao desconectar para reconectar (sessão recusada):
    /// salvo com ela em disco, para os pendentes nunca irem para outra conta.
    pub kept_for: [Option<String>; 2],
}

impl Default for ScrobbleSettings {
    fn default() -> Self {
        Self {
            now_playing: true,
            listenbrainz_user: None,
            lastfm_user: None,
            lastfm_api_key: String::new(),
            kept_for: [None, None],
        }
    }
}

/// O que é enviado sobre uma faixa.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub artist: String,
    pub title: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_artist: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub track_no: Option<u32>,
}

impl TrackInfo {
    /// Sem artista ou título os serviços recusam a faixa.
    pub fn from_track(t: &Track) -> Option<Self> {
        let artist = t.artist.trim();
        let title = t.title.trim();
        if artist.is_empty() || title.is_empty() {
            return None;
        }
        Some(Self {
            artist: artist.to_string(),
            title: title.to_string(),
            album: t.album.trim().to_string(),
            album_artist: t.album_artist.trim().to_string(),
            duration_ms: t.duration_ms,
            track_no: t.track_no.filter(|&n| n > 0),
        })
    }
}

/// Uma reprodução que cumpriu a regra e precisa ser enviada.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scrobble {
    pub track: TrackInfo,
    /// Início da reprodução (segundos Unix, UTC).
    pub listened_at: u64,
}

/// Resultado ruim de uma chamada aos serviços.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Falha de rede ou erro temporário do servidor: tentar de novo mais tarde.
    Retry(String),
    /// Token/sessão inválidos: o usuário precisa reconectar.
    Auth(String),
    /// O servidor recusou os dados: não adianta reenviar.
    Rejected(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::Retry(m) | SendError::Auth(m) | SendError::Rejected(m) => f.write_str(m),
        }
    }
}

impl From<ureq::Error> for SendError {
    fn from(err: ureq::Error) -> Self {
        SendError::Retry(err.to_string())
    }
}

/// Lê a resposta inteira (mesmo com status de erro) como texto.
pub(crate) fn read_body(mut res: ureq::http::Response<ureq::Body>) -> Result<(u16, String), SendError> {
    let status = res.status().as_u16();
    let body = res.body_mut().read_to_string()?;
    Ok((status, body))
}

/// Status HTTP que indicam problema passageiro.
pub(crate) fn is_transient_status(status: u16) -> bool {
    status == 429 || status == 408 || status >= 500
}

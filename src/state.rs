//! Estado persistente do usuário: preferências, playlists, favoritos e estatísticas.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dsp::EQ_BANDS;
use crate::fsutil;
use crate::paths;
use crate::queue::Repeat;
use crate::smart::SmartPlaylist;

/// Como igualar o volume entre faixas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Normalization {
    Off,
    /// Cada faixa no mesmo volume (bom para aleatório e playlists).
    #[default]
    Track,
    /// Mantém a dinâmica entre faixas de um álbum.
    Album,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub tracks: Vec<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub folders: Vec<PathBuf>,
    /// Android (biblioteca do aparelho): incluir áudio que não é música.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub device_all_audio: bool,
    /// Android: pastas de topo deixadas de fora da biblioteca do aparelho.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub device_excluded: Vec<String>,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub speed: f32,
    pub normalization: Normalization,
    /// Duração do crossfade em segundos (0 = gapless puro).
    pub crossfade_secs: f32,
    /// Faixas seguidas do mesmo álbum tocam sem crossfade (preserva álbuns contínuos).
    pub crossfade_skip_album: bool,
    pub eq_enabled: bool,
    pub eq_gains: [f32; EQ_BANDS],
    pub eq_preamp: f32,
    pub eq_preset: String,
    pub dynamic_accent: bool,
    /// Buscar letras e capas que faltam na internet (LRCLIB, iTunes, MusicBrainz).
    pub online_metadata: bool,
    /// Observar as pastas e atualizar a biblioteca sozinho.
    pub auto_update: bool,
    /// Dispositivo de saída escolhido, pelo nome (`None` = padrão do sistema).
    pub output_device: Option<String>,
    /// Sem EQ, normalização, crossfade, velocidade nem volume digital; stream na taxa da faixa.
    pub bit_perfect: bool,
    /// ListenBrainz/Last.fm (os tokens ficam no cofre do sistema, não aqui).
    pub scrobble: crate::scrobble::ScrobbleSettings,
    pub playlists: Vec<Playlist>,
    pub favorites: HashSet<PathBuf>,
    pub play_counts: HashMap<PathBuf, u32>,
    pub recent: Vec<PathBuf>,
    pub last_queue: Vec<PathBuf>,
    pub last_index: Option<usize>,
    pub last_position_ms: u64,
    /// Playlists inteligentes (regras que se atualizam sozinhas).
    pub smart_playlists: Vec<SmartPlaylist>,
    /// Última vez que cada faixa contou como tocada (segundos Unix).
    pub last_played: HashMap<PathBuf, u64>,
    /// Avaliação em estrelas (1–5); sem entrada = sem avaliação.
    pub ratings: HashMap<PathBuf, u8>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            folders: paths::default_music_dir().into_iter().collect(),
            device_all_audio: false,
            device_excluded: Vec::new(),
            volume: 0.8,
            muted: false,
            shuffle: false,
            repeat: Repeat::Off,
            speed: 1.0,
            normalization: Normalization::Track,
            crossfade_secs: 0.0,
            crossfade_skip_album: true,
            eq_enabled: false,
            eq_gains: [0.0; EQ_BANDS],
            eq_preamp: 0.0,
            eq_preset: "Flat".into(),
            dynamic_accent: true,
            online_metadata: true,
            auto_update: true,
            output_device: None,
            bit_perfect: false,
            scrobble: Default::default(),
            playlists: Vec::new(),
            favorites: HashSet::new(),
            play_counts: HashMap::new(),
            recent: Vec::new(),
            last_queue: Vec::new(),
            last_index: None,
            last_position_ms: 0,
            smart_playlists: SmartPlaylist::defaults(),
            last_played: HashMap::new(),
            ratings: HashMap::new(),
        }
    }
}

pub const RECENT_LIMIT: usize = 200;

impl PersistedState {
    /// Carrega o estado. Se o arquivo existir mas estiver ilegível, ele é movido para
    /// `state.json.corrupt-<unix>` (nunca sobrescrito em silêncio) e um aviso é devolvido.
    pub fn load() -> (Self, Option<String>) {
        let (state, unreadable) = fsutil::load_json_or_default(&paths::state_file());
        let msg = unreadable.map(|u| match u.saved_as {
            Some(p) => format!("Suas preferências não puderam ser lidas; uma cópia foi guardada em {}", p.display()),
            None => "Suas preferências não puderam ser lidas e foram redefinidas".to_string(),
        });
        (state, msg)
    }

    /// Serializa agora (cópia consistente) e grava em segundo plano.
    pub fn save(&self) {
        match serde_json::to_vec_pretty(self) {
            Ok(json) => fsutil::save_latest(paths::state_file(), move || Some(json)),
            Err(err) => log::error!("falha ao serializar estado: {err}"),
        }
    }

    pub fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(RECENT_LIMIT);
    }
}

/// Exporta uma playlist como M3U estendido.
pub fn export_m3u(path: &Path, entries: &[(PathBuf, String, u64)]) -> std::io::Result<()> {
    let mut out = String::from("#EXTM3U\n");
    for (file, label, duration_ms) in entries {
        out.push_str(&format!("#EXTINF:{},{}\n{}\n", duration_ms / 1000, label, file.display()));
    }
    fs::write(path, out)
}

/// Lê M3U/M3U8 (caminhos relativos são resolvidos a partir da pasta do arquivo).
pub fn import_m3u(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    // M3U antigos costumam ser Latin-1.
    let text =
        String::from_utf8(fs::read(path)?).unwrap_or_else(|e| e.into_bytes().iter().map(|&b| b as char).collect());
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        // Rádios e outros endereços da internet não são arquivos.
        .filter(|l| l.starts_with("file://") || !l.contains("://"))
        .map(|l| normalize(&base.join(entry_path(l))))
        .collect())
}

/// Resolve `.` e `..` sem consultar o disco, para o caminho bater com o da biblioteca.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Converte uma linha de M3U em caminho. Aceita caminhos comuns e URIs `file://`
/// (com `%20` etc.); no Windows, `file:///C:/x` vira `C:/x`, não `/C:/x`.
pub fn entry_path(line: &str) -> PathBuf {
    let Some(uri) = line.strip_prefix("file://") else { return PathBuf::from(line) };
    // `file://localhost/caminho` também é válido.
    let uri = uri.strip_prefix("localhost").unwrap_or(uri);
    let decoded = percent_decode(uri);
    let bytes = decoded.as_bytes();
    let has_drive = bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
    if cfg!(windows) && has_drive { PathBuf::from(&decoded[1..]) } else { PathBuf::from(decoded) }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            // Pelos bytes: `&s[i + 1..i + 3]` entraria em pânico no meio de um caractere acentuado.
            && let Some(&[hi, lo]) = bytes.get(i + 1..i + 3)
            && let (Some(hi), Some(lo)) = ((hi as char).to_digit(16), (lo as char).to_digit(16))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3u_from_other_players() {
        let dir = std::env::temp_dir().join(format!("aurora-m3u-ext-{}", std::process::id()));
        let lists = dir.join("Playlists");
        fs::create_dir_all(&lists).unwrap();
        let file = lists.join("x.m3u8");
        fs::write(&file, "\u{feff}#EXTM3U\r\n../Rock/x.mp3\r\nhttp://radio/ao-vivo\r\n./y.mp3\r\n").unwrap();
        assert_eq!(import_m3u(&file).unwrap(), vec![dir.join("Rock").join("x.mp3"), lists.join("y.mp3")]);
        fs::write(&file, b"Can\xe7\xe3o.mp3\n").unwrap();
        assert_eq!(import_m3u(&file).unwrap(), vec![lists.join("Canção.mp3")]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn m3u_roundtrip() {
        let dir = std::env::temp_dir().join(format!("aurora-m3u-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("list.m3u8");
        // Caminhos absolutos da própria plataforma (no Windows, "/x/y" não é absoluto).
        let other = dir.join("outra pasta").join("y.flac");
        let entries = vec![(dir.join("a.mp3"), "A - B".to_string(), 1000), (other.clone(), "Y".into(), 0)];
        export_m3u(&file, &entries).unwrap();
        let back = import_m3u(&file).unwrap();
        assert_eq!(back, vec![dir.join("a.mp3"), other]);
    }

    #[test]
    fn m3u_relative_and_file_uris() {
        let dir = std::env::temp_dir().join(format!("aurora-m3u-uri-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("list.m3u");
        let absolute = dir.join("Minha Música").join("faixa 1.flac");
        let uri = if cfg!(windows) {
            format!("file:///{}", absolute.display().to_string().replace('\\', "/"))
        } else {
            format!("file://{}", absolute.display())
        }
        .replace(' ', "%20");
        fs::write(&file, format!("#EXTM3U\nsub/rel.mp3\n{uri}\n")).unwrap();
        let back = import_m3u(&file).unwrap();
        assert_eq!(back[0], dir.join("sub/rel.mp3"));
        assert_eq!(back[1].components().collect::<Vec<_>>(), absolute.components().collect::<Vec<_>>());
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b%C3%A7"), "a bç");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("100%aé"), "100%aé");
    }

    #[test]
    fn state_defaults_fill_missing_fields() {
        let s: PersistedState = serde_json::from_str(r#"{"volume": 0.5}"#).unwrap();
        assert_eq!(s.volume, 0.5);
        assert_eq!(s.speed, 1.0);
        // Estados antigos ganham as playlists inteligentes padrão; uma lista vazia salva continua vazia.
        assert_eq!(s.smart_playlists.len(), 4);
        let s: PersistedState = serde_json::from_str(r#"{"smart_playlists": []}"#).unwrap();
        assert!(s.smart_playlists.is_empty());
    }
}

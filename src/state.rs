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
        let path = paths::state_file();
        let Ok(data) = fs::read(&path) else { return (Self::default(), None) };
        match serde_json::from_slice(&data) {
            Ok(state) => (state, None),
            Err(err) => {
                log::error!("estado ilegível ({err}); usando padrões");
                let saved = fsutil::quarantine(&path);
                let msg = match saved {
                    Some(p) => format!(
                        "Suas preferências não puderam ser lidas; uma cópia foi guardada em {}",
                        p.display()
                    ),
                    None => "Suas preferências não puderam ser lidas e foram redefinidas".to_string(),
                };
                (Self::default(), Some(msg))
            }
        }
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
    let text = fs::read_to_string(path)?;
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let p = PathBuf::from(l.trim_start_matches("file://"));
            if p.is_absolute() { p } else { base.join(p) }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3u_roundtrip() {
        let dir = std::env::temp_dir().join(format!("aurora-m3u-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("list.m3u8");
        let entries = vec![(dir.join("a.mp3"), "A - B".to_string(), 1000), (PathBuf::from("/x/y.flac"), "Y".into(), 0)];
        export_m3u(&file, &entries).unwrap();
        let back = import_m3u(&file).unwrap();
        assert_eq!(back, vec![dir.join("a.mp3"), PathBuf::from("/x/y.flac")]);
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

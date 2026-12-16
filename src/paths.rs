//! Diretórios do app em cada sistema (config, dados e cache).

use std::fs;
use std::path::PathBuf;

pub const APP_ID: &str = "aurora-player";

fn ensure(dir: PathBuf) -> PathBuf {
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("AURORA_DATA_DIR") {
        return ensure(PathBuf::from(dir));
    }
    ensure(dirs::data_dir().unwrap_or_else(std::env::temp_dir).join(APP_ID))
}

pub fn cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("AURORA_DATA_DIR") {
        return ensure(PathBuf::from(dir).join("cache"));
    }
    ensure(dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join(APP_ID))
}

pub fn covers_dir() -> PathBuf {
    ensure(cache_dir().join("covers"))
}

pub fn library_cache() -> PathBuf {
    cache_dir().join("library.json")
}

pub fn state_file() -> PathBuf {
    data_dir().join("state.json")
}

/// Pasta de música padrão do sistema (sugerida na primeira execução).
pub fn default_music_dir() -> Option<PathBuf> {
    // Hosts sem `dirs` (Android) informam a pasta pelo ambiente.
    if let Some(dir) = std::env::var_os("AURORA_MUSIC_DIR") {
        return Some(PathBuf::from(dir)).filter(|p| p.exists());
    }
    dirs::audio_dir().filter(|p| p.exists())
}

//! Segredos do scrobbling (token do ListenBrainz, sessão e shared secret do Last.fm).
//!
//! Ficam no cofre do sistema via `keyring` (Keychain no macOS, Gerenciador de Credenciais no
//! Windows, Secret Service via zbus no Linux — sem libdbus). Se o cofre não estiver disponível
//! (ex.: Linux sem gnome-keyring/KWallet), caem em `data_dir()/secrets.json` com permissão 0600.
//! `AURORA_SECRETS=file` força o arquivo (útil em desenvolvimento, para o Keychain não pedir
//! permissão a cada recompilação).
//!
//! As funções podem bloquear (o cofre pode pedir desbloqueio): chame no segundo plano.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths;

const SERVICE: &str = "aurora-player";

pub const LISTENBRAINZ_TOKEN: &str = "listenbrainz-token";
pub const LASTFM_SESSION: &str = "lastfm-session";
pub const LASTFM_SECRET: &str = "lastfm-secret";

fn file_path() -> PathBuf {
    paths::data_dir().join("secrets.json")
}

fn use_keyring() -> bool {
    std::env::var("AURORA_SECRETS").map_or(true, |v| v != "file")
}

/// Lê um segredo (cofre primeiro, depois o arquivo).
pub fn get(name: &str) -> Option<String> {
    if use_keyring()
        && let Ok(entry) = keyring::Entry::new(SERVICE, name)
    {
        match entry.get_password() {
            Ok(v) => return Some(v),
            Err(keyring::Error::NoEntry) => {}
            Err(err) => log::warn!("cofre do sistema indisponível ({name}): {err}"),
        }
    }
    FileStore::new(file_path()).get(name)
}

/// Grava (ou apaga, com `None`) um segredo. Prefere o cofre; se falhar, usa o arquivo.
pub fn set(name: &str, value: Option<&str>) {
    let file = FileStore::new(file_path());
    let in_keyring = use_keyring()
        && keyring::Entry::new(SERVICE, name).is_ok_and(|entry| match value {
            Some(v) => entry.set_password(v).map_err(|e| log::warn!("cofre do sistema: {e}")).is_ok(),
            None => matches!(entry.delete_credential(), Ok(()) | Err(keyring::Error::NoEntry)),
        });
    // No cofre: garante que não sobra cópia no arquivo. Fora dele: o arquivo é a fonte.
    let file_value = if in_keyring { None } else { value };
    if file_value.is_some() || file.get(name).is_some() {
        file.set(name, file_value);
    }
}

/// Arquivo JSON simples, legível só pelo usuário (0600 no Unix).
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(&self) -> BTreeMap<String, String> {
        fs::read(&self.path).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.read().remove(name)
    }

    pub fn set(&self, name: &str, value: Option<&str>) {
        let mut all = self.read();
        match value {
            Some(v) => all.insert(name.to_string(), v.to_string()),
            None => all.remove(name),
        };
        if all.is_empty() {
            let _ = fs::remove_file(&self.path);
            return;
        }
        let json = serde_json::to_vec_pretty(&all).unwrap_or_default();
        if let Err(err) = write_private(&self.path, &json) {
            log::error!("falha ao gravar {}: {err}", self.path.display());
        }
    }
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_roundtrip_and_permissions() {
        let dir = std::env::temp_dir().join(format!("aurora-secrets-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secrets.json");
        let _ = fs::remove_file(&path);
        let store = FileStore::new(path.clone());
        assert_eq!(store.get("a"), None);
        store.set("a", Some("1"));
        store.set("b", Some("2"));
        assert_eq!(store.get("a").as_deref(), Some("1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        store.set("a", None);
        assert_eq!(store.get("a"), None);
        assert_eq!(store.get("b").as_deref(), Some("2"));
        store.set("b", None);
        assert!(!path.exists(), "arquivo vazio é removido");
    }
}

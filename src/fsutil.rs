//! Escrita segura de arquivos do app (estado, cache da biblioteca, caches online).
//!
//! - `write_atomic`: grava num temporário com nome único, faz `sync` e renomeia por cima,
//!   então um arquivo nunca fica pela metade, nem quando duas escritas correm juntas.
//! - `write_atomic_private`: o mesmo, com o arquivo legível só pelo usuário (0600 no Unix).
//! - `load_json_or_default`: lê um JSON do app; se estiver ilegível, guarda uma cópia ao lado
//!   (`quarantine`) em vez de deixar a próxima gravação apagá-lo em silêncio.
//! - `save_latest`: entrega a gravação a uma única thread escritora. Se chegarem várias
//!   versões do mesmo arquivo antes de ela gravar, só a mais recente vai para o disco,
//!   e uma versão antiga nunca sobrescreve uma nova.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, false)
}

/// [`write_atomic`] para segredos: o arquivo nasce com permissão 0600 no Unix.
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, true)
}

fn write_atomic_with(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    let result = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        if private {
            // A permissão só vale na criação: um temporário antigo com o mesmo nome sai antes.
            let _ = fs::remove_file(&tmp);
            opts.create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
        }
        let mut file: File = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Produz os bytes a gravar (ou nada) na thread escritora.
type MakeBytes = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;
type Job = (PathBuf, MakeBytes);

fn writer() -> &'static Mutex<Sender<Job>> {
    static WRITER: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("aurora-writer".into())
            .spawn(move || writer_loop(rx))
            .expect("não foi possível criar a thread de gravação");
        Mutex::new(tx)
    })
}

fn writer_loop(rx: Receiver<Job>) {
    while let Ok(first) = rx.recv() {
        // Junta o que já estiver na fila e fica só com a última versão de cada arquivo.
        let mut order: Vec<PathBuf> = Vec::new();
        let mut latest: HashMap<PathBuf, MakeBytes> = HashMap::new();
        for (path, job) in std::iter::once(first).chain(rx.try_iter()) {
            if !latest.contains_key(&path) {
                order.push(path.clone());
            }
            latest.insert(path, job);
        }
        for path in order {
            if let Some(job) = latest.remove(&path)
                && let Some(bytes) = job()
                && let Err(err) = write_atomic(&path, &bytes)
            {
                log::error!("falha ao gravar {}: {err}", path.display());
            }
        }
    }
}

/// Agenda a gravação de `path`; `make` produz os bytes na thread escritora
/// (serialização pesada fica fora da thread da interface).
pub fn save_latest(path: PathBuf, make: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) {
    let sent = writer().lock().map(|tx| tx.send((path.clone(), Box::new(make))).is_ok()).unwrap_or(false);
    if !sent {
        log::error!("thread de gravação indisponível; {} não foi salvo", path.display());
    }
}

/// Espera a fila de gravação esvaziar (usado ao fechar o app).
pub fn flush() {
    let (done_tx, done_rx) = channel::<()>();
    let marker = std::env::temp_dir().join(".aurora-flush-marker");
    save_latest(marker, move || {
        let _ = done_tx.send(());
        None
    });
    let _ = done_rx.recv_timeout(std::time::Duration::from_secs(5));
}

/// Arquivo existente que não pôde ser lido como JSON.
#[derive(Debug)]
pub struct Unreadable {
    pub error: String,
    /// Onde a cópia do arquivo ilegível foi guardada (`None` se não deu para movê-lo).
    pub saved_as: Option<PathBuf>,
}

/// Lê `path` como JSON. Arquivo ausente: padrão, sem aviso. Ilegível: o arquivo vai para
/// `nome.corrupt-<unix>` (para a próxima gravação não apagá-lo) e volta o padrão com o motivo.
pub fn load_json_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> (T, Option<Unreadable>) {
    // Existe mas não abriu (permissão, E/S): também vai para o lado, senão a próxima gravação o apagaria.
    let parsed = match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (T::default(), None),
        Err(err) => Err(err.to_string()),
    };
    match parsed {
        Ok(value) => (value, None),
        Err(err) => {
            let saved_as = quarantine(path);
            log::error!(
                "{} ilegível ({err}); usando padrões{}",
                path.display(),
                saved_as.as_ref().map(|p| format!(" · cópia em {}", p.display())).unwrap_or_default()
            );
            (T::default(), Some(Unreadable { error: err, saved_as }))
        }
    }
}

/// Data de modificação do arquivo em segundos Unix (0 se não der para ler).
pub fn mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Move um arquivo ilegível para o lado (`nome.corrupt-<unix>`) para não perdê-lo.
pub fn quarantine(path: &Path) -> Option<PathBuf> {
    let secs = crate::clock::now_secs();
    let name = format!("{}.corrupt-{secs}", path.file_name()?.to_string_lossy());
    let target = path.with_file_name(name);
    fs::rename(path, &target).ok()?;
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-fsutil-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("file.json")
    }

    #[test]
    fn atomic_write_replaces_content() {
        let path = temp("atomic");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let leftovers = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1, "temporários não podem sobrar");
    }

    #[test]
    fn latest_version_wins() {
        let path = temp("latest");
        for i in 0..50 {
            save_latest(path.clone(), move || Some(format!("{i}").into_bytes()));
        }
        flush();
        assert_eq!(fs::read_to_string(&path).unwrap(), "49");
    }

    #[test]
    fn private_write_is_atomic_and_0600() {
        let path = temp("private");
        write_atomic_private(&path, b"one").unwrap();
        write_atomic_private(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn load_json_quarantines_unreadable_file() {
        let path = temp("load-json");
        let _ = fs::remove_file(&path);
        let (v, warn): (Vec<u32>, _) = load_json_or_default(&path);
        assert!(v.is_empty() && warn.is_none(), "ausente: padrão sem aviso");
        fs::write(&path, "[1, 2]").unwrap();
        assert_eq!(load_json_or_default::<Vec<u32>>(&path).0, vec![1, 2]);
        fs::write(&path, "{quebrado").unwrap();
        let (v, warn): (Vec<u32>, _) = load_json_or_default(&path);
        assert!(v.is_empty());
        let saved = warn.expect("aviso").saved_as.expect("cópia");
        assert!(!path.exists(), "o ilegível sai do caminho");
        assert_eq!(fs::read_to_string(saved).unwrap(), "{quebrado");
    }

    #[test]
    fn quarantine_keeps_file() {
        let path = temp("quarantine");
        fs::write(&path, "{broken").unwrap();
        let moved = quarantine(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(moved).unwrap(), "{broken");
    }
}

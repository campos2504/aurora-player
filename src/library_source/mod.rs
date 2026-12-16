//! De onde vêm as faixas da biblioteca e como os arquivos delas são abertos.
//!
//! - Desktop: [`Source::Folders`], as pastas escolhidas pelo usuário, varridas por
//!   [`library::scan`] e observadas por [`watch::LibraryWatcher`] (crate `notify`).
//! - Android: [`Source::Device`], a biblioteca do aparelho (MediaStore), lida por [`device`] e
//!   atualizada por um `ContentObserver` (sem observar o sistema de arquivos, que o
//!   armazenamento com escopo não deixa ver).
//!
//! As faixas do aparelho continuam identificadas pelo caminho real (`/storage/emulated/0/Music/…`):
//! favoritos, playlists, contagens e a árvore de pastas funcionam igual ao desktop, e o motor,
//! a análise de loudness e a leitura de tags abrem o arquivo por [`open_file`] / [`read_tags`],
//! que no Android recorrem ao `content://` da faixa se o caminho direto for negado.

pub mod device;

#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod android {
    //! Fora do Android não há MediaStore: nada a consultar.
    use super::Access;

    pub fn access() -> Access {
        Access::Granted
    }
    pub fn request_access() {}
    pub fn open_app_settings() {}
    pub fn query(_all_audio: bool) -> Option<String> {
        None
    }
    pub fn change_count() -> u64 {
        0
    }
    pub fn access_events() -> u64 {
        0
    }
}

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::library::{self, ScanProgress, Track};
use crate::state::PersistedState;
use crate::watch::{self, ChangeSet, LibraryWatcher, Update};

/// Biblioteca do aparelho (MediaStore) em vez de pastas.
pub const DEVICE_LIBRARY: bool = cfg!(target_os = "android");

/// Editar tags exige gravar nos arquivos; no Android eles pertencem a outros apps (pedir escrita
/// ao MediaStore a cada faixa ainda não foi feito), então o editor fica desligado.
pub const CAN_EDIT_TAGS: bool = !DEVICE_LIBRARY;

/// Permissão de leitura das músicas do aparelho.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Granted,
    /// Nunca pedida: mostrar a explicação antes do diálogo do sistema.
    NotAsked,
    /// Negada, mas dá para pedir de novo.
    Denied,
    /// Negada com "não perguntar de novo": só pelos Ajustes do Android.
    Blocked,
}

pub fn access() -> Access {
    android::access()
}

/// Abre o diálogo de permissão do sistema.
pub fn request_access() {
    android::request_access();
}

/// Abre a página do app nos Ajustes do sistema.
pub fn open_app_settings() {
    android::open_app_settings();
}

/// Muda sempre que a permissão pode ter mudado (resultado do diálogo, volta dos Ajustes).
pub fn access_events() -> u64 {
    android::access_events()
}

/// Abre um arquivo de música para leitura.
pub fn open_file(path: &Path) -> io::Result<File> {
    #[cfg(target_os = "android")]
    {
        android::open_file(path)
    }
    #[cfg(not(target_os = "android"))]
    {
        File::open(path)
    }
}

/// Lê tags e propriedades de um arquivo de música.
pub fn read_tags(path: &Path) -> Result<lofty::file::TaggedFile, lofty::error::FileParseError> {
    #[cfg(target_os = "android")]
    {
        // Como `lofty::read_from_path`, mas abrindo por `open_file`.
        let probe = lofty::probe::Probe::new(io::BufReader::new(open_file(path)?));
        match lofty::file::FileType::from_path(path) {
            Some(ty) => probe.set_file_type(ty).read(),
            None => probe.guess_file_type()?.read(),
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        lofty::read_from_path(path)
    }
}

/// Capa que o sistema conhece para a faixa quando ela não tem arte embutida nem imagem visível
/// na pasta (no Android, `cover.jpg` não aparece para quem só pode ler áudio, mas o MediaStore
/// a encontra). Devolve os bytes JPEG.
pub fn system_cover(path: &Path) -> Option<Vec<u8>> {
    #[cfg(target_os = "android")]
    {
        android::artwork(path)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        None
    }
}

/// Filtro da biblioteca do aparelho (ajustes do Android).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceFilter {
    /// Também áudio que não é música (podcasts, audiolivros, gravações).
    pub all_audio: bool,
    /// Pastas de topo deixadas de fora ([`device::bucket`]).
    pub excluded: Vec<String>,
}

/// De onde vêm as faixas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Pastas (e arquivos soltos) escolhidas pelo usuário.
    Folders(Vec<PathBuf>),
    /// Biblioteca do aparelho (MediaStore).
    Device(DeviceFilter),
}

impl Source {
    pub fn from_state(st: &PersistedState) -> Self {
        if DEVICE_LIBRARY {
            Source::Device(DeviceFilter { all_audio: st.device_all_audio, excluded: st.device_excluded.clone() })
        } else {
            Source::Folders(st.folders.clone())
        }
    }

    /// Varredura completa (bloqueante), reaproveitando faixas que não mudaram.
    /// `None` se a fonte não pôde ser lida (sem permissão): a biblioteca atual fica.
    pub fn scan(&self, previous: &HashMap<PathBuf, Track>, progress: Arc<ScanProgress>) -> Option<Vec<Track>> {
        match self {
            Source::Folders(folders) => Some(library::scan(folders, previous, progress)),
            Source::Device(filter) => device::scan(filter, previous, &progress),
        }
    }

    /// Faixas que a atualização incremental precisa conferir (vão para o segundo plano).
    pub fn relevant_tracks(&self, tracks: &[Track], changes: &Changes) -> Vec<Track> {
        match changes {
            Changes::Files(cs) => watch::relevant_tracks(tracks, cs),
            // O MediaStore só diz que algo mudou: a lista nova é comparada com todas.
            Changes::Device => tracks.to_vec(),
        }
    }

    /// Atualização incremental (bloqueante: rode em segundo plano).
    pub fn compute_update(&self, changes: &Changes, relevant: &[Track], covers_dir: &Path) -> Update {
        match (self, changes) {
            (Source::Folders(roots), Changes::Files(cs)) => watch::compute_update(cs, relevant, roots, covers_dir),
            (Source::Device(filter), Changes::Device) => device::compute_update(filter, relevant, covers_dir),
            _ => Update { full_rescan: true, ..Default::default() },
        }
    }
}

/// O que mudou desde a última atualização.
#[derive(Clone, Debug)]
pub enum Changes {
    Files(ChangeSet),
    /// O MediaStore avisou que a biblioteca do aparelho mudou.
    Device,
}

/// Observador da fonte: eventos do sistema de arquivos ou do MediaStore, agrupados (debounce).
pub enum Watcher {
    Files(Box<LibraryWatcher>),
    Device(DeviceWatcher),
}

impl Watcher {
    /// Bloqueante (no Linux o inotify percorre a árvore inteira): crie em segundo plano.
    pub fn new(source: &Source) -> Self {
        match source {
            Source::Folders(roots) => Watcher::Files(Box::new(LibraryWatcher::new(roots.clone()))),
            Source::Device(_) => Watcher::Device(DeviceWatcher::new()),
        }
    }

    /// Mudanças acumuladas depois de `quiet` sem eventos novos.
    pub fn poll(&mut self, quiet: Duration) -> Option<Changes> {
        match self {
            Watcher::Files(w) => w.poll(quiet).map(Changes::Files),
            Watcher::Device(w) => w.poll(quiet).then_some(Changes::Device),
        }
    }

    /// Pastas que não puderam ser observadas.
    pub fn failed(&self) -> usize {
        match self {
            Watcher::Files(w) => w.failed.len(),
            Watcher::Device(_) => 0,
        }
    }
}

/// Avisos do `ContentObserver` do MediaStore (um contador que o Java incrementa).
pub struct DeviceWatcher {
    seen: u64,
    last_event: Option<Instant>,
}

impl DeviceWatcher {
    fn new() -> Self {
        Self { seen: android::change_count(), last_event: None }
    }

    fn poll(&mut self, quiet: Duration) -> bool {
        let count = android::change_count();
        if count != self.seen {
            self.seen = count;
            self.last_event = Some(Instant::now());
        }
        if self.last_event.is_some_and(|at| at.elapsed() >= quiet) {
            self.last_event = None;
            return true;
        }
        false
    }
}

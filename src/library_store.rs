//! A biblioteca carregada e o que gira em torno dela: varredura em andamento, medição de
//! loudness em segundo plano, gravação agrupada do cache e a troca por uma biblioteca nova
//! (com a tabela que converte os índices antigos — [`Remap`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::formats::Media;
use crate::library::{Library, ScanProgress, TrackRemap};
use crate::loudness::{self, Measurement};

/// Intervalo mínimo entre gravações do cache por causa da medição de loudness.
const CACHE_SAVE_EVERY: Duration = Duration::from_secs(60);

/// Como os índices da biblioteca antiga ficam na nova: faixas pelo caminho, álbuns por título
/// e artista, artistas e gêneros pelo nome, pastas pelo caminho.
#[derive(Clone, Debug, Default)]
pub struct Remap {
    pub tracks: TrackRemap,
    albums: Vec<Option<usize>>,
    artists: Vec<Option<usize>>,
    genres: Vec<Option<usize>>,
    folders: Vec<Option<usize>>,
}

impl Remap {
    pub fn between(old: &Library, new: &Library) -> Self {
        fn table<K: Eq + std::hash::Hash>(
            old: impl Iterator<Item = K>,
            new: impl Iterator<Item = K>,
        ) -> Vec<Option<usize>> {
            let mut index: HashMap<K, usize> = HashMap::new();
            for (i, k) in new.enumerate() {
                index.entry(k).or_insert(i);
            }
            old.map(|k| index.get(&k).copied()).collect()
        }
        Self {
            tracks: new.remap_from(old),
            albums: table(
                old.albums.iter().map(|a| (&a.title, &a.artist)),
                new.albums.iter().map(|a| (&a.title, &a.artist)),
            ),
            artists: table(old.artists.iter().map(|a| &a.name), new.artists.iter().map(|a| &a.name)),
            genres: table(old.genres.iter().map(|g| &g.name), new.genres.iter().map(|g| &g.name)),
            folders: table(old.folders.iter().map(|f| &f.path), new.folders.iter().map(|f| &f.path)),
        }
    }

    pub fn album(&self, old: usize) -> Option<usize> {
        self.albums.get(old).copied().flatten()
    }

    pub fn artist(&self, old: usize) -> Option<usize> {
        self.artists.get(old).copied().flatten()
    }

    pub fn genre(&self, old: usize) -> Option<usize> {
        self.genres.get(old).copied().flatten()
    }

    pub fn folder(&self, old: usize) -> Option<usize> {
        self.folders.get(old).copied().flatten()
    }
}

/// Medição de loudness pedida: faixas a medir e o que identifica esta rodada.
pub struct AnalysisJob {
    pub generation: u64,
    pub total: usize,
    /// Resultados chegando dos trabalhadores (desconecta quando todos terminam).
    pub results: Receiver<(PathBuf, Option<Measurement>)>,
    /// Interrompe os trabalhadores desta rodada.
    pub cancel: Arc<AtomicBool>,
}

pub struct LibraryStore {
    pub library: Library,
    /// Varredura das pastas em andamento.
    pub scan: Option<Arc<ScanProgress>>,
    /// O cache da biblioteca ainda está sendo lido (a fila salva não pode ser sobrescrita).
    pub loading: bool,
    /// Progresso da medição de loudness em segundo plano (feitas, total).
    pub analysis: Option<(usize, usize)>,
    analysis_generation: u64,
    analysis_cancel: Arc<AtomicBool>,
    cache_dirty: bool,
    last_cache_save: Instant,
}

impl Default for LibraryStore {
    fn default() -> Self {
        Self {
            library: Library::default(),
            scan: None,
            loading: true,
            analysis: None,
            analysis_generation: 0,
            analysis_cancel: Default::default(),
            cache_dirty: false,
            last_cache_save: Instant::now(),
        }
    }
}

impl LibraryStore {
    /// Troca pela biblioteca nova e devolve como converter os índices antigos. As faixas de
    /// `renames` (de, para) são seguidas até o caminho novo.
    pub fn replace(&mut self, mut new: Library, renames: &[(PathBuf, PathBuf)]) -> Remap {
        let mut remap = Remap::between(&self.library, &new);
        if !renames.is_empty() {
            let moved: HashMap<&PathBuf, &PathBuf> = renames.iter().map(|(from, to)| (from, to)).collect();
            let old_paths: Vec<PathBuf> = self.library.tracks.iter().map(|t| t.path.clone()).collect();
            let follow = |p: &PathBuf| moved.get(p).map_or(p, |to| *to).clone();
            remap.tracks = TrackRemap::from_paths(&old_paths, &self.library.loose, &new, follow);
        }
        new.loose = std::mem::take(&mut self.library.loose);
        self.library = new;
        remap
    }

    /// Começa uma varredura (cancelando a anterior).
    pub fn begin_scan(&mut self) -> Arc<ScanProgress> {
        if let Some(old) = self.scan.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let progress = Arc::new(ScanProgress::default());
        self.scan = Some(progress.clone());
        progress
    }

    /// A varredura `progress` terminou; `false` se ela já foi substituída por outra.
    pub fn finish_scan(&mut self, progress: &Arc<ScanProgress>) -> bool {
        if self.scan.as_ref().is_some_and(|p| Arc::ptr_eq(p, progress)) {
            self.scan = None;
            true
        } else {
            false
        }
    }

    // ───────────────────────────── loudness ─────────────────────────────

    /// Mede, em segundo plano e aos poucos, a loudness das faixas sem tag ReplayGain.
    /// Cancela a rodada anterior. `None` se não há nada a medir.
    pub fn start_analysis(&mut self) -> Option<AnalysisJob> {
        self.analysis_generation += 1;
        self.analysis_cancel.store(true, Ordering::Relaxed);
        let mut pending: Vec<(PathBuf, Media)> = Vec::new();
        for t in &mut self.library.tracks {
            if t.analyzed {
                continue;
            }
            if t.replay_gain_db.is_some() {
                t.analyzed = true;
            } else {
                pending.push((t.path.clone(), t.media()));
            }
        }
        if pending.is_empty() {
            self.analysis = None;
            return None;
        }
        let total = pending.len();
        self.analysis = Some((0, total));
        let cancel = Arc::new(AtomicBool::new(false));
        self.analysis_cancel = cancel.clone();
        let results = spawn_analysis_workers(pending, cancel.clone());
        Some(AnalysisJob { generation: self.analysis_generation, total, results, cancel })
    }

    /// A rodada `generation` ainda é a atual.
    pub fn is_current_analysis(&self, generation: u64) -> bool {
        self.analysis_generation == generation
    }

    /// Guarda medições recebidas (`done` de `total` até agora).
    pub fn apply_measurements(&mut self, results: Vec<(PathBuf, Option<Measurement>)>, done: usize, total: usize) {
        if results.is_empty() {
            return;
        }
        for (path, m) in results {
            if let Some(i) = self.library.ix_of(&path) {
                let t = &mut self.library.tracks[i];
                t.analyzed = true;
                if let Some(m) = m {
                    t.loudness_lufs = Some(m.lufs);
                    t.peak = Some(m.peak);
                }
            }
        }
        self.analysis = Some((done, total));
        self.request_cache_save();
    }

    /// A medição terminou: grava o cache.
    pub fn finish_analysis(&mut self) {
        self.analysis = None;
        self.flush_cache_save();
    }

    // ───────────────────────────── cache ─────────────────────────────

    /// Marca o cache da biblioteca para ser gravado. As gravações são agrupadas (no máximo
    /// uma por minuto): com 50 mil faixas o cache tem ~30 MB e gravar a cada lote de
    /// análise significava gigabytes escritos e travadas na interface.
    pub fn request_cache_save(&mut self) {
        self.cache_dirty = true;
    }

    /// Grava agora se houver mudanças pendentes (fim de análise, fim das capas, ao sair).
    /// Durante a varredura ou a leitura do cache, espera (o resultado delas grava o cache).
    pub fn flush_cache_save(&mut self) -> bool {
        if self.cache_dirty && self.scan.is_none() && !self.loading {
            self.cache_dirty = false;
            self.last_cache_save = Instant::now();
            Library::save_tracks_cache(self.library.tracks.clone());
            return true;
        }
        false
    }

    /// Há mudanças esperando e já passou o intervalo mínimo desde a última gravação.
    pub fn cache_save_due(&self) -> bool {
        self.cache_dirty && self.last_cache_save.elapsed() > CACHE_SAVE_EVERY
    }
}

/// Poucos trabalhadores puxando de uma fila comum: nenhum espera pelo mais lento de um lote,
/// e sobra pelo menos um núcleo para a interface e o áudio.
fn spawn_analysis_workers(
    pending: Vec<(PathBuf, Media)>,
    cancel: Arc<AtomicBool>,
) -> Receiver<(PathBuf, Option<Measurement>)> {
    let total = pending.len();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 4);
    let pending = Arc::new(pending);
    let next = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel();
    for _ in 0..workers.min(total) {
        let (pending, next, cancel, tx) = (pending.clone(), next.clone(), cancel.clone(), tx.clone());
        let _ = std::thread::Builder::new().name("loudness".into()).spawn(move || {
            while !cancel.load(Ordering::Relaxed) {
                let Some((path, media)) = pending.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                let m = loudness::analyze(media.clone());
                if tx.send((path.clone(), m)).is_err() {
                    break;
                }
            }
        });
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Track, TrackIx};

    fn track(path: &str, album: &str, artist: &str, genre: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            title: path.into(),
            artist: artist.into(),
            album: album.into(),
            genre: genre.into(),
            ..Default::default()
        }
    }

    #[test]
    fn replace_maps_tracks_and_groups() {
        let mut store = LibraryStore::default();
        store.replace(
            Library::from_tracks(vec![
                track("/m/a/1.mp3", "A", "Ana", "Rock"),
                track("/m/b/1.mp3", "B", "Bia", "Jazz"),
            ]),
            &[],
        );
        let old_b = store.library.ix_of(std::path::Path::new("/m/b/1.mp3")).unwrap();
        let old_album_b = store.library.albums.iter().position(|a| a.title == "B").unwrap();
        let old_jazz = store.library.genres.iter().position(|g| g.name == "Jazz").unwrap();
        let old_ana = store.library.artists.iter().position(|a| a.name == "Ana").unwrap();

        // Biblioteca nova: entra um álbum antes de todos e sai o álbum "A".
        let remap = store.replace(
            Library::from_tracks(vec![
                track("/m/0/1.mp3", "0", "Aaron", "Blues"),
                track("/m/b/1.mp3", "B", "Bia", "Jazz"),
            ]),
            &[],
        );
        let lib = &store.library;
        let new_b = remap.tracks.get(old_b).unwrap();
        assert_eq!(lib.tracks[new_b].path, PathBuf::from("/m/b/1.mp3"));
        assert_eq!(remap.album(old_album_b).map(|i| lib.albums[i].title.as_str()), Some("B"));
        assert_eq!(remap.genre(old_jazz).map(|i| lib.genres[i].name.as_str()), Some("Jazz"));
        assert_eq!(remap.artist(old_ana), None, "artista que saiu da biblioteca");
        assert_eq!(remap.album(99), None);
        assert_eq!(remap.tracks.get(TrackIx::new(99)), None);
    }

    #[test]
    fn replace_follows_renamed_and_keeps_loose_tracks() {
        let mut store = LibraryStore::default();
        store.replace(Library::from_tracks(vec![track("/m/a.mp3", "A", "Ana", "Rock")]), &[]);
        let loose = store.library.add_loose(track("/fora/x.mp3", "X", "Xis", "Rock"));
        let renames = [(PathBuf::from("/m/a.mp3"), PathBuf::from("/m/novo/a.mp3"))];
        let new = Library::from_tracks(vec![
            track("/m/0.mp3", "0", "Aaron", "Blues"),
            track("/m/novo/a.mp3", "A", "Ana", "Rock"),
        ]);
        let remap = store.replace(new, &renames);
        let moved = remap.tracks.get(TrackIx::new(0)).unwrap();
        assert_eq!(store.library.tracks[moved].path, renames[0].1);
        assert_eq!(remap.tracks.get(loose), Some(loose));
        assert_eq!(store.library.get(loose).unwrap().path, PathBuf::from("/fora/x.mp3"));
    }

    #[test]
    fn cache_saves_wait_for_scan_and_loading() {
        let mut store = LibraryStore::default();
        store.request_cache_save();
        assert!(!store.flush_cache_save(), "cache ainda carregando");
        store.loading = false;
        let progress = store.begin_scan();
        assert!(!store.flush_cache_save(), "varredura em andamento");
        // Uma varredura mais nova substitui a anterior, que é cancelada.
        let newer = store.begin_scan();
        assert!(progress.cancel.load(Ordering::Relaxed));
        assert!(!store.finish_scan(&progress));
        assert!(store.finish_scan(&newer));
        assert!(!store.cache_save_due(), "o intervalo mínimo ainda não passou");
        assert!(store.flush_cache_save());
        assert!(!store.flush_cache_save(), "nada pendente");
    }

    #[test]
    fn analysis_skips_replaygain_and_applies_results() {
        let mut store = LibraryStore::default();
        let mut tagged = track("/m/t.mp3", "A", "Ana", "Rock");
        tagged.replay_gain_db = Some(-3.0);
        store.replace(Library::from_tracks(vec![tagged]), &[]);
        assert!(store.start_analysis().is_none(), "faixa com ReplayGain não precisa de medição");
        assert!(store.library.tracks[0].analyzed);

        // Arquivo inexistente: o trabalhador devolve "sem medição" e a faixa conta como analisada.
        store.replace(Library::from_tracks(vec![track("/não/existe.mp3", "A", "Ana", "Rock")]), &[]);
        let job = store.start_analysis().expect("uma faixa a medir");
        assert_eq!((job.total, store.analysis), (1, Some((0, 1))));
        let results: Vec<_> = job.results.iter().collect();
        assert_eq!(results.len(), 1);
        assert!(store.is_current_analysis(job.generation));
        store.apply_measurements(results, 1, 1);
        assert!(store.library.tracks[0].analyzed && store.library.tracks[0].loudness_lufs.is_none());
        assert_eq!(store.analysis, Some((1, 1)));
        // Uma rodada nova invalida a anterior.
        store.start_analysis();
        assert!(!store.is_current_analysis(job.generation));
    }
}

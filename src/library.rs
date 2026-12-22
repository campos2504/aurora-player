//! Biblioteca musical: varredura de pastas, leitura de tags, capas e índices.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use lofty::prelude::*;
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::paths;

/// Só formatos que o decodificador (symphonia) realmente toca. Opus, WavPack, APE e
/// Musepack ficam de fora até termos decodificadores para eles.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "alac", "wav", "wave", "aif", "aiff", "aifc", "caf",
    "mka", "dsf", "dff",
];

pub fn is_audio(path: &Path) -> bool {
    crate::formats::extension(path).is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.as_str()))
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<u16>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    pub format: String,
    pub cover: Option<PathBuf>,
    /// Cor dominante da capa (0xRRGGBB), usada no tema dinâmico.
    pub accent: Option<u32>,
    pub replay_gain_db: Option<f32>,
    #[serde(default)]
    pub replay_gain_album_db: Option<f32>,
    /// Loudness medida pelo próprio Aurora (EBU R128), quando não há tag ReplayGain.
    #[serde(default)]
    pub loudness_lufs: Option<f32>,
    #[serde(default)]
    pub peak: Option<f32>,
    /// Já passou pela análise de loudness (mesmo que ela tenha falhado).
    #[serde(default)]
    pub analyzed: bool,
    pub modified: u64,
    /// Quando a faixa entrou na biblioteca (segundos Unix); preservado entre varreduras.
    #[serde(default)]
    pub added: u64,
    /// Tag de coletânea (COMPILATION/TCMP/cpil).
    #[serde(default)]
    pub compilation: bool,
    /// Coletânea detectada (tag ou muitos artistas no mesmo álbum), calculada nos índices.
    #[serde(skip)]
    pub various: bool,
    #[serde(skip)]
    pub search_key: String,
    /// Chaves de ordenação já normalizadas (sem acento, minúsculas): ordenar 50 mil faixas
    /// comparando `&str` prontos é ~50× mais rápido que normalizar a cada comparação.
    #[serde(skip)]
    pub sort_title: String,
    #[serde(skip)]
    pub sort_artist: String,
    #[serde(skip)]
    pub sort_album: String,
    /// Faixa de CUE: `path` é sintético ("<arquivo>#NN", veja `formats::cue`) e o áudio
    /// de verdade está aqui. Use `file_path()` para tudo que abre o arquivo.
    #[serde(default)]
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub cue_start_ms: Option<u64>,
    /// `None` = até o fim do arquivo.
    #[serde(default)]
    pub cue_end_ms: Option<u64>,
    /// Id da faixa no MediaStore (biblioteca do aparelho, no Android): acompanha arquivos movidos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<u64>,
}

/// Artista do álbum usado para coletâneas sem "artista do álbum" definido.
pub const VARIOUS_ARTISTS: &str = "Vários artistas";

impl Track {
    pub fn display_artist(&self) -> &str {
        if self.artist.is_empty() { "Artista desconhecido" } else { &self.artist }
    }

    pub fn display_album(&self) -> &str {
        if self.album.is_empty() { "Álbum desconhecido" } else { &self.album }
    }

    /// Artista do álbum efetivo: a tag, "Vários artistas" em coletâneas ou o artista da faixa.
    pub fn album_artist_name(&self) -> &str {
        if !self.album_artist.is_empty() {
            &self.album_artist
        } else if self.various {
            VARIOUS_ARTISTS
        } else {
            self.display_artist()
        }
    }

    pub fn album_key(&self) -> String {
        let artist =
            if self.album_artist.is_empty() && !self.various { &self.artist } else { self.album_artist_name() };
        format!("{}\u{1f}{}", self.album.to_lowercase(), artist.to_lowercase())
    }

    /// Arquivo real no disco (difere de `path` nas faixas de CUE).
    pub fn file_path(&self) -> &Path {
        self.source_path.as_deref().unwrap_or(&self.path)
    }

    pub fn is_cue(&self) -> bool {
        self.source_path.is_some()
    }

    /// O que o motor deve tocar: o arquivo e, nas faixas de CUE, o trecho.
    pub fn media(&self) -> crate::formats::Media {
        crate::formats::Media {
            file: self.file_path().to_path_buf(),
            start: std::time::Duration::from_millis(self.cue_start_ms.unwrap_or(0)),
            end: self.cue_end_ms.map(std::time::Duration::from_millis),
        }
    }

    pub fn quality_label(&self) -> String {
        if let Some(sr) = self.sample_rate.filter(|&sr| sr >= 1_000_000) {
            return format!("{} · {}", self.format, crate::formats::dsd::rate_label(sr));
        }
        let mut parts = vec![self.format.clone()];
        if let Some(bits) = self.bit_depth {
            parts.push(format!("{bits}-bit"));
        }
        if let Some(sr) = self.sample_rate {
            parts.push(format!("{:.1} kHz", sr as f32 / 1000.0));
        }
        if let Some(br) = self.bitrate {
            parts.push(format!("{br} kbps"));
        }
        parts.join(" · ")
    }

    fn build_search_key(&mut self) {
        self.search_key =
            fold(&format!("{} {} {} {} {}", self.title, self.artist, self.album, self.album_artist, self.genre));
        self.sort_title = fold(&self.title);
        self.sort_artist = fold(self.display_artist());
        self.sort_album = fold(&self.album);
    }
}

/// Índice de uma faixa em [`Library::tracks`]. Só vale para a biblioteca que o gerou:
/// depois de uma varredura, use [`Library::remap_from`] para converter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackIx(u32);

/// Bit que marca o índice de uma faixa avulsa ([`Library::loose`]).
const LOOSE_BIT: u32 = 1 << 31;

impl TrackIx {
    fn loose(i: usize) -> Self {
        TrackIx(i as u32 | LOOSE_BIT)
    }

    /// Faixa aberta de fora da biblioteca: não está em [`Library::tracks`] (use [`Library::get`]).
    pub fn is_loose(self) -> bool {
        self.0 & LOOSE_BIT != 0
    }

    pub fn new(i: usize) -> Self {
        TrackIx(i as u32)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl std::ops::Index<TrackIx> for Vec<Track> {
    type Output = Track;
    fn index(&self, ix: TrackIx) -> &Track {
        &self[ix.index()]
    }
}

impl std::ops::IndexMut<TrackIx> for Vec<Track> {
    fn index_mut(&mut self, ix: TrackIx) -> &mut Track {
        &mut self[ix.index()]
    }
}

/// Conversão de índices de faixas de uma biblioteca antiga para a nova
/// (`None` para faixas que não existem mais). As avulsas viram faixas da biblioteca se o
/// arquivo passou a fazer parte dela; senão, mantêm o índice.
#[derive(Clone, Debug, Default)]
pub struct TrackRemap {
    tracks: Vec<Option<TrackIx>>,
    loose: Vec<Option<TrackIx>>,
}

impl TrackRemap {
    /// Pelos caminhos das faixas antigas (`old_paths[i]` é a faixa `i`), já traduzidos por `follow`
    /// (renomeações).
    pub fn from_paths(
        old_paths: &[PathBuf],
        loose: &[Track],
        new: &Library,
        follow: impl Fn(&PathBuf) -> PathBuf,
    ) -> Self {
        TrackRemap {
            tracks: old_paths.iter().map(|p| new.ix_of(&follow(p))).collect(),
            loose: loose.iter().map(|t| new.ix_of(&t.path)).collect(),
        }
    }

    pub fn get(&self, old: TrackIx) -> Option<TrackIx> {
        if old.is_loose() {
            let i = (old.0 & !LOOSE_BIT) as usize;
            return Some(self.loose.get(i).copied().flatten().unwrap_or(old));
        }
        self.tracks.get(old.index()).copied().flatten()
    }
}

#[derive(Clone, Debug)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub year: Option<u16>,
    pub cover: Option<PathBuf>,
    pub accent: Option<u32>,
    pub tracks: Vec<TrackIx>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub tracks: Vec<TrackIx>,
    pub albums: usize,
    pub cover: Option<PathBuf>,
}

#[derive(Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Group>,
    pub genres: Vec<Group>,
    pub by_path: HashMap<PathBuf, TrackIx>,
    /// Árvore de pastas; o primeiro nó é a raiz.
    pub folders: Vec<crate::folders::FolderNode>,
    /// Faixas abertas pelo sistema ("Abrir com") que não são da biblioteca: tocam e entram na
    /// fila, mas ficam fora das listas, dos índices e do cache. Só cresce durante a sessão,
    /// para os índices continuarem válidos.
    pub loose: Vec<Track>,
}

/// Artistas ou gêneros em montagem: nome, faixas, álbuns (chaves) e capa.
type GroupBuilder = BTreeMap<String, (String, Vec<TrackIx>, std::collections::HashSet<String>, Option<PathBuf>)>;

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    tracks: Vec<Track>,
}

const CACHE_VERSION: u32 = 2;

impl Library {
    pub fn from_tracks(mut tracks: Vec<Track>) -> Self {
        for t in &mut tracks {
            t.build_search_key();
            // Caches antigos não tinham a data de entrada: usa a modificação do arquivo.
            if t.added == 0 {
                t.added = t.modified;
            }
        }
        tracks.sort_by(|a, b| {
            a.sort_artist
                .cmp(&b.sort_artist)
                .then_with(|| a.sort_album.cmp(&b.sort_album))
                .then_with(|| a.disc_no.unwrap_or(1).cmp(&b.disc_no.unwrap_or(1)))
                .then_with(|| a.track_no.unwrap_or(0).cmp(&b.track_no.unwrap_or(0)))
                .then_with(|| a.sort_title.cmp(&b.sort_title))
        });
        let mut lib = Library { tracks, ..Default::default() };
        lib.rebuild_indexes();
        lib
    }

    fn rebuild_indexes(&mut self) {
        detect_compilations(&mut self.tracks);
        self.by_path = self.tracks.iter().enumerate().map(|(i, t)| (t.path.clone(), TrackIx::new(i))).collect();

        let mut albums: BTreeMap<String, Album> = BTreeMap::new();
        let mut artists: GroupBuilder = BTreeMap::new();
        let mut genres: GroupBuilder = BTreeMap::new();

        for (i, t) in self.tracks.iter().enumerate() {
            let i = TrackIx::new(i);
            let key = t.album_key();
            let album = albums.entry(key.clone()).or_insert_with(|| Album {
                title: t.display_album().to_string(),
                artist: t.album_artist_name().to_string(),
                year: t.year,
                cover: None,
                accent: None,
                tracks: Vec::new(),
                duration_ms: 0,
            });
            album.tracks.push(i);
            album.duration_ms += t.duration_ms;
            if album.cover.is_none() {
                album.cover = t.cover.clone();
                album.accent = t.accent;
            }
            if album.year.is_none() {
                album.year = t.year;
            }

            let artist_name = t.album_artist_name();
            let a = artists
                .entry(fold(artist_name))
                .or_insert_with(|| (artist_name.to_string(), Vec::new(), Default::default(), None));
            a.1.push(i);
            a.2.insert(key.clone());
            if a.3.is_none() {
                a.3 = t.cover.clone();
            }

            for genre in split_genres(&t.genre) {
                let g =
                    genres.entry(fold(&genre)).or_insert_with(|| (genre.clone(), Vec::new(), Default::default(), None));
                g.1.push(i);
                g.2.insert(key.clone());
                if g.3.is_none() {
                    g.3 = t.cover.clone();
                }
            }
        }

        // Faixas de coletâneas também aparecem na página do artista, se ele já tiver álbuns próprios.
        for (i, t) in self.ixs().zip(&self.tracks) {
            if t.various
                && t.album_artist.is_empty()
                && let Some(a) = artists.get_mut(&fold(t.display_artist()))
            {
                a.1.push(i);
            }
        }
        for a in artists.values_mut() {
            a.1.sort_unstable();
            a.1.dedup();
        }

        let mut albums: Vec<Album> = albums.into_values().collect();
        // Coletâneas e álbuns com vários discos: ordem por disco e faixa, não pela da biblioteca.
        for a in &mut albums {
            let tracks = &self.tracks;
            a.tracks.sort_by(|&x, &y| {
                let (tx, ty) = (&tracks[x], &tracks[y]);
                tx.disc_no
                    .unwrap_or(1)
                    .cmp(&ty.disc_no.unwrap_or(1))
                    .then(tx.track_no.unwrap_or(0).cmp(&ty.track_no.unwrap_or(0)))
                    .then(x.cmp(&y))
            });
        }
        albums.sort_by(|a, b| {
            fold(&a.artist).cmp(&fold(&b.artist)).then(a.year.cmp(&b.year)).then(a.title.cmp(&b.title))
        });
        self.albums = albums;
        self.artists = artists
            .into_values()
            .map(|(name, tracks, albums, cover)| Group { name, tracks, albums: albums.len(), cover })
            .collect();
        self.genres = genres
            .into_values()
            .map(|(name, tracks, albums, cover)| Group { name, tracks, albums: albums.len(), cover })
            .collect();
        self.folders = crate::folders::build(&self.tracks);
    }

    /// Recalcula álbuns/artistas/gêneros depois de mudar capas, sem reordenar as faixas
    /// (os índices de faixas e álbuns continuam válidos).
    pub fn refresh_indexes(&mut self) {
        self.rebuild_indexes();
    }

    pub fn get(&self, ix: TrackIx) -> Option<&Track> {
        if ix.is_loose() {
            return self.loose.get((ix.0 & !LOOSE_BIT) as usize);
        }
        self.tracks.get(ix.index())
    }

    /// Registra um arquivo aberto de fora. Se ele já é da biblioteca, devolve a faixa dela.
    pub fn add_loose(&mut self, track: Track) -> TrackIx {
        if let Some(ix) = self.ix_of(&track.path) {
            return ix;
        }
        let i = match self.loose.iter().position(|t| t.path == track.path) {
            Some(i) => {
                self.loose[i] = track;
                i
            }
            None => {
                self.loose.push(track);
                self.loose.len() - 1
            }
        };
        TrackIx::loose(i)
    }

    /// Todos os índices de faixas, em ordem.
    pub fn ixs(&self) -> impl DoubleEndedIterator<Item = TrackIx> + ExactSizeIterator + use<> {
        (0..self.tracks.len()).map(TrackIx::new)
    }

    pub fn ix_of(&self, path: &Path) -> Option<TrackIx> {
        self.by_path.get(path).copied()
    }

    /// Tabela que converte índices da biblioteca `old` para esta, pelo caminho do arquivo.
    pub fn remap_from(&self, old: &Library) -> TrackRemap {
        TrackRemap {
            tracks: old.tracks.iter().map(|t| self.ix_of(&t.path)).collect(),
            loose: old.loose.iter().map(|t| self.ix_of(&t.path)).collect(),
        }
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.tracks.iter().map(|t| t.duration_ms).sum()
    }

    pub fn load_cache() -> Option<Library> {
        let data = fs::read(paths::library_cache()).ok()?;
        let cache: Cache = serde_json::from_slice(&data).ok()?;
        if cache.version != CACHE_VERSION {
            return None;
        }
        Some(Library::from_tracks(cache.tracks))
    }

    pub fn save_cache(&self) {
        Self::save_tracks_cache(self.tracks.clone());
    }

    /// Agenda a gravação do cache a partir de uma cópia das faixas. A serialização e a
    /// escrita acontecem na thread de gravação; chame da thread da interface, na ordem
    /// das mudanças, para que a versão mais nova sempre vença.
    pub fn save_tracks_cache(tracks: Vec<Track>) {
        fsutil::save_latest(paths::library_cache(), move || {
            serde_json::to_vec(&Cache { version: CACHE_VERSION, tracks }).ok()
        });
    }
}

/// Marca como coletânea as faixas sem "artista do álbum" que têm a tag de coletânea
/// ou que estão num álbum (mesmo título, mesma pasta) com muitos artistas diferentes.
fn detect_compilations(tracks: &mut [Track]) {
    let mut groups: HashMap<(String, PathBuf), Vec<usize>> = HashMap::new();
    for (i, t) in tracks.iter_mut().enumerate() {
        t.various = t.album_artist.is_empty() && t.compilation;
        if t.album_artist.is_empty() && !t.album.is_empty() {
            let dir = t.path.parent().map(Path::to_path_buf).unwrap_or_default();
            groups.entry((fold(&t.album), dir)).or_default().push(i);
        }
    }
    for members in groups.values() {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for &i in members {
            *counts.entry(fold(tracks[i].display_artist())).or_default() += 1;
        }
        let top = counts.values().copied().max().unwrap_or(0);
        // Três ou mais artistas e nenhum com metade das faixas: é coletânea.
        let flagged = members.iter().any(|&i| tracks[i].compilation);
        if flagged || (counts.len() >= 3 && top * 2 < members.len()) {
            for &i in members {
                tracks[i].various = true;
            }
        }
    }
}

fn split_genres(genre: &str) -> Vec<String> {
    let parts: Vec<String> =
        genre.split([';', '/', ',']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() { vec!["Sem gênero".to_string()] } else { parts }
}

/// Normaliza para busca: minúsculas e sem acentos ("Canção" → "cancao").
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

/// Progresso compartilhado da varredura, lido pela interface.
#[derive(Default)]
pub struct ScanProgress {
    pub found: AtomicUsize,
    pub done: AtomicUsize,
    pub cancel: AtomicBool,
}

/// A raiz não pode ser lida agora (disco desconectado, sem permissão), o que não quer dizer que
/// as músicas foram apagadas. Um arquivo avulso só conta como ausente se a pasta dele também sumiu.
pub fn root_unavailable(root: &Path) -> bool {
    if is_audio(root) && !root.is_dir() {
        return !root.exists() && !root.parent().is_some_and(Path::exists);
    }
    fs::read_dir(root).is_err()
}

/// Varre as pastas reaproveitando faixas já conhecidas que não mudaram (pela data de modificação).
pub fn scan(folders: &[PathBuf], previous: &HashMap<PathBuf, Track>, progress: Arc<ScanProgress>) -> Vec<Track> {
    let mut files = Vec::new();
    let mut cue_files = Vec::new();
    // O que não deu para ler: as faixas conhecidas dali continuam na biblioteca.
    let mut unreadable: Vec<PathBuf> = Vec::new();
    for folder in folders {
        if root_unavailable(folder) {
            log::warn!("{} indisponível: mantendo as faixas conhecidas", folder.display());
            unreadable.push(folder.clone());
            continue;
        }
        if folder.is_file() {
            if is_audio(folder) {
                files.push(folder.clone());
            }
            continue;
        }
        for entry in walkdir::WalkDir::new(folder).follow_links(true) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    // Link quebrado ou pasta apagada no meio da varredura: sumiu de verdade.
                    if let (Some(path), Some(io)) = (err.path(), err.io_error())
                        && io.kind() != std::io::ErrorKind::NotFound
                    {
                        log::warn!("não foi possível ler {}: {io}", path.display());
                        unreadable.push(path.to_path_buf());
                    }
                    continue;
                }
            };
            if progress.cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            if entry.file_type().is_file() && is_audio(entry.path()) {
                files.push(entry.into_path());
                progress.found.fetch_add(1, Ordering::Relaxed);
            } else if entry.file_type().is_file() && crate::formats::cue::is_cue(entry.path()) {
                cue_files.push(entry.into_path());
            }
        }
    }
    files.sort();
    files.dedup();
    let cues = crate::formats::cue::CueIndex::new(&cue_files, &files, previous);

    let covers_dir = paths::covers_dir();
    // Na primeira importação a data de entrada vem do arquivo; depois, é o momento em que apareceu.
    let initial = previous.is_empty();
    let now = crate::clock::now_secs();
    let mut cover_cache: HashMap<PathBuf, Option<(PathBuf, Option<u32>)>> = HashMap::new();
    let mut out = Vec::with_capacity(files.len());
    for path in files {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let modified = crate::fsutil::mtime_secs(&path);
        // Arquivo dividido por CUE: entram as faixas virtuais no lugar do arquivo inteiro.
        if let Some(tracks) = cues
            .expand(&path, modified, previous.get(&path), || read_track(&path, modified, &covers_dir, &mut cover_cache))
        {
            out.extend(tracks.into_iter().map(|mut t| {
                if t.added == 0 {
                    t.added = previous.get(&t.path).map(|p| p.added).filter(|&a| a > 0).unwrap_or(if initial {
                        modified.min(now)
                    } else {
                        now
                    });
                }
                t
            }));
            progress.done.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let reused = previous
            .get(&path)
            .filter(|t| t.modified == modified && t.cover.as_ref().is_none_or(|c| c.exists()))
            .cloned();
        let mut track = reused.unwrap_or_else(|| read_track(&path, modified, &covers_dir, &mut cover_cache));
        if track.added == 0 {
            track.added = match previous.get(&path).map(|t| t.added).filter(|&a| a > 0) {
                Some(a) => a,
                None if initial => modified.min(now),
                None => now,
            };
        }
        out.push(track);
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    if !unreadable.is_empty() {
        let found: std::collections::HashSet<PathBuf> = out.iter().map(|t| t.path.clone()).collect();
        let kept = previous
            .values()
            .filter(|t| !found.contains(&t.path) && unreadable.iter().any(|p| t.file_path().starts_with(p)));
        out.extend(kept.cloned());
    }
    out
}

pub fn read_track(
    path: &Path,
    modified: u64,
    covers_dir: &Path,
    folder_covers: &mut HashMap<PathBuf, Option<(PathBuf, Option<u32>)>>,
) -> Track {
    let file_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Sem título").to_string();
    let format = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_uppercase();
    let mut track = Track { path: path.to_path_buf(), title: file_stem, format, modified, ..Default::default() };

    let mut embedded_cover: Option<(Vec<u8>, &'static str)> = None;
    match crate::library_source::read_tags(path) {
        Ok(tagged) => {
            let props = tagged.properties();
            track.duration_ms = props.duration().as_millis() as u64;
            track.bitrate = props.audio_bitrate();
            track.sample_rate = props.sample_rate();
            track.bit_depth = props.bit_depth();
            track.channels = props.channels();
            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                if let Some(t) = tag.title().filter(|t| !t.trim().is_empty()) {
                    track.title = t.trim().to_string();
                }
                track.artist = tag.artist().map(|s| s.trim().to_string()).unwrap_or_default();
                track.album = tag.album().map(|s| s.trim().to_string()).unwrap_or_default();
                track.genre = tag.genre().map(|s| s.trim().to_string()).unwrap_or_default();
                track.album_artist =
                    tag.get_string(ItemKey::AlbumArtist).map(|s| s.trim().to_string()).unwrap_or_default();
                track.year = tag.date().map(|d| d.year);
                track.track_no = tag.track();
                track.disc_no = tag.disk();
                track.compilation = tag
                    .get_string(ItemKey::FlagCompilation)
                    .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
                track.replay_gain_db = tag.get_string(ItemKey::ReplayGainTrackGain).and_then(parse_gain);
                track.replay_gain_album_db = tag.get_string(ItemKey::ReplayGainAlbumGain).and_then(parse_gain);
                track.peak = tag.get_string(ItemKey::ReplayGainTrackPeak).and_then(|p| p.trim().parse().ok());
                if let Some(pic) = tag
                    .pictures()
                    .iter()
                    .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront)
                    .or_else(|| tag.pictures().first())
                {
                    let ext = match pic.mime_type() {
                        Some(lofty::picture::MimeType::Png) => "png",
                        _ => "jpg",
                    };
                    embedded_cover = Some((pic.data().to_vec(), ext));
                }
            }
        }
        Err(err) => log::debug!("sem tags em {}: {err}", path.display()),
    }
    if crate::formats::dsd::is_dsd(path) {
        crate::formats::dsd::fill_track(path, &mut track);
    }

    if let Some((bytes, ext)) = embedded_cover {
        let (cover, accent) = store_cover(&bytes, ext, covers_dir);
        track.cover = Some(cover);
        track.accent = accent;
    } else if let Some(dir) = path.parent() {
        let entry = folder_covers.entry(dir.to_path_buf()).or_insert_with(|| {
            find_folder_cover(dir).or_else(|| {
                crate::library_source::system_cover(path).map(|bytes| store_cover(&bytes, "jpg", covers_dir))
            })
        });
        if let Some((cover, accent)) = entry.clone() {
            track.cover = Some(cover);
            track.accent = accent;
        }
    }
    track
}

/// Guarda a imagem de uma capa no cache (nome pelo conteúdo) e calcula a cor e as miniaturas.
fn store_cover(bytes: &[u8], ext: &str, covers_dir: &Path) -> (PathBuf, Option<u32>) {
    let target = covers_dir.join(format!("{:016x}.{ext}", fnv1a(bytes)));
    if !target.exists() {
        let _ = fs::write(&target, bytes);
    }
    let accent = cover_accent(&target, bytes);
    (target, accent)
}

fn find_folder_cover(dir: &Path) -> Option<(PathBuf, Option<u32>)> {
    const NAMES: &[&str] = &["cover", "folder", "front", "album", "artwork"];
    let entries = fs::read_dir(dir).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp"))
        })
        .collect();
    candidates.sort_by_key(|p| {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        NAMES.iter().position(|n| stem == *n).unwrap_or(NAMES.len())
    });
    let best = candidates.into_iter().next()?;
    let accent = fs::read(&best).ok().and_then(|b| cover_accent(&best, &b));
    Some((best, accent))
}

/// Ganho ReplayGain escrito como texto ("-6.5 dB").
pub(crate) fn parse_gain(s: &str) -> Option<f32> {
    s.trim().trim_end_matches("dB").trim_end_matches("db").trim().parse().ok()
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for b in bytes {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Cor e miniaturas de uma capa salva em `target`, calculadas uma única vez por capa:
/// um álbum de 12 faixas com a mesma arte embutida decodifica a imagem uma vez só.
fn cover_accent(target: &Path, bytes: &[u8]) -> Option<u32> {
    static MEMO: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Option<u32>>>> = std::sync::OnceLock::new();
    let memo = MEMO.get_or_init(Default::default);
    if let Some(found) = memo.lock().ok().and_then(|m| m.get(target).copied()) {
        return found;
    }
    let accent = image::load_from_memory(bytes).ok().and_then(|img| {
        crate::thumbs::generate_from(&img, target);
        dominant_color_of(&img)
    });
    if let Ok(mut m) = memo.lock() {
        m.insert(target.to_path_buf(), accent);
    }
    accent
}

/// Cor "de destaque" da capa: média ponderada por saturação, para fugir de tons acinzentados.
pub fn dominant_color(bytes: &[u8]) -> Option<u32> {
    dominant_color_of(&image::load_from_memory(bytes).ok()?)
}

pub fn dominant_color_of(img: &image::DynamicImage) -> Option<u32> {
    let small = img.thumbnail(24, 24).to_rgb8();
    let (mut r, mut g, mut b, mut w) = (0f32, 0f32, 0f32, 0f32);
    for p in small.pixels() {
        let [pr, pg, pb] = p.0.map(|c| c as f32 / 255.0);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        let weight = 0.05 + sat * sat * max;
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        w += weight;
    }
    if w <= 0.0 {
        return None;
    }
    let to = |c: f32| ((c / w).clamp(0.0, 1.0) * 255.0) as u32;
    Some((to(r) << 16) | (to(g) << 8) | to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_removes_accents() {
        assert_eq!(fold("Canção do Mar"), "cancao do mar");
        assert_eq!(fold("ÁÉÍÓÚ"), "aeiou");
    }

    #[test]
    fn genres_split() {
        assert_eq!(split_genres("Rock; Pop/Indie"), vec!["Rock", "Pop", "Indie"]);
        assert_eq!(split_genres(""), vec!["Sem gênero"]);
    }

    #[test]
    fn indexes_group_albums() {
        let mk = |title: &str, album: &str, artist: &str, n| Track {
            path: PathBuf::from(format!("/{title}.mp3")),
            title: title.into(),
            album: album.into(),
            artist: artist.into(),
            track_no: Some(n),
            ..Default::default()
        };
        let lib = Library::from_tracks(vec![mk("b", "X", "A", 2), mk("a", "X", "A", 1), mk("c", "Y", "B", 1)]);
        assert_eq!(lib.albums.len(), 2);
        assert_eq!(lib.artists.len(), 2);
        assert_eq!(lib.tracks[0].title, "a");
        assert_eq!(lib.by_path[&PathBuf::from("/c.mp3")], TrackIx::new(2));
    }

    #[test]
    fn remap_follows_paths_between_libraries() {
        let mk = |p: &str| Track { path: PathBuf::from(p), title: p.into(), artist: p.into(), ..Default::default() };
        let old = Library::from_tracks(vec![mk("/b"), mk("/a"), mk("/c")]);
        let new = Library::from_tracks(vec![mk("/c"), mk("/0"), mk("/a")]);
        let map = new.remap_from(&old);
        for (i, t) in old.ixs().zip(&old.tracks) {
            match map.get(i) {
                Some(j) => assert_eq!(new.tracks[j].path, t.path),
                None => assert_eq!(t.path, PathBuf::from("/b"), "só a faixa que sumiu fica sem par"),
            }
        }
        assert_eq!(map.get(TrackIx::new(99)), None);
        // Renomeada: segue o caminho novo.
        let old_paths: Vec<PathBuf> = old.tracks.iter().map(|t| t.path.clone()).collect();
        let renamed = TrackRemap::from_paths(&old_paths, &[], &new, |p| {
            if p == &PathBuf::from("/b") { PathBuf::from("/0") } else { p.clone() }
        });
        let b = old.ix_of(Path::new("/b")).unwrap();
        assert_eq!(renamed.get(b), new.ix_of(Path::new("/0")));
        assert_eq!(new.get(TrackIx::new(3)).map(|t| t.title.as_str()), None);
    }

    fn comp_track(dir: &str, title: &str, artist: &str, album: &str, n: u32) -> Track {
        Track {
            path: PathBuf::from(format!("{dir}/{title}.mp3")),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            track_no: Some(n),
            ..Default::default()
        }
    }

    #[test]
    fn detects_compilations() {
        let lib = Library::from_tracks(vec![
            // Muitos artistas no mesmo álbum e pasta: coletânea.
            comp_track("/c/hits", "h1", "Zeca", "Hits 2000", 1),
            comp_track("/c/hits", "h2", "Ana", "Hits 2000", 2),
            comp_track("/c/hits", "h3", "Bia", "Hits 2000", 3),
            comp_track("/c/hits", "h4", "Caio", "Hits 2000", 4),
            // Álbum normal com participações: não é coletânea.
            comp_track("/c/solo", "s1", "Ana", "Solo", 1),
            comp_track("/c/solo", "s2", "Ana", "Solo", 2),
            comp_track("/c/solo", "s3", "Ana feat. Bia", "Solo", 3),
            comp_track("/c/solo", "s4", "Ana feat. Caio", "Solo", 4),
            // Tag de coletânea com um artista só.
            Track { compilation: true, ..comp_track("/c/tag", "t1", "Duda", "Tributo", 1) },
        ]);
        let hits = lib.albums.iter().find(|a| a.title == "Hits 2000").unwrap();
        assert_eq!(hits.artist, VARIOUS_ARTISTS);
        assert_eq!(hits.tracks.len(), 4);
        // Ordem pelo número da faixa, não pelo artista.
        let titles: Vec<&str> = hits.tracks.iter().map(|&i| lib.tracks[i].title.as_str()).collect();
        assert_eq!(titles, vec!["h1", "h2", "h3", "h4"]);
        assert_eq!(lib.albums.iter().find(|a| a.title == "Solo").unwrap().artist, "Ana");
        assert_eq!(lib.albums.iter().find(|a| a.title == "Tributo").unwrap().artist, VARIOUS_ARTISTS);
        // Artistas de uma faixa só em coletâneas não poluem a lista de artistas…
        let names: Vec<&str> = lib.artists.iter().map(|a| a.name.as_str()).collect();
        assert!(!names.contains(&"Zeca") && !names.contains(&"Caio"));
        assert!(names.contains(&VARIOUS_ARTISTS));
        // …mas a faixa da Ana na coletânea aparece na página dela.
        let ana = lib.artists.iter().find(|a| a.name == "Ana").unwrap();
        assert!(ana.tracks.iter().any(|&i| lib.tracks[i].title == "h2"));
    }

    #[test]
    fn multi_disc_albums_order_by_disc() {
        let mk = |title: &str, disc, n| Track { disc_no: Some(disc), ..comp_track("/d", title, "A", "Duplo", n) };
        let lib = Library::from_tracks(vec![mk("b1", 2, 1), mk("a2", 1, 2), mk("a1", 1, 1), mk("b2", 2, 2)]);
        let titles: Vec<&str> = lib.albums[0].tracks.iter().map(|&i| lib.tracks[i].title.as_str()).collect();
        assert_eq!(titles, vec!["a1", "a2", "b1", "b2"]);
    }

    #[test]
    fn scan_keeps_tracks_of_a_missing_folder() {
        let dir = std::env::temp_dir().join(format!("aurora-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (disk, local) = (dir.join("disco"), dir.join("local"));
        fs::create_dir_all(&disk).unwrap();
        fs::create_dir_all(&local).unwrap();
        for f in [disk.join("a.mp3"), local.join("b.mp3"), local.join("c.mp3")] {
            fs::write(f, b"x").unwrap();
        }
        let folders = vec![disk.clone(), local.clone()];
        let first = scan(&folders, &HashMap::new(), Arc::new(ScanProgress::default()));
        assert_eq!(first.len(), 3);
        let previous: HashMap<PathBuf, Track> = first.into_iter().map(|t| (t.path.clone(), t)).collect();

        // O disco sumiu (as faixas ficam); um arquivo apagado numa pasta acessível sai.
        fs::remove_dir_all(&disk).unwrap();
        fs::remove_file(local.join("c.mp3")).unwrap();
        let mut second: Vec<PathBuf> =
            scan(&folders, &previous, Arc::new(ScanProgress::default())).into_iter().map(|t| t.path).collect();
        second.sort();
        assert_eq!(second, vec![disk.join("a.mp3"), local.join("b.mp3")]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loose_tracks_stay_out_of_the_library() {
        let mut old = Library::from_tracks(vec![comp_track("/m", "a", "A", "X", 1)]);
        let known = old.tracks[0].path.clone();
        // Um arquivo que já é da biblioteca usa a faixa dela.
        assert_eq!(old.add_loose(Track { path: known.clone(), ..Default::default() }), TrackIx::new(0));
        assert!(old.loose.is_empty());

        let kept = old.add_loose(comp_track("/fora", "x", "B", "Y", 1));
        let joined = old.add_loose(comp_track("/fora", "y", "B", "Y", 2));
        assert!(kept.is_loose() && joined.is_loose());
        assert_eq!(old.add_loose(comp_track("/fora", "x", "B", "Y", 1)), kept, "reabrir não duplica");
        assert_eq!(old.get(kept).unwrap().title, "x");
        assert_eq!((old.ixs().len(), old.albums.len()), (1, 1));

        // Biblioteca nova: "y" passou a fazer parte dela e "x" continua avulsa.
        let new = Library::from_tracks(vec![comp_track("/fora", "y", "B", "Y", 2)]);
        let map = new.remap_from(&old);
        assert_eq!(map.get(kept), Some(kept));
        assert_eq!(map.get(joined), Some(TrackIx::new(0)));
        assert_eq!(map.get(TrackIx::new(0)), None);
    }

    #[test]
    fn scan_preserves_date_added() {
        let dir = std::env::temp_dir().join(format!("aurora-added-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.mp3"), b"not really audio").unwrap();
        let folders = vec![dir.clone()];

        // Primeira importação: data de entrada = modificação do arquivo.
        let first = scan(&folders, &HashMap::new(), Arc::new(ScanProgress::default()));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].added, first[0].modified);

        // Uma faixa conhecida mantém a data, mesmo se o arquivo mudar e for relido.
        let mut known = first[0].clone();
        known.added = 1_000;
        known.modified = 1;
        let previous: HashMap<PathBuf, Track> = [(known.path.clone(), known)].into_iter().collect();
        fs::write(dir.join("b.mp3"), b"new file").unwrap();
        let second = scan(&folders, &previous, Arc::new(ScanProgress::default()));
        let a = second.iter().find(|t| t.path.ends_with("a.mp3")).unwrap();
        let b = second.iter().find(|t| t.path.ends_with("b.mp3")).unwrap();
        assert_eq!(a.added, 1_000);
        // Faixa nova numa biblioteca existente: entra com a hora atual.
        let now = crate::clock::now_secs();
        assert!(b.added + 60 >= now);

        // Caches antigos (sem `added`) ganham a data de modificação.
        let old = Library::from_tracks(vec![Track { modified: 42, ..comp_track("/o", "x", "A", "B", 1) }]);
        assert_eq!(old.tracks[0].added, 42);
        let _ = fs::remove_dir_all(&dir);
    }
}

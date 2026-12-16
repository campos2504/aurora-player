//! Biblioteca musical: varredura de pastas, leitura de tags, capas e índices.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use lofty::prelude::*;
use serde::{Deserialize, Serialize};

use crate::paths;

/// Só formatos que o decodificador (symphonia) realmente toca. Opus, WavPack, APE e
/// Musepack ficam de fora até termos decodificadores para eles.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "alac", "wav", "wave", "aif", "aiff", "aifc", "caf",
    "mka", "dsf", "dff",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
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
    #[serde(skip)]
    pub search_key: String,
    /// Faixa de CUE: `path` é sintético ("<arquivo>#NN", veja `formats::cue`) e o áudio
    /// de verdade está aqui. Use `file_path()` para tudo que abre o arquivo.
    #[serde(default)]
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub cue_start_ms: Option<u64>,
    /// `None` = até o fim do arquivo.
    #[serde(default)]
    pub cue_end_ms: Option<u64>,
}

impl Track {
    pub fn display_artist(&self) -> &str {
        if self.artist.is_empty() { "Artista desconhecido" } else { &self.artist }
    }

    pub fn display_album(&self) -> &str {
        if self.album.is_empty() { "Álbum desconhecido" } else { &self.album }
    }

    pub fn album_key(&self) -> String {
        let artist = if self.album_artist.is_empty() { &self.artist } else { &self.album_artist };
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
    }
}

#[derive(Clone, Debug)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub year: Option<u16>,
    pub cover: Option<PathBuf>,
    pub accent: Option<u32>,
    pub tracks: Vec<usize>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub tracks: Vec<usize>,
    pub albums: usize,
    pub cover: Option<PathBuf>,
}

#[derive(Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Group>,
    pub genres: Vec<Group>,
    pub by_path: HashMap<PathBuf, usize>,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    tracks: Vec<Track>,
}

const CACHE_VERSION: u32 = 2;

impl Library {
    pub fn from_tracks(mut tracks: Vec<Track>) -> Self {
        tracks.sort_by(|a, b| {
            fold(a.display_artist())
                .cmp(&fold(b.display_artist()))
                .then_with(|| a.album.to_lowercase().cmp(&b.album.to_lowercase()))
                .then_with(|| a.disc_no.unwrap_or(1).cmp(&b.disc_no.unwrap_or(1)))
                .then_with(|| a.track_no.unwrap_or(0).cmp(&b.track_no.unwrap_or(0)))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        for t in &mut tracks {
            t.build_search_key();
        }
        let mut lib = Library { tracks, ..Default::default() };
        lib.rebuild_indexes();
        lib
    }

    fn rebuild_indexes(&mut self) {
        self.by_path = self.tracks.iter().enumerate().map(|(i, t)| (t.path.clone(), i)).collect();

        let mut albums: BTreeMap<String, Album> = BTreeMap::new();
        let mut artists: BTreeMap<String, (String, Vec<usize>, std::collections::HashSet<String>, Option<PathBuf>)> =
            BTreeMap::new();
        let mut genres: BTreeMap<String, (String, Vec<usize>, std::collections::HashSet<String>, Option<PathBuf>)> =
            BTreeMap::new();

        for (i, t) in self.tracks.iter().enumerate() {
            let key = t.album_key();
            let album = albums.entry(key.clone()).or_insert_with(|| Album {
                title: t.display_album().to_string(),
                artist: if t.album_artist.is_empty() { t.display_artist().to_string() } else { t.album_artist.clone() },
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

            let artist_name = if t.album_artist.is_empty() { t.display_artist() } else { &t.album_artist };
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

        let mut albums: Vec<Album> = albums.into_values().collect();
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
    }

    /// Recalcula álbuns/artistas/gêneros depois de mudar capas, sem reordenar as faixas
    /// (os índices de faixas e álbuns continuam válidos).
    pub fn refresh_indexes(&mut self) {
        self.rebuild_indexes();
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

    /// Grava o cache a partir de uma cópia das faixas (para rodar em segundo plano).
    pub fn save_tracks_cache(tracks: Vec<Track>) {
        let cache = Cache { version: CACHE_VERSION, tracks };
        if let Ok(json) = serde_json::to_vec(&cache) {
            let path = paths::library_cache();
            let tmp = path.with_extension("tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(tmp, path);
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

/// Varre as pastas reaproveitando faixas já conhecidas que não mudaram (pela data de modificação).
pub fn scan(folders: &[PathBuf], previous: &HashMap<PathBuf, Track>, progress: Arc<ScanProgress>) -> Vec<Track> {
    let mut files = Vec::new();
    let mut cue_files = Vec::new();
    for folder in folders {
        if folder.is_file() {
            if is_audio(folder) {
                files.push(folder.clone());
            }
            continue;
        }
        for entry in walkdir::WalkDir::new(folder).follow_links(true).into_iter().filter_map(|e| e.ok()) {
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
    let mut cover_cache: HashMap<PathBuf, Option<(PathBuf, Option<u32>)>> = HashMap::new();
    let mut out = Vec::with_capacity(files.len());
    for path in files {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let modified = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        // Arquivo dividido por CUE: entram as faixas virtuais no lugar do arquivo inteiro.
        if let Some(tracks) = cues.expand(&path, modified, previous.get(&path), || {
            read_track(&path, modified, &covers_dir, &mut cover_cache)
        }) {
            out.extend(tracks);
            progress.done.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let reused = previous
            .get(&path)
            .filter(|t| t.modified == modified && t.cover.as_ref().is_none_or(|c| c.exists()))
            .cloned();
        let track = reused.unwrap_or_else(|| read_track(&path, modified, &covers_dir, &mut cover_cache));
        out.push(track);
        progress.done.fetch_add(1, Ordering::Relaxed);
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
    match lofty::read_from_path(path) {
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
        let name = format!("{:016x}.{ext}", fnv1a(&bytes));
        let target = covers_dir.join(name);
        if !target.exists() {
            let _ = fs::write(&target, &bytes);
        }
        track.accent = dominant_color(&bytes);
        track.cover = Some(target);
    } else if let Some(dir) = path.parent() {
        let entry = folder_covers.entry(dir.to_path_buf()).or_insert_with(|| find_folder_cover(dir));
        if let Some((cover, accent)) = entry.clone() {
            track.cover = Some(cover);
            track.accent = accent;
        }
    }
    track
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
    let accent = fs::read(&best).ok().and_then(|b| dominant_color(&b));
    Some((best, accent))
}

fn parse_gain(s: &str) -> Option<f32> {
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

/// Cor "de destaque" da capa: média ponderada por saturação, para fugir de tons acinzentados.
pub fn dominant_color(bytes: &[u8]) -> Option<u32> {
    let img = image::load_from_memory(bytes).ok()?;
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
        assert_eq!(lib.by_path[&PathBuf::from("/c.mp3")], 2);
    }
}

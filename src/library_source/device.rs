//! Biblioteca do aparelho (MediaStore do Android): linhas da consulta → faixas.
//!
//! O MediaStore entrega a lista (sem percorrer pastas, o que no armazenamento com escopo é lento
//! e incompleto) e a data de modificação de cada arquivo. Faixas que não mudaram vêm do cache;
//! as novas ou alteradas são lidas uma vez com o lofty, como no desktop, porque ReplayGain, arte
//! embutida, coletânea, taxa e resolução não existem nas colunas do MediaStore. Se o lofty não
//! entender o arquivo, as colunas do MediaStore preenchem as tags.
//!
//! A consulta em si fica em `android.rs`; o resto é independente de plataforma (e testado).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use super::DeviceFilter;
use crate::library::{ScanProgress, Track, read_track};
use crate::watch::Update;

/// Uma faixa do MediaStore. A ordem dos campos é a de `AuroraLibrary.query` (Java).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: u64,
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
    pub mime: String,
    pub modified: u64,
    pub added: u64,
    pub size: u64,
    /// Pasta relativa ao armazenamento ("Music/Artista/Álbum/").
    pub relative_path: String,
    pub is_music: bool,
}

const FIELD: char = '\u{1f}';
const ROW: char = '\u{1e}';
const FIELDS: usize = 18;
/// O MediaStore põe isto no lugar de artista/álbum desconhecido.
const UNKNOWN: &str = "<unknown>";

/// Interpreta a resposta de `AuroraLibrary.query` (linhas inválidas são ignoradas).
pub fn parse_rows(text: &str) -> Vec<Row> {
    text.split(ROW).filter(|r| !r.is_empty()).filter_map(parse_row).collect()
}

fn parse_row(line: &str) -> Option<Row> {
    let f: Vec<&str> = line.split(FIELD).collect();
    if f.len() != FIELDS || f[1].is_empty() {
        return None;
    }
    let num = |s: &str| -> Option<u64> { s.trim().parse().ok() };
    let text = |s: &str| if s == UNKNOWN { String::new() } else { s.trim().to_string() };
    // TRACK codifica disco e faixa: 2005 = disco 2, faixa 5.
    let raw_track = num(f[8]).unwrap_or(0);
    let (disc_from_track, track) = (raw_track / 1000, raw_track % 1000);
    // DISC_NUMBER (Android 11+) vem como texto, às vezes "1/2".
    let disc = f[9].split('/').next().and_then(|d| d.trim().parse::<u32>().ok()).filter(|&d| d > 0);
    Some(Row {
        id: num(f[0])?,
        path: PathBuf::from(f[1]),
        title: f[2].trim().to_string(),
        artist: text(f[3]),
        album: text(f[4]),
        album_artist: text(f[5]),
        genre: text(f[6]),
        year: num(f[7]).and_then(|y| u16::try_from(y).ok()).filter(|&y| y > 0),
        track_no: (track > 0).then_some(track as u32),
        disc_no: disc.or((disc_from_track > 0).then_some(disc_from_track as u32)),
        duration_ms: num(f[10]).unwrap_or(0),
        bitrate: num(f[11]).map(|b| (b / 1000) as u32).filter(|&b| b > 0),
        mime: f[12].to_string(),
        modified: num(f[13]).unwrap_or(0),
        added: num(f[14]).unwrap_or(0),
        size: num(f[15]).unwrap_or(0),
        relative_path: f[16].to_string(),
        is_music: f[17].trim() != "0" && !f[17].trim().is_empty(),
    })
}

/// Pasta de topo de uma faixa, usada no filtro dos ajustes: "Music", "Download",
/// "Android/media/com.whatsapp" (as pastas de mídia de apps ficam separadas por app).
pub fn bucket(relative_path: &str) -> String {
    let parts: Vec<&str> = relative_path.split('/').filter(|p| !p.is_empty()).collect();
    let n = if parts.first() == Some(&"Android") { 3 } else { 1 };
    parts.iter().take(n).copied().collect::<Vec<_>>().join("/")
}

/// Pastas de topo da última consulta e quantas faixas cada uma tem (inclusive as excluídas).
static BUCKETS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

pub fn buckets() -> Vec<(String, usize)> {
    BUCKETS.lock().map(|b| b.clone()).unwrap_or_default()
}

fn record_buckets(rows: &[Row]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for r in rows {
        *counts.entry(bucket(&r.relative_path)).or_default() += 1;
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by_key(|(name, _)| crate::library::fold(name));
    if let Ok(mut b) = BUCKETS.lock() {
        *b = list;
    }
}

/// Consulta o MediaStore e aplica o filtro (`None` sem permissão ou fora do Android).
fn query(filter: &DeviceFilter) -> Option<Vec<Row>> {
    let rows = parse_rows(&super::android::query(filter.all_audio)?);
    record_buckets(&rows);
    Some(apply_filter(rows, filter))
}

pub fn apply_filter(rows: Vec<Row>, filter: &DeviceFilter) -> Vec<Row> {
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter(|r| !filter.excluded.contains(&bucket(&r.relative_path)))
        .filter(|r| crate::library::is_audio(&r.path) && seen.insert(r.path.clone()))
        .collect()
}

/// A faixa guardada ainda vale para esta linha (mesmo arquivo, sem mudanças).
fn is_fresh(t: &Track, row: &Row) -> bool {
    t.modified == row.modified && t.cover.as_ref().is_none_or(|c| c.exists())
}

/// Lê a faixa do arquivo e completa com o MediaStore o que as tags não trouxeram.
pub fn read_row(
    row: &Row,
    covers_dir: &Path,
    folder_covers: &mut HashMap<PathBuf, Option<(PathBuf, Option<u32>)>>,
) -> Track {
    let mut t = read_track(&row.path, row.modified, covers_dir, folder_covers);
    fill_from_row(&mut t, row);
    t
}

fn fill_from_row(t: &mut Track, row: &Row) {
    let untagged = t.artist.is_empty() && t.album.is_empty();
    if untagged && !row.title.is_empty() {
        t.title = row.title.clone();
    }
    let fill = |dst: &mut String, src: &String| {
        if dst.is_empty() {
            dst.clone_from(src);
        }
    };
    fill(&mut t.artist, &row.artist);
    // Sem tag de álbum o MediaStore usa o nome da pasta; serve como no "Álbum desconhecido".
    fill(&mut t.album, &row.album);
    fill(&mut t.album_artist, &row.album_artist);
    fill(&mut t.genre, &row.genre);
    t.year = t.year.or(row.year);
    t.track_no = t.track_no.or(row.track_no);
    t.disc_no = t.disc_no.or(row.disc_no);
    if t.duration_ms == 0 {
        t.duration_ms = row.duration_ms;
    }
    t.bitrate = t.bitrate.or(row.bitrate);
    t.media_id = Some(row.id);
    if t.added == 0 && row.added > 0 {
        t.added = row.added;
    }
}

/// Varredura completa: a lista do MediaStore, reaproveitando as faixas que não mudaram.
pub fn scan(filter: &DeviceFilter, previous: &HashMap<PathBuf, Track>, progress: &ScanProgress) -> Option<Vec<Track>> {
    let rows = query(filter)?;
    Some(build(rows, previous, progress, &crate::paths::covers_dir()))
}

pub fn build(rows: Vec<Row>, previous: &HashMap<PathBuf, Track>, progress: &ScanProgress, covers: &Path) -> Vec<Track> {
    progress.found.store(rows.len(), Ordering::Relaxed);
    let mut folder_covers = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if progress.cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let old = previous.get(&row.path);
        let track = match old {
            Some(t) if is_fresh(t, &row) => Track { media_id: Some(row.id), ..t.clone() },
            _ => {
                let mut t = read_row(&row, covers, &mut folder_covers);
                // Relida porque mudou: continua com a data em que entrou na biblioteca.
                if let Some(a) = old.map(|o| o.added).filter(|&a| a > 0) {
                    t.added = a;
                }
                t
            }
        };
        out.push(track);
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// Atualização incremental depois de um aviso do MediaStore: consulta de novo e compara com
/// as faixas atuais (`known`). Arquivos movidos mantêm o id do MediaStore.
pub fn compute_update(filter: &DeviceFilter, known: &[Track], covers: &Path) -> Update {
    match query(filter) {
        Some(rows) => diff(rows, known, covers),
        // Sem permissão (revogada): a próxima varredura resolve.
        None => Update::default(),
    }
}

pub fn diff(rows: Vec<Row>, known: &[Track], covers: &Path) -> Update {
    let by_path: HashMap<&Path, &Track> = known.iter().map(|t| (t.path.as_path(), t)).collect();
    let by_id: HashMap<u64, &Track> = known.iter().filter_map(|t| Some((t.media_id?, t))).collect();
    let present: HashSet<&Path> = rows.iter().map(|r| r.path.as_path()).collect();
    let mut up = Update::default();
    let mut folder_covers = HashMap::new();
    for row in &rows {
        match by_path.get(row.path.as_path()) {
            Some(t) if is_fresh(t, row) => continue,
            Some(_) => {}
            None => {
                if let Some(old) = by_id.get(&row.id).filter(|o| !present.contains(o.path.as_path())) {
                    up.renames.push((old.path.clone(), row.path.clone()));
                }
            }
        }
        up.upserts.push(read_row(row, covers, &mut folder_covers));
    }
    up.removed = known.iter().filter(|t| !present.contains(t.path.as_path())).map(|t| t.path.clone()).collect();
    up
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tagedit::tests::{temp_dir, write_wav};
    use crate::watch::merge_update;

    fn line(id: u64, path: &Path, title: &str, rel: &str, modified: u64) -> String {
        let p = path.display().to_string();
        let fields: [&str; FIELDS] = [
            &id.to_string(),
            &p,
            title,
            "<unknown>",
            "Pasta",
            "",
            "Rock",
            "2001",
            "2005",
            "",
            "61000",
            "320000",
            "audio/x-wav",
            &modified.to_string(),
            "1700000000",
            "1234",
            rel,
            "1",
        ];
        fields.join(&FIELD.to_string())
    }

    #[test]
    fn parses_mediastore_rows() {
        let text = format!(
            "{}{ROW}quebrada{ROW}{}{ROW}",
            line(7, Path::new("/s/Music/a.mp3"), "Título", "Music/Banda/", 99),
            line(8, Path::new(""), "sem caminho", "Music/", 1),
        );
        let rows = parse_rows(&text);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.id, r.title.as_str(), r.artist.as_str()), (7, "Título", ""));
        assert_eq!((r.disc_no, r.track_no, r.year), (Some(2), Some(5), Some(2001)));
        assert_eq!((r.duration_ms, r.bitrate, r.modified, r.added), (61000, Some(320), 99, 1_700_000_000));
        assert!(r.is_music);
        assert_eq!(bucket(&r.relative_path), "Music");
        assert_eq!(bucket("Android/media/com.whatsapp/WhatsApp/Media/"), "Android/media/com.whatsapp");
        assert_eq!(bucket(""), "");
    }

    #[test]
    fn filter_excludes_buckets_and_non_audio() {
        let row = |p: &str, rel: &str| Row { path: PathBuf::from(p), relative_path: rel.into(), ..Default::default() };
        let rows = vec![
            row("/s/Music/a.mp3", "Music/"),
            row("/s/Download/b.mp3", "Download/"),
            row("/s/Music/c.opus", "Music/"),
            row("/s/Music/a.mp3", "Music/"),
        ];
        let filter = DeviceFilter { excluded: vec!["Download".into()], ..Default::default() };
        let kept: Vec<PathBuf> = apply_filter(rows, &filter).into_iter().map(|r| r.path).collect();
        assert_eq!(kept, vec![PathBuf::from("/s/Music/a.mp3")]);
    }

    /// Varredura, reaproveitamento, faixa nova, movida (mesmo id) e apagada.
    #[test]
    fn scan_and_incremental_updates() {
        let dir = temp_dir("device-lib");
        let covers = dir.join(".covers");
        std::fs::create_dir_all(&covers).unwrap();
        let (a, b) = (dir.join("a.wav"), dir.join("b.wav"));
        write_wav(&a, 200);
        write_wav(&b, 300);
        let parse = |lines: &[String]| parse_rows(&lines.join(&ROW.to_string()));
        let rows = parse(&[line(1, &a, "Faixa A", "Music/", 10), line(2, &b, "Faixa B", "Music/", 10)]);

        let progress = ScanProgress::default();
        let tracks = build(rows.clone(), &HashMap::new(), &progress, &covers);
        assert_eq!(progress.done.load(Ordering::Relaxed), 2);
        let ta = tracks.iter().find(|t| t.path == a).unwrap();
        // WAV sem tags: título, álbum, gênero e ano vêm do MediaStore; a duração, do arquivo.
        assert_eq!((ta.title.as_str(), ta.album.as_str(), ta.genre.as_str()), ("Faixa A", "Pasta", "Rock"));
        assert_eq!((ta.year, ta.media_id, ta.added), (Some(2001), Some(1), 1_700_000_000));
        assert!(ta.duration_ms > 0 && ta.duration_ms < 1000, "{}", ta.duration_ms);

        // Nada mudou: nada a atualizar, e a varredura reaproveita o que foi calculado.
        assert!(diff(rows.clone(), &tracks, &covers).is_empty());
        let mut analyzed = tracks.clone();
        analyzed.iter_mut().for_each(|t| t.loudness_lufs = Some(-8.0));
        let previous: HashMap<PathBuf, Track> = analyzed.iter().map(|t| (t.path.clone(), t.clone())).collect();
        let again = build(rows, &previous, &progress, &covers);
        assert!(again.iter().all(|t| t.loudness_lufs == Some(-8.0)));

        // Faixa nova, "b" movida para outra pasta (mesmo id) e "a" apagada.
        let c = dir.join("c.wav");
        write_wav(&c, 400);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let b2 = dir.join("sub/b.wav");
        std::fs::rename(&b, &b2).unwrap();
        let rows = parse(&[line(2, &b2, "Faixa B", "Music/sub/", 10), line(3, &c, "Faixa C", "Music/", 20)]);
        let up = diff(rows, &analyzed, &covers);
        assert_eq!(up.renames, vec![(b.clone(), b2.clone())]);
        let mut removed = up.removed.clone();
        removed.sort();
        assert_eq!(removed, vec![a.clone(), b.clone()]);
        let merged = merge_update(analyzed, &up);
        let mut paths: Vec<&PathBuf> = merged.iter().map(|t| &t.path).collect();
        paths.sort();
        assert_eq!(paths, vec![&c, &b2]);
        // A movida leva o que o Aurora tinha calculado.
        assert_eq!(merged.iter().find(|t| t.path == b2).unwrap().loudness_lufs, Some(-8.0));
    }
}

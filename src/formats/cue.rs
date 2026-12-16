//! CUE sheets: um arquivo de áudio único (FLAC, WAV, DSD…) dividido em faixas.
//!
//! Cada faixa do CUE vira uma `Track` virtual na biblioteca. Como playlists, favoritos e
//! contagens são indexados por `PathBuf`, a faixa ganha um **caminho sintético estável**:
//!
//! ```text
//! <caminho do arquivo de áudio>#<número da faixa com 2 dígitos>
//! /Música/Álbum/CDImage.flac#03
//! ```
//!
//! Esse caminho nunca é aberto como arquivo: o áudio real fica em `Track::source_path`
//! (use `Track::file_path()`), e o trecho em `cue_start_ms`/`cue_end_ms`. A faixa do
//! arquivo inteiro some da biblioteca. Também lemos CUE embutido em FLAC (comentário
//! Vorbis `CUESHEET`).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::library::{self, Track};

/// Quadros de CD por segundo (unidade dos tempos `mm:ss:ff`).
const FRAMES_PER_SECOND: u64 = 75;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueSheet {
    pub title: String,
    pub performer: String,
    pub genre: String,
    pub year: Option<u16>,
    pub disc: Option<u32>,
    pub album_gain: Option<f32>,
    pub tracks: Vec<CueTrack>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueTrack {
    pub number: u32,
    /// Nome do arquivo como escrito no FILE.
    pub file: String,
    pub title: String,
    pub performer: String,
    /// INDEX 00 (início do pregap), em quadros de 1/75 s.
    pub pregap: Option<u64>,
    /// INDEX 01 (início da faixa), em quadros de 1/75 s.
    pub start: u64,
    pub gain: Option<f32>,
}

pub fn is_cue(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("cue"))
}

pub fn frames_to_ms(frames: u64) -> u64 {
    frames * 1000 / FRAMES_PER_SECOND
}

/// Caminho sintético da faixa `number` dentro de `audio`.
pub fn virtual_path(audio: &Path, number: u32) -> PathBuf {
    let mut s: OsString = audio.as_os_str().to_owned();
    s.push(format!("#{number:02}"));
    PathBuf::from(s)
}

/// Separa um caminho sintético em (arquivo real, número da faixa).
pub fn split_virtual(path: &Path) -> Option<(PathBuf, u32)> {
    let s = path.to_str()?;
    let (file, number) = s.rsplit_once('#')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) || !library::is_audio(Path::new(file)) {
        return None;
    }
    Some((PathBuf::from(file), number.parse().ok()?))
}

pub fn is_virtual(path: &Path) -> bool {
    split_virtual(path).is_some()
}

/// Texto do CUE: UTF-8 (com ou sem BOM) ou, se não for, Latin-1/Windows-1252.
pub fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Valor de um comando: entre aspas (podendo conter espaços) ou a primeira palavra.
/// Devolve também o resto da linha.
fn take_value(rest: &str) -> (String, &str) {
    let rest = rest.trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        match quoted.find('"') {
            Some(end) => (quoted[..end].to_string(), &quoted[end + 1..]),
            None => (quoted.trim_end().to_string(), ""),
        }
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        (rest[..end].to_string(), &rest[end..])
    }
}

/// Texto livre (TITLE/PERFORMER): aspas opcionais; sem aspas, vale a linha toda.
fn text_value(rest: &str) -> String {
    let rest = rest.trim();
    if rest.starts_with('"') { take_value(rest).0 } else { rest.to_string() }
}

fn parse_time(s: &str) -> Option<u64> {
    let mut parts = s.trim().split(':').map(|p| p.parse::<u64>().ok());
    let (m, sec, f) = (parts.next()??, parts.next()??, parts.next()??);
    (parts.next().is_none() && sec < 60 && f < FRAMES_PER_SECOND).then_some((m * 60 + sec) * FRAMES_PER_SECOND + f)
}

fn parse_gain(s: &str) -> Option<f32> {
    s.trim().trim_end_matches("dB").trim_end_matches("db").trim().parse().ok()
}

pub fn parse(text: &str) -> CueSheet {
    let mut sheet = CueSheet::default();
    let mut file = String::new();
    // Faixa em montagem: `None` também para faixas que não são de áudio (DATA).
    let mut current: Option<CueTrack> = None;
    let mut in_track = false;
    let finish = |t: Option<CueTrack>, sheet: &mut CueSheet| sheet.tracks.extend(t);
    let mut has_index01 = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match cmd.to_ascii_uppercase().as_str() {
            "FILE" => file = take_value(rest).0,
            "TRACK" => {
                if !has_index01 && let Some(t) = current.as_mut() {
                    t.start = t.pregap.unwrap_or(0);
                }
                finish(current.take(), &mut sheet);
                has_index01 = false;
                in_track = true;
                let mut words = rest.split_whitespace();
                let number = words.next().and_then(|n| n.parse().ok());
                let audio = words.next().is_none_or(|k| k.eq_ignore_ascii_case("AUDIO"));
                current = match number {
                    Some(number) if audio => Some(CueTrack { number, file: file.clone(), ..Default::default() }),
                    _ => None,
                };
            }
            "TITLE" if in_track => {
                if let Some(t) = current.as_mut() {
                    t.title = text_value(rest);
                }
            }
            "TITLE" => sheet.title = text_value(rest),
            "PERFORMER" if in_track => {
                if let Some(t) = current.as_mut() {
                    t.performer = text_value(rest);
                }
            }
            "PERFORMER" => sheet.performer = text_value(rest),
            "INDEX" => {
                let Some(t) = current.as_mut() else { continue };
                let mut words = rest.split_whitespace();
                let (Some(n), Some(time)) = (words.next(), words.next().and_then(parse_time)) else { continue };
                match n.parse::<u32>() {
                    Ok(0) => t.pregap = Some(time),
                    Ok(1) => {
                        t.start = time;
                        // Em CUEs com vários arquivos, o FILE pode vir entre o INDEX 00 e o 01.
                        t.file = file.clone();
                        has_index01 = true;
                    }
                    _ => {}
                }
            }
            "REM" => {
                let (key, value) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
                let value = text_value(value);
                match key.to_ascii_uppercase().as_str() {
                    "GENRE" if !in_track => sheet.genre = value,
                    "DATE" if !in_track => sheet.year = value.get(..4).and_then(|y| y.parse().ok()),
                    "DISCNUMBER" if !in_track => sheet.disc = value.split('/').next().and_then(|d| d.trim().parse().ok()),
                    "REPLAYGAIN_ALBUM_GAIN" => sheet.album_gain = parse_gain(&value),
                    "REPLAYGAIN_TRACK_GAIN" => {
                        if let Some(t) = current.as_mut() {
                            t.gain = parse_gain(&value);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if !has_index01 && let Some(t) = current.as_mut() {
        t.start = t.pregap.unwrap_or(0);
    }
    finish(current.take(), &mut sheet);
    sheet
}

/// CUE embutido num FLAC (comentário Vorbis `CUESHEET`).
pub fn embedded(path: &Path) -> Option<CueSheet> {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::flac::FlacFile;
    let mut file = fs::File::open(path).ok()?;
    let flac = FlacFile::read_from(&mut file, ParseOptions::new().read_properties(false).read_cover_art(false)).ok()?;
    let text = flac.vorbis_comments()?.get("CUESHEET")?;
    let sheet = parse(text);
    (!sheet.tracks.is_empty()).then_some(sheet)
}

/// Monta as faixas virtuais de `audio` a partir das faixas do CUE que apontam para ele.
/// `base` é a leitura normal do arquivo inteiro (formato, capa, duração…).
pub fn build_tracks(base: &Track, sheet: &CueSheet, tracks: &[CueTrack], audio: &Path, modified: u64) -> Vec<Track> {
    // Um FILE com uma única faixa começando no zero é só um arquivo comum.
    if tracks.is_empty() || (tracks.len() == 1 && tracks[0].start == 0) {
        return Vec::new();
    }
    let or = |a: &str, b: &str| if a.trim().is_empty() { b.to_string() } else { a.trim().to_string() };
    tracks
        .iter()
        .enumerate()
        .map(|(i, ct)| {
            let start = frames_to_ms(ct.start);
            let end = tracks.get(i + 1).map(|n| frames_to_ms(n.start)).filter(|&e| e > start);
            let duration_ms = match end {
                Some(e) => e - start,
                None => base.duration_ms.saturating_sub(start),
            };
            Track {
                path: virtual_path(audio, ct.number),
                source_path: Some(audio.to_path_buf()),
                cue_start_ms: Some(start),
                cue_end_ms: end,
                title: or(&ct.title, &format!("Faixa {:02}", ct.number)),
                artist: or(&ct.performer, &or(&sheet.performer, &base.artist)),
                album: or(&sheet.title, &base.album),
                album_artist: or(&sheet.performer, &base.album_artist),
                genre: or(&sheet.genre, &base.genre),
                year: sheet.year.or(base.year),
                track_no: Some(ct.number),
                disc_no: sheet.disc.or(base.disc_no),
                duration_ms,
                // O ganho do arquivo inteiro equivale ao do álbum.
                replay_gain_db: ct.gain,
                replay_gain_album_db: sheet.album_gain.or(base.replay_gain_album_db).or(base.replay_gain_db),
                peak: None,
                loudness_lufs: None,
                analyzed: false,
                modified,
                search_key: String::new(),
                ..base.clone()
            }
        })
        .collect()
}

fn mtime(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Acha o arquivo de áudio citado num FILE: o caminho exato, o mesmo nome sem diferenciar
/// maiúsculas ou o mesmo nome com outra extensão (CUE gerado para .wav e áudio em .flac).
fn resolve(dir: &Path, name: &str, audio: &HashSet<&Path>) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let direct = dir.join(&name);
    if audio.contains(direct.as_path()) {
        return Some(direct);
    }
    let wanted = Path::new(&name);
    let file_name = wanted.file_name()?.to_str()?.to_lowercase();
    let stem = wanted.file_stem()?.to_str()?.to_lowercase();
    let candidates: Vec<&Path> = audio.iter().copied().filter(|p| p.parent() == Some(dir)).collect();
    let lower = |p: &Path, f: fn(&Path) -> Option<&std::ffi::OsStr>| f(p).and_then(|s| s.to_str()).map(str::to_lowercase);
    candidates
        .iter()
        .find(|p| lower(p, Path::file_name).as_deref() == Some(file_name.as_str()))
        .or_else(|| candidates.iter().find(|p| lower(p, Path::file_stem).as_deref() == Some(stem.as_str())))
        .map(|p| p.to_path_buf())
}

/// O que a varredura precisa saber sobre CUEs: folhas externas por arquivo de áudio e
/// as faixas virtuais da varredura anterior (para reaproveitar sem reler).
#[derive(Default)]
pub struct CueIndex {
    sheets: HashMap<PathBuf, (CueSheet, Vec<CueTrack>, u64)>,
    previous: HashMap<PathBuf, Vec<Track>>,
}

impl CueIndex {
    pub fn new(cue_files: &[PathBuf], audio_files: &[PathBuf], previous: &HashMap<PathBuf, Track>) -> Self {
        let audio: HashSet<&Path> = audio_files.iter().map(|p| p.as_path()).collect();
        let mut sheets = HashMap::new();
        for cue in cue_files {
            let Ok(bytes) = fs::read(cue) else { continue };
            let sheet = parse(&decode_text(&bytes));
            let Some(dir) = cue.parent() else { continue };
            let cue_mtime = mtime(cue);
            let mut by_file: Vec<(String, Vec<CueTrack>)> = Vec::new();
            for t in &sheet.tracks {
                match by_file.iter_mut().find(|(f, _)| *f == t.file) {
                    Some((_, list)) => list.push(t.clone()),
                    None => by_file.push((t.file.clone(), vec![t.clone()])),
                }
            }
            for (name, tracks) in by_file {
                match resolve(dir, &name, &audio) {
                    Some(path) => {
                        sheets.entry(path).or_insert_with(|| (sheet.clone(), tracks, cue_mtime));
                    }
                    None => log::debug!("CUE {}: arquivo “{name}” não encontrado", cue.display()),
                }
            }
        }
        let mut prev: HashMap<PathBuf, Vec<Track>> = HashMap::new();
        for t in previous.values() {
            if let Some(src) = &t.source_path {
                prev.entry(src.clone()).or_default().push(t.clone());
            }
        }
        for list in prev.values_mut() {
            list.sort_by_key(|t| t.track_no);
        }
        CueIndex { sheets, previous: prev }
    }

    /// Faixas de `path` se ele for (ou puder ser) dividido por um CUE; `None` = arquivo comum,
    /// que segue o caminho normal da varredura. `read` lê o arquivo inteiro.
    ///
    /// Para saber se as faixas da varredura anterior ainda valem, a data guardada nelas é
    /// `max(áudio, .cue) + 1` com CUE externo e a do próprio áudio com CUE embutido.
    pub fn expand(
        &self,
        path: &Path,
        modified: u64,
        previous_whole: Option<&Track>,
        read: impl FnOnce() -> Track,
    ) -> Option<Vec<Track>> {
        let external = self.sheets.get(path);
        let stamp = external.map_or(modified, |(_, _, cue)| modified.max(*cue) + 1);
        if let Some(prev) = self.previous.get(path)
            && prev.iter().all(|t| t.modified == stamp && t.cover.as_ref().is_none_or(|c| c.exists()))
        {
            return Some(prev.clone());
        }
        if external.is_none() {
            let is_flac = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("flac"));
            if !is_flac || previous_whole.is_some_and(|t| t.modified == modified) {
                return None;
            }
        }
        let base = read();
        let tracks = match external {
            Some((sheet, tracks, _)) => build_tracks(&base, sheet, tracks, path, stamp),
            None => match embedded(path) {
                Some(sheet) => build_tracks(&base, &sheet, &sheet.tracks, path, stamp),
                None => Vec::new(),
            },
        };
        Some(if tracks.is_empty() { vec![base] } else { tracks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = "\u{feff}REM GENRE \"Progressive Rock\"
REM DATE 1973
REM DISCNUMBER 1/2
REM COMMENT \"ExactAudioCopy v1.6\"
REM REPLAYGAIN_ALBUM_GAIN -7.25 dB
PERFORMER \"Pink Floyd\"
TITLE \"The Dark Side of the Moon\"
FILE \"Pink Floyd - DSOTM.wav\" WAVE
  TRACK 01 AUDIO
    TITLE \"Speak to Me\"
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE \"Breathe (In the Air)\"
    PERFORMER \"Pink Floyd feat. Ninguém\"
    REM REPLAYGAIN_TRACK_GAIN -6.10 dB
    INDEX 00 01:05:70
    INDEX 01 01:07:00
  TRACK 03 AUDIO
    TITLE On the Run
    INDEX 01 03:50:37
";

    #[test]
    fn parses_album_and_tracks() {
        let s = parse(SHEET);
        assert_eq!(s.title, "The Dark Side of the Moon");
        assert_eq!(s.performer, "Pink Floyd");
        assert_eq!(s.genre, "Progressive Rock");
        assert_eq!(s.year, Some(1973));
        assert_eq!(s.disc, Some(1));
        assert_eq!(s.album_gain, Some(-7.25));
        assert_eq!(s.tracks.len(), 3);
        let t = &s.tracks[1];
        assert_eq!(t.number, 2);
        assert_eq!(t.file, "Pink Floyd - DSOTM.wav");
        assert_eq!(t.title, "Breathe (In the Air)");
        assert_eq!(t.performer, "Pink Floyd feat. Ninguém");
        assert_eq!(t.pregap, Some((60 + 5) * 75 + 70));
        assert_eq!(t.start, 67 * 75);
        assert_eq!(t.gain, Some(-6.10));
        assert_eq!(s.tracks[2].title, "On the Run");
        assert_eq!(frames_to_ms(s.tracks[2].start), 230_000 + 37 * 1000 / 75);
    }

    #[test]
    fn handles_multiple_files_and_data_tracks() {
        let s = parse(
            "FILE \"a.flac\" WAVE\nTRACK 1 AUDIO\nINDEX 01 00:00:00\nTRACK 2 AUDIO\nINDEX 00 04:00:00\n\
             FILE \"b.flac\" WAVE\nINDEX 01 00:00:00\nTRACK 3 MODE1/2352\nINDEX 01 10:00:00\n",
        );
        assert_eq!(s.tracks.len(), 2);
        assert_eq!(s.tracks[0].file, "a.flac");
        // O FILE entre INDEX 00 e INDEX 01 vale para a faixa.
        assert_eq!(s.tracks[1].file, "b.flac");
        assert_eq!(s.tracks[1].start, 0);
    }

    #[test]
    fn decodes_latin1() {
        let bytes = b"TITLE \"Can\xe7\xe3o\"\n";
        assert_eq!(parse(&decode_text(bytes)).title, "Canção");
    }

    #[test]
    fn virtual_paths_round_trip() {
        let audio = Path::new("/música/Álbum #2/CDImage.flac");
        let v = virtual_path(audio, 3);
        assert_eq!(v, Path::new("/música/Álbum #2/CDImage.flac#03"));
        assert_eq!(split_virtual(&v), Some((audio.to_path_buf(), 3)));
        assert!(!is_virtual(audio));
        assert!(!is_virtual(Path::new("/x/notas#1.txt")));
    }

    #[test]
    fn builds_virtual_tracks_with_boundaries() {
        let s = parse(SHEET);
        let base = Track {
            path: "/a/x.flac".into(),
            title: "x".into(),
            format: "FLAC".into(),
            duration_ms: 300_000,
            replay_gain_db: Some(-7.0),
            sample_rate: Some(44_100),
            ..Default::default()
        };
        let audio = Path::new("/a/x.flac");
        let tracks = build_tracks(&base, &s, &s.tracks, audio, 9);
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].path, Path::new("/a/x.flac#01"));
        assert_eq!(tracks[0].file_path(), audio);
        assert_eq!(tracks[0].cue_start_ms, Some(0));
        assert_eq!(tracks[0].cue_end_ms, Some(67_000));
        assert_eq!(tracks[0].duration_ms, 67_000);
        assert_eq!(tracks[0].artist, "Pink Floyd");
        assert_eq!(tracks[1].artist, "Pink Floyd feat. Ninguém");
        assert_eq!(tracks[1].album, "The Dark Side of the Moon");
        assert_eq!(tracks[1].replay_gain_db, Some(-6.10));
        assert_eq!(tracks[0].replay_gain_album_db, Some(-7.25));
        assert_eq!(tracks[2].cue_end_ms, None);
        assert_eq!(tracks[2].duration_ms, 300_000 - 230_493);
        assert_eq!(tracks[2].format, "FLAC");
        assert_eq!(tracks[2].modified, 9);
        let media = tracks[1].media();
        assert_eq!(media.file, audio);
        assert_eq!(media.start.as_millis(), 67_000);
        assert_eq!(media.end.map(|e| e.as_millis()), Some(230_493));
        // Arquivo com uma faixa só, começando no zero: fica como arquivo comum.
        assert!(build_tracks(&base, &s, &s.tracks[..1], audio, 9).is_empty());
    }

    #[test]
    fn resolves_files_loosely() {
        let files = [PathBuf::from("/m/a/CDImage.FLAC"), PathBuf::from("/m/a/other.mp3"), PathBuf::from("/m/b/x.flac")];
        let set: HashSet<&Path> = files.iter().map(|p| p.as_path()).collect();
        let dir = Path::new("/m/a");
        assert_eq!(resolve(dir, "cdimage.flac", &set), Some(files[0].clone()));
        assert_eq!(resolve(dir, "CDImage.wav", &set), Some(files[0].clone()));
        assert_eq!(resolve(dir, "C:\\rips\\CDImage.wav", &set), Some(files[0].clone()));
        assert_eq!(resolve(dir, "x.flac", &set), None);
    }
}

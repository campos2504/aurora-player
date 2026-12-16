//! Metadados da internet: letras (LRCLIB) e capas (iTunes Search; MusicBrainz + Cover Art Archive).
//!
//! As funções de rede são bloqueantes e devem rodar no executor de segundo plano. Só são enviados
//! artista, álbum, título e duração. Erros de rede viram `log::warn` e nunca chegam à interface.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::library::{Track, dominant_color, fnv1a, fold};
use crate::paths;

const TIMEOUT: Duration = Duration::from_secs(8);
/// Depois de quanto tempo um "não encontrado" pode ser buscado de novo.
pub const RETRY_SECS: u64 = 7 * 24 * 60 * 60;
/// Tolerância de duração ao comparar com os resultados do LRCLIB.
const DURATION_TOLERANCE_SECS: f64 = 3.0;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

pub fn user_agent() -> String {
    format!("Aurora/{} (https://github.com/campos2504/aurora-player)", env!("CARGO_PKG_VERSION"))
}

pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        // ring compila sem CMake/NASM em todos os sistemas; a falta de troca de chaves pós-quântica
        // (motivo da depreciação) não importa para buscar letras e capas públicas.
        #[allow(deprecated)]
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .user_agent(user_agent())
            .tls_config(tls)
            .build()
            .new_agent()
    })
}

pub use crate::clock::now_secs;

// ───────────────────────────── normalização ─────────────────────────────

/// Forma comparável de um nome: sem acentos, sem trechos entre parênteses/colchetes
/// ("(Remastered 2011)", "[Deluxe]"), só letras e números e sem "the " inicial.
pub fn normalize(s: &str) -> String {
    let folded = fold(s);
    let mut stripped = String::with_capacity(folded.len());
    let mut depth = 0usize;
    for c in folded.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => stripped.push(c),
            _ => {}
        }
    }
    let clean = |s: &str| {
        let s: String = s.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        s.strip_prefix("the ").map(str::to_string).unwrap_or(s)
    };
    let out = clean(&stripped);
    // Nome inteiro entre parênteses: melhor manter do que ficar vazio.
    if out.is_empty() { clean(&folded) } else { out }
}

/// Quão bem dois nomes batem; a ordem das variantes é a de preferência.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameMatch {
    Exact,
    Contains,
}

/// Palavra que indica outro lançamento/gravação ("Vol. 2", "Live", "Remix"…), mesmo entre
/// parênteses. Anos (4 dígitos) não contam: "(Remastered 2011)" é a mesma obra.
fn is_release_marker(word: &str) -> bool {
    const MARKERS: &str = "vol volume volumes pt part parte ii iii iv vi vii viii ix live vivo demo demos remix \
        remixes remixed acoustic acustico unplugged instrumental karaoke reprise cover tribute";
    MARKERS.split_whitespace().any(|m| m == word) || (word.len() <= 2 && word.chars().all(|c| c.is_ascii_digit()))
}

/// Palavras que podem sobrar quando um nome de uma palavra só está contido no outro.
fn is_edition_word(word: &str) -> bool {
    const EDITION: &str = "deluxe edition edicao remastered remaster remasterizado expanded expandida \
        anniversary bonus special especial version versao original album ep single mono stereo";
    EDITION.split_whitespace().any(|m| m == word) || (word.len() == 4 && word.chars().all(|c| c.is_ascii_digit()))
}

fn release_markers(s: &str) -> Vec<String> {
    let mut words: Vec<String> = fold(s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && is_release_marker(w))
        .map(str::to_string)
        .collect();
    words.sort();
    words.dedup();
    words
}

/// Compara dois nomes: iguais depois de normalizados, ou um contido no outro como palavras
/// inteiras. Nomes que indicam lançamentos diferentes ("Greatest Hits" × "Greatest Hits Vol. 2",
/// "Song" × "Song (Live)") não batem; um nome de uma palavra só ("Love") só bate contido em
/// outro se o que sobra for indicação de edição ("Love (Deluxe)" sim, "Love Song" não).
pub fn name_match(a: &str, b: &str) -> Option<NameMatch> {
    let (na, nb) = (normalize(a), normalize(b));
    if na.is_empty() || nb.is_empty() || release_markers(a) != release_markers(b) {
        return None;
    }
    if na == nb {
        return Some(NameMatch::Exact);
    }
    let (short, long) = if na.len() <= nb.len() { (&na, &nb) } else { (&nb, &na) };
    if short.len() < 3 {
        return None;
    }
    let padded = format!(" {long} ");
    let at = padded.find(&format!(" {short} "))?;
    if !short.contains(' ') {
        let rest = format!("{} {}", &padded[..at], &padded[at + short.len() + 1..]);
        if !rest.split_whitespace().all(is_edition_word) {
            return None;
        }
    }
    Some(NameMatch::Contains)
}

pub fn names_match(a: &str, b: &str) -> bool {
    name_match(a, b).is_some()
}

fn artist_parts(s: &str) -> Vec<String> {
    let mut s = format!(" {} ", fold(s));
    for sep in [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " with ", " and ", " e ", " x ", " vs. ", " vs "] {
        s = s.replace(sep, ",");
    }
    s.split([',', '&', ';', '/', '+']).map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect()
}

/// Artistas batem pelo nome inteiro ou por qualquer participante ("A & B", "A feat. B").
/// Bater só por um participante conta como `Contains`.
pub fn artist_match(a: &str, b: &str) -> Option<NameMatch> {
    if let Some(m) = name_match(a, b) {
        return Some(m);
    }
    let (pa, pb) = (artist_parts(a), artist_parts(b));
    pa.iter().any(|x| pb.iter().any(|y| names_match(x, y))).then_some(NameMatch::Contains)
}

pub fn artists_match(a: &str, b: &str) -> bool {
    artist_match(a, b).is_some()
}

/// Coletâneas: o "artista" não identifica o álbum.
pub fn is_various(artist: &str) -> bool {
    matches!(
        normalize(artist).as_str(),
        "various artists" | "various" | "va" | "varios artistas" | "varios" | "diversos" | "diversos artistas"
    )
}

// ───────────────────────────── letras (LRCLIB) ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct LyricsQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u64,
}

impl LyricsQuery {
    /// Só busca faixas com título e artista nas tags.
    pub fn from_track(t: &Track) -> Option<Self> {
        let artist = if t.artist.trim().is_empty() { t.album_artist.trim() } else { t.artist.trim() };
        if t.title.trim().is_empty() || artist.is_empty() {
            return None;
        }
        Some(Self {
            title: t.title.trim().to_string(),
            artist: artist.to_string(),
            album: t.album.trim().to_string(),
            duration_secs: (t.duration_ms + 500) / 1000,
        })
    }

    fn cache_key(&self) -> u64 {
        fnv1a(fold(&format!("{}\u{1f}{}\u{1f}{}", self.artist, self.title, self.album)).as_bytes())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LrclibRecord {
    pub track_name: Option<String>,
    pub artist_name: Option<String>,
    pub album_name: Option<String>,
    pub duration: Option<f64>,
    pub instrumental: bool,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

impl LrclibRecord {
    /// Letra sincronizada quando houver; senão a letra simples.
    pub fn text(&self) -> Option<String> {
        let non_empty = |s: &Option<String>| s.as_ref().filter(|s| !s.trim().is_empty()).cloned();
        non_empty(&self.synced_lyrics).or_else(|| non_empty(&self.plain_lyrics))
    }

    fn duration_ok(&self, q: &LyricsQuery) -> bool {
        match self.duration {
            Some(d) if q.duration_secs > 0 && d > 0.0 => (d - q.duration_secs as f64).abs() <= DURATION_TOLERANCE_SECS,
            _ => true,
        }
    }
}

/// Melhor resultado da busca do LRCLIB: título e artista batendo, duração dentro da tolerância,
/// preferindo título e artista exatos, depois letras sincronizadas e a duração mais próxima.
pub fn best_lrclib(records: &[LrclibRecord], q: &LyricsQuery) -> Option<String> {
    records
        .iter()
        .filter(|r| r.text().is_some() && r.duration_ok(q))
        .filter_map(|r| {
            let title = name_match(r.track_name.as_deref()?, &q.title)?;
            let artist = artist_match(r.artist_name.as_deref()?, &q.artist)?;
            Some((title, artist, r))
        })
        .min_by_key(|&(title, artist, r)| {
            let unsynced = r.synced_lyrics.as_ref().is_none_or(|s| s.trim().is_empty());
            let diff = r.duration.map_or(u64::MAX, |d| ((d - q.duration_secs as f64).abs() * 1000.0) as u64);
            (title, artist, unsynced, diff)
        })
        .and_then(|(_, _, r)| r.text())
}

fn lyrics_cache_dir() -> PathBuf {
    let dir = paths::cache_dir().join("lyrics");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn lyrics_cache_files(q: &LyricsQuery) -> (PathBuf, PathBuf) {
    let dir = lyrics_cache_dir();
    let key = q.cache_key();
    (dir.join(format!("{key:016x}.lrc")), dir.join(format!("{key:016x}.none")))
}

/// Resultado em cache: `Some(Some(letra))`, `Some(None)` = "não encontrada" recente, `None` = sem cache.
pub fn cached_lyrics(q: &LyricsQuery) -> Option<Option<String>> {
    let (found, missing) = lyrics_cache_files(q);
    if let Ok(text) = fs::read_to_string(&found)
        && !text.trim().is_empty()
    {
        return Some(Some(text));
    }
    let age = fs::metadata(&missing).and_then(|m| m.modified()).ok()?.elapsed().unwrap_or_default();
    (age.as_secs() < RETRY_SECS).then_some(None)
}

/// Letra (LRC ou texto puro) para a faixa: do cache em disco ou do LRCLIB.
pub fn fetch_lyrics(q: &LyricsQuery) -> Option<String> {
    if let Some(hit) = cached_lyrics(q) {
        return hit;
    }
    let (found, missing) = lyrics_cache_files(q);
    match lrclib_lookup(q) {
        Ok(Some(text)) => {
            let _ = fs::write(&found, &text);
            let _ = fs::remove_file(&missing);
            Some(text)
        }
        Ok(None) => {
            let _ = fs::write(&missing, now_secs().to_string());
            None
        }
        Err(err) => {
            log::warn!("LRCLIB: falha ao buscar “{} – {}”: {err}", q.artist, q.title);
            None
        }
    }
}

fn json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ureq::Error> {
    serde_json::from_str(text).map_err(|e| ureq::Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))
}

fn lrclib_lookup(q: &LyricsQuery) -> Result<Option<String>, ureq::Error> {
    // 1) Correspondência exata (exige álbum e duração).
    if !q.album.is_empty() && q.duration_secs > 0 {
        let res = agent()
            .get("https://lrclib.net/api/get")
            .query("artist_name", &q.artist)
            .query("track_name", &q.title)
            .query("album_name", &q.album)
            .query("duration", q.duration_secs.to_string())
            .call();
        match res {
            Ok(mut resp) => {
                let rec: LrclibRecord = json(&resp.body_mut().read_to_string()?)?;
                if let Some(text) = rec.text().filter(|_| rec.duration_ok(q)) {
                    return Ok(Some(text));
                }
            }
            Err(ureq::Error::StatusCode(404)) => {}
            Err(err) => return Err(err),
        }
    }
    // 2) Busca aproximada.
    let body = agent()
        .get("https://lrclib.net/api/search")
        .query("track_name", &q.title)
        .query("artist_name", &q.artist)
        .call()?
        .body_mut()
        .read_to_string()?;
    let records: Vec<LrclibRecord> = json(&body)?;
    Ok(best_lrclib(&records, q))
}

// ───────────────────────────── capas ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct CoverQuery {
    pub album: String,
    pub artist: String,
    /// Faixas do álbum na biblioteca: desempata entre edições com o mesmo nome.
    pub track_count: Option<u32>,
}

impl CoverQuery {
    /// Álbuns sem nome não são buscados.
    pub fn from_track(t: &Track) -> Option<Self> {
        let artist = if t.album_artist.trim().is_empty() { t.artist.trim() } else { t.album_artist.trim() };
        if t.album.trim().is_empty() || artist.is_empty() {
            return None;
        }
        Some(Self { album: t.album.trim().to_string(), artist: artist.to_string(), track_count: None })
    }

    fn various(&self) -> bool {
        is_various(&self.artist)
    }

    fn artist_score(&self, candidate: &str) -> Option<NameMatch> {
        if self.various() {
            (is_various(candidate) || candidate.is_empty()).then_some(NameMatch::Exact)
        } else {
            artist_match(candidate, &self.artist)
        }
    }

    /// Nota de um candidato (menor é melhor), ou `None` se álbum ou artista não batem.
    fn score(&self, title: &str, artist: &str) -> Option<(NameMatch, NameMatch)> {
        Some((name_match(title, &self.album)?, self.artist_score(artist)?))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ItunesAlbum {
    pub collection_name: Option<String>,
    pub artist_name: Option<String>,
    pub artwork_url100: Option<String>,
    pub track_count: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ItunesResponse {
    pub results: Vec<ItunesAlbum>,
}

/// URL da arte grande (1200 px) do resultado do iTunes que melhor bate com álbum e artista:
/// nome exato antes de contido, artista exato antes de parcial, depois o número de faixas
/// mais próximo; empates ficam com a ordem de relevância do iTunes.
pub fn best_itunes(results: &[ItunesAlbum], q: &CoverQuery) -> Option<String> {
    let (_, r) = results
        .iter()
        .filter(|r| r.artwork_url100.is_some())
        .filter_map(|r| {
            let (title, artist) = q.score(r.collection_name.as_deref()?, r.artist_name.as_deref().unwrap_or(""))?;
            let tracks = match (q.track_count, r.track_count) {
                (Some(a), Some(b)) => a.abs_diff(b),
                _ => u32::MAX,
            };
            Some(((title, artist, tracks), r))
        })
        .min_by_key(|(score, _)| *score)?;
    r.artwork_url100.as_ref().map(|u| u.replace("100x100bb", "1200x1200bb"))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbCredit {
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbReleaseGroup {
    pub id: String,
    pub title: String,
    pub score: Option<u32>,
    #[serde(rename = "artist-credit")]
    pub artist_credit: Vec<MbCredit>,
}

impl MbReleaseGroup {
    /// Artistas do crédito, separados por " & ".
    pub fn credit(&self) -> String {
        self.artist_credit.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" & ")
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbResponse {
    #[serde(rename = "release-groups")]
    pub release_groups: Vec<MbReleaseGroup>,
}

/// IDs (até 3) dos release groups do MusicBrainz que batem com álbum e artista: os de nome e
/// artista exatos primeiro, depois na ordem de relevância.
pub fn best_musicbrainz(groups: &[MbReleaseGroup], q: &CoverQuery) -> Vec<String> {
    let mut found: Vec<_> = groups
        .iter()
        .filter(|g| !g.id.is_empty() && g.score.is_none_or(|s| s >= 60))
        .filter_map(|g| Some((q.score(&g.title, &g.credit())?, g)))
        .collect();
    found.sort_by_key(|(score, _)| *score);
    found.into_iter().take(3).map(|(_, g)| g.id.clone()).collect()
}

/// Bytes da capa do álbum (iTunes primeiro, depois MusicBrainz/Cover Art Archive).
/// `Ok(None)` = nada encontrado; `Err` = falha de rede (vale tentar de novo depois).
pub fn fetch_cover(q: &CoverQuery) -> Result<Option<Vec<u8>>, ureq::Error> {
    let itunes = itunes_cover(q);
    match &itunes {
        Ok(Some(_)) => return itunes,
        Ok(None) => {}
        Err(err) => log::warn!("iTunes: falha ao buscar capa de “{}”: {err}", q.album),
    }
    match musicbrainz_cover(q) {
        Ok(Some(bytes)) => Ok(Some(bytes)),
        Ok(None) => itunes,
        Err(err) => {
            log::warn!("MusicBrainz: falha ao buscar capa de “{}”: {err}", q.album);
            // Só conta como "não encontrada" se nenhuma das fontes falhou.
            itunes.and(Err(err))
        }
    }
}

pub(crate) fn download(url: &str) -> Result<Vec<u8>, ureq::Error> {
    agent().get(url).call()?.body_mut().with_config().limit(MAX_IMAGE_BYTES).read_to_vec()
}

/// Baixa uma imagem (com o mesmo limite de tamanho); `None` se falhar ou não for imagem.
pub fn download_image(url: &str) -> Option<Vec<u8>> {
    let bytes = download(url).ok()?;
    image::guess_format(&bytes).ok()?;
    Some(bytes)
}

fn itunes_cover(q: &CoverQuery) -> Result<Option<Vec<u8>>, ureq::Error> {
    let term = if q.various() { q.album.clone() } else { format!("{} {}", q.artist, q.album) };
    let body = agent()
        .get("https://itunes.apple.com/search")
        .query("term", &term)
        .query("entity", "album")
        .query("limit", "10")
        .call()?
        .body_mut()
        .read_to_string()?;
    let resp: ItunesResponse = json(&body)?;
    let Some(url) = best_itunes(&resp.results, q) else { return Ok(None) };
    match download(&url) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// O MusicBrainz pede no máximo 1 requisição por segundo.
fn musicbrainz_throttle() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = *last {
        let wait = Duration::from_millis(1100).saturating_sub(at.elapsed());
        std::thread::sleep(wait);
    }
    *last = Some(Instant::now());
}

fn lucene_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Busca Lucene do MusicBrainz por `field` (ex.: `release`, `releasegroup`) e artista;
/// artista vazio ou "Vários artistas" fica de fora da busca.
pub(crate) fn musicbrainz_query(field: &str, album: &str, artist: &str) -> String {
    if artist.is_empty() || is_various(artist) {
        format!("{field}:\"{}\"", lucene_escape(album))
    } else {
        format!("{field}:\"{}\" AND artist:\"{}\"", lucene_escape(album), lucene_escape(artist))
    }
}

/// GET em JSON no MusicBrainz, respeitando 1 req/s e com uma nova tentativa no 503.
pub(crate) fn musicbrainz_get(url: &str, query: &[(&str, &str)]) -> Result<String, ureq::Error> {
    let call = || {
        musicbrainz_throttle();
        let mut req = agent().get(url).query("fmt", "json");
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        req.call()
    };
    // 503 = limite de requisições do MusicBrainz: espera um pouco e tenta mais uma vez.
    let mut resp = match call() {
        Err(ureq::Error::StatusCode(503)) => {
            std::thread::sleep(Duration::from_secs(2));
            call()?
        }
        other => other?,
    };
    resp.body_mut().read_to_string()
}

fn musicbrainz_cover(q: &CoverQuery) -> Result<Option<Vec<u8>>, ureq::Error> {
    let query = musicbrainz_query("releasegroup", &q.album, &q.artist);
    let body = musicbrainz_get("https://musicbrainz.org/ws/2/release-group/", &[("query", &query), ("limit", "10")])?;
    let resp: MbResponse = json(&body)?;
    for id in best_musicbrainz(&resp.release_groups, q) {
        match download(&format!("https://coverartarchive.org/release-group/{id}/front-1200")) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(ureq::Error::StatusCode(404)) => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

/// Grava a imagem na pasta de capas (nome pelo hash) e calcula a cor de destaque.
/// `None` se os bytes não forem uma imagem válida.
pub fn save_cover(bytes: &[u8]) -> Option<(PathBuf, Option<u32>)> {
    let format = image::guess_format(bytes).ok()?;
    let accent = dominant_color(bytes)?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::WebP => "webp",
        _ => "jpg",
    };
    let target = paths::covers_dir().join(format!("{:016x}.{ext}", fnv1a(bytes)));
    if !target.exists() {
        fs::write(&target, bytes).ok()?;
    }
    Some((target, Some(accent)))
}

/// Registro persistente das capas buscadas: quando cada álbum foi tentado e o que foi achado.
/// Chave: `Track::album_key()`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CoverDb {
    pub tried: HashMap<String, u64>,
    pub found: HashMap<String, (PathBuf, Option<u32>)>,
}

impl CoverDb {
    fn file() -> PathBuf {
        paths::cache_dir().join("online-covers.json")
    }

    pub fn load() -> Self {
        crate::fsutil::load_json_or_default(&Self::file()).0
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec(self) {
            crate::fsutil::save_latest(Self::file(), move || Some(json));
        }
    }

    /// Ainda não tentado, ou a última tentativa já passou do prazo de nova busca.
    pub fn should_try(&self, key: &str, now: u64) -> bool {
        self.tried.get(key).is_none_or(|&at| now.saturating_sub(at) >= RETRY_SECS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lq(title: &str, artist: &str, secs: u64) -> LyricsQuery {
        LyricsQuery { title: title.into(), artist: artist.into(), album: String::new(), duration_secs: secs }
    }

    #[test]
    fn normalizes_names() {
        assert_eq!(normalize("Canção do Mar (Remastered 2011)"), "cancao do mar");
        assert_eq!(normalize("The Dark Side of the Moon [Deluxe]"), "dark side of the moon");
        assert_eq!(normalize("AC/DC"), "ac dc");
        assert_eq!(normalize("(What's the Story) Morning Glory?"), "morning glory");
        assert_eq!(normalize("(Untitled)"), "untitled");
    }

    #[test]
    fn matches_names_and_artists() {
        assert!(names_match("Abbey Road (Remastered)", "abbey road"));
        assert!(names_match("Nevermind", "Nevermind (Deluxe Edition)"));
        assert!(names_match("Acabou Chorare", "acabou chorare"));
        assert!(!names_match("Help", "Helpless"));
        assert!(!names_match("A", "A Night at the Opera"));
        assert!(artists_match("Tom Jobim & Vinícius de Moraes", "Vinicius de Moraes"));
        assert!(artists_match("Daft Punk feat. Pharrell Williams", "Daft Punk"));
        assert!(artists_match("The Beatles", "Beatles"));
        assert!(!artists_match("Queen", "Queens of the Stone Age"));
        assert!(is_various("Vários Artistas"));
        assert!(is_various("Various Artists"));
    }

    #[test]
    fn rejects_different_releases() {
        // Outro volume, outra gravação ou outra música não é o mesmo nome.
        assert!(!names_match("Greatest Hits", "Greatest Hits Vol. 2"));
        assert!(!names_match("Greatest Hits", "Greatest Hits (Vol. 2)"));
        assert!(!names_match("Greatest Hits II", "Greatest Hits"));
        assert!(!names_match("Love", "Love Song"));
        assert!(!names_match("Bohemian Rhapsody", "Bohemian Rhapsody (Live at Wembley)"));
        assert!(!names_match("Acústico MTV", "MTV"));
        assert!(!names_match("Tempo Perdido", "Tempo Perdido (Ao Vivo)"));
        assert!(!names_match("Clube da Esquina", "Clube da Esquina 2"));
        assert!(!names_match("One More Time", "One More Time (Remix)"));
        assert!(!names_match("Hey Jude", "Hey Jude - Karaoke Version"));
        // Edições e remasterizações continuam batendo.
        assert_eq!(name_match("Abbey Road", "Abbey Road (Remastered)"), Some(NameMatch::Exact));
        assert_eq!(name_match("Abbey Road", "Abbey Road (Remastered 2019)"), Some(NameMatch::Exact));
        assert_eq!(name_match("Love", "Love Deluxe Edition"), Some(NameMatch::Contains));
        let remaster = name_match("Dark Side of the Moon", "The Dark Side of the Moon 2023 Remaster");
        assert_eq!(remaster, Some(NameMatch::Contains));
        assert_eq!(name_match("Greatest Hits Vol. 2", "Greatest Hits Vol 2"), Some(NameMatch::Exact));
        assert_eq!(name_match("Acústico MTV", "Acustico MTV (Ao Vivo)"), None);
        assert_eq!(name_match("21", "21"), Some(NameMatch::Exact));
    }

    #[test]
    fn prefers_exact_itunes_match_over_first() {
        let json = r#"{"results":[
            {"collectionName":"Greatest Hits Vol. 2","artistName":"Queen","artworkUrl100":"https://x/v2/100x100bb.jpg"},
            {"collectionName":"Greatest Hits (Live Edition)","artistName":"Queen","artworkUrl100":"https://x/live/100x100bb.jpg"},
            {"collectionName":"Greatest Hits Collection","artistName":"Queen","artworkUrl100":"https://x/col/100x100bb.jpg"},
            {"collectionName":"Greatest Hits","artistName":"Queen & David Bowie","artworkUrl100":"https://x/duo/100x100bb.jpg"},
            {"collectionName":"Greatest Hits","artistName":"Queen","trackCount":30,"artworkUrl100":"https://x/big/100x100bb.jpg"},
            {"collectionName":"Greatest Hits","artistName":"Queen","trackCount":17,"artworkUrl100":"https://x/gh/100x100bb.jpg"}
        ]}"#;
        let resp: ItunesResponse = serde_json::from_str(json).unwrap();
        let q = CoverQuery { album: "Greatest Hits".into(), artist: "Queen".into(), track_count: Some(17) };
        assert_eq!(best_itunes(&resp.results, &q).as_deref(), Some("https://x/gh/1200x1200bb.jpg"));
        // Sem número de faixas: o primeiro exato (na ordem do iTunes).
        let q = CoverQuery { track_count: None, ..q };
        assert_eq!(best_itunes(&resp.results, &q).as_deref(), Some("https://x/big/1200x1200bb.jpg"));
        // Só sobra contido: aceito quando não indica outro lançamento.
        assert_eq!(best_itunes(&resp.results[..3], &q).as_deref(), Some("https://x/col/1200x1200bb.jpg"));
        assert_eq!(best_itunes(&resp.results[..2], &q), None);
    }

    #[test]
    fn picks_best_lrclib_result() {
        let json = r#"[
            {"trackName":"Bohemian Rhapsody","artistName":"Queen","albumName":"Live","duration":420.0,
             "instrumental":false,"plainLyrics":"ao vivo","syncedLyrics":"[00:01.00]ao vivo"},
            {"trackName":"Bohemian Rhapsody (Remastered 2011)","artistName":"Queen","albumName":"A Night at the Opera",
             "duration":355.0,"instrumental":false,"plainLyrics":"Is this the real life?","syncedLyrics":null},
            {"trackName":"Bohemian Rhapsody","artistName":"Queen","albumName":"Greatest Hits","duration":356.0,
             "instrumental":false,"plainLyrics":"Is this the real life?","syncedLyrics":"[00:00.50]Is this the real life?"},
            {"trackName":"Bohemian Rhapsody","artistName":"Cover Band","duration":355.0,
             "plainLyrics":"x","syncedLyrics":"[00:00.10]x"}
        ]"#;
        let records: Vec<LrclibRecord> = serde_json::from_str(json).unwrap();
        let q = lq("Bohemian Rhapsody", "Queen", 355);
        assert_eq!(best_lrclib(&records, &q).as_deref(), Some("[00:00.50]Is this the real life?"));
        // Sem nada sincronizado dentro da tolerância: fica com a letra simples.
        assert_eq!(best_lrclib(&records[1..2], &q).as_deref(), Some("Is this the real life?"));
        assert_eq!(best_lrclib(&records, &lq("Another One Bites the Dust", "Queen", 215)), None);
    }

    #[test]
    fn lrclib_get_response_parses() {
        let rec: LrclibRecord = serde_json::from_str(
            r#"{"id":1,"trackName":"X","artistName":"Y","albumName":"Z","duration":200,"instrumental":true,
                "plainLyrics":null,"syncedLyrics":null}"#,
        )
        .unwrap();
        assert!(rec.instrumental);
        assert_eq!(rec.text(), None);
        let rec: LrclibRecord =
            serde_json::from_str(r#"{"plainLyrics":"a\nb","syncedLyrics":"  ","duration":10}"#).unwrap();
        assert_eq!(rec.text().as_deref(), Some("a\nb"));
        assert!(rec.duration_ok(&lq("", "", 12)));
        assert!(!rec.duration_ok(&lq("", "", 14)));
    }

    #[test]
    fn picks_matching_itunes_album() {
        let json = r#"{"resultCount":3,"results":[
            {"collectionName":"Abbey Road (Tribute)","artistName":"Studio Band",
             "artworkUrl100":"https://is1.example/a/100x100bb.jpg"},
            {"collectionName":"Abbey Road (Remastered)","artistName":"The Beatles",
             "artworkUrl100":"https://is1.example/b/100x100bb.jpg"},
            {"collectionName":"Abbey Road","artistName":"The Beatles"}
        ]}"#;
        let resp: ItunesResponse = serde_json::from_str(json).unwrap();
        let q = CoverQuery { album: "Abbey Road".into(), artist: "Beatles".into(), track_count: None };
        assert_eq!(best_itunes(&resp.results, &q).as_deref(), Some("https://is1.example/b/1200x1200bb.jpg"));
        let q = CoverQuery { album: "Let It Be".into(), artist: "The Beatles".into(), track_count: None };
        assert_eq!(best_itunes(&resp.results, &q), None);
    }

    #[test]
    fn picks_matching_musicbrainz_groups() {
        let json = r#"{"release-groups":[
            {"id":"aaa","score":100,"title":"Clube da Esquina","artist-credit":[{"name":"Milton Nascimento"},{"name":"Lô Borges"}]},
            {"id":"bbb","score":90,"title":"Clube da Esquina 2","artist-credit":[{"name":"Milton Nascimento"}]},
            {"id":"ccc","score":40,"title":"Clube da Esquina","artist-credit":[{"name":"Milton Nascimento"}]},
            {"id":"ddd","score":95,"title":"Clube da Esquina","artist-credit":[{"name":"Outro"}]}
        ]}"#;
        let resp: MbResponse = serde_json::from_str(json).unwrap();
        let q = CoverQuery { album: "Clube da Esquina".into(), artist: "Lo Borges".into(), track_count: None };
        assert_eq!(best_musicbrainz(&resp.release_groups, &q), vec!["aaa".to_string()]);
    }

    #[test]
    fn queries_from_tracks() {
        let t = Track {
            title: "Garota de Ipanema".into(),
            artist: "Tom Jobim".into(),
            album: "Getz/Gilberto".into(),
            album_artist: "Stan Getz & João Gilberto".into(),
            duration_ms: 323_600,
            ..Default::default()
        };
        let q = LyricsQuery::from_track(&t).unwrap();
        assert_eq!((q.artist.as_str(), q.duration_secs), ("Tom Jobim", 324));
        let c = CoverQuery::from_track(&t).unwrap();
        assert_eq!(c.artist, "Stan Getz & João Gilberto");
        assert!(LyricsQuery::from_track(&Track { title: "x".into(), ..Default::default() }).is_none());
        assert!(CoverQuery::from_track(&Track { artist: "x".into(), ..Default::default() }).is_none());
    }

    #[test]
    fn cover_db_retry_window() {
        let mut db = CoverDb::default();
        assert!(db.should_try("k", 1000));
        db.tried.insert("k".into(), 1000);
        assert!(!db.should_try("k", 1000 + 60));
        assert!(db.should_try("k", 1000 + RETRY_SECS));
    }

    /// Consulta real ao LRCLIB e ao iTunes: `cargo test --lib -- --ignored online_end_to_end`.
    #[test]
    #[ignore]
    fn online_end_to_end() {
        let q = LyricsQuery {
            title: "Bohemian Rhapsody".into(),
            artist: "Queen".into(),
            album: "A Night at the Opera".into(),
            duration_secs: 355,
        };
        let text = lrclib_lookup(&q).expect("LRCLIB respondeu").expect("letra encontrada");
        let lyrics = crate::lyrics::parse(&text);
        println!("LRCLIB: {} versos, sincronizada = {}", lyrics.lines.len(), lyrics.synced());
        assert!(lyrics.lines.len() > 20);

        let c = CoverQuery { album: "Abbey Road".into(), artist: "The Beatles".into(), track_count: None };
        let bytes = itunes_cover(&c).expect("iTunes respondeu").expect("capa encontrada");
        let img = image::load_from_memory(&bytes).expect("imagem válida");
        println!(
            "iTunes: capa {}x{} ({} bytes), cor {:06x?}",
            img.width(),
            img.height(),
            bytes.len(),
            dominant_color(&bytes)
        );
        assert!(img.width() >= 600);

        let c = CoverQuery { album: "Clube da Esquina".into(), artist: "Milton Nascimento".into(), track_count: None };
        let bytes = musicbrainz_cover(&c).expect("MusicBrainz respondeu").expect("capa encontrada");
        let img = image::load_from_memory(&bytes).expect("imagem válida");
        println!("Cover Art Archive: capa {}x{} ({} bytes)", img.width(), img.height(), bytes.len());
    }
}

//! Edição de tags: leitura dos campos editáveis, mescla para edição em lote ("(vários)"),
//! gravação com lofty, busca de capas candidatas e preenchimento automático pelo MusicBrainz.
//!
//! Tudo aqui é bloqueante (disco e rede) e deve rodar no executor de segundo plano.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::Tag;
use lofty::tag::items::Timestamp;
use serde::Deserialize;

use crate::library::{Track, fnv1a, is_audio};
use crate::online::{self, artists_match, is_various, names_match};
use crate::paths;

/// Campos editáveis, na ordem do formulário.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Track,
    TrackTotal,
    Disc,
    DiscTotal,
    Composer,
    Comment,
}

pub const FIELD_COUNT: usize = 12;

impl Field {
    pub const ALL: [Field; FIELD_COUNT] = [
        Field::Title,
        Field::Artist,
        Field::Album,
        Field::AlbumArtist,
        Field::Genre,
        Field::Year,
        Field::Track,
        Field::TrackTotal,
        Field::Disc,
        Field::DiscTotal,
        Field::Composer,
        Field::Comment,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Título",
            Field::Artist => "Artista",
            Field::Album => "Álbum",
            Field::AlbumArtist => "Artista do álbum",
            Field::Genre => "Gênero",
            Field::Year => "Ano",
            Field::Track => "Faixa nº",
            Field::TrackTotal => "de",
            Field::Disc => "Disco nº",
            Field::DiscTotal => "de",
            Field::Composer => "Compositor",
            Field::Comment => "Comentário",
        }
    }

    /// Nome por extenso (para a lista de mudanças do preenchimento automático).
    pub fn long_label(self) -> &'static str {
        match self {
            Field::TrackTotal => "Total de faixas",
            Field::DiscTotal => "Total de discos",
            f => f.label(),
        }
    }

    pub fn numeric(self) -> bool {
        matches!(self, Field::Year | Field::Track | Field::TrackTotal | Field::Disc | Field::DiscTotal)
    }
}

/// Valores atuais dos campos de um arquivo, indexados por `Field::index`.
pub type Values = [String; FIELD_COUNT];

/// Lê os campos editáveis (inclui compositor, comentário e totais, que não ficam no `Track`).
pub fn read_values(path: &Path) -> Result<Values, String> {
    let tagged = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let mut v: Values = Default::default();
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else { return Ok(v) };
    let s = |o: Option<std::borrow::Cow<'_, str>>| o.map(|s| s.trim().to_string()).unwrap_or_default();
    let n = |o: Option<u32>| o.map(|n| n.to_string()).unwrap_or_default();
    v[Field::Title.index()] = s(tag.title());
    v[Field::Artist.index()] = s(tag.artist());
    v[Field::Album.index()] = s(tag.album());
    v[Field::AlbumArtist.index()] = tag.get_string(ItemKey::AlbumArtist).unwrap_or("").trim().to_string();
    v[Field::Genre.index()] = s(tag.genre());
    v[Field::Year.index()] = tag.date().map(|d| d.year.to_string()).unwrap_or_default();
    v[Field::Track.index()] = n(tag.track());
    v[Field::TrackTotal.index()] = n(tag.track_total());
    v[Field::Disc.index()] = n(tag.disk());
    v[Field::DiscTotal.index()] = n(tag.disk_total());
    v[Field::Composer.index()] = tag.get_string(ItemKey::Composer).unwrap_or("").trim().to_string();
    v[Field::Comment.index()] = s(tag.comment());
    Ok(v)
}

/// Valor de um campo numa seleção de arquivos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    /// Igual em todos (pode ser vazio).
    Same(String),
    /// Diferente entre os arquivos: aparece como "(vários)" e só é gravado se editado.
    Mixed,
}

pub fn merge(values: &[Values]) -> Vec<Merged> {
    (0..FIELD_COUNT)
        .map(|i| {
            let mut it = values.iter().map(|v| &v[i]);
            match it.next() {
                None => Merged::Same(String::new()),
                Some(first) if it.all(|x| x == first) => Merged::Same(first.clone()),
                Some(_) => Merged::Mixed,
            }
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CoverEdit {
    #[default]
    Keep,
    Set(Vec<u8>),
    Remove,
}

/// Mudanças a gravar num arquivo. Só os campos listados são tocados; texto vazio apaga o campo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagEdit {
    pub fields: Vec<(Field, String)>,
    pub cover: CoverEdit,
}

impl TagEdit {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.cover == CoverEdit::Keep
    }
}

/// Monta a edição a partir do formulário: `(original, texto atual, editado pelo usuário)` por campo.
/// Campos "(vários)" só entram se o usuário mexeu neles; os demais, se o texto mudou.
pub fn edit_from_form(form: &[(Merged, String, bool)]) -> TagEdit {
    let fields = Field::ALL
        .iter()
        .zip(form)
        .filter_map(|(&f, (orig, text, touched))| {
            let text = text.trim();
            let changed = match orig {
                Merged::Mixed => *touched,
                Merged::Same(o) => o.trim() != text,
            };
            changed.then(|| (f, text.to_string()))
        })
        .collect();
    TagEdit { fields, cover: CoverEdit::Keep }
}

/// Campos numéricos com texto inválido (para avisar antes de gravar).
pub fn invalid_fields(edit: &TagEdit) -> Vec<Field> {
    edit.fields
        .iter()
        .filter(|(f, v)| {
            f.numeric() && !v.is_empty() && v.parse::<u32>().map_or(true, |n| *f == Field::Year && n > u16::MAX as u32)
        })
        .map(|(f, _)| *f)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// Arquivo protegido, formato sem gravação de tags ou faixa virtual (CUE).
    ReadOnly(String),
    /// Aberto por outro programa (Windows).
    Busy,
    Failed(String),
}

impl WriteError {
    pub fn describe(&self) -> String {
        match self {
            WriteError::ReadOnly(why) => format!("somente leitura ({why})"),
            WriteError::Busy => "em uso por outro programa".into(),
            WriteError::Failed(why) => why.clone(),
        }
    }
}

fn classify(err: &(dyn std::error::Error + 'static)) -> WriteError {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            // 32/33: ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION no Windows.
            if matches!(io.raw_os_error(), Some(32 | 33)) && cfg!(windows) {
                return WriteError::Busy;
            }
            if io.kind() == std::io::ErrorKind::PermissionDenied {
                return WriteError::ReadOnly("sem permissão".into());
            }
            if io.kind() == std::io::ErrorKind::ReadOnlyFilesystem {
                return WriteError::ReadOnly("disco protegido".into());
            }
        }
        cur = e.source();
    }
    WriteError::Failed(err.to_string())
}

fn cover_picture(bytes: &[u8]) -> Option<Picture> {
    let (data, mime) = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => (bytes.to_vec(), MimeType::Png),
        image::ImageFormat::Jpeg => (bytes.to_vec(), MimeType::Jpeg),
        // WebP, GIF etc. não são aceitos em todos os formatos de tag: converte para JPEG.
        _ => {
            let img = image::load_from_memory(bytes).ok()?.to_rgb8();
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
            (out.into_inner(), MimeType::Jpeg)
        }
    };
    Some(Picture::unchecked(data).pic_type(PictureType::CoverFront).mime_type(mime).build())
}

fn set_text(tag: &mut Tag, field: Field, value: &str) -> Result<(), WriteError> {
    let v = value.to_string();
    let num = || -> Result<Option<u32>, WriteError> {
        if value.is_empty() {
            return Ok(None);
        }
        value.parse().map(Some).map_err(|_| WriteError::Failed(format!("{} inválido: “{value}”", field.long_label())))
    };
    let empty = value.is_empty();
    match field {
        Field::Title if empty => tag.remove_title(),
        Field::Title => tag.set_title(v),
        Field::Artist if empty => tag.remove_artist(),
        Field::Artist => tag.set_artist(v),
        Field::Album if empty => tag.remove_album(),
        Field::Album => tag.set_album(v),
        Field::Genre if empty => tag.remove_genre(),
        Field::Genre => tag.set_genre(v),
        Field::Comment if empty => tag.remove_comment(),
        Field::Comment => tag.set_comment(v),
        Field::AlbumArtist | Field::Composer => {
            let key = if field == Field::AlbumArtist { ItemKey::AlbumArtist } else { ItemKey::Composer };
            tag.remove_key(key);
            if !empty {
                tag.insert_text(key, v);
            }
        }
        Field::Year => match num()? {
            Some(y) if y <= u16::MAX as u32 => tag.set_date(Timestamp { year: y as u16, ..Default::default() }),
            Some(_) => return Err(WriteError::Failed(format!("Ano inválido: “{value}”"))),
            None => tag.remove_date(),
        },
        Field::Track => match num()? {
            Some(n) => tag.set_track(n),
            None => tag.remove_track(),
        },
        Field::TrackTotal => match num()? {
            Some(n) => tag.set_track_total(n),
            None => tag.remove_track_total(),
        },
        Field::Disc => match num()? {
            Some(n) => tag.set_disk(n),
            None => tag.remove_disk(),
        },
        Field::DiscTotal => match num()? {
            Some(n) => tag.set_disk_total(n),
            None => tag.remove_disk_total(),
        },
    }
    Ok(())
}

/// Grava as mudanças no arquivo (pela tag principal do formato; cria uma se faltar).
pub fn write_tags(path: &Path, edit: &TagEdit) -> Result<(), WriteError> {
    if edit.is_empty() {
        return Ok(());
    }
    let meta = match fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        // Faixas virtuais de CUE ("arquivo#3") não existem como arquivo.
        _ => return Err(WriteError::ReadOnly("faixa virtual ou arquivo ausente".into())),
    };
    if !is_audio(path) {
        return Err(WriteError::ReadOnly("formato não suportado".into()));
    }
    if meta.permissions().readonly() {
        return Err(WriteError::ReadOnly("arquivo protegido".into()));
    }
    let mut tagged = lofty::read_from_path(path).map_err(|e| match classify(&e) {
        WriteError::Failed(_) => WriteError::ReadOnly("formato sem suporte a tags".into()),
        other => other,
    })?;
    let tag_type = tagged.primary_tag_type();
    if !tagged.tag_support(tag_type).is_writable() {
        return Err(WriteError::ReadOnly("formato sem gravação de tags".into()));
    }
    if tagged.tag(tag_type).is_none() {
        // Parte do que já existe em outra tag (ex.: RIFF INFO num WAV), para não "sumir" com os campos.
        let seed = tagged.first_tag().cloned().map(|mut t| {
            t.re_map(tag_type);
            t
        });
        tagged.insert_tag(seed.unwrap_or_else(|| Tag::new(tag_type)));
    }
    let tag = tagged.tag_mut(tag_type).expect("tag inserida acima");
    for (field, value) in &edit.fields {
        set_text(tag, *field, value)?;
    }
    match &edit.cover {
        CoverEdit::Keep => {}
        CoverEdit::Set(bytes) => {
            let pic = cover_picture(bytes).ok_or_else(|| WriteError::Failed("imagem inválida".into()))?;
            tag.remove_picture_type(PictureType::CoverFront);
            // Sem capa frontal marcada, o Aurora usaria a primeira imagem: a nova vai na frente.
            let others: Vec<Picture> = (0..tag.picture_count()).map(|_| tag.remove_picture(0)).collect();
            tag.push_picture(pic);
            for p in others {
                tag.push_picture(p);
            }
        }
        CoverEdit::Remove => {
            while tag.picture_count() > 0 {
                tag.remove_picture(0);
            }
        }
    }
    replace_file(path, |target| tag.save_to_path(target, WriteOptions::default()).map_err(|e| classify(&e)))
}

/// Altera uma cópia ao lado e a põe no lugar do arquivo: gravar tags reescreve o áudio, e uma
/// interrupção no meio (app fechado, queda de energia) deixaria a música corrompida.
/// Sem permissão para criar arquivos na pasta, altera o próprio arquivo.
fn replace_file(path: &Path, write: impl Fn(&Path) -> Result<(), WriteError>) -> Result<(), WriteError> {
    // Um link simbólico continua sendo link: quem muda é o arquivo de verdade.
    let real = fs::canonicalize(path).map_err(|e| classify(&e))?;
    // A extensão não é de áudio, para a varredura e o observador ignorarem a cópia.
    // Nome curto: somado ao original, poderia passar do limite do sistema de arquivos.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = real.with_file_name(format!(".aurora-{}-{n}.aurora-tmp", std::process::id()));
    if let Err(err) = fs::copy(&real, &temp) {
        let _ = fs::remove_file(&temp);
        return match err.kind() {
            std::io::ErrorKind::PermissionDenied => write(&real),
            _ => Err(classify(&err)),
        };
    }
    let prepared = write(&temp).and_then(|()| {
        // No Windows, sincronizar exige o arquivo aberto para escrita.
        let synced = fs::OpenOptions::new().write(true).open(&temp).and_then(|f| f.sync_all());
        synced.map_err(|e| classify(&e))
    });
    let renamed = match prepared {
        Ok(()) => fs::rename(&temp, &real),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
    };
    renamed.or_else(|err| {
        let _ = fs::remove_file(&temp);
        match err.kind() {
            // Pasta compartilhada que só deixa o dono trocar o arquivo, embora ele aceite escrita.
            std::io::ErrorKind::PermissionDenied if !cfg!(windows) => write(&real),
            _ => Err(classify(&err)),
        }
    })
}

/// Resumo de uma gravação em lote para o aviso: "3 de 4 arquivos salvos; 1 somente leitura".
pub fn summarize(results: &[(PathBuf, Result<(), WriteError>)]) -> String {
    let total = results.len();
    let ok = results.iter().filter(|(_, r)| r.is_ok()).count();
    if ok == total {
        return if total == 1 {
            "Informações salvas".to_string()
        } else {
            format!("Informações salvas em {total} arquivos")
        };
    }
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for (_, r) in results {
        let key = match r {
            Ok(()) => continue,
            Err(WriteError::ReadOnly(_)) => "somente leitura",
            Err(WriteError::Busy) => "em uso",
            Err(WriteError::Failed(_)) => "com erro",
        };
        match counts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += 1,
            None => counts.push((key, 1)),
        }
    }
    let detail = counts.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ");
    if total == 1 {
        let why = results[0].1.as_ref().err().map(WriteError::describe).unwrap_or_default();
        format!("Não foi possível salvar: {why}")
    } else {
        format!("{ok} de {total} arquivos salvos; {detail}")
    }
}

// ───────────────────────────── capas candidatas ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct CoverCandidate {
    pub source: &'static str,
    pub label: String,
    /// Miniatura já baixada (para exibir).
    pub thumb: PathBuf,
    /// Imagem grande, baixada ao escolher.
    pub url: String,
}

fn candidates_dir() -> PathBuf {
    let dir = paths::cache_dir().join("cover-candidates");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn fetch_thumb(url: &str) -> Option<PathBuf> {
    let target = candidates_dir().join(format!("{:016x}.img", fnv1a(url.as_bytes())));
    if target.exists() {
        return Some(target);
    }
    let bytes = online::download_image(url)?;
    fs::write(&target, &bytes).ok()?;
    Some(target)
}

/// Até 8 capas possíveis para o álbum (iTunes + Cover Art Archive), com miniaturas baixadas.
pub fn cover_candidates(album: &str, artist: &str) -> Vec<CoverCandidate> {
    let mut urls: Vec<(&'static str, String, String, String)> = Vec::new();
    let term = if artist.is_empty() || is_various(artist) { album.to_string() } else { format!("{artist} {album}") };
    let itunes = online::agent()
        .get("https://itunes.apple.com/search")
        .query("term", &term)
        .query("entity", "album")
        .query("limit", "12")
        .call()
        .and_then(|mut r| r.body_mut().read_to_string());
    match itunes {
        Ok(body) => {
            let resp: online::ItunesResponse = serde_json::from_str(&body).unwrap_or_default();
            let mut results: Vec<&online::ItunesAlbum> =
                resp.results.iter().filter(|r| r.artwork_url100.is_some()).collect();
            // Os que batem com o álbum primeiro.
            results.sort_by_key(|r| !r.collection_name.as_deref().is_some_and(|c| names_match(c, album)));
            for r in results.into_iter().take(6) {
                let small = r.artwork_url100.clone().unwrap_or_default();
                let label = format!(
                    "{} — {}",
                    r.collection_name.as_deref().unwrap_or(""),
                    r.artist_name.as_deref().unwrap_or("")
                );
                urls.push((
                    "iTunes",
                    label,
                    small.replace("100x100bb", "300x300bb"),
                    small.replace("100x100bb", "1200x1200bb"),
                ));
            }
        }
        Err(err) => log::warn!("iTunes: falha ao buscar capas de “{album}”: {err}"),
    }
    let query = CoverQueryLite { album, artist };
    match query.musicbrainz_groups() {
        Ok(groups) => {
            for (id, label) in groups.into_iter().take(3) {
                urls.push((
                    "MusicBrainz",
                    label,
                    format!("https://coverartarchive.org/release-group/{id}/front-250"),
                    format!("https://coverartarchive.org/release-group/{id}/front-1200"),
                ));
            }
        }
        Err(err) => log::warn!("MusicBrainz: falha ao buscar capas de “{album}”: {err}"),
    }
    urls.into_iter()
        .filter_map(|(source, label, thumb, url)| {
            fetch_thumb(&thumb).map(|thumb| CoverCandidate { source, label, thumb, url })
        })
        .take(8)
        .collect()
}

struct CoverQueryLite<'a> {
    album: &'a str,
    artist: &'a str,
}

impl CoverQueryLite<'_> {
    fn musicbrainz_groups(&self) -> Result<Vec<(String, String)>, String> {
        let query = online::musicbrainz_query("releasegroup", self.album, self.artist);
        let body = mb_get("https://musicbrainz.org/ws/2/release-group/", &[("query", &query), ("limit", "10")])?;
        let resp: online::MbResponse = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let q =
            online::CoverQuery { album: self.album.to_string(), artist: self.artist.to_string(), track_count: None };
        let ids = online::best_musicbrainz(&resp.release_groups, &q);
        Ok(ids
            .into_iter()
            .map(|id| {
                let g = resp.release_groups.iter().find(|g| g.id == id);
                let label = g.map(|g| format!("{} — {}", g.title, g.credit())).unwrap_or_default();
                (id, label)
            })
            .collect())
    }
}

/// [`online::musicbrainz_get`] com o erro como texto (para a interface).
fn mb_get(url: &str, query: &[(&str, &str)]) -> Result<String, String> {
    online::musicbrainz_get(url, query).map_err(|e| e.to_string())
}

// ───────────────────────────── preenchimento automático ─────────────────────────────

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbCredit {
    pub name: String,
    pub joinphrase: String,
}

fn credit_string(credits: &[MbCredit]) -> String {
    credits.iter().map(|c| format!("{}{}", c.name, c.joinphrase)).collect::<String>().trim().to_string()
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbReleaseHit {
    pub id: String,
    pub title: String,
    pub score: Option<u32>,
    pub status: Option<String>,
    pub date: Option<String>,
    #[serde(rename = "artist-credit")]
    pub artist_credit: Vec<MbCredit>,
    #[serde(rename = "track-count")]
    pub track_count: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MbReleaseSearch {
    releases: Vec<MbReleaseHit>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbGenre {
    pub name: String,
    pub count: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbRecording {
    pub title: String,
    #[serde(rename = "artist-credit")]
    pub artist_credit: Vec<MbCredit>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbTrack {
    pub position: u32,
    pub title: String,
    pub length: Option<u64>,
    #[serde(rename = "artist-credit")]
    pub artist_credit: Vec<MbCredit>,
    pub recording: MbRecording,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbMedium {
    pub position: u32,
    pub tracks: Vec<MbTrack>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbReleaseGroupRef {
    pub id: String,
    #[serde(rename = "first-release-date")]
    pub first_release_date: Option<String>,
    pub genres: Vec<MbGenre>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MbRelease {
    pub id: String,
    pub title: String,
    pub date: Option<String>,
    #[serde(rename = "artist-credit")]
    pub artist_credit: Vec<MbCredit>,
    pub media: Vec<MbMedium>,
    pub genres: Vec<MbGenre>,
    #[serde(rename = "release-group")]
    pub release_group: Option<MbReleaseGroupRef>,
}

impl MbRelease {
    pub fn artist(&self) -> String {
        credit_string(&self.artist_credit)
    }

    pub fn year(&self) -> Option<String> {
        let rg = self.release_group.as_ref().and_then(|g| g.first_release_date.clone());
        rg.into_iter()
            .chain(self.date.clone())
            .find_map(|d| d.get(..4).filter(|y| y.chars().all(|c| c.is_ascii_digit())).map(str::to_string))
    }

    /// Gênero mais votado (do lançamento ou do release group), com inicial maiúscula.
    pub fn genre(&self) -> Option<String> {
        let rg = self.release_group.as_ref().map(|g| g.genres.as_slice()).unwrap_or(&[]);
        let pool = if self.genres.is_empty() { rg } else { &self.genres };
        let best = pool.iter().max_by_key(|g| g.count)?;
        let mut c = best.name.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str())
    }
}

/// Melhor lançamento da busca: título e artista batendo, preferindo o mesmo número de faixas
/// da seleção, lançamentos oficiais e a maior pontuação.
pub fn pick_release(hits: &[MbReleaseHit], album: &str, artist: &str, n_tracks: usize) -> Option<String> {
    hits.iter()
        .filter(|h| !h.id.is_empty() && h.score.is_none_or(|s| s >= 60) && names_match(&h.title, album))
        .filter(|h| {
            let credit = credit_string(&h.artist_credit);
            artist.is_empty() || if is_various(artist) { is_various(&credit) } else { artists_match(&credit, artist) }
        })
        .min_by_key(|h| {
            let count = h.track_count.unwrap_or(0) as usize;
            let exact = count != n_tracks;
            let short = count < n_tracks;
            let unofficial = h.status.as_deref() != Some("Official");
            (exact, short, unofficial, std::cmp::Reverse(h.score.unwrap_or(0)))
        })
        .map(|h| h.id.clone())
}

/// Uma faixa da seleção, para o preenchimento automático.
#[derive(Clone, Debug)]
pub struct AutoTrack {
    pub path: PathBuf,
    pub values: Values,
    pub duration_ms: u64,
}

/// Mudanças propostas para um arquivo: `(campo, valor atual, valor novo)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub path: PathBuf,
    pub label: String,
    pub changes: Vec<(Field, String, String)>,
}

impl Proposal {
    pub fn edit(&self) -> TagEdit {
        TagEdit { fields: self.changes.iter().map(|(f, _, new)| (*f, new.clone())).collect(), cover: CoverEdit::Keep }
    }
}

/// Casa as faixas locais com as do lançamento (por disco/número, depois por título, depois pela
/// ordem quando a contagem bate) e propõe só os campos que mudam.
pub fn propose(release: &MbRelease, tracks: &[AutoTrack]) -> Vec<Proposal> {
    let all: Vec<(&MbMedium, &MbTrack)> =
        release.media.iter().flat_map(|m| m.tracks.iter().map(move |t| (m, t))).collect();
    let single_medium = release.media.len() == 1;
    let num = |v: &Values, f: Field| v[f.index()].trim().parse::<u32>().ok();
    let mut used = vec![false; all.len()];
    let mut matches: Vec<Option<usize>> = vec![None; tracks.len()];

    // 1) Disco + número da faixa.
    for (ti, t) in tracks.iter().enumerate() {
        let Some(n) = num(&t.values, Field::Track) else { continue };
        let disc = num(&t.values, Field::Disc).unwrap_or(1);
        if let Some(i) = all
            .iter()
            .enumerate()
            .position(|(i, (m, mt))| !used[i] && mt.position == n && (single_medium || m.position == disc))
        {
            used[i] = true;
            matches[ti] = Some(i);
        }
    }
    // 2) Título.
    for (ti, t) in tracks.iter().enumerate() {
        if matches[ti].is_some() || t.values[Field::Title.index()].is_empty() {
            continue;
        }
        let title = &t.values[Field::Title.index()];
        if let Some(i) = all.iter().enumerate().position(|(i, (_, mt))| !used[i] && names_match(&mt.title, title)) {
            used[i] = true;
            matches[ti] = Some(i);
        }
    }
    // 3) Mesma quantidade de faixas: as que sobraram, pela ordem.
    if tracks.len() == all.len() {
        let mut free = (0..all.len()).filter(|&i| !used[i]).collect::<Vec<_>>().into_iter();
        for m in matches.iter_mut().filter(|m| m.is_none()) {
            *m = free.next();
        }
    }

    let album_artist = release.artist();
    let year = release.year();
    let genre = release.genre();
    let disc_total = release.media.len();
    tracks
        .iter()
        .zip(matches)
        .filter_map(|(t, m)| {
            let (medium, mt) = all[m?];
            let track_artist = {
                let c = credit_string(if mt.artist_credit.is_empty() {
                    &mt.recording.artist_credit
                } else {
                    &mt.artist_credit
                });
                if c.is_empty() { album_artist.clone() } else { c }
            };
            let title = if mt.title.is_empty() { mt.recording.title.clone() } else { mt.title.clone() };
            let mut new: Vec<(Field, String)> = vec![
                (Field::Title, title),
                (Field::Artist, track_artist),
                (Field::Album, release.title.clone()),
                (Field::AlbumArtist, album_artist.clone()),
                (Field::Track, mt.position.to_string()),
                (Field::TrackTotal, medium.tracks.len().to_string()),
            ];
            if disc_total > 1 || !t.values[Field::Disc.index()].is_empty() {
                new.push((Field::Disc, medium.position.to_string()));
                new.push((Field::DiscTotal, disc_total.to_string()));
            }
            if let Some(y) = &year {
                new.push((Field::Year, y.clone()));
            }
            // Gênero só quando falta ou é diferente além de maiúsculas/minúsculas.
            if let Some(g) = &genre
                && !t.values[Field::Genre.index()].eq_ignore_ascii_case(g)
            {
                new.push((Field::Genre, g.clone()));
            }
            let changes: Vec<(Field, String, String)> = new
                .into_iter()
                .filter(|(f, v)| !v.trim().is_empty() && t.values[f.index()].trim() != v.trim())
                .map(|(f, v)| (f, t.values[f.index()].clone(), v))
                .collect();
            let label = if t.values[Field::Title.index()].is_empty() {
                t.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
            } else {
                t.values[Field::Title.index()].clone()
            };
            (!changes.is_empty()).then(|| Proposal { path: t.path.clone(), label, changes })
        })
        .collect()
}

/// Busca o álbum no MusicBrainz: lançamento (busca) e lista de faixas (consulta), 1 req/s.
pub fn lookup_release(album: &str, artist: &str, n_tracks: usize) -> Result<Option<MbRelease>, String> {
    let query = online::musicbrainz_query("release", album, artist);
    let body = mb_get("https://musicbrainz.org/ws/2/release/", &[("query", &query), ("limit", "15")])?;
    let search: MbReleaseSearch = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let Some(id) = pick_release(&search.releases, album, artist, n_tracks) else { return Ok(None) };
    let body = mb_get(
        &format!("https://musicbrainz.org/ws/2/release/{id}"),
        &[("inc", "recordings+artist-credits+genres+release-groups")],
    )?;
    let mut release: MbRelease = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    // Gêneros costumam estar só no release group.
    if release.genres.is_empty()
        && let Some(rg) = release.release_group.as_mut().filter(|g| !g.id.is_empty() && g.genres.is_empty())
        && let Ok(body) = mb_get(&format!("https://musicbrainz.org/ws/2/release-group/{}", rg.id), &[("inc", "genres")])
        && let Ok(full) = serde_json::from_str::<MbReleaseGroupRef>(&body)
    {
        rg.genres = full.genres;
    }
    Ok(Some(release))
}

/// Álbum e artista mais comuns entre as faixas (para a busca do preenchimento automático).
pub fn album_query(tracks: &[AutoTrack]) -> (String, String) {
    let most = |f: &dyn Fn(&Values) -> String| {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for t in tracks {
            let v = f(&t.values);
            if !v.trim().is_empty() {
                *counts.entry(v).or_default() += 1;
            }
        }
        counts.into_iter().max_by_key(|(k, n)| (*n, std::cmp::Reverse(k.clone()))).map(|(k, _)| k).unwrap_or_default()
    };
    let album = most(&|v| v[Field::Album.index()].trim().to_string());
    let artist = most(&|v| {
        let aa = v[Field::AlbumArtist.index()].trim();
        if aa.is_empty() { v[Field::Artist.index()].trim().to_string() } else { aa.to_string() }
    });
    (album, artist)
}

/// Valores do formulário a partir do `Track` (quando o arquivo não pôde ser lido).
pub fn values_from_track(t: &Track) -> Values {
    let mut v: Values = Default::default();
    v[Field::Title.index()] = t.title.clone();
    v[Field::Artist.index()] = t.artist.clone();
    v[Field::Album.index()] = t.album.clone();
    v[Field::AlbumArtist.index()] = t.album_artist.clone();
    v[Field::Genre.index()] = t.genre.clone();
    v[Field::Year.index()] = t.year.map(|y| y.to_string()).unwrap_or_default();
    v[Field::Track.index()] = t.track_no.map(|n| n.to_string()).unwrap_or_default();
    v[Field::Disc.index()] = t.disc_no.map(|n| n.to_string()).unwrap_or_default();
    v
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// WAV PCM mínimo (16 bits, mono, 8 kHz) com `ms` milissegundos de silêncio.
    pub fn write_wav(path: &Path, ms: u32) {
        let rate = 8000u32;
        let samples = rate * ms / 1000;
        let data_len = samples * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        fs::write(path, b).unwrap();
    }

    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-{name}-{}-{}", std::process::id(), fnv1a(name.as_bytes())));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(color: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb(color));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn edit(fields: &[(Field, &str)]) -> TagEdit {
        TagEdit { fields: fields.iter().map(|(f, v)| (*f, v.to_string())).collect(), cover: CoverEdit::Keep }
    }

    fn roundtrip(path: &Path) {
        let mut e = edit(&[
            (Field::Title, "Canção do Mar"),
            (Field::Artist, "Dulce Pontes"),
            (Field::Album, "Lágrimas"),
            (Field::AlbumArtist, "Dulce Pontes"),
            (Field::Genre, "Fado"),
            (Field::Year, "1993"),
            (Field::Track, "3"),
            (Field::TrackTotal, "12"),
            (Field::Disc, "1"),
            (Field::DiscTotal, "2"),
            (Field::Composer, "Frederico de Brito"),
            (Field::Comment, "teste"),
        ]);
        e.cover = CoverEdit::Set(png([200, 30, 40]));
        write_tags(path, &e).unwrap_or_else(|err| panic!("{}: {err:?}", path.display()));
        let v = read_values(path).unwrap();
        for (f, val) in &e.fields {
            assert_eq!(&v[f.index()], val, "{} em {}", f.long_label(), path.display());
        }
        let covers = temp_dir("roundtrip-covers");
        let t = crate::library::read_track(path, 0, &covers, &mut HashMap::new());
        assert_eq!((t.title.as_str(), t.year, t.track_no, t.disc_no), ("Canção do Mar", Some(1993), Some(3), Some(1)));
        assert!(t.cover.is_some(), "capa embutida em {}", path.display());

        // Apaga campos e a capa; os demais continuam.
        let mut e = edit(&[(Field::Comment, ""), (Field::Composer, ""), (Field::Year, "")]);
        e.cover = CoverEdit::Remove;
        write_tags(path, &e).unwrap();
        let v = read_values(path).unwrap();
        assert_eq!(v[Field::Comment.index()], "");
        assert_eq!(v[Field::Composer.index()], "");
        assert_eq!(v[Field::Year.index()], "");
        assert_eq!(v[Field::Album.index()], "Lágrimas");
        let t = crate::library::read_track(path, 0, &covers, &mut HashMap::new());
        assert!(t.cover.is_none());
    }

    #[test]
    fn wav_roundtrip() {
        let dir = temp_dir("tag-wav");
        let path = dir.join("a.wav");
        write_wav(&path, 300);
        roundtrip(&path);
    }

    /// FLAC e MP3 gerados pelo ffmpeg (pulados se ele não estiver instalado).
    #[test]
    fn flac_mp3_roundtrip() {
        let ffmpeg = ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/usr/bin/ffmpeg"]
            .into_iter()
            .find(|p| Path::new(p).exists());
        let Some(ffmpeg) = ffmpeg else {
            eprintln!("ffmpeg ausente: FLAC/MP3 pulados");
            return;
        };
        let dir = temp_dir("tag-ffmpeg");
        for ext in ["flac", "mp3", "m4a"] {
            let path = dir.join(format!("a.{ext}"));
            let status = std::process::Command::new(ffmpeg)
                .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=0.5"])
                .arg(&path)
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("ffmpeg não gerou .{ext}; pulado");
                continue;
            }
            roundtrip(&path);
        }
    }

    #[test]
    fn failed_write_keeps_the_original_file() {
        let dir = temp_dir("tag-safe");
        let path = dir.join(format!("{}.wav", "a".repeat(245)));
        fs::write(&path, b"original").unwrap();
        let result = replace_file(&path, |target| {
            fs::write(target, b"pela metade").unwrap();
            Err(WriteError::Failed("interrompido".into()))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        replace_file(&path, |target| fs::write(target, b"nova").map_err(|e| classify(&e))).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"nova");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "a cópia temporária não pode sobrar");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn readonly_and_virtual_files_are_reported() {
        let dir = temp_dir("tag-ro");
        let e = edit(&[(Field::Title, "x")]);
        assert!(matches!(write_tags(&dir.join("disco.flac#2"), &e), Err(WriteError::ReadOnly(_))));
        let path = dir.join("ro.wav");
        write_wav(&path, 100);
        let mut perm = fs::metadata(&path).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&path, perm).unwrap();
        assert!(matches!(write_tags(&path, &e), Err(WriteError::ReadOnly(_))));
        let results = vec![
            (PathBuf::from("a"), Ok(())),
            (PathBuf::from("b"), Ok(())),
            (PathBuf::from("c"), Ok(())),
            (path.clone(), write_tags(&path, &e)),
        ];
        assert_eq!(summarize(&results), "3 de 4 arquivos salvos; 1 somente leitura");
        assert_eq!(summarize(&results[..2]), "Informações salvas em 2 arquivos");
        let mut perm = fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&path, perm).unwrap();
    }

    fn vals(pairs: &[(Field, &str)]) -> Values {
        let mut v: Values = Default::default();
        for (f, s) in pairs {
            v[f.index()] = s.to_string();
        }
        v
    }

    #[test]
    fn bulk_merge_marks_mixed_fields() {
        let a = vals(&[(Field::Title, "Um"), (Field::Album, "Disco"), (Field::Year, "1999"), (Field::Track, "1")]);
        let b = vals(&[(Field::Title, "Dois"), (Field::Album, "Disco"), (Field::Year, "1999"), (Field::Track, "2")]);
        let m = merge(&[a, b]);
        assert_eq!(m[Field::Title.index()], Merged::Mixed);
        assert_eq!(m[Field::Album.index()], Merged::Same("Disco".into()));
        assert_eq!(m[Field::Genre.index()], Merged::Same(String::new()));
        assert_eq!(m[Field::Track.index()], Merged::Mixed);

        // Formulário: título "(vários)" intocado, álbum editado, faixa "(vários)" apagada de propósito.
        let mut form: Vec<(Merged, String, bool)> = m
            .iter()
            .map(|o| {
                (
                    o.clone(),
                    match o {
                        Merged::Same(s) => s.clone(),
                        Merged::Mixed => String::new(),
                    },
                    false,
                )
            })
            .collect();
        form[Field::Album.index()].1 = "Disco (Deluxe)".into();
        form[Field::Track.index()].2 = true;
        form[Field::Year.index()].1 = " 1999 ".into();
        let e = edit_from_form(&form);
        assert_eq!(e.fields, vec![(Field::Album, "Disco (Deluxe)".into()), (Field::Track, String::new())]);
        assert!(invalid_fields(&e).is_empty());
        assert_eq!(invalid_fields(&edit(&[(Field::Year, "19x9"), (Field::Title, "abc")])), vec![Field::Year]);
    }

    #[test]
    fn bulk_write_keeps_mixed_values() {
        let dir = temp_dir("tag-bulk");
        let (a, b) = (dir.join("1.wav"), dir.join("2.wav"));
        write_wav(&a, 100);
        write_wav(&b, 100);
        write_tags(&a, &edit(&[(Field::Title, "Um"), (Field::Track, "1")])).unwrap();
        write_tags(&b, &edit(&[(Field::Title, "Dois"), (Field::Track, "2")])).unwrap();
        let m = merge(&[read_values(&a).unwrap(), read_values(&b).unwrap()]);
        let mut form: Vec<(Merged, String, bool)> = m
            .iter()
            .map(|o| (o.clone(), if let Merged::Same(s) = o { s.clone() } else { String::new() }, false))
            .collect();
        form[Field::Album.index()].1 = "Mesmo Álbum".into();
        form[Field::Genre.index()].1 = "MPB".into();
        let mut e = edit_from_form(&form);
        e.cover = CoverEdit::Set(png([10, 120, 200]));
        for p in [&a, &b] {
            write_tags(p, &e).unwrap();
        }
        let (va, vb) = (read_values(&a).unwrap(), read_values(&b).unwrap());
        assert_eq!((va[Field::Title.index()].as_str(), vb[Field::Title.index()].as_str()), ("Um", "Dois"));
        assert_eq!((va[Field::Track.index()].as_str(), vb[Field::Track.index()].as_str()), ("1", "2"));
        assert_eq!(va[Field::Album.index()], "Mesmo Álbum");
        assert_eq!(vb[Field::Genre.index()], "MPB");
    }

    #[test]
    fn picks_release_and_proposes_changes() {
        let hits: Vec<MbReleaseHit> = serde_json::from_str(
            r#"[
            {"id":"bootleg","score":100,"status":"Bootleg","title":"Clube da Esquina","track-count":21,
             "artist-credit":[{"name":"Milton Nascimento","joinphrase":" & "},{"name":"Lô Borges"}]},
            {"id":"deluxe","score":100,"status":"Official","title":"Clube da Esquina","track-count":25,
             "artist-credit":[{"name":"Milton Nascimento","joinphrase":" & "},{"name":"Lô Borges"}]},
            {"id":"main","score":98,"status":"Official","title":"Clube da Esquina","track-count":3,
             "artist-credit":[{"name":"Milton Nascimento","joinphrase":" & "},{"name":"Lô Borges"}]},
            {"id":"other","score":99,"status":"Official","title":"Clube da Esquina","track-count":3,
             "artist-credit":[{"name":"Banda Cover"}]}
        ]"#,
        )
        .unwrap();
        assert_eq!(pick_release(&hits, "Clube da Esquina", "Milton Nascimento", 3).as_deref(), Some("main"));
        assert_eq!(pick_release(&hits, "Clube da Esquina", "Milton Nascimento", 25).as_deref(), Some("deluxe"));
        // Sem contagem exata: o oficial com faixas suficientes vence o bootleg.
        assert_eq!(pick_release(&hits, "Clube da Esquina", "Milton Nascimento", 20).as_deref(), Some("deluxe"));
        assert_eq!(pick_release(&hits, "Outro Disco", "Milton Nascimento", 3), None);

        let release: MbRelease = serde_json::from_str(
            r#"{"id":"main","title":"Clube da Esquina","date":"1972-03",
            "artist-credit":[{"name":"Milton Nascimento","joinphrase":" & "},{"name":"Lô Borges","joinphrase":""}],
            "release-group":{"id":"rg","first-release-date":"1972","genres":[{"name":"mpb","count":5},{"name":"jazz","count":1}]},
            "genres":[],
            "media":[{"position":1,"tracks":[
                {"position":1,"title":"Tudo Que Você Podia Ser","recording":{"title":"Tudo que você podia ser"}},
                {"position":2,"title":"Cais","artist-credit":[{"name":"Milton Nascimento"}],"recording":{}},
                {"position":3,"title":"O Trem Azul","recording":{}}
            ]}]}"#,
        )
        .unwrap();
        assert_eq!(release.year().as_deref(), Some("1972"));
        assert_eq!(release.genre().as_deref(), Some("Mpb"));
        let t = |name: &str, pairs: &[(Field, &str)]| AutoTrack {
            path: PathBuf::from(format!("/m/{name}.flac")),
            values: vals(pairs),
            duration_ms: 0,
        };
        let tracks = vec![
            t(
                "02",
                &[
                    (Field::Track, "2"),
                    (Field::Title, "cais"),
                    (Field::Album, "Clube da Esquina"),
                    (Field::Genre, "MPB"),
                ],
            ),
            t("x", &[(Field::Title, "O Trem Azul (Remaster)")]),
            t("y", &[]),
        ];
        assert_eq!(album_query(&tracks).0, "Clube da Esquina");
        let props = propose(&release, &tracks);
        assert_eq!(props.len(), 3);
        let get = |p: &Proposal, f: Field| p.changes.iter().find(|c| c.0 == f).map(|c| c.2.clone());
        assert_eq!(get(&props[0], Field::Title).as_deref(), Some("Cais"));
        assert_eq!(get(&props[0], Field::Artist).as_deref(), Some("Milton Nascimento"));
        assert_eq!(get(&props[0], Field::Album), None, "álbum já igual");
        assert_eq!(get(&props[0], Field::Genre), None, "gênero igual ignorando maiúsculas");
        assert_eq!(get(&props[1], Field::Track).as_deref(), Some("3"));
        assert_eq!(get(&props[1], Field::AlbumArtist).as_deref(), Some("Milton Nascimento & Lô Borges"));
        // A que sobrou fica com a faixa livre (1), pela ordem.
        assert_eq!(get(&props[2], Field::Title).as_deref(), Some("Tudo Que Você Podia Ser"));
        assert_eq!(get(&props[2], Field::TrackTotal).as_deref(), Some("3"));
        assert_eq!(get(&props[2], Field::Year).as_deref(), Some("1972"));
        assert_eq!(props[2].edit().fields.len(), props[2].changes.len());
    }

    /// Consulta real ao MusicBrainz: `cargo test --lib -- --ignored musicbrainz_autotag_end_to_end`.
    #[test]
    #[ignore]
    fn musicbrainz_autotag_end_to_end() {
        let release = lookup_release("Abbey Road", "The Beatles", 17).expect("MusicBrainz respondeu").expect("achou");
        println!("{} — {} ({:?}) gênero {:?}", release.title, release.artist(), release.year(), release.genre());
        assert_eq!(release.media.iter().map(|m| m.tracks.len()).sum::<usize>(), 17);
        let c = cover_candidates("Abbey Road", "The Beatles");
        println!("{} capas candidatas", c.len());
        assert!(!c.is_empty());
    }
}

//! Formatos além do que o rodio/symphonia decodifica sozinho:
//! - **DSD** (DSF e DFF/DSDIFF), convertido para PCM em `dsd`;
//! - **CUE sheets** (um arquivo de áudio com várias faixas), em `cue`.
//!
//! O ponto de entrada é [`open`], usado pelo motor de áudio e pela análise de loudness:
//! escolhe o decodificador pela extensão e, para faixas de CUE, recorta o trecho com [`Segment`].

pub mod cue;
pub mod dsd;
pub mod segment;

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use rodio::{Decoder, Source};

use crate::library::Track;
pub use segment::Segment;

/// Fonte de áudio já decodificada (rodio, DSD ou trecho de CUE).
pub type BoxedSource = Box<dyn Source + Send>;

/// O que tocar: um arquivo real e, opcionalmente, o trecho dele (faixas de CUE).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub file: PathBuf,
    pub start: Duration,
    /// Fim do trecho; `None` = até o fim do arquivo.
    pub end: Option<Duration>,
}

impl Media {
    pub fn is_segment(&self) -> bool {
        !self.start.is_zero() || self.end.is_some()
    }
}

impl From<&Path> for Media {
    fn from(path: &Path) -> Self {
        Media { file: path.to_path_buf(), start: Duration::ZERO, end: None }
    }
}

impl From<&PathBuf> for Media {
    fn from(path: &PathBuf) -> Self {
        path.as_path().into()
    }
}

impl From<PathBuf> for Media {
    fn from(file: PathBuf) -> Self {
        Media { file, start: Duration::ZERO, end: None }
    }
}

impl From<&Track> for Media {
    fn from(track: &Track) -> Self {
        track.media()
    }
}

impl From<&Media> for Media {
    fn from(media: &Media) -> Self {
        media.clone()
    }
}

/// Abre a mídia pronta para tocar: decodificador certo para o formato e, se for um trecho,
/// já posicionado no início dele e limitado ao fim.
pub fn open(media: &Media) -> Result<BoxedSource> {
    let source = open_file(&media.file)?;
    if media.is_segment() {
        Ok(Box::new(Segment::new(source, media.start, media.end)?))
    } else {
        Ok(source)
    }
}

/// Decodificador do arquivo inteiro, escolhido pela extensão.
pub fn open_file(path: &Path) -> Result<BoxedSource> {
    if dsd::is_dsd(path) {
        let file = File::open(path).with_context(|| format!("abrindo {}", path.display()))?;
        return Ok(Box::new(dsd::DsdSource::new(file)?));
    }
    let file = File::open(path).with_context(|| format!("abrindo {}", path.display()))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut builder = Decoder::builder()
        .with_data(BufReader::with_capacity(256 * 1024, file))
        .with_byte_len(len)
        .with_seekable(true)
        .with_gapless(true);
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        builder = builder.with_hint(&ext.to_ascii_lowercase());
    }
    let decoder = builder.build().map_err(|e| anyhow!("formato não suportado: {e}"))?;
    Ok(Box::new(decoder))
}

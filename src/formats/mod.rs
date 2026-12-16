//! Formatos além do que o rodio/symphonia decodifica sozinho:
//! - **DSD** (DSF e DFF/DSDIFF), convertido para PCM em `dsd`;
//! - **CUE sheets** (um arquivo de áudio com várias faixas), em `cue`.
//!
//! O ponto de entrada é [`open`], usado pelo motor de áudio e pela análise de loudness:
//! escolhe o decodificador pela extensão e, para faixas de CUE, recorta o trecho com [`Segment`].

pub mod cue;
pub mod dsd;
pub mod segment;

/// Repassa métodos de `rodio::Source` para a fonte embrulhada no campo `$inner`
/// (os que a embalagem não muda). Ex.: `delegate_source!(inner: channels, sample_rate);`
macro_rules! delegate_source {
    ($inner:ident: $($method:ident),+ $(,)?) => { $($crate::formats::delegate_source!(@ $inner $method);)+ };
    (@ $inner:ident channels) => {
        fn channels(&self) -> rodio::ChannelCount {
            self.$inner.channels()
        }
    };
    (@ $inner:ident sample_rate) => {
        fn sample_rate(&self) -> rodio::SampleRate {
            self.$inner.sample_rate()
        }
    };
    (@ $inner:ident current_span_len) => {
        fn current_span_len(&self) -> Option<usize> {
            self.$inner.current_span_len()
        }
    };
    (@ $inner:ident total_duration) => {
        fn total_duration(&self) -> Option<std::time::Duration> {
            self.$inner.total_duration()
        }
    };
}
pub(crate) use delegate_source;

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
    if media.is_segment() { Ok(Box::new(Segment::new(source, media.start, media.end)?)) } else { Ok(source) }
}

/// Extensão do arquivo em minúsculas (base de todas as decisões de formato por extensão:
/// `library::AUDIO_EXTENSIONS` diz o que toca localmente, `cast::server::content_type` o que
/// o Chromecast aceita e `dsd::is_dsd` quando o decodificador é o nosso).
pub fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// Decodificador do arquivo inteiro, escolhido pela extensão.
pub fn open_file(path: &Path) -> Result<BoxedSource> {
    if dsd::is_dsd(path) {
        let file = crate::library_source::open_file(path).with_context(|| format!("abrindo {}", path.display()))?;
        return Ok(Box::new(dsd::DsdSource::new(file)?));
    }
    let file = crate::library_source::open_file(path).with_context(|| format!("abrindo {}", path.display()))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut builder = Decoder::builder()
        .with_data(BufReader::with_capacity(256 * 1024, file))
        .with_byte_len(len)
        .with_seekable(true)
        .with_gapless(true);
    if let Some(ext) = extension(path) {
        builder = builder.with_hint(&ext);
    }
    let decoder = builder.build().map_err(|e| anyhow!("formato não suportado: {e}"))?;
    Ok(Box::new(decoder))
}

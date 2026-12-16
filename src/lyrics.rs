//! Letras: arquivos .lrc ao lado da música (sincronizadas) ou letras embutidas nas tags.

use std::path::Path;

use lofty::prelude::*;

#[derive(Clone, Debug, Default)]
pub struct Lyrics {
    /// (tempo em ms, verso). Tempo `None` = letra não sincronizada.
    pub lines: Vec<(Option<u64>, String)>,
}

impl Lyrics {
    pub fn synced(&self) -> bool {
        self.lines.first().is_some_and(|l| l.0.is_some())
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Índice do verso ativo no instante `ms`.
    pub fn active_line(&self, ms: u64) -> Option<usize> {
        if !self.synced() {
            return None;
        }
        let idx = self.lines.partition_point(|(t, _)| t.is_some_and(|t| t <= ms));
        idx.checked_sub(1)
    }
}

pub fn load(audio: &Path) -> Lyrics {
    for ext in ["lrc", "LRC", "txt"] {
        let candidate = audio.with_extension(ext);
        if let Ok(text) = std::fs::read_to_string(&candidate) {
            let lyrics = parse(&text);
            if !lyrics.is_empty() {
                return lyrics;
            }
        }
    }
    if let Ok(tagged) = crate::library_source::read_tags(audio) {
        for tag in tagged.tags() {
            let text = tag.get_string(ItemKey::Lyrics).or_else(|| tag.get_string(ItemKey::UnsyncLyrics));
            if let Some(text) = text {
                let lyrics = parse(text);
                if !lyrics.is_empty() {
                    return lyrics;
                }
            }
        }
    }
    Lyrics::default()
}

/// Interpreta LRC (`[mm:ss.xx] verso`, várias marcas por linha e `[offset:]`) ou texto puro.
pub fn parse(text: &str) -> Lyrics {
    let mut offset: i64 = 0;
    let mut timed: Vec<(u64, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();

    for raw in text.lines() {
        let mut line = raw.trim();
        let mut stamps = Vec::new();
        while let Some(rest) = line.strip_prefix('[') {
            let Some(end) = rest.find(']') else { break };
            let tag = &rest[..end];
            if let Some(v) = tag.strip_prefix("offset:") {
                offset = v.trim().parse().unwrap_or(0);
            } else if let Some(ms) = parse_stamp(tag) {
                stamps.push(ms);
            }
            line = rest[end + 1..].trim_start();
        }
        if stamps.is_empty() {
            if !raw.trim_start().starts_with('[') {
                plain.push(raw.trim().to_string());
            }
        } else {
            for ms in stamps {
                let t = (ms as i64 - offset).max(0) as u64;
                timed.push((t, line.to_string()));
            }
        }
    }

    if !timed.is_empty() {
        timed.sort_by_key(|(t, _)| *t);
        return Lyrics { lines: timed.into_iter().map(|(t, s)| (Some(t), s)).collect() };
    }
    while plain.last().is_some_and(|l| l.is_empty()) {
        plain.pop();
    }
    Lyrics { lines: plain.into_iter().map(|s| (None, s)).collect() }
}

fn parse_stamp(tag: &str) -> Option<u64> {
    let (min, rest) = tag.split_once(':')?;
    let min: u64 = min.trim().parse().ok()?;
    let secs: f64 = rest.trim().replace(',', ".").parse().ok()?;
    Some(min * 60_000 + (secs * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synced_lrc() {
        let l = parse("[ar:Someone]\n[00:01.00]Um\n[00:03.50][00:10.00]Dois\n[00:05.00]Três");
        assert!(l.synced());
        assert_eq!(l.lines.len(), 4);
        assert_eq!(l.lines[1], (Some(3500), "Dois".into()));
        assert_eq!(l.active_line(0), None);
        assert_eq!(l.active_line(4000), Some(1));
        assert_eq!(l.active_line(60_000), Some(3));
    }

    #[test]
    fn parses_plain_text() {
        let l = parse("linha 1\nlinha 2\n\n");
        assert!(!l.synced());
        assert_eq!(l.lines.len(), 2);
    }

    #[test]
    fn applies_offset() {
        let l = parse("[offset:500]\n[00:02.00]x");
        assert_eq!(l.lines[0].0, Some(1500));
    }
}

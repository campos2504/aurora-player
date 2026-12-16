//! Ícones SVG embutidos no binário (traço no estilo Lucide, licença ISC).
//! O GPUI desenha SVGs como máscara: a cor vem de `text_color` no elemento.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub struct Assets;

const STROKE_HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#;
const FILL_HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="black" stroke="black" stroke-width="1.5" stroke-linejoin="round">"#;

/// (nome, preenchido?, corpo do SVG)
const ICONS: &[(&str, bool, &str)] = &[
    ("play", true, r#"<path d="M7 4.5v15a1 1 0 0 0 1.5.86l12.5-7.5a1 1 0 0 0 0-1.72L8.5 3.64A1 1 0 0 0 7 4.5Z"/>"#),
    (
        "pause",
        true,
        r#"<rect x="5.5" y="4" width="4.5" height="16" rx="1.2"/><rect x="14" y="4" width="4.5" height="16" rx="1.2"/>"#,
    ),
    ("stop", true, r#"<rect x="5" y="5" width="14" height="14" rx="2.5"/>"#),
    (
        "skip-forward",
        true,
        r#"<path d="M4 5.2v13.6a1 1 0 0 0 1.55.83l10-6.8a1 1 0 0 0 0-1.66l-10-6.8A1 1 0 0 0 4 5.2Z"/><rect x="18" y="4.5" width="2.5" height="15" rx="1"/>"#,
    ),
    (
        "skip-back",
        true,
        r#"<path d="M20 5.2v13.6a1 1 0 0 1-1.55.83l-10-6.8a1 1 0 0 1 0-1.66l10-6.8A1 1 0 0 1 20 5.2Z"/><rect x="3.5" y="4.5" width="2.5" height="15" rx="1"/>"#,
    ),
    (
        "shuffle",
        false,
        r#"<path d="M2 18h1.4c1.3 0 2.5-.6 3.3-1.7l6.1-8.6c.7-1.1 2-1.7 3.3-1.7H22"/><path d="m18 2 4 4-4 4"/><path d="M2 6h1.9c1.5 0 2.9.9 3.6 2.2"/><path d="M22 18h-5.9c-1.3 0-2.6-.7-3.3-1.8l-.5-.8"/><path d="m18 14 4 4-4 4"/>"#,
    ),
    (
        "repeat",
        false,
        r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"#,
    ),
    (
        "repeat-1",
        false,
        r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/><path d="M11 10h1v4"/>"#,
    ),
    (
        "volume-2",
        false,
        r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/>"#,
    ),
    ("volume-1", false, r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/>"#),
    ("volume-x", false, r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="m22 9-6 6"/><path d="m16 9 6 6"/>"#),
    (
        "heart",
        false,
        r#"<path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/>"#,
    ),
    (
        "heart-fill",
        true,
        r#"<path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/>"#,
    ),
    (
        "queue",
        false,
        r#"<path d="M21 15V6"/><path d="M18.5 18a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z"/><path d="M12 12H3"/><path d="M16 6H3"/><path d="M12 18H3"/>"#,
    ),
    (
        "sliders",
        false,
        r#"<path d="M21 4h-7"/><path d="M10 4H3"/><path d="M21 12h-9"/><path d="M8 12H3"/><path d="M21 20h-5"/><path d="M12 20H3"/><path d="M14 2v4"/><path d="M8 10v4"/><path d="M16 18v4"/>"#,
    ),
    ("search", false, r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#),
    ("music", false, r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#),
    (
        "disc",
        false,
        r#"<circle cx="12" cy="12" r="10"/><circle cx="12" cy="12" r="2"/><path d="M6 12a6 6 0 0 1 6-6"/>"#,
    ),
    ("user", false, r#"<circle cx="12" cy="8" r="5"/><path d="M20 21a8 8 0 0 0-16 0"/>"#),
    (
        "tag",
        false,
        r#"<path d="M12.6 2.6A2 2 0 0 0 11.2 2H4a2 2 0 0 0-2 2v7.2a2 2 0 0 0 .6 1.4l8.7 8.7a2.4 2.4 0 0 0 3.4 0l6.6-6.6a2.4 2.4 0 0 0 0-3.4Z"/><circle cx="7.5" cy="7.5" r="1"/>"#,
    ),
    (
        "history",
        false,
        r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"#,
    ),
    ("trending", false, r#"<path d="M22 7 13.5 15.5 8.5 10.5 2 17"/><path d="M16 7h6v6"/>"#),
    (
        "folder",
        false,
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    ),
    (
        "folder-plus",
        false,
        r#"<path d="M12 10v6"/><path d="M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    ),
    ("plus", false, r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
    ("x", false, r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
    ("minus", false, r#"<path d="M5 12h14"/>"#),
    ("square", false, r#"<rect width="14" height="14" x="5" y="5" rx="1.5"/>"#),
    ("chevron-down", false, r#"<path d="m6 9 6 6 6-6"/>"#),
    ("chevron-up", false, r#"<path d="m18 15-6-6-6 6"/>"#),
    ("chevron-right", false, r#"<path d="m9 18 6-6-6-6"/>"#),
    ("chevron-left", false, r#"<path d="m15 18-6-6 6-6"/>"#),
    (
        "list-plus",
        false,
        r#"<path d="M11 12H3"/><path d="M16 6H3"/><path d="M16 18H3"/><path d="M18 9v6"/><path d="M21 12h-6"/>"#,
    ),
    (
        "list-start",
        false,
        r#"<path d="M16 12H3"/><path d="M16 18H3"/><path d="M10 6H3"/><path d="M21 18V8a2 2 0 0 0-2-2h-5"/><path d="m16 8-2-2 2-2"/>"#,
    ),
    (
        "trash",
        false,
        r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
    ),
    (
        "more",
        true,
        r#"<circle cx="5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="19" cy="12" r="1.6"/>"#,
    ),
    ("gauge", false, r#"<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>"#),
    (
        "refresh",
        false,
        r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#,
    ),
    ("lyrics", false, r#"<path d="M17 6H3"/><path d="M21 12H3"/><path d="M15 18H3"/>"#),
    (
        "wave",
        false,
        r#"<path d="M2 10v3"/><path d="M6 6v11"/><path d="M10 3v18"/><path d="M14 8v7"/><path d="M18 5v13"/><path d="M22 10v3"/>"#,
    ),
    ("moon", false, r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#),
    ("expand", false, r#"<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/>"#),
    ("arrow-up", false, r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#),
    ("arrow-down", false, r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#),
    (
        "file-down",
        false,
        r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M12 18v-6"/><path d="m9 15 3 3 3-3"/>"#,
    ),
    (
        "file-up",
        false,
        r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M12 12v6"/><path d="m15 15-3-3-3 3"/>"#,
    ),
    ("check", false, r#"<path d="M20 6 9 17l-5-5"/>"#),
    (
        "playlist",
        false,
        r#"<path d="M21 15V6"/><path d="M18.5 18a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z"/><path d="M12 12H3"/><path d="M16 6H3"/><path d="M12 18H3"/>"#,
    ),
    (
        "sparkles",
        false,
        r#"<path d="M9.94 15.5A2 2 0 0 0 8.5 14.06l-6.13-1.58a.5.5 0 0 1 0-.96L8.5 9.94A2 2 0 0 0 9.94 8.5l1.58-6.14a.5.5 0 0 1 .96 0L14.06 8.5A2 2 0 0 0 15.5 9.94l6.14 1.58a.5.5 0 0 1 0 .96L15.5 14.06a2 2 0 0 0-1.44 1.44l-1.58 6.13a.5.5 0 0 1-.96 0Z"/>"#,
    ),
    ("info", false, r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#),
    (
        "cast",
        false,
        r#"<path d="M2 8V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-6"/><path d="M2 12a9 9 0 0 1 8 8"/><path d="M2 16a5 5 0 0 1 4 4"/><line x1="2" x2="2.01" y1="20" y2="20"/>"#,
    ),
    ("star", false, r#"<path d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z"/>"#),
    ("star-fill", true, r#"<path d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z"/>"#),
    (
        "wand",
        false,
        r#"<path d="M15 4V2"/><path d="M15 16v-2"/><path d="M8 9h2"/><path d="M20 9h2"/><path d="M17.8 11.8 19 13"/><path d="M15 9h.01"/><path d="M17.8 6.2 19 5"/><path d="m3 21 9-9"/><path d="M12.2 6.2 11 5"/>"#,
    ),
    (
        "calendar",
        false,
        r#"<rect width="18" height="18" x="3" y="4" rx="2"/><path d="M16 2v4"/><path d="M8 2v4"/><path d="M3 10h18"/><path d="M12 14v4"/><path d="M10 16h4"/>"#,
    ),
];

pub fn svg_source(name: &str) -> Option<String> {
    let (_, filled, body) = ICONS.iter().find(|(n, _, _)| *n == name)?;
    let head = if *filled { FILL_HEAD } else { STROKE_HEAD };
    Some(format!("{head}{body}</svg>"))
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_start_matches("icons/").trim_end_matches(".svg");
        Ok(svg_source(name).map(|s| Cow::Owned(s.into_bytes())))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        if path.trim_end_matches('/') != "icons" && !path.is_empty() {
            return Ok(Vec::new());
        }
        Ok(ICONS.iter().map(|(n, _, _)| SharedString::from(format!("icons/{n}.svg"))).collect())
    }
}

/// Nomes de ícones como constantes tipadas, evitando erros de digitação.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    SkipForward,
    SkipBack,
    Shuffle,
    Repeat,
    RepeatOne,
    Volume2,
    Volume1,
    VolumeX,
    Heart,
    HeartFill,
    Queue,
    Sliders,
    Search,
    Music,
    Disc,
    User,
    Tag,
    History,
    Trending,
    Folder,
    FolderPlus,
    Plus,
    X,
    Minus,
    Square,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    ChevronLeft,
    ListPlus,
    ListStart,
    Trash,
    More,
    Gauge,
    Refresh,
    Lyrics,
    Wave,
    Moon,
    Expand,
    ArrowUp,
    ArrowDown,
    FileDown,
    FileUp,
    Check,
    Playlist,
    Sparkles,
    Info,
    Cast,
    Star,
    StarFill,
    Wand,
    Calendar,
}

impl Icon {
    pub fn path(self) -> &'static str {
        match self {
            Icon::Play => "icons/play.svg",
            Icon::Pause => "icons/pause.svg",
            Icon::Stop => "icons/stop.svg",
            Icon::SkipForward => "icons/skip-forward.svg",
            Icon::SkipBack => "icons/skip-back.svg",
            Icon::Shuffle => "icons/shuffle.svg",
            Icon::Repeat => "icons/repeat.svg",
            Icon::RepeatOne => "icons/repeat-1.svg",
            Icon::Volume2 => "icons/volume-2.svg",
            Icon::Volume1 => "icons/volume-1.svg",
            Icon::VolumeX => "icons/volume-x.svg",
            Icon::Heart => "icons/heart.svg",
            Icon::HeartFill => "icons/heart-fill.svg",
            Icon::Queue => "icons/queue.svg",
            Icon::Sliders => "icons/sliders.svg",
            Icon::Search => "icons/search.svg",
            Icon::Music => "icons/music.svg",
            Icon::Disc => "icons/disc.svg",
            Icon::User => "icons/user.svg",
            Icon::Tag => "icons/tag.svg",
            Icon::History => "icons/history.svg",
            Icon::Trending => "icons/trending.svg",
            Icon::Folder => "icons/folder.svg",
            Icon::FolderPlus => "icons/folder-plus.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::X => "icons/x.svg",
            Icon::Minus => "icons/minus.svg",
            Icon::Square => "icons/square.svg",
            Icon::ChevronDown => "icons/chevron-down.svg",
            Icon::ChevronUp => "icons/chevron-up.svg",
            Icon::ChevronRight => "icons/chevron-right.svg",
            Icon::ChevronLeft => "icons/chevron-left.svg",
            Icon::ListPlus => "icons/list-plus.svg",
            Icon::ListStart => "icons/list-start.svg",
            Icon::Trash => "icons/trash.svg",
            Icon::More => "icons/more.svg",
            Icon::Gauge => "icons/gauge.svg",
            Icon::Refresh => "icons/refresh.svg",
            Icon::Lyrics => "icons/lyrics.svg",
            Icon::Wave => "icons/wave.svg",
            Icon::Moon => "icons/moon.svg",
            Icon::Expand => "icons/expand.svg",
            Icon::ArrowUp => "icons/arrow-up.svg",
            Icon::ArrowDown => "icons/arrow-down.svg",
            Icon::FileDown => "icons/file-down.svg",
            Icon::FileUp => "icons/file-up.svg",
            Icon::Check => "icons/check.svg",
            Icon::Playlist => "icons/playlist.svg",
            Icon::Sparkles => "icons/sparkles.svg",
            Icon::Info => "icons/info.svg",
            Icon::Cast => "icons/cast.svg",
            Icon::Star => "icons/star.svg",
            Icon::StarFill => "icons/star-fill.svg",
            Icon::Wand => "icons/wand.svg",
            Icon::Calendar => "icons/calendar.svg",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_resolves() {
        let all = [
            Icon::Play,
            Icon::Pause,
            Icon::Stop,
            Icon::SkipForward,
            Icon::SkipBack,
            Icon::Shuffle,
            Icon::Repeat,
            Icon::RepeatOne,
            Icon::Volume2,
            Icon::Volume1,
            Icon::VolumeX,
            Icon::Heart,
            Icon::HeartFill,
            Icon::Queue,
            Icon::Sliders,
            Icon::Search,
            Icon::Music,
            Icon::Disc,
            Icon::User,
            Icon::Tag,
            Icon::History,
            Icon::Trending,
            Icon::Folder,
            Icon::FolderPlus,
            Icon::Plus,
            Icon::X,
            Icon::Minus,
            Icon::Square,
            Icon::ChevronDown,
            Icon::ChevronUp,
            Icon::ChevronRight,
            Icon::ChevronLeft,
            Icon::ListPlus,
            Icon::ListStart,
            Icon::Trash,
            Icon::More,
            Icon::Gauge,
            Icon::Refresh,
            Icon::Lyrics,
            Icon::Wave,
            Icon::Moon,
            Icon::Expand,
            Icon::ArrowUp,
            Icon::ArrowDown,
            Icon::FileDown,
            Icon::FileUp,
            Icon::Check,
            Icon::Playlist,
            Icon::Sparkles,
            Icon::Info,
            Icon::Cast,
            Icon::Star,
            Icon::StarFill,
            Icon::Wand,
            Icon::Calendar,
        ];
        for icon in all {
            let loaded = Assets.load(icon.path()).unwrap();
            assert!(loaded.is_some(), "ícone ausente: {}", icon.path());
        }
    }
}

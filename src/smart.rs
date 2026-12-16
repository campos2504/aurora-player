//! Playlists inteligentes: regras sobre tags e estatísticas que se atualizam sozinhas.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::library::{Library, Track, TrackIx, fold};

const DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Duration,
    Plays,
    Favorite,
    Rating,
    Added,
    LastPlayed,
    Format,
    Path,
}

/// Tipo de valor de um campo, que define os operadores possíveis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Bool,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Contains,
    NotContains,
    Is,
    IsNot,
    StartsWith,
    Greater,
    Less,
    Between,
    InLast,
    NotInLast,
    IsTrue,
    IsFalse,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartSort {
    #[default]
    Library,
    Random,
    MostPlayed,
    RecentlyPlayed,
    Added,
    Title,
    Artist,
    Album,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    #[serde(default)]
    pub value: String,
    /// Limite superior de "entre".
    #[serde(default)]
    pub value2: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartPlaylist {
    pub name: String,
    /// `true`: todas as regras precisam valer; `false`: qualquer uma basta.
    pub match_all: bool,
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub sort: SmartSort,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Estatísticas do usuário que as regras consultam.
pub struct Stats<'a> {
    pub favorites: &'a HashSet<PathBuf>,
    pub play_counts: &'a HashMap<PathBuf, u32>,
    pub last_played: &'a HashMap<PathBuf, u64>,
    pub ratings: &'a HashMap<PathBuf, u8>,
    /// Agora (segundos Unix), para as regras "nos últimos N dias".
    pub now: u64,
    /// Semente da ordem aleatória (estável enquanto não muda).
    pub seed: u64,
}

impl<'a> Stats<'a> {
    /// Estatísticas do estado salvo, agora, com a semente da ordem aleatória.
    pub fn new(st: &'a crate::state::PersistedState, seed: u64) -> Self {
        Stats {
            favorites: &st.favorites,
            play_counts: &st.play_counts,
            last_played: &st.last_played,
            ratings: &st.ratings,
            now: now_secs(),
            seed,
        }
    }
}

pub const FIELDS: &[Field] = &[
    Field::Title,
    Field::Artist,
    Field::Album,
    Field::AlbumArtist,
    Field::Genre,
    Field::Year,
    Field::Duration,
    Field::Plays,
    Field::Favorite,
    Field::Rating,
    Field::Added,
    Field::LastPlayed,
    Field::Format,
    Field::Path,
];

pub const SORTS: &[SmartSort] = &[
    SmartSort::Library,
    SmartSort::Random,
    SmartSort::MostPlayed,
    SmartSort::RecentlyPlayed,
    SmartSort::Added,
    SmartSort::Title,
    SmartSort::Artist,
    SmartSort::Album,
];

impl Field {
    pub fn kind(self) -> Kind {
        match self {
            Field::Title
            | Field::Artist
            | Field::Album
            | Field::AlbumArtist
            | Field::Genre
            | Field::Format
            | Field::Path => Kind::Text,
            Field::Year | Field::Duration | Field::Plays | Field::Rating => Kind::Number,
            Field::Favorite => Kind::Bool,
            Field::Added | Field::LastPlayed => Kind::Date,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Título",
            Field::Artist => "Artista",
            Field::Album => "Álbum",
            Field::AlbumArtist => "Artista do álbum",
            Field::Genre => "Gênero",
            Field::Year => "Ano",
            Field::Duration => "Duração (min)",
            Field::Plays => "Reproduções",
            Field::Favorite => "Favorita",
            Field::Rating => "Avaliação",
            Field::Added => "Adicionada em",
            Field::LastPlayed => "Última reprodução",
            Field::Format => "Formato",
            Field::Path => "Pasta/caminho",
        }
    }
}

impl Kind {
    pub fn ops(self) -> &'static [Op] {
        match self {
            Kind::Text => &[Op::Contains, Op::NotContains, Op::Is, Op::IsNot, Op::StartsWith],
            Kind::Number => &[Op::Is, Op::IsNot, Op::Greater, Op::Less, Op::Between],
            Kind::Bool => &[Op::IsTrue, Op::IsFalse],
            Kind::Date => &[Op::InLast, Op::NotInLast],
        }
    }
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Contains => "contém",
            Op::NotContains => "não contém",
            Op::Is => "é",
            Op::IsNot => "não é",
            Op::StartsWith => "começa com",
            Op::Greater => "maior que",
            Op::Less => "menor que",
            Op::Between => "entre",
            Op::InLast => "nos últimos",
            Op::NotInLast => "não nos últimos",
            Op::IsTrue => "é verdadeiro",
            Op::IsFalse => "é falso",
        }
    }

    /// Quantos valores o operador pede (0, 1 ou 2).
    pub fn arity(self) -> usize {
        match self {
            Op::IsTrue | Op::IsFalse => 0,
            Op::Between => 2,
            _ => 1,
        }
    }
}

impl SmartSort {
    pub fn label(self) -> &'static str {
        match self {
            SmartSort::Library => "Ordem da biblioteca",
            SmartSort::Random => "Aleatória",
            SmartSort::MostPlayed => "Mais tocadas",
            SmartSort::RecentlyPlayed => "Tocadas recentemente",
            SmartSort::Added => "Adicionadas recentemente",
            SmartSort::Title => "Título",
            SmartSort::Artist => "Artista",
            SmartSort::Album => "Álbum",
        }
    }
}

impl Rule {
    pub fn new(field: Field) -> Self {
        Rule { field, op: field.kind().ops()[0], value: String::new(), value2: String::new() }
    }

    fn with(field: Field, op: Op, value: &str) -> Self {
        Rule { field, op, value: value.into(), value2: String::new() }
    }

    /// Descrição curta, para o cabeçalho da playlist ("Gênero contém rock").
    pub fn summary(&self) -> String {
        let field = match self.field {
            Field::Added => "Adicionada",
            Field::LastPlayed => "Tocada",
            f => f.label().trim_end_matches(" (min)"),
        };
        let unit = if self.field == Field::Duration { " min" } else { "" };
        match (self.op.arity(), self.field.kind()) {
            (0, _) => format!("{field} {}", self.op.label()),
            (2, _) => format!("{field} entre {} e {}{unit}", self.value.trim(), self.value2.trim()),
            (_, Kind::Date) => format!("{field} {} {} dias", self.op.label(), self.value.trim()),
            (_, Kind::Text) => format!("{field} {} “{}”", self.op.label(), self.value.trim()),
            _ => format!("{field} {} {}{unit}", self.op.label(), self.value.trim()),
        }
    }

    pub fn matches(&self, t: &Track, stats: &Stats) -> bool {
        match self.field.kind() {
            Kind::Text => {
                let hay = fold(&text_value(self.field, t));
                let needle = fold(self.value.trim());
                match self.op {
                    Op::Contains => hay.contains(&needle),
                    Op::NotContains => !hay.contains(&needle),
                    Op::Is => hay == needle,
                    Op::IsNot => hay != needle,
                    Op::StartsWith => hay.starts_with(&needle),
                    _ => false,
                }
            }
            Kind::Number => {
                let v = number_value(self.field, t, stats);
                let a = parse_number(self.field, &self.value);
                match (self.op, a) {
                    (Op::Is, Some(a)) => (v - a).abs() < 1e-6,
                    (Op::IsNot, Some(a)) => (v - a).abs() >= 1e-6,
                    (Op::Greater, Some(a)) => v > a,
                    (Op::Less, Some(a)) => v < a,
                    (Op::Between, Some(a)) => match parse_number(self.field, &self.value2) {
                        Some(b) => v >= a.min(b) && v <= a.max(b),
                        None => false,
                    },
                    _ => false,
                }
            }
            Kind::Bool => {
                let v = match self.field {
                    Field::Favorite => stats.favorites.contains(&t.path),
                    _ => false,
                };
                match self.op {
                    Op::IsTrue => v,
                    Op::IsFalse => !v,
                    _ => false,
                }
            }
            Kind::Date => {
                let when = match self.field {
                    Field::Added => Some(t.added).filter(|&a| a > 0),
                    _ => stats.last_played.get(&t.path).copied(),
                };
                let Some(days) = self.value.trim().replace(',', ".").parse::<f64>().ok() else { return false };
                let since = stats.now.saturating_sub((days.max(0.0) * DAY as f64) as u64);
                let recent = when.is_some_and(|w| w >= since);
                match self.op {
                    Op::InLast => recent,
                    Op::NotInLast => !recent,
                    _ => false,
                }
            }
        }
    }
}

fn text_value(field: Field, t: &Track) -> String {
    match field {
        Field::Title => t.title.clone(),
        Field::Artist => t.artist.clone(),
        Field::Album => t.album.clone(),
        Field::AlbumArtist => t.album_artist_name().to_string(),
        Field::Genre => t.genre.clone(),
        Field::Format => t.format.clone(),
        Field::Path => t.path.to_string_lossy().into_owned(),
        _ => String::new(),
    }
}

fn number_value(field: Field, t: &Track, stats: &Stats) -> f64 {
    match field {
        Field::Year => t.year.unwrap_or(0) as f64,
        Field::Duration => t.duration_ms as f64 / 1000.0,
        Field::Plays => stats.play_counts.get(&t.path).copied().unwrap_or(0) as f64,
        Field::Rating => stats.ratings.get(&t.path).copied().unwrap_or(0) as f64,
        _ => 0.0,
    }
}

/// Número digitado pelo usuário. Duração aceita minutos ("4", "3,5") ou "m:ss" e vira segundos.
fn parse_number(field: Field, s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    if field == Field::Duration {
        if let Some((m, sec)) = s.split_once(':') {
            return Some(m.trim().parse::<f64>().ok()? * 60.0 + sec.trim().parse::<f64>().ok()?);
        }
        return s.parse::<f64>().ok().map(|m| m * 60.0);
    }
    s.parse().ok()
}

impl SmartPlaylist {
    pub fn summary(&self) -> String {
        if self.rules.is_empty() {
            return "Todas as faixas".into();
        }
        let joiner = if self.match_all { " e " } else { " ou " };
        let mut s = self.rules.iter().map(Rule::summary).collect::<Vec<_>>().join(joiner);
        if let Some(n) = self.limit {
            s.push_str(&format!(" · até {n}"));
        }
        s
    }

    pub fn matches(&self, t: &Track, stats: &Stats) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        if self.match_all {
            self.rules.iter().all(|r| r.matches(t, stats))
        } else {
            self.rules.iter().any(|r| r.matches(t, stats))
        }
    }

    /// Índices das faixas que entram na playlist, já ordenados e limitados.
    pub fn evaluate(&self, lib: &Library, stats: &Stats) -> Vec<TrackIx> {
        let mut out: Vec<TrackIx> = lib.ixs().filter(|&i| self.matches(&lib.tracks[i], stats)).collect();
        let plays = |i: TrackIx| stats.play_counts.get(&lib.tracks[i].path).copied().unwrap_or(0);
        let last = |i: TrackIx| stats.last_played.get(&lib.tracks[i].path).copied().unwrap_or(0);
        let text = |i: TrackIx, f: Field| fold(&text_value(f, &lib.tracks[i]));
        match self.sort {
            SmartSort::Library => {}
            SmartSort::Random => out.sort_by_cached_key(|&i| shuffle_key(stats.seed, &lib.tracks[i].path)),
            // Desempates pela ordem da biblioteca (sort estável).
            SmartSort::MostPlayed => out.sort_by_key(|&i| std::cmp::Reverse(plays(i))),
            SmartSort::RecentlyPlayed => out.sort_by_key(|&i| std::cmp::Reverse(last(i))),
            SmartSort::Added => out.sort_by_key(|&i| std::cmp::Reverse(lib.tracks[i].added)),
            SmartSort::Title => out.sort_by_cached_key(|&i| text(i, Field::Title)),
            SmartSort::Artist => out.sort_by_cached_key(|&i| text(i, Field::Artist)),
            SmartSort::Album => out.sort_by_cached_key(|&i| text(i, Field::Album)),
        }
        if let Some(n) = self.limit {
            out.truncate(n);
        }
        out
    }

    /// Playlists criadas na primeira execução.
    pub fn defaults() -> Vec<SmartPlaylist> {
        vec![
            SmartPlaylist {
                name: "Adicionadas recentemente".into(),
                match_all: true,
                rules: vec![Rule::with(Field::Added, Op::InLast, "30")],
                sort: SmartSort::Added,
                limit: None,
            },
            SmartPlaylist {
                name: "Favoritas".into(),
                match_all: true,
                rules: vec![Rule::with(Field::Favorite, Op::IsTrue, "")],
                sort: SmartSort::Library,
                limit: None,
            },
            SmartPlaylist {
                name: "Nunca tocadas".into(),
                match_all: true,
                rules: vec![Rule::with(Field::Plays, Op::Is, "0")],
                sort: SmartSort::Random,
                limit: None,
            },
            SmartPlaylist {
                name: "Top 25".into(),
                match_all: true,
                rules: vec![Rule::with(Field::Plays, Op::Greater, "0")],
                sort: SmartSort::MostPlayed,
                limit: Some(25),
            },
        ]
    }
}

fn shuffle_key(seed: u64, path: &Path) -> u64 {
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    for b in path.as_os_str().as_encoded_bytes() {
        h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

pub use crate::clock::now_secs;

/// Data no formato dd/mm/aaaa (UTC), sem depender de bibliotecas de calendário.
pub fn format_date(secs: u64) -> String {
    let days = (secs / DAY) as i64;
    // Algoritmo "civil from days" de Howard Hinnant.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    struct Fixture {
        lib: Library,
        favorites: HashSet<PathBuf>,
        plays: HashMap<PathBuf, u32>,
        last: HashMap<PathBuf, u64>,
        ratings: HashMap<PathBuf, u8>,
    }

    impl Fixture {
        fn stats(&self) -> Stats<'_> {
            Stats {
                favorites: &self.favorites,
                play_counts: &self.plays,
                last_played: &self.last,
                ratings: &self.ratings,
                now: NOW,
                seed: 7,
            }
        }

        /// Títulos das faixas que passam na playlist.
        fn titles(&self, pl: &SmartPlaylist) -> Vec<String> {
            pl.evaluate(&self.lib, &self.stats()).into_iter().map(|i| self.lib.tracks[i].title.clone()).collect()
        }

        fn one(&self, rule: Rule) -> Vec<String> {
            let mut v = self.titles(&single(rule));
            v.sort();
            v
        }
    }

    fn single(rule: Rule) -> SmartPlaylist {
        SmartPlaylist { name: "t".into(), match_all: true, rules: vec![rule], sort: SmartSort::Title, limit: None }
    }

    fn rule(field: Field, op: Op, value: &str) -> Rule {
        Rule::with(field, op, value)
    }

    fn fixture() -> Fixture {
        let mk = |title: &str, artist: &str, genre: &str, year: u16, secs: u64, added_days_ago: u64, fmt: &str| Track {
            path: PathBuf::from(format!("/music/{artist}/{title}.{}", fmt.to_lowercase())),
            title: title.into(),
            artist: artist.into(),
            album: format!("{artist} Album"),
            genre: genre.into(),
            year: Some(year),
            duration_ms: secs * 1000,
            format: fmt.into(),
            added: NOW - added_days_ago * DAY,
            ..Default::default()
        };
        let lib = Library::from_tracks(vec![
            mk("Águas de Março", "Elis", "MPB", 1974, 210, 2, "FLAC"),
            mk("Garota", "Tom", "Bossa Nova", 1962, 190, 40, "MP3"),
            mk("Rock Song", "Band", "Rock", 1999, 320, 10, "MP3"),
            mk("Long Jam", "Band", "Rock; Jam", 2005, 900, 400, "FLAC"),
        ]);
        let path = |t: &str| lib.tracks.iter().find(|x| x.title == t).unwrap().path.clone();
        let favorites = [path("Garota")].into_iter().collect();
        let plays = [(path("Garota"), 12), (path("Rock Song"), 3), (path("Long Jam"), 0)].into_iter().collect();
        let last = [(path("Garota"), NOW - DAY), (path("Rock Song"), NOW - 60 * DAY)].into_iter().collect();
        let ratings = [(path("Garota"), 5), (path("Águas de Março"), 4), (path("Rock Song"), 2)].into_iter().collect();
        Fixture { lib, favorites, plays, last, ratings }
    }

    #[test]
    fn text_ops() {
        let f = fixture();
        assert_eq!(f.one(rule(Field::Title, Op::Contains, "agua")), vec!["Águas de Março"]);
        assert_eq!(f.one(rule(Field::Genre, Op::NotContains, "rock")), vec!["Garota", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Artist, Op::Is, "band")), vec!["Long Jam", "Rock Song"]);
        assert_eq!(f.one(rule(Field::Artist, Op::IsNot, "Band")), vec!["Garota", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Genre, Op::StartsWith, "bossa")), vec!["Garota"]);
        assert_eq!(f.one(rule(Field::Format, Op::Is, "flac")), vec!["Long Jam", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Path, Op::Contains, "/music/tom/")), vec!["Garota"]);
    }

    #[test]
    fn number_ops() {
        let f = fixture();
        assert_eq!(f.one(rule(Field::Year, Op::Less, "1970")), vec!["Garota"]);
        assert_eq!(f.one(rule(Field::Year, Op::Greater, "1998")), vec!["Long Jam", "Rock Song"]);
        let between = Rule { value2: "1980".into(), ..rule(Field::Year, Op::Between, "1960") };
        assert_eq!(f.one(between), vec!["Garota", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Plays, Op::Is, "0")), vec!["Long Jam", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Plays, Op::IsNot, "0")), vec!["Garota", "Rock Song"]);
        assert_eq!(f.one(rule(Field::Rating, Op::Greater, "3")), vec!["Garota", "Águas de Março"]);
        // Duração em minutos ou m:ss.
        assert_eq!(f.one(rule(Field::Duration, Op::Greater, "10")), vec!["Long Jam"]);
        assert_eq!(f.one(rule(Field::Duration, Op::Less, "3:20")), vec!["Garota"]);
        // Valor inválido não casa com nada.
        assert!(f.one(rule(Field::Year, Op::Is, "abc")).is_empty());
    }

    #[test]
    fn bool_and_date_ops() {
        let f = fixture();
        assert_eq!(f.one(rule(Field::Favorite, Op::IsTrue, "")), vec!["Garota"]);
        assert_eq!(f.one(rule(Field::Favorite, Op::IsFalse, "")).len(), 3);
        assert_eq!(f.one(rule(Field::Added, Op::InLast, "30")), vec!["Rock Song", "Águas de Março"]);
        assert_eq!(f.one(rule(Field::Added, Op::NotInLast, "30")), vec!["Garota", "Long Jam"]);
        assert_eq!(f.one(rule(Field::LastPlayed, Op::InLast, "7")), vec!["Garota"]);
        // Nunca tocada conta como "não nos últimos N dias".
        assert_eq!(f.one(rule(Field::LastPlayed, Op::NotInLast, "7")), vec!["Long Jam", "Rock Song", "Águas de Março"]);
    }

    #[test]
    fn match_any_sort_and_limit() {
        let f = fixture();
        let mut pl = SmartPlaylist {
            name: "x".into(),
            match_all: false,
            rules: vec![rule(Field::Genre, Op::Contains, "rock"), rule(Field::Favorite, Op::IsTrue, "")],
            sort: SmartSort::MostPlayed,
            limit: Some(2),
        };
        assert_eq!(f.titles(&pl), vec!["Garota", "Rock Song"]);
        pl.match_all = true;
        assert!(f.titles(&pl).is_empty());
        pl.rules.clear();
        pl.limit = None;
        pl.sort = SmartSort::Added;
        assert_eq!(f.titles(&pl), vec!["Águas de Março", "Rock Song", "Garota", "Long Jam"]);
        pl.sort = SmartSort::RecentlyPlayed;
        assert_eq!(f.titles(&pl)[..2], ["Garota".to_string(), "Rock Song".to_string()]);
        // Aleatória: estável para a mesma semente.
        pl.sort = SmartSort::Random;
        assert_eq!(f.titles(&pl), f.titles(&pl));
        assert_eq!(f.titles(&pl).len(), 4);
    }

    #[test]
    fn defaults_work() {
        let f = fixture();
        let d = SmartPlaylist::defaults();
        assert_eq!(d.len(), 4);
        let mut recent = f.titles(&d[0]);
        recent.sort();
        assert_eq!(recent, vec!["Rock Song", "Águas de Março"]);
        assert_eq!(f.titles(&d[1]), vec!["Garota"]);
        assert_eq!(f.titles(&d[3]), vec!["Garota", "Rock Song"]);
        assert_eq!(d[3].summary(), "Reproduções maior que 0 · até 25");
        assert_eq!(d[0].summary(), "Adicionada nos últimos 30 dias");
        assert_eq!(single(rule(Field::Genre, Op::Contains, "rock")).summary(), "Gênero contém “rock”");
    }

    #[test]
    fn serde_roundtrip_and_dates() {
        let pl = &SmartPlaylist::defaults()[3];
        let json = serde_json::to_string(pl).unwrap();
        assert_eq!(&serde_json::from_str::<SmartPlaylist>(&json).unwrap(), pl);
        assert_eq!(format_date(0), "01/01/1970");
        assert_eq!(format_date(1_700_000_000), "14/11/2023");
    }
}

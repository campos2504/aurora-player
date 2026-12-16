//! Estado da navegação (página, histórico, busca, ordem, linhas, seleção) e o cálculo puro
//! das linhas de cada página ([`RowSource`]).

use std::cmp::Ordering;
use std::path::PathBuf;

use gpui::{Entity, Subscription, UniformListScrollHandle};

use super::DragPayload;
use super::input::TextInput;
use super::page::Page;
use super::selection::Selection;
use crate::library::{Library, TrackIx, fold};
use crate::smart;
use crate::state::PersistedState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Natural,
    Title,
    Artist,
    Album,
    Duration,
    Plays,
    Added,
    Rating,
}

/// Campo de busca. O texto confirmado fica espelhado em `text` para filtrar sem `cx`.
pub struct Search {
    pub text: String,
    pub input: Entity<TextInput>,
    pub(super) _sub: Subscription,
}

/// O que identifica um cálculo de linhas: página, busca, ordem e um resumo do tamanho da
/// biblioteca e das listas do usuário (mudou → recalcula).
type RowsKey = (Page, String, SortKey, bool, usize);

pub struct Browse {
    pub page: Page,
    pub history: Vec<Page>,
    pub search: Search,
    /// Coluna e direção (`true` = crescente).
    pub sort: (SortKey, bool),
    /// Faixas da lista da página atual, na ordem exibida.
    pub rows: Vec<TrackIx>,
    /// Itens (álbuns, artistas ou gêneros) da grade da página atual.
    pub grid: Vec<usize>,
    pub(super) rows_key: Option<RowsKey>,
    /// Página, busca e ordem do último cálculo (para saber se a seleção ainda vale).
    pub(super) rows_view: Option<(Page, String, SortKey, bool)>,
    pub list_scroll: UniformListScrollHandle,
    pub selection: Selection,
    /// Linhas e faixas selecionadas, calculadas uma vez por quadro para o arrasto.
    pub drag_payload: Option<DragPayload>,
}

impl Browse {
    pub fn new(search: Search) -> Self {
        Self {
            page: Page::Songs,
            history: Vec::new(),
            search,
            sort: (SortKey::Natural, true),
            rows: Vec::new(),
            grid: Vec::new(),
            rows_key: None,
            rows_view: None,
            list_scroll: UniformListScrollHandle::new(),
            selection: Selection::default(),
            drag_payload: None,
        }
    }
}

/// De onde saem as linhas das páginas: biblioteca, listas do usuário e a semente da ordem
/// aleatória das playlists inteligentes.
#[derive(Clone, Copy)]
pub struct RowSource<'a> {
    pub lib: &'a Library,
    pub st: &'a PersistedState,
    pub smart_seed: u64,
}

impl RowSource<'_> {
    /// Linhas de uma página de lista: faixas da página que contêm todos os termos da busca,
    /// na ordem escolhida.
    pub fn rows(&self, page: Page, query: &str, sort: (SortKey, bool)) -> Vec<TrackIx> {
        let terms = search_terms(query);
        let mut rows = self.page_tracks(page);
        if !terms.is_empty() {
            let terms: Vec<&str> = terms.iter().map(String::as_str).collect();
            rows.retain(|&i| terms.iter().all(|term| self.lib.tracks[i].search_key.contains(term)));
        }
        self.sort(&mut rows, sort);
        rows
    }

    /// Faixas de uma página de lista, na ordem natural dela (antes de busca e ordenação).
    pub fn page_tracks(&self, page: Page) -> Vec<TrackIx> {
        let (lib, st) = (self.lib, self.st);
        let in_library = |paths: &[PathBuf]| -> Vec<TrackIx> { paths.iter().filter_map(|p| lib.ix_of(p)).collect() };
        match page {
            Page::Songs => lib.ixs().collect(),
            Page::Favorites => lib.ixs().filter(|&i| st.favorites.contains(&lib.tracks[i].path)).collect(),
            Page::Recent => in_library(&st.recent),
            Page::MostPlayed => {
                let mut v: Vec<(TrackIx, u32)> =
                    st.play_counts.iter().filter_map(|(p, c)| lib.ix_of(p).map(|i| (i, *c))).collect();
                v.sort_by_key(|&(_, plays)| std::cmp::Reverse(plays));
                v.into_iter().take(100).map(|(i, _)| i).collect()
            }
            Page::RecentlyAdded => {
                let mut v: Vec<TrackIx> = lib.ixs().collect();
                v.sort_by_key(|&i| std::cmp::Reverse(lib.tracks[i].added));
                v.truncate(500);
                v
            }
            Page::Album(a) => lib.albums.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Artist(a) => lib.artists.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Genre(g) => lib.genres.get(g).map(|g| g.tracks.clone()).unwrap_or_default(),
            Page::Playlist(p) => st.playlists.get(p).map(|pl| in_library(&pl.tracks)).unwrap_or_default(),
            Page::Smart(i) => st
                .smart_playlists
                .get(i)
                .map(|pl| pl.evaluate(lib, &smart::Stats::new(st, self.smart_seed)))
                .unwrap_or_default(),
            Page::Folders => lib.folders.first().map(|f| f.tracks.clone()).unwrap_or_default(),
            Page::Folder(f) => lib.folders.get(f).map(|f| f.tracks.clone()).unwrap_or_default(),
            Page::Albums | Page::Artists | Page::Genres | Page::Queue | Page::NowPlaying | Page::Settings => Vec::new(),
        }
    }

    /// Ordena pela coluna escolhida (a ordem natural fica como está; empates mantêm a ordem).
    pub fn sort(&self, rows: &mut [TrackIx], (key, asc): (SortKey, bool)) {
        let (lib, st) = (self.lib, self.st);
        let rating = |i: TrackIx| st.ratings.get(&lib.tracks[i].path).copied().unwrap_or(0);
        match key {
            SortKey::Natural => {}
            SortKey::Plays => {
                // Uma busca no mapa por faixa, não duas por comparação.
                rows.sort_by_cached_key(|&i| st.play_counts.get(&lib.tracks[i].path).copied().unwrap_or(0));
                if !asc {
                    rows.reverse();
                }
            }
            _ => rows.sort_by(|&a, &b| {
                let (ta, tb) = (&lib.tracks[a], &lib.tracks[b]);
                let ord = match key {
                    SortKey::Title => ta.sort_title.cmp(&tb.sort_title),
                    SortKey::Artist => ta.sort_artist.cmp(&tb.sort_artist),
                    SortKey::Album => ta.sort_album.cmp(&tb.sort_album).then(ta.track_no.cmp(&tb.track_no)),
                    SortKey::Duration => ta.duration_ms.cmp(&tb.duration_ms),
                    SortKey::Added => ta.added.cmp(&tb.added),
                    SortKey::Rating => rating(a).cmp(&rating(b)),
                    SortKey::Plays | SortKey::Natural => Ordering::Equal,
                };
                if asc { ord } else { ord.reverse() }
            }),
        }
    }

    /// Itens de uma página de grade que contêm todos os termos da busca.
    pub fn grid(&self, page: Page, query: &str) -> Vec<usize> {
        let lib = self.lib;
        let terms = search_terms(query);
        let matching = |n: usize, hay: &dyn Fn(usize) -> String| -> Vec<usize> {
            (0..n).filter(|&i| terms.iter().all(|t| fold(&hay(i)).contains(t.as_str()))).collect()
        };
        match page {
            Page::Albums => {
                matching(lib.albums.len(), &|i| format!("{} {}", lib.albums[i].title, lib.albums[i].artist))
            }
            Page::Artists => matching(lib.artists.len(), &|i| lib.artists[i].name.clone()),
            Page::Genres => matching(lib.genres.len(), &|i| lib.genres[i].name.clone()),
            _ => Vec::new(),
        }
    }
}

/// Termos da busca sem acentos e em minúsculas.
fn search_terms(query: &str) -> Vec<String> {
    fold(query.trim()).split_whitespace().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Track;
    use crate::state::Playlist;

    fn track(title: &str, artist: &str, album: &str, n: u32, ms: u64, added: u64) -> Track {
        Track {
            path: PathBuf::from(format!("/m/{artist}/{album}/{title}.mp3")),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            track_no: Some(n),
            duration_ms: ms,
            added,
            ..Default::default()
        }
    }

    fn library() -> Library {
        Library::from_tracks(vec![
            track("Canção do Mar", "Marina", "Oceanic", 1, 200_000, 30),
            track("Deep Blue", "Marina", "Oceanic", 2, 100_000, 10),
            track("Highway", "Sunsets", "Golden", 1, 300_000, 20),
        ])
    }

    fn titles(lib: &Library, rows: &[TrackIx]) -> Vec<String> {
        rows.iter().map(|&i| lib.tracks[i].title.clone()).collect()
    }

    fn path(lib: &Library, title: &str) -> PathBuf {
        lib.tracks.iter().find(|t| t.title == title).unwrap().path.clone()
    }

    #[test]
    fn search_and_sort() {
        let lib = library();
        let st = PersistedState::default();
        let src = RowSource { lib: &lib, st: &st, smart_seed: 0 };
        let natural = (SortKey::Natural, true);
        assert_eq!(titles(&lib, &src.rows(Page::Songs, "", natural)), ["Canção do Mar", "Deep Blue", "Highway"]);
        // Busca sem acentos, todos os termos.
        assert_eq!(titles(&lib, &src.rows(Page::Songs, "  CANCAO mar ", natural)), ["Canção do Mar"]);
        assert!(src.rows(Page::Songs, "cancao highway", natural).is_empty());
        assert_eq!(
            titles(&lib, &src.rows(Page::Songs, "", (SortKey::Duration, false))),
            ["Highway", "Canção do Mar", "Deep Blue"]
        );
        assert_eq!(
            titles(&lib, &src.rows(Page::Songs, "", (SortKey::Added, true))),
            ["Deep Blue", "Highway", "Canção do Mar"]
        );
        assert_eq!(
            titles(&lib, &src.rows(Page::RecentlyAdded, "", natural)),
            ["Canção do Mar", "Highway", "Deep Blue"]
        );
        // Páginas sem lista de faixas.
        assert!(src.rows(Page::Albums, "", natural).is_empty());
    }

    #[test]
    fn user_lists_favorites_plays_and_ratings() {
        let lib = library();
        let mut st = PersistedState::default();
        st.favorites.insert(path(&lib, "Highway"));
        st.play_counts.insert(path(&lib, "Deep Blue"), 5);
        st.play_counts.insert(path(&lib, "Highway"), 2);
        st.ratings.insert(path(&lib, "Canção do Mar"), 4);
        // A playlist guarda a ordem dela; faixas fora da biblioteca somem.
        st.playlists.push(Playlist {
            name: "P".into(),
            tracks: vec![path(&lib, "Highway"), PathBuf::from("/fora.mp3"), path(&lib, "Deep Blue")],
        });
        let src = RowSource { lib: &lib, st: &st, smart_seed: 0 };
        let natural = (SortKey::Natural, true);
        assert_eq!(titles(&lib, &src.rows(Page::Favorites, "", natural)), ["Highway"]);
        assert_eq!(titles(&lib, &src.rows(Page::MostPlayed, "", natural)), ["Deep Blue", "Highway"]);
        assert_eq!(titles(&lib, &src.rows(Page::Playlist(0), "", natural)), ["Highway", "Deep Blue"]);
        assert!(src.rows(Page::Playlist(9), "", natural).is_empty());
        assert_eq!(
            titles(&lib, &src.rows(Page::Songs, "", (SortKey::Plays, false))),
            ["Deep Blue", "Highway", "Canção do Mar"]
        );
        assert_eq!(titles(&lib, &src.rows(Page::Songs, "", (SortKey::Rating, false)))[0], "Canção do Mar");
    }

    #[test]
    fn album_page_and_grid_search() {
        let lib = library();
        let st = PersistedState::default();
        let src = RowSource { lib: &lib, st: &st, smart_seed: 0 };
        let oceanic = lib.albums.iter().position(|a| a.title == "Oceanic").unwrap();
        assert_eq!(
            titles(&lib, &src.rows(Page::Album(oceanic), "", (SortKey::Natural, true))),
            ["Canção do Mar", "Deep Blue"]
        );
        assert_eq!(src.grid(Page::Albums, "").len(), 2);
        let found = src.grid(Page::Albums, "sunsets");
        assert_eq!(found.iter().map(|&i| lib.albums[i].title.as_str()).collect::<Vec<_>>(), ["Golden"]);
        assert_eq!(src.grid(Page::Artists, "mar").len(), 1);
        assert!(src.grid(Page::Songs, "").is_empty());
    }
}

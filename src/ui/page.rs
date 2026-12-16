//! As páginas do app e o que cada uma é: tipo de tela, títulos, item da barra lateral,
//! texto de lista vazia, faixas exibidas e como ela sobrevive a uma biblioteca nova.
//! Uma página nova entra aqui e no desenho da tela dela.

use super::Aurora;
use crate::assets::Icon;
use crate::library::{Library, fold};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Songs,
    Albums,
    Artists,
    Genres,
    Favorites,
    Recent,
    MostPlayed,
    Queue,
    NowPlaying,
    Settings,
    Album(usize),
    Artist(usize),
    Genre(usize),
    Playlist(usize),
    Smart(usize),
    RecentlyAdded,
    Folders,
    Folder(usize),
}

/// Tipo de tela que desenha a página.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    /// Lista de faixas com cabeçalho (`pages/tracks.rs`).
    Tracks,
    /// Grade de álbuns, artistas ou gêneros (`pages/grid.rs`).
    Grid,
    /// Árvore de pastas com as faixas da pasta (`folder_view.rs`).
    Folders,
    Queue,
    NowPlaying,
    Settings,
}

/// Itens da barra lateral, na ordem: seção "Biblioteca" e seção "Para você".
pub const LIBRARY_NAV: [Page; 5] = [Page::Songs, Page::Albums, Page::Artists, Page::Genres, Page::Folders];
pub const FOR_YOU_NAV: [Page; 6] =
    [Page::NowPlaying, Page::Queue, Page::Favorites, Page::Recent, Page::RecentlyAdded, Page::MostPlayed];

impl Page {
    pub fn kind(self) -> PageKind {
        match self {
            Page::Albums | Page::Artists | Page::Genres => PageKind::Grid,
            Page::Folders | Page::Folder(_) => PageKind::Folders,
            Page::Queue => PageKind::Queue,
            Page::NowPlaying => PageKind::NowPlaying,
            Page::Settings => PageKind::Settings,
            Page::Songs
            | Page::Favorites
            | Page::Recent
            | Page::MostPlayed
            | Page::RecentlyAdded
            | Page::Album(_)
            | Page::Artist(_)
            | Page::Genre(_)
            | Page::Playlist(_)
            | Page::Smart(_) => PageKind::Tracks,
        }
    }

    /// Mostra uma lista de faixas selecionável (`Aurora::rows`).
    pub fn is_track_list(self) -> bool {
        matches!(self.kind(), PageKind::Tracks | PageKind::Folders)
    }

    /// A busca filtra o conteúdo desta página (senão, buscar leva a "Músicas").
    pub fn is_searchable(self) -> bool {
        self.is_track_list() || self.kind() == PageKind::Grid
    }

    /// Sobretítulo do cabeçalho.
    pub fn kicker(self) -> &'static str {
        match self {
            Page::Songs | Page::RecentlyAdded | Page::Albums | Page::Artists | Page::Genres => "Biblioteca",
            Page::Favorites => "Coleção",
            Page::Recent => "Histórico",
            Page::MostPlayed => "Estatísticas",
            Page::Smart(_) => "Playlist inteligente",
            Page::Album(_) => "Álbum",
            Page::Artist(_) => "Artista",
            Page::Genre(_) => "Gênero",
            Page::Playlist(_) => "Playlist",
            Page::Queue => "Reprodução",
            Page::Settings => "Aurora",
            Page::NowPlaying | Page::Folders | Page::Folder(_) => "",
        }
    }

    /// Título fixo da página; nas páginas de um item ("—") vale o nome do item.
    pub fn title(self) -> &'static str {
        match self {
            Page::Songs => "Músicas",
            Page::Favorites => "Favoritas",
            Page::Recent => "Tocadas recentemente",
            Page::MostPlayed => "Mais tocadas",
            Page::RecentlyAdded => "Adicionadas recentemente",
            Page::Albums => "Álbuns",
            Page::Artists => "Artistas",
            Page::Genres => "Gêneros",
            Page::Queue => "Fila",
            Page::Settings => "Ajustes",
            Page::Smart(_) | Page::Album(_) | Page::Artist(_) | Page::Genre(_) | Page::Playlist(_) => "—",
            Page::NowPlaying | Page::Folders | Page::Folder(_) => "",
        }
    }

    /// Item da barra lateral: id do elemento, ícone e rótulo.
    pub fn nav_entry(self) -> Option<(&'static str, Icon, &'static str)> {
        Some(match self {
            Page::Songs => ("nav-songs", Icon::Music, "Músicas"),
            Page::Albums => ("nav-albums", Icon::Disc, "Álbuns"),
            Page::Artists => ("nav-artists", Icon::User, "Artistas"),
            Page::Genres => ("nav-genres", Icon::Tag, "Gêneros"),
            Page::Folders => ("nav-folders", Icon::Folder, "Pastas"),
            Page::NowPlaying => ("nav-now", Icon::Sparkles, "Tocando agora"),
            Page::Queue => ("nav-queue", Icon::Queue, "Fila"),
            Page::Favorites => ("nav-fav", Icon::Heart, "Favoritas"),
            Page::Recent => ("nav-recent", Icon::History, "Recentes"),
            Page::RecentlyAdded => ("nav-added", Icon::Calendar, "Adicionadas"),
            Page::MostPlayed => ("nav-top", Icon::Trending, "Mais tocadas"),
            Page::Settings => ("nav-settings", Icon::Sliders, "Ajustes e pastas"),
            _ => return None,
        })
    }

    /// Item da barra lateral que fica marcado nesta página (um álbum marca "Álbuns").
    pub fn nav_parent(self) -> Page {
        match self {
            Page::Album(_) => Page::Albums,
            Page::Artist(_) => Page::Artists,
            Page::Genre(_) => Page::Genres,
            Page::Folder(_) => Page::Folders,
            p => p,
        }
    }

    /// Título e dica da lista vazia (com biblioteca e sem busca).
    pub fn empty_message(self) -> (&'static str, &'static str) {
        match self {
            Page::Favorites => ("Nenhuma favorita ainda", "Toque no coração de uma faixa para guardá-la aqui."),
            Page::Recent | Page::MostPlayed => ("Nada tocado ainda", "Suas músicas aparecem aqui conforme você ouve."),
            Page::Playlist(_) => ("Playlist vazia", "Clique com o botão direito numa faixa → Adicionar à playlist."),
            Page::Smart(_) => ("Nenhuma faixa corresponde", "Ajuste as regras em “Editar regras”."),
            _ => ("Nada por aqui", ""),
        }
    }

    /// A mesma página na biblioteca nova: álbum/artista/gênero pelo nome, pasta pelo caminho;
    /// se o item sumiu, a página da lista dele.
    pub fn remap(self, old: &Library, new: &Library) -> Page {
        match self {
            Page::Album(i) => old
                .albums
                .get(i)
                .and_then(|a| new.albums.iter().position(|b| b.title == a.title && b.artist == a.artist))
                .map_or(Page::Albums, Page::Album),
            Page::Artist(i) => old
                .artists
                .get(i)
                .and_then(|a| new.artists.iter().position(|b| b.name == a.name))
                .map_or(Page::Artists, Page::Artist),
            Page::Genre(i) => old
                .genres
                .get(i)
                .and_then(|g| new.genres.iter().position(|b| b.name == g.name))
                .map_or(Page::Genres, Page::Genre),
            Page::Folder(i) => old
                .folders
                .get(i)
                .and_then(|f| new.folders.iter().position(|b| b.path == f.path))
                .map_or(Page::Folders, Page::Folder),
            p => p,
        }
    }

    /// Ajuste depois de excluir a playlist `removed`: a própria página vira "Músicas"
    /// e as seguintes descem uma posição.
    pub fn after_playlist_removed(self, removed: usize) -> Page {
        match self {
            Page::Playlist(i) if i == removed => Page::Songs,
            Page::Playlist(i) if i > removed => Page::Playlist(i - 1),
            p => p,
        }
    }

    /// O mesmo para playlists inteligentes.
    pub fn after_smart_removed(self, removed: usize) -> Page {
        match self {
            Page::Smart(i) if i == removed => Page::Songs,
            Page::Smart(i) if i > removed => Page::Smart(i - 1),
            p => p,
        }
    }
}

impl Aurora {
    /// Faixas de uma página de lista, na ordem natural dela (antes de busca e ordenação).
    pub fn page_rows(&self, page: Page) -> Vec<usize> {
        let lib = &self.library;
        let st = &self.st;
        let in_library = |paths: &[std::path::PathBuf]| -> Vec<usize> {
            paths.iter().filter_map(|p| lib.by_path.get(p).copied()).collect()
        };
        match page {
            Page::Songs => (0..lib.tracks.len()).collect(),
            Page::Favorites => (0..lib.tracks.len()).filter(|&i| st.favorites.contains(&lib.tracks[i].path)).collect(),
            Page::Recent => in_library(&st.recent),
            Page::MostPlayed => {
                let mut v: Vec<(usize, u32)> =
                    st.play_counts.iter().filter_map(|(p, c)| lib.by_path.get(p).map(|&i| (i, *c))).collect();
                v.sort_by_key(|&(_, plays)| std::cmp::Reverse(plays));
                v.into_iter().take(100).map(|(i, _)| i).collect()
            }
            Page::RecentlyAdded => {
                let mut v: Vec<usize> = (0..lib.tracks.len()).collect();
                v.sort_by_key(|&i| std::cmp::Reverse(lib.tracks[i].added));
                v.truncate(500);
                v
            }
            Page::Album(a) => lib.albums.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Artist(a) => lib.artists.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Genre(g) => lib.genres.get(g).map(|g| g.tracks.clone()).unwrap_or_default(),
            Page::Playlist(p) => st.playlists.get(p).map(|pl| in_library(&pl.tracks)).unwrap_or_default(),
            Page::Smart(i) => self.smart_rows(i),
            Page::Folders => lib.folders.first().map(|f| f.tracks.clone()).unwrap_or_default(),
            Page::Folder(f) => lib.folders.get(f).map(|f| f.tracks.clone()).unwrap_or_default(),
            Page::Albums | Page::Artists | Page::Genres | Page::Queue | Page::NowPlaying | Page::Settings => Vec::new(),
        }
    }

    /// Itens de uma página de grade que contêm todos os termos da busca.
    pub fn grid_items(&self, page: Page, terms: &[&str]) -> Vec<usize> {
        let lib = &self.library;
        let matching = |n: usize, hay: &dyn Fn(usize) -> String| -> Vec<usize> {
            (0..n).filter(|&i| terms.iter().all(|t| fold(&hay(i)).contains(t))).collect()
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

    /// Contador ao lado do item da barra lateral.
    pub fn nav_count(&self, page: Page) -> Option<usize> {
        let lib = &self.library;
        match page {
            Page::Songs => Some(lib.tracks.len()),
            Page::Albums => Some(lib.albums.len()),
            Page::Artists => Some(lib.artists.len()),
            Page::Genres => Some(lib.genres.len()),
            Page::Queue => Some(self.queue.items.len()),
            Page::Favorites => Some(self.st.favorites.len()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Track;

    fn lib(albums: &[(&str, &str)]) -> Library {
        Library::from_tracks(
            albums
                .iter()
                .map(|(album, artist)| Track {
                    path: format!("/m/{artist}/{album}.flac").into(),
                    title: "t".into(),
                    artist: (*artist).into(),
                    album: (*album).into(),
                    genre: "Rock".into(),
                    ..Default::default()
                })
                .collect(),
        )
    }

    #[test]
    fn every_nav_page_has_an_entry_and_kind() {
        for p in LIBRARY_NAV.iter().chain(&FOR_YOU_NAV).chain([&Page::Settings]) {
            assert!(p.nav_entry().is_some(), "{p:?}");
            assert_eq!(p.nav_parent(), *p);
        }
        assert_eq!(Page::Album(3).nav_parent(), Page::Albums);
        assert_eq!(Page::Folder(1).nav_parent(), Page::Folders);
        assert!(Page::Folder(0).is_track_list() && !Page::Albums.is_track_list());
        assert!(Page::Albums.is_searchable() && !Page::Settings.is_searchable());
    }

    #[test]
    fn remap_follows_items_by_name() {
        let old = lib(&[("A", "x"), ("B", "y")]);
        let new = lib(&[("0", "a"), ("A", "x"), ("B", "y")]);
        let b_old = old.albums.iter().position(|a| a.title == "B").unwrap();
        let b_new = new.albums.iter().position(|a| a.title == "B").unwrap();
        assert_eq!(Page::Album(b_old).remap(&old, &new), Page::Album(b_new));
        let y_old = old.artists.iter().position(|a| a.name == "y").unwrap();
        let y_new = new.artists.iter().position(|a| a.name == "y").unwrap();
        assert_eq!(Page::Artist(y_old).remap(&old, &new), Page::Artist(y_new));
        // Sumiu da biblioteca: volta para a lista.
        let gone = lib(&[("C", "z")]);
        assert_eq!(Page::Album(b_old).remap(&old, &gone), Page::Albums);
        assert_eq!(Page::Artist(0).remap(&old, &gone), Page::Artists);
        assert_eq!(Page::Queue.remap(&old, &gone), Page::Queue);
    }

    #[test]
    fn removing_playlists_shifts_pages() {
        assert_eq!(Page::Playlist(2).after_playlist_removed(2), Page::Songs);
        assert_eq!(Page::Playlist(3).after_playlist_removed(2), Page::Playlist(2));
        assert_eq!(Page::Playlist(1).after_playlist_removed(2), Page::Playlist(1));
        assert_eq!(Page::Smart(0).after_smart_removed(0), Page::Songs);
        assert_eq!(Page::Smart(4).after_playlist_removed(0), Page::Smart(4));
    }
}

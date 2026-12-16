//! Menu de contexto das faixas (uma ou várias): tocar, fila, playlists, favoritos, tags,
//! avaliação, navegação e as ações da playlist ou da fila de onde ele foi aberto.

use std::time::Duration;

use gpui::{AnyElement, Context, Div, ElementId, Stateful, Window, anchored, deferred, div, point, prelude::*, px};

use super::theme::Theme;
use super::widgets::{danger_item, format_long, icon, menu_header, menu_item, menu_panel, separator};
use super::*;
use crate::assets::Icon;

impl Aurora {
    pub(super) fn render_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = &self.overlays.menu else { return div().into_any_element() };
        let (tracks, position, show_playlists) = (menu.tracks.clone(), menu.position, menu.show_playlists);
        let first = tracks.first().copied().unwrap_or_default();

        let mut body = menu_panel("ctx-menu", 250.0, theme);
        if tracks.len() != 1 {
            let total = tracks.iter().filter_map(|&t| self.track(t)).map(|t| t.duration_ms).sum();
            body = body.child(menu_header(format!("{} faixas selecionadas", tracks.len()), format_long(total), theme));
        } else if let Some(t) = self.track(first) {
            body = body.child(menu_header(t.title.clone(), t.display_artist().to_string(), theme));
        }
        let items = if show_playlists { self.menu_playlist_items(theme, cx) } else { self.menu_track_items(theme, cx) };
        let body = body.children(items);

        deferred(
            anchored().position(position + point(px(2.0), px(2.0))).snap_to_window_with_margin(px(10.0)).child(body),
        )
        .with_priority(2)
        .into_any_element()
    }

    /// Item que executa `action` e fecha o menu.
    fn menu_action(
        &self,
        id: impl Into<ElementId>,
        ic: Icon,
        label: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Aurora, &mut Context<Aurora>) + 'static,
    ) -> Stateful<Div> {
        menu_item(id, Some(ic), label.to_string(), false, theme).on_click(cx.listener(move |this, _, _, cx| {
            action(this, cx);
            this.close_menu(cx)
        }))
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.overlays.menu = None;
        cx.notify();
    }

    fn set_menu_playlists(&mut self, show: bool, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.overlays.menu {
            m.show_playlists = show;
        }
        cx.notify()
    }

    /// Submenu "Adicionar à playlist": voltar, nova playlist e as playlists existentes.
    fn menu_playlist_items(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(menu) = &self.overlays.menu else { return Vec::new() };
        let tracks = menu.tracks.clone();
        let mut items = vec![
            menu_item("m-back", Some(Icon::ChevronLeft), "Voltar".to_string(), false, theme)
                .on_click(cx.listener(|this, _, _, cx| this.set_menu_playlists(false, cx)))
                .into_any_element(),
            menu_item("m-newpl", Some(Icon::Plus), "Nova playlist…".to_string(), false, theme)
                .on_click(cx.listener({
                    let tracks = tracks.clone();
                    move |this, _, window: &mut Window, cx| {
                        this.open_modal(ModalKind::NewPlaylist { tracks: tracks.clone() }, window, cx)
                    }
                }))
                .into_any_element(),
        ];
        for (i, pl) in self.st.playlists.iter().enumerate() {
            let tracks = tracks.clone();
            items.push(
                menu_item(("m-pl", i), Some(Icon::Playlist), pl.name.clone(), false, theme)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_to_playlist(i, &tracks);
                        this.close_menu(cx)
                    }))
                    .into_any_element(),
            );
        }
        items
    }

    /// Menu principal: ações para as faixas, avaliação, navegação e as ações da origem.
    fn menu_track_items(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(menu) = &self.overlays.menu else { return Vec::new() };
        let (tracks, rows, origin) = (menu.tracks.clone(), menu.rows.clone(), menu.origin);
        let single = tracks.len() == 1;
        // Favoritar em lote: se todas já são favoritas, desfavorita todas.
        let fav = !tracks.is_empty() && tracks.iter().all(|&t| self.is_favorite(t));
        let fav_label = match (fav, single) {
            (true, true) => "Remover dos favoritos",
            (false, true) => "Favoritar",
            (true, false) => "Remover todas dos favoritos",
            (false, false) => "Favoritar todas",
        };
        let mut items = vec![
            self.menu_action("m-play", Icon::Play, "Tocar", theme, cx, {
                let (tracks, rows) = (tracks.clone(), rows.clone());
                move |this, cx| this.play_from_menu(&tracks, &rows, origin, cx)
            })
            .into_any_element(),
            self.menu_action("m-next", Icon::ListStart, "Tocar em seguida", theme, cx, {
                let tracks = tracks.clone();
                move |this, _| this.add_to_queue(tracks.clone(), true)
            })
            .into_any_element(),
            self.menu_action("m-queue", Icon::ListPlus, "Adicionar à fila", theme, cx, {
                let tracks = tracks.clone();
                move |this, _| this.add_to_queue(tracks.clone(), false)
            })
            .into_any_element(),
            menu_item("m-addpl", Some(Icon::Playlist), "Adicionar à playlist".to_string(), false, theme)
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, 13.0, theme.text_faint))
                .on_click(cx.listener(|this, _, _, cx| this.set_menu_playlists(true, cx)))
                .into_any_element(),
            self.menu_action("m-fav", if fav { Icon::HeartFill } else { Icon::Heart }, fav_label, theme, cx, {
                let tracks = tracks.clone();
                move |this, _| this.toggle_favorites(&tracks)
            })
            .into_any_element(),
            self.render_menu_rating(&tracks, theme, cx).into_any_element(),
        ];
        // No Android os arquivos são só para leitura (veja `library_source::CAN_EDIT_TAGS`).
        if crate::library_source::CAN_EDIT_TAGS {
            let tracks = tracks.clone();
            let edit = menu_item("m-tags", Some(Icon::Tag), "Editar informações…".to_string(), false, theme)
                .on_click(cx.listener(move |this, _, window, cx| this.open_tag_editor(tracks.clone(), window, cx)));
            items.insert(items.len() - 1, edit.into_any_element());
        }
        if single {
            items.push(separator(theme).into_any_element());
            items.extend(self.menu_navigation_items(tracks[0], theme, cx));
        }
        items.extend(self.menu_origin_items(theme, cx));
        items
    }

    /// "Tocar": várias faixas viram a nova fila; uma toca a lista atual a partir dela.
    fn play_from_menu(&mut self, tracks: &[TrackIx], rows: &[RowIx], origin: MenuOrigin, cx: &mut Context<Self>) {
        let first = tracks.first().copied().unwrap_or_default();
        match origin {
            _ if tracks.len() > 1 => self.play_list(tracks.to_vec(), 0, cx),
            MenuOrigin::Queue => {
                if let Some(i) = rows.first().and_then(|row| self.playback.queue.jump(row.0)) {
                    self.start_track(i, Duration::ZERO, false, cx);
                }
            }
            _ => {
                let rows = self.browse.rows.clone();
                let start = rows.iter().position(|&r| r == first).unwrap_or(0);
                if rows.is_empty() { self.play_list(vec![first], 0, cx) } else { self.play_list(rows, start, cx) }
            }
        }
    }

    /// Ir para o álbum/artista e mostrar o arquivo (só para uma faixa).
    fn menu_navigation_items(&self, track: TrackIx, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let album = self.store.library.albums.iter().position(|a| a.tracks.contains(&track));
        let artist = self.store.library.artists.iter().position(|a| a.tracks.contains(&track));
        let path = self.track(track).map(|t| t.file_path().to_path_buf());
        let mut items = Vec::new();
        if let Some(a) = album {
            items.push(
                menu_item("m-album", Some(Icon::Disc), "Ir para o álbum".to_string(), false, theme)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overlays.menu = None;
                        this.navigate(Page::Album(a), cx)
                    }))
                    .into_any_element(),
            );
        }
        if let Some(a) = artist {
            items.push(
                menu_item("m-artist", Some(Icon::User), "Ir para o artista".to_string(), false, theme)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overlays.menu = None;
                        this.navigate(Page::Artist(a), cx)
                    }))
                    .into_any_element(),
            );
        }
        // Abrir a pasta não existe no Android.
        if let Some(p) = path.filter(|_| !crate::library_source::DEVICE_LIBRARY) {
            let label = if cfg!(target_os = "macos") {
                "Mostrar no Finder"
            } else if cfg!(target_os = "windows") {
                "Mostrar no Explorer"
            } else {
                "Abrir pasta"
            };
            items.push(
                self.menu_action("m-reveal", Icon::Folder, label, theme, cx, move |_, cx| cx.reveal_path(&p))
                    .into_any_element(),
            );
        }
        items
    }

    /// Ações da lista de origem: mover/remover na playlist ou remover da fila.
    fn menu_origin_items(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(menu) = &self.overlays.menu else { return Vec::new() };
        let (tracks, rows) = (menu.tracks.clone(), menu.rows.clone());
        let first = tracks.first().copied().unwrap_or_default();
        let mut items = Vec::new();
        match menu.origin {
            MenuOrigin::Playlist { playlist } => {
                items.push(separator(theme).into_any_element());
                if tracks.len() == 1 {
                    items.push(
                        self.menu_action("m-up", Icon::ArrowUp, "Mover para cima", theme, cx, move |this, _| {
                            this.move_in_playlist(playlist, first, -1)
                        })
                        .into_any_element(),
                    );
                    items.push(
                        self.menu_action("m-down", Icon::ArrowDown, "Mover para baixo", theme, cx, move |this, _| {
                            this.move_in_playlist(playlist, first, 1)
                        })
                        .into_any_element(),
                    );
                }
                items.push(
                    danger_item("m-rm-pl", Icon::Trash, "Remover da playlist", theme)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_from_playlist_many(playlist, &tracks);
                            this.browse.selection.clear();
                            this.close_menu(cx)
                        }))
                        .into_any_element(),
                );
            }
            MenuOrigin::Queue => {
                items.push(separator(theme).into_any_element());
                items.push(
                    danger_item("m-rm-q", Icon::Trash, "Remover da fila", theme)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_queue_rows(&rows, cx);
                            this.close_menu(cx)
                        }))
                        .into_any_element(),
                );
            }
            MenuOrigin::Library => {}
        }
        items
    }
}

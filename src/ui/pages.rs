//! Páginas de conteúdo: listas de faixas, grades de álbuns/artistas/gêneros, fila e ajustes.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Entity, FontWeight, MouseButton, MouseDownEvent, ScrollStrategy, SharedString,
    StyleRefinement, Window, div, prelude::*, px, uniform_list,
};

use super::theme::Theme;
use super::view::SIDEBAR_W;
use super::widgets::{TipExt, cover, format_long, format_ms, icon, icon_button, pill_button, plural};
use super::*;
use crate::assets::Icon;

const ROW_H: f32 = 56.0;
pub(super) const PAD: f32 = 28.0;
const STARS_W: f32 = 84.0;

struct Hero {
    kicker: SharedString,
    title: SharedString,
    subtitle: SharedString,
    cover: Option<Option<PathBuf>>,
    round: bool,
}

impl Aurora {
    pub fn render_page(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.page {
            Page::Albums | Page::Artists | Page::Genres => self.render_grid(theme, window, cx),
            Page::Queue => self.render_queue(theme, cx),
            Page::NowPlaying => self.render_now_playing(theme, window, cx),
            Page::Settings => self.render_settings(theme, cx),
            Page::Folders | Page::Folder(_) => self.render_folder_page(theme, cx),
            _ => self.render_track_page(theme, cx),
        }
    }

    fn hero(&self) -> Hero {
        let lib = &self.library;
        let n = self.rows.len();
        let dur: u64 = self.rows.iter().map(|&i| lib.tracks[i].duration_ms).sum();
        let stats = format!("{} · {}", plural(n, "faixa", "faixas"), format_long(dur));
        let simple = |kicker: &str, title: &str| Hero {
            kicker: kicker.to_string().into(),
            title: title.to_string().into(),
            subtitle: stats.clone().into(),
            cover: None,
            round: false,
        };
        match self.page {
            Page::Songs => simple("Biblioteca", "Músicas"),
            Page::Favorites => simple("Coleção", "Favoritas"),
            Page::Recent => simple("Histórico", "Tocadas recentemente"),
            Page::MostPlayed => simple("Estatísticas", "Mais tocadas"),
            Page::RecentlyAdded => simple("Biblioteca", "Adicionadas recentemente"),
            Page::Smart(i) => match self.st.smart_playlists.get(i) {
                Some(pl) => Hero {
                    kicker: "Playlist inteligente".into(),
                    title: pl.name.clone().into(),
                    subtitle: format!("{} · {}", pl.summary(), stats).into(),
                    cover: Some(self.rows.first().and_then(|&i| lib.tracks[i].cover.clone())),
                    round: false,
                },
                None => simple("Playlist inteligente", "—"),
            },
            Page::Album(a) => match lib.albums.get(a) {
                Some(album) => Hero {
                    kicker: "Álbum".into(),
                    title: album.title.clone().into(),
                    subtitle: format!(
                        "{}{} · {}",
                        album.artist,
                        album.year.map(|y| format!(" · {y}")).unwrap_or_default(),
                        stats
                    )
                    .into(),
                    cover: Some(album.cover.clone()),
                    round: false,
                },
                None => simple("Álbum", "—"),
            },
            Page::Artist(a) => match lib.artists.get(a) {
                Some(g) => Hero {
                    kicker: "Artista".into(),
                    title: g.name.clone().into(),
                    subtitle: format!("{} · {}", plural(g.albums, "álbum", "álbuns"), stats).into(),
                    cover: Some(g.cover.clone()),
                    round: true,
                },
                None => simple("Artista", "—"),
            },
            Page::Genre(g) => match lib.genres.get(g) {
                Some(g) => Hero {
                    kicker: "Gênero".into(),
                    title: g.name.clone().into(),
                    subtitle: stats.into(),
                    cover: Some(g.cover.clone()),
                    round: false,
                },
                None => simple("Gênero", "—"),
            },
            Page::Playlist(p) => match self.st.playlists.get(p) {
                Some(pl) => Hero {
                    kicker: "Playlist".into(),
                    title: pl.name.clone().into(),
                    subtitle: stats.into(),
                    cover: Some(self.rows.first().and_then(|&i| lib.tracks[i].cover.clone())),
                    round: false,
                },
                None => simple("Playlist", "—"),
            },
            _ => simple("", ""),
        }
    }

    fn render_track_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hero = self.hero();
        let rows = self.rows.clone();
        let has_rows = !rows.is_empty();
        let playlist = match self.page {
            Page::Playlist(p) => Some(p),
            _ => None,
        };

        let mut actions = div().flex().items_center().gap(px(10.0)).mt(px(18.0));
        actions = actions
            .child(pill_button("hero-play", Some(Icon::Play), "Tocar", true, theme).on_click(cx.listener({
                let rows = rows.clone();
                move |this, _, _, cx| this.play_list(rows.clone(), 0, cx)
            })))
            .child(pill_button("hero-shuffle", Some(Icon::Shuffle), "Aleatório", false, theme).on_click(cx.listener({
                let rows = rows.clone();
                move |this, _, _, cx| this.play_shuffled(rows.clone(), cx)
            })))
            .child(
                icon_button("hero-queue", Icon::ListPlus, 17.0, theme.text_muted, theme)
                    .tip("Adicionar tudo à fila")
                    .on_click(cx.listener({
                        let rows = rows.clone();
                        move |this, _, _, cx| {
                            this.add_to_queue(rows.clone(), false);
                            cx.notify()
                        }
                    })),
            );
        if let Some(p) = playlist {
            actions = actions
                .child(icon_button("pl-rename", Icon::Lyrics, 17.0, theme.text_muted, theme).tip("Renomear").on_click(
                    cx.listener(move |this, _, window, cx| this.open_modal(ModalKind::RenamePlaylist(p), window, cx)),
                ))
                .child(
                    icon_button("pl-export", Icon::FileDown, 17.0, theme.text_muted, theme)
                        .tip("Exportar M3U")
                        .on_click(cx.listener(move |this, _, _, cx| this.export_playlist(p, cx))),
                )
                .child(
                    icon_button("pl-delete", Icon::Trash, 17.0, theme.text_muted, theme)
                        .tip("Excluir playlist")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_modal(ModalKind::DeletePlaylist(p), window, cx)
                        })),
                );
        } else if let Page::Smart(i) = self.page {
            actions = actions
                .child(
                    pill_button("smart-edit", Some(Icon::Wand), "Editar regras", false, theme)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_smart_editor(Some(i), window, cx))),
                )
                .child(
                    icon_button("smart-delete", Icon::Trash, 17.0, theme.text_muted, theme)
                        .tip("Excluir playlist inteligente")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.smart.confirm_delete = Some(i);
                            cx.notify()
                        })),
                );
        } else if self.page.is_track_list() && has_rows {
            actions = actions.child(
                icon_button("hero-save", Icon::Plus, 17.0, theme.text_muted, theme)
                    .tip("Salvar como playlist")
                    .on_click(cx.listener({
                        let rows = rows.clone();
                        move |this, _, window, cx| {
                            this.open_modal(ModalKind::NewPlaylist { tracks: rows.clone() }, window, cx)
                        }
                    })),
            );
        }

        let header = div()
            .flex()
            .items_end()
            .gap(px(24.0))
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(18.0))
            .when_some(hero.cover.clone(), |el, c| {
                let size = 148.0;
                el.child(
                    div()
                        .rounded(px(if hero.round { size } else { 16.0 }))
                        .shadow(super::widgets::soft_shadow())
                        .child(cover(c.as_ref(), size, if hero.round { size / 2.0 } else { 16.0 }, theme)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(hero.kicker.to_uppercase()),
                    )
                    .child(
                        div()
                            .text_size(px(if hero.cover.is_some() { 34.0 } else { 40.0 }))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .line_height(px(46.0))
                            .truncate()
                            .child(hero.title.clone()),
                    )
                    .child(div().text_size(px(13.0)).text_color(theme.text_muted).child(hero.subtitle.clone()))
                    .child(actions),
            );

        let body: AnyElement = if has_rows {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(self.render_columns(theme, cx))
                .child(
                    uniform_list(
                        "tracks",
                        rows.len(),
                        cx.processor(|this, range: Range<usize>, _window, cx| {
                            range.map(|i| this.render_track_row(i, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.list_scroll)
                    .flex_1()
                    .px(px(PAD - 12.0))
                    .pb(px(12.0)),
                )
                .into_any_element()
        } else {
            self.render_empty(theme, cx)
        };

        div().flex().flex_col().size_full().child(header).child(body).into_any_element()
    }

    pub(super) fn render_empty(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let searching = !self.search.text.trim().is_empty();
        let (title, hint) = if self.library.tracks.is_empty() {
            if self.scan.is_some() || self.library_loading {
                ("Lendo sua biblioteca…", "As músicas aparecem aqui assim que a varredura terminar.")
            } else {
                ("Sua biblioteca está vazia", "Adicione uma pasta com músicas ou arraste arquivos para esta janela.")
            }
        } else if searching {
            ("Nada encontrado", "Tente outro termo de busca.")
        } else {
            match self.page {
                Page::Favorites => ("Nenhuma favorita ainda", "Toque no coração de uma faixa para guardá-la aqui."),
                Page::Recent | Page::MostPlayed => {
                    ("Nada tocado ainda", "Suas músicas aparecem aqui conforme você ouve.")
                }
                Page::Playlist(_) => {
                    ("Playlist vazia", "Clique com o botão direito numa faixa → Adicionar à playlist.")
                }
                Page::Smart(_) => ("Nenhuma faixa corresponde", "Ajuste as regras em “Editar regras”."),
                _ => ("Nada por aqui", ""),
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .pb(px(60.0))
            .child(
                div()
                    .size(px(72.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.glass_strong)
                    .border_1()
                    .border_color(theme.border)
                    .child(icon(Icon::Music, 30.0, theme.accent)),
            )
            .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_size(px(13.0)).text_color(theme.text_muted).child(hint))
            .when(self.library.tracks.is_empty() && self.scan.is_none() && !self.library_loading, |el| {
                el.child(
                    div().mt(px(8.0)).child(
                        pill_button("empty-add", Some(Icon::FolderPlus), "Adicionar pasta", true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.prompt_add_folder(cx))),
                    ),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_columns(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (key, asc) = self.sort;
        let col = |id: &'static str, label: &'static str, k: SortKey, cx: &mut Context<Self>| {
            let active = key == k;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .text_color(if active { theme.text } else { theme.text_faint })
                .hover(|s| s.text_color(gpui::white()))
                .child(label)
                .when(active, |el| {
                    el.child(icon(if asc { Icon::ChevronUp } else { Icon::ChevronDown }, 12.0, theme.accent))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_sort(k, cx)))
        };
        div()
            .flex()
            .items_center()
            .h(px(32.0))
            .mx(px(PAD))
            .px(px(12.0))
            .gap(px(14.0))
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().w(px(28.0)).text_color(theme.text_faint).child("#"))
            .child(div().w(px(40.0)))
            .child(
                div()
                    .flex_basis(px(0.0))
                    .flex_grow(3.0)
                    .min_w_0()
                    .flex()
                    .gap(px(6.0))
                    .child(col("col-title", "TÍTULO", SortKey::Title, cx))
                    .child(div().text_color(theme.text_faint).child("·"))
                    .child(col("col-artist", "ARTISTA", SortKey::Artist, cx)),
            )
            .child(
                div()
                    .flex_basis(px(0.0))
                    .flex_grow(2.0)
                    .min_w_0()
                    .flex()
                    .gap(px(6.0))
                    .child(col("col-album", "ÁLBUM", SortKey::Album, cx))
                    .child(div().text_color(theme.text_faint).child("·"))
                    .child(col("col-added", "ADICIONADA", SortKey::Added, cx)),
            )
            .child(div().w(px(STARS_W)).child(col("col-rating", "AVALIAÇÃO", SortKey::Rating, cx)))
            .child(div().w(px(56.0)).flex().justify_end().child(col("col-plays", "PLAYS", SortKey::Plays, cx)))
            .child(div().w(px(32.0)))
            .child(div().w(px(56.0)).flex().justify_end().child(col("col-dur", "TEMPO", SortKey::Duration, cx)))
            .child(div().w(px(32.0)))
    }

    pub(super) fn render_track_row(&mut self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let Some((idx, t)) = self.rows.get(row).and_then(|&i| Some((i, self.library.tracks.get(i)?))) else {
            return div().into_any_element();
        };
        let playing_this = self.now.as_ref().is_some_and(|n| n.track == idx);
        let selected = self.selection.contains(row);
        let fav = self.st.favorites.contains(&t.path);
        let plays = self.st.play_counts.get(&t.path).copied().unwrap_or(0);
        let is_playing = playing_this && self.is_playing();
        let hover = theme.glass_hover;
        let accent = theme.accent;
        let (source, playlist) = match self.page {
            Page::Playlist(p) => (DragSource::Playlist(p), Some(p)),
            _ => (DragSource::Library, None),
        };
        // Reordenar só faz sentido na ordem natural da playlist, sem filtro de busca.
        let reorder = playlist.filter(|_| self.sort.0 == SortKey::Natural && self.search.text.trim().is_empty());
        let drag = self.drag_value(row, source);
        // Álbuns com vários discos: número "disco-faixa" e um rótulo no início de cada disco.
        let album_page = matches!(self.page, Page::Album(_));
        let multi_disc = album_page && self.rows.iter().any(|&i| self.library.tracks[i].disc_no.unwrap_or(1) > 1);
        let disc = t.disc_no.unwrap_or(1);
        let disc_start = multi_disc
            && (row == 0
                || self.rows.get(row - 1).is_some_and(|&p| self.library.tracks[p].disc_no.unwrap_or(1) != disc));
        let number: AnyElement = if playing_this {
            self.mini_bars(&theme, is_playing).into_any_element()
        } else {
            let n = if album_page { t.track_no.map_or(row + 1, |n| n as usize) } else { row + 1 };
            let label = if multi_disc { format!("{disc}-{n:02}") } else { n.to_string() };
            div().text_color(theme.text_faint).child(label).into_any_element()
        };
        let rating = self.rating_of_path(&t.path);
        let show_added = self.sort.0 == SortKey::Added || self.page == Page::RecentlyAdded;
        let added = show_added.then(|| format!("Adicionada em {}", crate::smart::format_date(t.added)));

        div()
            .id(("row", idx))
            .w_full()
            .flex()
            .items_center()
            .h(px(ROW_H))
            .px(px(12.0))
            .gap(px(14.0))
            .rounded(px(12.0))
            .cursor_pointer()
            .text_size(px(13.0))
            .relative()
            .group("track-row")
            .when(disc_start, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .left(px(12.0))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(accent)
                        .child(format!("DISCO {disc}")),
                )
            })
            .when(playing_this && !selected, |el| el.bg(theme.accent_alpha(0.10)))
            .when(selected, |el| el.bg(theme.glass_active).child(selection_mark(&theme)))
            .hover(move |s| s.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.selection.select_only(row);
                        let rows = this.rows.clone();
                        this.play_list(rows, row, cx);
                    } else {
                        this.press_row(row, ev, cx);
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.release_row(row, ev, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_row_menu(row, ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(drag, drag_preview)
            .when_some(reorder, |el, p| {
                el.drag_over::<DraggedTracks>(move |s, d, _, _| {
                    if d.source == source { drop_indicator(s, d.drops_below(row), accent) } else { s }
                })
                .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| {
                    if d.source == source {
                        this.move_in_playlist_to(p, &d.tracks, idx);
                        cx.notify();
                    }
                }))
            })
            .child(div().w(px(28.0)).flex().items_center().text_size(px(12.0)).child(number))
            .child(cover(t.cover.as_ref(), 40.0, 8.0, &theme))
            .child(
                div()
                    .flex_basis(px(0.0))
                    .flex_grow(3.0)
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if playing_this { theme.accent } else { theme.text })
                            .child(t.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(t.display_artist().to_string()),
                    ),
            )
            .child(
                div()
                    .flex_basis(px(0.0))
                    .flex_grow(2.0)
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_color(theme.text_muted).child(t.display_album().to_string()))
                    .when_some(added, |el, a| {
                        el.child(div().truncate().text_size(px(11.0)).text_color(theme.text_faint).child(a))
                    }),
            )
            .child(
                div().w(px(STARS_W)).child(
                    self.render_stars(format!("stars-{idx}"), vec![idx], 12.0, &theme, cx)
                        .when(rating == 0, |el| el.invisible().group_hover("track-row", |s| s.visible())),
                ),
            )
            .child(
                div()
                    .w(px(56.0))
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child(if plays > 0 { plays.to_string() } else { String::new() }),
            )
            .child(
                icon_button(
                    ("fav", idx),
                    if fav { Icon::HeartFill } else { Icon::Heart },
                    15.0,
                    if fav { theme.accent } else { theme.text_faint },
                    &theme,
                )
                .size(px(32.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_favorite(idx);
                    cx.stop_propagation();
                    cx.notify()
                })),
            )
            .child(
                div()
                    .w(px(56.0))
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(format_ms(t.duration_ms)),
            )
            .child(icon_button(("more", idx), Icon::More, 15.0, theme.text_muted, &theme).size(px(32.0)).on_click(
                cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    this.open_row_menu(row, ev.position(), cx);
                    cx.stop_propagation();
                }),
            ))
            .into_any_element()
    }

    /// Botão esquerdo pressionado numa linha. Numa linha já selecionada sem modificadores
    /// a seleção só se reduz ao soltar (`release_row`), para permitir arrastar o grupo.
    fn press_row(&mut self, row: usize, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let m = ev.modifiers;
        if m.shift || m.secondary(cx) || !self.selection.contains(row) {
            self.click_row(row, m, cx);
        }
    }

    fn release_row(&mut self, row: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        let m = ev.modifiers();
        if ev.click_count() == 1 && !m.shift && !m.secondary(cx) && self.selection.len() > 1 {
            self.selection.select_only(row);
            cx.notify();
        }
    }

    /// O que é arrastado a partir de uma linha: a seleção inteira, se a linha fizer parte dela.
    /// A seleção é convertida uma vez por quadro (`drag_payload`), não uma vez por linha
    /// visível: com 50 mil linhas selecionadas isso deixava cada quadro 6× mais lento.
    fn drag_value(&self, row: usize, source: DragSource) -> DraggedTracks {
        let (rows, tracks): (std::sync::Arc<[usize]>, std::sync::Arc<[usize]>) =
            match (&self.drag_payload, self.selection.contains(row)) {
                (Some((rows, tracks)), true) => (rows.clone(), tracks.clone()),
                _ => (vec![row].into(), self.row_track(row).into_iter().collect::<Vec<_>>().into()),
            };
        let label = match &tracks[..] {
            [one] => self.track(*one).map_or_else(String::new, |t| t.title.clone()),
            _ => plural(tracks.len(), "faixa", "faixas"),
        };
        DraggedTracks { source, rows, tracks, label: label.into(), accent: self.accent }
    }

    /// Pequenas barras animadas indicando a faixa que está tocando.
    pub fn mini_bars(&self, theme: &Theme, playing: bool) -> impl IntoElement {
        let bars = &self.spectrum.bars;
        let picks = [6usize, 14, 24, 36];
        div().flex().items_end().gap(px(2.0)).h(px(14.0)).children(picks.iter().map(|&b| {
            let v = if playing { bars.get(b).copied().unwrap_or(0.0) } else { 0.15 };
            div().w(px(3.0)).h(px((3.0 + v * 11.0).min(14.0))).rounded_full().bg(theme.accent)
        }))
    }

    // ───────────────────────────── grades ─────────────────────────────

    fn render_grid(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (title, kicker, count) = match self.page {
            Page::Albums => ("Álbuns", "Biblioteca", plural(self.grid.len(), "álbum", "álbuns")),
            Page::Artists => ("Artistas", "Biblioteca", plural(self.grid.len(), "artista", "artistas")),
            _ => ("Gêneros", "Biblioteca", plural(self.grid.len(), "gênero", "gêneros")),
        };
        let width = window.viewport_size().width / px(1.0) - SIDEBAR_W - PAD * 2.0;
        let gap = 22.0;
        let min_card = 170.0;
        let cols = (((width + gap) / (min_card + gap)).floor() as usize).max(2);
        let card = ((width - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let n_rows = self.grid.len().div_ceil(cols);

        let header = div()
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(18.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .child(kicker.to_uppercase()),
            )
            .child(div().text_size(px(40.0)).font_weight(FontWeight::EXTRA_BOLD).line_height(px(46.0)).child(title))
            .child(div().text_size(px(13.0)).text_color(theme.text_muted).child(count));

        let body: AnyElement = if self.grid.is_empty() {
            self.render_empty(theme, cx)
        } else {
            uniform_list(
                "grid",
                n_rows,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    range.map(|r| this.render_grid_row(r, cols, card, gap, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list_scroll)
            .flex_1()
            .px(px(PAD))
            .into_any_element()
        };
        div().flex().flex_col().size_full().child(header).child(body).into_any_element()
    }

    fn render_grid_row(&mut self, r: usize, cols: usize, card: f32, gap: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let start = r * cols;
        let end = (start + cols).min(self.grid.len());
        let page = self.page;
        let mut row = div().flex().gap(px(gap)).h(px(card + 70.0));
        for &item in &self.grid[start..end] {
            let (title, subtitle, cov, round, target, tracks) = match page {
                Page::Albums => {
                    let a = &self.library.albums[item];
                    (
                        a.title.clone(),
                        format!("{}{}", a.artist, a.year.map(|y| format!(" · {y}")).unwrap_or_default()),
                        a.cover.clone(),
                        false,
                        Page::Album(item),
                        a.tracks.clone(),
                    )
                }
                Page::Artists => {
                    let g = &self.library.artists[item];
                    (
                        g.name.clone(),
                        plural(g.tracks.len(), "faixa", "faixas"),
                        g.cover.clone(),
                        true,
                        Page::Artist(item),
                        g.tracks.clone(),
                    )
                }
                _ => {
                    let g = &self.library.genres[item];
                    (
                        g.name.clone(),
                        plural(g.tracks.len(), "faixa", "faixas"),
                        g.cover.clone(),
                        false,
                        Page::Genre(item),
                        g.tracks.clone(),
                    )
                }
            };
            let radius = if round { card / 2.0 } else { 14.0 };
            row = row.child(
                div()
                    .id(("card", item))
                    .group("card")
                    .w(px(card))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(target, cx)))
                    .child(
                        div()
                            .relative()
                            .rounded(px(radius))
                            .shadow(super::widgets::soft_shadow())
                            .child(cover(cov.as_ref(), card, radius, &theme))
                            .child(
                                // Botão de play que aparece ao passar o mouse.
                                div()
                                    .id(("card-play", item))
                                    .absolute()
                                    .bottom(px(10.0))
                                    .right(px(10.0))
                                    .size(px(44.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme.accent)
                                    .shadow(super::widgets::glow(theme.accent_alpha(0.6), 18.0, 0.0))
                                    .invisible()
                                    .group_hover("card", |s| s.visible())
                                    .child(icon(Icon::Play, 18.0, gpui::hsla(0.0, 0.0, 0.05, 1.0)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.play_list(tracks.clone(), 0, cx);
                                        cx.stop_propagation();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .when(round, |el| el.items_center())
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).child(title))
                            .child(div().truncate().text_size(px(12.0)).text_color(theme.text_muted).child(subtitle)),
                    ),
            );
        }
        row.into_any_element()
    }

    // ───────────────────────────── fila ─────────────────────────────

    fn render_queue(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.selection.retain_below(self.queue.items.len());
        let total: u64 = self.queue.items.iter().filter_map(|&i| self.track(i)).map(|t| t.duration_ms).sum();
        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(18.0))
            .child(
                div()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child("REPRODUÇÃO"),
                    )
                    .child(
                        div()
                            .text_size(px(40.0))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .line_height(px(46.0))
                            .child("Fila"),
                    )
                    .child(div().text_size(px(13.0)).text_color(theme.text_muted).child(format!(
                        "{} · {}",
                        plural(self.queue.items.len(), "faixa", "faixas"),
                        format_long(total)
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(pill_button("q-current", Some(Icon::Disc), "Ir para a atual", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(p) = this.queue.pos {
                                this.list_scroll.scroll_to_item(p, ScrollStrategy::Center);
                            }
                            cx.notify()
                        }),
                    ))
                    .child(pill_button("q-clear", Some(Icon::Trash), "Limpar próximas", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.queue.clear_upcoming();
                            this.queue_changed();
                            this.selection.clear();
                            this.mark_dirty();
                            cx.notify()
                        }),
                    )),
            );

        let body: AnyElement = if self.queue.items.is_empty() {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .pb(px(60.0))
                .child(icon(Icon::Queue, 36.0, theme.text_faint))
                .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child("A fila está vazia"))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme.text_muted)
                        .child("Dê dois cliques numa música para começar."),
                )
                .into_any_element()
        } else {
            uniform_list(
                "queue",
                self.queue.items.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    range.map(|i| this.render_queue_row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list_scroll)
            .flex_1()
            .px(px(PAD - 12.0))
            .into_any_element()
        };
        div().flex().flex_col().size_full().child(header).child(body).into_any_element()
    }

    fn render_queue_row(&mut self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let Some((_, t)) = self.queue.items.get(row).and_then(|&i| Some((i, self.library.tracks.get(i)?))) else {
            return div().into_any_element();
        };
        let current = self.queue.pos == Some(row);
        let past = self.queue.pos.is_some_and(|p| row < p);
        let hover = theme.glass_hover;
        let last = self.queue.items.len() - 1;
        let selected = self.selection.contains(row);
        let accent = theme.accent;
        let drag = self.drag_value(row, DragSource::Queue);
        div()
            .id(("qrow", row))
            .w_full()
            .flex()
            .items_center()
            .h(px(ROW_H))
            .px(px(12.0))
            .gap(px(14.0))
            .rounded(px(12.0))
            .cursor_pointer()
            .text_size(px(13.0))
            .when(current, |el| el.bg(theme.accent_alpha(0.12)).border_1().border_color(theme.accent_alpha(0.25)))
            .when(past && !selected, |el| el.opacity(0.5))
            .relative()
            .when(selected, |el| el.bg(theme.glass_active).child(selection_mark(&theme)))
            .hover(move |s| s.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.selection.select_only(row);
                        if let Some(i) = this.queue.jump(row) {
                            this.start_track(i, std::time::Duration::ZERO, false, cx);
                        }
                    } else {
                        this.press_row(row, ev, cx);
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.release_row(row, ev, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_row_menu(row, ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(drag, drag_preview)
            .drag_over::<DraggedTracks>(move |s, d, _, _| {
                if d.source == DragSource::Queue { drop_indicator(s, d.drops_below(row), accent) } else { s }
            })
            .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| {
                if d.source == DragSource::Queue {
                    this.move_queue_rows(&d.rows, row);
                    cx.notify();
                }
            }))
            .child(div().w(px(28.0)).text_size(px(12.0)).text_color(theme.text_faint).child(if current {
                self.mini_bars(&theme, self.is_playing()).into_any_element()
            } else {
                (row + 1).to_string().into_any_element()
            }))
            .child(cover(t.cover.as_ref(), 40.0, 8.0, &theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if current { theme.accent } else { theme.text })
                            .child(t.title.clone()),
                    )
                    .child(div().truncate().text_size(px(12.0)).text_color(theme.text_muted).child(format!(
                        "{} · {}",
                        t.display_artist(),
                        t.display_album()
                    ))),
            )
            .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(format_ms(t.duration_ms)))
            .child(
                icon_button(
                    ("q-up", row),
                    Icon::ArrowUp,
                    14.0,
                    if row == 0 { theme.text_faint } else { theme.text_muted },
                    &theme,
                )
                .size(px(30.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if row > 0 {
                        this.move_queue_rows(&[row], row - 1);
                    }
                    cx.stop_propagation();
                    cx.notify()
                })),
            )
            .child(
                icon_button(
                    ("q-down", row),
                    Icon::ArrowDown,
                    14.0,
                    if row == last { theme.text_faint } else { theme.text_muted },
                    &theme,
                )
                .size(px(30.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if row < last {
                        this.move_queue_rows(&[row], row + 1);
                    }
                    cx.stop_propagation();
                    cx.notify()
                })),
            )
            .child(icon_button(("q-rm", row), Icon::X, 14.0, theme.text_muted, &theme).size(px(30.0)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.remove_queue_rows(&[row], cx);
                    cx.stop_propagation();
                    cx.notify()
                }),
            ))
            .into_any_element()
    }

    // ───────────────────────────── ajustes ─────────────────────────────

    fn render_settings(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let card = |title: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .p(px(20.0))
                .rounded(px(18.0))
                .bg(theme.glass)
                .border_1()
                .border_color(theme.border)
                .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
        };

        let mut folders = card("Pastas da biblioteca");
        for (i, f) in self.st.folders.iter().enumerate() {
            folders = folders.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .h(px(40.0))
                    .px(px(12.0))
                    .rounded(px(10.0))
                    .bg(theme.glass_strong)
                    .child(icon(if f.is_dir() { Icon::Folder } else { Icon::Music }, 16.0, theme.accent))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(f.display().to_string()))
                    .child(
                        icon_button(("rm-folder", i), Icon::X, 13.0, theme.text_muted, theme)
                            .size(px(28.0))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_folder(i, cx))),
                    ),
            );
        }
        if self.st.folders.is_empty() {
            folders = folders
                .child(div().text_size(px(13.0)).text_color(theme.text_muted).child("Nenhuma pasta adicionada."));
        }
        folders = folders.child(
            div()
                .flex()
                .gap(px(10.0))
                .child(
                    pill_button("set-add", Some(Icon::FolderPlus), "Adicionar pasta", true, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_add_folder(cx))),
                )
                .child(
                    pill_button("set-rescan", Some(Icon::Refresh), "Reescanear", false, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
                ),
        );
        folders = folders.child(self.render_watch_toggle(theme, cx));

        let toggle_row = |id: &'static str,
                          label: &'static str,
                          hint: &'static str,
                          on: bool,
                          cx: &mut Context<Self>,
                          f: fn(&mut Aurora)| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(16.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    f(this);
                    this.mark_dirty();
                    cx.notify()
                }))
                .child(
                    div()
                        .flex_1()
                        .child(div().text_size(px(13.0)).child(label))
                        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(hint)),
                )
                .child(switch(on, theme))
        };

        let cf_options: [(f32, &str); 6] =
            [(0.0, "Desligado"), (2.0, "2 s"), (4.0, "4 s"), (6.0, "6 s"), (8.0, "8 s"), (12.0, "12 s")];
        let cf_now = self.st.crossfade_secs;
        let crossfade = setting_row(
            "Crossfade",
            "Funde o fim de uma faixa com o começo da próxima. Desligado = sem pausa entre faixas (gapless).",
            theme,
        )
        .child(segmented(
            "seg-cf",
            cf_options.iter().map(|(v, l)| (*l, (cf_now - v).abs() < 0.01)).collect(),
            theme,
            cx,
            move |a, i| a.st.crossfade_secs = cf_options[i].0,
        ));

        let norm_now = self.st.normalization;
        let norm_options = [
            (Normalization::Off, "Desligada"),
            (Normalization::Track, "Por faixa"),
            (Normalization::Album, "Por álbum"),
        ];
        let normalization = setting_row(
            "Normalização de volume",
            "Iguala o volume entre músicas (ReplayGain ou medição EBU R128 própria). Vale a partir da próxima faixa.",
            theme,
        )
        .child(segmented(
            "seg-norm",
            norm_options.iter().map(|(v, l)| (*l, *v == norm_now)).collect(),
            theme,
            cx,
            move |a, i| a.st.normalization = norm_options[i].0,
        ));

        let measured = self.library.tracks.iter().filter(|t| t.analyzed).count();
        let total = self.library.tracks.len();
        let analysis_label = match self.analysis {
            Some((done, of)) => format!("Medindo volume das faixas… {done} de {of}"),
            None if total == 0 => "Nenhuma faixa na biblioteca.".to_string(),
            None => format!("{measured} de {total} faixas medidas."),
        };

        let playback = card("Reprodução")
            .child(crossfade)
            .child(toggle_row(
                "set-cf-album",
                "Sem crossfade dentro do mesmo álbum",
                "Álbuns ao vivo e contínuos tocam emendados, como foram gravados.",
                self.st.crossfade_skip_album,
                cx,
                |a| a.st.crossfade_skip_album = !a.st.crossfade_skip_album,
            ))
            .child(normalization)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(icon(Icon::Gauge, 13.0, theme.text_muted))
                    .child(analysis_label),
            )
            .child(toggle_row(
                "set-accent",
                "Cores dinâmicas",
                "A interface adota a cor da capa que está tocando.",
                self.st.dynamic_accent,
                cx,
                |a| {
                    a.st.dynamic_accent = !a.st.dynamic_accent;
                    a.target_accent = if a.st.dynamic_accent {
                        accent_from_rgb(a.current_track().and_then(|t| t.accent))
                    } else {
                        accent_from_rgb(None)
                    };
                },
            ))
            .child(toggle_row(
                "set-eq",
                "Equalizador",
                "10 bandas com presets e pré-amplificação (⌘/Ctrl+E).",
                self.st.eq_enabled,
                cx,
                |a| {
                    let on = !a.st.eq_enabled;
                    a.set_eq_enabled(on);
                },
            ));

        let lib = &self.library;
        let stat = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(theme.glass_strong)
                .child(div().text_size(px(22.0)).font_weight(FontWeight::BOLD).child(value))
                .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(label))
        };
        let total_plays: u32 = self.st.play_counts.values().sum();
        let stats = card("Estatísticas").child(
            div()
                .flex()
                .gap(px(10.0))
                .child(stat("faixas", lib.tracks.len().to_string()))
                .child(stat("álbuns", lib.albums.len().to_string()))
                .child(stat("artistas", lib.artists.len().to_string()))
                .child(stat("de música", format_long(lib.total_duration_ms())))
                .child(stat("reproduções", total_plays.to_string())),
        );

        let mod_key = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
        let shortcuts = [
            ("Espaço".to_string(), "Tocar / pausar"),
            ("← / →".to_string(), "Voltar / avançar 5 s"),
            (format!("{mod_key} ← / →"), "Faixa anterior / próxima"),
            (format!("{mod_key} ↑ / ↓"), "Volume"),
            (format!("{mod_key} F"), "Buscar"),
            (format!("{mod_key} S / R"), "Aleatório / repetir"),
            (format!("{mod_key} E"), "Equalizador"),
            (format!("{mod_key} L"), "Favoritar a atual"),
            (format!("{mod_key} 1 / 2 / 3"), "Biblioteca / Tocando agora / Fila"),
            (format!("{mod_key} O"), "Adicionar pasta"),
            (format!("{mod_key} I"), "Editar informações da seleção"),
            (format!("{mod_key} A"), "Selecionar todas as faixas da lista"),
            ("↑ / ↓ · Shift".to_string(), "Mover / estender a seleção"),
            ("Enter".to_string(), "Tocar a seleção"),
            ("Delete".to_string(), "Remover a seleção da playlist ou da fila"),
            ("Esc".to_string(), "Voltar / fechar"),
        ];
        let mut keys = card("Atalhos de teclado");
        for (k, v) in shortcuts {
            keys = keys.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.0))
                    .child(div().text_color(theme.text_muted).child(v))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(theme.glass_strong)
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(12.0))
                            .child(k),
                    ),
            );
        }

        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .px(px(PAD))
            .pb(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .pt(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child("AURORA"),
                    )
                    .child(
                        div()
                            .text_size(px(40.0))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .line_height(px(46.0))
                            .child("Ajustes"),
                    ),
            )
            .child(folders)
            .child(playback)
            .child(self.render_output_card(theme, cx))
            .child(self.render_internet_card(theme, cx))
            .child(self.render_scrobble_card(theme, cx))
            .child(stats)
            .child(keys)
            .child(div().text_size(px(12.0)).text_color(theme.text_faint).child(format!(
                "Aurora {} · Rust + GPUI · formatos: MP3, FLAC, OGG/Vorbis, AAC/M4A, ALAC, WAV, AIFF, CAF, MKA",
                env!("CARGO_PKG_VERSION")
            )))
            .into_any_element()
    }
}

fn setting_row(label: &'static str, hint: &'static str, theme: &Theme) -> gpui::Div {
    div().flex().flex_col().gap(px(8.0)).child(
        div()
            .child(div().text_size(px(13.0)).child(label))
            .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(hint)),
    )
}

/// Botões lado a lado com uma opção ativa.
fn segmented(
    id: &'static str,
    options: Vec<(&'static str, bool)>,
    theme: &Theme,
    cx: &mut Context<Aurora>,
    on_select: impl Fn(&mut Aurora, usize) + Clone + 'static,
) -> impl IntoElement {
    let mut row = div().flex().flex_wrap().gap(px(4.0)).p(px(3.0)).rounded(px(10.0)).bg(theme.glass_strong);
    for (i, (label, active)) in options.into_iter().enumerate() {
        let on_select = on_select.clone();
        let hover = theme.glass_active;
        row = row.child(
            div()
                .id((id, i))
                .px(px(12.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .when(active, |el| {
                    el.bg(theme.accent).text_color(gpui::hsla(0.0, 0.0, 0.06, 1.0)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |el| el.text_color(theme.text_muted).hover(move |s| s.bg(hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_select(this, i);
                    this.mark_dirty();
                    cx.notify()
                })),
        );
    }
    row
}

pub fn switch(on: bool, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(40.0))
        .h(px(24.0))
        .rounded_full()
        .p(px(3.0))
        .flex()
        .when(on, |el| el.justify_end().bg(theme.accent))
        .when(!on, |el| el.bg(theme.glass_active))
        .child(div().size(px(18.0)).rounded_full().bg(gpui::white()).shadow(super::widgets::soft_shadow()))
}

/// Barrinha de destaque à esquerda das linhas selecionadas.
fn selection_mark(theme: &Theme) -> impl IntoElement {
    div().absolute().left(px(3.0)).top(px(18.0)).bottom(px(18.0)).w(px(3.0)).rounded_full().bg(theme.accent)
}

/// Linha sob o cursor ao arrastar: mostra onde o bloco vai entrar (acima ou abaixo dela).
fn drop_indicator(style: StyleRefinement, below: bool, accent: Hsla) -> StyleRefinement {
    let style = style.bg(Hsla { a: 0.12, ..accent }).border_color(accent);
    if below { style.border_b_2() } else { style.border_t_2() }
}

fn drag_preview(d: &DraggedTracks, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
    cx.new(|_| DragPreview { label: d.label.clone(), accent: d.accent, offset })
}

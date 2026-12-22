//! Páginas com lista de faixas: cabeçalho (capa, título, ações), colunas ordenáveis e linhas.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, SharedString, div, prelude::*, px, uniform_list,
};

use super::{drop_indicator, selection_mark};
use crate::assets::Icon;
use crate::ui::metrics::{COMPACT_PAD, COMPACT_ROW_H, PAD, ROW_COVER};
use crate::ui::responsive::TOUCH;
use crate::ui::theme::Theme;
use crate::ui::widgets::{
    TipExt, cover, format_long, format_ms, icon, icon_button, mini_bars, page_kicker, page_subtitle, page_title,
    pill_button, plural, soft_shadow,
};
use crate::ui::*;

const STARS_W: f32 = 84.0;

struct Hero {
    kicker: SharedString,
    title: SharedString,
    subtitle: SharedString,
    cover: Option<Option<PathBuf>>,
    round: bool,
}

impl Aurora {
    /// Cabeçalho da página: textos fixos da página e, nas páginas de um item (álbum, artista,
    /// gênero, playlist), nome, capa e resumo dele.
    fn hero(&self) -> Hero {
        let lib = &self.store.library;
        let n = self.browse.rows.len();
        let dur: u64 = self.browse.rows.iter().map(|&i| lib.tracks[i].duration_ms).sum();
        let stats = format!("{} · {}", plural(n, "faixa", "faixas"), format_long(dur));
        let first_cover = || self.browse.rows.first().and_then(|&i| lib.tracks[i].cover.clone());
        let mut hero = Hero {
            kicker: self.browse.page.kicker().into(),
            title: self.browse.page.title().into(),
            subtitle: stats.clone().into(),
            cover: None,
            round: false,
        };
        let mut item = |title: &str, subtitle: String, cover: Option<PathBuf>| {
            hero.title = title.to_string().into();
            hero.subtitle = subtitle.into();
            hero.cover = Some(cover);
        };
        match self.browse.page {
            Page::Smart(i) => {
                if let Some(pl) = self.st.smart_playlists.get(i) {
                    item(&pl.name, format!("{} · {}", pl.summary(), stats), first_cover());
                }
            }
            Page::Album(a) => {
                if let Some(album) = lib.albums.get(a) {
                    let year = album.year.map(|y| format!(" · {y}")).unwrap_or_default();
                    item(&album.title, format!("{}{} · {}", album.artist, year, stats), album.cover.clone());
                }
            }
            Page::Artist(a) => {
                if let Some(g) = lib.artists.get(a) {
                    item(&g.name, format!("{} · {}", plural(g.albums, "álbum", "álbuns"), stats), g.cover.clone());
                    hero.round = true;
                }
            }
            Page::Genre(g) => {
                if let Some(g) = lib.genres.get(g) {
                    item(&g.name, stats, g.cover.clone());
                }
            }
            Page::Playlist(p) => {
                if let Some(pl) = self.st.playlists.get(p) {
                    item(&pl.name, stats, first_cover());
                }
            }
            _ => {}
        }
        hero
    }

    pub(super) fn render_track_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hero = self.hero();
        let actions = self.hero_actions(theme, cx);
        let body: AnyElement = if self.browse.rows.is_empty() {
            self.render_empty(theme, cx)
        } else {
            self.render_track_list(theme, cx).into_any_element()
        };
        let hero = if self.short_height() {
            render_short_hero(hero, actions)
        } else {
            render_hero(hero, actions, self.layout.compact, theme)
        };
        div().flex().flex_col().size_full().child(hero).child(body).into_any_element()
    }

    /// Tocar, aleatório e fila para as linhas da página, mais as ações da playlist aberta.
    fn hero_actions(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let rows = self.browse.rows.clone();
        let mut actions = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .mt(px(18.0))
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
        let action =
            |id: &'static str, ic: Icon, tip: &'static str| icon_button(id, ic, 17.0, theme.text_muted, theme).tip(tip);
        match self.browse.page {
            Page::Playlist(p) => {
                actions = actions
                    .child(action("pl-rename", Icon::Lyrics, "Renomear").on_click(cx.listener(
                        move |this, _, window, cx| this.open_modal(ModalKind::RenamePlaylist(p), window, cx),
                    )))
                    .child(
                        action("pl-export", Icon::FileDown, "Exportar M3U")
                            .on_click(cx.listener(move |this, _, _, cx| this.export_playlist(p, cx))),
                    )
                    .child(action("pl-delete", Icon::Trash, "Excluir playlist").on_click(cx.listener(
                        move |this, _, window, cx| this.open_modal(ModalKind::DeletePlaylist(p), window, cx),
                    )));
            }
            Page::Smart(i) => {
                actions =
                    actions
                        .child(pill_button("smart-edit", Some(Icon::Wand), "Editar regras", false, theme).on_click(
                            cx.listener(move |this, _, window, cx| this.open_smart_editor(Some(i), window, cx)),
                        ))
                        .child(action("smart-delete", Icon::Trash, "Excluir playlist inteligente").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.smart.confirm_delete = Some(i);
                                cx.notify()
                            }),
                        ));
            }
            page if page.is_track_list() && !rows.is_empty() => {
                actions = actions.child(action("hero-save", Icon::Plus, "Salvar como playlist").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_modal(ModalKind::NewPlaylist { tracks: rows.clone() }, window, cx)
                    },
                )));
            }
            _ => {}
        }
        actions
    }

    /// Colunas e linhas das faixas da página (também usadas na página de pastas).
    pub(in crate::ui) fn render_track_list(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        // No compacto não há colunas: cada linha resume tudo.
        let columns = (!self.layout.compact).then(|| self.render_columns(theme, cx));
        div().flex().flex_col().flex_1().min_h_0().children(columns).child(
            uniform_list(
                "tracks",
                self.browse.rows.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    range.map(|i| this.render_track_row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.browse.list_scroll)
            .flex_1()
            .px(px(self.pad() - 12.0))
            .pb(px(12.0)),
        )
    }

    fn render_columns(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (key, asc) = self.browse.sort;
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

    fn render_track_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let row = RowIx(i);
        let Some((idx, t)) = self.browse.rows.get(i).and_then(|&ix| Some((ix, self.store.library.get(ix)?))) else {
            return div().into_any_element();
        };
        let playing_this = self.playback.now.as_ref().is_some_and(|n| n.track == idx);
        let selected = self.browse.selection.contains(row);
        let fav = self.st.favorites.contains(&t.path);
        let plays = self.st.play_counts.get(&t.path).copied().unwrap_or(0);
        let hover = theme.glass_hover;
        let accent = theme.accent;
        let (source, playlist) = match self.browse.page {
            Page::Playlist(p) => (DragSource::Playlist(p), Some(p)),
            _ => (DragSource::Library, None),
        };
        // Reordenar só faz sentido na ordem natural da playlist, sem filtro de busca.
        let reorder =
            playlist.filter(|_| self.browse.sort.0 == SortKey::Natural && self.browse.search.text.trim().is_empty());
        let disc = self.disc_label(i);
        let rating = self.rating_of_path(&t.path);

        let base = self
            .list_row(("row", idx.index()), row, source, cx, |this, row, cx| {
                let rows = this.browse.rows.clone();
                this.play_list(rows, row.0, cx);
            })
            .when(playing_this && !selected, |el| el.bg(theme.accent_alpha(0.10)))
            .when(selected, |el| el.bg(theme.glass_active).child(selection_mark(&theme)))
            .hover(move |s| s.bg(hover));
        let more = icon_button(("more", idx.index()), Icon::More, 15.0, theme.text_muted, &theme)
            .when(self.layout.compact, |el| el.w(px(36.0)).h(px(TOUCH)).rounded(px(12.0)))
            .when(!self.layout.compact, |el| el.size(px(32.0)))
            // O segundo de dois cliques rápidos não pode contar como duplo clique na linha.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.open_row_menu(row, ev.position(), cx);
                cx.stop_propagation();
            }));
        if self.layout.compact {
            // Uma coluna: capa, título, "artista · álbum", duração e o menu.
            return base
                .h(px(COMPACT_ROW_H))
                .gap(px(12.0))
                .pr(px(0.0))
                .child(cover(t.cover.as_ref(), 48.0, 8.0, &theme))
                .child(self.title_cell(t, playing_this, true, &theme))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(format_ms(t.duration_ms)))
                        .child(more),
                )
                .into_any_element();
        }

        base.group("track-row")
            .when_some(disc, |el, disc| el.child(disc_label(disc, accent)))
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
            .child(div().w(px(28.0)).flex().items_center().text_size(px(12.0)).child(self.track_number(i, &theme)))
            .child(cover(t.cover.as_ref(), ROW_COVER, 8.0, &theme))
            .child(self.title_cell(t, playing_this, false, &theme))
            .child(self.album_cell(t, &theme))
            .child(
                div().w(px(STARS_W)).child(
                    self.render_stars(format!("stars-{}", idx.index()), vec![idx], 12.0, &theme, cx)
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
                    ("fav", idx.index()),
                    if fav { Icon::HeartFill } else { Icon::Heart },
                    15.0,
                    if fav { theme.accent } else { theme.text_faint },
                    &theme,
                )
                .size(px(32.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
            .child(more)
            .into_any_element()
    }

    /// Álbuns com vários discos: número do disco quando a linha abre um disco novo.
    fn disc_label(&self, row: usize) -> Option<u32> {
        let disc_of = |r: usize| self.browse.rows.get(r).map(|&i| self.store.library.tracks[i].disc_no.unwrap_or(1));
        let disc = disc_of(row)?;
        (self.is_multi_disc() && (row == 0 || disc_of(row - 1) != Some(disc))).then_some(disc)
    }

    fn is_multi_disc(&self) -> bool {
        matches!(self.browse.page, Page::Album(_))
            && self.browse.rows.iter().any(|&i| self.store.library.tracks[i].disc_no.unwrap_or(1) > 1)
    }

    /// Número da linha (no álbum, o da faixa; com vários discos, "disco-faixa") ou as
    /// barrinhas animadas na faixa que está tocando.
    fn track_number(&self, row: usize, theme: &Theme) -> AnyElement {
        let Some((idx, t)) = self.browse.rows.get(row).and_then(|&i| Some((i, self.store.library.get(i)?))) else {
            return div().into_any_element();
        };
        if self.playback.now.as_ref().is_some_and(|n| n.track == idx) {
            return mini_bars(&self.spectrum.bars, theme, self.is_playing()).into_any_element();
        }
        let album_page = matches!(self.browse.page, Page::Album(_));
        let n = if album_page { t.track_no.map_or(row + 1, |n| n as usize) } else { row + 1 };
        let label = if self.is_multi_disc() { format!("{}-{n:02}", t.disc_no.unwrap_or(1)) } else { n.to_string() };
        div().text_color(theme.text_faint).child(label).into_any_element()
    }

    /// Título e artista; `with_album` junta o álbum ao artista (linhas do layout compacto).
    fn title_cell(&self, t: &Track, playing_this: bool, with_album: bool, theme: &Theme) -> Div {
        let subtitle = if with_album {
            format!("{} · {}", t.display_artist(), t.display_album())
        } else {
            t.display_artist().to_string()
        };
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
            .child(div().truncate().text_size(px(12.0)).text_color(theme.text_muted).child(subtitle))
    }

    /// Álbum e, quando ordenado por data de entrada (ou em "Adicionadas"), a data.
    fn album_cell(&self, t: &Track, theme: &Theme) -> Div {
        let show_added = self.browse.sort.0 == SortKey::Added || self.browse.page == Page::RecentlyAdded;
        let added = show_added.then(|| format!("Adicionada em {}", crate::smart::format_date(t.added)));
        div()
            .flex_basis(px(0.0))
            .flex_grow(2.0)
            .min_w_0()
            .flex()
            .flex_col()
            .child(div().truncate().text_color(theme.text_muted).child(t.display_album().to_string()))
            .when_some(added, |el, a| {
                el.child(div().truncate().text_size(px(11.0)).text_color(theme.text_faint).child(a))
            })
    }
}

/// Cabeçalho das páginas de lista: capa (redonda para artistas), sobretítulo, título,
/// resumo e ações.
fn render_hero(hero: Hero, actions: Div, compact: bool, theme: &Theme) -> Div {
    let (pad, cover_size, title_size) = if compact { (COMPACT_PAD, 88.0, 26.0) } else { (PAD, 148.0, 34.0) };
    div()
        .flex()
        .items_end()
        .gap(px(if compact { 16.0 } else { 24.0 }))
        .px(px(pad))
        .pt(px(4.0))
        .pb(px(if compact { 12.0 } else { 18.0 }))
        .when_some(hero.cover.clone(), |el, c| {
            let size = cover_size;
            el.child(div().rounded(px(if hero.round { size } else { 16.0 })).shadow(soft_shadow()).child(cover(
                c.as_ref(),
                size,
                if hero.round { size / 2.0 } else { 16.0 },
                theme,
            )))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(page_kicker(&hero.kicker, theme))
                .child(
                    page_title(hero.title.clone(), if hero.cover.is_some() { title_size } else { title_size + 6.0 })
                        .when(compact, |el| el.line_height(px(36.0)))
                        .truncate(),
                )
                .child(page_subtitle(hero.subtitle.clone(), theme))
                .child(actions.when(compact, |el| el.mt(px(12.0)).flex_wrap())),
        )
}

/// Cabeçalho de uma linha para telas baixas (celular deitado): título e ações lado a lado.
fn render_short_hero(hero: Hero, actions: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(COMPACT_PAD))
        .pb(px(8.0))
        .child(page_title(hero.title, 24.0).line_height(px(32.0)).flex_1().min_w_0().truncate())
        .child(actions.mt(px(0.0)).flex_none())
}

/// Rótulo "DISCO n" no alto da primeira linha de cada disco.
fn disc_label(disc: u32, accent: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top(px(3.0))
        .left(px(12.0))
        .text_size(px(9.0))
        .font_weight(FontWeight::BOLD)
        .text_color(accent)
        .child(format!("DISCO {disc}"))
}

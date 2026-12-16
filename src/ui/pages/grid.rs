//! Grades de álbuns, artistas e gêneros.

use std::ops::Range;

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px, uniform_list};

use crate::assets::Icon;
use crate::ui::metrics::{PAD, SIDEBAR_W};
use crate::ui::theme::Theme;
use crate::ui::widgets::{cover, glow, icon, page_kicker, page_subtitle, page_title, plural, soft_shadow};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_grid(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (title, kicker) = (self.browse.page.title(), self.browse.page.kicker());
        let count = match self.browse.page {
            Page::Albums => plural(self.browse.grid.len(), "álbum", "álbuns"),
            Page::Artists => plural(self.browse.grid.len(), "artista", "artistas"),
            _ => plural(self.browse.grid.len(), "gênero", "gêneros"),
        };
        let width = window.viewport_size().width / px(1.0) - SIDEBAR_W - PAD * 2.0;
        let gap = 22.0;
        let min_card = 170.0;
        let cols = (((width + gap) / (min_card + gap)).floor() as usize).max(2);
        let card = ((width - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let n_rows = self.browse.grid.len().div_ceil(cols);

        let header = div()
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(18.0))
            .child(page_kicker(kicker, theme))
            .child(page_title(title, 40.0))
            .child(page_subtitle(count, theme));

        let body: AnyElement = if self.browse.grid.is_empty() {
            self.render_empty(theme, cx)
        } else {
            uniform_list(
                "grid",
                n_rows,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    range.map(|r| this.render_grid_row(r, cols, card, gap, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.browse.list_scroll)
            .flex_1()
            .px(px(PAD))
            .into_any_element()
        };
        div().flex().flex_col().size_full().child(header).child(body).into_any_element()
    }

    fn render_grid_row(&mut self, r: usize, cols: usize, card: f32, gap: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let start = r * cols;
        let end = (start + cols).min(self.browse.grid.len());
        let page = self.browse.page;
        let mut row = div().flex().gap(px(gap)).h(px(card + 70.0));
        for &item in &self.browse.grid[start..end] {
            let (title, subtitle, cov, round, target, tracks) = match page {
                Page::Albums => {
                    let a = &self.store.library.albums[item];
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
                    let g = &self.store.library.artists[item];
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
                    let g = &self.store.library.genres[item];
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
                            .shadow(soft_shadow())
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
                                    .shadow(glow(theme.accent_alpha(0.6), 18.0, 0.0))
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
}

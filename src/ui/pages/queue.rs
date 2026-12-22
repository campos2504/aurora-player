//! Página da fila de reprodução.

use std::ops::Range;

use gpui::{AnyElement, Context, FontWeight, MouseButton, ScrollStrategy, div, prelude::*, px, uniform_list};

use super::{drop_indicator, selection_mark};
use crate::assets::Icon;
use crate::ui::metrics::{PAD, ROW_COVER};
use crate::ui::theme::Theme;
use crate::ui::widgets::{
    cover, empty_state, format_long, format_ms, icon, icon_button, mini_bars, page_kicker, page_subtitle, page_title,
    pill_button, plural,
};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_queue(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.browse.selection.retain_below(self.playback.queue.items.len());
        let total: u64 = self.playback.queue.items.iter().filter_map(|&i| self.track(i)).map(|t| t.duration_ms).sum();
        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(18.0))
            .child(div().child(page_kicker("Reprodução", theme)).child(page_title("Fila", 40.0)).child(page_subtitle(
                format!("{} · {}", plural(self.playback.queue.items.len(), "faixa", "faixas"), format_long(total)),
                theme,
            )))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(pill_button("q-current", Some(Icon::Disc), "Ir para a atual", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(p) = this.playback.queue.pos {
                                this.browse.list_scroll.scroll_to_item(p, ScrollStrategy::Center);
                            }
                            cx.notify()
                        }),
                    ))
                    .child(pill_button("q-clear", Some(Icon::Trash), "Limpar próximas", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.playback.queue.clear_upcoming();
                            this.queue_changed();
                            this.browse.selection.clear();
                            this.mark_dirty();
                            cx.notify()
                        }),
                    )),
            );

        let body: AnyElement = if self.playback.queue.items.is_empty() {
            empty_state(8.0)
                .child(icon(Icon::Queue, 36.0, theme.text_faint))
                .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child("A fila está vazia"))
                .child(page_subtitle("Dê dois cliques numa música para começar.", theme))
                .into_any_element()
        } else {
            uniform_list(
                "queue",
                self.playback.queue.items.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    range.map(|i| this.render_queue_row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.browse.list_scroll)
            .flex_1()
            .px(px(PAD - 12.0))
            .into_any_element()
        };
        div().flex().flex_col().size_full().child(header).child(body).into_any_element()
    }

    fn render_queue_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let row = RowIx(i);
        let Some(t) = self.playback.queue.items.get(i).and_then(|&ix| self.store.library.get(ix)) else {
            return div().into_any_element();
        };
        let current = self.playback.queue.pos == Some(i);
        let past = self.playback.queue.pos.is_some_and(|p| i < p);
        let hover = theme.glass_hover;
        let last = self.playback.queue.items.len() - 1;
        let selected = self.browse.selection.contains(row);
        let accent = theme.accent;
        // Botões pequenos de cada linha (subir, descer, remover).
        let row_button = |id: &'static str, ic: Icon, enabled: bool| {
            icon_button((id, i), ic, 14.0, if enabled { theme.text_muted } else { theme.text_faint }, &theme)
                .size(px(30.0))
                // O segundo de dois cliques rápidos não pode contar como duplo clique na linha.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        self.list_row(("qrow", i), row, DragSource::Queue, cx, |this, row, cx| {
            if let Some(i) = this.playback.queue.jump(row.0) {
                this.start_track(i, std::time::Duration::ZERO, false, cx);
            }
        })
        .when(current, |el| el.bg(theme.accent_alpha(0.12)).border_1().border_color(theme.accent_alpha(0.25)))
        .when(past && !selected, |el| el.opacity(0.5))
        .when(selected, |el| el.bg(theme.glass_active).child(selection_mark(&theme)))
        .hover(move |s| s.bg(hover))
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
            mini_bars(&self.spectrum.bars, &theme, self.is_playing()).into_any_element()
        } else {
            (i + 1).to_string().into_any_element()
        }))
        .child(cover(t.cover.as_ref(), ROW_COVER, 8.0, &theme))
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
        .child(row_button("q-up", Icon::ArrowUp, i > 0).on_click(cx.listener(move |this, _, _, cx| {
            if i > 0 {
                this.move_queue_rows(&[row], RowIx(i - 1));
            }
            cx.stop_propagation();
            cx.notify()
        })))
        .child(row_button("q-down", Icon::ArrowDown, i < last).on_click(cx.listener(move |this, _, _, cx| {
            if i < last {
                this.move_queue_rows(&[row], RowIx(i + 1));
            }
            cx.stop_propagation();
            cx.notify()
        })))
        .child(row_button("q-rm", Icon::X, true).on_click(cx.listener(move |this, _, _, cx| {
            this.remove_queue_rows(&[row], cx);
            cx.stop_propagation();
            cx.notify()
        })))
        .into_any_element()
    }
}

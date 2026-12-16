//! Tela "Tocando agora": capa grande, letra sincronizada e visualizador de espectro.

use std::ops::Range;

use gpui::{
    AnyElement, Context, FontWeight, ScrollStrategy, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
    uniform_list,
};

use super::theme::Theme;
use super::widgets::{cover, glow, icon, pill_button};
use super::*;
use crate::assets::Icon;

const LYRIC_H: f32 = 44.0;

impl Aurora {
    pub fn render_now_playing(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.current_track().cloned() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .pb(px(60.0))
                .child(icon(Icon::Sparkles, 40.0, theme.accent))
                .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child("Nada tocando"))
                .child(
                    div().text_size(px(13.0)).text_color(theme.text_muted).child("Escolha uma música na biblioteca."),
                )
                .child(
                    div().mt(px(8.0)).child(
                        pill_button("np-library", Some(Icon::Music), "Abrir biblioteca", true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.navigate(Page::Songs, cx))),
                    ),
                )
                .into_any_element();
        };

        let viewport = window.viewport_size();
        let avail_h = viewport.height / px(1.0) - 52.0 - 120.0 - 150.0;
        let cover_size = avail_h.clamp(200.0, 380.0);
        let idx = self.now.as_ref().map(|n| n.track).unwrap_or(0);
        let fav = self.is_favorite(idx);

        let pos = self.position_ms();
        let lyrics_active = self.lyrics.as_ref().and_then(|(_, l)| l.active_line(pos));
        if lyrics_active != self.last_lyric_line {
            self.last_lyric_line = lyrics_active;
            if let Some(line) = lyrics_active {
                self.lyrics_scroll.scroll_to_item(line, ScrollStrategy::Center);
            }
        }

        let info = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .w(px(cover_size + 40.0))
            .child(div().rounded(px(24.0)).shadow(glow(theme.accent_alpha(0.45), 80.0, 4.0)).child(cover(
                track.cover.as_ref(),
                cover_size,
                24.0,
                theme,
            )))
            .child(
                div()
                    .mt(px(22.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(24.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(track.title.clone()),
                            )
                            .child(div().truncate().text_size(px(15.0)).text_color(theme.text_muted).child(format!(
                                "{} — {}",
                                track.display_artist(),
                                track.display_album()
                            ))),
                    )
                    .child(
                        super::widgets::icon_button(
                            "np-fav",
                            if fav { Icon::HeartFill } else { Icon::Heart },
                            20.0,
                            if fav { theme.accent } else { theme.text_muted },
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_favorite(idx);
                            cx.notify()
                        })),
                    ),
            )
            .child(div().w_full().child(self.render_stars("np-stars", vec![idx], 16.0, theme, cx)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(6.0))
                    .flex_wrap()
                    .child(chip(track.quality_label(), theme))
                    .when_some(self.output_label(), |el, l| el.child(chip(l, theme)))
                    .when_some(track.year, |el, y| el.child(chip(y.to_string(), theme)))
                    .when(!track.genre.is_empty(), |el| el.child(chip(track.genre.clone(), theme)))
                    .when(self.st.eq_enabled && !self.is_casting(), |el| {
                        el.child(chip(format!("EQ {}", self.st.eq_preset), theme))
                    })
                    .children(self.cast_chip(theme)),
            );

        let fetching = self.online.lyrics_fetching.as_ref().is_some_and(|p| *p == track.path);
        let lyrics_panel: AnyElement = match &self.lyrics {
            Some((path, lyrics)) if !lyrics.is_empty() => {
                let synced = lyrics.synced();
                let count = lyrics.lines.len();
                let from_internet = self.online.lyrics_online.as_ref() == Some(path);
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pb(px(8.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_faint)
                            .child(icon(Icon::Lyrics, 14.0, theme.text_faint))
                            .child(if synced { "LETRA SINCRONIZADA" } else { "LETRA" }),
                    )
                    .when(from_internet, |el| {
                        el.child(
                            div()
                                .mt(px(-6.0))
                                .pb(px(8.0))
                                .text_size(px(11.0))
                                .text_color(theme.text_faint)
                                .child("Letra: LRCLIB"),
                        )
                    })
                    .child(
                        uniform_list(
                            "lyrics",
                            count,
                            cx.processor(|this, range: Range<usize>, _window, cx| {
                                range.map(|i| this.render_lyric_line(i, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.lyrics_scroll)
                        .flex_1(),
                    )
                    .into_any_element()
            }
            _ => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .text_color(theme.text_faint)
                .child(icon(Icon::Lyrics, 28.0, theme.text_faint))
                .child(div().text_size(px(14.0)).child(if self.lyrics.is_none() {
                    "Carregando letra…"
                } else if fetching {
                    "Buscando letra…"
                } else {
                    "Sem letra para esta faixa"
                }))
                .child(
                    div()
                        .text_size(px(12.0))
                        .child("Coloque um arquivo .lrc com o mesmo nome da música para ver a letra sincronizada."),
                )
                .into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .px(px(32.0))
            .child(
                div().flex().flex_1().min_h_0().gap(px(40.0)).items_center().child(info).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .py(px(10.0))
                        .px(px(24.0))
                        .rounded(px(24.0))
                        .bg(theme.glass)
                        .border_1()
                        .border_color(theme.border)
                        .pt(px(18.0))
                        .child(lyrics_panel),
                ),
            )
            .child(self.render_visualizer(theme, 120.0))
            .into_any_element()
    }

    fn render_lyric_line(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme();
        let Some((_, lyrics)) = &self.lyrics else { return div().into_any_element() };
        let Some((time, text)) = lyrics.lines.get(i).cloned() else { return div().into_any_element() };
        let active = self.last_lyric_line == Some(i);
        let distance = self.last_lyric_line.map_or(3, |a| a.abs_diff(i));
        let color = if !lyrics.synced() {
            theme.text_muted
        } else if active {
            theme.text
        } else {
            gpui::hsla(0.0, 0.0, 1.0, (0.55 - distance as f32 * 0.08).max(0.18))
        };
        div()
            .id(("lyric", i))
            .h(px(LYRIC_H))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .text_size(px(if active { 24.0 } else { 19.0 }))
            .font_weight(if active { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
            .text_color(color)
            .when(time.is_some(), |el| {
                el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ms) = time {
                        this.engine.seek(std::time::Duration::from_millis(ms));
                    }
                    cx.notify()
                }))
            })
            .child(if text.is_empty() { "♪".to_string() } else { text })
            .into_any_element()
    }

    /// Barras do espectro em gradiente, com reflexo suave.
    pub fn render_visualizer(&self, theme: &Theme, height: f32) -> impl IntoElement {
        let bars = &self.spectrum.bars;
        div().flex_none().h(px(height + 20.0)).w_full().flex().items_end().gap(px(3.0)).pb(px(16.0)).children(
            bars.iter().map(|&v| {
                let h = (v * height).max(3.0);
                div().flex_1().h(px(h)).rounded_t(px(3.0)).rounded_b(px(1.0)).bg(linear_gradient(
                    0.0,
                    linear_color_stop(theme.accent_alpha(0.25), 0.0),
                    linear_color_stop(theme.accent_alpha(0.25 + 0.75 * v), 1.0),
                ))
            }),
        )
    }
}

fn chip(label: impl Into<gpui::SharedString>, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .bg(theme.glass_strong)
        .border_1()
        .border_color(theme.border)
        .text_size(px(11.0))
        .text_color(theme.text_muted)
        .child(label.into())
}

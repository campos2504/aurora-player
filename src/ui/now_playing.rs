//! Tela "Tocando agora": capa grande, letra sincronizada e visualizador de espectro.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, FontWeight, ScrollStrategy, Window, div, linear_color_stop, linear_gradient, prelude::*,
    px, uniform_list,
};

use super::theme::Theme;
use super::widgets::{chip, cover, empty_state, fav_button, glow, icon, page_subtitle, pill_button};
use super::*;
use crate::assets::Icon;

const LYRIC_H: f32 = 44.0;
/// Altura aproximada do bloco de controles do "Tocando agora" compacto.
const COMPACT_CONTROLS_H: f32 = 290.0;

impl Aurora {
    pub fn render_now_playing(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.current_track().cloned() else { return render_nothing_playing(theme, cx) };
        self.follow_lyrics();
        if self.layout.compact {
            return self.render_now_playing_compact(&track, theme, cx);
        }
        let viewport = window.viewport_size();
        let avail_h = viewport.height / px(1.0) - 52.0 - 120.0 - 150.0;
        let cover_size = avail_h.clamp(200.0, 380.0);
        div()
            .flex()
            .flex_col()
            .size_full()
            .px(px(32.0))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(40.0))
                    .items_center()
                    .child(self.render_track_info(&track, cover_size, theme, cx))
                    .child(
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
                            .child(self.render_lyrics_panel(&track, theme, cx)),
                    ),
            )
            .child(self.render_visualizer(theme, 120.0))
            .into_any_element()
    }

    /// Tela cheia do layout compacto: capa (ou a letra) e, abaixo dela (ao lado, com a tela
    /// deitada), título, barra de progresso, controles e os botões secundários.
    fn render_now_playing_compact(&mut self, track: &Track, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let l = self.layout;
        let portrait = l.portrait();
        let avail_h = l.height - l.safe.top - l.safe.bottom - 52.0;
        let avail_w = l.content_width() - 48.0;
        // Em pé: capa na largura toda, limitada pela altura que sobra para os controles.
        let art_size = if portrait {
            avail_w.min(avail_h - COMPACT_CONTROLS_H - 32.0)
        } else {
            (avail_h - 24.0).min(avail_w * 0.45)
        }
        .max(120.0);
        let art = if self.np_lyrics {
            div()
                .size_full()
                .px(px(18.0))
                .pt(px(14.0))
                .rounded(px(20.0))
                .bg(theme.glass)
                .border_1()
                .border_color(theme.border)
                .child(self.render_lyrics_panel(track, theme, cx))
                .into_any_element()
        } else {
            div()
                .rounded(px(20.0))
                .shadow(glow(theme.accent_alpha(0.45), 60.0, 4.0))
                .child(cover(track.cover.as_ref(), art_size, 20.0, theme))
                .into_any_element()
        };
        let art_area = div().flex().items_center().justify_center().min_h_0().child(art);
        let controls = self.render_compact_controls(track, theme, cx);
        let body = if portrait {
            // Capa e controles juntos, centralizados na altura (a letra ocupa o espaço livre).
            let art_area = if self.np_lyrics { art_area.flex_1().w_full() } else { art_area.flex_none() };
            div().flex().flex_col().justify_center().gap(px(32.0)).child(art_area).child(controls)
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(32.0))
                .child(art_area.flex_none().w(px(art_size)).h_full())
                .child(div().flex_1().min_w_0().child(controls))
        };
        body.size_full().px(px(24.0)).pb(px(16.0)).into_any_element()
    }

    /// Título e favoritar, progresso, controles grandes e a fileira de botões secundários.
    fn render_compact_controls(&self, track: &Track, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let idx = self.playback.now.as_ref().map(|n| n.track).unwrap_or_default();
        let fav = self.is_favorite(idx);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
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
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(track.title.clone()),
                            )
                            .child(div().truncate().text_size(px(14.0)).text_color(theme.text_muted).child(format!(
                                "{} — {}",
                                track.display_artist(),
                                track.display_album()
                            ))),
                    )
                    .child(fav_button("np-fav", fav, 22.0, theme).on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_favorite(idx);
                        cx.notify()
                    }))),
            )
            .child(self.bar_progress(theme, cx))
            .child(self.bar_controls(true, theme, cx))
            .child(div().flex().justify_between().children(self.player_actions(theme, cx)))
    }

    /// Rola a letra até a linha do momento quando ela muda.
    fn follow_lyrics(&mut self) {
        let pos = self.position_ms();
        let active = self.lyrics.as_ref().and_then(|(_, l)| l.active_line(pos));
        if active != self.last_lyric_line {
            self.last_lyric_line = active;
            if let Some(line) = active {
                self.lyrics_scroll.scroll_to_item(line, ScrollStrategy::Center);
            }
        }
    }

    /// Capa grande, título, favoritar, estrelas e selos (qualidade, saída, ano, gênero, EQ, cast).
    fn render_track_info(&self, track: &Track, cover_size: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let idx = self.playback.now.as_ref().map(|n| n.track).unwrap_or_default();
        let fav = self.is_favorite(idx);
        div()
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
                    .child(fav_button("np-fav", fav, 20.0, theme).on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_favorite(idx);
                        cx.notify()
                    }))),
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
                    .when(self.eq.enabled() && !self.is_casting(), |el| {
                        el.child(chip(format!("EQ {}", self.eq.preset().name()), theme))
                    })
                    .children(self.cast_chip(theme)),
            )
    }

    /// Letra (sincronizada ou não, com o crédito do LRCLIB) ou o aviso de que não há letra.
    fn render_lyrics_panel(&self, track: &Track, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((path, lyrics)) = self.lyrics.as_ref().filter(|(_, l)| !l.is_empty()) else {
            let fetching = self.online.lyrics_fetching.as_ref().is_some_and(|p| *p == track.path);
            return div()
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
                .into_any_element();
        };
        let synced = lyrics.synced();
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
                    lyrics.lines.len(),
                    cx.processor(|this, range: Range<usize>, _window, cx| {
                        range.map(|i| this.render_lyric_line(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.lyrics_scroll)
                .flex_1(),
            )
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
                        this.seek_to(std::time::Duration::from_millis(ms));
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

fn render_nothing_playing(theme: &Theme, cx: &mut Context<Aurora>) -> AnyElement {
    empty_state(10.0)
        .child(icon(Icon::Sparkles, 40.0, theme.accent))
        .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child("Nada tocando"))
        .child(page_subtitle("Escolha uma música na biblioteca.", theme))
        .child(
            div().mt(px(8.0)).child(
                pill_button("np-library", Some(Icon::Music), "Abrir biblioteca", true, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Page::Songs, cx))),
            ),
        )
        .into_any_element()
}

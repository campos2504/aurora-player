//! Barra de reprodução flutuante: faixa atual, controles, progresso e volume.

use gpui::{Context, Div, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px};

use super::metrics::BAR_H;
use super::theme::Theme;
use super::widgets::{TipExt, cover, fav_button, format_ms, glow, hslider, icon, icon_button, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::queue::Repeat;

/// Cor dos botões que ligam/desligam algo.
fn toggle_color(active: bool, theme: &Theme) -> Hsla {
    if active { theme.accent } else { theme.text_muted }
}

impl Aurora {
    pub fn render_player_bar(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let center = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .max_w(px(640.0))
            .gap(px(4.0))
            .child(self.bar_controls(theme, cx))
            .child(self.bar_progress(theme, cx));
        div().flex_none().px(px(14.0)).pb(px(14.0)).pt(px(4.0)).child(
            div()
                .id("player-bar")
                .h(px(BAR_H))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(20.0))
                .px(px(16.0))
                .rounded(px(22.0))
                .bg(gpui::hsla(0.0, 0.0, 1.0, 0.07))
                .border_1()
                .border_color(theme.border_strong)
                .shadow(soft_shadow())
                .child(self.bar_now_playing(theme, cx))
                .child(center)
                .child(self.bar_actions(theme, cx)),
        )
    }

    /// Esquerda: capa, título, artista (e o aparelho, se transmitindo) e favoritar.
    fn bar_now_playing(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let track = self.current_track();
        let playing = self.is_playing();
        let idx = self.playback.now.as_ref().map(|n| n.track);
        let fav = idx.is_some_and(|i| self.is_favorite(i));
        div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .w(px(300.0))
            .flex_none()
            .min_w_0()
            .child(
                div()
                    .id("bar-cover")
                    .cursor_pointer()
                    .rounded(px(10.0))
                    .shadow(glow(theme.accent_alpha(if playing { 0.35 } else { 0.0 }), 20.0, 0.0))
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Page::NowPlaying, cx)))
                    .child(cover(track.and_then(|t| t.cover.as_ref()), 58.0, 10.0, theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.0))
                            .child(track.map_or("Nada tocando".to_string(), |t| t.title.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(track.map_or("Aurora".to_string(), |t| t.display_artist().to_string())),
                    )
                    .when_some(self.cast_label(), |el, label| {
                        el.child(div().truncate().text_size(px(11.0)).text_color(theme.accent).child(label))
                    }),
            )
            .when_some(idx, |el, i| {
                el.child(fav_button("bar-fav", fav, 16.0, theme).on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_favorite(i);
                    cx.notify()
                })))
            })
    }

    /// Centro, em cima: aleatório, anterior, tocar/pausar, próxima e repetir.
    fn bar_controls(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let playing = self.is_playing();
        let repeat_icon = if self.playback.queue.repeat == Repeat::One { Icon::RepeatOne } else { Icon::Repeat };
        // Botão com um pontinho embaixo quando ligado.
        let with_dot = |button: gpui::Stateful<Div>, active: bool| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .child(button)
                .child(div().size(px(4.0)).rounded_full().mt(px(-6.0)).when(active, |el| el.bg(theme.accent)))
        };
        let shuffle =
            icon_button("shuffle", Icon::Shuffle, 16.0, toggle_color(self.playback.queue.shuffle, theme), theme)
                .tip("Aleatório")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_shuffle();
                    cx.notify()
                }));
        let repeat = icon_button(
            "repeat",
            repeat_icon,
            16.0,
            toggle_color(self.playback.queue.repeat != Repeat::Off, theme),
            theme,
        )
        .tip(match self.playback.queue.repeat {
            Repeat::Off => "Repetir: desligado",
            Repeat::All => "Repetir: tudo",
            Repeat::One => "Repetir: esta faixa",
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.cycle_repeat();
            cx.notify()
        }));
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(with_dot(shuffle, self.playback.queue.shuffle))
            .child(
                icon_button("prev", Icon::SkipBack, 18.0, theme.text, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.previous(cx))),
            )
            .child(
                div()
                    .id("play")
                    .size(px(46.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(gpui::white())
                    .shadow(glow(theme.accent_alpha(if playing { 0.55 } else { 0.25 }), 22.0, 1.0))
                    .hover(|s| s.bg(gpui::hsla(0.0, 0.0, 0.92, 1.0)))
                    .active(|s| s.bg(gpui::hsla(0.0, 0.0, 0.85, 1.0)))
                    .child(icon(if playing { Icon::Pause } else { Icon::Play }, 20.0, theme.on_accent))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                icon_button("next", Icon::SkipForward, 18.0, theme.text, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
            )
            .child(with_dot(repeat, self.playback.queue.repeat != Repeat::Off))
    }

    /// Centro, embaixo: tempo decorrido, barra de progresso arrastável e duração.
    fn bar_progress(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let pos = self.position_ms();
        let duration = self.current_track().map_or(0, |t| t.duration_ms);
        let fraction = self.seek_preview.unwrap_or(if duration > 0 { pos as f32 / duration as f32 } else { 0.0 });
        let shown_pos = self.seek_preview.map_or(pos, |f| (f * duration as f32) as u64);
        let hovered = self.hover_bar || self.drag == Some(Drag::Seek);
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .w_full()
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(div().w(px(44.0)).flex().justify_end().child(format_ms(shown_pos)))
            .child(
                div()
                    .id("seek")
                    .flex_1()
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        this.hover_bar = *h;
                        cx.notify()
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            if this.playback.output.is_loaded() {
                                this.begin_drag(Drag::Seek, ev.position, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(hslider(fraction, if hovered { 5.0 } else { 4.0 }, hovered, theme, &self.seek_slot)),
            )
            .child(div().w(px(44.0)).child(format_ms(duration)))
    }

    /// Direita: telas, transmitir, equalizador, velocidade, timer, mudo e volume.
    fn bar_actions(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let on = |active: bool| toggle_color(active, theme);
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.0))
            .w(px(300.0))
            .flex_none()
            .child(
                icon_button("btn-now", Icon::Expand, 15.0, on(self.browse.page == Page::NowPlaying), theme)
                    .tip("Tocando agora · letra e visualizador")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_page(Page::NowPlaying, cx))),
            )
            .child(
                icon_button("btn-queue", Icon::Queue, 16.0, on(self.browse.page == Page::Queue), theme)
                    .tip("Fila")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_page(Page::Queue, cx))),
            )
            .child(
                icon_button(
                    "btn-cast",
                    Icon::Cast,
                    16.0,
                    on(self.is_casting() || self.overlays.popover == Some(Popover::Cast)),
                    theme,
                )
                .tip("Transmitir")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_cast_menu();
                    cx.notify()
                })),
            )
            .child(
                icon_button(
                    "btn-eq",
                    Icon::Sliders,
                    16.0,
                    on(self.eq.enabled() || self.overlays.popover == Some(Popover::Equalizer)),
                    theme,
                )
                .tip("Equalizador")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_popover(Popover::Equalizer);
                    cx.notify()
                })),
            )
            .child(self.speed_button(theme, cx))
            .child(
                icon_button("btn-sleep", Icon::Moon, 15.0, on(self.playback.sleep.is_some()), theme)
                    .tip("Timer de sono")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(Popover::Sleep);
                        cx.notify()
                    })),
            )
            .children(self.bar_volume(theme, cx))
    }

    /// Velocidade: ícone, ou o valor em destaque quando diferente de 1×.
    fn speed_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let speed_label = if (self.st.speed - 1.0).abs() < 0.01 || self.st.bit_perfect {
            None
        } else {
            Some(format!("{:.2}×", self.st.speed))
        };
        div()
            .id("btn-speed")
            .flex()
            .items_center()
            .justify_center()
            .h(px(32.0))
            .min_w(px(32.0))
            .px(px(6.0))
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(theme.glass_hover))
            .tip("Velocidade")
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_popover(Popover::Speed);
                cx.notify()
            }))
            .child(match speed_label {
                Some(l) => div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.accent)
                    .child(l)
                    .into_any_element(),
                None => icon(Icon::Gauge, 16.0, theme.text_muted).into_any_element(),
            })
    }

    /// Botão de mudo e slider de volume (clique direito em ambos: saída de áudio).
    fn bar_volume(&self, theme: &Theme, cx: &mut Context<Self>) -> [gpui::AnyElement; 2] {
        let volume = if self.st.muted { 0.0 } else { self.st.volume };
        let volume = self.cast_volume().unwrap_or(volume);
        // Bit-perfect: o ganho digital fica fixo em 100% (o volume é ajustado no DAC).
        let fixed_volume = self.st.bit_perfect && !self.is_casting();
        let volume = if fixed_volume && volume > 0.0 { 1.0 } else { volume };
        let vol_icon = if volume == 0.0 {
            Icon::VolumeX
        } else if volume < 0.5 {
            Icon::Volume1
        } else {
            Icon::Volume2
        };
        let mute = icon_button(
            "btn-mute",
            vol_icon,
            16.0,
            toggle_color(self.overlays.popover == Some(Popover::Output), theme),
            theme,
        )
        .tip("Mudo · clique direito: saída de áudio")
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_mute();
            cx.notify()
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(Self::on_output_menu_click));
        let slider = div()
            .id("volume")
            .w(px(96.0))
            .when(fixed_volume, |el| el.opacity(0.45))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if fixed_volume {
                        this.notify_toast("Modo bit-perfect: ajuste o volume no DAC ou amplificador");
                    } else {
                        this.begin_drag(Drag::Volume, ev.position, cx);
                    }
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_output_menu_click))
            .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                if fixed_volume {
                    return;
                }
                let dy = ev.delta.pixel_delta(px(20.0)).y / px(1.0);
                this.set_volume(this.cast_volume().unwrap_or(this.st.volume) + dy * 0.002);
                cx.notify()
            }))
            .child(hslider(volume, 4.0, self.drag == Some(Drag::Volume), theme, &self.volume_slot));
        [mute.into_any_element(), slider.into_any_element()]
    }

    /// Clique direito no volume: menu de saída de áudio.
    fn on_output_menu_click(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.open_output_menu(cx);
        cx.stop_propagation();
        cx.notify()
    }

    /// Botões "Tocando agora" e "Fila" da barra: abrem a página ou voltam se ela já está aberta.
    fn toggle_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.browse.page == page { self.go_back(cx) } else { self.navigate(page, cx) }
    }

    pub fn toggle_popover(&mut self, p: Popover) {
        self.overlays.popover = if self.overlays.popover == Some(p) { None } else { Some(p) };
        self.overlays.menu = None;
    }
}

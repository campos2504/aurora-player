//! Barra de reprodução flutuante: faixa atual, controles, progresso e volume.

use gpui::{Context, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px};

use super::theme::Theme;
use super::widgets::{TipExt, cover, format_ms, glow, hslider, icon, icon_button, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::queue::Repeat;

pub const BAR_H: f32 = 92.0;

impl Aurora {
    pub fn render_player_bar(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let track = self.current_track().cloned();
        let playing = self.is_playing();
        let pos = self.position_ms();
        let duration = track.as_ref().map_or(0, |t| t.duration_ms);
        let fraction = self.seek_preview.unwrap_or(if duration > 0 { pos as f32 / duration as f32 } else { 0.0 });
        let shown_pos = self.seek_preview.map_or(pos, |f| (f * duration as f32) as u64);
        let idx = self.now.as_ref().map(|n| n.track);
        let fav = idx.is_some_and(|i| self.is_favorite(i));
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
        let on = |active: bool| if active { theme.accent } else { theme.text_muted };

        // ── esquerda: faixa atual
        let left = div()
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
                    .child(cover(track.as_ref().and_then(|t| t.cover.as_ref()), 58.0, 10.0, theme)),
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
                            .child(track.as_ref().map_or("Nada tocando".to_string(), |t| t.title.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(track.as_ref().map_or("Aurora".to_string(), |t| t.display_artist().to_string())),
                    )
                    .when_some(self.cast_label(), |el, label| {
                        el.child(div().truncate().text_size(px(11.0)).text_color(theme.accent).child(label))
                    }),
            )
            .when_some(idx, |el, i| {
                el.child(
                    icon_button(
                        "bar-fav",
                        if fav { Icon::HeartFill } else { Icon::Heart },
                        16.0,
                        if fav { theme.accent } else { theme.text_muted },
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_favorite(i);
                        cx.notify()
                    })),
                )
            });

        // ── centro: controles + progresso
        let repeat_icon = if self.queue.repeat == Repeat::One { Icon::RepeatOne } else { Icon::Repeat };
        let dot = |active: bool| div().size(px(4.0)).rounded_full().mt(px(-6.0)).when(active, |el| el.bg(theme.accent));
        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        icon_button("shuffle", Icon::Shuffle, 16.0, on(self.queue.shuffle), theme)
                            .tip("Aleatório")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_shuffle();
                                cx.notify()
                            })),
                    )
                    .child(dot(self.queue.shuffle)),
            )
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
                    .child(icon(if playing { Icon::Pause } else { Icon::Play }, 20.0, gpui::hsla(0.0, 0.0, 0.06, 1.0)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                icon_button("next", Icon::SkipForward, 18.0, theme.text, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        icon_button("repeat", repeat_icon, 16.0, on(self.queue.repeat != Repeat::Off), theme)
                            .tip(match self.queue.repeat {
                                Repeat::Off => "Repetir: desligado",
                                Repeat::All => "Repetir: tudo",
                                Repeat::One => "Repetir: esta faixa",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_repeat();
                                cx.notify()
                            })),
                    )
                    .child(dot(self.queue.repeat != Repeat::Off)),
            );

        let hovered = self.hover_bar || self.drag == Some(Drag::Seek);
        let progress = div()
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
                            if this.engine.is_loaded() {
                                this.begin_drag(Drag::Seek, ev.position, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(hslider(fraction, if hovered { 5.0 } else { 4.0 }, hovered, theme, &self.seek_slot)),
            )
            .child(div().w(px(44.0)).child(format_ms(duration)));

        let center =
            div().flex().flex_col().flex_1().min_w_0().max_w(px(640.0)).gap(px(4.0)).child(controls).child(progress);

        // ── direita: ações e volume
        let speed_label = if (self.st.speed - 1.0).abs() < 0.01 || self.st.bit_perfect {
            None
        } else {
            Some(format!("{:.2}×", self.st.speed))
        };
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.0))
            .w(px(300.0))
            .flex_none()
            .child(
                icon_button("btn-now", Icon::Expand, 15.0, on(self.page == Page::NowPlaying), theme)
                    .tip("Tocando agora · letra e visualizador")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.page == Page::NowPlaying {
                            this.go_back(cx)
                        } else {
                            this.navigate(Page::NowPlaying, cx)
                        }
                    })),
            )
            .child(
                icon_button("btn-queue", Icon::Queue, 16.0, on(self.page == Page::Queue), theme).tip("Fila").on_click(
                    cx.listener(|this, _, _, cx| {
                        if this.page == Page::Queue { this.go_back(cx) } else { this.navigate(Page::Queue, cx) }
                    }),
                ),
            )
            .child(
                icon_button("btn-cast", Icon::Cast, 16.0, on(self.is_casting() || self.popover == Some(Popover::Cast)), theme)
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
                    on(self.st.eq_enabled || self.popover == Some(Popover::Equalizer)),
                    theme,
                )
                .tip("Equalizador")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_popover(Popover::Equalizer);
                    cx.notify()
                })),
            )
            .child(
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
                    }),
            )
            .child(
                icon_button("btn-sleep", Icon::Moon, 15.0, on(self.sleep.is_some()), theme)
                    .tip("Timer de sono")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(Popover::Sleep);
                        cx.notify()
                    })),
            )
            .child(
                icon_button("btn-mute", vol_icon, 16.0, on(self.popover == Some(Popover::Output)), theme)
                    .tip("Mudo · clique direito: saída de áudio")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_mute();
                        cx.notify()
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.open_output_menu(cx);
                            cx.stop_propagation();
                            cx.notify()
                        }),
                    ),
            )
            .child(
                div()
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
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.open_output_menu(cx);
                            cx.stop_propagation();
                            cx.notify()
                        }),
                    )
                    .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                        if fixed_volume {
                            return;
                        }
                        let dy = ev.delta.pixel_delta(px(20.0)).y / px(1.0);
                        this.set_volume(this.cast_volume().unwrap_or(this.st.volume) + dy * 0.002);
                        cx.notify()
                    }))
                    .child(hslider(volume, 4.0, self.drag == Some(Drag::Volume), theme, &self.volume_slot)),
            );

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
                .child(left)
                .child(center)
                .child(right),
        )
    }

    pub fn toggle_popover(&mut self, p: Popover) {
        self.popover = if self.popover == Some(p) { None } else { Some(p) };
        self.menu = None;
    }
}

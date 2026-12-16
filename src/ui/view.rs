//! Estrutura da janela: fundo com brilho, barra lateral, cabeçalho e camadas sobrepostas.

use gpui::{
    AnyElement, Context, DispatchPhase, ExternalPaths, Focusable, FontWeight, MouseButton, MouseMoveEvent,
    MouseUpEvent, Render, Window, WindowControlArea, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};

use super::input::InputStyle;
use super::theme::Theme;
use super::widgets::{drag_region, icon, icon_button};
use super::*;
use crate::assets::Icon;

/// Capas mantidas decodificadas na memória (miniaturas ≈ 64–800 KB cada).
const COVER_CACHE_ITEMS: usize = 320;

impl Render for Aurora {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_rows();
        self.browse.drag_payload = if self.browse.selection.is_empty() {
            None
        } else {
            let (rows, tracks) = self.selected_rows_tracks();
            Some((rows.into(), tracks.into()))
        };
        let theme = self.theme();
        let title = match self.current_track() {
            Some(t) => format!("{} — {}", t.title, t.display_artist()),
            None => "Aurora".to_string(),
        };
        if title != self.window_title {
            window.set_window_title(&title);
            self.window_title = title;
        }

        div()
            .id("aurora-root")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(".SystemUIFont")
            .text_color(theme.text)
            .text_size(px(14.0))
            .bg(theme.base)
            .map(|root| self.with_playback_actions(root, cx))
            .map(|root| self.with_app_actions(root, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.overlays.modal.is_none() && this.tags.editor.is_none() {
                        window.focus(&this.focus, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                this.add_paths(paths, cx);
            }))
            .child(self.render_backdrop(&theme))
            .child(
                // Todas as capas da janela passam por um cache com limite (LRU).
                gpui::image_cache(super::image_lru::lru_images("covers", COVER_CACHE_ITEMS)).size_full().child(
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(
                            div().flex().flex_1().min_h_0().child(self.render_sidebar(&theme, window, cx)).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.render_header(&theme, window, cx))
                                    .child(div().flex_1().min_h_0().child(self.render_page(&theme, window, cx))),
                            ),
                        )
                        .child(self.render_player_bar(&theme, window, cx)),
                ),
            )
            .children(self.render_overlays(&theme, window, cx))
            .child(self.render_drag_tracker(cx))
    }
}

impl Aurora {
    /// Brilhos coloridos atrás do vidro, na cor da capa atual.
    fn render_backdrop(&self, theme: &Theme) -> impl IntoElement {
        let glow = |size: f32, a: f32| {
            div().absolute().size(px(size)).rounded_full().shadow(super::widgets::glow(
                theme.accent_alpha(a),
                size * 0.8,
                size * 0.1,
            ))
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(linear_gradient(
                155.0,
                linear_color_stop(theme.accent_deep(0.55), 0.0),
                linear_color_stop(gpui::hsla(0.0, 0.0, 0.0, 0.0), 0.65),
            ))
            .child(glow(420.0, 0.10).top(px(-220.0)).left(px(120.0)))
            .child(glow(360.0, 0.07).bottom(px(-200.0)).right(px(-60.0)))
    }

    fn render_header(&mut self, theme: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_back = !self.browse.history.is_empty();
        let windows = cfg!(target_os = "windows");
        let badge = |ic: Icon, color: Hsla, bg: Hsla| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .h(px(26.0))
                .rounded_full()
                .bg(bg)
                .text_size(px(11.0))
                .text_color(color)
                .child(icon(ic, 12.0, color))
        };
        div()
            .h(px(52.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.0))
            .pl(px(16.0))
            .child(
                icon_button(
                    "back",
                    Icon::ChevronLeft,
                    18.0,
                    if can_back { theme.text } else { theme.text_faint },
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(drag_region().flex_1().h_full())
            .when(self.eq.enabled(), |el| {
                el.child(
                    badge(Icon::Sliders, theme.accent, theme.accent_alpha(0.16))
                        .id("eq-badge")
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child(format!("EQ · {}", self.eq.preset().name()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlays.popover = Some(Popover::Equalizer);
                            cx.notify()
                        })),
                )
            })
            .when_some(self.playback.sleep, |el, sleep| {
                let label = match sleep {
                    SleepTimer::EndOfTrack => "Fim da faixa".to_string(),
                    SleepTimer::At(at) => {
                        let left = at.saturating_duration_since(std::time::Instant::now()).as_secs();
                        format!("{}:{:02}", left / 60, left % 60)
                    }
                };
                el.child(badge(Icon::Moon, theme.text_muted, theme.glass_strong).child(label))
            })
            .child(div().w(px(if windows { 8.0 } else { 16.0 })))
            .when(windows, |el| el.child(window_controls(theme)))
    }

    /// Acompanha o arraste dos sliders mesmo quando o cursor sai do elemento.
    fn render_drag_tracker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let dragging = self.drag.is_some();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = e.update(cx, |this, cx| {
                            this.drag_to(ev.position);
                            cx.notify();
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = e.update(cx, |this, cx| {
                            this.end_drag();
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub fn begin_drag(&mut self, drag: Drag, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.drag = Some(drag);
        self.drag_to(pos);
        cx.notify();
    }

    fn drag_to(&mut self, pos: gpui::Point<gpui::Pixels>) {
        let Some(drag) = self.drag else { return };
        let hfrac = |slot: &super::widgets::BoundsSlot| {
            let b = slot.get();
            if b.size.width <= px(0.0) { 0.0 } else { ((pos.x - b.origin.x) / b.size.width).clamp(0.0, 1.0) }
        };
        let vfrac = |slot: &super::widgets::BoundsSlot| {
            let b = slot.get();
            if b.size.height <= px(0.0) { 0.5 } else { (1.0 - (pos.y - b.origin.y) / b.size.height).clamp(0.0, 1.0) }
        };
        let eq_db = |f: f32| (f * 2.0 - 1.0) * crate::dsp::EQ_MAX_DB;
        match drag {
            Drag::Seek => self.seek_preview = Some(hfrac(&self.seek_slot)),
            Drag::Volume => {
                let v = hfrac(&self.volume_slot);
                self.set_volume(v);
            }
            Drag::EqBand(i) => {
                let f = vfrac(&self.eq_slots[i]);
                self.set_eq_gain(i, eq_db(f));
            }
            Drag::Preamp => {
                let f = vfrac(&self.preamp_slot);
                self.set_preamp(eq_db(f));
            }
        }
    }

    fn end_drag(&mut self) {
        if self.drag == Some(Drag::Seek)
            && let Some(f) = self.seek_preview.take()
        {
            self.seek_to_fraction(f);
        }
        self.drag = None;
        self.seek_preview = None;
    }

    pub fn open_modal(&mut self, kind: ModalKind, window: &mut Window, cx: &mut Context<Self>) {
        let (placeholder, text) = match &kind {
            ModalKind::NewPlaylist { .. } => ("Nome da playlist", String::new()),
            ModalKind::RenamePlaylist(i) => {
                ("Novo nome", self.st.playlists.get(*i).map(|p| p.name.clone()).unwrap_or_default())
            }
            ModalKind::DeletePlaylist(_) => ("", String::new()),
        };
        let style = InputStyle::from_theme(&self.theme());
        let input = cx.new(|cx| TextInput::new(placeholder, style, cx));
        input.update(cx, |input, cx| input.set_text(text, window, cx));
        // A confirmação de exclusão não tem campo: o foco fica na raiz (Esc fecha pelo `Back`).
        if !matches!(kind, ModalKind::DeletePlaylist(_)) {
            window.focus(&input.focus_handle(cx), cx);
        }
        let sub = cx.subscribe_in(&input, window, Self::on_modal_event);
        self.overlays.menu = None;
        self.overlays.popover = None;
        self.overlays.modal = Some(Modal { kind, input, _sub: sub });
        cx.notify();
    }
}

fn window_controls(theme: &Theme) -> AnyElement {
    let button = |id: &'static str, ic: Icon, area: WindowControlArea, danger: bool| {
        let hover = if danger { gpui::hsla(0.0, 0.75, 0.5, 1.0) } else { theme.glass_hover };
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.0))
            .h_full()
            .hover(move |s| s.bg(hover))
            .window_control_area(area)
            .child(icon(ic, 14.0, theme.text_muted))
    };
    div()
        .flex()
        .h_full()
        .child(button("win-min", Icon::Minus, WindowControlArea::Min, false))
        .child(button("win-max", Icon::Square, WindowControlArea::Max, false))
        .child(button("win-close", Icon::X, WindowControlArea::Close, true))
        .into_any_element()
}

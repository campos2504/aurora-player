//! Camadas sobrepostas: equalizador, popovers, menu de contexto, diálogos e avisos.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, SharedString, Window, anchored,
    deferred, div, point, prelude::*, px,
};

use super::input;
use super::player_bar::BAR_H;
use super::theme::Theme;
use super::view::caret;
use super::widgets::{bounds_probe, glow, icon, pill_button, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::dsp::{EQ_LABELS, EQ_MAX_DB, EQ_PRESETS};

const SPEEDS: &[f32] = &[0.5, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

impl Aurora {
    pub fn render_overlays(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut layers = Vec::new();
        if let Some(p) = self.popover {
            layers.push(self.backdrop("popover-backdrop", false, cx));
            layers.push(match p {
                Popover::Equalizer => self.render_equalizer(theme, cx),
                Popover::Speed => self.render_speed(theme, cx),
                Popover::Sleep => self.render_sleep(theme, cx),
            });
        }
        if self.menu.is_some() {
            layers.push(self.backdrop("menu-backdrop", false, cx));
            layers.push(self.render_menu(theme, cx));
        }
        if self.modal.is_some() {
            layers.push(self.backdrop("modal-backdrop", true, cx));
            layers.push(self.render_modal(theme, window, cx));
        }
        if self.selection.len() > 1 && self.list_len().is_some() {
            layers.push(self.render_selection_pill(theme, cx));
        }
        if let Some((msg, at)) = &self.toast {
            let age = at.elapsed().as_secs_f32();
            let opacity = if age > 3.5 { ((4.0 - age) / 0.5).clamp(0.0, 1.0) } else { (age / 0.15).min(1.0) };
            layers.push(
                div()
                    .absolute()
                    .bottom(px(BAR_H + 34.0))
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .opacity(opacity)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .max_w(px(560.0))
                            .px(px(18.0))
                            .py(px(10.0))
                            .rounded_full()
                            .bg(theme.menu)
                            .border_1()
                            .border_color(theme.border_strong)
                            .shadow(soft_shadow())
                            .text_size(px(13.0))
                            .child(icon(Icon::Info, 15.0, theme.accent))
                            .child(div().truncate().child(msg.clone())),
                    )
                    .into_any_element(),
            );
        }
        layers
    }

    /// Contador flutuante da seleção múltipla, com botão para limpá-la.
    fn render_selection_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use super::widgets::TipExt;
        div()
            .absolute()
            .bottom(px(BAR_H + 20.0))
            .right(px(24.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .h(px(34.0))
            .rounded_full()
            .bg(theme.menu)
            .border_1()
            .border_color(theme.accent_alpha(0.45))
            .shadow(soft_shadow())
            .occlude()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().size(px(8.0)).rounded_full().bg(theme.accent))
            .child(format!("{} selecionadas", self.selection.len()))
            .child(
                TipExt::tip(
                    super::widgets::icon_button("sel-clear", Icon::X, 12.0, theme.text_muted, theme).size(px(24.0)),
                    "Limpar seleção",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selection.clear();
                    cx.notify()
                })),
            )
            .into_any_element()
    }

    fn backdrop(&self, id: &'static str, dim: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(id)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .when(dim, |el| el.bg(gpui::hsla(0.0, 0.0, 0.0, 0.45)))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.menu = None;
                    this.popover = None;
                    if this.modal.take().is_some() {
                        window.focus(&this.focus, cx);
                    }
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.popover = None;
                    cx.notify()
                }),
            )
            .into_any_element()
    }

    fn panel(&self, theme: &Theme) -> gpui::Div {
        div()
            .absolute()
            .bottom(px(BAR_H + 26.0))
            .rounded(px(20.0))
            .bg(theme.menu)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(soft_shadow())
            .occlude()
    }

    // ───────────────────────────── equalizador ─────────────────────────────

    fn render_equalizer(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.st.eq_enabled;
        let mut presets = div().flex().flex_wrap().gap(px(6.0));
        for (name, _) in EQ_PRESETS {
            let active = self.st.eq_preset == *name;
            presets = presets.child(
                div()
                    .id(SharedString::from(format!("preset-{name}")))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .when(active, |el| {
                        el.bg(theme.accent)
                            .text_color(gpui::hsla(0.0, 0.0, 0.06, 1.0))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |el| {
                        el.bg(theme.glass_strong).text_color(theme.text_muted).hover(|s| s.bg(theme.glass_active))
                    })
                    .child(*name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_preset(name);
                        cx.notify()
                    })),
            );
        }

        let mut bands = div().flex().items_end().gap(px(6.0)).h(px(190.0));
        bands = bands.child(self.eq_slider("preamp", "PRÉ", self.st.eq_preamp, Drag::Preamp, enabled, theme, cx));
        bands = bands.child(div().w(px(1.0)).h(px(150.0)).mb(px(26.0)).mx(px(4.0)).bg(theme.border));
        for (i, label) in EQ_LABELS.iter().enumerate() {
            bands = bands.child(self.eq_slider(
                SharedString::from(format!("band-{i}")),
                label,
                self.st.eq_gains[i],
                Drag::EqBand(i),
                enabled,
                theme,
                cx,
            ));
        }

        self.panel(theme)
            .id("eq-panel")
            .right(px(14.0))
            .w(px(560.0))
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(Icon::Sliders, 18.0, theme.accent))
                    .child(div().flex_1().text_size(px(16.0)).font_weight(FontWeight::BOLD).child("Equalizador"))
                    .child(pill_button("eq-reset", Some(Icon::Refresh), "Zerar", false, theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.apply_preset("Flat");
                            this.set_preamp(0.0);
                            cx.notify()
                        },
                    )))
                    .child(
                        div()
                            .id("eq-toggle")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let on = !this.st.eq_enabled;
                                this.set_eq_enabled(on);
                                cx.notify()
                            }))
                            .child(super::pages::switch(enabled, theme)),
                    ),
            )
            .child(presets)
            .child(bands)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn eq_slider(
        &self,
        id: impl Into<SharedString>,
        label: &str,
        db: f32,
        drag: Drag,
        enabled: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let slot = match drag {
            Drag::EqBand(i) => self.eq_slots[i].clone(),
            _ => self.preamp_slot.clone(),
        };
        let f = (db / EQ_MAX_DB + 1.0) / 2.0;
        let color = if enabled { theme.accent } else { theme.text_faint };
        let center = 0.5f32;
        let (top, bottom) = if f >= center { (1.0 - f, center) } else { (center, f) };
        let active = self.drag == Some(drag);
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(if active { theme.text } else { theme.text_faint })
                    .child(if db == 0.0 { "0".to_string() } else { format!("{db:+.1}") }),
            )
            .child(
                div()
                    .id(gpui::ElementId::Name(id.into()))
                    .relative()
                    .w(px(28.0))
                    .h(px(132.0))
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if ev.click_count >= 2 {
                                match drag {
                                    Drag::EqBand(i) => this.set_eq_gain(i, 0.0),
                                    _ => this.set_preamp(0.0),
                                }
                                cx.notify();
                            } else {
                                this.begin_drag(drag, ev.position, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(bounds_probe(&slot))
                    .child(div().w(px(4.0)).h_full().rounded_full().bg(theme.glass_active))
                    .child(div().absolute().top(px(65.5)).w(px(12.0)).h(px(1.0)).bg(theme.border_strong))
                    .child(
                        div()
                            .absolute()
                            .top(gpui::relative(top))
                            .bottom(gpui::relative(bottom))
                            .w(px(4.0))
                            .rounded_full()
                            .bg(color),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(gpui::relative(1.0 - f))
                            .mt(px(-7.0))
                            .size(px(14.0))
                            .rounded_full()
                            .bg(gpui::white())
                            .when(enabled, |el| el.shadow(glow(theme.accent_alpha(0.6), 10.0, 0.0))),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(label.to_string()),
            )
    }

    // ───────────────────────────── velocidade e timer ─────────────────────────────

    fn render_speed(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut list =
            self.panel(theme).id("speed-panel").right(px(150.0)).w(px(180.0)).p(px(8.0)).flex().flex_col().gap(px(2.0));
        list = list.child(menu_heading("Velocidade", theme));
        for &s in SPEEDS {
            let active = (self.st.speed - s).abs() < 0.01;
            list = list.child(
                menu_item(SharedString::from(format!("speed-{s}")), None, format!("{s:.2}×"), active, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.set_speed(s);
                        this.popover = None;
                        cx.notify()
                    }),
                ),
            );
        }
        list.into_any_element()
    }

    fn render_sleep(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(&str, Option<SleepTimer>, u64); 7] = [
            ("Desligado", None, 0),
            ("15 minutos", None, 15),
            ("30 minutos", None, 30),
            ("45 minutos", None, 45),
            ("1 hora", None, 60),
            ("2 horas", None, 120),
            ("Ao fim da faixa", Some(SleepTimer::EndOfTrack), 0),
        ];
        let mut list =
            self.panel(theme).id("sleep-panel").right(px(110.0)).w(px(200.0)).p(px(8.0)).flex().flex_col().gap(px(2.0));
        list = list.child(menu_heading("Timer de sono", theme));
        for (i, (label, special, mins)) in options.into_iter().enumerate() {
            let active = match (self.sleep, special, mins) {
                (None, None, 0) => true,
                (Some(SleepTimer::EndOfTrack), Some(SleepTimer::EndOfTrack), _) => true,
                _ => false,
            };
            list = list.child(menu_item(("sleep", i), Some(Icon::Moon), label.to_string(), active, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.sleep = match (special, mins) {
                        (Some(s), _) => Some(s),
                        (None, 0) => None,
                        (None, m) => Some(SleepTimer::At(Instant::now() + Duration::from_secs(m * 60))),
                    };
                    if let Some(s) = this.sleep {
                        this.notify_toast(match s {
                            SleepTimer::EndOfTrack => "A reprodução para ao fim desta faixa".to_string(),
                            SleepTimer::At(_) => format!("A reprodução pausa em {mins} minutos"),
                        });
                    }
                    this.popover = None;
                    cx.notify()
                }),
            ));
        }
        list.into_any_element()
    }

    // ───────────────────────────── menu de contexto ─────────────────────────────

    fn render_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = &self.menu else { return div().into_any_element() };
        let tracks = menu.tracks.clone();
        let rows = menu.rows.clone();
        let origin = menu.origin;
        let position = menu.position;
        let show_playlists = menu.show_playlists;
        let first = tracks.first().copied().unwrap_or(0);
        let single = tracks.len() == 1;
        // Favoritar em lote: se todas já são favoritas, desfavorita todas.
        let fav = !tracks.is_empty() && tracks.iter().all(|&t| self.is_favorite(t));
        // Álbum, artista e pasta só fazem sentido para uma faixa.
        let album = single.then(|| self.library.albums.iter().position(|a| a.tracks.contains(&first))).flatten();
        let artist = single.then(|| self.library.artists.iter().position(|a| a.tracks.contains(&first))).flatten();
        let path = single.then(|| self.track(first).map(|t| t.path.clone())).flatten();

        let mut body = div()
            .id("ctx-menu")
            .w(px(250.0))
            .p(px(6.0))
            .rounded(px(14.0))
            .bg(theme.menu)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(soft_shadow())
            .flex()
            .flex_col()
            .gap(px(1.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if !single {
            body = body.child(
                div()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .pb(px(8.0))
                    .mb(px(4.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} faixas selecionadas", tracks.len())),
                    )
                    .child(div().truncate().text_size(px(11.0)).text_color(theme.text_muted).child(
                        super::widgets::format_long(
                            tracks.iter().filter_map(|&t| self.track(t)).map(|t| t.duration_ms).sum(),
                        ),
                    )),
            );
        } else if let Some(t) = self.track(first) {
            body = body.child(
                div()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .pb(px(8.0))
                    .mb(px(4.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div().truncate().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(t.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(t.display_artist().to_string()),
                    ),
            );
        }

        if show_playlists {
            body =
                body.child(menu_item("m-back", Some(Icon::ChevronLeft), "Voltar".to_string(), false, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Some(m) = &mut this.menu {
                            m.show_playlists = false;
                        }
                        cx.notify()
                    }),
                ));
            body = body.child(
                menu_item("m-newpl", Some(Icon::Plus), "Nova playlist…".to_string(), false, theme).on_click(
                    cx.listener({
                        let tracks = tracks.clone();
                        move |this, _, window, cx| {
                            this.open_modal(ModalKind::NewPlaylist { tracks: tracks.clone() }, window, cx)
                        }
                    }),
                ),
            );
            for (i, pl) in self.st.playlists.iter().enumerate() {
                let tracks = tracks.clone();
                body =
                    body.child(menu_item(("m-pl", i), Some(Icon::Playlist), pl.name.clone(), false, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.add_to_playlist(i, &tracks);
                            this.menu = None;
                            cx.notify()
                        }),
                    ));
            }
        } else {
            let close = |this: &mut Aurora, cx: &mut Context<Aurora>| {
                this.menu = None;
                cx.notify();
            };
            body = body
                .child(menu_item("m-play", Some(Icon::Play), "Tocar".to_string(), false, theme).on_click(cx.listener(
                    {
                        let tracks = tracks.clone();
                        let rows = rows.clone();
                        move |this, _, _, cx| {
                            match origin {
                                // Várias faixas viram a nova fila.
                                _ if tracks.len() > 1 => this.play_list(tracks.clone(), 0, cx),
                                MenuOrigin::Queue => {
                                    if let Some(i) = rows.first().and_then(|&row| this.queue.jump(row)) {
                                        this.start_track(i, Duration::ZERO, false, cx);
                                    }
                                }
                                _ => {
                                    let rows = this.rows.clone();
                                    let start = rows.iter().position(|&r| r == first).unwrap_or(0);
                                    if rows.is_empty() {
                                        this.play_list(vec![first], 0, cx)
                                    } else {
                                        this.play_list(rows, start, cx)
                                    }
                                }
                            }
                            close(this, cx)
                        }
                    },
                )))
                .child(
                    menu_item("m-next", Some(Icon::ListStart), "Tocar em seguida".to_string(), false, theme).on_click(
                        cx.listener({
                            let tracks = tracks.clone();
                            move |this, _, _, cx| {
                                this.add_to_queue(tracks.clone(), true);
                                close(this, cx)
                            }
                        }),
                    ),
                )
                .child(
                    menu_item("m-queue", Some(Icon::ListPlus), "Adicionar à fila".to_string(), false, theme).on_click(
                        cx.listener({
                            let tracks = tracks.clone();
                            move |this, _, _, cx| {
                                this.add_to_queue(tracks.clone(), false);
                                close(this, cx)
                            }
                        }),
                    ),
                )
                .child(
                    menu_item("m-addpl", Some(Icon::Playlist), "Adicionar à playlist".to_string(), false, theme)
                        .child(div().flex_1())
                        .child(icon(Icon::ChevronRight, 13.0, theme.text_faint))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(m) = &mut this.menu {
                                m.show_playlists = true;
                            }
                            cx.notify()
                        })),
                )
                .child(
                    menu_item(
                        "m-fav",
                        Some(if fav { Icon::HeartFill } else { Icon::Heart }),
                        match (fav, single) {
                            (true, true) => "Remover dos favoritos",
                            (false, true) => "Favoritar",
                            (true, false) => "Remover todas dos favoritos",
                            (false, false) => "Favoritar todas",
                        }
                        .to_string(),
                        false,
                        theme,
                    )
                    .on_click(cx.listener({
                        let tracks = tracks.clone();
                        move |this, _, _, cx| {
                            this.toggle_favorites(&tracks);
                            close(this, cx)
                        }
                    })),
                )
                .when(single, |el| el.child(separator(theme)))
                .when_some(album, |el, a| {
                    el.child(
                        menu_item("m-album", Some(Icon::Disc), "Ir para o álbum".to_string(), false, theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.navigate(Page::Album(a), cx)
                            }),
                        ),
                    )
                })
                .when_some(artist, |el, a| {
                    el.child(
                        menu_item("m-artist", Some(Icon::User), "Ir para o artista".to_string(), false, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.navigate(Page::Artist(a), cx)
                            })),
                    )
                })
                .when_some(path, |el, p| {
                    let label = if cfg!(target_os = "macos") {
                        "Mostrar no Finder"
                    } else if cfg!(target_os = "windows") {
                        "Mostrar no Explorer"
                    } else {
                        "Abrir pasta"
                    };
                    el.child(menu_item("m-reveal", Some(Icon::Folder), label.to_string(), false, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.reveal_path(&p);
                            close(this, cx)
                        }),
                    ))
                });

            match origin {
                MenuOrigin::Playlist { playlist } => {
                    body = body.child(separator(theme));
                    if single {
                        body = body
                            .child(
                                menu_item("m-up", Some(Icon::ArrowUp), "Mover para cima".to_string(), false, theme)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_in_playlist(playlist, first, -1);
                                        close(this, cx)
                                    })),
                            )
                            .child(
                                menu_item(
                                    "m-down",
                                    Some(Icon::ArrowDown),
                                    "Mover para baixo".to_string(),
                                    false,
                                    theme,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_in_playlist(playlist, first, 1);
                                    close(this, cx)
                                })),
                            );
                    }
                    body = body.child(danger_item("m-rm-pl", "Remover da playlist", theme).on_click(cx.listener({
                        let tracks = tracks.clone();
                        move |this, _, _, cx| {
                            this.remove_from_playlist_many(playlist, &tracks);
                            this.selection.clear();
                            close(this, cx)
                        }
                    })));
                }
                MenuOrigin::Queue => {
                    body = body.child(separator(theme)).child(
                        danger_item("m-rm-q", "Remover da fila", theme).on_click(cx.listener({
                            let rows = rows.clone();
                            move |this, _, _, cx| {
                                this.remove_queue_rows(&rows, cx);
                                close(this, cx)
                            }
                        })),
                    );
                }
                MenuOrigin::Library => {}
            }
        }

        deferred(
            anchored().position(position + point(px(2.0), px(2.0))).snap_to_window_with_margin(px(10.0)).child(body),
        )
        .with_priority(2)
        .into_any_element()
    }

    // ───────────────────────────── diálogos ─────────────────────────────

    fn render_modal(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.modal else { return div().into_any_element() };
        let (title, confirm, danger) = match &modal.kind {
            ModalKind::NewPlaylist { tracks } if !tracks.is_empty() => (
                format!("Nova playlist com {}", super::widgets::plural(tracks.len(), "faixa", "faixas")),
                "Criar",
                false,
            ),
            ModalKind::NewPlaylist { .. } => ("Nova playlist".to_string(), "Criar", false),
            ModalKind::RenamePlaylist(_) => ("Renomear playlist".to_string(), "Salvar", false),
            ModalKind::DeletePlaylist(i) => (
                format!("Excluir “{}”?", self.st.playlists.get(*i).map(|p| p.name.as_str()).unwrap_or("")),
                "Excluir",
                true,
            ),
        };
        let needs_input = !danger;
        let focused = modal.input.focus.is_focused(window);
        let text = modal.input.text.clone();
        let placeholder = modal.input.placeholder.clone();

        let field = div()
            .id("modal-input")
            .key_context(input::CONTEXT)
            .track_focus(&modal.input.focus)
            .flex()
            .items_center()
            .h(px(42.0))
            .px(px(14.0))
            .rounded(px(12.0))
            .bg(theme.glass_strong)
            .border_1()
            .border_color(if focused { theme.accent_alpha(0.7) } else { theme.border })
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(m) = &this.modal {
                    window.focus(&m.input.focus, cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control || ks.modifiers.platform {
                    return;
                }
                if let (Some(ch), Some(m)) = (&ks.key_char, &mut this.modal)
                    && m.input.insert(ch)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &input::Backspace, _, cx| {
                if let Some(m) = &mut this.modal {
                    m.input.backspace();
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &input::DeleteWord, _, cx| {
                if let Some(m) = &mut this.modal {
                    m.input.delete_word();
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &input::Clear, _, cx| {
                if let Some(m) = &mut this.modal {
                    m.input.text.clear();
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &input::Space, _, cx| {
                if let Some(m) = &mut this.modal {
                    m.input.insert(" ");
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &input::Paste, _, cx| {
                if let (Some(text), Some(m)) = (cx.read_from_clipboard().and_then(|c| c.text()), &mut this.modal) {
                    m.input.insert(&text.replace('\n', " "));
                }
                cx.notify()
            }))
            .on_action(cx.listener(|_, _: &input::Swallow, _, _| {}))
            .on_action(cx.listener(|this, _: &input::Cancel, window, cx| {
                this.modal = None;
                window.focus(&this.focus, cx);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &input::Confirm, window, cx| this.confirm_modal(window, cx)))
            .text_size(px(14.0))
            .when(text.is_empty(), |el| {
                el.when(focused, |el| el.child(caret(theme)))
                    .child(div().text_color(theme.text_faint).child(placeholder))
            })
            .when(!text.is_empty(), |el| el.child(text).when(focused, |el| el.child(caret(theme))));

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("modal")
                    .w(px(420.0))
                    .p(px(24.0))
                    .rounded(px(22.0))
                    .bg(theme.menu)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow(soft_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child(title))
                    .when(danger, |el| {
                        el.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme.text_muted)
                                .child("As músicas continuam na biblioteca; só a playlist é removida."),
                        )
                    })
                    .when(needs_input, |el| el.child(field))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.0))
                            .child(pill_button("modal-cancel", None, "Cancelar", false, theme).on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.modal = None;
                                    window.focus(&this.focus, cx);
                                    cx.notify()
                                },
                            )))
                            .child(
                                pill_button("modal-ok", None, confirm, true, theme)
                                    .when(danger, |el| el.bg(theme.danger))
                                    .on_click(cx.listener(|this, _, window, cx| this.confirm_modal(window, cx))),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn confirm_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.take() else { return };
        window.focus(&self.focus, cx);
        match modal.kind {
            ModalKind::NewPlaylist { tracks } => self.create_playlist(modal.input.text, tracks, cx),
            ModalKind::RenamePlaylist(i) => {
                let name = modal.input.text.trim().to_string();
                if !name.is_empty()
                    && let Some(pl) = self.st.playlists.get_mut(i)
                {
                    pl.name = name;
                    self.mark_dirty();
                }
            }
            ModalKind::DeletePlaylist(i) => self.delete_playlist(i, cx),
        }
        cx.notify();
    }
}

fn menu_heading(label: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(10.0))
        .py(px(6.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(label.to_uppercase())
}

fn menu_item(
    id: impl Into<gpui::ElementId>,
    ic: Option<Icon>,
    label: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.glass_active;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_size(px(13.0))
        .hover(move |s| s.bg(hover))
        .when_some(ic, |el, ic| el.child(icon(ic, 15.0, if active { theme.accent } else { theme.text_muted })))
        .child(
            div()
                .truncate()
                .when(active, |el| el.text_color(theme.accent).font_weight(FontWeight::SEMIBOLD))
                .child(label.into()),
        )
        .when(active, |el| el.child(div().flex_1()).child(icon(Icon::Check, 14.0, theme.accent)))
}

fn danger_item(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover = gpui::hsla(0.0, 0.7, 0.5, 0.18);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_size(px(13.0))
        .text_color(theme.danger)
        .hover(move |s| s.bg(hover))
        .child(icon(Icon::Trash, 15.0, theme.danger))
        .child(label)
}

fn separator(theme: &Theme) -> impl IntoElement {
    div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(theme.border)
}

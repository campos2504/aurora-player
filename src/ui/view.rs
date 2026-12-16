//! Estrutura da janela: fundo com brilho, barra lateral, cabeçalho e camadas sobrepostas.

use gpui::{
    AnyElement, Context, DispatchPhase, Entity, ExternalPaths, Focusable, FontWeight, MouseButton, MouseMoveEvent,
    MouseUpEvent, Render, SharedString, Window, WindowControlArea, canvas, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};

use super::input::{InputStyle, TextInputEvent};
use super::theme::Theme;
use super::widgets::{icon, icon_button};
use super::*;
use crate::assets::Icon;

pub const SIDEBAR_W: f32 = 248.0;
/// Capas mantidas decodificadas na memória (miniaturas ≈ 64–800 KB cada).
const COVER_CACHE_ITEMS: usize = 320;

impl Render for Aurora {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_rows();
        self.drag_payload = if self.selection.is_empty() {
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
            .on_action(cx.listener(|this, _: &PlayPause, _, cx| this.toggle_play(cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.next(cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.previous(cx)))
            .on_action(cx.listener(|this, _: &Stop, _, cx| this.stop(cx)))
            .on_action(cx.listener(|this, _: &SeekForward, _, cx| {
                this.seek_by(5.0);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &SeekBackward, _, cx| {
                this.seek_by(-5.0);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &VolumeUp, _, cx| {
                this.set_volume(this.st.volume + 0.05);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &VolumeDown, _, cx| {
                this.set_volume(this.st.volume - 0.05);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ToggleMute, _, cx| {
                this.toggle_mute();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ToggleShuffle, _, cx| {
                this.toggle_shuffle();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &CycleRepeat, _, cx| {
                this.cycle_repeat();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                window.focus(&this.search.input.focus_handle(cx), cx);
                this.search.input.update(cx, |input, cx| input.select_all(window, cx));
                if !this.page.is_track_list() && !matches!(this.page, Page::Albums | Page::Artists | Page::Genres) {
                    this.navigate(Page::Songs, cx);
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ToggleEqualizer, _, cx| {
                this.popover = if this.popover == Some(Popover::Equalizer) { None } else { Some(Popover::Equalizer) };
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ShowNowPlaying, _, cx| this.navigate(Page::NowPlaying, cx)))
            .on_action(cx.listener(|this, _: &ShowQueue, _, cx| this.navigate(Page::Queue, cx)))
            .on_action(cx.listener(|this, _: &ShowLibrary, _, cx| this.navigate(Page::Songs, cx)))
            .on_action(cx.listener(|this, _: &ToggleLike, _, cx| {
                if let Some(n) = &this.now {
                    let t = n.track;
                    this.toggle_favorite(t);
                }
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &AddFolder, _, cx| this.prompt_add_folder(cx)))
            .on_action(cx.listener(|this, _: &Rescan, _, cx| this.start_scan(cx)))
            .on_action(
                cx.listener(|this, _: &super::tag_editor::EditTags, window, cx| this.edit_selection_tags(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Back, window, cx| {
                if this.menu.is_some() || this.popover.is_some() || this.modal.is_some() || this.tags.editor.is_some() {
                    this.menu = None;
                    this.popover = None;
                    this.modal = None;
                    this.tags.editor = None;
                    cx.notify();
                } else if this.smart.editor.is_some() || this.smart.confirm_delete.is_some() {
                    this.smart.confirm_delete = None;
                    this.close_smart_editor(window, cx);
                } else {
                    this.go_back(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.persist();
                cx.quit();
            }))
            // Só com o foco na janela (não num campo de texto, que pode não tratar essas teclas).
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                if this.focus.is_focused(window) {
                    this.select_all(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step_selection(-1, false, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_selection(1, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrev, _, cx| this.step_selection(-1, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.step_selection(1, true, cx)))
            .on_action(cx.listener(|this, _: &PlaySelection, _, cx| this.play_selection(cx)))
            .on_action(cx.listener(|this, _: &RemoveSelection, window, cx| {
                if this.focus.is_focused(window) {
                    this.remove_selection(cx)
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.modal.is_none() && this.tags.editor.is_none() {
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

    fn render_sidebar(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (n_tracks, n_albums, n_artists, n_genres) = (
            self.library.tracks.len(),
            self.library.albums.len(),
            self.library.artists.len(),
            self.library.genres.len(),
        );
        let search = self.render_search(theme, window, cx).into_any_element();
        let smart = self.render_smart_section(theme, cx).into_any_element();
        let page = self.page;
        let mac = cfg!(target_os = "macos");

        let item = |id: &'static str,
                    ic: Icon,
                    label: SharedString,
                    count: Option<usize>,
                    target: Page,
                    cx: &mut Context<Self>| {
            let selected = page == target
                || matches!(
                    (page, target),
                    (Page::Album(_), Page::Albums)
                        | (Page::Artist(_), Page::Artists)
                        | (Page::Genre(_), Page::Genres)
                        | (Page::Folder(_), Page::Folders)
                );
            nav_item(id, ic, label, count, selected, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(target, cx)))
        };

        let mut playlists = div().flex().flex_col().gap(px(2.0));
        let drop_bg = theme.accent_alpha(0.22);
        let drop_border = theme.accent_alpha(0.7);
        for (i, pl) in self.st.playlists.iter().enumerate() {
            let selected = page == Page::Playlist(i);
            playlists = playlists.child(
                nav_item(("pl", i), Icon::Playlist, pl.name.clone().into(), Some(pl.tracks.len()), selected, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Page::Playlist(i), cx)))
                    // Soltar faixas arrastadas de qualquer lista adiciona-as a esta playlist.
                    .drag_over::<DraggedTracks>(move |s, _, _, _| s.bg(drop_bg).border_1().border_color(drop_border))
                    .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| {
                        this.add_to_playlist(i, &d.tracks);
                        cx.notify();
                    })),
            );
        }

        let scan = self.scan.as_ref().map(|p| {
            let found = p.found.load(Ordering::Relaxed);
            let done = p.done.load(Ordering::Relaxed);
            (found, done)
        });

        div()
            .flex()
            .flex_col()
            .w(px(SIDEBAR_W))
            .flex_none()
            .h_full()
            .bg(theme.glass)
            .border_r_1()
            .border_color(theme.border)
            .child(
                // Área de arraste da janela (e espaço para os botões do macOS).
                div()
                    .relative()
                    .h(px(if mac { 52.0 } else { 56.0 }))
                    .flex_none()
                    .flex()
                    .items_end()
                    .px(px(20.0))
                    .pb(px(6.0))
                    .child(drag_region().absolute().top_0().left_0().size_full())
                    .when(!mac, |el| el.child(brand(theme))),
            )
            .when(mac, |el| el.child(div().px(px(20.0)).pb(px(10.0)).child(brand(theme))))
            .child(div().px(px(14.0)).pb(px(12.0)).child(search))
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(section_title("Biblioteca", theme))
                    .child(item("nav-songs", Icon::Music, "Músicas".into(), Some(n_tracks), Page::Songs, cx))
                    .child(item("nav-albums", Icon::Disc, "Álbuns".into(), Some(n_albums), Page::Albums, cx))
                    .child(item("nav-artists", Icon::User, "Artistas".into(), Some(n_artists), Page::Artists, cx))
                    .child(item("nav-genres", Icon::Tag, "Gêneros".into(), Some(n_genres), Page::Genres, cx))
                    .child(item("nav-folders", Icon::Folder, "Pastas".into(), None, Page::Folders, cx))
                    .child(section_title("Para você", theme))
                    .child(item("nav-now", Icon::Sparkles, "Tocando agora".into(), None, Page::NowPlaying, cx))
                    .child(item("nav-queue", Icon::Queue, "Fila".into(), Some(self.queue.items.len()), Page::Queue, cx))
                    .child(item(
                        "nav-fav",
                        Icon::Heart,
                        "Favoritas".into(),
                        Some(self.st.favorites.len()),
                        Page::Favorites,
                        cx,
                    ))
                    .child(item("nav-recent", Icon::History, "Recentes".into(), None, Page::Recent, cx))
                    .child(item("nav-added", Icon::Calendar, "Adicionadas".into(), None, Page::RecentlyAdded, cx))
                    .child(item("nav-top", Icon::Trending, "Mais tocadas".into(), None, Page::MostPlayed, cx))
                    .child(smart)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pr(px(2.0))
                            .child(section_title("Playlists", theme))
                            .child(
                                div()
                                    .flex()
                                    .mt(px(14.0))
                                    .child(
                                        icon_button("pl-import", Icon::FileUp, 14.0, theme.text_muted, theme)
                                            .on_click(cx.listener(|this, _, _, cx| this.import_playlist(cx))),
                                    )
                                    .child(icon_button("pl-new", Icon::Plus, 14.0, theme.text_muted, theme).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.open_modal(ModalKind::NewPlaylist { tracks: Vec::new() }, window, cx)
                                        }),
                                    )),
                            ),
                    )
                    .child(playlists)
                    .when(self.st.playlists.is_empty(), |el| {
                        el.child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_faint)
                                .child("Crie playlists com o botão +"),
                        )
                    })
                    .child(div().h(px(16.0))),
            )
            .child(
                div()
                    .flex_none()
                    .p(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when_some(scan, |el, (found, done)| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .text_color(theme.text_muted)
                                        .child(icon(Icon::Refresh, 13.0, theme.accent))
                                        .child(if done == 0 {
                                            format!("Procurando músicas… {found}")
                                        } else {
                                            format!("Lendo {done} de {found}")
                                        }),
                                )
                                .child(div().h(px(3.0)).w_full().rounded_full().bg(theme.glass_strong).child(
                                    div().h_full().rounded_full().bg(theme.accent).w(gpui::relative(if found == 0 {
                                        0.05
                                    } else {
                                        done as f32 / found as f32
                                    })),
                                )),
                        )
                    })
                    .child(item("nav-settings", Icon::Sliders, "Ajustes e pastas".into(), None, Page::Settings, cx)),
            )
    }

    fn render_search(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.search.input.clone();
        input.update(cx, |input, _| input.set_style(InputStyle::from_theme(theme)));
        let focused = input.focus_handle(cx).is_focused(window);
        let empty = self.search.text.is_empty();
        div()
            .id("search")
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(36.0))
            .px(px(12.0))
            .rounded(px(10.0))
            .bg(if focused { theme.glass_active } else { theme.glass_strong })
            .border_1()
            .border_color(if focused { theme.accent_alpha(0.6) } else { theme.border })
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.search.input.focus_handle(cx), cx);
                    cx.stop_propagation();
                }),
            )
            .child(icon(Icon::Search, 15.0, if focused { theme.accent } else { theme.text_faint }))
            .child(div().flex_1().min_w_0().h_full().flex().text_size(px(13.0)).child(input))
            .when(!empty, |el| {
                el.child(icon_button("search-clear", Icon::X, 12.0, theme.text_muted, theme).size(px(22.0)).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.clear_search(window, cx);
                        cx.stop_propagation();
                    }),
                ))
            })
    }

    pub fn on_search_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                self.search.text = input.read(cx).text().to_string();
                self.on_search_changed(cx);
            }
            TextInputEvent::Confirm => {
                // Enter toca o primeiro resultado.
                self.refresh_rows();
                if self.page.is_track_list() && !self.rows.is_empty() {
                    let rows = self.rows.clone();
                    self.play_list(rows, 0, cx);
                }
                window.focus(&self.focus, cx);
            }
            TextInputEvent::Cancel => {
                self.clear_search(window, cx);
                window.focus(&self.focus, cx);
            }
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.input.update(cx, |input, cx| input.set_text("", window, cx));
        self.search.text.clear();
        self.on_search_changed(cx);
    }

    fn on_search_changed(&mut self, cx: &mut Context<Self>) {
        // Buscar a partir de páginas sem lista leva à lista de músicas.
        if !self.page.is_track_list() && !matches!(self.page, Page::Albums | Page::Artists | Page::Genres) {
            self.navigate(Page::Songs, cx);
        }
        self.list_scroll = gpui::UniformListScrollHandle::new();
        self.invalidate_rows();
        cx.notify();
    }

    fn render_header(&mut self, theme: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_back = !self.history.is_empty();
        let windows = cfg!(target_os = "windows");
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
            .when(self.st.eq_enabled, |el| {
                el.child(
                    div()
                        .id("eq-badge")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .h(px(26.0))
                        .rounded_full()
                        .bg(theme.accent_alpha(0.16))
                        .text_color(theme.accent)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child(icon(Icon::Sliders, 12.0, theme.accent))
                        .child(format!("EQ · {}", self.st.eq_preset))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.popover = Some(Popover::Equalizer);
                            cx.notify()
                        })),
                )
            })
            .when_some(self.sleep, |el, sleep| {
                let label = match sleep {
                    SleepTimer::EndOfTrack => "Fim da faixa".to_string(),
                    SleepTimer::At(at) => {
                        let left = at.saturating_duration_since(std::time::Instant::now()).as_secs();
                        format!("{}:{:02}", left / 60, left % 60)
                    }
                };
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .h(px(26.0))
                        .rounded_full()
                        .bg(theme.glass_strong)
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(icon(Icon::Moon, 12.0, theme.text_muted))
                        .child(label),
                )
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
        self.menu = None;
        self.popover = None;
        self.modal = Some(Modal { kind, input, _sub: sub });
        cx.notify();
    }
}

/// Área vazia que arrasta a janela (barra de título desenhada pelo app).
fn drag_region() -> gpui::Div {
    div().window_control_area(WindowControlArea::Drag).on_mouse_down(MouseButton::Left, |ev, window, _| {
        // No Windows o sistema cuida do arraste e do duplo clique pelo hit-test.
        if cfg!(target_os = "windows") {
            return;
        }
        if ev.click_count == 2 {
            window.zoom_window();
        } else {
            window.start_window_move();
        }
    })
}

fn brand(theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .size(px(24.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(theme.accent, 0.0),
                    linear_color_stop(gpui::hsla(0.92, 0.8, 0.62, 1.0), 1.0),
                ))
                .shadow(super::widgets::glow(theme.accent_alpha(0.5), 16.0, 0.0))
                .child(icon(Icon::Wave, 14.0, gpui::white())),
        )
        .child(div().text_size(px(17.0)).font_weight(FontWeight::BOLD).child("Aurora"))
}

pub(super) fn section_title(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(12.0))
        .pt(px(16.0))
        .pb(px(6.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(label.to_uppercase())
}

pub(super) fn nav_item(
    id: impl Into<gpui::ElementId>,
    ic: Icon,
    label: SharedString,
    count: Option<usize>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.glass_hover;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .text_size(px(13.0))
        .when(selected, |el| {
            el.bg(theme.glass_active).border_1().border_color(theme.border).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!selected, |el| el.text_color(theme.text_muted).hover(move |s| s.bg(hover)))
        .child(icon(ic, 16.0, if selected { theme.accent } else { theme.text_muted }))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when_some(count.filter(|c| *c > 0), |el, c| {
            el.child(div().text_size(px(11.0)).text_color(theme.text_faint).child(c.to_string()))
        })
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

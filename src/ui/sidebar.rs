//! Barra lateral: marca, busca, navegação da biblioteca, playlists, andamento da varredura e ajustes.

use gpui::{
    Context, Div, Entity, Focusable, FontWeight, MouseButton, SharedString, Stateful, Window, div, linear_color_stop,
    linear_gradient, prelude::*, px,
};

use super::input::{InputStyle, TextInputEvent};
use super::metrics::SIDEBAR_W;
use super::page::{FOR_YOU_NAV, LIBRARY_NAV};
use super::theme::Theme;
use super::widgets::{drag_region, glow, icon, icon_button, nav_item, section_header, section_title};
use super::*;
use crate::assets::Icon;

impl Aurora {
    pub(super) fn render_sidebar(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let search = self.render_search(theme, window, cx).into_any_element();
        let mac = cfg!(target_os = "macos");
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
            .child(self.render_sidebar_nav(theme, cx))
            .child(self.render_sidebar_footer(theme, cx))
    }

    /// Item de navegação; na folha do layout compacto, com altura de alvo de toque.
    pub(super) fn nav_row(
        &self,
        id: impl Into<gpui::ElementId>,
        ic: Icon,
        label: SharedString,
        count: Option<usize>,
        selected: bool,
        theme: &Theme,
    ) -> Stateful<Div> {
        nav_item(id, ic, label, count, selected, theme)
            .when(self.layout.compact, |el| el.h(px(super::responsive::TOUCH)).text_size(px(15.0)))
    }

    fn nav_link(&self, target: Page, theme: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (id, ic, label) = target.nav_entry()?;
        let selected = self.browse.page.nav_parent() == target;
        Some(
            self.nav_row(id, ic, SharedString::from(label), self.nav_count(target), selected, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(target, cx))),
        )
    }

    /// Parte rolável: biblioteca, "para você", playlists inteligentes e playlists.
    pub(super) fn render_sidebar_nav(&mut self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let smart = self.render_smart_section(theme, cx).into_any_element();
        // Na folha do layout compacto, o que já é aba não se repete.
        let compact = self.layout.compact;
        let library: Vec<_> = LIBRARY_NAV
            .iter()
            .filter(|&&p| !(compact && super::bottom_nav::is_tab_root(p)))
            .filter_map(|&p| self.nav_link(p, theme, cx))
            .collect();
        let for_you: Vec<_> = FOR_YOU_NAV.iter().filter_map(|&p| self.nav_link(p, theme, cx)).collect();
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
            .children(library)
            .child(section_title("Para você", theme))
            .children(for_you)
            .child(smart)
            .child(section_header(
                "Playlists",
                [
                    icon_button("pl-import", Icon::FileUp, 14.0, theme.text_muted, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.import_playlist(cx))),
                    icon_button("pl-new", Icon::Plus, 14.0, theme.text_muted, theme).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.open_modal(ModalKind::NewPlaylist { tracks: Vec::new() }, window, cx)
                        },
                    )),
                ],
                theme,
            ))
            .child(self.render_playlist_links(theme, cx))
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
            .child(div().h(px(16.0)))
    }

    /// Playlists; soltar faixas arrastadas de qualquer lista numa delas adiciona-as.
    fn render_playlist_links(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut playlists = div().flex().flex_col().gap(px(2.0));
        let drop_bg = theme.accent_alpha(0.22);
        let drop_border = theme.accent_alpha(0.7);
        for (i, pl) in self.st.playlists.iter().enumerate() {
            let selected = self.browse.page == Page::Playlist(i);
            playlists = playlists.child(
                self.nav_row(("pl", i), Icon::Playlist, pl.name.clone().into(), Some(pl.tracks.len()), selected, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Page::Playlist(i), cx)))
                    .drag_over::<DraggedTracks>(move |s, _, _, _| s.bg(drop_bg).border_1().border_color(drop_border))
                    .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| {
                        this.add_to_playlist(i, &d.tracks);
                        cx.notify();
                    })),
            );
        }
        playlists
    }

    /// Rodapé fixo: andamento da varredura (quando há uma) e "Ajustes e pastas".
    fn render_sidebar_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = self.store.scan.as_ref().map(|p| (p.found.load(Ordering::Relaxed), p.done.load(Ordering::Relaxed)));
        div()
            .flex_none()
            .p(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when_some(scan, |el, (found, done)| el.child(scan_progress(found, done, theme)))
            .children(self.nav_link(Page::Settings, theme, cx))
    }

    pub(super) fn render_search(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = self.browse.search.input.clone();
        input.update(cx, |input, _| input.set_style(InputStyle::from_theme(theme)));
        let focused = input.focus_handle(cx).is_focused(window);
        let empty = self.browse.search.text.is_empty();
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
                    window.focus(&this.browse.search.input.focus_handle(cx), cx);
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
                self.browse.search.text = input.read(cx).text().to_string();
                self.on_search_changed(cx);
            }
            TextInputEvent::Confirm => {
                // Enter toca o primeiro resultado.
                self.refresh_rows();
                if self.browse.page.is_track_list() && !self.browse.rows.is_empty() {
                    let rows = self.browse.rows.clone();
                    self.play_list(rows, 0, cx);
                }
                window.focus(&self.focus, cx);
            }
            TextInputEvent::Cancel => self.close_search(window, cx),
        }
    }

    /// Layout compacto: limpa e recolhe o campo de busca do cabeçalho.
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.clear_search(window, cx);
        window.focus(&self.focus, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse.search.input.update(cx, |input, cx| input.set_text("", window, cx));
        self.browse.search.text.clear();
        self.on_search_changed(cx);
    }

    fn on_search_changed(&mut self, cx: &mut Context<Self>) {
        // Buscar a partir de páginas sem lista leva à lista de músicas.
        if !self.browse.page.is_searchable() {
            self.navigate(Page::Songs, cx);
        }
        self.browse.list_scroll = gpui::UniformListScrollHandle::new();
        self.invalidate_rows();
        cx.notify();
    }
}

fn scan_progress(found: usize, done: usize, theme: &Theme) -> impl IntoElement {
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
        ))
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
                .shadow(glow(theme.accent_alpha(0.5), 16.0, 0.0))
                .child(icon(Icon::Wave, 14.0, gpui::white())),
        )
        .child(div().text_size(px(17.0)).font_weight(FontWeight::BOLD).child("Aurora"))
}

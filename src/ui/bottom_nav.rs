//! Layout compacto: abas no rodapé (deitado, num trilho à esquerda) e a folha "Biblioteca" com o restante da navegação
//! (a mesma lista da barra lateral).

use gpui::{AnyElement, Context, MouseButton, div, prelude::*, px};

use super::metrics::{NAV_H, RAIL_W};
use super::theme::Theme;
use super::widgets::{floating_surface, tab_item};
use super::*;
use crate::assets::Icon;

/// Abas, na ordem; `None` é a aba "Biblioteca", que abre a folha.
const TABS: [Option<Page>; 5] =
    [Some(Page::Songs), Some(Page::Albums), Some(Page::Artists), None, Some(Page::Settings)];

/// Página raiz de uma aba (sem "voltar" no cabeçalho).
pub(super) fn is_tab_root(page: Page) -> bool {
    TABS.contains(&Some(page))
}

impl Aurora {
    pub(super) fn render_bottom_nav(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.browse.page.nav_parent();
        let sheet_open = self.overlays.popover == Some(Popover::Library);
        let on_tab = TABS.contains(&Some(current));
        let rail = self.nav_rail();
        div()
            .flex_none()
            .flex()
            .bg(theme.glass)
            .border_color(theme.border)
            .when(rail, |el| el.flex_col().w(px(RAIL_W)).py(px(8.0)).border_r_1())
            .when(!rail, |el| el.h(px(NAV_H)).border_t_1())
            .children(TABS.iter().enumerate().map(|(i, &tab)| match tab {
                Some(page) => {
                    let (_, ic, _) = page.nav_entry().unwrap_or(("", Icon::Music, ""));
                    tab_item(("tab", i), ic, page.title(), !sheet_open && current == page, theme)
                        .on_click(cx.listener(move |this, _, _, cx| this.navigate(page, cx)))
                }
                None => tab_item("tab-library", Icon::Playlist, "Biblioteca", sheet_open || !on_tab, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.toggle_popover(Popover::Library);
                        cx.notify()
                    }),
                ),
            }))
    }

    /// Folha que sobe acima das abas com gêneros, pastas, "para você" e playlists.
    pub(super) fn render_library_sheet(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let max_h = (self.layout.height - self.layout.safe.top - self.layout.safe.bottom - NAV_H) * 0.85;
        let max_h = if self.nav_rail() { self.layout.height - self.layout.safe.top - 16.0 } else { max_h };
        div()
            .absolute()
            .left_0()
            .bottom(px(self.layout.safe.bottom + if self.nav_rail() { 0.0 } else { NAV_H }))
            .w_full()
            .flex()
            .justify_center()
            .child(
                floating_surface(theme)
                    .id("library-sheet")
                    .w_full()
                    .max_w(px(560.0))
                    .h(px(max_h))
                    .flex()
                    .flex_col()
                    .pt(px(8.0))
                    .pb(px(8.0))
                    .rounded_t(px(24.0))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().flex_none().mx_auto().w(px(40.0)).h(px(4.0)).rounded_full().bg(theme.border_strong))
                    .child(self.render_sidebar_nav(theme, cx)),
            )
            .into_any_element()
    }
}

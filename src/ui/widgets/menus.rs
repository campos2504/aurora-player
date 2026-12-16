//! Menus, popovers e listas de escolha com o visual de vidro escuro.

use gpui::{Div, ElementId, FontWeight, MouseButton, SharedString, Stateful, div, prelude::*, px};

use super::{floating_surface, icon, small_caps};
use crate::assets::Icon;
use crate::ui::metrics::{MENU_ITEM_H, POPOVER_BOTTOM};
use crate::ui::theme::Theme;

/// Caixa de menu flutuante (menu de contexto, listas suspensas); cliques dentro não a fecham.
pub fn menu_panel(id: impl Into<ElementId>, width: f32, theme: &Theme) -> Stateful<Div> {
    floating_surface(theme)
        .id(id)
        .w(px(width))
        .p(px(6.0))
        .rounded(px(14.0))
        .flex()
        .flex_col()
        .gap(px(1.0))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Painel ancorado acima da barra de reprodução (equalizador, velocidade, transmitir…).
pub fn popover_panel(theme: &Theme) -> Div {
    floating_surface(theme).absolute().bottom(px(POPOVER_BOTTOM)).rounded(px(20.0)).occlude()
}

/// Popover em forma de lista, alinhado a `right` px da borda direita, com um título.
pub fn popover_list(id: impl Into<ElementId>, right: f32, width: f32, title: &str, theme: &Theme) -> Stateful<Div> {
    popover_panel(theme)
        .id(id)
        .right(px(right))
        .w(px(width))
        .p(px(8.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(menu_heading(title, theme))
}

pub fn menu_heading(label: &str, theme: &Theme) -> impl IntoElement {
    small_caps(label, theme).px(px(10.0)).py(px(6.0))
}

/// Cabeçalho do menu de contexto: título e uma linha de detalhe.
pub fn menu_header(title: impl Into<SharedString>, detail: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .px(px(10.0))
        .pt(px(6.0))
        .pb(px(8.0))
        .mb(px(4.0))
        .border_b_1()
        .border_color(theme.border)
        .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().truncate().text_size(px(11.0)).text_color(theme.text_muted).child(detail.into()))
}

/// Base das linhas de menu: altura, espaçamento e cursor.
fn menu_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(MENU_ITEM_H))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_size(px(13.0))
}

pub fn menu_item(
    id: impl Into<ElementId>,
    ic: Option<Icon>,
    label: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.glass_active;
    menu_row(id)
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

/// Linha de menu destrutiva (em vermelho).
pub fn danger_item(id: impl Into<ElementId>, ic: Icon, label: &'static str, theme: &Theme) -> Stateful<Div> {
    let hover = gpui::hsla(0.0, 0.7, 0.5, 0.18);
    menu_row(id).text_color(theme.danger).hover(move |s| s.bg(hover)).child(icon(ic, 15.0, theme.danger)).child(label)
}

pub fn separator(theme: &Theme) -> impl IntoElement {
    div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(theme.border)
}

/// Linha de escolha com ícone, nome e detalhe (dispositivos de saída e de transmissão).
pub fn picker_row(
    id: impl Into<ElementId>,
    ic: Icon,
    name: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.glass_active;
    let color = if active { theme.accent } else { theme.text_muted };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(44.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon(ic, 16.0, color))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.0))
                        .when(active, |el| el.text_color(theme.accent).font_weight(FontWeight::SEMIBOLD))
                        .child(name.into()),
                )
                .child(div().truncate().text_size(px(11.0)).text_color(theme.text_faint).child(detail.into())),
        )
        .when(active, |el| el.child(icon(Icon::Check, 14.0, theme.accent)))
}

//! Estruturas recorrentes: cards dos ajustes, diálogos, cabeçalhos de página, navegação e campos.

use gpui::{
    AnyElement, App, Div, ElementId, Entity, Focusable, FontWeight, MouseButton, SharedString, Stateful, Window,
    WindowControlArea, div, prelude::*, px,
};

use super::{icon, soft_shadow};
use crate::assets::Icon;
use crate::ui::input::TextInput;
use crate::ui::theme::Theme;

/// Card de vidro dos ajustes (sem título).
pub fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(20.0))
        .rounded(px(18.0))
        .bg(theme.glass)
        .border_1()
        .border_color(theme.border)
}

pub fn card_title(title: &'static str) -> Div {
    div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title)
}

/// Card de vidro dos ajustes com título.
pub fn titled_card(title: &'static str, theme: &Theme) -> Div {
    card(theme).child(card_title(title))
}

/// Texto secundário pequeno (dicas e estados nos ajustes).
pub fn hint(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div().text_size(px(12.0)).text_color(theme.text_muted).child(text.into())
}

/// Superfície de vidro escuro das camadas flutuantes (menus, popovers, diálogos, avisos);
/// o chamador define o arredondamento.
pub fn floating_surface(theme: &Theme) -> Div {
    div().bg(theme.menu).border_1().border_color(theme.border_strong).shadow(soft_shadow())
}

/// Rótulo pequeno em maiúsculas (títulos de seção e de menu).
pub fn small_caps(label: &str, theme: &Theme) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.text_faint).child(label.to_uppercase())
}

/// Caixa de vidro dos campos e botões de lista suspensa (34 px de altura).
pub fn field_surface(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .bg(theme.glass_strong)
        .border_1()
        .border_color(theme.border)
        .text_size(px(13.0))
}

/// Caixa de diálogo centralizável; cliques dentro não chegam ao fundo.
pub fn dialog(id: impl Into<ElementId>, width: f32, theme: &Theme) -> Stateful<Div> {
    floating_surface(theme)
        .id(id)
        .w(px(width))
        .p(px(24.0))
        .rounded(px(22.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Camada do tamanho da janela com o conteúdo no centro.
pub fn centered(child: impl IntoElement) -> AnyElement {
    div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().child(child).into_any_element()
}

/// Camada transparente que cobre a janela e bloqueia o mouse; o chamador define o clique.
pub fn backdrop_layer(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).absolute().top_0().left_0().size_full().occlude()
}

/// Escurecimento atrás de diálogos.
pub fn dim_color() -> gpui::Hsla {
    gpui::hsla(0.0, 0.0, 0.0, 0.45)
}

/// "Sobretítulo" das páginas, em maiúsculas na cor de destaque.
pub fn page_kicker(text: &str, theme: &Theme) -> Div {
    div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.accent).child(text.to_uppercase())
}

pub fn page_title(text: impl Into<SharedString>, size: f32) -> Div {
    div().text_size(px(size)).font_weight(FontWeight::EXTRA_BOLD).line_height(px(46.0)).child(text.into())
}

pub fn page_subtitle(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div().text_size(px(13.0)).text_color(theme.text_muted).child(text.into())
}

/// Coluna centralizada para telas vazias (ícone, título, dica).
pub fn empty_state(gap: f32) -> Div {
    div().size_full().flex().flex_col().items_center().justify_center().gap(px(gap)).pb(px(60.0))
}

/// Selo pequeno com texto (qualidade, ano, gênero…).
pub fn chip(label: impl Into<SharedString>, theme: &Theme) -> impl IntoElement {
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

/// Coração de favoritar (cheio e em destaque quando favorita).
pub fn fav_button(id: impl Into<ElementId>, fav: bool, size: f32, theme: &Theme) -> Stateful<Div> {
    super::icon_button(
        id,
        if fav { Icon::HeartFill } else { Icon::Heart },
        size,
        if fav { theme.accent } else { theme.text_muted },
        theme,
    )
}

/// Pequenas barras animadas indicando a faixa que está tocando.
pub fn mini_bars(bars: &[f32], theme: &Theme, playing: bool) -> impl IntoElement {
    let picks = [6usize, 14, 24, 36];
    div().flex().items_end().gap(px(2.0)).h(px(14.0)).children(picks.iter().map(|&b| {
        let v = if playing { bars.get(b).copied().unwrap_or(0.0) } else { 0.15 };
        div().w(px(3.0)).h(px((3.0 + v * 11.0).min(14.0))).rounded_full().bg(theme.accent)
    }))
}

pub fn section_title(label: &'static str, theme: &Theme) -> impl IntoElement {
    small_caps(label, theme).flex_none().px(px(12.0)).pt(px(16.0)).pb(px(6.0))
}

/// Título de seção da barra lateral com botões à direita.
pub fn section_header(
    label: &'static str,
    actions: impl IntoIterator<Item = Stateful<Div>>,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .pr(px(2.0))
        .child(section_title(label, theme))
        .child(div().flex().mt(px(14.0)).children(actions))
}

/// Item da barra lateral, com contador opcional.
pub fn nav_item(
    id: impl Into<ElementId>,
    ic: Icon,
    label: SharedString,
    count: Option<usize>,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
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

/// Aba da barra inferior do layout compacto: ícone sobre um rótulo curto, alvo de toque alto.
pub fn tab_item(
    id: impl Into<ElementId>,
    ic: Icon,
    label: &'static str,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let color = if selected { theme.accent } else { theme.text_muted };
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(56.0))
                .h(px(30.0))
                .rounded_full()
                .when(selected, |el| el.bg(theme.accent_alpha(0.16)))
                .child(icon(ic, 20.0, color)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .when(selected, |el| el.font_weight(FontWeight::SEMIBOLD))
                .text_color(if selected { theme.text } else { theme.text_muted })
                .child(label),
        )
}

/// Caixa com um `TextInput`; clicar nela foca o campo.
pub fn input_box(input: &Entity<TextInput>, window: &Window, cx: &App, theme: &Theme) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    let handle = input.clone();
    field_surface(theme)
        .min_w_0()
        .when(focused, |el| el.border_color(theme.accent_alpha(0.7)))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&handle.focus_handle(cx), cx);
            cx.stop_propagation();
        })
        .child(input.clone())
}

/// Área vazia que arrasta a janela (barra de título desenhada pelo app).
pub fn drag_region() -> Div {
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

//! Controles dos ajustes: interruptor, botões segmentados e linhas de opção.

use gpui::{Context, Div, ElementId, FontWeight, SharedString, Stateful, div, prelude::*, px};

use super::soft_shadow;
use crate::ui::Aurora;
use crate::ui::theme::Theme;

pub fn switch(on: bool, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(40.0))
        .h(px(24.0))
        .rounded_full()
        .p(px(3.0))
        .flex()
        .when(on, |el| el.justify_end().bg(theme.accent))
        .when(!on, |el| el.bg(theme.glass_active))
        .child(div().size(px(18.0)).rounded_full().bg(gpui::white()).shadow(soft_shadow()))
}

/// Rótulo com uma explicação curta embaixo.
pub fn label_with_hint(label: impl Into<SharedString>, hint: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .child(div().text_size(px(13.0)).child(label.into()))
        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(hint.into()))
}

/// Título e explicação de um ajuste; o controle entra como filho logo abaixo.
pub fn setting_row(label: &'static str, hint: &'static str, theme: &Theme) -> Div {
    div().flex().flex_col().gap(px(8.0)).child(label_with_hint(label, hint, theme))
}

/// Linha clicável com rótulo, explicação e interruptor à direita; o chamador adiciona `on_click`.
pub fn switch_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(16.0))
        .cursor_pointer()
        .child(label_with_hint(label, hint, theme).flex_1().min_w_0())
        .child(switch(on, theme))
}

/// [`switch_row`] que aplica `toggle`, marca o estado para salvar e redesenha.
pub fn toggle_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
    cx: &mut Context<Aurora>,
    toggle: fn(&mut Aurora),
) -> Stateful<Div> {
    switch_row(id, label, hint, on, theme).on_click(cx.listener(move |this, _, _, cx| {
        toggle(this);
        this.mark_dirty();
        cx.notify()
    }))
}

/// Uma opção de um grupo segmentado (ativa em destaque).
pub fn segment_option(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.glass_active;
    div()
        .id(id)
        .px(px(12.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_size(px(12.0))
        .when(active, |el| el.bg(theme.accent).text_color(theme.on_accent).font_weight(FontWeight::SEMIBOLD))
        .when(!active, |el| el.text_color(theme.text_muted).hover(move |s| s.bg(hover)))
        .child(label.into())
}

/// Fundo do grupo segmentado.
pub fn segment_group(theme: &Theme) -> Div {
    div().flex().gap(px(4.0)).p(px(3.0)).rounded(px(10.0)).bg(theme.glass_strong)
}

/// Botões lado a lado com uma opção ativa.
pub fn segmented(
    id: &'static str,
    options: Vec<(&'static str, bool)>,
    theme: &Theme,
    cx: &mut Context<Aurora>,
    on_select: impl Fn(&mut Aurora, usize) + Clone + 'static,
) -> impl IntoElement {
    let mut row = segment_group(theme).flex_wrap();
    for (i, (label, active)) in options.into_iter().enumerate() {
        let on_select = on_select.clone();
        row = row.child(segment_option((id, i), label, active, theme).on_click(cx.listener(move |this, _, _, cx| {
            on_select(this, i);
            this.mark_dirty();
            cx.notify()
        })));
    }
    row
}

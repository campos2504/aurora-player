//! Peças visuais reutilizáveis: ícones, botões, capas, sliders, menus, cards e controles.

mod controls;
mod layout;
mod menus;

pub use controls::*;
pub use layout::*;
pub use menus::*;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, BoxShadow, Div, ElementId, Hsla, ObjectFit, Pixels, Point, SharedString, Stateful, div, img,
    linear_color_stop, linear_gradient, point, prelude::*, px, svg,
};

use super::theme::Theme;
use crate::assets::Icon;

/// Pressão longa (telas de toque) sobre o elemento pai: camada sem hitbox, do tamanho do pai
/// (que precisa ser `relative`), que observa o gesto e chama `on_press` com a posição.
pub fn long_press_area(
    on_press: impl Fn(Point<Pixels>, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let on_press = Rc::new(on_press);
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.on_mouse_event(move |ev: &gpui::LongPressEvent, phase, window, cx| {
                if phase.bubble()
                    && ev.phase == gpui::TouchPhase::Started
                    && bounds.contains(&ev.start_position)
                    && !window.default_prevented()
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    on_press(ev.position, window, cx);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn icon(icon: Icon, size: f32, color: Hsla) -> impl IntoElement {
    svg().path(icon.path()).size(px(size)).flex_none().text_color(color)
}

/// Botão redondo só com ícone; o chamador adiciona `on_click`.
pub fn icon_button(id: impl Into<ElementId>, ic: Icon, size: f32, color: Hsla, theme: &Theme) -> Stateful<Div> {
    let hover = theme.glass_hover;
    let active = theme.glass_active;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size + 16.0))
        .rounded_full()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(active))
        .child(icon(ic, size, color))
}

/// Botão "pílula" com ícone e texto.
pub fn pill_button(
    id: impl Into<ElementId>,
    ic: Option<Icon>,
    label: impl Into<SharedString>,
    primary: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (bg, fg, hover) = if primary {
        (theme.accent, theme.on_accent, Hsla { l: (theme.accent.l + 0.06).min(0.9), ..theme.accent })
    } else {
        (theme.glass_strong, theme.text, theme.glass_active)
    };
    let mut el = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(36.0))
        .px(px(16.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .border_1()
        .border_color(if primary { gpui::transparent_black() } else { theme.border });
    if let Some(ic) = ic {
        el = el.child(icon(ic, 15.0, fg));
    }
    el.child(label.into())
}

/// Capa do álbum com cantos arredondados (ou um placeholder em gradiente).
/// Capa no tamanho exibido: usa a miniatura adequada (gerada sob demanda) em vez de
/// decodificar a imagem original inteira para um quadradinho de 40 px.
pub fn cover(path: Option<&PathBuf>, size: f32, radius: f32, theme: &Theme) -> AnyElement {
    match path.and_then(|p| crate::thumbs::source_for(p, size)) {
        Some(p) => img(p)
            .size(px(size))
            .flex_none()
            .rounded(px(radius))
            .object_fit(ObjectFit::Cover)
            .with_fallback({
                let theme = *theme;
                move || placeholder(size, radius, &theme).into_any_element()
            })
            .into_any_element(),
        None => placeholder(size, radius, theme).into_any_element(),
    }
}

pub fn placeholder(size: f32, radius: f32, theme: &Theme) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .flex()
        .items_center()
        .justify_center()
        .bg(linear_gradient(
            135.0,
            linear_color_stop(theme.accent_alpha(0.55), 0.0),
            linear_color_stop(theme.accent_deep(0.8), 1.0),
        ))
        .child(icon(Icon::Music, (size * 0.36).clamp(12.0, 96.0), gpui::hsla(0.0, 0.0, 1.0, 0.75)))
}

pub fn glow(color: Hsla, blur: f32, spread: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }]
}

pub fn soft_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, 0.35),
            offset: point(px(0.0), px(18.0)),
            blur_radius: px(48.0),
            spread_radius: px(-8.0),
            inset: false,
        },
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, 0.25),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(8.0),
            spread_radius: px(0.0),
            inset: false,
        },
    ]
}

/// Dica flutuante com o mesmo visual de vidro escuro dos menus.
pub struct Tip(SharedString);

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(gpui::hsla(240.0 / 360.0, 0.14, 0.13, 0.97))
            .border_1()
            .border_color(gpui::hsla(0.0, 0.0, 1.0, 0.12))
            .text_size(px(12.0))
            .text_color(gpui::hsla(0.0, 0.0, 1.0, 0.92))
            .font_family(crate::ui::theme::UI_FONT)
            .child(self.0.clone())
    }
}

pub trait TipExt {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl TipExt for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |_, cx| cx.new(|_| Tip(text.clone())).into())
    }
}

pub type BoundsSlot = Rc<Cell<Bounds<Pixels>>>;

/// Elemento invisível que registra os limites do pai a cada quadro (para sliders).
pub fn bounds_probe(slot: &BoundsSlot) -> impl IntoElement {
    let slot = slot.clone();
    gpui::canvas(move |bounds, _, _| slot.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// Barra horizontal com preenchimento e "puxador" redondo.
pub fn hslider(fraction: f32, height: f32, hovered_knob: bool, theme: &Theme, slot: &BoundsSlot) -> Div {
    let f = fraction.clamp(0.0, 1.0);
    div()
        .relative()
        .flex()
        .items_center()
        .h(px(18.0))
        .w_full()
        .cursor_pointer()
        .child(bounds_probe(slot))
        .child(div().relative().w_full().h(px(height)).rounded_full().bg(gpui::hsla(0.0, 0.0, 1.0, 0.14)).child(
            div().absolute().left_0().top_0().h_full().w(gpui::relative(f)).rounded_full().bg(linear_gradient(
                90.0,
                linear_color_stop(theme.accent_alpha(0.75), 0.0),
                linear_color_stop(theme.accent, 1.0),
            )),
        ))
        .when(hovered_knob, |el| {
            el.child(
                div()
                    .absolute()
                    .left(gpui::relative(f))
                    .ml(px(-6.0))
                    .size(px(12.0))
                    .rounded_full()
                    .bg(gpui::white())
                    .shadow(glow(theme.accent_alpha(0.7), 10.0, 0.0)),
            )
        })
}

pub fn format_ms(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn format_long(ms: u64) -> String {
    let mins = ms / 60_000;
    if mins >= 60 { format!("{} h {} min", mins / 60, mins % 60) } else { format!("{mins} min") }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time() {
        assert_eq!(format_ms(0), "0:00");
        assert_eq!(format_ms(61_000), "1:01");
        assert_eq!(format_ms(3_725_000), "1:02:05");
        assert_eq!(format_long(125 * 60_000), "2 h 5 min");
        assert_eq!(plural(1, "faixa", "faixas"), "1 faixa");
    }
}

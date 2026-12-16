//! Páginas de conteúdo: listas de faixas, grades de álbuns/artistas/gêneros e fila.
//! (Ajustes, pastas e "Tocando agora" ficam em módulos próprios.)

mod empty;
mod grid;
mod queue;
mod tracks;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, MouseButton, MouseDownEvent, Stateful, StyleRefinement,
    Window, div, prelude::*, px,
};

use crate::ui::metrics::ROW_H;
use crate::ui::theme::Theme;
use crate::ui::widgets::{long_press_area, plural};
use crate::ui::*;

impl Aurora {
    pub fn render_page(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.browse.page.kind() {
            PageKind::Tracks => self.render_track_page(theme, cx),
            PageKind::Grid => self.render_grid(theme, window, cx),
            PageKind::Folders => self.render_folder_page(theme, cx),
            PageKind::Queue => self.render_queue(theme, cx),
            PageKind::NowPlaying => self.render_now_playing(theme, window, cx),
            PageKind::Settings => self.render_settings(theme, cx),
        }
    }

    /// Base das linhas das listas (faixas e fila): seleção com clique, ⌘/Ctrl e Shift,
    /// `activate` no duplo clique, menu de contexto no botão direito e arraste do grupo.
    /// Em telas de toque: tocar ativa e a pressão longa abre o menu.
    /// O chamador define fundo, destaque e conteúdo.
    fn list_row(
        &self,
        id: impl Into<ElementId>,
        row: RowIx,
        source: DragSource,
        cx: &mut Context<Self>,
        activate: fn(&mut Aurora, RowIx, &mut Context<Aurora>),
    ) -> Stateful<Div> {
        let drag = self.drag_value(row, source);
        let touch = self.layout.touch;
        let entity = cx.entity().downgrade();
        div()
            .id(id)
            .w_full()
            .flex()
            .items_center()
            .h(px(ROW_H))
            .px(px(12.0))
            .gap(px(14.0))
            .rounded(px(12.0))
            .cursor_pointer()
            .text_size(px(13.0))
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 || touch {
                        this.browse.selection.select_only(row);
                        activate(this, row, cx);
                    } else {
                        this.press_row(row, ev, cx);
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.release_row(row, ev, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_row_menu(row, ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .when(!touch, |el| el.on_drag(drag, drag_preview))
            .when(touch, |el| {
                el.child(long_press_area(move |pos, _, cx| {
                    let _ = entity.update(cx, |this, cx| this.open_row_menu(row, pos, cx));
                }))
            })
    }

    /// Botão esquerdo pressionado numa linha. Numa linha já selecionada sem modificadores
    /// a seleção só se reduz ao soltar (`release_row`), para permitir arrastar o grupo.
    fn press_row(&mut self, row: RowIx, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let m = ev.modifiers;
        if m.shift || m.secondary(cx) || !self.browse.selection.contains(row) {
            self.click_row(row, m, cx);
        }
    }

    fn release_row(&mut self, row: RowIx, ev: &ClickEvent, cx: &mut Context<Self>) {
        let m = ev.modifiers();
        if ev.click_count() == 1 && !m.shift && !m.secondary(cx) && self.browse.selection.len() > 1 {
            self.browse.selection.select_only(row);
            cx.notify();
        }
    }

    /// O que é arrastado a partir de uma linha: a seleção inteira, se a linha fizer parte dela.
    /// A seleção é convertida uma vez por quadro (`drag_payload`), não uma vez por linha
    /// visível: com 50 mil linhas selecionadas isso deixava cada quadro 6× mais lento.
    fn drag_value(&self, row: RowIx, source: DragSource) -> DraggedTracks {
        let (rows, tracks): DragPayload = match (&self.browse.drag_payload, self.browse.selection.contains(row)) {
            (Some((rows, tracks)), true) => (rows.clone(), tracks.clone()),
            _ => (vec![row].into(), self.row_track(row).into_iter().collect::<Vec<_>>().into()),
        };
        let label = match &tracks[..] {
            [one] => self.track(*one).map_or_else(String::new, |t| t.title.clone()),
            _ => plural(tracks.len(), "faixa", "faixas"),
        };
        DraggedTracks { source, rows, tracks, label: label.into(), accent: self.accent }
    }
}

/// Barrinha de destaque à esquerda das linhas selecionadas.
fn selection_mark(theme: &Theme) -> impl IntoElement {
    div().absolute().left(px(3.0)).top(px(18.0)).bottom(px(18.0)).w(px(3.0)).rounded_full().bg(theme.accent)
}

/// Linha sob o cursor ao arrastar: mostra onde o bloco vai entrar (acima ou abaixo dela).
fn drop_indicator(style: StyleRefinement, below: bool, accent: Hsla) -> StyleRefinement {
    let style = style.bg(Hsla { a: 0.12, ..accent }).border_color(accent);
    if below { style.border_b_2() } else { style.border_t_2() }
}

fn drag_preview(d: &DraggedTracks, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
    cx.new(|_| DragPreview { label: d.label.clone(), accent: d.accent, offset })
}

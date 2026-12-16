//! Arrastar e soltar faixas: reordenar a fila e playlists, ou soltar numa playlist da barra lateral.

use std::sync::Arc;

use gpui::{Context, FontWeight, Hsla, Pixels, Point, SharedString, Window, div, prelude::*, px};

use super::theme::Theme;
use super::widgets::{icon, soft_shadow};
use crate::assets::Icon;

/// De onde as faixas foram arrastadas (define se soltar numa linha reordena).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragSource {
    Library,
    Playlist(usize),
    Queue,
}

/// Valor carregado durante o arraste.
#[derive(Clone, Debug)]
pub struct DraggedTracks {
    pub source: DragSource,
    /// Linhas arrastadas (na lista da página ou na fila), em ordem de exibição.
    pub rows: Arc<[super::RowIx]>,
    /// Faixas correspondentes.
    pub tracks: Arc<[crate::library::TrackIx]>,
    pub label: SharedString,
    pub accent: Hsla,
}

impl DraggedTracks {
    /// Soltar sobre a linha `row` coloca o bloco depois dela quando ela está abaixo do primeiro item.
    pub fn drops_below(&self, row: super::RowIx) -> bool {
        !self.rows.contains(&row) && self.rows.first().is_some_and(|&first| row > first)
    }
}

/// Pílula que acompanha o cursor durante o arraste.
pub struct DragPreview {
    pub label: SharedString,
    pub accent: Hsla,
    pub offset: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(self.accent);
        div().pl(self.offset.x + px(14.0)).pt(self.offset.y + px(10.0)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .max_w(px(280.0))
                .px(px(14.0))
                .py(px(8.0))
                .rounded_full()
                .bg(theme.menu)
                .border_1()
                .border_color(theme.accent_alpha(0.5))
                .shadow(soft_shadow())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(icon(Icon::Music, 14.0, theme.accent))
                .child(div().truncate().child(self.label.clone())),
        )
    }
}

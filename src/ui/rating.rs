//! Avaliação em estrelas (0–5), guardada no estado do Aurora (não nos arquivos).

use std::path::Path;

use gpui::{ClickEvent, Context, Div, ElementId, MouseButton, SharedString, Stateful, div, prelude::*, px};

use super::theme::Theme;
use super::widgets::icon;
use super::*;
use crate::assets::Icon;

impl Aurora {
    pub fn rating_of_path(&self, path: &Path) -> u8 {
        self.st.ratings.get(path).copied().unwrap_or(0)
    }

    pub fn rating_of(&self, idx: TrackIx) -> u8 {
        self.track(idx).map_or(0, |t| self.rating_of_path(&t.path))
    }

    /// Define a avaliação das faixas (0 remove).
    pub fn set_rating(&mut self, tracks: &[TrackIx], stars: u8) {
        if self.refuse_loose(tracks) {
            return;
        }
        let stars = stars.min(5);
        for &i in tracks {
            let Some(path) = self.track(i).map(|t| t.path.clone()) else { continue };
            if stars == 0 {
                self.st.ratings.remove(&path);
            } else {
                self.st.ratings.insert(path, stars);
            }
        }
        self.invalidate_rows();
        self.mark_dirty();
    }

    /// Cinco estrelas clicáveis. Clicar na nota atual a remove.
    pub fn render_stars(
        &self,
        id: impl Into<SharedString>,
        tracks: Vec<TrackIx>,
        size: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let current = match tracks.as_slice() {
            [one] => self.rating_of(*one),
            many => {
                let first = many.first().map_or(0, |&t| self.rating_of(t));
                if many.iter().all(|&t| self.rating_of(t) == first) { first } else { 0 }
            }
        };
        let mut row = div()
            .id(ElementId::Name(id.clone()))
            .flex()
            .flex_none()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for n in 1..=5u8 {
            let filled = n <= current;
            let tracks = tracks.clone();
            let hover = theme.accent;
            row = row.child(
                div()
                    .id(ElementId::Name(format!("{id}-{n}").into()))
                    .p(px(1.5))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(hover))
                    .child(icon(
                        if filled { Icon::StarFill } else { Icon::Star },
                        size,
                        if filled { theme.accent } else { theme.text_faint },
                    ))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let stars = if n == current { 0 } else { n };
                        this.set_rating(&tracks, stars);
                        cx.stop_propagation();
                        cx.notify()
                    })),
            );
        }
        row
    }

    /// Linha "Avaliação ★★★★★" do menu de contexto.
    pub fn render_menu_rating(&self, tracks: &[TrackIx], theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(32.0))
            .px(px(10.0))
            .text_size(px(13.0))
            .child(icon(Icon::Star, 15.0, theme.text_muted))
            .child(div().flex_1().child("Avaliação"))
            .child(self.render_stars("m-rating", tracks.to_vec(), 14.0, theme, cx))
    }
}

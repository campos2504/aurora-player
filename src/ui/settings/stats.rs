//! Card "Estatísticas" da biblioteca.

use gpui::{Div, FontWeight, div, prelude::*, px};

use crate::ui::theme::Theme;
use crate::ui::widgets::{format_long, titled_card};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_stats_card(&self, theme: &Theme) -> Div {
        let lib = &self.store.library;
        let total_plays: u32 = self.st.play_counts.values().sum();
        titled_card("Estatísticas", theme).child(
            div()
                .flex()
                .gap(px(10.0))
                .child(stat("faixas", lib.tracks.len().to_string(), theme))
                .child(stat("álbuns", lib.albums.len().to_string(), theme))
                .child(stat("artistas", lib.artists.len().to_string(), theme))
                .child(stat("de música", format_long(lib.total_duration_ms()), theme))
                .child(stat("reproduções", total_plays.to_string(), theme)),
        )
    }
}

fn stat(label: &'static str, value: String, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(theme.glass_strong)
        .child(div().text_size(px(22.0)).font_weight(FontWeight::BOLD).child(value))
        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(label))
}

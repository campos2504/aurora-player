//! Página de ajustes: um card por assunto. Os cards de saída de áudio, internet e scrobbling
//! (e a opção de atualização automática) são desenhados pelos módulos donos desses recursos.
//! A biblioteca é "Pastas da biblioteca" no desktop e "Músicas do aparelho" no Android.

mod device_library;
mod library_folders;
mod playback;
mod shortcuts;
mod stats;

use gpui::{AnyElement, Context, div, prelude::*, px};

use crate::ui::theme::Theme;
use crate::ui::widgets::{page_kicker, page_title};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_settings(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .px(px(self.pad()))
            .pb(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .pt(px(4.0))
                    .child(page_kicker("Aurora", theme))
                    .child(page_title("Ajustes", if self.layout.compact { 32.0 } else { 40.0 })),
            )
            .map(|el| {
                if crate::library_source::DEVICE_LIBRARY {
                    el.child(self.render_device_library_card(theme, cx))
                } else {
                    el.child(self.render_folders_card(theme, cx))
                }
            })
            .child(self.render_playback_card(theme, cx))
            .child(self.render_output_card(theme, cx))
            .child(self.render_internet_card(theme, cx))
            .child(self.render_scrobble_card(theme, cx))
            .child(self.render_stats_card(theme))
            .child(shortcuts::render_shortcuts_card(theme))
            .child(div().text_size(px(12.0)).text_color(theme.text_faint).child(format!(
                "Aurora {} · Rust + GPUI · formatos: MP3, FLAC, OGG/Vorbis, AAC/M4A, ALAC, WAV, AIFF, CAF, MKA",
                env!("CARGO_PKG_VERSION")
            )))
            .into_any_element()
    }
}

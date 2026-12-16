//! Card "Pastas da biblioteca": pastas observadas, adicionar, reescanear e atualização automática.

use gpui::{Context, Div, div, prelude::*, px};

use crate::assets::Icon;
use crate::ui::theme::Theme;
use crate::ui::widgets::{icon, icon_button, page_subtitle, pill_button, titled_card};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_folders_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut folders = titled_card("Pastas da biblioteca", theme);
        for (i, f) in self.st.folders.iter().enumerate() {
            folders = folders.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .h(px(40.0))
                    .px(px(12.0))
                    .rounded(px(10.0))
                    .bg(theme.glass_strong)
                    .child(icon(if f.is_dir() { Icon::Folder } else { Icon::Music }, 16.0, theme.accent))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(f.display().to_string()))
                    .child(
                        icon_button(("rm-folder", i), Icon::X, 13.0, theme.text_muted, theme)
                            .size(px(28.0))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_folder(i, cx))),
                    ),
            );
        }
        if self.st.folders.is_empty() {
            folders = folders.child(page_subtitle("Nenhuma pasta adicionada.", theme));
        }
        folders
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(
                        pill_button("set-add", Some(Icon::FolderPlus), "Adicionar pasta", true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.prompt_add_folder(cx))),
                    )
                    .child(
                        pill_button("set-rescan", Some(Icon::Refresh), "Reescanear", false, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
                    ),
            )
            .child(self.render_watch_toggle(theme, cx))
    }
}

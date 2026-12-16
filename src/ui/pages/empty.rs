//! Tela vazia das listas (biblioteca vazia, busca sem resultado, playlist vazia…).

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};

use crate::assets::Icon;
use crate::ui::theme::Theme;
use crate::ui::widgets::{empty_state, icon, page_subtitle, pill_button};
use crate::ui::*;

impl Aurora {
    pub(in crate::ui) fn render_empty(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let searching = !self.search.text.trim().is_empty();
        let (title, hint) = if self.library.tracks.is_empty() {
            if self.scan.is_some() || self.library_loading {
                ("Lendo sua biblioteca…", "As músicas aparecem aqui assim que a varredura terminar.")
            } else {
                ("Sua biblioteca está vazia", "Adicione uma pasta com músicas ou arraste arquivos para esta janela.")
            }
        } else if searching {
            ("Nada encontrado", "Tente outro termo de busca.")
        } else {
            match self.page {
                Page::Favorites => ("Nenhuma favorita ainda", "Toque no coração de uma faixa para guardá-la aqui."),
                Page::Recent | Page::MostPlayed => {
                    ("Nada tocado ainda", "Suas músicas aparecem aqui conforme você ouve.")
                }
                Page::Playlist(_) => {
                    ("Playlist vazia", "Clique com o botão direito numa faixa → Adicionar à playlist.")
                }
                Page::Smart(_) => ("Nenhuma faixa corresponde", "Ajuste as regras em “Editar regras”."),
                _ => ("Nada por aqui", ""),
            }
        };
        empty_state(10.0)
            .child(
                div()
                    .size(px(72.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.glass_strong)
                    .border_1()
                    .border_color(theme.border)
                    .child(icon(Icon::Music, 30.0, theme.accent)),
            )
            .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(page_subtitle(hint, theme))
            .when(self.library.tracks.is_empty() && self.scan.is_none() && !self.library_loading, |el| {
                el.child(
                    div().mt(px(8.0)).child(
                        pill_button("empty-add", Some(Icon::FolderPlus), "Adicionar pasta", true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.prompt_add_folder(cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

//! Tela vazia das listas (biblioteca vazia, busca sem resultado, playlist vazia…).

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};

use crate::assets::Icon;
use crate::library_source::{self, Access};
use crate::ui::theme::Theme;
use crate::ui::widgets::{empty_state, icon, page_subtitle, pill_button};
use crate::ui::*;

impl Aurora {
    pub(in crate::ui) fn render_empty(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let device = library_source::DEVICE_LIBRARY;
        if device && self.store.library.tracks.is_empty() && self.watch.access != Access::Granted {
            return self.render_access_request(theme, cx);
        }
        let searching = !self.browse.search.text.trim().is_empty();
        let (title, hint) = if self.store.library.tracks.is_empty() {
            if self.store.scan.is_some() || self.store.loading {
                ("Lendo sua biblioteca…", "As músicas aparecem aqui assim que a varredura terminar.")
            } else if device {
                (
                    "Nenhuma música no aparelho",
                    "Copie músicas para a pasta Music do aparelho: elas aparecem aqui sozinhas.",
                )
            } else {
                ("Sua biblioteca está vazia", "Adicione uma pasta com músicas ou arraste arquivos para esta janela.")
            }
        } else if searching {
            ("Nada encontrado", "Tente outro termo de busca.")
        } else {
            self.browse.page.empty_message()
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
            .when(self.store.library.tracks.is_empty() && self.store.scan.is_none() && !self.store.loading, |el| {
                let button = if device {
                    pill_button("empty-rescan", Some(Icon::Refresh), "Procurar de novo", true, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx)))
                } else {
                    pill_button("empty-add", Some(Icon::FolderPlus), "Adicionar pasta", true, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_add_folder(cx)))
                };
                el.child(div().mt(px(8.0)).child(button))
            })
            .into_any_element()
    }

    /// Android, biblioteca vazia sem permissão: explica por que o Aurora quer ler as músicas
    /// antes do diálogo do sistema e, se a permissão foi bloqueada, leva aos Ajustes.
    fn render_access_request(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let access = self.watch.access;
        let (hint, button) = match access {
            Access::Blocked => (
                "O acesso foi negado. Para liberar, abra os ajustes do Aurora e, em Permissões, \
                 permita “Música e áudio”.",
                pill_button("access-settings", Some(Icon::Sliders), "Abrir ajustes", true, theme)
                    .on_click(cx.listener(|_, _, _, _| library_source::open_app_settings())),
            ),
            Access::Denied => (
                "Sem essa permissão a biblioteca fica vazia. Você pode permitir agora ou depois, nos Ajustes.",
                pill_button("access-retry", Some(Icon::Check), "Permitir acesso", true, theme)
                    .on_click(cx.listener(|_, _, _, _| library_source::request_access())),
            ),
            _ => (
                "Toque em “Permitir acesso” e escolha Permitir na próxima tela.",
                pill_button("access-request", Some(Icon::Check), "Permitir acesso", true, theme)
                    .on_click(cx.listener(|_, _, _, _| library_source::request_access())),
            ),
        };
        empty_state(12.0)
            .px(px(24.0))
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
            .child(div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).child("Suas músicas no Aurora"))
            .child(div().max_w(px(420.0)).text_center().child(page_subtitle(
                "Para montar a biblioteca, o Aurora precisa ler as músicas guardadas no aparelho. \
                 Ele só lê: nada é alterado, apagado ou enviado para fora do aparelho.",
                theme,
            )))
            .child(div().max_w(px(420.0)).text_center().child(page_subtitle(hint, theme)))
            .child(div().mt(px(8.0)).child(button))
            .into_any_element()
    }
}

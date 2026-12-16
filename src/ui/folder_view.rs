//! Navegação pela árvore de pastas: trilha, subpastas e as faixas da pasta.

use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};

use super::metrics::{PAD, ROW_COVER};
use super::theme::Theme;
use super::widgets::{TipExt, cover, icon, icon_button, page_subtitle, page_title, pill_button, plural, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::folders;

impl Aurora {
    pub fn current_folder(&self) -> Option<usize> {
        match self.browse.page {
            Page::Folders => (!self.store.library.folders.is_empty()).then_some(0),
            Page::Folder(i) => (i < self.store.library.folders.len()).then_some(i),
            _ => None,
        }
    }

    pub fn render_folder_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(node) = self.current_folder() else { return self.render_empty(theme, cx) };
        let has_rows = !self.browse.rows.is_empty();
        let subfolders = (!self.store.library.folders[node].children.is_empty()).then(|| {
            div()
                .id("subfolders")
                .px(px(PAD))
                .pb(px(14.0))
                .overflow_y_scroll()
                // Com faixas abaixo, as subpastas ocupam só uma faixa da tela.
                .when(has_rows, |el| el.flex_none().max_h(px(200.0)))
                .when(!has_rows, |el| el.flex_1().min_h_0())
                .child(self.render_subfolders(node, theme, cx))
        });
        let tracks = has_rows.then(|| self.render_track_list(theme, cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_folder_header(node, theme, cx))
            .children(subfolders)
            .children(tracks)
            .into_any_element()
    }

    /// Capa, trilha clicável, nome, resumo e ações (tocar, aleatório, fila) da pasta inteira.
    fn render_folder_header(&self, node: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let nodes = &self.store.library.folders;
        let folder = &nodes[node];
        let all = folders::tracks_recursive(nodes, node);
        let subtitle = match folder.children.len() {
            0 => plural(folder.total, "faixa", "faixas"),
            n => format!("{} · {}", plural(n, "subpasta", "subpastas"), plural(folder.total, "faixa", "faixas")),
        };
        let actions = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .mt(px(18.0))
            .child(pill_button("folder-play", Some(Icon::Play), "Tocar pasta", true, theme).on_click(cx.listener({
                let all = all.clone();
                move |this, _, _, cx| this.play_list(all.clone(), 0, cx)
            })))
            .child(pill_button("folder-shuffle", Some(Icon::Shuffle), "Aleatório", false, theme).on_click(cx.listener(
                {
                    let all = all.clone();
                    move |this, _, _, cx| this.play_shuffled(all.clone(), cx)
                },
            )))
            .child(
                icon_button("folder-queue", Icon::ListPlus, 17.0, theme.text_muted, theme)
                    .tip("Adicionar a pasta à fila")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_to_queue(all.clone(), false);
                        cx.notify()
                    })),
            );
        div()
            .flex()
            .items_end()
            .gap(px(24.0))
            .px(px(PAD))
            .pt(px(4.0))
            .pb(px(14.0))
            .child(div().rounded(px(16.0)).shadow(soft_shadow()).child(cover(
                folder.cover.as_ref(),
                120.0,
                16.0,
                theme,
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(self.render_breadcrumb(node, theme, cx))
                    .child(page_title(folder.name.clone(), 34.0).truncate())
                    .child(page_subtitle(subtitle, theme))
                    .child(actions),
            )
    }

    /// Trilha da pasta raiz até a atual; as anteriores levam de volta a elas.
    fn render_breadcrumb(&self, node: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let nodes = &self.store.library.folders;
        let mut crumbs = div().flex().flex_wrap().items_center().gap(px(4.0)).text_size(px(12.0));
        let trail = folders::breadcrumb(nodes, node);
        for (k, &n) in trail.iter().enumerate() {
            let last = k + 1 == trail.len();
            if k > 0 {
                crumbs = crumbs.child(icon(Icon::ChevronRight, 11.0, theme.text_faint));
            }
            let target = if n == 0 { Page::Folders } else { Page::Folder(n) };
            crumbs = crumbs.child(
                div()
                    .id(("crumb", n))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if last { theme.accent } else { theme.text_muted })
                    .when(!last, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.text_color(gpui::white()))
                            .on_click(cx.listener(move |this, _, _, cx| this.navigate(target, cx)))
                    })
                    .child(nodes[n].name.to_uppercase()),
            );
        }
        crumbs
    }

    /// Cartões das subpastas (capa ou ícone, nome e quantidade de faixas).
    fn render_subfolders(&self, node: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let nodes = &self.store.library.folders;
        let mut cards = div().flex().flex_wrap().gap(px(10.0));
        for &c in &nodes[node].children {
            let child = &nodes[c];
            let hover = theme.glass_hover;
            cards = cards.child(
                div()
                    .id(("subfolder", c))
                    .w(px(232.0))
                    .h(px(56.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(8.0))
                    .rounded(px(12.0))
                    .bg(theme.glass)
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Page::Folder(c), cx)))
                    .child(match &child.cover {
                        Some(p) => cover(Some(p), ROW_COVER, 8.0, theme),
                        None => div()
                            .size(px(ROW_COVER))
                            .flex_none()
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme.glass_strong)
                            .child(icon(Icon::Folder, 18.0, theme.accent))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(child.name.clone()),
                            )
                            .child(div().truncate().text_size(px(11.0)).text_color(theme.text_muted).child(plural(
                                child.total,
                                "faixa",
                                "faixas",
                            ))),
                    ),
            );
        }
        cards
    }
}

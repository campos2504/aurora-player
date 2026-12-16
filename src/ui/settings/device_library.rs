//! Card "Músicas do aparelho" (Android): a biblioteca vem do MediaStore, sem escolher pastas.
//! Mostra a permissão, filtra pastas de topo e o tipo de áudio, reescaneia e liga a
//! atualização automática.

use gpui::{Context, Div, div, prelude::*, px};

use crate::assets::Icon;
use crate::library_source::{Access, device};
use crate::ui::theme::Theme;
use crate::ui::widgets::{icon, label_with_hint, page_subtitle, pill_button, plural, switch_row, titled_card};
use crate::ui::*;

impl Aurora {
    pub(super) fn render_device_library_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let access = self.watch.access;
        let status = match access {
            Access::Granted => {
                format!("{} · atualizada pelo Android", plural(self.store.library.tracks.len(), "faixa", "faixas"))
            }
            Access::Blocked => "Sem acesso: permita “Música e áudio” nos ajustes do Aurora".into(),
            _ => "Sem acesso: o Aurora ainda não pode ler as músicas do aparelho".into(),
        };
        let mut card = titled_card("Músicas do aparelho", theme).child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_h(px(48.0))
                .px(px(12.0))
                .rounded(px(10.0))
                .bg(theme.glass_strong)
                .child(icon(Icon::Music, 16.0, theme.accent))
                .child(label_with_hint("Biblioteca do Android", status, theme).flex_1().min_w_0()),
        );

        if access != Access::Granted {
            let button = if access == Access::Blocked {
                pill_button("dev-settings", Some(Icon::Sliders), "Abrir ajustes", true, theme)
                    .on_click(cx.listener(|_, _, _, _| crate::library_source::open_app_settings()))
            } else {
                pill_button("dev-allow", Some(Icon::Check), "Permitir acesso", true, theme)
                    .on_click(cx.listener(|_, _, _, _| crate::library_source::request_access()))
            };
            return card.child(div().flex().child(button));
        }

        let buckets = device::buckets();
        if buckets.len() > 1 || !self.st.device_excluded.is_empty() {
            card = card.child(page_subtitle("Pastas incluídas", theme));
            for (i, (name, count)) in buckets.into_iter().enumerate() {
                let on = !self.st.device_excluded.contains(&name);
                let label = if name.is_empty() { "Raiz do armazenamento".to_string() } else { name.clone() };
                card = card.child(
                    switch_row(("dev-bucket", i), label, plural(count, "faixa", "faixas"), on, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(pos) = this.st.device_excluded.iter().position(|n| *n == name) {
                                this.st.device_excluded.remove(pos);
                            } else {
                                this.st.device_excluded.push(name.clone());
                            }
                            this.mark_dirty();
                            this.start_scan(cx);
                            cx.notify();
                        }),
                    ),
                );
            }
        }

        card.child(
            switch_row(
                "dev-all-audio",
                "Incluir outros áudios",
                "Podcasts, audiolivros e gravações, além das músicas (toques e alarmes ficam de fora).",
                self.st.device_all_audio,
                theme,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.st.device_all_audio = !this.st.device_all_audio;
                this.mark_dirty();
                this.start_scan(cx);
                cx.notify();
            })),
        )
        .child(
            div().flex().child(
                pill_button("dev-rescan", Some(Icon::Refresh), "Reescanear", false, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx))),
            ),
        )
        .child(self.render_watch_toggle(theme, cx))
    }
}

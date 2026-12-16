//! Card "Atalhos de teclado" (texto de referência; as teclas são registradas em `ui::bind_keys`).

use gpui::{Div, div, prelude::*, px};

use crate::ui::theme::Theme;
use crate::ui::widgets::titled_card;

fn shortcuts() -> [(String, &'static str); 16] {
    let mod_key = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
    [
        ("Espaço".to_string(), "Tocar / pausar"),
        ("← / →".to_string(), "Voltar / avançar 5 s"),
        (format!("{mod_key} ← / →"), "Faixa anterior / próxima"),
        (format!("{mod_key} ↑ / ↓"), "Volume"),
        (format!("{mod_key} F"), "Buscar"),
        (format!("{mod_key} S / R"), "Aleatório / repetir"),
        (format!("{mod_key} E"), "Equalizador"),
        (format!("{mod_key} L"), "Favoritar a atual"),
        (format!("{mod_key} 1 / 2 / 3"), "Biblioteca / Tocando agora / Fila"),
        (format!("{mod_key} O"), "Adicionar pasta"),
        (format!("{mod_key} I"), "Editar informações da seleção"),
        (format!("{mod_key} A"), "Selecionar todas as faixas da lista"),
        ("↑ / ↓ · Shift".to_string(), "Mover / estender a seleção"),
        ("Enter".to_string(), "Tocar a seleção"),
        ("Delete".to_string(), "Remover a seleção da playlist ou da fila"),
        ("Esc".to_string(), "Voltar / fechar"),
    ]
}

pub(super) fn render_shortcuts_card(theme: &Theme) -> Div {
    let mut keys = titled_card("Atalhos de teclado", theme);
    for (k, v) in shortcuts() {
        keys = keys.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(13.0))
                .child(div().text_color(theme.text_muted).child(v))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(theme.glass_strong)
                        .border_1()
                        .border_color(theme.border)
                        .text_size(px(12.0))
                        .child(k),
                ),
        );
    }
    keys
}

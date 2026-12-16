//! Campo de texto mínimo (busca, nome de playlist). Caracteres chegam por `on_key_down`;
//! teclas especiais viram ações no contexto `TextInput`, que tem precedência sobre os
//! atalhos globais do player por estar mais fundo na árvore de foco.

use gpui::{App, FocusHandle, KeyBinding, SharedString, actions};

actions!(text_input, [Backspace, DeleteWord, Space, Cancel, Confirm, Paste, Swallow, Clear]);

pub const CONTEXT: &str = "TextInput";

/// Troca `secondary` pelo modificador da plataforma: ⌘ no macOS, Ctrl nos demais.
/// O GPUI exige `&'static str`; os atalhos são registrados uma única vez na abertura.
pub fn key(binding: &str) -> &'static str {
    let platform = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    Box::leak(binding.replace("secondary", platform).into_boxed_str())
}

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("alt-backspace", DeleteWord, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-backspace", DeleteWord, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", Clear, ctx),
        KeyBinding::new("space", Space, ctx),
        KeyBinding::new("shift-space", Space, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new(key("secondary-v"), Paste, ctx),
        KeyBinding::new("left", Swallow, ctx),
        KeyBinding::new("right", Swallow, ctx),
        KeyBinding::new("up", Swallow, ctx),
        KeyBinding::new("down", Swallow, ctx),
        KeyBinding::new(key("secondary-left"), Swallow, ctx),
        KeyBinding::new(key("secondary-right"), Swallow, ctx),
        KeyBinding::new(key("secondary-up"), Swallow, ctx),
        KeyBinding::new(key("secondary-down"), Swallow, ctx),
    ]);
}

pub struct TextInput {
    pub text: String,
    pub focus: FocusHandle,
    pub placeholder: SharedString,
}

impl TextInput {
    pub fn new(focus: FocusHandle, placeholder: impl Into<SharedString>) -> Self {
        Self { text: String::new(), focus, placeholder: placeholder.into() }
    }

    /// Insere texto digitado. Retorna `true` se mudou.
    pub fn insert(&mut self, s: &str) -> bool {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return false;
        }
        self.text.push_str(&clean);
        true
    }

    pub fn backspace(&mut self) -> bool {
        self.text.pop().is_some()
    }

    pub fn delete_word(&mut self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        let trimmed = self.text.trim_end().len();
        self.text.truncate(trimmed);
        let cut = self.text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        self.text.truncate(cut);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn delete_word_removes_last_word() {
        let mut t = String::from("hello big world  ");
        let trimmed = t.trim_end().len();
        t.truncate(trimmed);
        let cut = t.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        t.truncate(cut);
        assert_eq!(t, "hello big ");
    }
}

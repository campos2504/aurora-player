//! Arquivos que o sistema pediu para abrir ("Abrir com", duplo clique no Finder, ícone no Dock).
//! O pedido chega fora do contexto da interface e às vezes antes da janela: fica guardado aqui
//! até o `tick` da interface buscá-lo.

use std::path::PathBuf;
use std::sync::Mutex;

static PENDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Guarda os arquivos das URLs `file://` recebidas (outros esquemas são ignorados).
pub fn push_urls(urls: Vec<String>) {
    if let Ok(mut pending) = PENDING.lock() {
        pending.extend(file_paths(&urls));
    }
}

/// Retira os arquivos que ainda não foram abertos, na ordem recebida.
pub fn take() -> Vec<PathBuf> {
    PENDING.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()
}

fn file_paths(urls: &[String]) -> Vec<PathBuf> {
    urls.iter().filter(|u| u.starts_with("file://")).map(|u| crate::state::entry_path(u)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_urls_only() {
        let urls = ["file:///m/Can%C3%A7%C3%A3o%20%231.mp3", "https://exemplo.com/a.mp3"].map(String::from);
        assert_eq!(file_paths(&urls), vec![PathBuf::from("/m/Canção #1.mp3")]);
    }
}

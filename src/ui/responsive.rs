//! Layout largo (desktop) × compacto (janelas estreitas e celulares) e áreas seguras.
//! Hosts mobile informam, via [`set_host`], que a tela é de toque e como ler os insets
//! (barra de status, barra de gestos, recorte da câmera); no desktop tudo é zero.

use std::sync::OnceLock;

use gpui::{Window, px};

/// Margens que o conteúdo deve evitar, em px lógicos.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// O que o host mobile informa: toque e as áreas seguras atuais (lidas a cada quadro,
/// pois mudam ao girar a tela).
pub struct Host {
    pub touch: bool,
    pub safe_area: fn() -> Insets,
}

static HOST: OnceLock<Host> = OnceLock::new();

pub fn set_host(host: Host) {
    let _ = HOST.set(host);
}

/// Abaixo desta largura (px lógicos) a janela usa o layout compacto.
pub const COMPACT_W: f32 = 700.0;
/// Telas de toque com o menor lado abaixo disto (celulares) ficam compactas também deitadas.
const PHONE_MIN_SIDE: f32 = 600.0;

/// Altura mínima dos alvos de toque no layout compacto (48 dp).
pub const TOUCH: f32 = 48.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    pub compact: bool,
    pub touch: bool,
    pub width: f32,
    pub height: f32,
    pub safe: Insets,
}

impl Layout {
    pub fn of(window: &Window) -> Self {
        let size = window.viewport_size();
        let host = HOST.get();
        Self::new(
            size.width / px(1.0),
            size.height / px(1.0),
            host.is_some_and(|h| h.touch),
            host.map_or_else(Insets::default, |h| (h.safe_area)()),
        )
    }

    pub fn new(width: f32, height: f32, touch: bool, safe: Insets) -> Self {
        let compact = width < COMPACT_W || (touch && width.min(height) < PHONE_MIN_SIDE);
        Self { compact, touch, width, height, safe }
    }

    pub fn portrait(&self) -> bool {
        self.height > self.width
    }

    /// Largura útil (sem as áreas seguras laterais).
    pub fn content_width(&self) -> f32 {
        self.width - self.safe.left - self.safe.right
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_by_width_or_phone() {
        assert!(!Layout::new(1320.0, 840.0, false, Insets::default()).compact);
        assert!(Layout::new(420.0, 860.0, false, Insets::default()).compact);
        // Celular deitado: largo, mas baixo demais.
        assert!(Layout::new(923.0, 411.0, true, Insets::default()).compact);
        assert!(!Layout::new(923.0, 411.0, false, Insets::default()).compact);
        // Tablet deitado continua com o layout largo.
        assert!(!Layout::new(1280.0, 800.0, true, Insets::default()).compact);
    }
}

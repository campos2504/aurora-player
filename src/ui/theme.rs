//! Paleta "glass": superfícies translúcidas sobre o fundo desfocado da janela,
//! com uma cor de destaque que acompanha a capa do álbum tocando.

use gpui::{Hsla, Rgba, hsla, rgb};

pub const DEFAULT_ACCENT: u32 = 0x8b5cf6;

/// Fonte da interface: a do sistema no desktop. No Android a Roboto do sistema é variável e
/// o texto sai sem negrito, então o host (`android/`) embute a Inter em pesos fixos.
pub const UI_FONT: &str = if cfg!(target_os = "android") { "Inter" } else { ".SystemUIFont" };

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub glass: Hsla,
    pub glass_strong: Hsla,
    pub glass_hover: Hsla,
    pub glass_active: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub base: Hsla,
    pub menu: Hsla,
    pub danger: Hsla,
    /// Texto e ícones sobre o destaque (botões primários, opção ativa).
    pub on_accent: Hsla,
}

impl Theme {
    pub fn new(accent: Hsla) -> Self {
        Self {
            accent,
            text: hsla(0.0, 0.0, 1.0, 0.94),
            text_muted: hsla(0.0, 0.0, 1.0, 0.62),
            text_faint: hsla(0.0, 0.0, 1.0, 0.38),
            glass: hsla(0.0, 0.0, 1.0, 0.045),
            glass_strong: hsla(0.0, 0.0, 1.0, 0.085),
            glass_hover: hsla(0.0, 0.0, 1.0, 0.075),
            glass_active: hsla(0.0, 0.0, 1.0, 0.12),
            border: hsla(0.0, 0.0, 1.0, 0.07),
            border_strong: hsla(0.0, 0.0, 1.0, 0.13),
            base: hsla(240.0 / 360.0, 0.18, 0.065, 0.74),
            menu: hsla(240.0 / 360.0, 0.14, 0.13, 0.97),
            danger: hsla(0.0, 0.75, 0.62, 1.0),
            on_accent: hsla(0.0, 0.0, 0.06, 1.0),
        }
    }

    pub fn accent_alpha(&self, a: f32) -> Hsla {
        Hsla { a, ..self.accent }
    }

    /// Versão escura do destaque para o gradiente de fundo.
    pub fn accent_deep(&self, a: f32) -> Hsla {
        Hsla { l: 0.22, s: self.accent.s * 0.9, a, ..self.accent }
    }
}

/// Converte a cor da capa num destaque legível: saturado e com luminosidade média.
pub fn accent_from_rgb(color: Option<u32>) -> Hsla {
    let rgba: Rgba = rgb(color.unwrap_or(DEFAULT_ACCENT));
    let mut c: Hsla = rgba.into();
    if c.s < 0.12 {
        // Capas em preto e branco: usa um destaque neutro-frio em vez de cinza.
        c = rgb(DEFAULT_ACCENT).into();
        c.s = 0.35;
    }
    c.s = c.s.clamp(0.5, 0.92);
    c.l = 0.64;
    c.a = 1.0;
    c
}

/// Interpolação suave entre cores, pelo caminho mais curto do matiz.
pub fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let mut dh = b.h - a.h;
    if dh > 0.5 {
        dh -= 1.0;
    } else if dh < -0.5 {
        dh += 1.0;
    }
    Hsla {
        h: (a.h + dh * t).rem_euclid(1.0),
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

pub fn close(a: Hsla, b: Hsla) -> bool {
    (a.h - b.h).abs() < 0.002 && (a.s - b.s).abs() < 0.002 && (a.l - b.l).abs() < 0.002
}

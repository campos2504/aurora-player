//! Card "Reprodução": crossfade, normalização de volume, cores dinâmicas e equalizador.

use gpui::{Context, Div, div, prelude::*, px};

use crate::assets::Icon;
use crate::state::Normalization;
use crate::ui::theme::{Theme, accent_from_rgb};
use crate::ui::widgets::{icon, segmented, setting_row, titled_card, toggle_row};
use crate::ui::*;

const CROSSFADE_OPTIONS: [(f32, &str); 6] =
    [(0.0, "Desligado"), (2.0, "2 s"), (4.0, "4 s"), (6.0, "6 s"), (8.0, "8 s"), (12.0, "12 s")];
const NORMALIZATION_OPTIONS: [(Normalization, &str); 3] =
    [(Normalization::Off, "Desligada"), (Normalization::Track, "Por faixa"), (Normalization::Album, "Por álbum")];

impl Aurora {
    pub(super) fn render_playback_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        titled_card("Reprodução", theme)
            .child(self.crossfade_setting(theme, cx))
            .child(toggle_row(
                "set-cf-album",
                "Sem crossfade dentro do mesmo álbum",
                "Álbuns ao vivo e contínuos tocam emendados, como foram gravados.",
                self.st.crossfade_skip_album,
                theme,
                cx,
                |a| a.st.crossfade_skip_album = !a.st.crossfade_skip_album,
            ))
            .child(self.normalization_setting(theme, cx))
            .child(self.analysis_status(theme))
            .child(toggle_row(
                "set-accent",
                "Cores dinâmicas",
                "A interface adota a cor da capa que está tocando.",
                self.st.dynamic_accent,
                theme,
                cx,
                |a| {
                    a.st.dynamic_accent = !a.st.dynamic_accent;
                    a.target_accent = if a.st.dynamic_accent {
                        accent_from_rgb(a.current_track().and_then(|t| t.accent))
                    } else {
                        accent_from_rgb(None)
                    };
                },
            ))
            .child(toggle_row(
                "set-eq",
                "Equalizador",
                "10 bandas com presets e pré-amplificação (⌘/Ctrl+E).",
                self.eq.enabled(),
                theme,
                cx,
                |a| {
                    let on = !a.eq.enabled();
                    a.set_eq_enabled(on);
                },
            ))
    }

    fn crossfade_setting(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = self.st.crossfade_secs;
        setting_row(
            "Crossfade",
            "Funde o fim de uma faixa com o começo da próxima. Desligado = sem pausa entre faixas (gapless).",
            theme,
        )
        .child(segmented(
            "seg-cf",
            CROSSFADE_OPTIONS.iter().map(|(v, l)| (*l, (now - v).abs() < 0.01)).collect(),
            theme,
            cx,
            |a, i| a.st.crossfade_secs = CROSSFADE_OPTIONS[i].0,
        ))
    }

    fn normalization_setting(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = self.st.normalization;
        setting_row(
            "Normalização de volume",
            "Iguala o volume entre músicas (ReplayGain ou medição EBU R128 própria). Vale a partir da próxima faixa.",
            theme,
        )
        .child(segmented(
            "seg-norm",
            NORMALIZATION_OPTIONS.iter().map(|(v, l)| (*l, *v == now)).collect(),
            theme,
            cx,
            |a, i| a.st.normalization = NORMALIZATION_OPTIONS[i].0,
        ))
    }

    /// Andamento da medição de loudness em segundo plano.
    fn analysis_status(&self, theme: &Theme) -> Div {
        let measured = self.store.library.tracks.iter().filter(|t| t.analyzed).count();
        let total = self.store.library.tracks.len();
        let label = match self.store.analysis {
            Some((done, of)) => format!("Medindo volume das faixas… {done} de {of}"),
            None if total == 0 => "Nenhuma faixa na biblioteca.".to_string(),
            None => format!("{measured} de {total} faixas medidas."),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(icon(Icon::Gauge, 13.0, theme.text_muted))
            .child(label)
    }
}

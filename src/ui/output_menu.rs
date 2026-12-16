//! Saída de áudio na interface: escolha do dispositivo (card dos ajustes e popover da barra),
//! modo bit-perfect, recuperação quando o dispositivo some e o selo do formato de saída.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, div, prelude::*, px};

use super::theme::Theme;
use super::widgets::{card, card_title, hint, picker_row, pill_button, popover_list, separator, switch_row};
use super::*;
use crate::assets::Icon;
use crate::output::{self, DeviceEntry};

/// Intervalo entre releituras da lista de dispositivos enquanto ela está visível
/// (ou enquanto esperamos o dispositivo escolhido voltar).
const REFRESH_EVERY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct OutputUi {
    pub devices: Vec<DeviceEntry>,
    refreshing: bool,
    refreshed: Option<Instant>,
}

#[cfg(target_os = "macos")]
const PLATFORM_NOTE: &str = "No macOS o Aurora muda a taxa do aparelho para a da faixa (CoreAudio). \
     Em aparelhos sem volume próprio, deixe o volume do sistema no máximo. Modo exclusivo (hog) não é usado.";
#[cfg(target_os = "windows")]
const PLATFORM_NOTE: &str = "No Windows a saída usa o WASAPI compartilhado: a taxa é a definida no Windows \
     (Som › Propriedades do dispositivo › Avançado) e só é bit-perfect se coincidir com a da faixa, com volume do \
     Windows em 100% e sem melhorias de áudio. Modo exclusivo e ASIO ainda não são suportados.";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const PLATFORM_NOTE: &str = "No Linux escolha um dispositivo “hw:” para falar direto com o DAC; \
     “default”, PulseAudio e PipeWire passam pelo servidor de som, que pode reamostrar.";

impl Aurora {
    pub fn open_output_menu(&mut self, cx: &mut Context<Self>) {
        self.refresh_outputs(cx);
        self.toggle_popover(Popover::Output);
    }

    /// Relê a lista de dispositivos em segundo plano (enumerar pode demorar no Windows/Linux).
    pub fn refresh_outputs(&mut self, cx: &mut Context<Self>) {
        if self.audio_out.refreshing {
            return;
        }
        self.audio_out.refreshing = true;
        let task = cx.background_executor().spawn(async { output::list_devices() });
        cx.spawn(async move |this, cx| {
            let devices = task.await;
            let _ = this.update(cx, |app, cx| {
                app.audio_out.refreshing = false;
                app.audio_out.refreshed = Some(Instant::now());
                app.audio_out.devices = devices;
                app.output_devices_changed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Volta para o dispositivo escolhido quando ele reaparece (ou abre algum, se não havia nenhum).
    fn output_devices_changed(&mut self, cx: &mut Context<Self>) {
        let names: Vec<&str> = self.audio_out.devices.iter().map(|d| d.name.as_str()).collect();
        match (self.playback.output.output(), self.st.output_device.clone()) {
            (None, _) if !names.is_empty() => {
                self.apply_output(cx);
                if let Some(out) = self.playback.output.output() {
                    self.notify_toast(format!("Saída de áudio: {}", out.device));
                }
            }
            (Some(out), Some(wanted)) if out.fell_back && output::match_device(&names, &wanted).is_some() => {
                self.apply_output(cx);
                if self.playback.output.output().is_some_and(|o| !o.fell_back) {
                    self.notify_toast(format!("“{wanted}” voltou · reprodução retomada nele"));
                }
            }
            _ => {}
        }
    }

    pub fn select_output(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        let fell_back = self.playback.output.output().is_none_or(|o| o.fell_back);
        if self.st.output_device == device && !fell_back {
            return;
        }
        self.st.output_device = device;
        self.mark_dirty();
        self.apply_output(cx);
        match (self.playback.output.output(), &self.st.output_device) {
            (Some(out), Some(wanted)) if out.fell_back => {
                self.notify_toast(format!("Não foi possível abrir “{wanted}” · tocando em {}", out.device))
            }
            (Some(out), _) => self.notify_toast(format!("Saída de áudio: {}", out.device)),
            (None, _) => {}
        }
    }

    /// Escolha numa lista de dispositivos; `close` fecha o popover.
    fn pick_output(&mut self, device: Option<String>, close: bool, cx: &mut Context<Self>) {
        if close {
            self.overlays.popover = None;
        }
        self.select_output(device, cx);
    }

    pub fn set_bit_perfect(&mut self, on: bool, cx: &mut Context<Self>) {
        self.st.bit_perfect = on;
        self.mark_dirty();
        self.apply_output(cx);
        self.notify_toast(if on {
            "Modo bit-perfect ligado · controle o volume no DAC ou amplificador"
        } else {
            "Modo bit-perfect desligado"
        });
    }

    /// Reabre a saída com as escolhas atuais e retoma a faixa na mesma posição e estado.
    fn apply_output(&mut self, cx: &mut Context<Self>) {
        let loaded = self.playback.output.is_loaded();
        let resume = self.playback.now.as_ref().filter(|_| loaded).map(|n| (n.track, n.counted));
        let playing = loaded && !self.playback.output.is_paused();
        let pos = self.playback.output.position();
        self.playback.transition = None;
        if let Err(err) = self.playback.output.set_output(self.st.output_device.clone(), self.st.bit_perfect) {
            self.notify_toast(format!("Sem saída de áudio: {err}"));
            cx.notify();
            return;
        }
        if let Some((idx, counted)) = resume {
            if self.is_casting() {
                // Transmitindo, o motor local só guarda a faixa pausada.
                if let Some(media) = self.track(idx).map(|t| t.media()) {
                    let _ = self.playback.output.load(media, pos, true, self.gain_for(idx));
                }
            } else {
                self.start_track(idx, pos, !playing, cx);
                if let Some(n) = &mut self.playback.now
                    && n.track == idx
                {
                    n.counted = counted;
                }
            }
        }
        cx.notify();
    }

    /// Chamado a cada `tick`: dispositivo perdido e releitura periódica da lista.
    pub(super) fn output_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        if self.playback.output.take_device_lost() {
            let before = self.playback.output.output().map(|o| o.device.clone());
            self.apply_output(cx);
            match self.playback.output.output() {
                Some(out) if out.fell_back || Some(&out.device) != before.as_ref() => {
                    self.notify_toast(format!("Saída de áudio desconectada — usando {}", out.device))
                }
                _ => {}
            }
            self.refresh_outputs(cx);
            changed = true;
        }
        let visible = self.overlays.popover == Some(Popover::Output) || self.browse.page == Page::Settings;
        let waiting = self.playback.output.output().is_none_or(|o| o.fell_back);
        if (visible || waiting) && self.audio_out.refreshed.is_none_or(|t| t.elapsed() > REFRESH_EVERY) {
            self.refresh_outputs(cx);
        }
        changed
    }

    /// Selo do formato de saída para a tela Tocando agora, ex.: "Saída: 96 kHz · bit-perfect".
    pub fn output_label(&self) -> Option<String> {
        if self.is_casting() {
            return None;
        }
        let out = self.playback.output.output()?;
        let khz = out.sample_rate as f32 / 1000.0;
        let rate = if out.sample_rate.is_multiple_of(1000) { format!("{khz:.0} kHz") } else { format!("{khz:.1} kHz") };
        Some(match (self.st.bit_perfect, self.playback.output.is_bit_perfect_now()) {
            (true, true) => format!("Saída: {rate} · bit-perfect"),
            (true, false) if self.playback.output.is_loaded() => format!("Saída: {rate} · reamostrado"),
            _ => format!("Saída: {rate}"),
        })
    }

    /// Linhas de dispositivos (compartilhadas pelo popover e pelo card dos ajustes).
    fn output_rows(&self, prefix: &'static str, close: bool, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let out = self.playback.output.output();
        let wanted = self.st.output_device.clone();
        let format = out.map(output::describe).unwrap_or_default();
        let default_name = self.audio_out.devices.iter().find(|d| d.is_default).map(|d| d.name.clone());
        let mut rows = Vec::new();

        let system_active = wanted.is_none();
        let detail = match (&default_name, system_active) {
            (Some(n), true) => format!("{n} · {format}"),
            (Some(n), false) => n.clone(),
            (None, true) => format,
            (None, false) => "Segue o dispositivo escolhido no sistema".into(),
        };
        rows.push(
            picker_row((prefix, 0usize), Icon::Volume2, "Padrão do sistema", detail, system_active, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_output(None, close, cx)))
                .into_any_element(),
        );

        let mut devices = self.audio_out.devices.clone();
        if let Some(w) = &wanted
            && output::match_device(&devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), w).is_none()
        {
            devices.insert(0, DeviceEntry { name: w.clone(), is_default: false });
        }
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        let chosen = wanted.as_deref().and_then(|w| output::match_device(&names, w));
        for (i, device) in devices.iter().enumerate() {
            let active = chosen == Some(i);
            let missing = active && out.is_none_or(|o| o.fell_back);
            let detail = if missing {
                "Desconectado · usando o padrão do sistema".to_string()
            } else if active {
                out.map(output::describe).unwrap_or_default()
            } else if device.is_default {
                "Padrão do sistema".to_string()
            } else {
                "Dispositivo de saída".to_string()
            };
            let name = device.name.clone();
            rows.push(
                picker_row((prefix, i + 1), Icon::Volume1, device.name.clone(), detail, active, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_output(Some(name.clone()), close, cx)))
                    .into_any_element(),
            );
        }
        if self.audio_out.devices.is_empty() {
            rows.push(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child(if self.audio_out.refreshing {
                        "Procurando dispositivos…"
                    } else {
                        "Nenhum dispositivo encontrado."
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    fn bit_perfect_row(&self, id: &'static str, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.st.bit_perfect;
        switch_row(
            id,
            "Modo bit-perfect",
            "Envia as amostras intactas, na taxa original de cada faixa. Desliga equalizador, \
             normalização, crossfade (gapless continua), velocidade e volume digital — o volume \
             fica em 100% e deve ser ajustado no DAC ou amplificador.",
            on,
            theme,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.set_bit_perfect(!on, cx)))
    }

    // ───────────────────────────── popover ─────────────────────────────

    pub(super) fn render_output_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        popover_list("output-panel", 40.0, 320.0, "Saída de áudio", theme)
            .children(self.output_rows("out-pop", true, theme, cx))
            .child(separator(theme))
            .child(div().px(px(10.0)).py(px(6.0)).child(self.bit_perfect_row("out-pop-bp", theme, cx)))
            .into_any_element()
    }

    // ───────────────────────────── ajustes ─────────────────────────────

    pub(super) fn render_output_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let status = match (self.playback.output.output(), &self.playback.output.device_error) {
            (Some(out), _) => {
                let mut s = format!("Em uso: {} · {} · {} canais", out.device, output::describe(out), out.channels);
                if self.st.bit_perfect {
                    s.push_str(if self.playback.output.is_bit_perfect_now() {
                        " · bit-perfect"
                    } else if self.playback.output.is_loaded() {
                        " · o dispositivo não aceita a taxa desta faixa (reamostrando)"
                    } else {
                        ""
                    });
                }
                s
            }
            (None, Some(err)) => format!("Sem saída de áudio: {err}"),
            (None, None) => "Sem saída de áudio".into(),
        };
        card(theme)
            .child(
                div().flex().items_center().justify_between().child(card_title("Saída de áudio")).child(
                    pill_button("out-refresh", Some(Icon::Refresh), "Atualizar", false, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_outputs(cx))),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(4.0))
                    .rounded(px(12.0))
                    .bg(theme.glass_strong)
                    .children(self.output_rows("out-set", false, theme, cx)),
            )
            .child(hint(status, theme))
            .child(self.bit_perfect_row("out-set-bp", theme, cx))
            .child(div().text_size(px(12.0)).text_color(theme.text_faint).child(PLATFORM_NOTE))
            .into_any_element()
    }
}

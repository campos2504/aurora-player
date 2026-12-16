//! Transmissão para Chromecast no player: desvios da reprodução local enquanto há uma sessão
//! ativa (chamados por ganchos curtos em `mod.rs`) e o popover de escolha do dispositivo.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, div, prelude::*, px};

use super::player_bar::BAR_H;
use super::theme::Theme;
use super::widgets::{icon, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::cast::device::{http_base, local_ip_for};
use crate::cast::server::{content_type, image_type};
use crate::cast::{CastSession, Command, Device, Event, LoadRequest, PlayerState};

impl Aurora {
    pub fn is_casting(&self) -> bool {
        self.cast.session.is_some()
    }

    /// "Transmitindo para <nome>" (ou "Conectando…") enquanto houver sessão.
    pub fn cast_label(&self) -> Option<String> {
        self.cast.session.as_ref().map(|s| {
            if s.connected {
                format!("Transmitindo para {}", s.device.name)
            } else {
                format!("Conectando a {}…", s.device.name)
            }
        })
    }

    /// Volume do aparelho, para o slider da barra enquanto transmite.
    pub fn cast_volume(&self) -> Option<f32> {
        self.cast.session.as_ref().map(|s| if s.muted { 0.0 } else { s.volume })
    }

    pub fn open_cast_menu(&mut self) {
        if let Err(err) = self.cast.ensure_discovery() {
            log::error!("cast: mDNS indisponível: {err:#}");
            self.notify_toast(format!("Não foi possível procurar dispositivos: {err}"));
        }
        self.toggle_popover(Popover::Cast);
    }

    /// Começa a transmitir para `device`, levando a faixa atual na mesma posição.
    pub fn cast_connect(&mut self, device: Device, cx: &mut Context<Self>) {
        if self.cast.session.as_ref().is_some_and(|s| s.device.id == device.id) {
            return;
        }
        let Some(local_ip) = local_ip_for(device.addr.ip()) else {
            self.notify_toast(format!("Sem rota de rede até {}", device.name));
            return;
        };
        if let Err(err) = self.cast.ensure_server(local_ip) {
            self.notify_toast(format!("Não foi possível iniciar o servidor de mídia: {err}"));
            return;
        }
        let was_playing = self.is_playing();
        let pos = Duration::from_millis(self.position_ms());
        // Troca de aparelho: encerra a sessão anterior sem voltar a tocar aqui.
        if let Some(mut old) = self.cast.session.take() {
            old.send(Command::Stop);
        }
        self.engine.pause();
        self.cast.session = Some(CastSession::connect(device, local_ip));
        if let Some(idx) = self.now.as_ref().map(|n| n.track) {
            let counted = self.now.as_ref().is_some_and(|n| n.counted);
            self.start_track(idx, pos, !was_playing, cx);
            if let Some(n) = &mut self.now
                && n.track == idx
            {
                n.counted = counted;
            }
        }
        self.cast_sync_media();
        cx.notify();
    }

    /// Encerra a transmissão; com `resume`, a faixa fica carregada aqui, pausada na mesma posição.
    pub fn cast_disconnect(&mut self, resume: bool, cx: &mut Context<Self>) {
        let Some(mut session) = self.cast.session.take() else { return };
        let pos = Duration::from_millis(session.position_ms());
        session.send(Command::Stop);
        drop(session);
        // Sem sessão, nada fica exposto na rede: o servidor para (e é recriado na próxima).
        if let Some(server) = self.cast.server.take() {
            server.clear();
        }
        if resume && let Some((idx, counted)) = self.now.as_ref().map(|n| (n.track, n.counted)) {
            self.start_track(idx, pos, true, cx);
            if let Some(n) = &mut self.now
                && n.track == idx
            {
                n.counted = counted;
            }
        }
        self.sync_media_playback();
        cx.notify();
    }

    /// `start_track` durante a transmissão: manda a faixa para o aparelho. `false` se não transmite.
    pub(super) fn cast_start_track(&mut self, idx: usize, start: Duration, paused: bool, cx: &mut Context<Self>) -> bool {
        if self.cast.session.is_none() {
            return false;
        }
        let Some(track) = self.library.tracks.get(idx).cloned() else { return true };
        // Faixas de CUE (trecho de um arquivo) e DSD precisariam de transcodificação.
        let mime = if track.is_cue() { None } else { content_type(&track.path) };
        let (Some(mime), Some(server)) = (mime, self.cast.server.clone()) else {
            // Sem transcodificação: formatos que o receptor não lê são pulados.
            self.notify_toast("Formato não suportado no Chromecast");
            self.failures += 1;
            if self.failures < 5
                && let Some(next) = self.queue.next(true)
            {
                self.start_track(next, Duration::ZERO, paused, cx);
            }
            cx.notify();
            return true;
        };

        // A faixa também fica carregada (pausada) no motor local: os controles seguem coerentes
        // e, ao parar a transmissão, a reprodução retoma daqui. Sem gapless/crossfade locais.
        self.transition = None;
        if let Err(err) = self.engine.load(&track, start, true, self.gain_for(idx)) {
            log::warn!("cast: motor local não carregou {}: {err:#}", track.path.display());
        }

        let token = server.serve(&track.path, mime, track.cover.as_deref());
        let Some(session) = self.cast.session.as_mut() else { return true };
        let base = http_base(session.local_ip, server.port());
        let cover_url =
            track.cover.as_deref().filter(|c| image_type(c).is_some()).map(|_| format!("{base}/t/{token}/cover"));
        session.send(Command::Load(Box::new(LoadRequest {
            url: format!("{base}/t/{token}/audio"),
            content_type: mime.to_string(),
            title: track.title.clone(),
            artist: track.display_artist().to_string(),
            album: track.display_album().to_string(),
            cover_url,
            duration_secs: (track.duration_ms > 0).then(|| track.duration_ms as f64 / 1000.0),
            start_secs: start.as_secs_f64(),
            autoplay: !paused,
        })));

        self.became_current(idx, start, !paused, cx);
        true
    }

    pub(super) fn cast_toggle_play(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(idx) = self.now.as_ref().map(|n| n.track) else { return false };
        let Some(session) = &mut self.cast.session else { return false };
        if session.is_playing() {
            session.send(Command::Pause);
        } else if session.state == PlayerState::Idle {
            // Nada carregado no aparelho (fim da fila ou mídia encerrada lá): recarrega.
            let pos = Duration::from_millis(session.position_ms());
            self.start_track(idx, pos, false, cx);
        } else {
            session.send(Command::Play);
        }
        self.cast_sync_media();
        cx.notify();
        true
    }

    pub(super) fn cast_previous(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(session) = &mut self.cast.session else { return false };
        if session.position_ms() > 3000 {
            session.send(Command::Seek(0.0));
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn cast_stop(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(session) = &mut self.cast.session else { return false };
        session.send(Command::Pause);
        session.send(Command::Seek(0.0));
        self.cast_sync_media();
        cx.notify();
        true
    }

    pub(super) fn cast_seek_fraction(&mut self, f: f32) -> bool {
        if self.cast.session.is_none() {
            return false;
        }
        let duration = self.cast_duration_ms();
        if let Some(session) = &mut self.cast.session {
            session.send(Command::Seek(duration as f64 * f.clamp(0.0, 1.0) as f64 / 1000.0));
        }
        self.cast_sync_media();
        true
    }

    pub(super) fn cast_seek_by(&mut self, secs: f64) -> bool {
        if self.cast.session.is_none() {
            return false;
        }
        let max = self.cast_duration_ms() as f64 / 1000.0 - 0.5;
        if let Some(session) = &mut self.cast.session {
            let pos = session.position_ms() as f64 / 1000.0 + secs;
            session.send(Command::Seek(pos.clamp(0.0, max.max(0.0))));
        }
        self.cast_sync_media();
        true
    }

    pub(super) fn cast_seek_to(&mut self, pos: Duration) -> bool {
        if self.cast.session.is_none() {
            return false;
        }
        let max = match self.cast_duration_ms() {
            0 => f64::MAX,
            d => (d as f64 / 1000.0 - 0.5).max(0.0),
        };
        if let Some(session) = &mut self.cast.session {
            session.send(Command::Seek(pos.as_secs_f64().min(max)));
        }
        self.cast_sync_media();
        true
    }

    pub(super) fn cast_set_volume(&mut self, v: f32) -> bool {
        let Some(session) = &mut self.cast.session else { return false };
        session.send(Command::SetVolume(v.clamp(0.0, 1.0)));
        true
    }

    pub(super) fn cast_toggle_mute(&mut self) -> bool {
        let Some(session) = &mut self.cast.session else { return false };
        let muted = !session.muted;
        session.send(Command::SetMuted(muted));
        true
    }

    /// Atualiza o "Now Playing" do sistema com o estado do aparelho. `false` se não transmite.
    pub(super) fn cast_sync_media(&mut self) -> bool {
        let Some(session) = &self.cast.session else { return false };
        let playing = Some(session.is_playing());
        let pos = Duration::from_millis(session.position_ms());
        if let Some(media) = &mut self.media {
            media.set_playback(playing, pos);
        }
        true
    }

    fn cast_duration_ms(&self) -> u64 {
        let device = self.cast.session.as_ref().and_then(|s| s.duration_ms).filter(|d| *d > 0);
        device.or_else(|| self.current_track().map(|t| t.duration_ms)).unwrap_or(0)
    }

    /// Chamado a cada `tick`: descoberta, estado do aparelho, fim de faixa e quedas de conexão.
    pub(super) fn cast_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let (mut changed, removed) = self.cast.poll_discovery();
        let Some(session) = &mut self.cast.session else { return changed };
        if removed.contains(&session.device.id) {
            let name = session.device.name.clone();
            self.notify_toast(format!("{name} saiu da rede · reprodução voltou para este computador"));
            self.cast_disconnect(true, cx);
            return true;
        }

        let events = session.poll();
        if session.state == PlayerState::Playing {
            self.failures = 0;
        }
        // O timer de sono pausa o motor local no `tick`; aqui pausa também o aparelho.
        if let Some(SleepTimer::At(at)) = self.sleep
            && Instant::now() >= at
            && session.is_playing()
        {
            session.send(Command::Pause);
        }
        let name = session.device.name.clone();
        for ev in events {
            changed = true;
            match ev {
                Event::Connected => self.notify_toast(format!("Transmitindo para {name}")),
                Event::Finished => self.on_track_end(cx),
                Event::Failed(reason) => {
                    let title = self.current_track().map(|t| t.title.clone()).unwrap_or_default();
                    self.notify_toast(format!("Não foi possível tocar “{title}”: {reason}"));
                    self.failures += 1;
                    if self.failures < 5
                        && let Some(next) = self.queue.next(true)
                    {
                        self.start_track(next, Duration::ZERO, false, cx);
                    }
                }
                Event::Disconnected(err) => {
                    let was_connected = self.cast.session.as_ref().is_some_and(|s| s.connected);
                    self.notify_toast(match (err, was_connected) {
                        (Some(e), true) => format!("Transmissão para {name} interrompida: {e}"),
                        (Some(e), false) => format!("Não foi possível conectar a {name}: {e}"),
                        (None, _) => format!("Transmissão para {name} encerrada"),
                    });
                    self.cast_disconnect(true, cx);
                    break;
                }
                Event::Status { .. } | Event::Volume { .. } => {}
            }
        }
        changed
    }

    // ───────────────────────────── popover ─────────────────────────────

    pub(super) fn render_cast(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = self.cast.session.as_ref().map(|s| (s.device.clone(), s.connected));
        let mut devices = self.cast.devices.clone();
        if let Some((d, _)) = &current
            && !devices.iter().any(|x| x.id == d.id)
        {
            devices.insert(0, d.clone());
        }

        let mut list = div()
            .id("cast-panel")
            .absolute()
            .bottom(px(BAR_H + 26.0))
            .right(px(196.0))
            .w(px(290.0))
            .p(px(8.0))
            .rounded(px(20.0))
            .bg(theme.menu)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(soft_shadow())
            .occlude()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_faint)
                    .child("TRANSMITIR PARA"),
            );

        list = list.child(
            device_row("cast-local", Icon::Volume2, "Este computador", "Saída de áudio local", current.is_none(), theme)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.popover = None;
                    this.cast_disconnect(true, cx);
                })),
        );

        for (i, device) in devices.into_iter().enumerate() {
            let state = current.as_ref().filter(|(d, _)| d.id == device.id).map(|(_, connected)| *connected);
            let detail = match state {
                Some(true) => "Transmitindo".to_string(),
                Some(false) => "Conectando…".to_string(),
                None if device.model.is_empty() => "Google Cast".to_string(),
                None => device.model.clone(),
            };
            let name = device.name.clone();
            list = list.child(device_row(("cast-dev", i), Icon::Cast, name, detail, state.is_some(), theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.popover = None;
                    this.cast_connect(device.clone(), cx);
                }),
            ));
        }

        if self.cast.devices.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .child(div().text_size(px(13.0)).text_color(theme.text_muted).child("Procurando dispositivos…"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child("O Chromecast precisa estar na mesma rede que este computador."),
                    ),
            );
        }

        if current.is_some() {
            let hover = gpui::hsla(0.0, 0.7, 0.5, 0.18);
            list = list.child(div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(theme.border)).child(
                div()
                    .id("cast-stop")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.danger)
                    .hover(move |s| s.bg(hover))
                    .child(icon(Icon::X, 15.0, theme.danger))
                    .child("Parar transmissão")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.popover = None;
                        this.cast_disconnect(true, cx);
                    })),
            );
        }
        list.into_any_element()
    }

    /// Selo "Transmitindo para …" da tela Tocando agora.
    pub fn cast_chip(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let label = self.cast_label()?;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(3.0))
                .rounded_full()
                .bg(theme.accent_alpha(0.16))
                .border_1()
                .border_color(theme.accent_alpha(0.4))
                .text_size(px(11.0))
                .text_color(theme.accent)
                .child(icon(Icon::Cast, 12.0, theme.accent))
                .child(label),
        )
    }
}

fn device_row(
    id: impl Into<ElementId>,
    ic: Icon,
    name: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.glass_active;
    let color = if active { theme.accent } else { theme.text_muted };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(44.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon(ic, 16.0, color))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.0))
                        .when(active, |el| el.text_color(theme.accent).font_weight(FontWeight::SEMIBOLD))
                        .child(name.into()),
                )
                .child(div().truncate().text_size(px(11.0)).text_color(theme.text_faint).child(detail.into())),
        )
        .when(active, |el| el.child(icon(Icon::Check, 14.0, theme.accent)))
}

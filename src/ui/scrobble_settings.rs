//! Scrobbling na interface: acompanha a faixa atual, envia para ListenBrainz/Last.fm no segundo
//! plano (com a fila offline) e desenha o card "Scrobbling" dos ajustes.

use std::time::Instant;

use gpui::{AnyElement, Context, Entity, Focusable, FontWeight, MouseButton, Subscription, div, prelude::*, px};

use super::input::{InputStyle, TextInput, TextInputEvent};
use super::pages::switch;
use super::theme::Theme;
use super::widgets::{icon, pill_button, plural};
use super::*;
use crate::assets::Icon;
use crate::online::now_secs;
use crate::scrobble::lastfm::{self, AppKey};
use crate::scrobble::{PlayTracker, Scrobble, ScrobbleQueue, SendError, Service, TrackInfo, listenbrainz, secrets};

#[derive(Default)]
pub struct ScrobbleState {
    tracker: Option<PlayTracker>,
    /// A reprodução atual ainda não começou de fato (faixa retomada pausada).
    waiting_start: bool,
    now_playing_pending: bool,
    queue: ScrobbleQueue,
    /// Segredos lidos do cofre (carregados no segundo plano ao abrir).
    loaded: bool,
    lb_token: Option<String>,
    lfm_session: Option<String>,
    /// Shared secret do Last.fm informado pelo usuário (par da API key dos ajustes).
    lfm_custom_secret: Option<String>,
    /// Token do Last.fm esperando a aprovação no navegador.
    lfm_token: Option<String>,
    lb_checking: bool,
    lfm_busy: bool,
    sending: [bool; 2],
    one_by_one: [bool; 2],
    needs_reconnect: [bool; 2],
    last_error: [Option<String>; 2],
    lb_input: Option<Entity<TextInput>>,
    lfm_key_input: Option<Entity<TextInput>>,
    lfm_secret_input: Option<Entity<TextInput>>,
    _subs: Vec<Subscription>,
}

fn slot(s: Service) -> usize {
    match s {
        Service::ListenBrainz => 0,
        Service::LastFm => 1,
    }
}

impl ScrobbleState {
    fn connected(&self, s: Service) -> bool {
        match s {
            Service::ListenBrainz => self.lb_token.is_some(),
            Service::LastFm => self.lfm_session.is_some(),
        }
    }
}

impl Aurora {
    fn lastfm_key(&self) -> Option<AppKey> {
        AppKey::resolve(&self.st.scrobble.lastfm_api_key, self.scrobble.lfm_custom_secret.as_deref())
    }

    /// Lê os segredos no segundo plano (o cofre pode demorar ou pedir desbloqueio).
    pub(super) fn scrobble_init(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            (
                secrets::get(secrets::LISTENBRAINZ_TOKEN),
                secrets::get(secrets::LASTFM_SESSION),
                secrets::get(secrets::LASTFM_SECRET),
            )
        });
        cx.spawn(async move |this, cx| {
            let (lb, lfm, secret) = task.await;
            let _ = this.update(cx, |app, cx| {
                let s = &mut app.scrobble;
                s.lb_token = lb;
                s.lfm_session = lfm;
                s.lfm_custom_secret = secret;
                s.loaded = true;
                app.scrobble_pump(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Uma faixa virou a atual: começa a acompanhar a reprodução dela.
    pub(super) fn scrobble_track_started(&mut self, idx: usize) {
        let info = self.library.tracks.get(idx).and_then(TrackInfo::from_track);
        let s = &mut self.scrobble;
        s.tracker = info.map(|i| PlayTracker::new(i, now_secs()));
        s.waiting_start = true;
        s.now_playing_pending = s.tracker.is_some();
    }

    /// Chamado a cada tick: soma o tempo ouvido e dispara "tocando agora" e o scrobble.
    pub(super) fn scrobble_tick(&mut self, playing: bool, cx: &mut Context<Self>) {
        if self.scrobble.tracker.is_none() {
            return;
        }
        let pos = self.position_ms();
        let s = &mut self.scrobble;
        let Some(tracker) = s.tracker.as_mut() else { return };
        if playing && s.waiting_start {
            s.waiting_start = false;
            if tracker.listened_ms() == 0 {
                tracker.started_at = now_secs();
            }
        }
        let done = tracker.tick(pos, playing);
        if playing && s.now_playing_pending && s.loaded {
            s.now_playing_pending = false;
            let info = tracker.track.clone();
            self.scrobble_now_playing(info, cx);
        }
        if let Some(item) = done {
            self.scrobble_submit(item, cx);
        }
    }

    fn scrobble_now_playing(&mut self, info: TrackInfo, cx: &mut Context<Self>) {
        if !self.st.scrobble.now_playing {
            return;
        }
        let lb = self.scrobble.lb_token.clone().filter(|_| !self.scrobble.needs_reconnect[0]);
        let lfm =
            self.scrobble.lfm_session.clone().filter(|_| !self.scrobble.needs_reconnect[1]).zip(self.lastfm_key());
        if lb.is_none() && lfm.is_none() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let lb = lb.map(|token| listenbrainz::playing_now(&token, &info));
            let lfm = lfm.map(|(sk, key)| lastfm::update_now_playing(&key, &sk, &info));
            (lb, lfm)
        });
        cx.spawn(async move |this, cx| {
            let (lb, lfm) = task.await;
            let _ = this.update(cx, |app, cx| {
                for (service, result) in [(Service::ListenBrainz, lb), (Service::LastFm, lfm)] {
                    match result {
                        Some(Err(SendError::Auth(msg))) => app.scrobble_auth_failed(service, msg, cx),
                        Some(Err(err)) => log::info!("scrobble: “tocando agora” no {} falhou: {err}", service.name()),
                        _ => {}
                    }
                }
            });
        })
        .detach();
    }

    fn scrobble_submit(&mut self, item: Scrobble, cx: &mut Context<Self>) {
        let mut queued = false;
        for service in Service::ALL {
            if self.scrobble.connected(service) {
                self.scrobble.queue.push(service, item.clone());
                queued = true;
            }
        }
        if queued {
            self.scrobble.queue.save();
            self.scrobble_pump(cx);
        }
    }

    /// Envia o próximo lote de cada serviço conectado (um envio por serviço de cada vez).
    fn scrobble_pump(&mut self, cx: &mut Context<Self>) {
        if !self.scrobble.loaded {
            return;
        }
        let now = Instant::now();
        for service in Service::ALL {
            let i = slot(service);
            let s = &mut self.scrobble;
            if !s.connected(service) || s.sending[i] || s.needs_reconnect[i] || !s.queue.ready(service, now) {
                continue;
            }
            if service == Service::LastFm
                && s.queue.prune_older_than(service, now_secs().saturating_sub(lastfm::MAX_AGE_SECS)) > 0
            {
                s.queue.save();
            }
            if s.queue.len(service) == 0 {
                s.one_by_one[i] = false;
                continue;
            }
            let max = if s.one_by_one[i] {
                1
            } else if service == Service::LastFm {
                lastfm::BATCH
            } else {
                listenbrainz::BATCH
            };
            let batch = s.queue.batch(service, max);
            let task = match service {
                Service::ListenBrainz => {
                    let Some(token) = s.lb_token.clone() else { continue };
                    let items = batch.clone();
                    cx.background_executor().spawn(async move { listenbrainz::submit_listens(&token, &items) })
                }
                Service::LastFm => {
                    let (Some(sk), Some(key)) = (s.lfm_session.clone(), self.lastfm_key()) else { continue };
                    let items = batch.clone();
                    cx.background_executor().spawn(async move { lastfm::scrobble(&key, &sk, &items) })
                }
            };
            self.scrobble.sending[i] = true;
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let retry_in = this
                    .update(cx, |app, cx| {
                        app.scrobble.sending[i] = false;
                        let delay = app.scrobble_sent(service, batch, result, cx);
                        cx.notify();
                        delay
                    })
                    .ok()
                    .flatten();
                if let Some(delay) = retry_in {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |app, cx| app.scrobble_pump(cx));
                }
            })
            .detach();
        }
    }

    /// Trata o resultado de um envio; devolve a espera até a próxima tentativa, se houver.
    fn scrobble_sent(
        &mut self,
        service: Service,
        batch: Vec<Scrobble>,
        result: Result<(), SendError>,
        cx: &mut Context<Self>,
    ) -> Option<std::time::Duration> {
        let i = slot(service);
        match result {
            Ok(()) => {
                self.scrobble.last_error[i] = None;
                self.scrobble.queue.ack(service, &batch);
                self.scrobble.queue.save();
                self.scrobble_pump(cx);
                None
            }
            Err(SendError::Retry(msg)) => {
                log::warn!("scrobble: {} indisponível: {msg}", service.name());
                self.scrobble.last_error[i] = Some(msg);
                Some(self.scrobble.queue.failed(service, Instant::now()))
            }
            Err(SendError::Auth(msg)) => {
                self.scrobble_auth_failed(service, msg, cx);
                None
            }
            Err(SendError::Rejected(msg)) => {
                if batch.len() > 1 {
                    // Um item ruim não derruba o lote inteiro: passa a enviar um por vez.
                    self.scrobble.one_by_one[i] = true;
                } else {
                    log::warn!(
                        "scrobble: {} recusou {:?}: {msg}",
                        service.name(),
                        batch.first().map(|s| &s.track.title)
                    );
                    self.scrobble.queue.ack(service, &batch);
                    self.scrobble.queue.save();
                }
                self.scrobble.last_error[i] = Some(msg);
                self.scrobble_pump(cx);
                None
            }
        }
    }

    /// Token/sessão recusados: para de enviar (a fila fica guardada) até o usuário reconectar.
    fn scrobble_auth_failed(&mut self, service: Service, msg: String, cx: &mut Context<Self>) {
        log::warn!("scrobble: autenticação no {} falhou: {msg}", service.name());
        let i = slot(service);
        if !self.scrobble.needs_reconnect[i] {
            self.scrobble.needs_reconnect[i] = true;
            self.notify_toast(format!("Reconecte o {}", service.name()));
        }
        self.scrobble.last_error[i] = Some(msg);
        cx.notify();
    }

    fn scrobble_send_now(&mut self, cx: &mut Context<Self>) {
        let pending = self.scrobble.queue.total();
        if pending == 0 {
            self.notify_toast("Nenhum scrobble pendente");
            return;
        }
        self.scrobble.queue.reset_backoff();
        self.scrobble_pump(cx);
        self.notify_toast(format!("Enviando {}…", plural(pending, "scrobble", "scrobbles")));
    }

    // ───────────────────────────── ListenBrainz ─────────────────────────────

    fn listenbrainz_connect(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.scrobble.lb_input.clone() else { return };
        let token = input.read(cx).text().trim().to_string();
        if token.is_empty() {
            self.notify_toast("Cole o token do ListenBrainz primeiro");
            return;
        }
        if self.scrobble.lb_checking {
            return;
        }
        self.scrobble.lb_checking = true;
        let check = token.clone();
        let task = cx.background_executor().spawn(async move { listenbrainz::validate_token(&check) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.scrobble.lb_checking = false;
                match result {
                    Ok(Some(user)) => {
                        let stored = token.clone();
                        cx.background_executor()
                            .spawn(async move { secrets::set(secrets::LISTENBRAINZ_TOKEN, Some(&stored)) })
                            .detach();
                        app.scrobble.lb_token = Some(token);
                        app.scrobble.needs_reconnect[0] = false;
                        app.scrobble.last_error[0] = None;
                        app.notify_toast(format!("ListenBrainz conectado como {user}"));
                        app.st.scrobble.listenbrainz_user = Some(user);
                        app.scrobble.lb_input = None;
                        app.mark_dirty();
                        app.scrobble_pump(cx);
                    }
                    Ok(None) => app.notify_toast("Token do ListenBrainz inválido"),
                    Err(err) => app.notify_toast(format!("Sem conexão com o ListenBrainz: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn listenbrainz_disconnect(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.scrobble;
        s.lb_token = None;
        s.needs_reconnect[0] = false;
        s.last_error[0] = None;
        s.queue.clear(Service::ListenBrainz);
        s.queue.save();
        self.st.scrobble.listenbrainz_user = None;
        self.mark_dirty();
        cx.background_executor().spawn(async { secrets::set(secrets::LISTENBRAINZ_TOKEN, None) }).detach();
    }

    // ───────────────────────────── Last.fm ─────────────────────────────

    fn lastfm_connect(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.lastfm_key() else { return };
        if self.scrobble.lfm_busy {
            return;
        }
        self.scrobble.lfm_busy = true;
        let k = key.clone();
        let task = cx.background_executor().spawn(async move { lastfm::get_token(&k) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.scrobble.lfm_busy = false;
                match result {
                    Ok(token) => {
                        cx.open_url(&key.auth_url(&token));
                        app.scrobble.lfm_token = Some(token);
                        app.notify_toast("Autorize o Aurora no navegador e clique em “Concluir conexão”");
                    }
                    Err(err) => app.notify_toast(format!("Não foi possível falar com o Last.fm: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn lastfm_finish(&mut self, cx: &mut Context<Self>) {
        let (Some(key), Some(token)) = (self.lastfm_key(), self.scrobble.lfm_token.clone()) else { return };
        if self.scrobble.lfm_busy {
            return;
        }
        self.scrobble.lfm_busy = true;
        let task = cx.background_executor().spawn(async move { lastfm::get_session(&key, &token) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.scrobble.lfm_busy = false;
                match result {
                    Ok((user, sk)) => {
                        let stored = sk.clone();
                        cx.background_executor()
                            .spawn(async move { secrets::set(secrets::LASTFM_SESSION, Some(&stored)) })
                            .detach();
                        let s = &mut app.scrobble;
                        s.lfm_session = Some(sk);
                        s.lfm_token = None;
                        s.needs_reconnect[1] = false;
                        s.last_error[1] = None;
                        app.notify_toast(format!("Last.fm conectado como {user}"));
                        app.st.scrobble.lastfm_user = Some(user);
                        app.mark_dirty();
                        app.scrobble_pump(cx);
                    }
                    Err(SendError::Rejected(_)) => app.notify_toast(
                        "O Last.fm ainda não recebeu a autorização. Autorize no navegador e tente de novo.",
                    ),
                    Err(SendError::Auth(_)) => {
                        app.scrobble.lfm_token = None;
                        app.notify_toast("A autorização do Last.fm expirou. Conecte de novo.");
                    }
                    Err(err) => app.notify_toast(format!("Não foi possível falar com o Last.fm: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn lastfm_disconnect(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.scrobble;
        s.lfm_session = None;
        s.lfm_token = None;
        s.needs_reconnect[1] = false;
        s.last_error[1] = None;
        s.queue.clear(Service::LastFm);
        s.queue.save();
        self.st.scrobble.lastfm_user = None;
        self.mark_dirty();
        cx.background_executor().spawn(async { secrets::set(secrets::LASTFM_SESSION, None) }).detach();
    }

    fn lastfm_save_key(&mut self, cx: &mut Context<Self>) {
        let read = |e: &Option<Entity<TextInput>>, cx: &Context<Self>| {
            e.as_ref().map(|i| i.read(cx).text().trim().to_string()).unwrap_or_default()
        };
        let key = read(&self.scrobble.lfm_key_input, cx);
        let secret = read(&self.scrobble.lfm_secret_input, cx);
        if key.is_empty() != secret.is_empty() {
            self.notify_toast("Informe a API key e o shared secret");
            return;
        }
        self.st.scrobble.lastfm_api_key = key;
        let stored = (!secret.is_empty()).then(|| secret.clone());
        self.scrobble.lfm_custom_secret = stored.clone();
        cx.background_executor().spawn(async move { secrets::set(secrets::LASTFM_SECRET, stored.as_deref()) }).detach();
        self.scrobble.lfm_key_input = None;
        self.scrobble.lfm_secret_input = None;
        self.mark_dirty();
        self.notify_toast(if self.lastfm_key().is_some() {
            "API key do Last.fm salva"
        } else {
            "API key do Last.fm removida"
        });
    }

    // ───────────────────────────── card ─────────────────────────────

    /// Campo de texto criado sob demanda (Enter dispara `on_confirm`).
    fn scrobble_input(
        &mut self,
        which: fn(&mut ScrobbleState) -> &mut Option<Entity<TextInput>>,
        placeholder: &'static str,
        on_confirm: fn(&mut Aurora, &mut Context<Aurora>),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style = InputStyle::from_theme(theme);
        let input = match which(&mut self.scrobble).clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| TextInput::new(placeholder, style, cx));
                let sub = cx.subscribe(&input, move |this, _, ev: &TextInputEvent, cx| {
                    if *ev == TextInputEvent::Confirm {
                        on_confirm(this, cx);
                        cx.notify();
                    }
                });
                self.scrobble._subs.push(sub);
                *which(&mut self.scrobble) = Some(input.clone());
                input
            }
        };
        input.update(cx, |i, _| i.set_style(style));
        let focus_target = input.clone();
        div()
            .id(placeholder)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(36.0))
            .px(px(12.0))
            .rounded(px(10.0))
            .bg(theme.glass_strong)
            .border_1()
            .border_color(theme.border)
            .cursor_text()
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus_target.focus_handle(cx), cx);
                cx.stop_propagation();
            })
            .child(input)
            .into_any_element()
    }

    pub(super) fn render_scrobble_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let muted = |text: String| div().text_size(px(12.0)).text_color(theme.text_muted).child(text);
        let heading = |name: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Wave, 14.0, theme.accent))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(name))
        };
        let status = |s: &ScrobbleState, service: Service, user: &Option<String>| {
            let i = slot(service);
            if s.needs_reconnect[i] {
                format!("Sessão recusada pelo {} — desconecte e conecte de novo", service.name())
            } else {
                let user = user.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| "usuário".into());
                let mut text = format!("Conectado como {user}");
                if let Some(err) = &s.last_error[i] {
                    text.push_str(&format!(" · último erro: {err}"));
                }
                text
            }
        };

        // ListenBrainz
        let mut lb = div().flex().flex_col().gap(px(8.0)).child(heading("ListenBrainz"));
        if !self.scrobble.loaded {
            lb = lb.child(muted("Carregando…".into()));
        } else if self.scrobble.lb_token.is_some() {
            lb = lb.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(muted(status(
                        &self.scrobble,
                        Service::ListenBrainz,
                        &self.st.scrobble.listenbrainz_user,
                    ))))
                    .child(pill_button("lb-disconnect", None, "Desconectar", false, theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.listenbrainz_disconnect(cx);
                            cx.notify()
                        },
                    ))),
            );
        } else {
            let field = self.scrobble_input(
                |s| &mut s.lb_input,
                "Token do ListenBrainz",
                Self::listenbrainz_connect,
                theme,
                cx,
            );
            let checking = self.scrobble.lb_checking;
            lb = lb
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(muted("Copie o token do ListenBrainz em".into()))
                        .child(
                            div()
                                .id("lb-link")
                                .text_size(px(12.0))
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child("listenbrainz.org/settings")
                                .on_click(|_, _, cx| cx.open_url(listenbrainz::SETTINGS_URL)),
                        ),
                )
                .child(
                    div().flex().items_center().gap(px(10.0)).child(field).child(
                        pill_button(
                            "lb-connect",
                            None,
                            if checking { "Verificando…" } else { "Conectar" },
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.listenbrainz_connect(cx);
                            cx.notify()
                        })),
                    ),
                );
        }

        // Last.fm
        let mut lfm = div().flex().flex_col().gap(px(8.0)).child(heading("Last.fm"));
        let key = self.lastfm_key();
        let busy = self.scrobble.lfm_busy;
        if !self.scrobble.loaded {
            lfm = lfm.child(muted("Carregando…".into()));
        } else if self.scrobble.lfm_session.is_some() {
            lfm = lfm.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(muted(status(
                        &self.scrobble,
                        Service::LastFm,
                        &self.st.scrobble.lastfm_user,
                    ))))
                    .child(pill_button("lfm-disconnect", None, "Desconectar", false, theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.lastfm_disconnect(cx);
                            cx.notify()
                        },
                    ))),
            );
        } else if key.is_some() && self.scrobble.lfm_token.is_some() {
            lfm = lfm
                .child(muted(
                    "Autorize o Aurora na página do Last.fm que abriu no navegador e depois conclua aqui.".into(),
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .child(
                            pill_button(
                                "lfm-finish",
                                Some(Icon::Check),
                                if busy { "Verificando…" } else { "Concluir conexão" },
                                true,
                                theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.lastfm_finish(cx);
                                cx.notify()
                            })),
                        )
                        .child(pill_button("lfm-cancel", None, "Cancelar", false, theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.scrobble.lfm_token = None;
                                cx.notify()
                            },
                        ))),
                );
        } else if key.is_some() {
            lfm = lfm.child(muted("Abre o site do Last.fm para você autorizar o Aurora.".into())).child(
                div().flex().child(
                    pill_button(
                        "lfm-connect",
                        None,
                        if busy { "Abrindo…" } else { "Conectar ao Last.fm" },
                        true,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lastfm_connect(cx);
                        cx.notify()
                    })),
                ),
            );
        } else {
            lfm = lfm.child(muted("Indisponível nesta versão (configure uma API key)".into()));
        }
        let custom_key = !self.st.scrobble.lastfm_api_key.is_empty();
        if self.scrobble.loaded && self.scrobble.lfm_session.is_none() && (key.is_none() || custom_key) {
            let key_field =
                self.scrobble_input(|s| &mut s.lfm_key_input, "API key do Last.fm", Self::lastfm_save_key, theme, cx);
            let secret_field =
                self.scrobble_input(|s| &mut s.lfm_secret_input, "Shared secret", Self::lastfm_save_key, theme, cx);
            lfm = lfm.child(muted("Avançado: use a sua própria chave (last.fm/api/account/create).".into())).child(
                div().flex().items_center().gap(px(10.0)).child(key_field).child(secret_field).child(
                    pill_button("lfm-save-key", None, "Salvar", false, theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.lastfm_save_key(cx);
                            cx.notify()
                        },
                    )),
                ),
            );
        }

        let pending = self.scrobble.queue.total();
        let pending_label = if pending == 0 {
            "Nenhum scrobble pendente".to_string()
        } else {
            format!("{} na fila", plural(pending, "scrobble pendente", "scrobbles pendentes"))
        };

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(20.0))
            .rounded(px(18.0))
            .bg(theme.glass)
            .border_1()
            .border_color(theme.border)
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Scrobbling"))
            .child(muted(
                "Registra o que você ouve: conta depois de metade da faixa ou 4 minutos (faixas com mais de 30 s)."
                    .into(),
            ))
            .child(lb)
            .child(lfm)
            .child(
                div()
                    .id("set-now-playing")
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.st.scrobble.now_playing = !this.st.scrobble.now_playing;
                        this.mark_dirty();
                        cx.notify()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .child(div().text_size(px(13.0)).child("Enviar “tocando agora”"))
                            .child(muted("Mostra no seu perfil a faixa que está tocando.".into())),
                    )
                    .child(switch(self.st.scrobble.now_playing, theme)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(pill_button("scrobble-send", Some(Icon::Refresh), "Enviar agora", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.scrobble_send_now(cx);
                            cx.notify()
                        }),
                    ))
                    .child(muted(pending_label)),
            )
            .into_any_element()
    }
}

//! Letras e capas da internet na interface: estado da busca, fila de capas e card "Internet" dos ajustes.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};

use super::pages::switch;
use super::theme::Theme;
use super::widgets::{pill_button, plural};
use super::*;
use crate::assets::Icon;
use crate::online::{self, CoverDb, CoverQuery, LyricsQuery};

/// Pausa entre uma busca de capa e a próxima (respeita os limites das APIs).
const COVER_INTERVAL: Duration = Duration::from_millis(1200);
/// Grava o cache da biblioteca a cada tantas capas novas (e sempre ao esvaziar a fila).
const SAVE_EVERY: usize = 20;

type CoverResult = Result<Option<(PathBuf, Option<u32>)>, ()>;

#[derive(Default)]
pub struct OnlineState {
    /// Faixa cuja letra está sendo buscada no LRCLIB.
    pub lyrics_fetching: Option<PathBuf>,
    /// Faixa cuja letra exibida veio do LRCLIB (para o crédito no painel).
    pub lyrics_online: Option<PathBuf>,
    db: CoverDb,
    /// Álbuns (`Track::album_key`) esperando a busca de capa.
    queue: VecDeque<String>,
    busy: bool,
    unsaved: usize,
    /// Capas achadas na busca manual em andamento (para o aviso final).
    batch: Option<usize>,
}

impl OnlineState {
    pub fn load() -> Self {
        Self { db: CoverDb::load(), ..Default::default() }
    }

    pub fn pending(&self) -> usize {
        self.queue.len() + usize::from(self.busy)
    }
}

impl Aurora {
    // ───────────────────────────── letras ─────────────────────────────

    /// Uma faixa começou: zera o estado da letra e passa a capa do álbum para o início da fila.
    pub(super) fn online_track_started(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.online.lyrics_fetching = None;
        self.online.lyrics_online = None;
        if let Some(&idx) = self.library.by_path.get(path) {
            self.queue_track_cover(idx, cx);
        }
    }

    /// Sem letra local: tenta o cache em disco e depois o LRCLIB.
    pub(super) fn fetch_online_lyrics(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.st.online_metadata || self.online.lyrics_fetching.as_ref() == Some(&path) {
            return;
        }
        let Some(query) =
            self.library.by_path.get(&path).and_then(|&i| LyricsQuery::from_track(&self.library.tracks[i]))
        else {
            return;
        };
        self.online.lyrics_fetching = Some(path.clone());
        let task = cx
            .background_executor()
            .spawn(async move { online::fetch_lyrics(&query).map(|text| crate::lyrics::parse(&text)) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |app, cx| {
                if app.online.lyrics_fetching.as_ref() == Some(&path) {
                    app.online.lyrics_fetching = None;
                }
                if !app.current_track().is_some_and(|t| t.path == path) {
                    return;
                }
                if let Some(found) = found.filter(|l| !l.is_empty()) {
                    app.lyrics = Some((path.clone(), found));
                    app.online.lyrics_online = Some(path);
                    app.last_lyric_line = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ───────────────────────────── capas ─────────────────────────────

    /// Consulta a partir da primeira faixa sem capa do álbum, se ele ainda precisar de uma.
    fn cover_query(&self, key: &str) -> Option<CoverQuery> {
        let (mut first, mut count) = (None, 0u32);
        for t in self.library.tracks.iter().filter(|t| t.album_key() == key) {
            count += 1;
            if first.is_none() && t.cover.is_none() {
                first = Some(t);
            }
        }
        let mut q = first.and_then(CoverQuery::from_track)?;
        q.track_count = Some(count);
        Some(q)
    }

    /// Prioriza a capa do álbum desta faixa (tocando ou sendo exibido).
    pub(super) fn queue_track_cover(&mut self, idx: usize, cx: &mut Context<Self>) {
        if !self.st.online_metadata {
            return;
        }
        let Some(track) = self.library.tracks.get(idx) else { return };
        if track.cover.is_some() || CoverQuery::from_track(track).is_none() {
            return;
        }
        let key = track.album_key();
        if !self.online.db.should_try(&key, online::now_secs()) {
            return;
        }
        self.online.queue.retain(|k| *k != key);
        self.online.queue.push_front(key);
        self.pump_covers(cx);
    }

    pub(super) fn queue_album_cover(&mut self, album: usize, cx: &mut Context<Self>) {
        if let Some(&first) =
            self.library.albums.get(album).filter(|a| a.cover.is_none()).and_then(|a| a.tracks.first())
        {
            self.queue_track_cover(first, cx);
        }
    }

    /// Enfileira todos os álbuns sem capa; `force` ignora o prazo das tentativas anteriores.
    pub fn queue_missing_covers(&mut self, force: bool, cx: &mut Context<Self>) -> usize {
        if !self.st.online_metadata {
            return 0;
        }
        let now = online::now_secs();
        let mut added = 0;
        for album in self.library.albums.iter().filter(|a| a.cover.is_none()) {
            let Some(t) = album.tracks.first().and_then(|&i| self.library.tracks.get(i)) else { continue };
            if CoverQuery::from_track(t).is_none() {
                continue;
            }
            let key = t.album_key();
            if (force || self.online.db.should_try(&key, now)) && !self.online.queue.contains(&key) {
                self.online.queue.push_back(key);
                added += 1;
            }
        }
        self.pump_covers(cx);
        added
    }

    /// Busca a próxima capa da fila (uma por vez, com intervalo entre elas).
    fn pump_covers(&mut self, cx: &mut Context<Self>) {
        if self.online.busy {
            return;
        }
        if !self.st.online_metadata {
            self.online.queue.clear();
            self.online.batch = None;
            return;
        }
        let next = loop {
            let Some(key) = self.online.queue.pop_front() else { break None };
            if let Some(query) = self.cover_query(&key) {
                break Some((key, query));
            }
        };
        let Some((key, query)) = next else {
            self.covers_idle();
            return;
        };
        self.online.busy = true;
        let task = cx.background_executor().spawn(async move {
            match online::fetch_cover(&query) {
                Ok(Some(bytes)) => Ok(online::save_cover(&bytes)),
                Ok(None) => Ok(None),
                Err(_) => Err(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let result: CoverResult = task.await;
            let _ = this.update(cx, |app, cx| app.cover_fetched(key, result, cx));
            cx.background_executor().timer(COVER_INTERVAL).await;
            let _ = this.update(cx, |app, cx| {
                app.online.busy = false;
                app.pump_covers(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn cover_fetched(&mut self, key: String, result: CoverResult, cx: &mut Context<Self>) {
        // Falha de rede: não marca como tentado, para buscar de novo na próxima abertura.
        let Ok(found) = result else { return };
        self.online.db.tried.insert(key.clone(), online::now_secs());
        if let Some((path, accent)) = found {
            self.online.db.found.insert(key.clone(), (path.clone(), accent));
            if let Some(n) = &mut self.online.batch {
                *n += 1;
            }
            if self.apply_cover(&key, &path, accent) && self.online.unsaved >= SAVE_EVERY {
                self.save_library_cache();
            }
        }
        let db = self.online.db.clone();
        db.save();
        cx.notify();
    }

    /// Aplica a capa a todas as faixas do álbum que ainda não têm uma.
    fn apply_cover(&mut self, key: &str, path: &Path, accent: Option<u32>) -> bool {
        let mut changed = false;
        for t in self.library.tracks.iter_mut().filter(|t| t.cover.is_none() && t.album_key() == key) {
            t.cover = Some(path.to_path_buf());
            t.accent = accent;
            changed = true;
        }
        if changed {
            self.covers_changed();
        }
        changed
    }

    fn covers_changed(&mut self) {
        self.library.refresh_indexes();
        self.invalidate_rows();
        self.online.unsaved += 1;
        if self.st.dynamic_accent
            && let Some(accent) = self.current_track().map(|t| t.accent)
        {
            self.target_accent = accent_from_rgb(accent);
        }
    }

    fn covers_idle(&mut self) {
        if self.online.unsaved > 0 {
            self.save_library_cache();
            self.flush_cache_save();
        }
        if let Some(n) = self.online.batch.take() {
            self.notify_toast(if n == 0 {
                "Nenhuma capa nova encontrada".to_string()
            } else {
                format!("{} na internet", plural(n, "capa encontrada", "capas encontradas"))
            });
        }
    }

    fn save_library_cache(&mut self) {
        // Durante a varredura, o resultado dela grava o cache (e as capas são reaplicadas).
        if self.scan.is_some() {
            return;
        }
        self.online.unsaved = 0;
        self.request_cache_save();
    }

    /// Depois de uma varredura: reaplica as capas já baixadas e enfileira os álbuns que faltam.
    pub(super) fn online_library_replaced(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for t in self.library.tracks.iter_mut().filter(|t| t.cover.is_none()) {
            if let Some((path, accent)) = self.online.db.found.get(&t.album_key())
                && path.exists()
            {
                t.cover = Some(path.clone());
                t.accent = *accent;
                changed = true;
            }
        }
        if changed {
            self.covers_changed();
            self.save_library_cache();
        }
        self.queue_missing_covers(false, cx);
    }

    // ───────────────────────────── ajustes ─────────────────────────────

    fn toggle_online(&mut self, cx: &mut Context<Self>) {
        self.st.online_metadata = !self.st.online_metadata;
        self.mark_dirty();
        if !self.st.online_metadata {
            self.online.queue.clear();
            self.online.batch = None;
            return;
        }
        self.queue_missing_covers(false, cx);
        let missing_lyrics = self.lyrics.as_ref().filter(|(_, l)| l.is_empty()).map(|(p, _)| p.clone());
        if let Some(path) = missing_lyrics {
            self.fetch_online_lyrics(path, cx);
        }
    }

    fn fetch_missing_covers_now(&mut self, cx: &mut Context<Self>) {
        if !self.st.online_metadata {
            self.notify_toast("Ative “Buscar letras e capas na internet” primeiro");
            return;
        }
        let added = self.queue_missing_covers(true, cx);
        let pending = self.online.pending();
        if pending == 0 {
            self.notify_toast("Todos os álbuns já têm capa");
        } else {
            self.online.batch.get_or_insert(0);
            self.notify_toast(format!("Buscando {}…", plural(pending.max(added), "capa", "capas")));
        }
    }

    pub(super) fn render_internet_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.st.online_metadata;
        let pending = self.online.pending();
        let missing = self.library.albums.iter().filter(|a| a.cover.is_none()).count();
        let status = if pending > 0 {
            format!("Buscando capas… {} na fila", pending)
        } else if missing == 0 {
            "Todos os álbuns têm capa".to_string()
        } else {
            format!("{} sem capa", plural(missing, "álbum", "álbuns"))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .rounded(px(18.0))
            .bg(theme.glass)
            .border_1()
            .border_color(theme.border)
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Internet"))
            .child(
                div()
                    .id("set-online")
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_online(cx);
                        cx.notify()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .child(div().text_size(px(13.0)).child("Buscar letras e capas na internet"))
                            .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(
                                "Usa LRCLIB e iTunes/MusicBrainz. Nada é enviado além de artista, álbum e título.",
                            )),
                    )
                    .child(switch(on, theme)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        pill_button("set-covers", Some(Icon::Disc), "Buscar capas que faltam agora", false, theme)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fetch_missing_covers_now(cx);
                                cx.notify()
                            })),
                    )
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(status)),
            )
            .into_any_element()
    }
}

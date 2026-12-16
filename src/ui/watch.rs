//! Atualização incremental da biblioteca na interface: observador das pastas, aplicação das
//! mudanças (também usada pelo editor de tags) e o ajuste "Atualizar a biblioteca automaticamente".

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{AnyElement, Context, div, prelude::*, px};

use super::pages::switch;
use super::theme::Theme;
use super::*;
use crate::paths;
use crate::watch::{self, ChangeSet, LibraryWatcher, Update};

#[derive(Default)]
pub struct WatchState {
    watcher: Option<LibraryWatcher>,
    /// Pastas do observador atual (ou do que está sendo criado).
    roots: Vec<PathBuf>,
    creating: bool,
    /// Uma atualização incremental em andamento.
    busy: bool,
}

impl Aurora {
    /// Chamado pelo `tick`: mantém o observador em dia com as pastas e aplica as mudanças acumuladas.
    pub(super) fn watch_tick(&mut self, cx: &mut Context<Self>) {
        if !self.st.auto_update || self.st.folders.is_empty() {
            if self.watch.watcher.is_some() || !self.watch.roots.is_empty() {
                self.watch = WatchState { busy: self.watch.busy, ..Default::default() };
            }
            return;
        }
        if self.watch.roots != self.st.folders && !self.watch.creating {
            self.create_watcher(cx);
            return;
        }
        // Durante a varredura completa, os eventos esperam (ela já vai trazer o estado novo).
        if self.scan.is_some() || self.watch.busy {
            return;
        }
        let Some(changes) = self.watch.watcher.as_mut().and_then(|w| w.poll(watch::DEBOUNCE)) else { return };
        self.start_incremental_update(changes, cx);
    }

    fn create_watcher(&mut self, cx: &mut Context<Self>) {
        let folders = self.st.folders.clone();
        self.watch.watcher = None;
        self.watch.roots = folders.clone();
        self.watch.creating = true;
        // No Linux o inotify percorre a árvore inteira: melhor fora da thread da interface.
        let task = cx.background_executor().spawn(async move { LibraryWatcher::new(folders) });
        cx.spawn(async move |this, cx| {
            let watcher = task.await;
            let _ = this.update(cx, |app, _| {
                app.watch.creating = false;
                if app.st.auto_update && app.watch.roots.as_slice() == watcher.roots() {
                    for (path, err) in &watcher.failed {
                        log::warn!("sem atualização automática para {}: {err}", path.display());
                    }
                    app.watch.watcher = Some(watcher);
                }
            });
        })
        .detach();
    }

    fn start_incremental_update(&mut self, changes: ChangeSet, cx: &mut Context<Self>) {
        let relevant = watch::relevant_tracks(&self.library.tracks, &changes);
        let roots = self.st.folders.clone();
        self.watch.busy = true;
        let task = cx
            .background_executor()
            .spawn(async move { watch::compute_update(&changes, &relevant, &roots, &paths::covers_dir()) });
        cx.spawn(async move |this, cx| {
            let update = task.await;
            let _ = this.update(cx, |app, cx| {
                app.watch.busy = false;
                if update.full_rescan {
                    app.start_scan(cx);
                } else if !update.is_empty() {
                    let lib = &app.library;
                    let msg = update.summary(&|p| lib.by_path.contains_key(p));
                    app.apply_library_update(update, cx);
                    app.notify_toast(msg);
                }
            });
        })
        .detach();
    }

    /// Aplica faixas novas/relidas, removidas e renomeadas sem reescanear: remapeia fila, faixa
    /// atual, seleção e páginas pelo caminho, e leva as estatísticas dos arquivos renomeados.
    pub(super) fn apply_library_update(&mut self, update: Update, cx: &mut Context<Self>) {
        let renames: HashMap<PathBuf, PathBuf> = update.renames.iter().cloned().collect();
        watch::migrate_state(&mut self.st, &update.renames);
        let old_paths: Vec<PathBuf> = self.library.tracks.iter().map(|t| t.path.clone()).collect();
        let selected: HashSet<PathBuf> = if self.page == Page::Queue {
            HashSet::new()
        } else {
            self.selected_rows_tracks().1.iter().map(|&i| old_paths[i].clone()).collect()
        };
        // Páginas de álbum/artista/gênero seguem a primeira faixa delas (mesmo com o nome editado).
        let anchor = |p: Page, lib: &Library| -> Option<PathBuf> {
            let first = match p {
                Page::Album(i) => lib.albums.get(i)?.tracks.first(),
                Page::Artist(i) => lib.artists.get(i)?.tracks.first(),
                Page::Genre(i) => lib.genres.get(i)?.tracks.first(),
                _ => None,
            }?;
            Some(lib.tracks[*first].path.clone())
        };
        let page_anchor = anchor(self.page, &self.library);
        let folder_path = |p: Page, lib: &Library| match p {
            Page::Folder(i) => lib.folders.get(i).map(|f| f.path.clone()),
            _ => None,
        };
        let page_folder = folder_path(self.page, &self.library);
        let history_folders: Vec<Option<PathBuf>> =
            self.history.iter().map(|&p| folder_path(p, &self.library)).collect();
        let history_anchors: Vec<Option<PathBuf>> = self.history.iter().map(|&p| anchor(p, &self.library)).collect();

        let tracks = watch::merge_update(std::mem::take(&mut self.library.tracks), &update);
        let lib = Library::from_tracks(tracks);
        let follow = |p: &PathBuf| renames.get(p).unwrap_or(p).clone();
        let map = |i: usize| old_paths.get(i).and_then(|p| lib.by_path.get(&follow(p)).copied());

        let queue_len = self.queue.items.len();
        self.queue.remap(map);
        if self.page == Page::Queue && self.queue.items.len() != queue_len {
            self.selection.clear();
        }
        self.now = self.now.take().and_then(|n| map(n.track).map(|t| NowPlaying { track: t, counted: n.counted }));
        self.menu = None;
        if let Some(Modal { kind: ModalKind::NewPlaylist { tracks }, .. }) = &mut self.modal {
            *tracks = tracks.iter().filter_map(|&i| map(i)).collect();
        }
        self.transition = match self.transition {
            Some(Transition::Gapless(i)) => Some(map(i).map_or(Transition::Failed, Transition::Gapless)),
            t => t,
        };
        let relocate = |p: Page, anchor: Option<&PathBuf>, folder: Option<&PathBuf>| -> Page {
            let target = anchor.and_then(|a| lib.by_path.get(&follow(a)).copied());
            match (p, target) {
                (Page::Folder(_), _) => folder
                    .and_then(|f| lib.folders.iter().position(|n| n.path == *f))
                    .map_or(Page::Folders, Page::Folder),
                (Page::Album(_), Some(t)) => {
                    lib.albums.iter().position(|a| a.tracks.contains(&t)).map_or(Page::Albums, Page::Album)
                }
                (Page::Artist(_), Some(t)) => {
                    lib.artists.iter().position(|a| a.tracks.contains(&t)).map_or(Page::Artists, Page::Artist)
                }
                (Page::Genre(_), Some(t)) => {
                    lib.genres.iter().position(|g| g.tracks.contains(&t)).map_or(Page::Genres, Page::Genre)
                }
                (Page::Album(_), None) => Page::Albums,
                (Page::Artist(_), None) => Page::Artists,
                (Page::Genre(_), None) => Page::Genres,
                (p, _) => p,
            }
        };
        self.page = relocate(self.page, page_anchor.as_ref(), page_folder.as_ref());
        self.history = self
            .history
            .iter()
            .zip(history_anchors.iter().zip(&history_folders))
            .map(|(&p, (a, f))| relocate(p, a.as_ref(), f.as_ref()))
            .collect();

        self.library = lib;
        self.invalidate_rows();
        self.refresh_rows();
        if self.page != Page::Queue {
            let rows: Vec<usize> = self
                .rows
                .iter()
                .enumerate()
                .filter(|&(_, &t)| selected.contains(&self.library.tracks[t].path))
                .map(|(r, _)| r)
                .collect();
            self.selection.set(rows);
        }
        if let Some(t) = self.current_track() {
            let (accent, path) = (t.accent, t.path.clone());
            if self.st.dynamic_accent {
                self.target_accent = accent_from_rgb(accent);
            }
            // Letra pode ter vindo de um .lrc renomeado junto.
            if self.lyrics.as_ref().is_some_and(|(p, _)| *p != path) {
                self.lyrics = None;
                self.load_lyrics(path, cx);
            }
        }
        self.mark_dirty();
        self.online_library_replaced(cx);
        self.request_cache_save();
        if self.library.tracks.iter().any(|t| !t.analyzed) {
            self.start_analysis(cx);
        }
        cx.notify();
    }

    pub(super) fn render_watch_toggle(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.st.auto_update;
        let failed = self.watch.watcher.as_ref().map_or(0, |w| w.failed.len());
        let hint = if on && failed > 0 {
            format!(
                "{} não pode ser observada (unidade de rede ou limite do sistema): use “Reescanear”.",
                widgets::plural(failed, "pasta", "pastas")
            )
        } else {
            "Músicas adicionadas, alteradas, movidas ou apagadas nas pastas entram sozinhas.".to_string()
        };
        div()
            .id("set-auto-update")
            .flex()
            .items_center()
            .gap(px(16.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.st.auto_update = !this.st.auto_update;
                this.mark_dirty();
                cx.notify()
            }))
            .child(
                div()
                    .flex_1()
                    .child(div().text_size(px(13.0)).child("Atualizar a biblioteca automaticamente"))
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(hint)),
            )
            .child(switch(on, theme))
            .into_any_element()
    }
}

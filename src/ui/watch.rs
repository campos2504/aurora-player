//! Atualização incremental da biblioteca na interface: observador da fonte (pastas no desktop,
//! MediaStore no Android), aplicação das mudanças (também usada pelo editor de tags), a
//! permissão de leitura das músicas do aparelho e o ajuste "Atualizar a biblioteca automaticamente".

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{AnyElement, Context, prelude::*};

use super::theme::Theme;
use super::widgets::toggle_row;
use super::*;
use crate::library_source::{self, Access, Changes, Source, Watcher};
use crate::paths;
use crate::watch::{self, Update};

pub struct WatchState {
    watcher: Option<Watcher>,
    /// Fonte do observador atual (ou do que está sendo criado).
    source: Option<Source>,
    creating: bool,
    /// Uma atualização incremental em andamento.
    busy: bool,
    /// Permissão de leitura das músicas do aparelho (sempre concedida no desktop).
    pub access: Access,
    access_seen: u64,
    access_checked: Instant,
}

impl Default for WatchState {
    fn default() -> Self {
        Self {
            watcher: None,
            source: None,
            creating: false,
            busy: false,
            access: library_source::access(),
            access_seen: library_source::access_events(),
            access_checked: Instant::now(),
        }
    }
}

impl Aurora {
    /// De onde vêm as faixas agora (pastas dos ajustes ou biblioteca do aparelho).
    pub(super) fn library_source(&self) -> Source {
        Source::from_state(&self.st)
    }

    /// Há o que varrer: pastas configuradas ou permissão concedida.
    pub(super) fn source_ready(&self, source: &Source) -> bool {
        match source {
            Source::Folders(folders) => !folders.is_empty(),
            Source::Device(_) => self.watch.access == Access::Granted,
        }
    }

    /// Chamado pelo `tick`: acompanha a permissão, mantém o observador em dia com a fonte e
    /// aplica as mudanças acumuladas.
    pub(super) fn watch_tick(&mut self, cx: &mut Context<Self>) {
        self.refresh_access(cx);
        let source = self.library_source();
        if !self.st.auto_update || !self.source_ready(&source) {
            if self.watch.watcher.is_some() || self.watch.source.is_some() {
                self.watch.watcher = None;
                self.watch.source = None;
            }
            return;
        }
        if self.watch.source.as_ref() != Some(&source) && !self.watch.creating {
            self.create_watcher(source, cx);
            return;
        }
        // Durante a varredura completa, os eventos esperam (ela já vai trazer o estado novo).
        if self.store.scan.is_some() || self.watch.busy {
            return;
        }
        let Some(changes) = self.watch.watcher.as_mut().and_then(|w| w.poll(watch::DEBOUNCE)) else { return };
        self.start_incremental_update(source, changes, cx);
    }

    /// Relê a permissão quando o Android avisa (diálogo respondido, volta dos Ajustes) e, sem
    /// ela, a cada segundo (pode ser concedida por fora). Concedida: varre o aparelho.
    fn refresh_access(&mut self, cx: &mut Context<Self>) {
        let events = library_source::access_events();
        let poll = self.watch.access != Access::Granted && self.watch.access_checked.elapsed() > Duration::from_secs(1);
        if events == self.watch.access_seen && !poll {
            return;
        }
        self.watch.access_seen = events;
        self.watch.access_checked = Instant::now();
        let access = library_source::access();
        if access != self.watch.access {
            log::info!("acesso às músicas do aparelho: {access:?}");
            self.watch.access = access;
            if access == Access::Granted {
                self.start_scan(cx);
            }
            cx.notify();
        }
    }

    fn create_watcher(&mut self, source: Source, cx: &mut Context<Self>) {
        self.watch.watcher = None;
        self.watch.source = Some(source.clone());
        self.watch.creating = true;
        // No Linux o inotify percorre a árvore inteira: melhor fora da thread da interface.
        let task = cx.background_executor().spawn({
            let source = source.clone();
            async move { Watcher::new(&source) }
        });
        cx.spawn(async move |this, cx| {
            let watcher = task.await;
            let _ = this.update(cx, |app, _| {
                app.watch.creating = false;
                if app.st.auto_update && app.watch.source.as_ref() == Some(&source) {
                    if let Watcher::Files(w) = &watcher {
                        for (path, err) in &w.failed {
                            log::warn!("sem atualização automática para {}: {err}", path.display());
                        }
                    }
                    app.watch.watcher = Some(watcher);
                }
            });
        })
        .detach();
    }

    fn start_incremental_update(&mut self, source: Source, changes: Changes, cx: &mut Context<Self>) {
        let relevant = source.relevant_tracks(&self.store.library.tracks, &changes);
        self.watch.busy = true;
        let task = cx
            .background_executor()
            .spawn(async move { source.compute_update(&changes, &relevant, &paths::covers_dir()) });
        cx.spawn(async move |this, cx| {
            let update = task.await;
            let _ = this.update(cx, |app, cx| {
                app.watch.busy = false;
                if update.full_rescan {
                    app.start_scan(cx);
                } else if !update.is_empty() {
                    let lib = &app.store.library;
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
        let old_paths: Vec<PathBuf> = self.store.library.tracks.iter().map(|t| t.path.clone()).collect();
        let selected: HashSet<PathBuf> = if self.browse.page == Page::Queue {
            HashSet::new()
        } else {
            self.selected_rows_tracks().1.iter().map(|&i| old_paths[i.index()].clone()).collect()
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
        let page_anchor = anchor(self.browse.page, &self.store.library);
        let folder_path = |p: Page, lib: &Library| match p {
            Page::Folder(i) => lib.folders.get(i).map(|f| f.path.clone()),
            _ => None,
        };
        let page_folder = folder_path(self.browse.page, &self.store.library);
        let history_folders: Vec<Option<PathBuf>> =
            self.browse.history.iter().map(|&p| folder_path(p, &self.store.library)).collect();
        let history_anchors: Vec<Option<PathBuf>> =
            self.browse.history.iter().map(|&p| anchor(p, &self.store.library)).collect();

        let tracks = watch::merge_update(std::mem::take(&mut self.store.library.tracks), &update);
        let mut lib = Library::from_tracks(tracks);
        let loose = std::mem::take(&mut self.store.library.loose);
        let follow = |p: &PathBuf| renames.get(p).unwrap_or(p).clone();
        let queue_len = self.playback.queue.items.len();
        self.remap_tracks(&TrackRemap::from_paths(&old_paths, &loose, &lib, follow));
        lib.loose = loose;
        if self.browse.page == Page::Queue && self.playback.queue.items.len() != queue_len {
            self.browse.selection.clear();
        }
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
        self.browse.page = relocate(self.browse.page, page_anchor.as_ref(), page_folder.as_ref());
        self.browse.history = self
            .browse
            .history
            .iter()
            .zip(history_anchors.iter().zip(&history_folders))
            .map(|(&p, (a, f))| relocate(p, a.as_ref(), f.as_ref()))
            .collect();

        self.store.library = lib;
        self.invalidate_rows();
        self.refresh_rows();
        if self.browse.page != Page::Queue {
            let rows: Vec<RowIx> = self
                .browse
                .rows
                .iter()
                .enumerate()
                .filter(|&(_, &t)| selected.contains(&self.store.library.tracks[t].path))
                .map(|(r, _)| RowIx(r))
                .collect();
            self.browse.selection.set(rows);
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
        self.store.request_cache_save();
        if self.store.library.tracks.iter().any(|t| !t.analyzed) {
            self.start_analysis(cx);
        }
        cx.notify();
    }

    pub(super) fn render_watch_toggle(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.st.auto_update;
        let failed = self.watch.watcher.as_ref().map_or(0, Watcher::failed);
        let hint = if on && failed > 0 {
            format!(
                "{} não pode ser observada (unidade de rede ou limite do sistema): use “Reescanear”.",
                widgets::plural(failed, "pasta", "pastas")
            )
        } else if library_source::DEVICE_LIBRARY {
            "Músicas adicionadas, alteradas, movidas ou apagadas no aparelho entram sozinhas.".to_string()
        } else {
            "Músicas adicionadas, alteradas, movidas ou apagadas nas pastas entram sozinhas.".to_string()
        };
        toggle_row("set-auto-update", "Atualizar a biblioteca automaticamente", hint, on, theme, cx, |a| {
            a.st.auto_update = !a.st.auto_update
        })
        .into_any_element()
    }
}

//! Interface: um único `Entity<Aurora>` guarda o estado do player e desenha tudo.

mod cast_menu;
mod dnd;
mod folder_view;
mod image_lru;
mod input;
mod metrics;
mod now_playing;
mod online;
mod output_menu;
mod overlays;
mod pages;
mod player_bar;
mod rating;
mod scrobble_settings;
pub mod selection;
mod smart_ui;
mod tag_editor;
pub mod theme;
mod view;
mod watch;
mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Hsla, KeyBinding, PathPromptOptions, Pixels, Point,
    Subscription, Task, UniformListScrollHandle, Window, actions,
};

use crate::audio::{AudioEngine, EngineEvent};
use crate::dsp::{EQ_BANDS, EQ_PRESETS, Spectrum};
use crate::library::{self, Library, ScanProgress, Track, fold};
use crate::loudness;
use crate::lyrics::{self, Lyrics};
use crate::media::{MediaCommand, SystemMedia};
use crate::queue::Queue;
use crate::state::{self, Normalization, PersistedState, Playlist};
pub use dnd::{DragPreview, DragSource, DraggedTracks};
use input::{InputStyle, TextInput, key};
pub use selection::Selection;
use theme::{Theme, accent_from_rgb, lerp_hsla};
use widgets::BoundsSlot;

actions!(
    aurora,
    [
        PlayPause,
        Next,
        Previous,
        Stop,
        SeekForward,
        SeekBackward,
        VolumeUp,
        VolumeDown,
        ToggleMute,
        ToggleShuffle,
        CycleRepeat,
        FocusSearch,
        ToggleEqualizer,
        ShowNowPlaying,
        ShowQueue,
        ShowLibrary,
        Back,
        ToggleLike,
        AddFolder,
        Rescan,
        Quit,
        SelectAll,
        SelectPrev,
        SelectNext,
        ExtendPrev,
        ExtendNext,
        PlaySelection,
        RemoveSelection,
    ]
);

pub const CONTEXT: &str = "Player";

pub fn bind_keys(cx: &mut App) {
    input::bind_keys(cx);
    tag_editor::bind_keys(cx);
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", PlayPause, ctx),
        KeyBinding::new(key("secondary-right"), Next, ctx),
        KeyBinding::new(key("secondary-left"), Previous, ctx),
        KeyBinding::new(key("secondary-."), Stop, ctx),
        KeyBinding::new("right", SeekForward, ctx),
        KeyBinding::new("left", SeekBackward, ctx),
        KeyBinding::new(key("secondary-up"), VolumeUp, ctx),
        KeyBinding::new(key("secondary-down"), VolumeDown, ctx),
        KeyBinding::new(key("secondary-shift-m"), ToggleMute, ctx),
        KeyBinding::new(key("secondary-s"), ToggleShuffle, ctx),
        KeyBinding::new(key("secondary-r"), CycleRepeat, ctx),
        KeyBinding::new(key("secondary-f"), FocusSearch, ctx),
        KeyBinding::new(key("secondary-e"), ToggleEqualizer, ctx),
        KeyBinding::new(key("secondary-1"), ShowLibrary, ctx),
        KeyBinding::new(key("secondary-2"), ShowNowPlaying, ctx),
        KeyBinding::new(key("secondary-3"), ShowQueue, ctx),
        KeyBinding::new(key("secondary-l"), ToggleLike, ctx),
        KeyBinding::new(key("secondary-o"), AddFolder, ctx),
        KeyBinding::new(key("secondary-shift-r"), Rescan, ctx),
        KeyBinding::new("escape", Back, ctx),
        KeyBinding::new("alt-left", Back, ctx),
        KeyBinding::new(key("secondary-a"), SelectAll, ctx),
        KeyBinding::new("up", SelectPrev, ctx),
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("shift-up", ExtendPrev, ctx),
        KeyBinding::new("shift-down", ExtendNext, ctx),
        KeyBinding::new("enter", PlaySelection, ctx),
        KeyBinding::new("delete", RemoveSelection, ctx),
        KeyBinding::new("backspace", RemoveSelection, ctx),
        KeyBinding::new(key("secondary-q"), Quit, None),
        // Teclas de mídia físicas (quando o sistema as entrega à janela).
        KeyBinding::new("f8", PlayPause, ctx),
        KeyBinding::new("f9", Next, ctx),
        KeyBinding::new("f7", Previous, ctx),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Songs,
    Albums,
    Artists,
    Genres,
    Favorites,
    Recent,
    MostPlayed,
    Queue,
    NowPlaying,
    Settings,
    Album(usize),
    Artist(usize),
    Genre(usize),
    Playlist(usize),
    Smart(usize),
    RecentlyAdded,
    Folders,
    Folder(usize),
}

impl Page {
    pub fn is_track_list(self) -> bool {
        matches!(
            self,
            Page::Songs
                | Page::Favorites
                | Page::Recent
                | Page::MostPlayed
                | Page::Album(_)
                | Page::Artist(_)
                | Page::Genre(_)
                | Page::Playlist(_)
                | Page::Smart(_)
                | Page::RecentlyAdded
                | Page::Folders
                | Page::Folder(_)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Natural,
    Title,
    Artist,
    Album,
    Duration,
    Plays,
    Added,
    Rating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    Seek,
    Volume,
    EqBand(usize),
    Preamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popover {
    Speed,
    Sleep,
    Equalizer,
    Cast,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOrigin {
    Library,
    Playlist { playlist: usize },
    Queue,
}

pub struct ContextMenu {
    pub position: Point<Pixels>,
    /// Faixas do menu, na ordem de exibição.
    pub tracks: Vec<usize>,
    /// Linhas correspondentes (na lista da página ou na fila).
    pub rows: Vec<usize>,
    pub origin: MenuOrigin,
    pub show_playlists: bool,
}

pub enum ModalKind {
    NewPlaylist { tracks: Vec<usize> },
    RenamePlaylist(usize),
    DeletePlaylist(usize),
}

pub struct Modal {
    pub kind: ModalKind,
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

/// Campo de busca. O texto confirmado fica espelhado em `text` para filtrar sem `cx`.
pub struct Search {
    pub text: String,
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SleepTimer {
    At(Instant),
    EndOfTrack,
}

/// O que já foi preparado para a troca de faixa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// Próxima faixa enfileirada no mesmo deck.
    Gapless(usize),
    /// Não deu para preparar; a troca acontece normalmente no fim.
    Failed,
}

pub struct NowPlaying {
    pub track: usize,
    pub counted: bool,
}

pub struct Aurora {
    pub focus: FocusHandle,
    pub library: Library,
    pub st: PersistedState,
    pub queue: Queue,
    pub engine: AudioEngine,
    pub spectrum: Spectrum,
    pub lyrics: Option<(PathBuf, Lyrics)>,
    pub lyrics_scroll: UniformListScrollHandle,
    pub last_lyric_line: Option<usize>,
    pub online: online::OnlineState,
    media: Option<SystemMedia>,
    media_synced: Instant,

    pub page: Page,
    pub history: Vec<Page>,
    pub search: Search,
    pub sort: (SortKey, bool),
    pub rows: Vec<usize>,
    pub grid: Vec<usize>,
    rows_key: Option<(Page, String, SortKey, bool, usize)>,
    rows_view: Option<(Page, String, SortKey, bool)>,
    pub list_scroll: UniformListScrollHandle,
    pub selection: Selection,

    pub now: Option<NowPlaying>,
    pub scan: Option<Arc<ScanProgress>>,
    pub drag: Option<Drag>,
    pub seek_preview: Option<f32>,
    pub seek_slot: BoundsSlot,
    pub volume_slot: BoundsSlot,
    pub eq_slots: Vec<BoundsSlot>,
    pub preamp_slot: BoundsSlot,
    pub hover_bar: bool,

    pub menu: Option<ContextMenu>,
    pub modal: Option<Modal>,
    pub popover: Option<Popover>,
    pub sleep: Option<SleepTimer>,
    pub toast: Option<(String, Instant)>,
    pub cast: crate::cast::CastState,
    pub tags: tag_editor::TagState,
    pub watch: watch::WatchState,
    pub smart: smart_ui::SmartUi,
    pub audio_out: output_menu::OutputUi,
    pub scrobble: scrobble_settings::ScrobbleState,

    pub accent: Hsla,
    pub target_accent: Hsla,
    window_title: String,
    /// Última geração de miniaturas vista (redesenha quando novas capas ficam prontas).
    thumbs_seen: u64,
    /// Linhas e faixas selecionadas, calculadas uma vez por quadro para o arrasto.
    pub drag_payload: Option<(Arc<[usize]>, Arc<[usize]>)>,
    cache_dirty: bool,
    last_cache_save: Instant,
    dirty: bool,
    last_save: Instant,
    failures: usize,
    pub transition: Option<Transition>,
    /// Progresso da medição de loudness em segundo plano (feitas, total).
    pub analysis: Option<(usize, usize)>,
    analysis_generation: u64,
    /// Interrompe os trabalhadores da medição anterior.
    analysis_cancel: Arc<AtomicBool>,
    /// O cache da biblioteca ainda está sendo lido (fila salva não pode ser sobrescrita).
    library_loading: bool,
    _tick: Task<()>,
}

impl Aurora {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (st, state_warning) = PersistedState::load();
        let mut engine = AudioEngine::with_output(st.output_device.clone(), st.bit_perfect);
        engine.set_volume(if st.muted { 0.0 } else { st.volume });
        engine.set_speed(st.speed);
        engine.params.set_enabled(st.eq_enabled);
        engine.params.set_preamp(st.eq_preamp);
        for (i, g) in st.eq_gains.iter().enumerate() {
            engine.params.set_gain(i, *g);
        }

        // O cache da biblioteca (dezenas de MB com 50 mil faixas) é lido em segundo plano;
        // a fila salva é restaurada quando ele for aplicado (`replace_library`).
        let library = Library::default();
        let mut queue = Queue::default();
        queue.shuffle = st.shuffle;
        queue.repeat = st.repeat;

        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update(cx, |app, cx| app.tick(cx)).is_err() {
                    break;
                }
            }
        });

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let accent = accent_from_rgb(None);
        let search_input = cx.new(|cx| {
            TextInput::new("Buscar músicas, artistas, álbuns…", InputStyle::from_theme(&Theme::new(accent)), cx)
        });
        let search = Search {
            text: String::new(),
            _sub: cx.subscribe_in(&search_input, window, Self::on_search_event),
            input: search_input,
        };
        let mut app = Self {
            focus,
            library,
            queue,
            engine,
            spectrum: Spectrum::new(64),
            lyrics: None,
            lyrics_scroll: UniformListScrollHandle::new(),
            last_lyric_line: None,
            online: online::OnlineState::load(),
            media: None,
            media_synced: Instant::now(),
            page: Page::Songs,
            history: Vec::new(),
            search,
            sort: (SortKey::Natural, true),
            rows: Vec::new(),
            grid: Vec::new(),
            rows_key: None,
            rows_view: None,
            list_scroll: UniformListScrollHandle::new(),
            selection: Selection::default(),
            now: None,
            scan: None,
            drag: None,
            seek_preview: None,
            seek_slot: Default::default(),
            volume_slot: Default::default(),
            eq_slots: (0..EQ_BANDS).map(|_| BoundsSlot::default()).collect(),
            preamp_slot: Default::default(),
            hover_bar: false,
            menu: None,
            modal: None,
            popover: None,
            sleep: None,
            toast: None,
            cast: Default::default(),
            tags: Default::default(),
            watch: Default::default(),
            smart: Default::default(),
            audio_out: Default::default(),
            scrobble: Default::default(),
            accent,
            target_accent: accent,
            window_title: String::new(),
            thumbs_seen: 0,
            drag_payload: None,
            cache_dirty: false,
            last_cache_save: Instant::now(),
            dirty: false,
            last_save: Instant::now(),
            failures: 0,
            transition: None,
            analysis: None,
            analysis_generation: 0,
            analysis_cancel: Default::default(),
            library_loading: true,
            st,
            _tick: tick,
        };

        app.media = SystemMedia::new(platform_hwnd(window));
        if let Some(err) = app.engine.device_error.clone() {
            app.notify_toast(format!("Sem saída de áudio: {err}"));
        } else if let (Some(wanted), Some(out)) = (&app.st.output_device, app.engine.output())
            && out.fell_back
        {
            app.notify_toast(format!("“{wanted}” não está disponível · tocando em {}", out.device));
        }

        if let Some(msg) = state_warning {
            app.notify_toast(msg);
        }
        cx.on_app_quit(|app, _| {
            app.flush_pending_tag_writes();
            app.persist();
            app.flush_cache_save();
            crate::fsutil::flush();
            async {}
        })
        .detach();

        app.load_library_cache(cx);
        app.scrobble_init(cx);
        app
    }

    /// Lê o cache da biblioteca em segundo plano, aplica-o como uma varredura concluída
    /// (restaurando a fila e retomando a última faixa, pausada) e só então começa a varredura,
    /// que parte do cache para não reler as tags.
    fn load_library_cache(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { Library::load_cache() });
        cx.spawn(async move |this, cx| {
            let lib = task.await;
            let _ = this.update(cx, |app, cx| {
                app.library_loading = false;
                match lib {
                    // Uma varredura pedida enquanto o cache carregava já trouxe algo mais novo.
                    Some(lib) if app.library.tracks.is_empty() => app.replace_library(lib, false, cx),
                    _ => app.start_analysis(cx),
                }
                if !app.st.folders.is_empty() {
                    app.start_scan(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn theme(&self) -> Theme {
        Theme::new(self.accent)
    }

    pub fn track(&self, idx: usize) -> Option<&Track> {
        self.library.tracks.get(idx)
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.now.as_ref().and_then(|n| self.library.tracks.get(n.track))
    }

    pub fn is_playing(&self) -> bool {
        if let Some(c) = &self.cast.session {
            return c.is_playing();
        }
        self.engine.is_loaded() && !self.engine.is_paused()
    }

    pub fn position_ms(&self) -> u64 {
        if let Some(c) = &self.cast.session {
            return c.position_ms();
        }
        self.engine.position().as_millis() as u64
    }

    pub fn is_favorite(&self, idx: usize) -> bool {
        self.track(idx).is_some_and(|t| self.st.favorites.contains(&t.path))
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn notify_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn persist(&mut self) {
        // Antes da biblioteca carregar a fila ainda está vazia: não apaga a fila salva.
        let queue_pending = self.queue.items.is_empty() && (self.scan.is_some() || self.library_loading);
        if !queue_pending {
            self.st.last_queue =
                self.queue.items.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
            self.st.last_index = self.queue.pos;
        }
        self.st.last_position_ms = if self.engine.is_loaded() {
            self.position_ms()
        } else if self.library_loading {
            self.st.last_position_ms
        } else {
            0
        };
        self.st.shuffle = self.queue.shuffle;
        self.st.repeat = self.queue.repeat;
        self.st.save();
        self.dirty = false;
        self.last_save = Instant::now();
    }

    // ───────────────────────────── navegação ─────────────────────────────

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.history.push(self.page);
            if self.history.len() > 50 {
                self.history.remove(0);
            }
            self.page = page;
            self.list_scroll = UniformListScrollHandle::new();
            self.selection.clear();
            self.menu = None;
            if let Page::Album(a) = page {
                self.queue_album_cover(a, cx);
            }
            // Ordem aleatória nova a cada visita (estável enquanto a página fica aberta).
            if let Page::Smart(_) = page {
                self.smart.seed = rand::random();
            }
        }
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.pop() {
            self.page = prev;
            self.list_scroll = UniformListScrollHandle::new();
            self.selection.clear();
            self.menu = None;
            cx.notify();
        }
    }

    /// Recalcula as linhas visíveis (faixas ou itens da grade) para a página atual.
    pub fn refresh_rows(&mut self) {
        let key = (
            self.page,
            self.search.text.clone(),
            self.sort.0,
            self.sort.1,
            self.library.tracks.len()
                ^ self.st.playlists.len() << 32
                ^ self.st.favorites.len() << 48
                ^ self.st.smart_playlists.len() << 40,
        );
        if self.rows_key.as_ref() == Some(&key) {
            return;
        }
        let query = fold(self.search.text.trim());
        let terms: Vec<&str> = query.split_whitespace().collect();
        let matches = |t: &Track| terms.iter().all(|term| t.search_key.contains(term));
        let lib = &self.library;

        let base: Vec<usize> = match self.page {
            Page::Songs => (0..lib.tracks.len()).collect(),
            Page::Favorites => {
                (0..lib.tracks.len()).filter(|&i| self.st.favorites.contains(&lib.tracks[i].path)).collect()
            }
            Page::Recent => self.st.recent.iter().filter_map(|p| lib.by_path.get(p).copied()).collect(),
            Page::MostPlayed => {
                let mut v: Vec<(usize, u32)> =
                    self.st.play_counts.iter().filter_map(|(p, c)| lib.by_path.get(p).map(|&i| (i, *c))).collect();
                v.sort_by(|a, b| b.1.cmp(&a.1));
                v.into_iter().take(100).map(|(i, _)| i).collect()
            }
            Page::Album(a) => lib.albums.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Artist(a) => lib.artists.get(a).map(|a| a.tracks.clone()).unwrap_or_default(),
            Page::Genre(g) => lib.genres.get(g).map(|g| g.tracks.clone()).unwrap_or_default(),
            Page::Playlist(p) => self
                .st
                .playlists
                .get(p)
                .map(|pl| pl.tracks.iter().filter_map(|path| lib.by_path.get(path).copied()).collect())
                .unwrap_or_default(),
            Page::Smart(i) => self.smart_rows(i),
            Page::RecentlyAdded => {
                let mut v: Vec<usize> = (0..lib.tracks.len()).collect();
                v.sort_by_key(|&i| std::cmp::Reverse(lib.tracks[i].added));
                v.truncate(500);
                v
            }
            Page::Folders => lib.folders.first().map(|f| f.tracks.clone()).unwrap_or_default(),
            Page::Folder(f) => lib.folders.get(f).map(|f| f.tracks.clone()).unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut rows: Vec<usize> =
            if terms.is_empty() { base } else { base.into_iter().filter(|&i| matches(&lib.tracks[i])).collect() };

        let (key_sort, asc) = self.sort;
        if key_sort != SortKey::Natural {
            if key_sort == SortKey::Plays {
                // Uma busca no mapa por faixa, não duas por comparação.
                let plays = |i: usize| self.st.play_counts.get(&lib.tracks[i].path).copied().unwrap_or(0);
                rows.sort_by_cached_key(|&i| plays(i));
                if !asc {
                    rows.reverse();
                }
            } else {
                rows.sort_by(|&a, &b| {
                    let (ta, tb) = (&lib.tracks[a], &lib.tracks[b]);
                    let ord = match key_sort {
                        SortKey::Title => ta.sort_title.cmp(&tb.sort_title),
                        SortKey::Artist => ta.sort_artist.cmp(&tb.sort_artist),
                        SortKey::Album => ta.sort_album.cmp(&tb.sort_album).then(ta.track_no.cmp(&tb.track_no)),
                        SortKey::Duration => ta.duration_ms.cmp(&tb.duration_ms),
                        SortKey::Added => ta.added.cmp(&tb.added),
                        SortKey::Rating => self.rating_of_path(&ta.path).cmp(&self.rating_of_path(&tb.path)),
                        SortKey::Plays | SortKey::Natural => std::cmp::Ordering::Equal,
                    };
                    if asc { ord } else { ord.reverse() }
                });
            }
        }
        // Mesma página, busca e ordem: a seleção acompanha as faixas; senão, é descartada.
        let view = (self.page, self.search.text.clone(), self.sort.0, self.sort.1);
        if self.rows_view.as_ref() != Some(&view) {
            if self.page != Page::Queue {
                self.selection.clear();
            }
            self.rows_view = Some(view);
        } else if rows != self.rows {
            self.selection.remap(&self.rows, &rows);
        }
        self.rows = rows;

        self.grid = match self.page {
            Page::Albums => (0..lib.albums.len())
                .filter(|&i| {
                    let a = &lib.albums[i];
                    let hay = fold(&format!("{} {}", a.title, a.artist));
                    terms.iter().all(|t| hay.contains(t))
                })
                .collect(),
            Page::Artists => (0..lib.artists.len())
                .filter(|&i| terms.iter().all(|t| fold(&lib.artists[i].name).contains(t)))
                .collect(),
            Page::Genres => {
                (0..lib.genres.len()).filter(|&i| terms.iter().all(|t| fold(&lib.genres[i].name).contains(t))).collect()
            }
            _ => Vec::new(),
        };
        self.rows_key = Some(key);
    }

    pub fn invalidate_rows(&mut self) {
        self.rows_key = None;
    }

    pub fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.sort = if self.sort.0 == key {
            if self.sort.1 { (key, false) } else { (SortKey::Natural, true) }
        } else {
            (key, true)
        };
        self.invalidate_rows();
        cx.notify();
    }

    // ───────────────────────────── reprodução ─────────────────────────────

    /// Toca a lista `items` começando no item `start`.
    pub fn play_list(&mut self, items: Vec<usize>, start: usize, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        self.queue.set(items, start);
        if let Some(idx) = self.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
    }

    pub fn play_shuffled(&mut self, items: Vec<usize>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        let start = rand::random_range(0..items.len());
        self.queue.shuffle = true;
        self.queue.set(items, start);
        self.st.shuffle = true;
        if let Some(idx) = self.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
    }

    pub fn start_track(&mut self, idx: usize, start: Duration, paused: bool, cx: &mut Context<Self>) {
        if self.cast_start_track(idx, start, paused, cx) {
            return;
        }
        let Some(track) = self.library.tracks.get(idx).cloned() else { return };
        self.transition = None;
        match self.engine.load(&track, start, paused, self.gain_for(idx)) {
            Ok(()) => {
                self.failures = 0;
                self.became_current(idx, start, !paused, cx);
            }
            Err(err) => {
                log::error!("{err:#}");
                self.notify_toast(format!("Não foi possível tocar “{}”: {err}", track.title));
                self.failures += 1;
                if self.failures < 5
                    && !paused
                    && let Some(next) = self.queue.next(true)
                {
                    self.start_track(next, Duration::ZERO, false, cx);
                }
            }
        }
        cx.notify();
    }

    /// Atualiza tudo o que depende da faixa atual (UI, letra, mídia do sistema, histórico).
    fn became_current(&mut self, idx: usize, start: Duration, playing: bool, cx: &mut Context<Self>) {
        let Some(track) = self.library.tracks.get(idx).cloned() else { return };
        self.now = Some(NowPlaying { track: idx, counted: false });
        self.scrobble_track_started(idx);
        if self.st.dynamic_accent {
            self.target_accent = accent_from_rgb(track.accent);
        }
        if playing {
            self.st.push_recent(&track.path);
        }
        self.last_lyric_line = None;
        self.load_lyrics(track.path.clone(), cx);
        if let Some(media) = &mut self.media {
            media.set_metadata(
                &track.title,
                track.display_artist(),
                track.display_album(),
                track.cover.as_deref(),
                Duration::from_millis(track.duration_ms),
            );
            media.set_playback(Some(playing), start);
        }
        // Só "Recentes" depende da faixa atual; reordenar 50 mil linhas a cada troca de faixa travava a UI.
        if self.page == Page::Recent {
            self.invalidate_rows();
        }
        self.mark_dirty();
        cx.notify();
    }

    /// Ganho de normalização (dB) para a faixa, conforme o modo escolhido.
    /// Prefere tags ReplayGain; sem elas, usa a loudness medida pelo Aurora.
    pub fn gain_for(&self, idx: usize) -> Option<f32> {
        let t = self.library.tracks.get(idx)?;
        match self.st.normalization {
            Normalization::Off => None,
            Normalization::Track => t.replay_gain_db.or_else(|| t.loudness_lufs.map(|l| loudness::gain_for(l, t.peak))),
            Normalization::Album => t
                .replay_gain_album_db
                .or_else(|| self.album_gain(idx))
                .or_else(|| t.replay_gain_db.or_else(|| t.loudness_lufs.map(|l| loudness::gain_for(l, t.peak)))),
        }
    }

    fn album_gain(&self, idx: usize) -> Option<f32> {
        let key = self.library.tracks.get(idx)?.album_key();
        let album = self.library.albums.iter().find(|a| a.tracks.contains(&idx))?;
        let members = album.tracks.iter().map(|&i| &self.library.tracks[i]).filter(|t| t.album_key() == key);
        let measured: Vec<(f32, u64, Option<f32>)> =
            members.filter_map(|t| t.loudness_lufs.map(|l| (l, t.duration_ms, t.peak))).collect();
        if measured.len() < album.tracks.len() {
            return None;
        }
        let lufs = loudness::album_lufs(measured.iter().map(|&(l, d, _)| (l, d)))?;
        let peak =
            measured.iter().filter_map(|m| m.2).fold(None, |acc: Option<f32>, p| Some(acc.map_or(p, |a| a.max(p))));
        Some(loudness::gain_for(lufs, peak))
    }

    /// Prepara a transição para a próxima faixa perto do fim da atual:
    /// crossfade (outro deck) ou gapless (fila do mesmo deck).
    fn plan_transition(&mut self, cx: &mut Context<Self>) {
        if self.transition.is_some() || self.sleep == Some(SleepTimer::EndOfTrack) {
            return;
        }
        let Some(now) = self.now.as_ref().map(|n| n.track) else { return };
        // A duração das tags erra em MP3 VBR sem cabeçalho Xing: prefere a do decodificador.
        let tagged = self.library.tracks.get(now).map_or(0, |t| t.duration_ms);
        let duration = self.engine.current_duration().map_or(tagged, |d| d.as_millis() as u64);
        if duration == 0 {
            return;
        }
        let remaining = duration.saturating_sub(self.position_ms());
        // Longe do fim não há nada a preparar: evita clonar a fila a cada quadro.
        let window_ms = (self.st.crossfade_secs * 1000.0).max(6_000.0) as u64;
        if remaining > window_ms {
            return;
        }
        let mut peek = self.queue.clone();
        let Some(next) = peek.next(false) else { return };
        let Some(next_track) = self.library.tracks.get(next) else { return };
        let same_album = self.library.tracks[now].album_key() == next_track.album_key() && !next_track.album.is_empty();
        // Bit-perfect não mistura duas faixas: só gapless.
        let cf = if self.st.bit_perfect { 0.0 } else { self.st.crossfade_secs };
        let use_crossfade = cf > 0.0
            && !(self.st.crossfade_skip_album && same_album)
            && next != now
            && duration as f32 > cf * 2500.0
            && next_track.duration_ms as f32 > cf * 2500.0;

        if use_crossfade {
            if remaining as f32 > cf * 1000.0 {
                return;
            }
            let media = next_track.media();
            match self.engine.crossfade_to(media, cf, self.gain_for(next)) {
                Ok(()) => {
                    self.queue = peek;
                    self.became_current(next, Duration::ZERO, true, cx);
                    // A faixa nova já está tocando; nada pendente.
                    self.transition = None;
                }
                Err(err) => {
                    log::warn!("crossfade falhou: {err:#}");
                    self.transition = Some(Transition::Failed);
                }
            }
        } else if remaining < 6_000 {
            let media = next_track.media();
            match self.engine.queue_gapless(media, self.gain_for(next)) {
                Ok(true) => self.transition = Some(Transition::Gapless(next)),
                Ok(false) => self.transition = Some(Transition::Failed),
                Err(err) => {
                    log::warn!("não foi possível pré-carregar a próxima faixa: {err:#}");
                    self.transition = Some(Transition::Failed);
                }
            }
        }
    }

    /// Chame depois de qualquer mudança na fila: se a próxima faixa já estava pré-carregada
    /// e deixou de ser a próxima, ela é descartada e a transição é planejada de novo.
    pub fn queue_changed(&mut self) {
        if let Some(Transition::Gapless(planned)) = self.transition {
            let mut peek = self.queue.clone();
            if peek.next(false) != Some(planned) {
                self.engine.cancel_queued();
                self.transition = None;
            }
        }
    }

    /// A faixa pré-carregada começou a tocar (sem pausa).
    fn on_gapless_advance(&mut self, cx: &mut Context<Self>) {
        let Some(Transition::Gapless(idx)) = self.transition.take() else { return };
        self.queue.next(false);
        if self.queue.current() != Some(idx)
            && let Some(p) = self.queue.items.iter().position(|&i| i == idx)
        {
            self.queue.pos = Some(p);
        }
        self.became_current(idx, Duration::ZERO, true, cx);
    }

    fn load_lyrics(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.lyrics.as_ref().is_some_and(|(p, _)| *p == path) {
            return;
        }
        self.lyrics = None;
        self.online_track_started(&path, cx);
        let task = cx.background_executor().spawn({
            let path = path.clone();
            // Faixas de CUE não têm arquivo próprio: só letra da internet.
            async move { if crate::formats::cue::is_virtual(&path) { Default::default() } else { lyrics::load(&path) } }
        });
        cx.spawn(async move |this, cx| {
            let lyrics = task.await;
            let _ = this.update(cx, |app, cx| {
                if app.current_track().is_some_and(|t| t.path == path) {
                    let missing = lyrics.is_empty();
                    app.lyrics = Some((path.clone(), lyrics));
                    if missing {
                        app.fetch_online_lyrics(path, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.cast_toggle_play(cx) {
            return;
        }
        if self.engine.is_loaded() {
            if self.engine.is_paused() {
                self.engine.play();
            } else {
                self.engine.pause();
            }
            self.sync_media_playback();
        } else if let Some(idx) = self.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        } else {
            self.refresh_rows();
            let rows = if self.rows.is_empty() { (0..self.library.tracks.len()).collect() } else { self.rows.clone() };
            self.play_list(rows, 0, cx);
        }
        cx.notify();
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        match self.queue.next(true) {
            Some(idx) => self.start_track(idx, Duration::ZERO, false, cx),
            None => self.stop(cx),
        }
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) {
        if self.cast_previous(cx) {
            return;
        }
        if self.engine.is_loaded() && self.position_ms() > 3000 {
            self.engine.seek(Duration::ZERO);
        } else if let Some(idx) = self.queue.prev() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.cast_stop(cx) {
            return;
        }
        self.engine.stop();
        if let Some(media) = &mut self.media {
            media.set_playback(None, Duration::ZERO);
        }
        cx.notify();
    }

    pub fn seek_to_fraction(&mut self, f: f32) {
        if self.cast_seek_fraction(f) {
            return;
        }
        if let Some(t) = self.current_track() {
            let ms = (t.duration_ms as f32 * f.clamp(0.0, 1.0)) as u64;
            self.engine.seek(Duration::from_millis(ms));
            self.sync_media_playback();
        }
    }

    /// Busca uma posição absoluta (teclas de mídia, clique na letra), no aparelho se transmitindo.
    pub fn seek_to(&mut self, pos: Duration) {
        if self.cast_seek_to(pos) {
            return;
        }
        self.engine.seek(pos);
        self.sync_media_playback();
    }

    pub fn seek_by(&mut self, secs: f64) {
        if self.cast_seek_by(secs) {
            return;
        }
        if !self.engine.is_loaded() {
            return;
        }
        let pos = self.position_ms() as f64 / 1000.0 + secs;
        let max = self.current_track().map_or(f64::MAX, |t| t.duration_ms as f64 / 1000.0 - 0.5);
        self.engine.seek(Duration::from_secs_f64(pos.clamp(0.0, max.max(0.0))));
        self.sync_media_playback();
    }

    pub fn set_volume(&mut self, v: f32) {
        if self.cast_set_volume(v) {
            return;
        }
        self.st.volume = v.clamp(0.0, 1.0);
        self.st.muted = false;
        self.engine.set_volume(self.st.volume);
        self.mark_dirty();
    }

    pub fn toggle_mute(&mut self) {
        if self.cast_toggle_mute() {
            return;
        }
        self.st.muted = !self.st.muted;
        self.engine.set_volume(if self.st.muted { 0.0 } else { self.st.volume });
        self.mark_dirty();
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.st.speed = speed;
        self.engine.set_speed(speed);
        self.mark_dirty();
    }

    pub fn toggle_shuffle(&mut self) {
        let on = !self.queue.shuffle;
        self.queue.set_shuffle(on);
        self.queue_changed();
        self.st.shuffle = on;
        self.mark_dirty();
    }

    pub fn cycle_repeat(&mut self) {
        self.queue.repeat = self.queue.repeat.cycle();
        self.queue_changed();
        self.st.repeat = self.queue.repeat;
        self.mark_dirty();
    }

    pub fn toggle_favorite(&mut self, idx: usize) {
        if let Some(path) = self.track(idx).map(|t| t.path.clone()) {
            if !self.st.favorites.remove(&path) {
                self.st.favorites.insert(path);
            }
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    fn sync_media_playback(&mut self) {
        if self.cast_sync_media() {
            return;
        }
        let playing = if self.engine.is_loaded() { Some(!self.engine.is_paused()) } else { None };
        let pos = self.engine.position();
        if let Some(media) = &mut self.media {
            media.set_playback(playing, pos);
        }
    }

    fn on_track_end(&mut self, cx: &mut Context<Self>) {
        if self.sleep == Some(SleepTimer::EndOfTrack) {
            self.sleep = None;
            self.stop(cx);
            self.notify_toast("Timer de sono: reprodução encerrada");
            return;
        }
        match self.queue.next(false) {
            Some(idx) => self.start_track(idx, Duration::ZERO, false, cx),
            None => {
                self.engine.stop();
                self.sync_media_playback();
            }
        }
    }

    // ───────────────────────────── fila ─────────────────────────────

    pub fn add_to_queue(&mut self, tracks: Vec<usize>, next: bool) {
        let len = self.library.tracks.len();
        let tracks: Vec<usize> = tracks.into_iter().filter(|&i| i < len).collect();
        let n = tracks.len();
        if self.page == Page::Queue {
            self.selection.clear();
        }
        if next {
            for t in tracks.into_iter().rev() {
                self.queue.play_next(t);
            }
        } else {
            self.queue.append(tracks);
        }
        self.queue_changed();
        self.notify_toast(if next {
            format!("{} vai tocar em seguida", widgets::plural(n, "faixa", "faixas"))
        } else {
            format!("{} adicionada(s) à fila", widgets::plural(n, "faixa", "faixas"))
        });
        self.mark_dirty();
    }

    /// Remove linhas da fila; se a faixa atual sair, passa para a seguinte.
    pub fn remove_queue_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        let was_current = self.queue.pos.is_some_and(|p| rows.contains(&p));
        let playing = self.is_playing();
        self.queue.remove_many(rows);
        self.queue_changed();
        if was_current {
            match self.queue.current() {
                Some(i) => self.start_track(i, Duration::ZERO, !playing, cx),
                None => self.stop(cx),
            }
        }
        if self.page == Page::Queue {
            self.selection.clear();
        }
        self.mark_dirty();
    }

    /// Arrastar e soltar na fila.
    pub fn move_queue_rows(&mut self, rows: &[usize], to: usize) {
        let moved = self.queue.move_items(rows, to);
        self.queue_changed();
        if self.page == Page::Queue {
            self.selection.set(moved);
        }
        self.mark_dirty();
    }

    // ───────────────────────────── seleção ─────────────────────────────

    /// Quantidade de linhas da lista selecionável da página atual.
    pub fn list_len(&self) -> Option<usize> {
        match self.page {
            Page::Queue => Some(self.queue.items.len()),
            p if p.is_track_list() => Some(self.rows.len()),
            _ => None,
        }
    }

    /// Faixa exibida numa linha da lista atual.
    pub fn row_track(&self, row: usize) -> Option<usize> {
        match self.page {
            Page::Queue => self.queue.items.get(row).copied(),
            _ => self.rows.get(row).copied(),
        }
    }

    /// Linhas e faixas selecionadas, na ordem de exibição.
    pub fn selected_rows_tracks(&self) -> (Vec<usize>, Vec<usize>) {
        self.selection.rows().into_iter().filter_map(|r| self.row_track(r).map(|t| (r, t))).unzip()
    }

    /// Clique numa linha: simples, ⌘/Ctrl (alterna) ou Shift (intervalo).
    pub fn click_row(&mut self, row: usize, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        if modifiers.shift {
            self.selection.extend_to(row);
        } else if modifiers.secondary(cx) {
            self.selection.toggle(row);
        } else {
            self.selection.select_only(row);
        }
        cx.notify();
    }

    /// Abre o menu de contexto para a seleção (ou só para a linha, se ela não estiver selecionada).
    pub fn open_row_menu(&mut self, row: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selection.contains(row) {
            self.selection.select_only(row);
        }
        let (rows, tracks) = self.selected_rows_tracks();
        let origin = match self.page {
            Page::Playlist(playlist) => MenuOrigin::Playlist { playlist },
            Page::Queue => MenuOrigin::Queue,
            _ => MenuOrigin::Library,
        };
        self.menu = Some(ContextMenu { position, tracks, rows, origin, show_playlists: false });
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(len) = self.list_len() {
            self.selection.select_all(len);
            cx.notify();
        }
    }

    pub fn step_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(len) = self.list_len() else { return };
        if let Some(row) = self.selection.step(delta, extend, len) {
            self.list_scroll.scroll_to_item(row, gpui::ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Enter: uma linha toca a lista a partir dela; várias viram a nova fila.
    pub fn play_selection(&mut self, cx: &mut Context<Self>) {
        let (rows, tracks) = self.selected_rows_tracks();
        match (self.page, rows.as_slice()) {
            (_, []) => {}
            (Page::Queue, [row, ..]) => {
                if let Some(i) = self.queue.jump(*row) {
                    self.start_track(i, Duration::ZERO, false, cx);
                }
            }
            (_, [row]) => {
                let all = self.rows.clone();
                self.play_list(all, *row, cx);
            }
            _ => self.play_list(tracks, 0, cx),
        }
        cx.notify();
    }

    /// Delete/Backspace: remove a seleção da playlist ou da fila aberta.
    pub fn remove_selection(&mut self, cx: &mut Context<Self>) {
        let (rows, tracks) = self.selected_rows_tracks();
        if rows.is_empty() {
            return;
        }
        match self.page {
            Page::Queue => self.remove_queue_rows(&rows, cx),
            Page::Playlist(p) => {
                self.remove_from_playlist_many(p, &tracks);
                self.selection.clear();
            }
            _ => return,
        }
        cx.notify();
    }

    /// Favorita todas; se todas já forem favoritas, desfavorita todas.
    pub fn toggle_favorites(&mut self, tracks: &[usize]) {
        let all = !tracks.is_empty() && tracks.iter().all(|&t| self.is_favorite(t));
        for &t in tracks {
            if self.is_favorite(t) == all {
                self.toggle_favorite(t);
            }
        }
    }

    // ───────────────────────────── playlists ─────────────────────────────

    pub fn create_playlist(&mut self, name: String, tracks: Vec<usize>, cx: &mut Context<Self>) {
        let name = if name.trim().is_empty() {
            format!("Playlist {}", self.st.playlists.len() + 1)
        } else {
            name.trim().to_string()
        };
        let paths = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        self.st.playlists.push(Playlist { name: name.clone(), tracks: paths });
        self.notify_toast(format!("Playlist “{name}” criada"));
        self.mark_dirty();
        self.invalidate_rows();
        let idx = self.st.playlists.len() - 1;
        self.navigate(Page::Playlist(idx), cx);
    }

    pub fn add_to_playlist(&mut self, playlist: usize, tracks: &[usize]) {
        let paths: Vec<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        if let Some(pl) = self.st.playlists.get_mut(playlist) {
            let mut added = 0;
            for p in paths {
                if !pl.tracks.contains(&p) {
                    pl.tracks.push(p);
                    added += 1;
                }
            }
            let msg = format!("{} adicionada(s) a “{}”", widgets::plural(added, "faixa", "faixas"), pl.name);
            self.notify_toast(msg);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    pub fn remove_from_playlist(&mut self, playlist: usize, track: usize) {
        let Some(path) = self.track(track).map(|t| t.path.clone()) else { return };
        if let Some(pl) = self.st.playlists.get_mut(playlist) {
            pl.tracks.retain(|p| *p != path);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    pub fn remove_from_playlist_many(&mut self, playlist: usize, tracks: &[usize]) {
        let paths: Vec<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        if let Some(pl) = self.st.playlists.get_mut(playlist) {
            let before = pl.tracks.len();
            pl.tracks.retain(|p| !paths.contains(p));
            let removed = before - pl.tracks.len();
            let msg = format!("{} removida(s) de “{}”", widgets::plural(removed, "faixa", "faixas"), pl.name);
            self.notify_toast(msg);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    /// Arrastar e soltar numa playlist: `tracks` vão para a posição da faixa `target`.
    pub fn move_in_playlist_to(&mut self, playlist: usize, tracks: &[usize], target: usize) {
        let paths: Vec<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        let Some(target) = self.track(target).map(|t| t.path.clone()) else { return };
        if let Some(pl) = self.st.playlists.get_mut(playlist)
            && let Some(to) = pl.tracks.iter().position(|p| *p == target)
        {
            let indices: Vec<usize> =
                pl.tracks.iter().enumerate().filter(|(_, p)| paths.contains(p)).map(|(i, _)| i).collect();
            crate::queue::move_indices(&mut pl.tracks, &indices, to);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    pub fn move_in_playlist(&mut self, playlist: usize, track: usize, delta: isize) {
        let Some(path) = self.track(track).map(|t| t.path.clone()) else { return };
        if let Some(pl) = self.st.playlists.get_mut(playlist)
            && let Some(i) = pl.tracks.iter().position(|p| *p == path)
        {
            let j = i as isize + delta;
            if j >= 0 && (j as usize) < pl.tracks.len() {
                pl.tracks.swap(i, j as usize);
                self.invalidate_rows();
                self.mark_dirty();
            }
        }
    }

    pub fn delete_playlist(&mut self, playlist: usize, cx: &mut Context<Self>) {
        if playlist < self.st.playlists.len() {
            let pl = self.st.playlists.remove(playlist);
            self.notify_toast(format!("Playlist “{}” excluída", pl.name));
            // Ajusta páginas que apontam para playlists com índice deslocado.
            let fix = |p: Page| match p {
                Page::Playlist(i) if i == playlist => Page::Songs,
                Page::Playlist(i) if i > playlist => Page::Playlist(i - 1),
                p => p,
            };
            self.page = fix(self.page);
            self.history = self.history.iter().map(|&p| fix(p)).collect();
            self.invalidate_rows();
            self.mark_dirty();
            cx.notify();
        }
    }

    pub fn export_playlist(&mut self, playlist: usize, cx: &mut Context<Self>) {
        let Some(pl) = self.st.playlists.get(playlist) else { return };
        let entries: Vec<(PathBuf, String, u64)> = pl
            .tracks
            .iter()
            .map(|p| {
                let t = self.library.by_path.get(p).map(|&i| &self.library.tracks[i]);
                let label = t.map_or_else(
                    || p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    |t| format!("{} - {}", t.display_artist(), t.title),
                );
                (p.clone(), label, t.map_or(0, |t| t.duration_ms))
            })
            .collect();
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
        let name = format!("{}.m3u8", sanitize(&pl.name));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let result = state::export_m3u(&path, &entries);
                let _ = this.update(cx, |app, cx| {
                    match result {
                        Ok(()) => app.notify_toast(format!("Exportada para {}", path.display())),
                        Err(e) => app.notify_toast(format!("Falha ao exportar: {e}")),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn import_playlist(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Importar".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    for path in paths {
                        match state::import_m3u(&path) {
                            Ok(tracks) => {
                                let name =
                                    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                                let missing: Vec<PathBuf> =
                                    tracks.iter().filter(|p| !app.library.by_path.contains_key(*p)).cloned().collect();
                                app.st.playlists.push(Playlist { name: name.clone(), tracks });
                                app.notify_toast(format!("Playlist “{name}” importada"));
                                // Arquivos fora da biblioteca entram nela para poderem tocar.
                                if !missing.is_empty() {
                                    app.st.folders.extend(missing);
                                    app.start_scan(cx);
                                }
                            }
                            Err(e) => app.notify_toast(format!("Falha ao importar: {e}")),
                        }
                    }
                    app.invalidate_rows();
                    app.mark_dirty();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ───────────────────────────── biblioteca ─────────────────────────────

    pub fn prompt_add_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Adicionar à biblioteca".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| app.add_paths(paths, cx));
            }
        })
        .detach();
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut added = 0;
        for p in paths {
            let covered = self.st.folders.iter().any(|f| p.starts_with(f));
            if !covered && (p.is_dir() || library::is_audio(&p)) {
                self.st.folders.retain(|f| !f.starts_with(&p));
                self.st.folders.push(p);
                added += 1;
            }
        }
        if added > 0 {
            self.mark_dirty();
            self.start_scan(cx);
        } else {
            self.notify_toast("Esses itens já fazem parte da biblioteca");
        }
        cx.notify();
    }

    pub fn remove_folder(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.st.folders.len() {
            self.st.folders.remove(i);
            self.mark_dirty();
            self.start_scan(cx);
        }
    }

    pub fn start_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.scan.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let folders = self.st.folders.clone();
        let previous: HashMap<PathBuf, Track> =
            self.library.tracks.iter().map(|t| (t.path.clone(), t.clone())).collect();
        let progress = Arc::new(ScanProgress::default());
        self.scan = Some(progress.clone());
        let task = cx.background_executor().spawn({
            let progress = progress.clone();
            async move {
                let tracks = library::scan(&folders, &previous, progress.clone());
                if progress.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let lib = Library::from_tracks(tracks);
                lib.save_cache();
                Some(lib)
            }
        });
        cx.spawn(async move |this, cx| {
            if let Some(lib) = task.await {
                let _ = this.update(cx, |app, cx| {
                    if app.scan.as_ref().is_some_and(|p| Arc::ptr_eq(p, &progress)) {
                        app.scan = None;
                        app.replace_library(lib, true, cx);
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn replace_library(&mut self, lib: Library, announce: bool, cx: &mut Context<Self>) {
        let old_paths: Vec<PathBuf> = self.library.tracks.iter().map(|t| t.path.clone()).collect();
        let map = |i: usize| old_paths.get(i).and_then(|p| lib.by_path.get(p).copied());
        let had_queue = !self.queue.items.is_empty();
        self.queue.remap(map);
        if !had_queue && self.queue.items.is_empty() {
            let restored: Vec<usize> = self.st.last_queue.iter().filter_map(|p| lib.by_path.get(p).copied()).collect();
            if !restored.is_empty() {
                self.queue.restore(restored, self.st.last_index);
            }
        }
        self.selection.clear();
        let now = self.now.take().and_then(|n| map(n.track).map(|t| NowPlaying { track: t, counted: n.counted }));
        self.now = now;
        // Tudo o que ainda guarda índices da biblioteca antiga precisa ser remapeado ou descartado.
        self.menu = None;
        if let Some(Modal { kind: ModalKind::NewPlaylist { tracks }, .. }) = &mut self.modal {
            *tracks = tracks.iter().filter_map(|&i| map(i)).collect();
        }
        self.transition = match self.transition {
            Some(Transition::Gapless(i)) => map(i).map(Transition::Gapless).or(Some(Transition::Failed)),
            other => other,
        };
        // Páginas de álbum/artista/gênero: reencontra o mesmo item pelo nome na biblioteca nova.
        let old_lib = &self.library;
        let remap_page = |p: Page| match p {
            Page::Album(i) => old_lib
                .albums
                .get(i)
                .and_then(|a| lib.albums.iter().position(|b| b.title == a.title && b.artist == a.artist))
                .map_or(Page::Albums, Page::Album),
            Page::Artist(i) => old_lib
                .artists
                .get(i)
                .and_then(|a| lib.artists.iter().position(|b| b.name == a.name))
                .map_or(Page::Artists, Page::Artist),
            Page::Genre(i) => old_lib
                .genres
                .get(i)
                .and_then(|g| lib.genres.iter().position(|b| b.name == g.name))
                .map_or(Page::Genres, Page::Genre),
            Page::Folder(i) => old_lib
                .folders
                .get(i)
                .and_then(|f| lib.folders.iter().position(|b| b.path == f.path))
                .map_or(Page::Folders, Page::Folder),
            p => p,
        };
        self.page = remap_page(self.page);
        self.history = self.history.iter().map(|&p| remap_page(p)).collect();
        let n = lib.tracks.len();
        self.library = lib;
        self.online_library_replaced(cx);
        self.invalidate_rows();
        self.start_analysis(cx);
        if announce {
            self.notify_toast(format!("Biblioteca atualizada · {}", widgets::plural(n, "faixa", "faixas")));
        }

        if self.now.is_none()
            && !self.engine.is_loaded()
            && let Some(idx) = self.queue.current()
        {
            let pos = Duration::from_millis(self.st.last_position_ms);
            self.start_track(idx, pos, true, cx);
        }
        cx.notify();
    }

    // ───────────────────────────── loudness ─────────────────────────────

    /// Mede, em segundo plano e aos poucos, a loudness das faixas sem tag ReplayGain.
    pub fn start_analysis(&mut self, cx: &mut Context<Self>) {
        self.analysis_generation += 1;
        self.analysis_cancel.store(true, Ordering::Relaxed);
        let generation = self.analysis_generation;
        let mut pending = Vec::new();
        for t in &mut self.library.tracks {
            if t.analyzed {
                continue;
            }
            if t.replay_gain_db.is_some() {
                t.analyzed = true;
            } else {
                pending.push((t.path.clone(), t.media()));
            }
        }
        if pending.is_empty() {
            self.analysis = None;
            return;
        }
        let total = pending.len();
        self.analysis = Some((0, total));

        // Poucos trabalhadores puxando de uma fila comum: nenhum espera pelo mais lento de um
        // lote, e sobra pelo menos um núcleo para a interface e o áudio.
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 4);
        let pending = Arc::new(pending);
        let next = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        self.analysis_cancel = cancel.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..workers.min(total) {
            let (pending, next, cancel, tx) = (pending.clone(), next.clone(), cancel.clone(), tx.clone());
            let _ = std::thread::Builder::new().name("loudness".into()).spawn(move || {
                while !cancel.load(Ordering::Relaxed) {
                    let Some((path, media)) = pending.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let m = loudness::analyze(media.clone());
                    if tx.send((path.clone(), m)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);

        cx.spawn(async move |this, cx| {
            let mut done = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let mut results = Vec::new();
                let finished = loop {
                    match rx.try_recv() {
                        Ok(r) => results.push(r),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
                    }
                };
                done += results.len();
                let keep_going = this
                    .update(cx, |app, cx| {
                        if app.analysis_generation != generation {
                            return false;
                        }
                        if !results.is_empty() {
                            for (path, m) in results {
                                if let Some(&i) = app.library.by_path.get(&path) {
                                    let t = &mut app.library.tracks[i];
                                    t.analyzed = true;
                                    if let Some(m) = m {
                                        t.loudness_lufs = Some(m.lufs);
                                        t.peak = Some(m.peak);
                                    }
                                }
                            }
                            app.analysis = Some((done, total));
                            app.request_cache_save();
                        }
                        if finished {
                            app.analysis = None;
                            app.flush_cache_save();
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going || finished {
                    // Geração nova (ou app fechado): os trabalhadores param na próxima faixa.
                    cancel.store(true, Ordering::Relaxed);
                    return;
                }
            }
        })
        .detach();
    }

    /// Marca o cache da biblioteca para ser gravado. As gravações são agrupadas (no máximo
    /// uma por minuto): com 50 mil faixas o cache tem ~30 MB e gravar a cada lote de
    /// análise significava gigabytes escritos e travadas na interface.
    pub fn request_cache_save(&mut self) {
        self.cache_dirty = true;
    }

    /// Grava agora se houver mudanças pendentes (fim de análise, fim das capas, ao sair).
    pub fn flush_cache_save(&mut self) {
        if self.cache_dirty && self.scan.is_none() && !self.library_loading {
            self.cache_dirty = false;
            self.last_cache_save = Instant::now();
            Library::save_tracks_cache(self.library.tracks.clone());
        }
    }

    // ───────────────────────────── equalizador ─────────────────────────────

    pub fn set_eq_enabled(&mut self, on: bool) {
        self.st.eq_enabled = on;
        self.engine.params.set_enabled(on);
        self.mark_dirty();
    }

    pub fn set_eq_gain(&mut self, band: usize, db: f32) {
        let db = (db * 2.0).round() / 2.0;
        if band < EQ_BANDS {
            self.st.eq_gains[band] = db;
            self.engine.params.set_gain(band, db);
            self.st.eq_preset = "Personalizado".into();
            if !self.st.eq_enabled {
                self.set_eq_enabled(true);
            }
            self.mark_dirty();
        }
    }

    pub fn set_preamp(&mut self, db: f32) {
        let db = (db * 2.0).round() / 2.0;
        self.st.eq_preamp = db;
        self.engine.params.set_preamp(db);
        self.mark_dirty();
    }

    pub fn apply_preset(&mut self, name: &str) {
        if let Some((n, gains)) = EQ_PRESETS.iter().find(|(n, _)| *n == name) {
            for (i, g) in gains.iter().enumerate() {
                self.st.eq_gains[i] = *g;
                self.engine.params.set_gain(i, *g);
            }
            // Evita clipping: compensa o maior reforço com pré-amplificação negativa.
            let max = gains.iter().copied().fold(0.0f32, f32::max);
            self.set_preamp(-(max * 0.5).round());
            self.st.eq_preset = n.to_string();
            self.set_eq_enabled(true);
        }
    }

    // ───────────────────────────── ciclo ─────────────────────────────

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.cast_tick(cx);
        changed |= self.output_tick(cx);

        // Transmitindo, o motor local fica parado: eventos dele não avançam a fila.
        match self.engine.poll().filter(|_| !self.is_casting()) {
            Some(EngineEvent::Advanced) => {
                self.on_gapless_advance(cx);
                changed = true;
            }
            Some(EngineEvent::Ended) => {
                self.transition = None;
                self.on_track_end(cx);
                changed = true;
            }
            None => {}
        }
        if self.is_playing() && !self.is_casting() {
            self.plan_transition(cx);
        }

        let commands = self.media.as_ref().map(|m| m.poll()).unwrap_or_default();
        for cmd in commands {
            changed = true;
            match cmd {
                MediaCommand::Play => {
                    if !self.is_playing() {
                        self.toggle_play(cx)
                    }
                }
                MediaCommand::Pause => {
                    if self.is_playing() {
                        self.toggle_play(cx)
                    }
                }
                MediaCommand::Toggle => self.toggle_play(cx),
                MediaCommand::Next => self.next(cx),
                MediaCommand::Previous => self.previous(cx),
                MediaCommand::Stop => self.stop(cx),
                MediaCommand::SeekBy(s) => self.seek_by(s),
                MediaCommand::SetPosition(p) => self.seek_to(p),
                MediaCommand::SetVolume(v) => self.set_volume(v as f32),
            }
        }

        if let Some(SleepTimer::At(at)) = self.sleep
            && Instant::now() >= at
        {
            self.sleep = None;
            self.engine.pause();
            self.sync_media_playback();
            self.notify_toast("Timer de sono: reprodução pausada");
            changed = true;
        }

        let playing = self.is_playing();
        self.scrobble_tick(playing, cx);
        if playing {
            let pos = self.position_ms();
            let duration = self.current_track().map_or(0, |t| t.duration_ms);
            if let Some(now) = &mut self.now
                && !now.counted
                && (pos > 30_000 || (duration > 0 && pos * 2 > duration))
            {
                now.counted = true;
                let path = self.library.tracks[now.track].path.clone();
                self.st.last_played.insert(path.clone(), crate::smart::now_secs());
                *self.st.play_counts.entry(path).or_insert(0) += 1;
                self.mark_dirty();
            }
            if self.media_synced.elapsed() > Duration::from_secs(5) {
                self.media_synced = Instant::now();
                self.sync_media_playback();
            }
        }

        let viz_visible = self.page == Page::NowPlaying || self.engine.is_loaded();
        if viz_visible {
            self.spectrum.update(&self.engine.analyzer, playing);
        }

        if self.cache_dirty && self.last_cache_save.elapsed() > Duration::from_secs(60) {
            self.flush_cache_save();
        }

        let thumbs = crate::thumbs::generation();
        if thumbs != self.thumbs_seen {
            self.thumbs_seen = thumbs;
            changed = true;
        }

        if !theme::close(self.accent, self.target_accent) {
            self.accent = lerp_hsla(self.accent, self.target_accent, 0.08);
            changed = true;
        }

        if self.toast.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(4)) {
            self.toast = None;
            changed = true;
        }

        self.tags_tick(cx);
        self.watch_tick(cx);

        if self.dirty && self.last_save.elapsed() > Duration::from_secs(3) {
            self.persist();
        }

        if playing || changed || self.scan.is_some() || self.spectrum.peak > 0.001 {
            cx.notify();
        }
    }
}

fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect()
}

#[cfg(target_os = "windows")]
fn platform_hwnd(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn platform_hwnd(_window: &Window) -> Option<*mut std::ffi::c_void> {
    None
}

pub fn open_window(cx: &mut App) {
    use gpui::{
        Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, point, px,
        size,
    };

    let background = if cfg!(target_os = "windows") {
        WindowBackgroundAppearance::MicaAltBackdrop
    } else {
        WindowBackgroundAppearance::Blurred
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1320.0), px(840.0)), cx))),
        titlebar: Some(TitlebarOptions {
            title: Some("Aurora".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(18.0), px(20.0))),
        }),
        window_background: background,
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        window_min_size: Some(size(px(980.0), px(640.0))),
        window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Server),
        app_id: Some(crate::paths::APP_ID.to_string()),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| cx.new(|cx| Aurora::new(window, cx)));
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => {
            cx.update(|cx| cx.activate(true));
            if let Err(err) = handle.update(cx, |_: &mut Aurora, window, _| window.activate_window()) {
                log::warn!("não foi possível ativar a janela: {err:#}");
            }
        }
        Err(err) => {
            log::error!("não foi possível abrir a janela: {err:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

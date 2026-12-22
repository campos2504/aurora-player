//! Interface: um único `Entity<Aurora>` guarda o estado do player e desenha tudo.

mod actions;
mod bottom_nav;
mod browse;
mod cast_menu;
mod context_menu;
mod dnd;
mod folder_view;
mod image_lru;
mod input;
#[cfg(target_os = "macos")]
pub(crate) mod menus;
mod metrics;
mod now_playing;
mod online;
mod output_menu;
mod overlays;
mod page;
mod pages;
mod player_bar;
mod rating;
pub mod responsive;
mod scrobble_settings;
pub mod selection;
mod settings;
mod sidebar;
mod smart_ui;
mod tag_editor;
pub mod theme;
mod view;
mod watch;
mod widgets;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Hsla, KeyBinding, PathPromptOptions, Pixels, Point,
    Subscription, Task, UniformListScrollHandle, Window, actions,
};

use crate::audio::{AudioEngine, EngineEvent};
use crate::dsp::{EQ_BANDS, Spectrum};
use crate::equalizer::{EqPreset, Equalizer};
use crate::library::{self, Library, Track, TrackIx, TrackRemap};
use crate::library_source;
use crate::library_store::{AnalysisJob, LibraryStore};
use crate::loudness;
use crate::lyrics::{self, Lyrics};
use crate::media::{MediaCommand, SystemMedia};
pub use crate::playback::{NowPlaying, SleepTimer, Transition};
use crate::playback::{Playback, PlaybackConfig, PlaybackEvent, TrackEnd};
use crate::queue::Queue;
use crate::state::{self, PersistedState, Playlist};
pub use browse::{Browse, RowSource, Search, SortKey};
pub use dnd::{DragPreview, DragSource, DraggedTracks};
use input::{InputStyle, TextInput, key};
pub use page::{Page, PageKind};
pub use selection::{RowIx, Selection};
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
    /// Layout compacto: folha com o restante da navegação (o que não cabe nas abas).
    Library,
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
    pub tracks: Vec<TrackIx>,
    /// Linhas correspondentes (na lista da página ou na fila).
    pub rows: Vec<RowIx>,
    pub origin: MenuOrigin,
    pub show_playlists: bool,
}

pub enum ModalKind {
    NewPlaylist { tracks: Vec<TrackIx> },
    RenamePlaylist(usize),
    DeletePlaylist(usize),
}

/// Camadas sobrepostas abertas (no máximo uma de cada).
#[derive(Default)]
pub struct Overlays {
    pub menu: Option<ContextMenu>,
    pub modal: Option<Modal>,
    pub popover: Option<Popover>,
    /// Aviso flutuante e quando apareceu.
    pub toast: Option<(String, Instant)>,
}

pub struct Modal {
    pub kind: ModalKind,
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

/// Linhas e faixas selecionadas (na ordem de exibição), prontas para arrastar.
pub type DragPayload = (Arc<[RowIx]>, Arc<[TrackIx]>);

pub struct Aurora {
    focus: FocusHandle,
    /// Biblioteca, varredura, medição de loudness e gravação do cache.
    store: LibraryStore,
    st: PersistedState,
    /// Fila, faixa atual, transições, timer de sono e o motor de áudio.
    playback: Playback,
    eq: Equalizer,
    spectrum: Spectrum,
    lyrics: Option<(PathBuf, Lyrics)>,
    lyrics_scroll: UniformListScrollHandle,
    last_lyric_line: Option<usize>,
    online: online::OnlineState,
    media: Option<SystemMedia>,
    media_synced: Instant,

    /// Página, histórico, busca, ordem, linhas e seleção.
    browse: Browse,

    drag: Option<Drag>,
    seek_preview: Option<f32>,
    seek_slot: BoundsSlot,
    volume_slot: BoundsSlot,
    eq_slots: Vec<BoundsSlot>,
    preamp_slot: BoundsSlot,
    hover_bar: bool,
    /// Layout da janela neste quadro (largo ou compacto, toque, áreas seguras).
    layout: responsive::Layout,
    /// "Tocando agora" compacto: letra no lugar da capa.
    np_lyrics: bool,
    /// Layout compacto: campo de busca aberto no cabeçalho (senão, só o ícone).
    search_open: bool,

    /// Menu de contexto, diálogo, popover e aviso.
    overlays: Overlays,
    cast: crate::cast::CastState,
    tags: tag_editor::TagState,
    watch: watch::WatchState,
    smart: smart_ui::SmartUi,
    audio_out: output_menu::OutputUi,
    scrobble: scrobble_settings::ScrobbleState,

    accent: Hsla,
    target_accent: Hsla,
    window_title: String,
    /// Última geração de miniaturas vista (redesenha quando novas capas ficam prontas).
    thumbs_seen: u64,
    dirty: bool,
    last_save: Instant,
    _tick: Task<()>,
}

impl Aurora {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (st, state_warning) = PersistedState::load();
        let mut engine = AudioEngine::with_output(st.output_device.clone(), st.bit_perfect);
        engine.set_volume(if st.muted { 0.0 } else { st.volume });
        engine.set_speed(st.speed);
        let eq = Equalizer::from_state(engine.dsp_params(), &st);

        // O cache da biblioteca (dezenas de MB com 50 mil faixas) é lido em segundo plano;
        // a fila salva é restaurada quando ele for aplicado (`replace_library`).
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
        // O campo focado saiu da tela: sem devolver o foco, nenhum atalho funcionaria até um clique.
        cx.on_focus_lost(window, |app, window, cx| window.focus(&app.focus, cx)).detach();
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
            store: LibraryStore::default(),
            playback: Playback::new(engine, queue),
            eq,
            spectrum: Spectrum::new(64),
            lyrics: None,
            lyrics_scroll: UniformListScrollHandle::new(),
            last_lyric_line: None,
            online: online::OnlineState::load(),
            media: None,
            media_synced: Instant::now(),
            browse: Browse::new(search),
            drag: None,
            seek_preview: None,
            seek_slot: Default::default(),
            volume_slot: Default::default(),
            eq_slots: (0..EQ_BANDS).map(|_| BoundsSlot::default()).collect(),
            preamp_slot: Default::default(),
            hover_bar: false,
            layout: Default::default(),
            np_lyrics: false,
            search_open: false,
            overlays: Overlays::default(),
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
            dirty: false,
            last_save: Instant::now(),
            st,
            _tick: tick,
        };

        app.media = SystemMedia::new(platform_hwnd(window));
        if let Some(err) = app.playback.output.device_error.clone() {
            app.notify_toast(format!("Sem saída de áudio: {err}"));
        } else if let (Some(wanted), Some(out)) = (&app.st.output_device, app.playback.output.output())
            && out.fell_back
        {
            app.notify_toast(format!("“{wanted}” não está disponível · tocando em {}", out.device));
        }

        if let Some(msg) = state_warning {
            app.notify_toast(msg);
        }
        cx.on_app_quit(|app, _| {
            app.save_before_exit();
            async {}
        })
        .detach();
        // Fechar a janela libera o Aurora antes de o app encerrar, e o aviso acima não chega.
        cx.on_release(|app, _| app.save_before_exit()).detach();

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
                app.store.loading = false;
                let source = app.library_source();
                let ready = app.source_ready(&source);
                // Sem permissão para ler o aparelho, as faixas do cache não tocariam: fica a tela
                // que pede o acesso.
                let usable = ready || matches!(source, library_source::Source::Folders(_));
                match lib {
                    // Uma varredura pedida enquanto o cache carregava já trouxe algo mais novo.
                    Some(lib) if usable && app.store.library.tracks.is_empty() => {
                        app.replace_library(lib, &[], false, cx)
                    }
                    _ => app.start_analysis(cx),
                }
                if ready {
                    app.start_scan(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ───────────────────────── acesso para testes e ferramentas ─────────────────────────

    pub fn library(&self) -> &Library {
        &self.store.library
    }

    pub fn state(&self) -> &PersistedState {
        &self.st
    }

    pub fn state_mut(&mut self) -> &mut PersistedState {
        &mut self.st
    }

    pub fn browse(&self) -> &Browse {
        &self.browse
    }

    pub fn browse_mut(&mut self) -> &mut Browse {
        &mut self.browse
    }

    pub fn overlays(&self) -> &Overlays {
        &self.overlays
    }

    pub fn overlays_mut(&mut self) -> &mut Overlays {
        &mut self.overlays
    }

    pub fn playback(&self) -> &Playback {
        &self.playback
    }

    pub fn playback_mut(&mut self) -> &mut Playback {
        &mut self.playback
    }

    pub fn tag_editor_open(&self) -> bool {
        self.tags.editor.is_some()
    }

    /// Fecha o editor de tags sem devolver o foco (para quem não tem uma janela à mão).
    pub fn dismiss_tag_editor(&mut self) {
        self.tags.editor = None;
    }

    pub fn set_smart_delete_confirmation(&mut self, playlist: Option<usize>) {
        self.smart.confirm_delete = playlist;
    }

    /// "Tocando agora" compacto: letra (`true`) ou capa.
    pub fn set_lyrics_view(&mut self, lyrics: bool) {
        self.np_lyrics = lyrics;
    }

    /// Congela o que anima (espectro, transição da cor, linha da letra) para capturas de tela.
    pub fn freeze_visuals(&mut self, bars: &[f32], lyric_line: Option<usize>) {
        for (b, v) in self.spectrum.bars.iter_mut().zip(bars) {
            *b = *v;
        }
        self.accent = self.target_accent;
        self.last_lyric_line = lyric_line;
    }

    pub fn theme(&self) -> Theme {
        Theme::new(self.accent)
    }

    pub fn track(&self, idx: TrackIx) -> Option<&Track> {
        self.store.library.get(idx)
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.playback.now.as_ref().and_then(|n| self.store.library.get(n.track))
    }

    pub fn is_playing(&self) -> bool {
        if let Some(c) = &self.cast.session {
            return c.is_playing();
        }
        self.playback.is_playing_locally()
    }

    pub fn position_ms(&self) -> u64 {
        if let Some(c) = &self.cast.session {
            return c.position_ms();
        }
        self.playback.position_ms()
    }

    pub fn is_favorite(&self, idx: TrackIx) -> bool {
        self.track(idx).is_some_and(|t| self.st.favorites.contains(&t.path))
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn notify_toast(&mut self, msg: impl Into<String>) {
        self.overlays.toast = Some((msg.into(), Instant::now()));
    }

    /// Grava tudo o que está pendente e espera as gravações terminarem.
    fn save_before_exit(&mut self) {
        self.flush_pending_tag_writes();
        self.persist();
        self.store.flush_cache_save();
        crate::fsutil::flush();
    }

    fn persist(&mut self) {
        let queue = &self.playback.queue;
        // Antes da biblioteca carregar a fila ainda está vazia: não apaga a fila salva.
        let queue_pending = queue.items.is_empty() && (self.store.scan.is_some() || self.store.loading);
        // Arquivos avulsos não são restaurados: só com eles na fila, vale a última fila da biblioteca.
        let only_loose = !queue.items.is_empty() && queue.items.iter().all(|i| i.is_loose());
        if !queue_pending && !only_loose {
            self.st.last_queue = queue
                .items
                .iter()
                .filter(|i| !i.is_loose())
                .filter_map(|&i| self.track(i).map(|t| t.path.clone()))
                .collect();
            // Com uma avulsa tocando no fim da fila, a posição fica na última faixa que sobra.
            let last = self.st.last_queue.len().saturating_sub(1);
            self.st.last_index =
                queue.pos.map(|p| queue.items.iter().take(p).filter(|i| !i.is_loose()).count().min(last));
        }
        self.st.last_position_ms = if only_loose {
            self.st.last_position_ms
        } else if self.playback.current().is_some_and(TrackIx::is_loose) {
            0
        } else if self.playback.output.is_loaded() {
            self.position_ms()
        } else if self.store.loading {
            self.st.last_position_ms
        } else {
            0
        };
        self.st.shuffle = self.playback.queue.shuffle;
        self.st.repeat = self.playback.queue.repeat;
        self.eq.save_to(&mut self.st);
        self.st.save();
        self.dirty = false;
        self.last_save = Instant::now();
    }

    // ───────────────────────────── navegação ─────────────────────────────

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.browse.page != page {
            self.browse.history.push(self.browse.page);
            if self.browse.history.len() > 50 {
                self.browse.history.remove(0);
            }
            self.browse.page = page;
            self.browse.list_scroll = UniformListScrollHandle::new();
            self.browse.selection.clear();
            self.overlays.menu = None;
            if self.overlays.popover == Some(Popover::Library) {
                self.overlays.popover = None;
            }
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
        if let Some(prev) = self.browse.history.pop() {
            self.browse.page = prev;
            self.browse.list_scroll = UniformListScrollHandle::new();
            self.browse.selection.clear();
            self.overlays.menu = None;
            cx.notify();
        }
    }

    pub fn refresh_rows(&mut self) {
        let b = &self.browse;
        let key = (
            b.page,
            b.search.text.clone(),
            b.sort.0,
            b.sort.1,
            self.store.library.tracks.len()
                ^ self.st.playlists.len() << 32
                ^ self.st.favorites.len() << 48
                ^ self.st.smart_playlists.len() << 40,
        );
        if b.rows_key.as_ref() == Some(&key) {
            return;
        }
        let src = self.row_source();
        let rows = src.rows(b.page, &b.search.text, b.sort);
        let grid = src.grid(b.page, &b.search.text);
        let b = &mut self.browse;
        // Mesma página, busca e ordem: a seleção acompanha as faixas; senão, é descartada.
        let view = (b.page, b.search.text.clone(), b.sort.0, b.sort.1);
        if b.rows_view.as_ref() != Some(&view) {
            if b.page != Page::Queue {
                b.selection.clear();
            }
            b.rows_view = Some(view);
        } else if rows != b.rows {
            b.selection.remap(&b.rows, &rows);
        }
        b.rows = rows;
        b.grid = grid;
        b.rows_key = Some(key);
    }

    /// Biblioteca e listas do usuário para calcular as linhas das páginas.
    pub fn row_source(&self) -> RowSource<'_> {
        RowSource { lib: &self.store.library, st: &self.st, smart_seed: self.smart.seed }
    }

    pub fn invalidate_rows(&mut self) {
        self.browse.rows_key = None;
    }

    pub fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.browse.sort = if self.browse.sort.0 == key {
            if self.browse.sort.1 { (key, false) } else { (SortKey::Natural, true) }
        } else {
            (key, true)
        };
        self.invalidate_rows();
        cx.notify();
    }

    // ───────────────────────────── reprodução ─────────────────────────────

    /// Toca a lista `items` começando no item `start`.
    pub fn play_list(&mut self, items: Vec<TrackIx>, start: usize, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        self.playback.queue.set(items, start);
        if let Some(idx) = self.playback.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
    }

    pub fn play_shuffled(&mut self, items: Vec<TrackIx>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        let start = rand::random_range(0..items.len());
        self.playback.queue.shuffle = true;
        self.playback.queue.set(items, start);
        self.st.shuffle = true;
        if let Some(idx) = self.playback.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
    }

    pub fn start_track(&mut self, idx: TrackIx, start: Duration, paused: bool, cx: &mut Context<Self>) {
        if self.cast_start_track(idx, start, paused, cx) {
            return;
        }
        let events = self.playback.start_track(&self.store.library, &self.playback_config(), idx, start, paused);
        self.apply_playback_events(events, cx);
        cx.notify();
    }

    /// Recarrega a faixa em `pos` (tocando ou pausada) sem perder a contagem nas estatísticas
    /// (troca da saída de áudio ou do aparelho de transmissão).
    fn reload_track(&mut self, now: NowPlaying, pos: Duration, paused: bool, cx: &mut Context<Self>) {
        self.keep_scrobble_progress(now.track, |app| app.start_track(now.track, pos, paused, cx));
        if let Some(n) = &mut self.playback.now
            && n.track == now.track
        {
            n.counted = now.counted;
        }
    }

    fn playback_config(&self) -> PlaybackConfig {
        PlaybackConfig::from_state(&self.st)
    }

    /// Reflete na interface o que a reprodução informou.
    fn apply_playback_events(&mut self, events: Vec<PlaybackEvent>, cx: &mut Context<Self>) {
        for event in events {
            match event {
                PlaybackEvent::TrackChanged { track, start, playing } => self.became_current(track, start, playing, cx),
                PlaybackEvent::Failed { title, error } => {
                    self.notify_toast(format!("Não foi possível tocar “{title}”: {error}"))
                }
            }
        }
    }

    /// Atualiza tudo o que depende da faixa atual (UI, letra, mídia do sistema, histórico).
    fn became_current(&mut self, idx: TrackIx, start: Duration, playing: bool, cx: &mut Context<Self>) {
        let Some(track) = self.store.library.get(idx).cloned() else { return };
        self.playback.set_current(idx);
        self.scrobble_track_started(idx);
        if self.st.dynamic_accent {
            self.target_accent = accent_from_rgb(track.accent);
        }
        if playing && !idx.is_loose() {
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
        if self.browse.page == Page::Recent {
            self.invalidate_rows();
        }
        self.mark_dirty();
        cx.notify();
    }

    /// Ganho de normalização (dB) da faixa, conforme o modo escolhido.
    pub fn gain_for(&self, idx: TrackIx) -> Option<f32> {
        loudness::normalization_gain(&self.store.library, self.st.normalization, idx)
    }

    /// Chame depois de qualquer mudança na fila (descarta a próxima faixa pré-carregada
    /// se ela deixou de ser a próxima).
    pub fn queue_changed(&mut self) {
        self.playback.queue_changed();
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
        if self.playback.output.is_loaded() {
            if self.playback.output.is_paused() {
                self.playback.output.play();
            } else {
                self.playback.output.pause();
            }
            self.sync_media_playback();
        } else if let Some(idx) = self.playback.queue.current() {
            self.start_track(idx, Duration::ZERO, false, cx);
        } else {
            self.refresh_rows();
            let rows =
                if self.browse.rows.is_empty() { self.store.library.ixs().collect() } else { self.browse.rows.clone() };
            self.play_list(rows, 0, cx);
        }
        cx.notify();
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        match self.playback.queue.next(true) {
            Some(idx) => self.start_track(idx, Duration::ZERO, false, cx),
            None => self.stop(cx),
        }
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) {
        if self.cast_previous(cx) {
            return;
        }
        if self.playback.should_restart() {
            self.playback.output.seek(Duration::ZERO);
            self.sync_media_playback();
        } else if let Some(idx) = self.playback.queue.prev() {
            self.start_track(idx, Duration::ZERO, false, cx);
        }
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.cast_stop(cx) {
            return;
        }
        self.playback.output.stop();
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
            self.playback.output.seek(Duration::from_millis(ms));
            self.sync_media_playback();
        }
    }

    /// Busca uma posição absoluta (teclas de mídia, clique na letra), no aparelho se transmitindo.
    pub fn seek_to(&mut self, pos: Duration) {
        if self.cast_seek_to(pos) {
            return;
        }
        self.playback.output.seek(pos);
        self.sync_media_playback();
    }

    pub fn seek_by(&mut self, secs: f64) {
        if self.cast_seek_by(secs) {
            return;
        }
        if !self.playback.output.is_loaded() {
            return;
        }
        let pos = self.position_ms() as f64 / 1000.0 + secs;
        let max = self.current_track().map_or(f64::MAX, |t| t.duration_ms as f64 / 1000.0 - 0.5);
        self.playback.output.seek(Duration::from_secs_f64(pos.clamp(0.0, max.max(0.0))));
        self.sync_media_playback();
    }

    pub fn set_volume(&mut self, v: f32) {
        if self.cast_set_volume(v) {
            return;
        }
        self.st.volume = v.clamp(0.0, 1.0);
        self.st.muted = false;
        self.playback.output.set_volume(self.st.volume);
        self.mark_dirty();
    }

    pub fn toggle_mute(&mut self) {
        if self.cast_toggle_mute() {
            return;
        }
        self.st.muted = !self.st.muted;
        self.playback.output.set_volume(if self.st.muted { 0.0 } else { self.st.volume });
        self.mark_dirty();
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.st.speed = speed;
        self.playback.output.set_speed(speed);
        self.mark_dirty();
    }

    pub fn toggle_shuffle(&mut self) {
        let on = !self.playback.queue.shuffle;
        self.playback.queue.set_shuffle(on);
        self.queue_changed();
        self.st.shuffle = on;
        self.mark_dirty();
    }

    pub fn cycle_repeat(&mut self) {
        self.playback.queue.repeat = self.playback.queue.repeat.cycle();
        self.queue_changed();
        self.st.repeat = self.playback.queue.repeat;
        self.mark_dirty();
    }

    /// Favoritos, playlists, avaliações e tags só valem para faixas da biblioteca. Avisa e
    /// devolve `true` se alguma das faixas é um arquivo avulso.
    pub(super) fn refuse_loose(&mut self, tracks: &[TrackIx]) -> bool {
        let refused = tracks.iter().any(|t| t.is_loose());
        if refused {
            self.notify_toast("Arquivo aberto de fora: adicione-o à biblioteca primeiro");
        }
        refused
    }

    pub fn toggle_favorite(&mut self, idx: TrackIx) {
        if self.refuse_loose(&[idx]) {
            return;
        }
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
        let playing = if self.playback.output.is_loaded() { Some(!self.playback.output.is_paused()) } else { None };
        let pos = self.playback.output.position();
        if let Some(media) = &mut self.media {
            media.set_playback(playing, pos);
        }
    }

    /// A faixa terminou (no motor local ou no aparelho de transmissão).
    fn on_track_end(&mut self, cx: &mut Context<Self>) {
        match self.playback.on_track_end() {
            TrackEnd::SleepStop => {
                self.stop(cx);
                self.notify_toast("Timer de sono: reprodução encerrada");
            }
            TrackEnd::Play(idx) => self.start_track(idx, Duration::ZERO, false, cx),
            TrackEnd::Finished => {
                self.playback.output.stop();
                self.sync_media_playback();
            }
        }
    }

    // ───────────────────────────── fila ─────────────────────────────

    pub fn add_to_queue(&mut self, tracks: Vec<TrackIx>, next: bool) {
        let tracks: Vec<TrackIx> = tracks.into_iter().filter(|&i| self.track(i).is_some()).collect();
        let n = tracks.len();
        if self.browse.page == Page::Queue {
            self.browse.selection.clear();
        }
        if next {
            for t in tracks.into_iter().rev() {
                self.playback.queue.play_next(t);
            }
        } else {
            self.playback.queue.append(tracks);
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
    pub fn remove_queue_rows(&mut self, rows: &[RowIx], cx: &mut Context<Self>) {
        let positions: Vec<usize> = rows.iter().map(|r| r.0).collect();
        let was_current = self.playback.queue.pos.is_some_and(|p| positions.contains(&p));
        let playing = self.is_playing();
        self.playback.queue.remove_many(&positions);
        self.queue_changed();
        if was_current {
            match self.playback.queue.current() {
                Some(i) => self.start_track(i, Duration::ZERO, !playing, cx),
                None => self.stop(cx),
            }
        }
        if self.browse.page == Page::Queue {
            self.browse.selection.clear();
        }
        self.mark_dirty();
    }

    /// Arrastar e soltar na fila.
    pub fn move_queue_rows(&mut self, rows: &[RowIx], to: RowIx) {
        let positions: Vec<usize> = rows.iter().map(|r| r.0).collect();
        let moved = self.playback.queue.move_items(&positions, to.0);
        self.queue_changed();
        if self.browse.page == Page::Queue {
            self.browse.selection.set(moved.into_iter().map(RowIx));
        }
        self.mark_dirty();
    }

    // ───────────────────────────── seleção ─────────────────────────────

    /// Quantidade de linhas da lista selecionável da página atual.
    pub fn list_len(&self) -> Option<usize> {
        match self.browse.page {
            Page::Queue => Some(self.playback.queue.items.len()),
            p if p.is_track_list() => Some(self.browse.rows.len()),
            _ => None,
        }
    }

    /// Faixa exibida numa linha da lista atual.
    pub fn row_track(&self, row: RowIx) -> Option<TrackIx> {
        match self.browse.page {
            Page::Queue => self.playback.queue.items.get(row.0).copied(),
            _ => self.browse.rows.get(row.0).copied(),
        }
    }

    /// Linhas e faixas selecionadas, na ordem de exibição.
    pub fn selected_rows_tracks(&self) -> (Vec<RowIx>, Vec<TrackIx>) {
        self.browse.selection.rows().into_iter().filter_map(|r| self.row_track(r).map(|t| (r, t))).unzip()
    }

    /// Clique numa linha: simples, ⌘/Ctrl (alterna) ou Shift (intervalo).
    pub fn click_row(&mut self, row: RowIx, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        if modifiers.shift {
            self.browse.selection.extend_to(row);
        } else if modifiers.secondary(cx) {
            self.browse.selection.toggle(row);
        } else {
            self.browse.selection.select_only(row);
        }
        cx.notify();
    }

    /// Abre o menu de contexto para a seleção (ou só para a linha, se ela não estiver selecionada).
    pub fn open_row_menu(&mut self, row: RowIx, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.browse.selection.contains(row) {
            self.browse.selection.select_only(row);
        }
        let (rows, tracks) = self.selected_rows_tracks();
        let origin = match self.browse.page {
            Page::Playlist(playlist) => MenuOrigin::Playlist { playlist },
            Page::Queue => MenuOrigin::Queue,
            _ => MenuOrigin::Library,
        };
        self.overlays.menu = Some(ContextMenu { position, tracks, rows, origin, show_playlists: false });
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(len) = self.list_len() {
            self.browse.selection.select_all(len);
            cx.notify();
        }
    }

    pub fn step_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(len) = self.list_len() else { return };
        if let Some(row) = self.browse.selection.step(delta, extend, len) {
            self.browse.list_scroll.scroll_to_item(row.0, gpui::ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Enter: uma linha toca a lista a partir dela; várias viram a nova fila.
    pub fn play_selection(&mut self, cx: &mut Context<Self>) {
        let (rows, tracks) = self.selected_rows_tracks();
        match (self.browse.page, rows.as_slice()) {
            (_, []) => {}
            (Page::Queue, [row, ..]) => {
                if let Some(i) = self.playback.queue.jump(row.0) {
                    self.start_track(i, Duration::ZERO, false, cx);
                }
            }
            (_, [row]) => {
                let all = self.browse.rows.clone();
                self.play_list(all, row.0, cx);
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
        match self.browse.page {
            Page::Queue => self.remove_queue_rows(&rows, cx),
            Page::Playlist(p) => {
                self.remove_from_playlist_many(p, &tracks);
                self.browse.selection.clear();
            }
            _ => return,
        }
        cx.notify();
    }

    /// Favorita todas; se todas já forem favoritas, desfavorita todas.
    pub fn toggle_favorites(&mut self, tracks: &[TrackIx]) {
        if self.refuse_loose(tracks) {
            return;
        }
        let all = !tracks.is_empty() && tracks.iter().all(|&t| self.is_favorite(t));
        for &t in tracks {
            if self.is_favorite(t) == all {
                self.toggle_favorite(t);
            }
        }
    }

    // ───────────────────────────── playlists ─────────────────────────────

    pub fn create_playlist(&mut self, name: String, tracks: Vec<TrackIx>, cx: &mut Context<Self>) {
        if self.refuse_loose(&tracks) {
            return;
        }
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

    pub fn add_to_playlist(&mut self, playlist: usize, tracks: &[TrackIx]) {
        if self.refuse_loose(tracks) {
            return;
        }
        let paths: Vec<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        if let Some(pl) = self.st.playlists.get_mut(playlist) {
            let mut added = 0;
            let mut seen: HashSet<PathBuf> = pl.tracks.iter().cloned().collect();
            for p in paths {
                if seen.insert(p.clone()) {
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

    pub fn remove_from_playlist(&mut self, playlist: usize, track: TrackIx) {
        let Some(path) = self.track(track).map(|t| t.path.clone()) else { return };
        if let Some(pl) = self.st.playlists.get_mut(playlist) {
            pl.tracks.retain(|p| *p != path);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    pub fn remove_from_playlist_many(&mut self, playlist: usize, tracks: &[TrackIx]) {
        let paths: HashSet<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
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
    pub fn move_in_playlist_to(&mut self, playlist: usize, tracks: &[TrackIx], target: TrackIx) {
        let paths: HashSet<PathBuf> = tracks.iter().filter_map(|&i| self.track(i).map(|t| t.path.clone())).collect();
        let Some(target) = self.track(target).map(|t| t.path.clone()) else { return };
        if let Some(pl) = self.st.playlists.get_mut(playlist)
            && let Some(to) = pl.tracks.iter().position(|p| *p == target)
        {
            let indices: Vec<usize> =
                pl.tracks.iter().enumerate().filter(|(_, p)| paths.contains(*p)).map(|(i, _)| i).collect();
            crate::queue::move_indices(&mut pl.tracks, &indices, to);
            self.invalidate_rows();
            self.mark_dirty();
        }
    }

    pub fn move_in_playlist(&mut self, playlist: usize, track: TrackIx, delta: isize) {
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
            self.browse.page = self.browse.page.after_playlist_removed(playlist);
            self.browse.history = self.browse.history.iter().map(|p| p.after_playlist_removed(playlist)).collect();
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
                let t = self.store.library.by_path.get(p).map(|&i| &self.store.library.tracks[i]);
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
                                let missing: Vec<PathBuf> = tracks
                                    .iter()
                                    .filter(|p| !app.store.library.by_path.contains_key(*p))
                                    .cloned()
                                    .collect();
                                app.st.playlists.push(Playlist { name: name.clone(), tracks });
                                app.notify_toast(format!("Playlist “{name}” importada"));
                                // Arquivos fora da biblioteca entram nela para poderem tocar.
                                let missing: Vec<PathBuf> =
                                    missing.into_iter().filter(|p| library::is_audio(p) && p.is_file()).collect();
                                if !missing.is_empty() {
                                    for p in missing {
                                        if !app.st.folders.iter().any(|f| p.starts_with(f)) {
                                            app.st.folders.push(p);
                                        }
                                    }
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

    /// Toca os arquivos que o sistema pediu para abrir, sem colocá-los na biblioteca.
    fn open_requested_files(&mut self, cx: &mut Context<Self>) {
        let requested = crate::open_files::take();
        if requested.is_empty() {
            return;
        }
        let files: Vec<PathBuf> = requested.iter().filter(|p| library::is_audio(p)).cloned().collect();
        if files.is_empty() {
            // O macOS trata .opus e .ogg como o mesmo tipo: sendo o padrão de um, o outro vem junto.
            let opus = crate::formats::extension(&requested[0]).is_some_and(|e| e == "opus");
            self.notify_toast(if opus {
                "Arquivos Opus ainda não são suportados"
            } else {
                "Formato de arquivo não suportado"
            });
            cx.notify();
            return;
        }
        let known: Vec<Option<TrackIx>> = files.iter().map(|p| self.store.library.ix_of(p)).collect();
        // Ler tags e capa pode demorar (disco de rede): fora da thread da interface.
        let task = cx.background_executor().spawn(async move {
            let (covers, mut folder_covers) = (crate::paths::covers_dir(), HashMap::new());
            files
                .into_iter()
                .zip(known)
                .map(|(p, known)| match known {
                    Some(_) => Track { path: p, ..Default::default() },
                    None => library::read_track(&p, crate::fsutil::mtime_secs(&p), &covers, &mut folder_covers),
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let tracks = task.await;
            let _ = this.update(cx, |app, cx| {
                let items = tracks.into_iter().map(|t| app.store.library.add_loose(t)).collect();
                app.play_list(items, 0, cx);
            });
        })
        .detach();
    }

    pub fn remove_folder(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.st.folders.len() {
            self.st.folders.remove(i);
            self.mark_dirty();
            self.start_scan(cx);
        }
    }

    pub fn start_scan(&mut self, cx: &mut Context<Self>) {
        let source = self.library_source();
        if !self.source_ready(&source) && matches!(source, library_source::Source::Device(_)) {
            return;
        }
        let progress = self.store.begin_scan();
        let previous: HashMap<PathBuf, Track> =
            self.store.library.tracks.iter().map(|t| (t.path.clone(), t.clone())).collect();
        // No aparelho (MediaStore) não há pastas para conferir: nada é dado como movido.
        let roots = match &source {
            library_source::Source::Folders(folders) => folders.clone(),
            library_source::Source::Device(_) => Vec::new(),
        };
        let task = cx.background_executor().spawn({
            let progress = progress.clone();
            async move {
                let tracks = source.scan(&previous, progress.clone())?;
                if progress.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let (tracks, renames) = crate::watch::follow_moved(&previous, tracks, &roots);
                Some((Library::from_tracks(tracks), renames))
            }
        });
        cx.spawn(async move |this, cx| {
            let scanned = task.await;
            let _ = this.update(cx, |app, cx| {
                // `None` sem cancelamento: a fonte não pôde ser lida; a biblioteca atual fica.
                if app.store.finish_scan(&progress) {
                    match scanned {
                        Some((lib, renames)) => {
                            app.replace_library(lib, &renames, true, cx);
                            // O cache é o que permite reconhecer um arquivo movido: só passa a ter
                            // os caminhos novos depois que o estado (favoritos…) já os tem. Uma
                            // varredura substituída por outra não o grava.
                            if !renames.is_empty() {
                                app.persist();
                            }
                            app.store.request_cache_save();
                            app.store.flush_cache_save();
                        }
                        None => cx.notify(),
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Converte para a biblioteca nova tudo o que guarda índices de faixas (fila, faixa atual,
    /// transição preparada, diálogo de nova playlist) e fecha o menu de contexto.
    fn remap_tracks(&mut self, map: &TrackRemap) {
        self.playback.remap_tracks(map);
        self.overlays.menu = None;
        if let Some(Modal { kind: ModalKind::NewPlaylist { tracks }, .. }) = &mut self.overlays.modal {
            *tracks = tracks.iter().filter_map(|&i| map.get(i)).collect();
        }
    }

    /// Troca a biblioteca; `renames` são os arquivos movidos (de, para), cujas estatísticas,
    /// playlists e lugar na fila acompanham o caminho novo.
    fn replace_library(
        &mut self,
        lib: Library,
        renames: &[(PathBuf, PathBuf)],
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        if !renames.is_empty() {
            log::info!("{} arquivos movidos ou renomeados", renames.len());
            // Antes de restaurar a fila salva, que também guarda caminhos.
            crate::watch::migrate_state(&mut self.st, renames);
            self.mark_dirty();
        }
        let n = lib.tracks.len();
        let had_queue = !self.playback.queue.items.is_empty();
        let remap = self.store.replace(lib, renames);
        self.remap_tracks(&remap.tracks);
        if !had_queue && self.playback.queue.items.is_empty() {
            let restored: Vec<TrackIx> =
                self.st.last_queue.iter().filter_map(|p| self.store.library.ix_of(p)).collect();
            if !restored.is_empty() {
                self.playback.queue.restore(restored, self.st.last_index);
            }
        }
        self.browse.selection.clear();
        // Páginas de álbum/artista/gênero: reencontra o mesmo item pelo nome na biblioteca nova.
        self.browse.page = self.browse.page.remap(&remap);
        self.browse.history = self.browse.history.iter().map(|p| p.remap(&remap)).collect();
        self.online_library_replaced(cx);
        self.invalidate_rows();
        self.start_analysis(cx);
        if announce {
            self.notify_toast(format!("Biblioteca atualizada · {}", widgets::plural(n, "faixa", "faixas")));
        }

        if self.playback.now.is_none()
            && !self.playback.output.is_loaded()
            && let Some(idx) = self.playback.queue.current()
        {
            let pos = Duration::from_millis(self.st.last_position_ms);
            self.start_track(idx, pos, true, cx);
        }
        // A letra é guardada pelo caminho: a da faixa atual, se ela foi movida, é relida.
        if let Some(path) = self.current_track().map(|t| t.path.clone())
            && self.lyrics.as_ref().is_some_and(|(p, _)| *p != path)
        {
            self.load_lyrics(path, cx);
        }
        cx.notify();
    }

    // ───────────────────────────── loudness ─────────────────────────────

    pub fn start_analysis(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.store.start_analysis() else { return };
        let AnalysisJob { generation, total, results: rx, cancel } = job;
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
                        if !app.store.is_current_analysis(generation) {
                            return false;
                        }
                        app.store.apply_measurements(results, done, total);
                        if finished {
                            app.store.finish_analysis();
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

    // ───────────────────────────── equalizador ─────────────────────────────

    pub fn set_eq_enabled(&mut self, on: bool) {
        self.eq.set_enabled(on);
        self.mark_dirty();
    }

    pub fn set_eq_gain(&mut self, band: usize, db: f32) {
        if self.eq.set_band(band, db) {
            self.mark_dirty();
        }
    }

    pub fn set_preamp(&mut self, db: f32) {
        self.eq.set_preamp(db);
        self.mark_dirty();
    }

    pub fn apply_preset(&mut self, preset: EqPreset) {
        self.eq.apply_preset(preset);
        self.mark_dirty();
    }

    pub fn reset_equalizer(&mut self) {
        self.eq.reset();
        self.mark_dirty();
    }

    // ───────────────────────────── ciclo ─────────────────────────────

    /// Chamado ~30 vezes por segundo: reprodução, teclas de mídia, estatísticas, animações
    /// e gravações pendentes.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.open_requested_files(cx);
        let mut changed = self.cast_tick(cx);
        changed |= self.output_tick(cx);
        changed |= self.tick_playback(cx);
        changed |= self.tick_media_commands(cx);
        changed |= self.tick_sleep();

        let playing = self.is_playing();
        self.scrobble_tick(playing, cx);
        if playing {
            self.count_play();
            if self.media_synced.elapsed() > Duration::from_secs(5) {
                self.media_synced = Instant::now();
                self.sync_media_playback();
            }
        }
        changed |= self.tick_visuals(playing);

        if self.store.cache_save_due() {
            self.store.flush_cache_save();
        }
        self.tags_tick(cx);
        self.watch_tick(cx);
        if self.dirty && self.last_save.elapsed() > Duration::from_secs(3) {
            self.persist();
        }

        if playing || changed || self.store.scan.is_some() || self.spectrum.peak > 0.001 {
            cx.notify();
        }
    }

    /// Eventos do motor (gapless, fim de faixa) e preparo da próxima faixa.
    fn tick_playback(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        // Transmitindo, o motor local fica parado: eventos dele não avançam a fila.
        match self.playback.output.poll().filter(|_| !self.is_casting()) {
            Some(EngineEvent::Advanced) => {
                let events = self.playback.on_gapless_advance();
                self.apply_playback_events(events, cx);
                changed = true;
            }
            Some(EngineEvent::Ended) => {
                self.on_track_end(cx);
                changed = true;
            }
            None => {}
        }
        if self.is_playing() && !self.is_casting() {
            let events = self.playback.plan_transition(&self.store.library, &self.playback_config());
            self.apply_playback_events(events, cx);
        }
        changed
    }

    /// Timer de sono com hora marcada: pausa ao vencer.
    fn tick_sleep(&mut self) -> bool {
        if !self.playback.sleep_expired(Instant::now()) {
            return false;
        }
        self.playback.output.pause();
        self.sync_media_playback();
        self.notify_toast("Timer de sono: reprodução pausada");
        true
    }

    /// Teclas de mídia e comandos do "Now Playing" do sistema.
    fn tick_media_commands(&mut self, cx: &mut Context<Self>) -> bool {
        let commands = self.media.as_ref().map(|m| m.poll()).unwrap_or_default();
        let changed = !commands.is_empty();
        for cmd in commands {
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
                MediaCommand::Duck(ducked) => self.playback.output.set_ducked(ducked),
            }
        }
        changed
    }

    /// Conta a reprodução depois de 30 s ou de metade da faixa (uma vez por vez que ela toca).
    fn count_play(&mut self) {
        let pos = self.position_ms();
        let duration = self.current_track().map_or(0, |t| t.duration_ms);
        if let Some(now) = &mut self.playback.now
            && !now.counted
            && (pos > 30_000 || (duration > 0 && pos * 2 > duration))
        {
            now.counted = true;
            // As estatísticas são das faixas da biblioteca.
            if now.track.is_loose() {
                return;
            }
            let path = self.store.library.tracks[now.track].path.clone();
            self.st.last_played.insert(path.clone(), crate::smart::now_secs());
            *self.st.play_counts.entry(path).or_insert(0) += 1;
            self.mark_dirty();
        }
    }

    /// Espectro, capas novas, transição da cor de destaque e aviso que expira.
    fn tick_visuals(&mut self, playing: bool) -> bool {
        let mut changed = false;
        // Depois de parar, continua até as barras zerarem: o `tick` redesenha enquanto há pico.
        if self.browse.page == Page::NowPlaying || self.playback.output.is_loaded() || self.spectrum.peak > 0.001 {
            self.spectrum.update(&self.playback.output.analyzer, playing);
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
        if let Some((_, at)) = &self.overlays.toast {
            // O aviso aparece aos poucos: precisa de redesenho mesmo com tudo parado.
            changed = true;
            if at.elapsed() > Duration::from_secs(4) {
                self.overlays.toast = None;
            }
        }
        changed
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
        // Abaixo de `responsive::COMPACT_W` a interface troca para o layout compacto.
        window_min_size: Some(size(px(360.0), px(560.0))),
        window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Server),
        app_id: Some(crate::paths::APP_ID.to_string()),
        ..Default::default()
    };
    // gpui-pre: `open_window` é síncrono (o gpui 0.3.0 devolvia um future).
    match cx.open_window(options, |window, cx| cx.new(|cx| Aurora::new(window, cx))) {
        Ok(handle) => {
            cx.activate(true);
            if let Err(err) = handle.update(cx, |_: &mut Aurora, window, _| window.activate_window()) {
                log::warn!("não foi possível ativar a janela: {err:#}");
            }
        }
        Err(err) => {
            log::error!("não foi possível abrir a janela: {err:#}");
            cx.quit();
        }
    }
}

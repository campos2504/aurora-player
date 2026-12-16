//! Editor de tags ("Editar informações…"): uma faixa ou várias (campos diferentes aparecem como
//! "(vários)" e só são gravados se editados), capa (arquivo, internet ou remover) e
//! preenchimento automático pelo MusicBrainz com a lista de mudanças antes de aplicar.
//!
//! A gravação roda em segundo plano. O arquivo que está tocando fica para depois: o decodificador
//! mantém o arquivo aberto, e reescrever as tags no lugar desloca o áudio sob ele (no Windows o
//! arquivo pode até estar travado).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, KeyBinding, MouseButton, PathPromptOptions, SharedString,
    Subscription, Window, actions, div, prelude::*, px,
};

use super::input::{InputStyle, TextInput, TextInputEvent, key};
use super::theme::Theme;
use super::widgets::{cover, icon, icon_button, pill_button, plural, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::library::read_track;
use crate::online;
use crate::tagedit::{
    self, AutoTrack, CoverCandidate, CoverEdit, Field, Merged, Proposal, TagEdit, Values, WriteError,
};
use crate::watch::Update;

actions!(tag_editor, [EditTags, NextField, PrevField]);

pub const CONTEXT: &str = "TagEditor";

/// Depois de quanto tempo sem tocar um arquivo adiado pode ser gravado (cobre o crossfade).
const BUSY_GRACE: Duration = Duration::from_secs(15);
const MAX_ATTEMPTS: u32 = 4;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(key("secondary-i"), EditTags, Some(super::CONTEXT)),
        KeyBinding::new("tab", NextField, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PrevField, Some(CONTEXT)),
    ]);
}

#[derive(Default)]
pub struct TagState {
    pub editor: Option<TagEditor>,
    /// Gravações adiadas porque o arquivo estava tocando (ou travado).
    pending: Vec<PendingWrite>,
    current: Option<PathBuf>,
    /// Faixa que deixou de ser a atual há pouco (ainda pode estar no crossfade).
    previous: Option<(PathBuf, Instant)>,
}

struct PendingWrite {
    path: PathBuf,
    edit: TagEdit,
    last_busy: Instant,
    attempts: u32,
}

pub struct TagEditor {
    pub paths: Vec<PathBuf>,
    fields: Vec<FieldState>,
    cover: CoverState,
    candidates: Candidates,
    auto: Auto,
    tracks: Vec<AutoTrack>,
    status: Option<String>,
    _subs: Vec<Subscription>,
}

struct FieldState {
    orig: Merged,
    input: Entity<TextInput>,
    touched: bool,
}

struct CoverState {
    preview: Option<PathBuf>,
    mixed: bool,
    edit: CoverEdit,
    busy: bool,
}

enum Candidates {
    Hidden,
    Searching,
    Shown(Vec<CoverCandidate>),
}

enum Auto {
    Idle,
    Searching,
    Proposal { release: String, proposals: Vec<Proposal> },
}

impl TagEditor {
    fn loaded(&self) -> bool {
        !self.fields.is_empty()
    }

    fn text(&self, f: Field, cx: &App) -> String {
        self.fields.get(f.index()).map(|s| s.input.read(cx).text().trim().to_string()).unwrap_or_default()
    }

    /// Texto atual do campo, ou o valor mais comum entre as faixas quando está "(vários)".
    fn query_value(&self, f: Field, cx: &App) -> String {
        let t = self.text(f, cx);
        if !t.is_empty() {
            return t;
        }
        let (album, artist) = tagedit::album_query(&self.tracks);
        match f {
            Field::Album => album,
            _ => artist,
        }
    }
}

fn changed(f: &FieldState, cx: &App) -> bool {
    match &f.orig {
        Merged::Mixed => f.touched,
        Merged::Same(o) => o.trim() != f.input.read(cx).text().trim(),
    }
}

impl Aurora {
    // ───────────────────────────── abrir e fechar ─────────────────────────────

    /// ⌘/Ctrl+I: a seleção atual ou, sem seleção, a faixa tocando.
    pub(super) fn edit_selection_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tags.editor.is_some() {
            return;
        }
        let (_, mut tracks) = self.selected_rows_tracks();
        if tracks.is_empty()
            && let Some(n) = &self.now
        {
            tracks.push(n.track);
        }
        self.open_tag_editor(tracks, window, cx);
    }

    pub fn open_tag_editor(&mut self, tracks: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let mut seen = std::collections::HashSet::new();
        let picked: Vec<&Track> =
            tracks.iter().filter_map(|&i| self.track(i)).filter(|t| seen.insert(t.path.clone())).collect();
        if picked.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = picked.iter().map(|t| t.path.clone()).collect();
        let fallback: Vec<Values> = picked.iter().map(|t| tagedit::values_from_track(t)).collect();
        let durations: Vec<u64> = picked.iter().map(|t| t.duration_ms).collect();
        let first_cover = picked[0].cover.clone();
        let cue = picked.iter().any(|t| t.is_cue());
        let mixed = picked.iter().any(|t| t.cover != first_cover);
        self.menu = None;
        self.popover = None;
        self.modal = None;
        self.tags.editor = Some(TagEditor {
            paths: paths.clone(),
            fields: Vec::new(),
            cover: CoverState {
                preview: if mixed { None } else { first_cover },
                mixed,
                edit: CoverEdit::Keep,
                busy: false,
            },
            candidates: Candidates::Hidden,
            auto: Auto::Idle,
            tracks: Vec::new(),
            status: cue.then(|| "Faixas de CUE são somente leitura: edite a folha .cue".to_string()),
            _subs: Vec::new(),
        });
        let task = cx.background_executor().spawn(async move {
            paths.iter().zip(fallback).map(|(p, f)| tagedit::read_values(p).unwrap_or(f)).collect::<Vec<Values>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let values = task.await;
            let _ = this.update_in(cx, |app, window, cx| app.fill_tag_editor(values, durations, window, cx));
        })
        .detach();
        cx.notify();
    }

    fn fill_tag_editor(
        &mut self,
        values: Vec<Values>,
        durations: Vec<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let style = InputStyle::from_theme(&self.theme());
        let Some(ed) = &mut self.tags.editor else { return };
        if ed.paths.len() != values.len() {
            return;
        }
        let merged = tagedit::merge(&values);
        let mut fields = Vec::new();
        let mut subs = Vec::new();
        for (i, orig) in merged.into_iter().enumerate() {
            let (placeholder, text) = match &orig {
                Merged::Mixed => ("(vários)", String::new()),
                Merged::Same(s) => ("", s.clone()),
            };
            let input = cx.new(|cx| TextInput::new(placeholder, style, cx));
            input.update(cx, |input, cx| input.set_text(text, window, cx));
            subs.push(cx.subscribe_in(&input, window, move |this: &mut Aurora, _, ev, window, cx| {
                this.on_tag_field_event(i, ev, window, cx)
            }));
            fields.push(FieldState { orig, input, touched: false });
        }
        // Uma faixa: começa pelo título; várias: pelo álbum (o caso comum em lote).
        let first = if ed.paths.len() == 1 { Field::Title } else { Field::Album };
        window.focus(&fields[first.index()].input.focus_handle(cx), cx);
        ed.tracks = ed
            .paths
            .iter()
            .zip(values)
            .zip(durations)
            .map(|((path, values), duration_ms)| AutoTrack { path: path.clone(), values, duration_ms })
            .collect();
        ed.fields = fields;
        ed._subs = subs;
        cx.notify();
    }

    fn close_tag_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.editor = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_tag_field_event(&mut self, i: usize, ev: &TextInputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TextInputEvent::Changed => {
                if let Some(f) = self.tags.editor.as_mut().and_then(|e| e.fields.get_mut(i)) {
                    f.touched = true;
                }
                cx.notify();
            }
            TextInputEvent::Confirm => self.save_tag_editor(window, cx),
            TextInputEvent::Cancel => self.close_tag_editor(window, cx),
        }
    }

    fn step_tag_field(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = &self.tags.editor else { return };
        let n = ed.fields.len() as isize;
        if n == 0 {
            return;
        }
        let at = ed.fields.iter().position(|f| f.input.focus_handle(cx).is_focused(window));
        let next = at.map_or(0, |i| (i as isize + delta).rem_euclid(n)) as usize;
        let handle = ed.fields[next].input.focus_handle(cx);
        window.focus(&handle, cx);
        ed.fields[next].input.update(cx, |input, cx| input.select_all(window, cx));
        cx.notify();
    }

    // ───────────────────────────── gravar ─────────────────────────────

    fn save_tag_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.tags.editor else { return };
        if !ed.loaded() || ed.cover.busy {
            return;
        }
        let form: Vec<(Merged, String, bool)> =
            ed.fields.iter().map(|f| (f.orig.clone(), f.input.read(cx).text().to_string(), f.touched)).collect();
        let mut edit = tagedit::edit_from_form(&form);
        edit.cover = ed.cover.edit.clone();
        let bad = tagedit::invalid_fields(&edit);
        if !bad.is_empty() {
            let names: Vec<&str> = bad.iter().map(|f| f.long_label()).collect();
            ed.status = Some(format!("Número inválido em: {}", names.join(", ")));
            cx.notify();
            return;
        }
        let paths = ed.paths.clone();
        self.close_tag_editor(window, cx);
        if edit.is_empty() {
            self.notify_toast("Nenhuma alteração para salvar");
            return;
        }
        self.write_tag_jobs(paths.into_iter().map(|p| (p, edit.clone())).collect(), cx);
    }

    /// Arquivos que o motor de áudio pode estar lendo agora.
    fn busy_tag_paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.current_track().map(|t| t.file_path().to_path_buf()).into_iter().collect();
        if let Some(Transition::Gapless(i)) = self.transition
            && let Some(t) = self.track(i)
        {
            v.push(t.file_path().to_path_buf());
        }
        if let Some((p, at)) = &self.tags.previous
            && at.elapsed() < BUSY_GRACE
        {
            v.push(p.clone());
        }
        v
    }

    pub(super) fn write_tag_jobs(&mut self, jobs: Vec<(PathBuf, TagEdit)>, cx: &mut Context<Self>) {
        let busy = self.busy_tag_paths();
        let (later, now): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|(p, _)| busy.contains(p));
        let deferred = later.len();
        for (path, edit) in later {
            self.tags.pending.push(PendingWrite { path, edit, last_busy: Instant::now(), attempts: 0 });
        }
        if now.is_empty() {
            if deferred > 0 {
                self.notify_toast("A faixa está tocando: as alterações serão gravadas quando ela mudar");
            }
            return;
        }
        self.run_tag_writes(now.into_iter().map(|(p, e)| (p, e, 0)).collect(), deferred, cx);
    }

    fn run_tag_writes(&mut self, jobs: Vec<(PathBuf, TagEdit, u32)>, deferred: usize, cx: &mut Context<Self>) {
        let covers = crate::paths::covers_dir();
        let task = cx.background_executor().spawn(async move {
            let mut results = Vec::with_capacity(jobs.len());
            let mut upserts = Vec::new();
            let mut folder_covers = HashMap::new();
            for (path, edit, attempts) in jobs {
                let r = tagedit::write_tags(&path, &edit);
                if r.is_ok() {
                    upserts.push(read_track(&path, crate::watch::mtime(&path), &covers, &mut folder_covers));
                }
                results.push((path, edit, attempts, r));
            }
            (results, upserts)
        });
        cx.spawn(async move |this, cx| {
            let (results, upserts) = task.await;
            let _ = this.update(cx, |app, cx| app.tag_writes_done(results, upserts, deferred, cx));
        })
        .detach();
    }

    fn tag_writes_done(
        &mut self,
        results: Vec<(PathBuf, TagEdit, u32, Result<(), WriteError>)>,
        upserts: Vec<Track>,
        deferred: usize,
        cx: &mut Context<Self>,
    ) {
        let mut retry = 0;
        let mut summary: Vec<(PathBuf, Result<(), WriteError>)> = Vec::new();
        for (path, edit, attempts, r) in results {
            match r {
                // Travado por outro programa (Windows): tenta de novo mais tarde.
                Err(WriteError::Busy) if attempts + 1 < MAX_ATTEMPTS => {
                    retry += 1;
                    self.tags.pending.push(PendingWrite {
                        path,
                        edit,
                        last_busy: Instant::now(),
                        attempts: attempts + 1,
                    });
                }
                r => {
                    if let Err(err) = &r {
                        log::warn!("tags não gravadas em {}: {}", path.display(), err.describe());
                    }
                    summary.push((path, r));
                }
            }
        }
        if !upserts.is_empty() {
            self.apply_library_update(Update { upserts, ..Default::default() }, cx);
        }
        let mut msg = if summary.is_empty() { String::new() } else { tagedit::summarize(&summary) };
        let later = deferred + retry;
        if later > 0 {
            let note = format!("{} quando a faixa mudar", plural(later, "arquivo será salvo", "arquivos serão salvos"));
            msg = if msg.is_empty() { note } else { format!("{msg} · {note}") };
        }
        if !msg.is_empty() {
            self.notify_toast(msg);
        }
        cx.notify();
    }

    /// Chamado pelo `tick`: acompanha a faixa atual e grava o que ficou adiado.
    pub(super) fn tags_tick(&mut self, cx: &mut Context<Self>) {
        let current = self.current_track().map(|t| t.file_path().to_path_buf());
        if current != self.tags.current {
            if let Some(old) = self.tags.current.take() {
                self.tags.previous = Some((old, Instant::now()));
            }
            self.tags.current = current;
        }
        if self.tags.pending.is_empty() {
            return;
        }
        let busy = self.busy_tag_paths();
        let mut ready = Vec::new();
        let mut i = 0;
        while i < self.tags.pending.len() {
            let w = &mut self.tags.pending[i];
            if busy.contains(&w.path) {
                w.last_busy = Instant::now();
                i += 1;
            } else if w.last_busy.elapsed() > Duration::from_secs(2) {
                let w = self.tags.pending.remove(i);
                ready.push((w.path, w.edit, w.attempts));
            } else {
                i += 1;
            }
        }
        if !ready.is_empty() {
            self.run_tag_writes(ready, 0, cx);
        }
    }

    /// Ao fechar o app: grava o que ficou adiado (o áudio já está parando).
    pub(super) fn flush_pending_tag_writes(&mut self) {
        for w in self.tags.pending.drain(..) {
            if let Err(err) = tagedit::write_tags(&w.path, &w.edit) {
                log::warn!("tags não gravadas em {}: {}", w.path.display(), err.describe());
            }
        }
    }

    // ───────────────────────────── capa ─────────────────────────────

    fn set_editor_cover(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn({
            let bytes = bytes.clone();
            async move { online::save_cover(&bytes) }
        });
        cx.spawn(async move |this, cx| {
            let saved = task.await;
            let _ = this.update(cx, |app, cx| {
                let Some(ed) = &mut app.tags.editor else { return };
                ed.cover.busy = false;
                match saved {
                    Some((path, _)) => {
                        ed.cover.preview = Some(path);
                        ed.cover.mixed = false;
                        ed.cover.edit = CoverEdit::Set(bytes);
                        ed.candidates = Candidates::Hidden;
                        ed.status = None;
                    }
                    None => ed.status = Some("Esse arquivo não é uma imagem válida".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_cover_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Usar como capa".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let bytes = cx.background_executor().spawn(async move { std::fs::read(path).ok() }).await;
            let _ = this.update(cx, |app, cx| match bytes {
                Some(bytes) if image::guess_format(&bytes).is_ok() => {
                    if let Some(ed) = &mut app.tags.editor {
                        ed.cover.busy = true;
                    }
                    app.set_editor_cover(bytes, cx);
                }
                _ => {
                    if let Some(ed) = &mut app.tags.editor {
                        ed.status = Some("Esse arquivo não é uma imagem válida".into());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn search_editor_covers(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.tags.editor else { return };
        let album = ed.query_value(Field::Album, cx);
        let artist = {
            let aa = ed.query_value(Field::AlbumArtist, cx);
            if aa.is_empty() { ed.query_value(Field::Artist, cx) } else { aa }
        };
        if album.is_empty() {
            ed.status = Some("Preencha o álbum para buscar a capa".into());
            cx.notify();
            return;
        }
        ed.candidates = Candidates::Searching;
        ed.status = None;
        let task = cx.background_executor().spawn(async move { tagedit::cover_candidates(&album, &artist) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |app, cx| {
                if let Some(ed) = &mut app.tags.editor {
                    if found.is_empty() {
                        ed.candidates = Candidates::Hidden;
                        ed.status = Some("Nenhuma capa encontrada na internet".into());
                    } else {
                        ed.candidates = Candidates::Shown(found);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_candidate(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.tags.editor else { return };
        ed.cover.busy = true;
        ed.status = Some("Baixando a capa…".into());
        let task = cx.background_executor().spawn(async move { tagedit::download_cover(&url) });
        cx.spawn(async move |this, cx| {
            let bytes = task.await;
            let _ = this.update(cx, |app, cx| match bytes {
                Some(bytes) => app.set_editor_cover(bytes, cx),
                None => {
                    if let Some(ed) = &mut app.tags.editor {
                        ed.cover.busy = false;
                        ed.status = Some("Não foi possível baixar essa capa".into());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ───────────────────────────── preenchimento automático ─────────────────────────────

    fn start_autotag(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.tags.editor else { return };
        if !ed.loaded() || matches!(ed.auto, Auto::Searching) {
            return;
        }
        let album = ed.query_value(Field::Album, cx);
        let artist = {
            let aa = ed.query_value(Field::AlbumArtist, cx);
            if aa.is_empty() { ed.query_value(Field::Artist, cx) } else { aa }
        };
        if album.is_empty() {
            ed.status = Some("Preencha o álbum para buscar no MusicBrainz".into());
            cx.notify();
            return;
        }
        ed.auto = Auto::Searching;
        ed.status = None;
        let tracks = ed.tracks.clone();
        let task = cx.background_executor().spawn(async move {
            let release = tagedit::lookup_release(&album, &artist, tracks.len())?;
            Ok::<_, String>(release.map(|r| {
                let label = match r.year() {
                    Some(y) => format!("{} — {} ({y})", r.title, r.artist()),
                    None => format!("{} — {}", r.title, r.artist()),
                };
                (label, tagedit::propose(&r, &tracks))
            }))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                let Some(ed) = &mut app.tags.editor else { return };
                match result {
                    Ok(Some((release, proposals))) if !proposals.is_empty() => {
                        ed.auto = Auto::Proposal { release, proposals };
                    }
                    Ok(Some((release, _))) => {
                        ed.auto = Auto::Idle;
                        ed.status = Some(format!("“{release}” já confere com as tags"));
                    }
                    Ok(None) => {
                        ed.auto = Auto::Idle;
                        ed.status = Some("Álbum não encontrado no MusicBrainz".into());
                    }
                    Err(err) => {
                        log::warn!("MusicBrainz: {err}");
                        ed.auto = Auto::Idle;
                        ed.status = Some("Falha ao consultar o MusicBrainz".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_autotag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = &self.tags.editor else { return };
        let Auto::Proposal { proposals, .. } = &ed.auto else { return };
        let cover = ed.cover.edit.clone();
        let mut jobs: Vec<(PathBuf, TagEdit)> = proposals
            .iter()
            .map(|p| {
                let mut e = p.edit();
                e.cover = cover.clone();
                (p.path.clone(), e)
            })
            .collect();
        // Capa escolhida vale também para as faixas sem mudanças propostas.
        if cover != CoverEdit::Keep {
            for path in &ed.paths {
                if !jobs.iter().any(|(p, _)| p == path) {
                    jobs.push((path.clone(), TagEdit { fields: Vec::new(), cover: cover.clone() }));
                }
            }
        }
        self.close_tag_editor(window, cx);
        self.write_tag_jobs(jobs, cx);
    }

    // ───────────────────────────── desenho ─────────────────────────────

    pub(super) fn render_tag_editor(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(ed) = &self.tags.editor else { return div().into_any_element() };
        let n = ed.paths.len();
        let title = if n == 1 { "Editar informações".to_string() } else { format!("Editar {n} faixas") };
        let subtitle = if n == 1 {
            ed.paths[0].file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
        } else {
            "Campos com “(vários)” só mudam se você editá-los.".to_string()
        };
        let proposal = matches!(ed.auto, Auto::Proposal { .. });
        let body = if proposal { self.render_proposals(theme, cx) } else { self.render_tag_form(theme, window, cx) };

        let header = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .size(px(36.0))
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.accent_alpha(0.18))
                    .child(icon(if proposal { Icon::Sparkles } else { Icon::Tag }, 18.0, theme.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child(if proposal {
                        "Preencher automaticamente".to_string()
                    } else {
                        title
                    }))
                    .child(div().truncate().text_size(px(12.0)).text_color(theme.text_muted).child(subtitle)),
            )
            .child(
                icon_button("tag-close", Icon::X, 14.0, theme.text_muted, theme)
                    .on_click(cx.listener(|this, _, window, cx| this.close_tag_editor(window, cx))),
            );

        div()
            .id("tag-editor-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.45))
            .occlude()
            .child(
                div()
                    .id("tag-editor")
                    .key_context(CONTEXT)
                    .on_action(cx.listener(|this, _: &NextField, window, cx| this.step_tag_field(1, window, cx)))
                    .on_action(cx.listener(|this, _: &PrevField, window, cx| this.step_tag_field(-1, window, cx)))
                    .w(px(780.0))
                    .max_h(gpui::relative(0.94))
                    .p(px(22.0))
                    .rounded(px(22.0))
                    .bg(theme.menu)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow(soft_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(header)
                    .child(body),
            )
            .into_any_element()
    }

    fn render_field(
        &self,
        f: Field,
        width: Option<f32>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.tags.editor.as_ref().and_then(|e| e.fields.get(f.index())) else {
            return div().into_any_element();
        };
        let input = state.input.clone();
        input.update(cx, |input, _| input.set_style(InputStyle::from_theme(theme)));
        let focused = input.focus_handle(cx).is_focused(window);
        let edited = changed(state, cx);
        let i = f.index();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .min_w_0()
            .when_some(width, |el, w| el.w(px(w)).flex_none())
            .when(width.is_none(), |el| el.flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if edited { theme.accent } else { theme.text_muted })
                    .child(f.label())
                    .when(edited, |el| el.child(div().size(px(5.0)).rounded_full().bg(theme.accent))),
            )
            .child(
                div()
                    .id(("tag-field", i))
                    .flex()
                    .items_center()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(9.0))
                    .bg(theme.glass_strong)
                    .border_1()
                    .border_color(if focused { theme.accent_alpha(0.7) } else { theme.border })
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(f) = this.tags.editor.as_ref().and_then(|e| e.fields.get(i)) {
                                window.focus(&f.input.focus_handle(cx), cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(div().flex_1().min_w_0().h_full().flex().text_size(px(13.0)).child(input)),
            )
            .into_any_element()
    }

    fn render_tag_form(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(ed) = &self.tags.editor else { return div().into_any_element() };
        let loaded = ed.loaded();
        let cover_busy = ed.cover.busy;
        let searching = matches!(ed.auto, Auto::Searching);
        let preview = ed.cover.preview.clone();
        let mixed_cover = ed.cover.mixed;
        let cover_changed = ed.cover.edit != CoverEdit::Keep;
        let status = ed.status.clone();
        let candidates = match &ed.candidates {
            Candidates::Hidden => None,
            Candidates::Searching => Some(Vec::new()),
            Candidates::Shown(c) => Some(c.clone()),
        };

        let row = || div().flex().gap(px(12.0)).w_full();
        let fields = if loaded {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .flex_1()
                .min_w_0()
                .child(row().child(self.render_field(Field::Title, None, theme, window, cx)))
                .child(row().child(self.render_field(Field::Artist, None, theme, window, cx)).child(self.render_field(
                    Field::AlbumArtist,
                    None,
                    theme,
                    window,
                    cx,
                )))
                .child(row().child(self.render_field(Field::Album, None, theme, window, cx)))
                .child(row().child(self.render_field(Field::Genre, None, theme, window, cx)).child(self.render_field(
                    Field::Year,
                    Some(84.0),
                    theme,
                    window,
                    cx,
                )))
                .child(
                    row()
                        .child(self.render_field(Field::Track, Some(70.0), theme, window, cx))
                        .child(self.render_field(Field::TrackTotal, Some(60.0), theme, window, cx))
                        .child(self.render_field(Field::Disc, Some(70.0), theme, window, cx))
                        .child(self.render_field(Field::DiscTotal, Some(60.0), theme, window, cx))
                        .child(self.render_field(Field::Composer, None, theme, window, cx)),
                )
                .child(row().child(self.render_field(Field::Comment, None, theme, window, cx)))
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h(px(300.0))
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child("Lendo as tags…")
        };

        let cover_box = if mixed_cover {
            div()
                .size(px(188.0))
                .rounded(px(14.0))
                .bg(theme.glass_strong)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(icon(Icon::Disc, 28.0, theme.text_faint))
                .child("(várias capas)")
                .into_any_element()
        } else {
            cover(preview.as_ref(), 188.0, 14.0, theme)
        };
        let side = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .w(px(188.0))
            .flex_none()
            .child(div().relative().child(cover_box).when(cover_changed, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .right(px(8.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(theme.accent)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(gpui::hsla(0.0, 0.0, 0.06, 1.0))
                        .child("NOVA"),
                )
            }))
            .child(
                pill_button("tag-cover-file", Some(Icon::FileUp), "Trocar capa…", false, theme)
                    .w_full()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| this.pick_cover_file(cx))),
            )
            .child(
                pill_button("tag-cover-web", Some(Icon::Search), "Buscar na internet", false, theme)
                    .w_full()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| this.search_editor_covers(cx))),
            )
            .child(
                pill_button("tag-cover-rm", Some(Icon::Trash), "Remover capa", false, theme)
                    .w_full()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ed) = &mut this.tags.editor {
                            ed.cover = CoverState { preview: None, mixed: false, edit: CoverEdit::Remove, busy: false };
                        }
                        cx.notify()
                    })),
            );

        let picker = candidates.map(|list| {
            let mut grid = div().flex().flex_wrap().gap(px(10.0));
            if list.is_empty() {
                grid = grid.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child("Buscando capas no iTunes e no MusicBrainz…"),
                );
            }
            for (i, c) in list.into_iter().enumerate() {
                let hover = theme.accent_alpha(0.7);
                let url = c.url.clone();
                grid = grid.child(
                    div()
                        .id(("tag-cand", i))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .w(px(96.0))
                        .p(px(4.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .cursor_pointer()
                        .hover(move |s| s.border_color(hover))
                        .child(cover(Some(&c.thumb), 86.0, 8.0, theme))
                        .child(div().truncate().text_size(px(10.0)).text_color(theme.text_muted).child(c.label.clone()))
                        .child(div().text_size(px(9.0)).text_color(theme.text_faint).child(c.source))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_candidate(url.clone(), cx))),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(theme.glass)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Escolha a capa"),
                        )
                        .child(icon_button("tag-cand-close", Icon::X, 12.0, theme.text_muted, theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(ed) = &mut this.tags.editor {
                                    ed.candidates = Candidates::Hidden;
                                }
                                cx.notify()
                            }),
                        )),
                )
                .child(grid)
        });

        let footer =
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    pill_button(
                        "tag-auto",
                        Some(Icon::Sparkles),
                        if searching { "Buscando no MusicBrainz…" } else { "Preencher automaticamente" },
                        false,
                        theme,
                    )
                    .when(!loaded || searching, |el| el.opacity(0.6))
                    .on_click(cx.listener(|this, _, _, cx| this.start_autotag(cx))),
                )
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).text_color(theme.text_muted).child(
                    status.unwrap_or_else(|| if cover_busy { "Preparando a capa…".into() } else { String::new() }),
                ))
                .child(
                    pill_button("tag-cancel", None, "Cancelar", false, theme)
                        .on_click(cx.listener(|this, _, window, cx| this.close_tag_editor(window, cx))),
                )
                .child(
                    pill_button("tag-save", Some(Icon::Check), "Salvar", true, theme)
                        .when(!loaded || cover_busy, |el| el.opacity(0.6))
                        .on_click(cx.listener(|this, _, window, cx| this.save_tag_editor(window, cx))),
                );

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .min_h_0()
            .child(
                div()
                    .id("tag-body")
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().flex().gap(px(20.0)).child(side).child(fields))
                    .children(picker),
            )
            .child(footer)
            .into_any_element()
    }

    fn render_proposals(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(TagEditor { auto: Auto::Proposal { release, proposals }, .. }) = &self.tags.editor else {
            return div().into_any_element();
        };
        let count = proposals.len();
        let mut list = div().flex().flex_col().gap(px(10.0));
        for (i, p) in proposals.iter().enumerate() {
            let mut card = div()
                .id(("tag-prop", i))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(theme.glass)
                .border_1()
                .border_color(theme.border)
                .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(p.label.clone()));
            for (f, old, new) in &p.changes {
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .child(div().w(px(110.0)).flex_none().text_color(theme.text_muted).child(f.long_label()))
                        .child(
                            div().flex_1().min_w_0().truncate().text_color(theme.text_faint).child(if old.is_empty() {
                                "—".to_string()
                            } else {
                                old.clone()
                            }),
                        )
                        .child(icon(Icon::ChevronRight, 12.0, theme.text_faint))
                        .child(div().flex_1().min_w_0().truncate().text_color(theme.accent).child(new.clone())),
                );
            }
            list = list.child(card);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .min_h_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .child(icon(Icon::Disc, 14.0, theme.accent))
                    .child(div().text_color(theme.text_muted).child("Encontrado no MusicBrainz:"))
                    .child(
                        div().truncate().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(release.clone())),
                    ),
            )
            .child(div().id("tag-props").min_h_0().max_h(px(420.0)).overflow_y_scroll().child(list))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("Confira antes de aplicar: as mudanças são gravadas nos arquivos."),
                    )
                    .child(pill_button("tag-prop-back", Some(Icon::ChevronLeft), "Voltar", false, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(ed) = &mut this.tags.editor {
                                ed.auto = Auto::Idle;
                            }
                            cx.notify()
                        }),
                    ))
                    .child(
                        pill_button(
                            "tag-prop-apply",
                            Some(Icon::Check),
                            format!("Aplicar a {}", plural(count, "faixa", "faixas")),
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.apply_autotag(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

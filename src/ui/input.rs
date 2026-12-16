//! Campo de texto de uma linha (busca, nome de playlist), no estilo do `examples/input.rs`
//! do GPUI: o texto chega pelo `EntityInputHandler` (IME, teclas mortas, acentos), e as
//! teclas de edição viram ações no contexto `TextInput`, que tem precedência sobre os
//! atalhos globais do player por estar mais fundo na árvore de foco.
//!
//! O pai conversa com o campo por `TextInputEvent` (`cx.subscribe`) e lê o texto com
//! `TextInput::text`. A lógica de edição fica em [`edit`], pura e testável sem janela.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    NoAction, PaintQuad, Pixels, Point, Render, ShapedLine, SharedString, Style, Task, TextRun, TruncateFrom,
    UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, size,
};

use edit::Buffer;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToStart,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Confirm,
        Cancel,
        ShowCharacterPalette,
    ]
);

pub const CONTEXT: &str = "TextInput";

/// Troca `secondary` pelo modificador da plataforma: ⌘ no macOS, Ctrl nos demais.
/// O GPUI exige `&'static str`; os atalhos são registrados uma única vez na abertura.
pub fn key(binding: &str) -> &'static str {
    let platform = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    Box::leak(binding.replace("secondary", platform).into_boxed_str())
}

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("shift-backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("alt-left", WordLeft, ctx),
        KeyBinding::new("alt-right", WordRight, ctx),
        KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        // Numa linha só, ↑/↓ vão para o início/fim (como no macOS).
        KeyBinding::new("up", Home, ctx),
        KeyBinding::new("down", End, ctx),
        KeyBinding::new("shift-up", SelectHome, ctx),
        KeyBinding::new("shift-down", SelectEnd, ctx),
        KeyBinding::new(key("secondary-up"), Home, ctx),
        KeyBinding::new(key("secondary-down"), End, ctx),
        KeyBinding::new(key("secondary-shift-up"), SelectHome, ctx),
        KeyBinding::new(key("secondary-shift-down"), SelectEnd, ctx),
        KeyBinding::new(key("secondary-a"), SelectAll, ctx),
        KeyBinding::new(key("secondary-c"), Copy, ctx),
        KeyBinding::new(key("secondary-x"), Cut, ctx),
        KeyBinding::new(key("secondary-v"), Paste, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        // Espaço não é uma ação: `NoAction` só desliga o `space` do player (PlayPause) aqui
        // dentro, e a tecla segue para o sistema de texto (IME), que insere o " ".
        KeyBinding::new("space", NoAction, ctx),
        KeyBinding::new("shift-space", NoAction, ctx),
        KeyBinding::new("alt-backspace", DeleteWordLeft, ctx),
        KeyBinding::new("alt-delete", DeleteWordRight, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-left", Home, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-right", End, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-left", SelectHome, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-right", SelectEnd, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", DeleteToStart, ctx),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-left", WordLeft, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-right", WordRight, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-right", SelectWordRight, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-delete", DeleteWordRight, ctx),
    ]);
}

/// Avisos do campo para quem o usa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    /// O texto confirmado mudou (composição de IME em andamento não conta).
    Changed,
    /// Enter.
    Confirm,
    /// Esc.
    Cancel,
}

/// Cores do campo; o pai atualiza quando o destaque do tema muda.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputStyle {
    pub text: Hsla,
    pub placeholder: Hsla,
    pub accent: Hsla,
}

impl InputStyle {
    pub fn from_theme(theme: &super::theme::Theme) -> Self {
        Self { text: theme.text, placeholder: theme.text_faint, accent: theme.accent }
    }
}

const BLINK: Duration = Duration::from_millis(530);

pub struct TextInput {
    focus: FocusHandle,
    buf: Buffer,
    placeholder: SharedString,
    style: InputStyle,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Deslocamento horizontal para manter o cursor visível em textos longos.
    scroll_x: Pixels,
    selecting: bool,
    caret_on: bool,
    blink_hold: bool,
    blinking: bool,
    _blink: Option<Task<()>>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, style: InputStyle, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buf: Buffer::default(),
            placeholder: placeholder.into(),
            style,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.0),
            selecting: false,
            caret_on: true,
            blink_hold: false,
            blinking: false,
            _blink: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.buf.text
    }

    /// Troca o texto (cursor no fim). Não emite `Changed`: quem chama já sabe da mudança.
    pub fn set_text(&mut self, text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.buf = Buffer::new(edit::sanitize(&text.into()));
        window.notify_text_input_changed(&self.focus);
        self.touch(cx);
    }

    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.buf.select_all();
        window.notify_text_selection_changed(&self.focus);
        self.touch(cx);
    }

    /// Atualiza as cores sem pedir novo desenho (chamado durante o `render` do pai).
    pub fn set_style(&mut self, style: InputStyle) {
        self.style = style;
    }

    /// Mostra o cursor aceso logo após uma edição ou movimento.
    fn touch(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        self.blink_hold = true;
        cx.notify();
    }

    fn after_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus);
        self.touch(cx);
    }

    fn after_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        self.touch(cx);
        cx.emit(TextInputEvent::Changed);
    }

    fn edit_with(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Buffer) -> bool) {
        if f(&mut self.buf) {
            self.after_edit(window, cx);
        }
    }

    fn move_with(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Buffer)) {
        f(&mut self.buf);
        self.after_move(window, cx);
    }

    // ───────────────────────────── ações ─────────────────────────────

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(window, cx, Buffer::backspace);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(window, cx, Buffer::delete);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(window, cx, Buffer::delete_word_left);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(window, cx, Buffer::delete_word_right);
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(window, cx, Buffer::delete_to_start);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::left);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::right);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::select_left);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::select_right);
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::word_left);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::word_right);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::select_word_left);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, Buffer::select_word_right);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, |b| b.move_to(0));
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, |b| b.move_to(b.text.len()));
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, |b| b.select_to(0));
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_with(window, cx, |b| b.select_to(b.text.len()));
    }

    fn on_select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select_all(window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buf.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buf.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_string()));
            self.edit_with(window, cx, |b| b.insert(""));
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.edit_with(window, cx, |b| b.insert(&text));
        }
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Confirm);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    // ───────────────────────────── mouse ─────────────────────────────

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
            return self.buf.text.len();
        };
        if self.buf.text.is_empty() || line.text.as_ref() != self.buf.text {
            return self.buf.text.len();
        }
        line.closest_index_for_x(position.x - bounds.left() + self.scroll_x)
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        window.request_virtual_keyboard();
        let ix = self.index_for_position(ev.position);
        match ev.click_count {
            2 => self.buf.select_range(edit::word_range(&self.buf.text, ix)),
            n if n >= 3 => self.buf.select_all(),
            _ if ev.modifiers.shift => self.buf.select_to(ix),
            _ => {
                self.buf.move_to(ix);
                self.selecting = true;
            }
        }
        self.after_move(window, cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            let ix = self.index_for_position(position);
            self.buf.select_to(ix);
            self.after_move(window, cx);
        }
    }

    fn end_drag(&mut self) {
        self.selecting = false;
    }

    /// Pisca o cursor enquanto o campo tem foco; o laço termina sozinho ao perder o foco.
    fn ensure_blinking(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.blinking {
            return;
        }
        self.blinking = true;
        self._blink = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let keep = this
                    .update_in(cx, |this, window, cx| {
                        if !this.focus.is_focused(window) {
                            this.blinking = false;
                            this.caret_on = true;
                            return false;
                        }
                        if this.blink_hold {
                            this.blink_hold = false;
                        } else {
                            this.caret_on = !this.caret_on;
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buf.range_from_utf16(&range_utf16);
        actual_range.replace(self.buf.range_to_utf16(&range));
        Some(self.buf.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.buf.range_to_utf16(&self.buf.selected), reversed: self.buf.reversed })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.buf.range_from_utf16(&range_utf16);
        self.buf.select_range(range);
        self.after_move(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buf.text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buf.marked.as_ref().map(|r| self.buf.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // O texto marcado fica como está e passa a valer como confirmado.
        if self.buf.marked.take().is_some() {
            self.after_edit(window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|r| self.buf.range_from_utf16(&r));
        let had_marked = self.buf.marked.is_some();
        let before = self.buf.text.clone();
        self.buf.replace(range, new_text);
        if had_marked || self.buf.text != before {
            self.after_edit(window, cx);
        } else {
            self.after_move(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|r| self.buf.range_from_utf16(&r));
        self.buf.replace_and_mark(range, new_text, new_selected_range_utf16);
        // Composição em andamento: desenha, mas só avisa `Changed` quando confirmar.
        window.notify_text_input_changed(&self.focus);
        self.touch(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_layout.as_ref()?;
        if line.text.as_ref() != self.buf.text {
            return None;
        }
        let range = self.buf.range_from_utf16(&range_utf16);
        let left = bounds.left() - self.scroll_x;
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let line = self.last_layout.as_ref()?;
        if line.text.as_ref() != self.buf.text {
            return None;
        }
        let ix = line.closest_index_for_x(local.x + self.scroll_x);
        Some(edit::offset_to_utf16(&self.buf.text, ix))
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("text-input")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .justify_center()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::show_character_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(TextElement { input: cx.entity() })
    }
}

// ───────────────────────────── elemento ─────────────────────────────

/// Desenha a linha moldada, a seleção, o sublinhado da composição e o cursor, e registra
/// o campo como destino do texto da plataforma enquanto tiver foco.
struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: ShapedLine,
    scroll_x: Pixels,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
}

// gpui-pre: `Element` exige `IntoElement` explícito (o gpui 0.3.0 tinha impl genérica).
impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let focused = input.focus.is_focused(window);
        let buf = &input.buf;
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());

        let (display, color) = if buf.text.is_empty() {
            (input.placeholder.clone(), input.style.placeholder)
        } else {
            (SharedString::from(buf.text.clone()), input.style.text)
        };
        let run = TextRun {
            len: display.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match buf.marked.as_ref().filter(|_| !buf.text.is_empty()) {
            Some(marked) => [
                TextRun { len: marked.start, ..run.clone() },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: display.len() - marked.end, ..run },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect(),
            None => vec![run],
        };
        let mut line = window.text_system().shape_line(display.clone(), font_size, &runs, None);
        if buf.text.is_empty() && line.width() > bounds.size.width {
            // Placeholder longo: corta com reticências, como o `truncate()` dos textos.
            let mut wrapper = window.text_system().line_wrapper(style.font(), font_size);
            let (short, runs) = wrapper.truncate_line(display, bounds.size.width, "…", &runs, TruncateFrom::End);
            line = window.text_system().shape_line(short, font_size, &runs, None);
        }

        // Rola na horizontal só o necessário para o cursor continuar à vista.
        let width = bounds.size.width;
        let cursor = buf.cursor();
        let (cursor_x, scroll_x) = if buf.text.is_empty() {
            (px(0.0), px(0.0))
        } else {
            let cursor_x = line.x_for_index(cursor);
            let margin = px(2.0);
            let mut scroll = input.scroll_x;
            if cursor_x - scroll > width - margin {
                scroll = cursor_x - width + margin;
            }
            if cursor_x < scroll {
                scroll = cursor_x;
            }
            let max_scroll = (line.width() - width + margin).max(px(0.0));
            (cursor_x, scroll.clamp(px(0.0), max_scroll))
        };

        let left = bounds.left() - scroll_x;
        let caret_h = (font_size * 1.3).min(bounds.size.height);
        let caret_top = bounds.top() + (bounds.size.height - caret_h) / 2.0;
        let selection = (focused && !buf.selected.is_empty()).then(|| {
            fill(
                Bounds::from_corners(
                    point(left + line.x_for_index(buf.selected.start), caret_top),
                    point(left + line.x_for_index(buf.selected.end), caret_top + caret_h),
                ),
                Hsla { a: 0.35, ..input.style.accent },
            )
        });
        let caret = (focused && buf.selected.is_empty() && input.caret_on)
            .then(|| fill(Bounds::new(point(left + cursor_x, caret_top), size(px(1.5), caret_h)), input.style.accent));

        PrepaintState { line, scroll_x, selection, caret }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus, selecting) = {
            let input = self.input.read(cx);
            (input.focus.clone(), input.selecting)
        };
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);

        let line = std::mem::take(&mut prepaint.line);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection);
            }
            let origin = point(bounds.left() - prepaint.scroll_x, bounds.top());
            let _ = line.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
            if let Some(caret) = prepaint.caret.take() {
                window.paint_quad(caret);
            }
        });

        // Arrastar para selecionar continua valendo com o cursor fora do campo.
        if selecting {
            let input = self.input.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    input.update(cx, |input, cx| input.drag_to(ev.position, window, cx));
                }
            });
            let input = self.input.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    input.update(cx, |input, _| input.end_drag());
                }
            });
        }

        let focused = focus.is_focused(window);
        let scroll_x = prepaint.scroll_x;
        self.input.update(cx, |input, cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll_x;
            if focused {
                input.ensure_blinking(window, cx);
            }
        });
    }
}

// ───────────────────────────── lógica pura ─────────────────────────────

/// Edição de texto sem janela: offsets em bytes UTF-8, sempre em fronteiras de grafema.
pub mod edit {
    use std::ops::Range;

    use unicode_segmentation::UnicodeSegmentation;

    /// Remove quebras de linha e caracteres de controle (o campo tem uma linha só).
    pub fn sanitize(s: &str) -> String {
        s.chars()
            .filter_map(|c| match c {
                '\n' | '\r' | '\t' => Some(' '),
                c if c.is_control() => None,
                c => Some(c),
            })
            .collect()
    }

    pub fn prev_boundary(text: &str, offset: usize) -> usize {
        text.grapheme_indices(true).rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    pub fn next_boundary(text: &str, offset: usize) -> usize {
        text.grapheme_indices(true).find_map(|(i, _)| (i > offset).then_some(i)).unwrap_or(text.len())
    }

    /// Letras (com acento), dígitos e `_` formam palavras.
    fn is_word(grapheme: &str) -> bool {
        grapheme.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_')
    }

    /// Início da palavra à esquerda (pula espaços/pontuação e depois a palavra).
    pub fn prev_word_start(text: &str, offset: usize) -> usize {
        let mut graphemes = text[..offset].grapheme_indices(true).rev().peekable();
        while graphemes.next_if(|(_, g)| !is_word(g)).is_some() {}
        let mut start = graphemes.peek().map_or(0, |(i, g)| i + g.len());
        while let Some((i, _)) = graphemes.next_if(|(_, g)| is_word(g)) {
            start = i;
        }
        start
    }

    /// Fim da palavra à direita (pula espaços/pontuação e depois a palavra).
    pub fn next_word_end(text: &str, offset: usize) -> usize {
        let mut graphemes = text[offset..].grapheme_indices(true).peekable();
        while graphemes.next_if(|(_, g)| !is_word(g)).is_some() {}
        let mut end = graphemes.peek().map_or(text.len() - offset, |(i, _)| *i);
        while let Some((i, g)) = graphemes.next_if(|(_, g)| is_word(g)) {
            end = i + g.len();
        }
        offset + end
    }

    /// Palavra (ou sequência de não-palavra) sob o offset, para o duplo clique.
    pub fn word_range(text: &str, offset: usize) -> Range<usize> {
        let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
        let Some(pos) = graphemes.iter().position(|(i, g)| offset < i + g.len()).or(graphemes.len().checked_sub(1))
        else {
            return 0..0;
        };
        let kind = is_word(graphemes[pos].1);
        let mut first = pos;
        while first > 0 && is_word(graphemes[first - 1].1) == kind {
            first -= 1;
        }
        let mut last = pos;
        while last + 1 < graphemes.len() && is_word(graphemes[last + 1].1) == kind {
            last += 1;
        }
        graphemes[first].0..graphemes[last].0 + graphemes[last].1.len()
    }

    pub fn offset_to_utf16(text: &str, offset: usize) -> usize {
        text[..offset.min(text.len())].encode_utf16().count()
    }

    pub fn offset_from_utf16(text: &str, offset_utf16: usize) -> usize {
        let mut utf16 = 0;
        for (i, c) in text.char_indices() {
            if utf16 >= offset_utf16 {
                return i;
            }
            utf16 += c.len_utf16();
        }
        text.len()
    }

    /// Texto com seleção (`selected`, vazia = cursor) e trecho em composição (`marked`).
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Buffer {
        pub text: String,
        pub selected: Range<usize>,
        /// A ponta móvel da seleção está no início (seleção feita para a esquerda).
        pub reversed: bool,
        pub marked: Option<Range<usize>>,
    }

    impl Buffer {
        pub fn new(text: impl Into<String>) -> Self {
            let text = text.into();
            let end = text.len();
            Self { text, selected: end..end, reversed: false, marked: None }
        }

        pub fn cursor(&self) -> usize {
            if self.reversed { self.selected.start } else { self.selected.end }
        }

        pub fn selected_text(&self) -> &str {
            &self.text[self.selected.clone()]
        }

        pub fn move_to(&mut self, offset: usize) {
            let offset = offset.min(self.text.len());
            self.selected = offset..offset;
            self.reversed = false;
        }

        /// Estende a seleção da âncora até `offset`.
        pub fn select_to(&mut self, offset: usize) {
            let offset = offset.min(self.text.len());
            if self.reversed {
                self.selected.start = offset;
            } else {
                self.selected.end = offset;
            }
            if self.selected.end < self.selected.start {
                self.reversed = !self.reversed;
                self.selected = self.selected.end..self.selected.start;
            }
        }

        pub fn select_range(&mut self, range: Range<usize>) {
            let len = self.text.len();
            self.selected = range.start.min(len)..range.end.min(len);
            self.reversed = false;
        }

        pub fn select_all(&mut self) {
            self.selected = 0..self.text.len();
            self.reversed = false;
        }

        pub fn left(&mut self) {
            if self.selected.is_empty() {
                self.move_to(prev_boundary(&self.text, self.cursor()));
            } else {
                self.move_to(self.selected.start);
            }
        }

        pub fn right(&mut self) {
            if self.selected.is_empty() {
                self.move_to(next_boundary(&self.text, self.cursor()));
            } else {
                self.move_to(self.selected.end);
            }
        }

        pub fn select_left(&mut self) {
            self.select_to(prev_boundary(&self.text, self.cursor()));
        }

        pub fn select_right(&mut self) {
            self.select_to(next_boundary(&self.text, self.cursor()));
        }

        pub fn word_left(&mut self) {
            let from = if self.selected.is_empty() { self.cursor() } else { self.selected.start };
            self.move_to(prev_word_start(&self.text, from));
        }

        pub fn word_right(&mut self) {
            let from = if self.selected.is_empty() { self.cursor() } else { self.selected.end };
            self.move_to(next_word_end(&self.text, from));
        }

        pub fn select_word_left(&mut self) {
            self.select_to(prev_word_start(&self.text, self.cursor()));
        }

        pub fn select_word_right(&mut self) {
            self.select_to(next_word_end(&self.text, self.cursor()));
        }

        /// Substitui `range` (ou a composição, ou a seleção) por `new_text` e confirma.
        pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
            let range = self.clamp(range.or(self.marked.clone()).unwrap_or(self.selected.clone()));
            let new_text = sanitize(new_text);
            self.text.replace_range(range.clone(), &new_text);
            self.move_to(range.start + new_text.len());
            self.marked = None;
        }

        /// Como `replace`, mas deixa o texto novo marcado (composição do IME).
        /// `selected_utf16` é relativo ao texto inserido.
        pub fn replace_and_mark(
            &mut self,
            range: Option<Range<usize>>,
            new_text: &str,
            selected_utf16: Option<Range<usize>>,
        ) {
            let range = self.clamp(range.or(self.marked.clone()).unwrap_or(self.selected.clone()));
            let new_text = sanitize(new_text);
            self.text.replace_range(range.clone(), &new_text);
            self.marked = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
            let end = range.start + new_text.len();
            let selected = match selected_utf16 {
                Some(sel) => {
                    let start16 = offset_to_utf16(&self.text, range.start);
                    let len16 = new_text.encode_utf16().count();
                    self.range_from_utf16(&(start16 + sel.start.min(len16)..start16 + sel.end.min(len16)))
                }
                None => end..end,
            };
            self.selected = selected;
            self.reversed = false;
        }

        /// Insere no lugar da seleção. Retorna `true` se o texto mudou.
        pub fn insert(&mut self, s: &str) -> bool {
            let before = self.text.clone();
            self.replace(None, s);
            self.text != before
        }

        fn delete_or(&mut self, target: impl FnOnce(&Self) -> usize) -> bool {
            if self.selected.is_empty() {
                let cursor = self.cursor();
                let to = target(self);
                if to == cursor {
                    return false;
                }
                self.select_range(to.min(cursor)..to.max(cursor));
            }
            self.replace(Some(self.selected.clone()), "");
            true
        }

        pub fn backspace(&mut self) -> bool {
            self.delete_or(|b| prev_boundary(&b.text, b.cursor()))
        }

        pub fn delete(&mut self) -> bool {
            self.delete_or(|b| next_boundary(&b.text, b.cursor()))
        }

        pub fn delete_word_left(&mut self) -> bool {
            self.delete_or(|b| prev_word_start(&b.text, b.cursor()))
        }

        pub fn delete_word_right(&mut self) -> bool {
            self.delete_or(|b| next_word_end(&b.text, b.cursor()))
        }

        pub fn delete_to_start(&mut self) -> bool {
            self.delete_or(|_| 0)
        }

        pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
            offset_to_utf16(&self.text, range.start)..offset_to_utf16(&self.text, range.end)
        }

        pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
            offset_from_utf16(&self.text, range.start)..offset_from_utf16(&self.text, range.end)
        }

        fn clamp(&self, range: Range<usize>) -> Range<usize> {
            let len = self.text.len();
            let fix = |mut i: usize| {
                i = i.min(len);
                while !self.text.is_char_boundary(i) {
                    i -= 1;
                }
                i
            };
            let (a, b) = (fix(range.start), fix(range.end));
            a.min(b)..a.max(b)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::edit::*;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[test]
    fn char_movement_respects_multibyte() {
        let mut b = Buffer::new("ação");
        assert_eq!(b.cursor(), 6);
        b.left();
        assert_eq!(b.cursor(), 5);
        b.left();
        assert_eq!(b.cursor(), 3);
        b.left();
        assert_eq!(b.cursor(), 1);
        b.right();
        assert_eq!(b.cursor(), 3);
        // Acento combinado (NFD, comum em nomes de arquivo do macOS) é um grafema só.
        let mut b = Buffer::new("a\u{301}b");
        b.left();
        b.left();
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn word_movement() {
        let text = "ação  rápida, já";
        assert_eq!(prev_word_start(text, text.len()), text.find("já").unwrap());
        assert_eq!(prev_word_start(text, text.find("já").unwrap()), text.find("rápida").unwrap());
        assert_eq!(prev_word_start(text, 3), 0);
        assert_eq!(prev_word_start(text, 0), 0);
        assert_eq!(next_word_end(text, 0), "ação".len());
        assert_eq!(next_word_end(text, "ação".len()), text.find(',').unwrap());
        assert_eq!(next_word_end(text, text.find(',').unwrap()), text.len());
        assert_eq!(next_word_end(text, text.len()), text.len());
        assert_eq!(word_range(text, 2), 0.."ação".len());
        assert_eq!(word_range(text, text.len()), text.find("já").unwrap()..text.len());
        assert_eq!(word_range("", 0), 0..0);
    }

    #[test]
    fn selection_and_replace() {
        let mut b = Buffer::new("ação");
        b.select_left();
        b.select_left();
        assert_eq!(b.selected_text(), "ão");
        assert!(b.reversed);
        b.select_right();
        assert_eq!(b.selected_text(), "o");
        assert!(b.insert("ç"));
        assert_eq!(b.text, "açãç");
        assert_eq!(b.cursor(), b.text.len());

        b.select_all();
        b.insert("linha\nnova");
        assert_eq!(b.text, "linha nova");
        b.select_all();
        b.left();
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn deletes() {
        let mut b = Buffer::new("olá mundo  ");
        assert!(b.delete_word_left());
        assert_eq!(b.text, "olá ");
        assert!(b.backspace());
        assert!(b.backspace());
        assert_eq!(b.text, "ol");
        b.move_to(0);
        assert!(!b.backspace());
        assert!(b.delete());
        assert_eq!(b.text, "l");
        let mut b = Buffer::new("ação rápida");
        b.move_to(0);
        assert!(b.delete_word_right());
        assert_eq!(b.text, " rápida");
        b.move_to(4);
        assert!(b.delete_to_start());
        assert_eq!(b.text, "pida");
    }

    #[test]
    fn ime_composition() {
        // Tecla morta: "´" fica marcado e depois é trocado por "á".
        let mut b = Buffer::new("c");
        b.replace_and_mark(None, "´", None);
        assert_eq!(b.text, "c´");
        assert_eq!(b.marked, Some(1..3));
        b.replace(None, "á");
        assert_eq!(b.text, "cá");
        assert_eq!(b.marked, None);
        assert_eq!(b.cursor(), 3);
        assert_eq!(offset_to_utf16(&b.text, 3), 2);
        assert_eq!(offset_from_utf16(&b.text, 2), 3);
        assert_eq!(b.range_from_utf16(&(0..99)), 0..3);
    }

    // ───────────── integração com o GPUI (despacho de teclas real) ─────────────

    actions!(test_host, [PlayPause, SeekBackward]);

    struct Host {
        focus: FocusHandle,
        input: Entity<TextInput>,
        played: usize,
        seeks: usize,
        events: Vec<TextInputEvent>,
        _sub: gpui::Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("Player")
                .track_focus(&self.focus)
                .size_full()
                .on_action(cx.listener(|this, _: &PlayPause, _, _| this.played += 1))
                .on_action(cx.listener(|this, _: &SeekBackward, _, _| this.seeks += 1))
                .child(div().h(px(36.0)).w(px(300.0)).flex().child(self.input.clone()))
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            bind_keys(cx);
            cx.bind_keys([
                KeyBinding::new("space", PlayPause, Some("Player")),
                KeyBinding::new("left", SeekBackward, Some("Player")),
            ]);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            let style = InputStyle::from_theme(&crate::ui::theme::Theme::new(gpui::red()));
            let input = cx.new(|cx| TextInput::new("Buscar", style, cx));
            let sub = cx.subscribe(&input, |this: &mut Host, _, ev: &TextInputEvent, _| this.events.push(*ev));
            Host { focus: cx.focus_handle(), input, played: 0, seeks: 0, events: Vec::new(), _sub: sub }
        });
        cx.run_until_parked();
        (host, cx)
    }

    fn text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
        host.read_with(cx, |h, cx| h.input.read(cx).text().to_string())
    }

    #[gpui::test]
    fn typing_editing_and_space_precedence(cx: &mut TestAppContext) {
        let (host, cx) = setup(cx);

        // Sem foco no campo, espaço toca/pausa.
        host.update_in(cx, |h, window, cx| window.focus(&h.focus, cx));
        cx.simulate_keystrokes("space");
        assert_eq!(host.read_with(cx, |h, _| h.played), 1);

        let input = host.read_with(cx, |h, _| h.input.clone());
        cx.focus(&input);
        cx.simulate_input("ação");
        assert_eq!(text(&host, cx), "ação");
        cx.simulate_keystrokes("left shift-left backspace");
        assert_eq!(text(&host, cx), "aço");

        // Com o campo focado, espaço vira texto e não chega ao PlayPause do player.
        cx.simulate_keystrokes("space");
        assert_eq!(text(&host, cx), "aç o");
        assert_eq!(host.read_with(cx, |h, _| h.played), 1);
        assert_eq!(host.read_with(cx, |h, _| h.seeks), 0);

        cx.simulate_keystrokes(key("secondary-a"));
        cx.simulate_keystrokes(key("secondary-x"));
        assert_eq!(text(&host, cx), "");
        cx.simulate_keystrokes(key("secondary-v"));
        assert_eq!(text(&host, cx), "aç o");
        cx.simulate_keystrokes("home delete");
        assert_eq!(text(&host, cx), "ç o");

        host.update(cx, |h, _| h.events.clear());
        cx.simulate_keystrokes("enter escape");
        assert_eq!(host.read_with(cx, |h, _| h.events.clone()), [TextInputEvent::Confirm, TextInputEvent::Cancel]);
    }

    #[gpui::test]
    fn ime_marked_text_only_reports_on_commit(cx: &mut TestAppContext) {
        let (host, cx) = setup(cx);
        let input = host.read_with(cx, |h, _| h.input.clone());
        cx.focus(&input);
        cx.simulate_input("c");
        host.update(cx, |h, _| h.events.clear());

        input.update_in(cx, |i, window, cx| i.replace_and_mark_text_in_range(None, "~", None, window, cx));
        cx.run_until_parked();
        assert_eq!(text(&host, cx), "c~");
        assert!(host.read_with(cx, |h, _| h.events.is_empty()));

        input.update_in(cx, |i, window, cx| i.replace_text_in_range(None, "ã", window, cx));
        cx.run_until_parked();
        assert_eq!(text(&host, cx), "cã");
        assert_eq!(host.read_with(cx, |h, _| h.events.clone()), [TextInputEvent::Changed]);
    }
}

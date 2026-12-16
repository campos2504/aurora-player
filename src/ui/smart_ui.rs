//! Interface das playlists inteligentes: seção da barra lateral, editor de regras e exclusão.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, MouseButton, Pixels, Point, SharedString,
    Subscription, Window, anchored, deferred, div, point, prelude::*, px,
};

use super::input::{InputStyle, TextInputEvent};
use super::overlays::{menu_heading, menu_item};
use super::theme::Theme;
use super::view::{nav_item, section_title};
use super::widgets::{icon, icon_button, pill_button, plural, soft_shadow};
use super::*;
use crate::assets::Icon;
use crate::smart::{self, FIELDS, Field, Kind, Op, Rule, SORTS, SmartPlaylist, SmartSort};

#[derive(Default)]
pub struct SmartUi {
    pub editor: Option<SmartEditor>,
    /// Semente da ordem aleatória das playlists inteligentes.
    pub seed: u64,
    /// Pedido de confirmação para excluir uma playlist inteligente.
    pub confirm_delete: Option<usize>,
}

pub struct SmartEditor {
    /// `None`: playlist nova.
    target: Option<usize>,
    name: Entity<TextInput>,
    match_all: bool,
    rules: Vec<RuleRow>,
    sort: SmartSort,
    limit_on: bool,
    limit: Entity<TextInput>,
    dropdown: Option<(DropKind, Point<Pixels>)>,
    /// Último rascunho avaliado e quantas faixas ele pegou (evita reavaliar a cada quadro).
    preview: Option<(SmartPlaylist, usize)>,
    _subs: Vec<Subscription>,
}

struct RuleRow {
    field: Field,
    op: Op,
    value: Entity<TextInput>,
    value2: Entity<TextInput>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropKind {
    Field(usize),
    Op(usize),
    Sort,
}

impl Aurora {
    pub fn smart_rows(&self, i: usize) -> Vec<usize> {
        let Some(pl) = self.st.smart_playlists.get(i) else { return Vec::new() };
        let stats = smart::Stats {
            favorites: &self.st.favorites,
            play_counts: &self.st.play_counts,
            last_played: &self.st.last_played,
            ratings: &self.st.ratings,
            now: smart::now_secs(),
            seed: self.smart.seed,
        };
        pl.evaluate(&self.library, &stats)
    }

    fn smart_input(
        &mut self,
        placeholder: &str,
        text: &str,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let style = InputStyle::from_theme(&self.theme());
        let input = cx.new(|cx| TextInput::new(placeholder.to_string(), style, cx));
        input.update(cx, |input, cx| input.set_text(text, window, cx));
        subs.push(cx.subscribe_in(&input, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Changed => cx.notify(),
            TextInputEvent::Confirm => this.save_smart_editor(window, cx),
            TextInputEvent::Cancel => this.close_smart_editor(window, cx),
        }));
        input
    }

    fn smart_rule_row(
        &mut self,
        rule: &Rule,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RuleRow {
        let value = self.smart_input("valor", &rule.value, subs, window, cx);
        let value2 = self.smart_input("valor", &rule.value2, subs, window, cx);
        RuleRow { field: rule.field, op: rule.op, value, value2 }
    }

    /// Abre o editor para uma playlist existente ou para uma nova (`None`).
    pub fn open_smart_editor(&mut self, target: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let pl = target.and_then(|i| self.st.smart_playlists.get(i).cloned()).unwrap_or_else(|| SmartPlaylist {
            name: String::new(),
            match_all: true,
            rules: vec![Rule::new(Field::Genre)],
            sort: SmartSort::Library,
            limit: None,
        });
        let mut subs = Vec::new();
        let name = self.smart_input("Nome da playlist", &pl.name, &mut subs, window, cx);
        let limit_text = pl.limit.map(|n| n.to_string()).unwrap_or_else(|| "25".into());
        let limit = self.smart_input("25", &limit_text, &mut subs, window, cx);
        let rules = pl.rules.iter().map(|r| self.smart_rule_row(r, &mut subs, window, cx)).collect();
        window.focus(&name.focus_handle(cx), cx);
        self.menu = None;
        self.popover = None;
        self.smart.editor = Some(SmartEditor {
            target,
            name,
            match_all: pl.match_all,
            rules,
            sort: pl.sort,
            limit_on: pl.limit.is_some(),
            limit,
            dropdown: None,
            preview: None,
            _subs: subs,
        });
        cx.notify();
    }

    pub fn close_smart_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.smart.editor.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn smart_draft(editor: &SmartEditor, cx: &App) -> SmartPlaylist {
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        SmartPlaylist {
            name: text(&editor.name),
            match_all: editor.match_all,
            rules: editor
                .rules
                .iter()
                .map(|r| Rule { field: r.field, op: r.op, value: text(&r.value), value2: text(&r.value2) })
                .collect(),
            sort: editor.sort,
            limit: if editor.limit_on { text(&editor.limit).parse().ok().filter(|&n| n > 0) } else { None },
        }
    }

    pub fn save_smart_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.smart.editor.take() else { return };
        window.focus(&self.focus, cx);
        let mut pl = Self::smart_draft(&editor, cx);
        if pl.name.is_empty() {
            pl.name = format!("Playlist inteligente {}", self.st.smart_playlists.len() + 1);
        }
        let idx = match editor.target.filter(|&i| i < self.st.smart_playlists.len()) {
            Some(i) => {
                self.st.smart_playlists[i] = pl;
                i
            }
            None => {
                self.notify_toast(format!("Playlist inteligente “{}” criada", pl.name));
                self.st.smart_playlists.push(pl);
                self.st.smart_playlists.len() - 1
            }
        };
        self.invalidate_rows();
        self.mark_dirty();
        self.navigate(Page::Smart(idx), cx);
    }

    pub fn delete_smart(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.st.smart_playlists.len() {
            return;
        }
        let pl = self.st.smart_playlists.remove(i);
        self.notify_toast(format!("Playlist inteligente “{}” excluída", pl.name));
        let fix = |p: Page| match p {
            Page::Smart(j) if j == i => Page::Songs,
            Page::Smart(j) if j > i => Page::Smart(j - 1),
            p => p,
        };
        self.page = fix(self.page);
        self.history = self.history.iter().map(|&p| fix(p)).collect();
        self.invalidate_rows();
        self.mark_dirty();
        cx.notify();
    }

    // ───────────────────────────── barra lateral ─────────────────────────────

    pub fn render_smart_section(&mut self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page;
        let mut list = div().flex().flex_col().gap(px(2.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pr(px(2.0))
                .child(section_title("Playlists inteligentes", theme))
                .child(
                    div().mt(px(14.0)).child(
                        icon_button("smart-new", Icon::Plus, 14.0, theme.text_muted, theme)
                            .on_click(cx.listener(|this, _, window, cx| this.open_smart_editor(None, window, cx))),
                    ),
                ),
        );
        for (i, pl) in self.st.smart_playlists.iter().enumerate() {
            list = list.child(
                nav_item(("smart", i), Icon::Wand, pl.name.clone().into(), None, page == Page::Smart(i), theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Page::Smart(i), cx))),
            );
        }
        list
    }

    // ───────────────────────────── editor ─────────────────────────────

    pub fn render_smart_layers(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut layers = Vec::new();
        if let Some(i) = self.smart.confirm_delete {
            layers.push(self.smart_backdrop("smart-del-backdrop", cx));
            layers.push(self.render_smart_confirm(i, theme, cx));
        }
        if self.smart.editor.is_some() {
            layers.push(self.smart_backdrop("smart-backdrop", cx));
            layers.push(self.render_smart_editor(theme, window, cx));
            if let Some(dd) = self.render_smart_dropdown(theme, cx) {
                layers.push(dd);
            }
        }
        layers
    }

    fn smart_backdrop(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(id)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.45))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.smart.confirm_delete = None;
                    this.close_smart_editor(window, cx);
                    cx.notify()
                }),
            )
            .into_any_element()
    }

    fn render_smart_confirm(&mut self, i: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.st.smart_playlists.get(i).map(|p| p.name.clone()).unwrap_or_default();
        centered(
            dialog("smart-confirm", 420.0, theme)
                .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child(format!("Excluir “{name}”?")))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme.text_muted)
                        .child("As músicas continuam na biblioteca; só a playlist inteligente é removida."),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(10.0))
                        .child(pill_button("smart-del-cancel", None, "Cancelar", false, theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.smart.confirm_delete = None;
                                cx.notify()
                            },
                        )))
                        .child(pill_button("smart-del-ok", None, "Excluir", true, theme).bg(theme.danger).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.smart.confirm_delete = None;
                                this.delete_smart(i, cx)
                            }),
                        )),
                ),
        )
    }

    fn render_smart_editor(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = &self.smart.editor else { return div().into_any_element() };
        // Prévia: quantas faixas o rascunho pega (só reavalia quando o rascunho muda).
        let draft = Self::smart_draft(editor, cx);
        let count = match &editor.preview {
            Some((d, n)) if *d == draft => *n,
            _ => {
                let stats = smart::Stats {
                    favorites: &self.st.favorites,
                    play_counts: &self.st.play_counts,
                    last_played: &self.st.last_played,
                    ratings: &self.st.ratings,
                    now: smart::now_secs(),
                    seed: self.smart.seed,
                };
                let n = draft.evaluate(&self.library, &stats).len();
                if let Some(e) = &mut self.smart.editor {
                    e.preview = Some((draft, n));
                }
                n
            }
        };
        let Some(editor) = &self.smart.editor else { return div().into_any_element() };
        let style = InputStyle::from_theme(theme);
        let mut all_inputs = vec![editor.name.clone(), editor.limit.clone()];
        for r in &editor.rules {
            all_inputs.push(r.value.clone());
            all_inputs.push(r.value2.clone());
        }
        for input in &all_inputs {
            input.update(cx, |i, _| i.set_style(style));
        }

        let title = if editor.target.is_some() { "Editar playlist inteligente" } else { "Nova playlist inteligente" };
        let match_all = editor.match_all;
        let mut rules = div().flex().flex_col().gap(px(8.0));
        for (k, r) in editor.rules.iter().enumerate() {
            let kind = r.field.kind();
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(dropdown_button(("smart-field", k), r.field.label(), 172.0, theme).on_click(cx.listener(
                    move |this, ev: &ClickEvent, _, cx| this.open_smart_dropdown(DropKind::Field(k), ev, cx),
                )))
                .child(dropdown_button(("smart-op", k), r.op.label(), 150.0, theme).on_click(
                    cx.listener(move |this, ev: &ClickEvent, _, cx| this.open_smart_dropdown(DropKind::Op(k), ev, cx)),
                ));
            row = match r.op.arity() {
                0 => row.child(div().flex_1()),
                2 => row
                    .child(input_box(&r.value, window, cx, theme).flex_1())
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child("e"))
                    .child(input_box(&r.value2, window, cx, theme).flex_1()),
                _ => row.child(input_box(&r.value, window, cx, theme).flex_1()).when(kind == Kind::Date, |el| {
                    el.child(div().text_size(px(12.0)).text_color(theme.text_muted).child("dias"))
                }),
            };
            row = row.child(
                icon_button(("smart-rm", k), Icon::X, 13.0, theme.text_muted, theme).size(px(30.0)).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(e) = &mut this.smart.editor
                            && k < e.rules.len()
                        {
                            e.rules.remove(k);
                            e.dropdown = None;
                        }
                        cx.notify()
                    }),
                ),
            );
            rules = rules.child(row);
        }
        if editor.rules.is_empty() {
            rules = rules.child(
                div().text_size(px(12.0)).text_color(theme.text_faint).child("Sem regras: entram todas as faixas."),
            );
        }

        let toggle = |id: &'static str, label: &'static str, active: bool, all: bool, cx: &mut Context<Self>| {
            let hover = theme.glass_active;
            div()
                .id(id)
                .px(px(12.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .when(active, |el| {
                    el.bg(theme.accent).text_color(gpui::hsla(0.0, 0.0, 0.06, 1.0)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |el| el.text_color(theme.text_muted).hover(move |s| s.bg(hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(e) = &mut this.smart.editor {
                        e.match_all = all;
                    }
                    cx.notify()
                }))
        };

        let limit_on = editor.limit_on;
        let body = dialog("smart-editor", 700.0, theme)
            .max_h(px(window.viewport_size().height / px(1.0) - 80.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(Icon::Wand, 18.0, theme.accent))
                    .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child(title)),
            )
            .child(input_box(&editor.name, window, cx, theme).h(px(42.0)).text_size(px(14.0)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .child("Incluir faixas que atendem a")
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .p(px(3.0))
                            .rounded(px(10.0))
                            .bg(theme.glass_strong)
                            .child(toggle("smart-all", "todas", match_all, true, cx))
                            .child(toggle("smart-any", "qualquer uma", !match_all, false, cx)),
                    )
                    .child("das regras:"),
            )
            .child(div().id("smart-rules").flex_shrink(1.0).min_h_0().overflow_y_scroll().child(rules))
            .child(div().flex().child(
                pill_button("smart-add", Some(Icon::Plus), "Adicionar regra", false, theme).on_click(cx.listener(
                    |this, _, window, cx| {
                        let mut subs = Vec::new();
                        let row = this.smart_rule_row(&Rule::new(Field::Artist), &mut subs, window, cx);
                        if let Some(e) = &mut this.smart.editor {
                            e.rules.push(row);
                            e._subs.extend(subs);
                        }
                        cx.notify()
                    },
                )),
            ))
            .child(div().h(px(1.0)).bg(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(13.0))
                    .child("Ordenar por")
                    .child(dropdown_button("smart-sort", editor.sort.label(), 200.0, theme).on_click(
                        cx.listener(|this, ev: &ClickEvent, _, cx| this.open_smart_dropdown(DropKind::Sort, ev, cx)),
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("smart-limit-toggle")
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .child(super::pages::switch(limit_on, theme))
                            .child("Limitar a")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(e) = &mut this.smart.editor {
                                    e.limit_on = !e.limit_on;
                                }
                                cx.notify()
                            })),
                    )
                    .child(
                        input_box(&editor.limit, window, cx, theme).w(px(64.0)).when(!limit_on, |el| el.opacity(0.45)),
                    )
                    .child("faixas"),
            )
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
                            .child(format!("{} na biblioteca atendem às regras", plural(count, "faixa", "faixas"))),
                    )
                    .child(
                        pill_button("smart-cancel", None, "Cancelar", false, theme)
                            .on_click(cx.listener(|this, _, window, cx| this.close_smart_editor(window, cx))),
                    )
                    .child(
                        pill_button("smart-save", None, "Salvar", true, theme)
                            .on_click(cx.listener(|this, _, window, cx| this.save_smart_editor(window, cx))),
                    ),
            );
        centered(body)
    }

    fn open_smart_dropdown(&mut self, kind: DropKind, ev: &ClickEvent, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.smart.editor {
            e.dropdown = if e.dropdown.is_some_and(|(k, _)| k == kind) { None } else { Some((kind, ev.position())) };
        }
        cx.notify();
    }

    fn render_smart_dropdown(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.smart.editor.as_ref()?;
        let (kind, position) = editor.dropdown?;
        let mut list = div()
            .id("smart-dropdown")
            .w(px(220.0))
            .p(px(6.0))
            .rounded(px(14.0))
            .bg(theme.menu)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(soft_shadow())
            .flex()
            .flex_col()
            .gap(px(1.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        match kind {
            DropKind::Field(k) => {
                let current = editor.rules.get(k)?.field;
                list = list.child(menu_heading("Campo", theme));
                for &f in FIELDS {
                    list = list.child(
                        menu_item(SharedString::from(format!("dd-field-{f:?}")), None, f.label(), f == current, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(r) = this.smart.editor.as_mut().and_then(|e| e.rules.get_mut(k)) {
                                    if r.field.kind() != f.kind() || !f.kind().ops().contains(&r.op) {
                                        r.op = f.kind().ops()[0];
                                    }
                                    r.field = f;
                                }
                                this.close_smart_dropdown(cx)
                            })),
                    );
                }
            }
            DropKind::Op(k) => {
                let r = editor.rules.get(k)?;
                list = list.child(menu_heading("Condição", theme));
                for &op in r.field.kind().ops() {
                    list = list.child(
                        menu_item(SharedString::from(format!("dd-op-{op:?}")), None, op.label(), op == r.op, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(r) = this.smart.editor.as_mut().and_then(|e| e.rules.get_mut(k)) {
                                    r.op = op;
                                }
                                this.close_smart_dropdown(cx)
                            })),
                    );
                }
            }
            DropKind::Sort => {
                list = list.child(menu_heading("Ordenar por", theme));
                for &s in SORTS {
                    list = list.child(
                        menu_item(
                            SharedString::from(format!("dd-sort-{s:?}")),
                            None,
                            s.label(),
                            s == editor.sort,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = &mut this.smart.editor {
                                e.sort = s;
                            }
                            this.close_smart_dropdown(cx)
                        })),
                    );
                }
            }
        }
        // Clicar fora fecha só o menu, mantendo o editor aberto.
        let catcher = div()
            .id("smart-dropdown-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_smart_dropdown(cx)));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(catcher)
                .child(
                    deferred(
                        anchored()
                            .position(position + point(px(0.0), px(14.0)))
                            .snap_to_window_with_margin(px(10.0))
                            .child(list),
                    )
                    .with_priority(3),
                )
                .into_any_element(),
        )
    }

    fn close_smart_dropdown(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.smart.editor {
            e.dropdown = None;
        }
        cx.notify();
    }
}

fn centered(child: impl IntoElement) -> AnyElement {
    div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().child(child).into_any_element()
}

fn dialog(id: &'static str, width: f32, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(width))
        .p(px(24.0))
        .rounded(px(22.0))
        .bg(theme.menu)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(soft_shadow())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn dropdown_button(
    id: impl Into<gpui::ElementId>,
    label: &str,
    width: f32,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.glass_active;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .w(px(width))
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .bg(theme.glass_strong)
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_size(px(13.0))
        .hover(move |s| s.bg(hover))
        .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
        .child(icon(Icon::ChevronDown, 13.0, theme.text_muted))
}

/// Caixa com um `TextInput`; clicar nela foca o campo.
fn input_box(input: &Entity<TextInput>, window: &Window, cx: &App, theme: &Theme) -> gpui::Div {
    let focused = input.focus_handle(cx).is_focused(window);
    let handle = input.clone();
    div()
        .flex()
        .items_center()
        .min_w_0()
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .bg(theme.glass_strong)
        .border_1()
        .border_color(if focused { theme.accent_alpha(0.7) } else { theme.border })
        .cursor_text()
        .text_size(px(13.0))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&handle.focus_handle(cx), cx);
            cx.stop_propagation();
        })
        .child(input.clone())
}

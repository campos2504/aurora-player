//! Ações de teclado da janela (as teclas ficam em `ui::bind_keys`).

use gpui::{Context, Div, Focusable, Stateful, prelude::*};

use super::*;

impl Aurora {
    /// Há um diálogo aberto: os atalhos da lista não podem agir por trás dele.
    fn dialog_open(&self) -> bool {
        self.overlays.modal.is_some()
            || self.tags.editor.is_some()
            || self.smart.editor.is_some()
            || self.smart.confirm_delete.is_some()
    }

    /// Reprodução: tocar/pausar, faixas, busca na faixa, volume, aleatório e repetir.
    pub(super) fn with_playback_actions(&self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &PlayPause, _, cx| this.toggle_play(cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.next(cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.previous(cx)))
            .on_action(cx.listener(|this, _: &Stop, _, cx| this.stop(cx)))
            .on_action(cx.listener(|this, _: &SeekForward, _, cx| {
                this.seek_by(5.0);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &SeekBackward, _, cx| {
                this.seek_by(-5.0);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &VolumeUp, _, cx| {
                this.set_volume(this.cast_volume().unwrap_or(this.st.volume) + 0.05);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &VolumeDown, _, cx| {
                this.set_volume(this.cast_volume().unwrap_or(this.st.volume) - 0.05);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ToggleMute, _, cx| {
                this.toggle_mute();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &ToggleShuffle, _, cx| {
                this.toggle_shuffle();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &CycleRepeat, _, cx| {
                this.cycle_repeat();
                cx.notify()
            }))
    }

    /// Navegação, biblioteca, seleção e janela.
    pub(super) fn with_app_actions(&self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        #[cfg(target_os = "macos")]
        let root = self.with_menu_actions(root, cx);
        root.on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
            window.focus(&this.browse.search.input.focus_handle(cx), cx);
            this.browse.search.input.update(cx, |input, cx| input.select_all(window, cx));
            if !this.browse.page.is_searchable() {
                this.navigate(Page::Songs, cx);
            }
            cx.notify()
        }))
        .on_action(cx.listener(|this, _: &ToggleEqualizer, _, cx| {
            this.overlays.popover =
                if this.overlays.popover == Some(Popover::Equalizer) { None } else { Some(Popover::Equalizer) };
            cx.notify()
        }))
        .on_action(cx.listener(|this, _: &ShowNowPlaying, _, cx| this.navigate(Page::NowPlaying, cx)))
        .on_action(cx.listener(|this, _: &ShowQueue, _, cx| this.navigate(Page::Queue, cx)))
        .on_action(cx.listener(|this, _: &ShowLibrary, _, cx| this.navigate(Page::Songs, cx)))
        .on_action(cx.listener(|this, _: &ToggleLike, _, cx| {
            if let Some(n) = &this.playback.now {
                let t = n.track;
                this.toggle_favorite(t);
            }
            cx.notify()
        }))
        .on_action(cx.listener(|this, _: &AddFolder, _, cx| this.prompt_add_folder(cx)))
        .on_action(cx.listener(|this, _: &Rescan, _, cx| this.start_scan(cx)))
        .on_action(
            cx.listener(|this, _: &super::tag_editor::EditTags, window, cx| this.edit_selection_tags(window, cx)),
        )
        .on_action(cx.listener(|this, _: &Back, window, cx| {
            if this.overlays.menu.is_some()
                || this.overlays.popover.is_some()
                || this.overlays.modal.is_some()
                || this.tags.editor.is_some()
            {
                this.overlays.menu = None;
                this.overlays.popover = None;
                this.overlays.modal = None;
                this.tags.editor = None;
                cx.notify();
            } else if this.smart.editor.is_some() || this.smart.confirm_delete.is_some() {
                this.smart.confirm_delete = None;
                this.close_smart_editor(window, cx);
            } else if this.browse.history.is_empty() {
                // Nada para voltar: no Android o "Voltar" manda o app para o fundo.
                cx.propagate();
                #[cfg(target_os = "android")]
                crate::android::leave_app();
            } else {
                this.go_back(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &Quit, _, cx| {
            this.persist();
            cx.quit();
        }))
        // Só com o foco na janela (não num campo de texto, que pode não tratar essas teclas).
        .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
            if this.focus.is_focused(window) && !this.dialog_open() {
                this.select_all(cx)
            }
        }))
        .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step_selection(-1, false, cx)))
        .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_selection(1, false, cx)))
        .on_action(cx.listener(|this, _: &ExtendPrev, _, cx| this.step_selection(-1, true, cx)))
        .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.step_selection(1, true, cx)))
        .on_action(cx.listener(|this, _: &PlaySelection, _, cx| {
            if !this.dialog_open() {
                this.play_selection(cx)
            }
        }))
        .on_action(cx.listener(|this, _: &RemoveSelection, window, cx| {
            if this.focus.is_focused(window) && !this.dialog_open() {
                this.remove_selection(cx)
            }
        }))
    }
}

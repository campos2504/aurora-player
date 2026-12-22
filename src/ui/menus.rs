//! Barra de menus do macOS. Sem ela o sistema não oferece ⌘H, ⌘M nem ⌘W.
//!
//! O GPUI copia para cada item o atalho já registrado para a ação, por isso [`init`] roda
//! depois de `ui::bind_keys`. A janela vê a tecla antes do menu, mas o que ela não trata o menu
//! captura, inclusive o que seguiria para o campo de texto. Logo, nenhum item pode ter um
//! atalho sem ⌘ (o teste `menu_shortcuts_always_use_command` garante isso).

use gpui::{Action, App, Context, Div, KeyBinding, Menu, MenuItem, OsAction, Stateful, actions, prelude::*};

use super::*;

actions!(
    aurora_menu,
    [
        HideAurora,
        HideOthers,
        CloseWindow,
        MinimizeWindow,
        /// O mesmo que `PlayPause`, sem atalho. O GPUI daria ao item o primeiro atalho da ação, o
        /// espaço, e o menu o tomaria do campo de busca (que só o desliga com `NoAction`).
        TogglePlayback,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-h", HideAurora, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
    ]);

    // Globais: valem também com a janela minimizada, quando nenhuma está ativa para tratá-las.
    cx.on_action(|_: &HideAurora, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    // O estado é salvo pelo `on_app_quit` da janela.
    cx.on_action(|_: &Quit, cx| cx.quit());
    also_when_minimized::<TogglePlayback>(cx);
    also_when_minimized::<Next>(cx);
    also_when_minimized::<Previous>(cx);
    also_when_minimized::<Stop>(cx);
    also_when_minimized::<ToggleShuffle>(cx);
    also_when_minimized::<CycleRepeat>(cx);
    also_when_minimized::<VolumeUp>(cx);
    also_when_minimized::<VolumeDown>(cx);
    also_when_minimized::<ToggleMute>(cx);

    cx.set_menus(menus());
}

/// Sem janela ativa o GPUI só procura tratadores globais e desabilitaria o item; a música segue
/// tocando com a janela minimizada, então a ação é entregue a ela mesmo assim.
fn also_when_minimized<A: Action>(cx: &mut App) {
    cx.on_action(|action: &A, cx| {
        if cx.active_window().is_some() {
            return;
        }
        let action = action.boxed_clone();
        if let Some(window) = cx.windows().first()
            && let Err(err) = window.update(cx, |_, window, cx| window.dispatch_action(action, cx))
        {
            log::warn!("não foi possível entregar a ação do menu à janela: {err:#}");
        }
    });
}

fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Aurora").items([
            MenuItem::action("Ocultar Aurora", HideAurora),
            MenuItem::action("Ocultar Outros", HideOthers),
            MenuItem::separator(),
            MenuItem::action("Encerrar Aurora", Quit),
        ]),
        Menu::new("Arquivo").items([
            MenuItem::action("Adicionar pasta…", AddFolder),
            MenuItem::action("Reescanear", Rescan),
            MenuItem::separator(),
            MenuItem::action("Fechar janela", CloseWindow),
        ]),
        // Ações do campo de texto: sem um campo focado, o macOS mostra os itens desabilitados.
        // Desfazer/Refazer ficam de fora porque o campo não os implementa.
        Menu::new("Editar").items([
            MenuItem::os_action("Recortar", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copiar", input::Copy, OsAction::Copy),
            MenuItem::os_action("Colar", input::Paste, OsAction::Paste),
            MenuItem::separator(),
            MenuItem::os_action("Selecionar tudo", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Reprodução").items([
            MenuItem::action("Tocar/Pausar", TogglePlayback),
            MenuItem::action("Próxima", Next),
            MenuItem::action("Anterior", Previous),
            MenuItem::action("Parar", Stop),
            MenuItem::separator(),
            MenuItem::action("Aleatório", ToggleShuffle),
            MenuItem::action("Repetir", CycleRepeat),
            MenuItem::separator(),
            MenuItem::action("Aumentar volume", VolumeUp),
            MenuItem::action("Diminuir volume", VolumeDown),
            MenuItem::action("Mudo", ToggleMute),
        ]),
        Menu::new("Visualizar").items([
            MenuItem::action("Biblioteca", ShowLibrary),
            MenuItem::action("Tocando agora", ShowNowPlaying),
            MenuItem::action("Fila", ShowQueue),
            MenuItem::separator(),
            MenuItem::action("Buscar", FocusSearch),
            MenuItem::action("Equalizador", ToggleEqualizer),
        ]),
        Menu::new("Janela").items([MenuItem::action("Minimizar", MinimizeWindow)]),
    ]
}

impl Aurora {
    /// Itens do menu que dependem da janela.
    pub(super) fn with_menu_actions(&self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle_play(cx)))
            // Como o botão vermelho: remove a janela, e o `on_window_closed` de `start` encerra o app.
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, div};

    use super::*;

    #[gpui::test]
    fn menu_shortcuts_always_use_command(cx: &mut TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            // A mesma escolha do gpui-pre-macos (`create_menu_item`): o primeiro atalho sem
            // contexto ou, se não houver, o primeiro registrado.
            let shortcut = |action: &dyn Action| {
                let bindings: Vec<_> = keymap.bindings_for_action(action).collect();
                let chosen = bindings.iter().find(|b| b.predicate().is_none()).or(bindings.first());
                chosen.map(|b| b.keystrokes().to_vec())
            };
            for item in menus().into_iter().flat_map(|menu| menu.items) {
                let MenuItem::Action { name, action, .. } = item else { continue };
                if let Some(keys) = shortcut(action.as_ref()) {
                    assert!(keys.iter().all(|k| k.modifiers().platform), "“{name}” tem atalho sem ⌘");
                }
            }
            assert!(shortcut(&TogglePlayback).is_none());
            // O motivo de `TogglePlayback` existir: `PlayPause` levaria o espaço para o menu.
            assert!(shortcut(&PlayPause).is_some_and(|keys| !keys[0].modifiers().modified()));
        });
    }

    struct Host {
        focus: FocusHandle,
        skipped: usize,
    }

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().track_focus(&self.focus).size_full().on_action(cx.listener(|this, _: &Next, _, _| this.skipped += 1))
        }
    }

    #[gpui::test]
    fn playback_items_reach_the_window_once(cx: &mut TestAppContext) {
        cx.update(init);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Host { focus, skipped: 0 }
        });
        cx.run_until_parked();

        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.cx.update(|cx| {
            assert!(cx.active_window().is_some());
            cx.dispatch_action(&Next);
        });
        cx.run_until_parked();
        assert_eq!(host.read_with(cx, |h, _| h.skipped), 1);

        // Minimizada: nenhuma janela ativa, e o item continua disponível.
        cx.deactivate_window();
        cx.cx.update(|cx| {
            assert!(cx.active_window().is_none());
            assert!(cx.is_action_available(&Next));
            cx.dispatch_action(&Next);
        });
        cx.run_until_parked();
        assert_eq!(host.read_with(cx, |h, _| h.skipped), 2);
    }
}

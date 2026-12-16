//! Capturas de tela sem janela (texto e Metal reais) para revisar o visual.
//! Só roda com `AURORA_SCREENSHOT_DIR` definido:
//! `AURORA_DATA_DIR=<dados> AURORA_SCREENSHOT_DIR=<saída> cargo test --test screenshots`

use std::path::PathBuf;
use std::sync::Arc;

use aurora_player::equalizer::EqPreset;
use aurora_player::library::TrackIx;
use aurora_player::ui::{
    Aurora, ContextMenu, MenuOrigin, ModalKind, Page, Popover, RowIx, SleepTimer, SortKey, bind_keys,
};
use gpui::{AppContext as _, HeadlessAppContext, px, size};

fn ix(i: usize) -> TrackIx {
    TrackIx::new(i)
}

fn ixs(v: &[usize]) -> Vec<TrackIx> {
    v.iter().map(|&i| ix(i)).collect()
}

fn composite(image: &image::RgbaImage) -> image::RgbaImage {
    // Simula o papel de parede desfocado atrás da janela translúcida.
    let (w, h) = image.dimensions();
    image::RgbaImage::from_fn(w, h, |x, y| {
        let fx = x as f32 / w as f32;
        let fy = y as f32 / h as f32;
        let bg = [28.0 + 40.0 * fx, 22.0 + 18.0 * fy, 48.0 + 50.0 * (1.0 - fx) * fy];
        let p = image.get_pixel(x, y).0;
        let a = p[3] as f32 / 255.0;
        let mix = |i: usize| (p[i] as f32 + bg[i] * (1.0 - a)).min(255.0) as u8;
        image::Rgba([mix(0), mix(1), mix(2), 255])
    })
}

fn main() {
    let Some(dir) = std::env::var_os("AURORA_SCREENSHOT_DIR").map(PathBuf::from) else {
        println!("AURORA_SCREENSHOT_DIR não definido; nada a fazer.");
        return;
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::bench_text_system(),
        Arc::new(aurora_player::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(bind_keys);
    let window =
        cx.open_window(size(px(1320.0), px(840.0)), |window, cx| cx.new(|cx| Aurora::new(window, cx))).unwrap();
    cx.allow_parking();
    cx.run_until_parked();

    let shots: &[(&str, Page)] = &[
        ("01-songs", Page::Songs),
        ("02-albums", Page::Albums),
        ("03-album", Page::Album(0)),
        ("04-now-playing", Page::NowPlaying),
        ("05-queue", Page::Queue),
        ("06-settings", Page::Settings),
        ("07-equalizer", Page::Songs),
        ("08-menu", Page::Album(1)),
        ("09-multi-select", Page::Songs),
        ("10-multi-menu", Page::Songs),
        ("14-smart", Page::Smart(0)),
        ("15-smart-top", Page::Smart(3)),
        ("16-smart-editor", Page::Smart(3)),
        ("17-folders", Page::Folders),
        ("18-folder", Page::Folders),
        ("19-ratings", Page::Songs),
        ("20-recently-added", Page::RecentlyAdded),
        ("21-album-discs", Page::Albums),
        ("22-compilation", Page::Albums),
        ("23-new-smart", Page::Songs),
        // Por último: o arraste abaixo parte da fila com a seleção desta captura.
        ("11-queue-select", Page::Queue),
    ];
    for (name, page) in shots {
        cx.update_window(window.into(), |view, window, cx| {
            let entity = view.downcast::<Aurora>().unwrap();
            entity.update(cx, |app, cx| {
                if app.playback_mut().now.is_none() {
                    let items: Vec<TrackIx> = app.library().ixs().collect();
                    app.playback_mut().queue.set(items, 0);
                    app.start_track(ix(0), std::time::Duration::from_secs(9), true, cx);
                    app.toggle_favorite(ix(2));
                }
                app.overlays_mut().popover = None;
                app.overlays_mut().menu = None;
                app.browse_mut().selection.clear();
                app.close_smart_editor(window, cx);
                app.browse_mut().sort = (SortKey::Natural, true);
                app.browse_mut().page = *page;
                // Páginas que dependem de índices da biblioteca de demonstração.
                let album = |title: &str| app.library().albums.iter().position(|a| a.title == title);
                match *name {
                    "18-folder" => {
                        if let Some(i) = app.library().folders.iter().position(|f| f.name == "Aurora Boreal") {
                            app.browse_mut().page = Page::Folder(i);
                        }
                    }
                    "19-ratings" => app.browse_mut().sort = (SortKey::Rating, false),
                    "21-album-discs" => {
                        if let Some(i) = album("Ao Vivo") {
                            app.browse_mut().page = Page::Album(i);
                        }
                    }
                    "22-compilation" => {
                        if let Some(i) = album("Verão 2000") {
                            app.browse_mut().page = Page::Album(i);
                        }
                    }
                    _ => {}
                }
                app.invalidate_rows();
                // Espectro e cores fictícios para a foto.
                let bars: Vec<f32> = (0..64)
                    .map(|i| {
                        let x = i as f32 / 64.0;
                        (0.85 - x * 0.55) * (0.65 + 0.35 * (i as f32 * 0.9).sin().abs())
                    })
                    .collect();
                app.freeze_visuals(&bars, Some(2));
                if *name == "07-equalizer" {
                    app.apply_preset(EqPreset::from_name("Rock"));
                    app.overlays_mut().popover = Some(Popover::Equalizer);
                }
                app.refresh_rows();
                if *name == "08-menu"
                    && let Some(&first) = app.browse_mut().rows.first()
                {
                    app.overlays_mut().menu = Some(ContextMenu {
                        position: gpui::point(px(620.0), px(380.0)),
                        tracks: vec![first],
                        rows: vec![RowIx(0)],
                        origin: MenuOrigin::Library,
                        show_playlists: false,
                    });
                }
                if name.starts_with("09") || name.starts_with("10") || name.starts_with("11") {
                    app.refresh_rows();
                    app.browse_mut().selection.set([1, 2, 4].map(RowIx));
                }
                if *name == "10-multi-menu" {
                    app.open_row_menu(RowIx(2), gpui::point(px(620.0), px(330.0)), cx);
                }
                if *name == "16-smart-editor" {
                    app.open_smart_editor(Some(3), window, cx);
                }
                if *name == "23-new-smart" {
                    app.open_smart_editor(None, window, cx);
                }
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
        // Dá tempo para as capas carregarem do disco.
        std::thread::sleep(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        let image = cx.capture_screenshot(window.into()).unwrap();
        composite(&image).save(dir.join(format!("{name}.png"))).unwrap();
    }

    // Arrasta a seleção da fila (linhas 2, 3 e 5) até a linha 7 com eventos de mouse reais.
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point};
    let (from, to) = (point(px(660.0), px(244.0)), point(px(660.0), px(524.0)));
    let events = [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseMove(MouseMoveEvent {
            position: from + point(px(0.0), px(30.0)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }),
        PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }),
    ];
    for event in events {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    let image = cx.capture_screenshot(window.into()).unwrap();
    composite(&image).save(dir.join("12-queue-dragging.png")).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).unwrap();
    composite(&image).save(dir.join("13-queue-dropped.png")).unwrap();

    // Editor de tags: uma faixa e o álbum inteiro (campos diferentes aparecem como "(vários)").
    for (name, tracks) in [("25-tag-editor", ixs(&[0])), ("26-tag-editor-bulk", ixs(&[0, 1, 2, 3]))] {
        cx.update_window(window.into(), |view, window, cx| {
            let entity = view.downcast::<Aurora>().unwrap();
            entity.update(cx, |app, cx| {
                app.dismiss_tag_editor();
                app.browse_mut().page = Page::Songs;
                app.browse_mut().selection.clear();
                app.open_tag_editor(tracks.clone(), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        let image = cx.capture_screenshot(window.into()).unwrap();
        composite(&image).save(dir.join(format!("{name}.png"))).unwrap();
    }

    cx.update_window(window.into(), |view, _, cx| {
        view.downcast::<Aurora>().unwrap().update(cx, |app, _| app.dismiss_tag_editor());
    })
    .unwrap();

    // Editor de regras com o menu de campo aberto (clique real no botão "Gênero").
    cx.update_window(window.into(), |view, window, cx| {
        let entity = view.downcast::<Aurora>().unwrap();
        entity.update(cx, |app, cx| {
            app.browse_mut().page = Page::Songs;
            app.browse_mut().selection.clear();
            app.open_smart_editor(None, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    let at = point(px(420.0), px(412.0));
    for event in [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
    ] {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    let image = cx.capture_screenshot(window.into()).unwrap();
    composite(&image).save(dir.join("24-smart-dropdown.png")).unwrap();

    extra_shots(&mut cx, window.into(), &dir);

    // Layout compacto: janela estreita no desktop e, simulando um celular (toque e áreas
    // seguras de barra de status e de gestos), em pé e deitado.
    compact_shots(&mut cx, &dir, "60-narrow", size(px(420.0), px(860.0)));
    aurora_player::ui::responsive::set_host(aurora_player::ui::responsive::Host {
        touch: true,
        safe_area: || aurora_player::ui::responsive::Insets { top: 32.0, bottom: 20.0, left: 0.0, right: 0.0 },
    });
    compact_shots(&mut cx, &dir, "70-phone", size(px(412.0), px(892.0)));
    compact_shots(&mut cx, &dir, "80-phone-landscape", size(px(892.0), px(412.0)));

    // Ponta a ponta (altera os arquivos de música!): `AURORA_E2E_TAGS=1`.
    if std::env::var_os("AURORA_E2E_TAGS").is_some() {
        e2e_tags_and_watch(&mut cx, window.into(), &dir);
    }
}

fn capture(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle, dir: &std::path::Path, name: &str) {
    cx.run_until_parked();
    std::thread::sleep(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    let image = cx.capture_screenshot(window).unwrap();
    composite(&image).save(dir.join(format!("{name}.png"))).unwrap();
}

/// Estado comum antes de cada captura extra: sem menus, seleção, avisos nem editores.
fn shot(
    cx: &mut HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    dir: &std::path::Path,
    name: &str,
    setup: impl FnOnce(&mut Aurora, &mut gpui::Window, &mut gpui::Context<Aurora>),
) {
    cx.update_window(window, |view, window, cx| {
        view.downcast::<Aurora>().unwrap().update(cx, |app, cx| {
            app.overlays_mut().popover = None;
            app.overlays_mut().menu = None;
            app.overlays_mut().modal = None;
            app.set_smart_delete_confirmation(None);
            app.close_smart_editor(window, cx);
            app.browse_mut().selection.clear();
            app.browse_mut().sort = (SortKey::Natural, true);
            setup(app, window, cx);
            app.overlays_mut().toast = None;
            app.invalidate_rows();
            app.refresh_rows();
            cx.notify();
        })
    })
    .unwrap();
    capture(cx, window, dir, name);
}

/// Telas principais numa janela nova do tamanho dado (`<prefix>-<tela>.png`).
fn compact_shots(
    cx: &mut HeadlessAppContext,
    dir: &std::path::Path,
    prefix: &str,
    window_size: gpui::Size<gpui::Pixels>,
) {
    let window = cx.open_window(window_size, |window, cx| cx.new(|cx| Aurora::new(window, cx))).unwrap().into();
    cx.run_until_parked();
    std::thread::sleep(std::time::Duration::from_millis(400));
    let screens: &[(&str, Page, Option<Popover>, bool)] = &[
        ("songs", Page::Songs, None, false),
        ("albums", Page::Albums, None, false),
        ("album", Page::Album(0), None, false),
        ("now-playing", Page::NowPlaying, None, false),
        ("lyrics", Page::NowPlaying, None, true),
        ("queue", Page::Queue, None, false),
        ("library", Page::Songs, Some(Popover::Library), false),
        ("settings", Page::Settings, None, false),
    ];
    for &(name, page, popover, lyrics) in screens {
        shot(cx, window, dir, &format!("{prefix}-{name}"), |app, _, cx| {
            if app.playback_mut().now.is_none() {
                let items: Vec<TrackIx> = app.library().ixs().collect();
                app.playback_mut().queue.set(items, 0);
                app.start_track(ix(0), std::time::Duration::from_secs(9), true, cx);
            }
            app.browse_mut().page = page;
            app.overlays_mut().popover = popover;
            app.set_lyrics_view(lyrics);
            let bars: Vec<f32> = (0..64).map(|i| 0.2 + 0.6 * (i as f32 * 0.7).sin().abs()).collect();
            app.freeze_visuals(&bars, Some(2));
        });
    }
}

/// Mais telas para comparar antes/depois de mudanças internas (popovers, páginas, diálogos, ajustes).
fn extra_shots(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle, dir: &std::path::Path) {
    use gpui::{Modifiers, PlatformInput, ScrollDelta, ScrollEvent, point};

    for (name, popover) in [
        ("30-popover-speed", Popover::Speed),
        ("31-popover-sleep", Popover::Sleep),
        ("32-popover-cast", Popover::Cast),
        ("33-popover-output", Popover::Output),
    ] {
        shot(cx, window, dir, name, |app, _, _| {
            app.browse_mut().page = Page::Songs;
            app.overlays_mut().popover = Some(popover);
        });
    }
    shot(cx, window, dir, "34-sleep-badge", |app, _, _| {
        app.browse_mut().page = Page::Songs;
        app.playback_mut().sleep = Some(SleepTimer::EndOfTrack);
    });
    for (name, page) in [
        ("35-artists", Page::Artists),
        ("36-genres", Page::Genres),
        ("37-artist", Page::Artist(0)),
        ("38-genre", Page::Genre(1)),
        ("39-favorites", Page::Favorites),
        ("40-recent", Page::Recent),
        ("41-most-played", Page::MostPlayed),
        ("42-smart-empty", Page::Smart(1)),
    ] {
        shot(cx, window, dir, name, |app, _, _| {
            app.playback_mut().sleep = None;
            app.browse_mut().page = page;
        });
    }
    shot(cx, window, dir, "43-playlist", |app, _, cx| {
        app.create_playlist("Estrada".into(), ixs(&[3, 1, 4, 5]), cx);
        app.browse_mut().page = Page::Playlist(0);
    });
    shot(cx, window, dir, "44-playlist-menu", |app, _, cx| {
        app.browse_mut().page = Page::Playlist(0);
        app.refresh_rows();
        app.open_row_menu(RowIx(1), point(px(620.0), px(420.0)), cx);
    });
    shot(cx, window, dir, "45-queue-menu", |app, _, cx| {
        app.browse_mut().page = Page::Queue;
        app.refresh_rows();
        app.open_row_menu(RowIx(2), point(px(620.0), px(300.0)), cx);
    });
    shot(cx, window, dir, "46-menu-playlists", |app, _, cx| {
        app.browse_mut().page = Page::Songs;
        app.refresh_rows();
        app.open_row_menu(RowIx(0), point(px(620.0), px(300.0)), cx);
        if let Some(m) = &mut app.overlays_mut().menu {
            m.show_playlists = true;
        }
    });
    shot(cx, window, dir, "47-modal-new", |app, window, cx| {
        app.browse_mut().page = Page::Songs;
        app.open_modal(ModalKind::NewPlaylist { tracks: ixs(&[0, 1]) }, window, cx);
    });
    shot(cx, window, dir, "48-modal-delete", |app, window, cx| {
        app.browse_mut().page = Page::Playlist(0);
        app.open_modal(ModalKind::DeletePlaylist(0), window, cx);
    });
    shot(cx, window, dir, "49-smart-confirm", |app, _, _| {
        app.browse_mut().page = Page::Smart(0);
        app.set_smart_delete_confirmation(Some(0));
    });
    shot(cx, window, dir, "50-search", |app, _, _| {
        app.browse_mut().page = Page::Songs;
        app.browse_mut().search.text = "gl".into();
    });
    shot(cx, window, dir, "51-search-albums", |app, _, _| {
        app.browse_mut().page = Page::Albums;
        app.browse_mut().search.text = "o".into();
    });
    shot(cx, window, dir, "52-settings", |app, _, _| {
        app.browse_mut().search.text.clear();
        app.browse_mut().page = Page::Settings;
    });
    // Rola os ajustes até o fim, uma tela por vez.
    for i in 0..6 {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: point(px(900.0), px(500.0)),
                    delta: ScrollDelta::Pixels(point(px(0.0), px(-560.0))),
                    modifiers: Modifiers::default(),
                    touch_phase: Default::default(),
                    source: Default::default(),
                }),
                cx,
            );
        })
        .unwrap();
        capture(cx, window, dir, &format!("53-settings-{}", i + 1));
    }
}

fn e2e_tags_and_watch(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle, dir: &std::path::Path) {
    use std::time::{Duration, Instant};
    let read = |cx: &mut HeadlessAppContext, f: &dyn Fn(&Aurora) -> bool| {
        cx.update_window(window, |view, _, cx| f(view.downcast::<Aurora>().unwrap().read(cx))).unwrap()
    };
    let wait = |cx: &mut HeadlessAppContext, what: &str, f: &dyn Fn(&Aurora) -> bool| {
        let start = Instant::now();
        while !read(cx, f) {
            if start.elapsed() > Duration::from_secs(30) {
                read(cx, &|app| {
                    let albums: Vec<_> = app.library().tracks.iter().map(|t| (&t.album, &t.album_artist)).collect();
                    eprintln!(
                        "editor aberto: {} · aviso: {:?} · {albums:?}",
                        app.tag_editor_open(),
                        app.overlays().toast
                    );
                    true
                });
                panic!("tempo esgotado: {what}");
            }
            std::thread::sleep(Duration::from_millis(100));
            // O relógio do executor de teste não anda sozinho: o `tick` do app depende dele.
            cx.advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        println!("ok: {what} ({:.1} s)", start.elapsed().as_secs_f32());
    };
    let keys = |cx: &mut HeadlessAppContext, keys: &str| {
        for k in keys.split(' ') {
            let k: &'static str = Box::leak(k.to_string().into_boxed_str());
            cx.update_window(window, |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse(k).unwrap(), cx);
            })
            .unwrap();
            cx.run_until_parked();
            // Redesenha para o campo focado registrar o tratador de texto.
            let _ = cx.capture_screenshot(window);
        }
    };

    // Editor em lote do primeiro álbum (foco no Álbum): edita, Tab para "Artista do álbum", Enter salva.
    cx.update_window(window, |view, window, cx| {
        view.downcast::<Aurora>().unwrap().update(cx, |app, cx| {
            app.close_smart_editor(window, cx);
            app.browse_mut().page = Page::Songs;
            app.open_tag_editor(ixs(&[0, 1, 2, 3]), window, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    let _ = cx.capture_screenshot(window);
    keys(cx, "end space d e l u x e tab l u n a enter");
    let edited = |app: &Aurora| {
        app.library().tracks.iter().filter(|t| t.album == "Neon Horizons deluxe" && t.album_artist == "luna").count()
    };
    // A faixa atual (pausada) fica para depois: o decodificador está com o arquivo aberto.
    wait(cx, "3 arquivos gravados, a faixa atual adiada", &|app| {
        !app.tag_editor_open()
            && edited(app) == 3
            && app.overlays().toast.as_ref().is_some_and(|(m, _)| m.contains("quando a faixa mudar"))
    });
    cx.run_until_parked();
    let image = cx.capture_screenshot(window).unwrap();
    composite(&image).save(dir.join("27-tags-saved.png")).unwrap();
    cx.update_window(window, |view, _, cx| view.downcast::<Aurora>().unwrap().update(cx, |app, cx| app.next(cx)))
        .unwrap();
    wait(cx, "faixa adiada gravada depois da troca", &|app| edited(app) == 4);

    let music = read_folder(cx, window);
    let any =
        |app: &Aurora, title: &str| app.library().tracks.iter().find(|t| t.title == title).map(|t| t.path.clone());
    // Arquivo novo na pasta: entra sozinho.
    let src = cx
        .update_window(window, |view, _, cx| any(view.downcast::<Aurora>().unwrap().read(cx), "Glass City"))
        .unwrap()
        .expect("faixa Glass City");
    let extra = music.join("extra.mp3");
    std::fs::copy(&src, &extra).unwrap();
    wait(cx, "arquivo novo detectado", &|app| app.library().by_path.contains_key(&extra));

    // Renomeado: favoritos acompanham.
    cx.update_window(window, |view, _, cx| {
        view.downcast::<Aurora>().unwrap().update(cx, |app, _| {
            app.state_mut().favorites.insert(src.clone());
        })
    })
    .unwrap();
    let renamed = src.with_file_name("Glass City (renomeada).mp3");
    std::fs::rename(&src, &renamed).unwrap();
    wait(cx, "renomeação detectada e favorito migrado", &|app| {
        app.library().by_path.contains_key(&renamed)
            && !app.library().by_path.contains_key(&src)
            && app.state().favorites.contains(&renamed)
    });

    // Apagado: sai da biblioteca.
    std::fs::remove_file(&extra).unwrap();
    wait(cx, "remoção detectada", &|app| !app.library().by_path.contains_key(&extra));
    std::fs::rename(&renamed, &src).unwrap();
    wait(cx, "nome original de volta", &|app| app.library().by_path.contains_key(&src));
}

fn read_folder(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle) -> PathBuf {
    cx.update_window(window, |view, _, cx| view.downcast::<Aurora>().unwrap().read(cx).state().folders[0].clone())
        .unwrap()
}

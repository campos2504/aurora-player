//! Capturas de tela sem janela (texto e Metal reais) para revisar o visual.
//! Só roda com `AURORA_SCREENSHOT_DIR` definido:
//! `AURORA_DATA_DIR=<dados> AURORA_SCREENSHOT_DIR=<saída> cargo test --test screenshots`

use std::path::PathBuf;
use std::sync::Arc;

use aurora_player::ui::{Aurora, ContextMenu, MenuOrigin, Page, Popover, SortKey, bind_keys};
use gpui::{AppContext as _, HeadlessAppContext, px, size};

fn composite(image: &image::RgbaImage) -> image::RgbaImage {
    // Simula o papel de parede desfocado atrás da janela translúcida.
    let (w, h) = image.dimensions();
    image::RgbaImage::from_fn(w, h, |x, y| {
        let fx = x as f32 / w as f32;
        let fy = y as f32 / h as f32;
        let bg = [(28.0 + 40.0 * fx) as f32, (22.0 + 18.0 * fy) as f32, (48.0 + 50.0 * (1.0 - fx) * fy) as f32];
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
                if app.now.is_none() {
                    let items: Vec<usize> = (0..app.library.tracks.len()).collect();
                    app.queue.set(items, 0);
                    app.start_track(0, std::time::Duration::from_secs(9), true, cx);
                    app.toggle_favorite(2);
                    app.st.eq_preset = "Rock".into();
                }
                app.popover = None;
                app.menu = None;
                app.selection.clear();
                app.close_smart_editor(window, cx);
                app.sort = (SortKey::Natural, true);
                app.page = *page;
                // Páginas que dependem de índices da biblioteca de demonstração.
                let album = |title: &str| app.library.albums.iter().position(|a| a.title == title);
                match *name {
                    "18-folder" => {
                        if let Some(i) = app.library.folders.iter().position(|f| f.name == "Aurora Boreal") {
                            app.page = Page::Folder(i);
                        }
                    }
                    "19-ratings" => app.sort = (SortKey::Rating, false),
                    "21-album-discs" => {
                        if let Some(i) = album("Ao Vivo") {
                            app.page = Page::Album(i);
                        }
                    }
                    "22-compilation" => {
                        if let Some(i) = album("Verão 2000") {
                            app.page = Page::Album(i);
                        }
                    }
                    _ => {}
                }
                app.invalidate_rows();
                // Espectro e cores fictícios para a foto.
                for (i, b) in app.spectrum.bars.iter_mut().enumerate() {
                    let x = i as f32 / 64.0;
                    *b = (0.85 - x * 0.55) * (0.65 + 0.35 * (i as f32 * 0.9).sin().abs());
                }
                app.accent = app.target_accent;
                app.last_lyric_line = Some(2);
                if *name == "07-equalizer" {
                    app.apply_preset("Rock");
                    app.popover = Some(Popover::Equalizer);
                }
                app.refresh_rows();
                if *name == "08-menu"
                    && let Some(&first) = app.rows.first()
                {
                    app.menu = Some(ContextMenu {
                        position: gpui::point(px(620.0), px(380.0)),
                        tracks: vec![first],
                        rows: vec![0],
                        origin: MenuOrigin::Library,
                        show_playlists: false,
                    });
                }
                if name.starts_with("09") || name.starts_with("10") || name.starts_with("11") {
                    app.refresh_rows();
                    app.selection.set([1, 2, 4]);
                }
                if *name == "10-multi-menu" {
                    app.open_row_menu(2, gpui::point(px(620.0), px(330.0)), cx);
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

    // Editor de regras com o menu de campo aberto (clique real no botão "Gênero").
    cx.update_window(window.into(), |view, window, cx| {
        let entity = view.downcast::<Aurora>().unwrap();
        entity.update(cx, |app, cx| {
            app.page = Page::Songs;
            app.selection.clear();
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
}

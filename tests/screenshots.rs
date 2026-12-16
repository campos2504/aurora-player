//! Capturas de tela sem janela (texto e Metal reais) para revisar o visual.
//! Só roda com `AURORA_SCREENSHOT_DIR` definido:
//! `AURORA_DATA_DIR=<dados> AURORA_SCREENSHOT_DIR=<saída> cargo test --test screenshots`

use std::path::PathBuf;
use std::sync::Arc;

use aurora_player::ui::{Aurora, ContextMenu, MenuOrigin, Page, Popover, bind_keys};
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
                app.page = *page;
                app.invalidate_rows();
                // Espectro e cores fictícios para a foto.
                for (i, b) in app.spectrum.bars.iter_mut().enumerate() {
                    let x = i as f32 / 64.0;
                    let _ = &x;
                    *b = (0.85 - x * 0.55) * (0.65 + 0.35 * (i as f32 * 0.9).sin().abs());
                }
                app.accent = app.target_accent;
                app.last_lyric_line = Some(2);
                if *name == "07-equalizer" {
                    app.apply_preset("Rock");
                    app.popover = Some(Popover::Equalizer);
                }
                if *name == "08-menu" {
                    app.refresh_rows();
                    let first = app.rows[0];
                    app.menu = Some(ContextMenu {
                        position: gpui::point(px(620.0), px(380.0)),
                        tracks: vec![first],
                        origin: MenuOrigin::Library,
                        show_playlists: false,
                    });
                }
                cx.notify();
            });
            let _ = window;
        })
        .unwrap();
        cx.run_until_parked();
        // Dá tempo para as capas carregarem do disco.
        std::thread::sleep(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        let image = cx.capture_screenshot(window.into()).unwrap();
        composite(&image).save(dir.join(format!("{name}.png"))).unwrap();
    }
}

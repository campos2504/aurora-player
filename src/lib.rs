//! Aurora — player de música universal para macOS, Windows e Linux, em Rust + GPUI.

#[cfg(target_os = "android")]
mod android;
pub mod assets;
pub mod audio;
pub mod cast;
pub mod clock;
pub mod dsp;
pub mod equalizer;
pub mod folders;
pub mod formats;
pub mod fsutil;
pub mod library;
pub mod library_source;
pub mod library_store;
pub mod loudness;
pub mod lyrics;
pub mod media;
pub mod online;
pub mod open_files;
pub mod output;
pub mod paths;
pub mod playback;
pub mod queue;
pub mod scrobble;
pub mod smart;
pub mod state;
pub mod tagedit;
pub mod thumbs;
pub mod timestretch;
pub mod ui;
pub mod watch;

use gpui::App;

#[cfg(not(target_os = "android"))]
fn init_logging() {
    struct Logger;
    impl log::Log for Logger {
        fn enabled(&self, m: &log::Metadata) -> bool {
            m.level() <= log::Level::Info && !m.target().starts_with("symphonia")
        }
        fn log(&self, r: &log::Record) {
            if self.enabled(r.metadata()) {
                eprintln!("[{}] {}: {}", r.level(), r.target(), r.args());
            }
        }
        fn flush(&self) {}
    }
    static LOGGER: Logger = Logger;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Abre o app e entra no laço de eventos (não retorna até o app fechar).
#[cfg(not(target_os = "android"))]
pub fn run() {
    init_logging();
    let app = gpui_platform::application().with_assets(assets::Assets);
    // Antes do `run`: ao abrir o app por um arquivo, o macOS o entrega antes de a janela existir.
    app.on_open_urls(open_files::push_urls);
    app.run(start);
}

/// Atalhos + janela principal; compartilhado entre o desktop e o host mobile (`android/`).
pub fn start(cx: &mut App) {
    ui::bind_keys(cx);
    // Depois dos atalhos: os itens do menu copiam as teclas já registradas.
    #[cfg(target_os = "macos")]
    ui::menus::init(cx);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    ui::open_window(cx);
}

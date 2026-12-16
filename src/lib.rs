//! Aurora — player de música universal para macOS, Windows e Linux, em Rust + GPUI.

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
pub mod library_store;
pub mod loudness;
pub mod lyrics;
pub mod media;
pub mod online;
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
pub fn run() {
    init_logging();
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        ui::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        ui::open_window(cx);
    });
}

//! Spike: entrada Android do Aurora. O `android-activity` exporta `ANativeActivity_onCreate`
//! e chama `android_main` numa thread nativa; o gpui-mobile fornece a `Platform` do gpui.

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui::{App, Application};
    use gpui_mobile::android::jni;

    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_filter(android_logger::FilterBuilder::new().parse("info,symphonia=warn,wgpu=warn,naga=warn").build())
            .with_tag("aurora"),
    );
    jni::install_panic_hook();

    // `dirs` não conhece o Android: dados no diretório interno do app e música na pasta
    // externa específica do app (`/sdcard/Android/data/<pacote>/files/Music`, sem permissão).
    // SAFETY: ainda não há outras threads lendo o ambiente.
    unsafe {
        if let Some(dir) = app.internal_data_path() {
            std::env::set_var("AURORA_DATA_DIR", dir);
        }
        if let Some(dir) = app.external_data_path() {
            let music = dir.join("Music");
            let _ = std::fs::create_dir_all(&music);
            std::env::set_var("AURORA_MUSIC_DIR", music);
        }
        // Sem Secret Service/Keystore no spike: segredos em arquivo.
        std::env::set_var("AURORA_SECRETS", "file");
    }
    log::info!(
        "android_main: dados em {:?}, música em {:?}",
        std::env::var("AURORA_DATA_DIR"),
        std::env::var("AURORA_MUSIC_DIR")
    );

    // Tela de toque e áreas seguras (barra de status, barra de gestos, recorte), lidas a cada
    // quadro: mudam ao girar a tela.
    aurora_player::ui::responsive::set_host(aurora_player::ui::responsive::Host {
        touch: true,
        safe_area: || {
            let insets = jni::platform().and_then(|p| p.primary_window()).map(|w| w.safe_area_insets_logical());
            insets.map_or_else(Default::default, |i| aurora_player::ui::responsive::Insets {
                top: i.top,
                bottom: i.bottom,
                left: i.left,
                right: i.right,
            })
        },
    });

    jni::init_platform(&app);
    let Some(shared) = jni::shared_platform() else {
        log::error!("android_main: shared_platform() indisponível");
        return;
    };
    Application::with_platform(shared.into_rc()).with_assets(aurora_player::assets::Assets).run(|cx: &mut App| {
        let fonts = [
            &include_bytes!("../fonts/Inter-Regular.ttf")[..],
            include_bytes!("../fonts/Inter-Medium.ttf"),
            include_bytes!("../fonts/Inter-SemiBold.ttf"),
            include_bytes!("../fonts/Inter-Bold.ttf"),
            include_bytes!("../fonts/Inter-ExtraBold.ttf"),
        ];
        if let Err(err) = cx.text_system().add_fonts(fonts.map(std::borrow::Cow::Borrowed).to_vec()) {
            log::warn!("não foi possível carregar a Inter: {err:#}");
        }
        aurora_player::start(cx)
    });
    log::info!("android_main: Application.run retornou");
    // A Activity foi destruída (ex.: app removido dos recentes). O gpui-mobile não reinicia
    // no mesmo processo (estado global já usado) e o serviço de mídia não deve sobreviver ao
    // motor: encerra o processo, e a próxima abertura começa do zero.
    std::process::exit(0);
}

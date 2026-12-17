//! Entrada Android do Aurora: a `AuroraActivity` (Java) é uma Activity comum com uma
//! `SurfaceView`, e o gpui roda pela entrada "host-driven" do gpui-mobile
//! (`gpui_mobile::android::host`): uma thread `gpui-main` do processo, criada uma vez, dona da
//! `Platform`, do `App` e da janela. A Activity só empresta a superfície e repassa toque,
//! teclas, teclado virtual e áreas seguras.
//!
//! Assim o app Rust (biblioteca, fila, motor de áudio, MediaSession) sobrevive à destruição da
//! Activity: tirar o app dos recentes com música tocando não para nada, e abrir de novo só
//! entrega uma superfície nova à mesma janela. O processo termina quando o Java decide (sem
//! Activity e sem reprodução, ver `AuroraMedia.quitProcess`), depois de `nativeQuit` salvar o
//! estado.

#[cfg(target_os = "android")]
mod host {
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::time::Duration;

    use futures::channel::oneshot;
    use gpui::App;
    use gpui_mobile::android::{host, jni as gm};
    use jni::objects::{JFloatArray, JObject, JString};
    use jni::sys::{jboolean, jfloat, jint, jlong};
    use jni::{EnvUnowned, errors::LogErrorAndDefault};

    static STARTED: OnceLock<()> = OnceLock::new();
    /// O app gpui foi montado (a primeira superfície chegou e `start` rodou).
    static READY: AtomicBool = AtomicBool::new(false);
    /// Pedido de encerramento vindo do Java, atendido na thread `gpui-main`; o canal enviado
    /// avisa quando o estado foi salvo.
    static QUIT: Mutex<Option<oneshot::Sender<mpsc::Sender<()>>>> = Mutex::new(None);

    /// Áreas seguras da superfície em px físicos (esq., topo, dir., base) e a densidade.
    static INSETS: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
    static DENSITY: AtomicU32 = AtomicU32::new(0);

    fn safe_area() -> aurora_player::ui::responsive::Insets {
        let scale = f32::from_bits(DENSITY.load(Ordering::Relaxed)).max(1.0);
        let px = |i: usize| INSETS[i].load(Ordering::Relaxed) as f32 / scale;
        aurora_player::ui::responsive::Insets { left: px(0), top: px(1), right: px(2), bottom: px(3) }
    }

    fn launch(cx: &mut App) {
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
        aurora_player::start(cx);

        // Encerramento pedido pelo Java: roda como tarefa solta da thread principal, fora de
        // qualquer `update`, para o `quit` do gpui conseguir executar os `on_app_quit`
        // (salvar estado e caches). Quem mata o processo é o Java, depois de tirar o serviço.
        let (tx, rx) = oneshot::channel::<mpsc::Sender<()>>();
        *QUIT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        cx.foreground_executor()
            .spawn(async move {
                if let Ok(done) = rx.await {
                    log::info!("encerrando o app: salvando o estado");
                    if let Some(platform) = gm::platform() {
                        platform.quit();
                    }
                    let _ = done.send(());
                }
            })
            .detach();

        READY.store(true, Ordering::Release);
        log::info!("app montado");
    }

    /// Primeira Activity do processo: logs, ambiente, `ndk-context` e a thread do gpui.
    /// Nas seguintes é só o registro da Activity nova.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeCreate<'local>(
        mut env: EnvUnowned<'local>,
        _class: JObject<'local>,
        activity: JObject<'local>,
        files_dir: JString<'local>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            if STARTED.get().is_none() {
                android_logger::init_once(
                    android_logger::Config::default()
                        .with_max_level(log::LevelFilter::Info)
                        .with_filter(
                            android_logger::FilterBuilder::new()
                                .parse("info,symphonia=warn,wgpu=warn,naga=warn")
                                .build(),
                        )
                        .with_tag("aurora"),
                );
                gm::install_panic_hook();

                let files_dir = gm::get_string(env, &files_dir);
                // `dirs` não conhece o Android: dados no diretório interno do app. Sem Secret
                // Service/Keystore: segredos em arquivo.
                // SAFETY: a thread do gpui (e tudo que lê o ambiente) ainda não existe.
                unsafe {
                    std::env::set_var("AURORA_DATA_DIR", &files_dir);
                    std::env::set_var("AURORA_SECRETS", "file");
                }
                log::info!("dados em {files_dir}");

                // Sem o android-activity, ninguém registra a JavaVM e o contexto no
                // `ndk-context` (cpal/AAudio e as pontes do Aurora leem dele): usa o
                // `Application`, que vive o processo todo.
                let app = env
                    .call_method(&activity, jni::jni_str!("getApplicationContext"), jni::jni_sig!("()Landroid/content/Context;"), &[])?
                    .l()?;
                let app = env.new_global_ref(app)?.into_raw();
                let vm = env.get_java_vm()?.get_raw();
                // SAFETY: a JavaVM e a referência global valem até o fim do processo.
                unsafe { ndk_context::initialize_android_context(vm.cast(), app.cast()) };

                aurora_player::ui::responsive::set_host(aurora_player::ui::responsive::Host {
                    touch: true,
                    safe_area,
                });
                let _ = STARTED.set(());
                if let Err(e) = gm::set_host_activity(env, &activity) {
                    log::error!("set_host_activity: {e}");
                }
                host::start_with_assets(aurora_player::assets::Assets, launch);
            } else {
                log::info!("Activity recriada: o app continua");
                if let Err(e) = gm::set_host_activity(env, &activity) {
                    log::error!("set_host_activity: {e}");
                }
            }
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeSurfaceChanged<'local>(
        mut env: EnvUnowned<'local>,
        _class: JObject<'local>,
        surface: JObject<'local>,
        density: jfloat,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            DENSITY.store(density.to_bits(), Ordering::Relaxed);
            // SAFETY: `surface` é um android.view.Surface válido durante a chamada; o
            // NativeWindow guarda a própria referência.
            match unsafe { ndk::native_window::NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) } {
                Some(window) => host::surface_created(window, density),
                None => log::error!("superfície sem ANativeWindow"),
            }
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeSurfaceDestroyed(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
    ) {
        host::surface_destroyed();
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeResumed(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
        resumed: jboolean,
    ) {
        if resumed { host::resumed() } else { host::paused() }
    }

    /// `points`: id, x, y de cada ponteiro (px físicos), na ordem dos índices do MotionEvent.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeTouch<'local>(
        mut env: EnvUnowned<'local>,
        _class: JObject<'local>,
        action: jint,
        action_index: jint,
        points: JFloatArray<'local>,
    ) -> jboolean {
        env.with_env(|env| -> jni::errors::Result<bool> {
            let len = points.len(env)?;
            let mut buf = vec![0.0f32; len];
            points.get_region(env, 0, &mut buf)?;
            let pointers: Vec<host::Pointer> = buf
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| host::Pointer { id: p[0] as i32, x: p[1], y: p[2] })
                .collect();
            Ok(host::motion_event(action as u32, action_index.max(0) as usize, &pointers))
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeKey(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
        key_code: jint,
        action: jint,
        meta_state: jint,
    ) {
        host::key(key_code, action, meta_state);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraInput_nativeIme<'local>(
        mut env: EnvUnowned<'local>,
        _class: JObject<'local>,
        session: jlong,
        kind: jint,
        text: JString<'local>,
        start: jint,
        end: jint,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let text = gm::get_string(env, &text);
            host::ime_event(session as u64, kind, text, start.max(0) as usize, end.max(0) as usize);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeA11yClients(
        env: *mut jni::sys::JNIEnv,
        class: jni::sys::jclass,
        connected: jboolean,
    ) {
        // Mesmo tratamento do `GpuiInputActivity` (liga/desliga a árvore de acessibilidade).
        // SAFETY: repassa a chamada JNI como veio.
        unsafe {
            gm::Java_dev_gpui_mobile_GpuiInputActivity_nativeA11yClients(env.cast(), class.cast(), u8::from(connected))
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeInsets(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
        left: jint,
        top: jint,
        right: jint,
        bottom: jint,
    ) {
        for (slot, v) in INSETS.iter().zip([left, top, right, bottom]) {
            slot.store(v.max(0), Ordering::Relaxed);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraActivity_nativeIsReady(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
    ) -> jboolean {
        READY.load(Ordering::Acquire)
    }

    /// Encerra o app gpui (os `on_app_quit` salvam estado e caches) e espera terminar, por no
    /// máximo 1,5 s (chamado da thread principal do Android). O processo continua: o Java
    /// derruba o serviço e então o mata.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_aurora_player_AuroraMedia_nativeQuit(
        _env: *mut jni::sys::JNIEnv,
        _class: jni::sys::jclass,
    ) {
        let Some(tx) = QUIT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let (done, saved) = mpsc::channel();
        if tx.send(done).is_ok() && saved.recv_timeout(Duration::from_millis(1500)).is_err() {
            log::warn!("encerramento: o app não confirmou a tempo");
        }
    }
}

/// O `android-activity` (dependência do gpui-mobile) referencia este símbolo; a
/// `AuroraActivity` não é uma NativeActivity, então ele nunca é chamado.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(_app: android_activity::AndroidApp) {
    log::error!("android_main: a AuroraActivity usa a entrada host-driven do gpui-mobile");
}

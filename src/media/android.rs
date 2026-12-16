//! Android: MediaSession (media3) num serviço em primeiro plano, implementado em Java
//! (`android/gradle/app/src/main/java/dev/aurora/player/`). O motor de áudio continua aqui,
//! no mesmo processo; o serviço só mantém o processo vivo e publica a sessão (notificação,
//! tela de bloqueio, fones Bluetooth) e cuida do foco de áudio.
//!
//! Ponte JNI:
//! - Rust → Java: chamadas estáticas em `AuroraMedia`, feitas numa thread própria (a UI nunca
//!   espera a JVM); o Java repassa tudo para a thread principal do Android.
//! - Java → Rust: `AuroraMedia.nativeCommand(int, long)` empurra o comando num canal que
//!   `poll` esvazia a cada tick da UI.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use jni::objects::{Global, JClass, JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

use super::MediaCommand;

const BRIDGE_CLASS: &str = "dev.aurora.player.AuroraMedia";

// Mesmos códigos de `AuroraMedia.java`.
const STATE_STOPPED: i32 = 0;
const STATE_PLAYING: i32 = 1;
const STATE_PAUSED: i32 = 2;

const CMD_PLAY: i32 = 0;
const CMD_PAUSE: i32 = 1;
const CMD_TOGGLE: i32 = 2;
const CMD_NEXT: i32 = 3;
const CMD_PREVIOUS: i32 = 4;
const CMD_STOP: i32 = 5;
const CMD_SEEK_TO: i32 = 6;
const CMD_DUCK: i32 = 7;

/// Destino dos comandos vindos do Java (há no máximo um `SystemMedia` vivo).
static COMMANDS: Mutex<Option<Sender<MediaCommand>>> = Mutex::new(None);

enum Update {
    Metadata { title: String, artist: String, album: String, cover: Option<String>, duration_ms: i64 },
    Playback { state: i32, position_ms: i64 },
}

pub struct SystemMedia {
    commands: Receiver<MediaCommand>,
    updates: Sender<Update>,
}

impl SystemMedia {
    pub fn new(_hwnd: Option<*mut c_void>) -> Option<Self> {
        if ndk_context::android_context().vm().is_null() {
            log::warn!("controles de mídia indisponíveis: sem JavaVM");
            return None;
        }
        let (cmd_tx, commands) = channel();
        *COMMANDS.lock().ok()? = Some(cmd_tx);
        let (updates, rx) = channel();
        let spawned = std::thread::Builder::new().name("aurora-media".into()).spawn(move || bridge_thread(rx));
        if let Err(err) = spawned {
            log::warn!("controles de mídia indisponíveis: {err}");
            return None;
        }
        Some(Self { commands, updates })
    }

    pub fn poll(&self) -> Vec<MediaCommand> {
        self.commands.try_iter().collect()
    }

    pub fn set_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        cover: Option<&std::path::Path>,
        duration: Duration,
    ) {
        let _ = self.updates.send(Update::Metadata {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            cover: cover.map(|p| p.to_string_lossy().into_owned()),
            duration_ms: millis(duration),
        });
    }

    pub fn set_playback(&mut self, playing: Option<bool>, position: Duration) {
        let state = match playing {
            None => STATE_STOPPED,
            Some(true) => STATE_PLAYING,
            Some(false) => STATE_PAUSED,
        };
        let _ = self.updates.send(Update::Playback { state, position_ms: millis(position) });
    }
}

impl Drop for SystemMedia {
    fn drop(&mut self) {
        // Fechar o canal de atualizações encerra a thread da ponte, que libera a sessão.
        if let Ok(mut commands) = COMMANDS.lock() {
            *commands = None;
        }
    }
}

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Thread da ponte: conecta-se à JVM uma vez e repassa as atualizações para o Java.
fn bridge_thread(updates: Receiver<Update>) {
    let ctx = ndk_context::android_context();
    // SAFETY: o `android-activity` registra no `ndk-context` a JavaVM do processo, válida até o fim.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
    let class = vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        // SAFETY: referência global ao `Application`, mantida pelo `android-activity`.
        let app = unsafe { JObject::from_raw(env, ctx.context().cast()) };
        let class = load_bridge_class(env, &app)?;
        env.call_static_method(
            &class,
            jni_str!("init"),
            jni_sig!("(Landroid/content/Context;)V"),
            &[JValue::Object(&app)],
        )?;
        env.new_global_ref(class)
    });
    let class = match class {
        Ok(class) => class,
        Err(err) => {
            log::warn!("controles de mídia indisponíveis: {err}");
            return;
        }
    };
    log::info!("controles de mídia: sessão do Android pronta");
    for update in updates {
        if let Err(err) = vm.attach_current_thread(|env| apply(env, &class, update)) {
            log::warn!("controles de mídia: {err}");
        }
    }
    if let Err(err) = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        env.call_static_method(&class, jni_str!("release"), jni_sig!("()V"), &[])?;
        Ok(())
    }) {
        log::warn!("controles de mídia: {err}");
    }
}

/// Da thread nativa o `FindClass` só enxerga as classes do sistema: usa o class loader do app.
fn load_bridge_class<'local>(env: &mut Env<'local>, app: &JObject<'_>) -> jni::errors::Result<JClass<'local>> {
    let loader = env.call_method(app, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?.l()?;
    let name = env.new_string(BRIDGE_CLASS)?;
    let class = env
        .call_method(
            &loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&name)],
        )?
        .l()?;
    // SAFETY: `loadClass` devolve um `java.lang.Class`.
    Ok(unsafe { JClass::from_raw(env, class.into_raw()) })
}

fn apply(env: &mut Env<'_>, class: &Global<JClass<'static>>, update: Update) -> jni::errors::Result<()> {
    match update {
        Update::Metadata { title, artist, album, cover, duration_ms } => {
            let title = env.new_string(title)?;
            let artist = env.new_string(artist)?;
            let album = env.new_string(album)?;
            let cover = match cover {
                Some(path) => JObject::from(env.new_string(path)?),
                None => JObject::null(),
            };
            env.call_static_method(
                class,
                jni_str!("setMetadata"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V"),
                &[
                    JValue::Object(&title),
                    JValue::Object(&artist),
                    JValue::Object(&album),
                    JValue::Object(&cover),
                    JValue::Long(duration_ms),
                ],
            )?;
        }
        Update::Playback { state, position_ms } => {
            env.call_static_method(
                class,
                jni_str!("setPlayback"),
                jni_sig!("(IJ)V"),
                &[JValue::Int(state), JValue::Long(position_ms)],
            )?;
        }
    }
    Ok(())
}

/// Chamado pelo Java (thread principal do Android) para cada comando do sistema.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aurora_player_AuroraMedia_nativeCommand(
    _env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
    cmd: jni::sys::jint,
    arg: jni::sys::jlong,
) {
    let command = match cmd {
        CMD_PLAY => MediaCommand::Play,
        CMD_PAUSE => MediaCommand::Pause,
        CMD_TOGGLE => MediaCommand::Toggle,
        CMD_NEXT => MediaCommand::Next,
        CMD_PREVIOUS => MediaCommand::Previous,
        CMD_STOP => MediaCommand::Stop,
        CMD_SEEK_TO => MediaCommand::SetPosition(Duration::from_millis(arg.max(0) as u64)),
        CMD_DUCK => MediaCommand::Duck(arg != 0),
        _ => {
            log::warn!("controles de mídia: comando desconhecido {cmd}");
            return;
        }
    };
    if let Some(tx) = COMMANDS.lock().ok().as_ref().and_then(|c| c.as_ref()) {
        let _ = tx.send(command);
    }
}

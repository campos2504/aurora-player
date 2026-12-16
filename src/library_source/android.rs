//! Ponte JNI com `AuroraLibrary` (Java): permissão, consulta ao MediaStore, observador de
//! mudanças, descritores de arquivos por `content://` e capas que o sistema encontra.
//!
//! Rust → Java: chamadas estáticas síncronas, feitas da thread de quem precisa (varredura,
//! motor de áudio, interface — só as baratas). Java → Rust: `AuroraLibrary.nativeEvent`
//! incrementa contadores lidos pelo tick da interface.

use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use jni::objects::{Global, JByteArray, JClass, JString, JValue};
use jni::{Env, jni_sig, jni_str};

use super::Access;

const BRIDGE_CLASS: &str = "dev.aurora.player.AuroraLibrary";

// Mesmos códigos de `AuroraLibrary.java`.
const ACCESS_GRANTED: i32 = 0;
const ACCESS_NOT_ASKED: i32 = 1;
const ACCESS_DENIED: i32 = 2;
const EVENT_ACCESS: i32 = 0;
const EVENT_CHANGED: i32 = 1;

static CHANGES: AtomicU64 = AtomicU64::new(0);
static ACCESS_EVENTS: AtomicU64 = AtomicU64::new(0);
static CLASS: OnceLock<Option<Global<JClass<'static>>>> = OnceLock::new();

/// Chama `f` com a classe da ponte (carregada e iniciada na primeira vez).
fn with_bridge<T>(what: &str, f: impl FnOnce(&mut Env<'_>, &JClass<'_>) -> jni::errors::Result<T>) -> Option<T> {
    let vm = crate::android::vm()?;
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<Option<T>> {
        let class = CLASS.get_or_init(|| match load(env) {
            Ok(class) => Some(class),
            Err(err) => {
                log::warn!("biblioteca do aparelho indisponível: {err}");
                None
            }
        });
        match class {
            Some(class) => f(env, class).map(Some),
            None => Ok(None),
        }
    });
    result.unwrap_or_else(|err| {
        log::warn!("biblioteca do aparelho: {what}: {err}");
        None
    })
}

fn load(env: &mut Env<'_>) -> jni::errors::Result<Global<JClass<'static>>> {
    let class = crate::android::load_app_class(env, BRIDGE_CLASS)?;
    let app = crate::android::app_context(env);
    env.call_static_method(
        &class,
        jni_str!("init"),
        jni_sig!("(Landroid/content/Context;)V"),
        &[JValue::Object(&app)],
    )?;
    env.new_global_ref(class)
}

pub fn access() -> Access {
    let state = with_bridge("permissão", |env, class| {
        env.call_static_method(class, jni_str!("accessState"), jni_sig!("()I"), &[])?.i()
    });
    match state {
        Some(ACCESS_GRANTED) => Access::Granted,
        Some(ACCESS_NOT_ASKED) | None => Access::NotAsked,
        Some(ACCESS_DENIED) => Access::Denied,
        Some(_) => Access::Blocked,
    }
}

pub fn request_access() {
    with_bridge("pedir permissão", |env, class| {
        env.call_static_method(class, jni_str!("requestAccess"), jni_sig!("()V"), &[]).map(drop)
    });
}

pub fn open_app_settings() {
    with_bridge("abrir ajustes", |env, class| {
        env.call_static_method(class, jni_str!("openAppSettings"), jni_sig!("()V"), &[]).map(drop)
    });
}

/// Faixas do MediaStore no formato de `device::parse_rows` (`None` sem permissão).
pub fn query(all_audio: bool) -> Option<String> {
    with_bridge("consulta", |env, class| {
        let obj = env
            .call_static_method(
                class,
                jni_str!("query"),
                jni_sig!("(Z)Ljava/lang/String;"),
                &[JValue::Bool(all_audio.into())],
            )?
            .l()?;
        if obj.is_null() {
            return Ok(None);
        }
        let text = env.cast_local::<JString>(obj)?;
        text.try_to_string(env).map(Some)
    })
    .flatten()
}

/// Abre pelo caminho; se o armazenamento com escopo negar, pelo `content://` da faixa.
pub fn open_file(path: &Path) -> io::Result<File> {
    match File::open(path) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            let fd = with_bridge("abrir arquivo", |env, class| {
                let p = env.new_string(path.to_string_lossy())?;
                env.call_static_method(
                    class,
                    jni_str!("openFd"),
                    jni_sig!("(Ljava/lang/String;)I"),
                    &[JValue::Object(&p)],
                )?
                .i()
            });
            match fd {
                // SAFETY: `detachFd` passou a posse do descritor para cá.
                Some(fd) if fd >= 0 => Ok(unsafe { File::from_raw_fd(fd) }),
                _ => Err(err),
            }
        }
        other => other,
    }
}

/// Capa (JPEG) que o MediaStore encontra para a faixa.
pub fn artwork(path: &Path) -> Option<Vec<u8>> {
    with_bridge("capa", |env, class| {
        let p = env.new_string(path.to_string_lossy())?;
        let obj = env
            .call_static_method(class, jni_str!("artwork"), jni_sig!("(Ljava/lang/String;)[B"), &[JValue::Object(&p)])?
            .l()?;
        if obj.is_null() {
            return Ok(None);
        }
        let bytes = env.cast_local::<JByteArray>(obj)?;
        env.convert_byte_array(&bytes).map(Some)
    })
    .flatten()
}

pub fn change_count() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

pub fn access_events() -> u64 {
    ACCESS_EVENTS.load(Ordering::Relaxed)
}

/// Chamado pelo Java (thread principal do Android): a permissão ou o MediaStore mudou.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aurora_player_AuroraLibrary_nativeEvent(
    _env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
    event: jni::sys::jint,
) {
    match event {
        EVENT_ACCESS => ACCESS_EVENTS.fetch_add(1, Ordering::Relaxed),
        EVENT_CHANGED => CHANGES.fetch_add(1, Ordering::Relaxed),
        _ => 0,
    };
}

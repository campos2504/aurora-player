//! Android: o que as pontes JNI (`media::android`, `library_source::android`) compartilham.

use jni::objects::{JClass, JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

/// A JavaVM do processo (`None` se o host não registrou uma no `ndk-context`).
pub fn vm() -> Option<JavaVM> {
    let ctx = ndk_context::android_context();
    // SAFETY: o `android-activity` registra no `ndk-context` a JavaVM do processo, válida até o fim.
    (!ctx.vm().is_null()).then(|| unsafe { JavaVM::from_raw(ctx.vm().cast()) })
}

/// O `Application` do app (referência global mantida pelo `android-activity`).
pub fn app_context<'local>(env: &Env<'local>) -> JObject<'local> {
    // SAFETY: o ponteiro é uma referência global válida enquanto o processo vive.
    unsafe { JObject::from_raw(env, ndk_context::android_context().context().cast()) }
}

/// Carrega uma classe do app. Da thread nativa o `FindClass` só enxerga as classes do sistema:
/// usa o class loader do app.
pub fn load_app_class<'local>(env: &mut Env<'local>, name: &str) -> jni::errors::Result<JClass<'local>> {
    let app = app_context(env);
    let loader = env.call_method(&app, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?.l()?;
    let name = env.new_string(name)?;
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

/// "Voltar" sem nada para fechar no app: a Activity vai para o fundo (a música continua).
pub fn leave_app() {
    let Some(vm) = vm() else { return };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let class = load_app_class(env, "dev.aurora.player.AuroraActivity")?;
        env.call_static_method(&class, jni_str!("moveToBack"), jni_sig!("()V"), &[])?;
        Ok(())
    });
    if let Err(err) = result {
        log::warn!("não foi possível mandar o app para o fundo: {err}");
    }
}

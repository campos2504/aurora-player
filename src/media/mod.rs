//! Integração com o sistema operacional: teclas de mídia e "Tocando agora".
//!
//! Uma única API (`SystemMedia` + `MediaCommand`) com um backend por plataforma:
//! - desktop: souvlaki (MPRemoteCommandCenter no macOS, SMTC no Windows, MPRIS no Linux);
//! - Android: MediaSession (media3) num serviço em primeiro plano, via JNI;
//! - iOS: ainda sem controles (stub).

use std::time::Duration;

/// Comando vindo do sistema (teclas de mídia, notificação, tela de bloqueio, fone Bluetooth).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekBy(f64),
    SetPosition(Duration),
    SetVolume(f64),
    /// Abaixar (`true`) ou devolver o volume temporariamente: outro app fala por cima
    /// (navegação, notificação). Só o Android envia.
    Duck(bool),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod souvlaki;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use souvlaki::SystemMedia;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::SystemMedia;

#[cfg(target_os = "ios")]
pub use ios::SystemMedia;

#[cfg(target_os = "ios")]
mod ios {
    use std::ffi::c_void;
    use std::time::Duration;

    use super::MediaCommand;

    pub struct SystemMedia;

    impl SystemMedia {
        pub fn new(_hwnd: Option<*mut c_void>) -> Option<Self> {
            None
        }

        pub fn poll(&self) -> Vec<MediaCommand> {
            Vec::new()
        }

        pub fn set_metadata(&mut self, _: &str, _: &str, _: &str, _: Option<&std::path::Path>, _: Duration) {}

        pub fn set_playback(&mut self, _: Option<bool>, _: Duration) {}
    }
}

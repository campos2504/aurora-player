//! Android (spike): sem controles de mídia do sistema por enquanto.
//! O caminho real é uma MediaSession num serviço em primeiro plano (via JNI ou o
//! pacote `media_session` do gpui-mobile); aqui só mantemos a mesma API do `media.rs`.

use std::ffi::c_void;
use std::time::Duration;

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
}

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

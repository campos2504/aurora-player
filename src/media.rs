//! Integração com o sistema operacional: teclas de mídia e "Tocando agora"
//! (MPRemoteCommandCenter no macOS, SMTC no Windows, MPRIS no Linux).

use std::ffi::c_void;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};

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

pub struct SystemMedia {
    controls: MediaControls,
    rx: Receiver<MediaCommand>,
}

impl SystemMedia {
    pub fn new(hwnd: Option<*mut c_void>) -> Option<Self> {
        let config = PlatformConfig { display_name: "Aurora", dbus_name: "aurora_player", hwnd };
        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(err) => {
                log::warn!("controles de mídia indisponíveis: {err:?}");
                return None;
            }
        };
        let (tx, rx) = channel();
        let attached = controls.attach(move |event| {
            let cmd = match event {
                MediaControlEvent::Play => MediaCommand::Play,
                MediaControlEvent::Pause => MediaCommand::Pause,
                MediaControlEvent::Toggle => MediaCommand::Toggle,
                MediaControlEvent::Next => MediaCommand::Next,
                MediaControlEvent::Previous => MediaCommand::Previous,
                MediaControlEvent::Stop => MediaCommand::Stop,
                MediaControlEvent::Seek(dir) => MediaCommand::SeekBy(match dir {
                    souvlaki::SeekDirection::Forward => 10.0,
                    souvlaki::SeekDirection::Backward => -10.0,
                }),
                MediaControlEvent::SeekBy(dir, d) => MediaCommand::SeekBy(match dir {
                    souvlaki::SeekDirection::Forward => d.as_secs_f64(),
                    souvlaki::SeekDirection::Backward => -d.as_secs_f64(),
                }),
                MediaControlEvent::SetPosition(MediaPosition(p)) => MediaCommand::SetPosition(p),
                MediaControlEvent::SetVolume(v) => MediaCommand::SetVolume(v),
                _ => return,
            };
            let _ = tx.send(cmd);
        });
        if let Err(err) = attached {
            log::warn!("não foi possível registrar os controles de mídia: {err:?}");
            return None;
        }
        Some(Self { controls, rx })
    }

    pub fn poll(&self) -> Vec<MediaCommand> {
        self.rx.try_iter().collect()
    }

    pub fn set_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        cover: Option<&std::path::Path>,
        duration: Duration,
    ) {
        let cover_url = cover.map(|p| format!("file://{}", p.display()));
        let _ = self.controls.set_metadata(MediaMetadata {
            title: Some(title),
            artist: Some(artist),
            album: Some(album),
            cover_url: cover_url.as_deref(),
            duration: Some(duration),
        });
    }

    pub fn set_playback(&mut self, playing: Option<bool>, position: Duration) {
        let progress = Some(MediaPosition(position));
        let state = match playing {
            None => MediaPlayback::Stopped,
            Some(true) => MediaPlayback::Playing { progress },
            Some(false) => MediaPlayback::Paused { progress },
        };
        let _ = self.controls.set_playback(state);
    }
}

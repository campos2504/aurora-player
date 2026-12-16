//! Miniaturas das capas. Uma capa de 1200 px decodificada ocupa ~5,8 MB na memória;
//! as listas mostram capas de 40 px e a grade ~200 px, então guardamos cópias reduzidas
//! no cache em disco e a interface carrega só o tamanho necessário.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

use image::DynamicImage;

use crate::library::fnv1a;
use crate::paths;

/// Tamanhos gerados (lado maior, em pixels físicos).
pub const SMALL: u32 = 128;
pub const MEDIUM: u32 = 448;

/// Escolhe o tamanho de miniatura para uma capa exibida com `logical_px` (considera telas 2×).
/// `None` = usar o arquivo original (capas grandes, como na tela "Tocando agora").
pub fn tier_for(logical_px: f32) -> Option<u32> {
    if logical_px <= 64.0 {
        Some(SMALL)
    } else if logical_px <= 224.0 {
        Some(MEDIUM)
    } else {
        None
    }
}

fn thumbs_dir() -> PathBuf {
    let dir = paths::covers_dir().join("thumbs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn thumb_path(cover: &Path, tier: u32) -> PathBuf {
    let key = fnv1a(cover.to_string_lossy().as_bytes());
    thumbs_dir().join(format!("{key:016x}_{tier}.jpg"))
}

#[derive(Default)]
struct State {
    /// Miniaturas que sabemos existir no disco.
    ready: HashMap<(PathBuf, u32), PathBuf>,
    /// Já pedidas (ou que falharam): não pedir de novo nesta sessão.
    requested: HashSet<(PathBuf, u32)>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Muda sempre que uma miniatura nova fica pronta (a interface redesenha).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn worker() -> &'static Mutex<Sender<(PathBuf, u32)>> {
    static WORKER: OnceLock<Mutex<Sender<(PathBuf, u32)>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = channel::<(PathBuf, u32)>();
        let _ = std::thread::Builder::new().name("aurora-thumbs".into()).spawn(move || {
            while let Ok((cover, tier)) = rx.recv() {
                let target = thumb_path(&cover, tier);
                let ok = target.exists()
                    || image::open(&cover).ok().is_some_and(|img| write_thumb(&img, tier, &target));
                if ok && let Ok(mut s) = state().lock() {
                    s.ready.insert((cover, tier), target);
                    GENERATION.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        Mutex::new(tx)
    })
}

fn write_thumb(img: &DynamicImage, tier: u32, target: &Path) -> bool {
    let small = if img.width().max(img.height()) > tier { img.thumbnail(tier, tier) } else { img.clone() };
    let mut bytes = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 86);
    small.to_rgb8().write_with_encoder(encoder).is_ok() && crate::fsutil::write_atomic(target, &bytes).is_ok()
}

/// Caminho a exibir para `cover` no tamanho pedido. Se a miniatura ainda não existe,
/// agenda a geração e devolve `None` (a interface mostra o placeholder por um instante).
pub fn source_for(cover: &Path, logical_px: f32) -> Option<PathBuf> {
    let Some(tier) = tier_for(logical_px) else { return Some(cover.to_path_buf()) };
    let key = (cover.to_path_buf(), tier);
    let mut s = state().lock().ok()?;
    if let Some(p) = s.ready.get(&key) {
        return Some(p.clone());
    }
    if s.requested.insert(key.clone()) {
        let target = thumb_path(cover, tier);
        if target.exists() {
            s.ready.insert(key, target.clone());
            return Some(target);
        }
        drop(s);
        if let Ok(tx) = worker().lock() {
            let _ = tx.send(key);
        }
    }
    None
}

/// Gera as miniaturas a partir de uma imagem já decodificada (usado na varredura,
/// que decodifica a capa de qualquer jeito para calcular a cor).
pub fn generate_from(img: &DynamicImage, cover: &Path) {
    for tier in [SMALL, MEDIUM] {
        let target = thumb_path(cover, tier);
        if !target.exists() {
            write_thumb(img, tier, &target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_display_size() {
        assert_eq!(tier_for(40.0), Some(SMALL));
        assert_eq!(tier_for(180.0), Some(MEDIUM));
        assert_eq!(tier_for(380.0), None);
    }

    #[test]
    fn thumbnail_is_small() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1200, 1200, image::Rgb([200, 30, 90])));
        let target = std::env::temp_dir().join(format!("aurora-thumb-{}.jpg", std::process::id()));
        assert!(write_thumb(&img, SMALL, &target));
        let back = image::open(&target).unwrap();
        assert_eq!((back.width(), back.height()), (SMALL, SMALL));
    }
}

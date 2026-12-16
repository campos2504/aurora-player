//! Cache de imagens com limite (LRU) para as capas. Sem ele o GPUI guarda para sempre
//! cada imagem carregada; rolar uma biblioteca grande consumiria gigabytes.
//! Baseado no exemplo `image_gallery` do GPUI.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyImageCache, App, AppContext as _, Context, ElementId, Entity, ImageCache, ImageCacheError, ImageCacheItem,
    ImageCacheProvider, RenderImage, Resource, Window, hash,
};

pub struct LruImageCache {
    max_items: usize,
    /// Mais recente primeiro.
    usages: Vec<u64>,
    cache: HashMap<u64, ImageCacheItem>,
}

impl LruImageCache {
    fn new(max_items: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for (_, item) in std::mem::take(&mut this.cache) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        Self { max_items, usages: Vec::with_capacity(max_items), cache: HashMap::with_capacity(max_items) }
    }
}

impl ImageCache for LruImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = hash(resource);
        if let Some(item) = self.cache.get_mut(&key) {
            if let Some(ix) = self.usages.iter().position(|k| *k == key) {
                self.usages.remove(ix);
            }
            self.usages.insert(0, key);
            return item.use_image(window);
        }
        while self.usages.len() >= self.max_items {
            let Some(oldest) = self.usages.pop() else { break };
            if let Some(item) = self.cache.remove(&oldest)
                && let Some(Ok(image)) = item.get()
            {
                cx.drop_image(image, Some(window));
            }
        }
        let item = ImageCacheItem::new(resource, cx);
        let result = item.use_image(window);
        self.cache.insert(key, item);
        self.usages.insert(0, key);
        result
    }
}

pub struct LruProvider {
    id: ElementId,
    max_items: usize,
}

/// Provedor para `gpui::image_cache(...)`: um cache por `id`, mantido entre quadros.
pub fn lru_images(id: impl Into<ElementId>, max_items: usize) -> LruProvider {
    LruProvider { id: id.into(), max_items }
}

impl ImageCacheProvider for LruProvider {
    fn provide(&mut self, window: &mut Window, cx: &mut App) -> AnyImageCache {
        let max_items = self.max_items;
        window
            .with_global_id(self.id.clone(), |global_id, window| {
                window.with_element_state::<Entity<LruImageCache>, _>(global_id, |cache, _| {
                    let cache = cache.unwrap_or_else(|| cx.new(|cx| LruImageCache::new(max_items, cx)));
                    (cache.clone(), cache)
                })
            })
            .into()
    }
}

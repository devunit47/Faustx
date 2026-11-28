use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use faustx_core::icon_cache;
use gpui_kit::{
    App, Asset, Corners, Global, Image, ImageFormat, ObjectFit, RenderImage, Styled, canvas,
};

const MAX_ICONS: usize = 128;
const RETRY_DELAY: Duration = Duration::from_secs(60);
type IconSource = (PathBuf, String);

struct CurrencyIcon;

impl Asset for CurrencyIcon {
    type Source = IconSource;
    type Output = Result<Arc<RenderImage>, Instant>;

    fn load(
        (directory, url): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            icon_cache::load(&directory, &url)
                .and_then(|bytes| {
                    Image::from_bytes(ImageFormat::Png, bytes)
                        .to_image_data(renderer)
                        .ok()
                })
                .ok_or_else(Instant::now)
        }
    }
}

#[derive(Default)]
struct CurrencyIconCache {
    sources: VecDeque<IconSource>,
    // The most recent entries belong to the current draw. Keep them through
    // presentation even if a large batch of new icons is requested at once.
    used_in_draw: usize,
}

impl Global for CurrencyIconCache {}

impl CurrencyIconCache {
    fn touch(&mut self, source: &IconSource) -> bool {
        let position = self.sources.iter().position(|key| key == source);
        let already_used =
            position.is_some_and(|index| index >= self.sources.len() - self.used_in_draw);
        if !already_used {
            if self.used_in_draw == MAX_ICONS {
                return false;
            }
            self.used_in_draw += 1;
        }
        let source = position
            .and_then(|index| self.sources.remove(index))
            .unwrap_or_else(|| source.clone());
        self.sources.push_back(source);
        true
    }

    fn finish_draw(&mut self) -> impl Iterator<Item = IconSource> + '_ {
        self.used_in_draw = 0;
        self.sources
            .drain(..self.sources.len().saturating_sub(MAX_ICONS))
    }
}

fn evict_after_draw(cx: &mut App) {
    let evicted: Vec<_> = cx.global_mut::<CurrencyIconCache>().finish_draw().collect();
    let mut atlas_changed = false;
    for source in evicted {
        let result = cx.fetch_asset::<CurrencyIcon>(&source);
        cx.remove_asset::<CurrencyIcon>(&source);
        if let Some(Ok(image)) = result {
            cx.drop_image(image, None);
            atlas_changed = true;
        }
    }
    if atlas_changed {
        // Cached scenes may still contain sprite tiles from a previous draw.
        cx.refresh_windows();
    }
}

pub(super) fn image(directory: &Path, url: String) -> impl gpui_kit::IntoElement {
    let source = (directory.to_path_buf(), url);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            // A long watchlist can lay out offscreen rows. Only load icons that
            // intersect the viewport or scroll container during painting.
            if !window.content_mask().bounds.intersects(&bounds) {
                return;
            }
            let cache = cx.default_global::<CurrencyIconCache>();
            let first = cache.used_in_draw == 0;
            if !cache.touch(&source) {
                return;
            }
            if first {
                cx.defer(evict_after_draw);
            }
            match window.use_asset::<CurrencyIcon>(&source, cx) {
                Some(Ok(image)) => {
                    let image_bounds = ObjectFit::Contain.get_bounds(bounds, image.size(0));
                    drop(window.paint_image(
                        bounds,
                        image_bounds,
                        Corners::default(),
                        image,
                        0,
                        false,
                    ));
                }
                Some(Err(failed_at)) if failed_at.elapsed() >= RETRY_DELAY => {
                    cx.remove_asset::<CurrencyIcon>(&source);
                    drop(window.use_asset::<CurrencyIcon>(&source, cx));
                }
                _ => {}
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(index: usize) -> IconSource {
        (PathBuf::from("cache"), format!("/image/{index}.png"))
    }

    #[test]
    fn keeps_recent_icons_and_evicts_old_icons_after_drawing() {
        let mut cache = CurrencyIconCache::default();
        for index in 0..MAX_ICONS {
            assert!(cache.touch(&source(index)));
        }
        assert!(!cache.touch(&source(MAX_ICONS)));
        assert!(cache.touch(&source(0)));
        assert_eq!(cache.finish_draw().count(), 0);

        assert!(cache.touch(&source(MAX_ICONS)));
        assert_eq!(cache.finish_draw().collect::<Vec<_>>(), [source(1)]);
        assert_eq!(cache.sources.len(), MAX_ICONS);
        assert!(cache.sources.contains(&source(0)));
        assert!(cache.sources.contains(&source(MAX_ICONS)));
    }
}

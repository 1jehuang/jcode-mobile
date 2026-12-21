//! A Mermaid fence remains ordinary, scrollable source until a complete
//! diagram is ready. Never run Form during transcript measurement or paint.
mod raster;
#[cfg(test)]
mod tests;

use super::literal_code;
use crate::{app::MobileApp, theme::Theme};
use gpui::{
    App, Entity, Global, RenderImage, RenderOnce, SharedString, Window, canvas, div, prelude::*,
};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

#[derive(IntoElement)]
pub(super) struct Diagram {
    pub language: SharedString,
    pub source: SharedString,
    pub theme: Theme,
    pub index: usize,
}

// Share work, successes and rejections across identical fences. A mounted
// occurrence keeps its own transform, even if the cache evicts its bitmap.
const RECENT: usize = 4;
#[derive(Clone, Hash, PartialEq)]
struct Request {
    source: SharedString,
    dark: bool,
}

impl Request {
    fn occurrence(&self, index: usize) -> u64 {
        let mut key = DefaultHasher::new();
        (index, self).hash(&mut key);
        key.finish()
    }
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<(Request, Entity<Picture>)>,
    worker: Arc<futures::lock::Mutex<()>>,
}
impl Global for Cache {}

struct Picture(Option<Arc<RenderImage>>);

impl Cache {
    fn lookup(&mut self, request: &Request) -> Option<Entity<Picture>> {
        let index = self.entries.iter().position(|(key, _)| key == request)?;
        let entry = self.entries.remove(index)?;
        let picture = entry.1.clone();
        self.entries.push_front(entry);
        Some(picture)
    }

    fn request(request: Request, cx: &mut App) -> Entity<Picture> {
        let cache = cx.default_global::<Self>();
        if let Some(picture) = cache.lookup(&request) {
            return picture;
        }
        let worker = cache.worker.clone();
        let input = request.clone();
        let picture = cx.new(|cx| {
            cx.on_release(|picture: &mut Picture, cx| {
                if let Some(image) = picture.0.take() {
                    cx.drop_image(image, None);
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                // Only one evaluator arena and raster scratch buffer at a time.
                // A scrolled-away, evicted request can be skipped altogether.
                let _permit = worker.lock().await;
                if this.upgrade().is_none() {
                    return;
                }
                let image = cx
                    .background_spawn(async move {
                        let svg = form_mermaid::render(&input.source)?;
                        raster::raster(&svg, input.dark).map(Arc::new)
                    })
                    .await;
                let _ = this.update(cx, |picture, cx| {
                    picture.0 = image;
                    cx.notify();
                });
            })
            .detach();
            Picture(None)
        });
        let cache = cx.default_global::<Self>();
        cache.entries.push_front((request, picture.clone()));
        cache.entries.truncate(RECENT);
        picture
    }
}

#[derive(Default)]
struct Mounted(Option<(Entity<Picture>, gpui::Subscription)>);

impl Mounted {
    fn bind(&mut self, picture: Entity<Picture>, cx: &mut gpui::Context<Self>) {
        let watch = cx.observe(&picture, |_, _, cx| cx.notify());
        self.0 = Some((picture, watch));
    }
}

impl RenderOnce for Diagram {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            language,
            source,
            theme,
            index,
        } = self;
        let request = Request {
            source: source.clone(),
            dark: theme.background.l < 0.5,
        };
        let id = request.occurrence(index);
        let slot = window.use_keyed_state(("markdown-mermaid", id), cx, |_, cx| {
            let mut mounted = Mounted::default();
            if let Some(picture) = cx.default_global::<Cache>().lookup(&request) {
                mounted.bind(picture, cx);
            }
            mounted
        });
        if let Some((picture, _)) = &slot.read(cx).0 {
            if let Some(bitmap) = &picture.read(cx).0 {
                return div()
                    .w_full()
                    .min_w_0()
                    .debug_selector(move || format!("mermaid-figure-{index}"))
                    .child(MobileApp::diagram_image(id, bitmap.clone(), source));
            }
            return literal_code(&language, &source, &theme, index);
        }
        // A cold chat can measure thousands of rows. Start work only from
        // the first visible paint, and never on an unfinished streamed fence.
        literal_code(&language, &source, &theme, index)
            .relative()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        if !bounds.intersects(&window.content_mask().bounds)
                            || slot.read(cx).0.is_some()
                        {
                            return;
                        }
                        let picture = Cache::request(request, cx);
                        slot.update(cx, |mounted, cx| {
                            mounted.bind(picture, cx);
                            cx.notify();
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

//! The transcript owns layout. A clipped native surface handles touches in
//! the body. Only the title bar opens a separate, full-screen reader.
use super::a11y::A11yExt as _;
use crate::theme::Theme;
use gpui::{App, RenderImage, RenderOnce, SharedString, Window, div, prelude::*, px};
use jcode_mobile_core::inline_html::{self, Document};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

mod document;
mod native;
mod surfaces;
pub(super) use surfaces::Host;

pub(super) fn install() {
    #[cfg(target_os = "ios")]
    native::install_draft();
    inline_html::set_available(native::available());
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_OPENS: std::cell::RefCell<Vec<serde_json::Value>> = const { std::cell::RefCell::new(Vec::new()) };
    pub(super) static TEST_BATCHES: std::cell::RefCell<Vec<serde_json::Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn available() -> bool {
    #[cfg(test)]
    if TEST_READER.get() {
        return true;
    }
    inline_html::available()
}

#[derive(IntoElement)]
pub(super) struct Card {
    pub tab: u64,
    pub entry: u64,
    pub host: Host,
    pub call: String,
    pub doc: Document,
    pub theme: Theme,
}

struct Preview {
    requested: bool,
    image: Option<Arc<RenderImage>>,
    payload: serde_json::Value,
    failed: bool,
}

impl Preview {
    fn await_snapshot(
        &mut self,
        result: futures::channel::oneshot::Receiver<Vec<u8>>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.requested = true;
        cx.spawn(async move |this, cx| {
            let image = match result.await {
                Ok(bytes) => {
                    cx.background_spawn(async move {
                        super::attachments::thumbnail(&bytes, 960).map(Arc::new)
                    })
                    .await
                }
                Err(_) => None,
            };
            let _ = this.update(cx, |s, cx| {
                // A successful fallback must not revive a failed live view.
                s.failed |= image.is_none();
                s.image = image;
                cx.notify();
            });
        })
        .detach();
    }
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let light = theme.background.l > 0.5;
        let live = native::live();
        let mut hash = DefaultHasher::new();
        (
            self.tab,
            self.entry,
            &self.call,
            &self.doc.title,
            &self.doc.html,
            light,
            live,
        )
            .hash(&mut hash);
        let id = hash.finish();
        let title: String = self
            .doc
            .title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect();
        let state =
            window.use_keyed_state(SharedString::from(format!("html-{id}")), cx, |_, cx| {
                cx.on_release(|item: &mut Preview, cx| {
                    if let Some(image) = item.image.take() {
                        cx.drop_image(image, None);
                    }
                })
                .detach();
                // Live cards and their full-screen readers use the same connected
                // document. Only legacy snapshot hosts get an offline source.
                let payload = serde_json::json!({
                    "title": title,
                    "web": live,
                    "document": document::render(&self.doc.html, light, live),
                });
                Preview {
                    requested: false,
                    image: None,
                    payload,
                    failed: false,
                }
            });
        let inline = live && !state.read(cx).failed;
        let picture = state.read(cx).image.clone();
        let label = if state.read(cx).failed {
            "Preview unavailable"
        } else {
            "Preparing preview…"
        };
        let paint = state.clone();
        let height = self.host.height(id, window.viewport_size().height.into());
        let head = self.call.clone();
        let body = self.call.clone();
        div()
            .id(("html-preview", id))
            .debug_selector(move || format!("html-preview-{}", self.call))
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(12.))
            .child(
                div()
                    .id(("html-open", id))
                    .debug_selector(move || format!("html-open-{head}"))
                    .cursor_pointer()
                    .a11y_button(format!("Open full screen: {title}"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if !native::show(&state.read(cx).payload.to_string()) {
                            state.update(cx, |s, cx| {
                                s.failed = true;
                                cx.notify();
                            });
                        }
                    })
                    .flex_none()
                    .h(surfaces::header())
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(8.))
                    .px(px(12.))
                    .child(
                        super::label(title, theme.text_strong, 13.)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        super::label("Open ↗", theme.text_secondary, 12.)
                            .flex_none()
                            .whitespace_nowrap(),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("html-body-{body}"))
                    .relative()
                    .flex_none()
                    .w_full()
                    .when(inline, |slot| slot.h(height))
                    .when(!inline, |slot| slot.aspect_ratio(390. / 300.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.raised)
                    .when_some(picture.clone(), |slot, bitmap| {
                        slot.child(
                            gpui::img(gpui::ImageSource::Render(bitmap))
                                .absolute()
                                .inset_0()
                                .size_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                    })
                    .when(picture.is_none(), |slot| {
                        slot.child(super::label(label, theme.text_muted, 12.))
                    })
                    .child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                if inline {
                                    self.host
                                        .place(self.tab, self.entry, id, paint, bounds, window);
                                    return;
                                }
                                // Never pass a live document to the passive snapshot API,
                                // even after a failed mount or during off-screen measurement.
                                if live
                                    || !bounds.intersects(&window.content_mask().bounds)
                                    || paint.read(cx).requested
                                {
                                    return;
                                }
                                paint.update(cx, |s, cx| {
                                    let Some(result) = native::snapshot(&s.payload.to_string())
                                    else {
                                        // A full native queue is transient. A completion
                                        // will repaint and let the next visible card try.
                                        return;
                                    };
                                    s.await_snapshot(result, cx);
                                });
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
    }
}

#[cfg(test)]
mod live_tests;

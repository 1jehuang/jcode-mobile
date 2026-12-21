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

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let light = theme.background.l > 0.5;
        let mut hash = DefaultHasher::new();
        (
            self.tab,
            self.entry,
            &self.call,
            &self.doc.title,
            &self.doc.html,
            light,
        )
            .hash(&mut hash);
        // A grant belongs to this version of this card, never the tool input,
        // transcript history or a different card. Change the mount key on toggle
        // so the native client cannot reuse a WebView under a different policy.
        let live = native::live();
        let access = live
            .then(|| window.use_keyed_state(("html-web-access", hash.finish()), cx, |_, _| false));
        let web = access.as_ref().is_some_and(|flag| *flag.read(cx));
        web.hash(&mut hash);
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
                let payload =
                    serde_json::json!({"title":title,"web":web,"document":document::render(&self.doc.html, light, web)});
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
        let web_call = self.call.clone();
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
                    .flex_none()
                    .h(surfaces::header())
                    .flex()
                    .items_center()
                    .w_full()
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
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(12.))
                            .pr(px(if live { 4. } else { 12. }))
                            .child(super::label(title, theme.text_strong, 13.).flex_1().min_w_0().truncate())
                            .child(super::label("Open ↗", theme.text_secondary, 12.).flex_none().whitespace_nowrap()),
                    )
                    .when_some(access, |header, access| {
                        header.child(
                            div()
                                .id(("html-web", id))
                                .debug_selector(move || format!("html-web-{web_call}"))
                                .a11y_button(if web {
                                    "Web access on. Reload this preview offline"
                                } else {
                                    "Web access off. Allow this preview to access the internet and reload"
                                })
                                .cursor_pointer()
                                .h_full()
                                .flex_none()
                                .flex()
                                .items_center()
                                .pl(px(4.))
                                .pr(px(10.))
                                .child(
                                    super::label(if web { "Web on" } else { "Web off" },
                                        if web { theme.background } else { theme.text_secondary }, 12.)
                                        .whitespace_nowrap()
                                        .rounded_full()
                                        .px(px(9.))
                                        .py(px(4.))
                                        .bg(if web { theme.accent } else { theme.raised }),
                                )
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    access.update(cx, |enabled, _| *enabled = !web);
                                    window.refresh();
                                }),
                        )
                    }),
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
                                    self.host.place(self.tab, id, paint, bounds, window);
                                    return;
                                }
                                // Legacy native builds only support offline snapshots.
                                // Do not run a browser for off-screen transcript measurement.
                                if web || !bounds.intersects(&window.content_mask().bounds)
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
                                    s.requested = true;
                                    cx.spawn(async move |this, cx| {
                                        let image = match result.await {
                                            Ok(bytes) => {
                                                cx.background_spawn(async move {
                                                    super::attachments::thumbnail(&bytes, 960)
                                                        .map(Arc::new)
                                                })
                                                .await
                                            }
                                            Err(_) => None,
                                        };
                                        let _ = this.update(cx, |s, cx| {
                                            s.image = image;
                                            cx.notify();
                                        });
                                    })
                                    .detach();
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

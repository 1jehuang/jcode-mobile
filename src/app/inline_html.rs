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

mod native;
mod surfaces;
pub(super) use surfaces::Host;

pub(super) fn install() {
    inline_html::set_available(native::available());
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static TEST_BATCHES: std::cell::RefCell<Vec<serde_json::Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn available() -> bool {
    #[cfg(test)]
    if TEST_READER.get() {
        return true;
    }
    inline_html::available()
}

// Untrusted source is an attribute value, never executable in the outer
// document. No same-origin, forms, popups, top navigation or native bridge.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

fn sandbox(source: &str, light: bool) -> String {
    let colors = if light {
        "color-scheme:light;--jc-bg:#f7f7f7;--jc-surface:#fff;--jc-text:#171717;--jc-muted:#666;--jc-border:#ddd;--jc-accent:#175ccd;--jc-link:#175ccd"
    } else {
        "color-scheme:dark;--jc-bg:#101010;--jc-surface:#191919;--jc-text:#fafafa;--jc-muted:#aaa;--jc-border:#383838;--jc-accent:#89b6ff;--jc-link:#89b6ff"
    };
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let escaped = escape(source);
    let measure = escape(include_str!("inline_html/measure.js"));
    let resize = include_str!("inline_html/resize.js");
    format!(
        r#"<!doctype html><html><head><meta charset=utf-8>
<meta http-equiv="Content-Security-Policy" content="{POLICY}">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<style>html,body,iframe{{margin:0;border:0;display:block;width:100%;height:100%}}iframe{{min-height:100%}}</style>
</head><body><iframe title="Interactive preview" sandbox="allow-scripts" referrerpolicy="no-referrer"
allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'; payment 'none'; autoplay 'none'"
srcdoc="&lt;!doctype html&gt;&lt;meta charset=utf-8&gt;&lt;meta name=referrer content=no-referrer&gt;
&lt;script&gt;for(const k of ['RTCPeerConnection','webkitRTCPeerConnection','WebTransport']){{try{{Object.defineProperty(window,k,{{value:undefined,configurable:false}})}}catch{{}}}}&lt;/script&gt;
&lt;script&gt;{measure}&lt;/script&gt;
&lt;style&gt;:where(html){{{colors};--jc-font:system-ui,sans-serif;--jc-mono:ui-monospace,monospace;background:var(--jc-bg);color:var(--jc-text);font:15px/1.45 var(--jc-font)}}:where(button,input,select,textarea){{font:inherit}}:where(img,video){{max-width:100%}}&lt;/style&gt;{escaped}"></iframe><script>{resize}</script></body></html>"#
    )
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
                    serde_json::json!({"title":title,"document":sandbox(&self.doc.html, light)});
                Preview {
                    requested: false,
                    image: None,
                    payload,
                    failed: false,
                }
            });
        let inline = native::live() && !state.read(cx).failed;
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
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::system::fs(13.))
                            .text_color(theme.text_strong)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_secondary)
                            .text_size(crate::system::fs(12.))
                            .child("Open ↗"),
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
                                    self.host.place(self.tab, id, paint, bounds, window);
                                    return;
                                }
                                // Legacy native builds only support offline snapshots.
                                // Do not run a browser for off-screen transcript measurement.
                                if !bounds.intersects(&window.content_mask().bounds)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn html_sandbox_keeps_the_document_out_of_host_markup() {
        let s = sandbox(
            r#""</iframe><button onclick="go()">A &amp; B</button>"#,
            true,
        );
        assert_eq!(s.matches("</iframe>").count(), 1);
        assert!(!s.contains("<button"));
        assert!(s.contains("&lt;button onclick=&quot;go()&quot;&gt;A &amp;amp; B"));
        assert!(s.contains("sandbox=\"allow-scripts\""));
        assert!(s.contains("connect-src 'none'"));
        assert!(s.contains("frame-src 'none'"));
        assert!(s.contains("form-action 'none'"));
        assert!(s.contains("RTCPeerConnection"));
        assert!(!s.contains("allow-same-origin"));
        assert!(!s.contains("allow-popups"));
        assert!(s.contains(":where(html)"));
        assert!(s.contains("--jc-bg:#f7f7f7"));
        assert!(sandbox("<p>ok</p>", false).contains("--jc-bg:#101010"));
    }
}

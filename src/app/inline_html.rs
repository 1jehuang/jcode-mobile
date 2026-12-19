//! The transcript owns the preview pixels, not a native overlay. Only the
//! expanded view accepts input. Both go through the same offline sandbox.
use super::a11y::A11yExt as _;
use crate::theme::Theme;
use gpui::{App, RenderImage, RenderOnce, SharedString, Window, div, prelude::*, px};
use jcode_mobile_core::inline_html::{self, Document};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

mod native;

pub(super) fn install() {
    inline_html::set_available(native::available());
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
    let escaped = source
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<!doctype html><html><head><meta charset=utf-8>
<meta http-equiv="Content-Security-Policy" content="{POLICY}">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<style>body,iframe{{margin:0;border:0;width:100%;height:100%;position:absolute;inset:0}}body{{overflow:hidden}}</style>
</head><body><iframe title="Interactive preview" sandbox="allow-scripts" referrerpolicy="no-referrer"
allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'; payment 'none'; autoplay 'none'"
srcdoc="&lt;!doctype html&gt;&lt;meta charset=utf-8&gt;&lt;meta name=referrer content=no-referrer&gt;
&lt;script&gt;for(const k of ['RTCPeerConnection','webkitRTCPeerConnection','WebTransport']){{try{{Object.defineProperty(window,k,{{value:undefined,configurable:false}})}}catch{{}}}}&lt;/script&gt;
&lt;style&gt;:where(html){{{colors};--jc-font:system-ui,sans-serif;--jc-mono:ui-monospace,monospace;background:var(--jc-bg);color:var(--jc-text);font:15px/1.45 var(--jc-font)}}:where(button,input,select,textarea){{font:inherit}}:where(img,video){{max-width:100%}}&lt;/style&gt;{escaped}"></iframe></body></html>"#
    )
}

#[derive(IntoElement)]
pub(super) struct Card {
    pub tab: u64,
    pub call: String,
    pub doc: Document,
    pub theme: Theme,
}

struct Preview {
    requested: bool,
    image: Option<Arc<RenderImage>>,
    payload: String,
    failed: bool,
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let light = theme.background.l > 0.5;
        let mut hash = DefaultHasher::new();
        (self.tab, &self.call, &self.doc.title, &self.doc.html, light).hash(&mut hash);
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
                    serde_json::json!({"title":title,"document":sandbox(&self.doc.html, light)})
                        .to_string();
                Preview {
                    requested: false,
                    image: None,
                    payload,
                    failed: false,
                }
            });
        let picture = state.read(cx).image.clone();
        let label = if state.read(cx).failed {
            "Preview unavailable"
        } else {
            "Tap to interact"
        };
        let paint = state.clone();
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
            .cursor_pointer()
            .a11y_button(format!("Open interactive preview: {title}"))
            .on_click(move |_, _, cx| {
                if !native::show(&state.read(cx).payload) {
                    state.update(cx, |s, cx| {
                        s.failed = true;
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(10.))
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
                    .relative()
                    .w_full()
                    .aspect_ratio(390. / 300.)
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
                                // Do not run a browser for off-screen transcript measurement.
                                if !bounds.intersects(&window.content_mask().bounds)
                                    || paint.read(cx).requested
                                {
                                    return;
                                }
                                paint.update(cx, |s, cx| {
                                    let Some(result) = native::snapshot(&s.payload) else {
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

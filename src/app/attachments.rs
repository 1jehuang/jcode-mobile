//! Draft media, photo thumbnails and video badges.
//!
//! Attachments belong to a tab, like its draft text: they are parked with it
//! and never follow the user into another conversation. A picker that returns
//! after a tab switch still delivers into the tab that opened it.
//!
//! Thumbnails are decoded off the main thread into small bitmaps. Rows keep a
//! fixed size while one is loading, so decoding never moves the transcript.
use crate::ink_border::InkBorder;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui::{AnyElement, Context, RenderImage, div, prelude::*, px};
use jcode_mobile_core::{LocalIntent, Request, SessionImage};

use super::a11y::A11yExt as _;
use super::{MobileApp, outline_button};
use crate::haptics::{self, Haptic};
use crate::media::{self, Event, Source};
use crate::theme::Theme;

/// Photos and videos share the four attachment slots.
pub(super) const MAX_ATTACHMENTS: usize = 4;
const THUMB_PX: u32 = 384;
const MAX_THUMBS: usize = 64;
const PROMPT_PHOTO: f32 = 96.;
const DRAFT_PHOTO: f32 = 56.;

#[derive(Default)]
pub(super) struct State {
    /// Attachments on the active tab's draft.
    pub(super) pending: Vec<SessionImage>,
    /// The camera / library choice is showing.
    pub(super) menu: bool,
    /// The inline viewfinder is open above the transcript.
    pub(super) camera: bool,
    /// Tab that opened the system picker.
    target: Option<u64>,
    thumbs: Thumbs,
    viewer: Option<Viewer>,
}

struct Viewer {
    token: Rc<()>,
    tab: u64,
    image: Thumb,
    zoom: f32,
}

/// Decoded thumbnails retain loading and failure separately, so broken media
/// never remains an unexplained empty rectangle.
#[derive(Clone)]
enum Thumb {
    Loading,
    Ready(Arc<RenderImage>),
    Unavailable,
}

#[derive(Clone, Default)]
struct Thumbs(Rc<RefCell<HashMap<u64, Thumb>>>);

/// A small BGRA bitmap for `bytes`, or `None` when they are not an image.
pub(super) fn thumbnail(bytes: &[u8], max: u32) -> Option<RenderImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    if decoded.width() == 0 || decoded.height() == 0 {
        return None;
    }
    let decoded = if decoded.width() > max || decoded.height() > max {
        decoded.thumbnail(max, max)
    } else {
        decoded
    };
    let mut pixels = decoded.into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// The server drops empty prompts from history, including their attachments.
pub(super) fn caption(items: &[SessionImage]) -> String {
    let count = items.len();
    match items.iter().filter(|item| item.is_video()).count() {
        0 if count == 1 => "Photo attached.".into(),
        0 => format!("{count} photos attached."),
        1 if count == 1 => "Video attached.".into(),
        videos if videos == count => format!("{count} videos attached."),
        _ => "Photos and videos attached.".into(),
    }
}

impl MobileApp {
    /// A picker for a parked tab must not block sends in the foreground tab.
    pub(super) fn attaching_media(&self) -> bool {
        self.attach.target == Some(self.active_tab)
    }

    pub(super) fn cancel_media_for_tab(&mut self, tab: u64) {
        if self.attach.target == Some(tab) {
            self.close_camera();
            self.attach.target = None;
        }
    }

    pub(super) fn install_media(&mut self, cx: &mut Context<Self>) {
        let mut rx = media::install();
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_media(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn on_media(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            #[cfg(target_os = "ios")]
            Event::ComposerPaste => {
                self.composer
                    .update(cx, |input, cx| input.paste_clipboard(cx));
            }
            #[cfg(target_os = "ios")]
            Event::ComposerSelectAll => {
                self.composer
                    .update(cx, |input, cx| input.select_all_text(cx));
            }
            Event::Attachment(item) => {
                let Some(tab) = self.attach.target else {
                    return;
                };
                self.add_attachment_to_tab(tab, item);
            }
            Event::Rejected(message) => {
                if self.attach.target.is_some() {
                    self.toast(message);
                }
            }
            Event::Done | Event::Cancelled => {
                self.attach.target = None;
                self.attach.camera = false;
            }
            Event::Unavailable => {
                self.attach.target = None;
                self.attach.camera = false;
                self.toast("Media unavailable. For camera access, check Settings.");
            }
        }
        cx.notify();
    }

    fn add_attachment_to_tab(&mut self, tab: u64, item: SessionImage) {
        if let Err(error) = item.validate_attachment() {
            self.toast(error);
            return;
        }
        let synced = self
            .tab_session(tab)
            .is_some_and(|session| self.session_is_local_chat(session));
        let pending = if tab == self.active_tab {
            Some(&mut self.attach.pending)
        } else {
            self.parked
                .iter_mut()
                .find(|p| p.id == tab)
                .map(|p| &mut p.attachments)
        };
        if let Some(pending) = pending
            && pending.len() < MAX_ATTACHMENTS
            && !pending.iter().any(|p| p.id == item.id)
        {
            pending.push(item);
            if synced
                && let Err(error) = jcode_mobile_core::mobile_sync::validate_message_images(pending)
            {
                pending.pop();
                self.toast(&error);
            }
        }
    }

    pub(super) fn paste_photo(&mut self, image: SessionImage, cx: &mut Context<Self>) {
        if self.attach.pending.len() >= MAX_ATTACHMENTS {
            self.toast("Up to 4 attachments per message");
        } else {
            // Clipboard reads are synchronous, unlike pickers. Never steal an
            // in-flight picker's target, which may belong to a parked tab.
            self.add_attachment_to_tab(self.active_tab, image);
        }
        cx.notify();
    }

    pub(super) fn toggle_attach_menu(&mut self, cx: &mut Context<Self>) {
        haptics::play(Haptic::Light);
        self.attach.menu = !self.attach.menu;
        cx.notify();
    }

    pub(super) fn pick_media(&mut self, source: Source, cx: &mut Context<Self>) {
        self.attach.menu = false;
        let room = MAX_ATTACHMENTS.saturating_sub(self.attach.pending.len());
        if room == 0 {
            self.toast("Up to 4 attachments per message");
        } else if self.attach.target.is_some() {
            self.toast("Still attaching previous selection…");
        } else {
            self.attach.target = Some(self.active_tab);
            if !media::pick(source, room) {
                self.attach.target = None;
                self.toast("Media picker unavailable here");
            }
        }
        cx.notify();
    }

    /// Straight to the camera, as a viewfinder sharing the screen with the
    /// chat. Falls back to the system camera where there is no inline one.
    pub(super) fn open_camera(&mut self, cx: &mut Context<Self>) {
        if self.attach.camera {
            return;
        }
        haptics::play(Haptic::Light);
        self.attach.menu = false;
        if self.attach.pending.len() >= MAX_ATTACHMENTS {
            self.toast("Up to 4 attachments per message");
        } else if self.attach.target.is_some() {
            self.toast("Still attaching previous selection…");
        } else if media::camera_open() {
            self.attach.target = Some(self.active_tab);
            self.attach.camera = true;
            // The keyboard would leave no room for both camera and chat.
            self.blur_on_render = true;
        } else {
            self.pick_media(Source::Camera, cx);
        }
        cx.notify();
    }

    pub(super) fn close_camera(&mut self) {
        if std::mem::take(&mut self.attach.camera) {
            self.attach.target = None;
            media::camera_close();
        }
    }

    /// Nothing is drawn over the chat, so the native viewfinder may show.
    pub(super) fn camera_unobstructed(&self) -> bool {
        self.screen == super::Screen::Chat
            && !self.drawer_open
            && self.drawer_t <= 0.
            && self.drawer_pull.is_none()
            && !self.model_picker
            && !self.dir_picker
            && self.tab_menu.is_none()
            && !self.git_info.open
            && !self.map.visible()
    }

    /// Off the chat screen the pane is not laid out, so nothing would move
    /// the native view away. Hide it until the chat returns.
    pub(super) fn park_camera_off_chat(&self) {
        if self.attach.camera && self.screen != super::Screen::Chat {
            media::camera_frame(0., 0., 0., 0.);
        }
    }

    /// Slot the native viewfinder is laid over. The transcript and composer
    /// keep the rest of the screen. `show` is false while an overlay covers
    /// the chat, since the native view would otherwise float above it.
    pub(super) fn render_camera_pane(
        &self,
        show: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if !self.attach.camera {
            return None;
        }
        let height = (self.content_width() * 0.85).clamp(160., 340.);
        Some(
            div()
                .id("camera-pane")
                .debug_selector(|| "camera-pane".into())
                .relative()
                .flex_none()
                .mx(px(12.))
                .mt(px(4.))
                .mb(px(6.))
                .h(px(height))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(gpui::black())
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::system::fs(12.))
                .text_color(gpui::white().opacity(0.6))
                .child("Camera")
                .child(
                    gpui::canvas(
                        move |b: gpui::Bounds<gpui::Pixels>, _, _| {
                            if show {
                                media::camera_frame(
                                    f32::from(b.origin.x),
                                    f32::from(b.origin.y),
                                    f32::from(b.size.width),
                                    f32::from(b.size.height),
                                );
                            } else {
                                media::camera_frame(0., 0., 0., 0.);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                // Only reachable where no native viewfinder covers the slot.
                .child(
                    div()
                        .id("camera-close")
                        .debug_selector(|| "camera-close".into())
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .size(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(crate::system::fs(18.))
                        .text_color(gpui::white())
                        .cursor_pointer()
                        .a11y_button("Close camera")
                        .child("×")
                        .on_click(cx.listener(|this, _, _, cx| {
                            haptics::play(Haptic::Light);
                            this.close_camera();
                            cx.notify();
                        })),
                ),
        )
    }

    pub(super) fn remove_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.attach.pending.len() {
            haptics::play(Haptic::Light);
            self.attach.pending.remove(index);
            cx.notify();
        }
    }

    /// Forget every photo, including decoded thumbnails (sign-out).
    pub(super) fn clear_attachments(&mut self) {
        self.close_camera();
        self.attach = State::default();
    }

    /// Adds the prompt locally and sends it, queued when a turn is running.
    pub(super) fn send_prompt(&mut self, text: String, images: Vec<SessionImage>) {
        #[cfg(any(test, all(target_os = "android", debug_assertions)))]
        {
            self.debug_share_probe.submitted_count += 1;
        }
        let queued = self.session.is_processing;
        self.session.apply_intent(if queued {
            LocalIntent::UserQueuedInterrupt(text.clone())
        } else {
            LocalIntent::UserSentMessage(text.clone())
        });
        self.session.attach_images_to_last_prompt(images.clone());
        self.sync_turn_keepalive();
        match (queued, images.is_empty()) {
            (false, true) => self.send(|id| Request::Message { id, content: text }),
            (false, false) => self.send(|id| Request::MessageWithImages {
                id,
                content: text,
                images,
            }),
            (true, true) => self.send(|id| Request::SoftInterrupt {
                id,
                content: text,
                urgent: false,
            }),
            (true, false) => self.send(|id| Request::SoftInterruptWithImages {
                id,
                content: text,
                images,
                urgent: false,
            }),
        }
    }

    fn thumb(&self, image: &SessionImage, cx: &mut Context<Self>) -> Thumb {
        if let Some(slot) = self.attach.thumbs.0.borrow().get(&image.id) {
            return slot.clone();
        }
        {
            let mut map = self.attach.thumbs.0.borrow_mut();
            if map.len() >= MAX_THUMBS {
                for (_, old) in map.drain() {
                    if let Thumb::Ready(old) = old {
                        cx.drop_image(old, None);
                    }
                }
            }
            map.insert(image.id, Thumb::Loading);
        }
        let (id, bytes, thumbs) = (image.id, image.bytes.clone(), self.attach.thumbs.clone());
        let decode = cx.background_spawn(async move { thumbnail(&bytes, THUMB_PX) });
        cx.spawn(async move |this, cx| {
            let decoded = decode
                .await
                .map(|image| Thumb::Ready(Arc::new(image)))
                .unwrap_or(Thumb::Unavailable);
            thumbs.0.borrow_mut().insert(id, decoded);
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        Thumb::Loading
    }

    fn photo(
        &self,
        image: &SessionImage,
        side: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if image.is_video() {
            let id = image.id;
            let format = match image.media_type.as_str() {
                "video/mp4" => "MP4",
                "video/quicktime" => "MOV",
                "video/webm" => "WebM",
                _ => "",
            };
            return div()
                .debug_selector(move || format!("video-{id}"))
                .size(px(side))
                .max_w_full()
                .flex_none()
                .rounded(px(8.))
                .ink_border(8., t.text_muted)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .text_size(crate::system::fs(11.))
                .text_color(t.text_strong)
                .child("Video")
                .child(super::label(format, t.text_muted, 10.))
                .into_any_element();
        }
        match self.thumb(image, cx) {
            Thumb::Ready(data) => gpui::img(gpui::ImageSource::Render(data))
                .size(px(side))
                .max_w_full()
                .flex_none()
                .rounded(px(8.))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            state => {
                let compact = side <= 64.;
                let text = match (state, compact) {
                    (Thumb::Unavailable, true) => "!",
                    (Thumb::Unavailable, false) => "Image unavailable",
                    (_, true) => "…",
                    (_, false) => "Loading image…",
                };
                div()
                    .debug_selector({
                        let id = image.id;
                        move || format!("image-placeholder-{id}")
                    })
                    .size(px(side))
                    .max_w_full()
                    .flex_none()
                    .rounded(px(8.))
                    .ink_border(8., t.text_muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(if compact { 2. } else { 6. }))
                    .text_size(crate::system::fs(if compact { 14. } else { 11. }))
                    .text_color(t.text_muted)
                    .child(text)
                    .into_any_element()
            }
        }
    }

    fn transcript_photo(
        &self,
        image: &SessionImage,
        side: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if image.is_video() {
            // Video chips are not image-viewer controls.
            return self.photo(image, side, t, cx);
        }
        let bytes = image.bytes.clone();
        div()
            .id(("open-photo", image.id))
            .debug_selector({
                let id = image.id;
                move || format!("open-photo-{id}")
            })
            .w(px(side))
            .max_w_full()
            .overflow_hidden()
            .cursor_pointer()
            .a11y_button("Open image")
            .child(self.photo(image, side, t, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                window.blur(cx);
                window.dismiss_virtual_keyboard();
                let token = Rc::new(());
                this.attach.viewer = Some(Viewer {
                    token: token.clone(),
                    tab: this.active_tab,
                    image: Thumb::Loading,
                    zoom: 1.0,
                });
                let bytes = bytes.clone();
                let task = cx.background_spawn(async move { thumbnail(&bytes, 2048) });
                cx.spawn(async move |this, cx| {
                    let decoded = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(view) = this
                            .attach
                            .viewer
                            .as_mut()
                            .filter(|v| Rc::ptr_eq(&v.token, &token))
                        {
                            view.image = decoded
                                .map(|i| Thumb::Ready(Arc::new(i)))
                                .unwrap_or(Thumb::Unavailable);
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn close_image(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.attach.viewer.take() else {
            return false;
        };
        if let Thumb::Ready(img) = view.image {
            cx.drop_image(img, None);
        }
        cx.notify();
        true
    }

    pub(super) fn image_viewer(&mut self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.attach.viewer.as_ref()?;
        if view.tab != self.active_tab || !matches!(self.screen, super::Screen::Chat) {
            self.close_image(cx);
            return None;
        }
        let zoom = view.zoom;
        let mut panel = div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(8.))
            .gap(px(8.))
            .bg(t.background);
        match &view.image {
            Thumb::Ready(data) => {
                let img = gpui::img(gpui::ImageSource::Render(data.clone()))
                    .object_fit(gpui::ObjectFit::Contain);
                panel = panel
                    .child(
                        div()
                            .id("viewer-scroll")
                            .debug_selector(|| "viewer-viewport".into())
                            .min_h_0()
                            .flex_1()
                            .w_full()
                            .overflow_scroll()
                            .on_pinch(cx.listener(|this, event: &gpui::PinchEvent, _, cx| {
                                cx.stop_propagation();
                                if event.phase == gpui::TouchPhase::Moved && event.delta.is_finite()
                                {
                                    if let Some(view) = &mut this.attach.viewer {
                                        view.zoom =
                                            (view.zoom * (1.0 + event.delta)).clamp(1.0, 6.0);
                                        cx.notify();
                                    }
                                }
                            }))
                            .child(
                                img.debug_selector(|| "viewer-bitmap".into())
                                    .w(gpui::relative(zoom))
                                    .h(gpui::relative(zoom))
                                    .flex_none(),
                            ),
                    )
                    .child(
                        outline_button(
                            "viewer-zoom",
                            if zoom > 1.0 {
                                "Fit to screen"
                            } else {
                                "View detail"
                            },
                            true,
                            t,
                        )
                        .a11y_text_button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(view) = &mut this.attach.viewer {
                                view.zoom = if view.zoom > 1.0 { 1.0 } else { 2.0 };
                                cx.notify();
                            }
                        })),
                    );
            }
            state => {
                panel = panel.child(div().flex_1().child(if matches!(state, Thumb::Loading) {
                    "Loading image…"
                } else {
                    "Image unavailable"
                }))
            }
        }
        Some(
            panel
                .child(
                    outline_button("viewer-close", "Close image", true, t)
                        .a11y_text_button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_image(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// The photos of a sent prompt, shown above its text.
    pub(super) fn render_prompt_photos(
        &self,
        images: &[SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if images.is_empty() {
            return None;
        }
        Some(
            div().flex().flex_wrap().gap(px(4.)).pt(px(4.)).children(
                images
                    .iter()
                    .map(|image| self.transcript_photo(image, PROMPT_PHOTO, t, cx))
                    .collect::<Vec<_>>(),
            ),
        )
    }

    /// Generated and tool-result images, with a readable inline preview.
    pub(super) fn render_assistant_photos(
        &self,
        images: &[SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if images.is_empty() {
            return None;
        }
        let first = images[0].id;
        Some(
            div()
                .debug_selector(move || format!("assistant-image-{first}"))
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .pt(px(4.))
                .children(
                    images
                        .iter()
                        .map(|image| self.transcript_photo(image, 240., t, cx))
                        .collect::<Vec<_>>(),
                ),
        )
    }

    /// Rows above the composer field: the source choice and the draft's photos.
    pub(super) fn render_attachment_tray(
        &self,
        pending: &[SessionImage],
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let menu = self.attach.menu && !preview;
        let attaching = !preview && self.attaching_media();
        if !menu && !attaching && pending.is_empty() {
            return None;
        }
        let mut tray = div().flex().flex_col().gap(px(8.)).px(px(4.));
        if !pending.is_empty() || attaching {
            let mut chips = pending
                .iter()
                .enumerate()
                .map(|(i, image)| {
                    let thumbnail = if preview {
                        self.photo(image, DRAFT_PHOTO, t, cx)
                    } else {
                        self.transcript_photo(image, DRAFT_PHOTO, t, cx)
                    };
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .child(thumbnail)
                        .when(!preview, |d| {
                            d.child(
                                div()
                                    .id(("remove-attachment", i))
                                    .debug_selector(move || format!("attachment-{i}"))
                                    .size(px(44.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(t.text_strong)
                                    .child("×")
                                    .cursor_pointer()
                                    .a11y_button(format!(
                                        "Remove {} {}",
                                        if image.is_video() { "video" } else { "photo" },
                                        i + 1
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_attachment(i, cx)
                                    })),
                            )
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            if attaching {
                chips.push(
                    div()
                        .debug_selector(|| "attaching-photo-indicator".into())
                        .h(px(DRAFT_PHOTO))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .ink_border(8., t.text_muted)
                        .text_size(crate::system::fs(11.))
                        .text_color(t.text_muted)
                        .child("Attaching…")
                        .into_any_element(),
                );
            }
            tray = tray.child(div().flex().flex_wrap().gap(px(8.)).children(chips));
        }
        if menu {
            let choices = div()
                .flex()
                .gap(px(8.))
                .child(
                    outline_button("attach-camera", "Take Photo", true, t)
                        .a11y_text_button()
                        .when(cfg!(target_os = "ios"), |d| d.w(px(94.)).flex_none())
                        .on_click(
                            cx.listener(|this, _, _, cx| this.pick_media(Source::Camera, cx)),
                        ),
                )
                .child(
                    outline_button("attach-library", "Photos & Videos", true, t)
                        .a11y_text_button()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.pick_media(Source::Library, cx)),
                        ),
                );
            #[cfg(target_os = "ios")]
            let choices = choices.child(
                outline_button("attach-video-file", "Video File", true, t)
                    .w(px(88.))
                    .flex_none()
                    .a11y_text_button()
                    .on_click(cx.listener(|this, _, _, cx| this.pick_media(Source::Files, cx))),
            );
            tray = tray.child(choices);
        }
        Some(tray)
    }
}

#[cfg(test)]
#[path = "attachment_tests.rs"]
mod tests;

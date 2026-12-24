//! Draft attachments, file tiles, photo thumbnails and tap-to-play videos.
//!
//! Attachments belong to a tab, like its draft text: they are parked with it
//! and never follow the user into another conversation. A picker that returns
//! after a tab switch still delivers into the tab that opened it.
//!
//! Thumbnails decode off the main thread. Draft tiles are square, prompt
//! photos fit their bitmap, and assistant images use the transcript column.
use crate::ink_border::InkBorder;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui::{AnyElement, Context, Pixels, RenderImage, Size, div, prelude::*, px, size};
use jcode_mobile_core::session::PickerIdentity;
use jcode_mobile_core::{LocalIntent, Request, SessionImage, startup_sessions::ReviewSession};

use super::a11y::A11yExt as _;
use super::MobileApp;
use crate::haptics::{self, Haptic};
use crate::media::{self, Event, Source, VideoBudget};
use crate::theme::Theme;

#[path = "inline_photo.rs"]
mod inline_photo;
use inline_photo::Frame;

/// Photos, videos and files share the four attachment slots.
pub(super) const MAX_ATTACHMENTS: usize = 4;

pub(super) fn validate_draft_media(items: &[SessionImage], local: bool, large_videos: bool) -> Result<(), String> {
    if items.len() > MAX_ATTACHMENTS {
        return Err("Up to 4 attachments per message".into());
    }
    if local {
        jcode_mobile_core::mobile_sync::validate_message_images(items, large_videos)
    } else {
        jcode_mobile_core::session::validate_file_budget(items).map_err(String::from)
    }
}

const THUMB_PX: u32 = 384;
const MAX_THUMBS: usize = 64;
const PROMPT_PHOTO: f32 = 96.;
const PHOTO_GAP: f32 = 4.;
const DRAFT_PHOTO: f32 = 56.;
const ACTION_SIDE: f32 = 44.;
pub(super) const ACTION_GAP: f32 = 4.;
pub(super) const ACTIONS_WIDTH: f32 = 3. * ACTION_SIDE + 2. * ACTION_GAP;

/// Trim the letterbox, not the photo. Very narrow images still need a touch
/// target. InlinePhoto contains the complete bitmap within these bounds.
fn prompt_tile(bitmap: &RenderImage) -> Size<Pixels> {
    let dimensions = bitmap.size(0);
    let width = dimensions.width.0 as f32;
    let height = dimensions.height.0 as f32;
    let scale = PROMPT_PHOTO / width.max(height);
    let side = |n: f32| px((n * scale).round().max(44.));
    size(side(width), side(height))
}

#[derive(Default)]
pub(super) struct State {
    /// Attachments on the active tab's draft.
    pub(super) pending: Vec<SessionImage>,
    /// Only an identity, never a second draft. Recheck it after a send or tab change.
    pub(super) viewer: Option<(u64, u64)>,
    /// The camera, library and file choices are showing.
    pub(super) menu: bool,
    /// The inline viewfinder is open above the transcript.
    pub(super) camera: bool,
    /// The + row has a live camera but does not own the draft. It acquires
    /// a matching target only when the user taps or holds the shutter tile.
    tray_camera: Option<u64>,
    /// One owner for the full native batch, including delayed terminal events.
    target: Option<Pick>,
    thumbs: Thumbs,
}

#[derive(Clone, Copy)]
struct Pick {
    request: u64,
    tab: u64,
    source: Source,
    local: bool,
    // Remember successful callbacks for this batch independently of the
    // editable tray. Removing a tile must not authorize a late replay.
    received: [Option<PickerIdentity>; MAX_ATTACHMENTS],
}

impl Pick {
    fn new(request: u64, tab: u64, source: Source, local: bool) -> Self {
        Self { request, tab, source, local, received: [None; MAX_ATTACHMENTS] }
    }

    fn accepts(&self, id: PickerIdentity) -> bool {
        if self.source == Source::Camera {
            self.received[0].is_none()
        } else {
            self.received.iter().any(Option::is_none)
                && !self.received.iter().flatten().any(|old| old.matches(id))
        }
    }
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

impl State {
    /// A hold keeps its viewfinder until lift. Stills and movies being
    /// finalized own the same request, but have already closed the menu.
    pub(super) fn holding_video(&self) -> bool {
        self.menu && self.target.is_some_and(|pick| Some(pick.request) == self.tray_camera)
    }

    /// Only the live view needs an extra row. Leave space for the chat, a
    /// line of editable text and any chips as the keyboard moves in and out.
    pub(super) fn viewfinder_height(&self, width: f32, available: f32, spare: f32) -> f32 {
        if self.tray_camera.is_none() || !self.menu {
            return 0.;
        }
        (width * 0.66).min(available * 0.35).min(spare - 64.).floor().clamp(60., 280.)
    }

    fn stop_tray_camera(&mut self) {
        if self.tray_camera.take().is_some() {
            media::camera_close();
        }
    }

    /// Mirror the live flex-wrap rows for the caption dock. Each row takes
    /// its tallest tile plus one gap (top padding for the first row).
    pub(super) fn prompt_photo_size(&self, images: &[SessionImage], width: Pixels) -> Size<Pixels> {
        let thumbs = self.thumbs.0.borrow();
        let gap = px(PHOTO_GAP);
        let mut gallery = size(px(0.), px(0.));
        let mut row = size(px(0.), px(0.));
        for image in images {
            let tile = match thumbs.get(&image.id) {
                Some(Thumb::Ready(bitmap)) if image.is_photo() => prompt_tile(bitmap),
                _ => size(px(PROMPT_PHOTO), px(PROMPT_PHOTO)),
            };
            if row.width > px(0.) && row.width + gap + tile.width > width {
                gallery.height += gap + row.height;
                row = size(px(0.), px(0.));
            }
            if row.width > px(0.) {
                row.width += gap;
            }
            row.width += tile.width.min(width);
            row.height = row.height.max(tile.height);
            gallery.width = gallery.width.max(row.width);
        }
        if !images.is_empty() {
            gallery.height += gap + row.height;
        }
        gallery
    }
}

/// A small BGRA bitmap for `bytes`, or `None` when they are not an image.
pub(super) fn thumbnail(bytes: &[u8], max: u32) -> Option<RenderImage> {
    let mut pixels = media::decode_photo(bytes, max)?.into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// The server drops empty prompts from history, including their attachments.
pub(super) fn caption(items: &[SessionImage]) -> String {
    let count = items.len();
    let files = items.iter().filter(|item| item.file_name().is_some()).count();
    if files > 0 {
        return match (files, count) {
            (1, 1) => "File attached.".into(),
            _ if files == count => format!("{count} files attached."),
            _ => format!("{count} attachments."),
        };
    }
    match items.iter().filter(|item| item.is_video()).count() {
        0 if count == 1 => "Photo attached.".into(),
        0 => format!("{count} photos attached."),
        1 if count == 1 => "Video attached.".into(),
        videos if videos == count => format!("{count} videos attached."),
        _ => "Photos and videos attached.".into(),
    }
}

impl MobileApp {
    pub(super) fn media_owns_tab(&self, tab: u64) -> bool {
        self.attach.target.is_some_and(|pick| pick.tab == tab)
    }

    /// A picker for a parked tab must not block sends in the foreground tab.
    pub(super) fn attaching_media(&self) -> bool {
        self.attach
            .target
            .is_some_and(|pick| pick.tab == self.active_tab)
    }

    pub(super) fn cancel_media_for_tab(&mut self, tab: u64) {
        if tab == self.active_tab {
            self.dismiss_attach_menu();
            media::invalidate_composer();
        }
        if let Some(pick) = self.attach.target.filter(|pick| pick.tab == tab) {
            self.attach.target = None;
            if self.attach.tray_camera == Some(pick.request) {
                self.attach.stop_tray_camera();
            } else if std::mem::take(&mut self.attach.camera) {
                media::camera_close();
            } else {
                media::cancel_pick(pick.request);
            }
        }
    }

    pub(super) fn install_media(&mut self, cx: &mut Context<Self>) {
        let mut rx = media::install();
        cx.spawn(async move |this, cx| {
            while let Some((request, event)) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_media(request, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_media(&mut self, request: u64, event: Event, cx: &mut Context<Self>) {
        let composer = self.screen == super::Screen::Chat && request == media::composer_revision();
        let pick = self.attach.target.filter(|pick| pick.request == request);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let item = matches!(event, Event::Attachment(_) | Event::Rejected(_));
        match event {
            #[cfg(target_os = "ios")]
            Event::ComposerPaste if composer => {
                self.composer
                    .update(cx, |input, cx| input.paste_clipboard(cx));
            }
            #[cfg(target_os = "ios")]
            Event::ComposerSelectAll if composer => {
                self.composer
                    .update(cx, |input, cx| input.select_all_text(cx));
            }
            Event::PasteRejected if composer => {
                self.waking_draft = None;
                self.toast("Could not paste this photo. Try choosing it from Photos instead.");
            }
            Event::Attachment(item) => {
                let Some(pick) = pick else { return };
                let id = item.picker_identity();
                if !self.attach.holding_video() && pick.accepts(id)
                    && self.add_attachment_to_tab(pick.tab, pick.local, item)
                    && let Some(target) = self.attach.target.as_mut()
                    && let Some(slot) = target.received.iter_mut().find(|slot| slot.is_none())
                {
                    *slot = Some(id);
                }
            }
            Event::Rejected(message) => {
                let Some(pick) = pick else { return };
                let message = if pick.local && !self.large_videos(pick.tab) && message == jcode_mobile_core::session::VIDEO_TOO_LARGE {
                    "Update Jcode on this computer to send videos over 1 MiB."
                } else { message };
                self.attachment_error(pick.tab, message);
            }
            Event::Done | Event::Cancelled | Event::Unavailable => {
                if self.attach.tray_camera == Some(request) {
                    self.attach.tray_camera = None;
                    if pick.is_none() {
                        // A passive preview can fail or be interrupted. Keep
                        // all three actions available, without a picker error.
                        cx.notify();
                        return;
                    }
                    self.attach.menu = false;
                }
                let Some(pick) = pick else { return };
                self.attach.target = None;
                self.attach.camera = false;
                if event == Event::Unavailable {
                    let message = if pick.source == Source::Camera {
                        "Camera unavailable. Check camera access in Settings."
                    } else if pick.source == Source::Files {
                        "Could not open this file. Try downloading it first."
                    } else {
                        "Could not open this media. Try another file or download it first."
                    };
                    self.attachment_error(pick.tab, message);
                }
                if pick.tab == self.active_tab {
                    // A queued external prompt owns neither these photos nor the draft.
                    self.flush_pending_send(cx);
                }
            }
            _ => return, // A deferred edit-menu command for a previous composer.
        }
        // Always advance a shared picker batch, even after duplicate or
        // invalid items. Its next movie needs the owner's actual free bytes.
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if item && let Some(pick) = pick.filter(|p| p.source != Source::Camera && p.local)
            && let Some((_, budget)) = self.pick_room(pick)
        {
            media::advance_pick(request, budget);
        }
        cx.notify();
    }

    fn attachment_error(&mut self, tab: u64, message: &str) {
        if self.active_tab == tab {
            self.toast(message);
        } else if self.tab_session(tab).is_some() {
            self.toast("An attachment was skipped in another tab. Check that draft.");
        }
    }

    // Released voice segments retain originals for cancellation but aren't
    // part of the next message. Before the first session binds there's no
    // separate recovery slot, so keep those originals in the same budget.
    fn draft_media(&self, tab: u64) -> Option<std::borrow::Cow<'_, [SessionImage]>> {
        if tab != self.active_tab {
            return Some(self.parked.iter().find(|p| p.id == tab)?.attachments.as_slice().into());
        }
        Some(if self.voice.sending() && self.session.session_id.is_some() {
            self.unreserved_attachments().into()
        } else {
            self.attach.pending.as_slice().into()
        })
    }

    fn add_attachment_to_tab(&mut self, tab: u64, local: bool, item: SessionImage) -> bool {
        let Some(pending) = self.draft_media(tab) else { return false };
        // Validate the candidate before changing the draft. A reply is always
        // first and replaces only the old quote, never an unrelated attachment.
        let mut next = pending.into_owned(); // SessionImage shares its bytes.
        if self.voice.reserves(tab, &item) {
            self.attachment_error(tab, "Already attached to a queued voice message.");
            return false;
        }
        if item.is_reply {
            if self.voice.sending() { return false; }
            next.retain(|p| !p.is_reply && p.id != item.id);
        }
        if let Err(error) = item.validate_attachment() {
            self.attachment_error(tab, error);
        } else if next.iter().any(|old| old.picker_identity().matches(item.picker_identity())) {
            self.attachment_error(tab, "Already attached to this message.");
        } else {
            next.insert(if item.is_reply { 0 } else { next.len() }, item.clone());
            if let Err(error) = validate_draft_media(&next, local, self.large_videos(tab)) {
                self.attachment_error(tab, &error);
            } else {
                let pending = if tab == self.active_tab {
                    &mut self.attach.pending
                } else if let Some(parked) = self.parked.iter_mut().find(|p| p.id == tab) {
                    &mut parked.attachments
                } else { return false };
                // An ordinary pick appends, retaining every reserved original.
                if item.is_reply { *pending = next; } else { pending.push(item); }
                return true;
            }
        }
        false
    }

    pub(super) fn paste_photo(&mut self, image: SessionImage, cx: &mut Context<Self>) {
        // A paste is a new draft edit, not completion of a pending picker.
        self.waking_draft = None;
        self.add_attachment_to_tab(self.active_tab, self.is_local_chat(), image);
        cx.notify();
    }

    fn can_reply_to_photo(&self, tab: u64) -> bool {
        tab == self.active_tab && self.camera_unobstructed() && !self.has_tab_interaction()
            && !self.attach.camera && !self.attaching_media() && !self.voice.starting
            && self.voice.recording.is_none() && !self.voice.busy && !self.voice.sending()
    }

    fn reply_to_photo(
        &mut self,
        tab: u64,
        image: &SessionImage,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use gpui::Focusable as _;
        // A swipe can outlive a transcript refresh. Never pick a replacement by row index.
        if !self.can_reply_to_photo(tab)
            || !self.session.images.values().flatten().any(|item| item.id == image.id)
        {
            return;
        }
        let mut reply = image.clone();
        reply.is_reply = true;
        if self.add_attachment_to_tab(tab, self.is_local_chat(), reply) {
            self.waking_draft = None;
            self.dismiss_attach_menu();
            window.focus(&self.composer.focus_handle(cx), cx);
            window.request_virtual_keyboard();
        }
        cx.notify();
    }

    pub(super) fn toggle_attach_menu(&mut self, cx: &mut Context<Self>) {
        haptics::play(Haptic::Light);
        if self.attach.menu {
            self.dismiss_attach_menu();
        } else if self.attach.target.is_some() {
            self.toast("Still attaching previous selection…");
        } else {
            self.attach.menu = true;
            if self.can_preview_camera() {
                let request = media::next_request();
                self.attach.tray_camera = media::camera_preview(request).then_some(request);
            }
        }
        cx.notify();
    }

    fn can_preview_camera(&self) -> bool {
        self.camera_unobstructed()
            && !self.has_tab_interaction()
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.voice.sending()
            && self.attach.pending.len() < MAX_ATTACHMENTS
    }

    pub(super) fn dismiss_attach_menu(&mut self) {
        if self.attach.holding_video() {
            // Closing the chooser mid-hold is cancellation, never a lift.
            self.attach.target = None;
        }
        self.attach.menu = false;
        // After a tap or lift the normal picker lifecycle owns this camera.
        if self.attach.target.is_none() {
            self.attach.stop_tray_camera();
        }
    }

    fn begin_tray_capture(&mut self, request: u64, video: bool, cx: &mut Context<Self>) {
        if !self.attach.menu || self.attach.tray_camera != Some(request)
            || self.attach.target.is_some() || !self.can_preview_camera()
        {
            return;
        }
        let local = self.is_local_chat();
        let capture = if video {
            let max_bytes = VideoBudget::for_draft(local && !self.large_videos(self.active_tab), &self.attach.pending).bytes();
            media::camera_movie(request, media::Movie::Start { max_bytes })
        } else {
            media::camera_snapshot(request, local).then_some(())
                .ok_or("Camera isn’t ready yet. Tap again to take a photo.")
        };
        if let Err(message) = capture {
            self.toast(message);
        } else {
            haptics::play(if video { Haptic::Rigid } else { Haptic::Light });
            self.waking_draft = None;
            self.attach.target = Some(Pick::new(request, self.active_tab, Source::Camera, local));
            self.attach.menu = video;
        }
        cx.notify();
    }

    fn end_tray_hold(&mut self, request: u64, cancelled: bool, cx: &mut Context<Self>) {
        if !self.attach.holding_video() || self.attach.tray_camera != Some(request) {
            return;
        }
        if cancelled || !self.can_preview_camera() {
            self.dismiss_attach_menu();
        } else if let Err(message) = media::camera_movie(request, media::Movie::Finish) {
            self.dismiss_attach_menu();
            self.toast(message);
        } else {
            self.attach.menu = false;
            haptics::play(Haptic::Light);
        }
        cx.notify();
    }

    fn tray_movie_hold(request: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        gpui::canvas(
            |bounds, window, _| window.insert_hitbox(bounds, Default::default()),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &gpui::LongPressEvent, phase, window, cx| {
                    use gpui::TouchPhase;
                    if !phase.capture() { return; }
                    let Some(app) = owner.upgrade() else { return };
                    if event.phase == TouchPhase::Started {
                        if !hitbox.is_hovered(window) { return; }
                        window.capture_long_press(&app);
                    } else if !window.has_long_press_capture(&app) {
                        return;
                    }
                    // Claim even a failed start. GPUI would otherwise synthesize
                    // a photo click on lift, including after a permission prompt.
                    window.prevent_default();
                    cx.stop_propagation();
                    app.update(cx, |app, cx| match event.phase {
                        TouchPhase::Started => app.begin_tray_capture(request, true, cx),
                        TouchPhase::Ended => app.end_tray_hold(request, false, cx),
                        TouchPhase::Cancelled => app.end_tray_hold(request, true, cx),
                        TouchPhase::Moved => {}
                    });
                });
            },
        ).absolute().inset_0()
    }

    fn begin_pick(&mut self, source: Source) -> Option<Pick> {
        // A second finger on another action must not cancel a video hold
        // and launch a different picker under the first finger.
        if self.attach.target.is_some() {
            self.toast("Still attaching previous selection…");
            return None;
        }
        self.dismiss_attach_menu();
        if self.draft_media(self.active_tab).is_some_and(|items| items.len() >= MAX_ATTACHMENTS) {
            self.toast("Up to 4 attachments per message");
            return None;
        }
        // Once a user starts adding a photo, a prior wake request must never
        // send just the old text if preparation is cancelled or fails.
        self.waking_draft = None;
        let pick = Pick::new(media::next_request(), self.active_tab, source, self.is_local_chat());
        self.attach.target = Some(pick);
        Some(pick)
    }

    pub(super) fn pick_media(&mut self, source: Source, cx: &mut Context<Self>) {
        if let Some(pick) = self.begin_pick(source) {
            self.present_picker(pick);
        }
        cx.notify();
    }

    /// Read the computer's current capability. An older or reconnecting one
    /// keeps the shared budget its relay can still deliver.
    pub(super) fn large_videos(&self, tab: u64) -> bool {
        self.computer_session(tab).is_some_and(|row| row.supports_large_videos())
    }

    fn pick_room(&self, pick: Pick) -> Option<(usize, VideoBudget)> {
        if self.attach.target?.request != pick.request { return None; }
        let pending = self.draft_media(pick.tab)?;
        Some((MAX_ATTACHMENTS.saturating_sub(pending.len()), VideoBudget::for_draft(pick.local && !self.large_videos(pick.tab), &pending)))
    }

    fn present_picker(&mut self, pick: Pick) {
        let Some((room, budget)) = self.pick_room(pick) else { return };
        if !media::pick(pick.request, pick.source, room, budget) {
            self.attach.target = None;
            self.toast("Media picker unavailable here");
        }
    }

    /// Straight to the camera, as a viewfinder sharing the screen with the
    /// chat. Falls back to the system camera where there is no inline one.
    pub(super) fn open_camera(&mut self, cx: &mut Context<Self>) {
        if self.attach.camera {
            return;
        }
        haptics::play(Haptic::Light);
        if let Some(pick) = self.begin_pick(Source::Camera) {
            let Some((_, budget)) = self.pick_room(pick) else { return };
            if media::camera_open(pick.request, budget) {
                self.attach.camera = true;
                // The keyboard would leave no room for both camera and chat.
                self.blur_on_render = true;
            } else {
                self.present_picker(pick);
            }
        }
        cx.notify();
    }

    pub(super) fn close_camera(&mut self) {
        // Parking a tab reuses the composer entity for another draft. Discard
        // deferred native menu actions, but keep a parked system pick alive.
        media::invalidate_composer();
        if self.attach.tray_camera.is_some() {
            self.attach.menu = false;
            self.attach.target = None;
            self.attach.stop_tray_camera();
        } else if std::mem::take(&mut self.attach.camera) {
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
    pub(super) fn park_camera_off_chat(&mut self) {
        // The native overlay outlives the GPUI row. Retire it on sends,
        // recalls and sheets that bypass the + button.
        if self.attach.tray_camera.is_some() && (self.attach.target.is_none() || self.attach.holding_video())
            && (!self.attach.menu || !self.can_preview_camera())
        {
            self.dismiss_attach_menu();
        }
        if self.attach.camera && self.screen != super::Screen::Chat {
            media::camera_frame(0., 0., 0., 0.);
        }
    }

    /// The same window-space coordinates drive the swipe pane and the + tile.
    fn camera_slot(show: bool) -> impl IntoElement {
        gpui::canvas(
            move |b: gpui::Bounds<Pixels>, _, _| {
                if show {
                    media::camera_frame(
                        f32::from(b.origin.x), f32::from(b.origin.y),
                        f32::from(b.size.width), f32::from(b.size.height),
                    );
                } else {
                    media::camera_frame(0., 0., 0., 0.);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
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
                .child(Self::camera_slot(show))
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
                            this.flush_pending_send(cx);
                            cx.notify();
                        })),
                ),
        )
    }

    fn remove_attachment(&mut self, tab: u64, id: u64, cx: &mut Context<Self>) {
        // A delayed click may arrive after an earlier chip has been removed.
        if tab == self.active_tab
            && let Some(index) = self.attach.pending.iter().position(|item| item.id == id)
        {
            haptics::play(Haptic::Light);
            self.waking_draft = None;
            self.attach.pending.remove(index);
            self.voice.removed_attachment(id);
            cx.notify();
        }
    }

    /// Forget every photo, including decoded thumbnails (sign-out).
    pub(super) fn clear_attachments(&mut self) {
        if let Some(pick) = self.attach.target {
            self.cancel_media_for_tab(pick.tab);
        }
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
        let attachment_only = text.is_empty() && !images.is_empty();
        let text = if attachment_only { caption(&images) } else { text };
        self.session.apply_intent(if queued {
            LocalIntent::UserQueuedInterrupt(text.clone())
        } else {
            LocalIntent::UserSentMessage(text.clone())
        });
        self.session.attach_images_to_last_prompt(images.clone());
        if attachment_only { self.session.prompt_without_caption(); }
        if (self.offline || self.connection.is_some()) && !text.trim().is_empty()
            && let Some(id) = &self.session.session_id
        {
            self.prompt_returns_to_inbox(ReviewSession::Cloud(id.clone()));
        }
        self.sync_turn_keepalive();
        if self.offline { return; }
        let Some(conn) = &self.connection else { return };
        let id = conn.send(|id| match (queued, images.is_empty()) {
            (false, true) => Request::Message { id, content: text },
            (false, false) => Request::MessageWithImages { id, content: text, images },
            (true, true) => Request::SoftInterrupt { id, content: text, urgent: false },
            (true, false) => Request::SoftInterruptWithImages { id, content: text, images, urgent: false },
        });
        if queued { self.session.bind_queued_interrupt(id); }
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

    fn open_video(&mut self, clip: &SessionImage, cx: &mut Context<Self>) {
        // The native player and the microphone share the device audio session.
        if self.voice.starting || self.voice.recording.is_some() || self.voice.busy || self.voice.sending() {
            self.toast("Finish your voice message before playing a video.");
        } else if self.attach.camera || self.attaching_media() {
            self.toast("Finish attaching media before playing a video.");
        } else {
            self.dismiss_attach_menu();
            match media::play_video(clip) {
                Ok(()) => haptics::play(Haptic::Light),
                Err(message) => self.toast(message),
            }
        }
        cx.notify();
    }

    fn photo(
        &self,
        image: &SessionImage,
        side: f32,
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(name) = image.file_name() {
            let id = image.id;
            return div()
                .debug_selector(move || format!("file-{id}"))
                .w(px(if side == DRAFT_PHOTO { 116. } else { side }))
                .h(px(side))
                .max_w_full()
                .flex_none()
                .rounded(px(8.))
                .ink_border(8., t.text_muted)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .px(px(6.))
                .child(crate::ink_border::ink_icon("icons/file.svg", 24., 24., t.text_strong))
                .child(super::label(name.to_owned(), t.text_secondary, 11.).max_w_full().truncate())
                .into_any_element();
        }
        if image.is_video() {
            let id = image.id;
            let format = match image.media_type.as_str() {
                "video/mp4" => "MP4",
                "video/quicktime" => "MOV",
                "video/webm" => "WebM",
                _ => "",
            };
            let icon = if side == DRAFT_PHOTO { 24. } else { 36. };
            return div()
                .id(("play-video", id))
                .debug_selector(move || format!("video-{id}"))
                .size(px(side))
                .max_w_full()
                .flex_none()
                .rounded(px(8.))
                .child(crate::ink_border::map_frame(8., t.text_secondary, true))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .child(crate::ink_border::ink_icon("icons/play.svg", icon, icon, t.text_strong))
                .child(super::label(format, t.text_secondary, 10.))
                .when(!preview && !self.map.visible(), |tile| {
                    let tab = self.active_tab;
                    let revision = media::composer_revision();
                    let clip = image.clone(); // Arc-backed, including in a scrolling transcript.
                    tile.cursor_pointer()
                        .a11y_button(format!("Play {format} video"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.active_tab == tab && media::composer_revision() == revision
                                && this.camera_unobstructed()
                            {
                                this.open_video(&clip, cx);
                            }
                        }))
                })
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
                let loading = matches!(state, Thumb::Loading);
                let id = image.id;
                let text = match (loading, compact) {
                    (true, _) => "Loading…",
                    (false, true) => "!",
                    (false, false) => "Image unavailable",
                };
                div()
                    .debug_selector(move || format!("image-placeholder-{id}"))
                    .size(px(side))
                    .max_w_full()
                    .flex_none()
                    .rounded(px(8.))
                    .bg(t.surface)
                    .child(crate::ink_border::map_frame(8., t.text_secondary, true))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .p(px(if compact { 2. } else { 6. }))
                    .when(loading && !compact, |d| {
                        d.child(crate::ink_border::ink_icon("icons/gallery.svg", 22., 22., t.text_secondary))
                    })
                    .child(super::label(text, t.text_strong, 11.)
                        .text_center()
                        .when(compact, |d| d.text_size(px(10.)))
                        .when(loading, |d| d.debug_selector(move || format!("image-loading-{id}"))))
                    .into_any_element()
            }
        }
    }

    fn open_draft_photo(
        &mut self,
        tab: u64,
        id: u64,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_tab != tab
            || !self.camera_unobstructed()
            || self.attach.camera
            || self.attach.holding_video()
            || !self
                .attach
                .pending
                .iter()
                .any(|image| image.id == id && image.is_photo())
        {
            return;
        }
        window.blur(cx);
        window.dismiss_virtual_keyboard();
        self.dismiss_attach_menu();
        self.attach.viewer = Some((tab, id));
        cx.notify();
    }

    pub(super) fn render_draft_viewer(
        &mut self,
        window: &gpui::Window,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (tab, id) = self.attach.viewer?;
        let item = self.attach.pending.iter().find(|image| image.id == id);
        let Some(image) = item.filter(|_| {
            self.active_tab == tab && self.camera_unobstructed() && !self.attach.camera
        }) else {
            self.attach.viewer = None;
            return None;
        };
        let photo = self.transcript_photo(image, Frame::Viewer, t, cx);
        let safe = window.window_insets().safe_area;
        Some(
            div()
                .id("draft-viewer")
                .size_full()
                .flex()
                .flex_col()
                .bg(gpui::black())
                .pl(safe.left)
                .pr(safe.right)
                // Reserve the control's own row so no part of the photo is covered.
                .child(
                    div().flex_none().flex().justify_end().px(px(8.)).child(
                        div()
                            .id("draft-viewer-close")
                            .debug_selector(|| "draft-viewer-close".into())
                            .h(px(44.))
                            .px(px(14.))
                            .min_w(px(44.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(gpui::white())
                            .text_size(crate::system::fs(15.).min(px(20.)))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Done")
                            .a11y_button("Close photo preview")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.attach.viewer = None;
                                cx.notify();
                            })),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(photo),
                )
                .into_any_element(),
        )
    }

    fn transcript_photo(
        &self,
        image: &SessionImage,
        frame: Frame,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if image.is_photo()
            && let Thumb::Ready(bitmap) = self.thumb(image, cx)
        {
            return inline_photo::InlinePhoto {
                tab: self.active_tab,
                id: image.id,
                reply: (matches!(frame, Frame::Prompt | Frame::Reply) && !self.map.visible())
                    .then(|| (cx.entity().downgrade(), image.clone())),
                // The map lays out every miniature at chat size before scaling.
                // Its visible cards must not each start a full-size decode.
                detail_bytes: (matches!(frame, Frame::Reply | Frame::Viewer) && !self.map.visible())
                    .then(|| image.bytes.clone()),
                bitmap,
                frame,
            }
            .into_any_element();
        }
        let side = if matches!(frame, Frame::Draft(_)) { DRAFT_PHOTO } else { PROMPT_PHOTO };
        self.photo(image, side, false, t, cx)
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
            div().flex().flex_wrap().items_end().gap(px(PHOTO_GAP)).pt(px(PHOTO_GAP)).children(
                images
                    .iter()
                    .map(|image| self.transcript_photo(image, Frame::Prompt, t, cx))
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
    ) -> Vec<AnyElement> {
        images.iter().enumerate().map(|(index, image)| {
            let id = image.id;
            // A repeated image in one reply needs a separate zoom state.
            div().id(("assistant-figure", index))
                .debug_selector(move || format!("assistant-image-{id}"))
                .w_full().min_w_0()
                .child(self.transcript_photo(image, Frame::Reply, t, cx))
                .into_any_element()
        }).collect()
    }

    pub(super) fn tray_viewfinder(&self, height: f32, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let request = self.attach.tray_camera.filter(|_| height > 0.)?;
        let tile = div()
            .id(("attach-preview", request))
            .debug_selector(|| "attach-preview".into())
            .relative()
            .w_full()
            .flex_none()
            .h(px(height))
            .rounded(px(14.))
            .overflow_hidden()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .a11y_button(if self.attach.holding_video() {
                "Release to attach video"
            } else {
                "Take photo from live preview. Hold to record video"
            })
            .child(crate::ink_border::ink_icon("icons/camera.svg", 20., 20., t.text_muted))
            .child(Self::camera_slot(self.can_preview_camera()))
            .on_click(cx.listener(move |this, _, _, cx| this.begin_tray_capture(request, false, cx)));
        // The desktop phone harness opts in with JCODE_MOBILE_INLINE_CAMERA.
        // Use its synthetic photo input, never a device feed or user's camera.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let tile = tile.when_some(std::env::var_os("JCODE_MOBILE_ATTACH"), |tile, path| {
            let recording = self.attach.holding_video();
            let red = gpui::rgb(0xff3b30);
            tile.child(gpui::img(std::path::PathBuf::from(path)).absolute().inset_0()
                .size_full().rounded(px(14.)).object_fit(gpui::ObjectFit::Contain))
                .child(div().absolute().right(px(12.)).size(px(40.)).rounded_full()
                    .border_3().flex().items_center().justify_center()
                    .when(!recording, |d| d.bg(gpui::white()).border_color(gpui::black().opacity(0.35)))
                    .when(recording, |d| d.border_color(gpui::white()).bg(gpui::black().opacity(0.4))
                        .child(div().size(px(18.)).rounded(px(4.)).bg(red))))
                .when(recording, |d| d.child(div().absolute().top(px(10.)).left(px(10.))
                    .w(px(48.)).h(px(24.)).rounded(px(12.)).bg(gpui::rgb(0xba1b16))
                    .flex().items_center().justify_center().text_size(px(12.)).text_color(gpui::white())
                    .child("REC")))
        });
        Some(tile.child(Self::tray_movie_hold(request, cx)).into_any_element())
    }

    /// Only pending attachments live here. The actions share the repo line.
    pub(super) fn render_attachment_tray(
        &self,
        pending: &[SessionImage],
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let tab = self.active_tab;
        let attaching = self
            .attach
            .target
            .filter(|pick| !preview && pick.tab == tab && !self.attach.holding_video());
        if attaching.is_none() && pending.is_empty() {
            return None;
        }
        let mut chips = pending
            .iter()
            .enumerate()
            .map(|(i, image)| {
                let id = image.id;
                let thumbnail = if preview {
                    self.photo(image, DRAFT_PHOTO, true, t, cx)
                } else {
                    self.transcript_photo(image, Frame::Draft(cx.entity().downgrade()), t, cx)
                };
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .child(thumbnail)
                    .when(image.is_reply, |chip| {
                        chip.child(super::label("Replying to image", t.text_secondary, 13.)
                            .text_size(crate::system::fs(13.).min(px(15.)))
                            .debug_selector(|| "image-reply".into()).ml(px(8.)))
                    })
                    .when(!preview, |d| {
                        d.child(
                            div()
                                .id(("remove-attachment", id))
                                .debug_selector(move || format!("attachment-{i}"))
                                .size(px(44.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(t.text_strong)
                                .child("×")
                                .cursor_pointer()
                                .a11y_button(match image.file_name() {
                                    _ if image.is_reply => "Cancel image reply".to_owned(),
                                    Some(name) => format!("Remove file {name}"),
                                    None if image.is_video() => format!("Remove video {}", i + 1),
                                    None => format!("Remove photo {}", i + 1),
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_attachment(tab, id, cx)
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        if let Some(pick) = attaching {
            chips.push(
                div()
                    .id(("cancel-attachment", pick.request))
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
                    .cursor_pointer()
                    .a11y_button("Cancel pending attachments")
                    .child("Attaching…  ×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.active_tab == tab
                            && this
                                .attach
                                .target
                                .is_some_and(|p| p.request == pick.request)
                        {
                            this.cancel_media_for_tab(tab);
                            this.flush_pending_send(cx);
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            );
        }
        Some(div().flex().flex_wrap().gap(px(8.)).px(px(4.)).children(chips))
    }

    pub(super) fn attachment_actions(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let choices = [
            (Source::Camera, "attach-camera", "icons/camera.svg", "Take photo or video"),
            (Source::Library, "attach-library", "icons/gallery.svg", "Attach photo or video"),
            (Source::Files, "attach-file", "icons/file.svg", "Attach file"),
        ];
        let buttons = choices.into_iter().map(|(source, id, icon, label)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(ACTION_SIDE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .active(|s| s.bg(t.surface))
                .a11y_button(label)
                .child(div().size(px(36.)).rounded_full().ink_border(18., t.border_focus)
                    .flex().items_center().justify_center()
                    .child(crate::ink_border::ink_icon(icon, 19., 19., t.text_strong)))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_media(source, cx)))
        });
        div().debug_selector(|| "attachment-menu".into())
            .flex_none().flex().gap(px(ACTION_GAP)).children(buttons)
    }
}

#[cfg(test)]
#[path = "attachment_tests.rs"]
mod tests;

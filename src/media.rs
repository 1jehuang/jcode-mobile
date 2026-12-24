//! Attachments from the camera, photo library or files.
//!
//! UIKit owns the pickers, so `JcodeBridge.framework` (ios-ext/, Media.swift)
//! presents them and hands back upright JPEGs, videos or named file bytes.
//! The bridge is loaded with `dlopen`, so an older bundle without
//! the media symbols degrades to "unavailable" instead of failing to launch.
//!
//! Android uses the system document picker and external camera, delivering
//! bounded attachments through the JNI service bridge. Temporary camera
//! output is removed after delivery or cancellation.
//!
//! The desktop preview has no picker. `JCODE_MOBILE_ATTACH=<file>` supplies
//! a synthetic picker result, for working on the composer from Linux.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use jcode_mobile_core::SessionImage;
use jcode_mobile_core::session::VIDEO_TOO_LARGE;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)] // Shared with Media.swift and AndroidServices.java.
pub enum Source {
    Camera = 0,
    Library = 1,
    Files = 2,
}

/// An older computer shares one decoded byte allowance across the draft.
/// Cloud and current computers limit each clip separately. A picker takes a snapshot of its owner's
/// allowance, never the budget of whichever tab is active when it returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VideoBudget {
    PerClip,
    Computer(usize),
}

impl VideoBudget {
    pub(crate) fn for_draft(shared: bool, pending: &[SessionImage]) -> Self {
        if !shared {
            return Self::PerClip;
        }
        Self::Computer(pending.iter().fold(
            jcode_mobile_core::mobile_sync::MAX_ATTACHMENT_BYTES,
            |room, item| room.saturating_sub(item.bytes.len()),
        ))
    }

    pub(crate) fn bytes(self) -> usize {
        match self {
            Self::PerClip => jcode_mobile_core::session::MAX_VIDEO_BYTES,
            Self::Computer(room) => room,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Native composer edit-menu commands, deferred out of UIKit callbacks.
    #[cfg(target_os = "ios")]
    ComposerPaste,
    #[cfg(target_os = "ios")]
    ComposerSelectAll,
    PasteRejected,
    Attachment(SessionImage),
    /// One pick failed. Keep accepting other items until the terminal event.
    Rejected(&'static str),
    /// Every chosen attachment was processed.
    Done,
    Cancelled,
    /// No camera, permission denied, or nothing readable was chosen.
    Unavailable,
}

/// Shared status codes from Media.swift and AndroidServices.java.
#[cfg(any(target_os = "ios", target_os = "android", test))]
pub(crate) fn picker_status(status: i32) -> Event {
    match status {
        1 => Event::Done,
        2 => Event::Cancelled,
        4 => Event::Rejected(VIDEO_TOO_LARGE),
        5 => Event::Rejected(jcode_mobile_core::session::INVALID_VIDEO),
        6 => Event::Rejected(PHOTO_UNREADABLE),
        7 => Event::Rejected("Some items did not fit. Attach up to 4 per message."),
        // 8 carries a named file rather than an error or terminal status.
        9 => Event::Rejected(jcode_mobile_core::session::FILE_TOO_LARGE),
        10 => Event::Rejected("Could not read this file. Try downloading it first."),
        11 => Event::Rejected("Could not record video. Hold a little longer or try the camera button."),
        _ => Event::Unavailable,
    }
}

pub(crate) const PHOTO_UNREADABLE: &str =
    "Could not read this photo. Try another or download it first.";

/// Pass this number all the way through native code. Looking up the current
/// picker *when the callback arrives* can leak a previous capture into a new
/// draft, even after the original account has signed out.
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
// Video taps and native edit actions both run on their owning UI thread.
// An unrelated preview retiring its tab must not revoke this window's tap.
thread_local! {
    static COMPOSER_REVISION: std::cell::Cell<u64> = std::cell::Cell::new(next_request());
}
type Message = (u64, Event);
static TX: Mutex<Option<UnboundedSender<Message>>> = Mutex::new(None);

pub(crate) fn next_request() -> u64 {
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn composer_revision() -> u64 {
    COMPOSER_REVISION.get()
}

pub(crate) fn invalidate_composer() {
    COMPOSER_REVISION.set(next_request());
    crate::composer_clipboard::configure_native_menu(false);
    // The active tab, account or draft is going away. The native close is
    // idempotent, including when the user has already dismissed the player.
    imp::close_video();
}

/// Only hand the player bounded attachment bytes. Never open a chat-supplied
/// path, URL or external player, even in the desktop preview.
pub(crate) fn play_video(clip: &SessionImage) -> Result<(), &'static str> {
    if !clip.is_video() {
        return Err(jcode_mobile_core::session::INVALID_VIDEO);
    }
    clip.validate_attachment()?;
    if imp::play_video(&clip.bytes, &clip.media_type) {
        Ok(())
    } else if cfg!(any(target_os = "ios", target_os = "android")) {
        Err("Could not open this video. Try again or choose another clip.")
    } else {
        Err("Open this video in Jcode on iOS or Android.")
    }
}

/// Channel of picker results. Call once from the app.
pub fn install() -> UnboundedReceiver<Message> {
    let (tx, rx) = unbounded();
    *TX.lock().unwrap() = Some(tx);
    rx
}

pub(crate) fn emit(request: u64, event: Event) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.unbounded_send((request, event));
    }
}

/// No event follows a failed presentation.
pub(crate) fn pick(request: u64, source: Source, limit: usize, budget: VideoBudget) -> bool {
    limit > 0 && imp::pick(request, source, limit, budget)
}

pub(crate) fn cancel_pick(request: u64) {
    #[cfg(target_os = "ios")]
    imp::cancel_pick(request);
    #[cfg(target_os = "android")]
    crate::android_services::cancel_pick(request);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let _ = request;
}

/// Starts the inline camera. Position it with `camera_frame`. Results arrive
/// as the same events as `pick`. Fall back to `pick` when unavailable.
pub(crate) fn camera_open(request: u64, budget: VideoBudget) -> bool {
    *CAMERA_FRAME.lock().unwrap() = None;
    imp::camera_open(request, budget)
}

/// The + tray is not a picker. Never fall back to a system presentation just
/// for opening it, including on older bridges with only the large viewfinder.
pub(crate) fn camera_preview(request: u64) -> bool {
    *CAMERA_FRAME.lock().unwrap() = None;
    #[cfg(target_os = "ios")]
    return imp::camera_preview(request);
    #[cfg(not(target_os = "ios"))]
    imp::camera_open(request, VideoBudget::PerClip)
}

/// Promote this preview, and only this preview, to a single photo request.
pub(crate) fn camera_snapshot(request: u64, _local: bool) -> bool {
    #[cfg(target_os = "ios")]
    return imp::camera_snapshot(request);
    #[cfg(not(target_os = "ios"))]
    {
        // The Linux phone harness can supply a synthetic camera image.
        cfg!(test) || (!cfg!(target_os = "android") && imp::pick(
            request, Source::Camera, 1, VideoBudget::for_draft(_local, &[]),
        ))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Movie {
    Start { max_bytes: usize },
    Finish,
}

/// A single optional bridge entry point handles both ends of the hold. Closing
/// the camera instead of finishing always discards the clip.
pub(crate) fn camera_movie(request: u64, action: Movie) -> Result<(), &'static str> {
    if matches!(action, Movie::Start { max_bytes: 0 }) {
        return Err("No room for video. Remove an attachment first.");
    }
    #[cfg(target_os = "ios")]
    let status = imp::camera_movie(request, action);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let status = i32::from(cfg!(test) || imp::camera_movie(request, action));
    #[cfg(target_os = "android")]
    let status = { let _ = request; 0 };
    match status {
        1 => Ok(()),
        2 => Err("After choosing microphone access, hold again to record."),
        3 => Err("No room for video. Remove an attachment first."),
        _ => Err("Video unavailable. Try the camera button instead."),
    }
}

/// Window rectangle (logical px) the viewfinder covers. A width or height
/// under one pixel hides it without stopping the camera.
pub fn camera_frame(x: f32, y: f32, w: f32, h: f32) {
    let frame = [x.round(), y.round(), w.round(), h.round()];
    let mut last = CAMERA_FRAME.lock().unwrap();
    if *last != Some(frame) {
        *last = Some(frame);
        imp::camera_frame(frame);
    }
}

/// Stops the inline camera. No event follows: the caller already knows.
pub fn camera_close() {
    *CAMERA_FRAME.lock().unwrap() = None;
    imp::camera_close();
}

static CAMERA_FRAME: Mutex<Option<[f32; 4]>> = Mutex::new(None);

/// Decode an upright preview without growing small images. With `into_decoder`
/// we must reserve the output buffer ourselves, just as ImageReader::decode does.
pub(crate) fn decode_photo(bytes: &[u8], max_side: u32) -> Option<image::DynamicImage> {
    use image::ImageDecoder as _;

    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if max_side == 0 || width == 0 || height == 0 {
        return None;
    }
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut photo = image::DynamicImage::from_decoder(decoder).ok()?;
    if width > max_side || height > max_side {
        photo = photo.thumbnail(max_side, max_side);
    }
    // The bound is square, so rotate *after* reducing the image to avoid a
    // second full-resolution bitmap on portrait camera photos.
    photo.apply_orientation(orientation);
    Some(photo)
}

/// The media type gpui can decode for a transcript thumbnail.
pub fn format(media_type: &str) -> Option<gpui::ImageFormat> {
    Some(match media_type.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => gpui::ImageFormat::Jpeg,
        "image/png" => gpui::ImageFormat::Png,
        "image/webp" => gpui::ImageFormat::Webp,
        "image/gif" => gpui::ImageFormat::Gif,
        _ => return None,
    })
}

#[cfg(target_os = "ios")]
pub(crate) use imp::{advance_pick, symbol};

#[cfg(target_os = "android")]
pub(crate) use crate::android_services::{advance_pick, video_sheet};

/// Called on the direct connection's worker. The synchronous bridge writes
/// one bounded, labelled JPEG, never an intermediate URL or a movie copy.
#[cfg(target_os = "ios")]
pub(crate) fn video_sheet(clip: &SessionImage) -> Option<Vec<u8>> {
    use std::ffi::{CString, c_char, c_void};
    type Sheet = unsafe extern "C" fn(*const u8, usize, *const c_char, *mut u8, usize) -> usize;
    static SHEET: std::sync::OnceLock<Option<Sheet>> = std::sync::OnceLock::new();
    // SAFETY: the signature is JcodeBridge's jcode_video_sheet. Both slices
    // and the MIME string remain alive until the synchronous call returns.
    let sample = (*SHEET.get_or_init(|| unsafe {
        Some(std::mem::transmute::<*mut c_void, Sheet>(symbol(c"jcode_video_sheet")?))
    }))?;
    let mime = CString::new(clip.media_type.as_str()).ok()?;
    let mut output = vec![0; jcode_mobile_core::connection::VIDEO_SHEET_MAX_BYTES];
    let len = unsafe {
        sample(clip.bytes.as_ptr(), clip.bytes.len(), mime.as_ptr(), output.as_mut_ptr(), output.len())
    };
    if len == 0 || len > output.len() { return None; }
    output.truncate(len);
    Some(output)
}

#[cfg(target_os = "ios")]
mod imp {
    use super::{Event, Source, emit};
    use jcode_mobile_core::SessionImage;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::OnceLock;

    type Callback = extern "C" fn(u64, i32, *const u8, usize, *const c_char);
    type Pick = unsafe extern "C" fn(u64, i32, i32, Option<Callback>) -> i32;
    type BudgetedPick = unsafe extern "C" fn(u64, i32, i32, usize, Option<Callback>) -> i32;
    type AdvancePick = unsafe extern "C" fn(u64, usize);
    type CancelPick = unsafe extern "C" fn(u64);
    type CameraOpen = unsafe extern "C" fn(u64, Option<Callback>) -> i32;
    type BudgetedCamera = unsafe extern "C" fn(u64, usize, Option<Callback>) -> i32;
    type CameraSnapshot = unsafe extern "C" fn(u64) -> i32;
    type CameraMovie = unsafe extern "C" fn(u64, i64) -> i32;
    type CameraFrame = unsafe extern "C" fn(f64, f64, f64, f64);
    type CameraClose = unsafe extern "C" fn();
    type PlayVideo = unsafe extern "C" fn(*const u8, usize, *const c_char) -> i32;
    type CloseVideo = unsafe extern "C" fn();

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    /// A bridge symbol, or None on an older bundle that lacks it.
    pub(crate) fn symbol(name: &CStr) -> Option<*mut c_void> {
        // SAFETY: plain dynamic lookup. Callers transmute to the Swift signature.
        unsafe {
            let path = c"@executable_path/Frameworks/JcodeBridge.framework/JcodeBridge";
            let handle = dlopen(path.as_ptr(), 1);
            if handle.is_null() {
                return None;
            }
            let symbol = dlsym(handle, name.as_ptr());
            (!symbol.is_null()).then_some(symbol)
        }
    }

    // Require a matched pair, so an older bridge can never leave a video up
    // across a sign-out. Resolve once, not on every tab switch.
    static PLAYER: OnceLock<Option<(PlayVideo, CloseVideo)>> = OnceLock::new();

    pub(super) fn play_video(bytes: &[u8], mime: &str) -> bool {
        // SAFETY: both functions match JcodeBridge/VideoPlayback.swift and
        // are called from the GPUI main thread. The bridge copies synchronously.
        let Some((play, _)) = PLAYER.get_or_init(|| unsafe {
            Some((
                std::mem::transmute::<*mut c_void, PlayVideo>(symbol(c"jcode_play_video")?),
                std::mem::transmute::<*mut c_void, CloseVideo>(symbol(c"jcode_close_video")?),
            ))
        }) else {
            return false;
        };
        let Ok(mime) = std::ffi::CString::new(mime) else { return false };
        unsafe { play(bytes.as_ptr(), bytes.len(), mime.as_ptr()) == 1 }
    }

    pub(super) fn close_video() {
        if let Some(Some((_, close))) = PLAYER.get() {
            // SAFETY: main thread, paired signature as above.
            unsafe { close() }
        }
    }

    pub(super) fn camera_open(request: u64, budget: super::VideoBudget) -> bool {
        if let Some(open) = symbol(c"jcode_camera_open_v3") {
            if symbol(c"jcode_camera_frame").is_none() || symbol(c"jcode_camera_close").is_none() {
                return false;
            }
            // SAFETY: the v3 Swift ABI takes a byte allowance before the callback.
            return unsafe {
                std::mem::transmute::<*mut c_void, BudgetedCamera>(open)(
                    request, budget.bytes(), Some(on_media),
                ) == 1
            };
        }
        open_viewfinder(request, c"jcode_camera_open_v2")
    }

    pub(super) fn camera_preview(request: u64) -> bool {
        symbol(c"jcode_camera_snapshot").is_some()
            && open_viewfinder(request, c"jcode_camera_preview")
    }

    pub(super) fn camera_snapshot(request: u64) -> bool {
        let Some(capture) = symbol(c"jcode_camera_snapshot") else { return false };
        // SAFETY: InlineCamera.swift checks the active UInt64 token on the main thread.
        unsafe { std::mem::transmute::<*mut c_void, CameraSnapshot>(capture)(request) == 1 }
    }

    pub(super) fn camera_movie(request: u64, action: super::Movie) -> i32 {
        let Some(record) = symbol(c"jcode_camera_movie") else { return 0 };
        let limit = match action {
            super::Movie::Start { max_bytes } => max_bytes as i64,
            super::Movie::Finish => 0,
        };
        // SAFETY: main-thread call to InlineCamera.swift, UInt64 request and Int64 byte limit.
        unsafe { std::mem::transmute::<*mut c_void, CameraMovie>(record)(request, limit) }
    }

    fn open_viewfinder(request: u64, name: &CStr) -> bool {
        // The frame and close calls must exist too, or the view could never
        // be placed or dismissed.
        if symbol(c"jcode_camera_frame").is_none() || symbol(c"jcode_camera_close").is_none() {
            return false;
        }
        let Some(open) = symbol(name) else {
            return false;
        };
        // SAFETY: signatures match ios-ext/Sources/JcodeBridge/InlineCamera.swift.
        // Called on the main thread.
        unsafe {
            std::mem::transmute::<*mut c_void, CameraOpen>(open)(request, Some(on_media)) == 1
        }
    }

    pub(super) fn camera_frame(f: [f32; 4]) {
        if let Some(frame) = symbol(c"jcode_camera_frame") {
            // SAFETY: as above.
            unsafe {
                std::mem::transmute::<*mut c_void, CameraFrame>(frame)(
                    f[0] as f64,
                    f[1] as f64,
                    f[2] as f64,
                    f[3] as f64,
                )
            }
        }
    }

    pub(super) fn camera_close() {
        if let Some(close) = symbol(c"jcode_camera_close") {
            // SAFETY: as above.
            unsafe { std::mem::transmute::<*mut c_void, CameraClose>(close)() }
        }
    }

    fn picker() -> Option<Pick> {
        static P: OnceLock<Option<Pick>> = OnceLock::new();
        // SAFETY: the symbol is a C function with exactly this signature
        // (ios-ext/Sources/JcodeBridge/Media.swift).
        *P.get_or_init(|| unsafe {
            let path = c"@executable_path/Frameworks/JcodeBridge.framework/JcodeBridge";
            let handle = dlopen(path.as_ptr(), 1);
            if handle.is_null() {
                return None;
            }
            let symbol = dlsym(handle, c"jcode_media_pick_v2".as_ptr());
            (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, Pick>(symbol))
        })
    }

    pub(super) fn cancel_pick(request: u64) {
        if let Some(cancel) = symbol(c"jcode_media_cancel") {
            // SAFETY: Media.swift takes one UInt64 and is called on the main thread.
            unsafe { std::mem::transmute::<*mut c_void, CancelPick>(cancel)(request) }
        }
    }

    extern "C" fn on_media(
        request: u64,
        status: i32,
        bytes: *const u8,
        len: usize,
        media_type: *const c_char,
    ) {
        if status == 8 {
            // A document carries its display name instead of a MIME type.
            if len > jcode_mobile_core::session::MAX_FILE_BYTES {
                return emit(request, super::picker_status(9));
            }
            if media_type.is_null() || (len != 0 && bytes.is_null()) {
                return emit(request, super::picker_status(10));
            }
            // SAFETY: both buffers are borrowed for the duration of this call.
            let name = unsafe { CStr::from_ptr(media_type) }.to_string_lossy();
            let data = if len == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
            };
            return emit(request, Event::Attachment(SessionImage::file(&name, data)));
        }
        if status != 0 {
            return emit(request, super::picker_status(status));
        }
        let media_type = if media_type.is_null() {
            "image/jpeg".into()
        } else {
            // SAFETY: the bridge passes a C string valid for this call.
            unsafe { CStr::from_ptr(media_type) }
                .to_string_lossy()
                .into_owned()
        };
        if bytes.is_null() || len == 0 || len > SessionImage::byte_limit(&media_type) {
            return emit(request, Event::Rejected("Could not attach this file."));
        }
        // SAFETY: Swift keeps `bytes[..len]` alive for this call. Copy now.
        let data = unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec();
        emit(
            request,
            Event::Attachment(SessionImage::from_picker(media_type, data)),
        );
    }

    fn ordered_picker() -> Option<(BudgetedPick, AdvancePick)> {
        static PAIR: OnceLock<Option<(BudgetedPick, AdvancePick)>> = OnceLock::new();
        // SAFETY: both signatures match Media.swift. Never start a v4 batch
        // that the app cannot advance after handling a result.
        *PAIR.get_or_init(|| unsafe {
            Some((
                std::mem::transmute::<*mut c_void, BudgetedPick>(symbol(c"jcode_media_pick_v4")?),
                std::mem::transmute::<*mut c_void, AdvancePick>(symbol(c"jcode_media_pick_next")?),
            ))
        })
    }

    pub(crate) fn advance_pick(request: u64, budget: super::VideoBudget) {
        if let Some((_, next)) = ordered_picker() {
            // SAFETY: on the GPUI main thread, with the originating request.
            unsafe { next(request, budget.bytes()) }
        }
    }

    pub(super) fn pick(request: u64, source: Source, limit: usize, budget: super::VideoBudget) -> bool {
        let limit = limit.min(i32::MAX as usize) as i32;
        if let Some((pick, _)) = ordered_picker() {
            // SAFETY: paired Swift ABI above. Do not retry after a failed presentation.
            return unsafe { pick(request, source as i32, limit, budget.bytes(), Some(on_media)) == 1 };
        }
        let Some(pick) = picker() else { return false };
        // SAFETY: called on the main thread, as UIKit presentation requires.
        unsafe { pick(request, source as i32, limit, Some(on_media)) == 1 }
    }
}

#[cfg(target_os = "android")]
mod imp {
    pub(super) use crate::android_services::{close_video, play_video};

    pub(super) fn pick(request: u64, source: super::Source, limit: usize, budget: super::VideoBudget) -> bool {
        crate::android_services::pick(request, source, limit, budget)
    }

    // Android keeps the system camera activity.
    pub(super) fn camera_open(_: u64, _: super::VideoBudget) -> bool {
        false
    }
    pub(super) fn camera_frame(_: [f32; 4]) {}
    pub(super) fn camera_close() {}
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod imp {
    use super::{Event, Source, emit};
    use jcode_mobile_core::SessionImage;

    pub(super) fn play_video(_: &[u8], _: &str) -> bool {
        false
    }
    pub(super) fn close_video() {}

    /// The preview has no camera. `JCODE_MOBILE_INLINE_CAMERA` (and tests)
    /// lay out the viewfinder slot so the composer can be worked on.
    pub(super) fn camera_open(_: u64, _: super::VideoBudget) -> bool {
        cfg!(test) || std::env::var_os("JCODE_MOBILE_INLINE_CAMERA").is_some()
    }
    pub(super) fn camera_frame(_: [f32; 4]) {}
    pub(super) fn camera_close() {}

    pub(super) fn read_file(path: &std::path::Path, source: Source) -> Event {
        use std::io::Read;
        use jcode_mobile_core::session::{MAX_FILE_BYTES, FILE_TOO_LARGE};
        let media_type = match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("mp4" | "m4v") => "video/mp4",
            Some("webm") => "video/webm",
            Some("mov") => "video/quicktime",
            Some("png") => "image/png",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            Some("jpg" | "jpeg") => "image/jpeg",
            _ if source == Source::Files => {
                let Ok(file) = std::fs::File::open(path) else { return Event::Unavailable };
                let mut bytes = Vec::new();
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                return match file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes) {
                    Ok(n) if n > MAX_FILE_BYTES => Event::Rejected(FILE_TOO_LARGE),
                    Ok(_) => Event::Attachment(SessionImage::file(&name, bytes)),
                    Err(_) => Event::Unavailable,
                };
            }
            _ => return Event::Rejected("Choose a photo or an MP4, MOV or WebM video."),
        };
        let limit = SessionImage::byte_limit(media_type);
        let mut bytes = Vec::new();
        let Ok(file) = std::fs::File::open(path) else {
            return Event::Unavailable;
        };
        match file.take(limit as u64 + 1).read_to_end(&mut bytes) {
            Ok(n) if n > limit && media_type.starts_with("video/") => {
                Event::Rejected(super::VIDEO_TOO_LARGE)
            }
            Ok(n) if n > 0 && n <= limit => Event::Attachment(SessionImage::new(media_type, bytes)),
            _ => Event::Unavailable,
        }
    }

    pub(super) fn prepare_file(path: &std::path::Path, source: Source, local: bool) -> Event {
        match read_file(path, source) {
            Event::Attachment(photo) if photo.is_photo() => {
                if local {
                    return crate::composer_clipboard::bounded_photo(&photo.bytes)
                        .map(Event::Attachment)
                        .unwrap_or(Event::Rejected(super::PHOTO_UNREADABLE));
                }
                if image::guess_format(&photo.bytes)
                    .is_ok_and(|format| format.to_mime_type() == photo.media_type)
                    && super::decode_photo(&photo.bytes, 384).is_some()
                {
                    Event::Attachment(photo)
                } else {
                    Event::Rejected(super::PHOTO_UNREADABLE)
                }
            }
            event => event,
        }
    }

    pub(super) fn camera_movie(request: u64, action: super::Movie) -> bool {
        let Some(path) = std::env::var_os("JCODE_MOBILE_INLINE_VIDEO") else { return false };
        if matches!(action, super::Movie::Finish) {
            std::thread::spawn(move || {
                let event = match read_file(path.as_ref(), Source::Camera) {
                    Event::Attachment(item) if !item.is_video() => {
                        Event::Rejected(jcode_mobile_core::session::INVALID_VIDEO)
                    }
                    event => event,
                };
                let done = !matches!(event, Event::Unavailable);
                emit(request, event);
                if done { emit(request, Event::Done); }
            });
        }
        true
    }

    pub(super) fn pick(request: u64, source: Source, _: usize, budget: super::VideoBudget) -> bool {
        let local = matches!(budget, super::VideoBudget::Computer(_));
        let Some(path) = std::env::var_os("JCODE_MOBILE_ATTACH") else {
            return false;
        };
        let path = std::path::PathBuf::from(path);
        std::thread::spawn(move || {
            let result = prepare_file(&path, source, local);
            let done = !matches!(result, Event::Unavailable);
            emit(request, result);
            if done {
                emit(request, Event::Done);
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_budget_is_per_cloud_clip_or_the_remaining_decoded_computer_draft() {
        use jcode_mobile_core::{mobile_sync::MAX_ATTACHMENT_BYTES, session::MAX_VIDEO_BYTES};
        let mut pending = vec![
            SessionImage::new("image/jpeg", vec![3; 1000]),
            SessionImage::file("note.txt", vec![4; 11]),
            SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]),
        ];
        assert_eq!(VideoBudget::for_draft(false, &pending).bytes(), MAX_VIDEO_BYTES);
        let room = VideoBudget::for_draft(true, &pending).bytes();
        assert_eq!(room, MAX_ATTACHMENT_BYTES - 1015);
        pending.push(SessionImage::new("image/jpeg", vec![5; room]));
        assert_eq!(VideoBudget::for_draft(true, &pending).bytes(), 0);
        pending.push(pending[0].clone());
        assert_eq!(VideoBudget::for_draft(true, &pending).bytes(), 0);
        assert_eq!(VideoBudget::for_draft(false, &pending).bytes(), MAX_VIDEO_BYTES);
        assert_eq!(VideoBudget::for_draft(true, &[]).bytes(), MAX_ATTACHMENT_BYTES);
        assert!(!pick(1, Source::Library, 0, VideoBudget::PerClip));
    }

    #[test]
    fn playback_rechecks_type_size_and_container_before_native_dispatch() {
        use jcode_mobile_core::session::{INVALID_VIDEO, MAX_VIDEO_BYTES};
        for mime in ["video/other", "video/webm", "video/mp4", "video/quicktime", "image/png"] {
            let item = SessionImage::new(mime, b"file:///not-a-movie".to_vec());
            assert_eq!(play_video(&item), Err(INVALID_VIDEO));
        }
        let over = SessionImage::new("video/mp4", vec![0; MAX_VIDEO_BYTES + 1]);
        assert_eq!(play_video(&over), Err(VIDEO_TOO_LARGE));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn video_taps_are_revoked_by_their_own_ui_not_a_parallel_preview() {
        let tapped = composer_revision();
        std::thread::spawn(invalidate_composer).join().unwrap();
        assert_eq!(composer_revision(), tapped);
        invalidate_composer();
        assert_ne!(composer_revision(), tapped);
    }

    #[test]
    fn only_decodable_media_types_get_a_thumbnail_format() {
        assert_eq!(format("image/jpeg"), Some(gpui::ImageFormat::Jpeg));
        assert_eq!(format(" IMAGE/PNG "), Some(gpui::ImageFormat::Png));
        assert_eq!(format("image/heic"), None);
        assert_eq!(format("application/pdf"), None);
        assert_eq!(format("video/mp4"), None);
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn preview_picker_normalizes_local_photos_and_rejects_corrupt_cloud_files() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!("jcode-photo-{}.PNG", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(24, 12)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        file.write_all(encoded.get_ref()).unwrap();
        let cloud = imp::prepare_file(&path, Source::Library, false);
        let local = imp::prepare_file(&path, Source::Library, true);
        file.set_len(4).unwrap();
        let corrupt = imp::prepare_file(&path, Source::Library, false);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            cloud,
            Event::Attachment(SessionImage::new("image/png", encoded.into_inner()))
        );
        let Event::Attachment(photo) = local else {
            panic!("photo rejected")
        };
        assert_eq!(photo.media_type, "image/jpeg");
        assert!(photo.bytes.len() <= crate::composer_clipboard::MAX_PHOTO_BYTES);
        assert_eq!(corrupt, Event::Rejected(PHOTO_UNREADABLE));
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn only_the_files_picker_accepts_arbitrary_data_and_bounds_the_read() {
        use std::io::Write;
        use jcode_mobile_core::session::MAX_FILE_BYTES;
        let name = format!("jcode-picker-{}.dat", std::process::id());
        let path = std::env::temp_dir().join(&name);
        let mut file = std::fs::File::create_new(&path).unwrap();
        file.write_all(&[255, 0, 123]).unwrap();
        for source in [Source::Camera, Source::Library] {
            assert!(matches!(imp::prepare_file(&path, source, false), Event::Rejected(_)));
        }
        for local in [true, false] {
            assert_eq!(imp::prepare_file(&path, Source::Files, local),
                Event::Attachment(SessionImage::file(&name, vec![255, 0, 123])));
        }
        file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
        let oversized = imp::prepare_file(&path, Source::Files, false);
        std::fs::remove_file(path).unwrap();
        assert_eq!(oversized, picker_status(9));
        assert!(matches!(picker_status(10), Event::Rejected(_)));
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn preview_picker_returns_original_video_and_rejects_oversize_files() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("jcode-video-{}.MOV", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        let bytes = b"\0\0\0\x18ftypqt  \0\0\0\0qt  qt  ";
        file.write_all(bytes).unwrap();
        let result = imp::read_file(&path, Source::Camera);
        file.set_len(jcode_mobile_core::session::MAX_VIDEO_BYTES as u64 + 1)
            .unwrap();
        let oversized = imp::read_file(&path, Source::Files);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            result,
            Event::Attachment(SessionImage::new("video/quicktime", bytes.to_vec()))
        );
        assert_eq!(oversized, Event::Rejected(VIDEO_TOO_LARGE));
    }
}

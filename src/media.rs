//! Photo and video attachments from the camera, photo library or files.
//!
//! UIKit owns both pickers, so `JcodeBridge.framework` (ios-ext/, Media.swift)
//! presents them and hands back upright scaled JPEGs or original video bytes.
//! The bridge is loaded with `dlopen`, so an older bundle without
//! the media symbols degrades to "unavailable" instead of failing to launch.
//!
//! Android uses the system document picker and external camera, delivering
//! bounded JPEGs and videos through the JNI service bridge. Temporary camera
//! output is removed after delivery or cancellation.
//!
//! The desktop preview has no picker. `JCODE_MOBILE_ATTACH=<media file>` makes
//! either source deliver that file, for working on the composer from Linux.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use jcode_mobile_core::SessionImage;
use jcode_mobile_core::session::VIDEO_TOO_LARGE;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Camera,
    Library,
    #[cfg(target_os = "ios")]
    Files,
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
        _ => Event::Unavailable,
    }
}

pub(crate) const PHOTO_UNREADABLE: &str =
    "Could not read this photo. Try another or download it first.";

/// Pass this number all the way through native code. Looking up the current
/// picker *when the callback arrives* can leak a previous capture into a new
/// draft, even after the original account has signed out.
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
static COMPOSER_REVISION: AtomicU64 = AtomicU64::new(1);
type Message = (u64, Event);
static TX: Mutex<Option<UnboundedSender<Message>>> = Mutex::new(None);

pub(crate) fn next_request() -> u64 {
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn composer_revision() -> u64 {
    COMPOSER_REVISION.load(Ordering::Relaxed)
}

pub(crate) fn invalidate_composer() {
    COMPOSER_REVISION.fetch_add(1, Ordering::Relaxed);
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
pub fn pick(request: u64, source: Source, limit: usize, local: bool) -> bool {
    imp::pick(request, source, limit.max(1), local)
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
pub fn camera_open(request: u64) -> bool {
    *CAMERA_FRAME.lock().unwrap() = None;
    imp::camera_open(request)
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
pub(crate) use imp::symbol;

#[cfg(target_os = "ios")]
mod imp {
    use super::{Event, Source, emit};
    use jcode_mobile_core::SessionImage;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::OnceLock;

    type Callback = extern "C" fn(u64, i32, *const u8, usize, *const c_char);
    type Pick = unsafe extern "C" fn(u64, i32, i32, Option<Callback>) -> i32;
    type CancelPick = unsafe extern "C" fn(u64);
    type CameraOpen = unsafe extern "C" fn(u64, Option<Callback>) -> i32;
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

    pub(super) fn camera_open(request: u64) -> bool {
        // The frame and close calls must exist too, or the view could never
        // be placed or dismissed.
        if symbol(c"jcode_camera_frame").is_none() || symbol(c"jcode_camera_close").is_none() {
            return false;
        }
        let Some(open) = symbol(c"jcode_camera_open_v2") else {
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
            Event::Attachment(SessionImage::new(media_type, data)),
        );
    }

    pub(super) fn pick(request: u64, source: Source, limit: usize, _local: bool) -> bool {
        let Some(pick) = picker() else { return false };
        let source = match source {
            Source::Camera => 0,
            Source::Library => 1,
            Source::Files => 2,
        };
        // SAFETY: called on the main thread, as UIKit presentation requires.
        unsafe {
            pick(
                request,
                source,
                limit.min(i32::MAX as usize) as i32,
                Some(on_media),
            ) == 1
        }
    }
}

#[cfg(target_os = "android")]
mod imp {
    pub(super) use crate::android_services::{close_video, play_video};

    pub(super) fn pick(request: u64, source: super::Source, limit: usize, local: bool) -> bool {
        crate::android_services::pick(request, source == super::Source::Camera, limit, local)
    }

    // Android keeps the system camera activity.
    pub(super) fn camera_open(_: u64) -> bool {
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
    pub(super) fn camera_open(_: u64) -> bool {
        cfg!(test) || std::env::var_os("JCODE_MOBILE_INLINE_CAMERA").is_some()
    }
    pub(super) fn camera_frame(_: [f32; 4]) {}
    pub(super) fn camera_close() {}

    pub(super) fn read_file(path: &std::path::Path) -> Event {
        use std::io::Read;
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

    pub(super) fn prepare_file(path: &std::path::Path, local: bool) -> Event {
        match read_file(path) {
            Event::Attachment(photo) if !photo.is_video() => {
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

    pub(super) fn pick(request: u64, _: Source, _: usize, local: bool) -> bool {
        let Some(path) = std::env::var_os("JCODE_MOBILE_ATTACH") else {
            return false;
        };
        let path = std::path::PathBuf::from(path);
        std::thread::spawn(move || {
            let result = prepare_file(&path, local);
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
    fn playback_rechecks_type_size_and_container_before_native_dispatch() {
        use jcode_mobile_core::session::{INVALID_VIDEO, MAX_VIDEO_BYTES};
        for mime in ["video/other", "video/webm", "video/mp4", "video/quicktime", "image/png"] {
            let item = SessionImage::new(mime, b"file:///not-a-movie".to_vec());
            assert_eq!(play_video(&item), Err(INVALID_VIDEO));
        }
        let over = SessionImage::new("video/mp4", vec![0; MAX_VIDEO_BYTES + 1]);
        assert_eq!(play_video(&over), Err(VIDEO_TOO_LARGE));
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
        let cloud = imp::prepare_file(&path, false);
        let local = imp::prepare_file(&path, true);
        file.set_len(4).unwrap();
        let corrupt = imp::prepare_file(&path, false);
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
    fn preview_picker_returns_original_video_and_rejects_oversize_files() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("jcode-video-{}.MOV", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        let bytes = b"\0\0\0\x18ftypqt  \0\0\0\0qt  qt  ";
        file.write_all(bytes).unwrap();
        let result = imp::read_file(&path);
        file.set_len(jcode_mobile_core::session::MAX_VIDEO_BYTES as u64 + 1)
            .unwrap();
        let oversized = imp::read_file(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            result,
            Event::Attachment(SessionImage::new("video/quicktime", bytes.to_vec()))
        );
        assert_eq!(oversized, Event::Rejected(VIDEO_TOO_LARGE));
    }
}

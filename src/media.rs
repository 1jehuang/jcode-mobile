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
        _ => Event::Unavailable,
    }
}

static TX: Mutex<Option<UnboundedSender<Event>>> = Mutex::new(None);

/// Channel of picker results. Call once from the app.
pub fn install() -> UnboundedReceiver<Event> {
    let (tx, rx) = unbounded();
    *TX.lock().unwrap() = Some(tx);
    rx
}

pub(crate) fn emit(event: Event) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(event);
    }
}

/// Presents the picker for `source`, allowing up to `limit` items. Returns
/// false when nothing could be presented. No event follows in that case.
pub fn pick(source: Source, limit: usize) -> bool {
    imp::pick(source, limit.max(1))
}

/// Starts the inline camera: a live viewfinder laid over part of the app
/// rather than a full-screen picker, so the chat stays visible. Position it
/// with `camera_frame`. Results arrive as the same events as `pick`. Returns
/// false when there is no inline camera here (use `pick` instead).
pub fn camera_open() -> bool {
    *CAMERA_FRAME.lock().unwrap() = None;
    imp::camera_open()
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
mod imp {
    use super::{Event, Source, emit};
    use jcode_mobile_core::SessionImage;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::OnceLock;

    type Callback = extern "C" fn(i32, *const u8, usize, *const c_char);
    type Pick = unsafe extern "C" fn(i32, i32, Option<Callback>) -> i32;
    type CameraOpen = unsafe extern "C" fn(Option<Callback>) -> i32;
    type CameraFrame = unsafe extern "C" fn(f64, f64, f64, f64);
    type CameraClose = unsafe extern "C" fn();

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    /// A bridge symbol, or None on an older bundle that lacks it.
    fn symbol(name: &CStr) -> Option<*mut c_void> {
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

    pub(super) fn camera_open() -> bool {
        // The frame and close calls must exist too, or the view could never
        // be placed or dismissed.
        if symbol(c"jcode_camera_frame").is_none() || symbol(c"jcode_camera_close").is_none() {
            return false;
        }
        let Some(open) = symbol(c"jcode_camera_open") else { return false };
        // SAFETY: signatures match ios-ext/Sources/JcodeBridge/InlineCamera.swift.
        // Called on the main thread.
        unsafe { std::mem::transmute::<*mut c_void, CameraOpen>(open)(Some(on_media)) == 1 }
    }

    pub(super) fn camera_frame(f: [f32; 4]) {
        if let Some(frame) = symbol(c"jcode_camera_frame") {
            // SAFETY: as above.
            unsafe {
                std::mem::transmute::<*mut c_void, CameraFrame>(frame)(f[0] as f64, f[1] as f64, f[2] as f64, f[3] as f64)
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
            let symbol = dlsym(handle, c"jcode_media_pick".as_ptr());
            (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, Pick>(symbol))
        })
    }

    extern "C" fn on_media(status: i32, bytes: *const u8, len: usize, media_type: *const c_char) {
        if status != 0 {
            return emit(super::picker_status(status));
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
            return emit(Event::Rejected("Could not attach this file."));
        }
        // SAFETY: Swift keeps `bytes[..len]` alive for this call. Copy now.
        let data = unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec();
        emit(Event::Attachment(SessionImage::new(media_type, data)));
    }

    pub(super) fn pick(source: Source, limit: usize) -> bool {
        let Some(pick) = picker() else { return false };
        let source = match source {
            Source::Camera => 0,
            Source::Library => 1,
            Source::Files => 2,
        };
        // SAFETY: called on the main thread, as UIKit presentation requires.
        unsafe { pick(source, limit.min(i32::MAX as usize) as i32, Some(on_media)) == 1 }
    }
}

#[cfg(target_os = "android")]
mod imp {
    pub(super) fn pick(source: super::Source, limit: usize) -> bool {
        crate::android_services::pick(source == super::Source::Camera, limit)
    }

    // Android keeps the system camera activity.
    pub(super) fn camera_open() -> bool { false }
    pub(super) fn camera_frame(_: [f32; 4]) {}
    pub(super) fn camera_close() {}
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod imp {
    use super::{Event, Source, emit};
    use jcode_mobile_core::SessionImage;

    /// The preview has no camera. `JCODE_MOBILE_INLINE_CAMERA` (and tests)
    /// lay out the viewfinder slot so the composer can be worked on.
    pub(super) fn camera_open() -> bool {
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

    pub(super) fn pick(_: Source, _: usize) -> bool {
        let Some(path) = std::env::var_os("JCODE_MOBILE_ATTACH") else {
            return false;
        };
        let result = read_file(std::path::Path::new(&path));
        let done = !matches!(result, Event::Unavailable);
        emit(result);
        if done {
            emit(Event::Done);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

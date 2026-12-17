//! Composer clipboard policy. UIKit supplies its native gestures and menu,
//! while both platforms dispatch the same Rust Paste and Select All behavior.
use gpui::App;
use jcode_mobile_core::SessionImage;

pub(crate) const MAX_PHOTO_BYTES: usize = 240 * 1024;

pub(crate) enum Content {
    Text(String),
    Image(SessionImage),
}

pub(crate) fn read(cx: &mut App) -> Option<Content> {
    #[cfg(target_os = "ios")]
    {
        let _ = cx;
        native::read()
    }
    #[cfg(not(target_os = "ios"))]
    {
        let item = cx.read_from_clipboard()?;
        // A copied photo may also carry its filename or URL. Prefer the photo.
        let mut images = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                gpui::ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
            .peekable();
        if images.peek().is_some() {
            if let Some(photo) = images.find_map(|image| bounded_photo(image.bytes())) {
                return Some(Content::Image(photo));
            }
            reject_photo();
            return None;
        }
        item.text().map(Content::Text)
    }
}

fn reject_photo() {
    crate::media::emit(
        crate::media::composer_revision(),
        crate::media::Event::PasteRejected,
    );
}

/// Match Media.swift's 1440px/240KiB camera budget, with bounded decode memory.
#[cfg(not(target_os = "ios"))]
pub(crate) fn bounded_photo(bytes: &[u8]) -> Option<SessionImage> {
    let decoded = crate::media::decode_photo(bytes, 1440)?;
    let mut current =
        if decoded.color().has_alpha() {
            // Dropping alpha directly turns transparent pixels black and exposes
            // hidden RGB data. Composite on white like the native camera encoder.
            let rgba = decoded.into_rgba8();
            image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
                let [r, g, b, a] = rgba.get_pixel(x, y).0;
                let alpha = u16::from(a);
                image::Rgb([r, g, b].map(|value| {
                    ((u16::from(value) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
                }))
            })
        } else {
            decoded.into_rgb8()
        };
    for _ in 0..6 {
        for quality in [78, 58, 45] {
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&current)
                .ok()?;
            if bytes.len() <= MAX_PHOTO_BYTES {
                return Some(SessionImage::new("image/jpeg", bytes));
            }
        }
        let width = (current.width() * 3 / 4).max(1);
        let height = (current.height() * 3 / 4).max(1);
        current = image::imageops::resize(
            &current,
            width,
            height,
            image::imageops::FilterType::Triangle,
        );
    }
    None
}

pub(crate) fn configure_native_menu(enabled: bool) {
    #[cfg(target_os = "ios")]
    native::configure(enabled);
    #[cfg(not(target_os = "ios"))]
    let _ = enabled;
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use super::*;

    #[test]
    fn composer_clipboard_rejects_invalid_images() {
        assert!(bounded_photo(b"not an encoded photo").is_none());
        assert!(bounded_photo(&[]).is_none());
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8193, 1)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        assert!(bounded_photo(encoded.get_ref()).is_none());
    }

    #[test]
    fn composer_clipboard_flattens_transparency_without_upscaling() {
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(11, 7)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let photo = bounded_photo(encoded.get_ref()).unwrap();
        let decoded = image::load_from_memory(&photo.bytes).unwrap().into_rgb8();
        assert_eq!(decoded.dimensions(), (11, 7));
        assert!(decoded.as_raw().iter().all(|&channel| channel >= 250));
    }

    #[test]
    fn composer_clipboard_bakes_in_portrait_exif_orientation() {
        use image::ImageEncoder as _;

        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        // Little-endian TIFF with one orientation tag (6 = rotate 90 degrees).
        encoder
            .set_exif_metadata(vec![
                73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
            ])
            .unwrap();
        encoder.encode_image(&image::RgbImage::new(32, 12)).unwrap();
        let photo = bounded_photo(&bytes).unwrap();
        let decoded = image::load_from_memory(&photo.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (12, 32));
    }

    #[test]
    fn composer_clipboard_noisy_photo_obeys_camera_budget() {
        let mut seed = 1u32;
        let pixels = image::RgbImage::from_fn(1800, 1800, |_, _| {
            let mut color = [0; 3];
            for channel in &mut color {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *channel = seed as u8;
            }
            image::Rgb(color)
        });
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let photo = bounded_photo(encoded.get_ref()).unwrap();
        assert!(photo.bytes.len() <= MAX_PHOTO_BYTES);
        let decoded = image::load_from_memory(&photo.bytes).unwrap();
        assert!(decoded.width() <= 1440 && decoded.height() <= 1440);
    }
}

#[cfg(target_os = "ios")]
mod native {
    use super::*;
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;

    type EditCallback = extern "C" fn(i32);
    type Configure = unsafe extern "C" fn(i32, Option<EditCallback>);
    type ReadCallback = extern "C" fn(*mut c_void, i32, *const u8, usize);
    type Read = unsafe extern "C" fn(*mut c_void, Option<ReadCallback>) -> i32;

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    fn symbols() -> Option<(Configure, Read)> {
        static SYMBOLS: OnceLock<Option<(Configure, Read)>> = OnceLock::new();
        // SAFETY: these signatures match the synchronous C exports in Media.swift.
        *SYMBOLS.get_or_init(|| unsafe {
            let handle = dlopen(
                c"@executable_path/Frameworks/JcodeBridge.framework/JcodeBridge".as_ptr(),
                1,
            );
            if handle.is_null() {
                return None;
            }
            let configure = dlsym(handle, c"jcode_composer_menu".as_ptr());
            let read = dlsym(handle, c"jcode_clipboard_read".as_ptr());
            if configure.is_null() || read.is_null() {
                return None;
            }
            Some((
                std::mem::transmute::<*mut c_void, Configure>(configure),
                std::mem::transmute::<*mut c_void, Read>(read),
            ))
        })
    }

    extern "C" fn on_edit(action: i32) {
        let event = match action {
            0 => crate::media::Event::ComposerPaste,
            1 => crate::media::Event::ComposerSelectAll,
            _ => return,
        };
        crate::media::emit(crate::media::composer_revision(), event);
    }

    pub(super) fn configure(enabled: bool) {
        if let Some((configure, _)) = symbols() {
            // SAFETY: render runs on UIKit's main thread. No clipboard is read here.
            unsafe { configure(i32::from(enabled), Some(on_edit)) }
        }
    }

    extern "C" fn on_read(context: *mut c_void, kind: i32, bytes: *const u8, len: usize) {
        if context.is_null() || bytes.is_null() {
            return;
        }
        // SAFETY: Swift calls synchronously and keeps the byte buffer alive until
        // return. `context` points to read()'s stack slot throughout that call.
        let result = unsafe { &mut *context.cast::<Option<Content>>() };
        let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
        *result = match kind {
            0 if len > 0 && len <= MAX_PHOTO_BYTES => Some(Content::Image(SessionImage::new(
                "image/jpeg",
                bytes.to_vec(),
            ))),
            1 => String::from_utf8(bytes.to_vec()).ok().map(Content::Text),
            _ => None,
        };
    }

    pub(super) fn read() -> Option<Content> {
        let (_, read) = symbols()?;
        let mut result: Option<Content> = None;
        // SAFETY: main-thread synchronous callback, never retained by Swift.
        let status = unsafe { read((&mut result as *mut Option<Content>).cast(), Some(on_read)) };
        if status < 0 {
            reject_photo();
        }
        result
    }
}

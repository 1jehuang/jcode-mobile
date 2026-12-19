//! Only a bounded bitmap may return from the isolated view. There is no
//! JavaScript-to-app interface. The payload is always generated in Rust.
use futures::channel::oneshot;

#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    };

    type Sender = oneshot::Sender<Vec<u8>>;
    static PENDING: LazyLock<Mutex<HashMap<u64, Sender>>> = LazyLock::new(Default::default);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    pub const MAX_FRAME: usize = 2 * 1024 * 1024;

    pub fn snapshot(payload: &str) -> Option<oneshot::Receiver<Vec<u8>>> {
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        let (send, receive) = oneshot::channel();
        {
            let mut work = PENDING.lock().ok()?;
            if work.len() >= 3 {
                return None;
            }
            work.insert(request, send);
        }
        if !platform::open(request, payload) {
            finish(request, None);
        }
        Some(receive)
    }
    pub fn finish(request: u64, pixels: Option<Vec<u8>>) {
        let sender = PENDING.lock().ok().and_then(|mut map| map.remove(&request));
        if let (Some(sender), Some(bytes)) = (sender, pixels) {
            let _ = sender.send(bytes);
        }
    }
    pub fn show(payload: &str) -> bool {
        platform::open(0, payload)
    }
    pub fn available() -> bool {
        platform::available()
    }

    #[cfg(target_os = "ios")]
    mod platform {
        use super::*;
        use std::ffi::c_void;
        use std::sync::OnceLock;
        type Callback = extern "C" fn(u64, *const u8, usize);
        type Open = unsafe extern "C" fn(u64, *const u8, usize, Callback) -> i32;

        fn bridge() -> Option<Open> {
            static API: OnceLock<Option<Open>> = OnceLock::new();
            *API.get_or_init(|| {
                let ptr = crate::media::symbol(c"jcode_inline_html_v1")?;
                // SAFETY: the versioned entry point in InlineHTML.swift has
                // exactly this C ABI and copies the bytes before returning.
                Some(unsafe { std::mem::transmute::<*mut c_void, Open>(ptr) })
            })
        }
        pub fn available() -> bool {
            bridge().is_some()
        }
        pub fn open(id: u64, text: &str) -> bool {
            bridge().is_some_and(|call| unsafe { call(id, text.as_ptr(), text.len(), result) == 1 })
        }
        extern "C" fn result(id: u64, data: *const u8, len: usize) {
            let pixels = (!data.is_null() && (1..=MAX_FRAME).contains(&len)).then(|| {
                // SAFETY: Swift retains the Data for the duration of this callback.
                unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
            });
            finish(id, pixels);
        }
    }

    #[cfg(target_os = "android")]
    mod platform {
        use super::*;
        use jni::{
            JNIEnv,
            objects::{JByteArray, JObject},
        };
        pub fn available() -> bool {
            crate::android_services::call_bool("supportsInlineHtml", "")
        }
        pub fn open(id: u64, text: &str) -> bool {
            crate::android_services::call_bool("inlineHtml", &format!("{id}\n{text}"))
        }
        #[unsafe(no_mangle)]
        pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeHtmlFrame(
            env: JNIEnv,
            _: JObject,
            id: i64,
            data: JByteArray,
        ) {
            let frame = (!data.is_null())
                .then(|| env.get_array_length(&data).ok())
                .flatten()
                .filter(|n| (1..=MAX_FRAME).contains(&(*n as usize)))
                .and_then(|_| env.convert_byte_array(&data).ok());
            finish(id as u64, frame);
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) use mobile::{available, show, snapshot};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn available() -> bool {
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn show(_: &str) -> bool {
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn snapshot(_: &str) -> Option<oneshot::Receiver<Vec<u8>>> {
    None
}

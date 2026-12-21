//! Native code owns the WebViews and OS actions. Layout callbacks are scoped to
//! a visible mount. The only preview data returned to Jcode is a draft for review.
use futures::channel::{mpsc, oneshot};
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Debug, PartialEq)]
pub(super) enum Event {
    Size(f32, f32),
    Unavailable,
    Pan(f32),
}

// UIKit and Android may call back off the render thread. A fresh mount id,
// not a tab number or model-provided call id, scopes every callback.
static EVENTS: LazyLock<Mutex<HashMap<u64, mpsc::Sender<Event>>>> = LazyLock::new(Default::default);

pub(super) struct Mount(pub u64);

impl Mount {
    pub fn subscribe() -> (Self, mpsc::Receiver<Event>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(32);
        EVENTS.lock().unwrap().insert(id, tx);
        (Self(id), rx)
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        EVENTS.lock().unwrap().remove(&self.0);
    }
}

pub(super) extern "C" fn event(id: u64, kind: i32, x: f32, y: f32) {
    let dimension = |v: f32| (1.0..=65535.).contains(&v) && v.fract() == 0.;
    let event = match kind {
        1 if dimension(x) && dimension(y) => Event::Size(x, y),
        2 => Event::Unavailable,
        3 if y.is_finite() && y != 0. => Event::Pan(y),
        _ => return,
    };
    if let Ok(mut events) = EVENTS.lock()
        && let Some(tx) = events.get_mut(&id)
    {
        let _ = tx.try_send(event);
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile {
    use super::*;
    #[cfg(target_os = "ios")]
    pub use platform::install_draft;
    pub fn surfaces(json: &str) -> bool {
        platform::surfaces(json)
    }
    pub fn live() -> bool {
        platform::live()
    }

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

        pub fn install_draft() {
            type Setter = unsafe extern "C" fn(extern "C" fn(*const u8, usize) -> i32);
            extern "C" fn draft(bytes: *const u8, len: usize) -> i32 {
                if bytes.is_null() || !(1..=4096).contains(&len) {
                    return 0;
                }
                // SAFETY: Swift holds the UTF-8 buffer through this synchronous call.
                let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
                std::str::from_utf8(bytes).is_ok_and(crate::ios_ext::queue_preview_draft) as i32
            }
            if let Some(ptr) = crate::media::symbol(c"jcode_set_inline_draft_v1") {
                // SAFETY: matches the versioned Swift C ABI. The callback is static.
                unsafe { std::mem::transmute::<*mut c_void, Setter>(ptr)(draft) };
            }
        }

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
        type Notify = extern "C" fn(u64, i32, f32, f32);
        type Surfaces = unsafe extern "C" fn(*const u8, usize, Notify) -> i32;
        fn surface_api() -> Option<Surfaces> {
            static API: OnceLock<Option<Surfaces>> = OnceLock::new();
            *API.get_or_init(|| {
                let ptr = crate::media::symbol(c"jcode_inline_surfaces_v1")?;
                // SAFETY: versioned C ABI in InlineHTML.swift. Swift copies the
                // JSON before returning and retains only the callback function.
                Some(unsafe { std::mem::transmute::<*mut c_void, Surfaces>(ptr) })
            })
        }
        pub fn live() -> bool {
            surface_api().is_some()
        }
        pub fn surfaces(json: &str) -> bool {
            surface_api().is_some_and(|call| unsafe { call(json.as_ptr(), json.len(), event) == 1 })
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
            objects::{JByteArray, JClass, JObject, JString},
            sys::jboolean,
        };
        #[unsafe(no_mangle)]
        pub extern "system" fn Java_org_jcode_mobile_InlineHtml_nativeHtmlDraft(
            mut env: JNIEnv,
            _: JClass,
            text: JString,
        ) -> jboolean {
            let Ok(value) = env.get_string(&text) else {
                return 0;
            };
            crate::ios_ext::queue_preview_draft(&String::from(value)) as jboolean
        }
        pub fn available() -> bool {
            crate::android_services::call_bool("supportsInlineHtml", "")
        }
        pub fn open(id: u64, text: &str) -> bool {
            crate::android_services::call_bool("inlineHtml", &format!("{id}\n{text}"))
        }
        pub fn live() -> bool {
            true
        }
        pub fn surfaces(json: &str) -> bool {
            crate::android_services::call_bool("inlineHtmlSurfaces", json)
        }
        #[unsafe(no_mangle)]
        pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeHtmlSurface(
            _: JNIEnv,
            _: JObject,
            id: i64,
            kind: i32,
            x: f32,
            y: f32,
        ) {
            event(id as u64, kind, x, y);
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

#[cfg(target_os = "ios")]
pub(super) use mobile::install_draft;
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) use mobile::{available, live, show, snapshot, surfaces};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn live() -> bool {
    #[cfg(test)]
    return super::TEST_READER.get();
    #[cfg(not(test))]
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn surfaces(_json: &str) -> bool {
    #[cfg(test)]
    if live() {
        super::TEST_BATCHES.with_borrow_mut(|b| b.push(serde_json::from_str(_json).unwrap()));
        return true;
    }
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn available() -> bool {
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn show(_payload: &str) -> bool {
    #[cfg(test)]
    if live() {
        super::TEST_OPENS.with_borrow_mut(|p| p.push(serde_json::from_str(_payload).unwrap()));
        return true;
    }
    false
}
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn snapshot(_: &str) -> Option<oneshot::Receiver<Vec<u8>>> {
    None
}

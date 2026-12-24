//! JNI bridge to Android's platform surfaces. Java owns Activity lifecycle and permissions.
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JObject, JString, JValue},
};
use std::sync::{Arc, Mutex};

struct Bridge {
    vm: JavaVM,
    helper: GlobalRef,
}
static BRIDGE: Mutex<Option<Arc<Bridge>>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeInit(
    env: JNIEnv,
    helper: JObject,
) {
    match (env.get_java_vm(), env.new_global_ref(helper)) {
        (Ok(vm), Ok(helper)) => {
            *BRIDGE.lock().unwrap() = Some(Arc::new(Bridge { vm, helper }));
            jcode_mobile_core::cloud::install_android_account_storage(Arc::new(
                AndroidAccountStorage,
            ));
        }
        _ => log::error!("Android service initialization failed"),
    }
}

fn with<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Result<T, String> {
    // Never hold the bridge lock while dispatching to Java's UI thread.
    let b = BRIDGE
        .lock()
        .map_err(|_| "Android service lock poisoned")?
        .clone()
        .ok_or("Android services are not initialized")?;
    let mut env = b.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let result = env.with_local_frame(16, |env| f(env, b.helper.as_obj()));
    if env.exception_check().unwrap_or(false) {
        // Java exception text can contain URLs, provider metadata, or account
        // details. Clear it without printing sensitive contents to logcat.
        let _ = env.exception_clear();
        return Err("Android platform operation failed".into());
    }
    result.map_err(|e| e.to_string())
}

pub fn call_bool(method: &str, text: &str) -> bool {
    with(|env, obj| {
        let text = env.new_string(text)?;
        env.call_method(
            obj,
            method,
            "(Ljava/lang/String;)Z",
            &[JValue::Object(text.as_ref())],
        )?
        .z()
    })
    .unwrap_or_else(|e| {
        log::warn!("Android {method}: {e}");
        false
    })
}

pub fn select_text(text: &str) -> bool {
    call_bool("selectText", text)
}

struct AndroidAccountStorage;
impl jcode_mobile_core::cloud::AndroidAccountStorage for AndroidAccountStorage {
    fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        with(|env, obj| {
            let bytes = env.call_method(obj, "accountRead", "()[B", &[])?.l()?;
            if bytes.is_null() {
                Ok(None)
            } else {
                env.convert_byte_array(JByteArray::from(bytes)).map(Some)
            }
        })
        .map_err(std::io::Error::other)
    }
    fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        with(|env, obj| {
            let bytes = env.byte_array_from_slice(bytes)?;
            env.call_method(
                obj,
                "accountWrite",
                "([B)V",
                &[JValue::Object(bytes.as_ref())],
            )?;
            Ok(())
        })
        .map_err(std::io::Error::other)
    }
    fn clear(&self) -> std::io::Result<()> {
        with(|env, obj| {
            env.call_method(obj, "accountClear", "()V", &[])?;
            Ok(())
        })
        .map_err(std::io::Error::other)
    }
}
pub fn haptic(kind: i32) {
    let _ = with(|env, obj| {
        env.call_method(obj, "haptic", "(I)V", &[JValue::Int(kind)])
            .map(|_| ())
    });
}
pub(crate) fn pick(request: u64, source: crate::media::Source, limit: usize, budget: crate::media::VideoBudget) -> bool {
    with(|env, obj| {
        env.call_method(
            obj,
            "pick",
            "(JIIZI)Z",
            &[
                JValue::Long(request as i64),
                JValue::Int(source as i32),
                JValue::Int(limit.clamp(1, 4) as i32),
                JValue::Bool(matches!(budget, crate::media::VideoBudget::Computer(_)) as u8),
                JValue::Int(budget.bytes() as i32),
            ],
        )?
        .z()
    })
    .unwrap_or(false)
}
pub(crate) fn advance_pick(request: u64, budget: crate::media::VideoBudget) {
    let _ = with(|env, obj| {
        env.call_method(
            obj,
            "advancePick",
            "(JI)V",
            &[JValue::Long(request as i64), JValue::Int(budget.bytes() as i32)],
        )
        .map(|_| ())
    });
}

pub fn cancel_pick(request: u64) {
    let _ = with(|env, obj| {
        env.call_method(obj, "cancelMedia", "(J)V", &[JValue::Long(request as i64)])
            .map(|_| ())
    });
}

/// Queue a validated attachment. Android detects the container from the bytes,
/// never a path or URL, and reports asynchronous decoder errors in the player.
pub fn play_video(bytes: &[u8], mime: &str) -> bool {
    if bytes.is_empty()
        || bytes.len() > jcode_mobile_core::session::MAX_VIDEO_BYTES
        || !matches!(mime, "video/mp4" | "video/quicktime" | "video/webm")
    {
        return false;
    }
    with(|env, obj| {
        let data = env.byte_array_from_slice(bytes)?;
        env.call_method(obj, "playVideo", "([B)Z", &[JValue::Object(data.as_ref())])?
            .z()
    })
    .unwrap_or(false)
}

pub fn close_video() {
    let _ = with(|env, obj| env.call_method(obj, "closeVideo", "()V", &[]).map(|_| ()));
}

/// Called by the ordered direct Cloud worker, not the activity or GPUI thread.
/// The transport validates the movie before sampling and the JPEG afterwards.
pub(crate) fn video_sheet(clip: &jcode_mobile_core::SessionImage) -> Option<Vec<u8>> {
    use jcode_mobile_core::connection::VIDEO_SHEET_MAX_BYTES;

    with(|env, obj| {
        let data = env.byte_array_from_slice(&clip.bytes)?;
        let result = env.call_method(obj, "videoSheet", "([B)[B", &[JValue::Object(data.as_ref())])?.l()?;
        if result.is_null() {
            return Ok(None);
        }
        let sheet = JByteArray::from(result);
        if !(1..=VIDEO_SHEET_MAX_BYTES).contains(&(env.get_array_length(&sheet)? as usize)) {
            return Ok(None);
        }
        env.convert_byte_array(&sheet).map(Some)
    }).ok().flatten()
}

pub fn settings() -> (f32, bool, bool) {
    with(|env, obj| {
        let scale = env.call_method(obj, "fontScale", "()F", &[])?.f()?;
        let reduce = env.call_method(obj, "reduceMotion", "()Z", &[])?.z()?;
        let light = env.call_method(obj, "isLight", "()Z", &[])?.z()?;
        Ok((scale.clamp(0.5, 3.0), reduce, light))
    })
    .unwrap_or((1.0, false, false))
}
pub fn audio_start() -> Result<(), String> {
    let status = with(|env, obj| env.call_method(obj, "audioStart", "()I", &[])?.i())?;
    match status {
        0 => Ok(()),
        1 => Err("Microphone permission requested. Allow access, then tap record again.".into()),
        -2 => Err(
            "Microphone permission denied. Enable microphone access in Android app settings."
                .into(),
        ),
        _ => Err("Microphone unavailable or permission denied".into()),
    }
}
pub fn audio_read() -> Result<Vec<u8>, String> {
    with(|env, obj| {
        let array = env.call_method(obj, "audioRead", "()[B", &[])?.l()?;
        env.convert_byte_array(JByteArray::from(array))
    })
}
pub fn audio_stop() {
    let _ = with(|env, obj| env.call_method(obj, "audioStop", "()V", &[]).map(|_| ()));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeMedia(
    mut env: JNIEnv,
    _: JObject,
    request: i64,
    status: i32,
    bytes: JByteArray,
    mime_or_name: JString,
) {
    use crate::media::{Event, emit, picker_status};
    use jcode_mobile_core::{SessionImage, session::MAX_FILE_BYTES};
    let request = request as u64;
    if status == 8 {
        // Files carry a display name, not a MIME type. Check before copying
        // across JNI, and preserve valid empty documents.
        if let Ok(len) = env.get_array_length(&bytes) {
            if len as usize > MAX_FILE_BYTES {
                return emit(request, picker_status(9));
            }
            if let Ok(name) = env.get_string(&mime_or_name)
                && let Ok(data) = env.convert_byte_array(&bytes)
            {
                let name: String = name.into();
                return emit(request, Event::Attachment(SessionImage::file(&name, data)));
            }
        }
        return emit(request, picker_status(10));
    }
    if status != 0 {
        return emit(request, picker_status(status));
    }
    if let Ok(mime) = env.get_string(&mime_or_name) {
        let mime: String = mime.into();
        if let Ok(len) = env.get_array_length(&bytes)
            && len > 0
            && len as usize <= SessionImage::byte_limit(&mime)
            && let Ok(data) = env.convert_byte_array(&bytes)
        {
            return emit(request, Event::Attachment(SessionImage::from_picker(mime, data)));
        }
    }
    emit(request, Event::Rejected("Could not attach this file."));
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeResume(
    mut env: JNIEnv,
    _: JObject,
    url: JString,
) {
    crate::system::request_refresh();
    crate::notify::android_foreground();
    if !url.is_null() {
        if let Ok(url) = env.get_string(&url) {
            crate::ios_ext::handle_urls(vec![url.into()]);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeNetworkUnavailable(
    _: JNIEnv,
    _: jni::objects::JClass,
    unavailable: jni::sys::jboolean,
) {
    crate::notify::network_unavailable(unavailable == jni::sys::JNI_TRUE);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeSettingsChanged(
    _: JNIEnv,
    _: JObject,
) {
    crate::system::request_refresh();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_AndroidServices_nativeReply(
    mut env: JNIEnv,
    _: JObject,
    session: JString,
    text: JString,
) {
    if let (Ok(session), Ok(text)) = (env.get_string(&session), env.get_string(&text)) {
        crate::notify::android_reply(session.into(), text.into());
    }
}

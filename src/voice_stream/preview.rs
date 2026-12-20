//! Optional local *preview*, never a source of sendable speech. Both producers
//! publish complete replacements. Don't mix fragments from two recognizers.
use super::Events;
use std::{
    collections::BTreeMap,
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

// Prefer whichever recognizer supplies words first. If the device wins, don't
// rewind it with an older cloud hypothesis. A stalled recognizer yields to the
// latest cloud revision, permanently. This never delays the authoritative final.
const STALL: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) enum Source {
    #[default]
    Pending,
    Device {
        updated: Instant,
        cloud: Option<String>,
    },
    Cloud,
}

impl Events {
    pub(super) fn cloud_revision(&mut self, text: String, now: Instant) {
        if let Source::Device { updated, cloud } = &mut self.source {
            // Silence alone is not a stall. Only hand over on fresh relay
            // progress, never on a timer replaying a cached, shorter phrase.
            if now.saturating_duration_since(*updated) < STALL || cloud.as_ref() == Some(&text) {
                *cloud = Some(text);
                return;
            }
        } else if matches!(self.source, Source::Pending) && text.trim().is_empty() {
            return;
        }
        self.source = Source::Cloud;
        self.publish(text);
    }

    pub(super) fn device_revision(&mut self, text: &str, now: Instant) {
        if self.finished.is_some() {
            return;
        }
        match &mut self.source {
            Source::Cloud => return,
            Source::Pending if text.trim().is_empty() => return,
            Source::Pending => {
                self.source = Source::Device {
                    updated: now,
                    cloud: None,
                }
            }
            Source::Device { updated, .. } => *updated = now,
        }
        self.publish(text.to_owned());
    }

    fn fallback(&mut self) {
        let old = std::mem::replace(&mut self.source, Source::Cloud);
        if let Source::Device {
            cloud: Some(text), ..
        } = old
        {
            self.publish(text);
        }
    }

    fn wants_audio(&self) -> bool {
        !matches!(self.source, Source::Cloud) && self.finished.is_none()
    }
}

type Callback = extern "C" fn(u64, *const u8, usize);
type Start = unsafe extern "C" fn(u64, Callback) -> *mut c_void;
type Push = unsafe extern "C" fn(*mut c_void, *const i16, usize) -> i32;
type Stop = unsafe extern "C" fn(*mut c_void);

#[derive(Clone, Copy)]
struct Api {
    start: Start,
    push: Push,
    stop: Stop,
}

#[cfg(target_os = "ios")]
fn api() -> Option<Api> {
    use crate::media::symbol;
    static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();
    *API.get_or_init(|| {
        // SAFETY: these three C signatures are exported together by VoicePreview.swift.
        // Missing/older bridges simply keep the standard cloud preview.
        unsafe {
            Some(Api {
                start: std::mem::transmute::<*mut c_void, Start>(symbol(
                    c"jcode_voice_preview_start",
                )?),
                push: std::mem::transmute::<*mut c_void, Push>(symbol(
                    c"jcode_voice_preview_push",
                )?),
                stop: std::mem::transmute::<*mut c_void, Stop>(symbol(
                    c"jcode_voice_preview_stop",
                )?),
            })
        }
    })
}

// A callback may arrive after cancellation or while the next gesture is
// starting. Pass a recording ID, never a pointer into a Rust recording.
type Mailbox = Mutex<Events>;
static ROUTES: Mutex<BTreeMap<u64, Weak<Mailbox>>> = Mutex::new(BTreeMap::new());

extern "C" fn revision(id: u64, data: *const u8, len: usize) {
    let Some(mailbox) = ROUTES
        .lock()
        .ok()
        .and_then(|routes| routes.get(&id)?.upgrade())
    else {
        return;
    };
    let Ok(mut events) = mailbox.lock() else {
        return;
    };
    if data.is_null() || len > 64 * 1024 {
        events.fallback();
        return;
    }
    // SAFETY: Swift lends these UTF-8 bytes for the callback only. A non-null
    // empty string is a retraction. Null indicates a failed local recognizer.
    match std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, len) }) {
        Ok(text) => events.device_revision(text, Instant::now()),
        Err(_) => events.fallback(),
    }
}

struct Preview {
    id: u64,
    api: Api,
    handle: NonNull<c_void>,
}

impl Preview {
    fn start(events: &Arc<Mailbox>, api: Api) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        ROUTES.lock().ok()?.insert(id, Arc::downgrade(events));
        // SAFETY: revision has static lifetime. Only this worker owns the handle.
        match NonNull::new(unsafe { (api.start)(id, revision) }) {
            Some(handle) => Some(Self { id, api, handle }),
            None => {
                ROUTES.lock().ok()?.remove(&id);
                None
            }
        }
    }

    fn push(&mut self, samples: &[i16]) -> bool {
        samples.chunks(800).all(|frame| {
            // SAFETY: Swift copies each 50 ms (or shorter) slice before returning.
            unsafe { (self.api.push)(self.handle.as_ptr(), frame.as_ptr(), frame.len()) == 1 }
        })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Ok(mut routes) = ROUTES.lock() {
            routes.remove(&self.id);
        }
        // SAFETY: paired with the only successful start, after the last push.
        unsafe { (self.api.stop)(self.handle.as_ptr()) };
    }
}

#[cfg(target_os = "ios")]
pub(super) fn tap(events: Arc<Mailbox>) -> impl FnMut(&[i16]) {
    tap_with(events, api)
}

fn tap_with(events: Arc<Mailbox>, load: impl FnOnce() -> Option<Api>) -> impl FnMut(&[i16]) {
    // Resolve the bridge only on the first valid PCM frame, so cloud setup
    // never waits on a cold framework load or opens an empty preview.
    let mut load = Some(load);
    let mut preview = None;
    move |samples| {
        if let Some(load) = load.take() {
            preview = load().and_then(|api| Preview::start(&events, api));
        }
        let Some(active) = &mut preview else { return };
        // Never hold a Rust lock while invoking Swift, even on setup failure.
        let wanted = events.lock().is_ok_and(|e| e.wants_audio());
        if !wanted || !active.push(samples) {
            if let Ok(mut e) = events.lock() {
                e.fallback();
            }
            preview.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::transcribe_segments;
    use super::*;
    use futures::FutureExt;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn quickest_words_win_without_rewinding_or_splicing_sources() {
        let now = Instant::now();
        let mut events = Events::default();
        events.cloud_revision(String::new(), now);
        events.device_revision("", now);
        assert!(events.transcript.is_none());
        events.device_revision("first local words", now);
        events.cloud_revision("first".into(), now);
        assert_eq!(
            events.transcript.take().as_deref(),
            Some("first local words")
        );
        events.device_revision("first correction", now);
        assert_eq!(
            events.transcript.take().as_deref(),
            Some("first correction")
        );
        events.device_revision("", now);
        assert_eq!(events.transcript.take().as_deref(), Some(""));
        events.cloud_revision("first".into(), now + STALL);
        assert!(events.wants_audio());
        assert!(
            events.transcript.is_none(),
            "pause must not resurrect stale words"
        );
        events.cloud_revision("updated cloud words".into(), now + STALL);
        assert!(!events.wants_audio());
        assert_eq!(
            events.transcript.take().as_deref(),
            Some("updated cloud words")
        );
        events.device_revision("too late", now + STALL);
        assert!(events.transcript.is_none());
        events.cloud_revision(String::new(), now + STALL);
        assert_eq!(events.transcript.as_deref(), Some(""));
    }

    #[test]
    fn cloud_first_or_device_failure_uses_only_relay_replacements() {
        let now = Instant::now();
        for device_first in [false, true] {
            let mut events = Events::default();
            if device_first {
                events.device_revision("preview", now);
            }
            events.cloud_revision("from cloud".into(), now);
            if device_first {
                events.fallback();
            }
            events.device_revision("old device revision", now);
            assert_eq!(events.transcript.take().as_deref(), Some("from cloud"));
            assert!(!events.wants_audio());
            assert!(events.finished.is_none());
        }
    }

    #[tokio::test]
    async fn device_sees_audio_during_setup_and_retires_before_final_commit_reply() {
        use tokio::sync::{mpsc, oneshot};
        let (tx, rx) = mpsc::channel(3);
        let (connected, session) = oneshot::channel();
        let (retired, stopped) = oneshot::channel::<()>();
        let mut connect = Some(async move { Ok((session.await.unwrap(), stopped)) });
        let events = Events::default();
        let tap = Mutex::new(events);
        let target = &tap;
        let preview = move |samples: &[i16]| {
            let _keep_alive = &retired;
            let mut events = target.lock().unwrap();
            events.device_revision(
                if samples == [11, 12] { "early" } else { "tail" },
                Instant::now(),
            );
        };
        let stream = transcribe_segments(
            rx,
            Arc::new(AtomicBool::new(false)),
            preview,
            || connect.take().unwrap(),
            |_, ((), stopped), mut audio| async move {
                assert_eq!(audio.recv().await.unwrap(), [11, 12]);
                assert_eq!(audio.recv().await.unwrap(), [13]);
                assert!(audio.recv().await.is_none());
                assert!(
                    stopped.await.is_err(),
                    "preview dropped before relay finalization"
                );
                Ok("authoritative".into())
            },
        );
        tokio::pin!(stream);
        tx.send(vec![11, 12]).await.unwrap();
        assert!(futures::poll!(&mut stream).is_pending());
        assert_eq!(
            tap.lock().unwrap().transcript.take().as_deref(),
            Some("early")
        );
        connected.send(()).unwrap();
        tx.send(vec![13]).await.unwrap();
        drop(tx);
        let result = tokio::time::timeout(Duration::from_secs(2), stream)
            .await
            .unwrap();
        assert_eq!(result.unwrap(), "authoritative");
        assert_eq!(
            tap.lock().unwrap().transcript.take().as_deref(),
            Some("tail")
        );
    }

    #[test]
    fn bounded_bridge_routes_by_recording_and_stops_once_even_on_overflow() {
        // A fake ABI endpoint synchronously replies inside push and stop,
        // including a late callback after the route should be gone.
        #[derive(Default)]
        struct Trace {
            sizes: Vec<usize>,
            stops: usize,
            last_id: u64,
        }
        static TRACE: Mutex<Trace> = Mutex::new(Trace {
            sizes: Vec::new(),
            stops: 0,
            last_id: 0,
        });
        unsafe extern "C" fn start(id: u64, _: Callback) -> *mut c_void {
            TRACE.lock().unwrap().last_id = id;
            Box::into_raw(Box::new(id)).cast()
        }
        unsafe extern "C" fn push(handle: *mut c_void, _: *const i16, count: usize) -> i32 {
            let id = unsafe { *handle.cast::<u64>() };
            let mut trace = TRACE.lock().unwrap();
            trace.sizes.push(count);
            revision(id, b"early".as_ptr(), 5);
            i32::from(trace.sizes.len() < 3)
        }
        unsafe extern "C" fn stop(handle: *mut c_void) {
            let id = unsafe { Box::from_raw(handle.cast::<u64>()) };
            TRACE.lock().unwrap().stops += 1;
            revision(*id, b"late".as_ptr(), 4);
        }
        let events = Arc::new(Mutex::new(Events::default()));
        let mut tap = tap_with(events.clone(), || Some(Api { start, push, stop }));
        tap(&[1; 1601]);
        tap(&[2; 800]);
        drop(tap);
        let trace = TRACE.lock().unwrap();
        assert_eq!(trace.sizes, [800, 800, 1]);
        assert_eq!(trace.stops, 1);
        assert!(!ROUTES.lock().unwrap().contains_key(&trace.last_id));
        assert_eq!(
            events.lock().unwrap().transcript.take().as_deref(),
            Some("early")
        );
        assert!(events.lock().unwrap().finished.is_none());
        assert!(
            events
                .lock()
                .unwrap()
                .changed
                .notified()
                .now_or_never()
                .is_some()
        );
    }
}

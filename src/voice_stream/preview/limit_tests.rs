//! Synthetic PCM only. The relay never receives audio on rejected handshakes.
use super::super::{
    BUFFERED_FRAMES, CANCELLED, Recording, VOICE_LIMIT, VoiceError, transcribe_segments,
};
use super::*;
use std::sync::atomic::AtomicBool;
use tokio::sync::{mpsc, oneshot};

// Make the final correction depend on every actual sample, so replaying a
// prefix or dropping the tail cannot pass by just keeping the live hypothesis.
struct Local(u64, Vec<i16>);

unsafe extern "C" fn start(id: u64, _: Callback) -> *mut c_void {
    Box::into_raw(Box::new(Local(id, Vec::new()))).cast()
}

unsafe extern "C" fn push(handle: *mut c_void, samples: *const i16, len: usize) -> i32 {
    let local = unsafe { &mut *handle.cast::<Local>() };
    local
        .1
        .extend_from_slice(unsafe { std::slice::from_raw_parts(samples, len) });
    revision(local.0, b"early".as_ptr(), 5);
    1
}

unsafe extern "C" fn finish(handle: *mut c_void) {
    let local = unsafe { &*handle.cast::<Local>() };
    let text = format!("draft {:?}", local.1);
    revision(local.0, text.as_ptr(), text.len());
    revision(local.0, std::ptr::null(), 0);
}

unsafe extern "C" fn stop(handle: *mut c_void) {
    let local = unsafe { Box::from_raw(handle.cast::<Local>()) };
    revision(local.0, b"late".as_ptr(), 4);
}

fn bridge() -> Option<Api> {
    Some(Api {
        start,
        push,
        finish,
        stop,
    })
}

async fn never_send(_: usize, _: (), _: Audio) -> Result<String, VoiceError> {
    panic!("rejected relay received audio")
}

#[tokio::test(start_paused = true)]
async fn voice_limit_drains_single_device_draft_in_every_handshake_order() {
    for rejection in ["before audio", "while speaking", "after release"] {
        let events = Arc::new(Mutex::new(Events::default()));
        let (tx, mut rx) = mpsc::channel(2);
        let (deny, response) = oneshot::channel();
        let mut handshake = Some(async { response.await.unwrap() });
        let mut stream = Box::pin(transcribe_segments(
            &mut rx,
            Arc::new(AtomicBool::new(false)),
            tap_with(events.clone(), bridge),
            || handshake.take().expect("unexpected retry"),
            never_send,
        ));
        if rejection != "before audio" {
            tx.try_send(vec![1, 2]).unwrap();
            assert!(futures::poll!(&mut stream).is_pending());
            assert_eq!(
                events.lock().unwrap().transcript.take().as_deref(),
                Some("early")
            );
        }
        if rejection == "after release" {
            tx.try_send(vec![3]).unwrap();
            drop(tx);
            assert!(futures::poll!(&mut stream).is_pending());
            deny.send(Err(VoiceError::Http(429))).unwrap();
        } else {
            deny.send(Err(VoiceError::Http(429))).unwrap();
            if rejection == "before audio" {
                tx.try_send(vec![1, 2]).unwrap();
            }
            tokio::task::yield_now().await;
            assert!(futures::poll!(&mut stream).is_pending());
            assert!(matches!(
                events.lock().unwrap().source,
                Source::Draft(Some(_))
            ));
            events
                .lock()
                .unwrap()
                .cloud_revision("stale cloud prefix".into(), Instant::now());
            tx.try_send(vec![3]).unwrap();
            drop(tx);
        }
        let result = tokio::time::timeout(Duration::from_secs(1), stream)
            .await
            .unwrap();
        assert_eq!(result, Err(VOICE_LIMIT.into()), "{rejection}");
        assert_eq!(
            events.lock().unwrap().transcript.as_deref(),
            Some("draft [1, 2, 3]"),
            "{rejection}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn voice_limit_bounds_drain_and_cancel_interrupts_even_without_device_callbacks() {
    unsafe extern "C" fn stuck(_: *mut c_void) {}
    for action in ["timeout", "cancel during drain", "cancel during capture"] {
        let events = Arc::new(Mutex::new(Events::default()));
        let (tx, mut rx) = mpsc::channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        tx.try_send(vec![4]).unwrap();
        if action != "cancel during capture" {
            drop(tx);
        }
        let tap = tap_with(events.clone(), || {
            Some(Api {
                finish: stuck,
                ..bridge().unwrap()
            })
        });
        let mut stream = Box::pin(transcribe_segments(
            &mut rx,
            cancel.clone(),
            tap,
            || async { Err(VoiceError::Http(429)) },
            never_send,
        ));
        assert!(futures::poll!(&mut stream).is_pending());
        let (message, bound) = if action == "timeout" {
            (VOICE_LIMIT, Duration::from_secs(3))
        } else {
            cancel.store(true, Ordering::Release);
            (CANCELLED, Duration::from_millis(100))
        };
        assert_eq!(
            tokio::time::timeout(bound, stream).await.unwrap(),
            Err(message.into())
        );
        assert_eq!(events.lock().unwrap().transcript.as_deref(), Some("early"));
    }
}

#[tokio::test]
async fn voice_limit_rejection_while_forwarding_to_a_full_pipe_still_recovers_the_tail() {
    let events = Arc::new(Mutex::new(Events::default()));
    let samples: Vec<i16> = (0..(BUFFERED_FRAMES + 2) as i16).collect();
    let (tx, mut rx) = mpsc::channel(samples.len());
    for &sample in &samples {
        tx.try_send(vec![sample]).unwrap();
    }
    let mut response = Some(async move {
        // Hold the upgrade until the bounded 400-frame relay pipe is full
        // and a send is blocked. Leave one frame for local-only capture.
        while tx.capacity() <= BUFFERED_FRAMES {
            tokio::task::yield_now().await;
        }
        Err(VoiceError::Http(429))
    });
    let stream = transcribe_segments(
        &mut rx,
        Arc::new(AtomicBool::new(false)),
        tap_with(events.clone(), bridge),
        || response.take().expect("unexpected retry"),
        never_send,
    );
    let result = tokio::time::timeout(Duration::from_secs(2), stream)
        .await
        .unwrap();
    assert_eq!(result, Err(VOICE_LIMIT.into()));
    assert_eq!(
        events.lock().unwrap().transcript,
        Some(format!("draft {samples:?}"))
    );
}

#[test]
fn voice_blank_final_honors_pending_device_revisions_but_is_not_itself_a_retraction() {
    for tail in [None, Some(""), Some("corrected")] {
        let recording = Recording::test_delayed(Duration::ZERO, Ok("  ".into()));
        recording.test_device("early");
        assert_eq!(recording.poll_transcript().as_deref(), Some("early"));
        if let Some(text) = tail {
            recording.test_device(text);
        }
        recording.test_publish("");
        assert_eq!(recording.stop(None).review.as_deref(), tail);
    }
    let recording = Recording::test_delayed(Duration::ZERO, Ok(String::new()));
    recording.test_publish("partial");
    assert!(recording.poll_transcript().is_some());
    recording.test_publish("");
    assert!(recording.stop(None).review.is_none());
}

#[tokio::test]
async fn voice_limit_without_a_live_preview_fails_promptly_and_never_restarts_it() {
    for cloud_first in [false, true] {
        let events = Arc::new(Mutex::new(Events::default()));
        let tap = if cloud_first {
            events
                .lock()
                .unwrap()
                .cloud_revision("prefix".into(), Instant::now());
            tap_with(events.clone(), bridge)
        } else {
            tap_with(events.clone(), || None)
        };
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(vec![1]).unwrap();
        let stream = transcribe_segments(
            &mut rx,
            Arc::new(AtomicBool::new(false)),
            tap,
            || async { Err(VoiceError::Http(429)) },
            never_send,
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(200), stream)
                .await
                .unwrap(),
            Err(VOICE_LIMIT.into())
        );
        assert_eq!(
            events.lock().unwrap().transcript.as_deref(),
            cloud_first.then_some("prefix")
        );
    }
}

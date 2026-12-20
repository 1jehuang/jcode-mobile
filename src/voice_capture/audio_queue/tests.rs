//! A synchronous, synthetic AudioToolbox stand-in. Exercise the actual Rust C
//! callback, worker loop and teardown, including callbacks *inside* flush/stop.
#![allow(non_snake_case)]
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Script {
    fail: &'static str,
    calls: Vec<&'static str>,
    input_at_start: bool,
    flush: Vec<u8>,
    stop: Vec<u8>,
    interrupt_at_stop: bool,
}
thread_local!(static SCRIPT: RefCell<Script> = RefCell::default());
fn call(name: &'static str) -> i32 {
    SCRIPT.with_borrow_mut(|s| {
        s.calls.push(name);
        if s.fail == name { -1 } else { 0 }
    })
}
fn reset(fail: &'static str) {
    SCRIPT.replace(Script {
        fail,
        ..Script::default()
    });
}
fn check_end(expected: &[&str]) {
    SCRIPT.with_borrow(|s| assert!(s.calls.ends_with(expected), "{:?}", s.calls));
}

// The fake queue handle is the context address borrowed from Queue's Arc.
pub(super) unsafe fn AudioQueueNewInput(
    format: *const Format,
    callback: InputCallback,
    context: *mut c_void,
    run_loop: *const c_void,
    mode: *const c_void,
    flags: u32,
    out: *mut QueueRef,
) -> i32 {
    assert!(std::ptr::fn_addr_eq(callback, input as InputCallback));
    assert!(run_loop.is_null() && mode.is_null() && flags == 0);
    let format = unsafe { &*format };
    assert_eq!(size_of::<Format>(), 40);
    assert_eq!(
        (format.sample_rate, format.channels, format.bits_per_channel),
        (16_000.0, 1, 16)
    );
    assert_eq!(
        (format.format_id.to_be_bytes(), format.flags),
        (*b"lpcm", 12)
    );
    let status = call("create");
    if status == 0 {
        unsafe { *out = context };
    }
    status
}
pub(super) unsafe fn AudioQueueAllocateBuffer(
    _: QueueRef,
    bytes: u32,
    out: *mut *mut Buffer,
) -> i32 {
    assert_eq!(bytes, 320);
    // Enqueue does not dereference this synthetic allocation.
    unsafe { *out = ptr::dangling_mut() };
    call("allocate")
}
pub(super) unsafe fn AudioQueueEnqueueBuffer(
    _: QueueRef,
    _: *mut Buffer,
    _: u32,
    _: *const c_void,
) -> i32 {
    call("enqueue")
}
pub(super) unsafe fn AudioQueueStart(queue: QueueRef, _: *const c_void) -> i32 {
    let status = call("start");
    if SCRIPT.with_borrow(|s| s.input_at_start) {
        deliver(unsafe { &*queue.cast::<Control>() }, &[0x12, 0x34]);
    }
    status
}
pub(super) unsafe fn AudioQueueGetProperty(
    _: QueueRef,
    id: u32,
    data: *mut c_void,
    size: *mut u32,
) -> i32 {
    assert_eq!(id.to_be_bytes(), *b"aqrn");
    assert_eq!(unsafe { *size }, 4);
    unsafe { *data.cast::<u32>() = 1 };
    call("running")
}
pub(super) unsafe fn AudioQueueFlush(queue: QueueRef) -> i32 {
    let status = call("flush");
    let tail = SCRIPT.with_borrow(|s| s.flush.clone());
    deliver(unsafe { &*queue.cast::<Control>() }, &tail);
    status
}
pub(super) unsafe fn AudioQueueStop(queue: QueueRef, immediate: u8) -> i32 {
    assert_eq!(immediate, 1);
    let status = call("stop");
    let control = unsafe { &*queue.cast::<Control>() };
    let (tail, interrupt) = SCRIPT.with_borrow(|s| (s.stop.clone(), s.interrupt_at_stop));
    if interrupt {
        control.send(Request::Interrupt);
    }
    deliver(control, &tail);
    status
}
pub(super) unsafe fn AudioQueueDispose(_: QueueRef, immediate: u8) -> i32 {
    assert_eq!(immediate, 1);
    call("dispose")
}

fn deliver(control: &Control, bytes: &[u8]) {
    let address = ptr::from_ref(control).cast_mut().cast();
    let mut buffer = Buffer {
        capacity: BUFFER_BYTES as u32,
        data: bytes.as_ptr(),
        size: bytes.len() as u32,
    };
    unsafe { input(address, address, &mut buffer, ptr::null(), 0, ptr::null()) };
}
fn start() -> (Queue, Arc<Control>, Receiver<Option<Packet>>) {
    reset("");
    let (control, inbox) = Control::channel();
    let queue = Queue::start(&control, || false).unwrap().unwrap();
    check_end(&["start", "running"]);
    (queue, control, inbox)
}

#[test]
fn callback_streams_before_stop_and_keeps_every_sample_from_flush_and_stop() {
    let (queue, control, inbox) = start();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let mut stream = PcmStream::new(Some(tx));
    let live = Live::default();
    assert!(live.snapshot().is_none());
    let samples: Vec<i16> = (0..805).map(|i| i - 401).collect();
    let bytes: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    // Short buffers need not align to a chunk. The worker must copy rather
    // than holding a native pointer that the queue can immediately reuse.
    for chunk in bytes[..1602].chunks(234) {
        let mut reused = chunk.to_vec();
        deliver(&control, &reused);
        reused.fill(0);
    }
    SCRIPT.with_borrow_mut(|s| {
        s.flush = bytes[1602..1606].to_vec();
        s.stop = bytes[1606..].to_vec();
    });
    let wav = std::thread::scope(|scope| {
        scope.spawn(|| {
            let started = Instant::now();
            let first = loop {
                if let Ok(samples) = rx.try_recv() {
                    break samples;
                }
                assert!(started.elapsed() < Duration::from_secs(2));
                std::thread::yield_now();
            };
            assert_eq!(first, samples[..800]);
            control.send(Request::Stop); // gesture turn
            control.send(Request::Stop); // later synchronous join
        });
        queue
            .record(&inbox, &AtomicBool::new(false), &live, &mut stream, None)
            .unwrap()
    });
    check_end(&["flush", "stop", "dispose"]);
    assert_eq!(&wav[44..], bytes);
    assert_eq!(&live.snapshot().unwrap()[44..], &bytes[..234]);
    assert_eq!(live.state.lock().unwrap().levels.len(), 2);
    assert!(rx.try_recv().is_err() && !rx.is_closed());
    stream.finish().unwrap();
    assert_eq!(rx.try_recv().unwrap(), samples[800..]);
    assert!(rx.is_closed());
}

#[test]
fn unsupported_setup_disposes_before_fallback_and_cancellation_never_starts() {
    for failure in ["create", "allocate", "enqueue", "start"] {
        reset(failure);
        let (control, _inbox) = Control::channel();
        assert!(Queue::start(&control, || false).unwrap().is_none());
        if failure != "create" {
            check_end(&[failure, "dispose"]);
        }
        assert_eq!(Arc::strong_count(&control), 1);
    }
    reset("");
    let (control, _inbox) = Control::channel();
    assert!(Queue::start(&control, || true).is_err());
    check_end(&["enqueue", "dispose"]);
}

#[test]
fn early_pcm_proves_running_but_cannot_override_a_failed_start_or_trigger_fallback() {
    for status in ["", "start"] {
        reset(status);
        SCRIPT.with_borrow_mut(|s| s.input_at_start = true);
        let (control, inbox) = Control::channel();
        let result = Queue::start(&control, || false);
        if status == "start" {
            assert!(result.is_err());
            check_end(&["start", "enqueue", "dispose"]);
        } else {
            let queue = result.unwrap().unwrap();
            check_end(&["start", "enqueue"]);
            control.send(Request::Stop);
            let wav = queue
                .record(
                    &inbox,
                    &AtomicBool::new(false),
                    &Live::default(),
                    &mut PcmStream::default(),
                    None,
                )
                .unwrap();
            assert_eq!(&wav[44..], &[0x12, 0x34]);
        }
    }
}

#[test]
fn cancel_and_interruption_override_a_queued_stop_without_flushing() {
    for reason in [Request::Cancel, Request::Interrupt] {
        let (queue, control, inbox) = start();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        deliver(&control, &[3, 4]);
        control.send(Request::Stop);
        control.send(reason);
        control.send(Request::Stop);
        let result = queue.record(
            &inbox,
            &AtomicBool::new(false),
            &Live::default(),
            &mut PcmStream::new(Some(tx)),
            None,
        );
        assert!(result.is_err());
        assert!(rx.try_recv().is_err() && rx.is_closed());
        check_end(&["enqueue", "stop", "dispose"]);
    }
}

#[test]
fn stop_rejects_empty_or_broken_capture_and_never_skips_disposal() {
    for failure in ["flush", "stop", "tail", "interrupt", "empty"] {
        let (queue, control, inbox) = start();
        if failure != "empty" {
            deliver(&control, &[1, 2]);
        }
        SCRIPT.with_borrow_mut(|s| {
            s.fail = failure;
            if failure == "tail" {
                s.stop = vec![1];
            }
            s.interrupt_at_stop = failure == "interrupt";
        });
        control.send(Request::Stop);
        let result = queue.record(
            &inbox,
            &AtomicBool::new(false),
            &Live::default(),
            &mut PcmStream::default(),
            None,
        );
        assert!(result.is_err(), "{failure}");
        check_end(&["flush", "stop", "dispose"]);
    }
}

#[test]
fn invalid_buffers_requeue_failures_and_handoff_overflow_fail_closed() {
    for failure in ["odd", "oversized", "enqueue", "overflow"] {
        let (queue, control, inbox) = start();
        SCRIPT.with_borrow_mut(|s| s.fail = failure);
        match failure {
            "odd" => deliver(&control, &[1]),
            "oversized" => deliver(&control, &[0; BUFFER_BYTES + 2]),
            "enqueue" => deliver(&control, &[1, 2]),
            _ => {
                for _ in 0..=HANDOFF_CAPACITY {
                    deliver(&control, &[1, 2]);
                }
            }
        }
        assert!(control.stopping(&AtomicBool::new(false)).is_err());
        control.send(Request::Stop);
        assert!(
            queue
                .record(
                    &inbox,
                    &AtomicBool::new(false),
                    &Live::default(),
                    &mut PcmStream::default(),
                    None
                )
                .is_err()
        );
        check_end(&["stop", "dispose"]);
    }
}

#[test]
fn a_full_inbox_cannot_lose_stop_and_transport_backpressure_fails_the_recording() {
    for capacity in [1, 20] {
        let (queue, control, inbox) = start();
        let (tx, _rx) = tokio::sync::mpsc::channel(capacity);
        let mut stream = PcmStream::new(Some(tx));
        for _ in 0..HANDOFF_CAPACITY {
            deliver(&control, &[7; BUFFER_BYTES]);
        }
        control.send(Request::Stop);
        let result = queue.record(
            &inbox,
            &AtomicBool::new(false),
            &Live::default(),
            &mut stream,
            None,
        );
        if capacity == 1 {
            assert!(result.unwrap_err().contains("keep up"));
        } else {
            assert_eq!(result.unwrap().len(), 44 + HANDOFF_CAPACITY * BUFFER_BYTES);
            stream.finish().unwrap();
        }
        check_end(&["flush", "stop", "dispose"]);
    }
}

#[test]
fn duration_limit_automatically_stops_and_drains_pending_audio() {
    let (mut queue, control, inbox) = start();
    queue.started = Some(Instant::now() - DURATION);
    deliver(&control, &[23, 4]);
    let wav = queue
        .record(
            &inbox,
            &AtomicBool::new(false),
            &Live::default(),
            &mut PcmStream::default(),
            None,
        )
        .unwrap();
    assert_eq!(&wav[44..], &[23, 4]);
    check_end(&["flush", "stop", "dispose"]);
}

//! A synchronous, synthetic AudioToolbox stand-in. Exercise the actual Rust C
//! callback, worker loop and teardown, including callbacks *inside* flush/stop.
#![allow(non_snake_case)]
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Script {
    fail: &'static str,
    calls: Vec<&'static str>,
    allocations: Vec<usize>,
    input_at_start: bool,
    input_during_query: bool,
    running_after: Option<Instant>,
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
    SCRIPT.with_borrow_mut(|s| s.allocations.push(bytes as usize));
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
        deliver_buffer(
            unsafe { &*queue.cast::<Control>() },
            &[0x12, 0x34],
            INTRO_BYTES,
        );
    }
    status
}
pub(super) unsafe fn AudioQueueGetProperty(
    queue: QueueRef,
    id: u32,
    data: *mut c_void,
    size: *mut u32,
) -> i32 {
    assert_eq!(id.to_be_bytes(), *b"aqrn");
    assert_eq!(unsafe { *size }, 4);
    if SCRIPT.with_borrow(|s| s.input_during_query) {
        deliver_buffer(unsafe { &*queue.cast::<Control>() }, &[1, 2], INTRO_BYTES);
    }
    let running = SCRIPT.with_borrow(|s| s.running_after.is_none_or(|at| Instant::now() >= at));
    unsafe { *data.cast::<u32>() = u32::from(running) };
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
    deliver_buffer(control, bytes, BUFFER_BYTES);
}
fn deliver_buffer(control: &Control, bytes: &[u8], capacity: usize) {
    let address = ptr::from_ref(control).cast_mut().cast();
    let mut buffer = Buffer {
        capacity: capacity as u32,
        data: bytes.as_ptr(),
        size: bytes.len() as u32,
    };
    unsafe { input(address, address, &mut buffer, ptr::null(), 0, ptr::null()) };
}
fn start() -> (Queue, Arc<Control>, Receiver<Option<Packet>>) {
    reset("");
    let (control, inbox) = Control::channel();
    let queue = Queue::start(&control, Mic::default(), || false).unwrap().unwrap();
    check_end(&["start", "running"]);
    (queue, control, inbox)
}

#[test]
fn two_short_buffers_then_steady_input_preserve_640_ms_of_backlog() {
    let (queue, control, inbox) = start();
    SCRIPT.with_borrow(|s| {
        assert_eq!(
            s.allocations,
            [160, 160, 320, 320, 320, 320, 320, 320, 320, 320]
        );
        assert_eq!(s.calls.iter().filter(|&&c| c == "enqueue").count(), 10);
    });
    let samples: Vec<i16> = (0..10_240).map(|i| i - 5120).collect();
    let pcm: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    for bytes in pcm[..320].chunks(160) {
        deliver_buffer(&control, bytes, 160);
    }
    check_end(&["start", "running"]); // neither intro buffer recycled
    for bytes in pcm[320..].chunks(320) {
        deliver_buffer(&control, bytes, 320);
    }
    SCRIPT
        .with_borrow(|s| assert_eq!(s.calls.iter().filter(|&&c| c == "enqueue").count(), 10 + 63));
    control.send(Request::Stop);
    let (tx, mut rx) = tokio::sync::mpsc::channel(13);
    let mut stream = PcmStream::new(Some(tx));
    let mut released = false;
    let wav = queue
        .record(
            &inbox,
            &AtomicBool::new(false),
            &Live::default(),
            &mut stream,
            None,
            || {
                check_end(&["flush", "stop", "dispose"]);
                assert!(rx.try_recv().is_err(), "drained before releasing the mic");
                released = true;
            },
        )
        .unwrap();
    assert!(released);
    assert_eq!(&wav[44..], pcm);
    assert!(stream.first_pcm.is_some(), "drain retained the first callback timestamp");
    stream.finish().unwrap();
    for frame in samples.chunks(800) {
        assert_eq!(rx.try_recv().unwrap(), frame);
    }
    assert!(rx.try_recv().is_err() && rx.is_closed());
}

#[test]
fn wake_meter_once_on_first_retained_input_not_empty_or_subsequent_callbacks() {
    use futures::FutureExt;
    let (_queue, control, inbox) = start();
    let live = Live::default();
    let changed = Arc::new(tokio::sync::Notify::new());
    live.first_level.set(changed.clone()).unwrap();
    let mut stream = PcmStream::default();
    let mut audio = Vec::new();
    let mut meter = Default::default();
    deliver_buffer(&control, &[], INTRO_BYTES);
    for i in 0..12 {
        deliver_buffer(&control, &[1; INTRO_BYTES], INTRO_BYTES);
        assert!(changed.notified().now_or_never().is_none());
        inbox.try_recv().unwrap().unwrap().append(
            &mut audio, &mut meter, &live, &mut stream, Instant::now(), None,
        ).unwrap();
        assert_eq!(changed.notified().now_or_never().is_some(), i == 0);
        assert!(live.state.try_lock().unwrap().levels[0] > 0.0);
    }
    assert_eq!(live.state.lock().unwrap().levels.len(), 2);
}

#[test]
fn timestamp_is_from_first_nonempty_callback_not_readiness_or_dequeue() {
    let (_queue, control, inbox) = start();
    deliver_buffer(&control, &[], INTRO_BYTES);
    assert!(!control.received.load(Ordering::Acquire));
    let before = Instant::now();
    deliver_buffer(&control, &[1, 2], INTRO_BYTES);
    let after = Instant::now();
    deliver_buffer(&control, &[0; INTRO_BYTES], BUFFER_BYTES);
    check_end(&["running", "enqueue"]); // a partial regular buffer is recycled
    let first = inbox.try_recv().unwrap().unwrap();
    assert!((before..=after).contains(&first.first_at.unwrap()));
    assert!(inbox.try_recv().unwrap().unwrap().first_at.is_none());
    assert!(inbox.try_recv().is_err());
}

#[test]
fn first_input_can_arrive_during_flush_or_synchronous_stop() {
    for flush in [true, false] {
        let (queue, control, inbox) = start();
        SCRIPT.with_borrow_mut(|s| {
            if flush {
                s.flush = vec![1, 2];
            }
            s.stop = vec![3, 4];
        });
        control.send(Request::Stop);
        let live = Live::default();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut stream = PcmStream::new(Some(tx));
        let wav = queue
            .record(
                &inbox,
                &AtomicBool::new(false),
                &live,
                &mut stream,
                Some(Launch {
                    sent: Instant::now(),
                    after_input: &|| panic!("no live route after stop"),
                }),
                || {},
            )
            .unwrap();
        assert_eq!(live.state.lock().unwrap().levels.len(), 1);
        assert!(stream.first_pcm.is_some());
        let expected: &[u8] = if flush { &[1, 2, 3, 4] } else { &[3, 4] };
        assert_eq!(&wav[44..], expected);
        stream.finish().unwrap();
        let tail = rx.try_recv().unwrap();
        assert_eq!(
            tail.iter()
                .flat_map(|s| s.to_le_bytes())
                .collect::<Vec<_>>(),
            expected
        );
        check_end(&["flush", "stop", "dispose"]);
    }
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
            assert_eq!(first, samples[..117]);
            assert_eq!(rx.blocking_recv().unwrap(), samples[117..800]);
            control.send(Request::Stop); // gesture turn
            control.send(Request::Stop); // later synchronous join
        });
        queue
            .record(&inbox, &AtomicBool::new(false), &live, &mut stream, None, || {})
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
fn first_live_callback_reaches_recognition_before_any_more_audio_or_stop() {
    for first in [1, 80, 160] {
        let (queue, control, inbox) = start();
        let live = Live::default();
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let mut stream = PcmStream::new(Some(tx));
        let samples: Vec<i16> = (0..1613).map(|i| i - 800).collect();
        let bytes: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let wav = std::thread::scope(|scope| {
            scope.spawn(|| {
                deliver_buffer(&control, &[], INTRO_BYTES);
                deliver(&control, &bytes[..first * 2]);
                // The second callback is withheld until the first frame is read.
                let start = Instant::now();
                let intro = loop {
                    if let Ok(intro) = rx.try_recv() {
                        break intro;
                    }
                    assert!(start.elapsed() < Duration::from_secs(2));
                    std::thread::yield_now();
                };
                assert_eq!(intro, samples[..first]);
                for chunk in bytes[first * 2..].chunks(262) {
                    deliver(&control, chunk);
                }
                control.send(Request::Stop);
            });
            queue.record(&inbox, &AtomicBool::new(false), &live, &mut stream, None, || {})
                .unwrap()
        });
        assert_eq!(&wav[44..], bytes);
        assert_eq!(live.state.lock().unwrap().levels.len(), 3); // intro and two full windows
        assert_eq!(rx.try_recv().unwrap(), samples[first..800]);
        assert_eq!(rx.try_recv().unwrap(), samples[800..1600]);
        assert!(rx.try_recv().is_err());
        stream.finish().unwrap();
        assert_eq!(rx.try_recv().unwrap(), samples[1600..]);
        assert!(rx.is_closed() && rx.try_recv().is_err());
    }
}

#[test]
fn live_setup_finishes_only_after_first_packet_is_visible_to_both_consumers() {
    let (queue, control, inbox) = start();
    let live = Live::default();
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let mut stream = PcmStream::new(Some(tx));
    let input = RefCell::new(rx);
    let after_input = || {
        assert_eq!(live.state.lock().unwrap().levels.len(), 1);
        assert_eq!(input.borrow_mut().try_recv().unwrap(), [1; 80]);
        control.send(Request::Stop);
    };
    deliver_buffer(&control, &[1, 0].repeat(80), INTRO_BYTES);
    deliver_buffer(&control, &[2, 0].repeat(80), INTRO_BYTES);
    let wav = queue.record(
        &inbox,
        &AtomicBool::new(false),
        &live,
        &mut stream,
        Some(Launch { sent: Instant::now(), after_input: &after_input }),
        || {},
    ).unwrap();
    assert_eq!(wav.len(), 44 + 320);
    stream.finish().unwrap();
    assert_eq!(input.borrow_mut().try_recv().unwrap(), [2; 80]);
}

#[test]
fn unsupported_setup_disposes_before_fallback_and_cancellation_never_starts() {
    for failure in ["create", "allocate", "enqueue", "start"] {
        reset(failure);
        let (control, _inbox) = Control::channel();
        assert!(Queue::start(&control, Mic::default(), || false).unwrap().is_none());
        if failure != "create" {
            check_end(&[failure, "dispose"]);
        }
        assert_eq!(Arc::strong_count(&control), 1);
    }
    reset("");
    let (control, _inbox) = Control::channel();
    assert!(Queue::start(&control, Mic::default(), || true).is_err());
    check_end(&["enqueue", "dispose"]);
}

#[test]
fn silent_local_queue_is_disposed_before_fallback_but_auto_allows_a_late_route() {
    for mic in [Mic::PhoneOrWired, Mic::Automatic] {
        reset("");
        let (control, _inbox) = Control::channel();
        let start = Instant::now();
        SCRIPT.with_borrow_mut(|s| {
            s.running_after = Some(start + match mic {
                Mic::PhoneOrWired => Duration::from_secs(5), // no input
                Mic::Automatic => Duration::from_millis(250),
            });
        });
        let queue = Queue::start(&control, mic, || false).unwrap();
        if mic == Mic::PhoneOrWired {
            assert!(queue.is_none());
            assert!(start.elapsed() >= Duration::from_millis(120));
            check_end(&["running", "stop", "dispose"]);
        } else {
            assert!(queue.is_some());
            check_end(&["running"]);
        }
    }
}

#[test]
fn first_pcm_outweighs_a_stale_running_query_and_is_not_duplicated() {
    reset("");
    let (control, inbox) = Control::channel();
    SCRIPT.with_borrow_mut(|s| {
        s.running_after = Some(Instant::now() + Duration::from_secs(5));
        s.input_during_query = true;
    });
    let queue = Queue::start(&control, Mic::default(), || false).unwrap().unwrap();
    check_end(&["start", "running"]);
    control.send(Request::Stop);
    let wav = queue.record(
        &inbox, &AtomicBool::new(false), &Live::default(),
        &mut PcmStream::default(), None, || {},
    ).unwrap();
    assert_eq!(&wav[44..], &[1, 2]);
}

#[test]
fn cancel_or_audio_during_failed_setup_cannot_start_a_second_source() {
    for tail in [false, true] {
        reset("");
        let (control, _inbox) = Control::channel();
        SCRIPT.with_borrow_mut(|s| {
            s.running_after = Some(Instant::now() + Duration::from_secs(5));
            if tail { s.stop = vec![1, 2]; }
        });
        let result = Queue::start(&control, Mic::default(), || {
            !tail && SCRIPT.with_borrow(|s| s.calls.contains(&"running"))
        });
        assert!(result.is_err());
        check_end(&["running", "stop", "dispose"]);
        assert_eq!(control.received.load(Ordering::Acquire), tail);
    }
}

#[test]
fn early_pcm_proves_running_but_cannot_override_a_failed_start_or_trigger_fallback() {
    for status in ["", "start"] {
        reset(status);
        SCRIPT.with_borrow_mut(|s| s.input_at_start = true);
        let (control, inbox) = Control::channel();
        let result = Queue::start(&control, Mic::default(), || false);
        if status == "start" {
            assert!(result.is_err());
            check_end(&["start", "dispose"]);
        } else {
            let queue = result.unwrap().unwrap();
            check_end(&["start"]);
            control.send(Request::Stop);
            let wav = queue
                .record(
                    &inbox,
                    &AtomicBool::new(false),
                    &Live::default(),
                    &mut PcmStream::default(),
                    None,
                    || {},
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
        let live = Live::default();
        deliver_buffer(&control, &[3, 4], INTRO_BYTES);
        control.send(Request::Stop);
        control.send(reason);
        control.send(Request::Stop);
        let result = queue.record(
            &inbox,
            &AtomicBool::new(false),
            &live,
            &mut PcmStream::new(Some(tx)),
            None,
            || panic!("cancel must unwind through normal cleanup"),
        );
        assert!(result.is_err());
        assert!(live.state.lock().unwrap().levels.is_empty());
        assert!(rx.try_recv().is_err() && rx.is_closed());
        check_end(&["running", "stop", "dispose"]);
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
            || assert!(!matches!(failure, "flush" | "stop")),
        );
        assert!(result.is_err(), "{failure}");
        check_end(&["flush", "stop", "dispose"]);
    }
}

#[test]
fn invalid_buffers_requeue_failures_and_handoff_overflow_fail_closed() {
    for failure in ["odd", "oversized", "intro", "enqueue", "overflow"] {
        let (queue, control, inbox) = start();
        SCRIPT.with_borrow_mut(|s| s.fail = failure);
        match failure {
            "odd" => deliver(&control, &[1]),
            "oversized" => deliver(&control, &[0; BUFFER_BYTES + 2]),
            "intro" => deliver_buffer(&control, &[0; INTRO_BYTES + 2], INTRO_BYTES),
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
                    None,
                    || {},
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
            || {},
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
            || {},
        )
        .unwrap();
    assert_eq!(&wav[44..], &[23, 4]);
    check_end(&["flush", "stop", "dispose"]);
}

#[test]
fn a_straddling_packet_and_drain_end_at_exactly_300_seconds() {
    let mut audio = vec![0; 300 * 16_000 * 2 - 2];
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut stream = PcmStream::new(Some(tx));
    let mut meter = Default::default();
    let live = Live::default();
    let mut bytes = [0; BUFFER_BYTES];
    bytes[..4].copy_from_slice(&[1, 2, 3, 4]);
    let packet = Packet {
        bytes,
        len: 4,
        first_at: None,
    };
    for _ in 0..2 {
        packet
            .append(
                &mut audio,
                &mut meter,
                &live,
                &mut stream,
                Instant::now(),
                None,
            )
            .unwrap();
    }
    assert_eq!(audio.len(), 9_600_000);
    assert_eq!(&audio[audio.len() - 2..], &[1, 2]);
    stream.finish().unwrap();
    assert_eq!(rx.try_recv().unwrap(), [0x0201]);
}

// Manual model: assume the source fills each requested buffer at exactly 16 kHz.
// Includes host scheduling, not iPhone hardware, permission, route or session time.
#[test]
#[ignore = "paced generated PCM, run explicitly with --ignored --nocapture"]
fn paced_first_input_model() {
    let samples: Vec<i16> = (0..800).map(|i| i - 400).collect();
    let pcm: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut trials = Vec::new();
    for _ in 0..50 {
        let live = Live::default();
        assert!(live.snapshot().is_none()); // request first worker-retained PCM
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let (queue, control, inbox) = start();
        let sizes = SCRIPT.with_borrow(|s| s.allocations.clone());
        let started = queue.started.unwrap();
        let times = std::thread::scope(|scope| {
            let producer = scope.spawn(|| {
                let mut offset = 0;
                let mut times = [Duration::ZERO; 4];
                for size in sizes {
                    let end = offset + size;
                    let due = Duration::from_nanos(end as u64 * 1_000_000_000 / 32_000);
                    std::thread::sleep(due.saturating_sub(started.elapsed()));
                    if offset == 0 {
                        times[0] = started.elapsed();
                    }
                    deliver_buffer(&control, &pcm[offset..end], size);
                    if offset == 0 {
                        let intro = rx.blocking_recv().unwrap();
                        times[1] = started.elapsed();
                        assert_eq!(intro, samples[..end / 2]);
                        loop {
                            if let Some(first) = live.snapshot() {
                                times[2] = started.elapsed();
                                assert_eq!(&first[44..], &pcm[..end]);
                                break;
                            }
                            assert!(started.elapsed() < Duration::from_secs(2));
                            std::thread::yield_now();
                        }
                    }
                    offset = end;
                    if offset == pcm.len() {
                        break;
                    }
                }
                let frame = rx.blocking_recv().unwrap();
                times[3] = started.elapsed();
                control.send(Request::Stop);
                assert_eq!(frame, samples[INTRO_BYTES / 2..]);
                times
            });
            let wav = queue
                .record(
                    &inbox,
                    &AtomicBool::new(false),
                    &live,
                    &mut PcmStream::new(Some(tx)),
                    None,
                    || {},
                )
                .unwrap();
            assert_eq!(&wav[44..], pcm);
            producer.join().unwrap()
        });
        trials.push(times);
    }
    for (i, label) in ["callback entry", "first stream PCM", "worker snapshot", "50 ms delivered"]
        .iter()
        .enumerate()
    {
        trials.sort_by_key(|t| t[i]);
        eprintln!(
            "paced model n=50 {label}: p50={:?} p95={:?}",
            trials[24][i], trials[47][i]
        );
    }
}

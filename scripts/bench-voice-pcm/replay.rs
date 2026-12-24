// Included in the archived AudioQueue test module by run.py. Keep the original
// native stand-ins, just observe successful start and optionally hold IsRunning low.
use std::cell::Cell;

thread_local! {
    static T0: Cell<Option<Instant>> = const { Cell::new(None) };
    static STALLED: Cell<bool> = const { Cell::new(false) };
}

pub(super) unsafe fn AudioQueueStart(queue: QueueRef, at: *const c_void) -> i32 {
    let status = unsafe { mock_start(queue, at) };
    if status == 0 {
        T0.set(Some(Instant::now()));
    }
    status
}

pub(super) unsafe fn AudioQueueGetProperty(
    queue: QueueRef,
    id: u32,
    data: *mut c_void,
    size: *mut u32,
) -> i32 {
    let status = unsafe { mock_property(queue, id, data, size) };
    if STALLED.get() {
        assert_eq!(status, 0);
        assert_eq!(id.to_be_bytes(), *b"aqrn");
        unsafe { *data.cast::<u32>() = 0 };
    }
    status
}

fn local_start(control: &Arc<Control>) -> Option<Queue> {
    reset("");
    T0.set(None);
    Queue::start(control, || false).unwrap()
}

#[test]
fn replay_pcm() {
    let samples: Vec<i16> = (0..1637).map(|i| (40503 * i + 137) as i16).collect();
    let pcm: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let (control, inbox) = Control::channel();
    let ready = &std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<i16>>(400);
        let guard = tx.clone(); // gate EOF until successful stop
        let mut stream = PcmStream::new(Some(tx));
        let live = Live::default();
        let consumer = scope.spawn(move || {
            let mut packets = Vec::with_capacity(4);
            ready.wait();
            while let Some(chunk) = rx.blocking_recv() {
                packets.push((Instant::now(), chunk));
            }
            (packets, Instant::now())
        });
        let (begin, clock) = mpsc::channel::<Instant>();
        let pcm_source = &pcm;
        let source_control = &control;
        let source = scope.spawn(move || {
            ready.wait();
            let start = clock.recv().unwrap();
            let mut offset = 0;
            for capacity in [160; 2].into_iter().chain([320; 10]) {
                let end = (offset + capacity).min(pcm_source.len());
                let due = Duration::from_nanos(end as u64 * 1_000_000_000 / 32_000);
                std::thread::sleep(due.saturating_sub(start.elapsed()));
                deliver_buffer(source_control, &pcm_source[offset..end], capacity);
                offset = end;
            }
            assert_eq!(offset, pcm_source.len());
            source_control.send(Request::Stop);
        });
        ready.wait();
        let queue = local_start(&control).unwrap();
        let start = T0.get().unwrap();
        begin.send(start).unwrap();
        SCRIPT.with_borrow(|s| {
            assert_eq!(
                s.allocations,
                [160, 160, 320, 320, 320, 320, 320, 320, 320, 320]
            )
        });
        let wav = queue
            .record(
                &inbox,
                &AtomicBool::new(false),
                &live,
                &mut stream,
                None,
                || {},
            )
            .unwrap();
        stream.finish().unwrap();
        assert_eq!(&wav[44..], pcm);
        drop(guard);
        source.join().unwrap();
        let (packets, eof) = consumer.join().unwrap();
        let lengths: Vec<_> = packets.iter().map(|(_, p)| p.len()).collect();
        assert!(lengths == [800, 800, 37] || lengths == [80, 720, 800, 37]);
        assert!(packets.iter().flat_map(|(_, p)| p).eq(&samples));
        let ns = |at: Instant| at.duration_since(start).as_nanos();
        let callback = ns(stream.first_pcm.unwrap());
        let first = ns(packets[0].0);
        // In both allowed shapes, the last two chunks are the second 800 and tail.
        let full = ns(packets[packets.len() - 3].0);
        let steady = ns(packets[packets.len() - 2].0);
        assert!(callback <= first && first <= full && full <= steady);
        println!(
            "REPLAY [{callback},{first},{full},{steady},{},{lengths:?}]",
            ns(eof)
        );
    });
}

#[test]
fn replay_stalled() {
    let (control, inbox) = Control::channel();
    STALLED.set(true);
    let queue = local_start(&control);
    let elapsed = T0.get().unwrap().elapsed();
    assert!(queue.is_none()); // queue declined, not time to start a second recorder
    assert!(!control.received.load(Ordering::Acquire));
    assert!(inbox.try_recv().is_err());
    check_end(&["stop", "dispose"]);
    println!("STALLED {}", elapsed.as_nanos());
}

//! iOS Audio Queue input. Only the recording worker starts, stops and owns the
//! queue. Its callback copies one small buffer, never waits for a receiver, and
//! never touches the network, WAV, meter, recorder or session.

use super::{Live, Mic, PcmStream};
use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

// Two one-shot 5 ms buffers replace the first 10 ms of PCM16. The first can
// reach recognition immediately without doubling the ongoing callback rate.
const BUFFER_BYTES: usize = 320;
const INTRO_BYTES: usize = BUFFER_BYTES / 2;
const BUFFER_COUNT: usize = 8;
const HANDOFF_CAPACITY: usize = 65; // two short + 63 regular buffers = 640 ms
const DURATION: Duration = Duration::from_secs(300);
const MAX_PCM: usize = 300 * 16_000 * 2;

pub(super) struct Packet {
    bytes: [u8; BUFFER_BYTES],
    len: usize,
    first_at: Option<Instant>,
}

// None is a wakeup. Requests are sticky and have priority over queued audio,
// even if there isn't a free slot for the wakeup. A later Stop cannot undo a
// cancellation or interruption. Only the worker may finalize the recording.
#[repr(u8)]
pub(super) enum Request {
    Stop = 1,
    Cancel,
    Interrupt,
}

pub(super) struct Control {
    events: SyncSender<Option<Packet>>,
    request: AtomicU8,
    draining: AtomicBool,
    received: AtomicBool,
    failed: AtomicBool,
}

impl Control {
    pub(super) fn channel() -> (Arc<Self>, Receiver<Option<Packet>>) {
        let (events, inbox) = mpsc::sync_channel(HANDOFF_CAPACITY);
        let control = Self {
            events,
            request: AtomicU8::new(0),
            draining: AtomicBool::new(false),
            received: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        };
        (Arc::new(control), inbox)
    }

    pub(super) fn send(&self, request: Request) {
        let next = request as u8;
        if self.request.fetch_max(next, Ordering::AcqRel) < next {
            let _ = self.events.try_send(None);
        }
    }

    /// Before START there is no cancellation token or callback yet, but an
    /// interruption observer may already have told this worker to stand down.
    pub(super) fn has_request(&self) -> bool {
        self.request.load(Ordering::Acquire) != 0
    }

    pub(super) fn stopping(&self, cancel: &AtomicBool) -> Result<bool, String> {
        let request = self.request.load(Ordering::Acquire);
        if request == Request::Interrupt as u8 {
            return Err("Recording discarded because the app entered the background or audio was interrupted".into());
        }
        if request == Request::Cancel as u8 || cancel.load(Ordering::Acquire) {
            return Err("Microphone recording was cancelled".into());
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(
                "Microphone input failed or fell behind. Recording stopped to avoid losing speech."
                    .into(),
            );
        }
        Ok(request == Request::Stop as u8)
    }

    fn fail(&self) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            let _ = self.events.try_send(None);
        }
    }
}

// AudioToolbox/AudioQueue.h and CoreAudioTypes/CoreAudioBaseTypes.h. The queue,
// timestamps, run loop and packet descriptions are opaque. Only access the
// initialized prefix of AudioQueueBuffer, not the optional VBR fields.
type QueueRef = *mut c_void;
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *const u8,
    size: u32,
}
#[repr(C)]
struct Format {
    sample_rate: f64,
    format_id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits_per_channel: u32,
    reserved: u32,
}
// arm64 iPhoneOS SDK ABI. Check both the native build and the synthetic
// callback path against the SDK, not just against our own stand-in structs.
#[cfg(any(target_os = "ios", target_pointer_width = "64"))]
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<QueueRef>() == 8);
    assert!(offset_of!(Buffer, capacity) == 0);
    assert!(offset_of!(Buffer, data) == 8);
    assert!(offset_of!(Buffer, size) == 16);
    assert!(size_of::<Format>() == 40);
    assert!(offset_of!(Format, sample_rate) == 0);
    assert!(offset_of!(Format, format_id) == 8);
    assert!(offset_of!(Format, flags) == 12);
    assert!(offset_of!(Format, bytes_per_packet) == 16);
    assert!(offset_of!(Format, frames_per_packet) == 20);
    assert!(offset_of!(Format, bytes_per_frame) == 24);
    assert!(offset_of!(Format, channels) == 28);
    assert!(offset_of!(Format, bits_per_channel) == 32);
    assert!(offset_of!(Format, reserved) == 36);
};

const PCM16: Format = Format {
    sample_rate: 16_000.0,
    format_id: u32::from_be_bytes(*b"lpcm"),
    flags: (1 << 2) | (1 << 3), // signed integer, packed, little endian
    bytes_per_packet: 2,
    frames_per_packet: 1,
    bytes_per_frame: 2,
    channels: 1,
    bits_per_channel: 16,
    reserved: 0,
};
type InputCallback =
    unsafe extern "C" fn(*mut c_void, QueueRef, *mut Buffer, *const c_void, u32, *const c_void);

#[cfg(target_os = "ios")]
mod sys {
    use super::*;
    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        pub(super) fn AudioQueueNewInput(
            format: *const Format,
            input: InputCallback,
            context: *mut c_void,
            run_loop: *const c_void,
            mode: *const c_void,
            flags: u32,
            out: *mut QueueRef,
        ) -> i32;
        pub(super) fn AudioQueueAllocateBuffer(
            queue: QueueRef,
            bytes: u32,
            out: *mut *mut Buffer,
        ) -> i32;
        pub(super) fn AudioQueueEnqueueBuffer(
            queue: QueueRef,
            buffer: *mut Buffer,
            count: u32,
            descriptions: *const c_void,
        ) -> i32;
        pub(super) fn AudioQueueStart(queue: QueueRef, time: *const c_void) -> i32;
        pub(super) fn AudioQueueGetProperty(
            queue: QueueRef,
            id: u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
        pub(super) fn AudioQueueFlush(queue: QueueRef) -> i32;
        pub(super) fn AudioQueueStop(queue: QueueRef, immediate: u8) -> i32;
        pub(super) fn AudioQueueDispose(queue: QueueRef, immediate: u8) -> i32;
    }
}

#[cfg(all(test, not(target_os = "ios")))]
#[path = "audio_queue/tests.rs"]
mod sys;
use sys::*;

unsafe extern "C" fn input(
    context: *mut c_void,
    queue: QueueRef,
    buffer: *mut Buffer,
    _: *const c_void,
    _: u32,
    _: *const c_void,
) {
    // SAFETY: Queue holds an Arc at this address until synchronous disposal on
    // the worker. The callback shares only a bounded sender and atomic state.
    let Some(control) = (unsafe { context.cast::<Control>().as_ref() }) else {
        return;
    };
    if control.failed.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: Audio Queue owns this filled buffer, valid until re-enqueue. No
    // native pointer or slice escapes the callback or survives re-enqueue.
    let Some(filled) = (unsafe { buffer.as_ref() }) else {
        return control.fail();
    };
    let len = filled.size as usize;
    if len > BUFFER_BYTES || filled.size > filled.capacity || len % 2 != 0 || filled.data.is_null()
    {
        return control.fail();
    }
    if len != 0 {
        // Timestamp valid input here, even if AudioQueueStart hasn't returned.
        // Only the worker reports it, after it actually retains this packet.
        let first_at = (!control.received.swap(true, Ordering::AcqRel)).then(Instant::now);
        let mut packet = Packet {
            bytes: [0; BUFFER_BYTES],
            len,
            first_at,
        };
        unsafe { ptr::copy_nonoverlapping(filled.data, packet.bytes.as_mut_ptr(), len) };
        if control.events.try_send(Some(packet)).is_err() {
            return control.fail();
        }
    }
    // Capacity is fixed at allocation. Retire only the intro buffers, not
    // partial reads in regular buffers. Flush/stop tails are never recycled.
    if filled.capacity as usize != INTRO_BYTES && !control.draining.load(Ordering::Acquire) {
        let status = unsafe { AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null()) };
        // kAudioQueueErr_EnqueueDuringReset can race the above flag check.
        if status != 0 && !(status == -66632 && control.draining.load(Ordering::Acquire)) {
            control.fail();
        }
    }
}

/// Native launch bookkeeping. Do not query the route or lower worker priority
/// until both the meter and the stream have their first live samples.
pub(super) struct Launch<'a> {
    pub sent: Instant,
    pub after_input: &'a dyn Fn(),
}

pub(super) struct Queue {
    raw: QueueRef,
    control: Arc<Control>,
    started: Option<Instant>,
}

impl Queue {
    /// None means the route didn't support queue setup. Never switch sources
    /// after recording has begun, or turn a callback failure into a fallback.
    pub(super) fn start(
        control: &Arc<Control>,
        mic: Mic,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>, String> {
        let _span = crate::perf::span("voice.ios.queue_start");
        let mut raw = ptr::null_mut();
        // SAFETY: null run loop selects the queue's own callback thread. The
        // Arc's allocation is stable even when the worker moves Queue.
        let status = unsafe {
            AudioQueueNewInput(
                &PCM16,
                input,
                Arc::as_ptr(control).cast_mut().cast(),
                ptr::null(),
                ptr::null(),
                0,
                &mut raw,
            )
        };
        if status != 0 || raw.is_null() {
            return Ok(None);
        }
        let mut queue = Self {
            raw,
            control: control.clone(),
            started: None,
        };
        // Enqueue all 80 ms of steady-state coverage before starting. The
        // one-shot buffers remain queue-owned until synchronous disposal.
        for bytes in [INTRO_BYTES; 2]
            .into_iter()
            .chain([BUFFER_BYTES; BUFFER_COUNT])
        {
            let mut buffer = ptr::null_mut();
            // SAFETY: the queue owns every allocated buffer through disposal,
            // including on partial setup. PCM input has no packet descriptions.
            unsafe {
                if AudioQueueAllocateBuffer(raw, bytes as u32, &mut buffer) != 0
                    || buffer.is_null()
                    || AudioQueueEnqueueBuffer(raw, buffer, 0, ptr::null()) != 0
                {
                    return queue.unsupported();
                }
            }
        }
        if cancelled() {
            return Err("Recording interrupted during setup".into());
        }
        let started = Instant::now();
        if unsafe { AudioQueueStart(raw, ptr::null()) } != 0 {
            return queue.unsupported();
        }
        queue.started = Some(started);
        // Give local input 24 preferred I/O cycles *after* a successful
        // start, not during a blocking OS call. A headset can take longer
        // to establish its route. Neither limit applies to a running queue.
        let deadline = match mic {
            Mic::PhoneOrWired => Instant::now() + Duration::from_millis(120),
            Mic::Automatic => started + Duration::from_secs(1),
        };
        while !control.received.load(Ordering::Acquire) && !queue.running() {
            if cancelled() {
                return Err("Recording interrupted during setup".into());
            }
            // Input can arrive *inside* the property query, even if it
            // returns a stale IsRunning flag right at the deadline.
            if control.received.load(Ordering::Acquire) {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return queue.unsupported();
            }
            std::thread::sleep(remaining.min(Duration::from_millis(2)));
        }
        Ok(Some(queue))
    }

    fn unsupported(mut self) -> Result<Option<Self>, String> {
        self.close(false)?;
        if self.control.received.load(Ordering::Acquire)
            || self.control.failed.load(Ordering::Acquire)
        {
            return Err("Microphone input failed during startup".into());
        }
        Ok(None)
    }

    fn running(&self) -> bool {
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: kAudioQueueProperty_IsRunning is a UInt32 property.
        let status = unsafe {
            AudioQueueGetProperty(
                self.raw,
                u32::from_be_bytes(*b"aqrn"),
                ptr::from_mut(&mut value).cast(),
                &mut size,
            )
        };
        status == 0 && size == size_of::<u32>() as u32 && value != 0
    }

    fn close(&mut self, keep: bool) -> Result<(), String> {
        let raw = std::mem::replace(&mut self.raw, ptr::null_mut());
        if raw.is_null() {
            return Ok(());
        }
        let _span = crate::perf::span("voice.ios.queue_stop");
        self.control.draining.store(true, Ordering::Release);
        // SAFETY: only this worker closes the queue, never a callback. Attempt
        // all cleanup even when flush or stop fails. A synchronous disposal
        // also frees the buffers and guarantees no subsequent callbacks.
        let flush = if keep {
            unsafe { AudioQueueFlush(raw) }
        } else {
            0
        };
        let stop = if self.started.is_some() {
            unsafe { AudioQueueStop(raw, 1) }
        } else {
            0
        };
        if unsafe { AudioQueueDispose(raw, 1) } != 0 {
            // An unsuccessful disposal cannot prove that the callback pointer
            // is dead. Retain its small context rather than risk a use-after-free.
            self.control.fail();
            std::mem::forget(self.control.clone());
            return Err("Cannot dispose of microphone input".into());
        }
        if flush != 0 || stop != 0 {
            return Err("Cannot finish recording microphone audio".into());
        }
        Ok(())
    }

    pub(super) fn record(
        mut self,
        inbox: &Receiver<Option<Packet>>,
        cancel: &AtomicBool,
        live: &Live,
        stream: &mut PcmStream,
        launch: Option<Launch<'_>>,
        release_mic: impl FnOnce(),
    ) -> Result<Vec<u8>, String> {
        let sent = launch.as_ref().map(|l| l.sent);
        let started = self.started.ok_or("Microphone input was not started")?;
        let mut audio = Vec::new();
        let mut meter = super::PcmMeter::default();
        loop {
            let remaining = DURATION.saturating_sub(started.elapsed());
            if self.control.stopping(cancel)? || remaining.is_zero() || audio.len() == MAX_PCM {
                self.close(true)?;
                break;
            }
            match inbox.recv_timeout(remaining.min(Duration::from_secs(1))) {
                Ok(Some(packet)) => {
                    packet.append(&mut audio, &mut meter, live, stream, started, sent)?;
                    if packet.first_at.is_some() {
                        // Only while live. An already stopped recording drains
                        // at full speed and gains nothing from an extra frame.
                        stream.send_intro()?;
                        if let Some(launch) = &launch {
                            (launch.after_input)();
                        }
                    }
                    if live.requested.swap(false, Ordering::AcqRel) {
                        live.publish(super::pcm_wav(&audio).ok());
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    self.control.stopping(cancel)?;
                    if started.elapsed() < DURATION {
                        return Err("Microphone stopped providing audio".into());
                    }
                }
            }
        }
        // No more producers after synchronous disposal. A new pull needn't
        // wait for this recording's buffered tail or a full-size WAV copy.
        release_mic();
        // Check callback failures before sending
        // any remaining frames and include the synchronous flush/stop tail.
        self.control.stopping(cancel)?;
        for packet in inbox.try_iter().flatten() {
            self.control.stopping(cancel)?;
            packet.append(&mut audio, &mut meter, live, stream, started, sent)?;
        }
        super::pcm_wav(&audio)
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = self.close(false);
    }
}

impl Packet {
    fn append(
        &self,
        audio: &mut Vec<u8>,
        meter: &mut super::PcmMeter,
        live: &Live,
        stream: &mut PcmStream,
        started: Instant,
        sent: Option<Instant>,
    ) -> Result<(), String> {
        // Match recordForDuration's exact five-minute cap, including a callback
        // that straddles it. No other stop may truncate a complete sample.
        let bytes = &self.bytes[..self.len.min(MAX_PCM - audio.len())];
        stream.push(bytes)?;
        audio.extend_from_slice(bytes);
        if let Some(at) = self.first_at {
            if let Some(sent) = sent {
                crate::perf::record("voice.ios.first_pcm", sent.elapsed());
            }
            crate::perf::record(
                "voice.ios.queue_to_callback",
                at.saturating_duration_since(started),
            );
            // A real level is independent of transport readiness.
            live.level(super::pcm_level(bytes));
            // Use callback arrival, not worker scheduling or meter delivery.
            stream.captured(at);
        }
        meter.push(bytes, live);
        Ok(())
    }
}

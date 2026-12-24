//! Microphone capture. Native setup, control and teardown stay on a recording worker.

#[cfg(any(target_os = "ios", test))]
mod audio_queue;
#[cfg(any(target_os = "ios", test))]
mod mic_slot;
#[cfg(any(target_os = "ios", test))]
mod record_session;
#[cfg(any(target_os = "ios", test))]
pub(crate) mod startup;

use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

#[derive(Default)]
struct Live {
    requested: AtomicBool,
    state: Mutex<LiveState>,
    #[cfg(any(target_os = "ios", test))]
    first_level: std::sync::OnceLock<std::sync::Arc<tokio::sync::Notify>>,
    #[cfg(any(target_os = "ios", test))]
    startup: startup::Receipt,
}
#[derive(Default)]
struct LiveState {
    snapshot: Option<Vec<u8>>,
    levels: std::collections::VecDeque<f32>,
    error: Option<String>,
}
impl Live {
    fn snapshot(&self) -> Option<Vec<u8>> {
        let result = self.state.try_lock().ok()?.snapshot.take();
        if result.is_none() {
            self.requested.store(true, Ordering::Release);
        }
        result
    }
    fn level(&self, level: f32) {
        if let Ok(mut state) = self.state.lock() {
            if state.levels.len() == 24 {
                state.levels.pop_front();
            }
            state.levels.push_back(if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                0.0
            });
            // Only the first sample bypasses the UI's meter timer. Release
            // the lock before waking its nonblocking reader. Levels already
            // present at registration are read by the initial UI poll.
            #[cfg(any(target_os = "ios", test))]
            if state.levels.len() == 1 {
                drop(state);
                if let Some(changed) = self.first_level.get() {
                    changed.notify_one();
                }
            }
        }
    }
    fn publish(&self, bytes: Option<Vec<u8>>) {
        if let Ok(mut state) = self.state.lock() {
            state.snapshot = bytes;
        }
    }
    fn complete(&self, result: &Result<Vec<u8>, String>) {
        if let Err(error) = result {
            if let Ok(mut state) = self.state.lock() {
                state.error = Some(error.clone());
            }
        }
    }
}

/// The sender lives only on the capture worker. A slow consumer must fail closed:
/// dropping audio would change the words heard by the transcription service.
#[derive(Default)]
struct PcmStream {
    sender: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    pending: Vec<u8>,
    // Bytes already delivered from the first 50 ms window, never padding.
    sent_prefix: usize,
    #[cfg(any(target_os = "ios", test))]
    first_pcm: Option<Instant>,
    #[cfg(any(target_os = "ios", test))]
    startup: Option<(startup::Setup, startup::Receipt)>,
}
impl PcmStream {
    fn new(sender: Option<tokio::sync::mpsc::Sender<Vec<i16>>>) -> Self {
        Self { sender, ..Self::default() }
    }
    /// Only a nonempty, retained PCM sample counts. Neither native readiness
    /// nor assembling the first 50 ms transport frame is this boundary.
    #[cfg(any(target_os = "ios", test))]
    fn captured(&mut self, at: Instant) {
        self.first_pcm.get_or_insert(at);
        if let Some((setup, receipt)) = self.startup.take() {
            let _ = receipt.audio.set(setup.finish(at));
        }
    }
    /// Let both recognizers start on the first live input packet. Keep the
    /// next frame aligned to the original 50 ms boundary (normally 5 + 45).
    #[cfg(any(target_os = "ios", test))]
    fn send_intro(&mut self) -> Result<(), String> {
        debug_assert_eq!(self.sent_prefix, 0);
        self.sent_prefix = self.pending.len();
        self.send_pending()
    }
    fn push(&mut self, mut pcm: &[u8]) -> Result<(), String> {
        if self.sender.is_none() {
            return Ok(());
        }
        while !pcm.is_empty() {
            let target = 1600 - self.sent_prefix;
            let count = (target - self.pending.len()).min(pcm.len());
            self.pending.extend_from_slice(&pcm[..count]);
            pcm = &pcm[count..];
            if self.pending.len() == target {
                self.send_pending()?;
                self.sent_prefix = 0;
            }
        }
        Ok(())
    }
    fn send_pending(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let samples = self
            .pending
            .chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect();
        self.sender.as_ref().ok_or("PCM stream is closed")?.try_send(samples)
            .map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) =>
                    "Live transcription cannot keep up with microphone audio. Recording stopped to avoid losing speech.".to_owned(),
                tokio::sync::mpsc::error::TrySendError::Closed(_) =>
                    "Live transcription audio stream closed unexpectedly".to_owned(),
            })?;
        self.pending.clear();
        Ok(())
    }
    fn finish(&mut self) -> Result<(), String> {
        if self.pending.len() % 2 != 0 {
            return Err("Microphone returned an incomplete PCM sample".into());
        }
        self.send_pending()?;
        self.sender.take();
        Ok(())
    }
}

/// Incremental file reader for AVAudioRecorder's growing WAV. Chunk lengths may
/// remain placeholders until stop, so only the data offset and actual file size
/// are used. Header scans and each read allocation are bounded.
#[cfg(any(target_os = "ios", test))]
#[derive(Default)]
struct WavPcmTail {
    offset: Option<u64>,
}
#[cfg(any(target_os = "ios", test))]
impl WavPcmTail {
    fn poll(&mut self, path: &std::path::Path, stream: &mut PcmStream) -> Result<(), String> {
        use std::io::{Read, Seek, SeekFrom};
        if stream.sender.is_none() {
            return Ok(());
        }
        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("Cannot read live microphone audio: {e}"))?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        if size > 10 * 1024 * 1024 {
            return Err("Recorded audio exceeds the 10 MiB limit".into());
        }
        if self.offset.is_none() {
            self.offset = Self::data_offset(&mut file, size)?;
        }
        let Some(mut offset) = self.offset else {
            return Ok(());
        };
        if size < offset {
            return Err("Microphone audio file shrank during recording".into());
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
        let mut buffer = [0u8; 1600];
        while offset < size {
            let count = (size - offset).min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count])
                .map_err(|e| e.to_string())?;
            // On the file fallback we can only measure first readable PCM.
            let complete_sample = stream.pending.len() + count >= 2;
            stream.push(&buffer[..count])?;
            if stream.first_pcm.is_none() && complete_sample {
                stream.captured(Instant::now());
            }
            offset += count as u64;
            self.offset = Some(offset);
        }
        Ok(())
    }

    fn data_offset(file: &mut std::fs::File, size: u64) -> Result<Option<u64>, String> {
        use std::io::{Read, Seek, SeekFrom};
        if size < 12 {
            return Ok(None);
        }
        let mut header = [0u8; 12];
        file.read_exact(&mut header).map_err(|e| e.to_string())?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err("Microphone did not produce WAV audio".into());
        }
        let mut offset = 12u64;
        let mut valid_format = false;
        while offset + 8 <= size && offset <= 65536 {
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| e.to_string())?;
            let mut chunk = [0u8; 8];
            file.read_exact(&mut chunk).map_err(|e| e.to_string())?;
            let len = u32::from_le_bytes(chunk[4..].try_into().unwrap()) as u64;
            if &chunk[..4] == b"data" {
                if !valid_format {
                    return Err("Microphone WAV format is not mono PCM16 at 16 kHz".into());
                }
                return Ok(Some(offset + 8));
            }
            if &chunk[..4] == b"fmt " {
                if len < 16 {
                    return Err("Microphone WAV format header is invalid".into());
                }
                if offset + 24 > size {
                    return Ok(None);
                }
                let mut format = [0u8; 16];
                file.read_exact(&mut format).map_err(|e| e.to_string())?;
                valid_format = u16::from_le_bytes(format[..2].try_into().unwrap()) == 1
                    && u16::from_le_bytes(format[2..4].try_into().unwrap()) == 1
                    && u32::from_le_bytes(format[4..8].try_into().unwrap()) == 16000
                    && u16::from_le_bytes(format[12..14].try_into().unwrap()) == 2
                    && u16::from_le_bytes(format[14..].try_into().unwrap()) == 16;
            }
            offset += 8 + len + len % 2;
        }
        if offset > 65536 {
            return Err("Microphone WAV header exceeds the 64 KiB limit".into());
        }
        Ok(None)
    }
}

fn pcm_level(pcm: &[u8]) -> f32 {
    let count = pcm.len() / 2;
    if count == 0 {
        return 0.0;
    }
    (pcm.chunks_exact(2)
        .map(|s| {
            let value = i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0;
            value * value
        })
        .sum::<f64>()
        / count as f64)
        .sqrt() as f32
}

#[derive(Default)]
struct PcmMeter {
    // At 16 kHz, 800 complete samples represent exactly 50ms. Preserve partial
    // windows across pipe reads so cadence never depends on subprocess buffering.
    window: Vec<u8>,
}
impl PcmMeter {
    fn push(&mut self, mut pcm: &[u8], live: &Live) {
        while !pcm.is_empty() {
            let count = (1600 - self.window.len()).min(pcm.len());
            self.window.extend_from_slice(&pcm[..count]);
            pcm = &pcm[count..];
            if self.window.len() == 1600 {
                live.level(pcm_level(&self.window));
                self.window.clear();
            }
        }
    }
}

// AVAudioRecorder's in-progress file can have placeholder chunk sizes. Walk chunks,
// not fixed offsets: native WAV files may include JUNK/FLLR before their data.
fn current_wav(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.len() < 44
        || bytes.len() > 10 * 1024 * 1024
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WAVE"
    {
        return None;
    }
    let mut offset = 12usize;
    let mut alignment = None;
    while offset.checked_add(8)? <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        if &bytes[offset..offset + 4] == b"fmt " {
            if size < 16 || offset.checked_add(8 + size)? > bytes.len() {
                return None;
            }
            if u16::from_le_bytes(bytes[offset + 8..offset + 10].try_into().ok()?) != 1 {
                return None;
            }
            alignment =
                Some(u16::from_le_bytes(bytes[offset + 20..offset + 22].try_into().ok()?) as usize);
        }
        if &bytes[offset..offset + 4] == b"data" {
            let alignment = alignment.filter(|a| *a > 0)?;
            let available = bytes.len() - offset - 8;
            let size = available / alignment * alignment;
            if size == 0 {
                return None;
            }
            bytes.truncate(offset + 8 + size);
            bytes[offset + 4..offset + 8].copy_from_slice(&(size as u32).to_le_bytes());
            let riff_size = (bytes.len() - 8) as u32;
            bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
            return Some(bytes);
        }
        offset = offset
            .checked_add(8)?
            .checked_add(size)?
            .checked_add(size % 2)?;
    }
    None
}

/// One clock per gesture, including any wait for the preceding mic owner.
#[derive(Clone, Copy)]
struct PullTiming {
    swipe: Instant,
    start: Instant,
}

#[cfg(any(target_os = "ios", test))]
impl PullTiming {
    fn report(self, request: Instant, pcm: Instant, direct: bool) {
        let travel = self.start.saturating_duration_since(self.swipe);
        let dispatch = request.saturating_duration_since(self.start);
        let capture = pcm.saturating_duration_since(self.start);
        let total = pcm.saturating_duration_since(self.swipe);
        if direct {
            crate::perf::record("voice.ios.start_to_pcm", capture);
            crate::perf::record("voice.ios.swipe_to_pcm", total);
        } else {
            crate::perf::record("voice.ios.swipe_to_wav_pcm", total);
        }
        // Local device log only. Never do I/O in the callback or on startup.
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.;
        log::info!(
            "mic_start source={} swipe_to_start_ms={:.2} start_to_request_ms={:.2} start_to_pcm_ms={:.2} swipe_to_pcm_ms={:.2}",
            if direct { "queue" } else { "wav" }, ms(travel), ms(dispatch), ms(capture), ms(total),
        );
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) enum Mic {
    Automatic,
    #[default]
    PhoneOrWired,
}

/// An upward composer pan can prepare the iOS worker and interruption observers.
/// Dropping it closes the start channel without permission or microphone access.
/// Other platforms keep their original lazy start.
#[derive(Default)]
pub(crate) struct Preparation {
    pull: Option<PullTiming>,
    #[cfg(target_os = "ios")]
    mic: Mic,
    #[cfg(target_os = "ios")]
    pending: Option<imp::Pending>,
}

impl Preparation {
    pub(crate) fn unprepared(_mic: Mic) -> Self {
        Self {
            #[cfg(target_os = "ios")]
            mic: _mic,
            ..Self::default()
        }
    }

    pub(crate) fn for_pull(at: Instant, mic: Mic) -> Self {
        Self {
            pull: Some(PullTiming { swipe: at, start: at }),
            #[cfg(target_os = "ios")]
            pending: imp::prepare(true, mic).ok(),
            ..Self::unprepared(mic)
        }
    }

    pub(crate) fn reached_start(&mut self, at: Instant) {
        if let Some(pull) = &mut self.pull {
            pull.start = at;
            crate::perf::record("voice.swipe_to_start", at.saturating_duration_since(pull.swipe));
        }
    }

    /// Enqueue START now, not on the first poll of the returned future. Only
    /// the iOS path is safe on the input thread. Other backends start inline.
    pub(crate) fn start_stream(
        self,
        pcm: tokio::sync::mpsc::Sender<Vec<i16>>,
        cancel: std::sync::Arc<AtomicBool>,
    ) -> Result<impl std::future::Future<Output = Result<Recording, String>>, String> {
        if cancel.load(Ordering::Acquire) {
            return Err("Microphone recording was cancelled".into());
        }
        #[cfg(target_os = "ios")]
        {
            let (worker, ready) = imp::request(self, Some(pcm), cancel)?;
            // Wrap the worker before yielding. Even an unpolled, abandoned
            // startup must send Cancel if the worker just reported success.
            let recording = Recording { worker: Some(worker) };
            Ok(after_native_start(ready, recording))
        }
        #[cfg(not(target_os = "ios"))]
        Ok(std::future::ready(Ok(Recording::start_stream(pcm)?)))
    }
}

#[cfg(any(target_os = "ios", test))]
type NativeReady = futures::channel::oneshot::Receiver<Result<(), String>>;

#[cfg(any(target_os = "ios", test))]
async fn after_native_start<T>(ready: NativeReady, recording: T) -> Result<T, String> {
    ready.await.map_err(|_| "Audio recording worker stopped during startup")??;
    Ok(recording)
}

#[cfg(test)]
mod readiness_tests {
    use super::*;
    use futures::{FutureExt, channel::oneshot};

    #[test]
    fn swipe_timing_starts_before_the_threshold_and_ignores_later_samples() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        let up = Instant::now();
        for travel in [0, 50] {
            let mut prep = Preparation::for_pull(up, Mic::Automatic);
            prep.reached_start(up + ms(travel));
            let pull = prep.pull.unwrap();
            let request = pull.start + ms(3);
            let mut stream = PcmStream::default();
            let reading = startup::Receipt::default();
            stream.startup = Some((startup::Setup {
                pull: Some(pull), direct: true, sent: request, worker: request,
                reserved: request, permitted: request, configured: request,
                activated: request, ready: request + ms(3),
            }, reading.clone()));
            assert!(stream.first_pcm.is_none());
            assert!(reading.audio.get().is_none());
            stream.captured(request + ms(8));
            stream.captured(request + ms(65));
            let report = reading.audio.get().unwrap();
            assert_eq!(report.ready, ms(6));
            assert_eq!(report.audio, ms(11));
            assert_eq!(report.travel, Some(ms(travel)));
            assert_eq!(report.longest, ("Waiting for samples", ms(5)));
            assert!(reading.input.get().is_none());
            let pcm = stream.first_pcm.unwrap();
            assert_eq!(pcm.duration_since(pull.swipe), ms(travel + 11));
            assert_eq!(pcm.duration_since(pull.start), ms(11));
            pull.report(request, pcm, true);
        }
        assert!(Preparation::default().pull.is_none());
    }

    #[test]
    fn native_success_is_required_even_when_the_worker_is_prepared() {
        let (signal, ready) = oneshot::channel();
        let mut waiting = Box::pin(after_native_start(ready, 42));
        assert!(waiting.as_mut().now_or_never().is_none());
        signal.send(Ok(())).unwrap();
        assert_eq!(waiting.now_or_never(), Some(Ok(42)));

        let (signal, ready) = oneshot::channel();
        signal.send(Err("access denied".into())).unwrap();
        assert_eq!(after_native_start(ready, 42).now_or_never(), Some(Err("access denied".into())));
        let (signal, ready) = oneshot::channel();
        drop(signal);
        assert!(matches!(after_native_start(ready, 42).now_or_never(), Some(Err(_))));
    }

    #[test]
    fn abandoned_start_releases_capture_before_or_after_native_success() {
        for signaled in [false, true] {
            let (signal, ready) = oneshot::channel();
            let owned = std::sync::Arc::new(());
            let waiting = after_native_start(ready, owned.clone());
            if signaled {
                signal.send(Ok(())).unwrap();
                drop(waiting);
            } else {
                drop(waiting);
                assert!(signal.is_canceled());
            }
            assert_eq!(std::sync::Arc::strong_count(&owned), 1);
        }
    }
}

pub struct Recording {
    #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
    worker: Option<imp::Worker>,
}

impl Recording {
    #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
    pub(crate) fn startup(&self) -> Option<startup::Receipt> {
        self.worker.as_ref().map(|worker| worker.live.startup.clone())
    }

    #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
    pub(crate) fn watch_first_level(&self, changed: &std::sync::Arc<tokio::sync::Notify>) {
        if let Some(worker) = &self.worker {
            let _ = worker.live.first_level.set(changed.clone());
        }
    }

    /// Nonblocking capture/stream failure polling. Errors are retained until drop.
    pub fn error(&self) -> Option<String> {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        {
            self.worker
                .as_ref()?
                .live
                .state
                .try_lock()
                .ok()?
                .error
                .clone()
        }
        #[cfg(not(any(target_os = "ios", target_os = "linux", target_os = "android")))]
        {
            None
        }
    }

    /// Stream mono 16 kHz signed PCM16 in chunks of up to 50 ms through a bounded channel.
    /// Call off the UI thread, just like `start`. Overflow stops capture with an
    /// error rather than silently dropping speech. Drop cancels without flushing.
    pub fn start_stream(pcm: tokio::sync::mpsc::Sender<Vec<i16>>) -> Result<Self, String> {
        Self::start_inner(Some(pcm))
    }
    /// Nonblocking demand/poll API. The first call requests a worker-built WAV;
    /// poll until Some, then request the next snapshot at the desired cadence.
    pub fn snapshot(&self) -> Option<Vec<u8>> {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        {
            self.worker.as_ref()?.live.snapshot()
        }
        #[cfg(not(any(target_os = "ios", target_os = "linux", target_os = "android")))]
        {
            None
        }
    }

    /// Latest (at most 24) normalized microphone RMS amplitudes, oldest first.
    pub fn levels(&self) -> Vec<f32> {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        {
            self.worker
                .as_ref()
                .and_then(|w| w.live.state.try_lock().ok())
                .map(|s| s.levels.iter().copied().collect())
                .unwrap_or_default()
        }
        #[cfg(not(any(target_os = "ios", target_os = "linux", target_os = "android")))]
        {
            Vec::new()
        }
    }
    /// Call off the UI thread: permission approval can take up to two minutes.
    pub fn start() -> Result<Self, String> {
        Self::start_inner(None)
    }

    fn start_inner(pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>) -> Result<Self, String> {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        {
            Ok(Self {
                worker: Some(imp::start(pcm)?),
            })
        }
        #[cfg(not(any(target_os = "ios", target_os = "linux", target_os = "android")))]
        {
            let _ = pcm;
            Err("Microphone recording is supported only on iOS and Linux, not on this desktop preview platform.".into())
        }
    }

    /// Signal the iOS worker in the release gesture's turn. Never join on the
    /// UI thread. `stop()` must still collect and validate the worker result.
    pub(crate) fn request_stop(&self) {
        #[cfg(target_os = "ios")]
        if let Some(worker) = self.worker.as_ref() {
            worker.request_stop();
        }
    }

    pub fn stop(mut self) -> Result<Vec<u8>, String> {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        {
            self.worker
                .take()
                .ok_or("Recording already stopped")?
                .finish(true)
        }
        #[cfg(not(any(target_os = "ios", target_os = "linux", target_os = "android")))]
        {
            let _ = &mut self;
            Err("Microphone recording is supported only on iOS and Linux, not on this desktop preview platform.".into())
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        #[cfg(any(target_os = "ios", target_os = "linux", target_os = "android"))]
        if let Some(worker) = self.worker.take() {
            worker.cancel();
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios", test))]
fn pcm_wav(pcm: &[u8]) -> Result<Vec<u8>, String> {
    if pcm.is_empty() || pcm.len() % 2 != 0 || pcm.len() > 9_600_000 {
        return Err("Microphone returned empty, incomplete, or over-limit audio".into());
    }
    let size = pcm.len() as u32;
    let mut bytes = Vec::with_capacity(44 + pcm.len());
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&16000u32.to_le_bytes());
    bytes.extend_from_slice(&32000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(pcm);
    Ok(bytes)
}

#[cfg(test)]
mod android_audio_tests {
    #[test]
    fn maximum_android_pcm_is_accepted_without_truncation() {
        let mut pcm = vec![0; 9_600_000];
        pcm[9_599_998..].copy_from_slice(&i16::MIN.to_le_bytes());
        let wav = super::pcm_wav(&pcm).unwrap();
        assert_eq!(wav.len(), 9_600_044);
        assert_eq!(&wav[44..], pcm);
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 9_600_036);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 9_600_000);
    }

    #[test]
    fn native_acceptance_hook_is_android_debug_only() {
        use syn::parse::Parser;
        let file = syn::parse_file(include_str!("voice_capture.rs")).unwrap();
        let module = file.items.iter().find_map(|item| match item {
            syn::Item::Mod(module) if module.ident == "android_acceptance" => Some(module),
            _ => None,
        }).expect("Native acceptance module missing");
        let cfg = module.attrs.iter().find(|a| a.path().is_ident("cfg")).unwrap();
        let syn::Meta::List(cfg) = &cfg.meta else { panic!("Expected cfg list") };
        let all: syn::Meta = syn::parse2(cfg.tokens.clone()).unwrap();
        let syn::Meta::List(all) = all else { panic!("Expected all gate") };
        assert!(all.path.is_ident("all"));
        let gates = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
            .parse2(all.tokens).unwrap();
        assert_eq!(gates.len(), 2);
        assert!(gates.iter().any(|gate| matches!(gate, syn::Meta::Path(path) if path.is_ident("debug_assertions"))));
        assert!(gates.iter().any(|gate| matches!(gate, syn::Meta::NameValue(value)
            if value.path.is_ident("target_os") && matches!(&value.value,
                syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) if text.value() == "android"))));
    }

    #[test]
    fn wav_validates_limits_and_encodes_mono_16khz() {
        assert!(super::pcm_wav(&[]).is_err());
        assert!(super::pcm_wav(&[1]).is_err());
        assert!(super::pcm_wav(&vec![0; 9_600_002]).is_err());
        let wav = super::pcm_wav(&[1, 0, 255, 127]).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 4);
        assert_eq!(&wav[44..], &[1, 0, 255, 127]);
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use std::{sync::{Arc, mpsc}, thread, time::{Duration, Instant}};
    static RESERVED: AtomicBool = AtomicBool::new(false);
    struct Reservation;
    impl Drop for Reservation {
        fn drop(&mut self) { RESERVED.store(false, Ordering::Release); }
    }
    struct Capture;
    impl Drop for Capture {
        fn drop(&mut self) { crate::android_services::audio_stop(); }
    }
    pub(super) struct Worker {
        pub(super) live: Arc<Live>,
        command: mpsc::Sender<bool>,
        join: thread::JoinHandle<Result<Vec<u8>, String>>,
    }
    impl Worker {
        pub(super) fn cancel(self) { let _ = self.command.send(false); }
        pub(super) fn finish(self, keep: bool) -> Result<Vec<u8>, String> {
            let _ = self.command.send(keep);
            self.join.join().map_err(|_| "Microphone worker panicked".to_owned())?
        }
    }
    pub(super) fn start(pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>) -> Result<Worker, String> {
        RESERVED.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Another microphone recording is active".to_owned())?;
        let reservation = Reservation;
        let live = Arc::new(Live::default());
        let worker_live = live.clone();
        let (command, commands) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let join = thread::Builder::new().name("android-audio".into()).spawn(move || {
            let _reservation = reservation;
            if let Err(error) = crate::android_services::audio_start() {
                let _ = ready.send(Err(error));
                return Ok(Vec::new());
            }
            let _capture = Capture;
            if ready.send(Ok(())).is_err() { return Ok(Vec::new()); }
            let result = (|| {
                let mut stream = PcmStream::new(pcm);
                let mut meter = PcmMeter::default();
                let mut audio = Vec::new();
                let start = Instant::now();
                loop {
                    match commands.try_recv() {
                        Ok(false) | Err(mpsc::TryRecvError::Disconnected) => return Ok(Vec::new()),
                        Ok(true) => break,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    if start.elapsed() >= Duration::from_secs(300) { break; }
                    let bytes = crate::android_services::audio_read()?;
                    if audio.len() + bytes.len() > 9_600_000 { break; }
                    stream.push(&bytes)?;
                    meter.push(&bytes, &worker_live);
                    audio.extend_from_slice(&bytes);
                    if worker_live.requested.swap(false, Ordering::AcqRel) {
                        worker_live.publish(pcm_wav(&audio).ok());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                stream.finish()?;
                pcm_wav(&audio)
            })();
            worker_live.complete(&result);
            result
        }).map_err(|e| e.to_string())?;
        match started.recv() {
            Ok(Ok(())) => Ok(Worker { live, command, join }),
            Ok(Err(error)) => { let _ = join.join(); Err(error) },
            Err(_) => { let _ = join.join(); Err("Microphone worker failed to start".into()) }
        }
    }
}

/// Isolated instrumentation entry point. Never compiled into release libraries.
/// It calls the real Recording worker and JNI bridge, not a substitute recorder.
#[cfg(all(target_os = "android", debug_assertions))]
mod android_acceptance {
    use super::*;
    use jni::{JNIEnv, objects::{JClass, JObject}, sys::jstring};
    use std::{thread, time::{Duration, Instant}};

    fn wait(mut condition: impl FnMut() -> Result<bool, String>) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if condition()? { return Ok(()); }
            if Instant::now() >= deadline { return Err("Native capture acceptance timed out".into()); }
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn verify_wav(bytes: &[u8]) -> Result<(), String> {
        if bytes.len() < 1644 || bytes.len() > 9_600_044
            || bytes != pcm_wav(&bytes[44..])?.as_slice() {
            return Err("Production worker did not produce canonical nonempty PCM16 WAV".into());
        }
        Ok(())
    }
    fn captured(recording: &Recording) -> Result<Vec<u8>, String> {
        let mut snapshot = None;
        wait(|| {
            if let Some(error) = recording.error() { return Err(error); }
            snapshot = recording.snapshot();
            Ok(snapshot.as_ref().is_some_and(|bytes| bytes.len() >= 3244))
        })?;
        let bytes = snapshot.ok_or("Missing requested snapshot")?;
        verify_wav(&bytes)?;
        let levels = recording.levels();
        if levels.is_empty() || levels.len() > 24 || levels.iter().any(|x| !x.is_finite() || !(0.0..=1.0).contains(x)) {
            return Err("Worker did not publish bounded microphone levels".into());
        }
        Ok(bytes)
    }
    fn run(env: &mut JNIEnv, helper: &JObject, scenario: i32) -> Result<String, String> {
        match scenario {
            0 => {
                let (sender, mut receiver) = tokio::sync::mpsc::channel(128);
                let recording = Recording::start_stream(sender)?;
                if Recording::start().is_ok() { return Err("Duplicate Rust capture succeeded".into()); }
                let snapshot = captured(&recording)?;
                let wav = recording.stop()?;
                verify_wav(&wav)?;
                if !wav[44..].starts_with(&snapshot[44..]) { return Err("Snapshot is not final WAV prefix".into()); }
                let mut samples = Vec::new();
                while let Ok(frame) = receiver.try_recv() {
                    if frame.is_empty() || frame.len() > 800 { return Err("Invalid streaming PCM frame".into()); }
                    samples.extend(frame.into_iter().flat_map(i16::to_le_bytes));
                }
                if samples != wav[44..] || !receiver.is_closed() { return Err("Streaming PCM differs from production WAV or sender retained".into()); }
                Ok(format!("PASS capture snapshot levels stream exact WAV bytes={}", wav.len()))
            }
            1 => {
                let (sender, mut receiver) = tokio::sync::mpsc::channel(128);
                let recording = Recording::start_stream(sender)?;
                captured(&recording)?;
                let started = Instant::now();
                drop(recording);
                if started.elapsed() > Duration::from_millis(100) { return Err("Drop blocked caller".into()); }
                wait(|| Ok(receiver.is_closed()))?;
                while receiver.try_recv().is_ok() {}
                // Release must include reservation and real AudioRecord cleanup.
                let mut next = None;
                wait(|| match Recording::start() {
                    Ok(recording) => { next = Some(recording); Ok(true) }
                    Err(error) if error.contains("Another microphone") => Ok(false),
                    Err(error) => Err(error),
                })?;
                let next = next.ok_or("Canceled capture did not release reservation")?;
                captured(&next)?;
                verify_wav(&next.stop()?)?;
                Ok("PASS nonblocking cancel closes stream and restart captures real PCM".into())
            }
            2 => {
                let (sender, _receiver) = tokio::sync::mpsc::channel(1);
                let recording = Recording::start_stream(sender)?;
                wait(|| Ok(recording.error().is_some()))?;
                let error = recording.stop().expect_err("Backpressure must fail closed");
                if !error.contains("keep up") { return Err(error); }
                let next = Recording::start()?;
                captured(&next)?;
                verify_wav(&next.stop()?)?;
                Ok("PASS real microphone backpressure errors and releases reservation".into())
            }
            3 | 4 => {
                let recording = Recording::start()?;
                captured(&recording)?;
                let method = if scenario == 3 { "onPause" } else { "onDestroy" };
                env.call_method(helper, method, "()V", &[]).map_err(|e| e.to_string())?;
                wait(|| Ok(recording.error().is_some()))?;
                if recording.stop().is_ok() { return Err("Lifecycle interruption returned successful WAV".into()); }
                if Recording::start().is_ok() { return Err("Background capture succeeded".into()); }
                Ok(format!("PASS {method} fails closed through real JNI worker"))
            }
            _ => Err("Unknown acceptance scenario".into()),
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_org_jcode_mobile_rustaudiotests_RustAudioInstrumentation_nativeRun(
        mut env: JNIEnv, _: JClass, helper: JObject, scenario: i32,
    ) -> jstring {
        // Initialize only platform services. Never start GPUI, auth, or voice sending.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: nativeInit does not push/pop JNI local frames or retain
            // local references. It promotes helper to a GlobalRef before return.
            let bridge_env = unsafe { env.unsafe_clone() };
            let bridge_helper = env.new_local_ref(&helper).map_err(|e| e.to_string())?;
            crate::android_services::Java_org_jcode_mobile_AndroidServices_nativeInit(bridge_env, bridge_helper);
            run(&mut env, &helper, scenario)
        })).unwrap_or_else(|_| Err("Native acceptance panicked".into()));
        let text = result.unwrap_or_else(|e| format!("FAIL {e}"));
        env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }
}

#[cfg(target_os = "ios")]
pub(crate) use imp::warm_session;

#[cfg(target_os = "ios")]
mod imp {
    use super::audio_queue::{Control, Launch, Queue, Request};
    use super::record_session::{self, Profile, Session, Setup};
    use super::startup::{self, Input};
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_foundation::NSString;
    use std::{
        fs::{self, File, OpenOptions},
        io::Read,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVAudioSessionInterruptionNotification: *mut AnyObject;
        static AVAudioSessionCategorySoloAmbient: &'static NSString;
        static AVAudioSessionCategoryRecord: &'static NSString;
        static AVAudioSessionModeDefault: &'static NSString;
        static AVAudioSessionPortBluetoothHFP: &'static NSString;
        static AVAudioSessionPortBuiltInMic: &'static NSString;
    }
    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        static UIApplicationDidEnterBackgroundNotification: *mut AnyObject;
    }

    // Darwin <pthread/qos.h> and <sys/qos.h>. This is a dedicated pthread,
    // not a pooled GPUI executor thread. Never raise the network worker's QoS.
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
    }
    const QOS_CLASS_USER_INITIATED: u32 = 0x19;
    const QOS_CLASS_DEFAULT: u32 = 0x15;

    const MAX_BYTES: u64 = 10 * 1024 * 1024;
    static MIC: super::mic_slot::MicSlot = super::mic_slot::MicSlot::new();
    pub(super) struct Worker {
        pub(super) live: Arc<super::Live>,
        command: Arc<Control>,
        join: thread::JoinHandle<Result<Vec<u8>, String>>,
    }
    impl Worker {
        pub(super) fn cancel(self) {
            self.command.send(Request::Cancel);
            // Dropping JoinHandle detaches. Cleanup runs on the worker, never the UI thread.
        }
        pub(super) fn request_stop(&self) {
            self.command.send(Request::Stop);
        }
        pub(super) fn finish(self, keep: bool) -> Result<Vec<u8>, String> {
            self.command.send(if keep { Request::Stop } else { Request::Cancel });
            self.join
                .join()
                .map_err(|_| "Audio recording worker panicked".to_owned())?
        }
    }

    struct Start {
        pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
        cancel: Arc<AtomicBool>,
        sent: std::time::Instant,
        pull: Option<super::PullTiming>,
    }

    pub(super) struct Pending {
        start: mpsc::SyncSender<Start>,
        ready: super::NativeReady,
        worker: Worker,
    }

    pub(super) fn prepare(for_pull: bool, mic: super::Mic) -> Result<Pending, String> {
        let (start, requested) = mpsc::sync_channel::<Start>(1);
        let (ready_tx, ready_rx) = futures::channel::oneshot::channel();
        let live = Arc::new(super::Live::default());
        let worker_live = live.clone();
        let (command, commands) = Control::channel();
        let control = command.clone();
        let join = thread::Builder::new()
            .name("voice-capture".into())
            .spawn(move || {
                // SAFETY: affects only this new thread. A rejected priority
                // request leaves normal capture and cancellation intact.
                let boosted = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INITIATED, 0) == 0 };
                let result = objc2::rc::autoreleasepool(|_| {
                    let _observers = match unsafe { Observers::new(control.clone()) } {
                        Ok(observers) => observers,
                        Err(error) => { let _ = ready_tx.send(Err(error)); return Ok(Vec::new()); }
                    };
                    // All AVFoundation objects stay here. No activation, prompt,
                    // queue or recorder until we receive an explicit START.
                    let prepared = unsafe { Capture::prepare() };
                    let start = record_session::await_start(&requested, || {
                        if for_pull && let Ok(capture) = &prepared {
                            MIC.warm_if_idle(|| {
                                // Until START only interruption or dropping the
                                // preparation can cancel this speculative work.
                                let _ = record_session::configure(capture, Setup::WarmPull, mic, || {
                                    ready_tx.is_canceled() || control.has_request()
                                });
                            });
                        }
                    });
                    let Some(Start { pcm, cancel, sent, pull }) = start else {
                        return Ok(Vec::new()); // abandoned pull
                    };
                    let worker = Instant::now();
                    // A quick reversal detaches the previous worker. Keep the
                    // wait here, never on the UI or behind a relay handshake.
                    let reservation = {
                        let _span = crate::perf::span("voice.ios.mic_wait");
                        MIC.reserve(&control, &cancel, || ready_tx.is_canceled(), Duration::from_secs(1))
                    };
                    // Borrow the slot in the post-disposal hook. On any earlier
                    // failure the queue and session must drop before the slot.
                    let mut reservation = match reservation {
                        Ok(guard) => Some(guard),
                        Err(error) => { let _ = ready_tx.send(Err(error)); return Ok(Vec::new()); }
                    };
                    let reserved = Instant::now();
                    let streaming = pcm.is_some();
                    let mut stream = super::PcmStream::new(pcm);
                    let cancelled = || {
                        ready_tx.is_canceled() || control.stopping(&cancel).unwrap_or(true)
                    };
                    let (mut capture, source, session_times) = match prepared.and_then(|c| unsafe {
                        c.start(&control, &cancelled, streaming, mic)
                    }) {
                        Ok(capture) => capture,
                        Err(error) => {
                            let _ = ready_tx.send(Err(error));
                            return Ok(Vec::new());
                        }
                    };
                    if cancelled() {
                        let _ = ready_tx.send(Err("Recording interrupted during setup".into()));
                        return Ok(Vec::new());
                    }
                    let ready = Instant::now();
                    if ready_tx.send(Ok(())).is_err() {
                        return Ok(Vec::new());
                    }
                    let ready_after = ready.duration_since(sent);
                    crate::perf::record("voice.ios.request_to_record", ready_after);
                    if streaming {
                        let SessionTimes { permitted, configured, activated } = session_times;
                        let setup = startup::Setup {
                            pull, direct: matches!(source, Source::Queue(_)),
                            sent, worker, reserved, permitted, configured, activated, ready,
                        };
                        stream.startup = Some((setup, worker_live.startup.clone()));
                    }
                    let after_input = || {
                        if boosted {
                            // SAFETY: restore normal scheduling on this worker.
                            unsafe { pthread_set_qos_class_self_np(QOS_CLASS_DEFAULT, 0) };
                        }
                        if streaming || crate::perf::start().is_some() {
                            probe_input(control.clone(), worker_live.startup.clone(), ready_after);
                        }
                    };
                    let path = match source {
                        Source::Queue(queue) => {
                            let bytes = queue.record(
                                &commands, &cancel, &worker_live, &mut stream,
                                Some(Launch { sent, after_input: &after_input }),
                                || {
                                    capture.stop();
                                    drop(reservation.take());
                                },
                            )?;
                            control.stopping(&cancel)?;
                            stream.finish()?;
                            if let (Some(pull), Some(pcm)) = (pull, stream.first_pcm) {
                                pull.report(sent, pcm, true);
                            }
                            return Ok(bytes);
                        }
                        Source::Recorder(path) => path,
                    };
                    // AVAudioRecorder has no live packet callback.
                    after_input();
                    // The fallback and non-streaming API still use AVAudioRecorder.
                    let mut tail = super::WavPcmTail::default();
                    let started = std::time::Instant::now();
                    // An extra meter tick at 16 ms should not push the first
                    // 50 ms PCM read out to 66 ms, or probe an unfinished header.
                    let mut early_meter = true;
                    let mut interval = Duration::from_millis(16);
                    loop {
                        let _ = commands.recv_timeout(interval);
                        if control.stopping(&cancel)? || started.elapsed() >= Duration::from_secs(300) {
                            break;
                        }
                        if let Some(recorder) = capture.recorder.as_ref() {
                            unsafe {
                                let _: () = msg_send![&**recorder, updateMeters];
                                let db: f32 = msg_send![&**recorder, averagePowerForChannel: 0usize];
                                worker_live.level(10.0f32.powf(db / 20.0));
                            }
                        }
                        if early_meter {
                            early_meter = false;
                            interval = Duration::from_millis(50).saturating_sub(started.elapsed());
                            continue;
                        }
                        interval = Duration::from_millis(50);
                        tail.poll(&path.0, &mut stream)?;
                        if worker_live.requested.swap(false, Ordering::AcqRel) {
                            let snapshot = File::open(&path.0).ok().and_then(|file| {
                                let mut bytes = Vec::new();
                                file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
                                super::current_wav(bytes)
                            });
                            worker_live.publish(snapshot);
                        }
                    }
                    capture.stop();
                    drop(reservation);
                    control.stopping(&cancel)?;
                    tail.poll(&path.0, &mut stream)?;
                    let file = File::open(&path.0)
                        .map_err(|e| format!("Cannot open recorded audio: {e}"))?;
                    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
                        return Err("Recorded audio exceeds the 10 MiB limit".into());
                    }
                    let mut bytes = Vec::new();
                    file.take(MAX_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| format!("Cannot read recorded audio: {e}"))?;
                    if bytes.len() as u64 > MAX_BYTES {
                        return Err("Recorded audio exceeds the 10 MiB limit".into());
                    }
                    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
                        return Err("Recording did not produce a valid WAV file".into());
                    }
                    control.stopping(&cancel)?;
                    stream.finish()?;
                    if let (Some(pull), Some(pcm)) = (pull, stream.first_pcm) {
                        pull.report(sent, pcm, false);
                    }
                    Ok(bytes)
                });
                worker_live.complete(&result);
                result
            })
            .map_err(|e| format!("Cannot start recording worker: {e}"))?;
        Ok(Pending {
            start,
            ready: ready_rx,
            worker: Worker { live, command, join },
        })
    }

    pub(super) fn start(
        pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    ) -> Result<Worker, String> {
        // Standalone callers use the synchronous, worker-only API.
        let (worker, ready) = request(super::Preparation::default(), pcm, Arc::new(AtomicBool::new(false)))?;
        futures::executor::block_on(super::after_native_start(ready, worker))
    }

    pub(super) fn request(
        preparation: super::Preparation,
        pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
        cancel: Arc<AtomicBool>,
    ) -> Result<(Worker, super::NativeReady), String> {
        let Pending { start, ready, worker } = match preparation.pending {
            Some(pending) => pending,
            None => prepare(false, preparation.mic)?,
        };
        // If prewarming failed, ready carries the worker's actual error.
        let _ = start.try_send(Start {
            pcm, cancel, sent: std::time::Instant::now(), pull: preparation.pull,
        });
        Ok((worker, ready))
    }

    /// A route lookup can block. Don't let it stall the UI, the sole consumer
    /// of the bounded PCM queue, relay setup or a fast stop. At most one lookup
    /// may be outstanding. If it crosses a handoff, leave the input unknown.
    fn probe_input(control: Arc<Control>, receipt: startup::Receipt, ready_after: Duration) {
        let _ = thread::Builder::new().name("voice-input".into()).spawn(move || {
            static LOOKUP: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let Ok(_guard) = LOOKUP.try_lock() else { return };
            if !MIC.is_recording(&control) { return; }
            // SAFETY: obtain and release the shared session and route entirely
            // on this thread. No native objects cross the thread boundary.
            let input = objc2::rc::autoreleasepool(|_| {
                shared_session().map_or(Input::Unknown, |session| Capture::input(&session))
            });
            if MIC.is_recording(&control) {
                let _ = receipt.input.set(input);
                crate::perf::record(match input {
                    Input::Bluetooth => "voice.ios.ready_hfp",
                    Input::BuiltIn => "voice.ios.ready_builtin",
                    _ => "voice.ios.ready_other",
                }, ready_after);
            }
        });
    }

    /// Resolve the system singleton off the first gesture. Never configure the
    /// session, inspect permission, install observers, or open input at login.
    pub(crate) fn warm_session() {
        objc2::rc::autoreleasepool(|_| {
            let _ = shared_session();
        });
    }

    fn shared_session() -> Result<Retained<AnyObject>, String> {
        let cls = class(c"AVAudioSession")?;
        // SAFETY: AVAudioSession.sharedInstance returns the process singleton.
        // Each caller keeps its reference entirely on its own thread.
        Ok(unsafe { msg_send![cls, sharedInstance] })
    }

    // Notification callbacks only signal the worker. They never access native recorder objects.
    struct Observers {
        center: Retained<AnyObject>,
        tokens: Vec<Retained<AnyObject>>,
    }
    impl Observers {
        unsafe fn new(command: Arc<Control>) -> Result<Self, String> {
            unsafe {
                let center: Retained<AnyObject> =
                    msg_send![class(c"NSNotificationCenter")?, defaultCenter];
                let mut observers = Self {
                    center,
                    tokens: Vec::new(),
                };
                for name in [
                    AVAudioSessionInterruptionNotification,
                    UIApplicationDidEnterBackgroundNotification,
                ] {
                    let command = command.clone();
                    let callback = block2::RcBlock::new(move |_: *mut AnyObject| {
                        command.send(Request::Interrupt);
                    });
                    let nil: *mut AnyObject = std::ptr::null_mut();
                    let token: Option<Retained<AnyObject>> = msg_send![&*observers.center, addObserverForName: name, object: nil, queue: nil, usingBlock: &*callback];
                    observers
                        .tokens
                        .push(token.ok_or("Cannot monitor recording interruptions")?);
                }
                Ok(observers)
            }
        }
    }
    impl Drop for Observers {
        fn drop(&mut self) {
            for token in &self.tokens {
                unsafe {
                    let _: () = msg_send![&*self.center, removeObserver: &**token];
                }
            }
        }
    }

    struct TempPath(PathBuf);
    impl Drop for TempPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    enum Source {
        Queue(Queue),
        Recorder(TempPath),
    }
    struct SessionTimes {
        permitted: Instant,
        configured: Instant,
        activated: Instant,
    }
    struct Capture {
        recorder: Option<Retained<AnyObject>>,
        session: Retained<AnyObject>,
        active: bool,
    }
    // SAFETY: the session and all returned objects stay on the recording
    // worker in its autorelease pool. The category options are NSUInteger.
    impl Session for Capture {
        fn permitted(&self) -> bool {
            let status: usize = unsafe { msg_send![&*self.session, recordPermission] };
            status == u32::from_be_bytes(*b"grnt") as usize
        }

        fn profile(&self) -> Profile {
            unsafe {
                let category: Retained<NSString> = msg_send![&*self.session, category];
                if &*category == AVAudioSessionCategoryRecord {
                    let mode: Retained<NSString> = msg_send![&*self.session, mode];
                    Profile::Record {
                        default_mode: &*mode == AVAudioSessionModeDefault,
                        options: msg_send![&*self.session, categoryOptions],
                    }
                } else if &*category == AVAudioSessionCategorySoloAmbient {
                    Profile::SoloAmbient
                } else {
                    Profile::Other
                }
            }
        }

        fn set_record(&self, options: usize) -> Result<(), String> {
            unsafe {
                let mut error: *mut AnyObject = std::ptr::null_mut();
                let ok: Bool = msg_send![&*self.session,
                    setCategory: AVAudioSessionCategoryRecord,
                    mode: AVAudioSessionModeDefault,
                    options: options,
                    error: &mut error
                ];
                if !ok.as_bool() {
                    return Err(native_error("Cannot configure microphone session", error));
                }
            }
            Ok(())
        }

        fn preferred_io(&self) -> f64 {
            unsafe { msg_send![&*self.session, preferredIOBufferDuration] }
        }

        fn prefer_io(&self, seconds: f64) {
            // A preference, not a requirement. Not every route honors 5 ms.
            unsafe {
                let mut ignored: *mut AnyObject = std::ptr::null_mut();
                let _: Bool = msg_send![&*self.session, setPreferredIOBufferDuration: seconds, error: &mut ignored];
            }
        }
    }
    impl Capture {
        // Only classify the current input. Never fetch a device name or UID.
        fn input(session: &AnyObject) -> Input {
            unsafe {
                let route: Retained<AnyObject> = msg_send![session, currentRoute];
                let inputs: Retained<AnyObject> = msg_send![&*route, inputs];
                let first: Option<Retained<AnyObject>> = msg_send![&*inputs, firstObject];
                if let Some(input) = first {
                    let kind: Retained<NSString> = msg_send![&*input, portType];
                    if &*kind == AVAudioSessionPortBluetoothHFP {
                        return Input::Bluetooth;
                    }
                    if &*kind == AVAudioSessionPortBuiltInMic {
                        return Input::BuiltIn;
                    }
                    return Input::Other;
                }
                Input::Unknown
            }
        }

        // SAFETY: called only on the recording worker inside an autorelease pool.
        unsafe fn prepare() -> Result<Self, String> {
            unsafe {
                let session = shared_session()?;
                // Avoid the OS terminating the app when its usage description is missing.
                let bundle: *mut AnyObject = msg_send![class(c"NSBundle")?, mainBundle];
                let usage: *mut AnyObject = msg_send![bundle, objectForInfoDictionaryKey: &*NSString::from_str("NSMicrophoneUsageDescription")];
                if usage.is_null() {
                    return Err(
                        "iOS requires NSMicrophoneUsageDescription in Info.plist to record audio"
                            .into(),
                    );
                }
                Ok(Self { recorder: None, session, active: false })
            }
        }

        unsafe fn new_recorder(&self) -> Result<(Retained<AnyObject>, TempPath), String> {
            unsafe {
                let uuid: *mut AnyObject = msg_send![class(c"NSUUID")?, UUID];
                let uuid: Retained<NSString> = msg_send![uuid, UUIDString];
                let path = std::env::temp_dir().join(format!("jcode-voice-{uuid}.wav"));
                // Reserve a unique, private path before handing it to AVAudioRecorder.
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .map_err(|e| format!("Cannot create temporary audio file: {e}"))?;
                // Only remove paths we successfully created, never a colliding file.
                let temp = TempPath(path);
                let settings: Retained<AnyObject> = msg_send![class(c"NSMutableDictionary")?, new];
                for (key, value) in [
                    ("AVFormatIDKey", 0x6c70636du32),
                    ("AVNumberOfChannelsKey", 1),
                    ("AVLinearPCMBitDepthKey", 16),
                ] {
                    let number: *mut AnyObject =
                        msg_send![class(c"NSNumber")?, numberWithUnsignedInt: value];
                    let _: () =
                        msg_send![&*settings, setObject: number, forKey: &*NSString::from_str(key)];
                }
                let rate: *mut AnyObject =
                    msg_send![class(c"NSNumber")?, numberWithDouble: 16000.0f64];
                let _: () = msg_send![&*settings, setObject: rate, forKey: &*NSString::from_str("AVSampleRateKey")];
                for key in [
                    "AVLinearPCMIsFloatKey",
                    "AVLinearPCMIsBigEndianKey",
                    "AVLinearPCMIsNonInterleaved",
                ] {
                    let no: *mut AnyObject =
                        msg_send![class(c"NSNumber")?, numberWithBool: Bool::NO];
                    let _: () =
                        msg_send![&*settings, setObject: no, forKey: &*NSString::from_str(key)];
                }
                let path = temp
                    .0
                    .to_str()
                    .ok_or("Temporary audio path is not UTF-8")?;
                let url: *mut AnyObject =
                    msg_send![class(c"NSURL")?, fileURLWithPath: &*NSString::from_str(path)];
                let allocated: Allocated<AnyObject> = msg_send![class(c"AVAudioRecorder")?, alloc];
                let mut error: *mut AnyObject = std::ptr::null_mut();
                let recorder: Option<Retained<AnyObject>> =
                    msg_send![allocated, initWithURL: url, settings: &*settings, error: &mut error];
                let recorder = recorder.ok_or_else(|| native_error("Cannot create audio recorder", error))?;
                let _: () = msg_send![&*recorder, setMeteringEnabled: Bool::YES];
                Ok((recorder, temp))
            }
        }

        unsafe fn start(
            mut self,
            control: &Arc<Control>,
            cancelled: impl Fn() -> bool,
            streaming: bool,
            mic: super::Mic,
        ) -> Result<(Self, Source, SessionTimes), String> {
            unsafe {
                if cancelled() {
                    return Err("Recording interrupted during setup".into());
                }
                if !self.permitted() {
                    let _span = crate::perf::span("voice.ios.permission");
                    let (tx, rx) = mpsc::sync_channel(1);
                    let permission = block2::RcBlock::new(move |allowed: Bool| {
                        let _ = tx.send(allowed.as_bool());
                    });
                    let _: () = msg_send![&*self.session, requestRecordPermission: &*permission];
                    let deadline = std::time::Instant::now() + Duration::from_secs(120);
                    let allowed = loop {
                        if cancelled() {
                            return Err("Recording canceled while waiting for microphone permission".into());
                        }
                        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                        match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
                            Ok(allowed) => break allowed,
                            Err(mpsc::RecvTimeoutError::Timeout) if !remaining.is_zero() => continue,
                            Err(_) => return Err("Microphone permission request timed out".into()),
                        }
                    };
                    if !allowed {
                        return Err("Microphone access denied. Enable it in iOS Settings > Privacy & Security > Microphone.".into());
                    }
                    if cancelled() {
                        return Err("Recording canceled while waiting for microphone permission".into());
                    }
                }
                let permitted = Instant::now();
                {
                    let _span = crate::perf::span("voice.ios.configure");
                    let setup = if streaming { Setup::Stream } else { Setup::File };
                    record_session::configure(&self, setup, mic, &cancelled)?;
                }
                let configured = Instant::now();
                let mut error: *mut AnyObject = std::ptr::null_mut();
                let ok: Bool = {
                    let _span = crate::perf::span("voice.ios.activate");
                    msg_send![&*self.session, setActive: Bool::YES, error: &mut error]
                };
                if !ok.as_bool() {
                    return Err(native_error("Cannot activate microphone session", error));
                }
                self.active = true;
                let times = SessionTimes { permitted, configured, activated: Instant::now() };
                if cancelled() {
                    return Err("Recording interrupted during setup".into());
                }
                let _span = crate::perf::span("voice.ios.record");
                if streaming {
                    if let Some(queue) = Queue::start(control, mic, &cancelled)? {
                        return Ok((self, Source::Queue(queue), times));
                    }
                    if cancelled() {
                        return Err("Recording interrupted during setup".into());
                    }
                }
                // Only unsupported queue setup and the non-streaming API need a
                // file. A healthy live recording never opens a temporary WAV.
                let (recorder, path) = self.new_recorder()?;
                if cancelled() {
                    return Err("Recording interrupted during setup".into());
                }
                let ok: Bool = msg_send![&*recorder, recordForDuration: 300.0f64];
                let recording: Bool = msg_send![&*recorder, isRecording];
                self.recorder = Some(recorder);
                if !ok.as_bool() || !recording.as_bool() {
                    return Err("iOS could not start microphone recording".into());
                }
                Ok((self, Source::Recorder(path), times))
            }
        }
        fn stop(&mut self) {
            unsafe {
                if let Some(recorder) = self.recorder.take() {
                    let _: () = msg_send![&*recorder, stop];
                }
                if self.active {
                    let _span = crate::perf::span("voice.ios.deactivate");
                    let mut error: *mut AnyObject = std::ptr::null_mut();
                    let _: Bool = msg_send![&*self.session, setActive: Bool::NO, withOptions: 1usize, error: &mut error];
                    self.active = false;
                }
            }
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop();
        }
    }
    fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass, String> {
        AnyClass::get(name)
            .ok_or_else(|| format!("iOS audio class {} is unavailable", name.to_string_lossy()))
    }
    unsafe fn native_error(context: &str, error: *mut AnyObject) -> String {
        if error.is_null() {
            return context.into();
        }
        let description: Retained<NSString> = unsafe { msg_send![error, localizedDescription] };
        format!("{context}: {description}")
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::{
        io::Read,
        os::fd::AsRawFd,
        process::{Child, ChildStdout, Command, Stdio},
        sync::{Arc, atomic::Ordering, mpsc},
        thread,
        time::{Duration, Instant},
    };

    const MAX_DURATION: Duration = Duration::from_secs(300);
    const MAX_PCM: usize = 10 * 1024 * 1024 - 44;

    pub(super) struct Worker {
        pub(super) live: Arc<super::Live>,
        command: mpsc::Sender<bool>,
        join: thread::JoinHandle<Result<Vec<u8>, String>>,
    }
    impl Worker {
        pub(super) fn cancel(self) {
            let _ = self.command.send(false);
            // Detach: killing and reaping the child must never block the UI.
        }
        pub(super) fn finish(self, keep: bool) -> Result<Vec<u8>, String> {
            let _ = self.command.send(keep);
            self.join
                .join()
                .map_err(|_| "Audio recording worker panicked".to_owned())?
        }
    }

    // Every path, including read errors and unwinding, kills and reaps the child.
    struct CaptureChild(Child);
    impl CaptureChild {
        fn stop(&mut self) -> Result<(), String> {
            if let Err(error) = self.0.kill() {
                if self
                    .0
                    .try_wait()
                    .map_err(|e| format!("Cannot inspect parec: {e}"))?
                    .is_none()
                {
                    return Err(format!("Cannot stop microphone capture: {error}"));
                }
            }
            self.0
                .wait()
                .map_err(|e| format!("Cannot reap microphone capture: {e}"))?;
            Ok(())
        }
    }
    impl Drop for CaptureChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn stop_and_drain(
        child: &mut CaptureChild,
        stdout: &mut ChildStdout,
        pcm: &mut Vec<u8>,
        max_pcm: usize,
        meter: &mut super::PcmMeter,
        stream: &mut super::PcmStream,
        live: &super::Live,
    ) -> Result<(), String> {
        // Stop the producer before draining so continuous input cannot extend
        // finalization indefinitely. Reaping, like existing cleanup, is worker-only.
        child.stop()?;
        loop {
            #[repr(C)]
            struct PollFd {
                fd: std::ffi::c_int,
                events: i16,
                revents: i16,
            }
            unsafe extern "C" {
                fn poll(fds: *mut PollFd, nfds: usize, timeout: std::ffi::c_int)
                -> std::ffi::c_int;
            }
            let mut fd = PollFd {
                fd: stdout.as_raw_fd(),
                events: 1,
                revents: 0,
            };
            // SAFETY: one valid pollfd. A zero timeout never waits for input. As
            // the pipe's sole reader, the following read cannot lose readiness.
            let ready = unsafe { poll(&mut fd, 1, 0) };
            if ready == 0 {
                break;
            }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("Cannot poll final microphone audio: {error}"));
            }
            let remaining = max_pcm.saturating_sub(pcm.len());
            let mut buffer = [0u8; 4096];
            // Read one extra byte at the limit to distinguish EOF from overflow.
            let limit = remaining.saturating_add(1).min(buffer.len());
            match stdout.read(&mut buffer[..limit]) {
                Ok(0) => break,
                Ok(count) => {
                    if count > remaining {
                        return Err("Recorded audio exceeds the 10 MiB limit".into());
                    }
                    pcm.extend_from_slice(&buffer[..count]);
                    meter.push(&buffer[..count], live);
                    stream.push(&buffer[..count])?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(format!("Cannot read final microphone audio: {error}")),
            }
        }
        Ok(())
    }

    pub(super) fn start(
        pcm: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    ) -> Result<Worker, String> {
        let mut command = Command::new("parec");
        command.args([
            "--record",
            "--raw",
            "--format=s16le",
            "--rate=16000",
            "--channels=1",
            // The server default can buffer seconds before the first pipe read.
            // Keep the 50 ms meter and streaming cadence independent of reads.
            "--latency-msec=10",
        ]);
        start_command_stream(command, MAX_DURATION, MAX_PCM, pcm)
    }

    #[cfg(test)]
    fn start_command(
        process: Command,
        duration: Duration,
        max_pcm: usize,
    ) -> Result<Worker, String> {
        start_command_stream(process, duration, max_pcm, None)
    }

    fn start_command_stream(
        mut process: Command,
        duration: Duration,
        max_pcm: usize,
        sender: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    ) -> Result<Worker, String> {
        let live = Arc::new(super::Live::default());
        let worker_live = live.clone();
        let (command, commands) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new().name("voice-capture".into()).spawn(move || {
            let mut stream = super::PcmStream::new(sender);
            let result = (|| {
            let child = process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
            let mut child = match child {
                Ok(child) => CaptureChild(child),
                Err(error) => {
                    let _ = ready_tx.send(Err(format!("Cannot start parec microphone capture (install pulseaudio-utils and check your audio service): {error}")));
                    return Ok(Vec::new());
                }
            };
            let mut stdout = child.0.stdout.take().ok_or("parec stdout is unavailable")?;
            if ready_tx.send(Ok(())).is_err() { return Ok(Vec::new()); }
            let started = Instant::now();
            let mut pcm = Vec::new();
            let mut meter = super::PcmMeter::default();
            loop {
                match commands.try_recv() {
                    Ok(false) | Err(mpsc::TryRecvError::Disconnected) => return Ok(Vec::new()),
                    Ok(true) => break,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                if worker_live.requested.swap(false, Ordering::AcqRel) {
                    let complete = pcm.len() / 2 * 2;
                    worker_live.publish(wav(pcm[..complete].to_vec()).ok().and_then(super::current_wav));
                }
                if started.elapsed() >= duration { break; }
                if pcm.len() >= max_pcm { return Err("Recorded audio exceeds the 10 MiB limit".into()); }
                // poll makes silence cancellable without a blocked reader thread. There is
                // only one reader, so a readable pipe can safely be read without O_NONBLOCK.
                #[repr(C)]
                struct PollFd { fd: std::ffi::c_int, events: i16, revents: i16 }
                unsafe extern "C" {
                    fn poll(fds: *mut PollFd, nfds: usize, timeout: std::ffi::c_int) -> std::ffi::c_int;
                }
                let mut fd = PollFd { fd: stdout.as_raw_fd(), events: 1, revents: 0 };
                // SAFETY: fd points to one initialized pollfd for the lifetime of the call.
                let available = unsafe { poll(&mut fd, 1, 20) };
                if available < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted { continue; }
                    return Err(format!("Cannot poll microphone audio: {error}"));
                }
                if available == 0 { continue; }
                let mut buffer = [0; 4096];
                let remaining = (max_pcm - pcm.len()).min(buffer.len());
                match stdout.read(&mut buffer[..remaining]) {
                    Ok(0) => {
                        let status = child.0.try_wait().map_err(|e| format!("Cannot inspect parec: {e}"))?;
                        return Err(format!("Microphone capture ended unexpectedly ({status:?}). Check the PulseAudio/PipeWire service and microphone permissions."));
                    }
                    Ok(count) => {
                        pcm.extend_from_slice(&buffer[..count]);
                        meter.push(&buffer[..count], &worker_live);
                        stream.push(&buffer[..count])?;
                    },
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("Cannot read microphone audio: {e}")),
                }
            }
            stop_and_drain(&mut child, &mut stdout, &mut pcm, max_pcm, &mut meter, &mut stream, &worker_live)?;
            let bytes = wav(pcm)?;
            stream.finish()?;
            Ok(bytes)
            })();
            worker_live.complete(&result);
            result
        }).map_err(|e| format!("Cannot start recording worker: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Worker {
                live,
                command,
                join,
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = join.join();
                Err("Audio recording worker stopped during startup".to_owned())
            }
        }
    }

    fn wav(pcm: Vec<u8>) -> Result<Vec<u8>, String> {
        if pcm.is_empty() {
            return Err("Microphone produced no audio".into());
        }
        if pcm.len() > MAX_PCM {
            return Err("Recorded audio exceeds the 10 MiB limit".into());
        }
        if pcm.len() % 2 != 0 {
            return Err("Microphone returned an incomplete PCM sample".into());
        }
        let size = pcm.len() as u32;
        let mut bytes = Vec::with_capacity(44 + pcm.len());
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + size).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(&32000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&pcm);
        Ok(bytes)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn child_with_unread_pcm(samples: usize) -> (CaptureChild, ChildStdout) {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            struct ReadyPath(std::path::PathBuf);
            impl Drop for ReadyPath {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(self.0.join("ready"));
                    let _ = std::fs::remove_dir(&self.0);
                }
            }
            let ready = ReadyPath(std::env::temp_dir().join(format!(
                "jcode-buffered-pcm-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )));
            std::fs::create_dir(&ready.0).unwrap();
            let child = Command::new("sh")
                .args(["-c", "i=0; while [ \"$i\" -lt \"$2\" ]; do printf '\\000\\100'; i=$((i+1)); done; : > \"$1\"; exec sleep 30", "buffered-pcm"])
                .arg(ready.0.join("ready"))
                .arg(samples.to_string())
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
                .spawn().unwrap();
            let mut child = CaptureChild(child);
            let stdout = child.0.stdout.take().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            // The child signals only after all writes have completed. The test
            // deliberately never reads stdout before calling production drain.
            while !ready.0.join("ready").exists() {
                assert!(Instant::now() < deadline, "child did not buffer PCM");
                thread::sleep(Duration::from_millis(5));
            }
            (child, stdout)
        }

        #[test]
        fn successful_stop_drains_buffered_tail_before_final_partial_flush() {
            let (mut child, mut stdout) = child_with_unread_pcm(803);
            let live = super::super::Live::default();
            let mut meter = super::super::PcmMeter::default();
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
            let mut stream = super::super::PcmStream::new(Some(sender));
            // Two samples already captured, followed by an entirely unread tail.
            let mut pcm = vec![0, 64, 0, 64];
            meter.push(&pcm, &live);
            stream.push(&pcm).unwrap();
            let started = Instant::now();
            stop_and_drain(
                &mut child,
                &mut stdout,
                &mut pcm,
                MAX_PCM,
                &mut meter,
                &mut stream,
                &live,
            )
            .unwrap();
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(child.0.try_wait().unwrap().is_some());
            assert_eq!(pcm, [0, 64].repeat(805));
            assert_eq!(live.state.lock().unwrap().levels.back().copied(), Some(0.5));
            assert_eq!(receiver.try_recv().unwrap(), vec![16384; 800]);
            assert!(receiver.try_recv().is_err());
            stream.finish().unwrap();
            assert_eq!(receiver.try_recv().unwrap(), vec![16384; 5]);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
            assert_eq!(wav(pcm).unwrap().len(), 44 + 1610);
        }

        #[test]
        fn successful_stop_rejects_buffered_tail_over_byte_limit() {
            let (mut child, mut stdout) = child_with_unread_pcm(4);
            let live = super::super::Live::default();
            let mut meter = super::super::PcmMeter::default();
            let mut stream = super::super::PcmStream::default();
            let mut pcm = vec![0, 64];
            let error = stop_and_drain(
                &mut child,
                &mut stdout,
                &mut pcm,
                6,
                &mut meter,
                &mut stream,
                &live,
            )
            .unwrap_err();
            assert!(error.contains("10 MiB"));
            assert!(pcm.len() <= 6);
            assert!(child.0.try_wait().unwrap().is_some());
        }

        #[test]
        fn pcm_stream_frames_are_exact_across_odd_reads_and_flush_closes_sender() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
            let mut stream = super::super::PcmStream::new(Some(sender));
            let samples: Vec<i16> = (0..1703).map(|n| n - 851).collect();
            let pcm: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            for chunk in pcm.chunks(73) {
                stream.push(chunk).unwrap();
            }
            assert_eq!(receiver.try_recv().unwrap(), samples[..800]);
            assert_eq!(receiver.try_recv().unwrap(), samples[800..1600]);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ));
            stream.finish().unwrap();
            assert_eq!(receiver.try_recv().unwrap(), samples[1600..]);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
        }

        #[test]
        fn pcm_stream_overflow_and_disconnection_fail_instead_of_dropping_speech() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            let mut stream = super::super::PcmStream::new(Some(sender));
            stream.push(&[0; 1600]).unwrap();
            let started = Instant::now();
            assert!(stream.push(&[1; 1600]).unwrap_err().contains("keep up"));
            assert!(started.elapsed() < Duration::from_secs(1));
            assert_eq!(receiver.try_recv().unwrap(), vec![0; 800]);
            drop(receiver);
            let (sender, receiver) = tokio::sync::mpsc::channel(1);
            drop(receiver);
            let mut stream = super::super::PcmStream::new(Some(sender));
            assert!(stream.push(&[0; 1600]).unwrap_err().contains("closed"));
        }

        #[test]
        fn pcm_stream_cancel_discards_partial_and_rejects_incomplete_final_sample() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            let mut stream = super::super::PcmStream::new(Some(sender));
            stream.push(&[0, 64, 3]).unwrap();
            assert!(stream.finish().unwrap_err().contains("incomplete"));
            drop(stream);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
        }

        #[test]
        fn linux_release_after_first_10ms_preserves_pcm_before_a_full_frame() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            let mut process = Command::new("sh");
            process.args(["-c", "i=0; while [ $i -lt 80 ]; do printf '\\001\\000\\377\\377'; i=$((i+1)); done; exec sleep 30"]);
            let worker =
                start_command_stream(process, MAX_DURATION, MAX_PCM, Some(sender)).unwrap();
            let expected = [1u8, 0, 255, 255].repeat(80);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !worker
                .live
                .snapshot()
                .is_some_and(|wav| wav[44..] == expected)
            {
                assert!(Instant::now() < deadline, "first fragment was not retained");
                thread::sleep(Duration::from_millis(5));
            }
            assert!(receiver.try_recv().is_err());
            assert_eq!(worker.finish(true).unwrap()[44..], expected);
            assert_eq!(receiver.try_recv().unwrap(), [1i16, -1].repeat(80));
            assert!(receiver.is_closed());
        }

        #[test]
        fn linux_stream_publishes_real_frames_and_final_partial_without_retaining_sender() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
            let mut process = Command::new("sh");
            process.args(["-c", "i=0; while [ $i -lt 803 ]; do printf '\\000\\100'; i=$((i+1)); done; exec sleep 30"]);
            let worker =
                start_command_stream(process, MAX_DURATION, MAX_PCM, Some(sender)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Ok(samples) = receiver.try_recv() {
                    assert_eq!(samples, vec![16384; 800]);
                    break;
                }
                assert!(Instant::now() < deadline, "stream was not published");
                thread::sleep(Duration::from_millis(5));
            }
            // Let the final 3 samples reach the capture pipe reader.
            thread::sleep(Duration::from_millis(50));
            assert_eq!(
                worker.live.state.lock().unwrap().levels.back().copied(),
                Some(0.5)
            );
            assert_eq!(worker.finish(true).unwrap().len(), 44 + 1606);
            assert_eq!(receiver.try_recv().unwrap(), vec![16384; 3]);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
        }

        #[test]
        fn linux_stream_overflow_stops_capture_and_publishes_error_before_closing() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            let mut process = Command::new("sh");
            process.args(["-c", "exec yes"]);
            let worker =
                start_command_stream(process, MAX_DURATION, MAX_PCM, Some(sender)).unwrap();
            let live = worker.live.clone();
            assert!(worker.join.join().unwrap().unwrap_err().contains("keep up"));
            assert!(
                live.state
                    .lock()
                    .unwrap()
                    .error
                    .as_ref()
                    .unwrap()
                    .contains("keep up")
            );
            assert_eq!(receiver.try_recv().unwrap().len(), 800);
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
        }

        #[test]
        fn linux_stream_cancel_does_not_flush_captured_partial_audio() {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            let mut process = Command::new("sh");
            process.args(["-c", "printf '\\000\\100\\000\\300'; exec sleep 30"]);
            let worker =
                start_command_stream(process, MAX_DURATION, MAX_PCM, Some(sender)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            // A valid snapshot proves the PCM was read before cancellation.
            loop {
                if worker.live.snapshot().is_some() {
                    break;
                }
                assert!(Instant::now() < deadline, "PCM was not captured");
                thread::sleep(Duration::from_millis(5));
            }
            let started = Instant::now();
            assert!(worker.finish(false).unwrap().is_empty());
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(matches!(
                receiver.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ));
        }

        #[test]
        fn wav_tail_reads_only_new_pcm_and_handles_native_placeholder_headers() {
            use std::io::Write;
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            struct Temp(std::path::PathBuf);
            impl Drop for Temp {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(&self.0);
                }
            }
            let path = Temp(std::env::temp_dir().join(format!(
                "jcode-pcm-tail-{}-{}.wav",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )));
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path.0)
                .unwrap();
            let original = wav(vec![0, 64, 0, 192]).unwrap();
            let mut native = original[..36].to_vec();
            native.extend_from_slice(b"JUNK\x02\0\0\0\0\0");
            native.extend_from_slice(&original[36..]);
            native[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
            native[50..54].copy_from_slice(&u32::MAX.to_le_bytes());
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
            let mut stream = super::super::PcmStream::new(Some(sender));
            let mut tail = super::super::WavPcmTail::default();
            file.write_all(&native[..20]).unwrap();
            tail.poll(&path.0, &mut stream).unwrap();
            assert!(tail.offset.is_none() && stream.first_pcm.is_none());
            file.write_all(&native[20..55]).unwrap();
            tail.poll(&path.0, &mut stream).unwrap();
            assert!(stream.first_pcm.is_none(), "one byte is not a sample");
            file.write_all(&native[55..57]).unwrap();
            tail.poll(&path.0, &mut stream).unwrap();
            assert_eq!(tail.offset, Some(57));
            let first = stream.first_pcm.expect("one complete sample");
            tail.poll(&path.0, &mut stream).unwrap();
            file.write_all(&native[57..]).unwrap();
            tail.poll(&path.0, &mut stream).unwrap();
            stream.finish().unwrap();
            assert_eq!(stream.first_pcm, Some(first));
            assert_eq!(receiver.try_recv().unwrap(), vec![16384, -16384]);
            assert!(receiver.try_recv().is_err());
        }

        #[test]
        fn live_snapshot_is_valid_and_capture_remains_cancellable() {
            let mut process = Command::new("sh");
            process.args(["-c", "printf '\\000\\100\\000\\300'; exec sleep 30"]);
            let worker = start_command(process, MAX_DURATION, MAX_PCM).unwrap();
            assert!(worker.live.snapshot().is_none());
            let deadline = Instant::now() + Duration::from_secs(2);
            let snapshot = loop {
                if let Some(bytes) = worker.live.snapshot() {
                    break bytes;
                }
                assert!(Instant::now() < deadline, "snapshot was not published");
                thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(&snapshot[44..], &[0, 64, 0, 192]);
            assert_eq!(
                u32::from_le_bytes(snapshot[4..8].try_into().unwrap()) as usize,
                snapshot.len() - 8
            );
            assert!(worker.live.state.lock().unwrap().levels.is_empty());
            // A poll can enqueue another request between the worker consuming
            // the previous request and publishing its snapshot. Let the worker
            // acknowledge that request instead of assuming synchronous delivery.
            let deadline = Instant::now() + Duration::from_secs(2);
            while worker.live.requested.load(Ordering::Acquire) {
                assert!(
                    Instant::now() < deadline,
                    "snapshot request was not acknowledged"
                );
                thread::sleep(Duration::from_millis(5));
            }
            assert!(worker.finish(false).unwrap().is_empty());
        }

        #[test]
        fn levels_are_bounded_and_snapshot_poll_does_not_wait_for_lock() {
            let live = super::super::Live::default();
            for _ in 0..100 {
                live.level(2.0);
            }
            live.level(f32::NAN);
            let state = live.state.lock().unwrap();
            assert_eq!(state.levels.len(), 24);
            assert!(state.levels.iter().all(|x| (0.0..=1.0).contains(x)));
            assert!(live.snapshot().is_none());
            assert_eq!(super::super::pcm_level(&[0, 0]), 0.0);
            assert_eq!(super::super::pcm_level(&[0, 128]), 1.0);
        }

        #[test]
        fn pcm_meter_preserves_50ms_windows_and_real_silence_across_odd_reads() {
            let live = super::super::Live::default();
            let mut meter = super::super::PcmMeter::default();
            let mut audio = [0u8, 64].repeat(800);
            audio.extend_from_slice(&[0; 1600]);
            // Deliberately split PCM samples and windows across arbitrary pipe reads.
            for part in audio.chunks(73) {
                meter.push(part, &live);
            }
            assert_eq!(
                live.state
                    .lock()
                    .unwrap()
                    .levels
                    .iter()
                    .copied()
                    .collect::<Vec<_>>(),
                vec![0.5, 0.0]
            );
            assert!(meter.window.is_empty());
            meter.push(&[0; 1599], &live);
            assert_eq!(live.state.lock().unwrap().levels.len(), 2);
            meter.push(&[0], &live);
            assert_eq!(live.state.lock().unwrap().levels.len(), 3);
            for _ in 0..30 {
                meter.push(&[0; 1600], &live);
            }
            let state = live.state.lock().unwrap();
            assert_eq!(state.levels.len(), 24);
            assert!(state.levels.iter().all(|x| *x == 0.0));
        }

        #[test]
        fn native_wav_placeholder_sizes_and_extra_chunks_are_repaired() {
            let original = wav(vec![0, 64, 0, 192]).unwrap();
            let mut native = original[..36].to_vec();
            native.extend_from_slice(b"JUNK\x02\0\0\0\0\0");
            native.extend_from_slice(&original[36..]);
            native[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
            native[50..54].copy_from_slice(&u32::MAX.to_le_bytes());
            native.push(123); // incomplete PCM sample must never reach the network
            let repaired = super::super::current_wav(native).unwrap();
            assert_eq!(repaired.len(), 58);
            assert_eq!(&repaired[50..54], &4u32.to_le_bytes());
            assert_eq!(&repaired[4..8], &50u32.to_le_bytes());
            assert!(super::super::current_wav(vec![0; 44]).is_none());
            assert!(super::super::current_wav(original[..44].to_vec()).is_none());
        }
        #[test]
        fn pcm_has_correct_wav_header() {
            let bytes = wav(vec![1, 2, 3, 4]).unwrap();
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(&bytes[4..8], &40u32.to_le_bytes());
            assert_eq!(&bytes[8..16], b"WAVEfmt ");
            assert_eq!(&bytes[20..24], &[1, 0, 1, 0]);
            assert_eq!(&bytes[24..28], &16000u32.to_le_bytes());
            assert_eq!(&bytes[28..32], &32000u32.to_le_bytes());
            assert_eq!(&bytes[32..36], &[2, 0, 16, 0]);
            assert_eq!(&bytes[36..44], &[100, 97, 116, 97, 4, 0, 0, 0]);
            assert_eq!(&bytes[44..], &[1, 2, 3, 4]);
            assert!(wav(vec![]).is_err());
            assert!(wav(vec![1]).is_err());
            assert!(wav(vec![0; MAX_PCM + 2]).is_err());
        }
        #[test]
        fn silent_child_cancellation_is_prompt_and_reaped() {
            let mut process = Command::new("sleep");
            process.arg("30");
            let worker = start_command(process, MAX_DURATION, MAX_PCM).unwrap();
            let start = Instant::now();
            assert!(worker.finish(false).unwrap().is_empty());
            assert!(start.elapsed() < Duration::from_secs(2));
        }
        #[test]
        fn fake_pcm_is_wrapped_after_duration_limit() {
            let mut process = Command::new("sh");
            process.args(["-c", "printf '\\001\\002\\003\\004'; exec sleep 30"]);
            let worker = start_command(process, Duration::from_millis(100), MAX_PCM).unwrap();
            // Wait for automatic completion, not a user stop, without using a microphone.
            let bytes = worker.join.join().unwrap().unwrap();
            assert_eq!(&bytes[44..], &[1, 2, 3, 4]);
        }
        #[test]
        fn fake_pcm_cannot_exceed_byte_limit() {
            let mut process = Command::new("sh");
            process.args(["-c", "exec yes"]);
            let worker = start_command(process, MAX_DURATION, 1024).unwrap();
            assert!(worker.join.join().unwrap().unwrap_err().contains("10 MiB"));
        }
        #[test]
        fn subprocess_failure_and_missing_executable_are_errors() {
            assert!(
                start_command(
                    Command::new("/nonexistent/jcode-parec"),
                    MAX_DURATION,
                    MAX_PCM
                )
                .is_err()
            );
            let worker = start_command(Command::new("false"), MAX_DURATION, MAX_PCM).unwrap();
            // Observe natural subprocess failure. Sending Stop after an
            // arbitrary delay races process scheduling under hosted load.
            assert!(worker.join.join().unwrap().unwrap_err().contains("unexpectedly"));
        }
    }
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "linux", target_os = "android"))))]
mod tests {
    #[test]
    fn preview_cannot_record() {
        let error = super::Recording::start()
            .err()
            .expect("preview must not capture audio");
        assert!(error.contains("iOS") && error.contains("preview"));
    }
}

//! Native microphone PCM streamed through the authenticated Jcode cloud Nari relay.
use futures::FutureExt;
use jcode_mobile_core::cloud::Account;
use jcode_voice::VoiceError;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

#[cfg(any(target_os = "ios", test))]
mod preview;

#[derive(Default)]
struct Events {
    transcript: Option<String>,
    finished: Option<Result<String, String>>,
    // One permit, even if many corrections arrive before the next UI turn.
    changed: Arc<tokio::sync::Notify>,
    #[cfg(any(target_os = "ios", test))]
    source: preview::Source,
}

impl Events {
    fn publish(&mut self, text: String) {
        self.transcript = Some(text);
        self.changed.notify_one();
    }

    fn finish(&mut self, result: Result<String, String>) {
        self.finished = Some(result);
        self.changed.notify_one();
    }
}

// Relay sessions accept 60 seconds of audio / 120 seconds wall time. Rotate
// without restarting the microphone. The previous session finalizes concurrently
// with the next handshake, so neither operation creates a hole in captured PCM.
const SEGMENT_SAMPLES: usize = 55 * 16_000;
const SEGMENT_WALL_TIME: std::time::Duration = std::time::Duration::from_secs(55);
// Twenty seconds of 50 ms audio, even when iOS splits the first frame in two.
const BUFFERED_FRAMES: usize = 400 + cfg!(target_os = "ios") as usize;
const CANCELLED: &str = "Microphone recording was cancelled";
const VOICE_LIMIT: &str =
    "Cloud voice limit reached. Try again in a minute, or after 00:00 UTC for the daily limit.";
type Audio = tokio::sync::mpsc::Receiver<Vec<i16>>;

fn validate_frame(chunk: &[i16]) -> Result<(), String> {
    if chunk.is_empty() || chunk.len() > jcode_voice::NARI_PCM_CHUNK_SAMPLES {
        return Err("Microphone returned invalid PCM audio".into());
    }
    Ok(())
}

/// A local recognizer can keep revising the draft after a refused relay
/// start. It cannot return sendable text, even if it finishes successfully.
trait AudioPreview {
    fn push(&mut self, samples: &[i16]);
    async fn keep_draft(&mut self, _pcm: &mut Audio) -> Result<(), String> {
        Ok(())
    }
}

impl<F: FnMut(&[i16])> AudioPreview for F {
    fn push(&mut self, samples: &[i16]) {
        self(samples);
    }
}

#[derive(Default)]
struct SegmentRevisions(Vec<String>);

impl SegmentRevisions {
    fn replace(&mut self, index: usize, text: String) -> String {
        self.0.resize_with(self.0.len().max(index + 1), String::new);
        self.0[index] = text;
        self.0
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Each sample belongs to exactly one relay session. Native capture retains its
/// original full WAV/PCM until stop, independently of this bounded transport.
async fn transcribe_segments<Connect, Session, Fut>(
    pcm: &mut Audio,
    cancel: Arc<AtomicBool>,
    mut preview: impl AudioPreview,
    mut connect: impl FnMut() -> Connect,
    transcribe: impl FnOnce(usize, Session, tokio::sync::mpsc::Receiver<Vec<i16>>) -> Fut
    + Clone
    + Send
    + 'static,
) -> Result<String, String>
where
    Connect: std::future::Future<Output = Result<Session, VoiceError>> + Send + 'static,
    Session: Send + 'static,
    Fut: std::future::Future<Output = Result<String, VoiceError>> + Send + 'static,
{
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    // Start only the first handshake before PCM. Its future (or its result) is
    // handed to the first real segment. Empty EOF simply drops it, never runs it.
    let mut connecting = Some(connect().boxed());
    let mut ready = None;
    let mut admission: Option<tokio::sync::oneshot::Receiver<Option<VoiceError>>> = None;
    let mut workers = tokio::task::JoinSet::new();
    let mut results: Vec<Option<String>> = Vec::new();
    let mut sender: Option<tokio::sync::mpsc::Sender<Vec<i16>>> = None;
    let mut pipe_closed = false;
    let mut remaining = 0;
    let mut deadline = tokio::time::Instant::now() + SEGMENT_WALL_TIME;
    let cancelled = async {
        while !cancel.load(Ordering::Acquire) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::pin!(cancelled);
    let failure = loop {
        tokio::select! {
            biased;
            _ = &mut cancelled => return Err(CANCELLED.into()),
            session = async { connecting.as_mut().unwrap().await }, if connecting.is_some() => {
                match session {
                    Ok(session) => ready = Some(session),
                    Err(error) => break Some(error),
                }
                connecting.take();
            }
            result = workers.join_next(), if !workers.is_empty() => {
                let (index, text) = result.ok_or("Voice segment disappeared")?
                    .map_err(|_| "Voice networking stopped unexpectedly")?;
                match text {
                    Ok(_) if sender.is_some() && index + 1 == results.len() => {
                        return Err("Live transcription audio stream closed unexpectedly".into());
                    }
                    Ok(text) => results[index] = Some(text),
                    Err(error) => break Some(error),
                }
            }
            _ = tokio::time::sleep_until(deadline), if !pipe_closed && (sender.is_some() || ready.is_some() || connecting.is_some()) => {
                // Never reuse an idle relay past its wall budget. Reconnect lazily.
                connecting.take();
                ready.take();
                sender.take(); // Commit this session, not the recording.
            }
            chunk = pcm.recv(), if !pipe_closed => {
                if cancel.load(Ordering::Acquire) {
                    return Err(CANCELLED.into());
                }
                let Some(chunk) = chunk else {
                    // A short pull can end before the upgrade is accepted.
                    // Keep the local tail until that decision, not the final
                    // transcript. A refused upgrade still gets a draft drain.
                    let Some(admission) = admission else { break None };
                    break tokio::select! {
                        biased;
                        _ = &mut cancelled => return Err(CANCELLED.into()),
                        decision = admission => decision.map_err(|_| "Voice networking stopped unexpectedly")?,
                    };
                };
                validate_frame(&chunk)?;
                // Fan out validated input once, before the handshake or any
                // relay boundary. Preview cannot consume or change this audio.
                preview.push(&chunk);
                let mut offset = 0;
                while offset < chunk.len() {
                    if sender.is_none() {
                        let index = results.len();
                        // Five-minute native capture needs at most six audio
                        // segments. Bound pathological wall-time rotations too.
                        if index >= 12 {
                            return Err("Voice recording exceeded its session limit".into());
                        }
                        let (tx, rx) = tokio::sync::mpsc::channel(BUFFERED_FRAMES);
                        let (session, signal) = match ready.take() {
                            Some(session) => (std::future::ready(Ok(session)).boxed(), None),
                            None => {
                                let (signal, decision) = tokio::sync::oneshot::channel();
                                admission = Some(decision);
                                (connecting.take().unwrap_or_else(|| connect().boxed()), Some(signal))
                            }
                        };
                        let run = transcribe.clone();
                        workers.spawn(async move {
                            let session = session.await;
                            if let Some(signal) = signal {
                                let _ = signal.send(session.as_ref().err().cloned());
                            }
                            let text = match session {
                                Ok(session) => run(index, session, rx).await,
                                Err(error) => Err(error),
                            };
                            (index, text)
                        });
                        results.push(None);
                        sender = Some(tx);
                        remaining = SEGMENT_SAMPLES;
                        deadline = tokio::time::Instant::now() + SEGMENT_WALL_TIME;
                    }
                    let count = remaining.min(chunk.len() - offset);
                    tokio::select! {
                        biased;
                        _ = &mut cancelled => return Err(CANCELLED.into()),
                        result = sender.as_ref().unwrap().send(chunk[offset..offset + count].to_vec()) => {
                            if result.is_err() {
                                // The segment worker owns the only reader. Wait for
                                // its real error without consuming another frame.
                                pipe_closed = true;
                                break;
                            }
                        }
                    }
                    remaining -= count;
                    offset += count;
                    if remaining == 0 {
                        sender.take();
                    }
                }
            }
        }
    };
    if let Some(error) = failure {
        // Stop every cloud leg before consuming any more microphone audio.
        // No reconnect, replay, or successful prefix on a failed rotation.
        drop(workers);
        if error == VoiceError::Http(429) {
            tokio::select! {
                biased;
                _ = &mut cancelled => return Err(CANCELLED.into()),
                result = preview.keep_draft(pcm) => result?,
            }
        }
        return Err(cloud_voice_error(error));
    }
    sender.take();
    // Retire device recognition as soon as capture ends, not when a slow
    // final reply finally arrives. It has no say in the return value.
    drop(preview);
    while !workers.is_empty() {
        let result = tokio::select! {
            biased;
            _ = &mut cancelled => return Err(CANCELLED.into()),
            result = workers.join_next() => result.ok_or("Voice segment disappeared")?,
        };
        let (index, text) = result.map_err(|_| "Voice networking stopped unexpectedly")?;
        results[index] = Some(text.map_err(cloud_voice_error)?);
    }
    Ok(results
        .into_iter()
        .flatten()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" "))
}

pub struct Recording {
    capture: Option<crate::voice_capture::Recording>,
    #[cfg(test)]
    pub(crate) test_stop_requested: Arc<AtomicBool>,
    commit_guard: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    events: Arc<Mutex<Events>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<String, String>>>,
}

pub struct Completion {
    pub result: Result<String, String>,
    /// A correction (including an empty retraction) received after the last
    /// UI poll. Only for an unsent review draft, never a sendable result.
    pub review: Option<String>,
}

impl Recording {
    /// On iOS, enqueue native START in the caller's turn. The returned future
    /// waits for the recorder handoff, not for a relay handshake.
    /// The other platforms still require a background caller.
    pub fn start(
        account: Account,
        preparation: crate::voice_capture::Preparation,
        cancel: Arc<AtomicBool>,
    ) -> impl std::future::Future<Output = Result<Self, String>> {
        let pending = Self::begin(account, preparation, cancel);
        async move { pending?.await }
    }

    fn begin(
        account: Account,
        preparation: crate::voice_capture::Preparation,
        cancel: Arc<AtomicBool>,
    ) -> Result<impl std::future::Future<Output = Result<Self, String>>, String> {
        let relay = relay_url(&account.api_base)?;
        if account.api_key.is_empty() {
            return Err("Sign in to use voice transcription.".into());
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel(BUFFERED_FRAMES);
        // Keep EOF gated until stop confirms successful capture. On cancellation
        // or capture failure the cancel flag is raised before this guard drops.
        let commit_guard = tx.clone();
        let native = preparation.start_stream(tx, cancel.clone())?;
        let events = Arc::new(Mutex::new(Events::default()));
        let thread_events = events.clone();
        let final_events = events.clone();
        let recording = Self {
            capture: None,
            #[cfg(test)]
            test_stop_requested: Default::default(),
            commit_guard: Some(commit_guard),
            events,
            cancel,
            worker: None,
        };
        let pending = recording.start_relay(
            native,
            move |thread_cancel| {
                let result = (|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| "Unable to start voice networking.".to_string())?;
                    runtime.block_on(async {
                        let revisions = Arc::new(Mutex::new(SegmentRevisions::default()));
                        let connect = || {
                            let relay = relay.clone();
                            let key = account.api_key.clone();
                            let cancel = thread_cancel.clone();
                            async move {
                                let _span = crate::perf::span("voice.relay_configure");
                                jcode_voice::NariSession::connect_relay(&relay, &key, cancel)
                                    .await
                            }
                        };
                        let started = crate::perf::start();
                        #[cfg(target_os = "ios")]
                        let tap = preview::tap(thread_events.clone());
                        #[cfg(not(target_os = "ios"))]
                        let tap = |_: &[i16]| {};
                        transcribe_segments(
                            &mut rx,
                            thread_cancel.clone(),
                            tap,
                            connect,
                            move |index, session, audio| async move {
                                let mut first = if index == 0 { started } else { None };
                                let mut publish = |text: String| {
                                    if !text.trim().is_empty() {
                                        if let Some(start) = first.take() {
                                            crate::perf::record("voice.relay_first_words", start.elapsed());
                                        }
                                    }
                                    if let Ok(mut revisions) = revisions.lock() {
                                        let aggregate = revisions.replace(index, text);
                                        if let Ok(mut events) = thread_events.lock() {
                                            #[cfg(any(target_os = "ios", test))]
                                            events.cloud_revision(aggregate, std::time::Instant::now());
                                            #[cfg(not(any(target_os = "ios", test)))]
                                            events.publish(aggregate);
                                        }
                                    }
                                };
                                let text = session
                                    .run(audio, |event| {
                                        if let jcode_voice::NariEvent::Transcript(text) = event {
                                            publish(text);
                                        }
                                    })
                                    .await?;
                                publish(text.clone());
                                Ok(text)
                            },
                        )
                        .await
                    })
                })();
                if let Ok(mut events) = final_events.lock() {
                    events.finish(result.clone());
                }
                // A rejected upgrade must be visible before native capture
                // can observe a closed pipe and report a secondary error.
                drop(rx);
                result
            },
        )?;
        Ok(async move {
            let (mut recording, capture) = pending.await?;
            recording.capture = Some(capture);
            Ok(recording)
        })
    }

    /// Drive native readiness on the relay worker. A delayed GPUI poll must
    /// not hold up the handshake or leave the bounded PCM queue undrained.
    fn start_relay<T: Send + 'static>(
        mut self,
        native: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
        run: impl FnOnce(Arc<AtomicBool>) -> Result<String, String> + Send + 'static,
    ) -> Result<impl std::future::Future<Output = Result<(Self, T), String>>, String> {
        let (mut handoff, ready) = tokio::sync::oneshot::channel();
        let cancel = self.cancel.clone();
        let worker = std::thread::Builder::new()
            .name("mobile-nari".into())
            .spawn(move || {
                // Abandoning startup must drop the native future even if a
                // permission prompt never answers. No network runtime yet.
                let result = futures::executor::block_on(async {
                    tokio::select! {
                        biased;
                        _ = handoff.closed() => Err(CANCELLED.into()),
                        result = native => result,
                    }
                });
                let result = match result {
                    Ok(_) if cancel.load(Ordering::Acquire) => Err(CANCELLED.into()),
                    result => result,
                };
                // Queue the capture or native error before connecting. Recheck
                // cancellation because waking the caller can itself cancel.
                let listening = result.is_ok();
                if handoff.send(result).is_err() || !listening || cancel.load(Ordering::Acquire) {
                    return Err(CANCELLED.into());
                }
                run(cancel)
            })
            .map_err(|_| "Unable to start voice networking.")?;
        self.worker = Some(worker);
        // The caller owns the recording even before its first poll. Its Drop
        // cancels before releasing the EOF guard, including on spawn failure.
        Ok(async move {
            let capture = ready
                .await
                .map_err(|_| "Unable to start voice networking.")??;
            if self.cancel.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            Ok((self, capture))
        })
    }

    pub fn levels(&self) -> Vec<f32> {
        self.capture
            .as_ref()
            .map(|c| c.levels())
            .unwrap_or_default()
    }
    #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
    pub(crate) fn startup(&self) -> Option<crate::voice_capture::startup::Receipt> {
        self.capture.as_ref()?.startup()
    }
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn changes(&self) -> Arc<tokio::sync::Notify> {
        let changed = self.events.lock().unwrap_or_else(|e| e.into_inner()).changed.clone();
        #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
        if let Some(capture) = &self.capture {
            capture.watch_first_level(&changed);
        }
        changed
    }
    pub fn poll_transcript(&self) -> Option<String> {
        self.events.lock().ok()?.transcript.take()
    }
    pub fn draft_only(&self) -> bool {
        #[cfg(any(target_os = "ios", test))]
        return self.events.lock().is_ok_and(|e| matches!(e.source, preview::Source::Draft(_)));
        #[cfg(not(any(target_os = "ios", test)))]
        false
    }
    pub fn poll_finished(&self) -> Option<Result<String, String>> {
        // A rejected relay closes its PCM reader. Prefer its actual failure
        // to the secondary closed-pipe error, never to a capture failure on success.
        let mut events = self.events.lock().ok()?;
        if matches!(events.finished, Some(Err(_))) {
            return events.finished.take();
        }
        if let Some(error) = self.capture.as_ref().and_then(|c| c.error()) {
            return Some(Err(error));
        }
        events.finished.take()
    }
    /// Tell the native worker to stop at release, even if the executor that
    /// will join it and validate its final samples is still busy. Never drop
    /// the commit guard from the gesture or the native callback.
    pub fn request_stop(&self) {
        #[cfg(test)]
        self.test_stop_requested.store(true, Ordering::Release);
        if let Some(capture) = self.capture.as_ref() {
            capture.request_stop();
        }
    }

    /// Stop the microphone only, so a following segment can reserve it while
    /// this one is still finalizing over the network. Idempotent.
    fn release_microphone(&mut self) -> Result<(), String> {
        if let Some(capture) = self.capture.take() {
            if let Err(error) = capture.stop() {
                let relay_error = self.poll_finished().and_then(Result::err);
                self.cancel.store(true, Ordering::Release);
                return Err(relay_error.unwrap_or(error));
            }
        }
        Ok(())
    }

    pub fn stop(mut self, gate: Option<MicGate>) -> Completion {
        let result = self.finish(gate);
        let review = match &result {
            Err(_) => self.poll_transcript(),
            // An empty cloud final is not a device retraction. Honor an
            // actual pending device correction, including an explicit "".
            #[cfg(any(target_os = "ios", test))]
            Ok(text) if text.trim().is_empty() => self.events.lock().ok().and_then(|mut events| {
                if matches!(events.source, preview::Source::Device { .. } | preview::Source::Draft(_)) {
                    events.transcript.take()
                } else {
                    None
                }
            }),
            _ => None,
        };
        Completion { result, review }
    }

    /// Capture must finish successfully before its sender EOF commits Nari audio.
    fn finish(&mut self, gate: Option<MicGate>) -> Result<String, String> {
        {
            let _open = gate.map(OpenOnDrop);
            self.release_microphone()?;
        }
        let _span = crate::perf::span("voice.eof_to_final");
        self.commit_guard.take();
        self.worker
            .take()
            .ok_or_else(|| "Voice session has already finished.".to_string())?
            .join()
            .map_err(|_| "Voice networking stopped unexpectedly.".to_string())?
    }
}

/// Blocking backends wait off the UI thread until the previous capture releases
/// the microphone. iOS workers arbitrate capture themselves through MicSlot.
#[derive(Clone, Default)]
pub struct MicGate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl MicGate {
    pub fn open(&self) {
        if let Ok(mut open) = self.0.0.lock() {
            *open = true;
        }
        self.0.1.notify_all();
    }

    /// True once open. A timeout lets startup proceed and report any conflict.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        let Ok(open) = self.0.0.lock() else {
            return false;
        };
        self.0
            .1
            .wait_timeout_while(open, timeout, |open| !*open)
            .map(|(open, _)| *open)
            .unwrap_or(false)
    }
}

/// Opens the gate on every exit path, including errors and unwinding.
struct OpenOnDrop(MicGate);
impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Derive the relay only from the signed-in account's configured HTTPS API.
/// Never redirect an account bearer to a separately configured provider URL.
fn relay_url(api_base: &str) -> Result<String, String> {
    let invalid = || "The signed-in cloud voice endpoint is invalid.".to_string();
    let mut url = url::Url::parse(api_base).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let path = format!("{}/voice/realtime", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_scheme("wss").map_err(|_| invalid())?;
    Ok(url.into())
}

fn cloud_voice_error(error: VoiceError) -> String {
    match error {
        VoiceError::NariNotConfigured | VoiceError::Http(401) => {
            "Cloud voice authorization failed. Check your Jcode sign-in and subscription.".into()
        }
        VoiceError::Http(403) | VoiceError::Unavailable => {
            "Cloud voice is unavailable for this Jcode account.".into()
        }
        VoiceError::NariCreditsExhausted | VoiceError::Http(402) => {
            "Cloud voice capacity is unavailable. Please try again later.".into()
        }
        VoiceError::Http(429) => VOICE_LIMIT.into(),
        VoiceError::NariRejected | VoiceError::Http(404 | 503) => {
            "Cloud voice is not ready. Please try again later.".into()
        }
        other => other.to_string(),
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        // Capture Drop and cancellation are nonblocking. Never join on the UI thread.
        self.capture.take();
    }
}

#[cfg(test)]
impl Recording {
    pub(crate) fn test_publish(&self, text: &str) {
        self.events.lock().unwrap().cloud_revision(text.into(), std::time::Instant::now());
    }

    pub(crate) fn test_device(&self, text: &str) {
        self.events.lock().unwrap().device_revision(text, std::time::Instant::now());
    }

    pub(crate) fn test_limited() -> Self {
        let recording = Self::test_delayed(std::time::Duration::ZERO, Err(VOICE_LIMIT.into()));
        let (done, _) = tokio::sync::oneshot::channel();
        recording.events.lock().unwrap().source = preview::Source::Draft(Some(done));
        recording
    }

    /// A recording with no microphone or network whose final transcript is
    /// already decided. Used by app tests to drive the segment pipeline.
    pub fn test_delayed(delay: std::time::Duration, result: Result<String, String>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<i16>>(1);
        Self {
            capture: None,
            test_stop_requested: Default::default(),
            commit_guard: Some(tx),
            events: Arc::new(Mutex::new(Events::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            worker: Some(std::thread::spawn(move || {
                while rx.blocking_recv().is_some() {}
                std::thread::sleep(delay);
                result
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, RecvTimeoutError};

    fn synthetic_pcm(samples: usize) -> tokio::sync::mpsc::Receiver<Vec<i16>> {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            let mut remaining = samples;
            while remaining > 0 {
                let count = remaining.min(800);
                if tx.send(vec![1; count]).await.is_err() {
                    break;
                }
                remaining -= count;
            }
        });
        rx
    }

    #[tokio::test]
    async fn handshake_is_polled_before_pcm_and_reused_in_either_arrival_order() {
        for pcm_first in [false, true] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let (start, mut started) = tokio::sync::oneshot::channel();
            let (finish, handshake) = tokio::sync::oneshot::channel();
            let mut connect = Some(async move {
                start.send(()).unwrap();
                Ok(handshake.await.unwrap())
            });
            let stream = transcribe_segments(
                &mut rx,
                Arc::new(AtomicBool::new(false)),
                |_: &[i16]| {},
                || connect.take().expect("duplicate handshake"),
                |index, session, mut audio| async move {
                    assert_eq!((index, session), (0, 42));
                    assert_eq!(audio.try_recv().unwrap(), [7, 8]);
                    assert!(audio.recv().await.is_none());
                    Ok("speech".into())
                },
            );
            tokio::pin!(stream);
            assert!(futures::poll!(&mut stream).is_pending());
            assert_eq!(started.try_recv(), Ok(())); // No PCM has been sent yet.
            if pcm_first {
                tx.try_send(vec![7, 8]).unwrap();
                assert!(futures::poll!(&mut stream).is_pending());
                assert_eq!(tx.capacity(), 1); // PCM drains during the handshake.
                finish.send(42).unwrap();
            } else {
                finish.send(42).unwrap();
                assert!(futures::poll!(&mut stream).is_pending());
                tx.try_send(vec![7, 8]).unwrap();
            }
            drop(tx);
            assert_eq!(stream.await.unwrap(), "speech");
        }
    }

    async fn never_run(
        _: usize,
        _: (),
        _: tokio::sync::mpsc::Receiver<Vec<i16>>,
    ) -> Result<String, VoiceError> {
        panic!("no session may run or commit without valid PCM");
    }

    #[tokio::test]
    async fn empty_eof_drops_ready_or_pending_handshake_without_commit() {
        for pending in [false, true] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let stream = transcribe_segments(
                &mut rx,
                Arc::new(AtomicBool::new(false)),
                |_: &[i16]| {},
                || async move {
                    if pending {
                        std::future::pending().await
                    }
                    Ok(())
                },
                never_run,
            );
            tokio::pin!(stream);
            assert!(futures::poll!(&mut stream).is_pending());
            drop(tx);
            assert_eq!(stream.now_or_never(), Some(Ok(String::new())));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn expired_idle_handshake_is_replaced_only_when_pcm_arrives() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let connections = std::cell::Cell::new(0);
        let stream = transcribe_segments(
            &mut rx,
            Arc::new(AtomicBool::new(false)),
            |_: &[i16]| {},
            || {
                connections.set(connections.get() + 1);
                std::future::ready(Ok(connections.get()))
            },
            |index, session, mut audio| async move {
                assert_eq!((index, session), (0, 2));
                assert_eq!(audio.recv().await.unwrap(), [42]);
                assert!(audio.recv().await.is_none());
                Ok("speech".into())
            },
        );
        tokio::pin!(stream);
        assert!(futures::poll!(&mut stream).is_pending());
        tokio::time::advance(SEGMENT_WALL_TIME).await;
        assert!(futures::poll!(&mut stream).is_pending());
        assert_eq!(connections.get(), 1);
        tx.try_send(vec![42]).unwrap();
        drop(tx);
        assert_eq!(stream.await.unwrap(), "speech");
        assert_eq!(connections.get(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_before_or_during_the_handshake_needs_no_pcm() {
        for already_cancelled in [true, false] {
            let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
            let cancel = Arc::new(AtomicBool::new(already_cancelled));
            let stream = transcribe_segments(
                &mut rx,
                cancel.clone(),
                |_: &[i16]| {},
                || {
                    assert!(!already_cancelled, "cancelled startup opened a relay");
                    std::future::pending()
                },
                never_run,
            );
            tokio::pin!(stream);
            if !already_cancelled {
                assert!(futures::poll!(&mut stream).is_pending());
                cancel.store(true, Ordering::Release);
            }
            let result = tokio::time::timeout(std::time::Duration::from_secs(1), stream).await;
            assert_eq!(result.unwrap(), Err(CANCELLED.into()));
        }
    }

    #[tokio::test]
    async fn relay_failure_surfaces_before_audio_and_invalid_pcm_never_runs() {
        let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
        let stream = transcribe_segments(
            &mut rx,
            Arc::new(AtomicBool::new(false)),
            |_: &[i16]| {},
            || async { Err(VoiceError::Http(403)) },
            never_run,
        );
        assert_eq!(stream.now_or_never(), Some(Err(cloud_voice_error(VoiceError::Http(403)))));

        for chunk in [vec![], vec![1; jcode_voice::NARI_PCM_CHUNK_SAMPLES + 1]] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            tx.try_send(chunk).unwrap();
            drop(tx);
            let result = transcribe_segments(
                &mut rx,
                Arc::new(AtomicBool::new(false)),
                |_: &[i16]| {},
                || async { Ok(()) },
                never_run,
            )
            .await;
            assert!(result.unwrap_err().contains("invalid PCM"));
        }
    }

    #[tokio::test]
    async fn exact_segment_boundary_does_not_open_an_empty_successor() {
        let mut connections = 0;
        let result = transcribe_segments(
            &mut synthetic_pcm(SEGMENT_SAMPLES),
            Arc::new(AtomicBool::new(false)),
            |_: &[i16]| {},
            || {
                connections += 1;
                async { Ok(()) }
            },
            |index, (), mut audio| async move {
                while audio.recv().await.is_some() {}
                Ok(format!("segment{index}"))
            },
        )
        .await;
        assert_eq!(result.unwrap(), "segment0");
        assert_eq!(connections, 1);
    }

    #[tokio::test]
    async fn rollover_does_not_wait_for_previous_finalization_or_restart_capture() {
        let next_started = Arc::new(tokio::sync::Notify::new());
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            transcribe_segments(
                &mut synthetic_pcm(SEGMENT_SAMPLES + 800),
                Arc::new(AtomicBool::new(false)),
                |_: &[i16]| {},
                || async { Ok(()) },
                move |index, (), mut audio| {
                    let next_started = next_started.clone();
                    async move {
                        while audio.recv().await.is_some() {
                            if index == 1 {
                                next_started.notify_one();
                            }
                        }
                        if index == 0 {
                            // Waiting for this final before starting the next relay
                            // would deadlock. There is still only one PCM producer.
                            next_started.notified().await;
                        }
                        Ok(format!("segment{index}"))
                    }
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result, "segment0 segment1");
    }

    #[tokio::test]
    async fn five_minute_audio_rotates_without_missing_or_duplicating_samples() {
        let original: Vec<i16> = (0..300 * 16_000 - 17).map(|i| i as i16).collect();
        let expected = original.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel(400);
        let producer = tokio::spawn(async move {
            // Deliberately cross sample-budget boundaries inside native reads.
            for chunk in original.chunks(799) {
                tx.send(chunk.to_vec()).await.unwrap();
            }
        });
        let captured = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
        let output = captured.clone();
        let result = transcribe_segments(
            &mut rx,
            Arc::new(AtomicBool::new(false)),
            |_: &[i16]| {},
            || async { Ok(()) },
            move |index, (), mut audio| {
                let captured = captured.clone();
                async move {
                    let mut samples = Vec::new();
                    while let Some(chunk) = audio.recv().await {
                        samples.extend(chunk);
                    }
                    assert!(samples.len() <= SEGMENT_SAMPLES);
                    assert!(samples.len() * 2 < 60 * 32_000);
                    captured.lock().unwrap().insert(index, samples);
                    // Complete earlier segments after later ones.
                    tokio::time::sleep(std::time::Duration::from_millis((6 - index) as u64 * 5))
                        .await;
                    Ok(format!("segment{index}"))
                }
            },
        )
        .await
        .unwrap();
        producer.await.unwrap();
        assert_eq!(
            result,
            "segment0 segment1 segment2 segment3 segment4 segment5"
        );
        let captured = output.lock().unwrap();
        assert_eq!(captured.len(), 6);
        let actual: Vec<i16> = captured.values().flatten().copied().collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn segment_revisions_correct_and_retract_without_erasing_other_segments() {
        let mut revisions = SegmentRevisions::default();
        assert_eq!(revisions.replace(0, "first guess".into()), "first guess");
        assert_eq!(revisions.replace(1, "second".into()), "first guess second");
        assert_eq!(revisions.replace(0, "corrected".into()), "corrected second");
        assert_eq!(revisions.replace(1, "".into()), "corrected");
        assert_eq!(revisions.replace(2, "third".into()), "corrected third");
        assert_eq!(
            revisions.replace(1, "second final".into()),
            "corrected second final third"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn wall_rotation_commits_without_waiting_for_more_microphone_audio() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        tx.send(vec![1; 800]).await.unwrap();
        let (committed, mut commits) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            transcribe_segments(
                &mut rx,
                Arc::new(AtomicBool::new(false)),
                |_: &[i16]| {},
                || async { Ok(()) },
                move |index, (), mut audio| {
                    let committed = committed.clone();
                    async move {
                        while audio.recv().await.is_some() {}
                        committed.send(index).unwrap();
                        Ok(format!("segment{index}"))
                    }
                },
            ).await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(SEGMENT_WALL_TIME).await;
        assert_eq!(commits.recv().await, Some(0));
        // Recording is still open. Audio after a long pause starts a new relay.
        assert!(!task.is_finished());
        tx.send(vec![2; 800]).await.unwrap();
        drop(tx);
        assert_eq!(task.await.unwrap().unwrap(), "segment0 segment1");
    }

    #[tokio::test]
    async fn segment_failure_cannot_return_a_successful_truncated_prefix() {
        let result = transcribe_segments(
            &mut synthetic_pcm(SEGMENT_SAMPLES + 800),
            Arc::new(AtomicBool::new(false)),
            |_: &[i16]| {},
            || async { Ok(()) },
            |index, (), mut audio| async move {
                while audio.recv().await.is_some() {}
                if index == 0 {
                    Ok("successful prefix".into())
                } else {
                    Err(VoiceError::Timeout)
                }
            },
        )
        .await;
        assert_eq!(result, Err(VoiceError::Timeout.to_string()));
    }

    #[tokio::test]
    async fn cancellation_interrupts_pending_segment_finalization() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        tx.send(vec![1; 800]).await.unwrap();
        drop(tx);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            transcribe_segments(
                &mut rx,
                worker_cancel,
                |_: &[i16]| {},
                || async { Ok(()) },
                |_, (), mut audio| async move {
                    while audio.recv().await.is_some() {}
                    std::future::pending::<Result<String, VoiceError>>().await
                },
            ).await
        });
        tokio::task::yield_now().await;
        cancel.store(true, Ordering::Release);
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[test]
    fn cloud_errors_do_not_request_a_phone_provider_key() {
        let limit = cloud_voice_error(VoiceError::Http(429));
        assert!(limit.contains("minute") && limit.contains("00:00 UTC"));
        assert!(!limit.contains("429"));
        for error in [
            jcode_voice::VoiceError::NariNotConfigured,
            jcode_voice::VoiceError::NariCreditsExhausted,
            jcode_voice::VoiceError::NariRejected,
            jcode_voice::VoiceError::Http(404),
            jcode_voice::VoiceError::Http(503),
        ] {
            let message = cloud_voice_error(error);
            assert!(message.starts_with("Cloud voice"));
            assert!(!message.contains("API key"));
            assert!(!message.contains("Add credits"));
        }
    }

    #[test]
    fn cloud_relay_is_derived_from_account_api_without_credential_overrides() {
        assert_eq!(
            relay_url("https://cloud.example/v1/").unwrap(),
            "wss://cloud.example/v1/voice/realtime"
        );
        for base in [
            "http://cloud.example/v1",
            "https://user:secret@cloud.example/v1",
            "https://cloud.example/v1?redirect=elsewhere",
            "https://cloud.example/v1#fragment",
            "not a URL",
        ] {
            assert!(relay_url(base).is_err(), "accepted {base}");
        }
    }

    fn fake() -> (Recording, tokio::sync::mpsc::Receiver<Vec<i16>>) {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        (
            Recording {
                capture: None,
                test_stop_requested: Default::default(),
                commit_guard: Some(tx),
                events: Arc::new(Mutex::new(Events::default())),
                cancel: Arc::new(AtomicBool::new(false)),
                worker: None,
            },
            rx,
        )
    }

    const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    fn relay_probe(
        connect: mpsc::Sender<()>,
    ) -> impl FnOnce(Arc<AtomicBool>) -> Result<String, String> {
        move |_| {
            connect.send(()).unwrap();
            Ok(String::new())
        }
    }

    #[test]
    fn native_ready_starts_relay_without_a_ui_poll_or_network_roundtrip() {
        let (recording, mut audio) = fake();
        let (poll, polled) = mpsc::channel();
        let (connect, relay) = mpsc::channel();
        let (signal, ready) = futures::channel::oneshot::channel();
        let native = async move {
            poll.send(std::thread::current().id()).unwrap();
            ready.await.unwrap()
        };
        let start = recording
            .start_relay(native, move |cancel| {
                assert_eq!(
                    audio.try_recv(),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                );
                connect.send(std::thread::current().id()).unwrap();
                assert!(audio.blocking_recv().is_none());
                assert!(!cancel.load(Ordering::Acquire));
                Ok("final".into())
            })
            .unwrap();
        let worker = polled.recv_timeout(START_TIMEOUT).unwrap();
        assert_ne!(worker, std::thread::current().id());
        assert_eq!(relay.try_recv(), Err(mpsc::TryRecvError::Empty));
        signal.send(Ok(42)).unwrap();
        // Simulate a stalled UI: no poll at all until the relay is underway.
        assert_eq!(relay.recv_timeout(START_TIMEOUT), Ok(worker));
        let (recording, capture) = start.now_or_never().unwrap().unwrap();
        assert_eq!(capture, 42);
        assert_eq!(recording.stop(None).result, Ok("final".into()));
    }

    #[test]
    fn failure_or_cancel_during_activation_does_not_contact_the_relay() {
        for (result, cancelled, expected) in [
            (Err("denied".into()), false, "denied"),
            (Err("activation failed".into()), true, "activation failed"),
            (Ok(()), true, CANCELLED),
        ] {
            let (recording, _) = fake();
            let cancel = recording.cancel_handle();
            let (connect, relay) = mpsc::channel();
            let (signal, ready) = futures::channel::oneshot::channel();
            let native = async move { ready.await.unwrap() };
            let start = recording.start_relay(native, relay_probe(connect)).unwrap();
            cancel.store(cancelled, Ordering::Release);
            signal.send(result).unwrap();
            assert_eq!(
                relay.recv_timeout(START_TIMEOUT),
                Err(RecvTimeoutError::Disconnected)
            );
            assert!(matches!(start.now_or_never(), Some(Err(error)) if error == expected));
        }
    }

    #[test]
    fn abandoned_start_drops_capture_during_permission_or_racing_success() {
        for racing_success in [false, true] {
            let (recording, mut audio) = fake();
            let cancel = recording.cancel_handle();
            let (poll, polled) = mpsc::channel();
            let (finish, release) = mpsc::channel();
            let (connect, relay) = mpsc::channel();
            let capture = Arc::new(());
            let held = capture.clone();
            let native = async move {
                poll.send(()).unwrap();
                if racing_success {
                    // Force the UI to drop while the successful poll is in flight.
                    release.recv_timeout(START_TIMEOUT).unwrap();
                } else {
                    std::future::pending::<()>().await; // permission never answered
                }
                Ok(held)
            };
            let start = recording.start_relay(native, relay_probe(connect)).unwrap();
            polled.recv_timeout(START_TIMEOUT).unwrap();
            drop(start);
            if racing_success {
                finish.send(()).unwrap();
            }
            assert!(cancel.load(Ordering::Acquire));
            assert_eq!(
                audio.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            );
            assert_eq!(
                relay.recv_timeout(START_TIMEOUT),
                Err(RecvTimeoutError::Disconnected)
            );
            assert_eq!(Arc::strong_count(&capture), 1);
        }
    }

    #[test]
    fn cancellation_in_the_handoff_wake_prevents_connect() {
        struct CancelOnWake(Arc<AtomicBool>);
        impl std::task::Wake for CancelOnWake {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }

        let (recording, _) = fake();
        let waker = Arc::new(CancelOnWake(recording.cancel_handle())).into();
        let (connect, relay) = mpsc::channel();
        let (signal, ready) = futures::channel::oneshot::channel();
        let native = async move { ready.await.unwrap() };
        let mut start = Box::pin(recording.start_relay(native, relay_probe(connect)).unwrap());
        assert!(
            start
                .as_mut()
                .poll(&mut std::task::Context::from_waker(&waker))
                .is_pending()
        );
        signal.send(Ok(())).unwrap();
        assert_eq!(
            relay.recv_timeout(START_TIMEOUT),
            Err(RecvTimeoutError::Disconnected)
        );
        assert!(matches!(start.now_or_never(), Some(Err(error)) if error == CANCELLED));
    }

    #[test]
    fn abandoning_a_handed_off_capture_cancels_before_eof() {
        for drop_unpolled in [true, false] {
            let (recording, mut audio) = fake();
            let (connect, relay) = mpsc::channel();
            let (finished, eof) = mpsc::channel();
            let capture = Arc::new(());
            let native = std::future::ready(Ok(capture.clone()));
            let start = recording
                .start_relay(native, move |cancel| {
                    connect.send(()).unwrap();
                    assert!(audio.blocking_recv().is_none());
                    finished.send(cancel.load(Ordering::Acquire)).unwrap();
                    Err(CANCELLED.into())
                })
                .unwrap();
            relay.recv_timeout(START_TIMEOUT).unwrap();
            assert_eq!(Arc::strong_count(&capture), 2);
            if drop_unpolled {
                drop(start);
            } else {
                drop(start.now_or_never().unwrap().unwrap());
            }
            assert_eq!(Arc::strong_count(&capture), 1);
            assert_eq!(eof.recv_timeout(START_TIMEOUT), Ok(true));
        }
    }

    #[test]
    fn mic_gate_waits_for_release_and_opens_on_every_exit() {
        let gate = MicGate::default();
        assert!(!gate.wait(std::time::Duration::from_millis(5)));
        let opener = gate.clone();
        let handle = std::thread::spawn(move || {
            let _open = OpenOnDrop(opener);
        });
        assert!(gate.wait(std::time::Duration::from_secs(5)));
        handle.join().unwrap();
        assert!(gate.wait(std::time::Duration::ZERO));
    }

    #[test]
    fn releasing_the_microphone_keeps_the_network_session_open() {
        let (mut recording, mut rx) = fake();
        recording.request_stop();
        recording.request_stop();
        assert!(matches!(rx.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)));
        recording.release_microphone().unwrap();
        recording.release_microphone().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        let cancel = recording.cancel.clone();
        recording.worker = Some(std::thread::spawn(move || {
            assert!(rx.blocking_recv().is_none());
            assert!(!cancel.load(Ordering::Acquire));
            Ok("segment".into())
        }));
        assert_eq!(recording.stop(None).result.unwrap(), "segment");
    }

    #[test]
    fn successful_stop_commits_only_after_guard_is_released() {
        let (mut recording, mut rx) = fake();
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        let cancel = recording.cancel.clone();
        recording.worker = Some(std::thread::spawn(move || {
            assert!(rx.blocking_recv().is_none());
            assert!(!cancel.load(Ordering::Acquire));
            Ok("authoritative final".into())
        }));
        assert_eq!(recording.stop(None).result.unwrap(), "authoritative final");
    }

    #[test]
    fn cancellation_precedes_audio_eof_without_joining_network() {
        let (recording, mut rx) = fake();
        let cancel = recording.cancel.clone();
        drop(recording);
        assert!(rx.blocking_recv().is_none());
        assert!(cancel.load(Ordering::Acquire));
    }

    #[test]
    fn retained_cancel_handle_interrupts_background_finalization() {
        let (mut recording, mut rx) = fake();
        let cancel = recording.cancel_handle();
        let worker_cancel = cancel.clone();
        recording.worker = Some(std::thread::spawn(move || {
            assert!(rx.blocking_recv().is_none());
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            Err("Voice recording cancelled".into())
        }));
        let finish = std::thread::spawn(move || recording.stop(None).result);
        cancel.store(true, Ordering::Release);
        assert!(finish.join().unwrap().is_err());
    }

    #[test]
    fn latest_full_revision_is_coalesced_and_terminal_result_is_drained() {
        let (recording, _) = fake();
        {
            let mut state = recording.events.lock().unwrap();
            state.publish("first hypothesis".into());
            state.publish("corrected hypothesis".into());
            state.finish(Err("Nari credits exhausted".into()));
        }
        let changed = recording.changes();
        assert!(changed.notified().now_or_never().is_some());
        assert!(changed.notified().now_or_never().is_none(), "one wake per burst");
        assert_eq!(
            recording.poll_transcript().as_deref(),
            Some("corrected hypothesis")
        );
        assert!(recording.poll_transcript().is_none());
        assert!(recording.poll_finished().unwrap().is_err());
        assert!(recording.poll_finished().is_none());
    }
}

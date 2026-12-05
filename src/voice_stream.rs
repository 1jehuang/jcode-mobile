//! Native microphone PCM streamed through the authenticated Jcode cloud Nari relay.
use jcode_mobile_core::cloud::Account;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

#[derive(Default)]
struct Events {
    transcript: Option<String>,
    finished: Option<Result<String, String>>,
}

// Relay sessions accept 60 seconds of audio / 120 seconds wall time. Rotate
// without restarting the microphone. The previous session finalizes concurrently
// with the next handshake, so neither operation creates a hole in captured PCM.
const SEGMENT_SAMPLES: usize = 55 * 16_000;
const SEGMENT_WALL_TIME: std::time::Duration = std::time::Duration::from_secs(55);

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
async fn transcribe_segments<F, Fut>(
    mut pcm: tokio::sync::mpsc::Receiver<Vec<i16>>,
    cancel: Arc<AtomicBool>,
    mut transcribe: F,
) -> Result<String, String>
where
    F: FnMut(usize, tokio::sync::mpsc::Receiver<Vec<i16>>) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>> + Send + 'static,
{
    let mut workers = tokio::task::JoinSet::new();
    let mut results: Vec<Option<String>> = Vec::new();
    let mut sender: Option<tokio::sync::mpsc::Sender<Vec<i16>>> = None;
    let mut remaining = 0;
    let mut deadline = tokio::time::Instant::now();
    let cancelled = async {
        while !cancel.load(Ordering::Acquire) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::pin!(cancelled);
    loop {
        tokio::select! {
            biased;
            _ = &mut cancelled => return Err("Microphone recording was cancelled".into()),
            result = workers.join_next(), if !workers.is_empty() => {
                let (index, text) = result.ok_or("Voice segment disappeared")?
                    .map_err(|_| "Voice networking stopped unexpectedly")?;
                results[index] = Some(text?);
            }
            _ = tokio::time::sleep_until(deadline), if sender.is_some() => {
                sender.take(); // Commit this session, not the recording.
            }
            chunk = pcm.recv() => {
                let Some(chunk) = chunk else { break; };
                if chunk.is_empty() || chunk.len() > jcode_voice::NARI_PCM_CHUNK_SAMPLES {
                    return Err("Microphone returned invalid PCM audio".into());
                }
                let mut offset = 0;
                while offset < chunk.len() {
                    if sender.is_none() {
                        let index = results.len();
                        // Five-minute native capture needs at most six audio
                        // segments. Bound pathological wall-time rotations too.
                        if index >= 12 {
                            return Err("Voice recording exceeded its session limit".into());
                        }
                        let (tx, rx) = tokio::sync::mpsc::channel(400);
                        let task = transcribe(index, rx);
                        workers.spawn(async move { (index, task.await) });
                        results.push(None);
                        sender = Some(tx);
                        remaining = SEGMENT_SAMPLES;
                        deadline = tokio::time::Instant::now() + SEGMENT_WALL_TIME;
                    }
                    let count = remaining.min(chunk.len() - offset);
                    tokio::select! {
                        biased;
                        _ = &mut cancelled => return Err("Microphone recording was cancelled".into()),
                        result = sender.as_ref().unwrap().send(chunk[offset..offset + count].to_vec()) => {
                            result.map_err(|_| "Live transcription audio stream closed unexpectedly".to_string())?;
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
    }
    sender.take();
    while !workers.is_empty() {
        let result = tokio::select! {
            biased;
            _ = &mut cancelled => return Err("Microphone recording was cancelled".into()),
            result = workers.join_next() => result.ok_or("Voice segment disappeared")?,
        };
        let (index, text) = result.map_err(|_| "Voice networking stopped unexpectedly")?;
        results[index] = Some(text?);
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
    commit_guard: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    events: Arc<Mutex<Events>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<String, String>>>,
}

impl Recording {
    /// Called on a background executor, never the UI thread.
    pub fn start(account: Account) -> Result<Self, String> {
        let relay = relay_url(&account.api_base)?;
        if account.api_key.is_empty() {
            return Err("Sign in to use voice transcription.".into());
        }
        // Twenty seconds of 50 ms frames bounds memory while network setup completes.
        let (tx, rx) = tokio::sync::mpsc::channel(400);
        // Keep EOF gated until stop confirms successful capture. On cancellation
        // or capture failure the cancel flag is raised before this guard drops.
        let commit_guard = tx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Events::default()));
        let thread_cancel = cancel.clone();
        let thread_events = events.clone();
        let final_events = events.clone();
        let worker = std::thread::Builder::new()
            .name("mobile-nari".into())
            .spawn(move || {
                let result = (|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| "Unable to start voice networking.".to_string())?;
                    runtime.block_on(async move {
                        let revisions = Arc::new(Mutex::new(SegmentRevisions::default()));
                        transcribe_segments(rx, thread_cancel.clone(), move |index, audio| {
                            let relay = relay.clone();
                            let key = account.api_key.clone();
                            let cancel = thread_cancel.clone();
                            let revisions = revisions.clone();
                            let events = thread_events.clone();
                            async move {
                                let publish = |text| {
                                    if let Ok(mut revisions) = revisions.lock() {
                                        let aggregate = revisions.replace(index, text);
                                        if let Ok(mut events) = events.lock() {
                                            events.transcript = Some(aggregate);
                                        }
                                    }
                                };
                                let session =
                                    jcode_voice::NariSession::connect_relay(&relay, &key, cancel)
                                        .await
                                        .map_err(cloud_voice_error)?;
                                let text = session
                                    .run(audio, |event| {
                                        if let jcode_voice::NariEvent::Transcript(text) = event {
                                            publish(text);
                                        }
                                    })
                                    .await
                                    .map_err(cloud_voice_error)?;
                                publish(text.clone());
                                Ok(text)
                            }
                        })
                        .await
                    })
                })();
                if let Ok(mut events) = final_events.lock() {
                    events.finished = Some(result.clone());
                }
                result
            })
            .map_err(|_| "Unable to start voice networking.".to_string())?;
        let capture = match crate::voice_capture::Recording::start_stream(tx) {
            Ok(capture) => capture,
            Err(error) => {
                cancel.store(true, Ordering::Release);
                return Err(error);
            }
        };
        // The event receiver needs the same bounded state as the network worker.
        // The worker owns a separate clone, so UI polling cannot block networking.
        Ok(Self {
            capture: Some(capture),
            commit_guard: Some(commit_guard),
            events,
            cancel,
            worker: Some(worker),
        })
    }

    pub fn levels(&self) -> Vec<f32> {
        self.capture
            .as_ref()
            .map(|c| c.levels())
            .unwrap_or_default()
    }
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn poll_transcript(&self) -> Option<String> {
        self.events.lock().ok()?.transcript.take()
    }
    pub fn poll_finished(&self) -> Option<Result<String, String>> {
        if let Some(error) = self.capture.as_ref().and_then(|c| c.error()) {
            return Some(Err(error));
        }
        self.events.lock().ok()?.finished.take()
    }
    /// Stop the microphone only, so a following segment can reserve it while
    /// this one is still finalizing over the network. Idempotent.
    pub fn release_microphone(&mut self) -> Result<(), String> {
        if let Some(capture) = self.capture.take() {
            if let Err(error) = capture.stop() {
                self.cancel.store(true, Ordering::Release);
                return Err(error);
            }
        }
        Ok(())
    }

    /// Capture must finish successfully before its sender EOF commits Nari audio.
    pub fn stop(mut self) -> Result<String, String> {
        self.release_microphone()?;
        self.commit_guard.take();
        self.worker
            .take()
            .ok_or_else(|| "Voice session has already finished.".to_string())?
            .join()
            .map_err(|_| "Voice networking stopped unexpectedly.".to_string())?
    }
}

/// Hands the microphone from a finalizing segment to the next one. The next
/// start waits (off the UI thread) until the previous capture released it.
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
pub struct OpenOnDrop(pub MicGate);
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

fn cloud_voice_error(error: jcode_voice::VoiceError) -> String {
    use jcode_voice::VoiceError;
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
    /// A recording with no microphone or network whose final transcript is
    /// already decided. Used by app tests to drive the segment pipeline.
    pub fn test_delayed(delay: std::time::Duration, result: Result<String, String>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<i16>>(1);
        Self {
            capture: None,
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
    async fn rollover_does_not_wait_for_previous_finalization_or_restart_capture() {
        let next_started = Arc::new(tokio::sync::Notify::new());
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            transcribe_segments(
                synthetic_pcm(SEGMENT_SAMPLES + 800),
                Arc::new(AtomicBool::new(false)),
                move |index, mut audio| {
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
        let (tx, rx) = tokio::sync::mpsc::channel(400);
        let producer = tokio::spawn(async move {
            // Deliberately cross sample-budget boundaries inside native reads.
            for chunk in original.chunks(799) {
                tx.send(chunk.to_vec()).await.unwrap();
            }
        });
        let captured = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
        let output = captured.clone();
        let result = transcribe_segments(
            rx,
            Arc::new(AtomicBool::new(false)),
            move |index, mut audio| {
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
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tx.send(vec![1; 800]).await.unwrap();
        let (committed, mut commits) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(transcribe_segments(
            rx,
            Arc::new(AtomicBool::new(false)),
            move |index, mut audio| {
                let committed = committed.clone();
                async move {
                    while audio.recv().await.is_some() {}
                    committed.send(index).unwrap();
                    Ok(format!("segment{index}"))
                }
            },
        ));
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
            synthetic_pcm(SEGMENT_SAMPLES + 800),
            Arc::new(AtomicBool::new(false)),
            |index, mut audio| async move {
                while audio.recv().await.is_some() {}
                if index == 0 {
                    Ok("successful prefix".into())
                } else {
                    Err("segment finalization failed".into())
                }
            },
        )
        .await;
        assert_eq!(result, Err("segment finalization failed".into()));
    }

    #[tokio::test]
    async fn cancellation_interrupts_pending_segment_finalization() {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tx.send(vec![1; 800]).await.unwrap();
        drop(tx);
        let cancel = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(transcribe_segments(
            rx,
            cancel.clone(),
            |_, mut audio| async move {
                while audio.recv().await.is_some() {}
                std::future::pending::<Result<String, String>>().await
            },
        ));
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
                commit_guard: Some(tx),
                events: Arc::new(Mutex::new(Events::default())),
                cancel: Arc::new(AtomicBool::new(false)),
                worker: None,
            },
            rx,
        )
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
        assert_eq!(recording.stop().unwrap(), "segment");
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
        assert_eq!(recording.stop().unwrap(), "authoritative final");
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
        let finish = std::thread::spawn(move || recording.stop());
        cancel.store(true, Ordering::Release);
        assert!(finish.join().unwrap().is_err());
    }

    #[test]
    fn latest_full_revision_is_coalesced_and_terminal_result_is_drained() {
        let (recording, _) = fake();
        {
            let mut state = recording.events.lock().unwrap();
            state.transcript = Some("first hypothesis".into());
            state.transcript = Some("corrected hypothesis".into());
            state.finished = Some(Err("Nari credits exhausted".into()));
        }
        assert_eq!(
            recording.poll_transcript().as_deref(),
            Some("corrected hypothesis")
        );
        assert!(recording.poll_transcript().is_none());
        assert!(recording.poll_finished().unwrap().is_err());
        assert!(recording.poll_finished().is_none());
    }
}

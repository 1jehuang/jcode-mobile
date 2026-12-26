//! One connection to a jcode harness, run on a background thread.
//!
//! Speaks the harness API through `jcode_sdk::JcodeClient`: connect (Jcode
//! Cloud over direct HTTPS or pinned SSH, or any custom transport), attach or create a
//! session, load history, stream `ApiEvent`s, and reconnect with capped
//! exponential backoff. Sign-in and subscription failures stop for good.
//!
//! Threads instead of async keep the core runtime-free, which matters for the
//! iOS target where GPUI owns the main loop.

use crate::session::{ConnectionOutput, ConnectionPhase, LinkHealth, SessionImage};
use jcode_sdk::{ApiEvent, ConnectOptions, ErrorKind, JcodeClient, Transport};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

#[path = "cloud_runtime.rs"]
mod cloud_runtime;
#[path = "composer_poll.rs"]
mod composer_poll;
pub(crate) use cloud_runtime::require_serverless;
pub use crate::execution::CloudPreparation;

/// A warning threshold, not a timeout. An outstanding request can still succeed.
/// Streams with a negotiated heartbeat use a longer silence window.
pub const SLOW_AFTER: Duration = Duration::from_secs(5);

/// Opens a fresh transport for each (re)connect attempt.
pub type TransportFactory = Arc<dyn Fn() -> jcode_sdk::Result<Box<dyn Transport>> + Send + Sync>;

/// Where a connection goes.
#[derive(Clone)]
pub enum Endpoint {
    /// Direct serverless for enrolled Cloud sessions, pinned SSH for persistent workspaces.
    Cloud(crate::cloud::Account),
    /// Any transport carrying harness API frames (tests, future gateways).
    Custom(TransportFactory),
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Cloud(a) => f.debug_tuple("Cloud").field(&a.email).finish(),
            Endpoint::Custom(_) => f.write_str("Custom"),
        }
    }
}

mod upload;
pub use upload::{VIDEO_PREVIEW_FAILED, VIDEO_SHEET_MAX_BYTES, VideoSheet};
pub(crate) use upload::UPLOAD_STOPPED;

#[derive(Debug, Clone)]
pub struct Config {
    pub endpoint: Endpoint,
    pub max_reconnect_attempts: Option<u32>,
    pub base_backoff: Duration,
    /// Device network path. While set, retries wait instead of counting.
    pub phone_offline: Arc<AtomicBool>,
    pub working_dir: Option<String>,
    /// Defaults saved before on-demand support belong only to the old machine.
    pub directory_workspace: Option<Workspace>,
    /// Only applies when there is no existing session or fork source. Explicit
    /// machine and directory choices must not move between filesystems.
    pub workspace: Workspace,
    /// Only the implicit startup connection may pick an existing cloud conversation.
    pub restore_recent_on_startup: bool,
    /// A hint only. The live, workspace-filtered catalog decides eligibility.
    pub startup_tabs: crate::startup_sessions::TabHistory,
    /// Create an independent fork of this session on the first connection.
    /// Once created, reconnects attach to the fork rather than forking again.
    pub fork_from: Option<String>,
    /// Optional single-use preflight. Never chooses the destination workspace.
    pub prepared: Option<CloudPreparation>,
    /// Native decoder for direct Cloud only. Runs on the ordered send
    /// worker, never the UI thread or a computer chat.
    pub direct_video_sheet: Option<VideoSheet>,
    /// Exercise the real Cloud lifecycle without a production endpoint or disk cache.
    #[cfg(test)]
    pub(crate) gateway_loopback: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workspace {
    Discover,
    Persistent,
    Execution,
}

impl Workspace {
    pub fn for_session(id: &str) -> Self {
        if crate::execution::is_execution_session(id) { Self::Execution } else { Self::Persistent }
    }
}

impl Config {
    /// Prepare only direct Cloud auth. This never connects to a persistent host.
    pub fn prepare_cloud(&self) -> Option<CloudPreparation> {
        let Endpoint::Cloud(account) = &self.endpoint else { return None };
        if self.workspace == Workspace::Persistent { return None; }
        CloudPreparation::start(self, account).map(|(slot, _)| slot)
    }

    pub fn cloud(account: crate::cloud::Account) -> Self {
        Self::with_endpoint(Endpoint::Cloud(account))
    }
    pub fn custom(factory: TransportFactory) -> Self {
        Self::with_endpoint(Endpoint::Custom(factory))
    }
    fn with_endpoint(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            max_reconnect_attempts: None,
            base_backoff: Duration::from_secs(1),
            phone_offline: device_path(),
            working_dir: None,
            directory_workspace: None,
            workspace: Workspace::Discover,
            restore_recent_on_startup: false,
            startup_tabs: Default::default(),
            fork_from: None,
            prepared: None,
            direct_video_sheet: None,
            #[cfg(test)]
            gateway_loopback: None,
        }
    }
}

/// What the UI can ask of the attached session. `id` is a local
/// correlation id handed out by [`Connection::send`].
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Message { id: u64, content: String },
    /// A prompt with attached photos or videos. Base64 encoding happens on the wire.
    MessageWithImages { id: u64, content: String, images: Vec<SessionImage> },
    Cancel { id: u64 },
    SoftInterrupt { id: u64, content: String, urgent: bool },
    SoftInterruptWithImages { id: u64, content: String, images: Vec<SessionImage>, urgent: bool },
    CancelSoftInterrupts { id: u64 },
    Ping { id: u64 },
    GetHistory { id: u64 },
    SetModel { id: u64, model: String },
    SetReasoningEffort { id: u64, effort: String },
    Compact { id: u64 },
    RenameSession { id: u64, title: Option<String> },
    Clear { id: u64 },
    /// Refresh the account's session list (answered with `ApiEvent::Sessions`).
    ListSessions { id: u64 },
    /// Account router usage (answered with a `usage` `RuntimeCommandResult`).
    AccountUsage { id: u64 },
}

enum Command {
    Send(Request),
    /// Deliberate user action, unlike a passive foreground probe.
    Resume,
    /// The app returned to the foreground: prove the link now and retry a
    /// pending reconnect immediately instead of after its backoff.
    Wake,
    Stop,
}

fn device_path() -> Arc<AtomicBool> {
    static PATH: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();
    PATH.get_or_init(Default::default).clone()
}

/// Safety net in case a path-restored event is missed. The event itself
/// (`Connection::wake`) normally ends the wait immediately.
const OFFLINE_RECHECK: Duration = Duration::from_secs(30);

/// Report the device's network path. While it is unavailable, reconnecting
/// links wait for it instead of exhausting their retry attempts.
pub fn set_phone_offline(offline: bool) {
    device_path().store(offline, Ordering::Relaxed);
}

/// How long a foreground liveness probe may take before the link is presumed
/// dead. Suspended sockets often look open until keepalives give up.
const WAKE_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Cheap, cloneable handle used by the UI to send requests.
#[derive(Clone)]
pub struct Connection {
    commands: Sender<Command>,
    next_id: Arc<Mutex<u64>>,
    windows: WindowCatalog,
    recall: RecallLink,
    composer: Arc<AtomicBool>,
}

/// Unlike normal commands, a take-back must never queue across a reconnect.
type RecallLink = Arc<Mutex<Option<RecallTarget>>>;
type InterruptSends = Arc<Mutex<std::collections::HashMap<String, InterruptSend>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InterruptSend {
    /// Still owned by this direct link's ordered queue, not the HTTP worker.
    Waiting,
    /// No server-side take-back may overtake the SDK send.
    Sending,
    Acknowledged,
}

#[derive(Clone)]
struct RecallTarget {
    session_id: String,
    client: JcodeClient,
    replies: Sender<ConnectionOutput>,
    sends: InterruptSends,
}

/// Published only from a live cloud attachment, never the sidebar disk replay.
/// Replacing the catalog or leaving the session loop revokes outstanding tickets.
type WindowCatalog = Arc<Mutex<Option<Arc<WindowSource>>>>;

struct WindowSource {
    client: JcodeClient,
    account: crate::Account,
    attached: String,
    sessions: std::collections::HashSet<String>,
}

impl WindowSource {
    fn live(endpoint: &Endpoint, client: &JcodeClient, attached: &str, output: &ConnectionOutput, listed_this_link: bool) -> Option<Self> {
        let Endpoint::Cloud(account) = endpoint else { return None };
        let rows = match output {
            ConnectionOutput::StartupSessions(rows) if listed_this_link => rows,
            ConnectionOutput::Event(ApiEvent::Sessions { sessions }) => sessions,
            _ => return None,
        };
        Some(Self {
            client: client.clone(),
            account: account.clone(),
            attached: attached.to_owned(),
            sessions: rows.iter()
                .filter(|s| !s.archived && s.parent_session_id.is_none() && crate::startup_sessions::has_history(s))
                .map(|s| s.session_id.clone()).collect(),
        })
    }
}

/// A queued window read must not hold an SSH lease or follow a reconnect.
pub struct WindowHistory {
    source: Weak<WindowSource>,
    target: String,
}

impl WindowHistory {
    pub fn current(&self, connection: &Connection, attached: &str) -> bool {
        connection.windows.try_lock().ok().is_some_and(|slot| {
            slot.as_ref().is_some_and(|s| {
                s.attached == attached && Weak::ptr_eq(&self.source, &Arc::downgrade(s)) && !s.client.is_closed()
            })
        })
    }

    /// Blocking, for a background executor only. GetHistory is attachment-only.
    /// PeekSession returns a bounded History directly to this request's waiter.
    /// Install with `SessionState::apply_peek_history`, not as a full attach.
    pub fn read(&self) -> Option<ApiEvent> {
        const MESSAGES: u32 = 24;
        // A dismissed map may still have a blocking SDK request in flight.
        static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let _permit = LIMIT.try_acquire().ok()?;
        let client = self.source.upgrade()?.client.clone();
        if client.is_closed() { return None; }
        let event = client.request(jcode_sdk::ApiRequest::PeekSession {
            session_id: self.target.clone(),
            limit: Some(MESSAGES),
        }).ok()?.event;
        if client.is_closed() || self.source.upgrade().is_none() { return None; }
        match &event {
            ApiEvent::History { session_id, messages, .. } if session_id == &self.target
                && (1..=MESSAGES as usize).contains(&messages.len()) => Some(event),
            _ => None,
        }
    }
}

pub(crate) fn interrupt_client_id(id: u64) -> String {
    format!("ios-{id}")
}

impl Connection {
    /// Starts the connection thread. `on_output` is called from that thread
    /// for each phase change and event (use it to wake the UI).
    pub fn start(
        config: Config,
        resume_session_id: Option<String>,
        on_output: impl Fn(ConnectionOutput) + Send + 'static,
    ) -> Connection {
        crate::timing::event("connection start", "");
        let (tx, rx) = mpsc::channel();
        let windows = WindowCatalog::default();
        let published = windows.clone();
        let recall = RecallLink::default();
        let target = recall.clone();
        let composer = Arc::new(AtomicBool::new(false));
        let visible = composer.clone();
        std::thread::Builder::new()
            .name("jcode-connection".into())
            .spawn(move || run(config, resume_session_id, rx, on_output, published, target, visible))
            .expect("spawn connection thread");
        // Receipts are visible to other phones attached to the same session.
        // Never restart two links at the same predictable ios-1, ios-2, ...
        let first = rand::random::<u64>() >> 1;
        Connection { commands: tx, next_id: Arc::new(Mutex::new(first)), windows, recall, composer }
    }

    /// One foreground composer per link. Drop the callback on tab change.
    /// Occlusion can happen without another draw, so it can also pause the
    /// watch explicitly. This never queues work or keeps the link alive.
    #[must_use]
    pub fn watch_composer(&self) -> impl Fn(bool) + 'static {
        let watch = Arc::downgrade(&self.composer);
        move |visible| {
            if let Some(flag) = watch.upgrade() { flag.store(visible, Ordering::Relaxed); }
        }
    }

    /// No command is queued: a sleeping or reconnecting workspace stays that way.
    pub fn window_history(&self, account: &crate::Account, attached: &str, target: &str) -> Option<WindowHistory> {
        let slot = self.windows.try_lock().ok()?;
        let source = slot.as_ref()?;
        if source.account.api_base != account.api_base || source.account.api_key != account.api_key
            || source.attached != attached || attached.trim().is_empty() || attached == target || target.trim().is_empty()
            || Workspace::for_session(attached) != Workspace::for_session(target)
            || !source.sessions.contains(target) || source.client.is_closed()
        {
            return None;
        }
        Some(WindowHistory { source: Arc::downgrade(source), target: target.to_owned() })
    }

    /// Like `start` but returns a channel instead of a callback.
    pub fn start_with_channel(
        config: Config,
        resume_session_id: Option<String>,
    ) -> (Connection, Receiver<ConnectionOutput>) {
        let (tx, rx) = mpsc::channel();
        let c = Self::start(config, resume_session_id, move |o| {
            let _ = tx.send(o);
        });
        (c, rx)
    }

    fn next_request_id(&self) -> u64 {
        let mut next = self.next_id.lock().unwrap();
        *next += 1;
        *next - 1
    }

    /// Queues a request with a fresh id. Returns the id.
    pub fn send(&self, build: impl FnOnce(u64) -> Request) -> u64 {
        let id = self.next_request_id();
        let _ = self.commands.send(Command::Send(build(id)));
        id
    }

    fn recall_target(&self, sid: &str) -> Option<RecallTarget> {
        let target = self.recall.lock().ok()?.clone()?;
        (sid == target.session_id && !target.client.is_closed()).then_some(target)
    }

    pub(crate) fn recall_ready(&self, sid: &str, client_id: &str) -> bool {
        self.recall_target(sid).is_some_and(|target| {
            matches!(target.sends.lock().unwrap().get(client_id),
                Some(InterruptSend::Waiting | InterruptSend::Acknowledged))
        })
    }

    /// The ordered worker and the UI compete for one local ticket. Once
    /// claimed for HTTP, v1 does not support withdrawing an interleave.
    pub(crate) fn take_waiting_interrupt(&self, sid: &str, client_id: &str) -> bool {
        let Some(target) = self.recall_target(sid) else { return false };
        let mut sends = target.sends.lock().unwrap();
        if sends.get(client_id) != Some(&InterruptSend::Waiting) { return false; }
        sends.remove(client_id);
        true
    }

    pub(crate) fn recall_interrupt(&self, sid: &str, client_id: &str) -> Option<u64> {
        let RecallTarget { session_id, client, replies, sends } = self.recall_target(sid)?;
        if sends.lock().unwrap().get(client_id) != Some(&InterruptSend::Acknowledged) {
            return None;
        }
        let request_id = self.next_request_id();
        let client_id = client_id.to_owned();
        std::thread::Builder::new().spawn(move || {
            // Only the SDK waiter knows which request this reply answered. A
            // refusal, an ambiguous result or a timeout is not a turn error.
            let (cancelled, missed) = match client.cancel_soft_interrupts_by_id(&session_id, &[&client_id]) {
                Ok((ids, missed)) => (ids == [client_id.as_str()] && missed.is_empty(),
                    ids.is_empty() && missed == [client_id.as_str()]),
                Err(e) => { record_error(&e.kind); (false, false) }
            };
            // An exact miss is final for this ID, not proof of delivery. Leave
            // the row in place for the usual injection or terminal event.
            if cancelled || missed { sends.lock().unwrap().remove(&client_id); }
            let _ = replies.send(ConnectionOutput::InterruptRecall { session_id, request_id, client_id, cancelled });
        }).ok()?;
        Some(request_id)
    }

    /// Call when the app returns to the foreground.
    pub fn wake(&self) {
        crate::timing::event("connection wake", "");
        let _ = self.commands.send(Command::Wake);
    }

    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    pub fn stop(&self) {
        crate::timing::event("connection stop requested", "");
        *self.windows.lock().unwrap() = None;
        *self.recall.lock().unwrap() = None;
        let _ = self.commands.send(Command::Stop);
    }
}

enum Failure {
    /// Retrying cannot help (sign-in expired, no subscription, bad host key).
    Fatal(String),
    Retry(String),
    Stopped,
}

fn classify(e: jcode_sdk::Error) -> Failure {
    record_error(&e.kind);
    match e.kind {
        ErrorKind::Cancelled => Failure::Stopped,
        // Deterministic launch errors need an update or configuration fix,
        // not another connection attempt. Transient EOF stays Disconnected.
        ErrorKind::CloudAuth | ErrorKind::CloudNotEntitled | ErrorKind::HostKeyMismatch
        | ErrorKind::StartupFailed | ErrorKind::LaunchFailed | ErrorKind::JcodeNotFound => {
            Failure::Fatal(e.message)
        }
        _ => Failure::Retry(e.message),
    }
}

/// Never derive diagnostic labels from error text or harness payloads.
fn error_event(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::ConnectFailed => "connection error connect failed",
        ErrorKind::HandshakeFailed => "connection error handshake failed",
        ErrorKind::Timeout => "connection error timeout",
        ErrorKind::Disconnected => "connection error disconnected",
        ErrorKind::UnexpectedReply => "connection error unexpected reply",
        ErrorKind::Harness(_) => "connection error harness",
        ErrorKind::Transport => "connection error transport",
        ErrorKind::Protocol => "connection error protocol",
        ErrorKind::LaunchFailed => "connection error launch failed",
        ErrorKind::JcodeNotFound => "connection error jcode not found",
        ErrorKind::StartupFailed => "connection error startup failed",
        ErrorKind::StartupTimeout => "connection error startup timeout",
        ErrorKind::InvalidInstanceHome => "connection error invalid instance home",
        ErrorKind::InvalidOption => "connection error invalid option",
        ErrorKind::UnsupportedTransport => "connection error unsupported transport",
        ErrorKind::EventBufferOverflow => "connection error event buffer overflow",
        ErrorKind::Cancelled => "connection error cancelled",
        ErrorKind::CloudAuth => "connection error cloud auth",
        ErrorKind::CloudNotEntitled => "connection error cloud not entitled",
        ErrorKind::HostKeyMismatch => "connection error host key mismatch",
    }
}

fn record_error(kind: &ErrorKind) {
    crate::timing::event(error_event(kind), "");
}

/// Commands that arrive before the session is live are kept, not dropped.
struct Inbox {
    rx: Receiver<Command>,
    queued: Vec<Request>,
    stopped: bool,
    woken: bool,
}

impl Inbox {
    fn drain(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Command::Send(r)) => self.queued.push(r),
                Ok(Command::Wake) => self.woken = true,
                Ok(Command::Resume) => self.woken = true,
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
                    self.stopped = true;
                    return;
                }
                Err(TryRecvError::Empty) => return,
            }
        }
    }
    /// Sleep up to `d`, waking early on stop or foreground. Returns false when stopped.
    fn sleep(&mut self, d: Duration) -> bool {
        let until = std::time::Instant::now() + d;
        while let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
            match self.rx.recv_timeout(left) {
                Ok(Command::Send(r)) => self.queued.push(r),
                Ok(Command::Wake | Command::Resume) => {
                    self.woken = true;
                    break;
                }
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.stopped = true;
                    return false;
                }
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        !self.stopped
    }

    fn wait_for_user(&mut self) -> bool {
        self.queued.retain(Request::interactive);
        while self.queued.is_empty() {
            match self.rx.recv() {
                Ok(Command::Send(request)) if request.interactive() => self.queued.push(request),
                Ok(Command::Resume) => return true,
                Ok(Command::Stop) | Err(_) => return false,
                Ok(Command::Wake | Command::Send(_)) => {}
            }
        }
        true
    }
}

fn open(config: &Config, workspace: &mut Workspace, inbox: &Mutex<Inbox>, emit: &dyn Fn(ConnectionOutput)) -> jcode_sdk::Result<(JcodeClient, Option<crate::execution::Lease>)> {
    match &config.endpoint {
        Endpoint::Cloud(account) => {
            let progress =
                |m: &str| emit(ConnectionOutput::Phase(ConnectionPhase::Provisioning { message: m.into() }));
            let cancelled = || {
                let mut i = inbox.lock().unwrap();
                i.drain();
                i.stopped
            };
            if *workspace != Workspace::Persistent {
                let gateway = crate::execution::Gateway::for_connection(config);
                if *workspace == Workspace::Discover {
                    *workspace = if gateway.enabled(account)? { Workspace::Execution } else { Workspace::Persistent };
                }
                if *workspace == Workspace::Execution {
                    let (client, lease) = gateway.connect(account, &progress, &cancelled)?;
                    return Ok((client, Some(lease)));
                }
            }
            crate::cloud::connect(account, &progress, &cancelled).map(|client| (client, None))
        }
        Endpoint::Custom(factory) => {
            let options = ConnectOptions {
                client_name: crate::cloud::sdk_client_name(),
                supports_inline_html: crate::inline_html::available(),
                ensure_runtime: false,
                ..Default::default()
            };
            JcodeClient::connect_with(factory()?, options).map(|client| (client, None))
        }
    }
}

/// How long to wait for the RuntimeInfo attach pushes before asking for it.
const RUNTIME_INFO_FALLBACK: Duration = Duration::from_secs(8);

const SESSION_LIST_LIMIT: u32 = 80;

#[derive(Clone, Copy)]
enum StartupStage {
    Attach,
    Create,
    Fork,
    ValidateRuntime,
}

fn startup_progress(cloud: bool, stage: StartupStage, emit: &dyn Fn(ConnectionOutput)) {
    if cloud {
        let message = match stage {
            StartupStage::Attach => "Reopening your Jcode session…",
            StartupStage::Create => "Creating your Jcode session…",
            StartupStage::Fork => "Forking your Jcode session…",
            StartupStage::ValidateRuntime => "Checking the Jcode serverless runtime…",
        };
        emit(ConnectionOutput::Phase(ConnectionPhase::Provisioning { message: message.into() }));
    }
}

/// Resume exactly the requested session, or create one only for a fresh start.
fn attach(client: &JcodeClient, resume: Option<&str>, working_dir: Option<String>) -> jcode_sdk::Result<jcode_sdk::SessionInfo> {
    if let Some(id) = resume {
        // A missing session can mean this is the wrong host. Never replace an
        // explicit resume with a blank session, regardless of the attach error.
        return client.attach_session(id);
    }
    client.create_session(working_dir)
}

fn run(
    mut config: Config,
    mut target_session: Option<String>,
    commands: Receiver<Command>,
    emit: impl Fn(ConnectionOutput),
    windows: WindowCatalog,
    recall: RecallLink,
    composer: Arc<AtomicBool>,
) {
    // Covers every exit, including fatal errors and exhausted retries.
    struct Stopped;
    impl Drop for Stopped {
        fn drop(&mut self) {
            crate::timing::event("connection stopped", "");
        }
    }
    let _stopped = Stopped;
    // Cloud sessions cache every History snapshot so the next open can paint
    // instantly. Custom endpoints (tests, probes) never touch the disk cache.
    let cloud = matches!(config.endpoint, Endpoint::Cloud(_));
    #[cfg(test)]
    let caching = cloud && config.gateway_loopback.is_none();
    #[cfg(not(test))]
    let caching = cloud;
    let mut showed_cached = false;
    let emit = move |o: ConnectionOutput| {
        if caching {
            match &o {
                ConnectionOutput::Event(event @ ApiEvent::History { .. }) => {
                    crate::transcript_cache::store(event);
                }
                ConnectionOutput::Event(event @ ApiEvent::Sessions { .. }) => {
                    crate::transcript_cache::store_session_list(event);
                }
                ConnectionOutput::StartupSessions(sessions) => {
                    crate::transcript_cache::store_session_list(&ApiEvent::Sessions {
                        sessions: sessions.iter().take(SESSION_LIST_LIMIT as usize).cloned().collect(),
                    });
                }
                _ => {}
            }
        }
        emit(o)
    };
    if caching && let Some(ApiEvent::Sessions { sessions }) = crate::transcript_cache::load_session_list() {
        emit(ConnectionOutput::CachedSessions(sessions));
    }
    if caching
        && config.fork_from.is_none()
        && let Some(cached) = target_session.as_deref().and_then(crate::transcript_cache::load)
    {
        // Shown while connecting; the fresh snapshot replaces it on arrival.
        emit(ConnectionOutput::Event(cached));
        showed_cached = true;
    }
    let phase = |p| emit(ConnectionOutput::Phase(p));
    let is_fork = config.fork_from.is_some();
    let mut workspace = config.fork_from.as_deref().or(target_session.as_deref())
        .map(Workspace::for_session).unwrap_or(config.workspace);
    let inbox = Mutex::new(Inbox { rx: commands, queued: vec![], stopped: false, woken: false });
    let mut attempt: u32 = 0;
    let mut startup_catalog = None;
    loop {
        let started = std::time::Instant::now();
        let mut listed_this_link = false;
        let opening_fork = config.fork_from.is_some();
        let mut history = None;
        if attempt == 0 { phase(ConnectionPhase::Connecting); }
        // A failed link stays visibly disconnected through backoff and the
        // following handshake. Provisioning is progress, not a reconnection.
        let progress = |output| {
            if attempt == 0 { emit(output); }
        };
        let mut renewal = None;
        let opened = open(&config, &mut workspace, &inbox, &progress);
        // A late preflight must not survive to a retry or lease renewal.
        config.prepared = None;
        let outcome = opened.map_err(classify).and_then(|(client, lease)| {
            renewal = lease;
            crate::timing::stage("session connect", started.elapsed());
            // A missing direct Cloud source cannot reappear by reconnecting.
            // Apply this to both halves of a fork, as well as normal resume.
            let classify_attach = |e: jcode_sdk::Error| {
                if renewal.is_some() && matches!(e.kind, ErrorKind::Harness(jcode_sdk::api::ErrorCode::UnknownSession)) {
                    record_error(&e.kind);
                    Failure::Fatal(e.message)
                } else {
                    classify(e)
                }
            };
            if let Some(source) = config.fork_from.as_deref() {
                // Attach exactly the requested source. Never fall back to a new
                // empty session when the source no longer exists.
                startup_progress(cloud, StartupStage::Attach, &progress);
                client.attach_session(source).map_err(classify_attach)?;
                startup_progress(cloud, StartupStage::Fork, &progress);
                let fork = crate::timing::timed("session fork", || client.fork_session(source)).map_err(|e| {
                    record_error(&e.kind);
                    // A lost response may still have created a fork. Do not
                    // replay a non-idempotent request and create duplicates.
                    Failure::Fatal(format!("Could not fork session: {}", e.message))
                })?;
                target_session = Some(fork.session_id);
                // Retries must open an ordinary link to the child, even if
                // this first attach or the subsequent runtime check fails.
                config.fork_from = None;
                let stream = client.events(target_session.as_deref());
                startup_progress(cloud, StartupStage::Attach, &progress);
                let session = client.attach_session(target_session.as_deref().unwrap()).map_err(classify_attach)?;
                return Ok((client, session, stream));
            }
            if config.restore_recent_on_startup && target_session.is_none() {
                let mut sessions = crate::timing::timed("startup sessions", || client.list_sessions()).map_err(classify)?;
                if cloud {
                    sessions.retain(|s| Workspace::for_session(&s.session_id) == workspace);
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                target_session = config.startup_tabs.cloud_target(&sessions, now);
                startup_catalog = Some(sessions);
                listed_this_link = true;
            }
            // Subscribe before the attach request. The SDK does not replay
            // pushes, and the reader can receive RuntimeInfo or live content
            // before the thread waiting for Attached resumes. Losing the
            // former requests another large routes snapshot; losing the
            // latter truncates a turn joined during attach. A new session has
            // no id yet, so subscribe to this connection until create returns.
            // A repo tap can replace a blank tab while its link is opening.
            // Do not create the superseded session if Stop has already arrived.
            {
                let mut pending = inbox.lock().unwrap();
                pending.drain();
                if pending.stopped { return Err(Failure::Stopped); }
            }
            let stream = client.events(target_session.as_deref());
            startup_progress(cloud, if target_session.is_some() { StartupStage::Attach } else { StartupStage::Create }, &progress);
            let session = if is_fork {
                // A fork must never silently become a blank conversation.
                client.attach_session(target_session.as_deref().unwrap()).map_err(classify_attach)?
            } else {
                crate::timing::timed("session attach", || {
                    let dir = config.working_dir.clone().filter(|_| config.directory_workspace.is_none_or(|owner| owner == workspace));
                    attach(&client, target_session.as_deref(), dir)
                })
                .map_err(|e| {
                    // A lost create reply is ambiguous. Do not open another
                    // empty Cloud chat on every reconnect or retry a missing id.
                    if renewal.is_some() && target_session.is_none() {
                        record_error(&e.kind);
                        Failure::Fatal(e.message)
                    } else {
                        classify_attach(e)
                    }
                })?
            };
            Ok((client, session, stream))
        }).and_then(|(client, session, stream)| {
            if matches!(config.endpoint, Endpoint::Cloud(_)) {
                if Workspace::for_session(&session.session_id) != workspace {
                    return Err(Failure::Fatal("The session belongs to a different cloud workspace.".into()));
                }
                if target_session.as_ref().is_some_and(|id| *id != session.session_id) {
                    return Err(Failure::Fatal("The workspace attached a different session.".into()));
                }
                target_session = Some(session.session_id.clone());
                if opening_fork && renewal.is_some() {
                    // Direct Cloud has independent HTTP reads. Start the one
                    // child snapshot now, but never publish or cache it unless
                    // this exact attachment passes runtime validation below.
                    history = Some(initial_history(&client, &session.session_id));
                }
                // Do not trust a launch flag alone. Old companion binaries or a
                // restored local route must not run a queued prompt on the VM.
                startup_progress(cloud, StartupStage::ValidateRuntime, &progress);
                let frame = crate::timing::timed("session runtime validation", || {
                    let frame = client.request(jcode_sdk::ApiRequest::GetRuntimeInfo {
                        session_id: session.session_id.clone(),
                    }).map_err(classify)?;
                    require_serverless(&frame.event, &session.session_id)
                        .map_err(Failure::Fatal)?;
                    Ok(frame)
                })?;
                emit(ConnectionOutput::Event(frame.event));
            }
            Ok((client, session, stream))
        });
        if inbox.lock().unwrap().stopped {
            break;
        }
        let last_error: String = match outcome {
            Ok((client, session, stream)) => {
                crate::timing::stage("session ready", started.elapsed());
                let sid = session.session_id.clone();
                target_session = Some(sid.clone());
                if renewal.is_none() { phase(ConnectionPhase::Connected); }
                attempt = 0;
                emit(ConnectionOutput::Event(ApiEvent::HelloOk {
                    version: jcode_sdk::api::API_VERSION_MAJOR,
                    server: client.server.clone(),
                    capabilities: client.capabilities.clone(),
                }));
                let busy = session_is_busy(&session.status);
                emit(ConnectionOutput::Event(ApiEvent::Attached { session }));
                if let Some(lease) = &renewal {
                    phase(ConnectionPhase::Connected);
                    if let Some(output) = lease.take_turn_start(&sid) { emit(output); }
                    if let Some(output) = lease.take_environments(&sid) { emit(output); }
                    if let Some(output) = lease.take_route(&sid) { emit(output); }
                }
                let emit_live = |output| {
                    if let Some(source) = WindowSource::live(&config.endpoint, &client, &sid, &output, listed_this_link) {
                        *windows.lock().unwrap() = Some(Arc::new(source));
                    }
                    emit(output);
                };
                if let Some(sessions) = startup_catalog.take() {
                    emit_live(ConnectionOutput::StartupSessions(sessions));
                }
                let (snapshots, initial) = history.unwrap_or_else(|| initial_history(&client, &sid));
                if !listed_this_link {
                    fetch_snapshot(&client, jcode_sdk::ApiRequest::ListSessions {
                        include_archived: false, limit: Some(SESSION_LIST_LIMIT),
                    }, &snapshots);
                }
                fetch_snapshot(&client, jcode_sdk::ApiRequest::ListModels { session_id: sid.clone() }, &snapshots);
                // This belongs to attachment, not to the live command loop.
                // Direct Cloud delivers its complete board through SSE only.
                if renewal.is_none() { fetch_todo_state(&client, &sid, &snapshots, ConnectionOutput::Event); }
                drop(snapshots);
                let end = session_loop(&client, &sid, busy, &stream, &inbox, &emit_live, started,
                    std::mem::take(&mut showed_cached), initial, renewal, &recall, &composer, config.direct_video_sheet);
                *windows.lock().unwrap() = None;
                match end {
                    LinkEnd::Stopped => break,
                    LinkEnd::Sleep => {
                        // Release the grant before waiting for explicit input.
                        drop(stream);
                        drop(client);
                        phase(ConnectionPhase::Sleeping);
                        if !inbox.lock().unwrap().wait_for_user() { break; }
                        continue;
                    }
                    LinkEnd::Renew => continue,
                    LinkEnd::Lost => {}
                }
                crate::timing::stage("session lost after", started.elapsed());
                "Connection lost".into()
            }
            Err(Failure::Stopped) => break,
            Err(Failure::Fatal(reason)) => {
                crate::timing::event("session fatal", &reason);
                phase(ConnectionPhase::Failed { reason });
                return;
            }
            Err(Failure::Retry(e)) => {
                crate::timing::stage("session connect failed", started.elapsed());
                crate::timing::event("session connect error", &e);
                e
            }
        };
        // With no network path every dial fails instantly. Don't spend the
        // retry budget on an outage the phone already knows about. Wait for
        // the path to return, which wakes this link, instead of failing.
        if config.phone_offline.load(Ordering::Relaxed) {
            phase(ConnectionPhase::Reconnecting { attempt: attempt.max(1) });
            crate::timing::event("session retry", "waiting for network path");
            let mut stopped = false;
            while config.phone_offline.load(Ordering::Relaxed) {
                if !inbox.lock().unwrap().sleep(OFFLINE_RECHECK) { stopped = true; break; }
                if std::mem::take(&mut inbox.lock().unwrap().woken) { break; }
            }
            if stopped { break; }
            attempt = 0;
            continue;
        }
        attempt += 1;
        if let Some(max) = config.max_reconnect_attempts
            && attempt > max
        {
            let mut reason = format!("Could not reach server after {max} attempts");
            if !last_error.is_empty() {
                reason = format!("{reason}: {last_error}");
            }
            phase(ConnectionPhase::Failed { reason });
            return;
        }
        phase(ConnectionPhase::Reconnecting { attempt });
        let delay = (config.base_backoff * 2u32.saturating_pow(attempt - 1)).min(Duration::from_secs(30));
        crate::timing::event("session retry", &format!("attempt={attempt} backoff={}ms", delay.as_millis()));
        if !inbox.lock().unwrap().sleep(delay) {
            break;
        }
        // A wake during backoff means the user is looking. Further failures
        // should retry quickly again rather than continuing a long backoff.
        if std::mem::take(&mut inbox.lock().unwrap().woken) {
            attempt = 1;
        }
    }
    phase(ConnectionPhase::Disconnected);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkEnd { Stopped, Lost, Renew, Sleep }

const EXECUTION_IDLE: Duration = Duration::from_secs(120);

fn execution_boundary(renew: Option<Instant>, busy: bool, idle: Duration) -> Option<LinkEnd> {
    let deadline = renew?;
    if busy { return None; }
    if idle >= EXECUTION_IDLE { return Some(LinkEnd::Sleep); }
    (Instant::now() >= deadline).then_some(LinkEnd::Renew)
}

/// Fire history before the other snapshots on the single SSH channel. All
/// requests remain independent so a withheld reply never blocks commands.
fn initial_history(client: &JcodeClient, sid: &str) -> (Sender<ConnectionOutput>, Receiver<ConnectionOutput>) {
    let (tx, rx) = mpsc::channel();
    fetch_snapshot(client, jcode_sdk::ApiRequest::GetHistory { session_id: sid.into() }, &tx);
    (tx, rx)
}

fn fetch_snapshot(client: &JcodeClient, req: jcode_sdk::ApiRequest, out: &Sender<ConnectionOutput>) {
    let (client, out) = (client.clone(), out.clone());
    let label = format!("initial {}", snapshot_name(&req));
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let history = match &req {
            jcode_sdk::ApiRequest::GetHistory { session_id } => Some(session_id.clone()),
            _ => None,
        };
        let reply = client.request(req).map(|frame| frame.event);
        crate::timing::stage(&label, start.elapsed());
        // The SDK can return either a transport error or an error frame.
        // Neither is an empty transcript or an error in a live user turn.
        let output = match (history, reply) {
            (Some(expected), Ok(event))
                if matches!(&event, ApiEvent::History { session_id, .. } if session_id == &expected) =>
            {
                ConnectionOutput::Event(event)
            }
            (Some(_), _) => ConnectionOutput::HistoryUnavailable,
            (None, Ok(event)) => ConnectionOutput::Event(event),
            (None, Err(_)) => return,
        };
        let _ = out.send(output);
    });
}

/// Pump events and requests until stop, a link drop or a lease boundary.
/// Request workers return outcomes over `results` so a slow reply never
/// stalls the stream.
fn session_loop(
    client: &JcodeClient,
    sid: &str,
    attached_busy: bool,
    stream: &jcode_sdk::EventStream,
    inbox: &Mutex<Inbox>,
    emit: &dyn Fn(ConnectionOutput),
    started: std::time::Instant,
    showed_cached: bool,
    initial: Receiver<ConnectionOutput>,
    mut lease: Option<crate::execution::Lease>,
    recall: &RecallLink,
    composer: &Arc<AtomicBool>,
    video_sheet: Option<VideoSheet>,
) -> LinkEnd {
    let renewal = lease.as_ref().map(|link| link.renew_at);
    let mut facts = composer_poll::Poll::new(lease.is_some());
    let (replies, recalls) = mpsc::channel();
    let (changes, changed) = mpsc::channel();
    // Direct Cloud v1 supports only local tickets before HTTP handoff. The
    // persistent SDK can also withdraw acknowledged sends on the same link.
    let sends = InterruptSends::default();
    let can_recall = renewal.is_none() && client.supports("soft_interrupt_ids") && !client.supports("mobile.cloud.v1");
    if can_recall || renewal.is_some() {
        *recall.lock().unwrap() = Some(RecallTarget {
            session_id: sid.to_owned(), client: client.clone(), replies: replies.clone(), sends: sends.clone(),
        });
    }
    let (results, outcomes) = mpsc::channel::<ApiEvent>();
    // Attach already pushes RuntimeInfo (routes are ~700 KB). Requesting it
    // too puts a third copy ahead of history on the one channel. Only ask
    // if an older server has not pushed it shortly after attach.
    // Direct Cloud has already returned RuntimeInfo during validation, and
    // does not push a second copy after attachment.
    let mut runtime_info_due = renewal.is_none().then(|| std::time::Instant::now() + RUNTIME_INFO_FALLBACK);
    // History replaces the reducer's transcript. Once local commands have
    // advanced it, an initial snapshot may be stale and must not rewind that
    // state. Explicit GetHistory replies still use the normal results path.
    // Live stream events do not supersede it: when attaching to a turn that is
    // already running they are the tail of a conversation the snapshot holds,
    // and the reducer merges them after the history.
    let mut history_superseded = false;
    let mut initial_history_seen = false;
    let mut history_deadline = Some(Instant::now() + SLOW_AFTER);
    // Joined a turn already in flight. If the first live content is a delta,
    // its start was never seen and the live message is truncated, so resync
    // from history when the turn ends. Tool events carry their own identity.
    let mut joined_busy = attached_busy;
    let mut first_content_seen = false;
    let mut resync_at_turn_end = false;
    // Outstanding foreground probe: deadline and its reply channel.
    let mut probe: Option<(std::time::Instant, Receiver<bool>)> = None;
    // Keep route changes, sends and Stop in UI order on the direct link.
    // Reads remain independent, and the SDK returns immediately for a turn
    // notification. Dropping the link invalidates unstarted commands.
    let ordered = renewal.map(|_| {
        let owner = Arc::new(client.clone());
        let weak = Arc::downgrade(&owner);
        let (tx, rx) = mpsc::channel::<upload::Command>();
        let (sid, results) = (sid.to_owned(), results.clone());
        let sends = sends.clone();
        let changed = changes.clone();
        std::thread::spawn(move || {
            for (mut request, ticket) in rx {
                if weak.strong_count() == 0 { break; }
                let follow_up = request.interrupt_id();
                if let Some(id) = &follow_up && !sends.lock().unwrap().contains_key(id) { continue; }
                let prepared = video_sheet.map_or(Ok(()), |sample| upload::prepare(&mut request, sample));
                // Do not cross the SDK boundary if Stop, Take back, or a
                // terminal event won the ticket during native decoding.
                if ticket.is_some_and(|t| !t.claim()) { continue; }
                if let Some(id) = follow_up {
                    if sends.lock().unwrap().remove(&id) != Some(InterruptSend::Waiting) {
                        continue;
                    }
                    let _ = changed.send(());
                }
                if let Err(message) = prepared {
                    // A failed local decode cannot end another prompt's turn.
                    if let Some(client_id) = request.interrupt_id() {
                        let _ = replies.send(ConnectionOutput::FollowUpNotSent {
                            session_id: sid.clone(), client_id, message,
                        });
                    } else {
                        let _ = results.send(ApiEvent::Error {
                            code: jcode_sdk::api::ErrorCode::InvalidRequest, message: message.into(),
                        });
                    }
                    continue;
                }
                // Closing a tab or signing out during decoding revokes this
                // link. Do not hold its SDK client across the native call.
                let Some(client) = weak.upgrade() else { break };
                run_request(&client, &sid, request, &results);
            }
        });
        (owner, tx)
    });
    let mut upload = upload::Pending::default();
    // The SDK locks its writer only *after* we encode attachments. Serialize
    // persistent inputs from the start, including the bounded soft-interrupt
    // ACK wait. Stop, recall and other controls stay off this queue.
    let persistent = renewal.is_none().then(|| {
        let owner = Arc::new(client.clone());
        let weak = Arc::downgrade(&owner);
        let (tx, rx) = mpsc::channel::<Request>();
        let (sid, results, sends) = (sid.to_owned(), results.clone(), sends.clone());
        std::thread::spawn(move || {
            for request in rx {
                let Some(client) = weak.upgrade() else { break };
                let sending = request.interrupt_id().filter(|_| can_recall);
                let success = run_request(&client, &sid, request, &results);
                if let Some(id) = sending {
                    let mut sends = sends.lock().unwrap();
                    if !success {
                        sends.remove(&id);
                    } else if let Some(state) = sends.get_mut(&id) {
                        *state = InterruptSend::Acknowledged;
                        let _ = changes.send(());
                    }
                }
            }
        });
        (owner, tx)
    });
    let mut health = LinkHealth::Healthy;
    let mut busy = attached_busy;
    // Include time spent suspended on phones whose monotonic clock pauses.
    let mut last_action = std::time::SystemTime::now();
    inbox.lock().unwrap().woken = false;
    let end = 'session: loop {
        for result in recalls.try_iter() { emit(result); }
        if changed.try_iter().count() > 0 { emit(ConnectionOutput::InterruptQueueChanged); }
        while let Ok(output) = initial.try_recv() {
            if matches!(output, ConnectionOutput::HistoryUnavailable) {
                history_deadline = None;
                if history_superseded { continue; }
            }
            if matches!(output, ConnectionOutput::Event(ApiEvent::History { .. })) {
                history_deadline = None;
                if !initial_history_seen {
                    crate::timing::stage("session history", started.elapsed());
                }
                initial_history_seen = true;
                if history_superseded {
                    if showed_cached {
                        // The screen still shows the cached snapshot. Refetch
                        // so the explicit reply (which always applies) fixes it.
                        let (client, sid, results) = (client.clone(), sid.to_string(), results.clone());
                        std::thread::spawn(move || {
                            if let Some(event) = execute(&client, &sid, Request::GetHistory { id: 0 }) {
                                let _ = results.send(event);
                            }
                        });
                    }
                    continue;
                }
            }
            emit(output);
        }
        let (queued, woken) = {
            let mut i = inbox.lock().unwrap();
            i.drain();
            if i.stopped {
                break LinkEnd::Stopped;
            }
            if let Some(boundary) = execution_boundary(renewal, busy, last_action.elapsed().unwrap_or(EXECUTION_IDLE)) {
                break boundary;
            }
            (std::mem::take(&mut i.queued), std::mem::take(&mut i.woken))
        };
        if woken && probe.is_none() {
            let (tx, rx) = mpsc::channel();
            let client = client.clone();
            std::thread::spawn(move || {
                let result = client.ping();
                if let Err(e) = &result {
                    record_error(&e.kind);
                }
                let _ = tx.send(result.is_ok());
            });
            probe = Some((std::time::Instant::now() + WAKE_PROBE_TIMEOUT, rx));
        }
        if let Some((deadline, rx)) = &probe {
            match rx.try_recv() {
                Ok(true) => {
                    crate::timing::event("wake probe succeeded", "");
                    probe = None;
                }
                Ok(false) | Err(TryRecvError::Disconnected) => {
                    crate::timing::stage("wake probe failed", started.elapsed());
                    break LinkEnd::Lost;
                }
                Err(TryRecvError::Empty) if std::time::Instant::now() >= *deadline => {
                    crate::timing::stage("wake probe timed out", started.elapsed());
                    break LinkEnd::Lost;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        for request in queued {
            if matches!(request, Request::SetModel { .. } | Request::SetReasoningEffort { .. } | Request::Clear { .. }) {
                facts.invalidate();
            }
            if request.interactive() { last_action = std::time::SystemTime::now(); }
            if matches!(request, Request::Message { .. } | Request::MessageWithImages { .. }) {
                busy = true;
            }
            if request.user_input() || matches!(request, Request::Clear { .. } | Request::Compact { .. } | Request::GetHistory { .. }) {
                history_superseded = true;
            }
            if let Some((_, tx)) = &ordered && request.interactive() {
                if matches!(request, Request::Cancel { .. }) && upload.stop_before_send() {
                    upload.reject(sid, &sends, emit);
                    busy = false;
                    emit(ConnectionOutput::Event(ApiEvent::Error {
                        code: jcode_sdk::api::ErrorCode::InvalidRequest,
                        message: UPLOAD_STOPPED.into(),
                    }));
                    continue;
                }
                if let Some(id) = request.interrupt_id() {
                    sends.lock().unwrap().insert(id, InterruptSend::Waiting);
                    emit(ConnectionOutput::InterruptQueueChanged);
                }
                if upload.dispatch(request, tx).is_err() { break 'session LinkEnd::Lost; }
                continue;
            }
            if let Some((_, tx)) = &persistent && request.user_input() {
                if can_recall && let Some(id) = request.interrupt_id() {
                    sends.lock().unwrap().insert(id, InterruptSend::Sending);
                }
                if tx.send(request).is_err() { break 'session LinkEnd::Lost; }
                continue;
            }
            let (client, sid, results) = (client.clone(), sid.to_string(), results.clone());
            std::thread::spawn(move || run_request(&client, &sid, request, &results));
        }
        while let Ok(event) = outcomes.try_recv() {
            if matches!(event, ApiEvent::Error { .. }) { busy = false; }
            if matches!(event, ApiEvent::RuntimeInfo { .. } | ApiEvent::ModelInfo { .. }) { facts.invalidate(); }
            if ordered.is_some() && matches!(event, ApiEvent::Error { code: jcode_sdk::api::ErrorCode::InvalidRequest, .. }) {
                upload.reject(sid, &sends, emit);
            }
            emit(ConnectionOutput::Event(event));
        }
        if Arc::weak_count(composer) > 0 && composer.load(Ordering::Relaxed) {
            facts.tick(client, sid, busy, emit);
        }
        if runtime_info_due.is_some_and(|due| std::time::Instant::now() >= due) {
            runtime_info_due = None;
            crate::timing::event("runtime_info not pushed", "falling back to request");
            let (client, sid, results) = (client.clone(), sid.to_string(), results.clone());
            std::thread::spawn(move || {
                if let Ok(frame) = client.request(jcode_sdk::ApiRequest::GetRuntimeInfo { session_id: sid }) {
                    let _ = results.send(frame.event);
                }
            });
        }
        let next = stream.next_timeout(Duration::from_millis(50));
        // History can still be outstanding after attachment, including on a
        // cached tab or an automatic retry whose open timer has been retired.
        let mut status = lease.as_ref().map_or(LinkHealth::Healthy, |link| link.turn_health());
        if status == LinkHealth::Healthy && !history_superseded
            && history_deadline.is_some_and(|due| Instant::now() >= due)
        {
            status = LinkHealth::Slow;
        }
        if status != health {
            health = status;
            emit(ConnectionOutput::LinkHealth(status));
        }
        // Even an activity-only progress frame must reach the composer. Drain
        // the coalesced snapshot before any corresponding terminal SDK event.
        if let Some(output) = lease.as_ref().and_then(|link| link.take_environments(sid)) {
            emit(output);
        }
        if let Some(output) = lease.as_ref().and_then(|link| link.take_route(sid)) {
            emit(output);
        }
        match next {
            Some(event) => {
                // A create subscribes before it knows the attached id. A late
                // peek reply after SDK timeout must not reach its reducer/cache.
                if matches!(&event, ApiEvent::History { session_id, .. }
                    | ApiEvent::TurnDone { session_id, .. } | ApiEvent::TurnStopped { session_id, .. }
                    | ApiEvent::MessageAccepted { session_id, .. } | ApiEvent::SessionStatus { session_id, .. }
                    | ApiEvent::SoftInterruptInjected { session_id, .. } if session_id != sid) {
                    continue;
                }
                if let Some((_, tx)) = &ordered {
                    match &event {
                        ApiEvent::MessageAccepted { .. } => {
                            if upload.accept(tx).is_err() { break LinkEnd::Lost; }
                        }
                        ApiEvent::TurnDone { .. } | ApiEvent::TurnStopped { .. } | ApiEvent::Error { .. } => {
                            upload.reject(sid, &sends, emit);
                        }
                        _ => {}
                    }
                }
                match &event {
                    ApiEvent::SoftInterruptInjected { session_id, client_ids, .. } if session_id == sid => {
                        let mut sends = sends.lock().unwrap();
                        for id in client_ids { sends.remove(id); }
                    }
                    ApiEvent::TurnDone { pending_soft_interrupts: None | Some(0), .. } => sends.lock().unwrap().clear(),
                    // The persistent server can requeue inputs on failure. Its
                    // next TurnDone carries the actual pending count.
                    ApiEvent::TurnStopped { .. } if !can_recall => sends.lock().unwrap().clear(),
                    _ => {}
                }
                if matches!(event, ApiEvent::RuntimeInfo { .. }) && runtime_info_due.take().is_some() {
                    crate::timing::stage("session runtime_info pushed", started.elapsed());
                }
                // A streamed History is newer than the initial snapshot.
                history_superseded |= matches!(&event, ApiEvent::History { .. });
                if is_turn_content(&event) && !std::mem::replace(&mut first_content_seen, true) {
                    // A turn this client started was seen from its start.
                    // Otherwise content that beat the initial snapshot may be
                    // duplicated by it, and a joined turn misses everything
                    // before the attach, so resync once it ends.
                    resync_at_turn_end = !history_superseded && (!initial_history_seen || joined_busy);
                }
                let turn_ended = matches!(&event, ApiEvent::TurnDone { .. } | ApiEvent::TurnStopped { .. });
                if turn_ended || matches!(event, ApiEvent::ModelInfo { .. } | ApiEvent::RuntimeInfo { .. }) {
                    facts.invalidate();
                }
                if turn_ended || matches!(&event, ApiEvent::Error { .. })
                    || matches!(&event, ApiEvent::SessionStatus { status, .. } if matches!(status.as_str(), "idle" | "cancelled")) {
                    if busy { last_action = std::time::SystemTime::now(); }
                    busy = false;
                } else if is_turn_content(&event) || matches!(&event, ApiEvent::MessageAccepted { .. })
                    || matches!(&event, ApiEvent::SessionStatus { status, .. } if session_is_busy(status)) {
                    busy = true;
                }
                // Todo writes change the pinned board; refresh it from the
                // server's persisted state (same source as the TUI card).
                let todo_changed = matches!(&event, ApiEvent::ToolDone { name, .. } if name.eq_ignore_ascii_case("todo"));
                if renewal.is_none() && (todo_changed || turn_ended) {
                    fetch_todo_state(client, sid, &results, std::convert::identity);
                }
                if turn_ended {
                    joined_busy = false;
                }
                if let ApiEvent::SessionStatus { status, .. } = &event
                    && status == "running" && let Some(link) = &mut lease
                {
                    link.history_running();
                }
                emit(ConnectionOutput::Event(event));
                if turn_ended && std::mem::take(&mut resync_at_turn_end) {
                    let (client, sid, results) = (client.clone(), sid.to_string(), results.clone());
                    std::thread::spawn(move || {
                        if let Some(event) = execute(&client, &sid, Request::GetHistory { id: 0 }) {
                            let _ = results.send(event);
                        }
                    });
                }
            }
            None if client.is_closed() => {
                crate::timing::event("stream closed", "link dropped");
                break LinkEnd::Lost;
            }
            None => {}
        }
        if busy && let Some(output) = lease.as_ref().and_then(|link| link.take_turn_start(sid)) {
            emit(output);
        }
    };
    // An ACK can already be in the SDK waiter's channel at EOF, or arrive
    // after a failed wake probe. Revoke the link first. Only an outstanding
    // waiter can still own a sender, and the SDK bounds that request. Settle
    // it on this background thread before emitting the disconnect phase.
    drop(persistent);
    *recall.lock().unwrap() = None;
    if end == LinkEnd::Lost && can_recall {
        let replies: Vec<_> = recalls.into_iter().collect();
        // A failed probe can win the race with a buffered injection. The
        // reader may also have just queued it before an exact not_queued.
        // Settle only this session's delivery receipts on the retiring link.
        while let Some(event) = stream.next_timeout(Duration::ZERO) {
            if matches!(&event, ApiEvent::SoftInterruptInjected { session_id, .. } if session_id == sid) {
                emit(ConnectionOutput::Event(event));
            }
        }
        for reply in replies { emit(reply); }
    }
    end
}

fn run_request(client: &JcodeClient, sid: &str, request: Request, results: &Sender<ApiEvent>) -> bool {
    let label = format!("request {}", request.name());
    let start = Instant::now();
    let reply = execute(client, sid, request);
    crate::timing::stage(&label, start.elapsed());
    let success = !matches!(reply, Some(ApiEvent::Error { .. }));
    if let Some(event) = reply {
        let _ = results.send(event);
    }
    success
}

/// Fetch the pinned todo board in the background. Older servers lack the
/// capability; their error reply is dropped rather than shown as a banner.
fn fetch_todo_state<T: Send + 'static>(client: &JcodeClient, sid: &str, out: &Sender<T>, wrap: fn(ApiEvent) -> T) {
    let (client, sid, out) = (client.clone(), sid.to_string(), out.clone());
    std::thread::spawn(move || {
        if let Ok(frame) = client.request(jcode_sdk::ApiRequest::GetTodoState { session_id: sid })
            && matches!(frame.event, ApiEvent::TodoState { .. })
        {
            let _ = out.send(wrap(frame.event));
        }
    });
}

/// Session statuses that mean a turn is in flight. The bridge reports
/// `processing` on attach replies and `running` on status events.
pub fn session_is_busy(status: &str) -> bool {
    matches!(status, "running" | "processing")
}

fn is_turn_content(event: &ApiEvent) -> bool {
    matches!(
        event,
        ApiEvent::TextDelta { .. }
            | ApiEvent::TextReplace { .. }
            | ApiEvent::ReasoningDelta { .. }
            | ApiEvent::ToolStart { .. }
            | ApiEvent::ToolInputDelta { .. }
            | ApiEvent::ToolCall { .. }
            | ApiEvent::ToolExec { .. }
            | ApiEvent::ToolDone { .. }
    )
}

fn snapshot_name(req: &jcode_sdk::ApiRequest) -> &'static str {
    use jcode_sdk::ApiRequest as A;
    match req {
        A::GetHistory { .. } => "history",
        A::ListModels { .. } => "models",
        A::ListSessions { .. } => "sessions",
        _ => "other",
    }
}

impl Request {
    fn user_input(&self) -> bool {
        matches!(self, Self::Message { .. } | Self::MessageWithImages { .. }
            | Self::SoftInterrupt { .. } | Self::SoftInterruptWithImages { .. })
    }

    fn interrupt_id(&self) -> Option<String> {
        match self {
            Self::SoftInterrupt { id, .. } | Self::SoftInterruptWithImages { id, .. } => Some(interrupt_client_id(*id)),
            _ => None,
        }
    }

    fn interactive(&self) -> bool {
        !matches!(self, Self::Ping { .. } | Self::ListSessions { .. } | Self::AccountUsage { .. } | Self::GetHistory { .. })
    }

    /// Stable label for timing logs. Never includes user content.
    pub fn name(&self) -> &'static str {
        match self {
            Request::Message { .. } | Request::MessageWithImages { .. } => "message",
            Request::Cancel { .. } => "cancel",
            Request::SoftInterrupt { .. } | Request::SoftInterruptWithImages { .. } => "soft_interrupt",
            Request::CancelSoftInterrupts { .. } => "cancel_soft_interrupts",
            Request::Ping { .. } => "ping",
            Request::GetHistory { .. } => "history",
            Request::SetModel { .. } => "set_model",
            Request::SetReasoningEffort { .. } => "set_reasoning_effort",
            Request::Compact { .. } => "compact",
            Request::RenameSession { .. } => "rename",
            Request::Clear { .. } => "clear",
            Request::ListSessions { .. } => "list_sessions",
            Request::AccountUsage { .. } => "account_usage",
        }
    }
}

/// Run one request. Returns an event for the reducer: the reply worth
/// showing, or an `Error` when the request failed.
fn execute(client: &JcodeClient, sid: &str, mut request: Request) -> Option<ApiEvent> {
    use jcode_sdk::ApiRequest as A;
    let s = || sid.to_string();
    // Core callers can bypass the picker. Reject invalid attachments before sending.
    let wire = match &mut request {
        Request::MessageWithImages { content, images, .. }
        | Request::SoftInterruptWithImages { content, images, .. } => {
            match crate::session::prepare_attachments(content, images) {
                Ok(media) => media,
                Err(message) => return Some(ApiEvent::Error {
                    code: jcode_sdk::api::ErrorCode::InvalidRequest,
                    message: message.into(),
                }),
            }
        }
        _ => Vec::new(),
    };
    // User-authored input must never vanish silently when the link drops.
    let user_input = request.user_input();
    let usage_request = matches!(request, Request::AccountUsage { .. });
    let result = match request {
        Request::Message { content, .. } | Request::MessageWithImages { content, .. } => {
            client.send_message(sid, &content, wire, None).map(|_| None)
        }
        Request::SoftInterruptWithImages { id, content, urgent, .. }
        | Request::SoftInterrupt { id, content, urgent } => client.request(A::SoftInterrupt {
            session_id: s(), content, images: wire, urgent, client_id: Some(interrupt_client_id(id)),
        }).and_then(|frame| match frame.event {
            // The convenience method discards the reply kind. Only a positive
            // ACK for this request can authorize a subsequent withdrawal.
            ApiEvent::Ok => Ok(None),
            ApiEvent::Error { code, message } => Err(jcode_sdk::Error::new(ErrorKind::Harness(code), message)),
            _ => Err(jcode_sdk::Error::new(ErrorKind::UnexpectedReply, "Unexpected reply to follow-up")),
        }),
        Request::Cancel { .. } => client.cancel(sid).map(|_| None),
        Request::CancelSoftInterrupts { .. } => client.cancel_soft_interrupts(sid).map(|_| None),
        Request::Ping { .. } => client.ping().map(|_| None),
        Request::GetHistory { .. } => client.request(A::GetHistory { session_id: s() }).map(|f| Some(f.event)),
        Request::SetModel { model, .. } => client
            .set_model(sid, &model)
            .and_then(|_| client.request(A::GetRuntimeInfo { session_id: s() }))
            .map(|f| Some(f.event)),
        Request::SetReasoningEffort { effort, .. } => client
            .set_reasoning_effort(sid, &effort)
            .and_then(|_| client.request(A::GetRuntimeInfo { session_id: s() }))
            .map(|f| Some(f.event)),
        Request::Compact { .. } => client
            .compact(sid)
            .map(|message| Some(ApiEvent::Compacted { session_id: s(), message })),
        Request::RenameSession { title, .. } => client.rename_session(sid, title).map(|_| None),
        Request::Clear { .. } => client.clear(sid).map(|_| None),
        Request::AccountUsage { .. } => client
            .request(A::RuntimeCommand {
                session_id: s(),
                command: jcode_sdk::RuntimeCommand::Usage,
                args: vec![],
            })
            .map(|f| Some(f.event)),
        Request::ListSessions { .. } => client
            .list_sessions_limited(SESSION_LIST_LIMIT)
            .map(|sessions| Some(ApiEvent::Sessions { sessions })),
    };
    if let Err(e) = &result {
        record_error(&e.kind);
    }
    match result {
        // An optional usage lookup must never replace the turn error (or trigger another lookup).
        Ok(Some(ApiEvent::Error { .. })) | Err(_) if usage_request => None,
        Ok(event) => event,
        Err(e) if e.kind == ErrorKind::Disconnected && !user_input => None,
        Err(e) if user_input => Some(ApiEvent::Error {
            code: jcode_sdk::api::ErrorCode::Internal,
            message: format!("Message may not have been sent ({}). Check the transcript after reconnecting and resend if missing.", e.message),
        }),
        Err(e) => Some(ApiEvent::Error { code: jcode_sdk::api::ErrorCode::Internal, message: e.message }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::api::{API_VERSION_MAJOR, ServerFrame};
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn startup_progress_is_stage_specific_and_cloud_only() {
        for (stage, expected) in [
            (StartupStage::Attach, "Reopening your Jcode session…"),
            (StartupStage::Create, "Creating your Jcode session…"),
            (StartupStage::Fork, "Forking your Jcode session…"),
            (StartupStage::ValidateRuntime, "Checking the Jcode serverless runtime…"),
        ] {
            let (tx, rx) = mpsc::channel();
            startup_progress(false, stage, &|output| tx.send(output).unwrap());
            assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
            startup_progress(true, stage, &|output| tx.send(output).unwrap());
            assert!(matches!(rx.try_recv().unwrap(),
                ConnectionOutput::Phase(ConnectionPhase::Provisioning { message }) if message == expected));
        }
    }

    #[test]
    fn execution_routing_and_idle_never_migrate_existing_sessions() {
        assert_eq!(Workspace::for_session("session_exec-otter_1234567890123_ab"), Workspace::Execution);
        for id in ["session_exec_1234567890123_ab", "session_fox_1234567890123_ab", "demo", "exec-test"] {
            assert_eq!(Workspace::for_session(id), Workspace::Persistent);
        }
        let past = Instant::now() - Duration::from_secs(2);
        assert_eq!(execution_boundary(None, false, EXECUTION_IDLE), None);
        assert_eq!(execution_boundary(Some(past), true, EXECUTION_IDLE), None);
        assert_eq!(execution_boundary(Some(past), false, Duration::ZERO), Some(LinkEnd::Renew));
        assert_eq!(execution_boundary(Some(past), false, EXECUTION_IDLE), Some(LinkEnd::Sleep));
    }

    #[test]
    fn execution_sleep_ignores_foreground_and_catalog_and_preserves_queued_input() {
        let (tx, rx) = mpsc::channel();
        let mut inbox = Inbox { rx, queued: vec![], stopped: false, woken: false };
        tx.send(Command::Wake).unwrap();
        tx.send(Command::Send(Request::ListSessions { id: 1 })).unwrap();
        tx.send(Command::Send(Request::Ping { id: 2 })).unwrap();
        tx.send(Command::Stop).unwrap();
        assert!(!inbox.wait_for_user());
        let message = Request::Message { id: 3, content: "first prompt".into() };
        tx.send(Command::Send(message.clone())).unwrap();
        assert!(inbox.wait_for_user());
        assert_eq!(inbox.queued, [message]);
        inbox.queued.clear();
        tx.send(Command::Resume).unwrap();
        assert!(inbox.wait_for_user());
        assert!(inbox.queued.is_empty());
    }

    #[test]
    fn error_diagnostics_use_only_kind_and_preserve_retry_policy() {
        let private = "private server address and user content";
        for kind in [ErrorKind::Timeout, ErrorKind::Transport, ErrorKind::Protocol, ErrorKind::Disconnected, ErrorKind::StartupTimeout] {
            let label = error_event(&kind);
            assert!(label.starts_with("connection error "));
            assert!(!label.contains(private));
            assert!(matches!(classify(jcode_sdk::Error::new(kind, private)), Failure::Retry(message) if message == private));
        }
        for kind in [ErrorKind::CloudAuth, ErrorKind::CloudNotEntitled, ErrorKind::HostKeyMismatch,
            ErrorKind::StartupFailed, ErrorKind::LaunchFailed, ErrorKind::JcodeNotFound] {
            assert!(matches!(classify(jcode_sdk::Error::new(kind, private)), Failure::Fatal(message) if message == private));
        }
        assert!(matches!(classify(jcode_sdk::Error::new(ErrorKind::Cancelled, private)), Failure::Stopped));
        assert_eq!(error_event(&ErrorKind::Timeout), "connection error timeout");
        for code in [jcode_sdk::api::ErrorCode::Internal, jcode_sdk::api::ErrorCode::UnknownSession] {
            assert_eq!(error_event(&ErrorKind::Harness(code)), "connection error harness");
        }
    }

    struct Tcp(TcpStream);
    impl Transport for Tcp {
        fn split(self: Box<Self>) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
            let r = self.0.try_clone().map_err(|e| jcode_sdk::Error::new(ErrorKind::Transport, e.to_string()))?;
            Ok((Box::new(BufReader::new(r)), Box::new(self.0)))
        }
    }

    fn reply(w: &mut TcpStream, to: Option<u64>, event: Value) {
        let mut v = event;
        v["v"] = json!(API_VERSION_MAJOR);
        if let Some(id) = to {
            v["reply_to"] = json!(id);
        }
        // Round-trip through the real frame type so the fake stays honest.
        let frame: ServerFrame = serde_json::from_value(v).unwrap();
        writeln!(w, "{}", serde_json::to_string(&frame).unwrap()).unwrap();
    }

    #[test]
    fn window_history_peeks_without_attaching_or_crossing_catalogs() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let shutdown = stream.try_clone().unwrap();
        let (started, pending) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(timeout)).unwrap();
            let mut reads = 0;
            for line in BufReader::new(socket.try_clone().unwrap()).lines().map_while(Result::ok) {
                let req: Value = serde_json::from_str(&line).unwrap();
                let event = match req["req"].as_str().unwrap() {
                    "hello" => json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"}),
                    "attach_session" if reads == 0 && req["session_id"] == "owner" =>
                        json!({"ev":"attached","session":{"session_id":"owner","status":"idle"}}),
                    "peek_session" => {
                        assert_eq!(req["session_id"], "window");
                        assert_eq!(req["limit"], 24);
                        reads += 1;
                        if reads == 4 {
                            started.send(()).unwrap();
                            resume.recv_timeout(timeout).unwrap();
                        }
                        if reads == 3 {
                            json!({"ev":"error","code":"unknown_session","message":"missing"})
                        } else {
                            let id = if reads == 2 { "other" } else { "window" };
                            json!({"ev":"history","session_id":id,"messages":[{"role":"assistant","content":"actual tail"}]})
                        }
                    }
                    other => panic!("unexpected window request: {other}"),
                };
                reply(&mut socket, req["id"].as_u64(), event);
            }
            assert_eq!(reads, 4);
        });
        let client = JcodeClient::connect_with(Box::new(Tcp(stream)), ConnectOptions {
            ensure_runtime: false, request_timeout: Some(timeout), ..Default::default()
        }).unwrap();
        client.attach_session("owner").unwrap();
        let events = client.events(None);
        let account: crate::Account = serde_json::from_value(json!({"api_base":"https://fixture.invalid","api_key":"fixture"})).unwrap();
        let endpoint = Endpoint::Cloud(account.clone());
        let execution = "session_exec-otter_1234567890123_ab";
        let rows: Vec<jcode_sdk::SessionInfo> = serde_json::from_value(json!([
            {"session_id":"owner","status":"idle"}, {"session_id":"window","status":"idle"},
            {"session_id":"archived","status":"idle","archived":true}, {"session_id":execution,"status":"idle"}
        ])).unwrap();
        let catalog = |output, fresh| WindowSource::live(&endpoint, &client, "owner", &output, fresh);
        assert!(catalog(ConnectionOutput::CachedSessions(rows.clone()), true).is_none());
        assert!(catalog(ConnectionOutput::StartupSessions(rows.clone()), false).is_none());
        let source = catalog(ConnectionOutput::StartupSessions(rows), true).unwrap();
        let (commands, queued) = mpsc::channel();
        let conn = Connection { commands, next_id: Default::default(), windows: Arc::new(Mutex::new(Some(Arc::new(source)))), recall: Default::default(), composer: Default::default() };
        for id in ["owner", "absent", "archived", execution] {
            assert!(conn.window_history(&account, "owner", id).is_none());
        }
        let mut other = account.clone();
        other.api_key.push('x');
        assert!(conn.window_history(&other, "owner", "window").is_none());
        let ticket = conn.window_history(&account, "owner", "window").unwrap();
        assert!(ticket.current(&conn, "owner"));
        assert!(!ticket.current(&conn, "replaced"));
        assert!(matches!(ticket.read(), Some(ApiEvent::History { messages, .. }) if messages[0].content == "actual tail"));
        assert!(ticket.read().is_none(), "wrong id");
        assert!(ticket.read().is_none(), "failed peek");
        let late = conn.window_history(&account, "owner", "window").unwrap();
        let in_flight = std::thread::spawn(move || late.read());
        pending.recv_timeout(timeout).unwrap();
        *conn.windows.lock().unwrap() = None;
        release.send(()).unwrap();
        assert!(in_flight.join().unwrap().is_none());
        assert!(!ticket.current(&conn, "owner") && ticket.read().is_none());
        assert!(events.next_timeout(Duration::ZERO).is_none());
        assert!(matches!(queued.try_recv(), Err(TryRecvError::Empty)));
        shutdown.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn video_and_photo_reach_direct_and_queued_sdk_requests_unchanged() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
            for expected in ["hello", "send_message", "soft_interrupt"] {
                let req: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                assert_eq!(req["req"], expected);
                if expected == "hello" {
                    reply(
                        &mut socket,
                        req["id"].as_u64(),
                        json!({"ev":"hello_ok", "version":API_VERSION_MAJOR, "server":"fixture"}),
                    );
                    continue;
                }
                assert_eq!(req["session_id"], "chat");
                let content = req["content"].as_str().unwrap();
                assert!(content.starts_with(if expected == "send_message" { "watch" } else { "compare" }));
                assert!(content.contains(r#"{"name":"source.rs","text":"fn main() {}"}"#));
                assert_eq!(
                    req["images"],
                    json!([
                        ["video/mp4", "AAAAGGZ0eXBpc29tAAAAAGlzb21tcDQy"],
                        ["image/png", "AQID"]
                    ])
                );
                if expected == "soft_interrupt" {
                    assert_eq!(req["client_id"], interrupt_client_id(2));
                    reply(
                        &mut socket,
                        req["id"].as_u64(),
                        json!({"ev":"ok"}),
                    );
                }
            }
        });
        let client = JcodeClient::connect_with(
            Box::new(Tcp(stream)),
            ConnectOptions {
                ensure_runtime: false,
                ..Default::default()
            },
        )
        .unwrap();
        let images = vec![
            SessionImage::new("video/mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec()),
            SessionImage::file("source.rs", b"fn main() {}".to_vec()),
            SessionImage::new("image/png", vec![1, 2, 3]),
        ];
        assert!(matches!(
            execute(
                &client,
                "chat",
                Request::MessageWithImages {
                    id: 0,
                    content: "must not send".into(),
                    images: vec![SessionImage::new("video/mp4", vec![0])],
                }
            ),
            Some(ApiEvent::Error {
                code: jcode_sdk::api::ErrorCode::InvalidRequest,
                ..
            })
        ));
        assert!(
            execute(
                &client,
                "chat",
                Request::MessageWithImages {
                    id: 1,
                    content: "watch".into(),
                    images: images.clone(),
                }
            )
            .is_none()
        );
        assert!(
            execute(
                &client,
                "chat",
                Request::SoftInterruptWithImages {
                    id: 2,
                    content: "compare".into(),
                    images,
                    urgent: false,
                }
            )
            .is_none()
        );
        server.join().unwrap();
    }

    #[test]
    fn persistent_video_orders_inputs_but_not_cancel_and_never_replays_on_timeout_or_close() {
        // Give the real SDK a short deadline and make its last handle close
        // the socket. EOF then fences all writes, even from a retiring worker.
        struct Link(TcpStream);
        impl Transport for Link {
            fn split(self: Box<Self>) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
                Box::new(Tcp(self.0)).split()
            }
            fn shutdown_handle(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
                let socket = self.0.try_clone().unwrap();
                Some(Arc::new(move || { let _ = socket.shutdown(std::net::Shutdown::Both); }))
            }
        }
        const ACK_WAIT: Duration = Duration::from_secs(1);
        const WAIT: Duration = Duration::from_secs(5);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (commands, rx) = mpsc::channel();
        let (output, events) = mpsc::channel();
        let conn = Connection { commands, next_id: Default::default(), windows: Default::default(),
            recall: Default::default(), composer: Default::default() };
        let recall = conn.recall.clone();
        let pump = std::thread::spawn(move || {
            let client = JcodeClient::connect_with(Box::new(Link(TcpStream::connect(addr).unwrap())), ConnectOptions {
                ensure_runtime: false, request_timeout: Some(ACK_WAIT), ..Default::default()
            }).unwrap();
            let inbox = Mutex::new(Inbox { rx, queued: vec![], stopped: false, woken: false });
            session_loop(&client, "s", false, &client.events(Some("s")), &inbox, &|o| output.send(o).unwrap(),
                Instant::now(), false, mpsc::channel().1, None, &recall, &Default::default(),
                Some(|_| panic!("persistent clips must not use the direct decoder")))
        });
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
        let mut next = |want: &str| {
            let req: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
            assert_eq!(req["req"], want);
            if want != "hello" { assert_eq!(req["session_id"], "s"); }
            req
        };
        reply(&mut socket, next("hello")["id"].as_u64(), json!({"ev":"hello_ok","version":API_VERSION_MAJOR,
            "server":"fixture","capabilities":["soft_interrupt_ids"]}));
        let clip = SessionImage::new("video/mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec());
        conn.send(|id| Request::MessageWithImages { id, content: "begin".into(), images: vec![clip.clone()] });
        let start = Instant::now();
        let video = conn.send(|id| Request::SoftInterruptWithImages {
            id, content: "video".into(), images: vec![clip.clone()], urgent: false,
        });
        // A persistent turn is a notification. Don't wait for MessageAccepted.
        assert_eq!(next("send_message")["images"], json!([clip.wire()]));
        let held = next("soft_interrupt");
        assert_eq!(held["client_id"], interrupt_client_id(video));
        assert_eq!(held["images"], json!([clip.wire()]));
        let text = conn.send(|id| Request::SoftInterrupt { id, content: "after".into(), urgent: false });
        conn.send(|id| Request::Cancel { id });
        reply(&mut socket, next("cancel")["id"].as_u64(), json!({"ev":"ok"}));
        let after = next("soft_interrupt");
        assert!(start.elapsed() >= ACK_WAIT, "user input overtook an outstanding SDK request");
        assert_eq!(after["client_id"], interrupt_client_id(text));
        // Only the second receipt is timely. A late OK cannot authorize recall.
        reply(&mut socket, held["id"].as_u64(), json!({"ev":"ok"}));
        reply(&mut socket, after["id"].as_u64(), json!({"ev":"ok"}));
        let mut uncertain = false;
        while !uncertain || !conn.recall_ready("s", &interrupt_client_id(text)) {
            if let ConnectionOutput::Event(ApiEvent::Error { message, .. }) = events.recv_timeout(WAIT).unwrap() {
                assert!(message.contains("Message may not have been sent"));
                assert!(!uncertain);
                uncertain = true;
            }
        }
        assert!(!conn.recall_ready("s", &interrupt_client_id(video)));

        // Closing the tab must revoke the queue before the last ACK arrives.
        conn.send(|id| Request::SoftInterrupt { id, content: "hold".into(), urgent: false });
        let last = next("soft_interrupt");
        conn.send(|id| Request::Message { id, content: "must not escape".into() });
        conn.send(|id| Request::Cancel { id });
        reply(&mut socket, next("cancel")["id"].as_u64(), json!({"ev":"ok"}));
        conn.stop();
        assert_eq!(pump.join().unwrap(), LinkEnd::Stopped);
        reply(&mut socket, last["id"].as_u64(), json!({"ev":"ok"}));
        assert!(lines.next().is_none(), "queued write outlived its tab");
    }

    #[test]
    fn recall_uses_only_the_bound_sdk_id_and_never_errors_the_turn() {
        for (caps, enabled) in [(vec![], false), (vec!["mobile.cloud.v1", "soft_interrupt_ids"], false),
            (vec!["soft_interrupt_ids"], true)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (sent, received) = mpsc::channel();
            let (release, blocked) = mpsc::channel();
            let timeout = Duration::from_secs(5);
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(timeout)).unwrap();
                let mut target = Value::Null;
                let mut attempts = 0;
                for line in BufReader::new(socket.try_clone().unwrap()).lines().map_while(Result::ok) {
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let event = match req["req"].as_str().unwrap() {
                        "hello" => json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake","capabilities":caps}),
                        "attach_session" => json!({"ev":"attached","session":{"session_id":"s","status":"processing"}}),
                        "soft_interrupt" => {
                            target = req["client_id"].clone();
                            if enabled {
                                sent.send((target.clone(), socket.try_clone().unwrap())).unwrap();
                                blocked.recv_timeout(timeout).unwrap();
                            }
                            json!({"ev":"ok"})
                        }
                        "cancel_soft_interrupts" => {
                            assert!(enabled && target.is_string());
                            assert_eq!(req["session_id"], "s");
                            assert_eq!(req["client_ids"], json!([target]));
                            attempts += 1;
                            match attempts {
                                1 => json!({"ev":"error","code":"invalid_request","message":"refused"}),
                                2 => json!({"ev":"soft_interrupts_cancelled","cancelled":[],"not_queued":[target]}),
                                3 => json!({"ev":"soft_interrupts_cancelled","cancelled":["wrong"],"not_queued":[]}),
                                4 => json!({"ev":"soft_interrupts_cancelled","cancelled":[target,target],"not_queued":[]}),
                                5 => json!({"ev":"soft_interrupts_cancelled","cancelled":[target],"not_queued":[target]}),
                                6 => json!({"ev":"soft_interrupts_cancelled","cancelled":[target],"not_queued":[]}),
                                _ => panic!("unexpected retry"),
                            }
                        }
                        "cancel" => panic!("must not cancel the turn"),
                        _ => continue,
                    };
                    reply(&mut socket, req["id"].as_u64(), event);
                    if enabled && attempts == 6 {
                        socket.shutdown(std::net::Shutdown::Write).unwrap();
                        break;
                    }
                    if !enabled && req["req"] == "soft_interrupt" {
                        sent.send((target.clone(), socket.try_clone().unwrap())).unwrap();
                    }
                }
                assert_eq!(attempts, if enabled { 6 } else { 0 });
            });
            let config = Config::custom(Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())))));
            let (conn, rx) = Connection::start_with_channel(config, Some("s".into()));
            let mut state = crate::SessionState::default();
            while state.session_id.is_none() { state.apply(rx.recv_timeout(timeout).unwrap()); }
            state.apply_intent(crate::LocalIntent::UserQueuedInterrupt("again".into()));
            let mut entry = state.transcript[0].id;
            assert!(!state.can_recall_interrupt(entry));
            let id = conn.send(|id| Request::SoftInterrupt { id, content: "again".into(), urgent: false });
            state.bind_queued_interrupt(id);
            let (target, socket) = received.recv_timeout(timeout).unwrap();
            assert_eq!(target, interrupt_client_id(id));
            assert_eq!(state.can_recall_interrupt(entry), enabled);
            if enabled {
                assert!(!state.request_recall(entry, &conn));
                assert!(!state.recalling_interrupt(entry) && state.has_pending_interrupts());
                assert_eq!(state.notices.len(), 1);
                release.send(()).unwrap();
                let deadline = Instant::now() + timeout;
                while !state.can_recall_now(entry, &conn) {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(2));
                }
                assert!(conn.recall_interrupt("other", target.as_str().unwrap()).is_none());
                assert!(conn.recall_interrupt("s", "unbound").is_none());
                for attempt in 1..=6 {
                    assert!(state.request_recall(entry, &conn));
                    assert!(!state.request_recall(entry, &conn));
                    while state.recalling_interrupt(entry) { state.apply(rx.recv_timeout(timeout).unwrap()); }
                    assert!(state.is_processing && state.error_banner.is_none() && state.alerts.is_empty());
                    assert_eq!(state.has_recalled_prompt(), attempt == 6);
                    assert_eq!(state.notices.len(), 1 + attempt.min(5));
                    if attempt == 2 {
                        assert!(!state.can_recall_now(entry, &conn));
                        assert_eq!(state.pending_interrupts, ["again"]);
                        // An exact not_queued disables only that item. Exercise
                        // malformed receipts, then ACK followed by EOF on a new ID.
                        state.apply_intent(crate::LocalIntent::UserQueuedInterrupt("again".into()));
                        let next = conn.send(|id| Request::SoftInterrupt { id, content: "again".into(), urgent: false });
                        state.bind_queued_interrupt(next);
                        entry = state.transcript.last().unwrap().id;
                        assert_eq!(received.recv_timeout(timeout).unwrap().0, interrupt_client_id(next));
                        release.send(()).unwrap();
                        while !state.can_recall_now(entry, &conn) {
                            state.apply(rx.recv_timeout(timeout).unwrap());
                        }
                    }
                }
                assert_eq!(state.take_recalled_prompt(), Some(("again".into(), vec![])));
                assert_eq!(state.pending_interrupts, ["again"]);
                assert!(conn.recall_interrupt("s", target.as_str().unwrap()).is_none());
            } else {
                assert!(!state.request_recall(entry, &conn));
                assert!(conn.recall_interrupt("s", target.as_str().unwrap()).is_none());
            }
            conn.stop();
            assert!(conn.recall_interrupt("s", target.as_str().unwrap()).is_none());
            let _ = socket.shutdown(std::net::Shutdown::Both);
            server.join().unwrap();
        }
    }

    #[test]
    fn offline_phone_waits_for_the_path_instead_of_exhausting_retries() {
        let dials = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = dials.clone();
        let mut config = Config::custom(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(jcode_sdk::Error::new(jcode_sdk::ErrorKind::Transport, "offline"))
        }));
        config.max_reconnect_attempts = Some(1);
        config.base_backoff = Duration::from_millis(1);
        let offline = Arc::new(AtomicBool::new(true));
        config.phone_offline = offline.clone();
        let (conn, rx) = Connection::start_with_channel(config, None);
        let deadline = Instant::now() + Duration::from_millis(300);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if let Ok(ConnectionOutput::Phase(ConnectionPhase::Failed { reason })) = rx.recv_timeout(left) {
                panic!("failed while offline: {reason}");
            }
        }
        assert_eq!(dials.load(Ordering::SeqCst), 1, "no dials while the path is down");
        offline.store(false, Ordering::Relaxed);
        conn.wake();
        let failed = loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                ConnectionOutput::Phase(ConnectionPhase::Failed { .. }) => break true,
                _ => {}
            }
        };
        assert!(failed);
        assert!(dials.load(Ordering::SeqCst) >= 2, "redials once the path returns");
        conn.stop();
    }

    #[test]
    fn failed_probe_settles_exact_withdrawal_or_injection_but_never_guesses_from_eof() {
        let timeout = Duration::from_secs(5);
        for outcome in ["bad-ack", "bare-eof", "cancelled", "injected"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let mut config = Config::custom(Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())))));
            config.max_reconnect_attempts = Some(0);
            let (conn, rx) = Connection::start_with_channel(config, Some("s".into()));
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(timeout)).unwrap();
            let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
            let mut next = |want: &str| loop {
                let request: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                match request["req"].as_str().unwrap() {
                    "get_history" | "list_sessions" | "list_models" | "get_todo_state" => continue,
                    actual => assert_eq!(actual, want),
                }
                break request;
            };
            reply(&mut socket, next("hello")["id"].as_u64(), json!({"ev":"hello_ok","version":API_VERSION_MAJOR,
                "server":"fixture","capabilities":["soft_interrupt_ids"]}));
            reply(&mut socket, next("attach_session")["id"].as_u64(),
                json!({"ev":"attached","session":{"session_id":"s","status":"processing"}}));
            let mut state = crate::SessionState::default();
            while state.session_id.is_none() { state.apply(rx.recv_timeout(timeout).unwrap()); }
            state.apply_intent(crate::LocalIntent::UserQueuedInterrupt("keep".into()));
            let entry = state.transcript[0].id;
            let id = conn.send(|id| Request::SoftInterrupt { id, content: "keep".into(), urgent: false });
            state.bind_queued_interrupt(id);
            let send = next("soft_interrupt");
            let client_id = interrupt_client_id(id);
            assert_eq!(send["client_id"], client_id);
            if outcome == "bad-ack" {
                reply(&mut socket, send["id"].as_u64(), json!({"ev":"message_accepted","session_id":"s"}));
                while state.error_banner.is_none() { state.apply(rx.recv_timeout(timeout).unwrap()); }
                assert!(!state.can_recall_now(entry, &conn));
                conn.stop();
                continue;
            }
            reply(&mut socket, send["id"].as_u64(), json!({"ev":"ok"}));
            // A failed turn does not necessarily empty the server queue.
            reply(&mut socket, None, json!({"ev":"turn_stopped","session_id":"s","reason":"failure","message":"failed"}));
            reply(&mut socket, None, json!({"ev":"error","code":"internal","message":"failed"}));
            reply(&mut socket, None, json!({"ev":"turn_done","session_id":"s","pending_soft_interrupts":1}));
            let mut done = false;
            while !done || !state.can_recall_now(entry, &conn) {
                let output = rx.recv_timeout(timeout).unwrap();
                done |= matches!(output, ConnectionOutput::Event(ApiEvent::TurnDone { .. }));
                state.apply(output);
            }
            assert!(state.request_recall(entry, &conn));
            let cancel = next("cancel_soft_interrupts");
            assert_eq!(cancel["client_ids"], json!([client_id]));
            if outcome != "bare-eof" {
                conn.wake();
                reply(&mut socket, next("ping")["id"].as_u64(), json!({"ev":"error","code":"internal","message":"probe"}));
                // Do not answer the recall until the failed wake probe has
                // actually revoked the link. A blind time delay races the reader.
                let deadline = Instant::now() + timeout;
                while conn.recall.lock().unwrap().is_some() {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(2));
                }
                let result = if outcome == "injected" {
                    reply(&mut socket, None, json!({"ev":"soft_interrupt_injected","session_id":"s",
                        "client_ids":[client_id],"point":"remote","display_role":"user"}));
                    json!({"ev":"soft_interrupts_cancelled","cancelled":[],"not_queued":[client_id]})
                } else {
                    json!({"ev":"soft_interrupts_cancelled","cancelled":[client_id],"not_queued":[]})
                };
                reply(&mut socket, cancel["id"].as_u64(), result);
            }
            socket.shutdown(std::net::Shutdown::Write).unwrap();
            while !matches!(state.phase, ConnectionPhase::Failed { .. }) {
                state.apply(rx.recv_timeout(timeout).unwrap());
            }
            assert!(!state.recall_in_flight());
            assert_eq!(state.has_recalled_prompt(), outcome == "cancelled");
            assert_eq!(state.has_pending_interrupts(), outcome == "bare-eof");
            assert_eq!(state.transcript.iter().any(|e| e.id == entry && e.is_prompt()), outcome == "injected");
            conn.stop();
        }
    }

    #[test]
    fn startup_catalog_selects_before_create_and_follows_attached() {
        for existing in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (shutdown, socket) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                shutdown.send(s.try_clone().unwrap()).unwrap();
                let mut w = s.try_clone().unwrap();
                let mut listed = false;
                for line in BufReader::new(s).lines().map_while(Result::ok) {
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let id = req["id"].as_u64();
                    match req["req"].as_str().unwrap() {
                        "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                        "list_sessions" => {
                            assert!(!listed && req["limit"].is_null());
                            listed = true;
                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
                            let rows = if existing { json!([{ "session_id":"recent", "status":"idle", "updated_at_ms": now }]) } else { json!([]) };
                            reply(&mut w, id, json!({"ev":"sessions","sessions":rows}));
                        }
                        action @ ("attach_session" | "create_session") => {
                            assert!(listed);
                            assert_eq!(action, if existing { "attach_session" } else { "create_session" });
                            if existing { assert_eq!(req["session_id"], "recent"); }
                            reply(&mut w, id, json!({"ev":"attached","session":{"session_id": if existing { "recent" } else { "fresh" },"status":"idle"}}));
                        }
                        _ => {}
                    }
                }
            });
            let mut config = Config::custom(Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())))));
            config.restore_recent_on_startup = true;
            let (conn, rx) = Connection::start_with_channel(config, None);
            let mut attached = false;
            loop {
                let output = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                attached |= matches!(output, ConnectionOutput::Event(ApiEvent::Attached { .. }));
                if let Some(rows) = output.live_sessions() {
                    assert!(attached);
                    assert_eq!(rows.len(), usize::from(existing));
                    break;
                }
            }
            conn.stop();
            socket.recv().unwrap().shutdown(std::net::Shutdown::Both).unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn attach_preserves_resume_errors_and_creates_only_for_fresh_sessions() {
        for error in [Some("unknown_session"), Some("internal"), None] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (record, requests) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                let mut w = s.try_clone().unwrap();
                for line in BufReader::new(s).lines() {
                    let Ok(line) = line else { break };
                    let req: Value = serde_json::from_str(&line).unwrap();
                    record.send(req.clone()).unwrap();
                    let id = req["id"].as_u64();
                    match req["req"].as_str().unwrap() {
                        "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                        "attach_session" => {
                            assert_eq!(req["session_id"], "missing-on-this-host");
                            reply(&mut w, id, json!({"ev":"error","code":error.unwrap(),"message":"Cannot resume on this host"}));
                        }
                        "create_session" => {
                            assert_eq!(req["working_dir"], "/fresh");
                            reply(&mut w, id, json!({"ev":"attached","session":{"session_id":"fresh","status":"idle"}}));
                        }
                        other => panic!("Unexpected request: {other}"),
                    }
                }
            });
            let stream = TcpStream::connect(addr).unwrap();
            let shutdown = stream.try_clone().unwrap();
            let client = JcodeClient::connect_with(Box::new(Tcp(stream)), ConnectOptions {
                ensure_runtime: false,
                ..Default::default()
            }).unwrap();
            let result = attach(&client, error.map(|_| "missing-on-this-host"), Some("/fresh".into()));
            if let Some(code) = error {
                let failure = result.unwrap_err();
                let expected = if code == "unknown_session" {
                    jcode_sdk::api::ErrorCode::UnknownSession
                } else {
                    jcode_sdk::api::ErrorCode::Internal
                };
                assert_eq!(failure.kind, ErrorKind::Harness(expected));
                assert_eq!(failure.message, "Cannot resume on this host");
            } else {
                assert_eq!(result.unwrap().session_id, "fresh");
            }
            shutdown.shutdown(std::net::Shutdown::Both).unwrap();
            server.join().unwrap();
            let requests: Vec<_> = requests.try_iter().collect();
            assert_eq!(requests.iter().filter(|r| r["req"] == "create_session").count(), usize::from(error.is_none()));
            assert_eq!(requests.iter().filter(|r| r["req"] == "attach_session").count(), usize::from(error.is_some()));
        }
    }

    #[test]
    fn forks_source_into_distinct_session_and_does_not_replay_failed_forks() {
        for fail in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (record, requests) = mpsc::channel();
            let (shutdown, socket) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                shutdown.send(s.try_clone().unwrap()).unwrap();
                let mut w = s.try_clone().unwrap();
                for line in BufReader::new(s).lines() {
                    let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    record.send(req.clone()).unwrap();
                    let id = req["id"].as_u64();
                    match req["req"].as_str().unwrap() {
                        "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                        "attach_session" => reply(&mut w, id, json!({"ev":"attached","session":{"session_id":req["session_id"],"status":"idle"}})),
                        "fork_session" if fail => reply(&mut w, id, json!({"ev":"error","code":"internal","message":"Cannot fork"})),
                        "fork_session" => {
                            assert_eq!(req["session_id"], "source");
                            reply(&mut w, id, json!({"ev":"session_forked","session":{"session_id":"fork","status":"idle"}}));
                        }
                        "get_history" => {
                            assert_eq!(req["session_id"], "fork");
                            reply(&mut w, id, json!({"ev":"history","session_id":"fork","messages":[{"role":"assistant","content":"Inherited conversation"}]}));
                        }
                        "create_session" => panic!("Fork must not create a blank session"),
                        _ => reply(&mut w, id, json!({"ev":"error","code":"unknown_request","message":"no"})),
                    }
                }
            });
            let factory: TransportFactory = Arc::new(move || {
                Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())) as Box<dyn Transport>)
            });
            let mut config = Config::custom(factory);
            config.fork_from = Some("source".into());
            config.base_backoff = Duration::from_millis(1);
            let (connection, output) = Connection::start_with_channel(config, None);
            loop {
                let event = output.recv_timeout(Duration::from_secs(5)).unwrap();
                match event {
                    ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                        assert!(fail && reason.contains("Could not fork session"));
                        break;
                    }
                    ConnectionOutput::Event(ApiEvent::History { session_id, .. }) => {
                        assert!(!fail);
                        assert_eq!(session_id, "fork");
                        break;
                    }
                    _ => {}
                }
            }
            connection.stop();
            socket.recv_timeout(Duration::from_secs(5)).unwrap()
                .shutdown(std::net::Shutdown::Both).unwrap();
            server.join().unwrap();
            let requests: Vec<_> = requests.try_iter().collect();
            assert_eq!(requests.iter().filter(|r| r["req"] == "fork_session").count(), 1);
            let attached: Vec<_> = requests.iter().filter(|r| r["req"] == "attach_session")
                .map(|r| r["session_id"].as_str().unwrap()).collect();
            assert_eq!(attached, if fail { vec!["source"] } else { vec!["source", "fork"] });
        }
    }

    /// A suspended socket looks open but never answers. Foregrounding must
    /// detect that with a probe and reconnect instead of waiting on keepalives.
    #[test]
    fn wake_reconnects_a_silently_dead_link() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut held = vec![];
            for (n, s) in listener.incoming().enumerate() {
                let s = s.unwrap();
                held.push(s.try_clone().unwrap());
                std::thread::spawn(move || {
                    let mut w = s.try_clone().unwrap();
                    for line in BufReader::new(s).lines() {
                        let Ok(line) = line else { return };
                        let req: Value = serde_json::from_str(&line).unwrap();
                        let id = req["id"].as_u64();
                        match req["req"].as_str().unwrap() {
                            "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                            "create_session" | "attach_session" => reply(&mut w, id, json!({"ev":"attached","session":{"session_id":"s1","status":"idle"}})),
                            // The first link goes dark: requests are swallowed.
                            "ping" if n == 0 => {}
                            "ping" => reply(&mut w, id, json!({"ev":"ack"})),
                            _ => {}
                        }
                    }
                });
            }
        });
        let factory: TransportFactory =
            Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())) as Box<dyn Transport>));
        let mut cfg = Config::custom(factory);
        cfg.base_backoff = Duration::from_millis(1);
        let (conn, rx) = Connection::start_with_channel(cfg, None);
        let wait_for = |want: fn(&ConnectionOutput) -> bool, secs| {
            let until = std::time::Instant::now() + Duration::from_secs(secs);
            while let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
                if let Ok(o) = rx.recv_timeout(left) && want(&o) {
                    return true;
                }
            }
            false
        };
        assert!(wait_for(|o| matches!(o, ConnectionOutput::Phase(ConnectionPhase::Connected)), 5));
        conn.wake();
        assert!(wait_for(|o| matches!(o, ConnectionOutput::Phase(ConnectionPhase::Reconnecting { .. })), 8));
        assert!(wait_for(|o| matches!(o, ConnectionOutput::Phase(ConnectionPhase::Connected)), 5));
        conn.stop();
    }

    #[test]
    fn attach_pushes_arriving_before_attached_are_preserved() {
        for (resume, fork_from) in [(None, None), (Some("s1".to_string()), None), (None, Some("source".to_string()))] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let (release, history_applied) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                let mut w = s.try_clone().unwrap();
                for line in BufReader::new(s).lines() {
                    let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    let id = req["id"].as_u64();
                    match req["req"].as_str().unwrap() {
                        "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                        "attach_session" if req["session_id"] == "source" => {
                            reply(&mut w, id, json!({"ev":"attached","session":{"session_id":"source","status":"idle"}}));
                        }
                        "fork_session" => reply(&mut w, id, json!({"ev":"session_forked","session":{"session_id":"s1","status":"idle"}})),
                        "create_session" | "attach_session" => {
                            // The reader must consume these before it can
                            // release the thread waiting for Attached. This
                            // makes the old subscribe-after-attach race fail
                            // deterministically, without a latency threshold.
                            reply(&mut w, None, json!({"ev":"runtime_info","session_id":"s1","model":"pushed-model","routes":[]}));
                            reply(&mut w, None, json!({"ev":"history","session_id":"s1","messages":[{"role":"assistant","content":"pushed transcript"}]}));
                            reply(&mut w, id, json!({"ev":"attached","session":{"session_id":"s1","status":"idle"}}));
                        }
                        "get_history" => {
                            // A fresh request cannot rescue the test. The UI
                            // must see the buffered attach pushes first.
                            let _ = history_applied.recv_timeout(Duration::from_secs(5));
                            break;
                        }
                        _ => reply(&mut w, id, json!({"ev":"error","code":"unknown_request","message":"no"})),
                    }
                }
            });
            let factory: TransportFactory = Arc::new(move || {
                Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())) as Box<dyn Transport>)
            });
            let mut config = Config::custom(factory);
            config.fork_from = fork_from;
            let (conn, rx) = Connection::start_with_channel(config, resume);
            let mut runtime_seen = false;
            let mut history_seen = false;
            while let Ok(output) = rx.recv_timeout(Duration::from_secs(2)) {
                match output {
                    ConnectionOutput::Event(ApiEvent::RuntimeInfo { .. }) => runtime_seen = true,
                    ConnectionOutput::Event(ApiEvent::History { messages, .. }) => {
                        assert_eq!(messages[0].content, "pushed transcript");
                        history_seen = true;
                        break;
                    }
                    _ => {}
                }
            }
            conn.stop();
            let _ = release.send(());
            server.join().unwrap();
            assert!(runtime_seen, "attach-pushed runtime metadata was discarded");
            assert!(history_seen, "attach-pushed history must not wait for the gated fresh request");
        }
    }

    /// Fake harness: hello, create_session, snapshot, then one streamed turn.
    #[test]
    fn creates_session_keeps_history_after_metadata_and_streams_turn() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (release_history, metadata_applied) = mpsc::channel();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            let session = json!({"session_id":"s1","status":"idle","title":"Demo"});
            for line in BufReader::new(s).lines() {
                let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let id = req["id"].as_u64();
                match req["req"].as_str().unwrap() {
                    "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                    "create_session" => {
                        assert_eq!(req["working_dir"], "/w");
                        reply(&mut w, id, json!({"ev":"attached","session":session}))
                    }
                    "get_history" => {
                        // An SDK reply whose waiter timed out falls through to
                        // the unfiltered stream installed before create.
                        reply(&mut w, Some(99999), json!({"ev":"history","session_id":"other","messages":[{"role":"user","content":"wrong window"}]}));
                        reply(&mut w, None, json!({"ev":"runtime_info","session_id":"s1","model":"test-model","routes":[]}));
                        reply(&mut w, None, json!({"ev":"session_status","session_id":"s1","status":"idle"}));
                        // Wait until both events have actually traversed the
                        // session loop, not merely been written to the socket.
                        metadata_applied.recv_timeout(Duration::from_secs(5)).unwrap();
                        reply(&mut w, id, json!({"ev":"history","session_id":"s1","messages":[{"role":"assistant","content":"earlier"}]}));
                    }
                    "send_message" => {
                        assert_eq!(req["content"], "hi");
                        for e in [
                            json!({"ev":"message_accepted","session_id":"s1"}),
                            json!({"ev":"text_delta","session_id":"s1","text":"yo"}),
                            json!({"ev":"turn_done","session_id":"s1"}),
                        ] {
                            reply(&mut w, None, e);
                        }
                    }
                    _ => reply(&mut w, id, json!({"ev":"error","code":"unknown_request","message":"no"})),
                }
            }
        });
        let factory: TransportFactory =
            Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())) as Box<dyn Transport>));
        let mut cfg = Config::custom(factory);
        cfg.working_dir = Some("/w".into());
        let (conn, rx) = Connection::start_with_channel(cfg, None);
        let mut state = crate::session::SessionState::default();
        let mut sent = false;
        let mut runtime_seen = false;
        let mut status_seen = false;
        let mut history_released = false;
        while let Ok(o) = rx.recv_timeout(Duration::from_secs(5)) {
            assert!(!matches!(&o, ConnectionOutput::Phase(ConnectionPhase::Provisioning { .. })),
                "custom endpoints must not emit cloud provisioning progress");
            let history = matches!(&o, ConnectionOutput::Event(ApiEvent::History { .. }));
            runtime_seen |= matches!(&o, ConnectionOutput::Event(ApiEvent::RuntimeInfo { .. }));
            status_seen |= matches!(&o, ConnectionOutput::Event(ApiEvent::SessionStatus { .. }));
            state.apply(o);
            if runtime_seen && status_seen && !history_released {
                release_history.send(()).unwrap();
                history_released = true;
            }
            if history && !sent {
                assert!(history_released, "history must follow streamed metadata");
                state.apply_intent(crate::session::LocalIntent::UserSentMessage("hi".into()));
                conn.send(|id| Request::Message { id, content: "hi".into() });
                sent = true;
            }
            if sent && !state.is_processing && state.transcript.len() == 3 {
                break;
            }
        }
        conn.stop();
        assert_eq!(state.session_id.as_deref(), Some("s1"));
        assert_eq!(state.session_title.as_deref(), Some("Demo"));
        assert_eq!(state.server_version.as_deref(), Some("fake"));
        assert_eq!(state.model_name.as_deref(), Some("test-model"));
        assert_eq!(state.transcript.len(), 3);
        assert_eq!(state.transcript[0].text, "earlier");
        assert_eq!(state.transcript[1].text, "hi");
        assert_eq!(state.transcript[2].text, "yo");
    }

    #[test]
    fn withheld_snapshots_do_not_block_commands_or_rewind_streamed_history() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (release, released) = mpsc::channel();
        let (finished, snapshots_replied) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut w = s.try_clone().unwrap();
            let mut snapshots = Vec::new();
            let mut sent = false;
            for line in BufReader::new(s).lines() {
                let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let id = req["id"].as_u64();
                match req["req"].as_str().unwrap() {
                    "hello" => reply(&mut w, id, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"})),
                    "create_session" => reply(&mut w, id, json!({"ev":"attached","session":{"session_id":"s1","status":"idle"}})),
                    "get_history" | "get_runtime_info" | "list_models" | "list_sessions" => snapshots.push(req),
                    "send_message" => {
                        assert_eq!(req["content"], "hi");
                        sent = true;
                        reply(&mut w, id, json!({"ev":"message_accepted","session_id":"s1"}));
                        reply(&mut w, None, json!({"ev":"text_delta","session_id":"s1","text":"live"}));
                        reply(&mut w, None, json!({"ev":"turn_done","session_id":"s1"}));
                    }
                    // Old server: never answers the todo board fetch.
                    "get_todo_state" => {}
                    other => panic!("unexpected request: {other}"),
                }
                if sent && snapshots.len() == 3 {
                    released.recv_timeout(Duration::from_secs(5)).unwrap();
                    for req in snapshots {
                        let event = if req["req"] == "get_history" {
                            json!({"ev":"history","session_id":"s1","messages":[{"role":"assistant","content":"stale"}]})
                        } else {
                            json!({"ev":"error","code":"unknown_request","message":"snapshot completed"})
                        };
                        reply(&mut w, req["id"].as_u64(), event);
                    }
                    finished.send(()).unwrap();
                    // Keep the connection open until the test explicitly stops it.
                    released.recv_timeout(Duration::from_secs(5)).unwrap();
                    break;
                }
            }
        });
        let factory: TransportFactory =
            Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())) as Box<dyn Transport>));
        let (conn, rx) = Connection::start_with_channel(Config::custom(factory), None);
        conn.send(|id| Request::Message { id, content: "hi".into() });
        let mut state = crate::session::SessionState::default();
        state.apply_intent(crate::session::LocalIntent::UserSentMessage("hi".into()));
        loop {
            let output = rx.recv_timeout(Duration::from_secs(5)).expect("live turn blocked by snapshots");
            let done = matches!(&output, ConnectionOutput::Event(ApiEvent::TurnDone { .. }));
            state.apply(output);
            if done {
                break;
            }
        }
        assert_eq!(state.transcript.len(), 2);
        assert_eq!(state.transcript[1].text, "live");
        release.send(()).unwrap();
        snapshots_replied.recv_timeout(Duration::from_secs(5)).unwrap();
        // Both non-history replies must arrive independently (runtime info is
        // pushed by attach, not requested). A late initial History must never
        // replace the already-rendered live turn.
        let mut completed = 0;
        while completed < 2 {
            let output = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!matches!(&output, ConnectionOutput::Event(ApiEvent::History { .. })));
            if matches!(&output, ConnectionOutput::Event(ApiEvent::Error { .. })) {
                completed += 1;
            }
            state.apply(output);
        }
        while let Ok(output) = rx.recv_timeout(Duration::from_millis(150)) {
            assert!(!matches!(&output, ConnectionOutput::Event(ApiEvent::History { .. })));
            state.apply(output);
        }
        assert_eq!(state.transcript.len(), 2);
        assert_eq!(state.transcript[0].text, "hi");
        assert_eq!(state.transcript[1].text, "live");
        conn.stop();
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn outage_clock_belongs_to_the_link_not_the_attempt_or_history_read() {
        use ConnectionOutput::{HistoryUnavailable, LinkHealth as Health, Phase};
        use ConnectionPhase::{Connected, Connecting, Disconnected, Failed, Reconnecting, Sleeping};
        let mut session = crate::SessionState::default();
        let earlier = std::time::UNIX_EPOCH + Duration::from_secs(12345);
        assert_eq!(session.link_lost_at, None, "a dormant tab did not drop");
        session.apply(Phase(Connected));
        session.apply(Health(LinkHealth::Slow));
        assert_eq!(session.link_lost_at, None, "slow is not disconnected");
        session.apply(HistoryUnavailable);
        assert!(session.history_failed_at.is_some());
        session.history_failed_at = Some(earlier);
        session.apply(HistoryUnavailable);
        session.apply(Health(LinkHealth::Interrupted));
        assert!(session.link_lost_at.is_some());
        session.apply(Health(LinkHealth::Healthy));
        assert_eq!(session.link_lost_at, None);
        assert_eq!(session.history_failed_at, Some(earlier));
        session.apply(Phase(Reconnecting { attempt: 1 }));
        assert!(session.link_lost_at.is_some());
        assert_eq!(session.history_failed_at, None);
        session.link_lost_at = Some(earlier);
        for phase in [Reconnecting { attempt: 2 }, Failed { reason: "limit".into() }, Connecting] {
            session.apply(Phase(phase));
            session.apply(Health(LinkHealth::Healthy)); // stale event while unattached
            assert_eq!(session.link_lost_at, Some(earlier));
        }
        session.apply(Phase(Connected));
        assert_eq!(session.link_lost_at, None);
        session.apply(Phase(Sleeping));
        assert_eq!(session.link_lost_at, None);
        assert!(session.paused_at.is_some());
        session.apply(Phase(Disconnected));
        assert_eq!(session.paused_at, None);
        assert!(session.link_lost_at.is_some_and(|t| t > earlier));
    }

    #[test]
    fn announces_loss_before_waiting_for_a_retry() {
        let factory: TransportFactory = Arc::new(|| Err(jcode_sdk::Error::new(ErrorKind::Timeout, "timeout")));
        let mut cfg = Config::custom(factory);
        cfg.base_backoff = Duration::from_secs(30);
        let (conn, rx) = Connection::start_with_channel(cfg, None);
        let next = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(next(), ConnectionOutput::Phase(ConnectionPhase::Connecting));
        assert_eq!(next(), ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        conn.stop();
        assert_eq!(next(), ConnectionOutput::Phase(ConnectionPhase::Disconnected));
    }

    #[test]
    fn failed_initial_history_is_not_a_turn_error_and_a_fresh_read_clears_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let timeout = SLOW_AFTER + Duration::from_secs(5);
        let (finish, hold) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(timeout)).unwrap();
            let mut reads = 0;
            for line in BufReader::new(socket.try_clone().unwrap()).lines() {
                let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let event = match request["req"].as_str().unwrap() {
                    "hello" => json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fake"}),
                    "attach_session" => json!({"ev":"attached","session":{"session_id":"chat","status":"running"}}),
                    "get_history" => {
                        reads += 1;
                        if reads == 1 {
                            // Simulate the read hanging after a successful attach.
                            hold.recv_timeout(timeout).unwrap();
                            json!({"ev":"error","code":"internal","message":"private response"})
                        } else {
                            json!({"ev":"history","session_id":"chat","messages":[]})
                        }
                    }
                    "send_message" | "create_session" => panic!("history retry must be read-only"),
                    _ => continue,
                };
                reply(&mut socket, request["id"].as_u64(), event);
                if reads == 2 {
                    hold.recv_timeout(timeout).unwrap();
                    break;
                }
            }
        });
        let cfg = Config::custom(Arc::new(move || Ok(Box::new(Tcp(TcpStream::connect(addr).unwrap())))));
        let (conn, rx) = Connection::start_with_channel(cfg, Some("chat".into()));
        let mut state = crate::SessionState::default();
        while state.link_health == LinkHealth::Healthy {
            state.apply(rx.recv_timeout(timeout).unwrap());
        }
        assert_eq!(state.link_health, LinkHealth::Slow);
        assert!(state.is_processing && state.history_failed_at.is_none());
        finish.send(()).unwrap();
        while state.history_failed_at.is_none() || state.link_health != LinkHealth::Healthy {
            state.apply(rx.recv_timeout(timeout).unwrap());
            assert!(state.error_banner.is_none());
        }
        assert_eq!(state.phase, ConnectionPhase::Connected);
        assert!(state.is_processing);
        assert!(state.alerts.is_empty());
        conn.send(|id| Request::GetHistory { id });
        while state.history_failed_at.is_some() { state.apply(rx.recv_timeout(timeout).unwrap()); }
        assert_eq!(state.session_id.as_deref(), Some("chat"));
        conn.stop();
        finish.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn gives_up_after_max_attempts() {
        let factory: TransportFactory =
            Arc::new(|| Err(jcode_sdk::Error::new(ErrorKind::ConnectFailed, "refused")));
        let mut cfg = Config::custom(factory);
        cfg.max_reconnect_attempts = Some(1);
        cfg.base_backoff = Duration::from_millis(10);
        let (_c, rx) = Connection::start_with_channel(cfg, None);
        let last = rx.iter().take_while(|_| true).last().unwrap();
        assert!(
            matches!(&last, ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) if reason.contains("refused")),
            "{last:?}"
        );
    }
}

//! Adapt the SDK's NDJSON duplex stream to the gateway's request/response and
//! SSE endpoints. The local frame envelope never crosses HTTP.
use super::*;
use crate::connection::SLOW_AFTER as HTTP_SILENCE;
use crate::session::LinkHealth;
use jcode_sdk::api::{API_VERSION_MAJOR, ClientFrame, ErrorCode, ServerFrame};
use jcode_sdk::{ApiEvent, ApiRequest, RuntimeCommand, Transport};
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

mod runtime;
mod serving;
mod stream;

const GRANT: &str = "X-Jcode-Tenant-Grant";
const LIMIT: u64 = 32 * 1024 * 1024;
const UNSUPPORTED: &str = "This action is not available in serverless chats.";
const NO_TURN: &str = "No active turn. Check the transcript before sending again.";

pub(super) struct Direct {
    link: Arc<Link>,
    frames: mpsc::Receiver<ServerFrame>,
}

/// The SDK doesn't know about mobile-only display metadata. Read the latest
/// snapshot on the existing connection pump without keeping a link alive or
/// allowing a retiring worker to publish into the next attachment.
pub(crate) struct Lease {
    pub(crate) renew_at: Instant,
    link: std::sync::Weak<Link>,
    history_seen: u64,
}

impl Lease {
    #[cfg(test)]
    pub(super) fn has_handoff(&self) -> bool {
        self.link.upgrade().is_some_and(|link| link.state.lock().unwrap().as_ref().is_some_and(|s| s.handoff.is_some()))
    }

    pub(crate) fn turn_health(&self) -> LinkHealth {
        self.turn_health_at(Instant::now())
    }

    pub(super) fn turn_health_at(&self, now: Instant) -> LinkHealth {
        let Some(link) = self.link.upgrade() else { return LinkHealth::Healthy };
        let state = link.state.lock().unwrap();
        let Some(turn) = state.as_ref().and_then(|s| s.active.as_ref()) else { return LinkHealth::Healthy };
        match turn.slow_at_ms.load(Ordering::Relaxed) {
            0 => LinkHealth::Interrupted,
            ms if now >= turn.started + Duration::from_millis(ms) => LinkHealth::Slow,
            _ => LinkHealth::Healthy,
        }
    }

    // Only a History join produces a running status on this adapter. Wait
    // until the pump has forwarded that exact status, even if earlier turns
    // finished while the SDK subscriber was still draining their events.
    pub(crate) fn history_running(&mut self) {
        self.history_seen += 1;
    }

    pub(crate) fn take_turn_start(&self, sid: &str) -> Option<crate::ConnectionOutput> {
        let link = self.link.upgrade()?;
        let mut state = link.state.lock().unwrap();
        let state = state.as_mut()?;
        let turn = state.active.as_ref()?;
        if turn.session != sid || state.history_joins != self.history_seen || turn.cancelled.load(Ordering::Acquire) {
            return None;
        }
        let RemoteStart::Pending(started_at_ms) = state.remote_start else { return None };
        state.remote_start = RemoteStart::Off;
        Some(crate::ConnectionOutput::ActiveTurnStarted { session_id: sid.into(), started_at_ms })
    }

    pub(crate) fn take_route(&self, sid: &str) -> Option<crate::ConnectionOutput> {
        let link = self.link.upgrade()?;
        let mut state = link.state.lock().unwrap();
        let state = state.as_mut()?;
        if state.attached.as_deref() != Some(sid) || !std::mem::take(&mut state.route_changed) {
            return None;
        }
        Some(crate::ConnectionOutput::ServingRoute { session_id: sid.into(), route: state.route.clone() })
    }

    pub(crate) fn take_environments(&self, sid: &str) -> Option<crate::ConnectionOutput> {
        let link = self.link.upgrade()?;
        let mut state = link.state.lock().unwrap();
        let state = state.as_mut()?;
        if state.attached.as_deref() != Some(sid) || !std::mem::take(&mut state.environments_changed) {
            return None;
        }
        Some(crate::ConnectionOutput::ExecutionEnvironments {
            session_id: sid.into(), environments: state.environments.clone()?,
        })
    }
}

struct Link {
    gateway: Gateway,
    capabilities: TurnCapabilities,
    // Taken on SDK shutdown. A blocked SSE read never owns credentials, the
    // frame sender, or the SDK client itself, and cannot keep them alive.
    state: Mutex<Option<State>>,
}

struct State {
    frames: mpsc::Sender<ServerFrame>,
    token: Arc<str>,
    grant: Grant,
    provider: Provider,
    inline_html: bool,
    attached: Option<String>,
    // Present only while opening a new fork, never on a child's reconnect.
    fork_source: Option<String>,
    active: Option<Arc<Turn>>,
    // The live link, not a detached SSE reader, owns the frozen request.
    handoff: Option<stream::HandoffRequest>,
    history_joins: u64,
    remote_start: RemoteStart,
    environments: Option<Vec<crate::ExecutionEnvironment>>,
    environments_changed: bool,
    route: crate::ServingRoute,
    route_changed: bool,
    // Successful selections and newer runtime reads supersede older reads.
    route_revision: u64,
    // Fence slow History replies against intervening local turns and reattachments.
    generation: u64,
}

impl State {
    fn update_environments(&mut self, rows: Vec<crate::ExecutionEnvironment>) {
        if self.environments.as_ref() != Some(&rows) {
            self.environments = Some(rows);
            self.environments_changed = true;
        }
    }
}

// Display only. Never backdate Turn::started, the HTTP silence clock.
enum RemoteStart {
    Off,
    AwaitingHistory,
    Pending(u64),
}

struct Turn {
    session: String,
    id: String,
    cancelled: AtomicBool,
    // One worker publishes this advisory deadline without a lock per SSE line.
    // Milliseconds since start, or zero after a loss until a valid response.
    started: Instant,
    slow_at_ms: AtomicU64,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_session(id: &str) -> bool {
    is_execution_session(id) && valid_id(id)
}

impl Turn {
    fn new(session: &str, id: String) -> Result<Arc<Self>> {
        if !valid_session(session) || !valid_id(&id) {
            return Err(fatal(INVALID));
        }
        Ok(Arc::new(Self {
            session: session.into(), id, cancelled: AtomicBool::new(false),
            started: Instant::now(), slow_at_ms: AtomicU64::new(HTTP_SILENCE.as_millis() as u64),
        }))
    }

    fn received(&self, silence: Duration) {
        self.slow_at_ms.store((self.started.elapsed() + silence).as_millis() as u64, Ordering::Relaxed);
    }

    fn interrupted(&self) {
        self.slow_at_ms.store(0, Ordering::Relaxed);
    }

    fn path(&self, action: &'static str) -> String {
        format!("/v1/sessions/{}/turns/{}/{action}", self.session, self.id)
    }
}

impl Direct {
    pub(super) fn new(mut gateway: Gateway, token: Arc<str>, auth: Authorization) -> Self {
        let Authorization { grant, capabilities } = auth;
        let (tx, frames) = mpsc::channel();
        let state = State {
            frames: tx, token, provider: grant.provider, grant, inline_html: false, attached: None,
            fork_source: gateway.fork_source.take(), active: None, handoff: None, generation: 0,
            history_joins: 0, remote_start: RemoteStart::Off,
            environments: None, environments_changed: false,
            route: Default::default(), route_changed: false, route_revision: 0,
        };
        Self { link: Arc::new(Link { gateway, capabilities, state: Mutex::new(Some(state)) }), frames }
    }

    pub(super) fn lease(&self, renew_at: Instant) -> Lease {
        Lease { renew_at, history_seen: 0, link: Arc::downgrade(&self.link) }
    }
}

impl Transport for Direct {
    fn shutdown_handle(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let link = self.link.clone();
        Some(Arc::new(move || link.close()))
    }

    fn split(self: Box<Self>) -> Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
        let reader = Reader { frames: self.frames, buffer: Cursor::default() };
        let writer = Writer { link: self.link, buffer: Vec::new() };
        Ok((Box::new(BufReader::new(reader)), Box::new(writer)))
    }
}

struct Reader {
    frames: mpsc::Receiver<ServerFrame>,
    buffer: Cursor<Vec<u8>>,
}

impl Read for Reader {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        if self.buffer.position() == self.buffer.get_ref().len() as u64 {
            // Release a potentially large history or image before going idle.
            self.buffer = Cursor::default();
            let Ok(frame) = self.frames.recv() else { return Ok(0) };
            let mut bytes = serde_json::to_vec(&frame).map_err(|_| io::ErrorKind::InvalidData)?;
            bytes.push(b'\n');
            self.buffer = Cursor::new(bytes);
        }
        self.buffer.read(dst)
    }
}

struct Writer {
    link: Arc<Link>,
    buffer: Vec<u8>,
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // The SDK normally writes one complete frame. Avoid another copy of
        // the user's base64 attachments; also accept fragmented writes.
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if !line.ends_with(b"\n") {
                self.buffer.extend_from_slice(line);
                continue;
            }
            let frame: ClientFrame = if self.buffer.is_empty() {
                serde_json::from_slice(line)
            } else {
                self.buffer.extend_from_slice(line);
                serde_json::from_slice(&std::mem::take(&mut self.buffer))
            }
            .map_err(|_| io::ErrorKind::InvalidData)?;
            self.link.dispatch(frame).map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn disconnected() -> Error {
    Error::new(ErrorKind::Disconnected, "Cloud connection closed.")
}

fn error_event(error: Error) -> ApiEvent {
    let code = if let ErrorKind::Harness(code) = error.kind { code } else { ErrorCode::Internal };
    ApiEvent::Error { code, message: error.message }
}

impl Link {
    fn close(&self) {
        self.state.lock().unwrap().take();
    }

    fn state<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        f(self.state.lock().unwrap().as_mut().ok_or_else(disconnected)?)
    }

    fn send(&self, frame: ServerFrame) -> Result<()> {
        self.state(|s| s.frames.send(frame).map_err(|_| disconnected()))
    }

    // The idle boundary normally renews a link. A long running turn can outlive
    // its grant, though. Also re-exchange on a provider switch before dispatch,
    // never in response to a worker or a vault-sync flag in the stream.
    fn grant(&self, for_turn: bool) -> Result<HeaderValue> {
        let refresh = self.state(|s| {
            let provider = if for_turn { s.provider } else { s.grant.provider };
            Ok((s.grant.renew_at <= Instant::now() || provider != s.grant.provider)
                .then(|| (s.token.clone(), provider, s.grant.tenant.clone())))
        })?;
        let next = refresh
            .map(|(token, provider, tenant)| self.gateway.authorize(&token, Some(provider), Some(&tenant)))
            .transpose()?;
        self.state(|s| {
            if let Some(grant) = next {
                s.grant = grant;
            }
            if for_turn && s.grant.provider != s.provider {
                return Err(fatal(INVALID));
            }
            Ok(s.grant.header.clone())
        })
    }

    fn dispatch(self: &Arc<Self>, frame: ClientFrame) -> Result<()> {
        use ApiRequest as A;
        let id = frame.id;
        let event = match frame.request {
            A::Hello { supports_inline_html, .. } => {
                self.state(|s| { s.inline_html = supports_inline_html; Ok(()) })?;
                ApiEvent::HelloOk {
                    version: API_VERSION_MAJOR,
                    server: "jcode-serverless".into(),
                    capabilities: vec!["mobile.cloud.v1".into(), "soft_interrupt_ids".into()],
                }
            }
            A::Ping => ApiEvent::Pong,
            // send_message is an SDK notification. Its acceptance or failure
            // goes to the event stream, not to a nonexistent reply waiter.
            A::SendMessage { ref session_id, .. } => {
                let turn = self.state(|s| {
                    if s.attached.as_ref() != Some(session_id) || s.active.is_some() {
                        return Err(fatal("Cloud session is not attached or already running. No message was sent."));
                    }
                    let turn = Turn::new(session_id, uuid::Uuid::new_v4().to_string())?;
                    s.generation += 1;
                    s.remote_start = RemoteStart::Off;
                    s.active = Some(turn.clone());
                    Ok(turn)
                });
                return match turn {
                    Ok(turn) => {
                        self.run_turn(turn, Some(frame.request));
                        Ok(())
                    }
                    Err(e) => self.send(ServerFrame::event(error_event(e))),
                };
            }
            A::Cancel { ref session_id } | A::SoftInterrupt { ref session_id, urgent: false, .. } => {
                // Capture the exact turn now, not after a newer send can run.
                let target =
                    self.state(|s| s.active.clone().filter(|t| &t.session == session_id).ok_or_else(|| fatal(NO_TURN)));
                let link = self.clone();
                std::thread::spawn(move || {
                    let result = target.and_then(|turn| link.control(&turn, frame.request));
                    let _ = link.send(ServerFrame::reply(id, result.unwrap_or_else(error_event)));
                });
                return Ok(());
            }
            // Only the initial runtime check for the attached fork can share
            // the wire with history. Connection holds every command until it
            // validates the reply. Later route changes stay serialized below.
            A::GetRuntimeInfo { ref session_id } if self.state(|s| {
                Ok(s.attached.as_ref() == Some(session_id)
                    && s.fork_source.take().is_some_and(|source| &source != session_id))
            })? => return self.snapshot(frame),
            // Snapshots must not hold the SDK writer while a Stop is queued.
            A::ListSessions { .. }
            | A::PeekSession { .. }
            | A::GetHistory { .. }
            | A::ListModels { .. }
            | A::RuntimeCommand { command: RuntimeCommand::Usage, .. } => return self.snapshot(frame),
            A::RuntimeCommand { command: RuntimeCommand::Info, ref args, .. } if args.is_empty() => return self.snapshot(frame),
            // Serialize attachment and route changes with the next turn.
            A::AttachSession { .. }
            | A::CreateSession { .. }
            | A::ForkSession { .. }
            | A::GetRuntimeInfo { .. }
            | A::SetModel { .. }
            | A::SetReasoningEffort { .. }
            | A::Clear { .. }
            | A::RenameSession { .. }
            | A::Compact { .. } => self.metadata(&frame.request).unwrap_or_else(error_event),
            // In particular, never forward credential writes, or pretend a
            // v1 interleave can be expedited or withdrawn from the inbox.
            _ => ApiEvent::Error { code: ErrorCode::UnknownRequest, message: UNSUPPORTED.into() },
        };
        self.send(ServerFrame::reply(id, event))
    }

    fn snapshot(self: &Arc<Self>, frame: ClientFrame) -> Result<()> {
        // Capture while the SDK writer is still ordered with sends and
        // selections. The HTTP worker might not start until after either.
        let stamp = self.route_stamp(&frame.request)?;
        let link = self.clone();
        std::thread::spawn(move || {
            let event = link.metadata_at(&frame.request, stamp).unwrap_or_else(error_event);
            let _ = link.send(ServerFrame::reply(frame.id, event));
        });
        Ok(())
    }

    fn control(&self, turn: &Arc<Turn>, request: ApiRequest) -> Result<ApiEvent> {
        let post = |action| -> Result<_> {
            Ok(self.gateway.agent.post(self.gateway.url(&turn.path(action))).header(GRANT, self.grant(false)?))
        };
        match request {
            ApiRequest::Cancel { .. } => {
                #[derive(Deserialize)]
                struct Cancelled {
                    cancelled: bool,
                }
                let reply: Cancelled = read(post("cancel")?.send_empty().map_err(unreachable)?, 202, SMALL)?;
                if !reply.cancelled {
                    return Err(fatal(NO_TURN));
                }
                self.state(|s| {
                    turn.cancelled.store(true, Ordering::Release);
                    if s.active.as_ref().is_some_and(|active| Arc::ptr_eq(active, turn)) {
                        s.handoff = None;
                    }
                    Ok(())
                })?;
            }
            ApiRequest::SoftInterrupt { content, images, client_id, .. } => {
                #[derive(Deserialize)]
                struct Queued {
                    queued: bool,
                }
                let reply: Queued = read(
                    post("interleave")?
                        .send_json(serde_json::json!({
                            "content": content, "images": images, "client_id": client_id, "display_role": "user",
                        }))
                        .map_err(unreachable)?,
                    202,
                    SMALL,
                )?;
                if !reply.queued {
                    return Err(fatal(NO_TURN));
                }
            }
            _ => return Err(fatal(UNSUPPORTED)),
        }
        Ok(ApiEvent::Ok)
    }

    fn route_stamp(&self, request: &ApiRequest) -> Result<Option<(u64, u64)>> {
        let (ApiRequest::GetRuntimeInfo { session_id }
            | ApiRequest::RuntimeCommand { session_id, command: RuntimeCommand::Info, .. }) = request
        else { return Ok(None) };
        self.state(|s| {
            if s.attached.as_ref() != Some(session_id) || s.active.is_some() { return Ok(None); }
            s.route_revision += 1;
            Ok(Some((s.generation, s.route_revision)))
        })
    }

    fn metadata(self: &Arc<Self>, request: &ApiRequest) -> Result<ApiEvent> {
        self.metadata_at(request, self.route_stamp(request)?)
    }

    fn metadata_at(self: &Arc<Self>, request: &ApiRequest, read_generation: Option<(u64, u64)>) -> Result<ApiEvent> {
        use ApiEvent as E;
        use ApiRequest as A;
        #[derive(Deserialize)]
        struct Reply {
            event: ApiEvent,
            provider: Option<Provider>,
            active_turn_id: Option<String>,
            #[serde(default, deserialize_with = "crate::timing::optional_start_ms")]
            active_turn_started_at_ms: Option<u64>,
            #[serde(flatten)]
            serving: serving::Metadata,
            #[serde(default, deserialize_with = "crate::environments::snapshot")]
            execution_environments: Option<Vec<crate::ExecutionEnvironment>>,
        }
        let requested = match request {
            A::ListSessions { .. } | A::CreateSession { .. } => None,
            A::PeekSession { session_id, .. } | A::AttachSession { session_id } => Some(session_id),
            A::GetHistory { session_id }
            | A::GetRuntimeInfo { session_id }
            | A::ListModels { session_id }
            | A::SetModel { session_id, .. }
            | A::SetReasoningEffort { session_id, .. }
            | A::Compact { session_id }
            | A::RenameSession { session_id, .. }
            | A::Clear { session_id }
            | A::ForkSession { session_id }
            | A::RuntimeCommand { session_id, .. } => {
                if !self.state(|s| Ok(s.attached.as_ref() == Some(session_id)))? {
                    return Err(fatal(INVALID));
                }
                Some(session_id)
            }
            _ => return Err(fatal(UNSUPPORTED)),
        };
        if requested.is_some_and(|id| !valid_session(id)) {
            return Err(fatal(INVALID));
        }
        let history_generation = if matches!(request, A::GetHistory { .. }) {
            Some(self.state(|s| Ok((s.generation, s.active.is_none())))?)
        } else {
            None
        };
        let passive = matches!(request, A::RuntimeCommand { command: RuntimeCommand::Info, .. });
        if passive && read_generation.is_none() {
            return Ok(E::Ok);
        }
        // A passive observation is not authority to renew or exchange a grant.
        let grant = if passive { self.state(|s| Ok(s.grant.header.clone()))? } else { self.grant(false)? };
        let response = self.gateway.agent.post(self.gateway.url("/v1/mobile/cloud"))
            .header(GRANT, grant).send_json(request).map_err(unreachable)?;
        let reply: Result<Reply> = if passive && matches!(response.status().as_u16(), 400 | 405 | 422 | 501) {
            Err(Error::new(ErrorKind::Harness(ErrorCode::UnknownRequest), UNSUPPORTED))
        } else {
            read(response, 200, LIMIT)
        };
        let current_route = |s: &State| read_generation == Some((s.generation, s.route_revision))
            && s.attached.as_ref() == requested;
        // A legacy/malformed snapshot cannot confirm the old selection.
        // Discard only this display hint, never another attachment's facts.
        if read_generation.is_some() && !matches!(&reply,
            Ok(Reply { event: E::RuntimeInfo { session_id, provider, .. }, .. })
                if requested == Some(session_id) && provider.as_deref() == Some("serverless"))
        {
            self.state(|s| {
                if current_route(s) { s.forget_selection(); }
                Ok(())
            })?;
        }
        let reply = reply?;
        // Validate RPC type and session before exposing content to SDK errors,
        // the local transcript cache or an attached conversation's reducer.
        let mut event = reply.event;
        // Only the scoped display projection may retain a selected method.
        // Never leave a second, unfenced copy in SessionState.
        let method = match &mut event {
            E::RuntimeInfo { auth_method, .. } => auth_method.take(),
            _ => None,
        };
        match (request, &mut event) {
            (_, E::Error { code, .. }) => {
                let message = match code {
                    ErrorCode::UnknownSession => "Cloud session not found.",
                    ErrorCode::UnknownRequest => UNSUPPORTED,
                    _ => "The serverless runtime could not complete this action.",
                };
                return Err(Error::new(ErrorKind::Harness(*code), message));
            }
            (A::ListSessions { .. }, E::Sessions { sessions }) => sessions.retain(|s| valid_session(&s.session_id)),
            (A::CreateSession { .. } | A::AttachSession { .. }, E::Attached { session })
                if valid_session(&session.session_id) && requested.is_none_or(|id| id == &session.session_id) =>
            {
                let active = reply.active_turn_id.map(|id| Turn::new(&session.session_id, id)).transpose()?;
                if active.is_some() {
                    session.status = "running".into();
                }
                let transient = self.state(|s| {
                    s.generation += 1;
                    s.attached = Some(session.session_id.clone());
                    // Never inherit the transient fork source's environments.
                    s.environments = reply.execution_environments;
                    s.environments_changed = s.environments.is_some();
                    s.route = reply.serving.route(reply.provider, None, None, None, None);
                    s.route_changed = s.route != crate::ServingRoute::default();
                    s.provider = reply.provider.unwrap_or(s.grant.provider);
                    s.handoff = None;
                    s.active = active.clone();
                    let transient = s.fork_source.as_ref() == Some(&session.session_id);
                    s.remote_start = if !transient && active.is_some() && matches!(request, A::AttachSession { .. }) {
                        reply.active_turn_started_at_ms.map_or(RemoteStart::AwaitingHistory, RemoteStart::Pending)
                    } else {
                        RemoteStart::Off
                    };
                    Ok(transient)
                })?;
                // A source must be attached to fork it, but the phone will
                // never display its turn on this link. Only join the child.
                if !transient && let Some(turn) = active {
                    self.run_turn(turn, None);
                }
            }
            (A::ForkSession { session_id }, E::SessionForked { session })
                if valid_session(&session.session_id) && &session.session_id != session_id => {}
            (A::GetHistory { .. }, E::History { session_id, .. }) if requested == Some(session_id) => {
                // Another phone may have started a turn since attachment.
                // Peeking at an unrelated session must never change our target.
                if let (Some((generation, was_idle)), Some(id)) = (history_generation, reply.active_turn_id) {
                    let joined = self.state(|s| {
                        if s.generation != generation || s.attached.as_ref() != Some(session_id) {
                            return Ok(None);
                        }
                        if !was_idle {
                            // A late snapshot can fill a missing attach timestamp,
                            // never replace a clock, join again or revive a stopped turn.
                            if matches!(s.remote_start, RemoteStart::AwaitingHistory)
                                && s.active.as_ref().is_some_and(|turn| turn.id == id)
                                && let Some(ms) = reply.active_turn_started_at_ms
                            {
                                s.remote_start = RemoteStart::Pending(ms);
                            }
                            return Ok(None);
                        }
                        let turn = Turn::new(session_id, id)?;
                        s.generation += 1;
                        s.active = Some(turn.clone());
                        s.remote_start = reply.active_turn_started_at_ms.map_or(RemoteStart::AwaitingHistory, RemoteStart::Pending);
                        s.history_joins += 1;
                        s.frames.send(ServerFrame::event(E::SessionStatus {
                            session_id: session_id.clone(),
                            status: "running".into(),
                            pending_soft_interrupts: None,
                        })).map_err(|_| disconnected())?;
                        Ok(Some(turn))
                    })?;
                    if let Some(turn) = joined {
                        self.run_turn(turn, None);
                    }
                }
            }
            (A::GetRuntimeInfo { .. } | A::RuntimeCommand { command: RuntimeCommand::Info, .. },
                E::RuntimeInfo { session_id, provider, model, reasoning_effort, .. })
                if requested == Some(session_id) && provider.as_deref() == Some("serverless") => {
                self.state(|s| {
                    if current_route(s) {
                        let mut route = reply.serving.route(reply.provider, model.as_deref(), method.as_deref(),
                            reasoning_effort.clone(), passive.then_some(&s.route));
                        // An older gateway may name the provider only on
                        // attach. This fallback cannot validate a selection.
                        if s.route.model.is_none() || s.route.model == route.model {
                            route.provider = route.provider.or(s.route.provider);
                        }
                        s.set_route(route);
                        if let Some(rows) = reply.execution_environments { s.update_environments(rows); }
                    }
                    Ok(())
                })?;
                // The optional observation isn't an SDK runtime or routing command.
                if passive { return Ok(E::Ok); }
            }
            (A::GetRuntimeInfo { .. }, E::RuntimeInfo { session_id, .. })
            | (A::PeekSession { .. }, E::History { session_id, .. })
            | (A::ListModels { .. }, E::Models { session_id, .. })
            | (A::Compact { .. }, E::Compacted { session_id, .. })
            | (A::RuntimeCommand { .. }, E::RuntimeCommandResult { session_id, command: RuntimeCommand::Usage, .. })
                if requested == Some(session_id) => {}
            (A::SetModel { .. } | A::SetReasoningEffort { .. }, E::Ok) => {
                self.state(|s| {
                    s.route_revision += 1;
                    s.forget_selection();
                    Ok(())
                })?;
            }
            (A::RenameSession { .. }, E::SessionRenamed { session_id, .. }) if requested == Some(session_id) => {
                self.send(ServerFrame::event(event.clone()))?;
            }
            (A::Clear { session_id }, E::Ok) => {
                self.state(|s| {
                    s.generation += 1;
                    s.remote_start = RemoteStart::Off;
                    s.forget_selection();
                    s.route.session_api_cost = None;
                    s.route_changed = true;
                    s.update_environments(Vec::new());
                    Ok(())
                })?;
                self.send(ServerFrame::event(E::History {
                    session_id: session_id.clone(),
                    messages: vec![],
                    images: vec![],
                }))?;
            }
            _ => return Err(fatal(INVALID)),
        }
        if let Some(provider) = reply.provider
            && matches!(request, A::GetRuntimeInfo { .. } | A::SetModel { .. } | A::SetReasoningEffort { .. })
        {
            self.state(|s| {
                s.provider = provider;
                Ok(())
            })?;
        }
        Ok(event)
    }
}

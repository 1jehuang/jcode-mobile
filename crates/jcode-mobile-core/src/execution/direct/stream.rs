//! A turn has one submission. Only a negotiated, complete handoff receipt
//! authorizes a resume. Loss and attachment use the read-only result endpoint.
use super::*;
use jcode_core::provider_block::ProviderBlock;
use jcode_sdk::api::TurnStopReason;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const UNCERTAIN: &str = "Cloud turn outcome unknown. Check the transcript before resending.";
// Allow for the gateway's 15s comment heartbeat plus delivery jitter. The
// model can be quiet indefinitely without implying the network is slow.
const SSE_SILENCE: Duration = Duration::from_secs(25);
const RESULT_INTERVAL: Duration = Duration::from_secs(1);
// The gateway bounds unstructured error detail to 600 bytes plus its envelope.
const REJECTION_LIMIT: u64 = 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Progress(Progress),
    End { status: String, body: String },
}

#[derive(Deserialize)]
struct Progress {
    #[serde(flatten)]
    receipt: serving::Receipt,
    #[serde(default)]
    events: Vec<Event>,
    #[serde(default)]
    text: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    seq: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "runtime::status")]
    runtime: Option<String>,
    #[serde(default, deserialize_with = "crate::environments::snapshot")]
    execution_environments: Option<Vec<crate::ExecutionEnvironment>>,
    #[serde(default, rename = "execution_machine", deserialize_with = "sandbox_update")]
    sandbox_active: Option<bool>,
}

// Missing means unchanged. A present value other than the exact sentinel
// clears the indicator, even if malformed. Never forward the machine name.
fn sandbox_update<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<bool>, D::Error> {
    Ok(Some(serde_json::Value::deserialize(d)?.as_str() == Some("sandbox")))
}

// Project only display events. Worker routing, account identities and vault
// requests are neither forwarded nor interpreted as authority to take action.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ReasoningDone {
        duration_secs: Option<f64>,
    },
    ToolStart {
        id: String,
        name: String,
    },
    ToolInput {
        id: Option<String>,
        delta: String,
    },
    ToolExec {
        id: String,
    },
    ToolDone {
        id: String,
        output: String,
        #[serde(default)]
        is_error: bool,
    },
    Todos {
        payload: String,
    },
    Interleaved {
        #[serde(default)]
        client_ids: Vec<String>,
        display_role: Option<String>,
    },
    Retrying {
        attempt: u32,
        max: u32,
    },
    RetryRollback,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(flatten)]
    receipt: serving::Receipt,
    session_id: String,
    turn_id: Option<String>,
    tenant_id: Option<String>,
    response: String,
    #[serde(default, deserialize_with = "crate::environments::snapshot")]
    execution_environments: Option<Vec<crate::ExecutionEnvironment>>,
}

enum Finish {
    Complete,
    Interrupted,
}

enum Leg {
    Finished(Finish),
    Handoff(Uuid),
    Uncertain,
}

pub(super) struct HandoffRequest {
    grant: HeaderValue,
    auth: HeaderValue,
    capabilities: String,
    body: Arc<Vec<u8>>,
}

fn plain_message(request: &ApiRequest) -> bool {
    matches!(request, ApiRequest::SendMessage { content, images, system_reminder: None, no_reply: false, .. }
        if !content.trim_start().starts_with("<transcription>") && images.iter().all(|(mime, _)|
            matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp" | "image/gif")))
}

// This is a single-purpose receipt, never a field in a reply or a URL.
fn handoff_receipt(body: &str) -> Option<Uuid> {
    let token = body.strip_prefix("{\"mobile_handoff\":\"")?.strip_suffix("\"}")?;
    let id = Uuid::parse_str(token).ok()?;
    (id.to_string() == token).then_some(id)
}

struct Stream<'a> {
    link: &'a Arc<Link>,
    turn: &'a Arc<Turn>,
    // Only our own POST can release this link's held follow-ups, never an attach.
    awaiting_acceptance: bool,
    display: Display,
}

#[derive(Default)]
struct Display {
    seen: usize,
    seq: Option<u64>,
    runtime: Option<String>,
    sandbox_active: bool,
    legacy: String,
    event_text_len: usize,
    segment: String,
    tools: HashMap<String, String>,
    video_reads: HashSet<String>,
    latest: String,
}

impl Link {
    pub(super) fn run_turn(self: &Arc<Self>, turn: Arc<Turn>, message: Option<ApiRequest>) {
        let link = self.clone();
        std::thread::spawn(move || {
            let mut stream = Stream {
                link: &link, turn: &turn, awaiting_acceptance: message.is_some(), display: Display::default(),
            };
            let result = match message {
                Some(request) => stream.submit(request).and_then(|result| match result {
                    Some(finish) => Ok(finish),
                    None => {
                        turn.interrupted();
                        stream.recover()
                    }
                }),
                None => stream.recover(),
            };
            stream.finish(result);
        });
    }
}

impl Stream<'_> {
    // An earlier session's detached worker must not finish a newer turn.
    fn current<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        self.link.state(|s| {
            if !s.active.as_ref().is_some_and(|t| Arc::ptr_eq(t, self.turn)) {
                return Err(disconnected());
            }
            f(s)
        })
    }

    fn push(&self, event: ApiEvent) -> Result<()> {
        self.current(|s| s.frames.send(ServerFrame::event(event)).map_err(|_| disconnected()))
    }

    fn accept_submission(&mut self) -> Result<()> {
        if std::mem::take(&mut self.awaiting_acceptance) {
            self.push(ApiEvent::MessageAccepted { session_id: self.turn.session.clone() })?;
        }
        Ok(())
    }

    fn submit(&mut self, request: ApiRequest) -> Result<Option<Finish>> {
        let mut response = self.start(request)?;
        let mut used = HashSet::new();
        while let Some(http) = response {
            let leg = self.read_leg(http);
            // Release the frozen prompt and credentials on every exit, including
            // errors and the switch to read-only recovery. Never borrow a newer turn's.
            let request = self.current(|s| Ok(s.handoff.take()))?;
            match leg? {
                Leg::Finished(finish) => return Ok(Some(finish)),
                Leg::Uncertain => break,
                Leg::Handoff(id) => {
                    let Some(request) = request else { break };
                    if self.turn.cancelled.load(Ordering::Acquire) || !used.insert(id) { break; }
                    // A new leg numbers its own events. The visible draft, tool
                    // state and submission acceptance still belong to this turn.
                    self.display.seen = 0;
                    self.display.seq = None;
                    self.display.legacy.clear();
                    self.display.event_text_len = 0;
                    self.runtime_detail(None)?;
                    response = self.send_handoff(request, Some(id))?;
                }
            }
        }
        Ok(None)
    }

    fn start(&self, request: ApiRequest) -> Result<Option<Response>> {
        let gateway = &self.link.gateway;
        let grant = self.link.grant(true)?;
        // Don't hold the SDK link lock while consulting the current login.
        let (auth, github) = {
            let token = self.current(|s| Ok(s.token.clone()))?;
            (bearer(&token)?, gateway.github_for_turn(&self.link.capabilities, &token))
        };
        let capabilities = if self.current(|s| Ok(s.inline_html))? {
            "turns.v1,turns.recovery.v1,inline_html.v1"
        } else {
            "turns.v1,turns.recovery.v1"
        };
        if github.is_none() && self.link.capabilities.handoff && plain_message(&request) {
            // Match ureq's send_json encoding, but serialize only once even
            // across multiple handoffs. Never retain a GitHub envelope.
            let body = serde_json::to_vec_pretty(&request).map_err(|_| fatal(INVALID))?;
            drop(request);
            let frozen = HandoffRequest {
                grant, auth, capabilities: format!("{capabilities},{HANDOFF}"), body: Arc::new(body),
            };
            return self.send_handoff(frozen, None);
        }
        let post = self.post("/v1/mobile/turn", grant, auth);
        let response = match github {
            Some(login) => send_linked_turn(post, capabilities, login, request),
            None => post.header("X-Jcode-Capabilities", capabilities).send_json(request),
        };
        Ok(response.ok())
    }

    fn send_handoff(&self, request: HandoffRequest, receipt: Option<Uuid>) -> Result<Option<Response>> {
        let path = if receipt.is_some() { "/v1/mobile/resume" } else { "/v1/mobile/turn" };
        let mut post = self.post(path, request.grant.clone(), request.auth.clone())
            .header("X-Jcode-Capabilities", request.capabilities.as_str())
            .header("X-Jcode-Handoff", "v1")
            .header("Content-Type", "application/json; charset=utf-8");
        if let Some(id) = receipt {
            post = post.header("X-Jcode-Resume", sensitive(&id.to_string(), "")?);
        }
        // Park the frozen headers on the link *before* blocking on HTTP. A
        // concurrent Stop can drop them and late headers cannot restore them.
        let body = request.body.clone();
        let ready = self.current(|s| {
            if self.turn.cancelled.load(Ordering::Acquire) { return Ok(false); }
            s.handoff = Some(request);
            Ok(true)
        })?;
        if !ready { return Ok(None); }
        match post.send(body.as_slice()) {
            Ok(response) => Ok(Some(response)),
            Err(_) => self.current(|s| { s.handoff = None; Ok(None) }),
        }
    }

    fn post(&self, path: &str, grant: HeaderValue, auth: HeaderValue) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        let gateway = &self.link.gateway;
        gateway.agent.post(gateway.url(path))
            .header(GRANT, grant)
            .header("Authorization", auth)
            .header("X-Jcode-Turn-Id", self.turn.id.as_str())
            .header("X-Jcode-Stream-Turn", "1")
            .header("X-Jcode-Connection-Protocol", "2")
            // There is no overall time limit on a turn. The gateway sends a
            // comment heartbeat every 15s while a tool is running.
            .config()
            .timeout_global(None)
            .timeout_resolve(Some(Duration::from_secs(15)))
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_send_body(Some(Duration::from_secs(90)))
            .timeout_per_read(Some(Duration::from_secs(45)))
            .timeout_per_write(Some(Duration::from_secs(30)))
            .build()
    }

    fn read_leg(&mut self, response: Response) -> Result<Leg> {
        let status = response.status().as_u16();
        if status != 200 {
            if let Some(error) = http_rejection(response) {
                return Err(error);
            }
            if status >= 500 {
                return Ok(Leg::Uncertain);
            }
            return Err(turn_error(status));
        }
        if !response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|value| value.split(';').next() == Some("text/event-stream"))
        {
            return Ok(Leg::Uncertain);
        }
        self.turn.received(SSE_SILENCE);
        self.accept_submission()?;
        let mut reader = BufReader::new(response.into_body().into_reader());
        let mut line = Vec::new();
        let mut at_boundary = true;
        let mut pending = None;
        loop {
            self.current(|_| Ok(()))?;
            line.clear();
            if !matches!(reader.by_ref().take(LIMIT + 1).read_until(b'\n', &mut line), Ok(n) if n > 0 && n as u64 <= LIMIT)
                || !line.ends_with(b"\n")
            {
                return Ok(Leg::Uncertain);
            }
            // Comment heartbeats count even when there is no SDK event to show.
            self.turn.received(SSE_SILENCE);
            let blank = matches!(line.as_slice(), b"\n" | b"\r\n");
            if let Some(id) = pending {
                // A complete data line alone isn't a complete SSE event. A
                // second field, truncation or EOF cannot authorize a POST.
                return Ok(if blank { Leg::Handoff(id) } else { Leg::Uncertain });
            }
            let first = std::mem::replace(&mut at_boundary, blank);
            let Some(data) = line.strip_prefix(b"data:") else { continue };
            match serde_json::from_slice::<Frame>(data) {
                Ok(Frame::Progress(p)) => self.progress(p, false)?,
                Ok(Frame::End { status, body }) => {
                    if status == "200 OK" {
                        if first && let Some(id) = handoff_receipt(&body) {
                            pending = Some(id);
                            continue;
                        }
                        let Ok(reply) = serde_json::from_str(&body) else { return Ok(Leg::Uncertain) };
                        return self.complete(reply, false).map(Leg::Finished);
                    }
                    if status == "409 Conflict"
                        && body == "turn execution or persistence failed: turn explicitly cancelled"
                    {
                        return Ok(Leg::Finished(Finish::Interrupted));
                    }
                    if let Some(error) = gateway_rejection(&status, &body) {
                        return Err(error);
                    }
                    let code = status.split_whitespace().next().and_then(|code| code.parse().ok()).unwrap_or(0);
                    return Err(turn_error(code));
                }
                Err(_) => return Ok(Leg::Uncertain),
            }
        }
    }

    fn recover(&mut self) -> Result<Finish> {
        let gateway = &self.link.gateway;
        let url = gateway.url(&self.turn.path("result"));
        let mut failures = 0;
        loop {
            self.current(|_| Ok(()))?;
            let response = gateway.agent.get(&url)
                .header(GRANT, self.link.grant(false)?)
                .header("X-Jcode-Execution-Environments", "1")
                .header("X-Jcode-Serving-Model", "1")
                .header("X-Jcode-Session-Api-Cost", "1")
                .call();
            match response {
                Ok(r) if r.status() == 200 => return self.complete(read(r, 200, LIMIT)?, true),
                Ok(r) if r.status() == 202 => {
                    let progress = read(r, 202, LIMIT)?;
                    self.turn.received(RESULT_INTERVAL + HTTP_SILENCE);
                    // A decoded 202 for this exact turn proves a live inbox even
                    // if we lost the SSE headers. A final result alone does not.
                    self.accept_submission()?;
                    self.progress(progress, true)?;
                    failures = 0;
                }
                Ok(r) if r.status() == 404 && self.turn.cancelled.load(Ordering::Acquire) => {
                    return Ok(Finish::Interrupted);
                }
                Ok(r) if r.status() == 404 => return Err(fatal(UNCERTAIN)),
                Ok(r) if r.status().is_redirection() => return Err(fatal(INVALID)),
                _ => {
                    self.turn.interrupted();
                    failures += 1;
                    if failures >= 3 {
                        // Let Connection reauthenticate and reattach to this
                        // exact session. It does not retain the original prompt.
                        return Err(Error::new(ErrorKind::ConnectFailed, UNCERTAIN));
                    }
                }
            }
            std::thread::sleep(RESULT_INTERVAL);
        }
    }

    fn text(&mut self, text: String) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.display.segment.push_str(&text);
        self.push(ApiEvent::TextDelta { session_id: self.turn.session.clone(), message_id: None, text })
    }

    fn runtime_detail(&mut self, detail: Option<String>) -> Result<()> {
        if self.display.runtime != detail {
            self.push(ApiEvent::RuntimeCommandResult {
                session_id: self.turn.session.clone(),
                command: RuntimeCommand::Info,
                message: Default::default(),
                data: serde_json::json!({(RUNTIME_DETAIL): detail}),
            })?;
            self.display.runtime = detail;
        }
        Ok(())
    }

    fn update_display(&mut self, progress: &mut Progress) -> Result<()> {
        // A stale or invalid sequence must not rewind replaceable display
        // state, but cannot discard this frame's independent events or usage.
        if let Some(value) = &progress.seq {
            let Some(seq) = value.as_u64() else { return Ok(()) };
            if self.display.seq.is_some_and(|last| seq <= last) { return Ok(()); }
            self.display.seq = Some(seq);
        }
        self.current(|s| Ok(s.observe(std::mem::take(&mut progress.receipt))))?;
        if let Some(detail) = progress.runtime.take() {
            self.runtime_detail(Some(detail))?;
        }
        // The whole list (even []) supersedes a legacy selection. Old servers
        // still emit only execution_machine, and only during an active turn.
        if let Some(rows) = progress.execution_environments.take() {
            return self.current(|s| Ok(s.update_environments(rows)));
        }
        if let Some(active) = progress.sandbox_active && active != self.display.sandbox_active
            && self.current(|s| Ok(s.environments.is_none()))?
        {
            self.display.sandbox_active = active;
            self.push(ApiEvent::RuntimeCommandResult {
                session_id: self.turn.session.clone(),
                command: RuntimeCommand::Info,
                message: Default::default(),
                data: serde_json::json!({(SANDBOX_ACTIVE): active}),
            })?;
        }
        Ok(())
    }

    fn progress(&mut self, mut progress: Progress, snapshot: bool) -> Result<()> {
        self.update_display(&mut progress)?;
        // SSE frames are deltas. A result lookup instead includes every prior
        // event. The parallel text field is for old clients, not extra output.
        if self.display.seen == 0 && progress.events.is_empty() {
            let text = if snapshot {
                progress.text.strip_prefix(&self.display.legacy).unwrap_or_default()
            } else {
                &progress.text
            };
            self.display.legacy.push_str(text);
            self.text(text.into())?;
        }
        let skip = if snapshot { self.display.seen } else { 0 };
        for event in progress.events.into_iter().skip(skip) {
            self.display.seen += 1;
            self.event(event)?;
        }
        if progress.input_tokens.is_some() || progress.output_tokens.is_some() {
            self.push(ApiEvent::TokenUsage {
                session_id: self.turn.session.clone(),
                input: progress.input_tokens.unwrap_or_default(),
                output: progress.output_tokens.unwrap_or_default(),
                cache_read_input: None,
                cache_creation_input: None,
                effective_budget: None,
            })?;
        }
        Ok(())
    }

    fn event(&mut self, event: Event) -> Result<()> {
        use ApiEvent as E;
        let session_id = self.turn.session.clone();
        let d = &mut self.display;
        let event = match event {
            Event::Text { text } => {
                let skip = d.legacy.len().saturating_sub(d.event_text_len);
                d.event_text_len += text.len();
                return self.text(if skip == 0 { text } else { text.get(skip..).unwrap_or_default().into() });
            }
            Event::Reasoning { text } => E::ReasoningDelta { session_id, text },
            Event::ReasoningDone { duration_secs } => E::ReasoningDone { session_id, duration_secs },
            Event::ToolStart { id, name } => {
                d.segment.clear();
                d.latest.clone_from(&id);
                d.tools.insert(id.clone(), name.clone());
                E::ToolStart { session_id, call_id: id, name }
            }
            Event::ToolInput { id, delta } => E::ToolInputDelta {
                session_id,
                call_id: id.filter(|id| !id.is_empty()).unwrap_or_else(|| d.latest.clone()),
                delta,
            },
            Event::ToolExec { id } => {
                E::ToolExec { session_id, name: d.tools.get(&id).cloned().unwrap_or_default(), call_id: id }
            }
            Event::ToolDone { id, output, is_error } => {
                let name = d.tools.remove(&id).unwrap_or_default();
                // SSE carries read's receipt, not its attachment. This is a
                // hint to peek once after persistence, never a path to open.
                if !is_error && name.eq_ignore_ascii_case("read") && output.starts_with("Video: ")
                    && [" (video/mp4)", " (video/quicktime)", " (video/webm)"]
                        .iter().any(|suffix| output.trim_end().ends_with(suffix))
                {
                    d.video_reads.insert(id.clone());
                }
                E::ToolDone {
                    session_id, name, call_id: id,
                    output: if is_error { String::new() } else { output },
                    error: is_error.then(|| "Cloud tool failed.".into()),
                }
            }
            Event::Todos { payload } => {
                let Ok(state) = serde_json::from_str(&payload) else { return Ok(()) };
                E::TodoState { session_id, state }
            }
            Event::Interleaved { client_ids, display_role } => {
                d.segment.clear();
                E::SoftInterruptInjected {
                    session_id,
                    client_ids,
                    point: "D".into(),
                    tools_skipped: None,
                    display_role,
                }
            }
            Event::Retrying { attempt, max } => {
                E::ConnectionPhase { session_id, phase: format!("retrying ({attempt}/{max})") }
            }
            Event::RetryRollback => {
                if d.segment.is_empty() {
                    return Ok(());
                }
                d.segment.clear();
                E::TextReplace { session_id, message_id: None, text: String::new() }
            }
            Event::Unknown => return Ok(()),
        };
        self.push(event)
    }

    fn complete(&mut self, reply: Reply, lookup: bool) -> Result<Finish> {
        if reply.session_id != self.turn.session
            || (lookup && reply.turn_id.is_none())
            || reply.turn_id.as_ref().is_some_and(|id| id != &self.turn.id)
            || !self.current(|s| Ok(reply.tenant_id.as_ref().is_none_or(|tenant| tenant == &s.grant.tenant)))?
        {
            return Err(fatal(INVALID));
        }
        if lookup { self.turn.received(HTTP_SILENCE); }
        self.current(|s| {
            s.observe(reply.receipt);
            if let Some(rows) = reply.execution_environments { s.update_environments(rows); }
            Ok(())
        })?;
        let session_id = self.turn.session.clone();
        if let Some(tail) = reply.response.strip_prefix(&self.display.segment) {
            self.text(tail.into())?;
        } else if !reply.response.is_empty() && reply.response.trim() != self.display.segment.trim() {
            self.push(ApiEvent::TextReplace {
                session_id: session_id.clone(),
                message_id: None,
                text: reply.response,
            })?;
        }
        self.push(ApiEvent::TextDone { session_id, message_id: None })?;
        Ok(Finish::Complete)
    }

    fn finish(self, result: Result<Finish>) {
        let session_id = self.turn.session.clone();
        let reconnect = matches!(&result, Err(e) if e.kind == ErrorKind::ConnectFailed);
        let fetch_video = matches!(result, Ok(Finish::Complete)) && !self.display.video_reads.is_empty();
        let sent = self.current(|s| {
            s.active = None;
            // Don't let a pending snapshot resurrect busy after TurnDone.
            // The reducer also settles already-delivered rows on every exit.
            crate::environments::settle(&mut s.environments);
            let emit = |event| s.frames.send(ServerFrame::event(event)).map_err(|_| disconnected());
            match result {
                Ok(Finish::Complete) => {}
                Ok(Finish::Interrupted) => emit(ApiEvent::TurnStopped {
                    session_id: session_id.clone(),
                    reason: TurnStopReason::Interrupted,
                    message: "Interrupted".into(),
                    provider_stop_reason: None,
                })?,
                Err(error) => emit(error_event(error))?,
            }
            emit(ApiEvent::TurnDone { session_id, pending_soft_interrupts: None })?;
            Ok(s.generation)
        });
        if reconnect && sent.is_ok() {
            self.link.close();
        } else if fetch_video && let Ok(generation) = sent {
            self.deliver_videos(generation);
        }
    }

    // Already on the detached turn worker. A read-only snapshot failure does
    // not fail the completed turn. Ordinary history still works on reopen.
    fn deliver_videos(&self, generation: u64) {
        use jcode_sdk::api::RenderedImageAnchor;
        let request = ApiRequest::PeekSession { session_id: self.turn.session.clone(), limit: Some(100) };
        let Ok(ApiEvent::History { session_id, mut images, .. }) = self.link.metadata(&request) else { return };
        images.retain(|image| {
            matches!(image.media_type.as_str(), "video/mp4" | "video/quicktime" | "video/webm")
                && matches!(&image.anchor, Some(RenderedImageAnchor::ToolCall { id })
                    if self.display.video_reads.contains(id))
        });
        if images.is_empty() { return; }
        // Do not apply a late snapshot after Clear, reattach or another turn.
        let _ = self.link.state(|s| {
            if s.generation == generation && s.attached.as_ref() == Some(&session_id) {
                s.frames.send(ServerFrame::event(ApiEvent::SidePaneImages { session_id, images }))
                    .map_err(|_| disconnected())?;
            }
            Ok(())
        });
    }
}

// A plain proxy 502 is still ambiguous. Only a complete gateway rejection
// can bypass the read-only result lookup, never a prefix or a partial read.
fn http_rejection(mut response: Response) -> Option<Error> {
    let status = match response.status().as_u16() {
        400 => "400 Bad Request",
        409 => "409 Conflict",
        502 => "502 Bad Gateway",
        _ => return None,
    };
    if response.body().mime_type()? != "text/plain"
        || response.body().content_length().is_some_and(|size| size > REJECTION_LIMIT)
    {
        return None;
    }
    let body = response.body_mut().with_config().limit(REJECTION_LIMIT).read_to_vec().ok()?;
    gateway_rejection(status, std::str::from_utf8(&body).ok()?)
}

// SSE end frames carry the same body as plain HTTP. Match the whole reason:
// a provider quote or a committed-turn marker must not become a preflight error.
fn gateway_rejection(status: &str, body: &str) -> Option<Error> {
    const REFRESH: &str = "Jcode could not refresh the selected serverless login. Check /login or choose another account with /model.";
    const WORKER: &str = "Hosted video requires a compatible submitting worker. Upgrade your Jcode client and reconnect.";
    const VIDEO_SUFFIX: &str = ") does not accept video. Choose GPT-6.3 Astra or a video-capable Gemini or OpenRouter model, or remove the attachment.";
    if body.len() as u64 > REJECTION_LIMIT {
        return None;
    }
    let detail = body.strip_prefix("turn execution or persistence failed: ")?;
    if matches!(status, "400 Bad Request" | "502 Bad Gateway")
        && let Some(block) = provider_rejection(status, detail)
    {
        // The provider may have already run. This is a display-only Internal
        // error, never proof the local prompt is eligible for resubmission.
        return Some(fatal(block.detail()));
    }
    let message = match (status, detail) {
        ("409 Conflict", REFRESH) => LOGIN_REFRESH_FAILED,
        ("502 Bad Gateway", WORKER) => VIDEO_UNSUPPORTED,
        ("502 Bad Gateway", detail) => {
            let model = detail.strip_prefix("The selected model or route (")?.strip_suffix(VIDEO_SUFFIX)?;
            if model.is_empty() || !model.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:/@+".contains(&b)) {
                return None;
            }
            VIDEO_UNSUPPORTED
        }
        _ => return None,
    };
    Some(Error::new(ErrorKind::Harness(ErrorCode::InvalidRequest), message))
}

// The general display classifier also understands quoted transport wrappers.
// Only a single top-level gateway reason can end a 502 without a result lookup.
fn provider_rejection(status: &str, detail: &str) -> Option<ProviderBlock> {
    if detail.trim() != detail || detail.chars().any(char::is_control) {
        return None;
    }
    let screened = status == "400 Bad Request"
        && detail.starts_with("The model provider rejected the input during content safety screening (HTTP ");
    if !screened {
        let (header, reason) = detail.split_once(": ")?;
        let code = header.strip_prefix("invalid_request (")
            .or_else(|| header.strip_prefix("invalid_request_error ("))
            .and_then(|code| code.strip_suffix(')')).unwrap_or(header);
        if code.is_empty() || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            || reason.is_empty() || reason.trim_start() != reason
        {
            return None;
        }
    }
    ProviderBlock::from_error(detail)
}

fn turn_error(status: u16) -> Error {
    fatal(match status {
        400 => "The serverless runtime rejected this message.",
        401 | 403 => "Cloud authorization failed. Reconnect before sending again.",
        402 | 429 => "Cloud usage limit reached. Check usage before sending again.",
        409 => "Cloud turn conflict. Check the transcript before resending.",
        413 => "Cloud message or attachment is too large.",
        426 => "Update Jcode Mobile through your app store or TestFlight, then reconnect. Check the transcript before resending.",
        _ => "Cloud turn failed. Check the transcript before resending.",
    })
}

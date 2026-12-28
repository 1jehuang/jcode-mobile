//! Account-scoped synced transcript browsing and explicit local-to-cloud continuation.
use crate::cloud::{Account, CLIENT_NAME};
use crate::timing::optional_start_ms as optional_event_ms;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU16;
use std::sync::OnceLock;
use std::time::Instant;

#[cfg(test)]
#[path = "mobile_sync_http_tests.rs"]
mod http_tests;

#[cfg(test)]
#[path = "mobile_live_tests.rs"]
mod live_tests;

#[path = "mobile_sync_window.rs"]
mod window;
pub use window::{
    PriorPrompt, TranscriptWindow, preview_window, read_transcript_window, transcript_window,
};

pub const SYNC_UNAVAILABLE: &str = "Synced sessions are not available on this server yet";

/// Evidence from a read, without account, session or server-provided text.
/// Never use a failed read to infer whether a command was delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Unreachable,
    Timeout,
    Unauthorized,
    Forbidden,
    Missing,
    Unsupported,
    RateLimited,
    Server,
    Invalid,
}

impl ReadFailure {
    fn http(status: u16, operation: &str) -> Self {
        match status {
            401 => Self::Unauthorized,
            402 | 403 => Self::Forbidden,
            // A collection request identifies no individual resource to be missing.
            404 if matches!(operation, "list" | "commands") => Self::Unsupported,
            404 => Self::Missing,
            405 | 501 => Self::Unsupported,
            408 | 504 => Self::Timeout,
            429 => Self::RateLimited,
            500..=599 => Self::Server,
            _ => Self::Invalid,
        }
    }

    fn transport(error: ureq::Error) -> Self {
        use std::io::ErrorKind::{TimedOut, WouldBlock};
        // Streaming JSON can wrap a body timeout or disconnect in serde's I/O error.
        let error = match error {
            ureq::Error::Json(e) if e.is_io() => std::io::Error::from(e).into(),
            other => other,
        };
        match error {
            ureq::Error::Timeout(_) => Self::Timeout,
            ureq::Error::Io(e) if matches!(e.kind(), TimedOut | WouldBlock) => Self::Timeout,
            ureq::Error::Io(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::Tls(_)
            | ureq::Error::Rustls(_) => Self::Unreachable,
            _ => Self::Invalid,
        }
    }
}

// Keep the legacy error message separate from the evidence, including when
// following additional pages on a server without the window protocol.
struct SyncError {
    failure: ReadFailure,
    message: String,
}

impl From<String> for SyncError {
    fn from(message: String) -> Self {
        Self {
            failure: ReadFailure::Invalid,
            message,
        }
    }
}

impl From<&str> for SyncError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<SyncError> for String {
    fn from(error: SyncError) -> Self {
        error.message
    }
}

fn agent() -> &'static ureq::Agent {
    // The agent stores no account headers or transcript results. Its transport
    // pool is origin-scoped, while every request sets its own bearer credential.
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .user_agent(CLIENT_NAME)
            .build()
            .into()
    })
}

struct RequestTiming {
    operation: &'static str,
    started: Instant,
    outcome: &'static str,
}

impl Drop for RequestTiming {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        crate::diagnostics::record(
            &format!("mobile sync {} {}", self.operation, self.outcome),
            Some(elapsed),
        );
        // Fixed operation labels only. Never include keys, URLs, IDs or bodies.
        eprintln!(
            "[CLOUD_TIMING] stage=mobile_sync_request operation={} outcome={} duration_ms={:.3}",
            self.operation,
            self.outcome,
            elapsed.as_secs_f64() * 1000.0
        );
    }
}

/// One-based ordinals within a computer's current niri layout. These are
/// positions, not persistent window, monitor or workspace identifiers.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub struct SessionLayout {
    pub output: NonZeroU16,
    pub workspace: NonZeroU16,
    pub column: NonZeroU16,
    pub row: NonZeroU16,
    pub focused: bool,
    pub active: bool,
    /// Last actual window focus, not the time of a layout refresh. A browser
    /// may be foreground now while this is still the most recent Jcode window.
    #[serde(default, deserialize_with = "optional_event_ms")]
    pub focused_at_ms: Option<u64>,
}

// A bad or newer layout must not make the entire session list unreadable.
fn optional_layout<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SessionLayout>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Object(_) => serde_json::from_value(value).ok(),
        _ => None,
    })
}

/// Per-session display facts. A computer can run a serverless agent and its
/// commands may execute on another machine. Neither follows from `source`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct LiveContext {
    /// An opaque generation for the currently attached, idle computer views.
    /// Not a window ID or a permission to start, stop or archive a session.
    #[serde(default, deserialize_with = "optional_close_token")]
    close_token: Option<String>,
    /// The live receiver can start idle sessions beside this conversation.
    #[serde(default)]
    pub session_actions: bool,
    /// The live receiver downloads uploaded videos, so they skip the 1 MiB row budget.
    #[serde(default)]
    pub attachment_refs: bool,
    pub runtime: Option<String>,
    pub execution_machine: Option<String>,
    /// Live, display-only serverless activity. Never infer usage from the host.
    #[serde(default, deserialize_with = "crate::environments::snapshot")]
    pub execution_environments: Option<Vec<crate::ExecutionEnvironment>>,
    pub model: Option<String>,
    #[serde(default, deserialize_with = "crate::serving::optional_provider")]
    pub provider: Option<String>,
    #[serde(default, deserialize_with = "crate::serving::optional_cost")]
    pub session_api_cost: Option<crate::SessionApiCost>,
    pub account_masked_email: Option<String>,
    pub auth_method: Option<String>,
    pub repo: Option<String>,
    #[serde(default, deserialize_with = "optional_git")]
    pub git: Option<GitSummary>,
    #[serde(default, deserialize_with = "crate::account_usage::live_rows")]
    pub account_usage: Vec<crate::account_usage::AccountUsageRow>,
}

fn optional_close_token<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let token = serde_json::Value::deserialize(d)?;
    Ok(token.as_str().filter(|s| {
        s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    }).map(str::to_owned))
}

/// Display facts, never a directory to inspect on the phone or Cloud VM.
/// `changed` excludes untracked entries. Unknown line counts are not zeroes.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct GitSummary {
    pub branch: String,
    pub changed: u32,
    pub untracked: u32,
    pub ahead: u32,
    pub behind: u32,
    pub head: Option<String>,
    pub added: Option<u64>,
    pub removed: Option<u64>,
    /// Read via `SyncedSession::live_git` only, never inferred from edit stats.
    #[serde(default, deserialize_with = "live_commits")]
    pub commits: Option<Vec<crate::git_info::RecentCommit>>,
}

fn live_commits<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<crate::git_info::RecentCommit>>, D::Error> {
    Ok(crate::git_info::commit_rows(serde_json::Value::deserialize(d)?, true))
}

fn optional_git<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<GitSummary>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let Ok(mut git) = serde_json::from_value::<GitSummary>(value) else { return Ok(None) };
    let branch = &git.branch;
    if branch.is_empty() || branch.len() > 128 || branch.starts_with(['/', '.'])
        || branch.contains(['@', '\\', ':', '=', '?']) || branch.contains("..") || branch.contains("//")
        || branch.chars().any(|c| c.is_control() || c.is_whitespace())
        || branch.to_ascii_lowercase().split('/').any(|part| {
            ["sk-", "jck_", "ghp_", "github_pat_"].iter().any(|prefix| part.starts_with(prefix))
        })
    {
        return Ok(None);
    }
    git.head = git.head.filter(|s| (7..=12).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    git.commits = git.commits.filter(|rows| {
        rows.first().is_some_and(|row| git.head.as_ref() == Some(&row.hash))
    });
    if !matches!((git.added, git.removed), (Some(a), Some(r)) if a <= u32::MAX as u64 && r <= u32::MAX as u64) {
        git.added = None;
        git.removed = None;
    }
    Ok(Some(git))
}

// Ignore malformed optional data rather than losing an entire session list.
fn optional_context<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<LiveContext>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

// These are hints, never a grant. Preserve legacy browsing on a missing,
// malformed or newer field without turning an unknown value into permission.
fn optional_runtime<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(match value.as_str() {
        Some(name @ ("local" | "serverless")) => Some(name.to_owned()),
        _ => None,
    })
}

fn optional_pending<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool())
}

pub(crate) fn native_session_id(id: &str) -> bool {
    id.strip_prefix("session_").is_some_and(|suffix| !suffix.is_empty())
        && !crate::execution::is_execution_session(id)
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Keep the plan, progress and items in the same comparison key. Metadata-only polls
/// and parked tabs compare `todos` even when the transcript hasn't changed.
fn synced_todos<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    use serde_json::{Map, Value};
    let mut fields = Map::<String, Value>::deserialize(deserializer)?;
    let Some(todos) = fields.remove("todos").filter(|v| !v.is_null()) else { return Ok(None) };
    if todos.is_array() {
        let mut snapshot = Map::new();
        if let Some(plan) = fields.remove("todo_plan").or_else(|| fields.remove("plan")) {
            snapshot.insert("plan".into(), plan);
        }
        if let Some(progress) = fields.remove("todo_progress").filter(|v| !v.is_null()) {
            snapshot.insert("todo_progress".into(), progress);
        }
        if !snapshot.is_empty() {
            snapshot.insert("todos".into(), todos);
            return Ok(Some(Value::Object(snapshot)));
        }
    }
    Ok(Some(todos))
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyncedSession {
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub busy: bool,
    pub session_id: String,
    pub title: Option<String>,
    pub source: String,
    /// Durable routing hint, independent of the computer's expiring live context.
    #[serde(default, deserialize_with = "optional_runtime")]
    pub runtime: Option<String>,
    /// Only a fresh single-session read can rule out unconfirmed relay delivery.
    #[serde(default, deserialize_with = "optional_pending")]
    pub pending_delivery: Option<bool>,
    pub host: Option<String>,
    pub model: Option<String>,
    #[serde(default, deserialize_with = "optional_context")]
    pub context: Option<LiveContext>,
    #[serde(default, deserialize_with = "optional_layout")]
    layout: Option<SessionLayout>,
    #[serde(default, deserialize_with = "optional_event_ms")]
    window_closed_at_ms: Option<u64>,
    pub last_message_preview: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub updated_at_ms: Option<i64>,
    /// Uploaded messages, unlike `transcript_bytes` which includes metadata.
    /// Older servers may not report a count.
    #[serde(default)]
    pub message_count: Option<u64>,
    #[serde(default)]
    pub transcript_bytes: Option<u64>,
    /// Cumulative built-in edit counters reported by the computer.
    #[serde(default)]
    pub edit_stats: Option<SyncedEditStats>,
    /// The computer's raw todo items or a snapshot containing items and plan.
    #[serde(flatten, deserialize_with = "synced_todos")]
    pub todos: Option<serde_json::Value>,
}

impl SyncedSession {
    pub fn native_serverless(&self) -> bool {
        self.source == "local" && self.runtime.as_deref() == Some("serverless")
            && native_session_id(&self.session_id)
    }

    /// For display only. Never use a list row or parked tab to authorize a turn.
    pub fn offline_for_native(&self) -> bool {
        self.native_serverless() && !self.live && !self.busy && self.pending_delivery == Some(false)
    }

    /// A legacy host is a source label, not proof that any tool ran there.
    pub fn live_environments(&self) -> Option<&[crate::ExecutionEnvironment]> {
        let context = self.context.as_ref()?;
        if !self.can_message() || self.session_id.trim().is_empty() || context.runtime.as_deref() != Some("serverless") {
            return None;
        }
        context.execution_environments.as_deref()
    }

    /// Historical sessions, other executors and old agents have no live Git
    /// state. Never substitute cumulative session edits or a Cloud checkout.
    pub fn live_git(&self) -> Option<&GitSummary> {
        let context = self.context.as_ref()?;
        let executor = context.execution_machine.as_deref()?;
        if !self.can_message() || self.session_id.trim().is_empty()
            || executor.trim().is_empty() || context.repo.as_deref()?.trim().is_empty()
            || !self.host.as_deref()?.eq_ignore_ascii_case(executor)
        {
            return None;
        }
        context.git.as_ref()
    }

    /// An uploaded metadata record (even a large one) isn't a conversation.
    /// Never require preview text: tool-only and image-only messages count too.
    pub fn has_history(&self) -> bool {
        match self.message_count {
            Some(count) => count > 0,
            None => self.transcript_bytes != Some(0)
                || self.last_message_preview.as_deref().is_some_and(|p| !p.trim().is_empty()),
        }
    }

    /// Only live local presence can place a tab or influence launch focus.
    pub fn live_layout(&self) -> Option<SessionLayout> {
        self.layout
            .filter(|_| self.can_message() && !self.session_id.trim().is_empty())
    }

    /// Missing rows, expired heartbeats and missing layout are not closes.
    pub fn window_closed_at_ms(&self) -> Option<u64> {
        self.window_closed_at_ms.filter(|_| {
            self.can_transfer() && !self.live && !self.busy && self.layout.is_none()
                && !self.session_id.trim().is_empty()
        })
    }

    /// Whole-plan counts, excluding cancellations. A projected window must
    /// fit both counts and agree on whether any open work remains.
    pub fn todo_progress(&self) -> Option<(usize, usize)> {
        let snapshot = self.todos.as_ref()?;
        let progress = snapshot.get("todo_progress")?;
        let done = usize::try_from(progress["done"].as_u64()?).ok()?;
        let total = usize::try_from(progress["total"].as_u64()?).ok()?;
        let open = total.checked_sub(done)?;
        let mut shown_done = 0;
        let mut shown_open = 0;
        for item in snapshot["todos"].as_array()? {
            match jcode_sdk::todo::canonical_todo_status(item["status"].as_str()?) {
                Some("completed") => shown_done += 1,
                Some("cancelled") => (),
                _ => shown_open += 1,
            }
        }
        (shown_done <= done && shown_open <= open && (shown_open == 0) == (open == 0)
            && (total == 0 || shown_done + shown_open > 0)).then_some((done, total))
    }

    /// Todo snapshot reported by the computer, if any.
    pub fn todo_snapshot(&self) -> Option<jcode_sdk::todo::TodoSnapshot> {
        let mut wrapped = match self.todos.as_ref()? {
            items if items.is_array() => serde_json::json!({ "todos": items }),
            snapshot if snapshot["todos"].is_array() => snapshot.clone(),
            _ => return None,
        };
        // Optional plan metadata must never make the server's items disappear.
        let plan = wrapped.as_object_mut()?.remove("plan");
        let mut snapshot = crate::todos::deserialize_optional_snapshot(wrapped).ok()??;
        if let Some(plan) = plan {
            snapshot.plan = serde_json::from_value(plan.clone()).unwrap_or_else(|_| {
                let mut parsed = jcode_sdk::todo::TodoPlan::default();
                crate::todos::apply_plan_patch(&mut parsed, &plan);
                parsed
            });
            // The todo tool uses empty text to clear intent. An explicitly
            // empty plan is not a legacy item-only row eligible for replay.
            if snapshot.plan == jcode_sdk::todo::TodoPlan::default() {
                snapshot.plan.user_intention = Some(String::new());
            }
        }
        Some(snapshot)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct SyncedEditStats {
    pub added: u64,
    pub removed: u64,
    #[serde(default)]
    pub approximate: bool,
}

/// A read-only account-scoped transcript, in ascending message sequence order.
#[derive(Clone, Debug)]
pub struct SyncedTranscript {
    pub session: SyncedSession,
    pub messages: Vec<SyncedMessage>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyncedMessage {
    pub seq: u64,
    pub role: String,
    /// The sync API calls this field `text`.
    #[serde(rename = "text")]
    pub content: String,
    pub created_at: Option<String>,
    /// Inline bytes from the owning computer, never a computer-local path.
    #[serde(default)]
    pub images: Vec<SyncedImage>,
    /// Visible prose only, excluding legacy flattened tool summaries. No reasoning.
    #[serde(default)]
    pub display_text: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<SyncedToolCall>,
    #[serde(default)]
    pub tool_results: Vec<SyncedToolResult>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyncedToolCall {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyncedToolResult {
    pub tool_use_id: String,
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyncedImage {
    pub media_type: String,
    pub data: String,
}

#[derive(Deserialize)]
struct TranscriptPage {
    session: SyncedSession,
    messages: Vec<SyncedMessage>,
    more: bool,
}

fn transcript_path(id: &str) -> Result<String, String> {
    // Match the server's ID grammar, also rejecting URL dot-segment aliases.
    if id.is_empty()
        || id.len() > 128
        || matches!(id, "." | "..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    {
        return Err("Invalid synced session id".into());
    }
    // Encode even the allowed ':' so the ID remains a single URL path segment.
    Ok(format!("/mobile/sessions/{}", id.replace(':', "%3A")))
}

/// Read one synced session's metadata without fetching the full transcript.
pub fn lookup(account: &Account, id: &str) -> Result<SyncedSession, String> {
    fetch_metadata(account, id).map_err(Into::into)
}

/// Read and verify one session's metadata without fetching history.
pub fn read_lookup(account: &Account, id: &str) -> Result<SyncedSession, ReadFailure> {
    fetch_metadata(account, id).map_err(|e| e.failure)
}

fn fetch_metadata(account: &Account, id: &str) -> Result<SyncedSession, SyncError> {
    let path = transcript_path(id)?;
    let value = request(
        account,
        "lookup",
        &format!("{path}?metadata=1&limit=1&after_seq=-1"),
        None,
    )?;
    parse_metadata(value, id).map_err(Into::into)
}

fn parse_metadata(value: serde_json::Value, id: &str) -> Result<SyncedSession, String> {
    #[derive(Deserialize)]
    struct Metadata {
        session: SyncedSession,
    }
    let Metadata { session } = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if session.session_id != id {
        return Err("Synced transcript returned a different session".into());
    }
    Ok(session)
}

/// Only a verified newest window can replace the initial history request.
/// An older server, a parked draft, or a child still awaiting its first
/// heartbeat returns metadata. A legacy first page is never a newest window.
#[derive(Debug)]
pub enum ComputerOpen {
    Metadata(SyncedSession),
    Window(TranscriptWindow),
}

/// Read the destination of an already acknowledged action. `None` means
/// the upload has not arrived yet, or a transient GET failure. Auth errors,
/// invalid replies and changed computers must not turn into a minute of polls.
pub fn probe_computer_open(
    account: &Account,
    id: &str,
    foreground: bool,
) -> Result<Option<ComputerOpen>, String> {
    let path = transcript_path(id)?;
    let opt_in = if foreground { "&live_tail=1&prompt_hint=1" } else { "" };
    let mut timing = RequestTiming {
        operation: if foreground { "live_tail" } else { "lookup" },
        started: Instant::now(),
        outcome: "transport_error",
    };
    let result = request_timed(
        account,
        &format!("{path}?metadata=1&limit=1&after_seq=-1{opt_in}"),
        None,
        &mut timing,
    );
    let transient = matches!(
        timing.outcome,
        "session_missing" | "transport_error" | "server_error" | "rate_limited"
    );
    drop(timing);
    let value = match result {
        Err(_) if transient => return Ok(None),
        other => other?,
    };
    if foreground && value.get("revision").is_some() {
        window::parse_window(value, id, None, None).map(|window| Some(ComputerOpen::Window(window)))
    } else {
        parse_metadata(value, id).map(|session| Some(ComputerOpen::Metadata(session)))
    }
}

/// Fetch every page using only this account's bearer credentials. This never
/// wakes a cloud host, issues a command, or continues the synced session.
pub fn transcript(account: &Account, id: &str) -> Result<SyncedTranscript, String> {
    let path = transcript_path(id)?;
    read_transcript(account, id, &path, None).map_err(Into::into)
}

fn read_transcript(
    account: &Account,
    id: &str,
    path: &str,
    mut first: Option<serde_json::Value>,
) -> Result<SyncedTranscript, SyncError> {
    let mut messages = Vec::new();
    let mut after_seq: i64 = -1;
    loop {
        let value = match first.take() {
            Some(value) => value,
            None => request(
                account,
                "transcript",
                &format!("{path}?after_seq={after_seq}"),
                None,
            )?,
        };
        let page: TranscriptPage = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if page.session.session_id != id {
            return Err("Synced transcript returned a different session".into());
        }
        let previous = after_seq;
        for message in page.messages {
            let seq = i64::try_from(message.seq)
                .map_err(|_| "Invalid synced message sequence".to_string())?;
            if seq <= after_seq {
                return Err("Synced transcript pagination did not advance".into());
            }
            after_seq = seq;
            messages.push(message);
        }
        if !page.more {
            return Ok(SyncedTranscript {
                session: page.session,
                messages,
            });
        }
        if after_seq == previous {
            return Err("Synced transcript pagination did not advance".into());
        }
    }
}

impl SyncedSession {
    /// Capture the generation at the gesture, never look it up after closing.
    pub fn view_close(&self, requested_at_ms: u64) -> Option<ViewClose> {
        if !self.can_message() || self.busy || self.pending_delivery == Some(true)
            || self.host.as_deref()?.trim().is_empty() || requested_at_ms == 0
        {
            return None;
        }
        transcript_path(&self.session_id).ok()?;
        Some(ViewClose {
            session_id: self.session_id.clone(),
            close_token: self.context.as_ref()?.close_token.clone()?,
            requested_at_ms,
        })
    }

    pub fn supports_session_actions(&self) -> bool {
        self.can_message() && self.context.as_ref().is_some_and(|c| c.session_actions)
    }

    pub fn supports_large_videos(&self) -> bool {
        self.can_message() && self.context.as_ref().is_some_and(|c| c.attachment_refs)
    }

    pub fn can_message(&self) -> bool {
        self.source == "local" && self.live
    }
    pub fn can_transfer(&self) -> bool {
        self.source == "local"
    }
    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.session_id)
    }
    pub fn display_title(&self) -> String {
        if let Some(t) = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            return t.to_string();
        }
        // `session_<name>_<millis>[_<hex>]` -> "Name", matching sidebar::session_title.
        self.session_id
            .strip_prefix("session_")
            .and_then(|rest| rest.split('_').next())
            .filter(|name| !name.is_empty())
            .map(|name| {
                let mut c = name.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            })
            .unwrap_or_else(|| self.session_id.clone())
    }
}

/// A single, best-effort control request, not a message or a session shortcut.
pub struct ViewClose {
    session_id: String,
    close_token: String,
    requested_at_ms: u64,
}

impl ViewClose {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// A receipt only confirms acceptance. Never retry an ambiguous write or
    /// navigate to the result: a view with unsent input may decline the close.
    pub fn submit(self, account: &Account) -> Result<(), String> {
        let body = serde_json::json!({
            "kind":"local_close", "session_id":self.session_id,
            "close_token":self.close_token, "requested_at_ms":self.requested_at_ms,
        });
        let value = request(account, "view_close", "/mobile/commands", Some(body))?;
        let receipt = &value["command"];
        validate_command_id(receipt["command_id"].as_str().unwrap_or_default())?;
        if receipt["kind"] != "local_close" || receipt["target"] != "local"
            || receipt["session_id"] != self.session_id
            || !matches!(receipt["status"].as_str(), Some("queued" | "running" | "done"))
        {
            return Err("Computer did not accept this view close".into());
        }
        Ok(())
    }
}

/// Resolved on the computer that owns the source, never from a phone-supplied
/// path. Older servers reject these kinds rather than treating them as prompts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionShortcut {
    Repo,
    Home,
    Fork,
}

impl SessionShortcut {
    fn kind(self) -> &'static str {
        match self {
            Self::Repo => "local_repo",
            Self::Home => "local_home",
            Self::Fork => "local_fork",
        }
    }

    pub fn start_on_computer(
        self,
        account: &Account,
        source: &SyncedSession,
    ) -> Result<Command, String> {
        if !source.supports_session_actions() {
            return Err("This computer isn't accepting new sessions".into());
        }
        transcript_path(&source.session_id)?;
        let body = serde_json::json!({"kind": self.kind(), "session_id": source.session_id});
        let mut value = request(account, "session_action", "/mobile/commands", Some(body))?;
        let command: Command =
            serde_json::from_value(value["command"].take()).map_err(|e| e.to_string())?;
        validate_command_id(&command.command_id)?;
        self.destination(&source.session_id, &command)?;
        Ok(command)
    }

    pub fn destination(self, source: &str, command: &Command) -> Result<Option<String>, String> {
        if command.kind != self.kind() || command.session_id.as_deref() != Some(source) {
            return Err("Computer returned a different session or action".into());
        }
        match command.status.as_str() {
            "queued" | "running" => Ok(None),
            "done" => command
                .result_session_id
                .as_ref()
                .filter(|id| id.as_str() != source && transcript_path(id).is_ok())
                .cloned()
                .map(Some)
                .ok_or_else(|| "Computer did not return a new session".into()),
            "failed" => Err(command
                .error
                .clone()
                .unwrap_or_else(|| "Could not start session".into())),
            _ => Err("Unknown computer session status".into()),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Command {
    pub command_id: String,
    pub kind: String,
    pub session_id: Option<String>,
    pub status: String,
    pub result_session_id: Option<String>,
    pub error: Option<String>,
}

impl Command {
    /// Local completion never navigates or requires a new cloud session.
    pub fn message_complete(&self, session: &str) -> Result<bool, String> {
        if self.kind != "message" || self.session_id.as_deref() != Some(session) {
            return Err("Message command returned a different session or kind".into());
        }
        match self.status.as_str() {
            "done" => Ok(true),
            "queued" | "running" => Ok(false),
            "failed" => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Computer message failed".into())),
            _ => Err("Unknown message command status".into()),
        }
    }
    /// Never navigate to the original local transcript or a missing result.
    pub fn destination(&self, source: &str) -> Result<Option<String>, String> {
        if self.kind != "transfer" || self.session_id.as_deref() != Some(source) {
            return Err("Transfer command returned a different session or kind".into());
        }
        match self.status.as_str() {
            "done" => self
                .result_session_id
                .as_ref()
                .filter(|id| id.as_str() != source && transcript_path(id).is_ok())
                .cloned()
                .map(Some)
                .ok_or_else(|| "Transfer completed without a new cloud session".into()),
            "failed" => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Cloud continuation failed".into())),
            "queued" | "running" => Ok(None),
            _ => Err("Unknown cloud command status".into()),
        }
    }
}

#[derive(Serialize)]
struct Transfer<'a> {
    kind: &'static str,
    session_id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    explicit_copy: Option<bool>,
}

fn transfer_body<'a>(session: &'a SyncedSession, text: &'a str, explicit: bool) -> Result<Transfer<'a>, String> {
    if !session.can_transfer() {
        return Err("Only local synced sessions can be transferred".into());
    }
    if !explicit && session.runtime.as_deref() == Some("serverless") {
        return Err("Choose to make a separate copy of this serverless chat.".into());
    }
    transcript_path(&session.session_id)?;
    if text.trim().is_empty() {
        return Err("Enter a message to continue in cloud".into());
    }
    Ok(Transfer {
        kind: "transfer",
        session_id: &session.session_id,
        text: text.trim(),
        explicit_copy: explicit.then_some(true),
    })
}

fn request(
    account: &Account,
    operation: &'static str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, SyncError> {
    let mut timing = RequestTiming {
        operation,
        started: Instant::now(),
        outcome: "transport_error",
    };
    request_timed(account, path, body, &mut timing)
}

fn request_timed(
    account: &Account,
    path: &str,
    body: Option<serde_json::Value>,
    timing: &mut RequestTiming,
) -> Result<serde_json::Value, SyncError> {
    request_with_disposition(account, path, body, timing, &mut false)
}

fn request_with_disposition(
    account: &Account,
    path: &str,
    body: Option<serde_json::Value>,
    timing: &mut RequestTiming,
    rejected: &mut bool,
) -> Result<serde_json::Value, SyncError> {
    let url = format!("{}{path}", account.api_base.trim_end_matches('/'));
    let agent = agent();
    let auth = crate::execution::bearer(&account.api_key).map_err(|_| "Invalid account credential")?;
    let mut response = match body {
        Some(body) => agent
            .post(&url)
            .header("Authorization", auth)
            .header("Cache-Control", "no-store")
            .send_json(body),
        None => agent.get(&url).header("Authorization", auth).header("Cache-Control", "no-store").call(),
    }
    .map_err(|e| SyncError {
        failure: ReadFailure::transport(e),
        message: "Could not reach mobile sync".into(),
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) && status < 400 {
        return Err("Unexpected mobile sync response".into());
    }
    // Set the HTTP class before reading the body, including HTML/empty errors.
    timing.outcome = match status {
        401 => "unauthorized",
        403 => "forbidden",
        404 => "session_missing",
        413 => "payload_too_large",
        429 => "rate_limited",
        500..=599 => "server_error",
        400..=499 => "http_error",
        _ => "invalid_json",
    };
    let failure = ReadFailure::http(status, timing.operation);
    let value: serde_json::Value = response.body_mut().read_json().map_err(|e| SyncError {
        message: e.to_string(),
        failure: if status >= 400 {
            failure
        } else {
            ReadFailure::transport(e)
        },
    })?;
    // Only a structured rejection before enqueue is safe to classify as not
    // sent. A timeout, truncated response or server fault can follow a commit.
    *rejected = matches!(status, 400..=404 | 409 | 413 | 422 | 429)
        && value["error"]["code"].is_string();
    // Preserve the legacy availability notice, never classify reads by this text.
    if status == 404
        && value["error"]["code"] == "not_found"
        && value["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("no route for "))
    {
        timing.outcome = "unavailable";
        return Err(SyncError {
            failure,
            message: SYNC_UNAVAILABLE.into(),
        });
    }
    if status >= 400 {
        return Err(SyncError {
            failure,
            message: value["error"]["message"]
                .as_str()
                .unwrap_or("Mobile sync request failed")
                .into(),
        });
    }
    timing.outcome = "success";
    if let Some(field) = match timing.operation {
        "list" => Some("sessions"),
        "commands" => Some("commands"),
        _ => None,
    } {
        timing.outcome = match value[field].as_array() {
            Some(rows) if rows.is_empty() => "success_empty",
            Some(_) => "success_nonempty",
            None => "invalid_response",
        };
    }
    Ok(value)
}

pub fn list(account: &Account) -> Result<Vec<SyncedSession>, String> {
    fetch_list(account).map_err(Into::into)
}

/// Read the account's inventory, preserving an empty successful result.
pub fn read_list(account: &Account) -> Result<Vec<SyncedSession>, ReadFailure> {
    fetch_list(account).map_err(|e| e.failure)
}

fn fetch_list(account: &Account) -> Result<Vec<SyncedSession>, SyncError> {
    let value = request(
        account,
        "list",
        "/mobile/sessions?limit=500&include_live=1",
        None,
    )?;
    inventory_rows(value, "sessions")
}

fn inventory_rows<T: serde::de::DeserializeOwned>(
    mut value: serde_json::Value,
    field: &str,
) -> Result<Vec<T>, SyncError> {
    // Mutable string indexing would panic on a non-object reply. Missing or
    // malformed rows are invalid, not evidence of a successful empty list.
    let rows = value
        .get_mut(field)
        .map(serde_json::Value::take)
        .unwrap_or(serde_json::Value::Null);
    serde_json::from_value(rows).map_err(|e| e.to_string().into())
}

/// Legacy continuation. A stale or unknown row never opts in to a serverless copy.
pub fn transfer(account: &Account, session: &SyncedSession, text: &str) -> Result<Command, String> {
    enqueue_transfer(account, session, text, false)
}

/// A new, independent conversation, only after an explicit user action.
pub fn explicit_copy(account: &Account, session: &SyncedSession, text: &str) -> Result<Command, String> {
    enqueue_transfer(account, session, text, true)
}

fn enqueue_transfer(account: &Account, session: &SyncedSession, text: &str, explicit: bool) -> Result<Command, String> {
    let body = serde_json::to_value(transfer_body(session, text, explicit)?).map_err(|e| e.to_string())?;
    let value = request(account, "transfer", "/mobile/commands", Some(body))?;
    let command: Command =
        serde_json::from_value(value["command"].clone()).map_err(|e| e.to_string())?;
    validate_command_id(&command.command_id)?;
    // A receipt for another operation must never clear this draft or navigate.
    if command.kind != "transfer" || command.session_id.as_deref() != Some(&session.session_id) {
        return Err("Transfer command returned a different session or kind".into());
    }
    if !matches!(
        command.status.as_str(),
        "queued" | "running" | "done" | "failed"
    ) {
        return Err("Unknown cloud command status".into());
    }
    Ok(command)
}

pub fn message(account: &Account, session: &SyncedSession, text: &str) -> Result<Command, String> {
    message_with_images(account, session, text, &[])
}

/// Total decoded attachment bytes that fit inline in one synced command.
/// The relay stores a command in one database row, which caps its size.
pub const MAX_ATTACHMENT_BYTES: usize = 1024 * 1024;

/// Keep base64 command data below the synced store's per-row budget.
///
/// With `large_videos`, each video is uploaded on its own under the usual
/// per-clip limit, and only the other attachments share the row.
pub fn validate_message_images(images: &[crate::SessionImage], large_videos: bool) -> Result<(), String> {
    if images.len() > 4 {
        return Err("Attach up to four items per message".into());
    }
    crate::session::validate_file_budget(images)?;
    let mut total = 0usize;
    for image in images {
        image.validate_attachment()?;
        if large_videos && image.is_video() {
            continue;
        }
        total = total.saturating_add(image.bytes.len());
        if total > MAX_ATTACHMENT_BYTES {
            return Err("Computer sync allows 1 MiB of attachments per message.".into());
        }
    }
    Ok(())
}

/// Submit attachments to the existing computer session, never a cloud continuation.
pub fn message_with_images(
    account: &Account,
    session: &SyncedSession,
    text: &str,
    images: &[crate::SessionImage],
) -> Result<Command, String> {
    submit_message(account, session, text, images).map_err(|error| match error {
        SubmissionError::Rejected(reason) | SubmissionError::Uncertain(reason) => reason,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum SubmissionError {
    Rejected(String),
    Uncertain(String),
}

/// Submit exactly once. Neither rejection nor uncertainty authorizes a retry.
pub fn submit_message(
    account: &Account,
    session: &SyncedSession,
    text: &str,
    images: &[crate::SessionImage],
) -> Result<Command, SubmissionError> {
    use SubmissionError::{Rejected, Uncertain};
    let large_videos = session.supports_large_videos();
    validate_message_images(images, large_videos).map_err(Rejected)?;
    if !session.can_message() {
        return Err(Rejected("This session is not live on your computer".into()));
    }
    transcript_path(&session.session_id).map_err(Rejected)?;
    if text.trim().is_empty() && images.is_empty() {
        return Err(Rejected("Enter a message".into()));
    }
    let mut text = text.trim().to_owned();
    let media = crate::session::prepare_attachments(&mut text, images)
        .map_err(|e| Rejected(e.into()))?;
    if text.encode_utf16().count() > 100_000 {
        return Err(Rejected("Message too long. Shorten it or attach a smaller file.".into()));
    }
    let mut body = serde_json::json!({
        "kind": "message", "session_id": session.session_id, "text": text
    });
    if crate::inline_html::available() {
        body["supports_inline_html"] = true.into();
    }
    if !media.is_empty() {
        let mut items = Vec::with_capacity(media.len());
        for (media_type, data) in media {
            // A failed upload precedes the command, so nothing was sent.
            items.push(if large_videos && media_type.starts_with("video/") {
                let id = upload_video(account, &media_type, &data).map_err(Rejected)?;
                serde_json::json!({"media_type":media_type,"attachment_id":id})
            } else {
                serde_json::json!({"media_type":media_type,"data":data})
            });
        }
        body["images"] = items.into();
    }
    let mut timing = RequestTiming {
        operation: "message",
        started: Instant::now(),
        outcome: "transport_error",
    };
    let mut rejected = false;
    let mut value = request_with_disposition(
        account, "/mobile/commands", Some(body), &mut timing, &mut rejected,
    ).map_err(|e| if rejected { Rejected(e.message) } else { Uncertain(e.message) })?;
    let command: Command = serde_json::from_value(value["command"].take())
        .map_err(|e| Uncertain(e.to_string()))?;
    validate_command_id(&command.command_id).map_err(Uncertain)?;
    command.message_complete(&session.session_id).map_err(|e| {
        if command.kind == "message" && command.session_id.as_ref() == Some(&session.session_id)
            && command.status == "failed" {
            Rejected(e)
        } else {
            Uncertain(e)
        }
    })?;
    Ok(command)
}

/// Store one clip with the relay and return the id a command can refer to.
fn upload_video(account: &Account, media_type: &str, data: &str) -> Result<String, String> {
    use base64::Engine as _;
    const FAILED: &str = "Could not upload the video. Your message was not sent.";
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    let mut timing = RequestTiming {
        operation: "upload_video",
        started: Instant::now(),
        outcome: "transport_error",
    };
    let auth = crate::execution::bearer(&account.api_key).map_err(|_| "Invalid account credential")?;
    let mut response = agent()
        .post(format!("{}/mobile/commands/attachments", account.api_base.trim_end_matches('/')))
        .config()
        // 16 MiB takes over two minutes on a 1 Mbit/s uplink.
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .header("Authorization", auth)
        .header("Content-Type", media_type)
        .send(&bytes[..])
        .map_err(|_| FAILED)?;
    let status = response.status().as_u16();
    let value: serde_json::Value = response.body_mut().read_json().map_err(|_| FAILED)?;
    if status != 201 {
        timing.outcome = "http_error";
        return Err(value["error"]["message"].as_str().unwrap_or(FAILED).into());
    }
    let id = value["attachment_id"].as_str().ok_or(FAILED)?;
    validate_command_id(id).map_err(|_| FAILED)?;
    timing.outcome = "success";
    Ok(id.to_owned())
}

fn validate_command_id(id: &str) -> Result<(), String> {
    if id.len() != 36
        || !id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
    {
        return Err("Invalid command id".into());
    }
    Ok(())
}

pub fn command(account: &Account, id: &str) -> Result<Command, String> {
    fetch_command(account, id).map_err(Into::into)
}

/// A failed receipt GET says nothing about whether the POST succeeded.
/// A valid receipt with status "failed" is still a successful read.
pub fn read_command(account: &Account, id: &str) -> Result<Command, ReadFailure> {
    fetch_command(account, id).map_err(|e| e.failure)
}

fn fetch_command(account: &Account, id: &str) -> Result<Command, SyncError> {
    validate_command_id(id)?;
    let value = request(account, "command", &format!("/mobile/commands/{id}?receipt=1"), None)?;
    let command: Command =
        serde_json::from_value(value["command"].clone()).map_err(|e| e.to_string())?;
    if command.command_id != id {
        return Err("Mobile sync returned a different command".into());
    }
    Ok(command)
}

pub fn commands(account: &Account) -> Result<Vec<Command>, String> {
    fetch_commands(account).map_err(Into::into)
}

/// Read the command inventory using the same receipt-only request as `commands`.
pub fn read_commands(account: &Account) -> Result<Vec<Command>, ReadFailure> {
    fetch_commands(account).map_err(|e| e.failure)
}

fn fetch_commands(account: &Account) -> Result<Vec<Command>, SyncError> {
    let value = request(account, "commands", "/mobile/commands?receipt=1", None)?;
    inventory_rows(value, "commands")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_success_preserves_failed_receipts_and_conditional_history_hits() {
        use serde_json::json;
        let (account, request) = mock_response(
            200,
            json!({"commands":[{
                "command_id":"12345678-1234-1234-1234-123456789abc", "kind":"message",
                "session_id":"s", "status":"failed", "error":"timeout"
            }]}),
        );
        let receipt = read_commands(&account).unwrap().pop().unwrap();
        assert_eq!(receipt.message_complete("s").unwrap_err(), "timeout");
        assert!(
            request
                .join()
                .unwrap()
                .starts_with("GET /v1/mobile/commands?receipt=1 ")
        );

        let revision = "a".repeat(64);
        let (account, request) = mock_response(
            200,
            json!({
                "session":{"session_id":"s","source":"local"}, "messages":[],
                "revision":revision, "older":false, "more":false, "unchanged":true
            }),
        );
        let hit = read_transcript_window(&account, "s", None, Some(&revision)).unwrap();
        assert!(hit.messages.is_none());
        assert!(
            request
                .join()
                .unwrap()
                .contains(&format!("&if_window={revision} "))
        );
    }

    #[test]
    fn durable_request_outcomes_distinguish_lists_and_failures() {
        for (operation, status, body, expected) in [
            (
                "list",
                200,
                serde_json::json!({"sessions":[]}),
                "success_empty",
            ),
            (
                "list",
                200,
                serde_json::json!({"sessions":[{"session_id":"private-id","source":"local"}]}),
                "success_nonempty",
            ),
            (
                "commands",
                200,
                serde_json::json!({"commands":[]}),
                "success_empty",
            ),
            (
                "commands",
                200,
                serde_json::json!({"commands":[{}]}),
                "success_nonempty",
            ),
            (
                "list",
                200,
                serde_json::json!({"sessions":null}),
                "invalid_response",
            ),
            ("lookup", 200, serde_json::json!({}), "success"),
            (
                "list",
                401,
                serde_json::json!({"error":{"message":"private error"}}),
                "unauthorized",
            ),
            ("list", 403, serde_json::json!({}), "forbidden"),
            ("list", 404, serde_json::json!({}), "session_missing"),
            ("list", 413, serde_json::json!({}), "payload_too_large"),
            ("list", 429, serde_json::json!({}), "rate_limited"),
            ("list", 500, serde_json::json!({}), "server_error"),
            ("list", 503, serde_json::json!({}), "server_error"),
            ("list", 400, serde_json::json!({}), "http_error"),
            (
                "list",
                404,
                serde_json::json!({"error":{"code":"not_found","message":"no route for private-path"}}),
                "unavailable",
            ),
        ] {
            let (account, server) = mock_response(status, body);
            let mut timing = RequestTiming {
                operation,
                started: Instant::now(),
                outcome: "transport_error",
            };
            let result = request_timed(&account, "/mobile/sessions", None, &mut timing);
            assert_eq!(timing.outcome, expected);
            assert_eq!(result.is_err(), status >= 400);
            server.join().unwrap();
        }
    }

    #[test]
    fn request_timing_covers_transport_and_invalid_json_errors() {
        use std::io::{Read, Write};
        for (status, expected) in [
            (200, "invalid_json"),
            (401, "unauthorized"),
            (403, "forbidden"),
            (404, "session_missing"),
            (413, "payload_too_large"),
            (429, "rate_limited"),
            (500, "server_error"),
            (503, "server_error"),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let account = Account {
                given_name: None,
                name: None,
                email: None,
                api_base: format!("http://{}", listener.local_addr().unwrap()),
                api_key: "private-key".into(),
            };
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    assert_eq!(stream.read(&mut byte).unwrap(), 1);
                    bytes.push(byte[0]);
                }
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnot"
                )
                .unwrap();
            });
            let mut timing = RequestTiming {
                operation: "list",
                started: Instant::now(),
                outcome: "transport_error",
            };
            assert!(request_timed(&account, "/mobile/sessions", None, &mut timing).is_err());
            assert_eq!(timing.outcome, expected);
            server.join().unwrap();
            timing.outcome = "transport_error";
            assert!(request_timed(&account, "/mobile/sessions", None, &mut timing).is_err());
            assert_eq!(timing.outcome, "transport_error");
        }
    }

    #[test]
    fn todo_progress_tracks_metadata_without_changing_items_or_requiring_a_plan() {
        use serde_json::json;
        let row = |progress: serde_json::Value| -> SyncedSession {
            serde_json::from_value(json!({
                "session_id":"window", "source":"local", "todo_progress":progress,
                "todos":[
                    {"id":"1","content":"A","priority":"high","status":"completed"},
                    {"id":"2","content":"B","priority":"high","status":"cancelled"},
                    {"id":"3","content":"C","priority":"high","status":"pending"}
                ]
            })).unwrap()
        };
        let legacy = row(json!(null));
        assert!(legacy.todos.as_ref().unwrap().is_array());
        let current = row(json!({"done":1,"total":2}));
        assert_eq!(current.todo_progress(), Some((1, 2)));
        let updated = row(json!({"done":42,"total":50}));
        assert_ne!(updated.todos, current.todos);
        assert_eq!(updated.todo_progress(), Some((42, 50)));
        for invalid in [json!(null), json!("bad"), json!({"done":1}),
            json!({"done":-1,"total":2}), json!({"done":1,"total":1.5}),
            json!({"done":3,"total":2}), json!({"done":0,"total":2}),
            json!({"done":2,"total":2})] {
            let session = row(invalid);
            assert_eq!(session.todo_progress(), None);
            assert_eq!(session.todo_snapshot().unwrap().todos.len(), 3);
        }
    }

    #[test]
    fn synced_photo_budget_accepts_four_camera_photos_and_rejects_oversized_data() {
        let image = crate::SessionImage::new("image/jpeg", vec![1; 240 * 1024]);
        assert!(validate_message_images(&vec![image.clone(); 4], false).is_ok());
        assert!(validate_message_images(&vec![image; 5], false).is_err());
        assert!(
            validate_message_images(&[crate::SessionImage::new(
                "image/jpeg",
                vec![1; 1024 * 1024 + 1]
            )], false)
            .is_err()
        );
        assert!(
            validate_message_images(&[crate::SessionImage::new("image/jpeg", vec![])], false).is_err()
        );
        assert!(
            validate_message_images(&[crate::SessionImage::new("application/pdf", vec![1])], false)
                .is_err()
        );
    }
    #[test]
    fn synced_videos_share_the_photo_count_and_decoded_byte_budget() {
        use crate::SessionImage;
        let video = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]);
        let photo = SessionImage::new("image/jpeg", vec![1; 1024 * 1024 - 4]);
        assert!(validate_message_images(&[photo.clone(), video.clone()], false).is_ok());
        assert!(
            validate_message_images(&[photo, video.clone(), video.clone()], false)
                .unwrap_err()
                .contains("1 MiB")
        );
        assert!(validate_message_images(&vec![video.clone(); 4], false).is_ok());
        assert!(validate_message_images(&vec![video; 5], false).is_err());
        assert!(
            validate_message_images(&[SessionImage::new("video/mp4", b"not video".to_vec())], false)
                .is_err()
        );
    }

    #[test]
    fn file_only_message_reaches_computer_without_unsupported_media() {
        let session: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id":"local-file", "source":"local", "live":true
        })).unwrap();
        let (account, server) = mock_response(202, serde_json::json!({"command":{
            "command_id":"12345678-1234-1234-1234-123456789abc",
            "kind":"message", "session_id":"local-file", "status":"queued"
        }}));
        let file = crate::SessionImage::file("example.dat", vec![0, 255, 42]);
        message_with_images(&account, &session, "File attached.", &[file]).unwrap();
        let sent = server.join().unwrap();
        let body: serde_json::Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(body.get("images").is_none());
        assert_eq!(body["session_id"], "local-file");
        let text = body["text"].as_str().unwrap();
        assert!(text.contains(r#"{"name":"example.dat","base64":"AP8q"}"#));
    }

    #[test]
    fn photo_message_posts_base64_to_existing_computer_session() {
        let session: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id":"local-photo", "source":"local", "live":true
        }))
        .unwrap();
        let (account, server) = mock_response(
            202,
            serde_json::json!({"command":{
                "command_id":"12345678-1234-1234-1234-123456789abc",
                "kind":"message", "session_id":"local-photo", "status":"queued"
            }}),
        );
        // Reply state belongs to the local draft, not the computer command.
        let mut image = crate::SessionImage::new("image/jpeg", vec![1, 2, 3]);
        image.is_reply = true;
        assert!(
            !message_with_images(&account, &session, " Photo attached. ", &[image])
                .unwrap()
                .message_complete("local-photo")
                .unwrap()
        );
        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /v1/mobile/commands HTTP/1.1"));
        assert!(
            sent.to_lowercase()
                .contains("authorization: bearer test-account-key")
        );
        let body: serde_json::Value =
            serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"kind":"message","session_id":"local-photo","text":"Photo attached.","images":[{"media_type":"image/jpeg","data":"AQID"}]})
        );
    }
    #[test]
    fn lookup_reads_account_scoped_metadata_and_validates_session() {
        let (account, server) = mock_response(
            200,
            serde_json::json!({"session":{"session_id":"local:1","source":"local","title":"Laptop"}}),
        );
        assert_eq!(lookup(&account, "local:1").unwrap().label(), "Laptop");
        let sent = server.join().unwrap();
        assert!(
            sent.starts_with("GET /v1/mobile/sessions/local%3A1?metadata=1&limit=1&after_seq=-1 HTTP/1.1")
        );
        assert!(
            sent.to_lowercase()
                .contains("authorization: bearer test-account-key")
        );
        let (account, server) = mock_response(
            200,
            serde_json::json!({"session":{"session_id":"other","source":"local"}}),
        );
        assert!(lookup(&account, "local").is_err());
        server.join().unwrap();
        assert!(lookup(&account, "../unsafe").is_err());
    }

    #[test]
    fn computer_open_probes_are_bounded_and_legacy_metadata_never_becomes_history() {
        use serde_json::json;
        let session = json!({"session_id":"new:1","source":"local","host":"laptop","live":true});
        let window = json!({"session":session, "messages":[{"seq":26,"role":"user","text":"last"}],
            "older":true, "more":false, "unchanged":false, "revision":"a".repeat(64)});
        let (account, server) = mock_response(200, window.clone());
        let Some(ComputerOpen::Window(result)) = probe_computer_open(&account, "new:1", true).unwrap()
        else { panic!("missing verified newest window") };
        assert_eq!(result.messages.unwrap()[0].seq, 26);
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /v1/mobile/sessions/new%3A1?metadata=1&limit=1&after_seq=-1&live_tail=1&prompt_hint=1 HTTP/"));
        assert!(request.to_lowercase().contains("authorization: bearer test-account-key\r\n"));
        assert!(probe_computer_open(&account, "../other", true).is_err());

        for foreground in [true, false] {
            let (account, server) = mock_response(200, json!({"session":session,"messages":[],"more":true}));
            assert!(matches!(probe_computer_open(&account, "new:1", foreground), Ok(Some(ComputerOpen::Metadata(_)))));
            assert_eq!(server.join().unwrap().contains("live_tail=1"), foreground);
        }
        for (field, invalid) in [
            ("session", json!({"session_id":"other","source":"local"})),
            ("session", json!({"session_id":"new:1","source":"cloud"})),
            ("revision", json!("bad")), ("unchanged", json!(true)), ("more", json!(true)),
            ("messages", json!(vec![window["messages"][0].clone(); 65])),
        ] {
            let mut bad = window.clone();
            bad[field] = invalid;
            let (account, server) = mock_response(200, bad);
            assert!(probe_computer_open(&account, "new:1", true).is_err(), "{field}");
            server.join().unwrap();
        }
        for status in [401, 403, 404, 409, 429, 502] {
            let (account, server) = mock_response(status, json!({"error":{"code":"not_found"}}));
            let result = probe_computer_open(&account, "new:1", true);
            if matches!(status, 404 | 429 | 502) {
                assert!(matches!(result, Ok(None)));
            } else {
                assert!(result.is_err());
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn transcript_pages_are_read_only_account_scoped_and_complete() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            given_name: None,
            name: None,
            api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
            api_key: "test-account-key".into(),
            email: None,
        };
        let server = std::thread::spawn(move || {
            for (cursor, rows, more) in [
                (
                    -1,
                    serde_json::json!([{"seq":0,"role":"user","text":"hello"},{"seq":7,"role":"assistant","text":"answer"}]),
                    true,
                ),
                (
                    7,
                    serde_json::json!([{"seq":12,"role":"tool","text":"result"},{"seq":15,"role":"system","text":"context"}]),
                    false,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut buf = [0; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                }
                let sent = String::from_utf8(bytes).unwrap();
                assert!(sent.starts_with(&format!(
                    "GET /v1/mobile/sessions/local%3A1?after_seq={cursor} HTTP/1.1"
                )));
                assert!(
                    sent.to_lowercase()
                        .contains("authorization: bearer test-account-key")
                );
                let body = serde_json::json!({"session":{"session_id":"local:1","source":"local"},"messages":rows,"more":more}).to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let result = transcript(&account, "local:1").unwrap();
        assert_eq!(result.session.session_id, "local:1");
        assert_eq!(result.messages.len(), 4);
        assert_eq!(result.messages[1].content, "answer");
        assert_eq!(result.messages[2].role, "tool");
        assert_eq!(result.messages[3].seq, 15);
        server.join().unwrap();
    }

    #[test]
    fn transcript_rejects_unsafe_ids_and_invalid_pages() {
        for id in ["", ".", "..", "a/b", "a?x=y", "a#b", "%2f", "非"] {
            assert!(transcript_path(id).is_err(), "{id}");
        }
        assert!(transcript_path(&"a".repeat(129)).is_err());
        for body in [
            serde_json::json!({"session":{"session_id":"local","source":"local"},"messages":[],"more":true}),
            serde_json::json!({"session":{"session_id":"other","source":"local"},"messages":[],"more":false}),
            serde_json::json!({"session":{"session_id":"local","source":"local"},"messages":[{"seq":1,"role":"user","text":"x"},{"seq":1,"role":"assistant","text":"y"}],"more":false}),
        ] {
            let (account, server) = mock_response(200, body);
            assert!(transcript(&account, "local").is_err());
            server.join().unwrap();
        }
        let (account, server) = mock_response(
            404,
            serde_json::json!({"error":{"message":"no such session"}}),
        );
        assert_eq!(
            transcript(&account, "local").unwrap_err(),
            "no such session"
        );
        server.join().unwrap();
    }

    fn mock_response(
        status: u16,
        body: serde_json::Value,
    ) -> (Account, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api_base = format!("http://{}/v1", listener.local_addr().unwrap());
        let task = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "request ended before body");
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(bytes).unwrap()
        });
        (
            Account {
                given_name: None,
                name: None,
                api_base,
                api_key: "test-account-key".into(),
                email: None,
            },
            task,
        )
    }

    #[test]
    fn view_close_is_local_fresh_and_never_posts_a_prompt_or_path() {
        use serde_json::json;
        let token = "ab".repeat(16);
        let row = json!({"session_id":"s", "source":"local", "live":true, "host":"laptop",
            "cwd":"/private", "context":{"close_token":token, "session_actions":true}});
        let decode = |value| serde_json::from_value::<SyncedSession>(value).unwrap();
        let source = decode(row.clone());
        let receipt = json!({"command_id":"12345678-1234-1234-1234-123456789abc", "kind":"local_close",
            "session_id":"s", "target":"local", "status":"queued"});
        let (account, request) = mock_response(202, json!({"command":receipt}));
        source.view_close(123).unwrap().submit(&account).unwrap();
        let sent = request.join().unwrap();
        assert!(sent.starts_with("POST /v1/mobile/commands HTTP/1.1"));
        assert!(sent.to_ascii_lowercase().contains("authorization: bearer test-account-key"));
        let body: serde_json::Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"kind":"local_close", "session_id":"s", "close_token":token, "requested_at_ms":123}));
        for (key, invalid) in [("kind", "message"), ("target", "cloud"), ("session_id", "other"), ("status", "failed")] {
            let mut wrong = receipt.clone();
            wrong[key] = json!(invalid);
            let (account, request) = mock_response(202, json!({"command":wrong}));
            assert!(source.view_close(123).unwrap().submit(&account).is_err());
            request.join().unwrap();
        }
        for (key, invalid) in [("source", json!("cloud")), ("live", json!(false)), ("busy", json!(true)),
            ("pending_delivery", json!(true)), ("session_id", json!("..")), ("host", json!(" "))] {
            let mut invalid_row = row.clone();
            invalid_row[key] = invalid;
            assert!(decode(invalid_row).view_close(123).is_none());
        }
        for invalid in [json!(null), json!(false), json!({}), json!("invalid"), json!("F".repeat(32))] {
            let mut old = row.clone();
            old["context"]["close_token"] = invalid;
            let old = decode(old);
            assert!(old.supports_session_actions());
            assert!(old.view_close(123).is_none());
        }
    }

    #[test]
    fn computer_shortcuts_send_only_the_action_and_source_and_validate_receipts() {
        use serde_json::json;
        let mut source: SyncedSession = serde_json::from_value(json!({
            "session_id":"parent", "source":"local", "live":true, "cwd":"/private/repo",
            "context":{"session_actions":true}
        }))
        .unwrap();
        for (action, kind) in [
            (SessionShortcut::Repo, "local_repo"),
            (SessionShortcut::Home, "local_home"),
            (SessionShortcut::Fork, "local_fork"),
        ] {
            let (account, request) = mock_response(
                202,
                json!({"command":{
                    "command_id":"12345678-1234-1234-1234-123456789abc", "kind":kind,
                    "session_id":"parent", "status":"queued"
                }}),
            );
            let mut receipt = action.start_on_computer(&account, &source).unwrap();
            let sent = request.join().unwrap();
            assert!(sent.starts_with("POST /v1/mobile/commands HTTP/1.1"));
            let body: serde_json::Value =
                serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(body, json!({"kind":kind,"session_id":"parent"}));
            assert_eq!(action.destination("parent", &receipt), Ok(None));
            receipt.status = "done".into();
            for bad in [None, Some("parent"), Some("../elsewhere")] {
                receipt.result_session_id = bad.map(str::to_owned);
                assert!(action.destination("parent", &receipt).is_err());
            }
            receipt.result_session_id = Some("child".into());
            assert_eq!(
                action.destination("parent", &receipt),
                Ok(Some("child".into()))
            );
            assert!(action.destination("other", &receipt).is_err());
            receipt.kind = "transfer".into();
            assert!(action.destination("parent", &receipt).is_err());
        }
        source.live = false;
        assert!(!source.supports_session_actions());
        source.live = true;
        source.source = "cloud".into();
        assert!(!source.supports_session_actions());
        source.source = "local".into();
        source.context = None;
        assert!(!source.supports_session_actions());
    }

    #[test]
    fn native_hints_are_independent_of_heartbeat_and_pending_must_be_explicit() {
        use serde_json::json;
        let mut row = json!({"session_id":"session_native_1","source":"local","runtime":"serverless",
            "live":true,"busy":true,"context":{"runtime":"serverless"}});
        let (account, request) = mock_response(200, json!({"sessions":[row]}));
        let listed = list(&account).unwrap().pop().unwrap();
        assert!(listed.native_serverless() && listed.can_message() && listed.busy);
        assert!(!listed.offline_for_native());
        assert!(listed.pending_delivery.is_none());
        assert!(request.join().unwrap().to_lowercase().contains("cache-control: no-store"));

        row["live"] = false.into();
        row["busy"] = false.into();
        row["pending_delivery"] = false.into();
        row.as_object_mut().unwrap().remove("context");
        let (account, request) = mock_response(200, json!({"session":row}));
        let single = lookup(&account, "session_native_1").unwrap();
        assert!(single.offline_for_native());
        assert!(!single.can_message() && single.context.is_none());
        assert!(request.join().unwrap().starts_with("GET /v1/mobile/sessions/session_native_1?metadata=1&"));
        let revision = "a".repeat(64);
        let (account, request) = mock_response(200, json!({
            "session":row,"messages":[],"revision":revision,"unchanged":true,"more":false,"older":false
        }));
        let window = transcript_window(&account, "session_native_1", None, Some(&revision)).unwrap();
        assert!(window.messages.is_none() && window.session.offline_for_native());
        assert!(request.join().unwrap().contains("&if_window="));
        for (field, invalid) in [
            ("runtime", json!(null)), ("runtime", json!("local")), ("runtime", json!("future")),
            ("runtime", json!({})), ("live", json!(true)), ("busy", json!(true)),
            ("pending_delivery", json!(null)), ("pending_delivery", json!("false")),
            ("pending_delivery", json!(true)), ("source", json!("cloud")),
            ("session_id", json!("session_exec-example")), ("session_id", json!("session_")),
            ("session_id", json!("session_a.b")), ("session_id", json!("session_a:b")),
            ("session_id", json!(format!("session_{}", "x".repeat(121)))),
        ] {
            let mut changed = row.clone();
            changed[field] = invalid;
            changed["context"] = json!({"runtime":"serverless"});
            let parsed: SyncedSession = serde_json::from_value(changed).unwrap();
            assert!(!parsed.offline_for_native(), "{field}");
        }
        row.as_object_mut().unwrap().remove("runtime");
        row["context"] = json!({"runtime":"serverless"});
        let legacy: SyncedSession = serde_json::from_value(row).unwrap();
        assert!(!legacy.native_serverless() && legacy.runtime.is_none());
    }

    #[test]
    fn only_the_copy_action_can_opt_in_to_a_separate_serverless_chat() {
        use serde_json::json;
        let source: SyncedSession = serde_json::from_value(json!({
            "session_id":"session_native", "source":"local", "runtime":"serverless"
        })).unwrap();
        let (account, request) = mock_response(202, json!({"command":{
            "command_id":"12345678-1234-1234-1234-123456789abc", "kind":"transfer",
            "session_id":"session_native", "status":"queued"
        }}));
        assert!(transfer(&account, &source, "ordinary message").is_err());
        let command = explicit_copy(&account, &source, " separate ").unwrap();
        assert_eq!(command.destination(&source.session_id), Ok(None));
        let sent = request.join().unwrap();
        assert!(sent.starts_with("POST /v1/mobile/commands HTTP/1.1"));
        let body: serde_json::Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"kind":"transfer","session_id":"session_native","text":"separate","explicit_copy":true}));
    }

    #[test]
    fn http_transfer_enqueues_explicit_kind_and_reads_new_destination() {
        let source: SyncedSession =
            serde_json::from_value(serde_json::json!({"session_id":"local-1","source":"local"}))
                .unwrap();
        let id = "12345678-1234-1234-1234-123456789abc";
        let (account, request) = mock_response(
            202,
            serde_json::json!({"command":{
            "command_id":id,"kind":"transfer","session_id":"local-1","status":"queued","result_session_id":null,"error":null
        },"host":{"state":"starting"}}),
        );
        let queued = transfer(&account, &source, " next ").unwrap();
        assert_eq!(queued.destination("local-1").unwrap(), None);
        let sent = request.join().unwrap();
        assert!(sent.starts_with("POST /v1/mobile/commands HTTP/1.1"));
        assert!(
            sent.to_lowercase()
                .contains("authorization: bearer test-account-key")
        );
        let body: serde_json::Value =
            serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"kind":"transfer","session_id":"local-1","text":"next"})
        );

        let (account, request) = mock_response(
            200,
            serde_json::json!({"command":{
                "command_id":id,"kind":"transfer","session_id":"local-1","status":"done","result_session_id":"new-cloud","error":null
            }}),
        );
        assert_eq!(
            command(&account, id)
                .unwrap()
                .destination("local-1")
                .unwrap(),
            Some("new-cloud".into())
        );
        assert!(
            request
                .join()
                .unwrap()
                .starts_with(&format!("GET /v1/mobile/commands/{id}?receipt=1 HTTP/1.1"))
        );
    }

    #[test]
    fn live_layout_is_optional_bounded_and_only_applies_to_live_computers() {
        use serde_json::json;
        let layout =
            json!({"output":65535,"workspace":2,"column":1,"row":3,"focused":true,"active":false});
        let mut rows = vec![
            json!({"source":"local","session_id":"valid","live":true,"layout":layout}),
            json!({"source":"local","session_id":"legacy","live":true}),
            json!({"source":"local","session_id":"offline","live":false,"layout":layout}),
            json!({"source":"cloud","session_id":"other","live":true,"layout":layout}),
        ];
        for invalid in [
            json!(null),
            json!({}),
            json!([1, 2, 3, 4, true, false]),
            json!("bad"),
        ] {
            rows.push(json!({"source":"local","session_id":"bad","live":true,"layout":invalid}));
        }
        for field in ["output", "workspace", "column", "row", "focused", "active"] {
            for value in [
                json!(0),
                json!(65536),
                json!(-1),
                json!(1.5),
                json!("1"),
                json!(null),
            ] {
                let mut bad = layout.clone();
                bad[field] = value;
                rows.push(json!({"source":"local","session_id":"bad","live":true,"layout":bad}));
            }
        }
        let (account, request) = mock_response(200, json!({"sessions":rows}));
        let sessions = list(&account).unwrap();
        request.join().unwrap();
        assert_eq!(sessions.len(), rows.len());
        let p = sessions[0].live_layout().unwrap();
        assert_eq!(
            (
                p.output.get(),
                p.workspace.get(),
                p.column.get(),
                p.row.get()
            ),
            (65535, 2, 1, 3)
        );
        assert!(p.focused && !p.active);
        assert!(sessions[1..].iter().all(|s| s.live_layout().is_none()));
    }

    #[test]
    fn window_events_are_optional_and_never_inferred_from_presence_or_activity() {
        use serde_json::json;
        let mut row = json!({"source":"local", "session_id":"live", "live":true,
            "updated_at_ms":200, "window_closed_at_ms":140,
            "layout":{"output":1,"workspace":2,"column":1,"row":3,"focused":false,
                "active":false,"focused_at_ms":100}});
        let read = |value: &serde_json::Value| serde_json::from_value::<SyncedSession>(value.clone()).unwrap();
        assert_eq!(read(&row).live_layout().unwrap().focused_at_ms, Some(100));
        assert_eq!(read(&row).window_closed_at_ms(), None);
        for invalid in [json!(null), json!(-1), json!(0), json!("123"), json!(u64::MAX)] {
            row["layout"]["focused_at_ms"] = invalid.clone();
            assert_eq!(read(&row).live_layout().unwrap().focused_at_ms, None);
            let closed = json!({"source":"local","session_id":"offline","window_closed_at_ms":invalid});
            assert_eq!(read(&closed).window_closed_at_ms(), None);
        }
        row["live"] = json!(false);
        assert_eq!(read(&row).window_closed_at_ms(), None);
        row["layout"] = json!(null);
        assert_eq!(read(&row).window_closed_at_ms(), Some(140));
        row["source"] = json!("cloud");
        assert_eq!(read(&row).window_closed_at_ms(), None);
    }

    #[test]
    fn http_list_and_errors_use_account_scoped_api() {
        let (account, request) = mock_response(
            200,
            serde_json::json!({"sessions":[{"session_id":"local","source":"local"},{"session_id":"cloud","source":"cloud"}]}),
        );
        let sessions = list(&account).unwrap();
        assert!(sessions[0].can_transfer());
        assert!(!sessions[1].can_transfer());
        assert!(
            request
                .join()
                .unwrap()
                .starts_with("GET /v1/mobile/sessions?limit=500&include_live=1 HTTP/1.1")
        );
        let (account, request) = mock_response(
            402,
            serde_json::json!({"error":{"code":"subscription_required","message":"Subscription required"}}),
        );
        assert_eq!(list(&account).unwrap_err(), "Subscription required");
        request.join().unwrap();
    }
    #[test]
    fn missing_sync_route_has_actionable_error() {
        let (account, request) = mock_response(
            404,
            serde_json::json!({"error":{"code":"not_found","message":"no route for GET /v1/mobile/sessions"}}),
        );
        assert_eq!(
            list(&account).unwrap_err(),
            "Synced sessions are not available on this server yet"
        );
        request.join().unwrap();

        let (account, request) = mock_response(
            404,
            serde_json::json!({"error":{"code":"not_found","message":"Command not found"}}),
        );
        assert_eq!(commands(&account).unwrap_err(), "Command not found");
        request.join().unwrap();
    }

    #[test]
    fn transfer_is_explicit_and_local_only() {
        let mut s: SyncedSession =
            serde_json::from_value(serde_json::json!({"session_id":"local-1","source":"local"}))
                .unwrap();
        assert_eq!(
            serde_json::to_value(transfer_body(&s, " next ", false).unwrap()).unwrap(),
            serde_json::json!({"kind":"transfer","session_id":"local-1","text":"next"})
        );
        assert!(transfer_body(&s, " ", false).is_err());
        s.source = "cloud".into();
        assert!(transfer_body(&s, "next", false).is_err());
    }
    #[test]
    fn command_responses_must_match_the_requested_operation() {
        let id = "12345678-1234-1234-1234-123456789abc";
        let source: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id":"local-1", "source":"local"
        }))
        .unwrap();
        for (kind, session_id, command_id) in [
            ("message", "local-1", id),
            ("transfer", "other-local", id),
            ("transfer", "local-1", "not-pollable"),
        ] {
            let (account, server) = mock_response(
                202,
                serde_json::json!({"command":{
                    "command_id":command_id, "kind":kind, "session_id":session_id, "status":"queued"
                }}),
            );
            assert!(
                transfer(&account, &source, "next").is_err(),
                "accepted {kind}/{session_id}/{command_id}"
            );
            server.join().unwrap();
        }
        let (account, server) = mock_response(
            200,
            serde_json::json!({"command":{
                "command_id":"87654321-4321-4321-4321-cba987654321", "kind":"transfer",
                "session_id":"local-1", "status":"done", "result_session_id":"cloud-new"
            }}),
        );
        assert!(
            command(&account, id).is_err(),
            "receipt for another command must not acknowledge this request"
        );
        server.join().unwrap();
    }

    #[test]
    fn transfer_destination_rejects_wrong_source_kind_and_unsafe_destination() {
        for (kind, source, destination) in [
            ("message", "local", "cloud-new"),
            ("transfer", "other-local", "cloud-new"),
            ("transfer", "local", "../unsafe"),
            ("transfer", "local", " "),
        ] {
            let command: Command = serde_json::from_value(serde_json::json!({
                "command_id":"fixture", "kind":kind, "session_id":source,
                "status":"done", "result_session_id":destination
            }))
            .unwrap();
            assert!(
                command.destination("local").is_err(),
                "accepted {kind}/{source}/{destination}"
            );
        }
    }

    #[test]
    fn completion_navigates_only_to_new_cloud_id() {
        let mut c = Command {
            command_id: "id".into(),
            kind: "transfer".into(),
            session_id: Some("local".into()),
            status: "queued".into(),
            result_session_id: None,
            error: None,
        };
        assert_eq!(c.destination("local").unwrap(), None);
        c.status = "running".into();
        assert_eq!(c.destination("local").unwrap(), None);
        c.status = "done".into();
        assert!(c.destination("local").is_err());
        c.result_session_id = Some("local".into());
        assert!(c.destination("local").is_err());
        c.result_session_id = Some("cloud-new".into());
        assert_eq!(c.destination("local").unwrap(), Some("cloud-new".into()));
        c.status = "failed".into();
        c.error = Some("runner failed".into());
        assert_eq!(c.destination("local").unwrap_err(), "runner failed");
    }
}

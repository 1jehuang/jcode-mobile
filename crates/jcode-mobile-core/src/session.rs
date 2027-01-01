//! Pure state machine turning connection output into session state.
//! Driven by the harness API's `ApiEvent` (via jcode-sdk), so the app shares
//! one protocol with every other jcode client.

use jcode_core::provider_block::ProviderBlock;
use jcode_sdk::{ApiEvent, HistoryMessage, TurnStopReason, transcript};
pub use jcode_sdk::transcript::user_prompt_text;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

mod citations;
pub use citations::assistant_display_text;
mod echo;
mod files;
mod cloud_activity;
mod picker;
pub use picker::PickerIdentity;
mod rejected;
use rejected::DirectIssue;
pub use files::{FILE_TOO_LARGE, MAX_FILE_BYTES, validate_file_budget};
pub(crate) use files::prepare_attachments;

const UNCONFIRMED_FOLLOW_UP: &str = "Follow-up delivery wasn't confirmed. Check the transcript before resending.";
const RECALL_FAILED: &str = "Couldn't confirm taking this prompt back. It may already be in use.";

/// The daemon includes the absolute prompt offset in its leading history stub.
/// Read the wire row before role repair, filtering or inserting image rows. A
/// quoted marker in user/assistant text or a later notice is not metadata.
fn hidden_user_prompts(messages: &[HistoryMessage]) -> Option<usize> {
    let first = messages.first()?;
    if first.role != "system"
        || first.content.len() > 256
        || first.tool.is_some()
        || first.response_stats.is_some()
    {
        return None;
    }
    let (marker, count) = first.content.rsplit_once(" Hidden user prompts: ")?;
    let number = |s: &str| s.parse::<u32>().ok().filter(|_| !s.starts_with('+'));
    let count = number(count.strip_suffix('.')?)?;
    let (window, compacted) = match marker.strip_prefix("Earlier conversation compacted - ") {
        Some(window) => (window, true),
        None => (marker.strip_prefix("Earlier remote history - ")?, false),
    };
    if compacted && let Some(all) = window.strip_prefix("showing all ") {
        let total = all.strip_suffix(
            " compacted historical messages. Redraw may be slower while this view is open.",
        )?;
        return (number(total)? > 0 && count == 0).then_some(0);
    }
    let (hidden, description) = window.split_once(' ')?;
    let hidden = number(hidden)?;
    // A recent window may itself have omitted an archive marker. Its prompt
    // count already includes that archive, so it can exceed the omitted rows.
    if hidden == 0 || (compacted && count > hidden) {
        return None;
    }
    if !compacted || description != "historical messages hidden from the UI. Scroll to the top to load older history." {
        let counts = description.strip_prefix("older historical messages hidden. Showing ")?
            .strip_suffix(" messages. Scroll to the top to load more.")?;
        let counts = if compacted { counts.strip_suffix(" compacted")? } else { counts };
        let (visible, total) = counts.split_once(" of ")?;
        if hidden.checked_add(number(visible)?)? != number(total)? {
            return None;
        }
    }
    Some(count as usize)
}

/// These indexes only reconcile live assistant entries with a snapshot.
/// A fresh open has no tail, so hashing the entire transcript buys nothing.
fn history_tail_indexes(messages: &[HistoryMessage], has_tail: bool) -> (HashSet<&str>, HashSet<&str>) {
    if !has_tail {
        return Default::default();
    }
    (
        messages.iter().filter(|m| m.role == "assistant").map(|m| m.content.as_str()).collect(),
        messages.iter().filter_map(|m| m.tool.as_ref()).map(|t| t.id.as_str()).collect(),
    )
}

/// Stored history prefixes assistant text with terminal-specific reasoning
/// markup. Decode only the sentinel-tagged prefix, never ordinary Markdown or
/// examples in the answer. Keep this in sync with jcode-render-core/reasoning.
fn history_assistant_content(mut content: String) -> (String, String) {
    let mut reasoning = String::new();
    let mut consumed = 0;
    let mut tagged = false;
    for line in content.split_inclusive('\n') {
        let trimmed = line.trim_end_matches([' ', '\r', '\n']);
        if let Some(body) = trimmed.strip_prefix("*\u{2063}")
            .and_then(|s| s.strip_suffix("\u{2063}*"))
        {
            tagged = true;
            let mut chars = body.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '\\' && chars.peek().is_some_and(|c| "\\*_`[]<>&~|$".contains(*c)) {
                    reasoning.push(chars.next().unwrap());
                } else {
                    reasoning.push(ch);
                }
            }
            if line.ends_with('\n') {
                reasoning.push('\n');
            }
        } else if trimmed.is_empty() {
            reasoning.push('\n');
        } else {
            break;
        }
        consumed += line.len();
    }
    if !tagged {
        return (content, String::new());
    }
    content.drain(..consumed);
    // A long reasoning prefix followed by a short answer should not keep a
    // second large allocation alive after the prefix has been decoded.
    if content.capacity() > 64 * 1024 && content.len() < content.capacity() / 2 {
        content.shrink_to_fit();
    }
    let trimmed_end = reasoning.trim_end_matches('\n').len();
    reasoning.truncate(trimmed_end);
    let leading = reasoning.len() - reasoning.trim_start_matches('\n').len();
    reasoning.drain(..leading);
    (content, reasoning)
}

/// Keep useful prose, not Markdown layout, in the small banner preview.
fn notification_preview(text: &str, limit: usize) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        let line = line.trim_start_matches('#').trim_start();
        let line = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).unwrap_or(line);
        let line = line.replace("**", "").replace('`', "");
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() && !lines.contains(&line) {
            lines.push(line);
        }
    }
    let text = lines.join(" · ");
    if text.chars().count() <= limit {
        return text;
    }
    let prefix: String = text.chars().take(limit.saturating_sub(1)).collect();
    // Avoid a dangling half-word, but don't discard most of a long token.
    let end = if text.chars().nth(limit.saturating_sub(1)).is_some_and(char::is_whitespace) {
        prefix.len()
    } else {
        prefix.rfind(char::is_whitespace)
            .filter(|&end| prefix[end..].chars().count() <= 24)
            .unwrap_or(prefix.len())
    };
    format!("{}…", prefix[..end].trim_end_matches([' ', '·']))
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionPhase {
    Disconnected,
    /// Durable session, no SSH lease. A deliberate action resumes it.
    Sleeping,
    Connecting,
    /// Cloud host is waking or provisioning.
    Provisioning { message: String },
    Connected,
    Reconnecting { attempt: u32 },
    Failed { reason: String },
}

/// A live link can stop delivering updates while the turn is still running.
/// This is display-only evidence, never a receipt or permission to resend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkHealth {
    #[default]
    Healthy,
    Slow,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionOutput {
    Phase(ConnectionPhase),
    LinkHealth(LinkHealth),
    /// The initial read failed, not the attachment or the user's turn.
    HistoryUnavailable,
    Event(ApiEvent),
    /// Direct Cloud display metadata. Not an SDK command or transcript entry.
    ExecutionEnvironments { session_id: String, environments: Vec<crate::ExecutionEnvironment> },
    /// Display only. A timestamp is not a receipt or evidence of a busy session.
    ActiveTurnStarted { session_id: String, started_at_ms: u64 },
    /// Display-only, scoped to a verified link. Never an instruction to reroute.
    ServingRoute { session_id: String, route: crate::ServingRoute },
    /// Repaint after the device worker claims a send or the SDK acknowledges it.
    /// This is not a receipt and has no authority to change transcript state.
    InterruptQueueChanged,
    /// Local proof that this specific follow-up never went to the gateway.
    FollowUpNotSent { session_id: String, client_id: String, message: &'static str },
    /// Local correlation, absent from a bare SoftInterruptsCancelled event.
    InterruptRecall { session_id: String, request_id: u64, client_id: String, cancelled: bool },
    /// Disk replay can paint the sidebar but cannot authorize startup discovery.
    CachedSessions(Vec<jcode_sdk::SessionInfo>),
    /// Complete live catalog from implicit startup, delivered after its attach.
    StartupSessions(Vec<jcode_sdk::SessionInfo>),
}

impl ConnectionOutput {
    pub fn live_sessions(&self) -> Option<&[jcode_sdk::SessionInfo]> {
        match self {
            Self::StartupSessions(sessions) => Some(sessions),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Swarm,
}

/// Resolve legacy envelopes in the SDK before projecting either history source.
fn history_role(role: &str, text: &str) -> Option<Role> {
    match transcript::history_role(role, text) {
        role if transcript::is_human(role) => Some(Role::User),
        "assistant" => Some(Role::Assistant),
        "swarm" => Some(Role::Swarm),
        "system" | "background_task" | "file_activity" => Some(Role::System),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolStatus {
    StreamingInput,
    Running,
    /// Archived output without reliable execution metadata.
    Unknown,
    Succeeded,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Display metadata only. Never put a preview in executable input or output.
    pub preview: Option<Box<ToolPreview>>,
    pub input: String,
    pub output: String,
    pub status: ToolStatus,
}

/// Only live continuity rows use this. An absent length is not an empty result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolPreview {
    pub intent: Option<String>,
    pub output_bytes: Option<usize>,
    pub changes: Option<(usize, usize)>,
}

impl ToolPreview {
    fn from_input(input: &serde_json::Value, status: &ToolStatus) -> Option<Box<Self>> {
        let intent = preview_intent(input);
        let number = |value: &serde_json::Value| usize::try_from(value.as_u64()?).ok();
        let output_bytes = match status {
            ToolStatus::Succeeded | ToolStatus::Failed(_) => input.get("output_bytes").and_then(number),
            _ => None,
        };
        if intent.is_none() && output_bytes.is_none() {
            return None;
        }
        let changes = if *status == ToolStatus::Succeeded && output_bytes.is_some_and(|n| n > 0) {
            input.get("changes").and_then(|value| {
                let [added, removed] = value.as_array()?.as_slice() else { return None };
                Some((number(added)?, number(removed)?))
            }).filter(|&lines| lines != (0, 0))
        } else { None };
        Some(Box::new(Self { intent, output_bytes, changes }))
    }
}

impl ToolCall {
    pub fn preview_intent(&self) -> Option<&str> {
        self.preview.as_ref()?.intent.as_deref()
    }

    fn settled_preview(&self) -> bool {
        self.name == crate::inline_html::NAME
            && !matches!(self.status, ToolStatus::StreamingInput | ToolStatus::Running)
    }

    fn new(id: impl Into<String>, name: impl Into<String>, status: ToolStatus) -> Self {
        Self {
            id: id.into(), name: name.into(), preview: None,
            input: String::new(), output: String::new(), status,
        }
    }
}

fn preview_intent(input: &serde_json::Value) -> Option<String> {
    use crate::display_text::{clean_tool_headline, hidden_char};
    let text = input.get("intent")?.as_str()?;
    let intent = clean_tool_headline(text.chars().map(|c| if hidden_char(c) { ' ' } else { c }));
    (!intent.is_empty()).then_some(intent)
}

fn tool_input_text(input: serde_json::Value) -> String {
    match input {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s,
        value => serde_json::to_string_pretty(&value).unwrap_or_default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssistantPhase {
    Text,
    Reasoning,
    Tools,
}

/// A draft or transcript attachment. Only photos and videos use SDK `images`.
/// `id` is a content hash, stable across clones, for UI decode caches.
#[derive(Clone)]
pub struct SessionImage {
    pub id: u64,
    pub media_type: String,
    pub bytes: std::sync::Arc<Vec<u8>>,
    /// A photo swiped into the draft. The original bytes travel as ordinary media.
    pub is_reply: bool,
    file_name: Option<String>,
    // Local duplicate detection only. A history echo never carries this key.
    picker_source: Option<u64>,
    // The Direct worker prepares the transport clone off the UI thread. Share
    // only its JPEG content ID with the original, never a second media buffer.
    direct_sheet: Option<std::sync::Arc<std::sync::OnceLock<u64>>>,
}

// A clip reconstructed from history must equal the same picked payload.
impl PartialEq for SessionImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.media_type == other.media_type && self.bytes == other.bytes
            && self.is_reply == other.is_reply && self.file_name == other.file_name
    }
}

impl std::fmt::Debug for SessionImage {
    // Never print photo contents into logs or assertion output.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SessionImage({}, {} bytes)", self.media_type, self.bytes.len())
    }
}

/// Bound reads and decoding on the phone. Computer sync has a smaller total.
pub const MAX_IMAGE_BYTES: usize = 12 * 1024 * 1024;
pub const MAX_VIDEO_BYTES: usize = 16 * 1024 * 1024;
pub const VIDEO_TOO_LARGE: &str = "Video exceeds 16 MiB. Trim it first.";
pub const INVALID_VIDEO: &str = "Choose a readable MP4, MOV or WebM video.";

impl SessionImage {
    pub fn new(media_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hash);
        let media_type = media_type.into();
        let direct_sheet = media_type.starts_with("video/").then(Default::default);
        Self { id: hash.finish(), media_type, bytes: bytes.into(), is_reply: false,
            file_name: None, picker_source: None, direct_sheet }
    }

    pub(crate) fn direct_preview(&self, jpeg: Vec<u8>) -> Self {
        let preview = Self::new("image/jpeg", jpeg);
        if let Some(sheet) = &self.direct_sheet {
            let _ = sheet.set(preview.id);
        }
        preview
    }

    fn sheet_id(&self) -> Option<u64> {
        self.direct_sheet.as_ref()?.get().copied()
    }

    pub fn is_video(&self) -> bool {
        self.media_type.starts_with("video/")
    }

    pub fn byte_limit(media_type: &str) -> usize {
        if media_type.starts_with("video/") {
            MAX_VIDEO_BYTES
        } else {
            MAX_IMAGE_BYTES
        }
    }

    /// Match the server's container checks without transcoding the original clip.
    pub fn validate_attachment(&self) -> Result<(), &'static str> {
        let bytes = self.bytes.as_slice();
        if self.file_name.is_some() {
            return validate_file_budget(std::slice::from_ref(self));
        }
        if self.is_video() && bytes.len() > MAX_VIDEO_BYTES {
            return Err(VIDEO_TOO_LARGE);
        }
        match self.media_type.as_str() {
            "image/jpeg" | "image/png" | "image/webp" | "image/gif"
                if !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES =>
            {
                Ok(())
            }
            "video/mp4" | "video/quicktime"
                if matches!(
                    bytes.get(4..8),
                    Some(b"ftyp" | b"moov" | b"wide" | b"mdat" | b"free")
                ) =>
            {
                Ok(())
            }
            "video/webm" if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => Ok(()),
            _ if self.is_video() => Err(INVALID_VIDEO),
            _ => Err("Choose a readable JPEG, PNG, WebP or GIF photo."),
        }
    }

    /// `(media type, base64)` as the harness API carries attachments.
    pub fn wire(&self) -> (String, String) {
        use base64::Engine as _;
        (self.media_type.clone(), base64::engine::general_purpose::STANDARD.encode(&*self.bytes))
    }

    fn from_wire(media_type: &str, data: &str) -> Option<Self> {
        use base64::Engine as _;
        if data.len() > Self::byte_limit(media_type).div_ceil(3) * 4 {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()?;
        let attachment = Self::new(media_type, bytes);
        if attachment.is_video() {
            attachment.validate_attachment().ok()?;
        }
        Some(attachment)
    }
}

fn push_image_once(photos: &mut Vec<SessionImage>, image: SessionImage) {
    if !photos.iter().any(|p| p.id == image.id) {
        photos.push(image);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptEntry {
    pub id: u64,
    pub role: Role,
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub is_streaming: bool,
    pub is_queued: bool,
}

impl TranscriptEntry {
    /// Only delivered human input starts a new prompt or notification boundary.
    pub fn is_prompt(&self) -> bool {
        self.role == Role::User && !self.is_queued
    }
}

/// Fallback for servers without a stored size. Measure the transcript, not
/// attachment payloads, rendered lines or the model's current context window.
fn transcript_text_bytes(entries: &[TranscriptEntry]) -> u64 {
    entries.iter().map(|entry| {
        let tools: usize = entry.tool_calls.iter().map(|call| {
            call.name.len() + call.input.len() + call.output.len()
        }).sum();
        (entry.text.len() + entry.reasoning.len() + tools) as u64
    }).sum()
}

/// A computer snapshot dates each saved reply, not the turn as a whole.
/// Skip notices, but never reach past a newer prompt or an unfinished tool round.
pub fn synced_reply_at_ms(messages: &[crate::mobile_sync::SyncedMessage]) -> Option<u64> {
    for row in messages.iter().rev() {
        let text = row.display_text.as_deref().unwrap_or(&row.content);
        match transcript::history_role(&row.role, text) {
            "assistant" if row.tool_calls.is_empty() && (!text.trim().is_empty() || !row.images.is_empty()) => {
                return crate::timing::timestamp_ms(row.created_at.as_deref()?);
            }
            "assistant" | "tool" | "user" | "jarvis_user" => return None,
            _ => continue,
        }
    }
    None
}

/// Decode synced metadata into the same prose/tool phases as cloud history.
/// Old snapshots retain visible summaries rather than guessed tool identities.
pub fn synced_transcript_entries(
    messages: Vec<crate::mobile_sync::SyncedMessage>,
) -> Vec<TranscriptEntry> {
    synced_snapshot(messages).0
}

fn synced_snapshot(
    messages: Vec<crate::mobile_sync::SyncedMessage>,
) -> (Vec<TranscriptEntry>, HashMap<u64, Vec<SessionImage>>) {
    project_synced(decode_synced(messages))
}

type DecodedMessage = (crate::mobile_sync::SyncedMessage, Vec<SessionImage>);

const TOOL_IMAGE_LABEL_PREFIX: &str = "[Attached image associated with the preceding tool result: ";

fn tool_image_label_line(line: &str) -> bool {
    let Some(label) = line.strip_prefix(TOOL_IMAGE_LABEL_PREFIX).and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    // Brackets are valid in paths (scene[1].png). An earlier closing bracket
    // outside the path instead means the label is followed by real prose.
    let mut depth = 0;
    for byte in label.bytes() {
        match byte {
            b'[' => depth += 1,
            b']' if depth == 0 => return false,
            b']' => depth -= 1,
            _ => {}
        }
    }
    depth == 0 && !label.trim().is_empty()
}

// A provider envelope may contain one label per image. Never match across
// lines: a real prompt can start with a quoted label and end with another ']'.
pub(crate) fn tool_image_label(text: &str) -> bool {
    let text = text.trim();
    text.starts_with(TOOL_IMAGE_LABEL_PREFIX)
        && text.lines().map(str::trim).all(|line| line.is_empty() || tool_image_label_line(line))
}

/// Use the same human-turn test for the wire tally, jump target and projection.
/// Older senders can put tool traffic in a provider `user` envelope.
pub fn synced_user_prompt(message: &crate::mobile_sync::SyncedMessage) -> bool {
    let text = message.display_text.as_deref().unwrap_or(&message.content);
    transcript::is_human(transcript::history_role(&message.role, text))
        && message.tool_calls.is_empty()
        && message.tool_results.is_empty()
        && !tool_image_label(text)
        && (!text.trim().is_empty() || !message.images.is_empty())
}

/// The original prompt date, never the time a tool result or sync arrived.
pub fn synced_prompt_at_ms(row: &crate::mobile_sync::SyncedMessage) -> Option<u64> {
    if !synced_user_prompt(row) { return None; }
    crate::timing::timestamp_ms(row.created_at.as_deref()?).filter(|&ms| ms > 0)
}

fn decode_synced(messages: Vec<crate::mobile_sync::SyncedMessage>) -> Vec<DecodedMessage> {
    messages
        .into_iter()
        .map(|mut message| {
            if transcript::is_human(&message.role) && !synced_user_prompt(&message) {
                message.role = "system".into();
            }
            let mut images: Vec<_> = std::mem::take(&mut message.images)
                .into_iter()
                .filter_map(|image| SessionImage::from_wire(&image.media_type, &image.data))
                .filter(|image| image.validate_attachment().is_ok())
                .collect();
            if transcript::is_human(&message.role) {
                let text = message.display_text.as_mut().unwrap_or(&mut message.content);
                files::restore(text, &mut images);
            }
            // A photo-only turn still occupies its wire ordinal if every
            // attachment failed to decode. Do not silently move that number
            // onto another prompt, or expose a path or payload as a fallback.
            if transcript::is_human(&message.role)
                && images.is_empty()
                && message
                    .display_text
                    .as_deref()
                    .unwrap_or(&message.content)
                    .trim()
                    .is_empty()
            {
                message.display_text = Some("Attachment unavailable.".into());
            }
            if message.display_text.is_some()
                || !message.tool_calls.is_empty()
                || !message.tool_results.is_empty()
            {
                // Structured messages never render the flattened compatibility body.
                message.content = String::new();
            }
            (message, images)
        })
        .collect()
}

/// Immutable page handles can cross to the background executor without copying
/// the conversation on the UI thread. Decoded attachments share their bytes.
#[derive(Clone, Default)]
pub struct SyncedPages {
    pages: Vec<std::sync::Arc<[DecodedMessage]>>,
    // Tool grouping can hide the last wire sequence in the visible projection.
    last_seq: Option<u64>,
    /// Wire sequence and original date of the newest human prompt. An
    /// undated prompt still prevents an older page lending it a start time.
    pub last_prompt: Option<(u64, Option<u64>)>,
    pub prior_prompt: Option<crate::mobile_sync::PriorPrompt>,
    /// Latest-tail authority travels with these pages, including deferred tails.
    pub prompt_count: Option<usize>,
}

pub struct SyncedSnapshot {
    pub pages: SyncedPages,
    text_bytes: u64,
    visible_prompts: usize,
    todo_finished_at_ms: Option<u64>,
    todo_replay: Box<jcode_sdk::todo::TodoSnapshot>,
    entries: Vec<TranscriptEntry>,
    images: HashMap<u64, Vec<SessionImage>>,
}

impl SyncedPages {
    pub fn first_seq(&self) -> Option<u64> {
        Some(self.pages.first()?.first()?.0.seq)
    }

    pub fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }

    /// Project across page boundaries: the first row of the old window may
    /// be the result of a tool call in the newly loaded page.
    pub fn prepend(
        mut self,
        rows: Vec<crate::mobile_sync::SyncedMessage>,
        older: bool,
    ) -> SyncedSnapshot {
        self.prior_prompt = None;
        if self.pages.is_empty() {
            self.last_seq = rows.last().map(|row| row.seq);
        }
        if self.last_prompt.is_none() {
            self.last_prompt = rows.iter().rev().find(|row| synced_user_prompt(row))
                .map(|row| (row.seq, synced_prompt_at_ms(row)));
        }
        let todo_finished_at_ms = crate::todos::completion_time(rows.iter().chain(
            self.pages.iter().flat_map(|page| page.iter().map(|(message, _)| message)),
        ));
        let rows = decode_synced(rows);
        let (entries, images) = if self.pages.is_empty() && !older {
            project_synced(rows)
        } else {
            if !rows.is_empty() {
                self.pages.insert(0, rows.into());
            }
            project_synced(self.pages.iter().flat_map(|page| page.iter().cloned()).collect())
        };
        if !older {
            self.pages.clear();
            self.prompt_count = None;
        }
        SyncedSnapshot {
            pages: self,
            text_bytes: transcript_text_bytes(&entries),
            visible_prompts: entries.iter().filter(|e| e.role == Role::User).count(),
            todo_finished_at_ms,
            todo_replay: Box::new(crate::todos::from_transcript(&entries)),
            entries,
            images,
        }
    }
}

impl SyncedSnapshot {
    pub fn entries(&self) -> &[TranscriptEntry] {
        &self.entries
    }

    pub fn images_for(&self, id: u64) -> &[SessionImage] {
        self.images.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn install(self, state: &mut SessionState) -> SyncedPages {
        state.local_turn.sandbox = None;
        state.local_turn.uploading = None;
        state.hidden_user_prompts = if self.pages.first_seq().is_none() {
            Some(0)
        } else {
            self.pages
                .prompt_count
                .and_then(|total| total.checked_sub(self.visible_prompts))
        };
        state.todo_finished_at_ms = self.todo_finished_at_ms;
        state.synced_todo_replay = Some(self.todo_replay);
        state.measured_prefix = (self.entries.len(), self.text_bytes);
        state.stored_transcript_bytes = 0;
        state.transcript = self.entries;
        state.images = self.images;
        state.tool_images.clear();
        self.pages
    }
}

fn project_synced(messages: Vec<DecodedMessage>) -> (Vec<TranscriptEntry>, HashMap<u64, Vec<SessionImage>>) {
    let mut entries: Vec<TranscriptEntry> = Vec::new();
    let mut images: HashMap<u64, Vec<SessionImage>> = HashMap::new();
    let mut used: HashSet<u64> = messages.iter().map(|(m, _)| m.seq).collect();
    let mut tool_ids: HashSet<String> = messages.iter().flat_map(|(m, _)| {
        m.tool_calls.iter().map(|c| c.id.clone())
            .chain(m.tool_results.iter().map(|r| r.tool_use_id.clone()))
    }).collect();
    for (message, photos) in messages {
        let structured = message.display_text.is_some()
            || !message.tool_calls.is_empty() || !message.tool_results.is_empty();
        let mut role = match message.role.as_str() {
            "tool" if !photos.is_empty() => Role::Assistant,
            "tool" => Role::System,
            role => {
                let text = message.display_text.as_deref().unwrap_or(&message.content);
                let Some(role) = history_role(role, text) else { continue };
                role
            }
        };
        let legacy_output = message.role == "tool" && !structured;
        let mut text = message.display_text.unwrap_or_else(|| {
            if structured { String::new() } else { message.content }
        });
        if tool_image_label(&text) {
            // An unanchored photo needs an assistant row. System rows render
            // text only, and this synthetic envelope isn't a human turn.
            text.clear();
            role = Role::Assistant;
        } else if (message.role == "tool" || !message.tool_results.is_empty())
            && text.contains(TOOL_IMAGE_LABEL_PREFIX)
        {
            // wire_payload joins blocks with blank lines in both display_text
            // and legacy tool summaries. Keep real prose and raw results intact.
            text = text.split("\n\n").filter(|block| !tool_image_label(block))
                .collect::<Vec<_>>().join("\n\n");
        }
        let mut anchor = None;
        let mut seq_available = true;
        if !text.is_empty() && !legacy_output {
            let (text, reasoning) = match message.role.as_str() {
                "assistant" => history_assistant_content(std::mem::take(&mut text)),
                _ => (std::mem::take(&mut text), String::new()),
            };
            entries.push(TranscriptEntry { id: message.seq, role, text, reasoning,
                tool_calls: vec![], is_streaming: false, is_queued: false });
            anchor = Some(message.seq);
            seq_available = false;
        }
        // Older snapshots lack call identity, name, input and success. Project
        // their output into the ordinary tool model rather than a second UI.
        // Never infer execution metadata from flattened assistant prose.
        let mut cards: Vec<ToolCall> = if legacy_output && !text.is_empty() {
            let mut id = format!("legacy-result-{}", message.seq);
            while !tool_ids.insert(id.clone()) { id.push('_'); }
            let mut card = ToolCall::new(id, "tool", ToolStatus::Unknown);
            card.output = text;
            vec![card]
        } else { Vec::new() };
        cards.extend(message.tool_calls.into_iter().filter(|tool| {
            tool.name != crate::inline_html::NAME || message.role == "assistant"
        }).map(|tool| {
            let mut card = ToolCall::new(tool.id, tool.name, ToolStatus::Running);
            card.input = tool_input_text(tool.input);
            card
        }));
        for result in message.tool_results {
            let status = if result.is_error { ToolStatus::Failed(result.content.clone()) }
                else { ToolStatus::Succeeded };
            if let Some(card) = cards.iter_mut().find(|c| c.id == result.tool_use_id) {
                if card.name == crate::inline_html::NAME && message.role != "tool" { continue; }
                card.output = result.content;
                card.status = status;
            } else if let Some(entry) = entries.iter_mut().rev()
                .find(|e| e.tool_calls.iter().any(|c| c.id == result.tool_use_id)) {
                let card = entry.tool_calls.iter_mut().find(|c| c.id == result.tool_use_id).unwrap();
                if card.name == crate::inline_html::NAME && message.role != "tool" { continue; }
                card.output = result.content;
                card.status = status;
                anchor = Some(entry.id);
            } else {
                // A paged snapshot may begin after the tool use.
                let mut card = ToolCall::new(result.tool_use_id, "tool", status);
                card.output = result.content;
                cards.push(card);
            }
        }
        if !cards.is_empty() {
            if let Some(entry) = entries.last_mut().filter(|e| e.role == Role::Assistant && !e.tool_calls.is_empty()) {
                entry.tool_calls.extend(cards);
                anchor = Some(entry.id);
            } else {
                // Mixed prose + tool messages need two phase rows. Keep the
                // stored sequence for prose and a stable disjoint ID for tools.
                let mut id = message.seq;
                if !seq_available {
                    id ^= 1 << 63;
                    while !used.insert(id) { id = id.wrapping_add(1); }
                }
                entries.push(TranscriptEntry { id, role: Role::Assistant, text: String::new(),
                    reasoning: String::new(), tool_calls: cards, is_streaming: false, is_queued: false });
                anchor = Some(id);
            }
        }
        if !photos.is_empty() {
            let id = anchor.unwrap_or_else(|| {
                entries.push(TranscriptEntry { id: message.seq, role, text: String::new(),
                    reasoning: String::new(), tool_calls: vec![], is_streaming: false, is_queued: false });
                message.seq
            });
            images.entry(id).or_default().extend(photos);
        }
    }
    (entries, images)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Notification,
    Compaction,
}

/// A user-facing system notification (iOS banner, desktop toast).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub title: String,
    pub body: String,
    pub turn: Option<AlertTurn>,
    /// Session the alert is about (taps open it, replies go to it).
    pub session_id: Option<String>,
}

/// The shell also checks this at delivery in case APNs registered after enqueue.
static REMOTE_LIVE: AtomicBool = AtomicBool::new(false);

impl Alert {
    pub fn mark_remote_live() {
        REMOTE_LIVE.store(true, Ordering::Relaxed);
    }

    pub fn remote_live() -> bool {
        REMOTE_LIVE.load(Ordering::Relaxed)
    }

    fn apple_fallback() -> bool {
        cfg!(any(target_os = "ios", test)) && !Self::remote_live()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertTurn {
    pub elapsed_secs: Option<u64>,
    pub todos: Option<(u32, u32)>,
    pub prompt: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct LocalTurn {
    /// Only a send we observed, never the start of an attach or a stream.
    started: Option<Instant>,
    /// Wall time includes suspension. Joining a turn must not claim a local send.
    started_at_ms: Option<u64>,
    /// Unlike Settings, the activity line must not reuse the previous turn's usage.
    has_usage: bool,
    /// Display only. Public session/epoch fields can change before the next attachment.
    sandbox: Option<(String, u64)>,
    /// Direct Cloud media handed off locally, before MessageAccepted. Not a byte count.
    uploading: Option<(String, u64)>,
    prompt_id: Option<u64>,
    /// The initiating local row, independent of notification preferences.
    /// A joined turn or a later injected follow-up is never this row.
    outgoing: Option<u64>,
    generated_caption: bool,
    /// The wire reports TurnStopped before the terminal Error on failure.
    stopped: Option<AlertTurn>,
    /// Only the matching Error inherits a typed stop. Keep the wire message
    /// out of the banner and alert, even if that Error has no policy code.
    stopped_block: Option<(String, ProviderBlock)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub kind: NoticeKind,
    pub message: String,
}

/// Latest observed prompt, not total billed tokens or a transcript estimate.
/// The daemon can report a cap change independently of a provider call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextWindow {
    pub used: Option<u64>,
    pub budget: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
struct PendingRecall {
    session_id: String,
    epoch: u64,
    entry: u64,
    client_id: String,
    request_id: u64,
    drained: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionState {
    pub phase: ConnectionPhase,
    pub link_health: LinkHealth,
    /// First observed loss on this attachment. Retained across backoff,
    /// progress and manual retry. The default dormant tab has no loss time.
    pub link_lost_at: Option<SystemTime>,
    /// Independent reads and deliberate idling are not a lost connection.
    pub history_failed_at: Option<SystemTime>,
    pub paused_at: Option<SystemTime>,
    pub transcript: Vec<TranscriptEntry>,
    /// Whole Cloud record, even when only a tail is loaded on the phone.
    pub stored_transcript_bytes: u64,
    /// Human prompts before this projection, not an image offset. A filtered
    /// preview or clipped window with no verified prefix has no absolute base.
    pub hidden_user_prompts: Option<usize>,
    /// Inline media keyed by the current transcript entry id.
    pub images: HashMap<u64, Vec<SessionImage>>,
    /// A history refresh assigns fresh entry ids and can regroup tool cards.
    /// Keep the exact call anchors for visible tools. Image bytes are Arc-shared.
    tool_images: HashMap<String, Vec<SessionImage>>,
    /// Explicit Cloud destination before the first attach has supplied an ID.
    pub requested_workspace: crate::Workspace,
    /// An explicit Home launch must bypass both the saved directory and recent
    /// session restore, even when the first connection needs a retry.
    pub requested_home: bool,
    /// An explicit repo choice leaves the start screen even with zero messages.
    /// The short label is display-only until attach. It is never a checkout
    /// path, a session identity or permission to send to the source computer.
    pub selected_repo: Option<String>,
    /// Unbound computer editor. This host is for display and layout only,
    /// never a session ID or authority to attach, send or fall back to Cloud.
    pub computer_draft: Option<String>,
    /// Events from a stopped transport can outlive a same-tab replacement.
    pub connection_epoch: u64,
    pub session_id: Option<String>,
    pub session_title: Option<String>,
    /// Actual usage in this conversation, independent of the inference route.
    /// None is legacy/unknown. An empty snapshot explicitly means no usage.
    pub execution_environments: Option<Vec<crate::ExecutionEnvironment>>,
    pub all_sessions: Vec<String>,
    pub session_titles: HashMap<String, String>,
    /// Newest-first session list for the sidebar (from `ApiEvent::Sessions`).
    pub session_list: Vec<jcode_sdk::SessionInfo>,
    pub is_processing: bool,
    pub is_reasoning: bool,
    /// Observed turn end or dated computer reply. Cloud history alone is undated.
    pub turn_finished_at_ms: Option<u64>,
    pub model_name: Option<String>,
    pub provider_name: Option<String>,
    /// Current serving receipt, separate from the launch runtime and picker selection.
    pub serving_route: Option<crate::ServingRoute>,
    pub available_models: Vec<String>,
    /// Every (model, provider, auth) route the session can switch to.
    pub routes: Vec<jcode_sdk::ModelRouteInfo>,
    pub reasoning_effort: Option<String>,
    /// Credential the daemon resolved (`oauth` or `api_key`).
    pub auth_method: Option<String>,
    /// OAuth account the daemon's account router picked for this session.
    pub account_label: Option<String>,
    /// Masked email supplied by the serving daemon, never the Cloud login.
    pub account_masked_email: Option<String>,
    /// Session directory on the cloud VM.
    pub working_dir: Option<String>,
    /// Last verified Git root for this directory, retained while the tab is parked.
    pub repo_root: Option<String>,
    /// Last inspected (working directory, Git branch) for this Cloud tab.
    /// Kept with the session, never shared across tabs with similar paths.
    pub git_branch: Option<(String, String)>,
    pub server_version: Option<String>,
    pub token_input: u64,
    pub token_output: u64,
    pub context_window: ContextWindow,
    pub status_detail: Option<String>,
    pub server_phase: Option<String>,
    pub error_banner: Option<String>,
    /// Display only. Refreshed on attach and after a rate/usage limit error.
    pub account_usage: Vec<crate::account_usage::AccountUsageRow>,
    pub account_usage_received: Option<std::time::Instant>,
    /// Set when the shell should request `usage` from the daemon. Take it.
    pub account_usage_wanted: bool,
    pub notices: Vec<Notice>,
    pub pending_interrupts: Vec<String>,
    /// Optimistic entry ID to transport receipt. Repeated prompts are distinct.
    interrupt_receipts: HashMap<u64, String>,
    /// Generated captions are wire/display text, not user-entered draft text.
    attachment_only: HashSet<u64>,
    supports_interrupt_ids: bool,
    pending_recall: Option<PendingRecall>,
    /// A busy composer or a later attach must not lose or inherit the draft.
    recalled_prompts: HashMap<String, VecDeque<(String, Vec<SessionImage>)>>,
    /// Direct Cloud only. These local rows are neither active queue items nor
    /// delivered prompts. Keep their media and receipt IDs through reattach.
    direct_unconfirmed: Option<HashMap<u64, DirectIssue>>,
    /// System notifications for the shell to post (drain after `apply`).
    pub alerts: Vec<Alert>,
    local_turn: LocalTurn,
    /// Server todo state (`GetTodoState`), the TUI's pinned card source.
    /// `None` on servers without the capability; the UI then replays tool calls.
    pub todo_state: Option<jcode_sdk::todo::TodoSnapshot>,
    /// Decoded once off the render path, replaced with each computer history window.
    pub(crate) synced_todo_replay: Option<Box<jcode_sdk::todo::TodoSnapshot>>,
    /// Unknown for previously completed cloud plans without dated history.
    pub todo_finished_at_ms: Option<u64>,
    next_id: u64,
    /// Transcript entries that came from the last History snapshot.
    history_len: usize,
    prompt_echoes: echo::PromptEchoes,
    /// (entry count, text bytes) of the unchanged prefix in either projection.
    /// Independent of history_len, which controls Cloud reconciliation.
    measured_prefix: (usize, u64),
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            phase: ConnectionPhase::Disconnected,
            link_health: LinkHealth::Healthy,
            link_lost_at: None,
            history_failed_at: None,
            paused_at: None,
            transcript: vec![],
            stored_transcript_bytes: 0,
            hidden_user_prompts: Some(0),
            images: HashMap::new(),
            tool_images: HashMap::new(),
            requested_workspace: crate::Workspace::Discover,
            requested_home: false,
            selected_repo: None,
            computer_draft: None,
            connection_epoch: 0,
            session_id: None,
            session_title: None,
            execution_environments: None,
            all_sessions: vec![],
            session_titles: HashMap::new(),
            session_list: vec![],
            is_processing: false,
            is_reasoning: false,
            turn_finished_at_ms: None,
            model_name: None,
            provider_name: None,
            serving_route: None,
            working_dir: None,
            repo_root: None,
            git_branch: None,
            available_models: vec![],
            routes: vec![],
            reasoning_effort: None,
            auth_method: None,
            account_label: None,
            account_masked_email: None,
            server_version: None,
            token_input: 0,
            token_output: 0,
            context_window: ContextWindow::default(),
            status_detail: None,
            server_phase: None,
            error_banner: None,
            account_usage: vec![],
            account_usage_received: None,
            account_usage_wanted: false,
            notices: vec![],
            pending_interrupts: vec![],
            interrupt_receipts: HashMap::new(),
            attachment_only: HashSet::new(),
            supports_interrupt_ids: false,
            pending_recall: None,
            recalled_prompts: HashMap::new(),
            direct_unconfirmed: None,
            alerts: vec![],
            local_turn: LocalTurn::default(),
            todo_state: None,
            synced_todo_replay: None,
            todo_finished_at_ms: None,
            next_id: 1,
            history_len: 0,
            prompt_echoes: Default::default(),
            measured_prefix: (0, 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LocalIntent {
    UserSentMessage(String),
    UserQueuedInterrupt(String),
    CancelledQueuedInterrupts,
    DismissError,
    DismissNotice(u64),
    ClearedConversation,
    Reset,
}

impl SessionState {
    /// An attached session can outgrow its catalog entry while streaming.
    /// Only measure the live tail here, not the saved prefix on every frame.
    pub fn transcript_bytes(&self) -> u64 {
        let (count, bytes) = self.measured_prefix;
        let loaded = match self.transcript.get(count..) {
            Some(tail) => bytes + transcript_text_bytes(tail),
            None => transcript_text_bytes(&self.transcript),
        };
        self.stored_transcript_bytes.max(loaded)
    }

    /// A known identity always wins over the original request. Unattached
    /// tabs keep their destination through a failure, retry or backgrounding.
    pub fn cloud_workspace(&self) -> crate::Workspace {
        self.session_id
            .as_deref()
            .map(crate::Workspace::for_session)
            .unwrap_or(self.requested_workspace)
    }

    /// Replace a synced snapshot and its inline media as one reducer update.
    pub fn apply_synced_messages(&mut self, messages: Vec<crate::mobile_sync::SyncedMessage>) {
        self.turn_finished_at_ms = synced_reply_at_ms(&messages);
        SyncedPages::default().prepend(messages, false).install(self);
    }

    /// PeekSession filters stored rows before taking the tail. Even one row
    /// can follow earlier attachment-only prompts. Keep that uncertainty on
    /// landing until the real attached History replaces this projection.
    pub fn apply_peek_history(&mut self, event: ApiEvent) {
        let ApiEvent::History { ref messages, .. } = event else {
            return;
        };
        let base = hidden_user_prompts(messages);
        self.apply(ConnectionOutput::Event(event));
        self.hidden_user_prompts = base;
    }

    /// Each continuity page replaces the last preview, never a live SDK tail or
    /// an optimistic send. Like a peek, it can omit an unknown prompt prefix.
    pub fn from_continuity_history(
        session_id: String,
        messages: Vec<HistoryMessage>,
        images: Vec<jcode_sdk::api::RenderedImage>,
        active: bool,
    ) -> Self {
        let mut state = Self::default();
        let base = hidden_user_prompts(&messages);
        state.project_history(session_id, messages, images, active);
        state.hidden_user_prompts = base;
        state
    }

    pub fn title_for(&self, session_id: &str) -> Option<&str> {
        self.session_titles.get(session_id).map(String::as_str)
    }

    /// Photos sent with the newest user prompt. Call right after the
    /// `UserSentMessage` / `UserQueuedInterrupt` intent that created it.
    pub fn attach_images_to_last_prompt(&mut self, images: Vec<SessionImage>) {
        if images.is_empty() {
            return;
        }
        if let Some(e) = self.transcript.iter().rev().find(|e| e.role == Role::User) {
            // A queued interrupt has its own receipt, not MessageAccepted.
            if self.local_turn.outgoing == Some(e.id) && self.live_direct_turn()
                && images.iter().any(|image| image.is_photo() || image.is_video())
            {
                self.local_turn.uploading = self.session_id.clone().map(|id| (id, self.connection_epoch));
            }
            self.images.insert(e.id, images);
        }
    }

    pub fn images_for(&self, entry: u64) -> &[SessionImage] {
        self.images.get(&entry).map_or(&[], Vec::as_slice)
    }

    pub fn prompt_without_caption(&mut self) {
        if let Some(row) = self.transcript.last().filter(|e| self.images.contains_key(&e.id)) {
            if row.is_queued {
                self.attachment_only.insert(row.id);
            } else if self.local_turn.outgoing == Some(row.id) {
                self.local_turn.generated_caption = true;
            }
        }
    }

    /// Bind the newly queued row to its request. Repeated prompts are distinct.
    pub fn bind_queued_interrupt(&mut self, request_id: u64) {
        if let Some(row) = self.transcript.last().filter(|e| e.is_queued) {
            self.interrupt_receipts.entry(row.id).or_insert_with(|| crate::connection::interrupt_client_id(request_id));
        }
    }

    pub fn unsent_prompt(&self, entry: u64) -> bool {
        !self.interrupt_receipts.contains_key(&entry) && self.pending_position(entry).is_some()
    }

    /// Only a local hold can be withdrawn without a server receipt.
    pub fn take_unsent_prompt(&mut self, entry: u64) -> Option<(String, Vec<SessionImage>)> {
        if self.interrupt_receipts.contains_key(&entry) { return None; }
        self.withdraw_prompt(entry)
    }

    fn recall_ids(&self, entry: u64) -> Option<(&str, &str)> {
        let sid = self.session_id.as_deref().filter(|s| !s.trim().is_empty())?;
        let id = self.interrupt_receipts.get(&entry)?;
        (self.phase == ConnectionPhase::Connected && self.supports_interrupt_ids
            && self.pending_recall.is_none() && !self.has_recalled_prompt()
            && self.interrupt_receipts.values().filter(|other| *other == id).count() == 1
            && self.pending_position(entry).is_some()).then_some((sid, id))
    }

    pub fn can_recall_interrupt(&self, entry: u64) -> bool {
        self.direct_unconfirmed.is_none() && self.recall_ids(entry).is_some()
    }

    /// Check again on lift: an SDK injection or a direct worker claim may
    /// have taken place while the row was moving.
    pub fn can_recall_now(&self, entry: u64, connection: &crate::Connection) -> bool {
        self.recall_ids(entry).is_some_and(|(sid, id)| connection.recall_ready(sid, id))
    }

    /// Only succeeds while this exact request is still waiting on the phone.
    /// No HTTP operation can subsequently claim the same ticket.
    pub fn take_waiting_interrupt(&mut self, entry: u64, connection: &crate::Connection) -> Option<(String, Vec<SessionImage>)> {
        self.direct_unconfirmed.as_ref()?;
        let (sid, id) = self.recall_ids(entry)?;
        if !connection.take_waiting_interrupt(sid, id) { return None; }
        self.withdraw_prompt(entry)
    }

    /// Keep the current pump alive until the single targeted receipt settles.
    pub fn recall_in_flight(&self) -> bool {
        self.pending_recall.is_some()
    }

    /// Automatic tab replacement must preserve both a pending receipt and
    /// returned drafts, even while another session ID hides them from restore.
    pub fn owns_recall(&self) -> bool {
        self.recall_in_flight() || !self.recalled_prompts.is_empty()
    }

    pub fn recalling_interrupt(&self, entry: u64) -> bool {
        self.pending_recall.as_ref().is_some_and(|r| r.entry == entry && r.epoch == self.connection_epoch
            && self.session_id.as_ref() == Some(&r.session_id))
    }

    pub fn request_recall(&mut self, entry: u64, connection: &crate::Connection) -> bool {
        if !self.can_recall_interrupt(entry) { return false; }
        let session_id = self.session_id.clone().unwrap();
        let client_id = self.interrupt_receipts[&entry].clone();
        let Some(request_id) = connection.recall_interrupt(&session_id, &client_id) else {
            self.notice(NoticeKind::Info, RECALL_FAILED);
            return false;
        };
        self.pending_recall = Some(PendingRecall {
            session_id, epoch: self.connection_epoch, entry, client_id, request_id, drained: false,
        });
        true
    }

    /// A locally withdrawn voice segment must not share the composer or
    /// attachment tray with an earlier dictation that can still fail.
    pub fn stage_recalled_prompt(&mut self, text: String, images: Vec<SessionImage>) -> bool {
        if self.pending_recall.is_some() || self.has_recalled_prompt() { return false; }
        self.defer_voice_draft(text, images)
    }

    /// A failed dictation cannot overwrite a withdrawal or inflate the next
    /// draft past its transport limits. Keep each whole message for review.
    pub fn defer_voice_draft(&mut self, text: String, images: Vec<SessionImage>) -> bool {
        let Some(sid) = self.session_id.clone() else { return false };
        self.recalled_prompts.entry(sid).or_default().push_back((text, images));
        true
    }

    /// A link or notification prompt interrupted before dispatch has no
    /// receipt. Keep it apart from the editor, scoped to its destination.
    pub fn save_unsent_prompt(&mut self, session_id: String, text: String) {
        if !text.trim().is_empty() {
            self.recalled_prompts.entry(session_id).or_default().push_back((text, Vec::new()));
        }
    }

    pub fn recalled_attachment_count(&self) -> usize {
        self.recalled_prompts.values().flatten().map(|(_, items)| items.len()).sum()
    }

    pub fn has_recalled_prompt(&self) -> bool {
        self.session_id.as_ref().is_some_and(|sid| self.recalled_prompts.contains_key(sid))
    }

    pub fn take_recalled_prompt(&mut self) -> Option<(String, Vec<SessionImage>)> {
        let sid = self.session_id.as_ref()?;
        let drafts = self.recalled_prompts.get_mut(sid)?;
        let prompt = drafts.pop_front();
        if drafts.is_empty() {
            self.recalled_prompts.remove(sid);
        }
        prompt
    }

    fn refuse_recall(&mut self) {
        if let Some(r) = self.pending_recall.take() {
            if r.drained && let Some((n, index)) = self.pending_position(r.entry) {
                self.pending_interrupts.remove(n);
                self.interrupt_receipts.remove(&r.entry);
                self.attachment_only.remove(&r.entry);
                self.transcript[index].is_queued = false;
            }
            self.notice(NoticeKind::Info, RECALL_FAILED);
        }
    }

    fn finish_recall(&mut self, session_id: String, request_id: u64, client_id: String, cancelled: bool) {
        let Some(r) = &self.pending_recall else { return };
        if r.request_id != request_id || r.session_id != session_id || r.client_id != client_id { return; }
        if cancelled && self.recalling_interrupt(r.entry) && self.interrupt_receipts.get(&r.entry) == Some(&client_id)
            && let Some(prompt) = self.withdraw_prompt(r.entry)
        {
            self.pending_recall = None;
            self.recalled_prompts.entry(session_id).or_default().push_front(prompt);
        } else {
            self.refuse_recall();
        }
    }

    pub fn has_pending_interrupts(&self) -> bool {
        !self.pending_interrupts.is_empty()
    }

    pub fn interrupt_unconfirmed(&self, entry: u64) -> bool {
        self.direct_unconfirmed.as_ref().is_some_and(|ids| ids.contains_key(&entry))
    }

    pub fn turn_started(&self) -> Option<Instant> {
        self.local_turn.started
    }

    /// The original send or a server-confirmed start for this attachment.
    pub fn turn_started_at_ms(&self) -> Option<u64> {
        self.local_turn.started_at_ms
    }

    /// Latest reported provider call in this turn, not a cumulative total.
    pub fn live_tokens(&self) -> Option<(u64, u64)> {
        self.local_turn.has_usage.then_some((self.token_input, self.token_output))
    }

    fn live_direct_turn(&self) -> bool {
        self.phase == ConnectionPhase::Connected
            && self.is_processing
            // HelloOk enables this only for mobile.cloud.v1, even with no queued rows.
            && self.direct_unconfirmed.is_some()
            && self.session_id.as_deref().is_some_and(crate::execution::is_execution_session)
    }

    fn current_direct_report(&self, report: &Option<(String, u64)>) -> bool {
        report.as_ref().is_some_and(|(session, epoch)| {
            self.connection_epoch == *epoch && self.session_id.as_ref() == Some(session) && self.live_direct_turn()
        })
    }

    pub fn uploading_media(&self) -> bool {
        self.current_direct_report(&self.local_turn.uploading)
    }

    /// A connected sandbox in the current chat. Even an empty typed list
    /// supersedes the turn-only selection sent by older gateways.
    pub fn sandbox_active(&self) -> bool {
        if let Some(rows) = &self.execution_environments {
            return self.phase == ConnectionPhase::Connected && rows.iter().any(|row| {
                row.kind == crate::EnvironmentKind::Sandbox && row.state != crate::EnvironmentState::Offline
            });
        }
        self.current_direct_report(&self.local_turn.sandbox)
    }

    fn fresh_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn entry(&mut self, role: Role, text: impl Into<String>) -> TranscriptEntry {
        TranscriptEntry {
            id: self.fresh_id(),
            role,
            text: text.into(),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        }
    }

    fn notice(&mut self, kind: NoticeKind, message: impl Into<String>) {
        let id = self.fresh_id();
        self.notices.push(Notice { id, kind, message: message.into() });
    }

    pub fn apply_intent(&mut self, intent: LocalIntent) {
        match intent {
            LocalIntent::UserSentMessage(text) => {
                self.turn_finished_at_ms = None;
                let e = self.entry(Role::User, text);
                self.local_turn = LocalTurn {
                    started: Some(Instant::now()),
                    started_at_ms: Some(crate::timing::now_ms()),
                    prompt_id: Alert::apple_fallback().then_some(e.id),
                    outgoing: self.direct_unconfirmed.is_some().then_some(e.id),
                    ..Default::default()
                };
                self.server_phase = None;
                self.status_detail = None;
                self.transcript.push(e);
                self.is_processing = true;
                self.error_banner = None;
            }
            LocalIntent::UserQueuedInterrupt(text) => {
                let mut e = self.entry(Role::User, text.clone());
                e.is_queued = true;
                self.transcript.push(e);
                self.pending_interrupts.push(text);
            }
            LocalIntent::CancelledQueuedInterrupts => {
                for e in self.transcript.iter().filter(|e| e.is_queued) {
                    self.images.remove(&e.id);
                }
                self.transcript.retain(|e| !e.is_queued);
                self.pending_interrupts.clear();
                self.interrupt_receipts.clear();
                self.attachment_only.clear();
                self.pending_recall = None;
                if let Some(ids) = &mut self.direct_unconfirmed { ids.clear(); }
            }
            LocalIntent::DismissError => {
                self.error_banner = None;
            }
            LocalIntent::DismissNotice(id) => self.notices.retain(|n| n.id != id),
            LocalIntent::ClearedConversation => {
                self.serving_route = None;
                if let Some(rows) = &mut self.execution_environments { rows.clear(); }
                self.context_window = ContextWindow::default();
                self.turn_finished_at_ms = None;
                self.clear_transcript();
                self.hidden_user_prompts = Some(0);
                self.pending_interrupts.clear();
                self.interrupt_receipts.clear();
                self.attachment_only.clear();
                self.pending_recall = None;
                if let Some(ids) = &mut self.direct_unconfirmed { ids.clear(); }
                self.synced_todo_replay = None;
                self.local_turn = LocalTurn::default();
                self.is_processing = false;
                self.is_reasoning = false;
                self.error_banner = None;
            }
            LocalIntent::Reset => {
                let next_id = self.next_id;
                *self = SessionState { next_id, ..Default::default() };
            }
        }
    }

    pub fn apply(&mut self, output: ConnectionOutput) {
        match output {
            ConnectionOutput::LinkHealth(health) => {
                if self.phase == ConnectionPhase::Connected {
                    if health == LinkHealth::Interrupted {
                        self.link_lost_at.get_or_insert_with(SystemTime::now);
                    } else {
                        self.link_lost_at = None;
                    }
                    self.link_health = health;
                }
                return;
            }
            ConnectionOutput::HistoryUnavailable => {
                if self.phase == ConnectionPhase::Connected {
                    self.history_failed_at.get_or_insert_with(SystemTime::now);
                }
                return;
            }
            ConnectionOutput::InterruptQueueChanged => return,
            ConnectionOutput::ActiveTurnStarted { session_id, started_at_ms } => {
                if self.live_direct_turn()
                    && self.session_id.as_ref() == Some(&session_id)
                    && started_at_ms > 0 && started_at_ms <= crate::timing::now_ms()
                {
                    self.local_turn.started_at_ms.get_or_insert(started_at_ms);
                }
                return;
            }
            ConnectionOutput::ServingRoute { session_id, route } => {
                if self.phase == ConnectionPhase::Connected && !session_id.is_empty()
                    && self.session_id.as_ref() == Some(&session_id)
                {
                    self.serving_route = Some(route);
                }
                return;
            }
            ConnectionOutput::FollowUpNotSent { session_id, client_id, message } => {
                self.reject_follow_up(&session_id, &client_id, message);
                return;
            }
            ConnectionOutput::ExecutionEnvironments { session_id, environments } => {
                if self.phase == ConnectionPhase::Connected && !session_id.is_empty()
                    && self.session_id.as_ref() == Some(&session_id)
                {
                    self.local_turn.sandbox = None;
                    self.execution_environments = Some(environments);
                }
                return;
            }
            ConnectionOutput::Phase(p) => self.apply_phase(p),
            ConnectionOutput::Event(e) => self.apply_event(e),
            ConnectionOutput::InterruptRecall { session_id, request_id, client_id, cancelled } => {
                self.finish_recall(session_id, request_id, client_id, cancelled)
            }
            ConnectionOutput::CachedSessions(sessions) | ConnectionOutput::StartupSessions(sessions) => {
                self.apply_event(ApiEvent::Sessions { sessions })
            }
        }
        if self.is_processing || self.is_reasoning {
            self.turn_finished_at_ms = None;
        }
    }

    fn apply_phase(&mut self, phase: ConnectionPhase) {
        // Use wall time to include time suspended on a phone. These clocks
        // never authorize reconnects, delivery, or other network operations.
        if phase != ConnectionPhase::Sleeping {
            self.paused_at = None;
        }
        match &phase {
            ConnectionPhase::Reconnecting { .. } | ConnectionPhase::Disconnected => {
                self.link_lost_at.get_or_insert_with(SystemTime::now);
            }
            ConnectionPhase::Sleeping => {
                self.paused_at.get_or_insert_with(SystemTime::now);
                self.link_lost_at = None;
            }
            ConnectionPhase::Connected => self.link_lost_at = None,
            // Neither a new attempt nor giving up proves recovery. A fatal
            // error on first attachment is not by itself evidence of a loss.
            _ => {}
        }
        if phase != ConnectionPhase::Connected {
            self.link_health = LinkHealth::Healthy;
            self.history_failed_at = None;
            self.serving_route = None;
            self.local_turn.sandbox = None;
            self.local_turn.uploading = None;
            crate::environments::settle(&mut self.execution_environments);
            self.context_window = ContextWindow::default();
            self.refuse_recall();
            self.supports_interrupt_ids = false;
        }
        self.phase = phase.clone();
        match phase {
            ConnectionPhase::Connected => self.error_banner = None,
            ConnectionPhase::Failed { reason } => {
                self.mark_unconfirmed_interrupts();
                self.error_banner = Some(reason);
                self.local_turn = LocalTurn::default();
                self.is_processing = false;
                self.is_reasoning = false;
                self.server_phase = None;
                self.status_detail = None;
            }
            ConnectionPhase::Disconnected | ConnectionPhase::Sleeping | ConnectionPhase::Reconnecting { .. } => {
                self.mark_unconfirmed_interrupts();
                self.local_turn = LocalTurn::default();
                self.is_processing = false;
                self.is_reasoning = false;
                self.server_phase = None;
                self.status_detail = None;
                self.finish_streaming();
            }
            ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. } => {}
        }
    }

    /// Rate limits show the account router so the user can see what is left.
    fn show_error(&mut self, message: String) {
        if crate::account_usage::is_rate_limit(&message) {
            self.account_usage_wanted = true;
        }
        self.error_banner = Some(message);
    }

    /// The account the router picked for this session, for highlighting.
    pub fn is_active_account(&self, row: &crate::account_usage::AccountUsageRow) -> bool {
        let provider = self.provider_name.as_deref().unwrap_or_default().to_ascii_lowercase();
        let same_provider = provider.contains(row.provider) || (row.provider == "anthropic" && provider.contains("claude"));
        same_provider && self.auth_method.as_deref() != Some("api_key") && (self.account_label.as_deref() == Some(row.label.as_str())
            || self.account_masked_email.as_deref() == Some(row.name.as_str()))
    }

    fn alert_turn(&self) -> Option<AlertTurn> {
        if !self.is_processing || !Alert::apple_fallback() {
            return None;
        }
        let elapsed_secs = self.local_turn.started.map(|start| start.elapsed().as_secs());
        let replay;
        let snapshot = match &self.todo_state {
            Some(snapshot) => snapshot,
            None => {
                replay = crate::todos::from_transcript(&self.transcript);
                &replay
            }
        };
        let mut done = 0;
        let mut total = 0;
        for item in &snapshot.todos {
            if !jcode_sdk::todo::todo_status_is_cancelled(&item.status) {
                total += 1;
                done += u32::from(jcode_sdk::todo::todo_status_is_completed(&item.status));
            }
        }
        let prompt = self.local_turn.prompt_id
            .and_then(|id| self.transcript.iter().rev().find(|e| e.id == id && e.role == Role::User && !e.is_queued))
            .and_then(|e| user_prompt_text(&e.text)).unwrap_or_default().to_owned();
        Some(AlertTurn {
            elapsed_secs,
            todos: (total > 0).then_some((done, total)),
            prompt,
        })
    }

    fn alert(&mut self, body: impl Into<String>, turn: Option<AlertTurn>) {
        if Alert::remote_live() { return; }
        let title = self.session_title.as_deref().map(str::trim)
            .filter(|title| !title.is_empty()).unwrap_or("jcode").to_owned();
        let body = notification_preview(&body.into(), 180);
        let session_id = self.session_id.clone();
        let alert = Alert { title, body, session_id, turn };
        if self.alerts.last() != Some(&alert) {
            self.alerts.push(alert);
        }
    }

    fn last_reply_preview(&self) -> String {
        self.transcript
            .iter()
            .rev()
            .take_while(|e| !e.is_prompt())
            .filter(|e| e.role == Role::Assistant)
            .map(|e| assistant_display_text(&e.text, e.is_streaming))
            .find(|text| !text.trim().is_empty())
            .map(|text| text.into_owned())
            .unwrap_or_else(|| "Finished without a text response".into())
    }

    fn turn_over(&mut self) {
        crate::environments::settle(&mut self.execution_environments);
        // Idle heartbeats and the TurnDone following a stop must not restart the clock.
        if self.is_processing || self.is_reasoning {
            self.turn_finished_at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64);
        }
        self.local_turn = LocalTurn::default();
        self.is_processing = false;
        self.is_reasoning = false;
        self.server_phase = None;
        self.status_detail = None;
        self.finish_streaming();
    }

    fn clear_transcript(&mut self) {
        self.transcript.clear();
        self.history_len = 0;
        self.prompt_echoes = Default::default();
        self.measured_prefix = (0, 0);
        self.stored_transcript_bytes = 0;
        self.images.clear();
        self.tool_images.clear();
    }

    fn forget_session(&mut self) {
        self.serving_route = None;
        self.execution_environments = None;
        self.clear_transcript();
        self.context_window = ContextWindow::default();
        self.provider_name = None;
        self.model_name = None;
        self.reasoning_effort = None;
        self.auth_method = None;
        self.account_label = None;
        self.account_masked_email = None;
        self.account_usage.clear();
        self.account_usage_received = None;
    }

    fn update_route(
        &mut self,
        provider: Option<String>,
        model: Option<String>,
        reasoning_effort: Option<String>,
        auth_method: Option<String>,
        account_label: Option<String>,
        account_masked_email: Option<String>,
    ) {
        // Identity events are authoritative snapshots. An absent account
        // means the route has none (API key, or no OAuth).
        let email = account_masked_email.filter(|_| auth_method.as_deref() != Some("api_key"));
        let changed_model = (provider.is_some() && provider != self.provider_name)
            || (model.is_some() && model != self.model_name);
        if changed_model
            || auth_method != self.auth_method
            || account_label != self.account_label
            || email != self.account_masked_email
        {
            self.context_window = ContextWindow::default();
            // Direct Cloud serializes its own display snapshots with the
            // stream. A persistent daemon's push supersedes its previous poll.
            if self.direct_unconfirmed.is_none() {
                self.serving_route = None;
            }
        }
        self.auth_method = auth_method;
        self.account_label = account_label;
        self.account_masked_email = email;
        if provider.is_some() {
            self.provider_name = provider;
        }
        if model.is_some() {
            self.model_name = model;
        }
        if changed_model || reasoning_effort.is_some() {
            self.reasoning_effort = reasoning_effort;
        }
    }

    fn apply_event(&mut self, event: ApiEvent) {
        use ApiEvent::*;
        match event {
            HelloOk { server, capabilities, .. } => {
                self.local_turn.sandbox = None;
                self.local_turn.uploading = None;
                self.refuse_recall();
                self.server_version = Some(server);
                self.supports_interrupt_ids = capabilities.iter().any(|s| s == "soft_interrupt_ids");
                if capabilities.iter().any(|s| s == "mobile.cloud.v1") {
                    self.direct_unconfirmed.get_or_insert_default();
                } else {
                    self.direct_unconfirmed = None;
                }
            }
            TodoState { session_id, state } => {
                if self.session_id.as_deref().is_none_or(|s| s == session_id) {
                    if !crate::todos::finished(&state) {
                        self.todo_finished_at_ms = None;
                    } else if self.todo_state.as_ref().is_some_and(|prior| {
                        !prior.todos.is_empty() && !crate::todos::finished(prior)
                    }) {
                        self.todo_finished_at_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64);
                    }
                    self.synced_todo_replay = None;
                    self.todo_state = Some(state);
                }
            }
            Attached { session } => {
                self.serving_route = None;
                // Even a busy reattach to the same session needs a fresh live report.
                self.local_turn.sandbox = None;
                self.local_turn.uploading = None;
                if self.direct_unconfirmed.is_some() { self.status_detail = None; }
                // An optional one-shot request on this attachment. It neither
                // wakes a parked workspace nor delays history or message sends.
                self.account_usage_wanted = true;
                self.account_usage_received = None;
                self.account_usage.clear();
                self.context_window = ContextWindow::default();
                self.requested_home = false;
                if self.session_id.as_deref() != Some(session.session_id.as_str()) {
                    if self.session_id.is_some() {
                        self.forget_session();
                        self.apply_intent(LocalIntent::CancelledQueuedInterrupts);
                    }
                    self.hidden_user_prompts = Some(0);
                    self.local_turn = LocalTurn::default();
                    self.server_phase = None;
                    self.status_detail = None;
                    self.turn_finished_at_ms = None;
                    self.todo_state = None;
                    self.synced_todo_replay = None;
                    self.todo_finished_at_ms = None;
                    self.account_masked_email = None;
                    self.repo_root = None;
                    self.git_branch = None;
                }
                if let Some(t) = session.title.clone() {
                    self.session_title = Some(t.clone());
                    self.session_titles.insert(session.session_id.clone(), t);
                }
                if let Some(d) = session.working_dir.clone().filter(|d| !d.trim().is_empty()) {
                    if self.working_dir.as_ref() != Some(&d) {
                        self.repo_root = None;
                        self.git_branch = None;
                    }
                    self.working_dir = Some(d);
                }
                self.is_processing = crate::connection::session_is_busy(&session.status);
                if !self.is_processing { self.local_turn = LocalTurn::default(); }
                if let Some(bytes) = session.transcript_bytes {
                    self.stored_transcript_bytes = bytes;
                }
                self.session_id = Some(session.session_id);
            }
            Sessions { mut sessions } => {
                sessions.retain(crate::startup_sessions::has_history);
                self.all_sessions = sessions.iter().map(|s| s.session_id.clone()).collect();
                self.session_list = sessions.clone();
                for s in sessions {
                    if self.session_id.as_ref() == Some(&s.session_id) && let Some(bytes) = s.transcript_bytes {
                        self.stored_transcript_bytes = bytes;
                    }
                    if let Some(t) = s.title {
                        self.session_titles.insert(s.session_id, t);
                    }
                }
            }
            History { session_id, messages, images } => {
                self.history_failed_at = None;
                self.apply_history(session_id, messages, images);
            }
            SidePaneImages { session_id, images }
                if self.session_id.as_ref().is_none_or(|id| id == &session_id) => {
                self.session_id.get_or_insert(session_id);
                self.apply_rendered_images(images);
            }
            TextDelta { text, .. } => {
                self.is_processing = true;
                self.with_streaming_assistant(AssistantPhase::Text, |e| e.text.push_str(&text))
            }
            TextReplace { text, .. } => self.with_streaming_assistant(AssistantPhase::Text, |e| e.text = text),
            // The text of this response ended; tools may still run, and they
            // update their cards in place.
            TextDone { .. } => self.finish_streaming(),
            ReasoningDelta { text, .. } => {
                self.is_reasoning = true;
                self.with_streaming_assistant(AssistantPhase::Reasoning, |e| e.reasoning.push_str(&text));
            }
            ReasoningDone { .. } => {
                self.is_reasoning = false;
                if self.transcript.last().is_some_and(|e| !e.reasoning.is_empty()) {
                    self.finish_streaming();
                }
            },
            // A late event from the previous session must not complete a card
            // with the same call ID in this tab.
            ToolStart { session_id, .. } | ToolInputDelta { session_id, .. }
            | ToolCall { session_id, .. } | ToolExec { session_id, .. } | ToolDone { session_id, .. }
                if self.session_id.as_ref().is_some_and(|id| id != &session_id) => {}
            ToolStart { call_id, name, .. } => {
                if self.find_tool(&call_id).is_none() {
                    self.with_streaming_assistant(AssistantPhase::Tools, |e| {
                        e.tool_calls.push(self::ToolCall::new(call_id, name, ToolStatus::StreamingInput))
                    })
                }
            }
            ToolInputDelta { call_id, delta, .. } => match self.find_tool(&call_id) {
                Some(t) if t.settled_preview() => {}
                Some(t) => t.input.push_str(&delta),
                None => self.with_streaming_assistant(AssistantPhase::Tools, |e| {
                    let mut t = self::ToolCall::new(call_id, "", ToolStatus::StreamingInput);
                    t.input = delta;
                    e.tool_calls.push(t);
                }),
            },
            ToolCall { call_id, name, input, .. } => {
                let input = match input {
                    serde_json::Value::String(s) => s,
                    v => serde_json::to_string_pretty(&v).unwrap_or_default(),
                };
                match self.find_tool(&call_id) {
                    Some(t) if t.settled_preview() => {}
                    Some(t) => {
                        t.input = input;
                        fill_name(t, name);
                    }
                    None => self.with_streaming_assistant(AssistantPhase::Tools, |e| {
                        let mut t = self::ToolCall::new(call_id, name, ToolStatus::Running);
                        t.input = input;
                        e.tool_calls.push(t);
                    }),
                }
            }
            ToolExec { call_id, name, .. } => match self.find_tool(&call_id) {
                Some(t) if t.settled_preview() => {}
                Some(t) => {
                    t.status = ToolStatus::Running;
                    fill_name(t, name);
                }
                None => self.with_streaming_assistant(AssistantPhase::Tools, |e| {
                    e.tool_calls.push(self::ToolCall::new(call_id, name, ToolStatus::Running))
                }),
            },
            ToolDone { call_id, name, output, error, .. } => {
                let status = error.map(ToolStatus::Failed).unwrap_or(ToolStatus::Succeeded);
                match self.find_tool(&call_id) {
                    Some(t) if t.settled_preview() => {}
                    Some(t) if t.name == crate::inline_html::NAME && t.name != name => {
                        t.status = ToolStatus::Unknown;
                    }
                    Some(t) => {
                        t.output = output;
                        t.status = status;
                        fill_name(t, name);
                    }
                    None => self.with_streaming_assistant(AssistantPhase::Tools, |e| {
                        let mut t = self::ToolCall::new(call_id, name, status);
                        t.output = output;
                        e.tool_calls.push(t);
                    }),
                }
            }
            ConnectionPhase { session_id, .. } | BackgroundProgress { session_id, .. }
                if self.session_id.as_ref().is_some_and(|id| id != &session_id) => {}
            TokenUsage { session_id, input, output, cache_read_input, cache_creation_input, effective_budget }
                if self.session_id.as_ref() == Some(&session_id) => {
                self.token_input = input;
                self.token_output = output;
                self.local_turn.has_usage = self.is_processing || self.is_reasoning;
                // Anthropic splits prompt cache reads/writes out of input.
                // OpenAI includes them. Output is not part of this prompt.
                let used = jcode_compaction_core::effective_context_tokens_from_usage(
                    self.provider_name.as_deref().unwrap_or_default(),
                    input, cache_read_input, cache_creation_input,
                );
                self.context_window = ContextWindow {
                    used: (used > 0).then_some(used),
                    budget: effective_budget.filter(|&n| n > 0),
                };
            }
            ContextCapChanged { session_id, effective_budget, .. }
                if self.session_id.as_ref() == Some(&session_id) => {
                self.context_window.budget = (effective_budget > 0).then_some(effective_budget);
            }
            ConnectionPhase { phase, .. } => {
                self.server_phase = if phase.is_empty() { None } else { Some(phase) }
            }
            // A create subscribes before it knows the new session ID. Foreign
            // terminal events must not drain our pending rows or settle a recall.
            SessionStatus { session_id, .. } | MessageAccepted { session_id, .. }
            | TurnDone { session_id, .. } | TurnStopped { session_id, .. }
                if self.session_id.as_ref().is_some_and(|id| id != &session_id) => {}
            SessionStatus { status, .. } => match status.as_str() {
                "running" | "processing" => self.is_processing = true,
                "idle" | "cancelled" => self.turn_over(),
                _ => {}
            },
            MessageAccepted { .. } => {
                self.local_turn.sandbox = None;
                self.local_turn.uploading = None;
                self.is_processing = true;
                if let Some(id) = self.local_turn.outgoing { self.record_receipt(&[id]); }
            }
            SoftInterruptInjected { session_id, client_ids, display_role, .. } => {
                if self.session_id.as_deref().is_some_and(|id| id != session_id)
                    || (self.direct_unconfirmed.is_some() && (client_ids.is_empty() || display_role.is_none()))
                    || !transcript::confirms_input(display_role.as_deref()) {
                    return;
                }
                // A capable server's ID-less injection belongs to another client.
                if client_ids.is_empty() && !self.supports_interrupt_ids {
                    self.resolve_pending_interrupt(None);
                }
                let count = client_ids.len();
                let resolved: Vec<_> = client_ids.iter()
                    .filter_map(|id| self.resolve_pending_interrupt(Some(id))).collect();
                if !resolved.is_empty() && resolved.len() == count {
                    self.record_receipt(&resolved);
                }
            }
            // No request or session identity. Only the SDK waiter can confirm a recall.
            SoftInterruptsCancelled { .. } => {}
            TurnDone { pending_soft_interrupts, .. } => {
                if self.is_processing && !Alert::remote_live() {
                    let turn = self.alert_turn();
                    self.alert(self.last_reply_preview(), turn);
                }
                self.turn_over();
                if pending_soft_interrupts.unwrap_or(0) == 0 { self.drain_pending_interrupts(); }
            }
            TurnStopped { reason, message, provider_stop_reason, .. } => {
                let stopped = if reason == TurnStopReason::Interrupted { None } else { self.alert_turn() };
                self.turn_over();
                self.local_turn.stopped = stopped;
                // A persistent server may stop, report an error, and *then*
                // announce waiting inputs in TurnDone. Preserve those IDs.
                if self.direct_unconfirmed.is_some() || !self.supports_interrupt_ids {
                    self.drain_pending_interrupts();
                }
                match reason {
                    TurnStopReason::Interrupted => self.notice(NoticeKind::Info, "Interrupted"),
                    _ => {
                        // ProviderGuardrail alone also covers empty upstream responses.
                        if let Some(block) = ProviderBlock::from_stop(provider_stop_reason.as_deref(), &message) {
                            self.local_turn.stopped_block = Some((message, block));
                            self.error_banner = Some(block.detail().into());
                        } else {
                            self.show_error(if message.is_empty() { "The turn stopped".into() } else { message });
                        }
                    }
                }
            }
            Error { code, message } => {
                self.mark_unconfirmed_interrupts();
                let repeated = self.local_turn.stopped_block.take()
                    .filter(|(stopped, _)| stopped == &message).map(|(_, block)| block);
                let turn = self.alert_turn().or_else(|| self.local_turn.stopped.take()
                    .filter(|_| repeated.is_some() || self.error_banner.as_deref() == Some(&message)));
                if code == jcode_sdk::api::ErrorCode::InvalidRequest {
                    self.reject_direct_prompt(&message);
                }
                self.turn_over();
                if let Some(block) = repeated.or_else(|| ProviderBlock::from_error(&message)) {
                    self.alert(format!("{}: {}", ProviderBlock::TITLE, block.detail()), turn);
                    // Don't resurrect a notice dismissed between TurnStopped and Error.
                    if repeated.is_none() { self.error_banner = Some(block.detail().into()); }
                } else {
                    self.alert(format!("Error: {message}"), turn);
                    self.show_error(message);
                }
            }
            RuntimeCommandResult { command: jcode_sdk::RuntimeCommand::Info, data, session_id, .. }
                if self.session_id.as_ref() == Some(&session_id) && self.live_direct_turn() =>
            {
                // The direct adapter has already projected this to a local,
                // display-only label. It never becomes a row or activity proof.
                if let Some(detail) = data.get(crate::execution::RUNTIME_DETAIL) {
                    self.status_detail = detail.as_str().map(str::to_owned);
                }
                if self.execution_environments.is_none()
                    && let Some(active) = data.get(crate::execution::SANDBOX_ACTIVE).and_then(|v| v.as_bool())
                {
                    self.local_turn.sandbox = active.then_some((session_id, self.connection_epoch));
                }
            }
            RuntimeCommandResult { command: jcode_sdk::RuntimeCommand::Usage, data, session_id, .. }
                if self.session_id.as_deref() == Some(session_id.as_str()) =>
            {
                self.account_usage = crate::account_usage::parse(&data);
                self.account_usage_received = Some(std::time::Instant::now());
            }
            RuntimeInfo { session_id, .. } | ModelInfo { session_id, .. }
            | Models { session_id, .. } | Compacted { session_id, .. }
                if self.session_id.as_ref().is_some_and(|id| id != &session_id) => {}
            RuntimeInfo { provider, model, reasoning_effort, auth_method, account_label, account_masked_email, routes, .. } => {
                if !routes.is_empty() {
                    self.routes = routes;
                }
                self.update_route(provider, model, reasoning_effort, auth_method, account_label, account_masked_email);
            }
            ModelInfo { provider, model, reasoning_effort, auth_method, account_label, account_masked_email, .. } => {
                self.update_route(provider, model, reasoning_effort, auth_method, account_label, account_masked_email);
            }
            Models { models, current, .. } => {
                self.available_models = models;
                // A catalog requested on attach can arrive after a switch or
                // stream update. Only use its selection as a legacy fallback.
                if current.is_some() && self.model_name.is_none() && self.serving_route.is_none() {
                    self.context_window = ContextWindow::default();
                    self.model_name = current;
                }
            }
            Compacted { message, .. } => {
                self.context_window.used = None;
                self.notice(NoticeKind::Compaction, message);
            }
            SessionRenamed { session_id, display_title, .. } => {
                if self.session_id.is_none() || self.session_id.as_deref() == Some(&session_id) {
                    self.session_title = Some(display_title.clone());
                }
                self.session_titles.insert(session_id, display_title);
            }
            WakeRequested { notification, .. } => {
                self.alert(notification.clone(), None);
                self.notice(NoticeKind::Notification, notification)
            }
            SessionRecovery { reconnect_notice: Some(n), .. } => self.notice(NoticeKind::Info, n),
            BackgroundProgress { label, summary, done, .. } => {
                self.status_detail = if done { None } else { Some(format!("{label}: {summary}")) }
            }
            _ => {}
        }
    }

    fn apply_rendered_images(&mut self, images: Vec<jcode_sdk::api::RenderedImage>) {
        use jcode_sdk::api::RenderedImageAnchor;
        for image in images {
            let Some(decoded) = SessionImage::from_wire(&image.media_type, &image.data) else { continue };
            if decoded.bytes.is_empty() { continue; }
            let target = match &image.anchor {
                Some(RenderedImageAnchor::UserPrompt { ordinal }) => self.transcript.iter()
                    .filter(|e| e.is_prompt()).nth(*ordinal).map(|e| e.id),
                Some(RenderedImageAnchor::ToolCall { id }) => self.transcript.iter()
                    .find(|e| e.tool_calls.iter().any(|t| &t.id == id)).map(|e| e.id),
                None => None,
            };
            if target.is_some() && let Some(RenderedImageAnchor::ToolCall { id }) = image.anchor {
                push_image_once(self.tool_images.entry(id).or_default(), decoded.clone());
            }
            let target = target.or_else(|| self.transcript.iter().rev()
                .find(|e| e.role == Role::Assistant && self.images_for(e.id).iter().any(|p| p.id == decoded.id))
                .map(|e| e.id));
            let id = target.unwrap_or_else(|| {
                let entry = self.entry(Role::Assistant, "");
                let id = entry.id;
                self.transcript.push(entry);
                id
            });
            push_image_once(self.images.entry(id).or_default(), decoded);
        }
    }

    fn apply_history(&mut self, session_id: String, messages: Vec<HistoryMessage>, images: Vec<jcode_sdk::api::RenderedImage>) {
        self.project_history(session_id, messages, images, false);
    }

    fn project_history(
        &mut self,
        session_id: String,
        mut messages: Vec<HistoryMessage>,
        images: Vec<jcode_sdk::api::RenderedImage>,
        active_continuity: bool,
    ) {
        self.synced_todo_replay = None;
        let previous_base = self.hidden_user_prompts;
        self.hidden_user_prompts = if messages.first().is_some_and(|row| {
            row.role == "system"
                && (row.content.starts_with("Earlier conversation compacted - ")
                    || row.content.starts_with("Earlier remote history - "))
        }) {
            hidden_user_prompts(&messages)
        } else {
            Some(0)
        };
        let same_session = self.session_id.as_ref().is_none_or(|id| id == &session_id);
        if !same_session {
            self.forget_session();
            self.local_turn = LocalTurn::default();
            self.turn_finished_at_ms = None;
            self.apply_intent(LocalIntent::CancelledQueuedInterrupts);
        }
        self.session_id = Some(session_id);
        // An attach snapshot can race a newly queued interrupt. Keep the row,
        // local media and receipt until the daemon confirms or cancels it.
        let queued: Vec<_> = if self.pending_interrupts.is_empty()
            && self.direct_unconfirmed.as_ref().is_none_or(HashMap::is_empty) {
            Vec::new()
        } else {
            self.transcript.extract_if(.., |e| e.is_queued).collect()
        };

        // Keep trailing optimistic user messages the server has not seen yet,
        // and, while a turn runs, the output streamed live since the last
        // snapshot. Stored history only holds completed messages, so a turn
        // joined mid-stream would otherwise lose its in-flight reply.
        let live_from = self.history_len.min(self.transcript.len());
        let processing = self.is_processing;
        let tail_len = self.transcript[live_from..]
            .iter()
            .rev()
            .take_while(|e| match e.role {
                Role::User => !e.is_queued,
                Role::Assistant => processing,
                Role::System | Role::Swarm => false,
            })
            .count();
        let tail: Vec<_> = self.transcript.split_off(self.transcript.len() - tail_len);
        let mut local_images = std::mem::take(&mut self.images);
        let mut local_tool_images = std::mem::take(&mut self.tool_images);
        let image_entries: HashSet<u64> = local_images.keys().copied().collect();
        // The server anchors a prompt's photos to its 0-based prompt ordinal.
        let mut anchored: HashMap<usize, Vec<SessionImage>> = HashMap::new();
        for image in &images {
            if let Some(jcode_sdk::api::RenderedImageAnchor::UserPrompt { ordinal }) = image.anchor
                && let Some(decoded) = SessionImage::from_wire(&image.media_type, &image.data)
            {
                anchored.entry(ordinal).or_default().push(decoded);
            }
        }
        // Strip the file envelope before comparing optimistic sends with history.
        let mut files_by_row = HashMap::new();
        for (index, row) in messages.iter_mut().enumerate() {
            if row.content.ends_with(']')
                && transcript::is_human(transcript::history_role(&row.role, &row.content))
            {
                let mut files = Vec::new();
                files::restore(&mut row.content, &mut files);
                if !files.is_empty() {
                    files_by_row.insert(index, files);
                }
            }
        }
        let (history_assistant, history_tools) = history_tail_indexes(
            &messages, tail.iter().any(|e| e.role == Role::Assistant),
        );
        let tail: Vec<_> = tail
            .into_iter()
            .filter_map(|mut e| {
                if !e.tool_calls.is_empty() {
                    e.tool_calls.retain(|t| !history_tools.contains(t.id.as_str()));
                    // Photos follow their calls below, never an empty streaming stub.
                    return (!e.tool_calls.is_empty()).then_some(e);
                }
                (e.role == Role::User || !e.text.is_empty() || !e.reasoning.is_empty() || e.is_streaming || image_entries.contains(&e.id))
                    .then_some(e)
            })
            .filter(|e| match e.role {
                // Match prompts only after the snapshot's media anchors are available.
                Role::User => true,
                // A settled live message the snapshot already stored.
                _ => e.is_streaming
                    || !e.tool_calls.is_empty()
                    || e.text.is_empty()
                    || !history_assistant.iter().any(|h| h.ends_with(e.text.as_str())),
            })
            .collect();

        // A confirmed optimistic send gets a fresh ID. Prefer a surviving live
        // prompt, otherwise look only at the active part of the server snapshot.
        let history_prompt = if processing && Alert::apple_fallback()
            && !tail.iter().any(|e| Some(e.id) == self.local_turn.prompt_id)
        {
            messages.iter().enumerate().rev()
                .take_while(|(_, m)| m.response_stats.is_none())
                .find(|(_, m)| transcript::is_human(transcript::history_role(&m.role, &m.content))
                    && !tool_image_label(&m.content) && user_prompt_text(&m.content).is_some())
                .map(|(index, _)| index)
        } else { None };
        let mut transcript: Vec<TranscriptEntry> = Vec::with_capacity(messages.len() + tail.len());
        let mut prompt_ordinal = 0usize;
        let mut boundaries = Vec::with_capacity(messages.len() + 1);
        for (index, m) in messages.into_iter().enumerate() {
            boundaries.push(transcript.len());
            // Tool rows rebuild the cards a live client saw. Consecutive calls
            // share one entry, matching how live tool events group.
            let status = match m.role.as_str() {
                "tool" => Some(ToolStatus::Succeeded),
                "tool_error" => Some(ToolStatus::Failed(String::new())),
                "tool_start" if active_continuity => Some(ToolStatus::StreamingInput),
                "tool_running" if active_continuity => Some(ToolStatus::Running),
                "tool_succeeded" if active_continuity => Some(ToolStatus::Succeeded),
                "tool_failed" if active_continuity => Some(ToolStatus::Failed(String::new())),
                _ => None,
            };
            if let Some(status) = status {
                let Some(tool) = m.tool else { continue };
                let mut card = ToolCall::new(tool.id, tool.name, status);
                if matches!(m.role.as_str(), "tool" | "tool_error") {
                    // Committed history and legacy, name-only successes.
                    card.input = tool_input_text(tool.input);
                    card.output = m.content;
                } else {
                    // Never project arguments, results or error text from a
                    // preview, even for a successful inline HTML tool.
                    card.preview = ToolPreview::from_input(&tool.input, &card.status);
                }
                match transcript.last_mut() {
                    Some(e) if e.role == Role::Assistant && !e.tool_calls.is_empty() => e.tool_calls.push(card),
                    _ => {
                        let mut e = self.entry(Role::Assistant, "");
                        e.tool_calls.push(card);
                        transcript.push(e);
                    }
                }
                continue;
            }
            // Record the wire boundary above even for hidden image labels.
            if m.content.is_empty() || tool_image_label(&m.content) {
                continue;
            }
            let Some(role) = history_role(&m.role, &m.content) else { continue };
            let (text, reasoning) = if role == Role::Assistant {
                history_assistant_content(m.content)
            } else {
                (m.content, String::new())
            };
            let mut entry = self.entry(role, text);
            entry.reasoning = reasoning;
            if role == Role::User {
                if history_prompt == Some(index) {
                    self.local_turn.prompt_id = Some(entry.id);
                }
                let mut photos = anchored.remove(&prompt_ordinal).unwrap_or_default();
                if let Some(files) = files_by_row.remove(&index) {
                    photos.extend(files);
                }
                if !photos.is_empty() {
                    self.images.insert(entry.id, photos);
                }
                prompt_ordinal += 1;
            }
            transcript.push(entry);
        }
        boundaries.push(transcript.len());
        // Tool images retain their tool anchor even when a restored server
        // omits that tool row. In that case insert at its wire boundary.
        for image in images {
            if matches!(image.anchor, Some(jcode_sdk::api::RenderedImageAnchor::UserPrompt { .. })) {
                continue;
            }
            let Some(decoded) = SessionImage::from_wire(&image.media_type, &image.data) else { continue };
            if decoded.bytes.is_empty() { continue; }
            if let Some(jcode_sdk::api::RenderedImageAnchor::ToolCall { id }) = image.anchor
                && transcript.iter().chain(&tail).any(|e| e.tool_calls.iter().any(|t| t.id == id))
            {
                push_image_once(self.tool_images.entry(id).or_default(), decoded);
                continue;
            }
            let entry = self.entry(Role::Assistant, "");
            let id = entry.id;
            let boundary = image.history_message_index
                .and_then(|i| boundaries.get(i).copied())
                .map(|i| i.min(transcript.len()))
                .unwrap_or(transcript.len());
            transcript.insert(boundary, entry);
            for position in &mut boundaries {
                if *position >= boundary { *position += 1; }
            }
            self.images.entry(id).or_default().push(decoded);
        }
        self.carry_prompt_media(previous_base, live_from, &transcript, &mut local_images);
        self.history_len = transcript.len();
        self.measured_prefix = (transcript.len(), transcript_text_bytes(&transcript));
        for e in tail.iter().chain(&queued) {
            if e.tool_calls.is_empty() && let Some(photos) = local_images.remove(&e.id) {
                self.images.insert(e.id, photos);
            }
        }
        transcript.extend(tail);
        transcript.extend(queued);
        // Prefer a snapshot's bytes for each call. If it omits them, keep the
        // prior images only while the same call is still in this session.
        if !local_tool_images.is_empty() || !self.tool_images.is_empty() {
            for entry in &transcript {
                for call in &entry.tool_calls {
                    if let Some(photos) = local_tool_images.remove(&call.id) {
                        self.tool_images.entry(call.id.clone()).or_insert(photos);
                    }
                    if let Some(photos) = self.tool_images.get(&call.id) {
                        for photo in photos {
                            push_image_once(self.images.entry(entry.id).or_default(), photo.clone());
                        }
                    }
                }
            }
        }
        let previous = std::mem::replace(&mut self.transcript, transcript);
        let end = self.hidden_user_prompts.unwrap_or_default() + prompt_ordinal;
        self.reconcile_prompt_echoes(end, previous_base.is_some() && self.hidden_user_prompts.is_some(),
            &previous[live_from..], &local_images);
    }

    // A running tool can outlive arbitrarily many text/reasoning phases.
    // Search settled entries too rather than manufacturing a duplicate card.
    fn find_tool(&mut self, id: &str) -> Option<&mut ToolCall> {
        let (row, call) = self.transcript.iter().enumerate().rev().find_map(|(row, entry)| {
            entry.tool_calls.iter().position(|t| t.id == id).map(|call| (row, call))
        })?;
        // A late tool result can edit a row inside the last snapshot. Move
        // just that suffix out of the cached prefix before exposing the call.
        if row < self.measured_prefix.0 {
            self.measured_prefix = (row, transcript_text_bytes(&self.transcript[..row]));
        }
        Some(&mut self.transcript[row].tool_calls[call])
    }

    /// Match by row identity, not by text. Unconfirmed direct rows have
    /// already left the queue and don't contribute to the pending ordinal.
    fn pending_position(&self, entry: u64) -> Option<(usize, usize)> {
        let (n, (index, row)) = self.transcript.iter().enumerate()
            .filter(|(_, e)| e.is_queued && !self.interrupt_unconfirmed(e.id))
            .enumerate().find(|(_, (_, row))| row.id == entry)?;
        (row.role == Role::User && self.pending_interrupts.get(n) == Some(&row.text)).then_some((n, index))
    }

    fn take_pending_interrupt(&mut self, entry: u64) -> Option<TranscriptEntry> {
        let (n, index) = self.pending_position(entry)?;
        self.interrupt_receipts.remove(&entry);
        self.attachment_only.remove(&entry);
        self.pending_interrupts.remove(n);
        Some(self.transcript.remove(index))
    }

    fn withdraw_prompt(&mut self, entry: u64) -> Option<(String, Vec<SessionImage>)> {
        let attachment_only = self.attachment_only.contains(&entry);
        let row = self.take_pending_interrupt(entry)?;
        let text = if attachment_only { String::new() } else { row.text };
        Some((text, self.take_draft_media(entry)))
    }

    fn take_draft_media(&mut self, entry: u64) -> Vec<SessionImage> {
        let mut media = self.images.remove(&entry).unwrap_or_default();
        // A retry can render a different JPEG. Detach even an unset ID:
        // a stopped worker may still finish decoding the previous attempt.
        for item in &mut media {
            if let Some(sheet) = &mut item.direct_sheet {
                *sheet = Default::default();
            }
        }
        media
    }

    fn resolve_pending_interrupt(&mut self, client_id: Option<&str>) -> Option<u64> {
        // A recovered progress snapshot can supply a missing receipt. Confirm
        // it in place without ending a newer stream or consuming its queue.
        if let (Some(ids), Some(client_id)) = (&mut self.direct_unconfirmed, client_id)
            && let Some(id) = ids.keys().copied().find(|id| self.interrupt_receipts.get(id).is_some_and(|s| s == client_id))
        {
            ids.remove(&id);
            self.interrupt_receipts.remove(&id);
            if let Some(row) = self.transcript.iter_mut().find(|row| row.id == id) {
                row.is_queued = false;
            }
            if !ids.values().any(|issue| *issue == DirectIssue::Unknown)
                && self.error_banner.as_deref() == Some(UNCONFIRMED_FOLLOW_UP) {
                self.error_banner = None;
            }
            return Some(id);
        }
        // Older id-less servers can only acknowledge FIFO. A typed injection
        // wins over an in-flight recall, even if a stale reply follows later.
        let row = self.transcript.iter().find(|row| row.is_queued && !self.interrupt_unconfirmed(row.id)
            && client_id.is_none_or(|id| self.interrupt_receipts.get(&row.id).is_some_and(|s| s == id)))?;
        let id = row.id;
        let mut e = self.take_pending_interrupt(id)?;
        if self.recalling_interrupt(e.id) { self.refuse_recall(); }
        e.is_queued = false;
        if Alert::apple_fallback() { self.local_turn.prompt_id = Some(e.id); }
        self.finish_streaming();
        self.transcript.push(e);
        Some(id)
    }

    // A 202 only admits a message to this turn's inbox. Input arriving after
    // the last injection point can be discarded, and a result lookup can miss
    // the receipt. Neither outcome authorizes marking it delivered or replaying it.
    fn mark_unconfirmed_interrupts(&mut self) {
        let Some(ids) = &mut self.direct_unconfirmed else { return };
        if self.pending_interrupts.is_empty() { return; }
        self.attachment_only.clear();
        for row in self.transcript.iter().filter(|e| e.is_queued) {
            ids.entry(row.id).or_insert(DirectIssue::Unknown);
        }
        self.pending_interrupts.clear();
        self.error_banner.get_or_insert_with(|| UNCONFIRMED_FOLLOW_UP.into());
    }

    fn drain_pending_interrupts(&mut self) {
        if self.direct_unconfirmed.is_some() {
            self.mark_unconfirmed_interrupts();
            return;
        }
        // The terminal push can arrive before the SDK control reply. Only
        // defer this one row, then finish draining it on refusal.
        let waiting = self.pending_recall.as_mut().map(|r| { r.drained = true; r.entry });
        self.pending_interrupts.clear();
        self.interrupt_receipts.retain(|&entry, _| Some(entry) == waiting);
        self.attachment_only.retain(|&entry| Some(entry) == waiting);
        for e in &mut self.transcript {
            if e.is_queued && Some(e.id) == waiting {
                self.pending_interrupts.push(e.text.clone());
            } else {
                e.is_queued = false;
            }
        }
    }

    /// Settle the previous phase before appending the next. An entry contains
    /// only one live phase, so renderers cannot move later reasoning or tools
    /// above text that has already arrived. Tool updates bypass this helper.
    fn with_streaming_assistant(
        &mut self,
        phase: AssistantPhase,
        f: impl FnOnce(&mut TranscriptEntry),
    ) {
        self.is_reasoning = phase == AssistantPhase::Reasoning;
        let streaming = self.transcript.last().is_some_and(|e| {
            e.role == Role::Assistant && e.is_streaming
                && match phase {
                    AssistantPhase::Text => e.reasoning.is_empty() && e.tool_calls.is_empty(),
                    AssistantPhase::Reasoning => e.text.is_empty() && e.tool_calls.is_empty(),
                    AssistantPhase::Tools => e.text.is_empty() && e.reasoning.is_empty(),
                }
        });
        if !streaming {
            self.finish_streaming();
            let mut e = self.entry(Role::Assistant, "");
            e.is_streaming = true;
            self.transcript.push(e);
        }
        f(self.transcript.last_mut().unwrap());
    }

    fn finish_streaming(&mut self) {
        if let Some(last) = self.transcript.last_mut()
            && last.is_streaming
        {
            last.is_streaming = false;
            if last.text.is_empty() && last.tool_calls.is_empty() && last.reasoning.is_empty() {
                self.transcript.pop();
            }
        }
    }
}

/// A client that joined mid tool-input never saw `ToolStart` and its name.
fn fill_name(t: &mut ToolCall, name: String) {
    if t.name.is_empty() {
        t.name = name;
    }
}

#[cfg(test)]
#[path = "context_window_tests.rs"]
mod context_window_tests;

#[cfg(test)]
mod sandbox_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn cached_sessions_update_sidebar_but_never_seed_startup() {
        let sessions = vec![serde_json::from_value(serde_json::json!({"session_id":"cached", "status":"idle"})).unwrap()];
        let replay = ConnectionOutput::CachedSessions(sessions.clone());
        assert!(replay.live_sessions().is_none());
        let mut state = SessionState::default();
        state.apply(replay);
        assert_eq!(state.session_list, sessions);
        let live = ConnectionOutput::Event(ApiEvent::Sessions { sessions: vec![] });
        assert!(live.live_sessions().is_none());
        state.apply(live);
        assert!(state.session_list.is_empty());
        let startup = ConnectionOutput::StartupSessions(sessions.clone());
        assert_eq!(startup.live_sessions(), Some(sessions.as_slice()));
        state.apply(startup);
        assert_eq!(state.session_list, sessions);
    }
    #[test]
    fn labels_masked_identity_tracks_serving_account_and_clears_for_old_servers() {
        let mut state = super::SessionState::default();
        for event_type in ["runtime_info", "model_info"] {
            let mut value = serde_json::to_value(jcode_sdk::ApiEvent::ModelInfo {
                session_id: "s".into(), provider: Some("anthropic".into()), model: Some("m".into()),
                reasoning_effort: None, auth_method: Some("oauth".into()),
                account_label: Some("otter".into()),
                account_masked_email: Some("j***1@example.com".into()),
            }).unwrap();
            value["ev"] = serde_json::json!(event_type);
            value["routes"] = serde_json::json!([]);
            let event = serde_json::from_value(value.clone()).unwrap();
            ev(&mut state, event);
            assert_eq!(state.account_masked_email.as_deref(), Some("j***1@example.com"));
            state.session_id = Some("s".into());
            let mut stale = value.clone();
            stale["session_id"] = serde_json::json!("previous");
            stale["model"] = serde_json::json!("wrong");
            ev(&mut state, serde_json::from_value(stale).unwrap());
            assert_eq!(state.account_masked_email.as_deref(), Some("j***1@example.com"));
            assert_eq!(state.model_name.as_deref(), Some("m"));
            value["account_masked_email"] = serde_json::json!("w***k@example.com");
            ev(&mut state, serde_json::from_value(value.clone()).unwrap());
            assert_eq!(state.account_masked_email.as_deref(), Some("w***k@example.com"));
            value.as_object_mut().unwrap().remove("account_masked_email");
            ev(&mut state, serde_json::from_value(value.clone()).unwrap());
            assert!(state.account_masked_email.is_none());
            value["account_masked_email"] = serde_json::json!("j***1@example.com");
            value["auth_method"] = serde_json::json!("api_key");
            ev(&mut state, serde_json::from_value(value).unwrap());
            assert!(state.account_masked_email.is_none());
        }
    }

    #[test]
    fn labels_masked_identity_clears_on_session_change() {
        let mut state = SessionState::default();
        state.session_id = Some("previous".into());
        state.account_masked_email = Some("p***s@example.com".into());
        attach_running(&mut state);
        assert!(state.account_masked_email.is_none());
    }

    #[test]
    fn synced_wire_preserves_flattened_tools_and_sequence_gaps() {
        // Matches desktop wire_messages_keep_visible_text_and_skip_hidden:
        // reasoning-only stored message 1 produces no wire row.
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"user","text":"hi"},
            {"seq":2,"role":"assistant","text":"running\n\n🔧 bash: ls"},
            {"seq":3,"role":"tool","text":"output\n… (truncated)"},
            {"seq":8,"role":"system","text":"visible notice"}
        ])).unwrap();
        let entries = super::synced_transcript_entries(messages);
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), [0, 2, 3, 8]);
        assert_eq!(entries[1].text, "running\n\n🔧 bash: ls");
        assert_eq!(entries[2].role, super::Role::Assistant);
        assert!(entries[2].text.is_empty());
        let tool = &entries[2].tool_calls[0];
        assert_eq!(tool.name, "tool");
        assert_eq!(tool.output, "output\n… (truncated)");
        assert_eq!(tool.status, super::ToolStatus::Unknown);
        assert!(tool.input.is_empty());
        assert!(entries.iter().all(|e| e.reasoning.is_empty()
            && !e.is_streaming && !e.is_queued));
    }

    #[test]
    fn legacy_tool_cards_do_not_collide_with_real_call_ids() {
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":2,"role":"tool","text":"old output"},
            {"seq":3,"role":"assistant","text":"","display_text":"",
             "tool_calls":[{"id":"legacy-result-2","name":"bash","input":{"command":"true"}}]},
            {"seq":4,"role":"tool","text":"","display_text":"",
             "tool_results":[{"tool_use_id":"legacy-result-2","content":"real output","is_error":true}]}
        ])).unwrap();
        let entries = super::synced_transcript_entries(messages);
        let cards: Vec<_> = entries.iter().flat_map(|e| &e.tool_calls).collect();
        assert_eq!(cards.len(), 2);
        assert_ne!(cards[0].id, cards[1].id);
        assert_eq!(cards[0].output, "old output");
        assert_eq!(cards[0].status, super::ToolStatus::Unknown);
        assert_eq!(cards[1].name, "bash");
        assert_eq!(cards[1].output, "real output");
        assert_eq!(cards[1].status, super::ToolStatus::Failed("real output".into()));
    }

    #[test]
    fn structured_metadata_replaces_legacy_text_without_duplicate_output() {
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"assistant","text":"obsolete flattened summary","display_text":"",
             "tool_calls":[{"id":"read-1","name":"Read","input":{"path":"src/main.rs"}}]},
            {"seq":1,"role":"tool","text":"obsolete flattened output","display_text":"",
             "tool_results":[{"tool_use_id":"read-1","content":"current output","is_error":false}]},
            {"seq":2,"role":"assistant","text":"Final answer"}
        ])).unwrap();
        let entries = super::synced_transcript_entries(messages);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].text.is_empty());
        assert_eq!(entries[0].tool_calls.len(), 1);
        assert_eq!(entries[0].tool_calls[0].name, "Read");
        assert_eq!(entries[0].tool_calls[0].output, "current output");
        assert_eq!(entries[0].tool_calls[0].status, super::ToolStatus::Succeeded);
        assert_eq!(entries[1].text, "Final answer");
    }

    #[test]
    fn structured_sync_matches_cloud_history_tool_phases() {
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"user","text":"go"},
            {"seq":2,"role":"assistant","text":"on it\n\n🔧 bash: ls",
             "display_text":"on it", "tool_calls":[
                 {"id":"a","name":"bash","input":{"command":"ls"}},
                 {"id":"b","name":"bash","input":{"command":"ls"}}]},
            {"seq":3,"role":"tool","text":"x\n\ny","display_text":"", "tool_results":[
                {"tool_use_id":"a","content":"x","is_error":false},
                {"tool_use_id":"b","content":"y","is_error":false}]},
            {"seq":4,"role":"assistant","text":"**done**"}
        ])).unwrap();
        let mut synced = synced_transcript_entries(messages);
        let tool = |id: &str, output: &str| HistoryMessage {
            response_stats: None, role: "tool".into(), content: output.into(),
            tool: Some(jcode_sdk::HistoryTool { id: id.into(), name: "bash".into(),
                input: serde_json::json!({"command":"ls"}) }),
        };
        let mut cloud = SessionState::default();
        ev(&mut cloud, E::History { session_id: sid(), images: vec![], messages: vec![
            hm("user", "go"), hm("assistant", "on it"), tool("a", "x"), tool("b", "y"),
            hm("assistant", "**done**")], });
        assert_eq!(synced.len(), 4);
        // Cloud IDs are allocation IDs, sync IDs are stable stored sequences.
        for entry in synced.iter_mut().chain(cloud.transcript.iter_mut()) { entry.id = 0; }
        assert_eq!(synced, cloud.transcript);
    }

    #[test]
    fn structured_sync_resolves_late_errors_and_keeps_grouped_image_anchor() {
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"assistant","text":"legacy summary", "display_text":"",
             "reasoning":"private hidden thought", "thinking":"also private",
             "tool_calls":[{"id":"a","name":"image","input":null}]},
            {"seq":2,"role":"assistant","text":"Still working"},
            {"seq":3,"role":"tool","text":"legacy result", "display_text":"",
             "tool_results":[{"tool_use_id":"a","content":"failed","is_error":true}],
             "images":[{"media_type":"image/png","data":"AQID"}]},
            {"seq":4,"role":"tool","text":"missing earlier page", "display_text":"",
             "tool_results":[{"tool_use_id":"orphan","content":"ok"}]}
        ])).unwrap();
        let mut state = SessionState::default();
        state.apply_synced_messages(messages);
        assert_eq!(state.transcript.len(), 3);
        assert_eq!(state.transcript[0].tool_calls[0].status, ToolStatus::Failed("failed".into()));
        assert_eq!(state.images_for(1)[0].bytes.as_slice(), [1, 2, 3]);
        assert!(state.images_for(3).is_empty());
        assert_eq!(state.transcript[2].tool_calls[0].id, "orphan");
        assert!(state.transcript.iter().all(|e| e.role == Role::Assistant && e.reasoning.is_empty()));
    }

    const IMAGE_LABEL: &str = "[Attached image associated with the preceding tool result: captures/scene[1].png]";

    #[test]
    fn synced_image_labels_do_not_split_tool_results_or_move_photos_across_pages() {
        let labels = format!("{IMAGE_LABEL}\n\n{TOOL_IMAGE_LABEL_PREFIX}test.jpg]");
        let rows = serde_json::from_value(serde_json::json!([
            {"seq":12,"role":"tool","text":format!("Read image\n\n{labels}"),"display_text":labels,
             "tool_results":[{"tool_use_id":"r","content":"Read image"}],
             "images":[{"media_type":"image/jpeg","data":photo(1).wire().1},
                       {"media_type":"image/jpeg","data":photo(2).wire().1}]}
        ])).unwrap();
        let tail = SyncedPages::default().prepend(rows, true);
        assert_eq!(tail.entries().len(), 1);
        assert_eq!(tail.images_for(12), [photo(1), photo(2)]);
        let earlier = serde_json::from_value(serde_json::json!([
            {"seq":8,"role":"assistant","text":"read","display_text":"",
             "tool_calls":[{"id":"r","name":"read","input":null}]}
        ])).unwrap();
        let full = tail.pages.prepend(earlier, false);
        assert_eq!(full.pages.last_seq(), Some(12));
        assert_eq!(full.entries().len(), 1);
        let card = &full.entries()[0].tool_calls[0];
        assert_eq!(card.name, "read");
        assert_eq!(card.output, "Read image");
        assert_eq!(card.status, ToolStatus::Succeeded);
        assert_eq!(full.images_for(8), [photo(1), photo(2)]);
        assert!(full.images_for(12).is_empty());
    }

    #[test]
    fn synced_image_labels_only_remove_complete_tool_metadata_blocks() {
        let body = format!("first\n\n{IMAGE_LABEL}\n\nsecond\n\n{IMAGE_LABEL}");
        let rows = serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"tool","text":body},
            {"seq":2,"role":"tool","text":"legacy","display_text":body,
             "tool_results":[{"tool_use_id":"r","content":IMAGE_LABEL}]}
        ])).unwrap();
        let entries = synced_transcript_entries(rows);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].tool_calls[0].output, "first\n\nsecond");
        assert_eq!(entries[1].text, "first\n\nsecond");
        // An actual result (e.g. a read of this test fixture) is not metadata.
        assert_eq!(entries[2].tool_calls[0].output, IMAGE_LABEL);
    }

    #[test]
    fn marker_only_envelopes_keep_visible_photos_but_never_create_prompts() {
        for role in ["user", "system", "tool", "assistant"] {
            let rows = serde_json::from_value(serde_json::json!([
                {"seq":10,"role":role,"text":IMAGE_LABEL},
                {"seq":11,"role":role,"text":IMAGE_LABEL,
                 "images":[{"media_type":"image/jpeg","data":photo(3).wire().1}]}
            ])).unwrap();
            let snapshot = SyncedPages::default().prepend(rows, true);
            assert_eq!(snapshot.pages.first_seq(), Some(10));
            assert_eq!(snapshot.entries().len(), 1);
            let entry = &snapshot.entries()[0];
            assert_eq!(entry.role, Role::Assistant);
            assert!(entry.text.is_empty() && entry.tool_calls.is_empty());
            assert_eq!(snapshot.images_for(entry.id), [photo(3)]);
        }
    }

    #[test]
    fn synced_system_and_image_only_messages_keep_inline_media_and_sequences() {
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":10,"role":"system","text":"Image generation finished", "images":[{"media_type":"image/png","data":"AQID"}]},
            {"seq":11,"role":"user","text":"", "images":[{"media_type":"image/jpeg","data":"BAUG"}]},
            {"seq":12,"role":"assistant","text":"", "images":[{"media_type":"image/webp","data":"BwgJ"}]}
        ])).unwrap();
        let mut state = SessionState::default();
        state.apply_synced_messages(messages);
        assert_eq!(state.transcript.len(), 3);
        assert_eq!(state.transcript[0].role, Role::System);
        for (id, bytes) in [(10, vec![1, 2, 3]), (11, vec![4, 5, 6]), (12, vec![7, 8, 9])] {
            assert_eq!(state.images_for(id).len(), 1);
            assert_eq!(state.images_for(id)[0].bytes.as_slice(), bytes.as_slice());
            assert!(state.transcript.iter().any(|entry| entry.id == id));
        }
    }

    #[test]
    fn synced_wire_uses_history_reasoning_decoder_only_for_assistants() {
        let tagged = "*\u{2063}Think \\*carefully\\*\u{2063}*\n\n**Answer**";
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"assistant","text":tagged},
            {"seq":2,"role":"user","text":tagged},
            {"seq":3,"role":"system","text":tagged},
            {"seq":4,"role":"assistant","text":"*ordinary emphasis*\nAnswer"},
            {"seq":5,"role":"assistant","text":""},
            {"seq":6,"role":"unknown","text":"not a system notice"}
        ])).unwrap();
        let entries = super::synced_transcript_entries(messages);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].text, "**Answer**");
        assert_eq!(entries[0].reasoning, "Think *carefully*");
        assert_eq!(entries[1].text, tagged);
        assert!(entries[1].reasoning.is_empty());
        assert_eq!(entries[2].text, tagged);
        assert_eq!(entries[3].text, "*ordinary emphasis*\nAnswer");
    }

    use super::*;
    use ApiEvent as E;

    fn ev(s: &mut SessionState, e: E) {
        s.apply(ConnectionOutput::Event(e));
    }
    fn sid() -> String {
        "s".into()
    }

    #[test]
    fn continuity_tools_use_their_wire_phase_only_in_an_active_preview() {
        use crate::inline_html::{NAME, RECEIPT};
        let messages: Vec<HistoryMessage> = serde_json::from_value(serde_json::json!([
            {"role":"tool","content":"previous result","tool":{"id":"old","name":"read","input":"file"}},
            {"role":"user","content":"check this"},
            {"role":"assistant","content":"Looking."},
            {"role":"tool_start","content":"","tool":{"id":"a","name":"read"}},
            {"role":"tool_running","content":"","tool":{"id":"b","name":"bash","input":null}},
            {"role":"assistant","content":"Checking the result."},
            {"role":"tool_failed","content":"private error","tool":{"id":"c","name":"edit","input":"private"}},
            {"role":"tool_start","content":"no structured tool"},
            {"role":"tool_succeeded","content":RECEIPT,"tool":{"id":"page","name":NAME,"input":{
                "title":"Private","html":"<button>Run</button>","intent":"Show summary","command":"private"
            }}},
            {"role":"tool","content":"","tool":{"id":"d","name":"search"}}
        ])).unwrap();
        let preview = SessionState::from_continuity_history(sid(), messages.clone(), vec![], true);
        assert_eq!(preview.hidden_user_prompts, None);
        let rows = &preview.transcript;
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].tool_calls[0].input, "file");
        assert_eq!(rows[0].tool_calls[0].output, "previous result");
        assert_eq!(rows[2].text, "Looking.");
        assert_eq!(rows[3].tool_calls, [
            ToolCall::new("a", "read", ToolStatus::StreamingInput),
            ToolCall::new("b", "bash", ToolStatus::Running),
        ]);
        assert_eq!(rows[4].text, "Checking the result.");
        assert_eq!(rows[5].tool_calls, [
            ToolCall::new("c", "edit", ToolStatus::Failed(String::new())),
            ToolCall { preview: Some(Box::new(ToolPreview { intent: Some("Show summary".into()), ..Default::default() })),
                ..ToolCall::new("page", NAME, ToolStatus::Succeeded) },
            ToolCall::new("d", "search", ToolStatus::Succeeded),
        ]);
        assert!(rows[5].tool_calls[1].inline_document().is_none());
        let ready = SessionState::from_continuity_history(sid(), messages.clone(), vec![], false);
        let mut ordinary = SessionState::default();
        ordinary.apply_peek_history(E::History { session_id: sid(), messages, images: vec![] });
        assert_eq!(ready.transcript, ordinary.transcript);
        let ids: Vec<_> = ready.transcript.iter().flat_map(|e| &e.tool_calls).map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["old", "d"]);
    }

    #[test]
    fn continuity_tools_count_only_verified_terminal_results() {
        use serde_json::json;
        let data = json!({"output_bytes": 100, "changes":[2,1]});
        for status in [ToolStatus::StreamingInput, ToolStatus::Running, ToolStatus::Unknown] {
            assert_eq!(ToolPreview::from_input(&data, &status), None);
        }
        let preview = |input| ToolPreview::from_input(&input, &ToolStatus::Succeeded);
        for bad in [json!(-1), json!(0.5), json!("36"), json!(null), json!(true)] {
            assert_eq!(preview(json!({"output_bytes":bad, "changes":[1,0]})), None);
        }
        for changes in [json!([1]), json!([1,0,3]), json!([0,0]), json!(["4",0]), json!([1,-1])] {
            let p = preview(json!({"output_bytes":100, "changes":changes})).unwrap();
            assert_eq!((p.output_bytes, p.changes), (Some(100), None));
        }
        let empty = preview(json!({"output_bytes":0, "changes":[2,1]})).unwrap();
        assert_eq!((empty.output_bytes, empty.changes), (Some(0), None));
        let failed = ToolPreview::from_input(&data, &ToolStatus::Failed(String::new())).unwrap();
        assert_eq!((failed.output_bytes, failed.changes), (Some(100), None));
        let done = preview(data).unwrap();
        assert_eq!((done.output_bytes, done.changes), (Some(100), Some((2,1))));
    }

    #[test]
    fn continuity_tools_accept_only_a_bounded_single_line_top_level_intent() {
        use serde_json::json;
        for input in [
            json!(null), json!(r#"{"intent":"not an object"}"#), json!([{"intent":"nested"}]),
            json!({"command":"private","path":"private","action":{"intent":"nested","query":"private"}}),
            json!({"intent":false}), json!({"intent":42}), json!({"intent":{"intent":"nested"}}),
            json!({"intent":" \r\n\t\u{200b}\u{202e}\u{0}"}),
        ] {
            assert_eq!(preview_intent(&input), None);
        }
        let noisy = json!({"intent":" \tCheck\r\n\u{202e}the\u{0}build\u{2066}now\u{2028} ","command":"private"});
        assert_eq!(preview_intent(&noisy).as_deref(), Some("Check the build now"));
        let exact = "界🦀".repeat(100);
        assert_eq!(preview_intent(&json!({"intent":format!(" {exact}  ")})), Some(exact.clone()));
        assert_eq!(preview_intent(&json!({"intent":format!(" {exact}界")})), Some(format!("{exact}…")));
    }

    #[test]
    fn transcript_size_combines_saved_prefix_and_live_tail_without_double_counting() {
        let mut s = SessionState::default();
        s.apply_history(sid(), vec![hm("user", "hello")], vec![]);
        assert_eq!(s.transcript_bytes(), 5);
        text(&mut s, "reply");
        text(&mut s, "!");
        assert_eq!(s.transcript_bytes(), 11);
        ev(&mut s, E::Sessions { sessions: serde_json::from_value(serde_json::json!([
            {"session_id":"other", "status":"idle", "transcript_bytes":1000000},
            {"session_id":sid(), "status":"idle", "transcript_bytes":65536}
        ])).unwrap() });
        assert_eq!(s.transcript_bytes(), 65536);
        s.apply_history("new".into(), vec![hm("user", "new")], vec![]);
        assert_eq!(s.transcript_bytes(), 3);
        s.apply_intent(LocalIntent::ClearedConversation);
        assert_eq!(s.transcript_bytes(), 0);
    }

    #[test]
    fn transcript_size_tracks_late_changes_to_saved_tool_output() {
        let mut s = SessionState::default();
        let mut tool = hm("tool", "ok");
        tool.tool = Some(jcode_sdk::HistoryTool {
            id: "old".into(), name: "read".into(), input: serde_json::json!("file"),
        });
        s.apply_history(sid(), vec![hm("user", "read it"), tool], vec![]);
        let bytes = s.transcript_bytes();
        ev(&mut s, E::ToolDone {
            session_id: sid(), call_id: "old".into(), name: "read".into(),
            output: "ok and more".into(), error: None,
        });
        assert_eq!(s.transcript_bytes(), bytes + 9);
        assert_eq!(s.history_len, 2, "measurement must not change reconciliation");
    }

    #[test]
    fn turn_finish_clock_needs_an_observed_end_and_never_restarts_on_idle() {
        let mut s = SessionState::default();
        let idle = || E::SessionStatus { session_id: sid(), status: "idle".into(), pending_soft_interrupts: None };
        let done = || E::TurnDone { session_id: sid(), pending_soft_interrupts: None };
        s.apply_history(sid(), vec![hm("assistant", "undated")], vec![]);
        ev(&mut s, idle());
        assert_eq!(s.turn_finished_at_ms, None);
        text(&mut s, "reply");
        ev(&mut s, E::TextDone { session_id: sid(), message_id: None });
        assert_eq!(s.turn_finished_at_ms, None, "tools may still run");
        ev(&mut s, done());
        assert!(s.turn_finished_at_ms.is_some_and(|t| t > 0));
        s.turn_finished_at_ms = Some(42);
        ev(&mut s, idle());
        ev(&mut s, done());
        assert_eq!(s.turn_finished_at_ms, Some(42));
        s.apply_intent(LocalIntent::UserSentMessage("next".into()));
        assert_eq!(s.turn_finished_at_ms, None);
        s.apply(ConnectionOutput::Phase(ConnectionPhase::Disconnected));
        assert_eq!(s.turn_finished_at_ms, None);
        text(&mut s, "resumed");
        ev(&mut s, E::TurnStopped { session_id: sid(), reason: TurnStopReason::Interrupted,
            message: String::new(), provider_stop_reason: None });
        assert!(s.turn_finished_at_ms.is_some());
        s.apply_history("another".into(), vec![hm("assistant", "other reply")], vec![]);
        assert_eq!(s.turn_finished_at_ms, None);
    }

    #[test]
    fn synced_clock_tracks_the_latest_human_prompt_across_pages_not_tool_or_notice_dates() {
        use serde_json::json;
        let page = |rows| serde_json::from_value(rows).unwrap();
        let tail = SyncedPages::default().prepend(page(json!([
            {"seq":4, "role":"assistant", "text":"", "created_at":"2025-01-01T00:00:30Z",
             "tool_calls":[{"id":"x","name":"read"}]},
            {"seq":5, "role":"user", "text":"output", "created_at":"2025-01-01T00:00:40Z",
             "tool_results":[{"tool_use_id":"x","content":"ok"}]},
            {"seq":6, "role":"system", "text":"update", "created_at":"2025-01-01T00:00:50Z"}
        ])), true).pages;
        assert_eq!(tail.last_prompt, None);
        for (date, expected) in [
            (Some("2024-12-31T16:00:00.750-08:00"), Some(1_735_689_600_750)),
            (Some("bad"), None), (Some("1970-01-01T00:00:00Z"), None), (None, None),
        ] {
            let previous = tail.clone().prepend(page(json!([
                {"seq":3, "role":"user", "text":"current", "created_at":date}
            ])), true).pages;
            let all = previous.prepend(page(json!([
                {"seq":1, "role":"user", "text":"older", "created_at":"2024-12-31T23:00:00Z"}
            ])), false);
            assert_eq!(all.pages.last_prompt, Some((3, expected)));
        }
    }

    #[test]
    fn synced_reply_clock_skips_notices_but_never_reuses_an_old_turn() {
        use serde_json::json;
        let reply = json!({"seq":1,"role":"assistant","text":"done","created_at":"2025-01-01T00:00:00Z"});
        let mut s = SessionState::default();
        for (last, expected) in [
            (json!({"role":"system","text":"notice","created_at":"2025-01-01T00:01:00Z"}), Some(1_735_689_600_000)),
            (json!({"role":"user","text":"next"}), None),
            (json!({"role":"assistant","text":"unknown time","created_at":"bad"}), None),
            (json!({"role":"tool","text":"result","created_at":"2025-01-01T00:01:00Z"}), None),
        ] {
            let mut last = last;
            last["seq"] = json!(2);
            s.apply_synced_messages(serde_json::from_value(json!([reply, last])).unwrap());
            assert_eq!(s.turn_finished_at_ms, expected);
        }
    }

    #[test]
    fn fresh_history_skips_tail_indexes_but_live_reconciliation_keeps_them() {
        let mut tool = hm("tool", "output");
        tool.tool = Some(jcode_sdk::HistoryTool {
            id: "call-1".into(), name: "bash".into(), input: serde_json::json!({"command":"pwd"}),
        });
        let messages = vec![hm("user", "prompt"), hm("assistant", &"answer".repeat(65536)), tool];
        let (assistant, tools) = history_tail_indexes(&messages, false);
        // No transcript-sized hash-table allocations or content hashing on a
        // fresh open. This checks the eliminated work, not a timing threshold.
        assert_eq!((assistant.capacity(), tools.capacity()), (0, 0));
        let (assistant, tools) = history_tail_indexes(&messages, true);
        assert!(assistant.contains(messages[1].content.as_str()));
        assert!(tools.contains("call-1"));

        let mut fresh = SessionState::default();
        fresh.apply_history(sid(), messages.clone(), vec![]);
        assert_eq!(fresh.transcript.len(), 3);
        assert_eq!(fresh.transcript[1].text, messages[1].content);
        // A repeated snapshot has no live tail either and still replaces it.
        fresh.apply_history(sid(), messages, vec![]);
        assert_eq!(fresh.transcript.len(), 3);
        assert_eq!(fresh.transcript[0].text, "prompt");
    }

    #[test]
    #[ignore = "controlled fresh-history index benchmark, not a phone measurement"]
    fn benchmark_fresh_history_tail_indexes() {
        use std::{hint::black_box, time::{Duration, Instant}};
        for bytes in [4096, 65536] {
            let messages: Vec<_> = (0..250).map(|n| hm(
                if n % 2 == 0 { "user" } else { "assistant" },
                &format!("{n}:{}", "a".repeat(bytes)),
            )).collect();
            let mut before = Duration::ZERO;
            let mut after = Duration::ZERO;
            for n in 0..40 {
                // Alternate ordering. The old unconditional path is exactly
                // the same index builder with has_tail=true. Input creation
                // stays outside timing, and both results are consumed.
                for has_tail in if n % 2 == 0 { [true, false] } else { [false, true] } {
                    let start = Instant::now();
                    black_box(history_tail_indexes(black_box(&messages), black_box(has_tail)));
                    let elapsed = start.elapsed();
                    if has_tail { before += elapsed; } else { after += elapsed; }
                }
            }
            eprintln!("fixture fresh_history_index 250x{bytes} bytes old_ms={:.6} skipped_ms={:.6} iterations=40", before.as_secs_f64()*25.0, after.as_secs_f64()*25.0);
        }
    }

    #[test]
    fn history_reuses_incoming_text_allocations() {
        for role in ["user", "assistant", "system"] {
            let text = "界 answer **markup**".repeat(512);
            let ptr = text.as_ptr();
            let mut state = SessionState::default();
            state.apply_history(sid(), vec![HistoryMessage {
                response_stats: None, role: role.into(), content: text, tool: None
            }], vec![]);
            assert_eq!(state.transcript[0].text.as_ptr(), ptr);
        }
        let content = format!("\n*\u{2063}thought\u{2063}*\n\n{}", "回答".repeat(512));
        let ptr = content.as_ptr();
        let (answer, reasoning) = history_assistant_content(content);
        assert_eq!(answer.as_ptr(), ptr);
        assert_eq!(answer, "回答".repeat(512));
        assert_eq!(reasoning, "thought");
        let (answer, reasoning) = history_assistant_content(format!("*\u{2063}{}\u{2063}*\nOK", "r".repeat(128 * 1024)));
        assert_eq!(answer, "OK");
        assert_eq!(reasoning.len(), 128 * 1024);
        assert!(answer.capacity() <= 64 * 1024);
    }

    #[test]
    #[ignore = "controlled history buffer-transfer benchmark"]
    fn benchmark_history_buffer_transfer() {
        use std::{hint::black_box, time::{Duration, Instant}};
        for bytes in [4096, 65536] {
            let template = "a".repeat(bytes);
            let mut old = Duration::ZERO;
            let mut new = Duration::ZERO;
            for _ in 0..20 {
                // Incoming message creation is outside both timed sections.
                let messages: Vec<_> = (0..250).map(|_| HistoryMessage {
                    response_stats: None, role: "assistant".into(), content: template.clone(), tool: None
                }).collect();
                let start = Instant::now();
                let entries: Vec<_> = messages.iter().map(|m| {
                    let discarded = m.content.clone();
                    black_box(&discarded);
                    m.content.clone()
                }).collect();
                old += start.elapsed();
                black_box(entries);
                let mut state = SessionState::default();
                let start = Instant::now();
                state.apply_history(sid(), messages, vec![]);
                new += start.elapsed();
                black_box(state);
            }
            eprintln!("history 250x{bytes} bytes: old double-copy only {:.3}ms/load, new full reducer {:.3}ms/load", old.as_secs_f64()*50.0, new.as_secs_f64()*50.0);
        }
    }

    #[test]
    fn attached_history_decodes_reasoning_and_preserves_answer_markdown() {
        let mut s = SessionState::default();
        let content = "*\u{2063}\\*\\*Adding TODO initialization\\*\\*\u{2063}*  \n\n*\u{2063}Checking `path` and C:\\work\u{2063}*  \n\nThe **answer** keeps \\*literal\\* markup.";
        ev(&mut s, E::History { session_id: sid(), messages: vec![HistoryMessage {
            response_stats: None, role: "assistant".into(), content: content.into(), tool: None
        }], images: vec![] });
        assert_eq!(s.transcript[0].reasoning, "**Adding TODO initialization**\n\nChecking `path` and C:\\work");
        assert_eq!(s.transcript[0].text, "The **answer** keeps \\*literal\\* markup.");
        assert!(!s.transcript[0].is_streaming);
    }

    #[test]
    fn history_decoder_preserves_literal_examples_and_partial_wrappers() {
        for content in ["\n\n**ordinary**", "**ordinary**", "*ordinary italic*", "*\u{2063}unfinished", "```\n*\u{2063}example\u{2063}*\n```", "Answer\n*\u{2063}example\u{2063}*"] {
            assert_eq!(history_assistant_content(content.into()), (content.into(), String::new()));
        }
        assert_eq!(history_assistant_content("*\u{2063}é文字 \\[docs\\] \\\\ \\*\u{2063}*".into()),
            (String::new(), "é文字 [docs] \\ *".into()));
        assert_eq!(history_assistant_content("\n\n*\u{2063}Thought\u{2063}*  \r\n\nAnswer".into()),
            ("Answer".into(), "Thought".into()));
    }

    #[test]
    fn user_history_is_not_interpreted_as_reasoning() {
        let mut s = SessionState::default();
        let content = "*\u{2063}literal\u{2063}*";
        ev(&mut s, E::History { session_id: sid(), messages: vec![HistoryMessage {
            response_stats: None, role: "user".into(), content: content.into(), tool: None
        }], images: vec![] });
        assert_eq!(s.transcript[0].text, content);
        assert!(s.transcript[0].reasoning.is_empty());
    }

    #[test]
    fn notification_preview_removes_layout_and_repeated_lines() {
        assert_eq!(notification_preview("## Fixed login\n\n- **Tests:** `12 passed`\n- **Tests:** `12 passed`", 180),
            "Fixed login · Tests: 12 passed");
        let preview = notification_preview(&"界".repeat(200), 180);
        assert_eq!(preview.chars().count(), 180);
        assert!(preview.ends_with('…'));
        assert_eq!(notification_preview("one two three four", 14), "one two three…");
    }

    #[test]
    fn notifications_do_not_reuse_previous_turn_reply() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("first".into()));
        ev(&mut s, E::TextDelta { session_id: sid(), text: "Old result".into(), message_id: None });
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        s.apply_intent(LocalIntent::UserSentMessage("second".into()));
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.alerts[1].body, "Finished without a text response");
    }

    #[test]
    fn notifications_ignore_machine_deliveries_but_stop_at_voice_prompts() {
        let mut s = SessionState::default();
        let mut history = vec![hm("user", "first"), hm("assistant", "Current result"),
            hm("user", "DM from fox: ready"), hm("background_task", "ready")];
        for expected in ["Current result", "Finished without a text response"] {
            s.apply_history(sid(), history.clone(), vec![]);
            s.is_processing = true;
            ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
            assert_eq!(s.alerts.last().unwrap().body, expected);
            history.push(hm("jarvis_user", "follow up"));
        }
    }

    #[test]
    fn queued_followup_does_not_hide_current_result() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("first".into()));
        ev(&mut s, E::TextDelta { session_id: sid(), text: "Current result".into(), message_id: None });
        s.apply_intent(LocalIntent::UserQueuedInterrupt("next".into()));
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.alerts[0].body, "Current result");
        assert_eq!(s.alerts[0].turn.as_ref().unwrap().prompt, "first");
        // Draining the queue does not prove the next observed turn saw it.
        text(&mut s, "Remote result");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        let turn = s.alerts[1].turn.as_ref().unwrap();
        assert_eq!(turn.prompt, "");
        assert_eq!(turn.elapsed_secs, None);
    }

    #[test]
    fn fallback_uses_injected_user_prompt_and_non_cancelled_todos_without_restarting_clock() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("first".into()));
        let started = Instant::now() - std::time::Duration::from_secs(252);
        s.local_turn.started = Some(started);
        ev(&mut s, E::MessageAccepted { session_id: sid() });
        for (prompt, role) in [("latest", None), ("notice", Some("system")), ("job", Some("background_task"))] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt(prompt.into()));
            ev(&mut s, E::SoftInterruptInjected {
                session_id: sid(), client_ids: vec![], point: "D".into(), tools_skipped: None,
                display_role: role.map(str::to_string),
            });
        }
        let mut state = jcode_sdk::todo::TodoSnapshot::default();
        crate::todos::apply(&mut state, r#"{"todos":[{"name":"a","status":"done"},{"name":"b","status":"pending"},{"name":"c","status":"cancelled"}]}"#);
        ev(&mut s, E::TodoState { session_id: sid(), state });
        text(&mut s, "**Done**");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        let turn = s.alerts[0].turn.as_ref().unwrap();
        assert_eq!(turn.prompt, "latest");
        assert_eq!(turn.todos, Some((1, 2)));
        assert!(turn.elapsed_secs.unwrap() >= 252);
        assert_eq!(s.alerts[0].body, "Done");
        assert_eq!(s.local_turn, LocalTurn::default());
    }

    #[test]
    fn fallback_reconnect_uses_history_prompt_without_guessing_duration() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("previous".into()));
        s.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        assert_eq!(s.local_turn, LocalTurn::default());
        attach_running(&mut s);
        ev(&mut s, E::History {
            session_id: sid(), images: vec![],
            messages: vec![
                hm("user", "previous"),
                hm("user", "<transcription>current</transcription>\n<system-reminder>hidden"),
                hm("system", "internal"), hm("user", "<system-reminder>private</system-reminder>"),
                hm("user", "[Scheduled task]\ncheck later"), hm("user", &jcode_sdk::todo::build_auto_poke_message(1)),
                hm("user", IMAGE_LABEL),
            ],
        });
        text(&mut s, "Result");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        let turn = s.alerts[0].turn.as_ref().unwrap();
        assert_eq!(turn.elapsed_secs, None);
        assert_eq!(turn.prompt, "current");
        assert_eq!(turn.todos, None);
    }

    #[test]
    fn fallback_respects_completed_history_and_authoritative_empty_counts() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        let mut done = hm("assistant", "Old reply");
        done.response_stats = Some(Default::default());
        s.apply_history(sid(), vec![hm("user", "old prompt"), done], vec![]);
        ev(&mut s, E::ToolCall {
            session_id: sid(), call_id: "plan".into(), name: "todo".into(),
            input: serde_json::json!({"todos":[{"name":"a","status":"completed"}]}),
        });
        ev(&mut s, E::ToolDone {
            session_id: sid(), call_id: "plan".into(), name: "todo".into(), output: "ok".into(), error: None,
        });
        let turn = s.alert_turn().unwrap();
        assert_eq!(turn.prompt, "");
        assert_eq!(turn.todos, Some((1, 1)));
        let mut state = jcode_sdk::todo::TodoSnapshot::default();
        crate::todos::apply(&mut state, r#"{"todos":[{"name":"a","status":"canceled"}]}"#);
        ev(&mut s, E::TodoState { session_id: sid(), state });
        assert_eq!(s.alert_turn().unwrap().todos, None);
    }

    #[test]
    fn fallback_resets_after_cancel_and_clear() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("stop".into()));
        ev(&mut s, E::SessionStatus { session_id: sid(), status: "cancelled".into(), pending_soft_interrupts: None });
        assert_eq!(s.local_turn, LocalTurn::default());
        s.apply_intent(LocalIntent::UserSentMessage("clear".into()));
        s.apply_intent(LocalIntent::ClearedConversation);
        assert_eq!(s.local_turn, LocalTurn::default());
    }

    #[test]
    fn fallback_failure_keeps_turn_context_once_but_wake_and_idle_errors_do_not() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("fix this".into()));
        s.apply_intent(LocalIntent::UserQueuedInterrupt("later".into()));
        ev(&mut s, E::WakeRequested { session_id: sid(), reason: "task".into(), notification: "Update".into() });
        assert_eq!(s.alerts[0].turn, None);
        ev(&mut s, E::TurnStopped {
            session_id: sid(), reason: TurnStopReason::Failure, message: "offline".into(), provider_stop_reason: None,
        });
        assert_eq!(s.local_turn.started, None);
        let error = |message: &str| E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: message.into() };
        ev(&mut s, error("offline"));
        let turn = s.alerts[1].turn.as_ref().unwrap();
        assert_eq!(turn.prompt, "fix this");
        assert!(turn.elapsed_secs.is_some());
        assert_eq!(s.alerts[1].body, "Error: offline");
        ev(&mut s, error("other request"));
        assert_eq!(s.alerts[2].turn, None);
    }

    fn guardrail(reason: Option<&str>, message: &str) -> E {
        E::TurnStopped {
            session_id: sid(), reason: TurnStopReason::ProviderGuardrail,
            provider_stop_reason: reason.map(str::to_owned), message: message.into(),
        }
    }

    #[test]
    fn provider_block_typed_stop_survives_matching_error_and_done_once() {
        for reason in ["refusal", "content_filter"] {
            let mut s = SessionState::default();
            s.apply_intent(LocalIntent::UserSentMessage("check this".into()));
            let message = "private provider detail mentioning quota and 429";
            let block = ProviderBlock::from_stop_reason(reason).unwrap();
            ev(&mut s, guardrail(Some(reason), message));
            assert_eq!(s.error_banner.as_deref(), Some(block.detail()));
            assert!(!s.is_processing && s.alerts.is_empty() && !s.account_usage_wanted);
            let finished = s.turn_finished_at_ms;
            ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: message.into() });
            ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
            assert_eq!(s.turn_finished_at_ms, finished);
            assert_eq!(s.error_banner.as_deref(), Some(block.detail()));
            assert!(!s.account_usage_wanted);
            assert_eq!(s.alerts.len(), 1);
            assert_eq!(s.alerts[0].turn.as_ref().unwrap().prompt, "check this");
            assert!(s.alerts[0].body.contains(ProviderBlock::TITLE));
            assert!(!s.alerts[0].body.contains("private"));
            s.apply_intent(LocalIntent::DismissError);
            assert!(s.error_banner.is_none());
            ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: message.into() });
            assert_eq!(s.error_banner.as_deref(), Some(message));
            assert!(s.account_usage_wanted && s.alerts[1].turn.is_none());
        }
    }

    #[test]
    fn provider_block_plain_error_is_sanitized_and_never_requests_usage() {
        for message in [
            "invalid_request (cyber_policy): private quota detail",
            "Stream error: invalid_request_error (content_policy_violation): private detail",
            r#"OpenAI API error 400 Bad Request: {"error":{"code":"cyber_policy","message":"private"}}"#,
        ] {
            let mut s = SessionState::default();
            ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::InvalidRequest, message: message.into() });
            ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
            assert_eq!(s.error_banner.as_deref(), Some(ProviderBlock::from_error(message).unwrap().detail()));
            assert!(!s.account_usage_wanted && !s.alerts[0].body.contains("private"));
            s.apply_intent(LocalIntent::UserSentMessage("next".into()));
            assert!(s.error_banner.is_none());
        }
    }

    #[test]
    fn provider_block_does_not_mask_empty_guardrails_or_unrelated_failures() {
        let mut s = SessionState::default();
        let empty = "The model ended its turn without any visible output (stop_reason: end_turn). The provider returned an empty response; this is usually a transient upstream failure rather than a content filter. Retrying the request may help.";
        let receipt = "hosted turn not replayable: invalid_request (cyber_policy): rejected";
        for (reason, message) in [(None, empty), (Some("end_turn"), empty), (Some("content_filter"), receipt)] {
            ev(&mut s, guardrail(reason, message));
            assert_eq!(s.error_banner.as_deref(), Some(message));
            ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: message.into() });
            ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
            assert_eq!(s.error_banner.as_deref(), Some(message));
        }
        ev(&mut s, guardrail(Some("refusal"), "stopped"));
        s.apply_intent(LocalIntent::DismissError);
        ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: "stopped".into() });
        assert!(s.error_banner.is_none());
        ev(&mut s, guardrail(Some("refusal"), "stopped"));
        ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: "rate limit".into() });
        assert_eq!(s.error_banner.as_deref(), Some("rate limit"));
        assert!(s.account_usage_wanted);
    }

    #[test]
    fn pending_duplicate_alerts_are_coalesced() {
        let mut s = SessionState { session_title: Some("  ".into()), ..Default::default() };
        s.alert("Same update", None);
        s.alert("Same update", None);
        assert_eq!(s.alerts.len(), 1);
        assert_eq!(s.alerts[0].title, "jcode");
        s.alerts.clear();
        s.alert("Same update", None);
        assert_eq!(s.alerts.len(), 1, "a later event must still be deliverable");
    }

    #[test]
    fn streams_text_and_tools_into_ordered_entries() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("hi".into()));
        ev(&mut s, E::TextDelta { session_id: sid(), text: "Hel".into(), message_id: None });
        ev(&mut s, E::TextDelta { session_id: sid(), text: "lo".into(), message_id: None });
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "t1".into(), name: "bash".into() });
        ev(&mut s, E::ToolInputDelta { session_id: sid(), call_id: "t1".into(), delta: "ls".into() });
        ev(&mut s, E::ToolDone { session_id: sid(), call_id: "t1".into(), name: "bash".into(), output: "ok".into(), error: None });
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.transcript.len(), 3);
        let a = &s.transcript[1];
        assert_eq!(a.text, "Hello");
        assert!(!a.is_streaming);
        assert!(a.tool_calls.is_empty());
        assert_eq!(s.transcript[2].tool_calls[0].input, "ls");
        assert_eq!(s.transcript[2].tool_calls[0].status, ToolStatus::Succeeded);
        assert!(!s.is_processing);
        assert_eq!(s.alerts.len(), 1);
        assert_eq!(s.alerts[0].body, "Hello");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.alerts.len(), 1, "idle TurnDone must not re-alert");
    }

    fn text(s: &mut SessionState, value: &str) {
        ev(s, E::TextDelta { session_id: sid(), text: value.into(), message_id: None });
    }

    fn reasoning(s: &mut SessionState, value: &str) {
        ev(s, E::ReasoningDelta { session_id: sid(), text: value.into() });
    }

    #[test]
    fn resumed_reasoning_settles_text_in_event_order() {
        let mut s = SessionState::default();
        reasoning(&mut s, "first");
        reasoning(&mut s, " thought");
        text(&mut s, "answer");
        assert!(!s.is_reasoning, "text settles reasoning without ReasoningDone");
        reasoning(&mut s, "second");
        assert_eq!(s.transcript.len(), 3);
        assert_eq!(s.transcript[0].reasoning, "first thought");
        assert_eq!(s.transcript[1].text, "answer");
        assert_eq!(s.transcript[2].reasoning, "second");
        assert!(!s.transcript[0].is_streaming);
        assert!(!s.transcript[1].is_streaming);
        assert!(s.transcript[2].is_streaming);
        ev(&mut s, E::ReasoningDone { session_id: sid(), duration_secs: None });
        assert!(!s.is_reasoning);
        assert!(!s.transcript[2].is_streaming);
        reasoning(&mut s, "third");
        assert_eq!(s.transcript.len(), 4);
        text(&mut s, "final");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.transcript[4].text, "final");
        assert!(s.transcript.iter().all(|e| !e.is_streaming));
    }

    #[test]
    fn old_tool_updates_do_not_reorder_or_split_current_phase() {
        let mut s = SessionState::default();
        text(&mut s, "before tool");
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "old".into(), name: "bash".into() });
        assert!(!s.is_reasoning);
        assert_eq!(s.transcript[0].text, "before tool");
        assert!(s.transcript[0].tool_calls.is_empty());
        assert_eq!(s.transcript[1].tool_calls[0].id, "old");
        for _ in 0..6 {
            reasoning(&mut s, "thinking");
            text(&mut s, "answer");
        }
        let len = s.transcript.len();
        let current_id = s.transcript.last().unwrap().id;
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "old".into(), name: "bash".into() });
        ev(&mut s, E::ToolInputDelta { session_id: sid(), call_id: "old".into(), delta: "draft".into() });
        ev(&mut s, E::ToolCall { session_id: sid(), call_id: "old".into(), name: "bash".into(), input: serde_json::json!({"command": "ls"}) });
        ev(&mut s, E::ToolExec { session_id: sid(), call_id: "old".into(), name: "bash".into() });
        ev(&mut s, E::ToolDone { session_id: sid(), call_id: "old".into(), name: "bash".into(), output: "failed output".into(), error: Some("failure".into()) });
        text(&mut s, " continued");
        assert_eq!(s.transcript.len(), len);
        assert_eq!(s.transcript.last().unwrap().id, current_id);
        assert_eq!(s.transcript.last().unwrap().text, "answer continued");
        let tools: Vec<_> = s.transcript.iter().flat_map(|e| &e.tool_calls).collect();
        assert_eq!(tools.len(), 1);
        assert!(tools[0].input.contains("command"));
        assert_eq!(tools[0].output, "failed output");
        assert_eq!(tools[0].status, ToolStatus::Failed("failure".into()));
    }

    #[test]
    fn replacement_only_replaces_current_text_phase() {
        let mut s = SessionState::default();
        reasoning(&mut s, "first");
        text(&mut s, "draft");
        let text_id = s.transcript[1].id;
        ev(&mut s, E::TextReplace { session_id: sid(), text: "replacement".into(), message_id: None });
        assert_eq!(s.transcript[1].id, text_id);
        assert_eq!(s.transcript[1].text, "replacement");
        reasoning(&mut s, "second");
        ev(&mut s, E::TextReplace { session_id: sid(), text: "new phase".into(), message_id: None });
        assert_eq!(s.transcript.len(), 4);
        assert_eq!(s.transcript[0].reasoning, "first");
        assert_eq!(s.transcript[1].text, "replacement");
        assert_eq!(s.transcript[2].reasoning, "second");
        assert_eq!(s.transcript[3].text, "new phase");
        ev(&mut s, E::TextReplace { session_id: sid(), text: String::new(), message_id: None });
        ev(&mut s, E::TextDone { session_id: sid(), message_id: None });
        assert_eq!(s.transcript.len(), 3, "empty replaced phase is removed");
        assert_eq!(s.transcript[1].text, "replacement");
    }

    #[test]
    fn tools_settle_reasoning_and_late_updates_keep_reasoning_active() {
        let mut s = SessionState::default();
        reasoning(&mut s, "before");
        for id in ["one", "two"] {
            ev(&mut s, E::ToolStart { session_id: sid(), call_id: id.into(), name: "bash".into() });
            assert!(!s.is_reasoning, "tool phase ends the reasoning orb");
        }
        assert_eq!(s.transcript.len(), 2);
        assert!(!s.transcript[0].is_streaming);
        assert_eq!(s.transcript[1].tool_calls.len(), 2);
        reasoning(&mut s, "after");
        ev(&mut s, E::ToolDone { session_id: sid(), call_id: "one".into(), name: "bash".into(), output: "ok".into(), error: None });
        assert!(s.is_reasoning, "old tool completion is not a new phase");
        assert_eq!(s.transcript.len(), 3);
        assert_eq!(s.transcript[2].reasoning, "after");
        assert!(s.transcript[2].is_streaming);
    }

    #[test]
    fn missing_tool_start_still_settles_text_for_every_tool_event() {
        for event in [
            E::ToolInputDelta { session_id: sid(), call_id: "t".into(), delta: "input".into() },
            E::ToolCall { session_id: sid(), call_id: "t".into(), name: "bash".into(), input: serde_json::json!("input") },
            E::ToolExec { session_id: sid(), call_id: "t".into(), name: "bash".into() },
            E::ToolDone { session_id: sid(), call_id: "t".into(), name: "bash".into(), output: "done".into(), error: None },
        ] {
            let mut s = SessionState::default();
            text(&mut s, "before");
            ev(&mut s, event);
            reasoning(&mut s, "after");
            assert_eq!(s.transcript.len(), 3);
            assert_eq!(s.transcript[0].text, "before");
            assert_eq!(s.transcript[1].tool_calls.len(), 1);
            assert_eq!(s.transcript[2].reasoning, "after");
        }
    }

    #[test]
    fn cancellation_and_history_replace_settled_phases_cleanly() {
        let mut s = SessionState::default();
        reasoning(&mut s, "first");
        text(&mut s, "answer");
        reasoning(&mut s, "second");
        ev(&mut s, E::SessionStatus { session_id: sid(), status: "cancelled".into(), pending_soft_interrupts: None });
        assert!(!s.is_processing);
        assert!(!s.is_reasoning);
        assert_eq!(s.transcript.len(), 3);
        assert!(s.transcript.iter().all(|e| !e.is_streaming));
        ev(&mut s, E::History { session_id: sid(), messages: vec![HistoryMessage {
            response_stats: None, role: "assistant".into(), content: "persisted answer".into(), tool: None
        }], images: vec![] });
        assert_eq!(s.transcript.len(), 1);
        assert_eq!(s.transcript[0].text, "persisted answer");
        text(&mut s, "next response");
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.transcript[0].text, "persisted answer");
    }

    #[test]
    fn tool_done_after_text_done_updates_existing_card() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("hi".into()));
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "t1".into(), name: "bash".into() });
        ev(&mut s, E::ToolExec { session_id: sid(), call_id: "t1".into(), name: "bash".into() });
        ev(&mut s, E::TextDone { session_id: sid(), message_id: None });
        ev(&mut s, E::ToolDone { session_id: sid(), call_id: "t1".into(), name: "bash".into(), output: "hi".into(), error: None });
        ev(&mut s, E::TextDelta { session_id: sid(), text: "ok".into(), message_id: None });
        let tools: Vec<_> = s.transcript.iter().flat_map(|e| &e.tool_calls).collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].status, ToolStatus::Succeeded);
        assert_eq!(tools[0].output, "hi");
    }

    fn hm(role: &str, content: &str) -> HistoryMessage {
        HistoryMessage { response_stats: None, role: role.into(), content: content.into(), tool: None }
    }

    fn attach_running(s: &mut SessionState) {
        let session: jcode_sdk::SessionInfo =
            serde_json::from_value(serde_json::json!({"session_id":"s","status":"processing"})).unwrap();
        ev(s, E::Attached { session });
    }

    #[test]
    fn shortcut_location_is_bound_to_the_attached_session_and_directory() {
        let mut s = SessionState::default();
        s.requested_home = true;
        let attach = |s: &mut SessionState, id: &str, dir: &str| {
            let session = serde_json::from_value(serde_json::json!({
                "session_id": id, "status": "idle", "working_dir": dir,
            })).unwrap();
            ev(s, E::Attached { session });
        };
        attach(&mut s, "a", "/repo/src");
        assert!(!s.requested_home);
        s.repo_root = Some("/repo".into());
        s.git_branch = Some(("/repo/src".into(), "feature/sidebar".into()));
        attach(&mut s, "a", "/repo/src");
        assert_eq!(s.git_branch.as_ref().unwrap().1, "feature/sidebar");
        assert_eq!(s.repo_root.as_deref(), Some("/repo"));
        attach(&mut s, "b", "/repo/src");
        assert!(s.git_branch.is_none());
        s.git_branch = Some(("/repo/src".into(), "main".into()));
        assert!(s.repo_root.is_none());
        s.repo_root = Some("/repo".into());
        attach(&mut s, "b", "/other");
        assert!(s.git_branch.is_none());
        assert!(s.repo_root.is_none());
    }

    /// Attaching to a running turn: live deltas can arrive before the history
    /// snapshot. The snapshot must not drop them, nor be dropped itself.
    #[test]
    fn history_after_live_deltas_keeps_both() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        assert!(s.is_processing, "an attached 'processing' session is busy");
        text(&mut s, " and over long spans");
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![hm("user", "earlier"), hm("assistant", "done"), hm("user", "write about rivers")],
            images: vec![],
        });
        let texts: Vec<_> = s.transcript.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["earlier", "done", "write about rivers", " and over long spans"]);
        assert!(s.transcript[3].is_streaming);
        text(&mut s, " of time");
        assert_eq!(s.transcript.len(), 4);
        assert_eq!(s.transcript[3].text, " and over long spans of time");
        // A later full snapshot during the turn replaces history but keeps the
        // live tail exactly once.
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![hm("user", "earlier"), hm("assistant", "done"), hm("user", "write about rivers")],
            images: vec![],
        });
        assert_eq!(s.transcript.len(), 4);
        // After the turn the authoritative history replaces the truncated tail.
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![
                hm("user", "earlier"),
                hm("assistant", "done"),
                hm("user", "write about rivers"),
                hm("assistant", "Rivers carve stone and over long spans of time"),
            ],
            images: vec![],
        });
        let texts: Vec<_> = s.transcript.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["earlier", "done", "write about rivers", "Rivers carve stone and over long spans of time"]);
    }

    /// Live tool cards streamed before the snapshot survive it.
    #[test]
    fn history_keeps_live_tools_of_running_turn() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "t1".into(), name: "bash".into() });
        ev(&mut s, E::History { session_id: sid(), messages: vec![hm("user", "go")], images: vec![] });
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.transcript[1].tool_calls.len(), 1);
        ev(&mut s, E::ToolDone { session_id: sid(), call_id: "t1".into(), name: "bash".into(), output: "x".into(), error: None });
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.transcript[1].tool_calls[0].status, ToolStatus::Succeeded);
    }

    /// A settled live message the snapshot also contains is not duplicated.
    #[test]
    fn history_drops_live_text_it_already_stores() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        text(&mut s, "I'll run it now.");
        ev(&mut s, E::TextDone { session_id: sid(), message_id: None });
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![hm("user", "go"), hm("assistant", "I'll run it now.")],
            images: vec![],
        });
        let texts: Vec<_> = s.transcript.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["go", "I'll run it now."]);
    }

    /// Idle snapshot: stale assistant entries are replaced, never kept.
    #[test]
    fn idle_history_replaces_assistant_entries() {
        let mut s = SessionState::default();
        text(&mut s, "stale");
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        ev(&mut s, E::History { session_id: sid(), messages: vec![hm("assistant", "fresh")], images: vec![] });
        let texts: Vec<_> = s.transcript.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["fresh"]);
    }

    #[test]
    fn tool_joined_mid_input_gets_its_name() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        ev(&mut s, E::ToolInputDelta { session_id: sid(), call_id: "t1".into(), delta: "{}".into() });
        ev(&mut s, E::ToolExec { session_id: sid(), call_id: "t1".into(), name: "bash".into() });
        assert_eq!(s.transcript[0].tool_calls[0].name, "bash");
    }

    #[test]
    fn history_tool_rows_rebuild_cards() {
        let mut s = SessionState::default();
        let tool = |id: &str, out: &str| HistoryMessage {
            response_stats: None,
            role: "tool".into(),
            content: out.into(),
            tool: Some(jcode_sdk::HistoryTool { id: id.into(), name: "bash".into(), input: serde_json::json!({"command":"ls"}) }),
        };
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![hm("user", "go"), hm("assistant", "on it"), tool("a", "x"), tool("b", "y"), hm("assistant", "done"),
                // A row from an older server without tool identity is skipped.
                hm("tool", "orphan")],
            images: vec![],
        });
        assert_eq!(s.transcript.len(), 4);
        let cards = &s.transcript[2].tool_calls;
        assert_eq!(cards.iter().map(|c| (c.id.as_str(), c.output.as_str())).collect::<Vec<_>>(), [("a", "x"), ("b", "y")]);
        assert!(cards[0].input.contains("ls"));
        assert_eq!(s.transcript[3].text, "done");
    }

    #[test]
    fn processing_status_event_marks_busy() {
        let mut s = SessionState::default();
        ev(&mut s, E::SessionStatus { session_id: sid(), status: "processing".into(), pending_soft_interrupts: None });
        assert!(s.is_processing);
    }

    #[test]
    fn history_keeps_unseen_optimistic_tail() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("new one".into()));
        let old = HistoryMessage { response_stats: None, role: "user".into(), content: "old".into(), tool: None };
        ev(&mut s, E::History { session_id: sid(), messages: vec![old], images: vec![] });
        let texts: Vec<_> = s.transcript.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["old", "new one"]);
        assert_eq!(s.session_id.as_deref(), Some("s"));
    }

    #[test]
    fn synced_and_sdk_history_use_the_same_daemon_delivery_semantics() {
        let report = "Agent QA Worker completed their work.\n\nFinal response:\nAll good";
        let rows = [
            ("user", "Please verify", Role::User),
            ("user", report, Role::System),
            ("system", "DM from fox: done", Role::System),
            ("background_task", "worker report", Role::System),
            ("file_activity", "edit", Role::System),
            ("swarm", "another update", Role::Swarm),
            ("user", "Agent fox stopped.", Role::User),
            ("user", "<system-reminder>model only", Role::System),
            ("assistant", report, Role::Assistant),
            ("jarvis_user", "voice", Role::User),
        ];
        let synced = synced_transcript_entries(rows.iter().enumerate().map(|(seq, (role, text, _))| {
            serde_json::from_value(serde_json::json!({
                "seq":seq, "role":role, "text":"flattened", "display_text":text
            })).unwrap()
        }).collect());
        let messages: Vec<_> = rows.iter().map(|(role, text, _)| hm(role, text)).collect();
        let mut state = SessionState::default();
        state.apply_history(sid(), messages, vec![]);
        for entries in [&synced, &state.transcript] {
            assert_eq!(entries.len(), rows.len());
            for (entry, (_, text, role)) in entries.iter().zip(rows) {
                assert_eq!((entry.text.as_str(), entry.role), (text, role));
            }
        }
    }

    fn injected(session: &str, ids: &[&str], role: Option<&str>) -> E {
        E::SoftInterruptInjected {
            session_id: session.into(), client_ids: ids.iter().map(|id| (*id).into()).collect(),
            point: "remote".into(), tools_skipped: None, display_role: role.map(str::to_owned),
        }
    }

    #[test]
    fn hosted_notices_do_not_consume_voice_or_typed_queue_even_after_history_refresh() {
        let mut s = SessionState { session_id: Some(sid()), is_processing: true, ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "new".into(), capabilities: vec!["soft_interrupt_ids".into()] });
        for (id, text) in [(11, "<transcription>\nSpoken\n</transcription>"), (12, "Typed")] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt(text.into()));
            s.bind_queued_interrupt(id);
        }
        let first = s.transcript[0].id;
        s.images.insert(first, vec![photo(1)]);
        for role in ["system", "background_task", "file_activity", "swarm", "future_event"] {
            ev(&mut s, injected("s", &["ios-11"], Some(role)));
        }
        ev(&mut s, injected("other", &["ios-11"], None));
        ev(&mut s, injected("s", &["ios-99"], None));
        ev(&mut s, injected("s", &[], None));
        s.apply_history(sid(), vec![hm("user", "Typed"), hm("assistant", "working")], vec![]);
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: Some(2) });
        assert_eq!(s.pending_interrupts.len(), 2);
        assert_eq!(s.transcript.iter().filter(|e| e.is_queued).count(), 2);
        assert_eq!(s.images_for(first), [photo(1)]);
        ev(&mut s, injected("s", &["ios-12", "ios-12"], None));
        assert_eq!(s.pending_interrupts.len(), 1);
        assert_eq!(user_prompt_text(&s.pending_interrupts[0]), Some("Spoken"));
        ev(&mut s, injected("s", &["ios-11"], Some("jarvis_user")));
        assert!(!s.has_pending_interrupts());
        assert!(s.interrupt_receipts.is_empty());
        assert_eq!(s.transcript.last().unwrap().id, first);
        assert!(s.transcript.last().unwrap().is_prompt());
        assert_eq!(s.images_for(first), [photo(1)]);
    }

    #[test]
    fn direct_reattach_preserves_uncertain_media_and_matches_only_the_original_receipt() {
        let mut s = SessionState { session_id: Some(sid()), is_processing: true, ..Default::default() };
        let hello = || E::HelloOk {
            version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into(), "soft_interrupt_ids".into()],
        };
        ev(&mut s, hello());
        s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
        s.bind_queued_interrupt(41);
        let first = s.transcript[0].id;
        s.attach_images_to_last_prompt(vec![photo(1)]);
        s.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        ev(&mut s, hello());
        s.apply_history(sid(), vec![hm("user", "same")], vec![]);
        assert!(s.interrupt_unconfirmed(first));
        assert_eq!(s.images_for(first), [photo(1)]);
        assert!(!s.has_pending_interrupts());
        for id in [42, 43] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
            s.bind_queued_interrupt(id);
        }
        ev(&mut s, injected("s", &["ios-43"], Some("user")));
        assert_eq!(s.pending_interrupts, ["same"]);
        ev(&mut s, E::TextDelta { session_id: sid(), message_id: None, text: "live".into() });
        ev(&mut s, injected("other", &["ios-41"], Some("user")));
        assert!(s.interrupt_unconfirmed(first));
        ev(&mut s, injected("s", &["ios-41", "ios-41"], Some("user")));
        assert!(!s.interrupt_unconfirmed(first));
        assert!(s.transcript.last().unwrap().is_streaming);
        assert_eq!(s.pending_interrupts, ["same"]);
        assert_eq!(s.images_for(first), [photo(1)]);
        ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: "turn failed".into() });
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.error_banner.as_deref(), Some("turn failed"));
        assert_eq!(s.transcript.iter().filter(|e| s.interrupt_unconfirmed(e.id)).count(), 1);
        s.apply_intent(LocalIntent::ClearedConversation);
        assert!(s.interrupt_receipts.is_empty() && s.images.is_empty());
        assert!(s.direct_unconfirmed.unwrap().is_empty());
    }

    fn recall_fixture() -> (SessionState, u64, u64) {
        let mut s = SessionState { phase: ConnectionPhase::Connected, session_id: Some(sid()),
            supports_interrupt_ids: true, is_processing: true, ..Default::default() };
        for id in [41, 42] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt("again".into()));
            s.bind_queued_interrupt(id);
            s.attach_images_to_last_prompt(vec![photo(id as u8)]);
        }
        let first = s.transcript[0].id;
        let second = s.transcript[1].id;
        assert!(s.can_recall_interrupt(second));
        s.pending_recall = Some(PendingRecall { session_id: sid(), epoch: s.connection_epoch, entry: second,
            client_id: "ios-42".into(), request_id: 43, drained: false });
        (s, first, second)
    }

    fn recall_reply(cancelled: bool) -> ConnectionOutput {
        ConnectionOutput::InterruptRecall { session_id: sid(), request_id: 43, client_id: "ios-42".into(), cancelled }
    }

    #[test]
    fn confirmed_recall_and_failed_voice_videos_keep_distinct_review_slots() {
        let (mut s, _, _) = recall_fixture();
        let clip = |n| SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, n]);
        for n in 1..=2 {
            assert!(s.defer_voice_draft(format!("clip {n}"), vec![clip(n)]));
        }
        assert!(!s.stage_recalled_prompt("wrong".into(), vec![]));
        s.apply(recall_reply(true));
        s.apply(recall_reply(true));
        assert_eq!(s.recalled_attachment_count(), 3);
        s.apply_history("other".into(), vec![], vec![]);
        assert!(s.take_recalled_prompt().is_none() && s.owns_recall());
        s.apply_history(sid(), vec![], vec![]);
        assert_eq!(s.take_recalled_prompt(), Some(("again".into(), vec![photo(42)])));
        for n in 1..=2 {
            assert_eq!(s.take_recalled_prompt(), Some((format!("clip {n}"), vec![clip(n)])));
        }
        assert!(!s.owns_recall());
    }

    #[test]
    fn targeted_cancel_preserves_the_other_identical_interrupt_and_its_photo() {
        let (mut s, first, second) = recall_fixture();
        assert!(!s.can_recall_interrupt(first));
        assert!(s.take_unsent_prompt(first).is_none());
        ev(&mut s, E::SoftInterruptsCancelled {
            cancelled: vec!["ios-42".into(), "other-client".into()], not_queued: vec!["ios-41".into()],
        });
        for (session, request_id, id) in [("other", 43, 42), ("s", 44, 42), ("s", 43, 41)] {
            s.apply(ConnectionOutput::InterruptRecall {
                session_id: session.into(), request_id, client_id: format!("ios-{id}"), cancelled: true,
            });
        }
        assert!(s.recalling_interrupt(second) && !s.has_recalled_prompt());
        assert!(s.owns_recall());
        assert_eq!(s.pending_interrupts, ["again", "again"]);
        s.apply_history(sid(), vec![], vec![]);
        s.apply(recall_reply(true));
        assert_eq!(s.pending_interrupts, ["again"]);
        assert_eq!(s.transcript.len(), 1);
        assert_eq!(s.transcript[0].id, first);
        assert!(s.images_for(second).is_empty());
        assert_eq!(s.images_for(first), [photo(41)]);
        assert_eq!(s.interrupt_receipts.len(), 1);
        assert!(s.is_processing && s.has_recalled_prompt() && !s.can_recall_interrupt(first));
        s.apply(ConnectionOutput::Phase(ConnectionPhase::Disconnected));
        s.apply_history("other".into(), vec![], vec![]);
        assert!(s.owns_recall() && !s.has_recalled_prompt());
        assert!(s.take_recalled_prompt().is_none());
        s.apply_history(sid(), vec![], vec![]);
        assert_eq!(s.take_recalled_prompt(), Some(("again".into(), vec![photo(42)])));
        assert!(!s.owns_recall());
        s.apply(recall_reply(true));
        assert!(!s.has_recalled_prompt());
    }

    #[test]
    fn delivered_photo_ordinals_skip_still_queued_prompts() {
        let (mut s, first, second) = recall_fixture();
        s.pending_recall = None;
        ev(&mut s, injected("s", &["ios-42"], Some("user")));
        ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![rendered(0, &photo(42))] });
        assert_eq!(s.images_for(first), [photo(41)]);
        assert_eq!(s.images_for(second), [photo(42)]);
        s.pending_recall = Some(PendingRecall { session_id: sid(), epoch: s.connection_epoch, entry: first,
            client_id: "ios-41".into(), request_id: 44, drained: false });
        s.apply(ConnectionOutput::InterruptRecall { session_id: sid(), request_id: 44,
            client_id: "ios-41".into(), cancelled: true });
        assert_eq!(s.take_recalled_prompt(), Some(("again".into(), vec![photo(41)])));
        assert_eq!(s.images_for(second), [photo(42)]);
    }

    #[test]
    fn another_session_cannot_drain_a_recall_or_end_this_turn() {
        let (mut s, first, second) = recall_fixture();
        ev(&mut s, E::TurnDone { session_id: "other".into(), pending_soft_interrupts: None });
        ev(&mut s, E::TurnStopped { session_id: "other".into(), reason: TurnStopReason::Interrupted,
            message: String::new(), provider_stop_reason: None });
        assert!(s.is_processing && s.recalling_interrupt(second));
        assert_eq!(s.pending_interrupts, ["again", "again"]);
        s.apply(recall_reply(true));
        assert_eq!(s.pending_interrupts, ["again"]);
        assert_eq!(s.images_for(first), [photo(41)]);
        assert_eq!(s.take_recalled_prompt(), Some(("again".into(), vec![photo(42)])));
    }

    #[test]
    fn injection_or_link_replacement_invalidates_recall_without_losing_media() {
        let (mut s, _, second) = recall_fixture();
        ev(&mut s, injected("other", &["ios-42"], Some("user")));
        ev(&mut s, injected("s", &["ios-41"], Some("user")));
        assert!(s.recalling_interrupt(second));
        ev(&mut s, injected("s", &["ios-42"], Some("user")));
        s.apply(recall_reply(true));
        assert!(!s.has_recalled_prompt() && !s.has_pending_interrupts());
        assert_eq!(s.images_for(second), [photo(42)]);
        assert!(s.is_processing && s.error_banner.is_none() && !s.notices.is_empty());

        for epoch_only in [false, true] {
            let (mut s, _, second) = recall_fixture();
            if epoch_only { s.connection_epoch += 1; }
            else { s.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 })); }
            s.apply(recall_reply(true));
            assert!(!s.recalling_interrupt(second) && !s.has_recalled_prompt());
            assert_eq!(s.pending_interrupts.len(), 2);
            assert_eq!(s.images_for(second), [photo(42)]);
        }
    }

    #[test]
    fn failed_turn_preserves_requeued_sdk_prompts_until_a_receipt_or_zero_count() {
        let (mut s, first, second) = recall_fixture();
        s.pending_recall = None;
        ev(&mut s, injected("s", &["ios-41"], Some("user")));
        ev(&mut s, E::TurnStopped { session_id: sid(), reason: TurnStopReason::Failure,
            message: "offline".into(), provider_stop_reason: None });
        ev(&mut s, E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: "offline".into() });
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: Some(1) });
        assert!(!s.is_processing && s.can_recall_interrupt(second));
        assert_eq!(s.pending_interrupts, ["again"]);
        assert_eq!(s.interrupt_receipts[&second], "ios-42");
        assert_eq!(s.images_for(first), [photo(41)]);
        assert_eq!(s.images_for(second), [photo(42)]);
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: Some(0) });
        assert!(!s.has_pending_interrupts() && !s.can_recall_interrupt(second));
    }

    #[test]
    fn terminal_push_before_recall_reply_defers_only_the_requested_row() {
        for cancelled in [true, false] {
            let (mut s, first, second) = recall_fixture();
            ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
            assert!(!s.transcript[0].is_queued && s.recalling_interrupt(second));
            assert_eq!(s.images_for(first), [photo(41)]);
            s.apply_intent(LocalIntent::UserQueuedInterrupt("next".into()));
            s.apply(recall_reply(cancelled));
            assert_eq!(s.pending_interrupts, ["next"]);
            assert_eq!(s.has_recalled_prompt(), cancelled);
            assert_eq!(s.images_for(second).is_empty(), cancelled);
            assert!(!s.is_processing && s.error_banner.is_none());
        }
    }

    #[test]
    fn unsent_take_requires_a_pending_unbound_row_and_never_uses_text_identity() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
        let old = s.transcript[0].id;
        s.direct_unconfirmed = Some(HashMap::new());
        s.mark_unconfirmed_interrupts();
        for tag in [1, 2] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
            s.attach_images_to_last_prompt(vec![photo(tag)]);
        }
        let local = s.transcript[1].id;
        let bound = s.transcript[2].id;
        s.bind_queued_interrupt(22);
        for id in [old, bound, 999] { assert!(s.take_unsent_prompt(id).is_none()); }
        assert_eq!(s.take_unsent_prompt(local), Some(("same".into(), vec![photo(1)])));
        assert!(s.take_unsent_prompt(local).is_none());
        assert_eq!(s.pending_interrupts, ["same"]);
        assert_eq!(s.images_for(bound), [photo(2)]);
        assert!(s.interrupt_unconfirmed(old));
        s.apply_intent(LocalIntent::UserQueuedInterrupt("stale".into()));
        s.pending_interrupts.pop();
        assert!(s.take_unsent_prompt(s.transcript.last().unwrap().id).is_none());
    }

    #[test]
    fn queued_interrupt_resolves_on_injection() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserQueuedInterrupt("stop".into()));
        s.bind_queued_interrupt(1);
        ev(&mut s, injected("s", &[], Some("system")));
        assert!(s.has_pending_interrupts());
        ev(&mut s, injected("s", &[], None));
        assert!(!s.has_pending_interrupts());
        assert!(s.interrupt_receipts.is_empty());
        assert!(!s.transcript[0].is_queued);
    }

    #[test]
    fn interrupted_turn_leaves_notice_not_error() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("hi".into()));
        ev(&mut s, E::TurnStopped { session_id: sid(), reason: TurnStopReason::Interrupted, message: String::new(), provider_stop_reason: None });
        assert!(!s.is_processing && s.error_banner.is_none());
        assert_eq!(s.notices[0].message, "Interrupted");
    }

    #[test]
    fn disconnect_drops_empty_stub() {
        let mut s = SessionState::default();
        ev(&mut s, E::TextReplace { session_id: sid(), text: String::new(), message_id: None });
        s.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        assert!(s.transcript.is_empty());
    }

    fn photo(tag: u8) -> SessionImage {
        SessionImage::new("image/jpeg", vec![0xff, 0xd8, tag])
    }

    fn clip(tag: u8) -> SessionImage {
        SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, tag])
    }

    #[test]
    fn history_video_echo_skips_old_captions_even_after_acceptance() {
        let session = || "session_exec-live".to_owned();
        let caption = "Video attached.";
        let mut s = SessionState { phase: ConnectionPhase::Connected, ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] });
        s.apply_history(session(), vec![hm("user", caption)], vec![rendered(0, &clip(1))]);
        s.apply_intent(LocalIntent::UserSentMessage(caption.into()));
        s.attach_images_to_last_prompt(vec![clip(2)]);
        let new = s.transcript.last().unwrap().id;
        assert!(s.uploading_media());
        for accepted in [false, true] {
            if accepted { ev(&mut s, E::MessageAccepted { session_id: session() }); }
            s.apply_history(session(), vec![hm("user", caption)], vec![rendered(0, &clip(1))]);
            assert_eq!(s.transcript.len(), 2, "stale history, accepted={accepted}");
            assert_eq!(s.transcript[1].id, new);
            assert_eq!(s.images_for(new), [clip(2)]);
        }
        for _ in 0..2 {
            s.apply_history(session(), vec![hm("user", caption), hm("user", caption)], vec![]);
            assert_eq!(s.transcript.len(), 2);
            assert_eq!(s.images_for(s.transcript[0].id), [clip(1)]);
            assert_eq!(s.images_for(s.transcript[1].id), [clip(2)]);
        }
    }

    #[test]
    fn history_video_echo_consumes_each_caption_once_in_order() {
        let mut s = SessionState::default();
        for tag in [1, 2] {
            s.apply_intent(LocalIntent::UserSentMessage("same".into()));
            s.attach_images_to_last_prompt(vec![clip(tag)]);
        }
        // An older, previously unseen prompt has the same caption but different bytes.
        for n in 1..=3 {
            let rows = (0..n).map(|_| hm("user", "same")).collect();
            s.apply_history(sid(), rows, vec![rendered(0, &clip(0))]);
            assert_eq!(s.transcript.len(), 3, "{n} stored prompts");
            for (tag, row) in s.transcript.iter().enumerate() {
                assert_eq!(s.images_for(row.id), [clip(tag as u8)]);
            }
        }
    }

    #[test]
    fn history_video_echo_prefers_matching_bytes_to_an_earlier_empty_slot() {
        for count in [1, 2] {
            let mut s = SessionState::default();
            for _ in 0..count {
                s.apply_intent(LocalIntent::UserSentMessage("same".into()));
                s.attach_images_to_last_prompt(vec![clip(1)]);
            }
            s.apply_history(sid(), vec![hm("user", "same"), hm("user", "same")], vec![rendered(1, &clip(1))]);
            assert_eq!(s.transcript.len(), 2);
            assert_eq!(s.images.len(), count);
            assert_eq!(s.images_for(s.transcript[1].id), [clip(1)]);
        }
    }

    #[test]
    fn history_video_echo_older_snapshot_cannot_reopen_an_already_seen_slot() {
        let mut s = SessionState::default();
        let old = || vec![hm("user", "first"), hm("user", "same")];
        s.apply_history(sid(), old(), vec![]);
        s.apply_intent(LocalIntent::UserSentMessage("same".into()));
        s.attach_images_to_last_prompt(vec![clip(2)]);
        s.apply_history(sid(), vec![hm("user", "first")], vec![]);
        s.apply_history(sid(), old(), vec![]);
        assert_eq!(s.transcript.len(), 3);
        assert!(s.images_for(s.transcript[1].id).is_empty());
        assert_eq!(s.images_for(s.transcript[2].id), [clip(2)]);
    }

    #[test]
    fn history_video_echo_idle_stale_snapshot_does_not_reopen_an_identical_sheet() {
        let session = || "session_exec-live".to_owned();
        let mut s = SessionState { phase: ConnectionPhase::Connected, ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] });
        let movie = clip(1);
        let sheet = movie.direct_preview(vec![0xff, 0xd8, 0xff, 1, 0xff, 0xd9]);
        let rows = || vec![hm("user", "first"), hm("user", "same")];
        s.apply_history(session(), rows(), vec![rendered(1, &sheet)]);
        s.apply_history(session(), vec![hm("user", "first")], vec![]);
        s.apply_intent(LocalIntent::UserSentMessage("same".into()));
        s.attach_images_to_last_prompt(vec![movie.clone()]);
        ev(&mut s, E::MessageAccepted { session_id: session() });
        s.apply_history(session(), rows(), vec![rendered(1, &sheet)]);
        assert_eq!(s.transcript.len(), 3);
        assert_eq!(s.images_for(s.transcript[1].id), [sheet.clone()]);
        assert_eq!(s.images_for(s.transcript[2].id), [movie.clone()]);
        let mut current = rows();
        current.push(hm("user", "same"));
        s.apply_history(session(), current, vec![rendered(1, &sheet), rendered(2, &sheet)]);
        assert_eq!(s.transcript.len(), 3);
        assert_eq!(s.images_for(s.transcript[1].id), [sheet]);
        assert_eq!(s.images_for(s.transcript[2].id), [movie]);
    }

    #[test]
    fn history_video_echo_reuses_only_verified_same_session_prompt_ordinals() {
        let mut s = SessionState::default();
        s.apply_history(sid(), vec![hm("user", "same"), hm("user", "same")],
            vec![rendered(0, &clip(1)), rendered(1, &clip(2))]);
        let marker = "Earlier remote history - 1 older historical messages hidden. Showing 1 of 2 messages. Scroll to the top to load more. Hidden user prompts: 1.";
        s.apply_history(sid(), vec![hm("system", marker), hm("user", "same")], vec![]);
        assert_eq!(s.images_for(s.transcript[1].id), [clip(2)]);
        s.apply_history(sid(), vec![hm("system", "Earlier remote history - unknown"), hm("user", "same")], vec![]);
        assert!(s.images.is_empty());
        s.apply_history(sid(), vec![hm("user", "same")], vec![rendered(0, &clip(2))]);
        s.apply_history("other".into(), vec![hm("user", "same")], vec![]);
        assert!(s.images.is_empty());

        let mut peek = SessionState::default();
        peek.apply_peek_history(E::History { session_id: sid(), messages: vec![hm("user", "same")], images: vec![] });
        peek.apply_intent(LocalIntent::UserSentMessage("same".into()));
        peek.attach_images_to_last_prompt(vec![clip(3)]);
        peek.apply_history(sid(), vec![hm("user", "older"), hm("user", "same")], vec![]);
        assert_eq!(peek.transcript.len(), 3, "expanding an undated peek is not a new echo");
        assert_eq!(peek.images_for(peek.transcript[2].id), [clip(3)]);
    }

    #[test]
    fn history_video_echo_matches_only_a_receipted_group_in_either_order() {
        let combined = "first\n\nsecond";
        for history_first in [false, true] {
            let mut s = SessionState { is_processing: true, ..Default::default() };
            s.apply_history(sid(), vec![hm("user", combined)], vec![rendered(0, &clip(0))]);
            for (tag, caption) in [(1, "first"), (2, "second")] {
                s.apply_intent(LocalIntent::UserQueuedInterrupt(caption.into()));
                s.attach_images_to_last_prompt(vec![clip(tag)]);
                s.bind_queued_interrupt(tag.into());
            }
            let rows = || vec![hm("user", combined), hm("user", combined)];
            if history_first {
                s.apply_history(sid(), rows(), vec![rendered(1, &clip(1)), rendered(1, &clip(2))]);
                ev(&mut s, injected("s", &["ios-1", "ios-2"], Some("system")));
                assert_eq!(s.pending_interrupts, ["first", "second"]);
                assert_eq!(s.interrupt_receipts.len(), 2);
            }
            ev(&mut s, injected("s", &["ios-1", "ios-2"], Some("user")));
            assert!(!s.has_pending_interrupts());
            if !history_first {
                s.apply_history(sid(), vec![hm("user", combined)], vec![]);
                assert_eq!(s.transcript.len(), 3, "an old group cannot consume the new one");
                s.apply_history(sid(), rows(), vec![]);
            }
            assert_eq!(s.transcript.len(), 2, "history first={history_first}");
            s.apply_history(sid(), rows(), vec![]);
            assert_eq!(s.transcript.len(), 2);
            assert_eq!(s.images_for(s.transcript[0].id), [clip(0)]);
            assert_eq!(s.images_for(s.transcript[1].id), [clip(1), clip(2)]);
        }
    }

    #[test]
    fn history_video_echo_never_combines_independent_receipts() {
        let mut s = SessionState { is_processing: true, ..Default::default() };
        for tag in [1, 2] {
            s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
            s.attach_images_to_last_prompt(vec![clip(tag)]);
            s.bind_queued_interrupt(tag.into());
            ev(&mut s, injected("s", &[&format!("ios-{tag}")], Some("user")));
        }
        s.apply_history(sid(), vec![hm("user", "same\n\nsame")], vec![]);
        assert_eq!(s.transcript.len(), 3);
        assert!(s.images_for(s.transcript[0].id).is_empty());
        assert_eq!(s.images_for(s.transcript[1].id), [clip(1)]);
        assert_eq!(s.images_for(s.transcript[2].id), [clip(2)]);
    }

    #[test]
    fn history_video_echo_direct_sheet_waits_for_acceptance_and_never_follows_a_bare_caption() {
        let session = || "session_exec-live".to_owned();
        let mut s = SessionState { phase: ConnectionPhase::Connected, session_id: Some(session()), ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] });
        let video = clip(1);
        s.apply_intent(LocalIntent::UserSentMessage("same".into()));
        s.attach_images_to_last_prompt(vec![video.clone()]);
        let sheet = video.direct_preview(vec![0xff, 0xd8, 0xff, 1, 0xff, 0xd9]);
        s.apply_history(session(), vec![hm("user", "same")], vec![rendered(0, &sheet)]);
        assert!(s.uploading_media());
        assert_eq!(s.images_for(s.transcript[0].id), [sheet]);
        assert_eq!(s.images_for(s.transcript[1].id), [clip(1)]);
        ev(&mut s, E::MessageAccepted { session_id: session() });
        assert_eq!(s.transcript.len(), 1);
        assert_eq!(s.images_for(s.transcript[0].id), [clip(1)]);
        s.apply_history(session(), vec![hm("user", "same")], vec![]);
        assert!(s.images.is_empty());
    }

    #[test]
    fn history_video_echo_shorter_history_before_acceptance_keeps_the_raced_slot() {
        let session = || "session_exec-live".to_owned();
        let mut s = SessionState { phase: ConnectionPhase::Connected, session_id: Some(session()), ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] });
        let movie = clip(1);
        s.apply_intent(LocalIntent::UserSentMessage("same".into()));
        s.attach_images_to_last_prompt(vec![movie.clone()]);
        let sheet = movie.direct_preview(vec![0xff, 0xd8, 0xff, 1, 0xff, 0xd9]);
        s.apply_history(session(), vec![hm("user", "same")], vec![rendered(0, &sheet)]);
        s.apply_history(session(), vec![], vec![]);
        ev(&mut s, E::MessageAccepted { session_id: session() });
        s.apply_history(session(), vec![hm("user", "same"), hm("user", "same")],
            vec![rendered(0, &sheet), rendered(1, &sheet)]);
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(s.transcript[0].id), [movie]);
        assert_eq!(s.images_for(s.transcript[1].id), [sheet]);
    }

    #[test]
    fn history_video_echo_retry_uses_only_the_new_attempts_sheet() {
        let session = || "session_exec-live".to_owned();
        let mut s = SessionState { phase: ConnectionPhase::Connected, session_id: Some(session()), ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] });
        let first = SessionImage::from_picker("video/webm;jcode-source=12".into(), clip(1).bytes.to_vec());
        s.apply_intent(LocalIntent::UserSentMessage("watch".into()));
        s.attach_images_to_last_prompt(vec![first.clone()]);
        s.reject_direct_prompt(crate::connection::UPLOAD_STOPPED);
        ev(&mut s, E::TurnDone { session_id: session(), pending_soft_interrupts: None });
        let (text, retry) = s.take_rejected_prompt(s.transcript[0].id).unwrap();
        assert_eq!(retry[0].picker_source, Some(0x12));
        assert!(std::sync::Arc::ptr_eq(&first.bytes, &retry[0].bytes));
        s.apply_intent(LocalIntent::UserSentMessage(text));
        s.attach_images_to_last_prompt(retry.clone());
        let stale = first.direct_preview(vec![0xff, 0xd8, 0xff, 1, 0xff, 0xd9]);
        let current = retry[0].direct_preview(vec![0xff, 0xd8, 0xff, 2, 0xff, 0xd9]);
        ev(&mut s, E::MessageAccepted { session_id: session() });
        s.apply_history(session(), vec![hm("user", "watch"), hm("user", "watch")],
            vec![rendered(0, &stale), rendered(1, &current)]);
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(s.transcript[0].id), [stale]);
        assert_eq!(s.images_for(s.transcript[1].id), [first]);
    }

    #[test]
    fn history_video_echo_direct_sheet_cannot_resolve_an_uncertain_follow_up() {
        let mut s = SessionState { session_id: Some(sid()), is_processing: true, ..Default::default() };
        ev(&mut s, E::HelloOk { version: 1, server: "direct".into(),
            capabilities: vec!["mobile.cloud.v1".into(), "soft_interrupt_ids".into()] });
        s.apply_intent(LocalIntent::UserQueuedInterrupt("same".into()));
        s.bind_queued_interrupt(41);
        let original = clip(1);
        let sheet = original.direct_preview(vec![0xff, 0xd8, 0xff, 1, 0xff, 0xd9]);
        s.attach_images_to_last_prompt(vec![original]);
        let row = s.transcript[0].id;
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        s.apply_history(sid(), vec![hm("user", "same"), hm("user", "same")],
            vec![rendered(0, &photo(1)), rendered(1, &sheet)]);
        ev(&mut s, injected("s", &["ios-41"], None));
        assert!(s.interrupt_unconfirmed(row));
        assert_eq!(s.images_for(row), [clip(1)]);
        ev(&mut s, injected("s", &["ios-41"], Some("user")));
        assert!(!s.interrupt_unconfirmed(row));
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(1)]);
        assert_eq!(s.images_for(s.transcript[1].id), [clip(1)]);
    }

    #[test]
    fn named_files_round_trip_in_synced_and_direct_history_without_repeating_the_prompt() {
        let files = vec![
            SessionImage::file("/private/path/notes.txt", "Café\n".as_bytes().to_vec()),
            SessionImage::file("data.bin", vec![0, 0xff, 42]),
            SessionImage::file("empty", vec![]),
        ];
        let mut text = "Read these".to_string();
        assert!(prepare_attachments(&mut text, &files).unwrap().is_empty());
        assert!(text.contains("notes.txt") && text.contains("Café") && text.contains("AP8q"));
        assert!(!text.contains("private/path"));
        let mut state = SessionState::default();
        state.apply_intent(LocalIntent::UserSentMessage("Read these".into()));
        let mut mixed = files.clone();
        mixed.push(photo(7));
        state.attach_images_to_last_prompt(mixed.clone());
        state.apply_history(sid(), vec![hm("user", &text), hm("assistant", &text)], vec![]);
        assert_eq!(state.transcript.len(), 2);
        assert_eq!(state.transcript[0].text, "Read these");
        assert_eq!(state.transcript[1].text, text, "never interpret assistant content as files");
        assert_eq!(state.images_for(state.transcript[0].id), mixed);
        state.apply_synced_messages(serde_json::from_value(serde_json::json!([
            {"seq":3,"role":"user","text":"legacy","display_text":text},
            {"seq":4,"role":"user","text":text}
        ])).unwrap());
        for row in &state.transcript {
            assert_eq!(row.text, "Read these");
            assert_eq!(state.images_for(row.id), files);
        }
        assert_eq!(state.transcript.len(), 2);
    }

    #[test]
    fn file_budget_is_shared_and_oversize_data_does_not_partially_send() {
        let mut text = "Compare".to_string();
        let full = SessionImage::file("first", vec![0; MAX_FILE_BYTES]);
        let small = SessionImage::file("second", vec![1]);
        assert_ne!(full.id, SessionImage::file("other", vec![0; MAX_FILE_BYTES]).id);
        let items = [full, small];
        assert_eq!(prepare_attachments(&mut text, &items), Err(FILE_TOO_LARGE));
        assert_eq!(text, "Compare");
        assert!(crate::mobile_sync::validate_message_images(&items, false).is_err());
        prepare_attachments(&mut text, &items[..1]).unwrap();
        assert!(text.len() < 100_000);
        let mut restored = Vec::new();
        files::restore(&mut text, &mut restored);
        assert_eq!(restored, items[..1]);
        assert_eq!(text, "Compare");
    }

    #[test]
    fn video_limits_container_headers_and_history_round_trip() {
        let mp4 = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
        for (mime, bytes) in [
            ("video/mp4", mp4.as_slice()),
            ("video/quicktime", b"\0\0\0\x18ftypqt  ".as_slice()),
            ("video/webm", &[0x1a, 0x45, 0xdf, 0xa3]),
        ] {
            let clip = SessionImage::new(mime, bytes.to_vec());
            assert!(clip.is_video());
            assert!(clip.validate_attachment().is_ok());
            assert_eq!(SessionImage::from_wire(mime, &clip.wire().1), Some(clip));
        }
        assert!(SessionImage::from_wire("video/webm", "AQID").is_none());
        assert!(SessionImage::from_wire("video/mp4", "data:video/mp4;base64,AAAA").is_none());
        let mut bytes = mp4.to_vec();
        bytes.resize(MAX_VIDEO_BYTES, 0);
        let mut clip = SessionImage::new("video/mp4", bytes);
        assert!(clip.validate_attachment().is_ok());
        std::sync::Arc::make_mut(&mut clip.bytes).push(0);
        assert_eq!(clip.validate_attachment(), Err(VIDEO_TOO_LARGE));
    }

    fn generated(tag: u8, boundary: Option<usize>) -> jcode_sdk::api::RenderedImage {
        let (media_type, data) = photo(tag).wire();
        serde_json::from_value(serde_json::json!({
            "media_type": media_type, "data": data, "label": "generated",
            "source": {"kind": "tool_result", "tool_name": "image_gen"},
            "anchor": {"kind": "tool_call", "id": "generate-1"},
            "history_message_index": boundary,
        })).unwrap()
    }

    #[test]
    fn generated_images_render_live_on_their_tool_and_deduplicate() {
        let mut s = SessionState::default();
        ev(&mut s, E::ToolStart { session_id: sid(), call_id: "generate-1".into(), name: "image_gen".into() });
        let id = s.transcript[0].id;
        for _ in 0..2 {
            ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![generated(7, None)] });
        }
        assert_eq!(s.images_for(id), [photo(7)]);
        assert_eq!(s.transcript.len(), 1);
    }

    fn read_image(id: &str, tag: u8) -> jcode_sdk::api::RenderedImage {
        let (media_type, data) = photo(tag).wire();
        serde_json::from_value(serde_json::json!({
            "media_type": media_type, "data": data, "label": "example.jpg",
            "source": {"kind": "tool_result", "tool_name": "read"},
            "anchor": {"kind": "tool_call", "id": id},
        })).unwrap()
    }

    fn live_read(s: &mut SessionState, id: &str, tag: u8) {
        ev(s, E::ToolStart { session_id: sid(), call_id: id.into(), name: "read".into() });
        ev(s, E::SidePaneImages { session_id: sid(), images: vec![read_image(id, tag)] });
    }

    fn read_row(id: &str) -> HistoryMessage {
        HistoryMessage {
            tool: Some(jcode_sdk::HistoryTool {
                id: id.into(), name: "read".into(), input: serde_json::json!({"file_path":"example.jpg"}),
            }),
            ..hm("tool", "Image sent to model")
        }
    }

    #[test]
    fn live_read_image_follows_history_card_after_turn_and_replay() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        live_read(&mut s, "r", 7);
        let history = |images| E::History { session_id: sid(), messages: vec![read_row("r")], images };
        ev(&mut s, history(vec![]));
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        assert_eq!(s.transcript.len(), 1);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(7)]);
        for images in [vec![], vec![read_image("r", 7), read_image("r", 7)], vec![]] {
            ev(&mut s, history(images));
            assert_eq!(s.images_for(s.transcript[0].id), [photo(7)]);
            ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![read_image("r", 7)] });
            assert_eq!(s.images_for(s.transcript[0].id), [photo(7)]);
            assert_eq!(s.images.len(), 1);
        }
    }

    #[test]
    fn live_read_images_follow_individual_calls_when_history_splits_a_group() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        live_read(&mut s, "a", 1);
        live_read(&mut s, "b", 2);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(1), photo(2)]);
        ev(&mut s, E::History { session_id: sid(), messages: vec![read_row("a")], images: vec![] });
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(1)]);
        assert_eq!(s.images_for(s.transcript[1].id), [photo(2)]);
        ev(&mut s, E::History { session_id: sid(),
            messages: vec![read_row("a"), hm("assistant", "next"), read_row("b")],
            images: vec![read_image("b", 2)] });
        assert_eq!(s.transcript.len(), 3);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(1)]);
        assert_eq!(s.images_for(s.transcript[2].id), [photo(2)]);
    }

    #[test]
    fn live_read_images_yield_to_valid_history_bytes_and_expire_with_the_call() {
        let mut s = SessionState::default();
        attach_running(&mut s);
        live_read(&mut s, "r", 1);
        ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![read_image("r", 2)] });
        ev(&mut s, E::TurnDone { session_id: sid(), pending_soft_interrupts: None });
        let mut empty = read_image("r", 3);
        empty.data.clear();
        s.apply_history(sid(), vec![read_row("r")], vec![empty]);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(1), photo(2)]);
        s.apply_history(sid(), vec![read_row("r")], vec![read_image("r", 3)]);
        assert_eq!(s.images_for(s.transcript[0].id), [photo(3)]);
        s.apply_history(sid(), vec![read_row("other")], vec![]);
        assert!(s.images.is_empty());
        s.apply_history(sid(), vec![read_row("r")], vec![]);
        assert!(s.images.is_empty());
    }

    #[test]
    fn live_read_images_never_follow_reused_call_ids_to_another_session() {
        for attach_first in [false, true] {
            let mut s = SessionState::default();
            attach_running(&mut s);
            live_read(&mut s, "r", 7);
            if attach_first {
                let session = serde_json::from_value(serde_json::json!({
                    "session_id": "other", "status": "processing"
                })).unwrap();
                ev(&mut s, E::Attached { session });
            }
            ev(&mut s, E::History { session_id: "other".into(), messages: vec![read_row("r")], images: vec![] });
            ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![read_image("r", 7)] });
            assert!(s.images.is_empty());
            assert_eq!(s.transcript.len(), 1);
        }
    }

    #[test]
    fn restored_generated_images_use_wire_boundary_without_visible_tool() {
        let mut s = SessionState::default();
        ev(&mut s, E::History { session_id: sid(),
            messages: vec![hm("user", "draw"), hm("assistant", "done")],
            images: vec![generated(8, Some(1)), generated(9, Some(1))] });
        assert_eq!(s.transcript.len(), 4);
        assert_eq!(s.images_for(s.transcript[1].id), [photo(8)]);
        assert_eq!(s.images_for(s.transcript[2].id), [photo(9)]);
        assert_eq!(s.transcript[3].text, "done");
        assert_eq!(s.transcript[1].role, Role::Assistant);
    }

    #[test]
    fn image_only_live_row_survives_older_history_and_replayed_event() {
        let mut s = SessionState::default();
        s.is_processing = true;
        ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![generated(10, None)] });
        let id = s.transcript[0].id;
        ev(&mut s, E::History { session_id: sid(), messages: vec![hm("user", "draw")], images: vec![] });
        ev(&mut s, E::SidePaneImages { session_id: sid(), images: vec![generated(10, None)] });
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(id), [photo(10)]);
    }

    #[test]
    fn synced_generated_image_bytes_survive_empty_text_and_refresh() {
        let mut s = SessionState::default();
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"user","text":"draw"},
            {"seq":2,"role":"tool","text":"","images":[
                {"media_type":"image/png","data":"AQID"}]}
        ])).unwrap();
        s.apply_synced_messages(messages);
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.transcript[1].role, Role::Assistant);
        assert_eq!(s.images_for(2), [SessionImage::new("image/png", vec![1,2,3])]);
        s.apply_synced_messages(vec![]);
        assert!(s.images.is_empty());
    }

    fn rendered(ordinal: usize, image: &SessionImage) -> jcode_sdk::api::RenderedImage {
        let (media_type, data) = image.wire();
        serde_json::from_value(serde_json::json!({
            "media_type": media_type, "data": data, "label": null,
            "source": {"kind": "user_input"},
            "anchor": {"kind": "user_prompt", "ordinal": ordinal},
        })).unwrap()
    }

    #[test]
    fn cloud_prompt_offset_tracks_the_wire_snapshot_not_image_ordinals() {
        let compact = "Earlier conversation compacted - 80 historical messages hidden from the UI. Scroll to the top to load older history. Hidden user prompts: 12.";
        let partial = "Earlier conversation compacted - 70 older historical messages hidden. Showing 10 of 80 compacted messages. Scroll to the top to load more. Hidden user prompts: 9.";
        let recent = "Earlier remote history - 2 older historical messages hidden. Showing 3 of 5 messages. Scroll to the top to load more. Hidden user prompts: 13.";
        let mut s = SessionState::default();
        for (marker, hidden) in [(recent, 13), (compact, 12), (partial, 9)] {
            let messages = vec![hm("system", marker), hm("user", "DM from fox: ready"),
                hm("jarvis_user", "look"), hm("assistant", "done")];
            s.apply_history(sid(), messages, vec![rendered(0, &photo(8)), generated(4, Some(0))]);
            assert_eq!(s.hidden_user_prompts, Some(hidden));
            assert_eq!(s.transcript[1].text, marker);
            let prompt = s.transcript.iter().find(|entry| entry.role == Role::User).unwrap();
            assert_eq!(s.images_for(prompt.id), [photo(8)]);
        }
        s.apply_history(sid(), vec![hm("user", "from the start")], vec![]);
        assert_eq!(s.hidden_user_prompts, Some(0));
        s.apply_history(sid(), vec![hm("system", compact)], vec![]);
        s.apply_intent(LocalIntent::ClearedConversation);
        assert_eq!(s.hidden_user_prompts, Some(0));
        s.apply_history(sid(), vec![hm("system", compact)], vec![]);
        s.apply_synced_messages(vec![]);
        assert_eq!(s.hidden_user_prompts, Some(0));
    }

    #[test]
    fn cloud_prompt_offset_distinguishes_peek_and_incomplete_attached_history() {
        let mut state = SessionState::default();
        let full = "Earlier conversation compacted - showing all 80 compacted historical messages. Redraw may be slower while this view is open. Hidden user prompts: 0.";
        let remote = "Earlier remote history - 8 older historical messages hidden. Showing 2 of 10 messages. Scroll to the top to load more. Hidden user prompts: 7.";
        for (marker, expected) in [
            (remote, Some(7)),
            (full, Some(0)),
            ("Earlier conversation compacted - old server", None),
            ("Earlier remote history - unknown", None),
        ] {
            let snapshot = || E::History {
                session_id: sid(),
                images: vec![read_image("r", 6), generated(7, Some(3)), rendered(0, &photo(8))],
                messages: vec![
                    hm("system", marker),
                    read_row("r"),
                    hm("user", IMAGE_LABEL),
                    hm("user", "question"),
                ],
            };
            for apply in [SessionState::apply_peek_history, ev] {
                apply(&mut state, snapshot());
                assert_eq!(state.hidden_user_prompts, expected);
                assert_eq!(state.transcript.len(), 4);
                let rows = &state.transcript;
                assert_eq!(rows[1].tool_calls[0].output, "Image sent to model");
                assert_eq!(state.images_for(rows[1].id), [photo(6)]);
                assert_eq!(rows[2].role, Role::Assistant);
                assert_eq!(state.images_for(rows[2].id), [photo(7)]);
                assert_eq!(rows[3].text, "question");
                assert_eq!(state.images_for(rows[3].id), [photo(8)]);
            }
        }
        assert_eq!(
            hidden_user_prompts(&[hm("system", &full.replace("0.", "1."))]),
            None
        );
        let mut tool = hm("system", remote);
        tool.tool = Some(jcode_sdk::HistoryTool {
            id: "id".into(),
            name: "read".into(),
            input: serde_json::Value::Null,
        });
        assert_eq!(hidden_user_prompts(&[tool]), None);
    }

    #[test]
    fn quoted_or_incomplete_image_labels_remain_real_prose() {
        for text in [
            format!("Explain {IMAGE_LABEL}"),
            format!("{IMAGE_LABEL} is a [quote]"),
            format!("{IMAGE_LABEL}\n\nDo not hide this [example]"),
            format!("{TOOL_IMAGE_LABEL_PREFIX}  ]"),
            format!("{TOOL_IMAGE_LABEL_PREFIX}unfinished"),
        ] {
            let rows = serde_json::from_value(serde_json::json!([
                {"seq":1,"role":"user","text":text},
                {"seq":2,"role":"assistant","text":text}
            ])).unwrap();
            let mut cloud = SessionState::default();
            cloud.apply_history(sid(), vec![hm("user", &text), hm("assistant", &text)], vec![]);
            for entries in [synced_transcript_entries(rows), cloud.transcript] {
                assert_eq!(entries.len(), 2);
                assert!(entries[0].is_prompt());
                assert_eq!(entries[0].text, text);
                assert_eq!(entries[1].text, text);
            }
        }
    }

    #[test]
    fn synced_prompt_projection_keeps_media_ordinals_without_exposing_bad_data() {
        let rows: Vec<crate::mobile_sync::SyncedMessage> = serde_json::from_value(serde_json::json!([
            {"seq":200,"role":"user","text":"hello"},
            {"seq":201,"role":"user","text":IMAGE_LABEL},
            {"seq":205,"role":"user","text":"output","tool_results":[{"tool_use_id":"x","content":"test"}]},
            {"seq":208,"role":"user","text":""},
            {"seq":209,"role":"user","text":"","images":[{"media_type":"image/png","data":"not base64!"}]},
            {"seq":213,"role":"user","text":"legacy summary","display_text":"","images":[{"media_type":"video/webm","data":"AAAA"}]},
            {"seq":218,"role":"user","text":"","images":[{"media_type":"image/jpeg","data":"AQID"}]}
        ])).unwrap();
        let prompts: Vec<_> = rows
            .iter()
            .filter(|m| synced_user_prompt(m))
            .map(|m| m.seq)
            .collect();
        assert_eq!(prompts, [200, 209, 213, 218]);
        let mut snapshot = SyncedPages::default().prepend(rows, true);
        snapshot.pages.prompt_count = Some(100);
        let mut state = SessionState::default();
        snapshot.install(&mut state);
        assert_eq!(state.hidden_user_prompts, Some(96));
        assert!(!state.transcript.iter().any(|e| e.id == 201));
        assert_eq!(
            state
                .transcript
                .iter()
                .filter(|e| e.role == Role::User)
                .map(|e| e.id)
                .collect::<Vec<_>>(),
            prompts
        );
        for id in [209, 213] {
            assert!(state.images_for(id).is_empty());
            assert_eq!(
                state.transcript.iter().find(|e| e.id == id).unwrap().text,
                "Attachment unavailable."
            );
        }
        assert_eq!(state.images_for(218).len(), 1);
    }

    #[test]
    fn cloud_prompt_offset_rejects_prose_malformed_and_nonleading_markers() {
        let marker = "Earlier remote history - 8 older historical messages hidden. Showing 2 of 10 messages. Scroll to the top to load more. Hidden user prompts: 7.";
        for role in ["user", "assistant", "tool", "background_task"] {
            assert_eq!(hidden_user_prompts(&[hm(role, marker)]), None);
        }
        assert_eq!(hidden_user_prompts(&[hm("tool", ""), hm("system", marker)]), None);
        for invalid in [
            "Hidden user prompts: 77.".to_owned(),
            "Earlier conversation compacted - hello. Hidden user prompts: 2.".to_owned(),
            marker.replace("of 10", "of 11"), marker.replace("7.", "-7."),
            marker.replace("7.", "18446744073709551615."), marker.replace("7.", "7. extra"),
            marker.replace(" Hidden user prompts: 7.", ""),
        ] {
            assert_eq!(hidden_user_prompts(&[hm("system", &invalid)]), None, "{invalid}");
        }
    }

    #[test]
    fn sent_photos_stay_on_their_prompt_across_history_snapshots() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserSentMessage("look".into()));
        s.attach_images_to_last_prompt(vec![photo(1), photo(2)]);
        let local = s.transcript[0].id;
        assert_eq!(s.images_for(local).len(), 2);
        // A snapshot that has not stored the prompt yet keeps the optimistic row.
        ev(&mut s, E::History { session_id: sid(), messages: vec![hm("user", "earlier")], images: vec![] });
        assert_eq!(s.transcript[1].id, local);
        assert_eq!(s.images_for(local), [photo(1), photo(2)]);
        // A snapshot without image payloads must not lose what was just sent.
        ev(&mut s, E::History { session_id: sid(), messages: vec![hm("user", "earlier"), hm("user", "look")], images: vec![] });
        assert_eq!(s.transcript.len(), 2);
        assert_eq!(s.images_for(s.transcript[1].id), [photo(1), photo(2)]);
        assert_eq!(s.images.len(), 1);
    }

    #[test]
    fn history_photos_attach_by_prompt_ordinal_and_skip_bad_payloads() {
        let mut s = SessionState::default();
        let mut bad = rendered(0, &photo(9));
        bad.data = "not base64!".into();
        ev(&mut s, E::History {
            session_id: sid(),
            messages: vec![hm("user", "first"), hm("assistant", "ok"), hm("user", ""), hm("user", "second")],
            images: vec![bad, rendered(1, &photo(3)), rendered(1, &photo(4))],
        });
        assert!(s.images_for(s.transcript[0].id).is_empty());
        assert_eq!(s.images_for(s.transcript[2].id), [photo(3), photo(4)]);
        s.apply_intent(LocalIntent::ClearedConversation);
        assert!(s.images.is_empty());
    }

    #[test]
    fn cancelled_queued_prompt_drops_its_photos_and_debug_hides_bytes() {
        let mut s = SessionState::default();
        s.apply_intent(LocalIntent::UserQueuedInterrupt("later".into()));
        s.attach_images_to_last_prompt(vec![photo(5)]);
        assert_eq!(s.images.len(), 1);
        s.apply_intent(LocalIntent::CancelledQueuedInterrupts);
        assert!(s.images.is_empty());
        assert_eq!(format!("{:?}", photo(5)), "SessionImage(image/jpeg, 3 bytes)");
        assert_eq!(photo(5).wire(), ("image/jpeg".into(), "/9gF".into()));
    }
}

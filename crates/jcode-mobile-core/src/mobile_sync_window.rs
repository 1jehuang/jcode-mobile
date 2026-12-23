//! Most-recent screen first. A validator covers the actual rows, not an upload
//! timestamp or a sequence count (a streaming assistant can rewrite either).
use super::*;

const MAX_MESSAGES: usize = 64;

/// A preview outside this window, never a synthetic message or a page cursor.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct PriorPrompt {
    pub seq: u64,
    pub text: String,
}

#[derive(Debug)]
pub struct TranscriptWindow {
    pub session: SyncedSession,
    /// `None` means a validated hit. `Some(vec![])` clears the transcript.
    pub messages: Option<Vec<SyncedMessage>>,
    pub older: bool,
    pub revision: Option<String>,
    pub prior_prompt: Option<PriorPrompt>,
    /// Number of human turns through the last prompt in this newest window
    /// (or its exact prior anchor when the window has no human turns).
    pub prompt_count: Option<usize>,
}

// A tally can only label the anchor the uploader counted. Sequence numbers
// and row counts bound the possible prefix, but never supply its value.
fn prompt_count(
    raw: Option<serde_json::Value>,
    session: &SyncedSession,
    rows: &[SyncedMessage],
    prior: Option<&PriorPrompt>,
) -> Option<usize> {
    let count = u32::try_from(raw?.as_u64()?).ok()? as usize;
    let first = rows.first()?.seq;
    let mut visible = 0;
    let mut last = None;
    for row in rows {
        if crate::session::synced_user_prompt(row) {
            visible += 1;
            last = Some(row.seq);
        }
    }
    let anchor = last.or_else(|| prior.map(|p| p.seq))?;
    let hidden = count.checked_sub(visible)? as u64;
    if count == 0
        || first == 0
        || hidden > first
        || count as u64 > anchor + 1
        || (prior.is_some() && hidden == 0)
        || rows.iter().rev().find(|m| m.role == "user").map(|m| m.seq) != last
        || session.message_count.is_some_and(|total| {
            total <= rows.len() as u64
                || total - rows.len() as u64 > first
                || hidden > total - rows.len() as u64
        })
    {
        return None;
    }
    Some(count)
}

fn valid_revision(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `before` is an exclusive wire sequence, never a row count or a displayed ID.
/// The conditional validator is only meaningful for the same tab's latest page.
pub fn transcript_window(
    account: &Account,
    id: &str,
    before: Option<u64>,
    known: Option<&str>,
) -> Result<TranscriptWindow, String> {
    read_window(account, id, before, known, false).map_err(Into::into)
}

/// Like `transcript_window`, preserving failures on every legacy page too.
pub fn read_transcript_window(
    account: &Account,
    id: &str,
    before: Option<u64>,
    known: Option<&str>,
) -> Result<TranscriptWindow, ReadFailure> {
    read_window(account, id, before, known, false).map_err(|e| e.failure)
}

/// Read at most one recent window for an inert parked session. Never walk
/// legacy history just because the user dragged past a tab.
pub fn preview_window(
    account: &Account,
    id: &str,
    known: Option<&str>,
) -> Result<TranscriptWindow, String> {
    read_window(account, id, None, known, true).map_err(Into::into)
}

fn read_window(
    account: &Account,
    id: &str,
    before: Option<u64>,
    known: Option<&str>,
    preview: bool,
) -> Result<TranscriptWindow, SyncError> {
    let path = transcript_path(id)?;
    let mut query = format!("{path}?after_seq=-1&tail=1&prompt_hint=1");
    if let Some(cursor) = before {
        if cursor > (1 << 53) - 1 || known.is_some() {
            return Err("Invalid synced history cursor".into());
        }
        query.push_str(&format!("&before_seq={cursor}"));
    } else if let Some(token) = known {
        if !valid_revision(token) {
            return Err("Invalid synced history revision".into());
        }
        query.push_str("&if_window=");
        query.push_str(token);
    }
    let value = request(account, "transcript", &query, None)?;
    if value.get("revision").is_none() {
        // Older servers ignore tail=1. The response is already page one of
        // their ascending protocol. Never show just its oldest page as current.
        if before.is_some() || value.get("older").is_some() || value.get("unchanged").is_some() {
            return Err("Server did not return a synced history window".into());
        }
        if preview
            && (value["more"].as_bool() != Some(false)
                || value["messages"].as_array().is_none_or(|rows| rows.len() > MAX_MESSAGES))
        {
            return Err("Legacy history needs a full session open".into());
        }
        let full = read_transcript(account, id, &path, Some(value))?;
        return Ok(TranscriptWindow {
            session: full.session,
            messages: Some(full.messages),
            older: false,
            revision: None,
            prior_prompt: None,
            prompt_count: None,
        });
    }
    parse_window(value, id, before, known).map_err(Into::into)
}

pub(super) fn parse_window(
    value: serde_json::Value,
    id: &str,
    before: Option<u64>,
    known: Option<&str>,
) -> Result<TranscriptWindow, String> {
    #[derive(Deserialize)]
    struct WindowResponse {
        session: SyncedSession,
        messages: Vec<SyncedMessage>,
        more: bool,
        older: bool,
        revision: String,
        unchanged: bool,
        prior_prompt: Option<serde_json::Value>,
        prompt_count: Option<serde_json::Value>,
    }
    let page: WindowResponse = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if page.session.session_id != id || !page.session.can_transfer() {
        return Err("Computer sync returned a different session or source".into());
    }
    if page.more || !valid_revision(&page.revision) || page.messages.len() > MAX_MESSAGES {
        return Err("Invalid synced history window".into());
    }
    if page.unchanged {
        if known != Some(page.revision.as_str()) || !page.messages.is_empty() {
            return Err("Unconfirmed synced history revision".into());
        }
    } else if (page.older && page.messages.is_empty())
        || page.messages.windows(2).any(|w| w[0].seq >= w[1].seq)
        || page
            .messages
            .last()
            .is_some_and(|m| m.seq >= before.unwrap_or(1 << 53))
    {
        return Err("Synced history cursor did not advance".into());
    }
    let prior_prompt = page
        .prior_prompt
        .and_then(|hint| serde_json::from_value::<PriorPrompt>(hint).ok())
        .filter(|p| {
            page.older
                && page.messages.first().is_some_and(|first| p.seq < first.seq)
                && p.text.chars().take(1025).count() <= 1024
                && !crate::session::tool_image_label(&p.text)
                && crate::session::user_prompt_text(&p.text).is_some_and(|s| !s.trim().is_empty())
        });
    let prompt_count = if before.is_none() && page.older && !page.unchanged {
        prompt_count(
            page.prompt_count,
            &page.session,
            &page.messages,
            prior_prompt.as_ref(),
        )
    } else {
        None
    };
    Ok(TranscriptWindow {
        session: page.session,
        messages: (!page.unchanged).then_some(page.messages),
        older: page.older,
        revision: Some(page.revision),
        prior_prompt,
        prompt_count,
    })
}

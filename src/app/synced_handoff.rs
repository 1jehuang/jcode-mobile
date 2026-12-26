//! A projected turn can span more than one relay window. Only publish the
//! prefix once we have the real prompt and every intervening wire row.
use super::*;
use jcode_mobile_core::{jcode_sdk::transcript, session::synced_user_prompt};
use mobile_sync::{SyncedMessage, TranscriptWindow};

const MAX_PAGES: usize = 16;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(8);

pub(super) fn complete_window(
    account: &jcode_mobile_core::Account,
    id: &str,
    window: TranscriptWindow,
) -> Result<TranscriptWindow, ReadFailure> {
    complete(id, window, |before| {
        mobile_sync::read_transcript_window(account, id, Some(before), None)
    })
}

fn idle(row: &SyncedSession) -> bool {
    row.native_serverless() && row.live && !row.busy && row.pending_delivery == Some(false)
}

// Like synced_reply_at_ms, but a saved reply need not carry a timestamp.
fn answered(rows: &[SyncedMessage]) -> bool {
    for row in rows.iter().rev() {
        let text = row.display_text.as_deref().unwrap_or(&row.content);
        match transcript::history_role(&row.role, text) {
            "assistant" => {
                return row.tool_calls.is_empty()
                    && row.tool_results.is_empty()
                    && !text.trim().is_empty();
            }
            "tool" | "user" | "jarvis_user" => return false,
            _ => continue,
        }
    }
    false
}

// Sequence numbers are sparse. Continuity comes from reading every page
// with the preceding page's first wire sequence as the exclusive cursor.
fn ordered(rows: &[SyncedMessage]) -> bool {
    !rows.is_empty() && rows.windows(2).all(|pair| pair[0].seq < pair[1].seq)
}

// Charge all additional row payloads, including inline media and tool JSON.
fn fits(rows: &[SyncedMessage], remaining: &mut usize) -> bool {
    for row in rows {
        let bytes = row.content.len()
            + row.role.len()
            + row.created_at.as_ref().map_or(0, String::len)
            + row.display_text.as_ref().map_or(0, String::len)
            + row
                .images
                .iter()
                .map(|i| i.media_type.len() + i.data.len())
                .sum::<usize>()
            + row
                .tool_results
                .iter()
                .map(|r| r.tool_use_id.len() + r.content.len())
                .sum::<usize>()
            + row
                .tool_calls
                .iter()
                .map(|c| c.id.len() + c.name.len() + c.input.to_string().len())
                .sum::<usize>();
        let Some(left) = remaining.checked_sub(bytes) else {
            return false;
        };
        *remaining = left;
    }
    true
}

fn complete(
    id: &str,
    mut newest: TranscriptWindow,
    mut read: impl FnMut(u64) -> Result<TranscriptWindow, ReadFailure>,
) -> Result<TranscriptWindow, ReadFailure> {
    let row = &newest.session;
    let Some(tail) = newest.messages.as_deref() else {
        return Ok(newest);
    };
    if !newest.older
        || !idle(row)
        || row.session_id != id
        || !answered(tail)
        || tail.iter().any(synced_user_prompt)
        || !ordered(tail)
    {
        return Ok(newest);
    }

    let started = Instant::now();
    let mut remaining = MAX_BYTES;
    let mut before = tail[0].seq;
    let mut pages: Vec<Vec<SyncedMessage>> = Vec::new();
    // Each synchronous GET has its own transport timeout. Don't start another
    // GET or install an answer after the lookback deadline.
    for _ in 0..MAX_PAGES {
        if before == 0 || started.elapsed() >= MAX_TIME {
            break;
        }
        let page = read(before)?;
        let earlier = &page.session;
        if !idle(earlier)
            || earlier.session_id != id
            || earlier.host != row.host
            || earlier.updated_at_ms != row.updated_at_ms
            || earlier.message_count != row.message_count
            || earlier.transcript_bytes != row.transcript_bytes
        {
            return Err(ReadFailure::Invalid);
        }
        let mut rows = page.messages.ok_or(ReadFailure::Invalid)?;
        if !ordered(&rows) || rows.last().unwrap().seq >= before {
            return Err(ReadFailure::Invalid);
        }
        if !fits(&rows, &mut remaining) || started.elapsed() >= MAX_TIME {
            break;
        }
        if let Some(index) = rows.iter().rposition(synced_user_prompt) {
            let prompt = &rows[index];
            let text = prompt.display_text.as_deref().unwrap_or(&prompt.content);
            if let Some(hint) = &newest.prior_prompt {
                // A text-only preview can predate an attachment-only turn.
                // Never adopt that preview's count or prose for the attachment.
                if text.trim().is_empty() && hint.seq < prompt.seq {
                    newest.prompt_count = None;
                } else if !history::matches_hint(hint, prompt.seq, text) {
                    return Err(ReadFailure::Invalid);
                }
            }
            rows.drain(..index);
            newest.older = page.older || index != 0;
            newest.prior_prompt = if index == 0 { page.prior_prompt } else { None };
            rows.extend(pages.into_iter().rev().flatten());
            rows.extend(newest.messages.take().unwrap());
            newest.messages = Some(rows);
            break;
        }
        if !page.older {
            break;
        }
        before = rows[0].seq;
        pages.push(rows);
    }
    Ok(newest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "session_handoff";

    fn page(start: u64, end: u64) -> TranscriptWindow {
        TranscriptWindow {
            session: serde_json::from_value(json!({
                "session_id": ID, "source":"local", "host":"desktop", "live":true,
                "runtime":"serverless", "pending_delivery":false, "updated_at_ms":42,
                "message_count":131
            }))
            .unwrap(),
            messages: Some(
                (start..end)
                    .map(|seq| {
                        serde_json::from_value(json!({
                            "seq":seq, "role":"tool", "text":"result"
                        }))
                        .unwrap()
                    })
                    .collect(),
            ),
            older: start > 0,
            revision: Some("earlier".into()),
            prior_prompt: None,
            prompt_count: None,
        }
    }

    fn tail() -> TranscriptWindow {
        let mut window = page(67, 131);
        window.messages.as_mut().unwrap()[63].role = "assistant".into();
        window.session.title = Some("new title".into());
        window.revision = Some("latest".into());
        window.prior_prompt = Some(mobile_sync::PriorPrompt {
            seq: 2,
            text: "preview".repeat(200)[..1024].into(),
        });
        window.prompt_count = Some(2);
        window
    }

    #[test]
    fn reads_exclusive_pages_through_latest_real_prompt_only() {
        let mut cursors = vec![];
        let window = complete(ID, tail(), |before| {
            cursors.push(before);
            if before == 67 {
                return Ok(page(3, 67));
            }
            let mut first = page(0, 3);
            let rows = first.messages.as_mut().unwrap();
            rows[0].role = "user".into();
            rows[2].role = "user".into();
            rows[2].content = "preview".repeat(200);
            Ok(first)
        })
        .unwrap();
        assert_eq!(cursors, [67, 3]);
        let rows = window.messages.unwrap();
        assert!(rows.iter().map(|r| r.seq).eq(2..131));
        assert_eq!(rows[0].content, "preview".repeat(200));
        assert!(window.older && window.prior_prompt.is_none());
        assert_eq!(window.revision.as_deref(), Some("latest"));
        assert_eq!(window.session.title.as_deref(), Some("new title"));
        assert_eq!(window.prompt_count, Some(2));
    }

    #[test]
    fn sparse_rows_require_the_real_hinted_prompt() {
        let read = |before| {
            assert_eq!(before, 67);
            let mut older = page(2, 4);
            let rows = older.messages.as_mut().unwrap();
            rows[0].role = "user".into();
            rows[0].content = "preview".repeat(200);
            rows[1].seq = 55;
            Ok(older)
        };
        let mut newest = tail();
        newest.messages.as_mut().unwrap()[63].seq = 190;
        let window = complete(ID, newest, read).unwrap();
        assert!(
            window
                .messages
                .unwrap()
                .iter()
                .take(3)
                .map(|r| r.seq)
                .eq([2, 55, 67])
        );
        for seq in [2, 3] {
            let mut newest = tail();
            let hint = newest.prior_prompt.as_mut().unwrap();
            hint.seq = seq;
            if seq == 2 {
                hint.text.push('!');
            }
            assert!(matches!(
                complete(ID, newest, read),
                Err(ReadFailure::Invalid)
            ));
        }
    }

    #[test]
    fn attachment_does_not_inherit_older_text_hint() {
        let window = complete(ID, tail(), |_| {
            let mut older = page(3, 4);
            let prompt = &mut older.messages.as_mut().unwrap()[0];
            prompt.role = "user".into();
            prompt.content.clear();
            prompt.images.push(mobile_sync::SyncedImage {
                media_type: "image/png".into(),
                data: "AA==".into(),
            });
            Ok(older)
        })
        .unwrap();
        assert!(window.messages.unwrap()[0].content.is_empty());
        assert_eq!(window.prompt_count, None);
    }

    #[test]
    fn no_fetch_without_eligible_answer() {
        let changes: &[fn(&mut TranscriptWindow)] = &[
            |w: &mut TranscriptWindow| w.older = false,
            |w| w.session.live = false,
            |w| w.session.busy = true,
            |w| w.session.pending_delivery = None,
            |w| w.session.runtime = None,
            |w| w.messages = None,
            |w| w.messages.as_mut().unwrap()[0].role = "user".into(),
            |w| w.messages.as_mut().unwrap()[63].display_text = Some(String::new()),
        ];
        for change in changes {
            let mut w = tail();
            change(&mut w);
            complete(ID, w, |_| panic!("unexpected lookback")).unwrap();
        }
    }

    #[test]
    fn rejects_owner_drift_and_broken_chains_after_a_good_page() {
        let changes: &[fn(&mut TranscriptWindow)] = &[
            |w| w.session.host = None,
            |w| w.session.live = false,
            |w| w.session.busy = true,
            |w| w.session.pending_delivery = Some(true),
            |w| w.session.runtime = None,
            |w| w.session.session_id.push('x'),
            |w| w.session.updated_at_ms = Some(43),
            |w| w.session.message_count = Some(132),
            |w| w.messages = None,
            |w| w.messages = Some(vec![]),
            |w| w.messages.as_mut().unwrap().swap(0, 1),
            |w| w.messages.as_mut().unwrap()[2].seq = 3,
            |w| w.messages.as_mut().unwrap()[2].seq = 1,
        ];
        for change in changes {
            let mut newest = tail();
            newest.prior_prompt = None;
            newest.prompt_count = None;
            let result = complete(ID, newest, |before| {
                if before == 67 {
                    return Ok(page(3, 67));
                }
                let mut w = page(0, 3);
                w.messages.as_mut().unwrap()[0].role = "user".into();
                change(&mut w);
                Ok(w)
            });
            assert!(matches!(result, Err(ReadFailure::Invalid)));
        }
    }

    #[test]
    fn incomplete_or_over_budget_never_splices_partial_history() {
        for limit in [2, MAX_PAGES] {
            let mut calls = 0;
            let w = complete(ID, tail(), |before| {
                calls += 1;
                let mut older = page(before - 1, before);
                if limit == 2 {
                    older.older = calls < limit;
                }
                Ok(older)
            })
            .unwrap();
            assert_eq!(calls, limit);
            assert_eq!(w.messages.unwrap()[0].seq, 67);
            assert_eq!(w.prior_prompt.unwrap().seq, 2);
        }
        let w = complete(ID, tail(), |before| {
            let mut older = page(before - 1, before);
            let prompt = &mut older.messages.as_mut().unwrap()[0];
            prompt.role = "user".into();
            prompt.content = "x".repeat(MAX_BYTES);
            Ok(older)
        })
        .unwrap();
        assert_eq!(w.messages.unwrap().len(), 64);
        assert!(matches!(
            complete(ID, tail(), |_| Err(ReadFailure::Timeout)),
            Err(ReadFailure::Timeout)
        ));
    }
}

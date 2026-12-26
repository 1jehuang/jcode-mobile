//! Only completed top-level tool calls are previews. The phone advertises
//! support after checking its native sandbox, never from a client name.
use crate::{ToolCall, ToolStatus};
pub use jcode_sdk::api::inline_html::{Document, MAX_BYTES, NAME, RECEIPT};
use std::sync::atomic::{AtomicBool, Ordering};

static AVAILABLE: AtomicBool = AtomicBool::new(false);

/// Set by the app before starting any connections. The SDK, command-line
/// utilities and builds without the native renderer stay opted out.
pub fn set_available(available: bool) {
    AVAILABLE.store(available, Ordering::Release);
}

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Acquire)
}

impl ToolCall {
    /// Do not interpret arbitrary assistant prose, ordinary tool output, an
    /// incremental JSON prefix or a failed tool result as a document.
    pub fn inline_document(&self) -> Option<Document> {
        if self.name != NAME
            || self.id.trim().is_empty()
            || self.status != ToolStatus::Succeeded
            || self.output.trim() != RECEIPT
        {
            return None;
        }
        Document::parse(&self.input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApiEvent as E, ConnectionOutput, SessionState};
    use serde_json::json;

    fn doc() -> serde_json::Value {
        json!({"title":"XPS", "html":"<button>Toggle</button>"})
    }
    fn cards(s: &SessionState) -> Vec<Document> {
        s.transcript
            .iter()
            .flat_map(|row| &row.tool_calls)
            .filter_map(ToolCall::inline_document)
            .collect()
    }
    fn send(s: &mut SessionState, event: E) {
        s.apply(ConnectionOutput::Event(event));
    }
    fn done(id: &str) -> E {
        E::ToolDone {
            session_id: "s".into(),
            call_id: id.into(),
            name: NAME.into(),
            output: RECEIPT.into(),
            error: None,
        }
    }

    #[test]
    fn live_preview_waits_for_its_own_success_and_survives_replay() {
        let mut s = SessionState::default();
        s.session_id = Some("s".into());
        send(
            &mut s,
            E::ToolStart {
                session_id: "s".into(),
                call_id: "card".into(),
                name: NAME.into(),
            },
        );
        send(
            &mut s,
            E::ToolInputDelta {
                session_id: "s".into(),
                call_id: "card".into(),
                delta: doc().to_string(),
            },
        );
        send(&mut s, done("other"));
        assert!(cards(&s).is_empty());
        send(&mut s, done("card"));
        let live = cards(&s);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].html, "<button>Toggle</button>");
        send(
            &mut s,
            E::History {
                session_id: "s".into(),
                images: vec![],
                messages: vec![jcode_sdk::HistoryMessage {
                    role: "tool".into(),
                    content: RECEIPT.into(),
                    response_stats: None,
                    tool: Some(jcode_sdk::HistoryTool {
                        id: "card".into(),
                        name: NAME.into(),
                        input: doc(),
                    }),
                }],
            },
        );
        assert_eq!(cards(&s), live);
    }

    #[test]
    fn failed_partial_mismatched_or_late_documents_stay_inert() {
        for (name, id, input, output, status) in [
            (NAME, "", doc(), RECEIPT, ToolStatus::Succeeded),
            (
                NAME,
                "c",
                doc(),
                RECEIPT,
                ToolStatus::Failed("failed".into()),
            ),
            (NAME, "c", doc(), RECEIPT, ToolStatus::Running),
            (NAME, "c", doc(), "cancelled", ToolStatus::Succeeded),
            ("bash", "c", doc(), RECEIPT, ToolStatus::Succeeded),
            (
                NAME,
                "c",
                json!({"html":"body"}),
                RECEIPT,
                ToolStatus::Succeeded,
            ),
            (
                NAME,
                "c",
                json!({"title":"T", "html":"λ".repeat(MAX_BYTES/2+1)}),
                RECEIPT,
                ToolStatus::Succeeded,
            ),
        ] {
            let call = ToolCall {
                id: id.into(),
                name: name.into(),
                preview_intent: None,
                input: input.to_string(),
                output: output.into(),
                status,
            };
            assert!(call.inline_document().is_none());
        }
        let mut s = SessionState::default();
        s.session_id = Some("s".into());
        send(&mut s, done("late"));
        send(
            &mut s,
            E::ToolCall {
                session_id: "s".into(),
                call_id: "late".into(),
                name: NAME.into(),
                input: doc(),
            },
        );
        for (id, name, sid) in [("mismatch", "read", "s"), ("foreign", NAME, "other")] {
            send(
                &mut s,
                E::ToolCall {
                    session_id: "s".into(),
                    call_id: id.into(),
                    name: NAME.into(),
                    input: doc(),
                },
            );
            send(
                &mut s,
                E::ToolDone {
                    session_id: sid.into(),
                    call_id: id.into(),
                    name: name.into(),
                    output: RECEIPT.into(),
                    error: None,
                },
            );
        }
        assert!(cards(&s).is_empty());
    }

    #[test]
    fn synced_rewrites_pair_only_structured_successful_results() {
        let mut s = SessionState::default();
        let snapshot = |error: bool, role: &str| {
            serde_json::from_value(json!([
            {"seq":1,"role":role,"text":"go","display_text":"","tool_calls":[{"id":"a","name":NAME,"input":doc()}]},
            {"seq":2,"role":"assistant","text":"the assistant cannot render from text"},
            {"seq":3,"role":"tool","text":RECEIPT,"tool_results":[{"tool_use_id":"a","content":RECEIPT,"is_error":error}]}
        ])).unwrap()
        };
        s.apply_synced_messages(snapshot(true, "assistant"));
        assert!(cards(&s).is_empty());
        s.apply_synced_messages(snapshot(false, "assistant"));
        assert_eq!(cards(&s).len(), 1);
        s.apply_synced_messages(snapshot(false, "user"));
        assert!(cards(&s).is_empty());
    }
}

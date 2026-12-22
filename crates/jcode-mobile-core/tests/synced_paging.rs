//! Repeated exchanges must survive pagination even when a page starts with a result.
use jcode_mobile_core::{
    Role, SessionImage, SessionState, ToolStatus, mobile_sync::SyncedMessage, session::SyncedPages,
};
use serde_json::json;

fn repeated_exchanges() -> Vec<SyncedMessage> {
    // Gaps are legal. The second result uses a provider's user envelope, not
    // a third prompt. Both calls and both answers otherwise look the same.
    serde_json::from_value(json!([
        {"seq":0, "role":"user", "text":"check"},
        {"seq":2, "role":"assistant", "text":"", "tool_calls":[{"id":"a", "name":"read"}]},
        {"seq":3, "role":"tool", "text":"",
         "tool_results":[{"tool_use_id":"a", "content":"missing", "is_error":true}]},
        {"seq":5, "role":"assistant", "text":"done"},
        {"seq":9, "role":"user", "text":"check"},
        {"seq":12, "role":"assistant", "text":"", "tool_calls":[{"id":"b", "name":"read"}]},
        {"seq":13, "role":"user", "text":"",
         "tool_results":[{"tool_use_id":"b", "content":"found"}],
         "images":[{"media_type":"image/png", "data":"AQID"}]},
        {"seq":20, "role":"assistant", "text":"done"}
    ]))
    .unwrap()
}

// Establish the expected full transcript independently of the paged reader.
fn check_full_read(full: &SessionState) {
    let entries = &full.transcript;
    assert_eq!(
        entries
            .iter()
            .map(|e| (e.id, e.role, e.text.as_str(), e.tool_calls.len()))
            .collect::<Vec<_>>(),
        [
            (0, Role::User, "check", 0),
            (2, Role::Assistant, "", 1),
            (5, Role::Assistant, "done", 0),
            (9, Role::User, "check", 0),
            (12, Role::Assistant, "", 1),
            (20, Role::Assistant, "done", 0),
        ]
    );
    for (index, id, output, status) in [
        (1, "a", "missing", ToolStatus::Failed("missing".into())),
        (4, "b", "found", ToolStatus::Succeeded),
    ] {
        let call = &entries[index].tool_calls[0];
        assert_eq!(call.id, id);
        assert_eq!(call.name, "read");
        assert_eq!(call.output, output);
        assert_eq!(call.status, status);
    }
}

#[test]
fn repeated_exchanges_keep_their_own_results_across_page_boundaries() {
    let rows = repeated_exchanges();
    // After each load, compare with the same suffix read in a single request.
    let tails: Vec<_> = (0..rows.len())
        .map(|start| {
            let mut state = SessionState::default();
            state.apply_synced_messages(rows[start..].to_vec());
            state
        })
        .collect();
    let full = &tails[0];
    check_full_read(full);

    // A result on its own temporarily owns the photo. Loading its call moves
    // the photo to the card, never to the other identical exchange.
    let photo = [SessionImage::new("image/png", vec![1, 2, 3])];
    assert_eq!(tails[6].images_for(13), photo);
    assert_eq!(full.images_for(12), photo);
    assert_eq!(full.images.len(), 1);

    // Each set bit starts a page. Load newest first, reusing the same session
    // and taking a prompt count (if supplied) only from the newest page.
    for total in [Some(2), None] {
        for cuts in 0..(1usize << (rows.len() - 1)) {
            let mut state = SessionState::default();
            let mut pages = SyncedPages::default();
            let mut end = rows.len();
            for start in (0..rows.len()).rev() {
                if start > 0 && cuts & (1 << (start - 1)) == 0 {
                    continue;
                }
                let mut snapshot = pages.prepend(rows[start..end].to_vec(), start > 0);
                if end == rows.len() {
                    snapshot.pages.prompt_count = total;
                }
                pages = snapshot.install(&mut state);
                let seq = rows[start].seq;
                let context = format!("cuts={cuts:07b}, total={total:?}, first={seq}");
                assert_eq!(pages.first_seq(), (start > 0).then_some(seq), "{context}");
                assert_eq!(pages.last_seq(), Some(20), "{context}");
                let hidden = match (seq, total) {
                    (0, _) => Some(0),
                    (_, None) => None,
                    (1..=9, _) => Some(1),
                    _ => Some(2),
                };
                assert_eq!(state.hidden_user_prompts, hidden, "{context}");
                assert_eq!(state.transcript, tails[start].transcript, "{context}");
                assert_eq!(state.images, tails[start].images, "{context}");
                end = start;
            }
        }
    }
}

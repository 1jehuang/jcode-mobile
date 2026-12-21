use super::*;
use crate::{LocalIntent, SessionImage, SessionState};
use jcode_sdk::api::ErrorCode;

// Wire fixtures from the gateway, deliberately independent of the mobile copy.
const VIDEO: &str = "turn execution or persistence failed: The selected model or route (claude-sonnet-4-6) does not accept video. Choose GPT-6.3 Astra or a video-capable Gemini or OpenRouter model, or remove the attachment.";
const WORKER: &str = "turn execution or persistence failed: Hosted video requires a compatible submitting worker. Upgrade your Jcode client and reconnect.";
pub(super) const REFRESH: &str = "turn execution or persistence failed: Jcode could not refresh the selected serverless login. Check /login or choose another account with /model.";

#[test]
fn direct_loopback_rejections_survive_turn_done_on_the_same_connection() {
    let clip = SessionImage::new("video/quicktime", b"\0\0\0\x18ftypqt  ".to_vec());
    let wire = clip.wire();
    let (port, server) = fixture(move |s| {
        s.resume();
        for (text, status, body) in [
            ("watch", "502 Bad Gateway", VIDEO),
            ("hello", "409 Conflict", REFRESH),
            ("still here?", "409 Conflict", REFRESH),
        ] {
            let mut post = s.expect("/v1/mobile/turn");
            assert_eq!(post.body["content"], text);
            if text == "watch" {
                assert_eq!(post.body["images"], json!([wire]));
            } else {
                assert!(post.body["images"].as_array().is_none_or(Vec::is_empty));
            }
            post.stream();
            post.end(status, body.into());
        }
    });
    let (conn, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let mut state = SessionState::default();
    while state.transcript.is_empty()
        || state.session_list.is_empty()
        || state.available_models.is_empty()
    {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    for (text, message) in [
        ("watch", VIDEO_UNSUPPORTED),
        ("hello", LOGIN_REFRESH_FAILED),
        ("still here?", LOGIN_REFRESH_FAILED),
    ] {
        state.apply_intent(LocalIntent::UserSentMessage(text.into()));
        assert!(state.error_banner.is_none());
        if text == "watch" {
            state.attach_images_to_last_prompt(vec![clip.clone()]);
            conn.send(|id| Request::MessageWithImages {
                id,
                content: text.into(),
                images: vec![clip.clone()],
            });
        } else {
            conn.send(|id| Request::Message {
                id,
                content: text.into(),
            });
        }
        let mut reduce = || {
            let ConnectionOutput::Event(event) = rx.recv_timeout(WAIT).unwrap() else {
                panic!("unexpected connection output during rejection");
            };
            state.apply(ConnectionOutput::Event(event.clone()));
            event
        };
        assert!(matches!(reduce(), E::MessageAccepted { session_id } if session_id == SID));
        assert_eq!(
            reduce(),
            E::Error {
                code: ErrorCode::InvalidRequest,
                message: message.into()
            }
        );
        assert!(matches!(reduce(), E::TurnDone { session_id, .. } if session_id == SID));
        assert!(!state.is_processing);
        assert_eq!(state.error_banner.as_deref(), Some(message));
        let row = state.transcript.last().unwrap();
        assert!(!row.is_prompt());
        assert_eq!(state.rejection(row.id), Some(message));
    }
    state.apply_intent(LocalIntent::DismissError);
    state.apply(ConnectionOutput::Event(
        serde_json::from_value(history(SID, "initial")).unwrap(),
    ));
    let rejected: Vec<_> = state
        .transcript
        .iter()
        .filter(|e| state.rejection(e.id).is_some())
        .map(|e| e.id)
        .collect();
    assert_eq!(rejected.len(), 3);
    assert_eq!(
        state.take_rejected_prompt(rejected[1]),
        Some(("hello".into(), vec![]))
    );
    assert_eq!(
        state.take_rejected_prompt(rejected[0]),
        Some(("watch".into(), vec![clip]))
    );
    assert_eq!(state.take_rejected_prompt(rejected[0]), None);
    assert_eq!(
        state.take_rejected_prompt(rejected[2]),
        Some(("still here?".into(), vec![]))
    );
    assert!(state.images.is_empty() && state.transcript.len() == 1);
    conn.stop();
    server.join().unwrap();
}

pub(super) fn plain(post: &mut Http, status: &str, body: &str, length: usize) {
    write!(
        post.socket,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    )
    .unwrap();
}

#[test]
fn direct_loopback_rejections_plain_http_are_terminal_without_a_result_lookup() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let private_model = VIDEO.replace("claude-sonnet-4-6", PRIVATE);
        for (status, body) in [
            ("409 Conflict", REFRESH),
            ("502 Bad Gateway", private_model.as_str()),
            ("502 Bad Gateway", WORKER),
        ] {
            let mut post = s.expect("/v1/mobile/turn");
            plain(&mut post, status, body, body.len());
        }
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for message in [LOGIN_REFRESH_FAILED, VIDEO_UNSUPPORTED, VIDEO_UNSUPPORTED] {
        client.send_message(SID, "go", vec![], None).unwrap();
        assert_eq!(
            next(&events),
            E::Error {
                code: ErrorCode::InvalidRequest,
                message: message.into()
            }
        );
        done(&events);
    }
    server.join().unwrap();
}

#[test]
fn direct_loopback_rejections_do_not_promote_embedded_or_mismatched_errors() {
    let cases = [
        ("409 Conflict", VIDEO.to_owned()),
        ("409 Conflict", format!("{REFRESH} {PRIVATE}")),
        ("502 Bad Gateway", REFRESH.to_owned()),
        (
            "502 Bad Gateway",
            VIDEO.replace("The selected", "hosted turn not replayable: The selected"),
        ),
        ("502 Bad Gateway", VIDEO.replace("claude-sonnet-4-6", "")),
        (
            "502 Bad Gateway",
            VIDEO.replace("claude-sonnet-4-6", &"x".repeat(2048)),
        ),
    ];
    let count = cases.len();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        for (status, body) in cases {
            let mut post = s.expect("/v1/mobile/turn");
            post.stream();
            post.end(status, body);
        }
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for _ in 0..count {
        client.send_message(SID, "go", vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        assert!(
            matches!(next(&events), E::Error { code: ErrorCode::Internal, message }
            if message.ends_with("Check the transcript before resending.") && !message.contains(PRIVATE))
        );
        done(&events);
    }
    server.join().unwrap();
}

#[test]
fn direct_loopback_rejections_incomplete_or_oversized_502_only_look_up_the_same_result() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        let tid = post.headers["x-jcode-turn-id"].clone();
        // Even an exact known reason is not a terminal response if truncated.
        plain(&mut post, "502 Bad Gateway", VIDEO, VIDEO.len() + 1);
        drop(post);
        s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/result"))
            .ok(json!({"session_id":SID, "turn_id":tid,"response":"recovered"}));
        // Keep the socket open. The reader must reject the oversized body, not
        // treat its prefix as definitive or await the remaining megabyte.
        let mut post = s.expect("/v1/mobile/turn");
        plain(&mut post, "502 Bad Gateway", VIDEO, 1024 * 1024);
        let tid = &post.headers["x-jcode-turn-id"];
        s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/result"))
            .respond(404, json!({"error":PRIVATE}));
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "truncated", vec![], None).unwrap();
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "recovered"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    client.send_message(SID, "oversized", vec![], None).unwrap();
    assert!(matches!(next(&events), E::Error { message, .. }
        if message == "Cloud turn outcome unknown. Check the transcript before resending."));
    done(&events);
    server.join().unwrap();
}

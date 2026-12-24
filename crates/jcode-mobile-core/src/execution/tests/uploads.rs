//! Hold the first upload before the gateway has created its follow-up inbox.
//! Only the platform decoder is synthetic; these tests use the full TCP path.
use super::*;
use crate::{LocalIntent, SessionImage, SessionState, connection::VIDEO_PREVIEW_FAILED};
use std::sync::mpsc;

fn clip(n: u8) -> SessionImage {
    let mut data = b"\0\0\0\x18ftypqt  ".to_vec();
    data.push(n);
    SessionImage::new("video/quicktime", data)
}

fn sample(video: &SessionImage) -> Option<Vec<u8>> {
    assert_eq!(video.media_type, "video/quicktime");
    match *video.bytes.last()? {
        0 => None,
        1 => Some(video.bytes.as_ref().clone()), // bad decoder returning raw bytes
        n => Some(vec![0xff, 0xd8, 0xff, n, 0xff, 0xd9]),
    }
}

fn jpeg(n: u8) -> (String, String) {
    SessionImage::new("image/jpeg", sample(&clip(n)).unwrap()).wire()
}

fn ready(port: u16) -> (Connection, mpsc::Receiver<ConnectionOutput>, SessionState) {
    with_decoder(port, sample)
}

fn with_decoder(
    port: u16,
    decoder: crate::connection::VideoSheet,
) -> (Connection, mpsc::Receiver<ConnectionOutput>, SessionState) {
    let mut cfg = config(port);
    cfg.direct_video_sheet = Some(decoder);
    let (conn, rx) = Connection::start_with_channel(cfg, Some(SID.into()));
    let mut state = SessionState::default();
    while state.transcript.is_empty()
        || state.session_list.is_empty()
        || state.available_models.is_empty()
    {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    (conn, rx, state)
}

fn queue(conn: &Connection, state: &mut SessionState, n: u8) -> u64 {
    let media = vec![clip(n)];
    state.apply_intent(LocalIntent::UserQueuedInterrupt("again".into()));
    state.attach_images_to_last_prompt(media.clone());
    let id = conn.send(|id| Request::SoftInterruptWithImages {
        id,
        content: "again".into(),
        images: media,
        urgent: false,
    });
    state.bind_queued_interrupt(id);
    state.transcript.last().unwrap().id
}

#[test]
fn direct_loopback_history_restores_only_the_uploaded_sheet() {
    // A six-second VP9 test pattern (numbered seconds, 24 fps) and the JPEG
    // Android VideoSheet produced for it. Replay the native boundary, not a
    // platform codec, so the transport test also runs on a headless host.
    const MOVIE: &[u8] = include_bytes!("../../../tests/fixtures/stages.webm");
    const SHEET: &[u8] = include_bytes!("../../../tests/fixtures/stages-android.jpg");
    let movie = SessionImage::from_picker(
        "video/webm;jcode-source=6d70babe601c3a88".into(),
        MOVIE.to_vec(),
    );
    let photo = SessionImage::new("image/jpeg", SHEET.to_vec());
    let replacement = SessionImage::new("image/jpeg", sample(&clip(4)).unwrap());
    let uploaded = photo.wire();
    let changed = replacement.wire();
    let (port, server) = fixture(move |s| {
        s.resume();
        // The first send is a standalone JPEG with the second send's sheet bytes.
        for _ in 0..2 {
            let mut post = s.expect("/v1/mobile/turn");
            assert_eq!(post.body["images"], json!([uploaded]));
            post.stream();
            post.end(
                "200 OK",
                json!({"session_id":SID,"response":"seen"}).to_string(),
            );
        }
        let image = |ordinal: usize, data: &str| {
            json!({
                "media_type":"image/jpeg", "data":data, "source":{"kind":"user_input"},
                "anchor":{"kind":"user_prompt", "ordinal":ordinal}
            })
        };
        // Replacing the sheet must retire its original, not cache it by hash.
        for data in [&uploaded.1, &uploaded.1, &changed.1, &uploaded.1] {
            let snapshot = json!({"ev":"history", "session_id":SID, "messages":[
                {"role":"assistant", "content":"initial"},
                {"role":"user", "content":"same"}, {"role":"assistant", "content":"seen"},
                {"role":"user", "content":"same"}, {"role":"assistant", "content":"seen"}
            ], "images":[image(0, &uploaded.1), image(1, data)]});
            s.rpc("get_history").event(snapshot);
        }
    });
    let (conn, rx, mut state) = with_decoder(port, |clip| {
        assert_eq!(clip.media_type, "video/webm");
        assert_eq!(clip.bytes.as_slice(), MOVIE);
        Some(SHEET.to_vec())
    });
    for item in [photo.clone(), movie.clone()] {
        state.apply_intent(LocalIntent::UserSentMessage("same".into()));
        state.attach_images_to_last_prompt(vec![item.clone()]);
        conn.send(|id| Request::MessageWithImages {
            id,
            content: "same".into(),
            images: vec![item],
        });
        while state.is_processing {
            state.apply(rx.recv_timeout(WAIT).unwrap());
        }
    }
    for expected in [&movie, &movie, &replacement, &photo] {
        conn.send(|id| Request::GetHistory { id });
        loop {
            let output = rx.recv_timeout(WAIT).unwrap();
            let history = matches!(output, ConnectionOutput::Event(E::History { .. }));
            state.apply(output);
            if history {
                break;
            }
        }
        assert_eq!(state.transcript.len(), 5);
        assert_eq!(
            state.images_for(state.transcript[1].id),
            std::slice::from_ref(&photo)
        );
        let restored = state.images_for(state.transcript[3].id);
        assert_eq!(restored, std::slice::from_ref(expected));
        if expected.is_video() {
            assert!(std::sync::Arc::ptr_eq(&restored[0].bytes, &movie.bytes));
        }
    }
    conn.stop();
    server.join().unwrap();
}

#[test]
fn direct_loopback_stop_during_local_decode_never_starts_the_cancelled_upload() {
    use std::sync::OnceLock;
    static STARTED: OnceLock<mpsc::Sender<mpsc::Sender<()>>> = OnceLock::new();
    fn blocked(clip: &SessionImage) -> Option<Vec<u8>> {
        let (release, wait) = mpsc::channel();
        STARTED.get().unwrap().send(release).unwrap();
        wait.recv_timeout(WAIT).unwrap();
        sample(clip)
    }
    let (sender, started) = mpsc::channel();
    STARTED.set(sender).unwrap();
    let (port, server) = fixture(|s| {
        s.resume();
        // Neither an original, a control for a nonexistent turn nor the
        // follow-up may reach the network after a local Stop.
        let mut next = s.expect("/v1/mobile/turn");
        assert_eq!(next.body["content"], "separate task");
        next.stream();
        next.end(
            "200 OK",
            json!({"session_id":SID,"response":"done"}).to_string(),
        );
    });
    let (conn, rx, mut state) = with_decoder(port, blocked);
    state.apply_intent(LocalIntent::UserSentMessage("cancel me".into()));
    state.attach_images_to_last_prompt(vec![clip(2)]);
    let root = state.transcript.last().unwrap().id;
    conn.send(|id| Request::MessageWithImages {
        id,
        content: "cancel me".into(),
        images: vec![clip(2)],
    });
    let release = started.recv_timeout(WAIT).unwrap();
    let later = queue(&conn, &mut state, 3);
    conn.send(|id| Request::Cancel { id });
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert!(!state.uploading_media() && !state.has_pending_interrupts());
    assert_eq!(
        state.take_rejected_prompt(root),
        Some(("cancel me".into(), vec![clip(2)]))
    );
    assert_eq!(
        state.take_rejected_prompt(later),
        Some(("again".into(), vec![clip(3)]))
    );
    state.apply_intent(LocalIntent::UserSentMessage("separate task".into()));
    conn.send(|id| Request::Message {
        id,
        content: "separate task".into(),
    });
    release.send(()).unwrap();
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert_eq!(state.transcript.last().unwrap().text, "done");
    conn.stop();
    server.join().unwrap();
}

#[test]
fn direct_loopback_upload_preserves_media_order_holds_and_withdraws_before_acceptance() {
    let (uploaded, held) = mpsc::channel();
    let (open, gate) = mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.resume();
        let mut first = s.expect("/v1/mobile/turn");
        let tid = first.headers["x-jcode-turn-id"].clone();
        assert_eq!(first.body["content"], "look here");
        assert_eq!(
            first.body["images"],
            json!([jpeg(2), ["image/png", "AQID"], jpeg(3)])
        );
        uploaded.send(()).unwrap();
        gate.recv_timeout(WAIT).unwrap();
        assert_eq!(
            s.0.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        first.stream();
        let mut ids = vec![];
        for n in [4, 6] {
            let post = s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/interleave"));
            assert_eq!(post.body["images"], json!([jpeg(n)]));
            ids.push(post.body["client_id"].clone());
            post.respond(202, json!({"queued":true}));
        }
        first.sse(json!({"type":"progress","events":[{"kind":"interleaved","display_role":"user","client_ids":ids}]}));
        first.end(
            "200 OK",
            json!({"session_id":SID,"turn_id":tid,"response":"seen"}).to_string(),
        );
    });
    let (conn, rx, mut state) = ready(port);
    let originals = vec![
        clip(2),
        SessionImage::new("image/png", vec![1, 2, 3]),
        clip(3),
    ];
    state.apply_intent(LocalIntent::UserSentMessage("look here".into()));
    state.attach_images_to_last_prompt(originals.clone());
    let root = state.transcript.last().unwrap().id;
    conn.send(|id| Request::MessageWithImages {
        id,
        content: "look here".into(),
        images: originals.clone(),
    });
    held.recv_timeout(WAIT).unwrap();
    let [a, b, c] = [4, 5, 6].map(|n| queue(&conn, &mut state, n));
    while !state.can_recall_now(c, &conn) {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert!(state.can_recall_now(a, &conn));
    assert_eq!(
        state.take_waiting_interrupt(b, &conn),
        Some(("again".into(), vec![clip(5)]))
    );
    open.send(()).unwrap();
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert_eq!(state.images_for(root), originals);
    assert_eq!(state.images_for(a), [clip(4)]);
    assert_eq!(state.images_for(c), [clip(6)]);
    assert!(
        state
            .transcript
            .iter()
            .filter(|e| e.is_prompt())
            .map(|e| e.id)
            .eq([root, a, c])
    );
    assert!(state.error_banner.is_none());
    conn.stop();
    server.join().unwrap();
}

#[test]
fn direct_loopback_video_after_text_waits_for_acceptance_not_just_the_sdk_write() {
    for accepted in [true, false] {
        let (posted, pending) = mpsc::channel();
        let (port, server) = fixture(move |s| {
            s.resume();
            let mut first = s.expect("/v1/mobile/turn");
            assert_eq!(first.body["content"], "begin");
            let tid = first.headers["x-jcode-turn-id"].clone();
            let path = format!("/v1/sessions/{SID}/turns/{tid}");
            posted.send(()).unwrap();
            // This later ordered control must reach the wire while the turn
            // POST is still unanswered. An early interleave fails this fence.
            s.rpc("rename_session").event(json!({
                "ev":"session_renamed", "session_id":SID, "title":"ok", "display_title":"ok"
            }));
            let result = json!({"session_id":SID,"turn_id":tid,"response":"done"});
            if accepted {
                first.stream();
                let post = s.expect(&format!("{path}/interleave"));
                assert_eq!(post.body["images"], json!([jpeg(2)]));
                let id = post.body["client_id"].clone();
                post.respond(202, json!({"queued":true}));
                first.sse(json!({"type":"progress","events":[
                    {"kind":"interleaved","display_role":"user","client_ids":[id]}
                ]}));
                first.end("200 OK", result.to_string());
            } else {
                // A lost POST response can recover the result without ever
                // opening an inbox. Never send or replay the held clip.
                drop(first);
                s.expect(&format!("{path}/result")).ok(result);
            }
        });
        let (conn, rx, mut state) = ready(port);
        state.apply_intent(LocalIntent::UserSentMessage("begin".into()));
        conn.send(|id| Request::Message {
            id,
            content: "begin".into(),
        });
        pending.recv_timeout(WAIT).unwrap();
        let row = queue(&conn, &mut state, 2);
        conn.send(|id| Request::RenameSession {
            id,
            title: Some("ok".into()),
        });
        while state.is_processing {
            assert!(!state.uploading_media());
            state.apply(rx.recv_timeout(WAIT).unwrap());
        }
        assert!(!state.has_pending_interrupts());
        assert_eq!(state.transcript.last().unwrap().text, "done");
        assert_eq!(state.images_for(row), [clip(2)]);
        assert_eq!(state.error_banner.is_none(), accepted);
        assert_eq!(
            state.take_rejected_prompt(row),
            (!accepted).then(|| ("again".into(), vec![clip(2)]))
        );
        conn.stop();
        server.join().unwrap();
    }
}

#[test]
fn direct_loopback_lost_headers_release_held_inputs_once_on_live_progress() {
    for valid in [false, true] {
        let (wire, pending) = mpsc::channel();
        let (port, server) = fixture(move |s| {
            s.resume();
            let post = s.expect("/v1/mobile/turn");
            let tid = post.headers["x-jcode-turn-id"].clone();
            let path = format!("/v1/sessions/{SID}/turns/{tid}");
            drop(post); // Not even the SSE headers arrived.
            wire.send(s.expect(&format!("{path}/result"))).unwrap();
            // A later ordered request must pass both held follow-ups.
            s.rpc("rename_session").event(json!({
                "ev":"session_renamed", "session_id":SID, "title":"ok", "display_title":"ok"
            }));
            if !valid {
                return;
            }
            let mut ids = vec![];
            for n in [2, 3] {
                let post = s.expect(&format!("{path}/interleave"));
                assert_eq!(post.body["images"], json!([jpeg(n)]));
                ids.push(post.body["client_id"].clone());
                post.respond(202, json!({"queued":true}));
            }
            s.expect(&format!("{path}/result")).respond(202, json!({"seq":2,"events":[
                {"kind":"text","text":"working"},
                {"kind":"interleaved","display_role":"user","client_ids":ids}
            ]}));
            s.expect(&format!("{path}/result"))
                .ok(json!({"session_id":SID,"turn_id":tid,"response":"done"}));
        });
        let (conn, rx, mut state) = ready(port);
        state.apply_intent(LocalIntent::UserSentMessage("begin".into()));
        conn.send(|id| Request::Message { id, content: "begin".into() });
        let lookup = pending.recv_timeout(WAIT).unwrap();
        let rows = [2, 3].map(|n| queue(&conn, &mut state, n));
        conn.send(|id| Request::RenameSession { id, title: Some("ok".into()) });
        while state.session_title.as_deref() != Some("ok") {
            let output = rx.recv_timeout(WAIT).unwrap();
            assert!(!matches!(output, ConnectionOutput::Event(E::MessageAccepted { .. })));
            state.apply(output);
        }
        let events = if valid { json!([{"kind":"text","text":"working"}]) } else { json!(false) };
        lookup.respond(202, json!({"seq":1,"events":events}));
        let mut accepted = false;
        loop {
            let output = rx.recv_timeout(WAIT).unwrap();
            match &output {
                ConnectionOutput::Event(E::MessageAccepted { .. }) => {
                    assert!(valid && !accepted);
                    accepted = true;
                }
                ConnectionOutput::Event(E::TextDelta { .. }) => assert!(accepted),
                _ => {}
            }
            let done = matches!(output, ConnectionOutput::Event(E::TurnDone { .. }));
            state.apply(output);
            if done { break; }
        }
        assert_eq!(accepted, valid);
        assert_eq!(state.error_banner.is_none(), valid);
        for row in rows {
            assert_eq!(state.transcript.iter().find(|e| e.id == row).unwrap().is_prompt(), valid);
            assert_eq!(state.rejection(row).is_none(), valid);
        }
        conn.stop();
        server.join().unwrap();
    }
}

#[test]
fn direct_loopback_upload_refusal_releases_each_held_follow_up_for_edit_not_retry() {
    use super::rejections::{REFRESH, plain};
    let (open, gate) = mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.resume();
        let mut first = s.expect("/v1/mobile/turn");
        assert_eq!(first.body["images"], json!([jpeg(2)]));
        gate.recv_timeout(WAIT).unwrap();
        plain(&mut first, "409 Conflict", REFRESH, REFRESH.len());
        drop(first);
        // The original turn never opened an inbox. The only next HTTP
        // operation must be the user's explicit, unrelated new prompt.
        let mut next = s.expect("/v1/mobile/turn");
        assert_eq!(next.body["content"], "different task");
        next.stream();
        next.end(
            "200 OK",
            json!({"session_id":SID,"response":"done"}).to_string(),
        );
    });
    let (conn, rx, mut state) = ready(port);
    state.apply_intent(LocalIntent::UserSentMessage("watch".into()));
    state.attach_images_to_last_prompt(vec![clip(2)]);
    let root = state.transcript.last().unwrap().id;
    conn.send(|id| Request::MessageWithImages {
        id,
        content: "watch".into(),
        images: vec![clip(2)],
    });
    let [a, b] = [3, 4].map(|n| queue(&conn, &mut state, n));
    while !state.can_recall_now(b, &conn) {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert!(state.uploading_media());
    open.send(()).unwrap();
    loop {
        let output = rx.recv_timeout(WAIT).unwrap();
        let done = matches!(output, ConnectionOutput::Event(E::TurnDone { .. }));
        state.apply(output);
        if done {
            break;
        }
    }
    assert!(!state.is_processing && !state.uploading_media() && !state.has_pending_interrupts());
    assert_eq!(state.rejection(root), Some(LOGIN_REFRESH_FAILED));
    assert_eq!(state.error_banner.as_deref(), Some(LOGIN_REFRESH_FAILED));
    assert_eq!(
        state.take_rejected_prompt(b),
        Some(("again".into(), vec![clip(4)]))
    );
    assert_eq!(
        state.take_rejected_prompt(a),
        Some(("again".into(), vec![clip(3)]))
    );
    state.apply_intent(LocalIntent::UserSentMessage("different task".into()));
    conn.send(|id| Request::Message {
        id,
        content: "different task".into(),
    });
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert_eq!(state.transcript.last().unwrap().text, "done");
    assert_eq!(
        state.take_rejected_prompt(root),
        Some(("watch".into(), vec![clip(2)]))
    );
    conn.stop();
    server.join().unwrap();
}

#[test]
fn direct_loopback_upload_decode_failure_is_not_a_partial_send_or_a_false_turn_end() {
    let (port, server) = fixture(|s| {
        s.resume();
        // No requests from the two bad drafts or a bad follow-up may leak.
        let mut good = s.expect("/v1/mobile/turn");
        assert_eq!(good.body["content"], "new task");
        good.stream();
        s.rpc("rename_session").event(json!({
            "ev":"session_renamed", "session_id":SID, "title":"ok", "display_title":"ok"
        }));
        good.end(
            "200 OK",
            json!({"session_id":SID,"response":"done"}).to_string(),
        );
    });
    let (conn, rx, mut state) = ready(port);
    for n in [0, 1] {
        let originals = vec![clip(2), clip(n)];
        state.apply_intent(LocalIntent::UserSentMessage("2 videos attached.".into()));
        state.attach_images_to_last_prompt(originals.clone());
        if n == 0 {
            state.prompt_without_caption();
        }
        let row = state.transcript.last().unwrap().id;
        conn.send(|id| Request::MessageWithImages {
            id,
            content: "2 videos attached.".into(),
            images: originals.clone(),
        });
        while state.is_processing {
            state.apply(rx.recv_timeout(WAIT).unwrap());
        }
        assert_eq!(state.rejection(row), Some(VIDEO_PREVIEW_FAILED));
        let expected = if n == 0 { "" } else { "2 videos attached." };
        assert_eq!(
            state.take_rejected_prompt(row),
            Some((expected.into(), originals))
        );
    }
    state.apply_intent(LocalIntent::UserSentMessage("new task".into()));
    conn.send(|id| Request::Message {
        id,
        content: "new task".into(),
    });
    let accepted = rx.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        accepted,
        ConnectionOutput::Event(E::MessageAccepted { .. })
    ));
    state.apply(accepted);
    let bad = queue(&conn, &mut state, 0);
    while state.rejection(bad).is_none() {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert!(state.is_processing && !state.has_pending_interrupts());
    assert_eq!(
        state.take_rejected_prompt(bad),
        Some(("again".into(), vec![clip(0)]))
    );
    conn.send(|id| Request::RenameSession {
        id,
        title: Some("ok".into()),
    });
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    assert_eq!(state.transcript.last().unwrap().text, "done");
    conn.stop();
    server.join().unwrap();
}

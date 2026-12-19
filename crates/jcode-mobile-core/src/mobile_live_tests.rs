use super::*;
use std::io::{Read, Write};

const COMMAND: &str = "12345678-1234-1234-1234-123456789abc";

#[test]
fn live_git_requires_a_matching_computer_and_survives_optional_bad_fields() {
    use serde_json::json;
    let mut data = json!({"session_id":"desk", "source":"local", "live":true, "host":"Laptop",
        "context":{"execution_machine":"laptop", "repo":"mobile", "model":"current",
            "git":{"branch":"feature/row", "changed":1, "untracked":0, "ahead":0, "behind":2,
                "added":5, "removed":1, "head":"abc1234"}}});
    let parse = |value: &serde_json::Value| serde_json::from_value::<SyncedSession>(value.clone()).unwrap();
    let mut row = parse(&data);
    assert_eq!(row.live_git().unwrap().head.as_deref(), Some("abc1234"));
    assert!(row.live_git().unwrap().commits.is_none());
    row.live = false;
    assert!(row.live_git().is_none());
    row.live = true;
    row.host = Some("other".into());
    assert!(row.live_git().is_none());
    data["context"]["git"]["head"] = json!("untrusted");
    data["context"]["git"]["added"] = json!(null);
    let row = parse(&data);
    let git = row.live_git().unwrap();
    assert_eq!((git.head.as_ref(), git.added, git.removed), (None, None, None));
    for bad in [json!(null), json!("/path"), json!("no\nwrap"), json!("abc/ghp_secret"), json!("x".repeat(129))] {
        data["context"]["git"]["branch"] = bad;
        let row = parse(&data);
        assert!(row.live_git().is_none());
        assert_eq!(row.context.unwrap().model.as_deref(), Some("current"));
    }
}

fn commit_presence() -> serde_json::Value {
    serde_json::json!({
        "session_id":"desk", "source":"local", "live":true, "host":"Laptop",
        "context":{"execution_machine":"laptop", "repo":"mobile", "model":"current",
            "git":{"branch":"main", "changed":3, "untracked":1, "ahead":2, "behind":0,
                "added":7, "removed":3, "head":"abcdef0123", "commits":[
                    {"hash":"abcdef0123", "subject":"界".repeat(40), "timestamp":4102444800_u64,
                        "added":u32::MAX, "removed":0, "session":true},
                    {"hash":"abcdef0124", "subject":"", "timestamp":0}
                ]}}
    })
}

#[test]
fn live_git_commits_only_show_explicit_attribution_on_the_owning_computer() {
    let session: SyncedSession = serde_json::from_value(commit_presence()).unwrap();
    let rows = session.live_git().unwrap().commits.as_ref().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].subject.len(), 120);
    assert_eq!((rows[0].added, rows[0].removed), (Some(u32::MAX), Some(0)));
    assert!(rows[0].session);
    assert_eq!((rows[1].added, rows[1].removed), (None, None));
    assert!(rows[1].subject.is_empty() && !rows[1].session);
    // An unpushed commit is not evidence of authorship.
    assert_eq!(session.live_git().unwrap().ahead, 2);

    for (path, bad) in [
        ("/live", false.into()),
        ("/source", "cloud".into()),
        ("/session_id", "".into()),
        ("/host", "other".into()),
        ("/context/execution_machine", "other".into()),
        ("/context/repo", " ".into()),
    ] {
        let mut value = commit_presence();
        *value.pointer_mut(path).unwrap() = bad;
        let session: SyncedSession = serde_json::from_value(value).unwrap();
        assert!(session.live_git().is_none(), "{path}");
    }
}

#[test]
fn malformed_commit_metadata_drops_only_the_optional_list() {
    use serde_json::json;
    let check = |data| {
        let row: SyncedSession = serde_json::from_value(data).unwrap();
        let git = row.live_git().unwrap();
        assert_eq!(git.branch, "main");
        assert_eq!((git.added, git.removed), (Some(7), Some(3)));
        assert!(git.commits.is_none());
        assert_eq!(row.context.unwrap().model.as_deref(), Some("current"));
    };
    for (path, bad) in [
        ("/head", json!("abcdef0124")),
        ("/head", json!("abcdef0")),
        ("/head", json!(null)),
        ("/commits", json!("not an array")),
        ("/commits", json!([])),
        ("/commits/1", json!(["abcdef0124", "", 0, 0, 0, true])),
        ("/commits/1/hash", json!("abcdef0123")),
        ("/commits/1/hash", json!("ABCDEF0124")),
        ("/commits/1/hash", json!("abcdef012g")),
        ("/commits/1/hash", json!("abcdef0")),
        ("/commits/1/timestamp", json!(-1)),
        ("/commits/1/timestamp", json!(4102444801_u64)),
        ("/commits/1/subject", json!("界".repeat(41))),
        ("/commits/1/subject", json!("do not show https://example.org")),
        ("/commits/0/session", json!(1)),
        ("/commits/0/added", json!(1_u64 << 32)),
        ("/commits/0/removed", json!(null)),
    ] {
        let mut data = commit_presence();
        *data["context"]["git"].pointer_mut(path).unwrap() = bad;
        check(data);
    }
    let mut data = commit_presence();
    let git = &mut data["context"]["git"];
    git["commits"] = json!((0..10).map(|i| json!({
        "hash":format!("{:010x}", 0xabcdef0123_u64 + i), "subject":"row", "timestamp":3
    })).collect::<Vec<_>>());
    let row: SyncedSession = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(row.live_git().unwrap().commits.as_ref().unwrap().len(), 10);
    let mut too_many = data.clone();
    too_many["context"]["git"]["commits"].as_array_mut().unwrap().push(
        json!({"hash":"abcdef012d", "subject":"one too many", "timestamp":2}),
    );
    check(too_many);
    data["context"]["git"]["commits"][9]["timestamp"] = json!(4);
    check(data);
}

fn session(live: bool, busy: bool) -> SyncedSession {
    serde_json::from_value(
        serde_json::json!({"session_id":"local:work","source":"local","live":live,"busy":busy}),
    )
    .unwrap()
}

fn serve(
    responses: Vec<(String, u16, serde_json::Value)>,
) -> (Account, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let account = Account {
        api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
        api_key: "local-chat-account".into(),
        given_name: None,
        name: None,
        email: None,
    };
    let task = std::thread::spawn(move || {
        responses.into_iter().map(|(path, status, body)| {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut bytes = vec![];
            loop {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
                    }).unwrap_or(0);
                    if bytes.len() >= end + 4 + length { break; }
                }
            }
            let request = String::from_utf8(bytes).unwrap();
            assert!(request.starts_with(&path), "{request}");
            assert!(request.to_lowercase().contains("authorization: bearer local-chat-account"));
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            request
        }).collect()
    });
    (account, task)
}

fn command_value(status: &str) -> serde_json::Value {
    serde_json::json!({"command_id": COMMAND, "kind":"message", "session_id":"local:work", "status":status})
}

#[test]
fn local_post_distinguishes_rejection_from_unknown_delivery_without_reposting() {
    let rejected = serde_json::json!({"error":{"code":"computer_update_required","message":"Update the computer"}});
    let mut other = command_value("failed");
    other["session_id"] = "other".into();
    for (status, body, definite) in [
        (409, rejected.clone(), true),
        (503, rejected, false),
        (202, serde_json::json!({"command":other}), false),
        (202, serde_json::json!({"command":command_value("failed")}), true),
        (202, serde_json::json!({}), false),
    ] {
        let (account, server) = serve(vec![("POST /v1/mobile/commands HTTP/1.1".into(), status, body)]);
        let result = submit_message(
            &account, &session(true, false), "photo", &[crate::SessionImage::new("image/jpeg", vec![1])],
        );
        assert_eq!(matches!(result.unwrap_err(), SubmissionError::Rejected(_)), definite);
        assert_eq!(server.join().unwrap().len(), 1);
    }
}

#[test]
fn live_message_roundtrip_never_calls_cloud_attach_or_transfer() {
    let (account, server) = serve(vec![
        (
            "POST /v1/mobile/commands HTTP/1.1".into(),
            202,
            serde_json::json!({"command":command_value("queued"),"host":{"state":"local"}}),
        ),
        (
            format!("GET /v1/mobile/commands/{COMMAND}?receipt=1 HTTP/1.1"),
            200,
            serde_json::json!({"command":command_value("running")}),
        ),
        (
            "GET /v1/mobile/sessions/local%3Awork?after_seq=-1 HTTP/1.1".into(),
            200,
            serde_json::json!({"session":{"session_id":"local:work","source":"local","live":true,"busy":true},"messages":[{"seq":0,"role":"user","text":"Continue here"}],"more":true}),
        ),
        (
            "GET /v1/mobile/sessions/local%3Awork?after_seq=0 HTTP/1.1".into(),
            200,
            serde_json::json!({"session":{"session_id":"local:work","source":"local","live":true,"busy":false},"messages":[{"seq":5,"role":"assistant","text":"Done on computer"}],"more":false}),
        ),
        (
            format!("GET /v1/mobile/commands/{COMMAND}?receipt=1 HTTP/1.1"),
            200,
            serde_json::json!({"command":command_value("done")}),
        ),
    ]);
    let queued = message(&account, &session(true, true), " Continue here ").unwrap();
    assert!(!queued.message_complete("local:work").unwrap());
    assert!(
        !command(&account, COMMAND)
            .unwrap()
            .message_complete("local:work")
            .unwrap()
    );
    let history = transcript(&account, "local:work").unwrap();
    assert_eq!(history.messages.len(), 2);
    assert_eq!(history.messages[1].content, "Done on computer");
    assert!(history.session.live);
    assert!(!history.session.busy);
    assert!(
        command(&account, COMMAND)
            .unwrap()
            .message_complete("local:work")
            .unwrap()
    );
    let requests = server.join().unwrap();
    let body: serde_json::Value =
        serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"kind":"message","session_id":"local:work","text":"Continue here"})
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.contains("/cloud/") && !request.contains("\"transfer\""))
    );
}

#[test]
fn missing_presence_is_read_only_and_invalid_messages_never_request() {
    let old: SyncedSession =
        serde_json::from_value(serde_json::json!({"session_id":"old","source":"local"})).unwrap();
    assert!(!old.live && !old.busy && !old.can_message());
    let account = Account {
        api_base: "http://127.0.0.1:1".into(),
        api_key: "unused".into(),
        given_name: None,
        name: None,
        email: None,
    };
    assert!(
        message(&account, &old, "hello")
            .unwrap_err()
            .contains("not live")
    );
    assert!(
        message(&account, &session(true, false), "  ")
            .unwrap_err()
            .contains("Enter a message")
    );
    let mut cloud = session(true, false);
    cloud.source = "cloud".into();
    assert!(!cloud.can_message());
    assert!(message(&account, &cloud, "hello").is_err());
}

#[test]
fn message_status_requires_same_session_and_kind_not_new_destination() {
    let mut value = command_value("done");
    let command: Command = serde_json::from_value(value.clone()).unwrap();
    assert!(command.message_complete("local:work").unwrap());
    assert!(command.message_complete("another").is_err());
    assert!(command.destination("local:work").is_err());
    value["kind"] = "transfer".into();
    assert!(
        serde_json::from_value::<Command>(value)
            .unwrap()
            .message_complete("local:work")
            .is_err()
    );
    for status in ["failed", "unexpected"] {
        let c: Command = serde_json::from_value(command_value(status)).unwrap();
        assert!(c.message_complete("local:work").is_err());
    }
}

#[test]
fn stale_presence_rejection_surfaces_without_reposting() {
    let (account, server) = serve(vec![(
        "POST /v1/mobile/commands HTTP/1.1".into(),
        409,
        serde_json::json!({"error":{"code":"device_offline","message":"computer is offline"}}),
    )]);
    assert_eq!(
        message(&account, &session(true, false), "hello").unwrap_err(),
        "computer is offline"
    );
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn recent_transcript_roundtrip_uses_wire_sequences_and_exact_revisions() {
    let page = |messages: serde_json::Value, older: bool, unchanged: bool| {
        serde_json::json!({
            "session": {"session_id":"local:work", "source":"local", "live":true, "busy":unchanged},
            "messages":messages, "revision":"a".repeat(64), "more":false, "older": older, "unchanged":unchanged
        })
    };
    let first = "GET /v1/mobile/sessions/local%3Awork?after_seq=-1&tail=1&prompt_hint=1";
    let token = "a".repeat(64);
    let (account, server) = serve(vec![
        (
            format!("{first} HTTP/1.1"),
            200,
            page(
                serde_json::json!([
                    {"seq":56,"role":"tool","text":"","tool_results":[{"tool_use_id":"x","content":"result"}],"images":[{"media_type":"image/png","data":"AQI="}]},
                    {"seq":92,"role":"assistant","text":"latest"}
                ]),
                true,
                false,
            ),
        ),
        (
            format!("{first}&if_window={token} HTTP/1.1"),
            200,
            page(serde_json::json!([]), true, true),
        ),
        (
            format!("{first}&before_seq=56 HTTP/1.1"),
            200,
            page(
                serde_json::json!([
                    {"seq":0,"role":"assistant","text":"fallback","display_text":"prose","tool_calls":[{"id":"x","name":"read"}]}
                ]),
                false,
                false,
            ),
        ),
    ]);
    let mut state = crate::SessionState::default();
    let tail = transcript_window(&account, "local:work", None, None).unwrap();
    let saved = crate::session::SyncedPages::default()
        .prepend(tail.messages.unwrap(), tail.older)
        .install(&mut state);
    assert_eq!(saved.first_seq(), Some(56));
    let photo = state.images_for(56)[0].bytes.clone();
    let hit = transcript_window(&account, "local:work", None, tail.revision.as_deref()).unwrap();
    assert!(hit.messages.is_none() && hit.session.busy);
    let older = transcript_window(&account, "local:work", saved.first_seq(), None).unwrap();
    let pages = saved
        .prepend(older.messages.unwrap(), older.older)
        .install(&mut state);
    assert_eq!(pages.first_seq(), None);
    assert_eq!(state.transcript.len(), 3);
    assert_eq!(state.transcript[0].text, "prose");
    assert_eq!(state.transcript[1].tool_calls[0].name, "read");
    assert_eq!(state.transcript[1].tool_calls[0].output, "result");
    assert_eq!(state.transcript[2].text, "latest");
    assert!(std::sync::Arc::ptr_eq(
        &photo,
        &state.images_for(1 << 63)[0].bytes
    ));
    assert!(state.images_for(56).is_empty());
    server.join().unwrap();
}

#[test]
fn prompt_count_is_optional_and_only_labels_an_anchored_newest_tail() {
    use serde_json::json;
    let get = "GET /v1/mobile/sessions/local%3Awork?after_seq=-1&tail=1&prompt_hint=1";
    let token = "d".repeat(64);
    let page = json!({
        "session":{"session_id":"local:work", "source":"local", "message_count":106},
        "messages":[
            {"seq":500,"role":"user","text":"<system-reminder>not a prompt"},
            {"seq":700,"role":"user","text":"","images":[{"media_type":"image/png","data":"AQID"}]},
            {"seq":703,"role":"user","text":"[Scheduled task]\nwake"},
            {"seq":800,"role":"user","text":"Latest question"},
            {"seq":900,"role":"assistant","text":"Answer"}
        ],
        "older":true,"more":false,"revision":token,"unchanged":false,"prompt_count":100
    });
    let mut prior = page.clone();
    prior["messages"] = json!([{"seq":900,"role":"assistant","text":"Reply"}]);
    prior["prior_prompt"] = json!({"seq":545,"text":"Latest question"});
    let mut hit = prior.clone();
    hit["unchanged"] = true.into();
    hit["messages"] = json!([]);
    let (account, server) = serve(vec![
        (format!("{get} HTTP/1.1"), 200, page.clone()),
        (format!("{get} HTTP/1.1"), 200, prior.clone()),
        (format!("{get}&if_window={token} HTTP/1.1"), 200, hit),
        (format!("{get}&before_seq=901 HTTP/1.1"), 200, prior.clone()),
    ]);
    let tail = transcript_window(&account, "local:work", None, None).unwrap();
    assert_eq!(tail.prompt_count, Some(100));
    let peek = preview_window(&account, "local:work", None).unwrap();
    assert_eq!(peek.prior_prompt.unwrap().seq, 545);
    assert_eq!(peek.prompt_count, Some(100));
    let hit = preview_window(&account, "local:work", Some(&token)).unwrap();
    assert!(hit.messages.is_none() && hit.prompt_count.is_none());
    let older = transcript_window(&account, "local:work", Some(901), None).unwrap();
    assert!(older.prior_prompt.is_some() && older.prompt_count.is_none());
    assert_eq!(server.join().unwrap().len(), 4);

    let mut invalid = Vec::new();
    for bad in [
        json!(null),
        json!(0),
        json!(-1),
        json!(1),
        json!(1.5),
        json!("100"),
        json!({"count":100}),
        json!(true),
        json!(104),
        json!(4294967296_u64),
    ] {
        let mut row = page.clone();
        row["prompt_count"] = bad;
        invalid.push(row);
    }
    let mut complete = page.clone();
    complete["older"] = false.into();
    invalid.push(complete);
    let mut impossible = page.clone();
    impossible["messages"][0]["seq"] = 1.into();
    invalid.push(impossible);
    let mut synthetic = page;
    synthetic["messages"][3]["text"] = "DM from fox: ready".into();
    invalid.push(synthetic);
    for bad in [
        json!(null),
        json!({"seq":1,"text":"too few earlier rows"}),
        json!({"seq":901,"text":"outside"}),
        json!({"seq":201,"text":"<system-reminder>hidden"}),
    ] {
        let mut row = prior.clone();
        row["prior_prompt"] = bad;
        invalid.push(row);
    }
    let n = invalid.len();
    let (account, server) = serve(
        invalid
            .into_iter()
            .map(|v| (format!("{get} HTTP/1.1"), 200, v))
            .collect(),
    );
    for i in 0..n {
        let tail = transcript_window(&account, "local:work", None, None).unwrap();
        assert!(
            tail.prompt_count.is_none() && !tail.messages.unwrap().is_empty(),
            "case {i}"
        );
    }
    assert_eq!(server.join().unwrap().len(), n);
}

#[test]
fn legacy_window_fallback_reuses_page_one_and_never_loses_the_tail() {
    let page = |seq, more| {
        serde_json::json!({"session":{"session_id":"local:work","source":"local"},
        "messages":[{"seq":seq,"role":"assistant","text":"hello"}],"more":more})
    };
    let (account, server) = serve(vec![
        (
            "GET /v1/mobile/sessions/local%3Awork?after_seq=-1&tail=1&prompt_hint=1 HTTP/1.1".into(),
            200,
            page(0, true),
        ),
        (
            "GET /v1/mobile/sessions/local%3Awork?after_seq=0 HTTP/1.1".into(),
            200,
            page(4, false),
        ),
    ]);
    let window = transcript_window(&account, "local:work", None, None).unwrap();
    assert!(window.revision.is_none() && !window.older);
    assert_eq!(window.messages.unwrap().len(), 2);
    server.join().unwrap();
}

#[test]
fn corrupt_or_unrelated_windows_are_never_accepted() {
    let token = "f".repeat(64);
    for case in [
        "sequence",
        "source",
        "session",
        "older",
        "revision",
        "unsigned",
        "unchanged",
        "more",
        "overflow",
        "duplicate",
        "cursor",
    ] {
        let row = serde_json::json!({"seq":4,"role":"assistant","text":"third"});
        let mut page = serde_json::json!({"session":{"session_id":"local:work","source":"local"},
            "messages":[row.clone()], "revision":token,"older":true,"unchanged":false,"more":false});
        match case {
            "sequence" => page["messages"][0]["seq"] = serde_json::json!(1u64 << 53),
            "source" => page["session"]["source"] = "cloud".into(),
            "session" => page["session"]["session_id"] = "other".into(),
            "older" => page["messages"] = serde_json::json!([]),
            "revision" => page["revision"] = "x&key=bad".into(),
            "unsigned" => {
                page.as_object_mut().unwrap().remove("revision");
            }
            "unchanged" => {
                page["unchanged"] = true.into();
                page["messages"] = serde_json::json!([]);
            }
            "more" => page["more"] = true.into(),
            "overflow" => page["messages"] = serde_json::json!(vec![row; 65]),
            "duplicate" => page["messages"] = serde_json::json!([row, row]),
            "cursor" => (),
            _ => unreachable!(),
        }
        let (account, server) = serve(vec![(
            "GET /v1/mobile/sessions/local%3Awork?after_seq=-1&tail=1&prompt_hint=1".into(),
            200,
            page,
        )]);
        assert!(
            transcript_window(
                &account,
                "local:work",
                (case == "cursor").then_some(4),
                None
            )
            .is_err(),
            "{case}"
        );
        server.join().unwrap();
        assert!(
            transcript_window(&account, "local:work", Some(4), Some(&token))
                .unwrap_err()
                .contains("cursor")
        );
        assert!(
            transcript_window(&account, "local:work", None, Some("a&b"))
                .unwrap_err()
                .contains("revision")
        );
    }
}

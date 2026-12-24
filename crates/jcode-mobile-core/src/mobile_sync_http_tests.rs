use super::*;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

fn server(expected: usize) -> (Account, std::thread::JoinHandle<Vec<Vec<String>>>) {
    scripted_server(vec![(200, r#"{"sessions":[],"commands":[]}"#); expected])
}

fn scripted_server(
    responses: Vec<(u16, &'static str)>,
) -> (Account, std::thread::JoinHandle<Vec<Vec<String>>>) {
    let expected = responses.len();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let account = Account {
        given_name: None,
        name: None,
        api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
        api_key: "fixture-account".into(),
        email: None,
    };
    let task = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut connections = Vec::new();
        let mut count = 0;
        while count < expected {
            assert!(
                Instant::now() < deadline,
                "fixture did not receive all requests"
            );
            let (mut socket, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(error) => panic!("fixture accept: {error}"),
            };
            socket.set_nodelay(true).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            std::thread::sleep(Duration::from_millis(30));
            let mut requests = Vec::new();
            while count < expected {
                let mut bytes = Vec::new();
                loop {
                    let mut byte = [0];
                    match socket.read(&mut byte) {
                        Ok(0) => break,
                        Ok(_) => bytes.push(byte[0]),
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                || error.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            break;
                        }
                        Err(error) => panic!("fixture read: {error}"),
                    }
                    if bytes.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                if bytes.is_empty() {
                    break;
                }
                assert!(bytes.ends_with(b"\r\n\r\n"));
                let headers = String::from_utf8(bytes).unwrap();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                socket.read_exact(&mut body).unwrap();
                requests.push(headers);
                let (status, body) = responses[count];
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
                socket.flush().unwrap();
                std::thread::sleep(Duration::from_millis(8));
                socket.write_all(body.as_bytes()).unwrap();
                socket.flush().unwrap();
                count += 1;
            }
            connections.push(requests);
        }
        connections
    });
    (account, task)
}

#[test]
fn requests_reuse_transport_without_retaining_account_headers_or_results() {
    let (mut account, task) = server(4);
    assert!(list(&account).unwrap().is_empty());
    account.api_key = "second-fixture-account".into();
    assert!(read_commands(&account).unwrap().is_empty());
    assert!(read_list(&account).unwrap().is_empty());
    account.api_key = "fixture-account".into();
    assert!(commands(&account).unwrap().is_empty());
    let connections = task.join().unwrap();
    assert_eq!(connections.len(), 1);
    let requests = &connections[0];
    assert_eq!(requests.len(), 4);
    for (index, key) in [
        "fixture-account",
        "second-fixture-account",
        "second-fixture-account",
        "fixture-account",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            requests[index]
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {key}\r\n"))
        );
    }
    assert!(requests[0].starts_with("GET /v1/mobile/sessions?limit=500&include_live=1 "));
    assert!(requests[1].starts_with("GET /v1/mobile/commands?receipt=1 "));
}

#[test]
fn read_status_survives_invalid_json_and_ignores_server_prose() {
    use ReadFailure::*;
    let cases = [
        (200, Invalid),
        (400, Invalid),
        (401, Unauthorized),
        (402, Forbidden),
        (403, Forbidden),
        (404, Unsupported),
        (405, Unsupported),
        (408, Timeout),
        (429, RateLimited),
        (500, Server),
        (501, Unsupported),
        (503, Server),
        (504, Timeout),
    ];
    let (account, task) = scripted_server(cases.map(|(status, _)| (status, "not json")).into());
    for (status, expected) in cases {
        assert_eq!(read_list(&account).unwrap_err(), expected, "{status}");
    }
    task.join().unwrap();

    let body = r#"{"error":{"code":"not_found","message":"no route for 401 timeout"}}"#;
    let (account, task) = scripted_server(vec![(404, body), (404, body), (404, body), (503, body)]);
    assert_eq!(read_commands(&account).unwrap_err(), Unsupported);
    assert_eq!(read_lookup(&account, "s").unwrap_err(), Missing);
    assert_eq!(
        read_transcript_window(&account, "s", None, None).unwrap_err(),
        Missing
    );
    assert_eq!(read_list(&account).unwrap_err(), Server);
    task.join().unwrap();
}

#[test]
fn receipt_reads_distinguish_a_lost_check_from_a_rejected_message() {
    use ReadFailure::*;
    const ID: &str = "12345678-1234-1234-1234-123456789abc";
    let (account, task) = scripted_server(vec![
        (504, ""),
        (404, r#"{"error":{"message":"private server text"}}"#),
        (200, r#"{"command":{"command_id":"other","kind":"message","status":"done"}}"#),
        (200, r#"{"command":{"command_id":"12345678-1234-1234-1234-123456789abc","kind":"message","session_id":"s","status":"failed","error":"rejected"}}"#),
    ]);
    assert_eq!(read_command(&account, "bad").unwrap_err(), Invalid);
    for failure in [Timeout, Missing, Invalid] {
        assert_eq!(read_command(&account, ID).unwrap_err(), failure);
    }
    let receipt = read_command(&account, ID).unwrap();
    assert_eq!(receipt.message_complete("s").unwrap_err(), "rejected");
    let requests: Vec<_> = task.join().unwrap().into_iter().flatten().collect();
    assert_eq!(requests.len(), 4);
    for request in requests {
        assert!(request.starts_with(&format!("GET /v1/mobile/commands/{ID}?receipt=1 ")));
    }
}

#[test]
fn read_validation_is_not_a_transport_outage_or_empty_inventory() {
    use ReadFailure::Invalid;
    let (account, task) = scripted_server(vec![
        (200, "[]"),
        (200, r#"{"sessions":[{}]}"#),
        (200, r#"{"commands":[{}]}"#),
        (
            200,
            r#"{"session":{"session_id":"other","source":"local"}}"#,
        ),
        (
            200,
            r#"{"session":{"session_id":"s","source":"local"},"messages":[],"more":false,"revision":"bad","older":false,"unchanged":false}"#,
        ),
        (200, r#"{"session":{"session_id":"s","source":"local"}}"#),
    ]);
    assert_eq!(read_list(&account).unwrap_err(), Invalid);
    assert_eq!(read_list(&account).unwrap_err(), Invalid);
    assert_eq!(read_commands(&account).unwrap_err(), Invalid);
    assert_eq!(read_lookup(&account, "s").unwrap_err(), Invalid);
    assert_eq!(
        read_transcript_window(&account, "s", None, None).unwrap_err(),
        Invalid
    );
    assert_eq!(read_lookup(&account, "s").unwrap().session_id, "s");
    task.join().unwrap();

    assert_eq!(read_lookup(&account, "../unsafe").unwrap_err(), Invalid);
    assert_eq!(
        read_transcript_window(&account, "s", Some(u64::MAX), None).unwrap_err(),
        Invalid
    );
    assert_eq!(
        read_transcript_window(&account, "s", None, Some("bad")).unwrap_err(),
        Invalid
    );
}

#[test]
fn read_window_retains_later_legacy_page_failures_without_partial_history() {
    let first = r#"{"session":{"session_id":"s","source":"local"},"messages":[{"seq":3,"role":"user","text":"hello"}],"more":true}"#;
    let last = r#"{"session":{"session_id":"s","source":"local"},"messages":[{"seq":8,"role":"assistant","text":"hi"}],"more":false}"#;
    let (account, task) = scripted_server(vec![
        (200, first),
        (200, last),
        (200, first),
        (429, ""),
        (200, first),
        (200, first),
    ]);
    let window = read_transcript_window(&account, "s", None, None).unwrap();
    assert_eq!(window.revision, None);
    assert_eq!(
        window
            .messages
            .unwrap()
            .iter()
            .map(|m| m.seq)
            .collect::<Vec<_>>(),
        [3, 8]
    );
    for failure in [ReadFailure::RateLimited, ReadFailure::Invalid] {
        assert_eq!(
            read_transcript_window(&account, "s", None, None).unwrap_err(),
            failure
        );
    }
    let requests: Vec<_> = task.join().unwrap().into_iter().flatten().collect();
    for pair in requests.chunks_exact(2) {
        assert!(
            pair[0].starts_with("GET /v1/mobile/sessions/s?after_seq=-1&tail=1&prompt_hint=1 ")
        );
        assert!(pair[1].starts_with("GET /v1/mobile/sessions/s?after_seq=3 "));
    }
}

#[test]
fn read_transport_distinguishes_closed_listener_and_timeouts() {
    let (account, task) = server(0);
    task.join().unwrap();
    assert_eq!(read_list(&account).unwrap_err(), ReadFailure::Unreachable);
    let timeout = ureq::Error::Timeout(ureq::Timeout::Global);
    for error in [
        ureq::Error::Timeout(ureq::Timeout::Connect),
        ureq::Error::Io(std::io::ErrorKind::TimedOut.into()),
        ureq::Error::Json(serde_json::Error::io(timeout.into_io())),
    ] {
        assert_eq!(ReadFailure::transport(error), ReadFailure::Timeout);
    }
}

#[test]
fn only_structured_pre_enqueue_rejections_mark_a_message_not_sent() {
    let session =
        serde_json::from_str(r#"{"session_id":"s","source":"local","live":true}"#).unwrap();
    let route = r#"{"error":{"code":"not_found","message":"no route for POST /mobile/commands"}}"#;
    let (account, task) = scripted_server(vec![(404, route), (404, "not json"), (503, route)]);
    let submit = || submit_message(&account, &session, "hello", &[]).unwrap_err();
    assert_eq!(submit(), SubmissionError::Rejected(SYNC_UNAVAILABLE.into()));
    assert!(matches!(submit(), SubmissionError::Uncertain(_)));
    assert!(matches!(submit(), SubmissionError::Uncertain(_)));
    let requests: Vec<_> = task.join().unwrap().into_iter().flatten().collect();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| r.starts_with("POST /v1/mobile/commands "))
    );
}

#[test]
fn pooled_connections_are_origin_scoped() {
    let (first, first_task) = server(2);
    let (mut second, second_task) = server(2);
    second.api_key = "other-origin-account".into();
    for _ in 0..2 {
        assert!(list(&first).unwrap().is_empty());
        assert!(list(&second).unwrap().is_empty());
    }
    let first = first_task.join().unwrap();
    let second = second_task.join().unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert!(
        first[0]
            .iter()
            .all(|request| !request.contains("other-origin-account"))
    );
    assert!(
        second[0]
            .iter()
            .all(|request| request.contains("other-origin-account"))
    );
}

#[test]
fn invalid_command_ids_never_reach_transport() {
    let account = Account {
        given_name: None,
        name: None,
        api_base: "http://127.0.0.1:1".into(),
        api_key: "fixture-only".into(),
        email: None,
    };
    for id in ["../invalid", "------------------------------------", "12345678123412341234123456789abcdef012", "12345678_1234-1234-1234-123456789abc"] {
        assert_eq!(command(&account, id).unwrap_err(), "Invalid command id", "{id}");
    }
}

#[test]
#[ignore = "controlled loopback connection setup benchmark, not device or WAN latency"]
fn benchmark_mobile_sync_http_pool() {
    for _ in 0..3 {
        let (account, task) = server(8);
        let started = Instant::now();
        for _ in 0..8 {
            assert!(list(&account).unwrap().is_empty());
        }
        let elapsed = started.elapsed();
        let connections = task.join().unwrap();
        println!(
            "mobile_sync_http requests=8 connections={} duration_ms={:.3}",
            connections.len(),
            elapsed.as_secs_f64() * 1000.0
        );
    }
}

#[test]
fn large_video_is_uploaded_raw_then_referenced_and_a_failed_upload_sends_nothing() {
    const ID: &str = "12345678-1234-1234-1234-123456789abc";
    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.resize(3 * 1024 * 1024, 7);
    let clip = crate::SessionImage::new("video/mp4", bytes.clone());
    let photo = crate::SessionImage::new("image/jpeg", vec![1, 2, 3]);
    let row = |refs: bool| -> SyncedSession {
        serde_json::from_value(serde_json::json!({
            "session_id":"local-chat", "source":"local", "live":true, "context":{"attachment_refs":refs}
        })).unwrap()
    };
    for upload_ok in [true, false] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            given_name: None, name: None, email: None, api_key: "fixture-account".into(),
            api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
        };
        let task = std::thread::spawn(move || {
            let mut replies = vec![if upload_ok {
                (201, format!(r#"{{"attachment_id":"{ID}"}}"#))
            } else {
                (503, r#"{"error":{"code":"attachments_disabled","message":"not enabled"}}"#.into())
            }];
            if upload_ok {
                replies.push((202, format!(r#"{{"command":{{"command_id":"{ID}","kind":"message","session_id":"local-chat","status":"queued"}}}}"#)));
            }
            replies.into_iter().map(|(status, reply)| {
                let (mut socket, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).unwrap();
                let mut body = vec![0; length.trim().parse().unwrap()];
                socket.read_exact(&mut body).unwrap();
                write!(socket, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
                (head, body)
            }).collect::<Vec<_>>()
        });
        // An older computer refuses before any request is made.
        assert!(matches!(submit_message(&account, &row(false), "look", std::slice::from_ref(&clip)),
            Err(SubmissionError::Rejected(m)) if m.contains("1 MiB")));
        let result = submit_message(&account, &row(true), "look", &[photo.clone(), clip.clone()]);
        let requests = task.join().unwrap();
        let (head, body) = &requests[0];
        assert!(head.starts_with("post /v1/mobile/commands/attachments "));
        assert!(head.contains("content-type: video/mp4") && head.contains("bearer fixture-account"));
        assert!(*body == bytes);
        if upload_ok {
            assert_eq!(result.unwrap().command_id, ID);
            let body: serde_json::Value = serde_json::from_slice(&requests[1].1).unwrap();
            assert_eq!(body["images"], serde_json::json!([
                {"media_type":"image/jpeg","data":"AQID"}, {"media_type":"video/mp4","attachment_id":ID}
            ]));
        } else {
            assert!(matches!(result, Err(SubmissionError::Rejected(m)) if m == "not enabled"));
        }
    }
}

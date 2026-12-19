//! Separate test process: changing the renderer state cannot race other tests.
use jcode_mobile_core::{
    Account, inline_html,
    mobile_sync::{SyncedSession, submit_message},
};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;

#[test]
fn existing_computer_turns_advertise_only_an_installed_html_renderer() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let account = Account {
        given_name: None,
        name: None,
        api_key: "phone-fixture".into(),
        api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
        email: None,
    };
    let session: SyncedSession =
        serde_json::from_value(json!({"session_id":"local-xps", "source":"local", "live":true}))
            .unwrap();
    assert!(!inline_html::available());
    for available in [false, true, false] {
        let socket = listener.try_clone().unwrap();
        let responder = std::thread::spawn(move || {
            let (mut stream, _) = socket.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            let body = loop {
                let n = stream.read(&mut buf).unwrap();
                assert_ne!(n, 0);
                data.extend_from_slice(&buf[..n]);
                let request = std::str::from_utf8(&data).unwrap();
                if let Some((header, body)) = request.split_once("\r\n\r\n") {
                    assert!(header.starts_with("POST /v1/mobile/commands HTTP/1.1"));
                    assert!(
                        header
                            .to_lowercase()
                            .contains("authorization: bearer phone-fixture")
                    );
                    let len: usize = header
                        .to_lowercase()
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if body.len() == len {
                        break serde_json::from_str::<serde_json::Value>(body).unwrap();
                    }
                }
            };
            let response = json!({"command":{"command_id":"12345678-1234-1234-1234-123456789abc","kind":"message","session_id":"local-xps","status":"queued"}}).to_string();
            write!(stream,"HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
            body
        });
        inline_html::set_available(available);
        submit_message(&account, &session, " Show the XPS architecture. ", &[]).unwrap();
        let mut expected =
            json!({"kind":"message","session_id":"local-xps","text":"Show the XPS architecture."});
        if available {
            expected["supports_inline_html"] = true.into();
        }
        assert_eq!(responder.join().unwrap(), expected);
    }
}

//! Two real TCP listeners. Every expected request has exactly one origin,
//! credential set and body. Check the request before replying, including on
//! refusal and reply loss. No in-memory substitute for the HTTP client.
use super::*;
use crate::execution::tests::GITHUB_SECRET;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

pub(super) const VIEW: &str = "read-only-test-grant";
pub(super) const WRITE: &str = "send-test-grant";
const TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Server {
    runtime: TcpListener,
    api: TcpListener,
}

pub(super) struct Request {
    socket: TcpStream,
    headers: HashMap<String, String>,
    body: Value,
}

pub(super) fn serve(script: impl FnOnce(Server) + Send + 'static) -> (Arc<View>, thread::JoinHandle<()>) {
    let listen = || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        listener
    };
    let server = Server { runtime: listen(), api: listen() };
    let view =
        loopback(&account(), SID, server.runtime.local_addr().unwrap().port(), server.api.local_addr().unwrap().port())
            .unwrap();
    (view, thread::spawn(move || script(server)))
}

impl Request {
    pub(super) fn reply(mut self, code: u16, body: Value) {
        let body = body.to_string();
        write!(self.socket, "HTTP/1.1 {code} Fixture\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }

    pub(super) fn ok(self, body: Value) {
        self.reply(200, body)
    }

    pub(super) fn redirect(mut self, port: u16) {
        write!(self.socket, "HTTP/1.1 307 Redirect\r\nLocation: http://127.0.0.1:{port}/never\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
    }
}

pub(super) fn presence() -> Value {
    json!({"session_id":SID,"source":"local","runtime":"serverless","live":false,"busy":false,"pending_delivery":false})
}

pub(super) fn exchange(provider: &str, grant: &str) -> Value {
    let slots = if grant == VIEW { json!([]) } else { json!([provider]) };
    json!({"tenant_id":TENANT,"provider":provider,"grant":grant,"expires_in":3600,
        "imported_providers":0,"stored_providers":slots})
}

pub(super) fn unchanged() -> Value {
    let mut snapshot = ready();
    snapshot.as_object_mut().unwrap().remove("history");
    snapshot
}

impl Server {
    fn next(&self, method: &str, path: &str) -> Request {
        let api = path.starts_with("/v1/mobile/sessions/") || path == "/v1/cloud/execution";
        let turn = path == "/v1/mobile/native-turn";
        let deadline = Instant::now() + TIMEOUT;
        let mut socket = loop {
            if let Ok((socket, _)) = self.runtime.accept() {
                assert!(!api, "unexpected runtime request");
                break socket;
            }
            if let Ok((socket, _)) = self.api.accept() {
                assert!(api, "unexpected relay request");
                break socket;
            }
            assert!(Instant::now() < deadline, "missing {path}");
            thread::sleep(Duration::from_millis(1));
        };
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut input = BufReader::new(&mut socket);
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        assert_eq!(line, format!("{method} {path} HTTP/1.1\r\n"));
        let mut headers = HashMap::new();
        loop {
            line.clear();
            assert_ne!(input.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.split_once(':').unwrap();
            assert!(headers.insert(key.to_lowercase(), value.trim().to_owned()).is_none());
        }
        assert!(headers["cache-control"].contains("no-store"));
        assert!(!headers.values().any(|v| v.contains(GITHUB_SECRET)));
        assert_eq!(headers.contains_key("x-jcode-capabilities"), turn);
        assert!(!headers.contains_key("cookie"));
        assert_eq!(
            headers.get("authorization").map(String::as_str),
            (api || turn).then_some("Bearer synthetic-mobile-key")
        );
        assert_eq!(headers.contains_key("x-jcode-tenant-grant"), turn || path.ends_with("/continuity"));
        assert_eq!(headers.contains_key("x-jcode-turn-id"), turn);
        for key in ["x-jcode-phone-tool-intents", "x-jcode-phone-tool-metrics"] {
            assert_eq!(headers.get(key).map(String::as_str),
                (method == "GET" && path.ends_with("/continuity")).then_some("1"));
        }
        let size = headers.get("content-length").map_or(0, |v| v.parse::<usize>().unwrap());
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes).unwrap();
        let body: Value = if size == 0 { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
        assert_eq!(body.is_null(), method == "GET");
        assert!(turn || !body.to_string().contains(GITHUB_SECRET));
        Request { socket, headers, body }
    }

    pub(super) fn relay(&self) -> Request {
        self.next("GET", &format!("/v1/mobile/sessions/{SID}?metadata=1&limit=1&after_seq=-1"))
    }

    pub(super) fn health(&self) -> Request {
        self.next("GET", "/health")
    }

    pub(super) fn discovery(&self) -> Request {
        self.next("GET", "/v1/cloud/execution")
    }

    pub(super) fn auth(&self, provider: &str) -> Request {
        let req = self.next("POST", "/v1/auth/exchange");
        assert_eq!(req.body, json!({"account_token":TOKEN,"provider":provider,"credentials":{}}));
        req
    }

    pub(super) fn get(&self, grant: &str, known: Option<&str>) -> Request {
        let req = self.next("GET", &format!("/v1/sessions/{SID}/continuity"));
        assert_eq!(req.headers["x-jcode-tenant-grant"], grant);
        assert_eq!(req.headers["x-jcode-continuity-view"], "mobile");
        assert_eq!(req.headers.get("x-jcode-continuity-known").map(String::as_str), known);
        req
    }

    pub(super) fn open(&self, snapshot: Value) {
        let mut row = presence();
        row["live"] = true.into();
        row["busy"] = true.into();
        row["pending_delivery"] = true.into();
        self.relay().ok(json!({"session":row}));
        self.health().ok(json!({"ok":true,"capabilities":[CAPABILITY]}));
        self.auth("anthropic").ok(exchange("anthropic", VIEW));
        self.get(VIEW, None).ok(snapshot);
    }

    pub(super) fn enroll(&self) {
        self.discovery().ok(json!({"enabled":true}));
        self.health().ok(json!({"ok":true,"capabilities":[CAPABILITY]}));
    }

    pub(super) fn check(&self) -> Request {
        self.enroll();
        self.auth("openai").ok(exchange("openai", WRITE));
        self.get(WRITE, Some(CURSOR))
    }

    pub(super) fn prepare(&self) {
        self.check().ok(unchanged());
        self.relay().ok(json!({"session":presence()}));
    }

    pub(super) fn post(&self, content: &str) -> (Request, String) {
        self.turn(content, false)
    }

    pub(super) fn turn(&self, content: &str, linked: bool) -> (Request, String) {
        let req = self.next("POST", "/v1/mobile/native-turn");
        assert_eq!(req.headers["x-jcode-tenant-grant"], WRITE);
        assert_eq!(req.headers["cache-control"], "no-store");
        let request = json!({"session_id":SID,"revision":REV,"content":content});
        if linked {
            assert_eq!(req.headers["x-jcode-capabilities"], "native.continuity.v1,sandbox.github.v1");
            assert_eq!(req.body, json!({
                "github":{"token":GITHUB_SECRET,"login":"fixture-user","id":12345}, "request":request
            }));
        } else {
            assert_eq!(req.headers["x-jcode-capabilities"], CAPABILITY);
            assert_eq!(req.body, request);
        }
        let turn = req.headers["x-jcode-turn-id"].clone();
        assert!(valid_uuid(&turn) && turn != REV);
        (req, turn)
    }
}

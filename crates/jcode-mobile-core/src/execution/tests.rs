//! Real TCP + ureq + the pinned SDK, with no remote service, credential store,
//! SSH server, or sandbox. Any unplanned request (including a replay) fails.
use super::*;
use crate::{Config, Connection, ConnectionOutput, ConnectionPhase, Request};
use jcode_sdk::api::TurnStopReason;
use jcode_sdk::{ApiEvent as E, ApiRequest as A, EventStream};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};

mod environments;
mod fork;
mod github;
mod handoff;
mod health;
mod serving;
mod turn_start;
mod rejections;
mod uploads;

const SID: &str = "session_exec-seal_1234567890123_ab";
const OTHER: &str = "session_exec-frog_1234567890123_cd";
const TOKEN: &str = "test-mobile-token";
const PRIVATE: &str = "private-worker-error";
const WAIT: Duration = Duration::from_secs(8);
pub(super) const GITHUB_SECRET: &str = "synthetic-sandbox-secret";

pub(super) fn synthetic_github() -> crate::github::Login {
    crate::github::Login { token: GITHUB_SECRET.into(), login: "fixture-user".into(), id: 12345 }
}

fn account() -> Account {
    Account { given_name: None, name: None, email: None, api_key: TOKEN.into(), api_base: DEFAULT_API_BASE.into() }
}

fn config(port: u16) -> Config {
    let mut config = Config::cloud(account());
    config.gateway_loopback = Some(port);
    config.max_reconnect_attempts = Some(0);
    config
}

fn local(port: u16) -> Gateway {
    Gateway::for_connection(&config(port))
}

fn sdk(port: u16) -> JcodeClient {
    let (client, renew) = local(port)
        .connect(
            &account(),
            &|phase| {
                assert_eq!(phase, "Connecting to serverless…");
            },
            &|| false,
        )
        .unwrap();
    assert!(renew.renew_at > Instant::now());
    client
}

struct Server(TcpListener);
struct Http {
    socket: TcpStream,
    path: String,
    headers: HashMap<String, String>,
    body: Value,
    bytes: Vec<u8>,
}

fn fixture(script: impl FnOnce(Server) + Send + 'static) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    (port, thread::spawn(move || script(Server(listener))))
}

impl Server {
    fn next(&self) -> Http {
        self.next_request(false)
    }

    fn next_request(&self, linked: bool) -> Http {
        self.read_request(linked, false)
    }

    fn read_request(&self, linked: bool, handoff: bool) -> Http {
        let deadline = Instant::now() + WAIT;
        let mut socket = loop {
            if let Ok((socket, _)) = self.0.accept() {
                break socket;
            }
            assert!(Instant::now() < deadline, "gateway request missing");
            thread::sleep(Duration::from_millis(2));
        };
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut first = line.split_whitespace();
        let method = first.next().unwrap().to_string();
        let path = first.next().unwrap().to_string();
        let mut headers = HashMap::new();
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (key, val) = line.split_once(':').unwrap();
            assert!(headers.insert(key.to_lowercase(), val.trim().to_owned()).is_none());
        }
        let length = headers.get("content-length").map_or(0, |n| n.parse().unwrap());
        let mut bytes = vec![0u8; length];
        reader.read_exact(&mut bytes).unwrap();
        let mut body: Value = if length == 0 { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
        assert!(!path.contains(GITHUB_SECRET) && !headers.values().any(|v| v.contains(GITHUB_SECRET)));
        if linked {
            assert_eq!(path, "/v1/mobile/turn");
            assert_eq!(headers["cache-control"], "no-store");
            assert_eq!(body.as_object().unwrap().len(), 2);
            assert_eq!(body["github"], json!({"token":GITHUB_SECRET,"login":"fixture-user","id":12345}));
            body = body["request"].take();
        }
        let body_text = body.to_string();
        assert!(!body_text.contains(GITHUB_SECRET));
        let streaming = matches!(path.as_str(), "/v1/mobile/turn" | "/v1/mobile/resume");
        assert_eq!(headers.contains_key("x-jcode-capabilities"), streaming);
        assert_eq!(headers.get("x-jcode-connection-protocol").map(String::as_str), streaming.then_some("2"));
        assert_eq!(headers.get("x-jcode-handoff").map(String::as_str), handoff.then_some("v1"));
        assert_eq!(headers.contains_key("x-jcode-resume"), path == "/v1/mobile/resume");
        let get = matches!(path.as_str(), "/health" | "/v1/cloud/execution") || path.ends_with("/result");
        assert_eq!(method, if get { "GET" } else { "POST" });
        assert_eq!(headers.get("x-jcode-execution-environments").map(String::as_str),
            path.ends_with("/result").then_some("1"));
        assert!(!path.contains(TOKEN) && !path.contains("connect") && !path.contains("broker"));
        assert!(body.get("id").is_none() && body.get("v").is_none(), "SDK frame leaked");
        if path != "/v1/auth/exchange" {
            assert!(!body_text.contains(TOKEN));
        }
        let grant = headers.get("x-jcode-tenant-grant");
        match path.as_str() {
            "/health" | "/v1/auth/exchange" | "/v1/cloud/execution" => assert!(grant.is_none()),
            "/v1/mobile/cloud" | "/v1/mobile/turn" | "/v1/mobile/resume" => assert!(grant.is_some()),
            p if p.starts_with(&format!("/v1/sessions/{SID}/turns/")) => assert!(grant.is_some()),
            _ => panic!("unplanned gateway route"),
        }
        if streaming {
            assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
            assert_eq!(headers["x-jcode-stream-turn"], "1");
            let caps = if body["content"] == "preview loopback" {
                "turns.v1,turns.recovery.v1,inline_html.v1"
            } else { "turns.v1,turns.recovery.v1" };
            let suffix = if linked { ",sandbox.github.v1" } else if handoff { ",handoff.mobile.v1" } else { "" };
            assert_eq!(headers["x-jcode-capabilities"], format!("{caps}{suffix}"));
            assert_eq!(headers.contains_key("cache-control"), linked);
            assert_eq!(uuid::Uuid::parse_str(&headers["x-jcode-turn-id"]).unwrap().get_version_num(), 4);
            assert_eq!(body["req"], "send_message");
            assert_eq!(body["session_id"], SID);
        } else if path == "/v1/cloud/execution" {
            assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
        } else {
            assert!(!headers.contains_key("authorization"));
        }
        Http { socket, path, headers, body, bytes }
    }

    fn expect(&self, path: &str) -> Http {
        let req = self.next();
        assert_eq!(req.path, path);
        req
    }

    fn auth(&self, provider: &str) -> Http {
        let req = self.expect("/v1/auth/exchange");
        assert_eq!(req.body, json!({"account_token":TOKEN,"provider":provider,"credentials":{}}));
        req
    }

    fn login(&self) {
        self.expect("/health").ok(json!({"ok":true,"capabilities":REQUIRED}));
        self.auth("anthropic").ok(grant("anthropic"));
    }

    fn rpc(&self, op: &str) -> Http {
        let req = self.expect("/v1/mobile/cloud");
        assert_eq!(req.body["req"], op);
        assert_eq!(req.headers["x-jcode-tenant-grant"], "grant-anthropic");
        req
    }

    fn attach(&self, active: Option<&str>) {
        let req = self.rpc("attach_session");
        assert_eq!(req.body["session_id"], SID);
        req.ok(json!({"event": attached(), "provider":"anthropic", "active_turn_id":active}));
    }

    fn resume(&self) {
        self.login();
        self.attach(None);
        self.rpc("get_runtime_info").event(runtime());
        for _ in 0..3 {
            let rpc = self.expect("/v1/mobile/cloud");
            let event = match rpc.body["req"].as_str().unwrap() {
                "get_history" => history(SID, "initial"),
                "list_models" => json!({"ev":"models", "session_id":SID, "models":["claude"]}),
                "list_sessions" => json!({"ev":"sessions", "sessions":[{"session_id":SID, "status":"idle"}]}),
                _ => panic!("unexpected metadata action"),
            };
            rpc.event(event);
        }
    }
}

fn grant(provider: &str) -> Value {
    json!({"tenant_id":"owner", "provider":provider, "grant":format!("grant-{provider}"),
        "expires_in":3600, "imported_providers":0, "stored_providers":["anthropic", "openai", "openai:named"]})
}

fn attached() -> Value {
    json!({"ev":"attached", "session":{"session_id":SID, "status":"idle"}})
}

fn runtime() -> Value {
    json!({"ev":"runtime_info", "session_id":SID, "provider":"serverless", "model":"claude", "routes":[]})
}

fn history(id: &str, text: &str) -> Value {
    json!({"ev":"history", "session_id":id, "messages":[{"role":"assistant","content":text}]})
}

impl Http {
    fn respond(mut self, status: u16, body: Value) {
        let body = body.to_string();
        write!(self.socket, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }
    fn ok(self, body: Value) {
        self.respond(200, body);
    }
    fn event(self, event: Value) {
        self.ok(json!({"event":event,"provider":"anthropic"}));
    }
    fn stream(&mut self) {
        write!(self.socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n: keepalive\n\n").unwrap();
    }
    fn sse(&mut self, payload: Value) {
        write!(self.socket, "data: {payload}\n\n").unwrap();
        self.socket.flush().unwrap();
    }
    fn end(&mut self, status: &str, body: String) {
        self.sse(json!({"type":"end", "status":status, "body":body}));
    }
}

fn next(events: &EventStream) -> E {
    events.next_timeout(WAIT).expect("gateway event missing")
}

fn done(events: &EventStream) {
    assert!(matches!(next(events), E::TurnDone { session_id, .. } if session_id == SID));
}

fn sandbox_event(active: bool) -> E {
    E::RuntimeCommandResult {
        session_id: SID.into(),
        command: jcode_sdk::RuntimeCommand::Info,
        message: Default::default(),
        data: json!({"mobile_sandbox_active": active}),
    }
}

fn prepared(port: u16) -> CloudPreparation {
    let (slot, worker) = CloudPreparation::start(&config(port), &account()).unwrap();
    worker.join().unwrap();
    assert!(slot.ready.lock().unwrap().is_some());
    slot
}

#[test]
fn prepared_create_still_discovers_and_verifies_runtime_without_a_second_login() {
    let (gate, go) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        s.login();
        // No speculative session. The next request must be live discovery.
        go.recv_timeout(WAIT).unwrap();
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        let create = s.rpc("create_session");
        assert_eq!(create.body["working_dir"], "/projects/test");
        create.ok(json!({"event":attached(), "execution_environments":[
            {"kind":"device", "name":"xps14", "state":"busy"}
        ]}));
        let mut wrong = runtime();
        wrong["provider"] = json!("local");
        s.rpc("get_runtime_info").event(wrong);
    });
    let mut cfg = config(port);
    let slot = prepared(port);
    cfg.prepared = Some(slot.clone());
    cfg.working_dir = Some("/projects/test".into());
    gate.send(()).unwrap();
    let (connection, rx) = Connection::start_with_channel(cfg, None);
    connection.send(|id| Request::Message { id, content: "must stay local".into() });
    loop {
        match rx.recv_timeout(WAIT).unwrap() {
            ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                assert!(reason.contains("No mobile prompt was sent"));
                break;
            }
            ConnectionOutput::Phase(ConnectionPhase::Connected) | ConnectionOutput::Event(E::Attached { .. })
            | ConnectionOutput::ExecutionEnvironments { .. } | ConnectionOutput::ServingRoute { .. } =>
                panic!("unverified runtime was published"),
            _ => {}
        }
    }
    assert!(slot.take(&account()).is_none(), "one grant cannot attach two tabs");
    server.join().unwrap();
}

#[test]
fn preflight_is_bound_to_a_single_account_origin_and_short_lifetime() {
    let custom = Account { api_base: "https://custom.invalid".into(), ..account() };
    assert!(Config::cloud(custom.clone()).prepare_cloud().is_none());
    let mut persistent = Config::cloud(account());
    persistent.workspace = crate::Workspace::Persistent;
    assert!(persistent.prepare_cloud().is_none());
    let (port, server) = fixture(|s| {
        for _ in 0..4 {
            s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
            s.login();
        }
    });
    assert!(prepared(port).take(&custom).is_none());
    assert!(prepared(port).take(&Account { api_key: "different".into(), ..account() }).is_none());
    let mut stale = prepared(port);
    stale.started -= Duration::from_secs(91);
    assert!(stale.take(&account()).is_none());
    let slot = prepared(port);
    assert!(!format!("{slot:?}").contains(TOKEN));
    assert!(slot.clone().take(&account()).is_some());
    assert!(slot.take(&account()).is_none());
    server.join().unwrap();
}

#[test]
fn dropping_the_login_during_preflight_prevents_exchange() {
    let (reached, pending) = std::sync::mpsc::channel();
    let (release, hold) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        let health = s.expect("/health");
        reached.send(()).unwrap();
        hold.recv_timeout(WAIT).unwrap();
        health.ok(json!({"ok":true, "capabilities":REQUIRED}));
        // The next request belongs to an independent foreground probe.
        s.expect("/health").ok(json!({"ok":true, "capabilities":REQUIRED}));
    });
    let (slot, worker) = CloudPreparation::start(&config(port), &account()).unwrap();
    pending.recv_timeout(WAIT).unwrap();
    assert!(slot.take(&account()).is_none(), "miss must not wait for health");
    drop(slot);
    release.send(()).unwrap();
    worker.join().unwrap();
    local(port).health().unwrap();
    server.join().unwrap();
}

#[test]
fn direct_loopback_catalog_create_history_model_and_stream_without_sandbox() {
    let (port, server) = fixture(|s| {
        s.login();
        s.rpc("list_sessions").event(json!({"ev":"sessions", "sessions":[
            {"session_id":OTHER,"status":"idle"}, {"session_id":"session_old_vm", "status":"idle"}]}));
        let create = s.rpc("create_session");
        assert_eq!(create.body, json!({"req":"create_session"}));
        create.event(attached());
        s.rpc("get_runtime_info").event(runtime());
        s.rpc("get_history").event(history(SID, "previous"));
        let rename = s.rpc("rename_session");
        assert_eq!(rename.body["title"], "a title");
        rename.event(json!({"ev":"session_renamed","session_id":SID,"title":"a title","display_title":"a title"}));
        s.rpc("fork_session").event(json!({"ev":"session_forked","session":{"session_id":OTHER,"status":"idle"}}));
        s.rpc("clear").event(json!({"ev":"ok"}));
        s.rpc("set_reasoning_effort").event(json!({"ev":"ok"}));
        let model = s.rpc("set_model");
        assert_eq!(model.body["model"], "openai:gpt");
        model.ok(json!({"event":{"ev":"ok"}, "provider":"openai"}));
        let peek = s.rpc("peek_session");
        assert_eq!(peek.body["limit"], 24);
        peek.ok(json!({"event":history(OTHER, "peeked"), "provider":"anthropic", "active_turn_id":"not-ours"}));
        s.auth("openai").ok(grant("openai"));
        let mut post = s.expect("/v1/mobile/turn");
        assert_eq!(post.headers["x-jcode-tenant-grant"], "grant-openai");
        assert_eq!(post.body["images"], json!([["image/png", "AQID"]]));
        assert_eq!(post.body["content"], "first");
        let tid = post.headers["x-jcode-turn-id"].clone();
        post.stream();
        post.sse(json!({"type":"progress", "text":"not a second copy", "input_tokens":22,"output_tokens":3,
            "vault_sync_requested":true,"served_account":PRIVATE, "events":[
                {"kind":"reasoning","text":"plan"}, {"kind":"reasoning_done","duration_secs":1.25},
                {"kind":"tool_start","id":"a","name":"todo"}, {"kind":"tool_input","delta":"{}"},
                {"kind":"tool_exec","id":"a"}, {"kind":"tool_done","id":"a","output":"ok"},
                {"kind":"todos","payload":"{\"todos\":[],\"plan\":{}}"}]}));
        // Hold the response open until the phone injects a second prompt.
        let interrupt = s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/interleave"));
        assert_eq!(
            interrupt.body,
            json!({"content":"second", "client_id":"ios-1", "display_role":"user", "images":[["image/jpeg","AQ=="]]})
        );
        assert_eq!(interrupt.headers["x-jcode-tenant-grant"], "grant-openai");
        interrupt.respond(202, json!({"queued":true}));
        post.sse(json!({"type":"progress","text":"Hello", "events":[
            {"kind":"interleaved","content":"second","display_role":"user","client_ids":["ios-1"]},
            {"kind":"text","text":"Hello"}]}));
        post.end("200 OK", json!({"session_id":SID,"tenant_id":"owner","response":"Hello!"}).to_string());
    });
    let client = sdk(port);
    assert!(client.supports("soft_interrupt_ids"));
    client.ping().unwrap();
    assert_eq!(client.list_sessions().unwrap().len(), 1);
    let events = client.events(Some(SID));
    assert_eq!(client.create_session(None).unwrap().session_id, SID);
    let frame = client.request(A::GetRuntimeInfo { session_id: SID.into() }).unwrap();
    crate::connection::require_serverless(&frame.event, SID).unwrap();
    assert_eq!(client.get_history(SID).unwrap()[0].content, "previous");
    client.rename_session(SID, Some("a title".into())).unwrap();
    assert!(matches!(next(&events), E::SessionRenamed { .. }));
    assert_eq!(client.fork_session(SID).unwrap().session_id, OTHER);
    client.clear(SID).unwrap();
    assert!(matches!(next(&events), E::History { messages, .. } if messages.is_empty()));
    client.set_reasoning_effort(SID, "high").unwrap();
    client.set_model(SID, "openai:gpt").unwrap();
    assert_eq!(client.peek_session(OTHER, Some(24)).unwrap()[0].content, "peeked");
    client.send_message(SID, "first", vec![("image/png".into(), "AQID".into())], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert!(matches!(next(&events), E::ReasoningDelta { text, .. } if text == "plan"));
    assert!(matches!(next(&events), E::ReasoningDone { duration_secs: Some(1.25), .. }));
    assert!(matches!(next(&events), E::ToolStart { name, .. } if name == "todo"));
    assert!(matches!(next(&events), E::ToolInputDelta { call_id, delta, .. } if call_id == "a" && delta == "{}"));
    assert!(matches!(next(&events), E::ToolExec { name, .. } if name == "todo"));
    assert!(matches!(next(&events), E::ToolDone { name, output, .. } if name == "todo" && output == "ok"));
    assert!(matches!(next(&events), E::TodoState { .. }));
    assert!(matches!(next(&events), E::TokenUsage { input: 22, output: 3, .. }));
    client
        .soft_interrupt_with_id(SID, "second", vec![("image/jpeg".into(), "AQ==".into())], false, Some("ios-1"))
        .unwrap();
    assert!(matches!(next(&events), E::SoftInterruptInjected { client_ids, .. } if client_ids == ["ios-1"]));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "Hello"));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "!"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    server.join().unwrap();
}

#[test]
fn direct_loopback_sandbox_only_projects_fresh_machine_changes_without_losing_content() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.sse(json!({"type":"progress", "seq":1, "events":[
            {"kind":"tool_start","id":"a","name":"sandbox"},
            {"kind":"tool_done","id":"a","output":"sandbox"}
        ]}));
        post.sse(json!({"type":"progress", "seq":2, "execution_machine":"sandbox"}));
        post.sse(json!({"type":"progress", "seq":5, "events":[{"kind":"retrying","attempt":1,"max":2}]}));
        // Missing, stale and duplicate metadata must not undo the selection.
        post.sse(json!({"type":"progress", "seq":4, "execution_machine":"", "input_tokens":9,"output_tokens":3}));
        post.sse(json!({"type":"progress", "seq":5, "execution_machine":PRIVATE, "events":[{"kind":"text","text":"a"}]}));
        post.sse(json!({"type":"progress", "seq":6, "execution_machine":PRIVATE}));
        post.sse(json!({"type":"progress", "seq":7, "execution_machine":"SANDBOX"}));
        post.sse(json!({"type":"progress", "seq":8, "execution_machine":"sandbox "}));
        post.sse(json!({"type":"progress", "seq":9, "execution_machine":"sandbox"}));
        post.sse(json!({"type":"progress", "seq":10, "execution_machine":{"name":PRIVATE},
            "events":[{"kind":"text","text":"b"}]}));
        post.sse(json!({"type":"progress", "seq":"invalid", "execution_machine":"sandbox",
            "events":[{"kind":"text","text":"c"}]}));
        post.sse(json!({"type":"progress", "seq":11, "execution_machine":"sandbox"}));
        post.sse(json!({"type":"progress", "seq":12, "execution_machine":"sandbox"}));
        post.sse(json!({"type":"progress", "seq":13, "execution_machine":""}));
        post.end("200 OK", json!({"session_id":SID,"response":"abc"}).to_string());
        // A new turn starts its own sequence. Older unnumbered frames still
        // carry display updates in stream order, not via transcript text.
        let mut second = s.expect("/v1/mobile/turn");
        second.stream();
        second.sse(json!({"type":"progress", "seq":1, "execution_machine":"sandbox"}));
        second.sse(json!({"type":"progress", "execution_machine":null, "text":"sandbox"}));
        second.end("200 OK", json!({"session_id":SID,"response":"sandbox"}).to_string());
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "sandbox", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert!(matches!(next(&events), E::ToolStart { .. }));
    assert!(matches!(next(&events), E::ToolDone { .. }));
    assert_eq!(next(&events), sandbox_event(true));
    assert!(matches!(next(&events), E::ConnectionPhase { phase, .. } if phase == "retrying (1/2)"));
    assert!(matches!(next(&events), E::TokenUsage { input: 9, output: 3, .. }));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "a"));
    assert_eq!(next(&events), sandbox_event(false));
    assert_eq!(next(&events), sandbox_event(true));
    assert_eq!(next(&events), sandbox_event(false));
    for part in ["b", "c"] {
        assert!(matches!(next(&events), E::TextDelta { text, .. } if text == part));
    }
    assert_eq!(next(&events), sandbox_event(true));
    assert_eq!(next(&events), sandbox_event(false));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    client.send_message(SID, "next", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert_eq!(next(&events), sandbox_event(true));
    assert_eq!(next(&events), sandbox_event(false));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "sandbox"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    server.join().unwrap();
}

#[test]
fn direct_loopback_video_receipt_fetches_only_this_turns_clip_without_replacing_chat() {
    let clip = crate::SessionImage::new("video/mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec());
    let (mime, data) = clip.wire();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.sse(json!({"type":"progress","events":[
            {"kind":"tool_start","id":"clip","name":"read"},
            {"kind":"tool_done","id":"clip","output":"Video: demo.mp4 (video/mp4)"},
            {"kind":"tool_start","id":"failed","name":"read"},
            {"kind":"tool_done","id":"failed","output":"Video: bad.mp4 (video/mp4)","is_error":true}
        ]}));
        post.end("200 OK", json!({"session_id":SID,"response":"Watch this."}).to_string());
        let peek = s.rpc("peek_session");
        assert_eq!(peek.body["session_id"], SID);
        assert_eq!(peek.body["limit"], 100);
        let image = |id: &str, kind: &str| json!({
            "media_type":kind, "data":data, "source":{"kind":"tool_result","tool_name":"read"},
            "anchor":{"kind":"tool_call","id":id}
        });
        let mut snapshot = history(SID, "old unrelated text");
        snapshot["images"] = json!([image("old", &mime), image("clip", &mime),
                                   image("clip", "image/png"), image("failed", &mime)]);
        peek.event(snapshot);
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "show clip", vec![], None).unwrap();
    let mut state = crate::SessionState::default();
    state.session_id = Some(SID.into());
    loop {
        let event = next(&events);
        let ended = matches!(event, E::TurnDone { .. });
        state.apply(ConnectionOutput::Event(event));
        if ended { break; }
    }
    let event = next(&events);
    assert!(matches!(&event, E::SidePaneImages { images, .. } if images.len() == 1));
    let before = state.transcript.clone();
    state.apply(ConnectionOutput::Event(event));
    assert_eq!(state.transcript, before);
    let row = state.transcript.iter().find(|e| e.tool_calls.iter().any(|t| t.id == "clip")).unwrap();
    assert_eq!(state.images_for(row.id), [clip]);
    assert_eq!(state.transcript.last().unwrap().text, "Watch this.");
    server.join().unwrap();
}

#[test]
fn direct_loopback_inline_html_from_hello_through_sse_to_chat() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        assert_eq!(post.body["content"], "preview loopback");
        post.stream();
        post.sse(json!({"type":"progress", "text":"", "events":[
            {"kind":"tool_start", "id":"diagram", "name":"inline_html"},
            {"kind":"tool_input", "id":"diagram", "delta":json!({"title":"Form", "html":"<button>XPS</button>"}).to_string()},
            {"kind":"tool_exec", "id":"diagram"},
            {"kind":"tool_done", "id":"diagram", "output":crate::inline_html::RECEIPT}
        ]}));
        post.end("200 OK", json!({"session_id":SID,"tenant_id":"owner","response":"Complete"}).to_string());
    });
    let gateway = local(port);
    let auth = gateway.authorized(&account(), &|| false).unwrap();
    let client = JcodeClient::connect_with(
        Box::new(direct::Direct::new(gateway, TOKEN.into(), auth)),
        ConnectOptions { supports_inline_html:true, ensure_runtime:false, ..Default::default() },
    ).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "preview loopback", vec![], None).unwrap();
    let mut state = crate::SessionState::default();
    state.session_id = Some(SID.into());
    loop {
        let event = next(&events);
        if matches!(event, E::TurnDone { .. }) { break }
        state.apply(ConnectionOutput::Event(event));
    }
    server.join().unwrap();
    let cards: Vec<_> = state.transcript.iter().flat_map(|e| &e.tool_calls)
        .filter_map(crate::ToolCall::inline_document).collect();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].html, "<button>XPS</button>");
}

#[test]
fn direct_loopback_dropped_stream_recovers_only_the_same_result_once() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        let tid = post.headers["x-jcode-turn-id"].clone();
        post.stream();
        post.sse(json!({"type":"progress", "seq":3, "execution_machine":"sandbox",
            "events":[{"kind":"text","text":"a"}]}));
        write!(post.socket, "data: {{\"type\":").unwrap();
        drop(post);
        let lookup = format!("/v1/sessions/{SID}/turns/{tid}/result");
        // The older snapshot has new text. The newer one has only a machine change.
        for seq in [2, 4] {
            s.expect(&lookup).respond(202, json!({"seq":seq,"execution_machine":"",
                "events":[{"kind":"text","text":"a"},{"kind":"text","text":"b"}]}));
        }
        s.expect(&lookup).ok(json!({"session_id":SID, "turn_id":tid,"response":"abc"}));
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "do once", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert_eq!(next(&events), sandbox_event(true));
    for part in ["a", "b"] {
        assert!(matches!(next(&events), E::TextDelta { text, .. } if text == part));
    }
    assert_eq!(next(&events), sandbox_event(false));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "c"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    server.join().unwrap();
}

#[test]
fn direct_loopback_drop_and_reattach_active_turn_with_stop() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        let mut post = s.expect("/v1/mobile/turn");
        let tid = post.headers["x-jcode-turn-id"].clone();
        post.stream();
        post.sse(json!({"type":"progress", "text":"partial"}));
        // Dropping the SDK must not send a Stop, fork, or another turn POST.
        s.login();
        s.attach(Some(&tid));
        let prefix = format!("/v1/sessions/{SID}/turns/{tid}");
        s.expect(&format!("{prefix}/result")).respond(202, json!({"seq":1,"execution_machine":"sandbox","text":"partial"}));
        s.expect(&format!("{prefix}/cancel")).respond(202, json!({"cancelled":true}));
        s.expect(&format!("{prefix}/result")).respond(404, json!({"error":PRIVATE}));
        drop(post);
    });
    let first = sdk(port);
    let old = first.events(Some(SID));
    first.attach_session(SID).unwrap();
    first.send_message(SID, "go", vec![], None).unwrap();
    assert!(matches!(next(&old), E::MessageAccepted { .. }));
    assert!(matches!(next(&old), E::TextDelta { .. }));
    drop(first);
    assert!(old.next_timeout(Duration::from_secs(1)).is_none());
    let second = sdk(port);
    let events = second.events(Some(SID));
    assert_eq!(second.attach_session(SID).unwrap().status, "running");
    assert_eq!(next(&events), sandbox_event(true));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "partial"));
    second.cancel(SID).unwrap();
    assert!(matches!(next(&events), E::TurnStopped { reason: TurnStopReason::Interrupted, .. }));
    done(&events);
    assert!(second.cancel(SID).is_err());
    server.join().unwrap();
}

#[test]
fn direct_loopback_errors_redact_bodies_and_unsupported_actions_never_succeed() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        s.rpc("compact").event(json!({"ev":"error","code":"unknown_request","message":PRIVATE}));
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.end("502 Bad Gateway", PRIVATE.into());
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.end("200 OK", json!({"session_id":OTHER, "response":PRIVATE}).to_string());
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    assert!(client.cancel_soft_interrupts(SID).is_err());
    assert!(client.peek_session("session_exec-../../invalid", Some(24)).is_err());
    assert!(matches!(
        client.request(A::SetApiKey { provider: "openai".into(), api_key: PRIVATE.into() }).unwrap().event,
        E::Error { .. }
    ));
    assert!(!client.compact(SID).unwrap_err().message.contains(PRIVATE));
    for _ in 0..2 {
        client.send_message(SID, "hi", vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        assert!(matches!(next(&events), E::Error { message, .. } if !message.contains(PRIVATE)));
        done(&events);
    }
    server.join().unwrap();
}

#[test]
fn direct_loopback_capabilities_origin_and_default_slot_checks_fail_closed() {
    let production = Gateway::for_connection(&Config::cloud(account()));
    assert_eq!(production.url("/health"), "https://runtime.jcode.sh/health");
    assert!(production.agent.config().https_only());
    assert!(production.agent.config().proxy().is_none());
    assert_eq!(production.agent.config().max_redirects(), 0);
    let custom = Account { api_base: "https://example.invalid".into(), ..account() };
    assert!(!production.enabled(&custom).unwrap());
    assert!(production.connect(&custom, &|_| panic!(), &|| false).is_err());
    assert!(matches!(
        local(1).connect(&account(), &|_| panic!(), &|| true),
        Err(Error { kind: ErrorKind::Cancelled, .. })
    ));
    let (port, server) = fixture(|s| {
        for missing in REQUIRED {
            let capabilities: Vec<_> = REQUIRED.iter().filter(|c| c != &missing).collect();
            s.expect("/health").ok(json!({"ok":true,"capabilities":capabilities}));
        }
        let mut redirect = s.expect("/health");
        write!(redirect.socket, "HTTP/1.1 307 Temporary Redirect\r\nLocation: /broker\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        for (name, value) in [
            ("expires_in", json!(30)),
            ("stored_providers", json!(["openai:work"])),
            ("imported_providers", json!(1)),
            ("grant", json!("bad\r\nvalue")),
            ("provider", json!("other")),
        ] {
            let mut reply = grant("anthropic");
            reply[name] = value;
            s.auth("anthropic").ok(reply);
        }
        let mut only_openai = grant("anthropic");
        only_openai["stored_providers"] = json!(["openai"]);
        s.auth("anthropic").ok(only_openai.clone());
        let mut other = grant("openai");
        other["tenant_id"] = json!("wrong-owner");
        s.auth("openai").ok(other);
        s.auth("anthropic").ok(only_openai);
        s.auth("openai").ok(grant("openai"));
    });
    for _ in REQUIRED {
        assert!(local(port).connect(&account(), &|_| {}, &|| false).is_err());
    }
    assert!(local(port).health().is_err());
    for _ in 0..6 {
        assert!(local(port).authorize(TOKEN, None, None).is_err());
    }
    assert!(local(port).authorize(TOKEN, None, None).unwrap().provider == Provider::Openai);
    server.join().unwrap();
}

#[test]
fn direct_loopback_mobile_connection_renders_a_turn() {
    // Same discovery, enrollment, runtime verification and command paths as
    // the phone. Only the fixed test loopback and disk cache are substituted.
    let (port, server) = fixture(|s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        s.login();
        s.rpc("create_session").event(attached());
        s.rpc("get_runtime_info").event(runtime());
        let mut seen = Vec::new();
        for _ in 0..3 {
            let rpc = s.expect("/v1/mobile/cloud");
            let op = rpc.body["req"].as_str().unwrap().to_string();
            assert!(!seen.contains(&op));
            let event = match op.as_str() {
                "get_history" => history(SID, "initial"),
                "list_models" => json!({"ev":"models", "session_id":SID,"models":["anthropic:claude"]}),
                "list_sessions" => {
                    json!({"ev":"sessions", "sessions":[{"session_id":OTHER, "status":"idle", "transcript_bytes":65536}]})
                }
                _ => panic!("unexpected metadata action"),
            };
            seen.push(op);
            rpc.event(event);
        }
        s.rpc("peek_session").event(history(OTHER, "peek"));
        s.rpc("set_model").ok(json!({"provider":"openai", "event":{"ev":"ok"}}));
        s.rpc("get_runtime_info").ok(json!({"provider":"openai", "event":runtime()}));
        s.auth("openai").ok(grant("openai"));
        let mut turn = s.expect("/v1/mobile/turn");
        assert_eq!(turn.headers["x-jcode-tenant-grant"], "grant-openai");
        assert_eq!(turn.body["content"], "hi from the phone");
        turn.stream();
        turn.sse(json!({"type":"progress", "seq":1, "execution_machine":"sandbox"}));
        turn.sse(json!({"type":"progress", "events":[{"kind":"text","text":"live response"}]}));
        turn.end("200 OK", json!({"session_id":SID,"response":"live response"}).to_string());
    });
    let (connection, rx) = Connection::start_with_channel(config(port), None);
    let mut initial = 0;
    let mut verified = false;
    let mut connected = false;
    let mut attached = false;
    let mut live = false;
    let mut state = crate::SessionState::default();
    loop {
        let output = rx.recv_timeout(WAIT).unwrap();
        state.apply(output.clone());
        match output {
            ConnectionOutput::Event(E::RuntimeInfo { provider, .. }) => {
                verified = provider.as_deref() == Some("serverless")
            }
            ConnectionOutput::Phase(ConnectionPhase::Connected) => {
                assert!(verified && attached);
                connected = true;
            }
            ConnectionOutput::Event(E::Attached { session }) => attached = session.session_id == SID,
            ConnectionOutput::Event(E::History { messages, .. }) => {
                assert!(connected && attached);
                assert_eq!(messages[0].content, "initial");
                initial += 1;
            }
            ConnectionOutput::Event(E::Sessions { .. } | E::Models { .. }) => initial += 1,
            ConnectionOutput::Event(E::TextDelta { text, .. }) => {
                assert!(!live);
                assert!(state.sandbox_active());
                live = text == "live response";
            }
            ConnectionOutput::Event(E::TurnDone { .. }) => break,
            ConnectionOutput::Phase(ConnectionPhase::Failed { .. }) | ConnectionOutput::Event(E::Error { .. }) => {
                panic!("direct connection failed")
            }
            _ => {}
        }
        if initial == 3 {
            let ticket = connection.window_history(&account(), SID, OTHER).unwrap();
            assert!(matches!(ticket.read(), Some(E::History { session_id, .. }) if session_id == OTHER));
            connection.send(|id| Request::SetModel { id, model: "openai:gpt".into() });
            connection.send(|id| Request::Message { id, content: "hi from the phone".into() });
            initial += 1;
        }
    }
    assert!(live);
    assert!(!state.sandbox_active());
    connection.stop();
    server.join().unwrap();
}

#[test]
fn missing_direct_session_is_terminal_for_resume_and_fork() {
    for fork in [false, true] {
        let (port, server) = fixture(|s| {
            s.login();
            s.rpc("attach_session").event(json!({"ev":"error","code":"unknown_session","message":PRIVATE}));
        });
        let mut config = config(port);
        config.max_reconnect_attempts = None;
        config.base_backoff = Duration::from_millis(5);
        config.fork_from = fork.then(|| SID.into());
        let (_connection, rx) = Connection::start_with_channel(config, (!fork).then(|| SID.into()));
        loop {
            match rx.recv_timeout(WAIT).unwrap() {
                ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                    assert!(reason.contains("Cloud session not found.") && !reason.contains(PRIVATE));
                    break;
                }
                ConnectionOutput::Phase(ConnectionPhase::Connected | ConnectionPhase::Reconnecting { .. }) => {
                    panic!("missing session was retried or replaced")
                }
                _ => {}
            }
        }
        server.join().unwrap();
    }
}

#[test]
fn direct_loopback_resume_retries_same_gateway_and_rejects_non_serverless_before_send() {
    let (port, server) = fixture(|s| {
        // Existing execution ids skip enrollment entirely, even on retry.
        s.expect("/health").respond(503, json!({"error":PRIVATE}));
        s.login();
        s.attach(None);
        let mut wrong = runtime();
        wrong["provider"] = json!("local");
        s.rpc("get_runtime_info").event(wrong);
    });
    let mut config = config(port);
    config.max_reconnect_attempts = Some(1);
    config.base_backoff = Duration::from_millis(5);
    let (connection, rx) = Connection::start_with_channel(config, Some(SID.into()));
    connection.send(|id| Request::Message { id, content: "must not run".into() });
    let mut retried = false;
    loop {
        match rx.recv_timeout(WAIT).unwrap() {
            ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }) => retried = true,
            ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                assert!(retried && reason.contains("No mobile prompt was sent") && !reason.contains(PRIVATE));
                break;
            }
            ConnectionOutput::Phase(ConnectionPhase::Connected)
            | ConnectionOutput::Event(E::MessageAccepted { .. }) => panic!("unverified runtime connected"),
            _ => {}
        }
    }
    server.join().unwrap();
}

#[test]
fn direct_loopback_history_joins_only_the_observed_turn_and_cancel_waits_for_terminal() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        s.rpc("get_history").ok(json!({"event": history(SID, "initial"), "active_turn_id":"remote-turn"}));
        s.expect(&format!("/v1/sessions/{SID}/turns/remote-turn/result")).ok(json!({
            "session_id": SID, "turn_id":"remote-turn", "response":"persisted"
        }));
        let mut post = s.expect("/v1/mobile/turn");
        let tid = post.headers["x-jcode-turn-id"].clone();
        post.stream();
        s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/cancel")).respond(202, json!({"cancelled":true}));
        post.end("409 Conflict", "turn execution or persistence failed: turn explicitly cancelled".into());
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    assert_eq!(client.get_history(SID).unwrap()[0].content, "initial");
    assert!(matches!(next(&events), E::SessionStatus { status, .. } if status == "running"));
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "persisted"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    client.send_message(SID, "stop me", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert!(client.soft_interrupt(SID, "urgent", true).is_err());
    client.cancel(SID).unwrap();
    assert!(matches!(next(&events), E::TurnStopped { reason: TurnStopReason::Interrupted, .. }));
    done(&events);
    server.join().unwrap();
}

#[test]
fn direct_loopback_new_chat_uses_gateway_provider_once_without_sandbox() {
    for same_tenant in [true, false] {
        let (port, server) = fixture(move |s| {
            s.login();
            let create = s.rpc("create_session");
            assert_eq!(create.body, json!({"req":"create_session"}));
            create.ok(json!({"event":attached(), "provider":"openai", "execution_environments":[]}));

            // Only CreateSession selected OpenAI. No SetModel or first attempt on Anthropic.
            let mut selected = grant("openai");
            if !same_tenant {
                selected["tenant_id"] = json!("wrong-tenant");
            }
            s.auth("openai").ok(selected);
            if same_tenant {
                let mut post = s.expect("/v1/mobile/turn");
                assert_eq!(post.headers["x-jcode-tenant-grant"], "grant-openai");
                assert_eq!(post.body, json!({"req":"send_message", "session_id":SID, "content":"hello"}));
                post.stream();
                post.sse(json!({"type":"progress", "text":"Hi"}));
                post.end(
                    "200 OK",
                    json!({"session_id":SID, "tenant_id":"owner", "response":"Hi", "execution_environments":[]})
                        .to_string(),
                );
            }

            // A read after TurnDone fences the request sequence: no replay or fallback POST.
            let check = s.expect("/v1/mobile/cloud");
            assert_eq!(check.body, json!({"req":"get_history", "session_id":SID}));
            let expected_grant = if same_tenant { "grant-openai" } else { "grant-anthropic" };
            assert_eq!(check.headers["x-jcode-tenant-grant"], expected_grant);
            check.ok(json!({"event":history(SID, "checked"), "provider":"openai"}));
        });
        let client = sdk(port);
        let events = client.events(Some(SID));
        assert_eq!(client.create_session(None).unwrap().session_id, SID);
        client.send_message(SID, "hello", vec![], None).unwrap();
        if same_tenant {
            assert!(matches!(next(&events), E::MessageAccepted { .. }));
            assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "Hi"));
            assert!(matches!(next(&events), E::TextDone { .. }));
        } else {
            assert!(matches!(next(&events), E::Error { message, .. } if message == INVALID));
        }
        done(&events);
        assert_eq!(client.get_history(SID).unwrap()[0].content, "checked");
        server.join().unwrap();
    }
}

#[test]
fn direct_loopback_only_negative_enrollment_selects_vm_and_switch_cannot_change_tenant() {
    let (port, server) = fixture(|s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":false}));
        s.expect("/v1/cloud/execution").respond(502, json!({"error":PRIVATE}));
        s.login();
        s.rpc("attach_session").ok(json!({"event":attached(),"provider":"openai"}));
        let mut other = grant("openai");
        other["tenant_id"] = json!("wrong-tenant");
        s.auth("openai").ok(other);
        s.rpc("get_history").event(history(SID, "unchanged"));
    });
    assert!(!local(port).enabled(&account()).unwrap());
    assert!(local(port).enabled(&account()).is_err());
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, "must not dispatch", vec![], None).unwrap();
    assert!(matches!(next(&events), E::Error { message, .. } if message == INVALID));
    done(&events);
    assert_eq!(client.get_history(SID).unwrap()[0].content, "unchanged");
    server.join().unwrap();
}

#[test]
fn direct_loopback_withdraws_only_the_waiting_middle_follow_up() {
    use crate::{LocalIntent, SessionImage, SessionState};

    // Pass the unanswered sockets to the test. The ordered worker cannot claim
    // the next follow-up until the test releases the current POST with a 202.
    let (wire, posts) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.resume();
        let mut turn = s.expect("/v1/mobile/turn");
        let tid = turn.headers["x-jcode-turn-id"].clone();
        turn.stream();
        turn.sse(json!({"type":"progress", "events":[{"kind":"text", "text":"working"}]}));
        let mut ids = Vec::new();
        for _ in 0..2 {
            let post = s.expect(&format!("/v1/sessions/{SID}/turns/{tid}/interleave"));
            ids.push(post.body["client_id"].clone());
            wire.send(post).unwrap();
        }
        // This ordered RPC must come next. A trailing interleave also fails the test.
        s.rpc("rename_session").event(json!({
            "ev":"session_renamed", "session_id":SID, "title":"done", "display_title":"done"
        }));
        turn.sse(json!({"type":"progress", "events":[
            {"kind":"interleaved", "display_role":"user", "client_ids":ids}
        ]}));
        turn.end("200 OK", json!({"session_id":SID, "turn_id":tid, "response":"working"}).to_string());
    });
    let (conn, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let mut state = SessionState::default();
    while state.transcript.is_empty() || state.session_list.is_empty() || state.available_models.is_empty() {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    let photo = |n| SessionImage::new("image/png", vec![n]);
    state.apply_intent(LocalIntent::UserSentMessage("begin".into()));
    state.attach_images_to_last_prompt(vec![photo(0)]);
    let original = state.transcript.last().unwrap().id;
    conn.send(|id| Request::MessageWithImages { id, content: "begin".into(), images: vec![photo(0)] });
    while !state.transcript.last().unwrap().is_streaming {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    let started = state.turn_started().unwrap();
    let [(first, id1), (middle, id2), (third, id3)] = [1, 2, 3].map(|n| {
        let images = vec![photo(n)];
        state.apply_intent(LocalIntent::UserQueuedInterrupt("again".into()));
        state.attach_images_to_last_prompt(images.clone());
        let id = conn.send(|id| Request::SoftInterruptWithImages {
            id, content: "again".into(), images, urgent: false,
        });
        state.bind_queued_interrupt(id);
        (state.transcript.last().unwrap().id, id)
    });
    assert!(id1 != id2 && id2 != id3 && id1 != id3);
    let expect_claimed = |state: &mut SessionState, entry, id, n| {
        let post = posts.recv_timeout(WAIT).unwrap();
        assert_eq!(post.body, json!({
            "content":"again", "client_id":format!("ios-{id}"), "display_role":"user", "images":[photo(n).wire()]
        }));
        assert!(!state.can_recall_now(entry, &conn));
        assert!(state.take_waiting_interrupt(entry, &conn).is_none());
        post
    };
    let held = expect_claimed(&mut state, first, id1, 1);
    let deadline = Instant::now() + WAIT;
    while !state.can_recall_now(middle, &conn) || !state.can_recall_now(third, &conn) {
        assert!(Instant::now() < deadline, "follow-ups never became withdrawable");
        for output in rx.try_iter() { state.apply(output); }
        thread::yield_now();
    }
    assert_eq!(state.take_waiting_interrupt(middle, &conn), Some(("again".into(), vec![photo(2)])));
    assert!(state.images_for(middle).is_empty() && state.transcript.iter().all(|e| e.id != middle));
    assert_eq!(state.pending_interrupts, ["again", "again"]);
    assert!(state.can_recall_now(third, &conn));
    assert!(state.is_processing && state.turn_started() == Some(started));
    held.respond(202, json!({"queued":true}));
    let last = expect_claimed(&mut state, third, id3, 3);
    // The first POST has now returned 202, but neither injection receipt has arrived.
    assert!(!state.can_recall_now(first, &conn));
    assert!(state.take_waiting_interrupt(first, &conn).is_none());
    last.respond(202, json!({"queued":true}));
    conn.send(|id| Request::RenameSession { id, title: Some("done".into()) });
    while state.is_processing { state.apply(rx.recv_timeout(WAIT).unwrap()); }
    assert!(!state.has_pending_interrupts() && state.error_banner.is_none());
    let prompts: Vec<_> = state.transcript.iter().filter(|e| e.is_prompt()).map(|e| e.id).collect();
    assert_eq!(prompts, [original, first, third]);
    for (entry, n) in [(original, 0), (first, 1), (third, 3)] {
        assert_eq!(state.images_for(entry), [photo(n)]);
    }
    conn.stop();
    server.join().unwrap();
}

#[test]
fn direct_loopback_only_an_injection_receipt_confirms_a_follow_up() {
    use crate::{LocalIntent, SessionState};
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        for id in 1..=4 {
            let mut post = s.expect("/v1/mobile/turn");
            let tid = post.headers["x-jcode-turn-id"].clone();
            let path = format!("/v1/sessions/{SID}/turns/{tid}");
            post.stream();
            let follow = s.expect(&format!("{path}/interleave"));
            assert_eq!(follow.body["client_id"], format!("ios-{id}"));
            let result = json!({"session_id":SID, "turn_id":tid, "response":"finished"});
            match id {
                1 => post.sse(json!({"type":"progress","events":[
                    {"kind":"interleaved","display_role":"user","client_ids":["ios-1"]}
                ]})),
                2 => post.sse(json!({"type":"progress","events":[
                    {"kind":"interleaved","display_role":"system","client_ids":["ios-2"]},
                    {"kind":"interleaved","client_ids":["ios-2"]},
                    {"kind":"interleaved","display_role":"user","client_ids":["other-phone"]}
                ]})),
                3 => {
                    // /result may contain only the final answer. Do not infer
                    // injection from that answer or retry a possibly seen send.
                    follow.respond(202, json!({"queued":true}));
                    drop(post);
                    s.expect(&format!("{path}/result")).ok(result);
                    continue;
                }
                _ => {
                    follow.respond(202, json!({"queued":true}));
                    post.end("409 Conflict", "turn execution or persistence failed: turn explicitly cancelled".into());
                    continue;
                }
            }
            // A terminal SSE frame can beat the control POST's 202 response.
            post.end("200 OK", result.to_string());
            follow.respond(202, json!({"queued":true}));
        }
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    let mut state = SessionState::default();
    state.apply(ConnectionOutput::Event(E::HelloOk {
        version: jcode_sdk::api::API_VERSION_MAJOR,
        server: client.server.clone(),
        capabilities: client.capabilities.clone(),
    }));
    state.apply(ConnectionOutput::Event(E::Attached { session: client.attach_session(SID).unwrap() }));
    for id in 1..=4 {
        state.apply_intent(LocalIntent::UserSentMessage("begin".into()));
        client.send_message(SID, "begin", vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        state.apply_intent(LocalIntent::UserQueuedInterrupt("again".into()));
        state.bind_queued_interrupt(id);
        let entry = state.transcript.last().unwrap().id;
        client.soft_interrupt_with_id(SID, "again", vec![], false, Some(&format!("ios-{id}"))).unwrap();
        loop {
            let event = next(&events);
            let done = matches!(event, E::TurnDone { .. });
            state.apply(ConnectionOutput::Event(event));
            if done { break; }
        }
        assert!(!state.is_processing && !state.has_pending_interrupts());
        assert_eq!(state.interrupt_unconfirmed(entry), id != 1);
        assert_eq!(state.transcript.iter().find(|e| e.id == entry).unwrap().is_prompt(), id == 1);
        assert_eq!(state.error_banner.as_deref().is_some_and(|s| s.contains("before resending")), id != 1);
    }
    server.join().unwrap();
}

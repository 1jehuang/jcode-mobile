//! One real SDK exchange, driven synchronously from the rendered phone UI.
use super::super::navigation_coverage::{draw, mount, tap, touch_at};
use super::super::*;
use gpui::{TestAppContext, TouchPhase::*, VisualTestContext, point};
use jcode_mobile_core::{SessionImage, jcode_sdk::{self, Transport, api::API_VERSION_MAJOR}};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::Arc,
    time::Instant,
};

const WAIT: Duration = Duration::from_secs(5);
const RESTORE: &str = "restore-queued-message";

struct Loopback(TcpStream);
impl Transport for Loopback {
    fn split(self: Box<Self>) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
        Ok((Box::new(BufReader::new(self.0.try_clone().unwrap())), Box::new(self.0)))
    }
}

struct Peer {
    wire: BufReader<TcpStream>,
    link: Connection,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.link.stop();
        let _ = self.wire.get_ref().shutdown(Shutdown::Both);
    }
}

impl Peer {
    fn request(&mut self, expected: &str) -> Value {
        // The three optional startup snapshots and usage request race each other.
        for _ in 0..=4 {
            let mut line = String::new();
            self.wire.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            match req["req"].as_str().unwrap() {
                "list_models" | "list_sessions" | "get_todo_state" | "runtime_command" => continue,
                actual => assert_eq!(actual, expected),
            }
            return req;
        }
        panic!("missing {expected}");
    }

    fn reply(&mut self, req: &Value, mut event: Value) {
        event["v"] = json!(API_VERSION_MAJOR);
        event["reply_to"] = req["id"].clone();
        writeln!(self.wire.get_mut(), "{event}").unwrap();
    }
}

#[gpui::test]
fn sdk_swipe_waits_for_ack_and_restores_once_after_park(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect_timeout(&listener.local_addr().unwrap(), WAIT).unwrap();
    let (socket, _) = listener.accept().unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    socket.set_write_timeout(Some(WAIT)).unwrap();
    let mut config = Config::custom(Arc::new(move || Ok(Box::new(Loopback(client.try_clone().unwrap())))));
    config.max_reconnect_attempts = Some(0);
    // GPUI's test scheduler can only be woken on this thread. Relay SDK output here.
    let (out, events) = std::sync::mpsc::channel();
    let link = Connection::start(config, Some("busy".into()), move |o| { let _ = out.send(o); });
    let (tx, rx) = unbounded();
    let mut peer = Peer { wire: BufReader::new(socket), link };
    let tab = view.update(cx, |app, cx| {
        app.new_tab(cx); // Keep the original offline tab as a safe parking destination.
        app.account = None;
        app.offline = false;
        app.connection = Some(peer.link.clone());
        app.pump(app.active_tab, rx, cx);
        app.active_tab
    });
    let wait = |cx: &mut VisualTestContext, ready: &dyn Fn(&MobileApp) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            for output in events.try_iter() { tx.unbounded_send(output).unwrap(); }
            cx.run_until_parked();
            if view.read_with(cx, |app, _| ready(app)) { break; }
            assert!(Instant::now() < deadline, "SDK did not reach expected state");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let hello = peer.request("hello");
    peer.reply(&hello, json!({"ev":"hello_ok","version":API_VERSION_MAJOR,"server":"fixture","capabilities":["soft_interrupt_ids"]}));
    let attach = peer.request("attach_session");
    peer.reply(&attach, json!({"ev":"attached","session":{"session_id":"busy","status":"processing"}}));
    let history = peer.request("get_history");
    peer.reply(&history, json!({"ev":"history","session_id":"busy","messages":[{"role":"user","content":"Running turn"}]}));
    wait(cx, &|app| app.session.is_processing && app.session.transcript.len() == 1);

    let mut reply = SessionImage::new("image/jpeg", vec![1, 2, 3]);
    reply.is_reply = true;
    let mut queue = |text: &str, images: Vec<SessionImage>| {
        let has_reply = images.iter().any(|image| image.is_reply);
        let entry = view.update(cx, |app, cx| {
            app.send_prompt(text.into(), images);
            cx.notify();
            app.session.transcript.last().unwrap().id
        });
        let send = peer.request("soft_interrupt");
        assert!(send["content"].as_str().unwrap().starts_with(text));
        if has_reply {
            assert_eq!(send["images"], json!([["image/jpeg", "AQID"]]));
        }
        assert!(send["client_id"].is_string());
        peer.reply(&send, json!({"ev":"ok"}));
        wait(cx, &|app| app.session.can_recall_now(entry, &peer.link));
        (entry, send["client_id"].clone())
    };
    let text = "Inspect this file with particular care:\nfirst line\nsecond line\n  final line 🦀";
    let file = SessionImage::file("example.rs", b"fn main() {}".to_vec());
    let (first, before) = queue("Keep first", vec![]);
    let items = vec![reply, file];
    let (target, id) = queue(text, items.clone());
    let (last, after) = queue("Keep last", vec![]);
    assert!(id != before && id != after);
    let mut transcript = view.read_with(cx, |app, _| app.session.transcript.clone());

    draw(cx);
    let start = cx.debug_bounds("queue-body-2").unwrap().center();
    let end = start - point(px(115.), px(0.));
    touch_at(cx, 7, Started, start);
    touch_at(cx, 7, Moved, start - point(px(35.), px(0.)));
    touch_at(cx, 7, Moved, end);
    assert!(cx.debug_bounds("queue-take-back").is_some());
    touch_at(cx, 7, Ended, end);
    let cancel = peer.request("cancel_soft_interrupts");
    assert_eq!(cancel["session_id"], "busy");
    assert_eq!(cancel["client_ids"], json!([id]));
    assert!(cx.debug_bounds(RESTORE).is_none());
    view.read_with(cx, |app, cx| {
        assert!(app.session.recalling_interrupt(target));
        assert_eq!(app.session.transcript, transcript);
        assert_eq!(app.session.pending_interrupts, ["Keep first", text, "Keep last"]);
        assert_eq!(app.session.images_for(target), items);
        assert!(app.composer.read(cx).text().is_empty() && app.attach.pending.is_empty());
    });

    // A same-tab refresh must not abandon the pump holding our only receipt.
    view.update(cx, |app, cx| {
        let epoch = app.session.connection_epoch;
        app.reconnect(cx);
        assert_eq!(app.session.connection_epoch, epoch);
        assert!(app.connection.is_some() && app.session.recall_in_flight());
    });
    // A parked response must stay in its own tab, not in either live draft.
    tap(cx, "composer-input");
    cx.simulate_input("New draft");
    let photo = SessionImage::new("image/png", include_bytes!("../../assets/brand/google-g.png").to_vec());
    view.update(cx, |app, cx| {
        app.attach.pending.push(photo.clone());
        app.focus_tab(0, cx);
    });
    peer.reply(&cancel, json!({"ev":"soft_interrupts_cancelled","cancelled":[id],"not_queued":[]}));
    wait(cx, &|app| app.tab_session(tab).unwrap().has_recalled_prompt());
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        assert!(app.composer.read(cx).text().is_empty() && app.attach.pending.is_empty());
        assert!(!app.session.has_recalled_prompt());
        app.focus_tab(tab, cx);
    });
    tap(cx, RESTORE); // Disabled while the newer draft owns the composer.
    assert!(cx.debug_bounds("queue-body-3").is_none());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "New draft");
        assert_eq!(app.attach.pending, std::slice::from_ref(&photo));
        assert!(app.session.has_recalled_prompt());
    });
    tap(cx, "composer-input");
    cx.simulate_keystrokes("ctrl-a backspace");
    tap(cx, RESTORE); // The photo alone still owns the draft.
    view.read_with(cx, |app, cx| {
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.attach.pending, [photo]);
    });
    tap(cx, "attachment-0");
    tap(cx, RESTORE);
    draw(cx);
    assert!(cx.debug_bounds(RESTORE).is_none());
    transcript.retain(|row| row.id != target);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), text);
        assert_eq!(app.attach.pending, items);
        assert!(!app.session.has_recalled_prompt() && app.session.images_for(target).is_empty());
        assert_eq!(app.session.transcript, transcript);
        assert_eq!(app.session.pending_interrupts, ["Keep first", "Keep last"]);
        assert!(app.session.is_processing && app.session.error_banner.is_none());
        assert!(app.session.can_recall_now(first, &peer.link) && app.session.can_recall_now(last, &peer.link));
        assert!(app.auto_send.is_none() && app.waking_draft.is_none());
        assert_eq!(app.debug_share_probe.submitted_count, 3);
    });
    // No second recall, turn cancellation or new send may precede this probe.
    peer.link.send(|id| Request::Ping { id });
    let ping = peer.request("ping");
    peer.reply(&ping, json!({"ev":"pong"}));
}

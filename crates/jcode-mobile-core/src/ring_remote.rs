//! Follow an Even R1 ring worn at the computer. `ring_relay.py` on the laptop
//! sends each swipe twice, over the local network and through a small hub on
//! the account's cloud machine. The first copy wins and the second is ignored,
//! so the faster route always decides and either one can fail. The focused
//! chat travels both ways on the same link (`tab_sync.py` on the laptop).
//!
//! Runs only while the person has "Follow my ring" on. Retries never wake a
//! machine or ask the control plane, and the local network is touched only
//! after a signed computer has introduced itself.

use crate::cloud::{self, Account};
use crate::cloud_ssh::Lines;
use ring::hmac;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Prints the shared key as the first line, then becomes the hub.
pub(crate) const HUB_COMMAND: &str = "cd \"$HOME\" && [ -r ring-relay/key ] && [ -r ring-relay/ring_relay.py ] && cat ring-relay/key && exec python3 ring-relay/ring_relay.py hub";
const GREET: Duration = Duration::from_secs(2);
const KEY_WAIT: Duration = Duration::from_secs(10);
const PEER_QUIET: Duration = Duration::from_secs(10);
/// A move this much later than the quickest one seen is stale.
const LATE: f64 = 1.0;
const SKEW: f64 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Step(Step),
    /// The chat focused on the computer, and the last 8 characters of each of
    /// its open chats in tab order.
    Tabs { focus: String, tabs: Vec<String> },
    Connected,
    /// The machine answered, but has no relay installed.
    NoRelay,
    Unreachable,
}

/// Owns the background worker. Dropping it disconnects.
pub struct RingRemote {
    stop: Arc<AtomicBool>,
    wakes: Arc<AtomicU64>,
    outbox: Outbox,
}

/// Reaches the live connection, if there is one.
type Outbox = Arc<Mutex<Option<mpsc::Sender<Event>>>>;

impl RingRemote {
    /// `asked` allows one lookup of the machine through the control plane.
    pub fn start(account: Account, asked: bool) -> (Self, UnboundedReceiver<Update>) {
        let (steps, rx) = unbounded_channel();
        let ring = Self { stop: Arc::default(), wakes: Arc::default(), outbox: Arc::default() };
        let (stop, wakes, outbox) = (ring.stop.clone(), ring.wakes.clone(), ring.outbox.clone());
        let _ = std::thread::Builder::new()
            .name("jcode-ring".into())
            .spawn(move || work(&account, asked, &steps, &stop, &wakes, &outbox));
        (ring, rx)
    }

    /// Focus this chat's window on the computer. Dropped while disconnected.
    pub fn focus(&self, session: &str) {
        if let Ok(outbox) = self.outbox.lock()
            && let Some(events) = &*outbox
        {
            let _ = events.send(Event::Focus(session.to_owned()));
        }
    }

    /// The app returned to the foreground. Its sockets may look open but be dead.
    pub fn wake(&self) {
        self.wakes.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for RingRemote {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    NoHub,
    Lost,
}

fn work(account: &Account, mut asked: bool, steps: &UnboundedSender<Update>, stop: &AtomicBool, wakes: &AtomicU64, outbox: &Outbox) {
    let mut delay = Duration::from_secs(2);
    while !stop.load(Ordering::Relaxed) && !steps.is_closed() {
        let seen = wakes.load(Ordering::Relaxed);
        let started = Instant::now();
        let ssh = if std::mem::take(&mut asked) {
            cloud::inspection_ssh(account).ok()
        } else {
            cloud::known_ssh(account)
        };
        let end = ssh.as_ref().and_then(|ssh| ssh.open_lines(HUB_COMMAND).ok())
            .map_or(End::Lost, |lines| follow(lines, steps, stop, wakes, outbox));
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if end == End::NoHub {
            let _ = steps.send(Update::NoRelay);
        } else {
            if let Some(ssh) = &ssh {
                // A dead socket can still look open. Never reuse it here.
                cloud::forget_inspection_ssh(ssh);
            }
            let _ = steps.send(Update::Unreachable);
        }
        delay = if started.elapsed() > Duration::from_secs(30) {
            Duration::from_secs(1)
        } else {
            (delay * 2).min(Duration::from_secs(60))
        };
        let until = Instant::now() + delay;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            if wakes.load(Ordering::Relaxed) != seen {
                delay = Duration::from_secs(1);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

enum Event {
    Cloud(Vec<u8>),
    Local(Vec<u8>, SocketAddr),
    Focus(String),
    Closed,
}

fn follow(lines: Lines, steps: &UnboundedSender<Update>, stop: &AtomicBool, wakes: &AtomicU64, outbox: &Outbox) -> End {
    let Lines { incoming, outgoing } = lines;
    let mut buffered = Vec::new();
    let key = loop {
        if let Some(line) = take_line(&mut buffered) {
            break line;
        }
        match incoming.recv_timeout(KEY_WAIT) {
            Ok(bytes) => buffered.extend(bytes),
            // The command ended without a key: this account has no relay.
            Err(mpsc::RecvTimeoutError::Disconnected) => return End::NoHub,
            Err(mpsc::RecvTimeoutError::Timeout) => return End::Lost,
        }
    };
    if key.len() != 64 || !key.iter().all(u8::is_ascii_hexdigit) {
        return End::NoHub;
    }
    let _ = steps.send(Update::Connected);
    let mut link = Link::new(&key);
    let (events, inbox) = mpsc::channel();
    if let Ok(mut outbox) = outbox.lock() {
        *outbox = Some(events.clone());
    }
    let finished = Arc::new(AtomicBool::new(false));
    struct Finish(Arc<AtomicBool>);
    impl Drop for Finish {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let _finish = Finish(finished.clone());

    let cloud_events = events.clone();
    let _ = std::thread::Builder::new().name("jcode-ring-cloud".into()).spawn(move || {
        loop {
            while let Some(line) = take_line(&mut buffered) {
                if cloud_events.send(Event::Cloud(line)).is_err() {
                    return;
                }
            }
            match incoming.recv() {
                Ok(bytes) if buffered.len() < 65536 => buffered.extend(bytes),
                _ => break,
            }
        }
        let _ = cloud_events.send(Event::Closed);
    });

    let udp = UdpSocket::bind("0.0.0.0:0").ok();
    if let Some(socket) = udp.as_ref().and_then(|s| s.try_clone().ok()) {
        let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = std::thread::Builder::new().name("jcode-ring-local".into()).spawn(move || {
            let mut packet = [0; 2048];
            while !finished.load(Ordering::Relaxed) {
                match socket.recv_from(&mut packet) {
                    Ok((n, from)) => {
                        if events.send(Event::Local(packet[..n].to_vec(), from)).is_err() {
                            return;
                        }
                    }
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    // Unreachable peers are reported here. The cloud route goes on.
                    Err(_) => std::thread::sleep(Duration::from_millis(500)),
                }
            }
        });
    }

    let seen = wakes.load(Ordering::Relaxed);
    let mut heard = Instant::now();
    let mut greeted = None::<Instant>;
    loop {
        if stop.load(Ordering::Relaxed) || steps.is_closed() {
            return End::Lost;
        }
        if wakes.load(Ordering::Relaxed) != seen && heard.elapsed() > Duration::from_secs(5) {
            return End::Lost; // suspended meanwhile, start over with a live socket
        }
        if greeted.is_none_or(|t| t.elapsed() >= GREET) {
            greeted = Some(Instant::now());
            // No address here: a phone on cellular would name a stranger's.
            // Computers learn it from the packets we send them instead.
            let hello = link.pack(json!({"kind": "hello", "at": [], "port": 0}));
            let mut line = hello.clone();
            line.push(b'\n');
            if !outgoing(line) {
                return End::Lost;
            }
            link.peers.retain(|_, (_, when)| when.elapsed() < PEER_QUIET);
            for (address, _) in link.peers.values() {
                let _ = udp.as_ref().map(|s| s.send_to(&hello, address));
            }
        }
        let (raw, from) = match inbox.recv_timeout(Duration::from_millis(500)) {
            Ok(Event::Cloud(raw)) => (raw, None),
            Ok(Event::Local(raw, from)) => (raw, Some(from)),
            Ok(Event::Focus(session)) => {
                let mut raw = link.focus(&session);
                for (address, _) in link.peers.values() {
                    let _ = udp.as_ref().map(|s| s.send_to(&raw, address));
                }
                raw.push(b'\n');
                if !outgoing(raw) {
                    return End::Lost;
                }
                continue;
            }
            Ok(Event::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => return End::Lost,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        heard = Instant::now();
        match link.receive(&raw, from) {
            Some(Heard::Update(update)) => {
                if steps.send(update).is_err() {
                    return End::Lost;
                }
            }
            Some(Heard::Reply(mut reply)) => match from {
                Some(from) => {
                    let _ = udp.as_ref().map(|s| s.send_to(&reply, from));
                }
                None => {
                    reply.push(b'\n');
                    if !outgoing(reply) {
                        return End::Lost;
                    }
                }
            },
            None => {}
        }
    }
}

fn take_line(buffered: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = buffered.iter().position(|&b| b == b'\n')?;
    let mut line: Vec<u8> = buffered.drain(..=end).collect();
    line.pop();
    Some(line)
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

#[derive(Debug, PartialEq)]
enum Heard {
    Update(Update),
    Reply(Vec<u8>),
}

/// The signed messages of `ring_relay.py`: 32 hex characters, then JSON.
struct Link {
    key: hmac::Key,
    me: String,
    /// Computers on this network, with when they last introduced themselves.
    peers: HashMap<String, (SocketAddr, Instant)>,
    /// Move numbers and the quickest clock difference, per computer.
    seen: HashMap<String, (HashSet<u64>, f64)>,
    /// The latest focus message, per computer. Older ones no longer matter.
    newest: HashMap<String, u64>,
    sent: u64,
}

impl Link {
    fn new(key: &[u8]) -> Self {
        Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, key),
            me: uuid::Uuid::new_v4().simple().to_string(),
            peers: HashMap::new(),
            seen: HashMap::new(),
            newest: HashMap::new(),
            sent: 0,
        }
    }

    fn tag(&self, body: &[u8]) -> String {
        hmac::sign(&self.key, body).as_ref()[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    fn pack(&self, mut message: Value) -> Vec<u8> {
        message["me"] = json!(self.me);
        message["t"] = json!(now());
        let body = message.to_string();
        let mut raw = self.tag(body.as_bytes()).into_bytes();
        raw.extend(body.as_bytes());
        raw
    }

    fn focus(&mut self, session: &str) -> Vec<u8> {
        self.sent += 1;
        self.pack(json!({"kind": "tabs", "n": self.sent, "focus": session}))
    }

    fn unpack(&self, raw: &[u8]) -> Option<Value> {
        let (tag, body) = raw.split_at_checked(32)?;
        let differ = tag.iter().zip(self.tag(body).as_bytes()).fold(0, |all, (a, b)| all | (a ^ b));
        (differ == 0).then(|| serde_json::from_slice(body).ok())?
    }

    fn receive(&mut self, raw: &[u8], from: Option<SocketAddr>) -> Option<Heard> {
        let message = self.unpack(raw)?;
        let peer = message["me"].as_str().filter(|p| *p != self.me)?.to_owned();
        let sent = message["t"].as_f64()?;
        let gap = now() - sent;
        if gap.abs() > SKEW {
            return None;
        }
        match message["kind"].as_str()? {
            "hello" => {
                let named = || {
                    let ip: IpAddr = message["at"][0].as_str()?.parse().ok()?;
                    let local = matches!(ip, IpAddr::V4(v4) if v4.is_private() || v4.is_link_local());
                    let port = u16::try_from(message["port"].as_u64()?).ok().filter(|p| *p > 0)?;
                    local.then(|| SocketAddr::new(ip, port))
                };
                if let Some(address) = from.or_else(named) {
                    self.peers.insert(peer.clone(), (address, Instant::now()));
                }
                Some(Heard::Reply(self.pack(json!({"kind": "answer", "to": peer, "sent": sent}))))
            }
            "move" => {
                let number = message["n"].as_u64()?;
                let (numbers, quickest) = self.seen.entry(peer).or_insert_with(|| (HashSet::new(), gap));
                *quickest = quickest.min(gap);
                let first = numbers.insert(number);
                numbers.retain(|n| n + 200 > number);
                if !first || gap - *quickest > LATE {
                    return None;
                }
                match message["action"].as_str()? {
                    "FocusColumnLeft" => Some(Heard::Update(Update::Step(Step::Left))),
                    "FocusColumnRight" => Some(Heard::Update(Update::Step(Step::Right))),
                    _ => None,
                }
            }
            "tabs" => {
                let number = message["n"].as_u64()?;
                let focus = message["focus"].as_str()?.to_owned();
                let tabs = message["tabs"].as_array()?.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect();
                let newest = self.newest.entry(peer).or_default();
                if number <= *newest {
                    return None;
                }
                *newest = number;
                Some(Heard::Update(Update::Tabs { focus, tabs }))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = b"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn sent(link: &Link, n: u64, age: f64, action: &str) -> Vec<u8> {
        let body = json!({"kind": "move", "me": "laptop", "n": n, "action": action, "t": now() - age}).to_string();
        [link.tag(body.as_bytes()).into_bytes(), body.into_bytes()].concat()
    }

    #[test]
    fn opens_a_message_signed_by_the_python_relay() {
        // rr.seal(KEY, {'kind': 'move', 'n': 1}) in ring_relay.py
        let raw = b"30be342cba264119cefdeac288b3b4f1{\"kind\":\"move\",\"n\":1}";
        let link = Link::new(KEY);
        assert_eq!(link.unpack(raw).unwrap()["n"], 1);
        assert!(Link::new(b"other").unpack(raw).is_none());
        assert!(link.unpack(b"short").is_none());
    }

    #[test]
    fn first_copy_wins_and_stale_or_unknown_moves_are_ignored() {
        let mut link = Link::new(KEY);
        let mut hear = |n, age, action| {
            let raw = sent(&link, n, age, action);
            link.receive(&raw, None)
        };
        assert_eq!(hear(1, 0., "FocusColumnLeft"), Some(Heard::Update(Update::Step(Step::Left))));
        assert_eq!(hear(1, 0.1, "FocusColumnLeft"), None);
        assert_eq!(hear(2, 0.1, "FocusColumnRight"), Some(Heard::Update(Update::Step(Step::Right))));
        assert_eq!(hear(3, 5., "FocusColumnRight"), None);
        assert_eq!(hear(4, 60., "FocusColumnRight"), None);
        assert_eq!(hear(5, 0., "Quit"), None);
    }

    #[test]
    fn learns_only_local_computers() {
        let mut link = Link::new(KEY);
        for (at, known) in [("8.8.8.8", false), ("172.20.10.3", true)] {
            let body = json!({"kind": "hello", "me": "laptop", "at": [at], "port": 47811, "t": now()}).to_string();
            let raw = [link.tag(body.as_bytes()).into_bytes(), body.into_bytes()].concat();
            assert!(matches!(link.receive(&raw, None), Some(Heard::Reply(_))));
            assert_eq!(link.peers.contains_key("laptop"), known);
        }
    }

    #[test]
    fn cloud_channel_delivers_steps_and_a_missing_hub_ends_it() {
        let (stop, wakes) = (AtomicBool::new(false), AtomicU64::new(0));
        let (steps, mut rx) = unbounded_channel();
        let (send, incoming) = mpsc::channel();
        drop(send);
        let lines = Lines { incoming, outgoing: Box::new(|_| true) };
        assert_eq!(follow(lines, &steps, &stop, &wakes, &Outbox::default()), End::NoHub);

        let (send, incoming) = mpsc::channel();
        let link = Link::new(KEY);
        // The key and a move can share one read, and a line can be split.
        let raw = [KEY, b"\n", &sent(&link, 1, 0., "FocusColumnRight"), b"\n"].concat();
        send.send(raw[..100].to_vec()).unwrap();
        send.send(raw[100..].to_vec()).unwrap();
        drop(send);
        let lines = Lines { incoming, outgoing: Box::new(|_| true) };
        assert_eq!(follow(lines, &steps, &stop, &wakes, &Outbox::default()), End::Lost);
        assert_eq!(rx.try_recv(), Ok(Update::Connected));
        assert_eq!(rx.try_recv(), Ok(Update::Step(Step::Right)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn only_the_newest_focused_chat_counts() {
        let (mut phone, laptop) = (Link::new(KEY), Link::new(KEY));
        let tabs = |n: u64, focus: &str| laptop.pack(json!({"kind": "tabs", "n": n, "focus": focus, "tabs": ["aaaaaaaa"]}));
        let update = |focus: &str| Some(Heard::Update(Update::Tabs { focus: focus.into(), tabs: vec!["aaaaaaaa".into()] }));
        assert_eq!(phone.receive(&tabs(2, "b"), None), update("b"));
        assert_eq!(phone.receive(&tabs(2, "b"), None), None, "the slower route repeats it");
        assert_eq!(phone.receive(&tabs(1, "a"), None), None);
        assert_eq!(phone.receive(&tabs(3, "a"), None), update("a"));
        let body = laptop.unpack(&phone.focus("c")).unwrap();
        assert_eq!((body["kind"].as_str(), body["n"].as_u64(), body["focus"].as_str()), (Some("tabs"), Some(1), Some("c")));
    }
}

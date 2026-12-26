//! An Even R1 ring and G2 glasses linked straight to this phone.
//!
//! No Bluetooth here. The platform layer reports links and packets, and sends
//! the writes this returns, in order. Byte layouts match `~/even-g2-direct`,
//! which drives the same ring and glasses from a laptop.

use crate::ring_remote::Step;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Device {
    Ring,
    Left,
    Right,
}

/// Which characteristic a write goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    /// `BAE80010`, where glasses write to the ring.
    RingGlasses,
    /// `BAE80012`, where a phone writes to the ring.
    RingCommand,
    /// `...5401` on either temple.
    Temple,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub device: Device,
    pub port: Port,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Step(Step),
    /// Both temples accepted this phone, so the page can be drawn.
    GlassesReady,
    /// The wearer or the glasses closed the page.
    PageClosed,
    /// The glasses refused the page with this code.
    Refused(i32),
}

const RING_KEEPALIVE: Duration = Duration::from_secs(2);
const TEMPLE_KEEPALIVE: Duration = Duration::from_millis(2500);
/// The ring opens touch while its glasses report being worn.
const WORN: [u8; 7] = [0, 5, 0x89, 1, 0xc0, 0, 0];
const SIGN_IN: (u8, u8, &[u8]) = (2, 8, &[1]);
const TOUCH_ON: (u8, u8, &[u8]) = (0, 7, &[2, 1]);
const SETTINGS: u8 = 0x80;
const HUB: u8 = 0xe0;
/// Largest payload part in one packet, before the 8 byte head and 2 byte check.
const CHUNK: usize = 236;
/// Longest text sent to the glasses, in bytes.
pub const TEXT_LIMIT: usize = 160;
/// Answers a text update. The page stays up after it.
const TEXT_RECEIPT: i32 = 8;

#[derive(Default)]
pub struct Wearables {
    /// The phone's largest single write, when smaller than a full packet.
    room: Option<usize>,
    ring_beat: Option<Instant>,
    serial: u16,
    left: bool,
    right: bool,
    accepted: (bool, bool),
    glasses_beat: Option<Instant>,
    hub_next: bool,
    sync: u8,
    magic: u8,
    partial: HashMap<(Device, u8, u8), (u8, Vec<u8>)>,
    page: bool,
    want: Option<String>,
    sent: Option<String>,
}

impl Wearables {
    /// iOS may agree on smaller Bluetooth writes than the laptop does.
    pub fn limit_writes(&mut self, largest: usize) {
        self.room = Some(largest.saturating_sub(10).clamp(10, CHUNK));
    }

    /// The device is connected and its notifications are on.
    pub fn linked(&mut self, device: Device, now: Instant) -> Vec<Write> {
        if device == Device::Ring {
            self.ring_beat = Some(now);
            return vec![worn(), self.command(TOUCH_ON)];
        }
        self.forget_glasses_session();
        match device {
            Device::Left => self.left = true,
            _ => self.right = true,
        }
        if !(self.left && self.right) {
            return Vec::new();
        }
        let mut writes = Vec::new();
        for side in [Device::Left, Device::Right] {
            let magic = self.magic();
            writes.extend(self.packets(side, SETTINGS, &message(4, magic, 3, &[field(1, 1), field(2, 4)].concat())));
        }
        let magic = self.magic();
        writes.extend(self.packets(Device::Right, SETTINGS, &message(5, magic, 4, &field(1, 1))));
        self.glasses_beat = Some(now);
        writes
    }

    pub fn lost(&mut self, device: Device) {
        match device {
            Device::Ring => self.ring_beat = None,
            Device::Left => self.left = false,
            Device::Right => self.right = false,
        }
        if device != Device::Ring {
            self.forget_glasses_session();
        }
    }

    pub fn ring_linked(&self) -> bool {
        self.ring_beat.is_some()
    }

    pub fn glasses_ready(&self) -> bool {
        self.accepted == (true, true)
    }

    /// Set the text on the glasses. Sent by the next `poll`, newest wins.
    pub fn show(&mut self, text: &str) {
        let mut text = text.trim();
        let mut end = text.len().min(TEXT_LIMIT);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text = text[..end].trim_end();
        // The glasses reject an empty string.
        self.want = Some(if text.is_empty() { " ".into() } else { text.into() });
    }

    /// Store the left temple and this phone as the ring's two glasses, since it
    /// only sends touches to those. This is a lasting change on the ring.
    pub fn bind_ring(&mut self, left: [u8; 6], phone: [u8; 6]) -> [Write; 2] {
        [self.command(SIGN_IN), self.command((2, 10, &[left, phone].concat()))]
    }

    /// Keep the links alive and bring the page up to date. Call often.
    pub fn poll(&mut self, now: Instant) -> Vec<Write> {
        let mut writes = Vec::new();
        if self.ring_beat.is_some_and(|at| now.saturating_duration_since(at) >= RING_KEEPALIVE) {
            self.ring_beat = Some(now);
            writes.push(worn());
        }
        if !self.glasses_ready() {
            return writes;
        }
        if self.want != self.sent
            && let Some(text) = self.want.clone()
        {
            let payload = if self.page {
                let body = [field(1, 1), field(3, 0), field(4, text.len() as u64), bytes(5, text.as_bytes())].concat();
                message(5, 0, 9, &body)
            } else {
                let magic = self.magic();
                message(0, magic, 3, &page(&text))
            };
            self.page = true;
            self.sent = Some(text);
            writes.extend(self.packets(Device::Right, HUB, &payload));
        }
        if self.glasses_beat.is_none_or(|at| now.saturating_duration_since(at) >= TEMPLE_KEEPALIVE) {
            self.glasses_beat = Some(now);
            self.hub_next = !self.hub_next;
            let magic = self.magic();
            let (service, payload) = if self.hub_next && self.page {
                (HUB, message(12, magic, 14, &[]))
            } else {
                (SETTINGS, message(14, magic, 13, &[]))
            };
            writes.extend(self.packets(Device::Right, service, &payload));
        }
        writes
    }

    /// Take the page down before disconnecting.
    pub fn close(&mut self) -> Vec<Write> {
        self.want = None;
        self.sent = None;
        if !std::mem::take(&mut self.page) {
            return Vec::new();
        }
        self.packets(Device::Right, HUB, &message(9, 0, 11, &field(1, 0)))
    }

    pub fn received(&mut self, device: Device, raw: &[u8]) -> Option<Heard> {
        if device == Device::Ring {
            return ring_step(raw).map(Heard::Step);
        }
        let (service, payload) = self.join(device, raw)?;
        let fields = parse(&payload)?;
        let command = fields.number(1)?;
        if service == SETTINGS && command == 4 {
            let accepted = parse(fields.nested(3)?)?.number(1).unwrap_or(0) != 0;
            // Each temple first answers with an empty receipt, then accepts.
            if !accepted {
                return None;
            }
            let before = self.glasses_ready();
            match device {
                Device::Left => self.accepted.0 = true,
                _ => self.accepted.1 = true,
            }
            return (!before && self.glasses_ready()).then_some(Heard::GlassesReady);
        }
        if service != HUB || !self.page {
            return None;
        }
        if command == 2 {
            let event = parse(fields.nested(13)?)?;
            let kind = match (event.nested(3), event.nested(2)) {
                (Some(system), _) => parse(system)?.number(1).unwrap_or(0),
                (None, Some(text)) => parse(text)?.number(3)?,
                (None, None) => return None,
            };
            return match kind {
                1 => Some(Heard::Step(Step::Left)),
                2 => Some(Heard::Step(Step::Right)),
                6 | 7 => self.page_closed(),
                _ => None,
            };
        }
        if matches!(command, 9 | 10) {
            return self.page_closed();
        }
        for number in [4, 6, 8, 10] {
            let Some(code) = fields.nested(number).and_then(parse).and_then(|f| f.number(1)) else {
                continue;
            };
            match code as i32 {
                0 | TEXT_RECEIPT => {}
                9 => return self.page_closed(),
                code => {
                    self.page = false;
                    return Some(Heard::Refused(code));
                }
            }
        }
        None
    }

    fn page_closed(&mut self) -> Option<Heard> {
        // `sent` stays, so only new text brings a closed page back.
        self.page = false;
        Some(Heard::PageClosed)
    }

    fn forget_glasses_session(&mut self) {
        self.accepted = (false, false);
        self.glasses_beat = None;
        self.partial.clear();
        self.page = false;
        self.sent = None;
    }

    fn magic(&mut self) -> u8 {
        self.magic = self.magic.wrapping_add(1);
        self.magic
    }

    /// Frame a (status, command, payload) request to the ring.
    fn command(&mut self, (status, code, payload): (u8, u8, &[u8])) -> Write {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        Write { device: Device::Ring, port: Port::RingCommand, bytes: ring_request(self.serial, status, code, payload) }
    }

    fn packets(&mut self, device: Device, service: u8, payload: &[u8]) -> Vec<Write> {
        let sync = self.sync;
        self.sync = self.sync.wrapping_add(1);
        frame(sync, service, payload, self.room.unwrap_or(CHUNK))
            .into_iter()
            .map(|bytes| Write { device, port: Port::Temple, bytes })
            .collect()
    }

    /// Rebuild a payload that arrived in several packets.
    fn join(&mut self, device: Device, raw: &[u8]) -> Option<(u8, Vec<u8>)> {
        let (head, rest) = raw.split_at_checked(8)?;
        let &[0xaa, _, sync, length, total, index, service, status] = head else {
            return None;
        };
        let last = index == total;
        let length = (length as usize).checked_sub(if last { 2 } else { 0 })?;
        let part = rest.get(..length)?;
        if index == 0 || index > total || (status >> 1) & 15 != 0 {
            return None;
        }
        let key = (device, service, sync);
        let (seen, mut whole) = if index == 1 { (0, Vec::new()) } else { self.partial.remove(&key)? };
        if seen + 1 != index {
            return None;
        }
        whole.extend_from_slice(part);
        if last {
            return Some((service, whole));
        }
        if self.partial.len() >= 16 {
            self.partial.clear();
        }
        self.partial.insert(key, (index, whole));
        None
    }
}

fn worn() -> Write {
    Write { device: Device::Ring, port: Port::RingGlasses, bytes: WORN.to_vec() }
}

/// `00 09 61 00 <gesture> <parameter u16> <ring clock u32>`
fn ring_step(raw: &[u8]) -> Option<Step> {
    if raw.len() != 11 || raw[..4] != [0, 9, 0x61, 0] {
        return None;
    }
    match raw[4] {
        4 => Some(Step::Right),
        5 => Some(Step::Left),
        _ => None,
    }
}

fn ring_request(serial: u16, status: u8, code: u8, payload: &[u8]) -> Vec<u8> {
    let [low, high] = serial.to_le_bytes();
    let [size, size_high] = (12 + payload.len() as u16).to_le_bytes();
    let mut body = vec![100, 1, 100, low, high, status, 0, code, size, size_high];
    let checked = [&body[..4], &body[5..9], &[0], payload].concat();
    let check = checked.iter().fold(0xffff_u16, |crc, &byte| {
        (0..8).fold(crc ^ (byte as u16) << 8, |crc, _| crc << 1 ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 })
    });
    body.extend(check.to_le_bytes());
    body.extend(payload);
    let sum = body.iter().fold(0_u32, |crc, &byte| {
        (0..8).fold(crc ^ (byte as u32) << 24, |crc, _| crc << 1 ^ if crc >> 31 != 0 { 0x1edc_6f41 } else { 0 })
    });
    [&[0][..], &sum.to_le_bytes(), &body].concat()
}

fn frame(sync: u8, service: u8, payload: &[u8], room: usize) -> Vec<Vec<u8>> {
    let mut chunks: Vec<&[u8]> = payload.chunks(room).collect();
    // The checksum needs room, so a full or missing last chunk gets its own packet.
    if chunks.last().is_none_or(|chunk| chunk.len() == room) {
        chunks.push(&[]);
    }
    let crc = payload.iter().fold(0xffff_u16, |crc, &byte| {
        let mut crc = crc.rotate_left(8) ^ byte as u16;
        crc ^= (crc & 0xff) >> 4;
        crc ^= crc << 12;
        crc ^ (crc & 0xff) << 5
    });
    let total = chunks.len();
    let status = if service == HUB { 0x20 } else { 0 };
    chunks.iter().enumerate().map(|(i, chunk)| {
        let last = i + 1 == total;
        let length = chunk.len() + if last { 2 } else { 0 };
        let mut packet = vec![0xaa, 0x21, sync, length as u8, total as u8, i as u8 + 1, service, status];
        packet.extend_from_slice(chunk);
        if last {
            packet.extend(crc.to_le_bytes());
        }
        packet
    }).collect()
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
    out
}

fn field(number: u64, value: u64) -> Vec<u8> {
    [varint(number << 3), varint(value)].concat()
}

fn bytes(number: u64, value: &[u8]) -> Vec<u8> {
    [varint(number << 3 | 2), varint(value.len() as u64), value.to_vec()].concat()
}

fn message(command: u64, magic: u8, number: u64, body: &[u8]) -> Vec<u8> {
    [field(1, command), field(2, magic.into()), bytes(number, body)].concat()
}

/// One text box that also receives touches.
fn page(text: &str) -> Vec<u8> {
    let mut spec = Vec::new();
    for (number, value) in [(1, 72), (2, 92), (3, 476), (4, 144), (5, 0), (6, 0), (7, 0), (8, 0), (9, 1)] {
        spec.extend(field(number, value));
    }
    spec.extend(bytes(10, b"glance"));
    spec.extend(field(11, 1));
    spec.extend(bytes(12, text.as_bytes()));
    [field(1, 1), bytes(3, &spec)].concat()
}

struct Fields<'a>(Vec<(u64, Value<'a>)>);
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

impl<'a> Fields<'a> {
    fn number(&self, number: u64) -> Option<u64> {
        self.0.iter().rev().find_map(|(n, v)| match v {
            Value::Number(value) if *n == number => Some(*value),
            _ => None,
        })
    }
    fn nested(&self, number: u64) -> Option<&'a [u8]> {
        self.0.iter().rev().find_map(|(n, v)| match v {
            Value::Bytes(value) if *n == number => Some(*value),
            _ => None,
        })
    }
}

fn parse(mut data: &[u8]) -> Option<Fields<'_>> {
    fn take(data: &mut &[u8]) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = data.split_first()?;
            *data = rest;
            value |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    let mut fields = Vec::new();
    while !data.is_empty() {
        let tag = take(&mut data)?;
        let skip = match tag & 7 {
            0 => {
                fields.push((tag >> 3, Value::Number(take(&mut data)?)));
                continue;
            }
            1 => 8,
            2 => usize::try_from(take(&mut data)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let (value, rest) = data.split_at_checked(skip)?;
        data = rest;
        if tag & 7 == 2 {
            fields.push((tag >> 3, Value::Bytes(value)));
        }
    }
    Some(Fields(fields))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Every expected value was printed by the laptop code that already drives
    /// this ring and these glasses.
    #[test]
    fn bytes_match_the_working_laptop_client() {
        let request = |serial, (status, code, payload): (u8, u8, &[u8])| hex(&ring_request(serial, status, code, payload));
        assert_eq!(request(1, SIGN_IN), "00292260d564016401000200080d007f8a01");
        assert_eq!(request(1, TOUCH_ON), "00a1ae1ddd64016401000000070e0076940201");
        let slots = [0xec, 0xdb, 0x12, 0x73, 0x47, 0x7c, 0xe0, 0xc9, 0x32, 0xf8, 0x1e, 0x33];
        assert_eq!(request(2, (2, 10, &slots)), "003dab59e4640164020002000a1800c2d7ecdb1273477ce0c932f81e33");
        assert_eq!(hex(&message(4, 1, 3, &[field(1, 1), field(2, 4)].concat())), "080410011a0408011004");
        assert_eq!(hex(&message(5, 2, 4, &field(1, 1))), "0805100222020801");
        assert_eq!(hex(&message(14, 3, 13, &[])), "080e10036a00");
        assert_eq!(hex(&message(12, 5, 14, &[])), "080c10057200");
        assert_eq!(hex(&message(9, 0, 11, &field(1, 0))), "080910005a020800");
        assert_eq!(
            hex(&message(0, 4, 3, &page("Hello"))),
            "080010041a2908011a250848105c18dc03209001280030003800400048015206676c616e63655801620548656c6c6f"
        );
        let long: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let packets = frame(7, HUB, &long, CHUNK);
        assert_eq!(packets.len(), 3);
        assert!(hex(&packets[0]).starts_with("aa2107ec0301e02000010203"));
        assert!(hex(&packets[2]).starts_with("aa21072a0303e020d8d9"));
        assert!(hex(&packets[2]).ends_with("feffee56"));
        let exact = frame(1, SETTINGS, &[0; 236], CHUNK);
        assert_eq!(hex(&exact[1]), "aa21010202028000a785");
    }

    #[test]
    fn a_ring_swipe_moves_one_chat_and_other_touches_do_nothing() {
        let mut link = Wearables::default();
        let now = Instant::now();
        let writes = link.linked(Device::Ring, now);
        assert_eq!((writes[0].port, writes[1].port), (Port::RingGlasses, Port::RingCommand));
        let mut touch = |gesture| link.received(Device::Ring, &[0, 9, 0x61, 0, gesture, 1, 0, 9, 9, 0, 0]);
        assert_eq!(touch(5), Some(Heard::Step(Step::Left)));
        assert_eq!(touch(4), Some(Heard::Step(Step::Right)));
        for other in [0, 1, 2, 8, 9, 10, 77] {
            assert_eq!(touch(other), None);
        }
        assert_eq!(link.received(Device::Ring, &WORN), None);
        assert!(link.poll(now + Duration::from_secs(1)).is_empty());
        assert_eq!(link.poll(now + Duration::from_secs(2)), vec![worn()]);
        link.lost(Device::Ring);
        assert!(link.poll(now + Duration::from_secs(9)).is_empty());
    }

    fn answer(service: u8, payload: &[u8]) -> Vec<u8> {
        frame(3, service, payload, CHUNK).remove(0)
    }

    fn ready() -> (Wearables, Instant) {
        let (mut link, now) = (Wearables::default(), Instant::now());
        assert!(link.linked(Device::Right, now).is_empty(), "one temple alone never signs in");
        assert_eq!(link.linked(Device::Left, now).len(), 3);
        let accept = answer(SETTINGS, &message(4, 1, 3, &field(1, 1)));
        assert_eq!(link.received(Device::Left, &answer(SETTINGS, &message(4, 1, 3, &[]))), None);
        assert_eq!(link.received(Device::Left, &accept), None);
        link.show("Hello");
        assert!(link.poll(now).is_empty(), "nothing is drawn before both accept");
        assert_eq!(link.received(Device::Right, &accept), Some(Heard::GlassesReady));
        (link, now)
    }

    #[test]
    fn the_page_is_created_once_then_updated_and_restored_after_a_drop() {
        let (mut link, now) = ready();
        let drawn = link.poll(now);
        assert_eq!(drawn.len(), 1);
        assert!(hex(&drawn[0].bytes).contains("676c616e6365"), "creates the box");
        assert!(link.poll(now).is_empty());
        link.show("World");
        let update = link.poll(now);
        assert!(hex(&update[0].bytes).contains("080510004a0d0801180020052a05576f726c64"));
        assert_eq!(link.poll(now + Duration::from_secs(3)).len(), 1);

        link.lost(Device::Left);
        assert!(!link.glasses_ready());
        assert!(link.poll(now + Duration::from_secs(9)).is_empty());
        assert_eq!(link.linked(Device::Left, now).len(), 3);
        let accept = answer(SETTINGS, &message(4, 1, 3, &field(1, 1)));
        link.received(Device::Left, &accept);
        link.received(Device::Right, &accept);
        assert!(hex(&link.poll(now)[0].bytes).contains("676c616e6365"));
    }

    #[test]
    fn glasses_answers_and_touches() {
        let (mut link, now) = ready();
        link.poll(now);
        let touch = |kind| answer(HUB, &[field(1, 2), bytes(13, &bytes(3, &field(1, kind)))].concat());
        assert_eq!(link.received(Device::Right, &touch(1)), Some(Heard::Step(Step::Left)));
        assert_eq!(link.received(Device::Right, &touch(2)), Some(Heard::Step(Step::Right)));
        assert_eq!(link.received(Device::Right, &touch(0)), None);
        let reply = |code| answer(HUB, &[field(1, 6), bytes(6, &field(1, code))].concat());
        assert_eq!(link.received(Device::Right, &reply(8)), None);
        assert_eq!(link.received(Device::Right, &reply(9)), Some(Heard::PageClosed));
        assert!(link.poll(now).is_empty(), "a page the wearer closed stays closed");
        link.show("New");
        link.poll(now);
        assert_eq!(link.received(Device::Right, &reply(3)), Some(Heard::Refused(3)));
    }

    #[test]
    fn split_and_broken_packets() {
        let mut link = Wearables::default();
        let long: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let parts = frame(7, HUB, &long, CHUNK);
        assert_eq!(link.join(Device::Left, &parts[0]), None);
        assert_eq!(link.join(Device::Right, &parts[1]), None, "temples never mix");
        assert_eq!(link.join(Device::Left, &parts[1]), None);
        assert_eq!(link.join(Device::Left, &parts[2]), Some((HUB, long)));
        assert_eq!(link.join(Device::Left, &parts[2]), None);
        for raw in [&[][..], &[0xaa; 8], &parts[0][..20], &[0xaa, 0x21, 0, 1, 1, 1, HUB, 0, 0]] {
            assert_eq!(link.received(Device::Left, raw), None);
        }
    }

    #[test]
    fn small_phone_writes_still_carry_the_whole_page() {
        let (mut link, now) = ready();
        link.limit_writes(182);
        link.show(&"x".repeat(TEXT_LIMIT));
        let writes = link.poll(now);
        assert!(writes.len() > 1 && writes.iter().all(|w| w.bytes.len() <= 182));
        let mut far = Wearables::default();
        let whole = writes.iter().find_map(|w| far.join(Device::Right, &w.bytes)).unwrap().1;
        assert!(whole.ends_with(&[b'x'; TEXT_LIMIT]));
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        let mut link = Wearables::default();
        link.show(&"é".repeat(200));
        assert_eq!(link.want.as_deref(), Some("é".repeat(80).as_str()));
        link.show(&format!("a{}", "é".repeat(200)));
        assert_eq!(link.want.as_ref().unwrap().len(), 159);
        link.show("  ");
        assert_eq!(link.want.as_deref(), Some(" "));
    }
}

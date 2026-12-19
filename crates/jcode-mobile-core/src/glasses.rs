//! Opt-in Frame Link v1 central. One client per authenticated BLE connection
//! and selected Cloud session. Subscribe to EVENTS before writing CONTROL.
//! Drop the client on link loss, unsubscribe or changing chats. No OS permissions,
//! network requests or account credentials here. See docs/GLASSES.md.
use crate::{ConnectionOutput, ConnectionPhase};
use std::{num::NonZeroU16, time::Duration};

mod view;
use view::{Page, View};

pub const SERVICE: &str = "041b089b-cd2e-4037-876b-7413923e9f3b";
pub const CONTROL: &str = "041b089c-cd2e-4037-876b-7413923e9f3b";
pub const EVENTS: &str = "041b089d-cd2e-4037-876b-7413923e9f3b";
const HEADER: usize = 8;
const KEEPALIVE: Duration = Duration::from_secs(2);
const EXPIRY: Duration = Duration::from_secs(5);

/// Gesture actions are display-only. Discard unfinished audio on disconnect,
/// failure or cancellation. No action submits a prompt or authorizes tools.
#[derive(PartialEq, Eq)]
pub enum Action<'a> {
    Tap,
    Previous,
    Next,
    VoiceStart,
    /// Borrowed signed little-endian 16 kHz mono PCM16. Never log samples.
    Audio(&'a [u8]),
    VoiceEnd,
    VoiceCancel,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    Closed,
    Packet,
    Sequence,
    Voice,
}

#[derive(PartialEq, Eq)]
enum State {
    Waiting,
    Open,
    Closing,
    Closed,
}

pub struct Glasses {
    view: View,
    tag: [u8; 2],
    budget: u8,
    voice: bool,
    recording: bool,
    state: State,
    tx: u32,
    rx: u32,
    pending: Option<u8>,
    sent: Duration,
    last_page: (u8, String),
}

impl Glasses {
    /// Supply a fresh connection tag, negotiated ATT MTU and explicit voice
    /// consent. Tags distinguish callbacks, not identities. Only a matching
    /// serverless RuntimeInfo from the Cloud connection unlocks the first write.
    pub fn new(session: String, tag: NonZeroU16, mtu: u16, voice: bool) -> Option<Self> {
        if mtu < 23 || session.trim().is_empty() {
            return None;
        }
        let budget = (mtu - 3).min(244) as u8;
        Some(Self {
            view: View::new(session, usize::from(budget) - HEADER),
            tag: tag.get().to_le_bytes(),
            budget,
            voice,
            recording: false,
            state: State::Waiting,
            tx: 0,
            rx: 1,
            pending: None,
            sent: Duration::ZERO,
            last_page: (0x13, String::new()),
        })
    }

    /// Feed the selected connection's live outputs, not cached history.
    pub fn observe(&mut self, output: &ConnectionOutput) {
        if matches!(self.state, State::Closing | State::Closed) {
            return;
        }
        self.view.observe(output);
        if self.state == State::Open && !self.view.authorized() {
            self.close();
        }
    }

    /// Queue a final clear-and-close before voluntarily leaving the chat.
    pub fn close(&mut self) {
        self.recording = false;
        self.view
            .observe(&ConnectionOutput::Phase(ConnectionPhase::Disconnected));
        self.last_page.1.clear();
        self.state = match self.state {
            State::Open | State::Closing => State::Closing,
            _ => State::Closed,
        };
    }

    pub fn closed(&self) -> bool {
        self.state == State::Closed
    }

    fn fail(&mut self) {
        self.close();
        self.pending = None;
        self.state = State::Closed;
    }

    fn elapsed(&mut self, now: Duration) -> Option<Duration> {
        let elapsed = now.checked_sub(self.sent);
        if self.tx != 0 && elapsed.is_none_or(|d| d >= EXPIRY) {
            self.fail();
            return None;
        }
        elapsed
    }

    /// Poll periodically with monotonic time, even while a write is pending.
    /// Coalesce token bursts into one current page. Send each value *with
    /// response*, then call write_complete once. Never replay an uncertain write.
    pub fn poll_write(&mut self, now: Duration) -> Option<Vec<u8>> {
        let elapsed = self.elapsed(now)?;
        if self.pending.is_some() || self.closed() {
            return None;
        }
        if self.tx == u32::MAX {
            self.fail();
            return None;
        }
        let open = [self.budget, u8::from(self.voice)];
        let (kind, body): (u8, &[u8]) = if self.state == State::Waiting {
            if !self.view.authorized() {
                return None;
            }
            self.state = State::Open;
            (1, &open)
        } else if self.state == State::Closing {
            (3, &[])
        } else {
            let (kind, text) = match self.view.page() {
                Page::Clear => (0x13, ""),
                Page::Reply(s) => (0x10, s),
                Page::Progress(s) => (0x11, s),
                Page::Alert(s) => (0x12, s),
            };
            if kind == self.last_page.0 && text == self.last_page.1 {
                if elapsed < KEEPALIVE {
                    return None;
                }
                (2, &[])
            } else {
                self.last_page = (kind, text.to_owned());
                (kind, text.as_bytes())
            }
        };
        let mut bytes = Vec::with_capacity(HEADER + body.len());
        bytes.extend_from_slice(&[1, kind, self.tag[0], self.tag[1]]);
        bytes.extend_from_slice(&self.tx.to_le_bytes());
        bytes.extend_from_slice(body);
        self.tx += 1;
        self.sent = now;
        self.pending = Some(kind);
        Some(bytes)
    }

    pub fn write_complete(&mut self, accepted: bool) {
        match self.pending.take() {
            Some(3) => self.state = State::Closed,
            Some(_) if accepted => (),
            _ => self.fail(),
        }
    }

    /// Accept notifications only on this connection's subscribed characteristic.
    /// A lost packet invalidates the utterance, not just one sample.
    pub fn notification<'a>(
        &mut self,
        now: Duration,
        value: &'a [u8],
    ) -> Result<Action<'a>, LinkError> {
        let result = self.consume(now, value);
        if result.is_err() {
            self.fail();
        }
        result
    }

    fn consume<'a>(&mut self, now: Duration, value: &'a [u8]) -> Result<Action<'a>, LinkError> {
        if self.elapsed(now).is_none() || self.state != State::Open || self.pending == Some(1) {
            return Err(LinkError::Closed);
        }
        let [1, kind, lo, hi, a, b, c, d, payload @ ..] = value else {
            return Err(LinkError::Packet);
        };
        if [*lo, *hi] != self.tag || value.len() > usize::from(self.budget) {
            return Err(LinkError::Packet);
        }
        if u32::from_le_bytes([*a, *b, *c, *d]) != self.rx {
            return Err(LinkError::Sequence);
        }
        let action = match (*kind, payload) {
            (0x20, []) => {
                self.view.tap();
                Action::Tap
            }
            (0x21, []) => {
                self.view.previous();
                Action::Previous
            }
            (0x22, []) => {
                self.view.next();
                Action::Next
            }
            (0x23, []) if self.voice && !self.recording => {
                self.recording = true;
                Action::VoiceStart
            }
            (0x24 | 0x25, []) if self.recording => {
                self.recording = false;
                if *kind == 0x24 {
                    Action::VoiceEnd
                } else {
                    Action::VoiceCancel
                }
            }
            (0x26, pcm) if self.recording && !pcm.is_empty() && pcm.len().is_multiple_of(2) => {
                Action::Audio(pcm)
            }
            (0x23..=0x26, _) => return Err(LinkError::Voice),
            _ => return Err(LinkError::Packet),
        };
        self.rx = self.rx.checked_add(1).ok_or(LinkError::Sequence)?;
        Ok(action)
    }
}

#[cfg(test)]
mod tests;

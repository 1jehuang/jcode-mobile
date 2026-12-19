//! A small allowlist of live session events, never a mirror of the transcript.
use crate::{ApiEvent, ConnectionOutput, connection::require_serverless};
use std::collections::VecDeque;

const MAX_PAGES: usize = 32;

#[derive(Debug, PartialEq)]
pub(super) enum Page<'a> {
    Clear,
    Reply(&'a str),
    Progress(&'a str),
    Alert(&'a str),
}

#[derive(Debug, PartialEq)]
enum State {
    Locked,
    Live,
    Accepted,
    Working,
    Progress(String),
    Attention,
    Done,
    Stopped,
}

#[derive(Debug, PartialEq)]
pub(super) struct View {
    session: String,
    width: usize,
    state: State,
    hidden: bool,
    // Newest first. Zero follows the stream, older pages stay pinned until evicted.
    pages: VecDeque<String>,
    back: usize,
    space: bool,
    text_done: bool,
}

impl View {
    pub(super) fn new(session: String, width: usize) -> Self {
        Self {
            session,
            width: width.clamp(12, 24),
            state: State::Locked,
            hidden: false,
            pages: VecDeque::new(),
            back: 0,
            space: false,
            text_done: false,
        }
    }

    fn reset(&mut self, state: State) {
        self.state = state;
        self.pages.clear();
        self.back = 0;
        self.space = false;
        self.text_done = false;
    }

    pub(super) fn authorized(&self) -> bool {
        self.state != State::Locked
    }

    pub(super) fn observe(&mut self, output: &ConnectionOutput) {
        use ApiEvent::*;
        let event = match output {
            ConnectionOutput::Event(event) => event,
            ConnectionOutput::Phase(crate::ConnectionPhase::Connected) => return,
            ConnectionOutput::Phase(_) => return self.reset(State::Locked),
            _ => return,
        };
        match event {
            RuntimeInfo { session_id, .. } if session_id == &self.session => {
                if self.session.is_empty() || require_serverless(event, &self.session).is_err() {
                    self.reset(State::Locked);
                } else if !self.authorized() {
                    self.state = State::Live;
                }
            }
            _ if !self.authorized() => {}
            // A provider change can revoke authorization, but only RuntimeInfo grants it.
            ModelInfo {
                session_id,
                provider,
                ..
            } if session_id == &self.session && provider.as_deref() != Some("serverless") => {
                self.reset(State::Locked);
            }
            MessageAccepted { session_id } if session_id == &self.session => {
                self.reset(State::Accepted)
            }
            PermissionRequest { session_id, .. } | WakeRequested { session_id, .. }
                if session_id == &self.session =>
            {
                self.state = State::Attention
            }
            ToolStart { session_id, .. }
            | BackgroundProgress {
                session_id,
                done: false,
                ..
            } if session_id == &self.session => {
                if self.state == State::Done {
                    self.reset(State::Working);
                }
                self.state = match event {
                    BackgroundProgress {
                        percent: Some(n), ..
                    } if (0.0..=100.0).contains(n) => {
                        State::Progress(format!("WORK {} PCT", *n as u8))
                    }
                    _ => State::Working,
                };
                self.text_done |= matches!(event, ToolStart { .. });
            }
            TextDelta {
                session_id, text, ..
            }
            | TextReplace {
                session_id, text, ..
            } if session_id == &self.session => {
                if self.text_done || matches!(event, TextReplace { .. }) {
                    self.reset(State::Live);
                }
                self.state = State::Live;
                self.append(text);
            }
            TextDone { session_id, .. } if session_id == &self.session => self.text_done = true,
            TurnStopped { session_id, .. } if session_id == &self.session => {
                self.reset(State::Stopped)
            }
            // A stopped turn also emits TurnDone. Don't replace the alert with success.
            TurnDone { session_id, .. }
                if session_id == &self.session && self.state != State::Stopped =>
            {
                self.state = State::Done;
                self.text_done = true;
            }
            _ => {}
        }
    }

    fn append(&mut self, text: &str) {
        for ch in text.chars().map(|c| c.to_ascii_uppercase()) {
            if !matches!(ch, 'A'..='Z' | '0'..='9' | '.' | '-' | '?' | '!' | ':') {
                // Defer separators across deltas. Never pad a page or emit a blank one.
                self.space = true;
                continue;
            }
            if self
                .pages
                .front()
                .is_none_or(|p| p.len() + usize::from(self.space) >= self.width)
            {
                if self.pages.len() == MAX_PAGES {
                    self.pages.pop_back();
                }
                self.pages.push_front(String::with_capacity(self.width));
                if self.back > 0 {
                    self.previous();
                }
                self.space = false;
            }
            let page = self.pages.front_mut().unwrap();
            if self.space {
                page.push(' ');
                self.space = false;
            }
            page.push(ch);
        }
    }

    pub(super) fn page(&self) -> Page<'_> {
        if self.hidden {
            return Page::Clear;
        }
        match self.state {
            State::Locked => Page::Clear,
            State::Accepted => Page::Progress("ACCEPTED"),
            State::Working => Page::Progress("WORKING"),
            State::Progress(ref text) => Page::Progress(text),
            State::Attention => Page::Alert("CHECK PHONE"),
            State::Stopped => Page::Alert("STOPPED"),
            State::Done if self.pages.is_empty() => Page::Progress("DONE"),
            _ => self
                .pages
                .get(self.back)
                .map_or(Page::Clear, |s| Page::Reply(s)),
        }
    }

    pub(super) fn tap(&mut self) {
        self.hidden = !self.hidden;
    }

    pub(super) fn previous(&mut self) {
        self.back = (self.back + 1).min(self.pages.len().saturating_sub(1));
    }

    pub(super) fn next(&mut self) {
        self.back = self.back.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConnectionPhase;
    use serde_json::{Value, json};

    fn send(view: &mut View, mut value: Value) {
        if value.get("session_id").is_none() {
            value["session_id"] = json!("s");
        }
        let event: ApiEvent = serde_json::from_value(value).unwrap();
        assert_ne!(event, ApiEvent::Unknown);
        view.observe(&ConnectionOutput::Event(event));
    }

    fn authorize(view: &mut View) {
        send(
            view,
            json!({"ev":"runtime_info", "provider":"serverless", "routes":[], "account_label":"private"}),
        );
        assert!(view.authorized());
    }

    fn active(width: usize) -> View {
        let mut view = View::new("s".into(), width);
        authorize(&mut view);
        view
    }

    fn delta(view: &mut View, text: &str) {
        send(view, json!({"ev":"text_delta", "text":text}));
    }

    #[test]
    fn only_selected_runtime_can_unlock_or_revoke() {
        let mut v = View::new("s".into(), 12);
        send(
            &mut v,
            json!({"ev":"runtime_info", "session_id":"other", "provider":"serverless", "routes":[]}),
        );
        send(&mut v, json!({"ev":"model_info", "provider":"serverless"}));
        delta(&mut v, "too early");
        assert!(!v.authorized());
        authorize(&mut v);
        assert_eq!(v.page(), Page::Clear);
        delta(&mut v, "hello ");
        for mut other in [
            json!({"ev":"runtime_info", "provider":"wrong", "routes":[]}),
            json!({"ev":"message_accepted"}),
            json!({"ev":"text_delta", "text":"not ours"}),
            json!({"ev":"text_replace", "text":"not ours"}),
            json!({"ev":"tool_start", "call_id":"1", "name":"private"}),
            json!({"ev":"turn_done"}),
        ] {
            other["session_id"] = json!("other");
            send(&mut v, other);
            assert_eq!(v.page(), Page::Reply("HELLO"));
        }
        authorize(&mut v);
        delta(&mut v, "world!");
        assert_eq!(v.page(), Page::Reply("HELLO WORLD!"));
        for wrong in [
            json!({"ev":"runtime_info", "provider":"other", "model":"serverless", "routes":[]}),
            json!({"ev":"runtime_info", "routes":[]}),
            json!({"ev":"model_info", "provider":"other"}),
        ] {
            send(&mut v, wrong);
            assert!(!v.authorized());
            assert_eq!(v.page(), Page::Clear);
            authorize(&mut v);
            assert_eq!(v.page(), Page::Clear);
        }
    }

    #[test]
    fn reconnect_requires_new_identity_and_preserves_privacy() {
        let mut v = active(12);
        for phase in [
            ConnectionPhase::Disconnected,
            ConnectionPhase::Sleeping,
            ConnectionPhase::Reconnecting { attempt: 1 },
            ConnectionPhase::Failed {
                reason: "private".into(),
            },
        ] {
            delta(&mut v, "old");
            v.tap();
            v.observe(&ConnectionOutput::Phase(phase));
            v.observe(&ConnectionOutput::Phase(ConnectionPhase::Connected));
            assert!(!v.authorized());
            delta(&mut v, "early");
            authorize(&mut v);
            delta(&mut v, "new");
            assert_eq!(v.page(), Page::Clear);
            v.tap();
            assert_eq!(v.page(), Page::Reply("NEW"));
        }
    }

    #[test]
    fn public_text_only_and_generic_turn_status() {
        let mut v = active(24);
        send(&mut v, json!({"ev":"message_accepted"}));
        assert_eq!(v.page(), Page::Progress("ACCEPTED"));
        for private in [
            json!({"ev":"history", "messages":[{"role":"user", "content":"prompt"}]}),
            json!({"ev":"reasoning_delta", "text":"private"}),
            json!({"ev":"tool_input_delta", "call_id":"1", "delta":"private"}),
            json!({"ev":"tool_done", "call_id":"1", "name":"private", "output":"private"}),
        ] {
            send(&mut v, private);
            assert_eq!(v.page(), Page::Progress("ACCEPTED"));
        }
        send(
            &mut v,
            json!({"ev":"permission_request", "request_id":"1", "tool_name":"secret", "description":"allow?"}),
        );
        assert_eq!(v.page(), Page::Alert("CHECK PHONE"));
        send(
            &mut v,
            json!({"ev":"background_progress", "task_id":"1", "label":"secret", "summary":"private", "percent":42.3}),
        );
        assert_eq!(v.page(), Page::Progress("WORK 42 PCT"));
        send(
            &mut v,
            json!({"ev":"background_progress", "task_id":"1", "label":"secret", "summary":"private"}),
        );
        assert_eq!(v.page(), Page::Progress("WORKING"));
        delta(&mut v, "public");
        send(
            &mut v,
            json!({"ev":"tool_start", "name":"private", "call_id":"1"}),
        );
        assert_eq!(v.page(), Page::Progress("WORKING"));
        send(&mut v, json!({"ev":"turn_done"}));
        assert_eq!(v.page(), Page::Reply("PUBLIC"));
        send(&mut v, json!({"ev":"message_accepted"}));
        send(&mut v, json!({"ev":"turn_done"}));
        assert_eq!(v.page(), Page::Progress("DONE"));
        delta(&mut v, "partial");
        send(
            &mut v,
            json!({"ev":"turn_stopped", "reason":"interrupted", "message":"private"}),
        );
        assert_eq!(v.page(), Page::Alert("STOPPED"));
        send(&mut v, json!({"ev":"turn_done"}));
        assert_eq!(v.page(), Page::Alert("STOPPED"));
    }

    #[test]
    fn message_boundaries_and_retractions_discard_all_older_pages() {
        let mut v = active(12);
        delta(&mut v, "abcdefghijkl  ");
        assert_eq!(v.page(), Page::Reply("ABCDEFGHIJKL"));
        delta(&mut v, "\txyz");
        assert_eq!(v.page(), Page::Reply("XYZ"));
        v.previous();
        send(
            &mut v,
            json!({"ev":"text_replace", "text":"\nA☀_🛰b\t 0.-?!:  "}),
        );
        v.previous();
        assert_eq!(v.page(), Page::Reply("A B 0.-?!:"));
        send(&mut v, json!({"ev":"text_done"}));
        delta(&mut v, "next");
        assert_eq!(v.page(), Page::Reply("NEXT"));
        send(&mut v, json!({"ev":"text_done"}));
        send(&mut v, json!({"ev":"text_replace", "text":""}));
        v.previous();
        assert_eq!(v.page(), Page::Clear);
    }

    #[test]
    fn negotiated_width_and_following_resume_at_latest_page() {
        for width in 12..=24 {
            let mut v = active(width);
            let first = "A".repeat(width);
            let second = "B".repeat(width);
            delta(&mut v, &first);
            delta(&mut v, &second);
            assert_eq!(v.page(), Page::Reply(&second));
            v.previous();
            v.previous();
            delta(&mut v, "c");
            assert_eq!(v.page(), Page::Reply(&first));
            v.next();
            assert_eq!(v.page(), Page::Reply(&second));
            v.next();
            v.next();
            assert_eq!(v.page(), Page::Reply("C"));
            v.tap();
            delta(&mut v, &"d".repeat(width));
            assert_eq!(v.page(), Page::Clear);
            v.tap();
            assert_eq!(v.page(), Page::Reply("D"));
        }
    }

    #[test]
    fn rolling_cutoff_clamps_the_reader_to_the_oldest_retained_page() {
        let mut v = active(12);
        delta(&mut v, "aaaaaaaaaaaabbbbbbbbbbbb");
        v.previous();
        delta(&mut v, &"c".repeat(12 * (MAX_PAGES - 1)));
        v.previous();
        assert_eq!(v.page(), Page::Reply("BBBBBBBBBBBB"));
        delta(&mut v, &"d".repeat(100_000));
        assert_eq!(v.pages.len(), MAX_PAGES);
        assert!(v.pages.iter().all(|p| p.len() <= 12));
        assert_eq!(v.page(), Page::Reply("DDDDDDDDDDDD"));
    }
}

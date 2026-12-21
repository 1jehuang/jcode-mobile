//! Review is a read-only view of the open tabs. A running turn has no rank:
//! neither wrapping, attention flags nor a completed plan can surface it.
use super::*;
use crate::app::{sidebar::now_ms, synced_sessions::LIVE_FOR_MS, tab_metrics::Metrics};
use jcode_mobile_core::{
    ApiEvent, ConnectionOutput, agents::AgentState, connection::session_is_busy,
    mobile_sync::SyncedSession, session::ToolStatus,
};
use std::cmp::Reverse;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Priority {
    Finished(Reverse<Option<u64>>),
    Waiting,
    Error,
    Idle,
}

impl MobileApp {
    /// A catalog can be the only evidence of a running Cloud turn before
    /// attach. A partial list omitting an ID is not evidence that it stopped.
    pub(in crate::app) fn note_review_cloud_activity(&mut self, batch: &[ConnectionOutput]) {
        let busy = &mut self.feel.review_busy_cloud;
        for output in batch {
            match output {
                ConnectionOutput::StartupSessions(rows)
                | ConnectionOutput::Event(ApiEvent::Sessions { sessions: rows }) => {
                    for row in rows {
                        if session_is_busy(&row.status) {
                            busy.insert(row.session_id.clone());
                        } else {
                            busy.remove(&row.session_id);
                        }
                    }
                }
                ConnectionOutput::Event(ApiEvent::Attached { session }) => {
                    // SessionState owns the attached tab's processing flag.
                    busy.remove(&session.session_id);
                }
                ConnectionOutput::Event(ApiEvent::TurnDone { session_id, .. }) => {
                    busy.remove(session_id);
                }
                _ => {}
            }
        }
    }

    /// Reuse the inventory timer and an already connected Cloud socket. Never
    /// start a connection or wake a sleeping VM to check an unopened tab.
    pub(in crate::app) fn refresh_review_cloud(&self) {
        if !self.parked.iter().any(|p| {
            p.lazy_startup
                && p.session.session_id.is_some()
                && self.computer_session(p.id).is_none()
        }) && self.feel.review_busy_cloud.is_empty()
        {
            return;
        }
        let links = std::iter::once((&self.session, &self.connection))
            .chain(self.parked.iter().map(|p| (&p.session, &p.connection)));
        if let Some(link) = links
            .filter(|(s, _)| s.phase == ConnectionPhase::Connected)
            .find_map(|(_, link)| link.as_ref())
        {
            link.send(|id| Request::ListSessions { id });
        }
    }

    /// A parked computer tab may have no history poll. Prefer a newer live
    /// report from that computer, even after the first focus clears lazy_startup.
    /// Do not rewrite the seed, the outbox or the poll's delivery flags.
    fn review_computer_busy(&self, id: u64, seed: &SyncedSession, now: u64) -> bool {
        let polled = self.computer_context_poll_ms(id);
        let seen = self.synced.last_live(&seed.session_id);
        let row = seen
            .filter(|&at| now.saturating_sub(at) <= LIVE_FOR_MS)
            .and_then(|at| {
                self.synced
                    .sessions
                    .iter()
                    .filter(|row| {
                        row.session_id == seed.session_id
                            && row.host == seed.host
                            && row.can_message()
                            && (row.updated_at_ms > seed.updated_at_ms
                                || (row.updated_at_ms == seed.updated_at_ms && Some(at) > polled))
                    })
                    .max_by_key(|row| row.updated_at_ms)
            });
        // last_live alone is keyed by ID. A namesake on a different host
        // or a late inventory older than the preview cannot make it ready.
        if let Some((at, revision)) = self.review_busy_preview(id)
            && now.saturating_sub(at) <= LIVE_FOR_MS
            && !row.is_some_and(|r| {
                r.updated_at_ms > revision || (r.updated_at_ms == revision && seen > Some(at))
            })
        {
            return true;
        }
        row.unwrap_or(seed).busy
    }

    fn review_agent(
        &self,
        session: &SessionState,
        computer: Option<&SyncedSession>,
        now: u64,
    ) -> Option<AgentState> {
        let agents = self.agents_status.as_ref()?;
        let age = (now / 1000) as i64 - agents.updated_at.max(0);
        if agents.updated_at <= 0 || !(0..=45).contains(&age) {
            return None;
        }
        let id = session.session_id.as_deref()?;
        let item = agents.items.iter().find(|item| {
            item.id == id
                && item.origin.as_deref().is_none_or(|origin| match computer {
                    Some(row) => row
                        .host
                        .as_deref()
                        .is_some_and(|host| host.eq_ignore_ascii_case(origin)),
                    None => origin.eq_ignore_ascii_case("Cloud"),
                })
        })?;
        // A socket or live stop observed since the summary wins over it.
        if session
            .turn_finished_at_ms
            .is_some_and(|end| end <= now && end > (agents.updated_at as u64).saturating_mul(1000))
        {
            return None;
        }
        Some(item.state)
    }

    pub(super) fn review_priority(
        &self,
        id: u64,
        session: &SessionState,
        lazy: bool,
        now: u64,
    ) -> Option<Priority> {
        let computer = self.computer_session(id);
        if session.is_reasoning
            || match computer {
                None => {
                    session.is_processing
                        || session
                            .session_id
                            .as_ref()
                            .is_some_and(|sid| self.feel.review_busy_cloud.contains(sid))
                }
                Some(seed) => {
                    (session.is_processing && !seed.busy)
                        || self.review_computer_busy(id, seed, now)
                }
            }
        {
            return None;
        }
        // A reader can be parked on an older page. Inspect the newest snapshot
        // without installing it, fetching history or disturbing that scroll.
        let waiting = self.review_waiting_tail(id);
        let rows = waiting.map_or(session.transcript.as_slice(), |tail| tail.entries());
        let last = rows
            .iter()
            .rev()
            .find(|row| matches!(row.role, Role::Assistant | Role::User));
        if last.is_some_and(|row| {
            row.is_streaming
                || row.tool_calls.iter().any(|tool| {
                    matches!(
                        tool.status,
                        ToolStatus::Running | ToolStatus::StreamingInput
                    )
                })
        }) {
            return None;
        }
        match self.review_agent(session, computer, now) {
            Some(AgentState::Running) => return None,
            Some(AgentState::Waiting) => return Some(Priority::Waiting),
            Some(AgentState::Error) => return Some(Priority::Error),
            None => {}
        }
        if session.error_banner.is_some() {
            return Some(Priority::Error);
        }
        let end = session
            .turn_finished_at_ms
            .filter(|&ms| ms > 0 && ms <= now);
        // A connected, parked computer observes a live stop through a metadata
        // poll before its new rows arrive. Never date a reply from a list sync.
        let stopped = computer.is_some_and(|row| row.can_message()) && end.is_some();
        let reply = last.is_some_and(|row| {
            row.role == Role::Assistant
                && row.tool_calls.is_empty()
                && (!row.text.trim().is_empty()
                    || !waiting
                        .map_or_else(
                            || session.images_for(row.id),
                            |tail| tail.images_for(row.id),
                        )
                        .is_empty())
        });
        let plan = lazy
            && rows.is_empty()
            && computer.is_some()
            && Metrics::read(session, computer).complete();
        Some(if stopped || reply || plan {
            Priority::Finished(Reverse(end))
        } else {
            Priority::Idle
        })
    }

    pub(super) fn review_active_ready(&self) -> bool {
        self.review_priority(self.active_tab, &self.session, false, now_ms())
            .is_some()
    }
}

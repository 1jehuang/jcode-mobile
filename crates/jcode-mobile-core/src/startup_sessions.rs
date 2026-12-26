//! Shared policy for startup attach and parked cloud tabs.
use jcode_sdk::SessionInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// Tab numbers are process-local. Never treat a computer transcript ID as
/// permission to attach to a Cloud workspace with the same ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    Computer(String),
    Cloud(String),
}

impl Tab {
    pub fn id(&self) -> &str {
        match self {
            Self::Computer(id) | Self::Cloud(id) => id,
        }
    }
}

/// Review is local to this phone. Identically named sessions on different
/// computers (or in Cloud) must not move together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewSession {
    Cloud(String),
    Computer { host: Option<String>, id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabHistory {
    pub selected: Option<Tab>,
    pub selected_at_ms: u64,
    /// Older reporters only identify the currently focused session.
    pub last_laptop: Option<String>,
    dismissed: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    backlog: Vec<ReviewSession>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mobile_prompts: Vec<(ReviewSession, u64)>,
}

impl TabHistory {
    pub fn record_mobile_prompt(&mut self, source: ReviewSession, at_ms: u64) {
        self.mobile_prompts.insert(0, (source, at_ms));
        self.mobile_prompts.truncate(128);
    }

    /// Newest handoff first, including repeated prompts to the same session.
    pub fn mobile_prompts(&self) -> impl Iterator<Item = (&ReviewSession, u64)> {
        self.mobile_prompts.iter().map(|(source, at)| (source, *at))
    }

    pub fn in_backlog(&self, session: &ReviewSession) -> bool {
        self.backlog.contains(session)
    }

    /// Moving a conversation is not a close or a change of focus. Keep the
    /// last inventory's worth of deferrals, including temporarily closed tabs.
    pub fn set_backlog(&mut self, session: ReviewSession, deferred: bool) -> bool {
        if let Some(i) = self.backlog.iter().position(|s| *s == session) {
            if deferred {
                return false;
            }
            self.backlog.remove(i);
        } else if deferred {
            if self.backlog.len() >= 500 {
                self.backlog.remove(0);
            }
            self.backlog.push(session);
        } else {
            return false;
        }
        true
    }

    pub fn select(&mut self, tab: Tab, at: u64) {
        self.dismissed.remove(tab.id());
        self.selected = Some(tab);
        self.selected_at_ms = at;
    }

    pub fn dismiss(&mut self, id: String, now: u64) {
        if self.selected.as_ref().is_some_and(|tab| tab.id() == id) {
            self.selected = None;
        }
        self.dismissed.insert(id, now);
        // Bound the device-side record to one inventory's worth of closes.
        if self.dismissed.len() > 500 {
            let oldest = self
                .dismissed
                .iter()
                .min_by_key(|(_, time)| **time)
                .unwrap()
                .0
                .clone();
            self.dismissed.remove(&oldest);
        }
    }

    pub fn dismissed(&self, id: &str) -> bool {
        self.dismissed.contains_key(id)
    }

    pub fn refocused(&mut self, id: &str, at: u64) -> bool {
        if self.dismissed.get(id).is_some_and(|&closed| at > closed) {
            self.dismissed.remove(id);
            return true;
        }
        false
    }

    pub(crate) fn cloud_target(&self, sessions: &[SessionInfo], now: u64) -> Option<String> {
        let preferred = match &self.selected {
            Some(Tab::Cloud(id)) => Some(id),
            _ => None,
        };
        recent(sessions, now)
            .into_iter()
            .filter(|s| !self.dismissed(&s.session_id))
            .min_by_key(|s| preferred != Some(&s.session_id))
            .map(|s| s.session_id.clone())
    }
}

/// A fresh cloud connection has an ID, directory and last-active timestamp
/// before there is a saved conversation. Don't restore that placeholder on
/// every startup. Older catalogs can omit size even for real conversations.
pub fn has_history(s: &SessionInfo) -> bool {
    if crate::connection::session_is_busy(&s.status) {
        return true;
    }
    if let Some(bytes) = s.transcript_bytes {
        return bytes != 0;
    }
    s.status != "attached"
        || s.updated_at_ms.is_some_and(|t| t > 0)
        || s.saved
        || [&s.title, &s.save_label]
            .iter()
            .any(|s| s.as_deref().is_some_and(|v| !v.trim().is_empty()))
        || s.edit_stats.is_some_and(|e| e.added > 0 || e.removed > 0)
}

pub fn recent(sessions: &[SessionInfo], now: u64) -> Vec<&SessionInfo> {
    let mut rows: Vec<_> = sessions
        .iter()
        .filter_map(|s| {
            if s.archived
                || s.parent_session_id.is_some()
                || s.session_id.trim().is_empty()
                || !has_history(s)
            {
                return None;
            }
            let time = [s.updated_at_ms, s.last_active_at_ms]
                .into_iter()
                .flatten()
                .filter_map(|v| u64::try_from(v).ok())
                .filter(|v| *v > 0)
                .max()
                .or_else(|| {
                    s.session_id
                        .split('_')
                        .filter_map(|part| part.parse::<u64>().ok())
                        .find(|v| (1_000_000_000_000..10_000_000_000_000).contains(v))
                })?;
            (time >= now.saturating_sub(DAY_MS) && time <= now).then_some((time, s))
        })
        .collect();
    rows.sort_by_key(|(time, s)| (std::cmp::Reverse(*time), &s.session_id));
    rows.into_iter().map(|(_, s)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mobile_prompts_keep_the_last_128_handoffs_including_repeats() {
        let mut history: TabHistory = serde_json::from_value(json!({
            "selected": null, "selected_at_ms": 0, "dismissed": {}
        }))
        .unwrap();
        assert_eq!(history.mobile_prompts().count(), 0);
        let computer = |host: &str| ReviewSession::Computer {
            host: Some(host.into()),
            id: "same".into(),
        };
        let cloud = ReviewSession::Cloud("same".into());
        for at in 1..=128 {
            history.record_mobile_prompt(cloud.clone(), at);
        }
        history.record_mobile_prompt(computer("Laptop"), 129);
        history.record_mobile_prompt(computer("Desktop"), 130);
        let mut events = history.mobile_prompts();
        assert_eq!(events.next(), Some((&computer("Desktop"), 130)));
        assert_eq!(events.next(), Some((&computer("Laptop"), 129)));
        assert!(events.eq((3..=128).rev().map(|at| (&cloud, at))));
    }

    #[test]
    fn backlog_is_orthogonal_to_focus_and_separates_namesakes() {
        let mut history: TabHistory = serde_json::from_value(json!({
            "selected": {"Cloud": "same"}, "selected_at_ms": 7, "dismissed": {}
        }))
        .unwrap();
        let computer = |host: &str| ReviewSession::Computer {
            host: Some(host.to_owned()),
            id: "same".into(),
        };
        assert!(!history.in_backlog(&computer("Laptop")));
        assert!(history.set_backlog(computer("Laptop"), true));
        assert!(!history.set_backlog(computer("Laptop"), true));
        assert!(!history.in_backlog(&computer("Desktop")));
        assert!(!history.in_backlog(&ReviewSession::Cloud("same".into())));
        assert_eq!(history.selected_at_ms, 7);
        assert_eq!(history.selected, Some(Tab::Cloud("same".into())));
        assert!(!history.dismissed("same"));
        history.dismiss("same".into(), 8);
        history.select(Tab::Computer("same".into()), 9);
        assert!(history.in_backlog(&computer("Laptop")));
        assert!(history.set_backlog(computer("Laptop"), false));
        assert!(!history.set_backlog(computer("Laptop"), false));
        assert!(
            serde_json::to_value(history)
                .unwrap()
                .get("backlog")
                .is_none()
        );
    }

    #[test]
    fn prefer_the_last_mobile_cloud_tab_only_in_the_eligible_live_catalog() {
        let rows: Vec<SessionInfo> = serde_json::from_value(json!([
            {"session_id":"newest", "status":"idle", "updated_at_ms":99},
            {"session_id":"chosen", "status":"idle", "updated_at_ms":88},
            {"session_id":"archived", "status":"idle", "updated_at_ms":90, "archived":true}
        ]))
        .unwrap();
        let mut tabs = TabHistory::default();
        for tab in [
            Tab::Computer("chosen".into()),
            Tab::Cloud("gone".into()),
            Tab::Cloud("archived".into()),
        ] {
            tabs.select(tab, 100);
            assert_eq!(tabs.cloud_target(&rows, 100).as_deref(), Some("newest"));
        }
        tabs.select(Tab::Cloud("chosen".into()), 100);
        assert_eq!(tabs.cloud_target(&rows, 100).as_deref(), Some("chosen"));
        tabs.dismiss("chosen".into(), 101);
        assert_eq!(tabs.cloud_target(&rows, 102).as_deref(), Some("newest"));
        tabs.dismiss("newest".into(), 102);
        assert_eq!(tabs.cloud_target(&rows, 103), None);
        assert!(!tabs.refocused("chosen", 101));
        assert!(tabs.refocused("chosen", 102));
        assert!(!tabs.dismissed("chosen"));
    }

    #[test]
    fn empty_attachments_are_not_restored_but_old_catalogs_still_work() {
        let sessions: Vec<SessionInfo> = serde_json::from_value(json!([
            {"session_id":"blank", "status":"attached", "working_dir":"/repo", "last_active_at_ms":90, "user_connected":true},
            {"session_id":"zero", "status":"idle", "transcript_bytes":0, "updated_at_ms":80},
            {"session_id":"old", "status":"idle", "last_active_at_ms":60},
            {"session_id":"active", "status":"processing", "last_active_at_ms":70},
            {"session_id":"real", "status":"attached", "transcript_bytes":12, "last_active_at_ms":95},
            {"session_id":"saved", "status":"attached", "saved":true, "last_active_at_ms":40}
        ])).unwrap();
        assert_eq!(
            recent(&sessions, 100)
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>(),
            ["real", "active", "old", "saved"]
        );
    }

    #[test]
    fn recent_cloud_sessions_use_latest_activity_and_inclusive_day_boundary() {
        let now = 1_800_000_000_000u64;
        let cutoff = now - DAY_MS;
        let sessions: Vec<SessionInfo> = serde_json::from_value(json!([
            {"session_id":"old","status":"running","updated_at_ms":cutoff-1,"saved":true},
            {"session_id":"boundary","status":"idle","updated_at_ms":cutoff},
            {"session_id":"recent","status":"idle","updated_at_ms":cutoff-1,"last_active_at_ms":now},
            {"session_id":format!("session_fox_{}_ab",cutoff+1),"status":"idle"},
            {"session_id":"archived","status":"idle","updated_at_ms":now,"archived":true},
            {"session_id":"worker","status":"running","updated_at_ms":now,"parent_session_id":"recent"},
            {"session_id":"unknown","status":"idle"},
            {"session_id":"future","status":"idle","updated_at_ms":now+1}
        ])).unwrap();
        let ids: Vec<_> = recent(&sessions, now)
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "recent",
                &format!("session_fox_{}_ab", cutoff + 1),
                "boundary"
            ]
        );
    }
}

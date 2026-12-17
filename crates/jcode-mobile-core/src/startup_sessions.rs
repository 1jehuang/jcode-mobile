//! Shared policy for startup attach and parked cloud tabs.
use jcode_sdk::SessionInfo;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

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

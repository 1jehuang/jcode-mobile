//! Shared policy for startup attach and parked cloud tabs.
use jcode_sdk::SessionInfo;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

pub fn recent(sessions: &[SessionInfo], now: u64) -> Vec<&SessionInfo> {
    let mut rows: Vec<_> = sessions
        .iter()
        .filter_map(|s| {
            if s.archived || s.parent_session_id.is_some() || s.session_id.trim().is_empty() {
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

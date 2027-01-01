//! A direct runtime notice is display-only. Keep the original detail for
//! accessibility, but do not spend a whole phone row repeating "waiting".
use super::SessionState;

impl SessionState {
    pub fn cloud_activity<'a>(&'a self, phase: &str) -> Option<(&'a str, String)> {
        // Do not displace a running tool, retry, streaming progress or warning.
        if !self.live_direct_turn() || !matches!(phase,
            "waiting for serverless reply" | "waiting for reply" | "waiting for response"
            | "working" | "serverless_wait" | "responding") {
            return None;
        }
        compact(self.status_detail.as_deref()?)
    }
}

// Parse only the locally projected presentation grammar. Never interpret
// these strings as protocol offers, receipts or other execution evidence.
fn compact(detail: &str) -> Option<(&str, String)> {
    let (names, protocol) = detail.rsplit_once(" · protocol ≥")?;
    let protocol = protocol.parse::<u16>().ok().filter(|n| *n > 0)?;
    if let Some(current) = names.strip_prefix("Cloud ") {
        return Some(("Cloud", format!("{current} · protocol ≥{protocol}")));
    }
    let (stage, route) = names.split_once(" · ")?;
    let (from, to) = route.split_once(" → ")?;
    let version = |label: &str| label.split_whitespace().next().map(str::to_owned);
    let (mut current, mut target) = (version(from)?, version(to)?);
    if current == target {
        // A rebuild of the same semver must not look like a no-op.
        current = revision(from)?;
        target = revision(to)?;
    }
    Some((stage, format!("{current}→{target} · p{protocol}+")))
}

fn revision(label: &str) -> Option<String> {
    let (_, id) = label.split_once(" (")?;
    Some(id.strip_suffix(')')?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_labels_keep_the_boundary_and_both_runtimes_on_one_line() {
        for (detail, phase, label) in [
            ("Cloud 1.11.439 (abcdef1) · protocol ≥1", "Cloud", "1.11.439 (abcdef1) · protocol ≥1"),
            ("Waiting for tasks · 1.11.439 (abcdef1) → 1.12.2 (123abcd) · protocol ≥2", "Waiting for tasks", "1.11.439→1.12.2 · p2+"),
            ("Moving turn · 1.12.2 (abcdef1) → 1.12.2 (123abcd) · protocol ≥2", "Moving turn", "abcdef1→123abcd · p2+"),
        ] {
            assert_eq!(compact(detail), Some((phase, label.to_owned())));
            assert!(phase.len() + label.chars().count() <= 38);
        }
        assert!(compact("fresh websocket").is_none());
        let s = SessionState { status_detail: Some("Cloud 1 · protocol ≥1".into()), ..Default::default() };
        assert!(s.cloud_activity("working").is_none());
    }
}

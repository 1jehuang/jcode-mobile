//! Display-only runtime hints. No untyped gateway strings, handoff lists or
//! action URLs cross the local SDK bridge. In particular, "moving" is not a
//! receipt, and a newer advertised protocol is not a request to install code.
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
struct Snapshot {
    current: Version,
    target: Option<Version>,
    stage: String,
}

#[derive(Deserialize)]
struct Version {
    revision: String,
    semver: String,
    min_protocol: u16,
    protocol: u16,
    checkpoint: u16,
}

impl Version {
    fn label(&self) -> Option<String> {
        if self.min_protocol == 0
            || self.min_protocol > self.protocol
            || self.checkpoint == 0
            || !(1..=48).contains(&self.semver.len())
            || !self.semver.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        {
            return None;
        }
        if self.revision == "unknown" {
            return Some(self.semver.clone());
        }
        if !(7..=40).contains(&self.revision.len()) || !self.revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(format!("{} ({})", self.semver, &self.revision[..7]))
    }
}

fn detail(value: serde_json::Value) -> Option<String> {
    let Snapshot { current, target, stage } = serde_json::from_value(value).ok()?;
    let from = current.label()?;
    let stage = match stage.as_str() {
        "running" if target.is_none() => return Some(format!("Cloud {from} · protocol ≥{}", current.min_protocol)),
        "waiting" => "Update pending",
        "client_update" => "App update needed",
        "checkpoint_mismatch" => "Incompatible checkpoint",
        "connection_bound" => "Tied to this connection",
        "grant_expiring" => "Authorization expiring",
        "unknown_outcome" => "Outcome unknown",
        "waiting_for_tasks" => "Waiting for tasks",
        "waiting_for_input" => "Waiting for input",
        "workspace_bound" => "Tied to this workspace",
        "authorization_bound" => "Tied to this authorization",
        "state_too_large" => "Turn too large to move",
        "moving" => "Moving turn",
        _ => return None,
    };
    let target = target?;
    Some(format!("{stage} · {from} → {} · protocol ≥{}", target.label()?, target.min_protocol))
}

// Decode the optional projection independently. An unknown stage, malformed
// version or mismatched protocol range must not lose the surrounding events.
pub(super) fn status<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(detail(serde_json::Value::deserialize(d)?))
}

#[cfg(test)]
mod tests {
    use super::detail;
    use serde_json::{Value, json};

    fn snapshot() -> Value {
        json!({
            "current":{"revision":"unknown", "semver":"1.11.439", "min_protocol":1, "protocol":2, "checkpoint":1},
            "target":{"revision":"ABCDEF123", "semver":"1.12.2-rc+9", "min_protocol":2, "protocol":3, "checkpoint":1,
                "handoffs":["private"], "url":"https://invalid.example"},
            "stage":"waiting", "message":"private"
        })
    }

    #[test]
    fn only_locally_named_stages_and_validated_identifiers_are_visible() {
        let mut value = snapshot();
        for stage in [
            "waiting",
            "client_update",
            "checkpoint_mismatch",
            "connection_bound",
            "grant_expiring",
            "unknown_outcome",
            "waiting_for_tasks",
            "waiting_for_input",
            "workspace_bound",
            "authorization_bound",
            "state_too_large",
            "moving",
        ] {
            value["stage"] = json!(stage);
            let text = detail(value.clone()).unwrap();
            assert!(text.ends_with(" · 1.11.439 → 1.12.2-rc+9 (ABCDEF1) · protocol ≥2"));
            assert!(!text.contains("private") && !text.contains("https://"));
        }
        value["stage"] = json!("future_stage");
        assert_eq!(detail(value.clone()), None);
        value["stage"] = json!("running");
        value.as_object_mut().unwrap().remove("target");
        assert_eq!(detail(value.clone()).as_deref(), Some("Cloud 1.11.439 · protocol ≥1"));
        value["stage"] = json!("moving");
        assert_eq!(detail(value), None);
    }

    #[test]
    fn malformed_current_or_target_is_not_a_display_snapshot() {
        for side in ["current", "target"] {
            for (field, bad) in [
                ("revision", json!("abcdef")),
                ("revision", json!("a".repeat(41))),
                ("revision", json!("bad_hex")),
                ("semver", json!("")),
                ("semver", json!("x".repeat(49))),
                ("semver", json!("v1\nunsafe")),
                ("semver", json!("1/2")),
                ("semver", json!("１")),
                ("checkpoint", json!(0)),
                ("checkpoint", json!(65536)),
                ("min_protocol", json!(0)),
                ("min_protocol", json!(4)),
                ("protocol", json!(0)),
                ("protocol", json!(65536)),
                ("protocol", json!("2")),
            ] {
                let mut value = snapshot();
                value[side][field] = bad;
                assert_eq!(detail(value), None, "{side}.{field}");
            }
        }
    }
}

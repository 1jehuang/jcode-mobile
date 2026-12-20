//! Display-only execution facts. The gateway owns identity, ordering and
//! activity. These labels must never become a route, host to contact or path.
use serde::{Deserialize, Deserializer};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentKind {
    Sandbox,
    Device,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentState {
    Busy,
    Idle,
    Offline,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ExecutionEnvironment {
    pub kind: EnvironmentKind,
    pub name: String,
    pub state: EnvironmentState,
}

impl ExecutionEnvironment {
    fn valid_name(&self) -> bool {
        let name = &self.name;
        match self.kind {
            EnvironmentKind::Sandbox => name.strip_prefix("Sandbox ").is_some_and(|n| {
                (1..=40).contains(&n.len()) && !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit())
            }),
            EnvironmentKind::Device => {
                if name.len() > 48
                    || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
                    || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                {
                    return false;
                }
                let lower = name.to_ascii_lowercase();
                !matches!(lower.as_str(), "sandbox" | "local" | "runtime" | "gateway" | "jcode-cloud")
                    && !["sk-", "jck_", "ghp_", "github_pat_"].iter().any(|p| lower.starts_with(p))
            }
        }
    }
}

/// Newer or malformed optional metadata must not break a turn or make a
/// computer disappear. Only a real empty array means "no environments".
pub(crate) fn snapshot<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<ExecutionEnvironment>>, D::Error> {
    let serde_json::Value::Array(items) = serde_json::Value::deserialize(d)? else { return Ok(None) };
    let empty = items.is_empty();
    let mut rows = Vec::<ExecutionEnvironment>::new();
    for item in items.into_iter().take(32) {
        let Ok(row) = serde_json::from_value::<ExecutionEnvironment>(item) else { continue };
        if row.valid_name() && !rows.iter().any(|r| r.kind == row.kind && r.name == row.name) {
            rows.push(row);
        }
    }
    Ok((empty || !rows.is_empty()).then_some(rows))
}

pub(crate) fn settle(snapshot: &mut Option<Vec<ExecutionEnvironment>>) {
    for row in snapshot.iter_mut().flatten() {
        if row.state == EnvironmentState::Busy {
            row.state = EnvironmentState::Idle;
        }
    }
}

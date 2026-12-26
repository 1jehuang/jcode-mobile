//! Shared facts for session rows and composer previews. The computer that
//! published a transcript is not necessarily the one doing inference or tools.
use crate::{ink_border::Icon, theme::Theme};
use gpui::{Hsla, rgb};
use jcode_mobile_core::{EnvironmentKind, EnvironmentState, ExecutionEnvironment, Workspace, mobile_sync::SyncedSession};

pub(super) fn clean(text: Option<&str>) -> Option<&str> {
    text.map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

pub(super) fn repo(path: Option<&str>) -> Option<String> {
    let path = clean(path)?.trim_end_matches(['/', '\\']);
    Some(match path {
        "" => "/".into(),
        crate::labels::CLOUD_HOME | "~" => "~".into(),
        _ => format!("/{}", path.rsplit(['/', '\\']).next()?),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runtime {
    Local,
    Serverless,
    Synced,
}

impl Runtime {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Serverless => "Serverless",
            Self::Synced => "Synced",
        }
    }
}

/// A machine is independent of the inference runtime. An empty frame means
/// there is no live execution report, not that a Cloud VM is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Machine<'a> {
    Empty,
    Sandbox,
    CloudVm,
    Named(&'a str),
}

impl<'a> Machine<'a> {
    /// The drawer has room for one target. Prefer busy over idle in report
    /// order. Offline history isn't evidence of a current attachment.
    pub(super) fn summary(rows: &'a [ExecutionEnvironment]) -> Self {
        let target = rows.iter().min_by_key(|row| match row.state {
            EnvironmentState::Busy => 0,
            EnvironmentState::Idle => 1,
            EnvironmentState::Offline => 2,
        });
        match target {
            None => Self::Empty,
            Some(row) if row.state == EnvironmentState::Offline => Self::Empty,
            Some(row) if row.kind == EnvironmentKind::Sandbox => Self::Sandbox,
            Some(row) => Self::Named(&row.name),
        }
    }

    pub(super) fn label(self) -> &'a str {
        match self {
            Self::Empty => "No active execution environment",
            Self::Sandbox => "Sandbox",
            Self::CloudVm => "Cloud VM",
            Self::Named(name) => name,
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Self::Empty => Icon::Kernel { active: false },
            Self::Sandbox => Icon::Kernel { active: true },
            Self::CloudVm | Self::Named("Jcode Cloud") => Icon::Svg("icons/cloud.svg"),
            Self::Named(_) => Icon::Svg("icons/laptop.svg"),
        }
    }
}

pub(super) struct Location<'a> {
    pub(super) repo: Option<String>,
    pub(super) machine: Machine<'a>,
    pub(super) runtime: Option<Runtime>,
}

pub(super) fn legacy_sandbox(context: &jcode_mobile_core::mobile_sync::LiveContext, host: Option<&str>) -> bool {
    context.runtime.as_deref() == Some("serverless")
        && context.execution_environments.is_none()
        && context.execution_machine.as_deref() == Some("sandbox")
        && clean(host) != Some("sandbox")
}

pub(super) fn live_legacy_sandbox(row: &SyncedSession) -> bool {
    row.can_message() && row.context.as_ref().is_some_and(|c| legacy_sandbox(c, row.host.as_deref()))
}

impl<'a> Location<'a> {
    pub(super) fn computer(row: &'a SyncedSession) -> Self {
        // Old agents can publish presence without any runtime. Don't turn
        // source=local or the name of a model into a claim about its runtime.
        let live = row.context.as_ref().filter(|_| row.can_message());
        let runtime = match clean(live.and_then(|c| c.runtime.as_deref())) {
            Some("serverless") => Some(Runtime::Serverless),
            Some("local") => Some(Runtime::Local),
            _ if row.runtime.as_deref() == Some("serverless") => Some(Runtime::Serverless),
            _ if !row.live => Some(Runtime::Synced),
            _ => None,
        };
        let executor = clean(live.and_then(|c| c.execution_machine.as_deref()));
        let host = clean(row.host.as_deref());
        // A computer named "sandbox" is still a computer. A serverless
        // publisher can fall back to its own host in the execution field.
        let machine = if row.live_environments().is_some() || (!row.live && runtime == Some(Runtime::Serverless)) {
            // Callers supply fresh rows or show the empty frame, never a
            // stale selection underneath an authoritative typed report.
            Machine::Empty
        } else if live.is_some_and(|c| legacy_sandbox(c, host)) {
            Machine::Sandbox
        } else {
            Machine::Named(executor.or(host).unwrap_or("Computer"))
        };
        Self {
            repo: repo(live.and_then(|c| c.repo.as_deref())).or_else(|| repo(row.cwd.as_deref())),
            machine,
            runtime,
        }
    }

    pub(super) fn cloud(workspace: Workspace, path: Option<&str>, sandbox_active: bool) -> Self {
        Self {
            repo: repo(path),
            machine: match workspace {
                Workspace::Execution if sandbox_active => Machine::Sandbox,
                Workspace::Execution | Workspace::Discover => Machine::Empty,
                Workspace::Persistent => Machine::CloudVm,
            },
            // Both mobile Cloud workspaces validate serverless inference on attach.
            runtime: Some(Runtime::Serverless),
        }
    }
}

/// Keep paths neutral. Use the TUI host, runtime and model colors with
/// darker variants of the same hues on light paper.
pub(super) struct Ink {
    pub(super) repo: Hsla,
    pub(super) machine: Hsla,
    pub(super) runtime: Hsla,
    pub(super) model: Hsla,
}

impl Ink {
    pub(super) fn new(t: &Theme, runtime: Option<Runtime>) -> Self {
        let color = |dark, light| rgb(if t.background.l < 0.5 { dark } else { light }).into();
        Self {
            repo: t.text_secondary,
            machine: color(0x78d2ff, 0x08618a),
            runtime: match runtime {
                Some(Runtime::Serverless) => color(0xa29ac2, 0x64508b),
                Some(Runtime::Local) => color(0xe3b96f, 0x805518),
                _ => t.text_secondary,
            },
            model: color(0xff87c8, 0x943865),
        }
    }
}

#[cfg(test)]
pub(super) fn sandbox_session(id: &str) -> jcode_mobile_core::SessionState {
    use jcode_mobile_core::{ApiEvent, ConnectionOutput, ConnectionPhase, SessionState, jcode_sdk};
    use serde_json::json;
    let mut session = SessionState::default();
    session.apply(ConnectionOutput::Event(ApiEvent::HelloOk {
        version: 1,
        server: "direct".into(),
        capabilities: vec!["mobile.cloud.v1".into()],
    }));
    session.apply(ConnectionOutput::Event(ApiEvent::Attached {
        session: serde_json::from_value(json!({"session_id": id, "status": "running"})).unwrap(),
    }));
    session.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    session.apply(ConnectionOutput::Event(ApiEvent::RuntimeCommandResult {
        session_id: id.into(),
        command: jcode_sdk::RuntimeCommand::Info,
        message: String::new(),
        data: json!({"mobile_sandbox_active": true}),
    }));
    session
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_live_serverless_executor_is_a_sandbox() {
        let mut row: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id": "desk", "source": "local", "host": "Laptop", "live": true,
            "context": {"runtime": "serverless", "execution_machine": "sandbox"}
        })).unwrap();
        assert_eq!(Location::computer(&row).machine, Machine::Sandbox);
        row.live = false;
        assert_eq!(Location::computer(&row).machine, Machine::Named("Laptop"));
        row.live = true;
        row.host = Some("sandbox".into());
        assert_eq!(Location::computer(&row).machine, Machine::Named("sandbox"));
        row.context.as_mut().unwrap().execution_machine = None;
        assert_eq!(Location::computer(&row).machine.icon(), Icon::Svg("icons/laptop.svg"));
        assert_eq!(Location::cloud(Workspace::Persistent, None, false).machine, Machine::CloudVm);
    }

    #[test]
    fn repository_ink_is_neutral_in_every_theme() {
        for theme in [Theme::pure_black(), Theme::light_neutral(), Theme::paper()] {
            let ink = Ink::new(&theme, Some(Runtime::Serverless));
            assert_eq!(ink.repo.s, 0.);
            assert_ne!(ink.repo, theme.background);
        }
    }

    #[test]
    fn repo_prefix_is_single_and_does_not_turn_placeholders_into_paths() {
        for path in ["folder", "/folder/", "/root/folder", r"C:\work\folder"] {
            assert_eq!(repo(Some(path)).as_deref(), Some("/folder"));
        }
        assert_eq!(repo(Some("/")).as_deref(), Some("/"));
        assert_eq!(repo(Some("/home/ec2-user")).as_deref(), Some("~"));
        assert_eq!(repo(Some(" ")), None);
        assert_eq!(repo(None), None);
    }
}

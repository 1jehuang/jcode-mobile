//! Shared facts for session rows and composer previews. The computer that
//! published a transcript is not necessarily the one doing inference or tools.
use crate::theme::Theme;
use gpui::{Hsla, rgb};
use jcode_mobile_core::{Workspace, mobile_sync::SyncedSession};

pub(super) fn clean(text: Option<&str>) -> Option<&str> {
    text.map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

pub(super) fn repo(path: Option<&str>) -> Option<String> {
    let path = clean(path)?.trim_end_matches(['/', '\\']);
    Some(match path {
        "" => "/".into(),
        "/home/ec2-user" | "~" => "~".into(),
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

pub(super) struct Location<'a> {
    pub(super) repo: Option<String>,
    pub(super) machine: &'a str,
    pub(super) runtime: Option<Runtime>,
}

impl<'a> Location<'a> {
    pub(super) fn computer(row: &'a SyncedSession) -> Self {
        // Old agents can publish presence without any runtime. Don't turn
        // source=local or the name of a model into a claim about its runtime.
        let live = row.context.as_ref().filter(|_| row.can_message());
        let runtime = match clean(live.and_then(|c| c.runtime.as_deref())) {
            Some("serverless") => Some(Runtime::Serverless),
            Some("local") => Some(Runtime::Local),
            _ if !row.live => Some(Runtime::Synced),
            _ => None,
        };
        Self {
            repo: repo(live.and_then(|c| c.repo.as_deref())).or_else(|| repo(row.cwd.as_deref())),
            machine: clean(live.and_then(|c| c.execution_machine.as_deref()))
                .or_else(|| clean(row.host.as_deref()))
                .unwrap_or("Computer"),
            runtime,
        }
    }

    pub(super) fn cloud(workspace: Workspace, path: Option<&str>) -> Self {
        Self {
            repo: repo(path),
            machine: match workspace {
                Workspace::Execution => "Sandbox",
                Workspace::Persistent => "Cloud VM",
                Workspace::Discover => "Jcode Cloud",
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
mod tests {
    use super::*;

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

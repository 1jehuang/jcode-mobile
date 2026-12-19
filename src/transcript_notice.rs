//! Presentation only. The daemon and SDK own display roles and envelope decoding.
use jcode_mobile_core::{
    Role, TranscriptEntry,
    jcode_sdk::transcript::{self, Delivery},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice<'a> {
    pub title: String,
    pub detail: &'a str,
    pub glyph: &'static str,
    pub swarm: bool,
}

impl Notice<'_> {
    pub fn badge(&self, t: &crate::theme::Theme) -> (String, gpui::Hsla) {
        if self.swarm {
            crate::tool_summary::text_badge(self.detail, t)
        } else {
            (token_badge(self.estimated_tokens()), t.text_muted)
        }
    }

    /// Character heuristic only, not provider usage or billed tokens.
    pub fn estimated_tokens(&self) -> usize {
        self.detail.chars().count().div_ceil(4)
    }
}

pub(crate) fn expansion_key(id: u64) -> String {
    format!("notice:{id}")
}

/// Approximation marker distinguishes this character heuristic from billed usage.
pub(crate) fn token_badge(tokens: usize) -> String {
    if tokens < 1_000 {
        format!("~{tokens} tok")
    } else if tokens < 1_000_000 {
        format!("~{:.1}k tok", tokens as f64 / 1_000.)
    } else {
        format!("~{:.1}m tok", tokens as f64 / 1_000_000.)
    }
}

pub(crate) fn for_entry(entry: &TranscriptEntry) -> Option<Notice<'_>> {
    if !matches!(entry.role, Role::System | Role::Swarm) {
        return None;
    }
    let mut notice = parse(&entry.text, true)?;
    notice.swarm |= entry.role == Role::Swarm;
    Some(notice)
}

pub(crate) fn is_prompt(entry: &TranscriptEntry) -> bool {
    entry.is_prompt()
}

/// Live notices are already typed. Older raw SDK values use the shared
/// decoder too, never a second mobile set of role/worker heuristics.
pub(crate) fn parse(text: &str, system: bool) -> Option<Notice<'_>> {
    let delivery = transcript::delivery(text);
    let first = |s: &str| s.lines().next().unwrap_or_default().to_owned();
    let mut detail = text;
    let swarm = matches!(delivery, Some(Delivery::Direct { .. } | Delivery::Broadcast { .. }
        | Delivery::Channel { .. } | Delivery::Report(_) | Delivery::Collapsible { .. } | Delivery::Await));
    let (title, glyph) = match delivery {
        Some(Delivery::Direct { sender, body } | Delivery::Broadcast { sender, body }) => {
            (format!("{sender} · {}", first(body)), "✉")
        }
        Some(Delivery::Channel {
            channel,
            sender,
            body,
        }) => (format!("#{channel} · {sender} · {}", first(body)), "✉"),
        Some(Delivery::Report(report)) => {
            let status = report.outcome.unwrap_or("done");
            (
                format!("{} · {status}", report.sender),
                if matches!(status, "failed" | "crashed") {
                    "✗"
                } else {
                    "◇"
                },
            )
        }
        Some(Delivery::Collapsible {
            summary,
            body,
            ..
        }) => {
            detail = if body.is_empty() { summary } else { body };
            (
                if summary.is_empty() {
                    "Agent message".to_owned()
                } else {
                    summary.to_owned()
                },
                "✉",
            )
        }
        Some(Delivery::Await) => ("Swarm wait finished".into(), "◇"),
        Some(Delivery::Restored) => ("Session restored after server reload".into(), "↻"),
        Some(Delivery::Scheduled) => ("Scheduled task".into(), "◌"),
        Some(Delivery::Background) => task_title(text).unwrap_or_else(|| (first(text), "◌")),
        Some(Delivery::FileActivity) => {
            let header = text.lines().next().unwrap_or_default();
            let path = header
                .split_once("File activity: ")
                .map_or(header, |(_, path)| path);
            let path = path.split('—').next().unwrap_or(path).trim();
            let file = path.rsplit('/').next().unwrap_or(path);
            let title = header.split_once(" — intent: ").map_or_else(
                || file.to_owned(),
                |(_, intent)| format!("{file} · {intent}"),
            );
            (title, "▤")
        }
        None if system => {
            let summary = jcode_mobile_core::jcode_sdk::todo::auto_poke_display_summary(text);
            let title = summary.map(str::to_owned).unwrap_or_else(|| first(text));
            (
                if title.is_empty() {
                    "Notification".to_owned()
                } else {
                    title
                },
                "ⓘ",
            )
        }
        None => return None,
    };
    Some(Notice {
        title,
        detail,
        glyph,
        swarm,
    })
}

fn task_title(detail: &str) -> Option<(String, &'static str)> {
    let header = detail.lines().next()?;
    for (prefix, glyph) in [
        ("**Background task progress** `", "◌"),
        ("**Background task stalled** `", "!"),
        ("**Background task started** `", "◌"),
        ("**Background task** `", "✓"),
    ] {
        if let Some(rest) = header.strip_prefix(prefix) {
            let (id, tail) = rest.split_once('`')?;
            if id.is_empty() || !tail.starts_with(" · `") {
                return None;
            }
            let tail = tail.trim_start_matches(" · ");
            let (label, status_text) = tail
                .strip_prefix('`')
                .and_then(|rest| rest.split_once('`'))
                .unwrap_or((id, ""));
            let mut headline = label.to_string();
            if prefix == "**Background task progress** `"
                && let Some(progress) = detail.lines().skip(1).find(|line| !line.trim().is_empty())
            {
                headline.push_str(" · ");
                headline.push_str(progress);
            }
            let glyph = if prefix == "**Background task** `" {
                if status_text.contains("✗ failed") {
                    "✗"
                } else if status_text.contains("✓ completed") {
                    "✓"
                } else if status_text.contains("cancelled") || status_text.contains("canceled") {
                    "⊘"
                } else {
                    "◌"
                }
            } else {
                glyph
            };
            return Some((headline, glyph));
        }
    }
    None
}

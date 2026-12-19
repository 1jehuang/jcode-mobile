//! Inline changes for the common cloud and synced tool row. A tool input is
//! a proposal, not proof that any lines changed.

use super::Theme;
use gpui::{Div, div, prelude::*, px};
use jcode_mobile_core::{ToolCall, ToolStatus};

#[cfg(test)]
#[path = "tool_changes_tests.rs"]
mod tests;

pub(super) fn metrics(call: &ToolCall, theme: &Theme, width: f32) -> Option<Div> {
    let (tokens, color) = crate::tool_summary::output_badge(call, theme)?;
    let cells = tokens.len();
    let tokens = div()
        .flex_none()
        .whitespace_nowrap()
        .text_color(color)
        .child(tokens)
        .debug_selector({
            let id = call.id.clone();
            move || format!("tool-tokens-{id}")
        });
    let size = crate::system::fs(10.5);
    let Some((added, removed)) = counts(call) else {
        return Some(tokens.text_size(size));
    };
    let added = format!("+{added}");
    let removed = format!("-{removed}");
    // JetBrains Mono cells are 0.6 em. Limit the three labels together to
    // about 60% of the column, even with the largest Dynamic Type settings.
    let cells = cells + added.len() + removed.len();
    let (green, _, red) = theme.metric_colors();
    Some(
        div()
            .flex()
            .flex_none()
            .gap(px(5.))
            .whitespace_nowrap()
            .text_size(size.min(px(width / cells as f32)))
            .child(div().text_color(green).child(added).debug_selector({
                let id = call.id.clone();
                move || format!("tool-added-{id}")
            }))
            .child(div().text_color(red).child(removed).debug_selector({
                let id = call.id.clone();
                move || format!("tool-removed-{id}")
            }))
            .child(tokens),
    )
}

fn counts(call: &ToolCall) -> Option<(usize, usize)> {
    if call.status != ToolStatus::Succeeded {
        return None;
    }
    let name = call.name.strip_prefix("functions.").unwrap_or(&call.name);
    let output = call.output.as_str();
    let receipt = match name {
        "edit" | "Edit" | "multiedit" | "MultiEdit" | "replace" | "file_edit" | "edit_file" => {
            output.starts_with("Edited ")
        }
        "write" | "Write" | "file_write" | "write_file" => {
            output.starts_with("Created ") || output.starts_with("Updated ")
        }
        "patch" | "Patch" | "apply_patch" | "ApplyPatch" => {
            output.starts_with("✓ ") || (output.starts_with("✗ ") && output.contains("\n✓ "))
        }
        _ => return None,
    };

    // Replayed cloud history may lack an error flag. Only trust a diff
    // appended to a known receipt, never one quoted in an error message.
    let diff = if receipt {
        output
            .split_once("\n\nFile diff:\n```diff\n")
            .map(|(_, d)| d)
    } else {
        output.strip_prefix("File diff:\n```diff\n")
    };
    // The whole-file diff wins even if the preview is truncated, shows just
    // one replacement or includes edits that ultimately canceled each other.
    let changes = if let Some(diff) = diff {
        unified(diff.trim_end().strip_suffix("\n```")?)?
    } else if output.starts_with("--- ") || output.starts_with("@@ -") {
        unified(output)?
    } else if receipt {
        numbered(output)?
    } else {
        return None;
    };
    (changes != (0, 0)).then_some(changes)
}

/// Consume the declared hunk lengths. This rejects incomplete results and
/// distinguishes +/- source lines that look like ---/+++ file headers.
fn unified(diff: &str) -> Option<(usize, usize)> {
    fn length(range: &str, sign: char) -> Option<usize> {
        let mut parts = range.strip_prefix(sign)?.split(',');
        parts.next()?.parse::<usize>().ok()?;
        let count = parts.next().unwrap_or("1").parse().ok()?;
        parts.next().is_none().then_some(count)
    }

    let (mut added, mut removed) = (0, 0);
    let mut lines = diff
        .lines()
        .filter(|line| *line != "\\ No newline at end of file");
    while let Some(line) = lines.next() {
        if line.starts_with("--- ") {
            lines.next()?.strip_prefix("+++ ")?;
            continue;
        }
        let mut ranges = line.strip_prefix("@@ ")?.split_whitespace();
        let mut old = length(ranges.next()?, '-')?;
        let mut new = length(ranges.next()?, '+')?;
        if ranges.next()? != "@@" {
            return None;
        }
        while old > 0 || new > 0 {
            match lines.next()?.as_bytes().first()? {
                b'+' => {
                    new = new.checked_sub(1)?;
                    added += 1;
                }
                b'-' => {
                    old = old.checked_sub(1)?;
                    removed += 1;
                }
                b' ' => {
                    old = old.checked_sub(1)?;
                    new = new.checked_sub(1)?;
                }
                _ => return None,
            }
        }
    }
    Some((added, removed))
}

/// Older tools and the unified patch applier return numbered receipts only.
/// Exclude failed files, context excerpts and incomplete previews.
fn numbered(output: &str) -> Option<(usize, usize)> {
    let header = output.lines().next()?;
    // Unlike an overwrite, a new file's total is also its addition count.
    if header.starts_with("Created ")
        && let Some(prefix) = header.strip_suffix(" lines):")
        && let Some((_, lines)) = prefix.rsplit_once(" (")
    {
        return Some((lines.parse().ok()?, 0));
    }
    if header.starts_with("Edited ")
        && header.ends_with(" occurrence(s)")
        && !header.ends_with(": replaced 1 occurrence(s)")
    {
        // replace_all previews describe just one occurrence.
        return None;
    }
    let (mut added, mut removed) = (0, 0);
    let mut applied = true;
    for line in output.lines() {
        if line.starts_with("✓ ") || line.starts_with("✗ ") {
            applied = line.starts_with("✓ ");
            continue;
        }
        if !applied {
            continue;
        }
        if line.starts_with("Context after edit ") {
            break;
        }
        if matches!(line, "..." | "... (diff truncated)" | "… (truncated)")
            || line.starts_with("[Tool output truncated")
        {
            return None;
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            match &line.as_bytes()[digits..] {
                [b'+', b' ', ..] => added += 1,
                [b'-', b' ', ..] => removed += 1,
                _ => (),
            }
        }
    }
    // An unreadable preimage also produces an all-additions write preview.
    if header.starts_with("Updated ") && removed == 0 {
        return None;
    }
    Some((added, removed))
}

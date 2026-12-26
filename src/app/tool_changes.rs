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
    if let Some(preview) = &call.preview {
        return preview.changes;
    }
    jcode_tool_types::confirmed_line_changes(&call.name, &call.output)
}

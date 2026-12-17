//! The prompt for the turn being read, pinned below the task board. Resolve it
//! from this frame's native row positions, never from an estimated scroll offset.
use super::*;
use crate::system::fs;
use gpui::{AvailableSpace, Div, point, size};
use jcode_mobile_core::session::user_prompt_text;
use std::{cell::Cell, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

/// Inline and pinned prompts share the badge, text metrics and card treatment.
pub(super) fn card(
    number: usize,
    text: String,
    photos: Option<Div>,
    preview_lines: Option<usize>,
    t: &Theme,
) -> Div {
    let bg = Theme::prompt_background(0);
    // An earlier page's exact ordinal isn't known until it loads.
    let number = if number == 0 {
        "↑".to_owned()
    } else {
        number.to_string()
    };
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .flex_none()
                .mt(px(4.))
                .w(fs((number.len() as f32 * 7. + 8.).max(20.)))
                .h(fs(20.))
                .rounded_full()
                .bg(bg)
                .text_center()
                .text_size(fs(10.))
                .line_height(fs(20.))
                .text_color(t.text_secondary)
                .child(number),
        )
        .child(
            div()
                .min_w_0()
                .flex_shrink_1()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(bg)
                .text_size(fs(13.5))
                .line_height(fs(21.))
                .text_color(t.text_strong)
                .when_some(preview_lines, |d, n| d.line_clamp(n).text_ellipsis())
                .children(photos)
                .child(text),
        )
}

/// Bound shaping work on large pastes. GPUI applies the final width-aware ellipsis.
pub(super) fn preview_text(text: &str) -> String {
    let end = text.grapheme_indices(true).nth(256).map(|(i, _)| i);
    let mut preview = text[..end.unwrap_or(text.len())]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if end.is_some() {
        preview.push('…');
    }
    preview
}

/// The overlay is a sibling of the scroller: pinning never changes its viewport,
/// follow offset or cached heights. Swipe previews use their own column and handle.
pub(super) fn transcript(
    mut rows: transcript_layout::Rows,
    tab: u64,
    prior: Option<&jcode_mobile_core::mobile_sync::PriorPrompt>,
    scroll: &ScrollHandle,
    t: &Theme,
    cx: &Context<MobileApp>,
) -> (Div, Option<AnyElement>) {
    let prompts = std::mem::take(&mut rows.prompts);
    let column = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(14.))
        .py(px(12.))
        .children(rows.finish());
    let earlier = prior
        .filter(|p| prompts.is_empty() && crate::transcript_notice::parse(&p.text, false).is_none())
        .map(|p| p.seq);
    if prompts.is_empty() && earlier.is_none() {
        return (column, None);
    }

    let positions = Rc::new(Cell::new(Vec::new()));
    let observed = positions.clone();
    let column = column.on_children_prepainted(move |bounds, _, _| observed.set(bounds));
    let view = cx.entity().downgrade();
    let scroll = scroll.clone();
    let t = *t;
    let overlay = gpui::canvas(
        move |viewport, window, cx| {
            let rows = positions.take();
            // The column may have been skipped by a hidden ancestor.
            rows.get(prompts.last().map_or(0, |p| p.child))?;
            let first = prompts.partition_point(|p| rows[p.child].bottom() <= viewport.top());
            let prompt = first.checked_sub(1).map(|i| &prompts[i]);
            let next = prompts.get(first).map(|p| rows[p.child].top());
            // At the live end never pin an older turn above the new inline prompt.
            let at_end = scroll.max_offset().y + scroll.offset().y <= px(1.);
            if next.is_some() && at_end {
                return None;
            }
            let owner = view.upgrade()?;
            let app = owner.read(cx);
            let session = app.tab_session(tab)?;
            let (id, number, text) = if let Some(prompt) = prompt {
                let entry = session.transcript.get(prompt.entry)?;
                (entry.id, prompt.number, &entry.text)
            } else {
                let prior = app.prior_prompt(tab).filter(|p| Some(p.seq) == earlier)?;
                // Keep the ordinary Load earlier control tappable at the top.
                if rows[0].bottom() > viewport.top() {
                    return None;
                }
                (prior.seq, 0, &prior.text)
            };
            let text = preview_text(user_prompt_text(text)?.trim());
            let preview = tab != app.active_tab;
            let lines = if viewport.size.height < fs(240.) {
                1
            } else {
                2
            };
            let label = if earlier.is_some() {
                format!("Load earlier prompt: {text}")
            } else {
                format!("Show prompt {number}: {text}")
            };
            let pin = div()
                .debug_selector(move || {
                    let prefix = if preview { "preview-" } else { "" };
                    if earlier.is_some() {
                        format!("{prefix}pinned-earlier-{id}")
                    } else {
                        format!("{prefix}pinned-prompt-{id}-{number}")
                    }
                })
                .w(viewport.size.width)
                .min_h(px(44.))
                .relative()
                .flex()
                .flex_col()
                .justify_center()
                .bg(t.background)
                .px(px(14.))
                .py(px(5.))
                .child(card(number, text, None, Some(lines), &t))
                // Soften partially scrolled lines without extending the hit target.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(-12.))
                        .h(px(12.))
                        .bg(gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(t.background, 0.),
                            gpui::linear_color_stop(with_alpha(t.background, 0.), 1.),
                        )),
                );
            let mut pin = if preview {
                pin.into_any_element()
            } else {
                // Undo the same paint-only shift used by streaming rows. The
                // original prompt may be deep inside a coalesced spacer.
                let destination = prompt.map(|prompt| {
                    let top = rows[prompt.child].top() + prompt.inset;
                    let y = scroll.offset().y + app.stream_motion.shift() + viewport.top() - top
                        + px(12.);
                    (prompt.entry, y)
                });
                let session_id = session.session_id.clone();
                let pin = pin
                    .id(("pinned-prompt", id))
                    .a11y_button(label)
                    .block_mouse_except_scroll()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |app, cx| {
                            if app.active_tab != tab || app.session.session_id != session_id {
                                return;
                            }
                            let Some((index, y)) = destination else {
                                app.show_prior_prompt(tab, id, cx);
                                return;
                            };
                            if app.session.transcript.get(index).map(|e| e.id) != Some(id) {
                                return;
                            }
                            app.stream_motion.reset();
                            app.follow = false;
                            app.transcript_scroll
                                .set_offset(point(px(0.), y.min(px(0.))));
                            cx.notify();
                        });
                    });
                if earlier.is_some() {
                    pin.into_any_element()
                } else {
                    app.feel_hit(crate::gestures::Target::Message(id), pin.into_any_element())
                }
            };
            let measured = pin.layout_as_root(
                size(
                    AvailableSpace::Definite(viewport.size.width),
                    AvailableSpace::MaxContent,
                ),
                window,
                cx,
            );
            // Leave room for reading and never cover the incoming prompt.
            if measured.height > viewport.size.height * 0.4
                || next.is_some_and(|y| y < viewport.top() + measured.height + px(4.))
            {
                return None;
            }
            pin.prepaint_at(viewport.origin, window, cx);
            Some(pin)
        },
        |_, pin, window, cx| {
            if let Some(mut pin) = pin {
                pin.paint(window, cx);
            }
        },
    )
    .absolute()
    .inset_0();
    (column, Some(overlay.into_any_element()))
}

#[test]
fn pinned_prompt_compacts_voice_and_pastes_without_splitting_graphemes() {
    let voice = "<transcription>Show\n  more</transcription>\n<system-reminder>hidden";
    assert_eq!(preview_text(user_prompt_text(voice).unwrap()), "Show more");
    let prefix = "👩🏽‍💻".repeat(256);
    assert_eq!(preview_text(&format!("{prefix}next")), format!("{prefix}…"));
}

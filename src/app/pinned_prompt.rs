//! The prompt for the turn being read, pinned below the task board. Resolve it
//! from this frame's native row positions, never from an estimated scroll offset.
use super::*;
use crate::session_scene::glass::Glass;
use crate::system::fs;
use gpui::{AvailableSpace, Div, point, size};
use jcode_mobile_core::session::user_prompt_text;
use std::{cell::Cell, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

/// A turn keeps its color in history, the pin and its parked preview. Queue
/// positions use the same palette but a Q prefix, never a guessed turn number.
fn number_ink(number: usize, t: &Theme) -> gpui::Hsla {
    const INK: [(u32, u32); 6] = [
        (0x80caff, 0x12628b), (0xc3a6ff, 0x7347a5), (0x87d6b3, 0x13684f),
        (0xf4bc77, 0x8c510d), (0xf49fca, 0x9b386b), (0x84d6dc, 0x086670),
    ];
    let (dark, light) = INK[number.saturating_sub(1) % INK.len()];
    gpui::rgb(if t.background.l < 0.5 { dark } else { light }).into()
}

/// Keep the number in the preview's text run. A separate flex child would
/// reserve a blank gutter under the number on every continuation line.
pub(super) fn preview(number: Option<usize>, text: String, lines: usize, t: &Theme) -> Div {
    let content = if let Some(n) = number {
        let prefix = format!("#{n}");
        let style = gpui::HighlightStyle {
            color: Some(number_ink(n, t)),
            font_weight: Some(gpui::FontWeight::SEMIBOLD),
            ..Default::default()
        };
        gpui::StyledText::new(format!("{prefix}  {text}"))
            .with_highlights([(0..prefix.len(), style)])
    } else {
        gpui::StyledText::new(text)
    };
    div()
        .debug_selector(move || {
            number.map_or_else(
                || "prompt-preview-unknown".into(),
                |n| format!("prompt-preview-{n}"),
            )
        })
        .min_w_0()
        .max_w_full()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .bg(with_alpha(Theme::prompt_background(0), 0.55))
        .text_size(fs(13.5))
        .line_height(fs(21.))
        .text_color(t.text_strong)
        .line_clamp(lines)
        .text_ellipsis()
        .overflow_hidden()
        .child(content)
}

/// Use the same bubble, wrapping width and photo layout at every stage. The
/// identifier lives in the column's 14pt margin, outside the flex calculation.
pub(super) fn card(
    number: Option<usize>,
    status: Option<&'static str>,
    text: String,
    photos: Option<Div>,
    t: &Theme,
) -> Div {
    let queued = status.is_some();
    let body = div()
        .min_w_0()
        .flex_shrink_1()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .bg(Theme::prompt_background(0))
        .text_size(fs(13.5))
        .line_height(fs(21.))
        .text_color(t.text_strong)
        .when_some(status, |d, stage| {
            d.child(div().text_size(fs(11.)).line_height(fs(16.))
                .text_color(t.text_secondary).child(stage))
        })
        .children(photos);
    let body = if queued {
        body.when(!text.is_empty(), |d| {
            d.child(div().min_w_0().overflow_hidden().line_clamp(3).text_ellipsis().child(text))
        })
    } else {
        body.child(text)
    };
    div().relative().flex().items_start().child(body).children(number.map(|n| {
        let value = if queued { format!("Q{n}") } else { n.to_string() };
        // At three digits the right edge uses a few points of the bubble's
        // own padding. Longer labels use the row gap rather than stealing
        // text width, hitting the bezel or reducing type to a few pixels.
        let long = value.len() > 3;
        let width = match value.len() {
            1 | 2 => 12.,
            3 => 16.,
            n => n as f32 * 6. + 1.,
        };
        let font = (width / (0.61 * value.len() as f32)).min(10.);
        div()
            .debug_selector(move || {
                if queued { format!("queue-number-{n}") } else { format!("prompt-badge-{n}") }
            })
            .absolute()
            .left(px(-13.))
            .top(if long { px(-11.) } else { px(4.) })
            .w(px(width))
            .text_right()
            .whitespace_nowrap()
            .text_size(px(font))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .line_height(if long { px(11.) } else if queued { fs(16.) } else { fs(21.) })
            .text_color(number_ink(n, t))
            .child(value)
    }))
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
) -> (Div, Option<AnyElement>, Glass) {
    let glass = Glass::default();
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
    let prior_seq = prior.map(|p| p.seq);
    if prompts.is_empty() && prior_seq.is_none() {
        return (column, None, glass);
    }

    let positions = Rc::new(Cell::new(Vec::new()));
    let observed = positions.clone();
    let column = column.on_children_prepainted(move |bounds, _, _| observed.set(bounds));
    let view = cx.entity().downgrade();
    let scroll = scroll.clone();
    let t = *t;
    let underlay = glass.clone();
    let overlay = gpui::canvas(
        move |viewport, window, cx| {
            let rows = positions.take();
            // The column may have been skipped by a hidden ancestor.
            rows.get(prompts.last().map_or(0, |p| p.child))?;
            // A new prompt near the bottom doesn't replace the turn at the top,
            // even when following. Keep a tall inline prompt readable until
            // less than one line of its text (above the bottom padding) remains.
            let line = fs(21.);
            let first = prompts.partition_point(|p| {
                let row = &rows[p.child];
                row.top() + p.inset < viewport.top()
                    && row.bottom() < viewport.top() + line + px(4.)
            });
            let prompt = first.checked_sub(1).map(|i| &prompts[i]);
            let next = prompts.get(first).map(|p| rows[p.child].top() + p.inset);
            // Compact before yielding the top to the incoming inline card.
            // Always leave at least half the viewport for the conversation.
            let room = (viewport.size.height * 0.5)
                .min(next.unwrap_or(viewport.bottom()) - viewport.top());
            if room < px(44.) {
                return None;
            }
            let owner = view.upgrade()?;
            let app = owner.read(cx);
            let session = app.tab_session(tab)?;
            let (id, number, text) = if let Some(prompt) = prompt {
                let entry = session.transcript.get(prompt.entry)?;
                (entry.id, prompt.number, &entry.text)
            } else {
                let prior = app.prior_prompt(tab).filter(|p| Some(p.seq) == prior_seq)?;
                // Keep the ordinary Load earlier control tappable at the top.
                if rows[0].bottom() > viewport.top() {
                    return None;
                }
                (prior.seq, app.prior_prompt_number(tab), &prior.text)
            };
            let text = user_prompt_text(text)?.trim();
            let text = if !text.is_empty() {
                preview_text(text)
            } else if !session.images_for(id).is_empty() {
                super::attachments::caption(session.images_for(id))
            } else {
                return None;
            };
            let preview = tab != app.active_tab;
            // The card and pin have 4pt and 5pt of padding on each side.
            let lines = if viewport.size.height < fs(240.) || room < line * 2. + px(18.) {
                1
            } else {
                2
            };
            let earlier = prompt.is_none();
            let action = if earlier {
                "Load earlier prompt"
            } else {
                "Show prompt"
            };
            let label = match number {
                Some(n) => format!("{action} {n}: {text}"),
                None => format!("{action}: {text}"),
            };
            let pin = div()
                .debug_selector(move || {
                    let prefix = if preview { "preview-" } else { "" };
                    if earlier {
                        format!("{prefix}pinned-earlier-{id}")
                    } else if let Some(number) = number {
                        format!("{prefix}pinned-prompt-{id}-{number}")
                    } else {
                        format!("{prefix}pinned-prompt-{id}-unknown")
                    }
                })
                .w(viewport.size.width)
                .min_h(px(44.))
                .relative()
                .flex()
                .flex_col()
                .justify_center()
                .bg(with_alpha(t.background, 0.46))
                .px(px(14.))
                .py(px(5.))
                .child(self::preview(number, text, lines, &t))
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
                            gpui::linear_color_stop(with_alpha(t.background, 0.46), 0.),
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
                if earlier {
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
            if measured.height > room {
                return None;
            }
            underlay.pin(measured.height);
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
    (column, Some(overlay.into_any_element()), glass)
}

#[test]
fn pinned_prompt_compacts_voice_and_pastes_without_splitting_graphemes() {
    let voice = "<transcription>Show\n  more</transcription>\n<system-reminder>hidden";
    assert_eq!(preview_text(user_prompt_text(voice).unwrap()), "Show more");
    let prefix = "👩🏽‍💻".repeat(256);
    assert_eq!(preview_text(&format!("{prefix}next")), format!("{prefix}…"));
}

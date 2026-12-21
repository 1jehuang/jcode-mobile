//! The prompt for the turn being read, pinned below the task board. Resolve it
//! from this frame's native row positions, never from an estimated scroll offset.
use super::*;
use crate::session_scene::glass::Glass;
use crate::system::fs;
use gpui::{AvailableSpace, Div, Pixels, point, size};
use jcode_mobile_core::session::user_prompt_text;
use std::{cell::Cell, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

#[path = "prompt_background.rs"]
mod paper;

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

const INSET: f32 = 5.;
const PADDING: f32 = 4.;
const MARGIN_EXTENSION: f32 = 8.;
const COLUMN_PADDING: f32 = 14.;
const BADGE_GAP: f32 = 6.;
const PREVIEW_LIMIT: usize = 256;

/// Desktop's 20pt pill grows with each digit. Zero is the layout key for a
/// prompt without a known ordinal, not an extra placeholder badge.
pub(super) fn badge_width(number: usize, queued: bool) -> f32 {
    if number == 0 { return 0.; }
    let digits = number.checked_ilog10().unwrap_or(0) + 1 + u32::from(queued);
    (digits as f32 * 7. + 8.).max(20.)
}

fn gutter(n: usize, queued: bool) -> f32 {
    badge_width(n, queued) + BADGE_GAP
}

// Q is an invitation to swipe. Keep the same gutter for work that has
// left the device, active transcription, and an unconfirmed delivery.
fn badge_text(number: usize, status: Option<&str>) -> String {
    let prefix = match status {
        None => "",
        Some("Queued" | "Taking back…") => "Q",
        Some("Transcribing…") => "…",
        Some("Not sent" | "Needs review" | "Delivery unconfirmed") => "!",
        Some(_) => "↑",
    };
    format!("{prefix}{number}")
}

fn prompt_ink(status: Option<&str>, t: &Theme) -> Hsla {
    match status {
        None | Some("Sent") => t.text_strong,
        Some("Not sent" | "Needs review" | "Delivery unconfirmed") => t.warning,
        Some(_) => gpui::rgb(if t.background.l < 0.5 { 0x91cfff } else { 0x125b84 }).into(),
    }
}

/// The compact face and the inline row must shape the same text at the same
/// width. Only the vertical clip changes as the rest of the row scrolls in.
#[derive(Clone, Copy)]
struct Pin {
    text_height: Pixels,
    height: Pixels,
    gallery_width: Pixels,
    opacity: f32,
    feather: Pixels,
    joined: bool,
}

impl Pin {
    /// Very tall rows scroll under the first lines instead of being duplicated
    /// in the pin. Fade the fill out immediately below those lines, inside the
    /// bubble's own rounded bounds. Leave the native continuation sharp.
    fn background(self) -> gpui::Background {
        let color = with_alpha(Theme::prompt_background(0), self.opacity);
        if !self.joined || self.feather == px(0.) {
            return color.into();
        }
        let seam = self.text_height + px(PADDING);
        gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(color, seam / self.height),
            gpui::linear_color_stop(with_alpha(color, 0.), (seam + self.feather) / self.height),
        )
    }
}

/// A prior prompt also appears inside the Load Earlier button.
pub(super) fn preview(number: Option<usize>, text: String, lines: usize, t: &Theme) -> Div {
    let pin = Pin {
        text_height: fs(21.) * lines as f32,
        height: px(0.),
        gallery_width: px(0.),
        opacity: 0.55,
        feather: px(0.),
        joined: false,
    };
    bubble(number, None, text, None, Some(pin), t)
}

pub(super) fn caption<'a>(
    text: &'a str,
    photos: &[jcode_mobile_core::SessionImage],
) -> Option<std::borrow::Cow<'a, str>> {
    let text = user_prompt_text(text)?.trim();
    if text.is_empty() {
        return (!photos.is_empty()).then(|| super::attachments::caption(photos).into());
    }
    Some(text.into())
}

pub(super) fn card(
    number: Option<usize>,
    status: Option<&'static str>,
    text: String,
    photos: Option<Div>,
    t: &Theme,
) -> Div {
    bubble(number, status, text, photos, None, t)
}

fn bubble(
    number: Option<usize>,
    status: Option<&'static str>,
    text: String,
    photos: Option<Div>,
    pin: Option<Pin>,
    t: &Theme,
) -> Div {
    let queued = status.is_some();
    let wide = !queued && truncation(&text).is_some();
    // The gutter already shows the stage. Only exceptional states and an
    // empty dictation need a visible label. Never reserve a separate line.
    let text = match status {
        Some(stage) if text.is_empty() => stage.to_owned(),
        Some(stage @ ("Needs review" | "Delivery unconfirmed")) => format!("{stage}: {text}"),
        Some("Taking back…") => format!("Taking back… {text}"),
        _ => text,
    };
    // The pin has no photo controls, but its gallery still identifies a
    // caption. Ellipsize only the display, never the selectable message.
    let compact = (photos.is_some() || pin.is_some_and(|p| p.gallery_width > px(0.)))
        && crate::markdown::compact_caption(&text);
    let text = gpui::StyledText::new(text);
    let layout = text.layout().clone();
    let body = div()
        .min_w_0()
        .when_some(number, |d, n| d.debug_selector(move || {
            if pin.is_some() { format!("pinned-body-{n}") }
            else if queued { format!("queue-body-{n}") }
            else { format!("prompt-body-{n}") }
        }))
        .when_some(pin, |d, pin| {
            d.relative().min_w(pin.gallery_width).max_h(pin.text_height).overflow_hidden()
        })
        .when(compact, |d| d.truncate())
        .when(queued && !compact, |d| d.overflow_hidden().line_clamp(3).text_ellipsis())
        .child(text)
        .when_some(pin.filter(|p| !p.joined && p.feather > px(0.)), |d, pin| {
            d.child(div().absolute().bottom_0().left_0().right_0().h(pin.feather)
                .bg(glass::wash(Theme::prompt_background(0), 0., 1.)))
        });
    let face = div()
        .relative()
        .min_w_0()
        .flex_shrink_1()
        .when(wide || compact, |d| d.w_full())
        .px(px(paper::SIDE))
        .py(px(PADDING))
        .text_size(fs(13.5))
        .line_height(fs(21.))
        .text_color(prompt_ink(status, t))
        .when_some(pin, |d, pin| d.min_h(pin.height).debug_selector(move || {
            number.map_or_else(|| "prompt-preview-unknown".into(), |n| format!("prompt-preview-{n}"))
        }))
        .child(paper::paper(layout, pin.map_or_else(|| Theme::prompt_background(0).into(), Pin::background)))
        .child(body);
    let caption = div()
        .flex()
        .items_start()
        .min_w_0()
        .when_some(number, |d, n| {
            let value = badge_text(n, status);
            let color = with_alpha(Theme::prompt_background(0), pin.map_or(1., |p| p.opacity));
            let badge = div()
                .debug_selector(move || {
                    if pin.is_some() { format!("pinned-badge-{n}") }
                    else if queued { format!("queue-number-{n}") }
                    else { format!("prompt-badge-{n}") }
                })
                .flex_none()
                .mt(px(PADDING))
                .w(px(badge_width(n, queued)))
                .h(px(20.))
                .rounded_full()
                .bg(color)
                .text_center()
                .whitespace_nowrap()
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .line_height(px(20.))
                .text_color(number_ink(n, t))
                .child(value);
            let badge = if let Some(stage) = status {
                badge.id(("queue-stage", n)).role(gpui::Role::Label)
                    .aria_label(format!("{stage}, position {n}")).into_any_element()
            } else {
                badge.into_any_element()
            };
            d.gap(px(BADGE_GAP)).child(badge)
        })
        .child(face);
    // Keep photo controls above their caption. Only the caption and its
    // badge dock. The gallery and the text share the same available width.
    div().flex().flex_col().min_w_0()
        .when(number.is_some(), |d| d.mx(px(-MARGIN_EXTENSION)))
        .children(photos.map(|gallery| gallery
            .ml(px(paper::SIDE + number.map_or(0., |n| gutter(n, queued))))
            .mr(px(paper::SIDE))))
        .child(caption)
}

/// The pager needs a one-line label, but a docked row keeps its line breaks.
pub(super) fn preview_text(text: &str) -> String {
    leading_text(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncation(text: &str) -> Option<usize> {
    if text.len() <= PREVIEW_LIMIT { return None; }
    text.grapheme_indices(true).nth(PREVIEW_LIMIT).map(|(i, _)| i)
}

fn leading_text(text: &str) -> String {
    match truncation(text) {
        Some(end) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The overlay is a sibling of the scroller: pinning never changes its viewport,
/// follow offset or cached heights. Swipe previews use their own column and handle.
pub(super) fn transcript(
    mut rows: transcript_layout::Rows,
    tab: u64,
    prior: Option<&jcode_mobile_core::mobile_sync::PriorPrompt>,
    scroll: &ScrollHandle,
    glass: &Glass,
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
        .px(px(COLUMN_PADDING))
        .py(px(12.))
        .children(rows.finish());
    let prior_seq = prior.map(|p| p.seq);
    if prompts.is_empty() && prior_seq.is_none() {
        return (column, None);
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
            let dock = viewport.top() + px(INSET);
            let first = prompts.partition_point(|p| rows[p.child].top() + p.inset < dock);
            let prompt = first.checked_sub(1).map(|i| &prompts[i]);
            let next = prompts.get(first).map(|p| rows[p.child].top() + p.inset);
            // Keep the approaching row sharp even before there is a pin.
            underlay.approaching(next);
            let limit = viewport.size.height * 0.5;
            if limit < px(44.) {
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
            let photos = if prompt.is_some() { session.images_for(id) } else { &[] };
            let column = viewport.size.width - px(2. * (COLUMN_PADDING + paper::SIDE));
            let excess_width = number.map_or(0., |n| gutter(n, false) - 2. * MARGIN_EXTENSION);
            let gallery = app.attach.prompt_photo_size(photos, column - px(excess_width));
            let source = prompt.map(|p| {
                let mut row = rows[p.child];
                row.origin.y += p.inset + gallery.height;
                row.size.height -= p.inset + gallery.height;
                row
            });
            // Only the caption docks. Keep native photo controls live, with
            // no blurred band sliding over the caption before contact.
            if source.is_some_and(|row| row.top() >= dock) {
                underlay.approaching(Some(viewport.top()));
                return None;
            }
            let bottom = source.map_or(viewport.top(), |r| r.bottom());
            let line = window.pixel_snap(fs(21.));
            let lines = if viewport.size.height < fs(240.) { line } else { line * 2. };
            let raw = caption(text, photos)?;
            let preview = tab != app.active_tab;
            // The face follows the bottom edge until it completely coincides
            // with the native row. Its glyphs stay put as the clip opens.
            let height = (bottom - dock).clamp(px(0.), viewport.size.height);
            let natural = source.map_or(px(0.), |r| r.size.height);
            let extra = (height - lines - px(2. * PADDING)).max(px(0.));
            // Never pin a screenful of text. For large pastes, join just the
            // leading lines to the scrolling native continuation underneath.
            let joined = extra > px(0.) && natural + px(2. * INSET) > limit;
            let text = if extra > px(0.) && !joined {
                // A wide screen can fit more than the compact shaping budget.
                raw.into_owned()
            } else {
                leading_text(&raw)
            };
            let feather = if crate::system::reduce_transparency() { px(0.) } else {
                extra.min(natural - height).clamp(px(0.), line * 0.5)
            };
            let pin = Pin {
                text_height: if joined { lines } else { lines + extra },
                // Only the leading lines own paper in the joined state.
                // Normalizing its gradient to the entire paste instead makes
                // the fill disappear through those lines long before the seam.
                height: if joined { lines + px(PADDING) + feather } else { height },
                gallery_width: gallery.width,
                // Use the same solid, stepped paper as the inline row. Only
                // the surrounding backdrop lets the answer show through.
                opacity: 1.,
                feather,
                joined,
            };
            let seam = joined.then_some(lines + px(INSET + PADDING));
            let face = bubble(number, None, text.clone(), None, Some(pin), &t)
                .relative()
                .child(underlay.pin_face(source, seam.map(|y| viewport.top() + y)));
            let card = div()
                .flex_none()
                .w_full()
                .when(!joined, |d| d.min_h(px(44.)))
                .px(px(COLUMN_PADDING))
                .py(px(INSET))
                .when_some(seam, |d, y| d.max_h(y + pin.feather).overflow_hidden())
                .when(crate::system::reduce_transparency(), |d| d.bg(t.background))
                .child(face);
            // Bottom-align in the remaining space so an incoming prompt pushes
            // the previous one out continuously rather than swapping line counts.
            let room = next.unwrap_or(viewport.bottom()) - viewport.top();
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
                .max_h(room)
                .overflow_hidden()
                .flex()
                .when(!joined, |d| d.flex_col_reverse())
                .when(joined, |d| d.flex_col().min_h(px(44.)))
                .child(card);
            let mut pin = if preview || room < px(44.) {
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
            if measured.height > limit {
                return None;
            }
            underlay.pin_target(viewport.top() + measured.height);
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
fn only_waiting_prompts_show_the_queue_marker() {
    assert_eq!(badge_text(8, None), "8");
    assert_eq!(badge_text(8, Some("Queued")), "Q8");
    for stage in ["Sending", "Submitted", "Sent"] {
        assert_eq!(badge_text(8, Some(stage)), "↑8");
    }
    assert_eq!(badge_text(8, Some("Transcribing…")), "…8");
    assert_eq!(badge_text(8, Some("Delivery unconfirmed")), "!8");
}

#[test]
fn queued_prompt_ink_is_distinct_until_delivery_in_every_appearance() {
    for t in [Theme::pure_black(), Theme::paper(), Theme::light_neutral()] {
        let queued = prompt_ink(Some("Queued"), &t);
        assert_ne!(queued, prompt_ink(None, &t));
        assert_eq!(queued, prompt_ink(Some("Sending"), &t));
        assert_eq!(queued, prompt_ink(Some("Transcribing…"), &t));
        assert_eq!(prompt_ink(Some("Sent"), &t), t.text_strong);
        assert_eq!(prompt_ink(Some("Needs review"), &t), t.warning);
    }
}

#[test]
fn pinned_prompt_compacts_voice_and_pastes_without_splitting_graphemes() {
    let voice = "<transcription>Show\n  more</transcription>\n<system-reminder>hidden";
    assert_eq!(preview_text(user_prompt_text(voice).unwrap()), "Show more");
    let prefix = "👩🏽‍💻".repeat(256);
    assert_eq!(preview_text(&format!("{prefix}next")), format!("{prefix}…"));
}

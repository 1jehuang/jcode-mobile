//! Shared mobile Markdown layout for replies, reasoning and notice details.
mod mermaid;
mod parse;
#[cfg(test)]
mod parse_tests;
use crate::system::fs;
use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*,
    px,
};
use parse::{Block, Kind, Marker, ParsedInline, ParsedMarkdown, Table, parse_markdown};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
};

use crate::ink_border::InkBorder;
use crate::theme::Theme;

/// Render already-decoded reasoning with muted ink, without decoding synthetic wrappers.
pub fn render_reasoning(src: &str, t: &Theme) -> AnyElement {
    let muted = Theme {
        text: t.text_muted,
        text_strong: t.text_muted,
        ..*t
    };
    render_parsed(
        &cached_parse(src),
        &muted,
        &[],
        "markdown-reasoning",
        vec![],
    )
}

pub(crate) fn render(src: &str, t: &Theme, source: Source) -> AnyElement {
    render_parsed(
        &cached_parse_for(src, source),
        t,
        &[],
        "markdown-answer",
        vec![],
    )
}

/// A uniform alpha deficit over the newest released source bytes only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct StreamFade {
    pub(crate) bytes: usize,
    pub(crate) amount: f32,
}

pub(crate) fn render_streaming(src: &str, t: &Theme, fade: StreamFade) -> AnyElement {
    let parsed = cached_parse_for(src, Source::Live);
    let fades = block_fades(src, &parsed, fade);
    render_parsed(&parsed, t, &fades, "markdown-answer", vec![])
}

pub(crate) fn render_reasoning_streaming(src: &str, t: &Theme, fade: StreamFade) -> AnyElement {
    let muted = Theme {
        text: t.text_muted,
        text_strong: t.text_muted,
        ..*t
    };
    let parsed = cached_parse_for(src, Source::Live);
    let fades = block_fades(src, &parsed, fade);
    render_parsed(&parsed, &muted, &fades, "markdown-reasoning", vec![])
}

/// Parse the already-visible source prefix using the same parser. Compare its
/// rendered bytes, not approximate markdown marker lengths, to keep old prose
/// fully opaque even when the release lands inside an existing paragraph.
/// Code keeps full contrast, matching the desktop policy.
fn block_fades(src: &str, parsed: &ParsedMarkdown, fade: StreamFade) -> Vec<StreamFade> {
    if fade.bytes == 0
        || fade.amount <= 0.0
        || !parsed.0.iter().any(|block| block.inline().is_some())
    {
        return Vec::new();
    }
    let start = src.floor_char_boundary(src.len().saturating_sub(fade.bytes));
    let prefix = &src[..start];
    let old = cached_parse_for(prefix, Source::Live);
    // CommonMark trims trailing whitespace at EOF. Previously released spaces
    // become visible again when the next chunk extends this same paragraph.
    let spaces = prefix.len() - prefix.trim_end_matches(' ').len();
    parsed
        .0
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let Some(text) = block.inline() else {
                return StreamFade::default();
            };
            let old_text = old.0.get(index).and_then(Block::inline);
            let mut shared: usize = old_text.map_or(0, |old| {
                text.text
                    .chars()
                    .zip(old.text.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(c, _)| c.len_utf8())
                    .sum()
            });
            if spaces != 0
                && index + 1 == old.0.len()
                && old_text.is_some_and(|line| line.text.len() == shared)
            {
                shared += text.text[shared..]
                    .bytes()
                    .take(spaces)
                    .take_while(|&b| b == b' ')
                    .count();
            }
            StreamFade {
                bytes: text.text.len() - shared,
                ..fade
            }
        })
        .collect()
}

fn fade_tail_highlights(
    text: &str,
    fade: StreamFade,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    if fade.bytes == 0 || fade.amount <= 0.0 {
        return Vec::new();
    }
    let start = text.floor_char_boundary(text.len().saturating_sub(fade.bytes));
    vec![(
        start..text.len(),
        HighlightStyle {
            fade_out: Some(fade.amount.clamp(0.0, 1.0)),
            ..Default::default()
        },
    )]
}

/// GPUI consumes highlights as consecutive runs, not overlapping overlays.
/// Split existing emphasis/code ranges at the fade boundary and add alpha to
/// their styles. Appending an overlapping fade would duplicate shaped bytes.
fn merge_fade_highlights(
    text: &str,
    highlights: Vec<(std::ops::Range<usize>, HighlightStyle)>,
    fade: StreamFade,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let tail = fade_tail_highlights(text, fade);
    let Some((tail, alpha)) = tail.first() else {
        return highlights;
    };
    let mut merged = Vec::with_capacity(highlights.len() + 3);
    let mut append = |range: std::ops::Range<usize>, style: HighlightStyle| {
        let split = tail.start.clamp(range.start, range.end);
        if range.start < split {
            merged.push((range.start..split, style));
        }
        if split < range.end {
            merged.push((
                split..range.end,
                HighlightStyle {
                    fade_out: alpha.fade_out,
                    ..style
                },
            ));
        }
    };
    let mut at = 0;
    for (range, style) in highlights {
        if at < range.start {
            append(at..range.start, HighlightStyle::default());
        }
        at = range.end;
        append(range, style);
    }
    if at < text.len() {
        append(at..text.len(), HighlightStyle::default());
    }
    merged
}

// Bound both retained allocation bytes (including vector capacities and allocation
// overhead allowances) and entry count. Oversized replies render without retention.
const CACHE_BYTES: usize = 2 * 1024 * 1024;
const CACHE_ENTRIES: usize = 128;
// Large unchanged replies still benefit from reuse. The total allocation budget,
// not just this source limit, governs admission, including span-heavy documents.
const MAX_CACHED_SOURCE: usize = CACHE_BYTES / 4;

// Key by the unmodified source and its interpretation. In particular a live
// prefix can end inside a marker. Keep raw byte offsets for block_fades, and
// run the display projection only on cache misses, not every animation frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Reply,
    Live,
    Notice,
}

impl Source {
    fn parse(self, src: &str) -> ParsedMarkdown {
        match self {
            Self::Notice => parse_markdown(src),
            Self::Reply | Self::Live => parse_markdown(
                &jcode_mobile_core::session::assistant_display_text(src, self == Self::Live),
            ),
        }
    }
}

type CacheEntry = (Box<str>, Arc<ParsedMarkdown>, usize, Source);

#[derive(Default)]
struct ParseCache {
    entries: VecDeque<CacheEntry>,
    bytes: usize,
}

impl ParseCache {
    #[cfg(test)]
    fn get(&mut self, src: &str) -> Arc<ParsedMarkdown> {
        self.get_for(src, Source::Reply)
    }

    fn get_for(&mut self, src: &str, source: Source) -> Arc<ParsedMarkdown> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|(key, _, _, kind)| *kind == source && key.as_ref() == src)
        {
            let entry = self.entries.remove(index).unwrap();
            let parsed = Arc::clone(&entry.1);
            self.entries.push_back(entry);
            return parsed;
        }
        let parsed = Arc::new(source.parse(src));
        let bytes = src.len() + parsed.bytes() + std::mem::size_of::<CacheEntry>() + 64;
        if src.len() <= MAX_CACHED_SOURCE && bytes <= CACHE_BYTES {
            while self.entries.len() >= CACHE_ENTRIES || self.bytes + bytes > CACHE_BYTES {
                self.bytes -= self.entries.pop_front().unwrap().2;
            }
            self.entries
                .push_back((src.into(), Arc::clone(&parsed), bytes, source));
            self.bytes += bytes;
        }
        parsed
    }
}

fn cached_parse(src: &str) -> Arc<ParsedMarkdown> {
    cached_parse_for(src, Source::Reply)
}

fn cached_parse_for(src: &str, source: Source) -> Arc<ParsedMarkdown> {
    if src.len() > MAX_CACHED_SOURCE {
        return Arc::new(source.parse(src));
    }
    static CACHE: OnceLock<Mutex<ParseCache>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_for(src, source)
}

// A transcript has no separate caption field. Only compact, unstructured text
// qualifies. Never turn a full answer, list, link or multiline prompt into a label.
pub(crate) fn compact_caption(text: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    !text.contains(['\n', '\r']) && text.graphemes(true).nth(80).is_none()
}

fn is_label(parsed: &ParsedMarkdown) -> bool {
    matches!(&parsed.0[..], [Block { kind: Kind::Paragraph(line), depth: 0, quote: 0, .. }]
        if line.links.is_empty() && compact_caption(&line.text))
}

pub(crate) fn follows_photo(src: &str) -> bool {
    // Check only small candidate messages when building the windowing keys.
    !src.trim().is_empty()
        && src.len() <= 1024
        && !src.trim().contains(['\n', '\r'])
        && is_label(&cached_parse(src))
}

pub(crate) fn render_illustrated(
    src: &str,
    t: &Theme,
    fade: Option<StreamFade>,
    photos: Vec<AnyElement>,
) -> AnyElement {
    let source = if fade.is_some() {
        Source::Live
    } else {
        Source::Reply
    };
    let parsed = cached_parse_for(src, source);
    let fades = block_fades(src, &parsed, fade.unwrap_or_default());
    // The image tool's caption can occupy the following transcript entry.
    // Keep that entry selectable and don't alter its source or identity.
    if photos.is_empty()
        && let [
            Block {
                kind: Kind::Paragraph(line),
                ..
            },
        ] = &parsed.0[..]
    {
        return caption(inline(line, t, StreamFade::default(), 0), t, 0).into_any_element();
    }
    render_parsed(&parsed, t, &fades, "markdown-answer", photos)
}

fn gap(previous: &Block, next: &Block) -> f32 {
    if matches!(next.kind, Kind::Heading(..)) {
        13.
    } else if matches!(previous.kind, Kind::Heading(..)) {
        4.
    } else if previous.depth > 0 && next.depth > 0 {
        if next.marker.is_some() { 3. } else { 6. }
    } else if previous.quote > 0 && next.quote > 0 {
        4.
    } else {
        9.
    }
}

fn render_parsed(
    parsed: &ParsedMarkdown,
    t: &Theme,
    fades: &[StreamFade],
    scope: &'static str,
    photos: Vec<AnyElement>,
) -> AnyElement {
    // The entry ID and this scope keep horizontal positions and link press
    // state independent even for identical blocks in reasoning and the answer.
    let mut col = div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .flex()
        .flex_col()
        .text_color(t.text)
        .text_size(fs(13.5))
        .line_height(fs(21.));
    // Explicit Markdown figures consume attached bytes in source order. With no
    // markers the photos precede the reply. Never fetch a Markdown destination.
    let gallery = !photos.is_empty() && !parsed.0.iter().any(|b| matches!(b.kind, Kind::Image(_)));
    let compact = gallery && is_label(parsed);
    let mut photos = photos.into_iter();
    let mut diagram_tails = Vec::new();
    if gallery {
        col = col.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(photos.by_ref()),
        );
    }
    for (index, block) in parsed.0.iter().enumerate() {
        let fade = fades.get(index).copied().unwrap_or_default();
        let content = match &block.kind {
            Kind::Paragraph(text) => {
                let line = inline(text, t, fade, index);
                if compact {
                    caption(line, t, index)
                } else {
                    line
                }
            }
            Kind::Heading(level, text) => {
                let (size, height) = match level {
                    1 => (19., 26.),
                    2 => (16.5, 23.),
                    3 => (15., 22.),
                    _ => (14., 21.),
                };
                inline(text, t, fade, index)
                    .text_size(fs(size))
                    .line_height(fs(height))
                    .text_color(t.text_strong)
                    .font_weight(FontWeight::BOLD)
            }
            Kind::Image(alt) => {
                let photo = photos.next();
                let label = match (photo.is_some(), alt.is_empty()) {
                    (true, true) => None,
                    (false, true) => Some(SharedString::from("Image")),
                    (_, false) => Some(alt.clone()),
                };
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .children(photo)
                    .when_some(label, |d, label| {
                        d.child(caption(div().child(label), t, index))
                    })
            }
            Kind::Code {
                language,
                body,
                diagram: true,
            } => {
                // The actual next paragraph can wrap on a narrow column or
                // at larger text sizes. Don't estimate it from source length.
                let tail = std::rc::Rc::new(std::cell::Cell::new(px(0.)));
                if matches!(
                    parsed.0.get(index + 1).map(|b| &b.kind),
                    Some(Kind::Paragraph(_))
                ) {
                    diagram_tails.push((index + usize::from(gallery), tail.clone()));
                }
                div().w_full().min_w_0().child(mermaid::Diagram {
                    language: language.clone(),
                    source: body.clone(),
                    theme: *t,
                    index,
                    tail,
                })
            }
            Kind::Code { language, body, .. } => literal_code(language, body, t, index),
            Kind::Rule => div().w_full().h(px(1.)).bg(t.input_border),
            Kind::Table(data) => table(data, t, index),
        };
        let mut row = if block.depth > 0 {
            list_row(block.marker, block.depth - 1, content, t)
        } else {
            content
        };
        if block.quote > 0 {
            row = div()
                .w_full()
                .min_w_0()
                .ink_left(t.border_focus)
                .pl(px(11. * f32::from(block.quote)))
                .child(row);
        }
        let spacing = if index == 0 && gallery {
            if compact { 4. } else { 8. }
        } else if index == 0 {
            0.
        } else {
            gap(&parsed.0[index - 1], block)
        };
        col = col.child(row.mt(px(spacing)));
    }
    // Mismatched attachment and marker counts must not drop a photo.
    for photo in photos {
        col = col.child(div().w_full().mt(px(4.)).child(photo));
    }
    if !diagram_tails.is_empty() {
        col = col.on_children_prepainted(move |rows, _, _| {
            for (i, tail) in &diagram_tails {
                if let Some(next) = rows.get(i + 1) {
                    tail.set(next.bottom() - rows[*i].bottom());
                }
            }
        });
    }
    col.id(scope).into_any_element()
}

/// Keep text in normal block flow. Native GPUI flex text can measure a bounded
/// row yet paint an unwrapped line. The marker is independently positioned.
fn list_row(marker: Option<Marker>, indent: u8, content: gpui::Div, t: &Theme) -> gpui::Div {
    let offset = px(f32::from(indent) * 14.);
    let (marker, gutter) = match marker {
        Some(Marker::Number(n)) => {
            let number = format!("{n}.");
            let gutter = fs(8. * number.len() as f32 + 6.);
            // Very long ordinals need not crowd the body off the screen.
            let size = fs(13.).min(px(76. / (0.6 * number.len() as f32)));
            (div().text_size(size).child(number), gutter.min(px(84.)))
        }
        Some(Marker::Bullet) => (div().child(if indent == 0 { "•" } else { "◦" }), fs(18.)),
        Some(Marker::Task(done)) => {
            let color = if done { t.ok } else { t.text_secondary };
            let tick = div()
                .size(fs(13.))
                .rounded(fs(3.))
                .border_1()
                .border_color(color)
                .when(done, |d| {
                    d.bg(color)
                        .text_color(t.background)
                        .text_size(fs(11.))
                        .line_height(fs(11.))
                        .text_center()
                        .font_weight(FontWeight::BOLD)
                        .child("✓")
                });
            (div().pt(fs(4.)).child(tick), fs(21.))
        }
        None => (div(), fs(21.)),
    };
    div()
        .relative()
        .w_full()
        .min_w_0()
        .max_w_full()
        .min_h(fs(21.))
        .pl(gutter + offset)
        .child(
            div()
                .absolute()
                .left(offset)
                .top_0()
                .w(gutter - fs(4.))
                .text_center()
                .whitespace_nowrap()
                .text_color(t.text_secondary)
                .child(marker),
        )
        .child(content)
}

fn caption(line: gpui::Div, t: &Theme, index: usize) -> gpui::Div {
    line.debug_selector(move || format!("image-caption-{index}"))
        .w_full()
        .min_w_0()
        .truncate()
        .text_color(t.text_secondary)
        .text_size(fs(12.))
        .line_height(fs(18.))
}

/// Size columns once across all rows, allowing short tables to fill the
/// column and long cells to wrap. Only the table scrolls when it can't fit.
fn table(table: &Table, t: &Theme, index: usize) -> gpui::Div {
    let widths: Vec<_> = table
        .columns
        .iter()
        .map(|c| fs(12.5) * (0.61 * c.width.clamp(4, 22) as f32) + px(18.))
        .collect();
    let width: gpui::Pixels = widths.iter().copied().sum();
    let mut grid = div()
        .debug_selector(move || format!("markdown-table-content-{index}"))
        .flex_none()
        .w(width)
        .min_w_full()
        .text_size(fs(12.5))
        .line_height(fs(18.));
    for (r, cells) in table.cells.chunks(widths.len()).enumerate() {
        let mut row = div()
            .w_full()
            .flex()
            .when(r == 0, |d| {
                d.bg(t.surface_elevated)
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_strong)
            })
            .when(r > 0, |d| d.border_t_1().border_color(t.border));
        for (c, cell) in cells.iter().enumerate() {
            let mut text = inline(cell, t, StreamFade::default(), r * widths.len() + c);
            text = match table.columns[c].align {
                pulldown_cmark::Alignment::Center => text.text_center(),
                pulldown_cmark::Alignment::Right => text.text_right(),
                _ => text,
            };
            row = row.child(
                div()
                    .w(widths[c])
                    .min_w_0()
                    .flex_shrink_0()
                    .flex_grow(1.)
                    .px(px(8.))
                    .py(px(5.))
                    .child(text),
            );
        }
        grid = grid.child(row);
    }
    div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .rounded(px(7.))
        .overflow_hidden()
        .border_1()
        .border_color(t.input_border)
        .child(
            div()
                .id(("markdown-table", index))
                .debug_selector(move || format!("markdown-table-{index}"))
                .w_full()
                .min_w_0()
                .flex()
                .overflow_x_scroll()
                .on_scroll_wheel(horizontal_scroll)
                .child(grid),
        )
}

fn horizontal_scroll(
    event: &gpui::ScrollWheelEvent,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let delta = event.delta.pixel_delta(window.line_height());
    if delta.x.abs() > delta.y.abs() {
        // A sideways drag reads the pane, not the neighboring session tab.
        cx.stop_propagation();
    }
}

fn inline(parsed: &ParsedInline, t: &Theme, fade: StreamFade, index: usize) -> gpui::Div {
    let highlights = parsed
        .spans
        .iter()
        .map(|(range, style)| {
            let highlight = HighlightStyle {
                color: (style.code || style.link || style.bold).then_some(t.text_strong),
                background_color: style.code.then_some(t.inline_code_bg),
                font_weight: style.bold.then_some(FontWeight::BOLD),
                font_style: style.italic.then_some(FontStyle::Italic),
                underline: style.link.then_some(gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(t.text_secondary),
                    ..Default::default()
                }),
                strikethrough: style.strike.then_some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            };
            (range.clone(), highlight)
        })
        .collect();
    let highlights = merge_fade_highlights(&parsed.text, highlights, fade);
    let text = StyledText::new(parsed.text.clone()).with_highlights(highlights);
    let body = div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .whitespace_normal()
        .overflow_hidden();
    if parsed.links.is_empty() {
        body.child(text)
    } else {
        // InteractiveText listens for mouse-up. Mobile delivers a recognized
        // touch click instead, after cancelling drags and long presses.
        let layout = text.layout().clone();
        let links = parsed.links.clone();
        body.child(
            div()
                .id(("markdown-link", index))
                .child(text)
                .on_click(move |event, window, cx| {
                    let Ok(end) = layout.index_for_position(event.position()) else {
                        return;
                    };
                    let start = match event {
                        gpui::ClickEvent::Touch(_) => end,
                        gpui::ClickEvent::Mouse(click) => {
                            match layout.index_for_position(click.down.position) {
                                Ok(start) => start,
                                Err(_) => return,
                            }
                        }
                        gpui::ClickEvent::Keyboard(_) => return,
                    };
                    if let Some((_, url)) = links
                        .iter()
                        .find(|(r, _)| r.contains(&start) && r.contains(&end))
                    {
                        cx.stop_propagation();
                        if let Some(target) = crate::app::private_firefox::review_target(url) {
                            crate::app::private_firefox::review_tap(target, window, cx);
                        } else {
                            cx.open_url(url);
                        }
                    }
                }),
        )
    }
}

fn literal_code(
    language: &SharedString,
    body: &SharedString,
    t: &Theme,
    index: usize,
) -> gpui::Div {
    code_frame(
        div()
            .w_full()
            .min_w_0()
            .when(!language.is_empty(), |d| {
                d.child(
                    div()
                        .pt(px(2.))
                        .px(px(7.))
                        .truncate()
                        .text_size(fs(11.))
                        .line_height(fs(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_secondary)
                        .child(language.clone()),
                )
            })
            .child(code_block(body, t, index)),
        t,
    )
}

/// The frame belongs to the viewport, not the horizontally scrolling content.
/// Leave four pixels outside the scroller for the pen even at the far end.
fn code_frame(pane: impl IntoElement, t: &Theme) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .p(px(4.))
        .rounded(px(8.))
        .bg(t.code_bg)
        .ink_border(8., t.input_border)
        .child(pane)
}

/// Literal code must remain reachable rather than clipped. GPUI repeats leading
/// indentation on soft wraps, which can consume the whole content width at large
/// text sizes. Bound horizontal scrolling to the code pane, not the transcript.
fn code_block(code: &SharedString, t: &Theme, index: usize) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("markdown-code", index))
        .debug_selector(move || format!("markdown-code-{index}"))
        .w_full()
        .min_w_0()
        .max_w_full()
        .flex()
        .items_start()
        .overflow_x_scroll()
        .on_scroll_wheel(horizontal_scroll)
        .p(px(7.))
        .font_family(crate::theme::FONT)
        .text_size(crate::system::fs(12.))
        .line_height(crate::system::fs(18.))
        .text_color(t.text)
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .debug_selector(move || format!("markdown-code-content-{index}"))
                .child(code.clone()),
        )
}

#[cfg(test)]
#[path = "markdown/overflow_tests.rs"]
mod overflow_tests;

#[cfg(test)]
mod tests {
    use super::*;

    use super::parse::InlineStyle;

    fn parse_inline(source: &str) -> (String, Vec<(std::ops::Range<usize>, InlineStyle)>) {
        let parsed = parse_markdown(source);
        let inline = parsed.0[0].inline().unwrap();
        (inline.text.to_string(), inline.spans.clone())
    }

    #[test]
    fn citation_cache_preserves_raw_prefix_offsets_and_real_link_styles() {
        let old = "**Résumé** 🍵. \u{e200}ci";
        let new = "te\u{e202}turn0view0\u{e201} [Proof](https://example.test/article)";
        let raw = format!("{old}{new}");
        let mut cache = ParseCache::default();
        assert_eq!(
            *cache.get_for(old, Source::Live),
            parse_markdown("**Résumé** 🍵.")
        );
        assert_eq!(*cache.get(old), parse_markdown(old));
        assert_eq!(*cache.get_for(&raw, Source::Notice), parse_markdown(&raw));
        let parsed = cache.get_for(&raw, Source::Live);
        assert!(Arc::ptr_eq(&parsed, &cache.get_for(&raw, Source::Live)));
        assert_eq!(parsed, cache.get(&raw));
        let text = parsed.0[0].inline().unwrap();
        assert_eq!(text.text.as_ref(), "Résumé 🍵. Proof");
        assert!(
            text.spans
                .iter()
                .any(|(range, style)| style.link && &text.text[range.clone()] == "Proof")
        );
        let fades = block_fades(
            &raw,
            &parsed,
            StreamFade {
                bytes: new.len(),
                amount: 0.5,
            },
        );
        assert_eq!(fades[0].bytes, " Proof".len());
    }

    #[test]
    fn citation_filter_precedes_markdown_layout_but_keeps_code_literal() {
        let marker = "\u{e200}cite\u{e202}turn0view0\u{e201}";
        let source = format!(
            "# Title {marker}\n- Item {marker}\n> Quote {marker}\n`{marker}`\n```\n{marker}\n```"
        );
        let expected = format!("# Title\n- Item\n> Quote\n`{marker}`\n```\n{marker}\n```");
        assert_eq!(*cached_parse(&source), parse_markdown(&expected));
        let large = "a".repeat(MAX_CACHED_SOURCE + 1);
        assert_eq!(
            *cached_parse(&format!("{large} {marker}")),
            parse_markdown(&large)
        );
    }

    #[test]
    fn fades_merge_with_emphasis_without_overlapping_or_duplicating_bytes() {
        let text = "old bold é new";
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        for start in (0..=text.len()).filter(|start| text.is_char_boundary(*start)) {
            let runs = merge_fade_highlights(
                text,
                vec![(4..11, bold)],
                StreamFade {
                    bytes: text.len() - start,
                    amount: 0.85,
                },
            );
            if start == text.len() {
                assert_eq!(runs, vec![(4..11, bold)]);
                continue;
            }
            let mut at = 0;
            for (range, style) in runs {
                assert_eq!(range.start, at, "runs remain contiguous");
                assert!(text.is_char_boundary(range.end));
                assert_eq!(
                    style.font_weight,
                    (range.start >= 4 && range.end <= 11).then_some(FontWeight::SEMIBOLD)
                );
                assert_eq!(style.fade_out, (range.start >= start).then_some(0.85));
                at = range.end;
            }
            assert_eq!(at, text.len(), "exactly one run per shaped byte");
        }
    }

    #[test]
    fn streaming_fade_preserves_old_blocks_and_old_inline_prefix() {
        let old = "# **é**\n\nOld `code` and **bold** ";
        let new = "new *中*\n\n- fresh\n```\nraw\n```";
        let src = format!("{old}{new}");
        let parsed = parse_markdown(&src);
        let fades = block_fades(
            &src,
            &parsed,
            StreamFade {
                bytes: new.len(),
                amount: 0.85,
            },
        );
        assert_eq!(fades[0].bytes, 0);
        assert_eq!(fades[1].bytes, "new 中".len());
        assert_eq!(fades[2].bytes, "fresh".len());
        assert_eq!(
            fades[3],
            StreamFade::default(),
            "code remains full contrast"
        );
        let prose = parsed.0[1].inline().unwrap();
        let highlights = fade_tail_highlights(&prose.text, fades[1]);
        let range = &highlights[0].0;
        assert_eq!(&prose.text[range.clone()], "new 中");
        assert_eq!(&prose.text[..range.start], "Old code and bold ");
        assert_eq!(
            parse_markdown(&src),
            parsed,
            "fade never alters measured text"
        );
        assert!(block_fades(&src, &parsed, StreamFade::default()).is_empty());
    }

    #[test]
    fn fade_ranges_are_utf8_safe_and_clamped() {
        let ranges = fade_tail_highlights(
            "a🦀",
            StreamFade {
                bytes: 1,
                amount: 2.0,
            },
        );
        assert_eq!(ranges[0].0, 1..5);
        assert_eq!(ranges[0].1.fade_out, Some(1.0));
        assert!(
            fade_tail_highlights(
                "é",
                StreamFade {
                    bytes: 99,
                    amount: 0.0
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn inline_links_present_labels_and_keep_code_and_malformed_input_literal() {
        let source = "See [**é docs**](https://example.test/a_(b)) and `[raw](url)` [broken](url";
        let (text, spans) = parse_inline(source);
        assert_eq!(text, "See é docs and [raw](url) [broken](url");
        assert!(
            spans
                .iter()
                .any(|(range, style)| &text[range.clone()] == "é docs" && style.link && style.bold)
        );
        assert!(
            spans
                .iter()
                .any(|(range, style)| &text[range.clone()] == "[raw](url)"
                    && style.code
                    && !style.link)
        );
    }

    #[test]
    fn cache_reuses_unchanged_parse_and_invalidates_every_stream_prefix() {
        let mut cache = ParseCache::default();
        let src = "# é\n\n**bold** and `code`\n- item\n```rust\nfn x() {}\n```\n";
        let mut previous = None;
        for end in (0..=src.len()).filter(|end| src.is_char_boundary(*end)) {
            let prefix = &src[..end];
            let parsed = cache.get(prefix);
            assert_eq!(*parsed, parse_markdown(prefix));
            assert!(Arc::ptr_eq(&parsed, &cache.get(prefix)));
            if let Some(previous) = previous {
                assert!(!Arc::ptr_eq(&parsed, &previous));
            }
            previous = Some(parsed);
        }
        // No theme or GPUI element is retained, including for reasoning rendering.
        assert!(Arc::ptr_eq(&cached_parse(src), &cached_parse(src)));
    }

    #[test]
    fn cache_evicts_least_recently_used_entries_and_releases_them() {
        let mut cache = ParseCache::default();
        let oldest = cache.get("oldest");
        let evicted = Arc::downgrade(&cache.get("evict me"));
        for i in 2..CACHE_ENTRIES {
            cache.get(&format!("entry {i}"));
        }
        assert!(Arc::ptr_eq(&oldest, &cache.get("oldest")));
        cache.get("new entry");
        assert!(evicted.upgrade().is_none());
        assert!(Arc::ptr_eq(&oldest, &cache.get("oldest")));
        assert_eq!(cache.entries.len(), CACHE_ENTRIES);
        assert!(cache.bytes <= CACHE_BYTES);
    }

    #[test]
    fn cache_bounds_bytes_and_bypasses_oversized_or_amplified_input() {
        let mut cache = ParseCache::default();
        for i in 0..100 {
            cache.get(&format!("{i} {}", "x".repeat(40_000)));
            assert!(cache.bytes <= CACHE_BYTES);
            assert_eq!(
                cache.bytes,
                cache.entries.iter().map(|entry| entry.2).sum::<usize>()
            );
        }
        assert!(cache.entries.len() < CACHE_ENTRIES);
        let before = (cache.entries.len(), cache.bytes);
        for src in [
            "x".repeat(MAX_CACHED_SOURCE + 1),
            "- \n".repeat(MAX_CACHED_SOURCE / 3),
        ] {
            let first = cache.get(&src);
            assert!(!Arc::ptr_eq(&first, &cache.get(&src)));
            assert_eq!((cache.entries.len(), cache.bytes), before);
        }
    }

    #[test]
    fn cache_reuses_large_replies_within_the_same_byte_budget() {
        let mut cache = ParseCache::default();
        let source = "é plain reply ".repeat(20_000);
        assert!(source.len() > 64 * 1024);
        let first = cache.get(&source);
        assert!(Arc::ptr_eq(&first, &cache.get(&source)));
        assert_eq!(*first, parse_markdown(&source));
        for n in 0..20 {
            let source = format!("{n} {}", "a".repeat(200_000));
            cache.get(&source);
            assert!(cache.bytes <= CACHE_BYTES);
        }
    }

    /// Run: justrust test -p jcode-mobile markdown::tests::benchmark_parse_cache --release -- --ignored --nocapture
    /// Reports parsing only, not GPUI layout/paint. No timing assertion on shared runners.
    #[test]
    #[ignore = "reproducible parsing microbenchmark"]
    fn benchmark_parse_cache() {
        use std::{hint::black_box, time::Instant};
        for (label, src, iterations) in [
            ("small", "# Heading\n\nA **bold** and *italic* é paragraph with `code`.\n- item\n12) ordered\n```rust\nfn main() {}\n```\n\n".repeat(40), 2_000),
            ("large-plain", "Plain English with UTF-8 é 中 🦀 and no formatting. ".repeat(6_000), 100),
            ("large-mixed", "A **bold** and *italic é* paragraph with `code`. ".repeat(5_000), 100),
        ] {
            assert_eq!(*cached_parse(&src), parse_markdown(&src));
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(parse_markdown(black_box(&src)));
            }
            let uncached = start.elapsed();
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(cached_parse(black_box(&src)));
            }
            let cached = start.elapsed();
            eprintln!(
                "markdown {label}: {iterations} iterations, {} source bytes, cold {:.6} ms/op, warm {:.6} ms/op",
                src.len(),
                uncached.as_secs_f64() * 1_000. / iterations as f64,
                cached.as_secs_f64() * 1_000. / iterations as f64,
            );
        }
    }

    #[test]
    fn escapes_stay_literal_not_formatting() {
        let (text, spans) = parse_inline(r"\*\*literal\*\* and C:\Users\me \\");
        assert_eq!(text, r"**literal** and C:\Users\me \");
        assert!(spans.is_empty());
        let (text, spans) = parse_inline(r"*\*\*Adding TODO initialization\*\**");
        assert_eq!(text, "**Adding TODO initialization**");
        assert_eq!(
            spans,
            vec![(
                0..text.len(),
                InlineStyle {
                    italic: true,
                    ..Default::default()
                }
            )]
        );
    }

    #[test]
    fn code_is_literal_and_matches_exact_backtick_runs() {
        let (text, spans) = parse_inline(r"`` `x` \* **é** ``");
        assert_eq!(text, r"`x` \* **é**");
        assert_eq!(
            spans,
            vec![(
                0..text.len(),
                InlineStyle {
                    code: true,
                    ..Default::default()
                }
            )]
        );
        assert_eq!(parse_inline("`unterminated").0, "`unterminated");
        assert_eq!(parse_inline("``one`two``").0, "one`two");
        assert_eq!(parse_inline("``unmatched`tail").0, "``unmatched`tail");
    }

    #[test]
    fn nested_styles_have_sorted_nonoverlapping_utf8_ranges() {
        for (source, expected) in [
            ("**é `x*y`**", "é x*y"),
            ("*a **é** c*", "a é c"),
            ("**a *é***", "a é"),
            ("***é***", "é"),
        ] {
            let (text, spans) = parse_inline(source);
            assert_eq!(text, expected, "{source}");
            assert!(!text.contains('`'));
            let mut end = 0;
            for (range, _) in spans {
                assert!(range.start >= end);
                assert!(text.get(range.clone()).is_some());
                end = range.end;
            }
        }
    }

    #[test]
    fn incomplete_and_non_delimiter_asterisks_survive() {
        for source in [
            "**unfinished",
            "*unfinished",
            "2 * 3",
            "trailing\\",
            "é\\中",
        ] {
            assert_eq!(parse_inline(source).0, source);
        }
    }
}

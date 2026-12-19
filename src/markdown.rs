//! Lightweight markdown for assistant replies: paragraphs, headings, bullet
//! lists, fenced code blocks, and inline `code` / **bold** spans.

use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*,
    px,
};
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
    render_parsed(&cached_parse(src), &muted, &[], "markdown-reasoning")
}

pub(crate) fn render(src: &str, t: &Theme, source: Source) -> AnyElement {
    render_parsed(&cached_parse_for(src, source), t, &[], "markdown-answer")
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
    render_parsed(&parsed, t, &fades, "markdown-answer")
}

pub(crate) fn render_reasoning_streaming(src: &str, t: &Theme, fade: StreamFade) -> AnyElement {
    let muted = Theme {
        text: t.text_muted,
        text_strong: t.text_muted,
        ..*t
    };
    let parsed = cached_parse_for(src, Source::Live);
    let fades = block_fades(src, &parsed, fade);
    render_parsed(&parsed, &muted, &fades, "markdown-reasoning")
}

fn block_inline(block: &Block) -> Option<&ParsedInline> {
    match block {
        Block::Paragraph(text)
        | Block::Heading(text)
        | Block::Bullet(_, text)
        | Block::Ordered(_, _, text)
        | Block::Quote(text) => Some(text),
        Block::Code(_) => None,
    }
}

/// Parse the already-visible source prefix using the same parser. Compare its
/// rendered bytes, not approximate markdown marker lengths, to keep old prose
/// fully opaque even when the release lands inside an existing paragraph.
/// Code keeps full contrast, matching the desktop policy.
fn block_fades(src: &str, parsed: &ParsedMarkdown, fade: StreamFade) -> Vec<StreamFade> {
    if fade.bytes == 0 || fade.amount <= 0.0 {
        return Vec::new();
    }
    let start = src.floor_char_boundary(src.len().saturating_sub(fade.bytes));
    let old = cached_parse_for(&src[..start], Source::Live);
    parsed
        .0
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let Some(text) = block_inline(block) else {
                return StreamFade::default();
            };
            let old_text = old.0.get(index).and_then(block_inline);
            let shared = old_text.map_or(0, |old| {
                text.text
                    .chars()
                    .zip(old.text.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(c, _)| c.len_utf8())
                    .sum()
            });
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

#[derive(Debug, PartialEq, Eq)]
struct ParsedInline {
    text: SharedString,
    spans: Vec<(std::ops::Range<usize>, InlineStyle)>,
}

impl ParsedInline {
    fn new(src: &str) -> Self {
        let (text, spans) = parse_inline(src);
        Self {
            text: text.into(),
            spans,
        }
    }

    fn bytes(&self) -> usize {
        self.text.len()
            + 64
            + self.spans.capacity() * std::mem::size_of::<(std::ops::Range<usize>, InlineStyle)>()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Block {
    Paragraph(ParsedInline),
    Heading(ParsedInline),
    Bullet(usize, ParsedInline),
    Ordered(usize, SharedString, ParsedInline),
    Quote(ParsedInline),
    Code(SharedString),
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedMarkdown(Vec<Block>);

impl ParsedMarkdown {
    fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 64
            + self.0.capacity() * std::mem::size_of::<Block>()
            + self
                .0
                .iter()
                .map(|block| match block {
                    Block::Paragraph(text)
                    | Block::Heading(text)
                    | Block::Bullet(_, text)
                    | Block::Quote(text) => text.bytes(),
                    Block::Ordered(_, number, text) => number.len() + 64 + text.bytes(),
                    Block::Code(text) => text.len() + 64,
                })
                .sum::<usize>()
    }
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

fn parse_markdown(src: &str) -> ParsedMarkdown {
    let mut blocks = Vec::new();
    let mut lines = src.lines().peekable();
    let mut para = Vec::new();
    let flush = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph(ParsedInline::new(&para.join(" "))));
            para.clear();
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            flush(&mut para, &mut blocks);
            let mut code = Vec::new();
            for line in lines.by_ref() {
                if line.trim_start().starts_with("```") {
                    break;
                }
                code.push(line);
            }
            blocks.push(Block::Code(code.join("\n").into()));
        } else if trimmed.is_empty() {
            flush(&mut para, &mut blocks);
        } else if let Some(h) = trimmed.strip_prefix('#') {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Heading(ParsedInline::new(
                h.trim_start_matches('#').trim(),
            )));
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Bullet(list_indent(line), ParsedInline::new(item)));
        } else if let Some((num, item)) = ordered_item(trimmed) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Ordered(
                list_indent(line),
                format!("{num}.").into(),
                ParsedInline::new(item),
            ));
        } else if let Some(quote) = trimmed
            .strip_prefix("> ")
            .or_else(|| (trimmed == ">").then_some(""))
        {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Quote(ParsedInline::new(quote)));
        } else {
            para.push(trimmed);
        }
    }
    flush(&mut para, &mut blocks);
    ParsedMarkdown(blocks)
}

fn render_parsed(
    parsed: &ParsedMarkdown,
    t: &Theme,
    fades: &[StreamFade],
    scope: &'static str,
) -> AnyElement {
    // Code panes retain scroll state by block index. Reasoning and answer may
    // both contain block zero within the same transcript row.
    let mut col = div()
        .id(scope)
        .w_full()
        .min_w_0()
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_size(crate::system::fs(13.5))
        .line_height(crate::system::fs(21.));
    for (index, block) in parsed.0.iter().enumerate() {
        let fade = fades.get(index).copied().unwrap_or_default();
        match block {
            Block::Paragraph(text) => {
                col = col.child(inline(text, t, fade));
            }
            Block::Code(code) => {
                col = col.child(code_frame(code_block(code, t, index), t));
            }
            Block::Heading(h) => {
                col = col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w_full()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(crate::system::fs(14.))
                        .child(inline(h, t, fade)),
                );
            }
            Block::Bullet(indent, item) => {
                col = col.child(list_row("•".into(), *indent, item, t, fade));
            }
            Block::Ordered(indent, num, item) => {
                col = col.child(list_row(num.clone(), *indent, item, t, fade));
            }
            Block::Quote(text) => {
                col = col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w_full()
                        .ink_left(t.text_muted)
                        .pl(px(12.))
                        .child(inline(text, t, fade)),
                );
            }
        }
    }
    col.into_any_element()
}

/// Retain a visible nesting hint without consuming an unbounded narrow viewport.
fn list_indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum::<usize>()
        .min(8)
        / 2
}

/// Keep text in normal block flow. Native GPUI flex text can measure a bounded
/// row yet paint an unwrapped line, so geometry-only checks are not sufficient.
/// The marker is independently positioned and never participates in text sizing.
fn list_row(
    marker: SharedString,
    indent: usize,
    item: &ParsedInline,
    t: &Theme,
    fade: StreamFade,
) -> gpui::Div {
    let offset = px(indent as f32 * 12.);
    let gutter = crate::system::fs(if marker.len() > 3 { 42. } else { 28. });
    div()
        .relative()
        .w_full()
        .min_w_0()
        .max_w_full()
        .pl(gutter + offset)
        .child(
            div()
                .absolute()
                .left(px(4.) + offset)
                .top(px(0.))
                .text_color(t.text_muted)
                .child(marker),
        )
        .child(inline(item, t, fade))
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
        .on_scroll_wheel(|event: &gpui::ScrollWheelEvent, window, cx| {
            let delta = event.delta.pixel_delta(window.line_height());
            if delta.x.abs() > delta.y.abs() {
                // This gesture reads code, not the neighboring session tab.
                cx.stop_propagation();
            }
        })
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

/// `12. item` or `12) item` -> ("12", "item").
fn ordered_item(line: &str) -> Option<(&str, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = &line[digits..];
    let item = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    Some((&line[..digits], item))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let text = block_inline(&parsed.0[0]).unwrap();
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
        let prose = block_inline(&parsed.0[1]).unwrap();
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
    fn chunked_inline_matches_scalar_reference() {
        fn check(source: &str) {
            assert_eq!(
                parse_inline(source),
                parse_inline_impl::<false>(source),
                "{source:?}"
            );
        }
        // Exhaustive short combinations exercise adjacent runs and escaped markers.
        let tokens = [
            "a", "é", "中", "🦀", "*", "**", "***", "`", "``", "\\", " ", "\n",
        ];
        for a in tokens {
            for b in tokens {
                for c in tokens {
                    for d in tokens {
                        check(&[a, b, c, d].concat());
                    }
                }
            }
        }
        // Longer deterministic mixtures exercise nesting and code skipping.
        let mut seed = 0x431b_782a_u64;
        for _ in 0..4_000 {
            let mut source = String::new();
            for _ in 0..80 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                source.push_str(tokens[(seed >> 32) as usize % tokens.len()]);
            }
            check(&source);
        }
        for _ in 0..100 {
            let mut source = String::from("````` unmatched ");
            for _ in 0..1_200 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                source.push_str(tokens[(seed >> 32) as usize % tokens.len()]);
            }
            check(&source);
        }
        for source in [
            "**é *中 `🦀*`* tail**".repeat(100),
            "\\*\\`é\\中 trailing\\".repeat(100),
            "* ".repeat(1_000),
            (1..100).map(|n| format!("{}é ", "`".repeat(n))).collect(),
            format!(
                "`````{} **é `x*y`** \\`z` *a ``é`` b* `tail",
                "plain é ".repeat(300)
            ),
            format!("*`````{}* **a `x`** ``two``", "plain é ".repeat(300)),
        ] {
            check(&source);
            for end in (0..source.len())
                .step_by(37)
                .filter(|end| source.is_char_boundary(*end))
            {
                check(&source[..end]);
            }
        }
    }

    /// Parsing-only timings in milliseconds per operation, including allocating output.
    /// Run with --release -- --ignored --nocapture and compare on the same machine.
    #[test]
    #[ignore = "before/after inline workload microbenchmark"]
    fn benchmark_inline_workloads() {
        use std::{hint::black_box, time::Instant};
        let prose = "Plain English with UTF-8 é 中 🦀 and no formatting. ".repeat(6_000);
        let mixed = "A **bold** and *italic é* paragraph with `literal * code` and \\* escapes. "
            .repeat(3_000);
        let unmatched = (1..250)
            .map(|n| format!("{}é ", "`".repeat(n)))
            .collect::<String>();
        for (label, source, iterations) in [
            ("plain-large", prose.as_str(), 100),
            ("mixed-large", mixed.as_str(), 100),
            ("unmatched-backticks", unmatched.as_str(), 50),
            (
                "unmatched-emphasis",
                "* long plain unmatched é text",
                10_000,
            ),
        ] {
            assert_eq!(parse_inline(source), parse_inline_impl::<false>(source));
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(parse_inline_impl::<false>(black_box(source)));
            }
            let before = start.elapsed().as_secs_f64() * 1_000. / iterations as f64;
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(parse_inline(black_box(source)));
            }
            let after = start.elapsed().as_secs_f64() * 1_000. / iterations as f64;
            eprintln!(
                "{label}: {} bytes, before {before:.6} ms/op, after {after:.6} ms/op",
                source.len()
            );
        }
        let start = Instant::now();
        for end in (1_024..=mixed.len()).step_by(1_024) {
            let end = (end..=mixed.len())
                .find(|end| mixed.is_char_boundary(*end))
                .unwrap();
            black_box(parse_inline_impl::<false>(black_box(&mixed[..end])));
        }
        let before = start.elapsed().as_secs_f64() * 1_000.;
        let start = Instant::now();
        for end in (1_024..=mixed.len()).step_by(1_024) {
            let end = (end..=mixed.len())
                .find(|end| mixed.is_char_boundary(*end))
                .unwrap();
            black_box(parse_inline(black_box(&mixed[..end])));
        }
        let after = start.elapsed().as_secs_f64() * 1_000.;
        let operations = mixed.len() / 1_024;
        eprintln!(
            "streaming mixed 1KiB updates: {operations} prefixes, before {:.6} ms/op, after {:.6} ms/op",
            before / operations as f64,
            after / operations as f64
        );
    }

    #[test]
    fn nested_lists_and_quotes_preserve_structure_without_raw_markers() {
        assert_eq!(
            parse_markdown("- outer\n  - nested\n    12. deeper\n\t- tab\n> **quote**\n>\nplain"),
            ParsedMarkdown(vec![
                Block::Bullet(0, ParsedInline::new("outer")),
                Block::Bullet(1, ParsedInline::new("nested")),
                Block::Ordered(2, "12.".into(), ParsedInline::new("deeper")),
                Block::Bullet(2, ParsedInline::new("tab")),
                Block::Quote(ParsedInline::new("**quote**")),
                Block::Quote(ParsedInline::new("")),
                Block::Paragraph(ParsedInline::new("plain")),
            ])
        );
        assert_eq!(list_indent(&format!("{}- deep", " ".repeat(100))), 4);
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
        assert_eq!(parse_inline(source), parse_inline_impl::<false>(source));
        for source in [
            "\\[label](url)",
            "[label]()",
            "[label](unfinished",
            "[label](two words)",
            "[outer [inner]](url)",
        ] {
            assert_eq!(parse_inline(source), parse_inline_impl::<false>(source));
        }
    }

    #[test]
    fn block_formatting_preserves_existing_semantics() {
        let parsed = parse_markdown(
            "  first  \r\n\tsecond\n\n ### **é** ##  \n - `x`\n * *y*\n 007) z\n2026. literal\n3.5 literal\n ```rust\n  **raw**\n\tcode\n ```closing\nlast\nline\n```\nunclosed\n",
        );
        assert_eq!(
            parsed,
            ParsedMarkdown(vec![
                Block::Paragraph(ParsedInline::new("first   second")),
                Block::Heading(ParsedInline::new("**é** ##")),
                Block::Bullet(0, ParsedInline::new("`x`")),
                Block::Bullet(0, ParsedInline::new("*y*")),
                Block::Ordered(0, "007.".into(), ParsedInline::new("z")),
                Block::Paragraph(ParsedInline::new("2026. literal 3.5 literal")),
                Block::Code("  **raw**\n\tcode".into()),
                Block::Paragraph(ParsedInline::new("last line")),
                Block::Code("unclosed".into()),
            ])
        );
        assert_eq!(parse_markdown("\n \n"), ParsedMarkdown(vec![]));
        assert_eq!(
            parse_markdown("#\n```\n```"),
            ParsedMarkdown(vec![
                Block::Heading(ParsedInline::new("")),
                Block::Code("".into()),
            ])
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

    #[test]
    fn ordered_items() {
        assert_eq!(super::ordered_item("3. ls: list"), Some(("3", "ls: list")));
        assert_eq!(super::ordered_item("12) x"), Some(("12", "x")));
        assert_eq!(super::ordered_item("2026. was a year"), None);
        assert_eq!(super::ordered_item("3.5 GiB"), None);
    }
}

/// Parses escapes before delimiters, so escaped markers never become formatting.
/// Code contents are literal. Ranges use UTF-8 byte offsets, as GPUI requires.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    code: bool,
    link: bool,
}

/// Presentation-only inline links. Destinations are never opened by rendering.
/// Balanced parentheses support ordinary URL paths without exposing raw syntax.
fn inline_link(src: &str) -> Option<(&str, usize)> {
    let rest = src.strip_prefix('[')?;
    let end = rest.find("](")?;
    let label = &rest[..end];
    if label.is_empty() || label.contains(['[', '\\', '\n']) {
        return None;
    }
    let start = end + 3;
    let mut depth = 1usize;
    for (offset, c) in src[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let destination = &src[start..start + offset];
                    return (!destination.is_empty()
                        && !destination.chars().any(char::is_whitespace))
                    .then_some((label, start + offset + 1));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_inline(src: &str) -> (String, Vec<(std::ops::Range<usize>, InlineStyle)>) {
    parse_inline_impl::<true>(src)
}

// The scalar path is retained as a differential oracle in tests. Const specialization
// removes it from the production parser.
fn parse_inline_impl<const CHUNKED: bool>(
    src: &str,
) -> (String, Vec<(std::ops::Range<usize>, InlineStyle)>) {
    struct CodeSearch<'a> {
        root: &'a str,
        // Built only after a failed long search. Ordinary prose and matched code
        // keep the allocation-free search, while adversarial distinct fence lengths
        // cannot repeatedly scan the remaining document. Never retained in the cache.
        runs: Option<std::collections::HashMap<usize, Vec<usize>>>,
    }
    fn append(
        out: &mut String,
        spans: &mut Vec<(std::ops::Range<usize>, InlineStyle)>,
        text: &str,
        style: InlineStyle,
    ) {
        let start = out.len();
        out.push_str(text);
        if let Some((range, _)) = spans
            .last_mut()
            .filter(|(range, previous)| range.end == start && *previous == style)
        {
            range.end = out.len();
        } else if start != out.len() && style != InlineStyle::default() {
            spans.push((start..out.len(), style));
        }
    }
    fn closing<const CHUNKED: bool>(
        src: &str,
        marker: &str,
        code: &mut CodeSearch<'_>,
    ) -> Option<usize> {
        let mut i = 0;
        while i < src.len() {
            let rest = &src[i..];
            if rest.starts_with('\\') {
                i += 1;
                if let Some(c) = src[i..].chars().next() {
                    i += c.len_utf8();
                }
                continue;
            }
            // Do not mistake delimiters inside a code span for emphasis closers.
            if rest.starts_with('`') && marker != "`" {
                let count = rest.bytes().take_while(|b| *b == b'`').count();
                let fence = &rest[..count];
                if let Some(end) = code_end::<CHUNKED>(&rest[count..], fence, code) {
                    i += count + end + count;
                    continue;
                }
            }
            if rest.starts_with(marker) {
                let count = rest.bytes().take_while(|b| *b == b'*').count();
                if marker == "*" && count == 2 {
                    i += count;
                    continue;
                }
                return Some(if marker == "**" && count == 3 {
                    i + 1
                } else {
                    i
                });
            }
            i += if CHUNKED {
                // ASCII marker bytes cannot occur inside a UTF-8 scalar.
                rest.as_bytes()[1..]
                    .iter()
                    .position(|b| matches!(b, b'\\' | b'`' | b'*' | b'['))
                    .map_or(rest.len(), |next| next + 1)
            } else {
                rest.chars().next().unwrap().len_utf8()
            };
        }
        None
    }
    fn code_end<const CHUNKED: bool>(
        src: &str,
        fence: &str,
        code: &mut CodeSearch<'_>,
    ) -> Option<usize> {
        if CHUNKED && let Some(runs) = &code.runs {
            let start = src.as_ptr() as usize - code.root.as_ptr() as usize;
            let candidates = runs.get(&fence.len())?;
            let next = *candidates.get(candidates.partition_point(|offset| *offset < start))?;
            return (next + fence.len() <= start + src.len()).then_some(next - start);
        }
        let mut offset = 0;
        while let Some(pos) = src[offset..].find('`') {
            let start = offset + pos;
            let count = src[start..].bytes().take_while(|b| *b == b'`').count();
            if count == fence.len() {
                return Some(start);
            }
            offset = start + count;
        }
        if CHUNKED && src.len() > 1_024 {
            let mut runs = std::collections::HashMap::<usize, Vec<usize>>::new();
            let mut offset = 0;
            while let Some(pos) = code.root[offset..].find('`') {
                let start = offset + pos;
                let count = code.root[start..]
                    .bytes()
                    .take_while(|b| *b == b'`')
                    .count();
                runs.entry(count).or_default().push(start);
                offset = start + count;
            }
            code.runs = Some(runs);
        }
        None
    }
    fn parse<const CHUNKED: bool>(
        mut src: &str,
        style: InlineStyle,
        depth: usize,
        out: &mut String,
        spans: &mut Vec<(std::ops::Range<usize>, InlineStyle)>,
        code: &mut CodeSearch<'_>,
    ) {
        while !src.is_empty() {
            if let Some(rest) = src.strip_prefix('\\')
                && let Some(c) = rest.chars().next()
                && c.is_ascii_punctuation()
            {
                append(out, spans, &rest[..c.len_utf8()], style);
                src = &rest[c.len_utf8()..];
                continue;
            }
            if src.starts_with('`') {
                let count = src.bytes().take_while(|b| *b == b'`').count();
                if let Some(end) = code_end::<CHUNKED>(&src[count..], &src[..count], code) {
                    let content = src[count..count + end].replace('\n', " ");
                    let content = if content.starts_with(' ')
                        && content.ends_with(' ')
                        && !content.chars().all(|c| c == ' ')
                    {
                        &content[1..content.len() - 1]
                    } else {
                        &content
                    };
                    append(
                        out,
                        spans,
                        content,
                        InlineStyle {
                            code: true,
                            ..style
                        },
                    );
                    src = &src[count + end + count..];
                    continue;
                }
                append(out, spans, &src[..count], style);
                src = &src[count..];
                continue;
            }
            if depth < 32
                && let Some((label, consumed)) = inline_link(src)
            {
                parse::<CHUNKED>(
                    label,
                    InlineStyle {
                        link: true,
                        ..style
                    },
                    depth + 1,
                    out,
                    spans,
                    code,
                );
                src = &src[consumed..];
                continue;
            }
            let marker = if src.starts_with("***") {
                "***"
            } else if src.starts_with("**") {
                "**"
            } else {
                "*"
            };
            if depth < 32
                && src.starts_with(marker)
                // A whitespace opener can never format, regardless of its closer.
                && (!CHUNKED || !src[marker.len()..].starts_with(char::is_whitespace))
                && let Some(end) = closing::<CHUNKED>(&src[marker.len()..], marker, code)
                && end > 0
                && !src[marker.len()..].starts_with(char::is_whitespace)
                && !src[..marker.len() + end].ends_with(char::is_whitespace)
            {
                let nested = match marker {
                    "***" => InlineStyle {
                        bold: true,
                        italic: true,
                        ..style
                    },
                    "**" => InlineStyle {
                        bold: true,
                        ..style
                    },
                    _ => InlineStyle {
                        italic: true,
                        ..style
                    },
                };
                parse::<CHUNKED>(
                    &src[marker.len()..marker.len() + end],
                    nested,
                    depth + 1,
                    out,
                    spans,
                    code,
                );
                src = &src[marker.len() + end + marker.len()..];
                continue;
            }
            let count = if CHUNKED {
                // Consume the current literal scalar plus the entire following plain
                // run. Stop only at ASCII syntax, preserving byte-based span ranges.
                src.as_bytes()[1..]
                    .iter()
                    .position(|b| matches!(b, b'\\' | b'`' | b'*' | b'['))
                    .map_or(src.len(), |next| next + 1)
            } else {
                src.chars().next().unwrap().len_utf8()
            };
            append(out, spans, &src[..count], style);
            src = &src[count..];
        }
    }
    let mut out = String::with_capacity(src.len());
    let mut spans = vec![];
    let mut code = CodeSearch {
        root: src,
        runs: None,
    };
    parse::<CHUNKED>(
        src,
        InlineStyle::default(),
        0,
        &mut out,
        &mut spans,
        &mut code,
    );
    (out, spans)
}

fn inline(parsed: &ParsedInline, t: &Theme, fade: StreamFade) -> AnyElement {
    let highlights = parsed
        .spans
        .iter()
        .map(|(range, style)| {
            (
                range.clone(),
                HighlightStyle {
                    color: (style.code || style.link).then_some(t.text_strong),
                    background_color: style.code.then_some(t.inline_code_bg),
                    font_weight: (style.bold || style.link).then_some(FontWeight::SEMIBOLD),
                    font_style: style.italic.then_some(FontStyle::Italic),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    let highlights = merge_fade_highlights(&parsed.text, highlights, fade);
    div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .whitespace_normal()
        .overflow_hidden()
        .text_color(t.text)
        .child(StyledText::new(parsed.text.clone()).with_highlights(highlights))
        .into_any_element()
}

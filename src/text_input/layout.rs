//! A single set of visual rows for painting, hit testing, and platform queries.
//! A soft wrap has two valid positions for one byte. A hard break has a byte
//! (or CRLF) between the rows. Neither is a two-line-tall insertion cursor.

use super::{LINE_HEIGHT, TextInput};
use gpui::{
    App, Bounds, Font, Hsla, Pixels, Point, SharedString, TextRun, UnderlineStyle, Window,
    WrappedLine, point, px, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const CURSOR_WIDTH: f32 = 2.;

#[derive(Clone, PartialEq)]
pub(super) struct Face {
    font: Font,
    size: Pixels,
    color: Hsla,
    pub line_height: Pixels,
}

impl Face {
    pub fn capture(window: &Window) -> Self {
        let style = window.text_style();
        Self {
            font: style.font(),
            size: style.font_size.to_pixels(window.rem_size()),
            color: style.color,
            line_height: crate::system::fs(LINE_HEIGHT),
        }
    }
}

/// Only transformed text needs a byte mapping. Keep the actual draft verbatim,
/// including CRLF, for copy, IME offsets, draft switching and submission.
pub(super) struct Shaping {
    text: SharedString,
    runs: Vec<TextRun>,
    face: Face,
    multiline: bool,
    secure: bool,
    placeholder: bool,
    offsets: Vec<(usize, usize)>, // (display byte, document byte)
}

impl Shaping {
    pub fn new(input: &TextInput, face: Face, muted: Hsla) -> Self {
        let placeholder = input.content.is_empty();
        let multiline = input.max_lines > 1;
        let mut offsets = Vec::new();
        let text = if placeholder {
            input.placeholder.clone()
        } else if input.secure
            || input.content.contains(['\r', '\u{2028}', '\u{2029}'])
            || (!multiline && input.content.contains('\n'))
        {
            let mut display = String::new();
            for (byte, cluster) in input.content.grapheme_indices(true) {
                offsets.push((display.len(), byte));
                if input.secure {
                    display.push('•');
                } else if matches!(cluster, "\r" | "\n" | "\r\n" | "\u{2028}" | "\u{2029}") {
                    display.push(if multiline { '\n' } else { ' ' });
                } else {
                    display.push_str(cluster);
                }
            }
            offsets.push((display.len(), input.content.len()));
            display.into()
        } else {
            input.content.clone()
        };
        let run = TextRun {
            len: text.len(),
            font: face.font.clone(),
            color: if placeholder { muted } else { face.color },
            ..Default::default()
        };
        let runs = if let Some(mark) = input
            .marked_range
            .as_ref()
            .filter(|_| !placeholder && !input.secure)
        {
            let display_byte = |i| {
                if offsets.is_empty() {
                    i
                } else {
                    offsets[offsets.partition_point(|&(_, b)| b < i)].0
                }
            };
            let start = display_byte(mark.start);
            let end = display_byte(mark.end);
            vec![
                TextRun {
                    len: start,
                    ..run.clone()
                },
                TextRun {
                    len: end - start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - end,
                    ..run
                },
            ]
        } else {
            vec![run]
        };
        Self {
            text,
            runs,
            face,
            multiline,
            secure: input.secure,
            placeholder,
            offsets,
        }
    }

    fn source_byte(&self, index: usize) -> usize {
        if self.placeholder {
            0
        } else if self.offsets.is_empty() {
            index
        } else {
            self.offsets[self.offsets.partition_point(|&(d, _)| d < index)].1
        }
    }

    fn shape(&self, width: Option<Pixels>, window: &Window) -> Vec<WrappedLine> {
        let wrap = width
            .filter(|_| self.multiline && !self.placeholder)
            .map(|w| (w - px(CURSOR_WIDTH)).max(px(1.)));
        window
            .text_system()
            .shape_text(self.text.clone(), self.face.size, &self.runs, wrap, None)
            .map(|lines| lines.into_vec())
            .unwrap_or_else(|_| vec![WrappedLine::default()])
    }

    pub fn measure(&self, width: Option<Pixels>, window: &Window) -> usize {
        self.shape(width, window)
            .iter()
            .map(|line| 1 + line.wrap_boundaries().len())
            .sum()
    }

    pub fn layout(self, width: Pixels, window: &Window) -> Layout {
        let lines = self.shape(Some(width), window);
        let mut rows = Vec::new();
        let mut start = 0;
        for line in &lines {
            let mut glyphs = line.runs().iter().flat_map(|run| &run.glyphs).peekable();
            let mut wraps = line
                .wrap_boundaries()
                .iter()
                .map(|b| &line.runs()[b.run_ix].glyphs[b.glyph_ix])
                .peekable();
            let mut row = Row::default();
            let mut left = px(0.);
            // Walk the same glyphs that WrappedLine::paint places. GPUI's
            // closest_index_for_position can return 0 below the last row and
            // position_for_index always picks the *previous* side of a wrap.
            for i in line
                .text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([line.text.len()])
            {
                let byte = self.source_byte(start + i);
                while glyphs.peek().is_some_and(|g| g.index < i) {
                    glyphs.next();
                }
                let x = glyphs
                    .peek()
                    .map_or(line.unwrapped_layout.width, |g| g.position.x);
                while wraps.peek().is_some_and(|g| g.index <= i) {
                    let boundary = wraps.next().unwrap();
                    row.stops.push((byte, boundary.position.x - left));
                    rows.push(row);
                    row = Row::default();
                    left = boundary.position.x;
                }
                row.stops.push((byte, x - left));
                if self.placeholder {
                    break;
                }
            }
            rows.push(row);
            start += line.text.len() + 1; // GPUI splits on LF, including empty final lines.
        }
        Layout {
            lines,
            rows,
            face: self.face,
            width,
            multiline: self.multiline,
            secure: self.secure,
        }
    }
}

#[derive(Default)]
struct Row {
    // One stop per whole grapheme boundary. The final stop is real even
    // for an empty line or a trailing space, which have no following glyph.
    stops: Vec<(usize, Pixels)>,
}

impl Row {
    fn first(&self) -> usize {
        self.stops[0].0
    }
    fn last(&self) -> usize {
        self.stops.last().unwrap().0
    }
    fn x(&self, byte: usize) -> Pixels {
        let i = self.stops.partition_point(|&(b, _)| b < byte);
        self.stops[i.min(self.stops.len() - 1)].1
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Hit {
    pub byte: usize,
    pub upstream: bool,
    pub character: Option<usize>,
}

pub(super) struct Layout {
    lines: Vec<WrappedLine>,
    rows: Vec<Row>,
    pub face: Face,
    width: Pixels,
    multiline: bool,
    secure: bool,
}

impl Layout {
    pub fn matches(&self, input: &TextInput, width: Pixels, face: &Face) -> bool {
        self.width == width
            && self.face == *face
            && self.multiline == (input.max_lines > 1)
            && self.secure == input.secure
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn row_at(&self, byte: usize, upstream: bool) -> usize {
        let i = self
            .rows
            .partition_point(|row| row.first() <= byte)
            .saturating_sub(1);
        if upstream && i > 0 && self.rows[i - 1].last() == byte {
            i - 1
        } else {
            i
        }
    }

    pub fn position(&self, byte: usize, upstream: bool) -> Point<Pixels> {
        let i = self.row_at(byte, upstream);
        point(self.rows[i].x(byte), self.face.line_height * i)
    }

    pub fn hit(&self, p: Point<Pixels>) -> Hit {
        let i = ((p.y / self.face.line_height) as usize).min(self.rows.len() - 1);
        let stops = &self.rows[i].stops;
        let right = stops.partition_point(|&(_, x)| x <= p.x);
        let left = right.saturating_sub(1);
        let closest = if right < stops.len() && stops[right].1 - p.x < p.x - stops[left].1 {
            right
        } else {
            left
        };
        let byte = stops[closest].0;
        Hit {
            byte,
            upstream: self.rows.get(i + 1).is_some_and(|row| row.first() == byte),
            character: (right > 0 && right < stops.len()).then_some(stops[left].0),
        }
    }

    pub fn scroll(&self, bounds: Bounds<Pixels>, input: &TextInput) -> Point<Pixels> {
        let lh = self.face.line_height;
        let mut offset = point(px(0.), input.scroll_y);
        if !input.read_only {
            let caret = self.position(input.head(), input.upstream);
            let available = (bounds.size.width - px(CURSOR_WIDTH)).max(px(0.));
            if input.max_lines <= 1 {
                let right = self.lines[0].width();
                offset.x = input
                    .scroll_x
                    .min(caret.x)
                    .max(caret.x - available)
                    .min((right - available).max(px(0.)));
            }
            offset.y = offset.y.min(caret.y).max(caret.y + lh - bounds.size.height);
        }
        let overflow = lh * self.row_count() - bounds.size.height;
        offset.y = offset.y.min(overflow).max(px(0.));
        offset
    }

    pub fn caret(
        &self,
        byte: usize,
        upstream: bool,
        origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
    ) -> Bounds<Pixels> {
        let mut p = origin + self.position(byte, upstream);
        let width = px(CURSOR_WIDTH).min(bounds.size.width);
        p.x = p.x.min(bounds.right() - width).max(bounds.left());
        Bounds::new(p, size(width, self.face.line_height))
    }

    /// UIKit asks for the first rect even when the correction or selection
    /// spans multiple visual rows. Its insertion caret uses p..p+1, too.
    pub fn first_rect(
        &self,
        range: Range<usize>,
        upstream: bool,
        origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
    ) -> Bounds<Pixels> {
        let mut rect = self.caret(range.start, upstream, origin, bounds);
        if !range.is_empty() {
            let row = &self.rows[self.row_at(range.start, upstream)];
            let end = (origin.x + row.x(range.end)).min(bounds.right());
            rect.size.width = (end - rect.left()).max(px(0.));
        }
        rect
    }

    pub fn selection(
        &self,
        range: &Range<usize>,
        origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
    ) -> Vec<Bounds<Pixels>> {
        let mut rects = Vec::new();
        if !range.is_empty() {
            let lh = self.face.line_height;
            let first = self.row_at(range.start, false);
            let last = self.row_at(range.end, true);
            for i in first..=last {
                let y = origin.y + lh * i;
                if y >= bounds.bottom() {
                    break;
                }
                if y + lh <= bounds.top() {
                    continue;
                }
                let row = &self.rows[i];
                let start = row.x(range.start);
                let mut end = row.x(range.end);
                if range.end > row.last()
                    && self
                        .rows
                        .get(i + 1)
                        .is_some_and(|next| next.first() > row.last())
                {
                    // Give a selected hard break a visible highlight on blank rows.
                    end += px(CURSOR_WIDTH);
                }
                if end > start {
                    rects.push(Bounds::new(
                        point(origin.x + start, y),
                        size(end - start, lh),
                    ));
                }
            }
        }
        rects
    }

    pub fn paint(
        &self,
        mut origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
        hint: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lh = self.face.line_height;
        for line in &self.lines {
            if origin.y >= bounds.bottom() {
                break;
            }
            let height = line.size(lh).height;
            if origin.y + height > bounds.top()
                && hint.is_none_or(|w| line.width() + px(6.) + w <= bounds.size.width)
            {
                line.paint(origin, lh, gpui::TextAlign::Left, None, window, cx)
                    .ok();
            }
            origin.y += height;
        }
    }
}

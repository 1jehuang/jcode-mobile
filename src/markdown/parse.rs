//! Project CommonMark events directly into the flat rows the phone lays out.
//! No HTML renderer, filesystem lookup, or network load is involved.
use gpui::SharedString;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::{mem, ops::Range};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
    pub strike: bool,
}

#[derive(Debug, PartialEq)]
pub(super) struct ParsedInline {
    pub text: SharedString,
    pub spans: Vec<(Range<usize>, InlineStyle)>,
    pub links: Vec<(Range<usize>, SharedString)>,
}

fn allocation<T>(v: &Vec<T>) -> usize {
    v.capacity() * mem::size_of::<T>() + if v.capacity() > 0 { 64 } else { 0 }
}

impl ParsedInline {
    fn bytes(&self) -> usize {
        self.text.len()
            + 64
            + allocation(&self.spans)
            + allocation(&self.links)
            + self
                .links
                .iter()
                .map(|(_, url)| url.len() + 64)
                .sum::<usize>()
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Column {
    pub align: Alignment,
    pub width: usize,
}

#[derive(Debug, PartialEq)]
pub(super) struct Table {
    pub columns: Vec<Column>,
    pub cells: Vec<ParsedInline>,
}

impl Table {
    fn push(&mut self, cell: ParsedInline) {
        let index = self.cells.len() % self.columns.len();
        let width = cell
            .text
            .lines()
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap_or(0);
        self.columns[index].width = self.columns[index].width.max(width);
        self.cells.push(cell);
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Kind {
    Paragraph(ParsedInline),
    Heading(u8, ParsedInline),
    Image(SharedString),
    Code {
        language: SharedString,
        body: SharedString,
        diagram: bool,
    },
    Rule,
    Table(Table),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
}

#[derive(Debug, PartialEq)]
pub(super) struct Block {
    pub kind: Kind,
    pub quote: u8,
    pub depth: u8,
    pub marker: Option<Marker>,
}

impl Block {
    pub fn inline(&self) -> Option<&ParsedInline> {
        match &self.kind {
            Kind::Paragraph(text) | Kind::Heading(_, text) => Some(text),
            _ => None,
        }
    }

    fn bytes(&self) -> usize {
        match &self.kind {
            Kind::Paragraph(text) | Kind::Heading(_, text) => text.bytes(),
            Kind::Image(alt) => alt.len() + 64,
            Kind::Code { language, body, .. } => body.len() + language.len() + 128,
            Kind::Rule => 0,
            Kind::Table(table) => {
                allocation(&table.columns)
                    + allocation(&table.cells)
                    + table.cells.iter().map(ParsedInline::bytes).sum::<usize>()
            }
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct ParsedMarkdown(pub Vec<Block>);

impl ParsedMarkdown {
    pub fn bytes(&self) -> usize {
        mem::size_of::<Self>()
            + 64
            + allocation(&self.0)
            + self.0.iter().map(Block::bytes).sum::<usize>()
    }
}

#[derive(Default)]
struct Inline {
    text: String,
    spans: Vec<(Range<usize>, InlineStyle)>,
    links: Vec<(Range<usize>, SharedString)>,
}

impl Inline {
    // GPUI shapes in byte order. Combine simultaneous formatting into a single
    // run, including links with emphasis or code inside their label.
    fn append(&mut self, text: &str, style: InlineStyle) {
        let start = self.text.len();
        self.text.push_str(text);
        if style == InlineStyle::default() || text.is_empty() {
            return;
        }
        if let Some((range, previous)) = self.spans.last_mut()
            && range.end == start
            && *previous == style
        {
            range.end = self.text.len();
        } else {
            self.spans.push((start..self.text.len(), style));
        }
    }

    fn take(&mut self) -> ParsedInline {
        let Self { text, spans, links } = mem::take(self);
        ParsedInline {
            text: text.into(),
            spans,
            links,
        }
    }
}

struct List {
    next: Option<u64>,
    // Loose items can contain multiple paragraphs, tables and code. Emit the
    // marker only on the first block, but keep the gutter on continuations.
    pending: Option<Marker>,
}

#[derive(Default)]
struct Document {
    parsed: ParsedMarkdown,
    lists: Vec<List>,
    quote: usize,
    heading: Option<u8>,
    line: Inline,
}

impl Document {
    fn push(&mut self, kind: Kind) {
        self.parsed.0.push(Block {
            kind,
            quote: self.quote.min(3) as u8,
            depth: self.lists.len().min(5) as u8,
            marker: self.lists.last_mut().and_then(|list| list.pending.take()),
        });
    }

    fn flush(&mut self) {
        let heading = self.heading.take();
        if !self.line.text.is_empty() {
            let line = self.line.take();
            self.push(match heading {
                Some(level) => Kind::Heading(level, line),
                None => Kind::Paragraph(line),
            });
        }
    }
}

// Links are inert until tapped. Local paths, app actions, custom schemes and
// credentials must not be handed to the platform by untrusted chat text.
fn web_url(dest: &str) -> Option<SharedString> {
    // DNS and catalog suggestions never reach the OS. The paired native
    // surface must review the target. There are no enrollment or payment links.
    if crate::app::private_firefox::review_target(dest).is_some() {
        return Some(SharedString::from(dest.to_owned()));
    }
    if dest.len() > 8192 || dest.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(dest).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| SharedString::from(String::from(url)))
}

// Alt text is a caption, not an instruction to load a URL. Nested emphasis,
// links and images contribute only their human-readable labels.
fn image_alt<'a>(events: &mut impl Iterator<Item = Event<'a>>, title: &str) -> String {
    let mut depth = 1;
    let mut alt = String::new();
    for event in events {
        match event {
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Event::Text(text) | Event::Code(text) => alt.push_str(&text),
            Event::HardBreak | Event::SoftBreak => alt.push(' '),
            _ => {}
        }
    }
    let text = if alt.trim().is_empty() { title } else { &alt };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn parse_markdown(src: &str) -> ParsedMarkdown {
    let options =
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let mut events = Parser::new_ext(src, options).into_offset_iter().peekable();
    // A few KB of sparse pipe rows can expand into hundreds of thousands
    // of implicit cells. Budget the actual number of GPUI cells per message.
    let mut remaining_cells: usize = 2048;
    let mut doc = Document::default();
    let mut table = None;
    let mut style = InlineStyle::default();
    let mut styles = Vec::new();
    let mut link = None;
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                doc.flush();
                doc.heading = Some(level as u8);
            }
            Event::Start(Tag::BlockQuote(_)) => {
                doc.flush();
                doc.quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                doc.flush();
                doc.quote -= 1;
            }
            Event::Start(Tag::List(next)) => {
                doc.flush();
                doc.lists.push(List {
                    next,
                    pending: None,
                });
            }
            Event::End(TagEnd::List(_)) => {
                doc.flush();
                doc.lists.pop();
            }
            Event::Start(Tag::Item) => {
                if let Some(list) = doc.lists.last_mut() {
                    list.pending = Some(match &mut list.next {
                        Some(number) => {
                            let n = *number;
                            *number += 1;
                            Marker::Number(n)
                        }
                        None => Marker::Bullet,
                    });
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(list) = doc.lists.last_mut() {
                    list.pending = Some(Marker::Task(checked));
                }
            }
            Event::End(TagEnd::Item) => {
                doc.flush();
                // Keep an empty item distinct, including while its text streams in.
                if doc.lists.last().is_some_and(|list| list.pending.is_some()) {
                    doc.push(Kind::Paragraph(Inline::default().take()));
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => doc.flush(),
            Event::Rule => {
                doc.flush();
                doc.push(Kind::Rule);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                doc.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                let mut body = String::new();
                let mut text_end = range.start;
                for (event, span) in events.by_ref() {
                    match event {
                        Event::End(TagEnd::CodeBlock) => break,
                        Event::Text(text) => {
                            text_end = span.end;
                            body.push_str(&text);
                        }
                        _ => {}
                    }
                }
                // CommonMark also emits an End event at EOF. Only a closing
                // fence has marker bytes *outside* the last literal text span.
                // Let the parser decide marker length, indentation and nesting.
                let diagram = language.eq_ignore_ascii_case("mermaid")
                    && !body.is_empty()
                    && body.len() <= form_mermaid::MAX_INPUT
                    && body.is_ascii()
                    && src[text_end..range.end].trim_end().ends_with(['`', '~']);
                if body.ends_with('\n') {
                    body.pop();
                }
                doc.push(Kind::Code {
                    language: language.into(),
                    body: body.into(),
                    diagram,
                });
            }
            Event::Start(Tag::Table(alignments)) => {
                doc.flush();
                let source = &src[range];
                let rows = source.lines().count().saturating_sub(1); // exclude delimiter
                let cells = alignments.len().saturating_mul(rows);
                if cells > remaining_cells || alignments.len() > 64 || alignments.is_empty() {
                    // Keep all original data reachable without building a huge widget tree.
                    events
                        .by_ref()
                        .find(|(event, _)| matches!(event, Event::End(TagEnd::Table)));
                    doc.push(Kind::Code {
                        language: "".into(),
                        body: source.trim_end_matches(['\r', '\n']).to_owned().into(),
                        diagram: false,
                    });
                    continue;
                }
                remaining_cells -= cells;
                let columns = alignments
                    .into_iter()
                    .map(|align| Column { align, width: 0 })
                    .collect();
                table = Some(Table {
                    columns,
                    cells: Vec::new(),
                });
            }
            Event::End(TagEnd::TableCell) => {
                if let Some(table) = &mut table {
                    table.push(doc.line.take());
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(table) = table.take() {
                    doc.push(Kind::Table(table));
                }
            }
            Event::Start(Tag::Image { title, .. }) => {
                let alt = image_alt(&mut events.by_ref().map(|(e, _)| e), &title);
                if table.is_none()
                    && doc.heading.is_none()
                    && doc.line.text.is_empty()
                    && styles.is_empty()
                    && matches!(
                        events.peek().map(|(event, _)| event),
                        Some(
                            Event::End(_)
                                | Event::SoftBreak
                                | Event::HardBreak
                                | Event::Start(Tag::Image { .. })
                        )
                    )
                {
                    doc.push(Kind::Image(alt.into()));
                } else {
                    doc.line.append(&alt, style);
                }
            }
            Event::Start(
                tag @ (Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. }),
            ) => {
                styles.push(style);
                match tag {
                    Tag::Emphasis => style.italic = true,
                    Tag::Strong => style.bold = true,
                    Tag::Strikethrough => style.strike = true,
                    Tag::Link { dest_url, .. } => {
                        link = web_url(&dest_url).map(|url| (doc.line.text.len(), url));
                        style.link = link.is_some();
                        // Relative links often label a file in a reply. They have
                        // no phone target, so distinguish them without an underline.
                        style.bold |= link.is_none();
                    }
                    _ => unreachable!(),
                }
            }
            Event::End(
                tag @ (TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link),
            ) => {
                if tag == TagEnd::Link
                    && let Some((start, url)) = link.take()
                {
                    if doc.line.text[start..].trim().is_empty()
                        && let Ok(parsed) = url::Url::parse(&url)
                    {
                        doc.line.append(parsed.host_str().unwrap_or("Link"), style);
                    }
                    doc.line.links.push((start..doc.line.text.len(), url));
                }
                style = styles.pop().unwrap_or_default();
            }
            Event::Code(text) => doc.line.append(
                &text,
                InlineStyle {
                    code: true,
                    ..style
                },
            ),
            Event::SoftBreak if !doc.line.text.is_empty() => doc.line.append(" ", style),
            Event::HardBreak if !doc.line.text.is_empty() => doc.line.append("\n", style),
            Event::InlineHtml(tag)
                if ["<br>", "<br/>", "<br />"]
                    .iter()
                    .any(|br| tag.eq_ignore_ascii_case(br)) =>
            {
                doc.line.append("\n", style)
            }
            Event::Text(text) | Event::InlineHtml(text) | Event::Html(text) => {
                doc.line.append(&text, style)
            }
            Event::End(TagEnd::HtmlBlock) => {
                if doc.line.text.ends_with('\n') {
                    doc.line.text.pop();
                }
                doc.flush();
            }
            _ => {}
        }
    }
    doc.flush();
    doc.parsed
}

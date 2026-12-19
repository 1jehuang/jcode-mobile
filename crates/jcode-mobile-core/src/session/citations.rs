//! Native citations without provider annotations have no link we can display.
//! Keep the wire text intact for deltas, replacements and history reconciliation.

use std::borrow::Cow;

const OPEN: char = '\u{e200}';
const HEADER: &str = "\u{e200}cite\u{e202}";
const SEPARATOR: char = '\u{e202}';
const CLOSE: char = '\u{e201}';
const MAX_MARKER_BYTES: usize = 1024;

/// Accept only one or more turn<digits><kind><digits> IDs. A live prefix can
/// stop after any scalar, but never swallow malformed text or scan for a distant
/// closer. The size limit itself is not a stream boundary.
fn marker_len(src: &str, streaming: bool) -> Option<usize> {
    // Laptop polls can snapshot a partial reply without a streaming flag. Only
    // a live stream can hide an ambiguous prefix shorter than the full header.
    let tail = (src.len() < MAX_MARKER_BYTES && (streaming || src.starts_with(HEADER)))
        .then_some(src.len());
    let candidate = &src[..src.floor_char_boundary(MAX_MARKER_BYTES)];
    let Some(mut rest) = candidate.strip_prefix(HEADER) else {
        return tail.filter(|_| HEADER.starts_with(candidate));
    };
    loop {
        let Some(id) = rest.strip_prefix("turn") else {
            return tail.filter(|_| "turn".starts_with(rest));
        };
        rest = id;
        for accepts in [
            u8::is_ascii_digit,
            u8::is_ascii_alphabetic,
            u8::is_ascii_digit,
        ] {
            let n = rest.bytes().take_while(accepts).count();
            if n == 0 {
                return tail.filter(|_| rest.is_empty());
            }
            rest = &rest[n..];
        }
        if let Some(after) = rest.strip_prefix(CLOSE) {
            return Some(candidate.len() - after.len());
        }
        if rest.is_empty() {
            return tail;
        }
        rest = rest.strip_prefix(SEPARATOR)?;
    }
}

/// Markdown source for display and passage selection, not a protocol transform.
/// Ordinary replies borrow their source without building a Markdown scanner.
pub fn assistant_display_text(src: &str, streaming: bool) -> Cow<'_, str> {
    if !src.contains(OPEN) {
        return Cow::Borrowed(src);
    }

    let mut out = String::new();
    let mut keep = 0;
    let mut line_end = 0;
    let mut fence = None;
    let mut inline = 0;
    for line in src.split_inclusive('\n') {
        line_end += line.len();
        let trimmed = line.trim_start();
        if let Some(delimiter) = fence {
            if trimmed.starts_with(delimiter) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let ch = trimmed.as_bytes()[0];
            let width = trimmed.bytes().take_while(|b| *b == ch).count();
            fence = Some(&trimmed[..width]);
            inline = 0;
            continue;
        }
        if trimmed.is_empty() || line.starts_with("    ") || line.starts_with('\t') {
            inline = 0;
            continue;
        }

        let mut rest = line;
        while let Some(pos) = rest.find(['`', OPEN]) {
            let token = &rest[pos..];
            if token.starts_with('`') {
                let width = token.bytes().take_while(|b| *b == b'`').count();
                if inline == 0 {
                    let escapes = rest[..pos]
                        .bytes()
                        .rev()
                        .take_while(|b| *b == b'\\')
                        .count();
                    inline = width - escapes % 2;
                } else if inline == width {
                    inline = 0;
                }
                rest = &token[width..];
                continue;
            }
            rest = &token[OPEN.len_utf8()..];
            if inline == 0
                && let Some(len) = marker_len(token, streaming)
            {
                let start = line_end - token.len();
                out.push_str(&src[keep..start]);
                keep = start + len;
                rest = &token[len..];
                // Keep the separator in "word <cite>word". Only remove a stray
                // space at a line end, before punctuation, or next to another.
                if out.ends_with(' ')
                    && !out.ends_with("  ")
                    && (rest.is_empty()
                        || rest.starts_with([
                            ' ', '\t', '\r', '\n', '.', ',', '!', '?', ':', ';', ')', ']',
                        ]))
                {
                    out.pop();
                }
            }
        }
    }
    if keep == 0 {
        return Cow::Borrowed(src);
    }
    out.push_str(&src[keep..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: &str = "\u{e200}cite\u{e202}turn0view0\u{e201}";
    const MULTI: &str = "\u{e200}cite\u{e202}turn10search12\u{e202}turn9view3\u{e201}";

    #[test]
    fn live_prefixes_hide_only_plausible_tails() {
        for marker in [VIEW, MULTI] {
            for end in (1..marker.len()).filter(|end| marker.is_char_boundary(*end)) {
                let live = format!("🍵 Résumé. {}", &marker[..end]);
                assert_eq!(
                    assistant_display_text(&live, true),
                    "🍵 Résumé.",
                    "{live:?}"
                );
                let snapshot = if end >= HEADER.len() {
                    "🍵 Résumé."
                } else {
                    &live
                };
                assert_eq!(assistant_display_text(&live, false), snapshot);
                let unrelated = format!("{live} not a citation");
                assert_eq!(assistant_display_text(&unrelated, true), unrelated);
            }
            let full = format!("🍵 Résumé. {marker}");
            for streaming in [false, true] {
                assert_eq!(assistant_display_text(&full, streaming), "🍵 Résumé.");
            }
        }
        // A lone private-use character is not evidence of a citation in history.
        assert_eq!(
            assistant_display_text("icon \u{e200}", false),
            "icon \u{e200}"
        );
    }

    #[test]
    fn spacing_punctuation_and_resolved_markdown_survive() {
        for (source, expected) in [
            (format!("A {VIEW}B"), "A B"),
            (format!("A {VIEW} {MULTI} B"), "A B"),
            (format!("A {VIEW}{MULTI}."), "A."),
            (format!("A {VIEW}\r\nB {MULTI}\nC"), "A\r\nB\nC"),
            (format!("字{VIEW}字"), "字字"),
            (
                format!("[Docs](https://example.test) {MULTI} ✅"),
                "[Docs](https://example.test) ✅",
            ),
        ] {
            assert_eq!(assistant_display_text(&source, false), expected);
        }
    }

    #[test]
    fn literal_examples_keep_their_exact_source() {
        for code in [
            format!("`{VIEW}`"),
            format!("``one ` {VIEW}\nline``"),
            format!("```text\n{VIEW}\n```"),
            format!("````\n```\n{VIEW}\n````"),
            format!("~~~\n{VIEW}\n~~~"),
            format!("    {VIEW}"),
        ] {
            let src = format!("{code}\nAfter {VIEW}");
            assert_eq!(assistant_display_text(&src, true), format!("{code}\nAfter"));
        }
        assert_eq!(
            assistant_display_text(&format!("\\` example {VIEW}"), false),
            "\\` example"
        );
    }

    #[test]
    fn lookalikes_and_oversized_candidates_are_not_deleted() {
        for source in [
            "plain turn0view0, [1](https://example.test), 🧑🏾‍💻".to_owned(),
            "\u{e200}entity\u{e202}turn0view0\u{e201}".to_owned(),
            format!("{HEADER}{CLOSE}"),
            format!("{HEADER}note{CLOSE}"),
            format!("{HEADER}turn0view{CLOSE}"),
            format!("{HEADER}turn0view0{SEPARATOR}{CLOSE}"),
            format!("{HEADER}turn0view0\ntext{CLOSE}"),
            format!("{HEADER}turn{}view1{CLOSE}", "0".repeat(MAX_MARKER_BYTES)),
            format!(
                "{HEADER}turn{}🍵",
                "0".repeat(MAX_MARKER_BYTES - HEADER.len() - 5)
            ),
        ] {
            assert!(
                matches!(assistant_display_text(&source, true), Cow::Borrowed(s) if s == source)
            );
            let mixed = format!("{source} and a real marker {VIEW}");
            assert_eq!(
                assistant_display_text(&mixed, true),
                format!("{source} and a real marker")
            );
        }
    }

    #[test]
    fn local_turn_alert_is_projected_without_mutating_the_reply_or_prompt() {
        use crate::session::{ApiEvent, LocalIntent, SessionState};
        let mut state = SessionState::default();
        state.apply_intent(LocalIntent::UserSentMessage(VIEW.into()));
        let reply = format!("**Result** 🍵 {VIEW}");
        state.apply_event(ApiEvent::TextDelta {
            session_id: "test".into(),
            message_id: None,
            text: reply.clone(),
        });
        state.apply_event(ApiEvent::TurnDone {
            session_id: "test".into(),
            pending_soft_interrupts: None,
        });
        assert_eq!(state.alerts[0].body, "Result 🍵");
        assert_eq!(state.alerts[0].turn.as_ref().unwrap().prompt, VIEW);
        assert_eq!(state.transcript.last().unwrap().text, reply);
    }
}

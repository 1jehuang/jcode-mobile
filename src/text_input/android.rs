use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Resolve an explicit empty replacement from GPUI Android. The editor's
/// selection and composing range are bytes, but GPUI's request is UTF-16.
pub(super) fn deletion_range(
    text: &str,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    requested_utf16: Range<usize>,
) -> Range<usize> {
    let start = requested_utf16.start.min(requested_utf16.end);
    let end = requested_utf16.start.max(requested_utf16.end);
    let utf16 = |bytes: &Range<usize>| {
        let start = text.get(..bytes.start)?.encode_utf16().count();
        Some(start..start + text.get(bytes.clone())?.encode_utf16().count())
    };

    // DeleteSurrounding extends both ends of the selection. Check containment
    // before rounding a possible half-surrogate to a byte boundary.
    if start == end || !utf16(&selection).is_some_and(|s| start <= s.start && s.end <= end) {
        return super::from_utf16(text, &requested_utf16);
    }
    // Commit("") explicitly replaces the composing span, even if it contains
    // a smaller selection or only part of a grapheme.
    if let Some(marked) = marked
        && utf16(&marked) == Some(start..end)
    {
        return marked;
    }
    if !selection.is_empty() {
        return selection;
    }

    // At a caret, round the two ends outwards to whole graphemes. A single
    // UTF-16 unit can be just the low surrogate of the preceding emoji.
    let mut bytes = 0..0;
    let mut units = 0;
    for grapheme in text.graphemes(true) {
        units += grapheme.encode_utf16().count();
        bytes.end += grapheme.len();
        if units <= start {
            bytes.start = bytes.end;
        }
        if units >= end {
            break;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::deletion_range;

    #[test]
    fn surrounding_delete_keeps_both_neighbors_of_the_highlight() {
        for (left, word, right) in [("one ", "two", " three"), ("🚀", "café", "🦀")] {
            let text = format!("{left}{word}{right}");
            let selection = left.len()..left.len() + word.len();
            let start = left.encode_utf16().count();
            let end = start + word.encode_utf16().count();
            for (before, after) in [(1, 0), (0, 1), (1, 1), (0, 0), (usize::MAX, usize::MAX)] {
                let request = start.saturating_sub(before)..end.saturating_add(after);
                assert_eq!(
                    deletion_range(&text, selection.clone(), None, request),
                    selection
                );
            }
        }
    }

    #[test]
    fn backspace_and_forward_delete_cannot_split_a_grapheme() {
        for cluster in ["🚀", "👩🏽‍💻", "🇨🇦", "e\u{301}", "\r\n"] {
            let text = format!("🦀{cluster}!");
            let left = "🦀".len();
            let right = left + cluster.len();
            let units = cluster.encode_utf16().count();
            let end = 2 + units; // The prefix takes two UTF-16 units.
            for n in 1..=units {
                assert_eq!(
                    deletion_range(&text, left..left, None, 2..2 + n),
                    left..right
                );
                assert_eq!(
                    deletion_range(&text, right..right, None, end - n..end),
                    left..right
                );
            }
        }
    }

    #[test]
    fn multi_unit_request_rounds_both_sides_of_the_caret_outwards() {
        let text = "x🇨🇦Ae\u{301}z";
        let caret = "x🇨🇦A".len(); // UTF-16: 6
        let bytes = deletion_range(text, caret..caret, None, 4..7);
        assert_eq!(&text[bytes], "🇨🇦Ae\u{301}");
    }

    #[test]
    fn empty_commit_uses_the_exact_marked_span() {
        let text = "🦀nihao!";
        assert_eq!(deletion_range(text, 5..7, Some(4..9), 2..7), 4..9);
        assert_eq!(deletion_range(text, 5..7, Some(4..9), 2..5), 5..7);
        // A combining mark composed after an existing base belongs to the IME.
        assert_eq!(deletion_range("e\u{301}!", 3..3, Some(1..3), 1..2), 1..3);
    }

    #[test]
    fn explicit_edits_not_covering_the_selection_stay_explicit() {
        let text = "e\u{301}word!";
        assert_eq!(deletion_range(text, 3..7, None, 1..2), 1..3);
        assert_eq!(deletion_range(text, 3..7, None, 0..3), 0..4);
        assert_eq!(deletion_range(text, 3..7, None, 3..4), 4..5);
    }

    #[test]
    fn empty_reversed_and_oversized_requests_stay_in_bounds() {
        assert_eq!(deletion_range("", 0..0, None, 0..usize::MAX), 0..0);
        assert_eq!(deletion_range("🚀a", 0..0, None, 0..0), 0..0);
        assert_eq!(deletion_range("a🚀", 5..5, None, 3..usize::MAX), 5..5);
        assert_eq!(deletion_range("a🚀", 5..5, None, 2..2), 5..5);
        let end = usize::MAX;
        assert_eq!(deletion_range("a🚀", 5..5, None, end..2), 1..5);
    }
}

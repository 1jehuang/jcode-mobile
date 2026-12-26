//! Shared bounds and character checks for single-line phone labels.

pub(crate) fn hidden_char(c: char) -> bool {
    // Include Unicode format controls (not covered by char::is_control),
    // directional overrides, and the Unicode line and paragraph separators.
    c.is_control()
        || (c != ' ' && c.is_whitespace())
        || matches!(c,
            '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}')
}

pub const HEADLINE_CHARS: usize = 200;

/// Collapse Unicode whitespace while retaining at most 200 scalar values and
/// an ellipsis. Stop at the first additional non-whitespace character, without
/// allocating a flattened copy of the entire input.
pub fn clean_tool_headline(chars: impl Iterator<Item = char>) -> String {
    let mut out = String::with_capacity(HEADLINE_CHARS + 3);
    let mut count = 0;
    let mut pending_space = false;
    for c in chars {
        if c.is_whitespace() {
            pending_space = count != 0;
            continue;
        }
        if pending_space {
            if count == HEADLINE_CHARS {
                out.push('…');
                return out;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if count == HEADLINE_CHARS {
            out.push('…');
            return out;
        }
        out.push(c);
        count += 1;
    }
    out
}

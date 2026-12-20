//! A plugin's texts as Coxswain shows them, whichever block they came in: its own error message
//! cut and made plain, and what may not reach a screen replaced. What a plugin returns is
//! checked against the contract in `check`.

use super::limits::MAX_ERROR;

/// At most this many broken rules are named; the rest are counted only by the first being there.
pub const MAX_PROBLEMS: usize = 20;

/// A plugin's own error message, cut to `MAX_ERROR` with its control and disguising characters
/// replaced, so it shows as one plain line.
pub fn plain_error(m: &str) -> String {
    let mut out = String::new();
    for c in m.chars() {
        let c = if super::manifest::disguising(c) {
            '\u{FFFD}'
        } else {
            c
        };
        if out.len() + c.len_utf8() > MAX_ERROR {
            break;
        }
        out.push(c);
    }
    out
}

/// What a plugin's text may not carry onto a screen: C0 and C1 controls (but for line breaks
/// and tabs where they are kept), and the direction overrides and isolates that reorder what is
/// around them. Joiners, variation selectors, soft hyphens and the direction marks Persian and
/// Hebrew need stay.
pub fn unsafe_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A plugin's text as it is shown: its line breaks (CRLF made LF) and tabs kept, `unsafe_char`s
/// replaced.
pub fn shown(s: &str) -> String {
    s.replace("\r\n", "\n").chars().map(|c| if c != '\n' && c != '\t' && unsafe_char(c) { '\u{FFFD}' } else { c }).collect()
}

/// A cell, a label, a field, a title: one line, shown, its line breaks and tabs replaced too.
pub fn line(s: &str) -> String {
    s.chars().map(|c| if unsafe_char(c) { '\u{FFFD}' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_keeps_what_scripts_need_and_replaces_what_reorders() {
        // Persian with a zero-width non-joiner, Hebrew with a right-to-left mark, an emoji with
        // its variation selector: kept. Controls and overrides: replaced. CRLF: LF.
        let fa = "می\u{200C}خواهم";
        let he = "שלום\u{200F} 12";
        assert_eq!(shown(fa), fa);
        assert_eq!(shown(he), he);
        assert_eq!(shown("\u{2764}\u{FE0F}"), "\u{2764}\u{FE0F}");
        assert_eq!(shown("a\r\nb\u{202E}c\u{2066}d\u{1b}e\u{85}f"), "a\nb\u{FFFD}c\u{FFFD}d\u{FFFD}e\u{FFFD}f");
        assert_eq!(line("a\nb\tc"), "a\u{FFFD}b\u{FFFD}c");
    }

    #[test]
    fn an_error_message_shows_as_one_plain_short_line() {
        let m = plain_error(&format!("bad\nline\u{202E}{}", "é".repeat(MAX_ERROR)));
        assert!(
            m.len() <= MAX_ERROR && m.starts_with("bad\u{FFFD}line\u{FFFD}"),
            "{m:?}"
        );
        assert!(!m.chars().any(|c| c.is_control()));
    }
}

//! Lexical rules shared by components that scan ClickHouse SQL text.
//!
//! ClickHouse accepts SQL-style `--` and `#` line comments, `/* ... */` block comments,
//! single-quoted strings with backslash and doubled-quote escapes, and backtick- or
//! double-quoted identifiers. Keeping these rules in one place makes the read-only guard, the
//! SQL console statement splitter and the Copilot validator agree on where a comment, string or
//! quoted identifier ends.
//!
//! The scanner is deliberately conservative: nested block comments and unterminated regions are
//! reported so callers can reject input instead of guessing how the server will parse it.

/// Kind of a non-code region in ClickHouse SQL text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickHouseSpanKind {
    /// A line or block comment.
    Comment,
    /// A single-quoted string literal.
    String,
    /// A backtick- or double-quoted identifier.
    QuotedIdent,
}

/// A comment, string or quoted identifier found by [`scan_clickhouse_span`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClickHouseSpan {
    /// What the region is.
    pub kind: ClickHouseSpanKind,
    /// Byte offset just past the region.
    pub end: usize,
    /// Whether the closing delimiter was found.
    pub closed: bool,
    /// Whether the region contains syntax whose meaning is uncertain.
    ///
    /// Currently set for nested block comment openers, which different ClickHouse versions may
    /// parse differently.
    pub ambiguous: bool,
}

/// Returns the comment, string or quoted identifier starting at byte `start`, or `None` when that
/// byte is ordinary code.
pub fn scan_clickhouse_span(bytes: &[u8], start: usize) -> Option<ClickHouseSpan> {
    match *bytes.get(start)? {
        b'#' => Some(line_comment(bytes, start + 1)),
        b'-' if bytes.get(start + 1) == Some(&b'-') => Some(line_comment(bytes, start + 2)),
        b'/' if bytes.get(start + 1) == Some(&b'*') => Some(block_comment(bytes, start)),
        b'\'' => Some(quoted(
            bytes,
            start,
            b'\'',
            ClickHouseSpanKind::String,
            true,
        )),
        b'"' => Some(quoted(
            bytes,
            start,
            b'"',
            ClickHouseSpanKind::QuotedIdent,
            true,
        )),
        b'`' => Some(quoted(
            bytes,
            start,
            b'`',
            ClickHouseSpanKind::QuotedIdent,
            false,
        )),
        b'$' => dollar_quoted(bytes, start),
        _ => None,
    }
}

/// Scans a ClickHouse dollar-quoted string such as `$$...$$` or `$tag$...$tag$`.
///
/// A lone `$` (for example in `$1`) is not a dollar quote, so callers keep scanning it as code.
fn dollar_quoted(bytes: &[u8], start: usize) -> Option<ClickHouseSpan> {
    let delimiter_len = dollar_quote_delimiter_len(bytes, start)?;
    let delimiter = &bytes[start..start + delimiter_len];
    let mut index = start + delimiter_len;
    while index + delimiter_len <= bytes.len() {
        if &bytes[index..index + delimiter_len] == delimiter {
            return Some(ClickHouseSpan {
                kind: ClickHouseSpanKind::String,
                end: index + delimiter_len,
                closed: true,
                ambiguous: false,
            });
        }
        index += 1;
    }
    Some(ClickHouseSpan {
        kind: ClickHouseSpanKind::String,
        end: bytes.len(),
        closed: false,
        ambiguous: false,
    })
}

fn dollar_quote_delimiter_len(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    match bytes.get(start + 1) {
        Some(b'$') => Some(2),
        // ClickHouse accepts digit-starting tags such as `$1$` and `$123$`.
        Some(&next) if next.is_ascii_alphanumeric() || next == b'_' => {
            let mut index = start + 2;
            while let Some(&current) = bytes.get(index) {
                if current.is_ascii_alphanumeric() || current == b'_' {
                    index += 1;
                } else {
                    break;
                }
            }
            (bytes.get(index) == Some(&b'$')).then_some(index - start + 1)
        }
        _ => None,
    }
}

/// Returns whether `bytes[start..end]` contains only whitespace and comments.
pub fn is_clickhouse_blank(bytes: &[u8]) -> bool {
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        match scan_clickhouse_span(bytes, index) {
            Some(span) if span.kind == ClickHouseSpanKind::Comment => {
                if !span.closed || span.ambiguous {
                    return false;
                }
                index = span.end;
            }
            _ => return false,
        }
    }
    true
}

fn line_comment(bytes: &[u8], body: usize) -> ClickHouseSpan {
    // Stop at a line feed or carriage return, whichever comes first.
    let end = bytes[body..]
        .iter()
        .position(|byte| matches!(byte, b'\n' | b'\r'))
        .map_or(bytes.len(), |offset| body + offset);
    ClickHouseSpan {
        kind: ClickHouseSpanKind::Comment,
        end,
        closed: true,
        ambiguous: false,
    }
}

fn block_comment(bytes: &[u8], start: usize) -> ClickHouseSpan {
    let mut index = start + 2;
    let mut ambiguous = false;
    while index + 1 < bytes.len() {
        if bytes[index] == b'/' && bytes[index + 1] == b'*' {
            ambiguous = true;
            index += 2;
            continue;
        }
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return ClickHouseSpan {
                kind: ClickHouseSpanKind::Comment,
                end: index + 2,
                closed: true,
                ambiguous,
            };
        }
        index += 1;
    }
    ClickHouseSpan {
        kind: ClickHouseSpanKind::Comment,
        end: bytes.len(),
        closed: false,
        ambiguous,
    }
}

fn quoted(
    bytes: &[u8],
    start: usize,
    quote: u8,
    kind: ClickHouseSpanKind,
    backslash_escapes: bool,
) -> ClickHouseSpan {
    let mut index = start + 1;
    while let Some(&byte) = bytes.get(index) {
        if backslash_escapes && byte == b'\\' {
            // Skip the escaped byte (or the backslash at end of input).
            index = (index + 2).min(bytes.len());
            continue;
        }
        if byte == quote {
            if bytes.get(index + 1) == Some(&quote) {
                // Doubled delimiter is an escaped quote.
                index += 2;
                continue;
            }
            return ClickHouseSpan {
                kind,
                end: index + 1,
                closed: true,
                ambiguous: false,
            };
        }
        index += 1;
    }
    ClickHouseSpan {
        kind,
        end: bytes.len(),
        closed: false,
        ambiguous: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(sql: &str, start: usize) -> ClickHouseSpan {
        scan_clickhouse_span(sql.as_bytes(), start).expect("span")
    }

    #[test]
    fn scans_comments_and_quotes() {
        assert_eq!(
            span("-- comment\nSELECT", 0),
            ClickHouseSpan {
                kind: ClickHouseSpanKind::Comment,
                end: 10,
                closed: true,
                ambiguous: false,
            }
        );
        assert_eq!(
            span("# comment\rSELECT", 0).end,
            9,
            "hash comments stop at CR"
        );
        assert_eq!(
            span("/* a */ SELECT", 0),
            ClickHouseSpan {
                kind: ClickHouseSpanKind::Comment,
                end: 7,
                closed: true,
                ambiguous: false,
            }
        );
        assert_eq!(span("'it\\'s // ok'", 0).end, 13);
        assert_eq!(span("'it''s'", 0).end, 7);
        assert_eq!(span("`a``b`", 0).end, 6);
        assert_eq!(span("\"a\\\"b\"", 0).end, 6);
        assert_eq!(span("$$hidden$$", 0).end, 10);
        assert_eq!(span("$tag$hidden$tag$", 0).end, 16);
        assert_eq!(span("$$'$$", 0).end, 5);
        assert_eq!(span("$1$hidden$1$", 0).end, 12);
        assert_eq!(span("$1a$hidden$1a$", 0).end, 14);
    }

    #[test]
    fn flags_ambiguous_or_unterminated_regions() {
        let nested = span("/* outer /* inner */ SELECT", 0);
        assert!(nested.closed);
        assert!(nested.ambiguous);

        let unterminated = span("/* never closes", 0);
        assert!(!unterminated.closed);
        assert!(!unterminated.ambiguous);

        let string = span("'never closes", 0);
        assert!(!string.closed);

        let dollar = span("$tag$never closes", 0);
        assert_eq!(dollar.kind, ClickHouseSpanKind::String);
        assert!(!dollar.closed);
        assert!(scan_clickhouse_span(b"$1", 0).is_none());
        assert!(scan_clickhouse_span(b"$", 0).is_none());
        assert!(!span("$1$never closes", 0).closed);
    }

    #[test]
    fn recognizes_blank_input() {
        assert!(is_clickhouse_blank(b"  -- x\n /* y */ \n"));
        assert!(!is_clickhouse_blank(b"SELECT 1"));
        assert!(!is_clickhouse_blank(b"/* unterminated"));
    }
}

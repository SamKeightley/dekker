#![forbid(unsafe_code)]

//! Shared raw-source byte scanners for string/char literals, single-line
//! comments (`//`, `///`, `//!`), and nested block comments (`/* ... */`).
//!
//! Used by both [`crate::doc`] and [`crate::fmt`] so comment and escape
//! handling stay strictly identical across documentation extraction and
//! canonical source formatting.

/// Classification of a `//...` single-line comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineCommentKind {
    /// Inner module documentation comment (`//!`).
    ModuleDoc,
    /// Outer item documentation comment (`///`, excluding `////` banners).
    OuterDoc,
    /// Regular non-doc line comment (`//` or `////...`).
    Line,
}

/// Returns `true` when `bytes[pos..]` starts with the two-byte sequence `[a, b]`.
#[inline]
pub(crate) fn starts_with_pair(bytes: &[u8], pos: usize, a: u8, b: u8) -> bool {
    pos + 1 < bytes.len() && bytes[pos] == a && bytes[pos + 1] == b
}

/// Advances past a quoted string (`"..."`) or character (`'...'`) literal
/// starting at `pos` (where `bytes[pos] == quote`), honoring `\` escape pairs.
pub(crate) fn advance_quoted_literal(bytes: &[u8], pos: usize, quote: u8) -> usize {
    let len = bytes.len();
    let mut cur = pos + 1;
    while cur < len {
        if bytes[cur] == b'\\' && cur + 1 < len {
            cur += 2;
        } else if bytes[cur] == quote {
            cur += 1;
            break;
        } else {
            cur += 1;
        }
    }
    cur
}

/// Advances from a `//` line comment at `pos` to the terminating `\n` (or EOF).
pub(crate) fn advance_line_comment(bytes: &[u8], pos: usize) -> usize {
    let len = bytes.len();
    let mut cur = pos + 2;
    while cur < len && bytes[cur] != b'\n' {
        cur += 1;
    }
    cur
}

/// Classifies a trimmed `//...` line comment and returns `(kind, body_after_prefix)`.
pub(crate) fn classify_line_comment(raw: &str) -> (LineCommentKind, &str) {
    if let Some(rest) = raw.strip_prefix("//!") {
        (LineCommentKind::ModuleDoc, rest)
    } else if raw.starts_with("///") && !raw.starts_with("////") {
        (LineCommentKind::OuterDoc, &raw[3..])
    } else {
        (LineCommentKind::Line, raw.strip_prefix("//").unwrap_or(raw))
    }
}

/// Advances past a nested `/* ... */` block comment starting at `pos`.
pub(crate) fn advance_block_comment(bytes: &[u8], pos: usize) -> usize {
    let len = bytes.len();
    let mut cur = pos + 2;
    let mut depth = 1u32;
    while cur < len && depth > 0 {
        if starts_with_pair(bytes, cur, b'/', b'*') {
            depth += 1;
            cur += 2;
        } else if starts_with_pair(bytes, cur, b'*', b'/') {
            depth -= 1;
            cur += 2;
        } else {
            cur += 1;
        }
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_literal_respects_escapes() {
        let src = br#""a\"b\\c" tail"#;
        let end = advance_quoted_literal(src, 0, b'"');
        assert_eq!(&src[..end], br#""a\"b\\c""#);
        assert_eq!(&src[end..], b" tail");
    }

    #[test]
    fn line_comment_classification_matches_doc_and_fmt_rules() {
        assert_eq!(
            classify_line_comment("//! module"),
            (LineCommentKind::ModuleDoc, " module")
        );
        assert_eq!(
            classify_line_comment("/// item"),
            (LineCommentKind::OuterDoc, " item")
        );
        assert_eq!(
            classify_line_comment("//// banner"),
            (LineCommentKind::Line, "// banner")
        );
        assert_eq!(
            classify_line_comment("// plain"),
            (LineCommentKind::Line, " plain")
        );
    }

    #[test]
    fn nested_block_comment_tracks_depth() {
        let src = b"/* outer /* inner */ still outer */ after";
        let end = advance_block_comment(src, 0);
        assert_eq!(&src[..end], b"/* outer /* inner */ still outer */");
        assert_eq!(&src[end..], b" after");
    }
}

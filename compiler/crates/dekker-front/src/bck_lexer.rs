#![forbid(unsafe_code)]

//! Strict `k=1` `LL(1)` Clean C-Brace (`.bck`) lexer (Phase U1).

use crate::diag::{DiagnosticBag, Span};

/// Token kinds for Clean C-Brace (`.bck`) syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BckTokenKind {
    Ident(String),
    IntLit(String),
    FloatLit(String),
    StrLit(String),
    Newline,

    // Keywords (Freeze 0.1 + v2.9)
    KwModule,
    KwExports,
    KwImport,
    KwConst,
    KwType,
    KwState,
    KwSchema,
    KwPick,
    KwInvariant,
    KwVariant,
    KwEffect,
    KwFn,
    KwVerify,
    KwRequire,
    KwEnsure,
    KwUsing,
    KwLet,
    KwVar,
    KwMust,
    KwElse,
    KwWhen,
    KwIf,
    KwMatch,
    KwFor,
    KwIn,
    KwInout,
    KwWhile,
    KwBreak,
    KwContinue,
    KwReturn,
    KwFail,
    KwHandle,
    KwWith,
    KwCheck,
    KwAnd,
    KwOr,
    KwNot,
    KwTrue,
    KwFalse,
    KwNone,
    KwSome,
    KwIso,
    KwMut,
    KwVal,
    KwSecret,
    KwTopology,

    // Wildcard `_`
    Underscore,

    // Delimiters & punctuation
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dot,
    DotDot,
    Colon,
    At,

    // Operators
    Bind,             // :=
    Mutate,           // <-
    PlusEq,           // +=
    MinusEq,          // -=
    StarEq,           // *=
    EqEq,             // ==
    BangEq,           // !=
    Lt,               // <
    Gt,               // >
    Le,               // <=
    Ge,               // >=
    Plus,             // +
    Minus,            // -
    Star,             // *
    Slash,            // /
    Percent,          // %
    Caret,            // ^
    Bang,             // !
    Question,         // ?
    QuestionQuestion, // ??
    PipeGt,           // |>
    QuestionGt,       // ?>
    TildeGt,          // ~>
    ThinArrow,        // ->
    FatArrow,         // =>
    Bar,              // |

    /// Error-recovery token emitted ONLY after `DK-E150` (`E_BARE_EQ`) has been recorded.
    BareEq,

    Eof,
}

pub const BCK_KEYWORDS: &[(&str, BckTokenKind)] = &[
    ("module", BckTokenKind::KwModule),
    ("exports", BckTokenKind::KwExports),
    ("import", BckTokenKind::KwImport),
    ("const", BckTokenKind::KwConst),
    ("type", BckTokenKind::KwType),
    ("state", BckTokenKind::KwState),
    ("schema", BckTokenKind::KwSchema),
    ("pick", BckTokenKind::KwPick),
    ("invariant", BckTokenKind::KwInvariant),
    ("variant", BckTokenKind::KwVariant),
    ("effect", BckTokenKind::KwEffect),
    ("fn", BckTokenKind::KwFn),
    ("verify", BckTokenKind::KwVerify),
    ("require", BckTokenKind::KwRequire),
    ("ensure", BckTokenKind::KwEnsure),
    ("using", BckTokenKind::KwUsing),
    ("let", BckTokenKind::KwLet),
    ("var", BckTokenKind::KwVar),
    ("must", BckTokenKind::KwMust),
    ("else", BckTokenKind::KwElse),
    ("when", BckTokenKind::KwWhen),
    ("if", BckTokenKind::KwIf),
    ("match", BckTokenKind::KwMatch),
    ("for", BckTokenKind::KwFor),
    ("in", BckTokenKind::KwIn),
    ("inout", BckTokenKind::KwInout),
    ("while", BckTokenKind::KwWhile),
    ("break", BckTokenKind::KwBreak),
    ("continue", BckTokenKind::KwContinue),
    ("return", BckTokenKind::KwReturn),
    ("fail", BckTokenKind::KwFail),
    ("handle", BckTokenKind::KwHandle),
    ("with", BckTokenKind::KwWith),
    ("check", BckTokenKind::KwCheck),
    ("and", BckTokenKind::KwAnd),
    ("or", BckTokenKind::KwOr),
    ("not", BckTokenKind::KwNot),
    ("true", BckTokenKind::KwTrue),
    ("false", BckTokenKind::KwFalse),
    ("none", BckTokenKind::KwNone),
    ("some", BckTokenKind::KwSome),
    ("iso", BckTokenKind::KwIso),
    ("mut", BckTokenKind::KwMut),
    ("val", BckTokenKind::KwVal),
    ("secret", BckTokenKind::KwSecret),
    ("topology", BckTokenKind::KwTopology),
];

/// A lexed `.bck` token paired with its 1-based line/col and byte-offset `Span`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BckToken {
    pub kind: BckTokenKind,
    pub span: Span,
}

/// Returns `true` when `kind` cannot terminate a `.bck` statement or declaration and
/// therefore suppresses an immediately following `Newline`.
///
/// Note: postfix `?` (`Question`) and hole `??` (`QuestionQuestion`) are intentionally
/// NOT continuation tokens because they terminate expressions and optional types at
/// end-of-line (e.g. `write_atomic(...)?` and `next : Link[TaskNode @G]?`).
pub fn is_continuation_token(kind: &BckTokenKind) -> bool {
    matches!(
        kind,
        BckTokenKind::Bind
            | BckTokenKind::BareEq
            | BckTokenKind::Mutate
            | BckTokenKind::PlusEq
            | BckTokenKind::MinusEq
            | BckTokenKind::StarEq
            | BckTokenKind::PipeGt
            | BckTokenKind::QuestionGt
            | BckTokenKind::Comma
            | BckTokenKind::Dot
            | BckTokenKind::DotDot
            | BckTokenKind::TildeGt
            | BckTokenKind::At
            | BckTokenKind::LParen
            | BckTokenKind::LBracket
            | BckTokenKind::LBrace
            | BckTokenKind::Plus
            | BckTokenKind::Minus
            | BckTokenKind::Star
            | BckTokenKind::Slash
            | BckTokenKind::Percent
            | BckTokenKind::Caret
            | BckTokenKind::EqEq
            | BckTokenKind::BangEq
            | BckTokenKind::Lt
            | BckTokenKind::Gt
            | BckTokenKind::Le
            | BckTokenKind::Ge
            | BckTokenKind::KwAnd
            | BckTokenKind::KwOr
            | BckTokenKind::KwNot
            | BckTokenKind::Colon
            | BckTokenKind::ThinArrow
            | BckTokenKind::Bang
            | BckTokenKind::Bar
            | BckTokenKind::FatArrow
    )
}

fn suppresses_preceding_newline(kind: &BckTokenKind) -> bool {
    matches!(
        kind,
        BckTokenKind::KwElse | BckTokenKind::PipeGt | BckTokenKind::QuestionGt
    )
}

fn push_token(
    tokens: &mut Vec<BckToken>,
    kind: BckTokenKind,
    span: Span,
    paren_depth: u32,
    bracket_depth: u32,
) {
    if kind == BckTokenKind::Newline {
        if paren_depth > 0 || bracket_depth > 0 || tokens.is_empty() {
            return;
        }
        if tokens.last().is_some_and(|prev| {
            prev.kind == BckTokenKind::Newline || is_continuation_token(&prev.kind)
        }) {
            return;
        }
        tokens.push(BckToken { kind, span });
    } else {
        if suppresses_preceding_newline(&kind)
            && tokens
                .last()
                .is_some_and(|t| t.kind == BckTokenKind::Newline)
        {
            tokens.pop();
        }
        tokens.push(BckToken { kind, span });
    }
}

/// Tokenizes UTF-8 Clean C-Brace (`.bck`) source into a `k=1` `LL(1)` token stream.
///
/// Fires hard lexical traps for `;` (`DK-E151` / `E_SEMICOLON`) and bare `=`
/// (`DK-E150` / `E_BARE_EQ`) while recovering cleanly without cascading syntax errors.
pub fn lex_bck(source: &str, diags: &mut DiagnosticBag) -> Vec<BckToken> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pos: usize = 0;
    let mut line: u32 = 1;
    let mut col: u32 = 1;
    let mut paren_depth: u32 = 0;
    let mut bracket_depth: u32 = 0;
    let mut tokens = Vec::new();

    // Optional shebang `#!...` on line 1
    if source.starts_with("#!") {
        while pos < len && bytes[pos] != b'\n' {
            let ch = source[pos..].chars().next().unwrap_or('\0');
            pos += ch.len_utf8();
            col += 1;
        }
    }

    while pos < len {
        let b = bytes[pos];

        // Horizontal whitespace and CR
        if b == b' ' || b == b'\t' {
            pos += 1;
            col += 1;
            continue;
        }
        if b == b'\r' {
            pos += 1;
            continue;
        }

        // Line break (significant Newline subject to suppression rules)
        if b == b'\n' {
            let span = Span::new(pos as u32, (pos + 1) as u32, line, col);
            pos += 1;
            line += 1;
            col = 1;
            push_token(
                &mut tokens,
                BckTokenKind::Newline,
                span,
                paren_depth,
                bracket_depth,
            );
            continue;
        }

        // `//` line comment
        if b == b'/' && pos + 1 < len && bytes[pos + 1] == b'/' {
            pos += 2;
            col += 2;
            while pos < len && bytes[pos] != b'\n' {
                if bytes[pos] == b'\r' {
                    pos += 1;
                } else {
                    let ch = source[pos..].chars().next().unwrap_or('\0');
                    pos += ch.len_utf8();
                    col += 1;
                }
            }
            continue;
        }

        let start = pos as u32;
        let start_line = line;
        let start_col = col;

        // Hard trap: semicolon `;` -> DK-E151 (E_SEMICOLON)
        if b == b';' {
            pos += 1;
            col += 1;
            let span = Span::new(start, pos as u32, start_line, start_col);
            diags.error(
                "DK-E151",
                "lex",
                "semicolons `;` are forbidden in Clean C-Brace (`.bck`) syntax; statements are newline-terminated",
                span,
            );
            // Recover as a statement boundary so `a; b` and `a;\n` both parse without cascades.
            push_token(
                &mut tokens,
                BckTokenKind::Newline,
                span,
                paren_depth,
                bracket_depth,
            );
            continue;
        }

        // UTF-8 string literal `"..."`
        if b == b'"' {
            pos += 1;
            col += 1;
            let mut val = String::new();
            let mut closed = false;
            while pos < len {
                let c = bytes[pos];
                if c == b'"' {
                    pos += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                if c == b'\\' {
                    pos += 1;
                    col += 1;
                    if pos >= len {
                        break;
                    }
                    let esc = source[pos..].chars().next().unwrap_or('\0');
                    pos += esc.len_utf8();
                    col += 1;
                    match esc {
                        'n' => val.push('\n'),
                        'r' => val.push('\r'),
                        't' => val.push('\t'),
                        '\\' => val.push('\\'),
                        '"' => val.push('"'),
                        '0' => val.push('\0'),
                        'x' => {
                            let hi = bytes.get(pos).and_then(|x| (*x as char).to_digit(16));
                            let lo = bytes.get(pos + 1).and_then(|x| (*x as char).to_digit(16));
                            if let (Some(hi), Some(lo)) = (hi, lo) {
                                pos += 2;
                                col += 2;
                                val.push(((hi << 4) | lo) as u8 as char);
                            } else {
                                diags.error(
                                    "DK-E100",
                                    "lex",
                                    "invalid `\\x` escape in string literal; expected two hex digits",
                                    Span::new(start, pos as u32, start_line, start_col),
                                );
                            }
                        }
                        other => {
                            diags.error(
                                "DK-E100",
                                "lex",
                                format!("unknown escape sequence `\\{other}` in string literal"),
                                Span::new(start, pos as u32, start_line, start_col),
                            );
                            val.push(other);
                        }
                    }
                } else {
                    let ch = source[pos..].chars().next().unwrap_or('\0');
                    val.push(ch);
                    pos += ch.len_utf8();
                    col += 1;
                }
            }
            let span = Span::new(start, pos as u32, start_line, start_col);
            if !closed {
                diags.error("DK-E100", "lex", "unterminated string literal", span);
            }
            push_token(
                &mut tokens,
                BckTokenKind::StrLit(val),
                span,
                paren_depth,
                bracket_depth,
            );
            continue;
        }

        // Numeric literals: decimal, `0x` hex, `0b` binary, `_` separators, floats `1.0`, `1e-5`
        if b.is_ascii_digit() {
            let mut is_float = false;
            if b == b'0' && pos + 1 < len && (bytes[pos + 1] == b'x' || bytes[pos + 1] == b'X') {
                pos += 2;
                col += 2;
                let digits_start = pos;
                let mut saw_hex = false;
                while pos < len && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'_') {
                    if bytes[pos].is_ascii_hexdigit() {
                        saw_hex = true;
                    }
                    pos += 1;
                    col += 1;
                }
                if !saw_hex || pos == digits_start {
                    diags.error(
                        "DK-E100",
                        "lex",
                        "expected hexadecimal digits after `0x`",
                        Span::new(start, pos as u32, start_line, start_col),
                    );
                }
            } else if b == b'0'
                && pos + 1 < len
                && (bytes[pos + 1] == b'b' || bytes[pos + 1] == b'B')
            {
                pos += 2;
                col += 2;
                let digits_start = pos;
                let mut saw_bin = false;
                let mut bad_bin = false;
                while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                    if bytes[pos] == b'0' || bytes[pos] == b'1' {
                        saw_bin = true;
                    } else if bytes[pos] != b'_' {
                        bad_bin = true;
                    }
                    pos += 1;
                    col += 1;
                }
                if !saw_bin || bad_bin || pos == digits_start {
                    diags.error(
                        "DK-E100",
                        "lex",
                        "invalid binary literal after `0b`",
                        Span::new(start, pos as u32, start_line, start_col),
                    );
                }
            } else {
                while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                    pos += 1;
                    col += 1;
                }
                // Fractional part `.digits` (avoid consuming `..` range operator)
                if pos + 1 < len && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
                    is_float = true;
                    pos += 1;
                    col += 1;
                    while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                        pos += 1;
                        col += 1;
                    }
                }
                // Scientific exponent `e`/`E` `[+|-]?` `digits`
                if pos < len && (bytes[pos] == b'e' || bytes[pos] == b'E') {
                    let exp_has_digits = (pos + 1 < len && bytes[pos + 1].is_ascii_digit())
                        || (pos + 2 < len
                            && (bytes[pos + 1] == b'+' || bytes[pos + 1] == b'-')
                            && bytes[pos + 2].is_ascii_digit());
                    if exp_has_digits {
                        is_float = true;
                        pos += 1;
                        col += 1;
                        if bytes[pos] == b'+' || bytes[pos] == b'-' {
                            pos += 1;
                            col += 1;
                        }
                        while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                            pos += 1;
                            col += 1;
                        }
                    }
                }
            }
            let raw = source[start as usize..pos].to_string();
            let span = Span::new(start, pos as u32, start_line, start_col);
            let kind = if is_float {
                BckTokenKind::FloatLit(raw)
            } else {
                BckTokenKind::IntLit(raw)
            };
            push_token(&mut tokens, kind, span, paren_depth, bracket_depth);
            continue;
        }

        // Identifiers, wildcard `_`, and keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            let ident = &source[start as usize..pos];
            let span = Span::new(start, pos as u32, start_line, start_col);
            let kind = if ident == "_" {
                BckTokenKind::Underscore
            } else {
                BCK_KEYWORDS
                    .iter()
                    .find_map(|(kw, k)| (*kw == ident).then(|| k.clone()))
                    .unwrap_or_else(|| BckTokenKind::Ident(ident.to_string()))
            };
            push_token(&mut tokens, kind, span, paren_depth, bracket_depth);
            continue;
        }

        // Two-character operators
        let next = bytes.get(pos + 1).copied().unwrap_or(0);
        let two_char = match (b, next) {
            (b':', b'=') => Some(BckTokenKind::Bind),
            (b'<', b'-') => Some(BckTokenKind::Mutate),
            (b'+', b'=') => Some(BckTokenKind::PlusEq),
            (b'-', b'=') => Some(BckTokenKind::MinusEq),
            (b'*', b'=') => Some(BckTokenKind::StarEq),
            (b'=', b'=') => Some(BckTokenKind::EqEq),
            (b'!', b'=') => Some(BckTokenKind::BangEq),
            (b'<', b'=') => Some(BckTokenKind::Le),
            (b'>', b'=') => Some(BckTokenKind::Ge),
            (b'|', b'>') => Some(BckTokenKind::PipeGt),
            (b'?', b'>') => Some(BckTokenKind::QuestionGt),
            (b'~', b'>') => Some(BckTokenKind::TildeGt),
            (b'-', b'>') => Some(BckTokenKind::ThinArrow),
            (b'=', b'>') => Some(BckTokenKind::FatArrow),
            (b'?', b'?') => Some(BckTokenKind::QuestionQuestion),
            (b'.', b'.') => Some(BckTokenKind::DotDot),
            _ => None,
        };
        if let Some(kind) = two_char {
            pos += 2;
            col += 2;
            let span = Span::new(start, pos as u32, start_line, start_col);
            push_token(&mut tokens, kind, span, paren_depth, bracket_depth);
            continue;
        }

        // Hard trap: bare `=` -> DK-E150 (E_BARE_EQ)
        if b == b'=' {
            pos += 1;
            col += 1;
            let span = Span::new(start, pos as u32, start_line, start_col);
            diags.error(
                "DK-E150",
                "lex",
                "bare `=` is forbidden in Clean C-Brace (`.bck`) syntax; use `:=` to bind, `<-` to assign, or `==` to compare",
                span,
            );
            push_token(
                &mut tokens,
                BckTokenKind::BareEq,
                span,
                paren_depth,
                bracket_depth,
            );
            continue;
        }

        // Single-character punctuation & operators
        let one_char = match b {
            b'(' => {
                paren_depth += 1;
                Some(BckTokenKind::LParen)
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                Some(BckTokenKind::RParen)
            }
            b'[' => {
                bracket_depth += 1;
                Some(BckTokenKind::LBracket)
            }
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                Some(BckTokenKind::RBracket)
            }
            b'{' => Some(BckTokenKind::LBrace),
            b'}' => Some(BckTokenKind::RBrace),
            b',' => Some(BckTokenKind::Comma),
            b'.' => Some(BckTokenKind::Dot),
            b':' => Some(BckTokenKind::Colon),
            b'@' => Some(BckTokenKind::At),
            b'?' => Some(BckTokenKind::Question),
            b'+' => Some(BckTokenKind::Plus),
            b'-' => Some(BckTokenKind::Minus),
            b'*' => Some(BckTokenKind::Star),
            b'/' => Some(BckTokenKind::Slash),
            b'%' => Some(BckTokenKind::Percent),
            b'^' => Some(BckTokenKind::Caret),
            b'<' => Some(BckTokenKind::Lt),
            b'>' => Some(BckTokenKind::Gt),
            b'!' => Some(BckTokenKind::Bang),
            b'|' => Some(BckTokenKind::Bar),
            _ => None,
        };
        if let Some(kind) = one_char {
            pos += 1;
            col += 1;
            let span = Span::new(start, pos as u32, start_line, start_col);
            push_token(&mut tokens, kind, span, paren_depth, bracket_depth);
            continue;
        }

        // Unexpected character
        let ch = source[pos..].chars().next().unwrap_or('\0');
        pos += ch.len_utf8();
        col += 1;
        let span = Span::new(start, pos as u32, start_line, start_col);
        diags.error(
            "DK-E100",
            "lex",
            format!("unexpected character `{ch}` in `.bck` source"),
            span,
        );
    }

    let eof_span = Span::new(pos as u32, pos as u32, line, col);
    if !tokens.is_empty()
        && tokens
            .last()
            .is_some_and(|t| t.kind != BckTokenKind::Newline)
    {
        tokens.push(BckToken {
            kind: BckTokenKind::Newline,
            span: eof_span,
        });
    }
    tokens.push(BckToken {
        kind: BckTokenKind::Eof,
        span: eof_span,
    });
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_shebang_comments_numbers_and_strings() {
        let src = "#!/usr/bin/env bck\n// header comment\nlet a := 0x4E4B_4342\nlet b := 0b1010_0101\nlet c := 1.5e-5\nlet s := \"hi\\n\\t\\\"\\0\\\\\"\n";
        let mut diags = DiagnosticBag::new();
        let toks = lex_bck(src, &mut diags);
        assert!(!diags.has_errors(), "unexpected diags: {:?}", diags.items());
        assert!(toks
            .iter()
            .any(|t| t.kind == BckTokenKind::IntLit("0x4E4B_4342".into())));
        assert!(toks
            .iter()
            .any(|t| t.kind == BckTokenKind::IntLit("0b1010_0101".into())));
        assert!(toks
            .iter()
            .any(|t| t.kind == BckTokenKind::FloatLit("1.5e-5".into())));
        assert!(toks
            .iter()
            .any(|t| t.kind == BckTokenKind::StrLit("hi\n\t\"\0\\".into())));
    }

    #[test]
    fn traps_bare_eq_and_semicolon_with_exact_codes() {
        let mut diags = DiagnosticBag::new();
        let toks = lex_bck("let x = 1;\nx = 2\n", &mut diags);
        let codes: Vec<&str> = diags.items().iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, vec!["DK-E150", "DK-E151", "DK-E150"]);
        assert!(toks.iter().any(|t| t.kind == BckTokenKind::BareEq));
    }

    #[test]
    fn newline_suppression_preserves_block_and_postfix_try_newlines() {
        let src =
            "fn f(\n  x : u32,\n  y : u32\n) {\n  out.write()?\n  must x > 0\n  else return\n}\n";
        let mut diags = DiagnosticBag::new();
        let toks = lex_bck(src, &mut diags);
        assert!(!diags.has_errors());
        let kinds: Vec<&BckTokenKind> = toks.iter().map(|t| &t.kind).collect();
        // Postfix `?` MUST NOT suppress the statement-ending newline before `must`.
        let q_idx = kinds
            .iter()
            .position(|k| **k == BckTokenKind::Question)
            .expect("question token");
        assert_eq!(*kinds[q_idx + 1], BckTokenKind::Newline);
        // `else` on next line MUST suppress the newline right before `else`.
        let else_idx = kinds
            .iter()
            .position(|k| **k == BckTokenKind::KwElse)
            .expect("else token");
        assert_ne!(*kinds[else_idx - 1], BckTokenKind::Newline);
    }
}

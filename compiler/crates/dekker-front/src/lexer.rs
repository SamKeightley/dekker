#![forbid(unsafe_code)]

use crate::diag::{DiagnosticBag, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Ident(String),
    IntLit(String),
    FloatLit(String),
    StrLit(String),
    InterpStart,
    InterpText(String),
    InterpExprStart,
    InterpExprEnd,
    InterpEnd,
    CharLit(u8, String),

    // Keywords
    KwNamespace,
    KwUsing,
    KwAs,
    KwPub,
    KwType,
    KwUnit,
    KwSpace,
    KwLattice,
    KwEnvironment,
    KwEnum,
    KwStruct,
    KwWire,
    KwMmio,
    KwAt,
    KwColumns,
    KwInterface,
    KwImplement,
    KwFor,
    KwRegion,
    KwVariant,
    KwCase,
    KwInclude,
    KwWhere,
    KwHas,
    KwReads,
    KwWrites,
    KwMutatesLayout,
    KwRequires,
    KwEnsures,
    KwInvariant,
    KwPipeline,
    KwSchedule,
    KwSlot,
    KwProtocol,
    KwState,
    KwOn,
    KwParallel,
    KwForeach,
    KwIn,
    KwRef,
    KwOut,
    KwMove,
    KwVar,
    KwIf,
    KwElse,
    KwSwitch,
    KwDefault,
    KwWhile,
    KwDefer,
    KwWrapping,
    KwSaturating,
    KwBreak,
    KwContinue,
    KwIs,
    KwSome,
    KwReturn,
    KwOk,
    KwErr,
    KwTodo,
    KwQuery,
    KwClaim,
    KwVerify,
    KwTrue,
    KwFalse,
    KwNone,
    KwConst,
    KwGhost,
    KwComptime,
    KwAsync,
    KwExtern,

    // Delimiters & Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LAngle,
    RAngle,
    Semi,
    Colon,
    ColonColon,
    Comma,
    Dot,
    DotDot,

    // Operators
    Eq,
    EqEq,
    BangEq,
    Le,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusWrap,
    MinusWrap,
    StarWrap,
    PlusSat,
    MinusSat,
    StarSat,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PipeGt,
    FatArrow,
    ThinArrow,
    Question,
    QuestionQuestion,
    Bang,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Tilde,

    Eof,
}

pub const AGENT_KEYWORDS: &[(&str, TokenKind)] = &[
    ("namespace", TokenKind::KwNamespace),
    ("using", TokenKind::KwUsing),
    ("as", TokenKind::KwAs),
    ("public", TokenKind::KwPub),
    ("type", TokenKind::KwType),
    ("unit", TokenKind::KwUnit),
    ("space", TokenKind::KwSpace),
    ("lattice", TokenKind::KwLattice),
    ("environment", TokenKind::KwEnvironment),
    ("enum", TokenKind::KwEnum),
    ("struct", TokenKind::KwStruct),
    ("wire", TokenKind::KwWire),
    ("mmio", TokenKind::KwMmio),
    ("at", TokenKind::KwAt),
    ("columns", TokenKind::KwColumns),
    ("interface", TokenKind::KwInterface),
    ("implement", TokenKind::KwImplement),
    ("for", TokenKind::KwFor),
    ("region", TokenKind::KwRegion),
    ("variant", TokenKind::KwVariant),
    ("case", TokenKind::KwCase),
    ("include", TokenKind::KwInclude),
    ("where", TokenKind::KwWhere),
    ("has", TokenKind::KwHas),
    ("reads", TokenKind::KwReads),
    ("writes", TokenKind::KwWrites),
    ("mutates_layout", TokenKind::KwMutatesLayout),
    ("requires", TokenKind::KwRequires),
    ("ensures", TokenKind::KwEnsures),
    ("invariant", TokenKind::KwInvariant),
    ("pipeline", TokenKind::KwPipeline),
    ("schedule", TokenKind::KwSchedule),
    ("slot", TokenKind::KwSlot),
    ("protocol", TokenKind::KwProtocol),
    ("state", TokenKind::KwState),
    ("on", TokenKind::KwOn),
    ("parallel", TokenKind::KwParallel),
    ("foreach", TokenKind::KwForeach),
    ("in", TokenKind::KwIn),
    ("ref", TokenKind::KwRef),
    ("out", TokenKind::KwOut),
    ("move", TokenKind::KwMove),
    ("var", TokenKind::KwVar),
    ("if", TokenKind::KwIf),
    ("else", TokenKind::KwElse),
    ("switch", TokenKind::KwSwitch),
    ("default", TokenKind::KwDefault),
    ("while", TokenKind::KwWhile),
    ("defer", TokenKind::KwDefer),
    ("wrapping", TokenKind::KwWrapping),
    ("saturating", TokenKind::KwSaturating),
    ("break", TokenKind::KwBreak),
    ("continue", TokenKind::KwContinue),
    ("is", TokenKind::KwIs),
    ("some", TokenKind::KwSome),
    ("return", TokenKind::KwReturn),
    ("ok", TokenKind::KwOk),
    ("err", TokenKind::KwErr),
    ("todo", TokenKind::KwTodo),
    ("query", TokenKind::KwQuery),
    ("claim", TokenKind::KwClaim),
    ("verify", TokenKind::KwVerify),
    ("true", TokenKind::KwTrue),
    ("false", TokenKind::KwFalse),
    ("none", TokenKind::KwNone),
    ("const", TokenKind::KwConst),
    ("ghost", TokenKind::KwGhost),
    ("comptime", TokenKind::KwComptime),
    ("async", TokenKind::KwAsync),
    ("extern", TokenKind::KwExtern),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// Lexes a UTF-8 Dekker source string into tokens, firing Foreign-Idiom Interceptors
/// (`DK-T001`..`DK-T010`) immediately when C/C#/Rust anti-patterns appear.
pub fn lex(source: &str, diags: &mut DiagnosticBag) -> Vec<Token> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pos: usize = 0;
    let mut line: u32 = 1;
    let mut col: u32 = 1;
    let mut tokens = Vec::new();
    let mut interp_brace_stack: Vec<u32> = Vec::new();

    while pos < len {
        let b = bytes[pos];

        // Skip whitespace
        if b == b' ' || b == b'\t' || b == b'\r' {
            pos += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            pos += 1;
            line += 1;
            col = 1;
            continue;
        }

        // Line comments: // ...
        if b == b'/' && pos + 1 < len && bytes[pos + 1] == b'/' {
            pos += 2;
            col += 2;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
                col += 1;
            }
            continue;
        }

        // Nestable block comments: /* ... */ (Spec Section 2.1)
        if b == b'/' && pos + 1 < len && bytes[pos + 1] == b'*' {
            let start = pos as u32;
            let start_line = line;
            let start_col = col;
            pos += 2;
            col += 2;
            let mut depth: u32 = 1;
            while pos < len && depth > 0 {
                if bytes[pos] == b'/' && pos + 1 < len && bytes[pos + 1] == b'*' {
                    depth += 1;
                    pos += 2;
                    col += 2;
                } else if bytes[pos] == b'*' && pos + 1 < len && bytes[pos + 1] == b'/' {
                    depth -= 1;
                    pos += 2;
                    col += 2;
                } else if bytes[pos] == b'\n' {
                    pos += 1;
                    line += 1;
                    col = 1;
                } else {
                    pos += 1;
                    col += 1;
                }
            }
            if depth > 0 {
                diags.error(
                    "DK-E001",
                    "lex",
                    "unterminated block comment",
                    Span::new(start, pos as u32, start_line, start_col),
                );
            }
            continue;
        }

        let start = pos as u32;
        let start_line = line;
        let start_col = col;

        // Preprocessor interceptor (#include, #define, #ifdef)
        if b == b'#' {
            pos += 1;
            col += 1;
            let word_start = pos;
            while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            let directive = &source[word_start..pos];
            diags.foreign_idiom(
                "DK-T008",
                format!(
                    "C preprocessor directive `#{}` is forbidden in Dekker",
                    directive
                ),
                Span::new(start, pos as u32, start_line, start_col),
                "Dekker has no text preprocessor (Law 10: One Canonical Form).",
                "Use `using Qual.Name;`, `const`, or `comptime if (...)` instead.",
                Some("UsingDecl ::= \"using\" QualIdent (\"as\" Ident)? \";\" ;"),
            );
            // Skip rest of preprocessor line so parsing can recover cleanly
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
                col += 1;
            }
            continue;
        }

        // Interpolated string literal: $"User {id}: {balance}"
        if b == b'$' && pos + 1 < len && bytes[pos + 1] == b'"' {
            pos += 2;
            col += 2;
            tokens.push(Token {
                kind: TokenKind::InterpStart,
                span: Span::new(start, pos as u32, start_line, start_col),
            });
            scan_interp_chunk(
                source,
                bytes,
                &mut pos,
                &mut line,
                &mut col,
                &mut tokens,
                &mut interp_brace_stack,
                diags,
            );
            continue;
        }

        // String literal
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
                } else if c == b'\\' && pos + 1 < len {
                    pos += 1;
                    col += 1;
                    let esc = source[pos..].chars().next().unwrap_or('\0');
                    match esc {
                        'n' => val.push('\n'),
                        'r' => val.push('\r'),
                        't' => val.push('\t'),
                        '"' => val.push('"'),
                        '\\' => val.push('\\'),
                        other => val.push(other),
                    }
                    pos += esc.len_utf8();
                    col += 1;
                } else if c == b'\n' {
                    break;
                } else {
                    let ch = source[pos..].chars().next().unwrap_or('\0');
                    val.push(ch);
                    pos += ch.len_utf8();
                    col += 1;
                }
            }
            if !closed {
                diags.error(
                    "DK-E002",
                    "lex",
                    "unterminated string literal",
                    Span::new(start, pos as u32, start_line, start_col),
                );
            }
            tokens.push(Token {
                kind: TokenKind::StrLit(val),
                span: Span::new(start, pos as u32, start_line, start_col),
            });
            continue;
        }

        // Character literals are bytes; non-ASCII source characters must use `\xHH`.
        if b == b'\'' {
            pos += 1;
            col += 1;
            let mut value = 0u8;
            let mut char_count = 0usize;
            let mut valid = true;
            let mut closed = false;
            while pos < len {
                let c = bytes[pos];
                if c == b'\'' {
                    pos += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    break;
                }
                let byte = if c == b'\\' && pos + 1 < len {
                    pos += 1;
                    col += 1;
                    let esc = source[pos..].chars().next().unwrap_or('\0');
                    match esc {
                        'n' => {
                            pos += 1;
                            col += 1;
                            b'\n'
                        }
                        'r' => {
                            pos += 1;
                            col += 1;
                            b'\r'
                        }
                        't' => {
                            pos += 1;
                            col += 1;
                            b'\t'
                        }
                        '0' => {
                            pos += 1;
                            col += 1;
                            0
                        }
                        '\'' => {
                            pos += 1;
                            col += 1;
                            b'\''
                        }
                        '"' => {
                            pos += 1;
                            col += 1;
                            b'"'
                        }
                        '\\' => {
                            pos += 1;
                            col += 1;
                            b'\\'
                        }
                        'x' => {
                            pos += 1;
                            col += 1;
                            let hi = bytes.get(pos).and_then(|b| (*b as char).to_digit(16));
                            let lo = bytes.get(pos + 1).and_then(|b| (*b as char).to_digit(16));
                            if let (Some(hi), Some(lo)) = (hi, lo) {
                                pos += 2;
                                col += 2;
                                ((hi << 4) | lo) as u8
                            } else {
                                valid = false;
                                diags.error(
                                    "DK-E002",
                                    "lex",
                                    "invalid hexadecimal escape in character literal; expected two hex digits after `\\x`",
                                    Span::new(start, pos as u32, start_line, start_col),
                                );
                                0
                            }
                        }
                        other => {
                            pos += other.len_utf8();
                            col += 1;
                            valid = false;
                            diags.error(
                                "DK-E002",
                                "lex",
                                format!("unknown escape `\\{}` in character literal", other),
                                Span::new(start, pos as u32, start_line, start_col),
                            );
                            0
                        }
                    }
                } else {
                    let ch = source[pos..].chars().next().unwrap_or('\0');
                    pos += ch.len_utf8();
                    col += 1;
                    if ch.is_ascii() {
                        ch as u8
                    } else {
                        valid = false;
                        diags.error(
                            "DK-E002",
                            "lex",
                            "character literal must contain a single byte; use `\\xHH` for byte escapes",
                            Span::new(start, pos as u32, start_line, start_col),
                        );
                        0
                    }
                };
                char_count += 1;
                if char_count == 1 {
                    value = byte;
                }
            }
            if !closed {
                diags.error(
                    "DK-E002",
                    "lex",
                    "unterminated character literal",
                    Span::new(start, pos as u32, start_line, start_col),
                );
            } else if char_count != 1 && valid {
                diags.error(
                    "DK-E002",
                    "lex",
                    "character literal must contain exactly one character",
                    Span::new(start, pos as u32, start_line, start_col),
                );
            }
            let raw = source[start as usize..pos].to_string();
            tokens.push(Token {
                kind: TokenKind::CharLit(value, raw),
                span: Span::new(start, pos as u32, start_line, start_col),
            });
            continue;
        }

        // Numeric literals (decimal, hex 0x, binary 0b, octal 0o, scientific notation,
        // and direct unit suffixes like `2.4GHz`, `250us`, `30s`, `16KB`, `0x40KB`, `0b1010ms`)
        if b.is_ascii_digit() {
            let mut is_float = false;
            if b == b'0'
                && pos + 1 < len
                && matches!(bytes[pos + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
            {
                let prefix = bytes[pos + 1];
                pos += 2;
                col += 2;
                match prefix {
                    b'x' | b'X' => {
                        while pos < len && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'_') {
                            pos += 1;
                            col += 1;
                        }
                        // Direct unit suffix on hex when starting with a non-hex ASCII letter (`G-Z`, `g-z`).
                        if pos < len
                            && bytes[pos].is_ascii_alphabetic()
                            && !bytes[pos].is_ascii_hexdigit()
                        {
                            while pos < len
                                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                            {
                                pos += 1;
                                col += 1;
                            }
                        }
                    }
                    b'b' | b'B' => {
                        while pos < len
                            && (bytes[pos] == b'0' || bytes[pos] == b'1' || bytes[pos] == b'_')
                        {
                            pos += 1;
                            col += 1;
                        }
                        if pos < len && bytes[pos].is_ascii_alphabetic() {
                            while pos < len
                                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                            {
                                pos += 1;
                                col += 1;
                            }
                        }
                    }
                    _ => {
                        while pos < len
                            && ((b'0'..=b'7').contains(&bytes[pos]) || bytes[pos] == b'_')
                        {
                            pos += 1;
                            col += 1;
                        }
                        if pos < len && bytes[pos].is_ascii_alphabetic() {
                            while pos < len
                                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                            {
                                pos += 1;
                                col += 1;
                            }
                        }
                    }
                }
            } else {
                while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                    pos += 1;
                    col += 1;
                }
                if pos + 1 < len && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
                    is_float = true;
                    pos += 1;
                    col += 1;
                    while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                        pos += 1;
                        col += 1;
                    }
                }
                // Scientific notation exponent: `e`/`E` followed immediately by optional `+`/`-` and digit.
                if pos < len && (bytes[pos] == b'e' || bytes[pos] == b'E') {
                    let mut look = pos + 1;
                    if look < len && (bytes[look] == b'+' || bytes[look] == b'-') {
                        look += 1;
                    }
                    if look < len && bytes[look].is_ascii_digit() {
                        is_float = true;
                        let advance_to = {
                            let mut j = look;
                            while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
                                j += 1;
                            }
                            j
                        };
                        col += (advance_to - pos) as u32;
                        pos = advance_to;
                    }
                }
                // Optional direct unit or float suffix (`2.4GHz`, `250us`, `16KB`, `1fs`, `1F`, `1.0f`).
                if pos < len && bytes[pos].is_ascii_alphabetic() {
                    let suf_start = pos;
                    while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                        pos += 1;
                        col += 1;
                    }
                    let suf = &source[suf_start..pos];
                    if suf == "f" && is_float {
                        is_float = true;
                    }
                }
            }
            let text = source[start as usize..pos].to_string();
            let kind = if is_float {
                TokenKind::FloatLit(text)
            } else {
                TokenKind::IntLit(text)
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, pos as u32, start_line, start_col),
            });
            continue;
        }

        // Identifiers, keywords, and Foreign-Idiom Interceptors
        if b.is_ascii_alphabetic() || b == b'_' {
            while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            let ident = &source[start as usize..pos];
            let span = Span::new(start, pos as u32, start_line, start_col);

            if intercept_foreign_idiom(ident, span, diags) {
                let recovery_kind = if ident == "pub" {
                    TokenKind::KwPub
                } else {
                    TokenKind::Ident(ident.to_string())
                };
                tokens.push(Token {
                    kind: recovery_kind,
                    span,
                });
                continue;
            }

            let kind = AGENT_KEYWORDS
                .iter()
                .find(|(keyword, _)| *keyword == ident)
                .map(|(_, kind)| kind.clone())
                .unwrap_or_else(|| TokenKind::Ident(ident.to_string()));
            tokens.push(Token { kind, span });
            continue;
        }

        // Two-character and single-character operators/delimiters
        if !interp_brace_stack.is_empty() {
            if b == b'{' {
                *interp_brace_stack.last_mut().unwrap() += 1;
                pos += 1;
                col += 1;
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    span: Span::new(start, pos as u32, start_line, start_col),
                });
                continue;
            }
            if b == b'}' {
                pos += 1;
                col += 1;
                if *interp_brace_stack.last().unwrap() == 0 {
                    interp_brace_stack.pop();
                    tokens.push(Token {
                        kind: TokenKind::InterpExprEnd,
                        span: Span::new(start, pos as u32, start_line, start_col),
                    });
                    scan_interp_chunk(
                        source,
                        bytes,
                        &mut pos,
                        &mut line,
                        &mut col,
                        &mut tokens,
                        &mut interp_brace_stack,
                        diags,
                    );
                } else {
                    *interp_brace_stack.last_mut().unwrap() -= 1;
                    tokens.push(Token {
                        kind: TokenKind::RBrace,
                        span: Span::new(start, pos as u32, start_line, start_col),
                    });
                }
                continue;
            }
        }

        let next = if pos + 1 < len { bytes[pos + 1] } else { 0 };
        let (kind, width): (Option<TokenKind>, usize) = match (b, next) {
            (b'|', b'>') => (Some(TokenKind::PipeGt), 2),
            (b'|', b'|') => (Some(TokenKind::PipePipe), 2),
            (b'&', b'&') => (Some(TokenKind::AmpAmp), 2),
            (b'=', b'=') => (Some(TokenKind::EqEq), 2),
            (b'=', b'>') => (Some(TokenKind::FatArrow), 2),
            (b'!', b'=') => (Some(TokenKind::BangEq), 2),
            (b'<', b'=') => (Some(TokenKind::Le), 2),
            (b'>', b'=') => (Some(TokenKind::Ge), 2),
            (b'-', b'>') => (Some(TokenKind::ThinArrow), 2),
            (b'.', b'.') => (Some(TokenKind::DotDot), 2),
            (b':', b':') => (Some(TokenKind::ColonColon), 2),
            (b'?', b'?') => (Some(TokenKind::QuestionQuestion), 2),
            (b'+', b'%') | (b'-', b'%') | (b'*', b'%') | (b'+', b'|') | (b'-', b'|') | (b'*', b'|') => {
                let op_txt = &source[pos..pos + 2];
                let op_span = Span::new(start, (pos + 2) as u32, start_line, start_col);
                let is_wrap = next == b'%';
                let (suggest_method, suggest_block) = match op_txt {
                    "+%" => (".WrapAdd(rhs)", "`[Wrapping]` / `wrapping { ... }`"),
                    "-%" => (".WrapSub(rhs)", "`[Wrapping]` / `wrapping { ... }`"),
                    "*%" => (".WrapMul(rhs)", "`[Wrapping]` / `wrapping { ... }`"),
                    "+|" => (".SatAdd(rhs)", "`[Saturating]` / `saturating { ... }`"),
                    "-|" => (".SatSub(rhs)", "`[Saturating]` / `saturating { ... }`"),
                    _ => (".SatMul(rhs)", "`[Saturating]` / `saturating { ... }`"),
                };
                diags.foreign_idiom(
                    "DK-T012",
                    format!(
                        "cryptic {} operator `{}` does not exist in Dekker",
                        if is_wrap { "wrapping" } else { "saturating" },
                        op_txt
                    ),
                    op_span,
                    "Dekker uses readable scoped blocks (`wrapping { }`, `saturating { }`) or named scalar methods instead of punctuation operators.",
                    format!(
                        "Replace `{}` with `lhs{}` or wrap the block in {}.",
                        op_txt, suggest_method, suggest_block
                    ),
                    None,
                );
                let recovery = match op_txt {
                    "+%" => TokenKind::PlusWrap,
                    "-%" => TokenKind::MinusWrap,
                    "*%" => TokenKind::StarWrap,
                    "+|" => TokenKind::PlusSat,
                    "-|" => TokenKind::MinusSat,
                    _ => TokenKind::StarSat,
                };
                (Some(recovery), 2)
            }
            (b'+', b'=') => (Some(TokenKind::PlusEq), 2),
            (b'-', b'=') => (Some(TokenKind::MinusEq), 2),
            (b'*', b'=') => (Some(TokenKind::StarEq), 2),
            (b'/', b'=') => (Some(TokenKind::SlashEq), 2),
            (b'(', _) => (Some(TokenKind::LParen), 1),
            (b')', _) => (Some(TokenKind::RParen), 1),
            (b'{', _) => (Some(TokenKind::LBrace), 1),
            (b'}', _) => (Some(TokenKind::RBrace), 1),
            (b'[', _) => (Some(TokenKind::LBracket), 1),
            (b']', _) => (Some(TokenKind::RBracket), 1),
            (b'<', _) => (Some(TokenKind::LAngle), 1),
            (b'>', _) => (Some(TokenKind::RAngle), 1),
            (b';', _) => (Some(TokenKind::Semi), 1),
            (b':', _) => (Some(TokenKind::Colon), 1),
            (b',', _) => (Some(TokenKind::Comma), 1),
            (b'.', _) => (Some(TokenKind::Dot), 1),
            (b'=', _) => (Some(TokenKind::Eq), 1),
            (b'+', _) => (Some(TokenKind::Plus), 1),
            (b'-', _) => (Some(TokenKind::Minus), 1),
            (b'*', _) => (Some(TokenKind::Star), 1),
            (b'/', _) => (Some(TokenKind::Slash), 1),
            (b'%', _) => (Some(TokenKind::Percent), 1),
            (b'?', _) => (Some(TokenKind::Question), 1),
            (b'!', _) => (Some(TokenKind::Bang), 1),
            (b'&', _) => (Some(TokenKind::Amp), 1),
            (b'|', _) => (Some(TokenKind::Pipe), 1),
            (b'^', _) => (Some(TokenKind::Caret), 1),
            (b'~', _) => (Some(TokenKind::Tilde), 1),
            _ => (None, 1),
        };

        if let Some(tok_kind) = kind {
            pos += width;
            col += width as u32;
            tokens.push(Token {
                kind: tok_kind,
                span: Span::new(start, pos as u32, start_line, start_col),
            });
        } else {
            let ch = source[pos..].chars().next().unwrap_or('\0');
            pos += ch.len_utf8();
            col += 1;
            diags.error(
                "DK-E003",
                "lex",
                format!("unexpected character `{}`", ch),
                Span::new(start, pos as u32, start_line, start_col),
            );
        }
    }

    if !interp_brace_stack.is_empty() {
        diags.error(
            "DK-E002",
            "lex",
            "unterminated interpolation `{ ... }` in string literal",
            Span::new(pos as u32, pos as u32, line, col),
        );
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(pos as u32, pos as u32, line, col),
    });
    tokens
}

#[allow(clippy::too_many_arguments)]
fn scan_interp_chunk(
    source: &str,
    bytes: &[u8],
    pos: &mut usize,
    line: &mut u32,
    col: &mut u32,
    tokens: &mut Vec<Token>,
    interp_brace_stack: &mut Vec<u32>,
    diags: &mut DiagnosticBag,
) {
    let len = bytes.len();
    let chunk_start = *pos as u32;
    let chunk_line = *line;
    let chunk_col = *col;
    let mut val = String::new();
    while *pos < len {
        let c = bytes[*pos];
        if c == b'"' {
            if !val.is_empty() {
                tokens.push(Token {
                    kind: TokenKind::InterpText(val),
                    span: Span::new(chunk_start, *pos as u32, chunk_line, chunk_col),
                });
            }
            let end_start = *pos as u32;
            let end_col = *col;
            *pos += 1;
            *col += 1;
            tokens.push(Token {
                kind: TokenKind::InterpEnd,
                span: Span::new(end_start, *pos as u32, *line, end_col),
            });
            return;
        }
        if c == b'{' {
            if *pos + 1 < len && bytes[*pos + 1] == b'{' {
                val.push('{');
                *pos += 2;
                *col += 2;
                continue;
            }
            if !val.is_empty() {
                tokens.push(Token {
                    kind: TokenKind::InterpText(val),
                    span: Span::new(chunk_start, *pos as u32, chunk_line, chunk_col),
                });
            }
            let expr_start = *pos as u32;
            let expr_col = *col;
            *pos += 1;
            *col += 1;
            interp_brace_stack.push(0);
            tokens.push(Token {
                kind: TokenKind::InterpExprStart,
                span: Span::new(expr_start, *pos as u32, *line, expr_col),
            });
            return;
        }
        if c == b'}' {
            if *pos + 1 < len && bytes[*pos + 1] == b'}' {
                val.push('}');
                *pos += 2;
                *col += 2;
                continue;
            }
            let bad_start = *pos as u32;
            let bad_col = *col;
            *pos += 1;
            *col += 1;
            diags.error(
                "DK-E002",
                "lex",
                "unescaped `}` in interpolated string literal; use `}}` for a literal brace",
                Span::new(bad_start, *pos as u32, *line, bad_col),
            );
            continue;
        }
        if c == b'\\' && *pos + 1 < len {
            *pos += 1;
            *col += 1;
            let esc = source[*pos..].chars().next().unwrap_or('\0');
            match esc {
                'n' => val.push('\n'),
                'r' => val.push('\r'),
                't' => val.push('\t'),
                '"' => val.push('"'),
                '\\' => val.push('\\'),
                other => val.push(other),
            }
            *pos += esc.len_utf8();
            *col += 1;
            continue;
        }
        if c == b'\n' {
            break;
        }
        let ch = source[*pos..].chars().next().unwrap_or('\0');
        val.push(ch);
        *pos += ch.len_utf8();
        *col += 1;
    }
    if !val.is_empty() {
        tokens.push(Token {
            kind: TokenKind::InterpText(val),
            span: Span::new(chunk_start, *pos as u32, chunk_line, chunk_col),
        });
    }
    diags.error(
        "DK-E002",
        "lex",
        "unterminated interpolated string literal",
        Span::new(chunk_start, *pos as u32, chunk_line, chunk_col),
    );
    tokens.push(Token {
        kind: TokenKind::InterpEnd,
        span: Span::new(*pos as u32, *pos as u32, *line, *col),
    });
}

fn intercept_foreign_idiom(ident: &str, span: Span, diags: &mut DiagnosticBag) -> bool {
    match ident {
        // `new` shares DK-T001 with `malloc`/`calloc`/`realloc` (heap allocation).
        // `free` remains DK-T002. Public docs also list `new` under DK-T001.
        "malloc" | "calloc" | "realloc" | "new" => {
            diags.foreign_idiom(
                "DK-T001",
                format!("global heap allocation `{}` does not exist in Dekker", ident),
                span,
                "Dekker forbids ad-hoc global heap allocation (Law 1).",
                "Declare a typed `region` slab or lexical `using var scratch = Arena.Scratch(bytes);`.",
                Some("RegionDecl ::= Attr* \"region\" Ident \"[\" Expr \"]\" \"{\" RegionMember+ \"}\" ;"),
            );
            true
        }
        "free" => {
            diags.foreign_idiom(
                "DK-T002",
                "manual `free` does not exist in Dekker",
                span,
                "Region slots are reclaimed via `region.Destroy(id)` and Arenas free on scope exit.",
                "Replace `free(...)` with `region.Destroy(id)` or lexical `Arena` scoping.",
                None,
            );
            true
        }
        "class" => {
            diags.foreign_idiom(
                "DK-T003",
                "OOP `class` inheritance does not exist in Dekker",
                span,
                "Dekker separates shared SoA layout from static behavior with zero vtables (Law 10).",
                "Use `columns` + `include` + `where P : has Schema`, static `interface`, or `variant region`.",
                Some("ColumnsDecl ::= Attr* \"columns\" Ident \"{\" ColumnDecl+ \"}\" ;"),
            );
            true
        }
        "null" | "NULL" | "nullptr" => {
            diags.foreign_idiom(
                "DK-T004",
                format!("null literal `{}` does not exist in Dekker", ident),
                span,
                "Dekker eliminates null pointers via niche-packed optionals (Law 6).",
                "Use `T?` with `none`, `??`, or `if (opt is some var x)`.",
                None,
            );
            true
        }
        "try" | "catch" | "throw" => {
            diags.foreign_idiom(
                "DK-T005",
                format!(
                    "stack-unwinding exception keyword `{}` does not exist in Dekker",
                    ident
                ),
                span,
                "Dekker bans exceptions to guarantee deterministic WCET (Law 6).",
                "Return `T ! Err`, propagate with `?`, and return `ok` or `err Err.Kind`.",
                Some("ReturnType ::= Type (\"!\" Type)? ;"),
            );
            true
        }
        "unsafe" => {
            diags.foreign_idiom(
                "DK-T006",
                "unscoped `unsafe` blocks do not exist in Dekker",
                span,
                "Privileged operations require fine-grained, policy-checked capabilities (Law 7).",
                "Use `[Capability(Mmio)]`, `[Capability(Asm)]`, `[Capability(Ffi)]`, or `[Capability(Ring0)]`.",
                None,
            );
            true
        }
        "dyn" => {
            diags.foreign_idiom(
                "DK-T007",
                "dynamic dispatch (`dyn`) does not exist in Dekker",
                span,
                "Dekker interfaces are 100% statically monomorphized with zero hidden vtables (Law 10).",
                "Use static generic bounds `where T : Interface` or cache-dense `variant region`.",
                Some("WherePred ::= Ident \":\" (\"has\" QualIdent | QualIdent TypeArgs?) ;"),
            );
            true
        }
        "trait" => {
            diags.foreign_idiom(
                "DK-T009",
                "Rust keyword `trait` does not exist in Dekker",
                span,
                "Dekker uses plain standard terminology: static, zero-vtable `interface` declarations.",
                "Replace `trait Name { ... }` with `interface Name { ... }`.",
                Some("InterfaceDecl ::= Attr* \"interface\" Ident \"{\" InterfaceSig+ \"}\" ;"),
            );
            true
        }
        "impl" => {
            diags.foreign_idiom(
                "DK-T010",
                "Rust keyword `impl` does not exist in Dekker",
                span,
                "Dekker uses the full keyword `implement` for static interface implementations.",
                "Replace `impl Interface for Type { ... }` with `implement Interface for Type { ... }`.",
                Some("ImplementDecl ::= Attr* \"implement\" QualIdent \"for\" Type \"{\" FnDecl+ \"}\" ;"),
            );
            true
        }
        "pub" => {
            diags.foreign_idiom(
                "DK-T011",
                "abbreviated keyword `pub` is spelled `public` in Dekker",
                span,
                "Dekker uses full, self-documenting English keywords (`public`, `interface`, `implement`, `namespace`).",
                "Replace `pub` with `public`.",
                Some("Visibility ::= \"public\" ;"),
            );
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_none_keyword_and_intercepts_new_as_t001() {
        let mut diags = DiagnosticBag::new();
        let tokens = lex("var x = none; var p = new Foo();", &mut diags);
        assert!(tokens.iter().any(|t| t.kind == TokenKind::KwNone));
        assert!(diags.items().iter().any(|d| d.code == "DK-T001"));
        assert!(diags.items().iter().any(|d| d.message.contains("`new`")));
    }

    #[test]
    fn lexes_non_ascii_string_escapes_without_panicking() {
        let mut diags = DiagnosticBag::new();
        let tokens = lex(r#""\é""#, &mut diags);
        assert_eq!(tokens[0].kind, TokenKind::StrLit("é".to_string()));
    }

    #[test]
    fn lexes_character_literals_and_recovers_from_malformed_input() {
        let mut diags = DiagnosticBag::new();
        let tokens = lex(
            r#"'A' '\n' '\'' '\0' '\xE9' '\q' '\é' '\xG1' 'é' 'ab' 'unterminated"#,
            &mut diags,
        );
        assert_eq!(tokens[0].kind, TokenKind::CharLit(b'A', "'A'".to_string()));
        assert_eq!(
            tokens[1].kind,
            TokenKind::CharLit(b'\n', r"'\n'".to_string())
        );
        assert_eq!(
            tokens[2].kind,
            TokenKind::CharLit(b'\'', r"'\''".to_string())
        );
        assert_eq!(tokens[3].kind, TokenKind::CharLit(0, r"'\0'".to_string()));
        assert_eq!(
            tokens[4].kind,
            TokenKind::CharLit(0xE9, r"'\xE9'".to_string())
        );
        assert_eq!(tokens[6].kind, TokenKind::CharLit(0, r"'\é'".to_string()));
        assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::Eof)));
        assert_eq!(
            diags.items().iter().filter(|d| d.code == "DK-E002").count(),
            6
        );
    }
}

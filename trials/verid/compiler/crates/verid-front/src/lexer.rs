//! Stateless 1-lookahead continuation lexer for Verid (`S_start ∩ S_cont = ∅`).
//!
//! Suppresses `NL` tokens inside `(...)` and `[...]`, immediately after line-opening
//! or list-separator tokens (`{`, `,`, `:=`, `<-`, `|>`, `NL`), and immediately before
//! disjoint continuation lookahead tokens (`|>`, `??`, `?.`, `->`, `and`, `or`, `with`,
//! `requires`, `ensures`, `invariant`, `where`, `{`, `else`).

use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Eof,
    Nl,
    Ident,
    IntLit,
    FloatLit,
    StrLit,
    CharLit,
    // Declaration & top-level keywords
    KwModule,
    KwPolicy,
    KwImport,
    KwAs,
    KwPub,
    KwUnit,
    KwConst,
    KwType,
    KwRecord,
    KwWire,
    KwSum,
    KwTable,
    KwColumns,
    KwInclude,
    KwCase,
    KwEffect,
    KwProtocol,
    KwInitial,
    KwTerminal,
    KwState,
    KwOn,
    KwFn,
    KwPipeline,
    KwStep,
    KwBarrier,
    KwLaw,
    KwForall,
    KwVerify,
    // Type & contract keywords
    KwMut,
    KwUntrusted,
    KwLinear,
    KwWhere,
    KwWith,
    KwRequires,
    KwEnsures,
    KwInvariant,
    // Statement & control-flow keywords
    KwLet,
    KwSet,
    KwIf,
    KwElse,
    KwMatch,
    KwWhile,
    KwFor,
    KwIn,
    KwParallel,
    KwNursery,
    KwSpawn,
    KwSimulate,
    KwDefer,
    KwReturn,
    KwBreak,
    KwContinue,
    KwAssert,
    // Expression & literal keywords
    KwAnd,
    KwOr,
    KwNot,
    KwBitAnd,
    KwBitOr,
    KwBitXor,
    KwShl,
    KwShr,
    KwTrue,
    KwFalse,
    KwNone,
    KwOk,
    KwErr,
    KwSome,
    KwRec,
    Underscore,
    // Delimiters & operators
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    ColonEq,     // :=
    LeftArrow,   // <-
    RightArrow,  // ->
    PipeGt,      // |>
    QuestQuest,  // ??
    QuestDot,    // ?.
    Quest,       // ?
    Dot,         // .
    DotDot,      // ..
    DotDotEq,    // ..=
    At,          // @
    Bang,        // !
    Caret,       // ^
    Star,        // *
    Slash,       // /
    Percent,     // %
    StarPercent, // *%
    StarPipe,    // *|
    Plus,        // +
    Minus,       // -
    PlusPercent, // +%
    MinusPercent,// -%
    PlusPipe,    // +|
    MinusPipe,   // -|
    Eq,          // =
    BangEq,      // !=
    Lt,          // <
    LtEq,        // <=
    Gt,          // >
    GtEq,        // >=
}

impl TokenKind {
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Eof => "EOF",
            Self::Nl => "NL",
            Self::Ident => "IDENT",
            Self::IntLit => "INT_LIT",
            Self::FloatLit => "FLOAT_LIT",
            Self::StrLit => "STR_LIT",
            Self::CharLit => "CHAR_LIT",
            Self::KwModule => "module",
            Self::KwPolicy => "policy",
            Self::KwImport => "import",
            Self::KwAs => "as",
            Self::KwPub => "pub",
            Self::KwUnit => "unit",
            Self::KwConst => "const",
            Self::KwType => "type",
            Self::KwRecord => "record",
            Self::KwWire => "wire",
            Self::KwSum => "sum",
            Self::KwTable => "table",
            Self::KwColumns => "columns",
            Self::KwInclude => "include",
            Self::KwCase => "case",
            Self::KwEffect => "effect",
            Self::KwProtocol => "protocol",
            Self::KwInitial => "initial",
            Self::KwTerminal => "terminal",
            Self::KwState => "state",
            Self::KwOn => "on",
            Self::KwFn => "fn",
            Self::KwPipeline => "pipeline",
            Self::KwStep => "step",
            Self::KwBarrier => "barrier",
            Self::KwLaw => "law",
            Self::KwForall => "forall",
            Self::KwVerify => "verify",
            Self::KwMut => "mut",
            Self::KwUntrusted => "untrusted",
            Self::KwLinear => "linear",
            Self::KwWhere => "where",
            Self::KwWith => "with",
            Self::KwRequires => "requires",
            Self::KwEnsures => "ensures",
            Self::KwInvariant => "invariant",
            Self::KwLet => "let",
            Self::KwSet => "set",
            Self::KwIf => "if",
            Self::KwElse => "else",
            Self::KwMatch => "match",
            Self::KwWhile => "while",
            Self::KwFor => "for",
            Self::KwIn => "in",
            Self::KwParallel => "parallel",
            Self::KwNursery => "nursery",
            Self::KwSpawn => "spawn",
            Self::KwSimulate => "simulate",
            Self::KwDefer => "defer",
            Self::KwReturn => "return",
            Self::KwBreak => "break",
            Self::KwContinue => "continue",
            Self::KwAssert => "assert",
            Self::KwAnd => "and",
            Self::KwOr => "or",
            Self::KwNot => "not",
            Self::KwBitAnd => "bit_and",
            Self::KwBitOr => "bit_or",
            Self::KwBitXor => "bit_xor",
            Self::KwShl => "shl",
            Self::KwShr => "shr",
            Self::KwTrue => "true",
            Self::KwFalse => "false",
            Self::KwNone => "none",
            Self::KwOk => "ok",
            Self::KwErr => "err",
            Self::KwSome => "some",
            Self::KwRec => "rec",
            Self::Underscore => "_",
            Self::LParen => "(",
            Self::RParen => ")",
            Self::LBracket => "[",
            Self::RBracket => "]",
            Self::LBrace => "{",
            Self::RBrace => "}",
            Self::Comma => ",",
            Self::Colon => ":",
            Self::ColonEq => ":=",
            Self::LeftArrow => "<-",
            Self::RightArrow => "->",
            Self::PipeGt => "|>",
            Self::QuestQuest => "??",
            Self::QuestDot => "?.",
            Self::Quest => "?",
            Self::Dot => ".",
            Self::DotDot => "..",
            Self::DotDotEq => "..=",
            Self::At => "@",
            Self::Bang => "!",
            Self::Caret => "^",
            Self::Star => "*",
            Self::Slash => "/",
            Self::Percent => "%",
            Self::StarPercent => "*%",
            Self::StarPipe => "*|",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::PlusPercent => "+%",
            Self::MinusPercent => "-%",
            Self::PlusPipe => "+|",
            Self::MinusPipe => "-|",
            Self::Eq => "=",
            Self::BangEq => "!=",
            Self::Lt => "<",
            Self::LtEq => "<=",
            Self::Gt => ">",
            Self::GtEq => ">=",
        }
    }

    #[must_use]
    pub const fn suppresses_following_nl(&self) -> bool {
        matches!(
            self,
            Self::LBrace
                | Self::Comma
                | Self::ColonEq
                | Self::LeftArrow
                | Self::PipeGt
                | Self::Nl
        )
    }

    #[must_use]
    pub const fn is_continuation_lookahead(&self) -> bool {
        matches!(
            self,
            Self::PipeGt
                | Self::QuestQuest
                | Self::QuestDot
                | Self::RightArrow
                | Self::KwAnd
                | Self::KwOr
                | Self::KwWith
                | Self::KwRequires
                | Self::KwEnsures
                | Self::KwInvariant
                | Self::KwWhere
                | Self::LBrace
                | Self::KwElse
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub lexeme: String,
    pub line: u32,
    pub col: u32,
}

impl Token {
    #[must_use]
    pub fn span(&self, file: &str) -> Span {
        Span::new(file, self.line, self.col)
    }
}

fn classify_ident(lex: &str) -> TokenKind {
    match lex {
        "_" => TokenKind::Underscore,
        "module" => TokenKind::KwModule,
        "policy" => TokenKind::KwPolicy,
        "import" => TokenKind::KwImport,
        "as" => TokenKind::KwAs,
        "pub" => TokenKind::KwPub,
        "unit" => TokenKind::KwUnit,
        "const" => TokenKind::KwConst,
        "type" => TokenKind::KwType,
        "record" => TokenKind::KwRecord,
        "wire" => TokenKind::KwWire,
        "sum" => TokenKind::KwSum,
        "table" => TokenKind::KwTable,
        "columns" => TokenKind::KwColumns,
        "include" => TokenKind::KwInclude,
        "case" => TokenKind::KwCase,
        "effect" => TokenKind::KwEffect,
        "protocol" => TokenKind::KwProtocol,
        "initial" => TokenKind::KwInitial,
        "terminal" => TokenKind::KwTerminal,
        "state" => TokenKind::KwState,
        "on" => TokenKind::KwOn,
        "fn" => TokenKind::KwFn,
        "pipeline" => TokenKind::KwPipeline,
        "step" => TokenKind::KwStep,
        "barrier" => TokenKind::KwBarrier,
        "law" => TokenKind::KwLaw,
        "forall" => TokenKind::KwForall,
        "verify" => TokenKind::KwVerify,
        "mut" => TokenKind::KwMut,
        "untrusted" => TokenKind::KwUntrusted,
        "linear" => TokenKind::KwLinear,
        "where" => TokenKind::KwWhere,
        "with" => TokenKind::KwWith,
        "requires" => TokenKind::KwRequires,
        "ensures" => TokenKind::KwEnsures,
        "invariant" => TokenKind::KwInvariant,
        "let" => TokenKind::KwLet,
        "set" => TokenKind::KwSet,
        "if" => TokenKind::KwIf,
        "else" => TokenKind::KwElse,
        "match" => TokenKind::KwMatch,
        "while" => TokenKind::KwWhile,
        "for" => TokenKind::KwFor,
        "in" => TokenKind::KwIn,
        "parallel" => TokenKind::KwParallel,
        "nursery" => TokenKind::KwNursery,
        "spawn" => TokenKind::KwSpawn,
        "simulate" => TokenKind::KwSimulate,
        "defer" => TokenKind::KwDefer,
        "return" => TokenKind::KwReturn,
        "break" => TokenKind::KwBreak,
        "continue" => TokenKind::KwContinue,
        "assert" => TokenKind::KwAssert,
        "and" => TokenKind::KwAnd,
        "or" => TokenKind::KwOr,
        "not" => TokenKind::KwNot,
        "bit_and" => TokenKind::KwBitAnd,
        "bit_or" => TokenKind::KwBitOr,
        "bit_xor" => TokenKind::KwBitXor,
        "shl" => TokenKind::KwShl,
        "shr" => TokenKind::KwShr,
        "true" => TokenKind::KwTrue,
        "false" => TokenKind::KwFalse,
        "none" => TokenKind::KwNone,
        "ok" => TokenKind::KwOk,
        "err" => TokenKind::KwErr,
        "some" => TokenKind::KwSome,
        "rec" => TokenKind::KwRec,
        _ => TokenKind::Ident,
    }
}

/// Tokenizes `source` with Verid's deterministic 1-lookahead continuation rules.
pub fn lex_verid(source: &str, file: &str) -> Result<Vec<Token>, Diagnostic> {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut raw_tokens: Vec<Token> = Vec::new();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut paren_bracket_depth = 0usize;

    while i < n {
        let b = bytes[i];

        // Horizontal whitespace
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            col += 1;
            continue;
        }

        // Line comments `// ...`
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Newlines (suppressed inside `(...)` and `[...]`)
        if b == b'\n' {
            if paren_bracket_depth == 0 {
                raw_tokens.push(Token {
                    kind: TokenKind::Nl,
                    lexeme: "\\n".to_owned(),
                    line,
                    col,
                });
            }
            i += 1;
            line += 1;
            col = 1;
            continue;
        }

        // String literal `"..."`
        if b == b'"' {
            let start_col = col;
            let start = i;
            i += 1;
            col += 1;
            while i < n && bytes[i] != b'"' && bytes[i] != b'\n' {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    col += 2;
                } else {
                    let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                    col += 1;
                }
            }
            if i >= n || bytes[i] != b'"' {
                return Err(Diagnostic::new(
                    "E_LEX_UNTERMINATED",
                    Span::new(file, line, start_col),
                    "unterminated string literal",
                    "close string literal with '\"'",
                ));
            }
            i += 1;
            col += 1;
            raw_tokens.push(Token {
                kind: TokenKind::StrLit,
                lexeme: source[start..i].to_owned(),
                line,
                col: start_col,
            });
            continue;
        }

        // Character literal `'c'`
        if b == b'\'' {
            let start_col = col;
            let start = i;
            i += 1;
            col += 1;
            if i < n && bytes[i] == b'\\' {
                i += 2;
                col += 2;
            } else if i < n && bytes[i] != b'\n' {
                let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
                col += 1;
            }
            if i >= n || bytes[i] != b'\'' {
                return Err(Diagnostic::new(
                    "E_LEX_UNTERMINATED",
                    Span::new(file, line, start_col),
                    "unterminated character literal",
                    "close character literal with \"'\"",
                ));
            }
            i += 1;
            col += 1;
            raw_tokens.push(Token {
                kind: TokenKind::CharLit,
                lexeme: source[start..i].to_owned(),
                line,
                col: start_col,
            });
            continue;
        }

        // Numeric literals (hex `0x...` or decimal int/float with `_`)
        if b.is_ascii_digit() {
            let start_col = col;
            let start = i;
            let mut is_float = false;
            if b == b'0' && i + 1 < n && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                col += 2;
                let hex_start = i;
                while i < n && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
                if i == hex_start {
                    return Err(Diagnostic::new(
                        "E_LEX_NUMBER",
                        Span::new(file, line, start_col),
                        "empty hexadecimal integer literal",
                        "append hexadecimal digits after '0x'",
                    ));
                }
            } else {
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
                if i + 1 < n && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    col += 1;
                    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                        col += 1;
                    }
                }
            }
            raw_tokens.push(Token {
                kind: if is_float {
                    TokenKind::FloatLit
                } else {
                    TokenKind::IntLit
                },
                lexeme: source[start..i].to_owned(),
                line,
                col: start_col,
            });
            continue;
        }

        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start_col = col;
            let start = i;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let lex = &source[start..i];
            raw_tokens.push(Token {
                kind: classify_ident(lex),
                lexeme: lex.to_owned(),
                line,
                col: start_col,
            });
            continue;
        }

        // 3-char operator `..=`
        if source[i..].starts_with("..=") {
            raw_tokens.push(Token {
                kind: TokenKind::DotDotEq,
                lexeme: "..=".to_owned(),
                line,
                col,
            });
            i += 3;
            col += 3;
            continue;
        }

        // 2-char operators
        if i + 1 < n {
            let two = &source[i..i + 2];
            let opt_kind = match two {
                ":=" => Some(TokenKind::ColonEq),
                "<-" => Some(TokenKind::LeftArrow),
                "->" => Some(TokenKind::RightArrow),
                "|>" => Some(TokenKind::PipeGt),
                "??" => Some(TokenKind::QuestQuest),
                "?." => Some(TokenKind::QuestDot),
                ".." => Some(TokenKind::DotDot),
                "*%" => Some(TokenKind::StarPercent),
                "*|" => Some(TokenKind::StarPipe),
                "+%" => Some(TokenKind::PlusPercent),
                "-%" => Some(TokenKind::MinusPercent),
                "+|" => Some(TokenKind::PlusPipe),
                "-|" => Some(TokenKind::MinusPipe),
                "!=" => Some(TokenKind::BangEq),
                "<=" => Some(TokenKind::LtEq),
                ">=" => Some(TokenKind::GtEq),
                _ => None,
            };
            if let Some(kind) = opt_kind {
                raw_tokens.push(Token {
                    kind,
                    lexeme: two.to_owned(),
                    line,
                    col,
                });
                i += 2;
                col += 2;
                continue;
            }
        }

        // Single-char delimiters & operators
        let single_kind = match b {
            b'(' => {
                paren_bracket_depth += 1;
                Some(TokenKind::LParen)
            }
            b')' => {
                paren_bracket_depth = paren_bracket_depth.saturating_sub(1);
                Some(TokenKind::RParen)
            }
            b'[' => {
                paren_bracket_depth += 1;
                Some(TokenKind::LBracket)
            }
            b']' => {
                paren_bracket_depth = paren_bracket_depth.saturating_sub(1);
                Some(TokenKind::RBracket)
            }
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b'?' => Some(TokenKind::Quest),
            b'.' => Some(TokenKind::Dot),
            b'@' => Some(TokenKind::At),
            b'!' => Some(TokenKind::Bang),
            b'^' => Some(TokenKind::Caret),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'=' => Some(TokenKind::Eq),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            _ => None,
        };

        if let Some(kind) = single_kind {
            raw_tokens.push(Token {
                kind,
                lexeme: source[i..i + 1].to_owned(),
                line,
                col,
            });
            i += 1;
            col += 1;
            continue;
        }

        let bad_ch = source[i..].chars().next().unwrap_or('?');
        let fix = match bad_ch {
            ';' => "remove ';' (Verid uses deterministic newline termination)",
            '&' => "use 'and' for boolean logic or 'bit_and' for bitwise AND",
            '|' => "use 'or' for boolean logic, 'bit_or' for bitwise OR, or '|>' for pipeline",
            _ => "remove unexpected character",
        };
        return Err(Diagnostic::new(
            "E_LEX_CHAR",
            Span::new(file, line, col),
            format!("unexpected character '{bad_ch}'"),
            fix,
        ));
    }

    // Pass 1: Collapse leading NLs and NLs immediately following line-openers / separators.
    let mut collapsed: Vec<Token> = Vec::with_capacity(raw_tokens.len());
    for tok in raw_tokens {
        if tok.kind == TokenKind::Nl
            && collapsed
                .last()
                .is_none_or(|prev| prev.kind.suppresses_following_nl())
        {
            continue;
        }
        collapsed.push(tok);
    }

    // Pass 2: Drop any NL whose 1-token lookahead is a continuation token.
    let mut filtered: Vec<Token> = Vec::with_capacity(collapsed.len() + 2);
    for (idx, tok) in collapsed.iter().enumerate() {
        if tok.kind == TokenKind::Nl
            && idx + 1 < collapsed.len()
            && collapsed[idx + 1].kind.is_continuation_lookahead()
        {
            continue;
        }
        filtered.push(tok.clone());
    }

    if let Some(last) = filtered.last() {
        if last.kind != TokenKind::Nl {
            filtered.push(Token {
                kind: TokenKind::Nl,
                lexeme: "\\n".to_owned(),
                line: last.line,
                col: last.col + 1,
            });
        }
    }
    filtered.push(Token {
        kind: TokenKind::Eof,
        lexeme: String::new(),
        line,
        col,
    });
    Ok(filtered)
}

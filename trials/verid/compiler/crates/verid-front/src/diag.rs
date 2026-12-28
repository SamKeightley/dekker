//! Structured diagnostics, JSONL `--agent-diag` formatter, and `--hole-json` types.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

impl Span {
    #[must_use]
    pub fn new(file: impl Into<String>, line: u32, col: u32) -> Self {
        Self {
            file: file.into(),
            line,
            col,
        }
    }

    #[must_use]
    pub fn loc_string(&self) -> String {
        format!("{}:{}:{}", self.file, self.line, self.col)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub span: Span,
    pub msg: String,
    pub fix: String,
}

impl Diagnostic {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        span: Span,
        msg: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            span,
            msg: msg.into(),
            fix: fix.into(),
        }
    }

    /// Formats a single-line deterministic JSONL record for `--agent-diag`:
    /// `{"code":"...","loc":"file:line:col","msg":"...","fix":"..."}`
    #[must_use]
    pub fn to_agent_jsonl(&self) -> String {
        format!(
            "{{\"code\":\"{}\",\"loc\":\"{}\",\"msg\":\"{}\",\"fix\":\"{}\"}}",
            escape_json_str(&self.code),
            escape_json_str(&self.span.loc_string()),
            escape_json_str(&self.msg),
            escape_json_str(&self.fix),
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: [{}] {} (fix: {})",
            self.span.file, self.span.line, self.span.col, self.code, self.msg, self.fix
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoleInfo {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub kind: String,
    pub label: Option<String>,
    pub enclosing_fn: String,
    pub expected_type: String,
    pub active_capabilities: Vec<String>,
    pub contracts: Vec<String>,
    pub locals_in_scope: Vec<String>,
}

impl HoleInfo {
    #[must_use]
    pub fn to_json_object(&self) -> String {
        let label_json = match &self.label {
            Some(s) => format!("\"{}\"", escape_json_str(s)),
            None => "null".to_owned(),
        };
        let caps = format_json_str_array(&self.active_capabilities);
        let contracts = format_json_str_array(&self.contracts);
        let locals = format_json_str_array(&self.locals_in_scope);
        format!(
            "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"kind\":\"{}\",\"label\":{},\"enclosing_fn\":\"{}\",\"expected_type\":\"{}\",\"active_capabilities\":{},\"contracts\":{},\"locals_in_scope\":{}}}",
            escape_json_str(&self.file),
            self.line,
            self.col,
            escape_json_str(&self.kind),
            label_json,
            escape_json_str(&self.enclosing_fn),
            escape_json_str(&self.expected_type),
            caps,
            contracts,
            locals,
        )
    }
}

#[must_use]
pub fn format_holes_json(holes: &[HoleInfo]) -> String {
    let items: Vec<String> = holes.iter().map(HoleInfo::to_json_object).collect();
    format!("{{\"holes\":[{}]}}", items.join(","))
}

#[must_use]
pub fn format_json_str_array(items: &[String]) -> String {
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", escape_json_str(s)))
        .collect();
    format!("[{}]", quoted.join(","))
}

#[must_use]
pub fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

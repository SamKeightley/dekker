use std::fmt;

use crate::types::SourceDialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagCode {
    LinkForgery,
    BrandEscape,
    BrandMismatch,
    DeadPoolDeref,
    SecondClassEscape,
    AliasOverlap,
    ImmutMutation,
    UseAfterMove,
    UnitMismatch,
    CapEscalation,
    SecretBranch,
    IsrViolation,
}

impl DiagCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LinkForgery => "E_LINK_FORGERY",
            Self::BrandEscape => "E_BRAND_ESCAPE",
            Self::BrandMismatch => "E_BRAND_MISMATCH",
            Self::DeadPoolDeref => "E_DEAD_POOL_DEREF",
            Self::SecondClassEscape => "E_SECOND_CLASS_ESCAPE",
            Self::AliasOverlap => "E_ALIAS_OVERLAP",
            Self::ImmutMutation => "E_IMMUT_MUTATION",
            Self::UseAfterMove => "E_USE_AFTER_MOVE",
            Self::UnitMismatch => "E_UNIT_MISMATCH",
            Self::CapEscalation => "E_CAP_ESCALATION",
            Self::SecretBranch => "E_SECRET_BRANCH",
            Self::IsrViolation => "E_ISR_VIOLATION",
        }
    }

    pub const fn repair_hint(self) -> &'static str {
        match self {
            Self::LinkForgery => "mint handles via GenPool/SealedPool instead of raw integers",
            Self::BrandEscape => "confine branded handles within their lexical GenPoolScope/SealedPoolScope",
            Self::BrandMismatch => "pass each handle only to the pool matching its existential @G brand",
            Self::DeadPoolDeref => "dereference handles only while their branded pool is live in scope",
            Self::SecondClassEscape => "keep in/inout borrows and ScratchArena strictly in parameter position",
            Self::AliasOverlap => "pass disjoint syntactic access paths or non-overlapping column footprints",
            Self::ImmutMutation => "declare binding mutable or pass parameter as inout/iso with write footprint",
            Self::UseAfterMove => "consume affine iso values at most once outside loop bodies",
            Self::UnitMismatch => "align physical UnitVec dimensions before additive or relational operations",
            Self::CapEscalation => "grant required @tail capabilities in function using [...] and module ceiling",
            Self::SecretBranch => "replace secret-dependent branches/indices with CtEq/CtSelect or explicit DeclassifySecret",
            Self::IsrViolation => "keep @isr stack frame within max_stack_bytes and restrict effects to Mmio/Clock",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimaryDiag {
    pub code: DiagCode,
    pub fn_name: Option<String>,
    pub line: u32,
    pub message: String,
}

impl PrimaryDiag {
    pub fn new(code: DiagCode, fn_name: Option<&str>, line: u32, message: impl Into<String>) -> Self {
        Self {
            code,
            fn_name: fn_name.map(str::to_owned),
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for PrimaryDiag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(fn_name) = &self.fn_name {
            write!(
                f,
                "line {} (fn {}): [{}] {}",
                self.line,
                fn_name,
                self.code.as_str(),
                self.message
            )
        } else {
            write!(f, "line {}: [{}] {}", self.line, self.code.as_str(), self.message)
        }
    }
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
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

/// Formats diagnostics in deterministic `--agent-diag` JSONL format (zero external crates).
pub fn format_agent_diag_jsonl(
    diags: &[PrimaryDiag],
    module_name: &str,
    dialect: SourceDialect,
) -> String {
    let mut out = String::new();
    let esc_mod = escape_json_str(module_name);
    for d in diags {
        let fn_field = match &d.fn_name {
            Some(name) => format!("\"{}\"", escape_json_str(name)),
            None => "null".to_owned(),
        };
        out.push_str(&format!(
            "{{\"code\":\"{}\",\"dialect\":\"{}\",\"fn\":{},\"hint\":\"{}\",\"line\":{},\"message\":\"{}\",\"module\":\"{}\",\"severity\":\"error\"}}\n",
            d.code.as_str(),
            dialect.as_str(),
            fn_field,
            escape_json_str(d.code.repair_hint()),
            d.line,
            escape_json_str(&d.message),
            esc_mod,
        ));
    }
    out
}

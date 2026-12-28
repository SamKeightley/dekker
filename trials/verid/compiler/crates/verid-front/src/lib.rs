//! `verid-front`: Stateless 1-lookahead continuation lexer, O(N) LL(1) (`k = 1`)
//! recursive-descent parser, structured JSONL `--agent-diag` formatter, and `--hole-json` inspector.

#![forbid(unsafe_code)]

pub mod ast;
pub mod diag;
pub mod holes;
pub mod lexer;
pub mod parser;

pub use ast::Module;
pub use diag::{format_holes_json, Diagnostic, HoleInfo, Span};
pub use holes::collect_holes;
pub use lexer::{lex_verid, Token, TokenKind};
pub use parser::parse_module_str;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_diag_jsonl_escapes_special_chars() {
        let d = Diagnostic::new(
            "E_SYNTAX",
            Span::new("demo.vd", 7, 13),
            "unexpected \"=\" token\nin binding",
            "replace with ':='",
        );
        assert_eq!(
            d.to_agent_jsonl(),
            "{\"code\":\"E_SYNTAX\",\"loc\":\"demo.vd:7:13\",\"msg\":\"unexpected \\\"=\\\" token\\nin binding\",\"fix\":\"replace with ':='\"}"
        );
    }

    #[test]
    fn lex_rejects_c_semicolon_with_actionable_fix() {
        let err = lex_verid("module M\nlet x := 1;\n", "semi.vd").unwrap_err();
        assert_eq!(err.code, "E_LEX_CHAR");
        assert!(err.fix.contains("remove ';'"));
    }

    #[test]
    fn parse_imports_and_protocols_at_k1() {
        let src = r#"module Pkg.Core
import Std.Io
import Std.Math as M
import Std.Wire.{encode, decode}

pub protocol Door {
    initial state Closed {
        on open -> Open,
    }
    terminal state Open {}
}
"#;
        let m = parse_module_str(src, "door.vd").unwrap();
        assert_eq!(m.imports.len(), 3);
        assert_eq!(m.decls.len(), 1);
    }
}


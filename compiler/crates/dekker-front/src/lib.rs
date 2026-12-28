#![forbid(unsafe_code)]

//! Stage 0 frontend for the Dekker programming language (v0.2.0).
//!
//! Structured around flat, index-addressed arenas (`SymId`, `ExprId`, `StmtId`)
//! to mirror Dekker's own Struct-of-Arrays Memory Region model for Stage 1 self-hosting.

pub mod ast;
pub mod bck_lexer;
pub mod bck_parser;
pub mod diag;
pub mod lexer;
pub mod parser;

use std::path::Path;

/// Dispatches parsing by file extension: `.bck` uses the Clean C-Brace `k=1` `LL(1)`
/// frontend (`bck_parser`), while `.dk` (and all other paths) use the classic Dekker parser.
pub fn parse_module_for_path(
    path: &Path,
    source: &str,
    diags: &mut diag::DiagnosticBag,
) -> ast::Module {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("bck"))
    {
        bck_parser::parse_bck_module(source, diags)
    } else {
        parser::parse_module(source, diags)
    }
}

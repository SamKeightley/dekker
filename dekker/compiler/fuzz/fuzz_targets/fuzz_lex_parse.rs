#![no_main]

use dekker_front::{diag::DiagnosticBag, lexer::lex, parser::parse_module};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let source = String::from_utf8_lossy(data);
    let mut lex_diags = DiagnosticBag::new();
    let _ = lex(&source, &mut lex_diags);

    let mut parse_diags = DiagnosticBag::new();
    let _ = parse_module(&source, &mut parse_diags);
});

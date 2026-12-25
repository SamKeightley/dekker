#![no_main]

use dekker_dir::{check::typecheck_module, lower_to_dir};
use dekker_front::{diag::DiagnosticBag, parser::parse_module};
use dekker_smt::{verify_module, SolverBackend};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let source = String::from_utf8_lossy(data);
    let mut parse_diags = DiagnosticBag::new();
    let module = parse_module(&source, &mut parse_diags);

    let mut typecheck_diags = DiagnosticBag::new();
    typecheck_module(&module, &mut typecheck_diags);

    let mut lower_diags = DiagnosticBag::new();
    let dir = lower_to_dir(&module, &mut lower_diags);
    let _ = verify_module(&module, &dir, SolverBackend::Builtin);
});

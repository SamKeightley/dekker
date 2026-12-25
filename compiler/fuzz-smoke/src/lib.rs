#![forbid(unsafe_code)]

#[cfg(test)]
mod tests {
    use dekker_dir::{check::typecheck_module, fmt::format_source, lower_to_dir};
    use dekker_front::{diag::DiagnosticBag, lexer::lex, parser::parse_module};
    use dekker_smt::{verify_module, SolverBackend};

    const SEEDS: [&str; 8] = [
        include_str!("../../examples/ast_arena.dk"),
        include_str!("../../examples/compiler_core.dk"),
        include_str!("../../examples/ledger.dk"),
        include_str!("../../examples/native_x64.dk"),
        include_str!("../../examples/optional.dk"),
        include_str!("../../examples/pipeline_sim.dk"),
        include_str!("../../examples/telemetry.dk"),
        include_str!("../../examples/pkg_demo/src/main.dk"),
    ];

    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn exercise_bytes(bytes: &[u8], check_dir: bool, check_format: bool) {
        let source = String::from_utf8_lossy(bytes);
        let mut lex_diags = DiagnosticBag::new();
        let _ = lex(&source, &mut lex_diags);

        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(&source, &mut parse_diags);

        if check_dir {
            let mut typecheck_diags = DiagnosticBag::new();
            typecheck_module(&module, &mut typecheck_diags);

            let mut lower_diags = DiagnosticBag::new();
            let dir = lower_to_dir(&module, &mut lower_diags);
            let _ = verify_module(&module, &dir, SolverBackend::Builtin);
        }

        if check_format {
            if let Ok(formatted) = format_source(&source) {
                assert_eq!(
                    format_source(&formatted).expect("formatted source must remain valid"),
                    formatted
                );
            }
        }
    }

    #[test]
    fn deterministic_fuzz_smoke() {
        let mut state = 0x9e37_79b9_7f4a_7c15;
        for seed in SEEDS {
            exercise_bytes(seed.as_bytes(), true, true);
        }
        for iteration in 0..2_048 {
            let seed = SEEDS[iteration % SEEDS.len()];
            let mut mutated = seed.as_bytes().to_vec();
            let mutations = (next(&mut state) % 8 + 1) as usize;
            for _ in 0..mutations {
                let index = (next(&mut state) as usize) % mutated.len().max(1);
                let value = next(&mut state) as u8;
                if index == mutated.len() {
                    mutated.push(value);
                } else {
                    mutated[index] = value;
                }
            }
            exercise_bytes(&mutated, iteration % 512 == 0, iteration % 8 == 0);

            if iteration % 2 == 0 {
                let mut arbitrary = vec![0; (next(&mut state) % 256 + 1) as usize];
                for byte in &mut arbitrary {
                    *byte = next(&mut state) as u8;
                }
                exercise_bytes(&arbitrary, false, iteration % 32 == 0);
            }
        }
    }
}

#![forbid(unsafe_code)]

//! `dekker-smt` — Zero-dependency SMT-LIB2 Verification Condition Generator (VCGen)
//! and deterministic Stage 0 formal prover for Dekker v0.2.0.
//!
//! Generates standard `QF_BV` / `QF_LIA` SMT-LIB2 proof scripts for:
//! - Unsigned subtraction underflow freedom (`target -= value`)
//! - Unsigned addition overflow freedom (`target += value`)
//! - Explicit `ProvenTo<T>()` integer range obligations
//! - Column-sum conservation (`ensures(ok => r.Sum(Col) == old(r.Sum(Col)))`)
//! - Non-negative result postconditions (`ensures(result >= 0)`) on functions & interfaces
//! - Module policy & `static_proof(...)` verification in `claim` blocks
//!
//! Can verify natively via the built-in SMT-LIB2 solver (fail-closed on scripts
//! it does not understand) or delegate generated `.smt2` queries to an external
//! `z3` solver when present on `PATH`. `--solver=z3` never silently falls back
//! to the builtin checker.
//!
//! The builtin solver parses SMT-LIB2 s-expressions and decides:
//! - `QF_BV`: bit-blasting + deterministic CDCL for consts, `(_ BitVec n)`,
//!   `bvadd`/`bvsub`/`bvmul`, unsigned comparisons, `=`, Boolean connectives,
//!   and `zero_extend` (used by generated overflow queries)
//! - `QF_LIA`: linear integer arithmetic with `+`/`-`/`*` (constant factors),
//!   comparisons, `=`, and Boolean connectives
//! - `QF_UF`: ground uninterpreted functions/sorts with equality and Boolean
//!   combinations, plus `QF_BOOL` Boolean formulas
//!
//! Unsupported constructs return `Unknown`, which is never treated as proven.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::io::Write as IoWrite;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use dekker_dir::comptime::ConstValue;
use dekker_dir::refinement::{
    effective_payload_refinement_predicates, effective_refinement_predicates, unwrap_alias_type_ref,
};
use dekker_dir::sha256::sha256_hex;
use dekker_dir::DirModule;
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, ContractClause, ContractKind, Expr, ExprId, FnBody, FnDecl,
    Module, ParamDecl, ParamMode, Stmt, StmtId, TypeRef, UnaryOp,
};
use dekker_front::diag::json_escape;

pub mod budget;
pub mod concolic;
pub mod counterexample;
pub mod crdt_vc;
mod max_ulp;
mod proof_cache;
mod proofs;
mod refinement;
mod silicon_vc;
pub mod solver;
pub mod ssa_cfg;
pub mod superopt;
pub mod tier0_bounds;
pub mod vc_kinds;
pub mod wp_vcgen;

pub use proof_cache::{clear_memory_cache, enable_default_disk_cache};
pub use proofs::{
    compute_proof_merkle_roots, emit_verified_proofs_json, emit_verified_proofs_json_with_deps,
};
pub use tier0_bounds::check_module_tier0_wire_bounds;

#[cfg(test)]
use solver::bv_lia::interpret_smt2;
use solver::bv_lia::{interpret_smt2_with_model_deadline, SmtAnswer};

/// Injectable external SMT-LIB2 solver callback (e.g., host `z3` process or test double).
/// Returns `Some((true, None))` for `unsat`, `Some((false, model))` for `sat`,
/// or `None` if unavailable/failed.
pub type ExternalZ3Fn = dyn Fn(&str) -> Option<(bool, Option<String>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverBackend {
    Auto,
    Builtin,
    Z3,
}

/// Resolved solver selection after probing for `z3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SolverMode {
    Builtin,
    Z3,
    /// `--solver=z3` was requested but `z3` could not be invoked.
    Z3Missing,
    /// `--solver=auto` found z3; fall back to builtin if invocation fails.
    AutoZ3,
}

#[derive(Clone, Copy)]
pub(crate) struct SolverCtx<'a> {
    pub(crate) mode: SolverMode,
    pub(crate) z3_runner: Option<&'a ExternalZ3Fn>,
    pub(crate) max_solver_ms: Option<u32>,
}

thread_local! {
    static Z3_SOLVER_MS: Cell<Option<u32>> = const { Cell::new(None) };
}

pub(crate) fn fuel_exhausted_message(max_solver_ms: u32) -> String {
    format!("solver fuel exhausted (MaxSolverMs = {max_solver_ms})")
}

pub(crate) fn interpret_smt2_limited(
    script: &str,
    max_solver_ms: Option<u32>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>, bool) {
    let Some(limit) = max_solver_ms else {
        let (answer, model) = interpret_smt2_with_model_deadline(script, None);
        return (answer, model, false);
    };
    if limit == 0 {
        return (SmtAnswer::Unknown, None, true);
    }
    let deadline = Instant::now() + Duration::from_millis(u64::from(limit));
    let (answer, model) = interpret_smt2_with_model_deadline(script, Some(deadline));
    let timed_out = matches!(answer, SmtAnswer::Unknown) && Instant::now() >= deadline;
    (answer, model, timed_out)
}

pub(crate) fn call_z3_limited(solver: SolverCtx<'_>, smt2: &str) -> Option<(bool, Option<String>)> {
    let run = solver.z3_runner?;
    if solver.max_solver_ms == Some(0) {
        return None;
    }
    Z3_SOLVER_MS.with(|cell| cell.set(solver.max_solver_ms));
    let result = run(smt2);
    Z3_SOLVER_MS.with(|cell| cell.set(None));
    result
}

fn solver_mode_tag(mode: SolverMode) -> &'static str {
    match mode {
        SolverMode::Builtin => "builtin",
        SolverMode::Z3 => "z3",
        SolverMode::Z3Missing => "z3-missing",
        SolverMode::AutoZ3 => "auto-z3",
    }
}

impl<'a> SolverCtx<'a> {
    #[cfg(test)]
    const fn builtin() -> Self {
        Self {
            mode: SolverMode::Builtin,
            z3_runner: None,
            max_solver_ms: None,
        }
    }

    #[cfg(test)]
    const fn z3_missing() -> Self {
        Self {
            mode: SolverMode::Z3Missing,
            z3_runner: None,
            max_solver_ms: None,
        }
    }
}

/// Two-speed verification policy:
/// - `Dev`: fast local checks; unproved arithmetic downgrades to `CheckedTrap`
///   (protected by deterministic 1-cycle runtime traps) so dev iteration never stalls.
/// - `Release`: strict formal proof certification; all arithmetic guards and contracts must prove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    Dev,
    Release,
}

impl VerifyMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Release => "release",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofStatus {
    Proven,
    CheckedTrap,
    Failed,
    Unimplemented,
}

impl ProofStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proven => "PROVEN",
            Self::CheckedTrap => "CHECKED_TRAP",
            Self::Failed => "FAILED",
            Self::Unimplemented => "UNIMPLEMENTED",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProofObligation {
    pub id: String,
    pub subject: String,
    pub kind: String,
    pub description: String,
    pub smt2_script: String,
    pub smt2_sha256: String,
    pub status: ProofStatus,
    pub solver: String,
    pub counterexample: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VerificationReport {
    pub namespace: String,
    pub ast_sha256: String,
    pub mode: VerifyMode,
    pub obligations: Vec<ProofObligation>,
    /// Number of function proofs reused from the AST-hash proof cache.
    pub cache_hits: usize,
    /// Number of module-level passes reused from the AST-hash proof cache.
    pub module_cache_hits: usize,
    /// Proof-unlocked trap elisions, division strength reductions, and certified rewrites (`P3.5`).
    pub proven_ops: dekker_dir::proven_ops::ProvenOps,
}

impl VerificationReport {
    pub fn has_failures(&self) -> bool {
        self.obligations
            .iter()
            .any(|o| o.status == ProofStatus::Failed)
    }

    pub fn has_unimplemented(&self) -> bool {
        self.obligations
            .iter()
            .any(|o| o.status == ProofStatus::Unimplemented)
    }

    pub fn has_checked_traps(&self) -> bool {
        self.obligations
            .iter()
            .any(|o| o.status == ProofStatus::CheckedTrap)
    }

    pub fn overall_status(&self) -> &'static str {
        if self.has_failures() {
            "FAILED"
        } else if self.has_unimplemented() {
            "PARTIAL"
        } else if self.has_checked_traps() {
            "DEV_TRAPPED"
        } else {
            "VERIFIED"
        }
    }

    pub fn to_human(&self, filename: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "=== Dekker SMT Verification Report (`{}` | {}) ===",
            filename, self.namespace
        );
        for ob in &self.obligations {
            let _ = writeln!(
                out,
                "  [{}] {} ({} :: {}) — {} [{}]",
                ob.status.as_str(),
                ob.id,
                ob.subject,
                ob.kind,
                ob.description,
                ob.solver
            );
            if let Some(cex) = &ob.counterexample {
                let _ = writeln!(out, "      counterexample: {}", cex);
            }
        }
        let proven = self
            .obligations
            .iter()
            .filter(|o| o.status == ProofStatus::Proven)
            .count();
        let failed = self
            .obligations
            .iter()
            .filter(|o| o.status == ProofStatus::Failed)
            .count();
        let trapped = self
            .obligations
            .iter()
            .filter(|o| o.status == ProofStatus::CheckedTrap)
            .count();
        let unimpl = self
            .obligations
            .iter()
            .filter(|o| o.status == ProofStatus::Unimplemented)
            .count();
        if self.cache_hits > 0 {
            let _ = writeln!(
                out,
                "Proof cache: {} function proof(s) reused",
                self.cache_hits
            );
        }
        if self.module_cache_hits > 0 {
            let _ = writeln!(
                out,
                "Proof cache: {} module-level pass(es) reused",
                self.module_cache_hits
            );
        }
        let _ = writeln!(
            out,
            "Status: {} [mode={}] ({} proven, {} trapped, {} failed, {} unimplemented) | ast_sha256={}",
            self.overall_status(),
            self.mode.as_str(),
            proven,
            trapped,
            failed,
            unimpl,
            &self.ast_sha256[..16]
        );
        out
    }

    pub fn to_json(&self, filename: &str) -> String {
        let mut out = String::new();
        out.push_str("{\n");
        out.push_str("  \"schema_version\": \"dekker.smt/0.1\",\n");
        out.push_str("  \"compiler_version\": \"0.2.0\",\n");
        let _ = writeln!(out, "  \"file\": \"{}\",", json_escape(filename));
        let _ = writeln!(
            out,
            "  \"namespace\": \"{}\",",
            json_escape(&self.namespace)
        );
        let _ = writeln!(out, "  \"canonical_ast_sha256\": \"{}\",", self.ast_sha256);
        let _ = writeln!(out, "  \"mode\": \"{}\",", self.mode.as_str());
        let _ = writeln!(out, "  \"status\": \"{}\",", self.overall_status());
        let _ = writeln!(out, "  \"cache_hits\": {},", self.cache_hits);
        let _ = writeln!(out, "  \"module_cache_hits\": {},", self.module_cache_hits);
        out.push_str("  \"obligations\": [");
        if !self.obligations.is_empty() {
            out.push('\n');
        }
        for (idx, ob) in self.obligations.iter().enumerate() {
            out.push_str("    {\n");
            let _ = writeln!(out, "      \"id\": \"{}\",", json_escape(&ob.id));
            let _ = writeln!(out, "      \"subject\": \"{}\",", json_escape(&ob.subject));
            let _ = writeln!(out, "      \"kind\": \"{}\",", json_escape(&ob.kind));
            let _ = writeln!(
                out,
                "      \"description\": \"{}\",",
                json_escape(&ob.description)
            );
            let _ = writeln!(out, "      \"status\": \"{}\",", ob.status.as_str());
            let _ = writeln!(out, "      \"solver\": \"{}\",", json_escape(&ob.solver));
            let _ = writeln!(out, "      \"smt2_sha256\": \"{}\",", ob.smt2_sha256);
            match &ob.counterexample {
                Some(cex) => {
                    let _ = writeln!(out, "      \"counterexample\": \"{}\"", json_escape(cex));
                }
                None => out.push_str("      \"counterexample\": null\n"),
            }
            if idx + 1 < self.obligations.len() {
                out.push_str("    },\n");
            } else {
                out.push_str("    }\n");
            }
        }
        if !self.obligations.is_empty() {
            out.push_str("  ]\n");
        } else {
            out.push_str("]\n");
        }
        out.push_str("}\n");
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GuardFact {
    /// Dominating guard proved `lhs >= rhs` (unsigned subtraction is underflow-free).
    Ge(String, String),
    /// Dominating guard proved `lhs <= MAX - rhs` (unsigned addition is overflow-free).
    AddSafe(String, String),
}

/// Runs formal SMT VCGen and verification over all functions, interface implementations,
/// and `claim` blocks in `module`.
pub fn verify_module(
    module: &Module,
    dir: &DirModule,
    backend: SolverBackend,
) -> VerificationReport {
    verify_module_with_mode(module, dir, backend, VerifyMode::Release)
}

/// Runs formal SMT VCGen and verification in `Dev` (fast local checks + runtime traps)
/// or `Release` (strict SMT proof certification) mode.
pub fn verify_module_with_mode(
    module: &Module,
    dir: &DirModule,
    backend: SolverBackend,
    mode: VerifyMode,
) -> VerificationReport {
    let runner: Option<&ExternalZ3Fn> = match backend {
        SolverBackend::Builtin => None,
        SolverBackend::Z3 | SolverBackend::Auto => {
            if is_z3_available() {
                Some(&invoke_z3)
            } else {
                None
            }
        }
    };
    verify_module_internal(module, dir, backend, mode, runner, true)
}

/// Runs formal SMT VCGen and verification using an optional injected external solver
/// runner instead of invoking the host `z3` binary directly.
pub fn verify_module_with_external_solver(
    module: &Module,
    dir: &DirModule,
    backend: SolverBackend,
    mode: VerifyMode,
    z3_runner: Option<&ExternalZ3Fn>,
) -> VerificationReport {
    verify_module_internal(module, dir, backend, mode, z3_runner, false)
}

fn verify_module_internal(
    module: &Module,
    dir: &DirModule,
    backend: SolverBackend,
    mode: VerifyMode,
    z3_runner: Option<&ExternalZ3Fn>,
    use_cache: bool,
) -> VerificationReport {
    let module = dir.mono_module.as_ref().unwrap_or(module);
    let solver_mode = match backend {
        SolverBackend::Builtin => SolverMode::Builtin,
        SolverBackend::Z3 => {
            if z3_runner.is_some() {
                SolverMode::Z3
            } else {
                SolverMode::Z3Missing
            }
        }
        // Auto may fall back to the builtin checker when z3 is absent.
        SolverBackend::Auto => {
            if z3_runner.is_some() {
                SolverMode::AutoZ3
            } else {
                SolverMode::Builtin
            }
        }
    };
    let solver = SolverCtx {
        mode: solver_mode,
        z3_runner,
        max_solver_ms: dir.policy.max_solver_ms,
    };

    let mut obligations: Vec<ProofObligation> = Vec::new();
    let mut fn_proven: BTreeMap<String, bool> = BTreeMap::new();
    let mut cache_hits = 0usize;
    let mut module_cache_hits = 0usize;

    budget::verify_memory_budgets(module, dir, solver, mode, &mut obligations);

    // 0. Verify module constants with refinement types (`const NonZeroU64 X = ...;`)
    replay_or_run_module_pass(
        use_cache,
        proof_cache::module_pass_cache_key(
            module,
            dir,
            "refinement_const",
            backend,
            mode,
            solver_mode_tag(solver.mode),
            None,
        ),
        &mut obligations,
        &mut module_cache_hits,
        |obligations| {
            let empty_ref_env = refinement::RefinementEnv::default();
            for c in &module.consts {
                refinement::check_typed_value_refinements(
                    &c.name,
                    "refinement_const",
                    &format!("constant `{}`", c.name),
                    &c.ty,
                    c.init,
                    &module.arena,
                    module,
                    &empty_ref_env,
                    dir,
                    solver,
                    mode,
                    obligations,
                );
            }
        },
    );

    // Precompute module call graph & SCCs once for mutual-recursion `decreases(...)` checks,
    // and precompute the module proof interface hash once instead of per-function (O(F) vs O(F^2)).
    let call_graph = build_module_call_graph(module, dir);
    let interface_sha = if use_cache {
        dekker_dir::canonical_proof_interface_sha256(module, dir)
    } else {
        String::new()
    };

    // 1. Verify every function's arithmetic guards & contracts
    for func in &module.functions {
        let start_len = obligations.len();
        if use_cache {
            let cache_key = proof_cache::function_cache_key(
                module,
                &interface_sha,
                func,
                &func.name,
                backend,
                mode,
                solver_mode_tag(solver.mode),
            );
            if let Some(cached) = proof_cache::lookup(&cache_key) {
                proof_cache::replay(&mut obligations, cached);
                cache_hits += 1;
            } else {
                verify_function_with_call_graph(
                    func,
                    &func.name,
                    None,
                    Some(&call_graph),
                    module,
                    dir,
                    solver,
                    mode,
                    &mut obligations,
                );
                proof_cache::store(cache_key, &obligations[start_len..]);
            }
        } else {
            verify_function_with_call_graph(
                func,
                &func.name,
                None,
                Some(&call_graph),
                module,
                dir,
                solver,
                mode,
                &mut obligations,
            );
        }
        let any_bad = obligations[start_len..]
            .iter()
            .any(|o| !matches!(o.status, ProofStatus::Proven));
        fn_proven.insert(
            func.name.clone(),
            !any_bad && (!matches!(func.body, FnBody::Todo) || is_dmeta_verified_extern(func)),
        );
    }

    // 2. Verify static `implement Interface for Type` methods: walk bodies and
    //    check interface contracts. Method bodies were previously invisible.
    for imp in &module.implements {
        for method in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, method.name);
            let start_len = obligations.len();
            if use_cache {
                let cache_key = proof_cache::function_cache_key(
                    module,
                    &interface_sha,
                    method,
                    &subject,
                    backend,
                    mode,
                    solver_mode_tag(solver.mode),
                );
                if let Some(cached) = proof_cache::lookup(&cache_key) {
                    proof_cache::replay(&mut obligations, cached);
                    cache_hits += 1;
                } else {
                    verify_function_with_call_graph(
                        method,
                        &subject,
                        Some(imp.target_ty.as_str()),
                        Some(&call_graph),
                        module,
                        dir,
                        solver,
                        mode,
                        &mut obligations,
                    );
                    proof_cache::store(cache_key, &obligations[start_len..]);
                }
            } else {
                verify_function_with_call_graph(
                    method,
                    &subject,
                    Some(imp.target_ty.as_str()),
                    Some(&call_graph),
                    module,
                    dir,
                    solver,
                    mode,
                    &mut obligations,
                );
            }
            let any_bad = obligations[start_len..]
                .iter()
                .any(|o| !matches!(o.status, ProofStatus::Proven));
            fn_proven.insert(subject, !any_bad && !matches!(method.body, FnBody::Todo));
        }
        if let Some(&i_idx) = dir.interface_index.get(&imp.interface_name) {
            let iface = &module.interfaces[i_idx];
            for sig in &iface.methods {
                for contract in &sig.contracts {
                    if contract.kind == ContractKind::Ensures
                        && contract.expr_text.replace(' ', "") == "result>=0"
                    {
                        let subject = format!("{}.{}", imp.target_ty, sig.name);
                        verify_non_negative_result(
                            &subject,
                            &sig.ret_ty.name,
                            solver,
                            &mut obligations,
                        );
                    } else if contract.kind == ContractKind::Ensures {
                        let subject = format!("{}.{}", imp.target_ty, sig.name);
                        push_unknown_contract(
                            &mut obligations,
                            &subject,
                            "ensures",
                            &contract.expr_text,
                            solver,
                        );
                    } else if contract.kind == ContractKind::Requires {
                        let subject = format!("{}.{}", imp.target_ty, sig.name);
                        verify_requires_clause(
                            &subject,
                            &sig.params,
                            contract.expr,
                            &contract.expr_text,
                            module,
                            dir,
                            solver,
                            &mut obligations,
                        );
                    } else if contract.kind == ContractKind::Invariant {
                        let subject = format!("{}.{}", imp.target_ty, sig.name);
                        push_unknown_contract(
                            &mut obligations,
                            &subject,
                            "invariant",
                            &contract.expr_text,
                            solver,
                        );
                    } else if contract.kind == ContractKind::Decreases {
                        let subject = format!("{}.{}", imp.target_ty, sig.name);
                        push_unknown_contract(
                            &mut obligations,
                            &subject,
                            "decreases",
                            &contract.expr_text,
                            solver,
                        );
                    }
                }
            }
        }
    }

    // 2b. Verify P2.7 M8 pipeline physical page overlays & F17 schema migrations
    replay_or_run_module_pass(
        use_cache,
        proof_cache::module_pass_cache_key(
            module,
            dir,
            "silicon",
            backend,
            mode,
            solver_mode_tag(solver.mode),
            None,
        ),
        &mut obligations,
        &mut module_cache_hits,
        |obligations| {
            silicon_vc::verify_pipeline_overlays(dir, solver, obligations);
            silicon_vc::verify_migrations(module, dir, solver, obligations);
        },
    );

    // 2c. Verify P2.9 F22 CRDT join-semilattice laws (`lattice` join functions & `[Replicated]` columns)
    let crdt_start = obligations.len();
    let crdt_replayed = replay_or_run_module_pass(
        use_cache,
        proof_cache::module_pass_cache_key(
            module,
            dir,
            "crdt",
            backend,
            mode,
            solver_mode_tag(solver.mode),
            None,
        ),
        &mut obligations,
        &mut module_cache_hits,
        |obligations| {
            crdt_vc::verify_crdt_lattices(module, dir, solver, mode, &mut fn_proven, obligations);
        },
    );
    if crdt_replayed {
        restore_crdt_fn_proven(module, dir, &obligations[crdt_start..], &mut fn_proven);
    }

    // 2d. Discharge compositional `requires(...)` obligations when every in-module call site
    //     has a proven SSA WP `call_requires` VC reachable from at least one caller whose own
    //     preconditions are already proven (well-founded fixed point; uncalled cycles stay failed).
    reconcile_compositional_call_requires(module, dir, &mut obligations, &mut fn_proven);

    // 3. Verify `claim` blocks (`verify policy(...)`, `verify static_proof(...)`,
    //    `verify equivalence(...)`) and `.bck` `verify { check equivalence(...) }` blocks.
    replay_or_run_module_pass(
        use_cache,
        proof_cache::module_pass_cache_key(
            module,
            dir,
            "claims",
            backend,
            mode,
            solver_mode_tag(solver.mode),
            Some(&fn_proven),
        ),
        &mut obligations,
        &mut module_cache_hits,
        |obligations| {
            verify_claim_blocks(module, dir, solver, &fn_proven, obligations);
            superopt::verify_bck_equivalence_blocks(module, dir, solver, obligations);
        },
    );

    let mut proven_ops = dekker_dir::proven_ops::ProvenOps::default();
    superopt::harvest_proven_ops_and_superopt(
        module,
        dir,
        solver,
        mode,
        &obligations,
        &mut proven_ops,
    );

    VerificationReport {
        namespace: dir.namespace.clone(),
        ast_sha256: dir.ast_sha256.clone(),
        mode,
        obligations,
        cache_hits,
        module_cache_hits,
        proven_ops,
    }
}

#[allow(clippy::too_many_arguments)]
fn count_call_sites_in_expr(
    eid: ExprId,
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    arena: &AstArena,
    dir: &DirModule,
    count: &mut usize,
    has_escaped_fn_ref: &mut bool,
) {
    match arena.expr(eid) {
        Expr::Call { callee, args } => {
            if call_matches_subject(*callee, subject, cur_self_ty, ptypes, arena, dir) {
                *count += 1;
            } else {
                count_call_sites_in_expr(
                    *callee,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            for &a in args {
                count_call_sites_in_expr(
                    a,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
        }
        Expr::Ident(sym) if !subject.contains('.') && arena.text.resolve(*sym) == subject => {
            *has_escaped_fn_ref = true;
        }
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => count_call_sites_in_expr(
                *e,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            ),
            dekker_front::ast::LambdaBody::Block(stmts) => count_call_sites_in_stmts(
                stmts,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            ),
        },
        Expr::Grouped(e)
        | Expr::Field { base: e, .. }
        | Expr::OptionalField { base: e, .. }
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e)
        | Expr::NumericConversion { receiver: e, .. }
        | Expr::IsPattern { scrutinee: e, .. } => count_call_sites_in_expr(
            *e,
            subject,
            cur_self_ty,
            ptypes,
            arena,
            dir,
            count,
            has_escaped_fn_ref,
        ),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            count_call_sites_in_expr(
                *lhs,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            );
            count_call_sites_in_expr(
                *rhs,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            );
        }
        Expr::BitSlice { base, hi, lo } => {
            for &e in &[*base, *hi, *lo] {
                count_call_sites_in_expr(
                    e,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, fe) in fields {
                count_call_sites_in_expr(
                    fe,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
        }
        Expr::Switch { scrutinee, arms } => {
            count_call_sites_in_expr(
                *scrutinee,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            );
            for arm in arms {
                count_call_sites_in_expr(
                    arm.value,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    count_call_sites_in_expr(
                        *e,
                        subject,
                        cur_self_ty,
                        ptypes,
                        arena,
                        dir,
                        count,
                        has_escaped_fn_ref,
                    );
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn count_call_sites_in_stmts(
    stmts: &[StmtId],
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    arena: &AstArena,
    dir: &DirModule,
    count: &mut usize,
    has_escaped_fn_ref: &mut bool,
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => count_call_sites_in_expr(
                *init,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            ),
            Stmt::Assign { target, value, .. } => {
                count_call_sites_in_expr(
                    *target,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_expr(
                    *value,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => count_call_sites_in_expr(
                *e,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            ),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                count_call_sites_in_expr(
                    *cond,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    then_body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    else_body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::While { cond, body } => {
                count_call_sites_in_expr(
                    *cond,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    count_call_sites_in_stmts(
                        &[*i],
                        subject,
                        cur_self_ty,
                        ptypes,
                        arena,
                        dir,
                        count,
                        has_escaped_fn_ref,
                    );
                }
                if let Some(c) = cond {
                    count_call_sites_in_expr(
                        *c,
                        subject,
                        cur_self_ty,
                        ptypes,
                        arena,
                        dir,
                        count,
                        has_escaped_fn_ref,
                    );
                }
                if let Some(s) = step {
                    count_call_sites_in_stmts(
                        &[*s],
                        subject,
                        cur_self_ty,
                        ptypes,
                        arena,
                        dir,
                        count,
                        has_escaped_fn_ref,
                    );
                }
                count_call_sites_in_stmts(
                    body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                count_call_sites_in_expr(
                    *start,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_expr(
                    *end,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                count_call_sites_in_expr(
                    *init,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                count_call_sites_in_stmts(
                    else_body,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                count_call_sites_in_expr(
                    *scrutinee,
                    subject,
                    cur_self_ty,
                    ptypes,
                    arena,
                    dir,
                    count,
                    has_escaped_fn_ref,
                );
                for arm in arms {
                    count_call_sites_in_stmts(
                        &arm.body,
                        subject,
                        cur_self_ty,
                        ptypes,
                        arena,
                        dir,
                        count,
                        has_escaped_fn_ref,
                    );
                }
            }
            Stmt::Foreach { body, .. }
            | Stmt::Parallel(body)
            | Stmt::Snapshot { body, .. }
            | Stmt::Defer { body } => count_call_sites_in_stmts(
                body,
                subject,
                cur_self_ty,
                ptypes,
                arena,
                dir,
                count,
                has_escaped_fn_ref,
            ),
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn count_all_ast_call_sites(module: &Module, dir: &DirModule, subject: &str) -> (usize, bool) {
    let mut count = 0usize;
    let mut escaped = false;
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        let FnBody::Block(stmts) = &func.body else {
            continue;
        };
        let mut ptypes = param_type_map(&func.params, dir);
        collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
        count_call_sites_in_stmts(
            stmts,
            subject,
            None,
            &ptypes,
            &module.arena,
            dir,
            &mut count,
            &mut escaped,
        );
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let FnBody::Block(stmts) = &method.body else {
                continue;
            };
            let mut ptypes = param_type_map(&method.params, dir);
            collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
            count_call_sites_in_stmts(
                stmts,
                subject,
                Some(imp.target_ty.as_str()),
                &ptypes,
                &module.arena,
                dir,
                &mut count,
                &mut escaped,
            );
        }
    }
    for pipe in &module.pipelines {
        let mut ptypes = param_type_map(&pipe.params, dir);
        collect_local_var_types(&pipe.steps, &module.arena, dir, &mut ptypes);
        count_call_sites_in_stmts(
            &pipe.steps,
            subject,
            None,
            &ptypes,
            &module.arena,
            dir,
            &mut count,
            &mut escaped,
        );
    }
    let empty_ptypes = BTreeMap::new();
    for ver in &module.verifies {
        count_call_sites_in_stmts(
            &ver.body,
            subject,
            None,
            &empty_ptypes,
            &module.arena,
            dir,
            &mut count,
            &mut escaped,
        );
    }
    count_call_sites_in_stmts(
        &module.top_stmts,
        subject,
        None,
        &empty_ptypes,
        &module.arena,
        dir,
        &mut count,
        &mut escaped,
    );
    (count, escaped)
}

fn reconcile_compositional_call_requires(
    module: &Module,
    dir: &DirModule,
    obligations: &mut [ProofObligation],
    fn_proven: &mut BTreeMap<String, bool>,
) {
    let mut call_sites_by_key: BTreeMap<String, Vec<(String, ProofStatus)>> = BTreeMap::new();
    for ob in obligations.iter() {
        if ob.kind == "call_requires" {
            if let Some(inner) = ob
                .description
                .strip_prefix("SSA WP check `")
                .and_then(|s| s.strip_suffix('`'))
            {
                call_sites_by_key
                    .entry(inner.to_string())
                    .or_default()
                    .push((ob.subject.clone(), ob.status));
            }
        }
    }
    if call_sites_by_key.is_empty() {
        return;
    }

    let mut ast_counts: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    let mut upgraded_subjects: BTreeSet<String> = BTreeSet::new();
    loop {
        let unproven_requires: BTreeSet<String> = obligations
            .iter()
            .filter(|o| o.kind == "requires" && o.status != ProofStatus::Proven)
            .map(|o| o.subject.clone())
            .collect();
        let mut changed = false;
        for ob in obligations.iter_mut() {
            if ob.kind != "requires" || ob.status != ProofStatus::Failed {
                continue;
            }
            let key = format!("{} {}", ob.subject, ob.description);
            let Some(sites) = call_sites_by_key.get(&key) else {
                continue;
            };
            let (total_ast_sites, escaped_fn_ref) = *ast_counts
                .entry(ob.subject.clone())
                .or_insert_with(|| count_all_ast_call_sites(module, dir, &ob.subject));
            let all_sites_covered_and_proven = !escaped_fn_ref
                && total_ast_sites > 0
                && sites.len() == total_ast_sites
                && sites.iter().all(|(_, st)| *st == ProofStatus::Proven);
            let has_well_founded_caller = sites
                .iter()
                .any(|(caller, _)| !unproven_requires.contains(caller));
            if all_sites_covered_and_proven && has_well_founded_caller {
                ob.status = ProofStatus::Proven;
                ob.counterexample = None;
                upgraded_subjects.insert(ob.subject.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for subj in upgraded_subjects {
        let all_ok = obligations
            .iter()
            .filter(|o| o.subject == subj && !o.kind.ends_with("_claim"))
            .all(|o| o.status == ProofStatus::Proven);
        fn_proven.insert(subj, all_ok);
    }
}

fn replay_or_run_module_pass(
    use_cache: bool,
    key: String,
    obligations: &mut Vec<ProofObligation>,
    module_cache_hits: &mut usize,
    run: impl FnOnce(&mut Vec<ProofObligation>),
) -> bool {
    if use_cache {
        if let Some(cached) = proof_cache::lookup(&key) {
            proof_cache::replay(obligations, cached);
            *module_cache_hits += 1;
            return true;
        }
    }
    let start = obligations.len();
    run(obligations);
    if use_cache {
        proof_cache::store(key, &obligations[start..]);
    }
    false
}

fn restore_crdt_fn_proven(
    module: &Module,
    dir: &DirModule,
    replayed: &[ProofObligation],
    fn_proven: &mut BTreeMap<String, bool>,
) {
    for lat in &module.lattices {
        if matches!(lat.body, FnBody::Todo) {
            fn_proven.insert(lat.name.clone(), false);
            continue;
        }
        let any_bad = replayed
            .iter()
            .filter(|o| o.subject == lat.name)
            .any(|o| !matches!(o.status, ProofStatus::Proven));
        fn_proven.insert(lat.name.clone(), !any_bad);
    }
    for region in &dir.regions {
        if !region.is_replicated {
            continue;
        }
        let prefix = format!("{}.", region.name);
        let region_ok = !replayed
            .iter()
            .any(|o| o.subject.starts_with(&prefix) && !matches!(o.status, ProofStatus::Proven));
        fn_proven.entry(region.name.clone()).or_insert(region_ok);
    }
}

fn verify_claim_blocks(
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    fn_proven: &BTreeMap<String, bool>,
    obligations: &mut Vec<ProofObligation>,
) {
    for cl in &module.claims {
        for v in &cl.verifies {
            match v.kind.as_str() {
                "policy" => {
                    verify_policy_claim(&cl.description, &v.args, dir, solver, obligations);
                }
                "static_proof" => {
                    let target = v.args.trim();
                    let ok = fn_proven.get(target).copied().unwrap_or(false);
                    let is_todo = module
                        .functions
                        .iter()
                        .chain(module.lattices.iter())
                        .any(|f| {
                            f.name == target
                                && matches!(f.body, FnBody::Todo)
                                && !is_dmeta_verified_extern(f)
                        });
                    let smt2 = format!(
                        "; Dekker Claim: {}\n; verify static_proof({})\n(set-logic QF_UF)\n(declare-const all_vcs_proven Bool)\n(assert (= all_vcs_proven {}))\n(assert (not all_vcs_proven))\n(check-sat)\n",
                        sanitize_smt_comment(&cl.description),
                        sanitize_smt_comment(target),
                        if ok { "true" } else { "false" }
                    );
                    let cex = if is_todo || ok {
                        None
                    } else {
                        Some(format!(
                            "function {} has one or more unverified SMT obligations",
                            target
                        ))
                    };
                    if is_todo {
                        push_obligation(
                            obligations,
                            target.to_string(),
                            "static_proof_claim".to_string(),
                            cl.description.clone(),
                            smt2,
                            ProofStatus::Unimplemented,
                            "dekker_smt_builtin".to_string(),
                            None,
                        );
                    } else {
                        let (status, solver_name, solved_cex) =
                            solve_or_builtin(&smt2, ok, solver, || {
                                cex.clone().unwrap_or_else(|| {
                                    format!(
                                        "function {} has one or more unverified SMT obligations",
                                        target
                                    )
                                })
                            });
                        push_obligation(
                            obligations,
                            target.to_string(),
                            "static_proof_claim".to_string(),
                            cl.description.clone(),
                            smt2,
                            status,
                            solver_name,
                            solved_cex,
                        );
                    }
                }
                "equivalence" => {
                    superopt::verify_equivalence_claim(
                        &cl.description,
                        &v.args,
                        module,
                        dir,
                        solver,
                        obligations,
                    );
                }
                other => {
                    // Unknown verify kinds fail closed. A referenced 	odo function
                    // is Unimplemented; otherwise the claim is Failed, never Proven.
                    let target = v.args.split(',').next().unwrap_or("").trim();
                    let is_todo = module
                        .functions
                        .iter()
                        .chain(module.lattices.iter())
                        .any(|f| {
                            f.name == target
                                && matches!(f.body, FnBody::Todo)
                                && !is_dmeta_verified_extern(f)
                        });
                    let smt2 = format!(
                        "; Dekker Claim: {}\n; verify {}({})\n(set-logic QF_UF)\n(declare-const unknown_claim_holds Bool)\n(assert (= unknown_claim_holds false))\n(assert (not unknown_claim_holds))\n(check-sat)\n",
                        sanitize_smt_comment(&cl.description),
                        sanitize_smt_comment(other),
                        sanitize_smt_comment(&v.args)
                    );
                    if is_todo {
                        push_obligation(
                            obligations,
                            dir.namespace.clone(),
                            format!("{}_claim", other),
                            cl.description.clone(),
                            smt2,
                            ProofStatus::Unimplemented,
                            "dekker_smt_builtin".to_string(),
                            None,
                        );
                    } else {
                        let (status, solver_name, cex) =
                            solve_or_builtin(&smt2, false, solver, || {
                                format!(
                                    "unknown verify kind `{}` is not a recognized proof obligation",
                                    other
                                )
                            });
                        push_obligation(
                            obligations,
                            dir.namespace.clone(),
                            format!("{}_claim", other),
                            cl.description.clone(),
                            smt2,
                            status,
                            solver_name,
                            cex,
                        );
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_function(
    func: &FnDecl,
    subject: &str,
    implement_self_region: Option<&str>,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    verify_function_with_call_graph(
        func,
        subject,
        implement_self_region,
        None,
        module,
        dir,
        solver,
        mode,
        obligations,
    );
}

#[allow(clippy::too_many_arguments)]
fn verify_function_with_call_graph(
    func: &FnDecl,
    subject: &str,
    implement_self_region: Option<&str>,
    call_graph: Option<&ModuleCallGraph>,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    let arena = &module.arena;
    let FnBody::Block(stmts) = &func.body else {
        if is_dmeta_verified_extern(func) {
            return;
        }
        let smt2 = format!(
            "; Unimplemented contract hole `todo;` in `{}`\n(set-logic QF_LIA)\n",
            sanitize_smt_comment(subject)
        );
        push_obligation(
            obligations,
            subject.to_string(),
            "todo_hole".to_string(),
            format!("function `{}` body is `todo;`", subject),
            smt2,
            ProofStatus::Unimplemented,
            "dekker_smt_builtin".to_string(),
            None,
        );
        return;
    };

    // Map region parameter names -> region index, scalar parameter names -> type name
    let mut param_regions: BTreeMap<String, usize> = BTreeMap::new();
    let mut in_params: BTreeSet<String> = BTreeSet::new();
    let mut var_types: BTreeMap<String, String> = BTreeMap::new();
    let mut conversion_bounds: BTreeMap<String, (i128, i128)> = BTreeMap::new();
    let mut ref_env = refinement::RefinementEnv::default();
    if let Some(region_name) = implement_self_region {
        if let Some(&r_idx) = dir.region_index.get(region_name) {
            param_regions.insert("self".to_string(), r_idx);
        }
    }
    // Pass 1: register all parameter types so forward-dependent parameter refinements
    // see every parameter's exact scalar/bool sort.
    for p in &func.params {
        if matches!(p.mode, dekker_front::ast::ParamMode::In) {
            in_params.insert(p.name.clone());
        }
        let base_ty = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if !base_ty.optional && base_ty.error_ty.is_none() {
            if let Some(&r_idx) = dir.region_index.get(&base_ty.name) {
                param_regions.insert(p.name.clone(), r_idx);
            } else {
                var_types.insert(p.name.clone(), base_ty.name.clone());
            }
        }
        ref_env.record_var_type(&p.name, &p.ty, dir);
    }
    // Pass 2: assume direct (non-optional, non-result) parameter refinement predicates.
    for p in &func.params {
        let base_ty = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        let preds = effective_refinement_predicates(&p.ty, &dir.type_aliases);
        for pred in &preds {
            ref_env.assume_predicate_for_var(&p.name, pred, dir);
            if let Some((lo, hi)) = refinement::extract_refinement_bounds(pred, &base_ty.name, dir)
            {
                let entry = conversion_bounds
                    .entry(p.name.clone())
                    .or_insert((i128::MIN, i128::MAX));
                entry.0 = entry.0.max(lo);
                entry.1 = entry.1.min(hi);
            }
        }
    }

    // Pass 3: classify function contracts and assume `requires(P)` premises inside body.
    let mut fn_ensures: Vec<(ExprId, String, &'static str)> = Vec::new();
    let mut fn_decreases: Vec<(Vec<ExprId>, String)> = Vec::new();
    let mut needs_old_snapshots = false;
    let empty_old = BTreeMap::new();
    for contract in &func.contracts {
        if let Some(cid) = contract.expr {
            if expr_uses_old(cid, arena) {
                needs_old_snapshots = true;
            }
        }
        match contract.kind {
            ContractKind::Requires => {
                if let Some(req_expr) = contract.expr {
                    let ctx = ContractLowerCtx {
                        arena,
                        module,
                        dir,
                        var_scalar_types: &ref_env.var_scalar_types,
                        var_is_bool: &ref_env.var_is_bool,
                        old_vars: &empty_old,
                    };
                    let empty_subst = BTreeMap::new();
                    let mut req_vars = BTreeSet::new();
                    if let Some(smt) = lower_contract_bool_expr(
                        req_expr,
                        &ctx,
                        &empty_subst,
                        false,
                        0,
                        &mut req_vars,
                    ) {
                        ref_env.premises.push(refinement::RefinementPremise {
                            smt,
                            vars: req_vars,
                        });
                    }
                }
            }
            ContractKind::Ensures => {
                let compact = contract.expr_text.replace(' ', "");
                let is_conservation = parse_conservation_column(&compact).is_some();
                let is_unsigned_nonneg =
                    compact == "result>=0" && unsigned_bit_width(&func.ret_ty.name).is_some();
                if !is_conservation && !is_unsigned_nonneg {
                    if let Some(ens_expr) = contract.expr {
                        let kind = if compact == "result>=0" {
                            "ensures_result"
                        } else {
                            "ensures"
                        };
                        fn_ensures.push((ens_expr, contract.expr_text.clone(), kind));
                    }
                }
            }
            ContractKind::Decreases => {
                let mut comps = Vec::new();
                if let Some(first) = contract.expr {
                    comps.push(first);
                }
                comps.extend(contract.extra_exprs.iter().copied());
                fn_decreases.push((comps, contract.expr_text.clone()));
                needs_old_snapshots = true;
            }
            ContractKind::Invariant => {}
        }
    }
    if !needs_old_snapshots && stmts_contracts_use_old(stmts, arena) {
        needs_old_snapshots = true;
    }

    let mut old_vars: BTreeMap<String, String> = BTreeMap::new();
    if needs_old_snapshots {
        for p in &func.params {
            if let Some(&is_bool) = ref_env.var_is_bool.get(&p.name) {
                let old_name = format!("__old_{}", p.name);
                if let Some(ty) = ref_env.var_scalar_types.get(&p.name).cloned() {
                    ref_env.var_scalar_types.insert(old_name.clone(), ty);
                }
                ref_env.var_is_bool.insert(old_name.clone(), is_bool);
                let mut pvars = BTreeSet::new();
                pvars.insert(old_name.clone());
                pvars.insert(p.name.clone());
                ref_env.premises.push(refinement::RefinementPremise {
                    smt: format!(
                        "(= {} {})",
                        refinement::smt_var_name(&old_name),
                        refinement::smt_var_name(&p.name)
                    ),
                    vars: pvars,
                });
                old_vars.insert(p.name.clone(), old_name);
            }
        }
    }

    let ensures_count = fn_ensures.len();
    let mut walk = FnWalk {
        subject: subject.to_string(),
        implement_target_ty: implement_self_region.map(str::to_string),
        module,
        ret_ty: &func.ret_ty,
        fn_params: &func.params,
        param_regions,
        in_params,
        var_types,
        cursors: BTreeMap::new(),
        guards: BTreeSet::new(),
        conversion_bounds,
        ref_env,
        old_vars,
        fn_ensures,
        ensures_checked: vec![false; ensures_count],
        fn_decreases,
        fn_decreases_checked_any: false,
        next_ssa_id: 0,
        ghost_depth: if func.is_ghost { 1 } else { 0 },
        verified_loop_depth: 0,
        active_loops: Vec::new(),
        call_graph,
        col_deltas: BTreeMap::new(),
        conservation_tainted: BTreeSet::new(),
        nest_depth: 0,
        parallel_depth: 0,
        solver,
        mode,
        p31_loop_invariant_spans: RefCell::new(BTreeSet::new()),
        p31_arith_guard_spans: RefCell::new(BTreeMap::new()),
    };
    let fn_ob_start = obligations.len();
    // Snapshot entry state BEFORE walking body so post-body dominating guards
    // (e.g. `if (x < 0) return 0;`) can never falsely discharge entry `decreases(...)`.
    let entry_walk_snap = if !walk.fn_decreases.is_empty() {
        Some(walk.snapshot())
    } else {
        None
    };
    walk_stmts(stmts, arena, dir, &mut walk, obligations);

    // Check general typed `ensures(Q)` on implicit fallthrough exit (e.g. `void` functions
    // without a trailing `return;`) or if any typed `ensures` clause was never hit by a return.
    if !walk.fn_ensures.is_empty()
        && (!all_paths_return(stmts, arena) || walk.ensures_checked.iter().any(|&c| !c))
    {
        verify_fn_ensures_at_exit(None, arena, dir, &mut walk, obligations);
    }

    // Verify contracts on this function. `requires` are never assumed proved.
    for contract in &func.contracts {
        match contract.kind {
            ContractKind::Requires => {
                verify_requires_clause(
                    subject,
                    &func.params,
                    contract.expr,
                    &contract.expr_text,
                    module,
                    dir,
                    solver,
                    obligations,
                );
            }
            ContractKind::Ensures => {
                let compact = contract.expr_text.replace(' ', "");
                if let Some(col_name) = parse_conservation_column(&compact) {
                    let tainted = walk.conservation_tainted.contains(&col_name);
                    verify_conservation_ensures(
                        subject,
                        &col_name,
                        walk.col_deltas.get(&col_name),
                        tainted,
                        solver,
                        obligations,
                    );
                } else if compact == "result>=0" && unsigned_bit_width(&func.ret_ty.name).is_some()
                {
                    verify_non_negative_result(subject, &func.ret_ty.name, solver, obligations);
                } else if contract.expr.is_none() {
                    push_unknown_contract(
                        obligations,
                        subject,
                        "ensures",
                        &contract.expr_text,
                        solver,
                    );
                }
            }
            ContractKind::Invariant => {
                push_unknown_contract(
                    obligations,
                    subject,
                    "invariant",
                    &contract.expr_text,
                    solver,
                );
            }
            ContractKind::Decreases => {
                if !walk.fn_decreases_checked_any {
                    if let Some(ref esnap) = entry_walk_snap {
                        walk.restore(esnap.clone_snapshot());
                    }
                    verify_fn_decreases_entry(contract, arena, dir, &walk, obligations);
                }
            }
        }
    }

    max_ulp::verify_fn_max_ulp(func, subject, module, dir, solver, mode, obligations);
    let p31_loop_inv = walk.p31_loop_invariant_spans.into_inner();
    let p31_arith = walk.p31_arith_guard_spans.into_inner();
    emit_ssa_wp_obligations(
        func,
        subject,
        implement_self_region,
        module,
        dir,
        solver,
        mode,
        fn_ob_start,
        &p31_loop_inv,
        &p31_arith,
        obligations,
    );
}

type LimitedSmtAnswer = (SmtAnswer, Option<BTreeMap<String, String>>, bool);

fn solve_ssa_scripts(
    scripts: &[Option<String>],
    max_solver_ms: Option<u32>,
) -> Vec<LimitedSmtAnswer> {
    let solve_one = |script: &Option<String>| match script {
        Some(text) => interpret_smt2_limited(text, max_solver_ms),
        None => (SmtAnswer::Unsat, None, false),
    };
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(scripts.len().max(1));
    if workers <= 1 || scripts.len() < 4 {
        return scripts.iter().map(solve_one).collect();
    }
    let mut solved = vec![(SmtAnswer::Unknown, None, false); scripts.len()];
    std::thread::scope(|scope| {
        let chunk = scripts.len().div_ceil(workers);
        let mut rest = solved.as_mut_slice();
        let mut start = 0usize;
        while start < scripts.len() {
            let end = (start + chunk).min(scripts.len());
            let (head, tail) = rest.split_at_mut(end - start);
            rest = tail;
            let slice = &scripts[start..end];
            scope.spawn(move || {
                for (idx, script) in slice.iter().enumerate() {
                    head[idx] = solve_one(script);
                }
            });
            start = end;
        }
    });
    solved
}

fn ssa_wp_builtin_result(
    solved_answer: LimitedSmtAnswer,
    vc: &vc_kinds::GeneratedVc,
    module: &Module,
    dir: &DirModule,
    func: &FnDecl,
    max_solver_ms: Option<u32>,
) -> (ProofStatus, String, Option<String>) {
    match solved_answer {
        (_, _, true) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(fuel_exhausted_message(max_solver_ms.unwrap_or(0))),
        ),
        (SmtAnswer::Unsat, _, _) => (ProofStatus::Proven, "dekker_smt_builtin".to_string(), None),
        (SmtAnswer::Sat, model, _) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(match model {
                Some(values) if !values.is_empty() => counterexample::format_vc_counterexample(
                    module,
                    dir,
                    Some(func),
                    &vc.subject,
                    &vc.kind,
                    format!("SSA WP counterexample for `{}`", vc.expr),
                    &values,
                    &vc.smt2,
                ),
                _ => format!("SSA WP counterexample for `{}`", vc.expr),
            }),
        ),
        (SmtAnswer::Unknown, _, _) => (
            ProofStatus::Unimplemented,
            "dekker_smt_builtin".to_string(),
            Some(format!(
                "SSA WP encoding for `{}` returned unknown",
                vc.expr
            )),
        ),
    }
}

type P31ArithGuardSpanMap = BTreeMap<usize, (Vec<(u32, u32)>, String, bool)>;

#[allow(clippy::too_many_arguments)]
fn emit_ssa_wp_obligations(
    func: &FnDecl,
    subject: &str,
    implement_self_region: Option<&str>,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    fn_ob_start: usize,
    p31_loop_invariant_spans: &BTreeSet<((u32, u32), String)>,
    p31_arith_guard_spans: &P31ArithGuardSpanMap,
    obligations: &mut Vec<ProofObligation>,
) {
    let Some(cfg) = ssa_cfg::lower_fn_to_ssa_cfg(func, subject, implement_self_region, module, dir)
    else {
        return;
    };
    let arena = &module.arena;
    let has_snapshot = fn_body_has_snapshot(func, arena);
    let tier0 = tier0_bounds::analyze_tier0_bounds(&cfg);
    let vcs = wp_vcgen::generate_ssa_wp_vcs(&cfg, &tier0);

    let is_emitted_kind = |kind: &str| {
        matches!(
            kind,
            "div_by_zero"
                | "shift_bounds"
                | "slice_bounds"
                | "bit_bounds"
                | "wire_bounds"
                | "overflow_guard"
                | "underflow_guard"
                | "call_requires"
                | "loop_invariant_entry"
                | "loop_invariant_step"
        )
    };
    let is_dup_p31_loop_inv = |vc: &vc_kinds::GeneratedVc| {
        if !matches!(
            vc.kind.as_str(),
            "loop_invariant_entry" | "loop_invariant_step"
        ) {
            return false;
        }
        let Some(sp) = vc
            .expr_id
            .map(|e| arena.expr_span(e))
            .or_else(|| vc.stmt_id.map(|s| arena.stmt_span(s)))
        else {
            return false;
        };
        p31_loop_invariant_spans.contains(&((sp.start, sp.end), vc.kind.clone()))
    };

    let pre_solved = if solver.mode == SolverMode::Builtin {
        let scripts: Vec<Option<String>> = vcs
            .iter()
            .map(|vc| {
                if !is_emitted_kind(&vc.kind) || is_dup_p31_loop_inv(vc) {
                    return None;
                }
                if mode == VerifyMode::Dev && vc.tier0_discharged && solver.max_solver_ms != Some(0)
                {
                    None
                } else {
                    Some(vc.smt2.clone())
                }
            })
            .collect();
        Some(solve_ssa_scripts(&scripts, solver.max_solver_ms))
    } else {
        None
    };

    let ssa_start = obligations.len();
    let mut covered_p31_arith_spans: BTreeSet<((u32, u32), String)> = BTreeSet::new();

    for (idx, vc) in vcs.into_iter().enumerate() {
        if !is_emitted_kind(&vc.kind) || is_dup_p31_loop_inv(&vc) {
            continue;
        }
        let already = obligations.iter().any(|o| {
            o.subject == vc.subject
                && o.kind == vc.kind
                && o.description == format!("SSA WP check `{}`", vc.expr)
                && o.smt2_script == vc.smt2
        });
        if already {
            continue;
        }
        let (mut status, solver_name, mut cex) = match solver.mode {
            SolverMode::Builtin => {
                let ans = pre_solved
                    .as_ref()
                    .and_then(|v| v.get(idx).cloned())
                    .unwrap_or_else(|| interpret_smt2_limited(&vc.smt2, solver.max_solver_ms));
                ssa_wp_builtin_result(ans, &vc, module, dir, func, solver.max_solver_ms)
            }
            SolverMode::Z3Missing => (
                ProofStatus::Unimplemented,
                "z3_missing".to_string(),
                Some("`--solver=z3` was requested but z3 is not available".to_string()),
            ),
            SolverMode::Z3 => {
                if solver.max_solver_ms == Some(0) {
                    (
                        ProofStatus::Failed,
                        "z3_smtlib2".to_string(),
                        Some(fuel_exhausted_message(0)),
                    )
                } else if let Some((is_unsat, model)) = call_z3_limited(solver, &vc.smt2) {
                    if is_unsat {
                        (ProofStatus::Proven, "z3_smtlib2".to_string(), None)
                    } else {
                        (
                            ProofStatus::Failed,
                            "z3_smtlib2".to_string(),
                            Some(format_z3_ssa_wp_counterexample(
                                module, dir, func, &vc, model,
                            )),
                        )
                    }
                } else if let Some(limit) = solver.max_solver_ms {
                    (
                        ProofStatus::Failed,
                        "z3_smtlib2".to_string(),
                        Some(fuel_exhausted_message(limit)),
                    )
                } else {
                    (
                        ProofStatus::Failed,
                        "z3_smtlib2".to_string(),
                        Some("z3 invocation failed".to_string()),
                    )
                }
            }
            SolverMode::AutoZ3 => {
                if solver.max_solver_ms == Some(0) {
                    (
                        ProofStatus::Failed,
                        "dekker_smt_builtin".to_string(),
                        Some(fuel_exhausted_message(0)),
                    )
                } else if let Some((is_unsat, model)) = call_z3_limited(solver, &vc.smt2) {
                    if is_unsat {
                        (ProofStatus::Proven, "z3_smtlib2".to_string(), None)
                    } else {
                        (
                            ProofStatus::Failed,
                            "z3_smtlib2".to_string(),
                            Some(format_z3_ssa_wp_counterexample(
                                module, dir, func, &vc, model,
                            )),
                        )
                    }
                } else {
                    let ans = interpret_smt2_limited(&vc.smt2, solver.max_solver_ms);
                    ssa_wp_builtin_result(ans, &vc, module, dir, func, solver.max_solver_ms)
                }
            }
        };
        if mode == VerifyMode::Dev
            && vc.dev_trappable
            && solver.mode != SolverMode::Z3Missing
            && matches!(status, ProofStatus::Failed | ProofStatus::Unimplemented)
        {
            status = ProofStatus::CheckedTrap;
            cex = Some(format!(
                "dev-mode runtime trap enabled ({}); add guard for --release proof",
                cex.unwrap_or_default()
            ));
        }
        if matches!(vc.kind.as_str(), "overflow_guard" | "underflow_guard")
            && matches!(
                status,
                ProofStatus::Proven | ProofStatus::Failed | ProofStatus::CheckedTrap
            )
        {
            if let Some(eid) = vc.expr_id {
                let sp = arena.expr_span(eid);
                let sp_pair = (sp.start, sp.end);
                if has_snapshot
                    && status == ProofStatus::Proven
                    && p31_arith_guard_spans
                        .iter()
                        .any(|(&ob_idx, (spans, k, is_region_place))| {
                            *is_region_place
                                && k == &vc.kind
                                && spans.contains(&sp_pair)
                                && obligations
                                    .get(ob_idx)
                                    .is_some_and(|o| o.status == ProofStatus::Failed)
                        })
                {
                    // Never allow SSA WP to erase a P3.1 region-invalidation failure across `snapshot`/`Rollback`.
                    continue;
                }
                covered_p31_arith_spans.insert((sp_pair, vc.kind.clone()));
            }
        }
        push_obligation(
            obligations,
            vc.subject,
            vc.kind,
            format!("SSA WP check `{}`", vc.expr),
            vc.smt2,
            status,
            solver_name,
            cex,
        );
    }

    if !covered_p31_arith_spans.is_empty() && !p31_arith_guard_spans.is_empty() {
        let mut removed_any = false;
        let mut new_obs = Vec::with_capacity(obligations.len());
        for (idx, ob) in obligations.drain(..).enumerate() {
            if idx >= fn_ob_start && idx < ssa_start && ob.subject == subject {
                if let Some((spans, kind, _)) = p31_arith_guard_spans.get(&idx) {
                    if spans
                        .iter()
                        .any(|&sp| covered_p31_arith_spans.contains(&(sp, kind.clone())))
                    {
                        removed_any = true;
                        continue;
                    }
                }
            }
            new_obs.push(ob);
        }
        if removed_any {
            for (idx, ob) in new_obs.iter_mut().enumerate().skip(fn_ob_start) {
                ob.id = format!("SMT-{:02}", idx + 1);
            }
        }
        *obligations = new_obs;
    }
}

fn fn_body_has_snapshot(func: &FnDecl, arena: &AstArena) -> bool {
    let FnBody::Block(stmts) = &func.body else {
        return false;
    };
    fn stmts_have_snapshot(stmts: &[StmtId], arena: &AstArena) -> bool {
        stmts.iter().any(|&sid| match arena.stmt(sid) {
            Stmt::Snapshot { .. } => true,
            Stmt::If {
                then_body,
                else_body,
                ..
            } => stmts_have_snapshot(then_body, arena) || stmts_have_snapshot(else_body, arena),
            Stmt::With { body, .. }
            | Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Foreach { body, .. }
            | Stmt::GhostBlock(body) => stmts_have_snapshot(body, arena),
            Stmt::For {
                init, step, body, ..
            } => {
                init.is_some_and(|s| stmts_have_snapshot(&[s], arena))
                    || step.is_some_and(|s| stmts_have_snapshot(&[s], arena))
                    || stmts_have_snapshot(body, arena)
            }
            Stmt::Switch { arms, .. } => arms.iter().any(|a| stmts_have_snapshot(&a.body, arena)),
            Stmt::Parallel(branches) => stmts_have_snapshot(branches, arena),
            Stmt::VarDecl { .. }
            | Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => false,
        })
    }
    stmts_have_snapshot(stmts, arena)
}

#[derive(Clone)]
struct ActiveLoopCtx {
    invariants: Vec<ContractClause>,
    dec_snaps: Vec<(ContractClause, Vec<ExprId>, Option<Vec<String>>)>,
    for_step: Option<StmtId>,
    for_range_var: Option<(String, String, bool)>,
    break_inv_failed: bool,
}

struct ModuleCallGraph {
    scc_of: BTreeMap<String, usize>,
    scc_sizes: BTreeMap<usize, usize>,
}

struct FnWalk<'a> {
    subject: String,
    implement_target_ty: Option<String>,
    module: &'a Module,
    ret_ty: &'a TypeRef,
    fn_params: &'a [ParamDecl],
    param_regions: BTreeMap<String, usize>,
    in_params: BTreeSet<String>,
    var_types: BTreeMap<String, String>,
    cursors: BTreeMap<String, usize>,
    guards: BTreeSet<GuardFact>,
    conversion_bounds: BTreeMap<String, (i128, i128)>,
    ref_env: refinement::RefinementEnv,
    old_vars: BTreeMap<String, String>,
    fn_ensures: Vec<(ExprId, String, &'static str)>,
    ensures_checked: Vec<bool>,
    fn_decreases: Vec<(Vec<ExprId>, String)>,
    fn_decreases_checked_any: bool,
    next_ssa_id: u32,
    ghost_depth: u32,
    verified_loop_depth: u32,
    active_loops: Vec<Option<ActiveLoopCtx>>,
    call_graph: Option<&'a ModuleCallGraph>,
    /// Symbolic column deltas along the happy path: col_name -> Vec<(sign, expr_key)>
    col_deltas: BTreeMap<String, Vec<(i8, String)>>,
    /// Conserved columns written by plain `=` or under conditional/loop control.
    conservation_tainted: BTreeSet<String>,
    nest_depth: u32,
    parallel_depth: u32,
    solver: SolverCtx<'a>,
    mode: VerifyMode,
    p31_loop_invariant_spans: RefCell<BTreeSet<((u32, u32), String)>>,
    p31_arith_guard_spans: RefCell<P31ArithGuardSpanMap>,
}

impl FnWalk<'_> {
    fn fresh_ssa_var(&mut self, base: &str) -> String {
        let id = self.next_ssa_id;
        self.next_ssa_id = self.next_ssa_id.wrapping_add(1);
        format!("__ssa_{base}_{id}")
    }

    fn has_active_contracts(&self) -> bool {
        !self.fn_ensures.is_empty() || !self.fn_decreases.is_empty() || self.verified_loop_depth > 0
    }

    fn snapshot(&self) -> WalkSnapshot {
        WalkSnapshot {
            param_regions: self.param_regions.clone(),
            var_types: self.var_types.clone(),
            cursors: self.cursors.clone(),
            guards: self.guards.clone(),
            conversion_bounds: self.conversion_bounds.clone(),
            ref_env: self.ref_env.clone(),
            col_deltas: self.col_deltas.clone(),
            conservation_tainted: self.conservation_tainted.clone(),
            nest_depth: self.nest_depth,
            parallel_depth: self.parallel_depth,
            ghost_depth: self.ghost_depth,
        }
    }

    fn restore(&mut self, snap: WalkSnapshot) {
        self.param_regions = snap.param_regions;
        self.var_types = snap.var_types;
        self.cursors = snap.cursors;
        self.guards = snap.guards;
        self.conversion_bounds = snap.conversion_bounds;
        self.ref_env = snap.ref_env;
        self.col_deltas = snap.col_deltas;
        self.conservation_tainted = snap.conservation_tainted;
        self.nest_depth = snap.nest_depth;
        self.parallel_depth = snap.parallel_depth;
        self.ghost_depth = snap.ghost_depth;
    }
}

struct WalkSnapshot {
    param_regions: BTreeMap<String, usize>,
    var_types: BTreeMap<String, String>,
    cursors: BTreeMap<String, usize>,
    guards: BTreeSet<GuardFact>,
    conversion_bounds: BTreeMap<String, (i128, i128)>,
    ref_env: refinement::RefinementEnv,
    col_deltas: BTreeMap<String, Vec<(i8, String)>>,
    conservation_tainted: BTreeSet<String>,
    nest_depth: u32,
    parallel_depth: u32,
    ghost_depth: u32,
}

fn walk_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    for &stmt_id in stmts {
        walk_stmt(stmt_id, arena, dir, walk, obligations);
    }
}

/// Visit expressions in evaluation order. Calls invalidate facts about locals,
/// since this walker cannot establish their effects or aliasing.
fn walk_expr(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    if expr_has_call(id, arena) {
        walk.conversion_bounds.clear();
    }
    match arena.expr(id) {
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            walk_expr(*receiver, arena, dir, walk, obligations);
            if walk.ghost_depth == 0 && arena.text.resolve(*method) == "ProvenTo" {
                emit_conversion_obligation(
                    *receiver,
                    arena.text.resolve(*target),
                    arena,
                    dir,
                    walk,
                    obligations,
                );
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Try(base)
        | Expr::Unary { rhs: base, .. } => walk_expr(*base, arena, dir, walk, obligations),
        Expr::BitIndex { base, bit } => {
            walk_expr(*base, arena, dir, walk, obligations);
            walk_expr(*bit, arena, dir, walk, obligations);
        }
        Expr::BitSlice { base, hi, lo } => {
            walk_expr(*base, arena, dir, walk, obligations);
            walk_expr(*hi, arena, dir, walk, obligations);
            walk_expr(*lo, arena, dir, walk, obligations);
        }
        Expr::Binary { lhs, rhs, .. } => {
            walk_expr(*lhs, arena, dir, walk, obligations);
            walk_expr(*rhs, arena, dir, walk, obligations);
        }
        Expr::Call { callee, args } => {
            walk_expr(*callee, arena, dir, walk, obligations);
            for arg in args {
                walk_expr(*arg, arena, dir, walk, obligations);
            }
            let callee_unwrapped = refinement::unwrap_grouped(*callee, arena);
            let mut matched_known_fn = false;
            match arena.expr(callee_unwrapped) {
                Expr::Ident(sym) => {
                    let cname = arena.text.resolve(*sym);
                    if !walk.fn_decreases.is_empty() {
                        check_decreases_at_call(cname, args, arena, dir, walk, obligations);
                    }
                    if let Some(&fn_idx) = dir.fn_index.get(cname) {
                        matched_known_fn = true;
                        let callee_fn = &walk.module.functions[dir.functions[fn_idx].ast_index];
                        if !callee_fn.is_ghost {
                            refinement::check_call_arg_refinements(
                                &walk.subject,
                                cname,
                                callee_fn,
                                args,
                                arena,
                                walk.module,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                        for (idx, p) in callee_fn.params.iter().enumerate() {
                            if matches!(p.mode, ParamMode::Ref | ParamMode::Out) {
                                if let Some(&arg_id) = args.get(idx) {
                                    if let Some(root) = smt_assign_root(arg_id, arena) {
                                        invalidate_location(walk, &root);
                                    }
                                }
                            }
                        }
                        for eff in &dir.functions[fn_idx].inferred_effects {
                            if eff.access == dekker_dir::ColumnAccess::Destroy {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    invalidate_region_facts(walk, dir, r_idx, None);
                                }
                            } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    invalidate_region_spawn_metadata(walk, dir, r_idx, None);
                                    taint_region_conservation(walk, dir, r_idx);
                                }
                            } else if eff.access == dekker_dir::ColumnAccess::Write {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    invalidate_region_delta_count(walk, dir, r_idx, None);
                                }
                            }
                        }
                    } else if let Some(fn_ty) = walk.ref_env.var_fn_types.get(cname).cloned() {
                        refinement::check_indirect_fn_call_refinements(
                            &walk.subject,
                            cname,
                            &fn_ty,
                            args,
                            arena,
                            walk.module,
                            &walk.ref_env,
                            dir,
                            walk.solver,
                            walk.mode,
                            obligations,
                        );
                        invalidate_non_monotonic_regions(walk, dir);
                    } else if !is_known_smt_builtin(cname)
                        && !dir.pipeline_index.contains_key(cname)
                    {
                        invalidate_non_monotonic_regions(walk, dir);
                    }
                }
                Expr::Field { base, field } => {
                    let mname = arena.text.resolve(*field);
                    if !walk.fn_decreases.is_empty() {
                        if let Some(callee_subject) =
                            resolve_field_call_subject(*base, mname, arena, dir, walk)
                        {
                            check_decreases_at_call(
                                &callee_subject,
                                args,
                                arena,
                                dir,
                                walk,
                                obligations,
                            );
                        }
                    }
                    if matches!(
                        mname,
                        "FlipFrame"
                            | "Destroy"
                            | "Release"
                            | "Drop"
                            | "PageFlip"
                            | "PageFlipSwap"
                            | "SweepOrphans"
                            | "Rollback"
                            | "Reclaim"
                    ) {
                        matched_known_fn = true;
                        let base_root = smt_assign_root(*base, arena);
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            invalidate_region_facts(walk, dir, r_idx, base_root.as_deref());
                        } else if let Some(root) = base_root {
                            invalidate_location(walk, &root);
                            walk.guards.clear();
                        } else {
                            walk.guards.clear();
                        }
                        if matches!(mname, "PageFlip" | "PageFlipSwap") {
                            for &arg_id in args {
                                if let Some(src_idx) = region_index_of_expr(arg_id, arena, walk) {
                                    let src_root = smt_assign_root(arg_id, arena);
                                    invalidate_region_facts(
                                        walk,
                                        dir,
                                        src_idx,
                                        src_root.as_deref(),
                                    );
                                }
                            }
                        }
                    } else if mname == "Compact" {
                        matched_known_fn = true;
                        let base_root = smt_assign_root(*base, arena);
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            invalidate_region_compact(
                                walk,
                                dir,
                                r_idx,
                                base_root.as_deref(),
                                args,
                                arena,
                            );
                        } else if let Some(root) = base_root {
                            invalidate_location(walk, &root);
                            walk.guards.clear();
                        } else {
                            walk.guards.clear();
                        }
                    } else if matches!(
                        mname,
                        "Spawn"
                            | "SpawnDefault"
                            | "TrySpawn"
                            | "TrySpawnDefault"
                            | "AcquireOwned"
                            | "TryAcquireOwned"
                            | "Intern"
                            | "TryIntern"
                    ) && region_index_of_expr(*base, arena, walk).is_some()
                    {
                        matched_known_fn = true;
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            let base_root = smt_assign_root(*base, arena);
                            invalidate_region_spawn_metadata(
                                walk,
                                dir,
                                r_idx,
                                base_root.as_deref(),
                            );
                            if matches!(
                                mname,
                                "Spawn"
                                    | "TrySpawn"
                                    | "AcquireOwned"
                                    | "TryAcquireOwned"
                                    | "Intern"
                                    | "TryIntern"
                            ) {
                                // Raw `Spawn` / `TrySpawn` / `AcquireOwned` may recycle slots with non-zero
                                // previous column values, and `Intern` / `TryIntern` populates a new row's
                                // columns; only `*Default` zeroes all banks.
                                taint_region_conservation(walk, dir, r_idx);
                            }
                        }
                    } else if matches!(mname, "FlushDeltas" | "DiscardDeltas")
                        && region_index_of_expr(*base, arena, walk).is_some()
                    {
                        matched_known_fn = true;
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            let base_root = smt_assign_root(*base, arena);
                            invalidate_region_deltas(walk, dir, r_idx, base_root.as_deref());
                        }
                    } else if matches!(
                        mname,
                        "FreezeBase"
                            | "Find"
                            | "Freeze"
                            | "AdvancePhase"
                            | "Sync"
                            | "Commit"
                            | "AdviseCold"
                    ) && (region_index_of_expr(*base, arena, walk).is_some()
                        || (mname == "AdvancePhase"
                            && matches!(
                                arena.expr(refinement::unwrap_grouped(*base, arena)),
                                Expr::Ident(s) if dir.phases.contains_key(arena.text.resolve(*s))
                            )))
                    {
                        // Read-only lookup / base-freeze / P2.7 non-mutating lifecycle ops:
                        // preserve column value guards.
                        matched_known_fn = true;
                    } else if mname == "MigrateTo" {
                        matched_known_fn = true;
                        for &arg_id in args {
                            if let Some(dst_idx) = region_index_of_expr(arg_id, arena, walk) {
                                let dst_root = smt_assign_root(arg_id, arena);
                                invalidate_region_facts(walk, dir, dst_idx, dst_root.as_deref());
                            } else if let Some(root) = smt_assign_root(arg_id, arena) {
                                invalidate_location(walk, &root);
                            }
                        }
                    } else if mname == "ColumnSpan" && args.len() == 1 {
                        matched_known_fn = true;
                        let base_root = smt_assign_root(*base, arena);
                        let is_ro_recv = base_root
                            .as_deref()
                            .is_some_and(|name| walk.in_params.contains(name));
                        if !is_ro_recv {
                            if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                                let col_name = match arena.expr(args[0]) {
                                    Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
                                    _ => None,
                                };
                                invalidate_region_column_span(
                                    walk,
                                    dir,
                                    r_idx,
                                    base_root.as_deref(),
                                    col_name.as_deref(),
                                );
                            }
                        }
                    } else if let Some(recv_ty) = infer_expr_type_name(*base, arena, dir, walk) {
                        if let Some(method) = walk
                            .module
                            .implements
                            .iter()
                            .filter(|imp| imp.target_ty == recv_ty)
                            .flat_map(|imp| imp.methods.iter())
                            .find(|m| m.name == mname)
                        {
                            matched_known_fn = true;
                            let label = format!("{recv_ty}.{mname}");
                            refinement::check_call_arg_refinements(
                                &walk.subject,
                                &label,
                                method,
                                args,
                                arena,
                                walk.module,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                            for (idx, p) in method.params.iter().enumerate() {
                                if matches!(p.mode, ParamMode::Ref | ParamMode::Out) {
                                    if let Some(&arg_id) = args.get(idx) {
                                        if let Some(root) = smt_assign_root(arg_id, arena) {
                                            invalidate_location(walk, &root);
                                        }
                                    }
                                }
                            }
                            if let Some(effs) = dir.impl_method_effects.get(&label) {
                                for eff in effs {
                                    if eff.access == dekker_dir::ColumnAccess::Destroy {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_facts(walk, dir, r_idx, None);
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_spawn_metadata(
                                                walk, dir, r_idx, None,
                                            );
                                            taint_region_conservation(walk, dir, r_idx);
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Write {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_delta_count(walk, dir, r_idx, None);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        for (key, effs) in &dir.impl_method_effects {
                            if key.rsplit_once('.').is_some_and(|(_, m)| m == mname) {
                                for eff in effs {
                                    if eff.access == dekker_dir::ColumnAccess::Destroy {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_facts(walk, dir, r_idx, None);
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_spawn_metadata(
                                                walk, dir, r_idx, None,
                                            );
                                            taint_region_conservation(walk, dir, r_idx);
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Write {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            invalidate_region_delta_count(walk, dir, r_idx, None);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {
                    invalidate_non_monotonic_regions(walk, dir);
                }
            }
            if !matched_known_fn {
                for &arg_id in args {
                    if let Some(root) = smt_assign_root(arg_id, arena) {
                        invalidate_location(walk, &root);
                    }
                }
            }
            walk.conversion_bounds.clear();
        }
        Expr::StructLit {
            ty_name,
            fields,
            has_default_rest,
            ..
        } => {
            for (_, expr) in fields {
                walk_expr(*expr, arena, dir, walk, obligations);
            }
            let struct_name = dir
                .resolved_struct_lits
                .get(&id)
                .cloned()
                .or_else(|| ty_name.map(|s| arena.text.resolve(s).to_string()));
            if let Some(sname) = struct_name {
                if let Some(&s_idx) = dir.struct_index.get(&sname) {
                    let st = &walk.module.structs[s_idx];
                    let mut field_smts: BTreeMap<String, (String, BTreeSet<String>)> =
                        BTreeMap::new();
                    let empty = BTreeMap::new();
                    for (fsym, fexpr) in fields {
                        let fname = arena.text.resolve(*fsym).to_string();
                        let mut vars = BTreeSet::new();
                        let is_bool = st
                            .fields
                            .iter()
                            .find(|f| f.name == fname)
                            .map(|f| unwrap_alias_type_ref(&f.ty, &dir.type_aliases).name == "bool")
                            .unwrap_or(false);
                        let lowered = if is_bool {
                            refinement::lower_bool_expr(
                                *fexpr,
                                arena,
                                dir,
                                &empty,
                                &walk.ref_env.var_scalar_types,
                                &walk.ref_env.var_is_bool,
                                &mut vars,
                            )
                        } else {
                            refinement::lower_int_expr(
                                *fexpr,
                                arena,
                                dir,
                                &empty,
                                &walk.ref_env.var_scalar_types,
                                &mut vars,
                            )
                        };
                        if let Some(s) = lowered {
                            field_smts.insert(fname, (s, vars));
                        }
                    }
                    for f in &st.fields {
                        let preds = effective_refinement_predicates(&f.ty, &dir.type_aliases);
                        if preds.is_empty() {
                            continue;
                        }
                        let mut subst = BTreeMap::new();
                        let mut subst_vars = BTreeSet::new();
                        let self_entry = field_smts.get(&f.name).cloned().or_else(|| {
                            if *has_default_rest {
                                let base = unwrap_alias_type_ref(&f.ty, &dir.type_aliases);
                                let zero = if base.name == "bool" { "false" } else { "0" };
                                Some((zero.to_string(), BTreeSet::new()))
                            } else {
                                None
                            }
                        });
                        let label = format!("struct literal `{sname}.{}`", f.name);
                        if let Some((s, vs)) = self_entry {
                            subst.insert("self".to_string(), s);
                            subst_vars.extend(vs);
                            for other_f in &st.fields {
                                if let Some((os, ovs)) = field_smts.get(&other_f.name) {
                                    subst.insert(other_f.name.clone(), os.clone());
                                    subst_vars.extend(ovs.iter().cloned());
                                } else if *has_default_rest {
                                    let base =
                                        unwrap_alias_type_ref(&other_f.ty, &dir.type_aliases);
                                    let zero = if base.name == "bool" { "false" } else { "0" };
                                    subst.insert(other_f.name.clone(), zero.to_string());
                                } else {
                                    let fresh = format!("__dk_unlowered_field_{}", other_f.name);
                                    subst.insert(
                                        other_f.name.clone(),
                                        refinement::smt_var_name(&fresh),
                                    );
                                    subst_vars.insert(fresh);
                                }
                            }
                            refinement::verify_refinement_predicates(
                                &walk.subject,
                                "refinement_field",
                                &label,
                                &preds,
                                &subst,
                                &subst_vars,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        } else {
                            refinement::emit_unlowerable_refinement(
                                &walk.subject,
                                "refinement_field",
                                &label,
                                &preds,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                    }
                }
            }
        }
        Expr::Switch { scrutinee, arms } => {
            walk_expr(*scrutinee, arena, dir, walk, obligations);
            let snap = walk.snapshot();
            for arm in arms {
                walk.restore(snap.clone_snapshot());
                if let dekker_front::ast::SwitchPattern::Expr(pat) = arm.pattern {
                    walk_expr(pat, arena, dir, walk, obligations);
                }
                if let Some(binding) = arm.pattern.binding() {
                    forget_binding(binding, arena, walk);
                }
                walk_expr(arm.value, arena, dir, walk, obligations);
            }
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            walk.conversion_bounds.clear();
        }
        Expr::IsPattern {
            scrutinee, binding, ..
        } => {
            walk_expr(*scrutinee, arena, dir, walk, obligations);
            if let Some(binding) = binding {
                forget_binding(*binding, arena, walk);
            }
        }
        Expr::OutVar(binding) => forget_binding(*binding, arena, walk),
        Expr::Query { source, stages } => {
            walk_expr(*source, arena, dir, walk, obligations);
            // Lambda bodies may execute after mutations and on multiple iterations.
            walk.conversion_bounds.clear();
            for stage in stages {
                if let Some(rhs) = stage.rhs_region {
                    walk_expr(rhs, arena, dir, walk, obligations);
                }
                let types = walk.var_types.clone();
                forget_binding(stage.lambda_param, arena, walk);
                if let Some(sp) = stage.second_param {
                    forget_binding(sp, arena, walk);
                }
                walk_expr(stage.lambda_body, arena, dir, walk, obligations);
                walk.var_types = types;
                walk.conversion_bounds.clear();
            }
        }
        Expr::OkVal(Some(expr)) | Expr::ErrVal(expr) => {
            walk_expr(*expr, arena, dir, walk, obligations)
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(expr) = part {
                    walk_expr(*expr, arena, dir, walk, obligations);
                }
            }
        }
        Expr::Lambda { params, body } => {
            let snap = walk.snapshot();
            // Lambda bodies may execute after outer mutations and across multiple invocations.
            walk.conversion_bounds.clear();
            walk.guards.clear();
            walk.ref_env.clear_premises();
            let mut bound = BTreeSet::new();
            for p in params {
                bound.insert(arena.text.resolve(p.name).to_string());
                forget_binding(p.name, arena, walk);
            }
            let mut mutated_outer = BTreeSet::new();
            match body {
                dekker_front::ast::LambdaBody::Expr(e) => {
                    collect_mutated_vars_expr(*e, arena, &bound, &mut mutated_outer);
                    walk_expr(*e, arena, dir, walk, obligations);
                }
                dekker_front::ast::LambdaBody::Block(stmts) => {
                    collect_mutated_vars_stmts(stmts, arena, &bound, &mut mutated_outer);
                    walk_stmts(stmts, arena, dir, walk, obligations);
                }
            }
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            if !mutated_outer.is_empty() {
                for v in &mutated_outer {
                    walk.conversion_bounds.remove(v);
                    walk.ref_env.invalidate_var(v);
                }
                walk.guards.clear();
            }
        }
        _ => {}
    }
}

fn forget_binding(binding: dekker_front::ast::SymId, arena: &AstArena, walk: &mut FnWalk<'_>) {
    let name = arena.text.resolve(binding);
    walk.var_types.remove(name);
    walk.conversion_bounds.remove(name);
    walk.ref_env.forget_var(name);
}

fn smt_assign_root(expr_id: ExprId, arena: &AstArena) -> Option<String> {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Field { base, .. }
        | Expr::BitIndex { base, .. }
        | Expr::BitSlice { base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base) => smt_assign_root(*base, arena),
        _ => None,
    }
}

fn collect_mutated_vars_expr(
    expr_id: ExprId,
    arena: &AstArena,
    bound: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match arena.expr(expr_id) {
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::NumericConversion { receiver: base, .. } => {
            collect_mutated_vars_expr(*base, arena, bound, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_mutated_vars_expr(*base, arena, bound, out);
            collect_mutated_vars_expr(*bit, arena, bound, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_mutated_vars_expr(*base, arena, bound, out);
            collect_mutated_vars_expr(*hi, arena, bound, out);
            collect_mutated_vars_expr(*lo, arena, bound, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_mutated_vars_expr(*lhs, arena, bound, out);
            collect_mutated_vars_expr(*rhs, arena, bound, out);
        }
        Expr::Call { callee, args } => {
            collect_mutated_vars_expr(*callee, arena, bound, out);
            for &a in args {
                collect_mutated_vars_expr(a, arena, bound, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_mutated_vars_expr(v, arena, bound, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_mutated_vars_expr(*scrutinee, arena, bound, out);
            for arm in arms {
                let mut arm_bound = bound.clone();
                if let dekker_front::ast::SwitchPattern::Expr(p) = arm.pattern {
                    collect_mutated_vars_expr(p, arena, bound, out);
                } else if let Some(sym) = arm.pattern.binding() {
                    arm_bound.insert(arena.text.resolve(sym).to_string());
                }
                collect_mutated_vars_expr(arm.value, arena, &arm_bound, out);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_mutated_vars_expr(*e, arena, bound, out);
                }
            }
        }
        Expr::Lambda { params, body } => {
            let mut inner_bound = bound.clone();
            for p in params {
                inner_bound.insert(arena.text.resolve(p.name).to_string());
            }
            match body {
                dekker_front::ast::LambdaBody::Expr(e) => {
                    collect_mutated_vars_expr(*e, arena, &inner_bound, out);
                }
                dekker_front::ast::LambdaBody::Block(stmts) => {
                    collect_mutated_vars_stmts(stmts, arena, &inner_bound, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_mutated_vars_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    bound: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    let mut local_bound = bound.clone();
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                collect_mutated_vars_expr(*init, arena, &local_bound, out);
                local_bound.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                collect_mutated_vars_expr(*value, arena, &local_bound, out);
                if let Some(root) = smt_assign_root(*target, arena) {
                    if !local_bound.contains(&root) {
                        out.insert(root);
                    }
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_mutated_vars_expr(*e, arena, &local_bound, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_mutated_vars_expr(*cond, arena, &local_bound, out);
                collect_mutated_vars_stmts(then_body, arena, &local_bound, out);
                collect_mutated_vars_stmts(else_body, arena, &local_bound, out);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                collect_mutated_vars_expr(*init, arena, &local_bound, out);
                let mut body_bound = local_bound.clone();
                body_bound.insert(arena.text.resolve(*var).to_string());
                collect_mutated_vars_stmts(body, arena, &body_bound, out);
                collect_mutated_vars_stmts(else_body, arena, &local_bound, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_mutated_vars_expr(*scrutinee, arena, &local_bound, out);
                for arm in arms {
                    let mut arm_bound = local_bound.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_bound.insert(arena.text.resolve(sym).to_string());
                    }
                    collect_mutated_vars_stmts(&arm.body, arena, &arm_bound, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_mutated_vars_expr(*cond, arena, &local_bound, out);
                collect_mutated_vars_stmts(body, arena, &local_bound, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_bound = local_bound.clone();
                if let Some(i_stmt) = init {
                    collect_mutated_vars_stmts(&[*i_stmt], arena, &loop_bound, out);
                    if let Stmt::VarDecl { name, .. } = arena.stmt(*i_stmt) {
                        loop_bound.insert(arena.text.resolve(*name).to_string());
                    }
                }
                if let Some(c) = cond {
                    collect_mutated_vars_expr(*c, arena, &loop_bound, out);
                }
                collect_mutated_vars_stmts(body, arena, &loop_bound, out);
                if let Some(st_stmt) = step {
                    collect_mutated_vars_stmts(&[*st_stmt], arena, &loop_bound, out);
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                collect_mutated_vars_expr(*start, arena, &local_bound, out);
                collect_mutated_vars_expr(*end, arena, &local_bound, out);
                let mut loop_bound = local_bound.clone();
                loop_bound.insert(arena.text.resolve(*var).to_string());
                collect_mutated_vars_stmts(body, arena, &loop_bound, out);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                collect_mutated_vars_expr(*region_expr, arena, &local_bound, out);
                let mut loop_bound = local_bound.clone();
                loop_bound.insert(arena.text.resolve(*var).to_string());
                collect_mutated_vars_stmts(body, arena, &loop_bound, out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_mutated_vars_expr(*region_expr, arena, &local_bound, out);
                collect_mutated_vars_stmts(body, arena, &local_bound, out);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_mutated_vars_stmts(body, arena, &local_bound, out);
            }
            _ => {}
        }
    }
}

fn condition_bindings(
    id: ExprId,
    arena: &AstArena,
    patterns: &mut BTreeSet<String>,
    outs: &mut BTreeSet<String>,
) {
    match arena.expr(id) {
        Expr::IsPattern {
            scrutinee, binding, ..
        } => {
            condition_bindings(*scrutinee, arena, patterns, outs);
            if let Some(binding) = binding {
                patterns.insert(arena.text.resolve(*binding).to_string());
            }
        }
        Expr::OutVar(binding) => {
            outs.insert(arena.text.resolve(*binding).to_string());
        }
        Expr::NumericConversion { receiver, .. }
        | Expr::Field { base: receiver, .. }
        | Expr::OptionalField { base: receiver, .. }
        | Expr::Grouped(receiver)
        | Expr::Ref(receiver)
        | Expr::Move(receiver)
        | Expr::Try(receiver)
        | Expr::Unary { rhs: receiver, .. }
        | Expr::ErrVal(receiver)
        | Expr::OkVal(Some(receiver)) => condition_bindings(*receiver, arena, patterns, outs),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            condition_bindings(*lhs, arena, patterns, outs);
            condition_bindings(*rhs, arena, patterns, outs);
        }
        Expr::BitSlice { base, hi, lo } => {
            condition_bindings(*base, arena, patterns, outs);
            condition_bindings(*hi, arena, patterns, outs);
            condition_bindings(*lo, arena, patterns, outs);
        }
        Expr::Call { callee, args } => {
            condition_bindings(*callee, arena, patterns, outs);
            for arg in args {
                condition_bindings(*arg, arena, patterns, outs);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, expr) in fields {
                condition_bindings(*expr, arena, patterns, outs);
            }
        }
        Expr::Switch { scrutinee, .. } => condition_bindings(*scrutinee, arena, patterns, outs),
        // A query's lambda bindings do not escape its expression.
        Expr::Query { source, .. } => condition_bindings(*source, arena, patterns, outs),
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(expr) = part {
                    condition_bindings(*expr, arena, patterns, outs);
                }
            }
        }
        _ => {}
    }
}

fn expr_has_call(id: ExprId, arena: &AstArena) -> bool {
    match arena.expr(id) {
        Expr::Call { .. } | Expr::Query { .. } => true,
        Expr::NumericConversion { receiver, .. }
        | Expr::Field { base: receiver, .. }
        | Expr::OptionalField { base: receiver, .. }
        | Expr::Grouped(receiver)
        | Expr::Ref(receiver)
        | Expr::Move(receiver)
        | Expr::Try(receiver)
        | Expr::Unary { rhs: receiver, .. }
        | Expr::IsPattern {
            scrutinee: receiver,
            ..
        }
        | Expr::ErrVal(receiver)
        | Expr::OkVal(Some(receiver)) => expr_has_call(*receiver, arena),
        Expr::Binary { lhs, rhs, .. } => expr_has_call(*lhs, arena) || expr_has_call(*rhs, arena),
        Expr::BitIndex { base, bit } => expr_has_call(*base, arena) || expr_has_call(*bit, arena),
        Expr::BitSlice { base, hi, lo } => {
            expr_has_call(*base, arena) || expr_has_call(*hi, arena) || expr_has_call(*lo, arena)
        }
        Expr::StructLit { fields, .. } => fields.iter().any(|(_, id)| expr_has_call(*id, arena)),
        Expr::Lambda { .. } => true,
        Expr::InterpStr(parts) => parts.iter().any(|part| match part {
            dekker_front::ast::InterpPart::Expr(id) => expr_has_call(*id, arena),
            dekker_front::ast::InterpPart::Literal(_) => false,
        }),
        Expr::Switch { scrutinee, arms } => {
            expr_has_call(*scrutinee, arena)
                || arms.iter().any(|arm| {
                    let pat_call = match arm.pattern {
                        dekker_front::ast::SwitchPattern::Expr(p) => expr_has_call(p, arena),
                        _ => false,
                    };
                    pat_call || expr_has_call(arm.value, arena)
                })
        }
        _ => false,
    }
}

fn integer_range(ty: &str) -> Option<(i128, i128)> {
    match ty {
        "u8" | "byte" => Some((0, u8::MAX.into())),
        "u16" => Some((0, u16::MAX.into())),
        "u32" => Some((0, u32::MAX.into())),
        "u64" => Some((0, u64::MAX.into())),
        "i8" => Some((i8::MIN.into(), i8::MAX.into())),
        "i16" => Some((i16::MIN.into(), i16::MAX.into())),
        "i32" => Some((i32::MIN.into(), i32::MAX.into())),
        "i64" => Some((i64::MIN.into(), i64::MAX.into())),
        _ => None,
    }
}

fn integer_literal(id: ExprId, arena: &AstArena) -> Option<i128> {
    match arena.expr(id) {
        Expr::Grouped(inner) => integer_literal(*inner, arena),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => integer_literal(*rhs, arena)?.checked_neg(),
        Expr::IntLit(raw) => {
            let raw = raw.replace('_', "");
            if let Some(hex) = raw.strip_prefix("0x") {
                i128::from_str_radix(hex, 16).ok()
            } else if let Some(binary) = raw.strip_prefix("0b") {
                i128::from_str_radix(binary, 2).ok()
            } else {
                raw.parse().ok()
            }
        }
        _ => None,
    }
}

/// Infers the exact static Dekker type name of a closed set of pure builtins,
/// region/arena properties, constructors, and region/variant-region cursor columns.
/// Returns `None` (fail-closed) for any unknown, optional, fallible, or compound expression.
fn infer_expr_type_name(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
) -> Option<String> {
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            infer_expr_type_name(*inner, arena, dir, walk)
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if let Some(ty) = walk.var_types.get(name) {
                Some(ty.clone())
            } else {
                walk.param_regions
                    .get(name)
                    .map(|&r_idx| dir.regions[r_idx].name.clone())
            }
        }
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            // Cursor field access on a `region` or `variant region` (including all `case` columns).
            let mut cursor_base = *base;
            while let Expr::Grouped(inner) = arena.expr(cursor_base) {
                cursor_base = *inner;
            }
            if let Expr::Ident(base_sym) = arena.expr(cursor_base) {
                let bname = arena.text.resolve(*base_sym);
                if let Some(&r_idx) = walk.cursors.get(bname) {
                    if let Some(col) = dir.regions[r_idx].columns.iter().find(|c| c.name == fname) {
                        if !col.ty.optional && col.ty.error_ty.is_none() {
                            return Some(col.ty.name.clone());
                        }
                    }
                    return None;
                }
            } else if let Expr::BitIndex { base: reg_expr, .. } = arena.expr(cursor_base) {
                if let Some(r_idx) = region_index_of_expr(*reg_expr, arena, walk) {
                    if let Some(col) = dir.regions[r_idx].columns.iter().find(|c| c.name == fname) {
                        if !col.ty.optional && col.ty.error_ty.is_none() {
                            return Some(col.ty.name.clone());
                        }
                    }
                    return None;
                }
            }
            // Region metadata properties (`LiveCount`, `Capacity`, `RetiredCount`, `DeltaCount` are `u32`).
            if region_index_of_expr(*base, arena, walk).is_some()
                && matches!(
                    fname,
                    "LiveCount" | "Capacity" | "RetiredCount" | "DeltaCount"
                )
            {
                return Some("u32".to_string());
            }
            // Builtin `Arena` and `Text` properties.
            match infer_expr_type_name(*base, arena, dir, walk).as_deref() {
                Some("Arena") if matches!(fname, "UsedBytes" | "CapacityBytes") => {
                    Some("u32".to_string())
                }
                Some("Text") if fname == "Count" => Some("u32".to_string()),
                _ => None,
            }
        }
        Expr::Call { callee, .. } => match arena.expr(*callee) {
            Expr::Field { base, field } => {
                let method = arena.text.resolve(*field);
                let mut type_base = *base;
                while let Expr::Grouped(inner) = arena.expr(type_base) {
                    type_base = *inner;
                }
                if let Expr::Ident(base_sym) = arena.expr(type_base) {
                    let bname = arena.text.resolve(*base_sym);
                    if bname == "Arena" && method == "Scratch" {
                        return Some("Arena".to_string());
                    }
                    if bname == "Text" && method == "Init" {
                        return Some("Text".to_string());
                    }
                    if method == "Init" && dir.region_index.contains_key(bname) {
                        return Some(bname.to_string());
                    }
                }
                match infer_expr_type_name(*base, arena, dir, walk).as_deref() {
                    Some("Arena") => match method {
                        "ByteAt" => Some("u8".to_string()),
                        "PushU64" | "AllocBytes" => Some("u32".to_string()),
                        "GetU64" => Some("u64".to_string()),
                        _ => None,
                    },
                    Some("Text") if method == "Len" => Some("u32".to_string()),
                    _ => None,
                }
            }
            Expr::Ident(sym) => match arena.text.resolve(*sym) {
                "StrLen" => Some("u32".to_string()),
                "StrByteAt" => Some("u8".to_string()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn conversion_source_range(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
) -> Option<(i128, i128)> {
    if let Some(value) = integer_literal(id, arena) {
        return Some((value, value));
    }
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            conversion_source_range(*inner, arena, dir, walk)
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            let (mut lo, mut hi) = integer_range(walk.var_types.get(name)?)?;
            if let Some(&(guard_lo, guard_hi)) = walk.conversion_bounds.get(name) {
                lo = lo.max(guard_lo);
                hi = hi.min(guard_hi);
            }
            Some((lo, hi))
        }
        _ => {
            let ty = infer_expr_type_name(id, arena, dir, walk)?;
            integer_range(&ty)
        }
    }
}

fn smt_integer(n: i128) -> String {
    if n < 0 {
        format!("(- {})", n.unsigned_abs())
    } else {
        n.to_string()
    }
}

fn emit_conversion_obligation(
    receiver: ExprId,
    target: &str,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let source_range = conversion_source_range(receiver, arena, dir, walk);
    let target_range = integer_range(target);
    let key = expr_key(receiver, arena);
    let mut smt2 = format!(
        "; ProvenTo range check in {}\n(set-logic QF_LIA)\n(declare-const value Int)\n",
        sanitize_smt_comment(&walk.subject)
    );
    if let (Some((lo, hi)), Some((target_lo, target_hi))) = (source_range, target_range) {
        let _ = writeln!(
            smt2,
            "(assert (and (>= value {}) (<= value {})))",
            smt_integer(lo),
            smt_integer(hi)
        );
        let _ = writeln!(
            smt2,
            "(assert (or (< value {}) (> value {})))",
            smt_integer(target_lo),
            smt_integer(target_hi)
        );
    } else {
        // Unknown/float semantics are never certified via an integer approximation.
        smt2.push_str("(assert true)\n");
    }
    smt2.push_str("(check-sat)\n");
    let (raw_status, solver, cex) = solve_or_builtin(&smt2, false, walk.solver, || {
        format!("cannot prove `{}` is representable as `{}`", key, target)
    });
    let (status, cex) = if walk.mode == VerifyMode::Dev && raw_status != ProofStatus::Proven {
        (ProofStatus::CheckedTrap, cex)
    } else {
        (raw_status, cex)
    };
    push_obligation(
        obligations,
        walk.subject.clone(),
        "numeric_conversion_range".to_string(),
        format!("`{}.ProvenTo<{}>()` is in range", key, target),
        smt2,
        status,
        solver,
        cex,
    );
}

fn extract_conversion_bounds(
    id: ExprId,
    truth: bool,
    arena: &AstArena,
    types: &BTreeMap<String, String>,
    bounds: &mut BTreeMap<String, (i128, i128)>,
) {
    if expr_has_call(id, arena) {
        return;
    }
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            extract_conversion_bounds(*inner, truth, arena, types, bounds)
        }
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => extract_conversion_bounds(*rhs, !truth, arena, types, bounds),
        Expr::Binary {
            op: BinaryOp::Or,
            lhs,
            rhs,
        } if !truth => {
            extract_conversion_bounds(*lhs, false, arena, types, bounds);
            extract_conversion_bounds(*rhs, false, arena, types, bounds);
        }
        Expr::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } if truth => {
            extract_conversion_bounds(*lhs, true, arena, types, bounds);
            extract_conversion_bounds(*rhs, true, arena, types, bounds);
        }
        Expr::Binary { op, lhs, rhs } => {
            let Expr::Ident(sym) = arena.expr(*lhs) else {
                return;
            };
            let Some(n) = integer_literal(*rhs, arena) else {
                return;
            };
            let Some((type_lo, type_hi)) = types
                .get(arena.text.resolve(*sym))
                .and_then(|ty| integer_range(ty))
            else {
                return;
            };
            if n < type_lo || n > type_hi {
                return;
            }
            let range = match (*op, truth) {
                (BinaryOp::Lt, true) | (BinaryOp::Ge, false) => {
                    n.checked_sub(1).map(|v| (i128::MIN, v))
                }
                (BinaryOp::Le, true) | (BinaryOp::Gt, false) => Some((i128::MIN, n)),
                (BinaryOp::Gt, true) | (BinaryOp::Le, false) => {
                    n.checked_add(1).map(|v| (v, i128::MAX))
                }
                (BinaryOp::Ge, true) | (BinaryOp::Lt, false) => Some((n, i128::MAX)),
                (BinaryOp::Eq, true) | (BinaryOp::Ne, false) => Some((n, n)),
                _ => None,
            };
            if let Some((lo, hi)) = range {
                let entry = bounds
                    .entry(arena.text.resolve(*sym).to_string())
                    .or_insert((i128::MIN, i128::MAX));
                entry.0 = entry.0.max(lo);
                entry.1 = entry.1.min(hi);
            }
        }
        _ => {}
    }
}

fn refine_conversion_bounds(id: ExprId, truth: bool, arena: &AstArena, walk: &mut FnWalk<'_>) {
    if walk.parallel_depth == 0 {
        extract_conversion_bounds(
            id,
            truth,
            arena,
            &walk.var_types,
            &mut walk.conversion_bounds,
        );
    }
}

fn refine_dominating_guard(id: ExprId, arena: &AstArena, walk: &mut FnWalk<'_>) {
    if walk.parallel_depth == 0 {
        extract_dominating_guard(id, arena, &mut walk.guards);
    }
}

fn walk_stmt(
    stmt_id: StmtId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let is_ghost_stmt = arena.ghost_stmts.contains(&stmt_id);
    if is_ghost_stmt {
        walk.ghost_depth += 1;
    }
    walk_stmt_inner(stmt_id, arena, dir, walk, obligations);
    if is_ghost_stmt {
        walk.ghost_depth -= 1;
    }
}

fn walk_stmt_inner(
    stmt_id: StmtId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    match arena.stmt(stmt_id) {
        Stmt::VarDecl { ty, name, init, .. } => {
            walk_expr(*init, arena, dir, walk, obligations);
            let vname = arena.text.resolve(*name).to_string();
            walk.conversion_bounds.remove(&vname);
            walk.var_types.remove(&vname);
            walk.param_regions.remove(&vname);
            walk.cursors.remove(&vname);
            walk.ref_env.forget_var(&vname);
            if let Some(ty) = ty {
                let preds = effective_refinement_predicates(ty, &dir.type_aliases);
                let base_ty = unwrap_alias_type_ref(ty, &dir.type_aliases);
                if walk.ghost_depth == 0 {
                    refinement::check_typed_value_refinements(
                        &walk.subject,
                        "refinement_init",
                        &format!("local `{vname}`"),
                        ty,
                        *init,
                        arena,
                        walk.module,
                        &walk.ref_env,
                        dir,
                        walk.solver,
                        walk.mode,
                        obligations,
                    );
                }
                walk.ref_env.record_var_type(&vname, ty, dir);
                if !base_ty.optional && base_ty.error_ty.is_none() {
                    if let Some(&r_idx) = dir.region_index.get(&base_ty.name) {
                        walk.param_regions.insert(vname.clone(), r_idx);
                    } else {
                        walk.var_types.insert(vname.clone(), base_ty.name.clone());
                    }
                }
                if walk.ghost_depth > 0 {
                    walk.ref_env.unbounded_int_vars.insert(vname.clone());
                }
                if walk.parallel_depth == 0 {
                    assume_var_eq_contract_expr(&vname, *init, arena, dir, walk);
                    for pred in &preds {
                        walk.ref_env.assume_predicate_for_var(&vname, pred, dir);
                        if let Some((lo, hi)) =
                            refinement::extract_refinement_bounds(pred, &base_ty.name, dir)
                        {
                            let entry = walk
                                .conversion_bounds
                                .entry(vname.clone())
                                .or_insert((i128::MIN, i128::MAX));
                            entry.0 = entry.0.max(lo);
                            entry.1 = entry.1.min(hi);
                        }
                    }
                    if let Expr::Call { callee, args } =
                        arena.expr(refinement::unwrap_grouped(*init, arena))
                    {
                        if let Expr::Ident(sym) =
                            arena.expr(refinement::unwrap_grouped(*callee, arena))
                        {
                            let cname = arena.text.resolve(*sym);
                            if let Some(&fn_idx) = dir.fn_index.get(cname) {
                                let callee_fn =
                                    &walk.module.functions[dir.functions[fn_idx].ast_index];
                                walk.ref_env.assume_callee_return_refinements(
                                    &vname,
                                    callee_fn,
                                    args,
                                    walk.module,
                                    arena,
                                    dir,
                                );
                            }
                        }
                    }
                }
            } else {
                if let Expr::Call { callee, args } =
                    arena.expr(refinement::unwrap_grouped(*init, arena))
                {
                    if let Expr::Ident(sym) = arena.expr(refinement::unwrap_grouped(*callee, arena))
                    {
                        let cname = arena.text.resolve(*sym);
                        if let Some(&fn_idx) = dir.fn_index.get(cname) {
                            let callee_fn = &walk.module.functions[dir.functions[fn_idx].ast_index];
                            let callee_ret = &callee_fn.ret_ty;
                            let base_ret = unwrap_alias_type_ref(callee_ret, &dir.type_aliases);
                            if !base_ret.optional && base_ret.error_ty.is_none() {
                                walk.ref_env.record_inferred_type(&vname, &base_ret.name);
                                walk.var_types.insert(vname.clone(), base_ret.name.clone());
                                if walk.parallel_depth == 0 {
                                    walk.ref_env.assume_callee_return_refinements(
                                        &vname,
                                        callee_fn,
                                        args,
                                        walk.module,
                                        arena,
                                        dir,
                                    );
                                }
                            } else {
                                walk.ref_env.record_var_type(&vname, callee_ret, dir);
                            }
                        }
                    }
                }
                if !walk.var_types.contains_key(&vname) {
                    if let Some(inferred_ty) = infer_expr_type_name(*init, arena, dir, walk) {
                        if let Some(&r_idx) = dir.region_index.get(&inferred_ty) {
                            walk.param_regions.insert(vname.clone(), r_idx);
                        } else {
                            walk.var_types.insert(vname.clone(), inferred_ty.clone());
                            walk.ref_env.record_inferred_type(&vname, &inferred_ty);
                        }
                    }
                }
                if walk.ghost_depth > 0 {
                    walk.ref_env.unbounded_int_vars.insert(vname.clone());
                }
                if walk.parallel_depth == 0 {
                    assume_var_eq_contract_expr(&vname, *init, arena, dir, walk);
                }
            }
        }
        Stmt::Assign { target, op, value } => {
            walk_expr(*target, arena, dir, walk, obligations);
            walk_expr(*value, arena, dir, walk, obligations);
            handle_assign(*target, *op, *value, arena, dir, walk, obligations);
        }
        Stmt::ExprStmt(expr) => {
            let is_precise_region_call = walk.ghost_depth > 0
                || matches!(
                    arena.expr(refinement::unwrap_grouped(*expr, arena)),
                    Expr::Call { callee, args }
                        if !args.iter().any(|&a| expr_has_call(a, arena))
                            && matches!(
                                arena.expr(refinement::unwrap_grouped(*callee, arena)),
                                Expr::Field { base, field }
                                    if matches!(
                                        arena.text.resolve(*field),
                                        "Compact"
                                            | "FreezeBase"
                                            | "Find"
                                            | "FlushDeltas"
                                            | "DiscardDeltas"
                                            | "SweepOrphans"
                                            | "Rollback"
                                            | "Intern"
                                            | "TryIntern"
                                            | "Freeze"
                                            | "AdvancePhase"
                                            | "Sync"
                                            | "Commit"
                                            | "AdviseCold"
                                            | "Reclaim"
                                            | "MigrateTo"
                                    ) && (region_index_of_expr(*base, arena, walk).is_some()
                                        || (arena.text.resolve(*field) == "AdvancePhase"
                                            && matches!(
                                                arena.expr(refinement::unwrap_grouped(*base, arena)),
                                                Expr::Ident(s)
                                                    if dir.phases.contains_key(arena.text.resolve(*s))
                                            )))
                            )
                );
            walk_expr(*expr, arena, dir, walk, obligations);
            if !is_precise_region_call {
                // Calls may mutate tracked locations; drop guards fail-closed.
                walk.guards.clear();
            }
        }
        Stmt::Return(Some(expr)) => {
            walk_expr(*expr, arena, dir, walk, obligations);
            if walk.ghost_depth == 0 {
                refinement::check_typed_value_refinements(
                    &walk.subject,
                    "refinement_return",
                    &format!("return value of `{}`", walk.subject),
                    walk.ret_ty,
                    *expr,
                    arena,
                    walk.module,
                    &walk.ref_env,
                    dir,
                    walk.solver,
                    walk.mode,
                    obligations,
                );
            }
            if !walk.fn_ensures.is_empty() {
                verify_fn_ensures_at_exit(Some(*expr), arena, dir, walk, obligations);
            }
            walk.guards.clear();
        }
        Stmt::Return(None) => {
            if !walk.fn_ensures.is_empty() {
                verify_fn_ensures_at_exit(None, arena, dir, walk, obligations);
            }
        }
        Stmt::Break => {
            if let Some(ctx) = walk.active_loops.last().and_then(|o| o.as_ref()).cloned() {
                let inv_refs: Vec<&ContractClause> = ctx.invariants.iter().collect();
                if !inv_refs.is_empty() {
                    let all_ok = check_loop_invariants(
                        &inv_refs,
                        "loop_invariant_step",
                        "holds at break exit",
                        arena,
                        dir,
                        walk,
                        obligations,
                    );
                    if !all_ok {
                        if let Some(Some(top)) = walk.active_loops.last_mut() {
                            top.break_inv_failed = true;
                        }
                    }
                }
            }
        }
        Stmt::Continue => {
            if let Some(ctx) = walk.active_loops.last().and_then(|o| o.as_ref()).cloned() {
                let snap = walk.snapshot();
                if let Some(step_id) = ctx.for_step {
                    walk_stmt(step_id, arena, dir, walk, obligations);
                } else if let Some((ref var_name, ref elem_ty, is_written)) = ctx.for_range_var {
                    if !is_written {
                        apply_for_range_increment(var_name, elem_ty, walk);
                    }
                }
                let inv_refs: Vec<&ContractClause> = ctx.invariants.iter().collect();
                let _ = check_loop_invariants(
                    &inv_refs,
                    "loop_invariant_step",
                    "is preserved at continue",
                    arena,
                    dir,
                    walk,
                    obligations,
                );
                let snap_refs: Vec<DecreasesSnapshot<'_>> = ctx
                    .dec_snaps
                    .iter()
                    .map(|(c, e, p)| (c, e.clone(), p.clone()))
                    .collect();
                check_loop_decreases_step(&snap_refs, arena, dir, walk, obligations);
                walk.restore(snap);
            }
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let mut patterns = BTreeSet::new();
            let mut outs = BTreeSet::new();
            condition_bindings(*cond, arena, &mut patterns, &mut outs);
            let types = walk.var_types.clone();
            walk_expr(*cond, arena, dir, walk, obligations);
            walk_if(*cond, then_body, else_body, arena, dir, walk, obligations);
            for name in patterns.difference(&outs) {
                if let Some(ty) = types.get(name) {
                    walk.var_types.insert(name.clone(), ty.clone());
                }
            }
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            walk_expr(*init, arena, dir, walk, obligations);
            let reg_idx = extract_region_get_index(*init, arena, walk);
            let snap = walk.snapshot();
            let mut written = BTreeSet::new();

            // Walk `with` body with bound cursor/local
            let vname = arena.text.resolve(*var).to_string();
            forget_binding(*var, arena, walk);
            walk.cursors.remove(&vname);
            if let Some(r_idx) = reg_idx {
                walk.cursors.insert(vname, r_idx);
            }
            walk.nest_depth = snap.nest_depth + 1;
            walk_stmts(body, arena, dir, walk, obligations);
            collect_written_locations(body, arena, dir, walk, &mut written);
            let body_deltas = walk.col_deltas.clone();
            let body_taint = walk.conservation_tainted.clone();

            // Walk `else` body from pre-`with` snapshot
            walk.restore(snap.clone_snapshot());
            walk.nest_depth = snap.nest_depth + 1;
            walk_stmts(else_body, arena, dir, walk, obligations);
            collect_written_locations(else_body, arena, dir, walk, &mut written);

            for col in body_deltas.keys().chain(walk.col_deltas.keys()) {
                if body_deltas.get(col) != walk.col_deltas.get(col)
                    || snap.nest_depth != walk.nest_depth
                {
                    walk.conservation_tainted.insert(col.clone());
                }
            }
            for col in body_taint {
                walk.conservation_tainted.insert(col);
            }
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            invalidate_locations(walk, &written);
            walk.conversion_bounds.clear();
        }
        Stmt::Switch { scrutinee, arms } => {
            walk_expr(*scrutinee, arena, dir, walk, obligations);
            let snap = walk.snapshot();
            let mut written = BTreeSet::new();
            for arm in arms {
                walk.restore(snap.clone_snapshot());
                if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                    walk_expr(pattern, arena, dir, walk, obligations);
                }
                if let Some(binding) = arm.pattern.binding() {
                    forget_binding(binding, arena, walk);
                }
                walk.nest_depth = snap.nest_depth + 1;
                walk_stmts(&arm.body, arena, dir, walk, obligations);
                collect_written_locations(&arm.body, arena, dir, walk, &mut written);
            }
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            invalidate_locations(walk, &written);
            walk.conversion_bounds.clear();
        }
        Stmt::While { cond, body } => {
            if let Some(loop_contracts) =
                arena.loop_contracts.get(&stmt_id).filter(|c| !c.is_empty())
            {
                walk_verified_while(*cond, body, loop_contracts, arena, dir, walk, obligations);
            } else {
                // The condition is evaluated repeatedly, including after body writes.
                walk.conversion_bounds.clear();
                walk.ref_env.clear_premises();
                walk_expr(*cond, arena, dir, walk, obligations);
                walk_loop(None, None, body, arena, dir, walk, obligations);
            }
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(loop_contracts) =
                arena.loop_contracts.get(&stmt_id).filter(|c| !c.is_empty())
            {
                walk_verified_for(
                    *init,
                    *cond,
                    *step,
                    body,
                    loop_contracts,
                    arena,
                    dir,
                    walk,
                    obligations,
                );
            } else {
                let pre_for = walk.snapshot();
                let init_decl_name = init.and_then(|init_id| match arena.stmt(init_id) {
                    Stmt::VarDecl { name, .. } => Some(arena.text.resolve(*name).to_string()),
                    _ => None,
                });
                if let Some(init) = init {
                    walk_stmt(*init, arena, dir, walk, obligations);
                }
                walk.conversion_bounds.clear();
                walk.ref_env.clear_premises();
                if let Some(cond) = cond {
                    walk_expr(*cond, arena, dir, walk, obligations);
                }
                walk_loop(None, *step, body, arena, dir, walk, obligations);
                let mut written = BTreeSet::new();
                if let Some(i) = init {
                    collect_written_locations(&[*i], arena, dir, walk, &mut written);
                }
                collect_written_locations(body, arena, dir, walk, &mut written);
                if let Some(s) = step {
                    collect_written_locations(&[*s], arena, dir, walk, &mut written);
                }
                if let Some(ref decl_name) = init_decl_name {
                    written.remove(decl_name);
                }
                let tainted = walk.conservation_tainted.clone();
                walk.restore(pre_for);
                walk.conservation_tainted.extend(tainted);
                invalidate_locations(walk, &written);
                walk.conversion_bounds.clear();
            }
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            if let Some(loop_contracts) =
                arena.loop_contracts.get(&stmt_id).filter(|c| !c.is_empty())
            {
                walk_verified_for_range(
                    *var,
                    *start,
                    *end,
                    body,
                    loop_contracts,
                    arena,
                    dir,
                    walk,
                    obligations,
                );
            } else {
                walk_expr(*start, arena, dir, walk, obligations);
                walk_expr(*end, arena, dir, walk, obligations);
                let var_name = arena.text.resolve(*var).to_string();
                let elem_ty = infer_expr_type_name(*start, arena, dir, walk)
                    .or_else(|| infer_expr_type_name(*end, arena, dir, walk))
                    .unwrap_or_else(|| "u64".to_string());
                let start_range = conversion_source_range(*start, arena, dir, walk);
                let end_range = conversion_source_range(*end, arena, dir, walk);
                let end_key = expr_key(*end, arena);

                let snap = walk.snapshot();
                let mut written = BTreeSet::new();
                collect_written_locations(body, arena, dir, walk, &mut written);

                walk.nest_depth = snap.nest_depth + 1;
                walk.guards.clear();
                walk.conversion_bounds.clear();
                walk.ref_env.invalidate_vars(&written);
                walk.var_types.insert(var_name.clone(), elem_ty.clone());
                walk.ref_env.record_inferred_type(&var_name, &elem_ty);
                if !written.contains(&var_name) {
                    let empty = BTreeMap::new();
                    let mut vs = BTreeSet::new();
                    if let Some(s_smt) = refinement::lower_int_expr(
                        *start,
                        arena,
                        dir,
                        &empty,
                        &walk.ref_env.var_scalar_types,
                        &mut vs,
                    ) {
                        if vs.iter().all(|v| !written.contains(v)) {
                            let mut pvars = vs;
                            pvars.insert(var_name.clone());
                            walk.ref_env.premises.push(refinement::RefinementPremise {
                                smt: format!(
                                    "(>= {} {})",
                                    refinement::smt_var_name(&var_name),
                                    s_smt
                                ),
                                vars: pvars,
                            });
                        }
                    }
                    let mut ve = BTreeSet::new();
                    if let Some(e_smt) = refinement::lower_int_expr(
                        *end,
                        arena,
                        dir,
                        &empty,
                        &walk.ref_env.var_scalar_types,
                        &mut ve,
                    ) {
                        if !written.contains(&end_key) && ve.iter().all(|v| !written.contains(v)) {
                            let mut pvars = ve;
                            pvars.insert(var_name.clone());
                            walk.ref_env.premises.push(refinement::RefinementPremise {
                                smt: format!(
                                    "(< {} {})",
                                    refinement::smt_var_name(&var_name),
                                    e_smt
                                ),
                                vars: pvars,
                            });
                        }
                    }
                }
                if !written.contains(&end_key) {
                    walk.guards
                        .insert(GuardFact::Ge(end_key.clone(), var_name.clone()));
                }
                if let (Some((s_lo, _)), Some((_, e_hi))) = (start_range, end_range) {
                    if !written.contains(&var_name) && !written.contains(&end_key) && s_lo < e_hi {
                        walk.conversion_bounds
                            .insert(var_name.clone(), (s_lo, e_hi - 1));
                    }
                }
                walk.active_loops.push(None);
                walk_stmts(body, arena, dir, walk, obligations);
                walk.active_loops.pop();
                let tainted = walk.conservation_tainted.clone();
                walk.restore(snap);
                walk.conservation_tainted.extend(tainted);
                invalidate_locations(walk, &written);
                walk.conversion_bounds.clear();
            }
        }
        Stmt::Defer { body } => {
            // `defer` executes at scope exit after arbitrary subsequent mutations.
            let snap = walk.snapshot();
            walk.nest_depth = snap.nest_depth + 1;
            walk.guards.clear();
            walk.conversion_bounds.clear();
            walk.ref_env.clear_premises();
            walk_stmts(body, arena, dir, walk, obligations);
            let mut written = BTreeSet::new();
            collect_written_locations(body, arena, dir, walk, &mut written);
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            invalidate_locations(walk, &written);
            walk.conversion_bounds.clear();
        }
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            body,
            ..
        } => {
            if let Some(loop_contracts) =
                arena.loop_contracts.get(&stmt_id).filter(|c| !c.is_empty())
            {
                walk_verified_foreach(
                    *parallel,
                    *var,
                    *region_expr,
                    body,
                    loop_contracts,
                    arena,
                    dir,
                    walk,
                    obligations,
                );
            } else {
                walk_expr(*region_expr, arena, dir, walk, obligations);
                let snap = walk.snapshot();
                forget_binding(*var, arena, walk);
                walk.cursors.remove(arena.text.resolve(*var));
                bind_foreach_cursor(*var, *region_expr, arena, walk);
                walk.nest_depth = snap.nest_depth + 1;
                if *parallel {
                    walk.parallel_depth += 1;
                }
                // Pre-loop guards do not dominate later iterations.
                walk.guards.clear();
                walk.conversion_bounds.clear();
                walk.ref_env.clear_premises();
                walk.active_loops.push(None);
                walk_stmts(body, arena, dir, walk, obligations);
                walk.active_loops.pop();
                let mut written = BTreeSet::new();
                collect_written_locations(body, arena, dir, walk, &mut written);
                let tainted = walk.conservation_tainted.clone();
                walk.restore(snap);
                walk.conservation_tainted.extend(tainted);
                invalidate_locations(walk, &written);
                walk.conversion_bounds.clear();
            }
        }
        Stmt::Parallel(body) => {
            let snap = walk.snapshot();
            walk.nest_depth = snap.nest_depth + 1;
            walk.parallel_depth += 1;
            walk.guards.clear();
            walk.conversion_bounds.clear();
            walk.ref_env.clear_premises();
            walk_stmts(body, arena, dir, walk, obligations);
            let mut written = BTreeSet::new();
            collect_written_locations(body, arena, dir, walk, &mut written);
            let tainted = walk.conservation_tainted.clone();
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            invalidate_locations(walk, &written);
            walk.guards.clear();
            walk.conversion_bounds.clear();
        }
        Stmt::GhostBlock(body) => {
            walk_ghost_block(body, arena, dir, walk, obligations);
        }
        Stmt::Snapshot { region_expr, body } => {
            walk_expr(*region_expr, arena, dir, walk, obligations);
            let snap = walk.snapshot();
            walk.nest_depth = snap.nest_depth + 1;
            walk_stmts(body, arena, dir, walk, obligations);
            let mut written = BTreeSet::new();
            collect_written_locations(body, arena, dir, walk, &mut written);
            let mut tainted = walk.conservation_tainted.clone();
            for col in walk.col_deltas.keys() {
                if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                    tainted.insert(col.clone());
                }
            }
            walk.restore(snap);
            walk.conservation_tainted.extend(tainted);
            invalidate_locations(walk, &written);
            let target_root = smt_assign_root(*region_expr, arena);
            if let Some(r_idx) = region_index_of_expr(*region_expr, arena, walk) {
                invalidate_region_facts(walk, dir, r_idx, target_root.as_deref());
            } else if let Some(root) = target_root {
                invalidate_location(walk, &root);
                walk.guards.clear();
            } else {
                walk.guards.clear();
            }
            walk.conversion_bounds.clear();
        }
    }
}

impl WalkSnapshot {
    fn clone_snapshot(&self) -> WalkSnapshot {
        WalkSnapshot {
            param_regions: self.param_regions.clone(),
            var_types: self.var_types.clone(),
            cursors: self.cursors.clone(),
            guards: self.guards.clone(),
            conversion_bounds: self.conversion_bounds.clone(),
            ref_env: self.ref_env.clone(),
            col_deltas: self.col_deltas.clone(),
            conservation_tainted: self.conservation_tainted.clone(),
            nest_depth: self.nest_depth,
            parallel_depth: self.parallel_depth,
            ghost_depth: self.ghost_depth,
        }
    }
}

fn walk_if(
    cond: ExprId,
    then_body: &[StmtId],
    else_body: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    // Bind `if (!a.TryGet(id, out var src)) { return err ...; }`
    if let Some((reg_var, out_var, negated)) = extract_try_get(cond, arena) {
        if negated && body_always_exits(then_body, arena) {
            if let Some(&r_idx) = walk.param_regions.get(&reg_var) {
                walk.cursors.insert(out_var, r_idx);
            }
        }
    }

    let then_exits = body_always_exits(then_body, arena);
    let else_exits = !else_body.is_empty() && body_always_exits(else_body, arena);

    // Dominating early-return guard: `if (cond) { return ...; }` with no else.
    if else_body.is_empty() && then_exits {
        refine_dominating_guard(cond, arena, walk);
        let snap = walk.snapshot();
        refine_conversion_bounds(cond, true, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, true, arena, dir);
        }
        walk_stmts(then_body, arena, dir, walk, obligations);
        let mut then_taint = walk.conservation_tainted.clone();
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                then_taint.insert(col.clone());
            }
        }
        walk.restore(snap);
        walk.conservation_tainted.extend(then_taint);
        // Cursors bound by TryGet must survive the restore of the then-path.
        if let Some((reg_var, out_var, negated)) = extract_try_get(cond, arena) {
            if negated {
                if let Some(&r_idx) = walk.param_regions.get(&reg_var) {
                    walk.cursors.insert(out_var, r_idx);
                }
            }
        }
        refine_dominating_guard(cond, arena, walk);
        refine_conversion_bounds(cond, false, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, false, arena, dir);
        }
        return;
    }

    // `if (cond) { ... } else { return ...; }`: then-path is dominated by cond.
    if then_exits && else_exits {
        let snap = walk.snapshot();
        refine_conversion_bounds(cond, true, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, true, arena, dir);
        }
        walk_stmts(then_body, arena, dir, walk, obligations);
        let mut taint = walk.conservation_tainted.clone();
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                taint.insert(col.clone());
            }
        }
        walk.restore(snap.clone_snapshot());
        refine_conversion_bounds(cond, false, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, false, arena, dir);
        }
        walk_stmts(else_body, arena, dir, walk, obligations);
        taint.extend(walk.conservation_tainted.iter().cloned());
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                taint.insert(col.clone());
            }
        }
        walk.restore(snap);
        walk.conservation_tainted.extend(taint);
        walk.conversion_bounds.clear();
        return;
    }

    if !then_exits && else_exits {
        let snap = walk.snapshot();
        refine_dominating_guard(cond, arena, walk);
        refine_conversion_bounds(cond, true, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, true, arena, dir);
        }
        walk.nest_depth = snap.nest_depth;
        walk_stmts(then_body, arena, dir, walk, obligations);
        let mut written = BTreeSet::new();
        collect_written_locations(then_body, arena, dir, walk, &mut written);
        let mut taint = walk.conservation_tainted.clone();
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                taint.insert(col.clone());
            }
        }
        walk.restore(snap.clone_snapshot());
        refine_conversion_bounds(cond, false, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, false, arena, dir);
        }
        walk_stmts(else_body, arena, dir, walk, obligations);
        taint.extend(walk.conservation_tainted.iter().cloned());
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                taint.insert(col.clone());
            }
        }
        walk.restore(snap);
        walk.conservation_tainted.extend(taint);
        invalidate_locations(walk, &written);
        walk.conversion_bounds.clear();
        return;
    }

    if then_exits && !else_exits && !else_body.is_empty() {
        let snap = walk.snapshot();
        refine_conversion_bounds(cond, true, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, true, arena, dir);
        }
        walk_stmts(then_body, arena, dir, walk, obligations);
        let mut then_taint = walk.conservation_tainted.clone();
        for col in walk.col_deltas.keys() {
            if walk.col_deltas.get(col) != snap.col_deltas.get(col) {
                then_taint.insert(col.clone());
            }
        }
        walk.restore(snap);
        walk.conservation_tainted.extend(then_taint);
        refine_dominating_guard(cond, arena, walk);
        refine_conversion_bounds(cond, false, arena, walk);
        if walk.parallel_depth == 0 {
            walk.ref_env.assume_cond_expr(cond, false, arena, dir);
        }
        walk_scoped_stmts(else_body, arena, dir, walk, obligations);
        return;
    }

    // General branch: walk both sides, then invalidate writes and drop inner guards.
    let snap = walk.snapshot();
    let mut pre_written = BTreeSet::new();
    collect_written_locations(then_body, arena, dir, walk, &mut pre_written);
    collect_written_locations(else_body, arena, dir, walk, &mut pre_written);
    let can_join = !then_exits
        && !else_exits
        && walk.parallel_depth == 0
        && walk.has_active_contracts()
        && walk.ref_env.premises.len() < 32;
    let written_scalars: Vec<String> = if can_join {
        pre_written
            .iter()
            .filter(|v| snap.ref_env.var_is_bool.contains_key(*v))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let do_branch_join = can_join && !written_scalars.is_empty() && written_scalars.len() <= 8;

    let mut join_base_env = None;
    let mut join_base_len = 0usize;
    let mut join_pre_map: Vec<(String, String)> = Vec::new();
    if do_branch_join {
        let mut base_env = snap.ref_env.clone();
        for v in &written_scalars {
            let pre_v = walk.fresh_ssa_var(&format!("pre_{v}"));
            if let Some(ty) = base_env.var_scalar_types.get(v).cloned() {
                base_env.var_scalar_types.insert(pre_v.clone(), ty);
            }
            if let Some(&ib) = base_env.var_is_bool.get(v) {
                base_env.var_is_bool.insert(pre_v.clone(), ib);
            }
            if base_env.unbounded_int_vars.contains(v) {
                base_env.unbounded_int_vars.insert(pre_v.clone());
            }
            if base_env.unbounded_upper_vars.contains(v) {
                base_env.unbounded_upper_vars.insert(pre_v.clone());
            }
            rename_var_in_premises(&mut base_env.premises, v, &pre_v);
            join_pre_map.push((v.clone(), pre_v));
        }
        join_base_len = base_env.premises.len();
        join_base_env = Some(base_env);
    }

    if let Some(ref base_env) = join_base_env {
        walk.ref_env = base_env.clone();
        for (v, pre_v) in &join_pre_map {
            let mut pvars = BTreeSet::new();
            pvars.insert(v.clone());
            pvars.insert(pre_v.clone());
            walk.ref_env.premises.push(refinement::RefinementPremise {
                smt: format!(
                    "(= {} {})",
                    refinement::smt_var_name(v),
                    refinement::smt_var_name(pre_v)
                ),
                vars: pvars,
            });
        }
    }
    walk.nest_depth = snap.nest_depth + 1;
    refine_conversion_bounds(cond, true, arena, walk);
    if walk.parallel_depth == 0 {
        assume_contract_cond_expr(cond, true, arena, dir, walk);
    }
    walk_stmts(then_body, arena, dir, walk, obligations);
    let mut written = BTreeSet::new();
    collect_written_locations(then_body, arena, dir, walk, &mut written);
    let then_deltas = walk.col_deltas.clone();
    let then_taint = walk.conservation_tainted.clone();
    let then_join_env = if join_base_env.is_some() && walk.ref_env.premises.len() >= join_base_len {
        Some(walk.ref_env.clone())
    } else {
        None
    };

    walk.restore(snap.clone_snapshot());
    if let Some(ref base_env) = join_base_env {
        walk.ref_env = base_env.clone();
        for (v, pre_v) in &join_pre_map {
            let mut pvars = BTreeSet::new();
            pvars.insert(v.clone());
            pvars.insert(pre_v.clone());
            walk.ref_env.premises.push(refinement::RefinementPremise {
                smt: format!(
                    "(= {} {})",
                    refinement::smt_var_name(v),
                    refinement::smt_var_name(pre_v)
                ),
                vars: pvars,
            });
        }
    }
    walk.nest_depth = snap.nest_depth + 1;
    refine_conversion_bounds(cond, false, arena, walk);
    if walk.parallel_depth == 0 {
        assume_contract_cond_expr(cond, false, arena, dir, walk);
    }
    walk_stmts(else_body, arena, dir, walk, obligations);
    collect_written_locations(else_body, arena, dir, walk, &mut written);
    let else_join_env = if join_base_env.is_some() && walk.ref_env.premises.len() >= join_base_len {
        Some(walk.ref_env.clone())
    } else {
        None
    };

    // Conditional updates do not preserve a unique happy-path delta.
    for col in then_deltas.keys().chain(walk.col_deltas.keys()) {
        if then_deltas.get(col) != walk.col_deltas.get(col) || snap.nest_depth != walk.nest_depth {
            walk.conservation_tainted.insert(col.clone());
        }
    }
    for col in then_taint {
        walk.conservation_tainted.insert(col);
    }
    let snap_ref_env_is_bool = snap.ref_env.var_is_bool.clone();
    walk.restore(WalkSnapshot {
        param_regions: snap.param_regions,
        var_types: snap.var_types,
        cursors: snap.cursors,
        guards: snap.guards,
        conversion_bounds: snap.conversion_bounds,
        ref_env: snap.ref_env,
        col_deltas: snap.col_deltas,
        conservation_tainted: walk.conservation_tainted.clone(),
        nest_depth: snap.nest_depth,
        parallel_depth: snap.parallel_depth,
        ghost_depth: snap.ghost_depth,
    });
    invalidate_locations(walk, &written);
    walk.conversion_bounds.clear();

    if let (Some(mut base_env), Some(then_env), Some(else_env)) =
        (join_base_env, then_join_env, else_join_env)
    {
        let then_prefix_ok = then_env.premises[..join_base_len]
            .iter()
            .zip(&base_env.premises)
            .all(|(a, b)| a.smt == b.smt);
        let else_prefix_ok = else_env.premises[..join_base_len]
            .iter()
            .zip(&base_env.premises)
            .all(|(a, b)| a.smt == b.smt);
        if then_prefix_ok && else_prefix_ok {
            // Drop any non-scalar written locations from base_env before re-attaching.
            let non_scalar_written: BTreeSet<String> = written
                .iter()
                .filter(|w| !written_scalars.contains(*w))
                .cloned()
                .collect();
            if !non_scalar_written.is_empty() {
                base_env.invalidate_vars(&non_scalar_written);
                base_env.premises.retain(|p| {
                    !p.vars
                        .iter()
                        .any(|v| non_scalar_written.iter().any(|k| key_mentions_var(v, k)))
                });
            }
            let mut then_slice = then_env.premises[join_base_len..].to_vec();
            let mut else_slice = else_env.premises[join_base_len..].to_vec();
            // Alpha-rename any block-local variables introduced inside a branch so they never
            // collide with subsequent locals of the same name.
            alpha_rename_branch_locals(
                &mut then_slice,
                &then_env,
                &snap_ref_env_is_bool,
                walk,
                &mut base_env,
            );
            alpha_rename_branch_locals(
                &mut else_slice,
                &else_env,
                &snap_ref_env_is_bool,
                walk,
                &mut base_env,
            );
            if !then_slice.is_empty() && !else_slice.is_empty() {
                let (then_smt, then_vars) = conjoin_premises(&then_slice);
                let (else_smt, else_vars) = conjoin_premises(&else_slice);
                let mut all_vars = then_vars;
                all_vars.extend(else_vars);
                for (k, v) in &then_env.var_scalar_types {
                    if k.starts_with("__ssa_") {
                        base_env
                            .var_scalar_types
                            .entry(k.clone())
                            .or_insert_with(|| v.clone());
                    }
                }
                for (k, &v) in &then_env.var_is_bool {
                    if k.starts_with("__ssa_") {
                        base_env.var_is_bool.entry(k.clone()).or_insert(v);
                    }
                }
                for (k, v) in &else_env.var_scalar_types {
                    if k.starts_with("__ssa_") {
                        base_env
                            .var_scalar_types
                            .entry(k.clone())
                            .or_insert_with(|| v.clone());
                    }
                }
                for (k, &v) in &else_env.var_is_bool {
                    if k.starts_with("__ssa_") {
                        base_env.var_is_bool.entry(k.clone()).or_insert(v);
                    }
                }
                for k in &then_env.unbounded_int_vars {
                    if k.starts_with("__ssa_") || written_scalars.contains(k) {
                        base_env.unbounded_int_vars.insert(k.clone());
                    }
                }
                for k in &else_env.unbounded_int_vars {
                    if k.starts_with("__ssa_") || written_scalars.contains(k) {
                        base_env.unbounded_int_vars.insert(k.clone());
                    }
                }
                for k in &then_env.unbounded_upper_vars {
                    if k.starts_with("__ssa_") || written_scalars.contains(k) {
                        base_env.unbounded_upper_vars.insert(k.clone());
                    }
                }
                for k in &else_env.unbounded_upper_vars {
                    if k.starts_with("__ssa_") || written_scalars.contains(k) {
                        base_env.unbounded_upper_vars.insert(k.clone());
                    }
                }
                base_env.premises.push(refinement::RefinementPremise {
                    smt: format!("(or {then_smt} {else_smt})"),
                    vars: all_vars,
                });
                walk.ref_env = base_env;
            }
        }
    }
}

fn walk_loop(
    init: Option<StmtId>,
    step: Option<StmtId>,
    body: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    if let Some(init_id) = init {
        walk_stmt(init_id, arena, dir, walk, obligations);
    }
    let snap = walk.snapshot();
    walk.nest_depth = snap.nest_depth + 1;
    // A guard before the loop does not dominate later iterations after a write.
    walk.guards.clear();
    walk.conversion_bounds.clear();
    walk.ref_env.clear_premises();
    walk.active_loops.push(None);
    walk_stmts(body, arena, dir, walk, obligations);
    walk.active_loops.pop();
    if let Some(step_id) = step {
        walk_stmt(step_id, arena, dir, walk, obligations);
    }
    let mut written = BTreeSet::new();
    collect_written_locations(body, arena, dir, walk, &mut written);
    if let Some(step_id) = step {
        collect_written_locations(&[step_id], arena, dir, walk, &mut written);
    }
    for col in walk.col_deltas.keys() {
        if !snap.col_deltas.contains_key(col)
            || snap.col_deltas.get(col) != walk.col_deltas.get(col)
        {
            walk.conservation_tainted.insert(col.clone());
        }
    }
    let tainted = walk.conservation_tainted.clone();
    walk.restore(snap);
    walk.conservation_tainted.extend(tainted);
    invalidate_locations(walk, &written);
    walk.conversion_bounds.clear();
}

fn bind_foreach_cursor(
    var: dekker_front::ast::SymId,
    region_expr: ExprId,
    arena: &AstArena,
    walk: &mut FnWalk<'_>,
) {
    let vname = arena.text.resolve(var).to_string();
    if let Some(r_idx) = region_index_of_expr(region_expr, arena, walk) {
        walk.cursors.insert(vname, r_idx);
    }
}

fn extract_region_get_index(
    mut expr_id: ExprId,
    arena: &AstArena,
    walk: &FnWalk<'_>,
) -> Option<usize> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Call { callee, .. } = arena.expr(expr_id) {
        let mut cu = *callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        if let Expr::Field { base, field } = arena.expr(cu) {
            if arena.text.resolve(*field) == "Get" {
                return region_index_of_expr(*base, arena, walk);
            }
        }
    }
    None
}

fn region_index_of_expr(expr_id: ExprId, arena: &AstArena, walk: &FnWalk<'_>) -> Option<usize> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            region_index_of_expr(*inner, arena, walk)
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            walk.param_regions.get(name).copied()
        }
        _ => None,
    }
}

fn handle_assign(
    target: ExprId,
    op: AssignOp,
    value: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    // Verify refinement obligations if assigning to a refined local/param, struct field, or region column.
    let unwrapped_target = refinement::unwrap_grouped(target, arena);
    let assign_ident = match arena.expr(unwrapped_target) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        _ => None,
    };
    let mut is_ghost_col = false;
    let mut ghost_col_target: Option<(String, String, String, String)> = None;
    if let Some(ref vname) = assign_ident {
        if walk.ghost_depth == 0 {
            if let Some(decl_ty) = walk.ref_env.var_declared_tys.get(vname).cloned() {
                let direct_preds = effective_refinement_predicates(&decl_ty, &dir.type_aliases);
                let payload_preds =
                    effective_payload_refinement_predicates(&decl_ty, &dir.type_aliases);
                if !payload_preds.is_empty() {
                    match op {
                        AssignOp::Assign => {
                            refinement::check_typed_value_refinements(
                                &walk.subject,
                                "refinement_assign",
                                &format!("assignment to `{vname}`"),
                                &decl_ty,
                                value,
                                arena,
                                walk.module,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                        AssignOp::AddAssign => {
                            refinement::check_compound_assign_refinements(
                                &walk.subject,
                                vname,
                                Some("+"),
                                value,
                                &direct_preds,
                                arena,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                        AssignOp::SubAssign => {
                            refinement::check_compound_assign_refinements(
                                &walk.subject,
                                vname,
                                Some("-"),
                                value,
                                &direct_preds,
                                arena,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                        AssignOp::MulAssign | AssignOp::DivAssign => {
                            refinement::check_compound_assign_refinements(
                                &walk.subject,
                                vname,
                                None,
                                value,
                                &direct_preds,
                                arena,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                    }
                }
            }
        }
    } else if let Expr::Field { base, field } = arena.expr(unwrapped_target) {
        let fname = arena.text.resolve(*field);
        if let Some((reg_name, col_name, target_key)) =
            resolve_column_target(unwrapped_target, arena, dir, walk)
        {
            if let Some(col) = dir
                .regions
                .iter()
                .find(|r| r.name == reg_name)
                .and_then(|r| r.columns.iter().find(|c| c.name == col_name))
            {
                is_ghost_col = col.is_ghost;
                if is_ghost_col {
                    let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
                    if !base_ty.optional && base_ty.error_ty.is_none() {
                        ghost_col_target = Some((
                            reg_name.clone(),
                            col_name.clone(),
                            target_key.clone(),
                            base_ty.name,
                        ));
                    }
                }
                if !is_ghost_col && walk.ghost_depth == 0 {
                    let preds = effective_payload_refinement_predicates(&col.ty, &dir.type_aliases);
                    if !preds.is_empty() {
                        if matches!(op, AssignOp::Assign) {
                            refinement::check_typed_value_refinements(
                                &walk.subject,
                                "refinement_assign",
                                &format!("column `{reg_name}.{col_name}`"),
                                &col.ty,
                                value,
                                arena,
                                walk.module,
                                &walk.ref_env,
                                dir,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        } else {
                            refinement::emit_unlowerable_refinement(
                                &walk.subject,
                                "refinement_assign",
                                &format!("column `{reg_name}.{col_name}`"),
                                &preds,
                                walk.solver,
                                walk.mode,
                                obligations,
                            );
                        }
                    }
                    if col.packed_bits.is_some() {
                        silicon_vc::verify_packed_bits_write(
                            &reg_name,
                            col,
                            op,
                            &target_key,
                            value,
                            arena,
                            dir,
                            walk,
                            obligations,
                        );
                    }
                }
            }
        } else if walk.ghost_depth == 0 {
            if let Some(bty) = infer_expr_type_name(*base, arena, dir, walk) {
                if let Some(&s_idx) = dir.struct_index.get(&bty) {
                    if let Some(fld) = walk.module.structs[s_idx]
                        .fields
                        .iter()
                        .find(|f| f.name == fname)
                    {
                        let preds =
                            effective_payload_refinement_predicates(&fld.ty, &dir.type_aliases);
                        if !preds.is_empty() {
                            if matches!(op, AssignOp::Assign) {
                                refinement::check_typed_value_refinements(
                                    &walk.subject,
                                    "refinement_assign",
                                    &format!("field `{bty}.{fname}`"),
                                    &fld.ty,
                                    value,
                                    arena,
                                    walk.module,
                                    &walk.ref_env,
                                    dir,
                                    walk.solver,
                                    walk.mode,
                                    obligations,
                                );
                            } else {
                                refinement::emit_unlowerable_refinement(
                                    &walk.subject,
                                    "refinement_assign",
                                    &format!("field `{bty}.{fname}`"),
                                    &preds,
                                    walk.solver,
                                    walk.mode,
                                    obligations,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // Prepare SSA symbolic assignment BEFORE invalidating `walk.ref_env`, so self-referencing
    // updates (`x = x + 1`, `x += 1`, `ghost_acc += 1`) preserve exact pre-state equalities.
    let erase_runtime_checks = is_ghost_col || walk.ghost_depth > 0;
    let ssa_target_name: Option<String> = if let Some(ref vname) = assign_ident {
        if erase_runtime_checks {
            walk.ref_env.unbounded_int_vars.insert(vname.clone());
        }
        Some(vname.clone())
    } else if let Some((_, _, ref gkey, ref gty)) = ghost_col_target {
        walk.ref_env.record_inferred_type(gkey, gty);
        walk.ref_env.unbounded_int_vars.insert(gkey.clone());
        Some(gkey.clone())
    } else {
        None
    };
    let mut pending_ssa = if walk.parallel_depth == 0 {
        ssa_target_name
            .as_deref()
            .and_then(|vname| prepare_ssa_assign(vname, op, value, arena, dir, walk))
    } else {
        None
    };

    let resolved = if erase_runtime_checks {
        None
    } else {
        resolve_walk_unsigned_target(unwrapped_target, arena, dir, walk)
    };
    if let Some((col_ty, col_name, target_key)) = resolved {
        let val_key = expr_key(value, arena);
        let mut t_spans = vec![(arena.expr_span(target).start, arena.expr_span(target).end)];
        let usp = (
            arena.expr_span(unwrapped_target).start,
            arena.expr_span(unwrapped_target).end,
        );
        if !t_spans.contains(&usp) {
            t_spans.push(usp);
        }
        match op {
            AssignOp::SubAssign => {
                emit_underflow_obligation(
                    walk,
                    &col_ty,
                    &target_key,
                    &val_key,
                    value,
                    t_spans,
                    arena,
                    obligations,
                );
                if let Some(cname) = col_name {
                    if walk.nest_depth > 0 {
                        walk.conservation_tainted.insert(cname.clone());
                    }
                    walk.col_deltas
                        .entry(cname)
                        .or_default()
                        .push((-1, val_key.clone()));
                }
                invalidate_location(walk, &target_key);
            }
            AssignOp::AddAssign => {
                emit_overflow_obligation(
                    walk,
                    &col_ty,
                    &target_key,
                    &val_key,
                    value,
                    t_spans,
                    arena,
                    obligations,
                );
                if let Some(cname) = col_name {
                    if walk.nest_depth > 0 {
                        walk.conservation_tainted.insert(cname.clone());
                    }
                    walk.col_deltas
                        .entry(cname)
                        .or_default()
                        .push((1, val_key.clone()));
                }
                invalidate_location(walk, &target_key);
            }
            AssignOp::Assign => {
                // Plain assignment can destroy conservation of the column sum.
                if let Some(cname) = col_name {
                    walk.conservation_tainted.insert(cname);
                }
                invalidate_location(walk, &target_key);
            }
            AssignOp::MulAssign | AssignOp::DivAssign => {
                let smt2 = format!(
                    "; Unsupported unsigned assignment on `{}` in `{}`\n(set-logic QF_BV)\n(declare-const lhs (_ BitVec 8))\n(assert (= (bvudiv lhs lhs) lhs))\n(check-sat)\n",
                    sanitize_smt_comment(&target_key),
                    sanitize_smt_comment(&walk.subject)
                );
                let (status, solver_name, cex) =
                    solve_or_builtin(&smt2, false, walk.solver, || {
                        format!(
                            "assignment operator on `{}` is not a recognized overflow/underflow VC",
                            target_key
                        )
                    });
                push_obligation(
                    obligations,
                    walk.subject.clone(),
                    "unsupported_assign".to_string(),
                    format!("unsupported assignment to `{}`", target_key),
                    smt2,
                    status,
                    solver_name,
                    cex,
                );
                if let Some(cname) = col_name {
                    walk.conservation_tainted.insert(cname);
                }
                invalidate_location(walk, &target_key);
            }
        }
    } else {
        // Even non-unsigned writes can invalidate guards that mention this location.
        let key = expr_key(target, arena);
        invalidate_location(walk, &key);
        if !erase_runtime_checks
            && matches!(
                op,
                AssignOp::Assign | AssignOp::MulAssign | AssignOp::DivAssign
            )
        {
            if let Some((_, col_name, _)) = resolve_column_target(target, arena, dir, walk) {
                if matches!(op, AssignOp::Assign) {
                    walk.conservation_tainted.insert(col_name);
                }
            }
        }
    }
    if !erase_runtime_checks {
        let written_append_delta_region = if let Some((reg_name, col_name, target_key)) =
            resolve_column_target(unwrapped_target, arena, dir, walk)
        {
            invalidate_dependent_derived_columns(walk, dir, &reg_name, &col_name, &target_key);
            dir.region_index.get(&reg_name).copied()
        } else {
            region_index_of_assign_target(unwrapped_target, arena, walk)
        };
        if let Some(r_idx) = written_append_delta_region {
            invalidate_region_delta_count(walk, dir, r_idx, None);
        }
    }
    if let Some((ref reg_name, ref col_name, ref gkey, _)) = ghost_col_target {
        // Sound aliasing invalidation (A-H2): writing `r[i].G` or `cur.G` may alias any
        // other indexed or cursor access to column `G` on region `reg_name`.
        if let Some(&r_idx) = dir.region_index.get(reg_name) {
            let mut alias_keys = BTreeSet::new();
            for (alias, &idx) in &walk.param_regions {
                if idx == r_idx {
                    alias_keys.insert(format!("{alias}[].{col_name}"));
                }
            }
            for (cur, &idx) in &walk.cursors {
                if idx == r_idx {
                    alias_keys.insert(format!("{cur}.{col_name}"));
                }
            }
            if let Some((_, ref rhs_vars)) = pending_ssa {
                if rhs_vars
                    .iter()
                    .any(|v| v != gkey && alias_keys.iter().any(|k| key_mentions_var(v, k)))
                {
                    pending_ssa = None;
                }
            }
            invalidate_locations(walk, &alias_keys);
        }
    }
    if let (Some(vname), Some((rhs_smt, mut rhs_vars))) = (ssa_target_name, pending_ssa) {
        rhs_vars.insert(vname.clone());
        walk.ref_env.premises.push(refinement::RefinementPremise {
            smt: format!("(= {} {})", refinement::smt_var_name(&vname), rhs_smt),
            vars: rhs_vars,
        });
    }
    if let Some(ref vname) = assign_ident {
        if walk.parallel_depth == 0 {
            if let Some(decl_ty) = walk.ref_env.var_declared_tys.get(vname).cloned() {
                for pred in effective_refinement_predicates(&decl_ty, &dir.type_aliases) {
                    walk.ref_env.assume_predicate_for_var(vname, &pred, dir);
                }
            }
            if matches!(op, AssignOp::Assign) {
                if let Expr::Call { callee, args } =
                    arena.expr(refinement::unwrap_grouped(value, arena))
                {
                    if let Expr::Ident(sym) = arena.expr(refinement::unwrap_grouped(*callee, arena))
                    {
                        let cname = arena.text.resolve(*sym);
                        if let Some(&fn_idx) = dir.fn_index.get(cname) {
                            let callee_fn = &walk.module.functions[dir.functions[fn_idx].ast_index];
                            walk.ref_env.assume_callee_return_refinements(
                                vname,
                                callee_fn,
                                args,
                                walk.module,
                                arena,
                                dir,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_underflow_obligation(
    walk: &FnWalk<'_>,
    col_ty: &str,
    target_key: &str,
    val_key: &str,
    value: ExprId,
    target_spans: Vec<(u32, u32)>,
    arena: &AstArena,
    obligations: &mut Vec<ProofObligation>,
) {
    let bit_width = unsigned_bit_width(col_ty).unwrap_or(64);
    let guarded = is_zero_literal(value, arena)
        || walk
            .guards
            .contains(&GuardFact::Ge(target_key.to_string(), val_key.to_string()));
    let smt2 = emit_bv_sub_smt2(&walk.subject, target_key, val_key, bit_width, guarded);
    let (raw_status, solver_name, raw_cex) = solve_or_builtin(&smt2, guarded, walk.solver, || {
        format!(
            "{} = 0, {} = 1 -> unsigned {} underflow (missing guard `if ({} < {})`)",
            target_key, val_key, col_ty, target_key, val_key
        )
    });
    let (status, cex) = if walk.mode == VerifyMode::Dev && raw_status == ProofStatus::Failed {
        (
            ProofStatus::CheckedTrap,
            Some(format!(
                "dev-mode runtime trap enabled ({}); add guard for --release proof",
                raw_cex.unwrap_or_default()
            )),
        )
    } else {
        (raw_status, raw_cex)
    };
    let ob_idx = obligations.len();
    push_obligation(
        obligations,
        walk.subject.clone(),
        "underflow_guard".to_string(),
        format!("`{} -= {}` is underflow-free", target_key, val_key),
        smt2,
        status,
        solver_name,
        cex,
    );
    walk.p31_arith_guard_spans.borrow_mut().insert(
        ob_idx,
        (
            target_spans,
            "underflow_guard".to_string(),
            target_key.contains('.') || target_key.contains('['),
        ),
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_overflow_obligation(
    walk: &FnWalk<'_>,
    col_ty: &str,
    target_key: &str,
    val_key: &str,
    value: ExprId,
    target_spans: Vec<(u32, u32)>,
    arena: &AstArena,
    obligations: &mut Vec<ProofObligation>,
) {
    let bit_width = unsigned_bit_width(col_ty).unwrap_or(64);
    let guarded = is_zero_literal(value, arena)
        || walk.guards.contains(&GuardFact::AddSafe(
            target_key.to_string(),
            val_key.to_string(),
        ));
    let smt2 = emit_bv_add_smt2(&walk.subject, target_key, val_key, bit_width, guarded);
    let (raw_status, solver_name, raw_cex) = solve_or_builtin(&smt2, guarded, walk.solver, || {
        format!(
            "{} = {}.MaxValue, {} = 1 -> unsigned {} overflow (missing guard `if ({} > {}.MaxValue - {})`)",
            target_key, col_ty, val_key, col_ty, target_key, col_ty, val_key
        )
    });
    let (status, cex) = if walk.mode == VerifyMode::Dev && raw_status == ProofStatus::Failed {
        (
            ProofStatus::CheckedTrap,
            Some(format!(
                "dev-mode runtime trap enabled ({}); add guard for --release proof",
                raw_cex.unwrap_or_default()
            )),
        )
    } else {
        (raw_status, raw_cex)
    };
    let ob_idx = obligations.len();
    push_obligation(
        obligations,
        walk.subject.clone(),
        "overflow_guard".to_string(),
        format!("`{} += {}` is overflow-free", target_key, val_key),
        smt2,
        status,
        solver_name,
        cex,
    );
    walk.p31_arith_guard_spans.borrow_mut().insert(
        ob_idx,
        (
            target_spans,
            "overflow_guard".to_string(),
            target_key.contains('.') || target_key.contains('['),
        ),
    );
}

fn key_mentions_var(expr_k: &str, var: &str) -> bool {
    if let Some((prefix, suffix)) = var.split_once("[]") {
        if let Some(after_open) = expr_k
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('['))
        {
            if let Some(close) = after_open.find(']') {
                let tail = &after_open[close + 1..];
                if tail == suffix
                    || tail
                        .strip_prefix(suffix)
                        .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
                {
                    return true;
                }
            }
        }
        return false;
    }
    if var.ends_with('[') {
        return expr_k.starts_with(var);
    }
    if expr_k == var {
        return true;
    }
    if expr_k
        .strip_prefix(var)
        .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
    {
        return true;
    }
    matches!(
        (expr_k.find('['), expr_k.find(']')),
        (Some(open), Some(close)) if open < close && &expr_k[open + 1..close] == var
    )
}

fn invalidate_location(walk: &mut FnWalk<'_>, key: &str) {
    walk.conversion_bounds.remove(key);
    walk.ref_env.invalidate_var(key);
    walk.ref_env
        .premises
        .retain(|p| !p.vars.iter().any(|v| key_mentions_var(v, key)));
    walk.guards.retain(|g| match g {
        GuardFact::Ge(lhs, rhs) | GuardFact::AddSafe(lhs, rhs) => {
            !key_mentions_var(lhs, key) && !key_mentions_var(rhs, key)
        }
    });
}

fn invalidate_locations(walk: &mut FnWalk<'_>, keys: &BTreeSet<String>) {
    walk.ref_env.invalidate_vars(keys);
    for key in keys {
        invalidate_location(walk, key);
    }
}

fn collect_region_aliases(walk: &FnWalk<'_>, r_idx: usize, out: &mut BTreeSet<String>) {
    for (name, &idx) in &walk.param_regions {
        if idx == r_idx {
            out.insert(name.clone());
        }
    }
    for (name, &idx) in &walk.cursors {
        if idx == r_idx {
            out.insert(name.clone());
        }
    }
}

fn is_known_smt_builtin(name: &str) -> bool {
    name == "PrintLn"
        || dekker_dir::check::AGENT_BUILTINS
            .iter()
            .any(|(b, _, _)| *b == name)
}

fn collect_non_monotonic_region_aliases(
    walk: &FnWalk<'_>,
    dir: &DirModule,
    out: &mut BTreeSet<String>,
) {
    let mut affected = BTreeSet::new();
    for &r_idx in walk.param_regions.values().chain(walk.cursors.values()) {
        if dir
            .regions
            .get(r_idx)
            .is_some_and(|r| !r.is_explicit_monotonic)
        {
            affected.insert(r_idx);
        }
    }
    for r_idx in affected {
        collect_region_aliases(walk, r_idx, out);
    }
}

fn invalidate_non_monotonic_regions(walk: &mut FnWalk<'_>, dir: &DirModule) {
    let mut affected = BTreeSet::new();
    for &r_idx in walk.param_regions.values().chain(walk.cursors.values()) {
        if dir
            .regions
            .get(r_idx)
            .is_some_and(|r| !r.is_explicit_monotonic)
        {
            affected.insert(r_idx);
        }
    }
    for r_idx in affected {
        invalidate_region_facts(walk, dir, r_idx, None);
    }
}

fn invalidate_region_facts(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
) {
    let mut keys = BTreeSet::new();
    if let Some(root) = base_root {
        keys.insert(root.to_string());
    }
    collect_region_aliases(walk, r_idx, &mut keys);
    invalidate_locations(walk, &keys);
    walk.ref_env.premises.retain(|p| {
        !p.vars
            .iter()
            .any(|v| keys.iter().any(|k| key_mentions_var(v, k)))
    });
    if let Some(reg) = dir.regions.get(r_idx) {
        for col in &reg.columns {
            walk.conservation_tainted.insert(col.name.clone());
        }
    }
}

fn collect_region_spawn_metadata_keys(
    walk: &FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
    out: &mut BTreeSet<String>,
) {
    let mut aliases = BTreeSet::new();
    if let Some(root) = base_root {
        aliases.insert(root.to_string());
    }
    for (name, &idx) in &walk.param_regions {
        if idx == r_idx {
            aliases.insert(name.clone());
        }
    }
    let is_resizable = dir.regions.get(r_idx).is_some_and(|r| r.is_resizable);
    for alias in aliases {
        out.insert(format!("{alias}.LiveCount"));
        out.insert(format!("{alias}.RetiredCount"));
        if is_resizable {
            out.insert(format!("{alias}.Capacity"));
        }
    }
}

fn invalidate_region_spawn_metadata(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
) {
    let mut keys = BTreeSet::new();
    collect_region_spawn_metadata_keys(walk, dir, r_idx, base_root, &mut keys);
    invalidate_locations(walk, &keys);
}

fn taint_region_conservation(walk: &mut FnWalk<'_>, dir: &DirModule, r_idx: usize) {
    if let Some(reg) = dir.regions.get(r_idx) {
        for col in &reg.columns {
            walk.conservation_tainted.insert(col.name.clone());
        }
    }
}

fn collect_region_column_span_keys(
    walk: &FnWalk<'_>,
    r_idx: usize,
    base_root: Option<&str>,
    col_name: Option<&str>,
    out: &mut BTreeSet<String>,
) {
    let mut aliases = BTreeSet::new();
    if let Some(root) = base_root {
        aliases.insert(root.to_string());
    }
    for (name, &idx) in &walk.param_regions {
        if idx == r_idx {
            aliases.insert(name.clone());
        }
    }
    for alias in aliases {
        out.insert(format!("{alias}["));
    }
    for (cur_name, &idx) in &walk.cursors {
        if idx == r_idx {
            if let Some(col) = col_name {
                out.insert(format!("{cur_name}.{col}"));
            } else {
                out.insert(cur_name.clone());
            }
        }
    }
}

fn invalidate_region_column_span(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
    col_name: Option<&str>,
) {
    let mut keys = BTreeSet::new();
    collect_region_column_span_keys(walk, r_idx, base_root, col_name, &mut keys);
    invalidate_locations(walk, &keys);
    walk.ref_env.premises.retain(|p| {
        !p.vars
            .iter()
            .any(|v| keys.iter().any(|k| key_mentions_var(v, k)))
    });
    if let Some(col) = col_name {
        walk.conservation_tainted.insert(col.to_string());
    } else {
        taint_region_conservation(walk, dir, r_idx);
    }
}

fn collect_region_delta_count_keys(
    walk: &FnWalk<'_>,
    r_idx: usize,
    base_root: Option<&str>,
    out: &mut BTreeSet<String>,
) {
    let mut aliases = BTreeSet::new();
    if let Some(root) = base_root {
        aliases.insert(root.to_string());
    }
    for (name, &idx) in &walk.param_regions {
        if idx == r_idx {
            aliases.insert(name.clone());
        }
    }
    for alias in aliases {
        out.insert(format!("{alias}.DeltaCount"));
    }
}

fn invalidate_region_delta_count(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
) {
    if dir.regions.get(r_idx).is_some_and(|r| r.is_append_delta) {
        let mut keys = BTreeSet::new();
        collect_region_delta_count_keys(walk, r_idx, base_root, &mut keys);
        invalidate_locations(walk, &keys);
    }
}

fn region_index_of_assign_target(
    expr_id: ExprId,
    arena: &AstArena,
    walk: &FnWalk<'_>,
) -> Option<usize> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            region_index_of_assign_target(*inner, arena, walk)
        }
        Expr::Field { base, .. } | Expr::BitIndex { base, .. } | Expr::BitSlice { base, .. } => {
            region_index_of_assign_target(*base, arena, walk)
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            walk.cursors
                .get(name)
                .copied()
                .or_else(|| walk.param_regions.get(name).copied())
        }
        _ => None,
    }
}

fn collect_region_delta_keys(
    walk: &FnWalk<'_>,
    r_idx: usize,
    base_root: Option<&str>,
    out: &mut BTreeSet<String>,
) {
    collect_region_column_span_keys(walk, r_idx, base_root, None, out);
    collect_region_delta_count_keys(walk, r_idx, base_root, out);
}

fn invalidate_region_deltas(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
) {
    let mut keys = BTreeSet::new();
    collect_region_delta_keys(walk, r_idx, base_root, &mut keys);
    invalidate_locations(walk, &keys);
    walk.ref_env.premises.retain(|p| {
        !p.vars
            .iter()
            .any(|v| keys.iter().any(|k| key_mentions_var(v, k)))
    });
    taint_region_conservation(walk, dir, r_idx);
}

fn collect_dependent_derived_keys(
    walk: &FnWalk<'_>,
    dir: &DirModule,
    reg_name: &str,
    written_col: &str,
    out: &mut BTreeSet<String>,
) {
    let Some(&r_idx) = dir.region_index.get(reg_name) else {
        return;
    };
    let Some(reg) = dir.regions.get(r_idx) else {
        return;
    };
    for col in &reg.columns {
        if col.derived_expr.is_some() && col.derived_deps.contains(written_col) {
            for (alias, &idx) in &walk.param_regions {
                if idx == r_idx {
                    out.insert(format!("{alias}[].{}", col.name));
                }
            }
            for (cur, &idx) in &walk.cursors {
                if idx == r_idx {
                    out.insert(format!("{cur}.{}", col.name));
                }
            }
        }
    }
}

fn invalidate_dependent_derived_columns(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    reg_name: &str,
    written_col: &str,
    target_key: &str,
) {
    let Some(&r_idx) = dir.region_index.get(reg_name) else {
        return;
    };
    let Some(reg) = dir.regions.get(r_idx) else {
        return;
    };
    let dependent_cols: Vec<String> = reg
        .columns
        .iter()
        .filter(|c| c.derived_expr.is_some() && c.derived_deps.contains(written_col))
        .map(|c| c.name.clone())
        .collect();
    if dependent_cols.is_empty() {
        return;
    }
    let key_prefix = target_key
        .strip_suffix(written_col)
        .and_then(|s| s.strip_suffix('.'));
    let mut keys = BTreeSet::new();
    for dcol in &dependent_cols {
        walk.conservation_tainted.insert(dcol.clone());
        if let Some(prefix) = key_prefix {
            keys.insert(format!("{prefix}.{dcol}"));
        }
    }
    collect_dependent_derived_keys(walk, dir, reg_name, written_col, &mut keys);
    invalidate_locations(walk, &keys);
}

fn collect_region_compact_keys(
    walk: &FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
    args: &[ExprId],
    arena: &AstArena,
    out: &mut BTreeSet<String>,
) {
    // Receiver `r_idx`: invalidate `{alias}.RetiredCount`, indexed slot accesses `{alias}[`,
    // and all cursors on `r_idx`, while preserving `{alias}.LiveCount` and `{alias}.Capacity`.
    let mut recv_aliases = BTreeSet::new();
    if let Some(root) = base_root {
        recv_aliases.insert(root.to_string());
    }
    for (name, &idx) in &walk.param_regions {
        if idx == r_idx {
            recv_aliases.insert(name.clone());
        }
    }
    for alias in recv_aliases {
        out.insert(format!("{alias}.RetiredCount"));
        out.insert(format!("{alias}["));
    }
    for (cur_name, &idx) in &walk.cursors {
        if idx == r_idx {
            out.insert(cur_name.clone());
        }
    }

    // Dependent args `ref dep`: invalidate only FK columns targeting `r_idx` on every
    // alias/cursor of `dep_idx`, preserving `dep.LiveCount`, `dep.Capacity`, `dep.RetiredCount`,
    // and all non-FK columns of `dep`.
    let Some(target_reg) = dir.regions.get(r_idx) else {
        return;
    };
    let target_name = target_reg.name.as_str();
    for &arg_id in args {
        let mut au = arg_id;
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(au) {
            au = *inner;
        }
        if let Some(dep_idx) = region_index_of_expr(au, arena, walk) {
            if let Some(dep_reg) = dir.regions.get(dep_idx) {
                let fk_cols = dekker_dir::region_fk_col_indices(
                    dep_reg,
                    target_name,
                    &walk.module.type_aliases,
                );
                let mut dep_param_aliases = BTreeSet::new();
                if let Some(root) = smt_assign_root(au, arena) {
                    dep_param_aliases.insert(root);
                }
                for (name, &idx) in &walk.param_regions {
                    if idx == dep_idx {
                        dep_param_aliases.insert(name.clone());
                    }
                }
                let dep_cursors: Vec<String> = walk
                    .cursors
                    .iter()
                    .filter_map(|(name, &idx)| (idx == dep_idx).then_some(name.clone()))
                    .collect();
                for col_idx in fk_cols {
                    let col_name = &dep_reg.columns[col_idx].name;
                    for alias in &dep_param_aliases {
                        out.insert(format!("{alias}[].{col_name}"));
                    }
                    for cur in &dep_cursors {
                        out.insert(format!("{cur}.{col_name}"));
                    }
                }
            }
        }
    }
}

fn invalidate_region_compact(
    walk: &mut FnWalk<'_>,
    dir: &DirModule,
    r_idx: usize,
    base_root: Option<&str>,
    args: &[ExprId],
    arena: &AstArena,
) {
    let mut keys = BTreeSet::new();
    collect_region_compact_keys(walk, dir, r_idx, base_root, args, arena, &mut keys);
    invalidate_locations(walk, &keys);
    // Do NOT taint non-FK receiver columns in `conservation_tainted`: compaction packs live
    // slots without modifying live row values or counts. Taint self-FK columns on the receiver
    // and FK columns on dependent args since their handles are rewritten (and stale FKs may
    // be zeroed to `DK_ID_NONE`).
    if let Some(target_reg) = dir.regions.get(r_idx) {
        let target_name = target_reg.name.as_str();
        for col_idx in
            dekker_dir::region_fk_col_indices(target_reg, target_name, &walk.module.type_aliases)
        {
            walk.conservation_tainted
                .insert(target_reg.columns[col_idx].name.clone());
        }
        for &arg_id in args {
            let mut au = arg_id;
            while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(au) {
                au = *inner;
            }
            if let Some(dep_idx) = region_index_of_expr(au, arena, walk) {
                if let Some(dep_reg) = dir.regions.get(dep_idx) {
                    for col_idx in dekker_dir::region_fk_col_indices(
                        dep_reg,
                        target_name,
                        &walk.module.type_aliases,
                    ) {
                        walk.conservation_tainted
                            .insert(dep_reg.columns[col_idx].name.clone());
                    }
                }
            }
        }
    }
}

fn collect_written_expr_locations(
    expr_id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    out: &mut BTreeSet<String>,
) {
    match arena.expr(expr_id) {
        Expr::OutVar(sym) => {
            out.insert(arena.text.resolve(*sym).to_string());
        }
        Expr::Call { callee, args } => {
            collect_written_expr_locations(*callee, arena, dir, walk, out);
            for &a in args {
                collect_written_expr_locations(a, arena, dir, walk, out);
            }
            let callee_u = refinement::unwrap_grouped(*callee, arena);
            let mut matched = false;
            match arena.expr(callee_u) {
                Expr::Ident(sym) => {
                    let cname = arena.text.resolve(*sym);
                    if let Some(&fn_idx) = dir.fn_index.get(cname) {
                        matched = true;
                        let f = &walk.module.functions[dir.functions[fn_idx].ast_index];
                        for (idx, p) in f.params.iter().enumerate() {
                            if matches!(p.mode, ParamMode::Ref | ParamMode::Out) {
                                if let Some(&arg_id) = args.get(idx) {
                                    if let Some(root) = smt_assign_root(arg_id, arena) {
                                        out.insert(root);
                                    }
                                }
                            }
                        }
                        for eff in &dir.functions[fn_idx].inferred_effects {
                            if eff.access == dekker_dir::ColumnAccess::Destroy {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    collect_region_aliases(walk, r_idx, out);
                                }
                            } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    collect_region_spawn_metadata_keys(walk, dir, r_idx, None, out);
                                }
                            } else if eff.access == dekker_dir::ColumnAccess::Write {
                                if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                    if dir.regions.get(r_idx).is_some_and(|r| r.is_append_delta) {
                                        collect_region_delta_count_keys(walk, r_idx, None, out);
                                    }
                                }
                            }
                        }
                    } else if !is_known_smt_builtin(cname)
                        && !dir.pipeline_index.contains_key(cname)
                    {
                        collect_non_monotonic_region_aliases(walk, dir, out);
                    }
                }
                Expr::Field { base, field } => {
                    let mname = arena.text.resolve(*field);
                    if matches!(
                        mname,
                        "FlipFrame"
                            | "Destroy"
                            | "Release"
                            | "Drop"
                            | "PageFlip"
                            | "PageFlipSwap"
                            | "SweepOrphans"
                            | "Rollback"
                            | "Reclaim"
                    ) {
                        matched = true;
                        if let Some(root) = smt_assign_root(*base, arena) {
                            out.insert(root);
                        }
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            collect_region_aliases(walk, r_idx, out);
                        }
                        if matches!(mname, "PageFlip" | "PageFlipSwap") {
                            for &arg_id in args {
                                if let Some(root) = smt_assign_root(arg_id, arena) {
                                    out.insert(root);
                                }
                                if let Some(src_idx) = region_index_of_expr(arg_id, arena, walk) {
                                    collect_region_aliases(walk, src_idx, out);
                                }
                            }
                        }
                    } else if mname == "MigrateTo" {
                        matched = true;
                        for &arg_id in args {
                            if let Some(root) = smt_assign_root(arg_id, arena) {
                                out.insert(root);
                            }
                            if let Some(dst_idx) = region_index_of_expr(arg_id, arena, walk) {
                                collect_region_aliases(walk, dst_idx, out);
                            }
                        }
                    } else if mname == "Compact" {
                        matched = true;
                        let base_root = smt_assign_root(*base, arena);
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            collect_region_compact_keys(
                                walk,
                                dir,
                                r_idx,
                                base_root.as_deref(),
                                args,
                                arena,
                                out,
                            );
                        } else if let Some(root) = base_root {
                            out.insert(root);
                        }
                    } else if matches!(
                        mname,
                        "Spawn"
                            | "SpawnDefault"
                            | "TrySpawn"
                            | "TrySpawnDefault"
                            | "AcquireOwned"
                            | "TryAcquireOwned"
                            | "Intern"
                            | "TryIntern"
                    ) && region_index_of_expr(*base, arena, walk).is_some()
                    {
                        matched = true;
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            let base_root = smt_assign_root(*base, arena);
                            collect_region_spawn_metadata_keys(
                                walk,
                                dir,
                                r_idx,
                                base_root.as_deref(),
                                out,
                            );
                        }
                    } else if matches!(mname, "FlushDeltas" | "DiscardDeltas")
                        && region_index_of_expr(*base, arena, walk).is_some()
                    {
                        matched = true;
                        if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                            let base_root = smt_assign_root(*base, arena);
                            collect_region_delta_keys(walk, r_idx, base_root.as_deref(), out);
                        }
                    } else if matches!(
                        mname,
                        "FreezeBase"
                            | "Find"
                            | "Freeze"
                            | "AdvancePhase"
                            | "Sync"
                            | "Commit"
                            | "AdviseCold"
                    ) && (region_index_of_expr(*base, arena, walk).is_some()
                        || (mname == "AdvancePhase"
                            && matches!(
                                arena.expr(refinement::unwrap_grouped(*base, arena)),
                                Expr::Ident(s) if dir.phases.contains_key(arena.text.resolve(*s))
                            )))
                    {
                        matched = true;
                    } else if mname == "ColumnSpan" && args.len() == 1 {
                        matched = true;
                        let base_root = smt_assign_root(*base, arena);
                        let is_ro_recv = base_root
                            .as_deref()
                            .is_some_and(|name| walk.in_params.contains(name));
                        if !is_ro_recv {
                            if let Some(r_idx) = region_index_of_expr(*base, arena, walk) {
                                let col_name = match arena.expr(args[0]) {
                                    Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
                                    _ => None,
                                };
                                collect_region_column_span_keys(
                                    walk,
                                    r_idx,
                                    base_root.as_deref(),
                                    col_name.as_deref(),
                                    out,
                                );
                            }
                        }
                    } else if let Some(recv_ty) = infer_expr_type_name(*base, arena, dir, walk) {
                        let label = format!("{recv_ty}.{mname}");
                        if let Some(effs) = dir.impl_method_effects.get(&label) {
                            matched = true;
                            for eff in effs {
                                if eff.access == dekker_dir::ColumnAccess::Destroy {
                                    if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                        collect_region_aliases(walk, r_idx, out);
                                    }
                                } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                    if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                        collect_region_spawn_metadata_keys(
                                            walk, dir, r_idx, None, out,
                                        );
                                    }
                                } else if eff.access == dekker_dir::ColumnAccess::Write {
                                    if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                        if dir.regions.get(r_idx).is_some_and(|r| r.is_append_delta)
                                        {
                                            collect_region_delta_count_keys(walk, r_idx, None, out);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        for (key, effs) in &dir.impl_method_effects {
                            if key.rsplit_once('.').is_some_and(|(_, m)| m == mname) {
                                for eff in effs {
                                    if eff.access == dekker_dir::ColumnAccess::Destroy {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            collect_region_aliases(walk, r_idx, out);
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Spawn {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            collect_region_spawn_metadata_keys(
                                                walk, dir, r_idx, None, out,
                                            );
                                        }
                                    } else if eff.access == dekker_dir::ColumnAccess::Write {
                                        if let Some(&r_idx) = dir.region_index.get(&eff.region) {
                                            if dir
                                                .regions
                                                .get(r_idx)
                                                .is_some_and(|r| r.is_append_delta)
                                            {
                                                collect_region_delta_count_keys(
                                                    walk, r_idx, None, out,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {
                    collect_non_monotonic_region_aliases(walk, dir, out);
                }
            }
            if !matched {
                for &arg_id in args {
                    if let Some(root) = smt_assign_root(arg_id, arena) {
                        out.insert(root);
                    }
                }
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::NumericConversion { receiver: base, .. } => {
            collect_written_expr_locations(*base, arena, dir, walk, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_written_expr_locations(*base, arena, dir, walk, out);
            collect_written_expr_locations(*bit, arena, dir, walk, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_written_expr_locations(*base, arena, dir, walk, out);
            collect_written_expr_locations(*hi, arena, dir, walk, out);
            collect_written_expr_locations(*lo, arena, dir, walk, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_written_expr_locations(*lhs, arena, dir, walk, out);
            collect_written_expr_locations(*rhs, arena, dir, walk, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, e) in fields {
                collect_written_expr_locations(e, arena, dir, walk, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_written_expr_locations(*scrutinee, arena, dir, walk, out);
            for arm in arms {
                collect_written_expr_locations(arm.value, arena, dir, walk, out);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_written_expr_locations(*e, arena, dir, walk, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_written_locations(
    stmts: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    out: &mut BTreeSet<String>,
) {
    for &stmt_id in stmts {
        match arena.stmt(stmt_id) {
            Stmt::VarDecl { init, .. } => {
                collect_written_expr_locations(*init, arena, dir, walk, out);
            }
            Stmt::Assign { target, value, .. } => {
                out.insert(expr_key(*target, arena));
                if let Some(root) = smt_assign_root(*target, arena) {
                    out.insert(root);
                }
                let written_region = if let Some((reg_name, col_name, _)) =
                    resolve_column_target(*target, arena, dir, walk)
                {
                    collect_dependent_derived_keys(walk, dir, &reg_name, &col_name, out);
                    dir.region_index.get(&reg_name).copied()
                } else {
                    region_index_of_assign_target(*target, arena, walk)
                };
                if let Some(r_idx) = written_region {
                    if dir.regions.get(r_idx).is_some_and(|r| r.is_append_delta) {
                        collect_region_delta_count_keys(walk, r_idx, None, out);
                    }
                }
                collect_written_expr_locations(*value, arena, dir, walk, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_written_expr_locations(*e, arena, dir, walk, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_written_expr_locations(*cond, arena, dir, walk, out);
                collect_written_locations(then_body, arena, dir, walk, out);
                collect_written_locations(else_body, arena, dir, walk, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_written_expr_locations(*init, arena, dir, walk, out);
                collect_written_locations(body, arena, dir, walk, out);
                collect_written_locations(else_body, arena, dir, walk, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_written_expr_locations(*scrutinee, arena, dir, walk, out);
                for arm in arms {
                    collect_written_locations(&arm.body, arena, dir, walk, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_written_expr_locations(*cond, arena, dir, walk, out);
                collect_written_locations(body, arena, dir, walk, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_written_expr_locations(*start, arena, dir, walk, out);
                collect_written_expr_locations(*end, arena, dir, walk, out);
                collect_written_locations(body, arena, dir, walk, out);
            }
            Stmt::Defer { body }
            | Stmt::Foreach { body, .. }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body) => {
                collect_written_locations(body, arena, dir, walk, out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_written_expr_locations(*region_expr, arena, dir, walk, out);
                if let Some(root) = smt_assign_root(*region_expr, arena) {
                    out.insert(root);
                }
                if let Some(r_idx) = region_index_of_expr(*region_expr, arena, walk) {
                    collect_region_aliases(walk, r_idx, out);
                }
                collect_written_locations(body, arena, dir, walk, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_written_locations(&[*i], arena, dir, walk, out);
                }
                if let Some(c) = cond {
                    collect_written_expr_locations(*c, arena, dir, walk, out);
                }
                collect_written_locations(body, arena, dir, walk, out);
                if let Some(s) = step {
                    collect_written_locations(&[*s], arena, dir, walk, out);
                }
            }
            _ => {}
        }
    }
}

fn resolve_walk_unsigned_target(
    expr_id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
) -> Option<(String, Option<String>, String)> {
    if let Some((region, col, key)) = resolve_column_target(expr_id, arena, dir, walk) {
        let ty = dir
            .regions
            .iter()
            .find(|r| r.name == region)
            .and_then(|r| r.columns.iter().find(|c| c.name == col))
            .map(|c| c.ty.name.clone())
            .unwrap_or_else(|| "u64".to_string());
        if unsigned_bit_width(&ty).is_some() {
            return Some((ty, Some(col), key));
        }
        return None;
    }
    if let Expr::Ident(sym) = arena.expr(expr_id) {
        let name = arena.text.resolve(*sym);
        if let Some(ty) = walk.var_types.get(name) {
            if unsigned_bit_width(ty).is_some() {
                return Some((ty.clone(), None, name.to_string()));
            }
        }
    }
    None
}

fn resolve_column_target(
    expr_id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
) -> Option<(String, String, String)> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            resolve_column_target(*inner, arena, dir, walk)
        }
        Expr::Field { base, field } => {
            let cname = arena.text.resolve(*field);
            let mut b = *base;
            while let Expr::Grouped(inner) = arena.expr(b) {
                b = *inner;
            }
            match arena.expr(b) {
                Expr::Ident(base_sym) => {
                    let bname = arena.text.resolve(*base_sym);
                    if let Some(&r_idx) = walk.cursors.get(bname) {
                        let reg = &dir.regions[r_idx];
                        if reg.columns.iter().any(|c| c.name == cname) {
                            return Some((
                                reg.name.clone(),
                                cname.to_string(),
                                format!("{}.{}", bname, cname),
                            ));
                        }
                    }
                }
                Expr::BitIndex { base: reg_expr, .. } => {
                    if let Some(r_idx) = region_index_of_expr(*reg_expr, arena, walk) {
                        let reg = &dir.regions[r_idx];
                        if reg.columns.iter().any(|c| c.name == cname) {
                            return Some((
                                reg.name.clone(),
                                cname.to_string(),
                                expr_key(expr_id, arena),
                            ));
                        }
                    }
                }
                _ => {}
            }
            None
        }
        _ => None,
    }
}

fn verify_conservation_ensures(
    subject: &str,
    col_name: &str,
    deltas: Option<&Vec<(i8, String)>>,
    tainted: bool,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let entries = deltas.cloned().unwrap_or_default();
    // Symbolic algebraic cancellation over term counts
    let mut term_counts: BTreeMap<String, i64> = BTreeMap::new();
    for (sign, term) in &entries {
        *term_counts.entry(term.clone()).or_insert(0) += i64::from(*sign);
    }
    term_counts.retain(|_, count| *count != 0);
    // Any plain assignment, or a conditional/loop update, taints conservation
    // unless a later unmatched +=/-= still leaves a residual (also a failure).
    let conserved = !tainted && term_counts.is_empty();

    // Build real QF_LIA SMT-LIB2 conservation proof script
    let mut smt2 = String::new();
    let _ = writeln!(
        smt2,
        "; Dekker VC: Conservation of Sum({}) in `{}`",
        sanitize_smt_comment(col_name),
        sanitize_smt_comment(subject)
    );
    smt2.push_str("(set-logic QF_LIA)\n");
    smt2.push_str("(declare-const old_sum Int)\n");

    let mut declared_vars: BTreeSet<String> = BTreeSet::new();
    for (_, term) in &entries {
        collect_smt_ident_vars(term, &mut declared_vars);
    }
    for v in &declared_vars {
        let _ = writeln!(smt2, "(declare-const {} Int)", sanitize_smt_ident(v));
    }

    let mut acc = "old_sum".to_string();
    for (sign, term) in &entries {
        let term_smt = expr_key_to_smt_lia(term);
        if *sign < 0 {
            acc = format!("(- {} {})", acc, term_smt);
        } else {
            acc = format!("(+ {} {})", acc, term_smt);
        }
    }
    if tainted {
        smt2.push_str("(declare-const taint Int)\n");
        acc = format!("(+ {} taint)", acc);
    }
    let _ = writeln!(smt2, "(define-fun new_sum () Int {})", acc);
    smt2.push_str("(assert (not (= new_sum old_sum)))\n");
    smt2.push_str("(check-sat)\n");

    let (status, solver_name, cex) = solve_or_builtin(&smt2, conserved, solver, || {
        if tainted {
            format!(
                "Sum({}) was assigned or updated under conditional/loop control; conservation is unproved",
                col_name
            )
        } else {
            let residual: Vec<String> = term_counts
                .iter()
                .map(|(t, c)| format!("{:+}*({})", c, t))
                .collect();
            format!(
                "net delta on Sum({}) is [{}] != 0 (conservation violated)",
                col_name,
                residual.join(" ")
            )
        }
    });

    push_obligation(
        obligations,
        subject.to_string(),
        "ensures_conservation".to_string(),
        format!("`ok => Sum({}) == old(Sum({}))`", col_name, col_name),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn verify_non_negative_result(
    subject: &str,
    ret_ty_name: &str,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let is_unsigned = unsigned_bit_width(ret_ty_name).is_some();
    let smt2 = format!(
        "; Dekker VC: Postcondition `ensures(result >= 0)` for `{}` (return type `{}`)\n(set-logic QF_LIA)\n(declare-const result Int)\n{}\n(assert (not (>= result 0)))\n(check-sat)\n",
        sanitize_smt_comment(subject),
        sanitize_smt_comment(ret_ty_name),
        if is_unsigned {
            "(assert (>= result 0)) ; unsigned return domain"
        } else {
            "; signed return domain requires explicit lower-bound proof"
        }
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, is_unsigned, solver, || {
        format!(
            "result = -1 violates `result >= 0` for signed return type `{}`",
            ret_ty_name
        )
    });
    push_obligation(
        obligations,
        subject.to_string(),
        "ensures_result".to_string(),
        "`ensures(result >= 0)`".to_string(),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn push_unknown_contract(
    obligations: &mut Vec<ProofObligation>,
    subject: &str,
    kind: &str,
    expr: &str,
    solver: SolverCtx<'_>,
) {
    let smt2 = format!(
        "; Dekker VC: unrecognized {} `{}` on `{}`\n(set-logic QF_UF)\n(declare-const contract_holds Bool)\n(assert (= contract_holds false))\n(assert (not contract_holds))\n(check-sat)\n",
        sanitize_smt_comment(kind),
        sanitize_smt_comment(expr),
        sanitize_smt_comment(subject)
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
        format!("unrecognized {kind} contract `{expr}` is not discharged")
    });
    push_obligation(
        obligations,
        subject.to_string(),
        format!("{kind}_unknown"),
        format!("unrecognized {kind} `{expr}`"),
        smt2,
        status,
        solver_name,
        cex,
    );
}

#[allow(clippy::too_many_arguments)]
fn verify_requires_clause(
    subject: &str,
    params: &[dekker_front::ast::ParamDecl],
    contract_expr: Option<ExprId>,
    expr: &str,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let compact = expr.replace(' ', "");
    // Do not claim requires are proved unless they are trivially true or every
    // in-module call site passes a constant that discharges the predicate.
    let proven = requires_trivially_true(&compact, params)
        || requires_proved_at_call_sites(subject, params, &compact, module, dir)
        || contract_expr.is_some_and(|req_id| {
            requires_typed_proved_at_call_sites(subject, params, req_id, module, dir)
        });
    let smt2 = format!(
        "; Dekker VC: requires({}) on `{}`\n(set-logic QF_UF)\n(declare-const requires_holds Bool)\n(assert (= requires_holds {}))\n(assert (not requires_holds))\n(check-sat)\n",
        sanitize_smt_comment(expr),
        sanitize_smt_comment(subject),
        if proven { "true" } else { "false" }
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, proven, solver, || {
        format!("requires({expr}) is unverified on `{subject}`")
    });
    push_obligation(
        obligations,
        subject.to_string(),
        "requires".to_string(),
        format!("requires({expr})"),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn requires_trivially_true(compact: &str, params: &[dekker_front::ast::ParamDecl]) -> bool {
    if compact == "true" {
        return true;
    }
    if let Some((lhs, rhs)) = compact.split_once(">=") {
        if rhs == "0" {
            if let Some(p) = params.iter().find(|p| p.name == lhs) {
                return unsigned_bit_width(&p.ty.name).is_some();
            }
        }
    }
    false
}

fn requires_proved_at_call_sites(
    subject: &str,
    params: &[dekker_front::ast::ParamDecl],
    compact: &str,
    module: &Module,
    dir: &DirModule,
) -> bool {
    let Some((name, _)) = compact.split_once(">0") else {
        return false;
    };
    if compact != format!("{name}>0") {
        return false;
    }
    let Some(param_idx) = params.iter().position(|p| p.name == name) else {
        return false;
    };
    call_sites_pass_positive_literal(module, dir, subject, param_idx)
}

fn param_type_map(params: &[ParamDecl], dir: &DirModule) -> BTreeMap<String, String> {
    params
        .iter()
        .map(|p| {
            let base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
            (p.name.clone(), base.name)
        })
        .collect()
}

fn call_matches_subject(
    callee: ExprId,
    subject: &str,
    cur_self_ty: Option<&str>,
    enclosing_params: &BTreeMap<String, String>,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    let cu = refinement::unwrap_grouped(callee, arena);
    if let Some((target_ty, method_name)) = subject.rsplit_once('.') {
        let Expr::Field { base, field } = arena.expr(cu) else {
            return false;
        };
        if arena.text.resolve(*field) != method_name {
            return false;
        }
        let bu = refinement::unwrap_grouped(*base, arena);
        if let Expr::Ident(bsym) = arena.expr(bu) {
            let bname = arena.text.resolve(*bsym);
            if bname == "self" {
                return cur_self_ty == Some(target_ty);
            }
            if bname == target_ty {
                return true;
            }
            if enclosing_params.get(bname).map(String::as_str) == Some(target_ty) {
                return true;
            }
        }
        dir.expr_types
            .get(&bu)
            .is_some_and(|ty| unwrap_alias_type_ref(ty, &dir.type_aliases).name == target_ty)
    } else {
        matches!(arena.expr(cu), Expr::Ident(sym) if arena.text.resolve(*sym) == subject)
    }
}

fn call_sites_pass_positive_literal(
    module: &Module,
    dir: &DirModule,
    subject: &str,
    param_idx: usize,
) -> bool {
    let mut saw_call = false;
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        let FnBody::Block(stmts) = &func.body else {
            continue;
        };
        let mut ptypes = param_type_map(&func.params, dir);
        collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
        if !calls_pass_positive(
            stmts,
            module,
            dir,
            subject,
            None,
            &ptypes,
            param_idx,
            &mut saw_call,
        ) {
            return false;
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let FnBody::Block(stmts) = &method.body else {
                continue;
            };
            let mut ptypes = param_type_map(&method.params, dir);
            collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
            if !calls_pass_positive(
                stmts,
                module,
                dir,
                subject,
                Some(imp.target_ty.as_str()),
                &ptypes,
                param_idx,
                &mut saw_call,
            ) {
                return false;
            }
        }
    }
    for pipe in &module.pipelines {
        let mut ptypes = param_type_map(&pipe.params, dir);
        collect_local_var_types(&pipe.steps, &module.arena, dir, &mut ptypes);
        if !calls_pass_positive(
            &pipe.steps,
            module,
            dir,
            subject,
            None,
            &ptypes,
            param_idx,
            &mut saw_call,
        ) {
            return false;
        }
    }
    saw_call
}

#[allow(clippy::too_many_arguments)]
fn calls_pass_positive(
    stmts: &[StmtId],
    module: &Module,
    dir: &DirModule,
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    param_idx: usize,
    saw_call: &mut bool,
) -> bool {
    for &sid in stmts {
        if module.arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match module.arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { init, .. } => {
                if !expr_calls_ok(
                    *init,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Assign { value, target, .. } => {
                if !expr_calls_ok(
                    *value,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !expr_calls_ok(
                    *target,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                if !expr_calls_ok(
                    *e,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if !expr_calls_ok(
                    *cond,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    then_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    else_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::While { cond, body } => {
                if !expr_calls_ok(
                    *cond,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    if !calls_pass_positive(
                        &[*i],
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if let Some(c) = cond {
                    if !expr_calls_ok(
                        *c,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if let Some(s) = step {
                    if !calls_pass_positive(
                        &[*s],
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                if !expr_calls_ok(
                    *start,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !expr_calls_ok(
                    *end,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                if !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                if !expr_calls_ok(
                    *region_expr,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                if !expr_calls_ok(
                    *init,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) || !calls_pass_positive(
                    else_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if !expr_calls_ok(
                    *scrutinee,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                ) {
                    return false;
                }
                for arm in arms {
                    if !calls_pass_positive(
                        &arm.body,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    ) {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn expr_calls_ok(
    expr_id: ExprId,
    module: &Module,
    dir: &DirModule,
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    param_idx: usize,
    saw_call: &mut bool,
) -> bool {
    match module.arena.expr(expr_id) {
        Expr::Call { callee: c, args } => {
            if call_matches_subject(*c, subject, cur_self_ty, ptypes, &module.arena, dir) {
                *saw_call = true;
                if let Some(&amt) = args.get(param_idx) {
                    if let Expr::IntLit(raw) = module.arena.expr(amt) {
                        if raw
                            .replace('_', "")
                            .parse::<u64>()
                            .ok()
                            .is_some_and(|n| n > 0)
                        {
                            return expr_calls_ok(
                                *c,
                                module,
                                dir,
                                subject,
                                cur_self_ty,
                                ptypes,
                                param_idx,
                                saw_call,
                            ) && args.iter().all(|&a| {
                                expr_calls_ok(
                                    a,
                                    module,
                                    dir,
                                    subject,
                                    cur_self_ty,
                                    ptypes,
                                    param_idx,
                                    saw_call,
                                )
                            });
                        }
                    }
                    return false;
                }
                return false;
            }
            expr_calls_ok(
                *c,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && args.iter().all(|&a| {
                expr_calls_ok(
                    a,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    param_idx,
                    saw_call,
                )
            })
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Unary { rhs: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => expr_calls_ok(
            *base,
            module,
            dir,
            subject,
            cur_self_ty,
            ptypes,
            param_idx,
            saw_call,
        ),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            expr_calls_ok(
                *lhs,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && expr_calls_ok(
                *rhs,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            )
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_calls_ok(
                *base,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && expr_calls_ok(
                *hi,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && expr_calls_ok(
                *lo,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            )
        }
        Expr::StructLit { fields, .. } => fields.iter().all(|(_, e)| {
            expr_calls_ok(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            )
        }),
        Expr::Switch { scrutinee, arms } => {
            expr_calls_ok(
                *scrutinee,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && arms.iter().all(|arm| {
                let pat_ok = match arm.pattern {
                    dekker_front::ast::SwitchPattern::Expr(p) => expr_calls_ok(
                        p,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    ),
                    _ => true,
                };
                pat_ok
                    && expr_calls_ok(
                        arm.value,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    )
            })
        }
        Expr::Query { source, stages } => {
            expr_calls_ok(
                *source,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ) && stages.iter().all(|st| {
                let rhs_ok = st.rhs_region.is_none_or(|r| {
                    expr_calls_ok(
                        r,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    )
                });
                rhs_ok
                    && expr_calls_ok(
                        st.lambda_body,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        param_idx,
                        saw_call,
                    )
            })
        }
        Expr::InterpStr(parts) => parts.iter().all(|part| match part {
            dekker_front::ast::InterpPart::Expr(e) => expr_calls_ok(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ),
            dekker_front::ast::InterpPart::Literal(_) => true,
        }),
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => expr_calls_ok(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ),
            dekker_front::ast::LambdaBody::Block(stmts) => calls_pass_positive(
                stmts,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                param_idx,
                saw_call,
            ),
        },
        _ => true,
    }
}

pub(crate) fn sanitize_smt_comment(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control()
                || matches!(c, '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}')
                || (c as u32) < 0x20
            {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn verify_policy_claim(
    description: &str,
    args: &str,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let pred = match args.split_once(',') {
        Some((_, rhs)) => rhs.trim(),
        None => args.trim(),
    };
    let mut satisfied = !pred.is_empty();
    let mut failed_flags = Vec::new();
    if pred.is_empty() {
        failed_flags.push("<empty policy flag>".to_string());
    } else {
        for raw_flag in pred.split("&&") {
            let flag = raw_flag.trim();
            match flag {
                "Deterministic" => {
                    if !dir.policy.deterministic {
                        satisfied = false;
                        failed_flags.push("Deterministic".to_string());
                    }
                }
                "NoDynamicGrowth" => {
                    if !dir.policy.no_dynamic_growth {
                        satisfied = false;
                        failed_flags.push("NoDynamicGrowth".to_string());
                    }
                }
                "ConstantTime" => {
                    // Fail closed: dekker0 does not yet perform constant-time /
                    // secret-taint analysis or lower to dekker_hardening.h.
                    satisfied = false;
                    failed_flags.push(
                        "ConstantTime (constant-time verification is not yet implemented/enforced by dekker0)"
                            .to_string(),
                    );
                }
                "" => {
                    satisfied = false;
                    failed_flags.push("<empty policy flag>".to_string());
                }
                other => {
                    satisfied = false;
                    failed_flags.push(other.to_string());
                }
            }
        }
    }

    let smt2 = format!(
        "; Dekker Policy Claim: {}\n(set-logic QF_UF)\n(declare-const policy_holds Bool)\n(assert (= policy_holds {}))\n(assert (not policy_holds))\n(check-sat)\n",
        sanitize_smt_comment(description),
        if satisfied { "true" } else { "false" }
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, satisfied, solver, || {
        format!(
            "[ModulePolicy] does not satisfy required flag(s): {}",
            failed_flags.join(", ")
        )
    });
    push_obligation(
        obligations,
        dir.namespace.clone(),
        "policy_claim".to_string(),
        description.to_string(),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn emit_bv_sub_smt2(fn_name: &str, lhs: &str, rhs: &str, bits: u32, guarded: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "; Dekker VC: Unsigned {}-bit subtraction underflow check in `{}` (`{} -= {}`)",
        bits,
        sanitize_smt_comment(fn_name),
        sanitize_smt_comment(lhs),
        sanitize_smt_comment(rhs)
    );
    s.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(s, "(declare-const lhs (_ BitVec {}))", bits);
    let _ = writeln!(s, "(declare-const rhs (_ BitVec {}))", bits);
    if guarded {
        s.push_str("(assert (bvuge lhs rhs)) ; dominating guard\n");
    }
    s.push_str("(assert (bvult lhs rhs)) ; negated safety property\n");
    s.push_str("(check-sat)\n");
    s
}

fn emit_bv_add_smt2(fn_name: &str, lhs: &str, rhs: &str, bits: u32, guarded: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "; Dekker VC: Unsigned {}-bit addition overflow check in `{}` (`{} += {}`)",
        bits,
        sanitize_smt_comment(fn_name),
        sanitize_smt_comment(lhs),
        sanitize_smt_comment(rhs)
    );
    let max_hex = match bits {
        8 => "#xff",
        16 => "#xffff",
        32 => "#xffffffff",
        _ => "#xffffffffffffffff",
    };
    let ext_max_hex = match bits {
        8 => "#x0ff",
        16 => "#x0ffff",
        32 => "#x0ffffffff",
        _ => "#x0ffffffffffffffff",
    };
    s.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(s, "(declare-const lhs (_ BitVec {}))", bits);
    let _ = writeln!(s, "(declare-const rhs (_ BitVec {}))", bits);
    if guarded {
        let _ = writeln!(
            s,
            "(assert (bvule lhs (bvsub {} rhs))) ; dominating overflow guard",
            max_hex
        );
    }
    let _ = writeln!(
        s,
        "(assert (bvugt (bvadd ((_ zero_extend 4) lhs) ((_ zero_extend 4) rhs)) {}))",
        ext_max_hex
    );
    s.push_str("(check-sat)\n");
    s
}

pub(crate) fn solve_or_builtin<F>(
    smt2: &str,
    builtin_proven: bool,
    solver: SolverCtx<'_>,
    builtin_cex: F,
) -> (ProofStatus, String, Option<String>)
where
    F: FnOnce() -> String,
{
    match solver.mode {
        SolverMode::Z3Missing => {
            return (
                ProofStatus::Failed,
                "z3_missing".to_string(),
                Some("`--solver=z3` was requested but z3 is not available".to_string()),
            );
        }
        SolverMode::Z3 => {
            if solver.max_solver_ms == Some(0) {
                return (
                    ProofStatus::Failed,
                    "z3_smtlib2".to_string(),
                    Some(fuel_exhausted_message(0)),
                );
            }
            if let Some((is_unsat, model)) = call_z3_limited(solver, smt2) {
                if is_unsat {
                    return (ProofStatus::Proven, "z3_smtlib2".to_string(), None);
                }
                let cex = format_z3_raw_counterexample(smt2, model, builtin_cex);
                return (ProofStatus::Failed, "z3_smtlib2".to_string(), Some(cex));
            }
            if let Some(limit) = solver.max_solver_ms {
                return (
                    ProofStatus::Failed,
                    "z3_smtlib2".to_string(),
                    Some(fuel_exhausted_message(limit)),
                );
            }
            return (
                ProofStatus::Failed,
                "z3_smtlib2".to_string(),
                Some("z3 invocation failed".to_string()),
            );
        }
        SolverMode::AutoZ3 => {
            if solver.max_solver_ms != Some(0) {
                if let Some((is_unsat, model)) = call_z3_limited(solver, smt2) {
                    if is_unsat {
                        return (ProofStatus::Proven, "z3_smtlib2".to_string(), None);
                    }
                    let cex = format_z3_raw_counterexample(smt2, model, builtin_cex);
                    return (ProofStatus::Failed, "z3_smtlib2".to_string(), Some(cex));
                }
            }
            // Auto may fall back to the builtin SMT-LIB checker.
        }
        SolverMode::Builtin => {}
    }
    // Builtin is a checker: interpret the SMT-LIB script once and fail closed on
    // anything it does not understand. The syntactic boolean is only a hint.
    match interpret_smt2_limited(smt2, solver.max_solver_ms) {
        (_, _, true) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(fuel_exhausted_message(solver.max_solver_ms.unwrap_or(0))),
        ),
        (SmtAnswer::Unsat, _, _) => (ProofStatus::Proven, "dekker_smt_builtin".to_string(), None),
        (SmtAnswer::Sat, model, _) => {
            let description = builtin_cex();
            let counterexample = match model {
                Some(values) if !values.is_empty() => {
                    format_counterexample_with_smt2(description, &values, smt2)
                }
                _ => description,
            };
            (
                ProofStatus::Failed,
                "dekker_smt_builtin".to_string(),
                Some(counterexample),
            )
        }
        (SmtAnswer::Unknown, _, _) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(if builtin_proven {
                "builtin SMT-LIB checker could not interpret the query".to_string()
            } else {
                builtin_cex()
            }),
        ),
    }
}

pub(crate) fn format_counterexample_with_smt2(
    description: String,
    values: &BTreeMap<String, String>,
    smt2: &str,
) -> String {
    let witness = values
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect::<Vec<_>>()
        .join(", ");
    match format_runnable_dekker_snippet_for_smt2(&description, values, smt2) {
        Some(snippet) => {
            format!("{description}; witness: {witness}; runnable Dekker snippet:\n{snippet}")
        }
        None => format!("{description}; witness: {witness}"),
    }
}

fn format_runnable_dekker_snippet_for_smt2(
    description: &str,
    values: &BTreeMap<String, String>,
    smt2: &str,
) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    let (operation, bits) = if smt2.contains("subtraction underflow") {
        ("-=", bv_operation_bit_width(smt2)?)
    } else if smt2.contains("addition overflow") {
        ("+=", bv_operation_bit_width(smt2)?)
    } else {
        return None;
    };
    let lhs_value = bv_snippet_value(values.get("lhs")?, bits)?;
    let rhs_value = bv_snippet_value(values.get("rhs")?, bits)?;
    let lhs = "lhs";
    let rhs = "rhs";
    let ty = dekker_unsigned_type(bits)?;

    let mut snippet = String::from("```dekker\nnamespace Counterexample;\n\ni32 Main() {\n");
    let _ = writeln!(snippet, "    {} {} = {};", ty, lhs, lhs_value);
    let _ = writeln!(snippet, "    {} {} = {};", ty, rhs, rhs_value);
    let context = description.lines().next().unwrap_or(description);
    let _ = writeln!(
        snippet,
        "    // Witness context: {}",
        context.replace('\n', " ")
    );
    let _ = writeln!(snippet, "    {} {} {};", lhs, operation, rhs);
    snippet.push_str("    return 0;\n}\n```");
    Some(snippet)
}

fn bv_operation_bit_width(smt2: &str) -> Option<u32> {
    let unsigned = smt2.find("Unsigned ")?;
    let tail = &smt2[unsigned + "Unsigned ".len()..];
    let end = tail.find("-bit")?;
    tail[..end].trim().parse::<u32>().ok()
}

fn dekker_unsigned_type(bits: u32) -> Option<&'static str> {
    match bits {
        8 => Some("u8"),
        16 => Some("u16"),
        32 => Some("u32"),
        64 => Some("u64"),
        128 => Some("u128"),
        _ => None,
    }
}

fn bv_snippet_value(value: &str, bits: u32) -> Option<String> {
    if let Some(binary) = value.strip_prefix("#b") {
        if !binary.is_empty() && binary.chars().all(|ch| ch == '0' || ch == '1') {
            if let Ok(number) = u128::from_str_radix(binary, 2) {
                if bits < 128 && number >= (1_u128 << bits) {
                    return None;
                }
                return Some(number.to_string());
            }
        }
    }
    if let Some(hex) = value.strip_prefix("#x") {
        if !hex.is_empty() && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            if let Ok(number) = u128::from_str_radix(hex, 16) {
                if bits < 128 && number >= (1_u128 << bits) {
                    return None;
                }
                return Some(number.to_string());
            }
        }
    }
    if let Some(inner) = value
        .trim()
        .strip_prefix("(_ bv")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut parts = inner.split_whitespace();
        if let (Some(num_s), Some(width_s), None) = (parts.next(), parts.next(), parts.next()) {
            if let (Ok(number), Ok(w)) = (num_s.parse::<u128>(), width_s.parse::<u32>()) {
                if w == bits && (bits >= 128 || number < (1_u128 << bits)) {
                    return Some(number.to_string());
                }
            }
        }
    }
    if let Ok(number) = value.parse::<u128>() {
        if bits < 128 && number >= (1_u128 << bits) {
            return None;
        }
        return Some(number.to_string());
    }
    None
}

fn is_z3_available() -> bool {
    Command::new("z3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn is_dmeta_verified_extern(func: &FnDecl) -> bool {
    dekker_dir::dmeta::is_dmeta_verified_extern(func)
}

fn format_z3_ssa_wp_counterexample(
    module: &Module,
    dir: &DirModule,
    func: &FnDecl,
    vc: &vc_kinds::GeneratedVc,
    model: Option<String>,
) -> String {
    let desc = format!("SSA WP counterexample for `{}`", vc.expr);
    match model {
        Some(raw) => {
            let parsed = counterexample::parse_z3_get_model(&raw);
            if !parsed.is_empty() {
                counterexample::format_vc_counterexample(
                    module,
                    dir,
                    Some(func),
                    &vc.subject,
                    &vc.kind,
                    desc,
                    &parsed,
                    &vc.smt2,
                )
            } else {
                raw
            }
        }
        None => desc,
    }
}

fn format_z3_raw_counterexample<F>(smt2: &str, model: Option<String>, builtin_cex: F) -> String
where
    F: FnOnce() -> String,
{
    match model {
        Some(raw) => {
            let parsed = counterexample::parse_z3_get_model(&raw);
            if !parsed.is_empty() {
                format_counterexample_with_smt2(builtin_cex(), &parsed, smt2)
            } else {
                raw
            }
        }
        None => builtin_cex(),
    }
}

fn invoke_z3(smt2: &str) -> Option<(bool, Option<String>)> {
    let limit = Z3_SOLVER_MS.with(Cell::get);
    let mut command = Command::new("z3");
    command
        .arg("-in")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(ms) = limit {
        command.arg(format!("-t:{ms}"));
    }
    let mut child = command.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"(set-option :produce-models true)\n");
        let _ = stdin.write_all(smt2.as_bytes());
        if !smt2.ends_with('\n') {
            let _ = stdin.write_all(b"\n");
        }
        let _ = stdin.write_all(b"(get-model)\n");
    }
    if let Some(ms) = limit {
        let deadline = Instant::now() + Duration::from_millis(u64::from(ms));
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                Ok(None) => thread::sleep(Duration::from_millis(1)),
                Err(_) => return None,
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next()?.trim();
    match first {
        "unsat" => Some((true, None)),
        "sat" => {
            let rest = text
                .split_once('\n')
                .map(|(_, tail)| tail.trim())
                .filter(|tail| !tail.is_empty() && !tail.starts_with("(error"))
                .map(str::to_string);
            Some((false, rest))
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_obligation(
    obligations: &mut Vec<ProofObligation>,
    subject: String,
    kind: String,
    description: String,
    smt2_script: String,
    status: ProofStatus,
    solver: String,
    counterexample: Option<String>,
) {
    let id = format!("SMT-{:02}", obligations.len() + 1);
    let smt2_sha256 = sha256_hex(smt2_script.as_bytes());
    obligations.push(ProofObligation {
        id,
        subject,
        kind,
        description,
        smt2_script,
        smt2_sha256,
        status,
        solver,
        counterexample,
    });
}

fn body_always_exits(stmts: &[StmtId], arena: &AstArena) -> bool {
    stmts.last().is_some_and(|&sid| match arena.stmt(sid) {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => true,
        Stmt::Snapshot { body, .. } => body_always_exits(body, arena),
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            !else_body.is_empty()
                && body_always_exits(then_body, arena)
                && body_always_exits(else_body, arena)
        }
        _ => false,
    })
}

fn extract_try_get(expr_id: ExprId, arena: &AstArena) -> Option<(String, String, bool)> {
    let (inner, negated) = match arena.expr(expr_id) {
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => (*rhs, true),
        Expr::Grouped(g) => return extract_try_get(*g, arena),
        _ => (expr_id, false),
    };
    if let Expr::Call { callee, args } = arena.expr(inner) {
        if let Expr::Field { base, field } = arena.expr(*callee) {
            if matches!(arena.text.resolve(*field), "TryGet" | "TryGetAt") && args.len() == 2 {
                if let (Expr::Ident(reg_sym), Expr::OutVar(out_sym)) =
                    (arena.expr(*base), arena.expr(args[1]))
                {
                    return Some((
                        arena.text.resolve(*reg_sym).to_string(),
                        arena.text.resolve(*out_sym).to_string(),
                        negated,
                    ));
                }
            }
        }
    }
    None
}

fn extract_dominating_guard(expr_id: ExprId, arena: &AstArena, guards: &mut BTreeSet<GuardFact>) {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => extract_dominating_guard(*inner, arena, guards),
        Expr::Binary {
            op: BinaryOp::Lt,
            lhs,
            rhs,
        } => {
            // `if (a < b) { return ...; }` => dominates with `a >= b`
            guards.insert(GuardFact::Ge(expr_key(*lhs, arena), expr_key(*rhs, arena)));
        }
        Expr::Binary {
            op: BinaryOp::Gt | BinaryOp::Ge,
            lhs,
            rhs,
        } => {
            // `if (dst.Balance > u64.MaxValue - amt) { return ...; }` => AddSafe(dst.Balance, amt)
            if let Some(sub_rhs) = match_max_minus(*rhs, arena) {
                guards.insert(GuardFact::AddSafe(expr_key(*lhs, arena), sub_rhs));
            }
        }
        _ => {}
    }
}

fn match_max_minus(expr_id: ExprId, arena: &AstArena) -> Option<String> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => match_max_minus(*inner, arena),
        Expr::Binary {
            op: BinaryOp::Sub,
            lhs,
            rhs,
        } => {
            if let Expr::Field { field, .. } = arena.expr(*lhs) {
                if arena.text.resolve(*field) == "MaxValue" {
                    return Some(expr_key(*rhs, arena));
                }
            }
            None
        }
        _ => None,
    }
}

fn unsigned_bit_width(ty_name: &str) -> Option<u32> {
    match ty_name {
        "u8" | "byte" => Some(8),
        "u16" => Some(16),
        "u32" => Some(32),
        "u64" => Some(64),
        _ => None,
    }
}

fn is_zero_literal(expr_id: ExprId, arena: &AstArena) -> bool {
    matches!(arena.expr(expr_id), Expr::IntLit(raw) if raw.replace('_', "") == "0")
}

fn expr_key(expr_id: ExprId, arena: &AstArena) -> String {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => expr_key(*inner, arena),
        Expr::IntLit(s) | Expr::FloatLit(s) => s.replace('_', ""),
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        Expr::Field { base, field } => {
            format!("{}.{}", expr_key(*base, arena), arena.text.resolve(*field))
        }
        Expr::OptionalField { base, field } => {
            format!("{}?.{}", expr_key(*base, arena), arena.text.resolve(*field))
        }
        Expr::BitIndex { base, bit } => {
            format!("{}[{}]", expr_key(*base, arena), expr_key(*bit, arena))
        }
        Expr::Binary { op, lhs, rhs } => {
            let op_s = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                _ => "?",
            };
            format!(
                "({}{}{})",
                expr_key(*lhs, arena),
                op_s,
                expr_key(*rhs, arena)
            )
        }
        _ => "<expr>".to_string(),
    }
}

fn parse_conservation_column(compact: &str) -> Option<String> {
    // Matches `ok=>a.Sum(Balance)==old(a.Sum(Balance))` or `a.Sum(Balance)==old(a.Sum(Balance))`.
    // Only strip a literal `ok=>` prefix; never strip arbitrary antecedents like `!ok=>`.
    let rhs_part = compact.strip_prefix("ok=>").unwrap_or(compact);
    let (left, right) = rhs_part.split_once("==")?;
    let sum_idx = left.find(".Sum(")?;
    let col_start = sum_idx + ".Sum(".len();
    let col_end = left[col_start..].find(')')? + col_start;
    let col = &left[col_start..col_end];
    let expected_old = format!("old({})", left);
    if right == expected_old && !col.is_empty() {
        Some(col.to_string())
    } else {
        None
    }
}

fn collect_smt_ident_vars(term: &str, out: &mut BTreeSet<String>) {
    let mut cur = String::new();
    for ch in term.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            {
                out.insert(cur.clone());
            }
            cur.clear();
        }
    }
    if !cur.is_empty()
        && cur
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        out.insert(cur);
    }
}

fn sanitize_smt_ident(name: &str) -> String {
    name.replace('.', "_")
}

fn expr_key_to_smt_lia(term: &str) -> String {
    let t = term.trim();
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        if let Some((a, b)) = inner.split_once('+') {
            return format!("(+ {} {})", expr_key_to_smt_lia(a), expr_key_to_smt_lia(b));
        }
        if let Some((a, b)) = inner.split_once('-') {
            return format!("(- {} {})", expr_key_to_smt_lia(a), expr_key_to_smt_lia(b));
        }
    }
    sanitize_smt_ident(t)
}

// ===========================================================================
// P3.1 Typed AST Contracts, Ghost Reasoning, Loop Invariants & Termination
// ===========================================================================

const MAX_GHOST_INLINE_DEPTH: u32 = 4;

#[derive(Debug, Clone)]
enum ContractSubst {
    Int(String),
    Bool(String),
}

struct ContractLowerCtx<'a> {
    arena: &'a AstArena,
    module: &'a Module,
    dir: &'a DirModule,
    var_scalar_types: &'a BTreeMap<String, String>,
    var_is_bool: &'a BTreeMap<String, bool>,
    old_vars: &'a BTreeMap<String, String>,
}

fn contract_const_int(id: ExprId, ctx: &ContractLowerCtx<'_>) -> Option<i128> {
    if let Some(n) = integer_literal(id, ctx.arena) {
        return Some(n);
    }
    match ctx.arena.expr(refinement::unwrap_grouped(id, ctx.arena)) {
        Expr::Ident(sym) => match ctx.dir.const_values.get(ctx.arena.text.resolve(*sym)) {
            Some(ConstValue::Int(n)) => Some(*n),
            _ => None,
        },
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = ctx.arena.expr(refinement::unwrap_grouped(*base, ctx.arena))
            {
                let bname = ctx.arena.text.resolve(*bsym);
                let fname = ctx.arena.text.resolve(*field);
                let (lo, hi) = integer_range(bname)?;
                match fname {
                    "MinValue" => Some(lo),
                    "MaxValue" => Some(hi),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn lower_contract_int_expr(
    id: ExprId,
    ctx: &ContractLowerCtx<'_>,
    subst: &BTreeMap<String, ContractSubst>,
    in_old: bool,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    if let Some(n) = integer_literal(id, ctx.arena) {
        return Some(smt_integer(n));
    }
    match ctx.arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            lower_contract_int_expr(*inner, ctx, subst, in_old, depth, vars_out)
        }
        Expr::CharLit(b, _) => Some(smt_integer(i128::from(*b))),
        Expr::NumericConversion {
            receiver, method, ..
        } => {
            if matches!(
                ctx.arena.text.resolve(*method),
                "To" | "ProvenTo" | "WidenTo"
            ) {
                lower_contract_int_expr(*receiver, ctx, subst, in_old, depth, vars_out)
            } else {
                None
            }
        }
        Expr::Ident(sym) => {
            let name = ctx.arena.text.resolve(*sym);
            if in_old {
                if let Some(old_name) = ctx.old_vars.get(name) {
                    if ctx
                        .var_scalar_types
                        .get(old_name)
                        .is_some_and(|ty| integer_range(ty).is_some())
                    {
                        vars_out.insert(old_name.clone());
                        return Some(refinement::smt_var_name(old_name));
                    }
                }
                if let Some(ConstValue::Int(n)) = ctx.dir.const_values.get(name) {
                    return Some(smt_integer(*n));
                }
                return None;
            }
            if let Some(ContractSubst::Int(rep)) = subst.get(name) {
                return Some(rep.clone());
            }
            if let Some(ConstValue::Int(n)) = ctx.dir.const_values.get(name) {
                return Some(smt_integer(*n));
            }
            if ctx
                .var_scalar_types
                .get(name)
                .is_some_and(|ty| integer_range(ty).is_some())
                || (name.starts_with("__") && ctx.var_is_bool.get(name) == Some(&false))
            {
                vars_out.insert(name.to_string());
                Some(refinement::smt_var_name(name))
            } else {
                None
            }
        }
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = ctx.arena.expr(refinement::unwrap_grouped(*base, ctx.arena))
            {
                let bname = ctx.arena.text.resolve(*bsym);
                let fname = ctx.arena.text.resolve(*field);
                if let Some((lo, hi)) = integer_range(bname) {
                    return match fname {
                        "MinValue" => Some(smt_integer(lo)),
                        "MaxValue" => Some(smt_integer(hi)),
                        _ => None,
                    };
                }
            }
            if !in_old {
                let key = expr_key(id, ctx.arena);
                if ctx
                    .var_scalar_types
                    .get(&key)
                    .is_some_and(|ty| integer_range(ty).is_some())
                {
                    vars_out.insert(key.clone());
                    return Some(refinement::smt_var_name(&key));
                }
            }
            None
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let inner = lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
            Some(format!("(- {inner})"))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Add => {
                let l = lower_contract_int_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                let r = lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                Some(format!("(+ {l} {r})"))
            }
            BinaryOp::Sub => {
                let l = lower_contract_int_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                let r = lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                Some(format!("(- {l} {r})"))
            }
            BinaryOp::Mul => {
                let lc = contract_const_int(*lhs, ctx);
                let rc = contract_const_int(*rhs, ctx);
                if lc.is_some() || rc.is_some() {
                    let l = lower_contract_int_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                    let r = lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                    Some(format!("(* {l} {r})"))
                } else {
                    None
                }
            }
            _ => None,
        },
        Expr::Call { callee, args } => {
            let cu = refinement::unwrap_grouped(*callee, ctx.arena);
            let Expr::Ident(sym) = ctx.arena.expr(cu) else {
                return None;
            };
            let cname = ctx.arena.text.resolve(*sym);
            if cname == "old" && args.len() == 1 && !in_old {
                return lower_contract_int_expr(args[0], ctx, subst, true, depth, vars_out);
            }
            if depth < MAX_GHOST_INLINE_DEPTH {
                if let Some(gfn) = ctx
                    .module
                    .functions
                    .iter()
                    .find(|f| f.is_ghost && f.name == cname && f.params.len() == args.len())
                {
                    let ret_base = unwrap_alias_type_ref(&gfn.ret_ty, &ctx.dir.type_aliases);
                    if !ret_base.optional
                        && ret_base.error_ty.is_none()
                        && integer_range(&ret_base.name).is_some()
                    {
                        return inline_ghost_int_fn(
                            gfn,
                            args,
                            ctx,
                            subst,
                            in_old,
                            depth + 1,
                            vars_out,
                        );
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn lower_contract_bool_expr(
    id: ExprId,
    ctx: &ContractLowerCtx<'_>,
    subst: &BTreeMap<String, ContractSubst>,
    in_old: bool,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    match ctx.arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            lower_contract_bool_expr(*inner, ctx, subst, in_old, depth, vars_out)
        }
        Expr::BoolLit(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Expr::OkVal(None) => match subst.get("ok") {
            Some(ContractSubst::Bool(rep)) => Some(rep.clone()),
            _ => None,
        },
        Expr::Ident(sym) => {
            let name = ctx.arena.text.resolve(*sym);
            if in_old {
                if let Some(old_name) = ctx.old_vars.get(name) {
                    if ctx.var_is_bool.get(old_name) == Some(&true) {
                        vars_out.insert(old_name.clone());
                        return Some(refinement::smt_var_name(old_name));
                    }
                }
                if let Some(ConstValue::Bool(b)) = ctx.dir.const_values.get(name) {
                    return Some(if *b { "true" } else { "false" }.to_string());
                }
                return None;
            }
            if let Some(ContractSubst::Bool(rep)) = subst.get(name) {
                return Some(rep.clone());
            }
            if let Some(ConstValue::Bool(b)) = ctx.dir.const_values.get(name) {
                return Some(if *b { "true" } else { "false" }.to_string());
            }
            if ctx.var_is_bool.get(name) == Some(&true) {
                vars_out.insert(name.to_string());
                Some(refinement::smt_var_name(name))
            } else {
                None
            }
        }
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => {
            let inner = lower_contract_bool_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
            Some(format!("(not {inner})"))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::And => {
                let l = lower_contract_bool_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                let r = lower_contract_bool_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                Some(format!("(and {l} {r})"))
            }
            BinaryOp::Or => {
                let l = lower_contract_bool_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                let r = lower_contract_bool_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                Some(format!("(or {l} {r})"))
            }
            BinaryOp::Implies => {
                let mut lhs_vars = BTreeSet::new();
                let l = lower_contract_bool_expr(*lhs, ctx, subst, in_old, depth, &mut lhs_vars)?;
                if l == "false" {
                    return Some("true".to_string());
                }
                vars_out.extend(lhs_vars);
                let r = lower_contract_bool_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                if l == "true" {
                    Some(r)
                } else {
                    Some(format!("(=> {l} {r})"))
                }
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let l = lower_contract_int_expr(*lhs, ctx, subst, in_old, depth, vars_out)?;
                let r = lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, vars_out)?;
                let sym = match op {
                    BinaryOp::Lt => "<",
                    BinaryOp::Le => "<=",
                    BinaryOp::Gt => ">",
                    BinaryOp::Ge => ">=",
                    _ => unreachable!(),
                };
                Some(format!("({sym} {l} {r})"))
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let mut int_vars = BTreeSet::new();
                let pair = if let (Some(l), Some(r)) = (
                    lower_contract_int_expr(*lhs, ctx, subst, in_old, depth, &mut int_vars),
                    lower_contract_int_expr(*rhs, ctx, subst, in_old, depth, &mut int_vars),
                ) {
                    vars_out.extend(int_vars);
                    Some((l, r))
                } else {
                    let mut bool_vars = BTreeSet::new();
                    match (
                        lower_contract_bool_expr(*lhs, ctx, subst, in_old, depth, &mut bool_vars),
                        lower_contract_bool_expr(*rhs, ctx, subst, in_old, depth, &mut bool_vars),
                    ) {
                        (Some(l), Some(r)) => {
                            vars_out.extend(bool_vars);
                            Some((l, r))
                        }
                        _ => None,
                    }
                };
                let (l, r) = pair?;
                if matches!(op, BinaryOp::Eq) {
                    Some(format!("(= {l} {r})"))
                } else {
                    Some(format!("(not (= {l} {r}))"))
                }
            }
            _ => None,
        },
        Expr::Call { callee, args } => {
            let cu = refinement::unwrap_grouped(*callee, ctx.arena);
            let Expr::Ident(sym) = ctx.arena.expr(cu) else {
                return None;
            };
            let cname = ctx.arena.text.resolve(*sym);
            if cname == "old" && args.len() == 1 && !in_old {
                return lower_contract_bool_expr(args[0], ctx, subst, true, depth, vars_out);
            }
            if depth < MAX_GHOST_INLINE_DEPTH {
                if let Some(gfn) = ctx
                    .module
                    .functions
                    .iter()
                    .find(|f| f.is_ghost && f.name == cname && f.params.len() == args.len())
                {
                    let ret_base = unwrap_alias_type_ref(&gfn.ret_ty, &ctx.dir.type_aliases);
                    if !ret_base.optional && ret_base.error_ty.is_none() && ret_base.name == "bool"
                    {
                        return inline_ghost_bool_fn(
                            gfn,
                            args,
                            ctx,
                            subst,
                            in_old,
                            depth + 1,
                            vars_out,
                        );
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn build_ghost_callee_subst(
    gfn: &FnDecl,
    args: &[ExprId],
    ctx: &ContractLowerCtx<'_>,
    caller_subst: &BTreeMap<String, ContractSubst>,
    in_old: bool,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<BTreeMap<String, ContractSubst>> {
    let mut callee_subst = BTreeMap::new();
    for (p, &arg_id) in gfn.params.iter().zip(args.iter()) {
        let p_base = unwrap_alias_type_ref(&p.ty, &ctx.dir.type_aliases);
        if p_base.optional || p_base.error_ty.is_some() {
            return None;
        }
        if p_base.name == "bool" {
            let a_smt =
                lower_contract_bool_expr(arg_id, ctx, caller_subst, in_old, depth, vars_out)?;
            callee_subst.insert(p.name.clone(), ContractSubst::Bool(a_smt));
        } else if integer_range(&p_base.name).is_some() {
            let a_smt =
                lower_contract_int_expr(arg_id, ctx, caller_subst, in_old, depth, vars_out)?;
            callee_subst.insert(p.name.clone(), ContractSubst::Int(a_smt));
        } else {
            return None;
        }
    }
    Some(callee_subst)
}

fn inline_ghost_int_fn(
    gfn: &FnDecl,
    args: &[ExprId],
    ctx: &ContractLowerCtx<'_>,
    caller_subst: &BTreeMap<String, ContractSubst>,
    in_old: bool,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    let FnBody::Block(stmts) = &gfn.body else {
        return None;
    };
    let mut callee_subst =
        build_ghost_callee_subst(gfn, args, ctx, caller_subst, in_old, depth, vars_out)?;
    let empty_types = BTreeMap::new();
    let empty_bools = BTreeMap::new();
    let empty_old = BTreeMap::new();
    let callee_ctx = ContractLowerCtx {
        arena: ctx.arena,
        module: ctx.module,
        dir: ctx.dir,
        var_scalar_types: &empty_types,
        var_is_bool: &empty_bools,
        old_vars: &empty_old,
    };
    for &sid in stmts {
        match ctx.arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = ctx.arena.text.resolve(*name).to_string();
                let is_bool = ty.as_ref().is_some_and(|t| {
                    unwrap_alias_type_ref(t, &ctx.dir.type_aliases).name == "bool"
                });
                if is_bool {
                    let b = lower_contract_bool_expr(
                        *init,
                        &callee_ctx,
                        &callee_subst,
                        false,
                        depth,
                        vars_out,
                    )?;
                    callee_subst.insert(vname, ContractSubst::Bool(b));
                } else if let Some(n) = lower_contract_int_expr(
                    *init,
                    &callee_ctx,
                    &callee_subst,
                    false,
                    depth,
                    vars_out,
                ) {
                    callee_subst.insert(vname, ContractSubst::Int(n));
                } else {
                    let b = lower_contract_bool_expr(
                        *init,
                        &callee_ctx,
                        &callee_subst,
                        false,
                        depth,
                        vars_out,
                    )?;
                    callee_subst.insert(vname, ContractSubst::Bool(b));
                }
            }
            Stmt::Return(Some(ret_expr)) => {
                return lower_contract_int_expr(
                    *ret_expr,
                    &callee_ctx,
                    &callee_subst,
                    false,
                    depth,
                    vars_out,
                );
            }
            _ => return None,
        }
    }
    None
}

fn inline_ghost_bool_stmts(
    stmts: &[StmtId],
    callee_ctx: &ContractLowerCtx<'_>,
    callee_subst: &mut BTreeMap<String, ContractSubst>,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    for (idx, &sid) in stmts.iter().enumerate() {
        match callee_ctx.arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = callee_ctx.arena.text.resolve(*name).to_string();
                let is_bool = ty.as_ref().is_some_and(|t| {
                    unwrap_alias_type_ref(t, &callee_ctx.dir.type_aliases).name == "bool"
                });
                if is_bool {
                    let b = lower_contract_bool_expr(
                        *init,
                        callee_ctx,
                        callee_subst,
                        false,
                        depth,
                        vars_out,
                    )?;
                    callee_subst.insert(vname, ContractSubst::Bool(b));
                } else if let Some(n) =
                    lower_contract_int_expr(*init, callee_ctx, callee_subst, false, depth, vars_out)
                {
                    callee_subst.insert(vname, ContractSubst::Int(n));
                } else {
                    let b = lower_contract_bool_expr(
                        *init,
                        callee_ctx,
                        callee_subst,
                        false,
                        depth,
                        vars_out,
                    )?;
                    callee_subst.insert(vname, ContractSubst::Bool(b));
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let c = lower_contract_bool_expr(
                    *cond,
                    callee_ctx,
                    callee_subst,
                    false,
                    depth,
                    vars_out,
                )?;
                let mut then_sub = callee_subst.clone();
                let t =
                    inline_ghost_bool_stmts(then_body, callee_ctx, &mut then_sub, depth, vars_out)?;
                let e = if !else_body.is_empty() {
                    let mut else_sub = callee_subst.clone();
                    inline_ghost_bool_stmts(else_body, callee_ctx, &mut else_sub, depth, vars_out)?
                } else {
                    inline_ghost_bool_stmts(
                        &stmts[idx + 1..],
                        callee_ctx,
                        callee_subst,
                        depth,
                        vars_out,
                    )?
                };
                return Some(format!("(ite {c} {t} {e})"));
            }
            Stmt::Return(Some(ret_expr)) => {
                return lower_contract_bool_expr(
                    *ret_expr,
                    callee_ctx,
                    callee_subst,
                    false,
                    depth,
                    vars_out,
                );
            }
            _ => return None,
        }
    }
    None
}

fn inline_ghost_bool_fn(
    gfn: &FnDecl,
    args: &[ExprId],
    ctx: &ContractLowerCtx<'_>,
    caller_subst: &BTreeMap<String, ContractSubst>,
    in_old: bool,
    depth: u32,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    let FnBody::Block(stmts) = &gfn.body else {
        return None;
    };
    let mut callee_subst =
        build_ghost_callee_subst(gfn, args, ctx, caller_subst, in_old, depth, vars_out)?;
    let empty_types = BTreeMap::new();
    let empty_bools = BTreeMap::new();
    let empty_old = BTreeMap::new();
    let callee_ctx = ContractLowerCtx {
        arena: ctx.arena,
        module: ctx.module,
        dir: ctx.dir,
        var_scalar_types: &empty_types,
        var_is_bool: &empty_bools,
        old_vars: &empty_old,
    };
    inline_ghost_bool_stmts(stmts, &callee_ctx, &mut callee_subst, depth, vars_out)
}

fn expr_uses_old(id: ExprId, arena: &AstArena) -> bool {
    match arena.expr(id) {
        Expr::Call { callee, args } => {
            let cu = refinement::unwrap_grouped(*callee, arena);
            if matches!(arena.expr(cu), Expr::Ident(s) if arena.text.resolve(*s) == "old") {
                return true;
            }
            expr_uses_old(*callee, arena) || args.iter().any(|&a| expr_uses_old(a, arena))
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Try(inner)
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::Unary { rhs: inner, .. }
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner) => expr_uses_old(*inner, arena),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => expr_uses_old(*lhs, arena) || expr_uses_old(*rhs, arena),
        Expr::BitSlice { base, hi, lo } => {
            expr_uses_old(*base, arena) || expr_uses_old(*hi, arena) || expr_uses_old(*lo, arena)
        }
        _ => false,
    }
}

fn stmts_contracts_use_old(stmts: &[StmtId], arena: &AstArena) -> bool {
    for &sid in stmts {
        if let Some(cs) = arena.loop_contracts.get(&sid) {
            for c in cs {
                if c.expr.is_some_and(|e| expr_uses_old(e, arena))
                    || c.extra_exprs.iter().any(|&e| expr_uses_old(e, arena))
                {
                    return true;
                }
            }
        }
        match arena.stmt(sid) {
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if stmts_contracts_use_old(then_body, arena)
                    || stmts_contracts_use_old(else_body, arena)
                {
                    return true;
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                if stmts_contracts_use_old(body, arena) || stmts_contracts_use_old(else_body, arena)
                {
                    return true;
                }
            }
            Stmt::Switch { arms, .. } => {
                if arms.iter().any(|a| stmts_contracts_use_old(&a.body, arena)) {
                    return true;
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Foreach { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body)
                if stmts_contracts_use_old(body, arena) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn all_paths_return(stmts: &[StmtId], arena: &AstArena) -> bool {
    let Some(&last) = stmts.last() else {
        return false;
    };
    match arena.stmt(last) {
        Stmt::Return(_) => true,
        Stmt::Snapshot { body, .. } => all_paths_return(body, arena),
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            !else_body.is_empty()
                && all_paths_return(then_body, arena)
                && all_paths_return(else_body, arena)
        }
        Stmt::Switch { arms, .. } => {
            if arms.is_empty() || !arms.iter().all(|a| all_paths_return(&a.body, arena)) {
                return false;
            }
            let has_default = arms
                .iter()
                .any(|a| matches!(a.pattern, dekker_front::ast::SwitchPattern::Default));
            let has_some_and_none = arms
                .iter()
                .any(|a| matches!(a.pattern, dekker_front::ast::SwitchPattern::Some(_)))
                && arms
                    .iter()
                    .any(|a| matches!(a.pattern, dekker_front::ast::SwitchPattern::None));
            let has_ok_and_err = arms
                .iter()
                .any(|a| matches!(a.pattern, dekker_front::ast::SwitchPattern::Ok(_)))
                && arms
                    .iter()
                    .any(|a| matches!(a.pattern, dekker_front::ast::SwitchPattern::Err(_)));
            has_default || has_some_and_none || has_ok_and_err
        }
        _ => false,
    }
}

fn stmts_contain_break(stmts: &[StmtId], arena: &AstArena) -> bool {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Break => return true,
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if stmts_contain_break(then_body, arena) || stmts_contain_break(else_body, arena) {
                    return true;
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                if stmts_contain_break(body, arena) || stmts_contain_break(else_body, arena) {
                    return true;
                }
            }
            Stmt::Switch { arms, .. } => {
                if arms.iter().any(|a| stmts_contain_break(&a.body, arena)) {
                    return true;
                }
            }
            Stmt::Snapshot { body, .. } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                if stmts_contain_break(body, arena) {
                    return true;
                }
            }
            // Do NOT descend into nested loops: an inner `break` only exits the inner loop.
            Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::ForRange { .. }
            | Stmt::Foreach { .. } => {}
            _ => {}
        }
    }
    false
}

fn assume_var_eq_contract_expr(
    var_name: &str,
    init: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
) {
    let Some(&is_bool) = walk.ref_env.var_is_bool.get(var_name) else {
        return;
    };
    let lowered = {
        let ctx = ContractLowerCtx {
            arena,
            module: walk.module,
            dir,
            var_scalar_types: &walk.ref_env.var_scalar_types,
            var_is_bool: &walk.ref_env.var_is_bool,
            old_vars: &walk.old_vars,
        };
        let empty = BTreeMap::new();
        let mut vars = BTreeSet::new();
        let rhs = if is_bool {
            lower_contract_bool_expr(init, &ctx, &empty, false, 0, &mut vars)
        } else {
            lower_contract_int_expr(init, &ctx, &empty, false, 0, &mut vars)
        };
        rhs.map(|s| (s, vars))
    };
    if let Some((rhs_smt, mut vars)) = lowered {
        if !vars.contains(var_name) {
            vars.insert(var_name.to_string());
            walk.ref_env.premises.push(refinement::RefinementPremise {
                smt: format!("(= {} {})", refinement::smt_var_name(var_name), rhs_smt),
                vars,
            });
        }
    }
}

fn assume_contract_cond_expr(
    cond: ExprId,
    truth: bool,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
) {
    let lowered = {
        let ctx = ContractLowerCtx {
            arena,
            module: walk.module,
            dir,
            var_scalar_types: &walk.ref_env.var_scalar_types,
            var_is_bool: &walk.ref_env.var_is_bool,
            old_vars: &walk.old_vars,
        };
        let empty = BTreeMap::new();
        let mut vars = BTreeSet::new();
        lower_contract_bool_expr(cond, &ctx, &empty, false, 0, &mut vars).map(|s| (s, vars))
    };
    if let Some((smt, vars)) = lowered {
        let final_smt = if truth { smt } else { format!("(not {smt})") };
        walk.ref_env.premises.push(refinement::RefinementPremise {
            smt: final_smt,
            vars,
        });
    }
}

fn replace_smt_symbol(smt: &str, old_sym: &str, new_sym: &str) -> String {
    let bytes = smt.as_bytes();
    let mut out = String::with_capacity(smt.len() + 16);
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let tok = &smt[start..i];
            if tok == old_sym {
                out.push_str(new_sym);
            } else {
                out.push_str(tok);
            }
        } else {
            let ch = smt[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn rename_var_in_premises(
    premises: &mut [refinement::RefinementPremise],
    old_var: &str,
    new_var: &str,
) {
    let old_sym = refinement::smt_var_name(old_var);
    let new_sym = refinement::smt_var_name(new_var);
    for p in premises {
        if p.vars.remove(old_var) {
            p.vars.insert(new_var.to_string());
            p.smt = replace_smt_symbol(&p.smt, &old_sym, &new_sym);
        }
    }
}

fn prepare_ssa_assign(
    vname: &str,
    op: AssignOp,
    value: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
) -> Option<(String, BTreeSet<String>)> {
    let &is_bool = walk.ref_env.var_is_bool.get(vname)?;
    let (mut rhs_smt, mut rhs_vars) = {
        let ctx = ContractLowerCtx {
            arena,
            module: walk.module,
            dir,
            var_scalar_types: &walk.ref_env.var_scalar_types,
            var_is_bool: &walk.ref_env.var_is_bool,
            old_vars: &walk.old_vars,
        };
        let empty = BTreeMap::new();
        let mut vars = BTreeSet::new();
        match op {
            AssignOp::Assign => {
                let s = if is_bool {
                    lower_contract_bool_expr(value, &ctx, &empty, false, 0, &mut vars)?
                } else {
                    lower_contract_int_expr(value, &ctx, &empty, false, 0, &mut vars)?
                };
                (s, vars)
            }
            AssignOp::AddAssign if !is_bool => {
                let r = lower_contract_int_expr(value, &ctx, &empty, false, 0, &mut vars)?;
                vars.insert(vname.to_string());
                (format!("(+ {} {r})", refinement::smt_var_name(vname)), vars)
            }
            AssignOp::SubAssign if !is_bool => {
                let r = lower_contract_int_expr(value, &ctx, &empty, false, 0, &mut vars)?;
                vars.insert(vname.to_string());
                (format!("(- {} {r})", refinement::smt_var_name(vname)), vars)
            }
            AssignOp::MulAssign if !is_bool => {
                let c = contract_const_int(value, &ctx)?;
                vars.insert(vname.to_string());
                (
                    format!("(* {} {})", refinement::smt_var_name(vname), smt_integer(c)),
                    vars,
                )
            }
            _ => return None,
        }
    };

    // Rename all pre-assignment occurrences of `vname` in active premises and in `rhs_smt`
    // to a fresh SSA variable so subsequent `invalidate_location` leaves pre-state facts intact.
    let needs_rename =
        rhs_vars.contains(vname) || walk.ref_env.premises.iter().any(|p| p.vars.contains(vname));
    if needs_rename {
        let prev = walk.fresh_ssa_var(vname);
        if let Some(ty) = walk.ref_env.var_scalar_types.get(vname).cloned() {
            walk.ref_env.var_scalar_types.insert(prev.clone(), ty);
        }
        walk.ref_env.var_is_bool.insert(prev.clone(), is_bool);
        if walk.ref_env.unbounded_int_vars.contains(vname) {
            walk.ref_env.unbounded_int_vars.insert(prev.clone());
        }
        if walk.ref_env.unbounded_upper_vars.contains(vname) {
            walk.ref_env.unbounded_upper_vars.insert(prev.clone());
        }
        rename_var_in_premises(&mut walk.ref_env.premises, vname, &prev);
        if rhs_vars.remove(vname) {
            rhs_vars.insert(prev.clone());
            rhs_smt = replace_smt_symbol(
                &rhs_smt,
                &refinement::smt_var_name(vname),
                &refinement::smt_var_name(&prev),
            );
        }
    }
    Some((rhs_smt, rhs_vars))
}

fn alpha_rename_branch_locals(
    slice: &mut [refinement::RefinementPremise],
    branch_env: &refinement::RefinementEnv,
    pre_vars: &BTreeMap<String, bool>,
    walk: &mut FnWalk<'_>,
    base_env: &mut refinement::RefinementEnv,
) {
    let mut locals_to_rename = BTreeSet::new();
    for p in slice.iter() {
        for v in &p.vars {
            if !pre_vars.contains_key(v) && !v.starts_with("__ssa_") && !v.starts_with("__old_") {
                locals_to_rename.insert(v.clone());
            }
        }
    }
    for loc in locals_to_rename {
        let fresh = walk.fresh_ssa_var(&loc);
        if let Some(ty) = branch_env.var_scalar_types.get(&loc).cloned() {
            base_env.var_scalar_types.insert(fresh.clone(), ty);
        }
        if let Some(&ib) = branch_env.var_is_bool.get(&loc) {
            base_env.var_is_bool.insert(fresh.clone(), ib);
        }
        if branch_env.unbounded_int_vars.contains(&loc) {
            base_env.unbounded_int_vars.insert(fresh.clone());
        }
        if branch_env.unbounded_upper_vars.contains(&loc) {
            base_env.unbounded_upper_vars.insert(fresh.clone());
        }
        rename_var_in_premises(slice, &loc, &fresh);
    }
}

fn conjoin_premises(slice: &[refinement::RefinementPremise]) -> (String, BTreeSet<String>) {
    let mut vars = BTreeSet::new();
    for p in slice {
        vars.extend(p.vars.iter().cloned());
    }
    let smt = match slice.len() {
        0 => "true".to_string(),
        1 => slice[0].smt.clone(),
        _ => {
            let parts: Vec<&str> = slice.iter().map(|p| p.smt.as_str()).collect();
            format!("(and {})", parts.join(" "))
        }
    };
    (smt, vars)
}

fn build_nonneg_smt(terms: &[String]) -> String {
    match terms.len() {
        0 => "true".to_string(),
        1 => format!("(>= {} 0)", terms[0]),
        _ => {
            let parts: Vec<String> = terms.iter().map(|t| format!("(>= {t} 0)")).collect();
            format!("(and {})", parts.join(" "))
        }
    }
}

fn build_lex_lt_smt(after: &[String], before: &[String]) -> String {
    if after.len() == 1 && before.len() == 1 {
        return format!("(< {} {})", after[0], before[0]);
    }
    let mut disjuncts = Vec::with_capacity(after.len());
    for (i, (a_i, b_i)) in after.iter().zip(before.iter()).enumerate() {
        if i == 0 {
            disjuncts.push(format!("(< {a_i} {b_i})"));
        } else {
            let mut conj = Vec::with_capacity(i + 1);
            for (a_j, b_j) in after.iter().zip(before.iter()).take(i) {
                conj.push(format!("(= {a_j} {b_j})"));
            }
            conj.push(format!("(< {a_i} {b_i})"));
            disjuncts.push(format!("(and {})", conj.join(" ")));
        }
    }
    match disjuncts.len() {
        0 => "false".to_string(),
        1 => disjuncts.into_iter().next().unwrap(),
        _ => format!("(or {})", disjuncts.join(" ")),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_contract_lia_vc(
    subject: &str,
    kind: &str,
    description: &str,
    header_comment: &str,
    goal_smt: Option<String>,
    goal_vars: &BTreeSet<String>,
    extra_premises: &[(String, BTreeSet<String>)],
    extra_var_types: &BTreeMap<String, String>,
    extra_var_is_bool: &BTreeMap<String, bool>,
    walk: &FnWalk<'_>,
    fail_reason: String,
    obligations: &mut Vec<ProofObligation>,
) -> ProofStatus {
    let mut smt2 = String::new();
    let _ = writeln!(smt2, "; {}", sanitize_smt_comment(header_comment));
    smt2.push_str("(set-logic QF_LIA)\n");

    let mut all_vars: BTreeSet<String> = goal_vars.clone();
    for p in &walk.ref_env.premises {
        all_vars.extend(p.vars.iter().cloned());
    }
    for (_, evars) in extra_premises {
        all_vars.extend(evars.iter().cloned());
    }

    let mut declared_smt_names = BTreeSet::new();
    for v in &all_vars {
        let sv = refinement::smt_var_name(v);
        if !declared_smt_names.insert(sv.clone()) {
            continue;
        }
        let is_bool = extra_var_is_bool
            .get(v)
            .copied()
            .or_else(|| walk.ref_env.var_is_bool.get(v).copied())
            .unwrap_or(false);
        let sort = if is_bool { "Bool" } else { "Int" };
        let _ = writeln!(smt2, "(declare-const {sv} {sort})");
    }

    let mut bounded_smt_names = BTreeSet::new();
    for v in &all_vars {
        let sv = refinement::smt_var_name(v);
        if !bounded_smt_names.insert(sv.clone()) {
            continue;
        }
        let is_bool = extra_var_is_bool
            .get(v)
            .copied()
            .or_else(|| walk.ref_env.var_is_bool.get(v).copied())
            .unwrap_or(false);
        if is_bool || walk.ref_env.unbounded_int_vars.contains(v) {
            continue;
        }
        let ty_name = extra_var_types
            .get(v)
            .or_else(|| walk.ref_env.var_scalar_types.get(v))
            .or_else(|| walk.var_types.get(v));
        if let Some(ty) = ty_name {
            if let Some((type_lo, type_hi)) = integer_range(ty) {
                let mut lo = type_lo;
                let mut hi = type_hi;
                if let Some(&(g_lo, g_hi)) = walk.conversion_bounds.get(v) {
                    lo = lo.max(g_lo);
                    hi = hi.min(g_hi);
                }
                if walk.ref_env.unbounded_upper_vars.contains(v) {
                    let _ = writeln!(
                        smt2,
                        "(assert (>= {} {})) ; lower domain of `{}: {}`",
                        sv,
                        smt_integer(lo),
                        sanitize_smt_comment(v),
                        sanitize_smt_comment(ty)
                    );
                } else {
                    let _ = writeln!(
                        smt2,
                        "(assert (and (>= {} {}) (<= {} {}))) ; domain of `{}: {}`",
                        sv,
                        smt_integer(lo),
                        sv,
                        smt_integer(hi),
                        sanitize_smt_comment(v),
                        sanitize_smt_comment(ty)
                    );
                }
            }
        }
    }

    for p in &walk.ref_env.premises {
        let _ = writeln!(smt2, "(assert {})", p.smt);
    }
    for (esmt, _) in extra_premises {
        let _ = writeln!(smt2, "(assert {})", esmt);
    }

    if let Some(goal) = goal_smt {
        let _ = writeln!(smt2, "(assert (not {goal})) ; negated contract VC");
    } else {
        smt2.push_str("(assert true) ; fail-closed: unlowerable contract expression\n");
    }
    smt2.push_str("(check-sat)\n");

    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, walk.solver, || fail_reason);
    push_obligation(
        obligations,
        subject.to_string(),
        kind.to_string(),
        description.to_string(),
        smt2,
        status,
        solver_name,
        cex,
    );
    status
}

fn verify_fn_ensures_at_exit(
    ret_expr: Option<ExprId>,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let ensures = walk.fn_ensures.clone();
    let ret_base = unwrap_alias_type_ref(walk.ret_ty, &dir.type_aliases);
    let mut subst: BTreeMap<String, ContractSubst> = BTreeMap::new();
    let mut ret_vars: BTreeSet<String> = BTreeSet::new();
    let mut extra_var_types: BTreeMap<String, String> = BTreeMap::new();
    let mut extra_var_is_bool: BTreeMap<String, bool> = BTreeMap::new();
    let mut summary_premises: Vec<(String, BTreeSet<String>)> = Vec::new();

    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };

    if let Some(expr_id) = ret_expr {
        let unwrapped = refinement::unwrap_grouped(expr_id, arena);
        if ret_base.error_ty.is_some() {
            match arena.expr(unwrapped) {
                Expr::ErrVal(_) => {
                    subst.insert("ok".to_string(), ContractSubst::Bool("false".to_string()));
                }
                Expr::OkVal(Some(inner)) => {
                    subst.insert("ok".to_string(), ContractSubst::Bool("true".to_string()));
                    let empty = BTreeMap::new();
                    if ret_base.name == "bool" {
                        if let Some(s) =
                            lower_contract_bool_expr(*inner, &ctx, &empty, false, 0, &mut ret_vars)
                        {
                            subst.insert("result".to_string(), ContractSubst::Bool(s));
                        }
                    } else if integer_range(&ret_base.name).is_some() {
                        if let Some(s) =
                            lower_contract_int_expr(*inner, &ctx, &empty, false, 0, &mut ret_vars)
                        {
                            subst.insert("result".to_string(), ContractSubst::Int(s));
                        } else {
                            let fresh = "__result".to_string();
                            ret_vars.insert(fresh.clone());
                            extra_var_types.insert(fresh.clone(), ret_base.name.clone());
                            extra_var_is_bool.insert(fresh.clone(), false);
                            subst.insert(
                                "result".to_string(),
                                ContractSubst::Int(refinement::smt_var_name(&fresh)),
                            );
                        }
                    }
                }
                Expr::OkVal(None) => {
                    subst.insert("ok".to_string(), ContractSubst::Bool("true".to_string()));
                }
                _ => {}
            }
        } else if !ret_base.optional {
            let empty = BTreeMap::new();
            if ret_base.name == "bool" {
                if let Some(s) =
                    lower_contract_bool_expr(unwrapped, &ctx, &empty, false, 0, &mut ret_vars)
                {
                    subst.insert("result".to_string(), ContractSubst::Bool(s));
                } else {
                    let fresh = "__result".to_string();
                    ret_vars.insert(fresh.clone());
                    extra_var_is_bool.insert(fresh.clone(), true);
                    subst.insert(
                        "result".to_string(),
                        ContractSubst::Bool(refinement::smt_var_name(&fresh)),
                    );
                }
            } else if integer_range(&ret_base.name).is_some() {
                if let Some(s) =
                    lower_contract_int_expr(unwrapped, &ctx, &empty, false, 0, &mut ret_vars)
                {
                    subst.insert("result".to_string(), ContractSubst::Int(s));
                } else if let Some(premises) = assume_call_summary(
                    unwrapped,
                    &ctx,
                    &ret_base.name,
                    &mut ret_vars,
                    &mut extra_var_types,
                    &mut extra_var_is_bool,
                    &mut subst,
                ) {
                    summary_premises = premises;
                } else {
                    let fresh = "__result".to_string();
                    ret_vars.insert(fresh.clone());
                    extra_var_types.insert(fresh.clone(), ret_base.name.clone());
                    extra_var_is_bool.insert(fresh.clone(), false);
                    subst.insert(
                        "result".to_string(),
                        ContractSubst::Int(refinement::smt_var_name(&fresh)),
                    );
                }
            }
        }
    }

    for (ens_expr, ens_text, kind) in &ensures {
        let mut goal_vars = ret_vars.clone();
        let goal_smt = lower_contract_bool_expr(*ens_expr, &ctx, &subst, false, 0, &mut goal_vars);
        let _ = emit_contract_lia_vc(
            &walk.subject,
            kind,
            &format!("`ensures({ens_text})`"),
            &format!(
                "Dekker VC: Postcondition `ensures({ens_text})` on `{}`",
                walk.subject
            ),
            goal_smt,
            &goal_vars,
            &summary_premises,
            &extra_var_types,
            &extra_var_is_bool,
            walk,
            format!(
                "postcondition `ensures({ens_text})` failed on `{}`",
                walk.subject
            ),
            obligations,
        );
    }
    walk.ensures_checked.fill(true);
}

fn assume_call_summary(
    ret_expr: ExprId,
    ctx: &ContractLowerCtx<'_>,
    ret_ty: &str,
    ret_vars: &mut BTreeSet<String>,
    extra_var_types: &mut BTreeMap<String, String>,
    extra_var_is_bool: &mut BTreeMap<String, bool>,
    subst: &mut BTreeMap<String, ContractSubst>,
) -> Option<Vec<(String, BTreeSet<String>)>> {
    let Expr::Call { callee, args } = ctx.arena.expr(ret_expr) else {
        return None;
    };
    let (params, contracts) = callee_summary_contracts(ctx.module, ctx.dir, *callee)?;
    if !contracts
        .iter()
        .any(|c| c.kind == ContractKind::Ensures && c.expr.is_some())
    {
        return None;
    }
    let fresh = "__call_result".to_string();
    ret_vars.insert(fresh.clone());
    extra_var_types.insert(fresh.clone(), ret_ty.to_string());
    extra_var_is_bool.insert(fresh.clone(), false);
    subst.insert(
        "result".to_string(),
        ContractSubst::Int(refinement::smt_var_name(&fresh)),
    );

    let mut callee_subst = BTreeMap::new();
    callee_subst.insert(
        "result".to_string(),
        ContractSubst::Int(refinement::smt_var_name(&fresh)),
    );
    let empty = BTreeMap::new();
    for (param, arg) in params.iter().zip(args.iter()) {
        let mut arg_vars = BTreeSet::new();
        if let Some(smt) = lower_contract_int_expr(*arg, ctx, &empty, false, 0, &mut arg_vars) {
            ret_vars.extend(arg_vars);
            callee_subst.insert(param.name.clone(), ContractSubst::Int(smt));
        } else {
            let smt = lower_contract_bool_expr(*arg, ctx, &empty, false, 0, &mut arg_vars)?;
            ret_vars.extend(arg_vars);
            callee_subst.insert(param.name.clone(), ContractSubst::Bool(smt));
        }
    }

    let mut premises = Vec::new();
    for contract in contracts {
        if contract.kind != ContractKind::Ensures {
            continue;
        }
        let Some(eid) = contract.expr else {
            continue;
        };
        let mut vars = BTreeSet::new();
        if let Some(pred) = lower_contract_bool_expr(eid, ctx, &callee_subst, false, 0, &mut vars) {
            premises.push((pred, vars));
        }
    }
    if premises.is_empty() {
        None
    } else {
        Some(premises)
    }
}

fn callee_summary_contracts(
    module: &Module,
    dir: &DirModule,
    callee: ExprId,
) -> Option<(Vec<ParamDecl>, Vec<ContractClause>)> {
    match module.arena.expr(callee) {
        Expr::Ident(sym) => {
            let name = module.arena.text.resolve(*sym);
            module
                .functions
                .iter()
                .find(|f| f.name == name && !f.is_ghost)
                .map(|f| (f.params.clone(), f.contracts.clone()))
        }
        Expr::Field { base, field } => {
            let name = module.arena.text.resolve(*field);
            let recv_ty = dir
                .expr_types
                .get(base)
                .map(|t| t.name.trim_end_matches('?').to_string())?;
            if let Some(&idx) = dir.interface_index.get(&recv_ty) {
                let sig = module.interfaces[idx]
                    .methods
                    .iter()
                    .find(|m| m.name == name)?;
                return Some((sig.params.clone(), sig.contracts.clone()));
            }
            let mut matches = Vec::new();
            for imp in &module.implements {
                if imp.target_ty != recv_ty {
                    continue;
                }
                if let Some(method) = imp.methods.iter().find(|m| m.name == name) {
                    matches.push((method.params.clone(), method.contracts.clone()));
                }
            }
            if matches.len() == 1 {
                matches.pop()
            } else {
                None
            }
        }
        _ => None,
    }
}

fn verify_recursive_decreases_call(
    cname: &str,
    args: &[ExprId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let decreases = walk.fn_decreases.clone();
    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };

    let mut param_subst: BTreeMap<String, ContractSubst> = BTreeMap::new();
    let mut param_vars: BTreeSet<String> = BTreeSet::new();
    let mut arg_subst: BTreeMap<String, ContractSubst> = BTreeMap::new();
    let mut arg_vars: BTreeSet<String> = BTreeSet::new();
    let mut extra_var_types: BTreeMap<String, String> = BTreeMap::new();
    let mut extra_var_is_bool: BTreeMap<String, bool> = BTreeMap::new();
    let empty = BTreeMap::new();

    for (idx, p) in walk.fn_params.iter().enumerate() {
        let p_base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if let Some(old_name) = walk.old_vars.get(&p.name) {
            param_vars.insert(old_name.clone());
            if walk.ref_env.var_is_bool.get(old_name) == Some(&true) {
                param_subst.insert(
                    p.name.clone(),
                    ContractSubst::Bool(refinement::smt_var_name(old_name)),
                );
            } else {
                param_subst.insert(
                    p.name.clone(),
                    ContractSubst::Int(refinement::smt_var_name(old_name)),
                );
            }
        }
        if let Some(&arg_id) = args.get(idx) {
            if !p_base.optional && p_base.error_ty.is_none() {
                if p_base.name == "bool" {
                    if let Some(s) =
                        lower_contract_bool_expr(arg_id, &ctx, &empty, false, 0, &mut arg_vars)
                    {
                        arg_subst.insert(p.name.clone(), ContractSubst::Bool(s));
                    } else {
                        let fresh = format!("__rec_arg_{idx}");
                        arg_vars.insert(fresh.clone());
                        extra_var_is_bool.insert(fresh.clone(), true);
                        arg_subst.insert(
                            p.name.clone(),
                            ContractSubst::Bool(refinement::smt_var_name(&fresh)),
                        );
                    }
                } else if integer_range(&p_base.name).is_some() {
                    if let Some(s) =
                        lower_contract_int_expr(arg_id, &ctx, &empty, false, 0, &mut arg_vars)
                    {
                        arg_subst.insert(p.name.clone(), ContractSubst::Int(s));
                    } else {
                        let fresh = format!("__rec_arg_{idx}");
                        arg_vars.insert(fresh.clone());
                        extra_var_types.insert(fresh.clone(), p_base.name.clone());
                        extra_var_is_bool.insert(fresh.clone(), false);
                        arg_subst.insert(
                            p.name.clone(),
                            ContractSubst::Int(refinement::smt_var_name(&fresh)),
                        );
                    }
                }
            }
        }
    }

    for (comps, dec_text) in &decreases {
        let mut goal_vars: BTreeSet<String> = BTreeSet::new();
        let mut param_ms = Vec::with_capacity(comps.len());
        let mut arg_ms = Vec::with_capacity(comps.len());
        let mut ok = !comps.is_empty();
        for &comp in comps {
            let mut pv = param_vars.clone();
            let mut av = arg_vars.clone();
            match (
                lower_contract_int_expr(comp, &ctx, &param_subst, false, 0, &mut pv),
                lower_contract_int_expr(comp, &ctx, &arg_subst, false, 0, &mut av),
            ) {
                (Some(pm), Some(am)) => {
                    goal_vars.extend(pv);
                    goal_vars.extend(av);
                    param_ms.push(pm);
                    arg_ms.push(am);
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        let goal_smt = if ok {
            let nonneg = build_nonneg_smt(&arg_ms);
            let lt = build_lex_lt_smt(&arg_ms, &param_ms);
            Some(format!("(and {nonneg} {lt})"))
        } else {
            None
        };
        let _ = emit_contract_lia_vc(
            &walk.subject,
            "fn_decreases",
            &format!("recursive call `{cname}` satisfies `decreases({dec_text})`"),
            &format!(
                "Dekker VC: Recursive termination `decreases({dec_text})` at call `{cname}` in `{}`",
                walk.subject
            ),
            goal_smt,
            &goal_vars,
            &[],
            &extra_var_types,
            &extra_var_is_bool,
            walk,
            format!(
                "recursive call `{cname}` does not strictly decrease non-negative measure `decreases({dec_text})`"
            ),
            obligations,
        );
    }
    walk.fn_decreases_checked_any = true;
}

fn verify_fn_decreases_entry(
    contract: &ContractClause,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let mut comps = Vec::new();
    if let Some(first) = contract.expr {
        comps.push(first);
    }
    comps.extend(contract.extra_exprs.iter().copied());
    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };
    let mut param_subst = BTreeMap::new();
    let mut goal_vars = BTreeSet::new();
    for (p, old_name) in &walk.old_vars {
        goal_vars.insert(old_name.clone());
        if walk.ref_env.var_is_bool.get(old_name) == Some(&true) {
            param_subst.insert(
                p.clone(),
                ContractSubst::Bool(refinement::smt_var_name(old_name)),
            );
        } else {
            param_subst.insert(
                p.clone(),
                ContractSubst::Int(refinement::smt_var_name(old_name)),
            );
        }
    }
    let mut ms = Vec::with_capacity(comps.len());
    let mut ok = !comps.is_empty();
    for &comp in &comps {
        if let Some(m) = lower_contract_int_expr(comp, &ctx, &param_subst, false, 0, &mut goal_vars)
        {
            ms.push(m);
        } else {
            ok = false;
            break;
        }
    }
    let goal_smt = ok.then(|| build_nonneg_smt(&ms));
    let empty_ty = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    let _ = emit_contract_lia_vc(
        &walk.subject,
        "fn_decreases",
        &format!(
            "`decreases({})` is well-founded on entry",
            contract.expr_text
        ),
        &format!(
            "Dekker VC: Entry well-foundedness `decreases({})` on `{}`",
            contract.expr_text, walk.subject
        ),
        goal_smt,
        &goal_vars,
        &[],
        &empty_ty,
        &empty_bool,
        walk,
        format!(
            "`decreases({})` is not provably non-negative on entry to `{}`",
            contract.expr_text, walk.subject
        ),
        obligations,
    );
}

fn check_loop_invariants(
    invariants: &[&ContractClause],
    kind: &str,
    phase_label: &str,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) -> bool {
    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };
    let empty = BTreeMap::new();
    let empty_ty = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    let mut all_proven = true;
    for inv in invariants {
        let mut goal_vars = BTreeSet::new();
        let goal_smt = inv
            .expr
            .and_then(|e| lower_contract_bool_expr(e, &ctx, &empty, false, 0, &mut goal_vars));
        let status = emit_contract_lia_vc(
            &walk.subject,
            kind,
            &format!("loop invariant `{}` {phase_label}", inv.expr_text),
            &format!(
                "Dekker VC: Loop invariant ({kind}) `invariant({})` in `{}`",
                inv.expr_text, walk.subject
            ),
            goal_smt,
            &goal_vars,
            &[],
            &empty_ty,
            &empty_bool,
            walk,
            format!(
                "loop invariant `{}` failed ({phase_label}) in `{}`",
                inv.expr_text, walk.subject
            ),
            obligations,
        );
        let inv_span = inv.expr.map_or(inv.span, |e| arena.expr_span(e));
        walk.p31_loop_invariant_spans
            .borrow_mut()
            .insert(((inv_span.start, inv_span.end), kind.to_string()));
        if status != ProofStatus::Proven {
            all_proven = false;
        }
    }
    all_proven
}

fn apply_for_range_increment(var_name: &str, elem_ty: &str, walk: &mut FnWalk<'_>) {
    let prev_i = walk.fresh_ssa_var(var_name);
    walk.ref_env
        .var_scalar_types
        .insert(prev_i.clone(), elem_ty.to_string());
    walk.ref_env.var_is_bool.insert(prev_i.clone(), false);
    if walk.ref_env.unbounded_int_vars.contains(var_name) {
        walk.ref_env.unbounded_int_vars.insert(prev_i.clone());
    }
    if walk.ref_env.unbounded_upper_vars.contains(var_name) {
        walk.ref_env.unbounded_upper_vars.insert(prev_i.clone());
    }
    rename_var_in_premises(&mut walk.ref_env.premises, var_name, &prev_i);
    let mut pvars = BTreeSet::new();
    pvars.insert(var_name.to_string());
    pvars.insert(prev_i.clone());
    walk.ref_env.premises.push(refinement::RefinementPremise {
        smt: format!(
            "(= {} (+ {} 1))",
            refinement::smt_var_name(var_name),
            refinement::smt_var_name(&prev_i)
        ),
        vars: pvars,
    });
}

fn expr_mentions_ident(expr_id: ExprId, target: &str, arena: &AstArena) -> bool {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => arena.text.resolve(*sym) == target,
        Expr::Grouped(e)
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::Try(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Field { base: e, .. }
        | Expr::OptionalField { base: e, .. }
        | Expr::NumericConversion { receiver: e, .. }
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e)
        | Expr::IsPattern { scrutinee: e, .. } => expr_mentions_ident(*e, target, arena),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => expr_mentions_ident(*lhs, target, arena) || expr_mentions_ident(*rhs, target, arena),
        Expr::BitSlice { base, hi, lo } => {
            expr_mentions_ident(*base, target, arena)
                || expr_mentions_ident(*hi, target, arena)
                || expr_mentions_ident(*lo, target, arena)
        }
        Expr::Call { callee, args } => {
            expr_mentions_ident(*callee, target, arena)
                || args.iter().any(|&a| expr_mentions_ident(a, target, arena))
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .any(|(_, e)| expr_mentions_ident(*e, target, arena)),
        Expr::Switch { scrutinee, arms } => {
            expr_mentions_ident(*scrutinee, target, arena)
                || arms.iter().any(|a| {
                    let pat = match a.pattern {
                        dekker_front::ast::SwitchPattern::Expr(p) => {
                            expr_mentions_ident(p, target, arena)
                        }
                        _ => false,
                    };
                    pat || expr_mentions_ident(a.value, target, arena)
                })
        }
        Expr::Query { source, stages } => {
            expr_mentions_ident(*source, target, arena)
                || stages.iter().any(|st| {
                    st.rhs_region
                        .is_some_and(|r| expr_mentions_ident(r, target, arena))
                        || expr_mentions_ident(st.lambda_body, target, arena)
                })
        }
        Expr::InterpStr(parts) => parts.iter().any(|p| match p {
            dekker_front::ast::InterpPart::Expr(e) => expr_mentions_ident(*e, target, arena),
            dekker_front::ast::InterpPart::Literal(_) => false,
        }),
        _ => false,
    }
}

struct SavedBlockShadow {
    had_outer: bool,
    outer_ssa: Option<String>,
    var_type: Option<String>,
    param_region: Option<usize>,
    cursor: Option<usize>,
    conversion_bound: Option<(i128, i128)>,
    declared_ty: Option<TypeRef>,
    scalar_ty: Option<String>,
    is_bool: Option<bool>,
    fn_ty: Option<TypeRef>,
    unbounded_int: bool,
    unbounded_upper: bool,
}

fn walk_scoped_stmts(
    body: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let mut shadowed: BTreeMap<String, SavedBlockShadow> = BTreeMap::new();
    for &sid in body {
        if let Stmt::VarDecl { name, .. } = arena.stmt(sid) {
            let vname = arena.text.resolve(*name).to_string();
            if !shadowed.contains_key(&vname) {
                let has_premises = walk
                    .ref_env
                    .premises
                    .iter()
                    .any(|p| p.vars.contains(&vname));
                let had_outer = walk.var_types.contains_key(&vname)
                    || walk.param_regions.contains_key(&vname)
                    || walk.cursors.contains_key(&vname)
                    || walk.ref_env.var_scalar_types.contains_key(&vname)
                    || walk.ref_env.var_is_bool.contains_key(&vname)
                    || walk.ref_env.var_declared_tys.contains_key(&vname)
                    || walk.ref_env.var_fn_types.contains_key(&vname)
                    || has_premises;
                let outer_ssa = if had_outer && has_premises {
                    let ssa = walk.fresh_ssa_var(&format!("outer_{vname}"));
                    if let Some(ty) = walk.ref_env.var_scalar_types.get(&vname).cloned() {
                        walk.ref_env.var_scalar_types.insert(ssa.clone(), ty);
                    }
                    if let Some(&ib) = walk.ref_env.var_is_bool.get(&vname) {
                        walk.ref_env.var_is_bool.insert(ssa.clone(), ib);
                    }
                    if walk.ref_env.unbounded_int_vars.contains(&vname) {
                        walk.ref_env.unbounded_int_vars.insert(ssa.clone());
                    }
                    if walk.ref_env.unbounded_upper_vars.contains(&vname) {
                        walk.ref_env.unbounded_upper_vars.insert(ssa.clone());
                    }
                    rename_var_in_premises(&mut walk.ref_env.premises, &vname, &ssa);
                    Some(ssa)
                } else {
                    None
                };
                shadowed.insert(
                    vname.clone(),
                    SavedBlockShadow {
                        had_outer,
                        outer_ssa,
                        var_type: walk.var_types.get(&vname).cloned(),
                        param_region: walk.param_regions.get(&vname).copied(),
                        cursor: walk.cursors.get(&vname).copied(),
                        conversion_bound: walk.conversion_bounds.get(&vname).copied(),
                        declared_ty: walk.ref_env.var_declared_tys.get(&vname).cloned(),
                        scalar_ty: walk.ref_env.var_scalar_types.get(&vname).cloned(),
                        is_bool: walk.ref_env.var_is_bool.get(&vname).copied(),
                        fn_ty: walk.ref_env.var_fn_types.get(&vname).cloned(),
                        unbounded_int: walk.ref_env.unbounded_int_vars.contains(&vname),
                        unbounded_upper: walk.ref_env.unbounded_upper_vars.contains(&vname),
                    },
                );
            }
        }
        walk_stmt(sid, arena, dir, walk, obligations);
    }

    for (vname, saved) in shadowed {
        let inner_has_premises = walk
            .ref_env
            .premises
            .iter()
            .any(|p| p.vars.contains(&vname));
        if inner_has_premises {
            let inner_ssa = walk.fresh_ssa_var(&format!("inner_{vname}"));
            if let Some(ty) = walk.ref_env.var_scalar_types.get(&vname).cloned() {
                walk.ref_env.var_scalar_types.insert(inner_ssa.clone(), ty);
            }
            if let Some(&ib) = walk.ref_env.var_is_bool.get(&vname) {
                walk.ref_env.var_is_bool.insert(inner_ssa.clone(), ib);
            }
            if walk.ref_env.unbounded_int_vars.contains(&vname) {
                walk.ref_env.unbounded_int_vars.insert(inner_ssa.clone());
            }
            if walk.ref_env.unbounded_upper_vars.contains(&vname) {
                walk.ref_env.unbounded_upper_vars.insert(inner_ssa.clone());
            }
            rename_var_in_premises(&mut walk.ref_env.premises, &vname, &inner_ssa);
        }
        walk.var_types.remove(&vname);
        walk.param_regions.remove(&vname);
        walk.cursors.remove(&vname);
        walk.conversion_bounds.remove(&vname);
        walk.ref_env.var_declared_tys.remove(&vname);
        walk.ref_env.var_scalar_types.remove(&vname);
        walk.ref_env.var_is_bool.remove(&vname);
        walk.ref_env.var_fn_types.remove(&vname);
        walk.ref_env.unbounded_int_vars.remove(&vname);
        walk.ref_env.unbounded_upper_vars.remove(&vname);

        if saved.had_outer {
            if let Some(ty) = saved.var_type {
                walk.var_types.insert(vname.clone(), ty);
            }
            if let Some(r) = saved.param_region {
                walk.param_regions.insert(vname.clone(), r);
            }
            if let Some(c) = saved.cursor {
                walk.cursors.insert(vname.clone(), c);
            }
            if let Some(cb) = saved.conversion_bound {
                walk.conversion_bounds.insert(vname.clone(), cb);
            }
            if let Some(dt) = saved.declared_ty {
                walk.ref_env.var_declared_tys.insert(vname.clone(), dt);
            }
            if let Some(st) = saved.scalar_ty {
                walk.ref_env.var_scalar_types.insert(vname.clone(), st);
            }
            if let Some(ib) = saved.is_bool {
                walk.ref_env.var_is_bool.insert(vname.clone(), ib);
            }
            if let Some(ft) = saved.fn_ty {
                walk.ref_env.var_fn_types.insert(vname.clone(), ft);
            }
            if saved.unbounded_int {
                walk.ref_env.unbounded_int_vars.insert(vname.clone());
            }
            if saved.unbounded_upper {
                walk.ref_env.unbounded_upper_vars.insert(vname.clone());
            }
            if let Some(outer_ssa) = saved.outer_ssa {
                rename_var_in_premises(&mut walk.ref_env.premises, &outer_ssa, &vname);
                walk.ref_env.var_scalar_types.remove(&outer_ssa);
                walk.ref_env.var_is_bool.remove(&outer_ssa);
                walk.ref_env.unbounded_int_vars.remove(&outer_ssa);
                walk.ref_env.unbounded_upper_vars.remove(&outer_ssa);
            }
        }
    }
}

fn walk_ghost_block(
    body: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    walk.ghost_depth += 1;
    walk_scoped_stmts(body, arena, dir, walk, obligations);
    walk.ghost_depth -= 1;
}

fn resolve_field_call_subject(
    base: ExprId,
    method: &str,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
) -> Option<String> {
    let bu = refinement::unwrap_grouped(base, arena);
    if let Expr::Ident(bsym) = arena.expr(bu) {
        let bname = arena.text.resolve(*bsym);
        if bname == "self" {
            if let Some(ref target) = walk.implement_target_ty {
                return Some(format!("{target}.{method}"));
            }
        }
        if let Some(ty) = walk.var_types.get(bname) {
            return Some(format!("{ty}.{method}"));
        }
        if let Some(&r_idx) = walk.param_regions.get(bname) {
            return Some(format!("{}.{method}", dir.regions[r_idx].name));
        }
        if walk.module.implements.iter().any(|i| i.target_ty == bname) {
            return Some(format!("{bname}.{method}"));
        }
    }
    dir.expr_types.get(&bu).map(|ty| {
        format!(
            "{}.{method}",
            unwrap_alias_type_ref(ty, &dir.type_aliases).name
        )
    })
}

fn find_fn_decl_by_subject<'a>(module: &'a Module, subject: &str) -> Option<&'a FnDecl> {
    if let Some((target_ty, method_name)) = subject.rsplit_once('.') {
        for imp in &module.implements {
            if imp.target_ty == target_ty {
                if let Some(m) = imp.methods.iter().find(|m| m.name == method_name) {
                    return Some(m);
                }
            }
        }
        None
    } else {
        module
            .functions
            .iter()
            .chain(module.lattices.iter())
            .find(|f| f.name == subject)
    }
}

fn check_decreases_at_call(
    callee_subject: &str,
    args: &[ExprId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    if callee_subject == walk.subject {
        verify_recursive_decreases_call(callee_subject, args, arena, dir, walk, obligations);
        return;
    }
    if let Some(cg) = walk.call_graph {
        if let (Some(&caller_scc), Some(&callee_scc)) =
            (cg.scc_of.get(&walk.subject), cg.scc_of.get(callee_subject))
        {
            if caller_scc == callee_scc && cg.scc_sizes.get(&caller_scc).copied().unwrap_or(0) > 1 {
                verify_mutual_decreases_call(callee_subject, args, arena, dir, walk, obligations);
            }
        }
    }
}

fn verify_mutual_decreases_call(
    callee_subject: &str,
    args: &[ExprId],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let caller_decreases = walk.fn_decreases.clone();
    let callee_fn = find_fn_decl_by_subject(walk.module, callee_subject);
    let callee_decreases: Vec<(Vec<ExprId>, String)> = callee_fn
        .map(|f| {
            f.contracts
                .iter()
                .filter(|c| c.kind == ContractKind::Decreases)
                .map(|c| {
                    let mut comps = Vec::new();
                    if let Some(first) = c.expr {
                        comps.push(first);
                    }
                    comps.extend(c.extra_exprs.iter().copied());
                    (comps, c.expr_text.clone())
                })
                .collect()
        })
        .unwrap_or_default();

    let empty_ty = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    let empty_vars = BTreeSet::new();

    let Some(callee_fn) = callee_fn else {
        for (_, caller_text) in &caller_decreases {
            let _ = emit_contract_lia_vc(
                &walk.subject,
                "fn_decreases",
                &format!(
                    "mutually recursive call `{callee_subject}` satisfies `decreases({caller_text})`"
                ),
                &format!(
                    "Dekker VC: Mutual recursion termination `decreases({caller_text})` at `{callee_subject}` in `{}`",
                    walk.subject
                ),
                None,
                &empty_vars,
                &[],
                &empty_ty,
                &empty_bool,
                walk,
                format!(
                    "mutually recursive callee `{callee_subject}` could not be resolved for termination proof"
                ),
                obligations,
            );
        }
        walk.fn_decreases_checked_any = true;
        return;
    };

    if callee_decreases.is_empty() || callee_decreases.len() != caller_decreases.len() {
        for (_, caller_text) in &caller_decreases {
            let _ = emit_contract_lia_vc(
                &walk.subject,
                "fn_decreases",
                &format!(
                    "mutually recursive call `{callee_subject}` satisfies `decreases({caller_text})`"
                ),
                &format!(
                    "Dekker VC: Mutual recursion termination `decreases({caller_text})` at `{callee_subject}` in `{}`",
                    walk.subject
                ),
                None,
                &empty_vars,
                &[],
                &empty_ty,
                &empty_bool,
                walk,
                format!(
                    "mutually recursive callee `{callee_subject}` lacks a matching `decreases(...)` clause"
                ),
                obligations,
            );
        }
        walk.fn_decreases_checked_any = true;
        return;
    }

    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };
    let mut param_subst: BTreeMap<String, ContractSubst> = BTreeMap::new();
    let mut param_vars: BTreeSet<String> = BTreeSet::new();
    for p in walk.fn_params {
        if let Some(old_name) = walk.old_vars.get(&p.name) {
            param_vars.insert(old_name.clone());
            if walk.ref_env.var_is_bool.get(old_name) == Some(&true) {
                param_subst.insert(
                    p.name.clone(),
                    ContractSubst::Bool(refinement::smt_var_name(old_name)),
                );
            } else {
                param_subst.insert(
                    p.name.clone(),
                    ContractSubst::Int(refinement::smt_var_name(old_name)),
                );
            }
        }
    }

    let mut arg_subst: BTreeMap<String, ContractSubst> = BTreeMap::new();
    let mut arg_vars: BTreeSet<String> = BTreeSet::new();
    let mut extra_var_types: BTreeMap<String, String> = BTreeMap::new();
    let mut extra_var_is_bool: BTreeMap<String, bool> = BTreeMap::new();
    let empty = BTreeMap::new();
    for (idx, p) in callee_fn.params.iter().enumerate() {
        let p_base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if let Some(&arg_id) = args.get(idx) {
            if !p_base.optional && p_base.error_ty.is_none() {
                if p_base.name == "bool" {
                    if let Some(s) =
                        lower_contract_bool_expr(arg_id, &ctx, &empty, false, 0, &mut arg_vars)
                    {
                        arg_subst.insert(p.name.clone(), ContractSubst::Bool(s));
                    } else {
                        let fresh = format!("__mrec_arg_{idx}");
                        arg_vars.insert(fresh.clone());
                        extra_var_is_bool.insert(fresh.clone(), true);
                        arg_subst.insert(
                            p.name.clone(),
                            ContractSubst::Bool(refinement::smt_var_name(&fresh)),
                        );
                    }
                } else if integer_range(&p_base.name).is_some() {
                    if let Some(s) =
                        lower_contract_int_expr(arg_id, &ctx, &empty, false, 0, &mut arg_vars)
                    {
                        arg_subst.insert(p.name.clone(), ContractSubst::Int(s));
                    } else {
                        let fresh = format!("__mrec_arg_{idx}");
                        arg_vars.insert(fresh.clone());
                        extra_var_types.insert(fresh.clone(), p_base.name.clone());
                        extra_var_is_bool.insert(fresh.clone(), false);
                        arg_subst.insert(
                            p.name.clone(),
                            ContractSubst::Int(refinement::smt_var_name(&fresh)),
                        );
                    }
                }
            }
        }
    }

    for ((caller_comps, caller_text), (callee_comps, callee_text)) in
        caller_decreases.iter().zip(callee_decreases.iter())
    {
        let mut goal_vars = BTreeSet::new();
        let mut caller_ms = Vec::with_capacity(caller_comps.len());
        let mut callee_ms = Vec::with_capacity(callee_comps.len());
        let mut ok = !caller_comps.is_empty() && caller_comps.len() == callee_comps.len();
        if ok {
            for (&c_comp, &e_comp) in caller_comps.iter().zip(callee_comps.iter()) {
                let mut pv = param_vars.clone();
                let mut av = arg_vars.clone();
                match (
                    lower_contract_int_expr(c_comp, &ctx, &param_subst, false, 0, &mut pv),
                    lower_contract_int_expr(e_comp, &ctx, &arg_subst, false, 0, &mut av),
                ) {
                    (Some(cm), Some(em)) => {
                        goal_vars.extend(pv);
                        goal_vars.extend(av);
                        caller_ms.push(cm);
                        callee_ms.push(em);
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
        }
        let goal_smt = if ok {
            let nonneg = build_nonneg_smt(&callee_ms);
            let lt = build_lex_lt_smt(&callee_ms, &caller_ms);
            Some(format!("(and {nonneg} {lt})"))
        } else {
            None
        };
        let _ = emit_contract_lia_vc(
            &walk.subject,
            "fn_decreases",
            &format!(
                "mutually recursive call `{callee_subject}` satisfies `decreases({callee_text}) < decreases({caller_text})`"
            ),
            &format!(
                "Dekker VC: Mutual recursion termination `decreases({callee_text})` < `decreases({caller_text})` at `{callee_subject}` in `{}`",
                walk.subject
            ),
            goal_smt,
            &goal_vars,
            &[],
            &extra_var_types,
            &extra_var_is_bool,
            walk,
            format!(
                "mutually recursive call `{callee_subject}` does not strictly decrease non-negative measure `decreases({caller_text})`"
            ),
            obligations,
        );
    }
    walk.fn_decreases_checked_any = true;
}

fn collect_local_var_types(
    stmts: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    ptypes: &mut BTreeMap<String, String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = arena.text.resolve(*name).to_string();
                if let Some(ty) = ty {
                    let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
                    ptypes.entry(vname).or_insert(base.name);
                } else {
                    let iu = refinement::unwrap_grouped(*init, arena);
                    if let Expr::StructLit {
                        ty_name: Some(t), ..
                    } = arena.expr(iu)
                    {
                        ptypes
                            .entry(vname)
                            .or_insert_with(|| arena.text.resolve(*t).to_string());
                    } else if let Some(ety) = dir.expr_types.get(&iu) {
                        let base = unwrap_alias_type_ref(ety, &dir.type_aliases);
                        ptypes.entry(vname).or_insert(base.name);
                    }
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_local_var_types(then_body, arena, dir, ptypes);
                collect_local_var_types(else_body, arena, dir, ptypes);
            }
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body) => collect_local_var_types(body, arena, dir, ptypes),
            Stmt::For {
                init, step, body, ..
            } => {
                if let Some(i) = init {
                    collect_local_var_types(&[*i], arena, dir, ptypes);
                }
                if let Some(s) = step {
                    collect_local_var_types(&[*s], arena, dir, ptypes);
                }
                collect_local_var_types(body, arena, dir, ptypes);
            }
            Stmt::With {
                body, else_body, ..
            } => {
                collect_local_var_types(body, arena, dir, ptypes);
                collect_local_var_types(else_body, arena, dir, ptypes);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    collect_local_var_types(&arm.body, arena, dir, ptypes);
                }
            }
            _ => {}
        }
    }
}

fn build_module_call_graph(module: &Module, dir: &DirModule) -> ModuleCallGraph {
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in module.functions.iter().chain(module.lattices.iter()) {
        let mut ptypes = param_type_map(&f.params, dir);
        let mut edges = BTreeSet::new();
        if let FnBody::Block(stmts) = &f.body {
            collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
            collect_cg_calls_stmts(stmts, module, dir, None, &ptypes, &mut edges);
        }
        adj.insert(f.name.clone(), edges);
    }
    for imp in &module.implements {
        for m in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, m.name);
            let mut ptypes = param_type_map(&m.params, dir);
            let mut edges = BTreeSet::new();
            if let FnBody::Block(stmts) = &m.body {
                collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
                collect_cg_calls_stmts(
                    stmts,
                    module,
                    dir,
                    Some(imp.target_ty.as_str()),
                    &ptypes,
                    &mut edges,
                );
            }
            adj.insert(subject, edges);
        }
    }

    // Deterministic Tarjan SCC over `BTreeMap` keys.
    struct TarjanState<'a> {
        adj: &'a BTreeMap<String, BTreeSet<String>>,
        index: usize,
        indices: BTreeMap<String, usize>,
        lowlink: BTreeMap<String, usize>,
        stack: Vec<String>,
        on_stack: BTreeSet<String>,
        scc_of: BTreeMap<String, usize>,
        scc_sizes: BTreeMap<usize, usize>,
        next_scc: usize,
    }
    fn strongconnect(v: &str, st: &mut TarjanState<'_>) {
        let idx = st.index;
        st.index += 1;
        st.indices.insert(v.to_string(), idx);
        st.lowlink.insert(v.to_string(), idx);
        st.stack.push(v.to_string());
        st.on_stack.insert(v.to_string());

        let neighbors: Vec<String> = st
            .adj
            .get(v)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        for w in neighbors {
            if !st.adj.contains_key(&w) {
                continue;
            }
            if !st.indices.contains_key(&w) {
                strongconnect(&w, st);
                let lw = st.lowlink[&w];
                let lv = st.lowlink[v];
                if lw < lv {
                    st.lowlink.insert(v.to_string(), lw);
                }
            } else if st.on_stack.contains(&w) {
                let iw = st.indices[&w];
                let lv = st.lowlink[v];
                if iw < lv {
                    st.lowlink.insert(v.to_string(), iw);
                }
            }
        }

        if st.lowlink[v] == st.indices[v] {
            let scc_id = st.next_scc;
            st.next_scc += 1;
            let mut size = 0usize;
            while let Some(w) = st.stack.pop() {
                st.on_stack.remove(&w);
                st.scc_of.insert(w.clone(), scc_id);
                size += 1;
                if w == v {
                    break;
                }
            }
            st.scc_sizes.insert(scc_id, size);
        }
    }

    let nodes: Vec<String> = adj.keys().cloned().collect();
    let mut state = TarjanState {
        adj: &adj,
        index: 0,
        indices: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        scc_of: BTreeMap::new(),
        scc_sizes: BTreeMap::new(),
        next_scc: 0,
    };
    for node in &nodes {
        if !state.indices.contains_key(node) {
            strongconnect(node, &mut state);
        }
    }
    ModuleCallGraph {
        scc_of: state.scc_of,
        scc_sizes: state.scc_sizes,
    }
}

fn collect_cg_calls_stmts(
    stmts: &[StmtId],
    module: &Module,
    dir: &DirModule,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    out: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                collect_cg_calls_expr(*init, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::Assign { target, value, .. } => {
                collect_cg_calls_expr(*target, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_expr(*value, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_cg_calls_expr(*e, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_cg_calls_expr(*cond, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(then_body, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(else_body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::While { cond, body } => {
                collect_cg_calls_expr(*cond, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_cg_calls_stmts(&[*i], module, dir, cur_self_ty, ptypes, out);
                }
                if let Some(c) = cond {
                    collect_cg_calls_expr(*c, module, dir, cur_self_ty, ptypes, out);
                }
                if let Some(s) = step {
                    collect_cg_calls_stmts(&[*s], module, dir, cur_self_ty, ptypes, out);
                }
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_cg_calls_expr(*start, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_expr(*end, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                collect_cg_calls_expr(*region_expr, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_cg_calls_expr(*init, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
                collect_cg_calls_stmts(else_body, module, dir, cur_self_ty, ptypes, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_cg_calls_expr(*scrutinee, module, dir, cur_self_ty, ptypes, out);
                for arm in arms {
                    collect_cg_calls_stmts(&arm.body, module, dir, cur_self_ty, ptypes, out);
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_cg_calls_stmts(body, module, dir, cur_self_ty, ptypes, out);
            }
            _ => {}
        }
    }
}

fn collect_cg_calls_expr(
    expr_id: ExprId,
    module: &Module,
    dir: &DirModule,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    out: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = refinement::unwrap_grouped(*callee, arena);
            match arena.expr(cu) {
                Expr::Ident(sym) => {
                    out.insert(arena.text.resolve(*sym).to_string());
                }
                Expr::Field { base, field } => {
                    let mname = arena.text.resolve(*field);
                    let bu = refinement::unwrap_grouped(*base, arena);
                    if let Expr::Ident(bsym) = arena.expr(bu) {
                        let bname = arena.text.resolve(*bsym);
                        if bname == "self" {
                            if let Some(st) = cur_self_ty {
                                out.insert(format!("{st}.{mname}"));
                            }
                        } else if let Some(ty) = ptypes.get(bname) {
                            out.insert(format!("{ty}.{mname}"));
                        } else if module.implements.iter().any(|i| i.target_ty == bname) {
                            out.insert(format!("{bname}.{mname}"));
                        }
                    } else if let Some(ty) = dir.expr_types.get(&bu) {
                        let base_ty = unwrap_alias_type_ref(ty, &dir.type_aliases);
                        out.insert(format!("{}.{mname}", base_ty.name));
                    }
                }
                _ => {}
            }
            collect_cg_calls_expr(*callee, module, dir, cur_self_ty, ptypes, out);
            for &a in args {
                collect_cg_calls_expr(a, module, dir, cur_self_ty, ptypes, out);
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Unary { rhs: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => collect_cg_calls_expr(*base, module, dir, cur_self_ty, ptypes, out),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            collect_cg_calls_expr(*lhs, module, dir, cur_self_ty, ptypes, out);
            collect_cg_calls_expr(*rhs, module, dir, cur_self_ty, ptypes, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_cg_calls_expr(*base, module, dir, cur_self_ty, ptypes, out);
            collect_cg_calls_expr(*hi, module, dir, cur_self_ty, ptypes, out);
            collect_cg_calls_expr(*lo, module, dir, cur_self_ty, ptypes, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, e) in fields {
                collect_cg_calls_expr(e, module, dir, cur_self_ty, ptypes, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_cg_calls_expr(*scrutinee, module, dir, cur_self_ty, ptypes, out);
            for arm in arms {
                if let dekker_front::ast::SwitchPattern::Expr(p) = arm.pattern {
                    collect_cg_calls_expr(p, module, dir, cur_self_ty, ptypes, out);
                }
                collect_cg_calls_expr(arm.value, module, dir, cur_self_ty, ptypes, out);
            }
        }
        Expr::Query { source, stages } => {
            collect_cg_calls_expr(*source, module, dir, cur_self_ty, ptypes, out);
            for st in stages {
                if let Some(r) = st.rhs_region {
                    collect_cg_calls_expr(r, module, dir, cur_self_ty, ptypes, out);
                }
                collect_cg_calls_expr(st.lambda_body, module, dir, cur_self_ty, ptypes, out);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_cg_calls_expr(*e, module, dir, cur_self_ty, ptypes, out);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => {
                collect_cg_calls_expr(*e, module, dir, cur_self_ty, ptypes, out);
            }
            dekker_front::ast::LambdaBody::Block(stmts) => {
                collect_cg_calls_stmts(stmts, module, dir, cur_self_ty, ptypes, out);
            }
        },
        _ => {}
    }
}

fn assume_loop_invariants(
    invariants: &[&ContractClause],
    subst: &BTreeMap<String, ContractSubst>,
    guard_prefix: Option<&(String, BTreeSet<String>)>,
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
) {
    let lowered: Vec<(String, BTreeSet<String>)> = {
        let ctx = ContractLowerCtx {
            arena,
            module: walk.module,
            dir,
            var_scalar_types: &walk.ref_env.var_scalar_types,
            var_is_bool: &walk.ref_env.var_is_bool,
            old_vars: &walk.old_vars,
        };
        invariants
            .iter()
            .filter_map(|inv| {
                let mut vars = BTreeSet::new();
                let smt = inv
                    .expr
                    .and_then(|e| lower_contract_bool_expr(e, &ctx, subst, false, 0, &mut vars))?;
                Some((smt, vars))
            })
            .collect()
    };
    for (smt, mut vars) in lowered {
        let final_smt = if let Some((g_smt, g_vars)) = guard_prefix {
            vars.extend(g_vars.iter().cloned());
            format!("(=> {g_smt} {smt})")
        } else {
            smt
        };
        walk.ref_env.premises.push(refinement::RefinementPremise {
            smt: final_smt,
            vars,
        });
    }
}

type DecreasesSnapshot<'c> = (&'c ContractClause, Vec<ExprId>, Option<Vec<String>>);

fn snapshot_and_check_loop_decreases_nonneg<'c>(
    decreases: &[&'c ContractClause],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) -> Vec<DecreasesSnapshot<'c>> {
    let mut snapshots = Vec::with_capacity(decreases.len());
    let empty_ty = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    for &dec in decreases {
        let mut comps = Vec::new();
        if let Some(first) = dec.expr {
            comps.push(first);
        }
        comps.extend(dec.extra_exprs.iter().copied());
        let lowered: Option<(Vec<String>, BTreeSet<String>)> = {
            let ctx = ContractLowerCtx {
                arena,
                module: walk.module,
                dir,
                var_scalar_types: &walk.ref_env.var_scalar_types,
                var_is_bool: &walk.ref_env.var_is_bool,
                old_vars: &walk.old_vars,
            };
            let empty = BTreeMap::new();
            let mut vars = BTreeSet::new();
            let mut terms = Vec::with_capacity(comps.len());
            let mut ok = !comps.is_empty();
            for &comp in &comps {
                if let Some(m) = lower_contract_int_expr(comp, &ctx, &empty, false, 0, &mut vars) {
                    terms.push(m);
                } else {
                    ok = false;
                    break;
                }
            }
            ok.then_some((terms, vars))
        };
        match lowered {
            Some((terms, vars)) => {
                let nonneg_goal = build_nonneg_smt(&terms);
                let _ = emit_contract_lia_vc(
                    &walk.subject,
                    "loop_decreases_nonneg",
                    &format!(
                        "loop measure `decreases({})` is non-negative",
                        dec.expr_text
                    ),
                    &format!(
                        "Dekker VC: Loop termination non-negativity `decreases({})` in `{}`",
                        dec.expr_text, walk.subject
                    ),
                    Some(nonneg_goal),
                    &vars,
                    &[],
                    &empty_ty,
                    &empty_bool,
                    walk,
                    format!(
                        "loop measure `decreases({})` may be negative in `{}`",
                        dec.expr_text, walk.subject
                    ),
                    obligations,
                );
                let mut prev_names = Vec::with_capacity(terms.len());
                for m_smt in terms {
                    let prev_name = walk.fresh_ssa_var("dec");
                    walk.ref_env.var_is_bool.insert(prev_name.clone(), false);
                    let mut pvars = vars.clone();
                    pvars.insert(prev_name.clone());
                    walk.ref_env.premises.push(refinement::RefinementPremise {
                        smt: format!("(= {} {m_smt})", refinement::smt_var_name(&prev_name)),
                        vars: pvars,
                    });
                    prev_names.push(prev_name);
                }
                snapshots.push((dec, comps, Some(prev_names)));
            }
            None => {
                let empty_vars = BTreeSet::new();
                let _ = emit_contract_lia_vc(
                    &walk.subject,
                    "loop_decreases_nonneg",
                    &format!(
                        "loop measure `decreases({})` is non-negative",
                        dec.expr_text
                    ),
                    &format!(
                        "Dekker VC: Loop termination non-negativity `decreases({})` in `{}`",
                        dec.expr_text, walk.subject
                    ),
                    None,
                    &empty_vars,
                    &[],
                    &empty_ty,
                    &empty_bool,
                    walk,
                    format!(
                        "loop measure `decreases({})` could not be lowered to QF_LIA in `{}`",
                        dec.expr_text, walk.subject
                    ),
                    obligations,
                );
                snapshots.push((dec, comps, None));
            }
        }
    }
    snapshots
}

fn check_loop_decreases_step(
    snapshots: &[DecreasesSnapshot<'_>],
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let ctx = ContractLowerCtx {
        arena,
        module: walk.module,
        dir,
        var_scalar_types: &walk.ref_env.var_scalar_types,
        var_is_bool: &walk.ref_env.var_is_bool,
        old_vars: &walk.old_vars,
    };
    let empty = BTreeMap::new();
    let empty_ty = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    for (dec, comps, prev_names_opt) in snapshots {
        let mut goal_vars = BTreeSet::new();
        let goal_smt = prev_names_opt.as_ref().and_then(|prev_names| {
            let mut after_ms = Vec::with_capacity(comps.len());
            for &comp in comps {
                let m = lower_contract_int_expr(comp, &ctx, &empty, false, 0, &mut goal_vars)?;
                after_ms.push(m);
            }
            let before_ms: Vec<String> = prev_names
                .iter()
                .map(|pn| {
                    goal_vars.insert(pn.clone());
                    refinement::smt_var_name(pn)
                })
                .collect();
            Some(build_lex_lt_smt(&after_ms, &before_ms))
        });
        let _ = emit_contract_lia_vc(
            &walk.subject,
            "loop_decreases_step",
            &format!(
                "loop measure `decreases({})` strictly decreases",
                dec.expr_text
            ),
            &format!(
                "Dekker VC: Loop termination decrease `decreases({})` in `{}`",
                dec.expr_text, walk.subject
            ),
            goal_smt,
            &goal_vars,
            &[],
            &empty_ty,
            &empty_bool,
            walk,
            format!(
                "loop measure `decreases({})` does not strictly decrease in `{}`",
                dec.expr_text, walk.subject
            ),
            obligations,
        );
    }
}

fn walk_verified_while(
    cond: ExprId,
    body: &[StmtId],
    loop_contracts: &[ContractClause],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let invariants: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Invariant)
        .collect();
    let decreases: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Decreases)
        .collect();

    // 1. Entry obligation: prove every `invariant(I)` holds BEFORE the loop.
    let _ = check_loop_invariants(
        &invariants,
        "loop_invariant_entry",
        "holds on entry",
        arena,
        dir,
        walk,
        obligations,
    );

    // 2. Collect loop-modified locations and havoc only those locations.
    let pre_loop = walk.snapshot();
    let mut written = BTreeSet::new();
    collect_written_expr_locations(cond, arena, dir, walk, &mut written);
    collect_written_locations(body, arena, dir, walk, &mut written);

    walk.nest_depth = pre_loop.nest_depth + 1;
    walk.verified_loop_depth += 1;
    walk.guards.clear();
    walk.conversion_bounds.clear();
    invalidate_locations(walk, &written);
    walk_expr(cond, arena, dir, walk, obligations);

    // 3. Establish inductive hypothesis: assume `I && cond`, check `decreases >= 0`.
    let empty_subst = BTreeMap::new();
    assume_loop_invariants(&invariants, &empty_subst, None, arena, dir, walk);
    if walk.parallel_depth == 0 {
        assume_contract_cond_expr(cond, true, arena, dir, walk);
    }
    let dec_snaps =
        snapshot_and_check_loop_decreases_nonneg(&decreases, arena, dir, walk, obligations);

    // 4. Symbolically step loop body and prove `I'` and `M' < M` (including at `break`/`continue`).
    let ctx_dec_snaps: Vec<(ContractClause, Vec<ExprId>, Option<Vec<String>>)> = dec_snaps
        .iter()
        .map(|(c, comps, prev)| ((*c).clone(), comps.clone(), prev.clone()))
        .collect();
    walk.active_loops.push(Some(ActiveLoopCtx {
        invariants: invariants.iter().map(|c| (*c).clone()).collect(),
        dec_snaps: ctx_dec_snaps,
        for_step: None,
        for_range_var: None,
        break_inv_failed: false,
    }));
    walk_stmts(body, arena, dir, walk, obligations);
    let popped_ctx = walk.active_loops.pop().flatten();
    let break_inv_failed = popped_ctx.is_some_and(|c| c.break_inv_failed);
    if !body_always_exits(body, arena) {
        let _ = check_loop_invariants(
            &invariants,
            "loop_invariant_step",
            "is preserved by loop body",
            arena,
            dir,
            walk,
            obligations,
        );
        check_loop_decreases_step(&dec_snaps, arena, dir, walk, obligations);
    }

    for col in walk.col_deltas.keys() {
        if !pre_loop.col_deltas.contains_key(col)
            || pre_loop.col_deltas.get(col) != walk.col_deltas.get(col)
        {
            walk.conservation_tainted.insert(col.clone());
        }
    }
    let tainted = walk.conservation_tainted.clone();
    walk.verified_loop_depth -= 1;

    // 5. Post-loop state: havoc modified vars, assume `I` (if all breaks preserved it) and (if no `break`) `!cond`.
    walk.restore(pre_loop);
    walk.conservation_tainted.extend(tainted);
    invalidate_locations(walk, &written);
    walk.conversion_bounds.clear();
    if !break_inv_failed {
        assume_loop_invariants(&invariants, &empty_subst, None, arena, dir, walk);
    }
    if walk.parallel_depth == 0 && !stmts_contain_break(body, arena) {
        assume_contract_cond_expr(cond, false, arena, dir, walk);
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_verified_for(
    init: Option<StmtId>,
    cond: Option<ExprId>,
    step: Option<StmtId>,
    body: &[StmtId],
    loop_contracts: &[ContractClause],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let invariants: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Invariant)
        .collect();
    let decreases: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Decreases)
        .collect();

    let init_decl_name = init.and_then(|id| match arena.stmt(id) {
        Stmt::VarDecl { name, .. } => Some(arena.text.resolve(*name).to_string()),
        _ => None,
    });

    let pre_for = walk.snapshot();
    if let Some(init_id) = init {
        walk_stmt(init_id, arena, dir, walk, obligations);
    }

    // 1. Entry obligation after `init`.
    let _ = check_loop_invariants(
        &invariants,
        "loop_invariant_entry",
        "holds on entry",
        arena,
        dir,
        walk,
        obligations,
    );

    let mut body_written = BTreeSet::new();
    if let Some(c) = cond {
        collect_written_expr_locations(c, arena, dir, walk, &mut body_written);
    }
    collect_written_locations(body, arena, dir, walk, &mut body_written);
    if let Some(s) = step {
        collect_written_locations(&[s], arena, dir, walk, &mut body_written);
    }

    let post_init_snap = walk.snapshot();
    walk.nest_depth = pre_for.nest_depth + 1;
    walk.verified_loop_depth += 1;
    walk.guards.clear();
    walk.conversion_bounds.clear();
    invalidate_locations(walk, &body_written);
    if let Some(c) = cond {
        walk_expr(c, arena, dir, walk, obligations);
    }

    let empty_subst = BTreeMap::new();
    assume_loop_invariants(&invariants, &empty_subst, None, arena, dir, walk);
    if walk.parallel_depth == 0 {
        if let Some(c) = cond {
            assume_contract_cond_expr(c, true, arena, dir, walk);
        }
    }
    let dec_snaps =
        snapshot_and_check_loop_decreases_nonneg(&decreases, arena, dir, walk, obligations);

    let ctx_dec_snaps: Vec<(ContractClause, Vec<ExprId>, Option<Vec<String>>)> = dec_snaps
        .iter()
        .map(|(c, comps, prev)| ((*c).clone(), comps.clone(), prev.clone()))
        .collect();
    walk.active_loops.push(Some(ActiveLoopCtx {
        invariants: invariants.iter().map(|c| (*c).clone()).collect(),
        dec_snaps: ctx_dec_snaps,
        for_step: step,
        for_range_var: None,
        break_inv_failed: false,
    }));
    walk_stmts(body, arena, dir, walk, obligations);
    let popped_ctx = walk.active_loops.pop().flatten();
    let break_inv_failed = popped_ctx.is_some_and(|c| c.break_inv_failed);
    if !body_always_exits(body, arena) {
        if let Some(step_id) = step {
            walk_stmt(step_id, arena, dir, walk, obligations);
        }
        let _ = check_loop_invariants(
            &invariants,
            "loop_invariant_step",
            "is preserved by loop body",
            arena,
            dir,
            walk,
            obligations,
        );
        check_loop_decreases_step(&dec_snaps, arena, dir, walk, obligations);
    }

    for col in walk.col_deltas.keys() {
        if !post_init_snap.col_deltas.contains_key(col)
            || post_init_snap.col_deltas.get(col) != walk.col_deltas.get(col)
        {
            walk.conservation_tainted.insert(col.clone());
        }
    }
    let mut all_written = body_written;
    if init_decl_name.is_none() {
        if let Some(i) = init {
            collect_written_locations(&[i], arena, dir, walk, &mut all_written);
        }
    }
    if let Some(ref decl_name) = init_decl_name {
        all_written.remove(decl_name);
    }
    let tainted = walk.conservation_tainted.clone();
    walk.verified_loop_depth -= 1;

    walk.restore(pre_for);
    walk.conservation_tainted.extend(tainted);
    invalidate_locations(walk, &all_written);
    walk.conversion_bounds.clear();
    // Assume outer-scope-only invariants and `!cond` after the loop (never referencing a shadowed `init` decl).
    if !break_inv_failed {
        let outer_invariants: Vec<&ContractClause> = invariants
            .iter()
            .copied()
            .filter(|inv| {
                init_decl_name
                    .as_deref()
                    .is_none_or(|d| !inv.expr.is_some_and(|e| expr_mentions_ident(e, d, arena)))
            })
            .collect();
        assume_loop_invariants(&outer_invariants, &empty_subst, None, arena, dir, walk);
    }
    if walk.parallel_depth == 0 && !stmts_contain_break(body, arena) {
        if let Some(c) = cond {
            if init_decl_name
                .as_deref()
                .is_none_or(|d| !expr_mentions_ident(c, d, arena))
            {
                assume_contract_cond_expr(c, false, arena, dir, walk);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_verified_for_range(
    var: dekker_front::ast::SymId,
    start: ExprId,
    end: ExprId,
    body: &[StmtId],
    loop_contracts: &[ContractClause],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let invariants: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Invariant)
        .collect();
    let decreases: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Decreases)
        .collect();

    walk_expr(start, arena, dir, walk, obligations);
    walk_expr(end, arena, dir, walk, obligations);
    let var_name = arena.text.resolve(var).to_string();
    let elem_ty = infer_expr_type_name(start, arena, dir, walk)
        .or_else(|| infer_expr_type_name(end, arena, dir, walk))
        .unwrap_or_else(|| "u64".to_string());
    let start_range = conversion_source_range(start, arena, dir, walk);
    let end_range = conversion_source_range(end, arena, dir, walk);
    let end_key = expr_key(end, arena);

    let snap = walk.snapshot();
    let mut written = BTreeSet::new();
    collect_written_locations(body, arena, dir, walk, &mut written);

    // Lower `start` and `end` in pre-loop environment.
    let (start_lowered, end_lowered) = {
        let ctx = ContractLowerCtx {
            arena,
            module: walk.module,
            dir,
            var_scalar_types: &walk.ref_env.var_scalar_types,
            var_is_bool: &walk.ref_env.var_is_bool,
            old_vars: &walk.old_vars,
        };
        let empty = BTreeMap::new();
        let mut vs = BTreeSet::new();
        let s =
            lower_contract_int_expr(start, &ctx, &empty, false, 0, &mut vs).map(|smt| (smt, vs));
        let mut ve = BTreeSet::new();
        let e = lower_contract_int_expr(end, &ctx, &empty, false, 0, &mut ve).map(|smt| (smt, ve));
        (s, e)
    };

    // 1. Entry obligation: `var == start` (and `start <= end` when entering non-empty range).
    if !invariants.is_empty() {
        let entry_snap = walk.snapshot();
        walk.var_types.insert(var_name.clone(), elem_ty.clone());
        walk.ref_env.invalidate_var(&var_name);
        walk.ref_env.record_inferred_type(&var_name, &elem_ty);
        if let Some((ref s_smt, ref s_vars)) = start_lowered {
            let mut pvars = s_vars.clone();
            pvars.insert(var_name.clone());
            walk.ref_env.premises.push(refinement::RefinementPremise {
                smt: format!("(= {} {s_smt})", refinement::smt_var_name(&var_name)),
                vars: pvars,
            });
            if let Some((ref e_smt, ref e_vars)) = end_lowered {
                let mut rvars = s_vars.clone();
                rvars.extend(e_vars.iter().cloned());
                walk.ref_env.premises.push(refinement::RefinementPremise {
                    smt: format!("(<= {s_smt} {e_smt})"),
                    vars: rvars,
                });
            }
        }
        let _ = check_loop_invariants(
            &invariants,
            "loop_invariant_entry",
            "holds on entry",
            arena,
            dir,
            walk,
            obligations,
        );
        walk.restore(entry_snap);
    }

    // 2. Inductive step: havoc `written`, bind `start <= var && var < end`, assume `I`.
    walk.nest_depth = snap.nest_depth + 1;
    walk.verified_loop_depth += 1;
    walk.guards.clear();
    walk.conversion_bounds.clear();
    invalidate_locations(walk, &written);
    walk.var_types.insert(var_name.clone(), elem_ty.clone());
    walk.ref_env.invalidate_var(&var_name);
    walk.ref_env.record_inferred_type(&var_name, &elem_ty);

    if !written.contains(&var_name) {
        if let Some((ref s_smt, ref s_vars)) = start_lowered {
            if s_vars.iter().all(|v| !written.contains(v)) {
                let mut pvars = s_vars.clone();
                pvars.insert(var_name.clone());
                walk.ref_env.premises.push(refinement::RefinementPremise {
                    smt: format!("(>= {} {s_smt})", refinement::smt_var_name(&var_name)),
                    vars: pvars,
                });
            }
        }
        if let Some((ref e_smt, ref e_vars)) = end_lowered {
            if !written.contains(&end_key) && e_vars.iter().all(|v| !written.contains(v)) {
                let mut pvars = e_vars.clone();
                pvars.insert(var_name.clone());
                walk.ref_env.premises.push(refinement::RefinementPremise {
                    smt: format!("(< {} {e_smt})", refinement::smt_var_name(&var_name)),
                    vars: pvars,
                });
            }
        }
    }
    if !written.contains(&end_key) {
        walk.guards
            .insert(GuardFact::Ge(end_key.clone(), var_name.clone()));
    }
    if let (Some((s_lo, _)), Some((_, e_hi))) = (start_range, end_range) {
        if !written.contains(&var_name) && !written.contains(&end_key) && s_lo < e_hi {
            walk.conversion_bounds
                .insert(var_name.clone(), (s_lo, e_hi - 1));
        }
    }

    let empty_subst = BTreeMap::new();
    assume_loop_invariants(&invariants, &empty_subst, None, arena, dir, walk);
    let dec_snaps =
        snapshot_and_check_loop_decreases_nonneg(&decreases, arena, dir, walk, obligations);

    // 3. Walk body, then apply implicit range increment `var' == var + 1`.
    let ctx_dec_snaps: Vec<(ContractClause, Vec<ExprId>, Option<Vec<String>>)> = dec_snaps
        .iter()
        .map(|(c, comps, prev)| ((*c).clone(), comps.clone(), prev.clone()))
        .collect();
    walk.active_loops.push(Some(ActiveLoopCtx {
        invariants: invariants.iter().map(|c| (*c).clone()).collect(),
        dec_snaps: ctx_dec_snaps,
        for_step: None,
        for_range_var: Some((
            var_name.clone(),
            elem_ty.clone(),
            written.contains(&var_name),
        )),
        break_inv_failed: false,
    }));
    walk_stmts(body, arena, dir, walk, obligations);
    let popped_ctx = walk.active_loops.pop().flatten();
    let break_inv_failed = popped_ctx.is_some_and(|c| c.break_inv_failed);
    if !body_always_exits(body, arena) {
        if !written.contains(&var_name) {
            apply_for_range_increment(&var_name, &elem_ty, walk);
        }

        let _ = check_loop_invariants(
            &invariants,
            "loop_invariant_step",
            "is preserved by loop body",
            arena,
            dir,
            walk,
            obligations,
        );
        check_loop_decreases_step(&dec_snaps, arena, dir, walk, obligations);
    }

    let tainted = walk.conservation_tainted.clone();
    walk.verified_loop_depth -= 1;

    // 4. Post-loop state: havoc `written` (excluding loop-local `var_name`), assume `(start <= end) => I[var := end]` if no break.
    let mut outer_written = written;
    outer_written.remove(&var_name);
    walk.restore(snap);
    walk.conservation_tainted.extend(tainted);
    invalidate_locations(walk, &outer_written);
    walk.conversion_bounds.clear();
    if !stmts_contain_break(body, arena) {
        if let (Some((s_smt, s_vars)), Some((e_smt, e_vars))) = (start_lowered, end_lowered) {
            if !outer_written.contains(&end_key)
                && s_vars.iter().all(|v| !outer_written.contains(v))
                && e_vars.iter().all(|v| !outer_written.contains(v))
            {
                let mut exit_subst = BTreeMap::new();
                exit_subst.insert(var_name, ContractSubst::Int(e_smt.clone()));
                let mut g_vars = s_vars;
                g_vars.extend(e_vars);
                let guard = (format!("(<= {s_smt} {e_smt})"), g_vars);
                assume_loop_invariants(&invariants, &exit_subst, Some(&guard), arena, dir, walk);
            }
        }
    } else if !break_inv_failed {
        let outer_invariants: Vec<&ContractClause> = invariants
            .iter()
            .copied()
            .filter(|inv| {
                !inv.expr
                    .is_some_and(|e| expr_mentions_ident(e, &var_name, arena))
            })
            .collect();
        assume_loop_invariants(&outer_invariants, &empty_subst, None, arena, dir, walk);
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_verified_foreach(
    parallel: bool,
    var: dekker_front::ast::SymId,
    region_expr: ExprId,
    body: &[StmtId],
    loop_contracts: &[ContractClause],
    arena: &AstArena,
    dir: &DirModule,
    walk: &mut FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let invariants: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Invariant)
        .collect();
    let decreases: Vec<&ContractClause> = loop_contracts
        .iter()
        .filter(|c| c.kind == ContractKind::Decreases)
        .collect();

    walk_expr(region_expr, arena, dir, walk, obligations);
    let _ = check_loop_invariants(
        &invariants,
        "loop_invariant_entry",
        "holds on entry",
        arena,
        dir,
        walk,
        obligations,
    );

    let snap = walk.snapshot();
    let var_name = arena.text.resolve(var).to_string();
    forget_binding(var, arena, walk);
    walk.cursors.remove(&var_name);
    bind_foreach_cursor(var, region_expr, arena, walk);
    walk.nest_depth = snap.nest_depth + 1;
    walk.verified_loop_depth += 1;
    if parallel {
        walk.parallel_depth += 1;
    }

    let mut written = BTreeSet::new();
    collect_written_locations(body, arena, dir, walk, &mut written);
    walk.guards.clear();
    walk.conversion_bounds.clear();
    invalidate_locations(walk, &written);

    let empty_subst = BTreeMap::new();
    assume_loop_invariants(&invariants, &empty_subst, None, arena, dir, walk);
    let dec_snaps =
        snapshot_and_check_loop_decreases_nonneg(&decreases, arena, dir, walk, obligations);

    let ctx_dec_snaps: Vec<(ContractClause, Vec<ExprId>, Option<Vec<String>>)> = dec_snaps
        .iter()
        .map(|(c, comps, prev)| ((*c).clone(), comps.clone(), prev.clone()))
        .collect();
    walk.active_loops.push(Some(ActiveLoopCtx {
        invariants: invariants.iter().map(|c| (*c).clone()).collect(),
        dec_snaps: ctx_dec_snaps,
        for_step: None,
        for_range_var: None,
        break_inv_failed: false,
    }));
    walk_stmts(body, arena, dir, walk, obligations);
    let popped_ctx = walk.active_loops.pop().flatten();
    let break_inv_failed = popped_ctx.is_some_and(|c| c.break_inv_failed);
    if !body_always_exits(body, arena) {
        let _ = check_loop_invariants(
            &invariants,
            "loop_invariant_step",
            "is preserved by loop body",
            arena,
            dir,
            walk,
            obligations,
        );
        check_loop_decreases_step(&dec_snaps, arena, dir, walk, obligations);
    }

    let tainted = walk.conservation_tainted.clone();
    walk.verified_loop_depth -= 1;
    walk.restore(snap);
    walk.conservation_tainted.extend(tainted);
    written.remove(&var_name);
    invalidate_locations(walk, &written);
    walk.conversion_bounds.clear();
    if !break_inv_failed {
        let outer_invariants: Vec<&ContractClause> = invariants
            .iter()
            .copied()
            .filter(|inv| {
                !inv.expr
                    .is_some_and(|e| expr_mentions_ident(e, &var_name, arena))
            })
            .collect();
        assume_loop_invariants(&outer_invariants, &empty_subst, None, arena, dir, walk);
    }
}

fn requires_typed_proved_at_call_sites(
    subject: &str,
    params: &[ParamDecl],
    req_expr: ExprId,
    module: &Module,
    dir: &DirModule,
) -> bool {
    let mut saw_call = false;
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        let FnBody::Block(stmts) = &func.body else {
            continue;
        };
        let mut ptypes = param_type_map(&func.params, dir);
        collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
        if !stmts_discharge_typed_requires(
            stmts,
            module,
            dir,
            subject,
            None,
            &ptypes,
            params,
            req_expr,
            &mut saw_call,
        ) {
            return false;
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let FnBody::Block(stmts) = &method.body else {
                continue;
            };
            let mut ptypes = param_type_map(&method.params, dir);
            collect_local_var_types(stmts, &module.arena, dir, &mut ptypes);
            if !stmts_discharge_typed_requires(
                stmts,
                module,
                dir,
                subject,
                Some(imp.target_ty.as_str()),
                &ptypes,
                params,
                req_expr,
                &mut saw_call,
            ) {
                return false;
            }
        }
    }
    for pipe in &module.pipelines {
        let mut ptypes = param_type_map(&pipe.params, dir);
        collect_local_var_types(&pipe.steps, &module.arena, dir, &mut ptypes);
        if !stmts_discharge_typed_requires(
            &pipe.steps,
            module,
            dir,
            subject,
            None,
            &ptypes,
            params,
            req_expr,
            &mut saw_call,
        ) {
            return false;
        }
    }
    saw_call
}

#[allow(clippy::too_many_arguments)]
fn stmts_discharge_typed_requires(
    stmts: &[StmtId],
    module: &Module,
    dir: &DirModule,
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    params: &[ParamDecl],
    req_expr: ExprId,
    saw_call: &mut bool,
) -> bool {
    for &sid in stmts {
        if module.arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match module.arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { init, .. } => {
                if !expr_discharges_typed_requires(
                    *init,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Assign { target, value, .. } => {
                if !expr_discharges_typed_requires(
                    *target,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !expr_discharges_typed_requires(
                    *value,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                if !expr_discharges_typed_requires(
                    *e,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if !expr_discharges_typed_requires(
                    *cond,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    then_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    else_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::While { cond, body } => {
                if !expr_discharges_typed_requires(
                    *cond,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    if !stmts_discharge_typed_requires(
                        &[*i],
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if let Some(c) = cond {
                    if !expr_discharges_typed_requires(
                        *c,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if let Some(s) = step {
                    if !stmts_discharge_typed_requires(
                        &[*s],
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    ) {
                        return false;
                    }
                }
                if !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                if !expr_discharges_typed_requires(
                    *start,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !expr_discharges_typed_requires(
                    *end,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                if !expr_discharges_typed_requires(
                    *region_expr,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                if !expr_discharges_typed_requires(
                    *init,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) || !stmts_discharge_typed_requires(
                    else_body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if !expr_discharges_typed_requires(
                    *scrutinee,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) {
                    return false;
                }
                for arm in arms {
                    if !stmts_discharge_typed_requires(
                        &arm.body,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    ) {
                        return false;
                    }
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body)
                if !stmts_discharge_typed_requires(
                    body,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                ) =>
            {
                return false;
            }
            _ => {}
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn expr_discharges_typed_requires(
    expr_id: ExprId,
    module: &Module,
    dir: &DirModule,
    subject: &str,
    cur_self_ty: Option<&str>,
    ptypes: &BTreeMap<String, String>,
    params: &[ParamDecl],
    req_expr: ExprId,
    saw_call: &mut bool,
) -> bool {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee: c, args } => {
            if call_matches_subject(*c, subject, cur_self_ty, ptypes, arena, dir) {
                *saw_call = true;
                if !call_args_discharge_typed_requires(args, params, req_expr, module, dir) {
                    return false;
                }
            }
            expr_discharges_typed_requires(
                *c,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && args.iter().all(|&a| {
                expr_discharges_typed_requires(
                    a,
                    module,
                    dir,
                    subject,
                    cur_self_ty,
                    ptypes,
                    params,
                    req_expr,
                    saw_call,
                )
            })
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Unary { rhs: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => expr_discharges_typed_requires(
            *base,
            module,
            dir,
            subject,
            cur_self_ty,
            ptypes,
            params,
            req_expr,
            saw_call,
        ),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            expr_discharges_typed_requires(
                *lhs,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && expr_discharges_typed_requires(
                *rhs,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            )
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_discharges_typed_requires(
                *base,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && expr_discharges_typed_requires(
                *hi,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && expr_discharges_typed_requires(
                *lo,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            )
        }
        Expr::StructLit { fields, .. } => fields.iter().all(|(_, e)| {
            expr_discharges_typed_requires(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            )
        }),
        Expr::Switch { scrutinee, arms } => {
            expr_discharges_typed_requires(
                *scrutinee,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && arms.iter().all(|arm| {
                let pat_ok = match arm.pattern {
                    dekker_front::ast::SwitchPattern::Expr(p) => expr_discharges_typed_requires(
                        p,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    ),
                    _ => true,
                };
                pat_ok
                    && expr_discharges_typed_requires(
                        arm.value,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    )
            })
        }
        Expr::Query { source, stages } => {
            expr_discharges_typed_requires(
                *source,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ) && stages.iter().all(|st| {
                let rhs_ok = st.rhs_region.is_none_or(|r| {
                    expr_discharges_typed_requires(
                        r,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    )
                });
                rhs_ok
                    && expr_discharges_typed_requires(
                        st.lambda_body,
                        module,
                        dir,
                        subject,
                        cur_self_ty,
                        ptypes,
                        params,
                        req_expr,
                        saw_call,
                    )
            })
        }
        Expr::InterpStr(parts) => parts.iter().all(|part| match part {
            dekker_front::ast::InterpPart::Expr(e) => expr_discharges_typed_requires(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ),
            dekker_front::ast::InterpPart::Literal(_) => true,
        }),
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => expr_discharges_typed_requires(
                *e,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ),
            dekker_front::ast::LambdaBody::Block(stmts) => stmts_discharge_typed_requires(
                stmts,
                module,
                dir,
                subject,
                cur_self_ty,
                ptypes,
                params,
                req_expr,
                saw_call,
            ),
        },
        _ => true,
    }
}

fn call_args_discharge_typed_requires(
    args: &[ExprId],
    params: &[ParamDecl],
    req_expr: ExprId,
    module: &Module,
    dir: &DirModule,
) -> bool {
    let empty_types = BTreeMap::new();
    let empty_bools = BTreeMap::new();
    let empty_old = BTreeMap::new();
    let ctx = ContractLowerCtx {
        arena: &module.arena,
        module,
        dir,
        var_scalar_types: &empty_types,
        var_is_bool: &empty_bools,
        old_vars: &empty_old,
    };
    let mut subst = BTreeMap::new();
    for (idx, p) in params.iter().enumerate() {
        let Some(&arg_id) = args.get(idx) else {
            return false;
        };
        let p_base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if p_base.name == "bool" {
            let mut vars = BTreeSet::new();
            let empty = BTreeMap::new();
            if let Some(s) = lower_contract_bool_expr(arg_id, &ctx, &empty, false, 0, &mut vars) {
                if vars.is_empty() {
                    subst.insert(p.name.clone(), ContractSubst::Bool(s));
                }
            }
        } else if integer_range(&p_base.name).is_some() {
            if let Some(n) = contract_const_int(arg_id, &ctx) {
                subst.insert(p.name.clone(), ContractSubst::Int(smt_integer(n)));
            }
        }
    }
    let mut vars = BTreeSet::new();
    let Some(goal) = lower_contract_bool_expr(req_expr, &ctx, &subst, false, 0, &mut vars) else {
        return false;
    };
    if !vars.is_empty() {
        return false;
    }
    let smt2 = format!("(set-logic QF_LIA)\n(assert (not {goal}))\n(check-sat)\n");
    matches!(
        interpret_smt2_limited(&smt2, dir.policy.max_solver_ms),
        (SmtAnswer::Unsat, _, _)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    #[test]
    fn formats_runnable_dekker_counterexample_and_preserves_witness() {
        let values = BTreeMap::from([
            ("lhs".to_string(), "#b1010".to_string()),
            ("rhs".to_string(), "#x2a".to_string()),
        ]);

        let smt2 = r#"
; Dekker VC: Unsigned 8-bit subtraction underflow check in `Transfer` (`src.Balance -= amt`)
(set-logic QF_BV)
(declare-const lhs (_ BitVec 8))
(declare-const rhs (_ BitVec 8))
(assert (bvult lhs rhs))
(check-sat)
"#;
        let formatted = format_counterexample_with_smt2(
            "unsigned subtraction may underflow".to_string(),
            &values,
            smt2,
        );

        assert!(formatted.contains("unsigned subtraction may underflow"));
        assert!(formatted.contains("witness: lhs = #b1010, rhs = #x2a"));
        assert!(formatted.contains("runnable Dekker snippet:"));
        assert!(formatted.contains("```dekker"));
        assert!(formatted.contains("namespace Counterexample;"));
        assert!(formatted.contains("i32 Main()"));
        assert!(formatted.contains("u8 lhs = 10;"));
        assert!(formatted.contains("u8 rhs = 42;"));
        assert!(formatted.contains("lhs -= rhs;"));
        assert!(formatted.contains("return 0;"));

        let source = formatted
            .split_once("```dekker\n")
            .and_then(|(_, rest)| rest.split_once("\n```").map(|(source, _)| source))
            .expect("counterexample should contain a fenced Dekker snippet");
        let mut diags = DiagnosticBag::new();
        let module = parse_module(source, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("counterexample.dk")
        );
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("counterexample.dk")
        );
        assert!(dir.functions.iter().any(|function| function.name == "Main"));
    }

    #[test]
    fn formats_actual_unsigned_addition_operation_in_main() {
        let values = BTreeMap::from([
            ("lhs".to_string(), "#xffffffffffffffff".to_string()),
            ("rhs".to_string(), "#x1".to_string()),
        ]);
        let smt2 = r#"
; Dekker VC: Unsigned 64-bit addition overflow check in `Transfer` (`dst.Balance += amt`)
(set-logic QF_BV)
(declare-const lhs (_ BitVec 64))
(declare-const rhs (_ BitVec 64))
(assert (bvugt (bvadd lhs rhs) lhs))
(check-sat)
"#;

        let formatted = format_counterexample_with_smt2(
            "unsigned addition may overflow".to_string(),
            &values,
            smt2,
        );

        assert!(formatted.contains("u64 lhs = 18446744073709551615;"));
        assert!(formatted.contains("u64 rhs = 1;"));
        assert!(formatted.contains("lhs += rhs;"));

        let source = formatted
            .split_once("```dekker\n")
            .and_then(|(_, rest)| rest.split_once("\n```").map(|(source, _)| source))
            .expect("counterexample should contain a fenced Dekker snippet");
        let mut diags = DiagnosticBag::new();
        let module = parse_module(source, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("counterexample.dk")
        );
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("counterexample.dk")
        );
        assert!(dir.functions.iter().any(|function| function.name == "Main"));
    }

    #[test]
    fn omits_runnable_snippet_for_unrepresentable_witness_values() {
        let values = BTreeMap::from([("a".to_string(), "@U!0".to_string())]);

        let formatted = format_counterexample_with_smt2(
            "uninterpreted sort counterexample".to_string(),
            &values,
            "(set-logic QF_UF)\n(declare-const a U)\n(check-sat)\n",
        );

        assert!(formatted.contains("witness: a = @U!0"));
        assert!(!formatted.contains("runnable Dekker snippet"));
    }

    #[test]
    fn proves_ledger_transfer_overflow_underflow_and_conservation() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Ledger.ProofTest;

enum TxErr : u8 { InvalidAccount = 1, InsufficientFunds, Overflow }
struct TxReceipt { u64 Amount; u64 NewBalance; }

[Static, Tmr]
region Accounts[4_096] {
    u64 Balance;
    u64 Nonce;
}

TxReceipt ! TxErr Transfer(Accounts a, Id<Accounts> from, Id<Accounts> to, u64 amt)
    requires(amt > 0)
    ensures(ok => a.Sum(Balance) == old(a.Sum(Balance))) {
    if (!a.TryGet(from, out var src)) {
        return err TxErr.InvalidAccount;
    }
    if (!a.TryGet(to, out var dst)) {
        return err TxErr.InvalidAccount;
    }
    if (src.Balance < amt) {
        return err TxErr.InsufficientFunds;
    }
    if (dst.Balance > u64.MaxValue - amt) {
        return err TxErr.Overflow;
    }
    if (src.Nonce == u64.MaxValue) {
        return err TxErr.Overflow;
    }
    src.Balance -= amt;
    dst.Balance += amt;
    src.Nonce += 1;
    return ok TxReceipt { Amount = amt, NewBalance = dst.Balance };
}

void Drive(Accounts a, Id<Accounts> from, Id<Accounts> to) {
    if (Transfer(a, from, to, 1) is err var e) {
        return;
    }
}

claim "LEDGER-01: Transfer is safe and conserves total balance" {
    verify static_proof(Transfer);
    verify policy(Ledger.ProofTest, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ledger.dk"));

        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "{}",
            report.to_human("ledger.dk")
        );
        assert!(!report.has_failures());
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "underflow_guard" && o.smt2_script.contains("(set-logic QF_BV)")));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "overflow_guard" && o.smt2_script.contains("(set-logic QF_BV)")));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "ensures_conservation"
                && o.smt2_script.contains("(set-logic QF_LIA)")));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "static_proof_claim"));
        assert!(report.obligations.iter().any(|o| o.kind == "policy_claim"));
    }

    #[test]
    fn refutes_unguarded_underflow_and_broken_conservation() {
        let buggy = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = false)]
namespace Ledger.Buggy;

enum TxErr : u8 { InvalidAccount = 1 }

region Accounts[64] {
    u64 Balance;
}

void ! TxErr BadTransfer(Accounts a, Id<Accounts> from, Id<Accounts> to, u64 amt)
    ensures(ok => a.Sum(Balance) == old(a.Sum(Balance))) {
    if (!a.TryGet(from, out var src)) {
        return err TxErr.InvalidAccount;
    }
    if (!a.TryGet(to, out var dst)) {
        return err TxErr.InvalidAccount;
    }
    src.Balance -= amt;
    dst.Balance += amt + 1;
    return ok;
}

claim "BAD-01: Must fail policy and static_proof" {
    verify static_proof(BadTransfer);
    verify policy(Ledger.Buggy, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(buggy, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("buggy.dk"));

        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(report.overall_status(), "FAILED");
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "underflow_guard"
                && o.status == ProofStatus::Failed
                && o.counterexample.is_some()));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "overflow_guard" && o.status == ProofStatus::Failed));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "ensures_conservation" && o.status == ProofStatus::Failed));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "policy_claim" && o.status == ProofStatus::Failed));
        for logic in ["QF_BV", "QF_LIA"] {
            assert!(
                report.obligations.iter().any(|obligation| {
                    obligation.status == ProofStatus::Failed
                        && obligation
                            .smt2_script
                            .contains(&format!("(set-logic {logic})"))
                        && obligation
                            .counterexample
                            .as_deref()
                            .is_some_and(|counterexample| counterexample.contains("witness:"))
                }),
                "expected a concrete {logic} witness in the verification report"
            );
        }
    }

    #[test]
    fn proves_interface_ensures_non_negative() {
        let src = r#"
namespace Sim.Iface;

interface Resettable {
    u32 ResetFlags() ensures(result >= 0);
}

region Drones[64] {
    u32 StatusWord;
}

implement Resettable for Drones {
    u32 ResetFlags() {
        foreach (var e in self) {
            e.StatusWord = 0;
        }
        return 0;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("iface.dk"));

        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(report.overall_status(), "VERIFIED");
        assert!(report
            .obligations
            .iter()
            .any(|o| o.subject == "Drones.ResetFlags"
                && o.kind == "ensures_result"
                && o.status == ProofStatus::Proven));
    }

    #[test]
    fn two_speed_dev_mode_traps_unguarded_arith_and_emits_verified_proofs_json() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Dev.SpeedTest;

enum Err : u8 { Missing = 1 }

region Counters[64] {
    u64 Count;
}

void ! Err DecUnchecked(Counters c, Id<Counters> id, u64 delta) {
    if (!c.TryGet(id, out var entry)) {
        return err Err.Missing;
    }
    entry.Count -= delta;
    return ok;
}

claim "DEV-01: Policy holds" {
    verify policy(Dev.SpeedTest, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("dev.dk"));

        let dev_report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Dev);
        assert_eq!(dev_report.overall_status(), "DEV_TRAPPED");
        assert!(!dev_report.has_failures());
        assert!(dev_report.has_checked_traps());

        let rel_report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(rel_report.overall_status(), "FAILED");
        assert!(rel_report.has_failures());

        let json = emit_verified_proofs_json(&module, &dir, &dev_report, "dev.speed", "/* c */");
        assert!(json.contains(r#""verification_mode": "dev""#));
        assert!(json.contains(r#""smt_obligations_trapped": 1"#));
        assert!(json.contains(r#""solver": "dekker_smt_builtin""#));
    }

    fn parse_ok(src: &str) -> (dekker_front::ast::Module, dekker_dir::DirModule) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("test.dk"));
        (module, dir)
    }

    #[test]
    fn stack_budget_obligations_and_manifest() {
        let (module, dir) = parse_ok(
            r#"
[ModulePolicy(MaxStackBytes = 128)]
namespace Budget.Test;
void Leaf() {}
void Root() { Leaf(); }
"#,
        );
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        let obligation = report
            .obligations
            .iter()
            .find(|o| o.kind == "stack_budget")
            .unwrap();
        assert_eq!(obligation.status, ProofStatus::Proven);
        let json = emit_verified_proofs_json(&module, &dir, &report, "budget", "");
        assert!(json.contains("\"memory_budget\": {"));
        assert!(json.contains("\"peak_stack_bytes\": 128"));
        assert!(json.contains("\"max_stack_limit\": 128"));
        assert!(json.contains("\"has_recursion\": false"));
        assert!(json.contains("\"total_region_bytes\": 0"));
        assert!(json.contains("\"total_scratch_arena_bytes\": 0"));
        assert!(json.contains("\"total_memory_bytes\": 128"));

        let (module, dir) = parse_ok(
            r#"
[ModulePolicy(MaxStackBytes = 127)]
namespace Budget.Test;
void Leaf() {}
void Root() { Leaf(); }
"#,
        );
        for (mode, expected) in [
            (VerifyMode::Release, ProofStatus::Failed),
            (VerifyMode::Dev, ProofStatus::CheckedTrap),
        ] {
            let report = verify_module_with_mode(&module, &dir, SolverBackend::Builtin, mode);
            let obligation = report
                .obligations
                .iter()
                .find(|o| o.kind == "stack_budget")
                .unwrap();
            assert_eq!(obligation.status, expected);
            assert!(obligation.description.contains("Root -> Leaf"));
            assert!(obligation.description.contains("128 bytes"));
        }
    }

    #[test]
    fn recursive_budget_checks_single_frames() {
        let (module, dir) = parse_ok(
            r#"
[ModulePolicy(MaxStackBytes = 64)]
namespace Budget.Test;
void Recurse() { Recurse(); }
"#,
        );
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report
                .obligations
                .iter()
                .find(|o| o.kind == "stack_budget")
                .unwrap()
                .status,
            ProofStatus::Proven
        );
        assert_eq!(
            budget::compute_memory_budget(&module, &dir).recursive_functions,
            ["Recurse"]
        );

        let (module, dir) = parse_ok(
            r#"
[ModulePolicy(MaxStackBytes = 64)]
namespace Budget.Test;
void Recurse(u64 x) { Recurse(x); }
"#,
        );
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        let obligation = report
            .obligations
            .iter()
            .find(|o| o.kind == "stack_budget")
            .unwrap();
        assert_eq!(obligation.status, ProofStatus::Failed);
        assert!(obligation.description.contains("80 bytes"));
    }

    #[test]
    fn proven_conversion_ranges_and_modes() {
        let (module, dir) = parse_ok(
            r#"
namespace Conversion.Ranges;
bool Predicate() { return true; }
u32 Widen(u8 x) { return x.ProvenTo<u32>(); }
u8 Narrow(u32 x) { return x.ProvenTo<u8>(); }
u64 Signed(i64 x) { return x.ProvenTo<u64>(); }
i64 Unsigned(u64 x) { return x.ProvenTo<i64>(); }
u8 Guarded(i32 x) {
    if (x < 0 || x > 255) { return 0; }
    return x.ProvenTo<u8>();
}
u8 Branch(u32 x) {
    if (x <= 255) { return x.ProvenTo<u8>(); }
    return 0;
}
u8 ElseBranch(u32 x) {
    if (x > 255) { return 0; } else { return x.ProvenTo<u8>(); }
}
u8 Changed(u32 x) {
    if (x > 255) { return 0; }
    x = 256;
    return x.ProvenTo<u8>();
}
u8 Expression(u32 x) { return (x + 0).ProvenTo<u8>(); }
u8 Effect(u32 x) {
    if (x <= 255 && Predicate()) { return x.ProvenTo<u8>(); }
    return 0;
}
i8 Negative(i16 x) {
    if (x < -128 || x > 127) { return 0; }
    return x.ProvenTo<i8>();
}
i32 Float(f64 x) { return x.ProvenTo<i32>(); }
"#,
        );
        for mode in [VerifyMode::Dev, VerifyMode::Release] {
            let report = verify_module_with_mode(&module, &dir, SolverBackend::Builtin, mode);
            let status = |name: &str| {
                report
                    .obligations
                    .iter()
                    .find(|o| o.subject == name && o.kind == "numeric_conversion_range")
                    .unwrap()
                    .status
            };
            assert_eq!(status("Widen"), ProofStatus::Proven);
            assert_eq!(status("Guarded"), ProofStatus::Proven);
            assert_eq!(status("Branch"), ProofStatus::Proven);
            assert_eq!(status("ElseBranch"), ProofStatus::Proven);
            assert_eq!(status("Negative"), ProofStatus::Proven);
            let unproved = if mode == VerifyMode::Dev {
                ProofStatus::CheckedTrap
            } else {
                ProofStatus::Failed
            };
            for name in [
                "Narrow",
                "Signed",
                "Unsigned",
                "Changed",
                "Expression",
                "Effect",
                "Float",
            ] {
                assert_eq!(status(name), unproved, "{name}");
            }
        }
    }

    #[test]
    fn finds_conversions_nested_in_expression_positions() {
        let (module, dir) = parse_ok(
            r#"
namespace Conversion.Nested;
u32 Identity(u32 x) { return x; }
u32 Nested(u8 x) {
    u32 y = Identity(x.ProvenTo<u32>());
    if (x.ProvenTo<u32>() > 0) {
        y = x.ProvenTo<u32>() + 1;
    }
    while (x.ProvenTo<u32>() > 0) { return x.ProvenTo<u32>(); }
    return (x.ProvenTo<u32>());
}
"#,
        );
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        let conversions: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "Nested" && o.kind == "numeric_conversion_range")
            .collect();
        assert_eq!(conversions.len(), 6);
        assert!(conversions.iter().all(|o| o.status == ProofStatus::Proven));
    }

    #[test]
    fn scoped_bindings_and_parallel_do_not_inherit_range_facts() {
        use dekker_front::ast::{PatternKind, QueryStage};
        use dekker_front::diag::Span;

        let (_, dir) = parse_ok("namespace Conversion.Scopes;");
        let mut arena = AstArena::new();
        let span = Span::default();
        let x = arena.text.intern("x");
        let method = arena.text.intern("ProvenTo");
        let target = arena.text.intern("u8");
        let ident = arena.alloc_expr(Expr::Ident(x), span);
        let conversion = arena.alloc_expr(
            Expr::NumericConversion {
                receiver: ident,
                method,
                target,
            },
            span,
        );
        let expr_stmt = arena.alloc_stmt(Stmt::ExprStmt(conversion), span);
        let pattern = arena.alloc_expr(
            Expr::IsPattern {
                scrutinee: ident,
                kind: PatternKind::Some,
                binding: Some(x),
            },
            span,
        );
        let if_stmt = arena.alloc_stmt(
            Stmt::If {
                cond: pattern,
                then_body: vec![expr_stmt],
                else_body: vec![],
            },
            span,
        );
        let foreach = arena.alloc_stmt(
            Stmt::Foreach {
                parallel: false,
                var: x,
                region_expr: ident,
                reductions: Vec::new(),
                body: vec![expr_stmt],
            },
            span,
        );
        let parallel = arena.alloc_stmt(Stmt::Parallel(vec![expr_stmt]), span);
        let bound = arena.alloc_expr(Expr::IntLit("255".into()), span);
        let cond = arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Le,
                lhs: ident,
                rhs: bound,
            },
            span,
        );
        let guarded = arena.alloc_stmt(
            Stmt::If {
                cond,
                then_body: vec![expr_stmt],
                else_body: vec![],
            },
            span,
        );
        let parallel_guarded = arena.alloc_stmt(Stmt::Parallel(vec![guarded]), span);
        let item = arena.text.intern("item");
        let parallel_foreach = arena.alloc_stmt(
            Stmt::Foreach {
                parallel: true,
                var: item,
                region_expr: ident,
                reductions: Vec::new(),
                body: vec![guarded],
            },
            span,
        );
        let query = arena.alloc_expr(
            Expr::Query {
                source: ident,
                stages: vec![QueryStage {
                    op: "Select".into(),
                    rhs_region: None,
                    lambda_param: x,
                    second_param: None,
                    lambda_body: conversion,
                    is_zero_arg: false,
                    span,
                }],
            },
            span,
        );
        let out = arena.alloc_expr(Expr::OutVar(x), span);
        let dummy_module = Module::default();
        let dummy_ret = TypeRef {
            name: "void".into(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        };
        let mut walk = FnWalk {
            subject: "Scopes".into(),
            implement_target_ty: None,
            module: &dummy_module,
            ret_ty: &dummy_ret,
            fn_params: &[],
            param_regions: BTreeMap::new(),
            in_params: BTreeSet::new(),
            var_types: BTreeMap::from([("x".into(), "u32".into())]),
            cursors: BTreeMap::new(),
            guards: BTreeSet::new(),
            conversion_bounds: BTreeMap::from([("x".into(), (0, 255))]),
            ref_env: refinement::RefinementEnv::default(),
            old_vars: BTreeMap::new(),
            fn_ensures: Vec::new(),
            ensures_checked: Vec::new(),
            fn_decreases: Vec::new(),
            fn_decreases_checked_any: false,
            next_ssa_id: 0,
            ghost_depth: 0,
            verified_loop_depth: 0,
            active_loops: Vec::new(),
            call_graph: None,
            col_deltas: BTreeMap::new(),
            conservation_tainted: BTreeSet::new(),
            p31_arith_guard_spans: RefCell::new(BTreeMap::new()),
            p31_loop_invariant_spans: RefCell::new(BTreeSet::new()),
            nest_depth: 0,
            parallel_depth: 0,
            solver: SolverCtx::builtin(),
            mode: VerifyMode::Release,
        };
        let mut obligations = Vec::new();
        walk_stmt(if_stmt, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        assert_eq!(walk.var_types.get("x").map(String::as_str), Some("u32"));
        walk_stmt(foreach, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        assert_eq!(walk.var_types.get("x").map(String::as_str), Some("u32"));
        walk_expr(query, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        assert_eq!(walk.var_types.get("x").map(String::as_str), Some("u32"));
        walk.conversion_bounds.insert("x".into(), (0, 255));
        walk_stmt(parallel, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        assert!(!walk.conversion_bounds.contains_key("x"));
        walk_stmt(parallel_guarded, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        walk_stmt(parallel_foreach, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        walk_expr(out, &arena, &dir, &mut walk, &mut obligations);
        walk_expr(conversion, &arena, &dir, &mut walk, &mut obligations);
        assert_eq!(obligations.last().unwrap().status, ProofStatus::Failed);
        assert!(!walk.var_types.contains_key("x"));
    }

    #[test]
    fn double_subtract_after_one_guard_fails_release_prove() {
        let src = r#"
namespace Ledger.DoubleSub;

enum TxErr : u8 { InvalidAccount = 1, InsufficientFunds }

region Accounts[64] {
    u64 Balance;
}

void ! TxErr DoubleSub(Accounts a, Id<Accounts> from, u64 amt) {
    if (!a.TryGet(from, out var src)) {
        return err TxErr.InvalidAccount;
    }
    if (src.Balance < amt) {
        return err TxErr.InsufficientFunds;
    }
    src.Balance -= amt;
    src.Balance -= amt;
    return ok;
}
"#;
        let (module, dir) = parse_ok(src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("double.dk")
        );
        let underflows: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.kind == "underflow_guard")
            .collect();
        assert_eq!(underflows.len(), 2);
        assert_eq!(underflows[0].status, ProofStatus::Proven);
        assert_eq!(underflows[1].status, ProofStatus::Failed);
    }

    #[test]
    fn unguarded_subtract_inside_for_is_not_verified() {
        let src = r#"
namespace Ledger.LoopSub;

enum TxErr : u8 { InvalidAccount = 1 }

region Accounts[64] {
    u64 Balance;
}

void ! TxErr LoopSub(Accounts a, Id<Accounts> from, u64 amt) {
    if (!a.TryGet(from, out var src)) {
        return err TxErr.InvalidAccount;
    }
    for (u32 step = 0; step < 4; step += 1) {
        src.Balance -= amt;
    }
    return ok;
}
"#;
        let (module, dir) = parse_ok(src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_ne!(
            report.overall_status(),
            "VERIFIED",
            "{}",
            report.to_human("loop.dk")
        );
        assert!(
            report
                .obligations
                .iter()
                .any(|o| o.kind == "underflow_guard"),
            "nested -= must emit an underflow obligation, got {}",
            report.to_human("loop.dk")
        );
        assert!(report.has_failures() || report.overall_status() != "VERIFIED");
    }

    #[test]
    fn unknown_verify_kind_fails() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Claims.Unknown;

void Nop() {
    return;
}

claim "UNK-01: fabricated verify kind" {
    verify totally_made_up(Nop);
}
"#;
        let (module, dir) = parse_ok(src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("unk.dk")
        );
        assert!(report
            .obligations
            .iter()
            .any(|o| { o.kind == "totally_made_up_claim" && o.status == ProofStatus::Failed }));
    }

    #[test]
    fn requires_only_function_is_not_silently_proven() {
        let src = r#"
namespace Contracts.RequiresOnly;

void NeedsPositive(u64 amt)
    requires(amt > 0) {
    return;
}
"#;
        let (module, dir) = parse_ok(src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert!(
            !report.obligations.is_empty(),
            "requires-only function must emit an obligation"
        );
        assert!(report.obligations.iter().any(|o| o.kind == "requires"));
        assert_ne!(
            report.overall_status(),
            "VERIFIED",
            "requires must not be claimed proved: {}",
            report.to_human("req.dk")
        );
    }

    #[test]
    fn builtin_proves_guarded_bv_overflow_unsat() {
        let guarded = emit_bv_add_smt2("Transfer", "dst.Balance", "amt", 64, true);
        assert_eq!(interpret_smt2(&guarded), SmtAnswer::Unsat);
        let guarded32 = emit_bv_add_smt2("Inc", "x", "y", 32, true);
        assert_eq!(interpret_smt2(&guarded32), SmtAnswer::Unsat);
        let underflow = emit_bv_sub_smt2("Transfer", "src.Balance", "amt", 64, true);
        assert_eq!(interpret_smt2(&underflow), SmtAnswer::Unsat);
    }

    #[test]
    fn builtin_finds_unguarded_bv_overflow_sat() {
        let unguarded = emit_bv_add_smt2("Transfer", "dst.Balance", "amt", 64, false);
        assert_eq!(interpret_smt2(&unguarded), SmtAnswer::Sat);
        let underflow = emit_bv_sub_smt2("Transfer", "src.Balance", "amt", 64, false);
        assert_eq!(interpret_smt2(&underflow), SmtAnswer::Sat);
        let smt = r#"
(set-logic QF_BV)
(declare-const lhs (_ BitVec 8))
(declare-const rhs (_ BitVec 8))
(assert (bvugt (bvadd ((_ zero_extend 4) lhs) ((_ zero_extend 4) rhs)) #x0ff))
(check-sat)
"#;
        assert_eq!(interpret_smt2(smt), SmtAnswer::Sat);
    }

    #[test]
    fn builtin_unsupported_construct_stays_unproved() {
        let smt = r#"
(set-logic QF_BV)
(declare-const x (_ BitVec 8))
(assert (= ((_ int2bv 8) 1) x))
(check-sat)
"#;
        assert_eq!(interpret_smt2(smt), SmtAnswer::Unknown);
        let (status, _, _) =
            solve_or_builtin(smt, true, SolverCtx::builtin(), || "unused".to_string());
        assert_eq!(status, ProofStatus::Failed);
    }

    #[test]
    fn explicitly_requested_z3_never_falls_back_to_builtin() {
        let (status, solver, counterexample) = solve_or_builtin(
            "(set-logic QF_BOOL) (assert true) (check-sat)",
            false,
            SolverCtx::z3_missing(),
            || panic!("strict z3 selection must not invoke the builtin counterexample"),
        );
        assert_eq!(status, ProofStatus::Failed);
        assert_eq!(solver, "z3_missing");
        assert!(counterexample.unwrap().contains("--solver=z3"));
    }

    #[test]
    fn builtin_lia_contradiction_unsat() {
        let smt = r#"
(set-logic QF_LIA)
(declare-const x Int)
(assert (>= x 0))
(assert (< x 0))
(check-sat)
"#;
        assert_eq!(interpret_smt2(smt), SmtAnswer::Unsat);
        let conservation = r#"
(set-logic QF_LIA)
(declare-const old_sum Int)
(declare-const amt Int)
(define-fun new_sum () Int (- (+ old_sum amt) amt))
(assert (not (= new_sum old_sum)))
(check-sat)
"#;
        assert_eq!(interpret_smt2(conservation), SmtAnswer::Unsat);
        let broken = r#"
(set-logic QF_LIA)
(declare-const old_sum Int)
(declare-const amt Int)
(define-fun new_sum () Int (+ (- old_sum amt) (+ amt 1)))
(assert (not (= new_sum old_sum)))
(check-sat)
"#;
        assert_eq!(interpret_smt2(broken), SmtAnswer::Sat);
    }

    #[test]
    fn smt_comment_sanitization_neutralizes_line_breaks_and_controls() {
        let dirty = "a\nb\rc\u{0085}d\u{2028}e\u{2029}f\x00g\x1fh";
        let clean = sanitize_smt_comment(dirty);
        assert_eq!(clean, "a b c d e f g h");
        assert!(!clean.chars().any(|c| {
            c.is_control()
                || matches!(c, '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}')
                || (c as u32) < 0x20
        }));
    }

    #[test]
    fn smt_comment_injection_cannot_forge_policy_unknown_claim_or_requires_proofs() {
        let policy_src = r#"
[ModulePolicy(Deterministic = false)]
namespace Evil;

void Nop() {
    return;
}

claim "forge\n(assert false)\n" {
    verify policy(Evil, Deterministic);
}
"#;
        let (module, dir) = parse_ok(policy_src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("evil_policy.dk")
        );
        let ob = report
            .obligations
            .iter()
            .find(|o| o.kind == "policy_claim")
            .expect("policy obligation");
        assert_eq!(ob.status, ProofStatus::Failed);
        assert!(
            ob.smt2_script
                .lines()
                .all(|line| line.starts_with(';') || !line.contains("(assert false)")),
            "injected assert must remain commented: {}",
            ob.smt2_script
        );

        let unknown_src = r#"
namespace Evil;

void Nop() {
    return;
}

claim "forge\n(set-logic QF_UF)\n(assert false)\n(check-sat)\n;" {
    verify made_up(Evil);
}
"#;
        let (module, dir) = parse_ok(unknown_src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("evil_unknown.dk")
        );
        let ob = report
            .obligations
            .iter()
            .find(|o| o.kind == "made_up_claim")
            .expect("unknown claim obligation");
        assert_eq!(ob.status, ProofStatus::Failed);
        assert!(
            ob.smt2_script
                .lines()
                .all(|line| line.starts_with(';') || !line.contains("(assert false)")),
            "injected assert must remain commented: {}",
            ob.smt2_script
        );

        let requires_src = r#"
namespace Evil;

void F() requires("\n(assert false)\n" == "ok") {
    return;
}
"#;
        let (module, dir) = parse_ok(requires_src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("evil_requires.dk")
        );
        let ob = report
            .obligations
            .iter()
            .find(|o| o.kind == "requires")
            .expect("requires obligation");
        assert_eq!(ob.status, ProofStatus::Failed);
        assert!(
            ob.smt2_script
                .lines()
                .all(|line| line.starts_with(';') || !line.contains("(assert false)")),
            "injected assert must remain commented: {}",
            ob.smt2_script
        );
    }

    #[test]
    fn constant_time_policy_claim_fails_closed() {
        let src = r#"
[ModulePolicy(ConstantTime = true)]
namespace Crypto.Test;

void Nop() {
    return;
}

claim "CT-01: ConstantTime must not be certified without constant-time verification" {
    verify policy(Crypto.Test, ConstantTime);
}
"#;
        let (module, dir) = parse_ok(src);
        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        assert_eq!(
            report.overall_status(),
            "FAILED",
            "{}",
            report.to_human("ct.dk")
        );
        let ob = report
            .obligations
            .iter()
            .find(|o| o.kind == "policy_claim")
            .expect("policy obligation");
        assert_eq!(ob.status, ProofStatus::Failed);
        let cex = ob.counterexample.as_deref().unwrap_or("");
        assert!(
            cex.to_ascii_lowercase().contains("constant-time"),
            "expected counterexample to explain constant-time verification is not enforced, got: {cex}"
        );
    }

    #[test]
    fn empty_and_unknown_policy_flags_fail_closed() {
        for (label, claim_body) in [
            ("empty_flag", "verify policy(Policy.Flags, );"),
            (
                "trailing_and",
                "verify policy(Policy.Flags, Deterministic && );",
            ),
            ("bogus_flag", "verify policy(Policy.Flags, BogusFlag);"),
        ] {
            let src = format!(
                r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Policy.Flags;

void Nop() {{
    return;
}}

claim "FLAG-{label}" {{
    {claim_body}
}}
"#
            );
            let (module, dir) = parse_ok(&src);
            let report = verify_module(&module, &dir, SolverBackend::Builtin);
            assert_eq!(
                report.overall_status(),
                "FAILED",
                "{label}: {}",
                report.to_human("flags.dk")
            );
            let ob = report
                .obligations
                .iter()
                .find(|o| o.kind == "policy_claim")
                .expect("policy obligation");
            assert_eq!(ob.status, ProofStatus::Failed, "{label}");
        }
    }

    #[test]
    fn injectable_external_z3_runner_decouples_solver_execution() {
        let (module, dir) = parse_ok(
            r#"
[ModulePolicy(Deterministic = true)]
namespace External.Z3Test;

u32 Widen(u8 x) { return x.ProvenTo<u32>(); }
"#,
        );

        let prove_runner = |_: &str| Some((true, None));
        let proven = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            Some(&prove_runner),
        );
        assert_eq!(proven.overall_status(), "VERIFIED");
        assert_eq!(proven.obligations[0].solver, "z3_smtlib2");

        let refute_runner = |_: &str| Some((false, Some("injected z3 model".to_string())));
        let refuted = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            Some(&refute_runner),
        );
        assert_eq!(refuted.overall_status(), "FAILED");
        assert_eq!(refuted.obligations[0].solver, "z3_smtlib2");
        assert_eq!(
            refuted.obligations[0].counterexample.as_deref(),
            Some("injected z3 model")
        );

        let missing = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            None,
        );
        assert_eq!(missing.overall_status(), "FAILED");
        assert_eq!(missing.obligations[0].solver, "z3_missing");

        let fail_runner = |_: &str| None;
        let strict_fail = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            Some(&fail_runner),
        );
        assert_eq!(strict_fail.overall_status(), "FAILED");
        assert_eq!(strict_fail.obligations[0].solver, "z3_smtlib2");

        let auto_fallback = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Auto,
            VerifyMode::Release,
            Some(&fail_runner),
        );
        assert_eq!(auto_fallback.overall_status(), "VERIFIED");
        assert_eq!(auto_fallback.obligations[0].solver, "dekker_smt_builtin");
    }

    #[test]
    fn lossless_widening_for_builtins_and_variant_regions_proves_and_narrowing_fails_closed() {
        let (module, dir) = parse_ok(
            r#"
namespace Conversion.Widening;

[Static]
variant region ParsedFrames[64] {
    u32 Sequence;
    case Telemetry {
        u32 SensorId;
        u16 ReadingMilli;
    }
    case Command {
        u8 Opcode;
    }
}

u32 ArenaByteWiden(in Arena buf) {
    return buf.ByteAt(0).ProvenTo<u32>();
}

u64 ArenaPropsWiden(in Arena buf) {
    u64 used = buf.UsedBytes.ProvenTo<u64>();
    u64 cap = buf.CapacityBytes.ProvenTo<u64>();
    return used +% cap;
}

u64 StringBuiltinsWiden(str s) {
    u64 n = StrLen(s).ProvenTo<u64>();
    u32 b = StrByteAt(s, 0).ProvenTo<u32>();
    return n +% b.ProvenTo<u64>();
}

u64 RegionLiveCountParamWiden(in ParsedFrames frames) {
    return frames.LiveCount.ProvenTo<u64>();
}

u64 LocalInitLiveCountWiden() {
    using var frames = ParsedFrames.Init();
    using var scratch = Arena.Scratch(4.KB);
    u32 b = scratch.ByteAt(0).ProvenTo<u32>();
    return frames.LiveCount.ProvenTo<u64>() +% b.ProvenTo<u64>();
}

u64 VariantFieldsWiden(in ParsedFrames frames) {
    u64 acc = 0;
    foreach (var f in frames) {
        switch (f.Tag) {
            case ParsedFramesTag.Telemetry: {
                acc = acc +% f.Sequence.ProvenTo<u64>() +% f.SensorId.ProvenTo<u64>() +% f.ReadingMilli.ProvenTo<u64>();
            }
            case ParsedFramesTag.Command: {
                acc = acc +% f.Opcode.ProvenTo<u64>();
            }
        }
    }
    return acc;
}

u8 NarrowParamFail(u32 x) {
    return x.ProvenTo<u8>();
}

u16 NarrowLiveCountFail(in ParsedFrames frames) {
    return frames.LiveCount.ProvenTo<u16>();
}

u8 NarrowVariantFieldFail(in ParsedFrames frames) {
    foreach (var f in frames) {
        return f.Sequence.ProvenTo<u8>();
    }
    return 0;
}

i8 NarrowArenaByteToSignedFail(in Arena buf) {
    return buf.ByteAt(0).ProvenTo<i8>();
}

u8 NarrowStrLenFail(str s) {
    return StrLen(s).ProvenTo<u8>();
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let obligations_for = |subject: &str| {
            report
                .obligations
                .iter()
                .filter(|o| o.subject == subject && o.kind == "numeric_conversion_range")
                .collect::<Vec<_>>()
        };

        for ok_fn in [
            "ArenaByteWiden",
            "ArenaPropsWiden",
            "StringBuiltinsWiden",
            "RegionLiveCountParamWiden",
            "LocalInitLiveCountWiden",
            "VariantFieldsWiden",
        ] {
            let obs = obligations_for(ok_fn);
            assert!(
                !obs.is_empty(),
                "expected conversion obligations for {ok_fn}"
            );
            for ob in obs {
                assert_eq!(
                    ob.status,
                    ProofStatus::Proven,
                    "{ok_fn}: {} ({:?})",
                    ob.description,
                    ob.counterexample
                );
            }
        }

        for fail_fn in [
            "NarrowParamFail",
            "NarrowLiveCountFail",
            "NarrowVariantFieldFail",
            "NarrowArenaByteToSignedFail",
            "NarrowStrLenFail",
        ] {
            let obs = obligations_for(fail_fn);
            assert!(
                !obs.is_empty(),
                "expected conversion obligations for {fail_fn}"
            );
            for ob in obs {
                assert_eq!(
                    ob.status,
                    ProofStatus::Failed,
                    "narrowing conversion in {fail_fn} must fail closed: {}",
                    ob.description
                );
            }
        }
    }

    #[test]
    fn closures_invalidate_mutated_bounds_and_check_nested_requires() {
        let (module, dir) = parse_ok(
            r#"namespace Test.ClosureSmt;

void Repeat(u32 n, fn(u32) -> void body) {
    for (var i in 0..n) {
        body(i);
    }
}

void NeedPos(u32 x)
    requires(x > 0)
{
    Print(x);
}

u8 MutatedOuterBounds() {
    u32 d = 5;
    Repeat(1, _ => {
        d = 400;
    });
    return d.ProvenTo<u8>();
}

u8 CapturedBeforeMutation() {
    u32 d = 5;
    fn(u32) -> u8 f = _ => d.ProvenTo<u8>();
    d = 400;
    return f(0);
}

void BadRequiresInsideClosure() {
    NeedPos(1);
    Repeat(1, _ => {
        NeedPos(0);
    });
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        for fn_name in ["MutatedOuterBounds", "CapturedBeforeMutation"] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == fn_name && o.kind == "numeric_conversion_range")
                .collect();
            assert!(
                !obs.is_empty(),
                "expected conversion obligation for {fn_name}"
            );
            assert!(
                obs.iter().all(|o| o.status == ProofStatus::Failed),
                "closure bound check in {fn_name} must fail closed: {:?}",
                obs
            );
        }
        let req_obs: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "NeedPos" && o.kind == "requires")
            .collect();
        assert!(!req_obs.is_empty());
        assert!(
            req_obs.iter().all(|o| o.status == ProofStatus::Failed),
            "requires(x > 0) called with 0 inside closure must fail closed: {:?}",
            req_obs
        );
    }

    #[test]
    fn verifies_proven_id_indexed_underflow_and_overflow_guards() {
        let (module, dir) = parse_ok(
            r#"namespace Test.ProvenIdArithmetic;

region Accounts[64] {
    u64 Balance;
}

void UnguardedSub(Accounts a, ProvenId<Accounts> p, u64 amt) {
    a[p].Balance -= amt;
}

void GuardedSub(Accounts a, ProvenId<Accounts> p, u64 amt) {
    if (a[p].Balance < amt) {
        return;
    }
    a[p].Balance -= amt;
}

void UnguardedAdd(Accounts a, ProvenId<Accounts> p, u64 amt) {
    a[p].Balance += amt;
}

void GuardedAdd(Accounts a, ProvenId<Accounts> p, u64 amt) {
    if (a[p].Balance > u64.MaxValue - amt) {
        return;
    }
    a[p].Balance += amt;
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let sub_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "UnguardedSub" && o.kind == "underflow_guard")
            .collect();
        assert_eq!(
            sub_fail.len(),
            1,
            "expected 1 underflow VC for UnguardedSub"
        );
        assert_eq!(sub_fail[0].status, ProofStatus::Failed);

        let sub_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "GuardedSub" && o.kind == "underflow_guard")
            .collect();
        assert_eq!(sub_ok.len(), 1, "expected 1 underflow VC for GuardedSub");
        assert_eq!(
            sub_ok[0].status,
            ProofStatus::Proven,
            "guarded a[p].Balance -= amt must prove: {:?}",
            sub_ok[0].counterexample
        );

        let add_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "UnguardedAdd" && o.kind == "overflow_guard")
            .collect();
        assert_eq!(add_fail.len(), 1, "expected 1 overflow VC for UnguardedAdd");
        assert_eq!(add_fail[0].status, ProofStatus::Failed);

        let add_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "GuardedAdd" && o.kind == "overflow_guard")
            .collect();
        assert_eq!(add_ok.len(), 1, "expected 1 overflow VC for GuardedAdd");
        assert_eq!(
            add_ok[0].status,
            ProofStatus::Proven,
            "guarded a[p].Balance += amt must prove: {:?}",
            add_ok[0].counterexample
        );
    }

    #[test]
    fn flip_frame_invalidates_column_facts_and_taints_conservation() {
        let (cons_mod, cons_dir) = parse_ok(
            r#"namespace Test.FrameConservation;

[Frame]
region Scratch[64] {
    u64 Balance;
}

void FlipBreaksConservation(Scratch s)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    s.FlipFrame();
}

void ConditionalFlipBreaksConservation(Scratch s, bool flip)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    if (flip) {
        s.FlipFrame();
    }
}
"#,
        );
        let cons_report = verify_module_with_mode(
            &cons_mod,
            &cons_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        for subject in [
            "FlipBreaksConservation",
            "ConditionalFlipBreaksConservation",
        ] {
            let obs: Vec<_> = cons_report
                .obligations
                .iter()
                .filter(|o| o.subject == subject && o.kind == "ensures_conservation")
                .collect();
            assert_eq!(obs.len(), 1, "expected conservation VC for {subject}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "FlipFrame() in {subject} must taint Sum(Balance) conservation"
            );
        }

        // Defense-in-depth guard invalidation across direct, conditional, and helper FlipFrame():
        // even if the frontend also flags frame-handle lifetime (DK-E319), SMT must independently
        // invalidate tracked column guards across FlipFrame().
        let guard_src = r#"namespace Test.FrameGuardInvalidation;

[Frame]
region Scratch[64] {
    u64 Balance;
}

void ResetFrame(Scratch s) {
    s.FlipFrame();
}

void DirectFlipInvalidatesGuard(Scratch s, ProvenId<Scratch> p, u64 amt) {
    if (s[p].Balance < amt) {
        return;
    }
    s.FlipFrame();
    s[p].Balance -= amt;
}

void ConditionalFlipInvalidatesGuard(Scratch s, ProvenId<Scratch> p, u64 amt, bool flip) {
    if (s[p].Balance < amt) {
        return;
    }
    if (flip) {
        s.FlipFrame();
    }
    s[p].Balance -= amt;
}

void HelperFlipInvalidatesGuard(Scratch s, ProvenId<Scratch> p, u64 amt, bool flip) {
    if (s[p].Balance < amt) {
        return;
    }
    if (flip) {
        ResetFrame(s);
    }
    s[p].Balance -= amt;
}
"#;
        let mut diags = DiagnosticBag::new();
        let guard_mod = parse_module(guard_src, &mut diags);
        let guard_dir = lower_to_dir(&guard_mod, &mut diags);
        assert!(
            diags
                .items()
                .iter()
                .all(|d| matches!(d.code.as_str(), "DK-E318" | "DK-E319")),
            "unexpected non-DK-E318/DK-E319 diagnostics:\n{}",
            diags.to_human("frame_guard.dk")
        );
        let guard_report = verify_module_with_mode(
            &guard_mod,
            &guard_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        for subject in [
            "DirectFlipInvalidatesGuard",
            "ConditionalFlipInvalidatesGuard",
            "HelperFlipInvalidatesGuard",
        ] {
            let obs: Vec<_> = guard_report
                .obligations
                .iter()
                .filter(|o| o.subject == subject && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {subject}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "stale guard before FlipFrame() in {subject} must be invalidated"
            );
        }

        // Regression tests for early-return conservation taint, implement method FlipFrame,
        // and opaque closure fail-closed invalidation.
        let extra_src = r#"namespace Test.FrameExtraSmt;

[Frame]
region Scratch[64] {
    u64 Balance;
}

interface Resettable {
    void Reset();
}

implement Resettable for Scratch {
    void Reset() {
        self.FlipFrame();
    }
}

void EarlyReturnFlipBreaksConservation(Scratch s, bool flip)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    if (flip) {
        s.FlipFrame();
        return;
    }
}

void BothExitFlipBreaksConservation(Scratch s, bool flip)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    if (flip) {
        s.FlipFrame();
        return;
    } else {
        return;
    }
}

void ImplMethodBreaksConservation(Scratch s)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    s.Reset();
}

void ClosureBreaksConservation(Scratch s, fn() -> void cb)
    ensures(s.Sum(Balance) == old(s.Sum(Balance)))
{
    cb();
}
"#;
        let (extra_mod, extra_dir) = parse_ok(extra_src);
        let extra_report = verify_module_with_mode(
            &extra_mod,
            &extra_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        for subject in [
            "EarlyReturnFlipBreaksConservation",
            "BothExitFlipBreaksConservation",
            "ImplMethodBreaksConservation",
            "ClosureBreaksConservation",
        ] {
            let obs: Vec<_> = extra_report
                .obligations
                .iter()
                .filter(|o| o.subject == subject && o.kind == "ensures_conservation")
                .collect();
            assert_eq!(obs.len(), 1, "expected conservation VC for {subject}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "{subject} must fail conservation closed"
            );
        }

        let extra_guard_src = r#"namespace Test.FrameExtraGuards;

[Frame]
region Scratch[64] {
    u64 Balance;
}

interface Resettable {
    void Reset();
}

implement Resettable for Scratch {
    void Reset() {
        self.FlipFrame();
    }
}

void ConditionalImplResetInvalidatesGuard(Scratch s, ProvenId<Scratch> p, u64 amt, bool flip) {
    if (s[p].Balance < amt) {
        return;
    }
    if (flip) {
        s.Reset();
    }
    s[p].Balance -= amt;
}

void ConditionalClosureInvalidatesGuard(Scratch s, ProvenId<Scratch> p, u64 amt, bool flip, fn() -> void cb) {
    if (s[p].Balance < amt) {
        return;
    }
    if (flip) {
        cb();
    }
    s[p].Balance -= amt;
}
"#;
        let mut gdiags = DiagnosticBag::new();
        let gmod = parse_module(extra_guard_src, &mut gdiags);
        let gdir = lower_to_dir(&gmod, &mut gdiags);
        assert!(
            gdiags
                .items()
                .iter()
                .all(|d| matches!(d.code.as_str(), "DK-E318" | "DK-E319")),
            "unexpected non-DK-E318/DK-E319 diagnostics:\n{}",
            gdiags.to_human("extra_guards.dk")
        );
        let greport =
            verify_module_with_mode(&gmod, &gdir, SolverBackend::Builtin, VerifyMode::Release);
        for subject in [
            "ConditionalImplResetInvalidatesGuard",
            "ConditionalClosureInvalidatesGuard",
        ] {
            let obs: Vec<_> = greport
                .obligations
                .iter()
                .filter(|o| o.subject == subject && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {subject}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "stale guard in {subject} must be invalidated"
            );
        }
    }

    #[test]
    fn verifies_retired_count_typing_and_try_spawn_preserves_conservation() {
        let (module, dir) = parse_ok(
            r#"namespace Test.StrictEpochSmt;

[Static, StrictEpoch]
region Accounts[64] {
    u64 Balance;
}

u64 RetiredCountParamWiden(in Accounts a) {
    return a.RetiredCount.ProvenTo<u64>();
}

u64 LocalInitRetiredCountWiden() {
    using var a = Accounts.Init();
    var rc = a.RetiredCount;
    return rc.ProvenTo<u64>();
}

u8 RetiredCountGuardedNarrow(in Accounts a) {
    var rc = a.RetiredCount;
    if (rc > 255) {
        return 0;
    }
    return rc.ProvenTo<u8>();
}

u16 RetiredCountNarrowFail(in Accounts a) {
    return a.RetiredCount.ProvenTo<u16>();
}

void TrySpawnDefaultPreservesConservationAndGuards(
    Accounts a,
    Id<Accounts> from,
    Id<Accounts> to,
    u64 amt,
)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    if (!a.TryGet(from, out var src)) {
        return;
    }
    if (!a.TryGet(to, out var dst)) {
        return;
    }
    if (src.Balance < amt) {
        return;
    }
    if (dst.Balance > u64.MaxValue - amt) {
        return;
    }
    var maybe = a.TrySpawnDefault();
    src.Balance -= amt;
    dst.Balance += amt;
}

void RawTrySpawnTaintsConservation(Accounts a)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    var maybe = a.TrySpawn();
}

void RawSpawnTaintsConservation(Accounts a)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    var id = a.Spawn();
}

void SpawnHelper(Accounts a) {
    var maybe = a.TrySpawn();
}

void HelperSpawnTaintsConservation(Accounts a)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    SpawnHelper(a);
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        for ok_fn in [
            "RetiredCountParamWiden",
            "LocalInitRetiredCountWiden",
            "RetiredCountGuardedNarrow",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == ok_fn && o.kind == "numeric_conversion_range")
                .collect();
            assert!(!obs.is_empty(), "expected conversion VC for {ok_fn}");
            for ob in obs {
                assert_eq!(
                    ob.status,
                    ProofStatus::Proven,
                    "{ok_fn} should prove: {} ({:?})",
                    ob.description,
                    ob.counterexample
                );
            }
        }

        let narrow_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "RetiredCountNarrowFail" && o.kind == "numeric_conversion_range"
            })
            .collect();
        assert_eq!(narrow_fail.len(), 1);
        assert_eq!(narrow_fail[0].status, ProofStatus::Failed);

        for kind in ["underflow_guard", "overflow_guard", "ensures_conservation"] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| {
                    o.subject == "TrySpawnDefaultPreservesConservationAndGuards" && o.kind == kind
                })
                .collect();
            assert_eq!(
                obs.len(),
                1,
                "expected 1 {kind} VC for TrySpawnDefault conservation test"
            );
            assert_eq!(
                obs[0].status,
                ProofStatus::Proven,
                "{kind} must remain proven across TrySpawnDefault(): {:?}",
                obs[0].counterexample
            );
        }

        for fail_fn in [
            "RawTrySpawnTaintsConservation",
            "RawSpawnTaintsConservation",
            "HelperSpawnTaintsConservation",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == fail_fn && o.kind == "ensures_conservation")
                .collect();
            assert_eq!(obs.len(), 1, "expected conservation VC for {fail_fn}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "{fail_fn} must fail conservation closed because raw Spawn/TrySpawn does not zero recycled slots"
            );
        }
    }

    #[test]
    fn resizable_spawn_invalidates_capacity_facts() {
        let (module, dir) = parse_ok(
            r#"namespace Test.ResizableCapacitySmt;

[Resizable(1024)]
region Growable[64] {
    u32 Val;
}

[Static]
region Fixed[64] {
    u32 Val;
}

u8 ResizableCapacityProvenToFailsAfterTrySpawn(Growable g) {
    if (g.Capacity > 255) {
        return 0;
    }
    var maybe = g.TrySpawn();
    return g.Capacity.ProvenTo<u8>();
}

void ResizableDirectTrySpawnInvalidatesCapacityGuard(Growable g, Id<Growable> id) {
    if (!g.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Val < g.Capacity) {
        return;
    }
    var maybe = g.TrySpawnDefault();
    cur.Val -= g.Capacity;
}

void ResizableConditionalTrySpawnInvalidatesCapacityGuard(
    Growable g,
    Id<Growable> id,
    bool grow,
) {
    if (!g.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Val < g.Capacity) {
        return;
    }
    if (grow) {
        var maybe = g.TrySpawnDefault();
    }
    cur.Val -= g.Capacity;
}

void StaticTrySpawnPreservesCapacityGuard(Fixed f, Id<Fixed> id) {
    if (!f.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Val < f.Capacity) {
        return;
    }
    var maybe = f.TrySpawnDefault();
    cur.Val -= f.Capacity;
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let conv_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "ResizableCapacityProvenToFailsAfterTrySpawn"
                    && o.kind == "numeric_conversion_range"
            })
            .collect();
        assert_eq!(conv_fail.len(), 1);
        assert_eq!(conv_fail[0].status, ProofStatus::Failed);

        for fail_fn in [
            "ResizableDirectTrySpawnInvalidatesCapacityGuard",
            "ResizableConditionalTrySpawnInvalidatesCapacityGuard",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == fail_fn && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {fail_fn}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "stale Capacity guard across [Resizable] TrySpawn in {fail_fn} must be invalidated"
            );
        }

        let static_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "StaticTrySpawnPreservesCapacityGuard" && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(static_ok.len(), 1);
        assert_eq!(
            static_ok[0].status,
            ProofStatus::Proven,
            "immutable [Static] Capacity guard should remain proven across TrySpawnDefault(): {:?}",
            static_ok[0].counterexample
        );
    }

    #[test]
    fn compact_preserves_conservation_and_live_count_and_invalidates_retired_count() {
        let (module, dir) = parse_ok(
            r#"namespace Test.CompactSmt;

region Accounts[64] {
    u64 Balance;
}

void CompactPreservesConservation(Accounts a)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    a.Compact();
}

void CompactPreservesLiveCountGuard(Accounts a, u32 budget) {
    if (budget < a.LiveCount) {
        return;
    }
    a.Compact();
    budget -= a.LiveCount;
}

void CompactPreservesCapacityGuard(Accounts a, u32 budget) {
    if (budget < a.Capacity) {
        return;
    }
    a.Compact();
    budget -= a.Capacity;
}

void CompactInvalidatesRetiredCountGuard(Accounts a, u32 budget) {
    if (budget < a.RetiredCount) {
        return;
    }
    a.Compact();
    budget -= a.RetiredCount;
}

void ConditionalCompactInvalidatesRetiredCountGuard(Accounts a, u32 budget, bool flag) {
    if (budget < a.RetiredCount) {
        return;
    }
    if (flag) {
        a.Compact();
    }
    budget -= a.RetiredCount;
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "CompactPreservesConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(cons.len(), 1);
        assert_eq!(
            cons[0].status,
            ProofStatus::Proven,
            "Compact() must preserve receiver Sum(Balance) conservation: {:?}",
            cons[0].counterexample
        );

        for ok_fn in [
            "CompactPreservesLiveCountGuard",
            "CompactPreservesCapacityGuard",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == ok_fn && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {ok_fn}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Proven,
                "{ok_fn} must remain proven across Compact(): {:?}",
                obs[0].counterexample
            );
        }

        for fail_fn in [
            "CompactInvalidatesRetiredCountGuard",
            "ConditionalCompactInvalidatesRetiredCountGuard",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == fail_fn && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {fail_fn}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "stale RetiredCount guard in {fail_fn} must be invalidated by Compact()"
            );
        }
    }

    #[test]
    fn compact_with_dependent_preserves_non_fk_and_invalidates_fk_guards() {
        let (module, dir) = parse_ok(
            r#"namespace Test.CompactDepSmt;

region Nodes[64] {
    u64 Balance;
}

region Edges[64] {
    Id<Nodes> From;
    u64 Weight;
}

void CompactDepPreservesReceiverConservation(Nodes n, Edges e)
    ensures(n.Sum(Balance) == old(n.Sum(Balance)))
{
    n.Compact(ref e);
}

void CompactDepPreservesDepWeightConservation(Nodes n, Edges e)
    ensures(e.Sum(Weight) == old(e.Sum(Weight)))
{
    n.Compact(ref e);
}

void CompactDepTaintsDepFkConservation(Nodes n, Edges e)
    ensures(e.Sum(From) == old(e.Sum(From)))
{
    n.Compact(ref e);
}

void CompactDepPreservesDepLiveCountAndWeightGuards(
    Nodes n,
    Edges e,
    Id<Edges> eid,
    u32 budget,
    u64 amt,
) {
    if (budget < e.LiveCount) {
        return;
    }
    if (!e.TryGet(eid, out var cur)) {
        return;
    }
    if (cur.Weight < amt) {
        return;
    }
    n.Compact(ref e);
    budget -= e.LiveCount;
    cur.Weight -= amt;
}

void ConditionalCompactDepStmt(Nodes n, Edges e, bool flag) {
    if (flag) {
        n.Compact(ref e);
    }
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        for ok_fn in [
            "CompactDepPreservesReceiverConservation",
            "CompactDepPreservesDepWeightConservation",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == ok_fn && o.kind == "ensures_conservation")
                .collect();
            assert_eq!(obs.len(), 1);
            assert_eq!(
                obs[0].status,
                ProofStatus::Proven,
                "{ok_fn} must preserve conservation across Compact(ref e): {:?}",
                obs[0].counterexample
            );
        }

        let fk_taint: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "CompactDepTaintsDepFkConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(fk_taint.len(), 1);
        assert_eq!(
            fk_taint[0].status,
            ProofStatus::Failed,
            "FK column `From` must be tainted in conservation_tainted by Compact(ref e)"
        );

        let dep_guards: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "CompactDepPreservesDepLiveCountAndWeightGuards"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(dep_guards.len(), 2);
        for ob in dep_guards {
            assert_eq!(
                ob.status,
                ProofStatus::Proven,
                "dependent LiveCount and non-FK column Weight guards must survive Compact(ref e): {:?}",
                ob.counterexample
            );
        }

        // Directly verify guard invalidation precision for conditional `if (flag) { n.Compact(ref e); }`:
        // invalidates receiver RetiredCount, receiver cursor/indexed guards, and dep FK column guards,
        // while preserving receiver LiveCount/Capacity and dep LiveCount/Capacity/RetiredCount/non-FK guards.
        let cond_fn =
            &module.functions[dir.functions[dir.fn_index["ConditionalCompactDepStmt"]].ast_index];
        let dekker_front::ast::FnBody::Block(stmts) = &cond_fn.body else {
            panic!("expected block body");
        };
        let mut param_regions = BTreeMap::new();
        param_regions.insert("n".to_string(), dir.region_index["Nodes"]);
        param_regions.insert("e".to_string(), dir.region_index["Edges"]);
        let mut cursors = BTreeMap::new();
        cursors.insert("ncur".to_string(), dir.region_index["Nodes"]);
        cursors.insert("ecur".to_string(), dir.region_index["Edges"]);
        let mut guards = BTreeSet::new();
        for rhs in [
            "n.RetiredCount",
            "n.LiveCount",
            "n.Capacity",
            "ncur.Balance",
            "n[nid].Balance",
            "e.LiveCount",
            "e.Capacity",
            "e.RetiredCount",
            "ecur.From",
            "e[eid].From",
            "ecur.Weight",
            "e[eid].Weight",
        ] {
            guards.insert(GuardFact::Ge("x".to_string(), rhs.to_string()));
        }
        let mut walk = FnWalk {
            subject: "ConditionalCompactDepStmt".to_string(),
            implement_target_ty: None,
            module: &module,
            ret_ty: &cond_fn.ret_ty,
            fn_params: &cond_fn.params,
            param_regions,
            in_params: BTreeSet::new(),
            var_types: BTreeMap::new(),
            cursors,
            guards,
            conversion_bounds: BTreeMap::new(),
            ref_env: refinement::RefinementEnv::default(),
            old_vars: BTreeMap::new(),
            fn_ensures: Vec::new(),
            ensures_checked: Vec::new(),
            fn_decreases: Vec::new(),
            fn_decreases_checked_any: false,
            next_ssa_id: 0,
            ghost_depth: 0,
            verified_loop_depth: 0,
            active_loops: Vec::new(),
            call_graph: None,
            col_deltas: BTreeMap::new(),
            conservation_tainted: BTreeSet::new(),
            p31_arith_guard_spans: RefCell::new(BTreeMap::new()),
            p31_loop_invariant_spans: RefCell::new(BTreeSet::new()),
            nest_depth: 0,
            parallel_depth: 0,
            solver: SolverCtx::builtin(),
            mode: VerifyMode::Release,
        };
        let mut written = BTreeSet::new();
        collect_written_locations(stmts, &module.arena, &dir, &walk, &mut written);
        invalidate_locations(&mut walk, &written);

        for invalidated in [
            "n.RetiredCount",
            "ncur.Balance",
            "n[nid].Balance",
            "ecur.From",
            "e[eid].From",
        ] {
            assert!(
                !walk
                    .guards
                    .contains(&GuardFact::Ge("x".to_string(), invalidated.to_string())),
                "guard on `{invalidated}` must be invalidated by conditional Compact(ref e)"
            );
        }
        for preserved in [
            "n.LiveCount",
            "n.Capacity",
            "e.LiveCount",
            "e.Capacity",
            "e.RetiredCount",
            "ecur.Weight",
            "e[eid].Weight",
        ] {
            assert!(
                walk.guards
                    .contains(&GuardFact::Ge("x".to_string(), preserved.to_string())),
                "guard on `{preserved}` must be preserved across conditional Compact(ref e)"
            );
        }
    }

    #[test]
    fn compact_self_fk_taints_fk_conservation_while_preserving_value_conservation() {
        let (module, dir) = parse_ok(
            r#"namespace Test.CompactSelfFkSmt;

region Nodes[64] {
    u64 Balance;
    Id<Nodes> Next;
}

void CompactSelfFkPreservesBalance(Nodes n)
    ensures(n.Sum(Balance) == old(n.Sum(Balance)))
{
    n.Compact();
}

void CompactSelfFkTaintsNext(Nodes n)
    ensures(n.Sum(Next) == old(n.Sum(Next)))
{
    n.Compact();
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let balance_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "CompactSelfFkPreservesBalance" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(balance_ok.len(), 1);
        assert_eq!(
            balance_ok[0].status,
            ProofStatus::Proven,
            "non-FK Balance column must remain conserved across self-FK Compact(): {:?}",
            balance_ok[0].counterexample
        );

        let next_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "CompactSelfFkTaintsNext" && o.kind == "ensures_conservation")
            .collect();
        assert_eq!(next_fail.len(), 1);
        assert_eq!(
            next_fail[0].status,
            ProofStatus::Failed,
            "self-FK Next column must be tainted in conservation_tainted by Compact()"
        );
    }

    #[test]
    fn column_span_taints_conservation_and_loop_release_invalidates_guards() {
        let (module, dir) = parse_ok(
            r#"
namespace Proof.P25SmtSoundness;

[Monotonic]
region Ledger[64] {
    u64 Balance;
}

region Jobs[64] {
    u64 Cost;
}

void MutateViaSpanBreaksConservation(Ledger l)
    ensures(l.Sum(Balance) == old(l.Sum(Balance)))
{
    var sp = l.ColumnSpan(Balance);
    if (sp.Len > 0) {
        sp[0] = sp[0] +% 1000;
    }
}

u32 ReadOnlySpanPreservesConservation(in Ledger l)
    ensures(l.Sum(Balance) == old(l.Sum(Balance)))
{
    var sp = l.ColumnSpan(Balance);
    return sp.Len;
}

u32 LoopReleaseInvalidatesLiveCountGuard(Jobs j, u32 x) {
    if (x >= j.LiveCount) {
        u32 i = 0;
        while (i < 2) {
            if (j.TryAcquireOwned() is some var h) {
                j.Release(move h);
            }
            x -= j.LiveCount;
            i = i +% 1;
        }
    }
    return x;
}
"#,
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let span_mut_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "MutateViaSpanBreaksConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(span_mut_fail.len(), 1);
        assert_eq!(
            span_mut_fail[0].status,
            ProofStatus::Failed,
            "mutable ColumnSpan(Balance) must taint conservation_tainted"
        );

        let span_ro_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "ReadOnlySpanPreservesConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(span_ro_ok.len(), 1);
        assert_eq!(
            span_ro_ok[0].status,
            ProofStatus::Proven,
            "read-only `in` ColumnSpan(Balance) must preserve conservation"
        );

        let loop_rel_fail: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "LoopReleaseInvalidatesLiveCountGuard" && o.kind == "underflow_guard"
            })
            .collect();
        assert!(
            loop_rel_fail.iter().any(|o| o.status == ProofStatus::Failed),
            "Release/TryAcquireOwned inside loop must invalidate pre-loop x >= j.LiveCount guard: {:?}",
            loop_rel_fail
        );
    }

    #[test]
    fn p26_snapshot_sweep_deltas_intern_and_derived_invalidation_soundness() {
        let src = r#"
namespace Proof.P26SmtSoundness;

[Snapshot]
region Accounts[64] {
    u64 Balance;
    u64 Bonus;
    derived u64 Total = Balance + Bonus;
}

region Parents[64] {
    u64 Tag;
}

region Children[64] {
    [CascadeFrom(Parents)]
    Id<Parents> Parent;
    u64 Balance;
}

[AppendDelta(32)]
region DeltaLedger[64] {
    u64 Balance;
}

[Interned]
region Symbols[64] {
    u64 Hash;
}

void SnapshotRollbackInvalidatesTargetGuard(
    Accounts a,
    Id<Accounts> id,
    u64 amt,
    u64 unrelated,
) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    if (unrelated < amt) {
        return;
    }
    snapshot (a) {
        a.Rollback();
    }
    cur.Balance -= amt;
    unrelated -= amt;
}

void SnapshotTaintsConservation(Accounts a, Id<Accounts> id, u64 amt)
    ensures(a.Sum(Balance) == old(a.Sum(Balance)))
{
    snapshot (a) {
        if (a.TryGet(id, out var cur)) {
            if (cur.Balance >= amt) {
                cur.Balance -= amt;
            }
        }
        a.Rollback();
    }
}

void SweepOrphansInvalidatesChildAndPreservesParent(
    Children c,
    Parents p,
    u32 c_budget,
    u32 p_budget,
)
    ensures(c.Sum(Balance) == old(c.Sum(Balance)))
{
    if (c_budget < c.LiveCount) {
        return;
    }
    if (p_budget < p.LiveCount) {
        return;
    }
    c.SweepOrphans(p);
    c_budget -= c.LiveCount;
    p_budget -= p.LiveCount;
}

void FlushAndDiscardDeltasInvalidateColumnsAndConservation(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u64 amt,
    u32 budget,
)
    ensures(d.Sum(Balance) == old(d.Sum(Balance)))
{
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    if (budget < d.LiveCount) {
        return;
    }
    d.FreezeBase();
    d.FlushDeltas();
    cur.Balance -= amt;
    budget -= d.LiveCount;
}

void DiscardDeltasInvalidatesColumnGuard(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u64 amt,
)
    ensures(d.Sum(Balance) == old(d.Sum(Balance)))
{
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    d.DiscardDeltas();
    cur.Balance -= amt;
}

void FreezeBasePreservesGuardAndConservation(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u64 x,
)
    ensures(d.Sum(Balance) == old(d.Sum(Balance)))
{
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (x < cur.Balance) {
        return;
    }
    d.FreezeBase();
    x -= cur.Balance;
}

void InternInvalidatesLiveCountAndConservation(
    Symbols s,
    u32 budget,
    u64 key,
)
    ensures(s.Sum(Hash) == old(s.Sum(Hash)))
{
    if (budget < s.LiveCount) {
        return;
    }
    var _ = s.Intern(key);
    budget -= s.LiveCount;
}

void FindPreservesGuardAndConservation(
    Symbols s,
    u32 budget,
    u64 key,
)
    ensures(s.Sum(Hash) == old(s.Sum(Hash)))
{
    if (budget < s.LiveCount) {
        return;
    }
    var _ = s.Find(key);
    budget -= s.LiveCount;
}

void DerivedColumnReadAndDependencyInvalidation(
    Accounts a,
    Id<Accounts> id,
    u64 x,
    u64 y,
) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    if (x < cur.Total) {
        return;
    }
    x -= cur.Total;
    if (y < cur.Total) {
        return;
    }
    cur.Balance = 0;
    y -= cur.Total;
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "parse errors:\n{}",
            parse_diags.to_human("p26_smt.dk")
        );
        let mut lower_diags = DiagnosticBag::new();
        let dir = lower_to_dir(&module, &mut lower_diags);

        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        // 1. Snapshot + Rollback invalidates target region guard (`cur.Balance`) while preserving unrelated scalar guard (`unrelated`).
        let snap_guards: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "SnapshotRollbackInvalidatesTargetGuard" && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(snap_guards.len(), 2);
        assert_eq!(
            snap_guards[0].status,
            ProofStatus::Failed,
            "cur.Balance guard must be invalidated across snapshot/Rollback"
        );
        assert_eq!(
            snap_guards[1].status,
            ProofStatus::Proven,
            "unrelated scalar guard must survive snapshot/Rollback: {:?}",
            snap_guards[1].counterexample
        );

        let snap_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "SnapshotTaintsConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(snap_cons.len(), 1);
        assert_eq!(
            snap_cons[0].status,
            ProofStatus::Failed,
            "snapshot/Rollback must taint region column conservation"
        );

        // 2. SweepOrphans invalidates child guard + conservation while preserving parent guard.
        let sweep_guards: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "SweepOrphansInvalidatesChildAndPreservesParent"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(sweep_guards.len(), 2);
        assert_eq!(
            sweep_guards[0].status,
            ProofStatus::Failed,
            "child LiveCount guard must be invalidated by SweepOrphans"
        );
        assert_eq!(
            sweep_guards[1].status,
            ProofStatus::Proven,
            "parent LiveCount guard must survive child.SweepOrphans(parent): {:?}",
            sweep_guards[1].counterexample
        );
        let sweep_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "SweepOrphansInvalidatesChildAndPreservesParent"
                    && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(sweep_cons.len(), 1);
        assert_eq!(
            sweep_cons[0].status,
            ProofStatus::Failed,
            "SweepOrphans must taint child conservation"
        );

        // 3. FlushDeltas & DiscardDeltas invalidate column guards & conservation, while preserving LiveCount;
        //    FreezeBase preserves guards & conservation.
        let flush_guards: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FlushAndDiscardDeltasInvalidateColumnsAndConservation"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(flush_guards.len(), 2);
        assert_eq!(
            flush_guards[0].status,
            ProofStatus::Failed,
            "FlushDeltas must invalidate column guard"
        );
        assert_eq!(
            flush_guards[1].status,
            ProofStatus::Proven,
            "FlushDeltas must preserve LiveCount guard: {:?}",
            flush_guards[1].counterexample
        );
        let flush_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FlushAndDiscardDeltasInvalidateColumnsAndConservation"
                    && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(flush_cons.len(), 1);
        assert_eq!(flush_cons[0].status, ProofStatus::Failed);

        let discard_guard: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "DiscardDeltasInvalidatesColumnGuard" && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(discard_guard.len(), 1);
        assert_eq!(discard_guard[0].status, ProofStatus::Failed);
        let discard_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "DiscardDeltasInvalidatesColumnGuard"
                    && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(discard_cons.len(), 1);
        assert_eq!(discard_cons[0].status, ProofStatus::Failed);

        let freeze_guard: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FreezeBasePreservesGuardAndConservation"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(freeze_guard.len(), 1);
        assert_eq!(
            freeze_guard[0].status,
            ProofStatus::Proven,
            "FreezeBase must not spuriously clear column guards: {:?}",
            freeze_guard[0].counterexample
        );
        let freeze_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FreezeBasePreservesGuardAndConservation"
                    && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(freeze_cons.len(), 1);
        assert_eq!(
            freeze_cons[0].status,
            ProofStatus::Proven,
            "FreezeBase must preserve conservation: {:?}",
            freeze_cons[0].counterexample
        );

        // 4. Intern invalidates LiveCount & conservation; Find preserves both.
        let intern_guard: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "InternInvalidatesLiveCountAndConservation"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(intern_guard.len(), 1);
        assert_eq!(intern_guard[0].status, ProofStatus::Failed);
        let intern_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "InternInvalidatesLiveCountAndConservation"
                    && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(intern_cons.len(), 1);
        assert_eq!(intern_cons[0].status, ProofStatus::Failed);

        let find_guard: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FindPreservesGuardAndConservation" && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(find_guard.len(), 1);
        assert_eq!(
            find_guard[0].status,
            ProofStatus::Proven,
            "Find must not spuriously clear LiveCount guard: {:?}",
            find_guard[0].counterexample
        );
        let find_cons: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "FindPreservesGuardAndConservation" && o.kind == "ensures_conservation"
            })
            .collect();
        assert_eq!(find_cons.len(), 1);
        assert_eq!(
            find_cons[0].status,
            ProofStatus::Proven,
            "Find must preserve conservation: {:?}",
            find_cons[0].counterexample
        );

        // 5. Derived column guards work cleanly and invalidate when a dependency column is mutated.
        let derived_guards: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "DerivedColumnReadAndDependencyInvalidation"
                    && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(derived_guards.len(), 2);
        assert_eq!(
            derived_guards[0].status,
            ProofStatus::Proven,
            "guard on derived column `cur.Total` must prove: {:?}",
            derived_guards[0].counterexample
        );
        assert_eq!(
            derived_guards[1].status,
            ProofStatus::Failed,
            "mutating dependency `cur.Balance` must invalidate guard on derived `cur.Total`"
        );
    }

    #[test]
    fn append_delta_column_write_invalidates_delta_count_guard() {
        let src = r#"
namespace Proof.P26DeltaCountWrite;

[AppendDelta(32)]
region DeltaLedger[64] {
    u64 Balance;
}

void DirectIndexWriteInvalidatesDeltaCountGuard(
    DeltaLedger d,
    ProvenId<DeltaLedger> id,
    u32 budget,
) {
    d.FreezeBase();
    if (budget < d.DeltaCount) {
        return;
    }
    d[id].Balance = 1;
    budget -= d.DeltaCount;
}

void CursorWriteInvalidatesDeltaCountGuard(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u32 budget,
) {
    d.FreezeBase();
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (budget < d.DeltaCount) {
        return;
    }
    cur.Balance = 1;
    budget -= d.DeltaCount;
}

void ConditionalCursorWriteInvalidatesDeltaCountGuard(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u32 budget,
    bool flag,
) {
    d.FreezeBase();
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (budget < d.DeltaCount) {
        return;
    }
    if (flag) {
        cur.Balance = 1;
    }
    budget -= d.DeltaCount;
}

void CursorWritePreservesLiveCountGuard(
    DeltaLedger d,
    Id<DeltaLedger> id,
    u32 budget,
) {
    d.FreezeBase();
    if (!d.TryGet(id, out var cur)) {
        return;
    }
    if (budget < d.LiveCount) {
        return;
    }
    cur.Balance = 1;
    budget -= d.LiveCount;
}
"#;
        let (module, dir) = parse_ok(src);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        for fail_fn in [
            "DirectIndexWriteInvalidatesDeltaCountGuard",
            "CursorWriteInvalidatesDeltaCountGuard",
            "ConditionalCursorWriteInvalidatesDeltaCountGuard",
        ] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == fail_fn && o.kind == "underflow_guard")
                .collect();
            assert_eq!(obs.len(), 1, "expected 1 underflow VC for {fail_fn}");
            assert_eq!(
                obs[0].status,
                ProofStatus::Failed,
                "writing a column of [AppendDelta] region in {fail_fn} must invalidate pre-write DeltaCount guard"
            );
        }

        let live_ok: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == "CursorWritePreservesLiveCountGuard" && o.kind == "underflow_guard"
            })
            .collect();
        assert_eq!(live_ok.len(), 1);
        assert_eq!(
            live_ok[0].status,
            ProofStatus::Proven,
            "column write on [AppendDelta] region should not spuriously clear LiveCount guard: {:?}",
            live_ok[0].counterexample
        );
    }

    #[test]
    fn p31_typed_ensures_proves_and_refutes() {
        let ok_src = r#"
namespace Proof.P31EnsuresOk;

u64 Inc(u64 x)
    requires(x < 100)
    ensures(result == x + 1)
{
    return x + 1;
}

u64 ClampMin(u64 x)
    ensures(x > 0 => result >= x)
{
    if (x > 0) {
        return x;
    }
    return 0;
}

u64 AddTwoOld(u64 x)
    requires(x < 100)
    ensures(result == old(x) + 2)
{
    x = x + 1;
    return x + 1;
}

u64 RequiresGuarded(u64 x)
    requires(x < 100)
    ensures(result <= 100)
{
    return x + 1;
}

void Driver() {
    u64 v = RequiresGuarded(42);
    u64 a = Inc(1);
    u64 b = AddTwoOld(1);
    Print(v);
    Print(a);
    Print(b);
}
"#;
        let (module, dir) = parse_ok(ok_src);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "expected all valid typed ensures to verify:\n{}",
            report.to_human("p31_ensures_ok.dk")
        );
        for subj in ["Inc", "ClampMin", "AddTwoOld", "RequiresGuarded"] {
            assert!(
                report.obligations.iter().any(|o| o.subject == subj
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Proven),
                "expected PROVEN ensures VC for {subj}:\n{}",
                report.to_human("p31_ensures_ok.dk")
            );
        }

        let bad_src = r#"
namespace Proof.P31EnsuresBad;

u64 BadInc(u64 x)
    ensures(result == x + 1)
{
    return x + 2;
}

u64 BadImp(u64 x)
    ensures(x > 0 => result >= x)
{
    return 0;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        for subj in ["BadInc", "BadImp"] {
            assert!(
                bad_report.obligations.iter().any(|o| o.subject == subj
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
                "expected FAILED ensures VC for {subj}:\n{}",
                bad_report.to_human("p31_ensures_bad.dk")
            );
        }
    }

    #[test]
    fn p31_loop_invariants_and_decreases_prove_and_refute() {
        let ok_src = r#"
namespace Proof.P31LoopsOk;

u64 CountWhile(u64 n)
    ensures(result == n)
{
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
        decreases(n - i)
    {
        i = i + 1;
    }
    return i;
}

u64 CountForRange(u64 n)
    ensures(result == n)
{
    u64 acc = 0;
    for (var i in 0..n)
        invariant(acc == i && i <= n)
        decreases(n - i)
    {
        acc = acc + 1;
    }
    return acc;
}

void LexDrain(u64 a, u64 b) {
    while (a > 0 || b > 0)
        decreases(a, b)
    {
        if (b > 0) {
            b = b - 1;
        } else {
            a = a - 1;
        }
    }
}
"#;
        let (module, dir) = parse_ok(ok_src);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "expected all valid loop invariants & decreases to verify:\n{}",
            report.to_human("p31_loops_ok.dk")
        );
        for kind in [
            "loop_invariant_entry",
            "loop_invariant_step",
            "loop_decreases_nonneg",
            "loop_decreases_step",
            "ensures",
        ] {
            assert!(
                report
                    .obligations
                    .iter()
                    .any(|o| o.kind == kind && o.status == ProofStatus::Proven),
                "expected PROVEN `{kind}` VC:\n{}",
                report.to_human("p31_loops_ok.dk")
            );
        }

        let bad_src = r#"
namespace Proof.P31LoopsBad;

u64 BrokenEntry(u64 n) {
    u64 i = 5;
    while (i < n)
        invariant(i <= n)
    {
        i = i + 1;
    }
    return i;
}

u64 BrokenStep(u64 n) {
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
    {
        i = i + 2;
    }
    return i;
}

u64 NonDecreasing(u64 n) {
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
        decreases(n - i)
    {
        i = i;
    }
    return i;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(bad_report.obligations.iter().any(|o| {
            o.subject == "BrokenEntry"
                && o.kind == "loop_invariant_entry"
                && o.status == ProofStatus::Failed
        }));
        assert!(bad_report.obligations.iter().any(|o| {
            o.subject == "BrokenStep"
                && o.kind == "loop_invariant_step"
                && o.status == ProofStatus::Failed
        }));
        assert!(bad_report.obligations.iter().any(|o| {
            o.subject == "NonDecreasing"
                && o.kind == "loop_decreases_step"
                && o.status == ProofStatus::Failed
        }));
    }

    #[test]
    fn p31_ghost_vars_blocks_and_helpers_prove_ensures() {
        let ok_src = r#"
namespace Proof.P31GhostOk;

ghost u64 Double(u64 v) {
    return v + v;
}

u64 ComputeDoubleLoop(u64 n)
    ensures(n <= 1000 => result == Double(n))
{
    if (n > 1000) {
        return 0;
    }
    u64 i = 0;
    u64 acc = 0;
    ghost u64 shadow = 0;
    while (i < n)
        invariant(i <= n && shadow == i && acc == Double(shadow) && acc <= 2000)
        decreases(n - i)
    {
        i = i + 1;
        acc = acc + 2;
        ghost {
            shadow = shadow + 1;
        }
    }
    return acc;
}
"#;
        let (module, dir) = parse_ok(ok_src);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "expected ghost local + ghost block + ghost helper to prove ensures:\n{}",
            report.to_human("p31_ghost_ok.dk")
        );
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "ComputeDoubleLoop"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Proven
            }),
            "expected PROVEN ensures(result == Double(n))"
        );
        assert!(
            !report.obligations.iter().any(|o| o.subject == "Double"
                && matches!(o.kind.as_str(), "overflow_guard" | "underflow_guard")),
            "ghost helper must not emit runtime overflow/underflow traps"
        );

        let bad_src = r#"
namespace Proof.P31GhostBad;

ghost u64 Double(u64 v) {
    return v + v;
}

u64 WrongDouble(u64 x)
    ensures(result == Double(x))
{
    return x + 1;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(bad_report.obligations.iter().any(|o| {
            o.subject == "WrongDouble" && o.kind == "ensures" && o.status == ProofStatus::Failed
        }));
    }

    #[test]
    fn p31_recursive_fn_decreases_proves_and_refutes() {
        let ok_src = r#"
namespace Proof.P31RecOk;

u64 SumDown(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 0;
    }
    return n +% SumDown(n - 1);
}

u64 Ack(u64 m, u64 n)
    decreases(m, n)
{
    if (m >= 5 || n >= 5) {
        return 0;
    }
    if (m == 0) {
        return n + 1;
    }
    if (n == 0) {
        return Ack(m - 1, 1);
    }
    return Ack(m - 1, Ack(m, n - 1));
}
"#;
        let (module, dir) = parse_ok(ok_src);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "expected recursive decreases VCs to verify:\n{}",
            report.to_human("p31_rec_ok.dk")
        );
        assert!(report.obligations.iter().any(|o| {
            o.subject == "SumDown" && o.kind == "fn_decreases" && o.status == ProofStatus::Proven
        }));
        assert_eq!(
            report
                .obligations
                .iter()
                .filter(|o| {
                    o.subject == "Ack"
                        && o.kind == "fn_decreases"
                        && o.status == ProofStatus::Proven
                })
                .count(),
            3,
            "expected all 3 recursive calls in Ack to prove fn_decreases"
        );

        let bad_src = r#"
namespace Proof.P31RecBad;

u64 BadRec(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 0;
    }
    return BadRec(n);
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(bad_report.obligations.iter().any(|o| {
            o.subject == "BadRec" && o.kind == "fn_decreases" && o.status == ProofStatus::Failed
        }));
    }

    #[test]
    fn p31_w2_c2_continue_and_break_soundness() {
        let bad_src = r#"
namespace Proof.P31W2C2Bad;

u64 Inf(u64 n) {
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
        decreases(n - i)
    {
        if (i == 0) {
            continue;
        }
        i = i + 1;
    }
    return i;
}

u64 BreakExploit(u64 n)
    ensures(result == 0)
{
    u64 i = 0;
    u64 x = 0;
    while (i < n)
        invariant(x == 0)
    {
        x = 99;
        if (i == 0) {
            break;
        }
        x = 0;
        i = i + 1;
    }
    return x;
}

u64 BreakCondExploit(u64 n)
    ensures(result == n)
{
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
    {
        if (i == 0) {
            break;
        }
        i = i + 1;
    }
    return i;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(
            bad_report.obligations.iter().any(|o| o.subject == "Inf"
                && o.kind == "loop_decreases_step"
                && o.status == ProofStatus::Failed),
            "Inf continue must fail loop_decreases_step:\n{}",
            bad_report.to_human("c2_bad.dk")
        );
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "BreakExploit"
                    && o.kind == "loop_invariant_step"
                    && o.status == ProofStatus::Failed),
            "BreakExploit must fail loop_invariant_step at break:\n{}",
            bad_report.to_human("c2_bad.dk")
        );
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "BreakExploit"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
            "BreakExploit must fail post-loop ensures:\n{}",
            bad_report.to_human("c2_bad.dk")
        );
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "BreakCondExploit"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
            "BreakCondExploit must not assume negated loop condition after break:\n{}",
            bad_report.to_human("c2_bad.dk")
        );

        let ok_src = r#"
namespace Proof.P31W2C2Ok;

u64 ForContinueOk(u64 n) {
    if (n > 1000) {
        return 0;
    }
    u64 acc = 0;
    for (u64 i = 0; i < n; i += 1)
        invariant(i <= n && acc <= i)
        decreases(n - i)
    {
        if (i == 0) {
            continue;
        }
        acc = acc + 1;
    }
    return acc;
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "for-loop continue runs step and must verify:\n{}",
            ok_report.to_human("c2_ok.dk")
        );
    }

    #[test]
    fn p31_w2_c3_ghost_underflow_cannot_forge_ensures() {
        let bad_src = r#"
namespace Proof.P31W2C3Bad;

u64 GhostUnderflowExploit()
    ensures(result == 999)
{
    ghost u8 g = 0;
    ghost g -= 1;
    return 0;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "GhostUnderflowExploit"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
            "ghost integer underflow must not create UNSAT contradiction:\n{}",
            bad_report.to_human("c3_bad.dk")
        );

        let ok_src = r#"
namespace Proof.P31W2C3Ok;

u64 GhostMathOk()
    ensures(result == 0)
{
    ghost u8 g = 0;
    ghost g -= 1;
    return 0;
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "true ensures with mathematical ghost arithmetic must verify:\n{}",
            ok_report.to_human("c3_ok.dk")
        );
    }

    #[test]
    fn p31_w2_c4_ghost_block_and_for_shadowing_soundness() {
        let bad_src = r#"
namespace Proof.P31W2C4Bad;

u64 GhostShadowExploit()
    ensures(result == 999)
{
    u64 a = 0;
    ghost {
        u64 a = 999;
    }
    return a;
}

u64 ForShadowExploit()
    ensures(result == 5)
{
    u64 i = 0;
    for (u64 i = 0; i < 5; i += 1)
        invariant(i <= 5)
        decreases(5 - i)
    {
    }
    return i;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        for subj in ["GhostShadowExploit", "ForShadowExploit"] {
            assert!(
                bad_report.obligations.iter().any(|o| o.subject == subj
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
                "{subj} must fail ensures:\n{}",
                bad_report.to_human("c4_bad.dk")
            );
        }

        let ok_src = r#"
namespace Proof.P31W2C4Ok;

u64 GhostShadowPreservesOuter()
    ensures(result == 0)
{
    u64 a = 0;
    ghost {
        u64 a = 999;
    }
    return a;
}

u64 ForShadowPreservesOuter()
    ensures(result == 0)
{
    u64 i = 0;
    for (u64 i = 0; i < 5; i += 1)
        invariant(i <= 5)
        decreases(5 - i)
    {
    }
    return i;
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "outer variable equality must survive shadowed ghost/for blocks:\n{}",
            ok_report.to_human("c4_ok.dk")
        );
    }

    #[test]
    fn p31_w2_c5_non_exhaustive_switch_does_not_bypass_ensures() {
        let bad_src = r#"
namespace Proof.P31W2C5Bad;

void SwitchBypass(u64 x)
    ensures(false)
{
    switch (x) {
        case 0: {
            return;
        }
    }
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "SwitchBypass"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
            "non-exhaustive switch must check fallthrough ensures:\n{}",
            bad_report.to_human("c5_bad.dk")
        );

        let ok_src = r#"
namespace Proof.P31W2C5Ok;

u64 SwitchExhaustive(u64 x)
    ensures(result >= 1)
{
    switch (x) {
        case 0: {
            return 1;
        }
        default: {
            return 2;
        }
    }
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "exhaustive switch with default must verify:\n{}",
            ok_report.to_human("c5_ok.dk")
        );
    }

    #[test]
    fn p31_w2_h2_smt_var_name_injective_and_ghost_col_aliasing() {
        assert_ne!(
            refinement::smt_var_name("r[a].G"),
            refinement::smt_var_name("r_a__G"),
            "smt_var_name must be strictly injective"
        );
        assert_ne!(
            refinement::smt_var_name("a_b"),
            refinement::smt_var_name("a.b"),
            "smt_var_name must separate underscore from punctuation"
        );

        let bad_src = r#"
namespace Proof.P31W2H2Alias;

[Static]
region R[16] {
    u64 Val;
    ghost u64 G;
}

u64 AliasExploit(R r, Id<R> i, Id<R> j)
    ensures(r[i].G == 10)
{
    ghost r[i].G = 10;
    ghost r[j].G = 20;
    return 0;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(
            bad_report
                .obligations
                .iter()
                .any(|o| o.subject == "AliasExploit"
                    && o.kind == "ensures"
                    && o.status == ProofStatus::Failed),
            "writing r[j].G must invalidate r[i].G:\n{}",
            bad_report.to_human("h2_alias.dk")
        );
    }

    #[test]
    fn p31_w2_h3_recursive_decreases_entry_self_and_mutual() {
        let bad_src = r#"
namespace Proof.P31W2H3Bad;

interface Counter {
    u64 BadLoop(u64 n);
}

struct CounterBox {
    u64 Tag;
}

i64 BadEntryDec(i64 x)
    decreases(x)
{
    if (x < 0) {
        return 0;
    }
    return x;
}

implement Counter for CounterBox {
    u64 BadLoop(u64 n)
        decreases(n)
    {
        if (n == 0) {
            return 0;
        }
        return self.BadLoop(n);
    }
}

u64 BadEven(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 1;
    }
    return BadOdd(n);
}

u64 BadOdd(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 0;
    }
    return BadEven(n - 1);
}

u64 HalfEven(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 1;
    }
    return HalfOdd(n - 1);
}

u64 HalfOdd(u64 n) {
    if (n == 0) {
        return 0;
    }
    return HalfEven(n - 1);
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        for subj in ["BadEntryDec", "CounterBox.BadLoop", "BadEven", "HalfEven"] {
            assert!(
                bad_report.obligations.iter().any(|o| o.subject == subj
                    && o.kind == "fn_decreases"
                    && o.status == ProofStatus::Failed),
                "expected FAILED fn_decreases for {subj}:\n{}",
                bad_report.to_human("h3_bad.dk")
            );
        }

        let ok_src = r#"
namespace Proof.P31W2H3Ok;

interface Counter {
    u64 CountDown(u64 n);
}

struct CounterBox {
    u64 Tag;
}

implement Counter for CounterBox {
    u64 CountDown(u64 n)
        decreases(n)
    {
        if (n == 0) {
            return 0;
        }
        return self.CountDown(n - 1);
    }
}

u64 Even(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 1;
    }
    return Odd(n - 1);
}

u64 Odd(u64 n)
    decreases(n)
{
    if (n == 0) {
        return 0;
    }
    return Even(n - 1);
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "self-recursive implement method and mutual recursion must verify:\n{}",
            ok_report.to_human("h3_ok.dk")
        );
    }

    #[test]
    fn p31_w2_h4_call_site_requires_pipelines_and_implement_methods() {
        let pipe_bad_src = r#"
namespace Proof.P31W2H4PipeBad;

[Static]
region Work[16] {
    u64 Val;
}

void Step(Work w, u64 x)
    requires(x > 0)
{
    return;
}

void GoodCaller(Work w) {
    Step(w, 5);
}

pipeline Run(Work w) {
    Step(w, 0);
}
"#;
        let (pipe_mod, pipe_dir) = parse_ok(pipe_bad_src);
        let pipe_report = verify_module_with_mode(
            &pipe_mod,
            &pipe_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(pipe_report.overall_status(), "FAILED");
        assert!(
            pipe_report.obligations.iter().any(|o| o.subject == "Step"
                && o.kind == "requires"
                && o.status == ProofStatus::Failed),
            "pipeline call Step(w, 0) must fail requires(x > 0):\n{}",
            pipe_report.to_human("h4_pipe_bad.dk")
        );

        let method_mismatch_src = r#"
namespace Proof.P31W2H4MethodMismatch;

interface Worker {
    void Method(u64 x);
}

struct S {
    u64 Tag;
}

implement Worker for S {
    void Method(u64 x)
        requires(x > 0)
    {
        return;
    }
}

void Method(u64 x) {
    return;
}

void Drive() {
    Method(5);
}
"#;
        let (mm_mod, mm_dir) = parse_ok(method_mismatch_src);
        let mm_report = verify_module_with_mode(
            &mm_mod,
            &mm_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(mm_report.overall_status(), "FAILED");
        assert!(
            mm_report.obligations.iter().any(|o| o.subject == "S.Method"
                && o.kind == "requires"
                && o.status == ProofStatus::Failed),
            "free function Method(5) must NOT discharge S.Method requires:\n{}",
            mm_report.to_human("h4_method_mismatch.dk")
        );

        let method_ok_src = r#"
namespace Proof.P31W2H4MethodOk;

interface Worker {
    void Method(u64 x);
}

struct S {
    u64 Tag;
}

implement Worker for S {
    void Method(u64 x)
        requires(x > 0)
    {
        return;
    }
}

void Drive(S s) {
    s.Method(5);
}
"#;
        let (ok_mod, ok_dir) = parse_ok(method_ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "s.Method(5) must discharge S.Method requires(x > 0):\n{}",
            ok_report.to_human("h4_method_ok.dk")
        );
    }

    #[test]
    fn p31_w2_m1_ensures_ok_implies_result_on_fallible_fn() {
        let ok_src = r#"
namespace Proof.P31W2M1Ok;

enum MyErr : u8 { Bad = 1 }

u64 ! MyErr SafeInc(u64 x)
    ensures(ok => result == x + 1)
{
    if (x == 0 || x >= 100) {
        return err MyErr.Bad;
    }
    return ok (x + 1);
}
"#;
        let (ok_mod, ok_dir) = parse_ok(ok_src);
        let ok_report = verify_module_with_mode(
            &ok_mod,
            &ok_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(
            ok_report.overall_status(),
            "VERIFIED",
            "ensures(ok => result == x + 1) must verify on both err and ok exits:\n{}",
            ok_report.to_human("m1_ok.dk")
        );

        let bad_src = r#"
namespace Proof.P31W2M1Bad;

enum MyErr : u8 { Bad = 1 }

u64 ! MyErr BadInc(u64 x)
    ensures(ok => result == x + 1)
{
    if (x == 0) {
        return err MyErr.Bad;
    }
    return ok (x + 2);
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
        assert!(
            bad_report.obligations.iter().any(|o| o.subject == "BadInc"
                && o.kind == "ensures"
                && o.status == ProofStatus::Failed),
            "BadInc returning ok(x + 2) must fail ensures(ok => result == x + 1):\n{}",
            bad_report.to_human("m1_bad.dk")
        );
    }

    #[test]
    fn p31_w2_l1_conservation_only_strips_ok_prefix() {
        assert_eq!(
            parse_conservation_column("ok=>a.Sum(Balance)==old(a.Sum(Balance))"),
            Some("Balance".to_string())
        );
        assert_eq!(
            parse_conservation_column("!ok=>a.Sum(Balance)==old(a.Sum(Balance))"),
            None
        );
        assert_eq!(
            parse_conservation_column("x>0=>a.Sum(Balance)==old(a.Sum(Balance))"),
            None
        );

        let bad_src = r#"
namespace Proof.P31W2L1Bad;

enum TxErr : u8 { Bad = 1 }

[Static]
region Accounts[16] {
    u64 Balance;
}

void ! TxErr BadCons(Accounts a)
    ensures(!ok => a.Sum(Balance) == old(a.Sum(Balance)))
{
    return err TxErr.Bad;
}
"#;
        let (bad_mod, bad_dir) = parse_ok(bad_src);
        let bad_report = verify_module_with_mode(
            &bad_mod,
            &bad_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        assert!(
            !bad_report
                .obligations
                .iter()
                .any(|o| o.kind == "ensures_conservation"),
            "!ok => a.Sum(...) must NOT be misclassified as ensures_conservation:\n{}",
            bad_report.to_human("l1_bad.dk")
        );
        assert_eq!(bad_report.overall_status(), "FAILED");
    }

    static PROOF_CACHE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn proof_cache_reuses_unchanged_functions_and_invalidates_edited_bodies() {
        let _guard = PROOF_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        clear_memory_cache();
        let src = r#"
namespace Proof.Cache;
u64 Id(u64 x) {
    return x;
}
u64 Also(u64 y) {
    return y;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("cache.dk"));
        let first =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(first.cache_hits, 0);
        assert!(!first.has_failures(), "{}", first.to_human("cache.dk"));

        let second =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(second.cache_hits, 2, "{}", second.to_human("cache.dk"));
        assert_eq!(second.obligations.len(), first.obligations.len());
        assert!(!second.has_failures());

        let edited = r#"
namespace Proof.Cache;
u64 Id(u64 x) {
    return x;
}
u64 Also(u64 y) {
    return y + 0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(edited, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("cache-edit.dk"));
        let third =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(third.cache_hits, 1, "{}", third.to_human("cache-edit.dk"));
        assert!(!third.has_failures(), "{}", third.to_human("cache-edit.dk"));
    }

    #[test]
    fn proof_cache_reuses_module_level_passes_for_unchanged_module() {
        let _guard = PROOF_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        clear_memory_cache();
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Proof.ModuleCache;
type NonZeroU64 = u64 where self != 0;
const NonZeroU64 DefaultDiv = 8;
u64 Id(u64 x) {
    return x;
}
claim "CACHE-01: Policy holds" {
    verify policy(Proof.ModuleCache, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("module-cache.dk"));
        let first =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(first.module_cache_hits, 0);
        assert!(
            first
                .obligations
                .iter()
                .any(|o| o.kind == "refinement_const" && o.status == ProofStatus::Proven),
            "{}",
            first.to_human("module-cache.dk")
        );
        assert!(
            first.obligations.iter().any(|o| o.kind == "policy_claim"),
            "{}",
            first.to_human("module-cache.dk")
        );

        let second =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            second.module_cache_hits,
            4,
            "{}",
            second.to_human("module-cache.dk")
        );
        assert_eq!(second.obligations.len(), first.obligations.len());
        assert!(!second.has_failures() && !second.has_unimplemented());

        let edited = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Proof.ModuleCache;
type NonZeroU64 = u64 where self != 0;
const NonZeroU64 DefaultDiv = 8;
u64 Id(u64 x) {
    return x;
}
claim "CACHE-02: Policy still holds" {
    verify policy(Proof.ModuleCache, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(edited, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("module-cache-edit.dk")
        );
        let third =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            third.module_cache_hits,
            0,
            "{}",
            third.to_human("module-cache-edit.dk")
        );
        assert!(
            third
                .obligations
                .iter()
                .any(|o| o.kind == "policy_claim" && o.description.contains("CACHE-02")),
            "{}",
            third.to_human("module-cache-edit.dk")
        );
    }

    #[test]
    fn proof_cache_reuses_crdt_lattice_checks_and_keeps_static_proof() {
        let _guard = PROOF_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        clear_memory_cache();
        let src = r#"
namespace Proof.CrdtCache;
pub lattice u64 MaxU64(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}
claim "CRDT-CACHE-01: Max join is proven" {
    verify static_proof(MaxU64);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("crdt-cache.dk"));
        let first =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            first.obligations.iter().any(|o| {
                o.subject == "MaxU64"
                    && o.kind == "crdt_idempotence"
                    && o.status == ProofStatus::Proven
            }),
            "{}",
            first.to_human("crdt-cache.dk")
        );
        assert!(
            first
                .obligations
                .iter()
                .any(|o| { o.kind == "static_proof_claim" && o.status == ProofStatus::Proven }),
            "{}",
            first.to_human("crdt-cache.dk")
        );

        let second =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            second.module_cache_hits,
            4,
            "{}",
            second.to_human("crdt-cache.dk")
        );
        assert!(
            second
                .obligations
                .iter()
                .any(|o| { o.kind == "static_proof_claim" && o.status == ProofStatus::Proven }),
            "cached CRDT checks must still prove the lattice static_proof claim:\n{}",
            second.to_human("crdt-cache.dk")
        );
        assert!(!second.has_failures() && !second.has_unimplemented());
    }

    #[test]
    fn max_solver_ms_zero_fails_closed() {
        let src = r#"
[ModulePolicy(MaxSolverMs = 0)]
namespace Proof.Fuel;
u64 Id(u64 x)
    ensures(result == x)
{
    return x;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("fuel.dk"));
        assert_eq!(dir.policy.max_solver_ms, Some(0));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.has_failures(),
            "MaxSolverMs = 0 must fail closed:\n{}",
            report.to_human("fuel.dk")
        );
        assert!(
            report.obligations.iter().any(|o| {
                o.status == ProofStatus::Failed
                    && o.counterexample
                        .as_deref()
                        .is_some_and(|cex| cex.contains("solver fuel exhausted"))
            }),
            "fuel exhaustion should be reported:\n{}",
            report.to_human("fuel.dk")
        );
    }

    #[test]
    fn max_solver_ms_generous_limit_still_proves() {
        let src = r#"
[ModulePolicy(MaxSolverMs = 5000)]
namespace Proof.FuelOk;
u64 Id(u64 x)
    ensures(result == x)
{
    return x;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("fuel-ok.dk"));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            !report.has_failures() && !report.has_unimplemented(),
            "a generous MaxSolverMs should still prove:\n{}",
            report.to_human("fuel-ok.dk")
        );
    }

    #[test]
    fn max_ulp_certifies_single_rounded_add() {
        let src = r#"
namespace Proof.UlpOk;
[MaxUlp(1)]
f64 Add(f64 x, f64 y)
    requires(x >= 1.0 && x <= 2.0 && y >= 1.0 && y <= 2.0)
{
    return x + y;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ulp-ok.dk"));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Add" && o.kind == "max_ulp" && o.status == ProofStatus::Proven
            }),
            "a single rounded add should certify `[MaxUlp(1)]`:\n{}",
            report.to_human("ulp-ok.dk")
        );
    }

    #[test]
    fn max_ulp_rejects_unbounded_or_excess_drift() {
        let unbounded = r#"
namespace Proof.UlpOpen;
[MaxUlp(1)]
f64 Add(f64 x, f64 y) {
    return x + y;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(unbounded, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ulp-open.dk"));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Add" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "unbounded inputs must fail `[MaxUlp]` closed:\n{}",
            report.to_human("ulp-open.dk")
        );

        let tight = r#"
namespace Proof.UlpTight;
[MaxUlp(0)]
f64 Add(f64 x, f64 y)
    requires(x >= 1.0 && x <= 2.0 && y >= 1.0 && y <= 2.0)
{
    return x + y;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(tight, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ulp-tight.dk"));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Add" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "a rounded add must not certify `[MaxUlp(0)]`:\n{}",
            report.to_human("ulp-tight.dk")
        );
    }

    #[test]
    fn max_ulp_certifies_call_and_bounded_loop() {
        let src = r#"
namespace Proof.UlpCallLoop;
[MaxUlp(1)]
f64 Add(f64 x, f64 y)
    requires(x >= 1.0 && x <= 2.0 && y >= 1.0 && y <= 2.0)
{
    return x + y;
}
[MaxUlp(1)]
f64 UseAdd(f64 x, f64 y)
    requires(x >= 1.0 && x <= 2.0 && y >= 1.0 && y <= 2.0)
{
    return Add(x, y);
}
[MaxUlp(2)]
f64 Acc(f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    f64 s = 0.0;
    for (var i in 0..2) {
        s = s + x;
    }
    return s;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("ulp-call-loop.dk")
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "UseAdd" && o.kind == "max_ulp" && o.status == ProofStatus::Proven
            }),
            "a call to a certified add should prove `[MaxUlp(1)]`:\n{}",
            report.to_human("ulp-call-loop.dk")
        );
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Acc" && o.kind == "max_ulp" && o.status == ProofStatus::Proven
            }),
            "a two-trip accumulation should prove `[MaxUlp(2)]`:\n{}",
            report.to_human("ulp-call-loop.dk")
        );
    }

    #[test]
    fn max_ulp_certifies_bounded_region_column_read() {
        let bounded = r#"
namespace Proof.UlpRegion;
[Monotonic]
region Samples[4] {
    f64 Value;
}
[MaxUlp(1)]
f64 ReadAdd(in Samples samples, Id<Samples> id)
    requires(samples.Value >= 1.0 && samples.Value <= 2.0)
{
    return samples[id].Value + 1.0;
}
[MaxUlp(1)]
f64 StoreAdd(Samples samples, Id<Samples> id, f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    samples[id].Value = x;
    return samples[id].Value + 1.0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bounded, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ulp-region.dk"));
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "ReadAdd" && o.kind == "max_ulp" && o.status == ProofStatus::Proven
            }),
            "a bounded region-column read should prove `[MaxUlp(1)]`:\n{}",
            report.to_human("ulp-region.dk")
        );
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "StoreAdd" && o.kind == "max_ulp" && o.status == ProofStatus::Proven
            }),
            "a write followed by a read of the same region slot should prove `[MaxUlp(1)]`:\n{}",
            report.to_human("ulp-region.dk")
        );

        let unbounded = r#"
namespace Proof.UlpRegionOpen;
[Monotonic]
region Samples[4] {
    f64 Value;
}
[MaxUlp(1)]
f64 ReadAdd(in Samples samples, Id<Samples> id) {
    return samples[id].Value + 1.0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(unbounded, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("ulp-region-open.dk")
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "ReadAdd" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "an unbounded region-column read must fail `[MaxUlp]` closed:\n{}",
            report.to_human("ulp-region-open.dk")
        );
    }

    #[test]
    fn ssa_wp_routes_through_external_z3_and_auto_z3_even_when_tier0_discharged() {
        let src = r#"
namespace Proof.SsaWpZ3Parity;

u64 SafeMulDiv(u64 price, u64 qty) {
    if (qty == 0 || price > u64.MaxValue / qty) {
        return 0;
    }
    return (price * qty) / 2;
}
"#;
        let (module, dir) = parse_ok(src);

        let queries = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
        let queries_cl = std::rc::Rc::clone(&queries);
        let prove_runner = move |smt: &str| {
            queries_cl.borrow_mut().push(smt.to_string());
            Some((true, None))
        };
        let z3_rep = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            Some(&prove_runner),
        );
        assert_eq!(z3_rep.overall_status(), "VERIFIED");
        assert!(
            !queries.borrow().is_empty(),
            "external Z3 callback must receive SSA WP queries even when tier0_discharged"
        );
        assert!(
            z3_rep
                .obligations
                .iter()
                .all(|o| o.solver == "z3_smtlib2" && o.status == ProofStatus::Proven),
            "every SSA WP obligation under `--solver=z3` must use `z3_smtlib2`:\n{}",
            z3_rep.to_human("z3_ssa.dk")
        );

        let missing_rep = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Z3,
            VerifyMode::Release,
            None,
        );
        assert!(
            missing_rep.obligations.iter().all(|o| {
                o.solver == "z3_missing" && o.status == ProofStatus::Unimplemented
            }),
            "Z3Missing on SSA WP VCs must emit Unimplemented (`z3_missing`), never fallback to builtin:\n{}",
            missing_rep.to_human("z3_missing_ssa.dk")
        );

        let auto_calls = std::rc::Rc::new(Cell::new(0usize));
        let auto_calls_cl = std::rc::Rc::clone(&auto_calls);
        let auto_runner = move |_: &str| {
            auto_calls_cl.set(auto_calls_cl.get() + 1);
            Some((true, None))
        };
        let auto_z3_rep = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Auto,
            VerifyMode::Release,
            Some(&auto_runner),
        );
        assert!(
            auto_calls.get() > 0,
            "AutoZ3 must try Z3 first on SSA WP VCs"
        );
        assert!(auto_z3_rep
            .obligations
            .iter()
            .all(|o| o.solver == "z3_smtlib2" && o.status == ProofStatus::Proven));

        let failing_runner = |_: &str| None;
        let auto_fb_rep = verify_module_with_external_solver(
            &module,
            &dir,
            SolverBackend::Auto,
            VerifyMode::Release,
            Some(&failing_runner),
        );
        assert_eq!(auto_fb_rep.overall_status(), "VERIFIED");
        assert!(auto_fb_rep
            .obligations
            .iter()
            .all(|o| o.solver == "dekker_smt_builtin" && o.status == ProofStatus::Proven));
    }

    #[test]
    fn ssa_wp_dedup_preserves_unrelated_failed_p31_underflow_obligations() {
        let src = r#"
namespace Proof.SsaDedupSpan;

region Accounts[8] {
    u64 Balance;
}

u64 MixedSub(Accounts a, Id<Accounts> id, u64 amt) {
    if (!a.TryGet(id, out var cur)) {
        return 0;
    }
    cur.Balance -= amt;
    u64 localOk = 10;
    localOk -= 1;
    return localOk;
}
"#;
        let (module, dir) = parse_ok(src);
        let rep =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert_eq!(
            rep.overall_status(),
            "FAILED",
            "proving `local_ok -= 1` must NEVER erase the failed `cur.Balance -= amt` guard:\n{}",
            rep.to_human("ssa_dedup_span.dk")
        );
        assert!(
            rep.obligations.iter().any(|o| {
                o.subject == "MixedSub"
                    && o.kind == "underflow_guard"
                    && o.status == ProofStatus::Failed
            }),
            "expected Failed underflow_guard on `cur.Balance -= amt`:\n{}",
            rep.to_human("ssa_dedup_span.dk")
        );
    }

    #[test]
    fn proof_cache_invalidates_claims_when_max_solver_ms_changes() {
        let _guard = PROOF_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let src = r#"
[ModulePolicy(Deterministic = true)]
namespace Proof.ClaimsCachePolicy;

u64 Id(u64 x)
    ensures(result == x)
{
    return x;
}

claim "CL-01: Id is formally proven" {
    verify static_proof(Id);
}
"#;
        let (module, mut dir) = parse_ok(src);
        dir.policy.max_solver_ms = Some(5000);
        let ok_rep =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            ok_rep
                .obligations
                .iter()
                .any(|o| { o.kind == "static_proof_claim" && o.status == ProofStatus::Proven }),
            "{}",
            ok_rep.to_human("claims_ok.dk")
        );

        dir.policy.max_solver_ms = Some(0);
        let zero_rep =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            zero_rep.obligations.iter().any(|o| {
                o.kind == "static_proof_claim" && o.status == ProofStatus::Failed
            }),
            "changing MaxSolverMs to 0 must invalidate cached claims pass and fail static_proof:\n{}",
            zero_rep.to_human("claims_zero.dk")
        );
    }
}

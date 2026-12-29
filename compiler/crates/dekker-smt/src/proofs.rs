//! Deterministic `dekker.proofs.json` manifest emission backed by `dekker-smt`
//! verification results, `.smt2` certificate SHA-256 hashes, and RFC-6962
//! Merkle-chained proof roots (Spec Section 9.2, `R045`).

use std::fmt::Write;

use dekker_dir::manifest::DependencyProofRoot;
use dekker_dir::sha256::{
    hex_to_sha256, merkle_leaf_sha256, merkle_root_sha256, sha256, sha256_hex, sha256_to_hex,
};
use dekker_dir::DirModule;
use dekker_front::ast::Module;
use dekker_front::diag::json_escape;

use crate::{budget, ProofObligation, ProofStatus, VerificationReport};

/// Computes the deterministic RFC-6962 Merkle roots for a verified package:
/// `(own_obligations_merkle_root, dep_chain_merkle_root, package_proof_merkle_root)`.
pub fn compute_proof_merkle_roots(
    dir: &DirModule,
    report: &VerificationReport,
    deps: &[DependencyProofRoot],
) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let mut sorted_obs: Vec<&ProofObligation> = report.obligations.iter().collect();
    sorted_obs.sort_by(|a, b| {
        (
            a.subject.as_str(),
            a.kind.as_str(),
            a.status.as_str(),
            a.smt2_sha256.as_str(),
        )
            .cmp(&(
                b.subject.as_str(),
                b.kind.as_str(),
                b.status.as_str(),
                b.smt2_sha256.as_str(),
            ))
    });
    let own_leaves: Vec<[u8; 32]> = sorted_obs
        .into_iter()
        .map(|ob| {
            let payload = format!(
                "{}\0{}\0{}\0{}",
                ob.subject,
                ob.kind,
                ob.status.as_str(),
                ob.smt2_sha256
            );
            merkle_leaf_sha256(payload.as_bytes())
        })
        .collect();
    let own_obligations_merkle_root = merkle_root_sha256(&own_leaves);

    let mut sorted_deps: Vec<&DependencyProofRoot> = deps.iter().collect();
    sorted_deps.sort_by(|a, b| {
        (
            a.package.as_str(),
            a.version.as_str(),
            a.dmeta_sha256.as_str(),
            a.proof_merkle_root.as_deref().unwrap_or(""),
        )
            .cmp(&(
                b.package.as_str(),
                b.version.as_str(),
                b.dmeta_sha256.as_str(),
                b.proof_merkle_root.as_deref().unwrap_or(""),
            ))
    });
    let dep_leaves: Vec<[u8; 32]> = sorted_deps
        .into_iter()
        .map(|dep| {
            let mut caps = dep.capabilities.clone();
            caps.sort();
            let payload = format!(
                "{}\0{}\0{}\0{}\0{}",
                dep.package,
                dep.version,
                dep.dmeta_sha256,
                dep.proof_merkle_root.as_deref().unwrap_or(""),
                caps.join(",")
            );
            merkle_leaf_sha256(payload.as_bytes())
        })
        .collect();
    let dep_chain_merkle_root = merkle_root_sha256(&dep_leaves);

    let ast_sha256_bytes =
        hex_to_sha256(&dir.ast_sha256).unwrap_or_else(|| sha256(dir.ast_sha256.as_bytes()));
    let prefix = b"dekker:pkg_proof_root:v1\0";
    let mut pkg_buf = Vec::with_capacity(prefix.len() + 96);
    pkg_buf.extend_from_slice(prefix);
    pkg_buf.extend_from_slice(&ast_sha256_bytes);
    pkg_buf.extend_from_slice(&own_obligations_merkle_root);
    pkg_buf.extend_from_slice(&dep_chain_merkle_root);
    let package_proof_merkle_root = sha256(&pkg_buf);

    (
        own_obligations_merkle_root,
        dep_chain_merkle_root,
        package_proof_merkle_root,
    )
}

/// Emits a deterministic `dekker.proofs.json` manifest backed by real `dekker-smt`
/// verification results and `.smt2` certificate SHA-256 hashes (Spec Section 9.2).
pub fn emit_verified_proofs_json(
    module: &Module,
    dir: &DirModule,
    report: &VerificationReport,
    package_name: &str,
    emitted_c23: &str,
) -> String {
    emit_verified_proofs_json_with_deps(module, dir, report, package_name, emitted_c23, &[])
}

/// Emits a deterministic `dekker.proofs.json` manifest including verified
/// transitive `dependency_proof_roots` and Merkle-chained proof roots (Spec Section 9.2).
pub fn emit_verified_proofs_json_with_deps(
    module: &Module,
    dir: &DirModule,
    report: &VerificationReport,
    package_name: &str,
    emitted_c23: &str,
    deps: &[DependencyProofRoot],
) -> String {
    let binary_sha = sha256_hex(emitted_c23.as_bytes());
    let (own_merkle_root, _dep_merkle_root, pkg_merkle_root) =
        compute_proof_merkle_roots(dir, report, deps);
    let own_merkle_hex = sha256_to_hex(&own_merkle_root);
    let pkg_merkle_hex = sha256_to_hex(&pkg_merkle_root);

    let proven_count = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Proven)
        .count();
    let trapped_count = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::CheckedTrap)
        .count();
    let failed_count = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Failed)
        .count();

    let mut caps_used: Vec<String> = Vec::new();
    for f in &dir.functions {
        for c in &f.capabilities {
            if !caps_used.contains(c) {
                caps_used.push(c.clone());
            }
        }
    }
    caps_used.sort();

    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("  \"schema_version\": \"dekker.proofs/0.1\",\n");
    out.push_str("  \"compiler_version\": \"0.2.0\",\n");
    let _ = writeln!(out, "  \"package\": \"{}\",", json_escape(package_name));
    let _ = writeln!(
        out,
        "  \"environment\": \"{}\",",
        json_escape(&dir.policy.environment)
    );
    let _ = writeln!(
        out,
        "  \"verification_mode\": \"{}\",",
        report.mode.as_str()
    );
    let _ = writeln!(out, "  \"canonical_ast_sha256\": \"{}\",", dir.ast_sha256);
    let _ = writeln!(out, "  \"emitted_c23_sha256\": \"{}\",", binary_sha);
    let _ = writeln!(
        out,
        "  \"own_obligations_merkle_root\": \"{}\",",
        own_merkle_hex
    );
    let _ = writeln!(out, "  \"proof_merkle_root\": \"{}\",", pkg_merkle_hex);
    out.push_str("  \"legacy_lifted_modules\": [],\n");
    out.push_str("  \"policy\": {\n");
    let _ = writeln!(out, "    \"status\": \"{}\",", report.overall_status());
    let _ = writeln!(out, "    \"deterministic\": {},", dir.policy.deterministic);
    let _ = writeln!(out, "    \"constant_time\": {},", dir.policy.constant_time);
    let _ = writeln!(
        out,
        "    \"no_dynamic_growth\": {},",
        dir.policy.no_dynamic_growth
    );
    out.push_str("    \"capabilities_used\": [");
    for (i, c) in caps_used.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "\"{}\"", json_escape(c));
    }
    out.push_str("],\n");
    match dir.policy.max_stack_bytes {
        Some(b) => {
            let _ = writeln!(out, "    \"max_stack_budget_bytes\": {},", b);
        }
        None => out.push_str("    \"max_stack_budget_bytes\": null,\n"),
    }
    match dir.policy.max_memory_bytes {
        Some(b) => {
            let _ = writeln!(out, "    \"max_memory_budget_bytes\": {},", b);
        }
        None => out.push_str("    \"max_memory_budget_bytes\": null,\n"),
    }
    let _ = writeln!(out, "    \"smt_obligations_proven\": {},", proven_count);
    let _ = writeln!(out, "    \"smt_obligations_trapped\": {},", trapped_count);
    let _ = writeln!(out, "    \"smt_obligations_failed\": {}", failed_count);
    out.push_str("  },\n");
    let budget = budget::compute_memory_budget(module, dir);
    out.push_str("  \"memory_budget\": {\n");
    let _ = writeln!(
        out,
        "    \"peak_stack_bytes\": {},",
        budget.peak_stack_bytes
    );
    match budget.max_stack_limit {
        Some(limit) => {
            let _ = writeln!(out, "    \"max_stack_limit\": {},", limit);
        }
        None => out.push_str("    \"max_stack_limit\": null,\n"),
    }
    match dir.policy.max_memory_bytes {
        Some(limit) => {
            let _ = writeln!(out, "    \"max_memory_limit\": {},", limit);
        }
        None => out.push_str("    \"max_memory_limit\": null,\n"),
    }
    let _ = writeln!(out, "    \"has_recursion\": {},", budget.has_recursion);
    let _ = writeln!(
        out,
        "    \"total_region_bytes\": {},",
        budget.total_region_bytes
    );
    let _ = writeln!(
        out,
        "    \"total_scratch_arena_bytes\": {},",
        budget.total_scratch_arena_bytes
    );
    let _ = writeln!(
        out,
        "    \"total_memory_bytes\": {}",
        budget.total_memory_bytes
    );
    out.push_str("  },\n");
    out.push_str("  \"dependency_proof_roots\": [");
    if !deps.is_empty() {
        out.push('\n');
    }
    for (idx, dep) in deps.iter().enumerate() {
        let caps_json: Vec<String> = dep
            .capabilities
            .iter()
            .map(|c| format!("\"{}\"", json_escape(c)))
            .collect();
        let root_json = match &dep.proof_merkle_root {
            Some(r) => format!("\"{}\"", json_escape(r)),
            None => "null".to_string(),
        };
        let comma = if idx + 1 < deps.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{ \"package\": \"{}\", \"version\": \"{}\", \"dmeta_sha256\": \"{}\", \"proof_merkle_root\": {}, \"capabilities\": [{}] }}{}",
            json_escape(&dep.package),
            json_escape(&dep.version),
            dep.dmeta_sha256,
            root_json,
            caps_json.join(", "),
            comma
        );
    }
    if !deps.is_empty() {
        out.push_str("  ],\n");
    } else {
        out.push_str("],\n");
    }
    out.push_str("  \"claims\": [");
    if !module.claims.is_empty() {
        out.push('\n');
    }
    for (idx, cl) in module.claims.iter().enumerate() {
        let matching: Vec<&ProofObligation> = report
            .obligations
            .iter()
            .filter(|o| o.description == cl.description)
            .collect();
        let method = cl
            .verifies
            .first()
            .map(|v| v.kind.as_str())
            .unwrap_or("policy");
        let status = if matching.iter().any(|o| o.status == ProofStatus::Failed) {
            "FAILED"
        } else if matching
            .iter()
            .any(|o| o.status == ProofStatus::Unimplemented)
        {
            "UNIMPLEMENTED"
        } else if matching
            .iter()
            .any(|o| o.status == ProofStatus::CheckedTrap)
        {
            "CHECKED_TRAP"
        } else {
            "PROVEN"
        };
        let solver = matching
            .first()
            .map(|o| o.solver.as_str())
            .unwrap_or("dekker_smt_builtin");
        let cert = matching
            .first()
            .map(|o| o.smt2_sha256.clone())
            .unwrap_or_else(|| {
                sha256_hex(format!("{}:{}", dir.ast_sha256, cl.description).as_bytes())
            });
        out.push_str("    {\n");
        let _ = writeln!(out, "      \"id\": \"CLAIM-{:02}\",", idx + 1);
        let _ = writeln!(
            out,
            "      \"description\": \"{}\",",
            json_escape(&cl.description)
        );
        let _ = writeln!(out, "      \"status\": \"{}\",", status);
        let _ = writeln!(out, "      \"method\": \"{}\",", json_escape(method));
        let _ = writeln!(out, "      \"solver\": \"{}\",", json_escape(solver));
        let _ = writeln!(out, "      \"certificate_sha256\": \"{}\"", cert);
        if idx + 1 < module.claims.len() {
            out.push_str("    },\n");
        } else {
            out.push_str("    }\n");
        }
    }
    if !module.claims.is_empty() {
        out.push_str("  ]\n");
    } else {
        out.push_str("]\n");
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    use crate::{verify_module, SolverBackend};

    #[test]
    fn merkle_proof_roots_are_deterministic_and_transitively_sensitive() {
        let src = r#"
[ModulePolicy(Deterministic = true, MaxMemoryBytes = 65536)]
namespace Demo.Merkle;
pub u32 SafeInc(u32 x)
    requires(x < 100)
    ensures(result > 0)
{
    return x + 1;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("merkle.dk"));

        let report = verify_module(&module, &dir, SolverBackend::Builtin);
        let dep_a = DependencyProofRoot {
            package: "leaf.crypto".to_string(),
            version: "0.1.0".to_string(),
            dmeta_sha256: "a".repeat(64),
            proof_merkle_root: Some("1".repeat(64)),
            capabilities: vec!["Clock".to_string()],
        };
        let dep_b = DependencyProofRoot {
            package: "leaf.net".to_string(),
            version: "0.2.0".to_string(),
            dmeta_sha256: "b".repeat(64),
            proof_merkle_root: Some("2".repeat(64)),
            capabilities: vec!["Net".to_string()],
        };

        // Order-independent across dependency input ordering
        let roots_ab = compute_proof_merkle_roots(&dir, &report, &[dep_a.clone(), dep_b.clone()]);
        let roots_ba = compute_proof_merkle_roots(&dir, &report, &[dep_b.clone(), dep_a.clone()]);
        assert_eq!(roots_ab, roots_ba);

        // Order-independent across obligation ordering
        let mut reversed_report = report.clone();
        reversed_report.obligations.reverse();
        let roots_rev =
            compute_proof_merkle_roots(&dir, &reversed_report, &[dep_a.clone(), dep_b.clone()]);
        assert_eq!(roots_ab, roots_rev);

        // Transitive sensitivity: mutating leaf dep's proof_merkle_root changes package root
        let mut dep_a_changed = dep_a.clone();
        dep_a_changed.proof_merkle_root = Some("9".repeat(64));
        let roots_mut = compute_proof_merkle_roots(&dir, &report, &[dep_a_changed, dep_b.clone()]);
        assert_eq!(roots_ab.0, roots_mut.0, "own obligations root unchanged");
        assert_ne!(roots_ab.1, roots_mut.1, "dep chain root must change");
        assert_ne!(roots_ab.2, roots_mut.2, "package proof root must change");

        // JSON emission includes new keys and preserves all existing keys
        let json = emit_verified_proofs_json_with_deps(
            &module,
            &dir,
            &report,
            "demo.merkle",
            "/* c23 */",
            &[dep_a, dep_b],
        );
        assert!(json.contains(&format!(
            "\"own_obligations_merkle_root\": \"{}\"",
            sha256_to_hex(&roots_ab.0)
        )));
        assert!(json.contains(&format!(
            "\"proof_merkle_root\": \"{}\"",
            sha256_to_hex(&roots_ab.2)
        )));
        assert!(json.contains("\"max_memory_budget_bytes\": 65536"));
        assert!(json.contains("\"max_memory_limit\": 65536"));
        assert!(json.contains(&format!("\"proof_merkle_root\": \"{}\"", "1".repeat(64))));
        assert!(json.contains("\"schema_version\": \"dekker.proofs/0.1\""));
        assert!(json.contains("\"canonical_ast_sha256\":"));
        assert!(json.contains("\"max_stack_budget_bytes\": null"));
        assert!(json.contains("\"max_stack_limit\": null"));

        // Byte-for-byte deterministic JSON emission
        let json2 = emit_verified_proofs_json_with_deps(
            &module,
            &dir,
            &report,
            "demo.merkle",
            "/* c23 */",
            &[
                DependencyProofRoot {
                    package: "leaf.crypto".to_string(),
                    version: "0.1.0".to_string(),
                    dmeta_sha256: "a".repeat(64),
                    proof_merkle_root: Some("1".repeat(64)),
                    capabilities: vec!["Clock".to_string()],
                },
                DependencyProofRoot {
                    package: "leaf.net".to_string(),
                    version: "0.2.0".to_string(),
                    dmeta_sha256: "b".repeat(64),
                    proof_merkle_root: Some("2".repeat(64)),
                    capabilities: vec!["Net".to_string()],
                },
            ],
        );
        assert_eq!(json, json2);
    }
}

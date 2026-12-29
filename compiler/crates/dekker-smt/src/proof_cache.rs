#![forbid(unsafe_code)]

//! AST-hash-keyed incremental proof cache (`C5`).
//!
//! A function proof is reused when its declaration hash, the module proof
//! interface hash, the verify mode, and the solver backend all match a prior
//! result. Cache files live outside the source tree in a user-scoped directory
//! and are written via temp-file + atomic rename.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use dekker_dir::sha256::sha256_hex;
use dekker_dir::{canonical_fn_decl_sha256, canonical_proof_interface_sha256, DirModule};
use dekker_front::ast::{FnDecl, Module};

use crate::{ProofObligation, ProofStatus, SolverBackend, VerifyMode};

const CACHE_VERSION: &str = "dekker-proof-cache-v2";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct ProofCacheState {
    entries: BTreeMap<String, Vec<ProofObligation>>,
    disk_dir: Option<PathBuf>,
    loaded_disk: bool,
}

fn state() -> &'static Mutex<ProofCacheState> {
    static STATE: OnceLock<Mutex<ProofCacheState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ProofCacheState::default()))
}

fn lock_state() -> std::sync::MutexGuard<'static, ProofCacheState> {
    state().lock().unwrap_or_else(|poison| poison.into_inner())
}

pub(crate) fn default_cache_dir() -> PathBuf {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .or_else(|_| std::env::var("LOGNAME"))
        .or_else(|_| std::env::var("UID"))
        .or_else(|_| std::env::var("USERPROFILE"))
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| "anonymous".to_string());
    user_scoped_cache_dir(&std::env::temp_dir(), &user)
}

fn user_scoped_cache_dir(base_temp: &Path, user_id: &str) -> PathBuf {
    let hash = sha256_hex(user_id.as_bytes());
    base_temp.join(format!("dekker-proof-cache-{}", &hash[..16]))
}

/// Enables the on-disk proof cache under a user-scoped process temp subdirectory.
pub fn enable_default_disk_cache() {
    let dir = default_cache_dir();
    let mut guard = lock_state();
    guard.disk_dir = Some(dir);
    guard.loaded_disk = false;
}

/// Drops in-memory cache entries. Disk files are left in place.
pub fn clear_memory_cache() {
    let mut guard = lock_state();
    guard.entries.clear();
}

pub fn function_cache_key(
    module: &Module,
    dir: &DirModule,
    func: &FnDecl,
    subject: &str,
    backend: SolverBackend,
    mode: VerifyMode,
    solver_mode: &str,
) -> String {
    let mut material = String::new();
    material.push_str(CACHE_VERSION);
    material.push('\n');
    material.push_str(mode.as_str());
    material.push('\n');
    material.push_str(match backend {
        SolverBackend::Auto => "auto",
        SolverBackend::Builtin => "builtin",
        SolverBackend::Z3 => "z3",
    });
    material.push('\n');
    material.push_str(solver_mode);
    material.push('\n');
    material.push_str(&canonical_proof_interface_sha256(module, dir));
    material.push('\n');
    material.push_str(subject);
    material.push('\n');
    material.push_str(if dekker_dir::dmeta::is_dmeta_verified_extern(func) {
        "dmeta_verified_extern=1\n"
    } else {
        "dmeta_verified_extern=0\n"
    });
    material.push_str(&canonical_fn_decl_sha256(module, func));
    sha256_hex(material.as_bytes())
}

/// Cache key for a module-level pass. Incorporates both the module AST hash and
/// `canonical_proof_interface_sha256` (which covers `dir.policy`, including
/// `MaxSolverMs`), plus `fn_proven` for `"claims"` passes so function proof
/// changes always invalidate `static_proof(...)` claims.
pub fn module_pass_cache_key(
    module: &Module,
    dir: &DirModule,
    pass: &str,
    backend: SolverBackend,
    mode: VerifyMode,
    solver_mode: &str,
    fn_proven: Option<&BTreeMap<String, bool>>,
) -> String {
    let mut material = String::new();
    material.push_str(CACHE_VERSION);
    material.push('\n');
    material.push_str("module-pass\n");
    material.push_str(pass);
    material.push('\n');
    material.push_str(mode.as_str());
    material.push('\n');
    material.push_str(match backend {
        SolverBackend::Auto => "auto",
        SolverBackend::Builtin => "builtin",
        SolverBackend::Z3 => "z3",
    });
    material.push('\n');
    material.push_str(solver_mode);
    material.push('\n');
    material.push_str(&dir.ast_sha256);
    material.push('\n');
    material.push_str(&canonical_proof_interface_sha256(module, dir));
    material.push('\n');
    if pass == "silicon" {
        material.push_str(&silicon_fingerprint(dir));
        material.push('\n');
    }
    if let Some(proven_map) = fn_proven {
        material.push_str(&fn_proven_fingerprint(proven_map));
        material.push('\n');
    }
    sha256_hex(material.as_bytes())
}

fn fn_proven_fingerprint(fn_proven: &BTreeMap<String, bool>) -> String {
    let mut buf = String::new();
    for (name, &proven) in fn_proven {
        buf.push_str(&name.len().to_string());
        buf.push(':');
        buf.push_str(name);
        buf.push('=');
        buf.push(if proven { '1' } else { '0' });
        buf.push('\n');
    }
    sha256_hex(buf.as_bytes())
}

fn silicon_fingerprint(dir: &DirModule) -> String {
    let mut out = String::new();
    for pipe in &dir.pipelines {
        out.push_str(&pipe.name);
        out.push('\n');
        for group in &pipe.overlay_groups {
            out.push_str(&format!(
                "g{}:{}:{}\n",
                group.group_id, group.shared_bytes, group.saved_bytes
            ));
            for (region, column, first, last, bytes) in &group.members {
                out.push_str(&format!("{region}.{column}:{first}:{last}:{bytes}\n"));
            }
        }
    }
    for mig in &dir.migrations {
        out.push_str(&format!(
            "migrate:{}:{}:{}\n",
            mig.from_region, mig.to_region, mig.ast_index
        ));
    }
    out
}

pub fn lookup(key: &str) -> Option<Vec<ProofObligation>> {
    let mut guard = lock_state();
    load_disk_locked(&mut guard);
    guard.entries.get(key).cloned()
}

pub fn store(key: String, obligations: &[ProofObligation]) {
    let disk_dir = {
        let mut guard = lock_state();
        load_disk_locked(&mut guard);
        guard.entries.insert(key.clone(), obligations.to_vec());
        guard.disk_dir.clone()
    };
    if let Some(dir) = disk_dir {
        write_cache_file_atomic(&dir, &key, obligations);
    }
}

fn write_cache_file_atomic(dir: &Path, key: &str, obligations: &[ProofObligation]) {
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{key}.{pid}.{seq}.tmp"));
    let final_path = dir.join(format!("{key}.cache"));
    let encoded = encode_obligations(obligations);
    if fs::write(&tmp_path, encoded).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return;
    }
    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
}

pub fn replay(obligations: &mut Vec<ProofObligation>, cached: Vec<ProofObligation>) {
    for mut ob in cached {
        ob.id = format!("SMT-{:02}", obligations.len() + 1);
        obligations.push(ob);
    }
}

fn load_disk_locked(guard: &mut ProofCacheState) {
    if guard.loaded_disk {
        return;
    }
    guard.loaded_disk = true;
    let Some(dir) = guard.disk_dir.clone() else {
        return;
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cache") {
            continue;
        }
        let Some(key) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(obligations) = decode_obligations(&text) {
            guard.entries.entry(key.to_string()).or_insert(obligations);
        }
    }
}

fn encode_obligations(obligations: &[ProofObligation]) -> String {
    let mut out = String::new();
    out.push_str(CACHE_VERSION);
    out.push('\n');
    out.push_str(&obligations.len().to_string());
    out.push('\n');
    for ob in obligations {
        push_field(&mut out, &ob.subject);
        push_field(&mut out, &ob.kind);
        push_field(&mut out, &ob.description);
        push_field(&mut out, &ob.smt2_script);
        push_field(&mut out, ob.status.as_str());
        push_field(&mut out, &ob.solver);
        push_field(&mut out, ob.counterexample.as_deref().unwrap_or(""));
        push_field(
            &mut out,
            if ob.counterexample.is_some() {
                "1"
            } else {
                "0"
            },
        );
    }
    out
}

fn decode_obligations(text: &str) -> Option<Vec<ProofObligation>> {
    let mut rest = text;
    let version = take_line(&mut rest)?;
    if version != CACHE_VERSION {
        return None;
    }
    let count: usize = take_line(&mut rest)?.parse().ok()?;
    let mut obligations = Vec::with_capacity(count);
    for _ in 0..count {
        let subject = take_field(&mut rest)?;
        let kind = take_field(&mut rest)?;
        let description = take_field(&mut rest)?;
        let smt2_script = take_field(&mut rest)?;
        let status = parse_status(&take_field(&mut rest)?)?;
        let solver = take_field(&mut rest)?;
        let cex = take_field(&mut rest)?;
        let has_cex = take_field(&mut rest)?;
        let smt2_sha256 = sha256_hex(smt2_script.as_bytes());
        obligations.push(ProofObligation {
            id: String::new(),
            subject,
            kind,
            description,
            smt2_script,
            smt2_sha256,
            status,
            solver,
            counterexample: if has_cex == "1" { Some(cex) } else { None },
        });
    }
    Some(obligations)
}

fn take_line<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let nl = rest.find('\n')?;
    let line = &rest[..nl];
    *rest = &rest[nl + 1..];
    Some(line)
}

fn push_field(out: &mut String, value: &str) {
    out.push_str(&value.len().to_string());
    out.push('\n');
    out.push_str(value);
    out.push('\n');
}

fn take_field(rest: &mut &str) -> Option<String> {
    let nl = rest.find('\n')?;
    let len: usize = rest[..nl].parse().ok()?;
    let start = nl + 1;
    let end = start.checked_add(len)?;
    if rest.len() < end + 1 || rest.as_bytes().get(end) != Some(&b'\n') {
        return None;
    }
    let value = rest[start..end].to_string();
    *rest = &rest[end + 1..];
    Some(value)
}

fn parse_status(text: &str) -> Option<ProofStatus> {
    match text {
        "PROVEN" => Some(ProofStatus::Proven),
        "CHECKED_TRAP" => Some(ProofStatus::CheckedTrap),
        "FAILED" => Some(ProofStatus::Failed),
        "UNIMPLEMENTED" => Some(ProofStatus::Unimplemented),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    #[test]
    fn cache_round_trip_preserves_multiline_smt_scripts() {
        let obligations = vec![ProofObligation {
            id: "SMT-01".to_string(),
            subject: "Id".to_string(),
            kind: "ensures".to_string(),
            description: "result == x".to_string(),
            smt2_script: "(set-logic QF_LIA)\n(check-sat)\n".to_string(),
            smt2_sha256: String::new(),
            status: ProofStatus::Proven,
            solver: "dekker_smt_builtin".to_string(),
            counterexample: None,
        }];
        let encoded = encode_obligations(&obligations);
        let decoded = decode_obligations(&encoded).expect("cache text should decode");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].smt2_script, obligations[0].smt2_script);
        assert_eq!(decoded[0].status, ProofStatus::Proven);
    }

    #[test]
    fn module_pass_cache_key_invalidates_on_max_solver_ms_and_fn_proven_change() {
        let src = r#"
[ModulePolicy(Deterministic = true)]
namespace Proof.CacheKeyPolicy;
u64 Id(u64 x) { return x; }
claim "C-01: Id proven" {
    verify static_proof(Id);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let mut dir_a = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors());
        let mut dir_b = dir_a.clone();
        dir_a.policy.max_solver_ms = Some(5000);
        dir_b.policy.max_solver_ms = Some(0);

        let mut proven_true = BTreeMap::new();
        proven_true.insert("Id".to_string(), true);
        let mut proven_false = BTreeMap::new();
        proven_false.insert("Id".to_string(), false);

        let key_ms_5000 = module_pass_cache_key(
            &module,
            &dir_a,
            "claims",
            SolverBackend::Builtin,
            VerifyMode::Release,
            "builtin",
            Some(&proven_true),
        );
        let key_ms_0 = module_pass_cache_key(
            &module,
            &dir_b,
            "claims",
            SolverBackend::Builtin,
            VerifyMode::Release,
            "builtin",
            Some(&proven_true),
        );
        assert_ne!(
            key_ms_5000, key_ms_0,
            "changing MaxSolverMs must invalidate module pass cache key"
        );

        let key_proven_false = module_pass_cache_key(
            &module,
            &dir_a,
            "claims",
            SolverBackend::Builtin,
            VerifyMode::Release,
            "builtin",
            Some(&proven_false),
        );
        assert_ne!(
            key_ms_5000, key_proven_false,
            "changing fn_proven must invalidate claims pass cache key"
        );
    }

    #[test]
    fn user_scoped_cache_dir_and_atomic_write_leave_no_tmp_files() {
        let base = std::env::temp_dir();
        let dir_alice = user_scoped_cache_dir(&base, "alice");
        let dir_bob = user_scoped_cache_dir(&base, "bob");
        assert_ne!(dir_alice, dir_bob);
        assert!(dir_alice
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("dekker-proof-cache-")));

        let test_dir = base.join(format!(
            "dekker-proof-cache-test-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let obligations = vec![ProofObligation {
            id: "SMT-01".to_string(),
            subject: "AtomicFn".to_string(),
            kind: "ensures".to_string(),
            description: "result == 1".to_string(),
            smt2_script: "(set-logic QF_LIA)\n(assert false)\n(check-sat)\n".to_string(),
            smt2_sha256: String::new(),
            status: ProofStatus::Proven,
            solver: "dekker_smt_builtin".to_string(),
            counterexample: None,
        }];
        write_cache_file_atomic(&test_dir, "testkey", &obligations);
        let cache_file = test_dir.join("testkey.cache");
        assert!(cache_file.is_file(), "atomic rename must produce .cache");
        let has_tmp = fs::read_dir(&test_dir)
            .expect("read test cache dir")
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!has_tmp, "no .tmp files may remain after atomic write");
        let text = fs::read_to_string(&cache_file).expect("read .cache");
        let decoded = decode_obligations(&text).expect("decode .cache");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].subject, "AtomicFn");
        let _ = fs::remove_dir_all(&test_dir);
    }
}

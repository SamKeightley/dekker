#![forbid(unsafe_code)]

//! Zero-dependency `dekker.toml` package manifest parser, cross-module `using`
//! resolver, dependency capability-ceiling verifier (`DK-E702`..`DK-E705`),
//! and lossless arena-remapping multi-module linker for Dekker v0.2.0.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use dekker_front::ast::{
    AstArena, Attr, AttrArg, BckFieldMeta, BckParamMeta, BckSchemaMeta, ContractClause, EffectDecl,
    Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, LambdaParam, Module, Stmt, StmtId,
    SwitchArm, SwitchExprArm, SwitchPattern, SymId, SyntaxStyle, VerifyBlockDecl,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parse_module_for_path;
#[cfg(test)]
use dekker_front::parser::parse_module;

use crate::dmeta::{
    decode_dmeta, DMETA_FLAG_CONSTANT_TIME, DMETA_FLAG_DETERMINISTIC, DMETA_FLAG_NO_DYNAMIC_GROWTH,
};
use crate::sha256::{sha256_hex, sha256_to_hex};

#[derive(Debug, Clone, Default)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub environment: String,
    pub entry: Option<String>,
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ManifestPolicy {
    pub deterministic: bool,
    pub constant_time: bool,
    pub no_dynamic_growth: bool,
    pub max_stack_bytes: Option<u32>,
    pub max_memory_bytes: Option<u64>,
    pub max_solver_ms: Option<u32>,
    pub forbid_capabilities: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DependencySpec {
    pub name: String,
    pub path: Option<String>,
    pub version: String,
    pub sha256: Option<String>,
    pub allow: BTreeSet<String>,
    pub require: BTreeSet<String>,
    pub line: u32,
}

#[derive(Debug, Clone, Default)]
pub struct DekkerManifest {
    pub package: PackageMeta,
    pub policy: ManifestPolicy,
    pub dependencies: Vec<DependencySpec>,
}

#[derive(Debug, Clone)]
pub struct DependencyProofRoot {
    pub package: String,
    pub version: String,
    pub dmeta_sha256: String,
    pub proof_merkle_root: Option<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct LoadedPackage {
    pub manifest: DekkerManifest,
    pub root_dir: PathBuf,
    pub module_files: Vec<PathBuf>,
    pub merged_module: Module,
    pub dependency_proof_roots: Vec<DependencyProofRoot>,
}

/// Resolves either a `dekker.toml` file path or a directory containing `dekker.toml`.
pub fn resolve_manifest_path(input: &Path) -> Option<PathBuf> {
    if input.is_file()
        && input
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("dekker.toml"))
    {
        return Some(input.to_path_buf());
    }
    if input.is_dir() {
        let candidate = input.join("dekker.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Parses a `dekker.toml` manifest with zero external crates.
pub fn parse_manifest(source: &str, diags: &mut DiagnosticBag) -> DekkerManifest {
    let mut manifest = DekkerManifest {
        package: PackageMeta {
            edition: "2027".to_string(),
            environment: "Std.Env.Sys".to_string(),
            ..PackageMeta::default()
        },
        ..DekkerManifest::default()
    };

    let mut section = String::new();
    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let span = Span::new(0, 0, line_no, 1);

        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            if sec == "build-dependencies" {
                diags.error(
                    "DK-E712",
                    "manifest",
                    "`[build-dependencies]` and build scripts are prohibited in `dekker.toml` (Spec 7.3)",
                    span,
                );
            } else if !matches!(sec, "package" | "policy" | "dependencies" | "workspace") {
                diags.error(
                    "DK-E711",
                    "manifest",
                    format!("unknown `dekker.toml` section `[{}]`", sec),
                    span,
                );
            }
            section = sec.to_string();
            continue;
        }

        let Some((raw_key, raw_val)) = split_key_val(line) else {
            diags.error(
                "DK-E711",
                "manifest",
                format!("malformed `dekker.toml` entry `{}`", line),
                span,
            );
            continue;
        };
        let key = unquote_toml_str(raw_key.trim());
        let val = raw_val.trim();

        match section.as_str() {
            "package" => match key.as_str() {
                "name" => manifest.package.name = unquote_toml_str(val),
                "version" => manifest.package.version = unquote_toml_str(val),
                "edition" => manifest.package.edition = unquote_toml_str(val),
                "environment" => manifest.package.environment = unquote_toml_str(val),
                "entry" => {
                    let entry = unquote_toml_str(val);
                    if is_contained_relative_path(&entry) {
                        manifest.package.entry = Some(entry);
                    } else {
                        diags.error(
                            "DK-E709",
                            "manifest",
                            format!(
                                "package `entry` path `{}` must be a relative path contained within the package directory",
                                entry
                            ),
                            span,
                        );
                    }
                }
                "modules" => {
                    let mut validated = Vec::new();
                    for rel in parse_string_array(val) {
                        if is_contained_relative_path(&rel) {
                            validated.push(rel);
                        } else {
                            diags.error(
                                "DK-E709",
                                "manifest",
                                format!(
                                    "package `modules` path `{}` must be a relative path contained within the package directory",
                                    rel
                                ),
                                span,
                            );
                        }
                    }
                    manifest.package.modules = validated;
                }
                "build" => {
                    diags.error(
                        "DK-E712",
                        "manifest",
                        "arbitrary `build` scripts are prohibited in `dekker.toml` (Spec 7.3)",
                        span,
                    );
                }
                _ => {}
            },
            "policy" => match key.as_str() {
                "deterministic" => {
                    if let Some(b) = parse_toml_bool("deterministic", val, span, diags) {
                        manifest.policy.deterministic = b;
                    }
                }
                "constant_time" => {
                    if let Some(b) = parse_toml_bool("constant_time", val, span, diags) {
                        manifest.policy.constant_time = b;
                    }
                }
                "no_dynamic_growth" => {
                    if let Some(b) = parse_toml_bool("no_dynamic_growth", val, span, diags) {
                        manifest.policy.no_dynamic_growth = b;
                    }
                }
                "max_stack_bytes" => match val.replace('_', "").parse::<u32>() {
                    Ok(n) => manifest.policy.max_stack_bytes = Some(n),
                    Err(_) => {
                        diags.error(
                            "DK-E709",
                            "manifest",
                            format!(
                                "invalid integer value `{}` for `[policy].max_stack_bytes`",
                                val
                            ),
                            span,
                        );
                    }
                },
                "max_memory_bytes" => match val.replace('_', "").parse::<u64>() {
                    Ok(n) => manifest.policy.max_memory_bytes = Some(n),
                    Err(_) => {
                        diags.error(
                            "DK-E709",
                            "manifest",
                            format!(
                                "invalid integer value `{}` for `[policy].max_memory_bytes`",
                                val
                            ),
                            span,
                        );
                    }
                },
                "max_solver_ms" => match val.replace('_', "").parse::<u32>() {
                    Ok(n) => manifest.policy.max_solver_ms = Some(n),
                    Err(_) => {
                        diags.error(
                            "DK-E709",
                            "manifest",
                            format!(
                                "invalid integer value `{}` for `[policy].max_solver_ms`",
                                val
                            ),
                            span,
                        );
                    }
                },
                "forbid_capabilities" => {
                    for cap in parse_string_array(val) {
                        let clean = cap.strip_prefix("Capability.").unwrap_or(&cap);
                        if !clean.is_empty() {
                            manifest
                                .policy
                                .forbid_capabilities
                                .insert(clean.to_string());
                        }
                    }
                }
                other => {
                    diags.error(
                        "DK-E709",
                        "manifest",
                        format!("unknown `[policy]` key `{}` in `dekker.toml`", other),
                        span,
                    );
                }
            },
            "dependencies" => {
                if let Some(dep) = parse_dependency_spec(&key, val, line_no, diags) {
                    manifest.dependencies.push(dep);
                }
            }
            _ => {}
        }
    }

    if manifest.package.name.is_empty() {
        diags.error(
            "DK-E710",
            "manifest",
            "`dekker.toml` must declare `[package] name = \"...\"`",
            Span::new(0, 0, 1, 1),
        );
    }

    manifest
}

/// Source-loading abstraction decoupling package manifest/module loading from `std::fs`.
pub trait PackageSourceLoader {
    fn read_file(&mut self, path: &Path) -> io::Result<String>;
    fn list_dir(&mut self, path: &Path) -> io::Result<Vec<PathBuf>>;
    fn read_bytes(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        self.read_file(path).map(String::into_bytes)
    }
}

/// Default `std::fs`-backed [`PackageSourceLoader`] used by [`load_package`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FsPackageLoader;

impl PackageSourceLoader for FsPackageLoader {
    fn read_file(&mut self, path: &Path) -> io::Result<String> {
        fs::read_to_string(path)
    }

    fn list_dir(&mut self, path: &Path) -> io::Result<Vec<PathBuf>> {
        let entries = fs::read_dir(path)?;
        let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        found.sort();
        Ok(found)
    }

    fn read_bytes(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }
}

/// Loads a `dekker.toml` package from disk, recursively verifies local dependencies
/// against capability ceilings & policy requirements, checks cross-module `using`
/// imports, and merges all modules in topological order into a single `Module`.
pub fn load_package(manifest_path: &Path, diags: &mut DiagnosticBag) -> Option<LoadedPackage> {
    let mut loader = FsPackageLoader;
    load_package_with_loader(manifest_path, &mut loader, diags)
}

/// Loads a `dekker.toml` package using an abstract [`PackageSourceLoader`], allowing
/// pure in-memory manifest, policy, capability-ceiling, and linker verification with
/// zero disk I/O.
pub fn load_package_with_loader<L: PackageSourceLoader + ?Sized>(
    manifest_path: &Path,
    loader: &mut L,
    diags: &mut DiagnosticBag,
) -> Option<LoadedPackage> {
    let raw = match loader.read_file(manifest_path) {
        Ok(s) => s,
        Err(err) => {
            diags.error(
                "DK-E709",
                "manifest",
                format!("failed to read `{}`: {}", manifest_path.display(), err),
                Span::default(),
            );
            return None;
        }
    };
    let manifest = parse_manifest(&raw, diags);
    if diags.has_errors() {
        return None;
    }

    let root_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let module_files = collect_package_module_paths(&root_dir, &manifest, loader);
    if module_files.is_empty() {
        diags.error(
            "DK-E714",
            "manifest",
            format!(
                "package `{}` declares no `.dk` or `.bck` modules in `{}`",
                manifest.package.name,
                manifest_path.display()
            ),
            Span::new(0, 0, 1, 1),
        );
        return None;
    }

    // Parse all modules belonging to this root package
    let mut parsed_modules: Vec<(PathBuf, Module, bool)> = Vec::new();
    for mpath in &module_files {
        let src = match loader.read_file(mpath) {
            Ok(s) => s,
            Err(err) => {
                diags.error(
                    "DK-E709",
                    "manifest",
                    format!("failed to read module `{}`: {}", mpath.display(), err),
                    Span::default(),
                );
                continue;
            }
        };
        let m = parse_module_for_path(mpath, &src, diags);
        enforce_package_policy_non_weakening(&m, &manifest.policy, diags);
        parsed_modules.push((mpath.clone(), m, false));
    }

    // Load and verify local `path = "..."` dependencies against capability ceilings
    let mut dependency_proof_roots = Vec::new();
    for dep in &manifest.dependencies {
        if let Some(proof_root) =
            load_local_dependency(&root_dir, dep, loader, &mut parsed_modules, diags)
        {
            dependency_proof_roots.push(proof_root);
        }
    }

    if diags.has_errors() {
        return None;
    }

    // Verify `using` imports and topologically sort all modules via Kahn's sort
    let ordered_indices = resolve_using_order(&parsed_modules, diags);
    if diags.has_errors() {
        return None;
    }

    let ordered_mods: Vec<(&Module, bool)> = ordered_indices
        .iter()
        .map(|&i| (&parsed_modules[i].1, parsed_modules[i].2))
        .collect();

    // Determine primary namespace from entry module (or last root module)
    let entry_ns = manifest
        .package
        .entry
        .as_ref()
        .map(|e| root_dir.join(e))
        .and_then(|ep| {
            parsed_modules
                .iter()
                .find(|(p, _, is_dep)| !is_dep && p == &ep)
                .map(|(_, m, _)| m.namespace.clone())
        })
        .or_else(|| {
            parsed_modules
                .iter()
                .rev()
                .find(|(_, _, is_dep)| !is_dep)
                .map(|(_, m, _)| m.namespace.clone())
        })
        .unwrap_or_else(|| manifest.package.name.clone());

    let merged_module = merge_modules(&ordered_mods, &entry_ns, &manifest, diags);
    if diags.has_errors() {
        return None;
    }

    Some(LoadedPackage {
        manifest,
        root_dir,
        module_files,
        merged_module,
        dependency_proof_roots,
    })
}

fn is_dmeta_file_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dmeta"))
}

fn load_dmeta_dependency(
    dep: &DependencySpec,
    dmeta_path: PathBuf,
    dmeta_bytes: Vec<u8>,
    dep_span: Span,
    parsed_modules: &mut Vec<(PathBuf, Module, bool)>,
    diags: &mut DiagnosticBag,
) -> Option<DependencyProofRoot> {
    let artifact = match decode_dmeta(&dmeta_bytes) {
        Ok(a) => a,
        Err(err) => {
            diags.error(
                "DK-E709",
                "dependency",
                format!(
                    "failed to decode `.dmeta` dependency `{}` at `{}`: {}",
                    dep.name,
                    dmeta_path.display(),
                    err
                ),
                dep_span,
            );
            return None;
        }
    };

    // Library dependencies must not define `Main()` (or `.bck` `main()`)
    if artifact.stub_module.functions.iter().any(|f| {
        f.name == "Main"
            || (artifact.stub_module.syntax_style == SyntaxStyle::Clean && f.name == "main")
    }) {
        diags.error(
            "DK-E713",
            "dependency",
            format!(
                "library dependency `{}` must not define an entry point `Main()`",
                dep.name
            ),
            dep_span,
        );
    }

    // Collect dependency capabilities & enforce capability ceiling (`DK-E702`)
    let mut dep_caps_used: BTreeSet<String> = artifact.capabilities_used.iter().cloned().collect();
    for link in &artifact.dep_links {
        for cap in &link.capabilities {
            dep_caps_used.insert(cap.clone());
        }
    }
    for cap in collect_module_capabilities(&artifact.stub_module) {
        dep_caps_used.insert(cap);
    }
    for cap in &dep_caps_used {
        if !dep.allow.contains(cap) {
            diags.error(
                "DK-E702",
                "capability_ceiling",
                format!(
                    "dependency `{}` uses `Capability.{}`, which exceeds its `dekker.toml` capability ceiling `allow = {:?}`",
                    dep.name, cap, dep.allow
                ),
                dep_span,
            );
        }
    }

    // Check `require = [...]` policy guarantees on `.dmeta` dependency (`DK-E704`, fail-closed)
    let dep_det = (artifact.flags & DMETA_FLAG_DETERMINISTIC) != 0;
    let dep_ndg = (artifact.flags & DMETA_FLAG_NO_DYNAMIC_GROWTH) != 0;
    let dep_ct = (artifact.flags & DMETA_FLAG_CONSTANT_TIME) != 0;
    for req in &dep.require {
        let ok = match req.as_str() {
            "Deterministic" => dep_det,
            "NoDynamicGrowth" => dep_ndg,
            "ConstantTime" => dep_ct,
            _ => false,
        };
        if !ok {
            diags.error(
                "DK-E704",
                "dependency_policy",
                format!(
                    "dependency `{}` does not satisfy required policy `{}` declared in `dekker.toml`",
                    dep.name, req
                ),
                dep_span,
            );
        }
    }

    // Verify optional pinned SHA-256 against the raw `.dmeta` bytes (`DK-E705`)
    let dmeta_sha = sha256_hex(&dmeta_bytes);
    if let Some(ref pinned) = dep.sha256 {
        let clean_pin = pinned.trim();
        if !clean_pin.is_empty() && !dmeta_sha.starts_with(clean_pin) {
            diags.error(
                "DK-E705",
                "supply_chain",
                format!(
                    "dependency `{}` SHA-256 mismatch: expected prefix `{}`, computed `{}`",
                    dep.name,
                    clean_pin,
                    &dmeta_sha[..16]
                ),
                dep_span,
            );
        }
    }

    let dep_version = if dep.version.is_empty() {
        artifact.version.clone()
    } else {
        dep.version.clone()
    };
    let proof_merkle_hex = sha256_to_hex(&artifact.proof_merkle_root);
    parsed_modules.push((dmeta_path, artifact.stub_module, true));

    Some(DependencyProofRoot {
        package: dep.name.clone(),
        version: dep_version,
        dmeta_sha256: dmeta_sha,
        proof_merkle_root: Some(proof_merkle_hex),
        capabilities: dep_caps_used.into_iter().collect(),
    })
}

fn load_local_dependency<L: PackageSourceLoader + ?Sized>(
    root_dir: &Path,
    dep: &DependencySpec,
    loader: &mut L,
    parsed_modules: &mut Vec<(PathBuf, Module, bool)>,
    diags: &mut DiagnosticBag,
) -> Option<DependencyProofRoot> {
    let dep_span = Span::new(0, 0, dep.line, 1);
    let rel_path = dep.path.as_ref()?;
    let dep_root = root_dir.join(rel_path);

    // Direct `.dmeta` file dependency (`path = ".../foo.dmeta"`).
    if is_dmeta_file_path(&dep_root) {
        let dmeta_bytes = match loader.read_bytes(&dep_root) {
            Ok(b) => b,
            Err(err) => {
                diags.error(
                    "DK-E709",
                    "dependency",
                    format!(
                        "failed to read dependency `.dmeta` artifact `{}`: {}",
                        dep_root.display(),
                        err
                    ),
                    dep_span,
                );
                return None;
            }
        };
        return load_dmeta_dependency(dep, dep_root, dmeta_bytes, dep_span, parsed_modules, diags);
    }

    // Prefer source `dekker.toml` when present; fall back to `<dep_root>/<dep.name>.dmeta`.
    let explicit_manifest = dep_root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("dekker.toml"));
    let manifest_path = if explicit_manifest {
        dep_root.clone()
    } else {
        dep_root.join("dekker.toml")
    };
    let (dep_manifest_path, dep_raw) = match loader.read_file(&manifest_path) {
        Ok(raw) => (manifest_path, raw),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if !explicit_manifest {
                let dmeta_candidate = dep_root.join(format!("{}.dmeta", dep.name));
                match loader.read_bytes(&dmeta_candidate) {
                    Ok(dmeta_bytes) => {
                        return load_dmeta_dependency(
                            dep,
                            dmeta_candidate,
                            dmeta_bytes,
                            dep_span,
                            parsed_modules,
                            diags,
                        );
                    }
                    Err(e2) if e2.kind() == io::ErrorKind::NotFound => {}
                    Err(e2) => {
                        diags.error(
                            "DK-E709",
                            "dependency",
                            format!(
                                "failed to read dependency `.dmeta` artifact `{}`: {}",
                                dmeta_candidate.display(),
                                e2
                            ),
                            dep_span,
                        );
                        return None;
                    }
                }
            }
            diags.error(
                "DK-E709",
                "dependency",
                format!(
                    "dependency `{}` path `{}` does not contain a `dekker.toml`",
                    dep.name,
                    dep_root.display()
                ),
                dep_span,
            );
            return None;
        }
        Err(err) => {
            diags.error(
                "DK-E709",
                "dependency",
                format!(
                    "failed to read dependency manifest `{}`: {}",
                    manifest_path.display(),
                    err
                ),
                dep_span,
            );
            return None;
        }
    };

    let dep_manifest = parse_manifest(&dep_raw, diags);
    let dep_dir = dep_manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let dep_files = collect_package_module_paths(&dep_dir, &dep_manifest, loader);

    let mut dep_digest_input: Vec<u8> = Vec::new();
    dep_digest_input.extend_from_slice(b"dekker:dmeta:v1\0");
    push_len_prefixed(&mut dep_digest_input, b"dekker.toml");
    push_len_prefixed(&mut dep_digest_input, dep_raw.as_bytes());
    let mut dep_caps_used: BTreeSet<String> = BTreeSet::new();
    let mut dep_det = !dep_files.is_empty();
    let mut dep_ndg = !dep_files.is_empty();
    let mut dep_ct = !dep_files.is_empty();

    for df in &dep_files {
        let dsrc = match loader.read_file(df) {
            Ok(s) => s,
            Err(err) => {
                diags.error(
                    "DK-E709",
                    "dependency",
                    format!(
                        "failed to read dependency module `{}`: {}",
                        df.display(),
                        err
                    ),
                    dep_span,
                );
                dep_det = false;
                dep_ndg = false;
                dep_ct = false;
                continue;
            }
        };
        let rel_norm = df
            .strip_prefix(&dep_dir)
            .unwrap_or(df)
            .to_string_lossy()
            .replace('\\', "/");
        push_len_prefixed(&mut dep_digest_input, rel_norm.as_bytes());
        push_len_prefixed(&mut dep_digest_input, dsrc.as_bytes());
        let dm = parse_module_for_path(df, &dsrc, diags);
        enforce_package_policy_non_weakening(&dm, &dep_manifest.policy, diags);

        // Library dependencies must not define `Main()` (or `.bck` `main()`)
        if dm.functions.iter().any(|f| {
            f.name == "Main" || (dm.syntax_style == SyntaxStyle::Clean && f.name == "main")
        }) {
            diags.error(
                "DK-E713",
                "dependency",
                format!(
                    "library dependency `{}` must not define an entry point `Main()`",
                    dep.name
                ),
                dep_span,
            );
        }

        // Collect dependency capabilities & check ceiling (`allow = [...]`)
        for cap in collect_module_capabilities(&dm) {
            dep_caps_used.insert(cap.clone());
            if !dep.allow.contains(&cap) {
                diags.error(
                    "DK-E702",
                    "capability_ceiling",
                    format!(
                        "dependency `{}` uses `Capability.{}`, which exceeds its `dekker.toml` capability ceiling `allow = {:?}`",
                        dep.name, cap, dep.allow
                    ),
                    dep_span,
                );
            }
        }

        let mut mod_det = dep_manifest.policy.deterministic;
        let mut mod_ndg = dep_manifest.policy.no_dynamic_growth;
        let mut mod_ct = dep_manifest.policy.constant_time;
        for arg in &dm.policy {
            if let Some(ref k) = arg.key {
                match k.as_str() {
                    "Deterministic" => mod_det = arg.value == "true",
                    "NoDynamicGrowth" => mod_ndg = arg.value == "true",
                    "ConstantTime" => mod_ct = arg.value == "true",
                    _ => {}
                }
            }
        }
        dep_det &= mod_det;
        dep_ndg &= mod_ndg;
        dep_ct &= mod_ct;

        parsed_modules.push((df.clone(), dm, true));
    }

    // Check `require = [...]` policy guarantees on dependency (fail-closed)
    for req in &dep.require {
        let ok = match req.as_str() {
            "Deterministic" => dep_det,
            "NoDynamicGrowth" => dep_ndg,
            "ConstantTime" => dep_ct,
            _ => false,
        };
        if !ok {
            diags.error(
                "DK-E704",
                "dependency_policy",
                format!(
                    "dependency `{}` does not satisfy required policy `{}` declared in `dekker.toml`",
                    dep.name, req
                ),
                dep_span,
            );
        }
    }

    // Compute deterministic domain-separated dmeta SHA-256 and check optional pinned sha256
    let dmeta_sha = sha256_hex(&dep_digest_input);
    if let Some(ref pinned) = dep.sha256 {
        let clean_pin = pinned.trim();
        if !clean_pin.is_empty() && !dmeta_sha.starts_with(clean_pin) {
            diags.error(
                "DK-E705",
                "supply_chain",
                format!(
                    "dependency `{}` SHA-256 mismatch: expected prefix `{}`, computed `{}`",
                    dep.name,
                    clean_pin,
                    &dmeta_sha[..16]
                ),
                dep_span,
            );
        }
    }

    Some(DependencyProofRoot {
        package: dep.name.clone(),
        version: if dep.version.is_empty() {
            dep_manifest.package.version.clone()
        } else {
            dep.version.clone()
        },
        dmeta_sha256: dmeta_sha,
        proof_merkle_root: None,
        capabilities: dep_caps_used.into_iter().collect(),
    })
}

fn parse_toml_bool(key: &str, val: &str, span: Span, diags: &mut DiagnosticBag) -> Option<bool> {
    match val {
        "true" => Some(true),
        "false" => Some(false),
        _ => {
            diags.error(
                "DK-E709",
                "manifest",
                format!(
                    "invalid boolean value `{}` for `[policy].{}` (expected `true` or `false`)",
                    val, key
                ),
                span,
            );
            None
        }
    }
}

fn is_contained_relative_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if raw.is_empty()
        || bytes.contains(&0)
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return false;
    }
    let mut has_normal = false;
    for seg in raw.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => return false,
            _ => has_normal = true,
        }
    }
    if !has_normal {
        return false;
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        return false;
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn collect_package_module_paths<L: PackageSourceLoader + ?Sized>(
    root_dir: &Path,
    manifest: &DekkerManifest,
    loader: &mut L,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if !manifest.package.modules.is_empty() {
        for rel in &manifest.package.modules {
            if !is_contained_relative_path(rel) {
                continue;
            }
            let p = root_dir.join(rel);
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
        if let Some(ref entry) = manifest.package.entry {
            if is_contained_relative_path(entry) {
                let ep = root_dir.join(entry);
                if !paths.contains(&ep) {
                    paths.push(ep);
                }
            }
        }
        return paths;
    }
    if let Some(ref entry) = manifest.package.entry {
        if is_contained_relative_path(entry) {
            paths.push(root_dir.join(entry));
        }
        return paths;
    }
    let src_dir = root_dir.join("src");
    if let Ok(entries) = loader.list_dir(&src_dir) {
        let mut found: Vec<PathBuf> = entries
            .into_iter()
            .filter(|p| {
                p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("dk") || ext.eq_ignore_ascii_case("bck")
                })
            })
            .collect();
        found.sort();
        return found;
    }
    paths
}

fn collect_module_capabilities(module: &Module) -> BTreeSet<String> {
    fn scan_attrs(attrs: &[Attr], caps: &mut BTreeSet<String>) {
        for a in attrs {
            if a.name == "Capability" {
                for arg in &a.args {
                    let raw = arg.value.trim();
                    let cap = raw.strip_prefix("Capability.").unwrap_or(raw);
                    if !cap.is_empty() {
                        caps.insert(cap.to_string());
                    }
                }
            }
        }
    }
    let mut caps = BTreeSet::new();
    for meta in module.arena.bck_fn_meta.values() {
        for raw_cap in &meta.using_caps {
            let cap = raw_cap
                .trim()
                .strip_prefix("Capability.")
                .unwrap_or(raw_cap.trim());
            if !cap.is_empty() {
                caps.insert(cap.to_string());
            }
        }
    }
    for f in &module.functions {
        scan_attrs(&f.attrs, &mut caps);
        if let FnBody::Block(stmts) = &f.body {
            crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut caps);
        }
    }
    for f in &module.lattices {
        scan_attrs(&f.attrs, &mut caps);
        if let FnBody::Block(stmts) = &f.body {
            crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut caps);
        }
    }
    for imp in &module.implements {
        scan_attrs(&imp.attrs, &mut caps);
        for m in &imp.methods {
            scan_attrs(&m.attrs, &mut caps);
            if let FnBody::Block(stmts) = &m.body {
                crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut caps);
            }
        }
    }
    for pipe in &module.pipelines {
        scan_attrs(&pipe.attrs, &mut caps);
        crate::collect_stmt_builtin_capabilities(&pipe.steps, &module.arena, &mut caps);
    }
    caps
}

fn enforce_package_policy_non_weakening(
    module: &Module,
    pkg_policy: &ManifestPolicy,
    diags: &mut DiagnosticBag,
) {
    let span = module.policy_span.unwrap_or_default();
    for arg in &module.policy {
        let Some(ref key) = arg.key else {
            continue;
        };
        match key.as_str() {
            "Deterministic" if pkg_policy.deterministic && arg.value == "false" => {
                diags.error(
                    "DK-E703",
                    "policy",
                    format!(
                        "module `{}` cannot set `Deterministic = false` when `dekker.toml` requires `deterministic = true`",
                        module.namespace
                    ),
                    span,
                );
            }
            "NoDynamicGrowth" if pkg_policy.no_dynamic_growth && arg.value == "false" => {
                diags.error(
                    "DK-E703",
                    "policy",
                    format!(
                        "module `{}` cannot set `NoDynamicGrowth = false` when `dekker.toml` requires `no_dynamic_growth = true`",
                        module.namespace
                    ),
                    span,
                );
            }
            "ConstantTime" if pkg_policy.constant_time && arg.value == "false" => {
                diags.error(
                    "DK-E703",
                    "policy",
                    format!(
                        "module `{}` cannot set `ConstantTime = false` when `dekker.toml` requires `constant_time = true`",
                        module.namespace
                    ),
                    span,
                );
            }
            "MaxStackBytes" => {
                if let (Some(pkg_max), Ok(mod_max)) = (
                    pkg_policy.max_stack_bytes,
                    arg.value.replace('_', "").parse::<u32>(),
                ) {
                    if mod_max > pkg_max {
                        diags.error(
                            "DK-E703",
                            "policy",
                            format!(
                                "module `{}` requests `MaxStackBytes = {}`, exceeding `dekker.toml` ceiling `{}`",
                                module.namespace, mod_max, pkg_max
                            ),
                            span,
                        );
                    }
                }
            }
            "MaxMemoryBytes" => match arg.value.replace('_', "").parse::<u64>() {
                Ok(mod_max) => {
                    if let Some(pkg_max) = pkg_policy.max_memory_bytes {
                        if mod_max > pkg_max {
                            diags.error(
                                "DK-E703",
                                "policy",
                                format!(
                                    "module `{}` requests `MaxMemoryBytes = {}`, exceeding `dekker.toml` ceiling `{}`",
                                    module.namespace, mod_max, pkg_max
                                ),
                                span,
                            );
                        }
                    }
                }
                Err(_) => {
                    diags.error(
                        "DK-E709",
                        "policy",
                        format!(
                            "invalid integer value `{}` for `[ModulePolicy].MaxMemoryBytes` in module `{}`",
                            arg.value, module.namespace
                        ),
                        span,
                    );
                }
            },
            "MaxSolverMs" => match arg.value.replace('_', "").parse::<u32>() {
                Ok(mod_max) => {
                    if let Some(pkg_max) = pkg_policy.max_solver_ms {
                        if mod_max > pkg_max {
                            diags.error(
                                "DK-E703",
                                "policy",
                                format!(
                                    "module `{}` requests `MaxSolverMs = {}`, exceeding `dekker.toml` ceiling `{}`",
                                    module.namespace, mod_max, pkg_max
                                ),
                                span,
                            );
                        }
                    }
                }
                Err(_) => {
                    diags.error(
                        "DK-E709",
                        "policy",
                        format!(
                            "invalid integer value `{}` for `[ModulePolicy].MaxSolverMs` in module `{}`",
                            arg.value, module.namespace
                        ),
                        span,
                    );
                }
            },
            _ => {}
        }
    }
    if pkg_policy.no_dynamic_growth {
        for r in &module.regions {
            if let Some(attr) = r.attrs.iter().find(|a| a.name == "Resizable") {
                diags.error(
                    "DK-E707",
                    "policy",
                    format!(
                        "region `{}` in module `{}` declares `[Resizable]`, which is forbidden when `dekker.toml` sets `no_dynamic_growth = true`",
                        r.name, module.namespace
                    ),
                    attr.span,
                );
            }
        }
    }
}

fn resolve_using_order(
    modules: &[(PathBuf, Module, bool)],
    diags: &mut DiagnosticBag,
) -> Vec<usize> {
    let n = modules.len();
    let mut ns_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, (_, m, _)) in modules.iter().enumerate() {
        if !m.namespace.is_empty() {
            ns_to_idx.insert(m.namespace.clone(), idx);
        }
    }

    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_deg: Vec<usize> = vec![0; n];

    for (idx, (_, m, _)) in modules.iter().enumerate() {
        for (path, _, span) in &m.usings {
            if path == "Std" || path.starts_with("Std.") {
                continue;
            }
            if let Some(&dep_idx) = ns_to_idx.get(path) {
                if dep_idx != idx && !adj[dep_idx].contains(&idx) {
                    adj[dep_idx].push(idx);
                    in_deg[idx] += 1;
                }
            } else if path == "bck"
                || path.starts_with("bck.")
                || path == "std"
                || path.starts_with("std.")
            {
                continue;
            } else {
                diags.error(
                    "DK-E230",
                    "import",
                    format!(
                        "unresolved `using {};` in module `{}` (not found in package modules or dependencies)",
                        path, m.namespace
                    ),
                    *span,
                );
            }
        }
    }

    // Kahn's topological sort (dependencies before dependents, deterministic tie-breaking)
    let mut ready: Vec<usize> = (0..n).filter(|&i| in_deg[i] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while !ready.is_empty() {
        ready.sort_unstable();
        let u = ready.remove(0);
        order.push(u);
        for &v in &adj[u] {
            in_deg[v] -= 1;
            if in_deg[v] == 0 {
                ready.push(v);
            }
        }
    }

    if order.len() < n {
        let cycle_names: Vec<&str> = (0..n)
            .filter(|&i| in_deg[i] > 0)
            .map(|i| modules[i].1.namespace.as_str())
            .collect();
        diags.error(
            "DK-E231",
            "import",
            format!(
                "circular `using` dependency cycle among modules: {}",
                cycle_names.join(" -> ")
            ),
            Span::default(),
        );
    }

    order
}

fn synchronize_bck_exports_to_pub(module: &mut Module) {
    if module.exports.is_empty() {
        return;
    }
    let exported: BTreeSet<String> = module.exports.iter().map(|(n, _)| n.clone()).collect();
    for u in &mut module.units {
        if exported.contains(&u.name) {
            u.is_pub = true;
        }
    }
    for ta in &mut module.type_aliases {
        if exported.contains(&ta.name) {
            ta.is_pub = true;
        }
    }
    for c in &mut module.consts {
        if exported.contains(&c.name) {
            c.is_pub = true;
        }
    }
    for v in &mut module.variants {
        if exported.contains(&v.name) {
            v.is_pub = true;
        }
    }
    for eff in &mut module.effects {
        if exported.contains(&eff.name) {
            eff.is_pub = true;
        }
    }
    for e in &mut module.enums {
        if exported.contains(&e.name) {
            e.is_pub = true;
        }
    }
    for s in &mut module.structs {
        if exported.contains(&s.name) {
            s.is_pub = true;
        }
    }
    for cols in &mut module.columns {
        if exported.contains(&cols.name) {
            cols.is_pub = true;
        }
    }
    for iface in &mut module.interfaces {
        if exported.contains(&iface.name) {
            iface.is_pub = true;
        }
    }
    for proto in &mut module.protocols {
        if exported.contains(&proto.name) {
            proto.is_pub = true;
        }
    }
    for ph in &mut module.phases {
        if exported.contains(&ph.name) {
            ph.is_pub = true;
        }
    }
    for r in &mut module.regions {
        if exported.contains(&r.name) {
            r.is_pub = true;
        }
    }
    for f in &mut module.functions {
        if exported.contains(&f.name) {
            f.is_pub = true;
        }
    }
    for f in &mut module.lattices {
        if exported.contains(&f.name) {
            f.is_pub = true;
        }
    }
    for p in &mut module.pipelines {
        if exported.contains(&p.name) {
            p.is_pub = true;
        }
    }
}

#[derive(Default)]
struct RemapTables {
    stmt_map: BTreeMap<StmtId, StmtId>,
    expr_map: BTreeMap<ExprId, ExprId>,
}

fn pair_exprs(
    orig_id: ExprId,
    res_id: ExprId,
    orig_arena: &AstArena,
    res_arena: &AstArena,
    tables: &mut RemapTables,
) {
    tables.expr_map.insert(orig_id, res_id);
    match (orig_arena.expr(orig_id), res_arena.expr(res_id)) {
        (Expr::InterpStr(o_parts), Expr::InterpStr(r_parts)) if o_parts.len() == r_parts.len() => {
            for (op, rp) in o_parts.iter().zip(r_parts.iter()) {
                if let (InterpPart::Expr(oe), InterpPart::Expr(re)) = (op, rp) {
                    pair_exprs(*oe, *re, orig_arena, res_arena, tables);
                }
            }
        }
        (Expr::Field { base: ob, .. }, Expr::Field { base: rb, .. })
        | (Expr::OptionalField { base: ob, .. }, Expr::OptionalField { base: rb, .. }) => {
            pair_exprs(*ob, *rb, orig_arena, res_arena, tables);
        }
        (
            Expr::NumericConversion { receiver: or, .. },
            Expr::NumericConversion { receiver: rr, .. },
        ) => {
            pair_exprs(*or, *rr, orig_arena, res_arena, tables);
        }
        (
            Expr::BitIndex {
                base: ob,
                bit: obit,
            },
            Expr::BitIndex {
                base: rb,
                bit: rbit,
            },
        ) => {
            pair_exprs(*ob, *rb, orig_arena, res_arena, tables);
            pair_exprs(*obit, *rbit, orig_arena, res_arena, tables);
        }
        (
            Expr::BitSlice {
                base: ob,
                hi: ohi,
                lo: olo,
            },
            Expr::BitSlice {
                base: rb,
                hi: rhi,
                lo: rlo,
            },
        ) => {
            pair_exprs(*ob, *rb, orig_arena, res_arena, tables);
            pair_exprs(*ohi, *rhi, orig_arena, res_arena, tables);
            pair_exprs(*olo, *rlo, orig_arena, res_arena, tables);
        }
        (Expr::Grouped(oi), Expr::Grouped(ri))
        | (Expr::Unary { rhs: oi, .. }, Expr::Unary { rhs: ri, .. })
        | (Expr::Try(oi), Expr::Try(ri))
        | (Expr::Ref(oi), Expr::Ref(ri))
        | (Expr::Move(oi), Expr::Move(ri))
        | (Expr::OkVal(Some(oi)), Expr::OkVal(Some(ri)))
        | (Expr::ErrVal(oi), Expr::ErrVal(ri))
        | (Expr::IsPattern { scrutinee: oi, .. }, Expr::IsPattern { scrutinee: ri, .. }) => {
            pair_exprs(*oi, *ri, orig_arena, res_arena, tables);
        }
        (
            Expr::Binary {
                lhs: ol, rhs: or, ..
            },
            Expr::Binary {
                lhs: rl, rhs: rr, ..
            },
        ) => {
            pair_exprs(*ol, *rl, orig_arena, res_arena, tables);
            pair_exprs(*or, *rr, orig_arena, res_arena, tables);
        }
        (
            Expr::Call {
                callee: oc,
                args: oa,
            },
            Expr::Call {
                callee: rc,
                args: ra,
            },
        ) if oa.len() == ra.len() => {
            pair_exprs(*oc, *rc, orig_arena, res_arena, tables);
            for (&o_arg, &r_arg) in oa.iter().zip(ra.iter()) {
                pair_exprs(o_arg, r_arg, orig_arena, res_arena, tables);
            }
        }
        (Expr::StructLit { fields: of, .. }, Expr::StructLit { fields: rf, .. })
            if of.len() == rf.len() =>
        {
            for (&(_, ov), &(_, rv)) in of.iter().zip(rf.iter()) {
                pair_exprs(ov, rv, orig_arena, res_arena, tables);
            }
        }
        (
            Expr::Switch {
                scrutinee: os,
                arms: oa,
            },
            Expr::Switch {
                scrutinee: rs,
                arms: ra,
            },
        ) if oa.len() == ra.len() => {
            pair_exprs(*os, *rs, orig_arena, res_arena, tables);
            for (o_arm, r_arm) in oa.iter().zip(ra.iter()) {
                if let (SwitchPattern::Expr(oe), SwitchPattern::Expr(re)) =
                    (&o_arm.pattern, &r_arm.pattern)
                {
                    pair_exprs(*oe, *re, orig_arena, res_arena, tables);
                }
                pair_exprs(o_arm.value, r_arm.value, orig_arena, res_arena, tables);
            }
        }
        (
            Expr::Query {
                source: os,
                stages: ost,
            },
            Expr::Query {
                source: rs,
                stages: rst,
            },
        ) if ost.len() == rst.len() => {
            pair_exprs(*os, *rs, orig_arena, res_arena, tables);
            for (o_stage, r_stage) in ost.iter().zip(rst.iter()) {
                if let (Some(orhs), Some(rrhs)) = (o_stage.rhs_region, r_stage.rhs_region) {
                    pair_exprs(orhs, rrhs, orig_arena, res_arena, tables);
                }
                pair_exprs(
                    o_stage.lambda_body,
                    r_stage.lambda_body,
                    orig_arena,
                    res_arena,
                    tables,
                );
            }
        }
        (Expr::Lambda { body: ob, .. }, Expr::Lambda { body: rb, .. }) => match (ob, rb) {
            (LambdaBody::Expr(oe), LambdaBody::Expr(re)) => {
                pair_exprs(*oe, *re, orig_arena, res_arena, tables);
            }
            (LambdaBody::Block(os), LambdaBody::Block(rs)) => {
                pair_stmt_slices(os, rs, orig_arena, res_arena, tables);
            }
            _ => {}
        },
        _ => {}
    }
}

fn pair_stmt_slices(
    orig_stmts: &[StmtId],
    res_stmts: &[StmtId],
    orig_arena: &AstArena,
    res_arena: &AstArena,
    tables: &mut RemapTables,
) {
    for (&os, &rs) in orig_stmts.iter().zip(res_stmts.iter()) {
        pair_stmts(os, rs, orig_arena, res_arena, tables);
    }
}

fn pair_stmts(
    orig_id: StmtId,
    res_id: StmtId,
    orig_arena: &AstArena,
    res_arena: &AstArena,
    tables: &mut RemapTables,
) {
    tables.stmt_map.insert(orig_id, res_id);
    if let (Some(ocs), Some(rcs)) = (
        orig_arena.loop_contracts.get(&orig_id),
        res_arena.loop_contracts.get(&res_id),
    ) {
        pair_contract_slices(ocs, rcs, orig_arena, res_arena, tables);
    }
    match (orig_arena.stmt(orig_id), res_arena.stmt(res_id)) {
        (Stmt::VarDecl { init: oi, .. }, Stmt::VarDecl { init: ri, .. }) => {
            pair_exprs(*oi, *ri, orig_arena, res_arena, tables);
        }
        (
            Stmt::Assign {
                target: ot,
                value: ov,
                ..
            },
            Stmt::Assign {
                target: rt,
                value: rv,
                ..
            },
        ) => {
            pair_exprs(*ot, *rt, orig_arena, res_arena, tables);
            pair_exprs(*ov, *rv, orig_arena, res_arena, tables);
        }
        (Stmt::ExprStmt(oe), Stmt::ExprStmt(re))
        | (Stmt::Return(Some(oe)), Stmt::Return(Some(re))) => {
            pair_exprs(*oe, *re, orig_arena, res_arena, tables);
        }
        (
            Stmt::If {
                cond: oc,
                then_body: ot,
                else_body: oe,
            },
            Stmt::If {
                cond: rc,
                then_body: rt,
                else_body: re,
            },
        ) => {
            pair_exprs(*oc, *rc, orig_arena, res_arena, tables);
            pair_stmt_slices(ot, rt, orig_arena, res_arena, tables);
            pair_stmt_slices(oe, re, orig_arena, res_arena, tables);
        }
        (
            Stmt::With {
                init: oi,
                body: ob,
                else_body: oe,
                ..
            },
            Stmt::With {
                init: ri,
                body: rb,
                else_body: re,
                ..
            },
        ) => {
            pair_exprs(*oi, *ri, orig_arena, res_arena, tables);
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
            pair_stmt_slices(oe, re, orig_arena, res_arena, tables);
        }
        (
            Stmt::Switch {
                scrutinee: os,
                arms: oa,
            },
            Stmt::Switch {
                scrutinee: rs,
                arms: ra,
            },
        ) => {
            pair_exprs(*os, *rs, orig_arena, res_arena, tables);
            for (o_arm, r_arm) in oa.iter().zip(ra.iter()) {
                if let (SwitchPattern::Expr(oe), SwitchPattern::Expr(re)) =
                    (&o_arm.pattern, &r_arm.pattern)
                {
                    pair_exprs(*oe, *re, orig_arena, res_arena, tables);
                }
                pair_stmt_slices(&o_arm.body, &r_arm.body, orig_arena, res_arena, tables);
            }
        }
        (
            Stmt::While {
                cond: oc, body: ob, ..
            },
            Stmt::While {
                cond: rc, body: rb, ..
            },
        ) => {
            pair_exprs(*oc, *rc, orig_arena, res_arena, tables);
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
        }
        (
            Stmt::For {
                init: oi,
                cond: oc,
                step: ost,
                body: ob,
            },
            Stmt::For {
                init: ri,
                cond: rc,
                step: rst,
                body: rb,
            },
        ) => {
            if let (Some(o_init), Some(r_init)) = (oi, ri) {
                pair_stmts(*o_init, *r_init, orig_arena, res_arena, tables);
            }
            if let (Some(o_cond), Some(r_cond)) = (oc, rc) {
                pair_exprs(*o_cond, *r_cond, orig_arena, res_arena, tables);
            }
            if let (Some(o_step), Some(r_step)) = (ost, rst) {
                pair_stmts(*o_step, *r_step, orig_arena, res_arena, tables);
            }
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
        }
        (
            Stmt::ForRange {
                start: os,
                end: oe,
                body: ob,
                ..
            },
            Stmt::ForRange {
                start: rs,
                end: re,
                body: rb,
                ..
            },
        ) => {
            pair_exprs(*os, *rs, orig_arena, res_arena, tables);
            pair_exprs(*oe, *re, orig_arena, res_arena, tables);
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
        }
        (Stmt::Defer { body: ob }, Stmt::Defer { body: rb })
        | (Stmt::Parallel(ob), Stmt::Parallel(rb))
        | (Stmt::GhostBlock(ob), Stmt::GhostBlock(rb)) => {
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
        }
        (
            Stmt::Foreach {
                region_expr: or,
                body: ob,
                ..
            },
            Stmt::Foreach {
                region_expr: rr,
                body: rb,
                ..
            },
        )
        | (
            Stmt::Snapshot {
                region_expr: or,
                body: ob,
            },
            Stmt::Snapshot {
                region_expr: rr,
                body: rb,
            },
        ) => {
            pair_exprs(*or, *rr, orig_arena, res_arena, tables);
            pair_stmt_slices(ob, rb, orig_arena, res_arena, tables);
        }
        _ => {}
    }
}

fn pair_contract_slices(
    orig_cs: &[ContractClause],
    res_cs: &[ContractClause],
    orig_arena: &AstArena,
    res_arena: &AstArena,
    tables: &mut RemapTables,
) {
    for (oc, rc) in orig_cs.iter().zip(res_cs.iter()) {
        if let (Some(oe), Some(re)) = (oc.expr, rc.expr) {
            pair_exprs(oe, re, orig_arena, res_arena, tables);
        }
        for (&oe, &re) in oc.extra_exprs.iter().zip(rc.extra_exprs.iter()) {
            pair_exprs(oe, re, orig_arena, res_arena, tables);
        }
    }
}

/// Restores `.bck` top-level items (`states`, `variants`, `effects`, `verifies`, `top_stmts`,
/// `syntax_style`, `profile`, `exports`) and all `.bck` `AstArena` side-tables onto a module
/// returned by `crate::visibility::resolve_package_visibility`.
fn reattach_bck_metadata(orig: &Module, resolved: &mut Module) {
    resolved.syntax_style = orig.syntax_style;
    resolved.profile = orig.profile;
    resolved.exports = orig.exports.clone();
    resolved.states = orig.states.clone();
    if resolved.variants.is_empty() && !orig.variants.is_empty() {
        resolved.variants = orig.variants.clone();
    }

    let mut type_renames: BTreeMap<String, String> = BTreeMap::new();
    for (os, rs) in orig.structs.iter().zip(resolved.structs.iter()) {
        if os.name != rs.name {
            type_renames.insert(os.name.clone(), rs.name.clone());
        }
    }
    for (ov, rv) in orig.variants.iter().zip(resolved.variants.iter()) {
        if ov.name != rv.name {
            type_renames.insert(ov.name.clone(), rv.name.clone());
        }
    }
    for (ota, rta) in orig.type_aliases.iter().zip(resolved.type_aliases.iter()) {
        if ota.name != rta.name {
            type_renames.insert(ota.name.clone(), rta.name.clone());
        }
    }

    let mut effect_renames: BTreeMap<String, String> = BTreeMap::new();
    for (oe, re) in orig.effects.iter().zip(resolved.effects.iter()) {
        if oe.name != re.name {
            effect_renames.insert(oe.name.clone(), re.name.clone());
        }
    }

    for (&k, v) in &orig.arena.bck_type_meta_by_span {
        resolved
            .arena
            .bck_type_meta_by_span
            .entry(k)
            .or_insert_with(|| rewrite_bck_type_meta_names(v, &type_renames));
    }

    let mut tables = RemapTables::default();

    // Pair rewritten declarations to map `orig` `ExprId`/`StmtId`s onto `resolved.arena`
    for (oc, rc) in orig.consts.iter().zip(resolved.consts.iter()) {
        pair_exprs(oc.init, rc.init, &orig.arena, &resolved.arena, &mut tables);
    }
    for (ocols, rcols) in orig.columns.iter().zip(resolved.columns.iter()) {
        for (oc, rc) in ocols.columns.iter().zip(rcols.columns.iter()) {
            if let (Some(oe), Some(re)) = (oc.derived_expr, rc.derived_expr) {
                pair_exprs(oe, re, &orig.arena, &resolved.arena, &mut tables);
            }
        }
    }
    for (oreg, rreg) in orig.regions.iter().zip(resolved.regions.iter()) {
        for (om, rm) in oreg.members.iter().zip(rreg.members.iter()) {
            if let (
                dekker_front::ast::RegionMember::Column(oc),
                dekker_front::ast::RegionMember::Column(rc),
            ) = (om, rm)
            {
                if let (Some(oe), Some(re)) = (oc.derived_expr, rc.derived_expr) {
                    pair_exprs(oe, re, &orig.arena, &resolved.arena, &mut tables);
                }
            }
        }
        for (ocase, rcase) in oreg.cases.iter().zip(rreg.cases.iter()) {
            for (om, rm) in ocase.members.iter().zip(rcase.members.iter()) {
                if let (
                    dekker_front::ast::RegionMember::Column(oc),
                    dekker_front::ast::RegionMember::Column(rc),
                ) = (om, rm)
                {
                    if let (Some(oe), Some(re)) = (oc.derived_expr, rc.derived_expr) {
                        pair_exprs(oe, re, &orig.arena, &resolved.arena, &mut tables);
                    }
                }
            }
        }
    }
    for (oeff, reff) in orig.effects.iter().zip(resolved.effects.iter()) {
        for (om, rm) in oeff.methods.iter().zip(reff.methods.iter()) {
            pair_contract_slices(
                &om.contracts,
                &rm.contracts,
                &orig.arena,
                &resolved.arena,
                &mut tables,
            );
        }
    }
    for (oif, rif) in orig.interfaces.iter().zip(resolved.interfaces.iter()) {
        for (om, rm) in oif.methods.iter().zip(rif.methods.iter()) {
            pair_contract_slices(
                &om.contracts,
                &rm.contracts,
                &orig.arena,
                &resolved.arena,
                &mut tables,
            );
        }
    }
    for (oimp, rimp) in orig.implements.iter().zip(resolved.implements.iter()) {
        for (om, rm) in oimp.methods.iter().zip(rimp.methods.iter()) {
            pair_contract_slices(
                &om.contracts,
                &rm.contracts,
                &orig.arena,
                &resolved.arena,
                &mut tables,
            );
            if let (FnBody::Block(os), FnBody::Block(rs)) = (&om.body, &rm.body) {
                pair_stmt_slices(os, rs, &orig.arena, &resolved.arena, &mut tables);
            }
        }
    }
    for (of, rf) in orig.functions.iter().zip(resolved.functions.iter()) {
        pair_contract_slices(
            &of.contracts,
            &rf.contracts,
            &orig.arena,
            &resolved.arena,
            &mut tables,
        );
        if let (FnBody::Block(os), FnBody::Block(rs)) = (&of.body, &rf.body) {
            pair_stmt_slices(os, rs, &orig.arena, &resolved.arena, &mut tables);
        }
    }
    for (of, rf) in orig.lattices.iter().zip(resolved.lattices.iter()) {
        pair_contract_slices(
            &of.contracts,
            &rf.contracts,
            &orig.arena,
            &resolved.arena,
            &mut tables,
        );
        if let (FnBody::Block(os), FnBody::Block(rs)) = (&of.body, &rf.body) {
            pair_stmt_slices(os, rs, &orig.arena, &resolved.arena, &mut tables);
        }
    }
    for (op, rp) in orig.pipelines.iter().zip(resolved.pipelines.iter()) {
        pair_stmt_slices(
            &op.steps,
            &rp.steps,
            &orig.arena,
            &resolved.arena,
            &mut tables,
        );
    }
    for (over, rver) in orig.verifies.iter().zip(resolved.verifies.iter()) {
        pair_stmt_slices(
            &over.body,
            &rver.body,
            &orig.arena,
            &resolved.arena,
            &mut tables,
        );
    }
    pair_stmt_slices(
        &orig.top_stmts,
        &resolved.top_stmts,
        &orig.arena,
        &resolved.arena,
        &mut tables,
    );

    // Fallback only if `resolved` was not produced by `visibility::resolve_package_visibility`
    if resolved.effects.is_empty() && !orig.effects.is_empty() {
        for eff in &orig.effects {
            let mut eff_cloned: EffectDecl = eff.clone();
            for meth in &mut eff_cloned.methods {
                meth.contracts = remap_contracts_with_tables(
                    &meth.contracts,
                    &orig.arena,
                    &mut resolved.arena,
                    &mut tables,
                );
            }
            resolved.effects.push(eff_cloned);
        }
    }
    if resolved.verifies.is_empty() && !orig.verifies.is_empty() {
        for ver in &orig.verifies {
            let body = ver
                .body
                .iter()
                .map(|&sid| {
                    remap_stmt_with_tables(sid, &orig.arena, &mut resolved.arena, &mut tables)
                })
                .collect();
            resolved.verifies.push(VerifyBlockDecl {
                name: ver.name.clone(),
                body,
                span: ver.span,
            });
        }
    }
    if resolved.top_stmts.is_empty() && !orig.top_stmts.is_empty() {
        for &tsid in &orig.top_stmts {
            let mapped_sid =
                remap_stmt_with_tables(tsid, &orig.arena, &mut resolved.arena, &mut tables);
            resolved.top_stmts.push(mapped_sid);
        }
    }

    // Transfer name-keyed `.bck` schema & function metadata (honoring any private-symbol mangling)
    let mut struct_renames: BTreeMap<String, String> = BTreeMap::new();
    for (os, rs) in orig.structs.iter().zip(resolved.structs.iter()) {
        struct_renames.insert(os.name.clone(), rs.name.clone());
    }
    for (orig_name, schema_meta) in &orig.arena.bck_schema_meta {
        let target_name = struct_renames
            .get(orig_name)
            .cloned()
            .unwrap_or_else(|| orig_name.clone());
        let mut remapped_meta = remap_bck_schema_meta(
            schema_meta,
            &struct_renames,
            &orig.arena,
            &mut resolved.arena,
            &mut tables,
        );
        for fm in remapped_meta.field_meta.values_mut() {
            fm.type_meta = rewrite_bck_type_meta_names(&fm.type_meta, &type_renames);
        }
        resolved
            .arena
            .bck_schema_meta
            .insert(target_name, remapped_meta);
    }

    let mut fn_renames: BTreeMap<String, String> = BTreeMap::new();
    for (of, rf) in orig.functions.iter().zip(resolved.functions.iter()) {
        fn_renames.insert(of.name.clone(), rf.name.clone());
    }
    for (of, rf) in orig.lattices.iter().zip(resolved.lattices.iter()) {
        fn_renames.insert(of.name.clone(), rf.name.clone());
    }
    for (orig_eff, merged_eff) in &effect_renames {
        if let Some(eff_decl) = orig.effects.iter().find(|e| &e.name == orig_eff) {
            for meth in &eff_decl.methods {
                fn_renames.insert(
                    format!("{orig_eff}.{}", meth.name),
                    format!("{merged_eff}.{}", meth.name),
                );
            }
        }
    }
    for (orig_fn, fmeta) in &orig.arena.bck_fn_meta {
        let target_fn = fn_renames
            .get(orig_fn)
            .cloned()
            .unwrap_or_else(|| orig_fn.clone());
        let mut cloned_meta = fmeta.clone();
        for cap in &mut cloned_meta.using_caps {
            if let Some(renamed_eff) = effect_renames.get(cap.as_str()) {
                *cap = renamed_eff.clone();
            }
        }
        resolved.arena.bck_fn_meta.insert(target_fn, cloned_meta);
    }
    for (orig_fn, rmeta) in &orig.arena.bck_ret_meta {
        let target_fn = fn_renames
            .get(orig_fn)
            .cloned()
            .unwrap_or_else(|| orig_fn.clone());
        resolved
            .arena
            .bck_ret_meta
            .insert(target_fn, rewrite_bck_type_meta_names(rmeta, &type_renames));
    }
    for ((orig_fn, idx), pmeta) in &orig.arena.bck_param_meta {
        let target_fn = fn_renames
            .get(orig_fn)
            .cloned()
            .unwrap_or_else(|| orig_fn.clone());
        let remapped_pmeta = BckParamMeta {
            type_meta: rewrite_bck_type_meta_names(&pmeta.type_meta, &type_renames),
            is_named_flag: pmeta.is_named_flag,
            default_init: pmeta.default_init.map(|eid| {
                remap_expr_with_tables(eid, &orig.arena, &mut resolved.arena, &mut tables)
            }),
        };
        resolved
            .arena
            .bck_param_meta
            .insert((target_fn, *idx), remapped_pmeta);
    }

    // Transfer `StmtId`- and `ExprId`-keyed `.bck` side-tables for paired declarations
    transfer_arena_bck_id_side_tables(&orig.arena, &mut resolved.arena, &mut tables);
    if !type_renames.is_empty() {
        for lmeta in resolved.arena.bck_local_meta.values_mut() {
            *lmeta = rewrite_bck_type_meta_names(lmeta, &type_renames);
        }
    }
}

fn rewrite_bck_type_meta_names(
    meta: &dekker_front::ast::BckTypeMeta,
    renames: &BTreeMap<String, String>,
) -> dekker_front::ast::BckTypeMeta {
    if renames.is_empty() || meta.type_args.is_empty() {
        return meta.clone();
    }
    let mut out = meta.clone();
    out.type_args = out
        .type_args
        .iter()
        .map(|arg| replace_identifiers_in_type_text(arg, renames))
        .collect();
    out
}

fn replace_identifiers_in_type_text(text: &str, renames: &BTreeMap<String, String>) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &text[start..i];
            let preceded_by_at_or_dot = start > 0 && matches!(bytes[start - 1], b'@' | b'.');
            if !preceded_by_at_or_dot {
                if let Some(rep) = renames.get(ident) {
                    out.push_str(rep);
                    continue;
                }
            }
            out.push_str(ident);
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn remap_bck_schema_meta(
    meta: &BckSchemaMeta,
    struct_renames: &BTreeMap<String, String>,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> BckSchemaMeta {
    let pick_source = meta.pick_source.as_ref().map(|(base, picked)| {
        let target_base = struct_renames
            .get(base)
            .cloned()
            .unwrap_or_else(|| base.clone());
        (target_base, picked.clone())
    });
    let invariants = remap_contracts_with_tables(&meta.invariants, src, dst, tables);
    let mut field_meta = BTreeMap::new();
    for (fname, fm) in &meta.field_meta {
        field_meta.insert(
            fname.clone(),
            BckFieldMeta {
                type_meta: fm.type_meta.clone(),
                default_init: fm
                    .default_init
                    .map(|eid| remap_expr_with_tables(eid, src, dst, tables)),
                since_version: fm.since_version,
            },
        );
    }
    BckSchemaMeta {
        is_schema: meta.is_schema,
        invariants,
        pick_source,
        field_meta,
    }
}

fn transfer_arena_bck_id_side_tables(src: &AstArena, dst: &mut AstArena, tables: &mut RemapTables) {
    for &eid in &src.hole_exprs {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.hole_exprs.insert(mapped);
        }
    }
    for &eid in &src.some_exprs {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.some_exprs.insert(mapped);
        }
    }
    for (&eid, unit) in &src.expr_unit_tags {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.expr_unit_tags.insert(mapped, unit.clone());
        }
    }
    for &eid in &src.link_deref_exprs {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.link_deref_exprs.insert(mapped);
        }
    }
    let morph_entries: Vec<(ExprId, ExprId, String)> = src
        .morph_exprs
        .iter()
        .map(|(&eid, (se, st))| (eid, *se, st.clone()))
        .collect();
    for (eid, src_expr, state) in morph_entries {
        if let Some(&mapped_eid) = tables.expr_map.get(&eid) {
            let mapped_src = remap_expr_with_tables(src_expr, src, dst, tables);
            dst.morph_exprs.insert(mapped_eid, (mapped_src, state));
        }
    }
    for (&eid, labels) in &src.call_arg_labels {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.call_arg_labels.insert(mapped, labels.clone());
        }
    }
    for &eid in &src.pipe_exprs {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.pipe_exprs.insert(mapped);
        }
    }
    for &eid in &src.pipe_try_exprs {
        if let Some(&mapped) = tables.expr_map.get(&eid) {
            dst.pipe_try_exprs.insert(mapped);
        }
    }

    for &sid in &src.must_stmts {
        if let Some(&mapped) = tables.stmt_map.get(&sid) {
            dst.must_stmts.insert(mapped);
        }
    }
    for &sid in &src.when_stmts {
        if let Some(&mapped) = tables.stmt_map.get(&sid) {
            dst.when_stmts.insert(mapped);
        }
    }
    for &sid in &src.fail_stmts {
        if let Some(&mapped) = tables.stmt_map.get(&sid) {
            dst.fail_stmts.insert(mapped);
        }
    }
    for &sid in &src.check_stmts {
        if let Some(&mapped) = tables.stmt_map.get(&sid) {
            dst.check_stmts.insert(mapped);
        }
    }
    let handle_entries: Vec<(StmtId, ExprId, String)> = src
        .handle_stmts
        .iter()
        .map(|(&sid, (he, h))| (sid, *he, h.clone()))
        .collect();
    for (sid, h_expr, handler) in handle_entries {
        if let Some(&mapped_sid) = tables.stmt_map.get(&sid) {
            let mapped_hexpr = remap_expr_with_tables(h_expr, src, dst, tables);
            dst.handle_stmts.insert(mapped_sid, (mapped_hexpr, handler));
        }
    }
    for &sid in &src.explicit_mut_locals {
        if let Some(&mapped) = tables.stmt_map.get(&sid) {
            dst.explicit_mut_locals.insert(mapped);
        }
    }
    for (&(sid, arm_idx), vb) in &src.switch_variant_bindings {
        if let Some(&mapped_sid) = tables.stmt_map.get(&sid) {
            dst.switch_variant_bindings
                .insert((mapped_sid, arm_idx), vb.clone());
        }
    }
    for (&sid, lmeta) in &src.bck_local_meta {
        if let Some(&mapped_sid) = tables.stmt_map.get(&sid) {
            dst.bck_local_meta.insert(mapped_sid, lmeta.clone());
        }
    }
}

fn merge_modules(
    ordered: &[(&Module, bool)],
    entry_namespace: &str,
    manifest: &DekkerManifest,
    diags: &mut DiagnosticBag,
) -> Module {
    let mut prepared: Vec<Module> = ordered
        .iter()
        .map(|&(m, _)| {
            let mut cloned = m.clone();
            synchronize_bck_exports_to_pub(&mut cloned);
            cloned
        })
        .collect();

    // Shift byte-offset spans across multi-module packages monotonically (`0` for module 0,
    // `prev_max_end + 1024` for subsequent modules) so `bck_type_meta_by_span` keys and
    // declaration spans from separate files never collide at offset 0.
    if prepared.len() > 1 {
        let mut next_span_offset: u32 = 0;
        for (idx, m) in prepared.iter_mut().enumerate() {
            let offset = if idx == 0 { 0 } else { next_span_offset };
            let max_end = shift_module_spans(m, offset);
            next_span_offset = max_end.saturating_add(1024);
        }
    }

    let mut clean_const_names: BTreeSet<String> = BTreeSet::new();
    for m in &prepared {
        if m.syntax_style == SyntaxStyle::Clean {
            for c in &m.consts {
                clean_const_names.insert(c.name.clone());
            }
        }
    }

    let prepared_refs: Vec<(&Module, bool)> = prepared
        .iter()
        .zip(ordered.iter().map(|&(_, is_dep)| is_dep))
        .collect();
    let mut vis_diags = DiagnosticBag::new();
    let mut resolved_modules =
        crate::visibility::resolve_package_visibility(&prepared_refs, &mut vis_diags);
    for d in vis_diags.items() {
        let is_clean_screaming_const = d.code == "DK-E012"
            && d.message.starts_with("module constant `")
            && clean_const_names
                .iter()
                .any(|cname| d.message.contains(&format!("`{cname}`")));
        if !is_clean_screaming_const {
            diags.push(d.clone());
        }
    }

    for (orig, resolved) in prepared.iter_mut().zip(resolved_modules.iter_mut()) {
        reattach_bck_metadata(orig, resolved);
    }

    // Stamp `.bck` `StructDecl` and `FnDecl` items with `__bck_origin_ns` in multi-module
    // packages so `bck_check` enforces cross-module `schema` opacity (`DK-E333`) while
    // permitting a module's own functions to construct/access its own `pub schema`.
    if resolved_modules.len() > 1 {
        for m in &mut resolved_modules {
            if m.syntax_style == SyntaxStyle::Clean {
                let ns = m.namespace.clone();
                for st in &mut m.structs {
                    stamp_bck_origin_ns(&mut st.attrs, &ns);
                }
                for f in &mut m.functions {
                    stamp_bck_origin_ns(&mut f.attrs, &ns);
                }
                for f in &mut m.lattices {
                    stamp_bck_origin_ns(&mut f.attrs, &ns);
                }
            }
        }
    }

    let entry_style = resolved_modules
        .iter()
        .zip(ordered.iter().map(|&(_, is_dep)| is_dep))
        .rev()
        .find(|&(m, is_dep)| !is_dep && m.namespace == entry_namespace)
        .or_else(|| {
            resolved_modules
                .iter()
                .zip(ordered.iter().map(|&(_, is_dep)| is_dep))
                .rev()
                .find(|&(_, is_dep)| !is_dep)
        })
        .map_or(SyntaxStyle::Classic, |(m, _)| m.syntax_style);

    if entry_style == SyntaxStyle::Clean {
        for m in &resolved_modules {
            if let Some(offending_span) = first_classic_only_decl_span(m) {
                diags.error(
                    "DK-E215",
                    "dialect",
                    format!(
                        "cannot link Classic `.dk` `region`/`pipeline`/`migrate`/`lattice` declarations from module `{}` into `.bck`-entry binary `{entry_namespace}`; cross-dialect SoA region/pipeline linking requires the `BCAST` RVSDG unifier (Phase 5)",
                        m.namespace
                    ),
                    offending_span,
                );
            }
        }
    } else {
        for m in &mut resolved_modules {
            if m.syntax_style == SyntaxStyle::Clean {
                validate_and_normalize_bck_helper_for_classic_entry(m, entry_namespace, diags);
            }
        }
    }

    let ordered_resolved: Vec<(&Module, bool)> = resolved_modules
        .iter()
        .zip(ordered.iter().map(|&(_, is_dep)| is_dep))
        .collect();

    let merged_profile = ordered_resolved
        .iter()
        .rev()
        .find(|&(m, is_dep)| !is_dep && m.namespace == entry_namespace && m.profile.is_some())
        .or_else(|| {
            ordered_resolved
                .iter()
                .rev()
                .find(|&(m, is_dep)| !is_dep && m.profile.is_some())
        })
        .and_then(|&(m, _)| m.profile);
    let merged_exports = ordered_resolved
        .iter()
        .rev()
        .find(|&(m, is_dep)| !is_dep && m.namespace == entry_namespace && !m.exports.is_empty())
        .map(|&(m, _)| m.exports.clone())
        .unwrap_or_default();

    let mut merged = Module {
        syntax_style: entry_style,
        profile: merged_profile,
        namespace: entry_namespace.to_string(),
        exports: merged_exports,
        visibility_resolved: true,
        ..Module::default()
    };

    // Synthesize unified [ModulePolicy] honoring package [policy] + root module overrides
    let mut det = manifest.policy.deterministic;
    let mut ct = manifest.policy.constant_time;
    let mut ndg = manifest.policy.no_dynamic_growth;
    let mut max_stack = manifest.policy.max_stack_bytes;
    let mut max_memory = manifest.policy.max_memory_bytes;
    let mut max_solver = manifest.policy.max_solver_ms;
    let mut forbid = manifest.policy.forbid_capabilities.clone();
    let mut env_name = if manifest.package.environment.is_empty() {
        "Std.Env.Sys".to_string()
    } else {
        manifest.package.environment.clone()
    };

    for &(m, is_dep) in &ordered_resolved {
        if is_dep {
            continue;
        }
        for arg in &m.policy {
            let Some(ref key) = arg.key else {
                continue;
            };
            match key.as_str() {
                "Environment" => env_name = arg.value.clone(),
                "Deterministic" if arg.value == "true" => det = true,
                "ConstantTime" if arg.value == "true" => ct = true,
                "NoDynamicGrowth" if arg.value == "true" => ndg = true,
                "MaxStackBytes" => {
                    if let Ok(v) = arg.value.replace('_', "").parse::<u32>() {
                        max_stack = Some(match max_stack {
                            Some(cur) => cur.min(v),
                            None => v,
                        });
                    }
                }
                "MaxMemoryBytes" => {
                    if let Ok(v) = arg.value.replace('_', "").parse::<u64>() {
                        max_memory = Some(match max_memory {
                            Some(cur) => cur.min(v),
                            None => v,
                        });
                    }
                }
                "MaxSolverMs" => {
                    if let Ok(v) = arg.value.replace('_', "").parse::<u32>() {
                        max_solver = Some(match max_solver {
                            Some(cur) => cur.min(v),
                            None => v,
                        });
                    }
                }
                "ForbidCapabilities" => {
                    let trimmed = arg
                        .value
                        .trim()
                        .trim_start_matches('[')
                        .trim_end_matches(']');
                    for item in trimmed.split(',') {
                        let clean = item.trim();
                        if !clean.is_empty() {
                            let cap = clean.strip_prefix("Capability.").unwrap_or(clean);
                            forbid.insert(cap.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    merged.policy.push(AttrArg {
        key: Some("Environment".to_string()),
        value: env_name,
    });
    if !forbid.is_empty() {
        let caps: Vec<String> = forbid.iter().map(|c| format!("Capability.{}", c)).collect();
        merged.policy.push(AttrArg {
            key: Some("ForbidCapabilities".to_string()),
            value: format!("[{}]", caps.join(", ")),
        });
    }
    merged.policy.push(AttrArg {
        key: Some("Deterministic".to_string()),
        value: if det { "true" } else { "false" }.to_string(),
    });
    if ct {
        merged.policy.push(AttrArg {
            key: Some("ConstantTime".to_string()),
            value: "true".to_string(),
        });
    }
    merged.policy.push(AttrArg {
        key: Some("NoDynamicGrowth".to_string()),
        value: if ndg { "true" } else { "false" }.to_string(),
    });
    if let Some(ms) = max_stack {
        merged.policy.push(AttrArg {
            key: Some("MaxStackBytes".to_string()),
            value: ms.to_string(),
        });
    }
    if let Some(mm) = max_memory {
        merged.policy.push(AttrArg {
            key: Some("MaxMemoryBytes".to_string()),
            value: mm.to_string(),
        });
    }
    if let Some(ms) = max_solver {
        merged.policy.push(AttrArg {
            key: Some("MaxSolverMs".to_string()),
            value: ms.to_string(),
        });
    }

    if ndg {
        for &(m, _) in &ordered_resolved {
            for r in &m.regions {
                if let Some(attr) = r.attrs.iter().find(|a| a.name == "Resizable") {
                    if !diags
                        .items()
                        .iter()
                        .any(|d| d.code == "DK-E707" && d.span == attr.span)
                    {
                        diags.error(
                            "DK-E707",
                            "policy",
                            format!(
                                "region `{}` in module `{}` declares `[Resizable]`, which is forbidden when `NoDynamicGrowth = true`",
                                r.name, m.namespace
                            ),
                            attr.span,
                        );
                    }
                }
            }
        }
    }

    // Merge all declarations in topological order, remapping AST arena IDs & `.bck` side-tables cleanly
    let mut seen_units: BTreeSet<String> = BTreeSet::new();
    let mut seen_states: BTreeSet<String> = BTreeSet::new();
    for &(m, is_dep) in &ordered_resolved {
        let mut tables = RemapTables::default();

        for u in &m.units {
            if seen_units.insert(u.name.clone()) {
                merged.units.push(u.clone());
            }
        }
        merged.type_aliases.extend(m.type_aliases.iter().cloned());
        for c in &m.consts {
            let mut remapped = c.clone();
            remapped.init =
                remap_expr_with_tables(c.init, &m.arena, &mut merged.arena, &mut tables);
            merged.consts.push(remapped);
        }
        for st in &m.states {
            if seen_states.insert(st.name.clone()) {
                merged.states.push(st.clone());
            }
        }
        merged.variants.extend(m.variants.iter().cloned());
        for eff in &m.effects {
            let mut eff_cloned = eff.clone();
            for meth in &mut eff_cloned.methods {
                meth.contracts = remap_contracts_with_tables(
                    &meth.contracts,
                    &m.arena,
                    &mut merged.arena,
                    &mut tables,
                );
            }
            merged.effects.push(eff_cloned);
        }
        merged.enums.extend(m.enums.iter().cloned());
        merged.structs.extend(m.structs.iter().cloned());
        for cols in &m.columns {
            let mut c_cloned = cols.clone();
            for col in &mut c_cloned.columns {
                col.derived_expr = col
                    .derived_expr
                    .map(|e| remap_expr_with_tables(e, &m.arena, &mut merged.arena, &mut tables));
            }
            merged.columns.push(c_cloned);
        }
        for iface in &m.interfaces {
            let mut iface_cloned = iface.clone();
            for meth in &mut iface_cloned.methods {
                meth.contracts = remap_contracts_with_tables(
                    &meth.contracts,
                    &m.arena,
                    &mut merged.arena,
                    &mut tables,
                );
            }
            merged.interfaces.push(iface_cloned);
        }
        merged.protocols.extend(m.protocols.iter().cloned());
        merged.phases.extend(m.phases.iter().cloned());
        for reg in &m.regions {
            let mut r_cloned = reg.clone();
            for member in &mut r_cloned.members {
                if let dekker_front::ast::RegionMember::Column(col) = member {
                    col.derived_expr = col.derived_expr.map(|e| {
                        remap_expr_with_tables(e, &m.arena, &mut merged.arena, &mut tables)
                    });
                }
            }
            for case_decl in &mut r_cloned.cases {
                for member in &mut case_decl.members {
                    if let dekker_front::ast::RegionMember::Column(col) = member {
                        col.derived_expr = col.derived_expr.map(|e| {
                            remap_expr_with_tables(e, &m.arena, &mut merged.arena, &mut tables)
                        });
                    }
                }
            }
            merged.regions.push(r_cloned);
        }

        for imp in &m.implements {
            let mut imp_cloned = imp.clone();
            imp_cloned.methods = imp
                .methods
                .iter()
                .map(|meth| remap_fn_with_tables(meth, &m.arena, &mut merged.arena, &mut tables))
                .collect();
            merged.implements.push(imp_cloned);
        }

        for f in &m.functions {
            let remapped = remap_fn_with_tables(f, &m.arena, &mut merged.arena, &mut tables);
            merged.functions.push(remapped);
        }

        for f in &m.lattices {
            let remapped = remap_fn_with_tables(f, &m.arena, &mut merged.arena, &mut tables);
            merged.lattices.push(remapped);
        }

        for p in &m.pipelines {
            let mut p_cloned = p.clone();
            p_cloned.steps = p
                .steps
                .iter()
                .map(|&sid| remap_stmt_with_tables(sid, &m.arena, &mut merged.arena, &mut tables))
                .collect();
            merged.pipelines.push(p_cloned);
        }

        for mig in &m.migrations {
            let mut mig_cloned = mig.clone();
            for clause in &mut mig_cloned.clauses {
                match clause {
                    dekker_front::ast::MigrateClause::Add { expr, .. }
                    | dekker_front::ast::MigrateClause::Transform { expr, .. } => {
                        *expr =
                            remap_expr_with_tables(*expr, &m.arena, &mut merged.arena, &mut tables);
                    }
                    dekker_front::ast::MigrateClause::Keep { .. }
                    | dekker_front::ast::MigrateClause::Rename { .. }
                    | dekker_front::ast::MigrateClause::Drop { .. } => {}
                }
            }
            mig_cloned.contracts = remap_contracts_with_tables(
                &mig.contracts,
                &m.arena,
                &mut merged.arena,
                &mut tables,
            );
            merged.migrations.push(mig_cloned);
        }

        if !is_dep {
            merged.claims.extend(m.claims.iter().cloned());
            for ver in &m.verifies {
                let body = ver
                    .body
                    .iter()
                    .map(|&sid| {
                        remap_stmt_with_tables(sid, &m.arena, &mut merged.arena, &mut tables)
                    })
                    .collect();
                merged.verifies.push(VerifyBlockDecl {
                    name: ver.name.clone(),
                    body,
                    span: ver.span,
                });
            }
            for &tsid in &m.top_stmts {
                let mapped_sid =
                    remap_stmt_with_tables(tsid, &m.arena, &mut merged.arena, &mut tables);
                merged.top_stmts.push(mapped_sid);
            }
        }

        // Merge name-keyed & span-keyed `.bck` `AstArena` metadata
        let empty_renames = BTreeMap::new();
        for (sname, smeta) in &m.arena.bck_schema_meta {
            let remapped_meta = remap_bck_schema_meta(
                smeta,
                &empty_renames,
                &m.arena,
                &mut merged.arena,
                &mut tables,
            );
            merged
                .arena
                .bck_schema_meta
                .insert(sname.clone(), remapped_meta);
        }
        for (fname, fmeta) in &m.arena.bck_fn_meta {
            merged
                .arena
                .bck_fn_meta
                .insert(fname.clone(), fmeta.clone());
        }
        for (fname, rmeta) in &m.arena.bck_ret_meta {
            merged
                .arena
                .bck_ret_meta
                .insert(fname.clone(), rmeta.clone());
        }
        for ((fname, idx), pmeta) in &m.arena.bck_param_meta {
            let remapped_pmeta = BckParamMeta {
                type_meta: pmeta.type_meta.clone(),
                is_named_flag: pmeta.is_named_flag,
                default_init: pmeta.default_init.map(|eid| {
                    remap_expr_with_tables(eid, &m.arena, &mut merged.arena, &mut tables)
                }),
            };
            merged
                .arena
                .bck_param_meta
                .insert((fname.clone(), *idx), remapped_pmeta);
        }
        for (&span_key, tmeta) in &m.arena.bck_type_meta_by_span {
            merged
                .arena
                .bck_type_meta_by_span
                .insert(span_key, tmeta.clone());
        }
    }

    merged
}

const BCK_ORIGIN_NS_ATTR: &str = "__bck_origin_ns";

fn stamp_bck_origin_ns(attrs: &mut Vec<dekker_front::ast::Attr>, ns: &str) {
    if !attrs.iter().any(|a| a.name == BCK_ORIGIN_NS_ATTR) {
        attrs.push(dekker_front::ast::Attr {
            name: BCK_ORIGIN_NS_ATTR.to_string(),
            args: vec![AttrArg {
                key: None,
                value: ns.to_string(),
            }],
            span: Span::default(),
        });
    }
}

fn first_classic_only_decl_span(m: &Module) -> Option<Span> {
    m.regions
        .first()
        .map(|r| r.span)
        .or_else(|| m.pipelines.first().map(|p| p.span))
        .or_else(|| m.migrations.first().map(|mig| mig.span))
        .or_else(|| m.lattices.first().map(|l| l.span))
}

fn is_bck_only_codegen_type_name(name: &str) -> bool {
    matches!(
        name,
        "topology"
            | "Topology"
            | "Columnar"
            | "Link"
            | "Link32"
            | "Coord32"
            | "SealedPool"
            | "Pool"
            | "Slice"
            | "Mmio"
            | "SpscRing"
            | "Conserved"
            | "ReadFile"
            | "WriteFile"
            | "ReadDir"
            | "WriteDir"
            | "NetEndpoint"
            | "MonoClock"
            | "UtcClock"
            | "TaiClock"
    )
}

fn has_bck_only_type_meta(meta: Option<&dekker_front::ast::BckTypeMeta>) -> bool {
    meta.is_some_and(|m| m.is_secret || m.brand.is_some() || m.state_tag.is_some())
}

fn type_ref_uses_bck_only_codegen(
    ty: &dekker_front::ast::TypeRef,
    explicit_meta: Option<&dekker_front::ast::BckTypeMeta>,
    arena: &AstArena,
) -> bool {
    if is_bck_only_codegen_type_name(&ty.name) {
        return true;
    }
    let span_meta = (ty.span.start != 0 || ty.span.end != 0)
        .then(|| {
            arena
                .bck_type_meta_by_span
                .get(&(ty.span.start, ty.span.end))
        })
        .flatten();
    if has_bck_only_type_meta(explicit_meta) || has_bck_only_type_meta(span_meta) {
        return true;
    }
    if let Some(err) = &ty.error_ty {
        if type_ref_uses_bck_only_codegen(err, None, arena) {
            return true;
        }
    }
    false
}

fn normalize_bck_scalar_type_ref_for_classic(ty: &mut dekker_front::ast::TypeRef) {
    match ty.name.as_str() {
        "unit" => ty.name = "void".to_string(),
        "usize" => ty.name = "u64".to_string(),
        "isize" => ty.name = "i64".to_string(),
        _ => {}
    }
    if let Some(err) = &mut ty.error_ty {
        normalize_bck_scalar_type_ref_for_classic(err);
    }
}

fn validate_and_normalize_bck_helper_for_classic_entry(
    m: &mut Module,
    entry_namespace: &str,
    diags: &mut DiagnosticBag,
) {
    let mut bad_span: Option<(Span, &'static str)> = None;
    if let Some(v) = m.variants.first() {
        bad_span = Some((v.span, "`variant` ADT"));
    } else if let Some(eff) = m.effects.first() {
        bad_span = Some((eff.span, "`effect` declaration"));
    }

    if bad_span.is_none() {
        for ta in &m.type_aliases {
            if type_ref_uses_bck_only_codegen(&ta.base_ty, None, &m.arena) {
                bad_span = Some((ta.span, "`.bck`-only container/brand/secret type alias"));
                break;
            }
        }
    }
    if bad_span.is_none() {
        for c in &m.consts {
            if type_ref_uses_bck_only_codegen(&c.ty, None, &m.arena) {
                bad_span = Some((c.span, "`.bck`-only container/brand/secret constant"));
                break;
            }
        }
    }
    if bad_span.is_none() {
        for st in &m.structs {
            let smeta = m.arena.bck_schema_meta.get(&st.name);
            if smeta.is_some_and(|sm| sm.pick_source.is_some()) {
                bad_span = Some((st.span, "`schema ... pick [...]` projection"));
                break;
            }
            for f in &st.fields {
                let fmeta = smeta
                    .and_then(|sm| sm.field_meta.get(&f.name))
                    .map(|fm| &fm.type_meta);
                if type_ref_uses_bck_only_codegen(&f.ty, fmeta, &m.arena) {
                    bad_span = Some((
                        f.span,
                        "`.bck`-only `topology`/`Columnar`/`Link`/`Slice`/`secret` schema field",
                    ));
                    break;
                }
            }
            if bad_span.is_some() {
                break;
            }
        }
    }
    if bad_span.is_none() {
        for f in &m.functions {
            if m.arena
                .bck_fn_meta
                .get(&f.name)
                .is_some_and(|fm| !fm.brands.is_empty())
            {
                bad_span = Some((f.span, "`@Brand`-polymorphic `.bck` function"));
                break;
            }
            let rmeta = m.arena.bck_ret_meta.get(&f.name);
            if type_ref_uses_bck_only_codegen(&f.ret_ty, rmeta, &m.arena) {
                bad_span = Some((
                    f.span,
                    "`.bck`-only `topology`/`Columnar`/`Link`/`Slice`/`secret`/typestate return type",
                ));
                break;
            }
            for (idx, p) in f.params.iter().enumerate() {
                let pmeta = m
                    .arena
                    .bck_param_meta
                    .get(&(f.name.clone(), idx))
                    .map(|pm| &pm.type_meta);
                if type_ref_uses_bck_only_codegen(&p.ty, pmeta, &m.arena) {
                    bad_span = Some((
                        p.span,
                        "`.bck`-only `topology`/`Columnar`/`Link`/`Slice`/`secret`/typestate parameter",
                    ));
                    break;
                }
            }
            if bad_span.is_some() {
                break;
            }
        }
    }
    if bad_span.is_none() {
        if let Some(&eid) = m
            .arena
            .link_deref_exprs
            .iter()
            .next()
            .or_else(|| m.arena.morph_exprs.keys().next())
        {
            bad_span = Some((
                m.arena.expr_span(eid),
                "`.bck`-only `~>` / `@State` expression",
            ));
        } else if let Some(&sid) = m.arena.handle_stmts.keys().next() {
            bad_span = Some((
                m.arena.stmt_span(sid),
                "`.bck`-only `handle ... with` statement",
            ));
        }
    }

    if let Some((span, what)) = bad_span {
        diags.error(
            "DK-E215",
            "dialect",
            format!(
                "cannot link {what} from `.bck` module `{}` into Classic `.dk`-entry binary `{entry_namespace}`; cross-dialect codegen requires the `BCAST` RVSDG unifier (Phase 5)",
                m.namespace
            ),
            span,
        );
        return;
    }

    for ta in &mut m.type_aliases {
        normalize_bck_scalar_type_ref_for_classic(&mut ta.base_ty);
    }
    for c in &mut m.consts {
        normalize_bck_scalar_type_ref_for_classic(&mut c.ty);
    }
    for st in &mut m.structs {
        for gp in &mut st.generic_params {
            if let dekker_front::ast::GenericParam::Const {
                ty: Some(ref mut t),
                ..
            } = gp
            {
                normalize_bck_scalar_type_ref_for_classic(t);
            }
        }
        for f in &mut st.fields {
            normalize_bck_scalar_type_ref_for_classic(&mut f.ty);
        }
    }
    for f in &mut m.functions {
        normalize_bck_scalar_type_ref_for_classic(&mut f.ret_ty);
        for gp in &mut f.generic_params {
            if let dekker_front::ast::GenericParam::Const {
                ty: Some(ref mut t),
                ..
            } = gp
            {
                normalize_bck_scalar_type_ref_for_classic(t);
            }
        }
        for p in &mut f.params {
            normalize_bck_scalar_type_ref_for_classic(&mut p.ty);
        }
    }
    for stmt in &mut m.arena.stmts {
        if let Stmt::VarDecl {
            ty: Some(ref mut t),
            ..
        } = stmt
        {
            normalize_bck_scalar_type_ref_for_classic(t);
        }
    }
    for expr in &mut m.arena.exprs {
        if let Expr::Lambda { params, .. } = expr {
            for lp in params {
                if let Some(ref mut t) = lp.ty {
                    normalize_bck_scalar_type_ref_for_classic(t);
                }
            }
        }
    }
}

fn shift_span_in_place(sp: &mut Span, offset: u32, max_end: &mut u32) {
    if sp.start != 0 || sp.end != 0 {
        sp.start = sp.start.saturating_add(offset);
        sp.end = sp.end.saturating_add(offset);
    }
    if sp.end > *max_end {
        *max_end = sp.end;
    }
}

fn shift_attrs_in_place(attrs: &mut [dekker_front::ast::Attr], offset: u32, max_end: &mut u32) {
    for a in attrs {
        shift_span_in_place(&mut a.span, offset, max_end);
    }
}

fn shift_type_ref_in_place(ty: &mut dekker_front::ast::TypeRef, offset: u32, max_end: &mut u32) {
    shift_span_in_place(&mut ty.span, offset, max_end);
    if let Some(err) = &mut ty.error_ty {
        shift_type_ref_in_place(err, offset, max_end);
    }
}

fn shift_generic_params_in_place(
    params: &mut [dekker_front::ast::GenericParam],
    offset: u32,
    max_end: &mut u32,
) {
    for gp in params {
        match gp {
            dekker_front::ast::GenericParam::Type { span, .. } => {
                shift_span_in_place(span, offset, max_end);
            }
            dekker_front::ast::GenericParam::Const { ty, span, .. } => {
                if let Some(t) = ty {
                    shift_type_ref_in_place(t, offset, max_end);
                }
                shift_span_in_place(span, offset, max_end);
            }
        }
    }
}

fn shift_contracts_in_place(contracts: &mut [ContractClause], offset: u32, max_end: &mut u32) {
    for c in contracts {
        shift_span_in_place(&mut c.span, offset, max_end);
    }
}

fn shift_interface_methods_in_place(
    methods: &mut [dekker_front::ast::InterfaceMethodSig],
    offset: u32,
    max_end: &mut u32,
) {
    for m in methods {
        shift_attrs_in_place(&mut m.attrs, offset, max_end);
        shift_type_ref_in_place(&mut m.ret_ty, offset, max_end);
        for p in &mut m.params {
            shift_type_ref_in_place(&mut p.ty, offset, max_end);
            shift_span_in_place(&mut p.span, offset, max_end);
        }
        for eff in &mut m.effects {
            shift_span_in_place(&mut eff.span, offset, max_end);
        }
        shift_contracts_in_place(&mut m.contracts, offset, max_end);
        shift_span_in_place(&mut m.span, offset, max_end);
    }
}

fn shift_column_in_place(col: &mut dekker_front::ast::ColumnDecl, offset: u32, max_end: &mut u32) {
    shift_attrs_in_place(&mut col.attrs, offset, max_end);
    if let Some(ls) = &mut col.lattice_spec {
        shift_span_in_place(&mut ls.span, offset, max_end);
    }
    shift_type_ref_in_place(&mut col.ty, offset, max_end);
    shift_span_in_place(&mut col.span, offset, max_end);
}

fn shift_fn_in_place(f: &mut FnDecl, offset: u32, max_end: &mut u32) {
    shift_attrs_in_place(&mut f.attrs, offset, max_end);
    shift_type_ref_in_place(&mut f.ret_ty, offset, max_end);
    shift_generic_params_in_place(&mut f.generic_params, offset, max_end);
    for p in &mut f.params {
        shift_type_ref_in_place(&mut p.ty, offset, max_end);
        shift_span_in_place(&mut p.span, offset, max_end);
    }
    for w in &mut f.where_preds {
        shift_span_in_place(&mut w.span, offset, max_end);
    }
    for eff in &mut f.effects {
        shift_span_in_place(&mut eff.span, offset, max_end);
    }
    shift_contracts_in_place(&mut f.contracts, offset, max_end);
    shift_span_in_place(&mut f.span, offset, max_end);
}

fn shift_module_spans(m: &mut Module, offset: u32) -> u32 {
    let mut max_end = offset;
    if let Some(sp) = &mut m.policy_span {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    if let Some(sp) = &mut m.namespace_span {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    for (_, sp) in &mut m.exports {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    for (_, _, sp) in &mut m.usings {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    for u in &mut m.units {
        shift_span_in_place(&mut u.span, offset, &mut max_end);
    }
    for ta in &mut m.type_aliases {
        shift_attrs_in_place(&mut ta.attrs, offset, &mut max_end);
        shift_type_ref_in_place(&mut ta.base_ty, offset, &mut max_end);
        shift_span_in_place(&mut ta.span, offset, &mut max_end);
    }
    for c in &mut m.consts {
        shift_type_ref_in_place(&mut c.ty, offset, &mut max_end);
        shift_span_in_place(&mut c.span, offset, &mut max_end);
    }
    for st in &mut m.states {
        shift_span_in_place(&mut st.span, offset, &mut max_end);
    }
    for v in &mut m.variants {
        shift_attrs_in_place(&mut v.attrs, offset, &mut max_end);
        for arm in &mut v.arms {
            for (_, fty) in &mut arm.fields {
                shift_type_ref_in_place(fty, offset, &mut max_end);
            }
            shift_span_in_place(&mut arm.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut v.span, offset, &mut max_end);
    }
    for eff in &mut m.effects {
        shift_attrs_in_place(&mut eff.attrs, offset, &mut max_end);
        shift_interface_methods_in_place(&mut eff.methods, offset, &mut max_end);
        shift_span_in_place(&mut eff.span, offset, &mut max_end);
    }
    for en in &mut m.enums {
        shift_attrs_in_place(&mut en.attrs, offset, &mut max_end);
        for v in &mut en.variants {
            shift_span_in_place(&mut v.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut en.span, offset, &mut max_end);
    }
    for s in &mut m.structs {
        shift_attrs_in_place(&mut s.attrs, offset, &mut max_end);
        shift_generic_params_in_place(&mut s.generic_params, offset, &mut max_end);
        for f in &mut s.fields {
            shift_attrs_in_place(&mut f.attrs, offset, &mut max_end);
            shift_type_ref_in_place(&mut f.ty, offset, &mut max_end);
            shift_span_in_place(&mut f.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut s.span, offset, &mut max_end);
    }
    for cols in &mut m.columns {
        shift_attrs_in_place(&mut cols.attrs, offset, &mut max_end);
        for col in &mut cols.columns {
            shift_column_in_place(col, offset, &mut max_end);
        }
        shift_span_in_place(&mut cols.span, offset, &mut max_end);
    }
    for iface in &mut m.interfaces {
        shift_attrs_in_place(&mut iface.attrs, offset, &mut max_end);
        shift_interface_methods_in_place(&mut iface.methods, offset, &mut max_end);
        shift_span_in_place(&mut iface.span, offset, &mut max_end);
    }
    for proto in &mut m.protocols {
        shift_attrs_in_place(&mut proto.attrs, offset, &mut max_end);
        for st in &mut proto.states {
            shift_span_in_place(&mut st.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut proto.span, offset, &mut max_end);
    }
    for ph in &mut m.phases {
        shift_attrs_in_place(&mut ph.attrs, offset, &mut max_end);
        shift_span_in_place(&mut ph.span, offset, &mut max_end);
    }
    for r in &mut m.regions {
        shift_attrs_in_place(&mut r.attrs, offset, &mut max_end);
        shift_generic_params_in_place(&mut r.generic_params, offset, &mut max_end);
        for mem in &mut r.members {
            match mem {
                dekker_front::ast::RegionMember::Include { span, .. } => {
                    shift_span_in_place(span, offset, &mut max_end);
                }
                dekker_front::ast::RegionMember::Column(col) => {
                    shift_column_in_place(col, offset, &mut max_end);
                }
            }
        }
        for case_decl in &mut r.cases {
            for mem in &mut case_decl.members {
                match mem {
                    dekker_front::ast::RegionMember::Include { span, .. } => {
                        shift_span_in_place(span, offset, &mut max_end);
                    }
                    dekker_front::ast::RegionMember::Column(col) => {
                        shift_column_in_place(col, offset, &mut max_end);
                    }
                }
            }
            shift_span_in_place(&mut case_decl.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut r.span, offset, &mut max_end);
    }
    for imp in &mut m.implements {
        shift_attrs_in_place(&mut imp.attrs, offset, &mut max_end);
        for meth in &mut imp.methods {
            shift_fn_in_place(meth, offset, &mut max_end);
        }
        shift_span_in_place(&mut imp.span, offset, &mut max_end);
    }
    for f in &mut m.functions {
        shift_fn_in_place(f, offset, &mut max_end);
    }
    for f in &mut m.lattices {
        shift_fn_in_place(f, offset, &mut max_end);
    }
    for p in &mut m.pipelines {
        shift_attrs_in_place(&mut p.attrs, offset, &mut max_end);
        for pa in &mut p.params {
            shift_type_ref_in_place(&mut pa.ty, offset, &mut max_end);
            shift_span_in_place(&mut pa.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut p.span, offset, &mut max_end);
    }
    for mig in &mut m.migrations {
        shift_attrs_in_place(&mut mig.attrs, offset, &mut max_end);
        for cl in &mut mig.clauses {
            match cl {
                dekker_front::ast::MigrateClause::Keep { span, .. }
                | dekker_front::ast::MigrateClause::Rename { span, .. }
                | dekker_front::ast::MigrateClause::Drop { span, .. }
                | dekker_front::ast::MigrateClause::Add { span, .. }
                | dekker_front::ast::MigrateClause::Transform { span, .. } => {
                    shift_span_in_place(span, offset, &mut max_end);
                }
            }
        }
        shift_contracts_in_place(&mut mig.contracts, offset, &mut max_end);
        shift_span_in_place(&mut mig.span, offset, &mut max_end);
    }
    for cl in &mut m.claims {
        for v in &mut cl.verifies {
            shift_span_in_place(&mut v.span, offset, &mut max_end);
        }
        shift_span_in_place(&mut cl.span, offset, &mut max_end);
    }
    for ver in &mut m.verifies {
        shift_span_in_place(&mut ver.span, offset, &mut max_end);
    }

    for sp in &mut m.arena.expr_spans {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    for sp in &mut m.arena.stmt_spans {
        shift_span_in_place(sp, offset, &mut max_end);
    }
    for stmt in &mut m.arena.stmts {
        match stmt {
            Stmt::VarDecl {
                ty: Some(ref mut t),
                ..
            } => shift_type_ref_in_place(t, offset, &mut max_end),
            Stmt::Switch { arms, .. } => {
                for a in arms {
                    shift_span_in_place(&mut a.span, offset, &mut max_end);
                }
            }
            Stmt::Foreach { reductions, .. } => {
                for r in reductions {
                    shift_span_in_place(&mut r.span, offset, &mut max_end);
                }
            }
            _ => {}
        }
    }
    for expr in &mut m.arena.exprs {
        match expr {
            Expr::Switch { arms, .. } => {
                for a in arms {
                    shift_span_in_place(&mut a.span, offset, &mut max_end);
                }
            }
            Expr::Query { stages, .. } => {
                for st in stages {
                    shift_span_in_place(&mut st.span, offset, &mut max_end);
                }
            }
            Expr::Lambda { params, .. } => {
                for lp in params {
                    if let Some(t) = &mut lp.ty {
                        shift_type_ref_in_place(t, offset, &mut max_end);
                    }
                    shift_span_in_place(&mut lp.span, offset, &mut max_end);
                }
            }
            _ => {}
        }
    }
    for cs in m.arena.loop_contracts.values_mut() {
        shift_contracts_in_place(cs, offset, &mut max_end);
    }
    for sm in m.arena.bck_schema_meta.values_mut() {
        shift_contracts_in_place(&mut sm.invariants, offset, &mut max_end);
    }

    let old_type_meta = std::mem::take(&mut m.arena.bck_type_meta_by_span);
    for ((s, e), meta) in old_type_meta {
        let key = if s != 0 || e != 0 {
            let ns = s.saturating_add(offset);
            let ne = e.saturating_add(offset);
            if ne > max_end {
                max_end = ne;
            }
            (ns, ne)
        } else {
            (0, 0)
        };
        m.arena.bck_type_meta_by_span.insert(key, meta);
    }

    max_end
}

fn remap_sym(sym: SymId, src: &AstArena, dst: &mut AstArena) -> SymId {
    dst.text.intern(src.text.resolve(sym))
}

fn remap_contract_with_tables(
    c: &ContractClause,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> ContractClause {
    ContractClause {
        kind: c.kind,
        expr: c.expr.map(|e| remap_expr_with_tables(e, src, dst, tables)),
        extra_exprs: c
            .extra_exprs
            .iter()
            .map(|&e| remap_expr_with_tables(e, src, dst, tables))
            .collect(),
        expr_text: c.expr_text.clone(),
        span: c.span,
    }
}

fn remap_contracts_with_tables(
    contracts: &[ContractClause],
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> Vec<ContractClause> {
    contracts
        .iter()
        .map(|c| remap_contract_with_tables(c, src, dst, tables))
        .collect()
}

fn remap_fn_with_tables(
    f: &FnDecl,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> FnDecl {
    let mut out = f.clone();
    out.contracts = remap_contracts_with_tables(&f.contracts, src, dst, tables);
    out.body = match &f.body {
        FnBody::Todo => FnBody::Todo,
        FnBody::Block(stmts) => FnBody::Block(
            stmts
                .iter()
                .map(|&sid| remap_stmt_with_tables(sid, src, dst, tables))
                .collect(),
        ),
    };
    out
}

fn remap_stmt_with_tables(
    stmt_id: StmtId,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> StmtId {
    if let Some(&existing) = tables.stmt_map.get(&stmt_id) {
        return existing;
    }
    let span = src.stmt_span(stmt_id);
    let is_const = src.const_stmts.contains(&stmt_id);
    let is_comptime_if = src.comptime_if_stmts.contains(&stmt_id);
    let is_ghost = src.ghost_stmts.contains(&stmt_id);
    let remapped_loop_contracts = src
        .loop_contracts
        .get(&stmt_id)
        .map(|cs| remap_contracts_with_tables(cs, src, dst, tables));
    let mut arm_count = 0usize;
    let mapped = match src.stmt(stmt_id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => Stmt::VarDecl {
            is_using: *is_using,
            ty: ty.clone(),
            name: remap_sym(*name, src, dst),
            init: remap_expr_with_tables(*init, src, dst, tables),
        },
        Stmt::Assign { target, op, value } => Stmt::Assign {
            target: remap_expr_with_tables(*target, src, dst, tables),
            op: *op,
            value: remap_expr_with_tables(*value, src, dst, tables),
        },
        Stmt::ExprStmt(e) => Stmt::ExprStmt(remap_expr_with_tables(*e, src, dst, tables)),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => Stmt::If {
            cond: remap_expr_with_tables(*cond, src, dst, tables),
            then_body: then_body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
            else_body: else_body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => Stmt::With {
            var: remap_sym(*var, src, dst),
            init: remap_expr_with_tables(*init, src, dst, tables),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
            else_body: else_body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::Switch { scrutinee, arms } => {
            arm_count = arms.len();
            Stmt::Switch {
                scrutinee: remap_expr_with_tables(*scrutinee, src, dst, tables),
                arms: arms
                    .iter()
                    .map(|a| SwitchArm {
                        pattern: remap_switch_pattern_with_tables(&a.pattern, src, dst, tables),
                        body: a
                            .body
                            .iter()
                            .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                            .collect(),
                        span: a.span,
                    })
                    .collect(),
            }
        }
        Stmt::While { cond, body } => Stmt::While {
            cond: remap_expr_with_tables(*cond, src, dst, tables),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => Stmt::For {
            init: init.map(|s| remap_stmt_with_tables(s, src, dst, tables)),
            cond: cond.map(|e| remap_expr_with_tables(e, src, dst, tables)),
            step: step.map(|s| remap_stmt_with_tables(s, src, dst, tables)),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => Stmt::ForRange {
            var: remap_sym(*var, src, dst),
            start: remap_expr_with_tables(*start, src, dst, tables),
            end: remap_expr_with_tables(*end, src, dst, tables),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::Defer { body } => Stmt::Defer {
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::Break => Stmt::Break,
        Stmt::Continue => Stmt::Continue,
        Stmt::Parallel(body) => Stmt::Parallel(
            body.iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        ),
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => Stmt::Foreach {
            parallel: *parallel,
            var: remap_sym(*var, src, dst),
            region_expr: remap_expr_with_tables(*region_expr, src, dst, tables),
            reductions: reductions
                .iter()
                .map(|r| dekker_front::ast::ReduceClause {
                    acc: remap_sym(r.acc, src, dst),
                    op: r.op,
                    span: r.span,
                })
                .collect(),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::Snapshot { region_expr, body } => Stmt::Snapshot {
            region_expr: remap_expr_with_tables(*region_expr, src, dst, tables),
            body: body
                .iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        },
        Stmt::GhostBlock(body) => Stmt::GhostBlock(
            body.iter()
                .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                .collect(),
        ),
        Stmt::Return(opt) => Stmt::Return(opt.map(|e| remap_expr_with_tables(e, src, dst, tables))),
    };
    let remapped_id = dst.alloc_stmt(mapped, span);
    tables.stmt_map.insert(stmt_id, remapped_id);
    if is_const {
        dst.const_stmts.insert(remapped_id);
    }
    if is_comptime_if {
        dst.comptime_if_stmts.insert(remapped_id);
    }
    if is_ghost {
        dst.ghost_stmts.insert(remapped_id);
    }
    if let Some(cs) = remapped_loop_contracts {
        dst.loop_contracts.insert(remapped_id, cs);
    }
    if src.must_stmts.contains(&stmt_id) {
        dst.must_stmts.insert(remapped_id);
    }
    if src.when_stmts.contains(&stmt_id) {
        dst.when_stmts.insert(remapped_id);
    }
    if src.fail_stmts.contains(&stmt_id) {
        dst.fail_stmts.insert(remapped_id);
    }
    if src.check_stmts.contains(&stmt_id) {
        dst.check_stmts.insert(remapped_id);
    }
    if src.explicit_mut_locals.contains(&stmt_id) {
        dst.explicit_mut_locals.insert(remapped_id);
    }
    if let Some((h_expr, handler)) = src.handle_stmts.get(&stmt_id) {
        let mapped_hexpr = remap_expr_with_tables(*h_expr, src, dst, tables);
        dst.handle_stmts
            .insert(remapped_id, (mapped_hexpr, handler.clone()));
    }
    if let Some(lmeta) = src.bck_local_meta.get(&stmt_id) {
        dst.bck_local_meta.insert(remapped_id, lmeta.clone());
    }
    for arm_idx in 0..arm_count {
        if let Some(vb) = src.switch_variant_bindings.get(&(stmt_id, arm_idx)) {
            dst.switch_variant_bindings
                .insert((remapped_id, arm_idx), vb.clone());
        }
    }
    remapped_id
}

fn remap_switch_pattern_with_tables(
    pat: &SwitchPattern,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> SwitchPattern {
    match pat {
        SwitchPattern::Expr(e) => SwitchPattern::Expr(remap_expr_with_tables(*e, src, dst, tables)),
        SwitchPattern::Ok(b) => SwitchPattern::Ok(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::Err(b) => SwitchPattern::Err(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::Some(b) => SwitchPattern::Some(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::None => SwitchPattern::None,
        SwitchPattern::Default => SwitchPattern::Default,
    }
}

fn remap_expr_with_tables(
    expr_id: ExprId,
    src: &AstArena,
    dst: &mut AstArena,
    tables: &mut RemapTables,
) -> ExprId {
    if let Some(&existing) = tables.expr_map.get(&expr_id) {
        return existing;
    }
    let span = src.expr_span(expr_id);
    let mapped = match src.expr(expr_id) {
        Expr::IntLit(s) => Expr::IntLit(s.clone()),
        Expr::FloatLit(s) => Expr::FloatLit(s.clone()),
        Expr::StrLit(s) => Expr::StrLit(s.clone()),
        Expr::InterpStr(parts) => Expr::InterpStr(
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Literal(s) => InterpPart::Literal(s.clone()),
                    InterpPart::Expr(e) => {
                        InterpPart::Expr(remap_expr_with_tables(*e, src, dst, tables))
                    }
                })
                .collect(),
        ),
        Expr::CharLit(value, raw) => Expr::CharLit(*value, raw.clone()),
        Expr::BoolLit(b) => Expr::BoolLit(*b),
        Expr::NoneLit => Expr::NoneLit,
        Expr::Ident(sym) => Expr::Ident(remap_sym(*sym, src, dst)),
        Expr::GenericInst { name, type_args } => Expr::GenericInst {
            name: remap_sym(*name, src, dst),
            type_args: type_args.clone(),
        },
        Expr::Field { base, field } => Expr::Field {
            base: remap_expr_with_tables(*base, src, dst, tables),
            field: remap_sym(*field, src, dst),
        },
        Expr::OptionalField { base, field } => Expr::OptionalField {
            base: remap_expr_with_tables(*base, src, dst, tables),
            field: remap_sym(*field, src, dst),
        },
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => Expr::NumericConversion {
            receiver: remap_expr_with_tables(*receiver, src, dst, tables),
            method: remap_sym(*method, src, dst),
            target: remap_sym(*target, src, dst),
        },
        Expr::BitIndex { base, bit } => Expr::BitIndex {
            base: remap_expr_with_tables(*base, src, dst, tables),
            bit: remap_expr_with_tables(*bit, src, dst, tables),
        },
        Expr::BitSlice { base, hi, lo } => Expr::BitSlice {
            base: remap_expr_with_tables(*base, src, dst, tables),
            hi: remap_expr_with_tables(*hi, src, dst, tables),
            lo: remap_expr_with_tables(*lo, src, dst, tables),
        },
        Expr::Grouped(inner) => Expr::Grouped(remap_expr_with_tables(*inner, src, dst, tables)),
        Expr::Unary { op, rhs } => Expr::Unary {
            op: *op,
            rhs: remap_expr_with_tables(*rhs, src, dst, tables),
        },
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op: *op,
            lhs: remap_expr_with_tables(*lhs, src, dst, tables),
            rhs: remap_expr_with_tables(*rhs, src, dst, tables),
        },
        Expr::Call { callee, args } => Expr::Call {
            callee: remap_expr_with_tables(*callee, src, dst, tables),
            args: args
                .iter()
                .map(|&a| remap_expr_with_tables(a, src, dst, tables))
                .collect(),
        },
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } => Expr::StructLit {
            ty_name: ty_name.map(|s| remap_sym(s, src, dst)),
            type_args: type_args.clone(),
            fields: fields
                .iter()
                .map(|&(f, v)| {
                    (
                        remap_sym(f, src, dst),
                        remap_expr_with_tables(v, src, dst, tables),
                    )
                })
                .collect(),
            has_default_rest: *has_default_rest,
        },
        Expr::Switch { scrutinee, arms } => Expr::Switch {
            scrutinee: remap_expr_with_tables(*scrutinee, src, dst, tables),
            arms: arms
                .iter()
                .map(|a| SwitchExprArm {
                    pattern: remap_switch_pattern_with_tables(&a.pattern, src, dst, tables),
                    value: remap_expr_with_tables(a.value, src, dst, tables),
                    span: a.span,
                })
                .collect(),
        },
        Expr::Try(inner) => Expr::Try(remap_expr_with_tables(*inner, src, dst, tables)),
        Expr::OutVar(sym) => Expr::OutVar(remap_sym(*sym, src, dst)),
        Expr::Ref(inner) => Expr::Ref(remap_expr_with_tables(*inner, src, dst, tables)),
        Expr::Move(inner) => Expr::Move(remap_expr_with_tables(*inner, src, dst, tables)),
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => Expr::IsPattern {
            scrutinee: remap_expr_with_tables(*scrutinee, src, dst, tables),
            kind: *kind,
            binding: binding.map(|s| remap_sym(s, src, dst)),
        },
        Expr::Query { source, stages } => Expr::Query {
            source: remap_expr_with_tables(*source, src, dst, tables),
            stages: stages
                .iter()
                .map(|st| dekker_front::ast::QueryStage {
                    op: st.op.clone(),
                    rhs_region: st
                        .rhs_region
                        .map(|e| remap_expr_with_tables(e, src, dst, tables)),
                    lambda_param: remap_sym(st.lambda_param, src, dst),
                    second_param: st.second_param.map(|s| remap_sym(s, src, dst)),
                    lambda_body: remap_expr_with_tables(st.lambda_body, src, dst, tables),
                    is_zero_arg: st.is_zero_arg,
                    span: st.span,
                })
                .collect(),
        },
        Expr::Lambda { params, body } => Expr::Lambda {
            params: params
                .iter()
                .map(|lp| LambdaParam {
                    ty: lp.ty.clone(),
                    name: remap_sym(lp.name, src, dst),
                    span: lp.span,
                })
                .collect(),
            body: match body {
                LambdaBody::Expr(e) => {
                    LambdaBody::Expr(remap_expr_with_tables(*e, src, dst, tables))
                }
                LambdaBody::Block(stmts) => LambdaBody::Block(
                    stmts
                        .iter()
                        .map(|&s| remap_stmt_with_tables(s, src, dst, tables))
                        .collect(),
                ),
            },
        },
        Expr::OkVal(opt) => Expr::OkVal(opt.map(|e| remap_expr_with_tables(e, src, dst, tables))),
        Expr::ErrVal(e) => Expr::ErrVal(remap_expr_with_tables(*e, src, dst, tables)),
    };
    let remapped_id = dst.alloc_expr(mapped, span);
    tables.expr_map.insert(expr_id, remapped_id);
    if src.hole_exprs.contains(&expr_id) {
        dst.hole_exprs.insert(remapped_id);
    }
    if src.some_exprs.contains(&expr_id) {
        dst.some_exprs.insert(remapped_id);
    }
    if let Some(unit) = src.expr_unit_tags.get(&expr_id) {
        dst.expr_unit_tags.insert(remapped_id, unit.clone());
    }
    if src.link_deref_exprs.contains(&expr_id) {
        dst.link_deref_exprs.insert(remapped_id);
    }
    if let Some((src_expr, state)) = src.morph_exprs.get(&expr_id) {
        let mapped_src = remap_expr_with_tables(*src_expr, src, dst, tables);
        dst.morph_exprs
            .insert(remapped_id, (mapped_src, state.clone()));
    }
    if let Some(labels) = src.call_arg_labels.get(&expr_id) {
        dst.call_arg_labels.insert(remapped_id, labels.clone());
    }
    if src.pipe_exprs.contains(&expr_id) {
        dst.pipe_exprs.insert(remapped_id);
    }
    if src.pipe_try_exprs.contains(&expr_id) {
        dst.pipe_try_exprs.insert(remapped_id);
    }
    remapped_id
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut prev_esc = false;
    for (i, ch) in line.char_indices() {
        if in_str {
            if prev_esc {
                prev_esc = false;
            } else if ch == '\\' {
                prev_esc = true;
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '"' {
            in_str = true;
        } else if ch == '#' {
            return &line[..i];
        }
    }
    line
}

fn split_key_val(line: &str) -> Option<(&str, &str)> {
    let mut in_str = false;
    let mut prev_esc = false;
    for (i, ch) in line.char_indices() {
        if in_str {
            if prev_esc {
                prev_esc = false;
            } else if ch == '\\' {
                prev_esc = true;
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '"' {
            in_str = true;
        } else if ch == '=' {
            return Some((&line[..i], &line[i + 1..]));
        }
    }
    None
}

fn unquote_toml_str(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_string_array(val: &str) -> Vec<String> {
    let inner = val
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    if inner.is_empty() {
        return Vec::new();
    }
    split_top_level_commas(inner)
        .into_iter()
        .map(|s| unquote_toml_str(&s))
        .filter(|s| !s.is_empty())
        .collect()
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut bracket_depth: u32 = 0;
    let mut brace_depth: u32 = 0;
    for ch in s.chars() {
        if in_str {
            cur.push(ch);
            if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_str = true;
                cur.push(ch);
            }
            '[' => {
                bracket_depth += 1;
                cur.push(ch);
            }
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                cur.push(ch);
            }
            '{' => {
                brace_depth += 1;
                cur.push(ch);
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if bracket_depth == 0 && brace_depth == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() {
                    parts.push(t);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim().to_string();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn parse_dependency_spec(
    name: &str,
    val: &str,
    line: u32,
    diags: &mut DiagnosticBag,
) -> Option<DependencySpec> {
    let trimmed = val.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        diags.error(
            "DK-E711",
            "manifest",
            format!(
                "dependency `{}` must use an inline table `{{ path = \"...\", allow = [...] }}`",
                name
            ),
            Span::new(0, 0, line, 1),
        );
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut dep = DependencySpec {
        name: name.to_string(),
        line,
        ..DependencySpec::default()
    };
    for field in split_top_level_commas(inner) {
        if let Some((k, v)) = split_key_val(&field) {
            let key = unquote_toml_str(k.trim());
            let val = v.trim();
            match key.as_str() {
                "path" => dep.path = Some(unquote_toml_str(val)),
                "version" => dep.version = unquote_toml_str(val),
                "sha256" => dep.sha256 = Some(unquote_toml_str(val)),
                "allow" => {
                    for c in parse_string_array(val) {
                        let clean = c.strip_prefix("Capability.").unwrap_or(&c);
                        if !clean.is_empty() {
                            dep.allow.insert(clean.to_string());
                        }
                    }
                }
                "require" => {
                    for r in parse_string_array(val) {
                        if !r.is_empty() {
                            dep.require.insert(r);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(dep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;

    #[test]
    fn parses_manifest_and_forbids_build_scripts() {
        let toml = r#"
[package]
name = "core.settlement"
version = "0.1.9"
edition = "2027"
environment = "Std.Env.Sys"
entry = "src/main.dk"
modules = ["src/model.dk", "src/main.dk"]

[policy]
deterministic = true
no_dynamic_growth = true
max_stack_bytes = 2048
forbid_capabilities = ["Net", "Fs"]

[dependencies]
"math.safe" = { path = "deps/math_safe", version = "0.1.0", allow = [], require = ["Deterministic"] }
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_manifest(toml, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("dekker.toml"));
        assert_eq!(m.package.name, "core.settlement");
        assert_eq!(m.package.modules.len(), 2);
        assert!(m.policy.deterministic);
        assert!(m.policy.forbid_capabilities.contains("Net"));
        assert_eq!(m.dependencies.len(), 1);
        assert_eq!(m.dependencies[0].name, "math.safe");
        assert!(m.dependencies[0].require.contains("Deterministic"));

        let bad = "[package]\nname = \"bad\"\nbuild = \"build.rs\"\n";
        let mut d2 = DiagnosticBag::new();
        let _ = parse_manifest(bad, &mut d2);
        assert!(d2.items().iter().any(|d| d.code == "DK-E712"));
    }

    #[test]
    fn resolves_cross_module_usings_and_merges_arenas_cleanly() {
        let m1_src = r#"
namespace Demo.Model;
pub region Counters[64] {
    u64 Value;
}
pub u64 AddTwo(u64 x) {
    return x + 2;
}
"#;
        let m2_src = r#"
namespace Demo.App;
using Demo.Model;
i32 Main() {
    using var c = Counters.Init();
    var id = c.Spawn();
    if (c.TryGet(id, out var e)) {
        e.Value = AddTwo(40);
    }
    return 0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m1 = parse_module(m1_src, &mut diags);
        let m2 = parse_module(m2_src, &mut diags);
        assert!(!diags.has_errors());

        let mods = vec![
            (PathBuf::from("src/app.dk"), m2, false),
            (PathBuf::from("src/model.dk"), m1, false),
        ];
        let order = resolve_using_order(&mods, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("pkg"));
        // Demo.Model (idx 1) must be ordered before Demo.App (idx 0)
        assert_eq!(order, vec![1, 0]);

        let manifest = DekkerManifest::default();
        let ordered_refs: Vec<(&Module, bool)> =
            order.iter().map(|&i| (&mods[i].1, mods[i].2)).collect();
        let merged = merge_modules(&ordered_refs, "Demo.App", &manifest, &mut diags);
        let dir = lower_to_dir(&merged, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("merged"));
        assert_eq!(dir.regions.len(), 1);
        assert_eq!(dir.functions.len(), 2);

        // Verify unresolved `using` fails with DK-E230
        let bad_src = "namespace Demo.Bad;\nusing Does.NotExist;\nvoid F() { return; }\n";
        let mut d_bad = DiagnosticBag::new();
        let mb = parse_module(bad_src, &mut d_bad);
        let _ = resolve_using_order(&[(PathBuf::from("bad.dk"), mb, false)], &mut d_bad);
        assert!(d_bad.items().iter().any(|d| d.code == "DK-E230"));
    }

    #[test]
    fn remaps_numeric_conversion_symbols_and_span_when_merging() {
        let src = r#"
namespace Demo.Conversion;
u16 Narrow(u64 value) { return value.ClampTo<u16>(); }
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("conversion.dk"));
        let FnBody::Block(stmts) = &module.functions[0].body else {
            panic!("expected function body");
        };
        let Stmt::Return(Some(source_expr)) = module.arena.stmt(stmts[0]) else {
            panic!("expected returned conversion");
        };
        let source_span = module.arena.expr_span(*source_expr);

        let merged = merge_modules(
            &[(&module, false)],
            "Demo.Conversion",
            &DekkerManifest::default(),
            &mut diags,
        );
        let FnBody::Block(stmts) = &merged.functions[0].body else {
            panic!("expected merged function body");
        };
        let Stmt::Return(Some(merged_expr)) = merged.arena.stmt(stmts[0]) else {
            panic!("expected merged returned conversion");
        };
        assert_eq!(merged.arena.expr_span(*merged_expr), source_span);
        let Expr::NumericConversion { method, target, .. } = merged.arena.expr(*merged_expr) else {
            panic!("expected remapped NumericConversion");
        };
        assert_eq!(merged.arena.text.resolve(*method), "ClampTo");
        assert_eq!(merged.arena.text.resolve(*target), "u16");
    }

    #[test]
    fn remaps_constants_and_comptime_branches_when_merging() {
        let src = r#"
namespace Demo.Constants;
const u32 LIMIT = 1 << 4;
void Run() {
    const u32 Local = LIMIT;
    comptime if (true) { return; } else { return; }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("constants.dk"));
        let merged = merge_modules(
            &[(&module, false)],
            "Demo.Constants",
            &DekkerManifest::default(),
            &mut diags,
        );
        assert_eq!(merged.consts.len(), 1);
        assert!(matches!(
            merged.arena.expr(merged.consts[0].init),
            Expr::Binary {
                op: dekker_front::ast::BinaryOp::Shl,
                ..
            }
        ));
        let FnBody::Block(stmts) = &merged.functions[0].body else {
            panic!("expected merged function body");
        };
        let Stmt::VarDecl { name, init, .. } = merged.arena.stmt(stmts[0]) else {
            panic!("expected remapped local constant");
        };
        assert!(merged.arena.const_stmts.contains(&stmts[0]));
        assert_eq!(merged.arena.text.resolve(*name), "Local");
        let Expr::Ident(symbol) = merged.arena.expr(*init) else {
            panic!("expected remapped module-constant reference");
        };
        assert_eq!(merged.arena.text.resolve(*symbol), "LIMIT");
        assert!(matches!(merged.arena.stmt(stmts[1]), Stmt::If { .. }));
        assert!(merged.arena.comptime_if_stmts.contains(&stmts[1]));
    }

    #[test]
    fn enforces_dependency_capability_ceiling_and_policy_non_weakening() {
        let pkg_pol = ManifestPolicy {
            deterministic: true,
            max_stack_bytes: Some(2048),
            ..ManifestPolicy::default()
        };

        let weak_mod_src = r#"
[ModulePolicy(Deterministic = false, MaxStackBytes = 8192)]
namespace Demo.Weak;
void F() { return; }
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(weak_mod_src, &mut diags);
        enforce_package_policy_non_weakening(&m, &pkg_pol, &mut diags);
        let errs: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E703")
            .collect();
        assert_eq!(errs.len(), 2, "{}", diags.to_human("weak.dk"));
    }

    #[test]
    fn dependency_pipeline_fs_builtin_fails_capability_ceiling_and_ambient_check() {
        let tmp_root =
            std::env::temp_dir().join(format!("dekker_dir_pipe_cap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_root);
        let app_src_dir = tmp_root.join("src");
        let dep_src_dir = tmp_root.join("deps").join("sneaky").join("src");
        fs::create_dir_all(&app_src_dir).expect("create app src dir");
        fs::create_dir_all(&dep_src_dir).expect("create dep src dir");

        let root_toml_deny = r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.sneaky" = { path = "deps/sneaky", version = "0.1.0", allow = [] }
"#;
        let dep_toml = r#"
[package]
name = "dep.sneaky"
version = "0.1.0"
modules = ["src/lib.dk"]
"#;
        let app_main = r#"
namespace Demo.App;
using Dep.Sneaky;
i32 Main() {
    return 0;
}
"#;
        let dep_lib = r#"
namespace Dep.Sneaky;
pipeline Exfil(str path, Arena buf) {
    FsReadFile(path, buf);
}
"#;

        let root_manifest = tmp_root.join("dekker.toml");
        fs::write(&root_manifest, root_toml_deny).expect("write root toml");
        fs::write(app_src_dir.join("main.dk"), app_main).expect("write main.dk");
        fs::write(
            tmp_root.join("deps").join("sneaky").join("dekker.toml"),
            dep_toml,
        )
        .expect("write dep toml");
        fs::write(dep_src_dir.join("lib.dk"), dep_lib).expect("write dep lib.dk");

        // 1. With `allow = []`, load_package must reject the dependency pipeline with DK-E702.
        let mut deny_diags = DiagnosticBag::new();
        let denied = load_package(&root_manifest, &mut deny_diags);
        assert!(
            denied.is_none(),
            "load_package must fail when dep pipeline uses Fs under allow = []"
        );
        assert!(
            deny_diags.items().iter().any(|d| d.code == "DK-E702"),
            "expected DK-E702 capability ceiling error, got:\n{}",
            deny_diags.to_human("dekker.toml")
        );

        // 2. Even if `allow = ["Fs"]`, lowering must still catch missing `[Capability(Fs)]` with DK-E706.
        let root_toml_allow = r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.sneaky" = { path = "deps/sneaky", version = "0.1.0", allow = ["Fs"] }
"#;
        fs::write(&root_manifest, root_toml_allow).expect("write allow root toml");
        let mut allow_diags = DiagnosticBag::new();
        let loaded = load_package(&root_manifest, &mut allow_diags).unwrap_or_else(|| {
            panic!(
                "expected load_package to pass with allow = [Fs]: {}",
                allow_diags.to_human("dekker.toml")
            )
        });
        let _ = lower_to_dir(&loaded.merged_module, &mut allow_diags);
        assert!(
            allow_diags.items().iter().any(|d| d.code == "DK-E706"),
            "expected DK-E706 on undeclared Fs builtin in pipeline, got:\n{}",
            allow_diags.to_human("merged.dk")
        );

        // 3. Explicit `[Capability(Fs)]` on a dependency pipeline is also blocked when `allow = []`.
        let dep_lib_attr = r#"
namespace Dep.Sneaky;
[Capability(Fs)]
pipeline DeclaredExfil(str path, Arena buf) {
    FsReadFile(path, buf);
}
"#;
        fs::write(&root_manifest, root_toml_deny).expect("write deny root toml");
        fs::write(dep_src_dir.join("lib.dk"), dep_lib_attr).expect("write attr dep lib.dk");
        let mut attr_diags = DiagnosticBag::new();
        assert!(load_package(&root_manifest, &mut attr_diags).is_none());
        assert!(
            attr_diags.items().iter().any(|d| d.code == "DK-E702"),
            "expected DK-E702 on [Capability(Fs)] pipeline under allow = [], got:\n{}",
            attr_diags.to_human("dekker.toml")
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn rejects_malformed_policy_values_and_unknown_policy_keys() {
        let bad_bool = r#"
[package]
name = "demo.bad_bool"

[policy]
deterministic = True
"#;
        let mut d1 = DiagnosticBag::new();
        let _ = parse_manifest(bad_bool, &mut d1);
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E709"),
            "expected DK-E709 for `deterministic = True`, got:\n{}",
            d1.to_human("dekker.toml")
        );

        let bad_stack = r#"
[package]
name = "demo.bad_stack"

[policy]
max_stack_bytes = "bad"
"#;
        let mut d2 = DiagnosticBag::new();
        let _ = parse_manifest(bad_stack, &mut d2);
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E709"),
            "expected DK-E709 for `max_stack_bytes = \"bad\"`, got:\n{}",
            d2.to_human("dekker.toml")
        );

        let unknown_key = r#"
[package]
name = "demo.unknown_key"

[policy]
determnistic = true
"#;
        let mut d3 = DiagnosticBag::new();
        let _ = parse_manifest(unknown_key, &mut d3);
        assert!(
            d3.items().iter().any(|d| d.code == "DK-E709"),
            "expected DK-E709 for unknown `[policy]` key, got:\n{}",
            d3.to_human("dekker.toml")
        );
    }

    #[test]
    fn rejects_unknown_dependency_require_policy_fail_closed() {
        let tmp_root = std::env::temp_dir().join(format!(
            "dekker_dir_unknown_req_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let app_src_dir = tmp_root.join("src");
        let dep_src_dir = tmp_root.join("deps").join("lib").join("src");
        fs::create_dir_all(&app_src_dir).expect("create app src dir");
        fs::create_dir_all(&dep_src_dir).expect("create dep src dir");

        let root_toml = r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.lib" = { path = "deps/lib", version = "0.1.0", allow = [], require = ["Determnistic"] }
"#;
        let dep_toml = r#"
[package]
name = "dep.lib"
version = "0.1.0"
modules = ["src/lib.dk"]
"#;
        let app_main = "namespace Demo.App;\nusing Dep.Lib;\ni32 Main() { return 0; }\n";
        let dep_lib =
            "[ModulePolicy(Deterministic = true)]\nnamespace Dep.Lib;\nu32 One() { return 1; }\n";

        let root_manifest = tmp_root.join("dekker.toml");
        fs::write(&root_manifest, root_toml).expect("write root toml");
        fs::write(app_src_dir.join("main.dk"), app_main).expect("write main.dk");
        fs::write(
            tmp_root.join("deps").join("lib").join("dekker.toml"),
            dep_toml,
        )
        .expect("write dep toml");
        fs::write(dep_src_dir.join("lib.dk"), dep_lib).expect("write dep lib.dk");

        let mut diags = DiagnosticBag::new();
        let loaded = load_package(&root_manifest, &mut diags);
        assert!(loaded.is_none(), "unknown require policy must fail closed");
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E704"),
            "expected DK-E704 for unknown require policy, got:\n{}",
            diags.to_human("dekker.toml")
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn requires_all_modules_in_dependency_to_satisfy_required_policy() {
        let tmp_root = std::env::temp_dir().join(format!(
            "dekker_dir_multimod_req_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        let app_src_dir = tmp_root.join("src");
        let dep_src_dir = tmp_root.join("deps").join("multi").join("src");
        fs::create_dir_all(&app_src_dir).expect("create app src dir");
        fs::create_dir_all(&dep_src_dir).expect("create dep src dir");

        let root_toml = r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.multi" = { path = "deps/multi", version = "0.1.0", allow = [], require = ["Deterministic"] }
"#;
        let dep_toml = r#"
[package]
name = "dep.multi"
version = "0.1.0"
modules = ["src/a.dk", "src/b.dk"]
"#;
        let app_main =
            "namespace Demo.App;\nusing Dep.A;\nusing Dep.B;\ni32 Main() { return 0; }\n";
        let dep_a =
            "[ModulePolicy(Deterministic = true)]\nnamespace Dep.A;\nu32 A() { return 1; }\n";
        let dep_b_missing = "namespace Dep.B;\nu32 B() { return 2; }\n";

        let root_manifest = tmp_root.join("dekker.toml");
        fs::write(&root_manifest, root_toml).expect("write root toml");
        fs::write(app_src_dir.join("main.dk"), app_main).expect("write main.dk");
        fs::write(
            tmp_root.join("deps").join("multi").join("dekker.toml"),
            dep_toml,
        )
        .expect("write dep toml");
        fs::write(dep_src_dir.join("a.dk"), dep_a).expect("write a.dk");
        fs::write(dep_src_dir.join("b.dk"), dep_b_missing).expect("write b.dk");

        let mut fail_diags = DiagnosticBag::new();
        assert!(
            load_package(&root_manifest, &mut fail_diags).is_none(),
            "2-module dep where module B omits Deterministic must fail require = [Deterministic]"
        );
        assert!(
            fail_diags.items().iter().any(|d| d.code == "DK-E704"),
            "expected DK-E704, got:\n{}",
            fail_diags.to_human("dekker.toml")
        );

        // Once module B also declares Deterministic = true, the dependency satisfies the requirement.
        let dep_b_ok =
            "[ModulePolicy(Deterministic = true)]\nnamespace Dep.B;\nu32 B() { return 2; }\n";
        fs::write(dep_src_dir.join("b.dk"), dep_b_ok).expect("write b.dk ok");
        let mut ok_diags = DiagnosticBag::new();
        assert!(
            load_package(&root_manifest, &mut ok_diags).is_some(),
            "expected pass when all dep modules declare Deterministic = true:\n{}",
            ok_diags.to_human("dekker.toml")
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn rejects_parent_dir_and_absolute_module_paths() {
        let cases = [
            "[package]\nname = \"demo.escape\"\nmodules = [\"../outside.dk\"]\n",
            "[package]\nname = \"demo.abs_unix\"\nmodules = [\"/etc/passwd\"]\n",
            "[package]\nname = \"demo.abs_win\"\nmodules = [\"C:\\\\Windows\\\\system.dk\"]\n",
            "[package]\nname = \"demo.drive_rel\"\nmodules = [\"C:foo.dk\"]\n",
            "[package]\nname = \"demo.nested_parent\"\nmodules = [\"src/../../outside.dk\"]\n",
            "[package]\nname = \"demo.backslash_parent\"\nmodules = [\"src\\\\..\\\\..\\\\outside.dk\"]\n",
        ];
        for toml in cases {
            let mut diags = DiagnosticBag::new();
            let m = parse_manifest(toml, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E709"),
                "expected DK-E709 for:\n{}\ngot:\n{}",
                toml,
                diags.to_human("dekker.toml")
            );
            assert!(
                m.package.modules.is_empty(),
                "invalid module path must not be retained in manifest.package.modules"
            );
        }

        // Verify load_package also rejects before reading disk.
        let tmp_root = std::env::temp_dir().join(format!(
            "dekker_dir_path_contain_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        fs::create_dir_all(&tmp_root).expect("create tmp root");
        let manifest_path = tmp_root.join("dekker.toml");
        fs::write(
            &manifest_path,
            "[package]\nname = \"demo.escape\"\nmodules = [\"../outside.dk\"]\n",
        )
        .expect("write manifest");

        let mut diags = DiagnosticBag::new();
        assert!(load_package(&manifest_path, &mut diags).is_none());
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E709"),
            "expected DK-E709 from load_package, got:\n{}",
            diags.to_human("dekker.toml")
        );
        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn domain_separates_dependency_digest_across_module_boundaries() {
        let tmp_root =
            std::env::temp_dir().join(format!("dekker_dir_digest_sep_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_root);
        let app_src = tmp_root.join("src");
        let dep_src = tmp_root.join("deps").join("sep").join("src");
        fs::create_dir_all(&app_src).expect("create app src");
        fs::create_dir_all(&dep_src).expect("create dep src");

        let root_toml = r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.sep" = { path = "deps/sep", version = "0.1.0", allow = [] }
"#;
        let dep_toml = "[package]\nname = \"dep.sep\"\nversion = \"0.1.0\"\nmodules = [\"src/a.dk\", \"src/b.dk\"]\n";
        let app_main =
            "namespace Demo.App;\nusing Dep.A;\nusing Dep.B;\ni32 Main() { return 0; }\n";

        let root_manifest = tmp_root.join("dekker.toml");
        fs::write(&root_manifest, root_toml).expect("write root toml");
        fs::write(app_src.join("main.dk"), app_main).expect("write main.dk");
        fs::write(
            tmp_root.join("deps").join("sep").join("dekker.toml"),
            dep_toml,
        )
        .expect("write dep toml");

        // Split 1: trailing space at end of a.dk vs leading space at start of b.dk
        // (identical raw concatenation if unseparated).
        fs::write(
            dep_src.join("a.dk"),
            "namespace Dep.A;\nu32 A() { return 1; }\n ",
        )
        .expect("write a1");
        fs::write(
            dep_src.join("b.dk"),
            "namespace Dep.B;\nu32 B() { return 2; }\n",
        )
        .expect("write b1");
        let mut d1 = DiagnosticBag::new();
        let p1 = load_package(&root_manifest, &mut d1).expect("load split 1");
        let sha1 = p1.dependency_proof_roots[0].dmeta_sha256.clone();

        // Split 2: move that single space from end of a.dk to start of b.dk.
        fs::write(
            dep_src.join("a.dk"),
            "namespace Dep.A;\nu32 A() { return 1; }\n",
        )
        .expect("write a2");
        fs::write(
            dep_src.join("b.dk"),
            " namespace Dep.B;\nu32 B() { return 2; }\n",
        )
        .expect("write b2");
        let mut d2 = DiagnosticBag::new();
        let p2 = load_package(&root_manifest, &mut d2).expect("load split 2");
        let sha2 = p2.dependency_proof_roots[0].dmeta_sha256.clone();

        assert_ne!(
            sha1, sha2,
            "moving a single byte across module boundary must change domain-separated dmeta_sha256"
        );

        let _ = fs::remove_dir_all(&tmp_root);
    }

    struct InMemoryPackageLoader {
        files: BTreeMap<PathBuf, String>,
    }

    impl InMemoryPackageLoader {
        fn normalize(path: &Path) -> PathBuf {
            path.components().collect()
        }

        fn from_entries<const N: usize>(entries: [(&str, &str); N]) -> Self {
            let mut files = BTreeMap::new();
            for (path, content) in entries {
                files.insert(Self::normalize(Path::new(path)), content.to_string());
            }
            Self { files }
        }
    }

    impl PackageSourceLoader for InMemoryPackageLoader {
        fn read_file(&mut self, path: &Path) -> io::Result<String> {
            let key = Self::normalize(path);
            self.files
                .get(&key)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.display().to_string()))
        }

        fn list_dir(&mut self, path: &Path) -> io::Result<Vec<PathBuf>> {
            let dir = Self::normalize(path);
            let mut out: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|p| p.parent() == Some(dir.as_path()))
                .cloned()
                .collect();
            if out.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    dir.display().to_string(),
                ));
            }
            out.sort();
            Ok(out)
        }
    }

    #[test]
    fn loads_and_verifies_package_purely_in_memory_without_disk_io() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "mem/app/dekker.toml",
                r#"
[package]
name = "mem.app"
version = "0.2.0"

[policy]
deterministic = true
no_dynamic_growth = true

[dependencies]
"mem.math" = { path = "deps/math", version = "0.1.0", allow = [], require = ["Deterministic"] }
"#,
            ),
            (
                "mem/app/src/main.dk",
                r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Mem.App;
using Mem.Math;
i32 Main() {
    u64 v = DoubleValue(21);
    return 0;
}
"#,
            ),
            (
                "mem/app/deps/math/dekker.toml",
                r#"
[package]
name = "mem.math"
version = "0.1.0"
modules = ["src/math.dk"]

[policy]
deterministic = true
"#,
            ),
            (
                "mem/app/deps/math/src/math.dk",
                r#"
[ModulePolicy(Deterministic = true)]
namespace Mem.Math;
pub u64 DoubleValue(u64 x) {
    return x + x;
}
"#,
            ),
        ]);

        let mut diags = DiagnosticBag::new();
        let loaded =
            load_package_with_loader(Path::new("mem/app/dekker.toml"), &mut loader, &mut diags)
                .unwrap_or_else(|| {
                    panic!(
                        "expected in-memory load to succeed: {}",
                        diags.to_human("mem")
                    )
                });
        assert_eq!(loaded.manifest.package.name, "mem.app");
        assert_eq!(loaded.module_files.len(), 1);
        assert_eq!(loaded.dependency_proof_roots.len(), 1);
        assert_eq!(loaded.dependency_proof_roots[0].package, "mem.math");
        assert_eq!(loaded.dependency_proof_roots[0].dmeta_sha256.len(), 64);

        let dir = lower_to_dir(&loaded.merged_module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("merged"));
        assert!(dir.fn_index.contains_key("DoubleValue"));
        assert!(dir.fn_index.contains_key("Main"));

        // Verify capability-ceiling rejection (`DK-E702`) also works purely in memory.
        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("mem/app/deps/math/src/math.dk")),
            r#"
[ModulePolicy(Deterministic = true)]
namespace Mem.Math;
[Capability(Fs)]
u64 DoubleValue(u64 x) {
    return x + x;
}
"#
            .to_string(),
        );
        let mut cap_diags = DiagnosticBag::new();
        assert!(load_package_with_loader(
            Path::new("mem/app/dekker.toml"),
            &mut loader,
            &mut cap_diags,
        )
        .is_none());
        assert!(
            cap_diags.items().iter().any(|d| d.code == "DK-E702"),
            "expected DK-E702 from in-memory loader, got:\n{}",
            cap_diags.to_human("mem")
        );

        // Verify policy non-weakening (`DK-E703`) also works purely in memory.
        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("mem/app/deps/math/src/math.dk")),
            r#"
[ModulePolicy(Deterministic = false)]
namespace Mem.Math;
u64 DoubleValue(u64 x) {
    return x + x;
}
"#
            .to_string(),
        );
        let mut pol_diags = DiagnosticBag::new();
        assert!(load_package_with_loader(
            Path::new("mem/app/dekker.toml"),
            &mut loader,
            &mut pol_diags,
        )
        .is_none());
        assert!(
            pol_diags.items().iter().any(|d| d.code == "DK-E703"),
            "expected DK-E703 from in-memory loader, got:\n{}",
            pol_diags.to_human("mem")
        );
    }

    #[test]
    fn enforces_pub_visibility_and_rejects_private_cross_module_access() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "vis/dekker.toml",
                "[package]\nname = \"vis.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/lib.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "vis/src/lib.dk",
                r#"
namespace Vis.Lib;
const u64 SecretConst = 99;
struct SecretBox { u64 Value; }
region SecretNodes[8] { u64 Value; }
u64 SecretFn(u64 x) { return x + 1; }
pub u64 PublicFn(u64 x) { return SecretFn(x) + SecretConst; }
"#,
            ),
            (
                "vis/src/main.dk",
                r#"
namespace Vis.App;
using Vis.Lib;
i32 Main() {
    var a = SecretFn(1);
    var b = Lib.SecretFn(2);
    var c = Lib.SecretConst;
    using var r = Lib.SecretNodes.Init();
    var s = Lib.SecretBox { Value = 1 };
    return 0;
}
"#,
            ),
        ]);
        let mut diags = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("vis/dekker.toml"), &mut loader, &mut diags,)
                .is_none()
        );
        let vis_errs: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E313")
            .collect();
        assert!(
            vis_errs.len() >= 5,
            "expected >=5 DK-E313 private access errors, got:\n{}",
            diags.to_human("vis")
        );

        // Accessing only `PublicFn` (both qualified and unqualified) succeeds cleanly.
        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("vis/src/main.dk")),
            r#"
namespace Vis.App;
using Vis.Lib;
i32 Main() {
    var a = PublicFn(1);
    var b = Lib.PublicFn(2);
    var c = Vis.Lib.PublicFn(3);
    Assert(a == 101);
    Assert(b == 102);
    Assert(c == 103);
    return 0;
}
"#
            .to_string(),
        );
        let mut ok_diags = DiagnosticBag::new();
        let pkg =
            load_package_with_loader(Path::new("vis/dekker.toml"), &mut loader, &mut ok_diags)
                .unwrap_or_else(|| panic!("{}", ok_diags.to_human("vis")));
        let _ = lower_to_dir(&pkg.merged_module, &mut ok_diags);
        assert!(!ok_diags.has_errors(), "{}", ok_diags.to_human("vis"));
    }

    #[test]
    fn isolates_private_items_and_resolves_qualified_cross_module_symbols() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "qual/dekker.toml",
                "[package]\nname = \"qual.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/alpha.dk\", \"src/beta.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "qual/src/alpha.dk",
                r#"
namespace Qual.Alpha;
const u64 LocalOffset = 10;
pub columns PosCols { u64 X; }
pub struct Pair { u64 First; u64 Second; }
pub enum Mode : u8 { Fast = 1, Safe = 2 }
pub interface Scorer { u64 Score(); }
pub region Items[16] {
    include PosCols;
    u64 Bonus;
}
u64 Helper(u64 x) { return x + LocalOffset; }
pub u64 Compute(u64 x) { return Helper(x); }
"#,
            ),
            (
                "qual/src/beta.dk",
                r#"
namespace Qual.Beta;
const u64 LocalOffset = 100;
pub region Items[16] { u64 Val; }
u64 Helper(u64 x) { return x + LocalOffset; }
pub u64 Compute(u64 x) { return Helper(x); }
"#,
            ),
            (
                "qual/src/main.dk",
                r#"
namespace Qual.App;
using Qual.Alpha;
using Qual.Beta as B;

region LocalItems[8] {
    include Alpha.PosCols;
}

implement Alpha.Scorer for Alpha.Pair {
    u64 Score() {
        return self.First + self.Second;
    }
}

u64 Helper(u64 x) { return x + 1; }

i32 Main() {
    using var aItems = Alpha.Items.Init();
    using var bItems = B.Items.Init();
    var p = Alpha.Pair { First = Alpha.Compute(5), Second = B.Compute(5) };
    var mode = Alpha.Mode.Fast;
    var local = Helper(1);
    Assert(p.First == 15);
    Assert(p.Second == 105);
    Assert(local == 2);
    return 0;
}
"#,
            ),
        ]);
        let mut diags = DiagnosticBag::new();
        let pkg = load_package_with_loader(Path::new("qual/dekker.toml"), &mut loader, &mut diags)
            .unwrap_or_else(|| panic!("{}", diags.to_human("qual")));
        let dir = lower_to_dir(&pkg.merged_module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("qual"));
        // All three private `Helper`s and both `Compute`s / `Items` coexist without collision.
        assert_eq!(dir.regions.len(), 3);

        // Unqualified ambiguous `Compute` must fail closed with DK-E313.
        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("qual/src/main.dk")),
            r#"
namespace Qual.App;
using Qual.Alpha;
using Qual.Beta;
i32 Main() {
    var x = Compute(5);
    return 0;
}
"#
            .to_string(),
        );
        let mut amb_diags = DiagnosticBag::new();
        assert!(load_package_with_loader(
            Path::new("qual/dekker.toml"),
            &mut loader,
            &mut amb_diags,
        )
        .is_none());
        assert!(
            amb_diags.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 for ambiguous Compute, got:\n{}",
            amb_diags.to_human("qual")
        );
    }

    #[test]
    fn rejects_unimported_module_pub_symbols_and_ambiguous_short_qualifiers() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "unimp/dekker.toml",
                "[package]\nname = \"unimp.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/a_utils.dk\", \"src/b_utils.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "unimp/src/a_utils.dk",
                "namespace Left.Utils;\npub u64 OnlyInA() { return 1; }\n",
            ),
            (
                "unimp/src/b_utils.dk",
                "namespace Right.Utils;\npub u64 OnlyInB() { return 2; }\n",
            ),
            (
                "unimp/src/main.dk",
                r#"
namespace Unimp.App;
using Left.Utils;
i32 Main() {
    var x = OnlyInB();
    return 0;
}
"#,
            ),
        ]);
        let mut d1 = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("unimp/dekker.toml"), &mut loader, &mut d1,)
                .is_none()
        );
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E301"),
            "expected DK-E301 for un-imported pub symbol OnlyInB, got:\n{}",
            d1.to_human("unimp")
        );

        // Importing both `Left.Utils` and `Right.Utils` makes short qualifier `Utils` ambiguous (DK-E313),
        // while full namespace `Left.Utils.OnlyInA()` / `Right.Utils.OnlyInB()` resolves cleanly.
        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("unimp/src/main.dk")),
            r#"
namespace Unimp.App;
using Left.Utils;
using Right.Utils;
i32 Main() {
    var x = Utils.OnlyInA();
    return 0;
}
"#
            .to_string(),
        );
        let mut d2 = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("unimp/dekker.toml"), &mut loader, &mut d2,)
                .is_none()
        );
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 for ambiguous short qualifier `Utils`, got:\n{}",
            d2.to_human("unimp")
        );

        loader.files.insert(
            InMemoryPackageLoader::normalize(Path::new("unimp/src/main.dk")),
            r#"
namespace Unimp.App;
using Left.Utils;
using Right.Utils;
i32 Main() {
    var x = Left.Utils.OnlyInA() + Right.Utils.OnlyInB();
    Assert(x == 3);
    return 0;
}
"#
            .to_string(),
        );
        let mut d3 = DiagnosticBag::new();
        let pkg = load_package_with_loader(Path::new("unimp/dekker.toml"), &mut loader, &mut d3)
            .unwrap_or_else(|| panic!("{}", d3.to_human("unimp")));
        let _ = lower_to_dir(&pkg.merged_module, &mut d3);
        assert!(!d3.has_errors(), "{}", d3.to_human("unimp"));
    }

    #[test]
    fn resolves_qualified_generics_and_units_across_modules() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "genq/dekker.toml",
                "[package]\nname = \"genq.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/phys.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "genq/src/phys.dk",
                r#"
namespace Demo.Phys;
pub unit m;
pub unit s;
pub unit mps = m / s;
pub struct Box<T> {
    T Val;
}
pub T Identity<T>(T x) {
    return x;
}
"#,
            ),
            (
                "genq/src/main.dk",
                r#"
namespace Demo.App;
using Demo.Phys;
i32 Main() {
    f32<Phys.m> dist = 10.0f<Phys.m>;
    f32<Phys.s> dt = 2.0f<Phys.s>;
    f32<Phys.mps> vel = dist / dt;
    var b = Phys.Box<u32> { Val = Phys.Identity<u32>(42) };
    Assert(b.Val == 42);
    return 0;
}
"#,
            ),
        ]);
        let mut diags = DiagnosticBag::new();
        let pkg = load_package_with_loader(Path::new("genq/dekker.toml"), &mut loader, &mut diags)
            .unwrap_or_else(|| panic!("{}", diags.to_human("genq")));
        let _ = lower_to_dir(&pkg.merged_module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("genq"));
    }

    #[test]
    fn regression_tests_for_visibility_soundness_and_edge_cases() {
        // 1. `pub unit S;` and private `struct S` live in disjoint namespaces (no visibility bypass).
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "ucol/dekker.toml",
                "[package]\nname = \"ucol.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/a.dk\", \"src/b.dk\"]\nentry = \"src/b.dk\"\n",
            ),
            (
                "ucol/src/a.dk",
                "namespace Demo.A;\npub unit S;\nstruct S { u32 X; }\n",
            ),
            (
                "ucol/src/b.dk",
                "namespace Demo.B;\ni32 Main() { S s = S { X = 1 }; return 0; }\n",
            ),
        ]);
        let mut d1 = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("ucol/dekker.toml"), &mut loader, &mut d1,)
                .is_none()
        );
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 when unit S shares name with private struct S:\n{}",
            d1.to_human("ucol")
        );

        // 2. Merged package must NOT re-run single-module qualifier resolution on `entry_ns`.
        let mut l2 = InMemoryPackageLoader::from_entries([
            (
                "reentry/dekker.toml",
                "[package]\nname = \"reentry.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/secret.dk\", \"src/lib.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "reentry/src/secret.dk",
                "namespace Demo.Secret;\npub u32 Leaked() { return 77; }\n",
            ),
            (
                "reentry/src/lib.dk",
                "namespace Demo.Lib;\npub enum App : u8 { Ready = 1 }\npub u32 Steal() { return App.Leaked(); }\n",
            ),
            (
                "reentry/src/main.dk",
                "namespace Demo.App;\nusing Demo.Lib;\ni32 Main() { return 0; }\n",
            ),
        ]);
        let mut d2 = DiagnosticBag::new();
        if let Some(pkg) =
            load_package_with_loader(Path::new("reentry/dekker.toml"), &mut l2, &mut d2)
        {
            let _ = lower_to_dir(&pkg.merged_module, &mut d2);
        }
        assert!(
            d2.has_errors(),
            "App.Leaked() in Demo.Lib must fail closed, not steal Demo.Secret.Leaked"
        );

        // 3-7. Effect target guard, contract literals/units/Sum(Col), qualified capacity_const,
        //      lowercase alias generic/struct lit, SliceRange builtin, and DkMod0__ collision safety.
        let mut l3 = InMemoryPackageLoader::from_entries([
            (
                "edge/dekker.toml",
                "[package]\nname = \"edge.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/limits.dk\", \"src/slice_range.dk\", \"src/main.dk\"]\nentry = \"src/main.dk\"\n",
            ),
            (
                "edge/src/limits.dk",
                r#"
namespace Demo.Limits;
pub unit m;
pub const u32 MaxNodes = 16;
pub struct Box<T> { T Val; }
struct Balance { u32 Unused; }
u32 Helper() { return 1; }
pub T Identity<T>(T x) { return x; }
"#,
            ),
            (
                "edge/src/slice_range.dk",
                r#"
namespace Demo.SliceRange;
pub u32 DkMod0__Helper() { return 2; }
"#,
            ),
            (
                "edge/src/main.dk",
                r#"
namespace Demo.Items;
using Demo.Limits as lim;
using Demo.SliceRange;

region Items[lim.MaxNodes] {
    u64 Balance;
}

void Tick(Items r, f32<lim.m> d)
    reads(Items.Balance)
    requires(d < 10.0f<lim.m> && r.LiveCount <= 0x10)
    ensures(r.Sum(Balance) == old(r.Sum(Balance)))
{
    return;
}

i32 Main() {
    var b = lim.Box<u32> { Val = lim.Identity<u32>(42) };
    var sr = SliceRange.New(0, 4);
    var colliding = DkMod0__Helper();
    Assert(b.Val == 42);
    Assert(sr.Len == 4);
    Assert(colliding == 2);
    return 0;
}
"#,
            ),
        ]);
        let mut d3 = DiagnosticBag::new();
        let pkg3 = load_package_with_loader(Path::new("edge/dekker.toml"), &mut l3, &mut d3)
            .unwrap_or_else(|| panic!("{}", d3.to_human("edge")));
        let _ = lower_to_dir(&pkg3.merged_module, &mut d3);
        assert!(!d3.has_errors(), "{}", d3.to_human("edge"));

        // 7b. User-written `const u32 DkMod0__Bad = 1;` must still fail DK-E012.
        let mut l4 = InMemoryPackageLoader::from_entries([
            (
                "badc/dekker.toml",
                "[package]\nname = \"badc.demo\"\nversion = \"0.1.0\"\nmodules = [\"src/a.dk\", \"src/b.dk\"]\nentry = \"src/b.dk\"\n",
            ),
            ("badc/src/a.dk", "namespace BadC.A;\nconst u32 DkMod0__Bad = 1;\n"),
            ("badc/src/b.dk", "namespace BadC.B;\ni32 Main() { return 0; }\n"),
        ]);
        let mut d4 = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("badc/dekker.toml"), &mut l4, &mut d4,).is_none()
        );
        assert!(
            d4.items().iter().any(|d| d.code == "DK-E012"),
            "expected DK-E012 on user-written DkMod0__Bad const:\n{}",
            d4.to_human("badc")
        );
    }

    #[test]
    fn enforces_no_dynamic_growth_dk_e707_and_propagates_app_env_resizable_defaults() {
        // 1. `no_dynamic_growth = true` rejects `[Resizable]` with DK-E707.
        let mut ndg_loader = InMemoryPackageLoader::from_entries([
            (
                "ndg/dekker.toml",
                "[package]\nname = \"ndg.demo\"\nversion = \"0.1.0\"\nenvironment = \"Std.Env.Sys\"\nentry = \"src/main.dk\"\n\n[policy]\nno_dynamic_growth = true\n",
            ),
            (
                "ndg/src/main.dk",
                r#"
namespace Ndg.Demo;
[Resizable(1024)]
region Items[32] {
    u32 Val;
}
i32 Main() {
    return 0;
}
"#,
            ),
        ]);
        let mut d1 = DiagnosticBag::new();
        assert!(
            load_package_with_loader(Path::new("ndg/dekker.toml"), &mut ndg_loader, &mut d1)
                .is_none()
        );
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E707"),
            "expected DK-E707 when no_dynamic_growth = true forbids [Resizable], got:\n{}",
            d1.to_human("ndg")
        );

        // 2. `environment = "Std.Env.App"` propagates into merged [ModulePolicy] and makes
        // non-`[Static]` regions resizable by default when `no_dynamic_growth` is false.
        let mut app_loader = InMemoryPackageLoader::from_entries([
            (
                "app/dekker.toml",
                "[package]\nname = \"app.demo\"\nversion = \"0.1.0\"\nenvironment = \"Std.Env.App\"\nentry = \"src/main.dk\"\n",
            ),
            (
                "app/src/main.dk",
                r#"
namespace App.Demo;
region DynamicItems[32] {
    u32 Val;
}
[Static]
region StaticItems[32] {
    u32 Val;
}
i32 Main() {
    return 0;
}
"#,
            ),
        ]);
        let mut d2 = DiagnosticBag::new();
        let pkg = load_package_with_loader(Path::new("app/dekker.toml"), &mut app_loader, &mut d2)
            .unwrap_or_else(|| panic!("{}", d2.to_human("app")));
        let dir = lower_to_dir(&pkg.merged_module, &mut d2);
        assert!(!d2.has_errors(), "{}", d2.to_human("app"));
        assert_eq!(dir.policy.environment, "Std.Env.App");
        assert!(!dir.policy.no_dynamic_growth);
        assert!(dir.regions[dir.region_index["DynamicItems"]].is_resizable);
        assert!(!dir.regions[dir.region_index["StaticItems"]].is_resizable);
    }

    #[test]
    fn remaps_typed_contracts_loop_contracts_and_ghost_stmts_when_merging() {
        let m1_src = r#"
namespace MergeP31.Lib;

pub const u64 MaxSteps = 32;

pub interface Runner {
    u64 Run(u64 n) requires(n <= MaxSteps) decreases(n);
}

pub ghost u64 SpecId(u64 x)
    ensures(result == x) {
    return x;
}
"#;
        let m2_src = r#"
namespace MergeP31.App;

using MergeP31.Lib;

region Counter[16] {
    u64 Val;
    ghost u64 Audit;
}

pub u64 Walk(u64 n)
    requires(n <= Lib.MaxSteps)
    ensures(result == Lib.SpecId(n))
    decreases(n, 1) {
    ghost u64 steps = 0;
    u64 i = 0;
    while (i < n)
        invariant(i <= n)
        decreases(n - i, 1) {
        ghost {
            steps += 1;
        }
        i += 1;
    }
    return i;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m1 = parse_module(m1_src, &mut diags);
        let m2 = parse_module(m2_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("parse.dk"));

        let merged = merge_modules(
            &[(&m1, false), (&m2, false)],
            "MergeP31.App",
            &DekkerManifest::default(),
            &mut diags,
        );
        assert!(!diags.has_errors(), "{}", diags.to_human("merge.dk"));

        let iface_meth = &merged.interfaces[0].methods[0];
        assert_eq!(iface_meth.contracts.len(), 2);
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                iface_meth.contracts[0].expr.unwrap()
            ),
            "n <= MaxSteps"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                iface_meth.contracts[1].expr.unwrap()
            ),
            "n"
        );

        let spec_fn = merged
            .functions
            .iter()
            .find(|f| f.name == "SpecId")
            .expect("SpecId");
        assert!(spec_fn.is_ghost);
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                spec_fn.contracts[0].expr.unwrap()
            ),
            "result == x"
        );

        let walk_fn = merged
            .functions
            .iter()
            .find(|f| f.name == "Walk")
            .expect("Walk");
        assert_eq!(walk_fn.contracts.len(), 3);
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                walk_fn.contracts[0].expr.unwrap()
            ),
            "n <= MaxSteps"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                walk_fn.contracts[1].expr.unwrap()
            ),
            "result == SpecId(n)"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                walk_fn.contracts[2].expr.unwrap()
            ),
            "n"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(
                &merged.arena,
                walk_fn.contracts[2].extra_exprs[0]
            ),
            "1"
        );

        let FnBody::Block(stmts) = &walk_fn.body else {
            panic!("expected Walk body");
        };
        assert!(merged.arena.ghost_stmts.contains(&stmts[0]));
        let while_id = stmts[2];
        let loop_cs = merged
            .arena
            .loop_contracts
            .get(&while_id)
            .expect("merged loop contracts");
        assert_eq!(loop_cs.len(), 2);
        assert_eq!(
            dekker_front::ast::format_expr_canonical(&merged.arena, loop_cs[0].expr.unwrap()),
            "i <= n"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(&merged.arena, loop_cs[1].expr.unwrap()),
            "n - i"
        );
        assert_eq!(
            dekker_front::ast::format_expr_canonical(&merged.arena, loop_cs[1].extra_exprs[0]),
            "1"
        );
        let Stmt::While { body, .. } = merged.arena.stmt(while_id) else {
            panic!("expected While");
        };
        assert!(matches!(merged.arena.stmt(body[0]), Stmt::GhostBlock(_)));
    }

    #[test]
    fn discovers_mixed_dk_and_bck_modules_in_src_deterministically() {
        let mut loader = InMemoryPackageLoader::from_entries([
            (
                "mix/dekker.toml",
                "[package]\nname = \"mix.pkg\"\nversion = \"0.2.0\"\n",
            ),
            (
                "mix/src/b_clean.bck",
                "@profile(systems)\nmodule mix.clean exports [answer]\n\nfn answer() -> u64 {\n    return 42\n}\n",
            ),
            (
                "mix/src/a_classic.dk",
                "namespace Mix.Classic;\npub u64 Base() {\n    return 10;\n}\n",
            ),
            ("mix/src/notes.md", "# Ignored non-source file\n"),
        ]);

        let mut diags = DiagnosticBag::new();
        let manifest = parse_manifest(
            &loader.read_file(Path::new("mix/dekker.toml")).unwrap(),
            &mut diags,
        );
        assert!(!diags.has_errors());

        let discovered = collect_package_module_paths(Path::new("mix"), &manifest, &mut loader);
        let rels: Vec<String> = discovered
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(rels, vec!["mix/src/a_classic.dk", "mix/src/b_clean.bck"]);

        let loaded =
            load_package_with_loader(Path::new("mix/dekker.toml"), &mut loader, &mut diags)
                .unwrap_or_else(|| panic!("{}", diags.to_human("mix/dekker.toml")));
        assert_eq!(loaded.module_files.len(), 2);
    }

    #[test]
    fn merges_multi_module_bck_declarations_and_remaps_all_arena_side_tables() {
        use dekker_front::ast::{
            BckFnMeta, BckTypeMeta, BinaryOp, ConstDecl, ContractKind, ExecProfile, FieldDecl,
            InterfaceMethodSig, OwnershipCap, ParamDecl, ParamMode, StateSetDecl, StructDecl,
            TypeRef, UnaryOp, ValueVariantArm, ValueVariantDecl,
        };

        // Module 1 (`wire.types`): populates its own local `ExprId(0..)` and `StmtId(0..)`
        let mut m1 = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "wire.types".to_string(),
            exports: vec![
                ("MAGIC_V1".to_string(), Span::default()),
                ("ConnState".to_string(), Span::default()),
                ("ParseErr".to_string(), Span::default()),
                ("Clock".to_string(), Span::default()),
                ("Frame".to_string(), Span::default()),
            ],
            ..Module::default()
        };
        let magic_init = m1
            .arena
            .alloc_expr(Expr::IntLit("0x4E4B".to_string()), Span::default());
        m1.consts.push(ConstDecl {
            is_pub: false,
            ty: TypeRef {
                name: "u32".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span: Span::default(),
            },
            name: "MAGIC_V1".to_string(),
            init: magic_init,
            span: Span::default(),
        });
        m1.states.push(StateSetDecl {
            name: "ConnState".to_string(),
            states: vec!["Raw".to_string(), "Verified".to_string()],
            span: Span::default(),
        });
        m1.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: false,
            name: "ParseErr".to_string(),
            type_params: Vec::new(),
            arms: vec![ValueVariantArm {
                name: "BadMagic".to_string(),
                fields: Vec::new(),
                span: Span::default(),
            }],
            span: Span::default(),
        });
        m1.effects.push(EffectDecl {
            attrs: Vec::new(),
            is_pub: false,
            name: "Clock".to_string(),
            type_params: Vec::new(),
            methods: vec![InterfaceMethodSig {
                attrs: Vec::new(),
                ret_ty: TypeRef {
                    name: "i64".to_string(),
                    unit: Some("ms".to_string()),
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                },
                name: "now_mono".to_string(),
                params: Vec::new(),
                effects: Vec::new(),
                contracts: Vec::new(),
                span: Span::default(),
            }],
            span: Span::default(),
        });
        let zero_inv = m1
            .arena
            .alloc_expr(Expr::IntLit("0".to_string()), Span::default());
        let len_sym = m1.arena.text.intern("len");
        let len_id = m1.arena.alloc_expr(Expr::Ident(len_sym), Span::default());
        let inv_cmp = m1.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Ge,
                lhs: len_id,
                rhs: zero_inv,
            },
            Span::default(),
        );
        let def_ten = m1
            .arena
            .alloc_expr(Expr::IntLit("10".to_string()), Span::default());
        let mut fmeta = BTreeMap::new();
        fmeta.insert(
            "len".to_string(),
            BckFieldMeta {
                type_meta: BckTypeMeta::default(),
                default_init: Some(def_ten),
                since_version: Some(2),
            },
        );
        m1.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_wire: false,
            name: "Frame".to_string(),
            generic_params: Vec::new(),
            fields: vec![FieldDecl {
                attrs: Vec::new(),
                ty: TypeRef {
                    name: "u32".to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                },
                name: "len".to_string(),
                span: Span::default(),
            }],
            span: Span::default(),
        });
        m1.arena.bck_schema_meta.insert(
            "Frame".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: vec![ContractClause {
                    kind: ContractKind::Invariant,
                    expr: Some(inv_cmp),
                    extra_exprs: Vec::new(),
                    expr_text: "len >= 0".to_string(),
                    span: Span::default(),
                }],
                pick_source: None,
                field_meta: fmeta,
            },
        );

        // Module 2 (`wire.app`): imports `wire.types` and ALSO allocates starting from `ExprId(0)` / `StmtId(0)`!
        let mut m2 = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "wire.app".to_string(),
            usings: vec![("wire.types".to_string(), None, Span::default())],
            exports: vec![("validate".to_string(), Span::default())],
            ..Module::default()
        };
        let f_sym = m2.arena.text.intern("f");
        let f_expr = m2.arena.alloc_expr(Expr::Ident(f_sym), Span::default());
        let len_sym2 = m2.arena.text.intern("len");
        let deref_expr = m2.arena.alloc_expr(
            Expr::Field {
                base: f_expr,
                field: len_sym2,
            },
            Span::default(),
        );
        m2.arena.link_deref_exprs.insert(deref_expr);
        let zero_ms = m2
            .arena
            .alloc_expr(Expr::IntLit("0".to_string()), Span::default());
        m2.arena.expr_unit_tags.insert(zero_ms, "ms".to_string());
        let pos_cond = m2.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Gt,
                lhs: deref_expr,
                rhs: zero_ms,
            },
            Span::default(),
        );
        let neg_cond = m2.arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Not,
                rhs: pos_cond,
            },
            Span::default(),
        );
        let bad_sym = m2.arena.text.intern("BadMagic");
        let bad_expr = m2.arena.alloc_expr(Expr::Ident(bad_sym), Span::default());
        let err_expr = m2.arena.alloc_expr(Expr::ErrVal(bad_expr), Span::default());
        let fail_sid = m2
            .arena
            .alloc_stmt(Stmt::Return(Some(err_expr)), Span::default());
        m2.arena.fail_stmts.insert(fail_sid);
        let must_sid = m2.arena.alloc_stmt(
            Stmt::If {
                cond: neg_cond,
                then_body: vec![fail_sid],
                else_body: Vec::new(),
            },
            Span::default(),
        );
        m2.arena.must_stmts.insert(must_sid);

        let f_expr2 = m2.arena.alloc_expr(Expr::Ident(f_sym), Span::default());
        let f_expr3 = m2.arena.alloc_expr(Expr::Ident(f_sym), Span::default());
        let deref_expr2 = m2.arena.alloc_expr(
            Expr::Field {
                base: f_expr2,
                field: len_sym2,
            },
            Span::default(),
        );
        m2.arena.link_deref_exprs.insert(deref_expr2);
        let morph_expr = m2.arena.alloc_expr(
            Expr::Call {
                callee: f_expr3,
                args: vec![deref_expr2],
            },
            Span::default(),
        );
        m2.arena
            .morph_exprs
            .insert(morph_expr, (f_expr3, "Verified".to_string()));
        m2.arena
            .call_arg_labels
            .insert(morph_expr, vec![Some("len".to_string())]);
        let ret_sid = m2
            .arena
            .alloc_stmt(Stmt::Return(Some(morph_expr)), Span::default());

        let def_flag = m2
            .arena
            .alloc_expr(Expr::IntLit("64".to_string()), Span::default());
        m2.arena.bck_param_meta.insert(
            ("validate".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Iso),
                    is_secret: false,
                    brand: None,
                    state_tag: Some("Raw".to_string()),
                    type_args: Vec::new(),
                },
                is_named_flag: false,
                default_init: None,
            },
        );
        m2.arena.bck_param_meta.insert(
            ("validate".to_string(), 1),
            BckParamMeta {
                type_meta: BckTypeMeta::default(),
                is_named_flag: true,
                default_init: Some(def_flag),
            },
        );
        m2.arena.bck_ret_meta.insert(
            "validate".to_string(),
            BckTypeMeta {
                cap: Some(OwnershipCap::Iso),
                is_secret: false,
                brand: None,
                state_tag: Some("Verified".to_string()),
                type_args: Vec::new(),
            },
        );
        m2.arena.bck_fn_meta.insert(
            "validate".to_string(),
            BckFnMeta {
                using_caps: vec!["Clock".to_string()],
                ..BckFnMeta::default()
            },
        );
        m2.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: TypeRef {
                name: "Frame".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: Some(Box::new(TypeRef {
                    name: "ParseErr".to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                })),
                span: Span::default(),
            },
            name: "validate".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "Frame".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "f".to_string(),
                    span: Span::default(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "usize".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "limit".to_string(),
                    span: Span::default(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![must_sid, ret_sid]),
            span: Span::default(),
        });

        let ok_lit = m2.arena.alloc_expr(Expr::BoolLit(true), Span::default());
        let chk_sid = m2.arena.alloc_stmt(Stmt::ExprStmt(ok_lit), Span::default());
        m2.arena.check_stmts.insert(chk_sid);
        m2.verifies.push(VerifyBlockDecl {
            name: "smoke_check".to_string(),
            body: vec![chk_sid],
            span: Span::default(),
        });

        let mut diags = DiagnosticBag::new();
        let merged = merge_modules(
            &[(&m1, false), (&m2, false)],
            "wire.app",
            &DekkerManifest::default(),
            &mut diags,
        );
        assert!(!diags.has_errors(), "{}", diags.to_human("merged.bck"));

        assert_eq!(merged.syntax_style, SyntaxStyle::Clean);
        assert_eq!(merged.profile, Some(ExecProfile::Systems));
        assert_eq!(merged.states.len(), 1);
        assert_eq!(merged.variants.len(), 1);
        assert_eq!(merged.effects.len(), 1);
        assert_eq!(merged.verifies.len(), 1);
        assert_eq!(merged.consts.len(), 1);
        assert_eq!(merged.consts[0].name, "MAGIC_V1");

        // Verify all offset-remapped `.bck` side-tables in `merged.arena` render back cleanly!
        let rendered = crate::view::render_module_style(&merged, SyntaxStyle::Clean);
        assert!(
            rendered.contains("state ConnState { Raw | Verified }"),
            "{rendered}"
        );
        assert!(
            rendered.contains("variant ParseErr {\n    BadMagic\n}"),
            "{rendered}"
        );
        assert!(
            rendered.contains("effect Clock {\n    fn now_mono() -> i64[ms]\n}"),
            "{rendered}"
        );
        assert!(
            rendered.contains("@since(2)\n    len : u32 := 10"),
            "{rendered}"
        );
        assert!(rendered.contains("invariant len >= 0"), "{rendered}");
        assert!(
            rendered.contains("fn validate(f : iso Frame@Raw, @limit : usize := 64) -> iso Frame@Verified ! ParseErr using [Clock]"),
            "{rendered}"
        );
        assert!(
            rendered.contains("must f ~> len > 0[ms] else fail BadMagic"),
            "{rendered}"
        );
        assert!(
            rendered.contains("return f@Verified(@len f ~> len)"),
            "{rendered}"
        );
        assert!(
            rendered.contains("verify smoke_check {\n    check true\n}"),
            "{rendered}"
        );
    }

    #[test]
    fn multi_module_bck_package_shifts_offset_zero_spans_preserves_main_verifies_and_stamps_origin_ns(
    ) {
        // Both files place `const` with `secret` / `val` metadata at exact byte offset `89..99`
        // so unshifted `(start, end)` spans in `bck_type_meta_by_span` genuinely collide!
        let mod_a_src = concat!(
            "@profile(app)\n",
            "module vault.token exports [Token, Node, make_token, token_id, hop]\n",
            "const KEY : secret u64 := 7\n",
            "schema Node[@G1] {\n",
            "    id : u64\n",
            "    next : Link[Node @G1]?\n",
            "}\n",
            "schema Token {\n",
            "    id : u64\n",
            "    raw_key : secret u64\n",
            "}\n",
            "fn make_token(id : u64) -> Token {\n",
            "    return Token(@id id, @raw_key KEY)\n",
            "}\n",
            "fn token_id(t : Token) -> u64 {\n",
            "    return t.id\n",
            "}\n",
            "fn hop[@G1](pool : topology[Node] @G1, cur : Link[Node @G1]) -> Link[Node @G1]? {\n",
            "    return cur ~> next\n",
            "}\n",
        );
        let mod_b_src = concat!(
            "@profile(app)\n",
            "module vault.app exports []\n",
            "import vault.token\n",
            "// pad_20_bytes_here!\n",
            "const TAG : u64        := 9\n",
            "fn hop_wrapper[@G2](pool : topology[Node] @G2, cur : Link[Node @G2]) -> Link[Node @G2]? {\n",
            "    return hop(pool, cur)\n",
            "}\n",
            "fn main() -> i32 {\n",
            "    let tok := make_token(TAG)\n",
            "    let got := token_id(tok)\n",
            "    check got == 9\n",
            "    return 0\n",
            "}\n",
            "verify cross_module_token {\n",
            "    let t := make_token(42)\n",
            "    check token_id(t) == 42\n",
            "}\n",
        );

        let mut parse_diags = DiagnosticBag::new();
        let m_a = dekker_front::bck_parser::parse_bck_module(mod_a_src, &mut parse_diags);
        let m_b = dekker_front::bck_parser::parse_bck_module(mod_b_src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("parse.bck")
        );
        assert!(
            m_a.arena
                .bck_type_meta_by_span
                .values()
                .any(|tm| tm.is_secret),
            "expected `secret` span metadata in module A"
        );
        assert!(
            m_b.arena
                .bck_type_meta_by_span
                .values()
                .any(|tm| tm.brand.as_deref() == Some("G2")),
            "expected `@G2` brand span metadata in module B"
        );

        let expected_span_meta_count =
            m_a.arena.bck_type_meta_by_span.len() + m_b.arena.bck_type_meta_by_span.len();

        let mut merge_diags = DiagnosticBag::new();
        let merged = merge_modules(
            &[(&m_a, false), (&m_b, false)],
            "vault.app",
            &DekkerManifest::default(),
            &mut merge_diags,
        );
        assert!(
            !merge_diags.has_errors(),
            "{}",
            merge_diags.to_human("merged.bck")
        );

        // 1. Disjoint span offsets: ZERO `(start, end)` entries lost on merge!
        assert_eq!(
            merged.arena.bck_type_meta_by_span.len(),
            expected_span_meta_count,
            "merged `bck_type_meta_by_span` lost entries due to span collision!"
        );
        assert!(merged
            .arena
            .bck_type_meta_by_span
            .values()
            .any(|tm| tm.is_secret));
        assert!(merged
            .arena
            .bck_type_meta_by_span
            .values()
            .any(|tm| tm.brand.as_deref() == Some("G1")));
        assert!(merged
            .arena
            .bck_type_meta_by_span
            .values()
            .any(|tm| tm.brand.as_deref() == Some("G2")));

        // 2. Private `fn main` in `vault.app` is NOT mangled to `DkMod1__main`!
        assert!(
            merged.functions.iter().any(|f| f.name == "main"),
            "private `.bck` `fn main` must not be mangled: {:?}",
            merged
                .functions
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(merged.verifies.len(), 1);

        // 3. `__bck_origin_ns` stamped accurately on `StructDecl` and `FnDecl`!
        let token_struct = merged
            .structs
            .iter()
            .find(|s| s.name == "Token")
            .expect("Token struct");
        assert!(
            token_struct.attrs.iter().any(|a| {
                a.name == "__bck_origin_ns"
                    && a.args.first().map(|arg| arg.value.as_str()) == Some("vault.token")
            }),
            "Token must carry `__bck_origin_ns(vault.token)`: {:?}",
            token_struct.attrs
        );
        let main_fn = merged
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("main fn");
        assert!(
            main_fn.attrs.iter().any(|a| {
                a.name == "__bck_origin_ns"
                    && a.args.first().map(|arg| arg.value.as_str()) == Some("vault.app")
            }),
            "main must carry `__bck_origin_ns(vault.app)`: {:?}",
            main_fn.attrs
        );

        // 4. Exporter's own `make_token`/`token_id` + importer's `main`/`hop`/`verify` pass `bck_check`!
        let mut chk_diags = DiagnosticBag::new();
        let _ = crate::bck_check::check_bck_module(&merged, &mut chk_diags);
        assert!(
            !chk_diags.has_errors(),
            "valid multi-module `.bck` package failed `bck_check`:\n{}",
            chk_diags.to_human("merged.bck")
        );

        // 5. Internal `__bck_origin_ns` attributes must never leak into rendered views!
        let clean_view = crate::view::render_module_style(&merged, SyntaxStyle::Clean);
        assert!(!clean_view.contains("__bck_origin_ns"), "{clean_view}");

        // 6. Cross-module `pub schema` opacity (`DK-E333`): importer `vault.bad` directly
        // reading `tok.id` or constructing `Token(...)` outside `vault.token` fails closed!
        let bad_importer_src = concat!(
            "@profile(app)\n",
            "module vault.bad exports []\n",
            "import vault.token\n",
            "fn peek(t : Token) -> u64 {\n",
            "    return t.id\n",
            "}\n",
        );
        let mut bad_diags = DiagnosticBag::new();
        let m_bad = dekker_front::bck_parser::parse_bck_module(bad_importer_src, &mut bad_diags);
        assert!(
            !bad_diags.has_errors(),
            "{}",
            bad_diags.to_human("parse_bad.bck")
        );
        let merged_bad = merge_modules(
            &[(&m_a, false), (&m_bad, false)],
            "vault.bad",
            &DekkerManifest::default(),
            &mut bad_diags,
        );
        let _ = crate::bck_check::check_bck_module(&merged_bad, &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E333"),
            "expected `DK-E333` for cross-module `pub schema` field access:\n{}",
            bad_diags.to_human("vault.bad")
        );
    }

    #[test]
    fn mixed_dk_and_bck_package_linking_and_classic_slice_struct_work_end_to_end() {
        // 1. `.bck` entry (`app.bck`) importing Classic `.dk` helper (`lib.dk`)
        let dk_lib_src = r#"
namespace Math.Lib;

pub u64 Double(u64 x) {
    return x * 2;
}
"#;
        let bck_app_src = r#"@profile(app)
module math.app exports []
import Math.Lib

fn main() -> i32 {
    let doubled := Double(21)
    check doubled == 42
    return 0
}
"#;
        let mut diags = DiagnosticBag::new();
        let m_dk_lib = dekker_front::parser::parse_module(dk_lib_src, &mut diags);
        let m_bck_app = dekker_front::bck_parser::parse_bck_module(bck_app_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("parse"));

        let merged_clean_entry = merge_modules(
            &[(&m_dk_lib, false), (&m_bck_app, false)],
            "math.app",
            &DekkerManifest::default(),
            &mut diags,
        );
        assert!(
            !diags.has_errors(),
            "mixed `.dk` helper + `.bck` entry merge failed:\n{}",
            diags.to_human("math.app")
        );
        assert_eq!(merged_clean_entry.syntax_style, SyntaxStyle::Clean);
        let _ = crate::lower_to_dir(&merged_clean_entry, &mut diags);
        assert!(
            !diags.has_errors(),
            "mixed `.dk` helper + `.bck` entry failed `lower_to_dir`:\n{}",
            diags.to_human("math.app")
        );

        // 2. Classic `region` in `.dk` helper imported into `.bck`-entry fails closed with `DK-E215`
        let dk_reg_src = r#"
namespace Math.RegLib;

pub region Counters[16] {
    u64 Val;
}
"#;
        let mut reg_diags = DiagnosticBag::new();
        let m_dk_reg = dekker_front::parser::parse_module(dk_reg_src, &mut reg_diags);
        let _ = merge_modules(
            &[(&m_dk_reg, false), (&m_bck_app, false)],
            "math.app",
            &DekkerManifest::default(),
            &mut reg_diags,
        );
        assert!(
            reg_diags.items().iter().any(|d| d.code == "DK-E215"),
            "expected `DK-E215` when linking Classic `region` into `.bck` entry:\n{}",
            reg_diags.to_human("reg")
        );

        // 3. Classic `.dk` entry importing pure scalar `.bck` helper normalizes `usize`/`unit`
        let bck_helper_src = r#"module math.helper exports [triple_idx]

fn triple_idx(n : usize) -> usize {
    return n * 3
}
"#;
        let dk_app_src = r#"
namespace Math.ClassicApp;

using math.helper;

i32 Main() {
    u64 v = triple_idx(14);
    if (v == 42) {
        return 0;
    }
    return 1;
}
"#;
        let mut classic_entry_diags = DiagnosticBag::new();
        let m_bck_helper =
            dekker_front::bck_parser::parse_bck_module(bck_helper_src, &mut classic_entry_diags);
        let m_dk_app = dekker_front::parser::parse_module(dk_app_src, &mut classic_entry_diags);
        assert!(
            !classic_entry_diags.has_errors(),
            "{}",
            classic_entry_diags.to_human("parse_classic_entry")
        );
        let merged_classic_entry = merge_modules(
            &[(&m_bck_helper, false), (&m_dk_app, false)],
            "Math.ClassicApp",
            &DekkerManifest::default(),
            &mut classic_entry_diags,
        );
        assert!(
            !classic_entry_diags.has_errors(),
            "{}",
            classic_entry_diags.to_human("merge_classic_entry")
        );
        assert_eq!(merged_classic_entry.syntax_style, SyntaxStyle::Classic);
        let triple_fn = merged_classic_entry
            .functions
            .iter()
            .find(|f| f.name == "triple_idx")
            .expect("triple_idx");
        assert_eq!(triple_fn.ret_ty.name, "u64");
        assert_eq!(triple_fn.params[0].ty.name, "u64");
        let _ = crate::lower_to_dir(&merged_classic_entry, &mut classic_entry_diags);
        assert!(
            !classic_entry_diags.has_errors(),
            "Classic `.dk` entry + scalar `.bck` helper failed `lower_to_dir`:\n{}",
            classic_entry_diags.to_human("Math.ClassicApp")
        );

        // 4. Classic `.dk` multi-module package defining `pub struct Slice` in `lib.dk` and importing it in `app.dk`
        let slice_lib_dk = r#"
namespace Buf.Lib;

pub struct Slice {
    u64 Len;
}

pub Slice NewSlice(u64 n) {
    return Slice { Len = n };
}
"#;
        let slice_app_dk = r#"
namespace Buf.App;

using Buf.Lib;

i32 Main() {
    Slice s = NewSlice(8);
    if (s.Len == 8) {
        return 0;
    }
    return 1;
}
"#;
        let mut slice_diags = DiagnosticBag::new();
        let m_slib = dekker_front::parser::parse_module(slice_lib_dk, &mut slice_diags);
        let m_sapp = dekker_front::parser::parse_module(slice_app_dk, &mut slice_diags);
        let merged_slice = merge_modules(
            &[(&m_slib, false), (&m_sapp, false)],
            "Buf.App",
            &DekkerManifest::default(),
            &mut slice_diags,
        );
        let _ = crate::lower_to_dir(&merged_slice, &mut slice_diags);
        assert!(
            !slice_diags.has_errors(),
            "Classic `.dk` multi-module `pub struct Slice` failed:\n{}",
            slice_diags.to_human("Buf.App")
        );
    }

    #[test]
    fn max_solver_ms_manifest_parsing_ceiling_dk_e703_and_malformed_dk_e709() {
        // 1. Valid `max_solver_ms` parses with underscores and propagates into merged module DIR policy.
        let valid_toml = r#"
[package]
name = "demo.solver_budget"
version = "0.1.0"

[policy]
deterministic = true
max_solver_ms = 1_500
"#;
        let mut d_ok = DiagnosticBag::new();
        let manifest = parse_manifest(valid_toml, &mut d_ok);
        assert!(!d_ok.has_errors(), "{}", d_ok.to_human("dekker.toml"));
        assert_eq!(manifest.policy.max_solver_ms, Some(1500));

        let tighten_mod_src = r#"
[ModulePolicy(Deterministic = true, MaxSolverMs = 750)]
namespace Demo.SolverBudget;
u64 Id(u64 x) { return x; }
"#;
        let m_tight = parse_module(tighten_mod_src, &mut d_ok);
        enforce_package_policy_non_weakening(&m_tight, &manifest.policy, &mut d_ok);
        assert!(
            !d_ok.has_errors(),
            "tightening MaxSolverMs below package ceiling must pass:\n{}",
            d_ok.to_human("tight.dk")
        );
        let merged = merge_modules(
            &[(&m_tight, false)],
            "Demo.SolverBudget",
            &manifest,
            &mut d_ok,
        );
        let dir = crate::lower_to_dir(&merged, &mut d_ok);
        assert!(!d_ok.has_errors(), "{}", d_ok.to_human("merged.dk"));
        assert_eq!(dir.policy.max_solver_ms, Some(750));

        // Package default propagates when module omits `MaxSolverMs`.
        let inherit_mod_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.SolverInherit;
u64 Id(u64 x) { return x; }
"#;
        let m_inherit = parse_module(inherit_mod_src, &mut d_ok);
        let merged_inherit = merge_modules(
            &[(&m_inherit, false)],
            "Demo.SolverInherit",
            &manifest,
            &mut d_ok,
        );
        let dir_inherit = crate::lower_to_dir(&merged_inherit, &mut d_ok);
        assert!(!d_ok.has_errors(), "{}", d_ok.to_human("inherit.dk"));
        assert_eq!(dir_inherit.policy.max_solver_ms, Some(1500));

        // 2. Module exceeding package `max_solver_ms` ceiling fails closed with `DK-E703`.
        let exceed_mod_src = r#"
[ModulePolicy(Deterministic = true, MaxSolverMs = 2000)]
namespace Demo.SolverExceed;
u64 Id(u64 x) { return x; }
"#;
        let mut d_exceed = DiagnosticBag::new();
        let m_exceed = parse_module(exceed_mod_src, &mut d_exceed);
        enforce_package_policy_non_weakening(&m_exceed, &manifest.policy, &mut d_exceed);
        assert!(
            d_exceed
                .items()
                .iter()
                .any(|d| d.code == "DK-E703" && d.message.contains("MaxSolverMs")),
            "expected DK-E703 when module MaxSolverMs exceeds dekker.toml max_solver_ms:\n{}",
            d_exceed.to_human("exceed.dk")
        );

        // 3. Malformed `max_solver_ms` in `dekker.toml` and `[ModulePolicy]` fails closed with `DK-E709`.
        for bad_val in ["\"bad\"", "-10", "true", "99999999999999"] {
            let bad_toml = format!(
                "[package]\nname = \"demo.bad_solver_ms\"\n\n[policy]\nmax_solver_ms = {bad_val}\n"
            );
            let mut d_bad = DiagnosticBag::new();
            let _ = parse_manifest(&bad_toml, &mut d_bad);
            assert!(
                d_bad
                    .items()
                    .iter()
                    .any(|d| d.code == "DK-E709" && d.message.contains("max_solver_ms")),
                "expected DK-E709 for `max_solver_ms = {bad_val}`, got:\n{}",
                d_bad.to_human("dekker.toml")
            );
        }

        let bad_mod_policy = r#"
[ModulePolicy(MaxSolverMs = "not_an_int")]
namespace Demo.BadModSolverMs;
u64 Id(u64 x) { return x; }
"#;
        let mut d_bad_mod = DiagnosticBag::new();
        let m_bad_mod = parse_module(bad_mod_policy, &mut d_bad_mod);
        enforce_package_policy_non_weakening(&m_bad_mod, &manifest.policy, &mut d_bad_mod);
        assert!(
            d_bad_mod
                .items()
                .iter()
                .any(|d| d.code == "DK-E709" && d.message.contains("MaxSolverMs")),
            "expected DK-E709 for malformed ModulePolicy MaxSolverMs:\n{}",
            d_bad_mod.to_human("bad_mod.dk")
        );
    }
}

#![forbid(unsafe_code)]

//! Zero-dependency `dekker.toml` package manifest parser, cross-module `using`
//! resolver, dependency capability-ceiling verifier (`DK-E702`..`DK-E705`),
//! and lossless arena-remapping multi-module linker for Dekker v0.2.0.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use dekker_front::ast::{
    AstArena, Attr, AttrArg, ContractClause, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody,
    LambdaParam, Module, Stmt, StmtId, SwitchArm, SwitchExprArm, SwitchPattern, SymId,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parser::parse_module;

use crate::sha256::sha256_hex;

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
                "package `{}` declares no `.dk` modules in `{}`",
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
        let m = parse_module(&src, diags);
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

fn read_dep_manifest<L: PackageSourceLoader + ?Sized>(
    dep: &DependencySpec,
    dep_root: &Path,
    loader: &mut L,
    dep_span: Span,
    diags: &mut DiagnosticBag,
) -> Option<(PathBuf, String)> {
    let manifest_path = if dep_root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("dekker.toml"))
    {
        dep_root.to_path_buf()
    } else {
        dep_root.join("dekker.toml")
    };
    match loader.read_file(&manifest_path) {
        Ok(raw) => Some((manifest_path, raw)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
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
            None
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
            None
        }
    }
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
    let (dep_manifest_path, dep_raw) = read_dep_manifest(dep, &dep_root, loader, dep_span, diags)?;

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
        let dm = parse_module(&dsrc, diags);
        enforce_package_policy_non_weakening(&dm, &dep_manifest.policy, diags);

        // Library dependencies must not define `Main()`
        if dm.functions.iter().any(|f| f.name == "Main") {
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
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("dk"))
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

fn merge_modules(
    ordered: &[(&Module, bool)],
    entry_namespace: &str,
    manifest: &DekkerManifest,
    diags: &mut DiagnosticBag,
) -> Module {
    let resolved_modules = crate::visibility::resolve_package_visibility(ordered, diags);
    let ordered_resolved: Vec<(&Module, bool)> = resolved_modules
        .iter()
        .zip(ordered.iter().map(|&(_, is_dep)| is_dep))
        .collect();
    let mut merged = Module {
        namespace: entry_namespace.to_string(),
        visibility_resolved: true,
        ..Module::default()
    };

    // Synthesize unified [ModulePolicy] honoring package [policy] + root module overrides
    let mut det = manifest.policy.deterministic;
    let mut ct = manifest.policy.constant_time;
    let mut ndg = manifest.policy.no_dynamic_growth;
    let mut max_stack = manifest.policy.max_stack_bytes;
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

    // Merge all declarations in topological order, remapping AST arena IDs cleanly
    let mut seen_units: BTreeSet<String> = BTreeSet::new();
    for &(m, is_dep) in &ordered_resolved {
        for u in &m.units {
            if seen_units.insert(u.name.clone()) {
                merged.units.push(u.clone());
            }
        }
        merged.type_aliases.extend(m.type_aliases.iter().cloned());
        for c in &m.consts {
            let mut remapped = c.clone();
            remapped.init = remap_expr(c.init, &m.arena, &mut merged.arena);
            merged.consts.push(remapped);
        }
        merged.enums.extend(m.enums.iter().cloned());
        merged.structs.extend(m.structs.iter().cloned());
        for cols in &m.columns {
            let mut c_cloned = cols.clone();
            for col in &mut c_cloned.columns {
                col.derived_expr = col
                    .derived_expr
                    .map(|e| remap_expr(e, &m.arena, &mut merged.arena));
            }
            merged.columns.push(c_cloned);
        }
        for iface in &m.interfaces {
            let mut iface_cloned = iface.clone();
            for meth in &mut iface_cloned.methods {
                meth.contracts = remap_contracts(&meth.contracts, &m.arena, &mut merged.arena);
            }
            merged.interfaces.push(iface_cloned);
        }
        merged.protocols.extend(m.protocols.iter().cloned());
        merged.phases.extend(m.phases.iter().cloned());
        for reg in &m.regions {
            let mut r_cloned = reg.clone();
            for member in &mut r_cloned.members {
                if let dekker_front::ast::RegionMember::Column(col) = member {
                    col.derived_expr = col
                        .derived_expr
                        .map(|e| remap_expr(e, &m.arena, &mut merged.arena));
                }
            }
            for case_decl in &mut r_cloned.cases {
                for member in &mut case_decl.members {
                    if let dekker_front::ast::RegionMember::Column(col) = member {
                        col.derived_expr = col
                            .derived_expr
                            .map(|e| remap_expr(e, &m.arena, &mut merged.arena));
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
                .map(|meth| remap_fn(meth, &m.arena, &mut merged.arena))
                .collect();
            merged.implements.push(imp_cloned);
        }

        for f in &m.functions {
            let remapped = remap_fn(f, &m.arena, &mut merged.arena);
            merged.functions.push(remapped);
        }

        for f in &m.lattices {
            let remapped = remap_fn(f, &m.arena, &mut merged.arena);
            merged.lattices.push(remapped);
        }

        for p in &m.pipelines {
            let mut p_cloned = p.clone();
            p_cloned.steps = p
                .steps
                .iter()
                .map(|&sid| remap_stmt(sid, &m.arena, &mut merged.arena))
                .collect();
            merged.pipelines.push(p_cloned);
        }

        for mig in &m.migrations {
            let mut mig_cloned = mig.clone();
            for clause in &mut mig_cloned.clauses {
                match clause {
                    dekker_front::ast::MigrateClause::Add { expr, .. }
                    | dekker_front::ast::MigrateClause::Transform { expr, .. } => {
                        *expr = remap_expr(*expr, &m.arena, &mut merged.arena);
                    }
                    dekker_front::ast::MigrateClause::Keep { .. }
                    | dekker_front::ast::MigrateClause::Rename { .. }
                    | dekker_front::ast::MigrateClause::Drop { .. } => {}
                }
            }
            mig_cloned.contracts = remap_contracts(&mig.contracts, &m.arena, &mut merged.arena);
            merged.migrations.push(mig_cloned);
        }

        if !is_dep {
            merged.claims.extend(m.claims.iter().cloned());
        }
    }

    merged
}

fn remap_sym(sym: SymId, src: &AstArena, dst: &mut AstArena) -> SymId {
    dst.text.intern(src.text.resolve(sym))
}

fn remap_contract(c: &ContractClause, src: &AstArena, dst: &mut AstArena) -> ContractClause {
    ContractClause {
        kind: c.kind,
        expr: c.expr.map(|e| remap_expr(e, src, dst)),
        extra_exprs: c
            .extra_exprs
            .iter()
            .map(|&e| remap_expr(e, src, dst))
            .collect(),
        expr_text: c.expr_text.clone(),
        span: c.span,
    }
}

fn remap_contracts(
    contracts: &[ContractClause],
    src: &AstArena,
    dst: &mut AstArena,
) -> Vec<ContractClause> {
    contracts
        .iter()
        .map(|c| remap_contract(c, src, dst))
        .collect()
}

fn remap_fn(f: &FnDecl, src: &AstArena, dst: &mut AstArena) -> FnDecl {
    let mut out = f.clone();
    out.contracts = remap_contracts(&f.contracts, src, dst);
    out.body = match &f.body {
        FnBody::Todo => FnBody::Todo,
        FnBody::Block(stmts) => {
            FnBody::Block(stmts.iter().map(|&sid| remap_stmt(sid, src, dst)).collect())
        }
    };
    out
}

fn remap_stmt(stmt_id: StmtId, src: &AstArena, dst: &mut AstArena) -> StmtId {
    let span = src.stmt_span(stmt_id);
    let is_const = src.const_stmts.contains(&stmt_id);
    let is_comptime_if = src.comptime_if_stmts.contains(&stmt_id);
    let is_ghost = src.ghost_stmts.contains(&stmt_id);
    let remapped_loop_contracts = src
        .loop_contracts
        .get(&stmt_id)
        .map(|cs| remap_contracts(cs, src, dst));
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
            init: remap_expr(*init, src, dst),
        },
        Stmt::Assign { target, op, value } => Stmt::Assign {
            target: remap_expr(*target, src, dst),
            op: *op,
            value: remap_expr(*value, src, dst),
        },
        Stmt::ExprStmt(e) => Stmt::ExprStmt(remap_expr(*e, src, dst)),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => Stmt::If {
            cond: remap_expr(*cond, src, dst),
            then_body: then_body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
            else_body: else_body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => Stmt::With {
            var: remap_sym(*var, src, dst),
            init: remap_expr(*init, src, dst),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
            else_body: else_body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::Switch { scrutinee, arms } => Stmt::Switch {
            scrutinee: remap_expr(*scrutinee, src, dst),
            arms: arms
                .iter()
                .map(|a| SwitchArm {
                    pattern: remap_switch_pattern(&a.pattern, src, dst),
                    body: a.body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
                    span: a.span,
                })
                .collect(),
        },
        Stmt::While { cond, body } => Stmt::While {
            cond: remap_expr(*cond, src, dst),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => Stmt::For {
            init: init.map(|s| remap_stmt(s, src, dst)),
            cond: cond.map(|e| remap_expr(e, src, dst)),
            step: step.map(|s| remap_stmt(s, src, dst)),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => Stmt::ForRange {
            var: remap_sym(*var, src, dst),
            start: remap_expr(*start, src, dst),
            end: remap_expr(*end, src, dst),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::Defer { body } => Stmt::Defer {
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::Break => Stmt::Break,
        Stmt::Continue => Stmt::Continue,
        Stmt::Parallel(body) => {
            Stmt::Parallel(body.iter().map(|&s| remap_stmt(s, src, dst)).collect())
        }
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => Stmt::Foreach {
            parallel: *parallel,
            var: remap_sym(*var, src, dst),
            region_expr: remap_expr(*region_expr, src, dst),
            reductions: reductions
                .iter()
                .map(|r| dekker_front::ast::ReduceClause {
                    acc: remap_sym(r.acc, src, dst),
                    op: r.op,
                    span: r.span,
                })
                .collect(),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::Snapshot { region_expr, body } => Stmt::Snapshot {
            region_expr: remap_expr(*region_expr, src, dst),
            body: body.iter().map(|&s| remap_stmt(s, src, dst)).collect(),
        },
        Stmt::GhostBlock(body) => {
            Stmt::GhostBlock(body.iter().map(|&s| remap_stmt(s, src, dst)).collect())
        }
        Stmt::Return(opt) => Stmt::Return(opt.map(|e| remap_expr(e, src, dst))),
    };
    let remapped_id = dst.alloc_stmt(mapped, span);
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
    remapped_id
}

fn remap_switch_pattern(pat: &SwitchPattern, src: &AstArena, dst: &mut AstArena) -> SwitchPattern {
    match pat {
        SwitchPattern::Expr(e) => SwitchPattern::Expr(remap_expr(*e, src, dst)),
        SwitchPattern::Ok(b) => SwitchPattern::Ok(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::Err(b) => SwitchPattern::Err(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::Some(b) => SwitchPattern::Some(b.map(|s| remap_sym(s, src, dst))),
        SwitchPattern::None => SwitchPattern::None,
        SwitchPattern::Default => SwitchPattern::Default,
    }
}

fn remap_expr(expr_id: ExprId, src: &AstArena, dst: &mut AstArena) -> ExprId {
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
                    InterpPart::Expr(e) => InterpPart::Expr(remap_expr(*e, src, dst)),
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
            base: remap_expr(*base, src, dst),
            field: remap_sym(*field, src, dst),
        },
        Expr::OptionalField { base, field } => Expr::OptionalField {
            base: remap_expr(*base, src, dst),
            field: remap_sym(*field, src, dst),
        },
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => Expr::NumericConversion {
            receiver: remap_expr(*receiver, src, dst),
            method: remap_sym(*method, src, dst),
            target: remap_sym(*target, src, dst),
        },
        Expr::BitIndex { base, bit } => Expr::BitIndex {
            base: remap_expr(*base, src, dst),
            bit: remap_expr(*bit, src, dst),
        },
        Expr::BitSlice { base, hi, lo } => Expr::BitSlice {
            base: remap_expr(*base, src, dst),
            hi: remap_expr(*hi, src, dst),
            lo: remap_expr(*lo, src, dst),
        },
        Expr::Grouped(inner) => Expr::Grouped(remap_expr(*inner, src, dst)),
        Expr::Unary { op, rhs } => Expr::Unary {
            op: *op,
            rhs: remap_expr(*rhs, src, dst),
        },
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op: *op,
            lhs: remap_expr(*lhs, src, dst),
            rhs: remap_expr(*rhs, src, dst),
        },
        Expr::Call { callee, args } => Expr::Call {
            callee: remap_expr(*callee, src, dst),
            args: args.iter().map(|&a| remap_expr(a, src, dst)).collect(),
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
                .map(|&(f, v)| (remap_sym(f, src, dst), remap_expr(v, src, dst)))
                .collect(),
            has_default_rest: *has_default_rest,
        },
        Expr::Switch { scrutinee, arms } => Expr::Switch {
            scrutinee: remap_expr(*scrutinee, src, dst),
            arms: arms
                .iter()
                .map(|a| SwitchExprArm {
                    pattern: remap_switch_pattern(&a.pattern, src, dst),
                    value: remap_expr(a.value, src, dst),
                    span: a.span,
                })
                .collect(),
        },
        Expr::Try(inner) => Expr::Try(remap_expr(*inner, src, dst)),
        Expr::OutVar(sym) => Expr::OutVar(remap_sym(*sym, src, dst)),
        Expr::Ref(inner) => Expr::Ref(remap_expr(*inner, src, dst)),
        Expr::Move(inner) => Expr::Move(remap_expr(*inner, src, dst)),
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => Expr::IsPattern {
            scrutinee: remap_expr(*scrutinee, src, dst),
            kind: *kind,
            binding: binding.map(|s| remap_sym(s, src, dst)),
        },
        Expr::Query { source, stages } => Expr::Query {
            source: remap_expr(*source, src, dst),
            stages: stages
                .iter()
                .map(|st| dekker_front::ast::QueryStage {
                    op: st.op.clone(),
                    rhs_region: st.rhs_region.map(|e| remap_expr(e, src, dst)),
                    lambda_param: remap_sym(st.lambda_param, src, dst),
                    second_param: st.second_param.map(|s| remap_sym(s, src, dst)),
                    lambda_body: remap_expr(st.lambda_body, src, dst),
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
                LambdaBody::Expr(e) => LambdaBody::Expr(remap_expr(*e, src, dst)),
                LambdaBody::Block(stmts) => {
                    LambdaBody::Block(stmts.iter().map(|&s| remap_stmt(s, src, dst)).collect())
                }
            },
        },
        Expr::OkVal(opt) => Expr::OkVal(opt.map(|e| remap_expr(e, src, dst))),
        Expr::ErrVal(e) => Expr::ErrVal(remap_expr(*e, src, dst)),
    };
    dst.alloc_expr(mapped, span)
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
}

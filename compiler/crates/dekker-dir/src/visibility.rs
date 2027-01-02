#![forbid(unsafe_code)]

//! Module visibility enforcement (`pub` vs module-private, `DK-E313`) and
//! qualified cross-module symbol resolution (`Mod.Fn`, `Mod.Region`,
//! `Mod.Struct`, `Mod.Enum`, `Mod.Const`, `Mod.Pipeline`, `Mod.Columns`,
//! `Mod.Interface`, `Mod.unit`) for Dekker packages and single-file modules.

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{
    format_expr_canonical, AstArena, Attr, AttrArg, ColumnDecl, ContractClause, EffectClause,
    EffectDecl, Expr, ExprId, FieldDecl, FnBody, FnDecl, GenericParam, ImplementDecl,
    InterfaceDecl, InterfaceMethodSig, InterpPart, LambdaBody, LambdaParam, LatticeColSpec,
    MigrateClause, MigrateDecl, Module, ParamDecl, PhaseDecl, PipelineDecl, ProtocolDecl,
    QueryStage, ReduceClause, RegionDecl, RegionMember, Stmt, StmtId, StructDecl, SwitchArm,
    SwitchExprArm, SwitchPattern, SymId, SyntaxStyle, TypeAliasDecl, TypeRef, UnitDecl,
    ValueVariantArm, ValueVariantDecl, VariantCaseDecl, VerifyBlockDecl, WherePred,
};
use dekker_front::diag::{is_bck_builtin_type_name, is_builtin_type_name, DiagnosticBag, Span};
use dekker_front::parser::{parse_standalone_expr, parse_standalone_type};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Unit,
    TypeAlias,
    Const,
    Enum,
    Struct,
    Columns,
    Interface,
    Protocol,
    Phase,
    Region,
    Fn,
    Pipeline,
    VariantTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LookupContext {
    Value,
    Type,
    TypeOrConst,
    Unit,
    Schema,
    Interface,
    Phase,
    FnOnly,
}

impl LookupContext {
    fn matches_kind(self, kind: ItemKind) -> bool {
        match self {
            Self::Unit => kind == ItemKind::Unit,
            Self::Schema => kind == ItemKind::Columns,
            Self::Interface => kind == ItemKind::Interface,
            Self::Phase => kind == ItemKind::Phase,
            Self::FnOnly => kind == ItemKind::Fn,
            Self::Type => matches!(
                kind,
                ItemKind::TypeAlias
                    | ItemKind::Enum
                    | ItemKind::Struct
                    | ItemKind::Region
                    | ItemKind::Interface
                    | ItemKind::Protocol
                    | ItemKind::Phase
                    | ItemKind::Columns
                    | ItemKind::VariantTag
            ),
            Self::TypeOrConst => kind != ItemKind::Unit,
            Self::Value => kind != ItemKind::Unit,
        }
    }

    fn missing_code(self) -> &'static str {
        match self {
            Self::Unit => "DK-E312",
            Self::Phase => "DK-E321",
            Self::Type | Self::TypeOrConst | Self::Schema | Self::Interface => "DK-E302",
            Self::Value | Self::FnOnly => "DK-E301",
        }
    }
}

#[derive(Debug, Clone)]
struct DeclEntry {
    mod_idx: usize,
    merged_name: String,
    is_pub: bool,
    kind: ItemKind,
    enum_variants: BTreeSet<String>,
}

#[derive(Debug, Clone)]
enum QualifierTarget {
    Unique(usize),
    Ambiguous(Vec<usize>),
}

struct PackageIndex {
    namespaces: Vec<String>,
    ns_to_idx: BTreeMap<String, usize>,
    short_to_mods: BTreeMap<String, Vec<usize>>,
    /// Non-unit top-level declarations per module (types, consts, fns, regions, schemas, etc.).
    module_decls: Vec<BTreeMap<String, DeclEntry>>,
    all_by_name: BTreeMap<String, Vec<usize>>,
    /// Separate namespace for physical `unit` declarations per module.
    module_units: Vec<BTreeMap<String, DeclEntry>>,
    all_units_by_name: BTreeMap<String, Vec<usize>>,
    /// Column names declared inside each `columns` schema per module (for preserving
    /// included column references inside region `derived` expressions).
    module_schema_cols: Vec<BTreeMap<String, BTreeSet<String>>>,
    /// Column names declared or included on each `region` per module (including `variant` cases),
    /// for preserving source column names in cross-module `migrate region` clauses.
    module_region_cols: Vec<BTreeMap<String, BTreeSet<String>>>,
    multi_module: bool,
}

impl PackageIndex {
    fn decls_for(&self, mod_idx: usize, ctx: LookupContext) -> &BTreeMap<String, DeclEntry> {
        if ctx == LookupContext::Unit {
            &self.module_units[mod_idx]
        } else {
            &self.module_decls[mod_idx]
        }
    }

    fn all_for(&self, ctx: LookupContext) -> &BTreeMap<String, Vec<usize>> {
        if ctx == LookupContext::Unit {
            &self.all_units_by_name
        } else {
            &self.all_by_name
        }
    }
}

struct ModuleScope {
    mod_idx: usize,
    imported_mods: Vec<usize>,
    qualifiers: BTreeMap<String, QualifierTarget>,
}

/// Enforces `pub` vs module-private visibility and resolves all qualified and
/// unqualified cross-module symbol references across an ordered slice of
/// package modules before merging them into a single `Module`.
pub fn resolve_package_visibility(
    ordered: &[(&Module, bool)],
    diags: &mut DiagnosticBag,
) -> Vec<Module> {
    if ordered.is_empty() {
        return Vec::new();
    }
    // Validate unmangled module-constant canonical `PascalCase` before mangling so
    // synthetic `DkMod<n>__` prefixes cannot mask or falsely trigger `DK-E012`.
    // Clean C-Brace (`.bck`) constants use `SCREAMING_SNAKE_CASE` (`DK-E159`) instead.
    for &(module, _) in ordered {
        if module.syntax_style == SyntaxStyle::Clean {
            continue;
        }
        for decl in &module.consts {
            if !crate::is_canonical_pascal_case(&decl.name) {
                diags.error(
                    "DK-E012",
                    "naming",
                    format!(
                        "module constant `{}` must use canonical `PascalCase`",
                        decl.name
                    ),
                    decl.span,
                );
            }
        }
    }
    let index = build_package_index(ordered);
    let mut out = Vec::with_capacity(ordered.len());
    for (mod_idx, &(module, _)) in ordered.iter().enumerate() {
        let scope = build_module_scope(mod_idx, module, &index);
        let mut rewriter = ModuleRewriter {
            index: &index,
            scope,
            diags,
            src: module,
            dst_arena: AstArena::new(),
            changed: false,
        };
        let rewritten = rewriter.rewrite_module();
        out.push(rewritten);
    }
    out
}

/// Resolves self-qualified references (e.g. `Math.Add(1, 2)` or `Demo.Math.Add(1, 2)`)
/// in a single standalone module. Returns `None` when already resolved (merged package)
/// or when no rewrites were required.
pub fn resolve_single_module_qualifiers(
    module: &Module,
    diags: &mut DiagnosticBag,
) -> Option<Module> {
    if module.visibility_resolved || module.namespace.is_empty() {
        return None;
    }
    let ordered = [(module, false)];
    let index = build_package_index(&ordered);
    let scope = build_module_scope(0, module, &index);
    let mut rewriter = ModuleRewriter {
        index: &index,
        scope,
        diags,
        src: module,
        dst_arena: AstArena::new(),
        changed: false,
    };
    let rewritten = rewriter.rewrite_module();
    if rewriter.changed {
        Some(rewritten)
    } else {
        None
    }
}

fn short_namespace_name(ns: &str) -> Option<&str> {
    let s = ns.rsplit('.').next()?;
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn allocate_unique_mangled(
    base_mod_idx: usize,
    orig_name: &str,
    reserved: &mut BTreeSet<String>,
    also_reserve_tag: bool,
) -> String {
    let mut candidate = format!("DkMod{base_mod_idx}__{orig_name}");
    let mut suffix = 1u32;
    while reserved.contains(&candidate)
        || (also_reserve_tag && reserved.contains(&format!("{candidate}Tag")))
    {
        candidate = format!("DkMod{base_mod_idx}_{suffix}__{orig_name}");
        suffix += 1;
    }
    reserved.insert(candidate.clone());
    if also_reserve_tag {
        reserved.insert(format!("{candidate}Tag"));
    }
    candidate
}

fn build_package_index(ordered: &[(&Module, bool)]) -> PackageIndex {
    let multi_module = ordered.len() > 1;
    let mut namespaces = Vec::with_capacity(ordered.len());
    let mut ns_to_idx = BTreeMap::new();
    let mut short_to_mods: BTreeMap<String, Vec<usize>> = BTreeMap::new();

    // Separate module-declaration counts and reserved-name sets for units vs non-units.
    let mut decl_module_counts: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut unit_module_counts: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut reserved_decl_names: BTreeSet<String> = BTreeSet::new();
    let mut reserved_unit_names: BTreeSet<String> = BTreeSet::new();

    for (mod_idx, &(m, _)) in ordered.iter().enumerate() {
        namespaces.push(m.namespace.clone());
        if !m.namespace.is_empty() {
            ns_to_idx.insert(m.namespace.clone(), mod_idx);
            if let Some(short) = short_namespace_name(&m.namespace) {
                short_to_mods
                    .entry(short.to_string())
                    .or_default()
                    .push(mod_idx);
            }
        }
        for u in &m.units {
            unit_module_counts
                .entry(u.name.clone())
                .or_default()
                .insert(mod_idx);
            reserved_unit_names.insert(u.name.clone());
        }
        let mut record_decl = |name: &str| {
            decl_module_counts
                .entry(name.to_string())
                .or_default()
                .insert(mod_idx);
            reserved_decl_names.insert(name.to_string());
        };
        for t in &m.type_aliases {
            record_decl(&t.name);
        }
        for c in &m.consts {
            record_decl(&c.name);
        }
        for e in &m.enums {
            record_decl(&e.name);
        }
        for v in &m.variants {
            record_decl(&v.name);
        }
        for s in &m.structs {
            record_decl(&s.name);
        }
        for c in &m.columns {
            record_decl(&c.name);
        }
        for eff in &m.effects {
            record_decl(&eff.name);
        }
        for i in &m.interfaces {
            record_decl(&i.name);
        }
        for p in &m.protocols {
            record_decl(&p.name);
        }
        for ph in &m.phases {
            record_decl(&ph.name);
        }
        for r in &m.regions {
            record_decl(&r.name);
            if r.is_variant {
                record_decl(&format!("{}Tag", r.name));
            }
        }
        for f in &m.functions {
            record_decl(&f.name);
        }
        for f in &m.lattices {
            record_decl(&f.name);
        }
        for p in &m.pipelines {
            record_decl(&p.name);
        }
    }

    let mut module_decls = Vec::with_capacity(ordered.len());
    let mut all_by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut module_units = Vec::with_capacity(ordered.len());
    let mut all_units_by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut module_schema_cols = Vec::with_capacity(ordered.len());

    for (mod_idx, &(m, _)) in ordered.iter().enumerate() {
        let mut units: BTreeMap<String, DeclEntry> = BTreeMap::new();
        for u in &m.units {
            let merged_name = if !multi_module {
                u.name.clone()
            } else {
                let count = unit_module_counts.get(&u.name).map_or(0, |mods| mods.len());
                if u.is_pub && count <= 1 {
                    u.name.clone()
                } else {
                    allocate_unique_mangled(mod_idx, &u.name, &mut reserved_unit_names, false)
                }
            };
            units.entry(u.name.clone()).or_insert(DeclEntry {
                mod_idx,
                merged_name,
                is_pub: u.is_pub,
                kind: ItemKind::Unit,
                enum_variants: BTreeSet::new(),
            });
            let list = all_units_by_name.entry(u.name.clone()).or_default();
            if !list.contains(&mod_idx) {
                list.push(mod_idx);
            }
        }
        module_units.push(units);

        let mut decls: BTreeMap<String, DeclEntry> = BTreeMap::new();
        let mut pick_decl_name =
            |name: &str, is_pub: bool, kind: ItemKind, also_tag: bool| -> String {
                if !multi_module {
                    return name.to_string();
                }
                if (name == "Main" || (m.syntax_style == SyntaxStyle::Clean && name == "main"))
                    && kind == ItemKind::Fn
                {
                    return name.to_string();
                }
                let count = decl_module_counts.get(name).map_or(0, |mods| mods.len());
                let tag_collision = also_tag
                    && decl_module_counts
                        .get(&format!("{name}Tag"))
                        .is_some_and(|mods| mods.len() > 1);
                if is_pub && count <= 1 && !tag_collision {
                    name.to_string()
                } else {
                    allocate_unique_mangled(mod_idx, name, &mut reserved_decl_names, also_tag)
                }
            };

        let mut insert_decl = |name: &str,
                               is_pub: bool,
                               kind: ItemKind,
                               variants: BTreeSet<String>,
                               merged_name: String| {
            decls.entry(name.to_string()).or_insert(DeclEntry {
                mod_idx,
                merged_name,
                is_pub,
                kind,
                enum_variants: variants,
            });
            let list = all_by_name.entry(name.to_string()).or_default();
            if !list.contains(&mod_idx) {
                list.push(mod_idx);
            }
        };

        for t in &m.type_aliases {
            let merged = pick_decl_name(&t.name, t.is_pub, ItemKind::TypeAlias, false);
            insert_decl(
                &t.name,
                t.is_pub,
                ItemKind::TypeAlias,
                BTreeSet::new(),
                merged,
            );
        }
        for c in &m.consts {
            let merged = pick_decl_name(&c.name, c.is_pub, ItemKind::Const, false);
            insert_decl(&c.name, c.is_pub, ItemKind::Const, BTreeSet::new(), merged);
        }
        for e in &m.enums {
            let vars = e.variants.iter().map(|v| v.name.clone()).collect();
            let merged = pick_decl_name(&e.name, e.is_pub, ItemKind::Enum, false);
            insert_decl(&e.name, e.is_pub, ItemKind::Enum, vars, merged);
        }
        for v in &m.variants {
            let arms = v.arms.iter().map(|a| a.name.clone()).collect();
            let merged = pick_decl_name(&v.name, v.is_pub, ItemKind::Enum, false);
            insert_decl(&v.name, v.is_pub, ItemKind::Enum, arms, merged);
        }
        for s in &m.structs {
            let merged = pick_decl_name(&s.name, s.is_pub, ItemKind::Struct, false);
            insert_decl(&s.name, s.is_pub, ItemKind::Struct, BTreeSet::new(), merged);
        }
        for c in &m.columns {
            let merged = pick_decl_name(&c.name, c.is_pub, ItemKind::Columns, false);
            insert_decl(
                &c.name,
                c.is_pub,
                ItemKind::Columns,
                BTreeSet::new(),
                merged,
            );
        }
        for eff in &m.effects {
            let merged = pick_decl_name(&eff.name, eff.is_pub, ItemKind::Interface, false);
            insert_decl(
                &eff.name,
                eff.is_pub,
                ItemKind::Interface,
                BTreeSet::new(),
                merged,
            );
        }
        for i in &m.interfaces {
            let merged = pick_decl_name(&i.name, i.is_pub, ItemKind::Interface, false);
            insert_decl(
                &i.name,
                i.is_pub,
                ItemKind::Interface,
                BTreeSet::new(),
                merged,
            );
        }
        for p in &m.protocols {
            let merged = pick_decl_name(&p.name, p.is_pub, ItemKind::Protocol, false);
            insert_decl(
                &p.name,
                p.is_pub,
                ItemKind::Protocol,
                BTreeSet::new(),
                merged,
            );
        }
        for ph in &m.phases {
            let merged = pick_decl_name(&ph.name, ph.is_pub, ItemKind::Phase, false);
            insert_decl(
                &ph.name,
                ph.is_pub,
                ItemKind::Phase,
                BTreeSet::new(),
                merged,
            );
        }
        for r in &m.regions {
            let r_merged = pick_decl_name(&r.name, r.is_pub, ItemKind::Region, r.is_variant);
            insert_decl(
                &r.name,
                r.is_pub,
                ItemKind::Region,
                BTreeSet::new(),
                r_merged.clone(),
            );
            if r.is_variant {
                let tag_name = format!("{}Tag", r.name);
                let tag_merged = format!("{r_merged}Tag");
                let vars = r.cases.iter().map(|c| c.name.clone()).collect();
                insert_decl(&tag_name, r.is_pub, ItemKind::VariantTag, vars, tag_merged);
            }
        }
        for f in &m.functions {
            let merged = pick_decl_name(&f.name, f.is_pub, ItemKind::Fn, false);
            insert_decl(&f.name, f.is_pub, ItemKind::Fn, BTreeSet::new(), merged);
        }
        for f in &m.lattices {
            let merged = pick_decl_name(&f.name, f.is_pub, ItemKind::Fn, false);
            insert_decl(&f.name, f.is_pub, ItemKind::Fn, BTreeSet::new(), merged);
        }
        for p in &m.pipelines {
            let merged = pick_decl_name(&p.name, p.is_pub, ItemKind::Pipeline, false);
            insert_decl(
                &p.name,
                p.is_pub,
                ItemKind::Pipeline,
                BTreeSet::new(),
                merged,
            );
        }
        let mut schema_cols: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for c in &m.columns {
            schema_cols.insert(
                c.name.clone(),
                c.columns.iter().map(|col| col.name.clone()).collect(),
            );
        }
        module_schema_cols.push(schema_cols);
        module_decls.push(decls);
    }

    // Index flattened column names for every region across all modules (including `include` and `cases`).
    let mut module_region_cols: Vec<BTreeMap<String, BTreeSet<String>>> =
        Vec::with_capacity(ordered.len());
    for (mod_idx, &(m, _)) in ordered.iter().enumerate() {
        let mut reg_cols_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut imported_mods: Vec<usize> = Vec::new();
        let mut qualifiers: BTreeMap<String, QualifierTarget> = BTreeMap::new();
        if !m.namespace.is_empty() {
            add_qualifier(&mut qualifiers, m.namespace.clone(), mod_idx);
            if let Some(short) = short_namespace_name(&m.namespace) {
                add_qualifier(&mut qualifiers, short.to_string(), mod_idx);
            }
        }
        for (path, alias, _) in &m.usings {
            if let Some(&target_idx) = ns_to_idx.get(path) {
                if target_idx != mod_idx && !imported_mods.contains(&target_idx) {
                    imported_mods.push(target_idx);
                }
                add_qualifier(&mut qualifiers, path.clone(), target_idx);
                if let Some(alias_name) = alias {
                    add_qualifier(&mut qualifiers, alias_name.clone(), target_idx);
                } else if let Some(short) = short_namespace_name(path) {
                    add_qualifier(&mut qualifiers, short.to_string(), target_idx);
                }
            }
        }
        let collect_schema = |schema: &str, out: &mut BTreeSet<String>| {
            if let Some(dot_idx) = schema.rfind('.') {
                let qual = &schema[..dot_idx];
                let sym = &schema[dot_idx + 1..];
                if let Some(QualifierTarget::Unique(target_idx)) = qualifiers.get(qual) {
                    if let Some(cols) = module_schema_cols[*target_idx].get(sym) {
                        out.extend(cols.iter().cloned());
                    }
                }
                return;
            }
            if let Some(cols) = module_schema_cols[mod_idx].get(schema) {
                out.extend(cols.iter().cloned());
                return;
            }
            for &imp_idx in &imported_mods {
                if module_decls[imp_idx]
                    .get(schema)
                    .is_some_and(|e| e.kind == ItemKind::Columns && e.is_pub)
                {
                    if let Some(cols) = module_schema_cols[imp_idx].get(schema) {
                        out.extend(cols.iter().cloned());
                    }
                }
            }
        };
        for r in &m.regions {
            let mut cols = BTreeSet::new();
            if r.is_variant {
                cols.insert("Tag".to_string());
            }
            for member in &r.members {
                match member {
                    RegionMember::Column(c) => {
                        cols.insert(c.name.clone());
                    }
                    RegionMember::Include { schema, .. } => {
                        collect_schema(schema, &mut cols);
                    }
                }
            }
            for case_decl in &r.cases {
                for member in &case_decl.members {
                    match member {
                        RegionMember::Column(c) => {
                            cols.insert(c.name.clone());
                        }
                        RegionMember::Include { schema, .. } => {
                            collect_schema(schema, &mut cols);
                        }
                    }
                }
            }
            reg_cols_map.insert(r.name.clone(), cols);
        }
        module_region_cols.push(reg_cols_map);
    }

    PackageIndex {
        namespaces,
        ns_to_idx,
        short_to_mods,
        module_decls,
        all_by_name,
        module_units,
        all_units_by_name,
        module_schema_cols,
        module_region_cols,
        multi_module,
    }
}

fn add_qualifier(map: &mut BTreeMap<String, QualifierTarget>, key: String, target: usize) {
    match map.get_mut(&key) {
        None => {
            map.insert(key, QualifierTarget::Unique(target));
        }
        Some(QualifierTarget::Unique(prev)) => {
            if *prev != target {
                let first = *prev;
                map.insert(key, QualifierTarget::Ambiguous(vec![first, target]));
            }
        }
        Some(QualifierTarget::Ambiguous(list)) => {
            if !list.contains(&target) {
                list.push(target);
            }
        }
    }
}

fn build_module_scope(mod_idx: usize, module: &Module, index: &PackageIndex) -> ModuleScope {
    let mut imported_mods = Vec::new();
    let mut qualifiers = BTreeMap::new();

    if !module.namespace.is_empty() {
        add_qualifier(&mut qualifiers, module.namespace.clone(), mod_idx);
        if let Some(short) = short_namespace_name(&module.namespace) {
            add_qualifier(&mut qualifiers, short.to_string(), mod_idx);
        }
    }

    for (path, alias, _) in &module.usings {
        if let Some(&target_idx) = index.ns_to_idx.get(path) {
            if target_idx != mod_idx && !imported_mods.contains(&target_idx) {
                imported_mods.push(target_idx);
            }
            add_qualifier(&mut qualifiers, path.clone(), target_idx);
            if let Some(alias_name) = alias {
                add_qualifier(&mut qualifiers, alias_name.clone(), target_idx);
            } else if let Some(short) = short_namespace_name(path) {
                add_qualifier(&mut qualifiers, short.to_string(), target_idx);
            }
        }
    }

    ModuleScope {
        mod_idx,
        imported_mods,
        qualifiers,
    }
}

fn is_builtin_value_name(name: &str) -> bool {
    matches!(
        name,
        "Print"
            | "PrintLn"
            | "PrintStr"
            | "PrintU64"
            | "PrintI64"
            | "PrintF32"
            | "Assert"
            | "StrLen"
            | "CliArgCount"
            | "StrByteAt"
            | "StrEq"
            | "FsReadFile"
            | "FsWriteFile"
            | "FsWriteArena"
            | "CliArgAt"
            | "Text"
            | "Arena"
            | "SliceRange"
            | "ChunkPool"
            | "ChunkRange"
            | "SliceBuilder"
            | "Channel"
            | "einsum"
            | "Grad"
            | "GradBackward"
            | "Merge"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "bool"
            | "str"
            | "true"
            | "false"
            | "none"
            | "ok"
            | "err"
            | "result"
            | "old"
    )
}

fn is_builtin_type_or_container(name: &str) -> bool {
    is_builtin_type_name(name)
        || matches!(
            name,
            "fn" | "Span"
                | "ReadOnlySpan"
                | "OwnedRegion"
                | "FixedArray"
                | "ProvenId"
                | "Channel"
                | "Self"
        )
}

struct ModuleRewriter<'a> {
    index: &'a PackageIndex,
    scope: ModuleScope,
    diags: &'a mut DiagnosticBag,
    src: &'a Module,
    dst_arena: AstArena,
    changed: bool,
}

impl<'a> ModuleRewriter<'a> {
    fn cur_ns(&self) -> &str {
        &self.index.namespaces[self.scope.mod_idx]
    }

    fn is_builtin_type(&self, name: &str) -> bool {
        is_builtin_type_or_container(name)
            || (self.src.syntax_style == SyntaxStyle::Clean && is_bck_builtin_type_name(name))
    }

    fn own_merged_unit_name(&self, orig: &str) -> String {
        self.index.module_units[self.scope.mod_idx]
            .get(orig)
            .map_or_else(|| orig.to_string(), |e| e.merged_name.clone())
    }

    fn own_merged_decl_name(&self, orig: &str) -> String {
        self.index.module_decls[self.scope.mod_idx]
            .get(orig)
            .map_or_else(|| orig.to_string(), |e| e.merged_name.clone())
    }

    fn rewrite_module(&mut self) -> Module {
        let mut out = Module {
            syntax_style: self.src.syntax_style,
            profile: self.src.profile,
            policy: self.src.policy.clone(),
            policy_span: self.src.policy_span,
            namespace: self.src.namespace.clone(),
            namespace_span: self.src.namespace_span,
            exports: self.src.exports.clone(),
            usings: self.src.usings.clone(),
            states: self.src.states.clone(),
            ..Module::default()
        };

        let empty_tparams = BTreeSet::new();
        let empty_locals = BTreeSet::new();

        for u in &self.src.units {
            let name = self.own_merged_unit_name(&u.name);
            let expr = u.expr.as_deref().map(|e| self.rewrite_unit_expr(e, u.span));
            if name != u.name || expr != u.expr {
                self.changed = true;
            }
            out.units.push(UnitDecl {
                is_pub: u.is_pub,
                name,
                expr,
                span: u.span,
            });
        }

        for ta in &self.src.type_aliases {
            let name = self.own_merged_decl_name(&ta.name);
            if name != ta.name {
                self.changed = true;
            }
            let base_ty = self.rewrite_type_ref(&ta.base_ty, &empty_tparams);
            out.type_aliases.push(TypeAliasDecl {
                attrs: ta.attrs.clone(),
                is_pub: ta.is_pub,
                name,
                base_ty,
                span: ta.span,
            });
        }

        for c in &self.src.consts {
            let name = self.own_merged_decl_name(&c.name);
            if name != c.name {
                self.changed = true;
            }
            let ty = self.rewrite_type_ref(&c.ty, &empty_tparams);
            let mut locals = empty_locals.clone();
            let init = self.rewrite_expr(c.init, &mut locals, &empty_tparams);
            out.consts.push(dekker_front::ast::ConstDecl {
                is_pub: c.is_pub,
                ty,
                name,
                init,
                span: c.span,
            });
        }

        for e in &self.src.enums {
            let mut cloned = e.clone();
            let merged = self.own_merged_decl_name(&e.name);
            if merged != e.name {
                self.changed = true;
            }
            cloned.name = merged;
            out.enums.push(cloned);
        }

        for v in &self.src.variants {
            let name = self.own_merged_decl_name(&v.name);
            if name != v.name {
                self.changed = true;
            }
            let mut v_tparams = BTreeSet::new();
            for raw_tp in &v.type_params {
                let head = raw_tp.split(':').next().unwrap_or(raw_tp).trim();
                if !head.is_empty() {
                    v_tparams.insert(head.to_string());
                    v_tparams.insert(head.trim_start_matches('@').to_string());
                }
            }
            let arms = v
                .arms
                .iter()
                .map(|arm| ValueVariantArm {
                    name: arm.name.clone(),
                    fields: arm
                        .fields
                        .iter()
                        .map(|(fname, fty)| (fname.clone(), self.rewrite_type_ref(fty, &v_tparams)))
                        .collect(),
                    span: arm.span,
                })
                .collect();
            out.variants.push(ValueVariantDecl {
                attrs: v.attrs.clone(),
                is_pub: v.is_pub,
                name,
                type_params: v.type_params.clone(),
                arms,
                span: v.span,
            });
        }

        for s in &self.src.structs {
            let tparams = collect_generic_param_names(&s.generic_params);
            let name = self.own_merged_decl_name(&s.name);
            if name != s.name {
                self.changed = true;
            }
            let generic_params = self.rewrite_generic_params(&s.generic_params, &tparams);
            let mut field_locals: BTreeSet<String> =
                s.fields.iter().map(|f| f.name.clone()).collect();
            for gp in &s.generic_params {
                if let GenericParam::Const { name, .. } = gp {
                    field_locals.insert(name.clone());
                }
            }
            let fields = s
                .fields
                .iter()
                .map(|f| FieldDecl {
                    attrs: f.attrs.clone(),
                    ty: self.rewrite_type_ref_with_locals(&f.ty, &tparams, &field_locals),
                    name: f.name.clone(),
                    span: f.span,
                })
                .collect();
            out.structs.push(StructDecl {
                attrs: s.attrs.clone(),
                is_pub: s.is_pub,
                is_wire: s.is_wire,
                name,
                generic_params,
                fields,
                span: s.span,
            });
        }

        for schema in &self.src.columns {
            let name = self.own_merged_decl_name(&schema.name);
            if name != schema.name {
                self.changed = true;
            }
            let col_locals: BTreeSet<String> =
                schema.columns.iter().map(|c| c.name.clone()).collect();
            let columns = schema
                .columns
                .iter()
                .map(|c| {
                    let derived_expr = c.derived_expr.map(|e| {
                        let mut expr_locals = col_locals.clone();
                        self.rewrite_expr(e, &mut expr_locals, &empty_tparams)
                    });
                    ColumnDecl {
                        attrs: self.rewrite_column_attrs(&c.attrs, &empty_tparams),
                        lattice_spec: self.rewrite_lattice_spec(&c.lattice_spec),
                        is_ghost: c.is_ghost,
                        ty: self.rewrite_type_ref_with_locals(&c.ty, &empty_tparams, &col_locals),
                        name: c.name.clone(),
                        derived_expr,
                        span: c.span,
                    }
                })
                .collect();
            out.columns.push(dekker_front::ast::ColumnsDecl {
                attrs: schema.attrs.clone(),
                is_pub: schema.is_pub,
                name,
                columns,
                span: schema.span,
            });
        }

        for eff in &self.src.effects {
            let name = self.own_merged_decl_name(&eff.name);
            if name != eff.name {
                self.changed = true;
            }
            let mut eff_tparams = BTreeSet::new();
            for raw_tp in &eff.type_params {
                let head = raw_tp.split(':').next().unwrap_or(raw_tp).trim();
                if !head.is_empty() {
                    eff_tparams.insert(head.to_string());
                    eff_tparams.insert(head.trim_start_matches('@').to_string());
                }
            }
            let methods = eff
                .methods
                .iter()
                .map(|m| {
                    let mut locals: BTreeSet<String> =
                        m.params.iter().map(|p| p.name.clone()).collect();
                    locals.insert("self".to_string());
                    let params: Vec<ParamDecl> = m
                        .params
                        .iter()
                        .map(|p| ParamDecl {
                            mode: p.mode,
                            ty: self.rewrite_type_ref_with_locals(&p.ty, &eff_tparams, &locals),
                            name: p.name.clone(),
                            span: p.span,
                        })
                        .collect();
                    let effects = self.rewrite_effects(&m.effects, &locals);
                    let contracts = self.rewrite_contracts(&m.contracts, &locals, &eff_tparams);
                    InterfaceMethodSig {
                        attrs: self.rewrite_transition_attrs(&m.attrs),
                        ret_ty: self.rewrite_type_ref_with_locals(&m.ret_ty, &eff_tparams, &locals),
                        name: m.name.clone(),
                        params,
                        effects,
                        contracts,
                        span: m.span,
                    }
                })
                .collect();
            out.effects.push(EffectDecl {
                attrs: eff.attrs.clone(),
                is_pub: eff.is_pub,
                name,
                type_params: eff.type_params.clone(),
                methods,
                span: eff.span,
            });
        }

        for iface in &self.src.interfaces {
            let name = self.own_merged_decl_name(&iface.name);
            if name != iface.name {
                self.changed = true;
            }
            let methods = iface
                .methods
                .iter()
                .map(|m| {
                    let mut locals: BTreeSet<String> =
                        m.params.iter().map(|p| p.name.clone()).collect();
                    locals.insert("self".to_string());
                    let params: Vec<ParamDecl> = m
                        .params
                        .iter()
                        .map(|p| ParamDecl {
                            mode: p.mode,
                            ty: self.rewrite_type_ref_with_locals(&p.ty, &empty_tparams, &locals),
                            name: p.name.clone(),
                            span: p.span,
                        })
                        .collect();
                    let effects = self.rewrite_effects(&m.effects, &locals);
                    let contracts = self.rewrite_contracts(&m.contracts, &locals, &empty_tparams);
                    InterfaceMethodSig {
                        attrs: self.rewrite_transition_attrs(&m.attrs),
                        ret_ty: self.rewrite_type_ref_with_locals(
                            &m.ret_ty,
                            &empty_tparams,
                            &locals,
                        ),
                        name: m.name.clone(),
                        params,
                        effects,
                        contracts,
                        span: m.span,
                    }
                })
                .collect();
            out.interfaces.push(InterfaceDecl {
                attrs: iface.attrs.clone(),
                is_pub: iface.is_pub,
                name,
                methods,
                span: iface.span,
            });
        }

        for proto in &self.src.protocols {
            let name = self.own_merged_decl_name(&proto.name);
            if name != proto.name {
                self.changed = true;
            }
            out.protocols.push(ProtocolDecl {
                attrs: proto.attrs.clone(),
                is_pub: proto.is_pub,
                name,
                states: proto.states.clone(),
                span: proto.span,
            });
        }

        for ph in &self.src.phases {
            let name = self.own_merged_decl_name(&ph.name);
            if name != ph.name {
                self.changed = true;
            }
            out.phases.push(PhaseDecl {
                attrs: ph.attrs.clone(),
                is_pub: ph.is_pub,
                name,
                stages: ph.stages.clone(),
                span: ph.span,
            });
        }

        for r in &self.src.regions {
            let tparams = collect_generic_param_names(&r.generic_params);
            let name = self.own_merged_decl_name(&r.name);
            if name != r.name {
                self.changed = true;
            }
            let generic_params = self.rewrite_generic_params(&r.generic_params, &tparams);
            let capacity_const = r.capacity_const.as_ref().map(|cc| {
                if tparams.contains(cc) {
                    cc.clone()
                } else {
                    self.resolve_dotted_or_simple(cc, LookupContext::Value, r.span)
                }
            });
            let mut reg_locals = BTreeSet::new();
            for gp in &r.generic_params {
                if let GenericParam::Const { name, .. } = gp {
                    reg_locals.insert(name.clone());
                }
            }
            for m in &r.members {
                match m {
                    RegionMember::Column(col) => {
                        reg_locals.insert(col.name.clone());
                    }
                    RegionMember::Include { schema, .. } => {
                        self.collect_included_schema_cols(schema, &mut reg_locals);
                    }
                }
            }
            let members = self.rewrite_region_members(&r.members, &tparams, &reg_locals);
            let cases = r
                .cases
                .iter()
                .map(|c| {
                    let mut case_locals = reg_locals.clone();
                    for m in &c.members {
                        match m {
                            RegionMember::Column(col) => {
                                case_locals.insert(col.name.clone());
                            }
                            RegionMember::Include { schema, .. } => {
                                self.collect_included_schema_cols(schema, &mut case_locals);
                            }
                        }
                    }
                    VariantCaseDecl {
                        name: c.name.clone(),
                        members: self.rewrite_region_members(&c.members, &tparams, &case_locals),
                        span: c.span,
                    }
                })
                .collect();
            let phase = r.phase.as_ref().map(|(ph_name, stage)| {
                let resolved_ph =
                    self.resolve_dotted_or_simple(ph_name, LookupContext::Phase, r.span);
                if resolved_ph != *ph_name {
                    self.changed = true;
                }
                (resolved_ph, stage.clone())
            });
            out.regions.push(RegionDecl {
                attrs: r.attrs.clone(),
                is_pub: r.is_pub,
                is_variant: r.is_variant,
                name,
                generic_params,
                capacity: r.capacity,
                capacity_const,
                phase,
                members,
                cases,
                span: r.span,
            });
        }

        for imp in &self.src.implements {
            let interface_name = self.resolve_dotted_or_simple(
                &imp.interface_name,
                LookupContext::Interface,
                imp.span,
            );
            let target_ty = if self.is_builtin_type(&imp.target_ty) {
                imp.target_ty.clone()
            } else {
                self.resolve_dotted_or_simple(&imp.target_ty, LookupContext::Type, imp.span)
            };
            let methods = imp
                .methods
                .iter()
                .map(|m| self.rewrite_fn(m, true))
                .collect();
            out.implements.push(ImplementDecl {
                attrs: imp.attrs.clone(),
                interface_name,
                target_ty,
                methods,
                span: imp.span,
            });
        }

        for f in &self.src.functions {
            let rewritten = self.rewrite_fn(f, false);
            out.functions.push(rewritten);
        }

        for f in &self.src.lattices {
            let rewritten = self.rewrite_fn(f, false);
            out.lattices.push(rewritten);
        }

        for p in &self.src.pipelines {
            let name = self.own_merged_decl_name(&p.name);
            if name != p.name {
                self.changed = true;
            }
            let mut locals: BTreeSet<String> = p.params.iter().map(|pa| pa.name.clone()).collect();
            let params: Vec<ParamDecl> = p
                .params
                .iter()
                .map(|param| ParamDecl {
                    mode: param.mode,
                    ty: self.rewrite_type_ref_with_locals(&param.ty, &empty_tparams, &locals),
                    name: param.name.clone(),
                    span: param.span,
                })
                .collect();
            let steps = self.rewrite_stmt_block(&p.steps, &mut locals, &empty_tparams);
            out.pipelines.push(PipelineDecl {
                attrs: p.attrs.clone(),
                is_pub: p.is_pub,
                name,
                params,
                steps,
                span: p.span,
            });
        }

        for mig in &self.src.migrations {
            let from_region =
                self.resolve_dotted_or_simple(&mig.from_region, LookupContext::Type, mig.span);
            let to_region =
                self.resolve_dotted_or_simple(&mig.to_region, LookupContext::Type, mig.span);
            if from_region != mig.from_region || to_region != mig.to_region {
                self.changed = true;
            }
            let mut mig_locals = BTreeSet::new();
            self.collect_region_cols(&mig.from_region, &mut mig_locals);
            let clauses = mig
                .clauses
                .iter()
                .map(|cl| match cl {
                    MigrateClause::Keep { col, span } => MigrateClause::Keep {
                        col: col.clone(),
                        span: *span,
                    },
                    MigrateClause::Rename { from, to, span } => MigrateClause::Rename {
                        from: from.clone(),
                        to: to.clone(),
                        span: *span,
                    },
                    MigrateClause::Drop { col, span } => MigrateClause::Drop {
                        col: col.clone(),
                        span: *span,
                    },
                    MigrateClause::Add { col, expr, span } => {
                        let mut locals = mig_locals.clone();
                        let new_expr = self.rewrite_expr(*expr, &mut locals, &empty_tparams);
                        MigrateClause::Add {
                            col: col.clone(),
                            expr: new_expr,
                            span: *span,
                        }
                    }
                    MigrateClause::Transform {
                        from,
                        to,
                        expr,
                        span,
                    } => {
                        let mut locals = mig_locals.clone();
                        locals.insert(from.clone());
                        let new_expr = self.rewrite_expr(*expr, &mut locals, &empty_tparams);
                        MigrateClause::Transform {
                            from: from.clone(),
                            to: to.clone(),
                            expr: new_expr,
                            span: *span,
                        }
                    }
                })
                .collect();
            let mut mig_contract_locals = mig_locals.clone();
            self.collect_region_cols(&mig.to_region, &mut mig_contract_locals);
            let contracts =
                self.rewrite_contracts(&mig.contracts, &mig_contract_locals, &empty_tparams);
            out.migrations.push(MigrateDecl {
                attrs: mig.attrs.clone(),
                is_pub: mig.is_pub,
                from_region,
                to_region,
                clauses,
                contracts,
                span: mig.span,
            });
        }

        for cl in &self.src.claims {
            let mut cloned = cl.clone();
            for v in &mut cloned.verifies {
                if v.kind == "static_proof" {
                    let trimmed = v.args.trim();
                    if !trimmed.is_empty()
                        && trimmed
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                    {
                        let resolved =
                            self.resolve_dotted_or_simple(trimmed, LookupContext::FnOnly, v.span);
                        if resolved != trimmed {
                            self.changed = true;
                            v.args = resolved;
                        }
                    }
                } else if v.kind == "equivalence" {
                    let parts: Vec<&str> = v.args.split(',').map(str::trim).collect();
                    if parts.len() == 2
                        && parts.iter().all(|p| {
                            !p.is_empty()
                                && p.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                        })
                    {
                        let r0 =
                            self.resolve_dotted_or_simple(parts[0], LookupContext::FnOnly, v.span);
                        let r1 =
                            self.resolve_dotted_or_simple(parts[1], LookupContext::FnOnly, v.span);
                        let joined = format!("{r0}, {r1}");
                        if joined != v.args.trim() {
                            self.changed = true;
                            v.args = joined;
                        }
                    }
                }
            }
            out.claims.push(cloned);
        }

        for ver in &self.src.verifies {
            let mut ver_locals = empty_locals.clone();
            let body = self.rewrite_stmt_block(&ver.body, &mut ver_locals, &empty_tparams);
            out.verifies.push(VerifyBlockDecl {
                name: ver.name.clone(),
                body,
                span: ver.span,
            });
        }

        if !self.src.top_stmts.is_empty() {
            let mut top_locals = empty_locals.clone();
            out.top_stmts =
                self.rewrite_stmt_block(&self.src.top_stmts, &mut top_locals, &empty_tparams);
        }

        out.arena = std::mem::take(&mut self.dst_arena);
        out
    }

    fn rewrite_generic_params(
        &mut self,
        params: &[GenericParam],
        tparams: &BTreeSet<String>,
    ) -> Vec<GenericParam> {
        params
            .iter()
            .map(|gp| match gp {
                GenericParam::Type { name, span } => GenericParam::Type {
                    name: name.clone(),
                    span: *span,
                },
                GenericParam::Const { name, ty, span } => GenericParam::Const {
                    name: name.clone(),
                    ty: ty.as_ref().map(|t| self.rewrite_type_ref(t, tparams)),
                    span: *span,
                },
            })
            .collect()
    }

    fn collect_included_schema_cols(&self, schema: &str, out: &mut BTreeSet<String>) {
        if let Some(dot_idx) = schema.rfind('.') {
            let qual = &schema[..dot_idx];
            let sym = &schema[dot_idx + 1..];
            if let Some(QualifierTarget::Unique(target_idx)) = self.scope.qualifiers.get(qual) {
                if let Some(cols) = self.index.module_schema_cols[*target_idx].get(sym) {
                    out.extend(cols.iter().cloned());
                }
            }
            return;
        }
        if let Some(cols) = self.index.module_schema_cols[self.scope.mod_idx].get(schema) {
            out.extend(cols.iter().cloned());
            return;
        }
        for &imp_idx in &self.scope.imported_mods {
            if self.index.module_decls[imp_idx]
                .get(schema)
                .is_some_and(|e| e.kind == ItemKind::Columns && e.is_pub)
            {
                if let Some(cols) = self.index.module_schema_cols[imp_idx].get(schema) {
                    out.extend(cols.iter().cloned());
                }
            }
        }
    }

    fn collect_region_cols(&self, region_ref: &str, out: &mut BTreeSet<String>) {
        if let Some(dot_idx) = region_ref.rfind('.') {
            let qual = &region_ref[..dot_idx];
            let sym = &region_ref[dot_idx + 1..];
            if let Some(QualifierTarget::Unique(target_idx)) = self.scope.qualifiers.get(qual) {
                if let Some(cols) = self.index.module_region_cols[*target_idx].get(sym) {
                    out.extend(cols.iter().cloned());
                }
            }
            return;
        }
        if let Some(cols) = self.index.module_region_cols[self.scope.mod_idx].get(region_ref) {
            out.extend(cols.iter().cloned());
            return;
        }
        for &imp_idx in &self.scope.imported_mods {
            if self.index.module_decls[imp_idx]
                .get(region_ref)
                .is_some_and(|e| e.kind == ItemKind::Region && e.is_pub)
            {
                if let Some(cols) = self.index.module_region_cols[imp_idx].get(region_ref) {
                    out.extend(cols.iter().cloned());
                }
            }
        }
    }

    fn rewrite_column_attrs(&mut self, attrs: &[Attr], tparams: &BTreeSet<String>) -> Vec<Attr> {
        attrs
            .iter()
            .map(|a| {
                if a.name != "CascadeFrom" {
                    return a.clone();
                }
                let args = a
                    .args
                    .iter()
                    .map(|arg| {
                        let raw = arg.value.trim();
                        let rewritten = self.rewrite_type_str(raw, tparams, a.span);
                        if rewritten != arg.value {
                            self.changed = true;
                        }
                        AttrArg {
                            key: arg.key.clone(),
                            value: rewritten,
                        }
                    })
                    .collect();
                Attr {
                    name: a.name.clone(),
                    args,
                    span: a.span,
                }
            })
            .collect()
    }

    fn rewrite_region_members(
        &mut self,
        members: &[RegionMember],
        tparams: &BTreeSet<String>,
        locals: &BTreeSet<String>,
    ) -> Vec<RegionMember> {
        members
            .iter()
            .map(|m| match m {
                RegionMember::Include { schema, span } => {
                    let resolved =
                        self.resolve_dotted_or_simple(schema, LookupContext::Schema, *span);
                    if resolved != *schema {
                        self.changed = true;
                    }
                    RegionMember::Include {
                        schema: resolved,
                        span: *span,
                    }
                }
                RegionMember::Column(c) => {
                    let derived_expr = c.derived_expr.map(|e| {
                        let mut expr_locals = locals.clone();
                        self.rewrite_expr(e, &mut expr_locals, tparams)
                    });
                    RegionMember::Column(ColumnDecl {
                        attrs: self.rewrite_column_attrs(&c.attrs, tparams),
                        lattice_spec: self.rewrite_lattice_spec(&c.lattice_spec),
                        is_ghost: c.is_ghost,
                        ty: self.rewrite_type_ref_with_locals(&c.ty, tparams, locals),
                        name: c.name.clone(),
                        derived_expr,
                        span: c.span,
                    })
                }
            })
            .collect()
    }

    fn rewrite_lattice_spec(&mut self, spec: &Option<LatticeColSpec>) -> Option<LatticeColSpec> {
        let s = spec.as_ref()?;
        let kind = if s.kind.contains('.') {
            let resolved = self.resolve_dotted_or_simple(&s.kind, LookupContext::FnOnly, s.span);
            if resolved != s.kind {
                self.changed = true;
            }
            resolved
        } else if let Some((entry_kind, merged_name)) = self
            .lookup_accessible_non_unit_sym(&s.kind)
            .map(|e| (e.kind, e.merged_name.clone()))
        {
            if entry_kind == ItemKind::Fn {
                if merged_name != s.kind {
                    self.changed = true;
                }
                merged_name
            } else {
                s.kind.clone()
            }
        } else if self.index.all_by_name.contains_key(&s.kind) {
            let resolved = self.resolve_unqualified(&s.kind, LookupContext::FnOnly, s.span);
            if resolved != s.kind {
                self.changed = true;
            }
            resolved
        } else {
            s.kind.clone()
        };
        Some(LatticeColSpec {
            kind,
            args: s.args.clone(),
            span: s.span,
        })
    }

    fn rewrite_fn(&mut self, f: &FnDecl, is_impl_method: bool) -> FnDecl {
        let mut tparams = collect_generic_param_names(&f.generic_params);
        for tp in &f.type_params {
            tparams.insert(tp.clone());
        }
        let name = if is_impl_method {
            f.name.clone()
        } else {
            let m = self.own_merged_decl_name(&f.name);
            if m != f.name {
                self.changed = true;
            }
            m
        };
        let generic_params = self.rewrite_generic_params(&f.generic_params, &tparams);
        let mut param_locals: BTreeSet<String> = f.params.iter().map(|p| p.name.clone()).collect();
        for gp in &f.generic_params {
            if let GenericParam::Const { name, .. } = gp {
                param_locals.insert(name.clone());
            }
        }
        if is_impl_method {
            param_locals.insert("self".to_string());
        }
        let ret_ty = self.rewrite_type_ref_with_locals(&f.ret_ty, &tparams, &param_locals);
        let params: Vec<ParamDecl> = f
            .params
            .iter()
            .map(|p| ParamDecl {
                mode: p.mode,
                ty: self.rewrite_type_ref_with_locals(&p.ty, &tparams, &param_locals),
                name: p.name.clone(),
                span: p.span,
            })
            .collect();
        let where_preds: Vec<WherePred> = f
            .where_preds
            .iter()
            .map(|w| {
                let ctx = if w.is_has {
                    LookupContext::Schema
                } else {
                    LookupContext::Interface
                };
                let target = self.resolve_dotted_or_simple(&w.target, ctx, w.span);
                if target != w.target {
                    self.changed = true;
                }
                WherePred {
                    param: w.param.clone(),
                    is_has: w.is_has,
                    target,
                    span: w.span,
                }
            })
            .collect();

        let mut locals: BTreeSet<String> = params.iter().map(|p| p.name.clone()).collect();
        if is_impl_method {
            locals.insert("self".to_string());
        }
        let effects = self.rewrite_effects(&f.effects, &locals);
        let contracts = self.rewrite_contracts(&f.contracts, &locals, &tparams);

        let body = match &f.body {
            FnBody::Todo => FnBody::Todo,
            FnBody::Block(stmts) => {
                FnBody::Block(self.rewrite_stmt_block(stmts, &mut locals, &tparams))
            }
        };

        FnDecl {
            attrs: self.rewrite_transition_attrs(&f.attrs),
            is_pub: f.is_pub,
            is_ghost: f.is_ghost,
            ret_ty,
            name,
            type_params: f.type_params.clone(),
            generic_params,
            params,
            where_preds,
            effects,
            contracts,
            body,
            span: f.span,
        }
    }

    fn rewrite_transition_attrs(&mut self, attrs: &[Attr]) -> Vec<Attr> {
        attrs
            .iter()
            .map(|a| {
                if a.name != "Transition" {
                    return a.clone();
                }
                let args = a
                    .args
                    .iter()
                    .map(|arg| {
                        let raw = arg.value.trim();
                        if let Some((proto_part, ev)) = raw.rsplit_once('.') {
                            let resolved = self.resolve_dotted_or_simple(
                                proto_part.trim(),
                                LookupContext::Type,
                                a.span,
                            );
                            let rebuilt = format!("{resolved}.{}", ev.trim());
                            if rebuilt != arg.value {
                                self.changed = true;
                            }
                            AttrArg {
                                key: arg.key.clone(),
                                value: rebuilt,
                            }
                        } else {
                            arg.clone()
                        }
                    })
                    .collect();
                Attr {
                    name: a.name.clone(),
                    args,
                    span: a.span,
                }
            })
            .collect()
    }

    fn rewrite_effects(
        &mut self,
        effects: &[EffectClause],
        param_names: &BTreeSet<String>,
    ) -> Vec<EffectClause> {
        effects
            .iter()
            .map(|eff| {
                let targets = eff
                    .targets
                    .iter()
                    .map(|t| self.rewrite_effect_target(t, param_names, eff.span))
                    .collect();
                EffectClause {
                    kind: eff.kind,
                    targets,
                    span: eff.span,
                }
            })
            .collect()
    }

    fn rewrite_effect_target(
        &mut self,
        raw: &str,
        param_names: &BTreeSet<String>,
        span: Span,
    ) -> String {
        let segs: Vec<&str> = raw.split('.').collect();
        if segs.is_empty() || param_names.contains(segs[0]) {
            return raw.to_string();
        }
        for k in (1..segs.len()).rev() {
            let prefix = segs[..k].join(".");
            if self.is_qualifier_prefix(&prefix, segs[k], k) {
                if let Some(resolved) =
                    self.resolve_qualified(&prefix, segs[k], LookupContext::Value, span)
                {
                    self.changed = true;
                    if k + 1 < segs.len() {
                        return format!("{resolved}.{}", segs[k + 1..].join("."));
                    }
                    return resolved;
                }
            }
        }
        let first_resolved = self.resolve_unqualified(segs[0], LookupContext::Value, span);
        if first_resolved != segs[0] {
            self.changed = true;
            if segs.len() > 1 {
                format!("{first_resolved}.{}", segs[1..].join("."))
            } else {
                first_resolved
            }
        } else {
            raw.to_string()
        }
    }

    fn rewrite_contracts(
        &mut self,
        contracts: &[ContractClause],
        locals: &BTreeSet<String>,
        tparams: &BTreeSet<String>,
    ) -> Vec<ContractClause> {
        contracts
            .iter()
            .map(|c| {
                let mut contract_locals = locals.clone();
                contract_locals.insert("old".to_string());
                contract_locals.insert("result".to_string());
                contract_locals.insert("decreases".to_string());
                let expr = c
                    .expr
                    .map(|e| self.rewrite_expr(e, &mut contract_locals, tparams));
                let extra_exprs: Vec<ExprId> = c
                    .extra_exprs
                    .iter()
                    .map(|&e| self.rewrite_expr(e, &mut contract_locals, tparams))
                    .collect();
                let expr_text = if let Some(first_id) = expr {
                    let mut parts = vec![format_expr_canonical(&self.dst_arena, first_id)];
                    for &extra_id in &extra_exprs {
                        parts.push(format_expr_canonical(&self.dst_arena, extra_id));
                    }
                    parts.join(", ")
                } else {
                    self.rewrite_contract_text(&c.expr_text, &contract_locals, c.span)
                };
                if expr_text != c.expr_text {
                    self.changed = true;
                }
                ContractClause {
                    kind: c.kind,
                    expr,
                    extra_exprs,
                    expr_text,
                    span: c.span,
                }
            })
            .collect()
    }

    fn rewrite_contract_text(
        &mut self,
        raw: &str,
        locals: &BTreeSet<String>,
        span: Span,
    ) -> String {
        let bytes = raw.as_bytes();
        let mut out = String::with_capacity(raw.len());
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            // String or char literal: copy verbatim
            if b == b'"' || b == b'\'' {
                let quote = b;
                out.push(b as char);
                i += 1;
                while i < bytes.len() {
                    let ch = bytes[i];
                    out.push(ch as char);
                    i += 1;
                    if ch == b'\\' && i < bytes.len() {
                        out.push(bytes[i] as char);
                        i += 1;
                    } else if ch == quote {
                        break;
                    }
                }
                continue;
            }
            // Numeric literal (hex, binary, decimal, float, exponent, optional `<unit>` suffix)
            if b.is_ascii_digit() {
                let start = i;
                if b == b'0'
                    && i + 1 < bytes.len()
                    && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B')
                {
                    i += 2;
                    while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                        i += 1;
                    }
                } else {
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                        i += 1;
                        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                        let exp_start = i;
                        i += 1;
                        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                            i += 1;
                        }
                        if i < bytes.len() && bytes[i].is_ascii_digit() {
                            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_')
                            {
                                i += 1;
                            }
                        } else {
                            i = exp_start;
                        }
                    }
                    if i < bytes.len() && matches!(bytes[i], b'f' | b'F' | b'm') {
                        i += 1;
                    }
                }
                out.push_str(&raw[start..i]);
                // Optional dimensional unit suffix `<Phys.m/s^2>` directly (or after space
                // inserted by `join_token_fragments`) after a float literal.
                let mut angle_pos = i;
                while angle_pos < bytes.len() && bytes[angle_pos].is_ascii_whitespace() {
                    angle_pos += 1;
                }
                if angle_pos < bytes.len() && bytes[angle_pos] == b'<' {
                    let mut j = angle_pos + 1;
                    let mut pdepth = 0u32;
                    let mut saw_atom = false;
                    let mut valid = false;
                    while j < bytes.len() {
                        match bytes[j] {
                            b'>' if pdepth == 0 && saw_atom => {
                                valid = true;
                                break;
                            }
                            b'(' => {
                                pdepth += 1;
                                j += 1;
                            }
                            b')' if pdepth > 0 => {
                                pdepth -= 1;
                                j += 1;
                            }
                            c if c.is_ascii_alphanumeric() || c == b'_' => {
                                saw_atom = true;
                                j += 1;
                            }
                            b'*' | b'/' | b'^' | b'-' | b'.' | b' ' | b'\t' => {
                                j += 1;
                            }
                            _ => break,
                        }
                    }
                    if valid {
                        let unit_raw = &raw[angle_pos + 1..j];
                        let rewritten = self.rewrite_unit_expr(unit_raw, span);
                        out.push_str(&raw[i..angle_pos]);
                        out.push('<');
                        out.push_str(&rewritten);
                        out.push('>');
                        i = j + 1;
                    }
                }
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
                {
                    i += 1;
                }
                let token = &raw[start..i];
                let segs: Vec<&str> = token.split('.').collect();
                let is_region_agg_call = segs.len() >= 2
                    && matches!(
                        segs[segs.len() - 1],
                        "Sum" | "Min" | "Max" | "Avg" | "Count"
                    );
                if segs.is_empty()
                    || locals.contains(segs[0])
                    || is_builtin_value_name(segs[0])
                    || matches!(segs[0], "self" | "result" | "old" | "decreases")
                {
                    out.push_str(token);
                } else {
                    let mut replaced = None;
                    if segs.len() >= 2 {
                        for k in (1..segs.len()).rev() {
                            let prefix = segs[..k].join(".");
                            if self.is_qualifier_prefix(&prefix, segs[k], k) {
                                if let Some(res) = self.resolve_qualified(
                                    &prefix,
                                    segs[k],
                                    LookupContext::Value,
                                    span,
                                ) {
                                    let rebuilt = if k + 1 < segs.len() {
                                        format!("{res}.{}", segs[k + 1..].join("."))
                                    } else {
                                        res
                                    };
                                    replaced = Some(rebuilt);
                                    break;
                                }
                            }
                        }
                        if replaced.is_none() && self.index.multi_module {
                            self.report_unimported_field_prefix(&segs, span);
                        }
                    }
                    if let Some(rep) = replaced {
                        out.push_str(&rep);
                    } else {
                        let head = self.resolve_unqualified(segs[0], LookupContext::Value, span);
                        if segs.len() > 1 {
                            out.push_str(&head);
                            out.push('.');
                            out.push_str(&segs[1..].join("."));
                        } else {
                            out.push_str(&head);
                        }
                    }
                }
                // Preserve column name arguments inside `r.Sum(ColumnName)` verbatim so
                // column names are never mistaken for top-level module symbols.
                if is_region_agg_call {
                    let ws_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b'(' {
                        let mut j = i + 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        let col_start = j;
                        while j < bytes.len()
                            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                        {
                            j += 1;
                        }
                        let col_end = j;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if col_end > col_start && j < bytes.len() && bytes[j] == b')' {
                            out.push_str(&raw[ws_start..=j]);
                            i = j + 1;
                        } else {
                            i = ws_start;
                        }
                    } else {
                        i = ws_start;
                    }
                }
                continue;
            }
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn report_unimported_field_prefix(&mut self, segs: &[&str], span: Span) {
        for k in (1..segs.len()).rev() {
            let prefix = segs[..k].join(".");
            if let Some(&other_idx) = self.index.ns_to_idx.get(&prefix) {
                if other_idx != self.scope.mod_idx && !self.scope.imported_mods.contains(&other_idx)
                {
                    let other_ns = &self.index.namespaces[other_idx];
                    self.diags.error(
                        "DK-E301",
                        "import",
                        format!(
                            "module `{other_ns}` is not imported in `{}`; add `using {other_ns};`",
                            self.cur_ns()
                        ),
                        span,
                    );
                    return;
                }
            }
        }
        if segs.len() >= 2
            && self.lookup_accessible_non_unit_sym(segs[0]).is_none()
            && !self.index.all_by_name.contains_key(segs[0])
        {
            if let Some(mods) = self.index.short_to_mods.get(segs[0]) {
                if let Some(&other_idx) = mods.iter().find(|&&idx| {
                    idx != self.scope.mod_idx
                        && !self.scope.imported_mods.contains(&idx)
                        && self.index.module_decls[idx].contains_key(segs[1])
                }) {
                    let other_ns = &self.index.namespaces[other_idx];
                    self.diags.error(
                        "DK-E301",
                        "import",
                        format!(
                            "module `{other_ns}` is not imported in `{}`; add `using {other_ns};`",
                            self.cur_ns()
                        ),
                        span,
                    );
                }
            }
        }
    }

    fn rewrite_type_ref(&mut self, ty: &TypeRef, tparams: &BTreeSet<String>) -> TypeRef {
        self.rewrite_type_ref_with_locals(ty, tparams, &BTreeSet::new())
    }

    fn rewrite_type_ref_with_locals(
        &mut self,
        ty: &TypeRef,
        tparams: &BTreeSet<String>,
        locals: &BTreeSet<String>,
    ) -> TypeRef {
        let mut out = ty.clone();
        if ty.name == "fn" {
            if let Some((params, ret)) = ty.split_fn_sig() {
                let new_params: Vec<String> = params
                    .iter()
                    .map(|p| self.rewrite_type_str(p, tparams, ty.span))
                    .collect();
                let new_ret = self.rewrite_type_str(&ret, tparams, ty.span);
                let new_sig = format!("({}) -> {new_ret}", new_params.join(", "));
                if out.unit.as_deref() != Some(new_sig.as_str()) {
                    self.changed = true;
                }
                out.unit = Some(new_sig);
            }
        } else if ty.name == "f32" || ty.name == "f64" {
            if let Some(u) = &ty.unit {
                let rewritten = self.rewrite_unit_expr(u, ty.span);
                if rewritten != *u {
                    self.changed = true;
                }
                out.unit = Some(rewritten);
            }
        } else if let Some((region_raw, proto_raw, state)) = ty.split_owned_protocol() {
            let rewritten_region = self.rewrite_type_str(region_raw, tparams, ty.span);
            let rewritten_proto =
                self.resolve_dotted_or_simple(proto_raw, LookupContext::Type, ty.span);
            let joined = format!("{rewritten_region}, {rewritten_proto}.{state}");
            if out.unit.as_deref() != Some(joined.as_str()) {
                self.changed = true;
            }
            out.unit = Some(joined);
        } else if let Some((reg_raw, cap_raw)) = ty.split_channel() {
            let rewritten_reg = self.rewrite_type_str(reg_raw, tparams, ty.span);
            let rewritten_cap = self.rewrite_channel_cap_str(cap_raw, tparams, locals, ty.span);
            let joined = format!("OwnedId<{rewritten_reg}>, {rewritten_cap}");
            if out.unit.as_deref() != Some(joined.as_str()) {
                self.changed = true;
            }
            out.unit = Some(joined);
        } else if let Some((_, reg_raw)) = ty.split_chunk_or_slice_region() {
            let rewritten_reg = self.rewrite_type_str(reg_raw, tparams, ty.span);
            if out.unit.as_deref() != Some(rewritten_reg.as_str()) {
                self.changed = true;
            }
            out.unit = Some(rewritten_reg);
        } else {
            if !tparams.contains(&ty.name) && !self.is_builtin_type(&ty.name) {
                let resolved =
                    self.resolve_dotted_or_simple(&ty.name, LookupContext::Type, ty.span);
                if resolved != ty.name {
                    self.changed = true;
                    out.name = resolved;
                }
            }
            if let Some(args_raw) = &ty.unit {
                let parts = split_top_level_args(args_raw);
                let rewritten_parts: Vec<String> = parts
                    .iter()
                    .map(|arg| self.rewrite_type_str(arg, tparams, ty.span))
                    .collect();
                let joined = rewritten_parts.join(", ");
                if joined != *args_raw {
                    self.changed = true;
                }
                out.unit = Some(joined);
            }
        }
        if let Some(pred) = &ty.refinement {
            let mut pred_locals = locals.clone();
            pred_locals.insert("self".to_string());
            let rewritten_pred = self.rewrite_refinement_pred(pred, &pred_locals, ty.span);
            if rewritten_pred != *pred {
                self.changed = true;
            }
            out.refinement = Some(rewritten_pred);
        }
        if let Some(err) = &ty.error_ty {
            out.error_ty = Some(Box::new(
                self.rewrite_type_ref_with_locals(err, tparams, locals),
            ));
        }
        out
    }

    fn rewrite_channel_cap_str(
        &mut self,
        raw: &str,
        tparams: &BTreeSet<String>,
        locals: &BTreeSet<String>,
        span: Span,
    ) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('-')
            || trimmed.as_bytes()[0].is_ascii_digit()
            || tparams.contains(trimmed)
            || locals.contains(trimmed)
        {
            return trimmed.to_string();
        }
        let mut all_locals = locals.clone();
        all_locals.extend(tparams.iter().cloned());
        self.rewrite_refinement_pred(trimmed, &all_locals, span)
    }

    fn rewrite_refinement_pred(
        &mut self,
        pred: &str,
        locals: &BTreeSet<String>,
        span: Span,
    ) -> String {
        let mut parse_diags = DiagnosticBag::new();
        let Some((src_arena, root)) = parse_standalone_expr(pred, &mut parse_diags) else {
            return pred.to_string();
        };
        if parse_diags.has_errors() {
            return pred.to_string();
        }
        let mut dst_arena = AstArena::new();
        let new_root =
            self.rewrite_standalone_pred_expr(root, &src_arena, &mut dst_arena, locals, span);
        format_expr_canonical(&dst_arena, new_root)
    }

    fn rewrite_standalone_pred_expr(
        &mut self,
        expr_id: ExprId,
        src: &AstArena,
        dst: &mut AstArena,
        locals: &BTreeSet<String>,
        span: Span,
    ) -> ExprId {
        match src.expr(expr_id) {
            Expr::Ident(sym) => {
                let name = src.text.resolve(*sym);
                let resolved = if locals.contains(name) || is_builtin_value_name(name) {
                    name.to_string()
                } else {
                    self.resolve_unqualified(name, LookupContext::Value, span)
                };
                let new_sym = dst.text.intern(&resolved);
                dst.alloc_expr(Expr::Ident(new_sym), span)
            }
            Expr::Field { base, field } => {
                let mut segs = Vec::new();
                let mut cur = *base;
                let mut all_ident_chain = true;
                while let Expr::Field { base: b, field: f } = src.expr(cur) {
                    segs.push(src.text.resolve(*f).to_string());
                    cur = *b;
                }
                if let Expr::Ident(root_sym) = src.expr(cur) {
                    segs.push(src.text.resolve(*root_sym).to_string());
                    segs.reverse();
                    segs.push(src.text.resolve(*field).to_string());
                } else {
                    all_ident_chain = false;
                }
                if all_ident_chain && segs.len() >= 2 && !locals.contains(&segs[0]) {
                    for k in (1..segs.len()).rev() {
                        let prefix = segs[..k].join(".");
                        if self.is_qualifier_prefix(&prefix, &segs[k], k) {
                            if let Some(resolved) = self.resolve_qualified(
                                &prefix,
                                &segs[k],
                                LookupContext::Value,
                                span,
                            ) {
                                let mut acc = {
                                    let s = dst.text.intern(&resolved);
                                    dst.alloc_expr(Expr::Ident(s), span)
                                };
                                for tail in &segs[k + 1..] {
                                    let f = dst.text.intern(tail);
                                    acc = dst.alloc_expr(
                                        Expr::Field {
                                            base: acc,
                                            field: f,
                                        },
                                        span,
                                    );
                                }
                                return acc;
                            }
                        }
                    }
                }
                let nb = self.rewrite_standalone_pred_expr(*base, src, dst, locals, span);
                let nf = dst.text.intern(src.text.resolve(*field));
                dst.alloc_expr(
                    Expr::Field {
                        base: nb,
                        field: nf,
                    },
                    span,
                )
            }
            Expr::OptionalField { base, field } => {
                let nb = self.rewrite_standalone_pred_expr(*base, src, dst, locals, span);
                let nf = dst.text.intern(src.text.resolve(*field));
                dst.alloc_expr(
                    Expr::OptionalField {
                        base: nb,
                        field: nf,
                    },
                    span,
                )
            }
            Expr::Grouped(inner) => {
                let ni = self.rewrite_standalone_pred_expr(*inner, src, dst, locals, span);
                dst.alloc_expr(Expr::Grouped(ni), span)
            }
            Expr::Unary { op, rhs } => {
                let nr = self.rewrite_standalone_pred_expr(*rhs, src, dst, locals, span);
                dst.alloc_expr(Expr::Unary { op: *op, rhs: nr }, span)
            }
            Expr::Binary { op, lhs, rhs } => {
                let nl = self.rewrite_standalone_pred_expr(*lhs, src, dst, locals, span);
                let nr = self.rewrite_standalone_pred_expr(*rhs, src, dst, locals, span);
                dst.alloc_expr(
                    Expr::Binary {
                        op: *op,
                        lhs: nl,
                        rhs: nr,
                    },
                    span,
                )
            }
            Expr::Call { callee, args } => {
                let nc = self.rewrite_standalone_pred_expr(*callee, src, dst, locals, span);
                let nargs = args
                    .iter()
                    .map(|&a| self.rewrite_standalone_pred_expr(a, src, dst, locals, span))
                    .collect();
                dst.alloc_expr(
                    Expr::Call {
                        callee: nc,
                        args: nargs,
                    },
                    span,
                )
            }
            Expr::BitIndex { base, bit } => {
                let nb = self.rewrite_standalone_pred_expr(*base, src, dst, locals, span);
                let nbit = self.rewrite_standalone_pred_expr(*bit, src, dst, locals, span);
                dst.alloc_expr(
                    Expr::BitIndex {
                        base: nb,
                        bit: nbit,
                    },
                    span,
                )
            }
            Expr::BitSlice { base, hi, lo } => {
                let nb = self.rewrite_standalone_pred_expr(*base, src, dst, locals, span);
                let nhi = self.rewrite_standalone_pred_expr(*hi, src, dst, locals, span);
                let nlo = self.rewrite_standalone_pred_expr(*lo, src, dst, locals, span);
                dst.alloc_expr(
                    Expr::BitSlice {
                        base: nb,
                        hi: nhi,
                        lo: nlo,
                    },
                    span,
                )
            }
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => {
                let nr = self.rewrite_standalone_pred_expr(*receiver, src, dst, locals, span);
                let nm = dst.text.intern(src.text.resolve(*method));
                let nt = dst.text.intern(src.text.resolve(*target));
                dst.alloc_expr(
                    Expr::NumericConversion {
                        receiver: nr,
                        method: nm,
                        target: nt,
                    },
                    span,
                )
            }
            Expr::Try(inner) => {
                let ni = self.rewrite_standalone_pred_expr(*inner, src, dst, locals, span);
                dst.alloc_expr(Expr::Try(ni), span)
            }
            Expr::Ref(inner) => {
                let ni = self.rewrite_standalone_pred_expr(*inner, src, dst, locals, span);
                dst.alloc_expr(Expr::Ref(ni), span)
            }
            Expr::Move(inner) => {
                let ni = self.rewrite_standalone_pred_expr(*inner, src, dst, locals, span);
                dst.alloc_expr(Expr::Move(ni), span)
            }
            Expr::OutVar(sym) => {
                let ns = dst.text.intern(src.text.resolve(*sym));
                dst.alloc_expr(Expr::OutVar(ns), span)
            }
            Expr::OkVal(opt) => {
                let no = opt.map(|e| self.rewrite_standalone_pred_expr(e, src, dst, locals, span));
                dst.alloc_expr(Expr::OkVal(no), span)
            }
            Expr::ErrVal(inner) => {
                let ni = self.rewrite_standalone_pred_expr(*inner, src, dst, locals, span);
                dst.alloc_expr(Expr::ErrVal(ni), span)
            }
            Expr::GenericInst { name, type_args } => {
                let nn = dst.text.intern(src.text.resolve(*name));
                dst.alloc_expr(
                    Expr::GenericInst {
                        name: nn,
                        type_args: type_args.clone(),
                    },
                    span,
                )
            }
            Expr::IntLit(s) => dst.alloc_expr(Expr::IntLit(s.clone()), span),
            Expr::FloatLit(s) => dst.alloc_expr(Expr::FloatLit(s.clone()), span),
            Expr::StrLit(s) => dst.alloc_expr(Expr::StrLit(s.clone()), span),
            Expr::CharLit(b, raw) => dst.alloc_expr(Expr::CharLit(*b, raw.clone()), span),
            Expr::BoolLit(b) => dst.alloc_expr(Expr::BoolLit(*b), span),
            Expr::NoneLit => dst.alloc_expr(Expr::NoneLit, span),
            _ => dst.alloc_expr(Expr::NoneLit, span),
        }
    }

    fn rewrite_type_str(&mut self, raw: &str, tparams: &BTreeSet<String>, span: Span) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if trimmed.starts_with('-') || trimmed.as_bytes()[0].is_ascii_digit() {
            return trimmed.to_string();
        }
        if let Some(parsed) = parse_standalone_type(trimmed, span) {
            return self.rewrite_type_ref(&parsed, tparams).format_dekker();
        }
        if let Some((ok_part, err_part)) = split_top_level_bang(trimmed) {
            let ok_r = self.rewrite_type_str(ok_part, tparams, span);
            let err_r = self.rewrite_type_str(err_part, tparams, span);
            return format!("{ok_r} ! {err_r}");
        }
        let (core, is_opt) = match trimmed.strip_suffix('?') {
            Some(inner) => (inner.trim(), true),
            None => (trimmed, false),
        };
        if let Some(rest) = core.strip_prefix("fn") {
            let rest = rest.trim();
            if rest.starts_with('(') {
                let dummy = TypeRef {
                    name: "fn".to_string(),
                    unit: Some(rest.to_string()),
                    optional: is_opt,
                    refinement: None,
                    error_ty: None,
                    span,
                };
                return self.rewrite_type_ref(&dummy, tparams).format_dekker();
            }
        }
        if let Some(lt_idx) = core.find('<') {
            if core.ends_with('>') {
                let base = core[..lt_idx].trim();
                let inner = &core[lt_idx + 1..core.len() - 1];
                let mut rebuilt = if base == "f32" || base == "f64" {
                    let u = self.rewrite_unit_expr(inner, span);
                    format!("{base}<{u}>")
                } else {
                    let base_resolved = if tparams.contains(base) || self.is_builtin_type(base) {
                        base.to_string()
                    } else {
                        self.resolve_dotted_or_simple(base, LookupContext::Type, span)
                    };
                    let args: Vec<String> = split_top_level_args(inner)
                        .iter()
                        .map(|a| self.rewrite_type_str(a, tparams, span))
                        .collect();
                    format!("{base_resolved}<{}>", args.join(", "))
                };
                if is_opt {
                    rebuilt.push('?');
                }
                if rebuilt != trimmed {
                    self.changed = true;
                }
                return rebuilt;
            }
        }
        if tparams.contains(core) || self.is_builtin_type(core) {
            return trimmed.to_string();
        }
        let resolved = self.resolve_dotted_or_simple(core, LookupContext::TypeOrConst, span);
        let mut rebuilt = resolved;
        if is_opt {
            rebuilt.push('?');
        }
        if rebuilt != trimmed {
            self.changed = true;
        }
        rebuilt
    }

    fn rewrite_unit_expr(&mut self, raw: &str, span: Span) -> String {
        let bytes = raw.as_bytes();
        let mut out = String::with_capacity(raw.len());
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
                {
                    i += 1;
                }
                let tok = &raw[start..i];
                let resolved = self.resolve_dotted_or_simple(tok, LookupContext::Unit, span);
                if resolved != tok {
                    self.changed = true;
                }
                out.push_str(&resolved);
            } else {
                let ch = raw[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }

    fn resolve_dotted_or_simple(&mut self, name: &str, ctx: LookupContext, span: Span) -> String {
        if let Some(dot_idx) = name.rfind('.') {
            let qual = &name[..dot_idx];
            let sym = &name[dot_idx + 1..];
            if let Some(res) = self.resolve_qualified(qual, sym, ctx, span) {
                if res != name {
                    self.changed = true;
                }
                return res;
            }
            if self.index.multi_module {
                self.diags.error(
                    ctx.missing_code(),
                    "import",
                    format!(
                        "unknown module qualifier `{qual}` in `{name}` inside module `{}`",
                        self.cur_ns()
                    ),
                    span,
                );
            }
            return name.to_string();
        }
        self.resolve_unqualified(name, ctx, span)
    }

    fn resolve_qualified(
        &mut self,
        qual: &str,
        sym: &str,
        ctx: LookupContext,
        span: Span,
    ) -> Option<String> {
        let target = self.scope.qualifiers.get(qual).cloned();
        match target {
            Some(QualifierTarget::Unique(target_idx)) => {
                let target_ns = self.index.namespaces[target_idx].clone();
                let entry = self
                    .index
                    .decls_for(target_idx, ctx)
                    .get(sym)
                    .filter(|e| ctx.matches_kind(e.kind))
                    .cloned();
                match entry {
                    Some(e) => {
                        if target_idx != self.scope.mod_idx && !e.is_pub {
                            self.diags.error(
                                "DK-E313",
                                "visibility",
                                format!(
                                    "`{sym}` in module `{target_ns}` is private; mark it `pub` to access it from `{}`",
                                    self.cur_ns()
                                ),
                                span,
                            );
                        }
                        Some(e.merged_name)
                    }
                    None => {
                        self.diags.error(
                            ctx.missing_code(),
                            "visibility",
                            format!("no item `{sym}` found in module `{target_ns}`"),
                            span,
                        );
                        Some(sym.to_string())
                    }
                }
            }
            Some(QualifierTarget::Ambiguous(mods)) => {
                let names: Vec<&str> = mods
                    .iter()
                    .map(|&idx| self.index.namespaces[idx].as_str())
                    .collect();
                self.diags.error(
                    "DK-E313",
                    "visibility",
                    format!(
                        "ambiguous module qualifier `{qual}` matches multiple imported modules ({}); use a full namespace path or `using ... as Alias;`",
                        names.join(", ")
                    ),
                    span,
                );
                Some(sym.to_string())
            }
            None => {
                if self.index.multi_module {
                    if let Some(&other_idx) = self.index.ns_to_idx.get(qual) {
                        let other_ns = &self.index.namespaces[other_idx];
                        self.diags.error(
                            ctx.missing_code(),
                            "import",
                            format!(
                                "module `{other_ns}` is not imported in `{}`; add `using {other_ns};`",
                                self.cur_ns()
                            ),
                            span,
                        );
                        return Some(sym.to_string());
                    }
                    if let Some(mods) = self.index.short_to_mods.get(qual) {
                        if let Some(&other_idx) = mods.iter().find(|&&i| {
                            i != self.scope.mod_idx
                                && !self.scope.imported_mods.contains(&i)
                                && self.index.decls_for(i, ctx).contains_key(sym)
                        }) {
                            let other_ns = &self.index.namespaces[other_idx];
                            self.diags.error(
                                ctx.missing_code(),
                                "import",
                                format!(
                                    "module `{other_ns}` is not imported in `{}`; add `using {other_ns};`",
                                    self.cur_ns()
                                ),
                                span,
                            );
                            return Some(sym.to_string());
                        }
                    }
                }
                None
            }
        }
    }

    fn resolve_unqualified(&mut self, sym: &str, ctx: LookupContext, span: Span) -> String {
        if let Some(entry) = self
            .index
            .decls_for(self.scope.mod_idx, ctx)
            .get(sym)
            .filter(|e| ctx.matches_kind(e.kind))
        {
            return entry.merged_name.clone();
        }
        match ctx {
            LookupContext::Type if self.is_builtin_type(sym) => return sym.to_string(),
            LookupContext::TypeOrConst
                if self.is_builtin_type(sym) || is_builtin_value_name(sym) =>
            {
                return sym.to_string();
            }
            LookupContext::Value if is_builtin_value_name(sym) => return sym.to_string(),
            _ => {}
        }
        if !self.index.multi_module {
            return sym.to_string();
        }
        let mut pub_hits: Vec<DeclEntry> = Vec::new();
        let mut priv_hits: Vec<DeclEntry> = Vec::new();
        for &imp_idx in &self.scope.imported_mods {
            if let Some(entry) = self
                .index
                .decls_for(imp_idx, ctx)
                .get(sym)
                .filter(|e| ctx.matches_kind(e.kind))
            {
                if entry.is_pub {
                    pub_hits.push(entry.clone());
                } else {
                    priv_hits.push(entry.clone());
                }
            }
        }
        if pub_hits.len() == 1 {
            return pub_hits[0].merged_name.clone();
        }
        if pub_hits.len() > 1 {
            let mods: Vec<String> = pub_hits
                .iter()
                .map(|e| {
                    let ns = &self.index.namespaces[e.mod_idx];
                    format!("`{ns}`")
                })
                .collect();
            self.diags.error(
                "DK-E313",
                "visibility",
                format!(
                    "ambiguous unqualified reference `{sym}` matches `pub` declarations in multiple imported modules ({}); qualify as `Mod.{sym}`",
                    mods.join(", ")
                ),
                span,
            );
            return sym.to_string();
        }
        if !priv_hits.is_empty() {
            let target_ns = &self.index.namespaces[priv_hits[0].mod_idx];
            self.diags.error(
                "DK-E313",
                "visibility",
                format!(
                    "`{sym}` in module `{target_ns}` is private; mark it `pub` to access it from `{}`",
                    self.cur_ns()
                ),
                span,
            );
            return sym.to_string();
        }
        if let Some(mods) = self.index.all_for(ctx).get(sym) {
            let unimported: Vec<&DeclEntry> = mods
                .iter()
                .filter(|&&i| i != self.scope.mod_idx && !self.scope.imported_mods.contains(&i))
                .filter_map(|&i| {
                    self.index
                        .decls_for(i, ctx)
                        .get(sym)
                        .filter(|e| ctx.matches_kind(e.kind))
                })
                .collect();
            if let Some(first) = unimported.first() {
                let other_ns = &self.index.namespaces[first.mod_idx];
                if first.is_pub {
                    self.diags.error(
                        ctx.missing_code(),
                        "import",
                        format!(
                            "`{sym}` is declared in module `{other_ns}`, which is not imported in `{}`; add `using {other_ns};`",
                            self.cur_ns()
                        ),
                        span,
                    );
                } else {
                    self.diags.error(
                        "DK-E313",
                        "visibility",
                        format!(
                            "`{sym}` is private in un-imported module `{other_ns}`; mark it `pub` and add `using {other_ns};`"
                        ),
                        span,
                    );
                }
            }
        }
        sym.to_string()
    }

    fn is_qualifier_prefix(&self, prefix: &str, next_seg: &str, prefix_len: usize) -> bool {
        let Some(target) = self.scope.qualifiers.get(prefix) else {
            return false;
        };
        if prefix_len >= 2 {
            return true;
        }
        let accessible_sym = self.lookup_accessible_non_unit_sym(prefix);
        if let Some(sym_entry) = accessible_sym {
            match sym_entry.kind {
                ItemKind::Region
                    if matches!(next_seg, "Init" | "OpenPersistent" | "OpenShared") =>
                {
                    return false
                }
                ItemKind::Enum | ItemKind::VariantTag
                    if sym_entry.enum_variants.contains(next_seg) =>
                {
                    return false;
                }
                ItemKind::Struct if matches!(next_seg, "TryDecode" | "Encode" | "WireSize") => {
                    return false
                }
                _ => {}
            }
            if let QualifierTarget::Unique(target_idx) = target {
                if !self.index.module_decls[*target_idx].contains_key(next_seg) {
                    return false;
                }
            }
        }
        true
    }

    fn lookup_accessible_non_unit_sym(&self, name: &str) -> Option<&DeclEntry> {
        if let Some(e) = self.index.module_decls[self.scope.mod_idx].get(name) {
            return Some(e);
        }
        let mut found = None;
        for &imp_idx in &self.scope.imported_mods {
            if let Some(e) = self.index.module_decls[imp_idx]
                .get(name)
                .filter(|e| e.is_pub)
            {
                if found.is_some() {
                    return None;
                }
                found = Some(e);
            }
        }
        found
    }

    fn intern(&mut self, s: &str) -> SymId {
        self.dst_arena.text.intern(s)
    }

    fn copy_sym(&mut self, sym: SymId) -> SymId {
        let s = self.src.arena.text.resolve(sym);
        self.dst_arena.text.intern(s)
    }

    fn rewrite_stmt_block(
        &mut self,
        stmts: &[StmtId],
        locals: &mut BTreeSet<String>,
        tparams: &BTreeSet<String>,
    ) -> Vec<StmtId> {
        let mut out = Vec::with_capacity(stmts.len());
        for &sid in stmts {
            out.push(self.rewrite_stmt(sid, locals, tparams));
        }
        out
    }

    fn rewrite_stmt(
        &mut self,
        stmt_id: StmtId,
        locals: &mut BTreeSet<String>,
        tparams: &BTreeSet<String>,
    ) -> StmtId {
        let span = self.src.arena.stmt_span(stmt_id);
        let is_const = self.src.arena.const_stmts.contains(&stmt_id);
        let is_comptime_if = self.src.arena.comptime_if_stmts.contains(&stmt_id);
        let is_ghost = self.src.arena.ghost_stmts.contains(&stmt_id);
        let src_loop_contracts = self.src.arena.loop_contracts.get(&stmt_id).cloned();
        let mut rewritten_loop_contracts: Option<Vec<ContractClause>> = None;
        let mapped = match self.src.arena.stmt(stmt_id) {
            Stmt::VarDecl {
                is_using,
                ty,
                name,
                init,
            } => {
                let new_ty = ty
                    .as_ref()
                    .map(|t| self.rewrite_type_ref_with_locals(t, tparams, locals));
                let new_init = self.rewrite_expr(*init, locals, tparams);
                let var_name = self.src.arena.text.resolve(*name).to_string();
                let new_name = self.intern(&var_name);
                locals.insert(var_name);
                Stmt::VarDecl {
                    is_using: *is_using,
                    ty: new_ty,
                    name: new_name,
                    init: new_init,
                }
            }
            Stmt::Assign { target, op, value } => {
                let new_target = self.rewrite_expr(*target, locals, tparams);
                let new_value = self.rewrite_expr(*value, locals, tparams);
                Stmt::Assign {
                    target: new_target,
                    op: *op,
                    value: new_value,
                }
            }
            Stmt::ExprStmt(e) => Stmt::ExprStmt(self.rewrite_expr(*e, locals, tparams)),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut cond_locals = locals.clone();
                let mut out_vars = Vec::new();
                collect_out_vars(*cond, &self.src.arena, &mut out_vars);
                let new_cond = self.rewrite_expr(*cond, &mut cond_locals, tparams);
                for ov in &out_vars {
                    locals.insert(ov.clone());
                }
                let mut then_locals = cond_locals;
                let new_then = self.rewrite_stmt_block(then_body, &mut then_locals, tparams);
                let mut else_locals = locals.clone();
                let new_else = self.rewrite_stmt_block(else_body, &mut else_locals, tparams);
                Stmt::If {
                    cond: new_cond,
                    then_body: new_then,
                    else_body: new_else,
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let new_init = self.rewrite_expr(*init, locals, tparams);
                let var_name = self.src.arena.text.resolve(*var).to_string();
                let new_var = self.intern(&var_name);
                let mut body_locals = locals.clone();
                body_locals.insert(var_name);
                let new_body = self.rewrite_stmt_block(body, &mut body_locals, tparams);
                let mut else_locals = locals.clone();
                let new_else = self.rewrite_stmt_block(else_body, &mut else_locals, tparams);
                Stmt::With {
                    var: new_var,
                    init: new_init,
                    body: new_body,
                    else_body: new_else,
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let new_scrut = self.rewrite_expr(*scrutinee, locals, tparams);
                let new_arms = arms
                    .iter()
                    .map(|a| {
                        let mut arm_locals = locals.clone();
                        let pattern =
                            self.rewrite_switch_pattern(&a.pattern, &mut arm_locals, tparams);
                        let body = self.rewrite_stmt_block(&a.body, &mut arm_locals, tparams);
                        SwitchArm {
                            pattern,
                            body,
                            span: a.span,
                        }
                    })
                    .collect();
                Stmt::Switch {
                    scrutinee: new_scrut,
                    arms: new_arms,
                }
            }
            Stmt::While { cond, body } => {
                let mut loop_locals = locals.clone();
                let new_cond = self.rewrite_expr(*cond, &mut loop_locals, tparams);
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts =
                        Some(self.rewrite_contracts(cs, &loop_locals, tparams));
                }
                let new_body = self.rewrite_stmt_block(body, &mut loop_locals, tparams);
                Stmt::While {
                    cond: new_cond,
                    body: new_body,
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_locals = locals.clone();
                let new_init = init.map(|s| self.rewrite_stmt(s, &mut loop_locals, tparams));
                let new_cond = cond.map(|e| self.rewrite_expr(e, &mut loop_locals, tparams));
                let new_step = step.map(|s| self.rewrite_stmt(s, &mut loop_locals, tparams));
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts =
                        Some(self.rewrite_contracts(cs, &loop_locals, tparams));
                }
                let new_body = self.rewrite_stmt_block(body, &mut loop_locals, tparams);
                Stmt::For {
                    init: new_init,
                    cond: new_cond,
                    step: new_step,
                    body: new_body,
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let new_start = self.rewrite_expr(*start, locals, tparams);
                let new_end = self.rewrite_expr(*end, locals, tparams);
                let var_name = self.src.arena.text.resolve(*var).to_string();
                let new_var = self.intern(&var_name);
                let mut loop_locals = locals.clone();
                loop_locals.insert(var_name);
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts =
                        Some(self.rewrite_contracts(cs, &loop_locals, tparams));
                }
                let new_body = self.rewrite_stmt_block(body, &mut loop_locals, tparams);
                Stmt::ForRange {
                    var: new_var,
                    start: new_start,
                    end: new_end,
                    body: new_body,
                }
            }
            Stmt::Defer { body } => {
                let mut defer_locals = locals.clone();
                Stmt::Defer {
                    body: self.rewrite_stmt_block(body, &mut defer_locals, tparams),
                }
            }
            Stmt::Break => Stmt::Break,
            Stmt::Continue => Stmt::Continue,
            Stmt::Parallel(body) => {
                let mut par_locals = locals.clone();
                Stmt::Parallel(self.rewrite_stmt_block(body, &mut par_locals, tparams))
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            } => {
                let new_reg = self.rewrite_expr(*region_expr, locals, tparams);
                let new_reductions = reductions
                    .iter()
                    .map(|r| {
                        let acc_raw = self.src.arena.text.resolve(r.acc);
                        let resolved_acc =
                            if locals.contains(acc_raw) || is_builtin_value_name(acc_raw) {
                                acc_raw.to_string()
                            } else {
                                let res =
                                    self.resolve_unqualified(acc_raw, LookupContext::Value, r.span);
                                if res != acc_raw {
                                    self.changed = true;
                                }
                                res
                            };
                        ReduceClause {
                            acc: self.intern(&resolved_acc),
                            op: r.op,
                            span: r.span,
                        }
                    })
                    .collect();
                let var_name = self.src.arena.text.resolve(*var).to_string();
                let new_var = self.intern(&var_name);
                let mut loop_locals = locals.clone();
                loop_locals.insert(var_name);
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts =
                        Some(self.rewrite_contracts(cs, &loop_locals, tparams));
                }
                let new_body = self.rewrite_stmt_block(body, &mut loop_locals, tparams);
                Stmt::Foreach {
                    parallel: *parallel,
                    var: new_var,
                    region_expr: new_reg,
                    reductions: new_reductions,
                    body: new_body,
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                let new_reg = self.rewrite_expr(*region_expr, locals, tparams);
                let mut snap_locals = locals.clone();
                let new_body = self.rewrite_stmt_block(body, &mut snap_locals, tparams);
                Stmt::Snapshot {
                    region_expr: new_reg,
                    body: new_body,
                }
            }
            Stmt::GhostBlock(body) => {
                let mut ghost_locals = locals.clone();
                Stmt::GhostBlock(self.rewrite_stmt_block(body, &mut ghost_locals, tparams))
            }
            Stmt::Return(opt) => Stmt::Return(opt.map(|e| self.rewrite_expr(e, locals, tparams))),
        };
        let final_loop_contracts = rewritten_loop_contracts.or_else(|| {
            src_loop_contracts
                .as_deref()
                .map(|cs| self.rewrite_contracts(cs, locals, tparams))
        });
        let new_id = self.dst_arena.alloc_stmt(mapped, span);
        if is_const {
            self.dst_arena.const_stmts.insert(new_id);
        }
        if is_comptime_if {
            self.dst_arena.comptime_if_stmts.insert(new_id);
        }
        if is_ghost {
            self.dst_arena.ghost_stmts.insert(new_id);
        }
        if let Some(cs) = final_loop_contracts {
            self.dst_arena.loop_contracts.insert(new_id, cs);
        }
        new_id
    }

    fn rewrite_switch_pattern(
        &mut self,
        pat: &SwitchPattern,
        arm_locals: &mut BTreeSet<String>,
        tparams: &BTreeSet<String>,
    ) -> SwitchPattern {
        match pat {
            SwitchPattern::Expr(e) => {
                SwitchPattern::Expr(self.rewrite_expr(*e, arm_locals, tparams))
            }
            SwitchPattern::Ok(b) => SwitchPattern::Ok(b.map(|s| {
                let name = self.src.arena.text.resolve(s).to_string();
                arm_locals.insert(name.clone());
                self.intern(&name)
            })),
            SwitchPattern::Err(b) => SwitchPattern::Err(b.map(|s| {
                let name = self.src.arena.text.resolve(s).to_string();
                arm_locals.insert(name.clone());
                self.intern(&name)
            })),
            SwitchPattern::Some(b) => SwitchPattern::Some(b.map(|s| {
                let name = self.src.arena.text.resolve(s).to_string();
                arm_locals.insert(name.clone());
                self.intern(&name)
            })),
            SwitchPattern::None => SwitchPattern::None,
            SwitchPattern::Default => SwitchPattern::Default,
        }
    }

    fn rewrite_expr(
        &mut self,
        expr_id: ExprId,
        locals: &mut BTreeSet<String>,
        tparams: &BTreeSet<String>,
    ) -> ExprId {
        let span = self.src.arena.expr_span(expr_id);
        let mapped = match self.src.arena.expr(expr_id) {
            Expr::IntLit(s) => Expr::IntLit(s.clone()),
            Expr::FloatLit(s) => {
                if let Some(lt) = s.find('<') {
                    if s.ends_with('>') {
                        let unit_raw = &s[lt + 1..s.len() - 1];
                        let rewritten = self.rewrite_unit_expr(unit_raw, span);
                        if rewritten != unit_raw {
                            self.changed = true;
                        }
                        Expr::FloatLit(format!("{}<{rewritten}>", &s[..lt]))
                    } else {
                        Expr::FloatLit(s.clone())
                    }
                } else {
                    Expr::FloatLit(s.clone())
                }
            }
            Expr::StrLit(s) => Expr::StrLit(s.clone()),
            Expr::InterpStr(parts) => Expr::InterpStr(
                parts
                    .iter()
                    .map(|p| match p {
                        InterpPart::Literal(s) => InterpPart::Literal(s.clone()),
                        InterpPart::Expr(e) => {
                            InterpPart::Expr(self.rewrite_expr(*e, locals, tparams))
                        }
                    })
                    .collect(),
            ),
            Expr::CharLit(v, raw) => Expr::CharLit(*v, raw.clone()),
            Expr::BoolLit(b) => Expr::BoolLit(*b),
            Expr::NoneLit => Expr::NoneLit,
            Expr::Ident(sym) => {
                let name = self.src.arena.text.resolve(*sym);
                if locals.contains(name) || tparams.contains(name) {
                    Expr::Ident(self.intern(name))
                } else {
                    let resolved = self.resolve_unqualified(name, LookupContext::Value, span);
                    if resolved != name {
                        self.changed = true;
                    }
                    Expr::Ident(self.intern(&resolved))
                }
            }
            Expr::GenericInst { name, type_args } => {
                let raw_name = self.src.arena.text.resolve(*name);
                let resolved_name = if self.is_builtin_type(raw_name) {
                    raw_name.to_string()
                } else {
                    self.resolve_dotted_or_simple(raw_name, LookupContext::Value, span)
                };
                if resolved_name != raw_name {
                    self.changed = true;
                }
                let new_args = if resolved_name == "Channel" && type_args.len() == 2 {
                    vec![
                        self.rewrite_type_str(&type_args[0], tparams, span),
                        self.rewrite_channel_cap_str(&type_args[1], tparams, locals, span),
                    ]
                } else {
                    type_args
                        .iter()
                        .map(|a| self.rewrite_type_str(a, tparams, span))
                        .collect()
                };
                if new_args != *type_args {
                    self.changed = true;
                }
                Expr::GenericInst {
                    name: self.intern(&resolved_name),
                    type_args: new_args,
                }
            }
            Expr::Field { base, field } => {
                if let Some((segs, spans)) = flatten_field_chain(&self.src.arena, expr_id) {
                    if !locals.contains(&segs[0])
                        && !tparams.contains(&segs[0])
                        && !is_builtin_value_name(&segs[0])
                    {
                        for k in (1..segs.len()).rev() {
                            let prefix = segs[..k].join(".");
                            if self.is_qualifier_prefix(&prefix, &segs[k], k) {
                                if let Some(resolved) = self.resolve_qualified(
                                    &prefix,
                                    &segs[k],
                                    LookupContext::Value,
                                    spans[k],
                                ) {
                                    self.changed = true;
                                    let resolved_sym = self.intern(&resolved);
                                    let mut cur = self
                                        .dst_arena
                                        .alloc_expr(Expr::Ident(resolved_sym), spans[k]);
                                    for idx in (k + 1)..segs.len() {
                                        let fsym = self.intern(&segs[idx]);
                                        cur = self.dst_arena.alloc_expr(
                                            Expr::Field {
                                                base: cur,
                                                field: fsym,
                                            },
                                            spans[idx],
                                        );
                                    }
                                    return cur;
                                }
                            }
                        }
                        if self.index.multi_module {
                            let seg_refs: Vec<&str> = segs.iter().map(String::as_str).collect();
                            self.report_unimported_field_prefix(&seg_refs, spans[1]);
                        }
                    }
                }
                let new_base = self.rewrite_expr(*base, locals, tparams);
                let new_field = self.copy_sym(*field);
                Expr::Field {
                    base: new_base,
                    field: new_field,
                }
            }
            Expr::OptionalField { base, field } => Expr::OptionalField {
                base: self.rewrite_expr(*base, locals, tparams),
                field: self.copy_sym(*field),
            },
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => Expr::NumericConversion {
                receiver: self.rewrite_expr(*receiver, locals, tparams),
                method: self.copy_sym(*method),
                target: self.copy_sym(*target),
            },
            Expr::BitIndex { base, bit } => Expr::BitIndex {
                base: self.rewrite_expr(*base, locals, tparams),
                bit: self.rewrite_expr(*bit, locals, tparams),
            },
            Expr::BitSlice { base, hi, lo } => Expr::BitSlice {
                base: self.rewrite_expr(*base, locals, tparams),
                hi: self.rewrite_expr(*hi, locals, tparams),
                lo: self.rewrite_expr(*lo, locals, tparams),
            },
            Expr::Grouped(inner) => Expr::Grouped(self.rewrite_expr(*inner, locals, tparams)),
            Expr::Unary { op, rhs } => Expr::Unary {
                op: *op,
                rhs: self.rewrite_expr(*rhs, locals, tparams),
            },
            Expr::Binary { op, lhs, rhs } => {
                let new_lhs = self.rewrite_expr(*lhs, locals, tparams);
                let new_rhs = self.rewrite_expr(*rhs, locals, tparams);
                Expr::Binary {
                    op: *op,
                    lhs: new_lhs,
                    rhs: new_rhs,
                }
            }
            Expr::Call { callee, args } => {
                let is_column_arg_method = matches!(
                    self.src.arena.expr(*callee),
                    Expr::Field { field, .. }
                        if matches!(
                            self.src.arena.text.resolve(*field),
                            "ColumnSpan" | "Sum" | "Min" | "Max" | "Avg" | "Count"
                        )
                );
                let new_callee = self.rewrite_expr(*callee, locals, tparams);
                let new_args = args
                    .iter()
                    .enumerate()
                    .map(|(idx, &a)| {
                        match (
                            is_column_arg_method && idx == 0 && args.len() == 1,
                            self.src.arena.expr(a),
                        ) {
                            (true, Expr::Ident(sym)) => {
                                let arg_span = self.src.arena.expr_span(a);
                                let copied = self.copy_sym(*sym);
                                self.dst_arena.alloc_expr(Expr::Ident(copied), arg_span)
                            }
                            _ => self.rewrite_expr(a, locals, tparams),
                        }
                    })
                    .collect();
                Expr::Call {
                    callee: new_callee,
                    args: new_args,
                }
            }
            Expr::StructLit {
                ty_name,
                type_args,
                fields,
                has_default_rest,
            } => {
                let new_ty = ty_name.map(|s| {
                    let raw = self.src.arena.text.resolve(s);
                    let resolved = if tparams.contains(raw) {
                        raw.to_string()
                    } else {
                        self.resolve_dotted_or_simple(raw, LookupContext::Type, span)
                    };
                    if resolved != raw {
                        self.changed = true;
                    }
                    self.intern(&resolved)
                });
                let new_args = type_args
                    .iter()
                    .map(|a| self.rewrite_type_str(a, tparams, span))
                    .collect();
                let new_fields = fields
                    .iter()
                    .map(|&(f, v)| (self.copy_sym(f), self.rewrite_expr(v, locals, tparams)))
                    .collect();
                Expr::StructLit {
                    ty_name: new_ty,
                    type_args: new_args,
                    fields: new_fields,
                    has_default_rest: *has_default_rest,
                }
            }
            Expr::Switch { scrutinee, arms } => {
                let new_scrut = self.rewrite_expr(*scrutinee, locals, tparams);
                let new_arms = arms
                    .iter()
                    .map(|a| {
                        let mut arm_locals = locals.clone();
                        let pattern =
                            self.rewrite_switch_pattern(&a.pattern, &mut arm_locals, tparams);
                        let value = self.rewrite_expr(a.value, &mut arm_locals, tparams);
                        SwitchExprArm {
                            pattern,
                            value,
                            span: a.span,
                        }
                    })
                    .collect();
                Expr::Switch {
                    scrutinee: new_scrut,
                    arms: new_arms,
                }
            }
            Expr::Try(inner) => Expr::Try(self.rewrite_expr(*inner, locals, tparams)),
            Expr::Ref(inner) => Expr::Ref(self.rewrite_expr(*inner, locals, tparams)),
            Expr::Move(inner) => Expr::Move(self.rewrite_expr(*inner, locals, tparams)),
            Expr::OutVar(sym) => {
                let name = self.src.arena.text.resolve(*sym).to_string();
                locals.insert(name.clone());
                Expr::OutVar(self.intern(&name))
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let new_scrut = self.rewrite_expr(*scrutinee, locals, tparams);
                let new_bind = binding.map(|b| {
                    let name = self.src.arena.text.resolve(b).to_string();
                    locals.insert(name.clone());
                    self.intern(&name)
                });
                Expr::IsPattern {
                    scrutinee: new_scrut,
                    kind: *kind,
                    binding: new_bind,
                }
            }
            Expr::Query { source, stages } => {
                let new_src = self.rewrite_expr(*source, locals, tparams);
                let new_stages = stages
                    .iter()
                    .map(|st| {
                        let new_rhs = st
                            .rhs_region
                            .map(|rhs| self.rewrite_expr(rhs, locals, tparams));
                        let p_name = self.src.arena.text.resolve(st.lambda_param).to_string();
                        let new_param = self.intern(&p_name);
                        let mut stage_locals = locals.clone();
                        stage_locals.insert(p_name);
                        let new_second = st.second_param.map(|sp| {
                            let sp_name = self.src.arena.text.resolve(sp).to_string();
                            let interned = self.intern(&sp_name);
                            stage_locals.insert(sp_name);
                            interned
                        });
                        let new_body =
                            self.rewrite_expr(st.lambda_body, &mut stage_locals, tparams);
                        QueryStage {
                            op: st.op.clone(),
                            rhs_region: new_rhs,
                            lambda_param: new_param,
                            second_param: new_second,
                            lambda_body: new_body,
                            is_zero_arg: st.is_zero_arg,
                            span: st.span,
                        }
                    })
                    .collect();
                Expr::Query {
                    source: new_src,
                    stages: new_stages,
                }
            }
            Expr::Lambda { params, body } => {
                let mut lam_locals = locals.clone();
                let new_params = params
                    .iter()
                    .map(|lp| {
                        let new_ty = lp.ty.as_ref().map(|t| self.rewrite_type_ref(t, tparams));
                        let pname = self.src.arena.text.resolve(lp.name).to_string();
                        lam_locals.insert(pname.clone());
                        LambdaParam {
                            ty: new_ty,
                            name: self.intern(&pname),
                            span: lp.span,
                        }
                    })
                    .collect();
                let new_body = match body {
                    LambdaBody::Expr(e) => {
                        LambdaBody::Expr(self.rewrite_expr(*e, &mut lam_locals, tparams))
                    }
                    LambdaBody::Block(stmts) => {
                        LambdaBody::Block(self.rewrite_stmt_block(stmts, &mut lam_locals, tparams))
                    }
                };
                Expr::Lambda {
                    params: new_params,
                    body: new_body,
                }
            }
            Expr::OkVal(opt) => Expr::OkVal(opt.map(|e| self.rewrite_expr(e, locals, tparams))),
            Expr::ErrVal(e) => Expr::ErrVal(self.rewrite_expr(*e, locals, tparams)),
        };
        self.dst_arena.alloc_expr(mapped, span)
    }
}

fn collect_generic_param_names(params: &[GenericParam]) -> BTreeSet<String> {
    params.iter().map(|p| p.name().to_string()).collect()
}

fn flatten_field_chain(arena: &AstArena, expr_id: ExprId) -> Option<(Vec<String>, Vec<Span>)> {
    match arena.expr(expr_id) {
        Expr::Field { base, field } => {
            let (mut segs, mut spans) = flatten_field_chain(arena, *base)?;
            segs.push(arena.text.resolve(*field).to_string());
            spans.push(arena.expr_span(expr_id));
            Some((segs, spans))
        }
        Expr::Ident(sym) => Some((
            vec![arena.text.resolve(*sym).to_string()],
            vec![arena.expr_span(expr_id)],
        )),
        _ => None,
    }
}

fn collect_out_vars(expr_id: ExprId, arena: &AstArena, out: &mut Vec<String>) {
    match arena.expr(expr_id) {
        Expr::OutVar(sym) => out.push(arena.text.resolve(*sym).to_string()),
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        }
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        } => collect_out_vars(*inner, arena, out),
        Expr::Binary { lhs, rhs, .. } => {
            collect_out_vars(*lhs, arena, out);
            collect_out_vars(*rhs, arena, out);
        }
        Expr::Call { callee, args } => {
            collect_out_vars(*callee, arena, out);
            for &a in args {
                collect_out_vars(a, arena, out);
            }
        }
        _ => {}
    }
}

fn split_top_level_args(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut angle: u32 = 0;
    let mut paren: u32 = 0;
    for ch in raw.chars() {
        match ch {
            '<' => {
                angle += 1;
                cur.push(ch);
            }
            '>' => {
                angle = angle.saturating_sub(1);
                cur.push(ch);
            }
            '(' => {
                paren += 1;
                cur.push(ch);
            }
            ')' => {
                paren = paren.saturating_sub(1);
                cur.push(ch);
            }
            ',' if angle == 0 && paren == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    parts.push(t.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    parts
}

fn split_top_level_bang(raw: &str) -> Option<(&str, &str)> {
    let mut angle: u32 = 0;
    let mut paren: u32 = 0;
    for (i, ch) in raw.char_indices() {
        match ch {
            '<' => angle += 1,
            '>' => angle = angle.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '!' if angle == 0 && paren == 0 => {
                return Some((raw[..i].trim(), raw[i + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_front::ast::format_expr_canonical;
    use dekker_front::parser::parse_module;

    #[test]
    fn resolves_cross_module_migrate_preserving_imported_source_columns() {
        let base_src = r#"
namespace App.V1;

pub columns BaseCols {
    u64 UserId;
}

[Persistent]
pub region StoreV1[64] {
    include BaseCols;
    u32 Score;
}
"#;
        let mig_src = r#"
namespace App.V2;

using App.V1;

const u32 Score = 999;

[Persistent]
pub region StoreV2[64] {
    u64 UserId;
    u64 Points;
    u64 Bonus;
}

migrate region StoreV1 -> StoreV2 {
    keep UserId;
    transform Score -> Points = Score.ProvenTo<u64>() * 10;
    add Bonus = UserId + 1;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m1 = parse_module(base_src, &mut diags);
        let m2 = parse_module(mig_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("parse.dk"));

        let rewritten = resolve_package_visibility(&[(&m1, false), (&m2, false)], &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("vis.dk"));
        let mig_mod = &rewritten[1];
        assert_eq!(mig_mod.migrations.len(), 1);
        let mig = &mig_mod.migrations[0];
        assert_eq!(mig.from_region, "StoreV1");
        assert_eq!(mig.to_region, "StoreV2");
        // Verify source column identifiers `Score` and `UserId` were preserved unmangled
        // rather than colliding with `App.V2`'s private `const u32 Score`.
        let transform_expr = mig
            .clauses
            .iter()
            .find_map(|c| match c {
                MigrateClause::Transform { expr, .. } => Some(*expr),
                _ => None,
            })
            .expect("transform clause");
        let add_expr = mig
            .clauses
            .iter()
            .find_map(|c| match c {
                MigrateClause::Add { expr, .. } => Some(*expr),
                _ => None,
            })
            .expect("add clause");
        assert_eq!(
            format_expr_canonical(&mig_mod.arena, transform_expr),
            "Score.ProvenTo<u64>() * 10"
        );
        assert_eq!(
            format_expr_canonical(&mig_mod.arena, add_expr),
            "UserId + 1"
        );
    }

    #[test]
    fn resolves_cross_module_typed_contracts_loop_contracts_and_ghost_items() {
        let lib_src = r#"
namespace Spec.Lib;

pub const u64 Limit = 100;

pub columns GhostCols {
    ghost u64 Trace;
}

pub ghost u64 SpecMax(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

ghost u64 SecretSpec(u64 x) {
    return x;
}
"#;
        let app_src = r#"
namespace Spec.App;

using Spec.Lib;

region Ledger[16] {
    include Lib.GhostCols;
    u64 Val;
    ghost u64 LocalGhost;
}

pub u64 BoundedSum(u64 n)
    requires(n <= Lib.Limit => n < Lib.Limit + 1)
    ensures(result >= old(n) && result == Lib.SpecMax(result, 0))
    decreases(n) {
    ghost u64 seen = 0;
    u64 i = 0;
    while (i < n)
        invariant(i <= Lib.Limit)
        decreases(n - i) {
        ghost {
            seen += 1;
        }
        i += 1;
    }
    return i;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m_lib = parse_module(lib_src, &mut diags);
        let m_app = parse_module(app_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("parse.dk"));

        let rewritten = resolve_package_visibility(&[(&m_lib, false), (&m_app, false)], &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("vis.dk"));

        let lib_out = &rewritten[0];
        let app_out = &rewritten[1];

        assert!(lib_out.columns[0].columns[0].is_ghost);
        assert!(lib_out
            .functions
            .iter()
            .any(|f| f.name == "SpecMax" && f.is_ghost));
        assert!(app_out.regions[0].members.iter().any(|m| matches!(
            m,
            RegionMember::Column(c) if c.name == "LocalGhost" && c.is_ghost
        )));

        let bounded = app_out
            .functions
            .iter()
            .find(|f| f.name == "BoundedSum")
            .expect("BoundedSum fn");
        assert_eq!(bounded.contracts.len(), 3);
        assert!(bounded.contracts[0].expr.is_some());
        assert_eq!(
            bounded.contracts[0].expr_text,
            "n <= Limit => n < Limit + 1"
        );
        assert_eq!(
            format_expr_canonical(&app_out.arena, bounded.contracts[0].expr.unwrap()),
            "n <= Limit => n < Limit + 1"
        );
        assert_eq!(
            bounded.contracts[1].expr_text,
            "result >= old(n) && result == SpecMax(result, 0)"
        );
        assert_eq!(bounded.contracts[2].expr_text, "n");

        let FnBody::Block(stmts) = &bounded.body else {
            panic!("expected block body");
        };
        assert!(app_out.arena.ghost_stmts.contains(&stmts[0]));
        let while_id = stmts[2];
        let loop_cs = app_out
            .arena
            .loop_contracts
            .get(&while_id)
            .expect("rewritten loop contracts");
        assert_eq!(loop_cs.len(), 2);
        assert_eq!(loop_cs[0].expr_text, "i <= Limit");
        assert_eq!(
            format_expr_canonical(&app_out.arena, loop_cs[0].expr.unwrap()),
            "i <= Limit"
        );
        assert_eq!(loop_cs[1].expr_text, "n - i");
        let Stmt::While {
            body: while_body, ..
        } = app_out.arena.stmt(while_id)
        else {
            panic!("expected while stmt");
        };
        assert!(matches!(
            app_out.arena.stmt(while_body[0]),
            Stmt::GhostBlock(_)
        ));

        // Private ghost function referenced from a typed contract must be rejected with DK-E313.
        let bad_src = r#"
namespace Spec.Bad;

using Spec.Lib;

u64 BadCall(u64 n)
    requires(Lib.SecretSpec(n) > 0) {
    return n;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let m_bad = parse_module(bad_src, &mut bad_diags);
        let _ = resolve_package_visibility(&[(&m_lib, false), (&m_bad, false)], &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 for private ghost fn in typed contract:\n{}",
            bad_diags.to_human("bad.dk")
        );
    }

    #[test]
    fn classic_dk_user_struct_slice_resolves_across_modules_while_bck_keeps_builtin_slice() {
        let lib_src = r#"
namespace Coll.Lib;

pub struct Slice {
    u64 Len;
}

pub Slice MakeSlice(u64 len) {
    return Slice { Len = len };
}
"#;
        let app_src = r#"
namespace Coll.App;

using Coll.Lib;

pub u64 UseSlice(Slice s) {
    var local = MakeSlice(s.Len);
    return local.Len;
}
"#;
        let unimported_src = r#"
namespace Coll.Missing;

pub u64 BadUse(Slice s) {
    return s.Len;
}
"#;

        let mut diags = DiagnosticBag::new();
        let m_lib = parse_module(lib_src, &mut diags);
        let m_app = parse_module(app_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("parse.dk"));

        let resolved = resolve_package_visibility(&[(&m_lib, false), (&m_app, false)], &mut diags);
        assert!(
            !diags.has_errors(),
            "Classic `.dk` `pub struct Slice` must resolve cleanly via `using`:\n{}",
            diags.to_human("app.dk")
        );
        assert_eq!(resolved[0].structs[0].name, "Slice");
        assert_eq!(resolved[1].functions[0].params[0].ty.name, "Slice");

        // In Classic `.dk` WITHOUT `using Coll.Lib;`, `Slice` must NOT be treated as a `.bck`
        // prelude builtin — it must fail closed with `DK-E302` pointing to `Coll.Lib`!
        let mut bad_diags = DiagnosticBag::new();
        let m_unimported = parse_module(unimported_src, &mut bad_diags);
        let _ =
            resolve_package_visibility(&[(&m_lib, false), (&m_unimported, false)], &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E302"),
            "Classic `.dk` unimported `Slice` must not be swallowed as a `.bck` builtin:\n{}",
            bad_diags.to_human("missing.dk")
        );
    }
}

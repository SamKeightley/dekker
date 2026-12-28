#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::Span;

/// Interned symbol handle (precursor to Dekker's `TextId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymId(pub u32);

/// Arena handle for expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExprId(pub u32);

/// Arena handle for statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StmtId(pub u32);

/// Contiguous UTF-8 interned text slab mirroring Dekker's `Text` region.
#[derive(Debug, Default, Clone)]
pub struct TextInterner {
    bytes: Vec<u8>,
    offsets: Vec<u32>,
    lens: Vec<u32>,
    lookup: BTreeMap<String, SymId>,
}

impl TextInterner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, text: &str) -> SymId {
        if let Some(&id) = self.lookup.get(text) {
            return id;
        }
        let id = SymId(self.offsets.len() as u32);
        let offset = self.bytes.len() as u32;
        let len = text.len() as u32;
        self.bytes.extend_from_slice(text.as_bytes());
        self.offsets.push(offset);
        self.lens.push(len);
        self.lookup.insert(text.to_string(), id);
        id
    }

    pub fn resolve(&self, id: SymId) -> &str {
        let idx = id.0 as usize;
        let start = self.offsets[idx] as usize;
        let end = start + (self.lens[idx] as usize);
        std::str::from_utf8(&self.bytes[start..end]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }
}

/// Surface syntax dialect of a parsed Dekker compilation unit.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxStyle {
    /// Classic C-family Dekker syntax (`.dk`: `;`, `=`, `<T>`, prefix types, `[Attr]`).
    #[default]
    Classic,
    /// Clean C-Brace `k=1` `LL(1)` syntax (`.bck`: newlines, `:=`/`<-`, `[T]`, postfix types, `@Attr`).
    Clean,
}

/// Execution profile tier (`@profile(freestanding | systems | app | script)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecProfile {
    Freestanding,
    Systems,
    App,
    Script,
}

/// Binchkn ownership / mutability qualifier (`iso`, `mut`, `val`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipCap {
    Iso,
    Mut,
    Val,
}

/// Extended Binchkn type metadata stored cleanly in `AstArena` side-tables.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BckTypeMeta {
    pub cap: Option<OwnershipCap>,
    pub is_secret: bool,
    pub brand: Option<String>,
    pub state_tag: Option<String>,
    pub type_args: Vec<String>,
}

/// Extended parameter metadata for `.bck` functions (`iso`/`mut`/`val`, `@flag`, defaults).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BckParamMeta {
    pub type_meta: BckTypeMeta,
    pub is_named_flag: bool,
    pub default_init: Option<ExprId>,
}

/// Extended schema field metadata (`@since(N)`, defaults, type meta).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BckFieldMeta {
    pub type_meta: BckTypeMeta,
    pub default_init: Option<ExprId>,
    pub since_version: Option<u32>,
}

/// Extended schema declaration metadata (`schema ... pick [...]`, `invariant ...`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BckSchemaMeta {
    pub is_schema: bool,
    pub invariants: Vec<ContractClause>,
    pub pick_source: Option<(String, Vec<String>)>,
    pub field_meta: BTreeMap<String, BckFieldMeta>,
}

/// Extended function metadata (`using [...]`, `@G` brands, `@isr`, `@max_scratch`, `@tail`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BckFnMeta {
    pub type_params_raw: Vec<String>,
    pub brands: Vec<String>,
    pub using_caps: Vec<String>,
    pub is_tail: bool,
    pub isr_vector: Option<u32>,
    pub isr_max_stack: Option<u64>,
    pub max_scratch: Option<u64>,
}

/// Nominal typestate set (`state EscrowState { Created | Funded | Released }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateSetDecl {
    pub name: String,
    pub states: Vec<String>,
    pub span: Span,
}

/// Tagged arm of a value-level `variant` ADT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueVariantArm {
    pub name: String,
    pub fields: Vec<(String, TypeRef)>,
    pub span: Span,
}

/// Value-level tagged sum type (`variant ParseErr { Truncated(needed : usize, actual : usize) }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueVariantDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub arms: Vec<ValueVariantArm>,
    pub span: Span,
}

/// Algebraic effect / capability interface (`effect Name { fn ... }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub methods: Vec<InterfaceMethodSig>,
    pub span: Span,
}

/// Test/specification verification block (`verify name { ... check expr ... }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyBlockDecl {
    pub name: String,
    pub body: Vec<StmtId>,
    pub span: Span,
}

/// SoA arena storing AST expressions and statements in flat columns with separate span arrays.
#[derive(Debug, Default, Clone)]
pub struct AstArena {
    pub text: TextInterner,
    pub exprs: Vec<Expr>,
    pub expr_spans: Vec<Span>,
    pub stmts: Vec<Stmt>,
    pub stmt_spans: Vec<Span>,
    pub const_stmts: BTreeSet<StmtId>,
    pub comptime_if_stmts: BTreeSet<StmtId>,
    /// Typed `invariant(...)` / `decreases(...)` contracts attached to loop statements.
    pub loop_contracts: BTreeMap<StmtId, Vec<ContractClause>>,
    /// Statement IDs marked `ghost` (zero-runtime-cost verification declarations/mutations).
    pub ghost_stmts: BTreeSet<StmtId>,
    /// `.bck` typed synthesis hole expressions (`??`).
    pub hole_exprs: BTreeSet<ExprId>,
    /// `.bck` explicit `some(x)` / `Some(x)` wrapper expressions.
    pub some_exprs: BTreeSet<ExprId>,
    /// `.bck` literal unit suffixes (`0.0[s]`, `0[aud_cents]`, `0[ms]`).
    pub expr_unit_tags: BTreeMap<ExprId, String>,
    /// `.bck` generational link dereference expressions (`anchor ~> next`).
    pub link_deref_exprs: BTreeSet<ExprId>,
    /// `.bck` typestate morph expressions (`e@Funded(@balance ..., @fee)` -> `(source_expr, state)`).
    pub morph_exprs: BTreeMap<ExprId, (ExprId, String)>,
    /// `.bck` named/punned call argument labels (`@max_bytes 65536`, `@fee`).
    pub call_arg_labels: BTreeMap<ExprId, Vec<Option<String>>>,
    /// `.bck` subject-first pipe expressions (`|>`).
    pub pipe_exprs: BTreeSet<ExprId>,
    /// `.bck` try-pipe expressions (`?>`).
    pub pipe_try_exprs: BTreeSet<ExprId>,
    /// `.bck` `must cond else ...` guard statements.
    pub must_stmts: BTreeSet<StmtId>,
    /// `.bck` `when cond => ...` conditional statements.
    pub when_stmts: BTreeSet<StmtId>,
    /// `.bck` `fail expr` error-return statements.
    pub fail_stmts: BTreeSet<StmtId>,
    /// `.bck` `check expr` assertion statements inside `verify` blocks.
    pub check_stmts: BTreeSet<StmtId>,
    /// `.bck` `handle expr with Handler { ... }` statements.
    pub handle_stmts: BTreeMap<StmtId, (ExprId, String)>,
    /// `.bck` explicitly mutable local bindings (`let x : mut T := ...`).
    pub explicit_mut_locals: BTreeSet<StmtId>,
    /// `.bck` `match` variant payload destructuring: `(switch_stmt, arm_idx) -> (variant_name, bindings)`.
    pub switch_variant_bindings: BTreeMap<(StmtId, usize), (String, Vec<String>)>,
    /// `.bck` parameter metadata keyed by `(fn_name, param_index)`.
    pub bck_param_meta: BTreeMap<(String, usize), BckParamMeta>,
    /// `.bck` return type metadata keyed by `fn_name`.
    pub bck_ret_meta: BTreeMap<String, BckTypeMeta>,
    /// `.bck` local variable type metadata keyed by `StmtId`.
    pub bck_local_meta: BTreeMap<StmtId, BckTypeMeta>,
    /// `.bck` schema metadata keyed by schema/struct name.
    pub bck_schema_meta: BTreeMap<String, BckSchemaMeta>,
    /// `.bck` function metadata keyed by function name.
    pub bck_fn_meta: BTreeMap<String, BckFnMeta>,
    /// `.bck` type metadata keyed by `(span.start, span.end)` for lossless view/outline.
    pub bck_type_meta_by_span: BTreeMap<(u32, u32), BckTypeMeta>,
}

impl AstArena {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn alloc_expr(&mut self, expr: Expr, span: Span) -> ExprId {
        let id = ExprId(self.exprs.len() as u32);
        self.exprs.push(expr);
        self.expr_spans.push(span);
        id
    }

    pub fn alloc_stmt(&mut self, stmt: Stmt, span: Span) -> StmtId {
        let id = StmtId(self.stmts.len() as u32);
        self.stmts.push(stmt);
        self.stmt_spans.push(span);
        id
    }

    pub fn expr(&self, id: ExprId) -> &Expr {
        &self.exprs[id.0 as usize]
    }

    pub fn expr_span(&self, id: ExprId) -> Span {
        self.expr_spans[id.0 as usize]
    }

    pub fn stmt(&self, id: StmtId) -> &Stmt {
        &self.stmts[id.0 as usize]
    }

    pub fn stmt_span(&self, id: StmtId) -> Span {
        self.stmt_spans[id.0 as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrArg {
    pub key: Option<String>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub args: Vec<AttrArg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeRef {
    pub name: String,
    pub unit: Option<String>,
    pub optional: bool,
    pub refinement: Option<String>,
    pub error_ty: Option<Box<TypeRef>>,
    pub span: Span,
}

impl TypeRef {
    pub fn format_dekker(&self) -> String {
        let mut s = if self.name == "fn" {
            if let Some(sig) = &self.unit {
                format!("fn{sig}")
            } else {
                self.name.clone()
            }
        } else {
            let mut base = self.name.clone();
            if let Some(u) = &self.unit {
                base.push('<');
                base.push_str(u);
                base.push('>');
            }
            base
        };
        if self.optional {
            s.push('?');
        }
        if let Some(pred) = &self.refinement {
            s.push_str(" where ");
            s.push_str(pred);
        }
        if let Some(err) = &self.error_ty {
            s.push_str(" ! ");
            s.push_str(&err.format_dekker());
        }
        s
    }

    /// If this `TypeRef` represents a non-escaping callable type `fn(P1, P2) -> R`,
    /// returns `(param_type_strings, return_type_string)`.
    pub fn split_fn_sig(&self) -> Option<(Vec<String>, String)> {
        if self.name != "fn" {
            return None;
        }
        let sig = self.unit.as_deref()?.trim();
        let rest = sig.strip_prefix('(')?;
        let mut depth_paren: u32 = 1;
        let mut depth_angle: u32 = 0;
        let mut close_idx = None;
        for (i, ch) in rest.char_indices() {
            match ch {
                '(' => depth_paren += 1,
                ')' => {
                    depth_paren -= 1;
                    if depth_paren == 0 {
                        close_idx = Some(i);
                        break;
                    }
                }
                '<' => depth_angle += 1,
                '>' => depth_angle = depth_angle.saturating_sub(1),
                _ => {}
            }
        }
        let close = close_idx?;
        let params_raw = &rest[..close];
        let after = rest[close + 1..].trim();
        let ret_raw = after.strip_prefix("->")?.trim();
        let mut params = Vec::new();
        let mut cur = String::new();
        let mut p_depth: u32 = 0;
        let mut a_depth: u32 = 0;
        let mut in_where = false;
        let bytes = params_raw.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let ch = params_raw[i..].chars().next().unwrap();
            if p_depth == 0
                && a_depth == 0
                && params_raw[i..].starts_with("where")
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
                && bytes
                    .get(i + 5)
                    .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
            {
                in_where = true;
            }
            match ch {
                '(' => {
                    p_depth += 1;
                    cur.push(ch);
                }
                ')' => {
                    p_depth = p_depth.saturating_sub(1);
                    cur.push(ch);
                }
                '<' if !in_where => {
                    a_depth += 1;
                    cur.push(ch);
                }
                '>' if !in_where => {
                    a_depth = a_depth.saturating_sub(1);
                    cur.push(ch);
                }
                ',' if p_depth == 0 && a_depth == 0 => {
                    let t = cur.trim();
                    if !t.is_empty() {
                        params.push(t.to_string());
                    }
                    cur.clear();
                    in_where = false;
                }
                _ => cur.push(ch),
            }
            i += ch.len_utf8();
        }
        let t = cur.trim();
        if !t.is_empty() {
            params.push(t.to_string());
        }
        let _ = depth_angle;
        Some((params, ret_raw.to_string()))
    }

    /// If this `TypeRef` is a protocol-tagged affine handle `OwnedId<Region, Proto.State>`,
    /// returns `(region, proto, state)`. Handles qualified protocol names (`Mod.Proto.State`)
    /// and generic regions (`Ring<u32, 16>`).
    pub fn split_owned_protocol(&self) -> Option<(&str, &str, &str)> {
        if self.name != "OwnedId" {
            return None;
        }
        let inner = self.unit.as_deref()?;
        let mut depth = 0u32;
        let mut comma_idx = None;
        for (i, ch) in inner.char_indices() {
            match ch {
                '<' | '(' => depth += 1,
                '>' | ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    comma_idx = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let idx = comma_idx?;
        let region = inner[..idx].trim();
        let ps = inner[idx + 1..].trim();
        let (proto, state) = ps.rsplit_once('.')?;
        if region.is_empty() || proto.is_empty() || state.is_empty() {
            return None;
        }
        Some((region, proto.trim(), state.trim()))
    }

    /// If this `TypeRef` is an affine `OwnedRegion<Schema, Cap>` (or `OwnedRegion<Schema>`),
    /// returns `(schema_or_region, optional_cap_expr)`.
    pub fn split_owned_region(&self) -> Option<(&str, Option<&str>)> {
        if self.name != "OwnedRegion" {
            return None;
        }
        let inner = self.unit.as_deref()?.trim();
        if inner.is_empty() {
            return None;
        }
        let mut depth = 0u32;
        let mut comma_idx = None;
        for (i, ch) in inner.char_indices() {
            match ch {
                '<' | '(' => depth += 1,
                '>' | ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    comma_idx = Some(i);
                    break;
                }
                _ => {}
            }
        }
        if let Some(idx) = comma_idx {
            let schema = inner[..idx].trim();
            let cap = inner[idx + 1..].trim();
            if schema.is_empty() || cap.is_empty() {
                return None;
            }
            Some((schema, Some(cap)))
        } else {
            Some((inner, None))
        }
    }

    /// If this `TypeRef` is `Span<T>` or `ReadOnlySpan<T>`, returns `(is_readonly, elem_type_text)`.
    pub fn split_span_elem(&self) -> Option<(bool, &str)> {
        let readonly = match self.name.as_str() {
            "Span" => false,
            "ReadOnlySpan" => true,
            _ => return None,
        };
        let elem = self.unit.as_deref()?.trim();
        if elem.is_empty() {
            return None;
        }
        Some((readonly, elem))
    }

    /// If this `TypeRef` is `ChunkPool<R>`, `ChunkRange<R>`, or `SliceBuilder<R>`,
    /// returns `(kind_name, region_name)`.
    pub fn split_chunk_or_slice_region(&self) -> Option<(&str, &str)> {
        if !matches!(
            self.name.as_str(),
            "ChunkPool" | "ChunkRange" | "SliceBuilder"
        ) {
            return None;
        }
        let reg = self.unit.as_deref()?.trim();
        if reg.is_empty() {
            return None;
        }
        Some((self.name.as_str(), reg))
    }

    /// If this `TypeRef` is `Channel<OwnedId<Region>, Cap>` (without a protocol state comma
    /// inside `OwnedId<...>`), returns `(region_name, cap_expr)`.
    pub fn split_channel(&self) -> Option<(&str, &str)> {
        if self.name != "Channel" {
            return None;
        }
        let inner = self.unit.as_deref()?.trim();
        let mut depth = 0u32;
        let mut comma_idx = None;
        for (i, ch) in inner.char_indices() {
            match ch {
                '<' | '(' => depth += 1,
                '>' | ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    if comma_idx.is_some() {
                        return None;
                    }
                    comma_idx = Some(i);
                }
                _ => {}
            }
        }
        let idx = comma_idx?;
        let elem = inner[..idx].trim();
        let cap = inner[idx + 1..].trim();
        if cap.is_empty() {
            return None;
        }
        let rest = elem.strip_prefix("OwnedId")?.trim();
        if !rest.starts_with('<') || !rest.ends_with('>') {
            return None;
        }
        let reg_inner = rest[1..rest.len() - 1].trim();
        if reg_inner.is_empty() {
            return None;
        }
        let mut inner_depth = 0i32;
        for ch in reg_inner.chars() {
            match ch {
                '<' | '(' => inner_depth += 1,
                '>' | ')' => {
                    inner_depth -= 1;
                    if inner_depth < 0 {
                        return None;
                    }
                }
                ',' if inner_depth == 0 => return None,
                _ => {}
            }
        }
        if inner_depth != 0 {
            return None;
        }
        Some((reg_inner, cap))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitDecl {
    pub is_pub: bool,
    pub name: String,
    pub expr: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub base_ty: TypeRef,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstDecl {
    pub is_pub: bool,
    pub ty: TypeRef,
    pub name: String,
    pub init: ExprId,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariant {
    pub name: String,
    pub value: Option<i64>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub backing_ty: Option<String>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub attrs: Vec<Attr>,
    pub ty: TypeRef,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericParam {
    Type {
        name: String,
        span: Span,
    },
    Const {
        name: String,
        ty: Option<TypeRef>,
        span: Span,
    },
}

impl GenericParam {
    pub fn name(&self) -> &str {
        match self {
            Self::Type { name, .. } | Self::Const { name, .. } => name,
        }
    }

    pub fn format_dekker(&self) -> String {
        match self {
            Self::Type { name, .. } => name.clone(),
            Self::Const { name, ty: None, .. } => format!("const {name}"),
            Self::Const {
                name, ty: Some(ty), ..
            } => format!("const {} {name}", ty.format_dekker()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub is_wire: bool,
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatticeColSpec {
    pub kind: String,
    pub args: Vec<AttrArg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDecl {
    pub attrs: Vec<Attr>,
    pub lattice_spec: Option<LatticeColSpec>,
    pub is_ghost: bool,
    pub ty: TypeRef,
    pub name: String,
    pub derived_expr: Option<ExprId>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnsDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub columns: Vec<ColumnDecl>,
    pub span: Span,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionMember {
    Include { schema: String, span: Span },
    Column(ColumnDecl),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantCaseDecl {
    pub name: String,
    pub members: Vec<RegionMember>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub stages: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrateClause {
    Keep {
        col: String,
        span: Span,
    },
    Rename {
        from: String,
        to: String,
        span: Span,
    },
    Drop {
        col: String,
        span: Span,
    },
    Add {
        col: String,
        expr: ExprId,
        span: Span,
    },
    Transform {
        from: String,
        to: String,
        expr: ExprId,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub from_region: String,
    pub to_region: String,
    pub clauses: Vec<MigrateClause>,
    pub contracts: Vec<ContractClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub is_variant: bool,
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    pub capacity: u32,
    pub capacity_const: Option<String>,
    /// Optional M6 temporal phase binding: `region R[Cap] in PhaseName.StageName`.
    pub phase: Option<(String, String)>,
    pub members: Vec<RegionMember>,
    pub cases: Vec<VariantCaseDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceMethodSig {
    pub attrs: Vec<Attr>,
    pub ret_ty: TypeRef,
    pub name: String,
    pub params: Vec<ParamDecl>,
    pub effects: Vec<EffectClause>,
    pub contracts: Vec<ContractClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub methods: Vec<InterfaceMethodSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolTransition {
    pub event: String,
    pub target: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolStateDecl {
    pub attrs: Vec<Attr>,
    pub name: String,
    pub transitions: Vec<ProtocolTransition>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub states: Vec<ProtocolStateDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplementDecl {
    pub attrs: Vec<Attr>,
    pub interface_name: String,
    pub target_ty: String,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub params: Vec<ParamDecl>,
    pub steps: Vec<StmtId>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamMode {
    Default,
    In,
    Ref,
    Out,
    Move,
}

impl ParamMode {
    pub const fn as_prefix(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::In => "in ",
            Self::Ref => "ref ",
            Self::Out => "out ",
            Self::Move => "move ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDecl {
    pub mode: ParamMode,
    pub ty: TypeRef,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WherePred {
    pub param: String,
    pub is_has: bool,
    pub target: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectKind {
    Reads,
    Writes,
    MutatesLayout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectClause {
    pub kind: EffectKind,
    pub targets: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractKind {
    Requires,
    Ensures,
    Invariant,
    Decreases,
}

impl ContractKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
            Self::Decreases => "decreases",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractClause {
    pub kind: ContractKind,
    /// Primary typed AST expression parsed inside the contract (`None` only on parse error).
    pub expr: Option<ExprId>,
    /// Additional lexicographic tuple expressions for `decreases(a, b, ...)`.
    pub extra_exprs: Vec<ExprId>,
    /// Deterministic canonical Dekker expression text (for diagnostics, docs, and SMT comments).
    pub expr_text: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FnBody {
    Block(Vec<StmtId>),
    Todo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub is_ghost: bool,
    pub ret_ty: TypeRef,
    pub name: String,
    pub type_params: Vec<String>,
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<ParamDecl>,
    pub where_preds: Vec<WherePred>,
    pub effects: Vec<EffectClause>,
    pub contracts: Vec<ContractClause>,
    pub body: FnBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimVerify {
    pub kind: String,
    pub args: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimDecl {
    pub description: String,
    pub verifies: Vec<ClaimVerify>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    AddWrap,
    SubWrap,
    MulWrap,
    AddSat,
    SubSat,
    MulSat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Coalesce,
    /// Logical implication `lhs => rhs` inside specification contracts.
    Implies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternKind {
    Ok,
    Err,
    Some,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReduceOp {
    Add,
    Mul,
    Min,
    Max,
    BitAnd,
    BitOr,
}

impl ReduceOp {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Mul => "*",
            Self::Min => "min",
            Self::Max => "max",
            Self::BitAnd => "&",
            Self::BitOr => "|",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReduceClause {
    pub acc: SymId,
    pub op: ReduceOp,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryStage {
    pub op: String,
    pub rhs_region: Option<ExprId>,
    pub lambda_param: SymId,
    pub second_param: Option<SymId>,
    pub lambda_body: ExprId,
    pub is_zero_arg: bool,
    pub span: Span,
}

impl QueryStage {
    pub fn is_zero_arg(&self, _arena: &AstArena) -> bool {
        self.is_zero_arg
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchPattern {
    /// `case <expr>:`
    Expr(ExprId),
    /// `case ok:` or `case ok var v:`
    Ok(Option<SymId>),
    /// `case err:` or `case err var e:`
    Err(Option<SymId>),
    /// `case some:` or `case some var v:`
    Some(Option<SymId>),
    /// `case none:`
    None,
    /// `default:`
    Default,
}

impl SwitchPattern {
    pub fn binding(&self) -> Option<SymId> {
        match self {
            Self::Ok(b) | Self::Err(b) | Self::Some(b) => *b,
            Self::Expr(_) | Self::None | Self::Default => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchArm {
    pub pattern: SwitchPattern,
    pub body: Vec<StmtId>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchExprArm {
    pub pattern: SwitchPattern,
    pub value: ExprId,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpPart {
    Literal(String),
    Expr(ExprId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaParam {
    pub ty: Option<TypeRef>,
    pub name: SymId,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LambdaBody {
    Expr(ExprId),
    Block(Vec<StmtId>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    IntLit(String),
    FloatLit(String),
    StrLit(String),
    InterpStr(Vec<InterpPart>),
    CharLit(u8, String),
    BoolLit(bool),
    NoneLit,
    Ident(SymId),
    /// Generic instantiation in expression position (`Swap<u32, i32>` in `Swap<u32, i32>(p)`
    /// or `Ring<u32, 16>` in `Ring<u32, 16>.Init()`).
    GenericInst {
        name: SymId,
        type_args: Vec<String>,
    },
    Field {
        base: ExprId,
        field: SymId,
    },
    OptionalField {
        base: ExprId,
        field: SymId,
    },
    NumericConversion {
        receiver: ExprId,
        method: SymId,
        target: SymId,
    },
    BitIndex {
        base: ExprId,
        bit: ExprId,
    },
    BitSlice {
        base: ExprId,
        hi: ExprId,
        lo: ExprId,
    },
    Grouped(ExprId),
    Unary {
        op: UnaryOp,
        rhs: ExprId,
    },
    Binary {
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    },
    Call {
        callee: ExprId,
        args: Vec<ExprId>,
    },
    StructLit {
        ty_name: Option<SymId>,
        type_args: Vec<String>,
        fields: Vec<(SymId, ExprId)>,
        has_default_rest: bool,
    },
    Switch {
        scrutinee: ExprId,
        arms: Vec<SwitchExprArm>,
    },
    Try(ExprId),
    OutVar(SymId),
    Ref(ExprId),
    Move(ExprId),
    IsPattern {
        scrutinee: ExprId,
        kind: PatternKind,
        binding: Option<SymId>,
    },
    Query {
        source: ExprId,
        stages: Vec<QueryStage>,
    },
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
    },
    OkVal(Option<ExprId>),
    ErrVal(ExprId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    VarDecl {
        is_using: bool,
        ty: Option<TypeRef>,
        name: SymId,
        init: ExprId,
    },
    Assign {
        target: ExprId,
        op: AssignOp,
        value: ExprId,
    },
    ExprStmt(ExprId),
    If {
        cond: ExprId,
        then_body: Vec<StmtId>,
        else_body: Vec<StmtId>,
    },
    With {
        var: SymId,
        init: ExprId,
        body: Vec<StmtId>,
        else_body: Vec<StmtId>,
    },
    Switch {
        scrutinee: ExprId,
        arms: Vec<SwitchArm>,
    },
    While {
        cond: ExprId,
        body: Vec<StmtId>,
    },
    For {
        init: Option<StmtId>,
        cond: Option<ExprId>,
        step: Option<StmtId>,
        body: Vec<StmtId>,
    },
    ForRange {
        var: SymId,
        start: ExprId,
        end: ExprId,
        body: Vec<StmtId>,
    },
    Defer {
        body: Vec<StmtId>,
    },
    Break,
    Continue,
    Parallel(Vec<StmtId>),
    Foreach {
        parallel: bool,
        var: SymId,
        region_expr: ExprId,
        reductions: Vec<ReduceClause>,
        body: Vec<StmtId>,
    },
    /// Effect-driven columnar copy-on-write snapshot scope (`M4`): `snapshot (r) { ... }`.
    Snapshot {
        region_expr: ExprId,
        body: Vec<StmtId>,
    },
    /// Zero-runtime-cost verification-only block (`R046`): `ghost { ... }`.
    GhostBlock(Vec<StmtId>),
    Return(Option<ExprId>),
}

/// Parsed Dekker module (`.dk` or `.bck` compilation unit).
#[derive(Debug, Default, Clone)]
pub struct Module {
    pub syntax_style: SyntaxStyle,
    pub profile: Option<ExecProfile>,
    pub policy: Vec<AttrArg>,
    pub policy_span: Option<Span>,
    pub namespace: String,
    pub namespace_span: Option<Span>,
    pub exports: Vec<(String, Span)>,
    pub usings: Vec<(String, Option<String>, Span)>,
    pub units: Vec<UnitDecl>,
    pub type_aliases: Vec<TypeAliasDecl>,
    pub consts: Vec<ConstDecl>,
    pub states: Vec<StateSetDecl>,
    pub variants: Vec<ValueVariantDecl>,
    pub effects: Vec<EffectDecl>,
    pub enums: Vec<EnumDecl>,
    pub structs: Vec<StructDecl>,
    pub columns: Vec<ColumnsDecl>,
    pub interfaces: Vec<InterfaceDecl>,
    pub protocols: Vec<ProtocolDecl>,
    pub phases: Vec<PhaseDecl>,
    pub regions: Vec<RegionDecl>,
    pub implements: Vec<ImplementDecl>,
    pub functions: Vec<FnDecl>,
    pub lattices: Vec<FnDecl>,
    pub pipelines: Vec<PipelineDecl>,
    pub migrations: Vec<MigrateDecl>,
    pub claims: Vec<ClaimDecl>,
    pub verifies: Vec<VerifyBlockDecl>,
    pub top_stmts: Vec<StmtId>,
    pub arena: AstArena,
    pub visibility_resolved: bool,
}

/// Formats an AST expression into deterministic canonical Dekker source text.
/// Used to canonicalize refinement predicates stored on `TypeRef`.
pub fn format_expr_canonical(arena: &AstArena, id: ExprId) -> String {
    match arena.expr(id) {
        Expr::IntLit(s) | Expr::FloatLit(s) => s.clone(),
        Expr::StrLit(s) => {
            let mut esc = String::with_capacity(s.len() + 2);
            esc.push('"');
            for ch in s.chars() {
                match ch {
                    '\\' => esc.push_str("\\\\"),
                    '"' => esc.push_str("\\\""),
                    '\n' => esc.push_str("\\n"),
                    '\r' => esc.push_str("\\r"),
                    '\t' => esc.push_str("\\t"),
                    other => esc.push(other),
                }
            }
            esc.push('"');
            esc
        }
        Expr::CharLit(_, raw) => raw.clone(),
        Expr::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
        Expr::NoneLit => "none".to_string(),
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        Expr::GenericInst { name, type_args } => {
            format!("{}<{}>", arena.text.resolve(*name), type_args.join(", "))
        }
        Expr::Field { base, field } => {
            format!(
                "{}.{}",
                format_expr_canonical(arena, *base),
                arena.text.resolve(*field)
            )
        }
        Expr::OptionalField { base, field } => {
            format!(
                "{}?.{}",
                format_expr_canonical(arena, *base),
                arena.text.resolve(*field)
            )
        }
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => format!(
            "{}.{}<{}>()",
            format_expr_canonical(arena, *receiver),
            arena.text.resolve(*method),
            arena.text.resolve(*target)
        ),
        Expr::BitIndex { base, bit } => format!(
            "{}[{}]",
            format_expr_canonical(arena, *base),
            format_expr_canonical(arena, *bit)
        ),
        Expr::BitSlice { base, hi, lo } => format!(
            "{}[{}..{}]",
            format_expr_canonical(arena, *base),
            format_expr_canonical(arena, *hi),
            format_expr_canonical(arena, *lo)
        ),
        Expr::Grouped(inner) => format!("({})", format_expr_canonical(arena, *inner)),
        Expr::Unary { op, rhs } => {
            let sym = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            format!("{sym}{}", format_expr_canonical(arena, *rhs))
        }
        Expr::Binary { op, lhs, rhs } => {
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Rem => "%",
                BinaryOp::AddWrap => "+%",
                BinaryOp::SubWrap => "-%",
                BinaryOp::MulWrap => "*%",
                BinaryOp::AddSat => "+|",
                BinaryOp::SubSat => "-|",
                BinaryOp::MulSat => "*|",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::BitAnd => "&",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
                BinaryOp::Coalesce => "??",
                BinaryOp::Implies => "=>",
            };
            format!(
                "{} {sym} {}",
                format_expr_canonical(arena, *lhs),
                format_expr_canonical(arena, *rhs)
            )
        }
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => {
            let kstr = match kind {
                PatternKind::Ok => "ok",
                PatternKind::Err => "err",
                PatternKind::Some => "some",
            };
            match binding {
                Some(sym) => format!(
                    "{} is {kstr} var {}",
                    format_expr_canonical(arena, *scrutinee),
                    arena.text.resolve(*sym)
                ),
                None => format!("{} is {kstr}", format_expr_canonical(arena, *scrutinee)),
            }
        }
        Expr::Call { callee, args } => {
            let arg_s: Vec<String> = args
                .iter()
                .map(|&a| format_expr_canonical(arena, a))
                .collect();
            format!(
                "{}({})",
                format_expr_canonical(arena, *callee),
                arg_s.join(", ")
            )
        }
        Expr::Try(inner) => format!("{}?", format_expr_canonical(arena, *inner)),
        Expr::OutVar(sym) => format!("out var {}", arena.text.resolve(*sym)),
        Expr::Ref(inner) => format!("ref {}", format_expr_canonical(arena, *inner)),
        Expr::Move(inner) => format!("move {}", format_expr_canonical(arena, *inner)),
        Expr::Query { source, stages } => {
            let mut out = format!("query({})", format_expr_canonical(arena, *source));
            for st in stages {
                if st.is_zero_arg(arena) {
                    out.push_str(&format!(" |> {}()", st.op));
                } else {
                    let p1 = arena.text.resolve(st.lambda_param);
                    let lam = match st.second_param {
                        Some(p2) => format!(
                            "({}, {}) => {}",
                            p1,
                            arena.text.resolve(p2),
                            format_expr_canonical(arena, st.lambda_body)
                        ),
                        None => format!("{p1} => {}", format_expr_canonical(arena, st.lambda_body)),
                    };
                    if let Some(rhs) = st.rhs_region {
                        out.push_str(&format!(
                            " |> {}({}, {})",
                            st.op,
                            format_expr_canonical(arena, rhs),
                            lam
                        ));
                    } else {
                        out.push_str(&format!(" |> {}({})", st.op, lam));
                    }
                }
            }
            out
        }
        Expr::OkVal(Some(e)) => format!("ok {}", format_expr_canonical(arena, *e)),
        Expr::OkVal(None) => "ok".to_string(),
        Expr::ErrVal(e) => format!("err {}", format_expr_canonical(arena, *e)),
        _ => "<expr>".to_string(),
    }
}

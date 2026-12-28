#![forbid(unsafe_code)]

//! P2.9 Shard D (`dekker-dir`):
//! - `F14` Compile-Time Automatic Differentiation (`[Diff]` float columns & functions,
//!   `e.Grad<Col>`, `r.ZeroGrads()`, `Grad`, `GradBackward`)
//! - `F19` Static Tensor Regions (`[Shape(D0, D1, ...)]` & dimensional-unit-checked `einsum`)

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Checker, FnCtx, Ty, UnitDim};
use crate::comptime::ConstValue;
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{CallEdge, ColumnAccess, ColumnEffect, DirColumn, DirFn, DirPolicy, DirRegion};
use dekker_front::ast::{
    AssignOp, AstArena, Attr, BinaryOp, ColumnDecl, Expr, ExprId, FnBody, FnDecl, InterpPart,
    LambdaBody, Module, ParamMode, RegionDecl, RegionMember, Stmt, StmtId, SwitchPattern, TypeRef,
    UnaryOp,
};
use dekker_front::diag::{DiagnosticBag, Span};

/// Differentiable function lowering mode for an `F14` `[Diff]` function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoDiffFnKind {
    /// `[Diff] f64 Fn(f64 x, ...)` -> forward-mode dual helper `dk_grad_<Fn>(...)` (`dFn/dx0`).
    #[default]
    ScalarForward,
    /// `[Diff] void Kernel(RegionR r, ...)` -> reverse-mode adjoint sweep `dk_grad_bwd_<Kernel>(...)`.
    ColumnarReverse,
}

/// Shared DIR plan for an `F14` `[Diff]` differentiable function.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoDiffFnPlan {
    pub fn_name: String,
    pub adjoint_c_name: String,
    pub diff_region_params: Vec<(usize, String)>,
    pub diff_scalar_params: Vec<usize>,
    pub kind: AutoDiffFnKind,
    pub read_primal_cols: Vec<String>,
    pub read_grad_out_cols: Vec<String>,
    pub write_grad_in_cols: Vec<String>,
    pub out_primal_cols: Vec<String>,
    pub in_diff_primal_cols: Vec<String>,
}

/// Shared DIR plan for an `F19` statically verified `einsum` tensor contraction call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EinsumPlan {
    pub spec: String,
    pub input_regions: Vec<String>,
    pub output_region: Option<String>,
    pub contracted_dims: Vec<(char, u32)>,
    pub output_dims: Vec<(char, u32)>,
    pub elem_ty: Option<TypeRef>,
    pub input_cols: Vec<String>,
    pub output_col: Option<String>,
    pub input_shapes: Vec<Vec<u32>>,
    pub lhs_indices: Vec<Vec<char>>,
    pub rhs_indices: Vec<char>,
    pub dim_map: BTreeMap<char, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedEinsumSpec {
    canonical: String,
    lhs: Vec<Vec<char>>,
    rhs: Vec<char>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarBaseKind {
    Float { bits: u8 },
    Int { signed: bool, bits: u8 },
}

impl ScalarBaseKind {
    fn from_type_name(name: &str) -> Option<Self> {
        match name {
            "f64" => Some(Self::Float { bits: 64 }),
            "f32" => Some(Self::Float { bits: 32 }),
            "i64" => Some(Self::Int {
                signed: true,
                bits: 64,
            }),
            "i32" => Some(Self::Int {
                signed: true,
                bits: 32,
            }),
            "u64" => Some(Self::Int {
                signed: false,
                bits: 64,
            }),
            "u32" => Some(Self::Int {
                signed: false,
                bits: 32,
            }),
            _ => None,
        }
    }

    fn from_ty(ty: &Ty) -> Option<Self> {
        match ty {
            Ty::Float {
                bits: bits @ (32 | 64),
                ..
            } => Some(Self::Float { bits: *bits }),
            Ty::Int {
                signed,
                bits: bits @ (32 | 64),
            } => Some(Self::Int {
                signed: *signed,
                bits: *bits,
            }),
            _ => None,
        }
    }

    fn dekker_name(self) -> &'static str {
        match self {
            Self::Float { bits: 64 } => "f64",
            Self::Float { bits: 32 } => "f32",
            Self::Int {
                signed: true,
                bits: 64,
            } => "i64",
            Self::Int {
                signed: true,
                bits: 32,
            } => "i32",
            Self::Int {
                signed: false,
                bits: 64,
            } => "u64",
            Self::Int {
                signed: false,
                bits: 32,
            } => "u32",
            _ => "f64",
        }
    }
}

fn unwrap_module_type_ref(ty: &TypeRef, module: &Module) -> TypeRef {
    let mut cur = ty.clone();
    let mut seen = BTreeSet::new();
    while cur.unit.is_none() && cur.error_ty.is_none() {
        let Some(alias) = module.type_aliases.iter().find(|a| a.name == cur.name) else {
            break;
        };
        if !seen.insert(cur.name.clone()) {
            break;
        }
        let opt = cur.optional || alias.base_ty.optional;
        cur = alias.base_ty.clone();
        cur.optional = opt;
    }
    cur
}

fn is_plain_float_type_ref(ty: &TypeRef, module: &Module) -> Option<u8> {
    let resolved = unwrap_module_type_ref(ty, module);
    if resolved.optional || resolved.error_ty.is_some() {
        return None;
    }
    match resolved.name.as_str() {
        "f32" => Some(32),
        "f64" => Some(64),
        _ => None,
    }
}

fn parse_positive_u32_dim(raw: &str, const_values: &BTreeMap<String, ConstValue>) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(cv) = const_values.get(trimmed) {
        return match cv {
            ConstValue::Int(val) => u32::try_from(*val).ok().filter(|&v| v >= 1),
            ConstValue::Bool(_) => None,
        };
    }
    let clean = trimmed.replace('_', "");
    let parsed = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        u32::from_str_radix(bin, 2).ok()
    } else {
        clean.parse::<u32>().ok()
    };
    parsed.filter(|&v| v >= 1)
}

fn resolve_ast_region_capacity(
    ast_reg: &RegionDecl,
    const_values: &BTreeMap<String, ConstValue>,
) -> Option<u32> {
    if let Some(cname) = &ast_reg.capacity_const {
        match const_values.get(cname) {
            Some(ConstValue::Int(v)) => u32::try_from(*v).ok().filter(|&c| c >= 1),
            _ => None,
        }
    } else if ast_reg.capacity >= 1 {
        Some(ast_reg.capacity)
    } else {
        None
    }
}

fn parse_region_shape_attr(
    ast_reg: &RegionDecl,
    capacity: u32,
    const_values: &BTreeMap<String, ConstValue>,
) -> Result<Option<Vec<u32>>, (Span, String)> {
    let shape_attrs: Vec<&Attr> = ast_reg.attrs.iter().filter(|a| a.name == "Shape").collect();
    if shape_attrs.is_empty() {
        return Ok(None);
    }
    if shape_attrs.len() > 1 {
        return Err((
            shape_attrs[1].span,
            format!("duplicate `[Shape]` attribute on region `{}`", ast_reg.name),
        ));
    }
    let attr = shape_attrs[0];
    if !(1..=4).contains(&attr.args.len()) {
        return Err((
            attr.span,
            format!(
                "`[Shape(...)]` on region `{}` requires 1 to 4 dimensions, found {}",
                ast_reg.name,
                attr.args.len()
            ),
        ));
    }
    let mut dims = Vec::with_capacity(attr.args.len());
    for arg in &attr.args {
        if arg.key.is_some() {
            return Err((
                attr.span,
                format!(
                    "`[Shape(...)]` on region `{}` expects positional integer dimensions",
                    ast_reg.name
                ),
            ));
        }
        let Some(dim) = parse_positive_u32_dim(&arg.value, const_values) else {
            return Err((
                attr.span,
                format!(
                    "invalid `[Shape]` dimension `{}` on region `{}` (must be a positive integer literal or constant >= 1)",
                    arg.value, ast_reg.name
                ),
            ));
        };
        dims.push(dim);
    }
    let mut prod: u64 = 1;
    for &d in &dims {
        prod = prod.checked_mul(u64::from(d)).ok_or_else(|| {
            (
                attr.span,
                format!(
                    "`[Shape]` dimension product overflows u64 on region `{}`",
                    ast_reg.name
                ),
            )
        })?;
    }
    if capacity == 0 || prod != u64::from(capacity) {
        let dim_list: Vec<String> = dims.iter().map(u32::to_string).collect();
        return Err((
            attr.span,
            format!(
                "`[Shape({})]` product {} on region `{}` must equal region capacity {}",
                dim_list.join(", "),
                prod,
                ast_reg.name,
                capacity
            ),
        ));
    }
    Ok(Some(dims))
}

fn parse_einsum_spec(raw: &str) -> Result<ParsedEinsumSpec, String> {
    let Some((lhs_raw, rhs_raw)) = raw.split_once("->") else {
        return Err(format!(
            "invalid `einsum` spec `{raw}`: expected `lhs->rhs` (e.g. `\"ik,kj->ij\"` or `\"i,i->\"`)"
        ));
    };
    if rhs_raw.contains("->") {
        return Err(format!(
            "invalid `einsum` spec `{raw}`: multiple `->` arrows"
        ));
    }
    let lhs_parts: Vec<&str> = lhs_raw.split(',').map(str::trim).collect();
    if !(1..=3).contains(&lhs_parts.len()) {
        return Err(format!(
            "invalid `einsum` spec `{raw}`: expected 1 to 3 input index groups"
        ));
    }
    let mut lhs = Vec::with_capacity(lhs_parts.len());
    let mut all_lhs_chars = BTreeSet::new();
    for (idx, part) in lhs_parts.iter().enumerate() {
        if !(1..=4).contains(&part.len()) {
            return Err(format!(
                "invalid `einsum` spec `{raw}`: operand {} index string `{part}` must have rank 1..=4",
                idx + 1
            ));
        }
        if !part.chars().all(|c| c.is_ascii_lowercase()) {
            return Err(format!(
                "invalid `einsum` spec `{raw}`: index letters in `{part}` must be ASCII lowercase `'a'..='z'`"
            ));
        }
        let chars: Vec<char> = part.chars().collect();
        for &c in &chars {
            all_lhs_chars.insert(c);
        }
        lhs.push(chars);
    }
    let rhs_clean = rhs_raw.trim();
    if rhs_clean.len() > 4 {
        return Err(format!(
            "invalid `einsum` spec `{raw}`: output rank {} exceeds maximum rank 4",
            rhs_clean.len()
        ));
    }
    if !rhs_clean.chars().all(|c| c.is_ascii_lowercase()) {
        return Err(format!(
            "invalid `einsum` spec `{raw}`: output indices `{rhs_clean}` must be ASCII lowercase `'a'..='z'`"
        ));
    }
    let mut rhs = Vec::with_capacity(rhs_clean.len());
    let mut seen_rhs = BTreeSet::new();
    for ch in rhs_clean.chars() {
        if !all_lhs_chars.contains(&ch) {
            return Err(format!(
                "invalid `einsum` spec `{raw}`: output index `{ch}` does not appear in input indices"
            ));
        }
        if !seen_rhs.insert(ch) {
            return Err(format!(
                "invalid `einsum` spec `{raw}`: duplicate output index `{ch}` in `{rhs_clean}`"
            ));
        }
        rhs.push(ch);
    }
    let canonical = format!("{}->{}", lhs_parts.join(","), rhs_clean);
    Ok(ParsedEinsumSpec {
        canonical,
        lhs,
        rhs,
    })
}

fn find_ast_column_decl<'a>(
    module: &'a Module,
    region_name: &str,
    col_name: &str,
    from_schema: Option<&str>,
) -> Option<&'a ColumnDecl> {
    if let Some(sname) = from_schema {
        if let Some(schema) = module.columns.iter().find(|s| s.name == sname) {
            if let Some(c) = schema.columns.iter().find(|c| c.name == col_name) {
                return Some(c);
            }
        }
    }
    if let Some(reg) = module.regions.iter().find(|r| r.name == region_name) {
        for mem in &reg.members {
            match mem {
                RegionMember::Column(c) if c.name == col_name => return Some(c),
                RegionMember::Include { schema, .. } => {
                    if let Some(s) = module.columns.iter().find(|sc| sc.name == *schema) {
                        if let Some(c) = s.columns.iter().find(|c| c.name == col_name) {
                            return Some(c);
                        }
                    }
                }
                _ => {}
            }
        }
        for case in &reg.cases {
            for mem in &case.members {
                match mem {
                    RegionMember::Column(c) if c.name == col_name => return Some(c),
                    RegionMember::Include { schema, .. } => {
                        if let Some(s) = module.columns.iter().find(|sc| sc.name == *schema) {
                            if let Some(c) = s.columns.iter().find(|c| c.name == col_name) {
                                return Some(c);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(schema) = module.columns.iter().find(|s| s.name == region_name) {
        if let Some(c) = schema.columns.iter().find(|c| c.name == col_name) {
            return Some(c);
        }
    }
    None
}

fn unwrap_grouped_expr(mut expr_id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    expr_id
}

fn extract_ident_name(mut expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Ident(sym) = arena.expr(expr_id) {
        Some(arena.text.resolve(*sym))
    } else {
        None
    }
}

fn check_region_arg_mutable(
    checker: &mut Checker<'_>,
    ctx: &FnCtx<'_>,
    arg_expr: ExprId,
    region_name: &str,
    op_label: &str,
    span: Span,
) -> bool {
    if checker
        .regions
        .get(region_name)
        .is_some_and(|info| info.is_interned)
    {
        checker.err(
            "DK-E306",
            format!("cannot mutate `[Interned]` region `{region_name}` in `{op_label}`"),
            span,
        );
        return false;
    }
    if let Some(vname) = extract_ident_name(arg_expr, &checker.module.arena) {
        if let Some(local) = checker.lookup(ctx, vname) {
            if !local.mutable_region || matches!(local.mode, ParamMode::In) {
                checker.err_fix(
                    "DK-E306",
                    format!("cannot mutate read-only `in` region `{vname}` in `{op_label}`"),
                    span,
                    format!("`{vname}` is borrowed `in`; `{op_label}` requires a mutable region"),
                    format!("remove `in` from `{vname}`"),
                );
                return false;
            }
        }
    }
    true
}

fn int_lit_fits_bounds(module: &Module, expr_id: ExprId, signed: bool, bits: u8) -> bool {
    let e = unwrap_grouped_expr(expr_id, &module.arena);
    let (neg, inner) = match module.arena.expr(e) {
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => (true, unwrap_grouped_expr(*rhs, &module.arena)),
        _ => (false, e),
    };
    let Expr::IntLit(raw) = module.arena.expr(inner) else {
        return true;
    };
    let clean = raw.replace('_', "");
    let parsed = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        i128::from_str_radix(bin, 2).ok()
    } else {
        clean.parse::<i128>().ok()
    };
    let Some(mag) = parsed else {
        return false;
    };
    let value = if neg { -mag } else { mag };
    if signed {
        let bound = 1_i128 << (bits - 1);
        (-bound..bound).contains(&value)
    } else {
        value >= 0 && (value as u128) <= ((1_u128 << bits) - 1)
    }
}

fn types_compatible_for_call(
    expected: &Ty,
    found: &Ty,
    arg_expr: ExprId,
    module: &Module,
) -> Result<(), &'static str> {
    if matches!(expected, Ty::Unknown) || matches!(found, Ty::Unknown) || expected == found {
        return Ok(());
    }
    match (expected, found) {
        (Ty::Float { unit: eu, .. }, Ty::FloatLit { unit: fu }) => {
            if eu == fu {
                Ok(())
            } else {
                Err("DK-E312")
            }
        }
        (Ty::Float { bits: eb, unit: eu }, Ty::Float { bits: fb, unit: fu }) => {
            if eb != fb {
                Err("DK-E303")
            } else if eu != fu {
                Err("DK-E312")
            } else {
                Ok(())
            }
        }
        (Ty::Int { signed, bits }, Ty::IntLit) => {
            if int_lit_fits_bounds(module, arg_expr, *signed, *bits) {
                Ok(())
            } else {
                Err("DK-E303")
            }
        }
        (
            Ty::Id { region: er },
            Ty::ProvenId { region: fr }
            | Ty::OwnedId { region: fr }
            | Ty::OwnedProto { region: fr, .. },
        ) if er.is_empty() || fr.is_empty() || er == fr => Ok(()),
        (Ty::Optional(inner), other) => {
            if matches!(
                module
                    .arena
                    .expr(unwrap_grouped_expr(arg_expr, &module.arena)),
                Expr::NoneLit
            ) {
                Ok(())
            } else {
                types_compatible_for_call(inner, other, arg_expr, module)
            }
        }
        _ => Err("DK-E303"),
    }
}

fn check_grad_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    args: &[ExprId],
    span: Span,
) -> Ty {
    if args.len() < 2 {
        for &a in args.iter().skip(1) {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            "`Grad(Fn, x, ...)` requires a `[Diff]` scalar function and at least 1 argument"
                .to_string(),
            span,
        );
        return Ty::Unknown;
    }
    let fn_arg = unwrap_grouped_expr(args[0], &checker.module.arena);
    let Expr::Ident(fn_sym) = checker.module.arena.expr(fn_arg) else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            "first argument of `Grad(Fn, ...)` must be the name of a `[Diff]` function".to_string(),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    };
    let fn_name = checker.module.arena.text.resolve(*fn_sym).to_string();
    let Some(fn_decl) = checker
        .module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .cloned()
    else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E302",
            format!("unknown function `{fn_name}` in `Grad`"),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    };
    let Some(sig) = checker.functions.get(&fn_name).cloned() else {
        return Ty::Unknown;
    };
    if !super::has_attr(&fn_decl.attrs, "Diff") {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!("`Grad` target function `{fn_name}` must be marked `[Diff]`"),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    }
    let Ty::Float {
        bits,
        unit: ret_unit,
    } = &sig.ret
    else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!(
                "`Grad` requires a scalar `f32`/`f64`-returning `[Diff]` function, but `{fn_name}` returns `{}` (use `GradBackward` for `void` region kernels)",
                sig.ret.display()
            ),
            span,
        );
        return Ty::Unknown;
    };
    if sig.params.is_empty() || !matches!(sig.params[0].1, Ty::Float { .. }) {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!(
                "`Grad` target `{fn_name}` must take an `f32` or `f64` first parameter to differentiate"
            ),
            span,
        );
        return Ty::Unknown;
    }
    let x0_unit = sig.params[0]
        .1
        .float_unit()
        .cloned()
        .unwrap_or_else(UnitDim::dimensionless);
    let out_unit = ret_unit
        .div(&x0_unit)
        .unwrap_or_else(UnitDim::dimensionless);
    let ret_ty = Ty::Float {
        bits: *bits,
        unit: out_unit,
    };

    let call_args = &args[1..];
    if call_args.len() != sig.params.len() {
        for &a in call_args {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E304",
            format!(
                "`Grad({fn_name}, ...)` expects {} value argument(s), found {}",
                sig.params.len(),
                call_args.len()
            ),
            span,
        );
        return ret_ty;
    }
    for (i, &arg_eid) in call_args.iter().enumerate() {
        let exp_ty = &sig.params[i].1;
        let found_ty = checker.check_expr_expected(ctx, arg_eid, Some(exp_ty));
        if let Err(code) = types_compatible_for_call(exp_ty, &found_ty, arg_eid, checker.module) {
            checker.err(
                code,
                format!(
                    "argument {} (`{}`) of `Grad({fn_name}, ...)` expects `{}`, found `{}`",
                    i + 1,
                    sig.params[i].0,
                    exp_ty.display(),
                    found_ty.display()
                ),
                checker.module.arena.expr_span(arg_eid),
            );
        }
    }
    ret_ty
}

fn check_grad_backward_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    args: &[ExprId],
    span: Span,
) -> Ty {
    if args.len() < 2 {
        for &a in args.iter().skip(1) {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            "`GradBackward(Kernel, r, ...)` requires a `[Diff]` region kernel and a mutable region argument"
                .to_string(),
            span,
        );
        return Ty::Unknown;
    }
    let fn_arg = unwrap_grouped_expr(args[0], &checker.module.arena);
    let Expr::Ident(fn_sym) = checker.module.arena.expr(fn_arg) else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            "first argument of `GradBackward(Kernel, ...)` must be the name of a `[Diff]` kernel"
                .to_string(),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    };
    let fn_name = checker.module.arena.text.resolve(*fn_sym).to_string();
    let Some(fn_decl) = checker
        .module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .cloned()
    else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E302",
            format!("unknown function `{fn_name}` in `GradBackward`"),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    };
    let Some(sig) = checker.functions.get(&fn_name).cloned() else {
        return Ty::Unknown;
    };
    if !super::has_attr(&fn_decl.attrs, "Diff") {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!("`GradBackward` target kernel `{fn_name}` must be marked `[Diff]`"),
            checker.module.arena.expr_span(args[0]),
        );
        return Ty::Unknown;
    }
    let Some((_, Ty::Region(expected_region), _)) = sig.params.first().cloned() else {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!(
                "`GradBackward` requires a `void` `[Diff]` kernel whose first parameter is a region, found `{fn_name}`"
            ),
            span,
        );
        return Ty::Unknown;
    };
    if !matches!(sig.ret, Ty::Void) {
        for &a in &args[1..] {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E325",
            format!(
                "`GradBackward` requires a `void` `[Diff]` kernel, but `{fn_name}` returns `{}`",
                sig.ret.display()
            ),
            span,
        );
        return Ty::Unknown;
    }

    let call_args = &args[1..];
    if call_args.len() != sig.params.len() {
        for &a in call_args {
            checker.check_expr(ctx, a);
        }
        checker.err(
            "DK-E304",
            format!(
                "`GradBackward({fn_name}, ...)` expects {} argument(s) after `{fn_name}`, found {}",
                sig.params.len(),
                call_args.len()
            ),
            span,
        );
        return Ty::Void;
    }
    for (i, &arg_eid) in call_args.iter().enumerate() {
        let exp_ty = &sig.params[i].1;
        let found_ty = checker.check_expr_expected(ctx, arg_eid, Some(exp_ty));
        if let Err(code) = types_compatible_for_call(exp_ty, &found_ty, arg_eid, checker.module) {
            checker.err(
                code,
                format!(
                    "argument {} (`{}`) of `GradBackward({fn_name}, ...)` expects `{}`, found `{}`",
                    i + 1,
                    sig.params[i].0,
                    exp_ty.display(),
                    found_ty.display()
                ),
                checker.module.arena.expr_span(arg_eid),
            );
        }
    }
    check_region_arg_mutable(
        checker,
        ctx,
        call_args[0],
        &expected_region,
        "GradBackward",
        checker.module.arena.expr_span(call_args[0]),
    );
    Ty::Void
}

struct TensorOperandCheckInfo {
    region_name: String,
    col_name: String,
    base_kind: ScalarBaseKind,
    unit: UnitDim,
    shape: Vec<u32>,
}

fn inspect_tensor_operand_in_checker(
    checker: &mut Checker<'_>,
    region_name: &str,
    arg_span: Span,
) -> Option<TensorOperandCheckInfo> {
    let Some(info) = checker.regions.get(region_name) else {
        checker.err(
            "DK-E325",
            format!("`einsum` operand `{region_name}` is not a declared tensor region"),
            arg_span,
        );
        return None;
    };
    if info.is_variant {
        checker.err(
            "DK-E325",
            format!("`einsum` does not accept `variant region` `{region_name}`"),
            arg_span,
        );
        return None;
    }
    if info.physical_columns.len() != 1 {
        checker.err(
            "DK-E325",
            format!(
                "`einsum` tensor region `{region_name}` must declare exactly 1 physical numeric column, found {}",
                info.physical_columns.len()
            ),
            arg_span,
        );
        return None;
    }
    let (col_name, col_ty) = info.physical_columns[0].clone();
    if info.non_span_columns.contains(&col_name) || info.tmr_columns.contains(&col_name) {
        checker.err(
            "DK-E325",
            format!(
                "`einsum` tensor column `{region_name}.{col_name}` must be a flat physical numeric column (not packed, compressed, fused, AoSoA, or `[Tmr]`)"
            ),
            arg_span,
        );
        return None;
    }
    let Some(base_kind) = ScalarBaseKind::from_ty(&col_ty) else {
        checker.err(
            "DK-E325",
            format!(
                "`einsum` tensor column `{region_name}.{col_name}` must have numeric type `f64`, `f32`, `i64`, `i32`, `u64`, or `u32`, found `{}`",
                col_ty.display()
            ),
            arg_span,
        );
        return None;
    };
    let unit = col_ty
        .float_unit()
        .cloned()
        .unwrap_or_else(UnitDim::dimensionless);

    let ast_reg = checker
        .module
        .regions
        .iter()
        .find(|r| r.name == region_name)?;
    if super::has_attr(&ast_reg.attrs, "Mte") {
        checker.err(
            "DK-E325",
            format!("`einsum` does not accept `[Mte]` memory-tagged region `{region_name}`"),
            arg_span,
        );
        return None;
    }
    let capacity = resolve_ast_region_capacity(ast_reg, &checker.const_values)?;
    let shape = match parse_region_shape_attr(ast_reg, capacity, &checker.const_values) {
        Ok(Some(dims)) => dims,
        Ok(None) => vec![capacity],
        Err(_) => {
            // `apply_region_diff_and_shape_attrs` reports the invalid `[Shape]` declaration error.
            return None;
        }
    };
    Some(TensorOperandCheckInfo {
        region_name: region_name.to_string(),
        col_name,
        base_kind,
        unit,
        shape,
    })
}

fn check_einsum_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    args: &[ExprId],
    span: Span,
) -> Ty {
    if args.is_empty() {
        checker.err(
            "DK-E325",
            "`einsum(\"spec\", ...)` requires an Einstein index specification string literal"
                .to_string(),
            span,
        );
        return Ty::Unknown;
    }
    let spec_expr = unwrap_grouped_expr(args[0], &checker.module.arena);
    let spec_span = checker.module.arena.expr_span(args[0]);
    let spec_raw = match checker.module.arena.expr(spec_expr) {
        Expr::StrLit(s) => s.clone(),
        _ => {
            for &a in args {
                checker.check_expr(ctx, a);
            }
            checker.err(
                "DK-E325",
                "first argument of `einsum` must be a string literal `\"lhs->rhs\"`".to_string(),
                spec_span,
            );
            return Ty::Unknown;
        }
    };
    checker.record_expr_type(args[0], &Ty::Str);

    let mut reg_args: Vec<(ExprId, Ty)> = Vec::with_capacity(args.len().saturating_sub(1));
    for &arg_eid in &args[1..] {
        let ty = checker.check_expr(ctx, arg_eid);
        reg_args.push((arg_eid, ty));
    }

    let parsed = match parse_einsum_spec(&spec_raw) {
        Ok(p) => p,
        Err(msg) => {
            checker.err("DK-E325", msg, spec_span);
            return Ty::Unknown;
        }
    };

    let expected_regions = if parsed.rhs.is_empty() {
        parsed.lhs.len()
    } else {
        parsed.lhs.len() + 1
    };
    if reg_args.len() != expected_regions {
        checker.err(
            "DK-E325",
            format!(
                "`einsum(\"{spec_raw}\", ...)` expects {expected_regions} tensor region argument(s), found {}",
                reg_args.len()
            ),
            span,
        );
        return Ty::Unknown;
    }

    let mut operand_infos = Vec::with_capacity(reg_args.len());
    for &(arg_eid, ref arg_ty) in &reg_args {
        let arg_span = checker.module.arena.expr_span(arg_eid);
        let Ty::Region(ref rname) = arg_ty else {
            if !matches!(arg_ty, Ty::Unknown) {
                checker.err(
                    "DK-E325",
                    format!(
                        "`einsum` operand must be a tensor region, found `{}`",
                        arg_ty.display()
                    ),
                    arg_span,
                );
            }
            return Ty::Unknown;
        };
        let Some(op_info) = inspect_tensor_operand_in_checker(checker, rname, arg_span) else {
            return Ty::Unknown;
        };
        operand_infos.push((arg_eid, op_info));
    }

    let num_inputs = parsed.lhs.len();
    if !parsed.rhs.is_empty() {
        if ctx.in_ghost || ctx.contract_mode != crate::check::ContractMode::None {
            let context = if ctx.contract_mode != crate::check::ContractMode::None {
                "specification contracts"
            } else {
                "`ghost` code"
            };
            checker.err(
                "DK-E326",
                format!(
                    "mutating `einsum(\"{spec_raw}\", ...)` writing an output tensor region is forbidden inside {context}"
                ),
                span,
            );
            return Ty::Unknown;
        }
        let (out_eid, ref out_info) = operand_infos[num_inputs];
        let out_span = checker.module.arena.expr_span(out_eid);
        if !check_region_arg_mutable(
            checker,
            ctx,
            out_eid,
            &out_info.region_name,
            "einsum",
            out_span,
        ) {
            return Ty::Unknown;
        }
        if let Some(out_var) = extract_ident_name(out_eid, &checker.module.arena) {
            for &(in_eid, _) in &operand_infos[..num_inputs] {
                if extract_ident_name(in_eid, &checker.module.arena) == Some(out_var) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`einsum` mutable output region `{out_var}` cannot alias an input operand"
                        ),
                        out_span,
                    );
                    return Ty::Unknown;
                }
            }
        }
    }

    let first_kind = operand_infos[0].1.base_kind;
    for &(arg_eid, ref op_info) in &operand_infos[1..] {
        if op_info.base_kind != first_kind {
            checker.err(
                "DK-E325",
                format!(
                    "`einsum` operand `{}` has base element type `{}`, expected `{}`",
                    op_info.region_name,
                    op_info.base_kind.dekker_name(),
                    first_kind.dekker_name()
                ),
                checker.module.arena.expr_span(arg_eid),
            );
            return Ty::Unknown;
        }
    }

    let mut dim_map: BTreeMap<char, u32> = BTreeMap::new();
    for (k, idx_chars) in parsed.lhs.iter().enumerate() {
        let (arg_eid, ref op_info) = operand_infos[k];
        let arg_span = checker.module.arena.expr_span(arg_eid);
        if op_info.shape.len() != idx_chars.len() {
            let idx_str: String = idx_chars.iter().collect();
            checker.err(
                "DK-E325",
                format!(
                    "`einsum` input {} (`{}`) has rank {} (shape {:?}), but index spec `{idx_str}` has rank {}",
                    k + 1,
                    op_info.region_name,
                    op_info.shape.len(),
                    op_info.shape,
                    idx_chars.len()
                ),
                arg_span,
            );
            return Ty::Unknown;
        }
        for (axis, &ch) in idx_chars.iter().enumerate() {
            let dim = op_info.shape[axis];
            if let Some(&prev) = dim_map.get(&ch) {
                if prev != dim {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`einsum` contracted/repeated index `{ch}` dimension mismatch: expected {prev}, found {dim} on `{}`",
                            op_info.region_name
                        ),
                        arg_span,
                    );
                    return Ty::Unknown;
                }
            } else {
                dim_map.insert(ch, dim);
            }
        }
    }

    if !parsed.rhs.is_empty() {
        let (out_eid, ref out_info) = operand_infos[num_inputs];
        let expected_out_shape: Vec<u32> = parsed.rhs.iter().map(|c| dim_map[c]).collect();
        if out_info.shape != expected_out_shape {
            checker.err(
                "DK-E325",
                format!(
                    "`einsum` output `{}` shape {:?} does not match contracted shape {:?}",
                    out_info.region_name, out_info.shape, expected_out_shape
                ),
                checker.module.arena.expr_span(out_eid),
            );
            return Ty::Unknown;
        }
    }

    let mut required_unit = UnitDim::dimensionless();
    for (_, in_info) in &operand_infos[..num_inputs] {
        let Some(prod_unit) = required_unit.mul(&in_info.unit) else {
            checker.err(
                "DK-E312",
                "einsum physical unit exponent overflow".to_string(),
                span,
            );
            return Ty::Unknown;
        };
        required_unit = prod_unit;
    }

    if !parsed.rhs.is_empty() {
        let (out_eid, ref out_info) = operand_infos[num_inputs];
        if out_info.unit != required_unit {
            checker.err(
                "DK-E312",
                format!(
                    "einsum physical unit mismatch: output `{}.{}` has unit `{}`, expected `{}`",
                    out_info.region_name,
                    out_info.col_name,
                    out_info.unit.display(),
                    required_unit.display()
                ),
                checker.module.arena.expr_span(out_eid),
            );
            return Ty::Unknown;
        }
        Ty::Void
    } else {
        match first_kind {
            ScalarBaseKind::Float { bits } => Ty::Float {
                bits,
                unit: required_unit,
            },
            ScalarBaseKind::Int { signed, bits } => Ty::Int { signed, bits },
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_check_builtin_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    _call_expr_id: ExprId,
    callee_name: &str,
    args: &[ExprId],
    _expected: Option<&Ty>,
    span: Span,
) -> Option<Ty> {
    match callee_name {
        "Grad" => Some(check_grad_call(checker, ctx, args, span)),
        "GradBackward" => Some(check_grad_backward_call(checker, ctx, args, span)),
        "einsum" => Some(check_einsum_call(checker, ctx, args, span)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_check_region_method(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    base: ExprId,
    _recv: &Ty,
    region: &str,
    method: &str,
    args: &[(ExprId, Ty)],
    span: Span,
) -> Option<Ty> {
    if method != "ZeroGrads" {
        return None;
    }
    if !args.is_empty() {
        checker.err(
            "DK-E304",
            format!(
                "method `{region}.ZeroGrads` expects 0 arguments, found {}",
                args.len()
            ),
            span,
        );
        return Some(Ty::Void);
    }
    check_region_arg_mutable(checker, ctx, base, region, "ZeroGrads", span);
    Some(Ty::Void)
}

pub(crate) fn try_check_cursor_grad_field(
    checker: &mut Checker<'_>,
    region: &str,
    field: &str,
    _span: Span,
) -> Option<Ty> {
    let primal = field.strip_prefix("Grad")?;
    if primal.is_empty() {
        return None;
    }
    let col_decl = find_ast_column_decl(checker.module, region, primal, None)?;
    if !super::has_attr(&col_decl.attrs, "Diff") {
        return None;
    }
    let has_disallowed_layout = col_decl.derived_expr.is_some()
        || col_decl.is_ghost
        || col_decl.attrs.iter().any(|a| {
            matches!(
                a.name.as_str(),
                "BitPacked" | "PackedBits" | "Compressed" | "FuseBits"
            )
        });
    if has_disallowed_layout {
        return Some(Ty::Unknown);
    }
    let primal_ty = checker
        .regions
        .get(region)
        .and_then(|r| r.columns.get(primal))
        .or_else(|| checker.schemas.get(region).and_then(|s| s.get(primal)));
    match primal_ty {
        Some(Ty::Float {
            bits: bits @ (32 | 64),
            ..
        }) => Some(Ty::Float {
            bits: *bits,
            unit: UnitDim::dimensionless(),
        }),
        _ => Some(Ty::Unknown),
    }
}

pub fn apply_region_diff_and_shape_attrs(
    module: &Module,
    const_values: &BTreeMap<String, ConstValue>,
    regions: &mut [DirRegion],
    diags: &mut DiagnosticBag,
) {
    // Also reject `[Diff]` on columns inside standalone `columns` schemas that are never included
    // in a region if their type/attrs are invalid, while avoiding duplicate errors for included schemas.
    let mut included_schema_names = BTreeSet::new();
    for dir_reg in regions.iter() {
        for s in &dir_reg.included_schemas {
            included_schema_names.insert(s.clone());
        }
    }
    for schema in &module.columns {
        if included_schema_names.contains(&schema.name) {
            continue;
        }
        for col in &schema.columns {
            if super::has_attr(&col.attrs, "Diff") {
                let float_bits = is_plain_float_type_ref(&col.ty, module);
                let bad_layout = col.derived_expr.is_some()
                    || col.is_ghost
                    || col.attrs.iter().any(|a| {
                        matches!(
                            a.name.as_str(),
                            "BitPacked" | "PackedBits" | "Compressed" | "FuseBits"
                        )
                    });
                if float_bits.is_none() || bad_layout {
                    diags.error(
                        "DK-E325",
                        "autodiff",
                        format!(
                            "`[Diff]` column `{}.{}` must be a stored physical `f32` or `f64` column (not `derived`, `[BitPacked]`, or `[Compressed]`)",
                            schema.name, col.name
                        ),
                        col.span,
                    );
                }
            }
        }
    }

    for dir_reg in regions.iter_mut() {
        if let Some(ast_reg) = module.regions.iter().find(|r| r.name == dir_reg.name) {
            match parse_region_shape_attr(ast_reg, dir_reg.capacity, const_values) {
                Ok(Some(dims)) => {
                    dir_reg.tensor_shape = Some(dims);
                }
                Ok(None) => {}
                Err((span, msg)) => {
                    diags.error("DK-E325", "tensor", msg, span);
                }
            }
        }

        let orig_len = dir_reg.columns.len();
        for c_idx in 0..orig_len {
            if !dir_reg.columns[c_idx].is_diff {
                continue;
            }
            let col_name = dir_reg.columns[c_idx].name.clone();
            let from_schema = dir_reg.columns[c_idx].from_schema.clone();
            let ast_col =
                find_ast_column_decl(module, &dir_reg.name, &col_name, from_schema.as_deref());
            let col_span = ast_col.map_or(dir_reg.columns[c_idx].ty.span, |c| c.span);

            if let Some(ac) = ast_col {
                if let Some(diff_attr) = ac.attrs.iter().find(|a| a.name == "Diff") {
                    if !diff_attr.args.is_empty() {
                        dir_reg.columns[c_idx].is_diff = false;
                        diags.error(
                            "DK-E325",
                            "autodiff",
                            format!(
                                "`[Diff]` on column `{}.{}` does not accept arguments",
                                dir_reg.name, col_name
                            ),
                            diff_attr.span,
                        );
                        continue;
                    }
                }
            }

            let float_bits = is_plain_float_type_ref(&dir_reg.columns[c_idx].ty, module);
            let bad_layout = dir_reg.columns[c_idx].is_virtual()
                || dir_reg.columns[c_idx].is_bitpacked
                || dir_reg.columns[c_idx].packed_bits.is_some()
                || dir_reg.columns[c_idx].compress_mode.is_some()
                || dir_reg.columns[c_idx].fuse_group.is_some();
            let Some(bits) = float_bits.filter(|_| !bad_layout) else {
                dir_reg.columns[c_idx].is_diff = false;
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` column `{}.{}` must be a stored physical `f32` or `f64` column (not `derived`, `[BitPacked]`, or `[Compressed]`)",
                        dir_reg.name, col_name
                    ),
                    col_span,
                );
                continue;
            };

            let grad_name = format!("Grad{col_name}");
            if dir_reg
                .columns
                .iter()
                .any(|existing| existing.name == grad_name)
            {
                dir_reg.columns[c_idx].is_diff = false;
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` column `{}.{}` synthesizes adjoint column `{}`, which collides with an existing column on `{}`",
                        dir_reg.name, col_name, grad_name, dir_reg.name
                    ),
                    col_span,
                );
                continue;
            }

            let max_col_phys = dir_reg
                .columns
                .iter()
                .filter_map(|c| c.physical_index)
                .map(|i| i + 1)
                .max()
                .unwrap_or(0);
            let max_fuse_phys = dir_reg
                .fused_word_groups
                .iter()
                .map(|g| g.phys_col_idx + 1)
                .max()
                .unwrap_or(0);
            let phys_idx = max_col_phys.max(max_fuse_phys);
            if phys_idx >= 64 {
                dir_reg.columns[c_idx].is_diff = false;
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "synthesized adjoint column `{}.{}` exceeds `DK_MAX_COLUMNS` (64)",
                        dir_reg.name, grad_name
                    ),
                    col_span,
                );
                continue;
            }

            dir_reg.columns[c_idx].diff_grad_col = Some(grad_name.clone());
            let align = dir_reg.columns[c_idx].align;
            let float_name = if bits == 32 { "f32" } else { "f64" };
            dir_reg.columns.push(DirColumn {
                name: grad_name,
                ty: TypeRef {
                    name: float_name.to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: col_span,
                },
                is_tmr: dir_reg.is_tmr,
                align,
                from_schema: None,
                physical_index: Some(phys_idx),
                cascade_from: None,
                derived_expr: None,
                derived_deps: BTreeSet::new(),
                is_cold: false,
                is_bitpacked: false,
                packed_bits: None,
                compress_mode: None,
                fuse_group: None,
                aosoa_tile: dir_reg.aosoa_tile_width,
                is_scratch: false,
                is_pin_l2: dir_reg.is_pin_l2,
                is_tcm: dir_reg.is_tcm,
                is_mpk_protected: dir_reg.is_mpk,
                is_diff: false,
                diff_grad_col: None,
                is_synthesized_grad_for: Some(col_name),
                lattice_spec: None,
                is_ghost: false,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Standalone physical `unit` algebra resolver for `plan_autodiff_and_einsum`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnitTok {
    Ident(String),
    Int(i32),
    Star,
    Slash,
    Caret,
    Minus,
    LParen,
    RParen,
}

fn tokenize_unit_str(raw: &str) -> Vec<UnitTok> {
    let mut out = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '*' => {
                out.push(UnitTok::Star);
                i += 1;
            }
            '/' => {
                out.push(UnitTok::Slash);
                i += 1;
            }
            '^' => {
                out.push(UnitTok::Caret);
                i += 1;
            }
            '-' => {
                out.push(UnitTok::Minus);
                i += 1;
            }
            '(' => {
                out.push(UnitTok::LParen);
                i += 1;
            }
            ')' => {
                out.push(UnitTok::RParen);
                i += 1;
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                if let Ok(n) = s.parse::<i32>() {
                    out.push(UnitTok::Int(n));
                } else {
                    return Vec::new();
                }
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
                {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                out.push(UnitTok::Ident(s));
            }
            _ => return Vec::new(),
        }
    }
    out
}

fn eval_unit_str_with_table(
    raw: &str,
    resolved: &mut BTreeMap<String, UnitDim>,
    decls: &BTreeMap<String, Option<String>>,
    visiting: &mut BTreeSet<String>,
) -> Option<UnitDim> {
    let tokens = tokenize_unit_str(raw);
    if tokens.is_empty() {
        return None;
    }
    let mut pos = 0usize;
    let dim = parse_unit_expr(&tokens, &mut pos, resolved, decls, visiting)?;
    if pos != tokens.len() {
        return None;
    }
    Some(dim)
}

fn parse_unit_expr(
    tokens: &[UnitTok],
    pos: &mut usize,
    resolved: &mut BTreeMap<String, UnitDim>,
    decls: &BTreeMap<String, Option<String>>,
    visiting: &mut BTreeSet<String>,
) -> Option<UnitDim> {
    let mut acc = parse_unit_term(tokens, pos, resolved, decls, visiting)?;
    while let Some(tok) = tokens.get(*pos) {
        match tok {
            UnitTok::Star => {
                *pos += 1;
                let rhs = parse_unit_term(tokens, pos, resolved, decls, visiting)?;
                acc = acc.mul(&rhs)?;
            }
            UnitTok::Slash => {
                *pos += 1;
                let rhs = parse_unit_term(tokens, pos, resolved, decls, visiting)?;
                acc = acc.div(&rhs)?;
            }
            _ => break,
        }
    }
    Some(acc)
}

fn parse_unit_term(
    tokens: &[UnitTok],
    pos: &mut usize,
    resolved: &mut BTreeMap<String, UnitDim>,
    decls: &BTreeMap<String, Option<String>>,
    visiting: &mut BTreeSet<String>,
) -> Option<UnitDim> {
    let base = parse_unit_factor(tokens, pos, resolved, decls, visiting)?;
    if matches!(tokens.get(*pos), Some(UnitTok::Caret)) {
        *pos += 1;
        let neg = if matches!(tokens.get(*pos), Some(UnitTok::Minus)) {
            *pos += 1;
            true
        } else {
            false
        };
        let Some(UnitTok::Int(n)) = tokens.get(*pos) else {
            return None;
        };
        *pos += 1;
        let exp = if neg { n.checked_neg()? } else { *n };
        base.pow(exp)
    } else {
        Some(base)
    }
}

fn parse_unit_factor(
    tokens: &[UnitTok],
    pos: &mut usize,
    resolved: &mut BTreeMap<String, UnitDim>,
    decls: &BTreeMap<String, Option<String>>,
    visiting: &mut BTreeSet<String>,
) -> Option<UnitDim> {
    match tokens.get(*pos).cloned() {
        Some(UnitTok::LParen) => {
            *pos += 1;
            let inner = parse_unit_expr(tokens, pos, resolved, decls, visiting)?;
            if !matches!(tokens.get(*pos), Some(UnitTok::RParen)) {
                return None;
            }
            *pos += 1;
            Some(inner)
        }
        Some(UnitTok::Int(1)) => {
            *pos += 1;
            Some(UnitDim::dimensionless())
        }
        Some(UnitTok::Ident(ident)) => {
            *pos += 1;
            if let Some(d) = resolved.get(&ident) {
                return Some(d.clone());
            }
            let expr_opt = decls.get(&ident)?.clone();
            if !visiting.insert(ident.clone()) {
                return None;
            }
            let dim = match expr_opt {
                None => Some(UnitDim::base(&ident)),
                Some(s) => eval_unit_str_with_table(&s, resolved, decls, visiting),
            };
            visiting.remove(&ident);
            if let Some(ref d) = dim {
                resolved.insert(ident, d.clone());
            }
            dim
        }
        _ => None,
    }
}

fn resolve_module_unit_table(module: &Module) -> BTreeMap<String, UnitDim> {
    let mut decls = BTreeMap::new();
    for u in &module.units {
        decls
            .entry(u.name.clone())
            .or_insert_with(|| u.expr.clone());
    }
    let mut resolved = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    let keys: Vec<String> = decls.keys().cloned().collect();
    for name in keys {
        if resolved.contains_key(&name) {
            continue;
        }
        let expr_opt = decls[&name].clone();
        if visiting.insert(name.clone()) {
            let dim = match expr_opt {
                None => Some(UnitDim::base(&name)),
                Some(s) => eval_unit_str_with_table(&s, &mut resolved, &decls, &mut visiting),
            };
            visiting.remove(&name);
            if let Some(d) = dim {
                resolved.insert(name, d);
            }
        }
    }
    resolved
}

fn unit_dim_of_type_ref(
    ty: &TypeRef,
    module: &Module,
    unit_table: &mut BTreeMap<String, UnitDim>,
) -> Option<UnitDim> {
    let unwrapped = unwrap_module_type_ref(ty, module);
    let Some(ref raw_unit) = unwrapped.unit else {
        return Some(UnitDim::dimensionless());
    };
    let mut decls = BTreeMap::new();
    for u in &module.units {
        decls
            .entry(u.name.clone())
            .or_insert_with(|| u.expr.clone());
    }
    let mut visiting = BTreeSet::new();
    eval_unit_str_with_table(raw_unit, unit_table, &decls, &mut visiting)
}

// ---------------------------------------------------------------------------
// `[Diff]` Function Validation (`ScalarForward` and `ColumnarReverse`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffValKind {
    DiffFloat,
    PlainScalar,
}

struct DiffValidateCtx<'a> {
    module: &'a Module,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    scalar_diff_fns: &'a BTreeMap<String, usize>,
    target_region: Option<&'a DirRegion>,
    cursor_var: Option<&'a str>,
}

fn validate_diff_expr(
    expr_id: ExprId,
    vctx: &DiffValidateCtx<'_>,
    locals: &BTreeMap<String, DiffValKind>,
    read_primal_cols: &mut BTreeSet<String>,
    in_diff_cols: &mut BTreeSet<String>,
    called_diff_fns: &mut BTreeSet<String>,
) -> Result<DiffValKind, (Span, String)> {
    let arena = &vctx.module.arena;
    let span = arena.expr_span(expr_id);
    match arena.expr(expr_id) {
        Expr::FloatLit(_) => Ok(DiffValKind::PlainScalar),
        Expr::IntLit(_) | Expr::BoolLit(_) | Expr::CharLit(_, _) => Ok(DiffValKind::PlainScalar),
        Expr::StrLit(_) | Expr::InterpStr(_) | Expr::NoneLit => Err((
            span,
            "string and optional `none` literals are not differentiable in `[Diff]` functions"
                .to_string(),
        )),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if Some(name) == vctx.cursor_var {
                return Err((
                    span,
                    "bare region cursor value cannot be used as a scalar in `[Diff]` kernel"
                        .to_string(),
                ));
            }
            if let Some(&k) = locals.get(name) {
                return Ok(k);
            }
            if vctx.module.consts.iter().any(|c| c.name == name) {
                return Ok(DiffValKind::PlainScalar);
            }
            Err((
                span,
                format!("unsupported identifier `{name}` in `[Diff]` function"),
            ))
        }
        Expr::Grouped(inner) => validate_diff_expr(
            *inner,
            vctx,
            locals,
            read_primal_cols,
            in_diff_cols,
            called_diff_fns,
        ),
        Expr::Field { base, field } => {
            let b = unwrap_grouped_expr(*base, arena);
            let col_name = arena.text.resolve(*field);
            if let (Some(cvar), Some(reg)) = (vctx.cursor_var, vctx.target_region) {
                if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == cvar) {
                    let Some(col) = reg.columns.iter().find(|c| c.name == col_name) else {
                        return Err((
                            span,
                            format!(
                                "unknown column `{}.{col_name}` in `[Diff]` kernel",
                                reg.name
                            ),
                        ));
                    };
                    if col.is_virtual() || col.is_synthesized_grad_for.is_some() {
                        return Err((
                            span,
                            format!(
                                "`[Diff]` forward kernel cannot read virtual or synthesized adjoint column `{}.{col_name}`",
                                reg.name
                            ),
                        ));
                    }
                    read_primal_cols.insert(col.name.clone());
                    if col.is_diff {
                        in_diff_cols.insert(col.name.clone());
                        return Ok(DiffValKind::DiffFloat);
                    }
                    return Ok(DiffValKind::PlainScalar);
                }
            }
            // Allow enum variants in conditions (`Kind.Active`)
            if let Expr::Ident(bsym) = arena.expr(b) {
                let bname = arena.text.resolve(*bsym);
                if vctx.module.enums.iter().any(|e| e.name == bname) {
                    return Ok(DiffValKind::PlainScalar);
                }
            }
            Err((
                span,
                format!("unsupported field access `.{col_name}` in `[Diff]` function"),
            ))
        }
        Expr::Unary { op, rhs } => {
            let rk = validate_diff_expr(
                *rhs,
                vctx,
                locals,
                read_primal_cols,
                in_diff_cols,
                called_diff_fns,
            )?;
            match op {
                UnaryOp::Neg => Ok(rk),
                UnaryOp::Not => Ok(DiffValKind::PlainScalar),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let lk = validate_diff_expr(
                *lhs,
                vctx,
                locals,
                read_primal_cols,
                in_diff_cols,
                called_diff_fns,
            )?;
            let rk = validate_diff_expr(
                *rhs,
                vctx,
                locals,
                read_primal_cols,
                in_diff_cols,
                called_diff_fns,
            )?;
            let has_diff = lk == DiffValKind::DiffFloat || rk == DiffValKind::DiffFloat;
            match op {
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => Ok(if has_diff {
                    DiffValKind::DiffFloat
                } else {
                    DiffValKind::PlainScalar
                }),
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge
                | BinaryOp::And
                | BinaryOp::Or => Ok(DiffValKind::PlainScalar),
                BinaryOp::Rem
                | BinaryOp::AddWrap
                | BinaryOp::SubWrap
                | BinaryOp::MulWrap
                | BinaryOp::AddSat
                | BinaryOp::SubSat
                | BinaryOp::MulSat
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::Coalesce
                | BinaryOp::Implies => Err((
                    span,
                    "non-differentiable integer/bitwise/remainder operator is forbidden in `[Diff]` function"
                        .to_string(),
                )),
            }
        }
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            let rk = validate_diff_expr(
                *receiver,
                vctx,
                locals,
                read_primal_cols,
                in_diff_cols,
                called_diff_fns,
            )?;
            let mname = arena.text.resolve(*method);
            let tname = arena.text.resolve(*target);
            if mname == "To" && matches!(tname, "f32" | "f64") {
                Ok(rk)
            } else if rk == DiffValKind::PlainScalar && mname == "To" {
                Ok(DiffValKind::PlainScalar)
            } else {
                Err((
                    span,
                    format!(
                        "non-differentiable numeric conversion `.{mname}<{tname}>()` on differentiated path in `[Diff]` function"
                    ),
                ))
            }
        }
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped_expr(*callee, arena);
            let Expr::Ident(fn_sym) = arena.expr(cu) else {
                return Err((
                    span,
                    "region/method calls (such as `Spawn`/`Destroy`/I/O) are forbidden inside `[Diff]` functions"
                        .to_string(),
                ));
            };
            let cname = arena.text.resolve(*fn_sym);
            let Some(&expected_arity) = vctx.scalar_diff_fns.get(cname) else {
                return Err((
                    span,
                    format!(
                        "call to non-`[Diff]` or I/O function `{cname}` is forbidden inside a `[Diff]` function"
                    ),
                ));
            };
            if args.len() != expected_arity {
                return Err((
                    span,
                    format!("invalid arity in call to `[Diff]` function `{cname}`"),
                ));
            }
            called_diff_fns.insert(cname.to_string());
            let mut any_diff = false;
            for &a in args {
                if validate_diff_expr(
                    a,
                    vctx,
                    locals,
                    read_primal_cols,
                    in_diff_cols,
                    called_diff_fns,
                )? == DiffValKind::DiffFloat
                {
                    any_diff = true;
                }
            }
            Ok(if any_diff {
                DiffValKind::DiffFloat
            } else {
                DiffValKind::PlainScalar
            })
        }
        Expr::Switch { scrutinee, arms } => {
            let _ = validate_diff_expr(
                *scrutinee,
                vctx,
                locals,
                read_primal_cols,
                in_diff_cols,
                called_diff_fns,
            )?;
            let mut any_diff = false;
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    let _ = validate_diff_expr(
                        pe,
                        vctx,
                        locals,
                        read_primal_cols,
                        in_diff_cols,
                        called_diff_fns,
                    )?;
                }
                if validate_diff_expr(
                    arm.value,
                    vctx,
                    locals,
                    read_primal_cols,
                    in_diff_cols,
                    called_diff_fns,
                )? == DiffValKind::DiffFloat
                {
                    any_diff = true;
                }
            }
            Ok(if any_diff {
                DiffValKind::DiffFloat
            } else {
                DiffValKind::PlainScalar
            })
        }
        Expr::BitIndex { .. }
        | Expr::BitSlice { .. }
        | Expr::OptionalField { .. }
        | Expr::GenericInst { .. }
        | Expr::StructLit { .. }
        | Expr::Try(_)
        | Expr::OutVar(_)
        | Expr::Ref(_)
        | Expr::Move(_)
        | Expr::IsPattern { .. }
        | Expr::Query { .. }
        | Expr::Lambda { .. }
        | Expr::OkVal(_)
        | Expr::ErrVal(_) => Err((
            span,
            "non-differentiable expression construct is forbidden in `[Diff]` function".to_string(),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_diff_stmts(
    stmts: &[StmtId],
    allow_return: bool,
    vctx: &DiffValidateCtx<'_>,
    locals: &mut BTreeMap<String, DiffValKind>,
    read_primal_cols: &mut BTreeSet<String>,
    in_diff_cols: &mut BTreeSet<String>,
    out_diff_cols: &mut BTreeSet<String>,
    called_diff_fns: &mut BTreeSet<String>,
    saw_return: &mut bool,
) -> Result<(), (Span, String)> {
    let arena = &vctx.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        let span = arena.stmt_span(sid);
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl {
                is_using,
                ty,
                name,
                init,
            } => {
                if *is_using {
                    return Err((
                        span,
                        "`using var` resource allocation is forbidden in `[Diff]` functions"
                            .to_string(),
                    ));
                }
                let vname = arena.text.resolve(*name).to_string();
                let init_k = validate_diff_expr(
                    *init,
                    vctx,
                    locals,
                    read_primal_cols,
                    in_diff_cols,
                    called_diff_fns,
                )?;
                let kind = if let Some(tr) = ty {
                    if is_plain_float_type_ref(tr, vctx.module).is_some() {
                        DiffValKind::DiffFloat
                    } else if init_k == DiffValKind::DiffFloat {
                        return Err((
                            span,
                            format!(
                                "differentiated float expression cannot be stored in non-float local `{vname}` in `[Diff]` function"
                            ),
                        ));
                    } else {
                        DiffValKind::PlainScalar
                    }
                } else if matches!(
                    arena.expr(unwrap_grouped_expr(*init, arena)),
                    Expr::FloatLit(_)
                ) || init_k == DiffValKind::DiffFloat
                {
                    DiffValKind::DiffFloat
                } else {
                    init_k
                };
                locals.insert(vname, kind);
            }
            Stmt::Assign { target, op, value } => {
                let rhs_k = validate_diff_expr(
                    *value,
                    vctx,
                    locals,
                    read_primal_cols,
                    in_diff_cols,
                    called_diff_fns,
                )?;
                let t = unwrap_grouped_expr(*target, arena);
                match arena.expr(t) {
                    Expr::Ident(sym) => {
                        let vname = arena.text.resolve(*sym);
                        let Some(&cur_k) = locals.get(vname) else {
                            return Err((
                                span,
                                format!("assignment to unknown or non-local `{vname}` in `[Diff]` function"),
                            ));
                        };
                        if cur_k == DiffValKind::PlainScalar && rhs_k == DiffValKind::DiffFloat {
                            return Err((
                                span,
                                format!(
                                    "cannot assign differentiated float expression to non-float local `{vname}` in `[Diff]` function"
                                ),
                            ));
                        }
                    }
                    Expr::Field { base, field } => {
                        let b = unwrap_grouped_expr(*base, arena);
                        let col_name = arena.text.resolve(*field);
                        let (Some(cvar), Some(reg)) = (vctx.cursor_var, vctx.target_region) else {
                            return Err((
                                span,
                                "field assignment is forbidden in scalar `[Diff]` function"
                                    .to_string(),
                            ));
                        };
                        if !matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == cvar)
                        {
                            return Err((
                                span,
                                "only cursor `[Diff]` column assignments are allowed in `[Diff]` kernel"
                                    .to_string(),
                            ));
                        }
                        let Some(col) = reg.columns.iter().find(|c| c.name == col_name) else {
                            return Err((
                                span,
                                format!(
                                    "unknown column `{}.{col_name}` in `[Diff]` kernel",
                                    reg.name
                                ),
                            ));
                        };
                        if !col.is_diff {
                            return Err((
                                span,
                                format!(
                                    "`[Diff]` kernel can only assign to `[Diff]` float columns, not `{}.{col_name}`",
                                    reg.name
                                ),
                            ));
                        }
                        if !matches!(op, AssignOp::Assign) {
                            read_primal_cols.insert(col.name.clone());
                            in_diff_cols.insert(col.name.clone());
                        }
                        out_diff_cols.insert(col.name.clone());
                    }
                    _ => {
                        return Err((
                            span,
                            "unsupported assignment target in `[Diff]` function".to_string(),
                        ));
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = vctx.comptime_branches.get(&sid).copied().unwrap_or(false);
                    let branch = if selected { then_body } else { else_body };
                    validate_diff_stmts(
                        branch,
                        allow_return,
                        vctx,
                        locals,
                        read_primal_cols,
                        in_diff_cols,
                        out_diff_cols,
                        called_diff_fns,
                        saw_return,
                    )?;
                } else {
                    let _ = validate_diff_expr(
                        *cond,
                        vctx,
                        locals,
                        read_primal_cols,
                        in_diff_cols,
                        called_diff_fns,
                    )?;
                    let mut then_locals = locals.clone();
                    validate_diff_stmts(
                        then_body,
                        allow_return,
                        vctx,
                        &mut then_locals,
                        read_primal_cols,
                        in_diff_cols,
                        out_diff_cols,
                        called_diff_fns,
                        saw_return,
                    )?;
                    let mut else_locals = locals.clone();
                    validate_diff_stmts(
                        else_body,
                        allow_return,
                        vctx,
                        &mut else_locals,
                        read_primal_cols,
                        in_diff_cols,
                        out_diff_cols,
                        called_diff_fns,
                        saw_return,
                    )?;
                }
            }
            Stmt::Return(Some(ret_expr)) if allow_return => {
                let _ = validate_diff_expr(
                    *ret_expr,
                    vctx,
                    locals,
                    read_primal_cols,
                    in_diff_cols,
                    called_diff_fns,
                )?;
                *saw_return = true;
            }
            _ => {
                return Err((
                    span,
                    "unsupported control-flow or side-effect statement in `[Diff]` function"
                        .to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn has_diff_call_cycle(
    fn_name: &str,
    edges: &BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
) -> bool {
    if visited.contains(fn_name) {
        return false;
    }
    if !visiting.insert(fn_name.to_string()) {
        return true;
    }
    if let Some(callees) = edges.get(fn_name) {
        for callee in callees {
            if has_diff_call_cycle(callee, edges, visiting, visited) {
                return true;
            }
        }
    }
    visiting.remove(fn_name);
    visited.insert(fn_name.to_string());
    false
}

fn is_disallowed_scalar_param_type(ty: &TypeRef, region_index: &BTreeMap<String, usize>) -> bool {
    ty.optional
        || ty.error_ty.is_some()
        || region_index.contains_key(&ty.name)
        || matches!(
            ty.name.as_str(),
            "Region"
                | "OwnedRegion"
                | "Arena"
                | "Text"
                | "Span"
                | "ReadOnlySpan"
                | "ChunkPool"
                | "ChunkRange"
                | "SliceBuilder"
                | "Channel"
                | "fn"
                | "str"
        )
}

#[allow(clippy::too_many_arguments)]
fn validate_and_plan_diff_functions(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    functions: &[DirFn],
    diags: &mut DiagnosticBag,
) -> BTreeMap<String, AutoDiffFnPlan> {
    for imp in &module.implements {
        if super::has_attr(&imp.attrs, "Diff") {
            diags.error(
                "DK-E325",
                "autodiff",
                "`[Diff]` is only supported on top-level functions and region float columns",
                imp.span,
            );
        }
        for m in &imp.methods {
            if super::has_attr(&m.attrs, "Diff") {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` is not supported on `implement` method `{}.{}`",
                        imp.target_ty, m.name
                    ),
                    m.span,
                );
            }
        }
    }
    for pipe in &module.pipelines {
        if super::has_attr(&pipe.attrs, "Diff") {
            diags.error(
                "DK-E325",
                "autodiff",
                format!("`[Diff]` is not supported on `pipeline {}`", pipe.name),
                pipe.span,
            );
        }
    }
    for lat in &module.lattices {
        if super::has_attr(&lat.attrs, "Diff") {
            diags.error(
                "DK-E325",
                "autodiff",
                format!("`[Diff]` is not supported on `lattice {}`", lat.name),
                lat.span,
            );
        }
    }

    // Pre-index candidate scalar `[Diff]` functions so scalar composition `Fn2 -> Fn1` validates cleanly.
    let mut scalar_diff_fns: BTreeMap<String, usize> = BTreeMap::new();
    for dfn in functions {
        if !dfn.is_diff_fn {
            continue;
        }
        let func = &module.functions[dfn.ast_index];
        if is_plain_float_type_ref(&func.ret_ty, module).is_some()
            && !func.params.is_empty()
            && is_plain_float_type_ref(&func.params[0].ty, module).is_some()
        {
            scalar_diff_fns.insert(func.name.clone(), func.params.len());
        }
    }

    let mut plans = BTreeMap::new();
    let mut diff_call_graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for dfn in functions {
        if !dfn.is_diff_fn {
            continue;
        }
        let func = &module.functions[dfn.ast_index];
        if let Some(diff_attr) = func.attrs.iter().find(|a| a.name == "Diff") {
            if !diff_attr.args.is_empty() {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` on function `{}` does not accept arguments",
                        func.name
                    ),
                    diff_attr.span,
                );
                continue;
            }
        }
        if !func.type_params.is_empty() || !func.generic_params.is_empty() {
            diags.error(
                "DK-E325",
                "autodiff",
                format!("`[Diff]` function `{}` cannot be generic", func.name),
                func.span,
            );
            continue;
        }
        if !dfn.capabilities.is_empty() {
            diags.error(
                "DK-E325",
                "autodiff",
                format!(
                    "`[Diff]` function `{}` must be pure and cannot hold ambient capabilities",
                    func.name
                ),
                func.span,
            );
            continue;
        }
        let FnBody::Block(ref body_stmts) = func.body else {
            diags.error(
                "DK-E325",
                "autodiff",
                format!(
                    "`[Diff]` function `{}` cannot have a `todo;` body",
                    func.name
                ),
                func.span,
            );
            continue;
        };

        let ret_unwrapped = unwrap_alias_type_ref(&func.ret_ty, type_aliases);
        if is_plain_float_type_ref(&func.ret_ty, module).is_some() {
            // Form 1: Scalar Differentiable Function
            if func.params.is_empty()
                || is_plain_float_type_ref(&func.params[0].ty, module).is_none()
            {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "scalar `[Diff]` function `{}` must take an `f32` or `f64` first parameter",
                        func.name
                    ),
                    func.span,
                );
                continue;
            }
            let mut bad_param = None;
            let mut locals = BTreeMap::new();
            let mut diff_scalar_params = Vec::new();
            for (idx, p) in func.params.iter().enumerate() {
                if !matches!(p.mode, ParamMode::Default | ParamMode::In) {
                    bad_param = Some((
                        p.span,
                        format!(
                            "`[Diff]` scalar function `{}` cannot take `{}` parameter `{}`",
                            func.name,
                            p.mode.as_prefix().trim(),
                            p.name
                        ),
                    ));
                    break;
                }
                let p_ty = unwrap_alias_type_ref(&p.ty, type_aliases);
                if is_disallowed_scalar_param_type(&p_ty, region_index) {
                    bad_param = Some((
                        p.span,
                        format!(
                            "`[Diff]` scalar function `{}` parameter `{}` has non-differentiable type `{}`",
                            func.name,
                            p.name,
                            p.ty.format_dekker()
                        ),
                    ));
                    break;
                }
                if is_plain_float_type_ref(&p.ty, module).is_some() {
                    diff_scalar_params.push(idx);
                    locals.insert(p.name.clone(), DiffValKind::DiffFloat);
                } else {
                    locals.insert(p.name.clone(), DiffValKind::PlainScalar);
                }
            }
            if let Some((pspan, msg)) = bad_param {
                diags.error("DK-E325", "autodiff", msg, pspan);
                continue;
            }

            let vctx = DiffValidateCtx {
                module,
                comptime_branches,
                scalar_diff_fns: &scalar_diff_fns,
                target_region: None,
                cursor_var: None,
            };
            let mut read_primal = BTreeSet::new();
            let mut in_diff = BTreeSet::new();
            let mut out_diff = BTreeSet::new();
            let mut callees = BTreeSet::new();
            let mut saw_return = false;
            match validate_diff_stmts(
                body_stmts,
                true,
                &vctx,
                &mut locals,
                &mut read_primal,
                &mut in_diff,
                &mut out_diff,
                &mut callees,
                &mut saw_return,
            ) {
                Ok(()) if saw_return => {
                    diff_call_graph.insert(func.name.clone(), callees);
                    plans.insert(
                        func.name.clone(),
                        AutoDiffFnPlan {
                            fn_name: func.name.clone(),
                            adjoint_c_name: format!("dk_grad_{}", func.name),
                            diff_region_params: Vec::new(),
                            diff_scalar_params,
                            kind: AutoDiffFnKind::ScalarForward,
                            read_primal_cols: Vec::new(),
                            read_grad_out_cols: Vec::new(),
                            write_grad_in_cols: Vec::new(),
                            out_primal_cols: Vec::new(),
                            in_diff_primal_cols: Vec::new(),
                        },
                    );
                }
                Ok(()) => {
                    diags.error(
                        "DK-E325",
                        "autodiff",
                        format!(
                            "scalar `[Diff]` function `{}` must return a differentiable float expression",
                            func.name
                        ),
                        func.span,
                    );
                }
                Err((espan, msg)) => {
                    diags.error("DK-E325", "autodiff", msg, espan);
                }
            }
        } else if !ret_unwrapped.optional
            && ret_unwrapped.error_ty.is_none()
            && ret_unwrapped.name == "void"
        {
            // Form 2: SoA Columnar Kernel Reverse-Mode AutoDiff
            if func.params.is_empty() {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` region kernel `{}` must take a target region as its first parameter",
                        func.name
                    ),
                    func.span,
                );
                continue;
            }
            let p0 = &func.params[0];
            let p0_ty = unwrap_alias_type_ref(&p0.ty, type_aliases);
            let Some(&reg_idx) = region_index.get(&p0_ty.name) else {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` `void` kernel `{}` first parameter `{}` must be a declared `Region`, found `{}`",
                        func.name,
                        p0.name,
                        p0.ty.format_dekker()
                    ),
                    p0.span,
                );
                continue;
            };
            if !matches!(p0.mode, ParamMode::Default) {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` kernel `{}` target region parameter `{}` must be mutable",
                        func.name, p0.name
                    ),
                    p0.span,
                );
                continue;
            }
            let target_reg = &regions[reg_idx];
            if !target_reg.columns.iter().any(|c| c.is_diff) {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` kernel `{}` target region `{}` must declare at least one `[Diff]` float column",
                        func.name, target_reg.name
                    ),
                    p0.span,
                );
                continue;
            }

            let mut bad_param = None;
            let mut base_locals = BTreeMap::new();
            let mut diff_scalar_params = Vec::new();
            for (idx, p) in func.params.iter().enumerate().skip(1) {
                if !matches!(p.mode, ParamMode::Default | ParamMode::In) {
                    bad_param = Some((
                        p.span,
                        format!(
                            "`[Diff]` kernel `{}` cannot take `{}` parameter `{}`",
                            func.name,
                            p.mode.as_prefix().trim(),
                            p.name
                        ),
                    ));
                    break;
                }
                let p_ty = unwrap_alias_type_ref(&p.ty, type_aliases);
                if is_disallowed_scalar_param_type(&p_ty, region_index) {
                    bad_param = Some((
                        p.span,
                        format!(
                            "`[Diff]` kernel `{}` parameter `{}` must be a scalar value, found `{}`",
                            func.name,
                            p.name,
                            p.ty.format_dekker()
                        ),
                    ));
                    break;
                }
                if is_plain_float_type_ref(&p.ty, module).is_some() {
                    diff_scalar_params.push(idx);
                    base_locals.insert(p.name.clone(), DiffValKind::DiffFloat);
                } else {
                    base_locals.insert(p.name.clone(), DiffValKind::PlainScalar);
                }
            }
            if let Some((pspan, msg)) = bad_param {
                diags.error("DK-E325", "autodiff", msg, pspan);
                continue;
            }

            let mut read_primal = BTreeSet::new();
            let mut in_diff = BTreeSet::new();
            let mut out_diff = BTreeSet::new();
            let mut callees = BTreeSet::new();
            let mut foreach_count = 0usize;
            let mut kernel_err: Option<(Span, String)> = None;

            for &sid in body_stmts {
                let sspan = module.arena.stmt_span(sid);
                match module.arena.stmt(sid) {
                    Stmt::VarDecl {
                        is_using,
                        ty,
                        name,
                        init,
                    } => {
                        if *is_using {
                            kernel_err = Some((
                                sspan,
                                "`using var` is forbidden in `[Diff]` kernel".to_string(),
                            ));
                            break;
                        }
                        let top_ctx = DiffValidateCtx {
                            module,
                            comptime_branches,
                            scalar_diff_fns: &scalar_diff_fns,
                            target_region: None,
                            cursor_var: None,
                        };
                        match validate_diff_expr(
                            *init,
                            &top_ctx,
                            &base_locals,
                            &mut read_primal,
                            &mut in_diff,
                            &mut callees,
                        ) {
                            Ok(ik) => {
                                let vname = module.arena.text.resolve(*name).to_string();
                                let kind =
                                    if ty.as_ref().is_some_and(|t| {
                                        is_plain_float_type_ref(t, module).is_some()
                                    }) || matches!(
                                        module
                                            .arena
                                            .expr(unwrap_grouped_expr(*init, &module.arena)),
                                        Expr::FloatLit(_)
                                    ) || ik == DiffValKind::DiffFloat
                                    {
                                        DiffValKind::DiffFloat
                                    } else {
                                        DiffValKind::PlainScalar
                                    };
                                base_locals.insert(vname, kind);
                            }
                            Err(e) => {
                                kernel_err = Some(e);
                                break;
                            }
                        }
                    }
                    Stmt::Foreach {
                        var,
                        region_expr,
                        reductions,
                        body,
                        ..
                    } => {
                        if !reductions.is_empty() {
                            kernel_err = Some((
                                sspan,
                                "`reduce(...)` clauses inside `[Diff]` kernels are not supported"
                                    .to_string(),
                            ));
                            break;
                        }
                        if extract_ident_name(*region_expr, &module.arena) != Some(p0.name.as_str())
                        {
                            kernel_err = Some((
                                sspan,
                                format!(
                                    "`foreach` in `[Diff]` kernel `{}` must iterate over parameter `{}`",
                                    func.name, p0.name
                                ),
                            ));
                            break;
                        }
                        foreach_count += 1;
                        let cursor_name = module.arena.text.resolve(*var);
                        let loop_ctx = DiffValidateCtx {
                            module,
                            comptime_branches,
                            scalar_diff_fns: &scalar_diff_fns,
                            target_region: Some(target_reg),
                            cursor_var: Some(cursor_name),
                        };
                        let mut loop_locals = base_locals.clone();
                        let mut saw_ret = false;
                        if let Err(e) = validate_diff_stmts(
                            body,
                            false,
                            &loop_ctx,
                            &mut loop_locals,
                            &mut read_primal,
                            &mut in_diff,
                            &mut out_diff,
                            &mut callees,
                            &mut saw_ret,
                        ) {
                            kernel_err = Some(e);
                            break;
                        }
                    }
                    _ => {
                        kernel_err = Some((
                            sspan,
                            format!(
                                "`[Diff]` kernel `{}` body must consist of `foreach (var e in {}) {{ ... }}` over `[Diff]` columns",
                                func.name, p0.name
                            ),
                        ));
                        break;
                    }
                }
            }

            if let Some((espan, msg)) = kernel_err {
                diags.error("DK-E325", "autodiff", msg, espan);
                continue;
            }
            if foreach_count == 0 || out_diff.is_empty() {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!(
                        "`[Diff]` kernel `{}` must iterate `foreach` over `{}` and assign at least one `[Diff]` output column",
                        func.name, p0.name
                    ),
                    func.span,
                );
                continue;
            }

            diff_call_graph.insert(func.name.clone(), callees);
            let read_primal_cols: Vec<String> = read_primal.into_iter().collect();
            let out_primal_cols: Vec<String> = out_diff.into_iter().collect();
            let in_diff_primal_cols: Vec<String> = in_diff.into_iter().collect();
            let read_grad_out_cols: Vec<String> =
                out_primal_cols.iter().map(|c| format!("Grad{c}")).collect();
            let write_grad_in_cols: Vec<String> = in_diff_primal_cols
                .iter()
                .map(|c| format!("Grad{c}"))
                .collect();
            plans.insert(
                func.name.clone(),
                AutoDiffFnPlan {
                    fn_name: func.name.clone(),
                    adjoint_c_name: format!("dk_grad_bwd_{}", func.name),
                    diff_region_params: vec![(0, target_reg.name.clone())],
                    diff_scalar_params,
                    kind: AutoDiffFnKind::ColumnarReverse,
                    read_primal_cols,
                    read_grad_out_cols,
                    write_grad_in_cols,
                    out_primal_cols,
                    in_diff_primal_cols,
                },
            );
        } else {
            diags.error(
                "DK-E325",
                "autodiff",
                format!(
                    "`[Diff]` function `{}` must either return `f32`/`f64` (scalar function) or return `void` with a region first parameter (columnar kernel)",
                    func.name
                ),
                func.span,
            );
        }
    }

    // Ensure every `[Diff]` callee called by a validated `[Diff]` function also validated cleanly
    // and that there are no recursive `[Diff]` cycles.
    let plan_names: Vec<String> = plans.keys().cloned().collect();
    let mut invalid_names = BTreeSet::new();
    for name in &plan_names {
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        if has_diff_call_cycle(name, &diff_call_graph, &mut visiting, &mut visited) {
            if let Some(f) = module.functions.iter().find(|f| &f.name == name) {
                diags.error(
                    "DK-E325",
                    "autodiff",
                    format!("recursive `[Diff]` function cycle involving `{name}` is forbidden"),
                    f.span,
                );
            }
            invalid_names.insert(name.clone());
            continue;
        }
        if let Some(callees) = diff_call_graph.get(name) {
            if callees.iter().any(|c| !plans.contains_key(c)) {
                invalid_names.insert(name.clone());
            }
        }
    }
    for bad in invalid_names {
        plans.remove(&bad);
    }

    plans
}

// ---------------------------------------------------------------------------
// `EinsumPlan` Construction & Accurate Column-Effect Recomputation
// ---------------------------------------------------------------------------

struct DirTensorOperandInfo {
    region_name: String,
    col_name: String,
    col_ty: TypeRef,
    base_kind: ScalarBaseKind,
    unit: UnitDim,
    shape: Vec<u32>,
}

fn inspect_dir_tensor_operand(
    reg: &DirRegion,
    module: &Module,
    unit_table: &mut BTreeMap<String, UnitDim>,
) -> Result<DirTensorOperandInfo, String> {
    if reg.is_variant {
        return Err(format!(
            "`einsum` does not accept `variant region` `{}`",
            reg.name
        ));
    }
    if reg.is_mte {
        return Err(format!(
            "`einsum` does not accept `[Mte]` memory-tagged region `{}`",
            reg.name
        ));
    }
    let data_cols: Vec<&DirColumn> = reg
        .columns
        .iter()
        .filter(|c| {
            c.physical_index.is_some()
                && c.derived_expr.is_none()
                && c.is_synthesized_grad_for.is_none()
        })
        .collect();
    if data_cols.len() != 1 {
        return Err(format!(
            "`einsum` tensor region `{}` must have exactly 1 physical numeric column, found {}",
            reg.name,
            data_cols.len()
        ));
    }
    let col = data_cols[0];
    if col.is_bitpacked
        || col.packed_bits.is_some()
        || col.compress_mode.is_some()
        || col.fuse_group.is_some()
        || col.aosoa_tile.is_some()
        || col.is_tmr
    {
        return Err(format!(
            "`einsum` tensor column `{}.{}` must be a flat uncompressed SoA numeric column",
            reg.name, col.name
        ));
    }
    let unwrapped = unwrap_module_type_ref(&col.ty, module);
    if unwrapped.optional || unwrapped.error_ty.is_some() {
        return Err(format!(
            "`einsum` tensor column `{}.{}` cannot be optional or Result",
            reg.name, col.name
        ));
    }
    let Some(base_kind) = ScalarBaseKind::from_type_name(&unwrapped.name) else {
        return Err(format!(
            "`einsum` tensor column `{}.{}` must have type `f64`, `f32`, `i64`, `i32`, `u64`, or `u32`",
            reg.name, col.name
        ));
    };
    let unit =
        unit_dim_of_type_ref(&unwrapped, module, unit_table).unwrap_or_else(UnitDim::dimensionless);
    let shape = reg
        .tensor_shape
        .clone()
        .unwrap_or_else(|| vec![reg.capacity]);
    if shape.is_empty() || shape.contains(&0) {
        return Err(format!(
            "`einsum` tensor region `{}` has invalid zero dimension",
            reg.name
        ));
    }
    Ok(DirTensorOperandInfo {
        region_name: reg.name.clone(),
        col_name: col.name.clone(),
        col_ty: unwrapped,
        base_kind,
        unit,
        shape,
    })
}

#[allow(clippy::too_many_arguments)]
fn try_build_einsum_plan_at_call(
    call_expr_id: ExprId,
    args: &[ExprId],
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    local_regions: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    unit_table: &mut BTreeMap<String, UnitDim>,
    expr_types: &mut BTreeMap<ExprId, TypeRef>,
    emit_standalone_diags: bool,
    diags: &mut DiagnosticBag,
) -> Option<EinsumPlan> {
    let arena = &module.arena;
    let call_span = arena.expr_span(call_expr_id);
    if args.is_empty() {
        if emit_standalone_diags {
            diags.error(
                "DK-E325",
                "tensor",
                "`einsum` requires a string literal specification",
                call_span,
            );
        }
        return None;
    }
    let spec_expr = unwrap_grouped_expr(args[0], arena);
    let Expr::StrLit(spec_raw) = arena.expr(spec_expr) else {
        if emit_standalone_diags {
            diags.error(
                "DK-E325",
                "tensor",
                "first argument of `einsum` must be a string literal",
                arena.expr_span(args[0]),
            );
        }
        return None;
    };
    let parsed = match parse_einsum_spec(spec_raw) {
        Ok(p) => p,
        Err(msg) => {
            if emit_standalone_diags {
                diags.error("DK-E325", "tensor", msg, arena.expr_span(args[0]));
            }
            return None;
        }
    };
    let expected_regions = if parsed.rhs.is_empty() {
        parsed.lhs.len()
    } else {
        parsed.lhs.len() + 1
    };
    let reg_args = &args[1..];
    if reg_args.len() != expected_regions {
        if emit_standalone_diags {
            diags.error(
                "DK-E325",
                "tensor",
                format!(
                    "`einsum(\"{spec_raw}\", ...)` expects {expected_regions} tensor region argument(s), found {}",
                    reg_args.len()
                ),
                call_span,
            );
        }
        return None;
    }

    let mut op_infos = Vec::with_capacity(reg_args.len());
    for &arg_eid in reg_args {
        let Some(vname) = extract_ident_name(arg_eid, arena) else {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    "`einsum` region argument must be a tensor region variable",
                    arena.expr_span(arg_eid),
                );
            }
            return None;
        };
        let Some(rname) = local_regions.get(vname) else {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    format!("`{vname}` is not a tensor region in `einsum`"),
                    arena.expr_span(arg_eid),
                );
            }
            return None;
        };
        let &r_idx = region_index.get(rname)?;
        match inspect_dir_tensor_operand(&regions[r_idx], module, unit_table) {
            Ok(info) => op_infos.push((arg_eid, vname.to_string(), info)),
            Err(msg) => {
                if emit_standalone_diags {
                    diags.error("DK-E325", "tensor", msg, arena.expr_span(arg_eid));
                }
                return None;
            }
        }
    }

    let num_inputs = parsed.lhs.len();
    if !parsed.rhs.is_empty() {
        let (out_eid, ref out_var, ref out_info) = op_infos[num_inputs];
        let out_reg = &regions[region_index[&out_info.region_name]];
        if in_params.contains(out_var) || out_reg.is_interned {
            if emit_standalone_diags {
                diags.error(
                    "DK-E306",
                    "type",
                    format!("cannot write `einsum` output into read-only `in` region `{out_var}`"),
                    arena.expr_span(out_eid),
                );
            }
            return None;
        }
        if op_infos[..num_inputs]
            .iter()
            .any(|(_, in_var, _)| in_var == out_var)
        {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    format!("`einsum` output `{out_var}` cannot alias an input operand"),
                    arena.expr_span(out_eid),
                );
            }
            return None;
        }
    }

    let first_kind = op_infos[0].2.base_kind;
    for &(arg_eid, _, ref info) in &op_infos[1..] {
        if info.base_kind != first_kind {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    format!(
                        "`einsum` base element type mismatch on `{}`",
                        info.region_name
                    ),
                    arena.expr_span(arg_eid),
                );
            }
            return None;
        }
    }

    let mut dim_map: BTreeMap<char, u32> = BTreeMap::new();
    let mut lhs_appearance_order: Vec<char> = Vec::new();
    for (k, idx_chars) in parsed.lhs.iter().enumerate() {
        let (arg_eid, _, ref info) = op_infos[k];
        if info.shape.len() != idx_chars.len() {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    format!(
                        "`einsum` rank mismatch on `{}`: rank {} vs spec rank {}",
                        info.region_name,
                        info.shape.len(),
                        idx_chars.len()
                    ),
                    arena.expr_span(arg_eid),
                );
            }
            return None;
        }
        for (axis, &ch) in idx_chars.iter().enumerate() {
            let dim = info.shape[axis];
            if let Some(&prev) = dim_map.get(&ch) {
                if prev != dim {
                    if emit_standalone_diags {
                        diags.error(
                            "DK-E325",
                            "tensor",
                            format!(
                                "`einsum` dimension mismatch for index `{ch}`: {prev} vs {dim}"
                            ),
                            arena.expr_span(arg_eid),
                        );
                    }
                    return None;
                }
            } else {
                dim_map.insert(ch, dim);
                lhs_appearance_order.push(ch);
            }
        }
    }

    if !parsed.rhs.is_empty() {
        let (out_eid, _, ref out_info) = op_infos[num_inputs];
        let expected_out: Vec<u32> = parsed.rhs.iter().map(|c| dim_map[c]).collect();
        if out_info.shape != expected_out {
            if emit_standalone_diags {
                diags.error(
                    "DK-E325",
                    "tensor",
                    format!(
                        "`einsum` output `{}` shape {:?} != expected {:?}",
                        out_info.region_name, out_info.shape, expected_out
                    ),
                    arena.expr_span(out_eid),
                );
            }
            return None;
        }
    }

    let mut required_unit = UnitDim::dimensionless();
    for (_, _, in_info) in &op_infos[..num_inputs] {
        required_unit = required_unit.mul(&in_info.unit)?;
    }

    let elem_ty = if !parsed.rhs.is_empty() {
        let (out_eid, _, ref out_info) = op_infos[num_inputs];
        if out_info.unit != required_unit {
            if emit_standalone_diags {
                diags.error(
                    "DK-E312",
                    "type",
                    format!(
                        "einsum physical unit mismatch: output `{}.{}` has unit `{}`, expected `{}`",
                        out_info.region_name,
                        out_info.col_name,
                        out_info.unit.display(),
                        required_unit.display()
                    ),
                    arena.expr_span(out_eid),
                );
            }
            return None;
        }
        out_info.col_ty.clone()
    } else {
        let tr = TypeRef {
            name: first_kind.dekker_name().to_string(),
            unit: (!required_unit.is_dimensionless()).then(|| required_unit.display()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: call_span,
        };
        expr_types.entry(call_expr_id).or_insert_with(|| tr.clone());
        tr
    };

    let rhs_set: BTreeSet<char> = parsed.rhs.iter().copied().collect();
    let contracted_dims: Vec<(char, u32)> = lhs_appearance_order
        .into_iter()
        .filter(|c| !rhs_set.contains(c))
        .map(|c| (c, dim_map[&c]))
        .collect();
    let output_dims: Vec<(char, u32)> = parsed.rhs.iter().map(|&c| (c, dim_map[&c])).collect();

    let input_regions = op_infos[..num_inputs]
        .iter()
        .map(|(_, _, i)| i.region_name.clone())
        .collect();
    let input_cols = op_infos[..num_inputs]
        .iter()
        .map(|(_, _, i)| i.col_name.clone())
        .collect();
    let input_shapes = op_infos[..num_inputs]
        .iter()
        .map(|(_, _, i)| i.shape.clone())
        .collect();
    let (output_region, output_col) = if parsed.rhs.is_empty() {
        (None, None)
    } else {
        (
            Some(op_infos[num_inputs].2.region_name.clone()),
            Some(op_infos[num_inputs].2.col_name.clone()),
        )
    };

    Some(EinsumPlan {
        spec: parsed.canonical,
        input_regions,
        output_region,
        contracted_dims,
        output_dims,
        elem_ty: Some(elem_ty),
        input_cols,
        output_col,
        input_shapes,
        lhs_indices: parsed.lhs,
        rhs_indices: parsed.rhs,
        dim_map,
    })
}

struct PlanWalkCtx<'a> {
    module: &'a Module,
    regions: &'a [DirRegion],
    region_index: &'a BTreeMap<String, usize>,
    type_aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    had_prior_errors: bool,
}

struct EinsumWalkState<'a> {
    unit_table: &'a mut BTreeMap<String, UnitDim>,
    expr_types: &'a mut BTreeMap<ExprId, TypeRef>,
    einsum_plans: &'a mut BTreeMap<ExprId, EinsumPlan>,
    diags: &'a mut DiagnosticBag,
}

fn walk_stmts_for_einsum_plans(
    stmts: &[StmtId],
    wctx: &PlanWalkCtx<'_>,
    local_regions: &mut BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    state: &mut EinsumWalkState<'_>,
) {
    let arena = &wctx.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                walk_expr_for_einsum_plans(*init, wctx, local_regions, in_params, state);
                let vname = arena.text.resolve(*name).to_string();
                if let Some(ctor_reg) = super::extract_region_ctor_name(*init, arena) {
                    let resolved = super::resolve_region_alias_name(ctor_reg, wctx.module);
                    if wctx.region_index.contains_key(&resolved) {
                        local_regions.insert(vname, resolved);
                        continue;
                    }
                }
                if let Some(tr) = ty {
                    let resolved = unwrap_alias_type_ref(tr, wctx.type_aliases).name;
                    if wctx.region_index.contains_key(&resolved) {
                        local_regions.insert(vname, resolved);
                    }
                }
            }
            Stmt::Assign { target, value, .. } => {
                walk_expr_for_einsum_plans(*target, wctx, local_regions, in_params, state);
                walk_expr_for_einsum_plans(*value, wctx, local_regions, in_params, state);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                walk_expr_for_einsum_plans(*e, wctx, local_regions, in_params, state);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = wctx.comptime_branches.get(&sid).copied().unwrap_or(false);
                    let mut branch_regs = local_regions.clone();
                    walk_stmts_for_einsum_plans(
                        if selected { then_body } else { else_body },
                        wctx,
                        &mut branch_regs,
                        in_params,
                        state,
                    );
                } else {
                    walk_expr_for_einsum_plans(*cond, wctx, local_regions, in_params, state);
                    let mut then_regs = local_regions.clone();
                    walk_stmts_for_einsum_plans(then_body, wctx, &mut then_regs, in_params, state);
                    let mut else_regs = local_regions.clone();
                    walk_stmts_for_einsum_plans(else_body, wctx, &mut else_regs, in_params, state);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                walk_expr_for_einsum_plans(*init, wctx, local_regions, in_params, state);
                let mut b_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(body, wctx, &mut b_regs, in_params, state);
                let mut e_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(else_body, wctx, &mut e_regs, in_params, state);
            }
            Stmt::Switch { scrutinee, arms } => {
                walk_expr_for_einsum_plans(*scrutinee, wctx, local_regions, in_params, state);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        walk_expr_for_einsum_plans(pe, wctx, local_regions, in_params, state);
                    }
                    let mut arm_regs = local_regions.clone();
                    walk_stmts_for_einsum_plans(&arm.body, wctx, &mut arm_regs, in_params, state);
                }
            }
            Stmt::While { cond, body } => {
                walk_expr_for_einsum_plans(*cond, wctx, local_regions, in_params, state);
                let mut b_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(body, wctx, &mut b_regs, in_params, state);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut f_regs = local_regions.clone();
                if let Some(i) = init {
                    walk_stmts_for_einsum_plans(&[*i], wctx, &mut f_regs, in_params, state);
                }
                if let Some(c) = cond {
                    walk_expr_for_einsum_plans(*c, wctx, &f_regs, in_params, state);
                }
                if let Some(s) = step {
                    walk_stmts_for_einsum_plans(&[*s], wctx, &mut f_regs, in_params, state);
                }
                walk_stmts_for_einsum_plans(body, wctx, &mut f_regs, in_params, state);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                walk_expr_for_einsum_plans(*start, wctx, local_regions, in_params, state);
                walk_expr_for_einsum_plans(*end, wctx, local_regions, in_params, state);
                let mut b_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(body, wctx, &mut b_regs, in_params, state);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut b_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(body, wctx, &mut b_regs, in_params, state);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                walk_expr_for_einsum_plans(*region_expr, wctx, local_regions, in_params, state);
                let mut b_regs = local_regions.clone();
                walk_stmts_for_einsum_plans(body, wctx, &mut b_regs, in_params, state);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn walk_expr_for_einsum_plans(
    expr_id: ExprId,
    wctx: &PlanWalkCtx<'_>,
    local_regions: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    state: &mut EinsumWalkState<'_>,
) {
    let arena = &wctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped_expr(*callee, arena);
            if let Expr::Ident(sym) = arena.expr(cu) {
                if arena.text.resolve(*sym) == "einsum" {
                    let emit_diags =
                        !state.expr_types.contains_key(&expr_id) && !wctx.had_prior_errors;
                    if let Some(plan) = try_build_einsum_plan_at_call(
                        expr_id,
                        args,
                        wctx.module,
                        wctx.regions,
                        wctx.region_index,
                        local_regions,
                        in_params,
                        state.unit_table,
                        state.expr_types,
                        emit_diags,
                        state.diags,
                    ) {
                        state.einsum_plans.insert(expr_id, plan);
                    }
                }
            }
            walk_expr_for_einsum_plans(*callee, wctx, local_regions, in_params, state);
            for &a in args {
                walk_expr_for_einsum_plans(a, wctx, local_regions, in_params, state);
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => {
            walk_expr_for_einsum_plans(*base, wctx, local_regions, in_params, state);
        }
        Expr::BitIndex { base, bit } => {
            walk_expr_for_einsum_plans(*base, wctx, local_regions, in_params, state);
            walk_expr_for_einsum_plans(*bit, wctx, local_regions, in_params, state);
        }
        Expr::BitSlice { base, hi, lo } => {
            walk_expr_for_einsum_plans(*base, wctx, local_regions, in_params, state);
            walk_expr_for_einsum_plans(*hi, wctx, local_regions, in_params, state);
            walk_expr_for_einsum_plans(*lo, wctx, local_regions, in_params, state);
        }
        Expr::Binary { lhs, rhs, .. } => {
            walk_expr_for_einsum_plans(*lhs, wctx, local_regions, in_params, state);
            walk_expr_for_einsum_plans(*rhs, wctx, local_regions, in_params, state);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                walk_expr_for_einsum_plans(v, wctx, local_regions, in_params, state);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            walk_expr_for_einsum_plans(*scrutinee, wctx, local_regions, in_params, state);
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    walk_expr_for_einsum_plans(pe, wctx, local_regions, in_params, state);
                }
                walk_expr_for_einsum_plans(arm.value, wctx, local_regions, in_params, state);
            }
        }
        Expr::Query { source, stages } => {
            walk_expr_for_einsum_plans(*source, wctx, local_regions, in_params, state);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    walk_expr_for_einsum_plans(rhs, wctx, local_regions, in_params, state);
                }
                walk_expr_for_einsum_plans(st.lambda_body, wctx, local_regions, in_params, state);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    walk_expr_for_einsum_plans(*e, wctx, local_regions, in_params, state);
                }
            }
        }
        Expr::Lambda { params, body } => {
            let mut inner_regs = local_regions.clone();
            for p in params {
                let pname = arena.text.resolve(p.name).to_string();
                if let Some(tr) = &p.ty {
                    let resolved = unwrap_alias_type_ref(tr, wctx.type_aliases).name;
                    if wctx.region_index.contains_key(&resolved) {
                        inner_regs.insert(pname, resolved);
                    } else {
                        inner_regs.remove(&pname);
                    }
                } else {
                    inner_regs.remove(&pname);
                }
            }
            match body {
                LambdaBody::Expr(e) => {
                    walk_expr_for_einsum_plans(*e, wctx, &inner_regs, in_params, state)
                }
                LambdaBody::Block(stmts) => {
                    walk_stmts_for_einsum_plans(stmts, wctx, &mut inner_regs, in_params, state)
                }
            }
        }
        _ => {}
    }
}

fn stmts_contain_p29d_call(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> bool {
    stmts.iter().any(|&sid| {
        if arena.ghost_stmts.contains(&sid) {
            return false;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => expr_contains_p29d_call(*init, arena),
            Stmt::Assign { target, value, .. } => {
                expr_contains_p29d_call(*target, arena) || expr_contains_p29d_call(*value, arena)
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => expr_contains_p29d_call(*e, arena),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                    stmts_contain_p29d_call(
                        if selected { then_body } else { else_body },
                        arena,
                        comptime_branches,
                    )
                } else {
                    expr_contains_p29d_call(*cond, arena)
                        || stmts_contain_p29d_call(then_body, arena, comptime_branches)
                        || stmts_contain_p29d_call(else_body, arena, comptime_branches)
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                expr_contains_p29d_call(*init, arena)
                    || stmts_contain_p29d_call(body, arena, comptime_branches)
                    || stmts_contain_p29d_call(else_body, arena, comptime_branches)
            }
            Stmt::Switch { scrutinee, arms } => {
                expr_contains_p29d_call(*scrutinee, arena)
                    || arms.iter().any(|a| {
                        (match a.pattern {
                            SwitchPattern::Expr(pe) => expr_contains_p29d_call(pe, arena),
                            _ => false,
                        }) || stmts_contain_p29d_call(&a.body, arena, comptime_branches)
                    })
            }
            Stmt::While { cond, body } => {
                expr_contains_p29d_call(*cond, arena)
                    || stmts_contain_p29d_call(body, arena, comptime_branches)
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                init.is_some_and(|i| stmts_contain_p29d_call(&[i], arena, comptime_branches))
                    || cond.is_some_and(|c| expr_contains_p29d_call(c, arena))
                    || step.is_some_and(|s| stmts_contain_p29d_call(&[s], arena, comptime_branches))
                    || stmts_contain_p29d_call(body, arena, comptime_branches)
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                expr_contains_p29d_call(*start, arena)
                    || expr_contains_p29d_call(*end, arena)
                    || stmts_contain_p29d_call(body, arena, comptime_branches)
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                stmts_contain_p29d_call(body, arena, comptime_branches)
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                expr_contains_p29d_call(*region_expr, arena)
                    || stmts_contain_p29d_call(body, arena, comptime_branches)
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => false,
        }
    })
}

fn expr_contains_p29d_call(expr_id: ExprId, arena: &AstArena) -> bool {
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped_expr(*callee, arena);
            match arena.expr(cu) {
                Expr::Ident(sym)
                    if matches!(arena.text.resolve(*sym), "Grad" | "GradBackward" | "einsum") =>
                {
                    return true;
                }
                Expr::Field { field, .. } if arena.text.resolve(*field) == "ZeroGrads" => {
                    return true;
                }
                _ => {}
            }
            expr_contains_p29d_call(*callee, arena)
                || args.iter().any(|&a| expr_contains_p29d_call(a, arena))
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => expr_contains_p29d_call(*base, arena),
        Expr::BitIndex { base, bit } => {
            expr_contains_p29d_call(*base, arena) || expr_contains_p29d_call(*bit, arena)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_contains_p29d_call(*base, arena)
                || expr_contains_p29d_call(*hi, arena)
                || expr_contains_p29d_call(*lo, arena)
        }
        Expr::Binary { lhs, rhs, .. } => {
            expr_contains_p29d_call(*lhs, arena) || expr_contains_p29d_call(*rhs, arena)
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .any(|&(_, v)| expr_contains_p29d_call(v, arena)),
        Expr::Switch { scrutinee, arms } => {
            expr_contains_p29d_call(*scrutinee, arena)
                || arms.iter().any(|a| {
                    (match a.pattern {
                        SwitchPattern::Expr(pe) => expr_contains_p29d_call(pe, arena),
                        _ => false,
                    }) || expr_contains_p29d_call(a.value, arena)
                })
        }
        Expr::Query { source, stages } => {
            expr_contains_p29d_call(*source, arena)
                || stages.iter().any(|st| {
                    st.rhs_region
                        .is_some_and(|r| expr_contains_p29d_call(r, arena))
                        || expr_contains_p29d_call(st.lambda_body, arena)
                })
        }
        Expr::InterpStr(parts) => parts.iter().any(|p| match p {
            InterpPart::Expr(e) => expr_contains_p29d_call(*e, arena),
            InterpPart::Literal(_) => false,
        }),
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => expr_contains_p29d_call(*e, arena),
            LambdaBody::Block(stmts) => stmts_contain_p29d_call(stmts, arena, &BTreeMap::new()),
        },
        _ => false,
    }
}

struct RecomputeEffCtx<'a> {
    base: super::EffectCtx<'a>,
    autodiff_plans: &'a BTreeMap<String, AutoDiffFnPlan>,
    einsum_plans: &'a BTreeMap<ExprId, EinsumPlan>,
}

fn collect_stmt_effects_p29d(
    stmt_id: StmtId,
    rctx: &RecomputeEffCtx<'_>,
    param_region: &mut BTreeMap<String, String>,
    cursor_region: &mut BTreeMap<String, String>,
    effects: &mut BTreeSet<ColumnEffect>,
    calls: &mut Vec<CallEdge>,
) {
    let arena = &rctx.base.module.arena;
    if arena.ghost_stmts.contains(&stmt_id) {
        return;
    }
    match arena.stmt(stmt_id) {
        Stmt::Parallel(branches) => {
            for &s in branches {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Foreach {
            var,
            region_expr,
            body,
            ..
        } => {
            let target = super::resolve_region_name(*region_expr, arena, param_region);
            let vname = arena.text.resolve(*var).to_string();
            let prev = cursor_region.insert(vname.clone(), target);
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
            if let Some(old) = prev {
                cursor_region.insert(vname, old);
            } else {
                cursor_region.remove(&vname);
            }
        }
        Stmt::Assign { target, op, value } => {
            if let Some((pl, col)) = super::resolve_field_access(*target, arena, cursor_region) {
                if !matches!(op, AssignOp::Assign) {
                    super::record_column_read_effect(rctx.base.regions, &pl, &col, effects);
                }
                super::record_column_write_effect(rctx.base.regions, &pl, &col, effects);
            } else if let Some((pl, col, id_expr)) =
                super::resolve_indexed_field_access(*target, arena, param_region)
            {
                if !matches!(op, AssignOp::Assign) {
                    super::record_column_read_effect(rctx.base.regions, &pl, &col, effects);
                }
                super::record_column_write_effect(rctx.base.regions, &pl, &col, effects);
                collect_expr_effects_p29d(
                    id_expr,
                    rctx,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
            }
            collect_expr_effects_p29d(*value, rctx, param_region, cursor_region, effects, calls);
        }
        Stmt::VarDecl { name, init, .. } => {
            if let Some(pl_name) = super::extract_region_init_name(*init, arena) {
                let resolved = super::resolve_region_alias_name(pl_name, rctx.base.module);
                if rctx.base.regions.iter().any(|pl| pl.name == resolved) {
                    param_region.insert(arena.text.resolve(*name).to_string(), resolved);
                }
            }
            collect_expr_effects_p29d(*init, rctx, param_region, cursor_region, effects, calls);
        }
        Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
            collect_expr_effects_p29d(*e, rctx, param_region, cursor_region, effects, calls);
        }
        Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            if arena.comptime_if_stmts.contains(&stmt_id) {
                let selected = rctx
                    .base
                    .comptime_branches
                    .get(&stmt_id)
                    .copied()
                    .unwrap_or(false);
                for &s in if selected { then_body } else { else_body } {
                    collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
                }
                return;
            }
            collect_expr_effects_p29d(*cond, rctx, param_region, cursor_region, effects, calls);
            if let Some((cursor_var, pl_name, negated)) =
                super::extract_try_get_cursor(*cond, arena, param_region)
            {
                if negated {
                    for &s in then_body {
                        collect_stmt_effects_p29d(
                            s,
                            rctx,
                            param_region,
                            cursor_region,
                            effects,
                            calls,
                        );
                    }
                    cursor_region.insert(cursor_var, pl_name);
                    for &s in else_body {
                        collect_stmt_effects_p29d(
                            s,
                            rctx,
                            param_region,
                            cursor_region,
                            effects,
                            calls,
                        );
                    }
                } else {
                    let prev = cursor_region.insert(cursor_var.clone(), pl_name);
                    for &s in then_body {
                        collect_stmt_effects_p29d(
                            s,
                            rctx,
                            param_region,
                            cursor_region,
                            effects,
                            calls,
                        );
                    }
                    if let Some(old) = prev {
                        cursor_region.insert(cursor_var, old);
                    } else {
                        cursor_region.remove(&cursor_var);
                    }
                    for &s in else_body {
                        collect_stmt_effects_p29d(
                            s,
                            rctx,
                            param_region,
                            cursor_region,
                            effects,
                            calls,
                        );
                    }
                }
                return;
            }
            for &s in then_body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
            for &s in else_body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            collect_expr_effects_p29d(*init, rctx, param_region, cursor_region, effects, calls);
            let var_name = arena.text.resolve(*var).to_string();
            let prev = if let Some(pl) = super::extract_region_get_call(*init, arena, param_region)
            {
                Some(cursor_region.insert(var_name.clone(), pl))
            } else {
                cursor_region.remove(&var_name).map(Some)
            };
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
            match prev {
                Some(Some(old)) => {
                    cursor_region.insert(var_name, old);
                }
                Some(None) => {
                    cursor_region.remove(&var_name);
                }
                None => {}
            }
            for &s in else_body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Switch { scrutinee, arms } => {
            collect_expr_effects_p29d(
                *scrutinee,
                rctx,
                param_region,
                cursor_region,
                effects,
                calls,
            );
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_expr_effects_p29d(
                        pe,
                        rctx,
                        param_region,
                        cursor_region,
                        effects,
                        calls,
                    );
                }
                for &s in &arm.body {
                    collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
                }
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_effects_p29d(*cond, rctx, param_region, cursor_region, effects, calls);
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(i) = init {
                collect_stmt_effects_p29d(*i, rctx, param_region, cursor_region, effects, calls);
            }
            if let Some(c) = cond {
                collect_expr_effects_p29d(*c, rctx, param_region, cursor_region, effects, calls);
            }
            if let Some(st) = step {
                collect_stmt_effects_p29d(*st, rctx, param_region, cursor_region, effects, calls);
            }
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::ForRange {
            start, end, body, ..
        } => {
            collect_expr_effects_p29d(*start, rctx, param_region, cursor_region, effects, calls);
            collect_expr_effects_p29d(*end, rctx, param_region, cursor_region, effects, calls);
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Defer { body } => {
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Snapshot { region_expr, body } => {
            collect_expr_effects_p29d(
                *region_expr,
                rctx,
                param_region,
                cursor_region,
                effects,
                calls,
            );
            let target = super::resolve_region_name(*region_expr, arena, param_region);
            effects.insert(ColumnEffect {
                region: target,
                column: "*".to_string(),
                access: ColumnAccess::Destroy,
            });
            for &s in body {
                collect_stmt_effects_p29d(s, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::GhostBlock(_) => {}
    }
}

fn collect_expr_effects_p29d(
    expr_id: ExprId,
    rctx: &RecomputeEffCtx<'_>,
    param_region: &BTreeMap<String, String>,
    cursor_region: &mut BTreeMap<String, String>,
    effects: &mut BTreeSet<ColumnEffect>,
    calls: &mut Vec<CallEdge>,
) {
    let arena = &rctx.base.module.arena;
    if let Expr::Call { callee, args } = arena.expr(expr_id) {
        let cu = unwrap_grouped_expr(*callee, arena);
        match arena.expr(cu) {
            Expr::Field { base, field } if arena.text.resolve(*field) == "ZeroGrads" => {
                let bu = unwrap_grouped_expr(*base, arena);
                let pl = super::resolve_region_name(bu, arena, param_region);
                if let Some(reg) = rctx.base.regions.iter().find(|r| r.name == pl) {
                    for col in &reg.columns {
                        if col.is_synthesized_grad_for.is_some() {
                            super::record_column_write_effect(
                                rctx.base.regions,
                                &pl,
                                &col.name,
                                effects,
                            );
                        }
                    }
                }
                for &a in args {
                    collect_expr_effects_p29d(a, rctx, param_region, cursor_region, effects, calls);
                }
                return;
            }
            Expr::Ident(sym) => {
                let cname = arena.text.resolve(*sym);
                if cname == "Grad" {
                    for &a in args.iter().skip(1) {
                        collect_expr_effects_p29d(
                            a,
                            rctx,
                            param_region,
                            cursor_region,
                            effects,
                            calls,
                        );
                    }
                    return;
                }
                if cname == "GradBackward" {
                    if args.len() >= 2 {
                        let fn_u = unwrap_grouped_expr(args[0], arena);
                        let reg_u = unwrap_grouped_expr(args[1], arena);
                        let target_reg = super::resolve_region_name(reg_u, arena, param_region);
                        if let Expr::Ident(fn_sym) = arena.expr(fn_u) {
                            let kname = arena.text.resolve(*fn_sym);
                            if let Some(plan) = rctx.autodiff_plans.get(kname) {
                                for c in &plan.read_primal_cols {
                                    super::record_column_read_effect(
                                        rctx.base.regions,
                                        &target_reg,
                                        c,
                                        effects,
                                    );
                                }
                                for gc in &plan.read_grad_out_cols {
                                    super::record_column_read_effect(
                                        rctx.base.regions,
                                        &target_reg,
                                        gc,
                                        effects,
                                    );
                                }
                                for gc in &plan.write_grad_in_cols {
                                    super::record_column_write_effect(
                                        rctx.base.regions,
                                        &target_reg,
                                        gc,
                                        effects,
                                    );
                                }
                            }
                        }
                        for &a in args.iter().skip(2) {
                            collect_expr_effects_p29d(
                                a,
                                rctx,
                                param_region,
                                cursor_region,
                                effects,
                                calls,
                            );
                        }
                    }
                    return;
                }
                if cname == "einsum" {
                    if let Some(eplan) = rctx.einsum_plans.get(&expr_id) {
                        for (in_reg, in_col) in eplan.input_regions.iter().zip(&eplan.input_cols) {
                            super::record_column_read_effect(
                                rctx.base.regions,
                                in_reg,
                                in_col,
                                effects,
                            );
                        }
                        if let (Some(out_reg), Some(out_col)) =
                            (&eplan.output_region, &eplan.output_col)
                        {
                            super::record_column_write_effect(
                                rctx.base.regions,
                                out_reg,
                                out_col,
                                effects,
                            );
                        }
                    }
                    return;
                }
            }
            _ => {}
        }
    }

    // Fallback: delegate non-P2.9D expressions recursively while ensuring nested P2.9D subexpressions
    // are intercepted instead of hitting `collect_expr_reads`'s opaque-closure fallback.
    match arena.expr(expr_id) {
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => {
            if !expr_contains_p29d_call(expr_id, arena) {
                super::collect_expr_reads(
                    expr_id,
                    rctx.base,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
            } else {
                collect_expr_effects_p29d(*base, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            if !expr_contains_p29d_call(expr_id, arena) {
                super::collect_expr_reads(
                    expr_id,
                    rctx.base,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
            } else {
                collect_expr_effects_p29d(*lhs, rctx, param_region, cursor_region, effects, calls);
                collect_expr_effects_p29d(*rhs, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::Call { callee, args } => {
            if !expr_contains_p29d_call(expr_id, arena) {
                super::collect_expr_reads(
                    expr_id,
                    rctx.base,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
            } else {
                let cu = unwrap_grouped_expr(*callee, arena);
                if let Expr::Ident(fn_sym) = arena.expr(cu) {
                    let callee_name = arena.text.resolve(*fn_sym);
                    if let Some(callee_fn) = rctx
                        .base
                        .module
                        .functions
                        .iter()
                        .find(|f| f.name == callee_name)
                    {
                        let mut region_remap = BTreeMap::new();
                        for (idx, param) in callee_fn.params.iter().enumerate() {
                            if let Some(&arg_id) = args.get(idx) {
                                if let Expr::Ident(arg_sym) = arena.expr(arg_id) {
                                    let arg_name = arena.text.resolve(*arg_sym);
                                    if let Some(caller_pl) = param_region.get(arg_name) {
                                        if let Some(wp) = callee_fn
                                            .where_preds
                                            .iter()
                                            .find(|w| w.param == param.ty.name && w.is_has)
                                        {
                                            region_remap
                                                .insert(wp.target.clone(), caller_pl.clone());
                                        }
                                    }
                                }
                            }
                        }
                        calls.push(CallEdge {
                            callee: callee_name.to_string(),
                            region_remap,
                        });
                    }
                } else if let Expr::Field { base, field } = arena.expr(cu) {
                    if let Some(recv_var) = extract_ident_name(*base, arena) {
                        if let Some(recv_reg) = param_region.get(recv_var) {
                            let mname = arena.text.resolve(*field);
                            calls.push(CallEdge {
                                callee: format!("{recv_reg}.{mname}"),
                                region_remap: BTreeMap::new(),
                            });
                        }
                    }
                }
                collect_expr_effects_p29d(
                    *callee,
                    rctx,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
                for &a in args {
                    collect_expr_effects_p29d(a, rctx, param_region, cursor_region, effects, calls);
                }
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_expr_effects_p29d(v, rctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_effects_p29d(
                *scrutinee,
                rctx,
                param_region,
                cursor_region,
                effects,
                calls,
            );
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_expr_effects_p29d(
                        pe,
                        rctx,
                        param_region,
                        cursor_region,
                        effects,
                        calls,
                    );
                }
                collect_expr_effects_p29d(
                    arm.value,
                    rctx,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_expr_effects_p29d(
                        *e,
                        rctx,
                        param_region,
                        cursor_region,
                        effects,
                        calls,
                    );
                }
            }
        }
        _ => {
            super::collect_expr_reads(
                expr_id,
                rctx.base,
                param_region,
                cursor_region,
                effects,
                calls,
            );
        }
    }
}

struct RecomputePlanCtx<'a> {
    module: &'a Module,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    regions: &'a [DirRegion],
    autodiff_plans: &'a BTreeMap<String, AutoDiffFnPlan>,
    einsum_plans: &'a BTreeMap<ExprId, EinsumPlan>,
}

fn recompute_callable_direct_effects_p29d(
    func: &FnDecl,
    self_region: Option<&str>,
    pctx: &RecomputePlanCtx<'_>,
) -> (BTreeSet<ColumnEffect>, Vec<CallEdge>) {
    let mut effects = BTreeSet::new();
    let mut calls = Vec::new();
    let mut param_region = BTreeMap::new();
    if let Some(self_reg) = self_region {
        if pctx.regions.iter().any(|pl| pl.name == self_reg) {
            param_region.insert("self".to_string(), self_reg.to_string());
        }
    }
    let mut in_params = BTreeSet::new();
    for p in &func.params {
        if matches!(p.mode, ParamMode::In) {
            in_params.insert(p.name.clone());
        }
        let pname = super::resolve_region_alias_name(&p.ty.name, pctx.module);
        if pctx.regions.iter().any(|pl| pl.name == pname) {
            param_region.insert(p.name.clone(), pname);
        } else if let Some(wp) = func
            .where_preds
            .iter()
            .find(|w| w.param == p.ty.name && w.is_has)
        {
            param_region.insert(p.name.clone(), wp.target.clone());
        }
    }
    if let FnBody::Block(stmts) = &func.body {
        let mut cursor_region = BTreeMap::new();
        let rctx = RecomputeEffCtx {
            base: super::EffectCtx {
                module: pctx.module,
                comptime_branches: pctx.comptime_branches,
                regions: pctx.regions,
                in_params: &in_params,
            },
            autodiff_plans: pctx.autodiff_plans,
            einsum_plans: pctx.einsum_plans,
        };
        for &sid in stmts {
            collect_stmt_effects_p29d(
                sid,
                &rctx,
                &mut param_region,
                &mut cursor_region,
                &mut effects,
                &mut calls,
            );
        }
    }
    (effects, calls)
}

#[allow(clippy::too_many_arguments)]
pub fn plan_autodiff_and_einsum(
    module: &Module,
    policy: &DirPolicy,
    regions: &mut [DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    const_values: &BTreeMap<String, ConstValue>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &mut BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    fn_index: &BTreeMap<String, usize>,
    diags: &mut DiagnosticBag,
) -> (
    BTreeMap<String, AutoDiffFnPlan>,
    BTreeMap<ExprId, EinsumPlan>,
) {
    let mut local_impl_effects = BTreeMap::new();
    plan_autodiff_and_einsum_with_impls(
        module,
        policy,
        regions,
        region_index,
        type_aliases,
        const_values,
        comptime_branches,
        expr_types,
        functions,
        fn_index,
        &mut local_impl_effects,
        diags,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn plan_autodiff_and_einsum_with_impls(
    module: &Module,
    _policy: &DirPolicy,
    regions: &mut [DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    _const_values: &BTreeMap<String, ConstValue>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &mut BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    _fn_index: &BTreeMap<String, usize>,
    impl_method_effects: &mut BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) -> (
    BTreeMap<String, AutoDiffFnPlan>,
    BTreeMap<ExprId, EinsumPlan>,
) {
    let had_prior_errors = diags.has_errors();

    let autodiff_plans = validate_and_plan_diff_functions(
        module,
        regions,
        region_index,
        type_aliases,
        comptime_branches,
        functions,
        diags,
    );

    let mut unit_table = resolve_module_unit_table(module);
    let mut einsum_plans = BTreeMap::new();
    let wctx = PlanWalkCtx {
        module,
        regions,
        region_index,
        type_aliases,
        comptime_branches,
        had_prior_errors,
    };

    let mut walk_state = EinsumWalkState {
        unit_table: &mut unit_table,
        expr_types,
        einsum_plans: &mut einsum_plans,
        diags,
    };

    for dfn in functions.iter() {
        let func = &module.functions[dfn.ast_index];
        let FnBody::Block(ref stmts) = func.body else {
            continue;
        };
        let mut local_regions = BTreeMap::new();
        let mut in_params = BTreeSet::new();
        for p in &func.params {
            if matches!(p.mode, ParamMode::In) {
                in_params.insert(p.name.clone());
            }
            let rname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
            if region_index.contains_key(&rname) {
                local_regions.insert(p.name.clone(), rname);
            }
        }
        walk_stmts_for_einsum_plans(
            stmts,
            &wctx,
            &mut local_regions,
            &in_params,
            &mut walk_state,
        );
    }

    for imp in &module.implements {
        let target_ty = super::resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let FnBody::Block(ref stmts) = method.body else {
                continue;
            };
            let mut local_regions = BTreeMap::new();
            if region_index.contains_key(&target_ty) {
                local_regions.insert("self".to_string(), target_ty.clone());
            }
            let mut in_params = BTreeSet::new();
            for p in &method.params {
                if matches!(p.mode, ParamMode::In) {
                    in_params.insert(p.name.clone());
                }
                let rname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
                if region_index.contains_key(&rname) {
                    local_regions.insert(p.name.clone(), rname);
                }
            }
            walk_stmts_for_einsum_plans(
                stmts,
                &wctx,
                &mut local_regions,
                &in_params,
                &mut walk_state,
            );
        }
    }

    // Recompute accurate DIR column effects for any top-level function or `implement` method
    // directly or transitively invoking `ZeroGrads`, `Grad`, `GradBackward`, or `einsum`
    // (removing Pass 1's opaque-closure wildcards).
    let mut direct_p29d_keys = BTreeSet::new();
    for dfn in functions.iter() {
        let func = &module.functions[dfn.ast_index];
        if let FnBody::Block(ref stmts) = func.body {
            if stmts_contain_p29d_call(stmts, &module.arena, comptime_branches) {
                direct_p29d_keys.insert(dfn.name.clone());
            }
        }
    }
    let mut impl_method_keys = Vec::new();
    for imp in &module.implements {
        let target_ty = super::resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let key = format!("{target_ty}.{}", method.name);
            if let FnBody::Block(ref stmts) = method.body {
                if stmts_contain_p29d_call(stmts, &module.arena, comptime_branches) {
                    direct_p29d_keys.insert(key.clone());
                }
            }
            impl_method_keys.push((key, target_ty.clone(), method));
        }
    }

    if !direct_p29d_keys.is_empty() {
        let pctx = RecomputePlanCtx {
            module,
            comptime_branches,
            regions,
            autodiff_plans: &autodiff_plans,
            einsum_plans: &einsum_plans,
        };
        let mut fn_edges: BTreeMap<String, Vec<CallEdge>> = BTreeMap::new();
        let mut recomputed_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();

        for dfn in functions.iter() {
            let func = &module.functions[dfn.ast_index];
            let (effs, edges) = recompute_callable_direct_effects_p29d(func, None, &pctx);
            fn_edges.insert(dfn.name.clone(), edges);
            recomputed_effects.insert(dfn.name.clone(), effs);
        }
        for (key, target_ty, method) in &impl_method_keys {
            let (effs, edges) =
                recompute_callable_direct_effects_p29d(method, Some(target_ty.as_str()), &pctx);
            fn_edges.entry(key.clone()).or_default().extend(edges);
            recomputed_effects
                .entry(key.clone())
                .or_default()
                .extend(effs);
        }

        let mut affected = direct_p29d_keys;
        loop {
            let mut grew = false;
            for (caller, edges) in &fn_edges {
                if !affected.contains(caller) && edges.iter().any(|e| affected.contains(&e.callee))
                {
                    affected.insert(caller.clone());
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }

        for dfn in functions.iter() {
            if !affected.contains(&dfn.name) {
                recomputed_effects.insert(dfn.name.clone(), dfn.inferred_effects.clone());
            }
        }
        for (key, _, _) in &impl_method_keys {
            if !affected.contains(key) {
                if let Some(existing) = impl_method_effects.get(key) {
                    recomputed_effects.insert(key.clone(), existing.clone());
                }
            }
        }

        loop {
            let mut changed = false;
            for caller in &affected {
                let Some(edges) = fn_edges.get(caller) else {
                    continue;
                };
                let mut additions = Vec::new();
                for edge in edges {
                    if let Some(callee_effs) = recomputed_effects.get(&edge.callee) {
                        let caller_effs = recomputed_effects.get(caller);
                        for eff in callee_effs {
                            let mapped_region = edge
                                .region_remap
                                .get(&eff.region)
                                .cloned()
                                .unwrap_or_else(|| eff.region.clone());
                            let mut expanded = BTreeSet::new();
                            super::expand_mapped_column_effect(
                                regions,
                                mapped_region,
                                &eff.column,
                                eff.access,
                                &mut expanded,
                            );
                            for prop in expanded {
                                if caller_effs.is_none_or(|cur| !cur.contains(&prop)) {
                                    additions.push(prop);
                                }
                            }
                        }
                    }
                }
                if !additions.is_empty() {
                    changed = true;
                    let entry = recomputed_effects.entry(caller.clone()).or_default();
                    for eff in additions {
                        entry.insert(eff);
                    }
                }
            }
            if !changed {
                break;
            }
        }

        for dfn in functions.iter_mut() {
            if affected.contains(&dfn.name) {
                if let Some(effs) = recomputed_effects.remove(&dfn.name) {
                    dfn.inferred_effects = effs;
                }
            }
        }
        for (key, _, _) in &impl_method_keys {
            if affected.contains(key) {
                if let Some(effs) = recomputed_effects.remove(key) {
                    impl_method_effects.insert(key.clone(), effs);
                }
            }
        }
    }

    (autodiff_plans, einsum_plans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::parser::parse_module;

    fn lower_src(src: &str) -> (crate::DirModule, DiagnosticBag) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        (dir, diags)
    }

    fn has_code(diags: &DiagnosticBag, code: &str) -> bool {
        diags.items().iter().any(|d| d.code == code)
    }

    #[test]
    fn synthesizes_diff_grad_columns_and_tracks_column_effects() {
        let src = r#"
namespace AD.Basic;

region Particles[32] {
    [Diff]
    f64 Pos;
    f64 Mass;
    [Diff]
    f64 Loss;
}

[Diff]
f64 Cubic(f64 x, f64 scale) {
    var sq = x * x;
    return scale * sq * x;
}

[Diff]
void SpringLoss(Particles r, f64 k) {
    foreach (var e in r) {
        var d = e.Pos - 2.0;
        e.Loss = 0.5 * k * e.Mass * d * d;
    }
}

void SeedLossGrad(Particles r) {
    r.ZeroGrads();
    foreach (var e in r) {
        e.GradLoss = 1.0;
    }
}

void RunBwd(Particles r, f64 k) {
    GradBackward(SpringLoss, r, k);
}

i32 Main() {
    using var p = Particles.Init();
    var g = Grad(Cubic, 3.0, 2.0);
    SpringLoss(p, g);
    SeedLossGrad(p);
    RunBwd(p, g);
    return 0;
}
"#;
        let (dir, diags) = lower_src(src);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {:?}",
            diags.items()
        );

        let reg = &dir.regions[dir.region_index["Particles"]];
        assert_eq!(reg.physical_col_count(), 5);
        let pos_col = reg.columns.iter().find(|c| c.name == "Pos").unwrap();
        assert!(pos_col.is_diff);
        assert_eq!(pos_col.diff_grad_col.as_deref(), Some("GradPos"));

        let grad_pos = reg.columns.iter().find(|c| c.name == "GradPos").unwrap();
        assert_eq!(grad_pos.is_synthesized_grad_for.as_deref(), Some("Pos"));
        assert!(grad_pos.physical_index.is_some());
        assert!(grad_pos.derived_expr.is_none());

        let cubic_plan = &dir.autodiff_fn_plans["Cubic"];
        assert_eq!(cubic_plan.kind, AutoDiffFnKind::ScalarForward);
        assert_eq!(cubic_plan.adjoint_c_name, "dk_grad_Cubic");

        let bwd_plan = &dir.autodiff_fn_plans["SpringLoss"];
        assert_eq!(bwd_plan.kind, AutoDiffFnKind::ColumnarReverse);
        assert_eq!(bwd_plan.adjoint_c_name, "dk_grad_bwd_SpringLoss");
        assert_eq!(bwd_plan.read_primal_cols, vec!["Mass", "Pos"]);
        assert_eq!(bwd_plan.read_grad_out_cols, vec!["GradLoss"]);
        assert_eq!(bwd_plan.write_grad_in_cols, vec!["GradPos"]);

        let run_bwd_fn = &dir.functions[dir.fn_index["RunBwd"]];
        assert!(run_bwd_fn.inferred_effects.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "Pos".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(run_bwd_fn.inferred_effects.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "GradLoss".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(run_bwd_fn.inferred_effects.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "GradPos".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(!run_bwd_fn
            .inferred_effects
            .iter()
            .any(|e| e.access == ColumnAccess::Destroy));
    }

    #[test]
    fn rejects_invalid_diff_columns_collisions_and_in_region_mutations() {
        let bad_col = r#"
namespace AD.BadCol;
region Bad[8] {
    [Diff]
    i32 Count;
}
"#;
        let (_, d1) = lower_src(bad_col);
        assert!(has_code(&d1, "DK-E325"));

        let collision = r#"
namespace AD.Collision;
region Collide[8] {
    [Diff]
    f64 Pos;
    f64 GradPos;
}
"#;
        let (_, d2) = lower_src(collision);
        assert!(has_code(&d2, "DK-E325"));

        let bad_fn = r#"
namespace AD.BadFn;
region R[8] {
    [Diff]
    f64 X;
}
[Diff]
void SpawnInDiff(R r) {
    _ = r.Spawn();
}
"#;
        let (_, d3) = lower_src(bad_fn);
        assert!(has_code(&d3, "DK-E325"));

        let in_zero = r#"
namespace AD.InZero;
region R[8] {
    [Diff]
    f64 X;
}
void BadZero(in R r) {
    r.ZeroGrads();
}
"#;
        let (_, d4) = lower_src(in_zero);
        assert!(has_code(&d4, "DK-E306"));
    }

    #[test]
    fn validates_shape_and_unit_checked_einsum_contractions() {
        let ok_src = r#"
namespace Tensor.Units;

unit Meters;
unit Seconds;
unit Velocity = Meters / Seconds;

[Shape(2, 3)]
region VelMat[6] {
    f64<Velocity> Val;
}

[Shape(3, 4)]
region TimeMat[12] {
    f64<Seconds> Val;
}

[Shape(2, 4)]
region DistMat[8] {
    f64<Meters> Val;
}

region VecM[4] {
    f64<Meters> Val;
}

void Forward(in VelMat a, in TimeMat b, DistMat c) {
    einsum("ik,kj->ij", a, b, c);
}

f64<Meters> DotProduct(in VelMat v, in TimeMat t, in VecM vec) {
    using var c = DistMat.Init();
    einsum("ik,kj->ij", v, t, c);
    var sq = einsum("i,i->", vec, vec);
    return (einsum("ij,ij->", c, c) + sq) / 1.0<Meters>;
}
"#;
        let (dir, diags) = lower_src(ok_src);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {:?}",
            diags.items()
        );
        assert_eq!(
            dir.regions[dir.region_index["VelMat"]].tensor_shape,
            Some(vec![2, 3])
        );
        assert_eq!(dir.einsum_plans.len(), 4);
        let fwd_fn = &dir.functions[dir.fn_index["Forward"]];
        assert!(fwd_fn.inferred_effects.contains(&ColumnEffect {
            region: "VelMat".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(fwd_fn.inferred_effects.contains(&ColumnEffect {
            region: "DistMat".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Write,
        }));
    }

    #[test]
    fn rejects_shape_dim_unit_and_in_output_einsum_errors() {
        let bad_shape = r#"
namespace Tensor.BadShape;
[Shape(3, 4)]
region Mat[10] {
    f64 Val;
}
"#;
        let (_, d1) = lower_src(bad_shape);
        assert!(has_code(&d1, "DK-E325"));

        let bad_dim = r#"
namespace Tensor.BadDim;
[Shape(2, 3)]
region A[6] { f64 Val; }
[Shape(4, 2)]
region B[8] { f64 Val; }
[Shape(2, 2)]
region C[4] { f64 Val; }
void Test(in A a, in B b, C c) {
    einsum("ik,kj->ij", a, b, c);
}
"#;
        let (_, d2) = lower_src(bad_dim);
        assert!(has_code(&d2, "DK-E325"));

        let bad_unit = r#"
namespace Tensor.BadUnit;
unit Meters;
unit Seconds;
[Shape(2, 2)]
region A[4] { f64<Meters> Val; }
[Shape(2, 2)]
region B[4] { f64<Seconds> Val; }
[Shape(2, 2)]
region C[4] { f64<Meters> Val; }
void Test(in A a, in B b, C c) {
    einsum("ik,kj->ij", a, b, c);
}
"#;
        let (_, d3) = lower_src(bad_unit);
        assert!(has_code(&d3, "DK-E312"));

        let bad_scalar_unit = r#"
namespace Tensor.BadScalarUnit;
unit Meters;
unit Seconds;
region VecM[4] { f64<Meters> Val; }
void Test(in VecM a, in VecM b) {
    f64<Seconds> wrong = einsum("i,i->", a, b);
    _ = wrong;
}
"#;
        let (_, d4) = lower_src(bad_scalar_unit);
        assert!(has_code(&d4, "DK-E312"));

        let bad_in_out = r#"
namespace Tensor.BadInOut;
[Shape(2, 2)]
region M[4] { f64 Val; }
void Test(in M a, in M b) {
    einsum("ij->ji", a, b);
}
"#;
        let (_, d5) = lower_src(bad_in_out);
        assert!(has_code(&d5, "DK-E306"));
    }

    #[test]
    fn rejects_mte_tensor_region_in_einsum() {
        let mte_src = r#"
namespace Tensor.MteBlocked;
[Mte, Shape(2, 2)]
region TaggedMat[4] { f64 Val; }
[Shape(2, 2)]
region PlainMat[4] { f64 Val; }
void Test(in TaggedMat a, PlainMat b) {
    einsum("ij->ji", a, b);
}
"#;
        let (_, diags) = lower_src(mte_src);
        assert!(
            has_code(&diags, "DK-E325"),
            "expected DK-E325 rejecting [Mte] tensor region, got {:?}",
            diags.items()
        );
    }

    #[test]
    fn impl_method_calling_zero_grads_and_einsum_records_impl_method_effects() {
        let src = r#"
namespace AD.ImplEffects;

region Particles[16] {
    [Diff]
    f64 Pos;
    [Diff]
    f64 Loss;
}

[Shape(2, 2)]
region MatA[4] {
    f64 Val;
}

[Shape(2, 2)]
region MatB[4] {
    f64 Val;
}

[Shape(2, 2)]
region MatC[4] {
    f64 Val;
}

interface GradOps {
    void ClearAndBackprop();
}

interface TensorOps {
    void MulInto(in MatA a, in MatB b);
}

[Diff]
void LossKernel(Particles r) {
    foreach (var e in r) {
        e.Loss = e.Pos * e.Pos;
    }
}

implement GradOps for Particles {
    void ClearAndBackprop() {
        self.ZeroGrads();
        GradBackward(LossKernel, self);
    }
}

implement TensorOps for MatC {
    void MulInto(in MatA a, in MatB b) {
        einsum("ik,kj->ij", a, b, self);
    }
}

void RunAll(Particles p, in MatA a, in MatB b, MatC c) {
    p.ClearAndBackprop();
    c.MulInto(a, b);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {:?}",
            diags.items()
        );

        // Verify `plan_autodiff_and_einsum_with_impls` populates `impl_method_effects`
        // directly AND strips stale Pass 1 opaque-closure wildcards (`column: "*"`).
        let mut regions = dir.regions.clone();
        let mut functions = dir.functions.clone();
        let mut expr_types = dir.expr_types.clone();
        let mut impl_effects = dir.impl_method_effects.clone();
        impl_effects
            .entry("Particles.ClearAndBackprop".to_string())
            .or_default()
            .insert(ColumnEffect {
                region: "Particles".to_string(),
                column: "*".to_string(),
                access: ColumnAccess::Write,
            });
        impl_effects
            .entry("MatC.MulInto".to_string())
            .or_default()
            .insert(ColumnEffect {
                region: "MatC".to_string(),
                column: "*".to_string(),
                access: ColumnAccess::Write,
            });
        let mut plan_diags = DiagnosticBag::new();
        let _ = plan_autodiff_and_einsum_with_impls(
            &module,
            &dir.policy,
            &mut regions,
            &dir.region_index,
            &dir.type_aliases,
            &dir.const_values,
            &dir.comptime_branches,
            &mut expr_types,
            &mut functions,
            &dir.fn_index,
            &mut impl_effects,
            &mut plan_diags,
        );
        assert!(!plan_diags.has_errors());

        let grad_effs = &impl_effects["Particles.ClearAndBackprop"];
        assert!(grad_effs.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "GradPos".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(grad_effs.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "GradLoss".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(!grad_effs.iter().any(|e| e.column == "*"));

        let mul_effs = &impl_effects["MatC.MulInto"];
        assert!(mul_effs.contains(&ColumnEffect {
            region: "MatA".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(mul_effs.contains(&ColumnEffect {
            region: "MatB".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(mul_effs.contains(&ColumnEffect {
            region: "MatC".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(!mul_effs.iter().any(|e| e.column == "*"));

        // Verify caller function `RunAll` receives exact propagated effects from both `implement` methods.
        let run_fn = &dir.functions[dir.fn_index["RunAll"]];
        assert!(run_fn.inferred_effects.contains(&ColumnEffect {
            region: "Particles".to_string(),
            column: "GradPos".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(run_fn.inferred_effects.contains(&ColumnEffect {
            region: "MatC".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(!run_fn.inferred_effects.iter().any(|e| e.column == "*"));
    }
}

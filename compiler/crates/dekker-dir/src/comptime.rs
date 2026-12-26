use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{BinaryOp, Expr, ExprId, Module, TypeRef, UnaryOp};
use std::fmt;

pub const MAX_COMPTIME_STEPS: usize = 10_000;
const MAX_COMPTIME_DEPTH: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstValue {
    Int(i128),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    NonConstant(String),
    Cycle(String),
    StepLimit,
    InvalidLiteral(String),
    TypeMismatch,
    Overflow,
    DivisionByZero,
    InvalidShift,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonConstant(what) => write!(f, "non-constant expression: {what}"),
            Self::Cycle(name) => write!(f, "cyclic constant definition involving `{name}`"),
            Self::StepLimit => write!(
                f,
                "compile-time expression exceeds the limit of {MAX_COMPTIME_STEPS} evaluation steps"
            ),
            Self::InvalidLiteral(lit) => write!(f, "invalid integer literal `{lit}`"),
            Self::TypeMismatch => {
                f.write_str("compile-time operator has incompatible operand types")
            }
            Self::Overflow => f.write_str("compile-time integer operation overflows"),
            Self::DivisionByZero => f.write_str("division by zero in compile-time expression"),
            Self::InvalidShift => f.write_str("compile-time shift count must be between 0 and 127"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstEvaluation {
    pub values: BTreeMap<String, ConstValue>,
    pub errors: Vec<(String, EvalError)>,
}

/// Evaluate one pure expression using the provided lexical constant bindings.
/// Identifiers absent from `env` are not compile-time values.
pub fn evaluate_expr(
    module: &Module,
    expr: ExprId,
    env: &BTreeMap<String, ConstValue>,
) -> Result<ConstValue, EvalError> {
    let shadowed = BTreeSet::new();
    let env_types = BTreeMap::new();
    Evaluator::new(module, env, &env_types, &shadowed, None).eval(expr)
}

/// Evaluate an expression using its declared integer width for wrapping and saturating ops.
pub fn evaluate_expr_typed(
    module: &Module,
    expr: ExprId,
    env: &BTreeMap<String, ConstValue>,
    ty: &TypeRef,
) -> Result<ConstValue, EvalError> {
    let shadowed = BTreeSet::new();
    let env_types = BTreeMap::new();
    let mut evaluator = Evaluator::new(module, env, &env_types, &shadowed, None);
    evaluator.eval_at(expr, 0, domain_from_type(ty), ty.unit.as_deref())
}

pub fn evaluate_expr_scoped(
    module: &Module,
    expr: ExprId,
    env: &BTreeMap<String, ConstValue>,
    shadowed: &BTreeSet<String>,
    ty: Option<&TypeRef>,
) -> Result<ConstValue, EvalError> {
    evaluate_expr_scoped_typed(module, expr, env, &BTreeMap::new(), shadowed, ty)
}

pub fn evaluate_expr_scoped_typed(
    module: &Module,
    expr: ExprId,
    env: &BTreeMap<String, ConstValue>,
    env_types: &BTreeMap<String, TypeRef>,
    shadowed: &BTreeSet<String>,
    ty: Option<&TypeRef>,
) -> Result<ConstValue, EvalError> {
    let mut alias_diags = dekker_front::diag::DiagnosticBag::new();
    let aliases = crate::refinement::resolve_type_aliases(module, &mut alias_diags);
    let unwrapped_ty = ty.map(|t| crate::refinement::unwrap_alias_type_ref(t, &aliases));
    let unwrapped_env: BTreeMap<String, TypeRef> = env_types
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                crate::refinement::unwrap_alias_type_ref(v, &aliases),
            )
        })
        .collect();
    let mut evaluator = Evaluator::new(module, env, &unwrapped_env, shadowed, None);
    evaluator.eval_at(
        expr,
        0,
        unwrapped_ty.as_ref().and_then(domain_from_type),
        unwrapped_ty.as_ref().and_then(|t| t.unit.as_deref()),
    )
}

/// Evaluate all module constants, resolving forward references and rejecting cycles.
pub fn evaluate_module_constants(module: &Module) -> ConstEvaluation {
    let mut alias_diags = dekker_front::diag::DiagnosticBag::new();
    let aliases = crate::refinement::resolve_type_aliases(module, &mut alias_diags);
    let mut defs = BTreeMap::new();
    for decl in &module.consts {
        let unwrapped = crate::refinement::unwrap_alias_type_ref(&decl.ty, &aliases);
        defs.entry(decl.name.clone())
            .or_insert_with(|| typed_def(decl.init, &unwrapped));
    }
    let empty_env = BTreeMap::new();
    let shadowed = BTreeSet::new();
    let empty_types = BTreeMap::new();
    let mut evaluator = Evaluator::new(module, &empty_env, &empty_types, &shadowed, Some(&defs));
    let mut values = BTreeMap::new();
    let mut errors = Vec::new();
    let mut reported = BTreeSet::new();
    for decl in &module.consts {
        match evaluator.eval_const(&decl.name, 0) {
            Ok(value) => {
                values.insert(decl.name.clone(), value);
            }
            Err(error) if reported.insert(decl.name.clone()) => {
                errors.push((decl.name.clone(), error));
            }
            Err(_) => {}
        }
    }
    ConstEvaluation { values, errors }
}

struct Evaluator<'a> {
    module: &'a Module,
    env: &'a BTreeMap<String, ConstValue>,
    env_types: &'a BTreeMap<String, TypeRef>,
    shadowed: &'a BTreeSet<String>,
    defs: Option<&'a BTreeMap<String, ConstDef>>,
    cache: BTreeMap<String, ConstValue>,
    active: BTreeSet<String>,
    steps: usize,
    const_depth: usize,
}

#[derive(Clone, Copy)]
struct IntDomain {
    signed: bool,
    bits: u8,
}

#[derive(Clone)]
struct ConstDef {
    expr: ExprId,
    domain: Option<IntDomain>,
    unit: Option<String>,
}

impl<'a> Evaluator<'a> {
    fn new(
        module: &'a Module,
        env: &'a BTreeMap<String, ConstValue>,
        env_types: &'a BTreeMap<String, TypeRef>,
        shadowed: &'a BTreeSet<String>,
        defs: Option<&'a BTreeMap<String, ConstDef>>,
    ) -> Self {
        Self {
            module,
            env,
            env_types,
            shadowed,
            defs,
            cache: BTreeMap::new(),
            active: BTreeSet::new(),
            steps: 0,
            const_depth: 0,
        }
    }

    fn step(&mut self, depth: usize) -> Result<(), EvalError> {
        if depth > MAX_COMPTIME_DEPTH || self.steps >= MAX_COMPTIME_STEPS {
            return Err(EvalError::StepLimit);
        }
        self.steps += 1;
        Ok(())
    }

    fn eval(&mut self, expr: ExprId) -> Result<ConstValue, EvalError> {
        self.eval_at(expr, 0, None, None)
    }

    fn eval_at(
        &mut self,
        id: ExprId,
        depth: usize,
        domain: Option<IntDomain>,
        target_unit: Option<&str>,
    ) -> Result<ConstValue, EvalError> {
        self.step(depth)?;
        match self.module.arena.expr(id).clone() {
            Expr::IntLit(raw) | Expr::FloatLit(raw) => {
                parse_integer_with_unit(&raw, target_unit).map(ConstValue::Int)
            }
            Expr::CharLit(value, _) => Ok(ConstValue::Int(i128::from(value))),
            Expr::BoolLit(value) => Ok(ConstValue::Bool(value)),
            Expr::Grouped(inner) => self.eval_at(inner, depth + 1, domain, target_unit),
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(sym).to_string();
                if let Some(value) = self.env.get(&name) {
                    return Ok(*value);
                }
                if self.shadowed.contains(&name) {
                    return Err(EvalError::NonConstant(name));
                }
                if self.defs.is_some_and(|defs| defs.contains_key(&name)) {
                    return self.eval_const(&name, depth + 1);
                }
                Err(EvalError::NonConstant(name))
            }
            Expr::Unary { op, rhs } => {
                if op == UnaryOp::Neg {
                    if let Expr::IntLit(raw) = self.module.arena.expr(rhs) {
                        if parse_unsigned_with_unit(raw, target_unit) == Some(1_u128 << 127) {
                            return Ok(ConstValue::Int(i128::MIN));
                        }
                    }
                }
                let value = self.eval_at(rhs, depth + 1, domain, target_unit)?;
                match (op, value) {
                    (UnaryOp::Neg, ConstValue::Int(n)) => {
                        let result = n.checked_neg().ok_or(EvalError::Overflow)?;
                        if let Some(domain) = domain {
                            ensure_in_domain(result, domain)?;
                        }
                        Ok(ConstValue::Int(result))
                    }
                    (UnaryOp::Not, ConstValue::Bool(b)) => Ok(ConstValue::Bool(!b)),
                    _ => Err(EvalError::TypeMismatch),
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                let domain = match domain {
                    Some(domain) => Some(domain),
                    None => self
                        .infer_domain(lhs, depth + 1)?
                        .or(self.infer_domain(rhs, depth + 1)?),
                };
                let left = self.eval_at(lhs, depth + 1, domain, target_unit)?;
                if op == BinaryOp::And && left == ConstValue::Bool(false) {
                    return Ok(ConstValue::Bool(false));
                }
                if op == BinaryOp::Or && left == ConstValue::Bool(true) {
                    return Ok(ConstValue::Bool(true));
                }
                let right = self.eval_at(rhs, depth + 1, domain, target_unit)?;
                eval_binary(op, left, right, domain)
            }

            _ => Err(EvalError::NonConstant("expression form".into())),
        }
    }

    fn infer_domain(&mut self, id: ExprId, depth: usize) -> Result<Option<IntDomain>, EvalError> {
        let mut pending = vec![(id, depth)];
        while let Some((id, depth)) = pending.pop() {
            self.step(depth)?;
            match self.module.arena.expr(id).clone() {
                Expr::Ident(sym) => {
                    let name = self.module.arena.text.resolve(sym);
                    if let Some(domain) = self
                        .env_types
                        .get(name)
                        .and_then(domain_from_type)
                        .or_else(|| {
                            self.defs
                                .and_then(|defs| defs.get(name))
                                .and_then(|def| def.domain)
                        })
                    {
                        return Ok(Some(domain));
                    }
                }
                Expr::CharLit(_, _) => {
                    return Ok(Some(IntDomain {
                        signed: false,
                        bits: 8,
                    }));
                }
                Expr::Grouped(inner) | Expr::Unary { rhs: inner, .. } => {
                    pending.push((inner, depth + 1));
                }
                Expr::Binary { lhs, rhs, .. } => {
                    pending.push((rhs, depth + 1));
                    pending.push((lhs, depth + 1));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn eval_const(&mut self, name: &str, depth: usize) -> Result<ConstValue, EvalError> {
        if let Some(value) = self.cache.get(name) {
            return Ok(*value);
        }
        if self.active.contains(name) {
            return Err(EvalError::Cycle(name.to_string()));
        }
        if self.const_depth >= MAX_COMPTIME_DEPTH || depth > MAX_COMPTIME_DEPTH {
            return Err(EvalError::StepLimit);
        }
        let definition = self
            .defs
            .and_then(|defs| defs.get(name))
            .cloned()
            .ok_or_else(|| EvalError::NonConstant(name.to_string()))?;
        self.active.insert(name.to_string());
        self.const_depth += 1;
        let result = self.eval_at(
            definition.expr,
            depth + 1,
            definition.domain,
            definition.unit.as_deref(),
        );
        self.const_depth -= 1;
        self.active.remove(name);
        if let Ok(value) = result {
            self.cache.insert(name.to_string(), value);
        }
        result
    }
}

fn parse_unsigned_with_unit(raw: &str, target_unit: Option<&str>) -> Option<u128> {
    if let Some(parsed) = dekker_front::units::parse_unit_literal(raw) {
        if parsed.unit_suffix.is_some() || parsed.has_decimal_or_exp {
            return dekker_front::units::eval_exact_uint_in_unit(&parsed, target_unit);
        }
    }
    let clean = raw.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        u128::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        u128::from_str_radix(oct, 8).ok()
    } else {
        clean.parse().ok()
    }
}

fn parse_integer_with_unit(raw: &str, target_unit: Option<&str>) -> Result<i128, EvalError> {
    parse_unsigned_with_unit(raw, target_unit)
        .and_then(|n| i128::try_from(n).ok())
        .ok_or_else(|| EvalError::InvalidLiteral(raw.to_string()))
}

fn eval_binary(
    op: BinaryOp,
    left: ConstValue,
    right: ConstValue,
    domain: Option<IntDomain>,
) -> Result<ConstValue, EvalError> {
    use BinaryOp::*;
    match (left, right) {
        (ConstValue::Bool(a), ConstValue::Bool(b)) => match op {
            Eq => Ok(ConstValue::Bool(a == b)),
            Ne => Ok(ConstValue::Bool(a != b)),
            And => Ok(ConstValue::Bool(a && b)),
            Or => Ok(ConstValue::Bool(a || b)),
            _ => Err(EvalError::TypeMismatch),
        },
        (ConstValue::Int(a), ConstValue::Int(b)) => {
            let value = match op {
                Add => ConstValue::Int(a.checked_add(b).ok_or(EvalError::Overflow)?),
                Sub => ConstValue::Int(a.checked_sub(b).ok_or(EvalError::Overflow)?),
                Mul => ConstValue::Int(a.checked_mul(b).ok_or(EvalError::Overflow)?),
                Div => ConstValue::Int(a.checked_div(b).ok_or(if b == 0 {
                    EvalError::DivisionByZero
                } else {
                    EvalError::Overflow
                })?),
                Rem => ConstValue::Int(a.checked_rem(b).ok_or(if b == 0 {
                    EvalError::DivisionByZero
                } else {
                    EvalError::Overflow
                })?),
                AddWrap => ConstValue::Int(wrap_to_domain(
                    a.wrapping_add(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped wrapping operation".into())
                    })?,
                )),
                SubWrap => ConstValue::Int(wrap_to_domain(
                    a.wrapping_sub(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped wrapping operation".into())
                    })?,
                )),
                MulWrap => ConstValue::Int(wrap_to_domain(
                    a.wrapping_mul(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped wrapping operation".into())
                    })?,
                )),
                AddSat => ConstValue::Int(saturate_to_domain(
                    a.saturating_add(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped saturating operation".into())
                    })?,
                )),
                SubSat => ConstValue::Int(saturate_to_domain(
                    a.saturating_sub(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped saturating operation".into())
                    })?,
                )),
                MulSat => ConstValue::Int(saturate_to_domain(
                    a.saturating_mul(b),
                    domain.ok_or_else(|| {
                        EvalError::NonConstant("untyped saturating operation".into())
                    })?,
                )),
                Eq => ConstValue::Bool(a == b),
                Ne => ConstValue::Bool(a != b),
                Lt => ConstValue::Bool(a < b),
                Le => ConstValue::Bool(a <= b),
                Gt => ConstValue::Bool(a > b),
                Ge => ConstValue::Bool(a >= b),
                BitAnd => ConstValue::Int(a & b),
                BitOr => ConstValue::Int(a | b),
                BitXor => ConstValue::Int(a ^ b),
                Shl => {
                    let shift = u32::try_from(b).map_err(|_| EvalError::InvalidShift)?;
                    if shift > 127 || domain.is_some_and(|ty| shift >= u32::from(ty.bits)) {
                        return Err(EvalError::InvalidShift);
                    }
                    let shifted = a.checked_shl(shift).ok_or(EvalError::InvalidShift)?;
                    if (shifted >> shift) != a {
                        return Err(EvalError::Overflow);
                    }
                    ConstValue::Int(shifted)
                }
                Shr => {
                    let shift = u32::try_from(b).map_err(|_| EvalError::InvalidShift)?;
                    if shift > 127 || domain.is_some_and(|ty| shift >= u32::from(ty.bits)) {
                        return Err(EvalError::InvalidShift);
                    }
                    ConstValue::Int(a >> shift)
                }
                And | Or | Coalesce => return Err(EvalError::TypeMismatch),
            };
            if let (ConstValue::Int(number), Some(domain)) = (value, domain) {
                ensure_in_domain(number, domain)?;
            }
            Ok(value)
        }
        _ => Err(EvalError::TypeMismatch),
    }
}

fn domain_from_type(ty: &TypeRef) -> Option<IntDomain> {
    let (signed, bits) = match ty.name.as_str() {
        "u8" | "byte" => (false, 8),
        "u16" => (false, 16),
        "u32" => (false, 32),
        "u64" => (false, 64),
        "i8" => (true, 8),
        "i16" => (true, 16),
        "i32" => (true, 32),
        "i64" => (true, 64),
        _ => return None,
    };
    Some(IntDomain { signed, bits })
}

fn bounds(domain: IntDomain) -> (i128, i128) {
    if domain.signed {
        let high = (1_i128 << (domain.bits - 1)) - 1;
        (-high - 1, high)
    } else {
        (0, (1_i128 << domain.bits) - 1)
    }
}

fn ensure_in_domain(value: i128, domain: IntDomain) -> Result<(), EvalError> {
    let (min, max) = bounds(domain);
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(EvalError::Overflow)
    }
}

fn saturate_to_domain(value: i128, domain: IntDomain) -> i128 {
    let (min, max) = bounds(domain);
    value.clamp(min, max)
}

fn wrap_to_domain(value: i128, domain: IntDomain) -> i128 {
    let (min, max) = bounds(domain);
    let modulus = 1_i128 << domain.bits;
    let unsigned = value.rem_euclid(modulus);
    if domain.signed && unsigned > max {
        unsigned - modulus
    } else {
        unsigned.max(min)
    }
}

fn typed_def(expr: ExprId, ty: &TypeRef) -> ConstDef {
    ConstDef {
        expr,
        domain: domain_from_type(ty),
        unit: ty.unit.clone(),
    }
}

pub fn value_fits_type(value: ConstValue, ty: &TypeRef) -> bool {
    if ty.optional || ty.error_ty.is_some() {
        return false;
    }
    match (value, ty.name.as_str()) {
        (ConstValue::Bool(_), "bool") => true,
        (ConstValue::Int(value), _) => domain_from_type(ty).is_some_and(|domain| {
            let (min, max) = bounds(domain);
            (min..=max).contains(&value)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_front::diag::Span;

    fn eval_expr_ast(expr: Expr) -> Result<ConstValue, EvalError> {
        let mut module = Module::default();
        let id = module.arena.alloc_expr(expr, Span::default());
        evaluate_expr(&module, id, &BTreeMap::new())
    }

    #[test]
    fn evaluates_direct_unit_literals_in_const_declarations() {
        let src = r#"
namespace Demo.UnitConsts;

public const u32<B> MaxKernel = 64KiB;
public const u32<B> UsableStack = 248KiB;
public const u64<Hz> TscFreq = 2.4GHz;
public const u64<ns> Watchdog = 30s;
"#;
        let mut diags = dekker_front::diag::DiagnosticBag::new();
        let module = dekker_front::parser::parse_module(src, &mut diags);
        assert!(diags.is_empty(), "parse errors: {:?}", diags.items());
        let eval = evaluate_module_constants(&module);
        assert!(eval.errors.is_empty(), "const eval errors: {:?}", eval.errors);
        assert_eq!(eval.values.get("MaxKernel"), Some(&ConstValue::Int(65_536)));
        assert_eq!(eval.values.get("UsableStack"), Some(&ConstValue::Int(253_952)));
        assert_eq!(eval.values.get("TscFreq"), Some(&ConstValue::Int(2_400_000_000)));
        assert_eq!(eval.values.get("Watchdog"), Some(&ConstValue::Int(30_000_000_000)));
    }

    #[test]
    fn evaluates_checked_arithmetic_and_shifts() {
        let mut module = Module::default();
        let span = Span::default();
        let left = module.arena.alloc_expr(Expr::IntLit("3".into()), span);
        let right = module.arena.alloc_expr(Expr::IntLit("4".into()), span);
        let expr = module.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Shl,
                lhs: left,
                rhs: right,
            },
            span,
        );
        assert_eq!(
            evaluate_expr(&module, expr, &BTreeMap::new()),
            Ok(ConstValue::Int(48))
        );
    }

    #[test]
    fn infers_operand_width_for_nested_constant_conditions() {
        let mut module = Module::default();
        let span = Span::default();
        let x = module.arena.text.intern("x");
        let ident = module.arena.alloc_expr(Expr::Ident(x), span);
        let one = module.arena.alloc_expr(Expr::IntLit("1".into()), span);
        let wrapped = module.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::AddWrap,
                lhs: ident,
                rhs: one,
            },
            span,
        );
        let zero = module.arena.alloc_expr(Expr::IntLit("0".into()), span);
        let cond = module.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: wrapped,
                rhs: zero,
            },
            span,
        );
        let values = BTreeMap::from([("x".into(), ConstValue::Int(255))]);
        let types = BTreeMap::from([(
            "x".into(),
            TypeRef {
                name: "u8".into(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
        )]);
        assert_eq!(
            evaluate_expr_scoped_typed(&module, cond, &values, &types, &BTreeSet::new(), None,),
            Ok(ConstValue::Bool(true))
        );
    }

    #[test]
    fn rejects_overflow() {
        assert_eq!(
            eval_expr_ast(Expr::IntLit(
                "170141183460469231731687303715884105727".into()
            )),
            Ok(ConstValue::Int(i128::MAX))
        );
        let mut module = Module::default();
        let span = Span::default();
        let max = module.arena.alloc_expr(
            Expr::IntLit("170141183460469231731687303715884105727".into()),
            span,
        );
        let one = module.arena.alloc_expr(Expr::IntLit("1".into()), span);
        let add = module.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: max,
                rhs: one,
            },
            span,
        );
        assert_eq!(
            evaluate_expr(&module, add, &BTreeMap::new()),
            Err(EvalError::Overflow)
        );
    }

    #[test]
    fn bounds_deep_expressions_and_constant_chains() {
        let mut module = Module::default();
        let span = Span::default();
        let mut expr = module.arena.alloc_expr(Expr::BoolLit(true), span);
        for _ in 0..MAX_COMPTIME_DEPTH + 1 {
            expr = module.arena.alloc_expr(Expr::Grouped(expr), span);
        }
        assert_eq!(
            evaluate_expr(&module, expr, &BTreeMap::new()),
            Err(EvalError::StepLimit)
        );

        let mut binary = module.arena.alloc_expr(Expr::IntLit("0".into()), span);
        for _ in 0..MAX_COMPTIME_DEPTH + 1 {
            let one = module.arena.alloc_expr(Expr::IntLit("1".into()), span);
            binary = module.arena.alloc_expr(
                Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: binary,
                    rhs: one,
                },
                span,
            );
        }
        assert_eq!(
            evaluate_expr(&module, binary, &BTreeMap::new()),
            Err(EvalError::StepLimit)
        );

        for i in 0..=MAX_COMPTIME_DEPTH {
            let name = format!("C{i}");
            let init = if i == MAX_COMPTIME_DEPTH {
                module.arena.alloc_expr(Expr::IntLit("1".into()), span)
            } else {
                let prev = module.arena.text.intern(&format!("C{}", i + 1));
                module.arena.alloc_expr(Expr::Ident(prev), span)
            };
            module.consts.push(dekker_front::ast::ConstDecl {
                is_pub: false,
                ty: dekker_front::ast::TypeRef {
                    name: "i32".into(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span,
                },
                name,
                init,
                span,
            });
        }
        let results = evaluate_module_constants(&module);
        assert!(results
            .errors
            .iter()
            .any(|(_, err)| *err == EvalError::StepLimit));
    }
}

use std::collections::BTreeMap;
use std::fmt;

use primary_ir::{ArithMode, LinkWidth, PassMode, ScalarType};

use crate::{
    BcastConst, BcastFlags, BcastModule, BcastOpcode, FieldOpKind, LinkOpKind, LoopKind, PackKind,
    StratumKind, BCAST_NONE_OPERAND,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BcastVal {
    Unit,
    Bool(bool),
    Int {
        val: i64,
        scalar: ScalarType,
    },
    Float {
        bits: u64,
        scalar: ScalarType,
    },
    Link64(u64),
    Link32(u32),
    Coord32(u32),
    Secret(Box<BcastVal>),
    Option(Option<Box<BcastVal>>),
    Result {
        is_err: bool,
        payload: Box<BcastVal>,
    },
    Schema {
        name: String,
        fields: BTreeMap<String, BcastVal>,
    },
    Variant {
        name: String,
        case_name: String,
        payload: Option<Box<BcastVal>>,
    },
    SlabRef(String),
    PoolRef(String),
    Sigma(u64),
}

impl BcastVal {
    pub fn u64(v: u64) -> Self {
        Self::Int {
            val: v as i64,
            scalar: ScalarType::U64,
        }
    }

    pub fn u32(v: u32) -> Self {
        Self::Int {
            val: v as i64,
            scalar: ScalarType::U32,
        }
    }

    pub fn i64(v: i64) -> Self {
        Self::Int {
            val: v,
            scalar: ScalarType::I64,
        }
    }

    pub fn f64(v: f64) -> Self {
        Self::Float {
            bits: v.to_bits(),
            scalar: ScalarType::F64,
        }
    }

    pub fn unwrap_secret(&self) -> &BcastVal {
        match self {
            Self::Secret(inner) => inner.unwrap_secret(),
            other => other,
        }
    }

    pub fn as_u64_bits(&self) -> u64 {
        match self.unwrap_secret() {
            Self::Bool(b) => u64::from(*b),
            Self::Int { val, scalar } => match scalar {
                ScalarType::U8 => (*val as u8) as u64,
                ScalarType::U16 => (*val as u16) as u64,
                ScalarType::U32 => (*val as u32) as u64,
                ScalarType::U64 => *val as u64,
                ScalarType::I8 => (*val as i8 as i64) as u64,
                ScalarType::I16 => (*val as i16 as i64) as u64,
                ScalarType::I32 => (*val as i32 as i64) as u64,
                ScalarType::I64 => *val as u64,
                _ => *val as u64,
            },
            Self::Link64(v) => *v,
            Self::Link32(v) | Self::Coord32(v) => *v as u64,
            _ => 0,
        }
    }

    pub fn as_bool(&self) -> bool {
        match self.unwrap_secret() {
            Self::Bool(b) => *b,
            Self::Int { val, .. } => *val != 0,
            _ => false,
        }
    }

    pub fn is_some_option(&self) -> bool {
        match self {
            Self::Option(opt) => opt.is_some(),
            Self::Link64(v) => *v != 0,
            Self::Link32(v) | Self::Coord32(v) => *v != 0,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BcastSlabState {
    pub capacity: usize,
    pub columns: BTreeMap<String, Vec<BcastVal>>,
}

impl BcastSlabState {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            columns: BTreeMap::new(),
        }
    }

    pub fn set_column(&mut self, name: &str, values: Vec<BcastVal>) {
        self.columns.insert(name.to_owned(), values);
    }

    pub fn column(&self, name: &str) -> Option<&[BcastVal]> {
        self.columns.get(name).map(Vec::as_slice)
    }
}

#[derive(Debug, Clone)]
enum PoolRuntime {
    Gen64 {
        gens: Vec<u32>,
        live: Vec<bool>,
        slots: Vec<BcastVal>,
    },
    Gen32 {
        gens: Vec<u16>,
        live: Vec<bool>,
        slots: Vec<BcastVal>,
    },
    Sealed {
        count: u32,
        pow2_cap: u32,
        slots: Vec<BcastVal>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BcastEvalError {
    pub trap_code: &'static str,
    pub line: u32,
    pub detail: String,
}

impl fmt::Display for BcastEvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "trap [{}] at line {}: {}", self.trap_code, self.line, self.detail)
    }
}

pub trait BcastEffectHandler {
    fn handle_effect(
        &mut self,
        effect: &str,
        op: &str,
        args: &[BcastVal],
    ) -> Result<BcastVal, BcastEvalError>;
}

pub struct NoopEffectHandler;

impl BcastEffectHandler for NoopEffectHandler {
    fn handle_effect(
        &mut self,
        effect: &str,
        op: &str,
        _args: &[BcastVal],
    ) -> Result<BcastVal, BcastEvalError> {
        Err(BcastEvalError {
            trap_code: "E_UNHANDLED_EFFECT",
            line: 0,
            detail: format!("no handler mounted for {effect}.{op}"),
        })
    }
}

enum ControlFlow {
    Continue,
    Return(BcastVal),
}

/// Deterministic Stage-B reference interpreter executing flat 16-byte `BcastNode` RVSDG streams.
pub struct BcastEvaluator<'a> {
    pub module: &'a BcastModule,
    pub slabs: BTreeMap<String, BcastSlabState>,
    pools: BTreeMap<String, PoolRuntime>,
    sigma_counter: u64,
}

impl<'a> BcastEvaluator<'a> {
    pub fn new(module: &'a BcastModule) -> Self {
        Self {
            module,
            slabs: BTreeMap::new(),
            pools: BTreeMap::new(),
            sigma_counter: 0,
        }
    }

    pub fn mount_slab(&mut self, name: &str, slab: BcastSlabState) {
        self.slabs.insert(name.to_owned(), slab);
    }

    pub fn invoke(
        &mut self,
        fn_name: &str,
        args: Vec<BcastVal>,
        effects: &mut dyn BcastEffectHandler,
    ) -> Result<BcastVal, BcastEvalError> {
        let mut inout_dummy = BTreeMap::new();
        self.invoke_with_env(fn_name, args, &mut inout_dummy, effects)
    }

    fn invoke_with_env(
        &mut self,
        fn_name: &str,
        args: Vec<BcastVal>,
        caller_writebacks: &mut BTreeMap<usize, BcastVal>,
        effects: &mut dyn BcastEffectHandler,
    ) -> Result<BcastVal, BcastEvalError> {
        let fn_entry = self
            .module
            .functions
            .get(fn_name)
            .cloned()
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_NO_SUCH_FN",
                line: 0,
                detail: format!("unknown BCAST function '{fn_name}'"),
            })?;

        let mut node_vals: Vec<BcastVal> = vec![BcastVal::Unit; self.module.nodes.len()];
        let mut vars: BTreeMap<String, BcastVal> = BTreeMap::new();

        let ret = match self.exec_region(
            fn_entry.body_region,
            &args,
            &mut node_vals,
            &mut vars,
            effects,
        )? {
            ControlFlow::Return(v) => v,
            ControlFlow::Continue => BcastVal::Unit,
        };

        for (idx, mode) in fn_entry.param_modes.iter().enumerate() {
            if *mode == PassMode::InOut {
                if let Some(pname) = fn_entry.param_names.get(idx) {
                    if let Some(updated) = vars.get(pname) {
                        caller_writebacks.insert(idx, updated.clone());
                    }
                }
            }
        }

        Ok(ret)
    }

    fn resolve_pool_key(vars: &BTreeMap<String, BcastVal>, pool_var: &str) -> String {
        match vars.get(pool_var) {
            Some(BcastVal::PoolRef(actual)) => actual.clone(),
            _ => pool_var.to_owned(),
        }
    }

    fn resolve_slab_key(vars: &BTreeMap<String, BcastVal>, slab_var: &str) -> String {
        match vars.get(slab_var) {
            Some(BcastVal::SlabRef(actual)) => actual.clone(),
            _ => slab_var.to_owned(),
        }
    }

    fn exec_region(
        &mut self,
        region_id: u32,
        args: &[BcastVal],
        node_vals: &mut [BcastVal],
        vars: &mut BTreeMap<String, BcastVal>,
        effects: &mut dyn BcastEffectHandler,
    ) -> Result<ControlFlow, BcastEvalError> {
        let steps = self.module.regions[region_id as usize].steps.clone();
        for &n_idx in &steps {
            let node = self.module.nodes[n_idx as usize];
            let flags = BcastFlags(node.flags);
            let op = BcastOpcode::from_u8(node.opcode).ok_or_else(|| BcastEvalError {
                trap_code: "E_BAD_OPCODE",
                line: 0,
                detail: format!("invalid BCAST opcode {}", node.opcode),
            })?;

            let out_val = match op {
                BcastOpcode::Const => match &self.module.consts[node.in_a as usize] {
                    BcastConst::Unit => BcastVal::Unit,
                    BcastConst::Bool(b) => BcastVal::Bool(*b),
                    BcastConst::Int { val, scalar } => normalize_int(*val, *scalar),
                    BcastConst::Float { bits, scalar } => normalize_float(*bits, *scalar),
                    BcastConst::SigmaInit => BcastVal::Sigma(self.sigma_counter),
                },
                BcastOpcode::Param => args
                    .get(node.in_a as usize)
                    .cloned()
                    .unwrap_or(BcastVal::Unit),
                BcastOpcode::SymRef => match flags.sub_op() {
                    0 => {
                        let name = &self.module.symbols[node.in_a as usize];
                        vars.get(name).cloned().unwrap_or(BcastVal::Unit)
                    }
                    1 => {
                        let name = self.module.symbols[node.in_a as usize].clone();
                        let v = node_vals[node.in_b as usize].clone();
                        vars.insert(name, v.clone());
                        v
                    }
                    2 => {
                        let cd = self.module.calls[node.in_a as usize].clone();
                        let mut call_args = Vec::with_capacity(cd.arg_nodes.len());
                        let mut arg_var_origins: Vec<Option<String>> =
                            Vec::with_capacity(cd.arg_nodes.len());
                        for &an in &cd.arg_nodes {
                            call_args.push(node_vals[an as usize].clone());
                            let anode = self.module.nodes[an as usize];
                            if anode.opcode == BcastOpcode::SymRef.as_u8()
                                && BcastFlags(anode.flags).sub_op() == 0
                            {
                                arg_var_origins
                                    .push(Some(self.module.symbols[anode.in_a as usize].clone()));
                            } else {
                                arg_var_origins.push(None);
                            }
                        }
                        let mut writebacks = BTreeMap::new();
                        let res = self.invoke_with_env(
                            &cd.callee,
                            call_args,
                            &mut writebacks,
                            effects,
                        )?;
                        for (arg_idx, updated_val) in writebacks {
                            if let Some(Some(orig_name)) = arg_var_origins.get(arg_idx) {
                                vars.insert(orig_name.clone(), updated_val);
                            }
                        }
                        res
                    }
                    _ => {
                        let name = self.module.symbols[node.in_a as usize].clone();
                        if let Some(existing) = vars.get(&name).cloned() {
                            vars.insert(name, zeroize_val(&existing));
                        }
                        BcastVal::Unit
                    }
                },
                BcastOpcode::Hole => {
                    return Err(BcastEvalError {
                        trap_code: "E_SYNTHESIS_HOLE",
                        line: node.in_c,
                        detail: "unfilled synthesis hole executed".to_owned(),
                    });
                }
                BcastOpcode::Add | BcastOpcode::Sub | BcastOpcode::Mul | BcastOpcode::Div => {
                    let l = &node_vals[node.in_a as usize];
                    let r = &node_vals[node.in_b as usize];
                    eval_arith(op, flags.arith_mode(), l, r, node.in_c)?
                }
                BcastOpcode::Fma => {
                    let a = &node_vals[node.in_a as usize];
                    let b = &node_vals[node.in_b as usize];
                    let c = &node_vals[node.in_c as usize];
                    eval_fma(a, b, c)
                }
                BcastOpcode::BitLogic => {
                    let l = &node_vals[node.in_a as usize];
                    let r = &node_vals[node.in_b as usize];
                    eval_bit_logic(node.in_c, l, r)
                }
                BcastOpcode::Cmp => {
                    let l = &node_vals[node.in_a as usize];
                    if node.in_c == 7 {
                        BcastVal::Bool(l.is_some_option())
                    } else {
                        let r = &node_vals[node.in_b as usize];
                        eval_cmp(node.in_c, l, r)
                    }
                }
                BcastOpcode::Select => {
                    let cond = &node_vals[node.in_a as usize];
                    let tv = &node_vals[node.in_b as usize];
                    let fv = &node_vals[node.in_c as usize];
                    let chosen = if cond.as_bool() {
                        tv.unwrap_secret().clone()
                    } else {
                        fv.unwrap_secret().clone()
                    };
                    BcastVal::Secret(Box::new(chosen))
                }
                BcastOpcode::Pack => {
                    let pk = self.module.packs[node.in_a as usize].clone();
                    match pk {
                        PackKind::Schema {
                            schema,
                            field_names,
                            field_nodes,
                        } => {
                            let mut fields = BTreeMap::new();
                            for (k, vn) in field_names.into_iter().zip(field_nodes) {
                                fields.insert(k, node_vals[vn as usize].clone());
                            }
                            BcastVal::Schema {
                                name: schema,
                                fields,
                            }
                        }
                        PackKind::Variant {
                            variant,
                            case_name,
                            payload_node,
                        } => BcastVal::Variant {
                            name: variant,
                            case_name,
                            payload: payload_node.map(|pn| Box::new(node_vals[pn as usize].clone())),
                        },
                        PackKind::OptionSome => {
                            let v = node_vals[node.in_b as usize].clone();
                            match v {
                                BcastVal::Link64(_) | BcastVal::Link32(_) | BcastVal::Coord32(_) => v,
                                other => BcastVal::Option(Some(Box::new(other))),
                            }
                        }
                        PackKind::OptionNone => {
                            let ty_entry = &self.module.types[node.type_id as usize].ty;
                            match ty_entry {
                                primary_ir::PrimaryType::Option(inner) => match inner.as_ref() {
                                    primary_ir::PrimaryType::GenLink {
                                        width: LinkWidth::Bits64,
                                        ..
                                    } => BcastVal::Link64(0),
                                    primary_ir::PrimaryType::GenLink {
                                        width: LinkWidth::Bits32,
                                        ..
                                    } => BcastVal::Link32(0),
                                    primary_ir::PrimaryType::SealedCoord { .. } => {
                                        BcastVal::Coord32(0)
                                    }
                                    _ => BcastVal::Option(None),
                                },
                                _ => BcastVal::Option(None),
                            }
                        }
                        PackKind::ResultOk => BcastVal::Result {
                            is_err: false,
                            payload: Box::new(node_vals[node.in_b as usize].clone()),
                        },
                        PackKind::ResultErr => BcastVal::Result {
                            is_err: true,
                            payload: Box::new(node_vals[node.in_b as usize].clone()),
                        },
                        PackKind::WrapSecret => {
                            let v = node_vals[node.in_b as usize].unwrap_secret().clone();
                            BcastVal::Secret(Box::new(v))
                        }
                        PackKind::DeclassifySecret => {
                            node_vals[node.in_b as usize].unwrap_secret().clone()
                        }
                        PackKind::UnwrapOr { fallback_node } => {
                            let opt_v = &node_vals[node.in_b as usize];
                            let fb_v = &node_vals[fallback_node as usize];
                            match opt_v {
                                BcastVal::Option(Some(inner)) => (**inner).clone(),
                                BcastVal::Option(None) => fb_v.clone(),
                                BcastVal::Link64(v) => {
                                    if *v != 0 {
                                        BcastVal::Link64(*v)
                                    } else {
                                        fb_v.clone()
                                    }
                                }
                                BcastVal::Link32(v) => {
                                    if *v != 0 {
                                        BcastVal::Link32(*v)
                                    } else {
                                        fb_v.clone()
                                    }
                                }
                                BcastVal::Coord32(v) => {
                                    if *v != 0 {
                                        BcastVal::Coord32(*v)
                                    } else {
                                        fb_v.clone()
                                    }
                                }
                                other => other.clone(),
                            }
                        }
                    }
                }
                BcastOpcode::Field => {
                    let fop = self.module.field_ops[node.in_a as usize].clone();
                    match fop {
                        FieldOpKind::SchemaFieldRead { field } => {
                            match &node_vals[node.in_b as usize] {
                                BcastVal::Schema { fields, .. } => {
                                    fields.get(&field).cloned().unwrap_or(BcastVal::Unit)
                                }
                                _ => BcastVal::Unit,
                            }
                        }
                        FieldOpKind::SchemaPathWrite { var_name, field } => {
                            let rhs = node_vals[node.in_c as usize].clone();
                            if let Some(BcastVal::Schema { fields, .. }) = vars.get_mut(&var_name) {
                                fields.insert(field, rhs);
                            }
                            BcastVal::Unit
                        }
                        FieldOpKind::ColumnRead { slab, column } => {
                            let idx = node_vals[node.in_b as usize].as_u64_bits() as usize;
                            let skey = Self::resolve_slab_key(vars, &slab);
                            let sl = self.slabs.get(&skey).ok_or_else(|| BcastEvalError {
                                trap_code: "E_UNKNOWN_SLAB",
                                line: node.in_c,
                                detail: format!("slab '{skey}' not mounted"),
                            })?;
                            let col = sl.columns.get(&column).ok_or_else(|| BcastEvalError {
                                trap_code: "E_UNKNOWN_COLUMN",
                                line: node.in_c,
                                detail: format!("column '{skey}.{column}' missing"),
                            })?;
                            if idx >= col.len() {
                                return Err(BcastEvalError {
                                    trap_code: "E_SLAB_BOUNDS",
                                    line: node.in_c,
                                    detail: format!("index {idx} >= {}", col.len()),
                                });
                            }
                            col[idx].clone()
                        }
                        FieldOpKind::ColumnWrite { slab, column } => {
                            let idx = node_vals[node.in_b as usize].as_u64_bits() as usize;
                            let rhs = node_vals[node.in_c as usize].clone();
                            let skey = Self::resolve_slab_key(vars, &slab);
                            let sl =
                                self.slabs.get_mut(&skey).ok_or_else(|| BcastEvalError {
                                    trap_code: "E_UNKNOWN_SLAB",
                                    line: 0,
                                    detail: format!("slab '{skey}' not mounted"),
                                })?;
                            let col =
                                sl.columns.get_mut(&column).ok_or_else(|| BcastEvalError {
                                    trap_code: "E_UNKNOWN_COLUMN",
                                    line: 0,
                                    detail: format!("column '{skey}.{column}' missing"),
                                })?;
                            if idx >= col.len() {
                                return Err(BcastEvalError {
                                    trap_code: "E_SLAB_BOUNDS",
                                    line: 0,
                                    detail: format!("index {idx} >= {}", col.len()),
                                });
                            }
                            col[idx] = rhs;
                            BcastVal::Unit
                        }
                    }
                }
                BcastOpcode::MorphState => {
                    let md = self.module.morphs[node.in_a as usize].clone();
                    let mut next = node_vals[node.in_b as usize].clone();
                    if let BcastVal::Schema { fields, .. } = &mut next {
                        for (k, vn) in md.updates {
                            fields.insert(k, node_vals[vn as usize].clone());
                        }
                    }
                    next
                }
                BcastOpcode::LinkTrapOp | BcastOpcode::LinkOptGet => {
                    let lop = self.module.link_ops[node.in_a as usize].clone();
                    self.eval_link_op(lop, node.in_b, node.in_c, node_vals, vars)?
                }
                BcastOpcode::Gamma => {
                    let c = node_vals[node.in_a as usize].as_bool();
                    let target_reg = if c { node.in_b } else { node.in_c };
                    if let ControlFlow::Return(rv) =
                        self.exec_region(target_reg, args, node_vals, vars, effects)?
                    {
                        return Ok(ControlFlow::Return(rv));
                    }
                    BcastVal::Unit
                }
                BcastOpcode::Theta | BcastOpcode::OmegaSimd => {
                    let lk = self.module.loops[node.in_a as usize].clone();
                    match lk {
                        LoopKind::ForRange {
                            var_name,
                            start_node,
                            end_node,
                        } => {
                            let start_v = node_vals[start_node as usize].clone();
                            let end_u = node_vals[end_node as usize].as_u64_bits();
                            let scalar = match start_v {
                                BcastVal::Int { scalar, .. } => scalar,
                                _ => ScalarType::U32,
                            };
                            let mut cur = start_v.as_u64_bits();
                            while cur < end_u {
                                vars.insert(
                                    var_name.clone(),
                                    normalize_int(cur as i64, scalar),
                                );
                                if let ControlFlow::Return(rv) = self.exec_region(
                                    node.in_b,
                                    args,
                                    node_vals,
                                    vars,
                                    effects,
                                )? {
                                    return Ok(ControlFlow::Return(rv));
                                }
                                cur += 1;
                            }
                        }
                        LoopKind::While {
                            cond_region,
                            cond_node,
                            max_iters,
                        } => {
                            let mut steps_taken = 0u32;
                            loop {
                                let _ = self.exec_region(
                                    cond_region,
                                    args,
                                    node_vals,
                                    vars,
                                    effects,
                                )?;
                                if !node_vals[cond_node as usize].as_bool() {
                                    break;
                                }
                                if max_iters > 0 && steps_taken >= max_iters {
                                    return Err(BcastEvalError {
                                        trap_code: "E_LOOP_BUDGET",
                                        line: node.in_c,
                                        detail: "exceeded bounded while max_iters".to_owned(),
                                    });
                                }
                                steps_taken = steps_taken.saturating_add(1);
                                if let ControlFlow::Return(rv) = self.exec_region(
                                    node.in_b,
                                    args,
                                    node_vals,
                                    vars,
                                    effects,
                                )? {
                                    return Ok(ControlFlow::Return(rv));
                                }
                            }
                        }
                    }
                    BcastVal::Unit
                }
                BcastOpcode::Stratum => {
                    let sk = self.module.strata[node.in_a as usize].clone();
                    match sk {
                        StratumKind::GenPool {
                            pool_name,
                            schema: _,
                            width,
                            capacity,
                        } => {
                            let cap = capacity as usize;
                            let rt = match width {
                                LinkWidth::Bits64 => PoolRuntime::Gen64 {
                                    gens: vec![1u32; cap],
                                    live: vec![false; cap],
                                    slots: vec![BcastVal::Unit; cap],
                                },
                                LinkWidth::Bits32 => PoolRuntime::Gen32 {
                                    gens: vec![1u16; cap],
                                    live: vec![false; cap],
                                    slots: vec![BcastVal::Unit; cap],
                                },
                            };
                            self.pools.insert(pool_name.clone(), rt);
                            vars.insert(pool_name.clone(), BcastVal::PoolRef(pool_name.clone()));
                            let cf =
                                self.exec_region(node.in_b, args, node_vals, vars, effects)?;
                            self.pools.remove(&pool_name);
                            if let ControlFlow::Return(rv) = cf {
                                return Ok(ControlFlow::Return(rv));
                            }
                        }
                        StratumKind::SealedPool {
                            pool_name,
                            schema: _,
                            pow2_capacity,
                        } => {
                            let cap = pow2_capacity as usize;
                            self.pools.insert(
                                pool_name.clone(),
                                PoolRuntime::Sealed {
                                    count: 0,
                                    pow2_cap: pow2_capacity,
                                    slots: vec![BcastVal::Unit; cap],
                                },
                            );
                            vars.insert(pool_name.clone(), BcastVal::PoolRef(pool_name.clone()));
                            let cf =
                                self.exec_region(node.in_b, args, node_vals, vars, effects)?;
                            self.pools.remove(&pool_name);
                            if let ControlFlow::Return(rv) = cf {
                                return Ok(ControlFlow::Return(rv));
                            }
                        }
                        StratumKind::ScratchArena { .. } => {
                            if let ControlFlow::Return(rv) =
                                self.exec_region(node.in_b, args, node_vals, vars, effects)?
                            {
                                return Ok(ControlFlow::Return(rv));
                            }
                        }
                    }
                    BcastVal::Unit
                }
                BcastOpcode::Must => {
                    let cmp_code = node.in_c & 0xFF;
                    let line = node.in_c >> 8;
                    let ok = eval_cmp(
                        cmp_code,
                        &node_vals[node.in_a as usize],
                        &node_vals[node.in_b as usize],
                    )
                    .as_bool();
                    if !ok {
                        return Err(BcastEvalError {
                            trap_code: "E_MUST_GUARD",
                            line,
                            detail: "MustGuard predicate failed".to_owned(),
                        });
                    }
                    BcastVal::Unit
                }
                BcastOpcode::FailRet => {
                    if flags.sub_op() == 1 {
                        // TryPropagate (`?`)
                        match &node_vals[node.in_a as usize] {
                            BcastVal::Result { is_err, payload } => {
                                if *is_err {
                                    return Ok(ControlFlow::Return(BcastVal::Result {
                                        is_err: true,
                                        payload: payload.clone(),
                                    }));
                                }
                                (**payload).clone()
                            }
                            other => other.clone(),
                        }
                    } else if node.in_a == BCAST_NONE_OPERAND {
                        return Ok(ControlFlow::Return(BcastVal::Unit));
                    } else {
                        return Ok(ControlFlow::Return(node_vals[node.in_a as usize].clone()));
                    }
                }
                BcastOpcode::EffCall => {
                    let ed = self.module.eff_calls[node.in_a as usize].clone();
                    let mut eargs = Vec::with_capacity(ed.arg_nodes.len());
                    for &an in &ed.arg_nodes {
                        eargs.push(node_vals[an as usize].clone());
                    }
                    self.sigma_counter = self.sigma_counter.wrapping_add(1);
                    effects.handle_effect(&ed.effect, &ed.op, &eargs)?
                }
                BcastOpcode::Grad
                | BcastOpcode::Diachronic
                | BcastOpcode::ParNursery
                | BcastOpcode::FnRegion
                | BcastOpcode::Contract
                | BcastOpcode::ForkLaw
                | BcastOpcode::Handle
                | BcastOpcode::Compensate => BcastVal::Unit,
            };

            node_vals[n_idx as usize] = out_val;
        }
        Ok(ControlFlow::Continue)
    }

    fn eval_link_op(
        &mut self,
        lop: LinkOpKind,
        in_b: u32,
        in_c: u32,
        node_vals: &[BcastVal],
        vars: &BTreeMap<String, BcastVal>,
    ) -> Result<BcastVal, BcastEvalError> {
        match lop {
            LinkOpKind::PoolMint { pool } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let init_val = node_vals[in_b as usize].clone();
                let prt = self.pools.get_mut(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: in_c,
                    detail: format!("pool '{pkey}' not live"),
                })?;
                match prt {
                    PoolRuntime::Gen64 { gens, live, slots } => {
                        for i in 0..slots.len() {
                            if !live[i] && gens[i] < u32::MAX {
                                live[i] = true;
                                slots[i] = init_val;
                                let packed = ((gens[i] as u64) << 32) | (i as u64);
                                return Ok(BcastVal::Link64(packed));
                            }
                        }
                        Err(BcastEvalError {
                            trap_code: "E_POOL_EXHAUSTED",
                            line: in_c,
                            detail: "64-bit generational pool exhausted".to_owned(),
                        })
                    }
                    PoolRuntime::Gen32 { gens, live, slots } => {
                        for i in 0..slots.len() {
                            if !live[i] && gens[i] < u16::MAX {
                                live[i] = true;
                                slots[i] = init_val;
                                let packed = ((gens[i] as u32) << 16) | (i as u32);
                                return Ok(BcastVal::Link32(packed));
                            }
                        }
                        Err(BcastEvalError {
                            trap_code: "E_POOL32_EXHAUSTED",
                            line: in_c,
                            detail: "32-bit generational pool exhausted".to_owned(),
                        })
                    }
                    PoolRuntime::Sealed { .. } => Err(BcastEvalError {
                        trap_code: "E_WRONG_POOL_KIND",
                        line: in_c,
                        detail: "expected GenPool".to_owned(),
                    }),
                }
            }
            LinkOpKind::PoolDestroy { pool } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let link_bits = node_vals[in_b as usize].as_u64_bits();
                let prt = self.pools.get_mut(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: in_c,
                    detail: format!("pool '{pkey}' not live"),
                })?;
                match prt {
                    PoolRuntime::Gen64 { gens, live, .. } => {
                        let slot = (link_bits & 0xFFFF_FFFF) as usize;
                        let gen = (link_bits >> 32) as u32;
                        if link_bits == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u32::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK_DESTROY",
                                line: in_c,
                                detail: "stale or invalid Link64 in destroy".to_owned(),
                            });
                        }
                        live[slot] = false;
                        gens[slot] = gens[slot].saturating_add(1);
                        Ok(BcastVal::Unit)
                    }
                    PoolRuntime::Gen32 { gens, live, .. } => {
                        let raw = link_bits as u32;
                        let slot = (raw & 0xFFFF) as usize;
                        let gen = (raw >> 16) as u16;
                        if raw == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u16::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK32_DESTROY",
                                line: in_c,
                                detail: "stale or invalid Link32 in destroy".to_owned(),
                            });
                        }
                        live[slot] = false;
                        gens[slot] = gens[slot].saturating_add(1);
                        Ok(BcastVal::Unit)
                    }
                    PoolRuntime::Sealed { .. } => Err(BcastEvalError {
                        trap_code: "E_SEALED_NO_DESTROY",
                        line: in_c,
                        detail: "SealedPool forbids destroy".to_owned(),
                    }),
                }
            }
            LinkOpKind::LinkDeref { pool, field } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let link_bits = node_vals[in_b as usize].as_u64_bits();
                let prt = self.pools.get(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: in_c,
                    detail: format!("pool '{pkey}' not live"),
                })?;
                let slot_val = match prt {
                    PoolRuntime::Gen64 { gens, live, slots } => {
                        let slot = (link_bits & 0xFFFF_FFFF) as usize;
                        let gen = (link_bits >> 32) as u32;
                        if link_bits == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u32::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK_DEREF",
                                line: in_c,
                                detail: "stale Link64 deref ('~>')".to_owned(),
                            });
                        }
                        &slots[slot]
                    }
                    PoolRuntime::Gen32 { gens, live, slots } => {
                        let raw = link_bits as u32;
                        let slot = (raw & 0xFFFF) as usize;
                        let gen = (raw >> 16) as u16;
                        if raw == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u16::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK32_DEREF",
                                line: in_c,
                                detail: "stale Link32 deref ('~>')".to_owned(),
                            });
                        }
                        &slots[slot]
                    }
                    PoolRuntime::Sealed { .. } => {
                        return Err(BcastEvalError {
                            trap_code: "E_WRONG_POOL_KIND",
                            line: in_c,
                            detail: "expected GenPool".to_owned(),
                        });
                    }
                };
                if let BcastVal::Schema { fields, .. } = slot_val {
                    Ok(fields.get(&field).cloned().unwrap_or(BcastVal::Unit))
                } else {
                    Ok(BcastVal::Unit)
                }
            }
            LinkOpKind::LinkStore { pool, field } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let link_bits = node_vals[in_b as usize].as_u64_bits();
                let rhs = node_vals[in_c as usize].clone();
                let prt = self.pools.get_mut(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: 0,
                    detail: format!("pool '{pkey}' not live"),
                })?;
                let slot_mut = match prt {
                    PoolRuntime::Gen64 { gens, live, slots } => {
                        let slot = (link_bits & 0xFFFF_FFFF) as usize;
                        let gen = (link_bits >> 32) as u32;
                        if link_bits == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u32::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK_DEREF",
                                line: 0,
                                detail: "stale Link64 store ('~>')".to_owned(),
                            });
                        }
                        &mut slots[slot]
                    }
                    PoolRuntime::Gen32 { gens, live, slots } => {
                        let raw = link_bits as u32;
                        let slot = (raw & 0xFFFF) as usize;
                        let gen = (raw >> 16) as u16;
                        if raw == 0
                            || slot >= live.len()
                            || !live[slot]
                            || gens[slot] != gen
                            || gen == u16::MAX
                        {
                            return Err(BcastEvalError {
                                trap_code: "E_STALE_LINK32_DEREF",
                                line: 0,
                                detail: "stale Link32 store ('~>')".to_owned(),
                            });
                        }
                        &mut slots[slot]
                    }
                    PoolRuntime::Sealed { .. } => {
                        return Err(BcastEvalError {
                            trap_code: "E_WRONG_POOL_KIND",
                            line: 0,
                            detail: "expected GenPool".to_owned(),
                        });
                    }
                };
                if let BcastVal::Schema { fields, .. } = slot_mut {
                    fields.insert(field, rhs);
                }
                Ok(BcastVal::Unit)
            }
            LinkOpKind::PoolOptGet { pool, field } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let link_bits = node_vals[in_b as usize].as_u64_bits();
                let Some(prt) = self.pools.get(&pkey) else {
                    return Ok(BcastVal::Option(None));
                };
                let maybe_slot = match prt {
                    PoolRuntime::Gen64 { gens, live, slots } => {
                        let slot = (link_bits & 0xFFFF_FFFF) as usize;
                        let gen = (link_bits >> 32) as u32;
                        if link_bits != 0
                            && slot < live.len()
                            && live[slot]
                            && gens[slot] == gen
                            && gen < u32::MAX
                        {
                            Some(&slots[slot])
                        } else {
                            None
                        }
                    }
                    PoolRuntime::Gen32 { gens, live, slots } => {
                        let raw = link_bits as u32;
                        let slot = (raw & 0xFFFF) as usize;
                        let gen = (raw >> 16) as u16;
                        if raw != 0
                            && slot < live.len()
                            && live[slot]
                            && gens[slot] == gen
                            && gen < u16::MAX
                        {
                            Some(&slots[slot])
                        } else {
                            None
                        }
                    }
                    PoolRuntime::Sealed { .. } => None,
                };
                if let Some(BcastVal::Schema { fields, .. }) = maybe_slot {
                    if let Some(fv) = fields.get(&field) {
                        return Ok(match fv {
                            BcastVal::Link64(_) | BcastVal::Link32(_) | BcastVal::Coord32(_) => {
                                fv.clone()
                            }
                            other => BcastVal::Option(Some(Box::new(other.clone()))),
                        });
                    }
                }
                Ok(BcastVal::Option(None))
            }
            LinkOpKind::SealedMint { pool } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let init_val = node_vals[in_b as usize].clone();
                let prt = self.pools.get_mut(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: in_c,
                    detail: format!("SealedPool '{pkey}' not live"),
                })?;
                if let PoolRuntime::Sealed {
                    count,
                    pow2_cap,
                    slots,
                } = prt
                {
                    if *count >= *pow2_cap {
                        return Err(BcastEvalError {
                            trap_code: "E_SEALED_POOL_FULL",
                            line: in_c,
                            detail: "SealedPool capacity exceeded".to_owned(),
                        });
                    }
                    let idx = *count;
                    *count += 1;
                    slots[idx as usize] = init_val;
                    Ok(BcastVal::Coord32(0x8000_0000 | idx))
                } else {
                    Err(BcastEvalError {
                        trap_code: "E_WRONG_POOL_KIND",
                        line: in_c,
                        detail: "expected SealedPool".to_owned(),
                    })
                }
            }
            LinkOpKind::SealedRead { pool, field } => {
                let pkey = Self::resolve_pool_key(vars, &pool);
                let coord = node_vals[in_b as usize].as_u64_bits() as u32;
                let prt = self.pools.get(&pkey).ok_or_else(|| BcastEvalError {
                    trap_code: "E_DEAD_POOL",
                    line: in_c,
                    detail: format!("SealedPool '{pkey}' not live"),
                })?;
                if let PoolRuntime::Sealed {
                    count,
                    pow2_cap,
                    slots,
                } = prt
                {
                    let mask = pow2_cap.saturating_sub(1);
                    let idx = coord & mask;
                    if coord == 0 || idx >= *count {
                        return Err(BcastEvalError {
                            trap_code: "E_SEALED_BOUNDS",
                            line: in_c,
                            detail: "SealedRead out of bounds".to_owned(),
                        });
                    }
                    if let BcastVal::Schema { fields, .. } = &slots[idx as usize] {
                        Ok(fields.get(&field).cloned().unwrap_or(BcastVal::Unit))
                    } else {
                        Ok(BcastVal::Unit)
                    }
                } else {
                    Err(BcastEvalError {
                        trap_code: "E_WRONG_POOL_KIND",
                        line: in_c,
                        detail: "expected SealedPool".to_owned(),
                    })
                }
            }
        }
    }
}

fn normalize_int(val: i64, scalar: ScalarType) -> BcastVal {
    let norm = match scalar {
        ScalarType::U8 => (val as u8) as i64,
        ScalarType::U16 => (val as u16) as i64,
        ScalarType::U32 => (val as u32) as i64,
        ScalarType::U64 => val,
        ScalarType::I8 => (val as i8) as i64,
        ScalarType::I16 => (val as i16) as i64,
        ScalarType::I32 => (val as i32) as i64,
        ScalarType::I64 => val,
        ScalarType::Bool => i64::from(val != 0),
        _ => val,
    };
    BcastVal::Int { val: norm, scalar }
}

fn normalize_float(bits: u64, scalar: ScalarType) -> BcastVal {
    let f = f64::from_bits(bits);
    let norm_bits = if scalar == ScalarType::F32 {
        ((f as f32) as f64).to_bits()
    } else {
        f.to_bits()
    };
    BcastVal::Float {
        bits: norm_bits,
        scalar,
    }
}

fn zeroize_val(v: &BcastVal) -> BcastVal {
    match v {
        BcastVal::Secret(inner) => BcastVal::Secret(Box::new(zeroize_val(inner))),
        BcastVal::Int { scalar, .. } => BcastVal::Int {
            val: 0,
            scalar: *scalar,
        },
        BcastVal::Bool(_) => BcastVal::Bool(false),
        other => other.clone(),
    }
}

fn eval_fma(a: &BcastVal, b: &BcastVal, c: &BcastVal) -> BcastVal {
    match (a.unwrap_secret(), b.unwrap_secret(), c.unwrap_secret()) {
        (
            BcastVal::Float { bits: ba, scalar },
            BcastVal::Float { bits: bb, .. },
            BcastVal::Float { bits: bc, .. },
        ) => {
            let fa = f64::from_bits(*ba);
            let fb = f64::from_bits(*bb);
            let fc = f64::from_bits(*bc);
            // Match C11 `((a * b) + c)` IEEE-754 evaluation deterministically across platforms.
            normalize_float(((fa * fb) + fc).to_bits(), *scalar)
        }
        (
            BcastVal::Int { val: ia, scalar },
            BcastVal::Int { val: ib, .. },
            BcastVal::Int { val: ic, .. },
        ) => normalize_int(ia.wrapping_mul(*ib).wrapping_add(*ic), *scalar),
        _ => BcastVal::Unit,
    }
}

fn eval_bit_logic(code: u32, l: &BcastVal, r: &BcastVal) -> BcastVal {
    let sec = matches!(l, BcastVal::Secret(_)) || matches!(r, BcastVal::Secret(_));
    let scalar = match l.unwrap_secret() {
        BcastVal::Int { scalar, .. } => *scalar,
        _ => ScalarType::U64,
    };
    let a = l.as_u64_bits();
    let b = r.as_u64_bits();
    let raw = match code {
        0 => a & b,
        1 => a | b,
        _ => a ^ b,
    };
    let res = normalize_int(raw as i64, scalar);
    if sec {
        BcastVal::Secret(Box::new(res))
    } else {
        res
    }
}

fn eval_cmp(code: u32, l: &BcastVal, r: &BcastVal) -> BcastVal {
    if code == 6 {
        // CtEq -> Secret<Bool>
        let eq = l.as_u64_bits() == r.as_u64_bits();
        return BcastVal::Secret(Box::new(BcastVal::Bool(eq)));
    }
    let ans = match (l.unwrap_secret(), r.unwrap_secret()) {
        (BcastVal::Float { bits: ba, .. }, BcastVal::Float { bits: bb, .. }) => {
            let fa = f64::from_bits(*ba);
            let fb = f64::from_bits(*bb);
            match code {
                0 => fa == fb,
                1 => fa != fb,
                2 => fa < fb,
                3 => fa <= fb,
                4 => fa > fb,
                _ => fa >= fb,
            }
        }
        (BcastVal::Int { val: a, scalar }, BcastVal::Int { val: b, .. })
            if scalar.is_signed() =>
        {
            match code {
                0 => a == b,
                1 => a != b,
                2 => a < b,
                3 => a <= b,
                4 => a > b,
                _ => a >= b,
            }
        }
        _ => {
            let ua = l.as_u64_bits();
            let ub = r.as_u64_bits();
            match code {
                0 => ua == ub,
                1 => ua != ub,
                2 => ua < ub,
                3 => ua <= ub,
                4 => ua > ub,
                _ => ua >= ub,
            }
        }
    };
    BcastVal::Bool(ans)
}

fn eval_arith(
    op: BcastOpcode,
    mode: ArithMode,
    l: &BcastVal,
    r: &BcastVal,
    line: u32,
) -> Result<BcastVal, BcastEvalError> {
    let sec = matches!(l, BcastVal::Secret(_)) || matches!(r, BcastVal::Secret(_));
    let out = match (l.unwrap_secret(), r.unwrap_secret()) {
        (BcastVal::Float { bits: ba, scalar }, BcastVal::Float { bits: bb, .. }) => {
            let fa = f64::from_bits(*ba);
            let fb = f64::from_bits(*bb);
            let res = match op {
                BcastOpcode::Add => fa + fb,
                BcastOpcode::Sub => fa - fb,
                BcastOpcode::Mul => fa * fb,
                _ => fa / fb,
            };
            normalize_float(res.to_bits(), *scalar)
        }
        (BcastVal::Int { val: ia, scalar }, BcastVal::Int { val: ib, .. }) => {
            if scalar.is_signed() {
                eval_signed_int_arith(op, mode, *ia, *ib, *scalar, line)?
            } else {
                eval_unsigned_int_arith(op, mode, l.as_u64_bits(), r.as_u64_bits(), *scalar, line)?
            }
        }
        _ => BcastVal::Unit,
    };
    if sec {
        Ok(BcastVal::Secret(Box::new(out)))
    } else {
        Ok(out)
    }
}

fn eval_unsigned_int_arith(
    op: BcastOpcode,
    mode: ArithMode,
    a: u64,
    b: u64,
    scalar: ScalarType,
    line: u32,
) -> Result<BcastVal, BcastEvalError> {
    let max_u: u64 = match scalar {
        ScalarType::U8 => u8::MAX as u64,
        ScalarType::U16 => u16::MAX as u64,
        ScalarType::U32 => u32::MAX as u64,
        _ => u64::MAX,
    };
    let val_u: u64 = match (op, mode) {
        (BcastOpcode::Div, _) => {
            if b == 0 {
                return Err(BcastEvalError {
                    trap_code: "E_DIV_BY_ZERO",
                    line,
                    detail: "unsigned division by zero".to_owned(),
                });
            }
            a / b
        }
        (BcastOpcode::Add, ArithMode::CheckedTrap) => a
            .checked_add(b)
            .filter(|&v| v <= max_u)
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_OVERFLOW",
                line,
                detail: "unsigned add overflow".to_owned(),
            })?,
        (BcastOpcode::Sub, ArithMode::CheckedTrap) => {
            a.checked_sub(b).ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_UNDERFLOW",
                line,
                detail: "unsigned sub underflow".to_owned(),
            })?
        }
        (BcastOpcode::Mul, ArithMode::CheckedTrap) => a
            .checked_mul(b)
            .filter(|&v| v <= max_u)
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_OVERFLOW",
                line,
                detail: "unsigned mul overflow".to_owned(),
            })?,
        (BcastOpcode::Add, ArithMode::Saturating) => a.saturating_add(b).min(max_u),
        (BcastOpcode::Sub, ArithMode::Saturating) => a.saturating_sub(b),
        (BcastOpcode::Mul, ArithMode::Saturating) => a.saturating_mul(b).min(max_u),
        (BcastOpcode::Add, _) => a.wrapping_add(b) & max_u,
        (BcastOpcode::Sub, _) => a.wrapping_sub(b) & max_u,
        (BcastOpcode::Mul, _) => a.wrapping_mul(b) & max_u,
        _ => 0,
    };
    Ok(normalize_int(val_u as i64, scalar))
}

fn eval_signed_int_arith(
    op: BcastOpcode,
    mode: ArithMode,
    a: i64,
    b: i64,
    scalar: ScalarType,
    line: u32,
) -> Result<BcastVal, BcastEvalError> {
    let (min_i, max_i): (i64, i64) = match scalar {
        ScalarType::I8 => (i8::MIN as i64, i8::MAX as i64),
        ScalarType::I16 => (i16::MIN as i64, i16::MAX as i64),
        ScalarType::I32 => (i32::MIN as i64, i32::MAX as i64),
        _ => (i64::MIN, i64::MAX),
    };
    let val_i: i64 = match (op, mode) {
        (BcastOpcode::Div, _) => {
            if b == 0 || (a == min_i && b == -1) {
                return Err(BcastEvalError {
                    trap_code: "E_DIV_OVERFLOW",
                    line,
                    detail: "signed division overflow or zero".to_owned(),
                });
            }
            a / b
        }
        (BcastOpcode::Add, ArithMode::CheckedTrap) => a
            .checked_add(b)
            .filter(|&v| v >= min_i && v <= max_i)
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_OVERFLOW",
                line,
                detail: "signed add overflow".to_owned(),
            })?,
        (BcastOpcode::Sub, ArithMode::CheckedTrap) => a
            .checked_sub(b)
            .filter(|&v| v >= min_i && v <= max_i)
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_OVERFLOW",
                line,
                detail: "signed sub overflow".to_owned(),
            })?,
        (BcastOpcode::Mul, ArithMode::CheckedTrap) => a
            .checked_mul(b)
            .filter(|&v| v >= min_i && v <= max_i)
            .ok_or_else(|| BcastEvalError {
                trap_code: "E_ARITH_OVERFLOW",
                line,
                detail: "signed mul overflow".to_owned(),
            })?,
        (BcastOpcode::Add, ArithMode::Saturating) => a.saturating_add(b).clamp(min_i, max_i),
        (BcastOpcode::Sub, ArithMode::Saturating) => a.saturating_sub(b).clamp(min_i, max_i),
        (BcastOpcode::Mul, ArithMode::Saturating) => a.saturating_mul(b).clamp(min_i, max_i),
        (BcastOpcode::Add, _) => a.wrapping_add(b),
        (BcastOpcode::Sub, _) => a.wrapping_sub(b),
        (BcastOpcode::Mul, _) => a.wrapping_mul(b),
        _ => 0,
    };
    Ok(normalize_int(val_i, scalar))
}

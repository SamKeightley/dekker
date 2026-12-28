use std::collections::BTreeMap;

use primary_ir::{
    ArithMode, BinOp, FnDecl, GuardCmp, MustGuard, PassMode, PathStep, PrimaryExpr, PrimaryStmt,
    PrimaryType, UnitVec, VerifiedModule,
};

use crate::{
    BcastConst, BcastFlags, BcastModule, BcastNode, BcastOpcode, BcastRegion, CallDesc,
    EffCallDesc, EscapeStratum, FieldOpKind, FnEntry, LinkOpKind, LoopKind, MorphDesc, PackKind,
    StratumKind, TypeInternEntry, BCAST_NONE_OPERAND,
};

struct LowerCtx<'a> {
    verified: &'a VerifiedModule,
    nodes: Vec<BcastNode>,
    types: Vec<TypeInternEntry>,
    type_map: BTreeMap<PrimaryType, u16>,
    unit_map: BTreeMap<UnitVec, u16>,
    brand_map: BTreeMap<String, u16>,
    consts: Vec<BcastConst>,
    symbols: Vec<String>,
    sym_map: BTreeMap<String, u32>,
    regions: Vec<BcastRegion>,
    packs: Vec<PackKind>,
    field_ops: Vec<FieldOpKind>,
    link_ops: Vec<LinkOpKind>,
    strata: Vec<StratumKind>,
    loops: Vec<LoopKind>,
    calls: Vec<CallDesc>,
    eff_calls: Vec<EffCallDesc>,
    morphs: Vec<MorphDesc>,
    functions: BTreeMap<String, FnEntry>,
}

impl<'a> LowerCtx<'a> {
    fn new(verified: &'a VerifiedModule) -> Self {
        let mut ctx = Self {
            verified,
            nodes: Vec::new(),
            types: Vec::new(),
            type_map: BTreeMap::new(),
            unit_map: BTreeMap::new(),
            brand_map: BTreeMap::new(),
            consts: Vec::new(),
            symbols: Vec::new(),
            sym_map: BTreeMap::new(),
            regions: Vec::new(),
            packs: Vec::new(),
            field_ops: Vec::new(),
            link_ops: Vec::new(),
            strata: Vec::new(),
            loops: Vec::new(),
            calls: Vec::new(),
            eff_calls: Vec::new(),
            morphs: Vec::new(),
            functions: BTreeMap::new(),
        };
        ctx.intern_type(&PrimaryType::Unit);
        ctx
    }

    fn intern_unit(&mut self, u: &UnitVec) -> u16 {
        if let Some(&id) = self.unit_map.get(u) {
            return id;
        }
        let id = self.unit_map.len() as u16;
        self.unit_map.insert(u.clone(), id);
        id
    }

    fn intern_brand(&mut self, b: &str) -> u16 {
        if b.is_empty() {
            return 0;
        }
        if let Some(&id) = self.brand_map.get(b) {
            return id;
        }
        let id = (self.brand_map.len() + 1) as u16;
        self.brand_map.insert(b.to_owned(), id);
        id
    }

    fn intern_type(&mut self, ty: &PrimaryType) -> u16 {
        if let Some(&id) = self.type_map.get(ty) {
            return id;
        }
        let unit_vec_id = match ty {
            PrimaryType::Scalar { units, .. } => self.intern_unit(units),
            _ => 0,
        };
        let brand_id = ty
            .handle_brand()
            .map(|(_, b)| self.intern_brand(b))
            .unwrap_or(0);
        let byte_size = ty.approx_stack_bytes();
        let align = match ty {
            PrimaryType::ColumnarSlab { .. } => 64,
            _ => (byte_size.min(8).next_power_of_two().max(1)) as u16,
        };
        let id = self.types.len() as u16;
        self.types.push(TypeInternEntry {
            byte_size,
            align,
            unit_vec_id,
            brand_id,
            ty: ty.clone(),
        });
        self.type_map.insert(ty.clone(), id);
        id
    }

    fn intern_sym(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.sym_map.get(s) {
            return id;
        }
        let id = self.symbols.len() as u32;
        self.symbols.push(s.to_owned());
        self.sym_map.insert(s.to_owned(), id);
        id
    }

    fn push_const(&mut self, c: BcastConst) -> u32 {
        let id = self.consts.len() as u32;
        self.consts.push(c);
        id
    }

    fn emit_node(
        &mut self,
        op: BcastOpcode,
        flags: BcastFlags,
        type_id: u16,
        [in_a, in_b, in_c]: [u32; 3],
        steps: &mut Vec<u32>,
    ) -> u32 {
        let idx = self.nodes.len() as u32;
        self.nodes.push(BcastNode {
            opcode: op.as_u8(),
            flags: flags.0,
            type_id,
            in_a,
            in_b,
            in_c,
        });
        steps.push(idx);
        idx
    }

    fn push_region(&mut self, label: impl Into<String>, steps: Vec<u32>) -> u32 {
        let id = self.regions.len() as u32;
        self.regions.push(BcastRegion {
            label: label.into(),
            steps,
        });
        id
    }

    fn lower_function(&mut self, func: &FnDecl) {
        let mut body_steps = Vec::new();
        let unit_tid = self.intern_type(&PrimaryType::Unit);

        // Linear effect state root `sigma_0`.
        let sigma_cid = self.push_const(BcastConst::SigmaInit);
        let mut sigma_node = self.emit_node(BcastOpcode::Const, BcastFlags::pure_sub(0), unit_tid, [sigma_cid, BCAST_NONE_OPERAND, func.line], &mut body_steps);

        let mut param_names = Vec::new();
        let mut param_modes = Vec::new();
        let mut local_types: BTreeMap<String, PrimaryType> = BTreeMap::new();

        for (p_idx, p) in func.params.iter().enumerate() {
            let eff_ty = if p.mode == PassMode::Secret && !p.ty.is_secret() {
                PrimaryType::Secret(Box::new(p.ty.clone()))
            } else {
                p.ty.clone()
            };
            let tid = self.intern_type(&eff_ty);
            let sym = self.intern_sym(&p.name);
            let pnode = self.emit_node(BcastOpcode::Param, BcastFlags::pack(EscapeStratum::S0Register, p.mode, true, 0), tid, [p_idx as u32, sym, func.line], &mut body_steps);
            self.emit_node(BcastOpcode::SymRef, BcastFlags::pack(EscapeStratum::S0Register, p.mode, true, 1), tid, [sym, pnode, func.line], &mut body_steps);
            param_names.push(p.name.clone());
            param_modes.push(p.mode);
            local_types.insert(p.name.clone(), eff_ty);
        }

        self.lower_stmts(
            &func.body,
            &mut body_steps,
            &mut sigma_node,
            &mut local_types,
        );

        let body_reg = self.push_region(format!("fn_{}_body", func.name), body_steps);
        let ret_tid = self.intern_type(&func.ret_ty);
        let fn_sym = self.intern_sym(&func.name);
        let is_pure = self
            .verified
            .inferred_caps
            .get(&func.name)
            .map(|s| s.is_empty())
            .unwrap_or(true);
        let fn_node = self.nodes.len() as u32;
        self.nodes.push(BcastNode {
            opcode: BcastOpcode::FnRegion.as_u8(),
            flags: BcastFlags::pack(EscapeStratum::S0Register, PassMode::Val, is_pure, 0).0,
            type_id: ret_tid,
            in_a: fn_sym,
            in_b: body_reg,
            in_c: func.params.len() as u32,
        });

        self.functions.insert(
            func.name.clone(),
            FnEntry {
                name: func.name.clone(),
                fn_node,
                body_region: body_reg,
                param_names,
                param_modes,
            },
        );
    }

    fn lower_stmts(
        &mut self,
        stmts: &[PrimaryStmt],
        steps: &mut Vec<u32>,
        sigma: &mut u32,
        local_types: &mut BTreeMap<String, PrimaryType>,
    ) {
        let unit_tid = self.intern_type(&PrimaryType::Unit);
        for stmt in stmts {
            match stmt {
                PrimaryStmt::Let {
                    name,
                    ty,
                    init,
                    line,
                    ..
                } => {
                    let (val_node, inferred_ty) = self.lower_expr(init, steps, sigma, local_types);
                    let final_ty = ty.clone().unwrap_or(inferred_ty);
                    let tid = self.intern_type(&final_ty);
                    let sym = self.intern_sym(name);
                    self.emit_node(BcastOpcode::SymRef, BcastFlags::pure_sub(1), tid, [sym, val_node, *line], steps);
                    local_types.insert(name.clone(), final_ty);
                }
                PrimaryStmt::Assign { target, rhs, line } => {
                    let (rhs_node, rhs_ty) = self.lower_expr(rhs, steps, sigma, local_types);
                    let tid = self.intern_type(&rhs_ty);
                    if target.steps.is_empty() {
                        let sym = self.intern_sym(&target.root);
                        self.emit_node(BcastOpcode::SymRef, BcastFlags::pure_sub(1), tid, [sym, rhs_node, *line], steps);
                    } else if let Some(PathStep::Field(f)) = target.steps.first() {
                        let fop_id = self.field_ops.len() as u32;
                        self.field_ops.push(FieldOpKind::SchemaPathWrite {
                            var_name: target.root.clone(),
                            field: f.clone(),
                        });
                        self.emit_node(BcastOpcode::Field, BcastFlags::pure_sub(1), tid, [fop_id, BCAST_NONE_OPERAND, rhs_node], steps);
                    }
                }
                PrimaryStmt::ColumnWrite {
                    slab,
                    column,
                    index,
                    rhs,
                    ..
                } => {
                    let (idx_node, _) = self.lower_expr(index, steps, sigma, local_types);
                    let (rhs_node, _) = self.lower_expr(rhs, steps, sigma, local_types);
                    let fop_id = self.field_ops.len() as u32;
                    self.field_ops.push(FieldOpKind::ColumnWrite {
                        slab: slab.clone(),
                        column: column.clone(),
                    });
                    self.emit_node(BcastOpcode::Field, BcastFlags::pack(EscapeStratum::S3ModuleSlab, PassMode::InOut, false, 1), unit_tid, [fop_id, idx_node, rhs_node], steps);
                }
                PrimaryStmt::PoolDestroy { pool, link, line } => {
                    let (link_node, _) = self.lower_expr(link, steps, sigma, local_types);
                    let lop_id = self.link_ops.len() as u32;
                    self.link_ops
                        .push(LinkOpKind::PoolDestroy { pool: pool.clone() });
                    self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::InOut, false, 1), unit_tid, [lop_id, link_node, *line], steps);
                }
                PrimaryStmt::LinkStore {
                    pool,
                    link,
                    field,
                    rhs,
                    ..
                } => {
                    let (link_node, _) = self.lower_expr(link, steps, sigma, local_types);
                    let (rhs_node, _) = self.lower_expr(rhs, steps, sigma, local_types);
                    let lop_id = self.link_ops.len() as u32;
                    self.link_ops.push(LinkOpKind::LinkStore {
                        pool: pool.clone(),
                        field: field.clone(),
                    });
                    self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::InOut, false, 2), unit_tid, [lop_id, link_node, rhs_node], steps);
                }
                PrimaryStmt::GenPoolScope {
                    pool_name,
                    schema,
                    brand,
                    width,
                    capacity,
                    body,
                    ..
                } => {
                    let mut sub_steps = Vec::new();
                    let mut sub_locals = local_types.clone();
                    sub_locals.insert(
                        pool_name.clone(),
                        PrimaryType::GenPool {
                            schema: schema.clone(),
                            brand: brand.clone(),
                            width: *width,
                            capacity: *capacity,
                        },
                    );
                    self.lower_stmts(body, &mut sub_steps, sigma, &mut sub_locals);
                    let reg_id = self.push_region(format!("gen_pool_{pool_name}"), sub_steps);
                    let st_id = self.strata.len() as u32;
                    self.strata.push(StratumKind::GenPool {
                        pool_name: pool_name.clone(),
                        schema: schema.clone(),
                        width: *width,
                        capacity: *capacity,
                    });
                    self.emit_node(BcastOpcode::Stratum, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::Val, false, 0), unit_tid, [st_id, reg_id, *capacity], steps);
                }
                PrimaryStmt::SealedPoolScope {
                    pool_name,
                    schema,
                    brand,
                    pow2_capacity,
                    body,
                    ..
                } => {
                    let mut sub_steps = Vec::new();
                    let mut sub_locals = local_types.clone();
                    sub_locals.insert(
                        pool_name.clone(),
                        PrimaryType::SealedPool {
                            schema: schema.clone(),
                            brand: brand.clone(),
                            pow2_capacity: *pow2_capacity,
                        },
                    );
                    self.lower_stmts(body, &mut sub_steps, sigma, &mut sub_locals);
                    let reg_id = self.push_region(format!("sealed_pool_{pool_name}"), sub_steps);
                    let st_id = self.strata.len() as u32;
                    self.strata.push(StratumKind::SealedPool {
                        pool_name: pool_name.clone(),
                        schema: schema.clone(),
                        pow2_capacity: *pow2_capacity,
                    });
                    self.emit_node(BcastOpcode::Stratum, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::Val, false, 1), unit_tid, [st_id, reg_id, *pow2_capacity], steps);
                }
                PrimaryStmt::ScratchScope {
                    arena_name,
                    max_bytes,
                    body,
                    ..
                } => {
                    let mut sub_steps = Vec::new();
                    let mut sub_locals = local_types.clone();
                    self.lower_stmts(body, &mut sub_steps, sigma, &mut sub_locals);
                    let reg_id = self.push_region(format!("scratch_{arena_name}"), sub_steps);
                    let st_id = self.strata.len() as u32;
                    self.strata.push(StratumKind::ScratchArena {
                        arena_name: arena_name.clone(),
                        max_bytes: *max_bytes,
                    });
                    self.emit_node(BcastOpcode::Stratum, BcastFlags::pack(EscapeStratum::S1Scratch, PassMode::Val, true, 2), unit_tid, [st_id, reg_id, *max_bytes], steps);
                }
                PrimaryStmt::Must(MustGuard {
                    lhs,
                    cmp,
                    rhs,
                    line,
                }) => {
                    let (l_n, _) = self.lower_expr(lhs, steps, sigma, local_types);
                    let (r_n, _) = self.lower_expr(rhs, steps, sigma, local_types);
                    let cmp_code: u32 = match cmp {
                        GuardCmp::Eq => 0,
                        GuardCmp::Ne => 1,
                        GuardCmp::Lt => 2,
                        GuardCmp::Le => 3,
                        GuardCmp::Gt => 4,
                        GuardCmp::Ge => 5,
                    };
                    let packed = cmp_code | (*line << 8);
                    self.emit_node(BcastOpcode::Must, BcastFlags::pure_sub(0), unit_tid, [l_n, r_n, packed], steps);
                }
                PrimaryStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let (c_n, _) = self.lower_expr(cond, steps, sigma, local_types);
                    let mut then_steps = Vec::new();
                    let mut then_locals = local_types.clone();
                    let mut then_sigma = *sigma;
                    self.lower_stmts(then_body, &mut then_steps, &mut then_sigma, &mut then_locals);
                    let then_reg = self.push_region("gamma_then", then_steps);

                    let mut else_steps = Vec::new();
                    let mut else_locals = local_types.clone();
                    let mut else_sigma = *sigma;
                    self.lower_stmts(else_body, &mut else_steps, &mut else_sigma, &mut else_locals);
                    let else_reg = self.push_region("gamma_else", else_steps);

                    let g_node = self.emit_node(BcastOpcode::Gamma, BcastFlags::pure_sub(0), unit_tid, [c_n, then_reg, else_reg], steps);
                    if then_sigma != *sigma || else_sigma != *sigma {
                        *sigma = g_node;
                    }
                }
                PrimaryStmt::ForRange {
                    var,
                    start,
                    end,
                    is_columnar_simd,
                    body,
                    line,
                } => {
                    let (s_n, s_ty) = self.lower_expr(start, steps, sigma, local_types);
                    let (e_n, _) = self.lower_expr(end, steps, sigma, local_types);
                    let mut body_steps = Vec::new();
                    let mut body_locals = local_types.clone();
                    body_locals.insert(var.clone(), s_ty);
                    self.lower_stmts(body, &mut body_steps, sigma, &mut body_locals);
                    let body_reg = self.push_region(format!("loop_{var}"), body_steps);
                    let loop_id = self.loops.len() as u32;
                    self.loops.push(LoopKind::ForRange {
                        var_name: var.clone(),
                        start_node: s_n,
                        end_node: e_n,
                    });
                    let op = if *is_columnar_simd {
                        BcastOpcode::OmegaSimd
                    } else {
                        BcastOpcode::Theta
                    };
                    self.emit_node(op, BcastFlags::pure_sub(0), unit_tid, [loop_id, body_reg, *line], steps);
                }
                PrimaryStmt::While {
                    cond,
                    max_iters,
                    body,
                    line,
                } => {
                    let mut cond_steps = Vec::new();
                    let (c_n, _) = self.lower_expr(cond, &mut cond_steps, sigma, local_types);
                    let cond_reg = self.push_region("theta_cond", cond_steps);

                    let mut body_steps = Vec::new();
                    let mut body_locals = local_types.clone();
                    self.lower_stmts(body, &mut body_steps, sigma, &mut body_locals);
                    let body_reg = self.push_region("theta_body", body_steps);

                    let loop_id = self.loops.len() as u32;
                    self.loops.push(LoopKind::While {
                        cond_region: cond_reg,
                        cond_node: c_n,
                        max_iters: *max_iters,
                    });
                    self.emit_node(BcastOpcode::Theta, BcastFlags::pure_sub(1), unit_tid, [loop_id, body_reg, *line], steps);
                }
                PrimaryStmt::Zeroize { var, line } => {
                    let sym = self.intern_sym(var);
                    self.emit_node(BcastOpcode::SymRef, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Secret, false, 3), unit_tid, [sym, BCAST_NONE_OPERAND, *line], steps);
                }
                PrimaryStmt::ExprStmt(e) => {
                    let _ = self.lower_expr(e, steps, sigma, local_types);
                }
                PrimaryStmt::Return { value, line } => {
                    let (v_n, v_ty) = if let Some(v) = value {
                        self.lower_expr(v, steps, sigma, local_types)
                    } else {
                        (BCAST_NONE_OPERAND, PrimaryType::Unit)
                    };
                    let tid = self.intern_type(&v_ty);
                    self.emit_node(BcastOpcode::FailRet, BcastFlags::pure_sub(0), tid, [v_n, BCAST_NONE_OPERAND, *line], steps);
                }
            }
        }
    }

    fn lower_expr(
        &mut self,
        expr: &PrimaryExpr,
        steps: &mut Vec<u32>,
        sigma: &mut u32,
        local_types: &BTreeMap<String, PrimaryType>,
    ) -> (u32, PrimaryType) {
        match expr {
            PrimaryExpr::BoolLit { val, line } => {
                let ty = PrimaryType::bool_ty();
                let tid = self.intern_type(&ty);
                let cid = self.push_const(BcastConst::Bool(*val));
                let n = self.emit_node(BcastOpcode::Const, BcastFlags::pure_sub(0), tid, [cid, BCAST_NONE_OPERAND, *line], steps);
                (n, ty)
            }
            PrimaryExpr::IntLit {
                val,
                scalar,
                units,
                line,
            } => {
                let ty = PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.clone(),
                };
                let tid = self.intern_type(&ty);
                let cid = self.push_const(BcastConst::Int {
                    val: *val,
                    scalar: *scalar,
                });
                let n = self.emit_node(BcastOpcode::Const, BcastFlags::pure_sub(0), tid, [cid, BCAST_NONE_OPERAND, *line], steps);
                (n, ty)
            }
            PrimaryExpr::FloatLit {
                bits,
                scalar,
                units,
                line,
            } => {
                let ty = PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.clone(),
                };
                let tid = self.intern_type(&ty);
                let cid = self.push_const(BcastConst::Float {
                    bits: *bits,
                    scalar: *scalar,
                });
                let n = self.emit_node(BcastOpcode::Const, BcastFlags::pure_sub(0), tid, [cid, BCAST_NONE_OPERAND, *line], steps);
                (n, ty)
            }
            PrimaryExpr::Var { path, line, .. } => {
                let mut ty = local_types
                    .get(&path.root)
                    .cloned()
                    .unwrap_or(PrimaryType::Unit);
                let tid = self.intern_type(&ty);
                let sym = self.intern_sym(&path.root);
                let mut cur = self.emit_node(BcastOpcode::SymRef, BcastFlags::pure_sub(0), tid, [sym, BCAST_NONE_OPERAND, *line], steps);
                for step in &path.steps {
                    if let PathStep::Field(f) = step {
                        if let PrimaryType::Schema { name, .. } = &ty {
                            if let Some(fty) = self
                                .verified
                                .module
                                .schemas
                                .get(name)
                                .and_then(|s| s.fields.get(f))
                            {
                                ty = fty.clone();
                            }
                        }
                        let ftid = self.intern_type(&ty);
                        let fop_id = self.field_ops.len() as u32;
                        self.field_ops
                            .push(FieldOpKind::SchemaFieldRead { field: f.clone() });
                        cur = self.emit_node(BcastOpcode::Field, BcastFlags::pure_sub(0), ftid, [fop_id, cur, *line], steps);
                    }
                }
                (cur, ty)
            }
            PrimaryExpr::RawLinkForge {
                target_ty, line, ..
            } => {
                let tid = self.intern_type(target_ty);
                let n = self.emit_node(BcastOpcode::Hole, BcastFlags::pure_sub(0), tid, [0, 0, *line], steps);
                (n, target_ty.clone())
            }
            PrimaryExpr::Binary {
                op,
                mode,
                lhs,
                rhs,
                line,
            } => {
                let (l_n, l_ty) = self.lower_expr(lhs, steps, sigma, local_types);
                let (r_n, r_ty) = self.lower_expr(rhs, steps, sigma, local_types);
                let sec = l_ty.is_secret() || r_ty.is_secret();
                let li = l_ty.unwrap_secret().unwrap_or(&l_ty);
                let ri = r_ty.unwrap_secret().unwrap_or(&r_ty);

                if op.is_comparison() {
                    let cmp_code = match op {
                        BinOp::Eq => 0,
                        BinOp::Ne => 1,
                        BinOp::Lt => 2,
                        BinOp::Le => 3,
                        BinOp::Gt => 4,
                        _ => 5,
                    };
                    let out_ty = PrimaryType::bool_ty();
                    let tid = self.intern_type(&out_ty);
                    let n = self.emit_node(BcastOpcode::Cmp, BcastFlags::pure_sub(0), tid, [l_n, r_n, cmp_code], steps);
                    return (n, out_ty);
                }

                let inner_ty = match (op, li, ri) {
                    (
                        BinOp::Mul,
                        PrimaryType::Scalar { scalar, units: u1 },
                        PrimaryType::Scalar { units: u2, .. },
                    ) => PrimaryType::Scalar {
                        scalar: *scalar,
                        units: u1.combine(u2, 1),
                    },
                    (
                        BinOp::Div,
                        PrimaryType::Scalar { scalar, units: u1 },
                        PrimaryType::Scalar { units: u2, .. },
                    ) => PrimaryType::Scalar {
                        scalar: *scalar,
                        units: u1.combine(u2, -1),
                    },
                    _ => li.clone(),
                };
                let out_ty = if sec {
                    PrimaryType::Secret(Box::new(inner_ty))
                } else {
                    inner_ty
                };
                let tid = self.intern_type(&out_ty);

                if op.is_bitwise() {
                    let bit_code = match op {
                        BinOp::BitAnd => 0,
                        BinOp::BitOr => 1,
                        _ => 2,
                    };
                    let n = self.emit_node(BcastOpcode::BitLogic, BcastFlags::pure_sub(0), tid, [l_n, r_n, bit_code], steps);
                    return (n, out_ty);
                }

                let bop = match op {
                    BinOp::Add => BcastOpcode::Add,
                    BinOp::Sub => BcastOpcode::Sub,
                    BinOp::Mul => BcastOpcode::Mul,
                    _ => BcastOpcode::Div,
                };
                let mode_bits = match mode {
                    ArithMode::CheckedTrap => 0,
                    ArithMode::ProvenUnchecked => 1,
                    ArithMode::Wrapping => 2,
                    ArithMode::Saturating => 3,
                };
                let pmode = if sec { PassMode::Secret } else { PassMode::Val };
                let n = self.emit_node(bop, BcastFlags::pack(EscapeStratum::S0Register, pmode, true, mode_bits), tid, [l_n, r_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::Fma { a, b, c, .. } => {
                let (a_n, _) = self.lower_expr(a, steps, sigma, local_types);
                let (b_n, _) = self.lower_expr(b, steps, sigma, local_types);
                let (c_n, c_ty) = self.lower_expr(c, steps, sigma, local_types);
                let tid = self.intern_type(&c_ty);
                let n = self.emit_node(BcastOpcode::Fma, BcastFlags::pure_sub(0), tid, [a_n, b_n, c_n], steps);
                (n, c_ty)
            }
            PrimaryExpr::CtEq { lhs, rhs, .. } => {
                let (l_n, _) = self.lower_expr(lhs, steps, sigma, local_types);
                let (r_n, _) = self.lower_expr(rhs, steps, sigma, local_types);
                let out_ty = PrimaryType::Secret(Box::new(PrimaryType::bool_ty()));
                let tid = self.intern_type(&out_ty);
                let n = self.emit_node(BcastOpcode::Cmp, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Secret, true, 0), tid, [l_n, r_n, 6], // CtEq
                    steps);
                (n, out_ty)
            }
            PrimaryExpr::CtSelect {
                cond_secret,
                if_true,
                if_false,
                ..
            } => {
                let (c_n, _) = self.lower_expr(cond_secret, steps, sigma, local_types);
                let (t_n, t_ty) = self.lower_expr(if_true, steps, sigma, local_types);
                let (f_n, _) = self.lower_expr(if_false, steps, sigma, local_types);
                let inner = t_ty.unwrap_secret().cloned().unwrap_or(t_ty);
                let out_ty = PrimaryType::Secret(Box::new(inner));
                let tid = self.intern_type(&out_ty);
                let n = self.emit_node(BcastOpcode::Select, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Secret, true, 0), tid, [c_n, t_n, f_n], steps);
                (n, out_ty)
            }
            PrimaryExpr::WrapSecret { inner, line } => {
                let (in_n, in_ty) = self.lower_expr(inner, steps, sigma, local_types);
                let out_ty = if in_ty.is_secret() {
                    in_ty
                } else {
                    PrimaryType::Secret(Box::new(in_ty))
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::WrapSecret);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Secret, true, 0), tid, [pid, in_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::DeclassifySecret { inner, line } => {
                let (in_n, in_ty) = self.lower_expr(inner, steps, sigma, local_types);
                let out_ty = in_ty.unwrap_secret().cloned().unwrap_or(in_ty);
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::DeclassifySecret);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, in_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::Some { inner, line } => {
                let (in_n, in_ty) = self.lower_expr(inner, steps, sigma, local_types);
                let out_ty = PrimaryType::Option(Box::new(in_ty));
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::OptionSome);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, in_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::NoneLit { inner_ty, line } => {
                let out_ty = PrimaryType::Option(Box::new(inner_ty.clone()));
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::OptionNone);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, BCAST_NONE_OPERAND, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::IsSome { expr, .. } => {
                let (e_n, _) = self.lower_expr(expr, steps, sigma, local_types);
                let out_ty = PrimaryType::bool_ty();
                let tid = self.intern_type(&out_ty);
                let n = self.emit_node(BcastOpcode::Cmp, BcastFlags::pure_sub(0), tid, [e_n, BCAST_NONE_OPERAND, 7], // IsSome
                    steps);
                (n, out_ty)
            }
            PrimaryExpr::UnwrapOr {
                opt,
                fallback,
                line,
            } => {
                let (o_n, o_ty) = self.lower_expr(opt, steps, sigma, local_types);
                let (fb_n, fb_ty) = self.lower_expr(fallback, steps, sigma, local_types);
                let out_ty = match o_ty {
                    PrimaryType::Option(inner) => *inner,
                    _ => fb_ty,
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::UnwrapOr {
                    fallback_node: fb_n,
                });
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, o_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::OkVal { val, err_ty, line } => {
                let (v_n, ok_ty) = self.lower_expr(val, steps, sigma, local_types);
                let out_ty = PrimaryType::Result {
                    ok: Box::new(ok_ty),
                    err: Box::new(err_ty.clone()),
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::ResultOk);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, v_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::ErrVal { err, ok_ty, line } => {
                let (e_n, err_ty) = self.lower_expr(err, steps, sigma, local_types);
                let out_ty = PrimaryType::Result {
                    ok: Box::new(ok_ty.clone()),
                    err: Box::new(err_ty),
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::ResultErr);
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, e_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::TryPropagate { res, line } => {
                let (r_n, r_ty) = self.lower_expr(res, steps, sigma, local_types);
                let ok_ty = match r_ty {
                    PrimaryType::Result { ok, .. } => *ok,
                    other => other,
                };
                let tid = self.intern_type(&ok_ty);
                let n = self.emit_node(BcastOpcode::FailRet, BcastFlags::pure_sub(1), tid, [r_n, BCAST_NONE_OPERAND, *line], steps);
                (n, ok_ty)
            }
            PrimaryExpr::SchemaInit {
                schema,
                brand,
                state,
                fields,
                line,
            } => {
                let mut field_names = Vec::new();
                let mut field_nodes = Vec::new();
                for (fname, fexpr) in fields {
                    let (fn_idx, _) = self.lower_expr(fexpr, steps, sigma, local_types);
                    field_names.push(fname.clone());
                    field_nodes.push(fn_idx);
                }
                let out_ty = PrimaryType::Schema {
                    name: schema.clone(),
                    brand: brand.clone(),
                    state: state.clone(),
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::Schema {
                    schema: schema.clone(),
                    field_names,
                    field_nodes,
                });
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, BCAST_NONE_OPERAND, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::VariantInit {
                variant,
                case_name,
                payload,
                line,
            } => {
                let p_node = payload
                    .as_ref()
                    .map(|p| self.lower_expr(p, steps, sigma, local_types).0);
                let out_ty = PrimaryType::Variant {
                    name: variant.clone(),
                };
                let tid = self.intern_type(&out_ty);
                let pid = self.packs.len() as u32;
                self.packs.push(PackKind::Variant {
                    variant: variant.clone(),
                    case_name: case_name.clone(),
                    payload_node: p_node,
                });
                let n = self.emit_node(BcastOpcode::Pack, BcastFlags::pure_sub(0), tid, [pid, p_node.unwrap_or(BCAST_NONE_OPERAND), *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::ColumnRead {
                slab,
                column,
                index,
                line,
            } => {
                let (idx_n, _) = self.lower_expr(index, steps, sigma, local_types);
                let schema_name = local_types
                    .get(slab)
                    .and_then(|t| match t {
                        PrimaryType::ColumnarSlab { schema, .. } => Some(schema.clone()),
                        _ => None,
                    })
                    .or_else(|| self.verified.module.slabs.get(slab).map(|s| s.schema.clone()))
                    .unwrap_or_default();
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&schema_name)
                    .and_then(|s| s.fields.get(column))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                let tid = self.intern_type(&fty);
                let fop_id = self.field_ops.len() as u32;
                self.field_ops.push(FieldOpKind::ColumnRead {
                    slab: slab.clone(),
                    column: column.clone(),
                });
                let n = self.emit_node(BcastOpcode::Field, BcastFlags::pack(EscapeStratum::S3ModuleSlab, PassMode::In, true, 0), tid, [fop_id, idx_n, *line], steps);
                (n, fty)
            }
            PrimaryExpr::PoolMint { pool, init, line } => {
                let (init_n, _) = self.lower_expr(init, steps, sigma, local_types);
                let out_ty = match local_types.get(pool) {
                    Some(PrimaryType::GenPool {
                        schema,
                        brand,
                        width,
                        ..
                    }) => PrimaryType::GenLink {
                        schema: schema.clone(),
                        brand: brand.clone(),
                        width: *width,
                    },
                    _ => PrimaryType::u64_ty(),
                };
                let tid = self.intern_type(&out_ty);
                let lop_id = self.link_ops.len() as u32;
                self.link_ops
                    .push(LinkOpKind::PoolMint { pool: pool.clone() });
                let n = self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::InOut, false, 0), tid, [lop_id, init_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::PoolGet {
                pool,
                link,
                field,
                line,
            } => {
                let (link_n, _) = self.lower_expr(link, steps, sigma, local_types);
                let schema_name = match local_types.get(pool) {
                    Some(PrimaryType::GenPool { schema, .. }) => schema.clone(),
                    _ => String::new(),
                };
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&schema_name)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                let out_ty = PrimaryType::Option(Box::new(fty));
                let tid = self.intern_type(&out_ty);
                let lop_id = self.link_ops.len() as u32;
                self.link_ops.push(LinkOpKind::PoolOptGet {
                    pool: pool.clone(),
                    field: field.clone(),
                });
                let n = self.emit_node(BcastOpcode::LinkOptGet, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::In, true, 0), tid, [lop_id, link_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::LinkDeref {
                pool,
                link,
                field,
                line,
            } => {
                let (link_n, _) = self.lower_expr(link, steps, sigma, local_types);
                let schema_name = match local_types.get(pool) {
                    Some(PrimaryType::GenPool { schema, .. }) => schema.clone(),
                    _ => String::new(),
                };
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&schema_name)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                let tid = self.intern_type(&fty);
                let lop_id = self.link_ops.len() as u32;
                self.link_ops.push(LinkOpKind::LinkDeref {
                    pool: pool.clone(),
                    field: field.clone(),
                });
                let n = self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::In, false, 3), tid, [lop_id, link_n, *line], steps);
                (n, fty)
            }
            PrimaryExpr::SealedMint { pool, init, line } => {
                let (init_n, _) = self.lower_expr(init, steps, sigma, local_types);
                let out_ty = match local_types.get(pool) {
                    Some(PrimaryType::SealedPool {
                        schema,
                        brand,
                        pow2_capacity,
                    }) => PrimaryType::SealedCoord {
                        schema: schema.clone(),
                        brand: brand.clone(),
                        mask: pow2_capacity.saturating_sub(1),
                    },
                    _ => PrimaryType::u32_ty(),
                };
                let tid = self.intern_type(&out_ty);
                let lop_id = self.link_ops.len() as u32;
                self.link_ops
                    .push(LinkOpKind::SealedMint { pool: pool.clone() });
                let n = self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::InOut, false, 0), tid, [lop_id, init_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::SealedRead {
                pool,
                coord,
                field,
                line,
            } => {
                let (coord_n, _) = self.lower_expr(coord, steps, sigma, local_types);
                let schema_name = match local_types.get(pool) {
                    Some(PrimaryType::SealedPool { schema, .. }) => schema.clone(),
                    _ => String::new(),
                };
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&schema_name)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                let tid = self.intern_type(&fty);
                let lop_id = self.link_ops.len() as u32;
                self.link_ops.push(LinkOpKind::SealedRead {
                    pool: pool.clone(),
                    field: field.clone(),
                });
                let n = self.emit_node(BcastOpcode::LinkTrapOp, BcastFlags::pack(EscapeStratum::S2ScopedPool, PassMode::In, true, 3), tid, [lop_id, coord_n, *line], steps);
                (n, fty)
            }
            PrimaryExpr::MorphState {
                base_var,
                next_state,
                updated_fields,
                line,
            } => {
                let mut updates = Vec::new();
                for (fname, fexpr) in updated_fields {
                    let (fn_idx, _) = self.lower_expr(fexpr, steps, sigma, local_types);
                    updates.push((fname.clone(), fn_idx));
                }
                let base_ty = local_types
                    .get(base_var)
                    .cloned()
                    .unwrap_or(PrimaryType::Unit);
                let base_sym = self.intern_sym(base_var);
                let base_tid = self.intern_type(&base_ty);
                let base_n = self.emit_node(BcastOpcode::SymRef, BcastFlags::pure_sub(0), base_tid, [base_sym, BCAST_NONE_OPERAND, *line], steps);
                let out_ty = match base_ty {
                    PrimaryType::Schema { name, brand, .. } => PrimaryType::Schema {
                        name,
                        brand,
                        state: Some(next_state.clone()),
                    },
                    other => other,
                };
                let tid = self.intern_type(&out_ty);
                let mid = self.morphs.len() as u32;
                self.morphs.push(MorphDesc {
                    base_var: base_var.clone(),
                    next_state: next_state.clone(),
                    updates,
                });
                let n = self.emit_node(BcastOpcode::MorphState, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Iso, true, 0), tid, [mid, base_n, *line], steps);
                (n, out_ty)
            }
            PrimaryExpr::Call { callee, args, line } => {
                let mut arg_nodes = Vec::with_capacity(args.len());
                for a in args {
                    arg_nodes.push(self.lower_expr(a, steps, sigma, local_types).0);
                }
                let ret_ty = self
                    .verified
                    .module
                    .functions
                    .get(callee)
                    .map(|f| f.ret_ty.clone())
                    .unwrap_or(PrimaryType::Unit);
                let tid = self.intern_type(&ret_ty);
                let cid = self.calls.len() as u32;
                self.calls.push(CallDesc {
                    callee: callee.clone(),
                    arg_nodes,
                });
                let callee_pure = self
                    .verified
                    .inferred_caps
                    .get(callee)
                    .map(|s| s.is_empty())
                    .unwrap_or(true);
                let n = self.emit_node(BcastOpcode::SymRef, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Val, callee_pure, 2), tid, [cid, *sigma, *line], steps);
                if !callee_pure {
                    *sigma = n;
                }
                (n, ret_ty)
            }
            PrimaryExpr::EffectCall {
                effect,
                op,
                args,
                line,
            } => {
                let mut arg_nodes = Vec::with_capacity(args.len());
                for a in args {
                    arg_nodes.push(self.lower_expr(a, steps, sigma, local_types).0);
                }
                let ret_ty = self
                    .verified
                    .module
                    .effects
                    .get(effect)
                    .and_then(|e| e.ops.get(op))
                    .map(|o| o.ret.clone())
                    .unwrap_or(PrimaryType::Unit);
                let tid = self.intern_type(&ret_ty);
                let eid = self.eff_calls.len() as u32;
                self.eff_calls.push(EffCallDesc {
                    effect: effect.clone(),
                    op: op.clone(),
                    arg_nodes,
                });
                let n = self.emit_node(BcastOpcode::EffCall, BcastFlags::pack(EscapeStratum::S0Register, PassMode::Val, false, 0), tid, [eid, *sigma, *line], steps);
                // Thread linear effect edge `sigma_k -> sigma_{k+1}`!
                *sigma = n;
                (n, ret_ty)
            }
        }
    }
}

/// Lowers a verified `PrimaryModule` into a flat 16-byte `BcastModule` RVSDG stream.
pub fn lower_to_bcast(verified: &VerifiedModule) -> BcastModule {
    let mut ctx = LowerCtx::new(verified);
    let funcs: Vec<FnDecl> = verified.module.functions.values().cloned().collect();
    for f in &funcs {
        ctx.lower_function(f);
    }
    BcastModule {
        name: verified.module.name.clone(),
        dialect: verified.module.dialect.as_str().to_owned(),
        profile: verified.module.profile.as_str().to_owned(),
        nodes: ctx.nodes,
        types: ctx.types,
        consts: ctx.consts,
        symbols: ctx.symbols,
        regions: ctx.regions,
        packs: ctx.packs,
        field_ops: ctx.field_ops,
        link_ops: ctx.link_ops,
        strata: ctx.strata,
        loops: ctx.loops,
        calls: ctx.calls,
        eff_calls: ctx.eff_calls,
        morphs: ctx.morphs,
        functions: ctx.functions,
    }
}

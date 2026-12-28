use crate::{
    BcastConst, BcastFlags, BcastModule, BcastOpcode, FieldOpKind, LinkOpKind, LoopKind, PackKind,
    StratumKind, BCAST_NONE_OPERAND,
};

/// Produces deterministic human-readable RVSDG disassembly grouped into 64B cache lines (4 nodes/line).
pub fn disassemble_bcast(module: &BcastModule) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "; BCAST 128-Bit RVSDG Disassembly | module={} | dialect={} | profile={}\n",
        module.name, module.dialect, module.profile
    ));
    out.push_str(&format!(
        "; nodes={} ({} bytes, {} x 64B cache lines) | interned_types={}\n\n",
        module.nodes.len(),
        module.raw_node_bytes(),
        module.cache_lines_64b(),
        module.types.len()
    ));

    for (idx, node) in module.nodes.iter().enumerate() {
        if idx % 4 == 0 {
            let end_idx = (idx + 3).min(module.nodes.len().saturating_sub(1));
            out.push_str(&format!(
                "; --- [64B Cache Line {:03} | %n{:04}..%n{:04}] ---\n",
                idx / 4,
                idx,
                end_idx
            ));
        }
        let op = BcastOpcode::from_u8(node.opcode);
        let mnemonic = op.map(|o| o.mnemonic()).unwrap_or("UNKNOWN");
        let flags = BcastFlags(node.flags);
        let pure_tag = if flags.is_pure() { "pure" } else { "eff" };
        let detail = describe_node(module, op, flags, node.in_a, node.in_b, node.in_c);
        out.push_str(&format!(
            "  %n{:04} = {:<13} [t{:02}, {}, f=0x{:02x}] {}\n",
            idx, mnemonic, node.type_id, pure_tag, node.flags, detail
        ));
    }

    out
}

fn fmt_op(n: u32) -> String {
    if n == BCAST_NONE_OPERAND {
        "_".to_owned()
    } else {
        format!("%n{n:04}")
    }
}

fn describe_node(
    m: &BcastModule,
    op: Option<BcastOpcode>,
    flags: BcastFlags,
    a: u32,
    b: u32,
    c: u32,
) -> String {
    let Some(opcode) = op else {
        return format!("raw({a}, {b}, {c})");
    };
    match opcode {
        BcastOpcode::Const => match m.consts.get(a as usize) {
            Some(BcastConst::Unit) => "()".to_owned(),
            Some(BcastConst::Bool(v)) => format!("{v}"),
            Some(BcastConst::Int { val, scalar }) => format!("{val}:{}", scalar.as_str()),
            Some(BcastConst::Float { bits, scalar }) => {
                format!("{:?}:{}", f64::from_bits(*bits), scalar.as_str())
            }
            Some(BcastConst::SigmaInit) => "sigma_0".to_owned(),
            None => format!("const#{a}"),
        },
        BcastOpcode::Param => {
            let sym = m.symbols.get(b as usize).map(String::as_str).unwrap_or("?");
            format!("arg#{a} ({sym})")
        }
        BcastOpcode::SymRef => match flags.sub_op() {
            0 => {
                let sym = m.symbols.get(a as usize).map(String::as_str).unwrap_or("?");
                format!("read ${sym}")
            }
            1 => {
                let sym = m.symbols.get(a as usize).map(String::as_str).unwrap_or("?");
                format!("bind ${sym} := {}", fmt_op(b))
            }
            2 => {
                if let Some(cd) = m.calls.get(a as usize) {
                    let args: Vec<String> = cd.arg_nodes.iter().copied().map(fmt_op).collect();
                    format!("call @{}({})", cd.callee, args.join(", "))
                } else {
                    format!("call#{a}")
                }
            }
            _ => {
                let sym = m.symbols.get(a as usize).map(String::as_str).unwrap_or("?");
                format!("zeroize ${sym}")
            }
        },
        BcastOpcode::Add | BcastOpcode::Sub | BcastOpcode::Mul | BcastOpcode::Div => {
            format!(
                "{}, {} (mode={:?}, line={c})",
                fmt_op(a),
                fmt_op(b),
                flags.arith_mode()
            )
        }
        BcastOpcode::Fma => format!("{}, {}, {}", fmt_op(a), fmt_op(b), fmt_op(c)),
        BcastOpcode::BitLogic | BcastOpcode::Cmp => {
            format!("{}, {} (op={c})", fmt_op(a), fmt_op(b))
        }
        BcastOpcode::Select => format!("cond={}, {}, {}", fmt_op(a), fmt_op(b), fmt_op(c)),
        BcastOpcode::Pack => match m.packs.get(a as usize) {
            Some(PackKind::Schema {
                schema,
                field_names,
                field_nodes,
            }) => {
                let pairs: Vec<String> = field_names
                    .iter()
                    .zip(field_nodes.iter())
                    .map(|(k, v)| format!("{k}:{}", fmt_op(*v)))
                    .collect();
                format!("schema {schema} {{ {} }}", pairs.join(", "))
            }
            Some(PackKind::OptionSome) => format!("Some({})", fmt_op(b)),
            Some(PackKind::OptionNone) => "None".to_owned(),
            Some(PackKind::ResultOk) => format!("Ok({})", fmt_op(b)),
            Some(PackKind::ResultErr) => format!("Err({})", fmt_op(b)),
            Some(PackKind::WrapSecret) => format!("Secret({})", fmt_op(b)),
            Some(PackKind::DeclassifySecret) => format!("Declassify({})", fmt_op(b)),
            Some(PackKind::UnwrapOr { fallback_node }) => {
                format!("{} ?? {}", fmt_op(b), fmt_op(*fallback_node))
            }
            Some(PackKind::Variant {
                variant,
                case_name,
                payload_node,
            }) => format!(
                "{variant}::{case_name}({})",
                payload_node.map(fmt_op).unwrap_or_default()
            ),
            None => format!("pack#{a}"),
        },
        BcastOpcode::Field => match m.field_ops.get(a as usize) {
            Some(FieldOpKind::SchemaFieldRead { field }) => format!("{}.{field}", fmt_op(b)),
            Some(FieldOpKind::SchemaPathWrite { var_name, field }) => {
                format!("${var_name}.{field} := {}", fmt_op(c))
            }
            Some(FieldOpKind::ColumnRead { slab, column }) => {
                format!("{slab}.col_{column}[{}]", fmt_op(b))
            }
            Some(FieldOpKind::ColumnWrite { slab, column }) => {
                format!("{slab}.col_{column}[{}] := {}", fmt_op(b), fmt_op(c))
            }
            None => format!("field#{a}"),
        },
        BcastOpcode::LinkTrapOp | BcastOpcode::LinkOptGet => match m.link_ops.get(a as usize) {
            Some(LinkOpKind::PoolMint { pool }) => format!("{pool}.mint({})", fmt_op(b)),
            Some(LinkOpKind::PoolDestroy { pool }) => format!("{pool}.destroy({})", fmt_op(b)),
            Some(LinkOpKind::LinkDeref { pool, field }) => {
                format!("{pool}[{}]~>{field}", fmt_op(b))
            }
            Some(LinkOpKind::LinkStore { pool, field }) => {
                format!("{pool}[{}]~>{field} := {}", fmt_op(b), fmt_op(c))
            }
            Some(LinkOpKind::PoolOptGet { pool, field }) => {
                format!("{pool}.get({}).{field}", fmt_op(b))
            }
            Some(LinkOpKind::SealedMint { pool }) => format!("{pool}.sealed_mint({})", fmt_op(b)),
            Some(LinkOpKind::SealedRead { pool, field }) => {
                format!("{pool}.sealed_read({}).{field}", fmt_op(b))
            }
            None => format!("link_op#{a}"),
        },
        BcastOpcode::Gamma => format!("cond={}, then=reg#{b}, else=reg#{c}", fmt_op(a)),
        BcastOpcode::Theta | BcastOpcode::OmegaSimd => match m.loops.get(a as usize) {
            Some(LoopKind::ForRange {
                var_name,
                start_node,
                end_node,
            }) => format!(
                "for ${var_name} in {}..{} body=reg#{b}",
                fmt_op(*start_node),
                fmt_op(*end_node)
            ),
            Some(LoopKind::While {
                cond_region,
                cond_node,
                max_iters,
            }) => format!(
                "while (reg#{cond_region}:{}) max={max_iters} body=reg#{b}",
                fmt_op(*cond_node)
            ),
            None => format!("loop#{a} body=reg#{b}"),
        },
        BcastOpcode::Stratum => match m.strata.get(a as usize) {
            Some(StratumKind::GenPool {
                pool_name,
                schema,
                width,
                capacity,
            }) => format!(
                "gen_pool ${pool_name}: {schema}[{capacity}, {}B] body=reg#{b}",
                width.byte_size()
            ),
            Some(StratumKind::SealedPool {
                pool_name,
                schema,
                pow2_capacity,
            }) => format!("sealed_pool ${pool_name}: {schema}[{pow2_capacity}] body=reg#{b}"),
            Some(StratumKind::ScratchArena {
                arena_name,
                max_bytes,
            }) => format!("scratch ${arena_name}[{max_bytes}B] body=reg#{b}"),
            None => format!("stratum#{a}"),
        },
        BcastOpcode::FnRegion => {
            let sym = m.symbols.get(a as usize).map(String::as_str).unwrap_or("?");
            format!("fn @{sym}(params={c}) body=reg#{b}")
        }
        BcastOpcode::Must => format!("must({}, {}, cmp_line=0x{c:x})", fmt_op(a), fmt_op(b)),
        BcastOpcode::FailRet => {
            if flags.sub_op() == 1 {
                format!("try_propagate? {}", fmt_op(a))
            } else {
                format!("return {}", fmt_op(a))
            }
        }
        BcastOpcode::EffCall => {
            if let Some(ed) = m.eff_calls.get(a as usize) {
                let args: Vec<String> = ed.arg_nodes.iter().copied().map(fmt_op).collect();
                format!(
                    "@{}.{}({}) [sigma_in={}]",
                    ed.effect,
                    ed.op,
                    args.join(", "),
                    fmt_op(b)
                )
            } else {
                format!("eff#{a}")
            }
        }
        _ => format!("({}, {}, {})", fmt_op(a), fmt_op(b), fmt_op(c)),
    }
}

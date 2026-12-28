use crate::types::PrimaryType;
use crate::verify::{ColumnAccessKind, VerifiedModule};

/// Emits unified expanded contract outline (`.dki` / `.bcki` / `.vdi`) for a verified module.
pub fn emit_contract_outline(verified: &VerifiedModule) -> String {
    let m = &verified.module;
    let mut out = String::new();
    out.push_str(&format!(
        "// Primary Unified Contract Outline ({})\n",
        m.dialect.outline_extension()
    ));
    out.push_str(&format!(
        "module {} [dialect={}, profile={}]\n",
        m.name,
        m.dialect.as_str(),
        m.profile.as_str()
    ));

    if let Some(ceiling) = &m.module_ceiling_caps {
        let caps: Vec<&str> = ceiling.iter().map(String::as_str).collect();
        out.push_str(&format!("ceiling_capabilities [{}]\n", caps.join(", ")));
    }
    out.push('\n');

    for s in m.schemas.values() {
        let brand_suffix = s
            .brand_param
            .as_ref()
            .map(|b| format!("<{b}>"))
            .unwrap_or_default();
        out.push_str(&format!("schema {}{} {{\n", s.name, brand_suffix));
        for (fname, fty) in &s.fields {
            out.push_str(&format!("  {}: {}\n", fname, format_outline_type(fty)));
        }
        out.push_str("}\n\n");
    }

    for f in m.functions.values() {
        if let Some(isr) = f.isr_max_stack_bytes {
            let est = verified
                .estimated_stack_bytes
                .get(&f.name)
                .copied()
                .unwrap_or(0);
            out.push_str(&format!(
                "@isr(max_stack_bytes = {}, verified_stack_bytes = {})\n",
                isr, est
            ));
        }
        let params_rendered: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                let restrict_tag = verified
                    .restrict_proofs
                    .get(&f.name)
                    .and_then(|rp| rp.params.get(&p.name))
                    .map(|cert| {
                        if cert.is_restrict_ptr && cert.is_const_target {
                            " [const restrict]"
                        } else if cert.is_restrict_ptr {
                            " [restrict]"
                        } else {
                            ""
                        }
                    })
                    .unwrap_or("");
                format!(
                    "{} {}: {}{}",
                    p.mode.as_str(),
                    p.name,
                    format_outline_type(&p.ty),
                    restrict_tag
                )
            })
            .collect();

        let caps_list: Vec<&str> = verified
            .inferred_caps
            .get(&f.name)
            .map(|s| s.iter().map(String::as_str).collect())
            .unwrap_or_default();

        out.push_str(&format!(
            "fn {}({}) -> {} using [{}]",
            f.name,
            params_rendered.join(", "),
            format_outline_type(&f.ret_ty),
            caps_list.join(", ")
        ));

        if let Some(rp) = verified.restrict_proofs.get(&f.name) {
            if !rp.column_certs.is_empty() {
                out.push_str(" {\n");
                for ((slab, col), kind) in &rp.column_certs {
                    let qual = match kind {
                        ColumnAccessKind::ReadOnlyConstRestrict => "const restrict (read-only)",
                        ColumnAccessKind::ReadWriteRestrict => "restrict (read-write)",
                    };
                    out.push_str(&format!("  column_proof {}.{}: {}\n", slab, col, qual));
                }
                out.push_str("}\n");
            } else {
                out.push('\n');
            }
        } else {
            out.push('\n');
        }
    }

    out
}

pub fn format_outline_type(ty: &PrimaryType) -> String {
    match ty {
        PrimaryType::Unit => "void".to_owned(),
        PrimaryType::Scalar { scalar, units } => {
            if units.is_dimensionless() {
                scalar.as_str().to_owned()
            } else {
                format!("{}{}", scalar.as_str(), units)
            }
        }
        PrimaryType::Secret(inner) => format!("Secret<{}>", format_outline_type(inner)),
        PrimaryType::Option(inner) => format!("{}?", format_outline_type(inner)),
        PrimaryType::Result { ok, err } => {
            format!("{} ! {}", format_outline_type(ok), format_outline_type(err))
        }
        PrimaryType::Schema {
            name,
            brand,
            state,
        } => {
            let b = brand.as_deref().unwrap_or("");
            let st = state
                .as_ref()
                .map(|s| format!("@{s}"))
                .unwrap_or_default();
            if b.is_empty() {
                format!("{name}{st}")
            } else {
                format!("{name}<{b}>{st}")
            }
        }
        PrimaryType::Variant { name } => name.clone(),
        PrimaryType::Slice(inner) => format!("Slice<{}>", format_outline_type(inner)),
        PrimaryType::ColumnarSlab {
            name,
            schema,
            capacity,
        } => format!("ColumnarSlab<{name}: {schema}[{capacity}]>"),
        PrimaryType::GenPool {
            schema,
            brand,
            width,
            capacity,
        } => format!("GenPool<{schema} {brand}, {}B, {capacity}>", width.byte_size()),
        PrimaryType::GenLink {
            schema,
            brand,
            width,
        } => format!("GenLink<{schema} {brand}, {}B>", width.byte_size()),
        PrimaryType::SealedPool {
            schema,
            brand,
            pow2_capacity,
        } => format!("SealedPool<{schema} {brand}, {pow2_capacity}>"),
        PrimaryType::SealedCoord {
            schema,
            brand,
            mask,
        } => format!("Coord32<{schema} {brand}, mask=0x{mask:x}>"),
        PrimaryType::ScratchArena { max_bytes } => format!("ScratchArena<{max_bytes}>"),
        PrimaryType::Borrowed { mode, inner } => {
            format!("&{} {}", mode.as_str(), format_outline_type(inner))
        }
    }
}

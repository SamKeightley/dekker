#![forbid(unsafe_code)]

//! Strict ISO C11/C23 static layout assertions (`_Static_assert`) and
//! endian-safe, zero-UB `TryDecode` / `Encode` codec emitters for validated
//! `wire struct` declarations (`P1.6` / `R023`).

use std::collections::BTreeSet;
use std::fmt::Write;

use dekker_dir::wire::{WireEndian, WireFieldKind, WireLayout};
use dekker_dir::DirModule;

/// Emits portable C11/C++11 wire-size constants and static assertions for public
/// `--emit=c-lib` headers (without requiring internal `DK_MAYBE_UNUSED` macros).
pub(crate) fn emit_wire_struct_header_decls(dir: &DirModule, out: &mut String) {
    if dir.wire_layouts.is_empty() {
        return;
    }
    out.push_str("#ifndef DK_STATIC_ASSERT\n");
    out.push_str("#ifdef __cplusplus\n");
    out.push_str("#define DK_STATIC_ASSERT(cond, msg) static_assert((cond), msg)\n");
    out.push_str("#else\n");
    out.push_str("#define DK_STATIC_ASSERT(cond, msg) _Static_assert((cond), msg)\n");
    out.push_str("#endif\n");
    out.push_str("#endif\n");
    for (name, layout) in &dir.wire_layouts {
        let _ = writeln!(out, "#define DK_WIRE_SIZE_{name} ({}u)", layout.total_bytes);
        if !layout.is_packed && !has_enum_field_recursive(layout, dir) {
            let _ = writeln!(
                out,
                "DK_STATIC_ASSERT(sizeof({name}) == {}u, \"wire struct {name} must have zero padding\");",
                layout.total_bytes
            );
        }
    }
    out.push('\n');
}

/// Emits `_Static_assert` layout checks and `dk_wire_try_decode_<S>` /
/// `dk_wire_encode_<S>` helpers for every `wire struct` in `dir.wire_layouts`.
pub(crate) fn emit_wire_struct_codecs(dir: &DirModule, out: &mut String) {
    if dir.wire_layouts.is_empty() {
        return;
    }

    out.push_str("/* Wire struct static layout assertions & endian-safe codecs */\n");
    out.push_str(
        "_Static_assert(sizeof(uint8_t) == 1u && sizeof(uint16_t) == 2u && sizeof(uint32_t) == 4u && sizeof(uint64_t) == 8u, \"wire fixed-width integer sizes\");\n",
    );
    out.push_str(
        "_Static_assert(sizeof(float) == 4u && sizeof(double) == 8u, \"wire IEEE-754 float sizes\");\n\n",
    );

    // 1. Wire size constants, static assertions, and forward declarations
    for (name, layout) in &dir.wire_layouts {
        let _ = writeln!(out, "#define DK_WIRE_SIZE_{name} ({}u)", layout.total_bytes);
        let _ = writeln!(
            out,
            "_Static_assert((uint32_t)DK_WIRE_SIZE_{name} == {}u, \"wire struct {name} byte size mismatch\");",
            layout.total_bytes
        );
        for f in &layout.fields {
            if matches!(
                f.kind,
                WireFieldKind::Bool | WireFieldKind::Int { .. } | WireFieldKind::Float { .. }
            ) {
                let _ = writeln!(
                    out,
                    "_Static_assert(sizeof((({name} *)0)->{}) == {}u, \"wire struct {name}.{} size mismatch\");",
                    f.name, f.size, f.name
                );
            }
        }
        if !layout.is_packed && !has_enum_field_recursive(layout, dir) {
            let _ = writeln!(
                out,
                "_Static_assert(sizeof({name}) == {}u, \"wire struct {name} must have zero padding\");",
                layout.total_bytes
            );
            for f in &layout.fields {
                let _ = writeln!(
                    out,
                    "_Static_assert(offsetof({name}, {}) == {}u, \"wire struct {name}.{} offset mismatch\");",
                    f.name, f.offset, f.name
                );
            }
        }
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline bool dk_wire_try_decode_{name}(const DkScratchArena *buf, uint32_t offset, {name} *out);"
        );
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_wire_encode_into_{name}(uint8_t *p, {name} val);"
        );
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline bool dk_wire_encode_{name}(DkScratchArena *buf, {name} val);"
        );
    }
    out.push('\n');

    // 2. Codec definitions
    for (name, layout) in &dir.wire_layouts {
        emit_try_decode_fn(name, layout, out);
        emit_encode_fns(name, layout, out);
    }
}

fn has_enum_field_recursive(layout: &WireLayout, dir: &DirModule) -> bool {
    for f in &layout.fields {
        match &f.kind {
            WireFieldKind::Enum { .. } => return true,
            WireFieldKind::NestedWire { name } => {
                if let Some(sub) = dir.wire_layouts.get(name) {
                    if has_enum_field_recursive(sub, dir) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn emit_read_uint_expr(bits: u8, endian: WireEndian, off: u32) -> String {
    let nbytes = u32::from(bits / 8);
    let cty = format!("uint{bits}_t");
    if nbytes == 1 {
        return format!("p[{off}u]");
    }
    let mut parts = Vec::with_capacity(nbytes as usize);
    for i in 0..nbytes {
        let byte_idx = off + i;
        let shift = match endian {
            WireEndian::Big => (nbytes - 1 - i) * 8,
            WireEndian::Little => i * 8,
        };
        if shift == 0 {
            parts.push(format!("(({cty})p[{byte_idx}u])"));
        } else {
            parts.push(format!("((({cty})p[{byte_idx}u]) << {shift}u)"));
        }
    }
    format!("({cty})({})", parts.join(" | "))
}

fn emit_write_uint_stmts(bits: u8, endian: WireEndian, off: u32, var: &str, out: &mut String) {
    let nbytes = u32::from(bits / 8);
    for i in 0..nbytes {
        let byte_idx = off + i;
        let shift = match endian {
            WireEndian::Big => (nbytes - 1 - i) * 8,
            WireEndian::Little => i * 8,
        };
        if shift == 0 {
            let _ = writeln!(out, "        p[{byte_idx}u] = (uint8_t)({var} & 0xFFu);");
        } else {
            let _ = writeln!(
                out,
                "        p[{byte_idx}u] = (uint8_t)(({var} >> {shift}u) & 0xFFu);"
            );
        }
    }
}

fn emit_try_decode_fn(name: &str, layout: &WireLayout, out: &mut String) {
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline bool dk_wire_try_decode_{name}(const DkScratchArena *buf, uint32_t offset, {name} *out) {{"
    );
    let _ = writeln!(
        out,
        "    if (!buf || !buf->data || !out || offset > buf->used || (buf->used - offset) < (uint32_t)DK_WIRE_SIZE_{name}) {{"
    );
    out.push_str("        return false;\n");
    out.push_str("    }\n");
    out.push_str("    const uint8_t *p = buf->data + (size_t)offset;\n");
    out.push_str("    (void)p;\n");
    let _ = writeln!(out, "    {name} tmp = {{0}};");

    for f in &layout.fields {
        match &f.kind {
            WireFieldKind::Bool => {
                out.push_str("    {\n");
                let _ = writeln!(out, "        uint8_t b = p[{}u];", f.offset);
                out.push_str("        if (b > 1u) { return false; }\n");
                let _ = writeln!(out, "        tmp.{} = (b != 0u);", f.name);
                out.push_str("    }\n");
            }
            WireFieldKind::Int { signed, bits } => {
                let expr = emit_read_uint_expr(*bits, layout.endian, f.offset);
                if *signed {
                    out.push_str("    {\n");
                    let _ = writeln!(out, "        uint{bits}_t bits = {expr};");
                    let _ = writeln!(
                        out,
                        "        memcpy(&tmp.{}, &bits, sizeof(tmp.{}));",
                        f.name, f.name
                    );
                    out.push_str("    }\n");
                } else {
                    let _ = writeln!(out, "    tmp.{} = {expr};", f.name);
                }
            }
            WireFieldKind::Float { bits } => {
                let expr = emit_read_uint_expr(*bits, layout.endian, f.offset);
                out.push_str("    {\n");
                let _ = writeln!(out, "        uint{bits}_t bits = {expr};");
                let _ = writeln!(
                    out,
                    "        memcpy(&tmp.{}, &bits, sizeof(tmp.{}));",
                    f.name, f.name
                );
                out.push_str("    }\n");
            }
            WireFieldKind::Enum {
                name: enum_name,
                backing_bits,
                signed,
                valid_values,
            } => {
                let expr = emit_read_uint_expr(*backing_bits, layout.endian, f.offset);
                let unique: BTreeSet<i64> = valid_values.iter().copied().collect();
                out.push_str("    {\n");
                let _ = writeln!(out, "        uint{backing_bits}_t bits = {expr};");
                if *signed {
                    let _ = writeln!(out, "        int{backing_bits}_t raw = 0;");
                    out.push_str("        memcpy(&raw, &bits, sizeof(raw));\n");
                    out.push_str("        switch ((int64_t)raw) {\n");
                    for v in unique {
                        if v == i64::MIN {
                            out.push_str("            case (-9223372036854775807LL - 1LL):\n");
                        } else {
                            let _ = writeln!(out, "            case {v}LL:");
                        }
                    }
                    let _ = writeln!(out, "                tmp.{} = ({enum_name})raw;", f.name);
                    out.push_str("                break;\n");
                    out.push_str("            default:\n");
                    out.push_str("                return false;\n");
                    out.push_str("        }\n");
                } else {
                    out.push_str("        switch ((uint64_t)bits) {\n");
                    for v in unique {
                        let _ = writeln!(out, "            case {}ULL:", v as u64);
                    }
                    let _ = writeln!(out, "                tmp.{} = ({enum_name})bits;", f.name);
                    out.push_str("                break;\n");
                    out.push_str("            default:\n");
                    out.push_str("                return false;\n");
                    out.push_str("        }\n");
                }
                out.push_str("    }\n");
            }
            WireFieldKind::NestedWire { name: sub } => {
                let _ = writeln!(
                    out,
                    "    if (!dk_wire_try_decode_{sub}(buf, offset + {}u, &tmp.{})) {{ return false; }}",
                    f.offset, f.name
                );
            }
        }
    }

    out.push_str("    *out = tmp;\n");
    out.push_str("    return true;\n");
    out.push_str("}\n\n");
}

fn emit_encode_fns(name: &str, layout: &WireLayout, out: &mut String) {
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void dk_wire_encode_into_{name}(uint8_t *p, {name} val) {{"
    );
    out.push_str("    (void)p;\n");
    out.push_str("    (void)val;\n");

    for f in &layout.fields {
        match &f.kind {
            WireFieldKind::Bool => {
                let _ = writeln!(out, "    p[{}u] = val.{} ? 1u : 0u;", f.offset, f.name);
            }
            WireFieldKind::Int { signed, bits } => {
                out.push_str("    {\n");
                if *signed {
                    let _ = writeln!(out, "        uint{bits}_t bits = 0u;");
                    let _ = writeln!(out, "        memcpy(&bits, &val.{}, sizeof(bits));", f.name);
                } else {
                    let _ = writeln!(
                        out,
                        "        uint{bits}_t bits = (uint{bits}_t)val.{};",
                        f.name
                    );
                }
                emit_write_uint_stmts(*bits, layout.endian, f.offset, "bits", out);
                out.push_str("    }\n");
            }
            WireFieldKind::Float { bits } => {
                out.push_str("    {\n");
                let _ = writeln!(out, "        uint{bits}_t bits = 0u;");
                let _ = writeln!(out, "        memcpy(&bits, &val.{}, sizeof(bits));", f.name);
                emit_write_uint_stmts(*bits, layout.endian, f.offset, "bits", out);
                out.push_str("    }\n");
            }
            WireFieldKind::Enum {
                backing_bits,
                signed,
                ..
            } => {
                out.push_str("    {\n");
                if *signed {
                    let _ = writeln!(
                        out,
                        "        int{backing_bits}_t ev = (int{backing_bits}_t)val.{};",
                        f.name
                    );
                    let _ = writeln!(out, "        uint{backing_bits}_t bits = 0u;");
                    out.push_str("        memcpy(&bits, &ev, sizeof(bits));\n");
                } else {
                    let _ = writeln!(
                        out,
                        "        uint{backing_bits}_t bits = (uint{backing_bits}_t)val.{};",
                        f.name
                    );
                }
                emit_write_uint_stmts(*backing_bits, layout.endian, f.offset, "bits", out);
                out.push_str("    }\n");
            }
            WireFieldKind::NestedWire { name: sub } => {
                let _ = writeln!(
                    out,
                    "    dk_wire_encode_into_{sub}(p + {}u, val.{});",
                    f.offset, f.name
                );
            }
        }
    }
    out.push_str("}\n\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline bool dk_wire_encode_{name}(DkScratchArena *buf, {name} val) {{"
    );
    let _ = writeln!(
        out,
        "    if (!buf || !buf->data || buf->used > buf->capacity || (buf->capacity - buf->used) < (uint32_t)DK_WIRE_SIZE_{name}) {{"
    );
    out.push_str("        return false;\n");
    out.push_str("    }\n");
    let _ = writeln!(
        out,
        "    dk_wire_encode_into_{name}(buf->data + (size_t)buf->used, val);"
    );
    let _ = writeln!(out, "    buf->used += (uint32_t)DK_WIRE_SIZE_{name};");
    out.push_str("    return true;\n");
    out.push_str("}\n\n");
}

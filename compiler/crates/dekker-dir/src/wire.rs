#![forbid(unsafe_code)]

//! Fail-closed `wire struct` layout validation (`[Endian(Big | Little)]`,
//! `[Packed]`, zero implicit padding, fixed-width pointer-free fields) for
//! `P1.6` / `R023` (`DK-E314`).

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{Attr, EnumDecl, Module, StructDecl};
use dekker_front::diag::{DiagnosticBag, Span};

use crate::refinement::{resolve_type_aliases, unwrap_alias_type_ref, ResolvedTypeAlias};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireEndian {
    Big,
    Little,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireFieldKind {
    Bool,
    Int {
        signed: bool,
        bits: u8,
    },
    Float {
        bits: u8,
    },
    Enum {
        name: String,
        backing_bits: u8,
        signed: bool,
        valid_values: Vec<i64>,
    },
    NestedWire {
        name: String,
    },
}

#[derive(Debug, Clone)]
pub struct WireFieldLayout {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    pub align: u32,
    pub kind: WireFieldKind,
}

#[derive(Debug, Clone)]
pub struct WireLayout {
    pub endian: WireEndian,
    pub is_packed: bool,
    pub total_bytes: u32,
    pub natural_align: u32,
    pub fields: Vec<WireFieldLayout>,
}

/// Validates every concrete `wire struct` declaration in `module`, returning a
/// deterministic `BTreeMap` of verified `WireLayout`s for typechecking and C23
/// codec/static-assertion emission.
pub fn validate_wire_structs(
    module: &Module,
    diags: &mut DiagnosticBag,
) -> BTreeMap<String, WireLayout> {
    let mut struct_map: BTreeMap<&str, &StructDecl> = BTreeMap::new();
    for st in &module.structs {
        struct_map.entry(st.name.as_str()).or_insert(st);
    }
    let mut enum_map: BTreeMap<&str, &EnumDecl> = BTreeMap::new();
    for en in &module.enums {
        enum_map.entry(en.name.as_str()).or_insert(en);
    }

    let mut alias_diags = DiagnosticBag::new();
    let type_aliases = resolve_type_aliases(module, &mut alias_diags);

    let mut validated: BTreeMap<String, WireLayout> = BTreeMap::new();
    let mut failed: BTreeSet<String> = BTreeSet::new();
    let mut visiting: BTreeSet<String> = BTreeSet::new();

    for st in &module.structs {
        if !st.is_wire || !st.generic_params.is_empty() {
            continue;
        }
        let _ = validate_one(
            st,
            &struct_map,
            &enum_map,
            &type_aliases,
            &mut validated,
            &mut failed,
            &mut visiting,
            diags,
        );
    }
    validated
}

#[allow(clippy::too_many_arguments)]
fn validate_one(
    st: &StructDecl,
    struct_map: &BTreeMap<&str, &StructDecl>,
    enum_map: &BTreeMap<&str, &EnumDecl>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    validated: &mut BTreeMap<String, WireLayout>,
    failed: &mut BTreeSet<String>,
    visiting: &mut BTreeSet<String>,
    diags: &mut DiagnosticBag,
) -> Option<WireLayout> {
    if let Some(existing) = validated.get(&st.name) {
        return Some(existing.clone());
    }
    if failed.contains(&st.name) {
        return None;
    }
    if !visiting.insert(st.name.clone()) {
        diags.error(
            "DK-E314",
            "wire",
            format!("cyclic `wire struct` layout involving `{}`", st.name),
            st.span,
        );
        failed.insert(st.name.clone());
        return None;
    }

    let mut ok = true;

    let endian = match parse_endian_attr(&st.attrs, &st.name, st.span, diags) {
        Some(e) => e,
        None => {
            ok = false;
            WireEndian::Big
        }
    };
    let is_packed = parse_packed_attr(&st.attrs, &st.name, diags);

    if st.fields.is_empty() {
        diags.error(
            "DK-E314",
            "wire",
            format!("`wire struct {}` must declare at least one field", st.name),
            st.span,
        );
        ok = false;
    }

    let mut fields = Vec::with_capacity(st.fields.len());
    let mut offset: u32 = 0;
    let mut max_align: u32 = 1;

    for field in &st.fields {
        let preds =
            crate::refinement::effective_payload_refinement_predicates(&field.ty, type_aliases);
        if !preds.is_empty() {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {}` field `{}` cannot carry refinement predicate `where {}`; decode raw fixed-width scalars and validate untrusted bytes explicitly",
                    st.name, field.name, preds[0]
                ),
                field.span,
            );
            ok = false;
            continue;
        }
        let unwrapped_ty = unwrap_alias_type_ref(&field.ty, type_aliases);
        let Some((size, align, kind, nested_is_packed)) = resolve_wire_field(
            &st.name,
            &field.name,
            &unwrapped_ty,
            struct_map,
            enum_map,
            type_aliases,
            validated,
            failed,
            visiting,
            diags,
        ) else {
            ok = false;
            continue;
        };

        if !is_packed {
            if nested_is_packed {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!(
                        "`wire struct {}` embeds `[Packed]` wire struct field `{}` without `[Packed]` on the enclosing struct",
                        st.name, field.name
                    ),
                    field.span,
                );
                ok = false;
            }
            if align > 1 && !offset.is_multiple_of(align) {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!(
                        "`wire struct {}` field `{}` at byte offset {} requires {}-byte natural alignment (implicit padding forbidden); reorder fields or add `[Packed]`",
                        st.name, field.name, offset, align
                    ),
                    field.span,
                );
                ok = false;
            }
        }

        max_align = max_align.max(align);
        let Some(next_offset) = offset.checked_add(size) else {
            diags.error(
                "DK-E314",
                "wire",
                format!("`wire struct {}` byte size overflows u32", st.name),
                field.span,
            );
            ok = false;
            break;
        };

        fields.push(WireFieldLayout {
            name: field.name.clone(),
            offset,
            size,
            align,
            kind,
        });
        offset = next_offset;
    }

    if ok && !is_packed && max_align > 1 && !offset.is_multiple_of(max_align) {
        diags.error(
            "DK-E314",
            "wire",
            format!(
                "`wire struct {}` has trailing padding ({} bytes is not a multiple of {}-byte alignment); add an explicit padding field or `[Packed]`",
                st.name, offset, max_align
            ),
            st.span,
        );
        ok = false;
    }

    visiting.remove(&st.name);

    if ok {
        let layout = WireLayout {
            endian,
            is_packed,
            total_bytes: offset,
            natural_align: max_align,
            fields,
        };
        validated.insert(st.name.clone(), layout.clone());
        Some(layout)
    } else {
        failed.insert(st.name.clone());
        None
    }
}

fn parse_endian_attr(
    attrs: &[Attr],
    struct_name: &str,
    struct_span: Span,
    diags: &mut DiagnosticBag,
) -> Option<WireEndian> {
    let mut found: Option<WireEndian> = None;
    for attr in attrs {
        if attr.name != "Endian" {
            continue;
        }
        if attr.args.len() != 1 || attr.args[0].key.is_some() {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {struct_name}` `[Endian(...)]` expects exactly one argument: `Big` or `Little`"
                ),
                attr.span,
            );
            return None;
        }
        let parsed = match attr.args[0].value.trim() {
            "Big" => WireEndian::Big,
            "Little" => WireEndian::Little,
            other => {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!(
                        "`wire struct {struct_name}` has invalid `[Endian({other})]` (expected `Big` or `Little`)"
                    ),
                    attr.span,
                );
                return None;
            }
        };
        if let Some(prev) = found {
            if prev != parsed {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!(
                        "`wire struct {struct_name}` declares conflicting `[Endian]` attributes"
                    ),
                    attr.span,
                );
                return None;
            }
        }
        found = Some(parsed);
    }
    if found.is_none() {
        diags.error(
            "DK-E314",
            "wire",
            format!(
                "`wire struct {struct_name}` must declare `[Endian(Big)]` or `[Endian(Little)]`"
            ),
            struct_span,
        );
    }
    found
}

fn parse_packed_attr(attrs: &[Attr], struct_name: &str, diags: &mut DiagnosticBag) -> bool {
    let mut packed = false;
    for attr in attrs {
        if attr.name == "Packed" {
            if !attr.args.is_empty() {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!("`wire struct {struct_name}` `[Packed]` attribute takes no arguments"),
                    attr.span,
                );
            }
            packed = true;
        }
    }
    packed
}

#[allow(clippy::too_many_arguments)]
fn resolve_wire_field(
    struct_name: &str,
    field_name: &str,
    ty: &dekker_front::ast::TypeRef,
    struct_map: &BTreeMap<&str, &StructDecl>,
    enum_map: &BTreeMap<&str, &EnumDecl>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    validated: &mut BTreeMap<String, WireLayout>,
    failed: &mut BTreeSet<String>,
    visiting: &mut BTreeSet<String>,
    diags: &mut DiagnosticBag,
) -> Option<(u32, u32, WireFieldKind, bool)> {
    if ty.optional || ty.error_ty.is_some() || ty.name == "fn" {
        diags.error(
            "DK-E314",
            "wire",
            format!(
                "`wire struct {struct_name}` field `{field_name}` has non-wire type `{}`; `wire struct` fields must be fixed-width, pointer-free scalars, backed enums, or nested `wire struct`s",
                ty.format_dekker()
            ),
            ty.span,
        );
        return None;
    }

    match ty.name.as_str() {
        "bool" => return Some((1, 1, WireFieldKind::Bool, false)),
        "u8" | "byte" => {
            return Some((
                1,
                1,
                WireFieldKind::Int {
                    signed: false,
                    bits: 8,
                },
                false,
            ));
        }
        "i8" => {
            return Some((
                1,
                1,
                WireFieldKind::Int {
                    signed: true,
                    bits: 8,
                },
                false,
            ));
        }
        "u16" => {
            return Some((
                2,
                2,
                WireFieldKind::Int {
                    signed: false,
                    bits: 16,
                },
                false,
            ));
        }
        "i16" => {
            return Some((
                2,
                2,
                WireFieldKind::Int {
                    signed: true,
                    bits: 16,
                },
                false,
            ));
        }
        "u32" => {
            return Some((
                4,
                4,
                WireFieldKind::Int {
                    signed: false,
                    bits: 32,
                },
                false,
            ));
        }
        "i32" => {
            return Some((
                4,
                4,
                WireFieldKind::Int {
                    signed: true,
                    bits: 32,
                },
                false,
            ));
        }
        "u64" => {
            return Some((
                8,
                8,
                WireFieldKind::Int {
                    signed: false,
                    bits: 64,
                },
                false,
            ));
        }
        "i64" => {
            return Some((
                8,
                8,
                WireFieldKind::Int {
                    signed: true,
                    bits: 64,
                },
                false,
            ));
        }
        "f32" => return Some((4, 4, WireFieldKind::Float { bits: 32 }, false)),
        "f64" => return Some((8, 8, WireFieldKind::Float { bits: 64 }, false)),
        _ => {}
    }

    if let Some(&en) = enum_map.get(ty.name.as_str()) {
        let Some(backing) = en.backing_ty.as_deref() else {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {struct_name}` field `{field_name}` uses `enum {}` without an explicit backing integer type (e.g. `enum {} : u8`)",
                    en.name, en.name
                ),
                ty.span,
            );
            return None;
        };
        let Some((signed, bits)) = parse_int_backing(backing) else {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {struct_name}` field `{field_name}` uses `enum {}` with unsupported wire backing type `{backing}`",
                    en.name
                ),
                ty.span,
            );
            return None;
        };
        if en.variants.is_empty() {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {struct_name}` field `{field_name}` uses empty `enum {}`",
                    en.name
                ),
                ty.span,
            );
            return None;
        }
        let mut valid_values = Vec::with_capacity(en.variants.len());
        let (min_val, max_val) = wire_enum_backing_range(signed, bits);
        let mut next_val: i128 = 0;
        for v in &en.variants {
            let val_wide = match v.value {
                Some(explicit) => i128::from(explicit),
                None => next_val,
            };
            if val_wide < i128::from(min_val) || val_wide > i128::from(max_val) {
                diags.error(
                    "DK-E314",
                    "wire",
                    format!(
                        "`wire struct {struct_name}` field `{field_name}` uses `enum {}` variant `{}` with discriminant {val_wide} outside valid `{backing}` C11 enum range ({min_val}..={max_val})",
                        en.name, v.name
                    ),
                    v.span,
                );
                return None;
            }
            valid_values.push(val_wide as i64);
            next_val = val_wide + 1;
        }
        let size = u32::from(bits / 8);
        return Some((
            size,
            size,
            WireFieldKind::Enum {
                name: en.name.clone(),
                backing_bits: bits,
                signed,
                valid_values,
            },
            false,
        ));
    }

    if let Some(&nested) = struct_map.get(ty.name.as_str()) {
        if !nested.is_wire {
            diags.error(
                "DK-E314",
                "wire",
                format!(
                    "`wire struct {struct_name}` field `{field_name}` embeds non-wire `struct {}`; nested structs must also be declared `wire struct`",
                    nested.name
                ),
                ty.span,
            );
            return None;
        }
        let layout = validate_one(
            nested,
            struct_map,
            enum_map,
            type_aliases,
            validated,
            failed,
            visiting,
            diags,
        )?;
        return Some((
            layout.total_bytes,
            layout.natural_align,
            WireFieldKind::NestedWire {
                name: nested.name.clone(),
            },
            layout.is_packed,
        ));
    }

    diags.error(
        "DK-E314",
        "wire",
        format!(
            "`wire struct {struct_name}` field `{field_name}` has forbidden non-wire type `{}` (pointers, handles, regions, and variable-width types are forbidden in `wire struct`)",
            ty.format_dekker()
        ),
        ty.span,
    );
    None
}

fn wire_enum_backing_range(signed: bool, bits: u8) -> (i64, i64) {
    // ISO C11 §6.7.2.2 restricts `enum` enumerators to `int` (`i32::MIN..=i32::MAX`),
    // intersected with the Dekker backing integer type's exact range.
    match (signed, bits) {
        (false, 8) => (0, i64::from(u8::MAX)),
        (true, 8) => (i64::from(i8::MIN), i64::from(i8::MAX)),
        (false, 16) => (0, i64::from(u16::MAX)),
        (true, 16) => (i64::from(i16::MIN), i64::from(i16::MAX)),
        (false, 32) | (false, 64) => (0, i64::from(i32::MAX)),
        (true, 32) | (true, 64) => (i64::from(i32::MIN), i64::from(i32::MAX)),
        _ => (0, 0),
    }
}

fn parse_int_backing(backing: &str) -> Option<(bool, u8)> {
    match backing {
        "u8" | "byte" => Some((false, 8)),
        "i8" => Some((true, 8)),
        "u16" => Some((false, 16)),
        "i16" => Some((true, 16)),
        "u32" => Some((false, 32)),
        "i32" => Some((true, 32)),
        "u64" => Some((false, 64)),
        "i64" => Some((true, 64)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::parser::parse_module;

    fn check_src(src: &str) -> (crate::DirModule, DiagnosticBag) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        (dir, diags)
    }

    #[test]
    fn validates_packed_and_naturally_aligned_wire_structs() {
        let src = r#"
namespace Wire.Ok;

enum Kind : u8 {
    Ping = 1,
    Data = 2,
}

[Endian(Big), Packed]
wire struct PackedHdr {
    u8 Version;
    Kind MsgKind;
    u32 Seq;
    u16 Len;
}

[Endian(Little)]
wire struct AlignedPoint {
    u32 X;
    u32 Y;
    f64 Weight;
}

[Endian(Big), Packed]
wire struct NestedFrame {
    PackedHdr Hdr;
    bool Urgent;
    i16 Delta;
}

i32 Main() {
    using var buf = Arena.Scratch(1024);
    var p = AlignedPoint { X = 1, Y = 2, Weight = 3.5 };
    Assert(AlignedPoint.Encode(buf, p));
    if (AlignedPoint.TryDecode(buf, 0, out var decoded)) {
        Assert(decoded.X == 1 && decoded.Y == 2);
    }
    var sz = PackedHdr.WireSize + NestedFrame.WireSize;
    Assert(sz == 19);
    return 0;
}
"#;
        let (dir, diags) = check_src(src);
        assert!(!diags.has_errors(), "{}", diags.to_human("wire_ok.dk"));
        assert_eq!(dir.wire_layouts["PackedHdr"].total_bytes, 8);
        assert_eq!(dir.wire_layouts["PackedHdr"].endian, WireEndian::Big);
        assert!(dir.wire_layouts["PackedHdr"].is_packed);
        assert_eq!(dir.wire_layouts["AlignedPoint"].total_bytes, 16);
        assert_eq!(dir.wire_layouts["AlignedPoint"].endian, WireEndian::Little);
        assert!(!dir.wire_layouts["AlignedPoint"].is_packed);
        assert_eq!(dir.wire_layouts["NestedFrame"].total_bytes, 11);
    }

    #[test]
    fn rejects_invalid_wire_struct_attributes_padding_and_pointer_fields() {
        let cases = [
            (
                "missing_endian",
                "namespace Bad;\nwire struct S { u32 A; }\n",
                "DK-E314",
            ),
            (
                "bad_endian",
                "namespace Bad;\n[Endian(Native)]\nwire struct S { u32 A; }\n",
                "DK-E314",
            ),
            (
                "implicit_field_padding",
                "namespace Bad;\n[Endian(Big)]\nwire struct S { u8 Tag; u32 Val; }\n",
                "DK-E314",
            ),
            (
                "trailing_padding",
                "namespace Bad;\n[Endian(Little)]\nwire struct S { u32 Val; u8 Tag; }\n",
                "DK-E314",
            ),
            (
                "pointer_str_field",
                "namespace Bad;\n[Endian(Big), Packed]\nwire struct S { str Name; }\n",
                "DK-E314",
            ),
            (
                "optional_field",
                "namespace Bad;\n[Endian(Big), Packed]\nwire struct S { u32? Opt; }\n",
                "DK-E314",
            ),
            (
                "unbacked_enum_field",
                "namespace Bad;\nenum E { A = 1 }\n[Endian(Big), Packed]\nwire struct S { E Kind; }\n",
                "DK-E314",
            ),
            (
                "non_wire_nested_struct",
                "namespace Bad;\nstruct Plain { u32 X; }\n[Endian(Big), Packed]\nwire struct S { Plain P; }\n",
                "DK-E314",
            ),
            (
                "packed_inside_unpacked",
                "namespace Bad;\n[Endian(Big), Packed]\nwire struct Inner { u8 A; u32 B; }\n[Endian(Big)]\nwire struct Outer { Inner I; }\n",
                "DK-E314",
            ),
            (
                "cyclic_wire_struct",
                "namespace Bad;\n[Endian(Big), Packed]\nwire struct A { B Next; }\n[Endian(Big), Packed]\nwire struct B { A Prev; }\n",
                "DK-E314",
            ),
            (
                "codec_on_plain_struct",
                "namespace Bad;\nstruct Plain { u32 X; }\nvoid F() { using var b = Arena.Scratch(64); Plain.Encode(b, Plain { X = 1 }); }\n",
                "DK-E314",
            ),
            (
                "encode_on_in_arena",
                "namespace Bad;\n[Endian(Big)]\nwire struct S { u32 X; }\nbool F(in Arena b, S v) { return S.Encode(b, v); }\n",
                "DK-E306",
            ),
            (
                "encode_on_grouped_in_arena",
                "namespace Bad;\n[Endian(Big)]\nwire struct S { u32 X; }\nbool F(in Arena b, S v) { return S.Encode((b), v); }\n",
                "DK-E306",
            ),
            (
                "enum_discriminant_out_of_u8_range",
                "namespace Bad;\nenum E : u8 { Neg = -1 }\n[Endian(Big), Packed]\nwire struct S { E K; }\n",
                "DK-E314",
            ),
            (
                "enum_implicit_discriminant_overflow_u8",
                "namespace Bad;\nenum E : u8 { A = 255, B }\n[Endian(Big), Packed]\nwire struct S { E K; }\n",
                "DK-E314",
            ),
            (
                "enum_discriminant_exceeds_c_int",
                "namespace Bad;\nenum E : u64 { Big = 5000000000 }\n[Endian(Big), Packed]\nwire struct S { E K; }\n",
                "DK-E314",
            ),
            (
                "try_decode_out_var_does_not_leak_to_else",
                "namespace Bad;\n[Endian(Big)]\nwire struct S { u32 X; }\nvoid F() { using var b = Arena.Scratch(64); if (S.TryDecode(b, out var h)) { Print(h.X); } else { Print(h.X); } }\n",
                "DK-E302",
            ),
            (
                "try_decode_out_var_does_not_leak_after_while",
                "namespace Bad;\n[Endian(Big)]\nwire struct S { u32 X; }\nvoid F() { using var b = Arena.Scratch(64); u32 off = 0; while (S.TryDecode(b, off, out var h)) { break; } Print(h.X); }\n",
                "DK-E302",
            ),
        ];

        for (label, src, expected_code) in cases {
            let (_, diags) = check_src(src);
            assert!(
                diags.items().iter().any(|d| d.code == expected_code),
                "case `{label}` expected `{expected_code}`, got:\n{}",
                diags.to_human(label)
            );
        }
    }
}

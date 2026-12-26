#!/usr/bin/env python3
"""Zero-dependency Dekker binary wire-schema verifier & code generator (`dekker packet`, P8.2c / #71).

Reads a declarative JSON packet schema, statically verifies:
  - exact byte offsets and zero hidden padding
  - legal endianness (`big` / `little`) and scalar field widths (`u8`, `u16`, `u32`, `u64`)
  - optional total byte-size assertion (`expected_bytes`)
and emits:
  - a human/JSON layout diagram (`--json`)
  - a policy-clean Edition 2027 `.dk` module with `wire struct`, `enum PacketErr : u8`,
    `Encode<Name>(Arena, <Name>)`, bounds-checked `TryDecode<Name>(in Arena, u32) -> <Name> ! PacketErr`,
    and exact-length `TryDecodeExact<Name>(in Arena) -> <Name> ! PacketErr`.
"""

import argparse
import json
from pathlib import Path
import re
import sys


FIELD_WIDTHS = {
    "u8": 1,
    "u16": 2,
    "u32": 4,
    "u64": 8,
}
IDENT_RE = re.compile(r"^[A-Z][A-Za-z0-9_]*$")
NS_RE = re.compile(r"^[A-Z][A-Za-z0-9_]*(?:\.[A-Z][A-Za-z0-9_]*)*$")


def analyze_schema(spec: dict) -> dict:
    name = str(spec.get("name", ""))
    namespace = str(spec.get("namespace", "Wire.Packets"))
    endian = str(spec.get("endian", "big"))
    if not IDENT_RE.match(name):
        raise ValueError(f"Invalid packet struct name `{name}` (must be PascalCase)")
    if not NS_RE.match(namespace):
        raise ValueError(f"Invalid namespace `{namespace}`")
    if endian not in ("big", "little"):
        raise ValueError(f"Unsupported endianness `{endian}` (expected `big` or `little`)")

    raw_fields = spec.get("fields", [])
    if not isinstance(raw_fields, list) or not raw_fields:
        raise ValueError("Packet schema must declare at least one field")

    seen = set()
    offset = 0
    fields = []
    for f in raw_fields:
        fname = str(f.get("name", ""))
        ftype = str(f.get("type", ""))
        if not IDENT_RE.match(fname):
            raise ValueError(f"Invalid field name `{fname}` (must be PascalCase)")
        if fname in seen:
            raise ValueError(f"Duplicate field `{fname}`")
        if ftype not in FIELD_WIDTHS:
            raise ValueError(f"Unsupported wire scalar type `{ftype}` (expected u8/u16/u32/u64)")
        seen.add(fname)
        size = FIELD_WIDTHS[ftype]
        f_endian = str(f.get("endian", endian))
        if f_endian not in ("big", "little"):
            raise ValueError(f"Unsupported field endianness `{f_endian}` on `{fname}`")
        const_val = f.get("const", None)
        if const_val is not None:
            max_v = (1 << (size * 8)) - 1
            if isinstance(const_val, bool) or not isinstance(const_val, int) or const_val < 0 or const_val > max_v:
                raise ValueError(f"Invalid const value `{const_val}` for `{fname}: {ftype}`")
        fields.append({
            "name": fname,
            "type": ftype,
            "size": size,
            "offset": offset,
            "bit_offset": offset * 8,
            "bit_width": size * 8,
            "endian": f_endian,
            "const": const_val,
        })
        offset += size

    expected = spec.get("expected_bytes")
    if expected is not None:
        if isinstance(expected, bool) or offset != int(expected):
            raise ValueError(f"Layout size mismatch: computed {offset} bytes, expected {expected} bytes")

    return {
        "schema_version": "dekker.packet/1.0",
        "name": name,
        "namespace": namespace,
        "endian": endian,
        "total_bytes": offset,
        "total_bits": offset * 8,
        "hidden_padding_bytes": 0,
        "fields": fields,
    }


def render_layout_diagram(layout: dict) -> str:
    lines = [
        f"Packet `{layout['name']}` ({layout['namespace']}) — {layout['total_bytes']} bytes ({layout['total_bits']} bits), hidden_padding=0B",
        "",
        "| Offset | Bits | Size | Type | Field | Endian | Constraint |",
        "| ---: | :---: | ---: | :--- | :--- | :--- | :--- |",
    ]
    for f in layout["fields"]:
        bit_end = f["bit_offset"] + f["bit_width"] - 1
        constraint = f"== {f['const']}" if f["const"] is not None else "any"
        lines.append(
            f"| {f['offset']} | {f['bit_offset']}..{bit_end} | {f['size']}B | `{f['type']}` | `{f['name']}` | {f['endian']} | {constraint} |"
        )
    return "\n".join(lines) + "\n"


def _emit_write_field(lines, f):
    fname = f["name"]
    ftype = f["type"]
    endian = f["endian"]
    if ftype == "u8":
        lines.append(f"    buf.AppendByte(pkt.{fname});")
        return
    if ftype == "u16":
        lines.append(f"    u32 w{fname} = pkt.{fname}.ProvenTo<u32>();")
        shifts = (8, 0) if endian == "big" else (0, 8)
        for sh in shifts:
            expr = f"((w{fname} >> {sh}) & 255)" if sh > 0 else f"(w{fname} & 255)"
            lines.append(f"    buf.AppendByte({expr}.ClampTo<u8>());")
        return
    if ftype == "u32":
        shifts = (24, 16, 8, 0) if endian == "big" else (0, 8, 16, 24)
        for sh in shifts:
            expr = f"((pkt.{fname} >> {sh}) & 255)" if sh > 0 else f"(pkt.{fname} & 255)"
            lines.append(f"    buf.AppendByte({expr}.ClampTo<u8>());")
        return
    shifts = (56, 48, 40, 32, 24, 16, 8, 0) if endian == "big" else (0, 8, 16, 24, 32, 40, 48, 56)
    for sh in shifts:
        expr = f"((pkt.{fname} >> {sh}) & 255)" if sh > 0 else f"(pkt.{fname} & 255)"
        lines.append(f"    buf.AppendByte({expr}.ClampTo<u8>());")


def _emit_read_field(lines, f):
    fname = f["name"]
    var = fname[:1].lower() + fname[1:]
    ftype = f["type"]
    off = f["offset"]
    endian = f["endian"]
    if ftype == "u8":
        lines.append(f"    u8 {var} = buf.ByteAt(off +% {off});")
    elif ftype == "u16":
        b0 = f"buf.ByteAt(off +% {off}).ProvenTo<u32>()"
        b1 = f"buf.ByteAt(off +% {off + 1}).ProvenTo<u32>()"
        expr = f"(({b0} << 8) | {b1}).ClampTo<u16>()" if endian == "big" else f"({b0} | ({b1} << 8)).ClampTo<u16>()"
        lines.append(f"    u16 {var} = {expr};")
    elif ftype == "u32":
        bs = [f"buf.ByteAt(off +% {off + i}).ProvenTo<u32>()" for i in range(4)]
        shifts = (24, 16, 8, 0) if endian == "big" else (0, 8, 16, 24)
        terms = [f"({b} << {sh})" if sh > 0 else b for b, sh in zip(bs, shifts)]
        lines.append(f"    u32 {var} = {' | '.join(terms)};")
    else:
        bs = [f"buf.ByteAt(off +% {off + i}).ProvenTo<u64>()" for i in range(8)]
        shifts = (56, 48, 40, 32, 24, 16, 8, 0) if endian == "big" else (0, 8, 16, 24, 32, 40, 48, 56)
        terms = [f"({b} << {sh})" if sh > 0 else b for b, sh in zip(bs, shifts)]
        lines.append(f"    u64 {var} = {' | '.join(terms)};")
    if f["const"] is not None:
        lines.append(f"    if ({var} != {f['const']}) {{")
        lines.append("        return err PacketErr.InvalidConstant;")
        lines.append("    }")
    return var


def emit_dekker_module(layout: dict) -> str:
    name = layout["name"]
    ns = layout["namespace"]
    total = layout["total_bytes"]
    lines = [
        f"//! Auto-generated zero-padding binary wire codec for `{name}` (`dekker packet`).",
        "",
        "[ModulePolicy(",
        "    Environment = Std.Env.Sys,",
        "    ForbidCapabilities = [Capability.Net, Capability.Fs, Capability.Ffi],",
        "    Deterministic = true,",
        "    NoDynamicGrowth = true,",
        "    MaxStackBytes = 2048,",
        ")]",
        f"namespace {ns};",
        "",
        f"const u32 {name}WireBytes = {total};",
        "",
        "enum PacketErr : u8 {",
        "    Truncated = 1,",
        "    InvalidConstant = 2,",
        "    TrailingBytes = 3,",
        "}",
        "",
        "[Endian(Little), Packed]" if layout.get("endian") == "little" else "[Endian(Big), Packed]",
        f"wire struct {name} {{",
    ]
    for f in layout["fields"]:
        lines.append(f"    {f['type']} {f['name']};")
    lines.extend([
        "}",
        "",
        f"/// Encodes `{name}` into `buf` ({total} bytes, zero hidden padding).",
        f"void Encode{name}(Arena buf, {name} pkt) {{",
    ])
    for f in layout["fields"]:
        _emit_write_field(lines, f)
    lines.extend([
        "}",
        "",
        f"/// Bounds-checked fail-closed decoder for `{name}` at byte offset `off`.",
        f"{name} ! PacketErr TryDecode{name}(in Arena buf, u32 off) {{",
        f"    if (off > buf.UsedBytes || buf.UsedBytes -% off < {name}WireBytes) {{",
        "        return err PacketErr.Truncated;",
        "    }",
        "",
    ])
    vars_list = []
    for f in layout["fields"]:
        v = _emit_read_field(lines, f)
        vars_list.append((f["name"], v))
    lines.append(f"    return ok {name} {{")
    for fname, var in vars_list:
        lines.append(f"        {fname} = {var},")
    lines.extend([
        "    };",
        "}",
        "",
        f"/// Exact-length fail-closed decoder for `{name}` (rejects truncated or trailing bytes).",
        f"{name} ! PacketErr TryDecodeExact{name}(in Arena buf) {{",
        f"    if (buf.UsedBytes == {name}WireBytes) {{",
        f"        return TryDecode{name}(buf, 0);",
        "    }",
        f"    if (buf.UsedBytes < {name}WireBytes) {{",
        "        return err PacketErr.Truncated;",
        "    }",
        "    return err PacketErr.TrailingBytes;",
        "}",
        "",
        f'claim "PACKET-{name.upper()}-01: Generated wire codec is deterministic and zero-heap" {{',
        f"    verify policy({ns}, Deterministic && NoDynamicGrowth);",
        "}",
        "",
    ])
    return "\n".join(lines)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("schema", type=Path, help="Path to JSON packet schema")
    parser.add_argument("--emit-dk", type=Path, help="Write generated .dk codec module")
    parser.add_argument("--json", action="store_true", help="Print layout analysis as JSON")
    args = parser.parse_args(argv)
    try:
        spec = json.loads(args.schema.read_text(encoding="utf-8"))
        layout = analyze_schema(spec)
        if args.emit_dk:
            args.emit_dk.write_text(emit_dekker_module(layout), encoding="utf-8", newline="\n")
        if args.json:
            sys.stdout.write(json.dumps(layout, indent=2) + "\n")
        else:
            sys.stdout.write(render_layout_diagram(layout))
        return 0
    except (OSError, ValueError) as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 1


if __name__ == "__main__":
    sys.exit(main())

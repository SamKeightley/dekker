#!/usr/bin/env python3
"""Generate zero-dependency language bindings from a Dekker C ABI header."""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path


@dataclass
class Field:
    c_type: str
    name: str


@dataclass
class CType:
    name: str
    kind: str
    fields: list[Field] = field(default_factory=list)
    variants: list[tuple[str, int]] = field(default_factory=list)
    alias: str | None = None


@dataclass
class Parameter:
    c_type: str
    name: str


@dataclass
class Function:
    name: str
    return_type: str
    parameters: list[Parameter]


@dataclass
class Abi:
    types: list[CType]
    functions: list[Function]
    proof_status: str | None = None
    ast_sha256: str | None = None


SCALAR_TYPES = {
    "void": ("()", "void", "void"),
    "bool": ("bool", "bool", "bool"),
    "char": ("i8", "char", "sbyte"),
    "int8_t": ("i8", "std::int8_t", "sbyte"),
    "uint8_t": ("u8", "std::uint8_t", "byte"),
    "int16_t": ("i16", "std::int16_t", "short"),
    "uint16_t": ("u16", "std::uint16_t", "ushort"),
    "int32_t": ("i32", "std::int32_t", "int"),
    "uint32_t": ("u32", "std::uint32_t", "uint"),
    "int64_t": ("i64", "std::int64_t", "long"),
    "uint64_t": ("u64", "std::uint64_t", "ulong"),
    "size_t": ("usize", "std::size_t", "nuint"),
    "float": ("f32", "float", "float"),
    "double": ("f64", "double", "double"),
}
QUALIFIERS = {"const", "volatile", "restrict", "__restrict", "__restrict__"}


def _without_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/|//[^\n]*", "", text, flags=re.S)


def _parse_declaration(text: str) -> tuple[str, str] | None:
    text = " ".join(text.strip().rstrip(";").split())
    text = re.sub(r"\b(?:restrict|__restrict|__restrict__)\b", "", text)
    text = " ".join(text.split())
    match = re.fullmatch(r"(.+?)\s*([A-Za-z_]\w*)", text)
    if not match:
        return None
    c_type = match.group(1).strip()
    name = match.group(2)
    return " ".join(c_type.split()), name


def _parse_fields(body: str) -> list[Field]:
    fields = []
    for declaration in body.split(";"):
        declaration = declaration.strip()
        if not declaration:
            continue
        parsed = _parse_declaration(declaration)
        if parsed:
            fields.append(Field(*parsed))
    return fields


def _split_parameters(text: str) -> list[str]:
    if not text.strip() or text.strip() == "void":
        return []
    return [part.strip() for part in text.split(",") if part.strip()]


def parse_header(header_text: str, proofs_text: str | None = None) -> Abi:
    """Parse declarations emitted by dekker0 --emit=c-lib."""
    text = _without_comments(header_text)
    types: list[CType] = []
    known_names: set[str] = set()

    struct_pattern = re.compile(
        r"typedef\s+struct(?:\s+[A-Za-z_]\w*)?\s*\{(.*?)\}\s*([A-Za-z_]\w*)\s*;",
        re.S,
    )
    for match in struct_pattern.finditer(text):
        name = match.group(2)
        types.append(CType(name, "struct", fields=_parse_fields(match.group(1))))
        known_names.add(name)

    enum_pattern = re.compile(
        r"typedef\s+enum(?:\s+[A-Za-z_]\w*)?\s*\{(.*?)\}\s*([A-Za-z_]\w*)\s*;",
        re.S,
    )
    for match in enum_pattern.finditer(text):
        name = match.group(2)
        variants = []
        next_value = 0
        for item in match.group(1).split(","):
            item = item.strip()
            if not item:
                continue
            variant_match = re.fullmatch(
                r"([A-Za-z_]\w*)\s*(?:=\s*(-?(?:0[xX][0-9A-Fa-f]+|\d+)))?", item
            )
            if not variant_match:
                continue
            variant = variant_match.group(1)
            value = int(variant_match.group(2), 0) if variant_match.group(2) else next_value
            variants.append((variant, value))
            next_value = value + 1
        types.append(CType(name, "enum", variants=variants))
        known_names.add(name)

    alias_pattern = re.compile(
        r"typedef\s+([A-Za-z_]\w*)\s+([A-Za-z_]\w*)\s*;"
    )
    for match in alias_pattern.finditer(text):
        name = match.group(2)
        if name not in known_names:
            types.append(CType(name, "alias", alias=match.group(1)))
            known_names.add(name)

    if "DkId" not in known_names and re.search(r"\bDkId\b", text):
        types.append(CType("DkId", "alias", alias="uint32_t"))
        known_names.add("DkId")
    if "DkRegion" not in known_names and re.search(r"\bDkRegion\b", text):
        types.append(CType("DkRegion", "opaque"))

    # Function prototypes are the only declarations with parentheses and a trailing
    # semicolon in generated headers; typedef bodies and directives are excluded.
    functions = []
    for match in re.finditer(
        r"([^;{}()]+?)\s+([A-Za-z_]\w*)\s*\(([^;{}()]*)\)\s*;",
        text,
        re.S,
    ):
        return_type = " ".join(match.group(1).split())
        if return_type.startswith("#") or return_type.startswith("typedef"):
            continue
        name = match.group(2)
        parameters = []
        valid = True
        for raw_param in _split_parameters(match.group(3)):
            parsed = _parse_declaration(raw_param)
            if parsed is None:
                valid = False
                break
            parameters.append(Parameter(*parsed))
        if valid:
            functions.append(Function(name, return_type, parameters))

    proof_status = None
    ast_sha256 = None
    if proofs_text is not None:
        try:
            proofs = json.loads(proofs_text)
        except json.JSONDecodeError as exc:
            raise ValueError(f"invalid proofs JSON: {exc}") from exc
        policy = proofs.get("policy", {})
        proof_status = policy.get("status")
        ast_sha256 = proofs.get("canonical_ast_sha256")
    return Abi(types, functions, proof_status, ast_sha256)


def _tokens(c_type: str) -> tuple[str, bool, bool]:
    cleaned = re.sub(r"\b(?:restrict|__restrict|__restrict__)\b", "", c_type)
    cleaned = " ".join(cleaned.split())
    is_const = bool(re.search(r"\bconst\b", cleaned))
    pointer = "*" in cleaned
    base = cleaned.replace("*", "").replace("const", "").replace("volatile", "")
    return " ".join(base.split()), pointer, is_const


def _rust_type(c_type: str, known: set[str], *, field_type: bool = False) -> str:
    base, pointer, is_const = _tokens(c_type)
    if pointer:
        pointee = _rust_type(base, known, field_type=True)
        if pointee == "()":
            pointee = "core::ffi::c_void"
        return f"*{'const' if is_const else 'mut'} {pointee}"
    if base in SCALAR_TYPES:
        return SCALAR_TYPES[base][0]
    if base in known:
        return base
    return "u32"


def _cpp_type(c_type: str, known: set[str]) -> str:
    base, pointer, is_const = _tokens(c_type)
    if base in SCALAR_TYPES:
        result = SCALAR_TYPES[base][1]
    else:
        result = base if base in known or base == "DkRegion" else "std::uint32_t"
    if pointer:
        return f"{'const ' if is_const else ''}{result}*"
    return result


def _csharp_type(c_type: str, known: set[str], aliases: dict[str, str]) -> str:
    base, pointer, is_const = _tokens(c_type)
    if pointer:
        if base == "char":
            return "sbyte*"
        if base in SCALAR_TYPES:
            return f"{SCALAR_TYPES[base][2]}*"
        pointee = aliases.get(base, base if base in known or base == "DkRegion" else "uint")
        return f"{pointee}*"
    if base in SCALAR_TYPES:
        return SCALAR_TYPES[base][2]
    if base in aliases:
        return aliases[base]
    return base if base in known else "uint"


def _proof_comments(abi: Abi, style: str) -> list[str]:
    if style == "xml":
        result = ["/// <summary>Generated Dekker FFI bindings."]
        if abi.proof_status:
            result.append(f"/// Proof status: {abi.proof_status}.")
        if abi.ast_sha256:
            result.append(f"/// Canonical AST SHA-256: {abi.ast_sha256}.")
        result.append("/// </summary>")
        return result
    prefix = "//"
    result = [f"{prefix} Generated Dekker FFI bindings."]
    if abi.proof_status:
        result.append(f"{prefix} Proof status: {abi.proof_status}.")
    if abi.ast_sha256:
        result.append(f"{prefix} Canonical AST SHA-256: {abi.ast_sha256}.")
    return result


def generate_rust(abi: Abi) -> str:
    known = {item.name for item in abi.types} | {"DkRegion"}
    lines = _proof_comments(abi, "line")
    lines.extend(["", "#[repr(C)]", "pub struct DkRegion {", "    _private: [u8; 0],", "}", ""])
    emitted = set()
    for item in abi.types:
        if item.name in emitted:
            continue
        emitted.add(item.name)
        if item.kind == "opaque":
            continue
        if item.kind == "struct":
            lines.extend(["#[repr(C)]", f"pub struct {item.name} {{"])
            lines.extend(f"    pub {f.name}: {_rust_type(f.c_type, known, field_type=True)}," for f in item.fields)
            lines.extend(["}", ""])
        elif item.kind == "enum":
            lines.extend(["#[repr(C)]", "#[derive(Clone, Copy, Debug, PartialEq, Eq)]", f"pub enum {item.name} {{"])
            lines.extend(f"    {name} = {value}," for name, value in item.variants)
            lines.extend(["}", ""])
        elif item.kind == "alias":
            lines.append(f"pub type {item.name} = {_rust_type(item.alias or '', known)};")
            lines.append("")
    lines.extend(['unsafe extern "C" {'])
    for function in abi.functions:
        params = ", ".join(
            f"{param.name}: {_rust_type(param.c_type, known)}"
            for param in function.parameters
        )
        ret = _rust_type(function.return_type, known)
        suffix = "" if ret == "()" else f" -> {ret}"
        lines.append(f"    pub fn {function.name}({params}){suffix};")
    lines.extend(["}", ""])
    return "\n".join(lines)


def generate_cpp(abi: Abi, header: str) -> str:
    known = {item.name for item in abi.types} | {"DkRegion"}
    lines = _proof_comments(abi, "line")
    lines.extend(
        [
            "#pragma once",
            "#include <cstddef>",
            "#include <cstdint>",
            "#include <type_traits>",
            "#ifndef restrict",
            "#define restrict __restrict",
            "#define DEKKER_BINDGEN_UNDEFINE_RESTRICT",
            "#endif",
            f'#include "{header}"',
            "#ifdef DEKKER_BINDGEN_UNDEFINE_RESTRICT",
            "#undef restrict",
            "#undef DEKKER_BINDGEN_UNDEFINE_RESTRICT",
            "#endif",
            "",
            "namespace dekker {",
        ]
    )
    if not any(item.name == "DkRegion" and item.kind != "opaque" for item in abi.types):
        lines.append("using DkRegion = ::DkRegion;")
    for item in abi.types:
        if item.kind == "opaque":
            continue
        lines.append(f"using {item.name} = ::{item.name};")
    lines.append("")
    for item in abi.types:
        if item.kind == "opaque":
            continue
        if item.kind == "struct":
            lines.append(f"// Verify the generated C ABI layout for {item.name}.")
            lines.append(f"static_assert(std::is_standard_layout_v<::{item.name}>);")
            end = "0"
            alignment = None
            for member in item.fields:
                ctype = _cpp_type(member.c_type, known)
                aligned = (
                    f"((({end}) + alignof({ctype}) - 1) / alignof({ctype})"
                    f" * alignof({ctype}))"
                )
                lines.append(
                    f"static_assert(offsetof(::{item.name}, {member.name}) == {aligned});"
                )
                end = f"({aligned} + sizeof({ctype}))"
                field_alignment = f"alignof({ctype})"
                alignment = (
                    field_alignment
                    if alignment is None
                    else f"(({alignment}) > ({field_alignment}) ? "
                    f"({alignment}) : ({field_alignment}))"
                )
            if alignment is not None:
                lines.append(
                    f"static_assert(sizeof(::{item.name}) == "
                    f"((({end}) + ({alignment}) - 1) / ({alignment}) * ({alignment})));"
                )
    if any(item.kind == "struct" for item in abi.types):
        lines.append("")
    for function in abi.functions:
        params = ", ".join(
            f"{_cpp_type(param.c_type, known)} {param.name}"
            for param in function.parameters
        )
        args = ", ".join(param.name for param in function.parameters)
        ret = _cpp_type(function.return_type, known)
        wrapper_name = function.name[3:] if function.name.startswith("dk_") else function.name
        if ret == "void":
            body = f"    ::{function.name}({args});"
        else:
            body = f"    return ::{function.name}({args});"
        lines.extend(
            [
                f"inline {ret} {wrapper_name}({params}) {{",
                body,
                "}",
                "",
            ]
        )
    lines.extend(["} // namespace dekker", ""])
    return "\n".join(lines)


def _csharp_identifier(value: str) -> str:
    return value if value not in {"event", "params", "ref", "out", "in", "string"} else "@" + value


def generate_csharp(abi: Abi, library: str) -> str:
    known = {item.name for item in abi.types} | {"DkRegion"}
    aliases = {
        item.name: SCALAR_TYPES.get(item.alias or "", (None, None, "uint"))[2]
        for item in abi.types
        if item.kind == "alias"
    }
    lines = [
        "using System.Runtime.InteropServices;",
        "",
        *_proof_comments(abi, "xml"),
    ]
    lines.extend(
        [
            "public unsafe partial class DekkerNative",
            "{",
            "    [StructLayout(LayoutKind.Sequential)]",
            "    public struct DkRegion { }",
        ]
    )
    for item in abi.types:
        if item.kind == "struct":
            needs_unsafe = any("*" in f.c_type for f in item.fields)
            prefix = "unsafe " if needs_unsafe else ""
            lines.extend(["", "    [StructLayout(LayoutKind.Sequential)]", f"    public {prefix}struct {item.name}", "    {"])
            lines.extend(
                (
                    "        [MarshalAs(UnmanagedType.I1)]\n"
                    if _tokens(f.c_type)[0] == "bool" and not _tokens(f.c_type)[1]
                    else ""
                )
                + f"        public {_csharp_type(f.c_type, known, aliases)} {_csharp_identifier(f.name)};"
                for f in item.fields
            )
            lines.append("    }")
        elif item.kind == "enum":
            lines.extend(["", f"    public enum {item.name} : int", "    {"])
            lines.extend(f"        {name} = {value}," for name, value in item.variants)
            lines.append("    }")
        elif item.kind == "alias":
            # C# has no typedef declarations; ABI aliases are mapped at use sites.
            continue
    escaped_library = json.dumps(library)
    lines.append("")
    for function in abi.functions:
        rendered_params = []
        for param in function.parameters:
            marshal = (
                "[MarshalAs(UnmanagedType.I1)] "
                if _tokens(param.c_type)[0] == "bool" and not _tokens(param.c_type)[1]
                else ""
            )
            rendered_params.append(
                f"{marshal}{_csharp_type(param.c_type, known, aliases)} "
                f"{_csharp_identifier(param.name)}"
            )
        params = ", ".join(rendered_params)
        ret = _csharp_type(function.return_type, known, aliases)
        if ret == "bool":
            lines.append("    [return: MarshalAs(UnmanagedType.I1)]")
        lines.extend(
            [
                f'    [LibraryImport({escaped_library}, EntryPoint = "{function.name}")]',
                f"    public static partial {ret} {_csharp_identifier(function.name)}({params});",
                "",
            ]
        )
    lines.extend(["}", ""])
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--header", required=True, type=Path)
    parser.add_argument("--lib", required=True, help="native library name")
    parser.add_argument("--lang", required=True, choices=("rust", "cpp", "csharp"))
    parser.add_argument("--proofs", type=Path)
    parser.add_argument("-o", "--output", type=Path)
    args = parser.parse_args(argv)
    try:
        header_text = args.header.read_text(encoding="utf-8")
        proofs_text = args.proofs.read_text(encoding="utf-8") if args.proofs else None
        abi = parse_header(header_text, proofs_text)
        if args.lang == "rust":
            output = generate_rust(abi)
        elif args.lang == "cpp":
            output = generate_cpp(abi, args.header.name)
        else:
            output = generate_csharp(abi, args.lib)
        if args.output:
            args.output.write_text(output, encoding="utf-8")
        else:
            sys.stdout.write(output)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

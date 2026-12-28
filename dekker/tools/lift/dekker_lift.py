#!/usr/bin/env python3
"""Zero-dependency C-to-Dekker migration assistant (`dekker lift`, F21 / P7.4b, #68).

Conservatively analyzes a C source/header file and lifts:
  - AoS `typedef struct Name { ... } Name;` records into `[Static] region Name[Cap] { ... }` SoA layouts
  - C fixed-width & standard scalar types (`uint64_t` -> `u64`, `int32_t` -> `i32`, `float` -> `f32`, `double` -> `f64`, `bool`, `const char *` -> `str`)
  - Simple `typedef enum Name { ... } Name;` declarations into `enum Name : u32`
  - Reports explicit manual-review annotations for `malloc`/`calloc`/`free`, raw pointers, `NULL` checks, and preprocessor macros (`#define`) so migration is transparent and fail-closed.
"""

import argparse
import json
from pathlib import Path
import re
import sys


C_TYPE_MAP = {
    "uint8_t": "u8",
    "unsigned char": "u8",
    "uint16_t": "u16",
    "uint32_t": "u32",
    "unsigned int": "u32",
    "uint64_t": "u64",
    "size_t": "u64",
    "int8_t": "i8",
    "int16_t": "i16",
    "int32_t": "i32",
    "int": "i32",
    "int64_t": "i64",
    "float": "f32",
    "double": "f64",
    "bool": "bool",
    "_Bool": "bool",
    "const char *": "str",
    "char *": "str",
}

STRUCT_RE = re.compile(
    r"typedef\s+struct(?:\s+[A-Za-z_]\w*)?\s*\{(?P<body>[^}]*)\}\s*(?P<name>[A-Za-z_]\w*)\s*;",
    re.DOTALL,
)
ENUM_RE = re.compile(
    r"typedef\s+enum(?:\s+[A-Za-z_]\w*)?\s*\{(?P<body>[^}]*)\}\s*(?P<name>[A-Za-z_]\w*)\s*;",
    re.DOTALL,
)
FIELD_RE = re.compile(r"^\s*(?P<ty>[A-Za-z_][\w\s]*?(?:\s*\*+\s*|\s+))(?P<name>[A-Za-z_]\w*)\s*(?:\[(?P<arr>\d+)\])?\s*;\s*$")
COMMENT_RE = re.compile(r"/\*.*?\*/|//[^\n]*", re.DOTALL)


def to_pascal(ident: str) -> str:
    if "_" in ident:
        parts = []
        for p in ident.split("_"):
            if not p:
                continue
            parts.append(p[:1].upper() + (p[1:].lower() if p.isupper() else p[1:]))
        return "".join(parts)
    if ident.isupper():
        return ident[:1].upper() + ident[1:].lower()
    return ident[:1].upper() + ident[1:] if ident else ident


def map_c_type(raw_ty: str):
    norm = " ".join(raw_ty.replace("*", " * ").split())
    if norm in C_TYPE_MAP:
        return C_TYPE_MAP[norm], None
    if "*" in norm:
        return "u64", f"raw pointer `{norm}` requires replacing with typed `Id<R>` handle or `T?`"
    return norm, f"custom C type `{norm}` preserved as-is; verify declaration in Dekker"


def strip_comments(c_src: str) -> str:
    return COMMENT_RE.sub("", c_src)


def lift_c_source(c_src: str, namespace: str = "Lifted.Module", default_cap: int = 1024) -> dict:
    clean = strip_comments(c_src)
    warnings = []
    enums = []
    regions = []

    if re.search(r"\b(?:malloc|calloc|realloc)\s*\(", clean):
        warnings.append("DK-LIFT-HEAP: replace `malloc`/`calloc`/`realloc` with lexical `using var r = Region.Init();` or `Arena.Scratch(...)`")
    if re.search(r"\bfree\s*\(", clean):
        warnings.append("DK-LIFT-FREE: replace `free(...)` with `r.Destroy(id)` or lexical `using var` RAII exit")
    if re.search(r"\bNULL\b", clean):
        warnings.append("DK-LIFT-NULL: replace `NULL` checks with `T?` (`none`, `??`, `if (x is some var v)`)")
    if re.search(r"^\s*#\s*define\b", c_src, re.MULTILINE):
        warnings.append("DK-LIFT-MACRO: replace `#define` macros with `const` declarations or `comptime if`")

    for em in ENUM_RE.finditer(clean):
        ename = to_pascal(em.group("name"))
        variants = []
        next_val = 0
        for part in em.group("body").split(","):
            item = part.strip()
            if not item:
                continue
            if "=" in item:
                k, v = item.split("=", 1)
                vname = to_pascal(k.strip())
                vtext = v.strip().rstrip("uUlL")
                try:
                    next_val = int(vtext, 0)
                except ValueError:
                    warnings.append(f"DK-LIFT-ENUM: non-integer enum value `{v.strip()}` on `{ename}.{vname}`")
                variants.append((vname, next_val))
                next_val += 1
            else:
                variants.append((to_pascal(item), next_val))
                next_val += 1
        if variants:
            enums.append({"name": ename, "variants": variants})

    for sm in STRUCT_RE.finditer(clean):
        sname = to_pascal(sm.group("name"))
        cols = []
        for raw_line in sm.group("body").splitlines():
            line = raw_line.strip()
            if not line:
                continue
            fm = FIELD_RE.match(line)
            if not fm:
                warnings.append(f"DK-LIFT-FIELD: could not lift field `{line}` in `{sname}`")
                continue
            dk_ty, note = map_c_type(fm.group("ty"))
            fname = to_pascal(fm.group("name"))
            if fm.group("arr"):
                warnings.append(f"DK-LIFT-ARRAY: fixed array `{fm.group('name')}[{fm.group('arr')}]` in `{sname}` lifted to `SliceRange<R>` placeholder")
                cols.append({"name": fname, "type": "u32", "note": f"originally {fm.group('ty')} {fm.group('name')}[{fm.group('arr')}]"})
            else:
                if note:
                    warnings.append(f"DK-LIFT-TYPE ({sname}.{fname}): {note}")
                cols.append({"name": fname, "type": dk_ty, "note": note})
        if cols:
            regions.append({"name": sname, "capacity": default_cap, "columns": cols})

    lines = [
        "//! Lifted from C AoS source by `dekker lift` (`F21`).",
        "//! Review any `// REVIEW:` notes before running `dekker prove`.",
        "",
        "[ModulePolicy(",
        "    Environment = Std.Env.Sys,",
        "    ForbidCapabilities = [Capability.Net, Capability.Fs, Capability.Ffi],",
        "    Deterministic = true,",
        "    NoDynamicGrowth = true,",
        "    MaxStackBytes = 4096,",
        ")]",
        f"namespace {namespace};",
        "",
    ]
    for w in warnings:
        lines.append(f"// REVIEW: {w}")
    if warnings:
        lines.append("")

    for en in enums:
        lines.append(f"enum {en['name']} : u32 {{")
        for vname, val in en["variants"]:
            lines.append(f"    {vname} = {val},")
        lines.append("}")
        lines.append("")

    for reg in regions:
        lines.append("[Static]")
        lines.append(f"region {reg['name']}[{reg['capacity']}] {{")
        for c in reg["columns"]:
            suffix = f" // REVIEW: {c['note']}" if c["note"] else ""
            lines.append(f"    {c['type']} {c['name']};{suffix}")
        lines.append("}")
        lines.append("")

    lines.extend([
        f'claim "LIFT-{namespace.upper().replace(".", "-")}-01: Lifted module satisfies deterministic zero-heap policy" {{',
        f"    verify policy({namespace}, Deterministic && NoDynamicGrowth);",
        "}",
        "",
    ])

    return {
        "schema_version": "dekker.lift/1.0",
        "namespace": namespace,
        "enums_lifted": len(enums),
        "regions_lifted": len(regions),
        "warnings": warnings,
        "dekker_source": "\n".join(lines),
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("c_file", type=Path, help="Input C source or header file")
    parser.add_argument("--namespace", default="Lifted.Module")
    parser.add_argument("--capacity", type=int, default=1024)
    parser.add_argument("-o", "--output", type=Path, help="Output .dk file")
    parser.add_argument("--json", action="store_true", help="Emit migration report JSON to stdout")
    args = parser.parse_args(argv)
    try:
        src = args.c_file.read_text(encoding="utf-8")
        result = lift_c_source(src, namespace=args.namespace, default_cap=args.capacity)
        if args.output:
            args.output.write_text(result["dekker_source"], encoding="utf-8", newline="\n")
        if args.json:
            report = dict(result)
            report.pop("dekker_source", None)
            sys.stdout.write(json.dumps(report, indent=2) + "\n")
        elif not args.output:
            sys.stdout.write(result["dekker_source"])
        return 0
    except OSError as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 1


if __name__ == "__main__":
    sys.exit(main())

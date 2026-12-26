#!/usr/bin/env python3
"""Conservative, dependency-free importer for a small subset of C headers."""

import argparse
import json
import re
import sys
from pathlib import Path


IDENT = r"[A-Za-z_][A-Za-z0-9_]*"
SCALARS = {
    "uint8_t": "u8", "uint16_t": "u16", "uint32_t": "u32",
    "uint64_t": "u64", "int8_t": "i8", "int16_t": "i16",
    "int32_t": "i32", "int64_t": "i64", "float": "f32",
    "double": "f64", "bool": "bool", "_Bool": "bool",
}
KEYWORDS = set(
    "namespace using as unit space lattice environment enum struct wire mmio at columns "
    "interface implement for region variant case include where has reads writes "
    "mutates_layout requires ensures invariant pipeline schedule slot protocol state on "
    "parallel foreach in ref out move var if else switch default while break continue "
    "is some return ok err todo query claim verify true false none const ghost comptime "
    "async extern void bool static public private let new null".split()
)


def pascal(name):
    parts = [p for p in name.split("_") if p]
    return "".join(p[:1].upper() + (p[1:].lower() if p.isupper() else p[1:])
                   for p in parts)


def camel(name):
    value = pascal(name)
    return value[:1].lower() + value[1:]


def valid_name(name):
    return bool(re.fullmatch(IDENT, name)) and name not in KEYWORDS


def strip_comments(text):
    """Preserve strings and line boundaries, and do not concatenate tokens."""
    out = []
    i = 0
    while i < len(text):
        if text[i] in "\"'":
            quote = text[i]
            start = i
            i += 1
            while i < len(text):
                if text[i] == "\\":
                    i += 2
                elif text[i] == quote:
                    i += 1
                    break
                else:
                    i += 1
            else:
                raise ValueError("unterminated C string or character literal")
            out.append(text[start:i])
        elif text.startswith("//", i):
            end = text.find("\n", i)
            i = len(text) if end < 0 else end
            out.append(" ")
        elif text.startswith("/*", i):
            end = text.find("*/", i + 2)
            if end < 0:
                raise ValueError("unterminated block comment")
            out.append(" " + "\n" * text[i:end + 2].count("\n"))
            i = end + 2
        else:
            out.append(text[i])
            i += 1
    return "".join(out)


def preprocess(text, report):
    lines = text.splitlines()
    nonempty = [i for i, line in enumerate(lines) if line.strip()]
    guard = set()
    if len(nonempty) >= 3:
        first, second, last = nonempty[0], nonempty[1], nonempty[-1]
        match = re.fullmatch(r"\s*#\s*ifndef\s+(" + IDENT + r")\s*", lines[first])
        if (match
                and re.fullmatch(r"\s*#\s*define\s+" + re.escape(match[1]) + r"\s*",
                                 lines[second])
                and re.fullmatch(r"\s*#\s*endif\s*", lines[last])):
            guard = {first, second, last}
    safe = True
    output = []
    for i, line in enumerate(lines):
        if i in guard:
            output.append("")
        elif re.match(r"\s*#", line):
            if re.fullmatch(r'\s*#\s*include\s*(?:<[^>\n]+>|"[^"\n]+")\s*', line):
                report.append({"kind": "include", "name": line.strip(), "status": "not-expanded",
                               "detail": "Included headers are not parsed; review their definitions."})
            else:
                report.append({"kind": "preprocessor", "name": line.strip(), "status": "quarantined",
                               "detail": "Unsupported directive or macro; the entire header is quarantined."})
                safe = False
            output.append("")
        else:
            output.append(line)
    if any(line.rstrip().endswith("\\") for line in lines):
        report.append({"kind": "preprocessor", "name": "line continuation", "status": "quarantined",
                       "detail": "Line splicing is unsupported; the entire header is quarantined."})
        safe = False
    return "\n".join(output) if safe else ""


def declarations(text):
    result = []
    depth = 0
    start = 0
    quote = None
    i = 0
    while i < len(text):
        c = text[i]
        if quote:
            if c == "\\":
                i += 1
            elif c == quote:
                quote = None
        elif c in "\"'":
            quote = c
        elif c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth < 0:
                raise ValueError("unbalanced closing brace")
        elif c == ";" and depth == 0:
            result.append(text[start:i + 1].strip())
            start = i + 1
        i += 1
    if depth or text[start:].strip():
        raise ValueError("incomplete or unsupported top-level declaration")
    return [item for item in result if item]


def record(report, kind, name, status, detail):
    report.append({"kind": kind, "name": name, "status": status, "detail": detail})


def enum_values(body):
    result = []
    value = -1
    names = set()
    for item in body.split(","):
        if not item.strip():
            continue
        match = re.fullmatch(
            r"\s*(" + IDENT + r")\s*(?:=\s*([+-]?(?:0[xX][0-9a-fA-F]+|0|[1-9][0-9]*))[uUlL]*)?\s*",
            item)
        if not match:
            raise ValueError("unsupported enum expression")
        if match[2] is not None:
            raw = match[2]
            sign = -1 if raw.startswith("-") else 1
            unsigned = raw.lstrip("+-")
            value = sign * int(unsigned, 16 if unsigned.lower().startswith("0x") else 10)
        else:
            value += 1
        name = pascal(match[1])
        if not valid_name(name) or name in names or not -(2**31) <= value < 2**31:
            raise ValueError("invalid, duplicate, or out-of-range enum variant")
        names.add(name)
        result.append((name, value))
    if not result:
        raise ValueError("empty enum")
    return result


def split_field(text):
    match = re.fullmatch(r"\s*(.+?)\s+(" + IDENT + r")\s*", text)
    if not match:
        raise ValueError("unsupported field or parameter declarator")
    return match[1].strip(), match[2]


def resolve_type(ctype, types):
    ctype = " ".join(ctype.split())
    return SCALARS.get(ctype) or types.get(ctype)


def import_header(text, namespace):
    if not all(valid_name(part) for part in namespace.split(".")):
        raise ValueError("namespace must contain dot-separated Dekker identifiers")
    report = []
    if re.search(r"\\\r?\n", text):
        record(report, "preprocessor", "line continuation", "quarantined",
               "Line splicing is unsupported; the entire header is quarantined.")
        source = ""
    else:
        source = preprocess(strip_comments(text), report)
    items = declarations(source)
    composites = []
    functions = []
    types = {}
    used = set()
    for item in items:
        match = re.fullmatch(
            r"\s*(typedef\s+)?(struct|enum|union)\s*(" + IDENT + r")?\s*"
            r"\{(.*)\}\s*(" + IDENT + r")?\s*;", item, re.S)
        if match:
            typedef, kind, tag, body, alias = match.groups()
            name = alias if typedef else tag
            if not name or (typedef and not alias) or (not typedef and alias):
                record(report, kind, tag or "anonymous", "quarantined", "Unsupported composite declarator.")
                continue
            dk_name = pascal(name)
            if not valid_name(dk_name) or dk_name in used:
                record(report, kind, name, "quarantined", "Invalid or duplicate Dekker type name.")
                continue
            used.add(dk_name)
            composites.append((kind, name, tag, alias, dk_name, body))
        else:
            functions.append(item)

    rendered_enums = []
    pending = []
    for kind, name, tag, alias, dk_name, body in composites:
        if kind == "enum":
            try:
                variants = enum_values(body)
            except ValueError as exc:
                record(report, kind, name, "quarantined", str(exc))
                continue
            rendered_enums.append("enum " + dk_name + " : i32 {\n" +
                                  "".join(f"    {v} = {n},\n" for v, n in variants) + "}")
            if tag:
                types["enum " + tag] = dk_name
            if alias:
                types[alias] = dk_name
            record(report, kind, name, "imported", "Review C enum representation before FFI use.")
        elif kind == "union":
            record(report, kind, name, "quarantined", "Union requires an opaque handle and manual review.")
        else:
            pending.append((kind, name, tag, alias, dk_name, body))

    rendered_structs = []
    while pending:
        remaining = []
        for kind, name, tag, alias, dk_name, body in pending:
            try:
                fields = []
                field_names = set()
                parts = body.split(";")
                if parts[-1].strip() or not any(p.strip() for p in parts):
                    raise ValueError("unsupported or empty struct")
                for part in parts[:-1]:
                    ctype, field_name = split_field(part)
                    dk_field = camel(field_name)
                    if not valid_name(dk_field) or dk_field in field_names:
                        raise ValueError("invalid or duplicate field name")
                    field_names.add(dk_field)
                    dk_type = resolve_type(ctype, types)
                    if not dk_type:
                        raise ValueError("pointer, bitfield, union, array, or unresolved field type")
                    fields.append((dk_type, dk_field))
            except ValueError:
                remaining.append((kind, name, tag, alias, dk_name, body))
                continue
            rendered_structs.append("[Endian(Little), Packed]\nwire struct " + dk_name + " {\n" +
                                    "".join(f"    {t} {n};\n" for t, n in fields) + "}")
            if tag:
                types["struct " + tag] = dk_name
            if alias:
                types[alias] = dk_name
            record(report, kind, name, "imported",
                   "Wire layout is not necessarily C ABI layout; review padding and endianness.")
        if len(remaining) == len(pending):
            break
        pending = remaining
    for _, name, _, _, _, _ in remaining if pending else []:
        record(report, "struct", name, "quarantined",
               "Opaque handle: pointer, bitfield, union, array, or unresolved field type.")

    rendered_functions = []
    for item in functions:
        match = re.fullmatch(r"\s*(.+?)\s+(" + IDENT + r")\s*\(([^()]*)\)\s*;", item, re.S)
        if not match:
            record(report, "declaration", "unsupported", "quarantined",
                   "Unsupported declaration, pointer return, or function pointer.")
            continue
        ret, c_name, params = match.groups()
        dk_name = pascal(c_name)
        ret_type = "void" if ret.strip() == "void" else resolve_type(ret, types)
        try:
            if not ret_type or not valid_name(dk_name) or dk_name in used:
                raise ValueError("unsupported return type or duplicate/invalid function name")
            args = []
            names = set()
            pointer_input = False
            if not params.strip():
                raise ValueError("unspecified C parameters; manual review required")
            if params.strip() != "void":
                for param in params.split(","):
                    string = re.fullmatch(r"\s*const\s+char\s*\*\s*(" + IDENT + r")\s*", param)
                    if string:
                        arg_type, arg_name = "str", string[1]
                        pointer_input = True
                    else:
                        if "*" in param:
                            raise ValueError("pointer parameter; review Span/out manually")
                        ctype, arg_name = split_field(param)
                        arg_type = resolve_type(ctype, types)
                    arg_name = camel(arg_name)
                    if not arg_type or not valid_name(arg_name) or arg_name in names:
                        raise ValueError("pointer/output or unsupported parameter; review Span/out manually")
                    names.add(arg_name)
                    args.append(f"{arg_type} {arg_name}")
            used.add(dk_name)
            head = f"{ret_type} {dk_name}"
            signature = head + "(" + ", ".join(args) + ")"
            if len(signature) + len(" todo;") > 100 and args:
                signature = head + "(\n" + "".join(f"    {arg},\n" for arg in args) + ")"
            rendered_functions.append("[Capability(Ffi)]\n" + signature + " todo;")
            detail = "Unimplemented stub; manually implement and audit the C ABI boundary."
            if pointer_input:
                detail += " const char pointer mapped to str; review encoding, lifetime and NUL termination."
            record(report, "function", c_name, "stub", detail)
        except ValueError as exc:
            record(report, "function", c_name, "quarantined", str(exc))

    comments = ["// C import audit: stubs are not executable FFI bindings."]
    for entry in report:
        if entry["kind"] == "include":
            continue
        name = re.sub(r"[^A-Za-z0-9_ .-]", "?", entry["name"])[:80]
        comments.append(f'// {entry["kind"]} {name}: {entry["status"]}.')
        comments.append("// " + entry["detail"])
    sections = ["\n".join(comments) + "\nnamespace " + namespace + ";"]
    sections.extend(rendered_enums + rendered_structs + rendered_functions)
    return "\n\n".join(sections) + "\n", report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("header", type=Path)
    parser.add_argument("--namespace", required=True)
    parser.add_argument("-o", "--output", type=Path)
    parser.add_argument("--report-json", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.output and args.report_json and args.output.resolve() == args.report_json.resolve():
            raise ValueError("output and report paths must differ")
        if any(path and path.resolve() == args.header.resolve()
               for path in (args.output, args.report_json)):
            raise ValueError("output and report paths must differ from the input header")
        source, report = import_header(args.header.read_text(encoding="utf-8"), args.namespace)
        if args.output:
            args.output.write_text(source, encoding="utf-8", newline="\n")
        else:
            sys.stdout.write(source)
        if args.report_json:
            args.report_json.write_text(
                json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="\n"
            )
        else:
            print(json.dumps(report, indent=2), file=sys.stderr)
    except (OSError, UnicodeError, ValueError) as exc:
        parser.exit(1, f"import-c: {exc}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())

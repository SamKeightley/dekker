#!/usr/bin/env python3
"""A dependency-free LSP server for dekker0."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
WORD = re.compile(r"DK-[A-Za-z]\d{3}|[A-Za-z_][A-Za-z_0-9]*", re.IGNORECASE)
CODE = re.compile(r"DK-[A-Za-z]\d{3}", re.IGNORECASE)
DECLARATION = re.compile(
    r"\b(?:variant\s+)?(?:region|struct|enum|columns|interface|pipeline)\s+"
    r"(?P<type_name>[A-Za-z_]\w*)\b"
    r"|(?:^|[;{}])\s*(?:\[[^\]]*\]\s*)*"
    r"(?:[A-Za-z_]\w*(?:\s*<[^;{}()]*>)?[?!]?\s*"
    r"(?:!\s*[A-Za-z_]\w*[?!]?\s*)?)"
    r"(?P<function_name>[A-Za-z_]\w*)\s*\(",
    re.MULTILINE,
)


def utf16_length(text):
    return len(text.encode("utf-16-le")) // 2


def position_at(text, index):
    prefix = text[:index]
    return {"line": prefix.count("\n"), "character": utf16_length(prefix.rsplit("\n", 1)[-1])}


def index_at(text, position):
    lines = text.splitlines(keepends=True)
    line = position.get("line", 0)
    if line < 0 or line >= len(lines):
        return len(text)
    start = sum(map(len, lines[:line]))
    units = 0
    for i, char in enumerate(lines[line]):
        if char in "\r\n" or units + utf16_length(char) > position.get("character", 0):
            return start + i
        units += utf16_length(char)
    return start + len(lines[line])


def byte_position(text, offset):
    data = text.encode("utf-8")
    return position_at(text, len(data[:max(0, min(offset, len(data)))].decode("utf-8", "ignore")))


def full_range(text):
    return {"start": {"line": 0, "character": 0}, "end": position_at(text, len(text))}


def lexical_source(text):
    # Preserve offsets and line breaks while excluding comments and literals.
    return re.sub(
        r'//[^\n]*|/\*[\s\S]*?\*/|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'',
        lambda match: re.sub(r"[^\n]", " ", match.group()),
        text,
    )


def symbol_at(text, position):
    index = index_at(text, position)
    for match in WORD.finditer(text):
        if match.start() <= index < match.end():
            return match.group()
    return None


def read_message(stream):
    headers = {}
    while True:
        line = stream.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        key, sep, value = line.partition(b":")
        if not sep:
            raise ValueError("Invalid LSP header")
        headers[key.strip().lower()] = value.strip()
    length = int(headers[b"content-length"])
    if length < 0:
        raise ValueError("Invalid Content-Length")
    body = stream.read(length)
    if len(body) != length:
        raise EOFError("Incomplete LSP message")
    return json.loads(body.decode("utf-8"))


def write_message(stream, message):
    body = json.dumps(message, ensure_ascii=False).encode("utf-8")
    stream.write(b"Content-Length: " + str(len(body)).encode("ascii") + b"\r\n\r\n" + body)
    stream.flush()


def find_compiler(explicit=None):
    exe = ".exe" if os.name == "nt" else ""
    if explicit:
        return explicit
    if os.environ.get("DEKKER0_BIN"):
        return os.environ["DEKKER0_BIN"]
    candidates = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        ct = Path(cargo_target)
        if not ct.is_absolute():
            ct = ROOT / "compiler" / ct
        for profile in ("release", "debug"):
            candidates.append(ct / profile / f"dekker0{exe}")
    for profile in ("release", "debug"):
        candidates.append(ROOT / "compiler" / "target" / profile / f"dekker0{exe}")
    for path in candidates:
        if path.is_file():
            return str(path)
    return "dekker0"


def display(value):
    return "unknown" if value is None else str(value)


def hover_card(inspection, name):
    for region in inspection.get("regions", []):
        if region["name"] != name:
            continue
        flags = " ".join("[" + label + "]" for key, label in (("static", "Static"), ("tmr", "Tmr"), ("gpu", "Gpu"), ("scrambled", "Scrambled")) if region.get(key))
        lines = [
            f"### {'variant ' if region.get('variant') else ''}region `{name}` {flags}",
            f"Capacity: {display(region.get('requested_capacity'))} (runtime: {display(region.get('runtime_capacity'))})",
            "",
            "| Column | Type | Element bytes | Banks | Payload bytes |",
            "| --- | --- | ---: | ---: | ---: |",
        ]
        for col in region.get("columns", []):
            lines.append(f"| {col['name']} | `{col['type']}` | {display(col.get('element_size_bytes'))} | {display(col.get('banks'))} | {display(col.get('raw_payload_total_bytes'))} |")
        lines.append(f"\nTotal column payload bytes: {display(region.get('raw_column_payload_bytes'))} (allocated bytes: {display(region.get('allocated_bytes'))}).")
        return "\n".join(lines)
    for function in inspection.get("functions", []):
        if function["name"] == name:
            lines = [f"### function `{name}`"]
            for key in ("reads", "writes", "mutates_layout"):
                lines.append(f"- **{key}**: " + (", ".join(f"`{x}`" for x in function.get(key, [])) or "none"))
            capabilities = ", ".join(function.get("capabilities", []))
            lines.append(f"- **Capabilities**: `[Capability({capabilities})]`" if capabilities else "- **Capabilities**: none")
            frozen = ", ".join(f"`{x}`" for x in function.get("frozen_regions", [])) or "none"
            lines.append(f"- **Zero-S(R) frozen-region epoch-elision eligible**: {frozen}")
            return "\n".join(lines)
    for pipeline in inspection.get("pipelines", []):
        if pipeline["name"] == name:
            lines = [f"### pipeline `{name}`", "**Kahn lock-free execution waves**"]
            lines.extend(f"{i}. " + (", ".join(f"`{step}`" for step in wave) or "(empty)") for i, wave in enumerate(pipeline.get("waves", []), 1))
            return "\n\n".join(lines)
    return None


class Server:
    def __init__(self, compiler, output):
        self.compiler = compiler
        self.output = output
        self.documents = {}
        self.diagnostics = {}
        self.shutdown_requested = False
        self.exit_code = 1

    def send(self, message):
        write_message(self.output, message)

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def run_compiler(self, text, *args):
        with tempfile.TemporaryDirectory(prefix="dekker-lsp-") as directory:
            path = Path(directory) / "buffer.dk"
            path.write_text(text, encoding="utf-8")
            command = [self.compiler] + [str(path) if arg == "{file}" else arg for arg in args]
            return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)

    def check(self, uri):
        text = self.documents[uri]
        try:
            result = self.run_compiler(text, "check", "{file}", "--json")
            parsed = json.loads(result.stdout)
            diagnostics = []
            for item in parsed["diagnostics"]:
                span = item["span"]
                message = item["message"]
                if item.get("hint"):
                    message += "\nHint: " + item["hint"]
                for repair in item.get("repair_options", []):
                    message += "\nRepair: " + repair
                if item.get("ebnf_hint"):
                    message += "\nSyntax: " + item["ebnf_hint"]
                diagnostics.append({
                    "range": {"start": byte_position(text, span["start"]), "end": byte_position(text, span["end"])},
                    "severity": 1 if item.get("severity") == "error" else 2,
                    "code": item["code"], "source": "dekker0", "message": message,
                    "data": {"repair_options": item.get("repair_options", [])},
                })
        except (OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
            diagnostics = [{"range": full_range(""), "severity": 1, "source": "dekker-lsp", "message": f"Could not run dekker0 check: {error}"}]
        self.diagnostics[uri] = diagnostics
        self.notify("textDocument/publishDiagnostics", {"uri": uri, "diagnostics": diagnostics})

    def formatting(self, text):
        try:
            result = self.run_compiler(text, "fmt", "--stdout", "{file}")
            if result.returncode == 0:
                return [{"range": full_range(text), "newText": result.stdout}]
        except (OSError, subprocess.SubprocessError):
            pass
        return []

    def hover(self, text, position):
        name = symbol_at(text, position)
        if not name:
            return None
        try:
            if CODE.fullmatch(name):
                result = subprocess.run([self.compiler, "--explain", name], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)
                card = "```text\n" + result.stdout.strip() + "\n```" if result.returncode == 0 else None
            else:
                result = self.run_compiler(text, "inspect", "{file}", "--json")
                card = hover_card(json.loads(result.stdout), name)
            return {"contents": {"kind": "markdown", "value": card}} if card else None
        except (OSError, subprocess.SubprocessError, ValueError, KeyError):
            return None

    def definition(self, uri, text, position):
        name = symbol_at(lexical_source(text), position)
        if not name:
            return None
        for match in DECLARATION.finditer(lexical_source(text)):
            group = "type_name" if match.group("type_name") else "function_name"
            if match.group(group) == name:
                return {"uri": uri, "range": {"start": position_at(text, match.start(group)), "end": position_at(text, match.end(group))}}
        return None

    def code_actions(self, uri, text, params):
        requested = params["range"]
        start = (requested["start"]["line"], requested["start"]["character"])
        end = (requested["end"]["line"], requested["end"]["character"])
        actions = []
        only = params.get("context", {}).get("only", [])
        if not only or any(kind == "quickfix" or "quickfix".startswith(kind + ".") for kind in only):
            for diagnostic in self.diagnostics.get(uri, []):
                r = diagnostic["range"]
                ds = (r["start"]["line"], r["start"]["character"])
                de = (r["end"]["line"], r["end"]["character"])
                if ds > end or de < start:
                    continue
                for repair in diagnostic.get("data", {}).get("repair_options", []):
                    actions.append({"title": repair, "kind": "quickfix", "diagnostics": [diagnostic], "disabled": {"reason": "Compiler repair guidance requires manual review."}})
        if not only or any(kind == "source" or kind == "source.format" for kind in only):
            edits = self.formatting(text)
            if edits:
                actions.append({"title": "Format with dekker fmt", "kind": "source.format", "edit": {"changes": {uri: edits}}})
        return actions

    def handle(self, method, params):
        if method == "initialize":
            return {"capabilities": {"positionEncoding": "utf-16", "textDocumentSync": {"openClose": True, "change": 1, "save": {"includeText": True}}, "hoverProvider": True, "definitionProvider": True, "documentFormattingProvider": True, "codeActionProvider": {"codeActionKinds": ["quickfix", "source.format"]}}, "serverInfo": {"name": "dekker-lsp"}}
        if method == "shutdown":
            self.shutdown_requested = True
            return None
        if method == "exit":
            self.exit_code = 0 if self.shutdown_requested else 1
            return None
        if method == "initialized":
            return None
        uri = params.get("textDocument", {}).get("uri")
        if method == "textDocument/didOpen":
            self.documents[uri] = params["textDocument"]["text"]
            self.check(uri)
        elif method == "textDocument/didChange" and uri in self.documents:
            for change in params.get("contentChanges", []):
                self.documents[uri] = change["text"]
            self.check(uri)
        elif method == "textDocument/didSave" and uri in self.documents:
            if "text" in params:
                self.documents[uri] = params["text"]
            self.check(uri)
        elif method == "textDocument/didClose":
            self.documents.pop(uri, None)
            self.diagnostics.pop(uri, None)
            self.notify("textDocument/publishDiagnostics", {"uri": uri, "diagnostics": []})
        elif uri in self.documents:
            text = self.documents[uri]
            if method == "textDocument/hover":
                return self.hover(text, params["position"])
            if method == "textDocument/formatting":
                return self.formatting(text)
            if method == "textDocument/codeAction":
                return self.code_actions(uri, text, params)
            if method == "textDocument/definition":
                return self.definition(uri, text, params["position"])
        return None

    def serve(self, input_stream):
        while True:
            try:
                message = read_message(input_stream)
                if message is None:
                    break
                method = message.get("method")
                if not method:
                    continue
                if "id" in message and method not in ("initialize", "shutdown", "textDocument/hover", "textDocument/formatting", "textDocument/codeAction", "textDocument/definition"):
                    self.send({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "Method not found"}})
                    continue
                result = self.handle(method, message.get("params") or {})
                if "id" in message:
                    self.send({"jsonrpc": "2.0", "id": message["id"], "result": result})
                if method == "exit":
                    break
            except (ValueError, KeyError, TypeError, EOFError) as error:
                print(f"dekker-lsp: {error}", file=sys.stderr)
                break
        return self.exit_code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dekker0", help="path to the dekker0 executable")
    args = parser.parse_args()
    return Server(find_compiler(args.dekker0), sys.stdout.buffer).serve(sys.stdin.buffer)


if __name__ == "__main__":
    sys.exit(main())

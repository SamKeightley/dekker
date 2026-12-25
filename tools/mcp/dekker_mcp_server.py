#!/usr/bin/env python3
"""Stdio MCP server for the Dekker stage-0 compiler."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
PROTOCOLS = ("2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25")


def tool(name, description, properties, required=()):
    return {
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": list(required),
            "additionalProperties": False,
        },
    }


PATH = {"type": "string", "description": "Path to a .dk file inside the workspace"}
TOOLS = [
    tool("dekker_check", "Check a Dekker source file and return JSON diagnostics.",
         {"path": PATH}, ("path",)),
    tool("dekker_prove", "Verify a source file and return JSON proof results and counterexamples.",
         {"path": PATH, "mode": {"type": "string", "enum": ["dev", "release"], "default": "release"},
          "solver": {"type": "string", "enum": ["auto", "builtin", "z3"], "default": "auto"}}, ("path",)),
    tool("dekker_context", "Return the compact semantic skeleton of a source file.",
         {"path": PATH}, ("path",)),
    tool("dekker_inspect", "Inspect layouts, effects, and Kahn waves as JSON.",
         {"path": PATH, "layout": {"type": "boolean", "default": True},
          "effects": {"type": "boolean", "default": True}}, ("path",)),
    tool("dekker_fmt", "Check formatting by default; set check=false to format in place.",
         {"path": PATH, "check": {"type": "boolean", "default": True}}, ("path",)),
    tool("dekker_explain", "Explain a diagnostic code with failing and fixed examples.",
         {"code": {"type": "string"}}, ("code",)),
    tool("dekker_spec_agent", "Return the compact Dekker agent primer.", {}),
]
TOOL_MAP = {entry["name"]: entry for entry in TOOLS}


class ToolError(Exception):
    pass


class Server:
    def __init__(self, binary, workspace):
        self.binary = str(binary)
        self.workspace = Path(workspace).resolve()

    def source_path(self, value):
        if not isinstance(value, str) or not value or "\0" in value:
            raise ToolError("path must be a non-empty source file path")
        try:
            path = Path(value)
            path = (self.workspace / path).resolve(strict=True)
            path.relative_to(self.workspace)
        except (ValueError, OSError, RuntimeError):
            raise ToolError("path must resolve to a file inside the workspace") from None
        if path.suffix != ".dk" or not path.is_file():
            raise ToolError("path must be an individual .dk file inside the workspace")
        return str(path)

    def call(self, name, arguments):
        if name not in TOOL_MAP:
            raise ToolError("unknown tool: " + str(name))
        if not isinstance(arguments, dict):
            raise ToolError("arguments must be an object")
        schema = TOOL_MAP[name]["inputSchema"]
        if set(arguments) - set(schema["properties"]) or any(
            key not in arguments for key in schema["required"]
        ):
            raise ToolError("missing or unexpected tool arguments")
        for key, value in arguments.items():
            prop = schema["properties"][key]
            expected = str if prop["type"] == "string" else bool
            if not isinstance(value, expected) or ("enum" in prop and value not in prop["enum"]):
                raise ToolError("invalid argument: " + key)

        args = []
        if "path" in schema["properties"]:
            path = self.source_path(arguments["path"])
        if name == "dekker_check":
            args = ["check", path, "--json"]
        elif name == "dekker_prove":
            args = ["prove", path, "--mode=" + arguments.get("mode", "release"),
                    "--solver=" + arguments.get("solver", "auto"), "--json"]
        elif name == "dekker_context":
            args = ["context", path]
        elif name == "dekker_inspect":
            args = ["inspect", path, "--json"]
            if arguments.get("layout", True):
                args.append("--layout")
            if arguments.get("effects", True):
                args.append("--effects")
        elif name == "dekker_fmt":
            args = ["fmt"]
            if arguments.get("check", True):
                args.append("--check")
            args.append(path)
        elif name == "dekker_explain":
            code = arguments["code"]
            if not code or code.startswith("-") or "\0" in code:
                raise ToolError("invalid diagnostic code")
            args = ["--explain", code]
        elif name == "dekker_spec_agent":
            args = ["spec", "--agent"]
        try:
            result = subprocess.run([self.binary, *args], cwd=self.workspace,
                                    capture_output=True, text=True, encoding="utf-8",
                                    errors="replace", timeout=120)
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise ToolError("could not run dekker0: " + str(exc)) from None
        if name == "dekker_inspect" and not arguments.get("layout", True) and not arguments.get("effects", True):
            try:
                data = json.loads(result.stdout)
                for key in ("regions", "functions", "pipelines"):
                    data.pop(key, None)
                result.stdout = json.dumps(data)
            except (ValueError, AttributeError):
                pass
        content = []
        if result.stdout:
            content.append({"type": "text", "text": result.stdout})
        if result.stderr:
            content.append({"type": "text", "text": result.stderr})
        if not content:
            content.append({"type": "text", "text": "Command completed with no output."})
        response = {"content": content}
        if result.returncode:
            response["isError"] = True
        return response

    def dispatch(self, message):
        if not isinstance(message, dict) or message.get("jsonrpc") != "2.0" or not isinstance(message.get("method"), str):
            return {"jsonrpc": "2.0", "id": None, "error": {"code": -32600, "message": "Invalid Request"}}
        method = message["method"]
        has_id = "id" in message
        if not has_id:
            return None
        request_id = message["id"]
        params = message.get("params", {})
        try:
            if not isinstance(params, dict):
                raise ValueError("params must be an object")
            if method == "initialize":
                version = params.get("protocolVersion")
                result = {"protocolVersion": version if version in PROTOCOLS else "2025-06-18",
                          "capabilities": {"tools": {}},
                          "serverInfo": {"name": "dekker-mcp", "version": "0.1.0"}}
            elif method == "ping":
                result = {}
            elif method == "tools/list":
                result = {"tools": TOOLS}
            elif method == "tools/call":
                name = params.get("name")
                try:
                    result = self.call(name, params.get("arguments", {}))
                except ToolError as exc:
                    result = {"content": [{"type": "text", "text": str(exc)}], "isError": True}
            else:
                return {"jsonrpc": "2.0", "id": request_id,
                        "error": {"code": -32601, "message": "Method not found"}}
        except (ValueError, TypeError) as exc:
            return {"jsonrpc": "2.0", "id": request_id,
                    "error": {"code": -32602, "message": str(exc)}}
        return {"jsonrpc": "2.0", "id": request_id, "result": result}


def serve(server, reader, writer):
    while True:
        line = reader.readline()
        if not line:
            return
        if not line.strip():
            continue
        framed = re.match(rb"^[A-Za-z][A-Za-z0-9-]*\s*:", line) is not None
        if framed:
            try:
                length = None
                while True:
                    if not line.strip():
                        break
                    key, value = line.split(b":", 1)
                    if key.strip().lower() == b"content-length":
                        if length is not None:
                            raise ValueError
                        length = int(value.strip())
                    line = reader.readline()
                    if not line:
                        return
                if length is None or length < 0:
                    raise ValueError
                body = reader.read(length)
                if len(body) != length:
                    return
            except ValueError:
                return
        else:
            body = line
        try:
            message = json.loads(body)
            response = server.dispatch(message)
        except (ValueError, UnicodeDecodeError):
            response = {"jsonrpc": "2.0", "id": None,
                        "error": {"code": -32700, "message": "Parse error"}}
        if response is not None:
            encoded = json.dumps(response, ensure_ascii=False).encode("utf-8")
            if framed:
                writer.write(b"Content-Length: " + str(len(encoded)).encode("ascii") + b"\r\n\r\n" + encoded)
            else:
                writer.write(encoded + b"\n")
            writer.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dekker0", default=os.environ.get("DEKKER0_BIN"))
    parser.add_argument("--workspace-root", default=str(ROOT))
    args = parser.parse_args()
    binary = args.dekker0 or str(ROOT / "compiler" / "target" / "debug" /
                                 ("dekker0.exe" if os.name == "nt" else "dekker0"))
    serve(Server(binary, args.workspace_root), sys.stdin.buffer, sys.stdout.buffer)


if __name__ == "__main__":
    main()

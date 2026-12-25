#!/usr/bin/env python3
"""Zero-dependency local HTTP bridge for the Dekker Browser Playground (P8.3b).

Serves `index.html` and exposes `/api/action` delegating to the real `dekker0`
compiler (`check`, `prove`, `fmt`, `context`, `inspect`, `explain`) inside an
isolated temporary directory with strict timeout & payload size limits.
"""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
STATIC_DIR = Path(__file__).resolve().parent
MAX_BODY_BYTES = 128 * 1024
DIAG_CODE_RE = re.compile(r"^DK-[A-Z]\d{3}$")

EXAMPLES = {
    "ledger": (
        "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 2048)]\n"
        "namespace Playground.Ledger;\n\n"
        "enum TxErr : u8 { Invalid = 1, Insufficient = 2, Overflow = 3 }\n\n"
        "[Static, Tmr]\n"
        "region Accounts[64] {\n"
        "    u64 Balance;\n"
        "}\n\n"
        "void ! TxErr Transfer(Accounts a, Id<Accounts> from, Id<Accounts> to, u64 amt) {\n"
        "    if (!a.TryGet(from, out var src)) { return err TxErr.Invalid; }\n"
        "    if (!a.TryGet(to, out var dst)) { return err TxErr.Invalid; }\n"
        "    if (src.Balance < amt) { return err TxErr.Insufficient; }\n"
        "    if (dst.Balance > u64.MaxValue - amt) { return err TxErr.Overflow; }\n"
        "    src.Balance -= amt;\n"
        "    dst.Balance += amt;\n"
        "    return ok;\n"
        "}\n"
    ),
    "pipeline": (
        "namespace Playground.Pipeline;\n\n"
        "[Static]\n"
        "region Drones[128] {\n"
        "    f32 PosX;\n"
        "    f32 VelX;\n"
        "    f32 TempC;\n"
        "}\n\n"
        "void StepPos(Drones d) {\n"
        "    foreach (var e in d) { e.PosX += e.VelX; }\n"
        "}\n\n"
        "void StepTemp(Drones d) {\n"
        "    foreach (var e in d) { e.TempC *= 0.99f; }\n"
        "}\n\n"
        "pipeline Frame(Drones d) {\n"
        "    StepPos(d);\n"
        "    StepTemp(d);\n"
        "}\n"
    ),
}


def find_compiler(explicit=None) -> str:
    if explicit:
        return explicit
    if os.environ.get("DEKKER0_BIN"):
        return os.environ["DEKKER0_BIN"]
    suffix = ".exe" if os.name == "nt" else ""
    for profile in ("release", "debug"):
        p = ROOT / "compiler" / "target" / profile / ("dekker0" + suffix)
        if p.is_file():
            return str(p)
    return "dekker0"


def run_playground_action(compiler: str, action: str, source: str, mode: str = "release", code: str = "") -> dict:
    if action == "explain":
        if not DIAG_CODE_RE.match(code.strip()):
            return {"ok": False, "exit_code": 2, "stdout": "", "stderr": "Invalid diagnostic code format (expected DK-E303)"}
        cmd = [compiler, "--explain", code.strip()]
        proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=20)
        return {"ok": proc.returncode == 0, "exit_code": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr}

    with tempfile.TemporaryDirectory(prefix="dekker-play-") as tmpdir:
        dk_file = Path(tmpdir) / "playground.dk"
        dk_file.write_text(source, encoding="utf-8")
        if action == "check":
            cmd = [compiler, "check", str(dk_file)]
        elif action == "check_json":
            cmd = [compiler, "check", str(dk_file), "--json"]
        elif action == "prove":
            verify_mode = "dev" if mode == "dev" else "release"
            cmd = [compiler, "prove", str(dk_file), f"--mode={verify_mode}"]
        elif action == "fmt":
            cmd = [compiler, "fmt", "--stdout", str(dk_file)]
        elif action == "context":
            cmd = [compiler, "context", str(dk_file)]
        elif action == "inspect":
            cmd = [compiler, "inspect", str(dk_file), "--json"]
        else:
            return {"ok": False, "exit_code": 2, "stdout": "", "stderr": f"Unknown action: {action}"}

        try:
            proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=25)
            return {"ok": proc.returncode == 0, "exit_code": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr}
        except (OSError, subprocess.SubprocessError) as exc:
            return {"ok": False, "exit_code": 1, "stdout": "", "stderr": str(exc)}


def make_handler(compiler: str):
    class PlaygroundHandler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            return

        def _send_json(self, status: int, payload: dict):
            raw = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            if self.path in ("/", "/index.html"):
                html = (STATIC_DIR / "index.html").read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(html)))
                self.end_headers()
                self.wfile.write(html)
                return
            if self.path == "/api/examples":
                self._send_json(200, {"examples": EXAMPLES})
                return
            self._send_json(404, {"error": "not found"})

        def do_POST(self):
            if self.path != "/api/action":
                self._send_json(404, {"error": "not found"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            if length <= 0 or length > MAX_BODY_BYTES:
                self._send_json(413, {"error": "invalid payload size"})
                return
            try:
                req = json.loads(self.rfile.read(length).decode("utf-8"))
            except ValueError:
                self._send_json(400, {"error": "invalid json"})
                return
            res = run_playground_action(
                compiler,
                str(req.get("action", "check")),
                str(req.get("source", "")),
                str(req.get("mode", "release")),
                str(req.get("code", "")),
            )
            self._send_json(200, res)

    return PlaygroundHandler


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8087)
    parser.add_argument("--dekker0", help="Path to dekker0 binary")
    args = parser.parse_args(argv)
    compiler = find_compiler(args.dekker0)
    server = ThreadingHTTPServer((args.host, args.port), make_handler(compiler))
    print(f"Dekker Playground listening at http://{args.host}:{args.port} (compiler: {compiler})")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())

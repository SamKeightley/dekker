import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SERVER = ROOT / "tools/mcp/dekker_mcp_server.py"
BINARY = ROOT / "compiler/target/debug" / ("dekker0.exe" if os.name == "nt" else "dekker0")
LEDGER = ROOT / "compiler/examples/ledger.dk"


class Client:
    def __init__(self, framed=False, workspace=ROOT):
        self.framed = framed
        self.process = subprocess.Popen(
            [sys.executable, str(SERVER), "--dekker0", str(BINARY), "--workspace-root", str(workspace)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )

    def send(self, message):
        body = json.dumps(message, ensure_ascii=False).encode("utf-8")
        if self.framed:
            body = b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body
        else:
            body += b"\n"
        self.process.stdin.write(body)
        self.process.stdin.flush()

    def read(self):
        line = self.process.stdout.readline()
        if self.framed:
            length = int(line.split(b":", 1)[1])
            self.process.stdout.readline()
            return json.loads(self.process.stdout.read(length))
        return json.loads(line)

    def request(self, method, params=None):
        self.send({"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}})
        response = self.read()
        assert response["id"] == 1
        return response

    def call(self, name, arguments=None):
        return self.request("tools/call", {"name": name, "arguments": arguments or {}})["result"]

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=10)
        self.process.stdout.close()
        self.process.stderr.close()


class MCPTests(unittest.TestCase):
    def setUp(self):
        self.client = Client()
        self.addCleanup(self.client.close)

    def test_initialize_list_ping_and_notification(self):
        response = self.client.request("initialize", {"protocolVersion": "2025-03-26", "capabilities": {}})
        self.assertEqual(response["result"]["protocolVersion"], "2025-03-26")
        self.assertIn("tools", response["result"]["capabilities"])
        self.client.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        self.assertEqual(self.client.request("ping")["result"], {})
        tools = self.client.request("tools/list")["result"]["tools"]
        self.assertEqual({tool["name"] for tool in tools}, {
            "dekker_check", "dekker_prove", "dekker_context", "dekker_inspect",
            "dekker_fmt", "dekker_explain", "dekker_spec_agent",
        })

    def test_real_compiler_round_trips(self):
        for name, key, expected in (
            ("dekker_check", "status", "OK"),
            ("dekker_prove", "status", "VERIFIED"),
            ("dekker_inspect", "namespace", "Ledger.Settlement"),
        ):
            with self.subTest(tool=name):
                result = self.client.call(name, {"path": str(LEDGER)})
                self.assertFalse(result.get("isError"), result)
                self.assertEqual(json.loads(result["content"][0]["text"])[key], expected)
        result = self.client.call("dekker_context", {"path": "compiler/examples/ledger.dk"})
        self.assertIn("namespace Ledger.Settlement", result["content"][0]["text"])
        result = self.client.call("dekker_explain", {"code": "DK-E001"})
        self.assertIn("Failing example", result["content"][0]["text"])
        self.assertIn("Fixed example", result["content"][0]["text"])
        result = self.client.call("dekker_spec_agent")
        self.assertFalse(result.get("isError"), result)
        self.assertIn("Dekker Core Primer", result["content"][0]["text"])
        result = self.client.call("dekker_fmt", {"path": str(LEDGER)})
        self.assertFalse(result.get("isError"), result)

    def test_inspect_options(self):
        for layout, effects in ((True, False), (False, True), (False, False)):
            result = self.client.call("dekker_inspect", {
                "path": str(LEDGER), "layout": layout, "effects": effects,
            })
            data = json.loads(result["content"][0]["text"])
            self.assertEqual("regions" in data, layout)
            self.assertEqual("functions" in data, effects)
            self.assertEqual("pipelines" in data, effects)

    def test_invalid_arguments_and_command_errors(self):
        for name, args in (
            ("dekker_prove", {"path": str(LEDGER), "solver": "--json"}),
            ("dekker_fmt", {"path": str(LEDGER), "check": "false"}),
            ("dekker_check", {"path": str(LEDGER), "extra": True}),
            ("dekker_explain", {"code": "UNKNOWN"}),
            ("unknown", {}),
        ):
            with self.subTest(name=name, args=args):
                self.assertTrue(self.client.call(name, args)["isError"])

    def test_diagnostics_and_formatting(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "invalid.dk"
            path.write_text("namespace Demo;\n@\n", encoding="utf-8")
            client = Client(workspace=tmp)
            try:
                result = client.call("dekker_check", {"path": "invalid.dk"})
                self.assertTrue(result["isError"])
                self.assertEqual(json.loads(result["content"][0]["text"])["status"], "FAILED")
                path.write_text("namespace Demo;\nvoid F(){return;}\n", encoding="utf-8")
                original = path.read_text(encoding="utf-8")
                self.assertTrue(client.call("dekker_fmt", {"path": "invalid.dk"})["isError"])
                self.assertEqual(path.read_text(encoding="utf-8"), original)
                self.assertFalse(client.call("dekker_fmt", {"path": "invalid.dk", "check": False}).get("isError"))
                self.assertNotEqual(path.read_text(encoding="utf-8"), original)
            finally:
                client.close()

    def test_reject_escape_symlink_and_package(self):
        for path in ("../../etc/passwd", str(ROOT.parent / "outside.dk"), str(ROOT / "compiler")):
            result = self.client.call("dekker_check", {"path": path})
            self.assertTrue(result["isError"], result)
        with tempfile.TemporaryDirectory() as tmp:
            workspace = Path(tmp) / "workspace"
            workspace.mkdir()
            outside = Path(tmp) / "outside.dk"
            outside.write_text("namespace Outside;", encoding="utf-8")
            link = workspace / "link.dk"
            try:
                link.symlink_to(outside)
            except OSError:
                self.skipTest("symlinks unavailable")
            client = Client(workspace=workspace)
            try:
                for name in ("dekker_check", "dekker_prove", "dekker_context", "dekker_inspect", "dekker_fmt"):
                    self.assertTrue(client.call(name, {"path": "link.dk"})["isError"])
                self.assertEqual(outside.read_text(encoding="utf-8"), "namespace Outside;")
            finally:
                client.close()

    def test_framed_messages_and_unicode_length(self):
        client = Client(framed=True)
        try:
            self.assertEqual(client.request("initialize", {"protocolVersion": "2024-11-05"})["result"]["protocolVersion"], "2024-11-05")
            client.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
            self.assertEqual(client.request("ping")["result"], {})
            result = client.call("dekker_explain", {"code": "DK-E001"})
            self.assertIn("Fixed example", result["content"][0]["text"])
            self.assertTrue(client.call("dekker_explain", {"code": "é"})["isError"])
        finally:
            client.close()

    def test_framed_content_type_first_and_parse_error(self):
        client = Client(framed=True)
        try:
            body = b'{"jsonrpc":"2.0","id":9,"method":"ping"}'
            client.process.stdin.write(b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n"
                                       + b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
            client.process.stdin.flush()
            self.assertEqual(client.read()["result"], {})
        finally:
            client.close()
        self.client.process.stdin.write(b"not-json\n")
        self.client.process.stdin.flush()
        self.assertEqual(self.client.read()["error"]["code"], -32700)
        self.assertEqual(self.client.request("ping")["result"], {})


if __name__ == "__main__":
    unittest.main()

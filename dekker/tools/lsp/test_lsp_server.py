import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_lsp_server as lsp


ROOT = Path(__file__).resolve().parents[2]
SERVER = Path(__file__).with_name("dekker_lsp_server.py")
COMPILER = lsp.find_compiler()
LEDGER = (ROOT / "compiler/examples/ledger.dk").read_text(encoding="utf-8")
CONCURRENCY = (ROOT / "tests/conformance/pass/concurrency.dk").read_text(encoding="utf-8")
ERRORS = 'namespace Test;\n// 😀\nvoid F() { u64 bad_name = "hello"; }\n'
URI = "file:///test.dk"


def position(text, needle, occurrence=0):
    offset = -1
    for _ in range(occurrence + 1):
        offset = text.index(needle, offset + 1)
    return lsp.position_at(text, offset + 1)


class FramingTests(unittest.TestCase):
    def test_round_trip_unicode_and_multiple_messages(self):
        stream = io.BytesIO()
        messages = [{"jsonrpc": "2.0", "id": 1, "result": "😀"}, {"method": "exit"}]
        for message in messages:
            lsp.write_message(stream, message)
        wire = stream.getvalue()
        self.assertIn(b"Content-Length:", wire)
        stream.seek(0)
        self.assertEqual([lsp.read_message(stream), lsp.read_message(stream)], messages)
        self.assertIsNone(lsp.read_message(stream))

    def test_utf16_and_byte_positions(self):
        text = "😀éx\nlast"
        self.assertEqual(lsp.byte_position(text, len("😀é".encode())), {"line": 0, "character": 3})
        self.assertEqual(lsp.index_at(text, {"line": 0, "character": 3}), 2)

    def test_bundle_json(self):
        for path in (SERVER.parent / "vscode").rglob("*.json"):
            with self.subTest(path=path):
                self.assertIsInstance(json.loads(path.read_text(encoding="utf-8")), dict)
        grammar = json.loads((SERVER.parent / "vscode/syntaxes/dekker.tmLanguage.json").read_text())
        self.assertEqual(grammar["scopeName"], "source.dekker")


class IntegrationTests(unittest.TestCase):
    def setUp(self):
        self.process = subprocess.Popen(
            [sys.executable, str(SERVER), "--dekker0", COMPILER],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.next_id = 0
        result = self.request("initialize", {"capabilities": {}})
        self.assertEqual(result["capabilities"]["textDocumentSync"]["change"], 1)
        self.assertEqual(result["capabilities"]["positionEncoding"], "utf-16")
        self.notify("initialized", {})

    def tearDown(self):
        if self.process.poll() is None:
            self.request("shutdown", None)
            self.notify("exit", None)
        self.process.wait(timeout=10)
        self.assertEqual(self.process.returncode, 0, self.process.stderr.read().decode())
        for stream in (self.process.stdin, self.process.stdout, self.process.stderr):
            stream.close()

    def notify(self, method, params):
        lsp.write_message(self.process.stdin, {"jsonrpc": "2.0", "method": method, "params": params})

    def request(self, method, params):
        self.next_id += 1
        lsp.write_message(self.process.stdin, {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        response = lsp.read_message(self.process.stdout)
        self.assertEqual(response.get("id"), self.next_id, response)
        self.assertNotIn("error", response)
        return response["result"]

    def open(self, text):
        self.notify("textDocument/didOpen", {"textDocument": {"uri": URI, "languageId": "dekker", "version": 1, "text": text}})
        return self.diagnostics()

    def diagnostics(self):
        message = lsp.read_message(self.process.stdout)
        self.assertEqual(message["method"], "textDocument/publishDiagnostics")
        self.assertEqual(message["params"]["uri"], URI)
        return message["params"]["diagnostics"]

    def call(self, method, **params):
        return self.request("textDocument/" + method, {"textDocument": {"uri": URI}, **params})

    def test_open_change_save_close_and_ranges(self):
        self.assertEqual(self.open(LEDGER), [])
        self.notify("textDocument/didChange", {"textDocument": {"uri": URI, "version": 2}, "contentChanges": [{"text": ERRORS}]})
        diagnostics = self.diagnostics()
        self.assertTrue({"DK-E012", "DK-E303"} <= {item.get("code") for item in diagnostics}, diagnostics)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "buffer.dk"
            path.write_text(ERRORS, encoding="utf-8")
            result = subprocess.run([COMPILER, "check", str(path), "--json"], capture_output=True, text=True)
        compiler_diagnostics = json.loads(result.stdout)["diagnostics"]
        for item, original in zip(diagnostics, compiler_diagnostics):
            self.assertIn("Repair:", item["message"])
            self.assertEqual(item["range"], {
                "start": lsp.byte_position(ERRORS, original["span"]["start"]),
                "end": lsp.byte_position(ERRORS, original["span"]["end"]),
            })
        self.notify("textDocument/didSave", {"textDocument": {"uri": URI}, "text": LEDGER})
        self.assertEqual(self.diagnostics(), [])
        self.notify("textDocument/didClose", {"textDocument": {"uri": URI}})
        self.assertEqual(self.diagnostics(), [])

    def test_hover_region_function_pipeline_and_code(self):
        self.assertEqual(self.open(CONCURRENCY), [])
        for name, expected in (("Drones", ["region", "Capacity", "PosX", "payload"]), ("StepPos", ["reads", "writes", "mutates_layout", "epoch-elision", "Drones"]), ("Frame", ["Kahn", "StepPos", "StepTemp"])):
            card = self.call("hover", position=position(CONCURRENCY, name))["contents"]["value"]
            for value in expected:
                self.assertIn(value, card)
        text = CONCURRENCY + "\n// DK-E303\n"
        self.notify("textDocument/didChange", {"textDocument": {"uri": URI, "version": 2}, "contentChanges": [{"text": text}]})
        self.diagnostics()
        self.assertIn("wrong type", self.call("hover", position=position(text, "DK-E303"))["contents"]["value"])
        self.notify("textDocument/didChange", {"textDocument": {"uri": URI, "version": 3}, "contentChanges": [{"text": LEDGER}]})
        self.diagnostics()
        region = self.call("hover", position=position(LEDGER, "Accounts"))["contents"]["value"]
        self.assertIn("[Static]", region)
        self.assertIn("[Tmr]", region)

    def test_formatting_and_code_actions(self):
        self.open(ERRORS)
        edits = self.call("formatting", options={"tabSize": 4, "insertSpaces": True})
        self.assertEqual(len(edits), 1)
        self.assertEqual(edits[0]["range"], lsp.full_range(ERRORS))
        actions = self.call("codeAction", range=lsp.full_range(ERRORS), context={"diagnostics": []})
        self.assertTrue(any(action["kind"] == "quickfix" and action.get("disabled") for action in actions))
        self.assertTrue(any(action["title"] == "Format with dekker fmt" and action.get("edit") for action in actions))
        point = {"line": 0, "character": 0}
        actions = self.call("codeAction", range={"start": point, "end": point}, context={"diagnostics": [], "only": ["quickfix"]})
        self.assertEqual(actions, [])
        self.notify("textDocument/didChange", {"textDocument": {"uri": URI, "version": 2}, "contentChanges": [{"text": "namespace X; void F( {"}]})
        self.diagnostics()
        self.assertEqual(self.call("formatting", options={}), [])

    def test_definition_ignores_comments(self):
        text = "// region Drones[1] {}\n" + CONCURRENCY
        self.open(text)
        result = self.call("definition", position=position(text, "Drones", 2))
        start = text.index("Drones", text.index("region Drones") + len("region Drones"))
        self.assertEqual(result["uri"], URI)
        self.assertEqual(result["range"]["start"], lsp.position_at(text, start))
        result = self.call("definition", position=position(text, "StepPos", 1))
        self.assertEqual(result["range"]["start"], lsp.position_at(text, text.index("StepPos")))


if __name__ == "__main__":
    unittest.main()

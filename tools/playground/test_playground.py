import json
from pathlib import Path
import sys
import threading
import unittest
from urllib import request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_playground_server as pg


class PlaygroundTests(unittest.TestCase):
    def test_http_endpoints_and_validation(self):
        self.assertTrue((pg.STATIC_DIR / "index.html").is_file())

        bad = pg.run_playground_action(sys.executable, "explain", "", code="BAD_CODE")
        self.assertFalse(bad["ok"])
        self.assertEqual(bad["exit_code"], 2)

        bad_act = pg.run_playground_action(sys.executable, "rm_rf", "")
        self.assertFalse(bad_act["ok"])
        self.assertEqual(bad_act["exit_code"], 2)

        server = pg.ThreadingHTTPServer(("127.0.0.1", 0), pg.make_handler(sys.executable))
        port = server.server_address[1]
        th = threading.Thread(target=server.serve_forever, daemon=True)
        th.start()
        self.addCleanup(server.shutdown)
        self.addCleanup(server.server_close)

        with request.urlopen(f"http://127.0.0.1:{port}/") as resp:
            self.assertEqual(resp.status, 200)
            self.assertIn(b"Dekker Playground", resp.read())

        with request.urlopen(f"http://127.0.0.1:{port}/api/examples") as resp:
            data = json.loads(resp.read().decode("utf-8"))
            self.assertIn("ledger", data["examples"])
            self.assertIn("pipeline", data["examples"])


if __name__ == "__main__":
    unittest.main()

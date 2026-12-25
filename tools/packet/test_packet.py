import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_packet as dp


SAMPLE_SCHEMA = {
    "name": "TelemetryFrame",
    "namespace": "Aero.Wire",
    "endian": "big",
    "expected_bytes": 16,
    "fields": [
        {"name": "Magic", "type": "u16", "const": 0x444B},
        {"name": "Version", "type": "u8", "const": 1},
        {"name": "Flags", "type": "u8"},
        {"name": "Sequence", "type": "u32"},
        {"name": "TimestampNs", "type": "u64"},
    ],
}


class PacketCodegenTests(unittest.TestCase):
    def test_layout_analysis_and_dk_generation(self):
        layout = dp.analyze_schema(SAMPLE_SCHEMA)
        self.assertEqual(layout["total_bytes"], 16)
        self.assertEqual(layout["total_bits"], 128)
        self.assertEqual(layout["hidden_padding_bytes"], 0)
        self.assertEqual(layout["fields"][4]["offset"], 8)

        dk = dp.emit_dekker_module(layout)
        self.assertIn("namespace Aero.Wire;", dk)
        self.assertIn("const u32 TelemetryFrameWireBytes = 16;", dk)
        self.assertIn("wire struct TelemetryFrame {", dk)
        self.assertIn("void EncodeTelemetryFrame(Arena buf, TelemetryFrame pkt)", dk)
        self.assertIn("TelemetryFrame ! PacketErr TryDecodeTelemetryFrame(in Arena buf, u32 off)", dk)
        self.assertIn("TelemetryFrame ! PacketErr TryDecodeExactTelemetryFrame(in Arena buf)", dk)
        self.assertIn("if (buf.UsedBytes == TelemetryFrameWireBytes)", dk)
        self.assertIn("return err PacketErr.TrailingBytes;", dk)
        self.assertIn("if (magic != 17483)", dk)

        diagram = dp.render_layout_diagram(layout)
        self.assertIn("16 bytes (128 bits)", diagram)

    def test_rejects_bad_size_and_duplicate_fields(self):
        bad_size = dict(SAMPLE_SCHEMA, expected_bytes=12)
        with self.assertRaisesRegex(ValueError, "size mismatch"):
            dp.analyze_schema(bad_size)

        dup = dict(SAMPLE_SCHEMA, fields=[
            {"name": "Tag", "type": "u8"},
            {"name": "Tag", "type": "u8"},
        ], expected_bytes=2)
        with self.assertRaisesRegex(ValueError, "Duplicate field"):
            dp.analyze_schema(dup)

    def test_rejects_bool_const_and_expected_bytes(self):
        for bad_bool in (True, False):
            bool_const = dict(SAMPLE_SCHEMA, fields=[
                {"name": "Version", "type": "u8", "const": bad_bool},
            ], expected_bytes=1)
            with self.assertRaisesRegex(ValueError, "Invalid const value"):
                dp.analyze_schema(bool_const)

            bool_expected = dict(SAMPLE_SCHEMA, fields=[
                {"name": "Version", "type": "u8"},
            ], expected_bytes=bad_bool)
            with self.assertRaisesRegex(ValueError, "Layout size mismatch"):
                dp.analyze_schema(bool_expected)

    def test_cli_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            schema_path = tmp / "frame.json"
            out_dk = tmp / "frame.dk"
            schema_path.write_text(json.dumps(SAMPLE_SCHEMA), encoding="utf-8")
            self.assertEqual(dp.main([str(schema_path), "--emit-dk", str(out_dk), "--json"]), 0)
            self.assertTrue(out_dk.is_file())
            self.assertIn("wire struct TelemetryFrame", out_dk.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()

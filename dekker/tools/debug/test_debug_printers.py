import ast
import importlib.util
import pathlib
import sys
import types
import unittest
import xml.etree.ElementTree as ET
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import dekker_debug_core as core


def load_adapter(name, api):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(sys.modules, {api.__name__: api}):
        spec.loader.exec_module(module)
    return module


class CoreTests(unittest.TestCase):
    def test_ids(self):
        self.assertEqual(core.format_id(0), "DK_ID_NONE")
        self.assertEqual(core.format_id((1023 << 22) | 0x3FFFFF),
                         "Id(slot=4194303, epoch=1023)")
        self.assertEqual(core.format_id(1 << 22), "Id(slot=0, epoch=1)")

    def test_plane_and_slice(self):
        self.assertEqual(core.format_region(5, 128, 3, 2),
                         "DkRegion(live=5/128, cols=3, high_water_words=2)")
        self.assertEqual(core.format_slice_range(0xFFFFFFFF, 2),
                         "SliceRange[4294967295..4294967297] (len=2)")
        self.assertEqual(core.format_slice_range(4, 0), "SliceRange[4..4] (len=0)")

    def test_live_slots(self):
        self.assertEqual(list(core.live_slots([0, (1 << 63) | 3, 7], 130)),
                         [64, 65, 127, 128, 129])
        self.assertEqual(list(core.live_slots([0, 0], 128)), [])
        self.assertEqual(core.liveness_word_count(65, 100, 4), 2)
        self.assertEqual(core.liveness_word_count(128, 2, 0), 0)
        self.assertEqual(core.liveness_word_count(128, 1, 2), 1)


class AdapterTests(unittest.TestCase):
    def test_gdb_printers(self):
        gdb = types.ModuleType("gdb")
        gdb.error = type("GdbError", (Exception,), {})
        gdb.Value = int
        gdb.pretty_printers = []
        adapter = load_adapter("dekker_gdb", gdb)
        adapter.register_printers()
        self.assertEqual(len(gdb.pretty_printers), 1)
        self.assertEqual(adapter.IdPrinter((2 << 22) | 8).to_string(),
                         "Id(slot=8, epoch=2)")
        self.assertEqual(adapter.SlicePrinter({"Offset": 2, "Len": 3}).to_string(),
                         "SliceRange[2..5] (len=3)")
        self.assertEqual(adapter.TaggedPrinter({"is_some": 0}, True).to_string(), "none")
        self.assertEqual(list(adapter.TaggedPrinter({"is_some": 1, "val": 7}, True).children()),
                         [("val", 7)])
        self.assertEqual(list(adapter.TaggedPrinter({"is_ok": 0, "err": 9}, False).children()),
                         [("err", 9)])

    def test_lldb_registration(self):
        lldb = types.ModuleType("lldb")
        adapter = load_adapter("dekker_lldb", lldb)
        debugger = mock.Mock()
        getattr(adapter, "__lldb_init_module")(debugger, {})
        self.assertEqual(debugger.HandleCommand.call_count, 5)
        value = mock.Mock()
        value.GetValueAsUnsigned.return_value = (4 << 22) | 7
        self.assertEqual(adapter.id_summary(value, {}), "Id(slot=7, epoch=4)")

    def test_gdb_plane_children(self):
        gdb = types.ModuleType("gdb")
        gdb.error = type("GdbError", (Exception,), {})
        gdb.Value = int
        gdb.pretty_printers = []
        adapter = load_adapter("dekker_gdb", gdb)

        class Plane(dict):
            type = mock.Mock()

        Plane.type.strip_typedefs.return_value.fields.return_value = [
            types.SimpleNamespace(name=name) for name in
            ("capacity", "liveness_words", "high_water_word", "col_count", "liveness", "cols")
        ]

        class Pointer:
            def __int__(self):
                return 1

            def __getitem__(self, index):
                if index == 1:
                    raise gdb.error("unreadable")
                return (1 << 63) | 1

        plane = Plane(capacity=128, liveness_words=2, high_water_word=2,
                      col_count=1, liveness=Pointer(), cols=[42])
        children = dict(adapter.RegionPrinter(plane).children())
        self.assertEqual(children["cols[0]"], 42)
        self.assertEqual(children["live_slot[0]"], 0)
        self.assertEqual(children["live_slot[63]"], 63)
        self.assertNotIn("live_slot[64]", children)

    def test_lldb_plane_children(self):
        lldb = types.ModuleType("lldb")
        lldb.eNoDynamicValues = 0
        lldb.SBData = mock.Mock()
        adapter = load_adapter("dekker_lldb", lldb)

        def scalar(number):
            value = mock.Mock()
            value.GetValueAsUnsigned.return_value = number
            value.IsValid.return_value = True
            value.GetError.return_value.Success.return_value = True
            return value

        pointer = scalar(1234)
        pointer.GetChildAtIndex.side_effect = [scalar(1 << 63), scalar(3)]
        fields = {"capacity": scalar(65), "liveness_words": scalar(2),
                  "high_water_word": scalar(2), "liveness": pointer}
        value = mock.Mock()
        value.GetNonSyntheticValue.return_value = value
        value.GetNumChildren.return_value = 0
        value.GetChildMemberWithName.side_effect = fields.__getitem__
        target = value.GetTarget.return_value
        target.FindFirstType.return_value = "uint32_type"
        provider = adapter.RegionSynthetic(value, {})
        self.assertEqual(provider.num_children(), 2)
        self.assertEqual(provider.get_child_index("live_slot[64]"), 1)
        self.assertEqual(provider.get_child_index("live_slot[65]"), -1)
        provider.get_child_at_index(1)
        value.CreateValueFromData.assert_called_once()
        self.assertEqual(value.CreateValueFromData.call_args.args[0], "live_slot[64]")

    def test_files_are_valid(self):
        root = ET.parse(HERE / "dekker.natvis").getroot()
        ns = {"n": "http://schemas.microsoft.com/vstudio/debugger/natvis/2010"}
        self.assertEqual({element.get("Name") for element in root.findall("n:Type", ns)},
                         {"DkRegion", "DkColMapping", "DkSliceRange",
                          "DkScratchArena", "DkTextPool"})
        for name in ("dekker_gdb.py", "dekker_lldb.py"):
            ast.parse((HERE / name).read_text(encoding="utf-8"), filename=name)


if __name__ == "__main__":
    unittest.main()

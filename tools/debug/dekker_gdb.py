"""GDB printers for the Dekker C runtime. Load with GDB's source command."""

import os
import sys

import gdb

_directory = os.path.dirname(os.path.abspath(__file__))
if _directory not in sys.path:
    sys.path.insert(0, _directory)
import dekker_debug_core as core


def _range_field(value, lower, upper):
    try:
        return value[upper]
    except (gdb.error, RuntimeError):
        return value[lower]


class IdPrinter:
    def __init__(self, value):
        self.value = value

    def to_string(self):
        return core.format_id(self.value)


class SlicePrinter:
    def __init__(self, value):
        self.value = value

    def to_string(self):
        return core.format_slice_range(
            int(_range_field(self.value, "offset", "Offset")),
            int(_range_field(self.value, "len", "Len")),
        )

    def children(self):
        yield "offset", _range_field(self.value, "offset", "Offset")
        yield "len", _range_field(self.value, "len", "Len")


class RegionPrinter:
    def __init__(self, value):
        self.value = value

    def to_string(self):
        v = self.value
        return core.format_region(*(int(v[name]) for name in
                                   ("live_count", "capacity", "col_count", "high_water_word")))

    def children(self):
        v = self.value
        for field in v.type.strip_typedefs().fields():
            if field.name != "cols":
                yield field.name, v[field.name]
        for index in range(min(int(v["col_count"]), 32)):
            yield f"cols[{index}]", v["cols"][index]
        pointer = v["liveness"]
        if int(pointer):
            count = core.liveness_word_count(int(v["capacity"]), int(v["liveness_words"]),
                                             int(v["high_water_word"]))
            try:
                words = (int(pointer[i]) for i in range(count))
                for slot in core.live_slots(words, int(v["capacity"])):
                    yield f"live_slot[{slot}]", gdb.Value(slot)
            except (gdb.error, RuntimeError, MemoryError):
                return


class TaggedPrinter:
    def __init__(self, value, option):
        self.value = value
        self.option = option

    def to_string(self):
        if self.option:
            return "some" if int(self.value["is_some"]) else "none"
        return "ok" if int(self.value["is_ok"]) else "err"

    def children(self):
        if self.option:
            if int(self.value["is_some"]):
                yield "val", self.value["val"]
        elif int(self.value["is_ok"]):
            if any(field.name == "ok" for field in self.value.type.strip_typedefs().fields()):
                yield "ok", self.value["ok"]
        else:
            yield "err", self.value["err"]


def lookup(value):
    name = str(value.type.unqualified())
    if name.startswith("struct "):
        name = name[7:]
    if name == "DkId":
        return IdPrinter(value)
    if name == "DkRegion":
        return RegionPrinter(value)
    if name == "DkSliceRange":
        return SlicePrinter(value)
    if name.startswith("DkOpt_"):
        return TaggedPrinter(value, True)
    if name.startswith("DkRes_"):
        return TaggedPrinter(value, False)
    return None


def register_printers(objfile=None):
    target = objfile or gdb
    if lookup not in target.pretty_printers:
        target.pretty_printers.append(lookup)


register_printers()

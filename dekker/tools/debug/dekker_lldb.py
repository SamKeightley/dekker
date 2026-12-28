"""LLDB formatters for the Dekker C runtime."""

import os
import sys

import lldb

_directory = os.path.dirname(os.path.abspath(__file__))
if _directory not in sys.path:
    sys.path.insert(0, _directory)
import dekker_debug_core as core


def _raw(value):
    return value.GetNonSyntheticValue()


def _field(value, name):
    return _raw(value).GetChildMemberWithName(name)


def _number(value, name):
    return _field(value, name).GetValueAsUnsigned()


def id_summary(value, internal_dict):
    return core.format_id(value.GetValueAsUnsigned())


def region_summary(value, internal_dict):
    return core.format_region(*(_number(value, name) for name in
                               ("live_count", "capacity", "col_count", "high_water_word")))


def slice_summary(value, internal_dict):
    offset = _field(value, "Offset")
    length = _field(value, "Len")
    if not offset.IsValid():
        offset = _field(value, "offset")
    if not length.IsValid():
        length = _field(value, "len")
    return core.format_slice_range(offset.GetValueAsUnsigned(), length.GetValueAsUnsigned())


def tagged_summary(value, internal_dict):
    name = value.GetTypeName().removeprefix("struct ")
    if name.startswith("DkOpt_"):
        return "some" if _number(value, "is_some") else "none"
    return "ok" if _number(value, "is_ok") else "err"


class RegionSynthetic:
    def __init__(self, value, internal_dict):
        self.value = _raw(value)
        self.update()

    def update(self):
        self.value = _raw(self.value)
        self.fields = [self.value.GetChildAtIndex(i)
                       for i in range(self.value.GetNumChildren())]
        self.slots = []
        pointer = _field(self.value, "liveness")
        capacity = _number(self.value, "capacity")
        count = core.liveness_word_count(capacity, _number(self.value, "liveness_words"),
                                         _number(self.value, "high_water_word"))
        if pointer.GetValueAsUnsigned():
            def words():
                for i in range(count):
                    word = pointer.GetChildAtIndex(i, lldb.eNoDynamicValues, True)
                    if not word.IsValid() or not word.GetError().Success():
                        return
                    yield word.GetValueAsUnsigned()

            self.slots = list(core.live_slots(words(), capacity))
        self.slot_indices = {slot: i for i, slot in enumerate(self.slots)}
        return False

    def num_children(self):
        return len(self.fields) + len(self.slots)

    def get_child_at_index(self, index):
        if 0 <= index < len(self.fields):
            return self.fields[index]
        index -= len(self.fields)
        if 0 <= index < len(self.slots):
            slot = self.slots[index]
            target = self.value.GetTarget()
            data = lldb.SBData.CreateDataFromUInt32Array(
                target.GetByteOrder(), target.GetAddressByteSize(), [slot])
            return self.value.CreateValueFromData(
                f"live_slot[{slot}]", data, target.FindFirstType("uint32_t"))
        return None

    def get_child_index(self, name):
        for i, child in enumerate(self.fields):
            if child.GetName() == name:
                return i
        if name.startswith("live_slot[") and name.endswith("]"):
            try:
                index = self.slot_indices.get(int(name[10:-1]))
                if index is not None:
                    return len(self.fields) + index
            except ValueError:
                pass
        return -1


def __lldb_init_module(debugger, internal_dict):
    debugger.HandleCommand("type summary add -F dekker_lldb.id_summary DkId")
    debugger.HandleCommand("type summary add -F dekker_lldb.region_summary DkRegion")
    debugger.HandleCommand("type summary add -F dekker_lldb.slice_summary DkSliceRange")
    debugger.HandleCommand("type summary add -x -F dekker_lldb.tagged_summary '^Dk(Opt|Res)_.*'")
    debugger.HandleCommand("type synthetic add -l dekker_lldb.RegionSynthetic DkRegion")

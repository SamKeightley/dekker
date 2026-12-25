"""Debugger-independent formatting for Dekker runtime values."""

SLOT_MASK = 0x003FFFFF


def format_id(value):
    value = int(value) & 0xFFFFFFFF
    if value == 0:
        return "DK_ID_NONE"
    return f"Id(slot={value & SLOT_MASK}, epoch={value >> 22})"


def format_region(live, capacity, cols, high_water):
    return f"DkRegion(live={live}/{capacity}, cols={cols}, high_water_words={high_water})"


def format_slice_range(offset, length):
    return f"SliceRange[{offset}..{offset + length}] (len={length})"


def live_slots(words, capacity):
    """Yield live slot indices, excluding bits outside the plane's capacity."""
    for word_index, word in enumerate(words):
        word = int(word) & 0xFFFFFFFFFFFFFFFF
        while word:
            bit = word & -word
            slot = word_index * 64 + bit.bit_length() - 1
            if slot >= capacity:
                return
            yield slot
            word &= word - 1


def liveness_word_count(capacity, liveness_words, high_water):
    return max(0, min((capacity + 63) // 64, liveness_words, high_water))

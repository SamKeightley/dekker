# Dekker debugger visualizers

Part of #72 (R081). Compile generated C and the runtime with debug symbols
(`-g` on GCC/Clang, `/Zi` with MSVC) and disable optimizations where practical.
The debugger must retain typedef information to distinguish `DkId` from other
`uint32_t` values; otherwise cast explicitly to `DkId` in the debugger.

## GDB

In GDB, replace the path with your checkout:

```gdb
source /home/user/dekker/tools/debug/dekker_gdb.py
print my_id
print my_region
```

For automatic loading, add that `source` line to `~/.gdbinit`. On Windows:

```gdb
source D:/-dev/dekker/tools/debug/dekker_gdb.py
```

## LLDB (Linux / macOS)

```lldb
command script import /home/user/dekker/tools/debug/dekker_lldb.py
frame variable my_id my_region
```

For macOS, use the actual checkout path, for example
`command script import /Users/user/dekker/tools/debug/dekker_lldb.py`.
Add the appropriate import command to `~/.lldbinit` to load it automatically.
Keep `dekker_debug_core.py` beside the debugger scripts.

Both Python adapters show decoded live slot indices when expanding a plane.
They read at most `min(high_water_word, liveness_words, ceil(capacity/64))`
words, and stop if the liveness memory is unreadable. A large live plane may
therefore have many children. Other plane fields, including generation data,
remain available for inspection. `DkOpt_*` and `DkRes_*` show their active state;
GDB also exposes only the active payload. A successful `void` result has no
`ok` payload.

## Visual Studio and VS Code

In Visual Studio, add `D:\-dev\dekker\tools\debug\dekker.natvis` as an existing
item in the C++ project, or copy it to
`%USERPROFILE%\Documents\Visual Studio 2022\Visualizers\dekker.natvis`
(adjust the Visual Studio version). Restart debugging.

For VS Code's Microsoft C/C++ extension, set this in the existing launch
configuration (Windows `cppvsdbg`, or `cppdbg` with GDB/LLDB):

```json
"visualizerFile": "D:\\-dev\\dekker\\tools\\debug\\dekker.natvis"
```

On Linux/macOS, use for example:

```json
"visualizerFile": "${workspaceFolder}/tools/debug/dekker.natvis"
```

Natvis support varies by debugger and extension. Natvis uses the generated
`DkSliceRange` field names `Offset` and `Len`; the Python adapters also accept
lowercase `offset` and `len`. Inspect liveness words and generations through
their pointers when using Natvis.

Run the standalone checks from the repository root:

```sh
python3 -m unittest tools/debug/test_debug_printers.py
```

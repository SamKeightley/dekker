---
description: High-assurance C and C++ standards covering strict compiler warnings, clang-tidy, ASan/UBSan/TSan sanitizers, memory/UB kill-list, compiler hardening, and fuzzing.
---

# C / C++ Assurance Standards

## Deterministic Gates (Run Before Semantic Audit)
- **Strict Compilation:** Compile with `-Wall -Wextra -Werror` (or `/W4 /WX` on MSVC) and `-Wconversion -Wshadow` where feasible. On Windows when compiling portable C/C++ with Clang `-Werror` against MSVC UCRT, pass `-D_CRT_SECURE_NO_WARNINGS` if standard C library calls (`getenv`, `fopen`) trigger MSVC deprecation warnings, and configure MSVC/Windows SDK `PATH`/`INCLUDE`/`LIB` directly if sandboxed `vcvars64.bat` registry discovery stalls.
- **Static Analysis:** Run `clang-tidy` (enabling `bugprone-*`, `cert-*`, `clang-analyzer-*`, `cppcoreguidelines-*`) using `compile_commands.json`.
- **Sanitizer Matrix:** Run test suites under **ASan + UBSan** (`-fsanitize=address,undefined -fno-omit-frame-pointer`) and **TSan** (`-fsanitize=thread`) for concurrent code.
- **Release Hardening:** Enable `-fstack-protector-strong`, `-D_FORTIFY_SOURCE=2`, PIE, and full RELRO (or MSVC `/GS`, `/DYNAMICBASE`, `/NXCOMPAT`, `/guard:cf`).

## C / C++ Kill-List (CERT / MISRA-Aligned)
- **No raw owning pointers or manual lifetime juggling (C++):** Use RAII, `std::unique_ptr`, `std::vector`, `std::string_view`, and `std::span`; forbid bare `new`/`delete` in application logic.
- **Zero unbounded buffer/string APIs:** Forbid `gets`, `strcpy`, `strcat`, `sprintf`, `vsprintf`, `scanf("%s")`, and raw unchecked pointer arithmetic. Always pass explicit buffer capacities (`std::span`, `snprintf` with return-value checks).
- **Eliminate Undefined Behavior:** Check for signed integer overflow, shift-by-negative/width, null dereferences, strict-aliasing violations, uninitialized reads, and use-after-free/double-free (null or reset owning handles on release).
- **Explicit bounds & error checks:** Validate every external length/count before allocation (`size * count` overflow check) and check every syscall/library return code (never silently ignore `malloc`, `read`, `write`, or crypto API failures).
- **No format-string vulnerabilities:** Always pass a string literal as the format argument (`printf("%s", user_str)`, never `printf(user_str)`).

## Verification, Fitness Functions & Efficiency
- **Architectural Fitness Functions:** Enforce module boundaries with strict CMake `PRIVATE` vs. `PUBLIC` target visibility (`target_link_libraries`/`target_include_directories`) and `include-what-you-use` so internal headers cannot leak across components.
- **Mandatory Fuzzing for Parsers:** Build `libFuzzer` (`-fsanitize=fuzzer,address,undefined`) or `AFL++` targets for every parser or binary/network protocol handler.
- **Measure before optimizing:** Profile (`perf`, Tracy, Benchmark) before breaking abstractions or adding unsafe optimizations—never disable bounds checks or sanitizers in test builds to chase unmeasured speedups.

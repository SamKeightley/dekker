#!/usr/bin/env python3
"""Run focused conversion frontend, proof, and backend checks against dekker1."""

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[2]
compiler = Path(sys.argv[1]).resolve()


def run(*args):
    return subprocess.run([compiler, *map(str, args)], cwd=root, capture_output=True, text=True)


for fixture in ("conversion_check.dk",):
    result = run("check", root / "dekker1/tests" / fixture)
    assert result.returncode == 0, result.stdout + result.stderr

for fixture in ("conversion_bad_source.dk", "conversion_bad_target.dk"):
    result = run("check", root / "dekker1/tests" / fixture)
    assert result.returncode != 0 and "DIR errors:" in result.stdout, result.stdout + result.stderr

result = run("prove", root / "tests/conformance/prove_pass/conversion_widening.dk")
assert result.returncode == 0 and "Obligations proven: 1" in result.stdout, result.stdout + result.stderr
result = run("prove", root / "tests/conformance/prove_fail/conversion_narrowing.dk")
assert result.returncode != 0 and "Obligations failed: 1" in result.stdout, result.stdout + result.stderr
result = run("prove", root / "dekker1/tests/conversion_shadowed.dk")
assert result.returncode != 0 and "Obligations failed: 1" in result.stdout, result.stdout + result.stderr
result = run("prove", root / "dekker1/tests/conversion_float_unproven.dk")
assert result.returncode != 0 and "Obligations failed: 1" in result.stdout, result.stdout + result.stderr
fixture = root / "tests/conformance/run_output/numeric_conversions.dk"
with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    for mode in ("build-pe", "build-elf"):
        result = run(mode, fixture, tmp / "unsupported")
        assert result.returncode != 0 and "conversion lowering is not yet supported" in result.stdout, result.stdout + result.stderr

    cfile = tmp / "conversions.c"
    result = run("build", fixture, cfile)
    assert result.returncode == 0, result.stdout + result.stderr
    cc = os.environ.get("CC") or shutil.which("clang") or shutil.which("gcc")
    assert cc, "C compiler required"
    exe = tmp / ("conversions.exe" if os.name == "nt" else "conversions")
    subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    "-I", root / "poc", cfile, "-o", exe], check=True)
    result = subprocess.run([exe], capture_output=True, text=True)
    assert result.returncode == 0 and result.stdout == "Conversions OK\n", result.stdout + result.stderr

    targets = ("byte", "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64")
    source = ["namespace ConversionBackend;"]
    for index, target in enumerate(targets):
        for method in ("ClampTo", "TryTo", "ProvenTo"):
            result_type = target + ("?" if method == "TryTo" else "")
            source.append(f"{result_type} F{index}{method}(i64 x) {{ return x.{method}<{target}>(); }}")
    source += [
        "u8 Get() { return 12; }",
        "u8 Fail() { Assert(false); return 7; }",
        "u8 Test() { return Get().TryTo<u8>() ?? Fail(); }",
        "u8? Alias(i64 x) { return x.TryTo<byte>(); }",
        "byte? AliasBack(i64 x) { return x.TryTo<u8>(); }",
        "u8 Inferred(i64 x) { var value = x.TryTo<u8>(); return value ?? 5; }",
        "i64 Min() { return (-9223372036854775808).ClampTo<i64>(); }",
        "i64 Chain(i64 x) { return x" + ".ClampTo<i64>()" * 64 + "; }",
        "i32 Main() { Assert(Test() == 12); Assert(Inferred(8) == 8); return 0; }",
    ]
    source_file = tmp / "all_conversions.dk"
    source_file.write_text("\n".join(source) + "\n", encoding="utf-8")
    result = run("build", source_file, cfile)
    assert result.returncode == 0, result.stdout + result.stderr
    c = cfile.read_text(encoding="utf-8")
    assert c.count("typedef struct DkOpt_u8 {") == 1 and "DkOpt_byte" not in c
    assert "dk_coalesce_untyped" not in c and "INT64_MIN" in c
    test_body = c.split("dk_Test(void) {", 1)[1].split("}", 1)[0]
    assert test_body.count("dk_Get()") == 1 and ".is_some ?" in test_body
    assert len(c) < 200_000, "nested conversions must not grow exponentially"
    subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    "-I", root / "poc", cfile, "-o", exe], check=True)
    subprocess.run([exe], check=True)

    manifest = tmp / "dekker.toml"
    manifest.write_text(
        '[package]\nname = "conversions"\nversion = "0.1.0"\nedition = "2027"\n'
        'entry = "all_conversions.dk"\nmodules = ["all_conversions.dk"]\n',
        encoding="utf-8",
    )
    result = run("build-pkg", manifest, tmp / "package.c")
    assert result.returncode == 0, result.stdout + result.stderr
    subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    "-I", root / "poc", tmp / "package.c", "-o", exe], check=True)
    subprocess.run([exe], check=True)

    harness = tmp / "bounds.c"
    harness.write_text(
        '#define main dekker_generated_main\n#include "conversions.c"\n#undef main\n'
        'int main(void) {\n'
        '    if (dk_conv_TryTo_u64_d(0x1p64).is_some) return 1;\n'
        '    if (dk_conv_TryTo_i64_d(0x1p63).is_some) return 2;\n'
        '    if (dk_conv_TryTo_i64_d(-0x1p63).val != INT64_MIN) return 3;\n'
        '    if (dk_conv_TryTo_i32_d(NAN).is_some || dk_conv_TryTo_f64_d(INFINITY).is_some) return 4;\n'
        '    if (dk_conv_ClampTo_i64_d(-INFINITY) != INT64_MIN) return 5;\n'
        '    if (dk_conv_ClampTo_u64_d(INFINITY) != UINT64_MAX) return 6;\n'
        '    if (dk_conv_ClampTo_i32_d(NAN) != 0 || !isnan(dk_conv_ClampTo_f32_d(NAN))) return 7;\n'
        '    if (dk_conv_ProvenTo_u64_u(UINT64_MAX) != UINT64_MAX) return 8;\n'
        '    if (sizeof(unsigned long) == sizeof(uint64_t) && dk_convert_TryTo_i64((unsigned long)UINT64_MAX).is_some) return 9;\n'
        '    return 0;\n}\n',
        encoding="utf-8",
    )
    subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    "-I", root / "poc", harness, "-o", exe], check=True)
    subprocess.run([exe], check=True)
print("conversion frontend, proof, and backend checks passed")

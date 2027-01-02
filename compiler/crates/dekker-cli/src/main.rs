#![forbid(unsafe_code)]

//! `dekker0` — Stage 0 Bootstrap Compiler CLI for Dekker v0.2.0.
//! Written in 100% safe Rust (`#![forbid(unsafe_code)]`) with zero external crates.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dekker_c23::{emit_c23_with_options, emit_c_header, C23EmitOptions};
use dekker_dir::check::AGENT_BUILTINS;
use dekker_dir::dmeta::{
    decode_dmeta, emit_bcki_from_dmeta, encode_dmeta, render_dmeta_inspect, DmetaArtifact,
    DmetaDepLink, DMETA_MAGIC,
};
use dekker_dir::doc::{generate_docs, DocSourceModule};
use dekker_dir::fmt::format_source;
use dekker_dir::manifest::{load_package, resolve_manifest_path, DependencyProofRoot};
use dekker_dir::outline::{emit_bcki_outline, format_holes_json};
use dekker_dir::view::{heal_bck_source, render_module_style};
use dekker_dir::{
    emit_context_skeleton, lower_to_dir, ColumnAccess, CompressMode, DirModule, GuardMode,
    AGENT_POLICY_KEYS,
};
use dekker_front::ast::{Expr, FnBody, Module, Stmt, StmtId, SyntaxStyle};
use dekker_front::diag::{
    agent_diagnostic_help, dk_code_for_bck_alias, json_escape, Diagnostic, DiagnosticBag, Severity,
    Span,
};
use dekker_front::lexer::{lex, TokenKind, AGENT_KEYWORDS};
use dekker_front::parse_module_for_path;
use dekker_front::parser::parse_module;
use dekker_smt::concolic::{run_guided_fuzz, GuidedFuzzConfig};
use dekker_smt::{
    check_module_tier0_wire_bounds, compute_proof_merkle_roots,
    emit_verified_proofs_json_with_deps, enable_default_disk_cache, verify_module_with_mode,
    ProofStatus, SolverBackend, VerificationReport, VerifyMode,
};

const VERSION: &str = "dekker0 0.2.0 (Stage 0 Bootstrap, Edition 2027, #![forbid(unsafe_code)])";

const AGENT_TOKEN_LIMIT: usize = 2_500;

struct LoadedTarget {
    display_label: String,
    package_name: String,
    package_version: String,
    artifact_stem: String,
    single_source_file: Option<String>,
    module: Module,
    deps: Vec<DependencyProofRoot>,
    module_count: usize,
}

fn is_bck_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("bck"))
}

fn is_dekker_source_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dk") || e.eq_ignore_ascii_case("bck"))
}

fn load_target(input: &str, diags: &mut DiagnosticBag) -> Option<LoadedTarget> {
    let p = Path::new(input);
    if let Some(manifest_path) = resolve_manifest_path(p) {
        let pkg = load_package(&manifest_path, diags)?;
        let stem = sanitize_stem(&pkg.manifest.package.name);
        let mod_count = pkg.module_files.len();
        let pkg_ver = if pkg.manifest.package.version.is_empty() {
            "0.1.0".to_string()
        } else {
            pkg.manifest.package.version
        };
        return Some(LoadedTarget {
            display_label: manifest_path.display().to_string(),
            package_name: pkg.manifest.package.name,
            package_version: pkg_ver,
            artifact_stem: stem,
            single_source_file: None,
            module: pkg.merged_module,
            deps: pkg.dependency_proof_roots,
            module_count: mod_count,
        });
    }

    let source = read_source(input);
    let module = parse_module_for_path(p, &source, diags);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("dekker_app")
        .to_string();
    Some(LoadedTarget {
        display_label: input.to_string(),
        package_name: stem.clone(),
        package_version: "0.1.0".to_string(),
        artifact_stem: stem,
        single_source_file: Some(input.to_string()),
        module,
        deps: Vec::new(),
        module_count: 1,
    })
}

fn sanitize_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() {
        "dekker_pkg".to_string()
    } else {
        s
    }
}

fn main() {
    let builder = std::thread::Builder::new()
        .name("dekker0".to_string())
        .stack_size(16 * 1024 * 1024);
    match builder.spawn(run_cli) {
        Ok(handle) => {
            if let Err(payload) = handle.join() {
                std::panic::resume_unwind(payload);
            }
        }
        Err(_) => run_cli(),
    }
}

fn run_cli() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("{}", VERSION);
        return;
    }

    match args[0].as_str() {
        "check" => cmd_check(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "prove" => cmd_prove(&args[1..]),
        "fuzz" => cmd_fuzz(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "outline" => cmd_outline(&args[1..]),
        "view" => cmd_view(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        "fix" => cmd_fix(&args[1..]),
        "doc" => cmd_doc(&args[1..]),
        "context" => cmd_context(&args[1..]),
        "spec" => cmd_spec(&args[1..]),
        "--explain" | "explain" => cmd_explain(&args[1..]),
        other => {
            eprintln!("error: unknown subcommand `{}`\n", other);
            print_usage();
            process::exit(2);
        }
    }
}

fn print_usage() {
    println!("{}", VERSION);
    println!();
    println!("USAGE:");
    println!("    dekker0 check <file.dk|file.bck|dekker.toml|pkg_dir> [--perf] [--json] [--hole-json] [--agent-diag]");
    println!("    dekker0 build <file.dk|file.bck|dekker.toml|pkg_dir> [--emit=c23|c-lib|dmeta] [-o <out>] [--header <out.h>] [--proofs <dekker.proofs.json>] [--release] [--prove-elide] [--no-line] [--single-thread-deterministic]");
    println!("    dekker0 run <file.dk|file.bck|dekker.toml|pkg_dir> [--cc <clang|gcc|cl>] [--runtime-dir <path/to/poc>] [--build-dir <dir>] [--release] [--prove-elide] [--no-line] [--single-thread-deterministic] [-- <program_args...>]");
    println!("    dekker0 prove <file.dk|file.bck|dekker.toml|pkg_dir> [--json] [--emit-smt <dir>] [--solver=auto|builtin|z3] [--mode=dev|release]");
    println!("    dekker0 fuzz --guided <file.dk|file.bck|dekker.toml|pkg_dir> [--seeds <N>] [--seed <u64>] [--fn <name>] [--json]");
    println!("    dekker0 fmt <file.dk|file.bck|dekker.toml|pkg_dir>... [--check] [--stdout] [--heal] [--convert=classic|clean [--write]]");
    println!("    dekker0 outline <file.dk|file.bck|file.dmeta|dekker.toml|pkg_dir>");
    println!("    dekker0 view <file.dk|file.bck|dekker.toml|pkg_dir> --style=classic|clean|--c-style|--bck-style");
    println!("    dekker0 inspect <file.dk|file.bck|file.dmeta|dekker.toml|pkg_dir> [--layout] [--effects] [--json]");
    println!("    dekker0 fix <file.dk> [--apply]");
    println!("        Concurrent-edit detection during apply is best effort, not atomic.");
    println!(
        "    dekker0 doc <file.dk|file.bck|dekker.toml|pkg_dir> [--format=html|md] [-o <out_dir_or_file>]"
    );
    println!("    dekker0 context <file.dk|file.bck|dekker.toml|pkg_dir>");
    println!("    dekker0 spec --agent [--write [path] | --check [path]]");
    println!("    dekker0 --explain <CODE>  (or: dekker0 explain <CODE>)");
}

struct Explanation {
    summary: &'static str,
    why: &'static str,
    failing: &'static str,
    fixed: &'static str,
}

fn explain(code: &str) -> Option<String> {
    let upper = code.to_ascii_uppercase();
    let code = dk_code_for_bck_alias(&upper).unwrap_or(&upper);
    let detail = explanation_detail(code)?;
    let help = agent_diagnostic_help(code);
    let mut out = format!("{code}: {}\n\nWhy: {}\n", detail.summary, detail.why);
    if let Some(help) = help {
        writeln!(out, "\nGuidance: {help}").unwrap();
    }
    write!(
        out,
        "\nFailing example:\n{}\n\nFixed example:\n{}\n",
        detail.failing, detail.fixed
    )
    .unwrap();
    Some(out)
}

fn cmd_explain(args: &[String]) {
    if args.len() != 1 {
        eprintln!("error: explain requires exactly one diagnostic code; use `dekker0 spec --agent` to inspect known codes");
        process::exit(2);
    }
    match explain(&args[0]) {
        Some(text) => print!("{text}"),
        None => {
            eprintln!(
                "error: unknown diagnostic code `{}`; inspect known codes with `dekker0 spec --agent` and the diagnostic index in docs/reference/diagnostics.md",
                args[0]
            );
            process::exit(2);
        }
    }
}

fn explanation_detail(code: &str) -> Option<Explanation> {
    let (summary, why, failing, fixed) = match code {
        "DK-E001" => ("A block comment is not closed.", "Comment boundaries must be explicit so the rest of the file can be parsed.", "/* explanation", "/* explanation */"),
        "DK-E002" => ("A string literal is not closed.", "A closing quote separates text from the following program.", "void F() { str s = \"hello; }", "void F() { str s = \"hello\"; }"),
        "DK-E003" => ("The source contains an unrecognized character.", "Every character must have a defined lexical meaning.", "void F() { @ }", "void F() { return; }"),
        "DK-E010" => ("Top-level declarations are out of order.", "Canonical file anatomy makes modules predictable to read and process.", "namespace Demo;\nvoid F() { }\nstruct S { u32 X; }", "namespace Demo;\nstruct S { u32 X; }\nvoid F() { }"),
        "DK-E012" => ("A local or parameter is not camelCase.", "Consistent naming distinguishes local bindings from types and members.", "void F(u32 BadParam) { u32 bad_name = BadParam; }", "void F(u32 goodParam) { u32 goodName = goodParam; }"),
        "DK-E100" => ("A required token is missing or unexpected.", "Explicit delimiters make the grammar unambiguous.", "namespace Demo", "namespace Demo;"),
        "DK-E101" => ("An identifier was expected.", "Declarations and qualified names need an explicit name.", "namespace ;", "namespace Demo;"),
        "DK-E102" => ("An attribute other than ModulePolicy precedes the namespace.", "Only the module policy belongs before the namespace header.", "[Hot]\nnamespace Demo;\nvoid F() { }", "namespace Demo;\n[Hot]\nvoid F() { }"),
        "DK-E103" => ("The module has no namespace header.", "A namespace gives each module an explicit identity.", "void F() { }", "namespace Demo;\nvoid F() { }"),
        "DK-E104" => ("A top-level token does not begin a declaration.", "Module contents must follow the declaration grammar.", "namespace Demo;\n42;", "namespace Demo;\nvoid F() { }"),
        "DK-E105" => ("A variant declaration must declare a region.", "Variant cases belong to a typed region.", "variant Choices[8] { case One { u32 X; } }", "variant region Choices[8] { case One { u32 X; } }"),
        "DK-E108" => ("An enum discriminant is not a valid integer.", "Enum values must be representable integer constants.", "enum Color { Red = \"red\" }", "enum Color { Red = 0 }"),
        "DK-E110" => ("A region capacity is invalid.", "A region needs a positive capacity that fits in u32.", "region Items[0] { u32 X; }", "region Items[8] { u32 X; }"),
        "DK-E112" => ("A case appears in an ordinary region.", "Only variant regions have tagged cases.", "region Items[8] { case One { u32 X; } }", "variant region Items[8] { case One { u32 X; } }"),
        "DK-E120" => ("A claim is missing its string description.", "A named claim makes the proof obligation understandable.", "void F() { }\nclaim { verify static_proof(F); }", "void F() { }\nclaim \"F is safe\" { verify static_proof(F); }"),
        "DK-E121" => ("A claim contains something other than a verify statement.", "Claims consist of explicit proof obligations.", "void F() { }\nclaim \"example\" { return; }", "void F() { }\nclaim \"example\" { verify static_proof(F); }"),
        "DK-E130" => ("A parallel construct lacks a block or foreach.", "Parallel work must have an explicit scope.", "void Run() { }\nvoid F() { parallel Run(); }", "void Run() { }\nvoid F() { parallel { Run(); } }"),
        "DK-E131" => ("A control-flow body is missing braces.", "Explicit blocks prevent ambiguity about which statements are conditional.", "void F(bool x) { if (x) return; }", "void F(bool x) { if (x) { return; } }"),
        "DK-E132" => ("A switch arm is missing case or default.", "Every branch needs an explicit matching condition.", "void F(u32 x) { switch (x) { 0: { return; } } }", "void F(u32 x) { switch (x) { case 0: { return; } default: { return; } } }"),
        "DK-E140" => ("An expression was expected.", "An operator or initializer must have an operand.", "void F() { u32 x = ; }", "void F() { u32 x = 0; }"),
        "DK-E141" => ("A query stage name is missing.", "A pipeline must identify the operation to perform.", "region Accounts[64] { u64 Balance; }\nu64 Total(in Accounts a) { return query(a) |> ; }", "region Accounts[64] { u64 Balance; }\nu64 Total(in Accounts a) { return query(a) |> sum(e => e.Balance) ?? 0; }"),
        "DK-E142" => ("An is-pattern is not recognized.", "Optional and result values must be matched with an explicit supported pattern.", "void F(u32? value) { if (value is present) { } }", "void F(u32? value) { if (value is some var x) { } }"),
        "DK-E145" => ("Mixed operators need parentheses.", "Explicit grouping makes evaluation order clear.", "bool F(bool a, bool b, bool c) { return a && b || c; }", "bool F(bool a, bool b, bool c) { return (a && b) || c; }"),
        "DK-E150" => ("Bare `=` is forbidden in Clean C-Brace (`.bck`) syntax (`E_BARE_EQ`).", "Clean C-Brace separates binding (`:=`), mutation (`<-`), and equality (`==`) into distinct tokens so assignment can never be confused with comparison.", "@profile(systems)\nmodule demo exports [bad]\nfn bad() {\n    let x := 1\n    x = 2\n}", "@profile(systems)\nmodule demo exports [good]\nfn good() {\n    let x : mut i64 := 1\n    x <- 2\n}"),
        "DK-E151" => ("Semicolons `;` are forbidden in Clean C-Brace (`.bck`) syntax (`E_SEMICOLON`).", "Statements in `.bck` modules are terminated deterministically by newlines under strict `k=1` `LL(1)` rules, eliminating redundant punctuation.", "@profile(systems)\nmodule demo exports [bad]\nfn bad() {\n    let x := 1;\n}", "@profile(systems)\nmodule demo exports [good]\nfn good() {\n    let x := 1\n}"),
        "DK-E152" => ("Angle-bracket generics `T<Arg>` are forbidden in Clean C-Brace (`.bck`) syntax (`E_ANGLE_GENERIC`).", "Square brackets `T[Arg]` keep type application unambiguous with `<` and `>` comparison operators under single-token `LL(1)` lookahead.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(xs : Slice<u8>) -> usize {\n    return xs.len\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(xs : Slice[u8]) -> usize {\n    return xs.len\n}"),
        "DK-E153" => ("Chained comparison operators such as `a < b < c` are rejected (`E_CHAINED_CMP`).", "Comparison operators are non-associative in Clean C-Brace so expressions cannot silently compare a boolean result or rely on Python-style chaining.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(a : i64, b : i64, c : i64) -> bool {\n    return a < b < c\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(a : i64, b : i64, c : i64) -> bool {\n    return (a < b) and (b < c)\n}"),
        "DK-E154" => ("C-style prefix type declarations are rejected in Clean C-Brace (`.bck`) syntax (`E_PREFIX_TYPE`).", "Keyword-led declarations with postfix types (`let x : T := ...`, `fn f(x : T) -> R`) let a `k=1` `LL(1)` parser recognize every statement and declaration from its first token.", "@profile(systems)\nmodule demo exports [bad]\nu32 bad(u32 x) {\n    return x\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(x : u32) -> u32 {\n    return x\n}"),
        "DK-E155" => ("A `must` guard is missing its required `else` diverging branch (`E_MUST_ELSE`).", "Every `must <cond>` precondition guard must specify an explicit `else fail ...`, `else return ...`, or diverging `else { ... }` path instead of implicitly trapping.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(n : usize) {\n    must n > 0\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(n : usize) {\n    must n > 0 else return\n}"),
        "DK-E156" => ("An `@attribute` name or argument in Clean C-Brace (`.bck`) is unrecognized (`E_UNKNOWN_ATTR`).", "Attributes control execution profiles, interrupt stack budgets, scratch limits, and ABI evolution, so unknown `@attribute` spellings fail closed instead of being ignored.", "@profile(systems)\nmodule demo exports [bad]\n@inline_always\nfn bad() {\n    return\n}", "@profile(systems)\nmodule demo exports [good]\n@hot\nfn good() {\n    return\n}"),
        "DK-E157" => ("A local binding shadows an existing parameter or outer local in the same function (`E_SHADOW`).", "Forbidding intra-function variable shadowing prevents accidental capture of stale values and keeps agent-generated edits unambiguous.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(x : i64) -> i64 {\n    let x := x + 1\n    return x\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(x : i64) -> i64 {\n    let next := x + 1\n    return next\n}"),
        "DK-E211" => ("A top-level declaration has a duplicate name.", "Each declaration must resolve to one definition.", "struct Item { u32 X; }\nstruct Item { u32 Y; }", "struct Item { u32 X; }\nstruct Other { u32 Y; }"),
        "DK-E212" => ("A columns schema name is duplicated.", "An include must resolve to a single schema.", "columns Data { u32 X; }\ncolumns Data { u32 Y; }", "columns Data { u32 X; }\ncolumns More { u32 Y; }"),
        "DK-E213" => ("An included columns schema is unknown.", "Region layout must be derived from declared schemas.", "region Items[8] { include Data; }", "columns Data { u32 X; }\nregion Items[8] { include Data; }"),
        "DK-E214" => ("A region has a duplicate column.", "Silent column shadowing would make the layout ambiguous.", "region Items[8] { u32 X; u32 X; }", "region Items[8] { u32 X; u32 Y; }"),
        "DK-E215" => ("A shared variant column has conflicting types.", "A shared column must have one consistent representation across cases.", "variant region V[8] { case A { u32 X; } case B { bool X; } }", "variant region V[8] { case A { u32 X; } case B { u32 X; } }"),
        "DK-E216" => ("A variant region has no cases.", "A tagged region needs at least one possible variant.", "variant region V[8] { }", "variant region V[8] { case A { u32 X; } }"),
        "DK-E217" => ("A variant case name is duplicated.", "Each tag must identify one case.", "variant region V[8] { case A { u32 X; } case A { u32 Y; } }", "variant region V[8] { case A { u32 X; } case B { u32 Y; } }"),
        "DK-E220" => ("An implement block names an unknown interface.", "Implementations must conform to a declared interface.", "region R[8] { u32 X; }\nimplement Resettable for R { }", "interface Resettable { }\nregion R[8] { u32 X; }\nimplement Resettable for R { }"),
        "DK-E230" => ("A using dependency could not be resolved.", "Package modules must form a resolvable import graph.", "// only Demo.Main is in the package\nnamespace Demo.Main;\nusing Demo.Missing;", "// only Demo.Main is in the package\nnamespace Demo.Main;"),
        "DK-E231" => ("Modules have a circular using dependency.", "Package modules must form an acyclic import graph.", "// a.dk\nnamespace Demo.A;\nusing Demo.B;\n// b.dk\nnamespace Demo.B;\nusing Demo.A;", "// a.dk\nnamespace Demo.A;\nusing Demo.B;\n// b.dk\nnamespace Demo.B;"),
        "DK-E301" => ("A type name is unknown.", "Types must be declared or imported before they can be checked.", "void F(Missing x) { }", "void F(u32 x) { }"),
        "DK-E302" => ("A name is unknown.", "Names must resolve to declared bindings or functions.", "i32 F() { return missing; }", "i32 F() { i32 value = 0; return value; }"),
        "DK-E303" => ("A value has the wrong type.", "Dekker checks that values match their declared or expected type.", "void F() { u64 x = \"hello\"; }", "void F() { u64 x = 0; }"),
        "DK-E304" => ("A function was called with the wrong number of arguments.", "Calls must match the declared signature.", "void F(i32 a, i32 b) { }\nvoid G() { F(1); }", "void F(i32 a, i32 b) { }\nvoid G() { F(1, 2); }"),
        "DK-E305" => ("A function may finish without returning its declared value.", "Every path through a value-returning function must produce a value.", "i32 F() { }", "i32 F() { return 0; }"),
        "DK-E306" => ("Code writes through a read-only in binding.", "An in binding promises that the region is not modified.", "region R[8] { u32 X; }\nvoid F(in R r) { foreach (var e in r) { e.X = 1; } }", "region R[8] { u32 X; }\nvoid F(R r) { foreach (var e in r) { e.X = 1; } }"),
        "DK-E307" => ("An implementation does not match its interface.", "Callers must be able to rely on every declared method signature.", "interface Resettable { u32 ResetFlags(); }\nregion R[8] { u32 X; }\nimplement Resettable for R { }", "interface Resettable { u32 ResetFlags(); }\nregion R[8] { u32 X; }\nimplement Resettable for R { u32 ResetFlags() { return 0; } }"),
        "DK-E308" => ("The receiver has no such member.", "Field and method accesses must match the receiver's declared shape.", "region R[8] { u32 X; }\nvoid F(R r) { foreach (var e in r) { e.Missing = 1; } }", "region R[8] { u32 X; }\nvoid F(R r) { foreach (var e in r) { e.X = 1; } }"),
        "DK-E309" => ("A loop jump is outside a loop.", "break and continue need an enclosing loop target.", "void F() { break; }", "void F() { while (true) { break; } }"),
        "DK-E311" => ("A `Span<T>` or `ReadOnlySpan<T>` escapes its backing owner's lexical scope.", "Spans are non-escaping stack views (`Law 4`); they cannot be returned, stored in structs/columns/consts, assigned to outer scopes, or used after owner invalidation.", "ReadOnlySpan<u8> Bad(in Arena buf) { return buf.AsReadOnlyBytes(); }", "u32 Good(in Arena buf) { ReadOnlySpan<u8> view = buf.AsReadOnlyBytes(); return view.Len; }"),
        "DK-E312" => ("Physical unit dimensions do not match or are invalid.", "Dimensional exponent algebra checks physical units statically at zero runtime cost.", "unit m;\nunit s;\nf32<m> Bad(f32<m> d, f32<s> t) { return d + t; }", "unit m;\nunit s;\nunit mps = m / s;\nf32<mps> Good(f32<m> d, f32<s> t) { return d / t; }"),
        "DK-E313" => ("A cross-module symbol is private or ambiguous.", "Declarations are module-private by default; mark cross-module exports `pub` and qualify ambiguous imports as `Mod.Symbol`.", "// Demo.Lib\nnamespace Demo.Lib;\nu32 Secret() { return 1; }\n// Demo.App\nnamespace Demo.App;\nusing Demo.Lib;\nvoid Main() { Print(Lib.Secret()); }", "// Demo.Lib\nnamespace Demo.Lib;\npub u32 PublicVal() { return 1; }\n// Demo.App\nnamespace Demo.App;\nusing Demo.Lib;\nvoid Main() { Print(Lib.PublicVal()); }"),
        "DK-E314" => ("A `wire struct` layout, attribute, or codec call is invalid.", "`wire struct` requires `[Endian(Big | Little)]`, zero implicit padding (or `[Packed]`), and strictly pointer-free fixed-width fields.", "wire struct Bad {\n    u8 Tag;\n    u32 Len;\n}", "[Endian(Big), Packed]\nwire struct Good {\n    u8 Tag;\n    u32 Len;\n}"),
        "DK-E315" => ("An affine handle or region is used after being moved or released.", "Affine `OwnedId<R>`, `OwnedRegion`, and `[PageFlip]` slabs transfer ownership on `move`/`Release`/`PageFlip` and cannot be read or moved again afterward.", "region Items[8] { u64 Value; }\nu64 Bad(Items r) { var id = r.AcquireOwned(); r.Release(move id); return r.Get(id)?.Value ?? 0; }", "region Items[8] { u64 Value; }\nu64 Good(Items r) { var id = r.AcquireOwned(); u64 val = r.Get(id)?.Value ?? 0; r.Release(move id); return val; }"),
        "DK-E316" => ("An affine handle or region is dropped without being consumed.", "Every `OwnedId<R>` must be released via `r.Release(move id)` or moved, and every `OwnedRegion` must be consumed via `Drop()`, `move`, or `using var` before scope exit.", "region Items[8] { u64 Value; }\nvoid Bad(Items r) { var id = r.AcquireOwned(); }", "region Items[8] { u64 Value; }\nvoid Good(Items r) { var id = r.AcquireOwned(); r.Release(move id); }"),
        "DK-E317" => ("A protocol declaration, state transition, or affine handle lifecycle is invalid.", "Affine typestate protocols statically guarantee every `OwnedId<Region, Proto.State>` follows legal state transitions and is consumed exactly once without leaks.", "protocol Door { [Initial] state Open { on Close -> Closed; } [Terminal] state Closed; }\nregion Doors[4] { u32 Id; }\n[Transition(Door.Close)]\nvoid Shut(Doors d, move OwnedId<Doors, Door.Open> h) { d.Destroy(h); }\nvoid Bad(Doors d) { OwnedId<Doors, Door.Open> h = d.Spawn(); }", "protocol Door { [Initial] state Open { on Close -> Closed; } [Terminal] state Closed; }\nregion Doors[4] { u32 Id; }\n[Transition(Door.Close)]\nvoid Shut(Doors d, move OwnedId<Doors, Door.Open> h) { d.Destroy(h); }\nvoid Good(Doors d) { OwnedId<Doors, Door.Open> h = d.Spawn(); Shut(d, h); }"),
        "DK-E318" => ("A handle is not statically proven live for direct region indexing.", "Direct indexing `r[id].Col` elides runtime epoch checks, so `id` must be a `ProvenId<R>` or validated in a destroy-free (`S-`-free) scope (or on a `[Monotonic]` region).", "region Items[8] { u64 Value; }\nu64 Read(in Items items, Id<Items> id) { return items[id].Value; }", "region Items[8] { u64 Value; }\nu64 Read(in Items items, Id<Items> id) { with (var e = items.Get(id)) { return e.Value; } return 0; }"),
        "DK-E319" => ("A `[Frame]` handle escapes its frame lifetime or `[Frame]` is misused.", "`[Frame]` slabs reset all slots in one instruction on `FlipFrame()`, so handles cannot outlive `FlipFrame()`, be stored in structs or non-frame columns, or combine with `Destroy`/`[Monotonic]`.", "[Frame]\nregion Scratch[64] { u64 Value; }\nu64 Bad(Scratch s) { var h = s.Spawn(); s.FlipFrame(); return s.Get(h)?.Value ?? 0; }", "[Frame]\nregion Scratch[64] { u64 Value; }\nu64 Compute(Scratch s) { var h = s.Spawn(); with (var e = s.Get(h)) { e.Value = 7; } u64 v = s.Get(h)?.Value ?? 0; s.FlipFrame(); return v; }"),
        "DK-E320" => ("A switch is not exhaustive.", "Every possible tag needs a branch so no case is silently missed.", "enum Color { Red, Blue }\nvoid F(Color c) { switch (c) { case Color.Red: { return; } } }", "enum Color { Red, Blue }\nvoid F(Color c) { switch (c) { case Color.Red: { return; } default: { return; } } }"),
        "DK-E321" => ("A temporal phase ordering or lifecycle rule was violated.", "Regions bound to a `phase` stage cannot be mutated after `Freeze()`/`AdvancePhase()`, cannot be accessed after `Reclaim()`, and cross-phase references must obey declared phase order.", "phase Build { Parse -> Emit; }\nregion Ast[64] in Build.Parse { u64 Kind; }\nvoid Bad(Ast a) { a.Freeze(); foreach (var e in a) { e.Kind = 2; } }", "phase Build { Parse -> Emit; }\nregion Ast[64] in Build.Parse { u64 Kind; }\nu64 Good(Ast a) { foreach (var e in a) { e.Kind = 2; } a.Freeze(); return a.Sum(Kind); }"),
        "DK-E322" => ("A column layout, bit-packing, compression, or bit-fusion attribute is invalid.", "`[PackedBits(W)]` requires an integer width in `1..=64` within the column's backing type, `[Compressed]` applies to integer columns, and `[FuseBits(Group)]` bit widths must sum to at most 64 bits.", "region Items[64] { [PackedBits(65)] u64 Code; }", "region Items[64] { [PackedBits(10)] u16 Code; }"),
        "DK-E323" => ("A `migrate region` schema evolution declaration is incomplete or invalid.", "`migrate region Old -> New` requires `[Persistent]` source and target regions and must account for every source and target physical column exactly once with type-compatible clauses.", "[Persistent]\nregion Old[64] { u64 Balance; u32 Tier; }\n[Persistent]\nregion New[64] { u64 Balance; }\nmigrate region Old -> New { keep Balance; }", "[Persistent]\nregion Old[64] { u64 Balance; u32 Tier; }\n[Persistent]\nregion New[64] { u64 Balance; }\nmigrate region Old -> New { keep Balance; drop Tier; }"),
        "DK-E324" => ("Silicon, storage, or isolation attributes conflict with module policy or column types.", "`[HardenedGuard]` conflicts with `Deterministic = true`, `[Persistent]`/`[SharedMem]`/`[SharedCap]` require pointer-free columns and permitted capabilities, and `[Tcm]` requires `[Static]`.", "[ModulePolicy(Deterministic = true)]\nnamespace Example;\n[HardenedGuard]\nregion Items[64] { u64 Value; }", "[ModulePolicy(Deterministic = true)]\nnamespace Example;\n[DeterministicAddr]\nregion Items[64] { u64 Value; }"),
        "DK-E325" => ("An AutoDiff `[Diff]`, tensor `[Shape]`/`einsum`, CRDT `[Replicated]`/`lattice`, or multi-region `query |>` contract is invalid.", "`[Diff]` requires physical `f32`/`f64` columns and differentiable kernels, `[Shape]` dimensions must multiply to region capacity, `lattice(...)` columns require `[Replicated]` regions, and multi-region `query |>` stages must target valid regions and predicates.", "region Items[64] { lattice(Max) u64 Score; }", "[Replicated]\nregion Items[64] { lattice(Max) u64 Score; }"),
        "DK-E326" => ("A typed contract (`requires`/`ensures`/`invariant`/`decreases`) or `ghost` non-interference rule was violated.", "`requires`/`ensures`/`invariant` clauses must be pure `bool` expressions, `decreases(...)` clauses must be integer-valued, `result`/`old(...)`/`ok` are valid only inside `ensures`, and `ghost` declarations cannot influence runtime control flow or mutate runtime state.", "u64 Bad(u64 x) requires(x + 1) { return x; }", "u64 Good(u64 x) requires(x > 0) { return x; }"),
        "DK-E328" => ("An unforgeable handle was forged from or coerced to an integer, or used in arithmetic.", "Handles (`Id<R>`, `ProvenId<R>`, `OwnedId<R>`) carry region and generation identity and can only be obtained from region operations (`Spawn`, `TrySpawn`, `AcquireOwned`); use `Id<R>?` with `none` for an absent handle instead of integer literals or arithmetic.", "region Items[8] { u64 Value; }\nvoid Bad() { Id<Items> forged = 42; }", "region Items[8] { u64 Value; }\nvoid Good() { Id<Items>? empty = none; }"),
        "DK-E329" => ("A `schema` declaration contains a direct recursive value cycle (`E_CYCLE_SCHEMA`).", "Flat inline value schemas require statically bounded size; recursive graph and list structures must allocate nodes in a branded `topology` pool and link them via `Link[T @G]?`.", "@profile(systems)\nmodule demo exports [Node]\nschema Node {\n    next : Node?\n}", "@profile(systems)\nmodule demo exports [Node]\nschema Node[@G] {\n    next : Link[Node @G]?\n}"),
        "DK-E330" => ("A generational `Link[T @G]` or `topology[T] @G` brand `@G` does not match (`E_BRAND`).", "Rank-2 `@G` pool brands tie every `Link[T @G]` statically to its owning `topology[T] @G` instance so links from one pool can never index another pool.", "@profile(systems)\nmodule demo exports [Node, bad]\nschema Node[@G] { id : u32 }\nfn bad[@G1, @G2](pool : mut topology[Node] @G1, id : Link[Node @G2]) -> u32 {\n    return id ~> id\n}", "@profile(systems)\nmodule demo exports [Node, good]\nschema Node[@G] { id : u32 }\nfn good[@G](pool : mut topology[Node] @G, id : Link[Node @G]) -> u32 {\n    return id ~> id\n}"),
        "DK-E331" => ("A generational `Link[T @G]` may be stale at `~>` dereference after pool removal (`E_STALE_LINK`).", "Direct `link ~> field` access requires an active unmutated pool proof; after `remove` or across unproven boundaries, re-validate liveness via `pool.get(link)`.", "@profile(systems)\nmodule demo exports [Node, bad]\nschema Node[@G] { id : u32 }\nfn bad[@G](pool : mut topology[Node] @G, n : Link[Node @G]) -> u32 {\n    pool.remove(n)\n    return n ~> id\n}", "@profile(systems)\nmodule demo exports [Node, good]\nschema Node[@G] { id : u32 }\nfn good[@G](pool : mut topology[Node] @G, n : Link[Node @G]) -> u32 {\n    let v := n ~> id\n    pool.remove(n)\n    return v\n}"),
        "DK-E332" => ("A symbol listed in `module ... exports [...]` is not declared in the module (`E_EXPORT_MISSING`).", "The module header's `exports [...]` list is the authoritative public contract, so every exported name must correspond to an actual declaration in the file.", "@profile(systems)\nmodule demo exports [missing]\nfn present() {\n    return\n}", "@profile(systems)\nmodule demo exports [present]\nfn present() {\n    return\n}"),
        "DK-E333" => ("Private or unprojected `schema` fields cannot be accessed directly across module boundaries (`E_OPAQUE_FIELD`).", "Exported schemas encapsulate physical layout across modules unless fields are explicitly exposed through a projected `schema View := Base pick [...]` lens.", "@profile(systems)\nmodule app exports [read_id]\nimport auth.user\nfn read_id(u : User) -> u64 {\n    return u.internal_hash\n}", "@profile(systems)\nmodule auth.user exports [User, PublicUser]\nschema User { id : u64, internal_hash : u64 }\nschema PublicUser := User pick [id]"),
        "DK-E334" => ("A typed synthesis hole `??` remains in the program (`E_HOLE`).", "Typed holes `??` allow `dekker0 check --hole-json` and `dekker0 outline` to report expected types, capabilities, and in-scope locals to coding agents, but fail closed before compilation.", "@profile(systems)\nmodule demo exports [add_one]\nfn add_one(x : u64) -> u64 {\n    return ??\n}", "@profile(systems)\nmodule demo exports [add_one]\nfn add_one(x : u64) -> u64 {\n    return x + 1\n}"),
        "DK-E335" => ("A fallible `T ! E` result is discarded without being handled or propagated (`E_UNUSED_RESULT`).", "Every fallible operation returning `T ! E` must be propagated with `?` or `?>`, matched explicitly, or bound so errors can never be silently ignored.", "@profile(systems)\nmodule demo exports [IoErr, load, bad]\nvariant IoErr { Failed }\nfn load() -> usize ! IoErr { return 1 }\nfn bad() -> usize ! IoErr {\n    load()\n    return 0\n}", "@profile(systems)\nmodule demo exports [IoErr, load, good]\nvariant IoErr { Failed }\nfn load() -> usize ! IoErr { return 1 }\nfn good() -> usize ! IoErr {\n    let n := load()?\n    return n\n}"),
        "DK-E336" => ("A non-unit expression result is discarded without explicit binding (`E_UNUSED_VALUE`).", "Discarding a computed pure or resource-bearing value usually indicates a missing assignment, return, or state update.", "@profile(systems)\nmodule demo exports [compute, bad]\nfn compute(x : u64) -> u64 { return x + 1 }\nfn bad(x : u64) {\n    compute(x)\n}", "@profile(systems)\nmodule demo exports [compute, good]\nfn compute(x : u64) -> u64 { return x + 1 }\nfn good(x : u64) -> u64 {\n    return compute(x)\n}"),
        "DK-E337" => ("A `fail` payload or `?` / `?>` propagation error type is incompatible with the enclosing function (`E_ERROR_MISMATCH`).", "Typed error channels (`T ! E`) require every `fail` branch and `?` propagation site to produce an error covered by the enclosing function's `! E` signature.", "@profile(systems)\nmodule demo exports [ErrA, ErrB, step, bad]\nvariant ErrA { A }\nvariant ErrB { B }\nfn step() -> u32 ! ErrA { fail A }\nfn bad() -> u32 ! ErrB {\n    return step()?\n}", "@profile(systems)\nmodule demo exports [ErrA, step, good]\nvariant ErrA { A }\nfn step() -> u32 ! ErrA { fail A }\nfn good() -> u32 ! ErrA {\n    return step()?\n}"),
        "DK-E338" => ("A language feature or declaration violates the active `@profile(...)` tier (`E_PROFILE`).", "Execution profiles (`freestanding`, `systems`, `app`, `script`) enforce strict capability, runtime, and entry-point rules tailored to their deployment target.", "@profile(freestanding)\nfn main(log_file : ReadFile) -> usize ! IoErr using [Console] {\n    return 0\n}", "@profile(script)\nfn main(log_file : ReadFile) -> usize ! IoErr using [Console] {\n    return 0\n}"),
        "DK-E339" => ("Growable or dynamic allocation is forbidden inside an `@isr(...)` interrupt handler (`E_ISR_ALLOC`).", "Interrupt service routines execute with bounded latency and cannot invoke page allocators or growable collections; pass pre-allocated rings or fixed slabs instead.", "@profile(freestanding)\nmodule demo exports [irq]\n@isr(@vector 1, @max_stack 128)\nfn irq() {\n    let xs := columnar_new[u8]()\n}", "@profile(freestanding)\nmodule demo exports [irq]\n@isr(@vector 1, @max_stack 128)\nfn irq(rx_ring : mut SpscRing[u8, 256]) {\n    must rx_ring.try_push(0) else return\n}"),
        "DK-E340" => ("An `@isr` handler's static call-tree stack frame exceeds its `@max_stack` byte budget (`E_ISR_STACK`).", "Bare-metal interrupt handlers run on small fixed interrupt stacks, so `@isr(@vector V, @max_stack B)` statically bounds worst-case stack usage and rejects recursion or oversized locals.", "@profile(freestanding)\nmodule demo exports [irq]\n@isr(@vector 1, @max_stack 8)\nfn irq() {\n    let a : u64 := 1\n    let b : u64 := 2\n}", "@profile(freestanding)\nmodule demo exports [irq]\n@isr(@vector 1, @max_stack 128)\nfn irq() {\n    let a : u64 := 1\n    let b : u64 := 2\n}"),
        "DK-E341" => ("Scoped scratch allocation exceeds `@max_scratch` (`E_SCRATCH_BUDGET`) or a Tier-0 static slice/wire bound is provably violated.", "Functions annotated with `@max_scratch(Bytes)` bound transient scratch memory across their scope and callees, and `dekker0 check` Tier-0 local `QF_LIA`/Octagon analysis rejects statically out-of-bounds `Span`/`Slice` and wire-reader offsets.", "@profile(systems)\nmodule demo exports [work]\n@max_scratch(64)\nfn work() {\n    let buf := scratch_alloc(256)\n}", "@profile(systems)\nmodule demo exports [work]\n@max_scratch(256)\nfn work() {\n    let buf := scratch_alloc(256)\n}"),
        "DK-E501" => ("Parallel steps have conflicting region effects.", "Concurrent reads and writes to the same column can race.", "region Drones[64] { f32 PosX; }\nvoid WritePos(Drones d) { foreach (var e in d) { e.PosX += 1.0f; } }\nvoid ReadPos(in Drones d) { foreach (var e in d) { var x = e.PosX; } }\nvoid F(Drones d) { parallel { WritePos(d); ReadPos(d); } }", "region Drones[64] { f32 PosX; }\nvoid WritePos(Drones d) { foreach (var e in d) { e.PosX += 1.0f; } }\nvoid ReadPos(in Drones d) { foreach (var e in d) { var x = e.PosX; } }\nvoid F(Drones d) { WritePos(d); ReadPos(d); }"),
        "DK-E502" => ("Aliased region arguments are passed to a call with a mutable parameter.", "Passing the same region variable more than once when any parameter is mutable violates column-disjoint non-aliasing guarantees (Law 2); pass distinct region variables or mark all aliased parameters `in`.", "region Items[64] { u64 Value; }\nvoid Transfer(Items src, Items dst) { }\nvoid Bad(Items items) { Transfer(items, items); }", "region Items[64] { u64 Value; }\nvoid ReadBoth(in Items a, in Items b) { }\nvoid Good(Items items) { ReadBoth(items, items); }"),
        "DK-E503" => ("A region compaction violates quiescence or foreign-key completeness.", "Quiescent compaction moves live slots and rewrites foreign-key columns, so no handles or cursors may survive `Compact()` and every dependent region holding `Id<R>` columns must be passed uniquely by `ref`.", "region Items[64] { u64 Value; }\nu64 Bad(Items items) { var h = items.Spawn(); items.Compact(); return items.Get(h)?.Value ?? 0; }", "region Items[64] { u64 Value; }\nu64 Good(Items items) { var h = items.Spawn(); with (var e = items.Get(h)) { e.Value = 7; } u64 v = items.Get(h)?.Value ?? 0; items.Compact(); return v; }"),
        "DK-E504" => ("A declared/interface column-effect contract, `parallel foreach ... reduce(...)`, or bounded `Channel` invariant was violated.", "Functions and `implement` methods must keep inferred column effects within declared `reads`/`writes`/`mutates_layout` and `interface` contracts, `reduce(acc : op)` requires `parallel foreach` with matching accumulator updates, and `Channel<OwnedId<R>, Cap>` requires a power-of-two capacity `>= 2`.", "region Items[64] { u64 Value; }\nu64 Bad(in Items items) { u64 sum = 0; foreach (var e in items) reduce(sum : +) { sum += e.Value; } return sum; }", "region Items[64] { u64 Value; }\nu64 Good(in Items items) { u64 sum = 0; parallel foreach (var e in items) reduce(sum : +) { sum += e.Value; } return sum; }"),
        "DK-E701" => ("A function requests a forbidden capability.", "Module policy bounds the authority that code can exercise.", "[ModulePolicy(ForbidCapabilities = [Capability.Fs])]\nnamespace Demo;\n[Capability(Fs)]\nvoid F() { }", "[ModulePolicy(ForbidCapabilities = [Capability.Fs])]\nnamespace Demo;\nvoid F() { }"),
        "DK-E702" => ("A dependency exceeds its capability ceiling.", "The root package controls which capabilities dependencies may use.", "# dekker.toml, dependency uses Fs\n[dependencies]\nlib = { path = \"../lib\", allow = [] }", "# dekker.toml, after reviewing the dependency\n[dependencies]\nlib = { path = \"../lib\", allow = [\"Fs\"] }"),
        "DK-E703" => ("A module weakens its package policy.", "A module cannot override the guarantees required by its package.", "# dekker.toml: [policy] deterministic = true\n# module.dk:\n[ModulePolicy(Deterministic = false)]\nnamespace Demo;", "# same package policy; module.dk:\n[ModulePolicy(Deterministic = true)]\nnamespace Demo;"),
        "DK-E704" => ("A dependency does not satisfy a required policy.", "Dependency guarantees must meet the root package's declared requirements.", "# dependency module.dk, root requires Deterministic\n[ModulePolicy(Deterministic = false)]\nnamespace Lib;", "# dependency module.dk\n[ModulePolicy(Deterministic = true)]\nnamespace Lib;"),
        "DK-E705" => ("A dependency's pinned digest does not match.", "The pin identifies the expected dependency contents.", "# dekker.toml\n[dependencies]\nlib = { path = \"../lib\", sha256 = \"00000000\" }", "# dekker.toml: restore the expected dependency, or replace the pin\n# with its independently verified digest prefix\n[dependencies]\nlib = { path = \"../lib\", sha256 = \"<verified digest prefix>\" }"),
        "DK-E706" => ("A filesystem operation lacks the Fs capability.", "Filesystem access must be explicit and permitted by module policy.", "namespace Demo;\nbool Load(str path, Arena buf) { return FsReadFile(path, buf); }", "namespace Demo;\n[Capability(Fs)]\nbool Load(str path, Arena buf) { return FsReadFile(path, buf); }"),
        "DK-E707" => ("A `[Resizable]` region violates `NoDynamicGrowth` or `[Static]` policy.", "Dynamic VA-backed growth is forbidden when `NoDynamicGrowth = true` is active or when combined with `[Static]`.", "[ModulePolicy(NoDynamicGrowth = true)]\nnamespace Demo;\n[Resizable]\nregion Items[64] { u64 Value; }", "[ModulePolicy(NoDynamicGrowth = true)]\nnamespace Demo;\nregion Items[64] { u64 Value; }"),
        "DK-E708" => ("An effect or capability operation is called without declaring it in `using [...]` (`E_MISSING_CAP`).", "Object-capability hygiene requires every function that performs I/O, hardware access, or effect operations to declare those capabilities in its `using [...]` clause.", "@profile(systems)\nmodule demo exports [bad]\nfn bad() {\n    Console.println(\"no capability\")\n}", "@profile(systems)\nmodule demo exports [good]\nfn good() using [Console] {\n    Console.println(\"authorized\")\n}"),
        "DK-E709" => ("A manifest, dependency, or module file cannot be read.", "Package inputs must exist and be readable before compilation.", "# dekker.toml: path does not exist\n[dependencies]\nlib = { path = \"../missing\" }", "# dekker.toml: path contains a readable dekker.toml\n[dependencies]\nlib = { path = \"../lib\" }"),
        "DK-E710" => ("The package name is missing.", "A package needs an explicit identity.", "# dekker.toml\n[package]\nversion = \"0.1.0\"", "# dekker.toml\n[package]\nname = \"demo\"\nversion = \"0.1.0\""),
        "DK-E711" => ("A manifest section or entry is malformed.", "The package configuration must use recognized sections and key-value entries.", "# dekker.toml\n[package]\nname \"demo\"", "# dekker.toml\n[package]\nname = \"demo\""),
        "DK-E712" => ("The manifest requests a build script or build dependency.", "Build-time scripts and build dependencies are prohibited by the package law.", "# dekker.toml\n[package]\nname = \"demo\"\nbuild = \"build.rs\"", "# dekker.toml\n[package]\nname = \"demo\""),
        "DK-E713" => ("A library dependency defines Main.", "The root application, not a dependency, owns the entry point.", "// dependency module.dk\nnamespace Lib;\ni32 Main() { return 0; }", "// dependency module.dk\nnamespace Lib;\ni32 Compute() { return 0; }"),
        "DK-E714" => ("The package has no source modules.", "A package must contain at least one .dk module to compile.", "# dekker.toml; no .dk files exist\n[package]\nname = \"demo\"", "# dekker.toml, plus src/main.dk containing `namespace Demo;`\n[package]\nname = \"demo\"\nmodules = [\"src/main.dk\"]"),
        "DK-E715" => ("Broad ambient I/O authority (`Fs`, `Net`, `Clock`) is forbidden in `using [...]` (`E_AMBIENT_IO`).", "Functions must accept attenuated object-capability handles (such as `ReadFile` or `WriteDir` parameters) instead of claiming ambient filesystem, network, or clock authority.", "@profile(script)\nfn main() -> unit using [Fs] {\n    return\n}", "@profile(script)\nfn main(input : ReadFile) -> unit using [Console] {\n    Console.println(\"scoped capability\")\n}"),
        "DK-E910" => ("SealLogic is combined with an I/O capability.", "Sealed logic must not conceal I/O authority.", "[SealLogic, Capability(Fs)]\nvoid F() { }", "[Capability(Fs)]\nvoid F() { }"),
        "DK-E911" => ("SealLogic is combined with Hot or Vectorize.", "Sealed logic cannot also request these optimization modes.", "[SealLogic, Hot]\nvoid F() { }", "[SealLogic]\nvoid F() { }"),
        "DK-E920" => ("Control flow branches on `secret`-tainted data (`E_SECRET_BRANCH`).", "Branching (`when`, `if`, `match`, `must`, `while`, short-circuit `and`/`or`) on `secret T` values leaks secrets through CPU branch-predictor and instruction-timing side channels.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(flag : secret bool) -> u8 {\n    when flag => return 1\n    return 0\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(a : secret u64, b : secret u64) -> bool {\n    return secret_eq(a, b)\n}"),
        "DK-E921" => ("Memory or slice indexing uses a `secret`-tainted offset (`E_SECRET_INDEX`).", "Indexing arrays, slices, or tables by a `secret` integer leaks the index via cache-line timing side channels.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(buf : Slice[u8], i : secret usize) -> u8 {\n    return buf.u8(i)\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(buf : Slice[u8], public_idx : usize) -> u8 {\n    return buf.u8(public_idx)\n}"),
        "DK-E922" => ("A `secret`-tainted value flows into a public return, field, or I/O sink without declassification (`E_SECRET_LEAK`).", "Information-flow taint tracking prevents `secret T` values from coercing to public `T` or escaping to logs/outputs unless explicitly declassified.", "@profile(systems)\nmodule demo exports [bad]\nfn bad(key : secret u64) -> u64 {\n    return key\n}", "@profile(systems)\nmodule demo exports [good]\nfn good(key : secret u64) -> secret u64 {\n    return key\n}"),
        "DK-T001" => ("Global heap allocation is a foreign idiom.", "Typed regions and scoped arenas make memory ownership and bounds explicit.", "void F() { malloc(42); }", "region Items[8] { u32 X; }\nvoid F() { using var items = Items.Init(); }"),
        "DK-T002" => ("Manual free is a foreign idiom.", "Region or arena lifetimes make reclamation explicit and scoped.", "void F() { free(ptr); }", "region Items[8] { u32 X; }\nvoid F() { using var items = Items.Init(); }"),
        "DK-T003" => ("class is not a Dekker declaration.", "Dekker separates data layout and behavior instead of using classes.", "class Point { u32 X; }", "struct Point { u32 X; }"),
        "DK-T004" => ("null is not a Dekker value.", "Optional types make absence explicit in the type system.", "void F() { u32? x = null; }", "void F() { u32? x = none; }"),
        "DK-T005" => ("Exceptions are not a Dekker control-flow mechanism.", "Result types expose failures in function signatures and control flow.", "void F() { throw 1; }", "enum Error : u8 { Failed = 1 }\nvoid ! Error F() { return err Error.Failed; }"),
        "DK-T006" => ("unsafe blocks are not a Dekker capability.", "Explicit capabilities identify and constrain privileged operations.", "void F() { unsafe { return; } }", "[Capability(Ffi)]\nvoid F() { return; }"),
        "DK-T007" => ("dyn dispatch is not a Dekker type.", "Static bounds or variant regions keep dispatch and layout explicit.", "void F(dyn Worker w) { }", "interface Worker { }\nvoid F<T>(T w) where T : Worker { }"),
        "DK-T008" => ("Preprocessor directives are not Dekker syntax.", "Imports and compile-time constructs are part of the language grammar.", "#include <Demo.Types>", "using Demo.Types;"),
        "DK-T009" => ("trait is not a Dekker declaration.", "Interfaces express explicit contracts for implementations.", "trait Resettable { u32 Reset(); }", "interface Resettable { u32 Reset(); }"),
        "DK-T010" => ("impl is not a Dekker declaration.", "An implement block explicitly names its interface and target.", "interface Resettable { u32 Reset(); }\nregion R[8] { u32 X; }\nimpl Resettable for R { u32 Reset() { return 0; } }", "interface Resettable { u32 Reset(); }\nregion R[8] { u32 X; }\nimplement Resettable for R { u32 Reset() { return 0; } }"),
        "DK-T011" => ("Wildcard imports are forbidden.", "Explicit imports keep name resolution deterministic.", "using Demo.*;", "using Demo.Types;"),
        "DK-P001" => ("A proof obligation failed or could not be discharged.", "Verification requires evidence that a claim or safety condition holds.", "[ModulePolicy(Deterministic = false)]\nnamespace Demo;\nclaim \"policy\" { verify policy(Demo, Deterministic); }", "[ModulePolicy(Deterministic = true)]\nnamespace Demo;\nclaim \"policy\" { verify policy(Demo, Deterministic); }"),
        "DK-W801" => ("A hot `foreach` loop cannot be SIMD-vectorized (`--perf` lint).", "Branches, opaque calls, or non-vectorizable column accesses inside a hot region loop prevent SIMD vectorization (`R031`).", "region Items[128] { u64 Val; }\nvoid Step(Items r) { foreach (var e in r) { if (e.Val > 10) { break; } e.Val = e.Val +% 1; } }", "region Items[128] { u64 Val; }\nvoid Step(Items r) { foreach (var e in r) { e.Val = e.Val +% 1; } }"),
        "DK-W802" => ("Consecutive pipeline waves could not be fused (`--perf` lint).", "Cross-slot accesses, calls, or layout transitions between waves block `F2` polyhedral wave fusion and force an extra memory pass.", "region Items[128] { u64 A; u64 B; }\nvoid S1(Items r) { foreach (var e in r) { e.A = e.A +% 1; } }\nvoid S2(Items r) { r.SpawnDefault(); }\npipeline P(Items r) { S1(r); S2(r); }", "region Items[128] { u64 A; u64 B; }\nvoid S1(Items r) { foreach (var e in r) { e.A = e.A +% 1; } }\nvoid S2(Items r) { foreach (var e in r) { e.B = e.A +% 2; } }\npipeline P(Items r) { S1(r); S2(r); }"),
        "DK-W803" => ("A hot loop accesses bit-packed, compressed, or TMR columns (`--perf` lint).", "Bit-level packing, compression codecs, and TMR voting add per-element decode/vote overhead inside tight region sweeps.", "region Items[128] { [Tmr] u64 Val; }\nvoid Step(Items r) { foreach (var e in r) { e.Val = e.Val +% 1; } }", "region Items[128] { u64 Val; }\nvoid Step(Items r) { foreach (var e in r) { e.Val = e.Val +% 1; } }"),
        "DK-W804" => ("A multi-region `query |>` falls back to a quadratic nested live scan (`--perf` lint).", "Predicates without a foreign-key (`o.Fk == rhs`) or hashable equi-join key force an O(N*M) nested scan over live slots.", "region A[64] { f64 X; }\nregion B[64] { f64 X; }\nu32 C(in A a, in B b) { return query(a) |> join(b, (x, y) => x.X < y.X) |> count(); }", "region B[64] { u32 K; }\nregion A[64] { Id<B> RefB; }\nu32 C(in A a, in B b) { return query(a) |> join(b, (x, y) => x.RefB == y) |> count(); }"),
        _ => return None,
    };
    Some(Explanation {
        summary,
        why,
        failing,
        fixed,
    })
}

fn eprint_diags(diags: &DiagnosticBag, label: &str) {
    let owned = load_diag_sources(label);
    if owned.is_empty() {
        eprint!("{}", diags.to_human_with_source(label, None));
        return;
    }
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    eprint!("{}", diags.to_human_with_sources(label, &refs));
}

/// Loads source text for diagnostic snippets. Unreadable files are skipped so
/// printing still emits code, message, and span instead of crashing.
fn load_diag_sources(label: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let path = Path::new(label);
    if is_dekker_source_path(path) {
        if let Ok(src) = fs::read_to_string(label) {
            out.push((label.to_string(), src));
        }
        return out;
    }

    if let Some(manifest) = resolve_manifest_path(path) {
        let manifest_label = manifest.display().to_string();
        if let Ok(src) = fs::read_to_string(&manifest) {
            out.push((manifest_label, src));
        }
        let root = manifest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        collect_dk_sources(root, &mut out);
        return out;
    }

    if path.is_dir() {
        collect_dk_sources(path, &mut out);
        return out;
    }

    if let Ok(src) = fs::read_to_string(label) {
        out.push((label.to_string(), src));
    }
    out
}

fn collect_dk_sources(root: &Path, out: &mut Vec<(String, String)>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "target" || name == ".git" {
                continue;
            }
            collect_dk_sources(&p, out);
        } else if is_dekker_source_path(&p) {
            if let Ok(src) = fs::read_to_string(&p) {
                out.push((p.display().to_string(), src));
            }
        }
    }
}

fn read_source(path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to read `{}`: {}", path, err);
            process::exit(1);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckOutputMode {
    Human,
    Json,
    HoleJson,
    AgentDiag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CheckArgs<'a> {
    path: &'a str,
    mode: CheckOutputMode,
    perf: bool,
}

fn parse_check_args(args: &[String]) -> Result<CheckArgs<'_>, String> {
    let mut file: Option<&str> = None;
    let mut mode = CheckOutputMode::Human;
    let mut perf = false;
    for arg in args {
        match arg.as_str() {
            "--json" => mode = CheckOutputMode::Json,
            "--hole-json" => mode = CheckOutputMode::HoleJson,
            "--agent-diag" => mode = CheckOutputMode::AgentDiag,
            "--perf" => perf = true,
            s if s.starts_with('-') => {
                return Err(format!("unknown check flag `{s}`"));
            }
            s => file = Some(s),
        }
    }
    let path = file.ok_or_else(|| {
        "`dekker0 check` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })?;
    Ok(CheckArgs { path, mode, perf })
}

fn render_check_output(
    label: &str,
    module: &Module,
    dir: &DirModule,
    deps_len: usize,
    module_count: usize,
    diags: &DiagnosticBag,
    mode: CheckOutputMode,
) -> (Option<String>, bool) {
    match mode {
        CheckOutputMode::Json => (Some(diags.to_json(label)), false),
        CheckOutputMode::HoleJson => (Some(format_holes_json(label, &dir.bck_holes)), false),
        CheckOutputMode::AgentDiag => (Some(diags.to_agent_diag(label)), false),
        CheckOutputMode::Human => {
            if diags.has_errors() {
                (None, true)
            } else {
                let summary = format!(
                    "OK: `{}` ({}) — {} module(s), {} dep(s), {} enum(s), {} struct(s), {} interface(s), {} region(s), {} function(s), {} pipeline(s), {} claim(s) | ast_sha256={}\n",
                    label,
                    dir.namespace,
                    module_count,
                    deps_len,
                    module.enums.len(),
                    module.structs.len(),
                    module.interfaces.len(),
                    dir.regions.len(),
                    dir.functions.len(),
                    dir.pipelines.len(),
                    module.claims.len(),
                    &dir.ast_sha256[..16]
                );
                (Some(summary), !diags.is_empty())
            }
        }
    }
}

fn cmd_check(args: &[String]) {
    let parsed = match parse_check_args(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(parsed.path, &mut diags) else {
        match parsed.mode {
            CheckOutputMode::Json => print!("{}", diags.to_json(parsed.path)),
            CheckOutputMode::HoleJson => print!("{}", format_holes_json(parsed.path, &[])),
            CheckOutputMode::AgentDiag => print!("{}", diags.to_agent_diag(parsed.path)),
            CheckOutputMode::Human => eprint_diags(&diags, parsed.path),
        }
        process::exit(1);
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if !diags.has_errors() {
        let check_mod = dir.mono_module.as_ref().unwrap_or(&target.module);
        check_module_tier0_wire_bounds(check_mod, &dir, &mut diags);
    }
    if parsed.perf && !diags.has_errors() {
        let perf_module = dir.mono_module.as_ref().unwrap_or(&target.module);
        dekker_dir::crdt_perf::check_perf_lints(perf_module, &dir, &mut diags);
    }

    let (stdout_opt, emit_human_stderr) = render_check_output(
        &target.display_label,
        &target.module,
        &dir,
        target.deps.len(),
        target.module_count,
        &diags,
        parsed.mode,
    );
    if emit_human_stderr {
        eprint_diags(&diags, &target.display_label);
    }
    if let Some(out) = stdout_opt {
        print!("{out}");
    }

    if diags.has_errors() {
        process::exit(1);
    }
}

fn parse_style_value(val: &str) -> Result<SyntaxStyle, String> {
    match val {
        "classic" => Ok(SyntaxStyle::Classic),
        "clean" => Ok(SyntaxStyle::Clean),
        other => Err(format!(
            "unsupported syntax style `{other}` (expected `classic` or `clean`)"
        )),
    }
}

fn parse_outline_args(args: &[String]) -> Result<&str, String> {
    let mut path = None;
    for arg in args {
        if arg.starts_with('-') {
            return Err(format!("unknown outline flag `{arg}`"));
        }
        if path.replace(arg.as_str()).is_some() {
            return Err("`outline` accepts exactly one input path".to_string());
        }
    }
    path.ok_or_else(|| {
        "`dekker0 outline` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })
}

fn has_non_hole_errors(diags: &DiagnosticBag) -> bool {
    diags
        .items()
        .iter()
        .any(|d| d.severity == Severity::Error && d.code != "DK-E334")
}

fn render_module_outline(module: &Module, diags: &mut DiagnosticBag) -> Option<String> {
    let dir = lower_to_dir(module, diags);
    if has_non_hole_errors(diags) {
        return None;
    }
    Some(emit_bcki_outline(module, &dir))
}

fn try_load_dmeta(path: &str) -> Option<Result<DmetaArtifact, String>> {
    let p = Path::new(path);
    let has_ext = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dmeta"));
    if !has_ext && !p.is_file() {
        return None;
    }
    let bytes = match fs::read(p) {
        Ok(b) => b,
        Err(err) => {
            if has_ext {
                return Some(Err(format!("failed to read `{path}`: {err}")));
            }
            return None;
        }
    };
    if !has_ext && !bytes.starts_with(DMETA_MAGIC) {
        return None;
    }
    Some(
        decode_dmeta(&bytes)
            .map_err(|err| format!("failed to decode `.dmeta` artifact `{path}`: {err}")),
    )
}

fn cmd_outline(args: &[String]) {
    let path = match parse_outline_args(args) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };
    if let Some(dmeta_res) = try_load_dmeta(path) {
        match dmeta_res {
            Ok(art) => {
                print!("{}", emit_bcki_from_dmeta(&art));
                return;
            }
            Err(err) => {
                eprintln!("error: {err}");
                process::exit(1);
            }
        }
    }
    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(path, &mut diags) else {
        eprint_diags(&diags, path);
        process::exit(1);
    };
    if let Some(outline) = render_module_outline(&target.module, &mut diags) {
        print!("{outline}");
    } else {
        eprint_diags(&diags, &target.display_label);
        process::exit(1);
    }
}

fn parse_view_args(args: &[String]) -> Result<(&str, SyntaxStyle), String> {
    let mut path: Option<&str> = None;
    let mut style: Option<SyntaxStyle> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--c-style" => style = Some(SyntaxStyle::Classic),
            "--bck-style" => style = Some(SyntaxStyle::Clean),
            "--style" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "`--style` requires `classic` or `clean`".to_string())?;
                style = Some(parse_style_value(val)?);
            }
            s if s.starts_with("--style=") => {
                style = Some(parse_style_value(&s["--style=".len()..])?);
            }
            s if s.starts_with('-') => {
                return Err(format!("unknown view flag `{s}`"));
            }
            s => {
                if path.replace(s).is_some() {
                    return Err("`view` accepts exactly one input target".to_string());
                }
            }
        }
        i += 1;
    }
    let path = path.ok_or_else(|| {
        "`dekker0 view` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })?;
    let style = style.ok_or_else(|| {
        "`dekker0 view` requires `--style=classic|clean` (or `--c-style` / `--bck-style`)"
            .to_string()
    })?;
    Ok((path, style))
}

fn run_view_on_source(
    path: &Path,
    source: &str,
    target_style: SyntaxStyle,
) -> Result<String, DiagnosticBag> {
    let normalized = source.replace("\r\n", "\n");
    let mut diags = DiagnosticBag::new();
    let module = parse_module_for_path(path, &normalized, &mut diags);
    if diags.has_errors() {
        return Err(diags);
    }
    Ok(render_module_style(&module, target_style))
}

fn run_view_target(
    path: &str,
    target_style: SyntaxStyle,
) -> Result<String, (String, DiagnosticBag)> {
    let p = Path::new(path);
    if let Some(manifest_path) = resolve_manifest_path(p) {
        let mut diags = DiagnosticBag::new();
        let label = manifest_path.display().to_string();
        let Some(pkg) = load_package(&manifest_path, &mut diags) else {
            return Err((label, diags));
        };
        if diags.has_errors() {
            return Err((label, diags));
        }
        return Ok(render_module_style(&pkg.merged_module, target_style));
    }
    if p.is_dir() {
        let mut diags = DiagnosticBag::new();
        diags.error(
            "DK-E709",
            "manifest",
            format!("directory `{path}` does not contain a `dekker.toml` manifest"),
            Span::default(),
        );
        return Err((path.to_string(), diags));
    }
    let source = match fs::read_to_string(p) {
        Ok(s) => s,
        Err(err) => {
            let mut diags = DiagnosticBag::new();
            diags.error(
                "DK-E709",
                "io",
                format!("failed to read `{path}`: {err}"),
                Span::default(),
            );
            return Err((path.to_string(), diags));
        }
    };
    run_view_on_source(p, &source, target_style).map_err(|diags| (path.to_string(), diags))
}

fn cmd_view(args: &[String]) {
    let (path, target_style) = match parse_view_args(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };
    match run_view_target(path, target_style) {
        Ok(rendered) => print!("{rendered}"),
        Err((label, diags)) => {
            eprint_diags(&diags, &label);
            process::exit(1);
        }
    }
}

fn parse_inspect_args(args: &[String]) -> Result<(&str, bool, bool, bool), String> {
    let mut path = None;
    let mut want_layout = false;
    let mut want_effects = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--layout" => want_layout = true,
            "--effects" => want_effects = true,
            "--json" => json = true,
            s if s.starts_with('-') => {
                return Err(format!("unknown inspect flag `{s}`"));
            }
            s => {
                if path.replace(s).is_some() {
                    return Err("`inspect` accepts exactly one input path".to_string());
                }
            }
        }
    }
    let path =
        path.ok_or("`dekker0 inspect` requires a `<file.dk|file.bck|dekker.toml>` target")?;
    if !want_layout && !want_effects {
        want_layout = true;
        want_effects = true;
    }
    Ok((path, want_layout, want_effects, json))
}

fn cmd_inspect(args: &[String]) {
    let (path, want_layout, want_effects, json) = match parse_inspect_args(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("error: {error}");
            process::exit(2);
        }
    };

    if let Some(dmeta_res) = try_load_dmeta(path) {
        match dmeta_res {
            Ok(art) => {
                print!("{}", render_dmeta_inspect(&art, json));
                return;
            }
            Err(err) => {
                if json {
                    println!(
                        "{{\"status\":\"ERROR\",\"file\":\"{}\",\"error\":\"{}\"}}",
                        json_escape(path),
                        json_escape(&err)
                    );
                } else {
                    eprintln!("error: {err}");
                }
                process::exit(1);
            }
        }
    }

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(path, &mut diags) else {
        if json {
            print!("{}", diags.to_json(path));
        } else {
            eprint_diags(&diags, path);
        }
        process::exit(1);
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if json {
        println!(
            "{}",
            inspect_json(
                &target.display_label,
                &target.module,
                &dir,
                &diags,
                want_layout,
                want_effects
            )
        );
    } else {
        print!(
            "{}",
            render_inspection(
                &target.display_label,
                &target.module,
                &dir,
                want_layout,
                want_effects,
            )
        );
        if !diags.is_empty() {
            eprint_diags(&diags, &target.display_label);
        }
    }
    if diags.has_errors() {
        process::exit(1);
    }
}

const RUNTIME_MAX_SLOTS: u32 = 4_194_304;

fn effective_layout_capacity(requested: u32) -> Option<u32> {
    if !(1..=RUNTIME_MAX_SLOTS).contains(&requested) {
        return None;
    }
    Some(requested.div_ceil(64) * 64)
}

fn known_element_size(ty: &dekker_front::ast::TypeRef, module: &Module) -> Option<u32> {
    if ty.optional || ty.error_ty.is_some() {
        return None;
    }
    if module.enums.iter().any(|en| en.name == ty.name) {
        return None;
    }
    let name = ty.name.as_str();
    match name {
        "u8" | "byte" | "i8" => Some(1),
        "u16" | "i16" => Some(2),
        "u32" | "i32" | "f32" => Some(4),
        "u64" | "i64" | "f64" => Some(8),
        _ => None,
    }
}

fn metadata_payload_bytes(capacity: u32) -> Option<u64> {
    let align64 = |n: u64| n.checked_add(63).map(|v| v / 64 * 64);
    let live_words = u64::from(capacity / 64);
    let l1_words = live_words.checked_add(63)? / 64;
    let l2_words = l1_words.checked_add(63)? / 64;
    let mut offset = l2_words.checked_mul(8)?;
    offset = align64(offset)?;
    offset = offset.checked_add(l1_words.checked_mul(8)?)?;
    offset = align64(offset)?;
    offset = offset.checked_add(live_words.checked_mul(8)?)?;
    offset = align64(offset)?;
    offset = offset.checked_add(live_words.checked_mul(8)?)?;
    offset = align64(offset)?;
    offset.checked_add(u64::from(capacity).checked_mul(2)?)
}

fn guard_mode_str(mode: GuardMode) -> &'static str {
    match mode {
        GuardMode::Default => "default",
        GuardMode::Hardened => "hardened",
        GuardMode::Deterministic => "deterministic",
    }
}

fn compress_mode_str(mode: CompressMode) -> &'static str {
    match mode {
        CompressMode::Auto => "auto",
        CompressMode::FoR => "for",
        CompressMode::Delta => "delta",
    }
}

fn render_inspection(
    label: &str,
    module: &Module,
    dir: &DirModule,
    want_layout: bool,
    want_effects: bool,
) -> String {
    let mut out = String::new();
    writeln!(out, "Inspect: {label} ({})", dir.namespace).unwrap();
    if want_layout {
        writeln!(out,
            "\nRegion layouts (runtime capacity is rounded to 64 slots; allocation granularity is target-dependent):"
        ).unwrap();
        for region in &dir.regions {
            let capacity = effective_layout_capacity(region.capacity);
            let mut payload_total = capacity.map(|_| 0u64);
            writeln!(
                out,
                "\n  {}: requested_capacity={}, runtime_capacity={}, variant={}, flags=[{}]",
                region.name,
                region.capacity,
                capacity
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "rejected (capacity must be 1..=4194304)".to_string()),
                region.is_variant,
                [
                    (region.is_static, "static"),
                    (region.is_tmr, "tmr"),
                    (region.is_gpu, "gpu"),
                    (region.is_scrambled, "scrambled"),
                ]
                .iter()
                .filter_map(|(set, name)| if *set { Some(*name) } else { None })
                .collect::<Vec<_>>()
                .join(",")
            )
            .unwrap();
            if let Some(period) = &region.scrub_period {
                writeln!(out, "    scrub_period: {period}").unwrap();
            }
            if let (Some(decl), Some(stage)) = (&region.phase_decl, &region.phase_stage) {
                if let Some(order) = region.phase_order {
                    writeln!(out, "    phase: {decl}.{stage} (order={order})").unwrap();
                } else {
                    writeln!(out, "    phase: {decl}.{stage}").unwrap();
                }
            }
            let mut silicon_flags = Vec::new();
            if region.is_persistent {
                silicon_flags.push("persistent".to_string());
            }
            if region.is_shared_mem {
                silicon_flags.push("shared_mem".to_string());
            }
            if region.is_shared_cap {
                silicon_flags.push("shared_cap".to_string());
            }
            if region.is_mpk {
                silicon_flags.push("mpk".to_string());
            }
            if region.is_mte {
                silicon_flags.push("mte".to_string());
            }
            if region.is_cache_colored {
                silicon_flags.push(format!(
                    "cache_colored(stride={})",
                    region.cache_color_stride
                ));
            }
            if region.is_pin_l2 {
                silicon_flags.push("pin_l2".to_string());
            }
            if region.is_tcm {
                silicon_flags.push("tcm".to_string());
            }
            if region.is_huge_pages {
                silicon_flags.push("huge_pages".to_string());
            }
            if let Some(tile_w) = region.aosoa_tile_width {
                silicon_flags.push(format!("aosoa({tile_w})"));
            }
            writeln!(
                out,
                "    silicon: guard_mode={}, schema_hash=0x{:016x}, flags=[{}]",
                guard_mode_str(region.guard_mode),
                region.schema_hash_u64,
                silicon_flags.join(",")
            )
            .unwrap();
            for group in &region.fused_word_groups {
                writeln!(
                    out,
                    "    fused_word_group: {} (phys_col={}, total_bits={}, members=[{}])",
                    group.name,
                    group.phys_col_idx,
                    group.total_bits,
                    group.members.join(",")
                )
                .unwrap();
            }
            for col in &region.columns {
                let is_virtual = col.physical_index.is_none() || col.is_virtual();
                let size = if is_virtual {
                    Some(0u32)
                } else {
                    known_element_size(&col.ty, module)
                };
                let banks = if is_virtual {
                    0u32
                } else if col.is_tmr {
                    3u32
                } else {
                    1u32
                };
                let raw_bank = if is_virtual {
                    Some(0u64)
                } else {
                    capacity
                        .zip(size)
                        .and_then(|(cap, elem)| u64::from(cap).checked_mul(u64::from(elem)))
                };
                let raw_total = if is_virtual {
                    Some(0u64)
                } else {
                    raw_bank.and_then(|n| n.checked_mul(u64::from(banks)))
                };
                if !is_virtual {
                    payload_total = payload_total
                        .and_then(|total| raw_total.and_then(|n| total.checked_add(n)));
                }
                writeln!(out,
                    "    {}: type={}, declared_align={} B, element_size={} B, banks={}, raw_payload_per_bank={} B, raw_payload_total={} B; each bank allocation is rounded to unknown target granularity",
                    col.name,
                    col.ty.format_dekker(),
                    col.align,
                    size.map(|n| n.to_string())
                        .unwrap_or_else(|| "unknown ABI size".to_string()),
                    banks,
                    raw_bank
                        .map(|n| format!("{n} B/bank"))
                        .unwrap_or_else(|| "unknown".to_string()),
                    raw_total
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "unknown".to_string())
                ).unwrap();
                let mut col_attrs = Vec::new();
                if col.is_ghost {
                    col_attrs.push("ghost".to_string());
                }
                if col.derived_expr.is_some() {
                    col_attrs.push("derived".to_string());
                }
                if col.is_cold {
                    col_attrs.push("cold".to_string());
                }
                if col.is_bitpacked {
                    col_attrs.push("bitpacked".to_string());
                }
                if let Some(bits) = col.packed_bits {
                    col_attrs.push(format!("packed_bits={bits}"));
                }
                if let Some(mode) = col.compress_mode {
                    col_attrs.push(format!("compressed={}", compress_mode_str(mode)));
                }
                if let Some(slot) = &col.fuse_group {
                    col_attrs.push(format!(
                        "fuse_group={}(phys={},offset={},width={})",
                        slot.group, slot.word_phys_idx, slot.bit_offset, slot.bit_width
                    ));
                }
                if let Some(tile) = col.aosoa_tile {
                    col_attrs.push(format!("aosoa_tile={tile}"));
                }
                if col.is_scratch {
                    col_attrs.push("scratch".to_string());
                }
                if col.is_pin_l2 {
                    col_attrs.push("pin_l2".to_string());
                }
                if col.is_tcm {
                    col_attrs.push("tcm".to_string());
                }
                if col.is_mpk_protected {
                    col_attrs.push("mpk_protected".to_string());
                }
                if !col_attrs.is_empty() {
                    writeln!(out, "      layout_attrs: [{}]", col_attrs.join(", ")).unwrap();
                }
            }
            writeln!(out,
                "    total_raw_column_payload: {}; allocated bank/metadata/guard total: unknown (runtime granularity=max(OS allocation/page granularity, 65536), hardened layout adds randomized gaps)",
                payload_total
                    .map(|n| format!("{n} B"))
                    .unwrap_or_else(|| "unknown (invalid capacity, ABI size, or overflow)".to_string())
            ).unwrap();
            if let Some(cap) = capacity {
                writeln!(out,
                    "    metadata_payload_before_granularity_rounding: {} B; metadata allocation rounds up to runtime granularity",
                    metadata_payload_bytes(cap)
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "unknown (overflow)".to_string())
                ).unwrap();
            }
        }
        if !dir.phases.is_empty() {
            writeln!(out, "\nTemporal phases:").unwrap();
            for (phase_name, stages) in &dir.phases {
                writeln!(out, "  {phase_name}: {}", stages.join(" -> ")).unwrap();
            }
        }
        if !dir.migrations.is_empty() {
            writeln!(out, "\nSchema migrations:").unwrap();
            for mig in &dir.migrations {
                writeln!(out, "  {} -> {}", mig.from_region, mig.to_region).unwrap();
            }
        }
        let overlay_pipes: Vec<_> = dir
            .pipelines
            .iter()
            .filter(|pipe| !pipe.overlay_groups.is_empty())
            .collect();
        if !overlay_pipes.is_empty() {
            writeln!(out, "\nPipeline page overlays:").unwrap();
            for pipe in overlay_pipes {
                writeln!(out, "  {}:", pipe.name).unwrap();
                for group in &pipe.overlay_groups {
                    let members: Vec<String> = group
                        .members
                        .iter()
                        .map(|(reg, col, first, last, bytes)| {
                            format!("{reg}.{col}(waves {first}..={last}, {bytes} B)")
                        })
                        .collect();
                    writeln!(
                        out,
                        "    group {}: shared_bytes={}, saved_bytes={}, members=[{}]",
                        group.group_id,
                        group.shared_bytes,
                        group.saved_bytes,
                        members.join(", ")
                    )
                    .unwrap();
                }
            }
        }
        let stream_fns: Vec<_> = dir
            .functions
            .iter()
            .filter(|func| !func.stream_write_cols.is_empty())
            .collect();
        if !stream_fns.is_empty() {
            writeln!(out, "\nStreaming write-only loops:").unwrap();
            for func in stream_fns {
                for (stmt_id, cols) in &func.stream_write_cols {
                    let col_list: Vec<String> = cols
                        .iter()
                        .map(|(reg, col)| format!("{reg}.{col}"))
                        .collect();
                    writeln!(
                        out,
                        "  {}: stmt#{} -> [{}]",
                        func.name,
                        stmt_id.0,
                        col_list.join(", ")
                    )
                    .unwrap();
                }
            }
        }
    }
    if want_effects {
        writeln!(out, "\nInterprocedural effects:").unwrap();
        for function in &dir.functions {
            let reads: Vec<_> = function
                .inferred_effects
                .iter()
                .filter(|e| e.access == ColumnAccess::Read)
                .map(|e| format!("{}.{}", e.region, e.column))
                .collect();
            let writes: Vec<_> = function
                .inferred_effects
                .iter()
                .filter(|e| e.access == ColumnAccess::Write)
                .map(|e| format!("{}.{}", e.region, e.column))
                .collect();
            let layout: Vec<String> = function
                .inferred_effects
                .iter()
                .filter(|e| e.access.is_structural())
                .map(|e| e.region.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let frozen: Vec<_> = module.functions[function.ast_index]
                .params
                .iter()
                .filter(|param| {
                    dir.region_index.contains_key(&param.ty.name)
                        && function.is_structurally_frozen(&param.ty.name)
                })
                .map(|param| param.ty.name.clone())
                .collect();
            writeln!(out,
                "  {}: capabilities=[{}], reads=[{}], writes=[{}], mutates_layout=[{}], frozen_regions=[{}]",
                function.name,
                function
                    .capabilities
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
                reads.join(","),
                writes.join(","),
                layout.join(","),
                frozen.join(",")
            ).unwrap();
        }
        writeln!(out, "\nPipeline waves:").unwrap();
        for pipe in &dir.pipelines {
            writeln!(out, "  {}:", pipe.name).unwrap();
            for (wave_index, wave) in pipe.waves.iter().enumerate() {
                let labels = wave
                    .iter()
                    .filter_map(|step| pipe.step_labels.get(*step))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(out, "    wave {}: [{}]", wave_index + 1, labels).unwrap();
            }
        }
    }
    out
}

fn inspect_json(
    label: &str,
    module: &Module,
    dir: &DirModule,
    diags: &DiagnosticBag,
    want_layout: bool,
    want_effects: bool,
) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "{{\n  \"file\": \"{}\",\n  \"namespace\": \"{}\",\n  \"status\": \"{}\"",
        json_escape(label),
        json_escape(&dir.namespace),
        if diags.has_errors() { "FAILED" } else { "OK" }
    )
    .unwrap();
    if want_layout {
        out.push_str(",\n  \"regions\": [");
        for (region_index, region) in dir.regions.iter().enumerate() {
            if region_index > 0 {
                out.push(',');
            }
            let capacity = effective_layout_capacity(region.capacity);
            let raw_payload = capacity.and_then(|capacity| {
                region.columns.iter().try_fold(0u64, |sum, col| {
                    if col.physical_index.is_none() || col.is_virtual() {
                        return Some(sum);
                    }
                    let banks = if col.is_tmr { 3u64 } else { 1 };
                    let bytes = u64::from(capacity)
                        .checked_mul(u64::from(known_element_size(&col.ty, module)?))?;
                    sum.checked_add(bytes.checked_mul(banks)?)
                })
            });
            let phase_json = match (&region.phase_decl, &region.phase_stage) {
                (Some(decl), Some(stage)) => format!(
                    "{{\"decl\":\"{}\",\"stage\":\"{}\",\"order\":{}}}",
                    json_escape(decl),
                    json_escape(stage),
                    region
                        .phase_order
                        .map(|o| o.to_string())
                        .unwrap_or_else(|| "null".to_string())
                ),
                _ => "null".to_string(),
            };
            let fused_groups_json = region
                .fused_word_groups
                .iter()
                .map(|g| {
                    let members = g
                        .members
                        .iter()
                        .map(|m| format!("\"{}\"", json_escape(m)))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!(
                        "{{\"name\":\"{}\",\"phys_col_idx\":{},\"total_bits\":{},\"members\":[{}]}}",
                        json_escape(&g.name),
                        g.phys_col_idx,
                        g.total_bits,
                        members
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                out,
                "\n    {{\"name\":\"{}\",\"requested_capacity\":{},\"runtime_capacity\":{},\"runtime_capacity_error\":{},\"variant\":{},\"static\":{},\"tmr\":{},\"gpu\":{},\"scrambled\":{},\"scrub_period\":{},\"raw_column_payload_bytes\":{},\"allocated_bytes\":null,\"allocation_granularity\":\"max(OS allocation/page granularity, 65536)\",\"metadata_payload_before_granularity_rounding\":{},\"phase\":{},\"persistent\":{},\"shared_mem\":{},\"shared_cap\":{},\"schema_hash\":\"0x{:016x}\",\"guard_mode\":\"{}\",\"mpk\":{},\"mte\":{},\"cache_colored\":{},\"cache_color_stride\":{},\"pin_l2\":{},\"tcm\":{},\"huge_pages\":{},\"aosoa_tile_width\":{},\"fused_word_groups\":[{}],\"columns\":[",
                json_escape(&region.name),
                region.capacity,
                capacity.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                if capacity.is_some() { "null" } else { "\"runtime rejects capacity outside 1..=4194304\"" },
                region.is_variant,
                region.is_static,
                region.is_tmr,
                region.is_gpu,
                region.is_scrambled,
                region.scrub_period.as_deref().map(|s| format!("\"{}\"", json_escape(s))).unwrap_or_else(|| "null".to_string()),
                raw_payload.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                capacity.and_then(metadata_payload_bytes).map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                phase_json,
                region.is_persistent,
                region.is_shared_mem,
                region.is_shared_cap,
                region.schema_hash_u64,
                guard_mode_str(region.guard_mode),
                region.is_mpk,
                region.is_mte,
                region.is_cache_colored,
                region.cache_color_stride,
                region.is_pin_l2,
                region.is_tcm,
                region.is_huge_pages,
                region.aosoa_tile_width.map(|w| w.to_string()).unwrap_or_else(|| "null".to_string()),
                fused_groups_json
            )
            .unwrap();
            for (col_index, col) in region.columns.iter().enumerate() {
                if col_index > 0 {
                    out.push(',');
                }
                let is_virtual = col.physical_index.is_none() || col.is_virtual();
                let size = if is_virtual {
                    Some(0u32)
                } else {
                    known_element_size(&col.ty, module)
                };
                let banks: u64 = if is_virtual {
                    0
                } else if col.is_tmr {
                    3
                } else {
                    1
                };
                let raw_per_bank = if is_virtual {
                    Some(0u64)
                } else {
                    capacity
                        .zip(size)
                        .and_then(|(cap, elem)| u64::from(cap).checked_mul(u64::from(elem)))
                };
                let raw_total = if is_virtual {
                    Some(0u64)
                } else {
                    raw_per_bank.and_then(|n| n.checked_mul(banks))
                };
                let compress_json = col
                    .compress_mode
                    .map(|m| format!("\"{}\"", compress_mode_str(m)))
                    .unwrap_or_else(|| "null".to_string());
                let fuse_json = col
                    .fuse_group
                    .as_ref()
                    .map(|slot| {
                        format!(
                            "{{\"group\":\"{}\",\"word_phys_idx\":{},\"bit_offset\":{},\"bit_width\":{}}}",
                            json_escape(&slot.group),
                            slot.word_phys_idx,
                            slot.bit_offset,
                            slot.bit_width
                        )
                    })
                    .unwrap_or_else(|| "null".to_string());
                writeln!(
                    out,
                    "      {{\"name\":\"{}\",\"type\":\"{}\",\"declared_alignment_bytes\":{},\"abi_alignment_bytes\":null,\"element_size_bytes\":{},\"banks\":{},\"raw_payload_per_bank_bytes\":{},\"raw_payload_total_bytes\":{},\"cold\":{},\"bitpacked\":{},\"packed_bits\":{},\"compress_mode\":{},\"fuse_group\":{},\"aosoa_tile\":{},\"scratch\":{},\"pin_l2\":{},\"tcm\":{},\"mpk_protected\":{},\"ghost\":{}}}",
                    json_escape(&col.name),
                    json_escape(&col.ty.format_dekker()),
                    col.align,
                    size.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                    banks,
                    raw_per_bank.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                    raw_total.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string()),
                    col.is_cold,
                    col.is_bitpacked,
                    col.packed_bits.map(|w| w.to_string()).unwrap_or_else(|| "null".to_string()),
                    compress_json,
                    fuse_json,
                    col.aosoa_tile.map(|t| t.to_string()).unwrap_or_else(|| "null".to_string()),
                    col.is_scratch,
                    col.is_pin_l2,
                    col.is_tcm,
                    col.is_mpk_protected,
                    col.is_ghost
                )
                .unwrap();
            }
            out.push_str("    ]}");
        }
        out.push_str("\n  ],\n  \"phases\": [");
        for (phase_index, (phase_name, stages)) in dir.phases.iter().enumerate() {
            if phase_index > 0 {
                out.push(',');
            }
            let stages_json = stages
                .iter()
                .map(|s| format!("\"{}\"", json_escape(s)))
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                out,
                "\n    {{\"name\":\"{}\",\"stages\":[{}]}}",
                json_escape(phase_name),
                stages_json
            )
            .unwrap();
        }
        out.push_str("\n  ],\n  \"migrations\": [");
        for (mig_index, mig) in dir.migrations.iter().enumerate() {
            if mig_index > 0 {
                out.push(',');
            }
            writeln!(
                out,
                "\n    {{\"from\":\"{}\",\"to\":\"{}\"}}",
                json_escape(&mig.from_region),
                json_escape(&mig.to_region)
            )
            .unwrap();
        }
        out.push_str("\n  ],\n  \"pipeline_overlays\": [");
        let mut overlay_pipe_idx = 0usize;
        for pipe in &dir.pipelines {
            if pipe.overlay_groups.is_empty() {
                continue;
            }
            if overlay_pipe_idx > 0 {
                out.push(',');
            }
            overlay_pipe_idx += 1;
            let groups_json = pipe
                .overlay_groups
                .iter()
                .map(|g| {
                    let members_json = g
                        .members
                        .iter()
                        .map(|(reg, col, first, last, bytes)| {
                            format!(
                                "{{\"region\":\"{}\",\"column\":\"{}\",\"first_wave\":{},\"last_wave\":{},\"bytes\":{}}}",
                                json_escape(reg),
                                json_escape(col),
                                first,
                                last,
                                bytes
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    format!(
                        "{{\"group_id\":{},\"shared_bytes\":{},\"saved_bytes\":{},\"members\":[{}]}}",
                        g.group_id, g.shared_bytes, g.saved_bytes, members_json
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                out,
                "\n    {{\"pipeline\":\"{}\",\"groups\":[{}]}}",
                json_escape(&pipe.name),
                groups_json
            )
            .unwrap();
        }
        out.push_str("\n  ],\n  \"stream_writes\": [");
        let mut stream_fn_idx = 0usize;
        for func in &dir.functions {
            if func.stream_write_cols.is_empty() {
                continue;
            }
            if stream_fn_idx > 0 {
                out.push(',');
            }
            stream_fn_idx += 1;
            let loops_json = func
                .stream_write_cols
                .iter()
                .map(|(stmt_id, cols)| {
                    let cols_json = cols
                        .iter()
                        .map(|(reg, col)| format!("\"{}.{}\"", json_escape(reg), json_escape(col)))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!("{{\"stmt_id\":{},\"columns\":[{}]}}", stmt_id.0, cols_json)
                })
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                out,
                "\n    {{\"function\":\"{}\",\"loops\":[{}]}}",
                json_escape(&func.name),
                loops_json
            )
            .unwrap();
        }
        out.push_str("\n  ]");
    }
    if want_effects {
        out.push_str(",\n  \"functions\": [");
        for (function_index, function) in dir.functions.iter().enumerate() {
            if function_index > 0 {
                out.push(',');
            }
            let frozen: Vec<_> = module.functions[function.ast_index]
                .params
                .iter()
                .filter(|param| {
                    dir.region_index.contains_key(&param.ty.name)
                        && function.is_structurally_frozen(&param.ty.name)
                })
                .map(|param| param.ty.name.clone())
                .collect();
            let effects = |access| {
                function
                    .inferred_effects
                    .iter()
                    .filter(|effect| effect.access == access)
                    .map(|effect| format!("{}.{}", effect.region, effect.column))
                    .collect::<Vec<_>>()
            };
            let layout_regions: Vec<String> = function
                .inferred_effects
                .iter()
                .filter(|effect| effect.access.is_structural())
                .map(|effect| effect.region.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let strings = |items: &[String]| {
                items
                    .iter()
                    .map(|s| format!("\"{}\"", json_escape(s)))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            writeln!(
                out,
                "\n    {{\"name\":\"{}\",\"capabilities\":[{}],\"reads\":[{}],\"writes\":[{}],\"mutates_layout\":[{}],\"frozen_regions\":[{}]}}",
                json_escape(&function.name),
                strings(&function.capabilities.iter().cloned().collect::<Vec<_>>()),
                strings(&effects(ColumnAccess::Read)),
                strings(&effects(ColumnAccess::Write)),
                strings(&layout_regions),
                strings(&frozen)
            )
            .unwrap();
        }
        out.push_str("\n  ],\n  \"pipelines\": [");
        for (pipeline_index, pipeline) in dir.pipelines.iter().enumerate() {
            if pipeline_index > 0 {
                out.push(',');
            }
            let waves = pipeline
                .waves
                .iter()
                .map(|wave| {
                    format!(
                        "[{}]",
                        wave.iter()
                            .filter_map(|step| pipeline.step_labels.get(*step))
                            .map(|label| format!("\"{}\"", json_escape(label)))
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                out,
                "\n    {{\"name\":\"{}\",\"waves\":[{}]}}",
                json_escape(&pipeline.name),
                waves
            )
            .unwrap();
        }
        out.push_str("\n  ]");
    }
    out.push_str(",\n  \"diagnostics\": [");
    for (index, diag) in diags.items().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write!(
            out,
            "\n    {{\"code\":\"{}\",\"severity\":\"{}\",\"message\":\"{}\",\"line\":{},\"column\":{}}}",
            json_escape(&diag.code),
            diag.severity.as_str(),
            json_escape(&diag.message),
            diag.span.line,
            diag.span.col
        )
        .unwrap();
    }
    if !diags.is_empty() {
        out.push('\n');
    }
    out.push_str("  ]\n}");
    out
}

fn cmd_fix(args: &[String]) {
    let mut path = None;
    let mut apply = false;
    for arg in args {
        match arg.as_str() {
            "--apply" => apply = true,
            s if s.starts_with('-') => {
                eprintln!("error: unknown fix flag `{s}`");
                process::exit(2);
            }
            s => {
                if path.replace(s).is_some() {
                    eprintln!("error: `fix` accepts exactly one `.dk` file");
                    process::exit(2);
                }
            }
        }
    }
    let Some(path) = path else {
        eprintln!("error: `dekker0 fix` requires a `.dk` file");
        process::exit(2);
    };
    if !path.ends_with(".dk") {
        eprintln!("error: `dekker0 fix` only accepts a `.dk` source file");
        process::exit(2);
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            eprintln!("error: `dekker0 fix` refuses to replace a symbolic link");
            process::exit(2);
        }
        Ok(metadata) if !metadata.is_file() => {
            eprintln!("error: `dekker0 fix` requires a regular `.dk` file");
            process::exit(2);
        }
        Err(error) => {
            eprintln!("error: failed to inspect `{path}`: {error}");
            process::exit(1);
        }
        _ => {}
    }

    let original = read_source(path);
    let baseline = analyze_source(&original);
    let Ok(canonical) = format_source(&original) else {
        let parse_diags = analyze_source(&original);
        eprint_diags(&parse_diags, path);
        process::exit(1);
    };
    let canonical_diags = analyze_source(&canonical);
    let (renamed, renames, skipped) = plan_safe_renames(&canonical, &canonical_diags, path);
    let proposed = match format_source(&renamed) {
        Ok(formatted) => formatted,
        Err(diags) => {
            eprint_diags(&diags, path);
            process::exit(1);
        }
    };
    let proposed_diags = analyze_source(&proposed);
    if introduces_errors(&baseline, &proposed_diags) {
        eprintln!("error: refusing fix because the proposed output introduces compiler errors");
        eprint_diags(&proposed_diags, path);
        process::exit(1);
    }

    if renames.is_empty() && original == proposed {
        println!("No formatting or safe DK-E012 rename changes for `{path}`.");
        for (name, reason) in skipped {
            println!("  skip `{name}`: {reason}");
        }
    } else {
        println!(
            "{} plan for `{path}`:",
            if apply { "Applying" } else { "Dry-run" }
        );
        if original != proposed {
            println!(
                "  canonical formatting: {}",
                if apply { "will be applied" } else { "planned" }
            );
        }
        for (old, new) in &renames {
            println!("  rename `{old}` -> `{new}`");
        }
        for (name, reason) in skipped {
            println!("  skip `{name}`: {reason}");
        }
        if !apply {
            println!("Run `dekker0 fix {path} --apply` to write the proposed result atomically.");
            return;
        }
        if let Err(err) = apply_verified_fix(Path::new(path), &original, &proposed, &baseline) {
            eprintln!("error: failed to apply verified fix for `{path}`: {err}");
            process::exit(1);
        }
        println!("Updated `{path}`.");
    }
}

fn analyze_source(source: &str) -> DiagnosticBag {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(source, &mut diags);
    let _ = lower_to_dir(&module, &mut diags);
    diags
}

fn diagnostic_name_and_replacement(diag: &Diagnostic) -> Option<(String, String)> {
    if diag.code != "DK-E012" {
        return None;
    }
    let marker = "rename to `";
    let start = diag.message.find(marker)? + marker.len();
    let rest = &diag.message[start..];
    let end = rest.find('`')?;
    let new_name = &rest[..end];
    let first_tick = diag.message.find('`')?;
    let old_start = first_tick + 1;
    let old_end = diag.message[old_start..].find('`')? + old_start;
    Some((
        diag.message[old_start..old_end].to_string(),
        new_name.to_string(),
    ))
}

fn valid_local_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric())
}

type SafeRenamePlan = (String, Vec<(String, String)>, Vec<(String, &'static str)>);

fn plan_safe_renames(source: &str, diags: &DiagnosticBag, filename: &str) -> SafeRenamePlan {
    let mut parse_diags = DiagnosticBag::new();
    let module = parse_module(source, &mut parse_diags);
    if parse_diags.has_errors() {
        return (
            source.to_string(),
            Vec::new(),
            vec![("<source>".to_string(), "source could not be parsed cleanly")],
        );
    }
    let mut lexical_diags = DiagnosticBag::new();
    let tokens = lex(source, &mut lexical_diags);
    if lexical_diags.has_errors() {
        return (
            source.to_string(),
            Vec::new(),
            vec![(
                "<source>".to_string(),
                "lexical diagnostics make rewriting unsafe",
            )],
        );
    }
    let identifiers: Vec<_> = tokens
        .iter()
        .filter_map(|token| match &token.kind {
            TokenKind::Ident(name) => Some((name.as_str(), token.span)),
            _ => None,
        })
        .collect();
    let mut edits = Vec::<(usize, usize, String)>::new();
    let mut completed = Vec::new();
    let mut skipped = Vec::new();
    let mut claimed = BTreeSet::new();

    for diag in diags.items().iter().filter(|d| d.code == "DK-E012") {
        let Some((old_name, new_name)) = diagnostic_name_and_replacement(diag) else {
            skipped.push(("<unknown>".to_string(), "diagnostic has no concrete rename"));
            continue;
        };
        if !valid_local_name(&new_name) || new_name == old_name {
            skipped.push((
                old_name,
                "suggested name is not a valid distinct local identifier",
            ));
            continue;
        }
        if identifiers.iter().any(|(name, _)| *name == new_name) {
            skipped.push((old_name, "suggested name already exists in the source"));
            continue;
        }

        let mut candidates = Vec::<(usize, Span, bool)>::new();
        for (fn_index, function) in module.functions.iter().enumerate() {
            for param in &function.params {
                if param.name == old_name {
                    candidates.push((fn_index, param.span, true));
                }
            }
            if let FnBody::Block(stmts) = &function.body {
                let mut declarations = Vec::new();
                collect_local_declarations(stmts, &module, source, &tokens, &mut declarations);
                for (name, span) in declarations {
                    if name == old_name {
                        candidates.push((fn_index, span, false));
                    }
                }
            }
        }
        if candidates.len() != 1 {
            skipped.push((old_name, "binding is not a unique function parameter/local"));
            continue;
        }
        let (fn_index, declaration_span, is_param) = candidates[0];
        if !span_matches_ident(declaration_span, &old_name, &identifiers) {
            skipped.push((old_name, "binding token could not be verified exactly"));
            continue;
        }

        let function = &module.functions[fn_index];
        let mut refs = Vec::<(String, Span)>::new();
        let mut bindings = Vec::<String>::new();
        for param in &function.params {
            bindings.push(param.name.clone());
        }
        for contract in &function.contracts {
            if let Some(expr) = contract.expr {
                collect_expr_names_and_refs(expr, &module, &mut bindings, &mut refs);
            }
            for &extra in &contract.extra_exprs {
                collect_expr_names_and_refs(extra, &module, &mut bindings, &mut refs);
            }
        }
        if let FnBody::Block(stmts) = &function.body {
            collect_function_names_and_refs(stmts, &module, &mut bindings, &mut refs);
        }
        if bindings.iter().filter(|name| *name == &old_name).count() != 1 {
            skipped.push((
                old_name,
                "same-name shadowing or binding makes references ambiguous",
            ));
            continue;
        }
        if bindings.contains(&new_name) {
            skipped.push((
                old_name,
                "suggested name collides with a binding in the function",
            ));
            continue;
        }

        let expected_refs: BTreeSet<(u32, u32)> = refs
            .iter()
            .filter(|(name, _)| name == &old_name)
            .map(|(_, span)| (span.start, span.end))
            .collect();
        let actual: Vec<_> = identifiers
            .iter()
            .filter(|(name, _)| *name == old_name)
            .map(|(_, span)| *span)
            .collect();
        let allowed: BTreeSet<(u32, u32)> = expected_refs
            .iter()
            .copied()
            .chain(std::iter::once((
                declaration_span.start,
                declaration_span.end,
            )))
            .collect();
        if actual.len() != allowed.len()
            || actual
                .iter()
                .any(|span| !allowed.contains(&(span.start, span.end)))
        {
            skipped.push((
                old_name,
                "references include out-of-scope or non-binding identifier occurrences",
            ));
            continue;
        }
        if !is_param && expected_refs.is_empty() && actual.len() != 1 {
            skipped.push((old_name, "local references could not be resolved safely"));
            continue;
        }

        let edit_key = (declaration_span.start, declaration_span.end);
        if !claimed.insert(edit_key) {
            continue;
        }
        edits.push((
            declaration_span.start as usize,
            declaration_span.end as usize,
            new_name.clone(),
        ));
        for (name, span) in refs {
            if name == old_name
                && span.start != declaration_span.start
                && claimed.insert((span.start, span.end))
            {
                edits.push((span.start as usize, span.end as usize, new_name.clone()));
            }
        }
        completed.push((old_name, new_name));
    }

    let mut target_counts = BTreeMap::<String, usize>::new();
    for (_, target) in &completed {
        *target_counts.entry(target.clone()).or_default() += 1;
    }
    completed.retain(|(old, target)| {
        if target_counts[target] > 1 {
            skipped.push((old.clone(), "another planned rename has the same target"));
            false
        } else {
            true
        }
    });
    edits.retain(|(_, _, target)| target_counts[target] == 1);
    edits.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    let mut output = source.to_string();
    for (start, end, replacement) in edits {
        if start > end
            || end > output.len()
            || !output.is_char_boundary(start)
            || !output.is_char_boundary(end)
        {
            return (
                source.to_string(),
                Vec::new(),
                vec![(
                    "<source>".to_string(),
                    "source spans are not valid UTF-8 token boundaries",
                )],
            );
        }
        output.replace_range(start..end, &replacement);
    }
    let _ = filename;
    (output, completed, skipped)
}

fn span_matches_ident(span: Span, name: &str, identifiers: &[(&str, Span)]) -> bool {
    identifiers
        .iter()
        .any(|(ident, token_span)| *ident == name && *token_span == span)
}

fn collect_local_declarations(
    stmts: &[StmtId],
    module: &Module,
    source: &str,
    tokens: &[dekker_front::lexer::Token],
    out: &mut Vec<(String, Span)>,
) {
    for &sid in stmts {
        match module.arena.stmt(sid) {
            Stmt::VarDecl { name, .. } => {
                let name = module.arena.text.resolve(*name).to_string();
                if let Some(span) =
                    local_decl_token_span(source, tokens, module.arena.stmt_span(sid), &name)
                {
                    out.push((name, span));
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_local_declarations(then_body, module, source, tokens, out);
                collect_local_declarations(else_body, module, source, tokens, out);
            }
            Stmt::With {
                body, else_body, ..
            } => {
                collect_local_declarations(body, module, source, tokens, out);
                collect_local_declarations(else_body, module, source, tokens, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    collect_local_declarations(&arm.body, module, source, tokens, out);
                }
            }
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => {
                collect_local_declarations(body, module, source, tokens, out);
            }
            Stmt::For {
                init, step, body, ..
            } => {
                if let Some(stmt) = init {
                    collect_local_declarations(&[*stmt], module, source, tokens, out);
                }
                if let Some(stmt) = step {
                    collect_local_declarations(&[*stmt], module, source, tokens, out);
                }
                collect_local_declarations(body, module, source, tokens, out);
            }
            _ => {}
        }
    }
}

fn local_decl_token_span(
    _source: &str,
    tokens: &[dekker_front::lexer::Token],
    stmt_span: Span,
    name: &str,
) -> Option<Span> {
    let mut before_initializer = Vec::new();
    for token in tokens
        .iter()
        .filter(|token| token.span.start >= stmt_span.start)
    {
        match token.kind {
            TokenKind::Eq => {
                let candidate = before_initializer.iter().rev().find_map(
                    |token: &&dekker_front::lexer::Token| match &token.kind {
                        TokenKind::Ident(ident) if ident == name => Some(token.span),
                        _ => None,
                    },
                );
                return candidate;
            }
            TokenKind::Semi | TokenKind::RBrace => return None,
            _ => before_initializer.push(token),
        }
    }
    None
}

fn collect_function_names_and_refs(
    stmts: &[StmtId],
    module: &Module,
    bindings: &mut Vec<String>,
    refs: &mut Vec<(String, Span)>,
) {
    for &sid in stmts {
        if let Some(contracts) = module.arena.loop_contracts.get(&sid) {
            for c in contracts {
                if let Some(expr) = c.expr {
                    collect_expr_names_and_refs(expr, module, bindings, refs);
                }
                for &extra in &c.extra_exprs {
                    collect_expr_names_and_refs(extra, module, bindings, refs);
                }
            }
        }
        match module.arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                bindings.push(module.arena.text.resolve(*name).to_string());
                collect_expr_names_and_refs(*init, module, bindings, refs);
            }
            Stmt::Assign { target, value, .. } => {
                collect_expr_names_and_refs(*target, module, bindings, refs);
                collect_expr_names_and_refs(*value, module, bindings, refs);
            }
            Stmt::ExprStmt(expr) | Stmt::Return(Some(expr)) => {
                collect_expr_names_and_refs(*expr, module, bindings, refs);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_expr_names_and_refs(*cond, module, bindings, refs);
                collect_function_names_and_refs(then_body, module, bindings, refs);
                collect_function_names_and_refs(else_body, module, bindings, refs);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                bindings.push(module.arena.text.resolve(*var).to_string());
                collect_expr_names_and_refs(*init, module, bindings, refs);
                collect_function_names_and_refs(body, module, bindings, refs);
                collect_function_names_and_refs(else_body, module, bindings, refs);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_names_and_refs(*scrutinee, module, bindings, refs);
                for arm in arms {
                    match arm.pattern {
                        dekker_front::ast::SwitchPattern::Expr(pattern) => {
                            collect_expr_names_and_refs(pattern, module, bindings, refs);
                        }
                        _ => {
                            if let Some(sym) = arm.pattern.binding() {
                                bindings.push(module.arena.text.resolve(sym).to_string());
                            }
                        }
                    }
                    collect_function_names_and_refs(&arm.body, module, bindings, refs);
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_names_and_refs(*cond, module, bindings, refs);
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(stmt) = init {
                    collect_function_names_and_refs(&[*stmt], module, bindings, refs);
                }
                if let Some(expr) = cond {
                    collect_expr_names_and_refs(*expr, module, bindings, refs);
                }
                if let Some(stmt) = step {
                    collect_function_names_and_refs(&[*stmt], module, bindings, refs);
                }
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                bindings.push(module.arena.text.resolve(*var).to_string());
                collect_expr_names_and_refs(*start, module, bindings, refs);
                collect_expr_names_and_refs(*end, module, bindings, refs);
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::Foreach {
                var,
                region_expr,
                reductions,
                body,
                ..
            } => {
                bindings.push(module.arena.text.resolve(*var).to_string());
                for r in reductions {
                    refs.push((module.arena.text.resolve(r.acc).to_string(), r.span));
                }
                collect_expr_names_and_refs(*region_expr, module, bindings, refs);
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_expr_names_and_refs(*region_expr, module, bindings, refs);
                collect_function_names_and_refs(body, module, bindings, refs);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_names_and_refs(
    id: dekker_front::ast::ExprId,
    module: &Module,
    bindings: &mut Vec<String>,
    refs: &mut Vec<(String, Span)>,
) {
    let span = module.arena.expr_span(id);
    match module.arena.expr(id) {
        Expr::Ident(sym) => refs.push((module.arena.text.resolve(*sym).to_string(), span)),
        Expr::OutVar(sym) => {
            bindings.push(module.arena.text.resolve(*sym).to_string());
        }
        Expr::IsPattern {
            scrutinee, binding, ..
        } => {
            if let Some(sym) = binding {
                bindings.push(module.arena.text.resolve(*sym).to_string());
            }
            collect_expr_names_and_refs(*scrutinee, module, bindings, refs);
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner) => {
            collect_expr_names_and_refs(*inner, module, bindings, refs);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_names_and_refs(*lhs, module, bindings, refs);
            collect_expr_names_and_refs(*rhs, module, bindings, refs);
        }
        Expr::Call { callee, args } => {
            collect_expr_names_and_refs(*callee, module, bindings, refs);
            for arg in args {
                collect_expr_names_and_refs(*arg, module, bindings, refs);
            }
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            collect_expr_names_and_refs(*base, module, bindings, refs)
        }
        Expr::NumericConversion { receiver, .. } => {
            collect_expr_names_and_refs(*receiver, module, bindings, refs)
        }
        Expr::BitIndex { base, bit } => {
            collect_expr_names_and_refs(*base, module, bindings, refs);
            collect_expr_names_and_refs(*bit, module, bindings, refs);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_names_and_refs(*base, module, bindings, refs);
            collect_expr_names_and_refs(*hi, module, bindings, refs);
            collect_expr_names_and_refs(*lo, module, bindings, refs);
        }
        Expr::StructLit { fields, .. } => {
            for (_, value) in fields {
                collect_expr_names_and_refs(*value, module, bindings, refs);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_names_and_refs(*scrutinee, module, bindings, refs);
            for arm in arms {
                match arm.pattern {
                    dekker_front::ast::SwitchPattern::Expr(pattern) => {
                        collect_expr_names_and_refs(pattern, module, bindings, refs);
                    }
                    _ => {
                        if let Some(sym) = arm.pattern.binding() {
                            bindings.push(module.arena.text.resolve(sym).to_string());
                        }
                    }
                }
                collect_expr_names_and_refs(arm.value, module, bindings, refs);
            }
        }
        Expr::Query { source, stages } => {
            collect_expr_names_and_refs(*source, module, bindings, refs);
            for stage in stages {
                if let Some(rhs) = stage.rhs_region {
                    collect_expr_names_and_refs(rhs, module, bindings, refs);
                }
                bindings.push(module.arena.text.resolve(stage.lambda_param).to_string());
                if let Some(sp) = stage.second_param {
                    bindings.push(module.arena.text.resolve(sp).to_string());
                }
                collect_expr_names_and_refs(stage.lambda_body, module, bindings, refs);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_expr_names_and_refs(*e, module, bindings, refs);
                }
            }
        }
        Expr::Lambda { params, body } => {
            for p in params {
                bindings.push(module.arena.text.resolve(p.name).to_string());
            }
            match body {
                dekker_front::ast::LambdaBody::Expr(e) => {
                    collect_expr_names_and_refs(*e, module, bindings, refs);
                }
                dekker_front::ast::LambdaBody::Block(stmts) => {
                    collect_function_names_and_refs(stmts, module, bindings, refs);
                }
            }
        }
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => {}
    }
}

fn introduces_errors(before: &DiagnosticBag, after: &DiagnosticBag) -> bool {
    let mut existing = BTreeMap::<(String, String, String), usize>::new();
    for diagnostic in before
        .items()
        .iter()
        .filter(|d| d.severity == Severity::Error)
    {
        *existing
            .entry((
                diagnostic.code.clone(),
                diagnostic.category.clone(),
                diagnostic.message.clone(),
            ))
            .or_default() += 1;
    }
    for diagnostic in after
        .items()
        .iter()
        .filter(|d| d.severity == Severity::Error)
    {
        let key = (
            diagnostic.code.clone(),
            diagnostic.category.clone(),
            diagnostic.message.clone(),
        );
        let Some(count) = existing.get_mut(&key) else {
            return true;
        };
        if *count == 0 {
            return true;
        }
        *count -= 1;
    }
    false
}

static FIX_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn atomic_replace(path: &Path, expected_contents: &[u8], contents: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let initial_metadata = fs::symlink_metadata(path)?;
    if initial_metadata.file_type().is_symlink() {
        return Err(std::io::Error::other("refusing to replace a symbolic link"));
    }
    if !initial_metadata.is_file() {
        return Err(std::io::Error::other("target is not a regular file"));
    }
    if fs::read(path)? != expected_contents {
        return Err(std::io::Error::other(
            "file changed after the fix plan was created",
        ));
    }
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    let permissions = Some(initial_metadata.permissions());
    let (temp_path, mut file) = loop {
        let serial = FIX_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.dekker-fix-{}-{serial}.tmp",
            process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        if let Some(permissions) = permissions {
            fs::set_permissions(&temp_path, permissions)?;
        }
        drop(file);
        let current_metadata = fs::symlink_metadata(path)?;
        if current_metadata.file_type().is_symlink() || !current_metadata.is_file() {
            return Err(std::io::Error::other(
                "target changed type while the fix was being prepared",
            ));
        }
        if fs::read(path)? != expected_contents {
            return Err(std::io::Error::other(
                "file changed while the fix was being prepared",
            ));
        }
        // The check and rename cannot be made atomic with portable safe Rust.
        fs::rename(&temp_path, path)?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn apply_verified_fix(
    path: &Path,
    original: &str,
    proposed: &str,
    baseline: &DiagnosticBag,
) -> Result<(), String> {
    atomic_replace(path, original.as_bytes(), proposed.as_bytes())
        .map_err(|error| error.to_string())?;
    let verification = (|| {
        let written = fs::read_to_string(path).map_err(|error| error.to_string())?;
        if written != proposed {
            return Err("written contents do not match the planned output".to_string());
        }
        let written_diags = analyze_source(&written);
        if introduces_errors(baseline, &written_diags) {
            return Err("post-write compiler verification found new errors".to_string());
        }
        if fs::read_to_string(path).map_err(|error| error.to_string())? != written {
            return Err("file changed during post-write compiler verification".to_string());
        }
        Ok(())
    })();
    if let Err(error) = verification {
        return match atomic_replace(path, proposed.as_bytes(), original.as_bytes()) {
            Ok(()) => Err(format!("{error}; original file was restored")),
            Err(rollback) => Err(format!(
                "{error}; rollback also failed ({rollback}); inspect `{}` immediately",
                path.display()
            )),
        };
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct BuildArgs<'a> {
    file: &'a str,
    out_path: Option<String>,
    header_path: Option<String>,
    proofs_path: Option<String>,
    emit_mode: &'a str,
    release_mode: bool,
    prove_elide: bool,
    no_line: bool,
    single_thread_deterministic: bool,
}

fn parse_build_args(args: &[String]) -> Result<BuildArgs<'_>, String> {
    let mut file: Option<&str> = None;
    let mut out_path: Option<String> = None;
    let mut header_path: Option<String> = None;
    let mut proofs_path: Option<String> = None;
    let mut emit_mode = "c23";
    let mut release_mode = false;
    let mut prove_elide = false;
    let mut no_line = false;
    let mut single_thread_deterministic = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                if i < args.len() {
                    out_path = Some(args[i].clone());
                }
            }
            "--header" => {
                i += 1;
                if i < args.len() {
                    header_path = Some(args[i].clone());
                }
            }
            "--proofs" => {
                i += 1;
                if i < args.len() {
                    proofs_path = Some(args[i].clone());
                }
            }
            "--release" => release_mode = true,
            "--prove-elide" => prove_elide = true,
            "--no-line" => no_line = true,
            "--single-thread-deterministic" => single_thread_deterministic = true,
            s if s.starts_with("--emit=") => {
                emit_mode = &s["--emit=".len()..];
            }
            s if !s.starts_with('-') => {
                file = Some(s);
            }
            other => {
                return Err(format!("unknown build flag `{other}`"));
            }
        }
        i += 1;
    }

    if !matches!(emit_mode, "c23" | "c-lib" | "dmeta") {
        return Err(format!(
            "Stage 0 (`dekker0`) supports `--emit=c23`, `--emit=c-lib`, and `--emit=dmeta` (Tier 1 direct machine code begins in Stage 1 `dekker1`); got `--emit={emit_mode}`"
        ));
    }

    let file = file.ok_or_else(|| {
        "`dekker0 build` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })?;

    Ok(BuildArgs {
        file,
        out_path,
        header_path,
        proofs_path,
        emit_mode,
        release_mode,
        prove_elide,
        no_line,
        single_thread_deterministic,
    })
}

fn build_dmeta_dep_links(deps: &[dekker_dir::manifest::DependencyProofRoot]) -> Vec<DmetaDepLink> {
    deps.iter()
        .map(|d| DmetaDepLink {
            package: d.package.clone(),
            version: d.version.clone(),
            dmeta_sha256: d.dmeta_sha256.clone(),
            proof_merkle_root: d.proof_merkle_root.clone().unwrap_or_default(),
            capabilities: d.capabilities.clone(),
        })
        .collect()
}

fn cmd_build(args: &[String]) {
    let parsed = match parse_build_args(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(parsed.file, &mut diags) else {
        eprint_diags(&diags, parsed.file);
        process::exit(1);
    };
    let dir = lower_to_dir(&target.module, &mut diags);

    if diags.has_errors() {
        eprint_diags(&diags, &target.display_label);
        process::exit(1);
    }

    let report = verify_module_with_mode(
        &target.module,
        &dir,
        SolverBackend::Auto,
        VerifyMode::Release,
    );

    if parsed.release_mode && (report.has_failures() || report.has_unimplemented()) {
        eprint!(
            "{}",
            render_prove_human(&report, &target.display_label, &target.module)
        );
        eprintln!(
            "error: `--release` build failed closed for `{}` (status: {})",
            target.display_label,
            report.overall_status()
        );
        process::exit(1);
    }

    if parsed.emit_mode == "dmeta" {
        let (own_root, _dep_root, proof_root) =
            compute_proof_merkle_roots(&dir, &report, &target.deps);
        let dep_links = build_dmeta_dep_links(&target.deps);
        let proof_verified =
            !report.has_failures() && !report.has_unimplemented() && !report.has_checked_traps();
        let bytes = encode_dmeta(
            &target.module,
            &dir,
            &target.package_name,
            &target.package_version,
            own_root,
            proof_root,
            report.obligations.len() as u32,
            proof_verified,
            &dep_links,
        );
        let dmeta_path = parsed
            .out_path
            .unwrap_or_else(|| format!("{}.dmeta", target.artifact_stem));
        write_output_bytes(&dmeta_path, &bytes);
        eprintln!(
            "Wrote `.dmeta` interface & proof-chain artifact to `{}` ({} bytes, status: {})",
            dmeta_path,
            bytes.len(),
            report.overall_status()
        );
        if let Some(p_file) = parsed.proofs_path {
            let proofs = emit_verified_proofs_json_with_deps(
                &target.module,
                &dir,
                &report,
                &target.package_name,
                "",
                &target.deps,
            );
            write_output_file(&p_file, &proofs);
            eprintln!(
                "Wrote SMT-verified proof manifest to `{}` (status: {}, deps: {})",
                p_file,
                report.overall_status(),
                target.deps.len()
            );
        }
        return;
    }

    let library_mode = parsed.emit_mode == "c-lib";
    let proven_ops = if parsed.release_mode || parsed.prove_elide {
        Some(report.proven_ops.clone())
    } else {
        None
    };
    let opts = C23EmitOptions {
        source_file: if parsed.no_line {
            None
        } else {
            target.single_source_file.clone()
        },
        library_mode,
        single_thread_deterministic: parsed.single_thread_deterministic,
        proven_ops,
    };
    let c23 = emit_c23_with_options(&target.module, &dir, &opts);

    let proofs = emit_verified_proofs_json_with_deps(
        &target.module,
        &dir,
        &report,
        &target.package_name,
        &c23,
        &target.deps,
    );

    if library_mode {
        let header = emit_c_header(&target.module, &dir, &target.artifact_stem);
        let resolved_header = parsed.header_path.or_else(|| {
            parsed.out_path.as_deref().map(|p| {
                Path::new(p)
                    .with_extension("h")
                    .to_string_lossy()
                    .into_owned()
            })
        });
        if let Some(h_file) = resolved_header {
            write_output_file(&h_file, &header);
            eprintln!(
                "Wrote C ABI header to `{}` ({} bytes)",
                h_file,
                header.len()
            );
        } else {
            println!(
                "/* === PUBLIC C ABI HEADER ({}.h) === */",
                target.artifact_stem
            );
            print!("{}", header);
        }
    }

    if let Some(out_file) = parsed.out_path {
        write_output_file(&out_file, &c23);
        eprintln!("Wrote C23 output to `{}` ({} bytes)", out_file, c23.len());
    } else {
        print!("{}", c23);
    }

    if let Some(p_file) = parsed.proofs_path {
        write_output_file(&p_file, &proofs);
        eprintln!(
            "Wrote SMT-verified proof manifest to `{}` (status: {}, deps: {})",
            p_file,
            report.overall_status(),
            target.deps.len()
        );
    }

    if !parsed.release_mode && report.has_failures() {
        eprintln!(
            "warning: `{}` built, but formal verification status is {} (use `dekker0 prove` for the fail-closed report)",
            target.display_label,
            report.overall_status()
        );
    }
}

fn write_output_file(path: &str, contents: &str) {
    write_output_bytes(path, contents.as_bytes());
}

fn write_output_bytes(path: &str, contents: &[u8]) {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if let Err(err) = fs::write(path, contents) {
        eprintln!("error: failed to write `{}`: {}", path, err);
        process::exit(1);
    }
}

fn has_runnable_entry(module: &Module, dir: &DirModule) -> bool {
    dir.fn_index.contains_key("Main")
        || module.functions.iter().any(|f| f.name == "Main")
        || (module.syntax_style == SyntaxStyle::Clean
            && (module
                .functions
                .iter()
                .any(|f| f.name == "main" || f.name == "Main")
                || !module.verifies.is_empty()
                || !module.top_stmts.is_empty()))
}

fn cmd_run(args: &[String]) {
    let exit_code = cmd_run_inner(args);
    process::exit(exit_code);
}

fn cmd_run_inner(args: &[String]) -> i32 {
    let mut file: Option<&str> = None;
    let mut cc_override: Option<String> = None;
    let mut runtime_dir_override: Option<PathBuf> = None;
    let mut build_dir_override: Option<PathBuf> = None;
    let mut release_mode = false;
    let mut prove_elide = false;
    let mut no_line = false;
    let mut single_thread_deterministic = false;
    let mut program_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            program_args.extend(args[i + 1..].iter().cloned());
            break;
        }
        match args[i].as_str() {
            "--cc" => {
                i += 1;
                if i < args.len() {
                    cc_override = Some(args[i].clone());
                }
            }
            "--runtime-dir" => {
                i += 1;
                if i < args.len() {
                    runtime_dir_override = Some(PathBuf::from(&args[i]));
                }
            }
            "--build-dir" => {
                i += 1;
                if i < args.len() {
                    build_dir_override = Some(PathBuf::from(&args[i]));
                }
            }
            "--release" => release_mode = true,
            "--prove-elide" => prove_elide = true,
            "--no-line" => no_line = true,
            "--single-thread-deterministic" => single_thread_deterministic = true,
            s if !s.starts_with('-') => {
                file = Some(s);
            }
            other => {
                eprintln!("error: unknown run flag `{}`", other);
                return 2;
            }
        }
        i += 1;
    }

    let Some(path) = file else {
        eprintln!("error: `dekker0 run` requires a `<file.dk|file.bck|dekker.toml>` target");
        return 2;
    };

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(path, &mut diags) else {
        eprint_diags(&diags, path);
        return 1;
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if diags.has_errors() {
        eprint_diags(&diags, &target.display_label);
        return 1;
    }
    if !has_runnable_entry(&target.module, &dir) {
        if target.module.syntax_style == SyntaxStyle::Clean {
            eprintln!(
                "error: `{}` does not define a runnable entry point (`fn main`, `verify` block, or script statements)",
                target.display_label
            );
        } else {
            eprintln!(
                "error: `{}` does not define an entry point `Main()`",
                target.display_label
            );
        }
        return 1;
    }

    let pre_report = if release_mode || prove_elide {
        let rep = verify_module_with_mode(
            &target.module,
            &dir,
            SolverBackend::Auto,
            VerifyMode::Release,
        );
        if release_mode && (rep.has_failures() || rep.has_unimplemented()) {
            eprint!(
                "{}",
                render_prove_human(&rep, &target.display_label, &target.module)
            );
            eprintln!(
                "error: `--release` run failed closed for `{}` (status: {})",
                target.display_label,
                rep.overall_status()
            );
            return 1;
        }
        Some(rep)
    } else {
        None
    };

    let opts = C23EmitOptions {
        source_file: if no_line {
            None
        } else {
            target.single_source_file.clone()
        },
        library_mode: false,
        single_thread_deterministic,
        proven_ops: pre_report.as_ref().map(|r| r.proven_ops.clone()),
    };
    let c23 = emit_c23_with_options(&target.module, &dir, &opts);
    let stem = &target.artifact_stem;

    let run_dir = match RunBuildDir::resolve(build_dir_override) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("error: {}", err);
            return 1;
        }
    };
    let build_dir = run_dir.path();

    let c_path = build_dir.join(format!("{}.c", stem));
    let bin_name = if cfg!(windows) {
        format!("{}.exe", stem)
    } else {
        stem.to_string()
    };
    let bin_path = build_dir.join(bin_name);
    let proofs_path = build_dir.join(format!("{}.proofs.json", stem));

    if let Err(err) = run_dir.write_artifact(&c_path, c23.as_bytes()) {
        eprintln!("error: failed to write `{}`: {}", c_path.display(), err);
        return 1;
    }
    let report = pre_report.unwrap_or_else(|| {
        verify_module_with_mode(&target.module, &dir, SolverBackend::Auto, VerifyMode::Dev)
    });
    let proofs = emit_verified_proofs_json_with_deps(
        &target.module,
        &dir,
        &report,
        &target.package_name,
        &c23,
        &target.deps,
    );
    if let Err(err) = run_dir.write_artifact(&proofs_path, proofs.as_bytes()) {
        eprintln!(
            "error: failed to write `{}`: {}",
            proofs_path.display(),
            err
        );
        return 1;
    }

    let runtime_dir = runtime_dir_override.unwrap_or_else(locate_runtime_dir);
    let cc = cc_override.unwrap_or_else(detect_c_compiler);

    let is_msvc = Path::new(&cc)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("cl") || n.eq_ignore_ascii_case("cl.exe"));

    let mut cmd = Command::new(&cc);
    if is_msvc {
        let obj_path = build_dir.join(format!("{}.obj", stem));
        cmd.arg("/nologo")
            .arg("/std:c11")
            .arg("/O2")
            .arg("/W4")
            .arg(format!("/I{}", runtime_dir.display()))
            .arg(&c_path)
            .arg(format!("/Fo:{}", obj_path.display()))
            .arg(format!("/Fe:{}", bin_path.display()));
    } else {
        cmd.arg("-std=c11")
            .arg("-O2")
            .arg("-Wall")
            .arg("-Wextra")
            .arg("-Wpedantic")
            .args(if cfg!(unix) { &["-pthread"][..] } else { &[] })
            .arg("-I")
            .arg(&runtime_dir)
            .arg(&c_path)
            .arg("-o")
            .arg(&bin_path);
    }

    eprintln!(
        "Compiling `{}` via `{}` (runtime: `{}`)...",
        c_path.display(),
        cc,
        runtime_dir.display()
    );
    let status = match cmd.status() {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to invoke C compiler `{}`: {} (hint: pass `--cc <clang|gcc|cl>`)",
                cc, err
            );
            return 1;
        }
    };
    if !status.success() {
        eprintln!("error: C23 compilation failed with status {}", status);
        return 1;
    }

    eprintln!("Running `{}`...\n", bin_path.display());
    let run_status = match Command::new(&bin_path).args(&program_args).status() {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to run `{}`: {}", bin_path.display(), err);
            return 1;
        }
    };
    run_status.code().unwrap_or(1)
}

static RUN_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);
const RUN_DIR_MAX_ATTEMPTS: usize = 64;

/// RAII build directory handle for `dekker0 run`.
///
/// Uses a freshly created private per-run directory under `env::temp_dir()` by default
/// (cleaned up automatically on drop), or preserves an explicit caller-provided directory
/// from `--build-dir` / `DEKKER_BUILD_DIR`.
struct RunBuildDir {
    path: PathBuf,
    cleanup: bool,
}

impl RunBuildDir {
    fn resolve(build_dir_override: Option<PathBuf>) -> std::io::Result<Self> {
        let env_dir = env::var("DEKKER_BUILD_DIR").ok();
        Self::resolve_with_env(build_dir_override, env_dir.as_deref())
    }

    fn resolve_with_env(
        build_dir_override: Option<PathBuf>,
        env_build_dir: Option<&str>,
    ) -> std::io::Result<Self> {
        let explicit = build_dir_override.or_else(|| {
            env_build_dir
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
        if let Some(dir) = explicit {
            fs::create_dir_all(&dir).map_err(|err| {
                std::io::Error::new(
                    err.kind(),
                    format!(
                        "failed to create build directory `{}`: {}",
                        dir.display(),
                        err
                    ),
                )
            })?;
            return Ok(Self {
                path: dir,
                cleanup: false,
            });
        }
        Self::create_private_in(&env::temp_dir())
    }

    fn create_private_in(base_dir: &Path) -> std::io::Result<Self> {
        let pid = process::id();
        Self::create_private_with_names(base_dir, |_| {
            let counter = RUN_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            format!("dekker0-run-{pid}-{counter}-{nanos}")
        })
    }

    fn create_private_with_names<F>(base_dir: &Path, mut next_name: F) -> std::io::Result<Self>
    where
        F: FnMut(usize) -> String,
    {
        let builder = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new()
            }
        };
        for attempt in 0..RUN_DIR_MAX_ATTEMPTS {
            let candidate = base_dir.join(next_name(attempt));
            match builder.create(&candidate) {
                Ok(()) => {
                    return Ok(Self {
                        path: candidate,
                        cleanup: true,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(std::io::Error::new(
                        err.kind(),
                        format!(
                            "failed to create private run directory `{}`: {}",
                            candidate.display(),
                            err
                        ),
                    ));
                }
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "failed to create unique private run directory under `{}` after {} attempts",
                base_dir.display(),
                RUN_DIR_MAX_ATTEMPTS
            ),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write_artifact(&self, path: &Path, contents: &[u8]) -> std::io::Result<()> {
        if self.cleanup {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?;
            file.write_all(contents)
        } else {
            match fs::symlink_metadata(path) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(std::io::Error::other(format!(
                            "refusing to write through symbolic link `{}`",
                            path.display()
                        )));
                    }
                    if !meta.is_file() {
                        return Err(std::io::Error::other(format!(
                            "refusing to overwrite non-regular file `{}`",
                            path.display()
                        )));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
            fs::write(path, contents)
        }
    }

    fn cleanup_now(&mut self) {
        if self.cleanup {
            self.cleanup = false;
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

impl Drop for RunBuildDir {
    fn drop(&mut self) {
        self.cleanup_now();
    }
}

fn locate_runtime_dir() -> PathBuf {
    for p in [
        PathBuf::from("../poc"),
        PathBuf::from("poc"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../poc"),
    ] {
        if p.join("dekker_region.h").exists() {
            return p;
        }
    }
    PathBuf::from("../poc")
}

fn detect_c_compiler() -> String {
    if let Ok(env_cc) = env::var("CC") {
        if !env_cc.trim().is_empty() {
            return env_cc;
        }
    }
    for candidate in ["clang", "gcc", "cc", "cl"] {
        if Command::new(candidate)
            .arg("--version")
            .stdout(process::Stdio::null())
            .stderr(process::Stdio::null())
            .status()
            .is_ok()
        {
            return candidate.to_string();
        }
    }
    if cfg!(windows) {
        for path in [
            r"C:\Program Files\LLVM\bin\clang.exe",
            r"C:\Program Files (x86)\LLVM\bin\clang.exe",
            r"C:\msys64\ucrt64\bin\gcc.exe",
            r"C:\msys64\mingw64\bin\gcc.exe",
        ] {
            if Path::new(path).exists() {
                return path.to_string();
            }
        }
    }
    "clang".to_string()
}

#[derive(Debug, PartialEq, Eq)]
struct ProveArgs<'a> {
    path: &'a str,
    json_mode: bool,
    emit_smt_dir: Option<PathBuf>,
    backend: SolverBackend,
    mode: VerifyMode,
}

fn parse_prove_args(args: &[String]) -> Result<ProveArgs<'_>, String> {
    let mut file: Option<&str> = None;
    let mut json_mode = false;
    let mut emit_smt_dir: Option<PathBuf> = None;
    let mut backend = SolverBackend::Auto;
    let mut mode = VerifyMode::Release;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json_mode = true,
            "--emit-smt" => {
                i += 1;
                let dir = args
                    .get(i)
                    .filter(|s| !s.starts_with('-'))
                    .ok_or_else(|| "`--emit-smt` requires an output directory".to_string())?;
                emit_smt_dir = Some(PathBuf::from(dir));
            }
            s if s.starts_with("--emit-smt=") => {
                let dir = &s["--emit-smt=".len()..];
                if dir.is_empty() {
                    return Err("`--emit-smt` requires an output directory".to_string());
                }
                emit_smt_dir = Some(PathBuf::from(dir));
            }
            "--solver=auto" => backend = SolverBackend::Auto,
            "--solver=builtin" => backend = SolverBackend::Builtin,
            "--solver=z3" => backend = SolverBackend::Z3,
            "--mode=dev" => mode = VerifyMode::Dev,
            "--mode=release" => mode = VerifyMode::Release,
            s if s.starts_with('-') => {
                return Err(format!("unknown prove flag `{s}`"));
            }
            s => {
                if file.replace(s).is_some() {
                    return Err("`prove` accepts exactly one input target".to_string());
                }
            }
        }
        i += 1;
    }

    let path = file.ok_or_else(|| {
        "`dekker0 prove` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })?;

    Ok(ProveArgs {
        path,
        json_mode,
        emit_smt_dir,
        backend,
        mode,
    })
}

fn prove_exit_code(report: &VerificationReport, mode: VerifyMode) -> i32 {
    if report.has_failures() || (mode == VerifyMode::Release && report.has_unimplemented()) {
        1
    } else {
        0
    }
}

fn run_prove_command(args: &[String], use_disk_cache: bool) -> (i32, String, String) {
    let parsed = match parse_prove_args(args) {
        Ok(opts) => opts,
        Err(err) => return (2, String::new(), format!("error: {err}\n")),
    };

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(parsed.path, &mut diags) else {
        if parsed.json_mode {
            return (1, diags.to_json(parsed.path), String::new());
        }
        let owned = load_diag_sources(parsed.path);
        let stderr = if owned.is_empty() {
            diags.to_human_with_source(parsed.path, None)
        } else {
            let refs: Vec<(&str, &str)> = owned
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect();
            diags.to_human_with_sources(parsed.path, &refs)
        };
        return (1, String::new(), stderr);
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if diags.has_errors() {
        if parsed.json_mode {
            return (1, diags.to_json(&target.display_label), String::new());
        }
        let owned = load_diag_sources(&target.display_label);
        let stderr = if owned.is_empty() {
            diags.to_human_with_source(&target.display_label, None)
        } else {
            let refs: Vec<(&str, &str)> = owned
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect();
            diags.to_human_with_sources(&target.display_label, &refs)
        };
        return (1, String::new(), stderr);
    }

    if use_disk_cache {
        enable_default_disk_cache();
    }
    let report = verify_module_with_mode(&target.module, &dir, parsed.backend, parsed.mode);
    let mut stderr = String::new();

    if let Some(smt_dir) = parsed.emit_smt_dir {
        if let Err(err) = fs::create_dir_all(&smt_dir) {
            return (
                1,
                String::new(),
                format!(
                    "error: failed to create SMT output directory `{}`: {}\n",
                    smt_dir.display(),
                    err
                ),
            );
        }
        for ob in &report.obligations {
            let safe_sub = ob.subject.replace('.', "_");
            let fname = format!(
                "{}_{}_{}.smt2",
                ob.id.to_ascii_lowercase(),
                safe_sub,
                ob.kind
            );
            let out_p = smt_dir.join(fname);
            if let Err(err) = fs::write(&out_p, &ob.smt2_script) {
                return (
                    1,
                    String::new(),
                    format!("error: failed to write `{}`: {}\n", out_p.display(), err),
                );
            }
        }
        let _ = writeln!(
            stderr,
            "Wrote {} SMT-LIB2 verification script(s) to `{}`",
            report.obligations.len(),
            smt_dir.display()
        );
    }

    let stdout = if parsed.json_mode {
        report.to_json(&target.display_label)
    } else {
        render_prove_human(&report, &target.display_label, &target.module)
    };

    (prove_exit_code(&report, parsed.mode), stdout, stderr)
}

fn cmd_prove(args: &[String]) {
    let (code, stdout, stderr) = run_prove_command(args, true);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    if !stdout.is_empty() {
        print!("{stdout}");
    }
    if code != 0 {
        process::exit(code);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct FuzzArgs<'a> {
    path: &'a str,
    guided: bool,
    max_seeds: usize,
    rng_seed: u64,
    target_fn: Option<String>,
    json_mode: bool,
}

fn parse_u64_flag(raw: &str, flag: &str) -> Result<u64, String> {
    let clean = raw.trim().replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).map_err(|_| format!("invalid integer `{raw}` for `{flag}`"))
    } else {
        clean
            .parse::<u64>()
            .map_err(|_| format!("invalid integer `{raw}` for `{flag}`"))
    }
}

fn parse_fuzz_args(args: &[String]) -> Result<FuzzArgs<'_>, String> {
    let defaults = GuidedFuzzConfig::default();
    let mut file: Option<&str> = None;
    let mut guided = false;
    let mut max_seeds = defaults.max_seeds;
    let mut rng_seed = defaults.rng_seed;
    let mut target_fn: Option<String> = None;
    let mut json_mode = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--guided" => guided = true,
            "--json" => json_mode = true,
            "--seeds" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "`--seeds` requires a positive integer".to_string())?;
                max_seeds = val
                    .replace('_', "")
                    .parse::<usize>()
                    .map_err(|_| format!("invalid `--seeds` value `{val}`"))?;
            }
            s if s.starts_with("--seeds=") => {
                let val = &s["--seeds=".len()..];
                max_seeds = val
                    .replace('_', "")
                    .parse::<usize>()
                    .map_err(|_| format!("invalid `--seeds` value `{val}`"))?;
            }
            "--seed" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "`--seed` requires an unsigned 64-bit integer".to_string())?;
                rng_seed = parse_u64_flag(val, "--seed")?;
            }
            s if s.starts_with("--seed=") => {
                rng_seed = parse_u64_flag(&s["--seed=".len()..], "--seed")?;
            }
            "--fn" => {
                i += 1;
                let val = args
                    .get(i)
                    .filter(|v| !v.starts_with('-'))
                    .ok_or_else(|| "`--fn` requires a function name".to_string())?;
                target_fn = Some(val.clone());
            }
            s if s.starts_with("--fn=") => {
                let val = &s["--fn=".len()..];
                if val.is_empty() {
                    return Err("`--fn` requires a function name".to_string());
                }
                target_fn = Some(val.to_string());
            }
            s if s.starts_with('-') => {
                return Err(format!("unknown fuzz flag `{s}`"));
            }
            s => {
                if file.replace(s).is_some() {
                    return Err("`fuzz` accepts exactly one input target".to_string());
                }
            }
        }
        i += 1;
    }

    if !guided {
        return Err(
            "`dekker0 fuzz` requires `--guided` (`dekker0 fuzz --guided <file.dk|file.bck|dekker.toml>`)"
                .to_string(),
        );
    }
    let path = file.ok_or_else(|| {
        "`dekker0 fuzz --guided` requires a `<file.dk|file.bck|dekker.toml>` target".to_string()
    })?;

    Ok(FuzzArgs {
        path,
        guided,
        max_seeds,
        rng_seed,
        target_fn,
        json_mode,
    })
}

fn run_fuzz_command(args: &[String]) -> (i32, String, String) {
    let parsed = match parse_fuzz_args(args) {
        Ok(opts) => opts,
        Err(err) => return (2, String::new(), format!("error: {err}\n")),
    };

    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(parsed.path, &mut diags) else {
        if parsed.json_mode {
            return (1, diags.to_json(parsed.path), String::new());
        }
        return (1, String::new(), diags.to_human(parsed.path));
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if diags.has_errors() {
        if parsed.json_mode {
            return (1, diags.to_json(&target.display_label), String::new());
        }
        let owned = load_diag_sources(&target.display_label);
        let stderr = if owned.is_empty() {
            diags.to_human_with_source(&target.display_label, None)
        } else {
            let refs: Vec<(&str, &str)> = owned
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect();
            diags.to_human_with_sources(&target.display_label, &refs)
        };
        return (1, String::new(), stderr);
    }

    let defaults = GuidedFuzzConfig::default();
    let cfg = GuidedFuzzConfig {
        target_fn: parsed.target_fn,
        max_seeds: parsed.max_seeds,
        rng_seed: parsed.rng_seed,
        max_steps: defaults.max_steps,
        max_solver_ms: dir.policy.max_solver_ms.or(defaults.max_solver_ms),
    };
    let report = run_guided_fuzz(&target.module, &dir, &cfg);
    let stdout = if parsed.json_mode {
        report.to_json(&target.display_label)
    } else {
        report.to_human(&target.display_label)
    };
    let code = if report.findings.is_empty() { 0 } else { 1 };
    (code, stdout, String::new())
}

fn cmd_fuzz(args: &[String]) {
    let (code, stdout, stderr) = run_fuzz_command(args);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    if !stdout.is_empty() {
        print!("{stdout}");
    }
    if code != 0 {
        process::exit(code);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct FmtArgs<'a> {
    raw_targets: Vec<&'a str>,
    check_only: bool,
    to_stdout: bool,
    heal: bool,
    write_in_place: bool,
    convert_style: Option<SyntaxStyle>,
}

fn parse_fmt_args(args: &[String]) -> Result<FmtArgs<'_>, String> {
    let mut raw_targets: Vec<&str> = Vec::new();
    let mut check_only = false;
    let mut to_stdout = false;
    let mut heal = false;
    let mut write_in_place = false;
    let mut convert_style: Option<SyntaxStyle> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => check_only = true,
            "--stdout" => to_stdout = true,
            "--heal" => heal = true,
            "--write" => write_in_place = true,
            "--convert" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "`--convert` requires `classic` or `clean`".to_string())?;
                convert_style = Some(parse_style_value(val)?);
            }
            s if s.starts_with("--convert=") => {
                convert_style = Some(parse_style_value(&s["--convert=".len()..])?);
            }
            s if s.starts_with('-') => {
                return Err(format!("unknown fmt flag `{s}`"));
            }
            s => raw_targets.push(s),
        }
        i += 1;
    }
    if raw_targets.is_empty() {
        return Err(
            "`dekker0 fmt` requires at least one `<file.dk|file.bck|dekker.toml>` target"
                .to_string(),
        );
    }
    if convert_style.is_some() && check_only {
        return Err("`--convert` cannot be combined with `--check`".to_string());
    }
    if convert_style.is_some() && raw_targets.len() != 1 {
        return Err("`--convert` requires a single `.dk` or `.bck` file".to_string());
    }
    Ok(FmtArgs {
        raw_targets,
        check_only,
        to_stdout,
        heal,
        write_in_place,
        convert_style,
    })
}

fn collect_fmt_dir_files(root: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "target" || name == ".git" {
                continue;
            }
            collect_fmt_dir_files(&p, out);
        } else if is_dekker_source_path(&p) {
            let s = p.to_string_lossy().into_owned();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
}

fn expand_fmt_targets(
    raw_targets: &[&str],
    diags: &mut DiagnosticBag,
) -> Result<Vec<String>, String> {
    let mut files: Vec<String> = Vec::new();
    for &target in raw_targets {
        let p = Path::new(target);
        if let Some(manifest_path) = resolve_manifest_path(p) {
            let mut pkg_diags = DiagnosticBag::new();
            match load_package(&manifest_path, &mut pkg_diags) {
                Some(pkg) => {
                    for mf in &pkg.module_files {
                        let s = mf.to_string_lossy().into_owned();
                        if !files.contains(&s) {
                            files.push(s);
                        }
                    }
                    if pkg.manifest.package.modules.is_empty()
                        && pkg.manifest.package.entry.is_none()
                    {
                        collect_fmt_dir_files(&pkg.root_dir.join("src"), &mut files);
                    }
                }
                None => {
                    let root = manifest_path
                        .parent()
                        .filter(|d| !d.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    let only_no_dk = pkg_diags.len() == 1 && pkg_diags.items()[0].code == "DK-E714";
                    let before = files.len();
                    if only_no_dk {
                        collect_fmt_dir_files(&root.join("src"), &mut files);
                    }
                    if files.len() == before {
                        for d in pkg_diags.items() {
                            diags.push(d.clone());
                        }
                        return Err(target.to_string());
                    }
                }
            }
        } else if p.is_dir() {
            let before = files.len();
            collect_fmt_dir_files(p, &mut files);
            if files.len() == before {
                diags.error(
                    "DK-E714",
                    "fmt",
                    format!("directory `{target}` contains no `.dk` or `.bck` source files"),
                    Span::default(),
                );
                return Err(target.to_string());
            }
        } else {
            files.push(target.to_string());
        }
    }
    Ok(files)
}

fn format_file_contents(
    path: &Path,
    source: &str,
    heal: bool,
) -> Result<String, (DiagnosticBag, String)> {
    let normalized = source.replace("\r\n", "\n");
    if is_bck_path(path) {
        let working = if heal {
            heal_bck_source(&normalized)
        } else {
            normalized
        };
        let mut diags = DiagnosticBag::new();
        let module = parse_module_for_path(path, &working, &mut diags);
        if diags.has_errors() {
            return Err((diags, working));
        }
        let rendered = render_module_style(&module, SyntaxStyle::Clean);
        if rendered.is_empty() && !working.trim().is_empty() {
            Ok(working)
        } else {
            Ok(rendered)
        }
    } else {
        format_source(&normalized).map_err(|diags| (diags, normalized))
    }
}

fn convert_file_contents(
    path: &Path,
    source: &str,
    target_style: SyntaxStyle,
    heal: bool,
) -> Result<String, (DiagnosticBag, String)> {
    let normalized = source.replace("\r\n", "\n");
    let working = if heal && is_bck_path(path) {
        heal_bck_source(&normalized)
    } else {
        normalized
    };
    let mut diags = DiagnosticBag::new();
    let module = parse_module_for_path(path, &working, &mut diags);
    if diags.has_errors() {
        return Err((diags, working));
    }
    Ok(render_module_style(&module, target_style))
}

fn cmd_fmt(args: &[String]) {
    let parsed = match parse_fmt_args(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            process::exit(2);
        }
    };

    let mut expand_diags = DiagnosticBag::new();
    let files = match expand_fmt_targets(&parsed.raw_targets, &mut expand_diags) {
        Ok(f) => f,
        Err(bad_target) => {
            eprint_diags(&expand_diags, &bad_target);
            process::exit(1);
        }
    };

    if let Some(target_style) = parsed.convert_style {
        if files.len() != 1 {
            eprintln!("error: `--convert` requires a single `.dk` or `.bck` file");
            process::exit(2);
        }
        let path = &files[0];
        let source = read_source(path);
        let converted =
            match convert_file_contents(Path::new(path), &source, target_style, parsed.heal) {
                Ok(out) => out,
                Err((diags, working)) => {
                    eprint!("{}", diags.to_human_with_source(path, Some(&working)));
                    process::exit(1);
                }
            };
        if parsed.write_in_place && !parsed.to_stdout {
            if source != converted {
                if let Err(err) = fs::write(path, &converted) {
                    eprintln!("error: failed to write `{}`: {}", path, err);
                    process::exit(1);
                }
                println!("Converted `{}`", path);
            } else {
                println!("Unchanged `{}`", path);
            }
        } else {
            print!("{}", converted);
        }
        return;
    }

    let mut needs_fmt = false;
    for path in &files {
        let source = read_source(path);
        let formatted = match format_file_contents(Path::new(path), &source, parsed.heal) {
            Ok(out) => out,
            Err((diags, working)) => {
                eprint!("{}", diags.to_human_with_source(path, Some(&working)));
                process::exit(1);
            }
        };

        if parsed.to_stdout {
            print!("{}", formatted);
        } else if parsed.check_only {
            if source != formatted {
                eprintln!("Needs formatting: `{}` (run `dekker0 fmt {}`)", path, path);
                needs_fmt = true;
            } else {
                println!("OK (formatted): `{}`", path);
            }
        } else if source != formatted {
            if let Err(err) = fs::write(path, &formatted) {
                eprintln!("error: failed to write `{}`: {}", path, err);
                process::exit(1);
            }
            println!("Formatted `{}`", path);
        } else {
            println!("Unchanged `{}`", path);
        }
    }

    if parsed.check_only && needs_fmt {
        process::exit(1);
    }
}

fn cmd_doc(args: &[String]) {
    let mut target_arg: Option<&str> = None;
    let mut out_arg: Option<String> = None;
    let mut format = "html";

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                if i < args.len() {
                    out_arg = Some(args[i].clone());
                }
            }
            s if s.starts_with("--format=") => {
                format = &s["--format=".len()..];
            }
            s if !s.starts_with('-') => {
                target_arg = Some(s);
            }
            other => {
                eprintln!("error: unknown doc flag `{}`", other);
                process::exit(2);
            }
        }
        i += 1;
    }

    if !matches!(format, "html" | "md") {
        eprintln!(
            "error: unsupported `--format={}` (expected `html` or `md`)",
            format
        );
        process::exit(2);
    }

    let Some(path) = target_arg else {
        eprintln!("error: `dekker0 doc` requires a `<file.dk|file.bck|dekker.toml>` target");
        process::exit(2);
    };

    let mut diags = DiagnosticBag::new();
    let p = Path::new(path);
    let (pkg_title, stem, entries) = if let Some(manifest_path) = resolve_manifest_path(p) {
        let Some(pkg) = load_package(&manifest_path, &mut diags) else {
            eprint_diags(&diags, path);
            process::exit(1);
        };
        let title = format!(
            "{} v{}",
            pkg.manifest.package.name, pkg.manifest.package.version
        );
        let st = sanitize_stem(&pkg.manifest.package.name);
        let mut mods = Vec::with_capacity(pkg.module_files.len());
        for mf in &pkg.module_files {
            let mf_str = mf.to_string_lossy().into_owned();
            let src = read_source(&mf_str);
            let parsed = parse_module_for_path(mf, &src, &mut diags);
            let lowered = lower_to_dir(&parsed, &mut diags);
            mods.push((mf_str, src, parsed, lowered));
        }
        (title, st, mods)
    } else {
        let src = read_source(path);
        let parsed = parse_module_for_path(p, &src, &mut diags);
        let lowered = lower_to_dir(&parsed, &mut diags);
        let st = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("dekker_doc")
            .to_string();
        (
            lowered.namespace.clone(),
            st,
            vec![(path.to_string(), src, parsed, lowered)],
        )
    };

    if diags.has_errors() {
        eprint_diags(&diags, path);
        process::exit(1);
    }

    let doc_mods: Vec<DocSourceModule<'_>> = entries
        .iter()
        .map(|(fp, src, m, d)| DocSourceModule {
            file_path: fp.clone(),
            source: src.as_str(),
            module: m,
            dir: d,
        })
        .collect();

    let bundle = generate_docs(&pkg_title, &doc_mods);

    if format == "md" {
        let out_path = out_arg.unwrap_or_else(|| format!("target/doc/{}.md", stem));
        let op = Path::new(&out_path);
        if let Some(parent) = op.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(err) = fs::write(op, &bundle.markdown) {
            eprintln!("error: failed to write `{}`: {}", out_path, err);
            process::exit(1);
        }
        println!(
            "Generated Markdown docs -> `{}` ({} module(s), {} documented item(s))",
            out_path,
            entries.len(),
            bundle.item_count
        );
    } else {
        let out_str = out_arg.unwrap_or_else(|| format!("target/doc/{}", stem));
        let op = Path::new(&out_str);
        if op.extension().and_then(|e| e.to_str()) == Some("html") {
            if let Some(parent) = op.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            if let Err(err) = fs::write(op, &bundle.index_html) {
                eprintln!("error: failed to write `{}`: {}", out_str, err);
                process::exit(1);
            }
            println!(
                "Generated HTML docs -> `{}` ({} module(s), {} documented item(s))",
                out_str,
                entries.len(),
                bundle.item_count
            );
        } else {
            if let Err(err) = fs::create_dir_all(op) {
                eprintln!("error: failed to create `{}`: {}", out_str, err);
                process::exit(1);
            }
            let idx_path = op.join("index.html");
            let search_path = op.join("search-index.json");
            if let Err(err) = fs::write(&idx_path, &bundle.index_html) {
                eprintln!("error: failed to write `{}`: {}", idx_path.display(), err);
                process::exit(1);
            }
            if let Err(err) = fs::write(&search_path, &bundle.search_index_json) {
                eprintln!(
                    "error: failed to write `{}`: {}",
                    search_path.display(),
                    err
                );
                process::exit(1);
            }
            println!(
                "Generated HTML docs -> `{}` + `search-index.json` ({} module(s), {} documented item(s))",
                idx_path.display(),
                entries.len(),
                bundle.item_count
            );
        }
    }
}

fn cmd_context(args: &[String]) {
    let Some(path) = args.first() else {
        eprintln!("error: `dekker0 context` requires a `<file.dk|file.bck|dekker.toml>` target");
        process::exit(2);
    };
    let mut diags = DiagnosticBag::new();
    let Some(target) = load_target(path, &mut diags) else {
        eprint_diags(&diags, path);
        process::exit(1);
    };
    let dir = lower_to_dir(&target.module, &mut diags);
    if diags.has_errors() {
        eprint_diags(&diags, &target.display_label);
        process::exit(1);
    }
    print!("{}", emit_context_skeleton(&target.module, &dir));
}

fn cmd_spec(args: &[String]) {
    if !args.iter().any(|a| a == "--agent") {
        println!("{}", VERSION);
        println!("Run `dekker0 spec --agent` or inspect `AGENTS.dekker.md` and `docs/dekker-v0.1-spec.md`.");
        return;
    }

    let mut action = None;
    let mut path = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--agent" => {}
            "--write" | "--check" => {
                if action.is_some() {
                    eprintln!("error: `--write` and `--check` are mutually exclusive");
                    process::exit(2);
                }
                action = Some(args[i].as_str());
                if args.get(i + 1).is_some_and(|arg| !arg.starts_with("--")) {
                    i += 1;
                    path = Some(PathBuf::from(&args[i]));
                }
            }
            other => {
                eprintln!("error: unknown `dekker0 spec` option `{other}`");
                process::exit(2);
            }
        }
        i += 1;
    }

    let generated = generate_agent_primer();
    match action {
        Some("--write") => {
            let path = path.unwrap_or_else(default_agent_path);
            if let Err(err) = fs::write(&path, generated.as_bytes()) {
                eprintln!("error: failed to write `{}`: {err}", path.display());
                process::exit(1);
            }
            println!("Generated `{}` ({} bytes)", path.display(), generated.len());
        }
        Some("--check") => {
            let path = path.unwrap_or_else(default_agent_path);
            let actual = match fs::read(&path) {
                Ok(actual) => actual,
                Err(err) => {
                    eprintln!("error: failed to read `{}`: {err}", path.display());
                    process::exit(1);
                }
            };
            if let Err(err) = check_agent_primer(&actual, generated.as_bytes()) {
                eprintln!("error: {}: {}", path.display(), err);
                process::exit(1);
            }
            let estimate = agent_token_estimate(&generated);
            println!(
                "`{}` matches generated primer ({} words, ≤{} estimated tokens)",
                path.display(),
                estimate.words,
                estimate.upper_bound
            );
        }
        _ => print!("{generated}"),
    }
}

fn default_agent_path() -> PathBuf {
    PathBuf::from("../AGENTS.dekker.md")
}

struct AgentTokenEstimate {
    words: usize,
    upper_bound: usize,
}

fn agent_token_estimate(text: &str) -> AgentTokenEstimate {
    let words = text.split_whitespace().count();
    let word_bound = words.saturating_mul(135).saturating_add(99) / 100;
    let byte_bound = text.len().saturating_add(3) / 4;
    AgentTokenEstimate {
        words,
        upper_bound: word_bound.max(byte_bound),
    }
}

fn check_agent_primer(actual: &[u8], generated: &[u8]) -> Result<(), String> {
    let generated_text =
        std::str::from_utf8(generated).map_err(|_| "generated primer is not UTF-8".to_string())?;
    let estimate = agent_token_estimate(generated_text);
    if estimate.upper_bound >= AGENT_TOKEN_LIMIT {
        return Err(format!(
            "generated primer is over the strict {AGENT_TOKEN_LIMIT}-token budget ({} words, ≤{} estimated tokens)",
            estimate.words, estimate.upper_bound
        ));
    }
    if actual != generated {
        return Err("file differs from `dekker0 spec --agent` output".to_string());
    }
    Ok(())
}

fn generate_agent_primer() -> String {
    let mut out = String::new();
    out.push_str(
        "# AGENTS.dekker.md — Generated Dekker Core Primer\n\n\
         > Generated by `dekker0 spec --agent` from the compiler's lexer, type-checker, \
         diagnostic, and policy reference tables. Regenerate with `dekker0 spec --agent --write`.\n\n\
         ## Core model\n\n\
         Dekker is a statically compiled systems language. Persistent data uses typed `region` \
         storage; there is no ad-hoc global heap, null, exceptions, implicit allocation, or \
         ambient authority. `columns` + `include` describe shared structure, and static \
         `interface` + `implement` provide behavior. Keep canonical source formatted and verify \
         changes with `check`, `fmt`, and `prove`.\n\n\
         1. **Memory:** use typed `region` slabs or lexical `Arena.Scratch`; do not use `new`, \
         `malloc`, or `free`.\n\
         2. **Optional values:** use `T?`, `none`, `??`, and `is some`; never use `null`.\n\
         3. **Errors:** use `T ! E`, propagate with `?`, and inspect with `is ok` / `is err`; \
         there is no exception unwinding.\n\
         4. **Effects:** declare required `[Capability(...)]`; `[ModulePolicy]` and `dekker.toml` \
         restrict authority.\n\
         5. **Arithmetic:** checked operations require proof or trap; use `+%`/`-%`/`*%` for \
         wrapping and `+|`/`-|`/`*|` for saturation.\n\
         6. **Verification:** `dekker prove --mode=dev` permits checked runtime traps; \
         `--mode=release` fails closed on unproved obligations.\n\n\
         ## Core syntax\n\n\
         ```ebnf\n\
         Module       ::= Policy? \"namespace\" Name \";\" Using* Declaration* ;\n\
         Policy       ::= \"[ModulePolicy(\" PolicyEntry (\",\" PolicyEntry)* \")]\" ;\n\
         Declaration ::= TypeDecl | RegionDecl | InterfaceDecl | ImplementDecl | Function | Claim ;\n\
         TypeDecl     ::= \"struct\" Name \"{\" Field* \"}\" | \"columns\" Name \"{\" Field* \"}\" ;\n\
         RegionDecl   ::= \"region\" Name \"[\" Expr \"]\" \"{\" (Field | \"include\" Name \";\")* \"}\" ;\n\
         InterfaceDecl::= \"interface\" Name \"{\" FunctionSignature* \"}\" ;\n\
         ImplementDecl::= \"implement\" Name \"for\" Type \"{\" Function* \"}\" ;\n\
         Function     ::= Attr* Type (\"!\" Type)? Name \"(\" Params? \")\" Contracts? Block ;\n\
         Optional     ::= Type \"?\" ;\n\
         Result       ::= Type \"!\" Type ;\n\
         Claim        ::= \"claim\" String \"{\" \"verify\" Name \"(\" Args? \");\"* \"}\" ;\n\
         ```\n\n\
         Expression examples: `T? value = none;`, `value ?? fallback`, `value is some var x`, \
         `return ok;`, and `return err ErrorKind;`. Use braces on control flow and terminate \
         declarations/statements with `;`.\n\n\
         ## Live lexer keywords\n\n\
         ```text\n",
    );
    for (index, (keyword, _)) in AGENT_KEYWORDS.iter().enumerate() {
        if index > 0 && index % 10 == 0 {
            out.push('\n');
        } else if index > 0 {
            out.push(' ');
        }
        out.push_str(keyword);
    }
    out.push_str(
        "\n```\n\n\
         ## Builtin function signatures\n\n\
         These names, arities, and return types are the type-checker's current builtin table.\n\n\
         | Builtin | Arity | Returns |\n|---|---:|---|\n",
    );
    for (name, arity, result) in AGENT_BUILTINS {
        let _ = writeln!(out, "| `{name}` | {arity} | `{result}` |");
    }
    out.push_str("\n## Module policy keys\n\n| Key | Effect |\n|---|---|\n");
    for (key, description) in AGENT_POLICY_KEYS {
        let _ = writeln!(out, "| `{key}` | {description} |");
    }
    out.push_str(
        "\n## Migration and type-check diagnostics\n\n\
         Guidance below is emitted by the compiler's diagnostic repair table. Keep codes \
         verbatim when reporting failures.\n\n| Code | Compiler guidance |\n|---|---|\n",
    );
    for (prefix, first, last) in [("DK-T", 1, 10), ("DK-E", 301, 309)] {
        for number in first..=last {
            let code = format!("{prefix}{number:03}");
            let help = agent_diagnostic_help(&code)
                .expect("required agent diagnostic must exist in the compiler table")
                .replace('|', "\\|");
            let _ = writeln!(out, "| `{code}` | {help} |");
        }
    }
    out.push_str(
        "\n## Tool workflow\n\n\
         - `dekker check <file.dk|dekker.toml>` — parse and type-check.\n\
         - `dekker build <target> [--release|--prove-elide] [--emit=c23|c-lib|dmeta]` — emit C23 or `.dmeta`.\n\
         - `dekker fmt <file.dk>` / `dekker fmt --check <file.dk>` — format or verify canonical form.\n\
         - `dekker doc <file.dk|dekker.toml>` — generate Markdown or HTML docs from doc comments.\n\
         - `dekker prove <file.dk|dekker.toml> [--mode=dev|release]` — verify proof obligations.\n\
         - `dekker fuzz --guided <target> [--seeds N] [--fn Name] [--json]` — SMT-guided concolic fuzzing.\n\
         - `dekker0 spec --agent --write [path]` — regenerate this primer.\n\
         - `dekker0 spec --agent --check [path]` — check byte-for-byte drift and token budget.\n",
    );
    out
}

fn render_prove_human(report: &VerificationReport, label: &str, module: &Module) -> String {
    if !report.has_failures() && !report.has_unimplemented() {
        return report.to_human(label);
    }

    let owned = load_diag_sources(label);
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();

    let mut out = String::new();
    for ob in &report.obligations {
        if !matches!(ob.status, ProofStatus::Failed | ProofStatus::Unimplemented) {
            continue;
        }
        let (span, claim_name) = locate_obligation(module, &ob.subject, &ob.description);
        let mut message = format!(
            "proof {} for `{}`: {}",
            ob.status.as_str().to_ascii_lowercase(),
            ob.subject,
            ob.description
        );
        if let Some(claim) = &claim_name {
            message = format!(
                "claim `{claim}` failed for `{}`: {}",
                ob.subject, ob.description
            );
        }

        let mut bag = DiagnosticBag::new();
        bag.push(Diagnostic {
            code: "DK-P001".to_string(),
            severity: if ob.status == ProofStatus::Failed {
                Severity::Error
            } else {
                Severity::Warning
            },
            category: "proof".to_string(),
            message,
            span,
            hint: Some(prove_help(&ob.kind).to_string()),
            repair_options: vec![prove_repair(&ob.kind, &ob.subject)],
            ebnf_hint: None,
        });
        let rendered = if refs.is_empty() {
            bag.to_human_with_source(label, None)
        } else {
            bag.to_human_with_sources(label, &refs)
        };
        let trimmed = rendered.trim_end();
        out.push_str(trimmed);
        out.push('\n');
        out.push_str(&format!("   = note: obligation {} ({})\n", ob.id, ob.kind));
        if let Some(cex) = &ob.counterexample {
            out.push_str(&format!("   = note: counterexample: {cex}\n"));
        }
        out.push('\n');
    }

    out.push_str(&format!(
        "Status: {} [mode={}] | ast_sha256={}\n",
        report.overall_status(),
        report.mode.as_str(),
        &report.ast_sha256[..16.min(report.ast_sha256.len())]
    ));
    out
}

fn locate_obligation(module: &Module, subject: &str, description: &str) -> (Span, Option<String>) {
    if let Some(func) = module.functions.iter().find(|f| f.name == subject) {
        return (func.span, claim_for_subject(module, subject, description));
    }
    let method = subject.rsplit('.').next().unwrap_or(subject);
    for imp in &module.implements {
        if let Some(found) = imp.methods.iter().find(|m| m.name == method) {
            if subject == format!("{}.{}", imp.target_ty, found.name) || subject == found.name {
                return (found.span, claim_for_subject(module, subject, description));
            }
        }
    }
    if let Some(claim) = module.claims.iter().find(|c| {
        c.description == description
            || c.description.contains(subject)
            || description.contains(&c.description)
    }) {
        return (claim.span, Some(claim.description.clone()));
    }
    if let Some(claim) = module.claims.iter().find(|c| {
        c.verifies
            .iter()
            .any(|v| v.args.contains(subject) || v.args.contains(method))
    }) {
        return (claim.span, Some(claim.description.clone()));
    }
    (
        Span::new(0, 0, 1, 1),
        claim_for_subject(module, subject, description),
    )
}

fn claim_for_subject(module: &Module, subject: &str, description: &str) -> Option<String> {
    module.claims.iter().find_map(|c| {
        if c.description == description
            || c.verifies
                .iter()
                .any(|v| v.args.contains(subject) || description.contains(&c.description))
        {
            Some(c.description.clone())
        } else {
            None
        }
    })
}

fn prove_help(kind: &str) -> &'static str {
    match kind {
        "underflow_guard" => {
            "guard the subtraction so the left-hand side cannot be smaller than the right-hand side"
        }
        "overflow_guard" => "guard the addition so the result cannot exceed the integer maximum",
        "ensures_conservation" => {
            "restore the conserved column sum, or weaken the `ensures` clause"
        }
        "ensures_non_negative" | "ensures" => "make the postcondition hold on every return path",
        "requires" => {
            "callers must establish the precondition, or the function must handle the failing case"
        }
        "policy_claim" => "enable the missing `[ModulePolicy]` flags named by the claim",
        "static_proof_claim" => {
            "prove every obligation of the named function, or mark the body `todo;`"
        }
        "todo_hole" => "replace `todo;` with an implementation that satisfies the contracts",
        _ => "inspect the obligation and add the missing guard, contract, or policy flag",
    }
}

fn prove_repair(kind: &str, subject: &str) -> String {
    match kind {
        "underflow_guard" => format!("if (lhs >= rhs) {{ /* subtract in `{subject}` */ }}"),
        "overflow_guard" => format!("if (lhs <= MAX - rhs) {{ /* add in `{subject}` */ }}"),
        "ensures_conservation" => {
            "keep the column sum unchanged, or fix the `ensures` clause".into()
        }
        "policy_claim" => {
            "set Deterministic = true and NoDynamicGrowth = true in `[ModulePolicy]`".into()
        }
        "todo_hole" => format!("replace `todo;` in `{subject}` with a complete body"),
        _ => format!("repair `{subject}` so obligation `{kind}` holds"),
    }
}

#[cfg(test)]
mod agent_spec_tests {
    use super::*;

    #[test]
    fn committed_agent_primer_matches_generation_and_budget() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../AGENTS.dekker.md");
        let committed = fs::read(path).expect("committed AGENTS.dekker.md");
        check_agent_primer(&committed, generate_agent_primer().as_bytes())
            .expect("committed primer must be current and within budget");
    }

    #[cfg(test)]
    mod inspect_fix_tests {
        use super::*;

        fn naming_diagnostics(source: &str) -> DiagnosticBag {
            analyze_source(source)
        }

        fn fixture_path(label: &str) -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
                ".{label}-{}-{}.dk",
                process::id(),
                FIX_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ))
        }

        #[test]
        fn safely_renames_parameter_declaration_and_resolved_uses() {
            let source = "namespace Demo;\nvoid Run(u32 BadParam) { u32 BadLocal = BadParam; }\n";
            let diags = naming_diagnostics(source);
            let (fixed, renames, skipped) = plan_safe_renames(source, &diags, "test.dk");
            assert!(skipped.is_empty(), "{skipped:?}");
            assert_eq!(renames.len(), 2);
            assert!(renames.contains(&("BadParam".to_string(), "badParam".to_string())));
            assert!(renames.contains(&("BadLocal".to_string(), "badLocal".to_string())));
            assert!(fixed.contains("u32 badParam"));
            assert!(fixed.contains("u32 badLocal = badParam;"));
            assert!(fixed.contains("= badParam;"));
            assert!(!introduces_errors(&diags, &analyze_source(&fixed)));
        }

        #[test]
        fn safely_renames_parameter_used_in_function_contracts() {
            let source = "namespace Demo;\nu64 Check(u64 BadParam) requires(BadParam > 0) ensures(result == BadParam) { return BadParam; }\n";
            let diags = naming_diagnostics(source);
            let (fixed, renames, skipped) = plan_safe_renames(source, &diags, "contract_rename.dk");
            assert!(skipped.is_empty(), "{skipped:?}");
            assert_eq!(
                renames,
                vec![("BadParam".to_string(), "badParam".to_string())]
            );
            assert!(
                fixed.contains("u64 Check(u64 badParam) requires(badParam > 0) ensures(result == badParam) { return badParam; }"),
                "unexpected renamed source:\n{fixed}"
            );
            assert!(!introduces_errors(&diags, &analyze_source(&fixed)));
        }

        #[test]
        fn refuses_rename_when_suggestion_collides_or_binding_is_shadowed() {
            let collision = "namespace Demo;\nvoid Run(u32 BadParam, u32 badParam) { u32 result = BadParam; }\n";
            let collision_diags = naming_diagnostics(collision);
            let (unchanged, renames, skipped) =
                plan_safe_renames(collision, &collision_diags, "collision.dk");
            assert_eq!(unchanged, collision);
            assert!(renames.is_empty());
            assert!(skipped.iter().any(|(name, _)| name == "BadParam"));

            let shadowed = "namespace Demo;\nvoid Run() { u32 BadValue = 1; if (true) { u32 BadValue = 2; } }\n";
            let shadow_diags = naming_diagnostics(shadowed);
            let (unchanged, renames, skipped) =
                plan_safe_renames(shadowed, &shadow_diags, "shadow.dk");
            assert_eq!(unchanged, shadowed);
            assert!(renames.is_empty());
            assert!(skipped.iter().any(|(name, _)| name == "BadValue"));
        }

        #[test]
        fn refuses_all_conflicting_planned_targets_without_blocking_other_renames() {
            let source = "namespace Demo;\nvoid Run(u32 BadFoo, u32 OtherName) { if (true) { u32 Bad_Foo = 1; u32 x = BadFoo + Bad_Foo + OtherName; } }\n";
            let diags = naming_diagnostics(source);
            let (fixed, renames, skipped) = plan_safe_renames(source, &diags, "test.dk");
            assert_eq!(
                renames,
                vec![("OtherName".to_string(), "otherName".to_string())]
            );
            assert!(skipped
                .iter()
                .any(|(name, reason)| name == "BadFoo" && reason.contains("same target")));
            assert!(skipped
                .iter()
                .any(|(name, reason)| name == "Bad_Foo" && reason.contains("same target")));
            assert!(fixed.contains("u32 BadFoo, u32 otherName"));
            assert!(fixed.contains("u32 Bad_Foo = 1;"));
            assert!(fixed.contains("BadFoo + Bad_Foo + otherName"));
        }

        #[test]
        fn runtime_capacity_boundaries_and_inspection_json_match_runtime() {
            assert_eq!(effective_layout_capacity(0), None);
            assert_eq!(effective_layout_capacity(1), Some(64));
            assert_eq!(
                effective_layout_capacity(RUNTIME_MAX_SLOTS - 1),
                Some(RUNTIME_MAX_SLOTS)
            );
            assert_eq!(
                effective_layout_capacity(RUNTIME_MAX_SLOTS),
                Some(RUNTIME_MAX_SLOTS)
            );
            assert_eq!(effective_layout_capacity(RUNTIME_MAX_SLOTS + 1), None);
            assert_eq!(effective_layout_capacity(u32::MAX), None);

            let source = "namespace Demo;\nregion R[4194305] { u32 Value; }\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module(source, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            let json = inspect_json("inspect.dk", &module, &dir, &diags, true, false);
            assert!(json.contains("\"requested_capacity\":4194305,\"runtime_capacity\":null"));
            assert!(json.contains(
                "\"runtime_capacity_error\":\"runtime rejects capacity outside 1..=4194304\""
            ));
            assert!(json.contains("\"raw_column_payload_bytes\":null"));
            assert!(json.contains("\"metadata_payload_before_granularity_rounding\":null"));
        }

        #[test]
        fn dry_run_planning_is_non_mutating_and_invalid_source_is_rejected() {
            let source = "namespace Demo;\nvoid Run(u32 BadParam) { }\n";
            let before = source.to_string();
            let diags = naming_diagnostics(source);
            let (planned, _, _) = plan_safe_renames(source, &diags, "dry-run.dk");
            assert_eq!(source, before);
            assert_ne!(planned, source);
            assert!(format_source("namespace Demo; void F( {").is_err());
        }

        #[test]
        fn applied_fixes_are_rechecked_and_rolled_back_on_new_errors() {
            let path = fixture_path("verify");
            let original = "namespace Demo;\nvoid Run(u32 BadParam) { }\n";
            let baseline = analyze_source(original);
            let proposed = "namespace Demo;\nvoid Run(u32 badParam) { }\n";
            fs::write(&path, original).unwrap();
            apply_verified_fix(&path, original, proposed, &baseline).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), proposed);

            let invalid = "namespace Demo;\nvoid Run(u32 badParam) { u32 output = missing; }\n";
            fs::write(&path, original).unwrap();
            let error = apply_verified_fix(&path, original, invalid, &baseline).unwrap_err();
            assert!(error.contains("original file was restored"));
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            fs::remove_file(path).unwrap();
        }

        #[test]
        fn error_identity_and_concurrent_write_checks_do_not_use_counts_only() {
            let before = analyze_source("namespace Demo;\nvoid Run(u32 BadParam) { }\n");
            let replaced_error =
                analyze_source("namespace Demo;\nvoid Run(u32 OtherBadParam) { }\n");
            assert!(introduces_errors(&before, &replaced_error));

            let path = fixture_path("concurrent");
            fs::write(&path, b"planned input").unwrap();
            fs::write(&path, b"concurrent edit").unwrap();
            assert!(atomic_replace(&path, b"planned input", b"replacement").is_err());
            assert_eq!(fs::read(&path).unwrap(), b"concurrent edit");
            fs::remove_file(path).unwrap();
        }

        #[test]
        fn inspect_json_does_not_assume_enum_size_or_append_column_to_layout_effects() {
            let source = "namespace Demo;\nenum Mode : u8 { Active = 0 }\nregion R[2] { Mode State; }\nvoid Mutate(R r) { r.Spawn(); }\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module(source, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("inspect.dk"));
            let json = inspect_json("inspect.dk", &module, &dir, &diags, true, true);
            assert!(json.contains("\"element_size_bytes\":null"));
            assert!(json.contains("\"mutates_layout\":[\"R\"]"));
            assert!(!json.contains("\"mutates_layout\":[\"R.*\"]"));
        }

        #[test]
        fn inspect_renders_human_and_json_layout_effects_and_selected_sections() {
            let source = r#"
namespace Demo;
[Static, Tmr]
region Items[65] { u32 X; u32 Y; }
void WriteX(Items items) {
    foreach (var e in items) { e.X = 1; }
}
void WriteY(Items items) {
    foreach (var e in items) { e.Y = 1; }
}
[Capability(Fs)]
void Relay(Items items) { WriteX(items); }
void After(Items items) {
    foreach (var e in items) { e.Y = e.X; }
}
pipeline Tick(Items items) {
    Relay(items);
    WriteY(items);
    After(items);
}
"#;
            let mut diags = DiagnosticBag::new();
            let module = parse_module(source, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("inspect.dk"));

            let human = render_inspection("inspect.dk", &module, &dir, true, true);
            for expected in [
                "Items: requested_capacity=65, runtime_capacity=128, variant=false, flags=[static,tmr]",
                "X: type=u32, declared_align=64 B, element_size=4 B, banks=3",
                "Relay: capabilities=[Fs], reads=[], writes=[Items.X], mutates_layout=[], frozen_regions=[Items]",
                "wave 1: [Relay(...), WriteY(...)]",
                "wave 2: [After(...)]",
            ] {
                assert!(human.contains(expected), "missing {expected}\n{human}");
            }
            let json = inspect_json("inspect.dk", &module, &dir, &diags, true, true);
            for expected in [
                "\"requested_capacity\":65,\"runtime_capacity\":128",
                "\"static\":true,\"tmr\":true",
                "\"name\":\"X\",\"type\":\"u32\"",
                "\"element_size_bytes\":4,\"banks\":3",
                "\"name\":\"Relay\",\"capabilities\":[\"Fs\"],\"reads\":[],\"writes\":[\"Items.X\"],\"mutates_layout\":[],\"frozen_regions\":[\"Items\"]",
                "\"name\":\"Tick\",\"waves\":[[\"Relay(...)\",\"WriteY(...)\"],[\"After(...)\"]]",
            ] {
                assert!(json.contains(expected), "missing {expected}\n{json}");
            }
            let args = ["inspect.dk", "--layout"].map(str::to_string);
            let (path, layout, effects, json_mode) = parse_inspect_args(&args).unwrap();
            assert!(!json_mode);
            let human_layout = render_inspection(path, &module, &dir, layout, effects);
            assert!(human_layout.contains("Region layouts"));
            assert!(!human_layout.contains("Interprocedural effects"));
            assert!(!human_layout.contains("Pipeline waves"));
            let args = ["inspect.dk", "--effects"].map(str::to_string);
            let (path, layout, effects, json_mode) = parse_inspect_args(&args).unwrap();
            assert!(!json_mode);
            let human_effects = render_inspection(path, &module, &dir, layout, effects);
            assert!(!human_effects.contains("Region layouts"));
            assert!(human_effects.contains("Interprocedural effects"));
            assert!(human_effects.contains("Pipeline waves"));
            let args = ["inspect.dk", "--layout", "--json"].map(str::to_string);
            let (path, layout, effects, json_mode) = parse_inspect_args(&args).unwrap();
            assert!(json_mode);
            let json_layout = inspect_json(path, &module, &dir, &diags, layout, effects);
            assert!(json_layout.contains("\"regions\":"));
            assert!(!json_layout.contains("\"functions\":"));
            assert!(!json_layout.contains("\"pipelines\":"));
            let args = ["inspect.dk", "--effects", "--json"].map(str::to_string);
            let (path, layout, effects, json_mode) = parse_inspect_args(&args).unwrap();
            assert!(json_mode);
            let json_effects = inspect_json(path, &module, &dir, &diags, layout, effects);
            assert!(!json_effects.contains("\"regions\":"));
            assert!(json_effects.contains("\"functions\":"));
            assert!(json_effects.contains("\"pipelines\":"));
            let args = ["inspect.dk", "--json"].map(str::to_string);
            let (_, layout, effects, json_mode) = parse_inspect_args(&args).unwrap();
            assert!(layout && effects && json_mode);
        }

        #[test]
        fn inspect_layout_surfaces_p27_silicon_metadata() {
            let source = r#"
namespace Demo.P27Inspect;

phase Compile {
    Parse -> Resolve -> Emit;
}

region Ast[128] in Compile.Parse {
    u64 Kind;
}

[CacheColor, HugePages, DeterministicAddr, Mpk]
region Telemetry[128] {
    [BitPacked]
    bool Active;
    [PackedBits(10)]
    u16 Level;
    [Compressed(Delta)]
    u64 Timestamp;
    [PackedBits(4), FuseBits(Flags)]
    u8 Mode;
    [PackedBits(6), FuseBits(Flags)]
    u8 Priority;
    [Cold]
    u64 Audit;
}

region Work[128] {
    u64 Input;
    [Scratch]
    u64 StageA;
    [Scratch]
    u64 StageB;
    [Scratch]
    u64 StageC;
    u64 Output;
}

[Persistent]
region OldV1[128] {
    u64 Balance;
}

[Persistent]
region NewV2[128] {
    u64 Balance;
    u32 Version;
}

migrate region OldV1 -> NewV2 {
    keep Balance;
    add Version = 2;
}

void Step1(Work w) {
    foreach (var e in w) { e.StageA = e.Input; }
}

void Step2(Work w) {
    foreach (var e in w) { e.StageB = e.StageA; }
}

void Step3(Work w) {
    foreach (var e in w) { e.StageC = e.StageB; }
}

void Step4(Work w) {
    foreach (var e in w) { e.Output = e.StageC; }
}

[StreamWrite]
void FillOutput(Work w, u64 v) {
    foreach (var e in w) { e.Output = v; }
}

pipeline RunWork(Work w) {
    Step1(w);
    Step2(w);
    Step3(w);
    Step4(w);
}
"#;
            let mut diags = DiagnosticBag::new();
            let module = parse_module(source, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("p27.dk"));

            let human = render_inspection("p27.dk", &module, &dir, true, false);
            for expected in [
                "phase: Compile.Parse",
                "guard_mode=deterministic",
                "Temporal phases:",
                "Compile: Parse -> Resolve -> Emit",
                "Schema migrations:",
                "OldV1 -> NewV2",
                "bitpacked",
                "packed_bits=10",
                "compressed=delta",
                "cold",
                "scratch",
            ] {
                assert!(human.contains(expected), "missing {expected}\n{human}");
            }

            let json = inspect_json("p27.dk", &module, &dir, &diags, true, false);
            for expected in [
                "\"phases\": [",
                "\"name\":\"Compile\",\"stages\":[\"Parse\",\"Resolve\",\"Emit\"]",
                "\"migrations\": [",
                "\"from\":\"OldV1\",\"to\":\"NewV2\"",
                "\"pipeline_overlays\": [",
                "\"stream_writes\": [",
                "\"guard_mode\":\"deterministic\"",
                "\"persistent\":true",
                "\"mpk\":true",
                "\"cache_colored\":true",
                "\"huge_pages\":true",
                "\"bitpacked\":true",
                "\"packed_bits\":10",
                "\"compress_mode\":\"delta\"",
                "\"cold\":true",
                "\"scratch\":true",
            ] {
                assert!(json.contains(expected), "missing {expected}\n{json}");
            }
            assert!(!json.contains("\"functions\":"));
            assert!(!json.contains("\"pipelines\":"));
        }

        #[test]
        fn inspect_layout_reports_zero_payload_and_ghost_flag_for_ghost_columns() {
            let source = r#"
namespace Inspect.P31GhostLayout;

region Accounts[64] {
    u64 Balance;
    ghost u64 AuditShadow;
}
"#;
            let mut diags = DiagnosticBag::new();
            let module = parse_module(source, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("p31_ghost.dk"));

            let human = render_inspection("p31_ghost.dk", &module, &dir, true, false);
            assert!(
                human.contains("AuditShadow: type=u64, declared_align=64 B, element_size=0 B, banks=0, raw_payload_per_bank=0 B/bank B, raw_payload_total=0 B"),
                "expected 0-byte virtual payload for ghost column:\n{human}"
            );
            assert!(
                human.contains("layout_attrs: [ghost]"),
                "expected ghost layout attr in human output:\n{human}"
            );
            assert!(
                human.contains("total_raw_column_payload: 512 B"),
                "ghost column must not contribute to region raw payload (64 * 8 = 512 B):\n{human}"
            );

            let json = inspect_json("p31_ghost.dk", &module, &dir, &diags, true, false);
            assert!(
                json.contains("\"raw_column_payload_bytes\":512"),
                "region JSON payload must exclude ghost column:\n{json}"
            );
            assert!(
                json.contains("\"name\":\"Balance\"")
                    && json.contains("\"raw_payload_total_bytes\":512")
                    && json.contains("\"ghost\":false"),
                "physical column must report ghost=false:\n{json}"
            );
            assert!(
                json.contains("\"name\":\"AuditShadow\"")
                    && json.contains("\"element_size_bytes\":0")
                    && json.contains("\"banks\":0")
                    && json.contains("\"raw_payload_per_bank_bytes\":0")
                    && json.contains("\"raw_payload_total_bytes\":0")
                    && json.contains("\"ghost\":true"),
                "ghost column must report ghost=true and 0 payload bytes:\n{json}"
            );
        }

        #[cfg(unix)]
        #[test]
        fn atomic_replacement_refuses_symbolic_links() {
            use std::os::unix::fs::symlink;

            let target = fixture_path("symlink-target");
            let link = fixture_path("symlink");
            fs::write(&target, b"target content").unwrap();
            symlink(&target, &link).unwrap();
            assert!(atomic_replace(&link, b"target content", b"replacement").is_err());
            assert_eq!(fs::read(&target).unwrap(), b"target content");
            assert!(fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            fs::remove_file(link).unwrap();
            fs::remove_file(target).unwrap();
        }
    }

    #[cfg(test)]
    mod explain_tests {
        use super::*;
        use dekker_front::diag::AGENT_DIAGNOSTIC_HELP;

        #[test]
        fn registered_help_has_structured_explanations() {
            for &(code, help) in AGENT_DIAGNOSTIC_HELP {
                let text = explain(code).unwrap_or_else(|| panic!("missing {code}"));
                for expected in [code, help, "Why:", "Failing example:", "Fixed example:"] {
                    assert!(text.contains(expected), "{code} missing {expected}");
                }
                let detail = explanation_detail(code).unwrap();
                assert!(!detail.summary.is_empty() && !detail.why.is_empty());
                assert!(!detail.failing.is_empty() && !detail.fixed.is_empty());
            }
        }

        #[test]
        fn emitted_codes_are_explained() {
            for code in [
                "DK-E001", "DK-E002", "DK-E003", "DK-E010", "DK-E012", "DK-E100", "DK-E101",
                "DK-E102", "DK-E103", "DK-E104", "DK-E105", "DK-E108", "DK-E110", "DK-E112",
                "DK-E120", "DK-E121", "DK-E130", "DK-E131", "DK-E132", "DK-E140", "DK-E141",
                "DK-E142", "DK-E145", "DK-E150", "DK-E151", "DK-E152", "DK-E153", "DK-E154",
                "DK-E155", "DK-E156", "DK-E157", "DK-E211", "DK-E212", "DK-E213", "DK-E214",
                "DK-E215", "DK-E216", "DK-E217", "DK-E220", "DK-E230", "DK-E231", "DK-E301",
                "DK-E302", "DK-E303", "DK-E304", "DK-E305", "DK-E306", "DK-E307", "DK-E308",
                "DK-E309", "DK-E311", "DK-E312", "DK-E313", "DK-E314", "DK-E315", "DK-E316",
                "DK-E317", "DK-E318", "DK-E319", "DK-E320", "DK-E321", "DK-E322", "DK-E323",
                "DK-E324", "DK-E325", "DK-E326", "DK-E328", "DK-E329", "DK-E330", "DK-E331",
                "DK-E332", "DK-E333", "DK-E334", "DK-E335", "DK-E336", "DK-E337", "DK-E338",
                "DK-E339", "DK-E340", "DK-E341", "DK-E501", "DK-E502", "DK-E503", "DK-E504",
                "DK-E701", "DK-E702", "DK-E703", "DK-E704", "DK-E705", "DK-E706", "DK-E707",
                "DK-E708", "DK-E709", "DK-E710", "DK-E711", "DK-E712", "DK-E713", "DK-E714",
                "DK-E715", "DK-E910", "DK-E911", "DK-E920", "DK-E921", "DK-E922", "DK-P001",
                "DK-T001", "DK-T002", "DK-T003", "DK-T004", "DK-T005", "DK-T006", "DK-T007",
                "DK-T008", "DK-T009", "DK-T010", "DK-T011", "DK-W801", "DK-W802", "DK-W803",
                "DK-W804",
            ] {
                let text = explain(code).unwrap_or_else(|| panic!("missing {code}"));
                assert!(text.contains(code) && text.contains("Fixed example:"));
            }
        }

        #[test]
        fn lookup_is_case_insensitive_and_rejects_unknown_codes() {
            assert_eq!(explain("dk-e501"), explain("DK-E501"));
            assert!(explain("dk-e501").unwrap().starts_with("DK-E501:"));
            assert!(explain("DK-E999").is_none());
            assert!(explain("").is_none());
        }

        #[test]
        fn representative_examples_trigger_their_code_and_fixes_check() {
            for code in [
                "DK-E001", "DK-E002", "DK-E003", "DK-E010", "DK-E012", "DK-E100", "DK-E101",
                "DK-E102", "DK-E103", "DK-E104", "DK-E105", "DK-E108", "DK-E110", "DK-E112",
                "DK-E120", "DK-E121", "DK-E130", "DK-E131", "DK-E132", "DK-E140", "DK-E141",
                "DK-E142", "DK-E145", "DK-E211", "DK-E212", "DK-E213", "DK-E214", "DK-E215",
                "DK-E216", "DK-E217", "DK-E220", "DK-E301", "DK-E302", "DK-E303", "DK-E304",
                "DK-E305", "DK-E306", "DK-E307", "DK-E308", "DK-E309", "DK-E311", "DK-E312",
                "DK-E315", "DK-E316", "DK-E317", "DK-E318", "DK-E319", "DK-E320", "DK-E321",
                "DK-E322", "DK-E323", "DK-E324", "DK-E325", "DK-E326", "DK-E328", "DK-E501",
                "DK-E502", "DK-E503", "DK-E504", "DK-E701", "DK-E706", "DK-E707", "DK-E910",
                "DK-E911", "DK-T001", "DK-T002", "DK-T003", "DK-T004", "DK-T005", "DK-T006",
                "DK-T007", "DK-T008", "DK-T009", "DK-T010", "DK-T011",
            ] {
                let detail = explanation_detail(code).unwrap();
                for (source, should_fail) in [(detail.failing, true), (detail.fixed, false)] {
                    let source = if source.contains("namespace ") || code == "DK-E103" {
                        source.to_string()
                    } else {
                        format!("namespace Example;\n{source}\n")
                    };
                    let mut diags = DiagnosticBag::new();
                    let module = parse_module(&source, &mut diags);
                    let _ = lower_to_dir(&module, &mut diags);
                    if should_fail {
                        assert!(
                            diags.items().iter().any(|d| d.code == code),
                            "{code} failing example: {}",
                            diags.to_human("example.dk")
                        );
                    } else {
                        assert!(
                            !diags.has_errors(),
                            "{code} fixed example: {}",
                            diags.to_human("example.dk")
                        );
                    }
                }
            }
        }

        #[test]
        fn proof_example_changes_the_obligation_status() {
            let detail = explanation_detail("DK-P001").unwrap();
            for (source, status) in [
                (detail.failing, ProofStatus::Failed),
                (detail.fixed, ProofStatus::Proven),
            ] {
                let mut diags = DiagnosticBag::new();
                let module = parse_module(source, &mut diags);
                let dir = lower_to_dir(&module, &mut diags);
                assert!(!diags.has_errors(), "{}", diags.to_human("example.dk"));
                let report = verify_module_with_mode(
                    &module,
                    &dir,
                    SolverBackend::Builtin,
                    VerifyMode::Release,
                );
                assert!(report.obligations.iter().any(|o| o.status == status));
            }
        }
    }

    #[test]
    fn agent_budget_uses_strict_word_and_byte_upper_bounds() {
        let byte_limit = "x".repeat(AGENT_TOKEN_LIMIT * 4);
        assert_eq!(
            agent_token_estimate(&byte_limit).upper_bound,
            AGENT_TOKEN_LIMIT
        );
        assert!(
            check_agent_primer(byte_limit.as_bytes(), byte_limit.as_bytes())
                .unwrap_err()
                .contains("strict 2500-token budget")
        );

        let word_limit = "x ".repeat(1_852);
        assert_eq!(
            agent_token_estimate(&word_limit).upper_bound,
            AGENT_TOKEN_LIMIT + 1
        );
        assert!(
            check_agent_primer(word_limit.as_bytes(), word_limit.as_bytes())
                .unwrap_err()
                .contains("strict 2500-token budget")
        );
    }

    #[test]
    fn agent_check_rejects_byte_drift() {
        assert!(check_agent_primer(b"generated\n", b"generated\n").is_ok());
        assert!(check_agent_primer(b"generated\r\n", b"generated\n")
            .unwrap_err()
            .contains("differs"));
    }

    #[test]
    fn generated_primer_includes_current_core_syntax_and_diagnostics() {
        let primer = generate_agent_primer();
        for expected in [
            "`T?`",
            "`none`",
            "`??`",
            "`is some`",
            "`dekker fmt ",
            "`dekker doc ",
            "`dekker prove ",
            "`DK-T010`",
            "`DK-E309`",
        ] {
            assert!(primer.contains(expected), "missing {expected}");
        }
    }

    mod run_build_dir_tests {
        use super::*;

        #[test]
        fn default_private_run_dir_is_unique_private_and_cleaned_up_on_drop() {
            let first = RunBuildDir::resolve_with_env(None, None)
                .expect("first private run dir should be created");
            let second = RunBuildDir::resolve_with_env(None, Some("   "))
                .expect("second private run dir should be created");

            let legacy_shared = env::temp_dir().join("dekker0-build");
            let first_path = first.path().to_path_buf();
            let second_path = second.path().to_path_buf();

            assert_ne!(first_path, legacy_shared);
            assert_ne!(second_path, legacy_shared);
            assert_ne!(first_path, second_path);
            assert!(first_path.is_dir());
            assert!(second_path.is_dir());
            assert!(first.cleanup);
            assert!(second.cleanup);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let first_mode = fs::metadata(&first_path)
                    .expect("first metadata")
                    .permissions()
                    .mode()
                    & 0o777;
                let second_mode = fs::metadata(&second_path)
                    .expect("second metadata")
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(first_mode, 0o700);
                assert_eq!(second_mode, 0o700);
            }

            let c_path = first_path.join("demo.c");
            first
                .write_artifact(&c_path, b"int main(void) { return 0; }\n")
                .expect("fresh artifact write in private dir should succeed");
            assert!(c_path.is_file());
            let dup_err = first.write_artifact(&c_path, b"overwrite").expect_err(
                "private dir artifact write must use create_new and refuse existing files",
            );
            assert_eq!(dup_err.kind(), std::io::ErrorKind::AlreadyExists);

            drop(first);
            drop(second);

            assert!(
                !first_path.exists(),
                "first private dir must be removed on drop"
            );
            assert!(
                !second_path.exists(),
                "second private dir must be removed on drop"
            );
        }

        #[test]
        fn explicit_build_dir_and_env_preserve_directory_on_drop() {
            let sandbox = RunBuildDir::create_private_in(&env::temp_dir()).expect("sandbox root");

            let flag_dir = sandbox.path().join("explicit-flag-dir");
            let env_dir = sandbox.path().join("explicit-env-dir");

            {
                let from_flag = RunBuildDir::resolve_with_env(
                    Some(flag_dir.clone()),
                    Some(&env_dir.to_string_lossy()),
                )
                .expect("flag override should succeed");
                assert_eq!(from_flag.path(), flag_dir.as_path());
                assert!(!from_flag.cleanup);

                let c_path = from_flag.path().join("app.c");
                from_flag
                    .write_artifact(&c_path, b"// v1\n")
                    .expect("initial write in explicit dir");
                from_flag
                    .write_artifact(&c_path, b"// v2\n")
                    .expect("overwrite regular file in explicit dir");
                assert_eq!(fs::read(&c_path).expect("read app.c"), b"// v2\n");
            }
            assert!(
                flag_dir.is_dir(),
                "--build-dir directory must remain after drop"
            );
            assert!(
                !env_dir.exists(),
                "--build-dir flag must take precedence over DEKKER_BUILD_DIR"
            );

            {
                let from_env = RunBuildDir::resolve_with_env(
                    None,
                    Some(&format!("  {}  ", env_dir.to_string_lossy())),
                )
                .expect("DEKKER_BUILD_DIR should succeed");
                assert_eq!(from_env.path(), env_dir.as_path());
                assert!(!from_env.cleanup);

                let proofs_path = from_env.path().join("app.proofs.json");
                from_env
                    .write_artifact(&proofs_path, b"{}\n")
                    .expect("write proofs in explicit env dir");
            }
            assert!(
                env_dir.is_dir(),
                "DEKKER_BUILD_DIR directory must remain after drop"
            );
            assert!(env_dir.join("app.proofs.json").is_file());
        }

        #[test]
        fn private_dir_skips_preexisting_collision_and_fails_closed_when_exhausted() {
            let sandbox = RunBuildDir::create_private_in(&env::temp_dir()).expect("sandbox root");
            let precreated = sandbox.path().join("collision-0");
            fs::create_dir(&precreated).expect("pre-create colliding dir");
            let sentinel = precreated.join("attacker.txt");
            fs::write(&sentinel, b"untouched").expect("write sentinel");

            let created = RunBuildDir::create_private_with_names(sandbox.path(), |attempt| {
                format!("collision-{attempt}")
            })
            .expect("should skip pre-created collision-0 and create collision-1");

            assert_eq!(created.path(), sandbox.path().join("collision-1").as_path());
            assert!(created.cleanup);
            assert_eq!(
                fs::read(&sentinel).expect("sentinel should remain untouched"),
                b"untouched"
            );

            let exhausted = RunBuildDir::create_private_with_names(sandbox.path(), |_| {
                "collision-0".to_string()
            });
            let err = match exhausted {
                Ok(_) => panic!("must fail closed when every candidate already exists"),
                Err(err) => err,
            };
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

            let created_path = created.path().to_path_buf();
            drop(created);
            assert!(!created_path.exists());
            assert!(precreated.is_dir(), "pre-existing dir must not be deleted");
        }

        #[test]
        fn explicit_build_dir_refuses_symlink_artifact_target() {
            let sandbox = RunBuildDir::create_private_in(&env::temp_dir()).expect("sandbox root");
            let explicit_path = sandbox.path().join("user-build");
            let victim = sandbox.path().join("victim.txt");
            fs::write(&victim, b"original").expect("create victim file");

            let build_dir = RunBuildDir::resolve_with_env(Some(explicit_path), None)
                .expect("create explicit dir");
            let link_path = build_dir.path().join("app.c");

            #[cfg(unix)]
            let symlink_created = {
                std::os::unix::fs::symlink(&victim, &link_path).expect("create unix symlink");
                true
            };
            #[cfg(windows)]
            let symlink_created = match std::os::windows::fs::symlink_file(&victim, &link_path) {
                Ok(()) => true,
                Err(err)
                    if err.kind() == std::io::ErrorKind::PermissionDenied
                        || err.raw_os_error() == Some(1314) =>
                {
                    false
                }
                Err(err) => panic!("unexpected error creating symlink: {err}"),
            };
            #[cfg(not(any(unix, windows)))]
            let symlink_created = false;

            if symlink_created {
                let err = build_dir
                    .write_artifact(&link_path, b"clobbered")
                    .expect_err("must refuse to write through symlink");
                assert!(
                    err.to_string().contains("symbolic link"),
                    "unexpected error: {err}"
                );
                assert_eq!(
                    fs::read(&victim).expect("victim must remain unchanged"),
                    b"original"
                );
            }
        }

        #[test]
        fn check_perf_flag_accepts_warnings_without_failing_status() {
            let src = "namespace Demo.Perf;\nregion Items[16] { u64 Val; }\nu64 SumIt(in Items r) { return r.Sum(Val); }\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module(src, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors());
            dekker_dir::crdt_perf::check_perf_lints(&module, &dir, &mut diags);
            diags.push(Diagnostic {
                code: "DK-W800".to_string(),
                severity: Severity::Warning,
                category: "perf".to_string(),
                message: "synthetic perf lint".to_string(),
                span: Span::default(),
                hint: None,
                repair_options: Vec::new(),
                ebnf_hint: None,
            });
            assert!(
                !diags.has_errors(),
                "perf warnings must not mark DiagnosticBag as error"
            );
            let json = diags.to_json("perf.dk");
            assert!(json.contains("\"status\": \"OK\""));
            assert!(json.contains("\"severity\": \"warning\""));
        }
    }

    mod u1_cli_tests {
        use super::*;
        use dekker_dir::bck_check::BckHoleInfo;

        #[test]
        fn check_agent_diag_emits_jsonl_with_dk_and_bck_codes() {
            let args = ["bad.bck", "--agent-diag"].map(str::to_string);
            let parsed = parse_check_args(&args).expect("parse --agent-diag");
            assert_eq!(parsed.path, "bad.bck");
            assert_eq!(parsed.mode, CheckOutputMode::AgentDiag);

            let src = "namespace Demo;\nbool Mix(bool a, bool b, bool c) { return a && b || c; }\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module_for_path(Path::new("mix.dk"), src, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            diags.error(
                "DK-E150",
                "syntax",
                "bare `=` is forbidden in `.bck`",
                Span::new(12, 13, 3, 7),
            );
            assert!(diags.has_errors());

            let (stdout, emit_stderr) = render_check_output(
                "bad.bck",
                &module,
                &dir,
                0,
                1,
                &diags,
                CheckOutputMode::AgentDiag,
            );
            assert!(!emit_stderr, "--agent-diag must not emit human stderr");
            let jsonl = stdout.expect("agent-diag stdout");
            assert!(
                jsonl.contains("\"code\":\"DK-E145\",\"bck_code\":\"E_MIXED_BOOL\""),
                "missing E_MIXED_BOOL line:\n{jsonl}"
            );
            assert!(
                jsonl.contains(
                    "\"code\":\"DK-E150\",\"bck_code\":\"E_BARE_EQ\",\"file\":\"bad.bck\""
                ),
                "missing E_BARE_EQ line:\n{jsonl}"
            );
            assert!(!jsonl.contains("OK:"));

            let clean_src = "namespace Demo;\nu64 Id(u64 x) { return x; }\n";
            let mut clean_diags = DiagnosticBag::new();
            let clean_mod = parse_module_for_path(Path::new("ok.dk"), clean_src, &mut clean_diags);
            let clean_dir = lower_to_dir(&clean_mod, &mut clean_diags);
            assert!(!clean_diags.has_errors());
            let (clean_out, clean_stderr) = render_check_output(
                "ok.dk",
                &clean_mod,
                &clean_dir,
                0,
                1,
                &clean_diags,
                CheckOutputMode::AgentDiag,
            );
            assert!(!clean_stderr);
            assert_eq!(clean_out.as_deref(), Some(""));
        }

        #[test]
        fn check_hole_json_outputs_json_even_when_e_hole_error_is_present() {
            let args = ["hole.bck", "--hole-json"].map(str::to_string);
            let parsed = parse_check_args(&args).expect("parse --hole-json");
            assert_eq!(parsed.path, "hole.bck");
            assert_eq!(parsed.mode, CheckOutputMode::HoleJson);

            let src = "namespace Demo;\nu64 AddOne(u64 x) { return x; }\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module_for_path(Path::new("hole.dk"), src, &mut diags);
            let mut dir = lower_to_dir(&module, &mut diags);
            dir.bck_holes.push(BckHoleInfo {
                fn_name: "add_one".to_string(),
                expected_ty: "u64".to_string(),
                caps: vec!["Console".to_string()],
                locals: vec![("x".to_string(), "u64".to_string())],
                span: Span::new(42, 44, 4, 12),
            });
            diags.error(
                "DK-E334",
                "hole",
                "typed synthesis hole `??` of type `u64`",
                Span::new(42, 44, 4, 12),
            );
            assert!(
                diags.has_errors(),
                "DK-E334 must mark DiagnosticBag as having errors so check exits non-zero"
            );

            let (stdout, emit_stderr) = render_check_output(
                "hole.bck",
                &module,
                &dir,
                0,
                1,
                &diags,
                CheckOutputMode::HoleJson,
            );
            assert!(!emit_stderr);
            let hole_json = stdout.expect("hole-json stdout");
            assert_eq!(hole_json, format_holes_json("hole.bck", &dir.bck_holes));
            assert!(hole_json.trim_start().starts_with('{'), "{hole_json}");
            assert!(hole_json.contains("\"holes\""), "{hole_json}");
        }

        #[test]
        fn outline_subcommand_accepts_holes_and_rejects_non_hole_errors() {
            let ok_args = ["demo.bck"].map(str::to_string);
            assert_eq!(parse_outline_args(&ok_args).unwrap(), "demo.bck");
            assert!(parse_outline_args(&[]).is_err());
            assert!(parse_outline_args(&["a.bck".into(), "b.bck".into()]).is_err());
            assert!(parse_outline_args(&["--unknown".into()]).is_err());

            let bck_src = "@profile(systems)\nmodule demo exports [id]\nfn id(x : u64) -> u64 {\n    return x\n}\n";
            let mut diags = DiagnosticBag::new();
            let module = parse_module_for_path(Path::new("demo.bck"), bck_src, &mut diags);
            let outline = render_module_outline(&module, &mut diags)
                .expect("outline must succeed on valid .bck module");
            let expected_dir = lower_to_dir(&module, &mut DiagnosticBag::new());
            assert_eq!(outline, emit_bcki_outline(&module, &expected_dir));

            // Synthesis holes (`DK-E334` / `E_HOLE`) must not block `.bcki` outline emission.
            let mut hole_only_diags = DiagnosticBag::new();
            hole_only_diags.error("DK-E334", "hole", "typed hole `??`", Span::new(0, 2, 1, 1));
            assert!(!has_non_hole_errors(&hole_only_diags));
            assert!(render_module_outline(&module, &mut hole_only_diags).is_some());

            // Non-hole compile errors must fail closed.
            let bad_dk = "namespace Demo;\nu64 Bad() { return undeclaredSymbol; }\n";
            let mut bad_diags = DiagnosticBag::new();
            let bad_mod = parse_module_for_path(Path::new("bad.dk"), bad_dk, &mut bad_diags);
            assert!(render_module_outline(&bad_mod, &mut bad_diags).is_none());
            assert!(has_non_hole_errors(&bad_diags));
        }

        #[test]
        fn view_subcommand_parses_style_aliases_and_projects_modules() {
            assert_eq!(
                parse_view_args(&["demo.bck".into(), "--style=classic".into()]).unwrap(),
                ("demo.bck", SyntaxStyle::Classic)
            );
            assert_eq!(
                parse_view_args(&["demo.dk".into(), "--style=clean".into()]).unwrap(),
                ("demo.dk", SyntaxStyle::Clean)
            );
            assert_eq!(
                parse_view_args(&["demo.bck".into(), "--c-style".into()]).unwrap(),
                ("demo.bck", SyntaxStyle::Classic)
            );
            assert_eq!(
                parse_view_args(&["demo.dk".into(), "--bck-style".into()]).unwrap(),
                ("demo.dk", SyntaxStyle::Clean)
            );
            assert_eq!(
                parse_view_args(&["demo.dk".into(), "--style".into(), "clean".into()]).unwrap(),
                ("demo.dk", SyntaxStyle::Clean)
            );
            assert!(parse_view_args(&["demo.dk".into()]).is_err());
            assert!(parse_view_args(&["demo.dk".into(), "--style=invalid".into()]).is_err());

            let dk_src = "namespace Demo;\npub u64 Id(u64 x) {\n    return x;\n}\n";
            let projected = run_view_on_source(Path::new("demo.dk"), dk_src, SyntaxStyle::Clean)
                .expect("view --style=clean on valid .dk");
            let mut diags = DiagnosticBag::new();
            let parsed = parse_module_for_path(Path::new("demo.dk"), dk_src, &mut diags);
            assert_eq!(projected, render_module_style(&parsed, SyntaxStyle::Clean));

            assert!(
                run_view_on_source(
                    Path::new("broken.dk"),
                    "namespace Demo;\nvoid Broken( {\n",
                    SyntaxStyle::Clean
                )
                .is_err(),
                "view must fail closed on parse errors"
            );
        }

        #[test]
        fn fmt_heal_and_convert_support_bck_files_and_directories() {
            let heal_raw = ["demo.bck".into(), "--heal".into()];
            let heal_args = parse_fmt_args(&heal_raw).unwrap();
            assert!(heal_args.heal);
            assert!(heal_args.convert_style.is_none());

            let conv_raw = ["demo.dk".into(), "--convert=clean".into(), "--write".into()];
            let conv_args = parse_fmt_args(&conv_raw).unwrap();
            assert_eq!(conv_args.convert_style, Some(SyntaxStyle::Clean));
            assert!(conv_args.write_in_place);

            assert!(parse_fmt_args(&[
                "demo.bck".into(),
                "--check".into(),
                "--convert=classic".into()
            ])
            .is_err());
            assert!(
                parse_fmt_args(&["a.bck".into(), "b.bck".into(), "--convert=classic".into()])
                    .is_err()
            );

            // `--heal` normalizes CRLF and pre-passes `.bck` source through `heal_bck_source`.
            let unhealed =
                "@profile(systems)\r\nmodule demo exports [inc]\r\nfn inc(x : i64) -> i64 {\r\n    let y = x + 1;\r\n    return y;\r\n}\r\n";
            let healed_fmt = format_file_contents(Path::new("demo.bck"), unhealed, true)
                .expect("fmt --heal on .bck source");
            assert!(!healed_fmt.contains('\r'), "formatted .bck must be LF-only");
            assert!(!healed_fmt.is_empty());

            // `--convert=clean` on a `.dk` file renders via `render_module_style`.
            let dk_src = "namespace Demo;\npub u64 Id(u64 x) {\n    return x;\n}\n";
            let converted =
                convert_file_contents(Path::new("demo.dk"), dk_src, SyntaxStyle::Clean, false)
                    .expect("fmt --convert=clean on .dk");
            let mut diags = DiagnosticBag::new();
            let parsed_dk = parse_module_for_path(Path::new("demo.dk"), dk_src, &mut diags);
            assert_eq!(
                converted,
                render_module_style(&parsed_dk, SyntaxStyle::Clean)
            );

            // Directory expansion discovers both `.bck` and `.dk` files deterministically.
            let sandbox = RunBuildDir::create_private_in(&env::temp_dir()).expect("fmt sandbox");
            let sub = sandbox.path().join("pkg");
            fs::create_dir_all(&sub).unwrap();
            let bck_file = sub.join("a_clean.bck");
            let dk_file = sub.join("b_classic.dk");
            fs::write(
                &bck_file,
                "@profile(systems)\nmodule demo exports [f]\nfn f() {\n    return\n}\n",
            )
            .unwrap();
            fs::write(&dk_file, "namespace Demo;\nvoid F() { }\n").unwrap();
            let sub_str = sub.to_string_lossy().into_owned();
            let mut expand_diags = DiagnosticBag::new();
            let discovered = expand_fmt_targets(&[sub_str.as_str()], &mut expand_diags)
                .expect("expand directory with .bck and .dk");
            assert_eq!(
                discovered,
                vec![
                    bck_file.to_string_lossy().into_owned(),
                    dk_file.to_string_lossy().into_owned(),
                ]
            );

            // Explain also resolves Binchkn `E_*` diagnostic aliases directly.
            assert_eq!(explain("E_BARE_EQ"), explain("DK-E150"));
            assert!(explain("E_SECRET_BRANCH")
                .unwrap()
                .contains("E_SECRET_BRANCH"));
        }

        #[test]
        fn run_entry_validation_supports_bck_main_verify_and_script_stmts() {
            // Classic `.dk` requires `Main()`.
            let dk_lib = "namespace Demo;\npub u64 Add(u64 a, u64 b) { return a +% b; }\n";
            let mut d1 = DiagnosticBag::new();
            let m_dk_lib = parse_module_for_path(Path::new("lib.dk"), dk_lib, &mut d1);
            let dir_dk_lib = lower_to_dir(&m_dk_lib, &mut d1);
            assert!(!d1.has_errors());
            assert!(!has_runnable_entry(&m_dk_lib, &dir_dk_lib));

            let dk_app = "namespace Demo;\ni32 Main() { return 0; }\n";
            let mut d2 = DiagnosticBag::new();
            let m_dk_app = parse_module_for_path(Path::new("app.dk"), dk_app, &mut d2);
            let dir_dk_app = lower_to_dir(&m_dk_app, &mut d2);
            assert!(!d2.has_errors());
            assert!(has_runnable_entry(&m_dk_app, &dir_dk_app));

            // Clean `.bck` library without `fn main`, `verify`, or `top_stmts` is not runnable.
            let bck_lib = "@profile(systems)\nmodule demo.lib exports [id]\nfn id(x : u64) -> u64 {\n    return x\n}\n";
            let mut d3 = DiagnosticBag::new();
            let m_bck_lib = parse_module_for_path(Path::new("lib.bck"), bck_lib, &mut d3);
            let dir_bck_lib = lower_to_dir(&m_bck_lib, &mut d3);
            assert!(!d3.has_errors(), "{}", d3.to_human("lib.bck"));
            assert!(!has_runnable_entry(&m_bck_lib, &dir_bck_lib));

            // Clean `.bck` with `fn main` is runnable.
            let bck_main = "@profile(script)\nfn main() -> unit using [Console] {\n    Console.println(\"ok\")\n}\n";
            let mut d4 = DiagnosticBag::new();
            let m_bck_main = parse_module_for_path(Path::new("app.bck"), bck_main, &mut d4);
            let dir_bck_main = lower_to_dir(&m_bck_main, &mut d4);
            assert!(!d4.has_errors(), "{}", d4.to_human("app.bck"));
            assert!(has_runnable_entry(&m_bck_main, &dir_bck_main));

            // Clean `.bck` with `verify` block is runnable.
            let bck_verify = "@profile(systems)\nmodule demo.spec exports []\nverify smoke {\n    let ok_flag := true\n    check ok_flag\n}\n";
            let mut d5 = DiagnosticBag::new();
            let m_bck_verify = parse_module_for_path(Path::new("spec.bck"), bck_verify, &mut d5);
            let dir_bck_verify = lower_to_dir(&m_bck_verify, &mut d5);
            assert!(!d5.has_errors(), "{}", d5.to_human("spec.bck"));
            assert!(has_runnable_entry(&m_bck_verify, &dir_bck_verify));

            // Clean `.bck` with top-level script statement (`top_stmts`) is runnable.
            let mut m_script = m_bck_lib.clone();
            let sp = Span::new(0, 0, 1, 1);
            let e_lit = m_script
                .arena
                .alloc_expr(dekker_front::ast::Expr::IntLit("0".into()), sp);
            let s_top = m_script
                .arena
                .alloc_stmt(dekker_front::ast::Stmt::ExprStmt(e_lit), sp);
            m_script.top_stmts.push(s_top);
            assert!(has_runnable_entry(&m_script, &dir_bck_lib));

            // `cmd_run_inner` rejects non-runnable `.bck` library cleanly with exit code 1,
            // and missing-target diagnostic mentions `<file.dk|file.bck|dekker.toml>`.
            assert_eq!(cmd_run_inner(&[]), 2);
            let sandbox = RunBuildDir::create_private_in(&env::temp_dir()).expect("run sandbox");
            let lib_path = sandbox.path().join("only_lib.bck");
            fs::write(&lib_path, bck_lib).unwrap();
            assert_eq!(cmd_run_inner(&[lib_path.to_string_lossy().into_owned()]), 1);
        }

        #[test]
        fn view_supports_dekker_toml_and_package_directories_and_missing_target_mentions_bck() {
            let err_check = parse_check_args(&[]).unwrap_err();
            assert!(
                err_check.contains("<file.dk|file.bck|dekker.toml>"),
                "{err_check}"
            );
            let err_outline = parse_outline_args(&[]).unwrap_err();
            assert!(
                err_outline.contains("<file.dk|file.bck|dekker.toml>"),
                "{err_outline}"
            );
            let err_view = parse_view_args(&[]).unwrap_err();
            assert!(
                err_view.contains("<file.dk|file.bck|dekker.toml>"),
                "{err_view}"
            );
            let err_inspect = parse_inspect_args(&[]).unwrap_err();
            assert!(
                err_inspect.contains("<file.dk|file.bck|dekker.toml>"),
                "{err_inspect}"
            );
            let err_fmt = parse_fmt_args(&[]).unwrap_err();
            assert!(
                err_fmt.contains("<file.dk|file.bck|dekker.toml>"),
                "{err_fmt}"
            );

            let sandbox =
                RunBuildDir::create_private_in(&env::temp_dir()).expect("view pkg sandbox");
            let pkg_dir = sandbox.path().join("view_pkg");
            let src_dir = pkg_dir.join("src");
            fs::create_dir_all(&src_dir).unwrap();
            let manifest = pkg_dir.join("dekker.toml");
            fs::write(
                &manifest,
                "[package]\nname = \"view_pkg\"\nversion = \"0.1.0\"\nmodules = [\"src/lib.bck\"]\n",
            )
            .unwrap();
            let bck_mod = src_dir.join("lib.bck");
            fs::write(
                &bck_mod,
                "@profile(systems)\nmodule view_pkg.lib exports [double_val]\n\nfn double_val(x : u64) -> u64 {\n    return x + x\n}\n",
            )
            .unwrap();

            let from_dir = run_view_target(&pkg_dir.to_string_lossy(), SyntaxStyle::Classic)
                .expect("view pkg dir");
            let from_manifest = run_view_target(&manifest.to_string_lossy(), SyntaxStyle::Classic)
                .expect("view dekker.toml");
            assert_eq!(from_dir, from_manifest);
            assert!(
                from_dir.contains("double_val"),
                "expected projected Classic view of package:\n{from_dir}"
            );

            let clean_proj = run_view_target(&pkg_dir.to_string_lossy(), SyntaxStyle::Clean)
                .expect("view pkg dir clean");
            assert!(
                clean_proj.contains("fn double_val"),
                "expected projected Clean view of package:\n{clean_proj}"
            );

            // Directory without `dekker.toml` fails closed instead of panicking on directory read.
            let empty_dir = sandbox.path().join("no_manifest");
            fs::create_dir_all(&empty_dir).unwrap();
            assert!(run_view_target(&empty_dir.to_string_lossy(), SyntaxStyle::Clean).is_err());
        }

        #[test]
        fn cmd_prove_exit_behavior_for_unimplemented_and_failed_in_dev_vs_release() {
            // CLI argument validation fails closed with exit code 2.
            let (code_missing, _, err_missing) = run_prove_command(&[], false);
            assert_eq!(code_missing, 2);
            assert!(err_missing.contains("<file.dk|file.bck|dekker.toml>"));

            let (code_bad_emit, _, err_bad_emit) =
                run_prove_command(&["demo.dk".into(), "--emit-smt".into()], false);
            assert_eq!(code_bad_emit, 2);
            assert!(err_bad_emit.contains("--emit-smt"));

            let sandbox =
                RunBuildDir::create_private_in(&env::temp_dir()).expect("prove cli sandbox");

            // 1. Module with `Unimplemented` (`todo;`) obligation:
            //    `--mode=dev` permits partial progress (exit 0, status PARTIAL),
            //    `--mode=release` (and default omit) fails closed (exit 1, status PARTIAL).
            let todo_path = sandbox.path().join("todo_ob.dk");
            fs::write(
                &todo_path,
                "namespace Cli.ProveTodo;\nu64 Pending(u64 x) ensures(result >= x) todo;\n",
            )
            .unwrap();
            let todo_str = todo_path.to_string_lossy().into_owned();

            let (dev_code, dev_out, dev_err) = run_prove_command(
                &[
                    todo_str.clone(),
                    "--solver=builtin".into(),
                    "--mode=dev".into(),
                ],
                false,
            );
            assert_eq!(
                dev_code, 0,
                "`dekker0 prove --mode=dev` must exit 0 when only Unimplemented obligations exist:\nstdout={dev_out}\nstderr={dev_err}"
            );
            assert!(dev_out.contains("Status: PARTIAL [mode=dev]"), "{dev_out}");

            let (rel_code, rel_out, _) = run_prove_command(
                &[
                    todo_str.clone(),
                    "--solver=builtin".into(),
                    "--mode=release".into(),
                ],
                false,
            );
            assert_eq!(
                rel_code, 1,
                "`dekker0 prove --mode=release` must fail closed (exit 1) when Unimplemented obligations exist:\n{rel_out}"
            );
            assert!(
                rel_out.contains("Status: PARTIAL [mode=release]"),
                "{rel_out}"
            );

            let (def_code, def_json, _) = run_prove_command(
                &[todo_str, "--solver=builtin".into(), "--json".into()],
                false,
            );
            assert_eq!(def_code, 1, "default prove mode must be release (exit 1)");
            assert!(def_json.contains("\"status\": \"PARTIAL\""), "{def_json}");
            assert!(
                def_json.contains("\"status\": \"UNIMPLEMENTED\""),
                "{def_json}"
            );

            // 2. Module with a violated `ensures` contract (`Failed`) exits 1 in BOTH dev and release.
            let fail_path = sandbox.path().join("fail_ob.dk");
            fs::write(
                &fail_path,
                "namespace Cli.ProveFail;\nu64 Broken(u64 x) ensures(result > x) { return x; }\n",
            )
            .unwrap();
            let fail_str = fail_path.to_string_lossy().into_owned();

            let (fail_dev_code, fail_dev_out, _) = run_prove_command(
                &[
                    fail_str.clone(),
                    "--solver=builtin".into(),
                    "--mode=dev".into(),
                ],
                false,
            );
            assert_eq!(
                fail_dev_code, 1,
                "violated contract (`Failed`) must exit 1 even in --mode=dev:\n{fail_dev_out}"
            );
            let (fail_rel_code, _, _) = run_prove_command(
                &[fail_str, "--solver=builtin".into(), "--mode=release".into()],
                false,
            );
            assert_eq!(fail_rel_code, 1);

            // 3. Package with `[policy] max_solver_ms` ceiling violation fails closed in `prove --json` with DK-E703.
            let pkg_dir = sandbox.path().join("bad_solver_pkg");
            fs::create_dir_all(pkg_dir.join("src")).unwrap();
            fs::write(
                pkg_dir.join("dekker.toml"),
                "[package]\nname = \"bad_solver_pkg\"\nversion = \"0.1.0\"\nmodules = [\"src/lib.dk\"]\n\n[policy]\nmax_solver_ms = 100\n",
            )
            .unwrap();
            fs::write(
                pkg_dir.join("src").join("lib.dk"),
                "[ModulePolicy(MaxSolverMs = 500)]\nnamespace BadSolverPkg;\nu64 Id(u64 x) { return x; }\n",
            )
            .unwrap();
            let (pkg_code, pkg_json, _) = run_prove_command(
                &[pkg_dir.to_string_lossy().into_owned(), "--json".into()],
                false,
            );
            assert_eq!(pkg_code, 1);
            assert!(pkg_json.contains("\"code\": \"DK-E703\""), "{pkg_json}");
        }

        #[test]
        fn p35_fuzz_cli_parses_flags_and_exits_nonzero_on_finding_zero_on_clean() {
            assert!(parse_fuzz_args(&[]).is_err());
            assert!(parse_fuzz_args(&["demo.dk".into()]).is_err());
            let fuzz_raw = [
                "--guided".into(),
                "demo.dk".into(),
                "--seeds".into(),
                "32".into(),
                "--seed".into(),
                "0x1234".into(),
                "--fn".into(),
                "Parse".into(),
                "--json".into(),
            ];
            let parsed = parse_fuzz_args(&fuzz_raw).expect("parse valid fuzz args");
            assert!(parsed.guided);
            assert_eq!(parsed.path, "demo.dk");
            assert_eq!(parsed.max_seeds, 32);
            assert_eq!(parsed.rng_seed, 0x1234);
            assert_eq!(parsed.target_fn.as_deref(), Some("Parse"));
            assert!(parsed.json_mode);

            let sandbox =
                RunBuildDir::create_private_in(&env::temp_dir()).expect("fuzz cli sandbox");
            let buggy_path = sandbox.path().join("magic_bug.dk");
            fs::write(
                &buggy_path,
                "namespace Cli.FuzzBug;\npub u32 Parse(u32 magic, u32 payload) {\n    if (magic == 0xCAFEBABE && payload > 100) {\n        u32 x = payload - 200;\n        return x;\n    }\n    return 0;\n}\n",
            )
            .unwrap();
            let (code_bug, out_json, _) = run_fuzz_command(&[
                "--guided".into(),
                buggy_path.to_string_lossy().into_owned(),
                "--seeds".into(),
                "32".into(),
                "--json".into(),
            ]);
            assert_eq!(code_bug, 1, "buggy target must exit 1:\n{out_json}");
            assert!(out_json.contains("\"arith_underflow\""), "{out_json}");
            assert!(out_json.contains("0xCAFEBABE"), "{out_json}");

            let safe_path = sandbox.path().join("safe_fn.dk");
            fs::write(
                &safe_path,
                "namespace Cli.FuzzSafe;\npub u32 SafeSub(u32 a, u32 b) requires(a >= b) {\n    return a - b;\n}\n",
            )
            .unwrap();
            let (code_safe, out_human, _) = run_fuzz_command(&[
                "--guided".into(),
                safe_path.to_string_lossy().into_owned(),
                "--seeds".into(),
                "24".into(),
            ]);
            assert_eq!(
                code_safe, 0,
                "properly guarded fn must exit 0:\n{out_human}"
            );
            assert!(out_human.contains("Findings: 0"), "{out_human}");
        }

        #[test]
        fn p35_build_and_dmeta_flags_parse_and_fail_closed_on_corrupt_dmeta() {
            let build_raw = [
                "app.dk".into(),
                "--release".into(),
                "--prove-elide".into(),
                "--emit=dmeta".into(),
                "-o".into(),
                "out.dmeta".into(),
            ];
            let b_args = parse_build_args(&build_raw).expect("parse build flags");
            assert_eq!(b_args.file, "app.dk");
            assert!(b_args.release_mode);
            assert!(b_args.prove_elide);
            assert_eq!(b_args.emit_mode, "dmeta");
            assert_eq!(b_args.out_path.as_deref(), Some("out.dmeta"));
            assert!(parse_build_args(&["app.dk".into(), "--emit=wasm".into()]).is_err());

            let sandbox =
                RunBuildDir::create_private_in(&env::temp_dir()).expect("dmeta cli sandbox");
            let bad_dmeta = sandbox.path().join("corrupt.dmeta");
            fs::write(&bad_dmeta, b"NOT_DMETA_MAGIC").unwrap();
            let res = try_load_dmeta(&bad_dmeta.to_string_lossy())
                .expect(".dmeta extension must be intercepted");
            assert!(res.is_err(), "corrupt .dmeta must fail closed");

            let magic_no_ext = sandbox.path().join("artifact_bin");
            fs::write(&magic_no_ext, DMETA_MAGIC).unwrap();
            let res_magic = try_load_dmeta(&magic_no_ext.to_string_lossy())
                .expect("DKMETA01 magic bytes must be intercepted");
            assert!(res_magic.is_err(), "truncated DKMETA01 must fail closed");

            let normal_dk = sandbox.path().join("normal.dk");
            fs::write(&normal_dk, "namespace Demo;\nvoid F() { }\n").unwrap();
            assert!(
                try_load_dmeta(&normal_dk.to_string_lossy()).is_none(),
                "ordinary .dk source must not be treated as .dmeta"
            );

            // `--release` run must fail closed before invoking the C compiler when a proof fails.
            let fail_run = sandbox.path().join("fail_release.dk");
            fs::write(
                &fail_run,
                "namespace Cli.FailRelease;\nu64 Bad(u64 x) ensures(result > x) { return x; }\ni32 Main() { return 0; }\n",
            )
            .unwrap();
            assert_eq!(
                cmd_run_inner(&[fail_run.to_string_lossy().into_owned(), "--release".into()]),
                1,
                "`dekker0 run --release` must fail closed on failed proof obligations"
            );

            // Proof Merkle root computation matches `dekker.proofs.json` and round-trips `.dmeta`.
            let mut diags = DiagnosticBag::new();
            let module = parse_module(
                "namespace Demo.Merkle;\npub u32 Safe(u32 a, u32 b) requires(a >= b) { return a - b; }\npub u32 GuardedAdd(u32 a, u32 b) { if (a > u32.MaxValue - b) { return 0; } return a + b; }\n",
                &mut diags,
            );
            let dir = lower_to_dir(&module, &mut diags);
            let report =
                verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
            let r1 = compute_proof_merkle_roots(&dir, &report, &[]);
            let r2 = compute_proof_merkle_roots(&dir, &report, &[]);
            assert_eq!(r1, r2);
            assert_ne!(r1.0, [0u8; 32]);
            assert_ne!(r1.2, [0u8; 32]);

            let bytes = encode_dmeta(
                &module,
                &dir,
                "demo_merkle",
                "0.2.0",
                r1.0,
                r1.2,
                report.obligations.len() as u32,
                true,
                &[],
            );
            let dmeta_file = sandbox.path().join("demo_merkle.dmeta");
            fs::write(&dmeta_file, &bytes).unwrap();
            let decoded = try_load_dmeta(&dmeta_file.to_string_lossy())
                .expect("valid .dmeta file must be intercepted")
                .expect("valid .dmeta must decode cleanly");
            assert_eq!(decoded.proof_merkle_root, r1.2);
            assert!(emit_bcki_from_dmeta(&decoded).contains("GuardedAdd"));
            assert!(render_dmeta_inspect(&decoded, true).contains("\"proof_merkle_root\""));

            let proofs_json =
                emit_verified_proofs_json_with_deps(&module, &dir, &report, "demo_merkle", "", &[]);
            let expected_hex = dekker_dir::sha256::sha256_to_hex(&r1.2);
            assert!(
                proofs_json.contains(&format!("\"proof_merkle_root\": \"{expected_hex}\"")),
                "`.dmeta` and `dekker.proofs.json` must share the exact same proof_merkle_root"
            );

            // End-to-end SMT -> ProvenOps -> C23 trap elision check.
            let elided_c = emit_c23_with_options(
                &module,
                &dir,
                &C23EmitOptions {
                    proven_ops: Some(report.proven_ops.clone()),
                    ..C23EmitOptions::default()
                },
            );
            assert!(
                elided_c.contains("dk_unchecked_add_u("),
                "release ProvenOps must elide proven guarded addition to dk_unchecked_add_u"
            );
            let checked_c = emit_c23_with_options(&module, &dir, &C23EmitOptions::default());
            assert!(
                checked_c.contains("dk_add_trap_u("),
                "default C23 emit without ProvenOps must retain dk_add_trap_u"
            );

            // Medium #9 regression: source deps (`proof_merkle_root: None`) must keep `""`
            // in `.dmeta` dep links rather than copying `dmeta_sha256`, matching `proofs.rs`.
            let links = build_dmeta_dep_links(&[
                dekker_dir::manifest::DependencyProofRoot {
                    package: "dep.source".into(),
                    version: "0.1.0".into(),
                    dmeta_sha256: "a".repeat(64),
                    proof_merkle_root: None,
                    capabilities: vec![],
                },
                dekker_dir::manifest::DependencyProofRoot {
                    package: "dep.precompiled".into(),
                    version: "0.2.0".into(),
                    dmeta_sha256: "b".repeat(64),
                    proof_merkle_root: Some("c".repeat(64)),
                    capabilities: vec!["Clock".into()],
                },
            ]);
            assert_eq!(links[0].proof_merkle_root, "");
            assert_eq!(links[0].dmeta_sha256, "a".repeat(64));
            assert_eq!(links[1].proof_merkle_root, "c".repeat(64));
        }
    }
}

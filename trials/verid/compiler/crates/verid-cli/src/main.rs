//! `verid0`: Stage-0 Rust CLI for Verid (`check`, `sema`, `outline`).

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use verid_front::{collect_holes, format_holes_json, parse_module_str, Diagnostic, HoleInfo, Span};
use verid_sema::{check_module, emit_vdi_outline};

fn print_usage() {
    eprintln!(
        "Usage:\n  verid0 check <file_or_dir> [--agent-diag] [--hole-json]\n  verid0 sema <file_or_dir> [--outline] [--agent-diag]\n  verid0 outline <file_or_dir> [--agent-diag]"
    );
}

fn collect_vd_files(target: &Path) -> Result<Vec<PathBuf>, String> {
    if !target.exists() {
        return Err(format!("path does not exist: {}", target.display()));
    }
    if target.is_file() {
        return Ok(vec![target.to_path_buf()]);
    }
    let mut out = Vec::new();
    collect_vd_recursive(target, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_vd_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
        paths.push(entry.path());
    }
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_vd_recursive(&p, out)?;
        } else if p.extension().and_then(|s| s.to_str()) == Some("vd") {
            out.push(p);
        }
    }
    Ok(())
}

fn display_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn report_diag(diag: &Diagnostic, agent_diag: bool) {
    if agent_diag {
        println!("{}", diag.to_agent_jsonl());
    } else {
        eprintln!("{diag}");
    }
}

fn read_source(path: &Path, disp: &str) -> Result<String, Diagnostic> {
    fs::read_to_string(path).map_err(|e| {
        Diagnostic::new(
            "E_IO",
            Span::new(disp, 1, 1),
            format!("failed to read file: {e}"),
            "verify file path and read permissions",
        )
    })
}

fn run_check(target: &Path, agent_diag: bool, hole_json: bool) -> ExitCode {
    let files = match collect_vd_files(target) {
        Ok(f) => f,
        Err(msg) => {
            let d = Diagnostic::new(
                "E_IO",
                Span::new(display_path(target), 1, 1),
                msg,
                "pass an existing .vd file or directory",
            );
            report_diag(&d, agent_diag);
            return ExitCode::from(1);
        }
    };

    let mut had_error = false;
    let mut all_holes: Vec<HoleInfo> = Vec::new();

    for file in &files {
        let disp = display_path(file);
        let src = match read_source(file, &disp) {
            Ok(s) => s,
            Err(d) => {
                had_error = true;
                report_diag(&d, agent_diag);
                continue;
            }
        };
        let module = match parse_module_str(&src, &disp) {
            Ok(m) => m,
            Err(d) => {
                had_error = true;
                report_diag(&d, agent_diag);
                continue;
            }
        };
        let holes = collect_holes(&module);
        let hole_count = holes.len();
        all_holes.extend(holes);

        if let Err(sema_err) = check_module(&module) {
            had_error = true;
            report_diag(&sema_err.to_diagnostic(), agent_diag);
            continue;
        }

        if !agent_diag && !hole_json {
            println!(
                "CHECK OK: {} (module={}, decls={}, holes={})",
                disp,
                module.name.join("."),
                module.decls.len(),
                hole_count
            );
        }
    }

    if hole_json {
        println!("{}", format_holes_json(&all_holes));
    }

    if had_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn run_sema(target: &Path, emit_outline: bool, agent_diag: bool) -> ExitCode {
    let files = match collect_vd_files(target) {
        Ok(f) => f,
        Err(msg) => {
            let d = Diagnostic::new(
                "E_IO",
                Span::new(display_path(target), 1, 1),
                msg,
                "pass an existing .vd file or directory",
            );
            report_diag(&d, agent_diag);
            return ExitCode::from(1);
        }
    };

    let mut had_error = false;

    for file in &files {
        let disp = display_path(file);
        let src = match read_source(file, &disp) {
            Ok(s) => s,
            Err(d) => {
                had_error = true;
                report_diag(&d, agent_diag);
                continue;
            }
        };
        let module = match parse_module_str(&src, &disp) {
            Ok(m) => m,
            Err(d) => {
                had_error = true;
                report_diag(&d, agent_diag);
                continue;
            }
        };
        match check_module(&module) {
            Ok(rep) => {
                if emit_outline {
                    print!("{}", emit_vdi_outline(&module, &rep));
                } else if !agent_diag {
                    println!(
                        "SEMA OK [Freeze 0.2]: {} (module={}, fns={}, tables={}, units={})",
                        disp,
                        rep.module_name,
                        rep.functions.len(),
                        rep.tables.len(),
                        rep.units.len()
                    );
                }
            }
            Err(sema_err) => {
                had_error = true;
                report_diag(&sema_err.to_diagnostic(), agent_diag);
            }
        }
    }

    if had_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return if args.is_empty() {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        };
    }

    let cmd = args[0].as_str();
    let mut target: Option<PathBuf> = None;
    let mut agent_diag = false;
    let mut hole_json = false;
    let mut outline_flag = false;

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--agent-diag" => agent_diag = true,
            "--hole-json" => hole_json = true,
            "--outline" => outline_flag = true,
            other if other.starts_with("--") => {
                eprintln!("unknown flag: {other}");
                print_usage();
                return ExitCode::from(2);
            }
            path_str => {
                if target.is_none() {
                    target = Some(PathBuf::from(path_str));
                } else {
                    eprintln!("unexpected extra positional argument: {path_str}");
                    print_usage();
                    return ExitCode::from(2);
                }
            }
        }
    }

    let Some(target_path) = target else {
        eprintln!("missing <file_or_dir> target argument");
        print_usage();
        return ExitCode::from(2);
    };

    match cmd {
        "check" => run_check(&target_path, agent_diag, hole_json),
        "sema" => run_sema(&target_path, outline_flag, agent_diag),
        "outline" => run_sema(&target_path, true, agent_diag),
        other => {
            eprintln!("unknown subcommand: {other}");
            print_usage();
            ExitCode::from(2)
        }
    }
}

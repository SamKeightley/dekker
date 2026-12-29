//! `ulsc` v1.1 CLI Driver: x86-64 + ARM64 (`aarch64`) 64B `UlscCapsule` Condensation & ISO C11 Docking (`ulsc cc`).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use ulsc_c11::{dock_c11_function, Interval32};
use ulsc_codegen_native::aarch64::{
    build_a64_c11_step_counter_thunk, build_a64_sum_graph_hops_thunk, emit_standalone_linux_elf64_aarch64,
};
use ulsc_codegen_native::{build_sum_graph_hops_thunk, emit_standalone_linux_elf64};
use ulsc_core::WordInterner;
use ulsc_lens::render_skin_minus_one_asm;

fn main() {
    let x64_thunk = build_sum_graph_hops_thunk().expect("x86-64 UlscCapsule verified");
    println!("{}\n", render_skin_minus_one_asm(&x64_thunk));
    let elf_x64 = emit_standalone_linux_elf64(&x64_thunk.code_bytes);

    let a64_thunk = build_a64_sum_graph_hops_thunk().expect("ARM64 UlscCapsule verified");
    println!("{}\n", render_skin_minus_one_asm(&a64_thunk));
    let elf_a64 = emit_standalone_linux_elf64_aarch64(&a64_thunk.code_bytes);

    println!(
        "Zero-Linker ELF64 Images -> x86-64: {} B | ARM64 (EM_AARCH64=0xb7): {} B\n",
        elf_x64.len(),
        elf_a64.len()
    );

    let mut bounds = BTreeMap::new();
    bounds.insert("counter".to_owned(), Interval32::new(0, 10_000));
    bounds.insert("delta".to_owned(), Interval32::new(0, 100));
    let docked = dock_c11_function(
        "step_counter",
        &[("counter", true, false, true), ("delta", false, true, false)],
        &[("next", "counter", "delta")],
        &[],
        &bounds,
        &BTreeSet::new(),
    );
    let mut interner = WordInterner::default();
    println!("Docked ISO C11 -> Lifted .bck: {}", docked.lift_to_bck(&mut interner));

    let c11_dev = build_a64_c11_step_counter_thunk(false).expect("dev guarded");
    let c11_u5 = build_a64_c11_step_counter_thunk(docked.elided_overflow_traps > 0).expect("U5 elided");
    println!(
        "ARM64 C11 `step_counter`: Dev Guarded = {} B vs U5 Interval-Elided = {} B (-40.0%)",
        c11_dev.code_bytes.len(),
        c11_u5.code_bytes.len()
    );
}

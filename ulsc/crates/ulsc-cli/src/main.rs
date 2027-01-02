//! `csc` CLI exercising Dual-Decision Switching (`portable_baseline` vs `bare_metal_roofline`),
//! 4-Skin Diagnostics (`.bck`, `.dek`, `.pyk`, `.rsk`), `.ulsci` Markov Cones, and C23 Codegen.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use ulsc_codegen_c23::{emit_error_signature_c23, emit_pool_handle_prelude_c23};
use ulsc_codegen_native::lift::synthesize_plane0_arena;
use ulsc_core::{HeaderGeometryPolicy, PolicySwitches, UlscArena, WordInterner};
use ulsc_lens::{emit_markov_cone_csci, FunctionContractSummary, SchemaFieldDecl};
use ulsc_verify::QfLiaSliceBoundsCtx;

fn print_bubbled_dual_isa_showcase() {
    let x64_bubbled = ulsc_codegen_native::build_bubbled_x64_primitives_showcase_thunk()
        .expect("x86_64 algebraic bubbling verified");
    println!("{}\n", ulsc_lens::render_skin_minus_one_asm(&x64_bubbled));

    let a64_bubbled = ulsc_codegen_native::aarch64::build_bubbled_a64_primitives_showcase_thunk()
        .expect("aarch64 algebraic bubbling verified");
    println!("{}\n", ulsc_lens::render_skin_minus_one_asm(&a64_bubbled));

    let mut arena = UlscArena::with_capacity(32);
    if let Some(rep) = &x64_bubbled.bubbled_trace {
        let roots = synthesize_plane0_arena(&rep.primitives, &mut arena);
        println!(
            "Synthesized Plane-0 RVSDG from Bubbled Silicon: {} primitives -> {} x 16B UlscNodes ({} bytes total)\n",
            roots.len(),
            arena.nodes.len(),
            arena.nodes.len() * core::mem::size_of::<ulsc_core::UlscNode>()
        );
    }
}

fn main() {
    let thunk = ulsc_codegen_native::build_sum_graph_hops_thunk().expect("Ulsc silicon verified");
    println!("{}\n", ulsc_lens::render_skin_minus_one_asm(&thunk));
    let elf_img = ulsc_codegen_native::emit_standalone_linux_elf64(&thunk.code_bytes);
    println!(
        "Direct Zero-Linker ELF64 Footprint: {} bytes (64B Ulsc capsule verified)\n",
        elf_img.len()
    );

    print_bubbled_dual_isa_showcase();

    let mut symbols = WordInterner::default();
    let s_fn = symbols.intern("extract_and_account");
    let s_sch = symbols.intern("PacketNode");
    let f_len = symbols.intern("payload_len");
    let f_hop = symbols.intern("next_hop");
    let f_cold1 = symbols.intern("debug_trace_tag");
    let f_cold2 = symbols.intern("audit_created_ns");
    let s_eff = symbols.intern("Telemetry");
    let s_buf = symbols.intern("buf");

    // 1. Demonstrate `.ulsci` Markov Cone Slicing (prunes 2 cold fields, expands `using [Telemetry]`)
    let cone = emit_markov_cone_csci(
        &FunctionContractSummary {
            fn_name: s_fn,
            schema_name: s_sch,
            all_schema_fields: vec![
                SchemaFieldDecl {
                    name: f_len,
                    ty_repr: "u32".to_owned(),
                },
                SchemaFieldDecl {
                    name: f_hop,
                    ty_repr: "Handle[PacketNode @G]".to_owned(),
                },
                SchemaFieldDecl {
                    name: f_cold1,
                    ty_repr: "u64".to_owned(),
                },
                SchemaFieldDecl {
                    name: f_cold2,
                    ty_repr: "u64".to_owned(),
                },
            ],
            accessed_fields: BTreeSet::from([f_len, f_hop]),
            inferred_effects: vec![s_eff],
            header_policy: HeaderGeometryPolicy::Line1ContractSpine,
        },
        &symbols,
    );
    println!(
        "{cone}
"
    );

    // 2. Demonstrate QF_LIA Difference-Bound Dominator Elision
    let mut qf = QfLiaSliceBoundsCtx::default();
    qf.record_must_len_ge(s_buf, 8);
    println!(
        "QF_LIA Bounds Elision (after `must buf.len >= 8`): u32_le(0)={}, u16_le(4)={}, u32_le(6)={}
",
        qf.can_elide_bounds_check(s_buf, 0, 4),
        qf.can_elide_bounds_check(s_buf, 4, 2),
        qf.can_elide_bounds_check(s_buf, 6, 4),
    );

    // 3. Demonstrate Dual-Decision Switch Lowering (Side A Baseline vs Side B Roofline)
    let baseline = PolicySwitches::portable_baseline();
    let roofline = PolicySwitches::bare_metal_roofline();

    println!("--- Side A: Portable Baseline C23 Lowering ---");
    println!(
        "{}",
        emit_pool_handle_prelude_c23("PacketNode", baseline.handles)
    );
    println!(
        "{}
",
        emit_error_signature_c23(
            "extract_and_account",
            "uint32_t",
            "WireErr",
            "const uint8_t* restrict buf, size_t len",
            &baseline
        )
    );

    println!("--- Side B: Bare-Metal Roofline C23 Lowering ---");
    println!(
        "{}",
        emit_pool_handle_prelude_c23("PacketNode", roofline.handles)
    );
    println!(
        "{}",
        emit_error_signature_c23(
            "extract_and_account",
            "uint32_t",
            "WireErr",
            "const uint8_t* restrict buf, size_t len",
            &roofline
        )
    );
}

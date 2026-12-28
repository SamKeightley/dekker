---
name: unsafe-review
description: Reviews Rust unsafe and FFI for SAFETY proofs, aliasing, and Miri. Applies when adding or changing unsafe blocks. Skip crates that forbid unsafe_code.
---

# Review Rust `unsafe` and FFI

Prove every `unsafe` block before it lands. Safe wrappers stay narrow; Miri and layout asserts are the gate.

Read [references/unsafe-checklist.md](references/unsafe-checklist.md) for the full invariant list.

## Ground Rules

- **Quarantine:** `unsafe_code = "forbid"` stays on non-HAL crates. New `unsafe` lives only in designated modules.
- **`unsafe fn` means caller obligations:** A function is `unsafe` only when callers must uphold extra preconditions.
- **Miri is mandatory** on crates that contain `unsafe` or FFI.

## Steps

1. **Inventory:** List every new or changed `unsafe` block, `unsafe fn`, `unsafe impl`, FFI declaration, and raw pointer cast in the diff.
2. **Read the SAFETY proof:** Each block states the exact preconditions and why callers or surrounding code uphold them. Missing or tautological comments fail the review.
3. **Check aliasing, lifetimes, and layout:** No overlapping `&mut`, no use-after-free, no dangling FFI pointers, `repr(C)` where the ABI requires it, and `size_of`/`offset_of` asserts on shared structs.
4. **Check unwind and panic:** `unsafe` code does not rely on `Drop` across FFI, and panics cannot leak uninitialized or half-updated state.
5. **Run gates:** `cargo clippy --all-targets --all-features -- -D warnings` and `cargo +nightly miri test` on the affected crate. Report `PASS` or `BLOCKED` with the inventory and command output.

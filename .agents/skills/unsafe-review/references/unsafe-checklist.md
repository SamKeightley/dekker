# Unsafe Review Checklist

Use with `unsafe-review`.

## Quarantine and surface

- [ ] Non-HAL crates still set `unsafe_code = "forbid"` (or workspace lints inherit it).
- [ ] New `unsafe` is confined to the designated HAL/FFI/hot-path module.
- [ ] Public APIs that wrap `unsafe` are safe and document remaining caller obligations only when the function is `unsafe fn`.
- [ ] `unsafe impl Send` / `Sync` states the thread-safety invariant.

## SAFETY comments

- [ ] Every `unsafe` block has a `// SAFETY:` comment naming the preconditions.
- [ ] The comment cites why those preconditions hold at this call site.
- [ ] Comments are not restatements of the code (`// SAFETY: this is safe`).

## Aliasing, provenance, and lifetimes

- [ ] No two live `&mut` refer to overlapping memory.
- [ ] Raw pointers are not used after the owning allocation is freed or moved.
- [ ] FFI pointers remain valid for the full async or callback lifetime, not just the call.
- [ ] `NonNull`, `MaybeUninit`, and `ManuallyDrop` uses initialize before read and drop exactly once.
- [ ] Transmute and pointer casts preserve size, alignment, and validity invariants.

## ABI and layout

- [ ] Shared FFI/GPU/DMA structs use `#[repr(C)]` or the documented ABI.
- [ ] `size_of` / `align_of` / `offset_of` asserts exist for every shared layout.
- [ ] Padding and enum discriminants match the foreign declaration.

## Panic, unwind, and concurrency

- [ ] Unwind across FFI is impossible or explicitly aborted.
- [ ] A panic cannot leave a lock, buffer, or FFI handle half-updated.
- [ ] Atomics used from `unsafe` code have a documented happens-before pairing.

## Gates

- [ ] Clippy `-D warnings` is clean on the affected crate.
- [ ] `cargo +nightly miri test` is clean, or a documented Miri limitation is paired with an alternative sanitizer run.
- [ ] Tests cover the success path and at least one rejected precondition where the wrapper validates input.

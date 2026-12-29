# 14 — Second-Class `in`/`inout` Borrows, Signature Compression & Optional C-Style Read Views

← [13 — Five Frontier Research Theories](./13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md) · `Index` (`./INDEX.md`) · Next: `15 — `BCAST` 128-Bit RVSDG Research IR →` (`./15-BCAST-128BIT-RVSDG-ALGEBRA.md`)

---

## 1. Second-Class Access-Path Borrow Checking (Teaching `Freeze 0.1` Borrows Clearly)

`Freeze 0.1` already permits non-escaping shared reads alongside linear `iso` transfers and `mut` places. Naming the two call-boundary borrow conventions **`in`** and **`inout`** makes `Freeze 0.1`'s law explicit and easy to teach:

- **`in T` (Default Parameter Mode):** Non-escaping shared read of a caller's `val`, `mut`, or `iso` value.
- **`inout T` (Explicit Mutable Borrow Parameter):** Non-escaping exclusive read-write access to a caller's `mut` or `iso` binding (`call_fn(inout item)`).
- **`iso T` (Affine Ownership Transfer):** Consumes the caller's unique binding and transfers ownership across functions, typestate transitions (`acct@Settled(...)`), or concurrent `par` branches.
- **Why First-Class `'a` Lifetimes Are Unnecessary:** Because `in` and `inout` borrows **cannot be stored inside `schema`/`variant` fields or returned as standalone pointers**, a borrow can never outlive its call statement. The **Second-Class Access-Path Borrow Checker** simply verifies that all `inout` arguments at a call site have pairwise disjoint syntactic paths from every other `in` and `inout` argument (`step(inout p.pos, p.vel)` passes; `step(inout p, p.pos)` fails). Persistent cross-references and cycles use generational **`Link[T @G]`** handles instead.

---

## 2. Compressing Stacked Signatures While Keeping `.bcki` Outlines Explicit

Stacking tenant brands, dimensional units, typestates, capability lists, and conservation postconditions onto a single function header overloads human working memory ($4 \pm 1$ chunks). Four scoped shorthand laws compress human-authored `.bck` files while keeping `.bcki` outlines 100% explicit:

1. **Module Capability Ceiling (`module ... using [ClearingPort]`):** Declares the maximum authority permitted anywhere in the file on line 1. Functions inside the module infer their exact subset of that ceiling without repeating `using [...]` on every `fn` header. **Crucial Rule:** `bck outline` (`.bcki`) *always* prints the exact inferred `using [...]` clause on every function signature so external readers and agents never guess a function's authority.
2. **Linear Brand Pass-Through (`Escrow@Open -> Escrow@Settled`):** When an `iso` or `inout` input and return type share a branded schema (`Escrow[@Tenant]`), `@Tenant` unifies and carries forward implicitly—while `.bcki` outlines print `Escrow[@Tenant]@Open -> Escrow[@Tenant]@Settled` explicitly.
3. **Domain Vocabulary Aliases (`type Cents := i64[aud_cents]`):** Captures minor currency or physical units in a single short type name.
4. **Left-Edge Guard Alignment:** `must <positive_condition> else fail <Variant>` keeps normal execution aligned down column 4 of `{ ... }` blocks.

### Canonical `Freeze 0.1 / 0.2` Clean C-Brace Example (`.bck`)

```rust
@profile(systems)
module clearing.escrow exports [EscrowState, Escrow, settle] using [ClearingPort]

state EscrowState { Open | Settled }

schema Escrow[@Tenant] {
    id                 : u64
    principal, reserve : i64[aud_cents]
    updated_at         : Instant[@Tai]
    invariant principal >= 0[aud_cents] and reserve >= 0[aud_cents]
}

fn settle(acct : iso Escrow@Open, fee : i64[aud_cents]) -> iso Escrow@Settled ! ClearErr {
    must fee >= 0[aud_cents]        else fail NegativeFee
    must acct.principal >= fee      else fail InsufficientPrincipal

    let hold := ClearingPort.reserve_hold(acct.id, fee)?
    // Linear rollback research extension: `compensate ClearingPort.release_hold(hold)`
    let next := acct@Settled(@principal acct.principal - fee)
    ClearingPort.commit_journal(next)?
    return iso next
}
```

### Expanded `.bcki` Outline Emitted by `bck outline` (Inferred Authority & Brands Always Shown!)

```rust
@profile(systems)
module clearing.escrow exports [EscrowState, Escrow, settle]
state EscrowState { Open | Settled }
schema Escrow[@Tenant] { id:u64, principal:i64[aud_cents], reserve:i64[aud_cents], updated_at:Instant[@Tai] | invariant principal >= 0[aud_cents] and reserve >= 0[aud_cents] }
fn settle[@Tenant](acct : iso Escrow[@Tenant]@Open, fee : i64[aud_cents]) -> iso Escrow[@Tenant]@Settled ! ClearErr using [ClearingPort]
```

---

## 3. Role of `Flavour C` (`bck view --c-style` Pretty-Printer Only)

To avoid contradicting Binchkn's `LL(1)` ban on `<T>`, prefix types, `public`, `;`, and bare `=`, **only the Clean C-Brace `.bck` grammar above is parsed by the compiler**. A C#/C++-styled rendering (`public Escrow<@Tenant>@Settled!ClearErr settle(...)`) is reserved strictly as a future **one-way pretty-printer / documentation view (`bck view --c-style`)** over the checked AST for C++/C# audit teams.

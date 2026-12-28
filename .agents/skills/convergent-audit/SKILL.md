---
name: convergent-audit
description: Use for bounded security and fault audits with gates, reachability, and ledger sign-off. Skip for routine feature implementation.
---

# Convergent Security & Fault Audit

Deliver owner-reassuring assurance with finite coverage and hard exit criteria—never an open-ended list of speculative nitpicks.

## Ground Rules (Read First)

- **Zero-Findings Permission:** Returning `0 confirmed findings` when all checked surfaces satisfy the threat model is a **successful audit**. Never invent theoretical risks to look thorough.
- **Separate Lanes:** Run **Lane A (Security & Trust Boundaries)** and **Lane B (Reliability & Faults)** separately. Do **not** mix code style or unmeasured micro-optimizations into an assurance audit (use `performance-audit` for efficiency).
- **Respect the Ledger (With Transitive Invalidation):** Read `docs/assurance-ledger.md` first. Skip items marked `Accepted Risk` (unless their assumption changed) and unchanged `Verified` surfaces—**except** when a modified downstream helper is called by an untouched `Verified` entry point (trace reverse callers via `git diff <verified_sha>..HEAD` + dependency/call graph so compositional regressions are never missed).

## Phase 1: Deterministic Gate First

Run every deterministic analyzer available for the repo's stack (check `AGENTS.md` and any stack rule in `.agents/rules/`):
- Strict build / compiler warnings / typecheck.
- SAST & security linters (e.g., Semgrep, CodeQL, Clippy, Ruff `S`, ESLint security, `staticcheck`).
- Dependency / supply-chain & secret scans (e.g., `cargo audit`, `npm audit`, `pip-audit`, `govulncheck`, `gitleaks`).
- Dynamic/runtime proofs where applicable (tests, race detector, Miri/ASan/UBSan, property-based tests, fuzzers).

Record exact commands and pass/fail results. Explicitly list any unavailable or intentionally skipped tools (with a 1-line rationale) and classify any sandbox/OS-blocked tests separately from code regressions in `docs/assurance-ledger.md`. Fix deterministic tool failures before starting semantic review.

## Phase 2: Enumerate the Finite Attack Surface & `(Source, Sanitizer, Sink)` Graph

In `docs/assurance-ledger.md`, ensure every in-scope surface is listed (or focus on surfaces changed since the last verified commit) and explicitly distinguish **production / TCB surfaces** from **examples, demos, or showcases** so release-gate severity floors stay calibrated:
- External entry points (HTTP/RPC/IPC endpoints, CLI args, file/format parsers, webhooks).
- AuthN / AuthZ / session / token boundaries.
- Data sinks (SQL/DB queries, filesystem paths, shell/process spawns, outbound HTTP/SSRF, deserialization, HTML rendering).
- Concurrency, state machines, control loops (checking **STAMP/STPA** boundary hazards: unsafe control actions, stale/missing feedback, blast-radius bulkheads, degraded safe-mode fallback, and RPO/RTO targets), and `unsafe`/FFI blocks.
- Core domain invariants (funds, quotas, tenant isolation, cryptographic guarantees).
- **Neuro-Symbolic `(Source, Sanitizer, Sink)` Taint Mode:** Before reading files ad-hoc, deterministically enumerate repo `Sources`, `Sanitizers`/typed boundary parsers, and `Sinks` (`ripgrep`/LSP/AST rules), then trace connected `Source -> Sink` call/dataflow paths lacking a dominating `Sanitizer`.

## Phase 3: Quote-First Semantic Audit (O'Hearn Incorrectness Witness, `cs.LO`)

Audit each unverified surface against **OWASP ASVS 5.0 / CWE Top 25** (Lane A) or **panics, error paths, races, resource bounds, state invariants** (Lane B). On multi-package or large scopes (`>5` packages/crates or `>10k` LOC), partition Phase 2/3 across disjoint read-only audit subagents by subsystem/lane rather than dumping large source files into the main orchestrator context.

Model every **Candidate Finding** as an **O'Hearn Incorrectness Logic under-approximate witness** $[P]\ C\ [\text{err}: Q]$—proving existential reachability of error/exploit state $Q$ from valid entry state $P$ along concrete path $C$ (include all four fields or discard immediately):
1. **Exact Evidence:** File path, line range, and verbatim quoted code for $C$.
2. **Concrete Reachability Witness:** Explicit input and call/dataflow trace from untrusted `Source` (satisfying $P$) to fault/`Sink` ($Q$).
3. **Impact & Class:** Concrete failure mode + CWE/invariant violated.
4. **Severity:** `Blocker` (exploitable RCE/Auth bypass/data loss/crash), `High`, `Medium`, or `Low`.

## Phase 4: Symmetric Adversarial Retraction Pass (Hoare Disproof, `cs.LO`)

Before reporting any candidate to the user, run a **fresh-context retraction pass**—ideally delegating to an isolated read-only verifier subagent (so the reviewer has zero builder/auditor confirmation bias), or explicitly switching roles to act as a defense attorney trying to **disprove** every candidate finding:
- **Dual Hoare Over-Approximation ($\text{post}(\text{Entry}, \text{Valid}) \cap \text{Fault} = \emptyset$):** Retracting a candidate requires proving that the over-approximated reachable post-state from valid entry excludes the fault set—cite verbatim `file:line` evidence (upstream callers via LSP/references, middleware, dominating `Sanitizer`, type invariants, or existing tests). Never retract by assuming upstream validation exists without quoting it.
- Confirm whether the attacker model in `docs/assurance-ledger.md` actually permits the claimed input $P$.
- **Retract** any candidate where $\text{post}(\text{Entry}, \text{Valid}) \cap \text{Fault} = \emptyset$ holds or no concrete existential witness $[P]\ C\ [\text{err}: Q]$ exists.

## Phase 5: Remediate, Update Ledger & Issue Verdict

1. Fix confirmed `Blocker` / `High` findings (with user approval for Tier 3 changes), adding a **regression test, PBT invariant, or deterministic lint rule** for each fix so it can never recur.
2. Run one final **Convergence Check** over only the fix diff + deterministic gate to confirm **0 new confirmed Blocker/High/Medium findings** were introduced.
3. Update `docs/assurance-ledger.md` with verified commit SHA, newly verified surfaces, and any user-approved `Accepted Risk` entries.
4. Issue an explicit **Assurance Verdict**:
   - **`PASS — Release-Ready`**: Deterministic gate green, 100% in-scope surfaces adjudicated, 0 open Blocker/High, convergence delta = 0, residual risks signed off.
   - **`BLOCKED`**: List exact remaining confirmed Blocker/High findings or unrun deterministic gates. If heavy Tier 3 remediation follows a long baseline audit, offer a clean `.agents/handoff.md` (`session-handoff`) checkpoint before starting multi-worker fixes.

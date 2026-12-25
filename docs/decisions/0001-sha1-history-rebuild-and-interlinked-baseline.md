# 0001: Rebuild Repository on Standard Git SHA-1 and Interlinked Standards

- **Status:** Accepted
- **Date:** 2026-12-26

## Context

The initial experimental repository (`dekker-lang/dekker`, later transferred to `SamKeightley/dekker`) had accumulated several structural liabilities while still at zero external forks and zero external collaborators:

1. **Git SHA-256 incompatibility (`P0.2 / R099`):** Because GitHub locks a repository's `object_format` at creation time, the 64-character `sha256` hash format broke `actions/checkout@v4` on every GitHub Actions workflow run and caused hash-length failures in third-party Git/MCP tooling.
2. **Pre-standards commit history:** The 152-commit experimental history contained 37 AI `Co-authored-by:` trailers, three fragmented author identities, 62 stale remote branches, and churn from deleted duplicate/temporary files (`*.v0.1.*.tmp`, `compiler/compiler/`, superseded `benchmarks/ai_eval/`).
3. **Unenforced governance:** `main` lacked branch protection and had never produced a green GitHub Actions CI run due to the SHA-256 checkout blocker.

## Decision

Perform a one-time clean rebuild of `SamKeightley/dekker` before external adoption:

1. Export a full verified `git bundle` backup of all 71 refs and archive the original SHA-256 GitHub repository privately as `SamKeightley/dekker-archive-sha256` (preserving all historical PRs and issues).
2. Remove quarantined legacy artifacts (`benchmarks/ai_eval/`, local untracked `*.v0.1.*.tmp` snapshots, and nested `compiler/compiler/` junk) while preserving all verified code, tests, docs, and rationale essays.
3. Re-initialize `SamKeightley/dekker` as a public standard **Git SHA-1** repository with a clean, layered set of atomic Conventional Commits by subsystem under a single canonical human author (`Sam Keightley <288668458+SamKeightley@users.noreply.github.com>`) and zero AI attribution trailers.
4. Carry over the still-open roadmap issues (excluding the resolved `P0.2` SHA-256 issue), verify green cross-platform GitHub Actions CI, and enable `main` branch protection.

## Alternatives Considered

- **Keep existing SHA-256 repo and patch CI checkout:** Preserves original GitHub PR/issue numbers `#1`–`#142`, but leaves `P0.2 (R099)` unresolved permanently for downstream contributors, `actions/checkout`, and tools expecting 40-char SHA-1 object IDs.
- **Single-commit launch squash:** Simpler, but loses subsystem-level navigability (`poc/`, `compiler/`, `dekker1/`, `std/`, `showcase/`, `tools/`, `docs/`, `ci`) in `git log`.

## Consequences

- **Positive:** Standard Git SHA-1 compatibility across GitHub Actions, IDEs, and ecosystem tooling; green cross-platform CI on Commit #1; spotless Conventional Commit history compliant with `.agents/rules/git-workflow.md`; full historical preservation in private `SamKeightley/dekker-archive-sha256`.
- **Trade-offs / Risks:** Any local clones of the pre-rebuild SHA-256 repo must re-clone the new SHA-1 `SamKeightley/dekker` repository. Historical PR/issue numbers from the experimental phase now live in the private archive rather than the active repository.

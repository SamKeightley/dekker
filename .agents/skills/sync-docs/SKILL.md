---
name: sync-docs
description: >-
  Use this skill before opening a PR or after changing public APIs, CLI flags,
  configuration, env vars, or user-visible behavior—as well as when writing new
  guides, wikis, or READMEs—to guarantee code-to-docs parity, Diataxis clarity,
  typographic polish, publication-grade visuals/charts, and working links.
---

# Sync & Author Documentation

Keep documentation and visual diagrams strictly synchronized with live code and effortless for both humans and coding agents to scan.

## Steps

1. **Detect Public Surface Changes:**
   - Inspect `git diff --stat` and `git diff` (or the target module) for any change to public APIs/endpoints, CLI commands/flags, config schemas, `.env.example`, exported types, benchmarks, error messages, or user-visible workflows.
2. **Map Affected Docs & Diátaxis Lanes:**
   - Identify every affected doc (`README.md`, Wiki, Reference, How-To, Tutorial, `docs/architecture.md`, `AGENTS.md`).
   - Confirm each doc stays in one **Diátaxis** lane (do not inject architecture essays into Quickstarts or step-by-step commands into Explanations).
   - If a feature or flag was removed, **delete** its corresponding documentation and stale visuals rather than leaving rotting notes.
3. **Author With Typographic & Visual Craft:**
   - **Generate first:** Run existing doc generators (OpenAPI, Rustdoc, TypeDoc, CLI help generators) before editing prose by hand.
   - **Tone:** Peer-to-peer, polite, warm-neutral, active voice, present tense; zero friction words (*"simply"*, *"just"*, *"obviously"*, *"easily"*).
   - **Formatting & Scannability:** Front-load keywords on the left (F-pattern), cap paragraphs at 2–4 lines, use clean `H1 → H2 → H3` hierarchy, generous whitespace, aligned tables, and put the working command or answer first (Inverted Pyramid).
   - **Charts & Diagrams (Dual Coding + Tufte):** Add clean Mermaid diagrams or crisp, colorblind-safe vector SVGs for multi-step flows, architectures, and quantitative comparisons—with explicit units, direct labels, captions, and descriptive `alt` text (zero decorative clutter or chartjunk).
   - **Reassurance:** Include **Prerequisites**, a **Verify / Expected Output** step after every procedure, **"When NOT to Use"** boundaries where helpful, and verbatim error strings in troubleshooting tables.
4. **Verify Parity Mechanically:**
   - Run available doctests (`cargo test --doc`, `pytest --doctest-modules`, Go `Example*`, or snippet tests) and doc linters (`markdownlint`, `Vale`).
   - Confirm every relative link, image/SVG asset path, file path, CLI flag, config key, and command in modified Markdown exists and matches the codebase verbatim.
5. **Commit Alongside Code:**
   - Include doc and visual updates in the same PR (as a clean `docs:` commit or paired with the atomic feature commit) and mark **Code-to-Docs Parity** verified in the PR description.

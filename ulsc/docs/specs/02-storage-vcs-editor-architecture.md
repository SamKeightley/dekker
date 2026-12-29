# **02 \- Storage Models, VCS & Editor Architecture**

## **1\. The Core Tension: Plain-Text Ecosystem vs. Semantic Truth**

Every historical attempt at projectional or multi-syntax programming (Intentional Software, Smalltalk images, JetBrains MPS, early Unison) hit the exact same adoption wall: the global software stack assumes source code is UTF-8 lines of text. Git diffs, GitHub Pull Requests, `ripgrep`, code review UIs, CI logs, LLM context windows, and 40 years of Vim/Emacs/VS Code muscle memory rely on files sitting in folders.

Conversely, storing raw arbitrary text destroys syntax independence: if Developer A commits curly-brace C#-style code and Developer B reformats it into indentation-based Pythonic code, naive text Git sees a 100% file rewrite and triggers catastrophic merge conflicts.

Below is a first-principles engineering audit of the three candidate persistence architectures—plus a fourth Hybrid Dual-Track Architecture that captures the upside of all three.

## **2\. Candidate Architecture Analysis**

### **Model A: Canonical Text on Disk \+ Local Virtual Skinning**

In this model, one "blessed" human-readable surface syntax (for example, the canonical C#-casing / brace syntax) is always stored in the repository on disk. Developers who prefer another skin (Pythonic indentation, Rust/ML style) run a local projection layer via LSP, editor buffer hooks, or a FUSE/ProjFS virtual filesystem mount (Text\_Canonical \<-\> Core \<-\> Text\_UserSkin).

* **Git & GitHub Compatibility:** Native. Standard `git diff`, GitHub PR reviews, `rg`, and standard CI pipelines work out of the box with zero custom plugins required on remote hosts.
* **Merge Conflict Behavior:** Standard line-based text merges on the canonical syntax. No cross-skin formatting churn ever enters Git history because every save normalizes back to Canonical Text before hitting disk.
* **LSP & Editor Tooling:** Requires an editor buffer transcoding hook (e.g., VS Code `FileSystemProvider` or custom virtual document scheme, or a lightweight local workspace daemon) if editing in a non-canonical skin; zero plugin needed if editing in the canonical skin.
* **Lossless Round-Tripping Risk:** Medium-High if naive; Low if strict syntactic isomorphism is enforced. Comments, blank lines, and trailing annotations must anchor to exact Core AST node IDs so `Skin B -> Core -> Canonical Skin A -> Core -> Skin B` is mathematically idempotent (`render(parse(x)) == x`).

### **Model B: Polyglot Multi-Skin Native Files in One Workspace**

In this model, the compiler natively accepts multiple official file extensions (e.g., `.dek` for brace/C#-ergonomic skin, `.pyk` for indentation skin, `.mlk` for functional/systems skin) inside the exact same crate/package. Every file parses directly into the exact same Canonical Semantic Core IR in memory.

* **Git & GitHub Compatibility:** Native. What you write is literally on disk. Zero virtual filesystem magic.
* **Interop Cost:** True zero-cost. Unlike FFI between C++ and Python or even Kotlin/Java bytecode quirks, calling a function in `physics.dek` from `ai_director.pyk` is literally linking two identical Semantic Core nodes—full inlining, monomorphization, region escape checking, and capability verification work seamlessly across skin boundaries.
* **Team Friction:** Low for solo/modular teams (each subsystem author picks their favorite skin, or legacy C++/Python teams migrate module-by-module using familiar muscle memory); Medium when two developers with opposite syntax preferences edit the *same* file unless paired with an on-demand lens viewer.
* **Lossless Round-Tripping Risk:** Zero during normal editing (each file owns its native text), and deterministic cross-skin conversion (`core fmt --to=pyk`) is available as an explicit refactoring command.

### **Model C: Binary Content-Addressed Semantic Graph on Disk**

Inspired by Unison and BCAST: source files as text disappear from VCS. The repository stores a content-addressed DAG of binary-encoded Canonical Semantic Core nodes (indexed by BLAKE3 semantic hashes) alongside a separate Human Naming & Trivia Ledger. Editors connect to a local Projectional Daemon / virtual drive that materializes functions as text buffers on demand in whatever skin the user selects.

* **Compiler & Verification Speed:** Unmatched. Parsing vanishes from builds. Incremental compilation and SMT proof caching become O(1) hash lookups—renaming a function or switching skins does not change a single semantic BLAKE3 hash!
* **Dependency Hell Elimination:** Versioning conflicts disappear because dependencies are referenced by immutable semantic hashes rather than fragile package semver strings.
* **Git & GitHub Friction:** Severe with vanilla Git (binary blobs produce unreadable GitHub PRs without custom Git `textconv` drivers and browser extensions). However, if paired with a semantic-first VCS (such as a `.stria` hidden graph store synchronized alongside `.git`), merges happen structurally on AST subtrees rather than text lines, making formatting merge conflicts impossible.

## **3\. Comparative Trade-Off Matrix**

| Evaluation Dimension | Model A: Canonical Text \+ Virtual Skin | Model B: Multi-Skin Native Files | Model C: Binary Graph on Disk |
| :---- | :---- | :---- | :---- |
| **Zero-Setup GitHub PRs & Grep** | Excellent (native text) | Excellent (native text) | Poor without custom VCS/drivers |
| **Per-Developer Skin Freedom on Same File** | High (via editor/FS lens) | Manual / per-file choice | Native (pure projection) |
| **Immunity to Formatting Merge Conflicts** | High (canonicalized on save) | Medium (per-file formatter) | Absolute (AST-level graph merge) |
| **Incremental Build & Proof Cache Speed** | Fast (requires fast lex/parse) | Fast (requires fast lex/parse) | Instant (zero parse, BLAKE3 DAG) |
| **Implementation Complexity (Phase 1\)** | Medium (needs virtual buffer/smudge) | Low (N parsers \-\> 1 Core AST) | High (daemon \+ custom editor UX) |
| **AI Agent Direct Manipulation** | Via CLI/MCP AST bridge | Via CLI/MCP AST bridge | Native binary graph transactions |

## **4\. Recommended Synthesis: The "Dual-Track" Staged Architecture**

Rather than betting the entire project on a fragile binary-only editor lock-in on Day 1 (the trap that killed Intentional Software), the optimal engineering path combines **Model B \+ Model A \+ a hidden Semantic Cache/Sidecar (`.core/` or `.stria/`)**:

### **Phase 1: Immediate Viability — Multi-Skin Native \+ Canonical Formatter**

* Build the Canonical Semantic Core in memory first, plus a deterministic binary serialization format (`.csc` / BCAST) used for **build caches, incremental proof ledgers, package distribution, and AI MCP transactions**.
* Allow workspaces to contain native skin files (`.dek` as the flagship canonical skin, plus `.pyk` / `.rsk` lenses) that all parse into the exact same Core AST and can cross-transcode losslessly via `core lens --skin=python` or `core lens --skin=canonical`.

### **Phase 2: Zero-Friction Git Clean/Smudge \+ Virtual Editor Lens**

* Add an optional Git clean/smudge filter (or LSP Custom Document Projection): Git stores **Canonical Skin Text** in commits so GitHub PRs, `ripgrep`, and standard tools always see clean, uniform text.
* Locally, a developer sets `skin = "pythonic"` in their global user config, and either the LSP virtual view or workspace checkout lens renders every file in their preferred muscle-memory skin automatically—translating back to Canonical Text transparently on stage/save.

### **Phase 3: Semantic Graph Sidecar Integration**

* Maintain a content-addressed BLAKE3 semantic index inside a hidden repo ledger (compatible with Git / Stria). Even though text sits in the working tree for universal compatibility, semantic diffs, refactoring tools, formal proof caches, and AI agents operate directly on the content-addressed Semantic Core hashes.

## **5\. Solving the "Trivia & Diagnostic" Hard Problems**

To guarantee lossless round-tripping across skins without corrupting developer comments or producing cryptic compiler errors:

* **Anchored Trivia Nodes:** Comments, docblocks, and intentional visual grouping (blank-line paragraph breaks) are NOT discarded during lexing! They become first-class `Trivia` attachments anchored to the exact `NodeId` (Pre-Node, Inline-Node, Post-Node) in the Semantic Core.
* **Skin-Parameterized Diagnostics:** The Semantic Core emits structured diagnostic structs (`ErrorKind::RegionEscape { escaped_node: NodeId, target_region: RegionId, required_cap: Cap::Iso }`) rather than hardcoded strings. Each Skin Lens owns a tiny **Diagnostic Renderer** that formats the error and suggested code action (`fix-it`) using the exact keywords, casing, and syntax of the active skin!


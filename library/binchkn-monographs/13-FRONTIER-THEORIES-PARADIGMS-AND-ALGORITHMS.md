# 13 — Five Long-Horizon Frontier Theories, Studies & Candidate Algorithms

← [12 — 28 Blind Spots Classified by Layer](./12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md) · `Index` (`./INDEX.md`) · Next: `14 — Second-Class Borrows, Compression & Read Views →` (`./14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md`)

---

## 1. Research Framing (Strictly Decoupled from `Freeze 0.1 / 0.2` Core)

The five cross-disciplinary theories below define Binchkn's **long-horizon research agenda**. None of them are claimed as implemented today, and none of their whole-graph solvers (`GeodesicTileSynthesizer`, `CheckLyapunovFlow`, `CausalDisambiguateCEGIS`) are permitted inside the fast modular `bck check` typechecker. Each is formulated with a falsifiable experimental study to run once the sequential `Freeze 0.2` language and Stage-A C11 backend are operational:

| Research Theory | Cross-Disciplinary Bridge | Falsifiable Study Design | Candidate Tool / Pass |
| :--- | :--- | :--- | :--- |
| **1. Tri-Channel Rate-Distortion** | Shannon Rate-Distortion $\times$ Working Memory $\times$ LLM Context | Controlled trial comparing human bug-localization time and LLM first-pass compile rate across full files vs. `.bcki` contract cones. | **`MinEntropyConeSlice`** (`bck cone`, extending live `bck outline`) |
| **2. Geodesic Data-Thermodynamics** | Silicon Cache/DRAM Energy Ratios $\times$ Loop Access Graphs | Hardware RAPL energy + LLC miss regression comparing pointer AoS, manual SoA, and compiler-tiled `AoSoA`. | **`GeodesicTileSynthesizer`** (Stage-B layout pass) |
| **3. Diachronic Schema Morphisms** | Projection-Embedding Pairs $\times$ Zero-Copy Storage | Replay historical DB/wire schema migrations through a 6-combinator residual-preserving `morph` verifier vs. eager table rewrites. | **`ComposeDiachronicLens`** (`morph` + residual columns) |
| **4. Lyapunov Homeostatic Flow** | Queueing Theory (Little/Kingman) $\times$ Effect Ports | Chaos & $5\times$ burst-overload benchmark comparing unbounded/ad-hoc async queues against capacity-and-policy-checked ports. | **`CheckLyapunovFlow`** (`bck verify --flow` pass) |
| **5. Counterfactual Intent Sculpting** | Mutation Analysis $\times$ Interactive Program Synthesis | HCI + agent study comparing silent edge-case bugs in prose prompting vs. 1-bit counterfactual `fork` questions on surviving mutants. | **`CausalDisambiguateCEGIS`** (`bck cegis-fork` external tool) |

---

## 2. Distilled Algorithmic Sketches

1. **`MinEntropyConeSlice` (Extending `Freeze 0.1` `bck outline`):** Given a target symbol or `??` hole $u$, emit $u$'s signature, **full inferred `using` capabilities and `@Brand` parameters**, in-scope `require`/`must` inequalities, depth-1 `.bcki` callee/caller headers, and `pick`-pruned reachable schema fields in $O(|\mathcal{B}(u)|)$ time.
2. **`GeodesicTileSynthesizer` (Stage-B Layout Optimization):** Build a loop-weighted field co-access hypergraph over `Batch[Schema]`, partition fields into 64-byte SIMD micro-tiles (`AoSoA`), and split cold fields into separate slabs so hot loops avoid loading unused bytes.
3. **`ComposeDiachronicLens` (Residual-Safe Evolution):** Model version steps `v1 -> v2` over six combinators (`add_default`, `drop_to_residual`, `rename`, `split_conserved`, `scale_unit`, `permute`). Crucially, dropping a field moves its bytes to an opaque residual column rather than discarding data, preventing silent data loss on `v2 -> v1 -> v2` rollbacks.
4. **`CheckLyapunovFlow` (Opt-In `bck verify --flow`):** Run Tarjan's SCC over synchronous lock/channel wait edges to flag potential deadlocks, verify explicit saturation policies (`BlockBounded`, `DropOldest`, `CoDelReject`) on every queue, and verify bounded retry budgets.
5. **`CausalDisambiguateCEGIS` (Opt-In `bck cegis-fork`):** Probe synthesized candidates for a `??` hole with boundary mutants (`<` $\leftrightarrow$ `<=`, zero/fee boundaries). Whenever two distinct mutants satisfy all written `require`/`ensure`/`verify` constraints, output a concrete distinguishing witness input $x^*$ as a 1-bit developer/agent choice rather than guessing.

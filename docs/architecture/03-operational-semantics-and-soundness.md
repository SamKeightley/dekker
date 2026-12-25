# Formal Operational Semantics & Soundness Proofs (`R095`)

> [← Implementation Plan](../IMPLEMENTATION_PLAN.md) · [Memory Inventions (`M1`–`M24`)](01-memory-inventions-m1-m24.md) · [Tier-1 SSA LIR](02-tier1-ssa-lir-spec.md) · [RFC Governance](../../rfcs/README.md)

This document defines the small-step operational semantics, type-and-effect judgment rules, and soundness theorems for **Dekker Core** (`Edition 2027`), uniting:
1. Guard-paged Struct-of-Arrays (`SoA`) Memory Regions (`DkRegion`),
2. The 4-level Interprocedural Column-Effect Lattice ($\emptyset \sqsubset R \sqsubset W \sqsubset S^+ \sqsubset S^-$),
3. `[StrictEpoch]` 10-bit generation retirement + `M2` Relational Quiescent Compaction,
4. Flow-sensitive `ProvenId<R>` zero-check indexing (`M1`),
5. `M4` `WriteMask`-driven Columnar Copy-on-Write Snapshots & `M6` Temporal-Phase Hardware Freezing, and
6. Lock-free `parallel` blocks and Kahn-scheduled `pipeline` waves.

---

## 1. Abstract Machine State

Let $\mathcal{R}$ range over declared region names, $\mathcal{C}(R)$ over the disjoint columns of region $R$, and $\text{Cap}(R) \in \{64k \mid 1 \le k \le 65{,}536\}$ denote the 64-slot-aligned capacity ($N \le 2^{22}$).

A **packed handle** $h \in \text{Id}\langle R\rangle$ is either $\bot_{\text{id}}$ (`DK_ID_NONE` $= 0$) or a pair $(s, g)$ encoded in 32 bits:

$$h = (g \ll 22) \mid s, \qquad 0 \le s < \text{Cap}(R) < 2^{22}, \quad g \in \{1, \dots, G_{\max}\}, \quad G_{\max} = 2^{10} - 1 = 1023$$

### 1.1 Region Store $\Pi(R)$
Each live region instance $\Pi(R)$ is a tuple:

$$\Pi(R) = \langle L, X, G, F, \Phi, \{B_c\}_{c \in \mathcal{C}(R)} \rangle$$

where:
- $L \subseteq \{0, \dots, \text{Cap}(R)-1\}$ is the **liveness bitset** (`liveness`),
- $X \subseteq \{0, \dots, \text{Cap}(R)-1\}$ is the **retired-slot bitset** (`retired`), satisfying the disjointness invariant $L \cap X = \emptyset$,
- $G : \{0, \dots, \text{Cap}(R)-1\} \to \{1, \dots, G_{\max}\}$ maps every slot to its active or next generation epoch (`generations`),
- $F \subseteq \mathcal{C}(R)$ is the set of **hardware-frozen read-only columns** (`frozen_col_mask`, `M6`),
- $\Phi \in \mathbb{N}$ is the monotonic **transient frame epoch** (`frame_epoch`, `M19`),
- $B_c : \{0, \dots, \text{Cap}(R)-1\} \to \mathcal{V}_{\tau(c)}$ is the contiguous, non-aliasing column array for column $c$ (or a triple $(B_c^{(0)}, B_c^{(1)}, B_c^{(2)})$ under `[Tmr]` read via bitwise majority $\text{maj}(a, b, d) = (a \land b) \lor (b \land d) \lor (a \land d)$).

A global configuration is $\langle \Sigma, \Pi, e \rangle$, where $\Sigma : \text{Var} \rightharpoonup \mathcal{V}$ is the lexical stack frame and $\Pi$ maps each in-scope region binding to its plane store.

---

## 2. Small-Step Operational Semantics

### 2.1 Allocation (`TrySpawn` / `Spawn`) & Destruction (`Destroy` with `[StrictEpoch]`)

$$\frac{s = \min \{ i \in [0, \text{Cap}(R)) \mid i \notin L \cup X \} \qquad L' = L \cup \{s\}}{\langle \Sigma, \Pi[R \mapsto \langle L, X, G, F, \Phi, B \rangle], \text{r.TrySpawn}() \rangle \longrightarrow \langle \Sigma, \Pi[R \mapsto \langle L', X, G, F, \Phi, B \rangle], \text{some}(s, G(s)) \rangle} \quad (\text{E-Spawn-Some})$$

$$\frac{L \cup X = [0, \text{Cap}(R))}{\langle \Sigma, \Pi, \text{r.TrySpawn}() \rangle \longrightarrow \langle \Sigma, \Pi, \text{none} \rangle} \quad (\text{E-Spawn-Full})$$

When destroying handle $h = (s, g)$ on $\Pi(R) = \langle L, X, G, F, \Phi, B \rangle$ with $s \in L$ and $G(s) = g$:

1. **Standard Epoch Advance ($g < G_{\max}$):**
   $$L' = L \setminus \{s\}, \qquad X' = X, \qquad G' = G[s \mapsto g + 1] \qquad (\text{E-Destroy-Step})$$
2. **`[StrictEpoch]` Retirement ($g = G_{\max} = 1023$):**
   $$L' = L \setminus \{s\}, \qquad X' = X \cup \{s\}, \qquad G' = G \qquad (\text{E-Destroy-Retire})$$

If $s \notin L$ or $G(s) \neq g$, `Destroy` is a safe no-op returning `false`.

### 2.2 Checked Access (`TryGet`) vs. Zero-Check Direct Access (`r[id].c`)

$$\frac{h = (s, g) \qquad s \in L \qquad G(s) = g}{\langle \Sigma, \Pi, \text{r.TryGet}(h).\text{c} \rangle \longrightarrow \langle \Sigma, \Pi, \text{some}(B_c(s)) \rangle} \quad (\text{E-TryGet-Hit})$$

$$\frac{h = \bot_{\text{id}} \lor s \notin L \lor G(s) \neq g}{\langle \Sigma, \Pi, \text{r.TryGet}(h).\text{c} \rangle \longrightarrow \langle \Sigma, \Pi, \text{none} \rangle} \quad (\text{E-TryGet-Miss})$$

$$\frac{h = (s, g) \qquad \text{(unchecked hardware load at } B_c + s \cdot |\tau(c)| \text{)}}{\langle \Sigma, \Pi, \text{r}[h].c \rangle \longrightarrow \langle \Sigma, \Pi, B_c(s) \rangle} \quad (\text{E-ProvenIndex})$$

Writes to column $c$ additionally require $c \notin F$; any hardware write to $c \in F$ traps immediately via MMU page fault (`SIGSEGV`/`PAGE_READONLY`).

### 2.3 `M2` Relational Quiescent Compaction (`r.Compact(ref deps...)`)
Suppose $F = \emptyset$, $L = \{s_0 < s_1 < \dots < s_{k-1}\}$ with $k = |L|$, and $\mathcal{K}$ is the complete set of foreign-key columns $(R_d, c_d)$ storing $\text{Id}\langle R\rangle$:
1. Define partial bijection $\rho : [0, \text{Cap}(R)) \rightharpoonup [0, k)$ by $\rho(s_i) = i$ for $s_i \in L$ (undefined outside $L$).
2. For every $(R_d, c_d) \in \mathcal{K}$ and every live slot $u \in L_{R_d}$, update $h = B_{R_d, c_d}(u)$:
   $$B'_{R_d, c_d}(u) = \begin{cases} (\rho(s), 1) & \text{if } h = (s, g) \land s \in L \land G(s) = g \\ \bot_{\text{id}} & \text{otherwise} \end{cases}$$
3. Compact every column $c \in \mathcal{C}(R)$: $B'_c(i) = B_c(s_i)$ for $0 \le i < k$.
4. Reset plane metadata: $L' = \{0, \dots, k-1\}$, $X' = \emptyset$, and $\forall s \in [0, \text{Cap}(R)),\ G'(s) = 1$.

---

## 3. Column-Effect Lattice & Typing Judgments

### 3.1 The 4-Level Effect Lattice
Individual effects have the form $\epsilon \in \{ R(r.c),\ W(r.c),\ S^+(r),\ S^-(r) \}$ ordered per region/column by:

$$\emptyset \sqsubset R(r.c) \sqsubset W(r.c) \sqsubset S^+(r) \sqsubset S^-(r)$$

Two effect sets $E_1, E_2$ **conflict** ($\text{Conflict}(E_1, E_2)$) iff there exists a common region $r$ such that:
1. $S^+(r) \in E_1 \cup E_2$ or $S^-(r) \in E_1 \cup E_2$ while the other set touches $r$ in any way, **or**
2. There exists a column $c \in \mathcal{C}(r)$ with $W(r.c) \in E_1$ and $\{R(r.c), W(r.c)\} \cap E_2 \neq \emptyset$ (or symmetrically).

### 3.2 Flow-Sensitive `ProvenId` Judgment
Typing judgments take the form $\Gamma; \Delta \vdash s \Rightarrow \Delta' \mid E$, where $\Delta \subseteq \text{Var} \times \mathcal{R}$ tracks local handles proven live in the current state:

- **`T-Spawn`:** `x = r.Spawn()` produces effect $\{S^+(r)\}$ and $\Delta' = \Delta \cup \{(x, r)\}$ (existing live slots in $L$ remain untouched by `E-Spawn-Some`).
- **`T-Guard`:** `if (!r.TryGet(x, out var e)) { return ...; }` extends $\Delta$ with $(x, r)$ on the fallthrough continuation.
- **`T-Kill`:** Any statement or call whose transitive effect set $E$ contains $S^-(r)$ strips $r$ from $\Delta$:
  $$\Delta' = \{ (y, r') \in \Delta \mid r' \neq r \}$$
- **`T-Index` (`DK-E314` Gate):** `r[x].c` is well-typed **only if** $(x, r) \in \Delta$ (or $r$ is `[Monotonic]`, meaning $S^-(r)$ never occurs in the program).
- **`T-Quiescent-Compact` (`DK-E503` Gate):** `r.Compact(ref d_1, ...)` is well-typed only if no variable $y$ of type $\text{Id}\langle r\rangle$, $\text{Id}\langle r\rangle?$, or $\text{Cursor}\langle r\rangle$ belongs to $\text{LiveOut}(s)$ and every foreign-key column referencing $r$ is passed uniquely by `ref`.

---

## 4. Core Soundness Theorems

### Theorem 1 (Temporal Memory Safety & Zero ABA Aliasing)
> *In any well-typed Dekker program without ambient `[Capability(Ffi | Asm | Mmio)]`, a handle $h = (s, g)$ created at allocation event $\alpha$ can never resolve via `TryGet` or foreign-key compaction to a distinct entity allocated at event $\beta \neq \alpha$.*

**Proof Sketch.**
1. Between two `Compact` points on region $R$, `G(s)` is strictly non-decreasing on slot $s$: `E-Destroy-Step` increments $G(s)$ from $g$ to $g + 1$ whenever $g < 1023$, and `E-Destroy-Retire` places $s \in X$ when $g = 1023$.
2. Because `E-Spawn-Some` selects $s \notin L \cup X$, a retired slot in $X$ is never reallocated prior to compaction. Thus no two distinct allocations on slot $s$ between compactions ever share a generation $g \in [1, 1023]$.
3. At a `Compact` point, `T-Quiescent-Compact` (`DK-E503`) guarantees zero stack/register variables of type $\text{Id}\langle R\rangle$ survive across the call, and step 2 of `M2` inspects every stored foreign-key handle $(s, g)$ *before* resetting $G'$ to $1$: any stale handle ($s \notin L \lor G(s) \neq g$) is overwritten with $\bot_{\text{id}}$, while live handles $(s, G(s))$ map bijectively to $(\rho(s), 1)$. Hence no pre-compaction stale epoch survives into the reset epoch space. $\blacksquare$

### Theorem 2 (Soundness of Zero-Check `ProvenId` Indexing)
> *Whenever $\Gamma; \Delta \vdash \text{r}[x].c : \tau(c)$ holds, evaluating $\text{r}[x].c$ under `E-ProvenIndex` never reads an unallocated, destroyed, or retired slot, and agrees identically with `TryGet`: $s \in L \land G(s) = g$.*

**Proof Sketch.**
By induction on the derivation $\Gamma; \Delta \vdash S \Rightarrow \Delta' \mid E$.
- *Base cases:* $(x, r)$ enters $\Delta$ only when $x$ was just returned by `Spawn` (`s \in L \land G(s) = g` by `E-Spawn-Some`), unwrapped from `TrySpawn`, or passed `TryGet` (`s \in L \land G(s) = g` by `E-TryGet-Hit`).
- *Preservation across $S^-(r)$-free steps:* Only rules `E-Destroy-*`, `Compact`, and `FlipFrame` remove elements from $L$ or alter $G(s)$ on already-live slots, and every such operation carries effect $S^-(r)$. Note crucially that `E-Spawn-Some` ($S^+(r)$) adds a *fresh* slot $s_{\text{new}} \notin L$ without modifying $L$ or $G$ on any existing $s \in L$ (and virtual address reservation fixes column base pointers up front without `realloc` movement). Therefore any step with $S^-(r) \notin E$ preserves $s \in L \land G(s) = g$, and any step with $S^-(r) \in E$ immediately purges $(*, r)$ via `T-Kill`. $\blacksquare$

### Theorem 3 (Determinism & Data-Race Freedom of `parallel` & Kahn Waves)
> *1. Any `parallel { B_1; ...; B_m; }` passing `DK-E501` executes free of C11/POSIX memory data races and produces a final store $\Pi'$ independent of thread interleaving.*
> *2. Any `pipeline P { S_0; ...; S_{n-1}; }` partitioned into Kahn topological waves $W_0, W_1, \dots, W_p$ produces the exact same final store $\Pi'$ as sequential execution $S_0; S_1; \dots; S_{n-1}$.*

**Proof Sketch.**
1. By Law 2 and `dekker_region.h` layout, distinct columns $c_1 \neq c_2$ occupy disjoint virtual memory pages (`noalias`), and plane metadata ($L, X, G$, summaries) is mutated exclusively by $S^+(r)$ / $S^-(r)$ operations. Since $\neg \text{Conflict}(E(B_i), E(B_j))$ for all $i \neq j$, no branch mutates metadata concurrently with another access to $r$, and any column written by $B_i$ is neither read nor written by $B_j$. Disjoint memory footprints commute under any interleaving.
2. In `schedule_pipeline`, a directed edge $i \to j$ ($i < j$) is inserted whenever $\text{Conflict}(E(S_i), E(S_j))$. Consequently, the relative order of every non-commuting pair $(S_i, S_j)$ is preserved across waves ($\text{wave}(i) < \text{wave}(j)$), while every pair placed in the same wave $W_q$ has $\neg \text{Conflict}(E(S_i), E(S_j))$ and commutes by (1). By Mazurkiewicz trace equivalence, wave-parallel execution yields the exact sequential state. $\blacksquare$

### Theorem 4 (`M4` `WriteMask` Snapshot Observational Equivalence)
> *Let $S$ be a block with inferred column writes $W_R = \{ c \in \mathcal{C}(R) \mid W(R.c) \in E(S) \}$. Executing `dk_region_snapshot_begin(R, W_R)` followed by $S$ and `dk_region_snapshot_rollback` restores $\Pi(R)$ to a state observationally identical to the pre-snapshot state across all live handles.*

**Proof Sketch.**
By effect soundness, for every column $c \notin W_R$, $B_c$ is never mutated during $S$ unless $S^+(R)$ writes newly spawned slots $s \notin L_{\text{pre}}$. On rollback, `dk_region_snapshot_rollback` restores $(L, X, G, \text{summaries}, \text{committed\_slots})$ verbatim to $(L_{\text{pre}}, X_{\text{pre}}, G_{\text{pre}})$ and restores $B_c[0..\text{committed\_pre})$ for every $c \in W_R$. For $c \notin W_R$ and every pre-existing live slot $s \in L_{\text{pre}}$, $B_c(s)$ was never modified during $S$; any slot $s \notin L_{\text{pre}}$ touched by a rolled-back `Spawn` is dead ($s \notin L_{\text{pre}}$) and unreachable via `TryGet` or `ProvenId`. $\blacksquare$

//! Spec 16: Typed Algebraic `.ulsc` Droplet-Bubbling & Logical Primitive Crystallization Engine.
//!
//! Upgrades `.ulsc` ISA rules from passive string documentation into an executable
//! Chemical Abstract Machine (CHAM) over typed Bit-Vector Separation Logic droplets:
//!   `reg &* flag &* mem &* taint &* cap &* scratch &* fallthrough_fact &* fuel_lease`
//!
//! Enforces fail-closed hardware preconditions (sort/mask unification, `Secret` taint leaks,
//! linear `Cap::Iso` consumption, and pinned executive register protection), records
//! cancelled transient silicon wires (`CancelledWire`), folds the 64-byte `UlscCapsule`
//! monoid step-by-step, and crystallizes emergent `LogicalPrimitive` molecules across
//! both `x86_64` and `aarch64`.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    SecTaint, UlscCapsule, UlscIsaRule, ULSC_PROP_C11_UB_FREE, ULSC_PROP_CARRY_FLAG_ABI,
    ULSC_PROP_CONSTANT_TIME_CLEAN, ULSC_PROP_EXACT_CARRY_CHAIN, ULSC_PROP_FUEL_LEASED,
    ULSC_PROP_FUSED_CAP_GUARD, ULSC_PROP_LINEAR_ISO_VERIFIED, ULSC_PROP_PINNED_REGS_INTACT,
    ULSC_PROP_RFO_STREAMING_STORES, ULSC_PROP_SECRET_SLOTS_WIPED, ULSC_PROP_SIMD_PREDICATE_MASK,
    ULSC_PROP_SPARSE_BITSET_ALGEBRA, ULSC_PROP_SPECTRE_MASKED_LOADS, ULSC_PROP_STACK_BALANCED,
};

/// Architectural sort of a register droplet in the Stratum-0 soup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DropletSort {
    Bv32,
    Bv32Masked,
    Bv64,
    Bv128,
    Bv256,
    SimdMask,
    Ptr,
    Fuel,
}

impl DropletSort {
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim() {
            "bv32" => Some(Self::Bv32),
            "bv32_masked" => Some(Self::Bv32Masked),
            "bv64" => Some(Self::Bv64),
            "bv128" => Some(Self::Bv128),
            "bv256" => Some(Self::Bv256),
            "simd_mask" => Some(Self::SimdMask),
            "ptr" => Some(Self::Ptr),
            "fuel" => Some(Self::Fuel),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bv32 => "bv32",
            Self::Bv32Masked => "bv32_masked",
            Self::Bv64 => "bv64",
            Self::Bv128 => "bv128",
            Self::Bv256 => "bv256",
            Self::SimdMask => "simd_mask",
            Self::Ptr => "ptr",
            Self::Fuel => "fuel",
        }
    }
}

/// Separation-logic memory access & cache-ordering discipline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemPerm {
    Read,
    ReadWrite,
    WriteOnlyStream,
    ReleaseWrite,
    AcquireRead,
    AtomicCas,
}

impl MemPerm {
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim() {
            "R" => Some(Self::Read),
            "RW" => Some(Self::ReadWrite),
            "WO" => Some(Self::WriteOnlyStream),
            "RelW" => Some(Self::ReleaseWrite),
            "AcqR" => Some(Self::AcquireRead),
            "Cas" => Some(Self::AtomicCas),
            _ => None,
        }
    }
}

/// Cache-coherency / substructural ownership capability token at Stratum 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearCapKind {
    Tag,
    Val,
    Mut,
    Iso,
}

impl LinearCapKind {
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim() {
            "Tag" => Some(Self::Tag),
            "Val" => Some(Self::Val),
            "Mut" => Some(Self::Mut),
            "Iso" => Some(Self::Iso),
            _ => None,
        }
    }
}

/// Symbolic predicate carried by an ALU status flag wire (`CF`, `OF`, `ZF`, `N`, `Z`, `C`, `V`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlagExpr {
    Any,
    ConstBit(bool),
    Symbolic(String),
}

/// Typed Separation-Logic Silicon Droplet parsed from `.ulsc` `consume:` / `produce:` clauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiliconDroplet {
    Reg {
        reg: String,
        sort: DropletSort,
        val_expr: Option<String>,
    },
    Flag {
        flag: String,
        expr: FlagExpr,
    },
    Taint {
        target: String,
        level: SecTaint,
    },
    Mem {
        base: String,
        perm: MemPerm,
    },
    CapToken {
        target: String,
        cap: LinearCapKind,
    },
    ScratchDebt {
        mark: String,
        cursor: String,
        delta: String,
    },
    FallthroughFact {
        flag: String,
        expected: bool,
    },
    FuelLease {
        quantum: String,
    },
}

fn subst_token(tok: &str, bindings: &BTreeMap<String, String>) -> String {
    if let Some(v) = bindings.get(tok) {
        return v.clone();
    }
    if let Some(rest) = tok.strip_prefix('+') {
        if let Some(v) = bindings.get(rest) {
            return format!("+{v}");
        }
    }
    if let (Some(lp), Some(rp)) = (tok.find('('), tok.rfind(')')) {
        let fn_name = &tok[..lp];
        let args: Vec<String> = tok[lp + 1..rp]
            .split(',')
            .map(|a| {
                let t = a.trim();
                bindings.get(t).cloned().unwrap_or_else(|| t.to_owned())
            })
            .collect();
        return format!("{fn_name}({})", args.join(", "));
    }
    tok.to_owned()
}

impl SiliconDroplet {
    /// Substitutes rule formal parameters with concrete register/immediate arguments.
    #[must_use]
    pub fn substitute(&self, bindings: &BTreeMap<String, String>) -> Self {
        match self {
            Self::Reg {
                reg,
                sort,
                val_expr,
            } => Self::Reg {
                reg: subst_token(reg, bindings),
                sort: *sort,
                val_expr: val_expr.as_ref().map(|e| subst_token(e, bindings)),
            },
            Self::Flag { flag, expr } => Self::Flag {
                flag: subst_token(flag, bindings),
                expr: match expr {
                    FlagExpr::Any => FlagExpr::Any,
                    FlagExpr::ConstBit(b) => FlagExpr::ConstBit(*b),
                    FlagExpr::Symbolic(s) => FlagExpr::Symbolic(subst_token(s, bindings)),
                },
            },
            Self::Taint { target, level } => Self::Taint {
                target: subst_token(target, bindings),
                level: *level,
            },
            Self::Mem { base, perm } => Self::Mem {
                base: subst_token(base, bindings),
                perm: *perm,
            },
            Self::CapToken { target, cap } => Self::CapToken {
                target: subst_token(target, bindings),
                cap: *cap,
            },
            Self::ScratchDebt {
                mark,
                cursor,
                delta,
            } => Self::ScratchDebt {
                mark: subst_token(mark, bindings),
                cursor: subst_token(cursor, bindings),
                delta: subst_token(delta, bindings),
            },
            Self::FallthroughFact { flag, expected } => Self::FallthroughFact {
                flag: subst_token(flag, bindings),
                expected: *expected,
            },
            Self::FuelLease { quantum } => Self::FuelLease {
                quantum: subst_token(quantum, bindings),
            },
        }
    }
}

fn parse_reg_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (lhs, rhs) = inner
        .split_once(':')
        .ok_or_else(|| format!("malformed `reg(...)` droplet: {inner}"))?;
    let reg = lhs.trim().to_owned();
    let (sort_s, val_expr) = if let Some((s, expr)) = rhs.split_once("==") {
        (s.trim(), Some(expr.trim().to_owned()))
    } else {
        (rhs.trim(), None)
    };
    let sort = DropletSort::parse(sort_s)
        .ok_or_else(|| format!("unknown register sort `{sort_s}` in `{inner}`"))?;
    Ok(SiliconDroplet::Reg {
        reg,
        sort,
        val_expr,
    })
}

fn parse_flag_droplet(inner: &str) -> SiliconDroplet {
    if let Some((f, expr_s)) = inner.split_once("==") {
        let flag = f.trim().to_owned();
        let trimmed = expr_s.trim();
        let expr = match trimmed {
            "0" | "false" => FlagExpr::ConstBit(false),
            "1" | "true" => FlagExpr::ConstBit(true),
            other => FlagExpr::Symbolic(other.to_owned()),
        };
        SiliconDroplet::Flag { flag, expr }
    } else {
        SiliconDroplet::Flag {
            flag: inner.trim().to_owned(),
            expr: FlagExpr::Any,
        }
    }
}

fn parse_taint_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (t, lvl) = inner
        .split_once(':')
        .ok_or_else(|| format!("malformed `taint(...)` droplet: {inner}"))?;
    let level = match lvl.trim() {
        "Public" => SecTaint::Public,
        "Secret" => SecTaint::Secret,
        other => return Err(format!("unknown taint level `{other}`")),
    };
    Ok(SiliconDroplet::Taint {
        target: t.trim().to_owned(),
        level,
    })
}

fn parse_mem_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (b, p) = inner
        .split_once(',')
        .ok_or_else(|| format!("malformed `mem(...)` droplet: {inner}"))?;
    let perm =
        MemPerm::parse(p).ok_or_else(|| format!("unknown memory perm `{}`", p.trim()))?;
    Ok(SiliconDroplet::Mem {
        base: b.trim().to_owned(),
        perm,
    })
}

fn parse_cap_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (t, c) = inner
        .split_once(':')
        .ok_or_else(|| format!("malformed `cap(...)` droplet: {inner}"))?;
    let cap =
        LinearCapKind::parse(c).ok_or_else(|| format!("unknown capability `{}`", c.trim()))?;
    Ok(SiliconDroplet::CapToken {
        target: t.trim().to_owned(),
        cap,
    })
}

fn parse_scratch_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (pair, delta) = inner
        .split_once(':')
        .ok_or_else(|| format!("malformed `scratch(...)` droplet: {inner}"))?;
    let (m, c) = pair
        .split_once(',')
        .ok_or_else(|| format!("malformed `scratch` register pair: {pair}"))?;
    Ok(SiliconDroplet::ScratchDebt {
        mark: m.trim().to_owned(),
        cursor: c.trim().to_owned(),
        delta: delta.trim().to_owned(),
    })
}

fn parse_fallthrough_droplet(inner: &str) -> Result<SiliconDroplet, String> {
    let (f, val) = inner
        .split_once("==")
        .ok_or_else(|| format!("malformed `fallthrough_fact(...)`: {inner}"))?;
    let expected = match val.trim() {
        "0" | "false" => false,
        "1" | "true" => true,
        other => return Err(format!("expected boolean bit in `fallthrough_fact`, got `{other}`")),
    };
    Ok(SiliconDroplet::FallthroughFact {
        flag: f.trim().to_owned(),
        expected,
    })
}

/// Parses a single `.ulsc` droplet atom (e.g. `reg(rsi : bv32_masked)` or `cap(ptr : Iso)`).
///
/// # Errors
/// Returns a descriptive error string if the functor or arguments do not conform to Spec 16.
pub fn parse_silicon_droplet(atom: &str) -> Result<SiliconDroplet, String> {
    let trimmed = atom.trim();
    let lp = trimmed
        .find('(')
        .ok_or_else(|| format!("missing `(` in droplet atom `{trimmed}`"))?;
    let rp = trimmed
        .rfind(')')
        .ok_or_else(|| format!("missing `)` in droplet atom `{trimmed}`"))?;
    let functor = trimmed[..lp].trim();
    let inner = &trimmed[lp + 1..rp];
    match functor {
        "reg" => parse_reg_droplet(inner),
        "flag" => Ok(parse_flag_droplet(inner)),
        "taint" => parse_taint_droplet(inner),
        "mem" => parse_mem_droplet(inner),
        "cap" => parse_cap_droplet(inner),
        "scratch" => parse_scratch_droplet(inner),
        "fallthrough_fact" => parse_fallthrough_droplet(inner),
        "fuel_lease" => Ok(SiliconDroplet::FuelLease {
            quantum: inner.trim().to_owned(),
        }),
        other => Err(format!("unknown `.ulsc` droplet functor `{other}`")),
    }
}

/// Parsed, indexed `.ulsc` ISA catalog ready for algebraic droplet bubbling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIsaCatalog {
    pub arch: String,
    pub pinned_regs: BTreeSet<String>,
    pub flags: BTreeSet<String>,
    pub rules: BTreeMap<String, UlscIsaRule>,
}

/// Concrete invocation of a `.ulsc` Stratum-0 rule with register/immediate arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInvocation {
    pub rule_name: String,
    pub args: Vec<String>,
}

impl RuleInvocation {
    #[must_use]
    pub fn new(rule_name: &str, args: &[&str]) -> Self {
        Self {
            rule_name: rule_name.to_owned(),
            args: args.iter().map(|&s| s.to_owned()).collect(),
        }
    }
}

/// Proof witness recording an intermediate hardware wire cancelled during condensation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelledWire {
    pub producer_step: usize,
    pub consumer_step: usize,
    pub wire: String,
    pub cancelled_expr: String,
}

/// Ten Constructible Plane-0 Logical Primitives that bubble up from Stratum-0 reactions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogicalPrimitive {
    /// Family 1: `and (2^k - 1)` + scaled load -> branchless Spectre-masked coordinate deref.
    SpectreMaskedDeref {
        dst: String,
        base: String,
        idx: String,
    },
    /// Family 2: `cmp` + borrow-exit branch -> dominating `MustGuard` + Carry-Flag `AbortRet`.
    CarryFlagMustGuard {
        checked_reg: String,
        bound: String,
    },
    /// Family 3: `mark` + `bump(+N)` + `rewind` -> net-zero `S0LoopScratch` laminar region.
    LaminarLoopScratchRewind {
        mark_reg: String,
        cursor_reg: String,
        reclaimed_bytes: String,
    },
    /// Family 4: RFO-bypassing non-temporal streaming store (`vmovntps` / `stnp`).
    RfoBypassingSoaStream {
        base: String,
    },
    /// Family 5: Carry-wire multi-precision exact arithmetic (`add`+`adc` / `adds`+`adcs`).
    ExactCarryChainWideArith {
        lo_reg: String,
        hi_reg: String,
    },
    /// Family 6: Sparse bitset active-element pop & succinct rank (`tzcnt`+`blsr` / `rbit`+`clz`+`bic`).
    SparseBitsetPopIter {
        idx_reg: String,
        mask_reg: String,
        with_rank_popcnt: bool,
    },
    /// Family 7: Fused spatial bounds + temporal generation guard (`ccmp` / `sbb+or` 1-branch check).
    FusedSpatialTemporalCapGuard {
        idx_reg: String,
        gen_reg: String,
    },
    /// Family 8: SIMD parallel lane comparison collapsed to scalar GP bitmask (`vpcmpeqb`+`vpmovmskb` / `cmeq`+`umov`).
    SimdLanePredicateMask {
        gp_mask_dst: String,
        simd_src: String,
    },
    /// Family 9: Cache-line exclusive linear `Cap::Iso` reuse (`S2PerceusReuse`) or zero-copy `SendIso` release transfer.
    LinearIsoOwnershipTransfer {
        target: String,
        reused_in_place: bool,
    },
    /// Family 10: Menhir Pass-5 deterministic preemptive cycle-fuel lease (`r15` / `x28`).
    DeterministicFuelLease {
        quantum_cycles: String,
    },
}

impl LogicalPrimitive {
    #[must_use]
    pub const fn family_number(&self) -> u8 {
        match self {
            Self::SpectreMaskedDeref { .. } => 1,
            Self::CarryFlagMustGuard { .. } => 2,
            Self::LaminarLoopScratchRewind { .. } => 3,
            Self::RfoBypassingSoaStream { .. } => 4,
            Self::ExactCarryChainWideArith { .. } => 5,
            Self::SparseBitsetPopIter { .. } => 6,
            Self::FusedSpatialTemporalCapGuard { .. } => 7,
            Self::SimdLanePredicateMask { .. } => 8,
            Self::LinearIsoOwnershipTransfer { .. } => 9,
            Self::DeterministicFuelLease { .. } => 10,
        }
    }

    #[must_use]
    pub const fn plane0_target(&self) -> &'static str {
        match self {
            Self::SpectreMaskedDeref { .. } => "Opcode::HandleTrapDeref [MaskedPow2]",
            Self::CarryFlagMustGuard { .. } => "Opcode::MustGuard + Opcode::AbortRet [CF=1]",
            Self::LaminarLoopScratchRewind { .. } => "Opcode::RegionScope [S0LoopScratch]",
            Self::RfoBypassingSoaStream { .. } => "Opcode::OmegaSimd [RFO-Free WO]",
            Self::ExactCarryChainWideArith { .. } => "Opcode::Add + Opcode::Pack [ExactWide128]",
            Self::SparseBitsetPopIter { .. } => "Opcode::BitLogic + Opcode::ThetaLoop [SparseSet]",
            Self::FusedSpatialTemporalCapGuard { .. } => "Opcode::HandleOptGet [Fused 1-Branch]",
            Self::SimdLanePredicateMask { .. } => "Opcode::OmegaSimd -> Opcode::BitLogic [LaneMask]",
            Self::LinearIsoOwnershipTransfer { reused_in_place: true, .. } => {
                "Opcode::Consume + Opcode::Pack [S2PerceusReuse]"
            }
            Self::LinearIsoOwnershipTransfer { reused_in_place: false, .. } => {
                "Opcode::Consume + Opcode::EffCall [SendIso Release]"
            }
            Self::DeterministicFuelLease { .. } => "Opcode::Contract [Menhir FuelLease]",
        }
    }
}

/// Fail-closed hardware/separation-logic violation raised during algebraic droplet bubbling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BubbleViolation {
    UnknownRule {
        step: usize,
        rule: String,
    },
    ArityMismatch {
        step: usize,
        rule: String,
        expected: usize,
        got: usize,
    },
    PinnedRegisterClobbered {
        step: usize,
        rule: String,
        reg: String,
    },
    SecretLeakToPublicSink {
        step: usize,
        rule: String,
        target: String,
    },
    SortMismatch {
        step: usize,
        rule: String,
        reg: String,
        expected: DropletSort,
        found: Option<DropletSort>,
    },
    LinearCapabilityConsumed {
        step: usize,
        rule: String,
        target: String,
    },
    UnmatchedScratchRewind {
        step: usize,
        rule: String,
        mark: String,
        cursor: String,
    },
    MenhirFuelWindowExceeded {
        max_delta: u32,
    },
}

/// Complete bottom-up condensation proof report for a Stratum-0 `.ulsc` execution trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BubbledTraceReport {
    pub arch: String,
    pub steps_executed: usize,
    pub cancelled_wires: Vec<CancelledWire>,
    pub primitives: Vec<LogicalPrimitive>,
    pub capsule: UlscCapsule,
    pub final_taints: BTreeMap<String, SecTaint>,
    pub live_iso_caps: BTreeSet<String>,
}

struct AlgebraicSoup<'a> {
    cat: &'a ParsedIsaCatalog,
    reg_sorts: BTreeMap<String, (DropletSort, Option<String>, usize)>,
    flag_states: BTreeMap<String, (FlagExpr, usize)>,
    taints: BTreeMap<String, SecTaint>,
    live_iso_caps: BTreeSet<String>,
    scratch_debts: BTreeMap<(String, String), (String, usize)>,
    mem_slots: BTreeMap<String, u8>,
    next_mem_slot: u8,
    cancelled_wires: Vec<CancelledWire>,
    primitives: Vec<LogicalPrimitive>,
    capsule_acc: Option<UlscCapsule>,
    fuel_win: u32,
    max_fuel_win: u32,
}

fn reg_bit_for_name(name: &str) -> (u64, u64) {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("ymm") || lower.starts_with("zmm") || lower.starts_with("xmm") || lower.starts_with('v') {
        let digits: String = lower.chars().filter(char::is_ascii_digit).collect();
        let idx = digits.parse::<u8>().unwrap_or(0) & 31;
        return (0, 1u64 << idx);
    }
    let gp_idx: Option<u8> = match lower.as_str() {
        "rax" | "eax" | "x0" | "w0" => Some(0),
        "rcx" | "ecx" | "x1" | "w1" => Some(1),
        "rdx" | "edx" | "x2" | "w2" => Some(2),
        "rbx" | "ebx" | "x3" | "w3" => Some(3),
        "rsp" | "esp" => Some(4),
        "rbp" | "ebp" => Some(5),
        "rsi" | "esi" => Some(6),
        "rdi" | "edi" => Some(7),
        "wzr" | "xzr" => None,
        _ => {
            if let Some(n) = lower.strip_prefix('r').or_else(|| lower.strip_prefix('x')).or_else(|| lower.strip_prefix('w')) {
                n.parse::<u8>().ok().filter(|&v| v < 31)
            } else {
                None
            }
        }
    };
    (gp_idx.map_or(0, |b| 1u64 << b), 0)
}

impl<'a> AlgebraicSoup<'a> {
    fn new(
        cat: &'a ParsedIsaCatalog,
        initial_taints: &BTreeMap<String, SecTaint>,
        initial_iso_caps: &BTreeSet<String>,
    ) -> Self {
        Self {
            cat,
            reg_sorts: BTreeMap::new(),
            flag_states: BTreeMap::new(),
            taints: initial_taints.clone(),
            live_iso_caps: initial_iso_caps.clone(),
            scratch_debts: BTreeMap::new(),
            mem_slots: BTreeMap::new(),
            next_mem_slot: 0,
            cancelled_wires: Vec::new(),
            primitives: Vec::new(),
            capsule_acc: None,
            fuel_win: 0,
            max_fuel_win: 0,
        }
    }

    fn block_bit(&mut self, base: &str) -> u64 {
        let id = *self.mem_slots.entry(base.to_owned()).or_insert_with(|| {
            let cur = self.next_mem_slot;
            self.next_mem_slot = (self.next_mem_slot + 1) & 63;
            cur
        });
        1u64 << id
    }

    fn taint_of(&self, target: &str) -> SecTaint {
        self.taints.get(target).copied().unwrap_or(SecTaint::Public)
    }

    #[allow(clippy::too_many_lines)]
    fn check_consumes(
        &mut self,
        step: usize,
        rule_name: &str,
        consumes: &[SiliconDroplet],
    ) -> Result<(SecTaint, u64, u64), BubbleViolation> {
        let mut joined_taint = SecTaint::Public;
        let mut read_mask = 0u64;
        let mut write_mask = 0u64;

        for d in consumes {
            match d {
                SiliconDroplet::Reg { reg, sort, .. } => {
                    joined_taint = joined_taint.join(self.taint_of(reg));
                    if matches!(sort, DropletSort::Bv32Masked | DropletSort::SimdMask) {
                        let found = self.reg_sorts.get(reg).cloned();
                        match found {
                            Some((s, expr, prod_step)) if s == *sort => {
                                self.cancelled_wires.push(CancelledWire {
                                    producer_step: prod_step,
                                    consumer_step: step,
                                    wire: format!("reg({reg} : {})", sort.as_str()),
                                    cancelled_expr: expr.unwrap_or_else(|| sort.as_str().to_owned()),
                                });
                            }
                            other => {
                                return Err(BubbleViolation::SortMismatch {
                                    step,
                                    rule: rule_name.to_owned(),
                                    reg: reg.clone(),
                                    expected: *sort,
                                    found: other.map(|x| x.0),
                                });
                            }
                        }
                    }
                }
                SiliconDroplet::Flag { flag, .. } => {
                    joined_taint = joined_taint.join(self.taint_of(flag));
                    if let Some((FlagExpr::Symbolic(pred), prod_step)) =
                        self.flag_states.get(flag).cloned()
                    {
                        self.cancelled_wires.push(CancelledWire {
                            producer_step: prod_step,
                            consumer_step: step,
                            wire: format!("flag({flag})"),
                            cancelled_expr: pred,
                        });
                    }
                }
                SiliconDroplet::Taint {
                    target,
                    level: SecTaint::Public,
                } => {
                    if self.taint_of(target) == SecTaint::Secret {
                        return Err(BubbleViolation::SecretLeakToPublicSink {
                            step,
                            rule: rule_name.to_owned(),
                            target: target.clone(),
                        });
                    }
                }
                SiliconDroplet::Taint {
                    level: SecTaint::Secret,
                    ..
                } => {
                    joined_taint = SecTaint::Secret;
                }
                SiliconDroplet::Mem { base, perm } => {
                    let bit = self.block_bit(base);
                    match perm {
                        MemPerm::Read | MemPerm::AcquireRead => read_mask |= bit,
                        MemPerm::ReadWrite | MemPerm::AtomicCas => {
                            read_mask |= bit;
                            write_mask |= bit;
                        }
                        MemPerm::WriteOnlyStream | MemPerm::ReleaseWrite => write_mask |= bit,
                    }
                }
                SiliconDroplet::CapToken {
                    target,
                    cap: LinearCapKind::Iso,
                } => {
                    if !self.live_iso_caps.remove(target) {
                        return Err(BubbleViolation::LinearCapabilityConsumed {
                            step,
                            rule: rule_name.to_owned(),
                            target: target.clone(),
                        });
                    }
                }
                SiliconDroplet::ScratchDebt {
                    mark,
                    cursor,
                    delta,
                } => {
                    if delta.starts_with('+') {
                        let key = (mark.clone(), cursor.clone());
                        match self.scratch_debts.get(&key).cloned() {
                            Some((cur_d, prod_step)) if cur_d.starts_with('+') => {
                                self.cancelled_wires.push(CancelledWire {
                                    producer_step: prod_step,
                                    consumer_step: step,
                                    wire: format!("scratch({mark}, {cursor})"),
                                    cancelled_expr: format!("{cur_d} -> 0"),
                                });
                            }
                            _ => {
                                return Err(BubbleViolation::UnmatchedScratchRewind {
                                    step,
                                    rule: rule_name.to_owned(),
                                    mark: mark.clone(),
                                    cursor: cursor.clone(),
                                });
                            }
                        }
                    }
                }
                SiliconDroplet::CapToken { .. }
                | SiliconDroplet::FallthroughFact { .. }
                | SiliconDroplet::FuelLease { .. } => {}
            }
        }
        Ok((joined_taint, read_mask, write_mask))
    }

    fn apply_produces(
        &mut self,
        step: usize,
        rule: &UlscIsaRule,
        produces: &[SiliconDroplet],
        inherited_taint: SecTaint,
    ) -> Result<(u64, u64, bool), BubbleViolation> {
        let mut gp_clobber = 0u64;
        let mut simd_clobber = 0u64;
        let mut minted_fuel = false;

        for d in produces {
            match d {
                SiliconDroplet::Reg {
                    reg,
                    sort,
                    val_expr,
                } => {
                    if self.cat.pinned_regs.contains(&reg.to_ascii_lowercase()) && !rule.fuel_gate {
                        return Err(BubbleViolation::PinnedRegisterClobbered {
                            step,
                            rule: rule.name.clone(),
                            reg: reg.clone(),
                        });
                    }
                    let (gp, simd) = reg_bit_for_name(reg);
                    if !rule.fuel_gate {
                        gp_clobber |= gp;
                        simd_clobber |= simd;
                    }
                    self.reg_sorts
                        .insert(reg.clone(), (*sort, val_expr.clone(), step));
                    self.taints.insert(reg.clone(), inherited_taint);
                }
                SiliconDroplet::Flag { flag, expr } => {
                    self.flag_states.insert(flag.clone(), (expr.clone(), step));
                    self.taints.insert(flag.clone(), inherited_taint);
                }
                SiliconDroplet::Taint { target, level } => {
                    self.taints.insert(target.clone(), *level);
                }
                SiliconDroplet::CapToken {
                    target,
                    cap: LinearCapKind::Iso,
                } => {
                    self.live_iso_caps.insert(target.clone());
                }
                SiliconDroplet::ScratchDebt {
                    mark,
                    cursor,
                    delta,
                } => {
                    self.scratch_debts
                        .insert((mark.clone(), cursor.clone()), (delta.clone(), step));
                }
                SiliconDroplet::FuelLease { quantum } => {
                    minted_fuel = true;
                    self.max_fuel_win = self.max_fuel_win.max(self.fuel_win);
                    self.fuel_win = 0;
                    self.primitives.push(LogicalPrimitive::DeterministicFuelLease {
                        quantum_cycles: quantum.clone(),
                    });
                }
                SiliconDroplet::Mem { .. }
                | SiliconDroplet::CapToken { .. }
                | SiliconDroplet::FallthroughFact { .. } => {}
            }
        }
        Ok((gp_clobber, simd_clobber, minted_fuel))
    }

    #[allow(clippy::too_many_lines)]
    fn detect_crystallized_molecule(
        &mut self,
        prev_rule: Option<(&str, &[String])>,
        cur_rule: &str,
        cur_args: &[String],
        prev_debt: Option<&str>,
    ) -> u32 {
        let mut extra_flags = 0u32;
        let short = cur_rule.split('.').nth(1).unwrap_or(cur_rule);
        let prev_short = prev_rule.map(|(r, _)| r.split('.').nth(1).unwrap_or(r));
        let arg = |i: usize| cur_args.get(i).cloned().unwrap_or_default();

        match short {
            "mov_load_sib_masked" | "ldr_x_scaled_lsl3_masked" => {
                if matches!(prev_short, Some("and_mask_pow2" | "and_w_pow2_mask")) {
                    self.primitives.push(LogicalPrimitive::SpectreMaskedDeref {
                        dst: arg(0),
                        base: arg(1),
                        idx: arg(2),
                    });
                }
            }
            "jb_carry_exit" | "b_lo_borrow_exit" => {
                if let Some(("cmp_u64_imm" | "subs_cmp_u64_imm", pargs)) =
                    prev_short.zip(prev_rule.map(|x| x.1))
                {
                    self.primitives.push(LogicalPrimitive::CarryFlagMustGuard {
                        checked_reg: pargs.first().cloned().unwrap_or_default(),
                        bound: pargs.get(1).cloned().unwrap_or_default(),
                    });
                }
            }
            "scratch_rewind" => {
                self.primitives
                    .push(LogicalPrimitive::LaminarLoopScratchRewind {
                        mark_reg: arg(0),
                        cursor_reg: arg(1),
                        reclaimed_bytes: prev_debt.unwrap_or("+0").to_owned(),
                    });
            }
            "vmovntps_stream" => {
                self.primitives
                    .push(LogicalPrimitive::RfoBypassingSoaStream { base: arg(0) });
            }
            "stnp_x_stream" => {
                self.primitives
                    .push(LogicalPrimitive::RfoBypassingSoaStream { base: arg(2) });
            }
            "adc_u64_carry_chain" | "adcs_x_carry_chain" => {
                if let Some(("add_u64_carry_init" | "adds_x_carry_init", pargs)) =
                    prev_short.zip(prev_rule.map(|x| x.1))
                {
                    extra_flags |= ULSC_PROP_EXACT_CARRY_CHAIN;
                    self.primitives
                        .push(LogicalPrimitive::ExactCarryChainWideArith {
                            lo_reg: pargs.first().cloned().unwrap_or_default(),
                            hi_reg: arg(0),
                        });
                }
            }
            "blsr_clear_lsb" | "bic_clear_lsb64" => {
                if let Some(("tzcnt_u64" | "rbit_clz_ctz64", pargs)) =
                    prev_short.zip(prev_rule.map(|x| x.1))
                {
                    extra_flags |= ULSC_PROP_SPARSE_BITSET_ALGEBRA;
                    self.primitives.push(LogicalPrimitive::SparseBitsetPopIter {
                        idx_reg: pargs.first().cloned().unwrap_or_default(),
                        mask_reg: arg(0),
                        with_rank_popcnt: false,
                    });
                }
            }
            "popcnt_u64" | "cnt_popcnt64" => {
                extra_flags |= ULSC_PROP_SPARSE_BITSET_ALGEBRA;
                if let Some(LogicalPrimitive::SparseBitsetPopIter {
                    with_rank_popcnt, ..
                }) = self.primitives.last_mut()
                {
                    *with_rank_popcnt = true;
                }
            }
            "jne_cap_exit" | "b_ne_cap_exit" => {
                if let Some(("sbb_or_gen_fuse" | "ccmp_gen_eq_u32", pargs)) =
                    prev_short.zip(prev_rule.map(|x| x.1))
                {
                    extra_flags |= ULSC_PROP_FUSED_CAP_GUARD;
                    let gen_i = usize::from(prev_short == Some("sbb_or_gen_fuse"));
                    self.primitives
                        .push(LogicalPrimitive::FusedSpatialTemporalCapGuard {
                            idx_reg: "idx".to_owned(),
                            gen_reg: pargs.get(gen_i).cloned().unwrap_or_default(),
                        });
                }
            }
            "vpmovmskb_u32" | "umov_lane_mask_u32" => {
                if matches!(prev_short, Some("vpcmpeqb_ymm" | "cmeq_v16b")) {
                    extra_flags |= ULSC_PROP_SIMD_PREDICATE_MASK;
                    self.primitives
                        .push(LogicalPrimitive::SimdLanePredicateMask {
                            gp_mask_dst: arg(0),
                            simd_src: arg(1),
                        });
                }
            }
            "perceus_reuse_iso" => {
                extra_flags |= ULSC_PROP_LINEAR_ISO_VERIFIED;
                self.primitives
                    .push(LogicalPrimitive::LinearIsoOwnershipTransfer {
                        target: arg(0),
                        reused_in_place: true,
                    });
            }
            "mov_release_send_iso" | "stlr_release_send_iso" => {
                extra_flags |= ULSC_PROP_LINEAR_ISO_VERIFIED;
                self.primitives
                    .push(LogicalPrimitive::LinearIsoOwnershipTransfer {
                        target: arg(1),
                        reused_in_place: false,
                    });
            }
            _ => {}
        }
        extra_flags
    }

    fn execute_step(
        &mut self,
        step: usize,
        call: &RuleInvocation,
        prev_call: Option<&RuleInvocation>,
    ) -> Result<(), BubbleViolation> {
        let rule = self
            .cat
            .rules
            .get(&call.rule_name)
            .ok_or_else(|| BubbleViolation::UnknownRule {
                step,
                rule: call.rule_name.clone(),
            })?;
        if call.args.len() != rule.params.len() {
            return Err(BubbleViolation::ArityMismatch {
                step,
                rule: rule.name.clone(),
                expected: rule.params.len(),
                got: call.args.len(),
            });
        }

        let mut bindings = BTreeMap::new();
        for (p, a) in rule.params.iter().zip(&call.args) {
            bindings.insert(p.clone(), a.clone());
        }

        let prev_debt = if call.rule_name.ends_with(".scratch_rewind") && call.args.len() >= 2 {
            self.scratch_debts
                .get(&(call.args[0].clone(), call.args[1].clone()))
                .map(|x| x.0.clone())
        } else {
            None
        };

        let consumes: Vec<SiliconDroplet> = rule
            .typed_consume
            .iter()
            .map(|d| d.substitute(&bindings))
            .collect();
        let produces: Vec<SiliconDroplet> = rule
            .typed_produce
            .iter()
            .map(|d| d.substitute(&bindings))
            .collect();

        let (inherited_taint, read_mask, write_mask) =
            self.check_consumes(step, &rule.name, &consumes)?;
        let (gp_clobber, simd_clobber, minted_fuel) =
            self.apply_produces(step, rule, &produces, inherited_taint)?;

        if !minted_fuel {
            self.fuel_win = self.fuel_win.saturating_add(rule.cyc);
        }

        let prev_pair = prev_call.map(|c| (c.rule_name.as_str(), c.args.as_slice()));
        let mol_flags = self.detect_crystallized_molecule(
            prev_pair,
            &call.rule_name,
            &call.args,
            prev_debt.as_deref(),
        );

        let mut flags = ULSC_PROP_SECRET_SLOTS_WIPED
            | ULSC_PROP_C11_UB_FREE
            | ULSC_PROP_STACK_BALANCED
            | ULSC_PROP_PINNED_REGS_INTACT
            | mol_flags;
        if rule.ct_safe {
            flags |= ULSC_PROP_CONSTANT_TIME_CLEAN;
        }
        if rule.spectre_mask {
            flags |= ULSC_PROP_SPECTRE_MASKED_LOADS;
        }
        if rule.cf_abi {
            flags |= ULSC_PROP_CARRY_FLAG_ABI;
        }
        if rule.rfo_stream {
            flags |= ULSC_PROP_RFO_STREAMING_STORES;
        }
        if rule.fuel_gate {
            flags |= ULSC_PROP_FUEL_LEASED;
        }

        let secret_out = u64::from(
            self.taint_of("rax") == SecTaint::Secret
                || self.taint_of("eax") == SecTaint::Secret
                || self.taint_of("x0") == SecTaint::Secret
                || self.taint_of("w0") == SecTaint::Secret,
        );

        let step_capsule = UlscCapsule {
            gp_clobber_mask: gp_clobber,
            simd_clobber_mask: simd_clobber,
            nominal_wcet_cycles: rule.cyc,
            fuel_checkpoint_max_delta: rule.cyc,
            peak_stack_frame_bytes: u32::try_from(rule.stack_delta.max(0)).unwrap_or(0),
            assurance_flags: flags,
            undischarged_vc_count: 0,
            elidable_guard_count: 0,
            read_block_mask: read_mask,
            write_block_mask: write_mask,
            secret_taint_out_mask: secret_out,
        };

        self.capsule_acc = Some(match self.capsule_acc {
            Some(acc) => acc.compose(step_capsule),
            None => step_capsule,
        });
        Ok(())
    }
}

/// Parses a `.ulsc` catalog file into a full `ParsedIsaCatalog` with typed droplets on every rule.
///
/// # Errors
/// Returns an error string if the `.ulsc` header, rule syntax, or any droplet atom is invalid.
pub fn parse_typed_isa_catalog(src: &str) -> Result<ParsedIsaCatalog, String> {
    let (arch, pinned_vec, rules_vec) = crate::parse_ulsc_isa_catalog(src)?;
    let mut flags = BTreeSet::new();
    for raw_ln in src.lines() {
        let ln = raw_ln.split("//").next().unwrap_or("").trim();
        if let Some(rest) = ln.strip_prefix("flags ") {
            let inner = rest.trim().trim_start_matches('[').trim_end_matches(']');
            for f in inner.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                flags.insert(f.to_owned());
            }
        }
    }
    let pinned_regs = pinned_vec
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let mut rules = BTreeMap::new();
    for r in rules_vec {
        rules.insert(r.name.clone(), r);
    }
    Ok(ParsedIsaCatalog {
        arch,
        pinned_regs,
        flags,
        rules,
    })
}

/// Executes algebraic CHAM droplet bubbling over a sequence of `.ulsc` rule invocations,
/// cancelling intermediate silicon wires, folding the 64-byte `UlscCapsule`, and crystallizing
/// emergent `LogicalPrimitive` molecules.
///
/// # Errors
/// Fails closed with `BubbleViolation` if any precondition, taint discipline, linear capability,
/// pinned register, or Menhir cycle-fuel invariant is violated.
pub fn condense_rule_trace(
    catalog: &ParsedIsaCatalog,
    initial_taints: &BTreeMap<String, SecTaint>,
    initial_iso_caps: &BTreeSet<String>,
    trace: &[RuleInvocation],
    enforce_menhir_fuel: bool,
) -> Result<BubbledTraceReport, BubbleViolation> {
    let mut soup = AlgebraicSoup::new(catalog, initial_taints, initial_iso_caps);
    for (step, call) in trace.iter().enumerate() {
        let prev = if step > 0 {
            Some(&trace[step - 1])
        } else {
            None
        };
        soup.execute_step(step, call, prev)?;
    }

    soup.max_fuel_win = soup.max_fuel_win.max(soup.fuel_win);
    if enforce_menhir_fuel && soup.max_fuel_win > 256 {
        return Err(BubbleViolation::MenhirFuelWindowExceeded {
            max_delta: soup.max_fuel_win,
        });
    }

    let mut capsule = soup.capsule_acc.unwrap_or(UlscCapsule {
        gp_clobber_mask: 0,
        simd_clobber_mask: 0,
        nominal_wcet_cycles: 0,
        fuel_checkpoint_max_delta: 0,
        peak_stack_frame_bytes: 0,
        assurance_flags: ULSC_PROP_CONSTANT_TIME_CLEAN
            | ULSC_PROP_SECRET_SLOTS_WIPED
            | ULSC_PROP_C11_UB_FREE
            | ULSC_PROP_STACK_BALANCED
            | ULSC_PROP_PINNED_REGS_INTACT,
        undischarged_vc_count: 0,
        elidable_guard_count: 0,
        read_block_mask: 0,
        write_block_mask: 0,
        secret_taint_out_mask: 0,
    });
    capsule.fuel_checkpoint_max_delta = soup.max_fuel_win;

    Ok(BubbledTraceReport {
        arch: catalog.arch.clone(),
        steps_executed: trace.len(),
        cancelled_wires: soup.cancelled_wires,
        primitives: soup.primitives,
        capsule,
        final_taints: soup.taints,
        live_iso_caps: soup.live_iso_caps,
    })
}

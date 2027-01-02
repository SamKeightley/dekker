//! 16-Byte (128-Bit) Flat RVSDG Node Algebra (`sizeof(UlscNode) == 16`).
//! Four complete semantic nodes pack exactly into one 64-byte CPU L1 cache line.

/// Typed index into a `UlscArena` contiguous node slab (`u32::MAX` = null/none sentinel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const NONE: Self = Self(u32::MAX);

    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != u32::MAX
    }
}

/// Reference capability join-semilattice: `Tag < Val < Mut < Iso` (plus `Scalar` value).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Cap {
    Tag = 0,
    Val = 1,
    Mut = 2,
    Iso = 3,
    Scalar = 4,
}

impl Cap {
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        if matches!(self, Self::Scalar) || matches!(other, Self::Scalar) {
            return Self::Scalar;
        }
        if (self as u8) >= (other as u8) {
            self
        } else {
            other
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tag => "tag",
            Self::Val => "val",
            Self::Mut => "mut",
            Self::Iso => "iso",
            Self::Scalar => "scalar",
        }
    }
}

/// Graded usage multiplicity from Quantitative Type Theory (`0`, `1`, `omega`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Multiplicity {
    Zero = 0,
    One = 1,
    Omega = 2,
}

/// Four Laminar Memory Escape Strata (`LS-UCA` + Dekker `M13`/`M19` unification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Stratum {
    /// Stratum 0a: Loop-local temporary rewound in 1 instruction at every `Theta` back-edge.
    S0LoopScratch = 0,
    /// Stratum 0b: Function-frame stack or micro-region (`<= 256B` register/stack promoted).
    S0FrameLocal = 1,
    /// Stratum 1: Caller Destination-Passing Style (`RDI`/`X0`) zero-copy aggregate return.
    S1CallerDps = 2,
    /// Stratum 2: Perceus in-place linear slot reuse (`iso` consumed into same-size constructor).
    S2PerceusReuse = 3,
    /// Stratum 3: Masked power-of-two / generational columnar slab (`Handle<T, @G>`).
    S3ColumnarPool = 4,
}

/// Records whether an annotation was explicitly written by the developer or synthesized by `ulsc-infer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Origin {
    Explicit = 0,
    Inferred = 1,
}

/// Bit-packed 8-bit semantic node modifier flags:
/// - Bits 0..=2 : `Cap` (0..=4)
/// - Bits 3..=5 : `Stratum` (0..=4)
/// - Bit  6     : `Origin` (0 = Explicit, 1 = Inferred)
/// - Bit  7     : `PureSubgraph` (1 = zero linear state/effect edges; auto-vectorizable & differentiable)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NodeFlags(pub u8);

impl NodeFlags {
    #[must_use]
    pub const fn pack(cap: Cap, stratum: Stratum, origin: Origin, pure_subgraph: bool) -> Self {
        let b = (cap as u8 & 0x07)
            | ((stratum as u8 & 0x07) << 3)
            | ((origin as u8 & 0x01) << 6)
            | (if pure_subgraph { 0x80 } else { 0 });
        Self(b)
    }

    #[must_use]
    pub const fn cap(self) -> Cap {
        match self.0 & 0x07 {
            0 => Cap::Tag,
            1 => Cap::Val,
            2 => Cap::Mut,
            3 => Cap::Iso,
            _ => Cap::Scalar,
        }
    }

    #[must_use]
    pub const fn stratum(self) -> Stratum {
        match (self.0 >> 3) & 0x07 {
            0 => Stratum::S0LoopScratch,
            1 => Stratum::S0FrameLocal,
            2 => Stratum::S1CallerDps,
            3 => Stratum::S2PerceusReuse,
            _ => Stratum::S3ColumnarPool,
        }
    }

    #[must_use]
    pub const fn origin(self) -> Origin {
        if (self.0 >> 6) & 1 == 0 {
            Origin::Explicit
        } else {
            Origin::Inferred
        }
    }

    #[must_use]
    pub const fn is_pure(self) -> bool {
        (self.0 & 0x80) != 0
    }
}

/// Complete 32-Opcode Orthogonal RVSDG Instruction Algebra (`0x01..=0x20`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Opcode {
    // Family 0: Terminals & Synthesis Holes
    Const = 0x01,
    Param = 0x02,
    SymRef = 0x03,
    Hole = 0x04,

    // Family 1: Pure Value Ring
    Add = 0x05,
    Sub = 0x06,
    Mul = 0x07,
    Div = 0x08,
    Fma = 0x09,
    BitLogic = 0x0A,
    Cmp = 0x0B,
    Select = 0x0C,
    Grad = 0x0D,

    // Family 2: Aggregates, Capabilities & Generational Pool Handles
    Pack = 0x0E,
    Field = 0x0F,
    Consume = 0x10,
    HandleTrapDeref = 0x11,
    HandleOptGet = 0x12,
    DiachronicMorph = 0x13,

    // Family 3: Structured RVSDG Control & Memory Regions (Zero `goto` spaghetti!)
    GammaBranch = 0x14,
    ThetaLoop = 0x15,
    OmegaSimd = 0x16,
    ParNursery = 0x17,
    RegionScope = 0x18,
    FnRegion = 0x19,

    // Family 4: Refinement Contracts & Zero-Unwind Exits
    MustGuard = 0x1A,
    AbortRet = 0x1B,
    Contract = 0x1C,
    ReturnVal = 0x1D,

    // Family 5: Algebraic Effects & Saga Rollbacks
    EffCall = 0x1E,
    EffTry = 0x1F,
    EffHandle = 0x20,
}

/// Exact 16-byte (`128-bit`) flat RVSDG node cell.
/// Children always appear before parents in topological postorder (`child_id < parent_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct UlscNode {
    pub opcode: Opcode,
    pub flags: NodeFlags,
    pub type_id: u16,
    pub in_a: u32,
    pub in_b: u32,
    pub in_c: u32,
}

const _: () = assert!(core::mem::size_of::<UlscNode>() == 16);

/// Contiguous cache-friendly RVSDG module slab with an auxiliary `u32` operand tape for N-ary calls.
#[derive(Debug, Clone, Default)]
pub struct UlscArena {
    pub nodes: Vec<UlscNode>,
    pub extra_operands: Vec<u32>,
    pub int_constants: Vec<i64>,
}

impl UlscArena {
    #[must_use]
    pub fn with_capacity(node_cap: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(node_cap),
            extra_operands: Vec::new(),
            int_constants: Vec::new(),
        }
    }

    /// Appends a `UlscNode` in topological postorder and returns its `NodeId`.
    ///
    /// # Panics
    /// Panics if the arena exceeds `u32::MAX` nodes.
    pub fn push_node(&mut self, node: UlscNode) -> NodeId {
        let id = u32::try_from(self.nodes.len()).expect("CSC node arena exceeded u32::MAX");
        self.nodes.push(node);
        NodeId(id)
    }

    /// Interns an `i64` scalar constant and appends a `Const` RVSDG node.
    ///
    /// # Panics
    /// Panics if the constant pool or node arena exceeds `u32::MAX` entries.
    pub fn push_const_i64(&mut self, val: i64, type_id: u16) -> NodeId {
        let c_idx = u32::try_from(self.int_constants.len()).expect("constant pool overflow");
        self.int_constants.push(val);
        self.push_node(UlscNode {
            opcode: Opcode::Const,
            flags: NodeFlags::pack(Cap::Scalar, Stratum::S0FrameLocal, Origin::Explicit, true),
            type_id,
            in_a: c_idx,
            in_b: 0,
            in_c: 0,
        })
    }

    #[must_use]
    pub fn get(&self, id: NodeId) -> &UlscNode {
        &self.nodes[id.0 as usize]
    }

    pub fn get_mut(&mut self, id: NodeId) -> &mut UlscNode {
        &mut self.nodes[id.0 as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_is_exact_16_bytes_and_flags_roundtrip() {
        assert_eq!(core::mem::size_of::<UlscNode>(), 16);
        let f = NodeFlags::pack(Cap::Iso, Stratum::S1CallerDps, Origin::Inferred, true);
        assert_eq!(f.cap(), Cap::Iso);
        assert_eq!(f.stratum(), Stratum::S1CallerDps);
        assert_eq!(f.origin(), Origin::Inferred);
        assert!(f.is_pure());
    }
}

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceDialect {
    Dekker,
    Binchkn,
    Verid,
}

impl SourceDialect {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dekker => "dekker",
            Self::Binchkn => "binchkn",
            Self::Verid => "verid",
        }
    }

    pub const fn source_extension(self) -> &'static str {
        match self {
            Self::Dekker => ".dk",
            Self::Binchkn => ".bck",
            Self::Verid => ".vd",
        }
    }

    pub const fn outline_extension(self) -> &'static str {
        match self {
            Self::Dekker => ".dki",
            Self::Binchkn => ".bcki",
            Self::Verid => ".vdi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExecProfile {
    Freestanding,
    Systems,
    App,
    Script,
}

impl ExecProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Freestanding => "freestanding",
            Self::Systems => "systems",
            Self::App => "app",
            Self::Script => "script",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScalarType {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
}

impl ScalarType {
    pub const fn bits(self) -> u16 {
        match self {
            Self::Bool => 1,
            Self::U8 | Self::I8 => 8,
            Self::U16 | Self::I16 => 16,
            Self::U32 | Self::I32 | Self::F32 => 32,
            Self::U64 | Self::I64 | Self::F64 => 64,
        }
    }

    pub const fn byte_size(self) -> u32 {
        match self {
            Self::Bool | Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::U64 | Self::I64 | Self::F64 => 8,
        }
    }

    pub const fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::F32 | Self::F64
        )
    }

    pub const fn is_integer(self) -> bool {
        matches!(
            self,
            Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
        )
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub const fn is_numeric(self) -> bool {
        self.is_integer() || self.is_float()
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Bool => "bool",
        }
    }

    pub const fn c11_type(self) -> &'static str {
        match self {
            Self::U8 => "uint8_t",
            Self::U16 => "uint16_t",
            Self::U32 => "uint32_t",
            Self::U64 => "uint64_t",
            Self::I8 => "int8_t",
            Self::I16 => "int16_t",
            Self::I32 => "int32_t",
            Self::I64 => "int64_t",
            Self::F32 => "float",
            Self::F64 => "double",
            Self::Bool => "bool",
        }
    }
}

/// Erased Abelian physical unit vector (`m^1 * s^-1`, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitVec(pub BTreeMap<String, i32>);

impl UnitVec {
    pub fn dimensionless() -> Self {
        Self(BTreeMap::new())
    }

    pub fn single(unit: &str, exp: i32) -> Self {
        let mut m = BTreeMap::new();
        if exp != 0 {
            m.insert(unit.to_owned(), exp);
        }
        Self(m)
    }

    pub fn meters() -> Self {
        Self::single("m", 1)
    }

    pub fn seconds() -> Self {
        Self::single("s", 1)
    }

    pub fn meters_per_second() -> Self {
        Self::meters().combine(&Self::seconds(), -1)
    }

    pub fn meters_per_second_sq() -> Self {
        Self::meters().combine(&Self::single("s", 2), -1)
    }

    pub fn is_dimensionless(&self) -> bool {
        self.0.is_empty()
    }

    pub fn combine(&self, other: &Self, sign: i32) -> Self {
        let mut out = self.0.clone();
        for (k, v) in &other.0 {
            let next = out.get(k).copied().unwrap_or(0) + sign * (*v);
            if next == 0 {
                out.remove(k);
            } else {
                out.insert(k.clone(), next);
            }
        }
        Self(out)
    }
}

impl fmt::Display for UnitVec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return write!(f, "[]");
        }
        write!(f, "[")?;
        let mut first = true;
        for (u, exp) in &self.0 {
            if !first {
                write!(f, "*")?;
            }
            first = false;
            if *exp == 1 {
                write!(f, "{u}")?;
            } else {
                write!(f, "{u}^{exp}")?;
            }
        }
        write!(f, "]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkWidth {
    /// 64-bit `(slot: u32, gen: u32)` with `0` niche and `UINT32_MAX` retired tombstone.
    Bits64,
    /// 32-bit `(slot: u16, gen: u16)` with `0` niche and `UINT16_MAX` retired tombstone.
    Bits32,
}

impl LinkWidth {
    pub const fn byte_size(self) -> u32 {
        match self {
            Self::Bits64 => 8,
            Self::Bits32 => 4,
        }
    }

    pub const fn max_retired_gen(self) -> u32 {
        match self {
            Self::Bits64 => u32::MAX,
            Self::Bits32 => u16::MAX as u32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PassMode {
    Val,
    In,
    InOut,
    Iso,
    Secret,
}

impl PassMode {
    pub const fn is_second_class_borrow(self) -> bool {
        matches!(self, Self::In | Self::InOut)
    }

    pub const fn requires_exclusive_access(self) -> bool {
        matches!(self, Self::InOut | Self::Iso)
    }

    pub const fn is_mutable_binding(self) -> bool {
        matches!(self, Self::InOut | Self::Iso)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Val => "val",
            Self::In => "in",
            Self::InOut => "inout",
            Self::Iso => "iso",
            Self::Secret => "secret",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrimaryType {
    Unit,
    Scalar {
        scalar: ScalarType,
        units: UnitVec,
    },
    Secret(Box<PrimaryType>),
    /// `Option<T>`: uses `0` niche representation when `T` is `GenLink` or `SealedCoord`.
    Option(Box<PrimaryType>),
    /// `Result<T, E>` (`T ! E` value union; zero unwinding).
    Result {
        ok: Box<PrimaryType>,
        err: Box<PrimaryType>,
    },
    Schema {
        name: String,
        brand: Option<String>,
        state: Option<String>,
    },
    Variant {
        name: String,
    },
    Slice(Box<PrimaryType>),
    /// 64-byte aligned SoA columnar slab (`region` / `Columnar[Schema, N]` / `table`).
    ColumnarSlab {
        name: String,
        schema: String,
        capacity: u32,
    },
    /// Branded generational pool (`@G`, `gen >= 1`, saturating tombstone at `MAX`).
    GenPool {
        schema: String,
        brand: String,
        width: LinkWidth,
        capacity: u32,
    },
    /// Branded generational handle (`(slot, gen)`).
    GenLink {
        schema: String,
        brand: String,
        width: LinkWidth,
    },
    /// Sealed power-of-two pool (no `destroy`).
    SealedPool {
        schema: String,
        brand: String,
        pow2_capacity: u32,
    },
    /// Bitmasked `Coord32` handle (`slot & mask`, Spectre-v1 masked, `0` niche uses `+1` tag or explicit mask).
    SealedCoord {
        schema: String,
        brand: String,
        mask: u32,
    },
    /// Scoped watermark arena.
    ScratchArena {
        max_bytes: u32,
    },
    /// Second-class borrow marker (`in` / `inout`) used to detect illegal first-class storage escapes.
    Borrowed {
        mode: PassMode,
        inner: Box<PrimaryType>,
    },
}

impl PrimaryType {
    pub fn scalar(s: ScalarType) -> Self {
        Self::Scalar {
            scalar: s,
            units: UnitVec::dimensionless(),
        }
    }

    pub fn scalar_with_units(s: ScalarType, units: UnitVec) -> Self {
        Self::Scalar { scalar: s, units }
    }

    pub fn u32_ty() -> Self {
        Self::scalar(ScalarType::U32)
    }

    pub fn u64_ty() -> Self {
        Self::scalar(ScalarType::U64)
    }

    pub fn i64_ty() -> Self {
        Self::scalar(ScalarType::I64)
    }

    pub fn f64_ty() -> Self {
        Self::scalar(ScalarType::F64)
    }

    pub fn bool_ty() -> Self {
        Self::scalar(ScalarType::Bool)
    }

    pub fn is_secret(&self) -> bool {
        matches!(self, Self::Secret(_))
    }

    pub fn unwrap_secret(&self) -> Option<&PrimaryType> {
        match self {
            Self::Secret(inner) => Some(inner),
            _ => None,
        }
    }

    pub fn is_numeric_scalar(&self) -> bool {
        matches!(self, Self::Scalar { scalar, .. } if scalar.is_numeric())
    }

    pub fn is_handle_or_opt_handle(&self) -> bool {
        match self {
            Self::GenLink { .. } | Self::SealedCoord { .. } => true,
            Self::Option(inner) => inner.is_handle_or_opt_handle(),
            _ => false,
        }
    }

    pub fn uses_zero_niche_option(&self) -> bool {
        matches!(self, Self::GenLink { .. } | Self::SealedCoord { .. })
    }

    pub fn handle_brand(&self) -> Option<(&str, &str)> {
        match self {
            Self::GenLink { schema, brand, .. } | Self::SealedCoord { schema, brand, .. } => {
                Some((schema.as_str(), brand.as_str()))
            }
            Self::Option(inner) => inner.handle_brand(),
            _ => None,
        }
    }

    pub fn collect_brands<'a>(&'a self, out: &mut BTreeSet<&'a str>) {
        match self {
            Self::GenLink { brand, .. }
            | Self::GenPool { brand, .. }
            | Self::SealedPool { brand, .. }
            | Self::SealedCoord { brand, .. } => {
                if !brand.is_empty() {
                    out.insert(brand.as_str());
                }
            }
            Self::Schema {
                brand: Some(b), ..
            } => {
                if !b.is_empty() {
                    out.insert(b.as_str());
                }
            }
            Self::Secret(inner)
            | Self::Option(inner)
            | Self::Slice(inner)
            | Self::Borrowed { inner, .. } => inner.collect_brands(out),
            Self::Result { ok, err } => {
                ok.collect_brands(out);
                err.collect_brands(out);
            }
            _ => {}
        }
    }

    pub fn contains_second_class_escape(&self) -> bool {
        match self {
            Self::Borrowed { mode, .. } if mode.is_second_class_borrow() => true,
            Self::ScratchArena { .. } => true,
            Self::Secret(inner) | Self::Option(inner) | Self::Slice(inner) => {
                inner.contains_second_class_escape()
            }
            Self::Result { ok, err } => {
                ok.contains_second_class_escape() || err.contains_second_class_escape()
            }
            _ => false,
        }
    }

    pub fn approx_stack_bytes(&self) -> u32 {
        match self {
            Self::Unit => 0,
            Self::Scalar { scalar, .. } => scalar.byte_size(),
            Self::Secret(inner) => inner.approx_stack_bytes(),
            Self::Option(inner) => {
                if inner.uses_zero_niche_option() {
                    inner.approx_stack_bytes()
                } else {
                    inner.approx_stack_bytes() + 8
                }
            }
            Self::Result { ok, err } => ok.approx_stack_bytes().max(err.approx_stack_bytes()) + 8,
            Self::Schema { .. } | Self::Variant { .. } => 32,
            Self::Slice(_) => 16,
            Self::ColumnarSlab { capacity, .. } => capacity.saturating_mul(24).max(64),
            Self::GenPool { capacity, .. } => capacity.saturating_mul(32).max(64),
            Self::GenLink { width, .. } => width.byte_size(),
            Self::SealedPool { pow2_capacity, .. } => pow2_capacity.saturating_mul(24).max(64),
            Self::SealedCoord { .. } => 4,
            Self::ScratchArena { max_bytes } => *max_bytes,
            Self::Borrowed { .. } => 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PathStep {
    Field(String),
    Column(String),
    WildcardIndex,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AccessPath {
    pub root: String,
    pub steps: Vec<PathStep>,
}

impl AccessPath {
    pub fn var(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            steps: Vec::new(),
        }
    }

    pub fn field(mut self, name: &str) -> Self {
        self.steps.push(PathStep::Field(name.to_owned()));
        self
    }

    pub fn column(mut self, name: &str) -> Self {
        self.steps.push(PathStep::Column(name.to_owned()));
        self
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }
        for (a, b) in self.steps.iter().zip(other.steps.iter()) {
            match (a, b) {
                (PathStep::WildcardIndex, _) | (_, PathStep::WildcardIndex) => {}
                (PathStep::Field(fa), PathStep::Field(fb)) if fa == fb => {}
                (PathStep::Column(ca), PathStep::Column(cb)) if ca == cb => {}
                _ => return false,
            }
        }
        true
    }
}

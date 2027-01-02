//! Deduplicated Canonical Type & Abelian Dimensional Unit Interner.

use crate::node::Cap;
use crate::symbol::SymId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TypeId(pub u16);

/// Abelian integer-exponent vector for physical & currency units (`f32[m / s]`, `i64[aud_cents]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitVec(pub BTreeMap<String, i32>);

impl UnitVec {
    #[must_use]
    pub fn dimensionless() -> Self {
        Self(BTreeMap::new())
    }

    #[must_use]
    pub fn single(unit: &str, exp: i32) -> Self {
        let mut m = BTreeMap::new();
        if exp != 0 {
            m.insert(unit.to_owned(), exp);
        }
        Self(m)
    }

    #[must_use]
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayoutKind {
    Unit,
    Bool,
    Int {
        bits: u16,
        signed: bool,
        units: UnitVec,
    },
    Float {
        bits: u16,
        units: UnitVec,
    },
    Slice(TypeId),
    NominalRecord {
        sym: SymId,
        brand: Option<SymId>,
        typestate: Option<SymId>,
    },
    PoolHandle {
        schema: SymId,
        brand: SymId,
        bits: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CoreType {
    pub cap: Cap,
    pub layout: LayoutKind,
}

#[derive(Debug, Clone, Default)]
pub struct TypeInterner {
    types: Vec<CoreType>,
    lookup: BTreeMap<CoreType, TypeId>,
}

impl TypeInterner {
    /// Interns a `CoreType` into a compact 16-bit `TypeId`.
    ///
    /// # Panics
    /// Panics if unique types in a single module exceed `u16::MAX`.
    pub fn intern(&mut self, ty: CoreType) -> TypeId {
        if let Some(&id) = self.lookup.get(&ty) {
            return id;
        }
        let id = TypeId(u16::try_from(self.types.len()).expect("TypeInterner exceeded u16::MAX"));
        self.lookup.insert(ty.clone(), id);
        self.types.push(ty);
        id
    }

    #[must_use]
    pub fn resolve(&self, id: TypeId) -> &CoreType {
        &self.types[id.0 as usize]
    }
}

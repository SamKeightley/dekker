#![forbid(unsafe_code)]

//! Exact checked `i128` rational arithmetic (`Rat`) and linear constraint types
//! shared across `octagon`, `simplex`, `bv_lia`, and `tier0_bounds`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rat {
    pub n: i128,
    pub d: i128,
}

pub fn gcd_i128(a: i128, b: i128) -> Option<i128> {
    let mut x = a.checked_abs()?;
    let mut y = b.checked_abs()?;
    if x == 0 && y == 0 {
        return Some(1);
    }
    while y != 0 {
        let r = x % y;
        x = y;
        y = r;
    }
    Some(if x == 0 { 1 } else { x })
}

impl Rat {
    pub fn new(n: i128, d: i128) -> Option<Self> {
        if d == 0 {
            return None;
        }
        if n == 0 {
            return Some(Self { n: 0, d: 1 });
        }
        let mut n = n;
        let mut d = d;
        if d < 0 {
            n = n.checked_neg()?;
            d = d.checked_neg()?;
        }
        let g = gcd_i128(n, d)?;
        Some(Self { n: n / g, d: d / g })
    }

    pub const fn int(n: i128) -> Self {
        Self { n, d: 1 }
    }

    pub const fn zero() -> Self {
        Self { n: 0, d: 1 }
    }

    pub const fn one() -> Self {
        Self { n: 1, d: 1 }
    }

    pub const fn is_zero(self) -> bool {
        self.n == 0
    }

    pub const fn is_integer(self) -> bool {
        self.d == 1
    }

    pub const fn is_positive(self) -> bool {
        self.n > 0
    }

    pub const fn is_negative(self) -> bool {
        self.n < 0
    }

    pub fn checked_neg(self) -> Option<Self> {
        Some(Self {
            n: self.n.checked_neg()?,
            d: self.d,
        })
    }

    pub fn checked_abs(self) -> Option<Self> {
        Some(Self {
            n: self.n.checked_abs()?,
            d: self.d,
        })
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        if self.d == 1 && other.d == 1 {
            return Some(Self::int(self.n.checked_add(other.n)?));
        }
        let g = gcd_i128(self.d, other.d)?;
        let d1 = self.d / g;
        let d2 = other.d / g;
        let n = self
            .n
            .checked_mul(d2)?
            .checked_add(other.n.checked_mul(d1)?)?;
        let d = d1.checked_mul(other.d)?;
        Self::new(n, d)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.checked_add(other.checked_neg()?)
    }

    pub fn checked_mul(self, other: Self) -> Option<Self> {
        if self.n == 0 || other.n == 0 {
            return Some(Self::zero());
        }
        let g1 = gcd_i128(self.n, other.d)?;
        let g2 = gcd_i128(other.n, self.d)?;
        let n = (self.n / g1).checked_mul(other.n / g2)?;
        let d = (self.d / g2).checked_mul(other.d / g1)?;
        Self::new(n, d)
    }

    pub fn checked_div(self, other: Self) -> Option<Self> {
        if other.n == 0 {
            return None;
        }
        let recip = if other.n < 0 {
            Self {
                n: other.d.checked_neg()?,
                d: other.n.checked_neg()?,
            }
        } else {
            Self {
                n: other.d,
                d: other.n,
            }
        };
        self.checked_mul(recip)
    }

    pub fn cmp_rat(self, other: Self) -> Option<Ordering> {
        if self.d == other.d {
            return Some(self.n.cmp(&other.n));
        }
        let g = gcd_i128(self.d, other.d)?;
        let lhs = self.n.checked_mul(other.d / g)?;
        let rhs = other.n.checked_mul(self.d / g)?;
        Some(lhs.cmp(&rhs))
    }

    pub fn floor(self) -> Option<i128> {
        if self.d == 1 {
            return Some(self.n);
        }
        if self.n >= 0 {
            Some(self.n / self.d)
        } else {
            let q = self.n / self.d;
            let r = self.n % self.d;
            if r == 0 {
                Some(q)
            } else {
                q.checked_sub(1)
            }
        }
    }

    pub fn ceil(self) -> Option<i128> {
        if self.d == 1 {
            return Some(self.n);
        }
        if self.n >= 0 {
            let q = self.n / self.d;
            let r = self.n % self.d;
            if r == 0 {
                Some(q)
            } else {
                q.checked_add(1)
            }
        } else {
            Some(self.n / self.d)
        }
    }
}

/// Formats an `i128` as a canonical SMT-LIB2 `Int` numeral (`42` or `(- 42)`).
pub fn format_smt_int(v: i128) -> String {
    if v < 0 {
        if let Some(pos) = v.checked_neg() {
            format!("(- {pos})")
        } else {
            // i128::MIN = -170141183460469231731687303715884105728
            "(- 170141183460469231731687303715884105728)".to_string()
        }
    } else {
        v.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinConstraintKind {
    /// `constant + sum(c_i * x_i) <= 0`
    LeZero,
    /// `constant + sum(c_i * x_i) == 0`
    EqZero,
}

/// A linear constraint tagged with an `id` so theory solvers (`octagon`, `simplex`)
/// can report exact unsatisfiable conflict cores back to CDCL(T).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLinConstraint {
    pub id: usize,
    pub constant: Rat,
    pub coeffs: BTreeMap<String, Rat>,
    pub kind: LinConstraintKind,
}

/// Theory decision result for a conjunction of integer linear constraints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiaSolveResult {
    /// Concrete integer assignment satisfying every constraint.
    Sat(BTreeMap<String, i128>),
    /// Unsatisfiable subset of `NamedLinConstraint.id`s (empty vec means unconditionally unsat).
    Unsat(Vec<usize>),
    /// Fuel or `i128` precision exhausted (fail-closed `Unknown`).
    Unknown,
}

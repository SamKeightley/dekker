#![forbid(unsafe_code)]

//! Exact compile-time rational parsing and SI / binary scaling for direct
//! Dekker numeric unit literals (`2.4GHz`, `250us`, `30s`, `16KB`, `2.5KiB`,
//! `1.5ns`, `1e9Hz`, `1e-9s`, `0x40KB`, `0b1010ms`, `0x1000<B>`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitFamily {
    Bytes,
    Time,
    Freq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinUnitInfo {
    pub family: UnitFamily,
    /// Canonical base unit name (`"B"`, `"ns"`, `"Hz"`, or exact unit name).
    pub base_unit: &'static str,
    /// Power-of-10 exponent relative to the family reference (`s` for Time, `Hz` for Freq, `0` for Bytes).
    pub exp10: i32,
    /// Exact integer multiplier for binary byte units (`1`, `1024`, `1024^2`, ...; `1` for Time/Freq).
    pub binary_mul: u128,
}

/// Resolves built-in SI & binary scale suffixes (`B`, `KB`, `KiB`, `MB`, `MiB`,
/// `GB`, `GiB`, `TB`, `TiB`, `fs`, `ps`, `ns`, `us`, `ms`, `s`, `Hz`, `kHz`,
/// `MHz`, `GHz`, `THz`).
pub fn lookup_builtin_unit(name: &str) -> Option<BuiltinUnitInfo> {
    match name {
        "B" => Some(BuiltinUnitInfo {
            family: UnitFamily::Bytes,
            base_unit: "B",
            exp10: 0,
            binary_mul: 1,
        }),
        "KB" | "KiB" => Some(BuiltinUnitInfo {
            family: UnitFamily::Bytes,
            base_unit: "B",
            exp10: 0,
            binary_mul: 1_024,
        }),
        "MB" | "MiB" => Some(BuiltinUnitInfo {
            family: UnitFamily::Bytes,
            base_unit: "B",
            exp10: 0,
            binary_mul: 1_048_576,
        }),
        "GB" | "GiB" => Some(BuiltinUnitInfo {
            family: UnitFamily::Bytes,
            base_unit: "B",
            exp10: 0,
            binary_mul: 1_073_741_824,
        }),
        "TB" | "TiB" => Some(BuiltinUnitInfo {
            family: UnitFamily::Bytes,
            base_unit: "B",
            exp10: 0,
            binary_mul: 1_099_511_627_776,
        }),
        "fs" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: -15,
            binary_mul: 1,
        }),
        "ps" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: -12,
            binary_mul: 1,
        }),
        "ns" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: -9,
            binary_mul: 1,
        }),
        "us" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: -6,
            binary_mul: 1,
        }),
        "ms" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: -3,
            binary_mul: 1,
        }),
        "s" => Some(BuiltinUnitInfo {
            family: UnitFamily::Time,
            base_unit: "s",
            exp10: 0,
            binary_mul: 1,
        }),
        "Hz" => Some(BuiltinUnitInfo {
            family: UnitFamily::Freq,
            base_unit: "Hz",
            exp10: 0,
            binary_mul: 1,
        }),
        "kHz" => Some(BuiltinUnitInfo {
            family: UnitFamily::Freq,
            base_unit: "Hz",
            exp10: 3,
            binary_mul: 1,
        }),
        "MHz" => Some(BuiltinUnitInfo {
            family: UnitFamily::Freq,
            base_unit: "Hz",
            exp10: 6,
            binary_mul: 1,
        }),
        "GHz" => Some(BuiltinUnitInfo {
            family: UnitFamily::Freq,
            base_unit: "Hz",
            exp10: 9,
            binary_mul: 1,
        }),
        "THz" => Some(BuiltinUnitInfo {
            family: UnitFamily::Freq,
            base_unit: "Hz",
            exp10: 12,
            binary_mul: 1,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUnitLiteral {
    /// Exact integer mantissa (decimal digits concatenated, or parsed hex/bin/oct value).
    pub mantissa: u128,
    /// Power-of-10 shift from decimal fraction and scientific exponent (`value = mantissa * 10^exp10`).
    pub exp10: i32,
    /// True if written with a decimal point or scientific exponent (`2.4`, `1e9`).
    pub has_decimal_or_exp: bool,
    /// True if legacy float suffix (`1.0f` or `1.0F` without angle/unit semantics) was used.
    pub is_legacy_f32: bool,
    /// Direct suffix (`"GHz"`, `"us"`, `"KB"`, `"KiB"`, `"cyc"`, `"F"`, ...) or angle unit (`"m/s^2"`).
    pub unit_suffix: Option<String>,
    /// True if the unit was written in explicit angle brackets `<...>`.
    pub is_angle_unit: bool,
    /// Original numeric core text without suffix / `<unit>` (e.g. `"2.4"`, `"0x40"`, `"1e-9"`).
    pub numeric_text: String,
}

/// Splits a raw numeric literal token (`IntLit` or `FloatLit`) into its numeric
/// value (exact `mantissa * 10^exp10`) and optional unit suffix or `<unit>`.
pub fn parse_unit_literal(raw: &str) -> Option<ParsedUnitLiteral> {
    let (core, angle_unit) = if let Some(lt) = raw.find('<') {
        if raw.ends_with('>') {
            (&raw[..lt], Some(raw[lt + 1..raw.len() - 1].to_string()))
        } else {
            (raw, None)
        }
    } else {
        (raw, None)
    };

    // Radix-prefixed integer literals: 0x..., 0b..., 0o...
    if core.len() >= 2 && core.as_bytes()[0] == b'0' {
        let prefix = core.as_bytes()[1];
        if matches!(prefix, b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
            let radix: u32 = match prefix {
                b'x' | b'X' => 16,
                b'b' | b'B' => 2,
                _ => 8,
            };
            let mut end = 2usize;
            let bytes = core.as_bytes();
            while end < bytes.len() {
                let b = bytes[end];
                let ok = match radix {
                    16 => b.is_ascii_hexdigit() || b == b'_',
                    2 => b == b'0' || b == b'1' || b == b'_',
                    _ => (b'0'..=b'7').contains(&b) || b == b'_',
                };
                if ok {
                    end += 1;
                } else {
                    break;
                }
            }
            let num_part = &core[..end];
            let suffix_part = &core[end..];
            let digits = num_part[2..].replace('_', "");
            if digits.is_empty() {
                return None;
            }
            let mantissa = u128::from_str_radix(&digits, radix).ok()?;
            let unit_suffix = if let Some(ang) = angle_unit {
                Some(ang)
            } else if !suffix_part.is_empty() {
                Some(suffix_part.to_string())
            } else {
                None
            };
            return Some(ParsedUnitLiteral {
                mantissa,
                exp10: 0,
                has_decimal_or_exp: false,
                is_legacy_f32: false,
                unit_suffix,
                is_angle_unit: raw.contains('<'),
                numeric_text: num_part.to_string(),
            });
        }
    }

    // Decimal integer / float / scientific notation with optional direct unit suffix
    let bytes = core.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut digits = String::new();
    let mut frac_digits: i32 = 0;
    let mut has_decimal_or_exp = false;

    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        if bytes[i].is_ascii_digit() {
            digits.push(bytes[i] as char);
        }
        i += 1;
    }
    if digits.is_empty() {
        return None;
    }

    if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        has_decimal_or_exp = true;
        i += 1;
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            if bytes[i].is_ascii_digit() {
                digits.push(bytes[i] as char);
                frac_digits += 1;
            }
            i += 1;
        }
    }

    let mut sci_exp: i32 = 0;
    if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        let mut neg = false;
        if j < len && (bytes[j] == b'+' || bytes[j] == b'-') {
            neg = bytes[j] == b'-';
            j += 1;
        }
        let exp_start = j;
        while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
            j += 1;
        }
        if j > exp_start {
            has_decimal_or_exp = true;
            let exp_str = core[exp_start..j].replace('_', "");
            let parsed_exp: i32 = exp_str.parse().ok()?;
            sci_exp = if neg { -parsed_exp } else { parsed_exp };
            i = j;
        }
    }

    let num_part = &core[..i];
    let suffix_part = &core[i..];

    let mantissa: u128 = digits.parse().ok()?;
    let exp10 = sci_exp.checked_sub(frac_digits)?;

    let (is_legacy_f32, unit_suffix) = if let Some(ang) = angle_unit {
        let legacy = matches!(suffix_part, "f" | "F");
        (legacy, Some(ang))
    } else if suffix_part.is_empty() {
        (false, None)
    } else if suffix_part == "f" && has_decimal_or_exp {
        // Preserve legacy `0.0f` / `1.0f` f32 literals while allowing `1fs`, `1F`, `10m`.
        (true, None)
    } else {
        (false, Some(suffix_part.to_string()))
    };

    Some(ParsedUnitLiteral {
        mantissa,
        exp10,
        has_decimal_or_exp,
        is_legacy_f32,
        unit_suffix,
        is_angle_unit: raw.contains('<'),
        numeric_text: num_part.to_string(),
    })
}

/// Evaluates `lit` into an exact unsigned integer (`u128`) in the requested
/// `target_unit` (if `None`, scales to the built-in suffix's canonical base
/// unit for `Bytes`/`Freq`, or preserves the suffix's own unit for `Time` and
/// custom units). Returns `None` if the value is fractional in `target_unit`
/// or overflows `u128`.
pub fn eval_exact_uint_in_unit(
    lit: &ParsedUnitLiteral,
    target_unit: Option<&str>,
) -> Option<u128> {
    let mut val = lit.mantissa;
    let mut exp10 = lit.exp10;

    if let Some(src_name) = lit.unit_suffix.as_deref() {
        if let Some(src_info) = lookup_builtin_unit(src_name) {
            if let Some(dst_name) = target_unit {
                if dst_name == src_name {
                    // Already in target unit: apply only decimal/scientific exponent.
                } else if let Some(dst_info) = lookup_builtin_unit(dst_name) {
                    if src_info.family != dst_info.family {
                        return None;
                    }
                    match src_info.family {
                        UnitFamily::Bytes => {
                            val = val.checked_mul(src_info.binary_mul)?;
                            if val % dst_info.binary_mul != 0 {
                                // Check whether positive exp10 supplies the factor before dividing.
                                if exp10 > 0 {
                                    let p = pow10_u128(exp10 as u32)?;
                                    val = val.checked_mul(p)?;
                                    exp10 = 0;
                                }
                                if val % dst_info.binary_mul != 0 {
                                    return None;
                                }
                            }
                            val /= dst_info.binary_mul;
                        }
                        UnitFamily::Time | UnitFamily::Freq => {
                            exp10 = exp10.checked_add(src_info.exp10 - dst_info.exp10)?;
                        }
                    }
                } else {
                    return None;
                }
            } else {
                // No explicit target unit: bytes (`16KB`, `2.5KiB`) scale to bytes (`B`);
                // frequency (`2.4GHz`, `2_400MHz`) scales to `Hz`; time keeps its own scale
                // unless fractional in its suffix (handled by float inference).
                match src_info.family {
                    UnitFamily::Bytes => {
                        val = val.checked_mul(src_info.binary_mul)?;
                    }
                    UnitFamily::Freq => {
                        exp10 = exp10.checked_add(src_info.exp10)?;
                    }
                    UnitFamily::Time => {}
                }
            }
        }
    }

    if exp10 >= 0 {
        let scale = pow10_u128(exp10 as u32)?;
        val.checked_mul(scale)
    } else {
        let div = pow10_u128((-exp10) as u32)?;
        if val % div == 0 {
            Some(val / div)
        } else {
            None
        }
    }
}

/// Evaluates `lit` as `f64` in the requested `target_unit` (or its own unit if `None`).
pub fn eval_f64_in_unit(lit: &ParsedUnitLiteral, target_unit: Option<&str>) -> Option<f64> {
    let mut val = (lit.mantissa as f64) * 10f64.powi(lit.exp10);
    if let Some(src_name) = lit.unit_suffix.as_deref() {
        if let Some(src_info) = lookup_builtin_unit(src_name) {
            if let Some(dst_name) = target_unit {
                if dst_name != src_name {
                    let dst_info = lookup_builtin_unit(dst_name)?;
                    if src_info.family != dst_info.family {
                        return None;
                    }
                    match src_info.family {
                        UnitFamily::Bytes => {
                            val = val * (src_info.binary_mul as f64) / (dst_info.binary_mul as f64);
                        }
                        UnitFamily::Time | UnitFamily::Freq => {
                            val *= 10f64.powi(src_info.exp10 - dst_info.exp10);
                        }
                    }
                }
            } else if src_info.family == UnitFamily::Bytes {
                val *= src_info.binary_mul as f64;
            } else if src_info.family == UnitFamily::Freq {
                val *= 10f64.powi(src_info.exp10);
            }
        }
    }
    Some(val)
}

/// Returns true if two unit names belong to the same built-in scalable SI/binary family.
pub fn units_are_scalable(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (lookup_builtin_unit(a), lookup_builtin_unit(b)) {
        (Some(ia), Some(ib)) => ia.family == ib.family,
        _ => false,
    }
}

fn pow10_u128(exp: u32) -> Option<u128> {
    if exp > 38 {
        return None;
    }
    10u128.checked_pow(exp)
}

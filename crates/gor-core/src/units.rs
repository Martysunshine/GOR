//! Units and exact conversions.
//!
//! Canonical quantities are integers whose unit is spelled in the field name:
//!
//! | Quantity            | Unit            | Suffix  | Why                                          |
//! | ------------------- | --------------- | ------- | -------------------------------------------- |
//! | time                | tick            | `tick`  | one engine step; duration is `tick_ms`       |
//! | coordinates, height | millimetre      | `_mm`   | stored coordinate precision is 1 mm          |
//! | distance travelled  | micrometre      | `_um`   | `mm/s x ms = um`: exact for integer inputs   |
//! | energy              | microjoule      | `_uj`   | `mW x ms = uJ`: exact for integer inputs     |
//! | speed               | mm per second   | `_mm_per_s` |                                          |
//! | power               | milliwatt       | `_mw`   |                                              |
//! | angle               | millidegree     | `_mdeg` |                                              |
//!
//! Because the per-tick products are exact, energy and distance fixtures have
//! **zero** numeric tolerance.

use crate::geom::mul_div_round;

/// Micrometres per millimetre.
pub const UM_PER_MM: i64 = 1_000;
/// Micrometres per metre.
pub const UM_PER_M: i64 = 1_000_000;
/// Millimetres per metre.
pub const MM_PER_M: i64 = 1_000;
/// Microjoules per joule.
pub const UJ_PER_J: i64 = 1_000_000;
/// Microjoules per watt-hour (3600 J).
pub const UJ_PER_WH: i64 = 3_600_000_000;
/// Default engine step.
pub const DEFAULT_TICK_MS: u32 = 1_000;

/// Distance covered in one tick: `mm/s x ms = um`. Exact.
pub fn step_distance_um(speed_mm_per_s: i64, tick_ms: u32) -> i64 {
    speed_mm_per_s
        .checked_mul(i64::from(tick_ms))
        .expect("speed x tick duration overflows i64")
}

/// Energy drawn in one tick: `mW x ms = uJ`. Exact.
pub fn step_energy_uj(power_mw: i64, tick_ms: u32) -> i64 {
    power_mw
        .checked_mul(i64::from(tick_ms))
        .expect("power x tick duration overflows i64")
}

/// Most fractional digits [`format_decimal`] writes.
pub const MAX_DECIMALS: u32 = 38;

/// Why a decimal could not be converted exactly.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum DecimalError {
    #[error("not a decimal number")]
    NotANumber,
    #[error("exponent notation is not accepted; write the number out")]
    Exponent,
    #[error("at most {allowed} decimal places are supported here (found {found})")]
    TooPrecise { allowed: u32, found: u32 },
    #[error("number is out of range")]
    OutOfRange,
}

/// Parse a plain decimal such as `"8"`, `"8.5"` or `"-0.125"` into an integer
/// scaled by `10^decimals`, **exactly**. `parse_decimal("8.5", 3) == Ok(8500)`.
///
/// Rejects exponent notation, non-finite spellings, and more fractional digits
/// than `decimals` (so no silent rounding can ever happen on input).
pub fn parse_decimal(text: &str, decimals: u32) -> Result<i64, DecimalError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(DecimalError::NotANumber);
    }
    if t.contains(['e', 'E']) {
        return Err(DecimalError::Exponent);
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => (i, f),
        None => (body, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(DecimalError::NotANumber);
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit()) || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DecimalError::NotANumber);
    }
    // Trailing zeros carry no precision: "8.5000" is fine with 3 decimals.
    let frac_sig = frac_part.trim_end_matches('0');
    if frac_sig.len() as u32 > decimals {
        return Err(DecimalError::TooPrecise { allowed: decimals, found: frac_sig.len() as u32 });
    }
    // Accumulate in the sign of the result, so `i64::MIN` (whose magnitude does
    // not fit a positive `i64`) parses.
    let push = |value: i64, digit: i64| {
        value
            .checked_mul(10)
            .and_then(|v| if neg { v.checked_sub(digit) } else { v.checked_add(digit) })
            .ok_or(DecimalError::OutOfRange)
    };
    let mut value: i64 = 0;
    for b in int_part.bytes() {
        value = push(value, i64::from(b - b'0'))?;
    }
    let mut frac_digits = frac_sig.bytes();
    for _ in 0..decimals {
        let digit = frac_digits.next().map_or(0, |b| i64::from(b - b'0'));
        value = push(value, digit)?;
    }
    Ok(value)
}

/// Format an integer scaled by `10^decimals` as a plain decimal, trimming
/// trailing zeros but keeping at least `min_decimals`.
/// `format_decimal(8500, 3, 0) == "8.5"`, `format_decimal(2_000, 3, 1) == "2.0"`.
///
/// Exact for every `i64` including `i64::MIN` (so it round-trips through
/// [`parse_decimal`]) and for any `decimals`; a `decimals` above
/// [`MAX_DECIMALS`] is treated as [`MAX_DECIMALS`] (an `i64` is below
/// `10^19`, so it is already a pure fraction there).
pub fn format_decimal(value: i64, decimals: u32, min_decimals: u32) -> String {
    let neg = value < 0;
    let abs = value.unsigned_abs();
    let decimals = decimals.min(MAX_DECIMALS);
    // 10^19 is the largest power of ten that fits a u64; beyond it every i64 is below one unit.
    let (int_part, frac) = if decimals > 19 {
        (0, abs)
    } else {
        let scale = 10u64.pow(decimals);
        (abs / scale, abs % scale)
    };
    let mut frac_str = if decimals == 0 { String::new() } else { format!("{frac:0width$}", width = decimals as usize) };
    while frac_str.len() > min_decimals as usize && frac_str.ends_with('0') {
        frac_str.pop();
    }
    let sign = if neg { "-" } else { "" };
    if frac_str.is_empty() {
        format!("{sign}{int_part}")
    } else {
        format!("{sign}{int_part}.{frac_str}")
    }
}

/// Micrometres as metres, e.g. `41_500_000_000 -> "41500.0"`.
pub fn um_as_m(um: i64) -> String {
    format_decimal(um, 6, 1)
}

/// Micrometres as kilometres with three decimals, e.g. `"41.500"`.
pub fn um_as_km(um: i64) -> String {
    // km with 3 decimals = whole metres; truncate toward zero below 1 m.
    format_decimal(um / UM_PER_M, 3, 3)
}

/// Millimetres as metres, e.g. `1_250 -> "1.25"`.
pub fn mm_as_m(mm: i64) -> String {
    format_decimal(mm, 3, 1)
}

/// Microjoules as watt-hours to six decimals of a Wh (micro-watt-hours),
/// **rounded to nearest** (ties away from zero), trimmed to at least one
/// decimal. `7_200_000_000 -> "2.0"`.
pub fn uj_as_wh(uj: i64) -> String {
    // 1 Wh = 3.6e9 uJ, so 1 micro-Wh = 3600 uJ.
    let micro_wh = mul_div_round(uj, 1_000_000, UJ_PER_WH);
    format_decimal(micro_wh, 6, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_tick_products_are_exact() {
        // 8 m/s for one 1000 ms tick = 8 m.
        assert_eq!(step_distance_um(8_000, 1_000), 8 * UM_PER_M);
        // 60 W for one 1000 ms tick = 60 J.
        assert_eq!(step_energy_uj(60_000, 1_000), 60 * UJ_PER_J);
        // Odd inputs stay exact: 7.333 m/s for 250 ms.
        assert_eq!(step_distance_um(7_333, 250), 1_833_250);
    }

    #[test]
    fn sixty_watts_for_120_seconds_is_exactly_two_watt_hours() {
        let total: i64 = (0..120).map(|_| step_energy_uj(60_000, 1_000)).sum();
        assert_eq!(total, 2 * UJ_PER_WH);
        assert_eq!(uj_as_wh(total), "2.0");
    }

    #[test]
    fn parse_decimal_is_exact_and_strict() {
        assert_eq!(parse_decimal("8", 3), Ok(8_000));
        assert_eq!(parse_decimal("8.5", 3), Ok(8_500));
        assert_eq!(parse_decimal("8.500000", 3), Ok(8_500));
        assert_eq!(parse_decimal("-0.125", 3), Ok(-125));
        assert_eq!(parse_decimal(".5", 1), Ok(5));
        assert_eq!(parse_decimal("120", 0), Ok(120));
        assert_eq!(parse_decimal("8.5555", 3), Err(DecimalError::TooPrecise { allowed: 3, found: 4 }));
        assert_eq!(parse_decimal("1e3", 3), Err(DecimalError::Exponent));
        assert_eq!(parse_decimal("NaN", 3), Err(DecimalError::NotANumber));
        assert_eq!(parse_decimal("inf", 3), Err(DecimalError::NotANumber));
        assert_eq!(parse_decimal("", 3), Err(DecimalError::NotANumber));
        assert_eq!(parse_decimal("1.2.3", 3), Err(DecimalError::NotANumber));
        assert_eq!(parse_decimal("99999999999999999999", 3), Err(DecimalError::OutOfRange));
    }

    #[test]
    fn format_decimal_round_trips() {
        assert_eq!(format_decimal(8_500, 3, 0), "8.5");
        assert_eq!(format_decimal(8_000, 3, 0), "8");
        assert_eq!(format_decimal(2_000, 3, 1), "2.0");
        assert_eq!(format_decimal(-125, 3, 0), "-0.125");
        assert_eq!(format_decimal(5, 0, 0), "5");
        for v in [-1_234_567_i64, -1, 0, 1, 999, 1_000, 80_000_000] {
            assert_eq!(parse_decimal(&format_decimal(v, 3, 0), 3), Ok(v));
        }
    }

    #[test]
    fn i64_min_round_trips_through_format_and_parse() {
        let s = format_decimal(i64::MIN, 3, 0);
        assert_eq!(s, "-9223372036854775.808");
        assert_eq!(parse_decimal(&s, 3), Ok(i64::MIN));
        for decimals in [0, 1, 6, 18, 19] {
            for v in [i64::MIN, i64::MAX, i64::MIN + 1, 0, -1] {
                assert_eq!(parse_decimal(&format_decimal(v, decimals, 0), decimals), Ok(v), "{v} / {decimals}");
            }
        }
        // One past either end is out of range, not a wrapped value.
        assert_eq!(parse_decimal("9223372036854775.808", 3), Err(DecimalError::OutOfRange));
        assert_eq!(parse_decimal("-9223372036854775.809", 3), Err(DecimalError::OutOfRange));
        assert_eq!(parse_decimal("9223372036854775.807", 3), Ok(i64::MAX));
    }

    #[test]
    fn format_decimal_does_not_panic_for_large_decimals() {
        assert_eq!(format_decimal(5, 19, 0), "0.0000000000000000005");
        assert_eq!(format_decimal(5, 25, 0), "0.0000000000000000000000005");
        assert_eq!(format_decimal(-5, 20, 1), "-0.00000000000000000005");
        assert_eq!(format_decimal(i64::MIN, 38, 0), format!("-0.{}9223372036854775808", "0".repeat(19)));
        // Above MAX_DECIMALS the digit count is clamped, never a panic or a huge string.
        assert_eq!(format_decimal(0, u32::MAX, 0), "0");
        assert_eq!(format_decimal(5, u32::MAX, 0).len(), 2 + MAX_DECIMALS as usize);
    }

    #[test]
    fn watt_hours_round_to_nearest_micro_wh() {
        assert_eq!(uj_as_wh(2 * UJ_PER_WH), "2.0");
        assert_eq!(uj_as_wh(0), "0.0");
        assert_eq!(uj_as_wh(3_600), "0.000001"); // exactly 1 micro-Wh
        // 1 micro-Wh = 3600 uJ: 1799 rounds down, 1800 up (ties away from zero).
        assert_eq!(uj_as_wh(1_799), "0.0");
        assert_eq!(uj_as_wh(1_800), "0.000001");
        assert_eq!(uj_as_wh(5_399), "0.000001");
        assert_eq!(uj_as_wh(5_400), "0.000002");
        assert_eq!(uj_as_wh(-1_800), "-0.000001");
        assert_eq!(uj_as_wh(-1_799), "0.0");
        assert_eq!(uj_as_wh(i64::MAX), "2562047788.015216");
    }

    #[test]
    fn display_helpers() {
        assert_eq!(um_as_km(41_500 * UM_PER_M), "41.500");
        assert_eq!(um_as_km(80_000 * UM_PER_M), "80.000");
        assert_eq!(um_as_m(1_500_000), "1.5");
        assert_eq!(mm_as_m(1_250), "1.25");
        assert_eq!(uj_as_wh(120 * UJ_PER_WH), "120.0");
    }
}

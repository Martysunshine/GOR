//! Unit formatting for display. Every quantity a screen shows carries its unit.
//!
//! Canonical values are integers (see `gor_core::units`); these helpers turn
//! them into text exactly, without floating point, except where the input is
//! itself a view-only float (cursor position, scale bar).

use gor_core::geom::PosMm;
use gor_core::units::{format_decimal, um_as_km, uj_as_wh};

/// Millimetres as metres with exactly three decimals: `41_500_000 -> "41500.000"`.
pub fn mm_as_m3(mm: i64) -> String {
    format_decimal(mm, 3, 3)
}

/// The three lines of a position with millimetre precision:
/// `["x 41500.000 m", "y 300.000 m", "z 120.000 m"]`.
pub fn position_lines(pos: PosMm) -> [String; 3] {
    [
        format!("x {} m", mm_as_m3(pos.x_mm)),
        format!("y {} m", mm_as_m3(pos.y_mm)),
        format!("z {} m", mm_as_m3(pos.z_mm)),
    ]
}

/// Decimals needed to show one stored height increment in metres
/// (`100 mm -> 1`, `1 mm -> 3`, `1000 mm -> 0`, `250 mm -> 2`).
pub fn increment_decimals(z_quantum_mm: i64) -> u32 {
    let mut q = z_quantum_mm.unsigned_abs().max(1);
    let mut d = 3;
    while d > 0 && q.is_multiple_of(10) {
        q /= 10;
        d -= 1;
    }
    d
}

/// A stored height in metres at the resolution of its increment: `102_400 mm, 100 mm -> "102.4 m"`.
pub fn height_m(height_mm: i64, z_quantum_mm: i64) -> String {
    format!("{} m", format_decimal(height_mm, 3, increment_decimals(z_quantum_mm)))
}

/// The stored increment itself: `100 -> "0.1 m"`.
pub fn increment_m(z_quantum_mm: i64) -> String {
    format!("{} m", format_decimal(z_quantum_mm, 3, 0))
}

/// `"102.4 m (stored in 0.1 m increments)"`.
pub fn stored_elevation(height_mm: i64, z_quantum_mm: i64) -> String {
    format!("{} (stored in {} increments)", height_m(height_mm, z_quantum_mm), increment_m(z_quantum_mm))
}

/// Millimetres rounded to `decimals` decimals of a metre (ties away from zero): `102_449, 1 -> "102.4 m"`.
pub fn mm_rounded_m(mm: i64, decimals: u32) -> String {
    let decimals = decimals.min(3);
    let step = 10i64.pow(3 - decimals);
    let rounded = gor_core::geom::mul_div_round(mm, 1, step);
    format!("{} m", format_decimal(rounded, decimals, decimals))
}

/// Micrometres of chainage as kilometres: `"41.500 km"`.
pub fn km(um: i64) -> String {
    format!("{} km", um_as_km(um))
}

/// Microjoules as watt-hours: `"2.0 Wh"`.
pub fn wh(uj: i64) -> String {
    format!("{} Wh", uj_as_wh(uj))
}

/// `part / whole` as a percentage with one decimal, rounded to nearest: `"62.5 %"`.
pub fn percent(part: i64, whole: i64) -> String {
    if whole <= 0 {
        return "\u{2014} %".to_string();
    }
    let per_mille = gor_core::geom::mul_div_round(part, 1_000, whole);
    format!("{} %", format_decimal(per_mille, 1, 1))
}

/// Simulated time since tick 0 as `HH:MM:SS`, with `.mmm` only when the
/// time is not a whole second.
pub fn hms(elapsed_ms: u64) -> String {
    let total_s = elapsed_ms / 1_000;
    let ms = elapsed_ms % 1_000;
    let (h, m, s) = (total_s / 3_600, (total_s / 60) % 60, total_s % 60);
    if ms == 0 { format!("{h:02}:{m:02}:{s:02}") } else { format!("{h:02}:{m:02}:{s:02}.{ms:03}") }
}

/// The first 8 characters of a content hash.
pub fn short_hash(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

/// Yaw in degrees with up to three decimals: `90_000 -> "90.0°"`.
pub fn yaw_deg(yaw_mdeg: i32) -> String {
    format!("{}\u{b0}", format_decimal(i64::from(yaw_mdeg), 3, 1))
}

/// A view-only distance in metres as a scale label: `500.0 -> "500 m"`, `2000.0 -> "2 km"`,
/// `0.5 -> "0.5 m"`.
pub fn scale_label(m: f64) -> String {
    if m >= 1_000.0 {
        let km = m / 1_000.0;
        if (km - km.round()).abs() < 1e-9 { format!("{} km", km.round() as i64) } else { format!("{km} km") }
    } else if (m - m.round()).abs() < 1e-9 {
        format!("{} m", m.round() as i64)
    } else {
        format!("{m} m")
    }
}

/// A view-only coordinate in metres as kilometres with three decimals: `41512.3 -> "41.512"`.
pub fn km_from_m(m: f64) -> String {
    format!("{:.3}", m / 1_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_keep_millimetres() {
        let lines = position_lines(PosMm::new(41_500_000, 600_250, 120_507));
        assert_eq!(lines, ["x 41500.000 m".to_string(), "y 600.250 m".into(), "z 120.507 m".into()]);
        assert_eq!(mm_as_m3(-1), "-0.001");
    }

    #[test]
    fn heights_follow_the_stored_increment() {
        assert_eq!(increment_decimals(100), 1);
        assert_eq!(increment_decimals(1), 3);
        assert_eq!(increment_decimals(1_000), 0);
        assert_eq!(increment_decimals(250), 2);
        assert_eq!(height_m(102_400, 100), "102.4 m");
        assert_eq!(height_m(102_000, 100), "102.0 m");
        assert_eq!(stored_elevation(102_400, 100), "102.4 m (stored in 0.1 m increments)");
        assert_eq!(mm_rounded_m(102_449, 1), "102.4 m");
        assert_eq!(mm_rounded_m(102_450, 1), "102.5 m");
    }

    #[test]
    fn time_energy_and_percent() {
        assert_eq!(hms(1_000), "00:00:01");
        assert_eq!(hms(3_723_000), "01:02:03");
        assert_eq!(hms(1_250), "00:00:01.250");
        assert_eq!(wh(7_200_000_000), "2.0 Wh");
        assert_eq!(percent(1, 8), "12.5 %");
        assert_eq!(percent(200, 200), "100.0 %");
        assert_eq!(km(41_500_000_000), "41.500 km");
        assert_eq!(short_hash("abcdef0123456789"), "abcdef01");
        assert_eq!(scale_label(500.0), "500 m");
        assert_eq!(scale_label(2_000.0), "2 km");
        assert_eq!(scale_label(0.5), "0.5 m");
    }
}

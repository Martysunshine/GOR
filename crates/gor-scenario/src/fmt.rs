//! Small integer-only text helpers shared by the history and the change summary.

use gor_core::units::mm_as_m;

/// `1204 -> "1,204"`.
pub(crate) fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `1 -> ""`, anything else `-> "s"`.
pub(crate) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Millimetres as a signed number of metres: `1500 -> "+1.5"`, `-2000 -> "-2.0"`.
pub(crate) fn signed_m(mm: i64) -> String {
    let text = mm_as_m(mm);
    if mm >= 0 { format!("+{text}") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_are_grouped() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1_000), "1,000");
        assert_eq!(group_thousands(1_204), "1,204");
        assert_eq!(group_thousands(100_000), "100,000");
        assert_eq!(group_thousands(12_345_678), "12,345,678");
    }

    #[test]
    fn signed_metres() {
        assert_eq!(signed_m(1_500), "+1.5");
        assert_eq!(signed_m(-2_000), "-2.0");
        assert_eq!(signed_m(0), "+0.0");
        assert_eq!(signed_m(100), "+0.1");
    }
}

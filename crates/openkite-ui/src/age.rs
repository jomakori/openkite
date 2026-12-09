//! The one place the whole console computes an age. Every surface that shows "how long
//! ago" — the Argo CD grid, the resource tables, the events panel — renders through
//! [`format_age`], so there is exactly one kubectl-style duration format in the codebase
//! instead of three slightly different copies of it.
//!
//! Capped at days (`40s`, `5m`, `3h`, `9d`, `400d`): the frozen design's single `fmtAge`
//! (`docs/reference/opendesign-console/openkite-console.js:24`) never reaches a year unit,
//! and the resource tables (`openkite-web/src/kinds.rs`) already matched that before this
//! module existed.

/// Render an age in seconds the way `kubectl` does: the single largest whole unit, capped
/// at days per the frozen design. `None` or a negative value (clock skew, no creation
/// timestamp, an unparsable one) renders as `-`, matching every other table in the console.
pub fn format_age(age_secs: Option<i64>) -> String {
    match age_secs {
        None => "-".to_string(),
        Some(s) if s < 0 => "-".to_string(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m", s / 60),
        Some(s) if s < 86400 => format!("{}h", s / 3600),
        Some(s) => format!("{}d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_at_every_unit_boundary_and_caps_at_days() {
        let cases: [(i64, &str); 10] = [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (59 * 60, "59m"),
            (3600, "1h"),
            (23 * 3600, "23h"),
            (86_400, "1d"),
            (364 * 86_400, "364d"),
            (365 * 86_400, "365d"),
            (400 * 86_400, "400d"),
        ];
        for (seconds, want) in cases {
            assert_eq!(format_age(Some(seconds)), want, "seconds = {seconds}");
        }
    }

    #[test]
    fn none_and_negative_render_a_dash() {
        assert_eq!(format_age(None), "-");
        assert_eq!(format_age(Some(-5)), "-");
    }
}

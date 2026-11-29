//! Float positions and values as integers, rounded and clamped in one place.

/// `v` rounded and clamped to `0..=max`, e.g. a screen position as a pixel index. NaN gives 0.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=max first")]
pub(crate) const fn round_clamped(v: f64, max: usize) -> usize {
    v.round().clamp(0.0, max as f64) as usize
}

/// `v` rounded down, as a pixel position in a frame; negative values give 0.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "as saturates to 0..=u32::MAX")]
pub(crate) const fn floor_u32(v: f32) -> u32 {
    v.floor() as u32
}

/// `v` rounded to the nearest integer, saturating.
#[expect(clippy::cast_possible_truncation, reason = "as saturates to the i64 range")]
pub(crate) const fn round_i64(v: f64) -> i64 {
    v.round() as i64
}

/// `v` as an f32 for display.
#[expect(clippy::cast_possible_truncation, reason = "display values need no f64 precision")]
pub(crate) const fn to_f32(v: f64) -> f32 {
    v as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_and_clamps() {
        assert_eq!(round_clamped(-3.0, 10), 0);
        assert_eq!(round_clamped(4.6, 10), 5);
        assert_eq!(round_clamped(40.0, 10), 10);
        assert_eq!(round_clamped(f64::NAN, 10), 0);
        assert_eq!(floor_u32(-1.5), 0);
        assert_eq!(floor_u32(2.9), 2);
        assert_eq!(round_i64(-2.5), -3);
    }
}

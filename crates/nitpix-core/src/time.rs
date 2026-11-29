//! Rational timestamps in a source's own time base.

use std::cmp::Ordering;
use std::fmt;

/// A rational number `num / den` with `den > 0`, used for time bases and frame rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rational {
    /// Numerator.
    pub num: i64,
    /// Denominator, always positive.
    pub den: i64,
}

impl Rational {
    /// Returns `None` if `den` is zero. A negative denominator is normalized to a positive one.
    #[must_use]
    pub fn new(num: i64, den: i64) -> Option<Self> {
        match den.cmp(&0) {
            Ordering::Equal => None,
            Ordering::Greater => Some(Self { num, den }),
            Ordering::Less => Some(Self { num: -num, den: -den }),
        }
    }

    /// The value as a float.
    #[must_use]
    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

/// A presentation timestamp: `value` ticks of `time_base` seconds each.
///
/// Equality and hashing compare the raw representation, so the same instant in two
/// different time bases is not `==`. Use [`Timestamp::cmp_time`] to compare instants
/// across sources (R-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Timestamp {
    /// Ticks of `time_base`.
    pub value: i64,
    /// Seconds per tick.
    pub time_base: Rational,
}

impl Timestamp {
    /// `value` ticks of `time_base`.
    #[must_use]
    pub const fn new(value: i64, time_base: Rational) -> Self {
        Self { value, time_base }
    }

    /// Compares the instants exactly, regardless of time base.
    #[must_use]
    pub fn cmp_time(&self, other: &Self) -> Ordering {
        // value * num / den, cross-multiplied in i128 so it never overflows or rounds.
        let lhs = i128::from(self.value) * i128::from(self.time_base.num) * i128::from(other.time_base.den);
        let rhs = i128::from(other.value) * i128::from(other.time_base.num) * i128::from(self.time_base.den);
        lhs.cmp(&rhs)
    }

    /// The instant in seconds.
    #[must_use]
    pub fn as_secs_f64(&self) -> f64 {
        self.value as f64 * self.time_base.as_f64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_rejects_zero_denominator() {
        assert_eq!(Rational::new(1, 0), None);
        assert_eq!(Rational::new(1, -24), Some(Rational { num: -1, den: 24 }));
    }

    #[test]
    fn cmp_time_across_time_bases() {
        let tb24 = Rational::new(1, 24).unwrap();
        let tb30 = Rational::new(1, 30).unwrap();
        let tb90k = Rational::new(1, 90_000).unwrap();
        // Frame 24 at 24 fps and frame 30 at 30 fps are both t = 1 s.
        assert_eq!(Timestamp::new(24, tb24).cmp_time(&Timestamp::new(30, tb30)), Ordering::Equal);
        assert_eq!(Timestamp::new(23, tb24).cmp_time(&Timestamp::new(30, tb30)), Ordering::Less);
        assert_eq!(Timestamp::new(3754, tb90k).cmp_time(&Timestamp::new(1, tb24)), Ordering::Greater);
        assert_eq!(Timestamp::new(3750, tb90k).cmp_time(&Timestamp::new(1, tb24)), Ordering::Equal);
    }

    #[test]
    fn cmp_time_does_not_overflow() {
        let tb = Rational::new(1, 1_000_000_007).unwrap();
        let a = Timestamp::new(i64::MAX, tb);
        let b = Timestamp::new(i64::MAX - 1, tb);
        assert_eq!(a.cmp_time(&b), Ordering::Greater);
    }
}

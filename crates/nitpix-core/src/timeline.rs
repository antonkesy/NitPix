//! The shared timeline: which frame of each source is shown at a time (R-11, R-12, D-14).
//!
//! Time is in seconds from each source's first frame, so sources are aligned at their starts. A
//! per-source frame offset shifts a source along the timeline: +n shows the frame n frames
//! later. Alignment is by timestamp, so sources with different frame rates (24 vs. 30 fps) or
//! variable frame rate stay in sync.

/// Presentation times of one source's frames, plus its offset.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceTiming {
    /// Seconds from the first frame, in presentation order.
    times: Vec<f64>,
    /// Seconds the source is shifted by (positive: later content is shown earlier).
    offset: f64,
    offset_frames: i64,
    frame_duration: f64,
}

/// Times closer than this count as equal, so frame `n` of a 24 fps source is shown at exactly
/// `n / 24` despite rounding.
const EPSILON: f64 = 1e-9;

impl SourceTiming {
    /// `times` in seconds from the first frame, sorted. `frame_duration` converts frame offsets
    /// to time (1 / nominal frame rate).
    #[must_use]
    pub const fn new(times: Vec<f64>, frame_duration: f64) -> Self {
        Self { times, offset: 0.0, offset_frames: 0, frame_duration }
    }

    /// Number of frames.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.times.len()
    }

    /// Whether the source has no frames.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.times.is_empty()
    }

    /// The offset in frames.
    #[must_use]
    pub const fn offset_frames(&self) -> i64 {
        self.offset_frames
    }

    /// Shifts the source by `frames` frames (positive: later content is shown earlier).
    pub fn set_offset_frames(&mut self, frames: i64) {
        self.offset_frames = frames;
        self.offset = frames as f64 * self.frame_duration;
    }

    /// When frame `n` is shown on the timeline.
    #[must_use]
    pub fn time_of(&self, n: usize) -> f64 {
        self.times[n.min(self.times.len() - 1)] - self.offset
    }

    /// The frame shown at timeline time `t`: the last frame starting at or before it. Before
    /// the first frame the first frame is shown; after the end, the last one.
    #[must_use]
    pub fn frame_at(&self, t: f64) -> usize {
        let local = t + self.offset + EPSILON;
        self.times.partition_point(|&s| s <= local).saturating_sub(1)
    }

    /// Timeline time of the end of the source (start of its last frame).
    #[must_use]
    pub fn end(&self) -> f64 {
        self.time_of(self.times.len().saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfr(fps: f64, frames: usize) -> SourceTiming {
        SourceTiming::new((0..frames).map(|n| n as f64 / fps).collect(), 1.0 / fps)
    }

    #[test]
    fn r_12_24_and_30_fps_align_by_timestamp() {
        let (a, b) = (cfr(24.0, 48), cfr(30.0, 60));
        // At t = 1 s both show the frame that starts at 1 s.
        assert_eq!((a.frame_at(1.0), b.frame_at(1.0)), (24, 30));
        // Between frames each shows the last frame that has started.
        let t = 0.1; // 24 fps: frame 2 starts at 0.0833; 30 fps: frame 3 starts at 0.1
        assert_eq!((a.frame_at(t), b.frame_at(t)), (2, 3));
        for step in 0..200 {
            let t = f64::from(step) * 0.0123;
            for s in [&a, &b] {
                let n = s.frame_at(t);
                assert!(s.time_of(n) <= t + EPSILON, "frame {n} starts after {t}");
                if n + 1 < s.len() {
                    assert!(s.time_of(n + 1) > t, "frame {} should be shown at {t}", n + 1);
                }
            }
        }
    }

    #[test]
    fn r_12_frame_offset_shifts_a_source() {
        let mut a = cfr(25.0, 50);
        a.set_offset_frames(5);
        assert_eq!(a.frame_at(0.0), 5);
        assert!((a.time_of(5) - 0.0).abs() < 1e-12);
        a.set_offset_frames(-5);
        assert_eq!(a.frame_at(0.0), 0, "before the source starts, its first frame is shown");
        assert_eq!(a.frame_at(0.2), 0);
        assert_eq!(a.frame_at(0.4), 5);
    }

    #[test]
    fn clamps_to_the_ends() {
        let a = cfr(24.0, 10);
        assert_eq!(a.frame_at(-1.0), 0);
        assert_eq!(a.frame_at(100.0), 9);
        assert!((a.end() - 9.0 / 24.0).abs() < 1e-12);
    }
}

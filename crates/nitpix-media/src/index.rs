//! The frame index (D-19): every frame's timestamp in presentation order, built once per source,
//! so frame numbers, frame count and seeking are exact.

use nitpix_core::{Rational, SourceTiming, Timestamp};

use crate::ffmpeg::demux::PacketInfo;

/// One frame of the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedFrame {
    /// Presentation timestamp in the stream's time base.
    pub pts: i64,
    /// Decode timestamp, when known.
    pub dts: Option<i64>,
    /// Whether the frame is a keyframe.
    pub key: bool,
    /// Size of the packet holding this frame; unknown for decode-built indexes.
    pub packet_size: Option<u32>,
}

/// Every frame's timestamp in presentation order (D-19).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameIndex {
    frames: Vec<IndexedFrame>,
    time_base: Rational,
}

impl FrameIndex {
    /// Builds the index from packets, one frame per packet. Returns `None` if a packet has no
    /// pts (e.g. raw elementary streams); use [`FrameIndex::from_decoded`] then.
    #[must_use]
    pub fn from_packets(packets: &[PacketInfo], time_base: Rational) -> Option<Self> {
        let mut frames = packets
            .iter()
            .filter(|p| !p.discard)
            .map(|p| Some(IndexedFrame { pts: p.pts?, dts: p.dts, key: p.key, packet_size: Some(p.size) }))
            .collect::<Option<Vec<_>>>()?;
        frames.sort_by_key(|f| f.pts);
        frames.dedup_by_key(|f| f.pts);
        Some(Self { frames, time_base })
    }

    /// Builds the index from decoded frames' (timestamp, keyframe) pairs.
    #[must_use]
    pub fn from_decoded(mut decoded: Vec<(i64, bool)>, time_base: Rational) -> Self {
        decoded.sort_by_key(|&(pts, _)| pts);
        decoded.dedup_by_key(|&mut (pts, _)| pts);
        let frames =
            decoded.into_iter().map(|(pts, key)| IndexedFrame { pts, dts: None, key, packet_size: None }).collect();
        Self { frames, time_base }
    }

    /// Number of frames.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether there are no frames.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The stream's time base.
    #[must_use]
    pub const fn time_base(&self) -> Rational {
        self.time_base
    }

    /// Frame `number`.
    #[must_use]
    pub fn get(&self, number: usize) -> Option<&IndexedFrame> {
        self.frames.get(number)
    }

    /// Frame `number`'s presentation timestamp.
    #[must_use]
    pub fn timestamp(&self, number: usize) -> Option<Timestamp> {
        self.get(number).map(|f| Timestamp::new(f.pts, self.time_base))
    }

    /// The frame number of the frame with this pts.
    #[must_use]
    pub fn number_of(&self, pts: i64) -> Option<usize> {
        self.frames.binary_search_by_key(&pts, |f| f.pts).ok()
    }

    /// The frame shown at `pts`: the last frame starting at or before it.
    #[must_use]
    pub fn number_at(&self, pts: i64) -> Option<usize> {
        self.frames.partition_point(|f| f.pts <= pts).checked_sub(1)
    }

    /// Frame times on the shared timeline (R-12): seconds from the first frame. `frame_duration`
    /// converts frame offsets to time.
    #[must_use]
    pub fn timing(&self, frame_duration: f64) -> SourceTiming {
        let first = self.frames.first().map_or(0, |f| f.pts);
        let tb = self.time_base.as_f64();
        SourceTiming::new(self.frames.iter().map(|f| (f.pts - first) as f64 * tb).collect(), frame_duration)
    }

    /// The last keyframe at or before frame `number`, in presentation order. Decoding from it
    /// reaches `number`.
    #[must_use]
    pub fn keyframe_at_or_before(&self, number: usize) -> Option<usize> {
        self.frames.get(..=number)?.iter().rposition(|f| f.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pts: i64, key: bool) -> PacketInfo {
        PacketInfo { pts: Some(pts), dts: None, key, size: 100, discard: false }
    }

    fn tb() -> Rational {
        Rational::new(1, 24).unwrap()
    }

    /// Decode order I P B B P B B with pts 0 3 1 2 6 4 5.
    fn gop() -> FrameIndex {
        let pts_and_key = [(0, true), (3, false), (1, false), (2, false), (6, true), (4, false), (5, false)];
        let packets: Vec<_> = pts_and_key.iter().map(|&(p, k)| packet(p, k)).collect();
        FrameIndex::from_packets(&packets, tb()).unwrap()
    }

    #[test]
    fn r_02_frames_are_in_presentation_order() {
        let index = gop();
        assert_eq!(index.len(), 7);
        assert_eq!((0..7).map(|n| index.get(n).unwrap().pts).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(index.number_of(4), Some(4));
        assert_eq!(index.number_of(7), None);
    }

    #[test]
    fn r_11_keyframe_lookup_for_seeking() {
        let index = gop();
        assert_eq!(index.keyframe_at_or_before(0), Some(0));
        assert_eq!(index.keyframe_at_or_before(5), Some(0));
        assert_eq!(index.keyframe_at_or_before(6), Some(6));
        assert_eq!(index.keyframe_at_or_before(7), None);
    }

    #[test]
    fn r_12_frame_shown_at_a_time() {
        let index = gop();
        assert_eq!(index.number_at(-1), None);
        assert_eq!(index.number_at(0), Some(0));
        assert_eq!(index.number_at(100), Some(6));
    }

    #[test]
    fn packets_without_pts_need_a_decode_index() {
        let mut packets = vec![packet(0, true)];
        packets.push(PacketInfo { pts: None, ..packet(1, false) });
        assert!(FrameIndex::from_packets(&packets, tb()).is_none());

        let index = FrameIndex::from_decoded(vec![(2, false), (0, true), (1, false)], tb());
        assert_eq!(index.len(), 3);
        assert_eq!(index.get(0).unwrap().packet_size, None);
    }

    #[test]
    fn discarded_packets_are_not_frames() {
        let mut packets = vec![packet(-2, true), packet(0, false)];
        packets[0].discard = true;
        let index = FrameIndex::from_packets(&packets, tb()).unwrap();
        assert_eq!(index.len(), 1);
    }
}

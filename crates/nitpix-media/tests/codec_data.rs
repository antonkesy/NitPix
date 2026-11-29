//! Quantizers and motion vectors exported by FFmpeg's software decoders (R-49). FFmpeg offers no
//! dump of the values to compare with (ffprobe names the side data only), so this checks what
//! the H.264 bitstream implies: one QP per macroblock tiling the coded frame, in range; x264's
//! default QP offsets (I < P < B); no vectors in I frames, past references in P frames and
//! future ones in B frames (D-89).

#![expect(clippy::expect_used, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_core::QpScale;
use nitpix_media::{HwDecode, OpenOptions, Source};

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

fn open(name: &str, codec_data: bool) -> Source {
    Source::open(&testdata(name), OpenOptions { hw: HwDecode::Off, codec_data, ..Default::default() }).unwrap()
}

#[test]
fn r_49_h264_qp_and_motion_vectors() {
    let mut source = open("h264_420p8_bframes.mp4", true);
    let (w, h) = (source.info().video.width, source.info().video.height);
    let (mb_cols, mb_rows) = (w.div_ceil(16), h.div_ceil(16));
    let mut qp_by_type: Vec<(char, f64)> = Vec::new();
    let mut seen_future = false;
    for n in 0..source.frame_count().min(24) {
        let frame = source.frame(n).unwrap();
        let kind = frame.meta.picture_type;
        let data = frame.meta.codec_data.as_deref().unwrap_or_else(|| panic!("frame {n}: no codec data"));

        let qp = data.qp.as_ref().expect("H.264 exports QP");
        assert_eq!(qp.scale, QpScale::H264);
        assert_eq!(qp.blocks.len(), (mb_cols * mb_rows) as usize, "frame {n}: one QP per macroblock");
        let mut covered = vec![false; (mb_cols * mb_rows) as usize];
        for b in &qp.blocks {
            assert_eq!((b.w, b.h), (16, 16));
            assert!((0..=51).contains(&b.qp), "frame {n}: QP {}", b.qp);
            let i = (b.y / 16 * mb_cols + b.x / 16) as usize;
            assert!(!covered[i], "frame {n}: macroblock {i} twice");
            covered[i] = true;
        }
        qp_by_type.push((kind, qp.mean()));

        let vectors = data.motion.as_deref().unwrap_or_default();
        match kind {
            'I' => assert!(vectors.is_empty(), "frame {n}: an I frame with motion vectors"),
            'P' => assert!(vectors.iter().all(|v| v.direction < 0), "frame {n}: a P frame referencing the future"),
            _ => seen_future |= vectors.iter().any(|v| v.direction > 0),
        }
        for v in vectors {
            assert!([4, 8, 16].contains(&v.w) && [4, 8, 16].contains(&v.h), "frame {n}: block {}×{}", v.w, v.h);
            let inside = |p: [f32; 2], margin: f32| {
                p[0] >= -margin
                    && p[1] >= -margin
                    && p[0] <= (mb_cols * 16) as f32 + margin
                    && p[1] <= (mb_rows * 16) as f32 + margin
            };
            assert!(inside(v.dst, 0.0), "frame {n}: block centre {:?} outside the frame", v.dst);
            // References may point a little past the edges (unrestricted motion vectors).
            assert!(inside(v.src, 64.0), "frame {n}: source {:?} far outside the frame", v.src);
        }
    }
    assert!(seen_future, "no B frame referenced a later frame");
    let mean = |t: char| {
        let v: Vec<f64> = qp_by_type.iter().filter(|(k, _)| *k == t).map(|(_, q)| *q).collect();
        assert!(!v.is_empty(), "no {t} frames");
        v.iter().sum::<f64>() / v.len() as f64
    };
    let (i, p, b) = (mean('I'), mean('P'), mean('B'));
    assert!(i < p && p < b, "x264's QP offsets: I {i:.1} < P {p:.1} < B {b:.1}");
}

#[test]
fn r_49_no_codec_data_unless_asked_or_supported() {
    assert!(open("h264_420p8_bframes.mp4", false).frame(3).unwrap().meta.codec_data.is_none());
    // FFmpeg's HEVC decoder exports neither.
    assert!(open("hevc_422p10.mkv", true).frame(3).unwrap().meta.codec_data.is_none());
}

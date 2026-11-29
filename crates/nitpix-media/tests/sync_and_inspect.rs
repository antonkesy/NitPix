//! R-12: sources with different frame rates stay aligned by timestamp.
//! R-10: the samples the inspector shows are exactly FFmpeg's decoded values (8 and 10 bit).

#![expect(clippy::expect_used, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_core::{PixelFormat, Sample};
use nitpix_media::{HwDecode, OpenOptions, Source};

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

fn open(name: &str) -> Source {
    Source::open(&testdata(name), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap()
}

#[test]
fn r_12_24_and_30_fps_stay_aligned_while_scrubbing() {
    let (mut a, mut b) = (open("sync_24fps.mp4"), open("sync_30fps.mp4"));
    let ta = a.index().timing(1.0 / 24.0);
    let tb = b.index().timing(1.0 / 30.0);
    // Scrub across the clip in uneven steps, forwards and back.
    let times: Vec<f64> =
        (0..120).map(|i| f64::from(i) * 0.0167).chain((0..60).rev().map(|i| f64::from(i) * 0.031)).collect();
    for t in times {
        let (na, nb) = (ta.frame_at(t), tb.frame_at(t));
        let (fa, fb) = (a.frame(na).unwrap(), b.frame(nb).unwrap());
        // The decoded frames' own timestamps: each is the latest frame that has started by t.
        let (sa, sb) = (fa.meta.pts.as_secs_f64(), fb.meta.pts.as_secs_f64());
        let (start_a, start_b) =
            (a.index().timestamp(0).unwrap().as_secs_f64(), b.index().timestamp(0).unwrap().as_secs_f64());
        assert!(sa - start_a <= t + 1e-9 && sb - start_b <= t + 1e-9, "t={t}: frames start after t");
        assert!(t - (sa - start_a) < 1.0 / 24.0 + 1e-9, "t={t}: 24 fps frame {na} is stale");
        assert!(t - (sb - start_b) < 1.0 / 30.0 + 1e-9, "t={t}: 30 fps frame {nb} is stale");
    }
}

/// FFmpeg's decoded frame 5, planes tightly packed (`<clip>.frame5.raw`).
fn ffmpeg_samples(name: &str, format: PixelFormat, width: u32, height: u32, x: u32, y: u32) -> Vec<u32> {
    let raw = std::fs::read(testdata(&format!("{name}.frame5.raw"))).unwrap();
    let bytes = format.sample_bytes();
    let mut offset = 0;
    let mut out = Vec::new();
    for (i, layout) in format.planes().iter().enumerate() {
        let (pw, ph) = format.plane_size(i, width, height).unwrap();
        let (px, py) = (x >> layout.shift_x, y >> layout.shift_y);
        let at = offset + (py * pw + px) as usize * bytes;
        out.push(if bytes == 2 { u32::from(u16::from_le_bytes([raw[at], raw[at + 1]])) } else { u32::from(raw[at]) });
        offset += (pw * ph) as usize * bytes;
    }
    assert_eq!(offset, raw.len(), "raw dump size");
    out
}

#[test]
fn r_10_inspector_values_match_ffmpeg_decoded_frames() {
    for (name, format) in
        [("h264_420p8_bframes.mp4", PixelFormat::Yuv420P8), ("hevc_420p10_pq.mkv", PixelFormat::Yuv420P10)]
    {
        let mut source = open(name);
        let frame = source.frame(5).unwrap().frame;
        assert_eq!(frame.format, format);
        for y in (0..frame.height).step_by(7) {
            for x in (0..frame.width).step_by(5) {
                let ours: Vec<u32> = frame
                    .samples_at(x, y)
                    .unwrap()
                    .iter()
                    .map(|p| match p.values[0] {
                        Sample::Int(v) => v,
                        Sample::Float(_) => unreachable!(),
                    })
                    .collect();
                assert_eq!(ours, ffmpeg_samples(name, format, frame.width, frame.height, x, y), "{name} ({x}, {y})");
            }
        }
    }
}

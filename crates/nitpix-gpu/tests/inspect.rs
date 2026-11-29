//! R-38 on a 10-bit 4:2:0 PQ frame: the inspector's raw planes, linear RGB and luminance match an
//! independent f64 implementation of BT.2020 NCL and SMPTE ST 2084.
//!
//! The frame is FFmpeg's own decode of `hevc_420p10_pq.mkv` frame 5 (`testdata/*.frame5.raw`),
//! tagged as the file is: BT.2020 primaries and matrix, PQ, limited range.

#![expect(clippy::expect_used, clippy::panic, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_core::{
    ColorInfo, ColorRange, Frame, FrameInfo, FrameStorage, Matrix, PixelFormat, Plane, Primaries, Rational, Sample,
    Timestamp, Transfer,
};
use nitpix_gpu::display::DisplayConversion;
use nitpix_gpu::inspect::inspect;
use nitpix_gpu::view::DisplaySettings;

const W: u32 = 320;
const H: u32 = 180;

fn pq_frame() -> Frame {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    let raw = std::fs::read(PathBuf::from(manifest).join("../../testdata/hevc_420p10_pq.mkv.frame5.raw")).unwrap();
    let (y, rest) = raw.split_at((W * H * 2) as usize);
    let (u, v) = rest.split_at((W / 2 * H / 2 * 2) as usize);
    let color = ColorInfo {
        primaries: Primaries::Bt2020,
        transfer: Transfer::Pq,
        matrix: Matrix::Bt2020Ncl,
        range: ColorRange::Limited,
        ..Default::default()
    };
    let planes = vec![
        Plane::new(y.to_vec(), (W * 2) as usize),
        Plane::new(u.to_vec(), W as usize),
        Plane::new(v.to_vec(), W as usize),
    ];
    let info = FrameInfo { width: W, height: H, format: PixelFormat::Yuv420P10, color };
    Frame::new(Timestamp::new(0, Rational::new(1, 1).unwrap()), info, FrameStorage::Cpu(planes)).unwrap()
}

/// Independent reference: 10-bit limited-range BT.2020 NCL YUV → PQ R'G'B' → cd/m².
fn reference_nits(y: u32, u: u32, v: u32) -> [f64; 3] {
    let (kr, kb) = (0.2627, 0.0593);
    let yn = (f64::from(y) - 64.0) / 876.0;
    let cb = (f64::from(u) - 512.0) / 896.0;
    let cr = (f64::from(v) - 512.0) / 896.0;
    let r = yn + 2.0 * (1.0 - kr) * cr;
    let b = yn + 2.0 * (1.0 - kb) * cb;
    let g = (yn - kr * r - kb * b) / (1.0 - kr - kb);
    [r, g, b].map(|e| {
        // SMPTE ST 2084 EOTF.
        let (m1, m2) = (0.1593017578125, 78.84375);
        let (c1, c2, c3) = (0.8359375, 18.8515625, 18.6875);
        let p = e.clamp(0.0, 1.0).powf(1.0 / m2);
        10000.0 * ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1)
    })
}

fn int(s: Sample) -> u32 {
    match s {
        Sample::Int(v) => v,
        Sample::Float(_) => panic!("integer sample expected"),
    }
}

#[test]
fn r_38_inspector_fields_on_a_pq_frame() {
    let frame = pq_frame();
    let conversion = DisplayConversion::for_frame(frame.format, frame.color);
    assert!(!conversion.transfer_assumed && !conversion.primaries_assumed);
    let settings = DisplaySettings { tone_map_peak: Some(1000.0 / 203.0), ..Default::default() };
    let mut checked = 0;
    for y in (0..H).step_by(11) {
        for x in (0..W).step_by(13) {
            let i = inspect(&frame, conversion, &settings, x, y).unwrap();
            let (yy, u, v) = (int(i.samples[0].values[0]), int(i.samples[1].values[0]), int(i.samples[2].values[0]));
            // Raw planes: the chroma sample used is the co-sited one.
            assert_eq!((i.samples[1].x, i.samples[1].y), (x / 2, y / 2));
            assert!((i.normalized[0][0] - yy as f32 / 1023.0).abs() < 1e-6);
            // Linear RGB relative to 203 cd/m², and luminance in cd/m².
            let nits = reference_nits(yy, u, v);
            for (c, (&got, &nits)) in i.linear.iter().zip(&nits).enumerate() {
                let expected = nits / 203.0;
                let got = f64::from(got);
                assert!(
                    (got - expected).abs() <= 2e-4 * expected.max(1.0),
                    "({x}, {y}) channel {c}: {got} vs {expected}"
                );
            }
            let expected_nits = 0.2627 * nits[0] + 0.6780 * nits[1] + 0.0593 * nits[2];
            assert!(
                (f64::from(i.nits) - expected_nits).abs() <= 2e-3 * expected_nits.max(1.0),
                "({x}, {y}): {} vs {expected_nits} cd/m²",
                i.nits
            );
            checked += 1;
        }
    }
    assert!(checked > 300);
}

#[test]
fn r_38_inspection_does_not_depend_on_frame_or_zoom_state() {
    // A pinned pixel is a position; inspecting it twice (e.g. after stepping back to the same
    // frame) gives the same answer.
    let frame = pq_frame();
    let conversion = DisplayConversion::for_frame(frame.format, frame.color);
    let settings = DisplaySettings::default();
    assert_eq!(inspect(&frame, conversion, &settings, 100, 50), inspect(&frame, conversion, &settings, 100, 50));
}

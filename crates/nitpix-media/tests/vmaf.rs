//! R-19 / N-05: VMAF through the libvmaf filter matches FFmpeg's own run on the metric pairs.

use std::path::PathBuf;

use nitpix_media::{HwDecode, OpenOptions, Source, Vmaf};

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(name)
}

fn open(name: &str) -> Source {
    Source::open(&testdata(name), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap()
}

#[test]
fn r_19_vmaf_matches_ffmpeg_libvmaf() {
    if !nitpix_media::ffmpeg::vmaf::available() {
        eprintln!("the loaded FFmpeg has no libvmaf; skipped");
        return;
    }
    for (reference, distorted) in [
        ("h264_420p8_bframes.mp4", "metric_h264_420p8_crf40.mp4"),
        ("hevc_420p10_pq.mkv", "metric_hevc_420p10_crf36.mkv"),
    ] {
        let (mut r, mut d) = (open(reference), open(distorted));
        let info = r.info().video.clone();
        let first = r.frame(0).unwrap().frame;
        let mut vmaf = Vmaf::new(info.width, info.height, first.format, 2).unwrap();
        for n in 0..r.frame_count() {
            vmaf.push(&d.frame(n).unwrap().frame, &r.frame(n).unwrap().frame).unwrap();
        }
        let scores = vmaf.finish().unwrap();
        let log: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(testdata(&format!("{distorted}.vmaf.json"))).unwrap())
                .unwrap();
        let expected: Vec<f64> =
            log["frames"].as_array().unwrap().iter().map(|f| f["metrics"]["vmaf"].as_f64().unwrap()).collect();
        assert_eq!(scores.frames.len(), expected.len(), "{distorted}");
        let worst = scores.frames.iter().zip(&expected).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        println!("{distorted}: mean VMAF {:.3}, max |ΔVMAF| {worst:.2e}", scores.mean);
        assert!(worst <= 0.1, "{distorted}: VMAF off by {worst}");
    }
}

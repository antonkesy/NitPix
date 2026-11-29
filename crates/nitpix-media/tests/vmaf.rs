//! R-19 / N-05: VMAF through the libvmaf filter matches FFmpeg's own run on the metric pairs.

#![expect(clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_media::{HwDecode, OpenOptions, Source, Vmaf, VmafOptions};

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
        let mut vmaf = Vmaf::new(info.width, info.height, first.format, 2, VmafOptions::default()).unwrap();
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

const PAIRS: [(&str, &str); 3] = [
    ("h264_420p8_bframes.mp4", "metric_h264_420p8_crf40.mp4"),
    ("hevc_420p10_pq.mkv", "metric_hevc_420p10_crf36.mkv"),
    ("h264_444p10.mkv", "metric_h264_444p10_crf40.mkv"),
];

/// `key` of every frame in a libvmaf log in `testdata`.
fn log_values(file: &str, key: &str) -> Vec<f64> {
    let log: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(testdata(file)).unwrap()).unwrap();
    log["frames"].as_array().unwrap().iter().map(|f| f["metrics"][key].as_f64().unwrap()).collect()
}

fn max_difference(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len(), "frame counts differ");
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
}

#[test]
fn r_51_r_52_vmaf_models_and_cambi_match_ffmpeg() {
    use nitpix_media::VmafModel;
    if !nitpix_media::ffmpeg::vmaf::available() {
        eprintln!("the loaded FFmpeg has no libvmaf; skipped");
        return;
    }
    for (reference, distorted) in PAIRS {
        for (model, cambi, suffix) in [(VmafModel::V061Neg, true, "vmaf_neg"), (VmafModel::FourK, false, "vmaf_4k")] {
            let (mut r, mut d) = (open(reference), open(distorted));
            let first = r.frame(0).unwrap().frame;
            let options = VmafOptions { model, cambi };
            let mut vmaf = Vmaf::new(first.width, first.height, first.format, 2, options).unwrap();
            for n in 0..r.frame_count() {
                vmaf.push(&d.frame(n).unwrap().frame, &r.frame(n).unwrap().frame).unwrap();
            }
            let scores = vmaf.finish().unwrap();
            let file = format!("{distorted}.{suffix}.json");
            let worst = max_difference(&scores.frames, &log_values(&file, "vmaf"));
            println!("{file}: mean {:.3}, max |ΔVMAF| {worst:.2e}", scores.mean);
            assert!(worst <= 1e-6, "{file}: VMAF off by {worst}");
            if cambi {
                let worst = max_difference(scores.cambi.as_deref().unwrap(), &log_values(&file, "cambi"));
                assert!(worst <= 1e-6, "{file}: CAMBI off by {worst}");
            } else {
                assert_eq!(scores.cambi, None);
            }
        }
    }
}

#[test]
fn r_51_r_52_xpsnr_matches_ffmpeg() {
    use nitpix_media::Xpsnr;
    if !nitpix_media::ffmpeg::xpsnr::available() {
        eprintln!("the loaded FFmpeg has no xpsnr; skipped");
        return;
    }
    for (reference, distorted) in PAIRS {
        let (mut r, mut d) = (open(reference), open(distorted));
        let first = r.frame(0).unwrap().frame;
        let mut xpsnr = Xpsnr::new(first.width, first.height, first.format).unwrap();
        for n in 0..r.frame_count() {
            xpsnr.push(&d.frame(n).unwrap().frame, &r.frame(n).unwrap().frame).unwrap();
        }
        let frames = xpsnr.finish().unwrap();
        // `lavfi.xpsnr.xpsnr.y=32.805626` lines, three per frame, printed with six decimals.
        let text = std::fs::read_to_string(testdata(&format!("{distorted}.xpsnr.txt"))).unwrap();
        let expected: Vec<f64> = text
            .lines()
            .filter_map(|l| l.strip_prefix("lavfi.xpsnr.xpsnr."))
            .map(|l| l.split_once('=').unwrap().1.parse().unwrap())
            .collect();
        let actual: Vec<f64> = frames.iter().flat_map(|f| f.planes).collect();
        let worst = max_difference(&actual, &expected);
        println!("{distorted}: {} frames, max |ΔXPSNR| {worst:.2e} dB", frames.len());
        assert!(worst <= 1e-6, "{distorted}: XPSNR off by {worst} dB");
    }
}

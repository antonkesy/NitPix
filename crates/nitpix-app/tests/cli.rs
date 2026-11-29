//! `nitpix metrics` (R-53) on the metric pairs: its CSV has FFmpeg's PSNR and XPSNR per frame, the
//! same values the app exports, and bad arguments fail with a usage message.

#![expect(clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;
use std::process::Command;

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(name)
}

/// `metadata=mode=print` lines `key=value` of a reference file, in order.
fn reference(file: &str, key: &str) -> Vec<f64> {
    std::fs::read_to_string(testdata(file))
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.parse().unwrap())
        .collect()
}

#[test]
fn r_53_metrics_without_a_window_match_ffmpeg() {
    let out_dir = std::env::temp_dir().join(format!("nitpix-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&out_dir).unwrap();
    for (reference_clip, distorted) in [
        ("h264_420p8_bframes.mp4", "metric_h264_420p8_crf40.mp4"),
        ("hevc_420p10_pq.mkv", "metric_hevc_420p10_crf36.mkv"),
        ("h264_444p10.mkv", "metric_h264_444p10_crf40.mkv"),
    ] {
        let csv = out_dir.join(format!("{distorted}.csv"));
        let output = Command::new(env!("CARGO_BIN_EXE_nitpix"))
            .args(["metrics", "--software-decode", "--metrics", "psnr,xpsnr", "--out"])
            .arg(&csv)
            .arg(testdata(reference_clip))
            .arg(testdata(distorted))
            .output()
            .unwrap();
        assert!(output.status.success(), "{distorted}: {}", String::from_utf8_lossy(&output.stderr));
        let text = std::fs::read_to_string(&csv).unwrap();
        let mut lines = text.lines();
        let header: Vec<&str> = lines.next().unwrap().split(',').collect();
        let column = |name: &str| header.iter().position(|h| *h == name).unwrap_or_else(|| panic!("no {name}"));
        let rows: Vec<Vec<&str>> = lines.map(|l| l.split(',').collect()).collect();
        let values = |name: &str| -> Vec<f64> { rows.iter().map(|r| r[column(name)].parse().unwrap()).collect() };

        let close = |a: &[f64], b: &[f64], what: &str, tolerance: f64| {
            assert_eq!(a.len(), b.len(), "{distorted} {what}: frame count");
            let worst = a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(worst <= tolerance, "{distorted} {what}: off by {worst}");
        };
        // N-05: FFmpeg's PSNR is within a few 10⁻⁶ dB of the exact value; XPSNR is FFmpeg's own
        // filter, equal up to the six printed decimals.
        close(&values("psnr_Y"), &reference(&format!("{distorted}.psnr.txt"), "lavfi.psnr.psnr.y"), "PSNR Y", 1e-5);
        close(
            &values("xpsnr_y"),
            &reference(&format!("{distorted}.xpsnr.txt"), "lavfi.xpsnr.xpsnr.y"),
            "XPSNR Y",
            1e-6,
        );
    }
    std::fs::remove_dir_all(out_dir).unwrap();
}

#[test]
fn r_53_bad_arguments_fail_with_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_nitpix")).args(["metrics", "only-one.mp4"]).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage: nitpix metrics"));
}

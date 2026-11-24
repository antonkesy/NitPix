//! N-05 for the production path: the GPU metric kernels on decoded frames of the metric pairs
//! match FFmpeg's psnr and ssim filters and libvmaf's float_ms_ssim.

use std::collections::HashMap;
use std::path::PathBuf;

use nitpix_gpu::metrics::MetricKernels;
use nitpix_gpu::{AdapterPreference, GpuContext};
use nitpix_media::{HwDecode, OpenOptions, Source};

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(name)
}

/// `metadata=mode=print` output: one key/value map per frame.
fn printed(name: &str) -> Vec<HashMap<String, f64>> {
    let mut frames: Vec<HashMap<String, f64>> = Vec::new();
    for line in std::fs::read_to_string(testdata(name)).unwrap().lines() {
        if line.starts_with("frame:") {
            frames.push(HashMap::new());
        } else if let Some((k, v)) = line.split_once('=') {
            frames.last_mut().unwrap().insert(k.into(), v.parse().unwrap_or(f64::INFINITY));
        }
    }
    frames
}

#[test]
fn n_05_gpu_metrics_match_ffmpeg() {
    let ctx = GpuContext::new_headless(AdapterPreference::Software)
        .or_else(|_| GpuContext::new_headless(AdapterPreference::HighPerformance))
        .unwrap();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    for (reference, distorted) in [
        ("h264_420p8_bframes.mp4", "metric_h264_420p8_crf40.mp4"),
        ("hevc_420p10_pq.mkv", "metric_hevc_420p10_crf36.mkv"),
    ] {
        let open =
            |n: &str| Source::open(&testdata(n), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
        let (mut r, mut d) = (open(reference), open(distorted));
        let psnr = printed(&format!("{distorted}.psnr.txt"));
        let ssim = printed(&format!("{distorted}.ssim.txt"));
        let vmaf: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(testdata(&format!("{distorted}.vmaf.json"))).unwrap())
                .unwrap();
        // Every 5th frame keeps the test quick on the software adapter.
        for n in (0..r.frame_count()).step_by(5) {
            let rc = nitpix_metrics::components(&r.frame(n).unwrap().frame).unwrap();
            let dc = nitpix_metrics::components(&d.frame(n).unwrap().frame).unwrap();
            let (gr, gd) = (kernels.upload(&rc), kernels.upload(&dc));
            let p = kernels.psnr(&gr, &gd).unwrap();
            assert!((p.psnr_avg() - psnr[n]["lavfi.psnr.psnr_avg"]).abs() <= 0.01, "{distorted} {n}: PSNR");
            let s = kernels.ssim(&gr, &gd).unwrap();
            assert!((s.all() - ssim[n]["lavfi.ssim.All"]).abs() <= 0.001, "{distorted} {n}: SSIM");
            let m = kernels.ms_ssim(&gr, &gd).unwrap();
            let expected = vmaf["frames"][n]["metrics"]["float_ms_ssim"].as_f64().unwrap();
            assert!((m - expected).abs() <= 0.001, "{distorted} {n}: MS-SSIM {m} vs {expected}");
        }
    }
}

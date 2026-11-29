//! M3a: frames decoded with VAAPI and imported into wgpu as DMA-BUFs (zero-copy) give exactly
//! the same textures as the copy path, and nothing is downloaded to the CPU.
//!
//! [HW]: needs VAAPI and a Vulkan device with DMA-BUF import. Runs with
//! `NITPIX_EXPECT_HW_DECODE=1`; otherwise it only checks that zero-copy degrades cleanly.

#![expect(clippy::expect_used, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;

use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::interop::supports_dmabuf;
use nitpix_gpu::{AdapterPreference, GpuContext, read_rgba16f};
use nitpix_media::{HwApi, HwDecode, OpenOptions, Source, downloaded_bytes};

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

fn open(name: &str, zero_copy: bool) -> Source {
    Source::open(&testdata(name), OpenOptions { hw: HwDecode::Auto, zero_copy, ..Default::default() }).unwrap()
}

/// Without hardware decoding (or without VAAPI) a zero-copy request falls back to the copy path:
/// the same CPU frames as a plain open. Software decoding never touches the download counter.
#[test]
fn m3a_zero_copy_request_without_hw_decode_gives_cpu_frames() {
    let options = |zero_copy| OpenOptions { hw: HwDecode::Off, zero_copy, ..Default::default() };
    let path = testdata("h264_420p8_bframes.mp4");
    let mut requested = Source::open(&path, options(true)).unwrap();
    let mut plain = Source::open(&path, options(false)).unwrap();
    for n in [0, 5, 17] {
        let (a, b) = (requested.frame(n).unwrap().frame, plain.frame(n).unwrap().frame);
        assert!(a.cpu_planes().is_some(), "frame {n}: expected CPU planes");
        assert_eq!(a.cpu_planes(), b.cpu_planes(), "frame {n}");
    }
}

/// The only hardware-decoding test in this binary, so the global download counter only sees its
/// decoding.
#[test]
fn m3a_zero_copy_matches_copy_path_without_downloads() {
    let expect_hw = std::env::var_os("NITPIX_EXPECT_HW_DECODE").is_some_and(|v| v == "1");
    let ctx = GpuContext::new_headless(AdapterPreference::HighPerformance).expect("a GPU");
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    if !supports_dmabuf(&ctx.device) {
        assert!(!expect_hw, "the GPU device can't import DMA-BUFs: {}", ctx.adapter_summary());
        return;
    }
    for name in ["h264_420p8_bframes.mp4", "hevc_420p10_pq.mkv"] {
        let mut zero_copy = open(name, true);
        if zero_copy.info().video.decoder.hw != Some(HwApi::Vaapi) {
            assert!(!expect_hw, "{name}: VAAPI is not decoding");
            return;
        }
        let mut copy = open(name, false);
        let before = downloaded_bytes();
        let mut zero_copy_textures = Vec::new();
        for n in 0..zero_copy.frame_count() {
            let frame = zero_copy.frame(n).unwrap().frame;
            assert!(frame.cpu_planes().is_none(), "{name} frame {n}: expected a GPU frame");
            let t = converter.convert(&frame, frame.color).expect("zero-copy import");
            zero_copy_textures.push((read_rgba16f(&ctx, &t.working).unwrap(), read_rgba16f(&ctx, &t.codes).unwrap()));
        }
        assert_eq!(downloaded_bytes(), before, "{name}: zero-copy decoding downloaded frames");
        for (n, (working, codes)) in zero_copy_textures.iter().enumerate() {
            let frame = copy.frame(n).unwrap().frame;
            assert!(frame.cpu_planes().is_some(), "{name} frame {n}: copy path should download");
            let t = converter.convert(&frame, frame.color).unwrap();
            assert_eq!(&read_rgba16f(&ctx, &t.codes).unwrap(), codes, "{name} frame {n}: code values differ");
            assert_eq!(&read_rgba16f(&ctx, &t.working).unwrap(), working, "{name} frame {n}: linear light differs");
        }
        println!("{name}: {} frames identical, 0 bytes downloaded by zero-copy", zero_copy_textures.len());
    }
}

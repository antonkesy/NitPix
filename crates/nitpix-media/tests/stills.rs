//! R-01: still images load at native bit depth with alpha, matching FFmpeg's decode of the same
//! file byte for byte, and work as one-frame sources next to video.

#![expect(clippy::expect_used, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nitpix_core::{ColorRange, Frame, PixelFormat};
use nitpix_media::{Command, Event, HwDecode, OpenOptions, Source, SourceWorker, Still};

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

/// FFmpeg's decode of `name` (`<name>.raw`, written by `cargo xtask gen-testdata`).
fn reference(name: &str) -> Vec<u8> {
    std::fs::read(testdata(&format!("{name}.raw"))).unwrap()
}

fn plane_bytes(frame: &Frame) -> Vec<u8> {
    frame.cpu_planes().unwrap().iter().flat_map(|p| p.data().to_vec()).collect()
}

#[test]
fn r_01_png_tiff_at_native_bit_depth_with_alpha() {
    for (name, format) in [
        ("png_rgba8.png", PixelFormat::Rgba8),
        ("png_rgba16.png", PixelFormat::Rgba16),
        ("png_gray16.png", PixelFormat::Gray16),
        ("tiff_rgb16.tif", PixelFormat::Rgb16),
    ] {
        let still = Still::open(&testdata(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let frame = still.frame(0).unwrap().frame;
        assert_eq!(frame.format, format, "{name}");
        assert_eq!((frame.width, frame.height), (64, 48), "{name}");
        assert_eq!(frame.color.range, ColorRange::Full, "{name}");
        assert_eq!(plane_bytes(&frame), reference(name), "{name}: samples differ from FFmpeg's decode");
        assert_eq!(still.info().video.bit_depth, Some(format.bit_depth()), "{name}");
    }
}

#[test]
fn r_01_exr_float_with_alpha() {
    let name = "exr_rgba32f.exr";
    let frame = Still::open(&testdata(name)).unwrap().frame(0).unwrap().frame;
    assert_eq!(frame.format, PixelFormat::Rgba32F);
    assert_eq!(frame.color.transfer, nitpix_core::Transfer::Linear);
    // FFmpeg's dump is planar G, B, R, A; ours is interleaved R, G, B, A.
    let raw: Vec<f32> = reference(name).as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let ours: Vec<f32> = plane_bytes(&frame).as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let n = (frame.width * frame.height) as usize;
    for i in 0..n {
        let expected = [raw[2 * n + i], raw[i], raw[n + i], raw[3 * n + i]];
        assert_eq!(&ours[i * 4..i * 4 + 4], &expected, "pixel {i}");
    }
    assert!(ours.chunks(4).any(|p| p[3] < 1.0), "the alpha gradient survived");
}

#[test]
fn r_01_jpeg_and_avif_keep_their_coded_samples() {
    for (name, format, range) in [
        ("jpeg_420.jpg", PixelFormat::Yuv420P8, ColorRange::Full),
        ("avif_420p10.avif", PixelFormat::Yuv420P10, ColorRange::Limited),
    ] {
        let mut source = Source::open(&testdata(name), OpenOptions { hw: HwDecode::Off, ..Default::default() })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(source.frame_count(), 1, "{name}");
        let frame = source.frame(0).unwrap().frame;
        assert_eq!(frame.format, format, "{name}");
        assert_eq!(frame.color.range, range, "{name}");
        assert_eq!(plane_bytes(&frame), reference(name), "{name}: samples differ from FFmpeg's decode");
    }
}

#[test]
fn r_01_a_still_is_a_one_frame_source_next_to_video() {
    let worker = SourceWorker::spawn(testdata("png_rgba16.png"), OpenOptions::default(), None, || {});
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut worker = worker;
    let index = loop {
        if let Some(Event::Opened { index, .. }) = worker.try_recv() {
            break index;
        }
        assert!(Instant::now() < deadline, "no Opened event");
        std::thread::yield_now();
    };
    // On the shared timeline the image's single frame is shown at every time.
    let timing = index.timing(1.0 / 25.0);
    assert_eq!(timing.len(), 1);
    for t in [0.0, 0.5, 2.5, 100.0] {
        assert_eq!(timing.frame_at(t), 0);
    }
    let g = worker.send(Command::Show { number: 0 });
    loop {
        match worker.try_recv() {
            Some(Event::Frame { generation, frame, .. }) if generation == g => {
                assert_eq!(frame.frame.format, PixelFormat::Rgba16);
                break;
            }
            Some(_) | None => {
                assert!(Instant::now() < deadline, "no frame");
                std::thread::yield_now();
            }
        }
    }
}

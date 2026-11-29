//! N-05 for FLIP: the port matches the means NVIDIA's own test expects for its sample images
//! (`src/tests/test.py` at the pinned commit): LDR-FLIP 0.159693, HDR-FLIP 0.283547 at the
//! default 67 PPD, ACES, 14 exposures from −12.5423 to 0.9427.
//!
//! The images are 4 to 11 MB, so they aren't in `testdata/`: `cargo xtask fetch-flip-images`
//! downloads them (checksum-verified) into `.flip/`. Without them the test is skipped.

#![expect(clippy::panic, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::{Path, PathBuf};

use nitpix_core::{PixelFormat, f16_to_f32};
use nitpix_media::Still;
use nitpix_metrics::flip::{self, RgbImage};

fn images() -> Option<PathBuf> {
    let dir = std::env::var_os("NITPIX_FLIP_IMAGES")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.flip"), PathBuf::from);
    dir.join("reference.png").exists().then_some(dir)
}

/// Linear RGB as FLIP's tool reads it: 8-bit sRGB through the sRGB EOTF, EXR as is.
fn load(path: &Path) -> RgbImage {
    // As the app reads stills: PNG and EXR through the image crate (D-59).
    let frame = Still::open(path).unwrap().frame(0).unwrap().frame;
    let plane = &frame.cpu_planes().unwrap()[0];
    let (w, h) = (frame.width as usize, frame.height as usize);
    let srgb = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = plane.row(y).unwrap();
        for x in 0..w {
            px.push(match frame.format {
                PixelFormat::Rgb8 => std::array::from_fn(|c| srgb(f32::from(row[3 * x + c]) / 255.0)),
                PixelFormat::Rgba8 => std::array::from_fn(|c| srgb(f32::from(row[4 * x + c]) / 255.0)),
                PixelFormat::Rgba32F => std::array::from_fn(|c| {
                    f32::from_le_bytes(row[16 * x + 4 * c..16 * x + 4 * c + 4].try_into().unwrap())
                }),
                PixelFormat::Rgba16F => std::array::from_fn(|c| {
                    f16_to_f32(u16::from_le_bytes([row[8 * x + 2 * c], row[8 * x + 2 * c + 1]]))
                }),
                other => panic!("{}: unexpected format {other}", path.display()),
            });
        }
    }
    RgbImage { width: w, height: h, px }
}

#[test]
fn n_05_flip_matches_nvidia_reference_means() {
    let Some(dir) = images() else {
        eprintln!("FLIP sample images not found (cargo xtask fetch-flip-images); skipped");
        return;
    };
    let ldr =
        flip::mean(&flip::ldr(&load(&dir.join("reference.png")), &load(&dir.join("test.png")), flip::default_ppd()));
    println!("LDR-FLIP mean {ldr:.6} (NVIDIA: 0.159693)");
    assert!((ldr - 0.159693).abs() <= 0.001, "LDR-FLIP {ldr}");

    let (map, exposures) =
        flip::hdr(&load(&dir.join("reference.exr")), &load(&dir.join("test.exr")), flip::default_ppd());
    let hdr = flip::mean(&map);
    println!("HDR-FLIP mean {hdr:.6} (NVIDIA: 0.283547), exposures {exposures:?}");
    assert_eq!(exposures.count, 14);
    assert!((exposures.start + 12.5423).abs() < 1e-3 && (exposures.stop - 0.9427).abs() < 1e-3, "{exposures:?}");
    assert!((hdr - 0.283547).abs() <= 0.001, "HDR-FLIP {hdr}");
}

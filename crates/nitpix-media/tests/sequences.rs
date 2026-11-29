//! Image sequences (R-54): a directory or a `%04d` pattern of PNG or EXR files plays as video,
//! each frame exactly the file's samples, at the set frame rate.

#![expect(clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::{Path, PathBuf};

use image::{ImageBuffer, Rgb, Rgba};
use nitpix_core::{PixelFormat, Rational};
use nitpix_media::{Sequence, Still, is_sequence};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nitpix-seq-{name}-{}", std::process::id()));
    // Left over from an earlier run, if anything.
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The samples of an image file as the still loader reads it.
fn bytes(path: &Path) -> Vec<u8> {
    let still = Still::open(path).unwrap().frame(0).unwrap();
    still.frame.cpu_planes().unwrap().iter().flat_map(|p| p.data().to_vec()).collect()
}

#[test]
fn r_54_png16_sequence_is_bit_exact() {
    let dir = temp_dir("png");
    for i in 0..3u16 {
        let image = ImageBuffer::<Rgb<u16>, _>::from_fn(7, 5, |x, y| {
            Rgb([i * 1000 + u16::try_from(x).unwrap(), 40_000 + u16::try_from(y).unwrap(), 65_535 - i])
        });
        image.save(dir.join(format!("shot_{:04}.png", i + 1))).unwrap();
    }
    // Not part of it: another name, another extension.
    std::fs::write(dir.join("notes.txt"), "x").unwrap();

    for path in [dir.clone(), dir.join("shot_%04d.png")] {
        assert!(is_sequence(&path), "{}", path.display());
        let rate = Rational::new(30, 1);
        let sequence = Sequence::open(&path, rate).unwrap();
        assert_eq!(sequence.index().len(), 3);
        assert_eq!(sequence.info().video.avg_frame_rate, rate);
        let timing = sequence.index().timing(1.0 / 30.0);
        assert!((timing.time_of(2) - 2.0 / 30.0).abs() < 1e-9);
        for n in 0..3 {
            let frame = sequence.frame(n).unwrap();
            assert_eq!(frame.meta.number, n);
            assert_eq!(frame.frame.format, PixelFormat::Rgb16);
            let got: Vec<u8> = frame.frame.cpu_planes().unwrap().iter().flat_map(|p| p.data().to_vec()).collect();
            assert_eq!(got, bytes(&dir.join(format!("shot_{:04}.png", n + 1))), "frame {n}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn r_54_exr_sequence_and_size_changes() {
    let dir = temp_dir("exr");
    for i in 0..2 {
        let image = ImageBuffer::<Rgba<f32>, _>::from_fn(6, 4, |x, y| {
            Rgba([i as f32 + 0.25, x as f32 * 3.5, y as f32 / 7.0, 1.0])
        });
        image.save(dir.join(format!("f{i}.exr"))).unwrap();
    }
    let sequence = Sequence::open(&dir.join("f%d.exr"), None).unwrap();
    // 24 fps unless set.
    assert_eq!(sequence.info().video.avg_frame_rate, Rational::new(24, 1));
    let frame = sequence.frame(1).unwrap();
    assert_eq!(frame.frame.format, PixelFormat::Rgba32F);
    let got: Vec<u8> = frame.frame.cpu_planes().unwrap().iter().flat_map(|p| p.data().to_vec()).collect();
    assert_eq!(got, bytes(&dir.join("f1.exr")));

    // A frame of another size is refused when it is reached.
    ImageBuffer::<Rgba<f32>, _>::from_pixel(3, 3, Rgba([0.0; 4])).save(dir.join("f2.exr")).unwrap();
    let sequence = Sequence::open(&dir.join("f%d.exr"), None).unwrap();
    sequence.frame(2).unwrap_err();
    assert!(Sequence::open(&dir.join("g%d.exr"), None).is_err(), "no files");
    std::fs::remove_dir_all(dir).unwrap();
}

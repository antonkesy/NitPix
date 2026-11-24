//! The display shaders against their CPU reference (rule 9), for every pixel format.
//!
//! Frames are filled with pseudo-random code values, so every part of the value range and every
//! chroma position is exercised. The CPU reference rounds to nearest; GPUs may round the last bit
//! differently when storing to RGBA8, so the allowed error is 1.

use std::sync::OnceLock;

use nitpix_core::{
    ColorInfo, ColorRange, Frame, FrameInfo, FrameStorage, Matrix, PixelFormat, Plane, Rational, Timestamp,
};
use nitpix_gpu::display::{DisplayConverter, reference};
use nitpix_gpu::{AdapterPreference, GpuContext, read_rgba8};

const MAX_ABS_ERROR: u8 = 1;

/// One context for all tests in this process: creating a Vulkan instance while another thread
/// destroys one crashes inside the system Vulkan loader (D-46).
fn context() -> &'static GpuContext {
    static CONTEXT: OnceLock<GpuContext> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        GpuContext::new_headless(AdapterPreference::Software)
            .or_else(|e| {
                if std::env::var_os("NITPIX_REQUIRE_SOFTWARE_ADAPTER").is_some_and(|v| v == "1") {
                    Err(e)
                } else {
                    GpuContext::new_headless(AdapterPreference::HighPerformance)
                }
            })
            .expect("a GPU adapter")
    })
}

/// xorshift, so the test needs no RNG crate and is reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// A frame of random samples valid for `format`: within its bit depth, MSB-aligned for P010,
/// halfs and floats in [-0.25, 1.25] to exercise clamping.
fn random_frame(format: PixelFormat, width: u32, height: u32, color: ColorInfo, rng: &mut Rng) -> Frame {
    let planes = (0..format.planes().len())
        .map(|i| {
            let (w, h) = format.plane_size(i, width, height).unwrap();
            let stride = format.min_stride(i, width).unwrap();
            let samples = (w * h) as usize * usize::from(format.planes()[i].components);
            let mut data = Vec::with_capacity(stride * h as usize);
            for _ in 0..samples {
                let r = rng.next();
                match format {
                    PixelFormat::Rgba32F => data.extend_from_slice(&((r % 1500) as f32 / 1000.0 - 0.25).to_le_bytes()),
                    // Positive halfs from 0 up to 2.0 (0x4000).
                    PixelFormat::Rgba16F => data.extend_from_slice(&((r % 0x4000) as u16).to_le_bytes()),
                    f if f.sample_bytes() == 2 => {
                        let bits = f.bit_depth();
                        let v = (r % (1 << bits)) as u16;
                        let v = if f == PixelFormat::P010 { v << 6 } else { v };
                        data.extend_from_slice(&v.to_le_bytes());
                    }
                    _ => data.push(r as u8),
                }
            }
            Plane::new(data, stride)
        })
        .collect();
    let info = FrameInfo { width, height, format, color };
    Frame::new(Timestamp::new(0, Rational::new(1, 25).unwrap()), info, FrameStorage::Cpu(planes)).unwrap()
}

#[test]
fn r_10_display_shaders_match_cpu_reference() {
    let ctx = context();
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let colors = [
        ColorInfo::default(),
        ColorInfo { matrix: Matrix::Bt601, range: ColorRange::Full, ..Default::default() },
        ColorInfo { matrix: Matrix::Bt2020Ncl, range: ColorRange::Limited, ..Default::default() },
    ];
    for format in PixelFormat::ALL {
        for color in &colors {
            // Odd sizes exercise the rounded-up chroma planes.
            let frame = random_frame(format, 37, 19, *color, &mut rng);
            let gpu = converter.convert(&frame).unwrap();
            let actual = read_rgba8(ctx, &gpu.texture).unwrap();
            let expected = reference::to_rgba8(&frame, &gpu.conversion);
            assert_eq!(actual.len(), expected.len());
            let worst = actual.iter().zip(&expected).map(|(a, e)| a.abs_diff(*e)).max().unwrap();
            assert!(
                worst <= MAX_ABS_ERROR,
                "{format} with {}: max abs error {worst} > {MAX_ABS_ERROR}",
                gpu.conversion.describe()
            );
        }
    }
}

#[test]
fn r_10_known_values() {
    let ctx = context();
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    // 8-bit BT.709 limited: Y=235, U=V=128 is white; Y=16 is black.
    let bt709 = ColorInfo { matrix: Matrix::Bt709, range: ColorRange::Limited, ..Default::default() };
    for (y, expected) in [(235u8, 255u8), (16, 0), (126, 128)] {
        let planes = vec![Plane::new(vec![y; 4], 2), Plane::new(vec![128], 1), Plane::new(vec![128], 1)];
        let info = FrameInfo { width: 2, height: 2, format: PixelFormat::Yuv420P8, color: bt709 };
        let frame =
            Frame::new(Timestamp::new(0, Rational::new(1, 1).unwrap()), info, FrameStorage::Cpu(planes)).unwrap();
        let rgba = read_rgba8(ctx, &converter.convert(&frame).unwrap().texture).unwrap();
        assert_eq!(&rgba[..4], &[expected, expected, expected, 255], "Y={y}");
    }
}

//! `to_working.wgsl` against its CPU reference (rule 9), for every pixel format and several color
//! descriptions, including PQ and HLG (R-15).
//!
//! The GPU writes f16, so values are compared with a relative tolerance of f16 precision plus a
//! little for transcendental functions.
#![expect(clippy::cast_possible_truncation, reason = "random test data is narrowed on purpose")]
#![expect(clippy::unwrap_used, reason = "test helpers fail by panicking")]

mod common;

use common::{Rng, context};
use nitpix_core::{
    ColorInfo, ColorRange, Frame, FrameInfo, FrameStorage, Matrix, PixelFormat, Plane, Primaries, Rational, Timestamp,
    Transfer,
};
use nitpix_gpu::display::{DisplayConverter, reference};
use nitpix_gpu::read_rgba16f;

/// f16 has 11 significant bits; allow 3 units in the last place.
fn close(gpu: f32, cpu: f32) -> bool {
    (gpu - cpu).abs() <= 3.0 * cpu.abs().max(1e-3) / 2048.0 + 1e-5
}

/// A frame of random samples valid for `format`.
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
                    PixelFormat::Rgba16F => data.extend_from_slice(&((r % 0x4000) as u16).to_le_bytes()),
                    f if f.sample_bytes() == 2 => {
                        let v = (r % (1 << f.bit_depth())) as u16;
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
fn r_15_working_space_matches_cpu_reference() {
    let ctx = context();
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let colors = [
        ColorInfo::default(),
        ColorInfo {
            matrix: Matrix::Bt601,
            range: ColorRange::Full,
            primaries: Primaries::Bt601_525,
            ..Default::default()
        },
        ColorInfo {
            matrix: Matrix::Bt2020Ncl,
            range: ColorRange::Limited,
            primaries: Primaries::Bt2020,
            transfer: Transfer::Pq,
            ..Default::default()
        },
        ColorInfo {
            matrix: Matrix::Bt2020Ncl,
            primaries: Primaries::Bt2020,
            transfer: Transfer::Hlg,
            ..Default::default()
        },
        ColorInfo { primaries: Primaries::DisplayP3, transfer: Transfer::Srgb, ..Default::default() },
    ];
    for format in PixelFormat::ALL {
        for color in &colors {
            let frame = random_frame(format, 37, 19, *color, &mut rng);
            let gpu = converter.convert(&frame, *color).unwrap();
            let working = read_rgba16f(ctx, &gpu.working).unwrap();
            let codes = read_rgba16f(ctx, &gpu.codes).unwrap();
            for y in 0..frame.height as usize {
                for x in 0..frame.width as usize {
                    let cpu = reference::pixel(&frame, gpu.conversion, x, y).unwrap();
                    let i = y * frame.width as usize + x;
                    let what = format!("{format} {} at ({x}, {y})", gpu.conversion.describe());
                    for c in 0..3 {
                        assert!(
                            close(working[i][c], cpu.working[c]),
                            "{what}: working {:?} vs {:?}",
                            working[i],
                            cpu.working
                        );
                        assert!(close(codes[i][c], cpu.codes[c]), "{what}: codes {:?} vs {:?}", codes[i], cpu.codes);
                    }
                    assert!(close(working[i][3], cpu.alpha), "{what}: alpha");
                }
            }
        }
    }
}

#[test]
fn r_15_known_values() {
    let ctx = context();
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    let frame_of = |y: u16, color: ColorInfo| {
        let planes = vec![
            Plane::new([y; 4].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(), 4),
            Plane::new(512u16.to_le_bytes().to_vec(), 2),
            Plane::new(512u16.to_le_bytes().to_vec(), 2),
        ];
        let info = FrameInfo { width: 2, height: 2, format: PixelFormat::Yuv420P10, color };
        Frame::new(Timestamp::new(0, Rational::new(1, 1).unwrap()), info, FrameStorage::Cpu(planes)).unwrap()
    };
    // 10-bit limited-range white (940) in BT.709 SDR is reference white: linear 1.0.
    let sdr = ColorInfo {
        matrix: Matrix::Bt709,
        range: ColorRange::Limited,
        primaries: Primaries::Bt709,
        transfer: Transfer::Bt709,
        ..Default::default()
    };
    let w = read_rgba16f(ctx, &converter.convert(&frame_of(940, sdr), sdr).unwrap().working).unwrap()[0];
    assert!(w.iter().take(3).all(|&v| (v - 1.0).abs() < 2e-3), "{w:?}");
    // PQ 203 cd/m² (code ~0.5807 of full scale, limited 64 + 0.5807 * 876 ≈ 573) is relative 1.0.
    let pq = ColorInfo {
        matrix: Matrix::Bt2020Ncl,
        range: ColorRange::Limited,
        primaries: Primaries::Bt2020,
        transfer: Transfer::Pq,
        ..Default::default()
    };
    let w = read_rgba16f(ctx, &converter.convert(&frame_of(573, pq), pq).unwrap().working).unwrap()[0];
    assert!(w.iter().take(3).all(|&v| (v - 1.0).abs() < 0.01), "{w:?}");
}

/// Output textures are pooled (M3a): a converted frame that is still held keeps its pixels while
/// later frames are converted, and frames converted into reused textures are still correct.
#[test]
fn m3a_pooled_outputs_are_not_reused_while_held() {
    let ctx = context();
    let converter = DisplayConverter::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let frames: Vec<Frame> =
        std::iter::repeat_with(|| random_frame(PixelFormat::Yuv420P8, 33, 17, ColorInfo::default(), &mut rng))
            .take(8)
            .collect();
    let expected: Vec<Vec<[f32; 4]>> =
        frames.iter().map(|f| read_rgba16f(ctx, &converter.convert(f, f.color).unwrap().codes).unwrap()).collect();
    let held = converter.convert(&frames[0], frames[0].color).unwrap();
    for (frame, expected) in frames.iter().zip(&expected).skip(1) {
        // Each converted frame is dropped right away, so its textures go back to the pool.
        let t = converter.convert(frame, frame.color).unwrap();
        assert_eq!(&read_rgba16f(ctx, &t.codes).unwrap(), expected);
    }
    assert_eq!(read_rgba16f(ctx, &held.codes).unwrap(), expected[0], "a held frame was overwritten");
}

//! Scope kernels against their CPU reference (rule 9, R-42, R-45).

mod common;

use common::{Rng, context, f32_to_f16_bits};
use nitpix_core::f16_to_f32;
use nitpix_gpu::scopes::{BINS, Region, ScopeKernels, reference};

const W: u32 = 61;
const H: u32 = 37;

/// Random code values rounded to f16 as the texture stores them, and the texture.
fn codes(rng: &mut Rng) -> (Vec<[f32; 4]>, wgpu::Texture) {
    let ctx = context();
    let values: Vec<[f32; 4]> =
        std::iter::repeat_with(|| {
            std::array::from_fn(|c| {
                if c == 3 { 1.0 } else { f16_to_f32(f32_to_f16_bits((rng.next() % 1024) as f32 / 1023.0)) }
            })
        })
        .take((W * H) as usize)
        .collect();
    let bytes: Vec<u8> = values.iter().flatten().flat_map(|&v| f32_to_f16_bits(v).to_le_bytes()).collect();
    let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("codes"),
        size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    ctx.queue.write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(W * 8), rows_per_image: Some(H) },
        texture.size(),
    );
    (values, texture)
}

#[test]
fn r_42_r_45_scopes_match_cpu_reference() {
    let ctx = context();
    let kernels = ScopeKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x5c09_e500_0000_0001);
    let (values, texture) = codes(&mut rng);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    for region in [Region::full(W, H), Region { x0: 5, y0: 3, x1: 50, y1: 30 }] {
        for yuv in [true, false] {
            let gpu = kernels.compute(&view, region, yuv).wait(&ctx.device);
            let cpu = reference::compute(&values, W, region, yuv);
            assert_eq!(gpu.histogram, cpu.histogram, "histogram {region:?}");
            assert_eq!(gpu.waveform, cpu.waveform, "waveform {region:?}");
            assert_eq!(gpu.pixels, cpu.pixels);
            // Cb/Cr of RGB is computed, so a value right on a bin edge may land in the next bin.
            let moved: u32 = gpu.vectorscope.iter().zip(&cpu.vectorscope).map(|(a, b)| a.abs_diff(*b)).sum();
            assert_eq!(gpu.vectorscope.iter().sum::<u32>(), cpu.vectorscope.iter().sum::<u32>());
            assert!(moved <= if yuv { 0 } else { 4 }, "vectorscope differs by {moved} (yuv {yuv})");
            for (g, c) in gpu.stats.iter().zip(&cpu.stats) {
                assert!((g.mean - c.mean).abs() < 1e-5 && (g.std_dev - c.std_dev).abs() < 1e-4, "{g:?} vs {c:?}");
                assert_eq!((g.min, g.max), (c.min, c.max));
            }
        }
    }
}

#[test]
fn r_42_error_histogram_matches_cpu_reference() {
    let ctx = context();
    let kernels = ScopeKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(77);
    let ((a, ta), (b, tb)) = (codes(&mut rng), codes(&mut rng));
    let (va, vb) = (
        ta.create_view(&wgpu::TextureViewDescriptor::default()),
        tb.create_view(&wgpu::TextureViewDescriptor::default()),
    );
    let region = Region::full(W, H);
    let gpu = kernels.error_histogram(&va, &vb, region, 1023.0).wait(&ctx.device);
    assert_eq!(gpu, reference::error_histogram(&a, &b, W, region, 1023.0));
    assert_eq!(gpu.len(), BINS);
}

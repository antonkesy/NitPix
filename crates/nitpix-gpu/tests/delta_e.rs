//! The ΔE kernel against its CPU reference (rule 9, R-51): CIEDE2000 on SDR-range working values
//! (with colors outside BT.709 and above white, which the display path clamps) and ΔE ITP on HDR
//! light up to 50× reference white.

mod common;

use common::{Rng, context, f32_to_f16_bits};
use nitpix_core::f16_to_f32;
use nitpix_gpu::delta_e::DeltaEKernels;
use nitpix_metrics::delta_e::{DeltaEKind, mean_delta_e};

/// A working texture (`Rgba16Float`) of random values up to `max`, and the values as stored.
fn texture(rng: &mut Rng, w: u32, h: u32, max: f32) -> (wgpu::Texture, Vec<[f32; 3]>) {
    let ctx = context();
    let mut random = || f16_to_f32(f32_to_f16_bits((rng.next() % 10_000) as f32 / 10_000.0 * max));
    let values: Vec<[f32; 3]> =
        std::iter::repeat_with(|| [random(), random(), random()]).take((w * h) as usize).collect();
    let bytes: Vec<u8> =
        values.iter().flat_map(|v| [v[0], v[1], v[2], 1.0]).flat_map(|v| f32_to_f16_bits(v).to_le_bytes()).collect();
    let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("working"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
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
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
        texture.size(),
    );
    (texture, values)
}

#[test]
fn r_51_gpu_delta_e_matches_cpu_reference() {
    let ctx = context();
    let kernels = DeltaEKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0xde17_a0e0_0051);
    for (kind, max, (w, h)) in [(DeltaEKind::Ciede2000, 1.3, (61, 37)), (DeltaEKind::Itp, 50.0, (45, 29))] {
        let (ta, a) = texture(&mut rng, w, h, max);
        let (tb, b) = texture(&mut rng, w, h, max);
        let (va, vb) = (
            ta.create_view(&wgpu::TextureViewDescriptor::default()),
            tb.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        let gpu = kernels.mean(&va, &vb, w, h, kind).unwrap();
        let cpu = mean_delta_e(&a, &b, kind);
        println!("{kind:?}: gpu {gpu:.6} cpu {cpu:.6}");
        assert!((gpu - cpu).abs() <= 1e-4 * cpu.max(1.0), "{kind:?}: gpu {gpu} cpu {cpu}");
        assert!(kernels.mean(&va, &va, w, h, kind).unwrap().abs() < 1e-6, "{kind:?}: identical frames");
    }
}

#[test]
fn r_51_gpu_delta_e_of_similar_frames() {
    // An encode-like pair: the same values with 1 % noise, so most differences are small.
    let ctx = context();
    let kernels = DeltaEKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0xde17_a0e0_0052);
    let (w, h) = (53, 31);
    for (kind, max) in [(DeltaEKind::Ciede2000, 1.0), (DeltaEKind::Itp, 10.0)] {
        let (ta, a) = texture(&mut rng, w, h, max);
        let noisy: Vec<f32> = a.iter().flatten().map(|v| v * (0.99 + (rng.next() % 2000) as f32 / 100_000.0)).collect();
        let bytes: Vec<u8> = noisy
            .chunks(3)
            .flat_map(|c| [c[0], c[1], c[2], 1.0])
            .flat_map(|v| f32_to_f16_bits(v).to_le_bytes())
            .collect();
        let tb = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("noisy"),
            size: ta.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        ctx.queue.write_texture(
            tb.as_image_copy(),
            &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
            tb.size(),
        );
        let b: Vec<[f32; 3]> = noisy.chunks(3).map(|c| [0, 1, 2].map(|k| f16_to_f32(f32_to_f16_bits(c[k])))).collect();
        let gpu = kernels
            .mean(
                &ta.create_view(&wgpu::TextureViewDescriptor::default()),
                &tb.create_view(&wgpu::TextureViewDescriptor::default()),
                w,
                h,
                kind,
            )
            .unwrap();
        let cpu = mean_delta_e(&a, &b, kind);
        println!("{kind:?} similar: gpu {gpu:.6} cpu {cpu:.6}");
        // PQ's exponent (78.84) magnifies the drivers' f32 `pow` error: up to 0.12 % seen on
        // lavapipe for ITP, a fraction of a just-noticeable difference.
        let tolerance = if kind == DeltaEKind::Itp { 5e-3 } else { 2e-3 };
        assert!((gpu - cpu).abs() <= tolerance * cpu.max(0.1), "{kind:?}: gpu {gpu} cpu {cpu}");
    }
}

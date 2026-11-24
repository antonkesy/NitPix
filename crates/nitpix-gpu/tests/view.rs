//! The view shader against its CPU reference (rule 9): nearest above 1×, area filter below 1×,
//! pixel grid, split clipping, alpha, channels, exposure and tone mapping, difference views
//! (R-01, R-06, R-08, R-09, R-14, R-15, R-17, D-07).

mod common;

use common::{Rng, context, f32_to_f16_bits};
use nitpix_core::f16_to_f32;
use nitpix_gpu::read_rgba8;
use nitpix_gpu::view::reference::{Textures, shade};
use nitpix_gpu::view::{Channel, DiffMode, Difference, DisplaySettings, HalfPlane, ViewLayer, ViewRenderer};

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const CLEAR: [u8; 4] = [7, 11, 13, 255];
const MAX_ABS_ERROR: u8 = 1;
const SIZE: [u32; 2] = [23, 17];

/// A source: random working (linear, up to `max` with random alpha if asked) and code values,
/// rounded to f16 as the GPU stores them.
struct Source {
    working: wgpu::Texture,
    codes: wgpu::Texture,
    working_values: Vec<[f32; 4]>,
    code_values: Vec<[f32; 4]>,
}

fn source(max: f32, random_alpha: bool) -> Source {
    let ctx = context();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let n = (SIZE[0] * SIZE[1]) as usize;
    let mut random = |scale: f32| f16_to_f32(f32_to_f16_bits((rng.next() % 10_000) as f32 / 10_000.0 * scale));
    let working_values: Vec<[f32; 4]> =
        (0..n).map(|_| [random(max), random(max), random(max), if random_alpha { random(1.0) } else { 1.0 }]).collect();
    let code_values: Vec<[f32; 4]> = (0..n).map(|_| [random(1.0), random(1.0), random(1.0), 1.0]).collect();
    let upload = |values: &[[f32; 4]]| {
        let bytes: Vec<u8> = values.iter().flatten().flat_map(|&v| f32_to_f16_bits(v).to_le_bytes()).collect();
        let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("source"),
            size: wgpu::Extent3d { width: SIZE[0], height: SIZE[1], depth_or_array_layers: 1 },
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
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE[0] * 8), rows_per_image: Some(SIZE[1]) },
            texture.size(),
        );
        texture
    };
    Source { working: upload(&working_values), codes: upload(&code_values), working_values, code_values }
}

/// Renders `layers` into a `width` × `height` target cleared to `CLEAR`.
fn render(source: &Source, other: Option<&Source>, layers: &[ViewLayer], width: u32, height: u32) -> Vec<u8> {
    let ctx = context();
    let renderer = ViewRenderer::new(&ctx.device, TARGET);
    let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let (working, codes) =
        (source.working.create_view(&Default::default()), source.codes.create_view(&Default::default()));
    let other = other.map(|o| (o.working.create_view(&Default::default()), o.codes.create_view(&Default::default())));
    let prepared: Vec<_> = layers
        .iter()
        .map(|l| renderer.prepare(&ctx.device, &working, &codes, other.as_ref().map(|(w, c)| (w, c)), l))
        .collect();
    let mut encoder = ctx.device.create_command_encoder(&Default::default());
    {
        let clear = wgpu::Color {
            r: f64::from(CLEAR[0]) / 255.0,
            g: f64::from(CLEAR[1]) / 255.0,
            b: f64::from(CLEAR[2]) / 255.0,
            a: 1.0,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("view test"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        for layer in &prepared {
            renderer.draw(&mut pass, layer);
        }
    }
    ctx.queue.submit([encoder.finish()]);
    read_rgba8(ctx, &target).unwrap()
}

fn check(name: &str, layers: &[ViewLayer], source: &Source) {
    check_pair(name, layers, source, None);
}

fn check_pair(name: &str, layers: &[ViewLayer], source: &Source, other: Option<&Source>) {
    let (w, h) = (64, 48);
    let actual = render(source, other, layers, w, h);
    let textures = Textures { working: &source.working_values, codes: &source.code_values };
    let other_textures = other.map(|o| Textures { working: &o.working_values, codes: &o.code_values });
    let mut expected = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let pos = [x as f32 + 0.5, y as f32 + 0.5];
            // Later layers draw over earlier ones, as in the render pass.
            match layers.iter().rev().find_map(|l| shade(&textures, other_textures.as_ref(), l, pos, false)) {
                Some(c) => expected.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)),
                None => expected.extend(CLEAR),
            }
        }
    }
    let worst = actual.iter().zip(&expected).map(|(a, e)| a.abs_diff(*e)).max().unwrap();
    assert!(worst <= MAX_ABS_ERROR, "{name}: max abs error {worst}");
}

fn layer(scale: f32, offset: [f32; 2]) -> ViewLayer {
    ViewLayer {
        scale,
        offset,
        src_size: SIZE,
        clip: None,
        grid: false,
        display: DisplaySettings::default(),
        difference: None,
    }
}

#[test]
fn r_08_nearest_when_magnified() {
    let s = source(1.0, false);
    check("4x", &[layer(0.25, [0.37, -2.21])], &s);
    check("1x", &[layer(1.0, [-10.4, -5.3])], &s);
}

#[test]
fn d_07_area_filter_when_minified() {
    let s = source(1.0, false);
    check("1/2.7x", &[layer(2.7, [0.13, 0.29])], &s);
    check("1/16x", &[layer(16.0, [-100.3, -50.7])], &s);
}

#[test]
fn r_09_pixel_grid() {
    let mut l = layer(0.1, [0.37, 0.41]);
    l.grid = true;
    check("10x grid", &[l], &source(1.0, false));
}

#[test]
fn r_06_split_clips_each_side() {
    let mut left = layer(0.5, [0.37, 0.41]);
    let mut right = layer(0.25, [0.13, 0.29]);
    left.clip = Some(HalfPlane { normal: [-0.6, -0.8], d: -40.0 });
    right.clip = Some(HalfPlane { normal: [0.6, 0.8], d: 40.0 });
    check("diagonal split", &[left, right], &source(1.0, false));
}

#[test]
fn r_01_alpha_over_checkerboard() {
    let s = source(1.0, true);
    check("alpha 4x", &[layer(0.25, [0.37, -2.21])], &s);
    check("alpha 1/2.7x", &[layer(2.7, [0.13, 0.29])], &s);
}

#[test]
fn r_14_channels() {
    let s = source(1.0, true);
    for channel in Channel::ALL {
        let mut l = layer(0.5, [0.37, 0.41]);
        l.display.channel = channel;
        check(channel.label(), &[l], &s);
    }
}

#[test]
fn r_15_exposure_and_tone_mapping_of_hdr_values() {
    // Linear values up to 10× reference white, as PQ content produces.
    let s = source(10.0, false);
    for (ev, peak) in [(0.0, None), (0.0, Some(4.93)), (-2.0, Some(4.93)), (1.5, None)] {
        let mut l = layer(0.5, [0.37, 0.41]);
        l.display = DisplaySettings { exposure_ev: ev, tone_map_peak: peak, ..Default::default() };
        check(&format!("ev {ev} peak {peak:?}"), &[l], &s);
    }
}

#[test]
fn r_17_difference_views() {
    // The same random values, 2 % brighter: small differences that amplification makes visible.
    let (a, b) = (source(1.0, false), source(1.02, false));
    for (mode, amplify) in [(DiffMode::Color, 1.0), (DiffMode::Color, 16.0), (DiffMode::Heatmap, 64.0)] {
        for scale in [0.25, 1.0, 2.7] {
            let mut l = layer(scale, [0.37, 0.41]);
            l.difference = Some(Difference { mode, amplify });
            check_pair(&format!("{mode:?} ×{amplify} scale {scale}"), &[l], &a, Some(&b));
        }
    }
}

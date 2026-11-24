//! The view shader against its CPU reference (rule 9): nearest above 1×, area filter below 1×,
//! pixel grid and split clipping (R-06, R-08, R-09, D-07).

use std::sync::OnceLock;

use nitpix_gpu::view::{HalfPlane, ViewLayer, ViewRenderer, reference};
use nitpix_gpu::{AdapterPreference, GpuContext, read_rgba8};

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const CLEAR: [u8; 4] = [7, 11, 13, 255];
const MAX_ABS_ERROR: u8 = 1;

/// One context per process (D-46).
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

fn source(width: u32, height: u32) -> (wgpu::Texture, Vec<u8>) {
    source_with_alpha(width, height, false)
}

fn source_with_alpha(width: u32, height: u32, random_alpha: bool) -> (wgpu::Texture, Vec<u8>) {
    let ctx = context();
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let pixels: Vec<u8> = (0..width * height * 4)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            if i % 4 == 3 && !random_alpha { 255 } else { state as u8 }
        })
        .collect();
    let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("source"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    ctx.queue.write_texture(
        texture.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
        texture.size(),
    );
    (texture, pixels)
}

/// Renders `layers` into a `width` × `height` target cleared to `CLEAR`.
fn render(source: &wgpu::Texture, layers: &[ViewLayer], width: u32, height: u32) -> Vec<u8> {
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
    let source_view = source.create_view(&Default::default());
    let prepared: Vec<_> = layers.iter().map(|l| renderer.prepare(&ctx.device, &source_view, l)).collect();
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

fn expected(pixels: &[u8], layers: &[ViewLayer], width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let pos = [x as f32 + 0.5, y as f32 + 0.5];
            // Later layers draw over earlier ones, as in the render pass.
            let color = layers.iter().rev().find_map(|l| reference::shade(pixels, l, pos, false));
            match color {
                Some(c) => out.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)),
                None => out.extend(CLEAR),
            }
        }
    }
    out
}

fn check(name: &str, layers: &[ViewLayer]) {
    check_source(name, layers, source(23, 17));
}

fn check_source(name: &str, layers: &[ViewLayer], (texture, pixels): (wgpu::Texture, Vec<u8>)) {
    let (w, h) = (64, 48);
    let actual = render(&texture, layers, w, h);
    let expected = expected(&pixels, layers, w, h);
    let worst = actual.iter().zip(&expected).map(|(a, e)| a.abs_diff(*e)).max().unwrap();
    assert!(worst <= MAX_ABS_ERROR, "{name}: max abs error {worst}");
}

fn layer(scale: f32, offset: [f32; 2]) -> ViewLayer {
    ViewLayer { scale, offset, src_size: [23, 17], clip: None, grid: false }
}

#[test]
fn r_08_nearest_when_magnified() {
    check("4x", &[layer(0.25, [0.37, -2.21])]);
    check("1x", &[layer(1.0, [-10.4, -5.3])]);
}

#[test]
fn d_07_area_filter_when_minified() {
    check("1/2.7x", &[layer(2.7, [0.13, 0.29])]);
    check("1/16x", &[layer(16.0, [-100.3, -50.7])]);
}

#[test]
fn r_09_pixel_grid() {
    let mut l = layer(0.1, [0.37, 0.41]);
    l.grid = true;
    check("10x grid", &[l]);
}

#[test]
fn r_06_split_clips_each_side() {
    let mut left = layer(0.5, [0.37, 0.41]);
    let mut right = layer(0.25, [0.13, 0.29]);
    // Diagonal through the target, both sides of it.
    left.clip = Some(HalfPlane { normal: [-0.6, -0.8], d: -40.0 });
    right.clip = Some(HalfPlane { normal: [0.6, 0.8], d: 40.0 });
    check("diagonal split", &[left, right]);
}

#[test]
fn r_01_alpha_over_checkerboard() {
    check_source("alpha 4x", &[layer(0.25, [0.37, -2.21])], source_with_alpha(23, 17, true));
    check_source("alpha 1/2.7x", &[layer(2.7, [0.13, 0.29])], source_with_alpha(23, 17, true));
}

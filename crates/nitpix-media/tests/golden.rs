//! Golden images (N-04): decoded frames through the whole display path (decode-side conversion,
//! view shader) rendered headlessly and compared with committed PNGs, within 1 LSB per channel
//! because the path contains transfer-function math (D-30). Also a difference heat map and a FLIP
//! map (R-43, R-44), within `MAP_MAX_ABS_ERROR`: amplification and the colormaps' slopes turn a
//! 1-LSB difference of the display values into a few.
//!
//! `NITPIX_UPDATE_GOLDEN=1 cargo test -p nitpix-media --test golden` rewrites the PNGs.

#![expect(clippy::expect_used, clippy::panic, clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::path::PathBuf;
use std::sync::OnceLock;

use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::display::DisplayTexture;
use nitpix_gpu::flip::FlipKernels;
use nitpix_gpu::maps::MetricMap;
use nitpix_gpu::view::{DiffMode, Difference, DisplaySettings, ViewLayer, ViewRenderer};
use nitpix_gpu::{AdapterPreference, GpuContext, read_rgba8, wgpu};
use nitpix_media::{HwDecode, OpenOptions, Source};

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MAX_ABS_ERROR: u8 = 1;
const MAP_MAX_ABS_ERROR: u8 = 4;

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

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

/// Frame 5 of `clip` through the display path.
fn decode(clip: &str) -> (DisplayTexture, [u32; 2]) {
    let ctx = context();
    let mut source = Source::open(&testdata(clip), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
    let frame = source.frame(5).unwrap().frame;
    let display = DisplayConverter::new(&ctx.device, &ctx.queue).convert(&frame, frame.color).unwrap();
    (display, [frame.width, frame.height])
}

/// Renders frame 5 of `clip` into a `size` target with `scale` source pixels per screen pixel.
fn render(clip: &str, scale: f32, size: [u32; 2], tone_map_peak: Option<f32>) -> Vec<u8> {
    let (display, src_size) = decode(clip);
    let display_settings = DisplaySettings { tone_map_peak, ..Default::default() };
    draw(&display, None, None, layer(scale, src_size, display_settings, None), size)
}

const fn layer(scale: f32, src_size: [u32; 2], display: DisplaySettings, difference: Option<Difference>) -> ViewLayer {
    ViewLayer { scale, offset: [0.0, 0.0], src_size, clip: None, grid: false, display, difference }
}

/// Draws one layer into a `size` target cleared to black.
fn draw(
    display: &DisplayTexture,
    other: Option<&DisplayTexture>,
    map: Option<&MetricMap>,
    layer: ViewLayer,
    size: [u32; 2],
) -> Vec<u8> {
    let ctx = context();
    let renderer = ViewRenderer::new(&ctx.device, TARGET);
    let other = other.map(|o| (&o.working_view, &o.codes_view));
    let prepared = renderer.prepare(&ctx.device, &display.working_view, &display.codes_view, other, map, &layer);
    let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("golden"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("golden"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        renderer.draw(&mut pass, &prepared);
    }
    ctx.queue.submit([encoder.finish()]);
    read_rgba8(ctx, &target).unwrap()
}

fn check(name: &str, size: [u32; 2], pixels: Vec<u8>) {
    check_within(name, size, pixels, MAX_ABS_ERROR);
}

fn check_within(name: &str, size: [u32; 2], pixels: Vec<u8>, max_abs_error: u8) {
    let path = testdata(&format!("golden/{name}.png"));
    if std::env::var_os("NITPIX_UPDATE_GOLDEN").is_some_and(|v| v == "1") {
        image::RgbaImage::from_raw(size[0], size[1], pixels).unwrap().save(&path).unwrap();
        return;
    }
    let golden =
        image::open(&path).unwrap_or_else(|e| panic!("{}: {e} (NITPIX_UPDATE_GOLDEN=1 creates it)", path.display()));
    let golden = golden.to_rgba8();
    assert_eq!(golden.dimensions(), <(u32, u32)>::from(size), "{name}: size");
    let mut worst = 0;
    let mut differing = 0;
    for (a, b) in pixels.iter().zip(golden.as_raw()) {
        let d = a.abs_diff(*b);
        worst = worst.max(d);
        differing += usize::from(d > 0);
    }
    assert!(worst <= max_abs_error, "{name}: max abs error {worst} ({differing} channel values differ)");
}

#[test]
fn n_04_sdr_frame_at_1x() {
    check("h264_frame5_1x", [320, 180], render("h264_420p8_bframes.mp4", 1.0, [320, 180], None));
}

#[test]
fn n_04_sdr_frame_at_4x_nearest() {
    check("h264_frame5_4x", [256, 144], render("h264_420p8_bframes.mp4", 0.25, [256, 144], None));
}

#[test]
fn n_04_pq_frame_tone_mapped() {
    // Mastering peak 1000 cd/m² (the clip's metadata) as relative 1000 / 203.
    check("hevc_pq_frame5_1x", [320, 180], render("hevc_420p10_pq.mkv", 1.0, [320, 180], Some(1000.0 / 203.0)));
}

#[test]
fn n_04_pq_frame_minified() {
    check("hevc_pq_frame5_half", [160, 90], render("hevc_420p10_pq.mkv", 2.0, [160, 90], Some(1000.0 / 203.0)));
}

/// The x264 CRF 40 encode of the SDR clip, against it.
const ENCODED: &str = "metric_h264_420p8_crf40.mp4";

#[test]
fn r_43_heat_map() {
    let ((a, size), (b, _)) = (decode("h264_420p8_bframes.mp4"), decode(ENCODED));
    let difference = Some(Difference { mode: DiffMode::Heatmap, amplify: 4.0 });
    let pixels = draw(&a, Some(&b), None, layer(1.0, size, DisplaySettings::default(), difference), size);
    check_within("h264_frame5_heatmap", size, pixels, MAP_MAX_ABS_ERROR);
}

#[test]
fn r_44_flip_map() {
    let ctx = context();
    let ((a, size), (b, _)) = (decode("h264_420p8_bframes.mp4"), decode(ENCODED));
    let flip = FlipKernels::new(&ctx.device, &ctx.queue);
    let (ra, rb) = (
        flip.rgb_from_working(&a.working_view, size[0], size[1]),
        flip.rgb_from_working(&b.working_view, size[0], size[1]),
    );
    let map = flip.map(&ra, &rb, nitpix_metrics::flip::default_ppd(), None);
    let difference = Some(Difference { mode: DiffMode::FlipMap, amplify: 1.0 });
    let pixels = draw(&a, Some(&b), Some(&map), layer(1.0, size, DisplaySettings::default(), difference), size);
    check_within("h264_frame5_flip_map", size, pixels, MAP_MAX_ABS_ERROR);
}

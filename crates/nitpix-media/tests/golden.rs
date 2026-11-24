//! Golden images (N-04): decoded frames through the whole display path (decode-side conversion,
//! view shader) rendered headlessly and compared with committed PNGs, within 1 LSB per channel
//! because the path contains transfer-function math (D-30).
//!
//! `NITPIX_UPDATE_GOLDEN=1 cargo test -p nitpix-media --test golden` rewrites the PNGs.

use std::path::PathBuf;
use std::sync::OnceLock;

use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::view::{DisplaySettings, ViewLayer, ViewRenderer};
use nitpix_gpu::{AdapterPreference, GpuContext, read_rgba8, wgpu};
use nitpix_media::{HwDecode, OpenOptions, Source};

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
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

fn testdata(name: &str) -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    PathBuf::from(manifest).join("../../testdata").join(name)
}

/// Renders frame 5 of `clip` into a `size` target with `scale` source pixels per screen pixel.
fn render(clip: &str, scale: f32, size: [u32; 2], tone_map_peak: Option<f32>) -> Vec<u8> {
    let ctx = context();
    let mut source = Source::open(&testdata(clip), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
    let frame = source.frame(5).unwrap().frame;
    let display = DisplayConverter::new(&ctx.device, &ctx.queue).convert(&frame, &frame.color).unwrap();
    let renderer = ViewRenderer::new(&ctx.device, TARGET);
    let layer = ViewLayer {
        scale,
        offset: [0.0, 0.0],
        src_size: [frame.width, frame.height],
        clip: None,
        grid: false,
        display: DisplaySettings { tone_map_peak, ..Default::default() },
        difference: None,
    };
    let prepared = renderer.prepare(&ctx.device, &display.working_view, &display.codes_view, None, &layer);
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
    let view = target.create_view(&Default::default());
    let mut encoder = ctx.device.create_command_encoder(&Default::default());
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
    let path = testdata(&format!("golden/{name}.png"));
    if std::env::var_os("NITPIX_UPDATE_GOLDEN").is_some_and(|v| v == "1") {
        image::RgbaImage::from_raw(size[0], size[1], pixels).unwrap().save(&path).unwrap();
        return;
    }
    let golden =
        image::open(&path).unwrap_or_else(|e| panic!("{}: {e} (NITPIX_UPDATE_GOLDEN=1 creates it)", path.display()));
    let golden = golden.to_rgba8();
    assert_eq!(golden.dimensions(), (size[0], size[1]), "{name}: size");
    let mut worst = 0;
    let mut differing = 0;
    for (a, b) in pixels.iter().zip(golden.as_raw()) {
        let d = a.abs_diff(*b);
        worst = worst.max(d);
        differing += usize::from(d > 0);
    }
    assert!(worst <= MAX_ABS_ERROR, "{name}: max abs error {worst} ({differing} channel values differ)");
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

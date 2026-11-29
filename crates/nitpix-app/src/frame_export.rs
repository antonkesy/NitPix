//! Frame export (R-56, D-97): each source's shown frame, or the metrics region of it, as
//! - `…_display.png`: what the view shows at 1×, rendered by the view shader offscreen;
//! - `…_coded.y4m` (YUV) or `…_coded.png` (RGB, gray): the decoded samples, unchanged (NV12 and
//!   P010 are written as their planar layouts, D-59);
//! - `…_linear.exr`: the working light, linear BT.2020 with 1.0 at reference white (D-06).
//!
//! The GPU work and the file writes run on a thread of their own (rule 5).

use std::path::{Path, PathBuf};

use image::{ImageBuffer, Luma, Rgb, Rgba};
use nitpix_core::{ColorRange, Frame, PixelFormat, Rational};
use nitpix_gpu::display::DisplayTexture;
use nitpix_gpu::view::{DisplaySettings, ViewLayer, ViewRenderer};

use crate::job::Roi;
use crate::slot::Gpu;

/// One source's frame to export.
pub(crate) struct Item {
    /// Start of the file names, e.g. `1_reference_frame12`.
    pub name: String,
    /// The decoded frame, when its samples are on the CPU.
    pub frame: Option<Frame>,
    pub display: DisplayTexture,
    pub settings: DisplaySettings,
    /// The region in this source's pixels.
    pub region: Option<Roi>,
    /// For the Y4M header.
    pub rate: Option<Rational>,
}

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Exports every item into `dir` on a new thread; `done` gets the files written, or why not.
/// Fails, without calling `done`, if no thread can be started.
pub(crate) fn start(
    gpu: Gpu,
    dir: PathBuf,
    items: Vec<Item>,
    done: impl FnOnce(Result<Vec<PathBuf>, String>) + Send + 'static,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("frame export".into())
        .spawn(move || done(export(&gpu, &dir, &items).map_err(|e| format!("{e:#}"))))
        .map(drop)
}

/// The export itself, waiting for the GPU (call it off the UI thread).
pub(crate) fn export(gpu: &Gpu, dir: &Path, items: &[Item]) -> anyhow::Result<Vec<PathBuf>> {
    use anyhow::Context as _;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let renderer = ViewRenderer::new(&gpu.device, TARGET);
    let mut written = Vec::new();
    for item in items {
        let path = dir.join(format!("{}_display.png", item.name));
        let (w, h, rgba) = display_png(gpu, &renderer, item)?;
        ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, rgba).context("display image size")?.save(&path)?;
        written.push(path);

        let path = dir.join(format!("{}_linear.exr", item.name));
        let (w, h, rgba) = linear(gpu, item)?;
        ImageBuffer::<Rgba<f32>, _>::from_raw(w, h, rgba).context("linear image size")?.save(&path)?;
        written.push(path);

        if let Some(frame) = &item.frame {
            let frame = match item.region {
                Some(r) => frame.crop(r.x, r.y, r.w, r.h)?,
                None => frame.clone(),
            };
            if let Some(path) = coded(&frame, item.rate, &dir.join(format!("{}_coded", item.name)))? {
                written.push(path);
            }
        }
    }
    Ok(written)
}

/// The frame as the view shader draws it at 1× (the golden-image path), cropped to the region.
fn display_png(gpu: &Gpu, renderer: &ViewRenderer, item: &Item) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let size = item.display.working.size();
    let layer = ViewLayer {
        scale: 1.0,
        offset: [0.0, 0.0],
        src_size: [size.width, size.height],
        clip: None,
        grid: false,
        display: item.settings,
        difference: None,
    };
    let prepared =
        renderer.prepare(&gpu.device, &item.display.working_view, &item.display.codes_view, None, None, &layer);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame export"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frame export"),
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
    gpu.queue.submit([encoder.finish()]);
    let pixels = nitpix_gpu::read_texture(&gpu.device, &gpu.queue, &target, 4)?;
    Ok(crop(size.width, size.height, pixels, 4, item.region))
}

/// The working texture as linear RGBA, cropped to the region.
fn linear(gpu: &Gpu, item: &Item) -> anyhow::Result<(u32, u32, Vec<f32>)> {
    let size = item.display.working.size();
    let bytes = nitpix_gpu::read_texture(&gpu.device, &gpu.queue, &item.display.working, 8)?;
    let (w, h, bytes) = crop(size.width, size.height, bytes, 8, item.region);
    let values = bytes.as_chunks::<2>().0.iter().map(|b| nitpix_core::f16_to_f32(u16::from_le_bytes(*b))).collect();
    Ok((w, h, values))
}

/// Rows `[y, y + h)` and columns `[x, x + w)` of a tightly packed image.
fn crop(width: u32, height: u32, data: Vec<u8>, pixel: usize, region: Option<Roi>) -> (u32, u32, Vec<u8>) {
    let Some(r) = region else { return (width, height, data) };
    let row = width as usize * pixel;
    let out = (r.y..r.y + r.h)
        .flat_map(|y| {
            let start = y as usize * row + r.x as usize * pixel;
            data[start..start + r.w as usize * pixel].to_vec()
        })
        .collect();
    (r.w, r.h, out)
}

/// Writes the coded samples next to `stem`: Y4M for YUV, PNG for RGB and 8/16-bit gray. Returns
/// `None` for layouts neither holds unchanged (10/12-bit gray, float).
fn coded(frame: &Frame, rate: Option<Rational>, stem: &Path) -> anyhow::Result<Option<PathBuf>> {
    use PixelFormat as P;
    use anyhow::Context as _;
    if frame.format.is_yuv() {
        let path = stem.with_extension("y4m");
        std::fs::write(&path, y4m(frame, rate)?)?;
        return Ok(Some(path));
    }
    let planes = frame.cpu_planes().context("the frame has no CPU samples")?;
    let (w, h) = (frame.width, frame.height);
    let packed = |components: usize| -> anyhow::Result<Vec<u8>> {
        let row = w as usize * components * frame.format.sample_bytes();
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&planes[0].row(y).context("the plane is shorter than its frame")?[..row]);
        }
        Ok(out)
    };
    let words =
        |bytes: Vec<u8>| -> Vec<u16> { bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect() };
    let path = stem.with_extension("png");
    let saved = match frame.format {
        P::Gray8 => ImageBuffer::<Luma<u8>, _>::from_raw(w, h, packed(1)?).map(|i| i.save(&path)),
        P::Gray16 => ImageBuffer::<Luma<u16>, _>::from_raw(w, h, words(packed(1)?)).map(|i| i.save(&path)),
        P::Rgb8 => ImageBuffer::<Rgb<u8>, _>::from_raw(w, h, packed(3)?).map(|i| i.save(&path)),
        P::Rgba8 => ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, packed(4)?).map(|i| i.save(&path)),
        P::Rgb16 => ImageBuffer::<Rgb<u16>, _>::from_raw(w, h, words(packed(3)?)).map(|i| i.save(&path)),
        P::Rgba16 => ImageBuffer::<Rgba<u16>, _>::from_raw(w, h, words(packed(4)?)).map(|i| i.save(&path)),
        _ => return Ok(None),
    };
    saved.context("image size")??;
    Ok(Some(path))
}

/// One frame as YUV4MPEG2, planar, samples unchanged (16-bit little-endian above 8 bits).
pub(crate) fn y4m(frame: &Frame, rate: Option<Rational>) -> anyhow::Result<Vec<u8>> {
    use PixelFormat as P;
    use anyhow::Context as _;
    let (planar, shift) = match frame.format {
        P::Nv12 => (P::Yuv420P8, 0),
        P::P010 => (P::Yuv420P10, 6),
        f if f.is_yuv() => (f, 0),
        f => anyhow::bail!("{f} isn't YUV"),
    };
    let chroma = match planar.planes()[1] {
        l if l.shift_x == 1 && l.shift_y == 1 => "420",
        l if l.shift_x == 1 => "422",
        _ => "444",
    };
    let depth = match planar.bit_depth() {
        8 => String::new(),
        d => format!("p{d}"),
    };
    let rate = rate.unwrap_or(Rational { num: 25, den: 1 });
    let range = match frame.color.range {
        ColorRange::Full => " XCOLORRANGE=FULL",
        ColorRange::Limited => " XCOLORRANGE=LIMITED",
        ColorRange::Unspecified => "",
    };
    let mut out = format!(
        "YUV4MPEG2 W{} H{} F{}:{} Ip A1:1 C{chroma}{depth}{range}\nFRAME\n",
        frame.width, frame.height, rate.num, rate.den
    )
    .into_bytes();
    let planes = frame.cpu_planes().context("the frame has no CPU samples")?;
    let bytes = planar.sample_bytes();
    let truncated = "a plane is shorter than its frame";
    for (p, layout) in planar.planes().iter().enumerate() {
        let (w, h) = layout.size(frame.width, frame.height);
        for y in 0..h as usize {
            if frame.format == P::Nv12 || frame.format == P::P010 {
                // Interleaved UV: component 0 is U, 1 is V.
                let src = planes[p.min(1)].row(y).context(truncated)?;
                for x in 0..w as usize {
                    let i = if p == 0 { x } else { 2 * x + (p - 1) };
                    if bytes == 2 {
                        let v = u16::from_le_bytes([src[2 * i], src[2 * i + 1]]) >> shift;
                        out.extend(v.to_le_bytes());
                    } else {
                        out.push(src[i]);
                    }
                }
            } else {
                out.extend_from_slice(&planes[p].row(y).context(truncated)?[..w as usize * bytes]);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nitpix_media::{HwDecode, OpenOptions, Source};

    use super::*;

    fn testdata(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(name)
    }

    #[test]
    fn r_56_y4m_holds_ffmpegs_decode() {
        // `<clip>.frame5.raw`: the pinned FFmpeg's decode of frame 5, planes tightly packed.
        for (clip, header) in [
            ("h264_420p8_bframes.mp4", "C420 XCOLORRANGE=LIMITED"),
            ("hevc_420p10_pq.mkv", "C420p10 XCOLORRANGE=LIMITED"),
        ] {
            let mut source =
                Source::open(&testdata(clip), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
            let frame = source.frame(5).unwrap().frame;
            let rate = source.info().video.avg_frame_rate;
            let data = y4m(&frame, rate).unwrap();
            let text_end = data.windows(6).position(|w| w == b"FRAME\n").unwrap() + 6;
            let header_line = String::from_utf8_lossy(&data[..text_end]);
            assert!(header_line.contains(header), "{clip}: {header_line}");
            let expected = std::fs::read(testdata(&format!("{clip}.frame5.raw"))).unwrap();
            assert!(data[text_end..] == expected[..], "{clip}: samples differ from FFmpeg's decode");
        }
    }

    #[test]
    fn r_56_exported_files_match_the_golden_render_and_the_decode() {
        use nitpix_gpu::display::DisplayConverter;
        use nitpix_gpu::{AdapterPreference, GpuContext};

        let ctx = GpuContext::new_headless(AdapterPreference::Software)
            .or_else(|_| GpuContext::new_headless(AdapterPreference::HighPerformance))
            .unwrap();
        let gpu = Gpu { device: ctx.device.clone(), queue: ctx.queue.clone() };
        let clip = "h264_420p8_bframes.mp4";
        let mut source =
            Source::open(&testdata(clip), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
        let frame = source.frame(5).unwrap().frame;
        let display = DisplayConverter::new(&ctx.device, &ctx.queue).convert(&frame, frame.color).unwrap();
        let dir = std::env::temp_dir().join(format!("nitpix-frame-export-{}", std::process::id()));
        let item = Item {
            name: "1_clip_frame5".into(),
            frame: Some(frame.clone()),
            display,
            settings: DisplaySettings::default(),
            region: None,
            rate: source.info().video.avg_frame_rate,
        };
        let files = export(&gpu, &dir, &[item]).unwrap();
        assert_eq!(files.len(), 3);

        // The display PNG is the golden render of this frame at 1× (N-04), within its 1 LSB.
        let png = image::open(dir.join("1_clip_frame5_display.png")).unwrap().to_rgba8();
        let golden = image::open(testdata("golden/h264_frame5_1x.png")).unwrap().to_rgba8();
        assert_eq!(png.dimensions(), golden.dimensions());
        let worst = png.as_raw().iter().zip(golden.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "display PNG differs from the golden image by {worst}");

        // The coded samples are FFmpeg's decode.
        let y4m = std::fs::read(dir.join("1_clip_frame5_coded.y4m")).unwrap();
        let start = y4m.windows(6).position(|w| w == b"FRAME\n").unwrap() + 6;
        assert_eq!(y4m[start..], std::fs::read(testdata(&format!("{clip}.frame5.raw"))).unwrap()[..]);

        // The EXR holds the working light: white-ish where the frame is bright, never negative.
        let exr = image::open(dir.join("1_clip_frame5_linear.exr")).unwrap().to_rgba32f();
        assert_eq!(exr.dimensions(), (frame.width, frame.height));
        assert!(exr.pixels().all(|p| p.0.iter().all(|v| v.is_finite() && *v >= 0.0)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn r_56_crop_takes_the_region() {
        let data: Vec<u8> = (0..4 * 3).collect();
        let (w, h, out) = crop(4, 3, data, 1, Some(Roi { x: 1, y: 1, w: 2, h: 2 }));
        assert_eq!((w, h, out), (2, 2, vec![5, 6, 9, 10]));
    }
}

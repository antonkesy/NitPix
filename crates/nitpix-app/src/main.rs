//! NitPix desktop app.

#![forbid(unsafe_code)]

mod app;
mod info_panel;
mod raw_dialog;
mod view;
mod viewer;

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use eframe::{egui, egui_wgpu};
use nitpix_media::ffmpeg::loader;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "usage: nitpix [--software-decode] [--play] [--exit-after-frames <n>] [FILE]";

fn parse_args() -> Result<app::Settings> {
    let mut args = std::env::args_os().skip(1);
    let mut settings = app::Settings { exit_after_frames: None, software_decode: false, open: None, play: false };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--exit-after-frames") => {
                let n = args.next().context("--exit-after-frames needs a number")?;
                let n = n.to_string_lossy();
                settings.exit_after_frames = Some(n.parse().with_context(|| format!("invalid frame count `{n}`"))?);
            }
            Some("--software-decode") => settings.software_decode = true,
            Some("--play") => settings.play = true,
            Some("-h" | "--help") => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            Some(flag) if flag.starts_with("--") => bail!("unknown option `{flag}`\n{USAGE}"),
            _ if settings.open.is_none() => settings.open = Some(PathBuf::from(arg)),
            _ => bail!("only one file can be opened\n{USAGE}"),
        }
    }
    Ok(settings)
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,wgpu_core=warn,wgpu_hal=warn")),
        )
        .init();
    // Before any FFmpeg call: may re-execute with NITPIX_FFMPEG_DIR applied (D-02).
    loader::prepare().context("applying NITPIX_FFMPEG_DIR")?;
    let settings = parse_args()?;

    let report = loader::report();
    report.log();
    if !report.major_matches() {
        bail!(
            "the loaded FFmpeg (libavcodec {}) doesn't match the version NitPix was built for (libavcodec {})",
            report.loaded.avcodec.0,
            nitpix_media::ffmpeg::version::BUILD_AVCODEC_MAJOR
        );
    }
    let ffmpeg = report.loaded.version.clone();

    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_title("NitPix").with_inner_size([1440.0, 900.0]),
        ..Default::default()
    };
    // Vulkan on Linux, DX12 on Windows: no OpenGL fallback adapter.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = nitpix_gpu::primary_backends();
    }
    eframe::run_native("NitPix", options, Box::new(move |cc| Ok(Box::new(app::NitPixApp::new(cc, settings, ffmpeg)))))
        .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))
}

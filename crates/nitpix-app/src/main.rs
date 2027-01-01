//! NitPix desktop app.

#![forbid(unsafe_code)]

mod app;
mod bitstream;
mod cli;
mod codec_overlay;
mod export;
mod frame_export;
mod info_panel;
mod inspector;
mod job;
mod metric_map;
mod metrics;
mod numeric;
mod raw_dialog;
mod reload;
mod scopes_ui;
mod session;
mod session_file;
mod shortcuts;
mod slot;
mod theme;
mod views;

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use eframe::{egui, egui_wgpu};
use nitpix_media::ffmpeg::loader;
use tracing_subscriber::EnvFilter;

const USAGE: &str =
    "usage: nitpix [--software-decode] [--no-zero-copy] [--layout single|side|stacked|grid|split|diff] [--zoom <f>] [--pin x,y] [--loupe] [--overlay qp,mv] [--play] [--cycle-layouts] [--scopes histogram|waveform|parade|vectorscope|error] [--bitstream framesize|bitrate]
              [--session <file>] [--exit-after-frames <n> [--save-session <file>] [--screenshot[-window] <file.png>]
              [--export-metrics <file.csv|json>] [--export-frames <folder>]] [FILE...]   (up to four files)
       nitpix metrics --help   (metrics without a window)";

#[expect(clippy::too_many_lines, reason = "one match arm per command-line option")]
#[expect(clippy::exit, clippy::print_stdout, reason = "--help prints the usage and ends")]
fn parse_args() -> Result<app::Settings> {
    let mut args = std::env::args_os().skip(1);
    let mut settings = app::Settings {
        exit_after_frames: None,
        software_decode: false,
        no_zero_copy: false,
        session: None,
        save_session: None,
        screenshot: None,
        screenshot_window: None,
        scopes: None,
        export_metrics: None,
        open: Vec::new(),
        layout: None,
        play: false,
        cycle_layouts: false,
        zoom: None,
        pin: None,
        loupe: false,
        bitstream: None,
        export_frames: None,
        codec_overlay: codec_overlay::CodecOverlay::default(),
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--exit-after-frames") => {
                let n = args.next().context("--exit-after-frames needs a number")?;
                let n = n.to_string_lossy();
                settings.exit_after_frames = Some(n.parse().with_context(|| format!("invalid frame count `{n}`"))?);
            }
            Some("--software-decode") => settings.software_decode = true,
            Some("--no-zero-copy") => settings.no_zero_copy = true,
            Some("--session") => settings.session = Some(args.next().context("--session needs a file")?.into()),
            Some("--save-session") => {
                settings.save_session = Some(args.next().context("--save-session needs a file")?.into());
            }
            Some("--screenshot") => {
                settings.screenshot = Some(args.next().context("--screenshot needs a file")?.into());
            }
            Some("--scopes") => {
                let name = args.next().context("--scopes needs a kind")?;
                let name = name.to_string_lossy().to_lowercase();
                let kind = scopes_ui::ScopeKind::ALL.into_iter().find(|k| format!("{k:?}").to_lowercase() == name);
                settings.scopes = Some(kind.with_context(|| format!("unknown scope `{name}`\n{USAGE}"))?);
            }
            Some("--bitstream") => {
                let name = args.next().context("--bitstream needs a kind")?;
                let name = name.to_string_lossy().to_lowercase();
                let kind = bitstream::BitstreamKind::ALL.into_iter().find(|k| format!("{k:?}").to_lowercase() == name);
                settings.bitstream = Some(kind.with_context(|| format!("unknown bitstream graph `{name}`\n{USAGE}"))?);
            }
            Some("--screenshot-window") => {
                settings.screenshot_window = Some(args.next().context("--screenshot-window needs a file")?.into());
            }
            Some("--export-frames") => {
                settings.export_frames = Some(args.next().context("--export-frames needs a folder")?.into());
            }
            Some("--export-metrics") => {
                settings.export_metrics = Some(args.next().context("--export-metrics needs a file")?.into());
            }
            Some("--play") => settings.play = true,
            Some("--cycle-layouts") => settings.cycle_layouts = true,
            Some("--loupe") => settings.loupe = true,
            Some("--overlay") => {
                let list = args.next().context("--overlay needs qp, mv or qp,mv")?;
                for name in list.to_string_lossy().split(',') {
                    match name.trim() {
                        "qp" => settings.codec_overlay.qp = true,
                        "mv" => settings.codec_overlay.motion = true,
                        other => anyhow::bail!("unknown overlay `{other}`\n{USAGE}"),
                    }
                }
            }
            Some("--pin") => {
                let p = args.next().context("--pin needs x,y")?;
                let p = p.to_string_lossy();
                let (x, y) = p.split_once(',').context("--pin needs x,y")?;
                settings.pin = Some([x.trim().parse()?, y.trim().parse()?]);
            }
            Some("--zoom") => {
                let z = args.next().context("--zoom needs a factor")?;
                let z = z.to_string_lossy();
                settings.zoom = Some(z.parse().with_context(|| format!("invalid zoom `{z}`"))?);
            }
            Some("--layout") => {
                let name = args.next().context("--layout needs a name")?;
                settings.layout = Some(match name.to_string_lossy().as_ref() {
                    "single" => session::Layout::Single,
                    "side" => session::Layout::SideBySide,
                    "stacked" => session::Layout::Stacked,
                    "grid" => session::Layout::Grid,
                    "split" => session::Layout::Split,
                    "diff" => session::Layout::Difference,
                    other => bail!("unknown layout `{other}`\n{USAGE}"),
                });
            }
            Some("-h" | "--help") => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            Some(flag) if flag.starts_with("--") => bail!("unknown option `{flag}`\n{USAGE}"),
            _ if settings.open.len() < session::MAX_SLOTS => settings.open.push(PathBuf::from(arg)),
            _ => bail!("at most {} files can be opened\n{USAGE}", session::MAX_SLOTS),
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
    let headless = std::env::args_os().nth(1).is_some_and(|a| a == "metrics");
    let settings = if headless { None } else { Some(parse_args()?) };

    let report = loader::report();
    report.log();
    if !report.major_matches() {
        bail!(
            "the loaded FFmpeg (libavcodec {}) doesn't match the version NitPix was built for (libavcodec {})",
            report.loaded.avcodec.0,
            nitpix_media::ffmpeg::version::BUILD_AVCODEC_MAJOR
        );
    }
    // `nitpix metrics …`: no window (R-53); exit code 1 when a source couldn't be compared.
    let Some(settings) = settings else {
        let complete = cli::metrics(std::env::args_os().skip(2))?;
        std::process::exit(i32::from(!complete));
    };
    let ffmpeg = report.loaded.version;

    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_title("NitPix").with_inner_size([1480.0, 940.0]),
        ..Default::default()
    };
    // Vulkan on Linux, DX12 on Windows: no OpenGL fallback adapter.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = nitpix_gpu::primary_backends();
        // Ask for DMA-BUF import where the adapter has it, for zero-copy decoding (M3a).
        let base = std::sync::Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut descriptor = base(adapter);
            descriptor.required_features |= nitpix_gpu::interop::zero_copy_features(adapter);
            descriptor
        });
    }
    eframe::run_native("NitPix", options, Box::new(move |cc| Ok(Box::new(app::NitPixApp::new(cc, settings, ffmpeg)))))
        .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))
}

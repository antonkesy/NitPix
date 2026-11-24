//! NitPix desktop app.

#![forbid(unsafe_code)]

use anyhow::{Context as _, Result, bail};
use eframe::egui;
use nitpix_core::{Pipeline, SourceId};
use nitpix_nodes::Passthrough;
use tracing_subscriber::EnvFilter;

/// The window background. Shown wherever no panel paints over it.
const CLEAR_COLOR: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x2a, 0x38);

struct Args {
    /// Close the window after this many frames and exit (used by scripted window checks).
    exit_after_frames: Option<u64>,
}

fn parse_args() -> Result<Args> {
    let mut args = std::env::args().skip(1);
    let mut exit_after_frames = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--exit-after-frames" => {
                let n = args.next().context("--exit-after-frames needs a number")?;
                exit_after_frames = Some(n.parse().with_context(|| format!("invalid frame count `{n}`"))?);
            }
            "-h" | "--help" => {
                println!("usage: nitpix [--exit-after-frames <n>]");
                std::process::exit(0);
            }
            other => bail!("unknown argument `{other}` (see --help)"),
        }
    }
    Ok(Args { exit_after_frames })
}

struct NitPixApp {
    adapter: String,
    pipeline: Pipeline,
    frames: u64,
    exit_after_frames: Option<u64>,
}

impl eframe::App for NitPixApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("NitPix");
                ui.separator();
                ui.label(&self.adapter);
            });
        });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 2.0 - 20.0);
                let nodes: Vec<&str> =
                    (0..self.pipeline.len()).filter_map(|i| self.pipeline.node(i)).map(|n| n.id()).collect();
                ui.label(format!("Pipeline: source -> {} -> view", nodes.join(" -> ")));
            });
        });

        self.frames += 1;
        if self.frames == 1 {
            tracing::info!("first frame drawn");
        }
        match self.exit_after_frames {
            Some(n) if self.frames == n => {
                tracing::info!(frames = self.frames, "closing after requested frame count");
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(n) if self.frames < n => ui.ctx().request_repaint(),
            _ => {}
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        CLEAR_COLOR.to_normalized_gamma_f32()
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,wgpu_core=warn,wgpu_hal=warn")),
        )
        .init();
    let args = parse_args()?;

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_title("NitPix").with_inner_size([1280.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "NitPix",
        options,
        Box::new(move |cc| {
            let adapter = match &cc.wgpu_render_state {
                Some(rs) => {
                    let info = rs.adapter.get_info();
                    format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
                }
                None => "no wgpu render state".to_owned(),
            };
            tracing::info!(%adapter, "wgpu renderer ready");

            let mut pipeline = Pipeline::new(SourceId(0));
            pipeline.push(Box::new(Passthrough));
            Ok(Box::new(NitPixApp { adapter, pipeline, frames: 0, exit_after_frames: args.exit_after_frames }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))
}

//! The NitPix window (M1a: one source).

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use nitpix_media::{HwDecode, OpenOptions};

use crate::info_panel;
use crate::raw_dialog::{self, DialogResult, RawDialog};
use crate::view::View;
use crate::viewer::{Gpu, Viewer};

/// The window background. Shown wherever no panel paints over it.
pub const CLEAR_COLOR: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x2a, 0x38);

pub struct Settings {
    /// Close after this many frames (scripted window checks, D-42).
    pub exit_after_frames: Option<u64>,
    pub software_decode: bool,
    pub open: Option<PathBuf>,
    /// Start playing as soon as the file is open (scripted playback checks).
    pub play: bool,
}

pub struct NitPixApp {
    gpu: Option<Gpu>,
    adapter: String,
    ffmpeg: String,
    viewer: Option<Viewer>,
    view: View,
    raw_dialog: Option<RawDialog>,
    path_input: String,
    software_decode: bool,
    error: Option<String>,
    frames: u64,
    exit_after_frames: Option<u64>,
    pending_open: Option<PathBuf>,
    play_on_open: bool,
}

impl NitPixApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, ffmpeg: String) -> Self {
        let (gpu, adapter) = match &cc.wgpu_render_state {
            Some(rs) => {
                let info = rs.adapter.get_info();
                let gpu = Gpu { device: rs.device.clone(), queue: rs.queue.clone(), renderer: rs.renderer.clone() };
                (Some(gpu), format!("{} ({:?})", info.name, info.backend))
            }
            None => (None, "no wgpu renderer".to_owned()),
        };
        tracing::info!(%adapter, "wgpu renderer ready");
        Self {
            gpu,
            adapter,
            ffmpeg,
            viewer: None,
            view: View::default(),
            raw_dialog: None,
            path_input: settings.open.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            software_decode: settings.software_decode,
            error: None,
            frames: 0,
            exit_after_frames: settings.exit_after_frames,
            pending_open: settings.open,
            play_on_open: settings.play,
        }
    }

    fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        if raw_dialog::is_raw(&path) {
            self.raw_dialog = Some(RawDialog::new(path));
        } else {
            self.open_with(path, None, ctx);
        }
    }

    fn open_with(&mut self, path: PathBuf, raw: Option<nitpix_media::RawVideoOptions>, ctx: &egui::Context) {
        let Some(gpu) = self.gpu.clone() else {
            self.error = Some("no GPU renderer".into());
            return;
        };
        if let Some(old) = self.viewer.take() {
            old.close();
        }
        tracing::info!(path = %path.display(), "opening");
        self.path_input = path.display().to_string();
        self.error = None;
        self.view.reset();
        let hw = if self.software_decode { HwDecode::Off } else { HwDecode::Auto };
        self.viewer = Some(Viewer::open(path, OpenOptions { hw, raw, ..Default::default() }, gpu, ctx));
    }

    fn reopen(&mut self, ctx: &egui::Context) {
        if let Some(viewer) = &self.viewer {
            let path = viewer.path.clone();
            self.open(path, ctx);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let Some(viewer) = self.viewer.as_mut() else { return };
        let last = viewer.frame_count().saturating_sub(1);
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Space) {
                viewer.toggle_play();
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                viewer.step(1);
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                viewer.step(-1);
            }
            if i.key_pressed(egui::Key::Home) {
                viewer.show(0);
            }
            if i.key_pressed(egui::Key::End) {
                viewer.show(last);
            }
        });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("NitPix");
                ui.separator();
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .hint_text("Path to a video file")
                        .desired_width(420.0),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Open").clicked() || enter) && !self.path_input.trim().is_empty() {
                    let path = PathBuf::from(self.path_input.trim());
                    self.open(path, ui.ctx());
                }
                if ui
                    .checkbox(&mut self.software_decode, "Software decoding")
                    .on_hover_text("Turn off hardware decoding (R-13). Reopens the file.")
                    .changed()
                {
                    self.reopen(ui.ctx());
                }
            });
        });
    }

    fn info_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("info").resizable(true).default_size(380.0).min_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if let Some(viewer) = &self.viewer {
                    if let Some(info) = &viewer.info {
                        egui::CollapsingHeader::new("Media")
                            .default_open(true)
                            .show(ui, |ui| info_panel::media(ui, info));
                    }
                    if let Some(shown) = &viewer.shown {
                        egui::CollapsingHeader::new("Frame")
                            .default_open(true)
                            .show(ui, |ui| info_panel::frame(ui, shown));
                    }
                }
                egui::CollapsingHeader::new("System").default_open(self.viewer.is_none()).show(ui, |ui| {
                    ui.label(format!("GPU: {}", self.adapter));
                    ui.label(format!("FFmpeg: {}", self.ffmpeg));
                });
            });
        });
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let Some(viewer) = self.viewer.as_mut() else { return };
        let count = viewer.frame_count();
        if count == 0 {
            return;
        }
        egui::Panel::bottom("transport").show(ui, |ui| {
            ui.add_space(4.0);
            let mut target = viewer.current().filter(|_| viewer.playing).unwrap_or(viewer.target);
            ui.spacing_mut().slider_width = ui.available_width() - 16.0;
            let slider = ui.add(egui::Slider::new(&mut target, 0..=count - 1).show_value(false));
            if slider.changed() {
                viewer.show(target);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("|<").on_hover_text("First frame (Home)").clicked() {
                    viewer.show(viewer.range().0);
                }
                if ui.button("<").on_hover_text("Previous frame (Left)").clicked() {
                    viewer.step(-1);
                }
                let play = if viewer.playing { "Pause" } else { "Play" };
                if ui.button(play).on_hover_text("Play / pause (Space)").clicked() {
                    viewer.toggle_play();
                }
                if ui.button(">").on_hover_text("Next frame (Right)").clicked() {
                    viewer.step(1);
                }
                if ui.button(">|").on_hover_text("Last frame (End)").clicked() {
                    viewer.show(viewer.range().1);
                }
                ui.separator();
                let shown = viewer.current().map_or("–".into(), |n| n.to_string());
                ui.monospace(format!("frame {shown} / {}", count - 1));
                if let Some(s) = &viewer.shown {
                    ui.monospace(format!("{:.3} s", s.frame.meta.pts.as_secs_f64()));
                }
                ui.separator();
                let here = viewer.current().unwrap_or(viewer.target);
                if ui.button("Set A").clicked() {
                    viewer.loop_a = Some(here);
                }
                if ui.button("Set B").clicked() {
                    viewer.loop_b = Some(here);
                }
                let label = format!(
                    "Loop A–B ({}–{})",
                    viewer.loop_a.map_or("start".into(), |a| a.to_string()),
                    viewer.loop_b.map_or("end".into(), |b| b.to_string())
                );
                if ui.checkbox(&mut viewer.looping, label).changed() && viewer.playing {
                    viewer.play();
                }
                if ui.button("Clear").clicked() {
                    viewer.loop_a = None;
                    viewer.loop_b = None;
                }
                ui.separator();
                if ui.button("Fit").on_hover_text("Fit to window (double-click the image)").clicked() {
                    self.view.set_zoom(None);
                }
                if ui.button("1:1").on_hover_text("One image pixel per screen pixel").clicked() {
                    self.view.set_zoom(Some(1.0 / ui.ctx().pixels_per_point()));
                }
            });
            ui.add_space(2.0);
        });
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let message = match &self.viewer {
                None => Some("Drop a video file here, or enter its path above.".to_owned()),
                Some(v) if v.error.is_some() => v.error.clone().map(|e| format!("Error: {e}")),
                Some(v) if v.shown.is_none() => Some(format!("Opening {} …", v.path.display())),
                _ => None,
            };
            let message = self.error.clone().map(|e| format!("Error: {e}")).or(message);
            if let Some(message) = message {
                ui.centered_and_justified(|ui| ui.label(message));
                return;
            }
            let Some(shown) = self.viewer.as_ref().and_then(|v| v.shown.as_ref()) else { return };
            let size = egui::vec2(shown.frame.frame.width as f32, shown.frame.frame.height as f32);
            let texture = shown.texture_id;
            let (zoom, hover) = self.view.show(ui, texture, size);
            let pixel = hover.map_or(String::new(), |h| format!("  ·  pixel {}, {}", h.pixel.0, h.pixel.1));
            let text = format!("{:.0}%{pixel}", zoom * 100.0);
            let rect = ui.max_rect();
            ui.painter().text(
                rect.left_bottom() + egui::vec2(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                text,
                egui::FontId::monospace(12.0),
                egui::Color32::from_gray(200),
            );
        });
    }
}

impl eframe::App for NitPixApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(path) = self.pending_open.take() {
            self.open(path, &ctx);
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            self.open(path, &ctx);
        }
        self.keyboard(&ctx);

        let next_due = self.viewer.as_mut().and_then(Viewer::update);
        if self.play_on_open
            && let Some(viewer) = self.viewer.as_mut()
            && viewer.shown.is_some()
        {
            self.play_on_open = false;
            viewer.looping = true;
            viewer.play();
        }
        if let Some(wait) = next_due {
            ctx.request_repaint_after(wait.min(Duration::from_millis(100)));
        }

        self.top_bar(ui);
        self.info_panel(ui);
        self.transport(ui);
        self.central(ui);

        if let Some(dialog) = self.raw_dialog.as_mut() {
            match dialog.ui(&ctx) {
                Some(DialogResult::Open(path, options)) => {
                    self.raw_dialog = None;
                    self.open_with(path, Some(options), &ctx);
                }
                Some(DialogResult::Cancel) => self.raw_dialog = None,
                None => {}
            }
        }

        self.frames += 1;
        if self.frames == 1 {
            tracing::info!("first frame drawn");
        }
        match self.exit_after_frames {
            Some(n) if self.frames == n => {
                tracing::info!(frames = self.frames, "closing after requested frame count");
                if let Some(viewer) = &self.viewer {
                    viewer.log_stats();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(n) if self.frames < n => ctx.request_repaint(),
            _ => {}
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        CLEAR_COLOR.to_normalized_gamma_f32()
    }
}

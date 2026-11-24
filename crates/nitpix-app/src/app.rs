//! The NitPix window: up to four sources compared in sync (M1b).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use nitpix_core::{ColorRange, Matrix, Primaries, Transfer};
use nitpix_gpu::metrics::MetricKernels;
use nitpix_gpu::view::{Channel, DiffMode, ViewRenderer};
use nitpix_media::{HwDecode, OpenOptions, RawVideoOptions};

use crate::info_panel;
use crate::inspector::{self, InspectorState};
use crate::metrics::{self, Metrics};
use crate::raw_dialog::{self, DialogResult, RawDialog};
use crate::session::{Layout, MAX_SLOTS, Session, SplitKind};
use crate::slot::{ColorOverride, Gpu};
use crate::views::{self, Hover, ViewsState};

/// The window background. Shown wherever no panel or image paints over it.
pub const CLEAR_COLOR: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x2a, 0x38);

pub struct Settings {
    /// Close after this many frames (scripted window checks, D-42).
    pub exit_after_frames: Option<u64>,
    pub software_decode: bool,
    /// Copy hardware frames to the CPU even where they could be imported directly (M3a).
    pub no_zero_copy: bool,
    /// Up to four files, opened into slots 1–4.
    pub open: Vec<PathBuf>,
    pub layout: Option<Layout>,
    /// Start playing (looping) as soon as everything is open (scripted playback checks).
    pub play: bool,
    /// Cycle through all layouts and split kinds while running (scripted layout check).
    pub cycle_layouts: bool,
    /// Start at this zoom (screen pixels per reference pixel) instead of fit.
    pub zoom: Option<f32>,
    /// Pin the inspector to this reference position (scripted inspector check).
    pub pin: Option<[f32; 2]>,
}

pub struct NitPixApp {
    gpu: Option<Gpu>,
    adapter: String,
    ffmpeg: String,
    session: Session,
    views: ViewsState,
    hover: Option<Hover>,
    inspector: InspectorState,
    raw_dialog: Option<(RawDialog, usize)>,
    path_input: String,
    /// Slot "Open" targets; `slots.len()` means a new slot.
    open_target: usize,
    software_decode: bool,
    /// Import hardware frames without a copy (M3a): the GPU supports it and it isn't turned off.
    zero_copy: bool,
    frames: u64,
    settings: Settings,
    started: Instant,
    metrics: Metrics,
    graph_kind: metrics::Kind,
}

impl NitPixApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, ffmpeg: String) -> Self {
        let mut zero_copy = false;
        let (gpu, adapter) = match &cc.wgpu_render_state {
            Some(rs) => {
                let supported = nitpix_gpu::interop::supports_dmabuf(&rs.device);
                zero_copy = supported && !settings.no_zero_copy;
                if zero_copy {
                    tracing::info!("zero-copy available: hardware frames are imported as DMA-BUFs");
                } else if !supported {
                    tracing::info!("zero-copy unavailable (no DMA-BUF import on this GPU device), using the copy path");
                }
                let info = rs.adapter.get_info();
                rs.renderer.write().callback_resources.insert(ViewRenderer::new(&rs.device, rs.target_format));
                (
                    Some(Gpu { device: rs.device.clone(), queue: rs.queue.clone() }),
                    format!("{} ({:?})", info.name, info.backend),
                )
            }
            None => (None, "no wgpu renderer".to_owned()),
        };
        tracing::info!(%adapter, "wgpu renderer ready");
        let mut session = Session::default();
        if let Some(layout) = settings.layout {
            session.layout = layout;
        }
        session.view.zoom = settings.zoom;
        session.pin = settings.pin;
        let kernels = gpu.as_ref().map(|g| Arc::new(MetricKernels::new(&g.device, &g.queue)));
        Self {
            metrics: Metrics::new(kernels),
            graph_kind: metrics::Kind::PsnrY,
            gpu,
            adapter,
            ffmpeg,
            session,
            views: ViewsState::default(),
            hover: None,
            inspector: InspectorState::default(),
            raw_dialog: None,
            path_input: String::new(),
            open_target: 0,
            software_decode: settings.software_decode,
            zero_copy,
            frames: 0,
            settings,
            started: Instant::now(),
        }
    }

    fn options(&self, raw: Option<RawVideoOptions>) -> OpenOptions {
        let hw = if self.software_decode { HwDecode::Off } else { HwDecode::Auto };
        OpenOptions { hw, raw, zero_copy: self.zero_copy && !self.software_decode, ..Default::default() }
    }

    /// Opens `path` into slot `target` (or a new slot), asking for raw video parameters first.
    fn open(&mut self, target: usize, path: PathBuf, ctx: &egui::Context) {
        if raw_dialog::is_raw(&path) {
            self.raw_dialog = Some((RawDialog::new(path), target));
        } else {
            self.open_with(target, path, None, ctx);
        }
    }

    fn open_with(&mut self, target: usize, path: PathBuf, raw: Option<RawVideoOptions>, ctx: &egui::Context) {
        let Some(gpu) = self.gpu.clone() else { return };
        tracing::info!(slot = target + 1, path = %path.display(), "opening");
        let options = self.options(raw);
        self.session.open(target, path, options, &gpu, ctx);
        // A layout given on the command line wins over the automatic one.
        if let Some(layout) = self.settings.layout {
            self.session.layout = layout;
        }
        self.open_target = self.session.slots.len().min(MAX_SLOTS - 1);
    }

    fn reopen_all(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = self.session.slots.iter().map(|s| s.path.clone()).collect();
        for (i, path) in paths.into_iter().enumerate() {
            self.open(i, path, ctx);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let s = &mut self.session;
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Space) {
                s.toggle_play();
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                s.step(1);
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                s.step(-1);
            }
            if i.key_pressed(egui::Key::Home) {
                s.seek(s.range().0);
            }
            if i.key_pressed(egui::Key::End) {
                s.seek(s.range().1);
            }
            // Flip between sources instantly (R-07).
            let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4];
            for (n, key) in keys.into_iter().enumerate() {
                if i.key_pressed(key) && n < s.slots.len() {
                    s.active = n;
                }
            }
        });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("NitPix");
                ui.separator();
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .hint_text("Path to a video file")
                        .desired_width(320.0),
                );
                let slots = self.session.slots.len();
                self.open_target = self.open_target.min(slots.min(MAX_SLOTS - 1));
                let label = |t: usize| if t >= slots { "new slot".to_owned() } else { format!("slot {}", t + 1) };
                egui::ComboBox::from_id_salt("open target").selected_text(label(self.open_target)).show_ui(ui, |ui| {
                    for t in 0..=slots.min(MAX_SLOTS - 1) {
                        ui.selectable_value(&mut self.open_target, t, label(t));
                    }
                });
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Open").clicked() || enter) && !self.path_input.trim().is_empty() {
                    let path = PathBuf::from(self.path_input.trim());
                    self.path_input.clear();
                    self.open(self.open_target, path, ui.ctx());
                }
                ui.separator();
                for layout in Layout::ALL {
                    if ui.selectable_label(self.session.layout == layout, layout.label()).clicked() {
                        self.session.layout = layout;
                        self.settings.layout = None;
                    }
                }
                if self.session.layout == Layout::Split {
                    let split = &mut self.session.split;
                    egui::ComboBox::from_id_salt("split kind").selected_text(split.kind.label()).show_ui(ui, |ui| {
                        for kind in SplitKind::ALL {
                            ui.selectable_value(&mut split.kind, kind, kind.label());
                        }
                    });
                    for (name, side) in [("A", &mut split.a), ("B", &mut split.b)] {
                        egui::ComboBox::from_id_salt(name)
                            .selected_text(format!("{name}: {}", *side + 1))
                            .width(50.0)
                            .show_ui(ui, |ui| {
                                for i in 0..slots {
                                    ui.selectable_value(side, i, format!("{}", i + 1));
                                }
                            });
                    }
                }
                ui.separator();
                if ui
                    .checkbox(&mut self.software_decode, "Software decoding")
                    .on_hover_text("Turn off hardware decoding (R-13). Reopens every file.")
                    .changed()
                {
                    self.reopen_all(ui.ctx());
                }
            });
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("info").resizable(true).default_size(380.0).min_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::CollapsingHeader::new("Sources").default_open(true).show(ui, |ui| self.slots_ui(ui));
                egui::CollapsingHeader::new("Display").default_open(true).show(ui, |ui| self.display_ui(ui));
                egui::CollapsingHeader::new("Metrics")
                    .default_open(true)
                    .show(ui, |ui| metrics::panel_ui(ui, &mut self.metrics, &self.session));
                egui::CollapsingHeader::new("Inspector")
                    .default_open(true)
                    .show(ui, |ui| inspector::show(ui, &mut self.session, self.hover, &mut self.inspector));
                if let Some(slot) = self.session.slots.get(self.session.active) {
                    let n = self.session.active + 1;
                    if let Some(info) = &slot.info {
                        egui::CollapsingHeader::new(format!("Media · {n}"))
                            .id_salt("media")
                            .show(ui, |ui| info_panel::media(ui, info));
                    }
                    if let Some(shown) = &slot.shown {
                        egui::CollapsingHeader::new(format!("Frame · {n}"))
                            .id_salt("frame")
                            .show(ui, |ui| info_panel::frame(ui, shown));
                    }
                }
                egui::CollapsingHeader::new("System").show(ui, |ui| {
                    ui.label(format!("GPU: {}", self.adapter));
                    ui.label(format!("FFmpeg: {}", self.ffmpeg));
                    let zero_copy = if self.zero_copy && !self.software_decode { "on" } else { "off (copy path)" };
                    ui.label(format!("Zero-copy: {zero_copy}"));
                    ui.label(format!(
                        "Downloaded: {:.1} MiB",
                        nitpix_media::downloaded_bytes() as f64 / (1 << 20) as f64
                    ));
                });
            });
        });
    }

    /// Channel view (R-14), exposure and tone mapping (R-15), for all views.
    fn display_ui(&mut self, ui: &mut egui::Ui) {
        let d = &mut self.session.display;
        ui.horizontal_wrapped(|ui| {
            ui.label("Channel");
            for channel in Channel::ALL {
                ui.selectable_value(&mut d.channel, channel, channel.label());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Exposure");
            ui.add(egui::Slider::new(&mut d.exposure_ev, -8.0..=8.0).step_by(0.1).suffix(" EV"));
            if ui.small_button("0").on_hover_text("Reset exposure").clicked() {
                d.exposure_ev = 0.0;
            }
        });
        ui.checkbox(&mut d.tone_map, "Tone map HDR to SDR").on_hover_text(
            "PQ and HLG sources: the mastering peak (else MaxCLL, else 1000 cd/m²) maps to display white",
        );
        if self.session.layout == Layout::Difference {
            self.difference_ui(ui);
        }
    }

    /// R-17: which source the difference view compares, how it shows it, and the amplification.
    fn difference_ui(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.session;
        let Some(other) = s.diff_other() else {
            ui.weak("The difference view needs a second source.");
            return;
        };
        ui.horizontal(|ui| {
            ui.label(format!("Difference: {} −", s.reference + 1));
            egui::ComboBox::from_id_salt("diff other").selected_text(format!("{}", other + 1)).show_ui(ui, |ui| {
                for i in (0..s.slots.len()).filter(|&i| i != s.reference) {
                    ui.selectable_value(&mut s.diff.other, i, format!("{} {}", i + 1, s.slots[i].name()));
                }
            });
            ui.selectable_value(&mut s.diff.mode, DiffMode::Heatmap, "Heat map");
            ui.selectable_value(&mut s.diff.mode, DiffMode::Color, "Color");
        });
        ui.horizontal(|ui| {
            ui.label("Amplify");
            ui.add(egui::Slider::new(&mut s.diff.amplify, 1.0..=256.0).logarithmic(true).prefix("×"));
        })
        .response
        .on_hover_text("|A − B| of the display values (or of the code values for the Y, U and V channels), multiplied");
    }

    /// One row per source: select, reference, frame offset (R-12), alignment (R-40), close.
    fn slots_ui(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.session;
        if s.slots.is_empty() {
            ui.weak("No sources yet. Drop up to four files onto the views.");
            return;
        }
        let mut close = None;
        let mut reseek = false;
        for i in 0..s.slots.len() {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(s.active == i, format!("{}", i + 1))
                    .on_hover_text("Active source (keys 1–4)")
                    .clicked()
                {
                    s.active = i;
                }
                if ui
                    .radio(s.reference == i, "ref")
                    .on_hover_text("Reference: drives the timeline and the shared view coordinates")
                    .clicked()
                {
                    s.reference = i;
                    reseek = true;
                }
                let slot = &s.slots[i];
                let detail = slot.info.as_ref().map_or(String::new(), |info| {
                    let v = &info.video;
                    format!("{}×{}, {:.3} fps", v.width, v.height, v.avg_frame_rate.map_or(0.0, |r| r.as_f64()))
                });
                ui.label(slot.name()).on_hover_text(detail);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("x").on_hover_text("Close").clicked() {
                        close = Some(i);
                    }
                });
            });
            let slot = &mut s.slots[i];
            ui.indent(("slot", i), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(timing) = slot.timing.as_mut() {
                        let mut offset = timing.offset_frames();
                        ui.label("Offset");
                        let edit = ui.add(egui::DragValue::new(&mut offset).suffix(" fr"));
                        if edit.on_hover_text("Frame offset against the timeline (R-12)").changed() {
                            timing.set_offset_frames(offset);
                            reseek = true;
                        }
                    }
                    ui.label("Scale");
                    ui.add(egui::DragValue::new(&mut slot.align.scale).speed(0.005).range(0.01..=100.0))
                        .on_hover_text("Extra scale on top of the size ratio (R-40)");
                    ui.label("Shift");
                    ui.add(egui::DragValue::new(&mut slot.align.offset[0]).speed(0.25).prefix("x "));
                    ui.add(egui::DragValue::new(&mut slot.align.offset[1]).speed(0.25).prefix("y "));
                    if ui.small_button("Reset").clicked() {
                        slot.align = Default::default();
                    }
                });
                let mut color = slot.color_override();
                if color_override_ui(ui, i, &mut color) {
                    slot.set_color_override(color);
                }
                if let Some(shown) = &slot.shown {
                    ui.weak(shown.display.conversion.describe());
                }
            });
        }
        if let Some(i) = close {
            s.close(i);
        }
        if reseek {
            s.seek(s.time);
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.session;
        let count = s.reference_frame_count();
        if count == 0 {
            return;
        }
        egui::Panel::bottom("transport").show(ui, |ui| {
            ui.add_space(4.0);
            let current = s.reference_frame().unwrap_or(0);
            let mut target = current;
            ui.spacing_mut().slider_width = ui.available_width() - 16.0;
            if ui.add(egui::Slider::new(&mut target, 0..=count - 1).show_value(false)).changed() {
                s.seek_frame(target);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("|<").on_hover_text("Start (Home)").clicked() {
                    s.seek(s.range().0);
                }
                if ui.button("<").on_hover_text("Previous frame (Left)").clicked() {
                    s.step(-1);
                }
                if ui.button(if s.playing { "Pause" } else { "Play" }).on_hover_text("Play / pause (Space)").clicked() {
                    s.toggle_play();
                }
                if ui.button(">").on_hover_text("Next frame (Right)").clicked() {
                    s.step(1);
                }
                if ui.button(">|").on_hover_text("End (End)").clicked() {
                    s.seek(s.range().1);
                }
                ui.separator();
                ui.monospace(format!("ref frame {current} / {}  {:.3} s", count - 1, s.time));
                ui.separator();
                if ui.button("Set A").clicked() {
                    s.loop_a = Some(s.time);
                }
                if ui.button("Set B").clicked() {
                    s.loop_b = Some(s.time);
                }
                let label = format!(
                    "Loop A–B ({}–{})",
                    s.loop_a.map_or("start".into(), |a| format!("{a:.2}s")),
                    s.loop_b.map_or("end".into(), |b| format!("{b:.2}s"))
                );
                if ui.checkbox(&mut s.looping, label).changed() && s.playing {
                    s.play();
                }
                if ui.button("Clear").clicked() {
                    s.loop_a = None;
                    s.loop_b = None;
                }
                ui.separator();
                if ui.button("Fit").on_hover_text("Fit to the views (double-click an image)").clicked() {
                    s.view = Default::default();
                }
                if ui.button("1:1").on_hover_text("One reference pixel per screen pixel").clicked() {
                    s.view.zoom = Some(1.0);
                }
                ui.monospace(s.view.zoom.map_or("fit".to_owned(), |z| format!("{:.0}%", z * 100.0)));
            });
            ui.add_space(2.0);
        });
    }

    /// Scripted checks: start playback once everything shows, and cycle layouts.
    fn scripted(&mut self) {
        let s = &mut self.session;
        if self.settings.play && !s.playing && !s.slots.is_empty() && s.slots.iter().all(|slot| slot.shown.is_some()) {
            self.settings.play = false;
            s.looping = true;
            s.play();
        }
        if self.settings.cycle_layouts && self.frames % 40 == 20 {
            let step = (self.frames / 40) as usize;
            s.layout = Layout::ALL[step % Layout::ALL.len()];
            s.split.kind = SplitKind::ALL[(step / Layout::ALL.len()) % SplitKind::ALL.len()];
            s.active = step % s.slots.len().max(1);
            tracing::info!(layout = ?s.layout, split = ?s.split.kind, active = s.active, "layout");
        }
    }
}

impl eframe::App for NitPixApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.frames == 0 {
            for (i, path) in std::mem::take(&mut self.settings.open).into_iter().take(MAX_SLOTS).enumerate() {
                self.open(i, path, &ctx);
            }
        }
        self.keyboard(&ctx);
        self.scripted();
        if let Some(wait) = self.session.update() {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }

        self.metrics.update(&self.session, &ctx);

        self.top_bar(ui);
        self.side_panel(ui);
        self.transport(ui);
        if self.metrics.enabled && self.session.slots.len() >= 2 {
            egui::Panel::bottom("metric graph").resizable(true).default_size(170.0).show(ui, |ui| {
                metrics::graph_ui(ui, &self.metrics, &mut self.session, &mut self.graph_kind);
            });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let output = views::show(ui, &mut self.session, &mut self.views, &mut self.metrics.roi);
            self.hover = output.hover;
            if let Some((target, path)) = output.dropped {
                self.open(target, path, &ctx);
            }
        });

        if let Some((dialog, target)) = self.raw_dialog.as_mut() {
            let target = *target;
            match dialog.ui(&ctx) {
                Some(DialogResult::Open(path, options)) => {
                    self.raw_dialog = None;
                    self.open_with(target, path, Some(options), &ctx);
                }
                Some(DialogResult::Cancel) => self.raw_dialog = None,
                None => {}
            }
        }

        self.frames += 1;
        if self.frames == 1 {
            tracing::info!("first frame drawn");
        }
        match self.settings.exit_after_frames {
            Some(n) if self.frames == n => {
                let seconds = self.started.elapsed().as_secs_f64();
                for (i, slot) in self.session.slots.iter().enumerate() {
                    slot.log_stats(i, seconds);
                }
                tracing::info!(bytes = nitpix_media::downloaded_bytes(), "downloaded from hardware frames");
                metrics::log_summary(&self.metrics, &self.session);
                tracing::info!(frames = self.frames, "closing after requested frame count");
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

/// Per-field override of a source's color tags (R-16). Returns true if anything changed.
fn color_override_ui(ui: &mut egui::Ui, slot: usize, o: &mut ColorOverride) -> bool {
    let before = *o;
    ui.horizontal_wrapped(|ui| {
        ui.label("Color");
        choice(
            ui,
            ("primaries", slot),
            &mut o.primaries,
            &[
                (Primaries::Bt709, "BT.709"),
                (Primaries::Bt601_625, "BT.601-625"),
                (Primaries::Bt601_525, "BT.601-525"),
                (Primaries::Bt2020, "BT.2020"),
                (Primaries::DciP3, "DCI-P3"),
                (Primaries::DisplayP3, "Display P3"),
            ],
            "primaries",
        );
        choice(
            ui,
            ("transfer", slot),
            &mut o.transfer,
            &[
                (Transfer::Bt709, "BT.709/1886"),
                (Transfer::Srgb, "sRGB"),
                (Transfer::Gamma22, "gamma 2.2"),
                (Transfer::Pq, "PQ"),
                (Transfer::Hlg, "HLG"),
                (Transfer::Linear, "linear"),
            ],
            "transfer",
        );
        choice(
            ui,
            ("matrix", slot),
            &mut o.matrix,
            &[
                (Matrix::Bt709, "BT.709"),
                (Matrix::Bt601, "BT.601"),
                (Matrix::Bt2020Ncl, "BT.2020 NCL"),
                (Matrix::Bt2020Cl, "BT.2020 CL"),
            ],
            "matrix",
        );
        choice(
            ui,
            ("range", slot),
            &mut o.range,
            &[(ColorRange::Limited, "limited"), (ColorRange::Full, "full")],
            "range",
        );
        if !o.is_empty() && ui.small_button("From file").clicked() {
            *o = ColorOverride::default();
        }
    });
    *o != before
}

/// A combo box with "file" (no override) and the given choices.
fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    value: &mut Option<T>,
    options: &[(T, &str)],
    what: &str,
) {
    let current = value
        .and_then(|v| options.iter().find(|(o, _)| *o == v))
        .map_or(format!("{what}: file"), |(_, n)| (*n).to_owned());
    egui::ComboBox::from_id_salt(id).selected_text(current).show_ui(ui, |ui| {
        ui.selectable_value(value, None, "from file");
        for (option, name) in options {
            ui.selectable_value(value, Some(*option), *name);
        }
    });
}

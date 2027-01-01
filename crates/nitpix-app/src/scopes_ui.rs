//! The Scopes tab (R-42, R-45): histogram, waveform, parade and vectorscope of the active
//! source's shown frame (or the metrics region), its statistics, and in the difference layout a
//! histogram of |A − B|. Computed on the GPU without blocking the UI.

use eframe::egui;
use nitpix_core::colorimetry::unit_to_u8;
use nitpix_gpu::scopes::{BINS, Pending, Region, ScopeKernels, Scopes};

use crate::metrics::Roi;
use crate::session::{Layout, Session};
use crate::slot::Gpu;
use crate::theme::{self, Segment};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopeKind {
    Histogram,
    Waveform,
    Parade,
    Vectorscope,
    /// Histogram of |A − B| in code steps; only in the difference layout.
    Error,
}

impl ScopeKind {
    pub(crate) const ALL: [Self; 5] = [Self::Histogram, Self::Waveform, Self::Parade, Self::Vectorscope, Self::Error];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Histogram => "Histogram",
            Self::Waveform => "Waveform",
            Self::Parade => "Parade",
            Self::Vectorscope => "Vectorscope",
            Self::Error => "|A − B|",
        }
    }
}

/// What a computation was for; a change recomputes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    slot: u64,
    frame: usize,
    region: Region,
}

pub(crate) struct ScopesPanel {
    pub kind: ScopeKind,
    pub log: bool,
    kernels: Option<ScopeKernels>,
    gpu: Option<Gpu>,
    key: Option<Key>,
    pending: Option<Pending<Scopes>>,
    result: Option<Scopes>,
    error_key: Option<(Key, u64, usize)>,
    error_pending: Option<Pending<Vec<u32>>>,
    errors: Option<Vec<u32>>,
    /// The scope image and what it shows.
    texture: Option<(egui::TextureHandle, ScopeKind, bool)>,
    /// Format facts of the shown frame: channel names, largest code value.
    names: [&'static str; 3],
    max_code: f64,
}

impl ScopesPanel {
    pub(crate) fn new(gpu: Option<&Gpu>) -> Self {
        Self {
            kind: ScopeKind::Histogram,
            log: true,
            kernels: gpu.map(|g| ScopeKernels::new(&g.device, &g.queue)),
            gpu: gpu.cloned(),
            key: None,
            pending: None,
            result: None,
            error_key: None,
            error_pending: None,
            errors: None,
            texture: None,
            names: ["Y", "U", "V"],
            max_code: 255.0,
        }
    }

    /// Starts a computation when the shown frame or region changed, and takes in results.
    pub(crate) fn update(&mut self, session: &Session, roi: Option<Roi>, ctx: &egui::Context) {
        let (Some(kernels), Some(gpu)) = (&self.kernels, &self.gpu) else { return };
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        let region_of = |size: [u32; 2]| {
            roi.filter(|_| Some(size) == session.reference_size()).map_or_else(
                || Region::full(size[0], size[1]),
                |r| Region { x0: r.x, y0: r.y, x1: r.x + r.w, y1: r.y + r.h },
            )
        };
        if let Some(slot) = session.slots.get(session.active)
            && let (Some(shown), Some(size)) = (&slot.shown, slot.size())
        {
            let key = Key { slot: slot.id, frame: shown.frame.meta.number, region: region_of(size) };
            if self.key != Some(key) {
                let format = shown.frame.frame.format;
                self.names = if format.is_yuv() {
                    ["Y", "U", "V"]
                } else if format.planes()[0].components == 1 {
                    ["Y", "–", "–"]
                } else {
                    ["R", "G", "B"]
                };
                self.max_code = if format.is_float() { 1.0 } else { f64::from((1u32 << format.bit_depth()) - 1) };
                self.pending = Some(kernels.compute(&shown.display.codes_view, key.region, format.is_yuv()));
                self.key = Some(key);
            }
        }
        // The difference layout: histogram of |a − b| in code steps.
        if session.layout == Layout::Difference
            && let Some((a, b)) = session.diff_pair()
            && let (Some(a), Some(b)) = (session.slots.get(a), session.slots.get(b))
            && let (Some(sa), Some(sb), Some(size)) = (&a.shown, &b.shown, a.size())
            && b.size() == Some(size)
        {
            let key =
                (Key { slot: a.id, frame: sa.frame.meta.number, region: region_of(size) }, b.id, sb.frame.meta.number);
            if self.error_key != Some(key) {
                let format = sa.frame.frame.format;
                let max = if format.is_float() { 1.0 } else { ((1u32 << format.bit_depth()) - 1) as f32 };
                self.error_pending =
                    Some(kernels.error_histogram(&sa.display.codes_view, &sb.display.codes_view, key.0.region, max));
                self.error_key = Some(key);
            }
        }
        if let Some(result) = self.pending.as_ref().and_then(Pending::take) {
            self.result = Some(result);
            self.pending = None;
            self.texture = None;
        }
        if let Some(errors) = self.error_pending.as_ref().and_then(Pending::take) {
            self.errors = Some(errors);
            self.error_pending = None;
        }
        if self.pending.is_some() || self.error_pending.is_some() {
            ctx.request_repaint();
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, session: &Session) {
        if self.kernels.is_none() {
            ui.weak("Scopes need a GPU device.");
            return;
        }
        theme::row(ui, |ui| {
            let difference = session.layout == Layout::Difference;
            let kinds = ScopeKind::ALL.into_iter().filter(|k| *k != ScopeKind::Error || difference);
            theme::segmented(ui, &mut self.kind, kinds.map(|k| Segment::text(k, k.label())));
            if !difference && self.kind == ScopeKind::Error {
                self.kind = ScopeKind::Histogram;
            }
            ui.checkbox(&mut self.log, "Log scale");
            if let Some(slot) = session.slots.get(session.active) {
                theme::slot_chip(ui, session.active, true);
                ui.weak(slot.name());
            }
        });
        let Some(result) = &self.result else {
            ui.weak("Open a source to see its scopes.");
            return;
        };
        ui.horizontal_top(|ui| {
            let stats_width = 300.0;
            let scope_width = (ui.available_width() - stats_width - 12.0).max(200.0);
            let height = ui.available_height();
            ui.allocate_ui(egui::vec2(scope_width, height), |ui| match self.kind {
                ScopeKind::Histogram => {
                    ui.set_min_size(egui::vec2(scope_width, height));
                    histogram_plot(ui, result, self.names, self.log);
                }
                ScopeKind::Error => {
                    ui.set_min_size(egui::vec2(scope_width, height));
                    match &self.errors {
                        Some(errors) => error_plot(ui, errors, self.log),
                        None => {
                            ui.weak("The difference needs two sources of the same size.");
                        }
                    }
                }
                kind => {
                    let log = self.log;
                    let stale = self.texture.as_ref().is_none_or(|(_, k, l)| *k != kind || *l != log);
                    if stale {
                        let image = scope_image(result, kind, log);
                        self.texture =
                            Some((ui.ctx().load_texture("scope", image, egui::TextureOptions::NEAREST), kind, log));
                    }
                    ui.set_min_size(egui::vec2(scope_width, height));
                    if let Some((texture, _, _)) = &self.texture {
                        // Waveform columns stand for the image's width, so they fill the area;
                        // the vectorscope stays square.
                        let size = if kind == ScopeKind::Vectorscope {
                            egui::vec2(height.min(scope_width), height.min(scope_width))
                        } else {
                            egui::vec2(scope_width, height)
                        };
                        ui.image((texture.id(), size));
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| stats_ui(ui, result, self.names, self.max_code));
        });
    }
}

/// Per-channel line colors.
fn channel_color(name: &str) -> egui::Color32 {
    match name {
        "R" | "V" => egui::Color32::from_rgb(235, 80, 80),
        "G" => egui::Color32::from_rgb(90, 210, 90),
        "B" | "U" => egui::Color32::from_rgb(90, 140, 255),
        _ => egui::Color32::from_gray(220),
    }
}

/// Pixel counts, as log10(1 + n) if asked.
fn count(n: u32, log: bool) -> f64 {
    if log { (1.0 + f64::from(n)).log10() } else { f64::from(n) }
}

fn histogram_plot(ui: &mut egui::Ui, s: &Scopes, names: [&str; 3], log: bool) {
    egui_plot::Plot::new("histogram")
        .legend(egui_plot::Legend::default())
        .allow_scroll(false)
        .grid_color(theme::PLOT_GRID)
        .x_axis_label("normalized value (256 bins)")
        .y_axis_label(if log { "log₁₀(1 + pixels)" } else { "pixels" })
        .show(ui, |plot| {
            for (c, name) in names.iter().enumerate().filter(|(_, n)| **n != "–") {
                let points: Vec<[f64; 2]> =
                    s.histogram[c].iter().enumerate().map(|(i, &n)| [i as f64, count(n, log)]).collect();
                plot.line(egui_plot::Line::new(*name, points).color(channel_color(name)));
            }
        });
}

/// The difference layout's error histogram: pixels per largest channel difference in code steps.
fn error_plot(ui: &mut egui::Ui, errors: &[u32], log: bool) {
    egui_plot::Plot::new("error histogram")
        .allow_scroll(false)
        .grid_color(theme::PLOT_GRID)
        .x_axis_label("|A − B| in code steps (255 and more in the last bin)")
        .y_axis_label(if log { "log₁₀(1 + pixels)" } else { "pixels" })
        .show(ui, |plot| {
            let bars: Vec<egui_plot::Bar> = errors
                .iter()
                .enumerate()
                .map(|(i, &n)| egui_plot::Bar::new(i as f64, count(n, log)).width(1.0))
                .collect();
            plot.bar_chart(egui_plot::BarChart::new("|A − B|", bars).color(egui::Color32::from_rgb(255, 150, 40)));
        });
}

/// A waveform, parade or vectorscope as an image; counts are scaled to the busiest bin (on a log
/// scale if asked).
fn scope_image(s: &Scopes, kind: ScopeKind, log: bool) -> egui::ColorImage {
    let scale = |v: u32, max: u32| -> f32 {
        if max == 0 || v == 0 {
            return 0.0;
        }
        if log { (v as f32).ln_1p() / (max as f32).ln_1p() } else { v as f32 / max as f32 }
    };
    if kind == ScopeKind::Vectorscope {
        let max = s.vectorscope.iter().copied().max().unwrap_or(0);
        let mut pixels = Vec::with_capacity(BINS * BINS);
        for row in 0..BINS {
            // Cr grows upwards.
            let cr = BINS - 1 - row;
            for cb in 0..BINS {
                let v = scale(s.vectorscope[cr * BINS + cb], max);
                let (dx, dy) = (cb as f32 - 127.5, cr as f32 - 127.5);
                let r = dx.hypot(dy);
                // Graticule: axes and the 75 % and 100 % saturation rings.
                let grid = cb == 128 || cr == 128 || (r - 96.0).abs() < 0.6 || (r - 127.0).abs() < 0.6;
                let g = unit_to_u8(v);
                pixels.push(if v > 0.0 {
                    egui::Color32::from_rgb(g / 2, g, g / 2)
                } else if grid {
                    egui::Color32::from_gray(70)
                } else {
                    egui::Color32::from_gray(16)
                });
            }
        }
        egui::ColorImage::new([BINS, BINS], pixels)
    } else {
        let channels: Vec<usize> = if kind == ScopeKind::Parade { vec![0, 1, 2] } else { vec![0] };
        let width = BINS * channels.len();
        let mut pixels = vec![egui::Color32::from_gray(16); width * BINS];
        for (k, &c) in channels.iter().enumerate() {
            let max = s.waveform[c].iter().copied().max().unwrap_or(0);
            for level in 0..BINS {
                let row = BINS - 1 - level;
                for column in 0..BINS {
                    let v = scale(s.waveform[c][level * BINS + column], max);
                    if v > 0.0 {
                        let g = unit_to_u8(v);
                        let color = match (kind, c) {
                            (ScopeKind::Parade, 0) => egui::Color32::from_rgb(g, g / 3, g / 3),
                            (ScopeKind::Parade, 1) => egui::Color32::from_rgb(g / 3, g, g / 3),
                            (ScopeKind::Parade, _) => egui::Color32::from_rgb(g / 3, g / 3, g),
                            _ => egui::Color32::from_rgb(g / 2, g, g / 2),
                        };
                        pixels[row * width + k * BINS + column] = color;
                    } else if level % 64 == 0 {
                        pixels[row * width + k * BINS + column] = egui::Color32::from_gray(50);
                    }
                }
            }
        }
        egui::ColorImage::new([width, BINS], pixels)
    }
}

/// R-45: per-channel statistics in code values.
fn stats_ui(ui: &mut egui::Ui, s: &Scopes, names: [&str; 3], max_code: f64) {
    ui.label(egui::RichText::new(format!("{} pixels", s.pixels)).weak());
    egui::Grid::new("scope stats").num_columns(5).min_row_height(18.0).striped(true).show(ui, |ui| {
        for h in ["", "mean", "min", "max", "std dev"] {
            ui.label(egui::RichText::new(h).weak());
        }
        ui.end_row();
        for (c, name) in names.iter().enumerate().filter(|(_, n)| **n != "–") {
            let st = s.stats[c];
            #[expect(clippy::float_cmp, reason = "1.0 marks float formats exactly")]
            let code = |v: f64| if max_code == 1.0 { format!("{v:.4}") } else { format!("{:.1}", v * max_code) };
            ui.label(*name);
            ui.monospace(code(st.mean));
            ui.monospace(code(st.min));
            ui.monospace(code(st.max));
            ui.monospace(code(st.std_dev));
            ui.end_row();
        }
    });
}

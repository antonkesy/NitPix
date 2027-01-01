//! The metrics UI (R-18 to R-21, R-50, R-51): settings, the job that follows the session
//! (`crate::job`), the per-source values, worst frames and the graph.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use nitpix_core::SourceTiming;
use nitpix_media::{OpenOptions, VmafOptions};
use nitpix_metrics::Psnr;

use crate::job::{JobEvent, JobSettings, JobSource, run};
pub(crate) use crate::job::{Kernels, Roi, SlotMetrics};
use crate::session::Session;
use crate::theme;

struct Job {
    cancel: Arc<AtomicBool>,
    events: Receiver<JobEvent>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[expect(clippy::struct_excessive_bools, reason = "one switch per metric")]
pub(crate) struct Metrics {
    pub enabled: bool,
    pub vmaf: bool,
    /// MS-SSIM and FLIP cost most of the GPU time; they can be switched off.
    pub ms_ssim: bool,
    pub flip: bool,
    /// VMAF model and CAMBI (R-51).
    pub vmaf_options: VmafOptions,
    pub xpsnr: bool,
    pub delta_e: bool,
    pub roi: Option<Roi>,
    /// The metric the worst frames are listed by (R-50).
    pub worst_kind: Kind,
    /// Indexed by slot; the reference's own entry stays empty.
    pub results: Vec<SlotMetrics>,
    pub done: usize,
    pub total: usize,
    key: Option<JobSettings>,
    job: Option<Job>,
    kernels: Option<Arc<Kernels>>,
}

impl Metrics {
    pub(crate) fn new(kernels: Option<Arc<Kernels>>) -> Self {
        Self {
            enabled: true,
            vmaf: false,
            ms_ssim: true,
            flip: true,
            vmaf_options: VmafOptions::default(),
            xpsnr: false,
            delta_e: true,
            roi: None,
            worst_kind: Kind::PsnrY,
            results: Vec::new(),
            done: 0,
            total: 0,
            key: None,
            job: None,
            kernels,
        }
    }

    pub(crate) const fn running(&self) -> bool {
        self.job.is_some() && self.done < self.total
    }

    /// Starts, restarts or stops the job to match the session, and takes in new results.
    pub(crate) fn update(&mut self, session: &Session, ctx: &egui::Context) {
        let ready = session.slots.len() >= 2 && session.slots.iter().all(|s| s.timing.is_some());
        let key = (self.enabled && ready && self.kernels.is_some()).then(|| JobSettings {
            reference: session.reference,
            slots: session
                .slots
                .iter()
                .map(|s| (s.id, s.timing.as_ref().map_or(0, SourceTiming::offset_frames), s.color_override()))
                .collect(),
            roi: self.roi,
            vmaf: self.vmaf,
            vmaf_options: self.vmaf_options,
            ms_ssim: self.ms_ssim,
            flip: self.flip,
            xpsnr: self.xpsnr,
            delta_e: self.delta_e,
        });
        if key != self.key {
            self.job = None;
            self.results = vec![SlotMetrics::default(); session.slots.len()];
            (self.done, self.total) = (0, 0);
            if let (Some(key), Some(kernels)) = (&key, &self.kernels) {
                self.total = session.reference_frame_count();
                for r in &mut self.results {
                    r.frames = vec![None; self.total];
                }
                self.job = Some(start(session, key, Arc::clone(kernels), ctx.clone()));
            }
            self.key = key;
        }
        let Some(job) = &self.job else { return };
        while let Ok(event) = job.events.try_recv() {
            event.apply(&mut self.results, &mut self.done);
        }
    }
}

fn start(session: &Session, key: &JobSettings, kernels: Arc<Kernels>, ctx: egui::Context) -> Job {
    let sources: Vec<JobSource> = session
        .slots
        .iter()
        .enumerate()
        // The caller checked that every slot has its timing.
        .filter_map(|(slot, s)| {
            Some(JobSource {
                slot,
                path: s.path.clone(),
                // The copy path: metrics need the decoded samples on the CPU.
                options: OpenOptions { zero_copy: false, ..s.options },
                timing: s.timing.clone()?,
                color: s.color_override(),
            })
        })
        .collect();
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, events) = unbounded();
    let (key, stop) = (key.clone(), Arc::clone(&cancel));
    // If no thread starts, `tx` is dropped with the closure and the job ends with no results.
    let spawned = std::thread::Builder::new().name("metrics".into()).spawn(move || {
        let send = |e| {
            // The panel stops listening when the job is dropped.
            drop(tx.send(e));
            ctx.request_repaint();
        };
        if let Err(message) = run(&sources, &key, &kernels, &stop, &send) {
            tracing::warn!("metrics: {message}");
        }
    });
    if let Err(e) = spawned {
        tracing::error!("starting the metrics thread: {e}");
    }
    Job { cancel, events }
}

/// The frame metric values the panel and graph show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    PsnrY,
    PsnrAvg,
    Ssim,
    MsSsim,
    Flip,
    DeltaE,
    Vmaf,
    Cambi,
    Xpsnr,
}

impl Kind {
    pub(crate) const ALL: [Self; 9] = [
        Self::PsnrY,
        Self::PsnrAvg,
        Self::Ssim,
        Self::MsSsim,
        Self::Flip,
        Self::DeltaE,
        Self::Vmaf,
        Self::Cambi,
        Self::Xpsnr,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::PsnrY => "PSNR (first component)",
            Self::PsnrAvg => "PSNR (all components)",
            Self::Ssim => "SSIM (All)",
            Self::MsSsim => "MS-SSIM",
            Self::Flip => "FLIP (mean, lower is better)",
            Self::DeltaE => "ΔE (CIEDE2000, or ITP for HDR; lower is better)",
            Self::Vmaf => "VMAF",
            Self::Cambi => "CAMBI (banding, lower is better)",
            Self::Xpsnr => "XPSNR (first component)",
        }
    }

    /// The name in exported files.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::PsnrY => "psnr",
            Self::PsnrAvg => "psnr_avg",
            Self::Ssim => "ssim",
            Self::MsSsim => "ms_ssim",
            Self::Flip => "flip",
            Self::DeltaE => "delta_e",
            Self::Vmaf => "vmaf",
            Self::Cambi => "cambi",
            Self::Xpsnr => "xpsnr",
        }
    }

    pub(crate) const fn short(self) -> &'static str {
        match self {
            Self::PsnrY => "PSNR",
            Self::PsnrAvg => "PSNR avg",
            Self::Ssim => "SSIM",
            Self::MsSsim => "MS-SSIM",
            Self::Flip => "FLIP",
            Self::DeltaE => "ΔE",
            Self::Vmaf => "VMAF",
            Self::Cambi => "CAMBI",
            Self::Xpsnr => "XPSNR",
        }
    }

    /// The value for reference frame `n`, if computed.
    pub(crate) fn value(self, m: &SlotMetrics, n: usize) -> Option<f64> {
        match self {
            Self::Vmaf => m.vmaf.as_ref()?.as_ref().ok()?.frames.get(n).copied(),
            Self::Cambi => m.vmaf.as_ref()?.as_ref().ok()?.cambi.as_ref()?.get(n).copied(),
            Self::Xpsnr => m.xpsnr.as_ref()?.as_ref().ok()?.get(n).map(|f| f.planes[0]),
            _ => {
                let f = m.frames.get(n)?.as_ref()?;
                match self {
                    Self::PsnrY => Some(f.psnr.psnr(0)),
                    Self::PsnrAvg => Some(f.psnr.psnr_avg()),
                    Self::Ssim => Some(f.ssim.all()),
                    Self::MsSsim => f.ms_ssim,
                    Self::Flip => f.flip,
                    Self::DeltaE => f.delta_e.map(|d| d.1),
                    Self::Vmaf | Self::Cambi | Self::Xpsnr => unreachable!(),
                }
            }
        }
    }

    /// Average, min and max over the computed frames. PSNR averages come from the mean MSE
    /// (D-24); min and max are per frame.
    pub(crate) fn summary(self, m: &SlotMetrics) -> Option<(f64, f64, f64)> {
        let values: Vec<f64> = (0..m.frames.len().max(self.vmaf_len(m))).filter_map(|n| self.value(m, n)).collect();
        if values.is_empty() {
            return None;
        }
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let psnr: Vec<Psnr> = m.frames.iter().flatten().map(|f| f.psnr.clone()).collect();
        let mean = match self {
            Self::PsnrY => Psnr::mean(&psnr)?.psnr(0),
            Self::PsnrAvg => Psnr::mean(&psnr)?.psnr_avg(),
            Self::Vmaf => m.vmaf.as_ref()?.as_ref().ok()?.mean,
            _ => values.iter().sum::<f64>() / values.len() as f64,
        };
        Some((mean, min, max))
    }

    /// FLIP, ΔE and CAMBI are errors (lower is better); the others are qualities.
    pub(crate) const fn higher_is_better(self) -> bool {
        !matches!(self, Self::Flip | Self::DeltaE | Self::Cambi)
    }

    /// The `count` worst frames as (reference frame, value), worst first (R-50). Ties keep frame
    /// order; frames without a value are left out.
    pub(crate) fn worst(self, m: &SlotMetrics, count: usize) -> Vec<(usize, f64)> {
        let mut values: Vec<(usize, f64)> = (0..m.frames.len().max(self.vmaf_len(m)))
            .filter_map(|n| self.value(m, n).filter(|v| !v.is_nan()).map(|v| (n, v)))
            .collect();
        if self.higher_is_better() {
            values.sort_by(|a, b| a.1.total_cmp(&b.1));
        } else {
            values.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        values.truncate(count);
        values
    }

    /// How many frames a metric computed at the end of the job has.
    const fn vmaf_len(self, m: &SlotMetrics) -> usize {
        match (self, &m.vmaf, &m.xpsnr) {
            (Self::Vmaf | Self::Cambi, Some(Ok(v)), _) => v.frames.len(),
            (Self::Xpsnr, _, Some(Ok(x))) => x.len(),
            _ => 0,
        }
    }

    /// The value as shown: dB with two decimals, scores with four (VMAF two), "∞" for
    /// identical frames (D-25).
    pub(crate) fn format(self, v: f64) -> String {
        if v.is_infinite() {
            return "∞".into();
        }
        match self {
            Self::PsnrY | Self::PsnrAvg | Self::Xpsnr => format!("{v:.2} dB"),
            Self::Vmaf => format!("{v:.2}"),
            Self::DeltaE | Self::Cambi => format!("{v:.3}"),
            _ => format!("{v:.4}"),
        }
    }
}

/// Frames listed as the worst per source (R-50).
pub(crate) const WORST: usize = 10;

/// The Metrics section of the side panel: switches, region, progress, per-source values and the
/// worst frames. Returns a reference frame to go to.
#[expect(clippy::too_many_lines, reason = "the panel's sections top to bottom")]
pub(crate) fn panel_ui(ui: &mut egui::Ui, metrics: &mut Metrics, session: &Session) -> Option<usize> {
    if metrics.kernels.is_none() {
        ui.weak("Metrics need a GPU device.");
        return None;
    }
    ui.checkbox(&mut metrics.enabled, "Compare with the reference")
        .on_hover_text("PSNR, SSIM and MS-SSIM for every frame, against the reference source (R-18).");
    let vmaf = nitpix_media::ffmpeg::vmaf::available();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let slow = "One of the slower GPU metrics; switch it off for faster results on large frames.";
        theme::toggle(ui, &mut metrics.ms_ssim, "MS-SSIM").on_hover_text(slow);
        theme::toggle(ui, &mut metrics.flip, "FLIP").on_hover_text(slow);
        theme::toggle(ui, &mut metrics.delta_e, "ΔE")
            .on_hover_text("Mean color difference: CIEDE2000 of the shown SDR colors, ΔE ITP (BT.2124) for HDR.");
        if vmaf {
            theme::toggle(ui, &mut metrics.vmaf, "VMAF")
                .on_hover_text("libvmaf on the CPU; scores arrive when the clip is done.");
        }
        if nitpix_media::ffmpeg::xpsnr::available() {
            theme::toggle(ui, &mut metrics.xpsnr, "XPSNR")
                .on_hover_text("FFmpeg's xpsnr filter on the CPU; values arrive when the clip is done.");
        }
    });
    if !vmaf {
        ui.weak("VMAF: the loaded FFmpeg has no libvmaf filter.");
    } else if metrics.vmaf {
        ui.horizontal(|ui| {
            let options = &mut metrics.vmaf_options;
            ui.weak("VMAF model");
            egui::ComboBox::from_id_salt("vmaf model").selected_text(options.model.label()).show_ui(ui, |ui| {
                for model in nitpix_media::VmafModel::ALL {
                    ui.selectable_value(&mut options.model, model, model.label()).on_hover_text(model.version());
                }
            });
            theme::toggle(ui, &mut options.cambi, "CAMBI").on_hover_text("Banding of each source, from libvmaf.");
        });
    }
    roi_ui(ui, metrics, session);
    if session.slots.len() < 2 {
        ui.weak("Open a second source to compare.");
        return None;
    }
    if !metrics.enabled {
        return None;
    }
    let mut seek = None;
    if metrics.total > 0 {
        let fraction = metrics.done as f32 / metrics.total as f32;
        ui.add(egui::ProgressBar::new(fraction).desired_height(6.0));
        ui.weak(format!("{} / {} frames", metrics.done, metrics.total));
    }
    let frame = session.reference_frame();
    for (i, slot) in session.slots.iter().enumerate() {
        if i == session.reference {
            continue;
        }
        let Some(m) = metrics.results.get(i) else { continue };
        theme::source_heading(ui, i, &slot.name(), "");
        if let Some(error) = &m.error {
            ui.colored_label(ui.visuals().warn_fg_color, format!("No metrics: {error}"));
            continue;
        }
        egui::Grid::new(("metrics", i)).num_columns(5).min_row_height(18.0).striped(true).show(ui, |ui| {
            for h in ["", "Frame", "Average", "Min", "Max"] {
                ui.label(egui::RichText::new(h).weak());
            }
            ui.end_row();
            for kind in Kind::ALL {
                let off = match kind {
                    Kind::Vmaf => !metrics.vmaf,
                    Kind::Cambi => !(metrics.vmaf && metrics.vmaf_options.cambi),
                    Kind::Xpsnr => !metrics.xpsnr,
                    Kind::MsSsim => !metrics.ms_ssim,
                    Kind::Flip => !metrics.flip,
                    Kind::DeltaE => !metrics.delta_e,
                    _ => false,
                };
                if off {
                    continue;
                }
                ui.label(kind.short());
                let note = match kind {
                    Kind::MsSsim => m.ms_ssim_note.clone(),
                    Kind::Vmaf | Kind::Cambi => match &m.vmaf {
                        None => Some("after the last frame".into()),
                        Some(Err(e)) => Some(e.clone()),
                        Some(Ok(_)) => None,
                    },
                    Kind::Xpsnr => match &m.xpsnr {
                        None => Some("after the last frame".into()),
                        Some(Err(e)) => Some(e.clone()),
                        Some(Ok(_)) => None,
                    },
                    _ => None,
                };
                if let Some(note) = note {
                    ui.weak("—").on_hover_text(note);
                    ui.label("");
                    ui.label("");
                    ui.label("");
                } else {
                    let current = frame.and_then(|n| kind.value(m, n)).map_or_else(|| "…".into(), |v| kind.format(v));
                    ui.monospace(egui::RichText::new(current).color(theme::TEXT_STRONG));
                    if let Some((mean, min, max)) = kind.summary(m) {
                        ui.monospace(kind.format(mean));
                        ui.monospace(kind.format(min));
                        ui.monospace(kind.format(max));
                    } else {
                        ui.label("");
                        ui.label("");
                        ui.label("");
                    }
                }
                ui.end_row();
            }
        });
        let worst = metrics.worst_kind.worst(m, WORST);
        if !worst.is_empty() {
            let header = egui::CollapsingHeader::new(format!("Worst {} frames", worst.len()));
            header.id_salt(("worst", i)).icon(theme::chevron).show_unindented(ui, |ui| {
                egui::ComboBox::from_id_salt(("worst kind", i)).selected_text(metrics.worst_kind.short()).show_ui(
                    ui,
                    |ui| {
                        for k in Kind::ALL {
                            ui.selectable_value(&mut metrics.worst_kind, k, k.short());
                        }
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    for (n, v) in worst {
                        let text = format!("{n}: {}", metrics.worst_kind.format(v));
                        if ui.selectable_label(frame == Some(n), text).on_hover_text("Go to this frame").clicked() {
                            seek = Some(n);
                        }
                    }
                });
            });
        }
    }
    seek
}

/// R-21: the region the metrics cover, in reference pixels.
fn roi_ui(ui: &mut egui::Ui, metrics: &mut Metrics, session: &Session) {
    let Some([w, h]) = session.reference_size() else { return };
    let mut on = metrics.roi.is_some();
    if ui
        .checkbox(&mut on, "Region of interest")
        .on_hover_text("Metrics on a rectangle instead of the full frame.")
        .changed()
    {
        metrics.roi = on.then(|| Roi { x: w / 4, y: h / 4, w: w / 2, h: h / 2 }.snapped(w, h)).flatten();
    }
    let Some(roi) = metrics.roi else { return };
    let mut edited = roi;
    ui.horizontal(|ui| {
        ui.label("x");
        ui.add(egui::DragValue::new(&mut edited.x).range(0..=w.saturating_sub(2)));
        ui.label("y");
        ui.add(egui::DragValue::new(&mut edited.y).range(0..=h.saturating_sub(2)));
        ui.label("w");
        ui.add(egui::DragValue::new(&mut edited.w).range(2..=w));
        ui.label("h");
        ui.add(egui::DragValue::new(&mut edited.h).range(2..=h));
    });
    ui.weak("Ctrl+drag on an image to draw it. Snapped to even pixels (D-74).");
    if edited != roi {
        metrics.roi = edited.snapped(w, h);
    }
}

/// R-20: the per-frame graph of one metric for every source; a click seeks there.
pub(crate) fn graph_ui(ui: &mut egui::Ui, metrics: &Metrics, session: &mut Session, kind: &mut Kind) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("graph metric").selected_text(kind.label()).show_ui(ui, |ui| {
            for k in Kind::ALL {
                ui.selectable_value(kind, k, k.label());
            }
        });
        if metrics.running() {
            ui.spinner();
        }
    });
    let current = session.reference_frame();
    let reference = session.reference;
    let lines: Vec<(usize, String, Vec<[f64; 2]>)> = metrics
        .results
        .iter()
        .enumerate()
        .filter(|(i, m)| *i != reference && m.error.is_none())
        .map(|(i, m)| {
            let len = m.frames.len().max(kind.vmaf_len(m));
            let points =
                (0..len).filter_map(|n| kind.value(m, n).filter(|v| v.is_finite()).map(|v| [n as f64, v])).collect();
            (i, format!("{} {}", i + 1, session.slots.get(i).map_or(String::new(), super::slot::Slot::name)), points)
        })
        .collect();
    let response = egui_plot::Plot::new("metric graph")
        .legend(egui_plot::Legend::default().follow_insertion_order(true))
        .allow_scroll(false)
        .grid_color(theme::PLOT_GRID)
        .x_axis_label("reference frame")
        .show(ui, |plot| {
            for (slot, name, points) in lines {
                plot.line(egui_plot::Line::new(name, points).color(theme::source_color(slot)).width(2.0));
            }
            if let Some(n) = current {
                plot.vline(egui_plot::VLine::new("", n as f64).color(theme::TEXT_STRONG).allow_hover(false));
            }
            (plot.response().clicked()).then(|| plot.pointer_coordinate()).flatten()
        });
    if let Some(point) = response.inner {
        let last = session.reference_frame_count().saturating_sub(1);
        session.seek_frame(crate::numeric::round_clamped(point.x, last));
    }
}

/// Logs each source's averages, for scripted checks.
pub(crate) fn log_summary(metrics: &Metrics, session: &Session) {
    for (i, m) in metrics.results.iter().enumerate() {
        if i == session.reference {
            continue;
        }
        if let Some(e) = &m.error {
            tracing::info!(slot = i + 1, "metrics: {e}");
            continue;
        }
        let values: Vec<String> = Kind::ALL
            .iter()
            .filter_map(|k| k.summary(m).map(|(mean, _, _)| format!("{}={}", k.short(), k.format(mean))))
            .collect();
        tracing::info!(slot = i + 1, frames = metrics.done, "metrics: {}", values.join(" "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_50_worst_frames_by_direction() {
        use nitpix_media::VmafScores;
        let vmaf = |frames: Vec<f64>| Some(Ok(VmafScores { mean: 0.0, frames, cambi: None }));
        let m = SlotMetrics { vmaf: vmaf(vec![90.0, 40.0, 95.0, 40.0, f64::NAN, 70.0]), ..Default::default() };
        // Lowest first, ties in frame order, NaN left out.
        assert_eq!(Kind::Vmaf.worst(&m, 3), [(1, 40.0), (3, 40.0), (5, 70.0)]);
        assert_eq!(Kind::Vmaf.worst(&m, 10).len(), 5);
        assert!(Kind::PsnrY.higher_is_better() && !Kind::Flip.higher_is_better());
    }

    #[test]
    fn r_21_roi_snaps_to_even_and_clamps() {
        let r = Roi { x: 3, y: 5, w: 7, h: 300 }.snapped(101, 100).unwrap();
        assert_eq!(r, Roi { x: 2, y: 4, w: 6, h: 96 });
        // Reaching the right edge of an odd-width frame keeps the last column.
        assert_eq!(Roi { x: 90, y: 0, w: 20, h: 2 }.snapped(101, 100).unwrap().w, 11);
        assert_eq!(Roi { x: 200, y: 0, w: 4, h: 4 }.snapped(101, 100), None);
    }
}

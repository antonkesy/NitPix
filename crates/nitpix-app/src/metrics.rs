//! Metrics against the reference (R-18 to R-21, R-41, R-51): a background job decodes every
//! source again on the copy path, pairs each reference frame with the frame every other source
//! shows at the same time (D-14), and computes PSNR, SSIM, MS-SSIM, FLIP and ΔE on the GPU and, if
//! asked, VMAF (with CAMBI) through libvmaf and XPSNR through FFmpeg's filter. Results stream to
//! the UI frame by frame; VMAF, CAMBI and XPSNR arrive at the end.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use nitpix_core::{Frame, SourceTiming};
use nitpix_gpu::delta_e::DeltaEKernels;
use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::flip::FlipKernels;
use nitpix_gpu::metrics::MetricKernels;
use nitpix_media::{OpenOptions, Source, Vmaf, VmafOptions, VmafScores, Xpsnr, XpsnrFrame};
use nitpix_metrics::delta_e::DeltaEKind;
use nitpix_metrics::flip::{self, Exposures};
use nitpix_metrics::{Component, Psnr, Ssim, components};

use crate::session::Session;
use crate::slot::{ColorOverride, Gpu};

/// A region of interest in reference pixels (R-21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roi {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Roi {
    /// Snapped to even coordinates and clamped to the frame, so 4:2:0 and 4:2:2 chroma samples
    /// stay whole (D-74). `None` if nothing is left.
    pub fn snapped(self, width: u32, height: u32) -> Option<Roi> {
        let x = (self.x & !1).min(width);
        let y = (self.y & !1).min(height);
        let even = |v: u32, start: u32, full: u32| if start + v >= full { full - start } else { v & !1 };
        let (w, h) = (even(self.w, x, width), even(self.h, y, height));
        (w > 0 && h > 0).then_some(Roi { x, y, w, h })
    }
}

/// Metrics of one frame pair.
#[derive(Clone, Debug)]
pub struct FrameMetrics {
    pub psnr: Psnr,
    pub ssim: Ssim,
    /// `None` where MS-SSIM doesn't apply (RGB, too small); the reason is in [`SlotMetrics`].
    pub ms_ssim: Option<f64>,
    /// Mean FLIP: LDR-FLIP, or HDR-FLIP for PQ and HLG references (D-78).
    pub flip: Option<f64>,
    /// Mean ΔE: CIEDE2000, or ΔE ITP for PQ and HLG references (D-92).
    pub delta_e: Option<(DeltaEKind, f64)>,
}

/// Everything computed for one source against the reference.
#[derive(Clone, Debug, Default)]
pub struct SlotMetrics {
    /// Why no metrics could be computed (R-41), shown in place of the values.
    pub error: Option<String>,
    pub ms_ssim_note: Option<String>,
    /// Indexed by reference frame.
    pub frames: Vec<Option<FrameMetrics>>,
    pub vmaf: Option<Result<VmafScores, String>>,
    pub xpsnr: Option<Result<Vec<XpsnrFrame>, String>>,
}

/// What a job computes; a change restarts it.
#[derive(Clone, Debug, PartialEq)]
struct JobKey {
    reference: usize,
    /// Per slot: open id, frame offset and color override.
    slots: Vec<(u64, i64, ColorOverride)>,
    roi: Option<Roi>,
    vmaf: bool,
    vmaf_options: VmafOptions,
    ms_ssim: bool,
    flip: bool,
    xpsnr: bool,
    delta_e: bool,
}

enum JobEvent {
    Frame { slot: usize, frame: usize, metrics: Box<FrameMetrics> },
    SlotError { slot: usize, message: String },
    MsSsimNote { slot: usize, note: String },
    Vmaf { slot: usize, result: Result<VmafScores, String> },
    Xpsnr { slot: usize, result: Result<Vec<XpsnrFrame>, String> },
    Progress(usize),
}

struct Job {
    cancel: Arc<AtomicBool>,
    events: Receiver<JobEvent>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub struct Metrics {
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
    key: Option<JobKey>,
    job: Option<Job>,
    kernels: Option<Arc<Kernels>>,
}

/// The GPU work a metrics job needs, created once.
pub struct Kernels {
    pub(crate) metrics: MetricKernels,
    pub(crate) flip: FlipKernels,
    delta_e: DeltaEKernels,
    pub(crate) gpu: Gpu,
}

impl Kernels {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            metrics: MetricKernels::new(&gpu.device, &gpu.queue),
            flip: FlipKernels::new(&gpu.device, &gpu.queue),
            delta_e: DeltaEKernels::new(&gpu.device, &gpu.queue),
            gpu: gpu.clone(),
        }
    }
}

impl Metrics {
    pub fn new(kernels: Option<Arc<Kernels>>) -> Self {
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

    pub fn running(&self) -> bool {
        self.job.is_some() && self.done < self.total
    }

    /// Starts, restarts or stops the job to match the session, and takes in new results.
    pub fn update(&mut self, session: &Session, ctx: &egui::Context) {
        let ready = session.slots.len() >= 2 && session.slots.iter().all(|s| s.timing.is_some());
        let key = (self.enabled && ready && self.kernels.is_some()).then(|| JobKey {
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
                self.job = Some(start(session, key, kernels.clone(), ctx.clone()));
            }
            self.key = key;
        }
        let Some(job) = &self.job else { return };
        while let Ok(event) = job.events.try_recv() {
            match event {
                JobEvent::Frame { slot, frame, metrics } => {
                    if let Some(f) = self.results.get_mut(slot).and_then(|r| r.frames.get_mut(frame)) {
                        *f = Some(*metrics);
                    }
                }
                JobEvent::SlotError { slot, message } => self.results[slot].error = Some(message),
                JobEvent::MsSsimNote { slot, note } => self.results[slot].ms_ssim_note = Some(note),
                JobEvent::Vmaf { slot, result } => self.results[slot].vmaf = Some(result),
                JobEvent::Xpsnr { slot, result } => self.results[slot].xpsnr = Some(result),
                JobEvent::Progress(done) => self.done = done,
            }
        }
    }
}

/// One source as the job opens it.
struct JobSource {
    slot: usize,
    path: PathBuf,
    options: OpenOptions,
    timing: SourceTiming,
    color: ColorOverride,
}

fn start(session: &Session, key: &JobKey, kernels: Arc<Kernels>, ctx: egui::Context) -> Job {
    let sources: Vec<JobSource> = session
        .slots
        .iter()
        .enumerate()
        .map(|(slot, s)| JobSource {
            slot,
            path: s.path.clone(),
            // The copy path: metrics need the decoded samples on the CPU.
            options: OpenOptions { zero_copy: false, ..s.options.clone() },
            timing: s.timing.clone().expect("checked by the caller"),
            color: s.color_override(),
        })
        .collect();
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, events) = unbounded();
    let (key, stop) = (key.clone(), cancel.clone());
    std::thread::Builder::new()
        .name("metrics".into())
        .spawn(move || {
            let send = |e| {
                let _ = tx.send(e);
                ctx.request_repaint();
            };
            if let Err(message) = run(&sources, &key, &kernels, &stop, &send) {
                tracing::warn!("metrics: {message}");
            }
        })
        .expect("spawning the metrics thread");
    Job { cancel, events }
}

/// A decoded (and cropped) frame with its components, or why not.
type Prefetched = Result<(Frame, Vec<Component>), String>;

/// Decodes frames `numbers` of `source` in order on a thread of its own, a few ahead, so
/// decoding overlaps the GPU work. The thread ends when the receiver is dropped.
fn prefetch(mut source: Source, numbers: Vec<usize>, roi: Option<Roi>) -> Receiver<Prefetched> {
    let (tx, rx) = crossbeam_channel::bounded(3);
    std::thread::Builder::new()
        .name("metrics decode".into())
        .spawn(move || {
            for n in numbers {
                let frame = source.frame(n).map_err(|e| e.to_string()).and_then(|f| match roi {
                    Some(r) => f.frame.crop(r.x, r.y, r.w, r.h).map_err(|e| e.to_string()),
                    None => Ok(f.frame),
                });
                let item = frame.and_then(|f| components(&f).map(|c| (f, c)).map_err(|e| e.to_string()));
                let failed = item.is_err();
                if tx.send(item).is_err() || failed {
                    return;
                }
            }
        })
        .expect("spawning a metrics decode thread");
    rx
}

/// A source being compared with the reference.
struct Compared {
    slot: usize,
    frames: Receiver<Prefetched>,
    vmaf: Option<Vmaf>,
    xpsnr: Option<Xpsnr>,
    ms_ssim: bool,
    failed: bool,
}

fn run(
    sources: &[JobSource],
    key: &JobKey,
    kernels: &Kernels,
    cancel: &AtomicBool,
    send: &impl Fn(JobEvent),
) -> Result<(), String> {
    let (reference, roi, vmaf) = (key.reference, key.roi, key.vmaf);
    let open = |s: &JobSource| Source::open(&s.path, s.options.clone()).map_err(|e| e.to_string());
    let converter = DisplayConverter::new(&kernels.gpu.device, &kernels.gpu.queue);
    let ppd = flip::default_ppd();
    // FLIP and ΔE compare what is shown: the display path's working light (D-78, D-92).
    let shown = |frame: &Frame, color: &ColorOverride| converter.convert(frame, &color.apply(frame.color));
    let reference = &sources[reference];
    let ref_source = open(reference)?;
    let ref_size = (ref_source.info().video.width, ref_source.info().video.height);
    let frame_count = ref_source.frame_count();

    let started = std::time::Instant::now();
    let mut compared = Vec::new();
    for s in sources.iter().filter(|s| s.slot != reference.slot) {
        let error = |message: String| send(JobEvent::SlotError { slot: s.slot, message });
        let source = match open(s) {
            Ok(source) => source,
            Err(e) => {
                error(e);
                continue;
            }
        };
        let size = (source.info().video.width, source.info().video.height);
        if size != ref_size {
            // R-41: no metrics between different resolutions.
            error(format!("different sizes: {}×{} vs. {}×{}", size.0, size.1, ref_size.0, ref_size.1));
            continue;
        }
        // The frame shown at each reference frame's time (D-14).
        let numbers = (0..frame_count).map(|n| s.timing.frame_at(reference.timing.time_of(n))).collect();
        let frames = prefetch(source, numbers, roi);
        compared.push(Compared { slot: s.slot, frames, vmaf: None, xpsnr: None, ms_ssim: true, failed: false });
    }

    let ref_frames = prefetch(ref_source, (0..frame_count).collect(), roi);
    for n in 0..frame_count {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (ref_frame, ref_components) =
            ref_frames.recv().map_err(|_| "the reference decoder stopped".to_owned())??;
        let ref_gpu = kernels.metrics.upload(&ref_components);
        let ref_shown = if key.flip || key.delta_e { shown(&ref_frame, &reference.color) } else { None };
        let ref_hdr = ref_shown.as_ref().is_some_and(|d| d.conversion.is_hdr());
        let (w, h) = (ref_frame.width, ref_frame.height);
        let ref_linear =
            ref_shown.as_ref().filter(|_| key.flip).map(|d| kernels.flip.from_working(&d.working_view, w, h));
        let exposures = match &ref_linear {
            Some(rgb) if ref_hdr => Some(Exposures::of(&kernels.flip.download(rgb))),
            _ => None,
        };
        let delta_e_kind = if ref_hdr { DeltaEKind::Itp } else { DeltaEKind::Ciede2000 };
        for c in compared.iter_mut().filter(|c| !c.failed) {
            let color = sources.iter().find(|s| s.slot == c.slot).map_or_else(ColorOverride::default, |s| s.color);
            let result = (|| -> Result<FrameMetrics, String> {
                let (frame, components) = c.frames.recv().map_err(|_| "the decoder stopped".to_owned())??;
                let gpu = kernels.metrics.upload(&components);
                let psnr = kernels.metrics.psnr(&ref_gpu, &gpu).map_err(|e| e.to_string())?;
                let ssim = kernels.metrics.ssim(&ref_gpu, &gpu).map_err(|e| e.to_string())?;
                let test_shown = ref_shown.as_ref().and_then(|_| shown(&frame, &color));
                let flip = match (&ref_linear, &test_shown) {
                    (Some(r), Some(d)) => {
                        let d = kernels.flip.from_working(&d.working_view, w, h);
                        Some(match exposures {
                            Some(e) => kernels.flip.hdr(r, &d, ppd, e),
                            None => kernels.flip.ldr(r, &d, ppd),
                        })
                    }
                    _ => None,
                };
                let delta_e = match (&ref_shown, &test_shown) {
                    (Some(r), Some(d)) if key.delta_e => {
                        Some((delta_e_kind, kernels.delta_e.mean(&r.working_view, &d.working_view, w, h, delta_e_kind)))
                    }
                    _ => None,
                };
                let ms_ssim = if c.ms_ssim && key.ms_ssim {
                    match kernels.metrics.ms_ssim(&ref_gpu, &gpu) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            c.ms_ssim = false;
                            send(JobEvent::MsSsimNote { slot: c.slot, note: e.to_string() });
                            None
                        }
                    }
                } else {
                    None
                };
                if key.xpsnr && n == 0 {
                    match Xpsnr::new(frame.width, frame.height, frame.format) {
                        Ok(x) => c.xpsnr = Some(x),
                        Err(e) => send(JobEvent::Xpsnr { slot: c.slot, result: Err(e.to_string()) }),
                    }
                }
                if let Some(x) = c.xpsnr.as_mut()
                    && let Err(e) = x.push(&frame, &ref_frame)
                {
                    c.xpsnr = None;
                    send(JobEvent::Xpsnr { slot: c.slot, result: Err(e.to_string()) });
                }
                if vmaf && n == 0 {
                    match Vmaf::new(frame.width, frame.height, frame.format, 0, key.vmaf_options) {
                        Ok(v) => c.vmaf = Some(v),
                        Err(e) => send(JobEvent::Vmaf { slot: c.slot, result: Err(e.to_string()) }),
                    }
                }
                if let Some(v) = c.vmaf.as_mut()
                    && let Err(e) = v.push(&frame, &ref_frame)
                {
                    c.vmaf = None;
                    send(JobEvent::Vmaf { slot: c.slot, result: Err(e.to_string()) });
                }
                Ok(FrameMetrics { psnr, ssim, ms_ssim, flip, delta_e })
            })();
            match result {
                Ok(metrics) => send(JobEvent::Frame { slot: c.slot, frame: n, metrics: Box::new(metrics) }),
                Err(message) => {
                    c.failed = true;
                    send(JobEvent::SlotError { slot: c.slot, message });
                }
            }
        }
        send(JobEvent::Progress(n + 1));
    }
    let seconds = started.elapsed().as_secs_f64();
    let frames = frame_count;
    tracing::info!(
        frames,
        seconds = format!("{seconds:.2}"),
        fps = format!("{:.1}", frames as f64 / seconds),
        "metrics computed"
    );
    for c in &mut compared {
        if let Some(v) = c.vmaf.take() {
            send(JobEvent::Vmaf { slot: c.slot, result: v.finish().map_err(|e| e.to_string()) });
        }
        if let Some(x) = c.xpsnr.take() {
            send(JobEvent::Xpsnr { slot: c.slot, result: x.finish().map_err(|e| e.to_string()) });
        }
    }
    Ok(())
}

/// The frame metric values the panel and graph show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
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
    pub const ALL: [Kind; 9] = [
        Kind::PsnrY,
        Kind::PsnrAvg,
        Kind::Ssim,
        Kind::MsSsim,
        Kind::Flip,
        Kind::DeltaE,
        Kind::Vmaf,
        Kind::Cambi,
        Kind::Xpsnr,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::PsnrY => "PSNR (first component)",
            Kind::PsnrAvg => "PSNR (all components)",
            Kind::Ssim => "SSIM (All)",
            Kind::MsSsim => "MS-SSIM",
            Kind::Flip => "FLIP (mean, lower is better)",
            Kind::DeltaE => "ΔE (CIEDE2000, or ITP for HDR; lower is better)",
            Kind::Vmaf => "VMAF",
            Kind::Cambi => "CAMBI (banding, lower is better)",
            Kind::Xpsnr => "XPSNR (first component)",
        }
    }

    /// The name in exported files.
    pub fn key(self) -> &'static str {
        match self {
            Kind::PsnrY => "psnr",
            Kind::PsnrAvg => "psnr_avg",
            Kind::Ssim => "ssim",
            Kind::MsSsim => "ms_ssim",
            Kind::Flip => "flip",
            Kind::DeltaE => "delta_e",
            Kind::Vmaf => "vmaf",
            Kind::Cambi => "cambi",
            Kind::Xpsnr => "xpsnr",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Kind::PsnrY => "PSNR",
            Kind::PsnrAvg => "PSNR avg",
            Kind::Ssim => "SSIM",
            Kind::MsSsim => "MS-SSIM",
            Kind::Flip => "FLIP",
            Kind::DeltaE => "ΔE",
            Kind::Vmaf => "VMAF",
            Kind::Cambi => "CAMBI",
            Kind::Xpsnr => "XPSNR",
        }
    }

    /// The value for reference frame `n`, if computed.
    pub fn value(self, m: &SlotMetrics, n: usize) -> Option<f64> {
        match self {
            Kind::Vmaf => m.vmaf.as_ref()?.as_ref().ok()?.frames.get(n).copied(),
            Kind::Cambi => m.vmaf.as_ref()?.as_ref().ok()?.cambi.as_ref()?.get(n).copied(),
            Kind::Xpsnr => m.xpsnr.as_ref()?.as_ref().ok()?.get(n).map(|f| f.planes[0]),
            _ => {
                let f = m.frames.get(n)?.as_ref()?;
                match self {
                    Kind::PsnrY => Some(f.psnr.psnr(0)),
                    Kind::PsnrAvg => Some(f.psnr.psnr_avg()),
                    Kind::Ssim => Some(f.ssim.all()),
                    Kind::MsSsim => f.ms_ssim,
                    Kind::Flip => f.flip,
                    Kind::DeltaE => f.delta_e.map(|d| d.1),
                    Kind::Vmaf | Kind::Cambi | Kind::Xpsnr => unreachable!(),
                }
            }
        }
    }

    /// Average, min and max over the computed frames. PSNR averages come from the mean MSE
    /// (D-24); min and max are per frame.
    pub fn summary(self, m: &SlotMetrics) -> Option<(f64, f64, f64)> {
        let values: Vec<f64> = (0..m.frames.len().max(self.vmaf_len(m))).filter_map(|n| self.value(m, n)).collect();
        if values.is_empty() {
            return None;
        }
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let psnr: Vec<Psnr> = m.frames.iter().flatten().map(|f| f.psnr.clone()).collect();
        let mean = match self {
            Kind::PsnrY => Psnr::mean(&psnr)?.psnr(0),
            Kind::PsnrAvg => Psnr::mean(&psnr)?.psnr_avg(),
            Kind::Vmaf => m.vmaf.as_ref()?.as_ref().ok()?.mean,
            _ => values.iter().sum::<f64>() / values.len() as f64,
        };
        Some((mean, min, max))
    }

    /// FLIP, ΔE and CAMBI are errors (lower is better); the others are qualities.
    pub fn higher_is_better(self) -> bool {
        !matches!(self, Kind::Flip | Kind::DeltaE | Kind::Cambi)
    }

    /// The `count` worst frames as (reference frame, value), worst first (R-50). Ties keep frame
    /// order; frames without a value are left out.
    pub fn worst(self, m: &SlotMetrics, count: usize) -> Vec<(usize, f64)> {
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
    fn vmaf_len(self, m: &SlotMetrics) -> usize {
        match (self, &m.vmaf, &m.xpsnr) {
            (Kind::Vmaf | Kind::Cambi, Some(Ok(v)), _) => v.frames.len(),
            (Kind::Xpsnr, _, Some(Ok(x))) => x.len(),
            _ => 0,
        }
    }

    /// The value as shown: dB with two decimals, scores with four (VMAF two), "∞" for
    /// identical frames (D-25).
    pub fn format(self, v: f64) -> String {
        if v.is_infinite() {
            return "∞".into();
        }
        match self {
            Kind::PsnrY | Kind::PsnrAvg | Kind::Xpsnr => format!("{v:.2} dB"),
            Kind::Vmaf => format!("{v:.2}"),
            Kind::DeltaE | Kind::Cambi => format!("{v:.3}"),
            _ => format!("{v:.4}"),
        }
    }
}

/// Frames listed as the worst per source (R-50).
pub const WORST: usize = 10;

/// The Metrics section of the side panel: switches, region, progress, per-source values and the
/// worst frames. Returns a reference frame to go to.
pub fn panel_ui(ui: &mut egui::Ui, metrics: &mut Metrics, session: &Session) -> Option<usize> {
    if metrics.kernels.is_none() {
        ui.weak("Metrics need a GPU device.");
        return None;
    }
    ui.checkbox(&mut metrics.enabled, "Compare with the reference")
        .on_hover_text("PSNR, SSIM and MS-SSIM for every frame, against the reference source (R-18).");
    ui.horizontal(|ui| {
        ui.checkbox(&mut metrics.ms_ssim, "MS-SSIM");
        ui.checkbox(&mut metrics.flip, "FLIP");
        ui.checkbox(&mut metrics.delta_e, "ΔE")
            .on_hover_text("Mean color difference: CIEDE2000 of the shown SDR colors, ΔE ITP (BT.2124) for HDR.");
    })
    .response
    .on_hover_text("The slowest GPU metrics; switch them off for faster results on large frames.");
    if nitpix_media::ffmpeg::vmaf::available() {
        ui.horizontal(|ui| {
            ui.checkbox(&mut metrics.vmaf, "VMAF")
                .on_hover_text("libvmaf on the CPU; scores arrive when the clip is done.");
            ui.add_enabled_ui(metrics.vmaf, |ui| {
                let options = &mut metrics.vmaf_options;
                egui::ComboBox::from_id_salt("vmaf model").selected_text(options.model.label()).show_ui(ui, |ui| {
                    for model in nitpix_media::VmafModel::ALL {
                        ui.selectable_value(&mut options.model, model, model.label()).on_hover_text(model.version());
                    }
                });
                ui.checkbox(&mut options.cambi, "CAMBI").on_hover_text("Banding of each source, from libvmaf.");
            });
        });
    } else {
        ui.weak("VMAF: the loaded FFmpeg has no libvmaf filter.");
    }
    if nitpix_media::ffmpeg::xpsnr::available() {
        ui.checkbox(&mut metrics.xpsnr, "XPSNR")
            .on_hover_text("FFmpeg's xpsnr filter on the CPU; values arrive when the clip is done.");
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
        ui.add(egui::ProgressBar::new(fraction).text(format!("{} / {} frames", metrics.done, metrics.total)));
    }
    let frame = session.reference_frame();
    for (i, slot) in session.slots.iter().enumerate() {
        if i == session.reference {
            continue;
        }
        let Some(m) = metrics.results.get(i) else { continue };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong(format!("{}", i + 1));
            ui.label(egui::RichText::new(slot.name()).weak());
        });
        if let Some(error) = &m.error {
            ui.colored_label(ui.visuals().warn_fg_color, format!("No metrics: {error}"));
            continue;
        }
        egui::Grid::new(("metrics", i)).num_columns(5).striped(true).show(ui, |ui| {
            for h in ["", "frame", "average", "min", "max"] {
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
                    let current = frame.and_then(|n| kind.value(m, n)).map_or("…".into(), |v| kind.format(v));
                    ui.monospace(current);
                    match kind.summary(m) {
                        Some((mean, min, max)) => {
                            ui.monospace(kind.format(mean));
                            ui.monospace(kind.format(min));
                            ui.monospace(kind.format(max));
                        }
                        None => {
                            ui.label("");
                            ui.label("");
                            ui.label("");
                        }
                    }
                }
                ui.end_row();
            }
        });
        let worst = metrics.worst_kind.worst(m, WORST);
        if !worst.is_empty() {
            egui::CollapsingHeader::new(format!("Worst {} frames", worst.len())).id_salt(("worst", i)).show(ui, |ui| {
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
pub fn graph_ui(ui: &mut egui::Ui, metrics: &Metrics, session: &mut Session, kind: &mut Kind) {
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
    let lines: Vec<(String, Vec<[f64; 2]>)> = metrics
        .results
        .iter()
        .enumerate()
        .filter(|(i, m)| *i != reference && m.error.is_none())
        .map(|(i, m)| {
            let len = m.frames.len().max(kind.vmaf_len(m));
            let points =
                (0..len).filter_map(|n| kind.value(m, n).filter(|v| v.is_finite()).map(|v| [n as f64, v])).collect();
            (format!("{} {}", i + 1, session.slots.get(i).map_or(String::new(), |s| s.name())), points)
        })
        .collect();
    let response = egui_plot::Plot::new("metric graph")
        .legend(egui_plot::Legend::default())
        .allow_scroll(false)
        .x_axis_label("reference frame")
        .show(ui, |plot| {
            for (name, points) in lines {
                plot.line(egui_plot::Line::new(name, points));
            }
            if let Some(n) = current {
                plot.vline(egui_plot::VLine::new("current", n as f64));
            }
            (plot.response().clicked()).then(|| plot.pointer_coordinate()).flatten()
        });
    if let Some(point) = response.inner {
        let last = session.reference_frame_count().saturating_sub(1);
        session.seek_frame((point.x.round().max(0.0) as usize).min(last));
    }
}

/// Logs each source's averages, for scripted checks.
pub fn log_summary(metrics: &Metrics, session: &Session) {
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

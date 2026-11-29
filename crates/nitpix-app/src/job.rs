//! The metrics job (R-18 to R-21, R-41, R-51), without any UI: the app runs it on a thread that
//! follows the session (`crate::metrics`), the command line in the foreground (R-53).
//!
//! It decodes every source again on the copy path, pairs each reference frame with the frame every
//! other source shows at the same time (D-14), and computes PSNR, SSIM, MS-SSIM, FLIP and ΔE on
//! the GPU and, if asked, VMAF (with CAMBI) through libvmaf and XPSNR through FFmpeg's filter.
//! Results stream out frame by frame; VMAF, CAMBI and XPSNR arrive at the end.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::Receiver;
use nitpix_core::{Frame, SourceTiming};
use nitpix_gpu::delta_e::DeltaEKernels;
use nitpix_gpu::display::DisplayConverter;
use nitpix_gpu::flip::FlipKernels;
use nitpix_gpu::metrics::MetricKernels;
use nitpix_media::{AnySource, OpenOptions, Vmaf, VmafOptions, VmafScores, Xpsnr, XpsnrFrame};
use nitpix_metrics::delta_e::DeltaEKind;
use nitpix_metrics::flip::{self, Exposures};
use nitpix_metrics::{Component, Psnr, Ssim, components};

use crate::slot::{ColorOverride, Gpu};

/// A region of interest in reference pixels (R-21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Roi {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Roi {
    /// Snapped to even coordinates and clamped to the frame, so 4:2:0 and 4:2:2 chroma samples
    /// stay whole (D-74). `None` if nothing is left.
    pub(crate) fn snapped(self, width: u32, height: u32) -> Option<Self> {
        let x = (self.x & !1).min(width);
        let y = (self.y & !1).min(height);
        let even = |v: u32, start: u32, full: u32| if start + v >= full { full - start } else { v & !1 };
        let (w, h) = (even(self.w, x, width), even(self.h, y, height));
        (w > 0 && h > 0).then_some(Self { x, y, w, h })
    }
}

/// Metrics of one frame pair.
#[derive(Clone, Debug)]
pub(crate) struct FrameMetrics {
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
pub(crate) struct SlotMetrics {
    /// Why no metrics could be computed (R-41), shown in place of the values.
    pub error: Option<String>,
    pub ms_ssim_note: Option<String>,
    /// Indexed by reference frame.
    pub frames: Vec<Option<FrameMetrics>>,
    pub vmaf: Option<Result<VmafScores, String>>,
    pub xpsnr: Option<Result<Vec<XpsnrFrame>, String>>,
}

/// What a job computes; in the app, a change restarts it.
#[derive(Clone, Debug, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "one switch per metric")]
pub(crate) struct JobSettings {
    /// Index of the reference in the job's sources.
    pub reference: usize,
    /// Per slot: open id, frame offset and color override (only compared, to restart the job).
    pub slots: Vec<(u64, i64, ColorOverride)>,
    pub roi: Option<Roi>,
    pub vmaf: bool,
    pub vmaf_options: VmafOptions,
    pub ms_ssim: bool,
    pub flip: bool,
    pub xpsnr: bool,
    pub delta_e: bool,
}

pub(crate) enum JobEvent {
    Frame { slot: usize, frame: usize, metrics: Box<FrameMetrics> },
    SlotError { slot: usize, message: String },
    MsSsimNote { slot: usize, note: String },
    Vmaf { slot: usize, result: Result<VmafScores, String> },
    Xpsnr { slot: usize, result: Result<Vec<XpsnrFrame>, String> },
    Progress(usize),
}

impl JobEvent {
    /// Takes the event into `results` (indexed by slot) and the count of frames done.
    pub(crate) fn apply(self, results: &mut [SlotMetrics], done: &mut usize) {
        match self {
            Self::Frame { slot, frame, metrics } => {
                if let Some(f) = results.get_mut(slot).and_then(|r| r.frames.get_mut(frame)) {
                    *f = Some(*metrics);
                }
            }
            Self::SlotError { slot, message } => results[slot].error = Some(message),
            Self::MsSsimNote { slot, note } => results[slot].ms_ssim_note = Some(note),
            Self::Vmaf { slot, result } => results[slot].vmaf = Some(result),
            Self::Xpsnr { slot, result } => results[slot].xpsnr = Some(result),
            Self::Progress(n) => *done = n,
        }
    }
}

/// The GPU work a metrics job needs, created once.
pub(crate) struct Kernels {
    pub(crate) metrics: MetricKernels,
    pub(crate) flip: FlipKernels,
    pub(crate) delta_e: DeltaEKernels,
    pub(crate) gpu: Gpu,
}

impl Kernels {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        Self {
            metrics: MetricKernels::new(&gpu.device, &gpu.queue),
            flip: FlipKernels::new(&gpu.device, &gpu.queue),
            delta_e: DeltaEKernels::new(&gpu.device, &gpu.queue),
            gpu: gpu.clone(),
        }
    }
}

/// One source as the job opens it.
pub(crate) struct JobSource {
    pub slot: usize,
    pub path: PathBuf,
    pub options: OpenOptions,
    pub timing: SourceTiming,
    pub color: ColorOverride,
}

/// A decoded (and cropped) frame with its components, or why not.
type Prefetched = Result<(Frame, Vec<Component>), String>;

/// Decodes frames `numbers` of `source` in order on a thread of its own, a few ahead, so
/// decoding overlaps the GPU work. The thread ends when the receiver is dropped.
fn prefetch(mut source: AnySource, numbers: Vec<usize>, roi: Option<Roi>) -> Receiver<Prefetched> {
    let (tx, rx) = crossbeam_channel::bounded(3);
    // If no thread starts, `tx` is dropped with the closure and the job reports a stopped decoder.
    let spawned = std::thread::Builder::new().name("metrics decode".into()).spawn(move || {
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
    });
    if let Err(e) = spawned {
        tracing::error!("starting a metrics decode thread: {e}");
    }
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

/// Runs the job; `send` gets the results as they come. Returns early when `cancel` is set.
#[expect(clippy::too_many_lines, reason = "the per-frame loop over every metric, in one place")]
pub(crate) fn run(
    sources: &[JobSource],
    key: &JobSettings,
    kernels: &Kernels,
    cancel: &AtomicBool,
    send: &impl Fn(JobEvent),
) -> Result<(), String> {
    let (reference, roi, vmaf) = (key.reference, key.roi, key.vmaf);
    let open = |s: &JobSource| AnySource::open(&s.path, s.options).map_err(|e| e.to_string());
    let converter = DisplayConverter::new(&kernels.gpu.device, &kernels.gpu.queue);
    let ppd = flip::default_ppd();
    // FLIP and ΔE compare what is shown: the display path's working light (D-78, D-92).
    let shown = |frame: &Frame, color: &ColorOverride| converter.convert(frame, color.apply(frame.color));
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
            ref_frames.recv().map_err(|e| format!("the reference decoder stopped ({e})"))??;
        let ref_gpu = kernels.metrics.upload(&ref_components);
        let ref_shown = if key.flip || key.delta_e { shown(&ref_frame, &reference.color) } else { None };
        let ref_hdr = ref_shown.as_ref().is_some_and(|d| d.conversion.is_hdr());
        let (w, h) = (ref_frame.width, ref_frame.height);
        let ref_linear =
            ref_shown.as_ref().filter(|_| key.flip).map(|d| kernels.flip.rgb_from_working(&d.working_view, w, h));
        let exposures = match &ref_linear {
            Some(rgb) if ref_hdr => Some(Exposures::of(&kernels.flip.download(rgb).map_err(|e| e.to_string())?)),
            _ => None,
        };
        let delta_e_kind = if ref_hdr { DeltaEKind::Itp } else { DeltaEKind::Ciede2000 };
        for c in compared.iter_mut().filter(|c| !c.failed) {
            let color = sources.iter().find(|s| s.slot == c.slot).map_or_else(ColorOverride::default, |s| s.color);
            let result = (|| -> Result<FrameMetrics, String> {
                let (frame, components) = c.frames.recv().map_err(|e| format!("the decoder stopped ({e})"))??;
                let gpu = kernels.metrics.upload(&components);
                let psnr = kernels.metrics.psnr(&ref_gpu, &gpu).map_err(|e| e.to_string())?;
                let ssim = kernels.metrics.ssim(&ref_gpu, &gpu).map_err(|e| e.to_string())?;
                let test_shown = ref_shown.as_ref().and_then(|_| shown(&frame, &color));
                let flip = match (&ref_linear, &test_shown) {
                    (Some(r), Some(d)) => {
                        let d = kernels.flip.rgb_from_working(&d.working_view, w, h);
                        let mean =
                            exposures.map_or_else(|| kernels.flip.ldr(r, &d, ppd), |e| kernels.flip.hdr(r, &d, ppd, e));
                        Some(mean.map_err(|e| e.to_string())?)
                    }
                    _ => None,
                };
                let delta_e = match (&ref_shown, &test_shown) {
                    (Some(r), Some(d)) if key.delta_e => {
                        let mean = kernels.delta_e.mean(&r.working_view, &d.working_view, w, h, delta_e_kind);
                        Some((delta_e_kind, mean.map_err(|e| e.to_string())?))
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

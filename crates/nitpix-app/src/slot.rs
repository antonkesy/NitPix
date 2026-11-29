//! One loaded source: its decode thread, the frame on screen and how it lines up with the
//! reference (R-04, R-12, R-40).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui;
use nitpix_core::colorimetry::HDR_WHITE_NITS;
use nitpix_core::{ColorInfo, ColorRange, GpuHandle, Matrix, Primaries, SourceTiming, Transfer};
use nitpix_gpu::display::{DisplayConverter, DisplayTexture};
use nitpix_media::{Command, DecodedFrame, Event, FrameIndex, MediaInfo, OpenOptions, SourceWorker};

/// Frames kept ready for display while playing; the decode thread's own queue holds more.
const PLAYBACK_BUFFER: usize = 3;

/// The GPU objects frames are converted with.
#[derive(Clone)]
pub(crate) struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub(crate) struct Shown {
    pub frame: DecodedFrame,
    pub display: DisplayTexture,
}

/// Manual alignment against the reference (R-40), on top of the automatic size ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Align {
    /// Extra scale factor (1 = sizes matched by width ratio only).
    pub scale: f32,
    /// Shift in reference pixels.
    pub offset: [f32; 2],
}

impl Default for Align {
    fn default() -> Self {
        Self { scale: 1.0, offset: [0.0, 0.0] }
    }
}

/// The user's color description for a source, overriding the file's tags field by field (R-16).
/// `None` keeps what the file says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ColorOverride {
    pub primaries: Option<Primaries>,
    pub transfer: Option<Transfer>,
    pub matrix: Option<Matrix>,
    pub range: Option<ColorRange>,
}

impl ColorOverride {
    pub(crate) fn apply(self, color: ColorInfo) -> ColorInfo {
        ColorInfo {
            primaries: self.primaries.unwrap_or(color.primaries),
            transfer: self.transfer.unwrap_or(color.transfer),
            matrix: self.matrix.unwrap_or(color.matrix),
            range: self.range.unwrap_or(color.range),
            chroma_location: color.chroma_location,
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self == Self::default()
    }
}

pub(crate) struct Slot {
    pub path: PathBuf,
    /// How the file was opened, so the metrics job can open it again.
    pub options: OpenOptions,
    /// Unique per opened file: tells the metrics job when a slot was reopened.
    pub id: u64,
    /// A frame offset to apply once the source has opened (from a session file, R-23).
    pub pending_offset: Option<i64>,
    pub info: Option<MediaInfo>,
    pub timing: Option<SourceTiming>,
    /// Every frame's packet size and key flag (R-48).
    pub index: Option<Arc<FrameIndex>>,
    pub error: Option<String>,
    pub shown: Option<Shown>,
    pub align: Align,
    worker: SourceWorker,
    generation: u64,
    /// The frame last asked for with `Show`, so unchanged requests aren't resent.
    requested: Option<usize>,
    playing: bool,
    /// Decoded frames waiting for their time while playing.
    queue: VecDeque<(DecodedFrame, Option<GpuHandle>)>,
    /// Frames shown while playing, for scripted checks.
    presented: u64,
    /// Shared with the decode thread, which converts frames with it.
    color_override: Arc<Mutex<ColorOverride>>,
    /// A CPU copy of the shown frame for the inspector, when frames stay on the GPU (M3a).
    pub cpu_frame: Option<DecodedFrame>,
    /// The frame number a CPU copy was last asked for.
    cpu_requested: Option<usize>,
}

impl Slot {
    pub(crate) fn open(path: PathBuf, options: OpenOptions, gpu: &Gpu, ctx: &egui::Context) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

        let converter = DisplayConverter::new(&gpu.device, &gpu.queue);
        let color_override = Arc::new(Mutex::new(ColorOverride::default()));
        let shared = Arc::clone(&color_override);
        let hook = Box::new(move |frame: &DecodedFrame| {
            let color = shared.lock().map_or(frame.frame.color, |o| o.apply(frame.frame.color));
            converter.convert(&frame.frame, color).map(GpuHandle::new)
        });
        let repaint = ctx.clone();
        let worker = SourceWorker::spawn(path.clone(), options, Some(hook), move || repaint.request_repaint());
        Self {
            path,
            options,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            pending_offset: None,
            info: None,
            timing: None,
            index: None,
            error: None,
            shown: None,
            align: Align::default(),
            worker,
            generation: 0,
            requested: None,
            playing: false,
            queue: VecDeque::new(),
            presented: 0,
            color_override,
            cpu_frame: None,
            cpu_requested: None,
        }
    }

    pub(crate) fn name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Size of the source's frames, once known.
    pub(crate) fn size(&self) -> Option<[u32; 2]> {
        self.info.as_ref().map(|i| [i.video.width, i.video.height])
    }

    pub(crate) fn frame_duration(&self) -> f64 {
        let rate = self.info.as_ref().and_then(|i| i.video.avg_frame_rate).map_or(25.0, nitpix_core::Rational::as_f64);
        1.0 / rate.max(1.0)
    }

    /// Shows exactly frame `number` (scrub, step). Stops playback.
    pub(crate) fn show(&mut self, number: usize) {
        self.playing = false;
        if self.requested == Some(number) && self.queue.is_empty() {
            return;
        }
        self.requested = Some(number);
        self.restart(Command::Show { number });
    }

    pub(crate) fn color_override(&self) -> ColorOverride {
        self.color_override.lock().map(|o| *o).unwrap_or_default()
    }

    /// Changes the color override and converts the shown frame again (R-16).
    pub(crate) fn set_color_override(&mut self, value: ColorOverride) {
        if let Ok(mut o) = self.color_override.lock() {
            *o = value;
        }
        if let Some(n) = self.shown.as_ref().map(|s| s.frame.meta.number).filter(|_| !self.playing) {
            self.requested = None;
            self.show(n);
        }
    }

    /// Relative peak for tone mapping (R-15): the mastering display's peak, else MaxCLL, else
    /// 1000 cd/m² (D-63).
    pub(crate) fn tone_map_peak(&self) -> f32 {
        let hdr = self.info.as_ref().map(|i| &i.video.hdr);
        let nits = hdr
            .and_then(|h| h.mastering_display.map(|m| crate::numeric::to_f32(m.max_luminance.as_f64())))
            .filter(|&n| n > 0.0)
            .or_else(|| hdr.and_then(|h| h.content_light.map(|c| c.max_cll as f32)).filter(|&n| n > 0.0))
            .unwrap_or(1000.0);
        nits / HDR_WHITE_NITS
    }

    /// Decodes `from..=last` in order for playback.
    pub(crate) fn play(&mut self, from: usize, last: usize) {
        self.playing = true;
        self.requested = None;
        self.restart(Command::Play { from, last, loop_start: None });
    }

    pub(crate) fn stop(&mut self) {
        if self.playing {
            self.playing = false;
            self.restart(Command::Stop);
        }
    }

    fn restart(&mut self, command: Command) {
        self.generation = self.worker.send(command);
        self.queue.clear();
    }

    /// Takes events from the decode thread. Returns true when the source has just opened.
    pub(crate) fn poll(&mut self) -> bool {
        let mut opened = false;
        while !self.playing || self.queue.len() < PLAYBACK_BUFFER {
            let Some(event) = self.worker.try_recv() else { break };
            match event {
                Event::Opened { info, index } => {
                    let duration = info.video.avg_frame_rate.map_or(1.0 / 25.0, |r| 1.0 / r.as_f64().max(1.0));
                    let mut timing = index.timing(duration);
                    if let Some(offset) = self.pending_offset.take() {
                        timing.set_offset_frames(offset);
                    }
                    self.timing = Some(timing);
                    self.index = Some(index);
                    self.info = Some(*info);
                    opened = true;
                }
                Event::OpenFailed(message) => self.error = Some(message),
                Event::Frame { generation, frame, display } if generation == self.generation => {
                    if self.playing {
                        self.queue.push_back((frame, display));
                    } else {
                        self.present(frame, display.as_ref());
                    }
                }
                Event::Error { generation, message } if generation == self.generation => self.error = Some(message),
                Event::Downloaded { frame } => self.cpu_frame = Some(frame),
                // Ended: the slot keeps showing its last frame. Anything else is stale.
                Event::Ended { .. } | Event::Frame { .. } | Event::Error { .. } => {}
            }
        }
        opened
    }

    /// While playing: shows the newest queued frame due at timeline time `t`. Returns the
    /// timeline time of the next queued frame, if any.
    pub(crate) fn present_due(&mut self, t: f64) -> Option<f64> {
        let timing = self.timing.as_ref()?;
        let mut due = None;
        while let Some((frame, _)) = self.queue.front() {
            if timing.time_of(frame.meta.number) > t + 1e-9 {
                break;
            }
            due = self.queue.pop_front();
        }
        let next = self.queue.front().map(|(f, _)| timing.time_of(f.meta.number));
        if let Some((frame, display)) = due {
            self.present(frame, display.as_ref());
            self.presented += 1;
        }
        next
    }

    /// The shown frame with CPU pixels, for the inspector; `None` while a zero-copy frame's
    /// CPU copy is still on its way (see [`Self::request_cpu_frame`]).
    pub(crate) fn inspectable(&self) -> Option<&DecodedFrame> {
        let shown = self.shown.as_ref()?;
        if shown.frame.frame.cpu_planes().is_some() {
            return Some(&shown.frame);
        }
        self.cpu_frame.as_ref().filter(|f| f.meta.number == shown.frame.meta.number)
    }

    /// Zero-copy frames have no CPU pixels: while paused, ask the decode thread once per frame
    /// for a downloaded copy so the inspector can read raw values (M3a).
    pub(crate) fn request_cpu_frame(&mut self) {
        let Some(shown) = &self.shown else { return };
        let number = shown.frame.meta.number;
        if self.playing || self.inspectable().is_some() || self.cpu_requested == Some(number) {
            return;
        }
        self.cpu_requested = Some(number);
        self.worker.send(Command::Download { number });
    }

    pub(crate) fn log_stats(&self, index: usize, seconds: f64) {
        let decoder = self.info.as_ref().map_or_else(String::new, |i| i.video.decoder.describe());
        tracing::info!(
            slot = index + 1,
            name = %self.name(),
            %decoder,
            presented = self.presented,
            fps = format!("{:.1}", self.presented as f64 / seconds.max(1e-9)),
            "playback"
        );
    }

    pub(crate) fn is_buffering(&self) -> bool {
        self.playing && self.queue.is_empty()
    }

    fn present(&mut self, frame: DecodedFrame, display: Option<&GpuHandle>) {
        match display.and_then(|h| h.downcast_ref::<DisplayTexture>()).cloned() {
            Some(display) => self.shown = Some(Shown { frame, display }),
            None => self.error = Some("the frame could not be prepared for display".into()),
        }
    }
}

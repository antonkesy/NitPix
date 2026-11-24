//! One loaded source: its decode thread, the frame on screen and how it lines up with the
//! reference (R-04, R-12, R-40).

use std::collections::VecDeque;
use std::path::PathBuf;

use eframe::egui;
use nitpix_core::{GpuHandle, SourceTiming};
use nitpix_gpu::display::{DisplayConverter, DisplayTexture};
use nitpix_media::{Command, DecodedFrame, Event, MediaInfo, OpenOptions, SourceWorker};

/// Frames kept ready for display while playing; the decode thread's own queue holds more.
const PLAYBACK_BUFFER: usize = 3;

/// The GPU objects frames are converted with.
#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub struct Shown {
    pub frame: DecodedFrame,
    pub display: DisplayTexture,
}

/// Manual alignment against the reference (R-40), on top of the automatic size ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Align {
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

pub struct Slot {
    pub path: PathBuf,
    pub info: Option<MediaInfo>,
    pub timing: Option<SourceTiming>,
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
}

impl Slot {
    pub fn open(path: PathBuf, options: OpenOptions, gpu: &Gpu, ctx: &egui::Context) -> Self {
        let converter = DisplayConverter::new(&gpu.device, &gpu.queue);
        let hook = Box::new(move |frame: &DecodedFrame| converter.convert(&frame.frame).map(GpuHandle::new));
        let repaint = ctx.clone();
        let worker = SourceWorker::spawn(path.clone(), options, Some(hook), move || repaint.request_repaint());
        Self {
            path,
            info: None,
            timing: None,
            error: None,
            shown: None,
            align: Align::default(),
            worker,
            generation: 0,
            requested: None,
            playing: false,
            queue: VecDeque::new(),
            presented: 0,
        }
    }

    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Size of the source's frames, once known.
    pub fn size(&self) -> Option<[u32; 2]> {
        self.info.as_ref().map(|i| [i.video.width, i.video.height])
    }

    pub fn frame_duration(&self) -> f64 {
        let rate = self.info.as_ref().and_then(|i| i.video.avg_frame_rate).map_or(25.0, |r| r.as_f64());
        1.0 / rate.max(1.0)
    }

    /// Shows exactly frame `number` (scrub, step). Stops playback.
    pub fn show(&mut self, number: usize) {
        self.playing = false;
        if self.requested == Some(number) && self.queue.is_empty() {
            return;
        }
        self.requested = Some(number);
        self.restart(Command::Show { number });
    }

    /// Decodes `from..=last` in order for playback.
    pub fn play(&mut self, from: usize, last: usize) {
        self.playing = true;
        self.requested = None;
        self.restart(Command::Play { from, last, loop_start: None });
    }

    pub fn stop(&mut self) {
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
    pub fn poll(&mut self) -> bool {
        let mut opened = false;
        while !self.playing || self.queue.len() < PLAYBACK_BUFFER {
            let Some(event) = self.worker.try_recv() else { break };
            match event {
                Event::Opened { info, index } => {
                    let duration = info.video.avg_frame_rate.map_or(1.0 / 25.0, |r| 1.0 / r.as_f64().max(1.0));
                    self.timing = Some(index.timing(duration));
                    self.info = Some(*info);
                    opened = true;
                }
                Event::OpenFailed(message) => self.error = Some(message),
                Event::Frame { generation, frame, display } if generation == self.generation => {
                    if self.playing {
                        self.queue.push_back((frame, display));
                    } else {
                        self.present(frame, display);
                    }
                }
                Event::Error { generation, message } if generation == self.generation => self.error = Some(message),
                // Ended: the slot keeps showing its last frame. Anything else is stale.
                Event::Ended { .. } | Event::Frame { .. } | Event::Error { .. } => {}
            }
        }
        opened
    }

    /// While playing: shows the newest queued frame due at timeline time `t`. Returns the
    /// timeline time of the next queued frame, if any.
    pub fn present_due(&mut self, t: f64) -> Option<f64> {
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
            self.present(frame, display);
            self.presented += 1;
        }
        next
    }

    pub fn log_stats(&self, index: usize, seconds: f64) {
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

    pub fn is_buffering(&self) -> bool {
        self.playing && self.queue.is_empty()
    }

    fn present(&mut self, frame: DecodedFrame, display: Option<GpuHandle>) {
        match display.as_ref().and_then(|h| h.downcast_ref::<DisplayTexture>()).cloned() {
            Some(display) => self.shown = Some(Shown { frame, display }),
            None => self.error = Some("the frame could not be prepared for display".into()),
        }
    }
}

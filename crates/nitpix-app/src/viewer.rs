//! One open source: its decode thread, playback clock and the frame on screen (R-11).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::{egui, egui_wgpu};
use nitpix_core::{GpuHandle, Timestamp};
use nitpix_gpu::display::{DisplayConverter, DisplayTexture};
use nitpix_media::{Command, DecodedFrame, Event, MediaInfo, OpenOptions, SourceWorker};

/// Frames kept ready for display while playing; the decode thread's own queue holds more.
const PLAYBACK_BUFFER: usize = 3;

/// The GPU objects frames are converted and drawn with.
#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
}

pub struct Shown {
    pub frame: DecodedFrame,
    pub display: DisplayTexture,
    pub texture_id: egui::TextureId,
}

pub struct Viewer {
    pub path: PathBuf,
    pub info: Option<MediaInfo>,
    pub error: Option<String>,
    pub shown: Option<Shown>,
    /// The frame the user asked for (scrubbing shows it once decoded).
    pub target: usize,
    pub playing: bool,
    pub loop_a: Option<usize>,
    pub loop_b: Option<usize>,
    pub looping: bool,
    worker: SourceWorker,
    gpu: Gpu,
    /// Generation whose frames are current; older ones are dropped.
    generation: u64,
    /// Decoded frames waiting for their presentation time.
    queue: VecDeque<(DecodedFrame, Option<GpuHandle>)>,
    /// Wall clock and stream time of the playback start, to time each frame.
    anchor: Option<(Instant, Timestamp)>,
    /// When the last presented frame was due.
    last_due: Option<Instant>,
    stats: Stats,
}

/// Playback counters, logged by scripted checks.
#[derive(Default)]
struct Stats {
    presented: u64,
    /// Frames that were due but replaced by a newer due frame before being shown.
    skipped: u64,
    started: Option<Instant>,
}

impl Viewer {
    pub fn open(path: PathBuf, options: OpenOptions, gpu: Gpu, ctx: &egui::Context) -> Self {
        let converter = DisplayConverter::new(&gpu.device, &gpu.queue);
        let hook = Box::new(move |frame: &DecodedFrame| converter.convert(&frame.frame).map(GpuHandle::new));
        let repaint = ctx.clone();
        let worker = SourceWorker::spawn(path.clone(), options, Some(hook), move || repaint.request_repaint());
        Self {
            path,
            info: None,
            error: None,
            shown: None,
            target: 0,
            playing: false,
            loop_a: None,
            loop_b: None,
            looping: false,
            worker,
            gpu,
            generation: 0,
            queue: VecDeque::new(),
            anchor: None,
            last_due: None,
            stats: Stats::default(),
        }
    }

    pub fn frame_count(&self) -> usize {
        self.info.as_ref().map_or(0, |i| i.video.frame_count)
    }

    pub fn current(&self) -> Option<usize> {
        self.shown.as_ref().map(|s| s.frame.meta.number)
    }

    /// Shows exactly frame `number` (scrub, step, jump). Stops playback.
    pub fn show(&mut self, number: usize) {
        let number = number.min(self.frame_count().saturating_sub(1));
        self.playing = false;
        self.target = number;
        self.restart(Command::Show { number });
    }

    pub fn step(&mut self, delta: isize) {
        let from = if self.playing { self.current().unwrap_or(self.target) } else { self.target };
        self.show(from.saturating_add_signed(delta));
    }

    pub fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
            self.restart(Command::Stop);
            if let Some(n) = self.current() {
                self.target = n;
            }
        } else {
            self.play();
        }
    }

    /// Plays from the current frame to the end, or within A–B when looping (R-11).
    pub fn play(&mut self) {
        let count = self.frame_count();
        if count == 0 {
            return;
        }
        let (start, last) = self.range();
        let mut from = self.current().unwrap_or(self.target);
        if from >= last || from < start {
            from = start;
        }
        self.playing = true;
        self.restart(Command::Play { from, last, loop_start: self.looping.then_some(start) });
    }

    /// The playback range: A–B when looping with markers set, else the whole clip.
    pub fn range(&self) -> (usize, usize) {
        let last = self.frame_count().saturating_sub(1);
        if !self.looping {
            return (0, last);
        }
        let a = self.loop_a.unwrap_or(0).min(last);
        let b = self.loop_b.unwrap_or(last).min(last);
        (a.min(b), a.max(b))
    }

    fn restart(&mut self, command: Command) {
        self.generation = self.worker.send(command);
        self.queue.clear();
        self.anchor = None;
        self.last_due = None;
    }

    /// Takes events from the decode thread and puts due frames on screen. Returns when the next
    /// frame is due, so the UI can sleep until then.
    pub fn update(&mut self) -> Option<Duration> {
        // While playing, pull only a few frames ahead so the decode thread's bounded queue keeps
        // the read-ahead bounded; otherwise drain everything.
        while !self.playing || self.queue.len() < PLAYBACK_BUFFER {
            let Some(event) = self.worker.try_recv() else { break };
            match event {
                Event::Opened(info) => {
                    self.info = Some(*info);
                    self.show(0);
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
                Event::Ended { generation } if generation == self.generation => self.playing = false,
                // Stale: a newer command replaced the one that produced it.
                Event::Frame { .. } | Event::Error { .. } | Event::Ended { .. } => {}
            }
        }
        if !self.playing {
            return None;
        }
        self.present_due_frames()
    }

    fn present_due_frames(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let mut due_frame: Option<(DecodedFrame, Option<GpuHandle>)> = None;
        let mut wait = None;
        while let Some((frame, _)) = self.queue.front() {
            let previous = due_frame.as_ref().map(|(f, _)| f.meta.number).or(self.current());
            let wrapped = previous.is_some_and(|n| frame.meta.number < n);
            if wrapped && due_frame.is_some() {
                break; // show the end of the loop before starting over
            }
            if self.anchor.is_none() || wrapped {
                // Start (or restart after a loop wrap) the clock: the first frame is due now, or
                // one frame after the previous one.
                let start = match (wrapped, self.last_due) {
                    (true, Some(last)) => last + self.frame_duration(),
                    _ => now,
                };
                self.anchor = Some((start, frame.meta.pts));
            }
            let (start, start_pts) = self.anchor.expect("set above");
            let offset = (frame.meta.pts.as_secs_f64() - start_pts.as_secs_f64()).max(0.0);
            let due = start + Duration::from_secs_f64(offset);
            if due > now {
                wait = Some(due - now);
                break;
            }
            // Due or late: the newest due frame wins and late ones are skipped.
            self.last_due = Some(due);
            if due_frame.is_some() {
                self.stats.skipped += 1;
            }
            due_frame = self.queue.pop_front();
        }
        if let Some((frame, display)) = due_frame {
            self.present(frame, display);
        }
        // With nothing queued, check again shortly.
        Some(wait.unwrap_or(Duration::from_millis(2)))
    }

    fn frame_duration(&self) -> Duration {
        let rate = self.info.as_ref().and_then(|i| i.video.avg_frame_rate).map_or(25.0, |r| r.as_f64());
        Duration::from_secs_f64(1.0 / rate.max(1.0))
    }

    fn present(&mut self, frame: DecodedFrame, display: Option<GpuHandle>) {
        let Some(display) = display.as_ref().and_then(|h| h.downcast_ref::<DisplayTexture>()).cloned() else {
            self.error = Some("the frame could not be prepared for display".into());
            return;
        };
        let mut renderer = self.gpu.renderer.write();
        let texture_id = match self.shown.take() {
            Some(old) if old.display.texture.size() == display.texture.size() => {
                renderer.update_egui_texture_from_wgpu_texture(
                    &self.gpu.device,
                    &display.view,
                    wgpu::FilterMode::Nearest,
                    old.texture_id,
                );
                old.texture_id
            }
            old => {
                if let Some(old) = old {
                    renderer.free_texture(&old.texture_id);
                }
                renderer.register_native_texture(&self.gpu.device, &display.view, wgpu::FilterMode::Nearest)
            }
        };
        if !self.playing {
            self.target = frame.meta.number;
        }
        if self.playing {
            self.stats.presented += 1;
            self.stats.started.get_or_insert_with(Instant::now);
        }
        self.shown = Some(Shown { frame, display, texture_id });
    }

    pub fn log_stats(&self) {
        let elapsed = self.stats.started.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let rate = if elapsed > 0.0 { self.stats.presented as f64 / elapsed } else { 0.0 };
        tracing::info!(
            presented = self.stats.presented,
            skipped = self.stats.skipped,
            seconds = format!("{elapsed:.2}"),
            fps = format!("{rate:.1}"),
            "playback"
        );
    }

    /// Releases the egui texture. Call before dropping.
    pub fn close(mut self) {
        if let Some(shown) = self.shown.take() {
            self.gpu.renderer.write().free_texture(&shown.texture_id);
        }
    }
}

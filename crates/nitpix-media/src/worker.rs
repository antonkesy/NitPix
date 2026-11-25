//! [`SourceWorker`]: a [`Source`] on its own thread, so the UI never waits on decoding (rule 5).
//!
//! The UI sends [`Command`]s and receives [`Event`]s. Frames go through a bounded channel of 8
//! (the decode queue from the spec's threading model), so playback decodes ahead at most that
//! far. Every command bumps a generation number; events carry the generation of the command that
//! produced them, so the UI can drop frames that a newer command made stale.

use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, bounded, select, unbounded};
use nitpix_core::GpuHandle;

use crate::{
    DecodedFrame, Error, FrameIndex, MediaInfo, OpenOptions, Sequence, Source, Still, is_sequence, is_still_image,
};

/// A video (FFmpeg), a still image read with the `image` crate (R-01) or a sequence of them
/// (R-54).
pub enum AnySource {
    Video(Source),
    Still(Still),
    Sequence(Sequence),
}

impl AnySource {
    pub fn open(path: &std::path::Path, options: OpenOptions) -> Result<Self, Error> {
        if options.raw.is_none() && is_sequence(path) {
            Sequence::open(path, options.sequence_rate).map(Self::Sequence)
        } else if options.raw.is_none() && is_still_image(path) {
            Still::open(path).map(Self::Still)
        } else {
            Source::open(path, options).map(Self::Video)
        }
    }

    pub fn info(&self) -> &MediaInfo {
        match self {
            Self::Video(s) => s.info(),
            Self::Still(s) => s.info(),
            Self::Sequence(s) => s.info(),
        }
    }

    pub fn index(&self) -> &FrameIndex {
        match self {
            Self::Video(s) => s.index(),
            Self::Still(s) => s.index(),
            Self::Sequence(s) => s.index(),
        }
    }

    pub fn frame_count(&self) -> usize {
        self.index().len()
    }

    pub fn frame(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        match self {
            Self::Video(s) => s.frame(number),
            Self::Still(s) => s.frame(number),
            Self::Sequence(s) => s.frame(number),
        }
    }

    fn disable_zero_copy(&mut self) {
        if let Self::Video(s) = self {
            s.disable_zero_copy();
        }
    }

    fn frame_cpu(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        match self {
            Self::Video(s) => s.frame_cpu(number),
            Self::Still(s) => s.frame(number),
            Self::Sequence(s) => s.frame(number),
        }
    }
}

/// Frames buffered between the decode thread and the UI.
pub const QUEUE_LEN: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Decode and send exactly this frame.
    Show { number: usize },
    /// Send frames `from..=last` in order, then continue at `loop_start` if set, else stop.
    Play { from: usize, last: usize, loop_start: Option<usize> },
    /// Stop sending frames.
    Stop,
    /// Send frame `number` with its pixels on the CPU (for the inspector when frames stay on
    /// the GPU, M3a).
    Download { number: usize },
}

#[derive(Debug)]
pub enum Event {
    Opened {
        info: Box<MediaInfo>,
        index: Arc<FrameIndex>,
    },
    OpenFailed(String),
    Frame {
        generation: u64,
        frame: DecodedFrame,
        /// What the frame hook prepared for display, e.g. a GPU texture.
        display: Option<GpuHandle>,
    },
    Error {
        generation: u64,
        message: String,
    },
    /// Playback reached `last` with no loop.
    Ended {
        generation: u64,
    },
    /// The CPU copy asked for with `Download`.
    Downloaded {
        frame: DecodedFrame,
    },
}

/// Runs on the decode thread for every frame before it is sent, e.g. to upload and convert it on
/// the GPU (D-21), so the UI thread only draws.
pub type FrameHook = Box<dyn FnMut(&DecodedFrame) -> Option<GpuHandle> + Send>;

/// Dropping it ends the thread without waiting: the thread notices the closed channels after
/// its current step (an open still in progress finishes first), so the UI never blocks.
pub struct SourceWorker {
    commands: Sender<(u64, Command)>,
    events: Receiver<Event>,
    generation: u64,
}

impl SourceWorker {
    /// Opens `path` on a new thread. `wake` is called whenever an event is ready (e.g. to request
    /// a UI repaint).
    pub fn spawn(
        path: PathBuf,
        options: OpenOptions,
        hook: Option<FrameHook>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (command_tx, command_rx) = unbounded();
        let (event_tx, event_rx) = bounded(QUEUE_LEN);
        std::thread::Builder::new()
            .name(format!("decode {}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))
            .spawn(move || run(path, options, hook, command_rx, event_tx, wake))
            .expect("spawning the decode thread");
        Self { commands: command_tx, events: event_rx, generation: 0 }
    }

    /// Sends a command and returns its generation.
    pub fn send(&mut self, command: Command) -> u64 {
        self.generation += 1;
        // The thread only stops when this handle is dropped, so sending can't fail before that.
        let _ = self.commands.send((self.generation, command));
        self.generation
    }

    /// The generation of the last command sent.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

struct Playing {
    generation: u64,
    next: usize,
    last: usize,
    loop_start: Option<usize>,
}

fn run(
    path: PathBuf,
    options: OpenOptions,
    mut hook: Option<FrameHook>,
    commands: Receiver<(u64, Command)>,
    events: Sender<Event>,
    wake: impl Fn(),
) {
    let send = |event: Event| -> bool {
        let ok = events.send(event).is_ok();
        wake();
        ok
    };
    let mut source = match AnySource::open(&path, options) {
        Ok(source) => source,
        Err(e) => {
            tracing::error!(path = %path.display(), "open failed: {e}");
            send(Event::OpenFailed(e.to_string()));
            return;
        }
    };
    if !send(Event::Opened { info: Box::new(source.info().clone()), index: Arc::new(source.index().clone()) }) {
        return;
    }

    let mut playing: Option<Playing> = None;
    // A command that arrived while a frame was waiting to be sent.
    let mut stashed: Option<(u64, Command)> = None;
    loop {
        // While idle, wait for a command; while playing, only take one if it is already there.
        let next_command = match (stashed.take(), &playing) {
            (Some(c), _) => Some(c),
            (None, None) => match commands.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            },
            (None, Some(_)) => match commands.try_recv() {
                Ok(c) => Some(c),
                Err(crossbeam_channel::TryRecvError::Empty) => None,
                Err(crossbeam_channel::TryRecvError::Disconnected) => return,
            },
        };
        if let Some((generation, command)) = next_command {
            playing = None;
            match command {
                Command::Show { number } => {
                    let event = decode(&mut source, &mut hook, number, generation);
                    if !send(event) {
                        return;
                    }
                }
                Command::Play { from, last, loop_start } => {
                    let last = last.min(source.frame_count().saturating_sub(1));
                    playing = Some(Playing { generation, next: from.min(last), last, loop_start });
                }
                Command::Stop => {}
                Command::Download { number } => {
                    let event = match source.frame_cpu(number) {
                        Ok(frame) => Event::Downloaded { frame },
                        Err(e) => Event::Error { generation, message: e.to_string() },
                    };
                    if !send(event) {
                        return;
                    }
                }
            }
            continue;
        }

        let Some(play) = playing.as_mut() else { continue };
        let event = decode(&mut source, &mut hook, play.next, play.generation);
        let failed = matches!(event, Event::Error { .. });
        // Block on a full queue, but stay responsive to new commands.
        select! {
            send(events, event) -> result => {
                wake();
                if result.is_err() {
                    return;
                }
            }
            recv(commands) -> command => match command {
                Ok(command) => {
                    // The frame is dropped: the new command makes it stale.
                    stashed = Some(command);
                    continue;
                }
                Err(_) => return,
            }
        }
        if failed {
            playing = None;
            continue;
        }
        if play.next < play.last {
            play.next += 1;
        } else if let Some(start) = play.loop_start {
            play.next = start;
        } else {
            let generation = play.generation;
            playing = None;
            if !send(Event::Ended { generation }) {
                return;
            }
        }
    }
}

fn decode(source: &mut AnySource, hook: &mut Option<FrameHook>, number: usize, generation: u64) -> Event {
    match source.frame(number) {
        Ok(mut frame) => {
            let mut display = hook.as_mut().and_then(|hook| hook(&frame));
            let zero_copy = matches!(frame.frame.storage, nitpix_core::FrameStorage::HwSurface(_));
            if zero_copy && display.is_none() && hook.is_some() {
                // The GPU couldn't import the frame: fall back to the copy path for good.
                source.disable_zero_copy();
                match source.frame_cpu(number) {
                    Ok(cpu) => {
                        frame = cpu;
                        display = hook.as_mut().and_then(|hook| hook(&frame));
                    }
                    Err(e) => return Event::Error { generation, message: e.to_string() },
                }
            }
            // A zero-copy frame's surface goes back to the decoder once converted: the UI only
            // needs the converted textures (M3a).
            if matches!(frame.frame.storage, nitpix_core::FrameStorage::HwSurface(_)) {
                frame.frame.storage = match &display {
                    Some(handle) => nitpix_core::FrameStorage::Gpu(handle.clone()),
                    None => nitpix_core::FrameStorage::Gpu(nitpix_core::GpuHandle::new(())),
                };
            }
            Event::Frame { generation, frame, display }
        }
        Err(e) => {
            tracing::error!(number, "decoding failed: {e}");
            Event::Error { generation, message: e.to_string() }
        }
    }
}

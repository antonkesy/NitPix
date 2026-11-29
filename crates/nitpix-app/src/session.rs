//! Everything being compared: up to four slots on one timeline, the layout and the shared view
//! (R-04, R-05, R-06, R-07, R-11, R-12, R-47).

use std::path::PathBuf;
use std::time::Instant;

use eframe::egui;
use nitpix_core::SourceTiming;
use nitpix_gpu::view::{Channel, DiffMode, DisplaySettings};
use nitpix_media::OpenOptions;

use crate::slot::{Gpu, Slot};

pub(crate) const MAX_SLOTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// One view showing the active slot; keys 1–4 flip between slots (R-07).
    Single,
    /// Slots 1 and 2 next to each other.
    SideBySide,
    /// Slots 1 and 2 above each other (R-47).
    Stacked,
    /// Slots 1–4 in a 2×2 grid.
    Grid,
    /// Two slots in one view, divided by a draggable line (R-06).
    Split,
    /// |reference − another source| in one view (R-17).
    Difference,
}

impl Layout {
    pub(crate) const ALL: [Self; 6] =
        [Self::Single, Self::SideBySide, Self::Stacked, Self::Grid, Self::Split, Self::Difference];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::SideBySide => "Side by side",
            Self::Stacked => "Stacked",
            Self::Grid => "2×2 grid",
            Self::Split => "Split",
            Self::Difference => "Difference",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitKind {
    Vertical,
    Horizontal,
    Diagonal,
}

impl SplitKind {
    pub(crate) const ALL: [Self; 3] = [Self::Vertical, Self::Horizontal, Self::Diagonal];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Vertical => "Vertical",
            Self::Horizontal => "Horizontal",
            Self::Diagonal => "Diagonal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Split {
    pub kind: SplitKind,
    /// Divider position across the view, 0..1.
    pub position: f32,
    /// Slot shown on the left / top side.
    pub a: usize,
    /// Slot shown on the right / bottom side.
    pub b: usize,
}

/// Zoom and pan shared by every view, in reference pixels (R-08, R-40).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SharedView {
    /// Screen (physical) pixels per reference pixel; `None` fits the reference into the view.
    pub zoom: Option<f32>,
    /// Reference pixel at the center of each view; `None` is the image center.
    pub center: Option<[f32; 2]>,
}

/// How every view displays its sources (R-14, R-15).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplayOptions {
    pub channel: Channel,
    pub exposure_ev: f32,
    /// Tone map HDR (PQ/HLG) sources to the SDR display; SDR sources are never tone mapped.
    pub tone_map: bool,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self { channel: Channel::Color, exposure_ev: 0.0, tone_map: true }
    }
}

/// The difference view's settings (R-17).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DiffView {
    /// The source compared with the reference.
    pub other: usize,
    pub mode: DiffMode,
    pub amplify: f32,
    /// Show other − reference instead of reference − other (R-47).
    pub swapped: bool,
}

impl Default for DiffView {
    fn default() -> Self {
        Self { other: 1, mode: DiffMode::Heatmap, amplify: 1.0, swapped: false }
    }
}

/// Playback speeds (R-47).
pub(crate) const SPEEDS: [f64; 7] = [0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];

/// Timeline time `elapsed` wall-clock seconds after `t0`, at `speed`.
fn clock_time(t0: f64, elapsed: f64, speed: f64) -> f64 {
    t0 + elapsed * speed
}

pub(crate) struct Session {
    pub slots: Vec<Slot>,
    /// The slot whose frames drive the timeline, frame stepping and the slider.
    pub reference: usize,
    /// The slot shown in single layout and targeted by "Open".
    pub active: usize,
    pub layout: Layout,
    pub split: Split,
    pub view: SharedView,
    /// Timeline time in seconds (R-11).
    pub time: f64,
    pub playing: bool,
    pub loop_a: Option<f64>,
    pub loop_b: Option<f64>,
    pub looping: bool,
    pub display: DisplayOptions,
    pub diff: DiffView,
    /// A pinned position in reference pixels: the inspector shows it instead of the hovered
    /// pixel, across frames and zoom (R-38).
    pub pin: Option<[f32; 2]>,
    /// A timeline position to go to once every source has opened (from a session file).
    pub pending_time: Option<f64>,
    /// Playback speed, one of `SPEEDS`.
    speed: f64,
    /// Wall clock and timeline time when playback (re)started.
    clock: Option<(Instant, f64)>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            reference: 0,
            active: 0,
            layout: Layout::Single,
            split: Split { kind: SplitKind::Vertical, position: 0.5, a: 0, b: 1 },
            view: SharedView::default(),
            time: 0.0,
            playing: false,
            loop_a: None,
            loop_b: None,
            looping: false,
            display: DisplayOptions::default(),
            diff: DiffView::default(),
            pending_time: None,
            speed: 1.0,
            pin: None,
            clock: None,
        }
    }
}

impl Session {
    /// Opens `path` into slot `index` (replacing what is there), or a new slot if `index` is
    /// past the end (R-04).
    pub(crate) fn open(&mut self, index: usize, path: PathBuf, options: OpenOptions, gpu: &Gpu, ctx: &egui::Context) {
        let slot = Slot::open(path, options, gpu, ctx);
        let index = if index < self.slots.len() {
            self.slots[index] = slot;
            index
        } else if self.slots.len() < MAX_SLOTS {
            self.slots.push(slot);
            self.slots.len() - 1
        } else {
            self.slots[self.active] = slot;
            self.active
        };
        self.active = index;
        self.pause();
        // Grow the layout with the number of slots, unless the user picked split.
        self.layout = match (self.layout, self.slots.len()) {
            (Layout::Split, _) => Layout::Split,
            (Layout::Difference, _) => Layout::Difference,
            (_, 1) => Layout::Single,
            (Layout::Single, 2) => Layout::SideBySide,
            (layout, 2) => layout,
            _ => Layout::Grid,
        };
        if self.slots.len() >= 2 && self.split.b >= self.slots.len() {
            self.split.b = 1;
        }
    }

    /// Opens every file again with new options (decoding settings, R-13, R-49), keeping each
    /// source's offset, alignment and color override, the layout and the timeline position.
    pub(crate) fn reopen_all(&mut self, options: impl Fn(&OpenOptions) -> OpenOptions, gpu: &Gpu, ctx: &egui::Context) {
        for index in 0..self.slots.len() {
            self.reopen(index, &options, gpu, ctx);
        }
    }

    /// Opens one slot's file again (see [`Session::reopen_all`]); also for a changed file (R-55).
    pub(crate) fn reopen(
        &mut self,
        index: usize,
        options: impl Fn(&OpenOptions) -> OpenOptions,
        gpu: &Gpu,
        ctx: &egui::Context,
    ) {
        let Some(slot) = self.slots.get_mut(index) else { return };
        let mut fresh = Slot::open(slot.path.clone(), options(&slot.options), gpu, ctx);
        fresh.pending_offset = slot.timing.as_ref().map(SourceTiming::offset_frames).or(slot.pending_offset);
        fresh.align = slot.align;
        fresh.set_color_override(slot.color_override());
        *slot = fresh;
        self.pause();
        self.pending_time = Some(self.time);
    }

    pub(crate) fn close(&mut self, index: usize) {
        if index >= self.slots.len() {
            return;
        }
        self.slots.remove(index);
        let last = self.slots.len().saturating_sub(1);
        let fix = |i: &mut usize| {
            if *i > index || *i > last {
                *i = i.saturating_sub(1).min(last);
            }
        };
        fix(&mut self.reference);
        fix(&mut self.active);
        fix(&mut self.split.a);
        fix(&mut self.split.b);
        self.seek(self.time);
    }

    /// The display settings for slot `index`'s current frame.
    pub(crate) fn display_settings(&self, index: usize) -> DisplaySettings {
        let slot = &self.slots[index];
        let hdr = slot.shown.as_ref().is_some_and(|s| s.display.conversion.is_hdr());
        DisplaySettings {
            channel: self.display.channel,
            exposure_ev: self.display.exposure_ev,
            tone_map_peak: (self.display.tone_map && hdr).then(|| slot.tone_map_peak()),
        }
    }

    pub(crate) fn reference(&self) -> Option<&Slot> {
        self.slots.get(self.reference)
    }

    /// The source the difference view compares with the reference: the chosen one, else the
    /// first other source.
    pub(crate) fn diff_other(&self) -> Option<usize> {
        let valid = |i: usize| i < self.slots.len() && i != self.reference;
        if valid(self.diff.other) { Some(self.diff.other) } else { (0..self.slots.len()).find(|&i| valid(i)) }
    }

    /// The difference view's (a, b): a − b is shown. The reference and the other source, or the
    /// other way round when swapped.
    pub(crate) fn diff_pair(&self) -> Option<(usize, usize)> {
        let other = self.diff_other()?;
        Some(if self.diff.swapped { (other, self.reference) } else { (self.reference, other) })
    }

    /// The reference's frame size: the coordinate system of the shared view (R-40).
    pub(crate) fn reference_size(&self) -> Option<[u32; 2]> {
        self.reference().and_then(Slot::size).or_else(|| self.slots.iter().find_map(Slot::size))
    }

    /// The reference frame shown at the current time.
    pub(crate) fn reference_frame(&self) -> Option<usize> {
        self.reference()?.timing.as_ref().map(|t| t.frame_at(self.time))
    }

    pub(crate) fn reference_frame_count(&self) -> usize {
        self.reference().and_then(|s| s.timing.as_ref()).map_or(0, SourceTiming::len)
    }

    /// Shows every slot's frame for timeline time `t` and stops playback.
    pub(crate) fn seek(&mut self, t: f64) {
        self.playing = false;
        self.clock = None;
        self.time = t.max(0.0).min(self.end());
        for slot in &mut self.slots {
            if let Some(n) = slot.timing.as_ref().map(|timing| timing.frame_at(self.time)) {
                slot.show(n);
            }
        }
    }

    /// Jumps to reference frame `n`.
    pub(crate) fn seek_frame(&mut self, n: usize) {
        if let Some(t) = self.reference().and_then(|s| s.timing.as_ref()).map(|timing| timing.time_of(n)) {
            self.seek(t);
        }
    }

    /// Steps the reference by `delta` frames; the others follow by timestamp.
    pub(crate) fn step(&mut self, delta: isize) {
        let Some(current) = self.reference_frame() else { return };
        let last = self.reference_frame_count().saturating_sub(1);
        self.seek_frame(current.saturating_add_signed(delta).min(last));
    }

    /// End of the timeline: the start of the reference's last frame.
    pub(crate) fn end(&self) -> f64 {
        self.reference().and_then(|s| s.timing.as_ref()).map_or(0.0, SourceTiming::end)
    }

    /// The playback range: A–B when looping with markers set, else the whole timeline.
    pub(crate) fn range(&self) -> (f64, f64) {
        let end = self.end();
        if !self.looping {
            return (0.0, end);
        }
        let a = self.loop_a.unwrap_or(0.0).clamp(0.0, end);
        let b = self.loop_b.unwrap_or(end).clamp(0.0, end);
        (a.min(b), a.max(b))
    }

    pub(crate) const fn speed(&self) -> f64 {
        self.speed
    }

    /// Changes the playback speed; playback continues from the current time.
    pub(crate) fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(SPEEDS[0], SPEEDS[SPEEDS.len() - 1]);
        if self.clock.is_some() {
            self.clock = Some((Instant::now(), self.time));
        }
    }

    /// The next speed in `SPEEDS` up (`step` 1) or down (−1).
    pub(crate) fn step_speed(&mut self, step: isize) {
        let i = SPEEDS.iter().position(|&s| s >= self.speed).unwrap_or(SPEEDS.len() - 1);
        self.set_speed(SPEEDS[i.saturating_add_signed(step).min(SPEEDS.len() - 1)]);
    }

    pub(crate) fn toggle_play(&mut self) {
        if self.playing { self.pause() } else { self.play() }
    }

    pub(crate) fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.clock = None;
            for slot in &mut self.slots {
                slot.stop();
            }
            // Show exactly the frames for the time playback stopped at.
            self.seek(self.time);
        }
    }

    /// Plays all slots in sync from the current time (R-11).
    pub(crate) fn play(&mut self) {
        let (start, end) = self.range();
        if end <= start && !self.looping && self.end() == 0.0 {
            return;
        }
        let from = if self.time >= end || self.time < start { start } else { self.time };
        self.start_clock(from, end);
    }

    fn start_clock(&mut self, from: f64, end: f64) {
        self.playing = true;
        self.time = from;
        self.clock = Some((Instant::now(), from));
        for slot in &mut self.slots {
            if let Some((first, last)) = slot.timing.as_ref().map(|t| (t.frame_at(from), t.frame_at(end))) {
                slot.play(first, last.max(first));
            }
        }
    }

    /// Advances the clock and shows due frames. Returns seconds until the next frame is due.
    pub(crate) fn update(&mut self) -> Option<f64> {
        let mut opened = false;
        for slot in &mut self.slots {
            opened |= slot.poll();
        }
        if opened
            && let Some(t) = self.pending_time
            && self.slots.iter().all(|s| s.timing.is_some() || s.error.is_some())
        {
            self.pending_time = None;
            self.time = t;
            self.seek(t);
        } else if opened {
            // A slot just opened: show its frame for the current time (and restart playback so
            // it joins in).
            if self.playing { self.start_clock(self.time, self.range().1) } else { self.seek(self.time) }
        }
        if !self.playing {
            return None;
        }
        let (start, end) = self.range();
        let (wall, t0) = self.clock?;
        // Hold the clock while every slot is still waiting for its first frame.
        if self.slots.iter().all(Slot::is_buffering) && self.slots.iter().all(|s| s.shown.is_none()) {
            self.clock = Some((Instant::now(), t0));
            return Some(0.002);
        }
        let mut t = clock_time(t0, wall.elapsed().as_secs_f64(), self.speed);
        let last_frame = self.reference().map_or(1.0 / 25.0, Slot::frame_duration);
        if t > end + last_frame {
            if self.looping {
                // Wrap: restart every slot at the loop start.
                self.start_clock(start, end);
                t = start;
            } else {
                self.time = end;
                self.pause();
                return None;
            }
        }
        self.time = t.min(end);
        let mut next = f64::INFINITY;
        for slot in &mut self.slots {
            if let Some(due) = slot.present_due(t) {
                next = next.min(due);
            }
        }
        Some(if next.is_finite() { ((next - t) / self.speed).clamp(0.0, 0.1) } else { 0.002 })
    }
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    #[test]
    fn r_47_speed_steps_through_the_list_and_stops_at_the_ends() {
        let mut s = Session::default();
        assert_eq!(s.speed(), 1.0);
        s.step_speed(1);
        assert_eq!(s.speed(), 2.0);
        for _ in 0..10 {
            s.step_speed(1);
        }
        assert_eq!(s.speed(), 8.0);
        for _ in 0..10 {
            s.step_speed(-1);
        }
        assert_eq!(s.speed(), 0.125);
        s.set_speed(3.0);
        s.step_speed(-1);
        assert_eq!(s.speed(), 2.0);
    }

    #[test]
    fn r_47_speed_scales_the_clock() {
        // Frames are paired by timeline time (D-14); speed only changes how fast it runs.
        assert_eq!(clock_time(3.0, 1.0, 1.0), 4.0);
        assert_eq!(clock_time(3.0, 1.0, 4.0), 7.0);
        assert_eq!(clock_time(3.0, 2.0, 0.25), 3.5);
    }
}

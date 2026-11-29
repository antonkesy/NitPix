//! The NitPix window: up to four sources compared in sync (M1b).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use nitpix_core::{ColorRange, Matrix, Primaries, Transfer};
use nitpix_gpu::view::{Channel, DiffMode, ViewRenderer};
use nitpix_media::{HwDecode, OpenOptions, RawVideoOptions};

use crate::bitstream::{self, BitstreamKind};
use crate::codec_overlay::{self, CodecOverlay};
use crate::export;
use crate::frame_export;
use crate::info_panel;
use crate::inspector::{self, InspectorState};
use crate::metric_map::MapWorker;
use crate::metrics::{self, Metrics};
use crate::raw_dialog::{self, DialogResult, RawDialog};
use crate::reload::Watcher;
use crate::scopes_ui::ScopesPanel;
use crate::session::{self, Layout, MAX_SLOTS, Session, SharedView, SplitKind};
use crate::session_file::SessionFile;
use crate::shortcuts::{self, Action};
use crate::slot::{ColorOverride, Gpu};
use crate::views::{self, Hover, ViewsState};

/// The window background. Shown wherever no panel or image paints over it.
pub(crate) const CLEAR_COLOR: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x2a, 0x38);

#[expect(clippy::struct_excessive_bools, reason = "one field per command-line switch")]
pub(crate) struct Settings {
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
    /// Start with the loupe on (R-46).
    pub loupe: bool,
    /// With `exit_after_frames`: export the shown frames into this directory (R-56).
    pub export_frames: Option<PathBuf>,
    /// Start with these codec overlays (R-49).
    pub codec_overlay: CodecOverlay,
    /// Open the Bitstream tab with this graph (R-48).
    pub bitstream: Option<BitstreamKind>,
    /// Open this session file at start (R-23).
    pub session: Option<PathBuf>,
    /// With `exit_after_frames`: save the session, a screenshot of the views and the metrics
    /// just before closing (scripted checks of R-22 and R-23).
    pub save_session: Option<PathBuf>,
    pub screenshot: Option<PathBuf>,
    /// The same with the whole window, panels included (README images).
    pub screenshot_window: Option<PathBuf>,
    /// Start with the Scopes tab showing this scope (scripted checks).
    pub scopes: Option<crate::scopes_ui::ScopeKind>,
    pub export_metrics: Option<PathBuf>,
}

/// What the bottom panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BottomTab {
    Graph,
    Bitstream,
    Scopes,
}

/// Where a screenshot was saved, or why not.
type ScreenshotResult = Result<PathBuf, String>;
type ExportResult = Result<(Vec<PathBuf>, Vec<String>), String>;

/// What a file dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    OpenSession,
    SaveSession,
    Screenshot,
    Metrics,
    /// A directory for the shown frames (R-56).
    Frames,
}

impl FileKind {
    const fn title(self) -> &'static str {
        match self {
            Self::OpenSession => "Open session",
            Self::SaveSession => "Save session",
            Self::Screenshot => "Save screenshot (PNG)",
            Self::Metrics => "Export metrics (.csv or .json)",
            Self::Frames => "Export the shown frames (a folder)",
        }
    }
}

/// A path entry for opening or saving (no native file dialog dependency).
struct FileDialog {
    kind: FileKind,
    path: String,
}

pub(crate) struct NitPixApp {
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
    /// QP and motion-vector overlays (R-49).
    codec_overlay: CodecOverlay,
    /// Import hardware frames without a copy (M3a): the GPU supports it and it isn't turned off.
    zero_copy: bool,
    frames: u64,
    settings: Settings,
    started: Instant,
    metrics: Metrics,
    graph_kind: metrics::Kind,
    scopes: ScopesPanel,
    metric_map: MapWorker,
    /// Reopens sources whose files change (R-55).
    reload: Watcher,
    /// The slot ids the watcher was last given.
    watched: Vec<u64>,
    bottom_tab: BottomTab,
    bitstream_kind: BitstreamKind,
    help: bool,
    file_dialog: Option<FileDialog>,
    /// The last file operation's outcome, shown in the top bar for a while.
    status: Option<(String, bool, Instant)>,
    /// Where the views are on screen (points), for screenshots.
    views_rect: egui::Rect,
    /// The zoom the views last used, so zooming by key also works from "fit".
    view_zoom: Option<f32>,
    screenshots: (crossbeam_channel::Sender<ScreenshotResult>, crossbeam_channel::Receiver<ScreenshotResult>),
    /// Finished frame exports: the files, and the sources without a frame.
    exported: (crossbeam_channel::Sender<ExportResult>, crossbeam_channel::Receiver<ExportResult>),
}

impl NitPixApp {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, settings: Settings, ffmpeg: String) -> Self {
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
        let kernels = gpu.as_ref().map(|g| Arc::new(metrics::Kernels::new(g)));
        Self {
            metric_map: MapWorker::new(kernels.clone(), &cc.egui_ctx),
            reload: {
                let ctx = cc.egui_ctx.clone();
                Watcher::new(Duration::from_secs(1), move || ctx.request_repaint())
            },
            watched: Vec::new(),
            metrics: Metrics::new(kernels),
            graph_kind: metrics::Kind::PsnrY,
            scopes: {
                let mut panel = ScopesPanel::new(gpu.as_ref());
                if let Some(kind) = settings.scopes {
                    panel.kind = kind;
                }
                panel
            },
            bitstream_kind: settings.bitstream.unwrap_or(BitstreamKind::FrameSize),
            bottom_tab: match (settings.scopes, settings.bitstream) {
                (Some(_), _) => BottomTab::Scopes,
                (None, Some(_)) => BottomTab::Bitstream,
                (None, None) => BottomTab::Graph,
            },
            help: false,
            file_dialog: None,
            status: None,
            views_rect: egui::Rect::NOTHING,
            view_zoom: None,
            screenshots: crossbeam_channel::unbounded(),
            exported: crossbeam_channel::unbounded(),
            gpu,
            adapter,
            ffmpeg,
            session,
            views: ViewsState::new(settings.loupe),
            hover: None,
            inspector: InspectorState::default(),
            raw_dialog: None,
            path_input: String::new(),
            open_target: 0,
            software_decode: settings.software_decode,
            codec_overlay: settings.codec_overlay,
            zero_copy,
            frames: 0,
            settings,
            started: Instant::now(),
        }
    }

    fn options(&self, raw: Option<RawVideoOptions>) -> OpenOptions {
        self.options_fn()(raw)
    }

    /// How files are opened, as a function that doesn't borrow the app.
    fn options_fn(&self) -> impl Fn(Option<RawVideoOptions>) -> OpenOptions + use<> {
        // The codec overlays need software decoding (D-89).
        let codec_data = self.codec_overlay.any();
        let software = self.software_decode || codec_data;
        let zero_copy = self.zero_copy && !software;
        move |raw| {
            let hw = if software { HwDecode::Off } else { HwDecode::Auto };
            OpenOptions { hw, raw, zero_copy, codec_data, ..Default::default() }
        }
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
        let Some(gpu) = self.gpu.clone() else { return };
        let options = self.options_fn();
        self.session.reopen_all(|old| options(old.raw), &gpu, ctx);
    }

    /// R-55: reopens the slots whose files changed, keeping their settings, and keeps the
    /// watcher's list current.
    fn reload_changed(&mut self, ctx: &egui::Context) {
        let ids: Vec<u64> = self.session.slots.iter().map(|s| s.id).collect();
        if ids != self.watched {
            self.reload.watch(self.session.slots.iter().map(|s| (s.id, s.path.clone())).collect());
            self.watched = ids;
        }
        let Some(gpu) = self.gpu.clone() else { return };
        for id in self.reload.changed() {
            let Some(index) = self.session.slots.iter().position(|s| s.id == id) else { continue };
            let name = self.session.slots[index].name();
            tracing::info!(slot = index + 1, %name, "file changed, reloading");
            self.session.reopen(index, OpenOptions::clone, &gpu, ctx);
            self.status = Some((format!("Reloaded {name}"), true, Instant::now()));
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        for action in ctx.input(shortcuts::pressed) {
            self.act(action);
        }
    }

    /// Carries out a shortcut's action (R-24).
    fn act(&mut self, action: Action) {
        let s = &mut self.session;
        match action {
            Action::PlayPause => s.toggle_play(),
            Action::NextFrame => s.step(1),
            Action::PreviousFrame => s.step(-1),
            Action::Start => s.seek(s.range().0),
            Action::End => s.seek(s.range().1),
            Action::Flip(n) if n < s.slots.len() => s.active = n,
            Action::Reference(n) if n < s.slots.len() => s.reference = n,
            Action::Flip(_) | Action::Reference(_) => {}
            Action::Layout(layout) => {
                s.layout = layout;
                self.settings.layout = None;
            }
            Action::Swap => match s.layout {
                Layout::Split => (s.split.a, s.split.b) = (s.split.b, s.split.a),
                Layout::Difference => s.diff.swapped = !s.diff.swapped,
                _ => {}
            },
            Action::Faster => s.step_speed(1),
            Action::Slower => s.step_speed(-1),
            Action::NormalSpeed => s.set_speed(1.0),
            Action::ToggleLoupe => self.views.loupe = !self.views.loupe,
            Action::NextSplitKind => {
                let i = SplitKind::ALL.iter().position(|k| *k == s.split.kind).unwrap_or(0);
                s.split.kind = SplitKind::ALL[(i + 1) % SplitKind::ALL.len()];
            }
            Action::Fit => s.view = SharedView::default(),
            Action::Native => s.view.zoom = Some(1.0),
            Action::ZoomIn | Action::ZoomOut => {
                let factor = if action == Action::ZoomIn { 2.0 } else { 0.5 };
                let zoom = s.view.zoom.or(self.view_zoom).unwrap_or(1.0) * factor;
                s.view.zoom = Some(zoom.clamp(views::MIN_ZOOM, views::MAX_ZOOM));
            }
            Action::LoopA => s.loop_a = Some(s.time),
            Action::LoopB => s.loop_b = Some(s.time),
            Action::ToggleLoop => {
                s.looping = !s.looping;
                if s.playing {
                    s.play();
                }
            }
            Action::ClearLoop => (s.loop_a, s.loop_b) = (None, None),
            Action::NextChannel => {
                let i = Channel::ALL.iter().position(|c| *c == s.display.channel).unwrap_or(0);
                s.display.channel = Channel::ALL[(i + 1) % Channel::ALL.len()];
            }
            Action::ResetExposure => s.display.exposure_ev = 0.0,
            Action::ToggleToneMap => s.display.tone_map = !s.display.tone_map,
            Action::Unpin => s.pin = None,
            Action::Help => self.help = !self.help,
            Action::OpenSession => self.ask(FileKind::OpenSession),
            Action::SaveSession => self.ask(FileKind::SaveSession),
            Action::Screenshot => self.ask(FileKind::Screenshot),
            Action::ExportMetrics => self.ask(FileKind::Metrics),
            Action::ExportFrames => self.ask(FileKind::Frames),
        }
    }

    /// Opens the path dialog for `kind` with a suggested file name.
    fn ask(&mut self, kind: FileKind) {
        let dir = std::env::current_dir().unwrap_or_default();
        let frame = self.session.reference_frame().unwrap_or(0);
        let name = match kind {
            FileKind::OpenSession | FileKind::SaveSession => "nitpix-session.json".to_owned(),
            FileKind::Screenshot => format!("nitpix-frame{frame}.png"),
            FileKind::Metrics => "nitpix-metrics.csv".to_owned(),
            FileKind::Frames => format!("nitpix-frames-{frame}"),
        };
        self.file_dialog = Some(FileDialog { kind, path: dir.join(name).display().to_string() });
    }

    /// Runs a file operation and shows its outcome.
    fn file(&mut self, kind: FileKind, path: PathBuf, ctx: &egui::Context) {
        let result = match kind {
            FileKind::OpenSession => SessionFile::load(&path).map(|file| {
                self.restore(&file, ctx);
                format!("Opened {}", path.display())
            }),
            FileKind::SaveSession => SessionFile::capture(&self.session, &self.metrics)
                .save(&path)
                .map(|()| format!("Saved {}", path.display())),
            FileKind::Metrics => export::save_metrics(&self.metrics, &export::ExportSources::of(&self.session), &path)
                .map(|()| format!("Exported the metrics to {}", path.display())),
            FileKind::Screenshot => {
                self.screenshot(path, ctx);
                return;
            }
            FileKind::Frames => {
                let Some(gpu) = self.gpu.clone() else { return };
                let (items, skipped) = self.frame_items();
                let tx = self.exported.0.clone();
                let ctx = ctx.clone();
                let started = frame_export::start(gpu, path, items, move |result| {
                    // The app is closing if the receiver is gone.
                    drop(tx.send(result.map(|files| (files, skipped))));
                    ctx.request_repaint();
                });
                match started {
                    Ok(()) => return,
                    Err(e) => Err(anyhow::anyhow!("starting the frame export: {e}")),
                }
            }
        };
        self.report(result.map_err(|e| format!("{e:#}")));
    }

    fn report(&mut self, result: Result<String, String>) {
        match &result {
            Ok(m) => tracing::info!("{m}"),
            Err(e) => tracing::warn!("{e}"),
        }
        let ok = result.is_ok();
        self.status = Some((result.unwrap_or_else(|e| e), ok, Instant::now()));
    }

    /// What frame export writes for each source (R-56), and the sources it can't export.
    fn frame_items(&self) -> (Vec<frame_export::Item>, Vec<String>) {
        let s = &self.session;
        let (mut items, mut skipped) = (Vec::new(), Vec::new());
        for (i, slot) in s.slots.iter().enumerate() {
            let Some(shown) = &slot.shown else {
                skipped.push(slot.name());
                continue;
            };
            let number = shown.frame.meta.number;
            let mut stem = slot.path.file_stem().map_or_else(|| "source".into(), |s| s.to_string_lossy().into_owned());
            // A sequence pattern's `%04d` doesn't belong in a file name.
            if let Some((before, rest)) = stem.split_once('%')
                && let Some((_, after)) = rest.split_once('d')
            {
                stem = format!("{before}{after}");
            }
            // The region is in reference pixels: it applies to sources of the reference's size.
            let region = self.metrics.roi.filter(|_| slot.size() == s.reference_size());
            items.push(frame_export::Item {
                name: format!("{}_{stem}_frame{number}", i + 1),
                frame: slot.inspectable().map(|f| f.frame.clone()),
                display: shown.display.clone(),
                settings: s.display_settings(i),
                region,
                rate: slot.info.as_ref().and_then(|info| info.video.avg_frame_rate),
            });
        }
        (items, skipped)
    }

    /// Asks egui for a screenshot; the views' part is saved as PNG when it arrives (R-22).
    fn screenshot(&self, path: PathBuf, ctx: &egui::Context) {
        self.capture(path, self.views_rect, ctx);
    }

    /// Saves the part of the window inside `rect` (points) as PNG once egui delivers it.
    fn capture(&self, path: PathBuf, rect: egui::Rect, ctx: &egui::Context) {
        let rect = rect * ctx.pixels_per_point();
        let (tx, repaint) = (self.screenshots.0.clone(), ctx.clone());
        let callback = egui::ScreenshotCallback::new(move |image| {
            let result = export::save_png(&image, rect, &path).map(|()| path).map_err(|e| format!("{e:#}"));
            // The app is closing if the receiver is gone.
            drop(tx.send(result));
            repaint.request_repaint();
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
    }

    /// Replaces the session with a saved one (R-23). Offsets and the timeline position are
    /// applied once the sources have opened.
    fn restore(&mut self, file: &SessionFile, ctx: &egui::Context) {
        self.session = Session::default();
        self.settings.layout = None;
        for (i, source) in file.sources.iter().enumerate() {
            self.open_with(i, source.path.clone(), source.raw_options(), ctx);
            if let Some(slot) = self.session.slots.get_mut(i) {
                slot.align = source.align();
                slot.set_color_override(source.color_override());
                slot.pending_offset = Some(source.offset_frames);
            }
        }
        let s = &mut self.session;
        s.reference = file.reference;
        s.active = file.active;
        // Checked on load, so these names are valid.
        s.layout = file.layout().unwrap_or(s.layout);
        s.split.kind = file.split_kind().unwrap_or(s.split.kind);
        (s.split.position, s.split.a, s.split.b) = (file.split.position, file.split.a, file.split.b);
        s.diff.other = file.difference.other;
        s.diff.mode = file.diff_mode().unwrap_or(s.diff.mode);
        s.diff.amplify = file.difference.amplify;
        s.diff.swapped = file.difference.swapped;
        s.set_speed(file.speed);
        s.view = SharedView { zoom: file.view.zoom, center: file.view.center };
        (s.loop_a, s.loop_b, s.looping) = (file.loop_a, file.loop_b, file.looping);
        s.display.channel = file.channel().unwrap_or(s.display.channel);
        s.display.exposure_ev = file.display.exposure_ev;
        s.display.tone_map = file.display.tone_map;
        s.pin = file.pin;
        s.pending_time = Some(file.time);
        let m = &mut self.metrics;
        (m.enabled, m.vmaf, m.ms_ssim, m.flip) =
            (file.metrics.enabled, file.metrics.vmaf, file.metrics.ms_ssim, file.metrics.flip);
        m.vmaf_options.model = file.vmaf_model().unwrap_or_default();
        (m.vmaf_options.cambi, m.xpsnr, m.delta_e) = (file.metrics.cambi, file.metrics.xpsnr, file.metrics.delta_e);
        m.roi = file.roi();
    }

    fn file_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.file_dialog.as_mut() else { return };
        let mut done = None;
        let mut open = true;
        egui::Window::new(dialog.kind.title()).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut dialog.path).desired_width(420.0));
            edit.request_focus();
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                let verb = if dialog.kind == FileKind::OpenSession { "Open" } else { "Save" };
                if ui.button(verb).clicked() || enter {
                    done = Some(Some(PathBuf::from(dialog.path.trim())));
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = Some(None);
                }
            });
        });
        if !open {
            done = Some(None);
        }
        if let Some(choice) = done {
            let kind = dialog.kind;
            self.file_dialog = None;
            if let Some(path) = choice.filter(|p| !p.as_os_str().is_empty()) {
                self.file(kind, path, ctx);
            }
        }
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
                for (label, kind, hint) in [
                    ("Open session", FileKind::OpenSession, "Ctrl+O"),
                    ("Save session", FileKind::SaveSession, "Ctrl+S"),
                    ("Screenshot", FileKind::Screenshot, "F12"),
                    ("Export metrics", FileKind::Metrics, "Ctrl+E"),
                    ("Export frames", FileKind::Frames, "Ctrl+F"),
                ] {
                    if ui.button(label).on_hover_text(hint).clicked() {
                        self.ask(kind);
                    }
                }
                if ui.button("?").on_hover_text("Keyboard shortcuts (F1)").clicked() {
                    self.help = !self.help;
                }
                if let Some((message, ok, at)) = &self.status
                    && at.elapsed() < Duration::from_secs(8)
                {
                    let color = if *ok { ui.visuals().weak_text_color() } else { ui.visuals().warn_fg_color };
                    ui.colored_label(color, message);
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
                    .show(ui, |ui| metrics::panel_ui(ui, &mut self.metrics, &self.session))
                    .body_returned
                    .flatten()
                    .inspect(|&n| self.session.seek_frame(n));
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
                        nitpix_media::downloaded_bytes() as f64 / f64::from(1 << 20)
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
        ui.horizontal(|ui| {
            let before = self.codec_overlay;
            ui.label("Codec overlay").on_hover_text(codec_overlay::support());
            ui.toggle_value(&mut self.codec_overlay.qp, "QP");
            ui.toggle_value(&mut self.codec_overlay.motion, "Motion vectors");
            // Turning the overlays on or off reopens the files with or without the export.
            if before.any() != self.codec_overlay.any() {
                self.reopen_all(ui.ctx());
            }
        });
        let d = &mut self.session.display;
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
            let reference = format!("{}", s.reference + 1);
            if s.diff.swapped {
                ui.label("Difference:");
            } else {
                ui.label(format!("Difference: {reference} −"));
            }
            egui::ComboBox::from_id_salt("diff other").selected_text(format!("{}", other + 1)).show_ui(ui, |ui| {
                for i in (0..s.slots.len()).filter(|&i| i != s.reference) {
                    ui.selectable_value(&mut s.diff.other, i, format!("{} {}", i + 1, s.slots[i].name()));
                }
            });
            if s.diff.swapped {
                ui.label(format!("− {reference}"));
            }
            ui.toggle_value(&mut s.diff.swapped, "Swap").on_hover_text("Swap the order (X)");
        });
        ui.horizontal_wrapped(|ui| {
            for mode in DiffMode::ALL {
                ui.selectable_value(&mut s.diff.mode, mode, mode.label());
            }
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
        let mut new_rate = None;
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
                    format!(
                        "{}×{}, {:.3} fps",
                        v.width,
                        v.height,
                        v.avg_frame_rate.map_or(0.0, nitpix_core::Rational::as_f64)
                    )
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
                        slot.align = crate::slot::Align::default();
                    }
                    // Image sequences play at a rate the user sets (R-54).
                    if slot.info.as_ref().is_some_and(|info| info.container == "sequence") {
                        let rate = slot.options.sequence_rate.map_or(24.0, nitpix_core::Rational::as_f64);
                        let mut fps = rate;
                        ui.label("Rate");
                        let edit = ui.add(egui::DragValue::new(&mut fps).range(1.0..=240.0).speed(0.1).suffix(" fps"));
                        if edit.on_hover_text("Frames per second of the image sequence").changed()
                            && (fps - rate).abs() > f64::EPSILON
                        {
                            new_rate = Some((i, fps));
                        }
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
        if let (Some((i, fps)), Some(gpu)) = (new_rate, self.gpu.clone()) {
            // Thousandths of a frame per second, so 23.976 stays exact enough.
            let rate = nitpix_core::Rational::new(thousandths(fps), 1000);
            self.session.reopen(i, |old| OpenOptions { sequence_rate: rate, ..*old }, &gpu, ui.ctx());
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
            let slider = ui.add(egui::Slider::new(&mut target, 0..=count - 1).show_value(false));
            if slider.changed() {
                s.seek_frame(target);
            }
            bitstream::keyframe_strip(ui, s, slider.rect);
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
                let speed = s.speed();
                let label = |v: f64| if v < 1.0 { format!("1/{:.0}×", 1.0 / v) } else { format!("{v:.0}×") };
                egui::ComboBox::from_id_salt("speed")
                    .width(56.0)
                    .selected_text(label(speed))
                    .show_ui(ui, |ui| {
                        for v in session::SPEEDS {
                            if ui.selectable_label(v.to_bits() == speed.to_bits(), label(v)).clicked() {
                                s.set_speed(v);
                            }
                        }
                    })
                    .response
                    .on_hover_text("Playback speed (, and . step it, / resets)");
                ui.separator();
                // The shown reference frame's picture type (I, P, B), from the decoder (R-48).
                let picture = s.reference().and_then(|r| r.shown.as_ref()).map_or('?', |f| f.frame.meta.picture_type);
                ui.monospace(format!("ref frame {current} / {} {picture}  {:.3} s", count - 1, s.time))
                    .on_hover_text("Frame number, picture type, time; keyframes are marked under the timeline");
                ui.separator();
                if ui.button("Set A").clicked() {
                    s.loop_a = Some(s.time);
                }
                if ui.button("Set B").clicked() {
                    s.loop_b = Some(s.time);
                }
                let label = format!(
                    "Loop A–B ({}–{})",
                    s.loop_a.map_or_else(|| "start".into(), |a| format!("{a:.2}s")),
                    s.loop_b.map_or_else(|| "end".into(), |b| format!("{b:.2}s"))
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
                    s.view = SharedView::default();
                }
                if ui.button("1:1").on_hover_text("One reference pixel per screen pixel").clicked() {
                    s.view.zoom = Some(1.0);
                }
                ui.monospace(s.view.zoom.map_or_else(|| "fit".to_owned(), |z| format!("{:.0}%", z * 100.0)));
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
    #[expect(clippy::too_many_lines, reason = "the frame's steps in order: events, panels, views, scripted checks")]
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.frames == 0 {
            for (i, path) in std::mem::take(&mut self.settings.open).into_iter().take(MAX_SLOTS).enumerate() {
                self.open(i, path, &ctx);
            }
            if let Some(path) = self.settings.session.take() {
                self.file(FileKind::OpenSession, path, &ctx);
            }
        }
        while let Ok(result) = self.screenshots.1.try_recv() {
            self.report(result.map(|p| format!("Saved {}", p.display())));
        }
        while let Ok(result) = self.exported.1.try_recv() {
            self.report(result.map(|(files, skipped)| {
                let dir = files.first().and_then(|f| f.parent()).map_or(String::new(), |d| d.display().to_string());
                let text = format!("Exported {} files to {dir}", files.len());
                if skipped.is_empty() { text } else { format!("{text} (no frame yet: {})", skipped.join(", ")) }
            }));
        }
        self.keyboard(&ctx);
        self.scripted();
        if let Some(wait) = self.session.update() {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }

        self.reload_changed(&ctx);
        self.metrics.update(&self.session, &ctx);

        self.top_bar(ui);
        self.side_panel(ui);
        self.transport(ui);
        if !self.session.slots.is_empty() {
            egui::Panel::bottom("metric graph").resizable(true).default_size(260.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.bottom_tab, BottomTab::Graph, "Metric graph");
                    ui.selectable_value(&mut self.bottom_tab, BottomTab::Scopes, "Scopes");
                    ui.selectable_value(&mut self.bottom_tab, BottomTab::Bitstream, "Bitstream");
                });
                match self.bottom_tab {
                    BottomTab::Graph if self.metrics.enabled && self.session.slots.len() >= 2 => {
                        metrics::graph_ui(ui, &self.metrics, &mut self.session, &mut self.graph_kind);
                    }
                    BottomTab::Graph => {
                        ui.weak("Open a second source and turn on metrics to see the graph.");
                    }
                    BottomTab::Bitstream => bitstream::ui(ui, &mut self.session, &mut self.bitstream_kind),
                    BottomTab::Scopes => {
                        self.scopes.update(&self.session, self.metrics.roi, ui.ctx());
                        self.scopes.ui(ui, &self.session);
                    }
                }
            });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.views_rect = ui.available_rect_before_wrap();
            let map = self.metric_map.update(&self.session);
            let output = views::show(
                ui,
                &mut self.session,
                &mut self.views,
                &mut self.metrics.roi,
                map.as_ref(),
                self.codec_overlay,
            );
            self.view_zoom = output.zoom;
            self.hover = output.hover;
            if let Some((target, path)) = output.dropped {
                self.open(target, path, &ctx);
            }
        });

        self.file_dialog_ui(&ctx);
        if self.help {
            let mut open = true;
            shortcuts::help(&ctx, &mut open);
            self.help &= open;
        }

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
            // The screenshot needs a frame or two to arrive before closing.
            Some(n) if self.frames + 3 == n => {
                if let Some(path) = self.settings.screenshot.take() {
                    self.screenshot(path, &ctx);
                }
                if let Some(path) = self.settings.screenshot_window.take() {
                    self.capture(path, ctx.content_rect(), &ctx);
                }
                ctx.request_repaint();
            }
            Some(n) if self.frames == n => {
                // Scripted runs export the frames before closing, so this waits for the GPU.
                if let (Some(dir), Some(gpu)) = (self.settings.export_frames.take(), self.gpu.clone()) {
                    let result = frame_export::export(&gpu, &dir, &self.frame_items().0)
                        .map(|files| format!("Exported {} files to {}", files.len(), dir.display()))
                        .map_err(|e| format!("{e:#}"));
                    self.report(result);
                }
                for (kind, path) in [
                    (FileKind::SaveSession, self.settings.save_session.take()),
                    (FileKind::Metrics, self.settings.export_metrics.take()),
                ] {
                    if let Some(path) = path {
                        self.file(kind, path, &ctx);
                    }
                }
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
        .map_or_else(|| format!("{what}: file"), |(_, n)| (*n).to_owned());
    egui::ComboBox::from_id_salt(id).selected_text(current).show_ui(ui, |ui| {
        ui.selectable_value(value, None, "from file");
        for (option, name) in options {
            ui.selectable_value(value, Some(*option), *name);
        }
    });
}

/// `fps` in thousandths, for a sequence rate.
#[expect(clippy::cast_possible_truncation, reason = "the rate field keeps fps between 1 and 240")]
fn thousandths(fps: f64) -> i64 {
    (fps * 1000.0).round() as i64
}

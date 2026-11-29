//! Session files (R-23): sources, layout, view, timeline, display and metric settings as JSON
//! (D-28, D-79). Reopening a session restores the same view and metric values.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use nitpix_core::{ColorRange, Matrix, PixelFormat, Primaries, Rational, Transfer};
use nitpix_gpu::view::{Channel, DiffMode};
use nitpix_media::{RawVideoOptions, VmafModel};
use serde::{Deserialize, Serialize};

use crate::metrics::{Metrics, Roi};
use crate::session::{Layout, Session, SplitKind};
use crate::slot::{Align, ColorOverride};

/// The format version; files with a newer one are refused.
pub(crate) const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionFile {
    pub nitpix_session: u32,
    pub sources: Vec<SourceEntry>,
    pub reference: usize,
    pub active: usize,
    pub layout: String,
    pub split: SplitEntry,
    pub difference: DiffEntry,
    pub view: ViewEntry,
    /// Timeline position in seconds.
    pub time: f64,
    pub loop_a: Option<f64>,
    pub loop_b: Option<f64>,
    pub looping: bool,
    /// Playback speed (R-47); older files read as 1×.
    #[serde(default = "normal_speed")]
    pub speed: f64,
    pub display: DisplayEntry,
    pub pin: Option<[f32; 2]>,
    pub metrics: MetricsEntry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SourceEntry {
    /// Absolute when saved; a relative path is taken relative to the session file.
    pub path: PathBuf,
    pub raw: Option<RawEntry>,
    pub offset_frames: i64,
    pub align_scale: f32,
    pub align_offset: [f32; 2],
    pub color: ColorEntry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RawEntry {
    pub width: u32,
    pub height: u32,
    pub pixel_format: PixelFormat,
    /// Frames per second as numerator and denominator.
    pub frame_rate: [i64; 2],
}

/// Per-field color overrides (R-16); `None` keeps the file's tags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ColorEntry {
    pub primaries: Option<Primaries>,
    pub transfer: Option<Transfer>,
    pub matrix: Option<Matrix>,
    pub range: Option<ColorRange>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SplitEntry {
    pub kind: String,
    pub position: f32,
    pub a: usize,
    pub b: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct DiffEntry {
    pub other: usize,
    pub mode: String,
    pub amplify: f32,
    /// Added after version 1 was written; older files read as not swapped.
    #[serde(default)]
    pub swapped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ViewEntry {
    /// Screen pixels per reference pixel; `None` fits.
    pub zoom: Option<f32>,
    pub center: Option<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct DisplayEntry {
    pub channel: String,
    pub exposure_ev: f32,
    pub tone_map: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "one switch per metric, as in the file")]
pub(crate) struct MetricsEntry {
    pub enabled: bool,
    pub vmaf: bool,
    pub ms_ssim: bool,
    pub flip: bool,
    /// R-51, added after version 1 was written: older files read with the defaults.
    #[serde(default)]
    pub vmaf_model: Option<String>,
    #[serde(default)]
    pub cambi: bool,
    #[serde(default)]
    pub xpsnr: bool,
    #[serde(default = "yes")]
    pub delta_e: bool,
    /// x, y, width, height in reference pixels.
    pub roi: Option<[u32; 4]>,
}

const fn yes() -> bool {
    true
}

const fn normal_speed() -> f64 {
    1.0
}

/// The stable name of an enum value: its Rust variant name.
fn name<T: std::fmt::Debug>(v: T) -> String {
    format!("{v:?}")
}

fn parse<T: std::fmt::Debug + Copy>(all: &[T], name: &str, what: &str) -> Result<T> {
    all.iter().copied().find(|v| format!("{v:?}") == name).with_context(|| format!("unknown {what} `{name}`"))
}

impl SessionFile {
    pub(crate) fn capture(session: &Session, metrics: &Metrics) -> Self {
        let sources = session
            .slots
            .iter()
            .map(|s| {
                let o = s.color_override();
                SourceEntry {
                    path: std::fs::canonicalize(&s.path).unwrap_or_else(|_| s.path.clone()),
                    raw: s.options.raw.map(|r| RawEntry {
                        width: r.width,
                        height: r.height,
                        pixel_format: r.pixel_format,
                        frame_rate: [r.frame_rate.num, r.frame_rate.den],
                    }),
                    offset_frames: s
                        .timing
                        .as_ref()
                        .map_or_else(|| s.pending_offset.unwrap_or(0), nitpix_core::SourceTiming::offset_frames),
                    align_scale: s.align.scale,
                    align_offset: s.align.offset,
                    color: ColorEntry {
                        primaries: o.primaries,
                        transfer: o.transfer,
                        matrix: o.matrix,
                        range: o.range,
                    },
                }
            })
            .collect();
        Self {
            nitpix_session: VERSION,
            sources,
            reference: session.reference,
            active: session.active,
            layout: name(session.layout),
            split: SplitEntry {
                kind: name(session.split.kind),
                position: session.split.position,
                a: session.split.a,
                b: session.split.b,
            },
            difference: DiffEntry {
                other: session.diff.other,
                mode: name(session.diff.mode),
                amplify: session.diff.amplify,
                swapped: session.diff.swapped,
            },
            view: ViewEntry { zoom: session.view.zoom, center: session.view.center },
            time: session.time,
            loop_a: session.loop_a,
            loop_b: session.loop_b,
            looping: session.looping,
            speed: session.speed(),
            display: DisplayEntry {
                channel: name(session.display.channel),
                exposure_ev: session.display.exposure_ev,
                tone_map: session.display.tone_map,
            },
            pin: session.pin,
            metrics: MetricsEntry {
                enabled: metrics.enabled,
                vmaf: metrics.vmaf,
                ms_ssim: metrics.ms_ssim,
                flip: metrics.flip,
                vmaf_model: Some(name(metrics.vmaf_options.model)),
                cambi: metrics.vmaf_options.cambi,
                xpsnr: metrics.xpsnr,
                delta_e: metrics.delta_e,
                roi: metrics.roi.map(|r| [r.x, r.y, r.w, r.h]),
            },
        }
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json + "\n").with_context(|| format!("writing {}", path.display()))
    }

    /// Reads a session file; relative source paths become relative to its directory.
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut file: Self =
            serde_json::from_str(&text).with_context(|| format!("{} is not a NitPix session", path.display()))?;
        if file.nitpix_session > VERSION {
            bail!(
                "{} is a newer session format ({}); this NitPix reads {VERSION}",
                path.display(),
                file.nitpix_session
            );
        }
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        for s in &mut file.sources {
            if s.path.is_relative() {
                s.path = dir.join(&s.path);
            }
        }
        file.check()?;
        Ok(file)
    }

    /// Checks the names and indices, so applying can't fail halfway.
    fn check(&self) -> Result<()> {
        self.layout()?;
        self.split_kind()?;
        self.diff_mode()?;
        self.vmaf_model()?;
        self.channel()?;
        let n = self.sources.len();
        if n > crate::session::MAX_SLOTS {
            bail!("{n} sources; NitPix shows at most {}", crate::session::MAX_SLOTS);
        }
        if n > 0 && (self.reference >= n || self.active >= n) {
            bail!("the reference or active source is out of range");
        }
        for s in &self.sources {
            if let Some(r) = s.raw
                && Rational::new(r.frame_rate[0], r.frame_rate[1]).is_none()
            {
                bail!("invalid frame rate for {}", s.path.display());
            }
        }
        Ok(())
    }

    pub(crate) fn layout(&self) -> Result<Layout> {
        parse(&Layout::ALL, &self.layout, "layout")
    }

    pub(crate) fn split_kind(&self) -> Result<SplitKind> {
        parse(&SplitKind::ALL, &self.split.kind, "split kind")
    }

    pub(crate) fn vmaf_model(&self) -> Result<VmafModel> {
        self.metrics
            .vmaf_model
            .as_ref()
            .map_or_else(|| Ok(VmafModel::default()), |m| parse(&VmafModel::ALL, m, "VMAF model"))
    }

    pub(crate) fn diff_mode(&self) -> Result<DiffMode> {
        parse(&DiffMode::ALL, &self.difference.mode, "difference mode")
    }

    pub(crate) fn channel(&self) -> Result<Channel> {
        parse(&Channel::ALL, &self.display.channel, "channel")
    }

    pub(crate) fn roi(&self) -> Option<Roi> {
        self.metrics.roi.map(|[x, y, w, h]| Roi { x, y, w, h })
    }
}

impl SourceEntry {
    /// The raw video parameters; the rate was checked on load.
    pub(crate) fn raw_options(&self) -> Option<RawVideoOptions> {
        let r = self.raw?;
        Some(RawVideoOptions {
            width: r.width,
            height: r.height,
            pixel_format: r.pixel_format,
            frame_rate: Rational::new(r.frame_rate[0], r.frame_rate[1])?,
        })
    }

    pub(crate) const fn align(&self) -> Align {
        Align { scale: self.align_scale, offset: self.align_offset }
    }

    pub(crate) const fn color_override(&self) -> ColorOverride {
        let c = self.color;
        ColorOverride { primaries: c.primaries, transfer: c.transfer, matrix: c.matrix, range: c.range }
    }
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    fn example() -> SessionFile {
        SessionFile {
            nitpix_session: VERSION,
            sources: vec![
                SourceEntry {
                    // Absolute on every platform (`/media/a.mkv` has no drive on Windows).
                    path: std::env::temp_dir().join("a.mkv"),
                    raw: None,
                    offset_frames: 0,
                    align_scale: 1.0,
                    align_offset: [0.0, 0.0],
                    color: ColorEntry::default(),
                },
                SourceEntry {
                    path: "b.yuv".into(),
                    raw: Some(RawEntry {
                        width: 64,
                        height: 48,
                        pixel_format: PixelFormat::Yuv420P10,
                        frame_rate: [25, 1],
                    }),
                    offset_frames: -3,
                    align_scale: 1.5,
                    align_offset: [2.0, -1.0],
                    color: ColorEntry {
                        transfer: Some(Transfer::Pq),
                        range: Some(ColorRange::Full),
                        ..Default::default()
                    },
                },
            ],
            reference: 1,
            active: 0,
            layout: "Difference".into(),
            split: SplitEntry { kind: "Diagonal".into(), position: 0.25, a: 0, b: 1 },
            difference: DiffEntry { other: 0, mode: "Heatmap".into(), amplify: 16.0, swapped: true },
            view: ViewEntry { zoom: Some(4.0), center: Some([10.5, 20.25]) },
            time: 1.25,
            loop_a: Some(0.5),
            loop_b: None,
            looping: true,
            speed: 0.5,
            display: DisplayEntry { channel: "Y".into(), exposure_ev: -1.5, tone_map: false },
            pin: Some([3.5, 4.5]),
            metrics: MetricsEntry {
                enabled: true,
                vmaf: true,
                ms_ssim: false,
                flip: true,
                vmaf_model: Some("V061Neg".into()),
                cambi: true,
                xpsnr: true,
                delta_e: false,
                roi: Some([2, 4, 30, 20]),
            },
        }
    }

    #[test]
    fn r_23_session_files_round_trip() {
        let dir = std::env::temp_dir().join(format!("nitpix-session-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.json");
        let file = example();
        file.save(&path).unwrap();
        let loaded = SessionFile::load(&path).unwrap();
        // The relative raw file path is resolved against the session's directory.
        assert_eq!(loaded.sources[1].path, dir.join("b.yuv"));
        let mut expected = file;
        expected.sources[1].path = dir.join("b.yuv");
        assert_eq!(loaded, expected);
        assert_eq!(loaded.layout().unwrap(), Layout::Difference);
        assert_eq!(loaded.channel().unwrap(), Channel::Y);
        assert_eq!(loaded.roi(), Some(Roi { x: 2, y: 4, w: 30, h: 20 }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn r_47_files_without_swap_and_speed_still_open() {
        let file: SessionFile =
            serde_json::from_str(include_str!("../../../docs/images/sessions/difference.json")).unwrap();
        assert!(!file.difference.swapped);
        assert_eq!(file.speed, 1.0);
        assert_eq!(file.vmaf_model().unwrap(), VmafModel::V061);
        assert!(file.metrics.delta_e && !file.metrics.xpsnr && !file.metrics.cambi);
    }

    #[test]
    fn r_23_bad_files_are_refused_with_a_reason() {
        let mut file = example();
        file.layout = "Mosaic".into();
        assert_eq!(file.check().unwrap_err().to_string(), "unknown layout `Mosaic`");
        let mut file = example();
        file.reference = 5;
        assert!(file.check().is_err());
        let mut file = example();
        file.nitpix_session = VERSION + 1;
        let path = std::env::temp_dir().join(format!("nitpix-session-newer-{}.json", std::process::id()));
        file.save(&path).unwrap();
        assert!(SessionFile::load(&path).unwrap_err().to_string().contains("newer session format"));
        std::fs::remove_file(path).unwrap();
    }
}

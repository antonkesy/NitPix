//! Asking for the size, pixel format and frame rate of headerless raw video (R-03).

use std::path::{Path, PathBuf};

use eframe::egui;
use nitpix_core::{PixelFormat, Rational};
use nitpix_media::RawVideoOptions;

use crate::theme;

/// File extensions treated as headerless raw video.
const RAW_EXTENSIONS: &[&str] = &["yuv", "raw", "rgb", "nv12", "p010", "gray"];

/// Formats offered for raw input, with the FFmpeg-style names users write in file names.
const FORMATS: &[(PixelFormat, &str)] = &[
    (PixelFormat::Yuv420P8, "yuv420p"),
    (PixelFormat::Yuv422P8, "yuv422p"),
    (PixelFormat::Yuv444P8, "yuv444p"),
    (PixelFormat::Yuv420P10, "yuv420p10le"),
    (PixelFormat::Yuv422P10, "yuv422p10le"),
    (PixelFormat::Yuv444P10, "yuv444p10le"),
    (PixelFormat::Yuv420P12, "yuv420p12le"),
    (PixelFormat::Yuv422P12, "yuv422p12le"),
    (PixelFormat::Yuv444P12, "yuv444p12le"),
    (PixelFormat::Nv12, "nv12"),
    (PixelFormat::P010, "p010le"),
    (PixelFormat::Gray8, "gray"),
    (PixelFormat::Gray10, "gray10le"),
    (PixelFormat::Gray12, "gray12le"),
    (PixelFormat::Gray16, "gray16le"),
    (PixelFormat::Rgb8, "rgb24"),
    (PixelFormat::Rgba8, "rgba"),
    (PixelFormat::Rgb16, "rgb48le"),
    (PixelFormat::Rgba16, "rgba64le"),
];

pub(crate) fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub(crate) struct RawDialog {
    pub path: PathBuf,
    width: u32,
    height: u32,
    format: PixelFormat,
    fps_num: i64,
    fps_den: i64,
}

pub(crate) enum DialogResult {
    Open(PathBuf, RawVideoOptions),
    Cancel,
}

impl RawDialog {
    /// Pre-fills the fields from the file name, e.g. `clip_1920x1080_yuv420p10le_25.yuv`.
    pub(crate) fn new(path: PathBuf) -> Self {
        let guess = guess(&path);
        Self {
            width: guess.width.unwrap_or(1920),
            height: guess.height.unwrap_or(1080),
            format: guess.format.unwrap_or(PixelFormat::Yuv420P8),
            fps_num: guess.fps.unwrap_or(25),
            fps_den: 1,
            path,
        }
    }

    pub(crate) fn ui(&mut self, ctx: &egui::Context) -> Option<DialogResult> {
        let mut result = None;
        theme::dialog(ctx, "Open raw video").collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label(self.path.display().to_string());
            ui.add_space(4.0);
            egui::Grid::new("raw").num_columns(2).show(ui, |ui| {
                ui.label("Width");
                ui.add(egui::DragValue::new(&mut self.width).range(1..=16384));
                ui.end_row();
                ui.label("Height");
                ui.add(egui::DragValue::new(&mut self.height).range(1..=16384));
                ui.end_row();
                ui.label("Pixel format");
                egui::ComboBox::from_id_salt("raw format").selected_text(name(self.format)).show_ui(ui, |ui| {
                    for &(format, label) in FORMATS {
                        ui.selectable_value(&mut self.format, format, label);
                    }
                });
                ui.end_row();
                ui.label("Frame rate");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.fps_num).range(1..=1_000_000));
                    ui.label("/");
                    ui.add(egui::DragValue::new(&mut self.fps_den).range(1..=1_000_000));
                });
                ui.end_row();
            });
            if let Some(frames) = self.frame_estimate() {
                ui.label(format!("{frames:.2} frames in the file at this size"));
            }
            ui.horizontal(|ui| {
                // The rate fields keep the denominator at 1 or more.
                if theme::primary_button(ui, "Open").clicked()
                    && let Some(frame_rate) = Rational::new(self.fps_num, self.fps_den)
                {
                    let options = RawVideoOptions {
                        width: self.width,
                        height: self.height,
                        pixel_format: self.format,
                        frame_rate,
                    };
                    result = Some(DialogResult::Open(self.path.clone(), options));
                }
                if ui.button("Cancel").clicked() {
                    result = Some(DialogResult::Cancel);
                }
            });
        });
        result
    }

    /// File size / frame size: a fractional count hints at wrong parameters.
    fn frame_estimate(&self) -> Option<f64> {
        let len = std::fs::metadata(&self.path).ok()?.len();
        let frame: usize = (0..self.format.planes().len())
            .map(|i| {
                let (_, h) = self.format.plane_size(i, self.width, self.height).unwrap_or_default();
                self.format.min_stride(i, self.width).unwrap_or_default() * h as usize
            })
            .sum();
        (frame > 0).then_some(len as f64 / frame as f64)
    }
}

fn name(format: PixelFormat) -> &'static str {
    FORMATS.iter().find(|(f, _)| *f == format).map_or("?", |(_, n)| n)
}

#[derive(Debug, Default, PartialEq)]
struct Guess {
    width: Option<u32>,
    height: Option<u32>,
    format: Option<PixelFormat>,
    fps: Option<i64>,
}

/// Reads `<w>x<h>`, a pixel format name and a trailing frame rate from the file name.
fn guess(path: &Path) -> Guess {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    let tokens: Vec<&str> = stem.split(['_', '-', '.', ' ']).collect();
    let mut guess = Guess::default();
    for token in &tokens {
        if let Some((w, h)) = token.split_once('x')
            && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
        {
            guess.width = Some(w);
            guess.height = Some(h);
        } else if let Some(&(format, _)) = FORMATS.iter().find(|(_, n)| n == token) {
            guess.format = Some(format);
        }
    }
    // A plain number at the end, optionally with "fps", is the frame rate.
    guess.fps = tokens.last().and_then(|t| t.trim_end_matches("fps").parse().ok()).filter(|&f: &i64| f > 0);
    guess
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_03_parameters_are_guessed_from_the_file_name() {
        let g = guess(Path::new("/x/raw_64x48_yuv420p10le_25.yuv"));
        assert_eq!(g, Guess { width: Some(64), height: Some(48), format: Some(PixelFormat::Yuv420P10), fps: Some(25) });
        let g = guess(Path::new("Clip-1920x1080-nv12-60fps.yuv"));
        assert_eq!((g.width, g.format, g.fps), (Some(1920), Some(PixelFormat::Nv12), Some(60)));
        assert_eq!(guess(Path::new("foo.yuv")), Guess::default());
    }

    #[test]
    fn raw_extensions() {
        assert!(is_raw(Path::new("a.YUV")));
        assert!(!is_raw(Path::new("a.y4m")));
        assert!(!is_raw(Path::new("a.mp4")));
    }
}

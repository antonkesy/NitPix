//! Pixel inspector (R-10): the values under the cursor for every slot, in the source's own format
//! at native bit depth, plus the display RGB.

use eframe::egui;
use nitpix_core::{PixelFormat, PlaneSample, Sample};
use nitpix_gpu::display::reference;

use crate::session::Session;
use crate::views::{Hover, source_at};

pub fn show(ui: &mut egui::Ui, session: &Session, hover: Option<Hover>) {
    let (Some(hover), Some(reference_size)) = (hover, session.reference_size()) else {
        ui.weak("Hover over an image to inspect its pixels.");
        return;
    };
    for (i, slot) in session.slots.iter().enumerate() {
        let (Some(shown), Some(size)) = (&slot.shown, slot.size()) else { continue };
        let s = source_at(hover.reference, reference_size, size, &slot.align).floor();
        ui.horizontal(|ui| {
            ui.strong(format!("{}", i + 1));
            ui.label(egui::RichText::new(slot.name()).weak());
        });
        let frame = &shown.frame.frame;
        if s.x < 0.0 || s.y < 0.0 || s.x >= size[0] as f32 || s.y >= size[1] as f32 {
            ui.label(format!("({}, {}) is outside the image", s.x, s.y));
            ui.add_space(4.0);
            continue;
        }
        let (x, y) = (s.x as u32, s.y as u32);
        let Some(samples) = frame.samples_at(x, y) else { continue };
        egui::Grid::new(("inspect", i)).num_columns(2).show(ui, |ui| {
            ui.label("Pixel");
            ui.monospace(format!("{x}, {y}  (frame {})", shown.frame.meta.number));
            ui.end_row();
            for sample in &samples {
                ui.label(plane_name(frame.format, sample.plane));
                ui.monospace(values(frame.format, sample));
                ui.end_row();
            }
            let rgba = reference::pixel(frame, &shown.display.conversion, x as usize, y as usize);
            ui.label("Display RGB");
            ui.monospace(format!("{:3} {:3} {:3}", rgba[0], rgba[1], rgba[2]));
            ui.end_row();
        });
        ui.add_space(6.0);
    }
}

fn plane_name(format: PixelFormat, plane: usize) -> &'static str {
    match (format.is_yuv(), format.planes().len(), plane) {
        (true, 2, 1) => "UV",
        (true, _, 0) => "Y",
        (true, _, 1) => "U",
        (true, _, 2) => "V",
        (false, 1, _) if format.planes()[0].components == 1 => "Y",
        (false, _, _) if format.has_alpha() => "RGBA",
        _ => "RGB",
    }
}

/// The plane's values, and for subsampled planes which chroma sample the pixel uses.
fn values(format: PixelFormat, sample: &PlaneSample) -> String {
    let numbers: Vec<String> = sample
        .values
        .iter()
        .map(|v| match v {
            Sample::Int(v) => format!("{v:4}"),
            Sample::Float(f) => format!("{f:.5}"),
        })
        .collect();
    let mut text = numbers.join(" ");
    let layout = format.planes()[sample.plane];
    if layout.shift_x > 0 || layout.shift_y > 0 {
        text += &format!("  @ {}, {}", sample.x, sample.y);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_names() {
        assert_eq!(plane_name(PixelFormat::Yuv420P10, 0), "Y");
        assert_eq!(plane_name(PixelFormat::Yuv420P10, 2), "V");
        assert_eq!(plane_name(PixelFormat::Nv12, 1), "UV");
        assert_eq!(plane_name(PixelFormat::Gray10, 0), "Y");
        assert_eq!(plane_name(PixelFormat::Rgb8, 0), "RGB");
        assert_eq!(plane_name(PixelFormat::Rgba16F, 0), "RGBA");
    }

    #[test]
    fn chroma_values_say_which_sample_is_used() {
        let s = PlaneSample { plane: 1, x: 12, y: 7, values: vec![Sample::Int(498)] };
        assert_eq!(values(PixelFormat::Yuv420P10, &s), " 498  @ 12, 7");
        let y = PlaneSample { plane: 0, x: 24, y: 14, values: vec![Sample::Int(523)] };
        assert_eq!(values(PixelFormat::Yuv420P10, &y), " 523");
    }
}

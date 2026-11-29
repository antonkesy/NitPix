//! Pixel inspector (R-10, R-38): for every source, at the pinned or hovered position, the raw
//! values per plane at native bit depth (and which chroma sample), normalized values, linear-light
//! RGB, luminance in cd/m², display RGB, the difference to the reference, and a neighbourhood grid.

use eframe::egui;
use nitpix_core::{PixelFormat, PlaneSample, Sample};
use nitpix_gpu::inspect::{Inspection, inspect, neighbourhood};

use crate::numeric::floor_u32;
use crate::session::Session;
use crate::views::{Hover, source_at};

/// Inspector settings that live between frames.
pub(crate) struct InspectorState {
    /// Neighbourhood grid size: 0 (off), 5 or 9.
    pub grid: u32,
    /// Plane shown in the grid.
    pub plane: usize,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self { grid: 5, plane: 0 }
    }
}

#[expect(clippy::too_many_lines, reason = "the inspector's sections top to bottom")]
pub(crate) fn show(ui: &mut egui::Ui, session: &mut Session, hover: Option<Hover>, state: &mut InspectorState) {
    ui.horizontal(|ui| match session.pin {
        Some(p) => {
            ui.label(format!("Pinned at {:.1}, {:.1}", p[0], p[1]));
            if ui.small_button("Unpin").clicked() {
                session.pin = None;
            }
        }
        None => {
            ui.weak("Click an image to pin a pixel.");
        }
    });
    ui.horizontal(|ui| {
        ui.label("Neighbourhood");
        for size in [0, 5, 9] {
            let label = if size == 0 { "off".to_owned() } else { format!("{size}×{size}") };
            ui.selectable_value(&mut state.grid, size, label);
        }
        if state.grid > 0 {
            ui.label("plane");
            for p in 0..3 {
                ui.selectable_value(&mut state.plane, p, format!("{p}"));
            }
        }
    });
    let position = session.pin.map(|p| egui::vec2(p[0], p[1])).or_else(|| hover.map(|h| h.reference));
    let (Some(position), Some(reference_size)) = (position, session.reference_size()) else {
        ui.weak("Hover over an image to inspect its pixels.");
        return;
    };

    for slot in &mut session.slots {
        slot.request_cpu_frame();
    }
    let inspections: Vec<Option<Inspection>> = (0..session.slots.len())
        .map(|i| {
            let slot = &session.slots[i];
            let (shown, frame, size) = (slot.shown.as_ref()?, slot.inspectable()?, slot.size()?);
            let s = source_at(position, reference_size, size, &slot.align).floor();
            if s.x < 0.0 || s.y < 0.0 {
                return None;
            }
            let settings = session.display_settings(i);
            inspect(&frame.frame, shown.display.conversion, &settings, floor_u32(s.x), floor_u32(s.y))
        })
        .collect();
    let reference = inspections.get(session.reference).cloned().flatten();
    let reference_format =
        session.slots.get(session.reference).and_then(|s| s.shown.as_ref()).map(|s| s.frame.frame.format);

    for (i, slot) in session.slots.iter().enumerate() {
        let Some(shown) = &slot.shown else { continue };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong(format!("{}", i + 1));
            ui.label(egui::RichText::new(slot.name()).weak());
            if i == session.reference {
                ui.weak("(reference)");
            }
        });
        let Some(inspection) = &inspections[i] else {
            if slot.inspectable().is_none() {
                ui.weak("frame is on the GPU; pause to read its pixels");
            } else {
                ui.label("outside the image");
            }
            continue;
        };
        let Some(frame) = slot.inspectable().map(|f| &f.frame) else { continue };
        let conversion = &shown.display.conversion;
        egui::Grid::new(("inspect", i)).num_columns(2).show(ui, |ui| {
            row(ui, "Pixel", format!("{}, {}  (frame {})", inspection.x, inspection.y, shown.frame.meta.number));
            for (sample, normalized) in inspection.samples.iter().zip(&inspection.normalized) {
                let values = values(frame.format, sample);
                let normalized: Vec<String> = normalized.iter().map(|v| format!("{v:.4}")).collect();
                row(ui, plane_name(frame.format, sample.plane), format!("{values}   ({})", normalized.join(" ")));
            }
            let [r, g, b] = inspection.linear;
            row(ui, "Linear RGB", format!("{r:.4} {g:.4} {b:.4}"));
            let nits = if conversion.is_hdr() { "" } else { " (SDR, 100 = white)" };
            row(ui, "Luminance", format!("{:.2} cd/m²{nits}", inspection.nits));
            let [r, g, b] = inspection.display;
            row(ui, "Display RGB", format!("{r:3} {g:3} {b:3}"));
            if frame.format.has_alpha() {
                row(ui, "Alpha", format!("{:.4}", inspection.alpha));
            }
            if i != session.reference
                && let Some(reference) = &reference
            {
                row(ui, "Δ reference", difference(inspection, reference, Some(frame.format) == reference_format));
            }
        });
        if state.grid > 0 && state.plane < frame.format.planes().len() {
            let grid = neighbourhood(frame, state.plane, inspection.x, inspection.y, state.grid);
            egui::Grid::new(("neighbourhood", i)).spacing([6.0, 2.0]).show(ui, |ui| {
                let center = state.grid as usize / 2;
                for (y, row) in grid.iter().enumerate() {
                    for (x, value) in row.iter().enumerate() {
                        let text = value.map_or("·".to_owned(), |v| match v {
                            Sample::Int(v) => v.to_string(),
                            Sample::Float(f) => format!("{f:.3}"),
                        });
                        let text = egui::RichText::new(text).monospace().size(11.0);
                        ui.label(if x == center && y == center {
                            text.strong().color(egui::Color32::YELLOW)
                        } else {
                            text
                        });
                    }
                    ui.end_row();
                }
            });
        }
    }
}

fn row(ui: &mut egui::Ui, key: &str, value: String) {
    ui.label(egui::RichText::new(key).weak());
    ui.monospace(value);
    ui.end_row();
}

/// Raw differences per plane when the pixel formats are the same (codes of different bit depths
/// or layouts can't be subtracted), and the luminance difference.
fn difference(a: &Inspection, reference: &Inspection, same_format: bool) -> String {
    let mut parts = Vec::new();
    if same_format {
        let raw: Vec<String> = a
            .samples
            .iter()
            .zip(&reference.samples)
            .flat_map(|(x, y)| x.values.iter().zip(&y.values))
            .map(|(x, y)| match (x, y) {
                (Sample::Int(x), Sample::Int(y)) => format!("{:+}", i64::from(*x) - i64::from(*y)),
                (Sample::Float(x), Sample::Float(y)) => format!("{:+.4}", x - y),
                _ => "?".into(),
            })
            .collect();
        parts.push(format!("raw {}", raw.join(" ")));
    }
    parts.push(format!("{:+.2} cd/m²", a.nits - reference.nits));
    parts.join(", ")
}

const fn plane_name(format: PixelFormat, plane: usize) -> &'static str {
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
    let text = numbers.join(" ");
    let layout = format.planes()[sample.plane];
    if layout.shift_x > 0 || layout.shift_y > 0 { format!("{text}  @ {}, {}", sample.x, sample.y) } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_38_raw_difference_only_for_the_same_format() {
        let inspection = |y: u32, nits: f32| Inspection {
            x: 0,
            y: 0,
            samples: vec![PlaneSample { plane: 0, x: 0, y: 0, values: vec![Sample::Int(y)] }],
            normalized: vec![vec![0.0]],
            linear: [0.0; 3],
            nits,
            display: [0; 3],
            alpha: 1.0,
        };
        let (a, b) = (inspection(659, 100.0), inspection(172, 70.0));
        assert_eq!(difference(&a, &b, true), "raw +487, +30.00 cd/m²");
        assert_eq!(difference(&a, &b, false), "+30.00 cd/m²");
    }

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

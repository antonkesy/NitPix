//! The Bitstream tab (R-48): each source's frame sizes or bitrate over the timeline, with its
//! keyframes, from the frame index (packet sizes, key flags). A click seeks there. Also the
//! keyframe marks under the timeline slider.

use eframe::egui;
use nitpix_media::FrameIndex;

use crate::session::Session;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BitstreamKind {
    /// Bytes per frame.
    FrameSize,
    /// kbit/s over the last second.
    Bitrate,
}

impl BitstreamKind {
    pub(crate) const ALL: [Self; 2] = [Self::FrameSize, Self::Bitrate];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::FrameSize => "Frame size (kB)",
            Self::Bitrate => "Bitrate (kbit/s, 1 s window)",
        }
    }
}

/// One color per slot, so a line and its keyframe marks match.
const COLORS: [egui::Color32; 4] = [
    egui::Color32::from_rgb(90, 160, 255),
    egui::Color32::from_rgb(255, 120, 90),
    egui::Color32::from_rgb(110, 210, 120),
    egui::Color32::from_rgb(220, 140, 255),
];

/// Bitrate window in seconds.
const WINDOW: f64 = 1.0;

/// kbit/s at each frame: the bytes of the frames starting within the `window` seconds up to and
/// including it. `times` are the frames' start times, ascending.
#[expect(clippy::while_float, reason = "the window's start only moves forward through ascending times")]
pub(crate) fn bitrate(times: &[f64], bytes: &[u32], window: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(times.len());
    let (mut first, mut sum) = (0, 0u64);
    for (i, &t) in times.iter().enumerate() {
        sum += u64::from(bytes[i]);
        while times[first] <= t - window {
            sum -= u64::from(bytes[first]);
            first += 1;
        }
        out.push(sum as f64 * 8.0 / 1000.0 / window);
    }
    out
}

/// A source's frames from its index: start times on the timeline, packet sizes, key flags. `None`
/// when the index has no packet sizes (sources indexed by decoding).
fn frames(index: &FrameIndex, time_of: impl Fn(usize) -> f64) -> Option<(Vec<f64>, Vec<u32>, Vec<bool>)> {
    let n = index.len();
    let entries: Vec<_> = (0..n).filter_map(|i| index.get(i)).collect();
    let bytes: Option<Vec<u32>> = entries.iter().map(|f| f.packet_size).collect();
    Some(((0..n).map(time_of).collect(), bytes?, entries.iter().map(|f| f.key).collect()))
}

pub(crate) fn ui(ui: &mut egui::Ui, session: &mut Session, kind: &mut BitstreamKind) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("bitstream kind").selected_text(kind.label()).show_ui(ui, |ui| {
            for k in BitstreamKind::ALL {
                ui.selectable_value(kind, k, k.label());
            }
        });
        ui.weak("Diamonds mark keyframes");
    });
    let mut lines = Vec::new();
    let mut missing = Vec::new();
    for (i, slot) in session.slots.iter().enumerate() {
        let (Some(index), Some(timing)) = (&slot.index, &slot.timing) else { continue };
        let name = format!("{} {}", i + 1, slot.name());
        let Some((times, bytes, keys)) = frames(index, |n| timing.time_of(n)) else {
            missing.push(name);
            continue;
        };
        let values: Vec<f64> = match kind {
            BitstreamKind::FrameSize => bytes.iter().map(|&b| f64::from(b) / 1000.0).collect(),
            BitstreamKind::Bitrate => bitrate(&times, &bytes, WINDOW),
        };
        let points: Vec<[f64; 2]> = times.iter().zip(&values).map(|(&t, &v)| [t, v]).collect();
        let key_points: Vec<[f64; 2]> = points.iter().zip(&keys).filter(|(_, k)| **k).map(|(p, _)| *p).collect();
        lines.push((name, points, key_points, COLORS[i % COLORS.len()]));
    }
    if !missing.is_empty() {
        ui.weak(format!("No packet sizes (indexed by decoding): {}", missing.join(", ")));
    }
    let time = session.time;
    let response = egui_plot::Plot::new("bitstream")
        .legend(egui_plot::Legend::default())
        .allow_scroll(false)
        .x_axis_label("time (s)")
        .show(ui, |plot| {
            for (name, points, keys, color) in lines {
                plot.line(egui_plot::Line::new(name.clone(), points).color(color));
                plot.points(
                    egui_plot::Points::new(name, keys).color(color).shape(egui_plot::MarkerShape::Diamond).radius(4.0),
                );
            }
            plot.vline(egui_plot::VLine::new("current", time));
            (plot.response().clicked()).then(|| plot.pointer_coordinate()).flatten()
        });
    if let Some(point) = response.inner {
        session.seek(point.x.clamp(0.0, session.end()));
    }
}

/// Marks the reference's keyframes under the timeline slider (`slider`: its rectangle).
pub(crate) fn keyframe_strip(ui: &mut egui::Ui, session: &Session, slider: egui::Rect) {
    let rect = egui::Rect::from_min_size(slider.left_bottom(), egui::vec2(slider.width(), 4.0));
    ui.allocate_rect(rect, egui::Sense::hover());
    let Some(index) = session.reference().and_then(|s| s.index.as_ref()) else { return };
    let last = index.len().saturating_sub(1).max(1) as f32;
    // The slider's handle centre runs from one handle radius in from each end.
    let inset = slider.height() / 2.0;
    let painter = ui.painter_at(rect);
    for n in (0..index.len()).filter(|&n| index.get(n).is_some_and(|f| f.key)) {
        let x = rect.left() + inset + (rect.width() - 2.0 * inset) * n as f32 / last;
        painter.vline(x, rect.y_range(), egui::Stroke::new(1.0, egui::Color32::from_rgb(255, 190, 60)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_48_bitrate_sums_the_last_second() {
        // 4 fps, 1000 bytes each: one second holds 4 frames = 32 kbit/s once the window is full.
        let times: Vec<f64> = (0..8).map(|i| f64::from(i) * 0.25).collect();
        let rate = bitrate(&times, &[1000; 8], 1.0);
        assert_eq!(rate, [8.0, 16.0, 24.0, 32.0, 32.0, 32.0, 32.0, 32.0]);
        // A big keyframe leaves the window one second later.
        let mut bytes = [1000; 8];
        bytes[0] = 9000;
        let rate = bitrate(&times, &bytes, 1.0);
        assert_eq!((rate[3], rate[4]), (96.0, 32.0));
    }
}

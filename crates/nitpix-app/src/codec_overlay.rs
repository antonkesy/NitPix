//! QP and motion-vector overlays (R-49, D-89): what the decoder exported for the shown frame,
//! drawn over each view. Quantizers tint each block from green (fine) to red (coarse); motion
//! vectors are arrows from where a block's content was in the reference frame to where it is now.

use eframe::egui;
use nitpix_core::colorimetry::unit_to_u8;
use nitpix_core::{CodecData, MotionVector};
use nitpix_gpu::view::HalfPlane;

use crate::slot::Align;
use crate::views::{ViewGeom, reference_of};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CodecOverlay {
    pub qp: bool,
    pub motion: bool,
}

impl CodecOverlay {
    /// Either overlay is on: sources must be decoded in software, exporting the data.
    pub(crate) const fn any(self) -> bool {
        self.qp || self.motion
    }
}

/// Past references in cyan, future ones in magenta.
const PAST: egui::Color32 = egui::Color32::from_rgb(60, 220, 255);
const FUTURE: egui::Color32 = egui::Color32::from_rgb(255, 80, 220);

/// Green → yellow → red over `t` in 0..1, translucent.
fn qp_color(t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let (r, g) = if t < 0.5 { (2.0 * t, 1.0) } else { (1.0, 2.0 * (1.0 - t)) };
    egui::Color32::from_rgba_unmultiplied(unit_to_u8(r), unit_to_u8(g), 0, 110)
}

/// Where a view shows the overlay of one source.
pub(crate) struct Placement<'a> {
    pub geom: &'a ViewGeom,
    pub ppp: f32,
    pub reference: [u32; 2],
    pub size: [u32; 2],
    pub align: &'a Align,
    /// A split view's side: only what lies on it is drawn.
    pub clip: Option<HalfPlane>,
}

impl Placement<'_> {
    /// Source pixel position → screen point.
    fn screen(&self, s: [f32; 2]) -> egui::Pos2 {
        let p = self.geom.screen_of(reference_of(egui::vec2(s[0], s[1]), self.reference, self.size, self.align));
        (p.to_vec2() / self.ppp).to_pos2()
    }

    fn on_side(&self, p: egui::Pos2) -> bool {
        self.clip.is_none_or(|c| c.contains([p.x * self.ppp, p.y * self.ppp]))
    }
}

/// Draws the overlays; returns the legend text for the view's badge, if any.
pub(crate) fn draw(
    painter: &egui::Painter,
    at: &Placement<'_>,
    data: Option<&CodecData>,
    overlay: CodecOverlay,
) -> Option<String> {
    let visible = painter.clip_rect();
    let mut legend = Vec::new();
    if overlay.qp {
        match data.and_then(|d| d.qp.as_ref()) {
            Some(qp) => {
                let (lo, hi) = qp.scale.range();
                for b in &qp.blocks {
                    // Coded macroblocks can reach past the frame's edge.
                    let end = [(b.x + b.w).min(at.size[0]) as f32, (b.y + b.h).min(at.size[1]) as f32];
                    let rect = egui::Rect::from_two_pos(at.screen([b.x as f32, b.y as f32]), at.screen(end));
                    if rect.intersects(visible) && at.on_side(rect.center()) {
                        painter.rect_filled(rect, 0.0, qp_color((b.qp - lo) as f32 / (hi - lo) as f32));
                    }
                }
                let detail =
                    if qp.blocks.is_empty() { "frame only".to_owned() } else { format!("mean {:.1}", qp.mean()) };
                legend.push(format!("{} {lo} green – {hi} red, {detail}", qp.scale.label()));
            }
            None => legend.push("no QP from this decoder".to_owned()),
        }
    }
    if overlay.motion {
        match data.and_then(|d| d.motion.as_ref()) {
            Some(vectors) => {
                // Blocks of the coded area past the frame's edge aren't shown.
                let shown = |v: &&MotionVector| v.dst[0] < at.size[0] as f32 && v.dst[1] < at.size[1] as f32;
                for v in vectors.iter().filter(shown) {
                    let (from, to) = (at.screen(v.src), at.screen(v.dst));
                    if !visible.contains(to) || !at.on_side(to) || (to - from).length() < 0.5 {
                        continue;
                    }
                    let color = if v.direction > 0 { FUTURE } else { PAST };
                    painter.arrow(from, to - from, egui::Stroke::new(1.0, color));
                }
                legend.push(format!("{} vectors: cyan from earlier, magenta from later frames", vectors.len()));
            }
            None => legend.push("no motion vectors in this frame".to_owned()),
        }
    }
    (!legend.is_empty()).then(|| legend.join(" · "))
}

/// What the overlays can show for a codec, for the hover text.
pub(crate) const fn support() -> &'static str {
    "Decodes in software, which exports the data: QP from H.264, VP9 and MPEG-2; motion vectors from H.264, \
     MPEG-2, MPEG-4 Part 2 and H.263. HEVC and AV1 decoders export neither."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_49_qp_colors_run_green_to_red() {
        assert_eq!(qp_color(0.0), egui::Color32::from_rgba_unmultiplied(0, 255, 0, 110));
        assert_eq!(qp_color(0.5), egui::Color32::from_rgba_unmultiplied(255, 255, 0, 110));
        assert_eq!(qp_color(1.0), egui::Color32::from_rgba_unmultiplied(255, 0, 0, 110));
    }
}

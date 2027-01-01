//! The comparison views: layout cells, synced zoom and pan, split and difference views, and
//! drawing through `nitpix_gpu::view` (R-05 to R-09, R-17, R-40). The metrics region (R-21) is
//! outlined on every view and drawn with Ctrl+drag.
//!
//! All views share one zoom and center in reference pixels. Each source is mapped onto the
//! reference grid by the width ratio of the two sizes, times the slot's manual scale, plus its
//! manual offset; it is drawn straight from its own pixels, never pre-scaled (R-40, D-07).

use std::sync::{Arc, Mutex};

use eframe::{egui, egui_wgpu};
use nitpix_gpu::maps::MetricMap;
use nitpix_gpu::view::{
    DiffMode, Difference, DisplaySettings, GRID_ZOOM, HalfPlane, PreparedLayer, ViewLayer, ViewRenderer,
};

use crate::codec_overlay::{self, CodecOverlay, Placement};
use crate::metric_map::ShownMap;
use crate::metrics::Roi;
use crate::numeric::floor_u32;
use crate::session::{Layout, Session, SharedView, SplitKind};
use crate::slot::Align;
use crate::theme;

pub(crate) const MIN_ZOOM: f32 = 1.0 / 16.0;
pub(crate) const MAX_ZOOM: f32 = 64.0;

/// Below this zoom the hovered pixel isn't outlined.
const OUTLINE_ZOOM: f32 = 4.0;

/// The loupe magnifies the view this much, within `LOUPE_ZOOM` physical pixels per reference
/// pixel (R-46).
const LOUPE_FACTOR: f32 = 8.0;
const LOUPE_ZOOM: (f32, f32) = (16.0, 128.0);

/// One view on screen, in physical pixels, with the shared zoom and center resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewGeom {
    pub rect: egui::Rect,
    /// Physical pixels per reference pixel.
    pub zoom: f32,
    /// Reference pixel at the view center.
    pub center: egui::Vec2,
}

impl ViewGeom {
    pub(crate) fn new(rect: egui::Rect, view: &SharedView, reference: [u32; 2]) -> Self {
        let size = egui::vec2(reference[0] as f32, reference[1] as f32);
        let fit = (rect.width() / size.x).min(rect.height() / size.y).clamp(MIN_ZOOM, MAX_ZOOM);
        let zoom = view.zoom.unwrap_or(fit);
        let center = view.center.map_or(size / 2.0, |c| egui::vec2(c[0], c[1]));
        Self { rect, zoom, center }
    }

    /// The reference position under physical pixel `p`.
    pub(crate) fn reference_at(&self, p: egui::Pos2) -> egui::Vec2 {
        self.center + (p - self.rect.center()) / self.zoom
    }

    /// The physical pixel showing reference position `r`.
    pub(crate) fn screen_of(&self, r: egui::Vec2) -> egui::Pos2 {
        self.rect.center() + (r - self.center) * self.zoom
    }
}

/// Reference pixels per source pixel for a slot (R-40).
pub(crate) fn ratio(reference: [u32; 2], source: [u32; 2], align: &Align) -> f32 {
    reference[0] as f32 / source[0] as f32 * align.scale
}

/// The source position shown at reference position `r`.
pub(crate) fn source_at(r: egui::Vec2, reference: [u32; 2], source: [u32; 2], align: &Align) -> egui::Vec2 {
    (r - egui::vec2(align.offset[0], align.offset[1])) / ratio(reference, source, align)
}

/// The reference position of source position `s`.
pub(crate) fn reference_of(s: egui::Vec2, reference: [u32; 2], source: [u32; 2], align: &Align) -> egui::Vec2 {
    s * ratio(reference, source, align) + egui::vec2(align.offset[0], align.offset[1])
}

/// How the view shader draws `source` in `geom`.
pub(crate) fn layer(
    geom: &ViewGeom,
    reference: [u32; 2],
    source: [u32; 2],
    align: &Align,
    clip: Option<HalfPlane>,
    display: DisplaySettings,
) -> ViewLayer {
    let k = ratio(reference, source, align);
    // source = ((p - rect_center) / zoom + center - align_offset) / k
    let offset =
        (geom.center - geom.rect.center().to_vec2() / geom.zoom - egui::vec2(align.offset[0], align.offset[1])) / k;
    ViewLayer {
        scale: 1.0 / (geom.zoom * k),
        offset: [offset.x, offset.y],
        src_size: source,
        clip,
        grid: geom.zoom * k >= GRID_ZOOM,
        display,
        difference: None,
    }
}

fn physical(rect: egui::Rect, ppp: f32) -> egui::Rect {
    egui::Rect::from_min_max(physical_pos(rect.min, ppp), physical_pos(rect.max, ppp))
}

fn physical_pos(p: egui::Pos2, ppp: f32) -> egui::Pos2 {
    egui::pos2(p.x * ppp, p.y * ppp)
}

/// The loupe's zoom for a view at `zoom` (physical pixels per reference pixel).
fn loupe_zoom(zoom: f32) -> f32 {
    (zoom * LOUPE_FACTOR).clamp(LOUPE_ZOOM.0, LOUPE_ZOOM.1).max(zoom)
}

/// The loupe's square (points) next to `at`, below and right of it unless that leaves the cell.
fn loupe_rect(cell: egui::Rect, at: egui::Pos2) -> egui::Rect {
    let side = (cell.width().min(cell.height()) * 0.45).min(260.0);
    let gap = 24.0;
    let mut min = at + egui::vec2(gap, gap);
    if min.x + side > cell.right() {
        min.x = at.x - gap - side;
    }
    if min.y + side > cell.bottom() {
        min.y = at.y - gap - side;
    }
    egui::Rect::from_min_size(min, egui::vec2(side, side))
}

/// The two half-planes of a split view: (side A, side B).
pub(crate) fn split_planes(rect: egui::Rect, kind: SplitKind, position: f32) -> (HalfPlane, HalfPlane) {
    let (normal, point) = match kind {
        SplitKind::Vertical => (egui::vec2(1.0, 0.0), rect.lerp_inside(egui::vec2(position, 0.5))),
        SplitKind::Horizontal => (egui::vec2(0.0, 1.0), rect.lerp_inside(egui::vec2(0.5, position))),
        SplitKind::Diagonal => (egui::vec2(1.0, 1.0).normalized(), rect.lerp_inside(egui::vec2(position, position))),
    };
    let d = normal.dot(point.to_vec2());
    let b = HalfPlane { normal: [normal.x, normal.y], d };
    let a = HalfPlane { normal: [-normal.x, -normal.y], d: -d };
    (a, b)
}

/// What one cell of the layout shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cell {
    Slot(usize),
    Split {
        a: usize,
        b: usize,
    },
    /// a − b: the reference and another source, or swapped (R-17, R-47).
    Difference {
        a: usize,
        b: usize,
    },
    /// No source yet; dropping a file here opens it into slot `index`.
    Empty(usize),
}

/// The cells of the current layout and their rectangles (in points).
pub(crate) fn cells(session: &Session, rect: egui::Rect) -> Vec<(egui::Rect, Cell)> {
    let n = session.slots.len();
    let cell = |i: usize| if i < n { Cell::Slot(i) } else { Cell::Empty(i.min(n)) };
    let gap = 2.0;
    match session.layout {
        Layout::Single => vec![(rect, if n == 0 { Cell::Empty(0) } else { Cell::Slot(session.active) })],
        Layout::Split if n >= 2 => vec![(rect, Cell::Split { a: session.split.a, b: session.split.b })],
        Layout::Split => vec![(rect, cell(0))],
        Layout::Difference => match session.diff_pair() {
            Some((a, b)) => vec![(rect, Cell::Difference { a, b })],
            None => vec![(rect, cell(0))],
        },
        Layout::SideBySide => {
            let w = (rect.width() - gap) / 2.0;
            (0..2)
                .map(|i| {
                    (
                        egui::Rect::from_min_size(
                            rect.min + egui::vec2(i as f32 * (w + gap), 0.0),
                            egui::vec2(w, rect.height()),
                        ),
                        cell(i),
                    )
                })
                .collect()
        }
        Layout::Stacked => {
            let h = (rect.height() - gap) / 2.0;
            (0..2)
                .map(|i| {
                    let min = rect.min + egui::vec2(0.0, i as f32 * (h + gap));
                    (egui::Rect::from_min_size(min, egui::vec2(rect.width(), h)), cell(i))
                })
                .collect()
        }
        Layout::Grid => {
            let size = egui::vec2((rect.width() - gap) / 2.0, (rect.height() - gap) / 2.0);
            (0..4)
                .map(|i| {
                    let offset = egui::vec2((i % 2) as f32 * (size.x + gap), (i / 2) as f32 * (size.y + gap));
                    (egui::Rect::from_min_size(rect.min + offset, size), cell(i))
                })
                .collect()
        }
    }
}

/// A frame's two textures from `nitpix_gpu::display::DisplayTexture`.
type FrameViews = (wgpu::TextureView, wgpu::TextureView);

/// One layer of a cell, as the paint callback draws it.
struct DrawnLayer {
    frame: FrameViews,
    /// The second frame of a difference.
    other: Option<FrameViews>,
    /// The metric map of a map mode.
    map: Option<Arc<MetricMap>>,
    layer: ViewLayer,
}

/// Paint callback drawing a cell's layers with NitPix's own view shader.
struct ViewCallback {
    layers: Vec<DrawnLayer>,
    prepared: Mutex<Vec<PreparedLayer>>,
}

impl egui_wgpu::CallbackTrait for ViewCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(renderer) = resources.get::<ViewRenderer>() {
            let prepared = self
                .layers
                .iter()
                .map(|d| {
                    let other = d.other.as_ref().map(|(w, c)| (w, c));
                    renderer.prepare(device, &d.frame.0, &d.frame.1, other, d.map.as_deref(), &d.layer)
                })
                .collect();
            *self.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = prepared;
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(renderer) = callback_resources.get::<ViewRenderer>() {
            for layer in self.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
                renderer.draw(render_pass, layer);
            }
        }
    }
}

/// The view interaction state that lives between frames.
#[derive(Default)]
pub(crate) struct ViewsState {
    /// The loupe stays on (M); otherwise it shows while Alt is held (R-46).
    pub loupe: bool,
    dragging_divider: bool,
    /// Where a Ctrl+drag for the metrics region started, in reference pixels.
    roi_start: Option<egui::Vec2>,
}

impl ViewsState {
    pub(crate) fn new(loupe: bool) -> Self {
        Self { loupe, ..Default::default() }
    }
}

/// Where the pointer is: a reference position, for the inspector (R-10).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hover {
    pub reference: egui::Vec2,
}

/// Results of drawing the views this frame.
pub(crate) struct ViewsOutput {
    pub hover: Option<Hover>,
    /// A file dropped on a cell: (slot index to open into, path).
    pub dropped: Option<(usize, std::path::PathBuf)>,
    /// The zoom the views use (physical pixels per reference pixel), also when fitting.
    pub zoom: Option<f32>,
}

/// `map` is the metric map for a difference view in a map mode (R-44).
#[expect(clippy::too_many_lines, reason = "input, layout and drawing of every cell in one pass")]
pub(crate) fn show(
    ui: &egui::Ui,
    session: &mut Session,
    state: &mut ViewsState,
    roi: &mut Option<Roi>,
    map: Option<&ShownMap>,
    overlay: CodecOverlay,
) -> ViewsOutput {
    let rect = ui.available_rect_before_wrap();
    let ppp = ui.ctx().pixels_per_point();
    let cells = cells(session, rect);
    let reference = session.reference_size();
    let mut hover = None;
    let mut dropped = None;
    let mut zoom = None;

    let drop = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
    let pointer = ui.ctx().input(|i| i.pointer.hover_pos());
    // The loupe follows the reference position under the pointer in every cell, or the pinned
    // pixel's centre while the pointer is elsewhere (R-46).
    let loupe_at = (state.loupe || ui.input(|i| i.modifiers.alt))
        .then(|| {
            let reference = reference?;
            let hovered = pointer.and_then(|p| {
                let (r, _) = cells.iter().find(|(r, c)| r.contains(p) && !matches!(c, Cell::Empty(_)))?;
                Some(ViewGeom::new(physical(*r, ppp), &session.view, reference).reference_at(physical_pos(p, ppp)))
            });
            hovered.or_else(|| session.pin.map(|p| egui::vec2(p[0].floor() + 0.5, p[1].floor() + 0.5)))
        })
        .flatten();

    for (index, &(cell_rect, cell)) in cells.iter().enumerate() {
        let response = ui.interact(cell_rect, ui.make_persistent_id(("view", index)), egui::Sense::click_and_drag());
        let px_rect = egui::Rect::from_min_max(
            (cell_rect.min.to_vec2() * ppp).to_pos2(),
            (cell_rect.max.to_vec2() * ppp).to_pos2(),
        );
        ui.painter().rect_filled(cell_rect, 0.0, theme::IMAGE_SURROUND);

        if let (Some(path), Some(p)) = (&drop, pointer)
            && cell_rect.contains(p)
        {
            let target = match cell {
                Cell::Slot(i) | Cell::Empty(i) => i,
                Cell::Difference { b, .. } => b,
                Cell::Split { a, b } => {
                    let (plane_a, _) = split_planes(px_rect, session.split.kind, session.split.position);
                    if plane_a.contains([p.x * ppp, p.y * ppp]) { a } else { b }
                }
            };
            dropped = Some((target, path.clone()));
        }

        let Some(reference) = reference else {
            drop_cell(ui, cell_rect, "Drop a file here", "or choose “Add source” above");
            continue;
        };
        let geom = ViewGeom::new(px_rect, &session.view, reference);

        // Zoom around the cursor and pan, shared by all views (R-08).
        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let factor = pinch * (scroll * 0.002).exp();
            if (factor - 1.0).abs() > f32::EPSILON
                && let Some(p) = response.hover_pos()
            {
                let p = egui::pos2(p.x * ppp, p.y * ppp);
                let under = geom.reference_at(p);
                let zoom = (geom.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                let center = under - (p - px_rect.center()) / zoom;
                session.view = SharedView { zoom: Some(zoom), center: Some([center.x, center.y]) };
            }
        }
        let divider = matches!(cell, Cell::Split { .. })
            .then(|| split_planes(px_rect, session.split.kind, session.split.position));
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        if response.drag_started()
            && ctrl
            && let Some(p) = response.interact_pointer_pos()
        {
            state.roi_start = Some(geom.reference_at(egui::pos2(p.x * ppp, p.y * ppp)));
        }
        if let Some(start) = state.roi_start {
            // R-21: Ctrl+drag draws the metrics region, in reference pixels.
            if let Some(p) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                let end = geom.reference_at(egui::pos2(p.x * ppp, p.y * ppp));
                let (min, max) = (start.min(end).max(egui::Vec2::ZERO), start.max(end));
                let r = Roi {
                    x: floor_u32(min.x),
                    y: floor_u32(min.y),
                    w: floor_u32(max.x - min.x),
                    h: floor_u32(max.y - min.y),
                };
                if let Some(r) = r.snapped(reference[0], reference[1]) {
                    *roi = Some(r);
                }
            }
            if response.drag_stopped() {
                state.roi_start = None;
            }
        } else if response.drag_started()
            && let (Some((_, plane_b)), Some(p)) = (divider, response.interact_pointer_pos())
        {
            let distance = plane_b.normal[0] * p.x * ppp + plane_b.normal[1] * p.y * ppp - plane_b.d;
            state.dragging_divider = distance.abs() < 8.0 * ppp;
        }
        if response.dragged() && state.roi_start.is_none() {
            if state.dragging_divider {
                if let Some(p) = response.interact_pointer_pos() {
                    session.split.position = split_position(cell_rect, session.split.kind, p);
                }
            } else {
                let center = geom.center - response.drag_delta() * ppp / geom.zoom;
                session.view = SharedView { zoom: Some(geom.zoom), center: Some([center.x, center.y]) };
            }
        }
        if response.drag_stopped() {
            state.dragging_divider = false;
        }
        if response.double_clicked() {
            session.view = SharedView::default();
        } else if response.clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            // Pin the clicked position for the inspector (R-38).
            let r = geom.reference_at(egui::pos2(p.x * ppp, p.y * ppp));
            session.pin = Some([r.x, r.y]);
        }
        // Re-resolve after interaction so this frame draws the new view.
        let geom = ViewGeom::new(px_rect, &session.view, reference);
        zoom.get_or_insert(geom.zoom);

        if let Some(p) = response.hover_pos() {
            let r = geom.reference_at(egui::pos2(p.x * ppp, p.y * ppp));
            hover = Some(Hover { reference: r });
        }

        let layers: Vec<(usize, Option<HalfPlane>)> = match cell {
            Cell::Slot(i) | Cell::Difference { a: i, .. } => vec![(i, None)],
            Cell::Split { a, b } => match divider {
                Some((plane_a, plane_b)) => vec![(a, Some(plane_a)), (b, Some(plane_b))],
                None => vec![(a, None)],
            },
            Cell::Empty(_) => {
                drop_cell(ui, cell_rect, "Drop a file here", "to compare it with the others");
                continue;
            }
        };
        // The difference view's second source: same size required (R-41).
        let mut other = None;
        if let Cell::Difference { a, b } = cell {
            let size = |i: usize| session.slots.get(i).and_then(super::slot::Slot::size);
            if let (Some(sa), Some(sb)) = (size(a), size(b))
                && sa != sb
            {
                let sizes = format!("{}×{} and {}×{}", sa[0], sa[1], sb[0], sb[1]);
                note_cell(ui, cell_rect, "The difference needs sources of equal size", &sizes);
                continue;
            }
            other = session
                .slots
                .get(b)
                .and_then(|s| s.shown.as_ref())
                .map(|shown| (shown.display.working_view.clone(), shown.display.codes_view.clone()));
            if other.is_none() {
                continue;
            }
        }
        // The loupe's rectangle (points) and view, where this cell shows the loupe's position.
        let loupe = loupe_at.and_then(|r| {
            let at = (geom.screen_of(r).to_vec2() / ppp).to_pos2();
            cell_rect.contains(at).then(|| {
                let rect = loupe_rect(cell_rect, at);
                (rect, ViewGeom { rect: physical(rect, ppp), zoom: loupe_zoom(geom.zoom), center: r }, at)
            })
        });
        let mut drawn = Vec::new();
        let mut loupe_drawn = Vec::new();
        for (i, clip) in &layers {
            let Some(slot) = session.slots.get(*i) else { continue };
            let (Some(shown), Some(size)) = (&slot.shown, slot.size()) else { continue };
            let display = session.display_settings(*i);
            let mut l = layer(&geom, reference, size, &slot.align, *clip, display);
            if other.is_some() {
                l.difference = Some(Difference { mode: session.diff.mode, amplify: session.diff.amplify });
            }
            let map = map.and_then(|m| m.map.clone()).filter(|_| other.is_some());
            let frame = (shown.display.working_view.clone(), shown.display.codes_view.clone());
            // In a split, the loupe shows the side its position is on, unclipped.
            if let Some((_, loupe_geom, at)) = &loupe
                && clip.is_none_or(|c| c.contains([at.x * ppp, at.y * ppp]))
            {
                let mut ll = layer(loupe_geom, reference, size, &slot.align, None, display);
                ll.difference = l.difference;
                loupe_drawn.push(DrawnLayer {
                    frame: frame.clone(),
                    other: other.clone(),
                    map: map.clone(),
                    layer: ll,
                });
            }
            drawn.push(DrawnLayer { frame, other: other.clone(), map, layer: l });
        }
        if !drawn.is_empty() {
            let callback = ViewCallback { layers: drawn, prepared: Mutex::new(Vec::new()) };
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(cell_rect, callback));
        }
        // QP and motion vectors over the frame, under the loupe (R-49).
        let mut legends = Vec::new();
        if overlay.any() {
            let painter = ui.painter().with_clip_rect(cell_rect);
            for (i, clip) in &layers {
                let Some(slot) = session.slots.get(*i) else { continue };
                let (Some(shown), Some(size)) = (&slot.shown, slot.size()) else { continue };
                let at = Placement { geom: &geom, ppp, reference, size, align: &slot.align, clip: *clip };
                legends.extend(codec_overlay::draw(&painter, &at, shown.frame.meta.codec_data.as_deref(), overlay));
            }
        }
        if let Some((rect, loupe_geom, _)) = &loupe
            && !loupe_drawn.is_empty()
        {
            let painter = ui.painter().with_clip_rect(cell_rect);
            painter.rect_filled(*rect, 0.0, theme::IMAGE_SURROUND);
            let callback = ViewCallback { layers: loupe_drawn, prepared: Mutex::new(Vec::new()) };
            painter.add(egui_wgpu::Callback::new_paint_callback(*rect, callback));
            painter.rect_stroke(*rect, 0.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Outside);
            let label = format!("{:.0}×", loupe_geom.zoom / ppp);
            badge(&painter, rect.left_bottom() + egui::vec2(4.0, -4.0), egui::Align2::LEFT_BOTTOM, &label, None, None);
        }

        let painter = ui.painter().with_clip_rect(cell_rect);
        // Outline the hovered pixel (yellow) and the pinned one (cyan) of each source (R-10, R-38).
        let hovered =
            hover.filter(|_| pointer.is_some_and(|p| rect.contains(p))).map(|h| (h.reference, egui::Color32::YELLOW));
        let pinned = session.pin.map(|p| (egui::vec2(p[0], p[1]), egui::Color32::from_rgb(0, 220, 255)));
        for (position, color) in hovered.into_iter().chain(pinned) {
            for (i, _) in &layers {
                let Some(slot) = session.slots.get(*i) else { continue };
                let Some(size) = slot.size() else { continue };
                if geom.zoom * ratio(reference, size, &slot.align) < OUTLINE_ZOOM {
                    continue;
                }
                let s = source_at(position, reference, size, &slot.align).floor();
                let min = geom.screen_of(reference_of(s, reference, size, &slot.align));
                let max = geom.screen_of(reference_of(s + egui::vec2(1.0, 1.0), reference, size, &slot.align));
                let r = egui::Rect::from_min_max((min.to_vec2() / ppp).to_pos2(), (max.to_vec2() / ppp).to_pos2());
                painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, color), egui::StrokeKind::Outside);
            }
        }
        if let Some((_, plane_b)) = divider {
            draw_divider(&painter, cell_rect, session.split.kind, session.split.position, plane_b);
        }
        if let Some(r) = roi {
            let min = geom.screen_of(egui::vec2(r.x as f32, r.y as f32));
            let max = geom.screen_of(egui::vec2((r.x + r.w) as f32, (r.y + r.h) as f32));
            let rect = egui::Rect::from_min_max((min.to_vec2() / ppp).to_pos2(), (max.to_vec2() / ppp).to_pos2());
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.5, egui::Color32::from_rgb(255, 150, 40)),
                egui::StrokeKind::Outside,
            );
        }
        for (k, legend) in legends.iter().enumerate() {
            let pos = cell_rect.right_bottom() + egui::vec2(-6.0, -6.0 - 22.0 * k as f32);
            badge(&painter, pos, egui::Align2::RIGHT_BOTTOM, legend, None, None);
        }
        for (k, (i, _)) in layers.iter().enumerate() {
            let Some(slot) = session.slots.get(*i) else { continue };
            let mut label = format!("{} {}", i + 1, slot.name());
            if let Cell::Difference { b, .. } = cell {
                let name = session.slots.get(b).map_or(String::new(), super::slot::Slot::name);
                let amplify = session.diff.amplify;
                label = match session.diff.mode {
                    DiffMode::SsimMap => format!("1 − SSIM: {label} vs. {} {name}, ×{amplify}", b + 1),
                    DiffMode::FlipMap => format!("FLIP: {label} vs. {} {name}", b + 1),
                    _ => format!("|{label} − {} {name}| ×{amplify}", b + 1),
                };
                if let Some(note) = map.and_then(|m| m.note.as_deref()) {
                    badge(
                        &painter,
                        cell_rect.left_bottom() + egui::vec2(6.0, -6.0),
                        egui::Align2::LEFT_BOTTOM,
                        note,
                        None,
                        None,
                    );
                }
            }
            let anchor = if k == 0 {
                (cell_rect.left_top() + egui::vec2(6.0, 6.0), egui::Align2::LEFT_TOP)
            } else {
                (cell_rect.right_top() + egui::vec2(-6.0, 6.0), egui::Align2::RIGHT_TOP)
            };
            let colored = (!matches!(cell, Cell::Difference { .. })).then_some(*i);
            badge(&painter, anchor.0, anchor.1, &label, colored, slot.error.as_deref());
        }
    }
    ViewsOutput { hover, dropped, zoom }
}

fn split_position(rect: egui::Rect, kind: SplitKind, p: egui::Pos2) -> f32 {
    let rel = (p - rect.min) / rect.size();
    match kind {
        SplitKind::Vertical => rel.x,
        SplitKind::Horizontal => rel.y,
        SplitKind::Diagonal => f32::midpoint(rel.x, rel.y),
    }
    .clamp(0.0, 1.0)
}

fn draw_divider(painter: &egui::Painter, rect: egui::Rect, kind: SplitKind, position: f32, _plane: HalfPlane) {
    let stroke = egui::Stroke::new(1.5, egui::Color32::from_white_alpha(200));
    let points = match kind {
        SplitKind::Vertical => {
            let x = rect.lerp_inside(egui::vec2(position, 0.0)).x;
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())]
        }
        SplitKind::Horizontal => {
            let y = rect.lerp_inside(egui::vec2(0.0, position)).y;
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)]
        }
        SplitKind::Diagonal => {
            // The line x + y = c through the point at `position` along the main diagonal.
            let c = rect.lerp_inside(egui::vec2(position, position));
            let s = c.x + c.y;
            let far = rect.width() + rect.height();
            [
                egui::pos2(s - rect.top() + far, rect.top() - far),
                egui::pos2(s - rect.bottom() - far, rect.bottom() + far),
            ]
        }
    };
    painter.line_segment(points, stroke);
}

/// A label over an image. `slot` adds the source's color.
fn badge(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: egui::Align2,
    text: &str,
    slot: Option<usize>,
    error: Option<&str>,
) {
    const PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);
    const BAR: f32 = 3.0;
    let text = error.map_or_else(|| text.to_owned(), |e| format!("{text}: {e}"));
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.5), egui::Color32::WHITE);
    let bar = if slot.is_some() { egui::vec2(BAR + 6.0, 0.0) } else { egui::Vec2::ZERO };
    let rect = align.anchor_size(pos, galley.size() + 2.0 * PADDING + bar);
    painter.rect_filled(rect, 6.0, egui::Color32::from_black_alpha(190));
    if let Some(slot) = slot {
        let min = rect.min + egui::vec2(PADDING.x, 6.0);
        let bar = egui::Rect::from_min_max(min, egui::pos2(min.x + BAR, rect.bottom() - 6.0));
        painter.rect_filled(bar, 1.5, theme::source_color(slot));
    }
    painter.galley(rect.min + PADDING + bar, galley, egui::Color32::WHITE);
}

/// A view without an image: an invitation to drop a file, highlighted while one is held over it.
fn drop_cell(ui: &egui::Ui, rect: egui::Rect, title: &str, text: &str) {
    let painter = ui.painter().with_clip_rect(rect);
    let (over, pointer) = ui.input(|i| (!i.raw.hovered_files.is_empty(), i.pointer.hover_pos()));
    let active = over && pointer.is_none_or(|p| rect.contains(p));
    let color = if active { theme::ACCENT_LIGHT } else { theme::BORDER };
    let r = rect.shrink(16.0);
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    painter.extend(egui::Shape::dashed_line(&corners, egui::Stroke::new(1.5, color), 6.0, 6.0));
    let center = rect.center();
    let icon = center - egui::vec2(0.0, 34.0);
    painter.circle_filled(icon, 22.0, theme::ACCENT_LIGHT.gamma_multiply(if active { 0.35 } else { 0.15 }));
    let icon = egui::Rect::from_center_size(icon, egui::Vec2::splat(20.0));
    theme::Icon::Plus.paint(&painter, icon, theme::ACCENT_LIGHT);
    message(ui, &painter, center + egui::vec2(0.0, 12.0), title, text);
}

/// A view that can't show anything, and why.
fn note_cell(ui: &egui::Ui, rect: egui::Rect, title: &str, text: &str) {
    message(ui, &ui.painter().with_clip_rect(rect), rect.center(), title, text);
}

fn message(ui: &egui::Ui, painter: &egui::Painter, center: egui::Pos2, title: &str, text: &str) {
    let heading = egui::TextStyle::Heading.resolve(ui.style());
    painter.text(center, egui::Align2::CENTER_CENTER, title, heading, theme::TEXT_STRONG);
    let body = egui::TextStyle::Body.resolve(ui.style());
    painter.text(center + egui::vec2(0.0, 24.0), egui::Align2::CENTER_CENTER, text, body, theme::TEXT_WEAK);
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    fn geom(zoom: f32, center: [f32; 2]) -> ViewGeom {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 450.0));
        ViewGeom::new(rect, &SharedView { zoom: Some(zoom), center: Some(center) }, [1920, 1080])
    }

    #[test]
    fn r_40_sources_of_different_size_show_the_same_content() {
        // 1080p reference, 4K source: the same screen point maps to twice the coordinates.
        let g = geom(64.0, [960.3, 540.7]);
        let align = Align::default();
        let p = egui::pos2(437.0, 311.0);
        let r = g.reference_at(p);
        let hd = source_at(r, [1920, 1080], [1920, 1080], &align);
        let uhd = source_at(r, [1920, 1080], [3840, 2160], &align);
        assert!((uhd - hd * 2.0).length() < 1e-3, "{hd:?} vs {uhd:?}");
        // The view shader's layers agree with that mapping.
        for (size, expected) in [([1920u32, 1080u32], hd), ([3840, 2160], uhd)] {
            let l = layer(&g, [1920, 1080], size, &align, None, DisplaySettings::default());
            let s = egui::vec2(p.x * l.scale + l.offset[0], p.y * l.scale + l.offset[1]);
            assert!((s - expected).length() < 1e-3, "{s:?} vs {expected:?}");
        }
    }

    #[test]
    fn r_08_zoom_is_nearest_with_grid_at_64x_and_per_source() {
        let g = geom(64.0, [960.0, 540.0]);
        let d = DisplaySettings::default();
        let hd = layer(&g, [1920, 1080], [1920, 1080], &Align::default(), None, d);
        let uhd = layer(&g, [1920, 1080], [3840, 2160], &Align::default(), None, d);
        assert!((hd.scale - 1.0 / 64.0).abs() < 1e-9 && (uhd.scale - 2.0 / 64.0).abs() < 1e-9);
        assert!(hd.grid && uhd.grid, "both are at >= 8x of their own pixels");
        // At 4x reference zoom the 4K source is only at 2x: no grid.
        let g = geom(4.0, [960.0, 540.0]);
        assert!(!layer(&g, [1920, 1080], [3840, 2160], &Align::default(), None, d).grid);
    }

    #[test]
    fn r_40_manual_alignment_shifts_and_scales() {
        let align = Align { scale: 2.0, offset: [10.0, -4.0] };
        let r = egui::vec2(110.0, 96.0);
        let s = source_at(r, [1920, 1080], [1920, 1080], &align);
        assert_eq!(s, egui::vec2(50.0, 50.0));
        assert_eq!(reference_of(s, [1920, 1080], [1920, 1080], &align), r);
    }

    #[test]
    fn r_46_loupe_magnifies_around_the_position() {
        // The loupe's view is centred on the position: its middle shows the same source pixel.
        let g = geom(2.0, [960.0, 540.0]);
        let at = egui::vec2(1000.25, 500.75);
        let rect = loupe_rect(g.rect, g.screen_of(at));
        let loupe = ViewGeom { rect, zoom: loupe_zoom(g.zoom), center: at };
        assert_eq!(loupe.zoom, 16.0);
        let l = layer(&loupe, [1920, 1080], [1920, 1080], &Align::default(), None, DisplaySettings::default());
        let c = rect.center();
        let s = egui::vec2(c.x * l.scale + l.offset[0], c.y * l.scale + l.offset[1]);
        assert!((s - at).length() < 1e-3, "{s:?}");
        assert!(l.grid, "16x shows the pixel grid");
        // Never smaller than the view's zoom.
        assert_eq!(loupe_zoom(64.0), 128.0);
        assert_eq!(loupe_zoom(200.0), 200.0);
    }

    #[test]
    fn r_46_loupe_stays_in_the_cell() {
        let cell = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        for at in [egui::pos2(10.0, 10.0), egui::pos2(790.0, 590.0), egui::pos2(790.0, 10.0), egui::pos2(400.0, 300.0)]
        {
            let r = loupe_rect(cell, at);
            assert!(cell.contains_rect(r), "{at:?}: {r:?}");
            assert!(!r.contains(at), "the loupe doesn't cover its position");
        }
    }

    #[test]
    fn r_47_stacked_cells_are_above_each_other() {
        let mut session = Session::default();
        session.layout = Layout::Stacked;
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 602.0));
        let c = cells(&session, rect);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].0, egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 300.0)));
        assert_eq!(c[1].0, egui::Rect::from_min_size(egui::pos2(0.0, 302.0), egui::vec2(800.0, 300.0)));
        assert_eq!((c[0].1, c[1].1), (Cell::Empty(0), Cell::Empty(0)));
    }

    #[test]
    fn fit_shows_the_whole_reference() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 1000.0));
        let g = ViewGeom::new(rect, &SharedView::default(), [1920, 1080]);
        assert_eq!(g.zoom, 0.5);
        assert_eq!(g.reference_at(rect.center()), egui::vec2(960.0, 540.0));
    }

    #[test]
    fn r_06_split_planes_divide_the_view() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        for kind in SplitKind::ALL {
            let (a, b) = split_planes(rect, kind, 0.3);
            for p in [[5.0, 5.0], [95.0, 95.0], [50.0, 20.0]] {
                assert!(
                    a.contains(p) != b.contains(p) || (a.normal[0] * p[0] + a.normal[1] * p[1] + a.d).abs() < 1e-3,
                    "{kind:?} {p:?}"
                );
            }
            assert!(a.contains([1.0, 1.0]) && b.contains([99.0, 99.0]), "{kind:?}");
        }
    }
}

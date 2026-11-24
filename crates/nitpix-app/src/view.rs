//! The image view of a single source: fit to window, zoom around the cursor, drag to pan.
//!
//! Zoom covers 1/16× to 64× with nearest-neighbour sampling (R-08). Synced views, the pixel grid
//! and the area filter below 1× come with multi-slot comparison in M1b.

use eframe::egui;

pub const MIN_ZOOM: f32 = 1.0 / 16.0;
pub const MAX_ZOOM: f32 = 64.0;

#[derive(Default)]
pub struct View {
    /// `None` fits the image to the view.
    zoom: Option<f32>,
    /// Image point (in pixels) at the center of the view.
    center: Option<egui::Vec2>,
}

/// What the cursor is over.
pub struct Hover {
    pub pixel: (u32, u32),
}

impl View {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// `None` fits the image to the view again.
    pub fn set_zoom(&mut self, zoom: Option<f32>) {
        self.zoom = zoom.map(|z| z.clamp(MIN_ZOOM, MAX_ZOOM));
        if zoom.is_none() {
            self.center = None;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, texture: egui::TextureId, size: egui::Vec2) -> (f32, Option<Hover>) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let fit = (rect.width() / size.x).min(rect.height() / size.y).clamp(MIN_ZOOM, MAX_ZOOM);
        let mut zoom = self.zoom.unwrap_or(fit);
        let mut center = self.center.unwrap_or(size / 2.0);

        if response.double_clicked() {
            self.reset();
            zoom = fit;
            center = size / 2.0;
        }
        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let factor = pinch * (scroll * 0.002).exp();
            if factor != 1.0
                && let Some(cursor) = response.hover_pos()
            {
                // Keep the image point under the cursor fixed.
                let offset = cursor - rect.center();
                let point = center + offset / zoom;
                let new_zoom = (zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                center = point - offset / new_zoom;
                zoom = new_zoom;
                self.zoom = Some(zoom);
            }
        }
        if response.dragged() {
            center -= response.drag_delta() / zoom;
        }
        if self.zoom.is_some() || response.dragged() {
            self.center = Some(center);
        }

        let image_rect = egui::Rect::from_min_size(rect.center() - center * zoom, size * zoom);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().with_clip_rect(rect).image(texture, image_rect, uv, egui::Color32::WHITE);

        let hover = response.hover_pos().and_then(|cursor| {
            let p = (cursor - image_rect.min) / zoom;
            (p.x >= 0.0 && p.y >= 0.0 && p.x < size.x && p.y < size.y)
                .then_some(Hover { pixel: (p.x as u32, p.y as u32) })
        });
        (zoom, hover)
    }
}

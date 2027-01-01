//! The look of the app (D-100): colors, fonts, painted icons and the few widgets egui doesn't
//! have. The chrome is dark navy with a blue accent; what surrounds an image stays neutral gray,
//! so it doesn't tint how the image's colors are seen.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, TextStyle, Ui, Vec2, pos2, vec2,
};

/// Panels.
pub(crate) const PANEL: Color32 = Color32::from_rgb(0x0f, 0x15, 0x20);
/// Cards and windows on the panels.
const CARD: Color32 = Color32::from_rgb(0x17, 0x1f, 0x2d);
/// Sunken areas: text fields, plots, the track of a segmented control.
const SUNKEN: Color32 = Color32::from_rgb(0x0a, 0x0e, 0x16);
const WIDGET: Color32 = Color32::from_rgb(0x24, 0x2f, 0x43);
const WIDGET_HOVER: Color32 = Color32::from_rgb(0x30, 0x3e, 0x58);
pub(crate) const BORDER: Color32 = Color32::from_rgb(0x25, 0x30, 0x43);
pub(crate) const PLOT_GRID: Color32 = Color32::from_rgb(0x2a, 0x37, 0x4d);
const TEXT: Color32 = Color32::from_rgb(0xd7, 0xde, 0xea);
pub(crate) const TEXT_STRONG: Color32 = Color32::from_rgb(0xf5, 0xf8, 0xfd);
pub(crate) const TEXT_WEAK: Color32 = Color32::from_rgb(0x8d, 0x9b, 0xb2);
/// Selected controls and primary buttons; white text on it has a contrast of 5.2.
const ACCENT: Color32 = Color32::from_rgb(0x25, 0x63, 0xeb);
const ACCENT_HOVER: Color32 = Color32::from_rgb(0x3b, 0x78, 0xf0);
/// The accent where it is a line or text on a dark background.
pub(crate) const ACCENT_LIGHT: Color32 = Color32::from_rgb(0x6a, 0xa6, 0xff);
const WARNING: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);
/// Around the images: neutral, see the module's comment.
pub(crate) const IMAGE_SURROUND: Color32 = Color32::from_gray(0x14);

/// One color per slot, the same in badges, lists and graphs. Every pair stays apart with
/// color vision deficiencies (D-100); the slot number is always next to them.
const SOURCES: [Color32; 4] = [
    Color32::from_rgb(0x33, 0x8c, 0xed),
    Color32::from_rgb(0xe7, 0x66, 0x24),
    Color32::from_rgb(0x00, 0xa8, 0x88),
    Color32::from_rgb(0xc9, 0x4f, 0xc0),
];

const SEMIBOLD: &str = "semibold";

pub(crate) const fn source_color(slot: usize) -> Color32 {
    SOURCES[slot % SOURCES.len()]
}

/// Sets the fonts and the style; called once at start.
pub(crate) fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    // One look on every desktop: it is designed dark, as image comparison tools are.
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::new(16.0, FontFamily::Name(SEMIBOLD.into()))),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = vec2(8.0, 6.0);
        s.button_padding = vec2(10.0, 4.0);
        s.interact_size = vec2(36.0, 24.0);
        s.icon_width = 16.0;
        s.icon_width_inner = 8.0;
        s.icon_spacing = 6.0;
        s.slider_rail_height = 4.0;
        s.combo_width = 80.0;
        s.window_margin = Margin::same(16);
        s.menu_margin = Margin::same(6);
        style.visuals = visuals();
    });
}

fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let regular = egui::FontData::from_static(include_bytes!("../fonts/Inter-Regular.ttf"));
    let semibold = egui::FontData::from_static(include_bytes!("../fonts/Inter-SemiBold.ttf"));
    fonts.font_data.insert("Inter".into(), Arc::new(regular));
    fonts.font_data.insert("Inter SemiBold".into(), Arc::new(semibold));
    // egui's own fonts stay behind Inter for the symbols it lacks.
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    let mut bold = vec!["Inter SemiBold".to_owned()];
    bold.extend(proportional.iter().cloned());
    proportional.insert(0, "Inter".into());
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), bold);
    fonts
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    let radius = CornerRadius::same(6);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    for (state, fill, text) in [
        (&mut w.inactive, WIDGET, TEXT),
        (&mut w.hovered, WIDGET_HOVER, TEXT_STRONG),
        (&mut w.active, ACCENT, TEXT_STRONG),
        (&mut w.open, WIDGET, TEXT_STRONG),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.fg_stroke = Stroke::new(1.5, text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.weak_text_color = Some(TEXT_WEAK);
    v.hyperlink_color = ACCENT_LIGHT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = Color32::from_rgb(0xf8, 0x71, 0x71);
    v.faint_bg_color = Color32::from_rgb(0x1c, 0x26, 0x37);
    v.extreme_bg_color = SUNKEN;
    v.code_bg_color = SUNKEN;
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.indent_has_left_vline = false;
    v
}

pub(crate) fn semibold(text: impl Into<String>) -> RichText {
    RichText::new(text).family(FontFamily::Name(SEMIBOLD.into())).color(TEXT_STRONG)
}

/// A panel's frame.
pub(crate) fn panel(margin: impl Into<Margin>) -> egui::Frame {
    egui::Frame::new().fill(PANEL).inner_margin(margin)
}

/// A rounded box on a panel; `active` outlines it in the accent color.
pub(crate) fn card(active: bool) -> egui::Frame {
    let stroke = Stroke::new(1.0, if active { ACCENT } else { BORDER });
    egui::Frame::new().fill(CARD).stroke(stroke).corner_radius(10).inner_margin(Margin::symmetric(12, 10))
}

/// A window that opens in the middle; it can be moved.
pub(crate) fn dialog(ctx: &egui::Context, title: &'static str) -> egui::Window<'static> {
    egui::Window::new(title).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center())
}

/// A collapsible card with a title. Returns what `body` returned while it is open.
pub(crate) fn section<R>(
    ui: &mut Ui,
    id: &str,
    title: impl Into<String>,
    open: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let inner = card(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The panel's spacing separates the cards, not what is in them.
        ui.spacing_mut().item_spacing.y = 6.0;
        egui::CollapsingHeader::new(semibold(title))
            .id_salt(id)
            .default_open(open)
            .icon(chevron)
            .show_unindented(ui, |ui| {
                ui.add_space(2.0);
                body(ui)
            })
            .body_returned
    });
    inner.inner
}

/// The collapsing headers' arrow.
pub(crate) fn chevron(ui: &mut Ui, openness: f32, response: &Response) {
    let c = response.rect.center();
    let turn = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)].map(|p| c + turn * p).to_vec();
    let color = if response.hovered() { TEXT_STRONG } else { TEXT_WEAK };
    ui.painter().add(Shape::line(points, Stroke::new(1.5, color)));
}

/// A row whose widgets are centred on each other, also where a segmented control, which is a bit
/// higher than a button, comes after them.
pub(crate) fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y + 4.0);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_height(size.y);
        add(ui)
    })
    .inner
}

/// Widgets laid out left to right that end at the right edge of `rect`, by their width in the
/// last frame.
pub(crate) fn align_right(ui: &mut Ui, id: &str, rect: Rect, add: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with(id);
    let width = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let place = Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let used = ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), add).response.rect.width();
    if (used - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_repaint();
    }
}

/// The colored slot number. `strong` fills it, otherwise it is outlined.
pub(crate) fn slot_chip(ui: &mut Ui, slot: usize, strong: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    let number = format!("{}", slot + 1);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, strong, &number));
    let color = source_color(slot);
    let (fill, text) = if strong { (color, Color32::WHITE) } else { (color.gamma_multiply(0.22), TEXT_STRONG) };
    ui.painter().rect_filled(rect, 5.0, fill);
    let font = FontId::new(12.0, FontFamily::Name(SEMIBOLD.into()));
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, number, font, text);
    response
}

/// Slot number and name, heading a source's values.
pub(crate) fn source_heading(ui: &mut Ui, slot: usize, name: &str, note: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        slot_chip(ui, slot, true);
        ui.add(egui::Label::new(semibold(name)).truncate());
        if !note.is_empty() {
            ui.weak(note);
        }
    });
}

/// A key as on a keyboard, for the shortcut list.
pub(crate) fn keycap(ui: &mut Ui, label: &str) {
    egui::Frame::new()
        .fill(WIDGET)
        .stroke(Stroke::new(1.0, WIDGET_HOVER))
        .corner_radius(5)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(RichText::new(label).monospace().color(TEXT_STRONG)));
}

/// The main action of a dialog.
pub(crate) fn primary_button(ui: &mut Ui, text: &str) -> Response {
    ui.scope(|ui| {
        primary_style(ui.visuals_mut());
        ui.button(text)
    })
    .inner
}

/// An on/off option that looks like a button also while it is off.
pub(crate) fn toggle(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let mut response = ui.add(egui::Button::selectable(*on, text).frame_when_inactive(true));
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
}

/// Buttons in the accent color.
pub(crate) const fn primary_style(v: &mut egui::Visuals) {
    v.widgets.inactive.weak_bg_fill = ACCENT;
    v.widgets.inactive.fg_stroke.color = Color32::WHITE;
    v.widgets.hovered.weak_bg_fill = ACCENT_HOVER;
    v.widgets.open.weak_bg_fill = ACCENT_HOVER;
}

/// One option of a segmented control.
pub(crate) struct Segment<'a, T> {
    pub value: T,
    pub icon: Option<Icon>,
    /// Also the accessible name when `show_label` is off.
    pub label: &'a str,
    pub show_label: bool,
    pub hint: &'a str,
}

impl<'a, T> Segment<'a, T> {
    pub(crate) const fn text(value: T, label: &'a str) -> Self {
        Self { value, icon: None, label, show_label: true, hint: "" }
    }
}

/// Exclusive options in one track, e.g. the layouts. Returns true when another one was chosen.
pub(crate) fn segmented<'a, T: PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    segments: impl IntoIterator<Item = Segment<'a, T>>,
) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(SUNKEN).corner_radius(8).inner_margin(2).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for segment in segments {
                let selected = *value == segment.value;
                if segment_ui(ui, &segment, selected).clicked() && !selected {
                    *value = segment.value;
                    changed = true;
                }
            }
        });
    });
    changed
}

fn segment_ui<T>(ui: &mut Ui, s: &Segment<'_, T>, selected: bool) -> Response {
    const ICON: f32 = 16.0;
    const PADDING: f32 = 9.0;
    const GAP: f32 = 6.0;
    let galley = s.show_label.then(|| {
        ui.painter().layout_no_wrap(s.label.to_owned(), TextStyle::Button.resolve(ui.style()), Color32::PLACEHOLDER)
    });
    let text_width = galley.as_ref().map_or(0.0, |g| g.size().x);
    let icon_width = if s.icon.is_some() { ICON } else { 0.0 };
    let gap = if s.icon.is_some() && galley.is_some() { GAP } else { 0.0 };
    let size = vec2(2.0f32.mul_add(PADDING, text_width + icon_width + gap), ui.spacing().interact_size.y);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, s.label));
    let (fill, color) = match (selected, response.hovered() || response.has_focus()) {
        (true, _) => (ACCENT, Color32::WHITE),
        (false, true) => (WIDGET, TEXT_STRONG),
        (false, false) => (Color32::TRANSPARENT, TEXT_WEAK),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, fill);
    let mut x = rect.left() + PADDING;
    if let Some(icon) = s.icon {
        icon.paint(painter, Rect::from_min_size(pos2(x, rect.center().y - ICON / 2.0), Vec2::splat(ICON)), color);
        x += ICON + gap;
    }
    if let Some(galley) = galley {
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(pos2(x, y), galley, color);
    }
    let hint = if s.hint.is_empty() && !s.show_label { s.label } else { s.hint };
    if !hint.is_empty() {
        response = response.on_hover_text(hint);
    }
    response
}

/// How an icon button looks at rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IconStyle {
    /// Only the icon.
    Plain,
    /// The icon on the accent color: on, or the main action.
    Accent,
}

/// A square button with a painted icon; `hint` is also its accessible name.
pub(crate) fn icon_button(ui: &mut Ui, icon: Icon, size: f32, style: IconStyle, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
    let over = response.hovered() || response.has_focus();
    let (fill, color) = match (style, over) {
        (IconStyle::Plain, false) => (Color32::TRANSPARENT, TEXT),
        (IconStyle::Plain, true) => (WIDGET, TEXT_STRONG),
        (IconStyle::Accent, false) => (ACCENT, Color32::WHITE),
        (IconStyle::Accent, true) => (ACCENT_HOVER, Color32::WHITE),
    };
    ui.painter().rect_filled(rect, size * 0.25, fill);
    icon.paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), color);
    response.on_hover_text(hint)
}

/// The app's name with its mark: a frame split in two.
pub(crate) fn logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 6.0, ACCENT);
    let inner = rect.shrink(5.0);
    let left = Rect::from_min_max(inner.min, pos2(inner.center().x - 1.0, inner.max.y));
    let right = Rect::from_min_max(pos2(inner.center().x + 1.0, inner.min.y), inner.max);
    p.rect_filled(left, 1.5, Color32::WHITE);
    p.rect_filled(right, 1.5, Color32::from_white_alpha(120));
    ui.label(semibold("NitPix").size(15.0));
}

/// Icons painted from lines, so they are crisp at every scale and need no icon font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Single,
    SideBySide,
    Stacked,
    Grid,
    Split,
    Difference,
    Start,
    Previous,
    Play,
    Pause,
    Next,
    End,
    Loop,
    Close,
    Help,
    Plus,
}

impl Icon {
    /// Paints the icon into `rect`; its coordinates are those of a 16×16 grid.
    pub(crate) fn paint(self, painter: &egui::Painter, rect: Rect, color: Color32) {
        let scale = rect.width() / 16.0;
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
        let stroke = Stroke::new(1.4 * scale, color);
        let line = |a: Pos2, b: Pos2| {
            painter.line_segment([a, b], stroke);
        };
        let frame = || {
            painter.rect_stroke(
                Rect::from_min_max(at(2.0, 2.5), at(14.0, 13.5)),
                2.0 * scale,
                stroke,
                StrokeKind::Middle,
            );
        };
        let triangle = |tip: f32, base: f32| {
            let points = vec![at(base, 3.5), at(tip, 8.0), at(base, 12.5)];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        let bar = |x: f32, width: f32| {
            painter.rect_filled(Rect::from_min_max(at(x, 3.5), at(x + width, 12.5)), 0.5 * scale, color);
        };
        match self {
            Self::Single => frame(),
            Self::SideBySide => {
                frame();
                line(at(8.0, 2.5), at(8.0, 13.5));
            }
            Self::Stacked => {
                frame();
                line(at(2.0, 8.0), at(14.0, 8.0));
            }
            Self::Grid => {
                frame();
                line(at(8.0, 2.5), at(8.0, 13.5));
                line(at(2.0, 8.0), at(14.0, 8.0));
            }
            Self::Split => {
                frame();
                painter.rect_filled(Rect::from_min_max(at(8.0, 2.5), at(14.0, 13.5)), 1.5 * scale, color);
            }
            Self::Difference => {
                painter.circle_stroke(at(6.0, 8.0), 4.0 * scale, stroke);
                painter.circle_stroke(at(10.0, 8.0), 4.0 * scale, stroke);
            }
            Self::Start => {
                bar(3.5, 1.6);
                triangle(5.5, 12.5);
            }
            Self::Previous => triangle(4.0, 11.5),
            Self::Play => triangle(13.0, 4.5),
            Self::Pause => {
                bar(4.0, 3.0);
                bar(9.0, 3.0);
            }
            Self::Next => triangle(12.0, 4.5),
            Self::End => {
                bar(10.9, 1.6);
                triangle(10.5, 3.5);
            }
            Self::Loop => {
                let arrow = |x: f32, y: f32, dir: f32| {
                    let points = vec![at(x, y - 2.4), at(3.0f32.mul_add(dir, x), y), at(x, y + 2.4)];
                    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
                };
                painter.add(Shape::line(vec![at(2.5, 8.0), at(2.5, 4.5), at(11.0, 4.5)], stroke));
                painter.add(Shape::line(vec![at(13.5, 8.0), at(13.5, 11.5), at(5.0, 11.5)], stroke));
                arrow(11.0, 4.5, 1.0);
                arrow(5.0, 11.5, -1.0);
            }
            Self::Close => {
                line(at(4.5, 4.5), at(11.5, 11.5));
                line(at(11.5, 4.5), at(4.5, 11.5));
            }
            Self::Help => {
                let font = FontId::new(15.0 * scale, FontFamily::Name(SEMIBOLD.into()));
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, "?", font, color);
            }
            Self::Plus => {
                line(at(8.0, 3.0), at(8.0, 13.0));
                line(at(3.0, 8.0), at(13.0, 8.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_surround_is_neutral() {
        let [r, g, b, _] = IMAGE_SURROUND.to_array();
        assert!(r == g && g == b);
    }

    #[test]
    fn every_slot_has_its_own_color() {
        let colors: std::collections::HashSet<_> = (0..crate::session::MAX_SLOTS).map(source_color).collect();
        assert_eq!(colors.len(), crate::session::MAX_SLOTS);
    }
}

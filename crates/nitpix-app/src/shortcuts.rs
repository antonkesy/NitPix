//! Keyboard shortcuts (R-24): one table drives both the key handling and the help overlay.

use eframe::egui::{self, Key, Modifiers};

use crate::session::Layout;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    PlayPause,
    NextFrame,
    PreviousFrame,
    Start,
    End,
    /// Show source n in the single view (R-07).
    Flip(usize),
    /// Make source n the reference.
    Reference(usize),
    Layout(Layout),
    NextSplitKind,
    /// Swap the split's sides or the difference's order (R-47).
    Swap,
    Faster,
    Slower,
    NormalSpeed,
    /// Show the loupe while the key is held (R-46).
    ToggleLoupe,
    Fit,
    Native,
    ZoomIn,
    ZoomOut,
    LoopA,
    LoopB,
    ToggleLoop,
    ClearLoop,
    NextChannel,
    ResetExposure,
    ToggleToneMap,
    Unpin,
    Help,
    OpenSession,
    SaveSession,
    Screenshot,
    ExportMetrics,
    ExportFrames,
}

pub(crate) struct Shortcut {
    pub key: Key,
    /// `Modifiers::COMMAND` means Ctrl (Cmd on macOS).
    pub modifiers: Modifiers,
    pub action: Action,
    /// Key as shown in the help overlay; shortcuts with an empty label are folded into the
    /// row above.
    pub label: &'static str,
    pub what: &'static str,
}

const fn key(key: Key, label: &'static str, action: Action, what: &'static str) -> Shortcut {
    Shortcut { key, modifiers: Modifiers::NONE, action, label, what }
}

const fn with(modifiers: Modifiers, key: Key, label: &'static str, action: Action, what: &'static str) -> Shortcut {
    Shortcut { key, modifiers, action, label, what }
}

/// Groups of the help overlay: (title, shortcuts).
pub(crate) const GROUPS: &[(&str, &[Shortcut])] = &[
    (
        "Playback",
        &[
            key(Key::Space, "Space", Action::PlayPause, "play / pause"),
            key(Key::ArrowRight, "→", Action::NextFrame, "next frame"),
            key(Key::ArrowLeft, "←", Action::PreviousFrame, "previous frame"),
            key(Key::Home, "Home", Action::Start, "start of the range"),
            key(Key::End, "End", Action::End, "end of the range"),
            key(Key::OpenBracket, "[", Action::LoopA, "set loop start A"),
            key(Key::CloseBracket, "]", Action::LoopB, "set loop end B"),
            key(Key::L, "L", Action::ToggleLoop, "loop on / off"),
            with(Modifiers::SHIFT, Key::L, "Shift+L", Action::ClearLoop, "clear A and B"),
            key(Key::Period, ".", Action::Faster, "faster (up to 8×)"),
            key(Key::Comma, ",", Action::Slower, "slower (down to 1/8×)"),
            key(Key::Slash, "/", Action::NormalSpeed, "normal speed"),
        ],
    ),
    (
        "Sources",
        &[
            key(Key::Num1, "1 – 4", Action::Flip(0), "show source 1–4 (single view)"),
            key(Key::Num2, "", Action::Flip(1), ""),
            key(Key::Num3, "", Action::Flip(2), ""),
            key(Key::Num4, "", Action::Flip(3), ""),
            with(Modifiers::SHIFT, Key::Num1, "Shift+1 – 4", Action::Reference(0), "make source 1–4 the reference"),
            with(Modifiers::SHIFT, Key::Num2, "", Action::Reference(1), ""),
            with(Modifiers::SHIFT, Key::Num3, "", Action::Reference(2), ""),
            with(Modifiers::SHIFT, Key::Num4, "", Action::Reference(3), ""),
        ],
    ),
    (
        "Views",
        &[
            key(Key::S, "S", Action::Layout(Layout::Single), "single"),
            key(Key::B, "B", Action::Layout(Layout::SideBySide), "side by side"),
            with(Modifiers::SHIFT, Key::B, "Shift+B", Action::Layout(Layout::Stacked), "stacked"),
            key(Key::G, "G", Action::Layout(Layout::Grid), "2×2 grid"),
            key(Key::P, "P", Action::Layout(Layout::Split), "split"),
            key(Key::D, "D", Action::Layout(Layout::Difference), "difference"),
            key(Key::V, "V", Action::NextSplitKind, "split: vertical / horizontal / diagonal"),
            key(Key::X, "X", Action::Swap, "swap split sides / difference order"),
            key(Key::M, "M", Action::ToggleLoupe, "loupe on / off (or hold Alt)"),
            key(Key::F, "F", Action::Fit, "fit"),
            key(Key::N, "N", Action::Native, "1:1"),
            key(Key::Plus, "+", Action::ZoomIn, "zoom in"),
            key(Key::Equals, "", Action::ZoomIn, ""),
            key(Key::Minus, "−", Action::ZoomOut, "zoom out"),
            key(Key::Escape, "Esc", Action::Unpin, "unpin the inspected pixel"),
        ],
    ),
    (
        "Display",
        &[
            key(Key::C, "C", Action::NextChannel, "next channel"),
            key(Key::E, "E", Action::ResetExposure, "exposure to 0 EV"),
            key(Key::T, "T", Action::ToggleToneMap, "tone mapping on / off"),
        ],
    ),
    (
        "Files",
        &[
            with(Modifiers::COMMAND, Key::O, "Ctrl+O", Action::OpenSession, "open a session"),
            with(Modifiers::COMMAND, Key::S, "Ctrl+S", Action::SaveSession, "save the session"),
            key(Key::F12, "F12", Action::Screenshot, "save a screenshot of the views"),
            with(Modifiers::COMMAND, Key::E, "Ctrl+E", Action::ExportMetrics, "export the metrics"),
            with(Modifiers::COMMAND, Key::F, "Ctrl+F", Action::ExportFrames, "export the shown frames"),
            key(Key::F1, "F1, H", Action::Help, "this help"),
            key(Key::H, "", Action::Help, ""),
        ],
    ),
];

/// The actions whose keys were pressed this frame.
pub(crate) fn pressed(input: &egui::InputState) -> Vec<Action> {
    GROUPS
        .iter()
        .flat_map(|(_, shortcuts)| shortcuts.iter())
        .filter(|s| input.key_pressed(s.key) && input.modifiers.matches_exact(s.modifiers))
        .map(|s| s.action)
        .collect()
}

/// The help overlay: every shortcut by group.
pub(crate) fn help(ctx: &egui::Context, open: &mut bool) {
    theme::dialog(ctx, "Keyboard shortcuts").open(open).collapsible(false).resizable(false).show(ctx, |ui| {
        ui.columns(2, |columns| {
            for (i, (title, shortcuts)) in GROUPS.iter().enumerate() {
                let ui = &mut columns[usize::from(i >= 2)];
                ui.label(theme::semibold(*title));
                egui::Grid::new(("shortcuts", i)).num_columns(2).show(ui, |ui| {
                    for s in shortcuts.iter().filter(|s| !s.label.is_empty()) {
                        theme::keycap(ui, s.label);
                        ui.label(s.what);
                        ui.end_row();
                    }
                });
                ui.add_space(12.0);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_24_no_key_is_bound_twice() {
        let all: Vec<&Shortcut> = GROUPS.iter().flat_map(|(_, s)| s.iter()).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(!(a.key == b.key && a.modifiers == b.modifiers), "{:?} bound twice", a.key);
            }
        }
    }

    #[test]
    fn r_24_every_layout_has_a_key() {
        for layout in Layout::ALL {
            let bound = GROUPS.iter().flat_map(|(_, s)| s.iter()).any(|s| s.action == Action::Layout(layout));
            assert!(bound, "{layout:?} has no shortcut");
        }
    }
}

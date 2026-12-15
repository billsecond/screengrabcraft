//! ScreenGrabCraft's interface, in egui: the annotation [`editor`] (the same on the desktop and
//! in the browser) and the capture [`overlay`] the capture service shows on every monitor.
//!
//! Layer L6. What only a host can do (the clipboard, file dialogs, the capture service) is asked
//! through [`services::Services`]; this crate itself builds for the browser.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod arrange;
pub mod autosave;
pub mod background;
pub mod batch;
pub mod canvas;
pub mod compose;
pub mod details;
pub mod dialogs;
pub mod edit_text;
pub mod editor;
pub mod effects;
pub mod eyedropper;
pub mod fit;
pub mod grab_text;
pub mod guide;
pub mod guides;
pub mod icons;
pub mod overlay;
pub mod playback;
pub mod props;
pub mod qr;
pub mod quick;
pub mod recorder;
pub mod reopen;
pub mod save_as;
pub mod selection;
pub mod services;
pub mod simplify;
pub mod spell;
pub mod stamps;
pub mod strip;
pub mod tags;
pub mod theme;
pub mod toolbar;
pub mod transcribe;
pub mod video;
pub mod widgets;

use std::sync::Arc;

pub use editor::{Editor, EditorKind, Tool};
pub use services::{DialogResult, NoServices, OpenedFile, RecentItem, Services};

use screengrabcraft_model::Color;

pub fn to_color32(c: Color) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

pub fn from_color32(c: egui::Color32) -> Color {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color::rgba(r, g, b, a)
}

/// The interface font (PatroneOS Sans) and the annotation fonts as named families, so text being
/// typed looks as it will be drawn.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in screengrabcraft_render::text::font_files() {
        fonts.font_data.insert(name.to_string(), Arc::new(egui::FontData::from_static(bytes)));
        fonts.families.insert(egui::FontFamily::Name(name.into()), vec![name.to_string()]);
    }
    // The PatroneOS fonts for the interface too, egui's own fonts after them for what they lack.
    for (family, name) in [(egui::FontFamily::Proportional, "sans"), (egui::FontFamily::Monospace, "mono")] {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.insert(0, name.to_string());
        }
    }
    ctx.set_fonts(fonts);
}

/// How much faster than egui's own a mouse wheel's notch scrolls: egui's (40 points a notch on a
/// computer) moved the picture and the panes too slowly. Touchpads, which scroll by points, are left
/// as they are.
pub const WHEEL_SPEED: f32 = 2.0;

/// The mouse wheel's speed, [`WHEEL_SPEED`] times egui's own. Call once per context.
pub fn wheel_speed(ctx: &egui::Context) {
    ctx.options_mut(|o| {
        let base = egui::InputOptions::default().line_scroll_speed;
        o.input_options.line_scroll_speed = base * WHEEL_SPEED;
    });
}

/// A dark or light look for a window that follows the system unless told otherwise.
pub fn setup(ctx: &egui::Context, theme: screengrabcraft_model::Theme) {
    install_fonts(ctx);
    wheel_speed(ctx);
    theme::apply(ctx, theme);
}

#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod quick_tests;
#[cfg(test)]
mod shapes_tests;
#[cfg(test)]
mod sources_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod video_tests;

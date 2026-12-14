//! The strip of recent captures along the bottom of the editor: click one to open it, or the
//! bin on one under the pointer to move it to the Recycle Bin. The mouse wheel over it goes back
//! through older captures, a thumbnail a notch (all of them, a thumbnail made only for those in
//! view). Its top edge is dragged to make the thumbnails bigger or smaller. All
//! captures shows every one bigger, newest first, by day, with a search, and filters for
//! favourites, the program a capture was taken from and its tags ([`crate::tags`]). A video has a
//! play mark on its thumbnail; a favourite, a star.
//!
//! Each editor lists its own: the Image Editor its pictures and projects, the Video Editor its
//! recordings and the videos made of them.

use egui::{Color32, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::autosave::TRASH;
use crate::editor::Editor;
use crate::icons::{self, Icon};
use crate::services::RecentItem;
use crate::theme::Tokens;

/// A thumbnail's usual height (it is 1.4 times as wide).
pub const THUMB: f32 = 90.0;
/// The smallest and biggest the thumbnails are made by dragging the strip's top edge.
pub const THUMB_MIN: f32 = 56.0;
pub const THUMB_MAX: f32 = 280.0;
/// What the handle along the strip's top edge is called.
pub const EDGE_NAME: &str = "Resize the recent captures";
/// How tall that handle is.
const EDGE: f32 = 7.0;
/// The heading row (with the folder button) and the gap under it.
const HEADING: f32 = 30.0 + 8.0;
/// The room between thumbnails.
const GAP: f32 = 14.0;
/// The room round the strip's edges.
const MARGIN: egui::Margin = egui::Margin { left: 16, right: 16, top: 10, bottom: 12 };
/// The delete button in a thumbnail's corner.
const BIN: f32 = 28.0;
/// Below the thumbnails, where the scroll bar goes rather than over them.
const SCROLL_ROOM: f32 = 10.0;
/// The most captures the strip and All captures show (the newest).
pub const MAX_SHOWN: usize = 2000;
/// A thumbnail's size in All captures.
const BIG: egui::Vec2 = egui::Vec2 { x: 196.0, y: 132.0 };
/// All captures' width: three thumbnails a row.
const ALL_WIDTH: f32 = 3.0 * BIG.x + 2.0 * 12.0 + 18.0;

/// What the delete button says for a capture (its tooltip says it shorter).
pub fn delete_label(name: &str) -> String {
    format!("Move {name} to the {TRASH}")
}

/// Whether a capture is the one open: the video when one is, else the picture or project.
fn is_current(ed: &Editor, path: &str) -> bool {
    match &ed.video_path {
        Some(v) => v == path,
        None => ed.picture_path.as_deref() == Some(path) || ed.project_path.as_deref() == Some(path),
    }
}

/// Whether a capture is one this editor lists: a video in the Video Editor, anything else in the
/// Image Editor.
pub fn listed_in(kind: crate::editor::EditorKind, path: &str) -> bool {
    is_video(path) == (kind == crate::editor::EditorKind::Video)
}

/// The captures this editor lists: the pinned ones first, then the rest, each newest first as the
/// host gave them.
fn listed(ed: &Editor) -> Vec<RecentItem> {
    let mut items: Vec<RecentItem> = ed.recent.iter().filter(|r| listed_in(ed.kind, &r.path)).cloned().collect();
    items.sort_by_key(|i| !ed.library.captures.get(&i.path).is_some_and(|c| c.pinned));
    items
}

/// Whether a capture is a video (a recording or an MP4).
pub fn is_video(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| x.eq_ignore_ascii_case(screengrabcraft_media::recording::EXT) || x.eq_ignore_ascii_case("mp4"))
}

/// The heading for a day (`2026-11-07`) in All captures: Today, Yesterday, else the weekday and
/// date. A day that can't be read is shown as it is.
pub fn day_heading(day: &str, today: &str) -> String {
    let Some(d) = parse_day(day) else { return if day.is_empty() { "Earlier".to_string() } else { day.to_string() } };
    if let Some(t) = parse_day(today) {
        let (n, m) = (days(d), days(t));
        if n == m {
            return "Today".to_string();
        }
        if n + 1 == m {
            return "Yesterday".to_string();
        }
    }
    const WEEKDAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    const MONTHS: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let weekday = WEEKDAYS.get(days(d).rem_euclid(7) as usize).copied().unwrap_or("");
    let month = MONTHS.get(usize::from(d.1.saturating_sub(1))).copied().unwrap_or("");
    format!("{weekday}, {} {month} {}", d.2, d.0)
}

/// `2026-11-07` as (year, month, day).
fn parse_day(s: &str) -> Option<(i64, u8, u8)> {
    let mut parts = s.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d) && (1..=9999).contains(&y) && parts.next().is_none()).then_some((y, m, d))
}

/// Days since 1970-01-01 (a Thursday), by the civil calendar.
fn days((y, m, d): (i64, u8, u8)) -> i64 {
    let (m, d) = (i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Draws a capture's thumbnail in `rect` (asking for it to be made when it isn't, or is out of
/// date), with a play mark on a video.
fn thumbnail(ed: &mut Editor, ui: &Ui, item: &RecentItem, rect: egui::Rect) {
    let ctx = ui.ctx().clone();
    // A picture written again (by the editor or anyone) gets a new thumbnail; the old one stays
    // up until it's ready.
    let stale = ed.thumbs.get(&item.path).is_none_or(|(m, _)| *m != item.modified);
    if stale {
        match ed.services.thumbnail(&item.path, item.modified) {
            Some(r) => {
                let img = egui::ColorImage::from_rgba_unmultiplied([r.width() as usize, r.height() as usize], r.pixels());
                let tex = ctx.load_texture(format!("thumb-{}", item.path), img, egui::TextureOptions::LINEAR);
                ed.thumbs.insert(item.path.clone(), (item.modified, tex));
            }
            None => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
        }
    }
    let inner = rect.shrink(6.0);
    if let Some((_, tex)) = ed.thumbs.get(&item.path) {
        let size = tex.size_vec2();
        if size.x > 0.0 && size.y > 0.0 {
            let f = (inner.width() / size.x).min(inner.height() / size.y);
            let r = egui::Rect::from_center_size(inner.center(), size * f);
            ui.painter().image(tex.id(), r, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }
    if is_video(&item.path) {
        video_mark(ui.painter(), inner);
    }
}

/// A round play mark at the lower left of a video's thumbnail.
fn video_mark(p: &egui::Painter, inner: egui::Rect) {
    let r = (inner.height() * 0.16).clamp(9.0, 18.0);
    let c = pos2(inner.min.x + r + 4.0, inner.max.y - r - 4.0);
    p.circle_filled(c, r, Color32::from_black_alpha(170));
    p.circle_stroke(c, r, Stroke::new(1.5, Color32::WHITE));
    let k = r * 0.45;
    p.add(egui::Shape::convex_polygon(
        vec![pos2(c.x - k * 0.7, c.y - k), pos2(c.x + k, c.y), pos2(c.x - k * 0.7, c.y + k)],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

/// Everything in the strip but its thumbnails: the handle, the heading row, the room for the
/// scroll bar and the margins.
fn chrome() -> f32 {
    EDGE + HEADING + SCROLL_ROOM + f32::from(MARGIN.top) + f32::from(MARGIN.bottom)
}

/// The biggest the thumbnails may be in a window `window` points tall: the strip takes at most
/// half of it.
fn thumb_most(window: f32) -> f32 {
    if window.is_finite() { (window * 0.5 - chrome()).clamp(THUMB_MIN, THUMB_MAX) } else { THUMB_MAX }
}

/// How tall the thumbnails are, as the strip's top edge was dragged (their usual size at first),
/// within what a window `window` points tall leaves room for.
pub fn thumb_height(ed: &Editor, window: f32) -> f32 {
    ed.settings.strip_thumb.filter(|h| h.is_finite()).unwrap_or(THUMB).clamp(THUMB_MIN, thumb_most(window))
}

/// How far the mouse wheel moves the strip this frame, in points along it (`step`: a thumbnail
/// and the gap after it, `page`: the strip's width), taken so that nothing else (the picture
/// under it) also scrolls with it. A notch is a thumbnail; a touchpad goes by its points. With
/// Shift, egui already turns the wheel sideways for the scroll area; with Ctrl it zooms, which
/// the strip leaves alone.
fn wheel_along(i: &mut egui::InputState, step: f32, page: f32) -> f32 {
    let mut along = 0.0;
    for e in &i.events {
        if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = e {
            if modifiers.shift || modifiers.command || modifiers.ctrl || !delta.y.is_finite() {
                continue;
            }
            along += match unit {
                egui::MouseWheelUnit::Line => delta.y * step,
                egui::MouseWheelUnit::Page => delta.y * page,
                egui::MouseWheelUnit::Point => delta.y,
            };
        }
    }
    i.smooth_scroll_delta.y = 0.0;
    along
}

pub fn show(ed: &mut Editor, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    if !ed.services.has_paths() {
        return;
    }
    let window = ctx.viewport_rect().height();
    let thumb = thumb_height(ed, window);
    egui::Panel::bottom("recent_strip").exact_size(chrome() + thumb).frame(egui::Frame::NONE.fill(t.toolbar)).show(ui, |ui| {
        // ---- the handle along the top edge: dragged up, the thumbnails grow ----
        let whole = ui.available_rect_before_wrap();
        let edge = egui::Rect::from_min_size(whole.left_top(), vec2(whole.width(), EDGE));
        let grip = ui.interact(edge, ui.id().with("strip-edge"), Sense::click_and_drag());
        grip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, EDGE_NAME));
        if grip.dragged() {
            let dy = ctx.input(|i| i.pointer.delta().y);
            if dy.is_finite() && dy != 0.0 {
                ed.settings.strip_thumb = Some((thumb - dy).clamp(THUMB_MIN, thumb_most(window)));
            }
        }
        if grip.drag_stopped() {
            ed.services.save_settings(&ed.settings);
        }
        if grip.double_clicked() {
            ed.settings.strip_thumb = None;
            ed.services.save_settings(&ed.settings);
        }
        let lit = grip.hovered() || grip.dragged();
        if lit {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        crate::props::handle(ui.painter(), edge, true, lit, &t);
        let _ = grip.on_hover_text("Drag to make the thumbnails bigger or smaller (a double click: their usual size)");
        ui.add_space(EDGE);
        egui::Frame::NONE.inner_margin(MARGIN).show(ui, |ui| strip(ed, ui, thumb));
    });
    // Thumbnails of captures no longer listed are let go.
    let listed: std::collections::HashSet<&str> = ed.recent.iter().filter(|r| listed_in(ed.kind, &r.path)).map(|r| r.path.as_str()).collect();
    ed.thumbs.retain(|k, _| listed.contains(k.as_str()));
}

/// The strip's heading row and its thumbnails, `thumb` points tall.
fn strip(ed: &mut Editor, ui: &mut Ui, thumb: f32) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    {
        let items = listed(ed);
        let video = ed.kind == crate::editor::EditorKind::Video;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(if video { "Recent recordings" } else { "Recent captures" }).size(12.0).color(t.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Folder, "Show the captures folder", false, true).clicked() {
                    ed.services.open_folder(None);
                }
                all_captures(ed, ui, &items);
            });
        });
        ui.add_space(4.0);
        if items.is_empty() {
            let words = if video {
                "Recordings you make appear here. Use Video Production in the ScreenGrabCraft icon's menu in the tray, or Record a Video."
            } else {
                "Captures you take appear here. Press Print Screen, or use the ScreenGrabCraft icon in the tray."
            };
            ui.label(egui::RichText::new(words).color(t.muted));
            return;
        }
        // The mouse wheel over the strip goes along it, a thumbnail a notch: down for older
        // captures, up for newer. (egui's smoothed scrolling moved it a fifth of one a notch.)
        let (step, page) = (thumb * 1.4 + GAP, ui.available_width());
        let wheel = if ui.rect_contains_pointer(ui.max_rect()) { ctx.input_mut(|i| wheel_along(i, step, page)) } else { 0.0 };
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            if wheel != 0.0 {
                ui.scroll_with_delta(vec2(wheel, 0.0));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(GAP, 0.0);
                for item in items.iter().take(MAX_SHOWN) {
                    let (rect, resp) = ui.allocate_exact_size(vec2(thumb * 1.4, thumb), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.name));
                    // Only those in view are drawn, and get a thumbnail made.
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let current = is_current(ed, &item.path);
                    let pointed = ui.rect_contains_pointer(rect);
                    let bg = if pointed { t.hover } else { t.panel };
                    ui.painter().rect_filled(rect, 5.0, bg);
                    thumbnail(ed, ui, item, rect);
                    let ring = if current { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, t.border) };
                    ui.painter().rect_stroke(rect, 5.0, ring, StrokeKind::Inside);
                    crate::tags::strip_star(ed, ui, rect, item);
                    crate::tags::strip_pin(ed, ui, rect, item);
                    let resp = resp.on_hover_text(crate::tags::tooltip(ed, item));
                    // A right click: Favorites and tags.
                    resp.context_menu(|ui| crate::tags::menu(ed, ui, item, &items));
                    // Over the thumbnail, so it takes the click, not the thumbnail.
                    let delete = pointed && delete_button(ui, rect, &item.name).clicked();
                    if delete {
                        ed.delete_capture(&item.path);
                    } else if resp.clicked() && !current {
                        ed.open_path(&ctx, &item.path);
                    }
                }
            });
            ui.add_space(SCROLL_ROOM);
        });
    }
}

/// All captures: every capture as a bigger thumbnail, newest first, under the day it was taken
/// (Today, Yesterday, then the date), with a search by name; a click opens it.
fn all_captures(ed: &mut Editor, ui: &mut Ui, items: &[RecentItem]) {
    let t = Tokens::get(ui.ctx());
    let shown = items.len().min(MAX_SHOWN);
    let (all, what) = if ed.kind == crate::editor::EditorKind::Video { ("All recordings", "recording") } else { ("All captures", "capture") };
    let resp = ui.button(format!("{all} ({shown})")).on_hover_text(format!("Every {what} in the captures folder, newest first, by day"));
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(ALL_WIDTH);
        let search =
            egui::TextEdit::singleline(&mut ed.capture_filter.search).hint_text("Search by name, tag or program").desired_width(f32::INFINITY);
        ui.add(search);
        ui.add_space(6.0);
        let listed = items.get(..shown).unwrap_or(items);
        crate::tags::filters(ed, ui, listed);
        ui.add_space(6.0);
        crate::tags::tag_row(ed, ui, listed);
        let mut matching: Vec<&RecentItem> = listed.iter().filter(|i| ed.capture_filter.shows(&i.name, &ed.library.get(&i.path))).collect();
        if matching.is_empty() {
            let none = if items.is_empty() { format!("No {what}s yet.") } else { format!("No {what} is like that.") };
            ui.label(egui::RichText::new(none).color(t.muted));
            return;
        }
        // Newest first, whatever order they came in.
        matching.sort_by_key(|i| std::cmp::Reverse(i.modified));
        // Those chosen (Ctrl+click) that are still listed, else the pictures shown: all changed
        // at once, or made into one PDF.
        ed.chosen_captures.retain(|p| listed.iter().any(|i| i.path == *p));
        let mut pool: Vec<&RecentItem> =
            if ed.chosen_captures.is_empty() { matching.clone() } else { listed.iter().filter(|i| ed.chosen_captures.contains(&i.path)).collect() };
        pool.retain(|i| !is_video(&i.path));
        pool.sort_by_key(|i| std::cmp::Reverse(i.modified));
        let pictures: Vec<String> = pool.iter().map(|i| i.path.clone()).collect();
        if !pictures.is_empty() {
            let n = pictures.len();
            let chosen = !ed.chosen_captures.is_empty();
            let these = if chosen {
                "Chosen"
            } else if n == 1 {
                "This"
            } else {
                "These"
            };
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                let which = if chosen { "picture chosen" } else { "picture shown" };
                if ui
                    .button(format!("Batch Change {these} ({n})\u{2026}"))
                    .on_hover_text(format!("The same changes (a size, effects, a format, a name) made to every {which}"))
                    .clicked()
                {
                    ed.open_batch(pictures.clone());
                    close = true;
                }
                if ui
                    .button(format!("PDF of {these} ({n})\u{2026}"))
                    .on_hover_text(format!("One PDF, a page for every {which}, oldest first"))
                    .clicked()
                {
                    // In the order they were taken.
                    ed.open_batch_pdf(pictures.iter().rev().cloned().collect());
                    close = true;
                }
                if chosen && ui.button("Choose None").on_hover_text("Go back to every picture shown").clicked() {
                    ed.chosen_captures.clear();
                }
                let how = if cfg!(target_os = "macos") { "Cmd+click" } else { "Ctrl+click" };
                ui.label(egui::RichText::new(format!("{how} to choose")).size(11.5).color(t.muted))
                    .on_hover_text(format!("{how} captures to choose some: the buttons then take only those"));
            });
            if close {
                ui.close();
                return;
            }
            ui.add_space(4.0);
        }
        let today = ed.services.today();
        egui::ScrollArea::vertical().max_height(560.0).auto_shrink([false, true]).show(ui, |ui| {
            let mut start = 0;
            while let Some(first) = matching.get(start) {
                let end = matching.iter().skip(start).position(|i| i.day != first.day).map_or(matching.len(), |n| start + n);
                ui.add_space(4.0);
                ui.label(egui::RichText::new(day_heading(&first.day, &today)).strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
                    for item in matching.get(start..end).unwrap_or_default() {
                        if tile(ed, ui, item) {
                            ui.close();
                        }
                    }
                });
                start = end;
            }
        });
    });
}

/// A capture in All captures: its thumbnail and the time (or name) under it. True when clicked
/// (it's opened).
fn tile(ed: &mut Editor, ui: &mut Ui, item: &RecentItem) -> bool {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(vec2(BIG.x, BIG.y + 20.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.name));
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let current = is_current(ed, &item.path);
    let chosen = ed.chosen_captures.contains(&item.path);
    let pic = egui::Rect::from_min_size(rect.min, BIG);
    let bg = if resp.hovered() {
        t.hover
    } else if chosen {
        t.selected
    } else {
        t.panel
    };
    ui.painter().rect_filled(pic, 5.0, bg);
    thumbnail(ed, ui, item, pic);
    let ring = if chosen {
        Stroke::new(3.0, t.accent)
    } else if current {
        Stroke::new(2.0, t.accent)
    } else {
        Stroke::new(1.0, t.border)
    };
    ui.painter().rect_stroke(pic, 5.0, ring, StrokeKind::Inside);
    if chosen {
        // A tick in the lower right corner.
        let c = pos2(pic.max.x - 16.0, pic.max.y - 16.0);
        ui.painter().circle_filled(c, 11.0, t.accent);
        icons::paint(ui.painter(), egui::Rect::from_center_size(c, vec2(16.0, 16.0)), Icon::Check, Color32::WHITE);
    }
    // The time, and the program it was taken from (or that it's a video).
    let program = ed.library.get(&item.path).program;
    let program = if program.chars().count() > 22 { format!("{}\u{2026}", program.chars().take(21).collect::<String>()) } else { program };
    let kind = if is_video(&item.path) { "Video" } else { program.as_str() };
    let caption = if item.time.is_empty() { item.name.clone() } else { format!("{}  {kind}", item.time) };
    ui.painter().text(pos2(pic.min.x + 2.0, pic.max.y + 3.0), egui::Align2::LEFT_TOP, caption.trim_end(), egui::FontId::proportional(12.0), t.muted);
    let pointed = ui.rect_contains_pointer(pic);
    // Over the thumbnail, so they take the click, not the thumbnail.
    if crate::tags::tile_buttons(ed, ui, pic, item, pointed) {
        return false;
    }
    let clicked = resp.on_hover_text(crate::tags::tooltip(ed, item)).clicked();
    // Ctrl+click (Cmd on a Mac) chooses it, or not, for Batch Changes or a PDF.
    let choosing = ui.input(|i| {
        i.modifiers.command || i.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: false, modifiers, .. } if modifiers.command))
    });
    if clicked && choosing {
        if chosen {
            ed.chosen_captures.retain(|p| *p != item.path);
        } else {
            ed.chosen_captures.push(item.path.clone());
        }
        return false;
    }
    if clicked && !current {
        ed.open_path(&ctx, &item.path);
    }
    clicked
}

/// The bin in the top right corner of a thumbnail.
fn delete_button(ui: &mut Ui, thumb: egui::Rect, name: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let rect = egui::Rect::from_min_size(egui::pos2(thumb.max.x - BIN - 3.0, thumb.min.y + 3.0), vec2(BIN, BIN));
    let resp = ui.interact(rect, ui.id().with(("delete", name)), Sense::click());
    let label = delete_label(name);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    let (fill, ink) = if resp.hovered() { (t.danger, Color32::WHITE) } else { (t.panel, t.text) };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, t.border), StrokeKind::Inside);
    icons::paint(ui.painter(), rect.shrink(5.0), Icon::Delete, ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Move to the {TRASH}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_headed_today_yesterday_or_by_their_date() {
        assert_eq!(day_heading("2026-11-07", "2026-11-07"), "Today");
        assert_eq!(day_heading("2026-11-06", "2026-11-07"), "Yesterday");
        assert_eq!(day_heading("2026-10-31", "2026-11-01"), "Yesterday", "across a month");
        assert_eq!(day_heading("2026-11-05", "2026-11-07"), "Thursday, 5 November 2026");
        assert_eq!(day_heading("1970-01-01", ""), "Thursday, 1 January 1970");
        assert_eq!(day_heading("2024-02-29", "2026-11-07"), "Thursday, 29 February 2024");
        assert_eq!(day_heading("", "2026-11-07"), "Earlier");
        for junk in ["2026-13-01", "26-11", "x", "2026-11-07-1", "99999-01-01"] {
            assert_eq!(day_heading(junk, "2026-11-07"), junk, "shown as it is");
        }
    }

    #[test]
    fn recordings_and_mp4s_are_videos() {
        assert!(is_video(&format!("a/Recording.{}", screengrabcraft_media::recording::EXT)));
        assert!(is_video("b/clip.MP4"));
        assert!(!is_video("c/Capture.png"));
        assert!(!is_video("noext"));
    }

    #[test]
    fn each_editor_lists_its_own() {
        use crate::editor::EditorKind::{Pictures, Video};
        for (path, video) in [("a/Week.sgvideo", true), ("a/Week.mp4", true), ("a/Shot.png", false), ("a/Shot.sgcraft", false), ("a/Loop.gif", false)]
        {
            assert_eq!(listed_in(Video, path), video, "{path}");
            assert_eq!(listed_in(Pictures, path), !video, "{path}");
        }
    }
}

//! The interface's icons, drawn in code (original; no icon font or picture files).

use egui::epaint::{CubicBezierShape, PathShape};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Select,
    /// A block of rubber over the line it rubbed out.
    Eraser,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
    Callout,
    Step,
    Pen,
    Highlight,
    Blur,
    Pixelate,
    Spotlight,
    Magnify,
    Stamp,
    Fill,
    Crop,
    Undo,
    Redo,
    Copy,
    Save,
    /// Save As: the disk of Save, with a pen giving it a name of its own.
    SaveAs,
    Open,
    Capture,
    ZoomIn,
    ZoomOut,
    Fit,
    Delete,
    Region,
    Window,
    Screen,
    AllScreens,
    Repeat,
    Scrolling,
    Gif,
    Settings,
    Folder,
    Edit,
    Close,
    Check,
    Timer,
    Play,
    Pause,
    Favorites,
    Shape,
    Move,
    /// The Hand tool: an open hand, as it is when it moves the picture.
    Hand,
    More,
    Effects,
    Eyedropper,
    /// The Selection tool: a box of dashes round part of the picture.
    Marquee,
    /// The Cut Out tool: a picture in two parts, a strip taken out between their saw-toothed edges.
    CutOut,
    /// The Measure tool: a ruler lying slantwise, its marks along one edge.
    Measure,
    /// Put a window away (in the tray).
    Minimize,
    /// Start again: a circling arrow.
    Restart,
    /// Record: a filled dot.
    Record,
    /// Stop: a filled square.
    Stop,
    Camera,
    Microphone,
    /// The computer's sound.
    Speaker,
    /// A preview over the whole screen: corners pointing outwards.
    FullScreen,
    /// Back from the whole screen: corners pointing inwards.
    ExitFullScreen,
    /// A video's start and end: a bar the arrow runs up against.
    ToStart,
    ToEnd,
    /// One frame back, one on.
    FrameBack,
    FrameForward,
    /// Split: a cut between two pieces.
    Split,
    /// The library: a grid of things to pick from.
    Library,
    /// Seen, and not: an eye, and an eye struck through.
    Eye,
    EyeOff,
    /// Sound turned off: the speaker with a cross.
    SpeakerOff,
    /// More of something: a plus.
    Plus,
    /// The keyboard (its shortcuts).
    Keyboard,
    /// Lines of words against the left, about the middle, against the right.
    AlignLeft,
    AlignCentre,
    AlignRight,
    /// A capture's tags: a luggage tag with its hole.
    Tag,
    /// A favourite: the star of [`Icon::Favorites`], filled.
    Starred,
    /// Kept at the front: a pin.
    Pin,
    /// A freehand area: an uneven loop drawn round something, in dashes, with the line it was
    /// drawn with trailing off.
    Freehand,
}

/// Where the pointer's tip is on an icon drawn as the pointer, on its 20-unit grid: the end of
/// the eyedropper, the drop falling from the Fill tool's pail.
pub fn hot_spot(icon: Icon) -> (f32, f32) {
    match icon {
        Icon::Eyedropper => (2.6, 17.4),
        Icon::Fill => (16.5, 16.8),
        _ => (10.0, 10.0),
    }
}

/// Draws `icon` as the pointer, `size` points square, its tip ([`hot_spot`]) on `at`: white with
/// a dark edge, so it shows over any colour.
pub fn paint_pointer(p: &Painter, at: Pos2, icon: Icon, size: f32) {
    let (hx, hy) = hot_spot(icon);
    let u = size / 20.0;
    let rect = Rect::from_min_size(pos2(at.x - hx * u, at.y - hy * u), vec2(size, size));
    let edge = Color32::from_black_alpha(200);
    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0), (1.0, -1.0)] {
        paint(p, rect.translate(vec2(dx, dy)), icon, edge);
    }
    paint(p, rect, icon, Color32::WHITE);
}

/// Draws `icon` in `rect` (square-ish) in `color`.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let u = s / 20.0; // one unit of a 20-unit grid
    let at = |x: f32, y: f32| pos2(c.x + (x - 10.0) * u, c.y + (y - 10.0) * u);
    let w = (1.6 * u).max(1.2);
    let stroke = Stroke::new(w, color);
    let line = |a: Pos2, b: Pos2| {
        p.line_segment([a, b], stroke);
    };
    let poly = |pts: Vec<Pos2>, closed: bool| {
        if closed {
            p.add(Shape::Path(PathShape::closed_line(pts, stroke)));
        } else {
            p.add(Shape::Path(PathShape::line(pts, stroke)));
        }
    };
    let fill_poly = |pts: Vec<Pos2>, fill: Color32| {
        p.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
    };
    let rect_at = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_two_pos(at(x0, y0), at(x1, y1));
    match icon {
        Icon::Eraser => {
            // A slanted block: its rubber end filled, at the bottom left, over a line on the page.
            let body = vec![at(9.5, 2.5), at(17.5, 10.5), at(10.5, 17.5), at(2.5, 9.5)];
            poly(body, true);
            fill_poly(vec![at(6.0, 6.0), at(14.0, 14.0), at(10.5, 17.5), at(2.5, 9.5)], color);
            line(at(11.5, 18.5), at(18.0, 18.5));
        }
        Icon::Select => {
            fill_poly(vec![at(5.0, 2.0), at(15.0, 12.0), at(10.5, 12.5), at(13.5, 18.0), at(11.0, 19.0), at(8.2, 13.6), at(5.0, 16.5)], color);
        }
        Icon::Arrow => {
            line(at(4.0, 16.0), at(14.0, 6.0));
            fill_poly(vec![at(17.0, 3.0), at(15.4, 10.6), at(9.4, 4.6)], color);
        }
        Icon::Line => line(at(4.0, 16.0), at(16.0, 4.0)),
        Icon::Rect => {
            p.rect_stroke(rect_at(3.5, 5.0, 16.5, 15.0), 2.0 * u, stroke, StrokeKind::Middle);
        }
        Icon::Ellipse => {
            let r = rect_at(3.0, 5.0, 17.0, 15.0);
            p.add(Shape::ellipse_stroke(r.center(), r.size() / 2.0, stroke));
        }
        Icon::Text => {
            p.text(c, Align2::CENTER_CENTER, "T", FontId::proportional(15.0 * u), color);
        }
        Icon::Callout => {
            p.rect_stroke(rect_at(3.0, 3.5, 17.0, 12.5), 2.5 * u, stroke, StrokeKind::Middle);
            poly(vec![at(6.5, 12.5), at(5.0, 17.0), at(10.0, 12.5)], false);
            line(at(6.0, 7.0), at(14.0, 7.0));
            line(at(6.0, 9.5), at(11.5, 9.5));
        }
        Icon::Step => {
            p.circle_filled(c, 7.5 * u, color);
            p.text(c, Align2::CENTER_CENTER, "1", FontId::proportional(10.0 * u), contrast(color));
        }
        Icon::Pen => {
            p.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(
                [at(3.0, 14.0), at(6.0, 4.0), at(11.0, 20.0), at(17.0, 6.0)],
                false,
                Color32::TRANSPARENT,
                stroke,
            )));
        }
        Icon::Highlight => {
            // A box of marker yellow, and the marker's tip at its corner.
            p.rect_filled(rect_at(2.5, 9.5, 15.5, 16.5), 0.0, Color32::from_rgba_unmultiplied(255, 214, 0, 170));
            fill_poly(vec![at(12.0, 3.0), at(17.5, 3.0), at(16.4, 10.5), at(13.1, 10.5)], color);
        }
        Icon::Blur => {
            for (i, a) in [(0, 255u8), (1, 150), (2, 80)] {
                let r = (3.0 + i as f32 * 2.2) * u;
                p.circle_stroke(c, r, Stroke::new(w, color.gamma_multiply(f32::from(a) / 255.0)));
            }
        }
        Icon::Pixelate => {
            let cell = 4.0;
            for iy in 0..3 {
                for ix in 0..3 {
                    if (ix + iy) % 2 == 0 {
                        let (x, y) = (4.0 + ix as f32 * cell, 4.0 + iy as f32 * cell);
                        p.rect_filled(rect_at(x, y, x + cell, y + cell), 0.0, color);
                    }
                }
            }
            p.rect_stroke(rect_at(4.0, 4.0, 16.0, 16.0), 0.0, Stroke::new(w * 0.6, color), StrokeKind::Middle);
        }
        Icon::Spotlight => {
            p.rect_filled(rect_at(2.5, 4.0, 17.5, 16.0), 1.5 * u, color.gamma_multiply(0.45));
            p.circle_filled(at(10.0, 10.0), 4.0 * u, color);
        }
        Icon::Magnify => {
            p.circle_stroke(at(8.5, 8.5), 5.0 * u, stroke);
            p.line_segment([at(12.3, 12.3), at(17.0, 17.0)], Stroke::new(w * 1.6, color));
        }
        Icon::Stamp => {
            // A rubber stamp: a round knob, its neck, the wide block and the mark under it.
            p.circle_stroke(at(10.0, 4.5), 2.6 * u, stroke);
            poly(vec![at(8.6, 7.0), at(8.0, 10.5), at(12.0, 10.5), at(11.4, 7.0)], false);
            p.rect_stroke(rect_at(3.5, 10.5, 16.5, 14.5), 1.0 * u, stroke, StrokeKind::Middle);
            line(at(4.5, 17.3), at(15.5, 17.3));
        }
        Icon::Favorites => {
            let mut pts = Vec::new();
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { 8.0 } else { 3.4 };
                pts.push(at(10.0 + a.cos() * r, 10.8 + a.sin() * r));
            }
            poly(pts, true);
        }
        Icon::Shape => {
            // A square with a circle over its corner.
            p.rect_stroke(rect_at(2.5, 2.5, 12.0, 12.0), 0.5 * u, stroke, StrokeKind::Middle);
            p.circle_filled(at(12.5, 12.5), 5.2 * u, color.gamma_multiply(0.35));
            p.circle_stroke(at(12.5, 12.5), 5.2 * u, stroke);
        }
        Icon::Move => {
            fill_poly(vec![at(3.0, 2.0), at(11.0, 10.0), at(7.4, 10.4), at(9.8, 14.6), at(8.0, 15.4), at(5.6, 11.2), at(3.0, 13.6)], color);
            // Four ways at the lower right.
            let (cx, cy) = (14.5, 14.5);
            line(at(cx - 4.0, cy), at(cx + 4.0, cy));
            line(at(cx, cy - 4.0), at(cx, cy + 4.0));
            for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let tip = at(cx + dx * 5.0, cy + dy * 5.0);
                let (nx, ny) = (-dy, dx);
                fill_poly(
                    vec![tip, at(cx + dx * 3.2 + nx * 1.6, cy + dy * 3.2 + ny * 1.6), at(cx + dx * 3.2 - nx * 1.6, cy + dy * 3.2 - ny * 1.6)],
                    color,
                );
            }
        }
        Icon::Hand => {
            // An open hand's outline: four fingers with round tips, the thumb out to the left and
            // the palm, in one line.
            let mut pts = Vec::new();
            let tip = |pts: &mut Vec<Pos2>, cx: f32, cy: f32| {
                for i in 0..=6 {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 6.0);
                    pts.push(at(cx + 1.15 * a.cos(), cy + 1.15 * a.sin()));
                }
            };
            // Up the palm's left side to the thumb, round its tip and back.
            pts.extend([at(5.6, 18.0), at(5.15, 15.2), at(3.2, 12.6), at(2.9, 11.4), at(3.5, 10.6), at(4.4, 10.9), at(5.15, 12.0)]);
            for (cx, top) in [(6.3, 6.0), (8.8, 3.6), (11.3, 3.8), (13.8, 5.6)] {
                pts.push(at(cx - 1.15, 9.6));
                tip(&mut pts, cx, top);
                pts.push(at(cx + 1.15, 9.6));
            }
            // Down the right side and round the bottom of the palm.
            pts.extend([at(14.95, 13.6), at(14.6, 15.8), at(13.4, 17.5), at(11.6, 18.3), at(8.0, 18.3)]);
            poly(pts, true);
        }
        Icon::More => {
            for x in [4.5, 10.0, 15.5] {
                p.circle_filled(at(x, 10.0), 1.8 * u, color);
            }
        }
        Icon::Effects => {
            // A wand with sparks at its tip.
            p.line_segment([at(3.0, 17.0), at(12.0, 8.0)], Stroke::new(w * 1.4, color));
            for (x, y, r) in [(15.0, 5.0, 2.6), (8.5, 3.5, 1.5), (16.5, 11.5, 1.5)] {
                line(at(x - r, y), at(x + r, y));
                line(at(x, y - r), at(x, y + r));
            }
        }
        Icon::Marquee => {
            // A box of dashes, as an area selected looks, with a hand's pointer at a corner.
            let (x0, y0, x1, y1) = (2.5, 3.5, 15.5, 13.5);
            let dash = |a: Pos2, b: Pos2| {
                p.extend(Shape::dashed_line(&[a, b], stroke, 2.4 * u, 1.6 * u));
            };
            dash(at(x0, y0), at(x1, y0));
            dash(at(x1, y0), at(x1, y1));
            dash(at(x1, y1), at(x0, y1));
            dash(at(x0, y1), at(x0, y0));
            fill_poly(vec![at(12.0, 10.5), at(19.0, 15.5), at(15.6, 16.0), at(17.4, 19.2), at(16.0, 19.8), at(14.3, 16.6), at(12.0, 18.6)], color);
        }
        Icon::Eyedropper => {
            // A dropper held slanting: its squeeze bulb at the top right, a band, and the glass
            // tube down to its tip at the bottom left.
            p.line_segment([at(2.8, 17.2), at(10.6, 9.4)], Stroke::new(w * 1.5, color));
            line(at(8.4, 7.4), at(12.6, 11.6));
            line(at(11.0, 9.0), at(12.6, 7.4));
            p.circle_filled(at(14.4, 5.6), 3.4 * u, color);
            p.circle_filled(at(2.6, 17.4), 1.1 * u, color);
        }
        Icon::Fill => {
            // A pail tipped to the right, half full, with a drop running off its lip.
            let pail = [at(2.5, 9.0), at(8.5, 3.0), at(15.0, 9.5), at(9.0, 15.5)];
            fill_poly(vec![pail[0], pail[2], pail[3]], color.gamma_multiply(0.55));
            poly(pail.to_vec(), true);
            line(at(8.5, 3.0), at(6.0, 0.8));
            fill_poly(vec![at(16.5, 10.5), at(18.3, 14.5), at(14.7, 14.5)], color);
            p.circle_filled(at(16.5, 15.0), 1.8 * u, color);
        }
        Icon::CutOut => {
            // The left part, its right edge a saw; the right part, its left edge one too.
            poly(
                vec![
                    at(8.0, 3.0),
                    at(2.5, 3.0),
                    at(2.5, 17.0),
                    at(8.0, 17.0),
                    at(9.5, 14.0),
                    at(8.0, 11.0),
                    at(9.5, 8.0),
                    at(8.0, 5.0),
                    at(8.0, 3.0),
                ],
                false,
            );
            poly(
                vec![
                    at(12.0, 3.0),
                    at(17.5, 3.0),
                    at(17.5, 17.0),
                    at(12.0, 17.0),
                    at(13.5, 14.0),
                    at(12.0, 11.0),
                    at(13.5, 8.0),
                    at(12.0, 5.0),
                    at(12.0, 3.0),
                ],
                false,
            );
        }
        Icon::Measure => {
            // The ruler, slantwise from the lower left to the upper right.
            poly(vec![at(2.0, 14.0), at(14.0, 2.0), at(18.0, 6.0), at(6.0, 18.0), at(2.0, 14.0)], false);
            for (i, len) in [(0.0f32, 2.5f32), (1.0, 1.5), (2.0, 2.5), (3.0, 1.5), (4.0, 2.5)] {
                let (x, y) = (4.5 + i * 2.4, 11.5 - i * 2.4);
                line(at(x, y), at(x + len * 0.7, y + len * 0.7));
            }
        }
        Icon::Crop => {
            poly(vec![at(6.0, 2.0), at(6.0, 14.0), at(18.0, 14.0)], false);
            poly(vec![at(2.0, 6.0), at(14.0, 6.0), at(14.0, 18.0)], false);
        }
        Icon::Undo | Icon::Redo => {
            let flip = if icon == Icon::Redo { -1.0 } else { 1.0 };
            let fx = |x: f32| 10.0 + (x - 10.0) * flip;
            p.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(
                [at(fx(5.0), 8.0), at(fx(9.0), 4.0), at(fx(18.0), 6.0), at(fx(14.0), 15.0)],
                false,
                Color32::TRANSPARENT,
                stroke,
            )));
            fill_poly(
                if flip > 0.0 { vec![at(2.5, 8.0), at(7.5, 4.0), at(7.5, 12.0)] } else { vec![at(17.5, 8.0), at(12.5, 12.0), at(12.5, 4.0)] },
                color,
            );
        }
        Icon::Copy => {
            p.rect_stroke(rect_at(7.0, 7.0, 17.0, 17.0), 1.5 * u, stroke, StrokeKind::Middle);
            poly(vec![at(4.0, 13.0), at(4.0, 3.5), at(13.0, 3.5)], false);
        }
        Icon::Save => {
            p.rect_stroke(rect_at(3.5, 3.5, 16.5, 16.5), 1.5 * u, stroke, StrokeKind::Middle);
            p.rect_filled(rect_at(6.5, 3.5, 13.5, 8.0), 0.0, color);
            p.rect_stroke(rect_at(6.0, 11.0, 14.0, 16.5), 0.0, stroke, StrokeKind::Middle);
        }
        Icon::SaveAs => {
            // The disk, smaller, at the top left; a pen slanting up across its lower right corner.
            p.rect_stroke(rect_at(2.5, 2.5, 13.5, 13.5), 1.5 * u, stroke, StrokeKind::Middle);
            p.rect_filled(rect_at(5.0, 2.5, 11.0, 6.0), 0.0, color);
            p.rect_stroke(rect_at(5.0, 9.0, 11.0, 13.5), 0.0, stroke, StrokeKind::Middle);
            p.line_segment([at(11.2, 17.3), at(18.0, 10.5)], Stroke::new(w * 1.7, color));
            fill_poly(vec![at(9.0, 19.5), at(10.0, 16.4), at(12.1, 18.5)], color);
        }
        Icon::Open | Icon::Folder => {
            poly(vec![at(2.5, 15.5), at(2.5, 4.5), at(7.5, 4.5), at(9.0, 6.5), at(17.5, 6.5), at(17.5, 15.5)], true);
            if icon == Icon::Open {
                line(at(2.5, 9.0), at(17.5, 9.0));
            }
        }
        Icon::Capture | Icon::Region => {
            let k = 4.0;
            for (x, y, dx, dy) in [(3.0, 3.0, 1.0, 1.0), (17.0, 3.0, -1.0, 1.0), (3.0, 17.0, 1.0, -1.0), (17.0, 17.0, -1.0, -1.0)] {
                poly(vec![at(x, y + dy * k), at(x, y), at(x + dx * k, y)], false);
            }
            if icon == Icon::Capture {
                p.circle_filled(c, 2.5 * u, color);
            } else {
                line(at(10.0, 7.0), at(10.0, 13.0));
                line(at(7.0, 10.0), at(13.0, 10.0));
            }
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            p.circle_stroke(at(8.5, 8.5), 5.5 * u, stroke);
            line(at(12.5, 12.5), at(17.0, 17.0));
            line(at(6.0, 8.5), at(11.0, 8.5));
            if icon == Icon::ZoomIn {
                line(at(8.5, 6.0), at(8.5, 11.0));
            }
        }
        Icon::Fit => {
            for (x, y, dx, dy) in [(3.0, 3.0, 1.0, 1.0), (17.0, 3.0, -1.0, 1.0), (3.0, 17.0, 1.0, -1.0), (17.0, 17.0, -1.0, -1.0)] {
                line(at(x, y), at(x + dx * 4.5, y + dy * 4.5));
                poly(vec![at(x + dx * 3.5, y), at(x, y), at(x, y + dy * 3.5)], false);
            }
        }
        Icon::Delete => {
            poly(vec![at(5.0, 6.0), at(6.0, 17.0), at(14.0, 17.0), at(15.0, 6.0)], false);
            line(at(3.5, 5.5), at(16.5, 5.5));
            line(at(8.0, 3.5), at(12.0, 3.5));
        }
        Icon::Window => {
            p.rect_stroke(rect_at(2.5, 4.0, 17.5, 16.0), 1.5 * u, stroke, StrokeKind::Middle);
            p.rect_filled(rect_at(2.5, 4.0, 17.5, 7.0), 0.0, color);
        }
        Icon::Screen | Icon::AllScreens => {
            if icon == Icon::AllScreens {
                p.rect_stroke(rect_at(1.5, 3.5, 10.5, 11.5), 1.0 * u, stroke, StrokeKind::Middle);
                p.rect_stroke(rect_at(9.5, 5.5, 18.5, 13.5), 1.0 * u, stroke, StrokeKind::Middle);
                line(at(8.0, 16.5), at(12.0, 16.5));
            } else {
                p.rect_stroke(rect_at(2.5, 3.5, 17.5, 13.5), 1.0 * u, stroke, StrokeKind::Middle);
                line(at(10.0, 13.5), at(10.0, 16.5));
                line(at(6.5, 16.5), at(13.5, 16.5));
            }
        }
        Icon::Repeat => {
            p.circle_stroke(c, 6.0 * u, stroke);
            fill_poly(vec![at(14.0, 2.5), at(18.0, 6.5), at(13.0, 7.5)], color);
        }
        Icon::Scrolling => {
            p.rect_stroke(rect_at(5.0, 2.5, 15.0, 17.5), 1.5 * u, stroke, StrokeKind::Middle);
            line(at(10.0, 6.0), at(10.0, 14.0));
            poly(vec![at(7.5, 11.5), at(10.0, 14.0), at(12.5, 11.5)], false);
        }
        Icon::Gif => {
            p.rect_stroke(rect_at(2.5, 5.0, 17.5, 15.0), 2.0 * u, stroke, StrokeKind::Middle);
            p.text(c, Align2::CENTER_CENTER, "GIF", FontId::proportional(6.5 * u), color);
        }
        Icon::Settings => {
            p.circle_stroke(c, 3.0 * u, stroke);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                line(at(10.0 + a.cos() * 5.5, 10.0 + a.sin() * 5.5), at(10.0 + a.cos() * 8.0, 10.0 + a.sin() * 8.0));
            }
        }
        Icon::Edit => {
            poly(vec![at(4.0, 16.0), at(4.5, 12.5), at(13.5, 3.5), at(16.5, 6.5), at(7.5, 15.5)], true);
        }
        Icon::Close => {
            line(at(5.0, 5.0), at(15.0, 15.0));
            line(at(15.0, 5.0), at(5.0, 15.0));
        }
        Icon::Check => poly(vec![at(4.0, 10.5), at(8.0, 14.5), at(16.0, 5.5)], false),
        Icon::Timer => {
            p.circle_stroke(at(10.0, 11.0), 7.0 * u, stroke);
            line(at(10.0, 11.0), at(10.0, 6.5));
            line(at(10.0, 11.0), at(13.0, 13.0));
            line(at(8.0, 2.5), at(12.0, 2.5));
        }
        Icon::Play => fill_poly(vec![at(5.5, 3.0), at(16.5, 10.0), at(5.5, 17.0)], color),
        Icon::Pause => {
            p.rect_filled(rect_at(5.0, 3.5, 8.5, 16.5), 0.8 * u, color);
            p.rect_filled(rect_at(11.5, 3.5, 15.0, 16.5), 0.8 * u, color);
        }
        Icon::Minimize => line(at(4.0, 15.5), at(16.0, 15.5)),
        Icon::Restart => {
            // Most of a circle, and the arrow at its end.
            let pts: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = (40.0 + 290.0 * i as f32 / 24.0).to_radians();
                    at(10.0 + 6.5 * a.cos(), 10.5 - 6.5 * a.sin())
                })
                .collect();
            poly(pts, false);
            fill_poly(vec![at(12.5, 2.0), at(17.5, 5.5), at(12.0, 8.0)], color);
        }
        Icon::Record => {
            p.circle_filled(at(10.0, 10.0), 6.5 * u, color);
        }
        Icon::Stop => {
            p.rect_filled(rect_at(4.5, 4.5, 15.5, 15.5), 1.2 * u, color);
        }
        Icon::Camera => {
            p.rect_stroke(rect_at(2.5, 6.0, 13.5, 15.0), 1.5 * u, stroke, StrokeKind::Middle);
            poly(vec![at(13.5, 9.0), at(17.5, 6.5), at(17.5, 14.5), at(13.5, 12.0)], true);
        }
        Icon::Microphone => {
            p.rect_stroke(rect_at(7.5, 2.5, 12.5, 11.5), 2.5 * u, stroke, StrokeKind::Middle);
            poly(vec![at(5.0, 9.0), at(5.0, 10.5), at(7.0, 13.5), at(10.0, 14.5), at(13.0, 13.5), at(15.0, 10.5), at(15.0, 9.0)], false);
            line(at(10.0, 14.5), at(10.0, 17.5));
            line(at(7.0, 17.5), at(13.0, 17.5));
        }
        Icon::Speaker => {
            fill_poly(vec![at(3.0, 7.5), at(6.5, 7.5), at(10.5, 4.0), at(10.5, 16.0), at(6.5, 12.5), at(3.0, 12.5)], color);
            poly(vec![at(13.0, 7.0), at(14.2, 8.5), at(14.6, 10.0), at(14.2, 11.5), at(13.0, 13.0)], false);
            poly(vec![at(15.0, 4.5), at(17.0, 7.0), at(17.6, 10.0), at(17.0, 13.0), at(15.0, 15.5)], false);
        }
        Icon::FullScreen => {
            for (x, y, dx, dy) in [(3.5, 3.5, 1.0, 1.0), (16.5, 3.5, -1.0, 1.0), (3.5, 16.5, 1.0, -1.0), (16.5, 16.5, -1.0, -1.0)] {
                poly(vec![at(x + dx * 4.5, y), at(x, y), at(x, y + dy * 4.5)], false);
            }
        }
        Icon::ExitFullScreen => {
            for (x, y, dx, dy) in [(8.0, 8.0, -1.0, -1.0), (12.0, 8.0, 1.0, -1.0), (8.0, 12.0, -1.0, 1.0), (12.0, 12.0, 1.0, 1.0)] {
                poly(vec![at(x + dx * 4.5, y), at(x, y), at(x, y + dy * 4.5)], false);
            }
        }
        Icon::ToStart => {
            p.rect_filled(rect_at(4.0, 4.0, 6.2, 16.0), 0.6 * u, color);
            fill_poly(vec![at(16.0, 4.0), at(7.5, 10.0), at(16.0, 16.0)], color);
        }
        Icon::ToEnd => {
            p.rect_filled(rect_at(13.8, 4.0, 16.0, 16.0), 0.6 * u, color);
            fill_poly(vec![at(4.0, 4.0), at(12.5, 10.0), at(4.0, 16.0)], color);
        }
        Icon::FrameBack => {
            fill_poly(vec![at(11.5, 5.0), at(4.5, 10.0), at(11.5, 15.0)], color);
            p.rect_filled(rect_at(13.2, 5.0, 15.2, 15.0), 0.6 * u, color);
        }
        Icon::FrameForward => {
            fill_poly(vec![at(8.5, 5.0), at(15.5, 10.0), at(8.5, 15.0)], color);
            p.rect_filled(rect_at(4.8, 5.0, 6.8, 15.0), 0.6 * u, color);
        }
        Icon::Split => {
            p.rect_stroke(rect_at(2.5, 6.0, 7.5, 14.0), 1.2 * u, stroke, StrokeKind::Middle);
            p.rect_stroke(rect_at(12.5, 6.0, 17.5, 14.0), 1.2 * u, stroke, StrokeKind::Middle);
            line(at(10.0, 2.5), at(10.0, 17.5));
        }
        Icon::Library => {
            for (x, y) in [(3.0, 3.0), (11.5, 3.0), (3.0, 11.5), (11.5, 11.5)] {
                p.rect_stroke(rect_at(x, y, x + 5.5, y + 5.5), 1.2 * u, stroke, StrokeKind::Middle);
            }
        }
        Icon::Eye | Icon::EyeOff => {
            let lid = vec![at(2.0, 10.0), at(5.0, 6.6), at(10.0, 5.2), at(15.0, 6.6), at(18.0, 10.0), at(15.0, 13.4), at(10.0, 14.8), at(5.0, 13.4)];
            poly(lid, true);
            p.circle_filled(at(10.0, 10.0), 2.4 * u, color);
            if icon == Icon::EyeOff {
                line(at(4.0, 16.5), at(16.0, 3.5));
            }
        }
        Icon::SpeakerOff => {
            fill_poly(vec![at(3.0, 7.5), at(6.5, 7.5), at(10.5, 4.0), at(10.5, 16.0), at(6.5, 12.5), at(3.0, 12.5)], color);
            line(at(13.0, 7.5), at(17.5, 12.5));
            line(at(17.5, 7.5), at(13.0, 12.5));
        }
        Icon::Plus => {
            line(at(10.0, 4.5), at(10.0, 15.5));
            line(at(4.5, 10.0), at(15.5, 10.0));
        }
        Icon::Keyboard => {
            p.rect_stroke(rect_at(2.0, 5.0, 18.0, 15.0), 1.5 * u, stroke, StrokeKind::Middle);
            for x in [5.0, 8.3, 11.6, 15.0] {
                p.circle_filled(at(x, 8.3), 0.8 * u, color);
            }
            line(at(6.0, 12.0), at(14.0, 12.0));
        }
        Icon::AlignLeft | Icon::AlignCentre | Icon::AlignRight => {
            // Four lines, long and short by turns.
            for (i, long) in [14.0_f32, 8.0, 12.0, 6.0].into_iter().enumerate() {
                let y = 5.0 + 3.4 * i as f32;
                let x0 = match icon {
                    Icon::AlignLeft => 3.0,
                    Icon::AlignRight => 17.0 - long,
                    _ => 10.0 - long / 2.0,
                };
                line(at(x0, y), at(x0 + long, y));
            }
        }
        Icon::Tag => {
            // A tag hanging from its corner: a square with one corner cut to a point, and its hole.
            poly(vec![at(3.0, 9.0), at(9.0, 3.0), at(17.0, 3.0), at(17.0, 11.0), at(11.0, 17.0)], true);
            p.circle_stroke(at(13.2, 6.8), 1.5 * u, stroke);
        }
        Icon::Starred => {
            let mut pts = Vec::new();
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { 8.6 } else { 3.6 };
                pts.push(at(10.0 + a.cos() * r, 10.8 + a.sin() * r));
            }
            // A star isn't convex: its middle and each point filled on their own.
            let mid: Vec<Pos2> = pts.iter().skip(1).step_by(2).copied().collect();
            fill_poly(mid.clone(), color);
            for k in 0..5 {
                let tip = pts.get(k * 2).copied();
                let (a, b) = (mid.get((k + 4) % 5).copied(), mid.get(k).copied());
                if let (Some(tip), Some(a), Some(b)) = (tip, a, b) {
                    fill_poly(vec![a, tip, b], color);
                }
            }
        }
        Icon::Pin => {
            // A push pin: its round head, the collar and the point.
            p.circle_stroke(at(10.0, 6.0), 3.6 * u, stroke);
            line(at(6.0, 11.0), at(14.0, 11.0));
            line(at(8.0, 9.4), at(8.0, 11.0));
            line(at(12.0, 9.4), at(12.0, 11.0));
            line(at(10.0, 11.0), at(10.0, 18.0));
        }
        Icon::Freehand => {
            // An uneven loop, wider at the top right, in dashes; and its tail, solid.
            let loop_at = |i: usize| {
                let a = i as f32 / 18.0 * std::f32::consts::TAU;
                let r = 6.2 + 1.3 * (a * 2.0 + 0.6).sin() + 0.7 * (a * 3.0).cos();
                at(10.5 + a.cos() * r, 8.5 + a.sin() * r * 0.8)
            };
            let pts: Vec<Pos2> = (0..=18).map(loop_at).collect();
            p.extend(Shape::dashed_line(&pts, stroke, 2.2 * u, 1.5 * u));
            p.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(
                [at(5.2, 13.6), at(3.0, 16.0), at(6.5, 18.5), at(4.0, 19.0)],
                false,
                Color32::TRANSPARENT,
                stroke,
            )));
        }
    }
}

fn contrast(c: Color32) -> Color32 {
    let l = 0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b());
    if l > 150.0 { Color32::BLACK } else { Color32::WHITE }
}

/// A square icon button with a tooltip; `on` draws it as selected.
pub fn button(ui: &mut egui::Ui, icon: Icon, tip: &str, on: bool, enabled: bool) -> egui::Response {
    button_sized(ui, icon, tip, on, enabled, 30.0)
}

/// An icon with its name beside it, as one button `height` tall: for the few things on a bar that
/// are better said than drawn. `on` draws it as selected. Screen readers (and tests) know it by
/// its name; the tip says more.
pub fn labeled_button(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str, on: bool, enabled: bool, height: f32) -> egui::Response {
    let t = crate::theme::Tokens::get(ui.ctx());
    let color = if !enabled {
        t.muted.gamma_multiply(0.5)
    } else if on {
        t.accent
    } else {
        t.text
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.5), color);
    let side = (height * 0.5).clamp(14.0, 20.0);
    let size = vec2(9.0 + side + 7.0 + galley.size().x + 11.0, height);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let bg = if on {
        t.selected
    } else if resp.hovered() && enabled {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 5.0, bg);
    }
    if on {
        ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    paint(ui.painter(), Rect::from_center_size(pos2(rect.min.x + 9.0 + side / 2.0, rect.center().y), vec2(side, side)), icon, color);
    ui.painter().galley(pos2(rect.min.x + 9.0 + side + 7.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, label));
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// The room a name takes under a bar's button, and the size of its letters.
pub const NAME_ROOM: f32 = 14.0;
pub const NAME_TEXT: f32 = 10.5;

/// A bar's button with its name under it, as one button: the icon `side` points square, the name
/// below. `on` draws it as selected. Screen readers (and tests) know it as `known_as`.
#[allow(clippy::too_many_arguments)]
pub fn named_button(ui: &mut egui::Ui, icon: Icon, name: &str, known_as: &str, tip: &str, on: bool, enabled: bool, side: f32) -> egui::Response {
    let t = crate::theme::Tokens::get(ui.ctx());
    let font = FontId::proportional(NAME_TEXT);
    let wide = ui.painter().layout_no_wrap(name.to_string(), font.clone(), t.text).size().x + 8.0;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(wide.max(side), side + NAME_ROOM), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let button = Rect::from_min_size(pos2(rect.center().x - side / 2.0, rect.min.y), vec2(side, side));
    let bg = if on {
        t.selected
    } else if resp.hovered() && enabled {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(button, 5.0, bg);
    }
    if on {
        ui.painter().rect_stroke(button, 5.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    let color = if !enabled {
        t.muted.gamma_multiply(0.5)
    } else if on {
        t.accent
    } else {
        t.text
    };
    paint(ui.painter(), button.shrink(side * 0.2), icon, color);
    let words = if !enabled {
        t.muted.gamma_multiply(0.6)
    } else if on {
        t.accent
    } else if resp.hovered() {
        t.text
    } else {
        t.muted
    };
    ui.painter().text(pos2(rect.center().x, rect.max.y - NAME_ROOM / 2.0), Align2::CENTER_CENTER, name, font, words);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, known_as));
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// [`button`], `side` points square (the icon grows with it).
pub fn button_sized(ui: &mut egui::Ui, icon: Icon, tip: &str, on: bool, enabled: bool, side: f32) -> egui::Response {
    let t = crate::theme::Tokens::get(ui.ctx());
    let size = vec2(side, side);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let bg = if on {
        t.selected
    } else if resp.hovered() && enabled {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 5.0, bg);
    }
    if on {
        ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    let color = if !enabled {
        t.muted.gamma_multiply(0.5)
    } else if on {
        t.accent
    } else {
        t.text
    };
    paint(ui.painter(), rect.shrink(side * 0.2), icon, color);
    // Screen readers (and tests) know it by what its tip says.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tip));
    resp.on_hover_text(tip)
}

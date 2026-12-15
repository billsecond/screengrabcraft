//! The canvas: the picture with its annotations, zoomed and panned, and everything the pointer
//! does on it (drawing with each tool, selecting, moving, resizing, cropping, typing text).

use egui::{Color32, CursorIcon, Pos2, Sense, Stroke, StrokeKind, TextureOptions, Ui, pos2, vec2};
use screengrabcraft_model::object::{step_radius, turn};
use screengrabcraft_model::{ArrowHeads, BadgeShape, Handle, Kind, ObjectId, Pt, Rect, Shape, ShapeOptions};
use screengrabcraft_render::{Options, text};

use crate::editor::{Editor, Tool};
use crate::theme::Tokens;

/// How the picture sits in the canvas.
#[derive(Clone, Debug)]
pub struct View {
    /// Screen pixels per picture pixel (1.0 is actual size).
    pub zoom: f32,
    /// The picture point at the middle of the canvas.
    pub center: Pt,
    pub fit_pending: bool,
    pub canvas: egui::Rect,
    pub ppp: f32,
    /// The picture as last shown. Another one of another size (cropped, rotated, resized,
    /// undone…) is fitted and centred again, as it is when the window changes size; new pixels
    /// in the same size (a fill, an effect) leave the view where it is.
    shown: Option<screengrabcraft_model::Raster>,
}

impl Default for View {
    fn default() -> View {
        View {
            zoom: 1.0,
            center: Pt::new(400.0, 250.0),
            fit_pending: true,
            canvas: egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0)),
            ppp: 1.0,
            shown: None,
        }
    }
}

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 32.0;

impl View {
    /// Screen points per picture pixel.
    /// The picture grew (or was cut) at its left or its top by `shift`, in place: the view stays on
    /// what it was on, and is not fitted again for the new size.
    pub fn grew(&mut self, shift: Pt, picture: &screengrabcraft_model::Raster) {
        self.center = self.center.add(shift);
        self.shown = Some(picture.clone());
    }

    pub fn scale(&self) -> f32 {
        self.zoom / self.ppp.max(0.1)
    }

    pub fn to_screen(&self, p: Pt) -> Pos2 {
        let c = self.canvas.center();
        pos2(c.x + (p.x - self.center.x) * self.scale(), c.y + (p.y - self.center.y) * self.scale())
    }

    pub fn to_image(&self, s: Pos2) -> Pt {
        let c = self.canvas.center();
        Pt::new(self.center.x + (s.x - c.x) / self.scale(), self.center.y + (s.y - c.y) / self.scale())
    }

    pub fn rect_to_screen(&self, r: Rect) -> egui::Rect {
        egui::Rect::from_two_pos(self.to_screen(r.min()), self.to_screen(r.max()))
    }

    /// Sets the zoom, keeping the picture point under `anchor` (or the middle) where it is.
    pub fn set_zoom(&mut self, zoom: f32, anchor: Option<Pos2>) {
        let zoom = if zoom.is_finite() { zoom.clamp(MIN_ZOOM, MAX_ZOOM) } else { 1.0 };
        let anchor = anchor.unwrap_or_else(|| self.canvas.center());
        let before = self.to_image(anchor);
        self.zoom = zoom;
        let after = self.to_image(anchor);
        self.center = Pt::new(self.center.x + before.x - after.x, self.center.y + before.y - after.y);
        self.fit_pending = false;
    }

    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Pos2>) {
        self.set_zoom(self.zoom * factor, anchor);
    }

    /// Notes the canvas and the picture of this frame: a new size of canvas (the window
    /// resized) or a new picture fits the picture to the view again, centred. The owner's own
    /// zoom stays until then.
    pub fn follow(&mut self, canvas: egui::Rect, picture: &screengrabcraft_model::Raster) {
        let resized = (canvas.size() - self.canvas.size()).length() > 0.5;
        let replaced = self.shown.as_ref().is_none_or(|s| !s.same_pixels(picture));
        let reshaped = self.shown.as_ref().is_none_or(|s| (s.width(), s.height()) != (picture.width(), picture.height()));
        if resized || reshaped {
            self.fit_pending = true;
        }
        if replaced {
            self.shown = Some(picture.clone());
        }
        self.canvas = canvas;
    }

    /// The whole picture in view, centred: as far out as it takes, but never past actual size.
    pub fn fit(&mut self, w: u32, h: u32) {
        let (cw, ch) = (self.canvas.width().max(50.0) * self.ppp, self.canvas.height().max(50.0) * self.ppp);
        let z = ((cw - 48.0) / w.max(1) as f32).min((ch - 48.0) / h.max(1) as f32).min(1.0);
        self.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
        self.center = Pt::new(w as f32 / 2.0, h as f32 / 2.0);
        self.fit_pending = false;
    }
}

/// What a drag on the canvas is doing.
#[derive(Clone, Debug)]
pub enum Drag {
    Create {
        id: ObjectId,
        kind: Kind,
        start: Pt,
    },
    Move {
        ids: Vec<ObjectId>,
        last: Pt,
    },
    Handle {
        id: ObjectId,
        handle: Handle,
    },
    Rubber {
        start: Pt,
        now: Pt,
    },
    Pan {
        last: Pos2,
    },
    CropNew {
        start: Pt,
    },
    CropHandle {
        handle: Handle,
    },
    CropMove {
        last: Pt,
    },
    /// An area of the picture being selected with the Selection tool.
    AreaNew {
        start: Pt,
    },
    /// A strip being chosen with the Cut Out tool.
    CutNew {
        start: Pt,
        now: Pt,
    },
    /// A freehand outline being drawn round an area with the Selection tool.
    AreaFree {
        points: Vec<Pt>,
    },
    /// The eraser being dragged over the picture.
    Erase {
        points: Vec<Pt>,
    },
    /// A distance being measured with the Measure tool.
    Measure {
        start: Pt,
        now: Pt,
    },
    /// The selection being turned by its handle: round `pivot`, from where the press was, the
    /// annotations as they were before.
    Rotate {
        ids: Vec<ObjectId>,
        pivot: Pt,
        start: Pt,
        before: Vec<screengrabcraft_model::Object>,
    },
}

/// Starts dragging a handle of the selection: turning it by the turning handle, else reshaping.
fn grab_handle(ed: &mut Editor, id: ObjectId, handle: Handle, start: Pt) {
    if handle == Handle::Rotate
        && let Some((pivot, _)) = ed.turn_handle()
    {
        let ids = ed.session.selected();
        let before = ids.iter().filter_map(|i| ed.session.doc.get(*i).cloned()).collect();
        ed.session.begin("Rotate");
        ed.drag = Some(Drag::Rotate { ids, pivot, start, before });
        return;
    }
    ed.session.begin("Resize");
    ed.drag = Some(Drag::Handle { id, handle });
}

/// The angle, in degrees the way a clock goes, from `pivot` to `p`.
fn angle_to(pivot: Pt, p: Pt) -> f32 {
    (p.y - pivot.y).atan2(p.x - pivot.x).to_degrees()
}

/// The picture's tiles on the GPU (a long scrolling capture is more than one texture).
pub struct Tile {
    pub texture: egui::TextureHandle,
    pub area: Rect,
}

/// How big a handle is drawn, in screen points.
const HANDLE: f32 = 10.0;
/// How near a handle a press takes hold of it: well beyond what's drawn, so a press that's a
/// little off still gets it rather than starting something new.
const GRAB: f32 = 13.0;
/// How near a line or a border a press takes hold of its annotation, in screen points.
const NEAR: f32 = 6.0;
/// How far above a box its turning handle is, in screen points.
const TURN_REACH: f32 = 28.0;
/// The steps a turn snaps to with Shift held, in degrees.
const TURN_STEP: f32 = 15.0;
/// How big a tool drawn as the pointer is (the eyedropper, the Fill tool's pail), in screen points.
const POINTER: f32 = 30.0;

fn snap_angle(from: Pt, to: Pt) -> Pt {
    let d = to.sub(from);
    let len = d.length();
    if len < 1.0 {
        return to;
    }
    let a = d.y.atan2(d.x);
    let step = std::f32::consts::FRAC_PI_4;
    let a = (a / step).round() * step;
    Pt::new(from.x + a.cos() * len, from.y + a.sin() * len)
}

fn square_from(start: Pt, now: Pt) -> Pt {
    let (dx, dy) = (now.x - start.x, now.y - start.y);
    let s = dx.abs().max(dy.abs());
    Pt::new(start.x + s * dx.signum(), start.y + s * dy.signum())
}

/// Builds the shape a drag from `start` to `now` makes with a tool whose options are `opts`.
fn shape_for(kind: Kind, start: Pt, now: Pt, shift: bool, opts: ShapeOptions, step: u32, image: (f32, f32)) -> Shape {
    // A square or a snapped line can reach further than the pointer; it stops at the edge.
    let area = Rect::new(0.0, 0.0, image.0, image.1);
    let boxed = |square: bool| {
        let end = if square || shift { area.stop_at_edge(start, square_from(start, now)) } else { now };
        Rect::from_points(start, end)
    };
    let line_end = || if shift { area.stop_at_edge(start, snap_angle(start, now)) } else { now };
    match kind {
        Kind::Arrow => Shape::Arrow { from: start, to: line_end(), heads: ArrowHeads::End, bend: 0.0, head: Default::default() },
        Kind::Line => Shape::Line { from: start, to: line_end(), bend: 0.0 },
        Kind::Rect => Shape::Rect { rect: boxed(false), radius: 0.0 },
        Kind::Ellipse => Shape::Ellipse { rect: boxed(false) },
        Kind::Polygon => Shape::Polygon {
            rect: boxed(false),
            sides: opts.sides.unwrap_or(screengrabcraft_model::object::MIN_SIDES),
            star: opts.star.unwrap_or(false),
            corners: Vec::new(),
        },
        Kind::Pen => Shape::Pen { points: vec![start, now] },
        Kind::Highlight => Shape::highlight(boxed(false)),
        Kind::Text => Shape::Text { rect: boxed(false), text: String::new() },
        Kind::Callout => {
            // Pressed on what it points at, dragged to where its box goes: the tail's tip where
            // the drag began, the box where it is now (Shift turns the tail in steps of 45°).
            let tail = area.nearest(start);
            let rect = callout_box(tail, line_end(), image);
            Shape::Callout { rect, tail, text: String::new(), form: opts.form.unwrap_or_default(), tails: Vec::new() }
        }
        Kind::Step => Shape::step(now, step),
        Kind::Blur => Shape::Blur { rect: boxed(false) },
        Kind::Pixelate => Shape::Pixelate { rect: boxed(false) },
        Kind::Spotlight => Shape::Spotlight { rect: boxed(false), ellipse: false },
        Kind::Magnify => Shape::Magnify { rect: boxed(true) },
        Kind::Stamp => Shape::Stamp { rect: boxed(true), stamp: opts.stamp.unwrap_or_default() },
        Kind::Image => Shape::Rect { rect: boxed(false), radius: 0.0 },
    }
}

/// How far a callout has to be dragged from what it points at before its box comes out, in the
/// picture's pixels. A shorter drag is a click (the box placed the tool's way round the tail).
const CALLOUT_DRAG: f32 = 12.0;

/// The size of a new callout's box on a picture `w` by `h`.
fn callout_size(w: f32, h: f32) -> (f32, f32) {
    ((w * 0.25).clamp(160.0, 300.0).min(w), 80.0f32.min(h * 0.4))
}

/// The box of a callout pointing at `tail`, dragged out to `to`: the size a click makes, with the
/// side facing the tail at `to`, so the box comes out where the pointer is and the tail runs from
/// it back to where the drag began, and kept on the picture. Too short a drag gives an empty box
/// (`big_enough` then makes it a click).
fn callout_box(tail: Pt, to: Pt, image: (f32, f32)) -> Rect {
    let (w, h) = image;
    let (bw, bh) = callout_size(w, h);
    let d = to.sub(tail);
    let len = d.length();
    let usable = len.is_finite() && len >= CALLOUT_DRAG && bw.is_finite() && bh.is_finite() && bw > 0.0 && bh > 0.0;
    if !usable {
        return Rect::new(tail.x, tail.y, 0.0, 0.0);
    }
    let (ux, uy) = (d.x / len, d.y / len);
    // From the box's middle, the way back to the tail leaves the box at `to`.
    let t = (bw / 2.0 / ux.abs().max(1e-6)).min(bh / 2.0 / uy.abs().max(1e-6));
    let (cx, cy) = (to.x + ux * t, to.y + uy * t);
    let x = (cx - bw / 2.0).min(w - bw).max(0.0);
    let y = (cy - bh / 2.0).min(h - bh).max(0.0);
    Rect::new(x, y, bw, bh)
}

/// Whether a just-drawn shape is big enough to keep.
fn big_enough(shape: &Shape) -> bool {
    match shape {
        Shape::Arrow { from, to, .. } | Shape::Line { from, to, .. } => from.distance(*to) >= 4.0,
        Shape::Pen { points } => points.len() >= 2 && Rect::bounding(points).w.max(Rect::bounding(points).h) >= 2.0,
        Shape::Step { .. } => true,
        other => other.rect().is_some_and(|r| r.w >= 4.0 && r.h >= 4.0),
    }
}

fn cursor_for(h: Handle) -> CursorIcon {
    match h {
        Handle::TopLeft | Handle::BottomRight => CursorIcon::ResizeNwSe,
        Handle::TopRight | Handle::BottomLeft => CursorIcon::ResizeNeSw,
        Handle::Top | Handle::Bottom => CursorIcon::ResizeVertical,
        Handle::Left | Handle::Right => CursorIcon::ResizeHorizontal,
        _ => CursorIcon::Grab,
    }
}

fn crop_handles(r: Rect) -> Vec<(Handle, Pt)> {
    let c = r.center();
    vec![
        (Handle::TopLeft, r.min()),
        (Handle::Top, Pt::new(c.x, r.y)),
        (Handle::TopRight, Pt::new(r.right(), r.y)),
        (Handle::Right, Pt::new(r.right(), c.y)),
        (Handle::BottomRight, r.max()),
        (Handle::Bottom, Pt::new(c.x, r.bottom())),
        (Handle::BottomLeft, Pt::new(r.x, r.bottom())),
        (Handle::Left, Pt::new(r.x, c.y)),
    ]
}

impl Editor {
    /// The shape options the tool keeps (arrow heads, corner radius, a callout's form, the stamp,
    /// a round spotlight). A callout's tail is already where it goes.
    fn with_defaults(&self, shape: Shape) -> Shape {
        let kind = shape.kind();
        let opts = ShapeOptions {
            tail: None,
            round: if kind.family() == Kind::Rect { None } else { self.tool_options(kind).round },
            ..self.tool_options(kind)
        };
        opts.applied(shape)
    }

    /// The annotation under a picture point. Nothing is picked up outside the picture.
    fn object_under(&self, p: Pt) -> Option<ObjectId> {
        if !self.session.doc.bounds().contains(p) {
            return None;
        }
        self.session.doc.object_at(p, NEAR / self.view.scale())
    }

    /// The topmost shape with an inside under an image point, which the Fill tool fills (inside
    /// it as well as on its border, whether it has a fill yet or not).
    pub(crate) fn fillable_under(&self, p: Pt) -> Option<ObjectId> {
        if !self.session.doc.bounds().contains(p) {
            return None;
        }
        let tol = NEAR / self.view.scale();
        let solid = |o: &&screengrabcraft_model::Object| {
            o.shape.hit(
                &screengrabcraft_model::Style { fill: screengrabcraft_model::Color::WHITE, ..o.style },
                turn(p, o.shape.pivot(), -o.turn()),
                tol,
            )
        };
        self.session.doc.objects.iter().rev().filter(|o| has_inside(o.shape.kind())).find(solid).map(|o| o.id)
    }

    /// The handle of a selected annotation under a screen point (the turning handle of a box or
    /// a group among them).
    pub(crate) fn handle_at(&self, s: Pos2) -> Option<(ObjectId, Handle)> {
        let sel = self.session.selected();
        if let Some((_, knob)) = self.turn_handle()
            && self.view.to_screen(knob).distance(s) <= GRAB
        {
            return sel.first().map(|id| (*id, Handle::Rotate));
        }
        if sel.len() != 1 {
            return None;
        }
        let id = *sel.first()?;
        let o = self.session.doc.get(id)?;
        // A pen stroke has no box to pull: it's moved, not reshaped.
        if stroke_points(&o.shape).is_some() {
            return None;
        }
        // The nearest one in reach, so two handles close together (a small box) both work.
        nearest(o.handles(), |p| self.view.to_screen(p).distance(s)).map(|h| (id, h))
    }

    /// Where the selection turns round, and its turning handle (on the picture): above the top
    /// of a box, turned with it, or of a group's box. None for a line, a stroke, an effect
    /// that stays square, or several annotations that aren't one group.
    pub(crate) fn turn_handle(&self) -> Option<(Pt, Pt)> {
        let sel = self.session.selected();
        let doc = &self.session.doc;
        let up = TURN_REACH / self.view.scale();
        match sel.as_slice() {
            [one] => {
                let o = doc.get(*one)?;
                if !o.shape.turns() || o.group.is_some() && doc.with_groups(&[o.id]).len() > 1 {
                    return None;
                }
                let r = o.shape.rect()?;
                let c = o.shape.pivot();
                Some((c, turn(Pt::new(r.center().x, r.y - up), c, o.turn())))
            }
            [first, ..] => {
                let g = doc.get(*first)?.group?;
                if !sel.iter().all(|id| doc.get(*id).is_some_and(|o| o.group == Some(g))) {
                    return None;
                }
                let b = doc.bounds_of(&sel)?;
                Some((b.center(), Pt::new(b.center().x, b.y - up)))
            }
            [] => None,
        }
    }

    fn crop_handle_at(&self, s: Pos2) -> Option<Handle> {
        let r = self.crop?;
        nearest(crop_handles(r), |p| self.view.to_screen(p).distance(s))
    }

    /// Starts typing into a text annotation.
    pub(crate) fn start_editing(&mut self, id: ObjectId) {
        let Some(o) = self.session.doc.get(id) else { return };
        let Some(t) = o.shape.text() else { return };
        self.edit_buffer = t.to_string();
        self.editing = Some(id);
        self.session.select(vec![id]);
        self.session.begin("Type Text");
    }

    /// Stops typing. A text box left empty goes (there is nothing of it to see); a callout stays,
    /// with or without text, as a shape.
    pub(crate) fn stop_editing(&mut self) {
        let Some(id) = self.editing.take() else { return };
        self.spell.menu = None;
        self.spell.shown.clear();
        let empty = self.session.doc.get(id).is_none_or(|o| matches!(&o.shape, Shape::Text { text, .. } if text.trim().is_empty()));
        if empty {
            self.session.doc.remove(&[id]);
            self.session.selection.retain(|s| *s != id);
            self.session.touch();
        }
        self.session.commit();
    }

    /// Stops typing for a while, keeping the annotation however empty: its box is being
    /// reshaped, and typing goes on after (see `resume_editing`).
    fn pause_editing(&mut self) {
        self.spell.menu = None;
        if self.editing.take().is_some() {
            self.session.commit();
        }
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let key = (self.session.revision(), self.editing);
        if key == self.texture_key && !self.tiles.is_empty() {
            return;
        }
        let opts = Options { hide: Vec::new(), no_text: self.editing };
        let Some(pix) = self.renderer.render(&self.session.doc, &opts) else { return };
        let (w, h) = (pix.width(), pix.height());
        let max = ctx.input(|i| i.max_texture_side).clamp(512, 8192) as u32;
        let mut tiles = Vec::new();
        let mut y = 0;
        let mut n = 0;
        while y < h {
            let th = max.min(h - y);
            let mut x = 0;
            while x < w {
                let tw = max.min(w - x);
                let mut data = Vec::with_capacity(tw as usize * th as usize * 4);
                let stride = w as usize * 4;
                for row in y..y + th {
                    let s = row as usize * stride + x as usize * 4;
                    if let Some(part) = pix.data().get(s..s + tw as usize * 4) {
                        data.extend_from_slice(part);
                    }
                }
                let image = egui::ColorImage::from_rgba_premultiplied([tw as usize, th as usize], &data);
                let opts = TextureOptions {
                    magnification: egui::TextureFilter::Nearest,
                    minification: egui::TextureFilter::Linear,
                    ..TextureOptions::default()
                };
                let area = Rect::new(x as f32, y as f32, tw as f32, th as f32);
                // Keep the texture of a tile that is still there; upload anew otherwise.
                let texture = match self.tiles.get_mut(n) {
                    Some(t) if t.area == area => {
                        t.texture.set(image, opts);
                        t.texture.clone()
                    }
                    _ => ctx.load_texture(format!("picture-{n}"), image, opts),
                };
                tiles.push(Tile { texture, area });
                n += 1;
                x += tw;
            }
            y += th;
        }
        self.tiles = tiles;
        self.texture_key = key;
        // Kept for the eyedropper: the picture exactly as it is shown.
        self.shown = Some((w, h, pix.take()));
    }

    /// The colour shown at a picture point (annotations included), for the eyedropper.
    pub(crate) fn colour_at(&self, p: Pt) -> Option<screengrabcraft_model::Color> {
        let (w, h, data) = self.shown.as_ref()?;
        if !(p.x.is_finite() && p.y.is_finite()) || p.x < 0.0 || p.y < 0.0 {
            return None;
        }
        let (x, y) = (p.x.floor() as u64, p.y.floor() as u64);
        if x >= u64::from(*w) || y >= u64::from(*h) {
            return None;
        }
        let i = usize::try_from(y.checked_mul(u64::from(*w))?.checked_add(x)?.checked_mul(4)?).ok()?;
        let px = data.get(i..i.checked_add(4)?)?;
        let (r, g, b, a) = (px.first()?, px.get(1)?, px.get(2)?, px.get(3)?);
        // Stored with the colour multiplied by its alpha.
        let un = |v: u8| if *a == 0 { 0 } else { ((u16::from(v) * 255 + u16::from(*a) / 2) / u16::from(*a)).min(255) as u8 };
        Some(screengrabcraft_model::Color { r: un(*r), g: un(*g), b: un(*b), a: *a })
    }

    fn checker(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if let Some(t) = &self.checker {
            return t.id();
        }
        let t = Tokens::get(ctx);
        let (a, b) = (t.checker_a, t.checker_b);
        let img = egui::ColorImage::new([2, 2], vec![a, b, b, a]);
        let opts = TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            minification: egui::TextureFilter::Nearest,
            wrap_mode: egui::TextureWrapMode::Repeat,
            ..TextureOptions::default()
        };
        let handle = ctx.load_texture("checker", img, opts);
        let id = handle.id();
        self.checker = Some(handle);
        id
    }
}

/// Shows the canvas in the space left.
pub fn show(ed: &mut Editor, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
        let rect = ui.max_rect();
        let resp = ui.interact(rect, ui.id().with("canvas"), Sense::click_and_drag());
        ed.view.follow(rect, &ed.session.doc.base);
        // Moved to a screen of another density: fitted again too.
        if (ctx.pixels_per_point() - ed.view.ppp).abs() > 0.001 {
            ed.view.fit_pending = true;
        }
        ed.view.ppp = ctx.pixels_per_point();
        // Fitted once the canvas has its real size (a browser lays the page out after the first frame).
        if ed.view.fit_pending && rect.width() >= 120.0 && rect.height() >= 120.0 {
            ed.view.fit(ed.session.doc.width(), ed.session.doc.height());
        }
        if ed.theme_changed(&ctx) {
            ed.checker = None;
        }
        ed.upload(&ctx);
        // The right button puts the eyedropper away rather than open the menu.
        let picking = crate::eyedropper::active(&ctx) || ed.edit_text.picking();
        // Snapping is for a move under way.
        if !matches!(ed.drag, Some(Drag::Move { .. })) {
            ed.snap = None;
            ed.snap_lines.clear();
        }
        input(ed, ui, &resp);
        if !picking {
            context_menu(ed, &ctx, &resp);
        }
        crate::playback::show(ed, &ctx, rect);
        paint(ed, ui, rect);
        crate::guides::paint_snapped(ed, ui, rect);
        crate::guides::show(ed, ui, rect);
        crate::edit_text::paint(ed, ui, resp.hover_pos());
        paint_polygon_draft(ed, ui, resp.hover_pos());
        text_editor(ed, ui);
    });
}

fn input(ed: &mut Editor, ui: &mut Ui, resp: &egui::Response) {
    let ctx = ui.ctx().clone();
    let hover = resp.hover_pos();
    ed.pointer_px =
        hover.map(|p| ed.view.to_image(p)).filter(|p| ed.session.doc.bounds().contains(*p)).map(|p| (p.x.floor() as i32, p.y.floor() as i32));
    // Zoom with Ctrl and the wheel (or a pinch), scroll to pan.
    if resp.hovered() {
        let (zoom, scroll) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta()));
        if (zoom - 1.0).abs() > 0.001 {
            ed.view.zoom_by(zoom, hover);
        } else if scroll != egui::Vec2::ZERO {
            let s = ed.view.scale();
            ed.view.center = Pt::new(ed.view.center.x - scroll.x / s, ed.view.center.y - scroll.y / s);
        }
    }
    let (shift, space, middle) = ctx.input(|i| (i.modifiers.shift, i.key_down(egui::Key::Space), i.pointer.middle_down()));
    let press = ctx.input(|i| i.pointer.press_origin());
    // A click on the picture is a choice of its own: what Select All chose is over.
    if resp.hovered() && ctx.input(|i| i.pointer.primary_pressed()) {
        ed.everything = None;
    }

    // Panning: the middle button, Space with the left one, or the Hand tool's left one.
    if let Some(Drag::Pan { last }) = ed.drag.clone() {
        if let Some(now) = ctx.input(|i| i.pointer.latest_pos()) {
            let s = ed.view.scale();
            ed.view.center = Pt::new(ed.view.center.x - (now.x - last.x) / s, ed.view.center.y - (now.y - last.y) / s);
            ed.drag = Some(Drag::Pan { last: now });
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            ed.drag = None;
        }
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        return;
    }
    let hand = ed.tool == Tool::Hand && ctx.input(|i| i.pointer.primary_pressed());
    if resp.hovered() && (middle || hand || (space && ctx.input(|i| i.pointer.primary_down()))) && ed.drag.is_none() {
        if let Some(p) = ctx.input(|i| i.pointer.latest_pos()) {
            ed.drag = Some(Drag::Pan { last: p });
        }
        return;
    }
    if (space || ed.tool == Tool::Hand) && resp.hovered() {
        ctx.set_cursor_icon(CursorIcon::Grab);
    }

    // ---- Edit Text in the Picture: while its lines are offered, a click picks one ----
    if crate::edit_text::input(ed, &ctx, resp) {
        return;
    }
    if polygon_input(ed, &ctx, resp) {
        return;
    }

    // ---- the eyedropper: while it's out, a click on the picture takes the colour there and
    // nothing else happens; Esc or the right button puts it away ----
    if crate::eyedropper::active(&ctx) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || resp.secondary_clicked() {
            crate::eyedropper::cancel(&ctx);
            return;
        }
        if let Some(h) = hover
            && resp.hovered()
        {
            let at = ed.view.to_image(h);
            let colour = ed.colour_at(at);
            match colour {
                Some(c) => {
                    ctx.set_cursor_icon(CursorIcon::None);
                    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tool-pointer")));
                    // The colour under the tip, beside the eyedropper.
                    let swatch = egui::Rect::from_min_size(h + vec2(14.0, 6.0), vec2(22.0, 22.0));
                    p.rect_filled(swatch, 4.0, crate::to_color32(c));
                    p.rect_stroke(swatch, 4.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
                    p.rect_stroke(swatch.expand(1.5), 5.0, Stroke::new(1.0, Color32::from_black_alpha(200)), StrokeKind::Outside);
                    crate::icons::paint_pointer(&p, h, crate::icons::Icon::Eyedropper, POINTER);
                    if resp.clicked_by(egui::PointerButton::Primary) || resp.drag_stopped_by(egui::PointerButton::Primary) {
                        let pixel = (at.x >= 0.0 && at.y >= 0.0).then(|| (at.x.floor() as u32, at.y.floor() as u32));
                        crate::eyedropper::picked_at(&ctx, c, pixel);
                    }
                }
                None => ctx.set_cursor_icon(CursorIcon::NotAllowed),
            }
        }
        return;
    }

    let to_img = |p: Pos2, v: &View| v.to_image(p);
    let image_size = (ed.session.doc.width() as f32, ed.session.doc.height() as f32);

    // ---- cursor ----
    if let Some(h) = hover
        && ed.drag.is_none()
    {
        let on_picture = ed.session.doc.bounds().contains(to_img(h, &ed.view));
        let cursor = match ed.tool {
            Tool::Hand => CursorIcon::Grab,
            Tool::Measure if on_picture => CursorIcon::Crosshair,
            Tool::Measure => CursorIcon::Default,
            Tool::Select | Tool::Favorites => {
                if ed.area.is_some_and(|a| a.contains(to_img(h, &ed.view))) {
                    CursorIcon::Move
                } else if let Some((_, handle)) = ed.handle_at(h) {
                    cursor_for(handle)
                } else if ed.object_under(to_img(h, &ed.view)).is_some() {
                    CursorIcon::Move
                } else {
                    CursorIcon::Default
                }
            }
            Tool::Crop => match ed.crop_handle_at(h) {
                Some(handle) => cursor_for(handle),
                None if !on_picture => CursorIcon::Default,
                None if ed.crop.is_some_and(|c| c != ed.session.doc.bounds() && c.contains(to_img(h, &ed.view))) => CursorIcon::Move,
                None => CursorIcon::Crosshair,
            },
            Tool::CutOut if on_picture && ed.settings.cut_out.rows => CursorIcon::ResizeRow,
            Tool::CutOut if on_picture => CursorIcon::ResizeColumn,
            Tool::CutOut => CursorIcon::Default,
            // Inside the selected area (or on the piece taken out of it) a drag moves it.
            Tool::Area if ed.area.is_some_and(|a| a.contains(to_img(h, &ed.view))) => CursorIcon::Move,
            Tool::Area if ed.handle_at(h).is_some() => ed.handle_at(h).map(|(_, handle)| cursor_for(handle)).unwrap_or(CursorIcon::Crosshair),
            Tool::Area if ed.object_under(to_img(h, &ed.view)).is_some_and(|id| ed.session.selected().contains(&id)) => CursorIcon::Move,
            Tool::Area if on_picture => CursorIcon::Crosshair,
            Tool::Area => CursorIcon::Default,
            // The pail is drawn as the pointer, its drop on the spot that's filled.
            Tool::Fill if on_picture => {
                if resp.hovered() {
                    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tool-pointer")));
                    crate::icons::paint_pointer(&p, h, crate::icons::Icon::Fill, POINTER);
                }
                CursorIcon::None
            }
            Tool::Fill => CursorIcon::Default,
            // The eraser's size round the pointer.
            Tool::Eraser if on_picture => {
                if resp.hovered() {
                    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tool-pointer")));
                    let r = (ed.eraser_width * ed.view.scale() / 2.0).max(2.0);
                    p.circle_stroke(h, r, Stroke::new(2.5, Color32::from_black_alpha(160)));
                    p.circle_stroke(h, r, Stroke::new(1.0, Color32::WHITE));
                }
                CursorIcon::Crosshair
            }
            Tool::Eraser => CursorIcon::Default,
            // What a press does: a handle reshapes, an annotation moves, elsewhere draws.
            Tool::Draw(_) if ed.handle_at(h).is_some() => ed.handle_at(h).map(|(_, handle)| cursor_for(handle)).unwrap_or(CursorIcon::Crosshair),
            Tool::Draw(k) if k != Kind::Pen && ed.object_under(to_img(h, &ed.view)).is_some() => CursorIcon::Move,
            Tool::Draw(_) if !on_picture => CursorIcon::Default,
            Tool::Draw(Kind::Text) => CursorIcon::Text,
            Tool::Draw(_) => CursorIcon::Crosshair,
        };
        if resp.hovered() {
            ctx.set_cursor_icon(cursor);
        }
    }
    // While a drag goes on, the cursor stays what it was when it started: the arrows of the
    // handle being pulled, or the hand of what's being moved.
    match &ed.drag {
        Some(Drag::Handle { handle, .. }) => ctx.set_cursor_icon(cursor_for(*handle)),
        Some(Drag::CropHandle { handle }) => ctx.set_cursor_icon(cursor_for(*handle)),
        Some(Drag::Move { .. } | Drag::CropMove { .. } | Drag::Rotate { .. }) => ctx.set_cursor_icon(CursorIcon::Grabbing),
        _ => {}
    }

    // ---- double click: type into text ----
    if resp.double_clicked()
        && ed.tool != Tool::Fill
        && let Some(p) = hover
        && let Some(id) = ed.object_under(to_img(p, &ed.view))
        && ed.session.doc.get(id).is_some_and(|o| o.shape.text().is_some())
    {
        ed.stop_editing();
        ed.start_editing(id);
        return;
    }

    // ---- a press and drag ----
    if resp.drag_started_by(egui::PointerButton::Primary) {
        // Pulling a handle of the box being typed into reshapes it, and the typing goes on after
        // (a callout or a text box just drawn has no text yet); any other drag ends the typing.
        let typed = ed.editing.filter(|e| press.and_then(|p| ed.handle_at(p)).is_some_and(|(id, _)| id == *e));
        match typed {
            Some(id) => {
                ed.pause_editing();
                ed.resume_editing = Some(id);
            }
            None => ed.stop_editing(),
        }
        let Some(start_s) = press else { return };
        let start = to_img(start_s, &ed.view);
        // Nothing starts outside the picture, though a handle on its edge is still a handle.
        let on_handle = if ed.tool == Tool::Crop { ed.crop_handle_at(start_s).is_some() } else { ed.handle_at(start_s).is_some() };
        if !ed.session.doc.bounds().contains(start) && !on_handle {
            return;
        }
        match ed.tool {
            Tool::Select | Tool::Favorites => {
                if lift_area(ed, &ctx, start) {
                    // Inside an area of the picture selected: that part of it is moved.
                } else if let Some((id, handle)) = ed.handle_at(start_s) {
                    ed.area = None;
                    grab_handle(ed, id, handle, start);
                } else if let Some(id) = ed.object_under(start) {
                    ed.area = None;
                    let mut sel = ed.session.selected();
                    if !sel.contains(&id) {
                        sel = if shift {
                            let mut s = sel;
                            s.push(id);
                            s
                        } else {
                            vec![id]
                        };
                        ed.session.select(sel.clone());
                    }
                    ed.session.begin("Move");
                    ed.drag = Some(Drag::Move { ids: ed.session.selected(), last: start });
                } else {
                    ed.drag = Some(Drag::Rubber { start, now: start });
                }
            }
            Tool::Crop => {
                // While the frame is still the whole picture, a drag draws a new one.
                let whole = ed.crop.is_none_or(|c| c == ed.session.doc.bounds());
                if let Some(handle) = ed.crop_handle_at(start_s) {
                    ed.drag = Some(Drag::CropHandle { handle });
                } else if !whole && ed.crop.is_some_and(|c| c.contains(start)) {
                    ed.drag = Some(Drag::CropMove { last: start });
                } else {
                    ed.drag = Some(Drag::CropNew { start });
                }
            }
            Tool::CutOut => ed.drag = Some(Drag::CutNew { start, now: start }),
            Tool::Measure => {
                ed.measured = None;
                ed.drag = Some(Drag::Measure { start, now: start });
            }
            // The Hand tool's press pans (above), so it never gets here.
            Tool::Hand => {}
            // A fill happens where the button went down; moving on before letting go is no drag.
            Tool::Fill => fill_at(ed, &ctx, start),
            Tool::Eraser => ed.drag = Some(Drag::Erase { points: vec![start] }),
            Tool::Area => {
                if lift_area(ed, &ctx, start) {
                    // Inside the selected area: that part of the picture is moved.
                } else if let Some((id, handle)) = ed.handle_at(start_s) {
                    // A piece taken out is resized by its handles, and moved again by a drag.
                    grab_handle(ed, id, handle, start);
                } else if let Some(id) = ed.object_under(start).filter(|id| ed.session.selected().contains(id)) {
                    ed.session.begin("Move");
                    ed.drag = Some(Drag::Move { ids: vec![id], last: start });
                } else {
                    ed.area = None;
                    ed.session.select(Vec::new());
                    ed.chosen = None;
                    match ed.area_mode {
                        crate::selection::AreaMode::Freehand => ed.drag = Some(Drag::AreaFree { points: vec![start] }),
                        // The wand takes a colour where the press was; moving on is no drag.
                        crate::selection::AreaMode::Wand => ed.select_by_colour(start),
                        _ => ed.drag = Some(Drag::AreaNew { start }),
                    }
                }
            }
            Tool::Draw(kind) => {
                // Starting on a handle of the selected annotation reshapes it instead.
                if let Some((id, handle)) = ed.handle_at(start_s) {
                    grab_handle(ed, id, handle, start);
                    return;
                }
                // Starting on an annotation picks it up and moves it, whatever the tool, as a
                // click selects it. Pen strokes are drawn over things, so they always draw.
                if kind != Kind::Pen
                    && let Some(id) = ed.object_under(start)
                {
                    ed.session.select(vec![id]);
                    ed.session.begin("Move");
                    ed.drag = Some(Drag::Move { ids: ed.session.selected(), last: start });
                    return;
                }
                // A picture of your own from the stamp library: placed, and moved by the drag.
                if kind == Kind::Stamp && ed.own_stamp.is_some() {
                    if let Some(id) = crate::stamps::place(ed, &ctx, start) {
                        ed.drag = Some(Drag::Move { ids: vec![id], last: start });
                    }
                    return;
                }
                let step = ed.session.doc.next_step_number(ed.tool_options(Kind::Step).labels.unwrap_or_default());
                let shape = ed.with_defaults(shape_for(kind, start, start, false, ed.tool_options(kind), step, image_size));
                let style = ed.tool_style(kind);
                ed.session.begin(&format!("Draw {}", kind.label()));
                match ed.session.doc.add(shape, style) {
                    Ok(id) => {
                        ed.session.select(vec![id]);
                        ed.drag = Some(Drag::Create { id, kind, start });
                    }
                    Err(e) => {
                        ed.session.cancel();
                        ed.error(&ctx, e.to_string());
                    }
                }
            }
        }
    }

    if let Some(now_s) = ctx.input(|i| i.pointer.latest_pos())
        && ed.drag.is_some()
        && resp.dragged()
    {
        let now = to_img(now_s, &ed.view);
        let bounds = ed.session.doc.bounds();
        let inside = bounds.nearest(now);
        match ed.drag.clone() {
            Some(Drag::Create { id, kind, start }) => {
                let (opts, step) = (
                    ed.tool_options(kind),
                    ed.session.doc.get(id).and_then(|o| if let Shape::Step { number, .. } = o.shape { Some(number) } else { None }).unwrap_or(1),
                );
                let fresh = ed.with_defaults(shape_for(kind, start, inside, shift, opts, step, image_size));
                if let Some(o) = ed.session.doc.get_mut(id) {
                    match (&mut o.shape, kind) {
                        (Shape::Pen { points }, _) => {
                            if points.last().is_none_or(|l| l.distance(inside) * ed.view.scale() >= 1.5)
                                && points.len() < screengrabcraft_model::object::MAX_POINTS
                            {
                                points.push(inside);
                            }
                        }
                        (shape, _) => *shape = fresh,
                    }
                }
                // A step's badge is round its centre: all of it stays on the picture.
                if kind == Kind::Step {
                    ed.session.doc.bring_inside(id);
                }
                ed.session.touch();
            }
            Some(Drag::Move { ids, last }) => {
                // Snapping on: where they go is worked out from where they began and how far the
                // pointer has gone, then their edges or middle put on a line within reach.
                let step = now.sub(last);
                let snapped = if ed.settings.no_snap {
                    None
                } else {
                    let origin = ed.session.doc.bounds_of(&ids);
                    let st = match (ed.snap, origin) {
                        (Some(st), _) => Some(st),
                        (None, Some(origin)) => Some(crate::guides::SnapState { origin, raw: Pt::ZERO, applied: Pt::ZERO }),
                        (None, None) => None,
                    };
                    st.map(|mut st| {
                        st.raw = st.raw.add(step);
                        let (xs, ys) = crate::guides::lines(ed);
                        let reach = crate::guides::SNAP / ed.view.scale().max(0.01);
                        let (extra, lines) = crate::guides::snap(st.origin.translate(st.raw), &xs, &ys, reach);
                        ed.snap_lines = lines;
                        (st, st.raw.add(extra).sub(st.applied))
                    })
                };
                // Free to go off the picture (within reach): it grows to hold them, see-through
                // where it is new, as far as they go.
                let want = snapped.map_or(step, |(_, d)| d);
                let d = ed.session.doc.limit_move_near(&ids, want, screengrabcraft_model::document::MAX_GROW);
                for id in &ids {
                    if let Some(o) = ed.session.doc.get_mut(*id) {
                        o.shape.translate(d);
                    }
                }
                // Snapping keeps count of the pointer itself; otherwise the pointer's hold on them does.
                let mut last = match snapped {
                    Some((mut st, _)) => {
                        st.applied = st.applied.add(d);
                        ed.snap = Some(st);
                        now
                    }
                    None => last.add(d),
                };
                let (w, h) = (ed.session.doc.width() as f32, ed.session.doc.height() as f32);
                if let Some(shift) = ed.session.doc.bounds_of(&ids).and_then(|area| ed.session.doc.grow_to(area)) {
                    last = last.add(shift);
                    ed.picture_moved(shift);
                    // What it was before it grew, to cut back to if the growth is not needed after all.
                    ed.grown = Some(ed.grown.map_or(Rect::new(shift.x, shift.y, w, h), |r| r.translate(shift)));
                }
                ed.drag = Some(Drag::Move { ids, last });
                ed.session.touch();
            }
            Some(Drag::Handle { id, handle }) => {
                if let Some(o) = ed.session.doc.get_mut(id) {
                    let style = o.style;
                    let mut reshaped = o.clone();
                    // A turned box follows the pointer itself (its corners may be off the picture).
                    reshaped.drag_handle(handle, if o.turn() == 0.0 { inside } else { now }, shift);
                    // Text boxes keep room for their text.
                    if let Shape::Text { rect, text: body } = &mut reshaped.shape {
                        let need = text::fit_box(body, &style, rect.min(), Some(rect.w));
                        rect.h = rect.h.max(need.h);
                    }
                    // Keeping proportions or room for text can reach past the pointer: it stops at
                    // the edge. An annotation already over it (an old project, a crop) stays free.
                    if bounds.encloses(reshaped.extent()) || !bounds.encloses(o.extent()) || o.turn() != 0.0 {
                        o.shape = reshaped.shape;
                    }
                }
                ed.session.touch();
            }
            Some(Drag::Rotate { ids, pivot, start, before }) => {
                let mut by = angle_to(pivot, now) - angle_to(pivot, start);
                // Shift: in steps, of the box's own turn when it's one box.
                if shift {
                    let base = match before.as_slice() {
                        [one] => one.turn(),
                        _ => 0.0,
                    };
                    by = ((base + by) / TURN_STEP).round() * TURN_STEP - base;
                }
                for o in &before {
                    if let Some(slot) = ed.session.doc.get_mut(o.id) {
                        *slot = o.clone();
                    }
                }
                ed.session.doc.rotate_objects(&ids, by, pivot);
                ed.session.touch();
            }
            Some(Drag::AreaFree { mut points }) => {
                if points.last().is_none_or(|l| l.distance(inside) * ed.view.scale() >= 2.0)
                    && points.len() < screengrabcraft_render::region::MAX_OUTLINE
                {
                    points.push(inside);
                }
                ed.area = Rect::bounding(&points).intersect(bounds);
                ed.chosen = ed.area.map(|bbox| crate::selection::Chosen {
                    bbox,
                    rect: bbox,
                    shape: screengrabcraft_render::region::AreaShape::Freehand { points: points.clone() },
                    invert: false,
                });
                ed.drag = Some(Drag::AreaFree { points });
            }
            Some(Drag::Erase { mut points }) => {
                if points.last().is_none_or(|l| l.distance(now) * ed.view.scale() >= 1.5)
                    && points.len() < screengrabcraft_render::region::MAX_OUTLINE
                {
                    points.push(now);
                }
                ed.drag = Some(Drag::Erase { points });
            }
            Some(Drag::Rubber { start, .. }) => ed.drag = Some(Drag::Rubber { start, now: inside }),
            Some(Drag::CutNew { start, .. }) => ed.drag = Some(Drag::CutNew { start, now: inside }),
            Some(Drag::Measure { start, .. }) => {
                // Shift keeps it level, upright or at a step of 15°.
                let end = if shift { bounds.stop_at_edge(start, snap_angle(start, now)) } else { inside };
                ed.drag = Some(Drag::Measure { start, now: end });
            }
            Some(Drag::CropNew { start }) => {
                let end = if shift { square_from(start, now) } else { now };
                ed.crop = Rect::from_points(start, end).intersect(bounds);
            }
            Some(Drag::AreaNew { start }) => {
                let end = if shift { square_from(start, now) } else { now };
                ed.area = Rect::from_points(start, end).intersect(bounds);
                ed.chosen = match (ed.area_mode, ed.area) {
                    (crate::selection::AreaMode::Ellipse, Some(bbox)) => Some(crate::selection::Chosen {
                        bbox,
                        rect: Rect::from_points(start, end),
                        shape: screengrabcraft_render::region::AreaShape::Ellipse,
                        invert: false,
                    }),
                    _ => None,
                };
            }
            Some(Drag::CropHandle { handle }) => {
                if let Some(c) = ed.crop {
                    ed.crop = handle.drag_rect(c, now, shift).intersect(bounds);
                }
            }
            Some(Drag::CropMove { last }) => {
                if let Some(c) = ed.crop {
                    let d = now.sub(last);
                    let mut moved = c.translate(d);
                    moved.x = moved.x.clamp(0.0, (bounds.w - moved.w).max(0.0));
                    moved.y = moved.y.clamp(0.0, (bounds.h - moved.h).max(0.0));
                    ed.crop = Some(moved);
                }
                ed.drag = Some(Drag::CropMove { last: now });
            }
            _ => {}
        }
    }

    if resp.drag_stopped() {
        let resume = ed.resume_editing.take();
        match ed.drag.take() {
            Some(Drag::Handle { id, .. }) if resume == Some(id) => {
                ed.session.commit();
                ed.start_editing(id);
            }
            Some(Drag::Create { id, kind, start }) => {
                let keep = ed.session.doc.get(id).is_some_and(|o| big_enough(&o.shape));
                if keep {
                    // A text box dragged out gets its text typed at once.
                    if matches!(kind, Kind::Text | Kind::Callout) {
                        if let Some(o) = ed.session.doc.get_mut(id)
                            && let Shape::Text { rect, .. } = &mut o.shape
                        {
                            rect.h = rect.h.max(text::fit_box("", &o.style, rect.min(), Some(rect.w)).h);
                        }
                        ed.session.doc.bring_inside(id);
                        ed.session.commit();
                        ed.start_editing(id);
                    } else {
                        ed.session.commit();
                        // A pen stroke is left as drawn, as on paper: not selected, so nothing
                        // is drawn over it and the next stroke can follow. A highlight is a box,
                        // left selected as a shape is, to resize or move at once.
                        if kind == Kind::Pen {
                            ed.session.select(Vec::new());
                        }
                    }
                } else {
                    ed.session.cancel();
                    // Too small to be a drag: treat it as a click, where it began (the press is
                    // forgotten once the button is up).
                    let at = press.or_else(|| Some(ed.view.to_screen(start)));
                    click(ed, &ctx, at, shift);
                }
            }
            Some(Drag::Rotate { ids, .. }) => {
                // A corner turned past the edge: the picture grows to hold it, as a move does.
                if let Some(shift) = ed.session.doc.bounds_of(&ids).and_then(|area| ed.session.doc.grow_to(area)) {
                    ed.picture_moved(shift);
                }
                ed.session.commit();
            }
            Some(Drag::Move { .. }) | Some(Drag::Handle { .. }) => {
                // Let go: the picture keeps only the growth that is needed for where things are now.
                if let Some(keep) = ed.grown.take()
                    && let Some(shift) = ed.session.doc.shrink_to(keep)
                {
                    ed.picture_moved(shift);
                }
                ed.session.commit()
            }
            Some(Drag::CutNew { start, now }) => cut_strip(ed, &ctx, start, now),
            Some(Drag::Measure { start, now }) => {
                if start.distance(now) >= 1.0 {
                    ed.measured = Some((start, now));
                    if ed.settings.measure.keep {
                        keep_measurement(ed, &ctx);
                    }
                }
            }
            Some(Drag::AreaFree { points }) => {
                // Round too little to be an area: none.
                if points.len() < 3 || ed.area.is_some_and(|a| a.w < 2.0 || a.h < 2.0) {
                    ed.area = None;
                    ed.chosen = None;
                }
            }
            Some(Drag::Erase { points }) => ed.erase_along(&ctx, &points),
            // Too small to be an area: none.
            Some(Drag::AreaNew { .. }) => {
                if ed.area.is_some_and(|a| a.w < 2.0 || a.h < 2.0) {
                    ed.area = None;
                }
            }
            Some(Drag::Rubber { start, now }) => {
                let area = Rect::from_points(start, now);
                let mut ids = ed.session.doc.objects_in(area);
                ed.chosen = None;
                // Round no annotation, it selects that part of the picture itself, as the
                // Selection tool does: to move, copy, cut, delete or crop to.
                if ids.is_empty() && !shift {
                    ed.area = area.intersect(ed.session.doc.bounds()).filter(|a| a.w >= 2.0 && a.h >= 2.0);
                }
                if shift {
                    let mut sel = ed.session.selected();
                    sel.extend(ids);
                    ids = sel;
                }
                ed.session.select(ids);
            }
            _ => {}
        }
    } else if resp.clicked_by(egui::PointerButton::Primary) && ed.drag.is_none() && !resp.double_clicked() {
        click(ed, &ctx, press.or(hover), shift);
    }
}

/// Whether a kind is a shape with an inside to fill.
fn has_inside(kind: Kind) -> bool {
    matches!(kind, Kind::Rect | Kind::Ellipse | Kind::Polygon | Kind::Callout | Kind::Text | Kind::Step | Kind::Stamp)
}

/// The strip a Cut Out drag from `start` to `now` takes out: all the way down the picture
/// (columns) or across it (rows), in whole pixels; none if it's under a pixel.
pub fn cut_strip_rect(bounds: Rect, start: Pt, now: Pt, rows: bool) -> Option<Rect> {
    let (a, b, len) = if rows { (start.y, now.y, bounds.h) } else { (start.x, now.x, bounds.w) };
    let (lo, hi) = (a.min(b).clamp(0.0, len).round(), a.max(b).clamp(0.0, len).round());
    if hi - lo < 1.0 {
        return None;
    }
    Some(if rows { Rect::new(0.0, lo, bounds.w, hi - lo) } else { Rect::new(lo, 0.0, hi - lo, bounds.h) })
}

/// Cut Out at the end of a drag: the strip chosen is taken out and the rest joined, as the
/// tool's settings say. One undo step.
fn cut_strip(ed: &mut Editor, ctx: &egui::Context, start: Pt, now: Pt) {
    let rows = ed.settings.cut_out.rows;
    let Some(strip) = cut_strip_rect(ed.session.doc.bounds(), start, now, rows) else { return };
    let (from, to) = if rows { (strip.y, strip.y + strip.h) } else { (strip.x, strip.x + strip.w) };
    let edge = ed.settings.cut_out.edge.name();
    if ed.run(ctx, "image.cutOut", serde_json::json!({"from": from, "to": to, "rows": rows, "edge": edge})).is_some() {
        ed.area = None;
    }
}

/// The Fill tool at an image point: a shape with an inside there takes the colour as its fill;
/// anywhere else, the area of the picture round the pixel does.
/// The last measurement kept on the picture: a dimension line and its length (the command
/// `object.measure`), in the Measure tool's colour.
pub(crate) fn keep_measurement(ed: &mut Editor, ctx: &egui::Context) {
    let Some((a, b)) = ed.measured.take() else { return };
    let colour = ed.settings.measure.color.to_hex();
    ed.run(ctx, "object.measure", serde_json::json!({"from": {"x": a.x, "y": a.y}, "to": {"x": b.x, "y": b.y}, "color": colour}));
    // The Measure tool stays in charge: the panel keeps reading out what is measured.
    if ed.tool == Tool::Measure {
        ed.session.select(Vec::new());
    }
}

/// A measurement on the screen: the line, a bar at each end, and its length by the far end.
fn paint_measurement(ed: &Editor, painter: &egui::Painter, a: Pt, b: Pt) {
    let (sa, sb) = (ed.view.to_screen(a), ed.view.to_screen(b));
    let ink = crate::to_color32(ed.settings.measure.color.with_alpha(255));
    let d = sb - sa;
    let n = if d.length() > 0.5 { vec2(-d.y, d.x).normalized() * 6.0 } else { vec2(0.0, 6.0) };
    painter.line_segment([sa, sb], Stroke::new(3.5, Color32::from_black_alpha(120)));
    painter.line_segment([sa, sb], Stroke::new(1.5, ink));
    for e in [sa, sb] {
        painter.line_segment([e - n, e + n], Stroke::new(1.5, ink));
    }
    let text = format!(
        "{}  ({:.0} across, {:.0} down, {:.0}°)",
        screengrabcraft_engine::measure::length_text(a, b),
        (b.x - a.x).abs(),
        (b.y - a.y).abs(),
        screengrabcraft_engine::measure::angle(a, b)
    );
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), Color32::WHITE);
    let at = sb + vec2(12.0, 10.0);
    let bg = egui::Rect::from_min_size(at, galley.size() + vec2(12.0, 6.0));
    painter.rect_filled(bg, 4.0, Color32::from_black_alpha(180));
    painter.galley(bg.min + vec2(6.0, 3.0), galley, Color32::WHITE);
}

fn fill_at(ed: &mut Editor, ctx: &egui::Context, p: Pt) {
    let fill = ed.settings.fill;
    let colour = fill.color.to_hex();
    // The gradient goes too (none takes a shape's away).
    let gradient = serde_json::to_value(fill.gradient).unwrap_or(serde_json::Value::Null);
    if let Some(id) = ed.fillable_under(p) {
        ed.run(ctx, "object.update", serde_json::json!({"id": id.0, "style": {"fill": colour, "gradient": gradient}}));
    } else if ed.session.doc.bounds().contains(p) {
        let mut params = serde_json::json!({"x": p.x.floor(), "y": p.y.floor(), "color": colour, "tolerance": fill.tolerance});
        if !fill.gradient.is_none() {
            params["gradient"] = gradient;
        }
        ed.run(ctx, "image.fill", params);
    }
}

/// A click (no drag) on the canvas.
/// A drag starting inside the area of the picture selected: that part of the picture comes out
/// as a piece of its own (the command `image.lift`), and the drag moves it. False when the drag
/// starts elsewhere.
fn lift_area(ed: &mut Editor, ctx: &egui::Context, start: Pt) -> bool {
    let Some(mut params) = ed.area.filter(|a| a.contains(start)).and_then(|_| ed.area_params()) else { return false };
    // Where it was: see-through, or filled from round it (as the Selection tool's panel says).
    if ed.settings.fill_lifted {
        params["fill"] = serde_json::json!(true);
    }
    ed.area = None;
    if let Some(id) = ed.run(ctx, "image.lift", params).and_then(|out| out.get("id").and_then(serde_json::Value::as_u64)) {
        let id = ObjectId(id);
        ed.session.select(vec![id]);
        ed.session.begin("Move");
        ed.drag = Some(Drag::Move { ids: vec![id], last: start });
    }
    true
}

/// The Shape tool drawing a polygon of points clicked one by one: each click puts a corner down,
/// a double click (or a click on the first corner, or Enter) closes it, Backspace takes the last
/// back and Esc lets it go. A press on an annotation before the first corner picks it up, as with
/// any tool. True when it took the pointer. (Enter, Backspace and Esc are the editor's keys.)
fn polygon_input(ed: &mut Editor, ctx: &egui::Context, resp: &egui::Response) -> bool {
    if ed.tool != Tool::Draw(Kind::Polygon) || !ed.polygon_points {
        return false;
    }
    if ed.polygon_draft.is_empty()
        && let Some(p) = ctx.input(|i| i.pointer.press_origin())
        && ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
        && (ed.handle_at(p).is_some() || ed.object_under(ed.view.to_image(p)).is_some())
    {
        return false;
    }
    if resp.hovered() {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
    }
    if resp.clicked_by(egui::PointerButton::Primary)
        && let Some(h) = resp.interact_pointer_pos()
    {
        // A double click (its second click where the first put the last corner) closes it;
        // quick clicks elsewhere are corners.
        let last = ed.polygon_draft.last().map(|l| ed.view.to_screen(*l));
        if resp.double_clicked() && last.is_some_and(|l| l.distance(h) <= GRAB) {
            close_polygon(ed, ctx);
            return true;
        }
        let p = ed.view.to_image(h);
        let first = ed.polygon_draft.first().map(|f| ed.view.to_screen(*f));
        if ed.polygon_draft.len() >= 3 && first.is_some_and(|f| f.distance(h) <= GRAB) {
            close_polygon(ed, ctx);
        } else if ed.session.doc.bounds().contains(p) && ed.polygon_draft.len() < screengrabcraft_model::object::MAX_CORNERS {
            ed.stop_editing();
            ed.session.select(Vec::new());
            ed.polygon_draft.push(p);
        }
    }
    true
}

/// The polygon clicked out, added (with the Shape tool's look); fewer than three corners, let go.
pub(crate) fn close_polygon(ed: &mut Editor, ctx: &egui::Context) {
    let points = std::mem::take(&mut ed.polygon_draft);
    let Some(shape) = screengrabcraft_model::object::polygon_through(&points) else {
        ed.toast(ctx, "A polygon needs three corners or more");
        return;
    };
    let mut object = serde_json::to_value(shape).unwrap_or_default();
    object["style"] = serde_json::to_value(ed.tool_style(Kind::Polygon)).unwrap_or_default();
    ed.run(ctx, "object.add", serde_json::json!({ "object": object }));
}

/// The corners clicked so far, joined, and on to the pointer.
fn paint_polygon_draft(ed: &Editor, ui: &Ui, hover: Option<Pos2>) {
    if ed.polygon_draft.is_empty() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let painter = ui.painter();
    let mut pts: Vec<Pos2> = ed.polygon_draft.iter().map(|p| ed.view.to_screen(*p)).collect();
    pts.extend(hover);
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, t.handle)));
    for p in pts.iter().take(ed.polygon_draft.len()) {
        painter.circle_filled(*p, 4.0, Color32::WHITE);
        painter.circle_stroke(*p, 4.0, Stroke::new(1.5, t.handle));
    }
}

/// The menu a right-click on the picture opens: what can be done with the area of the picture
/// selected, or with the annotations selected (Flatten among it), and Flatten All.
fn context_menu(ed: &mut Editor, ctx: &egui::Context, resp: &egui::Response) {
    // A right-click on an annotation picks it first, unless it's inside the area selected.
    if resp.secondary_clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let at = ed.view.to_image(p);
        if !ed.area.is_some_and(|a| a.contains(at)) {
            ed.area = None;
            ed.stop_editing();
            match ed.object_under(at) {
                Some(id) if !ed.session.selected().contains(&id) => ed.session.select(vec![id]),
                Some(_) => {}
                None => ed.session.select(Vec::new()),
            }
        }
    }
    resp.context_menu(|ui| {
        ui.set_min_width(240.0);
        let item =
            |ui: &mut Ui, enabled: bool, label: &str, keys: &str| ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(keys)).clicked();
        let undo = ed.session.undo_label().map(|l| format!("Undo {l}")).unwrap_or_else(|| "Undo".to_string());
        if item(ui, ed.session.can_undo(), &undo, "Ctrl+Z") {
            ed.run(ctx, "edit.undo", serde_json::json!({}));
            ui.close();
        }
        let redo = ed.session.redo_label().map(|l| format!("Redo {l}")).unwrap_or_else(|| "Redo".to_string());
        if item(ui, ed.session.can_redo(), &redo, "Ctrl+Y") {
            ed.run(ctx, "edit.redo", serde_json::json!({}));
            ui.close();
        }
        ui.separator();
        if ed.area.is_some() {
            if item(ui, true, "Copy Area", "Ctrl+C") {
                ed.copy(ctx);
                ui.close();
            }
            if item(ui, true, "Cut Area", "Ctrl+X") {
                ed.cut_area(ctx);
                ui.close();
            }
            if item(ui, true, "Delete Area", "Del") {
                ed.erase_area(ctx);
                ui.close();
            }
            if item(ui, true, "Crop to Selection", "") {
                ed.crop_to_area(ctx);
                ui.close();
            }
            if let Some(a) = ed.area {
                for (label, rows) in [("Cut Out Its Columns", false), ("Cut Out Its Rows", true)] {
                    let tip = if rows {
                        "Take these rows out of the picture and join the rest"
                    } else {
                        "Take these columns out of the picture and join the rest"
                    };
                    if ui.add(egui::Button::new(label)).on_hover_text(tip).clicked() {
                        let (start, end) = (Pt::new(a.x, a.y), Pt::new(a.x + a.w, a.y + a.h));
                        let keep = ed.settings.cut_out.rows;
                        ed.settings.cut_out.rows = rows;
                        cut_strip(ed, ctx, start, end);
                        ed.settings.cut_out.rows = keep;
                        ui.close();
                    }
                }
            }
            crate::grab_text::item(ed, ui);
            crate::qr::read_item(ed, ui);
            crate::details::item(ed, ui);
            crate::edit_text::item(ed, ui);
            ui.separator();
        }
        let sel = ed.session.selected();
        let any = !sel.is_empty();
        if any {
            if item(ui, true, "Copy", "Ctrl+C") {
                ed.copy(ctx);
                ui.close();
            }
            if item(ui, true, "Cut", "Ctrl+X") {
                ed.cut_selection(ctx);
                ui.close();
            }
            if item(ui, true, "Flatten", "Ctrl+Shift+F") {
                ed.flatten(ctx, false);
                ui.close();
            }
            // One with text: type into it.
            let text = match sel.as_slice() {
                [one] if ed.session.doc.get(*one).is_some_and(|o| o.shape.text().is_some()) => Some(*one),
                _ => None,
            };
            if let Some(id) = text
                && item(ui, true, "Edit Text", "Double-click")
            {
                ed.start_editing(id);
                ui.close();
            }
            // A callout: another tail, or one taken away.
            let tails = match sel.as_slice() {
                [one] => ed.session.doc.get(*one).and_then(|o| if let Shape::Callout { tails, .. } = &o.shape { Some(tails.len()) } else { None }),
                _ => None,
            };
            if let Some(n) = tails {
                if item(ui, n + 1 < screengrabcraft_model::object::MAX_TAILS, "Add a Tail", "") {
                    ed.run(ctx, "object.addTail", serde_json::json!({}));
                    ui.close();
                }
                if n > 0 && item(ui, true, "Remove a Tail", "") {
                    ed.run(ctx, "object.removeTail", serde_json::json!({}));
                    ui.close();
                }
            }
            if item(ui, true, "Duplicate", "Ctrl+D") {
                ed.run(ctx, "edit.duplicate", serde_json::json!({}));
                ui.close();
            }
            if item(ui, true, "Delete", "Del") {
                ed.run(ctx, "edit.delete", serde_json::json!({}));
                ui.close();
            }
            if item(ui, true, "Bring to Front", "") {
                ed.run(ctx, "object.order", serde_json::json!({"to": "front"}));
                ui.close();
            }
            if item(ui, true, "Send to Back", "") {
                ed.run(ctx, "object.order", serde_json::json!({"to": "back"}));
                ui.close();
            }
            ui.separator();
            if crate::arrange::items(ed, ui) {
                ui.close();
            }
            ui.separator();
        }
        if item(ui, true, "Paste", "Ctrl+V") {
            ed.paste(ctx, false);
            ui.close();
        }
        let plain_copy = ed.area.is_none() && ed.session.selected().is_empty();
        if item(ui, true, "Copy Picture", if plain_copy { "Ctrl+C" } else { "" }) {
            ed.copy_whole(ctx);
            ui.close();
        }
        if item(ui, !ed.session.doc.objects.is_empty(), "Flatten All", "") {
            ed.flatten(ctx, true);
            ui.close();
        }
        if ed.area.is_none() {
            crate::grab_text::item(ed, ui);
            crate::qr::read_item(ed, ui);
            crate::details::item(ed, ui);
            crate::edit_text::item(ed, ui);
        }
        ui.separator();
        if item(ui, !ed.session.doc.objects.is_empty(), "Select All Annotations", "Ctrl+A") {
            ed.select_all(ctx);
            ui.close();
        }
        if item(ui, true, "Select an Area of the Picture", "Q") {
            ed.set_tool(Tool::Area);
            ui.close();
        }
        if item(ui, true, "Zoom to Fit", "Ctrl+0") {
            ed.view.fit_pending = true;
            ui.close();
        }
    });
}

fn click(ed: &mut Editor, ctx: &egui::Context, at: Option<Pos2>, shift: bool) {
    let Some(s) = at else { return };
    let p = ed.view.to_image(s);
    let hit = ed.object_under(p);
    let (w, h) = (ed.session.doc.width() as f32, ed.session.doc.height() as f32);
    let editing_before = ed.editing.is_some();
    ed.stop_editing();
    match ed.tool {
        // A click takes nothing out: the strip is dragged across.
        Tool::Hand | Tool::CutOut => {}
        // A click lets the last measurement go.
        Tool::Measure => ed.measured = None,
        Tool::Select | Tool::Favorites | Tool::Crop => {
            if ed.tool == Tool::Crop {
                return;
            }
            // A click lets go of an area of the picture selected.
            ed.area = None;
            match hit {
                Some(id) if shift => {
                    // A group is let go of, or taken, as one.
                    let mut sel = ed.session.selected();
                    let unit = ed.session.doc.with_groups(&[id]);
                    if sel.contains(&id) {
                        sel.retain(|s| !unit.contains(s));
                    } else {
                        sel.extend(unit);
                    }
                    ed.session.select(sel);
                }
                Some(id) => ed.session.select(vec![id]),
                None => ed.session.select(Vec::new()),
            }
        }
        Tool::Fill => {
            if !editing_before {
                fill_at(ed, ctx, p);
            }
        }
        // A click rubs out a dab.
        Tool::Eraser => {
            if ed.session.doc.bounds().contains(p) {
                ed.erase_along(ctx, &[p]);
            }
        }
        // A click lets go of the area; on a piece taken out of the picture it selects that.
        Tool::Area => {
            ed.area = None;
            ed.chosen = None;
            if ed.area_mode == crate::selection::AreaMode::Wand && hit.is_none() && ed.session.doc.bounds().contains(p) {
                ed.select_by_colour(p);
            } else {
                ed.session.select(hit.into_iter().collect());
            }
        }
        Tool::Draw(kind) => {
            // A click on an annotation selects it (and types into text with the text tools).
            if let Some(id) = hit {
                ed.session.select(vec![id]);
                if matches!(kind, Kind::Text | Kind::Callout) && ed.session.doc.get(id).is_some_and(|o| o.shape.text().is_some()) {
                    ed.start_editing(id);
                }
                return;
            }
            if editing_before {
                return;
            }
            if kind == Kind::Stamp && ed.own_stamp.is_some() && ed.session.doc.bounds().contains(p) {
                if crate::stamps::place(ed, ctx, p).is_some() {
                    ed.session.commit();
                }
                return;
            }
            let style = ed.tool_style(kind);
            let on_picture = ed.session.doc.bounds().contains(p);
            let shape = match kind {
                _ if !on_picture => None,
                Kind::Text => {
                    let width = (w * 0.3).clamp(160.0, 420.0).min(w);
                    Some(Shape::Text { rect: text::fit_box("", &style, p, Some(width)), text: String::new() })
                }
                Kind::Callout => {
                    // The tail at the click, the box placed for the tail to point the tool's way.
                    let opts = ed.tool_options(Kind::Callout);
                    let form = opts.form.unwrap_or_default();
                    let (bw, bh) = callout_size(w, h);
                    let off = opts.tail.unwrap_or_default().offset(form, bw, bh);
                    let x = (p.x - off.x).min(w - bw).max(0.0);
                    let y = (p.y - off.y).min(h - bh).max(0.0);
                    Some(Shape::Callout { rect: Rect::new(x, y, bw, bh), tail: p, text: String::new(), form, tails: Vec::new() })
                }
                Kind::Step => {
                    let labels = ed.tool_options(Kind::Step).labels.unwrap_or_default();
                    Some(ed.with_defaults(Shape::step(p, ed.session.doc.next_step_number(labels))))
                }
                Kind::Stamp => {
                    let size = (w.min(h) * 0.08).clamp(32.0, 128.0).min(w).min(h);
                    Some(Shape::Stamp { rect: Rect::new(p.x - size / 2.0, p.y - size / 2.0, size, size), stamp: ed.stamp() })
                }
                Kind::Magnify => {
                    let size = (w.min(h) * 0.25).clamp(80.0, 260.0).min(w).min(h);
                    Some(Shape::Magnify { rect: Rect::new(p.x - size / 2.0, p.y - size / 2.0, size, size) })
                }
                _ => None,
            };
            let Some(shape) = shape else {
                ed.session.select(Vec::new());
                return;
            };
            ed.session.begin(&format!("Add {}", kind.label()));
            match ed.session.doc.add(shape, style) {
                Ok(id) => {
                    ed.session.doc.bring_inside(id);
                    ed.session.select(vec![id]);
                    ed.session.commit();
                    if matches!(kind, Kind::Text | Kind::Callout) {
                        ed.start_editing(id);
                    }
                }
                Err(e) => {
                    ed.session.cancel();
                    ed.error(ctx, e.to_string());
                }
            }
        }
    }
}

fn paint(ed: &mut Editor, ui: &mut Ui, clip: egui::Rect) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let painter = ui.painter_at(clip);
    let img = ed.view.rect_to_screen(ed.session.doc.bounds());
    // A soft frame round the picture, then the checks for transparency, then the picture.
    painter.rect_filled(img.translate(vec2(0.0, 3.0)).expand(2.0), 2.0, Color32::from_black_alpha(if t.dark { 120 } else { 40 }));
    let checker = ed.checker(&ctx);
    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(img.width() / 16.0, img.height() / 16.0));
    painter.image(checker, img, uv, Color32::WHITE);
    for tile in &ed.tiles {
        let r = ed.view.rect_to_screen(tile.area);
        painter.image(tile.texture.id(), r, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    crate::playback::paint(ed, &painter, img);
    let scale = ed.view.scale();

    // Hover outline in the select tool.
    if ed.tool.selects()
        && ed.drag.is_none()
        && let Some(h) = ctx.input(|i| i.pointer.hover_pos())
        && clip.contains(h)
        && let Some(id) = ed.object_under(ed.view.to_image(h))
        && !ed.session.selected().contains(&id)
        && let Some(o) = ed.session.doc.get(id)
    {
        if let Some(points) = stroke_points(&o.shape) {
            stroke_mark(&painter, ed, points, t.handle.gamma_multiply(0.7), false);
        } else {
            let b = ed.view.rect_to_screen(o.bounds());
            painter.rect_stroke(b.expand(2.0), 2.0, Stroke::new(1.0, t.handle.gamma_multiply(0.6)), StrokeKind::Outside);
        }
    }

    // The selection.
    let selected = ed.session.selected();
    for id in &selected {
        let Some(o) = ed.session.doc.get(*id) else { continue };
        // A pen stroke is shown selected along itself, with no box round it, and
        // not at all while it's being drawn: it looks as it will.
        if let Some(points) = stroke_points(&o.shape) {
            if !matches!(&ed.drag, Some(Drag::Create { id: drawing, .. }) if drawing == id) {
                stroke_mark(&painter, ed, points, t.handle, true);
            }
            continue;
        }
        let line_like = matches!(o.shape, Shape::Arrow { .. } | Shape::Line { .. });
        if !line_like {
            let r = o.shape.rect().unwrap_or_else(|| o.shape.bounds(&o.style));
            if o.turn() == 0.0 {
                dashed_rect(&painter, ed.view.rect_to_screen(r).expand(1.0), t.handle);
            } else {
                // Turned with it.
                let (c, a) = (o.shape.pivot(), o.turn());
                let mut pts: Vec<Pos2> = r.corners().iter().map(|q| ed.view.to_screen(turn(*q, c, a))).collect();
                pts.extend(pts.first().copied());
                painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.0, t.handle), 5.0, 3.0));
            }
        }
        if selected.len() == 1 {
            for (h, p) in o.handles() {
                let s = ed.view.to_screen(p);
                if h == Handle::Bend {
                    // A diamond in the arrow's middle: dragged, it bends the arrow.
                    let d = HANDLE * 0.75;
                    let corners = vec![pos2(s.x, s.y - d), pos2(s.x + d, s.y), pos2(s.x, s.y + d), pos2(s.x - d, s.y)];
                    painter.add(egui::Shape::convex_polygon(corners, t.handle, Stroke::new(1.5, Color32::WHITE)));
                } else if matches!(h, Handle::Tail | Handle::TailAt(_)) || line_like {
                    painter.circle_filled(s, HANDLE * 0.6, Color32::WHITE);
                    painter.circle_stroke(s, HANDLE * 0.6, Stroke::new(1.5, t.handle));
                } else {
                    let r = egui::Rect::from_center_size(s, vec2(HANDLE, HANDLE));
                    painter.rect_filled(r, 1.5, Color32::WHITE);
                    painter.rect_stroke(r, 1.5, Stroke::new(1.5, t.handle), StrokeKind::Middle);
                }
            }
            if let Shape::Step { center, badge, .. } = o.shape {
                if badge == BadgeShape::Circle {
                    let r = step_radius(o.style.font_size) * scale;
                    painter.circle_stroke(ed.view.to_screen(center), r + 3.0, Stroke::new(1.5, t.handle));
                } else {
                    let b = ed.view.rect_to_screen(badge.bounds(center, step_radius(o.style.font_size)));
                    painter.rect_stroke(b.expand(3.0), 3.0, Stroke::new(1.5, t.handle), StrokeKind::Outside);
                }
            }
        }
    }

    // A group's box, and the handle that turns the selection.
    if selected.len() > 1
        && let Some(b) = ed.session.doc.bounds_of(&selected)
        && selected.iter().all(|id| ed.session.doc.get(*id).is_some_and(|o| o.group.is_some()))
    {
        dashed_rect(&painter, ed.view.rect_to_screen(b).expand(3.0), t.handle);
    }
    if (ed.drag.is_none() || matches!(ed.drag, Some(Drag::Rotate { .. })))
        && let Some((pivot, knob)) = ed.turn_handle()
    {
        let (k, c) = (ed.view.to_screen(knob), ed.view.to_screen(pivot));
        let towards = (c - k).normalized();
        painter.line_segment([k, k + towards * TURN_REACH], Stroke::new(1.5, t.handle));
        painter.circle_filled(k, HANDLE * 0.6, Color32::WHITE);
        painter.circle_stroke(k, HANDLE * 0.6, Stroke::new(1.5, t.handle));
        painter.circle_filled(k, 2.0, t.handle);
    }

    // A rubber band.
    if let Some(Drag::Rubber { start, now }) = &ed.drag {
        let r = egui::Rect::from_two_pos(ed.view.to_screen(*start), ed.view.to_screen(*now));
        painter.rect_filled(r, 0.0, t.handle.gamma_multiply(0.12));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, t.handle), StrokeKind::Middle);
    }

    // Select All: the whole picture is selected too (Copy takes it as shown), framed like an area.
    if ed.area.is_none() && ed.everything_selected() {
        let r = ed.view.rect_to_screen(ed.session.doc.bounds());
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Middle);
        dashed_rect(&painter, r, Color32::WHITE);
    }

    // The area selected with the Selection tool: a frame of dashes in black and white (it shows
    // on any picture), and its size.
    if let Some(a) = ed.area {
        let r = ed.view.rect_to_screen(a);
        // A shape (an ellipse, an outline, a colour, turned inside out) is tinted where it is.
        if ed.area_shape().is_some() {
            crate::selection::paint_tint(ed, &ui.ctx().clone(), &painter);
        } else {
            painter.rect_filled(r, 0.0, t.handle.gamma_multiply(0.08));
        }
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Middle);
        dashed_rect(&painter, r, Color32::WHITE);
        let label = format!("{:.0} × {:.0}", a.w, a.h);
        let at = pos2(r.center().x, (r.max.y + 14.0).min(clip.max.y - 12.0));
        let galley = painter.layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
        let bg = egui::Rect::from_center_size(at, galley.size() + vec2(12.0, 6.0));
        painter.rect_filled(bg, 4.0, Color32::from_black_alpha(200));
        painter.galley(bg.min + vec2(6.0, 3.0), galley, Color32::WHITE);
    }

    // The eraser's stroke while it is drawn.
    if let Some(Drag::Erase { points }) = &ed.drag {
        crate::selection::paint_stroke(ed, &painter, points);
    }

    // Measure: the line being drawn, or the last one, with its length.
    let measuring = match &ed.drag {
        Some(Drag::Measure { start, now }) => Some((*start, *now)),
        _ if ed.tool == Tool::Measure => ed.measured,
        _ => None,
    };
    if let Some((a, b)) = measuring {
        paint_measurement(ed, &painter, a, b);
    }

    // Cut Out: the strip being chosen, all the way across the picture, with its width.
    if let Some(Drag::CutNew { start, now }) = ed.drag
        && let Some(strip) = cut_strip_rect(ed.session.doc.bounds(), start, now, ed.settings.cut_out.rows)
    {
        let r = ed.view.rect_to_screen(strip);
        painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(220, 40, 40, 90));
        let edge = Stroke::new(1.5, Color32::WHITE);
        let (a, b) = if ed.settings.cut_out.rows {
            ([r.left_top(), r.right_top()], [r.left_bottom(), r.right_bottom()])
        } else {
            ([r.left_top(), r.left_bottom()], [r.right_top(), r.right_bottom()])
        };
        painter.extend(egui::Shape::dashed_line(&a, edge, 6.0, 4.0));
        painter.extend(egui::Shape::dashed_line(&b, edge, 6.0, 4.0));
        let size = if ed.settings.cut_out.rows { strip.h } else { strip.w };
        let galley = painter.layout_no_wrap(format!("{size:.0} px"), egui::FontId::proportional(12.0), Color32::WHITE);
        let bg = egui::Rect::from_center_size(r.center(), galley.size() + vec2(12.0, 6.0));
        painter.rect_filled(bg, 4.0, Color32::from_black_alpha(170));
        painter.galley(bg.min + vec2(6.0, 3.0), galley, Color32::WHITE);
    }

    // The crop: the rest darkened, the frame with its handles and size.
    if let Some(c) = ed.crop {
        let r = ed.view.rect_to_screen(c);
        let dim = Color32::from_black_alpha(140);
        for part in [
            egui::Rect::from_min_max(img.min, pos2(img.max.x, r.min.y)),
            egui::Rect::from_min_max(pos2(img.min.x, r.max.y), img.max),
            egui::Rect::from_min_max(pos2(img.min.x, r.min.y), pos2(r.min.x, r.max.y)),
            egui::Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(img.max.x, r.max.y)),
        ] {
            if part.is_positive() {
                painter.rect_filled(part, 0.0, dim);
            }
        }
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Middle);
        for i in 1..3 {
            let f = i as f32 / 3.0;
            let x = r.min.x + r.width() * f;
            let y = r.min.y + r.height() * f;
            painter.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], Stroke::new(0.5, Color32::from_white_alpha(120)));
            painter.line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], Stroke::new(0.5, Color32::from_white_alpha(120)));
        }
        for (_, p) in crop_handles(c) {
            let s = ed.view.to_screen(p);
            let hr = egui::Rect::from_center_size(s, vec2(HANDLE + 2.0, HANDLE + 2.0));
            painter.rect_filled(hr, 1.0, Color32::WHITE);
            painter.rect_stroke(hr, 1.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Middle);
        }
        let label = format!("{:.0} × {:.0}", c.w, c.h);
        let at = pos2(r.center().x, (r.max.y + 14.0).min(clip.max.y - 12.0));
        let galley = painter.layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
        let bg = egui::Rect::from_center_size(at, galley.size() + vec2(12.0, 6.0));
        painter.rect_filled(bg, 4.0, Color32::from_black_alpha(200));
        painter.galley(bg.min + vec2(6.0, 3.0), galley, Color32::WHITE);
    }
}

/// The points of a pen stroke (shown selected along itself, not by a box).
fn stroke_points(shape: &Shape) -> Option<&[Pt]> {
    match shape {
        Shape::Pen { points } => Some(points),
        _ => None,
    }
}

/// A pen stroke marked as hovered or selected along its own middle: a thin line
/// (dashes, white under the colour, when selected) and a dot at each end. Nothing covers the
/// stroke, so it keeps its colour, and a thin line can't fold over itself where the stroke turns.
fn stroke_mark(p: &egui::Painter, ed: &Editor, points: &[Pt], color: Color32, selected: bool) {
    // Every few points on the screen, not every point the pointer gave: no jitter.
    let mut pts: Vec<Pos2> = Vec::new();
    for q in points {
        let s = ed.view.to_screen(*q);
        if pts.last().is_none_or(|l| l.distance(s) >= 3.0) {
            pts.push(s);
        }
    }
    if let (Some(last), Some(end)) = (pts.last().copied(), points.last().map(|q| ed.view.to_screen(*q)))
        && last != end
    {
        pts.push(end);
    }
    if pts.len() >= 2 {
        if selected {
            p.add(egui::Shape::line(pts.clone(), Stroke::new(3.0, Color32::from_white_alpha(220))));
            p.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, color), 6.0, 4.0));
        } else {
            p.add(egui::Shape::line(pts.clone(), Stroke::new(1.5, color)));
        }
    }
    if selected {
        for end in [pts.first(), pts.last()].into_iter().flatten() {
            p.circle_filled(*end, HANDLE * 0.45, Color32::WHITE);
            p.circle_stroke(*end, HANDLE * 0.45, Stroke::new(1.5, color));
        }
    }
}

fn dashed_rect(p: &egui::Painter, r: egui::Rect, color: Color32) {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.0, color), 5.0, 3.0));
}

/// The egui family that shows text being typed in a font on the computer: handed to egui the
/// first time, and used once egui has it (the frame after); none for the bundled fonts, or
/// while egui hasn't it yet.
fn typing_family(ed: &mut Editor, ctx: &egui::Context, style: &screengrabcraft_model::Style) -> Option<egui::FontFamily> {
    if style.font.is_bundled() {
        return None;
    }
    let name = format!("computer:{}:{}", style.font.as_str(), if style.bold { "bold" } else { "regular" });
    let family = egui::FontFamily::Name(name.clone().into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        return Some(family);
    }
    // Only a file egui can read: it stops the program over one it can't.
    if ed.egui_fonts.insert(name.clone())
        && let Some((bytes, index)) = screengrabcraft_render::text::font_file(style.font.as_str(), style.bold)
        && skrifa::FontRef::from_index(&bytes, index).is_ok()
    {
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        let to = egui::epaint::text::InsertFontFamily { family: family.clone(), priority: egui::epaint::text::FontPriority::Highest };
        ctx.add_font(egui::epaint::text::FontInsert::new(&name, data, vec![to]));
        ctx.request_repaint();
    }
    None
}

/// The text box being typed into, over the annotation, in its own font and size.
fn text_editor(ed: &mut Editor, ui: &mut Ui) {
    let Some(id) = ed.editing else { return };
    let Some(o) = ed.session.doc.get(id).cloned() else {
        ed.editing = None;
        return;
    };
    let Some(rect) = o.shape.rect() else { return };
    // An oval's or a cloud's text is in its middle.
    let area = match &o.shape {
        Shape::Callout { form, .. } => form.text_area(rect),
        _ => rect,
    };
    let scale = ed.view.scale();
    let pad = text::padding(&o.style);
    let family = if let Some(f) = typing_family(ed, ui.ctx(), &o.style) {
        f
    } else if o.style.mono {
        egui::FontFamily::Name("mono".into())
    } else if o.style.bold {
        egui::FontFamily::Name("sans-bold".into())
    } else {
        egui::FontFamily::Name("sans".into())
    };
    let font = egui::FontId::new((o.style.font_size * scale).max(4.0), family);
    let screen = ed.view.rect_to_screen(area);
    let inner_w = ((area.w - 2.0 * pad) * scale).max(20.0);
    let color = crate::to_color32(o.style.text_color);
    let align = match o.style.align {
        screengrabcraft_model::TextAlign::Left => egui::Align::Min,
        screengrabcraft_model::TextAlign::Center => egui::Align::Center,
        screengrabcraft_model::TextAlign::Right => egui::Align::Max,
    };
    // Callouts have their text in the middle; text boxes at the top.
    let top = if matches!(o.shape, Shape::Callout { .. }) {
        let lay = text::layout(&ed.edit_buffer, &o.style, Some(area.w - 2.0 * pad));
        screen.min.y + ((area.h - lay.height) / 2.0).max(pad) * scale
    } else {
        screen.min.y + pad * scale
    };
    let mut buffer = std::mem::take(&mut ed.edit_buffer);
    let out = egui::Area::new(egui::Id::new(("text-edit", id.0)))
        .fixed_pos(pos2(screen.min.x + pad * scale, top))
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            ui.set_max_width(inner_w);
            let edit = egui::TextEdit::multiline(&mut buffer)
                .font(font)
                .text_color(color)
                .desired_width(inner_w)
                .desired_rows(1)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .horizontal_align(align)
                .background_color(Color32::TRANSPARENT);
            edit.show(ui)
        });
    let shown = out.inner;
    let resp = shown.response.clone();
    // While the spelling menu is open the typing goes on: a click on it takes the focus from the
    // box for a moment, and Esc closes the menu, not the box.
    let menu_open = ed.spell.menu.as_ref().is_some_and(|m| m.id == id);
    if !resp.has_focus() && (menu_open || !resp.lost_focus()) {
        resp.request_focus();
    }
    let escape = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
    let done = !menu_open && (resp.lost_focus() || escape);
    let corrected = crate::spell::while_typing(ed, ui.ctx(), id, &shown, &mut buffer, escape);
    let changed = resp.changed() || corrected;
    if changed {
        if let Some(obj) = ed.session.doc.get_mut(id) {
            if let Some(t) = obj.shape.text_mut() {
                *t = buffer.clone();
            }
            let style = obj.style;
            match &mut obj.shape {
                Shape::Text { rect, text: body } => {
                    let need = text::fit_box(body, &style, rect.min(), Some(rect.w));
                    rect.h = need.h.max(rect.h.min(need.h + style.font_size));
                }
                Shape::Callout { rect, text: body, form, .. } => {
                    let lay = text::layout(body, &style, Some(form.text_area(*rect).w - 2.0 * pad));
                    rect.h = rect.h.max(form.box_height(lay.height + 2.0 * pad));
                }
                _ => {}
            }
        }
        // A box that grows past the bottom of the picture moves up.
        ed.session.doc.bring_inside(id);
        ed.session.touch();
    }
    ed.edit_buffer = buffer;
    // The box being typed in, outlined.
    dashed_rect(
        &ui.painter_at(ed.view.canvas),
        ed.view.rect_to_screen(ed.session.doc.get(id).and_then(|o| o.shape.rect()).unwrap_or(rect)),
        Tokens::get(ui.ctx()).handle,
    );
    if done {
        ed.stop_editing();
    }
}

/// The handle nearest the pointer (`distance` in screen points), if it's within [`GRAB`].
fn nearest(handles: Vec<(Handle, Pt)>, distance: impl Fn(Pt) -> f32) -> Option<Handle> {
    handles.into_iter().map(|(h, p)| (h, distance(p))).filter(|(_, d)| *d <= GRAB).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| h)
}

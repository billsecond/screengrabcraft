//! The editor driven headless, the way a person uses it: tools, drags, typing, crop, undo.

use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use screengrabcraft_model::{Color, Document, EditorSettings, ImageFormat, Kind, Raster, Shape};

use crate::editor::{Editor, Tool};
use crate::services::{NoServices, OpenedFile};

pub(crate) fn editor() -> Editor {
    let mut ed = Editor::new(Box::new(NoServices), EditorSettings::default());
    ed.session.replace(Document::new(Raster::filled(400, 300, Color::WHITE).unwrap()));
    ed.view.fit_pending = true;
    ed
}

pub(crate) fn harness(ed: Editor) -> Harness<'static, Editor> {
    harness_sized(ed, egui::vec2(1200.0, 800.0))
}

pub(crate) fn harness_sized(ed: Editor, size: egui::Vec2) -> Harness<'static, Editor> {
    Harness::builder().with_size(size).build_ui_state(
        |ui, ed: &mut Editor| {
            let ctx = ui.ctx().clone();
            ed.logic(&ctx);
            ed.ui(ui);
        },
        ed,
    )
}

/// Where a picture point is on the screen.
pub(crate) fn at(h: &Harness<'_, Editor>, x: f32, y: f32) -> Pos2 {
    h.state().view.to_screen(screengrabcraft_model::Pt::new(x, y))
}

pub(crate) fn drag(h: &mut Harness<'_, Editor>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(2);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        h.hover_at(pos2(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t));
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
}

#[test]
fn draws_an_arrow_and_undoes_it() {
    let mut h = harness(editor());
    h.run_steps(4);
    h.state_mut().set_tool(Tool::Draw(Kind::Arrow));
    let (a, b) = (at(&h, 50.0, 50.0), at(&h, 250.0, 150.0));
    drag(&mut h, a, b);
    let ed = h.state();
    assert_eq!(ed.session.doc.objects.len(), 1, "one arrow");
    let Some(Shape::Arrow { from, to, .. }) = ed.session.doc.objects.first().map(|o| o.shape.clone()) else { panic!("not an arrow") };
    assert!(from.distance(screengrabcraft_model::Pt::new(50.0, 50.0)) < 3.0, "{from:?}");
    assert!(to.distance(screengrabcraft_model::Pt::new(250.0, 150.0)) < 3.0, "{to:?}");
    assert_eq!(ed.session.undo_label(), Some("Draw Arrow"));
    assert!(h.state_mut().session.undo());
    assert!(h.state().session.doc.objects.is_empty());
}

#[test]
fn every_drawing_tool_draws_something() {
    for (tool, _, _, _) in Tool::ALL {
        let Tool::Draw(kind) = tool else { continue };
        let mut h = harness(editor());
        h.run_steps(4);
        h.state_mut().set_tool(tool);
        let (a, b) = (at(&h, 60.0, 60.0), at(&h, 200.0, 160.0));
        drag(&mut h, a, b);
        let n = h.state().session.doc.objects.len();
        assert_eq!(n, 1, "{kind:?} drew {n} annotations");
        assert_eq!(h.state().session.doc.objects.first().map(|o| o.shape.kind()), Some(kind));
    }
}

#[test]
fn typing_into_a_new_text_box() {
    let mut h = harness(editor());
    h.run_steps(4);
    h.state_mut().set_tool(Tool::Draw(Kind::Text));
    let p = at(&h, 80.0, 80.0);
    h.hover_at(p);
    h.run_steps(1);
    h.drag_at(p);
    h.run_steps(1);
    h.drop_at(p);
    h.run_steps(3);
    assert!(h.state().editing.is_some(), "a click with the text tool starts typing");
    h.event(egui::Event::Text("Hello".to_string()));
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let ed = h.state();
    assert!(ed.editing.is_none());
    assert_eq!(ed.session.doc.objects.first().and_then(|o| o.shape.text()), Some("Hello"));
}

#[test]
fn crop_with_the_tool() {
    let mut h = harness(editor());
    h.run_steps(4);
    h.state_mut().set_tool(Tool::Crop);
    let (a, b) = (at(&h, 100.0, 50.0), at(&h, 300.0, 250.0));
    drag(&mut h, a, b);
    let c = h.state().crop.expect("a crop frame");
    assert!((c.w - 200.0).abs() < 3.0 && (c.h - 200.0).abs() < 3.0, "{c:?}");
    let ctx = h.ctx.clone();
    h.state_mut().apply_crop(&ctx);
    h.run_steps(2);
    let doc = &h.state().session.doc;
    assert!((i64::from(doc.width()) - 200).abs() <= 3 && (i64::from(doc.height()) - 200).abs() <= 3);
}

#[test]
fn select_move_and_delete() {
    let mut ed = editor();
    let id = ed
        .session
        .doc
        .add(
            Shape::Rect { rect: screengrabcraft_model::Rect::new(100.0, 100.0, 80.0, 60.0), radius: 0.0 },
            screengrabcraft_model::Style { fill: Color::RED, ..Kind::Rect.default_style() },
        )
        .unwrap();
    let mut h = harness(ed);
    h.run_steps(4);
    h.state_mut().set_tool(Tool::Select);
    let (a, b) = (at(&h, 140.0, 130.0), at(&h, 190.0, 160.0));
    drag(&mut h, a, b);
    let r = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!((r.x - 150.0).abs() < 3.0 && (r.y - 130.0).abs() < 3.0, "moved: {r:?}");
    assert_eq!(h.state().session.selected(), vec![id]);
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert!(h.state().session.doc.objects.is_empty());
}

/// Drags out the area from (100, 100) to (300, 250).
fn drag_out_area(h: &mut Harness<'_, crate::overlay::Overlay>) {
    h.hover_at(pos2(100.0, 100.0));
    h.run_steps(1);
    h.drag_at(pos2(100.0, 100.0));
    h.run_steps(1);
    for i in 1..=5 {
        h.hover_at(pos2(100.0 + i as f32 * 40.0, 100.0 + i as f32 * 30.0));
        h.run_steps(1);
    }
    h.drop_at(pos2(300.0, 250.0));
    h.run_steps(2);
}

#[test]
fn the_overlay_chooses_an_area() {
    use crate::overlay::{Action, Outcome, Overlay, OverlayMonitor, Purpose};
    use screengrabcraft_model::IRect;
    let m = OverlayMonitor { rect: IRect::new(0, 0, 800, 600), picture: Raster::filled(800, 600, Color::WHITE).unwrap(), name: "Main".into() };
    let mut o = Overlay::new(vec![m], Vec::new(), Purpose::Picture);
    o.preview = false;
    let mut h = Harness::builder().with_size(egui::vec2(800.0, 600.0)).build_ui_state(
        |ui, o: &mut Overlay| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| o.show_monitor(ui, 0));
        },
        o,
    );
    h.run_steps(2);
    drag_out_area(&mut h);
    match h.state().outcome() {
        Outcome::Chosen { area, action, .. } => {
            assert_eq!(*action, Action::Default);
            assert!((area.x - 100).abs() <= 1 && (area.y - 100).abs() <= 1 && (i64::from(area.w) - 200).abs() <= 2, "{area:?}");
        }
        other => panic!("{other:?}"),
    }
}

/// The overlay on a `w`×`h` screen with `area` chosen, and its bar showing.
fn overlay_with_bar(
    w: u32,
    h: u32,
    area: screengrabcraft_model::IRect,
    purpose: crate::overlay::Purpose,
) -> Harness<'static, crate::overlay::Overlay> {
    use crate::overlay::{Overlay, OverlayMonitor};
    use screengrabcraft_model::IRect;
    let m = OverlayMonitor { rect: IRect::new(0, 0, w, h), picture: Raster::filled(w, h, Color::WHITE).unwrap(), name: "Main".into() };
    let mut o = Overlay::new(vec![m], Vec::new(), purpose);
    o.preselect(0, area);
    let mut h = Harness::builder().with_size(egui::vec2(w as f32, h as f32)).build_ui_state(
        |ui, o: &mut Overlay| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| o.show_monitor(ui, 0));
        },
        o,
    );
    h.run_steps(3);
    h
}

#[test]
fn a_recording_still_waits_to_be_started() {
    use crate::overlay::{Outcome, Overlay, OverlayMonitor, Purpose};
    use screengrabcraft_model::IRect;
    // Going straight to the default is for pictures; a recording would start before the owner is ready.
    for (purpose, label) in [(Purpose::Gif, "Record GIF"), (Purpose::Scrolling, "Start scrolling capture")] {
        let m = OverlayMonitor { rect: IRect::new(0, 0, 800, 600), picture: Raster::filled(800, 600, Color::WHITE).unwrap(), name: "Main".into() };
        let mut o = Overlay::new(vec![m], Vec::new(), purpose);
        o.preview = false;
        let mut h = Harness::builder().with_size(egui::vec2(800.0, 600.0)).build_ui_state(
            |ui, o: &mut Overlay| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| o.show_monitor(ui, 0));
            },
            o,
        );
        h.run_steps(2);
        drag_out_area(&mut h);
        assert_eq!(*h.state().outcome(), Outcome::Pending);
        h.get_by_label(label);
    }
}

#[test]
fn the_capture_bar_buttons_say_what_they_do_and_do_it() {
    use crate::overlay::{Action, Outcome, Purpose};
    use screengrabcraft_model::IRect;
    for (label, wanted) in [
        ("Copy & Edit", Some(Action::Default)),
        ("Edit", Some(Action::Edit)),
        ("Copy", Some(Action::Copy)),
        ("Save", Some(Action::Save)),
        ("Cancel", None),
    ] {
        let mut h = overlay_with_bar(800, 600, IRect::new(100, 100, 300, 200), Purpose::Picture);
        h.get_by_label(label).click();
        h.run_steps(3);
        match (h.state().outcome(), wanted) {
            (Outcome::Chosen { action, .. }, Some(a)) => assert_eq!(*action, a, "{label}"),
            (Outcome::Cancelled, None) => {}
            (other, _) => panic!("{label}: {other:?}"),
        }
    }
}

#[test]
fn the_capture_bar_stays_big_and_on_screen() {
    use crate::overlay::Purpose;
    use screengrabcraft_model::IRect;
    // Under the area, over the area's own bottom, and with the whole screen chosen.
    for area in [IRect::new(100, 100, 300, 200), IRect::new(500, 560, 280, 40), IRect::new(0, 0, 800, 600)] {
        let h = overlay_with_bar(800, 600, area, Purpose::Picture);
        for label in ["Copy & Edit", "Edit", "Copy", "Save", "Cancel"] {
            let r = h.get_by_label(label).rect();
            assert!(r.height() >= 48.0 && r.width() >= 100.0, "{label} {r:?}");
            assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 800.0 && r.max.y <= 600.0, "{label} {area:?} {r:?}");
        }
    }
}

#[test]
fn the_default_has_a_button_only_when_no_other_does_the_same() {
    use crate::overlay::{Action, Purpose};
    use screengrabcraft_model::IRect;
    let mut h = overlay_with_bar(800, 600, IRect::new(100, 100, 300, 200), Purpose::Picture);
    h.state_mut().enter = Action::Copy;
    h.run_steps(2);
    assert!(h.query_by_label("Copy & Edit").is_none());
    h.get_by_label("Copy");
}

#[test]
fn a_screen_narrower_than_the_capture_bar_is_no_trouble() {
    use crate::overlay::{Outcome, Purpose};
    use screengrabcraft_model::{IRect, ScrollDirection};
    // Placing the bar with `clamp` would panic here, losing the frozen screen.
    for purpose in [Purpose::Picture, Purpose::Gif, Purpose::Scrolling] {
        let mut h = overlay_with_bar(200, 90, IRect::new(10, 10, 100, 40), purpose);
        assert!(matches!(h.state().outcome(), Outcome::Pending));
        // With the row of ways a scrolling capture's bar is wider and taller still.
        h.state_mut().scroll_direction = Some(ScrollDirection::Any);
        h.run_steps(2);
        assert!(matches!(h.state().outcome(), Outcome::Pending));
    }
}

/// A scrolling capture's bar asks which way the page goes, the way set already picked; another
/// is picked with a click, the words inside each choice and the bar on the screen, and Start
/// still starts it.
#[test]
fn a_scrolling_capture_bar_asks_which_way_the_page_goes() {
    use crate::overlay::{Action, Outcome, Purpose};
    use screengrabcraft_model::{IRect, ScrollDirection};
    let mut h = overlay_with_bar(800, 600, IRect::new(100, 100, 300, 200), Purpose::Scrolling);
    assert!(h.query_by_label("Any way").is_none(), "not asked unless the service asks");
    h.state_mut().scroll_direction = Some(ScrollDirection::Down);
    h.run_steps(2);
    let start = h.get_by_label("Start scrolling capture").rect();
    let mut chips = Vec::new();
    for d in ScrollDirection::ALL {
        let r = h.get_by_label(d.label()).rect();
        assert!(r.height() >= 24.0 && r.width() >= 48.0, "{d:?} {r:?}");
        assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 800.0 && r.max.y <= 600.0, "{d:?} on screen: {r:?}");
        assert!(r.max.y <= start.min.y, "{d:?} above the buttons: {r:?} {start:?}");
        // Its words fit inside it.
        let font = crate::widgets::strong_font(&h.ctx, 14.0);
        let words = h.ctx.fonts_mut(|f| f.layout_no_wrap(d.label().to_string(), font, egui::Color32::WHITE).size().x);
        assert!(words + 8.0 <= r.width(), "{d:?}: {words} in {r:?}");
        chips.push(r);
    }
    for pair in chips.windows(2) {
        assert!(pair[0].max.x <= pair[1].min.x, "side by side, not over each other: {pair:?}");
    }
    h.get_by_label("Right").click();
    h.run_steps(2);
    assert_eq!(h.state().scroll_direction, Some(ScrollDirection::Right));
    assert_eq!(*h.state().outcome(), Outcome::Pending, "picking a way doesn't start it");
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/overlay-scrolling-ways.png"));
    }
    h.get_by_label("Start scrolling capture").click();
    h.run_steps(3);
    match h.state().outcome() {
        Outcome::Chosen { action, .. } => assert_eq!(*action, Action::Start),
        other => panic!("{other:?}"),
    }
    assert_eq!(h.state().scroll_direction, Some(ScrollDirection::Right), "the way picked goes with it");
    // A GIF's bar never asks.
    let mut gif = overlay_with_bar(800, 600, IRect::new(100, 100, 300, 200), Purpose::Gif);
    gif.state_mut().scroll_direction = Some(ScrollDirection::Down);
    gif.run_steps(2);
    assert!(gif.query_by_label("Any way").is_none());
}

/// A host whose clipboard holds a picture.
struct PictureOnClipboard;

impl crate::services::Services for PictureOnClipboard {
    fn paste_image(&self) -> Option<Raster> {
        Raster::filled(40, 30, Color::RED).ok()
    }
}

#[test]
fn ctrl_v_pastes_a_picture_from_its_key_release() {
    // With a picture (and no text) on the clipboard, egui sends no Paste event, only the release
    // of V with the command key held.
    let mut ed = Editor::new(Box::new(PictureOnClipboard), EditorSettings::default());
    ed.session.replace(Document::new(Raster::filled(400, 300, Color::WHITE).unwrap()));
    let mut h = harness(ed);
    h.run_steps(3);
    h.event(egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND });
    h.run_steps(2);
    let doc = &h.state().session.doc;
    assert_eq!(doc.objects.len(), 1, "the picture was placed");
    assert_eq!(doc.objects.first().map(|o| o.shape.kind()), Some(Kind::Image));
    assert_eq!(doc.images.len(), 1);
}

/// The editor with an animated GIF open: three frames, a tenth of a second each.
fn with_a_gif() -> Harness<'static, Editor> {
    let mut w = screengrabcraft_render::anim::GifWriter::new(Vec::new(), 40, 30).unwrap();
    for (color, delay) in [(Color::RED, 0), (Color::rgb(0, 0, 255), 100), (Color::rgb(0, 255, 0), 100)] {
        w.push(Raster::filled(40, 30, color).unwrap(), delay).unwrap();
    }
    let bytes = w.finish(100).unwrap().0;
    let mut h = harness(editor());
    h.run_steps(3);
    let ctx = h.ctx.clone();
    h.state_mut().open_file(&ctx, OpenedFile { name: "Recording.gif".to_string(), path: None, bytes });
    h.run_steps(3);
    h
}

fn playing(h: &Harness<'_, Editor>) -> bool {
    h.state().playback.as_ref().is_some_and(|p| p.playing())
}

fn frame_up(h: &Harness<'_, Editor>) -> bool {
    h.state().playback.as_ref().is_some_and(|p| p.frame().is_some())
}

#[test]
fn a_gif_opens_as_its_first_frame_with_a_play_button() {
    let h = with_a_gif();
    assert_eq!((h.state().session.doc.width(), h.state().session.doc.height()), (40, 30));
    h.get_by_label("Play");
    assert!(!playing(&h) && !frame_up(&h), "nothing plays until asked");
}

#[test]
fn a_picture_has_no_play_button() {
    let mut h = harness(editor());
    h.run_steps(3);
    assert!(h.query_by_label("Play").is_none());
    let bytes = screengrabcraft_render::encode(&Raster::filled(40, 30, Color::RED).unwrap(), ImageFormat::Png, 90).unwrap();
    let ctx = h.ctx.clone();
    h.state_mut().open_file(&ctx, OpenedFile { name: "Capture.png".to_string(), path: None, bytes });
    h.run_steps(3);
    assert!(h.query_by_label("Play").is_none());
}

#[test]
fn play_runs_the_frames_and_pause_holds_one() {
    let mut h = with_a_gif();
    h.get_by_label("Play").click();
    h.run_steps(2);
    assert!(playing(&h) && frame_up(&h));
    let was = h.state().playback.as_ref().map(|p| p.elapsed_ms());
    h.run_steps(1);
    assert_ne!(h.state().playback.as_ref().map(|p| p.elapsed_ms()), was, "the frames move on");

    h.get_by_label("Pause").click();
    h.run_steps(2);
    assert!(!playing(&h));
    assert!(frame_up(&h), "the frame stays up");
    let held = h.state().playback.as_ref().map(|p| p.elapsed_ms());
    h.run_steps(3);
    assert_eq!(h.state().playback.as_ref().map(|p| p.elapsed_ms()), held);
    h.get_by_label("Play");
}

#[test]
fn a_gif_keeps_playing_round_and_round() {
    let mut h = with_a_gif();
    h.get_by_label("Play").click();
    h.run_steps(20);
    assert!(playing(&h), "it loops");
}

#[test]
fn a_change_to_the_picture_goes_back_to_it_from_the_frames() {
    let mut h = with_a_gif();
    h.get_by_label("Play").click();
    h.run_steps(2);
    assert!(playing(&h));
    h.state_mut().set_tool(Tool::Draw(Kind::Arrow));
    let (a, b) = (at(&h, 5.0, 5.0), at(&h, 35.0, 25.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().session.doc.objects.len(), 1);
    assert!(!playing(&h) && !frame_up(&h), "the annotation is drawn on the picture, in view");
    h.get_by_label("Play");
}

#[test]
fn a_gif_cropped_to_something_else_stops_offering_to_play() {
    let mut h = with_a_gif();
    h.get_by_label("Play").click();
    h.run_steps(2);
    h.state_mut().session.execute("image.crop", &serde_json::json!({"x": 0, "y": 0, "w": 20, "h": 15})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("Play").is_none() && h.query_by_label("Pause").is_none());
    assert!(!frame_up(&h));
    assert!(h.state_mut().session.undo());
    h.run_steps(3);
    h.get_by_label("Play");
}

#[test]
fn opening_something_else_leaves_the_gif_behind() {
    let mut h = with_a_gif();
    h.state_mut().open_picture(Raster::filled(40, 30, Color::RED).unwrap(), None);
    h.run_steps(3);
    assert!(h.state().playback.is_none());
    assert!(h.query_by_label("Play").is_none());
}

// ---- staying on the picture ----

/// Every drawing tool.
fn draw_tools() -> Vec<(Tool, Kind)> {
    Tool::ALL.into_iter().filter_map(|(tool, _, _, _)| if let Tool::Draw(kind) = tool { Some((tool, kind)) } else { None }).collect()
}

pub(crate) fn ready(ed: Editor, tool: Tool) -> Harness<'static, Editor> {
    let mut h = harness(ed);
    h.run_steps(4);
    h.state_mut().set_tool(tool);
    h.run_steps(1);
    h
}

/// [`ready`], in a window as tall as a full-HD screen's, with Properties given most of the
/// panes' height (the bar between them dragged down): for tests that reach the tool properties
/// under a long list of quick styles, all of it in sight without scrolling.
pub(crate) fn ready_tall(mut ed: Editor, tool: Tool) -> Harness<'static, Editor> {
    ed.settings.properties_share = Some(0.9);
    let mut h = harness_sized(ed, egui::vec2(1200.0, 1080.0));
    h.run_steps(4);
    h.state_mut().set_tool(tool);
    h.run_steps(1);
    h
}

pub(crate) fn click_at(h: &mut Harness<'_, Editor>, p: Pos2) {
    h.hover_at(p);
    h.run_steps(1);
    h.drag_at(p);
    h.run_steps(1);
    h.drop_at(p);
    h.run_steps(3);
}

fn filled_rect(ed: &mut Editor, x: f32, y: f32, w: f32, h: f32) -> screengrabcraft_model::ObjectId {
    let style = screengrabcraft_model::Style { fill: Color::RED, ..Kind::Rect.default_style() };
    ed.session.doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(x, y, w, h), radius: 0.0 }, style).unwrap()
}

/// The picture with a hair of room for rounding.
fn picture(ed: &Editor) -> screengrabcraft_model::Rect {
    ed.session.doc.bounds().inflate(0.01)
}

#[test]
fn a_drag_from_outside_the_picture_draws_nothing() {
    for (tool, kind) in draw_tools() {
        let mut h = ready(editor(), tool);
        let (a, b) = (at(&h, -40.0, 100.0), at(&h, 200.0, 160.0));
        drag(&mut h, a, b);
        assert!(h.state().session.doc.objects.is_empty(), "{kind:?} drew from outside");
        assert!(h.state().editing.is_none(), "{kind:?} started typing");
        assert!(h.state().session.undo_label().is_none(), "{kind:?} left an undo step");
    }
}

#[test]
fn a_click_outside_the_picture_places_nothing() {
    for (tool, kind) in draw_tools() {
        let mut h = ready(editor(), tool);
        let p = at(&h, 200.0, -30.0);
        click_at(&mut h, p);
        assert!(h.state().session.doc.objects.is_empty(), "{kind:?} placed something outside");
        assert!(h.state().editing.is_none(), "{kind:?} started typing");
    }
}

#[test]
fn a_click_outside_the_picture_stops_typing_and_clears_the_selection() {
    let mut h = ready(editor(), Tool::Draw(Kind::Text));
    let p = at(&h, 80.0, 80.0);
    click_at(&mut h, p);
    h.event(egui::Event::Text("Hello".to_string()));
    h.run_steps(3);
    let out = at(&h, -30.0, 80.0);
    click_at(&mut h, out);
    assert!(h.state().editing.is_none(), "typing stopped");
    assert_eq!(h.state().session.doc.objects.len(), 1, "the text is kept and nothing new was placed");
    click_at(&mut h, out);
    assert!(h.state().session.selected().is_empty(), "the selection is cleared");
    assert_eq!(h.state().session.doc.objects.len(), 1);
}

#[test]
fn drawing_stops_at_the_edge_of_the_picture() {
    for (tool, kind) in draw_tools() {
        for (x, y) in [(480.0, 390.0), (-80.0, -90.0), (480.0, 180.0), (230.0, 390.0)] {
            let mut h = ready(editor(), tool);
            let (a, b) = (at(&h, 200.0, 150.0), at(&h, x, y));
            drag(&mut h, a, b);
            let ed = h.state();
            assert_eq!(ed.session.doc.objects.len(), 1, "{kind:?} to {x},{y}");
            for o in &ed.session.doc.objects {
                assert!(picture(ed).encloses(o.shape.extent()), "{kind:?} to {x},{y}: {:?}", o.shape);
            }
        }
    }
}

#[test]
fn a_pen_stroke_runs_along_the_edge() {
    let mut h = ready(editor(), Tool::Draw(Kind::Pen));
    let (a, b) = (at(&h, 300.0, 100.0), at(&h, 520.0, 200.0));
    drag(&mut h, a, b);
    let Some(Shape::Pen { points }) = h.state().session.doc.objects.first().map(|o| o.shape.clone()) else { panic!("no pen stroke") };
    let last = points.last().unwrap();
    assert!((last.x - 400.0).abs() < 0.01, "on the edge: {last:?}");
    assert!((last.y - 200.0).abs() < 3.0, "and still following the pointer: {last:?}");
}

#[test]
fn a_step_badge_stays_whole_at_the_edge() {
    let mut h = ready(editor(), Tool::Draw(Kind::Step));
    let (a, b) = (at(&h, 300.0, 100.0), at(&h, 520.0, 100.0));
    drag(&mut h, a, b);
    let ed = h.state();
    let o = ed.session.doc.objects.first().unwrap();
    assert!(picture(ed).encloses(o.shape.bounds(&o.style)), "{:?}", o.shape.bounds(&o.style));
}

/// A drag with Shift held.
fn shift_drag(h: &mut Harness<'_, Editor>, from: Pos2, to: Pos2) {
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    h.run_steps(1);
    drag(h, from, to);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(1);
}

#[test]
fn a_shift_square_stops_at_the_edge_and_stays_square() {
    let mut h = ready(editor(), Tool::Draw(Kind::Rect));
    let (a, b) = (at(&h, 200.0, 150.0), at(&h, 480.0, 200.0));
    shift_drag(&mut h, a, b);
    let ed = h.state();
    let r = ed.session.doc.objects.first().and_then(|o| o.shape.rect()).unwrap();
    assert!(picture(ed).encloses(r), "{r:?}");
    assert!((r.w - r.h).abs() < 0.1, "square: {r:?}");
    assert!(r.w > 100.0, "as big as it fits: {r:?}");
}

#[test]
fn a_snapped_line_stops_at_the_edge_on_its_angle() {
    let mut h = ready(editor(), Tool::Draw(Kind::Line));
    let (a, b) = (at(&h, 200.0, 150.0), at(&h, 470.0, 400.0));
    shift_drag(&mut h, a, b);
    let ed = h.state();
    let Some(Shape::Line { from, to, .. }) = ed.session.doc.objects.first().map(|o| o.shape.clone()) else { panic!("no line") };
    assert!(picture(ed).contains(to), "{to:?}");
    assert!(((to.x - from.x).abs() - (to.y - from.y).abs()).abs() < 0.5, "still at 45 degrees: {from:?} to {to:?}");
}

#[test]
fn an_annotation_dragged_off_the_edge_grows_the_picture_and_back_on_it_the_growth_goes() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 100.0, 100.0, 80.0, 60.0);
    let mut h = ready(ed, Tool::Select);
    let (w, tall) = (h.state().session.doc.width(), h.state().session.doc.height());
    let a = at(&h, 140.0, 130.0);
    h.hover_at(a);
    h.run_steps(2);
    h.drag_at(a);
    h.run_steps(2);
    for x in [200.0, 300.0, 400.0, 500.0, 620.0] {
        let p = at(&h, x, 130.0);
        h.hover_at(p);
        h.run_steps(1);
    }
    let bounds = |h: &Harness<'_, Editor>| h.state().session.doc.get(id).map(|o| o.shape.bounds(&o.style)).unwrap();
    // Past the right edge it follows the pointer, and the picture has grown to hold it.
    let out = bounds(&h);
    assert!(out.right() > w as f32 + 150.0, "{out:?}");
    assert!(picture(h.state()).encloses(out), "{out:?}");
    assert!(h.state().session.doc.width() > w + 150);
    // Back on the picture and let go: the growth is not needed, and the picture is its own size.
    let p = at(&h, 240.0, 130.0);
    h.hover_at(p);
    h.run_steps(1);
    h.drop_at(p);
    h.run_steps(3);
    let r = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!((r.x - 200.0).abs() < 3.0, "under the pointer: {r:?}");
    assert_eq!((h.state().session.doc.width(), h.state().session.doc.height()), (w, tall));
    assert_eq!(h.state().session.undo_label(), Some("Move"));
    // Let go off the left edge: the picture stays grown, see-through where it is new.
    let (a, b) = (at(&h, 240.0, 130.0), at(&h, -20.0, 130.0));
    drag(&mut h, a, b);
    {
        let d = &h.state().session.doc;
        assert!(d.width() > w + 30 && d.height() == tall, "{} x {}", d.width(), d.height());
        assert_eq!(d.base.pixel(0, 0).map(|c| c.a), Some(0));
        let r = d.get(id).and_then(|o| o.shape.rect()).unwrap();
        assert!(r.x < 6.0, "at the new left edge: {r:?}");
    }
    crate::quick_tests::shot(&mut h, "canvas-grown");
    // One undo step: where it was, on the picture as it was.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().session.doc.width(), w);
}

#[test]
fn an_annotation_part_off_the_picture_is_held_by_it_once_it_is_moved() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, -50.0, 100.0, 80.0, 60.0);
    let mut h = ready(ed, Tool::Select);
    let w = h.state().session.doc.width();
    let (a, b) = (at(&h, 10.0, 130.0), at(&h, 20.0, 130.0));
    drag(&mut h, a, b);
    let d = &h.state().session.doc;
    let o = d.get(id).unwrap();
    // It moved in by what the pointer moved, and the picture grew by what is still off it.
    assert!(d.width() >= w + 36 && d.width() <= w + 48, "{}", d.width());
    assert!(picture(h.state()).encloses(o.shape.bounds(&o.style)), "{:?}", o.shape);
    assert!(o.shape.rect().is_some_and(|r| r.x < 6.0), "{:?}", o.shape);
}

#[test]
fn an_annotation_over_the_edge_is_not_picked_up_from_outside() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, -50.0, 100.0, 80.0, 60.0);
    let mut h = ready(ed, Tool::Select);
    let (a, b) = (at(&h, -20.0, 130.0), at(&h, 100.0, 130.0));
    drag(&mut h, a, b);
    let r = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert_eq!(r.x, -50.0, "{r:?}");
}

#[test]
fn a_handle_stops_at_the_edge() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 100.0, 100.0, 80.0, 60.0);
    ed.session.select(vec![id]);
    let mut h = ready(ed, Tool::Select);
    let (a, b) = (at(&h, 180.0, 160.0), at(&h, 520.0, 420.0));
    drag(&mut h, a, b);
    let r = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!((r.right() - 400.0).abs() < 0.01 && (r.bottom() - 300.0).abs() < 0.01, "{r:?}");
    assert_eq!(h.state().session.undo_label(), Some("Resize"));
}

#[test]
fn a_square_handle_stops_short_of_the_edge_rather_than_going_over() {
    let mut ed = editor();
    let style = Kind::Stamp.default_style();
    let stamp = screengrabcraft_model::StampKind::default();
    let rect = screengrabcraft_model::Rect::new(300.0, 100.0, 60.0, 60.0);
    let id = ed.session.doc.add(Shape::Stamp { rect, stamp }, style).unwrap();
    ed.session.select(vec![id]);
    let mut h = ready(ed, Tool::Select);
    let (a, b) = (at(&h, 360.0, 160.0), at(&h, 500.0, 170.0));
    drag(&mut h, a, b);
    let ed = h.state();
    let r = ed.session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!(picture(ed).encloses(r), "{r:?}");
}

#[test]
fn a_handle_on_the_edge_can_be_taken_from_just_outside() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 300.0, 100.0, 100.0, 60.0);
    ed.session.select(vec![id]);
    let mut h = ready(ed, Tool::Select);
    let scale = h.state().view.scale();
    let (a, b) = (at(&h, 400.0 + 4.0 / scale, 130.0), at(&h, 350.0, 130.0));
    drag(&mut h, a, b);
    let r = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!((r.w - 50.0).abs() < 8.0, "{r:?}");
}

#[test]
fn a_rubber_band_starts_on_the_picture_and_stays_on_it() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 300.0, 200.0, 40.0, 40.0);
    let mut h = ready(ed, Tool::Select);
    // From outside: nothing.
    let (a, b) = (at(&h, 250.0, -30.0), at(&h, 390.0, 290.0));
    h.hover_at(a);
    h.run_steps(2);
    h.drag_at(a);
    h.run_steps(2);
    h.hover_at(b);
    h.run_steps(2);
    assert!(h.state().drag.is_none(), "no band from outside");
    h.drop_at(b);
    h.run_steps(3);
    assert!(h.state().session.selected().is_empty());
    // From inside: as far as the edge, and it still selects.
    let (a, b) = (at(&h, 250.0, 150.0), at(&h, 500.0, 420.0));
    h.hover_at(a);
    h.run_steps(2);
    h.drag_at(a);
    h.run_steps(2);
    h.hover_at(b);
    h.run_steps(2);
    let Some(crate::canvas::Drag::Rubber { now, .. }) = h.state().drag.clone() else { panic!("no rubber band") };
    assert!(picture(h.state()).contains(now), "{now:?}");
    h.drop_at(b);
    h.run_steps(3);
    assert_eq!(h.state().session.selected(), vec![id]);
}

#[test]
fn a_crop_starts_on_the_picture_or_on_a_handle() {
    let mut h = ready(editor(), Tool::Crop);
    let whole = h.state().crop;
    let (a, b) = (at(&h, 200.0, -40.0), at(&h, 300.0, 200.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().crop, whole, "a drag from outside leaves the frame alone");
    // The frame's corner sits on the picture's: it can be taken from just outside.
    let scale = h.state().view.scale();
    let (a, b) = (at(&h, -3.0 / scale, -3.0 / scale), at(&h, 100.0, 50.0));
    drag(&mut h, a, b);
    let c = h.state().crop.expect("a crop frame");
    assert!((c.x - 100.0).abs() < 8.0 && (c.y - 50.0).abs() < 8.0, "{c:?}");
    let (a, b) = (at(&h, 400.0, 300.0), at(&h, 600.0, 500.0));
    drag(&mut h, a, b);
    let c = h.state().crop.expect("a crop frame");
    assert!(picture(h.state()).encloses(c), "{c:?}");
}

#[test]
fn what_a_click_places_near_an_edge_is_all_on_the_picture() {
    for kind in [Kind::Text, Kind::Callout, Kind::Step, Kind::Stamp, Kind::Magnify] {
        for (x, y) in [(398.0, 298.0), (2.0, 2.0), (398.0, 2.0), (2.0, 298.0)] {
            let mut h = ready(editor(), Tool::Draw(kind));
            let p = at(&h, x, y);
            click_at(&mut h, p);
            let ed = h.state();
            assert_eq!(ed.session.doc.objects.len(), 1, "{kind:?} at {x},{y}");
            let o = ed.session.doc.objects.first().unwrap();
            assert!(picture(ed).encloses(o.shape.bounds(&o.style)), "{kind:?} at {x},{y}: {:?}", o.shape.bounds(&o.style));
        }
    }
}

#[test]
fn what_a_click_places_fits_on_a_tiny_picture() {
    for kind in [Kind::Callout, Kind::Stamp, Kind::Magnify] {
        let mut ed = Editor::new(Box::new(NoServices), EditorSettings::default());
        ed.session.replace(Document::new(Raster::filled(60, 40, Color::WHITE).unwrap()));
        ed.view.fit_pending = true;
        let mut h = ready(ed, Tool::Draw(kind));
        let p = at(&h, 30.0, 20.0);
        click_at(&mut h, p);
        let ed = h.state();
        let o = ed.session.doc.objects.first().unwrap();
        assert!(ed.session.doc.bounds().inflate(o.style.width).encloses(o.shape.extent()), "{kind:?}: {:?}", o.shape.extent());
    }
}

#[test]
fn a_text_box_growing_past_the_bottom_moves_up() {
    let mut h = ready(editor(), Tool::Draw(Kind::Text));
    let p = at(&h, 100.0, 280.0);
    click_at(&mut h, p);
    assert!(h.state().editing.is_some());
    h.event(egui::Event::Text("one\ntwo\nthree\nfour\nfive".to_string()));
    h.run_steps(3);
    let ed = h.state();
    let o = ed.session.doc.objects.first().unwrap();
    let r = o.shape.rect().unwrap();
    assert!(r.h > 60.0, "it grew: {r:?}");
    assert!(picture(ed).encloses(o.shape.bounds(&o.style)), "{r:?}");
}

#[test]
fn pasted_text_is_all_on_the_picture() {
    let mut h = ready(editor(), Tool::Select);
    h.state_mut().view.center = screengrabcraft_model::Pt::new(200.0, 295.0);
    h.event(egui::Event::Paste("one\ntwo\nthree\nfour\nfive\nsix".to_string()));
    h.run_steps(3);
    let ed = h.state();
    let o = ed.session.doc.objects.first().expect("the pasted text");
    assert!(picture(ed).encloses(o.shape.bounds(&o.style)), "{:?}", o.shape.bounds(&o.style));
}

#[test]
fn the_arrow_keys_stop_at_the_edge() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 330.0, 100.0, 60.0, 60.0);
    ed.session.select(vec![id]);
    let mut h = ready(ed, Tool::Select);
    for _ in 0..30 {
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(1);
    }
    let ed = h.state();
    let o = ed.session.doc.get(id).unwrap();
    assert!(picture(ed).encloses(o.shape.bounds(&o.style)), "{:?}", o.shape.bounds(&o.style));
}

#[test]
fn a_thicker_line_or_bigger_badge_stays_on_the_picture() {
    let mut ed = editor();
    let style = Kind::Step.default_style();
    let center = screengrabcraft_model::Pt::new(385.0, 150.0);
    let id = ed.session.doc.add(Shape::step(center, 1), style).unwrap();
    ed.session.doc.bring_inside(id);
    ed.session.select(vec![id]);
    let bigger = screengrabcraft_model::Style { font_size: 60.0, ..style };
    crate::props::commit_style(&mut ed, Kind::Step, &style, &bigger, true);
    let o = ed.session.doc.get(id).unwrap();
    assert_eq!(o.style.font_size, 60.0);
    assert!(picture(&ed).encloses(o.shape.bounds(&o.style)), "{:?}", o.shape.bounds(&o.style));
}

#[test]
fn a_new_colour_leaves_an_annotation_over_the_edge_where_it_is() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 380.0, 100.0, 80.0, 60.0);
    ed.session.select(vec![id]);
    let style = ed.session.doc.get(id).unwrap().style;
    let blue = screengrabcraft_model::Style { stroke: Color::rgba(0, 0, 255, 255), ..style };
    crate::props::commit_style(&mut ed, Kind::Rect, &style, &blue, true);
    assert_eq!(ed.session.doc.get(id).and_then(|o| o.shape.rect()).map(|r| r.x), Some(380.0));
}

#[test]
fn the_cursor_says_nothing_can_be_drawn_outside_the_picture() {
    let mut h = ready(editor(), Tool::Draw(Kind::Rect));
    let p = at(&h, 200.0, 150.0);
    h.hover_at(p);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Crosshair);
    let p = at(&h, -30.0, 150.0);
    h.hover_at(p);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Default);
}

// ---- saving as the owner works, and deleting from the strip ----

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::autosave::{SaveJob, Saved, Status, TRASH};
use crate::services::{RecentItem, Services};

/// What a fake disk holds and what was done to it.
#[derive(Default)]
struct DiskState {
    files: BTreeMap<String, Vec<u8>>,
    /// How many times each file was written (its "modified" time).
    stamps: BTreeMap<String, u64>,
    writes: Vec<String>,
    trashed: Vec<String>,
    /// Saves are kept until `finish_saves` (a save under way on another thread).
    hold: bool,
    held: Vec<SaveJob>,
    done: Vec<Saved>,
    fail_writes: bool,
    fail_trash: bool,
    made: u32,
    thumbs_asked: Vec<(String, u64)>,
    /// The captures' tags, favourites and programs, as the host keeps them.
    library: screengrabcraft_model::Library,
    /// Where the next save dialog answers to save (else it's cancelled), what it was asked to
    /// save, and its answer, waiting to be polled.
    save_answer: Option<String>,
    asked_save: Vec<String>,
    /// The file types each save dialog offered.
    asked_types: Vec<Vec<crate::services::Filter>>,
    dialog: Option<crate::services::DialogResult>,
    /// Whether a picture can be made into a video here (as on the desktop), and the videos of
    /// pictures asked for: their format, how long, where, and the picture's size.
    videos: bool,
    stills: Vec<(crate::services::VideoFormat, u32, String, (u32, u32))>,
    /// The captures handed to a program the owner chose (Open With).
    opened_with: Vec<String>,
    /// How many times the editor's settings were saved.
    settings_saved: u32,
}

/// A host with a fake disk, shared with the test.
#[derive(Clone, Default)]
struct Disk(Rc<RefCell<DiskState>>);

impl Disk {
    fn with(files: &[(&str, Vec<u8>)]) -> Disk {
        let d = Disk::default();
        for (p, b) in files {
            d.put(p, b.clone());
        }
        d.0.borrow_mut().writes.clear();
        d
    }

    fn put(&self, path: &str, bytes: Vec<u8>) {
        let mut s = self.0.borrow_mut();
        s.files.insert(path.to_string(), bytes);
        *s.stamps.entry(path.to_string()).or_default() += 1;
        s.writes.push(path.to_string());
    }

    fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.0.borrow().files.get(path).cloned()
    }

    fn writes(&self) -> Vec<String> {
        self.0.borrow().writes.clone()
    }

    /// The saves held back are written now.
    fn finish_saves(&self) {
        let jobs = std::mem::take(&mut self.0.borrow_mut().held);
        for job in jobs {
            let done = job.run(&|p, b| self.write_file(p, b));
            self.0.borrow_mut().done.push(done);
        }
    }
}

impl Services for Disk {
    fn can_open_with(&self) -> Result<(), String> {
        Ok(())
    }

    fn open_file_with(&self, path: &str) -> Result<(), String> {
        self.0.borrow_mut().opened_with.push(path.to_string());
        Ok(())
    }

    fn request_save(&self, suggested_name: &str, filters: &[crate::services::Filter]) {
        let mut s = self.0.borrow_mut();
        s.asked_save.push(suggested_name.to_string());
        s.asked_types.push(filters.to_vec());
        s.dialog = Some(match s.save_answer.take() {
            Some(p) => crate::services::DialogResult::SaveTo(p),
            None => crate::services::DialogResult::Cancelled,
        });
    }

    fn poll_dialog(&self) -> Option<crate::services::DialogResult> {
        self.0.borrow_mut().dialog.take()
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.get(path).ok_or_else(|| "no such file".to_string())
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        if self.0.borrow().fail_writes {
            return Err("the disk is full".to_string());
        }
        self.put(path, bytes.to_vec());
        Ok(())
    }

    fn start_save(&self, job: SaveJob) -> Option<Saved> {
        if self.0.borrow().hold {
            self.0.borrow_mut().held.push(job);
            return None;
        }
        Some(job.run(&|p, b| self.write_file(p, b)))
    }

    fn poll_saved(&self) -> Option<Saved> {
        let mut s = self.0.borrow_mut();
        (!s.done.is_empty()).then(|| s.done.remove(0))
    }

    fn new_picture_path(&self, _source: &str) -> Result<String, String> {
        let mut s = self.0.borrow_mut();
        s.made += 1;
        Ok(format!("captures/Capture {}.png", s.made))
    }

    fn trash(&self, path: &str) -> Result<(), String> {
        let mut s = self.0.borrow_mut();
        if s.fail_trash {
            return Err("the bin is not there".to_string());
        }
        if s.files.remove(path).is_some() {
            s.trashed.push(path.to_string());
        }
        Ok(())
    }

    fn save_settings(&self, _settings: &EditorSettings) {
        self.0.borrow_mut().settings_saved += 1;
    }

    fn recent(&self) -> Vec<RecentItem> {
        let s = self.0.borrow();
        s.files
            .keys()
            .filter(|p| !p.ends_with(".sgcraft"))
            .map(|p| RecentItem {
                path: p.clone(),
                name: crate::editor::file_name(p),
                modified: s.stamps.get(p).copied().unwrap_or_default(),
                ..RecentItem::default()
            })
            .collect()
    }

    fn thumbnail(&self, path: &str, modified: u64) -> Option<Raster> {
        self.0.borrow_mut().thumbs_asked.push((path.to_string(), modified));
        Raster::filled(20, 10, Color::rgb(0, 0, 255)).ok()
    }

    fn library(&self, paths: &[String]) -> screengrabcraft_model::Library {
        let s = self.0.borrow();
        let mut out = screengrabcraft_model::Library::default();
        for p in paths {
            out.set(p, s.library.get(p));
        }
        out
    }

    fn run_library(&self, id: &str, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        screengrabcraft_engine::library::run(&mut self.0.borrow_mut().library, id, params).map_err(|e| e.to_string())
    }

    fn file_exists(&self, path: &str) -> bool {
        self.0.borrow().files.contains_key(path)
    }

    fn picture_video_formats(&self) -> Vec<crate::services::VideoFormat> {
        use crate::services::VideoFormat;
        if self.0.borrow().videos { vec![VideoFormat::Mp4, VideoFormat::Gif, VideoFormat::Apng] } else { Vec::new() }
    }

    /// Made as the desktop makes it (in a folder of the test's own), then kept on the fake disk;
    /// a disk that fails writes says so when it's done.
    fn export_picture_video(&self, job: crate::services::PictureVideoJob) -> Result<crate::services::VideoExport, String> {
        use crate::services::VideoFormat;
        use screengrabcraft_media::export::{Codec, StillAs, export_picture};
        let x = crate::services::VideoExport::default();
        let size = (job.picture.width(), job.picture.height());
        self.0.borrow_mut().stills.push((job.format, job.length_ms, job.out.clone(), size));
        let result = if self.0.borrow().fail_writes {
            Err("the disk is full".to_string())
        } else {
            let made = match job.format {
                VideoFormat::Gif => StillAs::Gif,
                VideoFormat::Apng => StillAs::Apng,
                _ => StillAs::Mp4(Codec::Av1),
            };
            let dir = std::env::temp_dir().join(format!("sgc-ui-still-{}-{}", std::process::id(), self.0.borrow().stills.len()));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let file = dir.join("made");
            let made = export_picture(&job.picture, made, u64::from(job.length_ms) * 1000, &file, &x.progress, &x.cancel);
            let bytes = made.map_err(|e| e.to_string()).and_then(|_| std::fs::read(&file).map_err(|e| e.to_string()));
            let _ = std::fs::remove_dir_all(&dir);
            bytes.map(|b| {
                self.put(&job.out, b);
                job.out.clone()
            })
        };
        *x.done.lock().unwrap() = Some(result);
        Ok(x)
    }
}

fn png(w: u32, h: u32, color: Color) -> Vec<u8> {
    screengrabcraft_render::encode(&Raster::filled(w, h, color).unwrap(), ImageFormat::Png, 100).unwrap()
}

/// The editor on a fake disk, the strip showing, with `path` open.
fn on_disk(disk: &Disk, path: Option<&str>) -> Harness<'static, Editor> {
    let settings = EditorSettings { show_tray: true, ..EditorSettings::default() };
    let mut h = harness(Editor::new(Box::new(disk.clone()), settings));
    h.run_steps(2);
    if let Some(p) = path {
        let ctx = h.ctx.clone();
        h.state_mut().open_path(&ctx, p);
        h.run_steps(2);
    }
    disk.0.borrow_mut().writes.clear();
    h
}

/// Draws an arrow across the middle of the picture.
fn draw_arrow(h: &mut Harness<'_, Editor>) {
    h.state_mut().set_tool(Tool::Draw(Kind::Arrow));
    let (w, ht) = (h.state().session.doc.width() as f32, h.state().session.doc.height() as f32);
    let (a, b) = (at(h, w * 0.2, ht * 0.3), at(h, w * 0.7, ht * 0.6));
    drag(h, a, b);
}

/// The side file as written.
fn side(disk: &Disk, path: &str) -> screengrabcraft_render::project::Project {
    screengrabcraft_render::project::read(&disk.get(path).expect("a side file")).unwrap()
}

#[test]
fn a_change_is_saved_a_second_later_with_no_prompt() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    assert!(disk.writes().is_empty(), "nothing yet: {:?}", disk.writes());
    h.run_steps(5);
    assert_eq!(disk.writes(), vec!["captures/a.sgcraft".to_string(), "captures/a.png".to_string()]);
    // Each step is a quarter of a second: the save comes a second after the change, not before.
    disk.0.borrow_mut().writes.clear();
    h.state_mut().session.execute("image.flip", &serde_json::json!({"horizontal": true})).unwrap();
    h.run_steps(4);
    assert!(disk.writes().is_empty(), "three quarters of a second later, still nothing");
    h.run_steps(1);
    assert_eq!(disk.writes().len(), 2);
    assert_eq!(side(&disk, "captures/a.sgcraft").doc.objects.len(), 1);
    // The picture itself has the arrow drawn in.
    let flat = screengrabcraft_render::decode(&disk.get("captures/a.png").unwrap()).unwrap();
    assert_ne!(flat, Raster::filled(400, 300, Color::WHITE).unwrap());
    assert_eq!(h.state().saver.status, Status::Saved);
    assert!(!h.state().session.dirty);
    h.run_steps(8);
    assert_eq!(disk.writes().len(), 2, "written once");
    // The side file says what the picture was before the flip.
    assert_eq!(side(&disk, "captures/a.sgcraft").original, Some(Raster::filled(400, 300, Color::WHITE).unwrap()));
}

#[test]
fn nothing_is_saved_in_the_middle_of_a_drag() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    h.run_steps(5);
    disk.0.borrow_mut().writes.clear();
    // A slow drag, seconds long.
    // Away from the arrow (a press on it would move it).
    let (a, b) = (at(&h, 20.0, 220.0), at(&h, 300.0, 290.0));
    h.state_mut().set_tool(Tool::Draw(Kind::Rect));
    h.hover_at(a);
    h.run_steps(1);
    h.drag_at(a);
    h.run_steps(1);
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        h.hover_at(pos2(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
        h.run_steps(1);
    }
    assert!(disk.writes().is_empty(), "three seconds of dragging, nothing written");
    h.drop_at(b);
    h.run_steps(6);
    assert_eq!(side(&disk, "captures/a.sgcraft").doc.objects.len(), 2);
}

#[test]
fn nothing_is_saved_while_text_is_typed() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    h.state_mut().set_tool(Tool::Draw(Kind::Text));
    let p = at(&h, 80.0, 80.0);
    click_at(&mut h, p);
    h.event(egui::Event::Text("Hello".to_string()));
    h.run_steps(8);
    assert!(h.state().editing.is_some());
    assert!(disk.writes().is_empty(), "{:?}", disk.writes());
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    assert_eq!(side(&disk, "captures/a.sgcraft").doc.objects.first().and_then(|o| o.shape.text().map(str::to_string)), Some("Hello".into()));
}

#[test]
fn the_original_is_kept_through_a_crop_and_reverting_is_one_undo_step() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    h.state_mut().session.execute("image.crop", &serde_json::json!({"x": 0, "y": 0, "w": 200, "h": 150})).unwrap();
    h.run_steps(6);
    let p = side(&disk, "captures/a.sgcraft");
    assert_eq!((p.doc.width(), p.doc.height()), (200, 150));
    assert_eq!(p.original, Some(Raster::filled(400, 300, Color::WHITE).unwrap()), "the picture as captured");
    let flat = screengrabcraft_render::decode(&disk.get("captures/a.png").unwrap()).unwrap();
    assert_eq!((flat.width(), flat.height()), (200, 150), "the picture is the cropped one");

    // Opened again, it still knows its original.
    let mut h = on_disk(&disk, Some("captures/a.png"));
    assert_eq!(h.state().session.doc.width(), 200);
    assert!(h.state().can_revert());
    h.state_mut().revert_to_original();
    h.run_steps(1);
    let ed = h.state();
    assert_eq!((ed.session.doc.width(), ed.session.doc.height()), (400, 300));
    assert!(ed.session.doc.objects.is_empty());
    assert_eq!(ed.session.undo_label(), Some("Revert to Original"));
    assert!(!ed.can_revert());
    h.run_steps(6);
    let flat = screengrabcraft_render::decode(&disk.get("captures/a.png").unwrap()).unwrap();
    assert_eq!(flat, Raster::filled(400, 300, Color::WHITE).unwrap(), "the picture as captured again");
    // Undo brings the changes back, in one step.
    assert!(h.state_mut().session.undo());
    assert_eq!(h.state().session.doc.width(), 200);
    assert_eq!(h.state().session.doc.objects.len(), 1);
    // And goes on back through what was done before the capture was opened again.
    assert_eq!(h.state().session.undo_label(), Some("Crop"));
    assert!(h.state_mut().session.undo());
    assert_eq!(h.state().session.doc.width(), 400);
    assert!(h.state_mut().session.undo());
    assert!(h.state().session.doc.objects.is_empty());
    assert!(!h.state().session.can_undo());
}

#[test]
fn a_side_file_from_before_still_opens_and_the_picture_is_its_original() {
    // Saved by an older version: no original in it, and the picture beside it never rewritten.
    let mut doc = Document::new(Raster::filled(200, 100, Color::WHITE).unwrap());
    doc.add(
        Shape::Arrow {
            from: screengrabcraft_model::Pt::new(5.0, 5.0),
            to: screengrabcraft_model::Pt::new(50.0, 50.0),
            heads: Default::default(),
            bend: 0.0,
            head: Default::default(),
        },
        Kind::Arrow.default_style(),
    )
    .unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&screengrabcraft_render::project::save(&doc).unwrap()).unwrap();
    v["version"] = serde_json::json!(1);
    let disk = Disk::with(&[("captures/old.png", png(400, 300, Color::WHITE)), ("captures/old.sgcraft", serde_json::to_vec(&v).unwrap())]);
    let h = on_disk(&disk, Some("captures/old.png"));
    let ed = h.state();
    assert_eq!(ed.session.doc.objects.len(), 1);
    assert_eq!((ed.session.doc.width(), ed.session.doc.height()), (200, 100));
    assert_eq!(ed.original, Some(Raster::filled(400, 300, Color::WHITE).unwrap()));
    assert!(ed.can_revert());
}

#[test]
fn an_animated_gif_is_never_written_again() {
    let mut w = screengrabcraft_render::anim::GifWriter::new(Vec::new(), 40, 30).unwrap();
    for color in [Color::RED, Color::rgb(0, 0, 255)] {
        w.push(Raster::filled(40, 30, color).unwrap(), 100).unwrap();
    }
    let gif = w.finish(100).unwrap().0;
    let disk = Disk::with(&[("captures/rec.gif", gif.clone())]);
    let mut h = on_disk(&disk, Some("captures/rec.gif"));
    h.get_by_label("Play");
    draw_arrow(&mut h);
    h.run_steps(6);
    assert_eq!(disk.writes(), vec!["captures/rec.sgcraft".to_string()]);
    assert_eq!(disk.get("captures/rec.gif"), Some(gif.clone()), "the recording is as it was");
    let note = h.state().saver.note.clone().unwrap_or_default();
    assert!(note.contains("rec.gif is kept as it is"), "{note}");
    h.get_by_label(&note);
    // Said once: the next save is just "Saved".
    draw_arrow(&mut h);
    h.run_steps(6);
    assert!(h.state().saver.note.is_none());
    h.get_by_label("Saved");
    assert_eq!(disk.get("captures/rec.gif"), Some(gif));
}

#[test]
fn a_pasted_picture_gets_a_file_on_its_first_change() {
    let disk = Disk::default();
    let mut h = on_disk(&disk, None);
    h.state_mut().open_picture(Raster::filled(300, 200, Color::WHITE).unwrap(), None);
    h.run_steps(6);
    assert!(disk.writes().is_empty(), "not until it changes");
    draw_arrow(&mut h);
    h.run_steps(6);
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/Capture 1.png"));
    assert_eq!(h.state().name, "Capture 1");
    assert!(disk.get("captures/Capture 1.png").is_some());
    assert_eq!(side(&disk, "captures/Capture 1.sgcraft").original, Some(Raster::filled(300, 200, Color::WHITE).unwrap()));
}

#[test]
fn ctrl_s_saves_at_once_without_a_dialog() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(1);
    assert!(disk.writes().contains(&"captures/a.sgcraft".to_string()), "{:?}", disk.writes());
    assert!(!h.state().saving_project, "no dialog");
}

#[test]
fn closing_finishes_the_save_first_and_asks_nothing() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    disk.0.borrow_mut().hold = true;
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    assert!(!h.state_mut().close_requested(), "the change isn't written yet");
    h.run_steps(2);
    assert!(h.query_by_label("Save your changes?").is_none());
    assert!(!h.state().quit_requested, "still being written");
    disk.finish_saves();
    h.run_steps(2);
    assert!(h.state().quit_requested && h.state().close_confirmed);
    assert!(h.state_mut().close_requested());
    assert_eq!(side(&disk, "captures/a.sgcraft").doc.objects.len(), 1);
}

#[test]
fn a_failed_save_keeps_the_window_open_and_offers_save_as() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    disk.0.borrow_mut().fail_writes = true;
    draw_arrow(&mut h);
    h.run_steps(6);
    assert!(matches!(h.state().saver.status, Status::Failed(_)));
    assert!(!h.state_mut().close_requested());
    h.run_steps(3);
    assert!(!h.state().quit_requested, "the window stays open");
    h.get_by_label("Save As…");
    h.get_by_label("Discard Changes").click();
    h.run_steps(3);
    assert!(h.state().quit_requested, "let go on the owner's word");
}

/// The Image Editor's Save As button, as screen readers (and tests) know it.
const SAVE_AS: &str = "Save As: the project, a picture, or a short video of it (Ctrl+Shift+S)";

/// How many pixels of a picture aren't white.
fn drawn_on(pic: &Raster) -> usize {
    pic.pixels().chunks(4).filter(|p| p[..3] != [255, 255, 255]).count()
}

/// An animated PNG's frames as a player shows them, and each one's time (ms).
fn apng_frames(bytes: Vec<u8>) -> Vec<(Raster, u32)> {
    use image::AnimationDecoder;
    let dec = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).unwrap().apng().unwrap();
    dec.into_frames()
        .map(|f| {
            let f = f.unwrap();
            let (num, den) = f.delay().numer_denom_ms();
            let img = f.into_buffer();
            (Raster::new(img.width(), img.height(), img.into_raw()).unwrap(), num / den.max(1))
        })
        .collect()
}

#[test]
fn save_as_is_one_dialog_of_the_project_pictures_and_videos_and_a_picture_type_saves_the_picture() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    disk.0.borrow_mut().videos = true;
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    disk.0.borrow_mut().save_answer = Some("exports/a.jpg".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(2);
    let types = disk.0.borrow().asked_types.last().cloned().unwrap();
    let names: Vec<&str> = types.iter().map(|f| f.0).collect();
    assert_eq!(names.first(), Some(&"ScreenGrabCraft project"), "named as the project to begin with");
    for n in ["PNG picture", "JPEG picture", "WebP picture (lossless)", "GIF picture", "PDF document", "MP4 video", "Animated PNG"] {
        assert!(names.contains(&n), "{n}: {names:?}");
    }
    assert_eq!(disk.0.borrow().asked_save.last().map(String::as_str), Some("a.sgcraft"));
    // A picture's name: the picture, its arrow drawn, as that kind of picture.
    let jpg = disk.get("exports/a.jpg").expect("the picture was written");
    assert!(jpg.starts_with(&[0xFF, 0xD8]), "a JPEG");
    let pic = screengrabcraft_render::decode(&jpg).unwrap();
    assert_eq!((pic.width(), pic.height()), (400, 300));
    assert!(drawn_on(&pic) > 200, "the arrow is on it");
    assert!(h.state().toast_text().is_some_and(|t| t.contains("a.jpg")), "{:?}", h.state().toast_text());
    // Ctrl+S still saves the project where it was, with no dialog.
    let asked = disk.0.borrow().asked_save.len();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(1);
    assert!(disk.writes().contains(&"captures/a.sgcraft".to_string()), "{:?}", disk.writes());
    assert_eq!(disk.0.borrow().asked_save.len(), asked);
}

#[test]
fn save_as_a_video_type_makes_a_short_video_of_the_picture_as_drawn() {
    use crate::save_as::StillStep;
    use crate::services::VideoFormat;
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    disk.0.borrow_mut().videos = true;
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    // Animated PNG, by Ctrl+Shift+S: Save as a Video asks how long (five seconds to begin with).
    disk.0.borrow_mut().save_answer = Some("exports/a.apng".into());
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S);
    h.run_steps(4);
    for label in ["a.apng", "Format", "How long"] {
        assert!(h.query_all_by_label(label).next().is_some(), "{label}");
    }
    match h.state_mut().still.as_mut() {
        Some(StillStep::Choose(c)) => {
            assert_eq!((c.format, c.seconds), (VideoFormat::Apng, 5));
            c.seconds = 3;
        }
        _ => panic!("Save as a Video is open"),
    }
    h.get_by_label("Save").click();
    h.run_steps(3);
    let (format, ms, out, size) = disk.0.borrow().stills.last().cloned().unwrap();
    assert_eq!((format, ms, out.as_str(), size), (VideoFormat::Apng, 3000, "exports/a.apng", (400, 300)));
    let frames = apng_frames(disk.get("exports/a.apng").expect("the video was written"));
    assert_eq!(frames.len(), 1, "one picture");
    assert_eq!(frames[0].1, 3000, "shown for three seconds");
    assert_eq!((frames[0].0.width(), frames[0].0.height()), (400, 300));
    assert!(drawn_on(&frames[0].0) > 200, "the arrow is on it");
    assert!(h.state().still.is_none());
    assert!(h.state().toast_text().is_some_and(|t| t.contains("a.apng")), "{:?}", h.state().toast_text());

    // MP4, by the dialog's type; the length asked last time offered again; changed to a GIF in
    // the window, its name follows.
    disk.0.borrow_mut().save_answer = Some("exports/a.mp4".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(4);
    match h.state_mut().still.as_mut() {
        Some(StillStep::Choose(c)) => {
            assert_eq!((c.format, c.seconds, c.path.as_str()), (VideoFormat::Mp4, 3, "exports/a.mp4"));
            c.seconds = 1;
        }
        _ => panic!("Save as a Video is open"),
    }
    h.get_by_label("Save").click();
    h.run_steps(3);
    let mp4 = disk.get("exports/a.mp4").expect("the MP4 was written");
    assert!(mp4.windows(4).any(|w| w == b"ftyp") && mp4.windows(4).any(|w| w == b"moov"), "an MP4");

    disk.0.borrow_mut().save_answer = Some("exports/b.apng".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(4);
    if let Some(StillStep::Choose(c)) = h.state_mut().still.as_mut() {
        c.format = VideoFormat::Gif;
        c.path = std::path::Path::new(&c.path).with_extension("gif").to_string_lossy().to_string();
    }
    h.get_by_label("Save").click();
    h.run_steps(3);
    let gif = disk.get("exports/b.gif").expect("the GIF was written");
    assert!(gif.starts_with(b"GIF89a"));
    let (format, ms, ..) = disk.0.borrow().stills.last().cloned().unwrap();
    assert_eq!((format, ms), (VideoFormat::Gif, 1000));

    // Cancel: nothing made.
    let made = disk.0.borrow().stills.len();
    disk.0.borrow_mut().save_answer = Some("exports/c.apng".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(4);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().still.is_none());
    assert_eq!(disk.0.borrow().stills.len(), made);
}

#[test]
fn save_as_that_cannot_be_written_says_why_and_never_panics() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    disk.0.borrow_mut().videos = true;
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    h.run_steps(6);
    disk.0.borrow_mut().fail_writes = true;
    // A video that can't be written: the owner is told why.
    disk.0.borrow_mut().save_answer = Some("Z:/nowhere/a.apng".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(4);
    h.get_by_label("Save").click();
    h.run_steps(3);
    assert!(h.state().still.is_none());
    assert!(
        h.state().toast_text().is_some_and(|t| t.contains("could not be made") && t.contains("the disk is full")),
        "{:?}",
        h.state().toast_text()
    );
    // A picture that can't be written: told too.
    disk.0.borrow_mut().save_answer = Some("Z:/nowhere/a.webp".into());
    h.get_by_label(SAVE_AS).click();
    h.run_steps(2);
    assert!(h.state().toast_text().is_some_and(|t| t.contains("the disk is full")), "{:?}", h.state().toast_text());
    // Names of no type it knows, or none at all: the project, under that name.
    disk.0.borrow_mut().fail_writes = false;
    for junk in ["exports/a.xyz", "exports/b", "exports/.", "exports/c.apng.", "exports/d.mp4 "] {
        disk.0.borrow_mut().save_answer = Some(junk.into());
        h.get_by_label(SAVE_AS).click();
        h.run_steps(2);
        assert!(h.state().still.is_none(), "{junk}");
    }
    assert!(disk.get("exports/a.xyz.sgcraft").is_some() && disk.get("exports/b.sgcraft").is_some());
}

/// The Image Editor's Save As, for the eye (SGC_SHOTS=<folder>): its button on the tool bar,
/// and Save as a Video.
#[test]
fn save_as_in_the_image_editor_for_the_eye() {
    let Ok(dir) = std::env::var("SGC_SHOTS") else { return };
    let disk = Disk::with(&[("captures/Login page.png", png(900, 560, Color::rgb(0xF4, 0xF6, 0xFA)))]);
    disk.0.borrow_mut().videos = true;
    let mut h = on_disk(&disk, Some("captures/Login page.png"));
    crate::install_fonts(&h.ctx);
    draw_arrow(&mut h);
    h.run_steps(3);
    let button = h.get_by_label(SAVE_AS).rect().center();
    h.hover_at(button);
    h.run_steps(4);
    if let Ok(img) = h.render() {
        let _ = img.save(format!("{dir}/save-as-image-editor.png"));
    }
    disk.0.borrow_mut().save_answer = Some("C:/Users/You/Videos/Login page.apng".into());
    // (Its tip is showing, by the same name: the button is pressed by what it does.)
    h.hover_at(pos2(600.0, 500.0));
    h.state_mut().save_as();
    h.run_steps(6);
    if let Ok(img) = h.render() {
        let _ = img.save(format!("{dir}/save-as-image-editor-video.png"));
    }
}

#[test]
fn opening_another_picture_saves_this_one_first() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE)), ("captures/b.png", png(100, 80, Color::RED))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    let ctx = h.ctx.clone();
    h.state_mut().open_path(&ctx, "captures/b.png");
    h.run_steps(2);
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/b.png"));
    assert_eq!(side(&disk, "captures/a.sgcraft").doc.objects.len(), 1, "a's arrow was saved on the way");
}

/// Hovers the thumbnail of `name` in the strip and clicks its delete button.
fn delete_from_strip(h: &mut Harness<'_, Editor>, name: &str) {
    let thumb = h.get_by_label(name).rect().center();
    h.hover_at(thumb);
    h.run_steps(2);
    h.get_by_label(&crate::strip::delete_label(name)).click();
    h.run_steps(3);
}

#[test]
fn a_capture_is_deleted_from_the_strip_with_its_side_file() {
    let disk = Disk::with(&[
        ("captures/a.png", png(400, 300, Color::WHITE)),
        ("captures/b.png", png(100, 80, Color::RED)),
        ("captures/b.sgcraft", screengrabcraft_render::project::save(&Document::new(Raster::filled(100, 80, Color::RED).unwrap())).unwrap()),
    ]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    assert!(h.query_by_label(&crate::strip::delete_label("b.png")).is_none(), "only on the one under the pointer");
    delete_from_strip(&mut h, "b.png");
    assert_eq!(disk.0.borrow().trashed, vec!["captures/b.png".to_string(), "captures/b.sgcraft".to_string()]);
    assert!(h.state().recent.iter().all(|r| r.path != "captures/b.png"));
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/a.png"), "the open one stays open");
    h.get_by_label(&format!("Moved b.png to the {TRASH}"));
}

#[test]
fn deleting_the_open_capture_opens_the_next_and_never_writes_it_back() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE)), ("captures/b.png", png(100, 80, Color::RED))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    h.run_steps(5);
    // Another change, its save under way on another thread when the delete comes.
    disk.0.borrow_mut().hold = true;
    draw_arrow(&mut h);
    h.run_steps(5);
    assert_eq!(disk.0.borrow().held.len(), 1);
    delete_from_strip(&mut h, "a.png");
    assert!(disk.0.borrow().trashed.is_empty(), "not while a save could write it back");
    disk.finish_saves();
    h.run_steps(3);
    assert_eq!(disk.0.borrow().trashed, vec!["captures/a.png".to_string(), "captures/a.sgcraft".to_string()]);
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/b.png"), "the next one opens");
    disk.0.borrow_mut().hold = false;
    h.run_steps(12);
    assert!(disk.get("captures/a.png").is_none() && disk.get("captures/a.sgcraft").is_none(), "nothing written back");
}

#[test]
fn deleting_the_last_capture_leaves_an_empty_document() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    delete_from_strip(&mut h, "a.png");
    let ed = h.state();
    assert!(ed.picture_path.is_none() && ed.project_path.is_none());
    assert!(ed.session.doc.objects.is_empty());
    assert_eq!(ed.name, "Untitled");
}

#[test]
fn a_capture_the_bin_refuses_stays_where_it_is() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE)), ("captures/b.png", png(100, 80, Color::RED))]);
    disk.0.borrow_mut().fail_trash = true;
    let mut h = on_disk(&disk, Some("captures/a.png"));
    delete_from_strip(&mut h, "a.png");
    assert!(disk.get("captures/a.png").is_some());
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/a.png"));
    h.get_by_label(&format!("a.png couldn't be moved to the {TRASH}: the bin is not there"));
}

#[test]
fn a_picture_written_again_gets_a_new_thumbnail() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    let asked = |d: &Disk| d.0.borrow().thumbs_asked.iter().filter(|(p, _)| p == "captures/a.png").map(|(_, m)| *m).collect::<Vec<_>>();
    assert_eq!(asked(&disk), vec![1]);
    draw_arrow(&mut h);
    h.run_steps(6);
    assert_eq!(asked(&disk), vec![1, 2], "asked again once rewritten");
}

// ---- the tool remembered, the bigger tool bar and strip ----

/// A host that keeps the settings it's given, as the settings file would.
struct KeepsSettings(Rc<RefCell<Option<EditorSettings>>>);

impl Services for KeepsSettings {
    fn has_paths(&self) -> bool {
        false
    }

    fn save_settings(&self, settings: &EditorSettings) {
        *self.0.borrow_mut() = Some(settings.clone());
    }
}

#[test]
fn the_last_drawing_tool_and_stamp_are_there_after_a_restart() {
    let kept = Rc::new(RefCell::new(None));
    let ed = Editor::new(Box::new(KeepsSettings(kept.clone())), EditorSettings::default());
    assert_eq!(ed.tool, Tool::Draw(Kind::Arrow), "the first time, the arrow");
    let mut h = ready(ed, Tool::Draw(Kind::Callout));
    // Picking the stamp, and one of the stamps, in the properties.
    h.key_press(egui::Key::G);
    h.run_steps(2);
    h.get_by_label("Cross").click();
    h.run_steps(2);
    // Selecting isn't drawing: the stamp tool stays the one remembered.
    h.state_mut().set_tool(Tool::Select);
    let saved = kept.borrow().clone().expect("settings saved");
    assert_eq!(saved.tool, Some(Kind::Stamp));
    assert_eq!(saved.stamp, Some(screengrabcraft_model::StampKind::Cross));

    // Closed and opened again: through the settings file's text, as on the disk.
    let reread = EditorSettings::from_json(&serde_json::to_string(&saved).unwrap());
    let ed = Editor::new(Box::new(NoServices), reread);
    assert_eq!(ed.tool, Tool::Draw(Kind::Stamp));
    assert_eq!(ed.stamp(), screengrabcraft_model::StampKind::Cross);

    // A rectangle picked with its key.
    let mut h = ready(Editor::new(Box::new(KeepsSettings(kept.clone())), EditorSettings::default()), Tool::Select);
    h.key_press(egui::Key::R);
    h.run_steps(1);
    assert_eq!(kept.borrow().as_ref().and_then(|s| s.tool), Some(Kind::Rect));
}

#[test]
fn a_tool_no_longer_on_the_bar_starts_as_the_arrow() {
    let settings = EditorSettings { tool: Some(Kind::Image), ..EditorSettings::default() };
    assert_eq!(Editor::new(Box::new(NoServices), settings).tool, Tool::Draw(Kind::Arrow));
}

#[test]
fn the_bigger_tool_bar_fits_a_1280_window_even_while_cropping() {
    let mut ed = editor();
    ed.tool = Tool::Crop;
    let mut h = Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, ed: &mut Editor| {
            let ctx = ui.ctx().clone();
            ed.logic(&ctx);
            ed.ui(ui);
        },
        ed,
    );
    h.run_steps(4);
    let last = h.get_by_label("Delete the selection (Del)").rect();
    let zoom_out = h.get_by_label("Zoom out (Ctrl+-)").rect();
    assert!(last.max.x + 8.0 <= zoom_out.min.x, "{last:?} runs into {zoom_out:?}");
    let arrow = h.get_by_label("Arrow (A)").rect();
    assert!(arrow.width() >= 30.0 * 1.25 && arrow.height() >= 30.0 * 1.25, "{arrow:?}");
    // The crop's own buttons are in its panel, clear of the canvas and the tool bar.
    let apply = h.get_by_label("Apply Crop").rect();
    assert!(apply.min.y > last.max.y && apply.min.x >= h.state().view.canvas.max.x, "{apply:?}");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Select);
    assert!(h.query_by_label("Apply Crop").is_none());
}

#[test]
fn the_strip_has_bigger_thumbnails_with_room_between_them() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE)), ("captures/b.png", png(100, 80, Color::RED))]);
    let h = on_disk(&disk, None);
    let (a, b) = (h.get_by_label("a.png").rect(), h.get_by_label("b.png").rect());
    assert!(a.height() >= crate::strip::THUMB - 0.5 && a.height() >= 72.0 * 1.25 - 0.5, "{a:?}");
    assert!((b.min.x - a.max.x).abs() >= 12.0, "room between: {a:?} {b:?}");
}

// ---- fitting the picture to the window ----

/// Where the picture's middle is on the screen, against the canvas's middle.
fn off_centre(h: &Harness<'_, Editor>) -> f32 {
    let ed = h.state();
    let (w, ht) = (ed.session.doc.width() as f32, ed.session.doc.height() as f32);
    ed.view.to_screen(screengrabcraft_model::Pt::new(w / 2.0, ht / 2.0)).distance(ed.view.canvas.center())
}

/// Whether the whole picture is in the canvas.
fn all_in_view(h: &Harness<'_, Editor>) -> bool {
    let ed = h.state();
    ed.view.canvas.expand(0.5).contains_rect(ed.view.rect_to_screen(ed.session.doc.bounds()))
}

fn with_picture(w: u32, h: u32) -> Harness<'static, Editor> {
    let mut ed = Editor::new(Box::new(NoServices), EditorSettings::default());
    ed.session.replace(Document::new(Raster::filled(w, h, Color::WHITE).unwrap()));
    let mut h = harness(ed);
    h.run_steps(4);
    h
}

#[test]
fn a_small_picture_shows_at_actual_size_in_the_middle() {
    let mut h = with_picture(200, 100);
    assert_eq!(h.state().view.zoom, 1.0, "never zoomed in past 100%");
    assert!(off_centre(&h) < 1.0, "{}", off_centre(&h));
    // Zoom to Fit keeps to the same rule.
    h.state_mut().view.zoom_by(3.0, None);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(2);
    assert_eq!(h.state().view.zoom, 1.0);
    assert!(off_centre(&h) < 1.0);
}

#[test]
fn a_big_picture_fits_the_window_and_fits_again_when_it_is_resized() {
    let mut h = with_picture(3000, 2000);
    assert!(h.state().view.zoom < 1.0 && all_in_view(&h));
    let before = h.state().view.zoom;
    // The owner's own zoom holds, until the window changes.
    h.state_mut().view.zoom_by(2.0, None);
    h.run_steps(2);
    assert!((h.state().view.zoom - before * 2.0).abs() < 1e-4);
    h.set_size(egui::vec2(900.0, 650.0));
    h.run_steps(3);
    assert!(h.state().view.zoom < before, "zoomed out for the smaller window");
    assert!(all_in_view(&h) && off_centre(&h) < 1.0);
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(3);
    assert!(h.state().view.zoom > before && all_in_view(&h) && off_centre(&h) < 1.0);
}

#[test]
fn a_cropped_picture_is_centred_and_fitted_again_and_so_is_its_undo() {
    let mut h = with_picture(3000, 2000);
    let fitted = h.state().view.zoom;
    // Moved aside and zoomed in by the owner.
    h.state_mut().view.zoom_by(4.0, None);
    h.state_mut().view.center = screengrabcraft_model::Pt::new(100.0, 100.0);
    h.state_mut().session.execute("image.crop", &serde_json::json!({"x": 0, "y": 0, "w": 300, "h": 200})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().view.zoom, 1.0, "small now: actual size, no more");
    assert!(off_centre(&h) < 1.0);
    assert!(h.state_mut().session.undo());
    h.run_steps(2);
    assert!((h.state().view.zoom - fitted).abs() < 1e-4 && off_centre(&h) < 1.0 && all_in_view(&h));
    // A rotation and a resize are fitted too.
    h.state_mut().session.execute("image.rotate", &serde_json::json!({"degrees": 90})).unwrap();
    h.run_steps(2);
    assert!(all_in_view(&h) && off_centre(&h) < 1.0);
    h.state_mut().view.zoom_by(5.0, None);
    h.state_mut().session.execute("image.resize", &serde_json::json!({"width": 150, "height": 225})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().view.zoom, 1.0);
    assert!(off_centre(&h) < 1.0);
}

#[test]
fn drawing_leaves_the_owners_zoom_alone() {
    let mut h = with_picture(400, 300);
    h.state_mut().view.zoom_by(1.5, None);
    h.run_steps(1);
    let (zoom, centre) = (h.state().view.zoom, h.state().view.center);
    h.state_mut().set_tool(Tool::Draw(Kind::Rect));
    let (a, b) = (at(&h, 150.0, 120.0), at(&h, 250.0, 180.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().session.doc.objects.len(), 1);
    assert_eq!((h.state().view.zoom, h.state().view.center), (zoom, centre));
}

#[test]
fn the_view_still_pans_from_outside_the_picture() {
    let mut h = ready(editor(), Tool::Draw(Kind::Rect));
    let before = h.state().view.center;
    let (a, b) = (at(&h, -30.0, 150.0), at(&h, 20.0, 180.0));
    h.hover_at(a);
    h.run_steps(2);
    let middle = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed, modifiers: egui::Modifiers::NONE };
    h.event(middle(a, true));
    h.run_steps(2);
    h.hover_at(b);
    h.run_steps(2);
    h.event(middle(b, false));
    h.run_steps(2);
    assert!(h.state().view.center.distance(before) > 10.0, "{:?}", h.state().view.center);
    assert!(h.state().session.doc.objects.is_empty());
}

#[test]
fn undo_still_works_after_the_editor_is_closed_and_the_capture_opened_again() {
    let disk = Disk::with(&[("captures/a.png", png(400, 300, Color::WHITE))]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    draw_arrow(&mut h);
    h.state_mut().session.execute("image.flip", &serde_json::json!({"horizontal": true})).unwrap();
    h.run_steps(6);
    assert_eq!(side(&disk, "captures/a.sgcraft").history.undo.len(), 2);
    // A new editor, as after closing it: the capture opens with its two steps to undo.
    let mut h = on_disk(&disk, Some("captures/a.png"));
    assert!(h.state().session.can_undo());
    assert_eq!(h.state().session.undo_label(), Some("Flip"));
    h.state_mut().session.execute("edit.undo", &serde_json::json!({})).unwrap();
    h.state_mut().session.execute("edit.undo", &serde_json::json!({})).unwrap();
    assert!(h.state().session.doc.objects.is_empty(), "the arrow is undone too");
    assert!(!h.state().session.can_undo());
    // And redone.
    h.state_mut().session.execute("edit.redo", &serde_json::json!({})).unwrap();
    assert_eq!(h.state().session.doc.objects.len(), 1);
}

/// A rectangle drawn across the middle; the Rectangle tool stays chosen.
fn draw_rect(h: &mut Harness<'_, Editor>) -> screengrabcraft_model::ObjectId {
    h.state_mut().set_tool(Tool::Draw(Kind::Rect));
    let (a, b) = (at(h, 100.0, 80.0), at(h, 260.0, 200.0));
    drag(h, a, b);
    *h.state().session.selected().first().expect("the new box is selected")
}

fn rect_of(h: &Harness<'_, Editor>, id: screengrabcraft_model::ObjectId) -> screengrabcraft_model::Rect {
    match h.state().session.doc.get(id).map(|o| o.shape.clone()) {
        Some(Shape::Rect { rect, .. }) => rect,
        other => panic!("not a box: {other:?}"),
    }
}

#[test]
fn with_the_box_tool_a_drag_on_a_box_moves_it_instead_of_drawing_another() {
    let mut h = harness(editor());
    h.run_steps(2);
    let id = draw_rect(&mut h);
    let before = rect_of(&h, id);
    // On its border (a hollow box is held by its line), with the Rectangle tool still chosen.
    let (a, b) = (at(&h, 130.0, 80.0), at(&h, 160.0, 110.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().session.doc.objects.len(), 1, "no second box");
    let after = rect_of(&h, id);
    assert!((after.x - before.x - 30.0).abs() < 2.0 && (after.y - before.y - 30.0).abs() < 2.0, "{before:?} → {after:?}");
}

#[test]
fn a_handle_takes_hold_even_when_the_press_is_a_little_off() {
    let mut h = harness(editor());
    h.run_steps(2);
    let id = draw_rect(&mut h);
    let corner = at(&h, 260.0, 200.0);
    // Ten points off the bottom right handle, outside what's drawn of it.
    let from = egui::pos2(corner.x + 7.0, corner.y + 7.0);
    drag(&mut h, from, egui::pos2(from.x + 40.0, from.y + 20.0));
    assert_eq!(h.state().session.doc.objects.len(), 1, "it didn't draw a new box");
    let r = rect_of(&h, id);
    assert!(r.w > 170.0 && r.h > 125.0, "the box grew: {r:?}");
}

#[test]
fn a_click_on_a_box_selects_it_whatever_the_tool() {
    let mut h = harness(editor());
    h.run_steps(2);
    let id = draw_rect(&mut h);
    h.state_mut().session.select(Vec::new());
    h.state_mut().set_tool(Tool::Draw(Kind::Arrow));
    let p = at(&h, 100.0, 140.0);
    click_at(&mut h, p);
    h.run_steps(2);
    assert_eq!(h.state().session.selected(), vec![id]);
}

#[test]
fn boxes_ellipses_and_callouts_show_their_fill_without_opening_anything() {
    for tool in [Kind::Rect, Kind::Ellipse, Kind::Callout] {
        let mut h = harness(editor());
        h.state_mut().set_tool(Tool::Draw(tool));
        h.run_steps(2);
        assert!(h.query_by_label("Fill colour").is_some(), "{tool:?}");
    }
    let mut h = harness(editor());
    h.state_mut().set_tool(Tool::Draw(Kind::Arrow));
    h.run_steps(2);
    assert!(h.query_by_label("Fill colour").is_none());
}

#[test]
fn the_file_menu_has_room_between_its_items() {
    let mut h = harness(editor());
    h.run_steps(2);
    h.get_by_label("File").click();
    h.run_steps(3);
    let open = h.get_by_label("New from Clipboard").rect();
    let save = h.get_by_label("Close Window").rect();
    assert!(open.height() >= 26.0, "an item is {} points tall", open.height());
    assert!(open.width() >= 180.0, "the menu is {} points wide", open.width());
    assert!(save.min.y > open.max.y);
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/file-menu.png"));
    }
}

#[test]
fn clicking_a_stamp_again_selects_it_and_dragging_it_moves_it_without_adding_another() {
    // Where it is put exactly, not snapped to the picture's middle on the way.
    let mut ed = editor();
    ed.settings.no_snap = true;
    let mut h = harness(ed);
    h.run_steps(2);
    h.state_mut().set_tool(Tool::Draw(Kind::Stamp));
    let p = at(&h, 150.0, 120.0);
    click_at(&mut h, p);
    assert_eq!(h.state().session.doc.objects.len(), 1, "a click puts a stamp down");
    let id = h.state().session.doc.objects[0].id;
    // Clicked again, still with the Stamp tool: selected, not a second stamp.
    h.state_mut().session.select(Vec::new());
    click_at(&mut h, p);
    assert_eq!(h.state().session.doc.objects.len(), 1);
    assert_eq!(h.state().session.selected(), vec![id]);
    // Dragged: it moves, and there's still one.
    let before = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    let to = at(&h, 220.0, 160.0);
    drag(&mut h, p, to);
    assert_eq!(h.state().session.doc.objects.len(), 1, "no stamp added by the drag");
    let after = h.state().session.doc.get(id).and_then(|o| o.shape.rect()).unwrap();
    assert!((after.x - before.x - 70.0).abs() < 2.0 && (after.y - before.y - 40.0).abs() < 2.0, "{before:?} → {after:?}");
    // A slight wobble while clicking on it (a press that moves a few points) doesn't add one either.
    let q = at(&h, 220.0, 160.0);
    drag(&mut h, q, egui::pos2(q.x + 6.0, q.y + 4.0));
    assert_eq!(h.state().session.doc.objects.len(), 1);
}

/// The editor on a white picture with a blue square in the middle.
fn square_picture() -> Editor {
    let mut r = Raster::filled(400, 300, Color::WHITE).unwrap();
    for y in 100..200 {
        for x in 150..250 {
            let i = (y * 400 + x) * 4;
            r.pixels_mut()[i..i + 4].copy_from_slice(&[30, 90, 200, 255]);
        }
    }
    let mut ed = editor();
    ed.session.replace(Document::new(r));
    ed
}

#[test]
fn the_fill_tool_is_on_the_bar_and_on_its_key() {
    let mut h = harness(square_picture());
    h.run_steps(4);
    h.get_by_label("Fill (F)").click();
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Fill);
    h.get_by_label("Tolerance");
    h.state_mut().set_tool(Tool::Select);
    h.run_steps(1);
    h.key_press(egui::Key::F);
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Fill, "F picks it");
}

#[test]
fn the_fill_tool_fills_the_area_clicked_and_leaves_the_view_where_it_is() {
    let mut h = ready(square_picture(), Tool::Fill);
    h.state_mut().view.set_zoom(1.5, None);
    h.run_steps(2);
    let (zoom, center) = (h.state().view.zoom, h.state().view.center);
    let p = at(&h, 200.0, 150.0);
    click_at(&mut h, p);
    let ed = h.state();
    assert_eq!(ed.session.doc.base.pixel(200, 150), Some(ed.settings.fill.color), "the square is filled");
    assert_eq!(ed.session.doc.base.pixel(160, 110), Some(ed.settings.fill.color), "all of it");
    assert_eq!(ed.session.doc.base.pixel(20, 20), Some(Color::WHITE), "the white round it isn't");
    assert_eq!(ed.session.undo_label(), Some("Fill"));
    assert_eq!((ed.view.zoom, ed.view.center), (zoom, center), "no jump: the view stays as it was");
    assert!(ed.session.doc.objects.is_empty(), "no annotation, the picture itself");
    assert!(h.state_mut().session.undo());
    assert_eq!(h.state().session.doc.base.pixel(200, 150), Some(Color::rgb(30, 90, 200)));
    // A press that wobbles a little is still a fill, and only one.
    let q = at(&h, 20.0, 20.0);
    drag(&mut h, q, pos2(q.x + 6.0, q.y + 4.0));
    assert_eq!(h.state().session.doc.base.pixel(20, 20), Some(h.state().settings.fill.color));
    assert!(h.state_mut().session.undo());
    assert!(!h.state().session.can_undo(), "one step for the wobbly press");
    if let Ok(dir) = std::env::var("SGC_SHOTS") {
        let p = at(&h, 200.0, 150.0);
        click_at(&mut h, p);
        if let Ok(img) = h.render() {
            let _ = img.save(format!("{dir}/fill-tool.png"));
        }
    }
}

#[test]
fn the_fill_tool_fills_a_shape_clicked_inside() {
    let mut ed = square_picture();
    let empty = ed
        .session
        .doc
        .add(Shape::Rect { rect: screengrabcraft_model::Rect::new(20.0, 20.0, 100.0, 60.0), radius: 0.0 }, Kind::Rect.default_style())
        .unwrap();
    let mut h = ready(ed, Tool::Fill);
    let base = h.state().session.doc.base.clone();
    let p = at(&h, 70.0, 50.0);
    click_at(&mut h, p);
    let ed = h.state();
    assert_eq!(ed.session.doc.get(empty).map(|o| o.style.fill), Some(ed.settings.fill.color), "the box without a fill has one now");
    assert!(ed.session.doc.base.same_pixels(&base), "the picture under it isn't touched");
    assert!(ed.session.selected().is_empty(), "nothing is selected: the tool stays the Fill tool");
    assert_eq!(ed.tool, Tool::Fill);
    // None, for the next click, takes the fill away again.
    h.state_mut().settings.fill.color = Color::TRANSPARENT;
    click_at(&mut h, p);
    assert_eq!(h.state().session.doc.get(empty).map(|o| o.style.fill), Some(Color::TRANSPARENT));
}

/// The callout as it is now, and whether its text is being typed.
fn the_callout(h: &Harness<'_, Editor>) -> Option<(screengrabcraft_model::ObjectId, screengrabcraft_model::Rect, bool)> {
    let ed = h.state();
    ed.session.doc.objects.iter().find_map(|o| match &o.shape {
        Shape::Callout { rect, .. } => Some((o.id, *rect, ed.editing == Some(o.id))),
        _ => None,
    })
}

#[test]
fn a_callout_just_drawn_can_be_made_bigger_and_typing_goes_on() {
    // The owner drew a callout and pulled its corner: it vanished (an empty text was removed).
    for tool in [Tool::Draw(Kind::Callout), Tool::Select] {
        let mut h = ready(editor(), Tool::Draw(Kind::Callout));
        let (a, b) = (at(&h, 40.0, 40.0), at(&h, 100.0, 80.0));
        drag(&mut h, a, b);
        let (id, before, typing) = the_callout(&h).expect("a callout drawn");
        assert!(typing, "typing into it at once");
        crate::quick_tests::shot(&mut h, "callout-drawn");
        if tool == Tool::Select {
            // Picked the Move tool meanwhile: the callout is still being typed into.
            h.state_mut().tool = Tool::Select;
        }
        let corner = at(&h, before.right(), before.bottom());
        let further = at(&h, before.right() + 80.0, before.bottom() + 40.0);
        drag(&mut h, corner, further);
        let (still, after, typing) = the_callout(&h).expect("the callout is still there");
        assert_eq!(still, id);
        assert!(after.w > before.w + 60.0 && after.h > before.h + 20.0, "{tool:?}: bigger: {before:?} -> {after:?}");
        assert!(typing, "{tool:?}: typing goes on once the corner is let go");
        crate::quick_tests::shot(&mut h, "callout-resized");
        // Typed into, then left: it keeps the text.
        h.event(egui::Event::Text("Look here".to_string()));
        h.run_steps(3);
        crate::quick_tests::shot(&mut h, "callout-typed");
        let away = at(&h, 380.0, 280.0);
        h.state_mut().set_tool(Tool::Select);
        click_at(&mut h, away);
        let ed = h.state();
        assert_eq!(ed.session.doc.get(id).and_then(|o| o.shape.text()).map(str::to_string), Some("Look here".to_string()));
    }
}

/// The owner: "When I draw a callout, where I start the drawing part is where the arrow should
/// go." Pressed on what it points at and dragged out: the tail's tip where the drag began, the box
/// where it was let go, on that side, whichever way the drag went. A drag too short to tell is a
/// click: the tail still at the press.
#[test]
fn a_callout_points_where_the_drag_began_and_its_box_is_where_it_ends() {
    let tail_of = |h: &Harness<'_, Editor>| {
        h.state().session.doc.objects.iter().find_map(|o| match &o.shape {
            Shape::Callout { rect, tail, .. } => Some((*rect, *tail)),
            _ => None,
        })
    };
    for (from, to) in
        [((120.0, 200.0), (300.0, 90.0)), ((300.0, 90.0), (110.0, 230.0)), ((200.0, 60.0), (200.0, 220.0)), ((330.0, 150.0), (240.0, 150.0))]
    {
        let mut h = ready(editor(), Tool::Draw(Kind::Callout));
        let (a, b) = (at(&h, from.0, from.1), at(&h, to.0, to.1));
        drag(&mut h, a, b);
        let (rect, tail) = tail_of(&h).expect("a callout drawn");
        assert!((tail.x - from.0).abs() < 2.0 && (tail.y - from.1).abs() < 2.0, "{from:?} -> {to:?}: the tail's tip at the start, not {tail:?}");
        assert!(!rect.contains(tail), "{from:?} -> {to:?}: the box {rect:?} keeps clear of what it points at");
        // The box is on the drag's side of the tail: its middle further along the drag than the end.
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let along = |p: screengrabcraft_model::Pt| (p.x - from.0) * dx + (p.y - from.1) * dy;
        assert!(
            along(rect.center()) > along(screengrabcraft_model::Pt::new(to.0, to.1)) - 1.0,
            "{from:?} -> {to:?}: the box {rect:?} where the drag ended"
        );
        let near = |a: f32, lo: f32, hi: f32| a >= lo - 2.0 && a <= hi + 2.0;
        assert!(near(to.0, rect.x, rect.right()) || near(to.1, rect.y, rect.bottom()), "{from:?} -> {to:?}: the box {rect:?} at the end");
        assert!(h.state().editing.is_some(), "typing into it at once");
        if from == (120.0, 200.0) {
            crate::quick_tests::shot(&mut h, "callout-from-its-tail");
        }
    }
    // A drag too short to tell where the box goes: placed as a click is, pointing at the press.
    let mut h = ready(editor(), Tool::Draw(Kind::Callout));
    let (a, b) = (at(&h, 150.0, 150.0), at(&h, 158.0, 153.0));
    drag(&mut h, a, b);
    let (rect, tail) = tail_of(&h).expect("a callout placed");
    assert!((tail.x - 150.0).abs() < 2.0 && (tail.y - 150.0).abs() < 2.0, "the tail at the press, not {tail:?}");
    assert!(rect.w > 100.0 && rect.h > 40.0, "a whole box: {rect:?}");
}

#[test]
fn a_callout_left_without_text_stays_a_text_box_left_empty_goes() {
    let mut h = ready(editor(), Tool::Draw(Kind::Callout));
    let (a, b) = (at(&h, 40.0, 40.0), at(&h, 100.0, 80.0));
    drag(&mut h, a, b);
    let away = at(&h, 380.0, 280.0);
    h.state_mut().set_tool(Tool::Select);
    click_at(&mut h, away);
    assert!(the_callout(&h).is_some_and(|(_, _, typing)| !typing), "the empty callout is still there");
    // An empty text box has nothing to show, and goes.
    h.state_mut().set_tool(Tool::Draw(Kind::Text));
    h.run_steps(1);
    let (a, b) = (at(&h, 260.0, 190.0), at(&h, 370.0, 250.0));
    drag(&mut h, a, b);
    assert!(h.state().session.doc.objects.iter().any(|o| o.shape.kind() == Kind::Text), "a text box drawn");
    h.state_mut().set_tool(Tool::Select);
    click_at(&mut h, away);
    assert!(!h.state().session.doc.objects.iter().any(|o| o.shape.kind() == Kind::Text), "the empty text box went");
    assert!(the_callout(&h).is_some(), "the callout stays");
}

// ---- the eyedropper, and tools drawn as the pointer ----

#[test]
fn the_eyedropper_takes_a_colour_from_the_picture_for_the_selection() {
    let mut ed = editor();
    let green = Color::rgba(0x2E, 0x9E, 0x44, 255);
    let rect = ed
        .session
        .doc
        .add(
            Shape::Rect { rect: screengrabcraft_model::Rect::new(250.0, 150.0, 120.0, 100.0), radius: 0.0 },
            screengrabcraft_model::Style { fill: green, stroke: green, ..Kind::Rect.default_style() },
        )
        .unwrap();
    let callout = ed
        .session
        .doc
        .add(
            Shape::Callout {
                rect: screengrabcraft_model::Rect::new(30.0, 30.0, 150.0, 60.0),
                tail: screengrabcraft_model::Pt::new(40.0, 130.0),
                text: "Hi".into(),
                form: screengrabcraft_model::CalloutForm::Rounded,
                tails: Vec::new(),
            },
            Kind::Callout.default_style(),
        )
        .unwrap();
    ed.session.select(vec![callout]);
    let mut h = ready(ed, Tool::Select);
    let before = h.state().session.doc.objects.len();
    h.get_by_label("Fill colour").click();
    h.run_steps(3);
    h.get_by_label("Eyedropper: pick a colour from the picture").click();
    h.run_steps(3);
    assert!(crate::eyedropper::active(&h.ctx), "the eyedropper is out");
    // Over the picture the eyedropper is the pointer.
    let p = at(&h, 310.0, 200.0);
    h.hover_at(p);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::None, "drawn by the editor");
    crate::quick_tests::shot(&mut h, "eyedropper");
    click_at(&mut h, p);
    h.run_steps(2);
    let ed = h.state();
    assert!(!crate::eyedropper::active(&h.ctx), "put away once a colour is taken");
    assert_eq!(ed.session.doc.get(callout).map(|o| o.style.fill), Some(green), "the callout's fill is the colour clicked");
    assert_eq!(ed.session.doc.objects.len(), before, "nothing drawn");
    assert_eq!(ed.session.selected(), vec![callout], "the selection stays");
    assert!(ed.session.doc.get(rect).is_some());
    // One undo step puts the fill back.
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, "edit.undo", serde_json::json!({}));
    assert_ne!(h.state().session.doc.get(callout).map(|o| o.style.fill), Some(green));
}

#[test]
fn esc_puts_the_eyedropper_away_and_the_tool_works_again() {
    let mut h = ready(editor(), Tool::Draw(Kind::Rect));
    crate::eyedropper::start(&h.ctx, "Outline colour");
    let p = at(&h, 100.0, 100.0);
    click_at(&mut h, p);
    assert!(h.state().session.doc.objects.is_empty(), "a click with the eyedropper draws nothing");
    // That click took a colour; out again, then Esc.
    crate::eyedropper::start(&h.ctx, "Outline colour");
    h.hover_at(p);
    h.run_steps(1);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!crate::eyedropper::active(&h.ctx));
    let (a, b) = (at(&h, 60.0, 60.0), at(&h, 200.0, 160.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().session.doc.objects.len(), 1, "the tool draws again");
}

#[test]
fn the_fill_tool_is_a_pail_over_the_picture() {
    let mut h = ready(editor(), Tool::Fill);
    let p = at(&h, 200.0, 150.0);
    h.hover_at(p);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::None, "the pail is drawn as the pointer");
    crate::quick_tests::shot(&mut h, "fill-pointer");
    let p = at(&h, -30.0, 150.0);
    h.hover_at(p);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Default, "off the picture, the usual pointer");
}

#[test]
fn the_eyedropper_reads_the_colour_as_shown() {
    let mut ed = editor();
    ed.session
        .doc
        .add(
            Shape::Rect { rect: screengrabcraft_model::Rect::new(0.0, 0.0, 50.0, 50.0), radius: 0.0 },
            screengrabcraft_model::Style { fill: Color::rgba(10, 20, 30, 255), stroke: Color::rgba(10, 20, 30, 255), ..Kind::Rect.default_style() },
        )
        .unwrap();
    let mut h = ready(ed, Tool::Select);
    h.run_steps(2);
    let ed = h.state();
    assert_eq!(ed.colour_at(screengrabcraft_model::Pt::new(25.0, 25.0)), Some(Color::rgba(10, 20, 30, 255)));
    assert_eq!(ed.colour_at(screengrabcraft_model::Pt::new(300.0, 200.0)), Some(Color::WHITE));
    for junk in [
        screengrabcraft_model::Pt::new(-1.0, 5.0),
        screengrabcraft_model::Pt::new(400.0, 5.0),
        screengrabcraft_model::Pt::new(5.0, 300.0),
        screengrabcraft_model::Pt::new(f32::NAN, 1.0),
        screengrabcraft_model::Pt::new(f32::INFINITY, 1.0),
    ] {
        assert_eq!(ed.colour_at(junk), None, "{junk:?}");
    }
}

// ---- the strip of recent captures: the mouse wheel, every capture, All captures ----

fn many_captures(n: usize) -> Disk {
    let files: Vec<(String, Vec<u8>)> = (0..n).map(|i| (format!("captures/Capture {i:03}.png"), png(8, 6, Color::WHITE))).collect();
    let refs: Vec<(&str, Vec<u8>)> = files.iter().map(|(p, b)| (p.as_str(), b.clone())).collect();
    Disk::with(&refs)
}

#[test]
fn the_strip_holds_every_capture_and_makes_thumbnails_only_for_those_in_view() {
    let disk = many_captures(150);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    // The oldest of 150 is in the strip (it showed 40 before).
    h.get_by_label("Capture 149.png");
    let asked = disk.0.borrow().thumbs_asked.len();
    assert!(asked > 0 && asked < 30, "thumbnails asked for: {asked}");
}

#[test]
fn the_mouse_wheel_over_the_strip_goes_back_through_older_captures() {
    let disk = many_captures(60);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let first = h.get_by_label("Capture 000.png").rect();
    h.hover_at(first.center());
    h.run_steps(1);
    for _ in 0..4 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }
    h.run_steps(20);
    let after = h.get_by_label("Capture 000.png").rect();
    assert!(after.min.x < first.min.x - 100.0, "the strip moved along: {first:?} -> {after:?}");
    // The picture's view didn't zoom or move meanwhile.
    let zoom = h.state().view.zoom;
    assert!((zoom - h.state().view.zoom).abs() < f32::EPSILON);
}

/// One notch of the wheel.
fn notch(h: &mut Harness<'_, Editor>, lines: f32) {
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
}

#[test]
fn a_wheel_notch_over_the_picture_moves_it_twice_as_far_as_egui_would() {
    // egui's 40 points a notch moved the picture too slowly.
    let mut ed = Editor::new(Box::new(Clipboard::default()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    let mut h = ready(ed, Tool::Select);
    h.state_mut().view.set_zoom(4.0, None);
    h.run_steps(2);
    let p = at(&h, 200.0, 150.0);
    h.hover_at(p);
    h.run_steps(1);
    let before = h.state().view.center;
    notch(&mut h, -1.0);
    h.run_steps(10);
    let moved = (h.state().view.center.y - before.y) * h.state().view.scale();
    let want = egui::InputOptions::default().line_scroll_speed * crate::WHEEL_SPEED;
    assert!((moved - want).abs() < 1.0, "a notch down moved the picture {moved} points, not {want}");
    assert!((h.state().view.center.x - before.x).abs() < 0.01, "and not sideways");
}

#[test]
fn a_wheel_notch_over_the_strip_moves_it_a_whole_thumbnail() {
    // Before, egui's smoothed scrolling moved it about 20 points a notch, a fifth of a
    // thumbnail: on a real mouse it seemed not to scroll at all.
    let disk = many_captures(60);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let first = h.get_by_label("Capture 000.png").rect();
    let step = first.width() + 14.0;
    h.hover_at(first.center());
    h.run_steps(1);
    notch(&mut h, -1.0);
    let one = h.get_by_label("Capture 000.png").rect();
    assert!((first.min.x - one.min.x - step).abs() < 1.0, "one notch, one thumbnail: {first:?} -> {one:?} (step {step})");
    for _ in 0..3 {
        notch(&mut h, -1.0);
    }
    let four = h.get_by_label("Capture 000.png").rect();
    assert!((first.min.x - four.min.x - 4.0 * step).abs() < 1.0, "four notches, four: {first:?} -> {four:?}");
    // Up goes back to the newer ones.
    notch(&mut h, 2.0);
    let back = h.get_by_label("Capture 000.png").rect();
    assert!((first.min.x - back.min.x - 2.0 * step).abs() < 1.0, "two back: {first:?} -> {back:?}");
    // The picture's view didn't move meanwhile.
    let center = h.state().view.center;
    notch(&mut h, -1.0);
    assert_eq!(h.state().view.center, center);
}

#[test]
fn the_strip_is_resized_by_its_top_edge_and_remembers_it() {
    use crate::strip::{EDGE_NAME, THUMB, THUMB_MAX, THUMB_MIN, thumb_height};
    let disk = many_captures(20);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let window = h.ctx.viewport_rect().height();
    assert_eq!(thumb_height(h.state(), window), THUMB);
    let small = h.get_by_label("Capture 000.png").rect();
    // Up by 40: thumbnails 40 taller, and as much wider in proportion.
    let edge = h.get_by_label(EDGE_NAME).rect().center();
    drag(&mut h, edge, egui::pos2(edge.x, edge.y - 40.0));
    let tall = h.state().settings.strip_thumb.unwrap_or_default();
    assert!((tall - (THUMB + 40.0)).abs() < 2.0, "{tall}");
    let big = h.get_by_label("Capture 000.png").rect();
    assert!((big.height() - tall).abs() < 1.0 && (big.width() - tall * 1.4).abs() < 1.0, "{small:?} -> {big:?}");
    assert!(disk.0.borrow().settings_saved > 0, "remembered");
    // A wheel notch is still a whole thumbnail at the new size.
    h.hover_at(big.center());
    h.run_steps(1);
    notch(&mut h, -1.0);
    let moved = h.get_by_label("Capture 000.png").rect();
    assert!((big.min.x - moved.min.x - (big.width() + 14.0)).abs() < 1.0, "{big:?} -> {moved:?}");
    // Kept in bounds however far it's dragged, both ways.
    let edge = h.get_by_label(EDGE_NAME).rect().center();
    drag(&mut h, edge, egui::pos2(edge.x, edge.y - 2000.0));
    let most = thumb_height(h.state(), window);
    assert!(most <= THUMB_MAX && most < window * 0.5, "{most} in a window {window} tall");
    let edge = h.get_by_label(EDGE_NAME).rect().center();
    drag(&mut h, edge, egui::pos2(edge.x, edge.y + 2000.0));
    assert_eq!(thumb_height(h.state(), window), THUMB_MIN);
    // A double click: the usual size again.
    let edge = h.get_by_label(EDGE_NAME).rect().center();
    h.hover_at(edge);
    h.run_steps(4);
    // The harness's frames are a quarter of a second apart, and egui takes a press and a release
    // a frame each: a double click may take longer here.
    h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 2.0);
    for pressed in [true, false, true, false] {
        h.event(egui::Event::PointerButton { pos: edge, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.run_steps(5);
    assert_eq!(h.state().settings.strip_thumb, None);
    // Junk in the settings is no trouble.
    for junk in [f32::NAN, f32::INFINITY, -5.0, 1e9] {
        h.state_mut().settings.strip_thumb = Some(junk);
        h.run_steps(2);
        let got = thumb_height(h.state(), window);
        assert!((THUMB_MIN..=THUMB_MAX).contains(&got), "{junk} -> {got}");
    }
}

#[test]
fn all_captures_lists_every_capture_and_opens_the_one_picked() {
    let disk = many_captures(120);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    h.get_by_label("All captures (120)").click();
    h.run_steps(3);
    assert_eq!(h.get_all_by_label("Capture 000.png").count(), 2, "in the strip and in the menu");
    // A search narrows it down; the oldest is there too.
    crate::quick_tests::shot(&mut h, "all-captures-grid");
    h.state_mut().capture_filter.search = "117".into();
    h.run_steps(3);
    crate::quick_tests::shot(&mut h, "all-captures");
    let item = h.get_all_by_label("Capture 117.png").last().map(|n| n.rect()).expect("in the menu");
    click_at(&mut h, item.center());
    h.run_steps(4);
    assert_eq!(h.state().picture_path.as_deref(), Some("captures/Capture 117.png"));
}

// ---- tags, favourites and the program a capture was taken from ----

/// Six captures: two from Notes (the first a favourite), one from a browser, the second and the
/// third tagged.
fn library_disk() -> Disk {
    use screengrabcraft_model::CaptureInfo;
    let disk = many_captures(6);
    let info = |program: &str, tags: &[&str], favorite: bool| CaptureInfo {
        program: program.into(),
        title: format!("{program} window"),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        favorite,
        ..CaptureInfo::default()
    };
    let mut s = disk.0.borrow_mut();
    s.library.set("captures/Capture 000.png", info("Notes", &[], true));
    s.library.set("captures/Capture 001.png", info("Browser", &["receipts"], false));
    s.library.set("captures/Capture 002.png", info("Notes", &["receipts", "plans"], false));
    drop(s);
    disk
}

/// The captures All captures shows (each is in the strip as well).
fn in_all_captures(h: &Harness<'_, Editor>) -> Vec<usize> {
    (0..6).filter(|i| h.get_all_by_label(&format!("Capture {i:03}.png")).count() == 2).collect()
}

fn open_all_captures(h: &mut Harness<'_, Editor>) {
    h.get_by_label("All captures (6)").click();
    h.run_steps(3);
}

#[test]
fn all_captures_filters_by_favourites_program_and_tag_and_searches_them() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    open_all_captures(&mut h);
    assert_eq!(in_all_captures(&h), [0, 1, 2, 3, 4, 5]);
    crate::quick_tests::shot(&mut h, "all-captures-filters");
    h.get_by_label("\u{2605} Favorites (1)").click();
    h.run_steps(3);
    assert_eq!(in_all_captures(&h), [0], "favourites only");
    h.get_by_label("\u{2605} Favorites (1)").click();
    h.run_steps(3);
    h.get_by_label("Notes (2)").click();
    h.run_steps(3);
    assert_eq!(in_all_captures(&h), [0, 2], "taken from Notes");
    h.get_by_label("#receipts (2)").click();
    h.run_steps(3);
    assert_eq!(in_all_captures(&h), [2], "from Notes and tagged receipts");
    crate::quick_tests::shot(&mut h, "all-captures-filtered");
    h.get_by_label("Notes (2)").click();
    h.get_by_label("#receipts (2)").click();
    h.run_steps(3);
    assert_eq!(in_all_captures(&h), [0, 1, 2, 3, 4, 5], "every filter off again");
    // The search goes through the program, the window's title and the tags too.
    for (search, shown) in [("browser", vec![1]), ("plans", vec![2]), ("notes window", vec![0, 2]), ("005", vec![5])] {
        h.state_mut().capture_filter.search = search.into();
        h.run_steps(3);
        assert_eq!(in_all_captures(&h), shown, "{search}");
    }
}

#[test]
fn a_star_makes_a_favourite_and_its_tags_are_added_and_taken_off_in_all_captures() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    open_all_captures(&mut h);
    let path = "captures/Capture 003.png";
    h.get_by_label("Add Capture 003.png to Favorites").click();
    h.run_steps(3);
    assert!(disk.0.borrow().library.get(path).favorite, "kept by the host");
    assert!(h.state().library.get(path).favorite, "and shown");
    h.get_by_label("Remove Capture 003.png from Favorites");
    // Its tags: one typed, one another capture has.
    h.get_by_label("Tags of Capture 003.png").click();
    h.run_steps(3);
    h.state_mut().new_tag = "  bug  report ".into();
    h.get_by_label("Add").click();
    h.run_steps(3);
    h.get_by_label("+ receipts").click();
    h.run_steps(3);
    assert_eq!(disk.0.borrow().library.get(path).tags, ["bug report", "receipts"]);
    crate::quick_tests::shot(&mut h, "all-captures-tags");
    h.get_by_label("bug report  \u{00d7}").click();
    h.run_steps(3);
    assert_eq!(disk.0.borrow().library.get(path).tags, ["receipts"]);
    assert_eq!(h.get_all_by_label("Tags of Capture 003.png").count(), 2, "the row's heading and the button");
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert_eq!(h.state().tagging, None);
    assert_eq!(h.get_all_by_label("Tags of Capture 003.png").count(), 1, "the row is gone");
    // The capture wasn't opened by any of it.
    assert_eq!(h.state().picture_path, None);
}

#[test]
fn a_right_click_in_the_strip_makes_a_favourite_and_tags_it() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let thumb = h.get_by_label("Capture 004.png").rect();
    right_click(&mut h, thumb.center());
    crate::quick_tests::shot(&mut h, "strip-menu");
    h.get_by_label("Add to Favorites").click();
    h.run_steps(3);
    let path = "captures/Capture 004.png";
    assert!(disk.0.borrow().library.get(path).favorite);
    right_click(&mut h, thumb.center());
    h.get_by_label("plans").click();
    h.run_steps(3);
    assert_eq!(disk.0.borrow().library.get(path).tags, ["plans"]);
}

/// The captures in the strip, left to right (each is named by its thumbnail).
fn strip_order(h: &Harness<'_, Editor>) -> Vec<usize> {
    let mut at: Vec<(f32, usize)> = (0..6).map(|i| (h.get_by_label(&format!("Capture {i:03}.png")).rect().min.x, i)).collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    at.into_iter().map(|(_, i)| i).collect()
}

#[test]
fn a_capture_pinned_in_the_strip_stays_first_and_is_remembered() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    assert_eq!(strip_order(&h), [0, 1, 2, 3, 4, 5]);
    for name in ["Capture 004.png", "Capture 002.png"] {
        let thumb = h.get_by_label(name).rect();
        right_click(&mut h, thumb.center());
        h.get_by_label("Pin to the Front").click();
        h.run_steps(3);
    }
    assert!(disk.0.borrow().library.get("captures/Capture 004.png").pinned, "kept by the host");
    // The pinned first (newest first among them, as the rest), then the others.
    assert_eq!(strip_order(&h), [2, 4, 0, 1, 3, 5]);
    assert_eq!(h.state().toast_text(), Some("Pinned at the front of the strip"));
    crate::quick_tests::shot(&mut h, "strip-pinned");
    // Remembered: a new editor on the same captures has them first too.
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    assert_eq!(strip_order(&h), [2, 4, 0, 1, 3, 5]);
    // Unpinned, it goes back among the others.
    let thumb = h.get_by_label("Capture 004.png").rect();
    right_click(&mut h, thumb.center());
    h.get_by_label("Unpin from the Front").click();
    h.run_steps(3);
    assert!(!disk.0.borrow().library.get("captures/Capture 004.png").pinned);
    assert_eq!(strip_order(&h), [2, 0, 1, 3, 4, 5]);
}

#[test]
fn a_capture_deleted_from_the_strip_leaves_the_library_too() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    delete_from_strip(&mut h, "Capture 002.png");
    assert!(disk.0.borrow().library.get("captures/Capture 002.png").is_empty());
    assert!(!disk.0.borrow().library.get("captures/Capture 001.png").is_empty(), "the others stay");
}

// ---- Print and Batch Changes ----

/// A host with a printer: what it was asked to print.
#[derive(Clone, Default)]
struct Printer(Rc<RefCell<Vec<(u32, u32, String)>>>);

impl Services for Printer {
    fn has_paths(&self) -> bool {
        false
    }

    fn can_print(&self) -> Result<(), String> {
        Ok(())
    }

    fn print(&self, picture: &Raster, name: &str) -> Result<(), String> {
        self.0.borrow_mut().push((picture.width(), picture.height(), name.to_string()));
        Ok(())
    }
}

fn file_menu_item(h: &mut Harness<'_, Editor>, item: &str) {
    h.get_by_label("File").click();
    h.run_steps(3);
    h.get_by_label_contains(item).click();
    h.run_steps(3);
}

#[test]
fn print_sends_the_picture_as_shown_and_is_greyed_out_where_there_is_no_printing() {
    let printer = Printer::default();
    let mut ed = Editor::new(Box::new(printer.clone()), EditorSettings::default());
    ed.session.replace(Document::new(Raster::filled(320, 200, Color::WHITE).unwrap()));
    ed.name = "Receipt".into();
    let mut h = harness(ed);
    h.run_steps(2);
    file_menu_item(&mut h, "Print\u{2026}");
    assert_eq!(printer.0.borrow().as_slice(), [(320, 200, "Receipt".to_string())]);
    // Ctrl+P too.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::P);
    h.run_steps(2);
    assert_eq!(printer.0.borrow().len(), 2);
    // No printing here: greyed out, and the key says why.
    let mut h = harness(editor());
    h.run_steps(2);
    h.get_by_label("File").click();
    h.run_steps(3);
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label_contains("Print\u{2026}")).is_disabled());
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::P);
    h.run_steps(2);
    assert!(h.state().toast_text().is_some_and(|t| t.contains("Printing needs")), "{:?}", h.state().toast_text());
}

/// A host with a system window for choosing a program: the pictures handed to it.
#[derive(Clone, Default)]
struct Opener(Rc<RefCell<Vec<(u32, u32, String)>>>);

impl Services for Opener {
    fn has_paths(&self) -> bool {
        false
    }

    fn can_open_with(&self) -> Result<(), String> {
        Ok(())
    }

    fn open_picture_with(&self, picture: &Raster, name: &str) -> Result<(), String> {
        self.0.borrow_mut().push((picture.width(), picture.height(), name.to_string()));
        Ok(())
    }
}

#[test]
fn open_with_hands_the_picture_as_shown_to_a_program_and_is_greyed_out_where_it_cant() {
    let opener = Opener::default();
    let mut ed = Editor::new(Box::new(opener.clone()), EditorSettings::default());
    ed.session.replace(Document::new(Raster::filled(320, 200, Color::WHITE).unwrap()));
    ed.name = "Receipt".into();
    let mut h = harness(ed);
    h.run_steps(2);
    file_menu_item(&mut h, "Open With\u{2026}");
    assert_eq!(opener.0.borrow().as_slice(), [(320, 200, "Receipt".to_string())]);
    // No window for it here: greyed out.
    let mut h = harness(editor());
    h.run_steps(2);
    h.get_by_label("File").click();
    h.run_steps(3);
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label_contains("Open With\u{2026}")).is_disabled());
}

#[test]
fn a_capture_in_the_strip_is_opened_with_a_program_from_its_menu() {
    let disk = many_captures(3);
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let thumb = h.get_by_label("Capture 001.png").rect();
    right_click(&mut h, thumb.center());
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/strip-open-with.png"));
    }
    h.get_by_label("Open With\u{2026}").click();
    h.run_steps(3);
    assert_eq!(disk.0.borrow().opened_with, vec!["captures/Capture 001.png".to_string()]);
}

fn decoded(disk: &Disk, path: &str) -> Raster {
    screengrabcraft_render::decode(&disk.get(path).unwrap_or_else(|| panic!("{path} was not written"))).unwrap()
}

#[test]
fn batch_changes_resize_and_grey_every_picture_beside_it_and_say_which_could_not_be() {
    let disk = many_captures(3);
    disk.put("captures/Broken.png", b"not a picture".to_vec());
    let originals: Vec<Vec<u8>> = (0..3).map(|i| disk.get(&format!("captures/Capture {i:03}.png")).unwrap()).collect();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    file_menu_item(&mut h, "Batch Changes\u{2026}");
    let files: Vec<String> = (0..3).map(|i| format!("captures/Capture {i:03}.png")).chain(["captures/Broken.png".to_string()]).collect();
    h.state_mut().open_batch(files);
    h.run_steps(2);
    for change in ["Resize", "Grayscale"] {
        h.get_by_label("Add a Change").click();
        h.run_steps(3);
        h.get_by_label(change).click();
        h.run_steps(3);
    }
    if let Some(b) = h.state_mut().batch.as_mut() {
        b.pattern = "{name} small".into();
        b.format = Some(ImageFormat::Png);
    }
    h.run_steps(2);
    crate::quick_tests::shot(&mut h, "batch-changes");
    h.get_by_label("Change 4 Pictures").click();
    h.run_steps(12);
    crate::quick_tests::shot(&mut h, "batch-done");
    for i in 0..3 {
        let out = decoded(&disk, &format!("captures/Capture {i:03} small.png"));
        assert_eq!((out.width(), out.height()), (4, 3), "half of 8x6");
        assert_eq!(disk.get(&format!("captures/Capture {i:03}.png")).as_ref(), originals.get(i), "the original stays as it was");
    }
    let progress = h.state().batch.as_ref().and_then(|b| b.progress.clone()).unwrap();
    assert!(progress.done);
    assert_eq!(progress.written.len(), 3);
    assert_eq!(progress.failed.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["captures/Broken.png"]);
    assert_eq!(h.state().toast_text(), Some("Changed 3; 1 couldn't be"));
    // Again: new names, nothing written over.
    h.state_mut().batch.as_mut().unwrap().progress = None;
    h.run_steps(2);
    h.get_by_label("Change 4 Pictures").click();
    h.run_steps(12);
    assert!(disk.get("captures/Capture 000 small (2).png").is_some());
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(h.state().batch.is_none());
}

#[test]
fn all_captures_hands_the_pictures_shown_to_batch_changes() {
    let disk = library_disk();
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    open_all_captures(&mut h);
    h.get_by_label("Notes (2)").click();
    h.run_steps(3);
    h.get_by_label("Batch Change These (2)\u{2026}").click();
    h.run_steps(3);
    let files = h.state().batch.as_ref().map(|b| b.files.clone()).unwrap_or_default();
    assert_eq!(files.len(), 2);
    assert!(files.contains(&"captures/Capture 000.png".to_string()) && files.contains(&"captures/Capture 002.png".to_string()));
}

/// How many pages a PDF has, as its page tree says.
fn pdf_pages(bytes: &[u8]) -> usize {
    let text = String::from_utf8_lossy(bytes);
    assert!(text.starts_with("%PDF-1.4") && text.trim_end().ends_with("%%EOF"), "a PDF");
    text.split("/Type /Pages").nth(1).and_then(|s| s.split("/Count ").nth(1)).and_then(|s| s.split(' ').next()).and_then(|n| n.parse().ok()).unwrap()
}

#[test]
fn batch_changes_make_one_pdf_a_page_each_saved_where_asked() {
    let disk = many_captures(3);
    disk.put("captures/Broken.png", b"not a picture".to_vec());
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    let files: Vec<String> = (0..3).map(|i| format!("captures/Capture {i:03}.png")).chain(["captures/Broken.png".to_string()]).collect();
    h.state_mut().open_batch(files);
    h.run_steps(2);
    // One PDF needs no change; the name pattern isn't asked.
    h.state_mut().batch.as_mut().unwrap().format = Some(ImageFormat::Pdf);
    h.run_steps(3);
    assert!(h.query_by_label("Name").is_none());
    crate::quick_tests::shot(&mut h, "batch-pdf");
    // Asked where: cancelled, nothing is made.
    h.get_by_label("Make a PDF of 4 Pictures").click();
    h.run_steps(6);
    assert_eq!(disk.0.borrow().asked_save, ["Captures.pdf"]);
    assert!(h.state().batch.as_ref().is_some_and(|b| b.progress.is_none() && !b.asking));
    // Answered: a page for each picture that could be read, in order, there.
    disk.0.borrow_mut().save_answer = Some("exports/Week".into());
    h.get_by_label("Make a PDF of 4 Pictures").click();
    h.run_steps(12);
    let pdf = disk.get("exports/Week.pdf").expect("the PDF is written where asked, with its extension");
    assert_eq!(pdf_pages(&pdf), 3);
    let progress = h.state().batch.as_ref().and_then(|b| b.progress.clone()).unwrap();
    assert!(progress.done && progress.pdf.is_none());
    assert_eq!(progress.written, ["exports/Week.pdf"]);
    assert_eq!(progress.failed.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["captures/Broken.png"]);
    assert_eq!(h.state().toast_text(), Some("Made a PDF of 3 pages: Week.pdf"));
    crate::quick_tests::shot(&mut h, "batch-pdf-done");
    // With a change first: each page is changed (half of 8x6 at 96 pixels to the inch).
    h.state_mut().batch.as_mut().unwrap().progress = None;
    h.get_by_label("Add a Change").click();
    h.run_steps(3);
    h.get_by_label("Resize").click();
    h.run_steps(3);
    disk.0.borrow_mut().save_answer = Some("exports/Small.pdf".into());
    h.get_by_label("Make a PDF of 4 Pictures").click();
    h.run_steps(12);
    let small = String::from_utf8_lossy(&disk.get("exports/Small.pdf").unwrap()).to_string();
    assert!(small.contains("/MediaBox [0 0 3.00 2.25]"), "{}", &small[..small.len().min(400)]);
}

#[test]
fn all_captures_makes_a_pdf_of_the_pictures_shown_or_those_chosen() {
    let disk = library_disk();
    // Written again: the newest.
    disk.put("captures/Capture 004.png", png(8, 6, Color::WHITE));
    let mut h = on_disk(&disk, None);
    h.run_steps(3);
    open_all_captures(&mut h);
    // Ctrl+click chooses (the tile in All captures, the larger of its two).
    let tile = |h: &Harness<'_, Editor>, name: &str| {
        let all: Vec<egui::Rect> = h.get_all_by_label(name).map(|n| n.rect()).collect();
        all.into_iter().max_by(|a, b| a.width().total_cmp(&b.width())).unwrap()
    };
    for name in ["Capture 004.png", "Capture 001.png"] {
        let at = tile(&h, name).center();
        h.hover_at(at);
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::COMMAND });
        h.run_steps(3);
    }
    assert_eq!(h.state().chosen_captures, ["captures/Capture 004.png", "captures/Capture 001.png"]);
    assert!(h.state().picture_path.is_none(), "chosen, not opened");
    crate::quick_tests::shot(&mut h, "all-captures-chosen");
    h.get_by_label("PDF of Chosen (2)\u{2026}").click();
    h.run_steps(3);
    let b = h.state().batch.clone().unwrap();
    assert!(b.makes_pdf());
    // Oldest first (Capture 004 was written last here).
    assert_eq!(b.files, ["captures/Capture 001.png", "captures/Capture 004.png"]);
    // None chosen: every picture shown.
    h.state_mut().batch = None;
    h.state_mut().chosen_captures.clear();
    h.run_steps(2);
    open_all_captures(&mut h);
    h.get_by_label("PDF of These (6)\u{2026}").click();
    h.run_steps(3);
    assert_eq!(h.state().batch.as_ref().map(|b| b.files.len()), Some(6));
}

// ---- the Selection tool: an area of the picture moved, cut, deleted, cropped to; flatten ----

/// A host whose clipboard keeps the last picture copied.
#[derive(Clone, Default)]
struct Clipboard(Rc<RefCell<Option<Raster>>>);

impl Services for Clipboard {
    fn copy_image(&self, picture: &Raster) -> Result<(), String> {
        *self.0.borrow_mut() = Some(picture.clone());
        Ok(())
    }
}

fn area_editor(clip: &Clipboard) -> Harness<'static, Editor> {
    let mut ed = Editor::new(Box::new(clip.clone()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    ready(ed, Tool::Area)
}

const BLUE: Color = Color { r: 30, g: 90, b: 200, a: 255 };

#[test]
fn the_selection_tool_moves_part_of_the_picture() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    // The blue square (100 × 100 at 150, 100) selected.
    let (a, b) = (at(&h, 150.0, 100.0), at(&h, 250.0, 200.0));
    drag(&mut h, a, b);
    let area = h.state().area.expect("an area selected");
    assert!((area.x - 150.0).abs() < 2.0 && (area.w - 100.0).abs() < 3.0, "{area:?}");
    crate::quick_tests::shot(&mut h, "area-selected");
    // Dragged from inside, it moves 100 to the right.
    let (from, to) = (at(&h, 200.0, 150.0), at(&h, 300.0, 150.0));
    drag(&mut h, from, to);
    crate::quick_tests::shot(&mut h, "area-moved");
    let ed = h.state();
    assert!(ed.area.is_none());
    assert_eq!(ed.session.doc.objects.len(), 1, "the part is a piece of its own");
    let o = ed.session.doc.objects.first().unwrap();
    assert!(o.shape.rect().is_some_and(|r| (r.x - 250.0).abs() < 4.0), "moved: {:?}", o.shape.rect());
    assert_eq!(ed.session.doc.base.pixel(200, 150).map(|c| c.a), Some(0), "where it was is see-through");
    let shown = screengrabcraft_render::render(&ed.session.doc).unwrap();
    assert_eq!(shown.pixel(300, 150), Some(BLUE), "shown where it went");
    // Flatten draws it into the picture.
    h.get_by_label("Flatten").click();
    h.run_steps(3);
    let ed = h.state();
    assert!(ed.session.doc.objects.is_empty());
    assert_eq!(ed.session.doc.base.pixel(300, 150), Some(BLUE));
    // Undo, undo, undo: as it was.
    for _ in 0..3 {
        let ctx = h.ctx.clone();
        h.state_mut().run(&ctx, "edit.undo", serde_json::json!({}));
    }
    assert_eq!(h.state().session.doc.base.pixel(200, 150), Some(BLUE));
    assert!(h.state().session.doc.objects.is_empty());
}

#[test]
fn the_selection_tool_copies_cuts_deletes_and_crops_an_area() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    let (a, b) = (at(&h, 140.0, 90.0), at(&h, 200.0, 150.0));
    drag(&mut h, a, b);
    let (x, y, w, hh) = h.state().area.and_then(|r| r.pixel_bounds(400, 300)).expect("an area");
    // Copy: just the area, as shown.
    h.get_by_label("Copy").click();
    h.run_steps(2);
    let copied = clip.0.borrow().clone().expect("copied");
    assert_eq!((copied.width(), copied.height()), (w, hh));
    assert_eq!(copied.pixel(w - 1, hh - 1), Some(BLUE));
    // Cut: copied, and see-through in the picture.
    *clip.0.borrow_mut() = None;
    h.get_by_label("Cut").click();
    h.run_steps(2);
    assert!(clip.0.borrow().is_some(), "cut copies");
    assert_eq!(h.state().session.doc.base.pixel(x + w - 1, y + hh - 1).map(|c| c.a), Some(0));
    // Delete, on another area: see-through.
    let (a, b) = (at(&h, 230.0, 180.0), at(&h, 260.0, 210.0));
    drag(&mut h, a, b);
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert_eq!(h.state().session.doc.base.pixel(240, 190).map(|c| c.a), Some(0));
    // Esc lets go of the area.
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().area.is_none());
    // Crop to Selection keeps only the area.
    let (a, b) = (at(&h, 10.0, 10.0), at(&h, 110.0, 60.0));
    drag(&mut h, a, b);
    let want = h.state().area.and_then(|r| r.pixel_bounds(400, 300)).expect("an area");
    h.get_by_label("Crop to Selection").click();
    h.run_steps(2);
    assert_eq!((h.state().session.doc.width(), h.state().session.doc.height()), (want.2, want.3));
}

#[test]
fn ctrl_a_with_the_selection_tool_selects_the_whole_picture() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    assert_eq!(h.state().area, Some(h.state().session.doc.bounds()));
    assert_eq!(h.state().tool, Tool::Area);
}

#[test]
fn flatten_selected_keeps_the_others_and_ctrl_shift_f_flattens() {
    let mut ed = editor();
    let a = ed
        .session
        .doc
        .add(Shape::Rect { rect: screengrabcraft_model::Rect::new(10.0, 10.0, 50.0, 50.0), radius: 0.0 }, Kind::Rect.default_style())
        .unwrap();
    let b = ed
        .session
        .doc
        .add(Shape::Rect { rect: screengrabcraft_model::Rect::new(200.0, 10.0, 50.0, 50.0), radius: 0.0 }, Kind::Rect.default_style())
        .unwrap();
    ed.session.select(vec![a]);
    let mut h = ready(ed, Tool::Select);
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F);
    h.run_steps(2);
    let ed = h.state();
    assert!(ed.session.doc.get(a).is_none() && ed.session.doc.get(b).is_some(), "only the selected one");
    assert_eq!(ed.tool, Tool::Select, "the key didn't pick the Fill tool");
}

// ---- the tool bar's groups, the right-click menu, the Move tool's area, strokes selected ----

#[test]
fn the_tool_bar_is_its_groups_in_order() {
    let flat: Vec<Tool> = Tool::BAR_GROUPS.iter().flat_map(|g| g.iter().copied()).collect();
    assert_eq!(flat, Tool::BAR.to_vec());
    for (tool, ..) in Tool::ALL {
        let on_bar = Tool::BAR.contains(&tool) || tool == Tool::Draw(Kind::Ellipse);
        assert!(on_bar, "{tool:?} has a button (the ellipse is the Shape button's)");
    }
}

fn right_click(h: &mut Harness<'_, Editor>, p: Pos2) {
    h.hover_at(p);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(2);
}

#[test]
fn a_right_click_on_an_annotation_flattens_it() {
    let mut ed = editor();
    let style =
        screengrabcraft_model::Style { fill: Color::rgb(255, 0, 0), stroke: Color::rgb(255, 0, 0), shadow: false, ..Kind::Rect.default_style() };
    let a = ed.session.doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(40.0, 40.0, 80.0, 60.0), radius: 0.0 }, style).unwrap();
    let b = ed.session.doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(250.0, 40.0, 80.0, 60.0), radius: 0.0 }, style).unwrap();
    let mut h = ready(ed, Tool::Draw(Kind::Arrow));
    let p = at(&h, 80.0, 70.0);
    right_click(&mut h, p);
    assert_eq!(h.state().session.selected(), vec![a], "the right-click picked it");
    crate::quick_tests::shot(&mut h, "right-click-menu");
    // The menu's Flatten (the panel has one too).
    h.get_by_label_contains("Ctrl+Shift+F").click();
    h.run_steps(3);
    let ed = h.state();
    assert!(ed.session.doc.get(a).is_none() && ed.session.doc.get(b).is_some());
    assert_eq!(ed.session.doc.base.pixel(80, 70), Some(Color::rgb(255, 0, 0)), "drawn into the picture");
    // Flatten All, from the menu on the picture.
    let p = at(&h, 200.0, 250.0);
    right_click(&mut h, p);
    h.get_by_label_contains("Flatten All").click();
    h.run_steps(3);
    assert!(h.state().session.doc.objects.is_empty());
}

#[test]
fn a_right_click_on_an_area_cuts_it() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    let (a, b) = (at(&h, 150.0, 100.0), at(&h, 200.0, 150.0));
    drag(&mut h, a, b);
    let inside = at(&h, 175.0, 125.0);
    right_click(&mut h, inside);
    assert!(h.state().area.is_some(), "a right-click inside keeps the area");
    h.get_by_label_contains("Cut Area").click();
    h.run_steps(3);
    assert!(clip.0.borrow().is_some());
    assert_eq!(h.state().session.doc.base.pixel(175, 125).map(|c| c.a), Some(0));
}

#[test]
fn the_move_tool_selects_part_of_the_picture_where_there_are_no_annotations() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    h.state_mut().set_tool(Tool::Select);
    h.run_steps(1);
    let (a, b) = (at(&h, 150.0, 100.0), at(&h, 250.0, 200.0));
    drag(&mut h, a, b);
    assert!(h.state().area.is_some(), "an area of the picture");
    assert_eq!(h.state().tool, Tool::Select);
    h.get_by_label("Crop to Selection");
    let (from, to) = (at(&h, 200.0, 150.0), at(&h, 120.0, 150.0));
    drag(&mut h, from, to);
    let ed = h.state();
    assert_eq!(ed.session.doc.objects.len(), 1, "that part moved");
    assert_eq!(ed.session.doc.base.pixel(240, 150).map(|c| c.a), Some(0));
    // A click lets go.
    let away = at(&h, 380.0, 280.0);
    click_at(&mut h, away);
    assert!(h.state().area.is_none());
}

/// The highlight's box, if the only annotation is one.
fn highlight_box(h: &Harness<'_, Editor>) -> Option<screengrabcraft_model::Rect> {
    match h.state().session.doc.objects.as_slice() {
        [o] if o.shape.kind() == Kind::Highlight => o.shape.rect(),
        _ => None,
    }
}

fn near(a: screengrabcraft_model::Rect, b: screengrabcraft_model::Rect) -> bool {
    (a.x - b.x).abs() < 3.0 && (a.y - b.y).abs() < 3.0 && (a.w - b.w).abs() < 3.0 && (a.h - b.h).abs() < 3.0
}

/// The highlighter draws as the shape tool does: a drag makes a box, which stays selected with
/// handles to resize it, and moves when dragged.
#[test]
fn the_highlighter_drags_out_a_box_to_resize_and_move() {
    use screengrabcraft_model::Rect;
    let mut h = ready(editor(), Tool::Draw(Kind::Highlight));
    let (a, b) = (at(&h, 60.0, 100.0), at(&h, 300.0, 130.0));
    drag(&mut h, a, b);
    let drawn = highlight_box(&h);
    assert!(drawn.is_some_and(|r| near(r, Rect::new(60.0, 100.0, 240.0, 30.0))), "{drawn:?}");
    let id = h.state().session.doc.objects.first().map(|o| o.id);
    assert_eq!(h.state().session.selected(), id.into_iter().collect::<Vec<_>>(), "left selected, as a shape is");
    assert_eq!(h.state().session.undo_label(), Some("Draw Highlighter"));
    crate::quick_tests::shot(&mut h, "highlight-box");
    // Its corner is a handle: pulling it resizes the box.
    let corner = at(&h, 300.0, 130.0);
    assert!(h.state().handle_at(corner).is_some(), "a handle at the corner");
    let to = at(&h, 340.0, 160.0);
    drag(&mut h, corner, to);
    let resized = highlight_box(&h);
    assert!(resized.is_some_and(|r| near(r, Rect::new(60.0, 100.0, 280.0, 60.0))), "{resized:?}");
    // A drag inside it moves it, even with the highlighter still the tool.
    let (from, to) = (at(&h, 150.0, 130.0), at(&h, 150.0, 180.0));
    drag(&mut h, from, to);
    let moved = highlight_box(&h);
    assert!(moved.is_some_and(|r| near(r, Rect::new(60.0, 150.0, 280.0, 60.0))), "{moved:?}");
    // Too small a drag draws nothing.
    let mut h = ready(editor(), Tool::Draw(Kind::Highlight));
    let (a, b) = (at(&h, 50.0, 50.0), at(&h, 51.0, 51.0));
    drag(&mut h, a, b);
    assert!(h.state().session.doc.objects.is_empty());
}

/// The Hand tool moves the picture round in the window: nothing is drawn, selected or moved.
#[test]
fn the_hand_tool_moves_the_picture_round() {
    let mut ed = editor();
    let id = filled_rect(&mut ed, 100.0, 100.0, 200.0, 100.0);
    let mut h = ready(ed, Tool::Select);
    // D picks it, as its tooltip says.
    h.key_press(egui::Key::D);
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Hand);
    let (before, scale) = (h.state().view.center, h.state().view.scale());
    let rect_before = h.state().session.doc.get(id).map(|o| o.shape.clone());
    // A drag that starts on the annotation moves the picture, not the annotation.
    let from = at(&h, 200.0, 150.0);
    let to = pos2(from.x - 120.0, from.y - 60.0);
    drag(&mut h, from, to);
    let after = h.state().view.center;
    assert!((after.x - (before.x + 120.0 / scale)).abs() < 2.0 && (after.y - (before.y + 60.0 / scale)).abs() < 2.0, "{before:?} -> {after:?}");
    assert_eq!(h.state().session.doc.get(id).map(|o| o.shape.clone()), rect_before, "the annotation stays");
    assert!(h.state().session.selected().is_empty(), "nothing selected");
    assert_eq!(h.state().session.doc.objects.len(), 1, "nothing drawn");
    assert_eq!(h.state().session.undo_label(), None, "nothing to undo");
    // The picture point that was under the pointer is under it still.
    let under = h.state().view.to_image(to);
    assert!(under.distance(screengrabcraft_model::Pt::new(200.0, 150.0)) < 2.0, "{under:?}");
    // A click does nothing either.
    click_at(&mut h, to);
    assert!(h.state().session.selected().is_empty());
}

#[test]
fn copy_with_an_annotation_selected_copies_only_it_and_cut_takes_it_away() {
    let clip = Clipboard::default();
    let mut ed = Editor::new(Box::new(clip.clone()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    let style =
        screengrabcraft_model::Style { fill: Color::rgb(255, 0, 0), stroke: Color::rgb(255, 0, 0), shadow: false, ..Kind::Rect.default_style() };
    let id = ed.session.doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(20.0, 20.0, 60.0, 40.0), radius: 0.0 }, style).unwrap();
    ed.session.select(vec![id]);
    let mut h = ready(ed, Tool::Select);
    h.event(egui::Event::Copy);
    h.run_steps(2);
    let copied = clip.0.borrow().clone().expect("copied");
    // The rectangle and its border, not the 400 × 300 picture.
    assert!(
        copied.width() >= 60 && copied.width() <= 70 && copied.height() >= 40 && copied.height() <= 50,
        "{} × {}",
        copied.width(),
        copied.height()
    );
    assert_eq!(copied.pixel(copied.width() / 2, copied.height() / 2), Some(Color::rgb(255, 0, 0)));
    assert!(h.state().session.doc.get(id).is_some(), "copy keeps it");
    // Copy Picture, from the menu, is the whole picture still.
    let p = at(&h, 300.0, 250.0);
    right_click(&mut h, p);
    h.get_by_label_contains("Copy Picture").click();
    h.run_steps(2);
    assert_eq!(clip.0.borrow().as_ref().map(|r| (r.width(), r.height())), Some((400, 300)));
    // Cut: copied, and gone.
    h.state_mut().session.select(vec![id]);
    *clip.0.borrow_mut() = None;
    h.event(egui::Event::Cut);
    h.run_steps(2);
    assert!(clip.0.borrow().is_some(), "cut copies");
    assert!(h.state().session.doc.get(id).is_none(), "cut takes it away");
}

#[test]
fn ctrl_a_then_ctrl_c_copies_the_whole_picture_with_its_annotations() {
    let clip = Clipboard::default();
    let mut ed = Editor::new(Box::new(clip.clone()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    let style =
        screengrabcraft_model::Style { fill: Color::rgb(255, 0, 0), stroke: Color::rgb(255, 0, 0), shadow: false, ..Kind::Rect.default_style() };
    ed.session.doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(20.0, 20.0, 60.0, 40.0), radius: 0.0 }, style).unwrap();
    // A box drawn on the picture earlier, still there.
    ed.area = Some(screengrabcraft_model::Rect::new(150.0, 100.0, 50.0, 50.0));
    let mut h = ready(ed, Tool::Select);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    assert!(h.state().area.is_none(), "Select All lets go of the box");
    assert_eq!(h.state().session.selected().len(), 1, "and selects every annotation");
    h.event(egui::Event::Copy);
    h.run_steps(2);
    let copied = clip.0.borrow().clone().expect("copied");
    assert_eq!((copied.width(), copied.height()), (400, 300), "the whole picture");
    assert_eq!(copied.pixel(50, 40), Some(Color::rgb(255, 0, 0)), "with the annotation drawn in");
    assert_eq!(copied.pixel(200, 150), Some(BLUE), "and the picture under it");
    // A click on that annotation afterwards: Copy is it alone again (though the same one is
    // selected as Select All selected).
    let p = at(&h, 50.0, 40.0);
    click_at(&mut h, p);
    assert_eq!(h.state().session.selected().len(), 1);
    *clip.0.borrow_mut() = None;
    h.event(egui::Event::Copy);
    h.run_steps(2);
    assert!(clip.0.borrow().as_ref().is_some_and(|r| r.width() < 100), "one annotation alone");
}

#[test]
fn ctrl_a_on_a_picture_without_annotations_selects_it_and_ctrl_c_copies_it() {
    // Select All had nothing to select, and said so in red: the picture looked not selected.
    let clip = Clipboard::default();
    let mut ed = Editor::new(Box::new(clip.clone()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    let mut h = ready(ed, Tool::Draw(Kind::Arrow));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    let err = h.state().toast.as_ref().filter(|t| t.2).map(|t| t.0.clone());
    assert_eq!(err, None, "no error");
    assert!(h.state().everything_selected(), "the picture is selected");
    assert_eq!(h.state().tool, Tool::Select);
    h.event(egui::Event::Copy);
    h.run_steps(2);
    assert_eq!(clip.0.borrow().as_ref().map(|r| (r.width(), r.height())), Some((400, 300)), "the whole picture");
    // Esc lets go of it.
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().everything_selected());
}

#[test]
fn a_new_picture_forgets_the_last_ones_area() {
    let clip = Clipboard::default();
    let mut h = area_editor(&clip);
    let (a, b) = (at(&h, 140.0, 90.0), at(&h, 200.0, 150.0));
    drag(&mut h, a, b);
    assert!(h.state().area.is_some());
    h.state_mut().blank_document();
    h.run_steps(2);
    assert!(h.state().area.is_none());
}

#[test]
fn copy_while_typing_leaves_the_clipboard_to_the_text() {
    let clip = Clipboard::default();
    let mut ed = Editor::new(Box::new(clip.clone()), EditorSettings::default());
    ed.session.replace(square_picture().session.doc.clone());
    ed.view.fit_pending = true;
    let mut h = ready(ed, Tool::Draw(Kind::Text));
    let p = at(&h, 100.0, 100.0);
    click_at(&mut h, p);
    assert!(h.state().editing.is_some(), "typing");
    h.event(egui::Event::Copy);
    h.run_steps(2);
    assert!(clip.0.borrow().is_none(), "no picture copied over the text");
}

#[test]
fn with_a_video_open_the_picture_before_it_opens_from_the_strip() {
    // The picture open before a video was still taken for the one open: a click on it did nothing.
    let disk = many_captures(3);
    let mut h = on_disk(&disk, Some("captures/Capture 001.png"));
    h.run_steps(2);
    h.state_mut().video_path = Some("captures/Recording.sgvideo".to_string());
    h.run_steps(2);
    let pic = h.get_by_label("Capture 001.png").rect();
    click_at(&mut h, pic.center());
    h.run_steps(3);
    let ed = h.state();
    assert_eq!(ed.picture_path.as_deref(), Some("captures/Capture 001.png"));
    assert!(ed.video_path.is_none(), "the picture is the one open now");
}

/// A host with a capture service: what it was asked for.
struct CaptureHost(std::sync::Arc<std::sync::Mutex<Vec<screengrabcraft_model::CaptureMode>>>);

impl crate::services::Services for CaptureHost {
    fn has_paths(&self) -> bool {
        false
    }

    fn can_capture(&self) -> bool {
        true
    }

    fn new_capture(&self, mode: screengrabcraft_model::CaptureMode) -> Result<(), String> {
        self.0.lock().unwrap().push(mode);
        Ok(())
    }
}

#[test]
fn an_editor_started_with_nothing_offers_the_ways_to_start_until_it_is_put_away() {
    use screengrabcraft_model::CaptureMode;
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut ed = Editor::new(Box::new(CaptureHost(asked.clone())), EditorSettings::default());
    ed.offer_welcome();
    let mut h = harness(ed);
    h.run_steps(3);
    for label in ["Capture an Area", "Record a Video", "Open a Picture or a Video…", "Paste from the Clipboard"] {
        h.get_by_label(label);
    }
    crate::quick_tests::shot(&mut h, "welcome");
    h.get_by_label("Capture an Area").click();
    h.run_steps(2);
    h.get_by_label("Record a Video").click();
    h.run_steps(2);
    assert_eq!(*asked.lock().unwrap(), vec![CaptureMode::Region, CaptureMode::Production]);
    // Put away, the blank picture is there to draw on, and it stays away.
    h.get_by_label("Or draw on this blank picture").click();
    h.run_steps(3);
    assert!(!h.state().welcome && h.query_by_label("Capture an Area").is_none());
}

#[test]
fn the_welcome_goes_when_something_is_opened_or_drawn_and_offers_only_what_the_host_can_do() {
    // A host with no capture service (a browser): files and the clipboard only.
    let mut ed = Editor::new(Box::new(NoServices), EditorSettings::default());
    ed.offer_welcome();
    let mut h = harness(ed);
    h.run_steps(3);
    assert!(h.query_by_label("Capture an Area").is_none() && h.query_by_label("Record a Video").is_none());
    h.get_by_label("Paste from the Clipboard");
    // A picture opened: it's gone.
    h.state_mut().open_picture(Raster::filled(300, 200, Color::WHITE).unwrap(), None);
    h.run_steps(3);
    assert!(!h.state().welcome && h.query_by_label("Paste from the Clipboard").is_none());
    // Started over (the window closed and kept ready), it is offered again; drawn on, it goes.
    h.state_mut().start_over();
    h.run_steps(3);
    h.get_by_label("Paste from the Clipboard");
    filled_rect(h.state_mut(), 20.0, 20.0, 40.0, 30.0);
    h.run_steps(3);
    assert!(!h.state().welcome && h.query_by_label("Paste from the Clipboard").is_none());
    // An editor that wasn't told to never shows it (one opened with a capture).
    let mut h = harness(editor());
    h.run_steps(3);
    assert!(h.query_by_label("Paste from the Clipboard").is_none());
}

#[test]
fn the_welcome_and_the_named_tool_bar_are_readable_in_the_light_look() {
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let settings = EditorSettings { theme: screengrabcraft_model::Theme::Light, ..EditorSettings::default() };
    let mut ed = Editor::new(Box::new(CaptureHost(asked)), settings);
    ed.offer_welcome();
    let mut h = Harness::builder().with_size(egui::vec2(1600.0, 900.0)).build_ui_state(
        |ui, ed: &mut Editor| {
            let ctx = ui.ctx().clone();
            ed.logic(&ctx);
            ed.ui(ui);
        },
        ed,
    );
    h.run_steps(4);
    assert!(!crate::theme::Tokens::get(&h.ctx).dark, "the light look is the one drawn");
    h.get_by_label("Capture an Area");
    crate::quick_tests::shot(&mut h, "welcome-light");
}

#[test]
fn cut_out_takes_the_strip_dragged_across_out_and_joins_the_rest() {
    let mut ed = editor();
    // Something right of the strip, to move with the picture.
    ed.session.execute("object.add", &serde_json::json!({"object": {"type": "rect", "rect": {"x": 300, "y": 100, "w": 40, "h": 40}}})).unwrap();
    let mut h = ready(ed, Tool::CutOut);
    for label in ["Cut Out", "Columns", "Rows", "Straight", "Saw", "Wave"] {
        assert!(h.query_all_by_label(label).next().is_some(), "{label}");
    }
    // Columns 100 to 200 out, dragged a little slanted (only across counts).
    let (a, b) = (at(&h, 100.0, 40.0), at(&h, 200.0, 260.0));
    drag(&mut h, a, b);
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/cut-out-columns.png"));
    }
    {
        let ed = h.state();
        assert_eq!((ed.session.doc.width(), ed.session.doc.height()), (300, 300));
        let o = ed.session.doc.objects.first().unwrap();
        assert!((o.shape.rect().unwrap().x - 200.0).abs() < 1.5, "{:?}", o.shape.rect());
    }
    // Rows, with a wave: a see-through gap along the join.
    h.state_mut().settings.cut_out.rows = true;
    h.state_mut().settings.cut_out.edge = screengrabcraft_model::settings::CutEdge::Wave;
    h.run_steps(2);
    let (a, b) = (at(&h, 20.0, 50.0), at(&h, 20.0, 110.0));
    drag(&mut h, a, b);
    {
        let ed = h.state();
        assert_eq!((ed.session.doc.width(), ed.session.doc.height()), (300, 240));
        assert!((0..300).any(|x| ed.session.doc.base.pixel(x, 50).is_some_and(|p| p.a == 0)), "a gap along the join");
    }
    // One undo step each.
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, "edit.undo", serde_json::json!({}));
    h.state_mut().run(&ctx, "edit.undo", serde_json::json!({}));
    assert_eq!((h.state().session.doc.width(), h.state().session.doc.height()), (400, 300));
    // A click takes nothing out.
    let p = at(&h, 50.0, 50.0);
    click_at(&mut h, p);
    assert_eq!(h.state().session.doc.width(), 400);
}

/// A box is turned by the round handle above it; a turned box is resized along its own sides;
/// two grouped with Ctrl+G are selected and moved as one; the right-click menu arranges them.
#[test]
fn a_box_is_turned_by_its_handle_and_a_group_moves_as_one() {
    use screengrabcraft_model::{ObjectId, Pt};
    let mut h = harness(editor());
    h.run_steps(4);
    let add = |h: &mut Harness<'_, Editor>, x: f32, colour: &str| {
        let obj = serde_json::json!({"type": "rect", "rect": {"x": x, "y": 100, "w": 120, "h": 60}, "style": {"fill": colour, "shadow": false}});
        let out = h.state_mut().session.execute("object.add", &serde_json::json!({ "object": obj })).unwrap();
        ObjectId(out["id"].as_u64().unwrap())
    };
    let a = add(&mut h, 40.0, "#1E88E5");
    h.state_mut().set_tool(Tool::Select);
    h.state_mut().session.select(vec![a]);
    h.run_steps(2);
    let (pivot, knob) = h.state().turn_handle().unwrap();
    assert_eq!(pivot, Pt::new(100.0, 130.0));
    assert!((knob.x - 100.0).abs() < 0.01 && knob.y < 100.0, "{knob:?}");
    // Round to the right of its middle: a quarter turn, the way a clock goes.
    let (from, to) = (h.state().view.to_screen(knob), at(&h, 200.0, 130.0));
    drag(&mut h, from, to);
    let turned = h.state().session.doc.get(a).unwrap().rotation;
    assert!((turned - 90.0).abs() < 2.0, "{turned}");
    assert_eq!(h.state().session.undo_label(), Some("Rotate"));
    crate::quick_tests::shot(&mut h, "turned-box");
    // Its corner handle is where the turned corner shows, and pulls along the box's own side.
    let (_, corner) =
        h.state().session.doc.get(a).unwrap().handles().into_iter().find(|(k, _)| *k == screengrabcraft_model::Handle::BottomRight).unwrap();
    let c = h.state().view.to_screen(corner);
    assert!(h.state().handle_at(c).is_some_and(|(_, k)| k == screengrabcraft_model::Handle::BottomRight));
    // Shift snaps the turn to steps of 15°.
    h.state_mut().session.execute("object.rotate", &serde_json::json!({"angle": 0})).unwrap();
    // A second box; both selected, grouped by Ctrl+G.
    let b = add(&mut h, 220.0, "#43A047");
    h.state_mut().session.select(vec![a, b]);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::G);
    h.run_steps(3);
    let g = h.state().session.doc.get(a).unwrap().group;
    assert!(g.is_some() && h.state().session.doc.get(b).unwrap().group == g, "grouped");
    // A click on one selects both, and a drag moves both.
    let p = at(&h, 270.0, 130.0);
    let away = at(&h, 380.0, 280.0);
    crate::tests::click_at(&mut h, away);
    assert!(h.state().session.selected().is_empty());
    crate::tests::click_at(&mut h, p);
    assert_eq!(h.state().session.selected(), vec![a, b]);
    let left = |h: &Harness<'_, Editor>, id| h.state().session.doc.get(id).unwrap().shape.rect().unwrap().x;
    let down = at(&h, 270.0, 200.0);
    drag(&mut h, p, down);
    assert_eq!((left(&h, a), left(&h, b)), (40.0, 220.0), "moved down together");
    assert!(h.state().session.doc.get(a).unwrap().shape.rect().unwrap().y > 150.0);
    // The group has a turning handle too.
    assert!(h.state().turn_handle().is_some());
    crate::quick_tests::shot(&mut h, "group-selected");
    // The right-click menu arranges them.
    let on = at(&h, 270.0, 200.0);
    right_click(&mut h, on);
    crate::quick_tests::shot(&mut h, "arrange-right-click");
    let sub = h.get_by_label_contains("Rotate and Flip").rect().center();
    h.hover_at(sub);
    h.run_steps(3);
    h.get_by_label_contains("Rotate and Flip").click();
    h.run_steps(3);
    crate::quick_tests::shot(&mut h, "arrange-menu");
    h.get_by_label("Flip Across").click();
    h.run_steps(3);
    assert_eq!((left(&h, a), left(&h, b)), (220.0, 40.0), "mirrored round their middle");
    assert_eq!(h.state().session.undo_label(), Some("Flip Annotations"));
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::G);
    h.run_steps(3);
    assert_eq!(h.state().session.doc.get(a).unwrap().group, None, "ungrouped");
}

/// The Selection tool selects an ellipse, a freehand outline or a colour (the magic wand), the
/// selection turns inside out, and what is done to it keeps to its shape; the eraser rubs out.
#[test]
fn ellipse_freehand_and_wand_selections_and_the_eraser() {
    let mut ed = editor();
    // White with a blue square.
    let mut pic = Raster::filled(400, 300, Color::WHITE).unwrap();
    for y in 100..180 {
        for x in 150..250 {
            let i = (y * 400 + x) * 4;
            pic.pixels_mut()[i..i + 4].copy_from_slice(&[30, 90, 220, 255]);
        }
    }
    ed.session.replace(Document::new(pic));
    let mut h = harness(ed);
    h.run_steps(4);
    h.state_mut().set_tool(Tool::Area);
    h.run_steps(2);
    let alpha = |h: &Harness<'_, Editor>, x, y| h.state().session.doc.base.pixel(x, y).map_or(0, |c| c.a);
    // The magic wand: a click on the blue takes the square.
    h.state_mut().area_mode = crate::selection::AreaMode::Wand;
    let blue = at(&h, 200.0, 140.0);
    click_at(&mut h, blue);
    assert_eq!(h.state().area, Some(screengrabcraft_model::Rect::new(150.0, 100.0, 100.0, 80.0)));
    crate::quick_tests::shot(&mut h, "magic-wand");
    // Inverted, then deleted: the white goes, the blue stays.
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::I);
    h.run_steps(3);
    assert_eq!(h.state().area, Some(h.state().session.doc.bounds()));
    crate::quick_tests::shot(&mut h, "selection-inverted");
    h.key_press(egui::Key::Delete);
    h.run_steps(3);
    assert_eq!((alpha(&h, 10, 10), alpha(&h, 200, 140)), (0, 255));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().area.is_none());
    // An ellipse dragged out, then deleted: its box's corner stays.
    h.state_mut().area_mode = crate::selection::AreaMode::Ellipse;
    let (a, b) = (at(&h, 20.0, 20.0), at(&h, 120.0, 100.0));
    drag(&mut h, a, b);
    assert!(h.state().area_shape().is_some());
    crate::quick_tests::shot(&mut h, "ellipse-selection");
    h.key_press(egui::Key::Delete);
    h.run_steps(3);
    assert_eq!((alpha(&h, 70, 60), alpha(&h, 22, 22)), (0, 255));
    // A freehand outline round a corner.
    h.state_mut().area_mode = crate::selection::AreaMode::Freehand;
    for (x, y) in [(300.0, 200.0), (390.0, 200.0), (390.0, 290.0), (300.0, 290.0)] {
        let p = at(&h, x, y);
        if (x, y) == (300.0, 200.0) {
            h.hover_at(p);
            h.run_steps(1);
            h.drag_at(p);
        } else {
            h.hover_at(p);
        }
        h.run_steps(1);
    }
    let end = at(&h, 300.0, 210.0);
    h.drop_at(end);
    h.run_steps(3);
    assert!(matches!(h.state().area_shape().map(|c| &c.shape), Some(screengrabcraft_render::region::AreaShape::Freehand { .. })));
    // The eraser: a drag rubs out a line.
    h.state_mut().set_tool(Tool::Eraser);
    h.state_mut().eraser_width = 10.0;
    h.run_steps(2);
    crate::quick_tests::shot(&mut h, "eraser-panel");
    let (a, b) = (at(&h, 20.0, 250.0), at(&h, 280.0, 250.0));
    drag(&mut h, a, b);
    assert_eq!(h.state().session.undo_label(), Some("Erase"));
    assert_eq!((alpha(&h, 150, 250), alpha(&h, 150, 240)), (0, 255));
}

/// Combine Pictures puts this picture and others (a recent capture, files) together; Template
/// lays them out on a page with a title and the steps' words, every part an annotation.
#[test]
fn pictures_are_combined_and_laid_out_in_a_template_from_the_image_menu() {
    use crate::compose::ComposeKind;
    let mut h = harness(editor());
    h.run_steps(4);
    h.get_by_label("Image").click();
    h.run_steps(2);
    h.get_by_label("Combine Pictures…").click();
    h.run_steps(3);
    assert!(h.state().compose.is_some());
    // A picture file picked (as the host hands it over).
    let pic = Raster::filled(120, 90, Color::rgb(0, 0, 255)).unwrap();
    let bytes = screengrabcraft_render::encode(&pic, ImageFormat::Png, 92).unwrap();
    let ctx = h.ctx.clone();
    h.state_mut().compose_files(&ctx, vec![OpenedFile { name: "blue.png".into(), path: None, bytes: bytes.clone() }]);
    h.run_steps(3);
    h.get_by_label_contains("blue.png");
    crate::quick_tests::shot(&mut h, "combine-pictures");
    h.get_by_label("Combine").click();
    h.run_steps(3);
    assert!(h.state().compose.is_none());
    assert_eq!(h.state().session.undo_label(), Some("Combine Pictures"));
    assert!(h.state().session.doc.width() > 400 + 120);
    assert!(h.state().session.lent.is_empty());
    // A template of the two, with a title and the steps' words.
    h.state_mut().session.undo();
    h.state_mut().open_compose(ComposeKind::Template);
    h.state_mut().compose_files(&ctx, vec![OpenedFile { name: "blue.png".into(), path: None, bytes }]);
    if let Some(c) = &mut h.state_mut().compose {
        c.title = "How to do it".into();
        c.steps = vec!["Open the menu".into(), "Pick the blue one".into()];
    }
    h.run_steps(3);
    crate::quick_tests::shot(&mut h, "template-window");
    h.get_by_label("Make").click();
    h.run_steps(6);
    let doc = &h.state().session.doc;
    assert_eq!((doc.count(Kind::Image), doc.count(Kind::Step), doc.count(Kind::Text)), (2, 2, 3));
    crate::quick_tests::shot(&mut h, "template-made");
}

/// A capture with the pointer in it, as the capture service keeps it (the pointer drawn in, and
/// the side file with it as an annotation of its own): the editor opens it with the pointer as a
/// picture annotation, which is moved or deleted like any other.
#[test]
fn the_captured_pointer_is_an_annotation_to_move_or_delete() {
    let plain = Raster::filled(400, 300, Color::rgb(30, 90, 200)).unwrap();
    let drawn = screengrabcraft_render::pointer::draw(&plain, 200.0, 150.0, 1.0).unwrap();
    let doc = screengrabcraft_render::pointer::as_document(&plain, 200.0, 150.0, 1.0).unwrap();
    let side_bytes = screengrabcraft_render::project::save_with_original(&doc, Some(&plain)).unwrap();
    let png = screengrabcraft_render::encode(&drawn, ImageFormat::Png, 100).unwrap();
    let disk = Disk::with(&[("captures/a.png", png), ("captures/a.sgcraft", side_bytes)]);
    let mut h = on_disk(&disk, Some("captures/a.png"));
    let ed = h.state();
    assert!(ed.session.doc.base == plain, "the picture under it is the screen alone");
    assert!(matches!(ed.session.doc.objects.as_slice(), [o] if matches!(o.shape, Shape::Image { .. })), "the pointer, a picture annotation");
    // Clicked and deleted: the screen as it was, with no pointer.
    h.state_mut().set_tool(Tool::Select);
    let p = at(&h, 203.0, 158.0);
    click_at(&mut h, p);
    assert_eq!(h.state().session.selected().len(), 1);
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert!(h.state().session.doc.objects.is_empty());
    h.run_steps(6);
    let flat = screengrabcraft_render::decode(&disk.get("captures/a.png").unwrap()).unwrap();
    assert!(flat == plain, "written again without it");
}

/// Batch Changes keeps an effect's settings before its window is drawn: what it would run is what
/// the effect's own window applies, for every effect (the picture and capture work met here).
#[test]
fn a_dialogs_batch_command_is_what_its_window_applies() {
    use crate::dialogs::{Dialog, body, command};
    let doc = Document::new(Raster::filled(40, 30, Color::WHITE).unwrap());
    let all = [
        Dialog::resize(&doc),
        Dialog::canvas(),
        Dialog::border(),
        Dialog::shadow(),
        Dialog::torn(),
        Dialog::rotate_any(),
        Dialog::round(),
        Dialog::brightness(),
        Dialog::wavy(),
        Dialog::faded(),
        Dialog::bevel(),
        Dialog::perspective(),
        Dialog::curl(),
        Dialog::reflection(),
        Dialog::hue(),
        Dialog::replace(),
        Dialog::sharpen(),
        Dialog::blur(),
        Dialog::watermark(),
        Dialog::details(),
    ];
    type Shown = (Dialog, Option<(&'static str, serde_json::Value)>);
    for d in all {
        let mut h = Harness::builder().with_size(egui::vec2(600.0, 700.0)).build_ui_state(|ui, s: &mut Shown| s.1 = body(&mut s.0, ui), (d, None));
        h.step();
        let (d, shown) = h.state();
        assert!(shown.is_some(), "{}", d.title());
        assert_eq!(&command(d), shown, "{}", d.title());
    }
}

// ---- the last file opened again ----

/// The Image Editor as the program starts it with nothing to open, on a fake disk.
fn started_with_nothing(disk: &Disk, settings: EditorSettings) -> Harness<'static, Editor> {
    let mut ed = Editor::new(Box::new(disk.clone()), EditorSettings { show_tray: true, ..settings });
    ed.offer_welcome();
    ed.reopen_last();
    harness(ed)
}

fn welcome_shown(h: &Harness<'_, Editor>) -> bool {
    h.query_all_by_label("Nothing open yet").next().is_some()
}

fn last(path: &str) -> EditorSettings {
    EditorSettings { last_picture: Some(path.to_string()), ..EditorSettings::default() }
}

#[test]
fn the_image_editor_opens_with_the_last_picture_it_had_open_once_the_window_is_up() {
    let disk =
        Disk::with(&[("C:/Captures/before.png", png(300, 200, Color::rgb(0, 128, 255))), ("C:/Captures/newest.png", png(500, 400, Color::WHITE))]);
    // What it had open, not merely the newest capture.
    let mut ed = Editor::new(Box::new(disk.clone()), EditorSettings { show_tray: true, ..last("C:/Captures/before.png") });
    ed.offer_welcome();
    let mut h = harness(ed);
    // Asked for as the window opens: its first frame (however many passes egui draws it in) is
    // drawn without it, and with no welcome card meanwhile.
    h.state_mut().reopen_last();
    h.step();
    assert_eq!(h.state().picture_path, None);
    assert!(!welcome_shown(&h));
    h.run_steps(3);
    let ed = h.state();
    assert_eq!(ed.picture_path.as_deref(), Some("C:/Captures/before.png"));
    assert_eq!((ed.session.doc.width(), ed.session.doc.height()), (300, 200));
    assert_eq!(ed.name, "before");
    assert_eq!(ed.toast_text(), None, "nothing said");
    assert!(!welcome_shown(&h));
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/opened-with-the-last-picture.png"));
    }
}

#[test]
fn a_last_project_opens_again_with_its_annotations() {
    let mut doc = Document::new(Raster::filled(320, 240, Color::WHITE).unwrap());
    doc.add(Shape::Rect { rect: screengrabcraft_model::Rect::new(20.0, 20.0, 100.0, 60.0), radius: 0.0 }, Kind::Rect.default_style()).unwrap();
    let bytes = screengrabcraft_render::project::save(&doc).unwrap();
    let disk = Disk::with(&[("C:/Work/plan.sgcraft", bytes)]);
    let mut h = started_with_nothing(&disk, last("C:/Work/plan.sgcraft"));
    h.run_steps(3);
    assert_eq!(h.state().project_path.as_deref(), Some("C:/Work/plan.sgcraft"));
    assert_eq!(h.state().session.doc.objects.len(), 1);
}

#[test]
fn a_last_picture_gone_or_unreadable_is_passed_over_quietly_for_the_one_before() {
    let mut by_another_name = screengrabcraft_media::recording::MAGIC.to_vec();
    by_another_name.extend(b" a recording, by a picture's name");
    let disk = Disk::with(&[
        ("C:/Captures/broken.png", b"not a picture at all".to_vec()),
        ("C:/Captures/recording.png", by_another_name),
        ("C:/Captures/good.png", png(240, 160, Color::rgb(30, 160, 60))),
    ]);
    let settings = EditorSettings {
        // Shared with the Video Editor: its recordings and made videos aren't for this one.
        recent: [
            "C:/Captures/gone.png",
            "C:/Captures/broken.png",
            "C:/Captures/Week.sgvideo",
            "C:/Captures/Week.mp4",
            "C:/Captures/recording.png",
            "C:/Captures/good.png",
        ]
        .map(str::to_string)
        .to_vec(),
        ..last("C:/Captures/gone.png")
    };
    let mut h = started_with_nothing(&disk, settings);
    h.run_steps(3);
    let ed = h.state();
    assert_eq!(ed.picture_path.as_deref(), Some("C:/Captures/good.png"));
    assert!(ed.video.is_none() && ed.opening_video.is_none());
    assert_eq!(ed.toast_text(), None, "the ones passed over aren't spoken of");
    // The one that opened is the last picture now, and first of the recent files.
    assert_eq!(ed.settings.last_picture.as_deref(), Some("C:/Captures/good.png"));
    assert_eq!(ed.settings.recent.first().map(String::as_str), Some("C:/Captures/good.png"));
}

#[test]
fn a_picture_that_cant_be_opened_isnt_kept_as_one_to_open_again() {
    let disk = Disk::with(&[("C:/Captures/broken.png", b"not a picture at all".to_vec())]);
    let mut h = on_disk(&disk, Some("C:/Captures/broken.png"));
    h.run_steps(1);
    assert!(h.state().toast_text().is_some(), "opened by the owner, it's said");
    assert_eq!(h.state().settings.last_picture, None);
    assert!(h.state().settings.recent.is_empty());
}

#[test]
fn with_no_last_picture_the_newest_capture_opens_and_with_none_at_all_the_welcome_card() {
    let disk = Disk::with(&[("C:/Captures/older.png", png(200, 100, Color::WHITE)), ("C:/Captures/newer.png", png(220, 110, Color::WHITE))]);
    // Written again since: the newest.
    disk.put("C:/Captures/newer.png", png(220, 110, Color::WHITE));
    let mut h = started_with_nothing(&disk, EditorSettings::default());
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/newer.png"));

    // Nothing there to open: the ways to start, as before, and no notice.
    let mut h = started_with_nothing(&Disk::default(), last("C:/Captures/gone.png"));
    h.run_steps(3);
    assert_eq!(h.state().picture_path, None);
    assert_eq!(h.state().toast_text(), None);
    assert!(welcome_shown(&h), "the welcome card once there's nothing to open again");
}

#[test]
fn a_file_given_at_the_start_or_a_capture_handed_over_wins_over_the_last_picture() {
    let disk =
        Disk::with(&[("C:/Captures/last.png", png(300, 200, Color::WHITE)), ("C:/Captures/given.png", png(260, 180, Color::rgb(200, 30, 30)))]);
    // A file on the command line, opened as the editor is made.
    let mut ed = Editor::new(Box::new(disk.clone()), last("C:/Captures/last.png"));
    ed.open_path(&egui::Context::default(), "C:/Captures/given.png");
    ed.reopen_last();
    let mut h = harness(ed);
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/given.png"));
    // A capture handed over between the window being asked for and its first frames.
    let mut h = started_with_nothing(&disk, last("C:/Captures/last.png"));
    let ctx = h.ctx.clone();
    h.state_mut().open_path(&ctx, "C:/Captures/given.png");
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/given.png"), "the capture stays");
    // A capture with no file (handed over as a picture), the same.
    let mut h = started_with_nothing(&disk, last("C:/Captures/last.png"));
    h.state_mut().open_picture(Raster::filled(90, 60, Color::BLACK).unwrap(), Some("Capture".into()));
    h.run_steps(3);
    assert_eq!((h.state().picture_path.as_deref(), h.state().session.doc.width()), (None, 90));
}

#[test]
fn an_editor_kept_ready_opens_the_last_picture_only_when_brought_to_the_owner() {
    let disk = Disk::with(&[("C:/Captures/last.png", png(300, 200, Color::WHITE)), ("C:/Captures/capture.png", png(120, 80, Color::BLACK))]);
    // Started out of sight: nothing asked, nothing opened, whatever frames are drawn.
    let mut ed = Editor::new(Box::new(disk.clone()), last("C:/Captures/last.png"));
    ed.offer_welcome();
    let mut h = harness(ed);
    h.run_steps(3);
    assert_eq!(h.state().picture_path, None);
    // A capture comes to it: the capture, never the old file.
    let ctx = h.ctx.clone();
    h.state_mut().open_path(&ctx, "C:/Captures/capture.png");
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/capture.png"));
    // Its window closed, it's kept ready again with an empty picture; then the owner opens the
    // editor with nothing: what it last had open, the capture.
    h.state_mut().start_over();
    h.run_steps(2);
    assert_eq!(h.state().picture_path, None);
    h.state_mut().reopen_last();
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/capture.png"));
    // Asked again while it has a picture open (the window already on the screen): it keeps it.
    draw_arrow(&mut h);
    h.state_mut().reopen_last();
    h.run_steps(3);
    assert_eq!(h.state().picture_path.as_deref(), Some("C:/Captures/capture.png"));
    assert_eq!(h.state().session.doc.objects.len(), 1, "what was drawn stays");
}

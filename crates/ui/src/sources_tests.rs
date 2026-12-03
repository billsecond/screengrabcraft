//! Several recordings in one video, driven headless: Add a Recording from the File menu and the
//! window that picks its sources, a recording dropped on the video, Record More and the recording
//! it hands back, a new recording of several cameras asking which sources go in, and a recording
//! the video uses that isn't found. All made-up recordings; nothing of the owner's.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use screengrabcraft_media::recording::{Header, RecordingWriter, StreamInfo, StreamKind};
use screengrabcraft_media::timeline::Timeline;
use screengrabcraft_model::{Color, EditorSettings, Raster};

use crate::editor::Editor;
use crate::services::{DialogResult, OpenedFile};

const VIDEO: &str = "C:/Captures/Production.sgvideo";
const TAKE: &str = "C:/Captures/Take 2.sgvideo";

/// A made-up recording: `secs` of a screen of one colour, cameras of that colour and microphones
/// humming at `level`, named as given.
fn made_up(secs: u64, screen: [u8; 3], level: i16, cameras: &[&str], mics: &[&str]) -> Vec<u8> {
    let mut streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 320, height: 180, channels: 0 }];
    let (mut cams, mut voices) = (Vec::new(), Vec::new());
    for (k, c) in cameras.iter().enumerate() {
        let id = 1 + k as u8;
        streams.push(StreamInfo { id, kind: StreamKind::Camera, name: c.to_string(), width: 64, height: 48, channels: 0 });
        cams.push(id);
    }
    for (k, m) in mics.iter().enumerate() {
        let id = 10 + k as u8;
        streams.push(StreamInfo { id, kind: StreamKind::Microphone, name: m.to_string(), width: 0, height: 0, channels: 1 });
        voices.push(id);
    }
    let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&image::RgbImage::from_pixel(64, 48, image::Rgb(screen))).unwrap();
    for t in 0..secs * 10 {
        w.video_frame(0, t * 100_000, &Raster::filled(320, 180, Color::rgb(screen[0], screen[1], screen[2])).unwrap()).unwrap();
        for c in &cams {
            w.jpeg_frame(*c, t * 100_000, &jpeg).unwrap();
        }
        for m in &voices {
            w.audio(*m, t * 4800, &[level; 4800]).unwrap();
        }
    }
    w.finish(secs * 1_000_000).unwrap()
}

/// The recording the tests edit: 4 s of white, a webcam, a desk microphone.
fn production() -> Vec<u8> {
    made_up(4, [255, 255, 255], 1000, &["Webcam"], &["Desk microphone"])
}

/// Another take: 2 s of orange, a webcam, a headset.
fn take() -> Vec<u8> {
    made_up(2, [240, 140, 20], -3000, &["Webcam"], &["Headset"])
}

/// A take of `secs` whose pointer rests at one spot and clicks now and then.
fn pointed(secs: u64) -> Vec<u8> {
    use screengrabcraft_media::pointer::{LEFT, SHOWING, Sample};
    let streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 320, height: 180, channels: 0 }];
    let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
    for t in 0..secs * 10 {
        w.video_frame(0, t * 100_000, &Raster::filled(320, 180, Color::rgb(240, 140, 20)).unwrap()).unwrap();
        w.pointer(&Sample { t: t * 100_000, x: 250.0, y: 40.0, flags: SHOWING | if t % 15 == 5 { LEFT } else { 0 }, shape: 0 }).unwrap();
    }
    w.finish(secs * 1_000_000).unwrap()
}

/// A host with files (recordings, read where they are) and the capture service's Record More.
#[derive(Clone, Default)]
struct Host {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    answer: Arc<Mutex<Option<DialogResult>>>,
    asked_to_add: Arc<Mutex<usize>>,
    record_more: Arc<Mutex<Vec<String>>>,
    /// Settings, Recording: a new recording follows the pointer by itself.
    auto_follow: bool,
}

impl Host {
    fn with(files: &[(&str, Vec<u8>)]) -> Host {
        let h = Host::default();
        h.files.lock().unwrap().extend(files.iter().map(|(p, b)| (p.to_string(), b.clone())));
        h
    }
}

impl crate::services::Services for Host {
    fn file_exists(&self, path: &str) -> bool {
        self.files.lock().unwrap().contains_key(path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.files.lock().unwrap().get(path).cloned().ok_or_else(|| "no such file".to_string())
    }
    fn open_recording(&self, path: &str) -> Result<Box<dyn screengrabcraft_media::recording::Source>, String> {
        match self.files.lock().unwrap().get(path) {
            Some(b) => Ok(Box::new(b.clone())),
            None => Err("no such file".to_string()),
        }
    }
    fn append_file(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(f) = self.files.lock().unwrap().get_mut(path) {
            f.extend_from_slice(bytes);
        }
        Ok(())
    }
    fn poll_dialog(&self) -> Option<DialogResult> {
        self.answer.lock().unwrap().take()
    }
    fn request_add_recordings(&self) {
        *self.asked_to_add.lock().unwrap() += 1;
    }
    fn can_record_more(&self) -> bool {
        true
    }
    fn auto_follow(&self) -> bool {
        self.auto_follow
    }
    fn record_more(&self, into: &str) -> Result<(), String> {
        self.record_more.lock().unwrap().push(into.to_string());
        Ok(())
    }
    fn load_media(&self, path: &str) -> Result<screengrabcraft_media::media_store::MediaJob, String> {
        let bytes = self.files.lock().unwrap().get(path).cloned().ok_or("no such file")?;
        let rec = screengrabcraft_media::recording::Recording::open(Box::new(bytes)).map_err(|e| e.to_string())?;
        Ok(Arc::new(Mutex::new(Some(Ok(screengrabcraft_media::media_store::Loaded::recording(rec))))))
    }
}

/// The video editor with `path` open (its bytes as the host has them).
fn harness(host: Host, path: &str) -> Harness<'static, Editor> {
    let bytes = host.files.lock().unwrap().get(path).cloned().unwrap();
    let mut ed = Editor::new(Box::new(host), EditorSettings::default());
    ed.kind = crate::EditorKind::Video;
    ed.open_file(&egui::Context::default(), OpenedFile { name: crate::editor::file_name(path), path: Some(path.to_string()), bytes });
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(0.25).build_ui_state(
        |ui, ed: &mut Editor| {
            let ctx = ui.ctx().clone();
            ed.logic(&ctx);
            ed.ui(ui);
        },
        ed,
    );
    h.run_steps(3);
    h
}

/// Frames until `done` (recordings are read on threads of their own), or a while has gone by.
fn until(h: &mut Harness<'_, Editor>, done: impl Fn(&Editor) -> bool) {
    for _ in 0..500 {
        if done(h.state()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn picking(ed: &Editor) -> bool {
    ed.video.as_ref().is_some_and(|v| v.picking())
}

fn rows(h: &Harness<'_, Editor>) -> Vec<(String, bool)> {
    h.state().video.as_ref().and_then(|v| v.picker_rows()).unwrap_or_default()
}

fn timeline(h: &Harness<'_, Editor>) -> Timeline {
    h.state().video.as_ref().unwrap().session.timeline.clone()
}

/// A picture of the window, where the owner's tests keep them (`SGC_SHOTS`).
fn shot(h: &mut Harness<'_, Editor>, name: &str) {
    if let Ok(dir) = std::env::var("SGC_SHOTS")
        && let Ok(img) = h.render()
    {
        let _ = img.save(format!("{dir}/{name}.png"));
    }
}

/// What of the window picking sources doesn't fit inside it (see [`crate::fit::spills`]): only
/// what's drawn in it is looked at.
fn picker_spills(h: &Harness<'_, Editor>) -> Vec<String> {
    let window = h.ctx.memory(|m| m.area_rect(egui::Id::new("pick-sources"))).expect("its window");
    let screen = h.ctx.content_rect();
    let all = &h.output().shapes;
    // What's painted after the dimmed backdrop under it, inside it.
    let backdrop =
        all.iter().rposition(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.rect.contains_rect(screen.shrink(1.0)))).map_or(0, |i| i + 1);
    let shapes: Vec<egui::epaint::ClippedShape> =
        all.iter().skip(backdrop).filter(|s| window.expand(1.0).contains_rect(s.shape.visual_bounding_rect())).cloned().collect();
    assert!(shapes.len() > 10, "what's drawn in it: {}", shapes.len());
    crate::fit::spills(&shapes, screen)
}

/// The colour in the middle of the picture at `t`.
fn middle(h: &mut Harness<'_, Editor>, t: u64) -> Color {
    let pic = h.state_mut().video.as_mut().unwrap().frame_at(t);
    pic.pixel(pic.width() / 2, pic.height() / 2).unwrap()
}

#[test]
fn add_a_recording_from_the_file_menu_picks_its_sources_and_puts_its_tracks_after_the_video() {
    let host = Host::with(&[(VIDEO, production()), (TAKE, take())]);
    let mut h = harness(host.clone(), VIDEO);
    assert!(!picking(h.state()), "one camera and one microphone: nothing to pick");
    h.get_by_label("File").click();
    h.run_steps(1);
    h.get_by_label("Add a Recording…").click();
    h.run_steps(1);
    assert_eq!(*host.asked_to_add.lock().unwrap(), 1);
    *host.answer.lock().unwrap() = Some(DialogResult::AddRecordings(vec![TAKE.to_string()]));
    until(&mut h, picking);
    // Its sources, each by its device's name, all ticked.
    let all = vec![("Screen".to_string(), true), ("Camera: Webcam".to_string(), true), ("Microphone: Headset".to_string(), true)];
    assert_eq!(rows(&h), all);
    assert!(h.query_by_label("Add").is_some() && h.query_by_label("Cancel").is_some(), "its window");
    // None, then All; then its microphone left out.
    h.get_by_label("None").click();
    h.run_steps(1);
    assert!(rows(&h).iter().all(|(_, on)| !on));
    h.get_by_label("All").click();
    h.run_steps(1);
    assert_eq!(rows(&h), all);
    h.get_by_label("Microphone: Headset").click();
    h.run_steps(2);
    assert_eq!(rows(&h).last(), Some(&("Microphone: Headset".to_string(), false)));
    // Its words inside its boxes.
    let spilled = picker_spills(&h);
    assert!(spilled.is_empty(), "{spilled:?}");
    shot(&mut h, "add-recording-picker");
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert!(!picking(h.state()));
    let tl = timeline(&h);
    assert_eq!(tl.length(), 6_000_000, "after the video's own four seconds");
    assert_eq!(tl.sources.list().iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["Take 2.sgvideo"], "kept beside the video");
    let theirs: Vec<usize> = (0..tl.tracks.len()).filter(|&i| tl.tracks[i].source == 1).collect();
    assert_eq!(theirs.len(), 3, "a track for each of its sources");
    let mic = *theirs.iter().find(|&&i| tl.tracks[i].kind == StreamKind::Microphone).unwrap();
    assert!(tl.tracks[mic].muted, "left out: muted, not taken away");
    assert!(theirs.iter().filter(|&&i| i != mic).all(|&i| !tl.tracks[i].muted));
    assert_eq!(h.state().video.as_ref().unwrap().session.undo_label(), Some("Add a Recording"));
    // The video's own picture, then the other's after it.
    assert_eq!(middle(&mut h, 1_000_000), Color::WHITE);
    let orange = middle(&mut h, 5_000_000);
    assert!(orange.r > 200 && orange.b < 60, "{orange:?}");
    // Its header names it; its switch shows it again.
    assert!(h.query_by_label("Microphone · Take 2").is_some() || h.query_all_by_label("Microphone · Take 2").next().is_some());
    let mut switches: Vec<egui::Rect> = h.query_all_by_label("Show").map(|n| n.rect()).collect();
    switches.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    let at = switches.get(mic).copied().unwrap();
    crate::tests::click_at(&mut h, at.center());
    h.run_steps(2);
    assert!(!timeline(&h).tracks[mic].muted, "shown again from its header");
    shot(&mut h, "two-recordings-timeline");
    // One undo takes it all away again.
    for _ in 0..2 {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
    }
    assert_eq!(timeline(&h).length(), 4_000_000);
    assert!(timeline(&h).sources.is_empty());
}

#[test]
fn a_recording_dropped_on_the_video_is_offered_as_tracks_or_in_the_media_bin() {
    let host = Host::with(&[(VIDEO, production()), (TAKE, take())]);
    let mut h = harness(host, VIDEO);
    {
        let ctx = egui::Context::default();
        let ed = h.state_mut();
        let mut v = ed.video.take().unwrap();
        v.add_recording_files(ed, &ctx, &[TAKE.to_string()], true);
        ed.video = Some(v);
    }
    until(&mut h, picking);
    assert!(h.query_by_label("Put It in the Media Bin").is_some(), "the media bin, as before");
    h.get_by_label("Put It in the Media Bin").click();
    until(&mut h, |ed| ed.video.as_ref().is_some_and(|v| !v.session.timeline.media.is_empty()));
    let tl = timeline(&h);
    assert_eq!(tl.media.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Take 2.sgvideo"]);
    assert!(tl.sources.is_empty() && tl.tracks.len() == 3, "not as tracks");
    // Dropped again: as tracks this time.
    {
        let ctx = egui::Context::default();
        let ed = h.state_mut();
        let mut v = ed.video.take().unwrap();
        v.add_recording_files(ed, &ctx, &[TAKE.to_string()], true);
        ed.video = Some(v);
    }
    until(&mut h, picking);
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert_eq!(timeline(&h).tracks.len(), 6);
    // Its own recording, or something that isn't a recording, isn't added.
    {
        let ctx = egui::Context::default();
        let ed = h.state_mut();
        let mut v = ed.video.take().unwrap();
        v.add_recording_files(ed, &ctx, &[VIDEO.to_string(), "C:/Pictures/Logo.png".to_string(), "C:/Captures/Gone.sgvideo".to_string()], false);
        assert!(!v.reading_recordings() && !v.picking());
        ed.video = Some(v);
    }
}

#[test]
fn record_more_asks_the_service_and_what_comes_back_is_added_to_the_video_that_asked() {
    let host = Host::with(&[(VIDEO, production()), (TAKE, take()), ("C:/Captures/Other.sgvideo", production())]);
    let mut h = harness(host.clone(), VIDEO);
    // The tool bar's Record More (the File menu's too).
    h.get_by_label("Record More").click();
    h.run_steps(2);
    assert_eq!(*host.record_more.lock().unwrap(), vec![VIDEO.to_string()]);
    h.get_by_label("File").click();
    h.run_steps(1);
    assert!(h.query_all_by_label("Record More").count() >= 2, "in the File menu too");
    h.key_press(egui::Key::Escape);
    h.run_steps(1);
    // Handed back for this video: added to it through the window, not opened instead.
    let ctx = egui::Context::default();
    h.state_mut().add_recordings_to(&ctx, "c:\\captures\\Production.sgvideo", &[TAKE.to_string()]);
    until(&mut h, picking);
    assert_eq!(h.state().video_path.as_deref(), Some(VIDEO), "still the video that asked");
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert_eq!(timeline(&h).length(), 6_000_000);
    // For a video that isn't open: it's opened first, then the recording added to it.
    h.state_mut().add_recordings_to(&ctx, "C:/Captures/Other.sgvideo", &[TAKE.to_string()]);
    until(&mut h, |ed| ed.video_path.as_deref() == Some("C:/Captures/Other.sgvideo") && picking(ed));
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert_eq!(timeline(&h).length(), 6_000_000);
    assert_eq!(timeline(&h).sources.list().len(), 1);
    // For a video that's gone: the recording opens on its own.
    h.state_mut().add_recordings_to(&ctx, "C:/Captures/Gone.sgvideo", &[TAKE.to_string()]);
    until(&mut h, |ed| ed.video_path.as_deref() == Some(TAKE));
    assert_eq!(h.state().video_path.as_deref(), Some(TAKE));
}

#[test]
fn record_mores_recording_follows_the_pointer_by_itself_over_its_own_stretch() {
    use screengrabcraft_media::layers::What;
    let more = "C:/Captures/Recording 2.sgvideo";
    let mut host = Host::with(&[(VIDEO, production()), (more, pointed(6)), (TAKE, pointed(6))]);
    host.auto_follow = true;
    let mut h = harness(host.clone(), VIDEO);
    let follows = |h: &Harness<'_, Editor>| -> Vec<u64> {
        timeline(h).layers.iter().flat_map(|l| &l.items).filter(|i| i.follow && matches!(i.what, What::Zoom)).map(|i| i.at).collect()
    };
    // Added from the File menu (the owner's own pick): left as it was.
    *host.answer.lock().unwrap() = Some(DialogResult::AddRecordings(vec![TAKE.to_string()]));
    until(&mut h, picking);
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert!(follows(&h).is_empty(), "a recording the owner adds isn't followed by itself");
    // Record More's, handed back: followed over its own stretch, after what's there.
    let ctx = egui::Context::default();
    h.state_mut().add_recordings_to(&ctx, VIDEO, &[more.to_string()]);
    until(&mut h, picking);
    h.get_by_label("Add").click();
    h.run_steps(3);
    let tl = timeline(&h);
    assert_eq!(tl.length(), 16_000_000);
    let at = follows(&h);
    assert!(!at.is_empty() && at.iter().all(|a| (10_000_000..16_000_000).contains(a)), "{at:?}");
    assert_eq!(h.state().video.as_ref().unwrap().session.undo_label(), Some("Follow the Pointer"), "one step to undo");
}

#[test]
fn a_new_recording_of_several_cameras_asks_which_sources_go_in_the_first_time_only() {
    let several = made_up(2, [40, 90, 200], 500, &["Webcam", "Desk camera"], &["Headset", "Desk microphone"]);
    let host = Host::with(&[(VIDEO, several)]);
    let mut h = harness(host.clone(), VIDEO);
    assert!(picking(h.state()), "asked the first time");
    assert!(h.query_by_label("Done").is_some() && h.query_by_label("Keep All").is_some());
    assert_eq!(rows(&h).len(), 5);
    assert!(rows(&h).iter().all(|(_, on)| *on), "all ticked");
    h.get_by_label("Camera: Desk camera").click();
    h.run_steps(1);
    h.get_by_label("Microphone: Headset").click();
    h.run_steps(1);
    h.get_by_label("Done").click();
    h.run_steps(3);
    let tl = timeline(&h);
    let muted: Vec<(StreamKind, bool)> = tl.tracks.iter().map(|t| (t.kind, t.muted)).collect();
    assert_eq!(muted.iter().filter(|(_, m)| *m).count(), 2, "{muted:?}");
    let desk = tl.tracks.iter().find(|t| t.stream == 2).unwrap();
    let headset = tl.tracks.iter().find(|t| t.stream == 10).unwrap();
    assert!(desk.muted && headset.muted && tl.tracks.iter().filter(|t| t.stream != 2 && t.stream != 10).all(|t| !t.muted));
    // Saved: opened again, it isn't asked again.
    h.state_mut().close_requested();
    let mut again = harness(host, VIDEO);
    assert!(!picking(again.state()), "only the first time");
    again.run_steps(1);
    assert_eq!(timeline(&again).tracks.iter().filter(|t| t.muted).count(), 2);
}

#[test]
fn a_recording_the_video_uses_that_isnt_found_is_black_and_silent_and_said() {
    // A video saved with another recording added, that recording since gone.
    let first = screengrabcraft_media::recording::Recording::open(Box::new(production())).unwrap();
    let other = Arc::new(screengrabcraft_media::recording::Recording::open(Box::new(take())).unwrap());
    let mut tl = Timeline::new(&first);
    tl.add_recording("Take 2.sgvideo", other, 4_000_000, None, &[]).unwrap();
    let mut bytes = production();
    bytes.extend(screengrabcraft_media::recording::edit_bytes(&tl).unwrap());
    let host = Host::with(&[(VIDEO, bytes.clone())]);
    let mut h = harness(host, VIDEO);
    h.run_steps(2);
    let v = h.state().video.as_ref().unwrap();
    assert_eq!(v.missing, vec!["Take 2".to_string()]);
    assert_eq!(v.session.timeline.tracks.len(), 6, "its tracks kept");
    assert!(h.query_all_by_label("Not found: Take 2 (black and silent)").next().is_some(), "said in the editor");
    assert_eq!(middle(&mut h, 5_000_000), Color::BLACK);
    let v = h.state().video.as_ref().unwrap();
    let sound = screengrabcraft_media::compose::mix(&v.rec, &v.session.timeline, 240_000, 4800);
    assert!(sound.iter().all(|s| s.abs() < 1e-6), "silent where it plays");
    // Put back where it was: it plays.
    let host = Host::with(&[(VIDEO, bytes), (TAKE, take())]);
    let mut h = harness(host, VIDEO);
    until(&mut h, |ed| ed.video.as_ref().is_some_and(|v| !v.reading_recordings()));
    assert!(h.state().video.as_ref().unwrap().missing.is_empty());
    let orange = middle(&mut h, 5_000_000);
    assert!(orange.r > 200 && orange.b < 60, "{orange:?}");
}

#[test]
fn the_window_picking_sources_keeps_long_device_names_inside_it() {
    let long = "Logitech BRIO 4K Stream Edition Webcam with Windows Hello IR Face Recognition and a very long name";
    let mic = "Headset Microphone (Jabra Evolve2 65 Bluetooth Hands-Free AG Audio) on the second USB hub";
    let several = made_up(1, [40, 90, 200], 500, &[long, "Desk camera"], &[mic, "Desk microphone"]);
    let host = Host::with(&[(VIDEO, several)]);
    let mut h = harness(host, VIDEO);
    assert!(picking(h.state()));
    h.run_steps(2);
    let spilled = picker_spills(&h);
    assert!(spilled.is_empty(), "{spilled:?}");
    // Keep All: nothing hidden, and it isn't asked again.
    h.get_by_label("Keep All").click();
    h.run_steps(2);
    assert!(!picking(h.state()));
    assert!(timeline(&h).tracks.iter().all(|t| !t.muted));
}

//! The capture service: the tray, the shortcuts, and every capture from the key press to the
//! saved file, the clipboard or the editor.
//!
//! The service's own (root) window is a one-pixel, see-through, click-through window that is
//! shown only while something is on screen (the capture overlay, the settings window, a
//! countdown, a notice), because eframe opens further windows only from a window that is shown.
//! Everything the owner sees is a window of its own.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::{ViewportBuilder, ViewportId, pos2, vec2};
use screengrabcraft_capture::{Frozen, Monitor};
use screengrabcraft_desktop::{clipboard, cloak, graphics, instance, launch, paths, store};
use screengrabcraft_model::{
    AfterCapture, CaptureMode, CapturePreset, IRect, ImageFormat, PresetArea, Raster, RecordArea, RecorderOptions, Settings,
};
use screengrabcraft_render::area::keep_inside;
use screengrabcraft_ui::overlay::{Action, AreaShape, Outcome, Overlay, OverlayMonitor, OverlayWindow, Purpose};

use crate::hotkeys::{Registered, Target};
use crate::record::{self, Recording};
use crate::tray::{Item, Tray};

pub const APP_ID: &str = "io.github.billsecond.screengrabcraft";

/// The smallest window the service makes, in points. On Wayland winit makes every window at
/// least 2 points wide and 1 high, and gives one that can't be resized its size as both its
/// smallest and its largest: any smaller, the smallest would be over the largest, which a desktop
/// may answer by ending the program ("Invalid min/max size"). The service's hidden 1-point window
/// did that, so it never started there.
pub const SMALLEST_WINDOW: egui::Vec2 = vec2(2.0, 2.0);

/// A size for a window that can't be resized: never under [`SMALLEST_WINDOW`] (nor not a number).
pub fn fixed_size(size: egui::Vec2) -> egui::Vec2 {
    size.max(SMALLEST_WINDOW)
}

/// Whether a Wayland desktop takes this window: winit asks for one that can't be resized to be no
/// smaller than its size and at least 2 by 1 points (rounded), and no larger than its size, and
/// the smallest mustn't be over the largest.
#[cfg(test)]
pub fn wayland_accepts(b: &ViewportBuilder) -> bool {
    let Some(size) = b.inner_size.filter(|_| b.resizable == Some(false)) else {
        return true;
    };
    let (w, h) = (size.x.round(), size.y.round());
    // Its smallest (its size, at least 2 by 1) no larger than its largest (its size).
    w.max(2.0) <= w && h.max(1.0) <= h
}
/// Whether the anchor window stays shown once shown (see `logic`).
const KEEP_ANCHOR: bool = cfg!(any(target_os = "windows", target_os = "macos"));
/// How long the editor is given to step aside before the screen is frozen: a frame to be cloaked
/// (at once, without Windows' animations), and one for the screen to show it gone.
const EDITOR_ASIDE: Duration = Duration::from_millis(100);
/// How long after the service starts the editor is readied (see `keep_editor_ready`).
const READY_FIRST: Duration = Duration::from_secs(10);
/// How often the service looks for the editor kept ready afterwards.
const READY_AGAIN: Duration = Duration::from_secs(300);
pub static ICON: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/io.github.billsecond.screengrabcraft.png");

/// Things that happen elsewhere and are handled on the window's thread.
pub enum Msg {
    TrayClick,
    TrayDoubleClick,
    Menu(tray_icon::menu::MenuId),
    Hotkey(u32),
    Frozen(CaptureMode, Result<Frozen, String>),
    Picture(Raster, String),
    Saved(Result<Done, String>),
    /// Grab Text's answer: the text read off the area, or why there is none.
    TextRead(Result<String, String>),
    /// A still from the camera, or why there is none.
    CameraStill(Result<Raster, String>),
    /// A recording a crash cut short, found when the service started: where it's kept.
    CutShort(PathBuf),
}

/// The window a capture was taken from: its program and its title.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub program: String,
    pub title: String,
}

/// What became of a finished capture.
pub struct Done {
    pub saved: Option<PathBuf>,
    pub copied: bool,
    /// Why it wasn't copied, when it was to be.
    pub not_copied: Option<String>,
    pub edited: bool,
    pub thumb: Option<Raster>,
}

pub struct OverlayRun {
    pub overlay: Overlay,
    pub mode: CaptureMode,
    pub monitors: Vec<Monitor>,
    /// Where the frozen pointer was (desktop units).
    pub pointer: Option<(i32, i32)>,
    /// The frames the overlay's windows have been drawn in (see [`overlay_builder`]).
    pub frames: u32,
    /// The windows are shown (on Windows, from the second frame).
    pub seen: bool,
    /// Kept until the windows have been drawn, so a crash in opening them switches to OpenGL.
    pub opening: graphics::Opening,
    /// Each window's title as the overlay shows it, and the program it belongs to (the captures'
    /// library notes where a capture was taken from).
    pub programs: Vec<(String, String)>,
}

pub struct Countdown {
    pub mode: CaptureMode,
    pub until: Instant,
    /// The monitor the number is shown on (desktop units and scale).
    pub on: Option<(IRect, f32)>,
}

/// The countdown before a recording starts: what to start, when, and the area it's shown over
/// (desktop units, and its monitor's scale).
pub struct RecordCountdown {
    again: Again,
    pub until: Instant,
    pub on: Option<(IRect, f32)>,
}

/// After a recording's countdown, its window is given this long to leave the screen before the
/// recording starts, so it isn't in it.
const RECORD_GAP: Duration = Duration::from_millis(300);

/// Whether a recording counts down `secs` first: a GIF or a video does (a scrolling capture
/// doesn't), when there are seconds to count.
fn counts_down(again: &Again, secs: u32) -> bool {
    secs > 0 && !matches!(again, Again::Area { kind: record::Kind::Scrolling, .. })
}

/// A still from camera `index` (else the first camera), as a picture.
fn camera_picture(index: Option<u32>) -> Result<Raster, String> {
    let cams = screengrabcraft_capture::camera::cameras();
    let i = match index {
        Some(i) if cams.iter().any(|(n, _)| *n == i) => i,
        _ => cams.first().map(|(n, _)| *n).ok_or("no camera was found")?,
    };
    let f = screengrabcraft_capture::camera::take_still(i)?;
    screengrabcraft_render::decode(&f.jpeg)
        .or_else(|_| screengrabcraft_render::decode(&screengrabcraft_capture::camera::with_huffman_tables(&f.jpeg)))
        .map_err(|e| e.to_string())
}

pub struct Notice {
    pub text: String,
    pub detail: String,
    pub path: Option<PathBuf>,
    pub until: Instant,
    pub thumb: Option<Raster>,
    pub texture: Option<egui::TextureHandle>,
    pub error: bool,
}

/// How a recording was started, to start it the same way again.
#[derive(Clone, Debug, PartialEq)]
enum Again {
    /// A GIF or a scrolling capture of part of a monitor.
    Area { kind: record::Kind, monitor: u32, area: IRect, desktop: IRect },
    /// A video (Record Video or Video Production).
    Video { mode: CaptureMode, screen: record::Screen, desktop: IRect },
}

pub struct Service {
    pub settings: Settings,
    pub keys: Registered,
    pub tray: Option<Tray>,
    pub guard: instance::Guard,
    pub tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub ctx: egui::Context,
    pub home: Option<crate::home::Home>,
    /// Video Production's window, while it's open.
    pub recorder: Option<crate::recorder::Recorder>,
    /// Record was pressed in the Recorder: the recording starts at this moment, once the
    /// Recorder (and the editor, if it steps aside) has left the screen. True once the editor has
    /// been asked aside.
    production_at: Option<(Instant, bool)>,
    /// The capture preset the capture going on was started from: its area, and what happens to
    /// the picture.
    pub preset: Option<CapturePreset>,
    pub overlay: Option<OverlayRun>,
    pub countdown: Option<Countdown>,
    /// A countdown just ended: the capture starts once its window has gone.
    pub after_countdown: Option<(CaptureMode, Instant)>,
    /// The countdown before a recording starts.
    pub record_countdown: Option<RecordCountdown>,
    /// A still is being taken from the camera.
    camera_busy: bool,
    pub freezing: Option<CaptureMode>,
    /// A worker is on a picture: repeating the last area, or keeping a capture.
    keeping: bool,
    /// The capture being kept was taken while recording: it is saved, and opened in the editor
    /// only once the recording is over (nothing comes up over the screen being recorded).
    keeping_held: bool,
    /// Captures taken while recording, to open in the editor once it's over.
    held: Vec<PathBuf>,
    /// A picture chosen in the overlay, kept on the next frame, once the overlay (the frozen
    /// screen) has gone: copying it to the clipboard takes a moment, and the screen shouldn't
    /// stay frozen meanwhile.
    chosen: Option<(Raster, String, Action, Option<Window>)>,
    /// The capture as a document with the pointer as an annotation of its own (it is drawn into the
    /// picture too), kept as the capture's side file so the editor can move or delete it.
    pointer_doc: Option<screengrabcraft_model::Document>,
    /// When the capture now under way was asked for, for the log's timings.
    asked: Option<Instant>,
    /// Whether an editor is to be kept ready out of sight (the setting, on Windows), as last seen.
    ready_wanted: bool,
    /// When to see that one is (soon after the service starts, then now and then).
    ready_at: Option<Instant>,
    /// The editor has been asked out of the picture, and not yet back.
    editor_aside: bool,
    /// Record More: the video (its file) the Video Production recording next started is for; when
    /// it ends, it's handed to the video editor to be added to that video.
    add_to: Option<String>,
    pub notice: Option<Notice>,
    pub recording: Option<Recording>,
    /// How the recording going on was started, to start it the same way again (Restart).
    again: Option<Again>,
    /// A recording thrown away for Restart: the new one starts once it has let go of its devices.
    restarting: Option<(Recording, Again)>,
    /// The recording's controls are put away in the tray (Minimize, or no room off the area).
    pub controls_hidden: bool,
    /// The owner is drawing on the screen over the area being recorded.
    pub drawing: bool,
    /// The drawing window's picture of the latest frame, and that frame's number.
    pub draw_texture: Option<(u64, egui::TextureHandle)>,
    /// Where the owner dragged the recording's controls to (its window's place, in points).
    pub controls_at: Option<egui::Pos2>,
    /// The controls being dragged: where on them the pointer took hold (pixels).
    pub controls_drag: Option<(f32, f32)>,
    /// The winit monitors, for placing the overlay on each: position, size and name.
    pub screens: Vec<((i32, i32), (u32, u32), String)>,
    root_shown: bool,
    /// The frames the outline round an area being recorded has been drawn in (see `popups::recording_frame`).
    pub frame_frames: u32,
    pub quit: bool,
    /// The update check, and an update waiting (`crate::update`).
    pub updates: crate::update::Updates,
    /// Captions of Video Production recordings being made, one at a time, never while recording.
    pub captions: crate::captions::Captioner,
    /// Captures on a timer and at a set time (`crate::timed`).
    pub timed: crate::timed::Timed,
    /// Step capture and its guide window (`crate::steps`).
    pub steps: crate::steps::Steps,
}

impl Service {
    pub fn new(ctx: egui::Context, guard: instance::Guard, settings: Settings) -> Service {
        let (tx, rx) = channel();
        let mut keys = Registered::new();
        keys.apply(&settings.hotkeys, &settings.presets);
        let tray = Tray::new(&settings, &keys);
        // The tray, the menu and the shortcuts are answered here, and wake the window's loop.
        let (t, c) = (tx.clone(), ctx.clone());
        tray_icon::TrayIconEvent::set_event_handler(Some(move |e: tray_icon::TrayIconEvent| {
            let msg = match e {
                tray_icon::TrayIconEvent::Click { button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. } => {
                    Some(Msg::TrayClick)
                }
                tray_icon::TrayIconEvent::DoubleClick { button: tray_icon::MouseButton::Left, .. } => Some(Msg::TrayDoubleClick),
                _ => None,
            };
            if let Some(m) = msg {
                let _ = t.send(m);
                c.request_repaint();
            }
        }));
        let (t, c) = (tx.clone(), ctx.clone());
        tray_icon::menu::MenuEvent::set_event_handler(Some(move |e: tray_icon::menu::MenuEvent| {
            let _ = t.send(Msg::Menu(e.id));
            c.request_repaint();
        }));
        let (t, c) = (tx.clone(), ctx.clone());
        global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(move |e: global_hotkey::GlobalHotKeyEvent| {
            if e.state == global_hotkey::HotKeyState::Pressed {
                let _ = t.send(Msg::Hotkey(e.id));
                c.request_repaint();
            }
        }));
        let wake = ctx.clone();
        guard.set_waker(Box::new(move || wake.request_repaint()));
        // A service that went down during a capture left the editor hidden.
        editor_back();
        // A recording it was making when it went down is kept, and the owner told.
        let (t, c, captures) = (tx.clone(), ctx.clone(), paths::captures_dir(&settings));
        let _ = std::thread::Builder::new().name("cut short".into()).spawn(move || {
            if let Some(p) = record::cut_short(&captures) {
                let _ = t.send(Msg::CutShort(p));
                c.request_repaint();
            }
        });
        Service {
            settings,
            keys,
            tray: Some(tray),
            guard,
            tx,
            rx,
            ctx,
            home: None,
            recorder: None,
            production_at: None,
            preset: None,
            overlay: None,
            countdown: None,
            after_countdown: None,
            record_countdown: None,
            camera_busy: false,
            freezing: None,
            keeping: false,
            keeping_held: false,
            held: Vec::new(),
            chosen: None,
            pointer_doc: None,
            asked: None,
            ready_wanted: false,
            ready_at: None,
            editor_aside: false,
            add_to: None,
            notice: None,
            recording: None,
            again: None,
            restarting: None,
            controls_hidden: false,
            drawing: false,
            draw_texture: None,
            controls_at: None,
            controls_drag: None,
            screens: Vec::new(),
            root_shown: false,
            frame_frames: 0,
            quit: false,
            updates: crate::update::Updates::new(),
            captions: crate::captions::Captioner::default(),
            timed: crate::timed::Timed::default(),
            steps: crate::steps::Steps::default(),
        }
    }

    /// Whether a capture or a recording is under way, from its countdown to the kept file.
    pub fn capturing(&self) -> bool {
        self.overlay.is_some()
            || self.freezing.is_some()
            || self.countdown.is_some()
            || self.after_countdown.is_some()
            || self.record_countdown.is_some()
            || self.camera_busy
            || self.production_at.is_some()
            || self.recording.is_some()
            || self.restarting.is_some()
            || self.keeping
            || self.chosen.is_some()
    }

    /// Saves the settings and puts them to work (shortcuts, the tray menu's labels).
    pub fn apply_settings(&mut self) {
        self.settings = self.settings.clone().clamped();
        store::save_settings(&self.settings);
        self.keys.apply(&self.settings.hotkeys, &self.settings.presets);
        if let Some(t) = &mut self.tray {
            t.rebuild(&self.settings, &self.keys);
        }
    }

    pub fn open_home(&mut self) {
        if self.home.is_none() {
            self.home = Some(crate::home::Home::default());
        }
        if let Some(h) = &mut self.home {
            h.focus = true;
        }
    }

    /// Opens Video Production's Recorder, or brings it to the front.
    pub fn open_recorder(&mut self) {
        match &mut self.recorder {
            Some(r) => {
                r.hidden = false;
                r.focus = true;
            }
            None => self.recorder = Some(crate::recorder::Recorder::open()),
        }
    }

    /// The Recorder's Record: the service's windows go, then the recording starts (see
    /// [`Service::begin_production`]).
    pub fn record_production(&mut self) {
        self.recorder = None;
        self.home = None;
        self.notice = None;
        self.updates.close_notice();
        self.production_at = Some((Instant::now() + Duration::from_millis(300), false));
    }

    /// Starts a Video Production recording as the Recorder's choices say: the overlay first for an
    /// area chosen on the screen, else the recording at once. `aside` is true once the editor has
    /// been asked out of the picture.
    /// The countdown before a recording was cancelled: nothing is recorded (Video Production goes
    /// back to its Recorder).
    pub fn cancel_record_countdown(&mut self) {
        let Some(c) = self.record_countdown.take() else { return };
        if matches!(c.again, Again::Video { mode: CaptureMode::Production, .. }) {
            self.open_recorder();
        }
    }

    fn begin_production(&mut self, aside: bool) {
        if self.overlay.is_some()
            || self.freezing.is_some()
            || self.countdown.is_some()
            || self.after_countdown.is_some()
            || self.record_countdown.is_some()
            || self.keeping
        {
            return;
        }
        if self.recording.is_some() {
            self.notify("A recording is running", "Stop it first (the tray icon, or its shortcut).", None, None, true);
            return;
        }
        let r = self.settings.recorder.clone();
        if r.screen && screengrabcraft_capture::permission() == screengrabcraft_capture::Permission::Denied {
            screengrabcraft_capture::request_permission();
            self.notify(
                "ScreenGrabCraft may not record the screen yet",
                "Allow it in System Settings › Privacy & Security › Screen & System Audio Recording, then record again.",
                None,
                None,
                true,
            );
            return;
        }
        if r.screen && r.area.chosen_on_screen() {
            // The overlay takes the editor aside itself.
            self.freeze(CaptureMode::Production);
            return;
        }
        if r.screen && !aside && self.editor_goes_aside() {
            let _ = std::thread::Builder::new().name("editor".into()).spawn(|| launch::tell_editor(launch::EDITOR_HIDE));
            self.production_at = Some((Instant::now() + EDITOR_ASIDE + Duration::from_millis(50), true));
            return;
        }
        let monitors = screengrabcraft_capture::monitors().unwrap_or_default();
        match record::production_screen(&r, &monitors, None) {
            Ok((screen, place)) => self.begin_recording(Again::Video { mode: CaptureMode::Production, screen, desktop: place }),
            Err(e) => self.notify("The recording could not start", e, None, None, true),
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, detail: impl Into<String>, path: Option<PathBuf>, thumb: Option<Raster>, error: bool) {
        let secs = if error { 8 } else { 5 };
        self.notice = Some(Notice {
            text: text.into(),
            detail: detail.into(),
            path,
            until: Instant::now() + Duration::from_secs(secs),
            thumb,
            texture: None,
            error,
        });
    }

    // ---- what arrives ----

    /// The arguments this start itself was given (the same as a hand-over).
    pub fn guard_args(&mut self, args: &[String]) {
        self.handle_args(args);
    }

    /// Arguments handed over by a later start (`--capture region`, `--settings`…).
    fn handle_args(&mut self, args: &[String]) {
        let mut it = args.iter();
        let mut acted = false;
        // Record More: the video editor wants the recording for a video of its.
        let add_to = launch::add_to_of(args).filter(|p| p.to_ascii_lowercase().ends_with(".sgvideo"));
        while let Some(a) = it.next() {
            match a.as_str() {
                launch::ADD_TO => {
                    // (Its video is read above; it goes with the capture asked for.)
                    let _ = it.next();
                }
                "--capture" => {
                    acted = true;
                    let what = it.next().map(String::as_str).unwrap_or_default();
                    match (what.get(..7).filter(|p| p.eq_ignore_ascii_case("preset:")), CaptureMode::from_arg(what)) {
                        (Some(_), _) => self.run_preset_named(what.get(7..).unwrap_or_default()),
                        (None, Some(CaptureMode::Production)) if add_to.is_some() => {
                            self.start(CaptureMode::Production, 0);
                            // Kept only if the Recorder came up for it (not refused while recording).
                            if self.recorder.is_some() && self.recording.is_none() {
                                self.add_to = add_to.clone();
                                log::info!("record more: the recording is for a video being edited");
                            }
                        }
                        (None, Some(m)) => self.start(m, 0),
                        (None, None) => self.notify(
                            "Unknown capture",
                            "Use region, window, screen, all, repeat, scrolling, gif, or preset:<its name>.",
                            None,
                            None,
                            true,
                        ),
                    }
                }
                "--preset" => {
                    acted = true;
                    self.run_preset_named(it.next().map(String::as_str).unwrap_or_default());
                }
                "--delay" => {
                    acted = true;
                    let secs = it.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(self.settings.delay_secs);
                    self.start(CaptureMode::Region, secs.min(60));
                }
                "--settings" => {
                    acted = true;
                    self.open_home();
                }
                "--check-updates" => {
                    acted = true;
                    crate::update::ask_from_tray(self);
                }
                "--guide" => {
                    acted = true;
                    match it.next() {
                        Some(p) => crate::steps::open(self, std::path::Path::new(p)),
                        None => log::warn!("--guide names no guide"),
                    }
                }
                "--quit" => {
                    acted = true;
                    self.quit = true;
                }
                launch::ASK_CAPTIONS | launch::ASK_CAPTIONS_AGAIN => {
                    acted = true;
                    let again = a == launch::ASK_CAPTIONS_AGAIN;
                    match it.next().and_then(|p| crate::captions::wanted(p)) {
                        Some(p) => self.captions.push(p, again),
                        None => log::warn!("captions were asked for something that isn't a recording, a sound file or a video"),
                    }
                }
                "--noop" | "--tray" | "--background" => acted = true,
                _ => {}
            }
        }
        // Started again with nothing to do: the owner wants to see it.
        if !acted {
            self.open_home();
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::TrayClick => {
                if self.recording.is_some() || self.restarting.is_some() {
                    // On Windows and macOS the click opens the recording's menu; where it can't
                    // (Linux, the BSDs) it brings the controls back.
                    if !cfg!(any(target_os = "windows", target_os = "macos")) {
                        self.controls_hidden = false;
                    }
                } else if self.recorder.as_ref().is_some_and(|r| r.hidden) {
                    // The Recorder put away in the tray comes back.
                    self.open_recorder();
                } else {
                    self.start(CaptureMode::Region, 0);
                }
            }
            Msg::TrayDoubleClick => self.open_home(),
            Msg::Menu(id) => {
                let item = self.tray.as_ref().and_then(|t| t.item(&id));
                match item {
                    Some(Item::Capture(m)) => self.start(m, 0),
                    Some(Item::Delayed(s)) => self.start(CaptureMode::Region, s),
                    Some(Item::Preset(i)) => self.run_preset(i),
                    Some(Item::StopRecording) => self.stop_recording(false),
                    Some(Item::PauseRecording) => self.toggle_pause(),
                    Some(Item::RestartRecording) => self.restart_recording(),
                    Some(Item::ToggleControls) => self.controls_hidden = !self.controls_hidden,
                    Some(Item::ToggleBorder) => self.toggle_border(),
                    Some(Item::ToggleDrawing) => self.toggle_drawing(),
                    Some(Item::ToggleCameraFull) => self.toggle_camera_full(),
                    Some(Item::DiscardRecording) => self.stop_recording(true),
                    Some(Item::TimedCaptures) => self.open_home(),
                    Some(Item::StopTimed) => crate::timed::stop(self),
                    Some(Item::RecordSteps) => crate::steps::start(self),
                    Some(Item::StopSteps) => crate::steps::stop(self, true),
                    Some(Item::Editor) => {
                        if let Err(e) = launch::open_editor(&[]) {
                            self.notify("The editor could not be started", e, None, None, true);
                        }
                    }
                    Some(Item::VideoEditor) => {
                        if let Err(e) = launch::open_video_editor(&[]) {
                            self.notify("The video editor could not be started", e, None, None, true);
                        }
                    }
                    Some(Item::Folder) => {
                        let d = paths::captures_dir(&self.settings);
                        let _ = std::fs::create_dir_all(&d);
                        let _ = launch::reveal(&d);
                    }
                    Some(Item::Settings) => self.open_home(),
                    Some(Item::CheckUpdates) => crate::update::ask_from_tray(self),
                    Some(Item::InstallUpdate) => crate::update::install_now(self),
                    Some(Item::Quit) => self.quit = true,
                    None => {}
                }
            }
            Msg::Hotkey(id) => match self.keys.target(log_press(&self.keys, id)) {
                Some(Target::Pause) => self.toggle_pause(),
                Some(Target::Stop) => self.stop_recording(false),
                Some(Target::Draw) => self.toggle_drawing(),
                Some(Target::CameraFull) => self.toggle_camera_full(),
                Some(Target::Capture(CaptureMode::Gif)) if self.recording.is_some() => self.stop_recording(false),
                Some(Target::Capture(CaptureMode::Scrolling | CaptureMode::Video | CaptureMode::Production)) if self.recording.is_some() => {
                    self.stop_recording(false)
                }
                Some(Target::Capture(m)) => self.start(m, 0),
                Some(Target::Preset(i)) => self.run_preset(i),
                Some(Target::Editor) => {
                    let _ = launch::open_editor(&[]);
                }
                None => {}
            },
            Msg::Frozen(mode, result) => {
                self.freezing = None;
                match result {
                    Ok(frozen) => self.frozen(mode, frozen),
                    Err(e) => self.notify("The screen could not be captured", e, None, None, true),
                }
            }
            Msg::Picture(pic, source) => self.finish(pic, &source, Action::Default),
            Msg::CutShort(p) => {
                log::info!("a recording cut short is kept: {}", file_name(&p));
                let name = file_name(&p);
                self.notify("A recording was cut short: what it got is kept", name, Some(p), None, false);
            }
            Msg::CameraStill(result) => {
                self.camera_busy = false;
                match result {
                    Ok(pic) => self.finish(pic, "Camera", Action::Default),
                    Err(e) => self.notify("No picture came from the camera", e, None, None, true),
                }
            }
            Msg::TextRead(result) => self.text_read(result),
            Msg::Saved(result) => {
                self.keeping = false;
                match result {
                    // The picture brings the editor back (and a notice says if it wasn't copied).
                    Ok(done) if done.edited => {
                        self.keeping_held = false;
                        self.editor_aside = false;
                        if let Some((text, error)) = kept_notice(&done) {
                            let detail = format!("{}. Copy it from the editor.", done.not_copied.unwrap_or_default());
                            self.notify(text, detail, None, None, error);
                        }
                    }
                    Ok(done) => {
                        // Taken while recording: it opens in the editor once the recording is over.
                        let held = std::mem::take(&mut self.keeping_held);
                        if held && let Some(p) = &done.saved {
                            self.held.push(p.clone());
                        }
                        let (text, error) = kept_notice(&done).unwrap_or(("Captured", false));
                        let mut detail = done.saved.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        if let Some(e) = &done.not_copied {
                            detail = if detail.is_empty() { e.clone() } else { format!("{e} \u{2014} {detail}") };
                        }
                        if held {
                            detail = format!("{detail} \u{2014} it opens in the editor when the recording stops");
                        }
                        self.notify(text, detail, done.saved.clone(), done.thumb, error);
                    }
                    Err(e) => {
                        self.keeping_held = false;
                        self.notify("The capture could not be kept", e, None, None, true);
                    }
                }
            }
        }
    }

    // ---- capturing ----

    /// Starts a capture of `mode`, after `delay` seconds.
    pub fn start(&mut self, mode: CaptureMode, delay: u32) {
        self.start_with(mode, delay, None);
    }

    /// Starts the capture preset at `i` in the settings' list (its delay counted down first).
    pub fn run_preset(&mut self, i: usize) {
        let Some(p) = self.settings.presets.get(i).cloned() else { return };
        log::info!("capture preset {} ({})", i + 1, p.area.describe());
        self.start_with(p.area.mode(), p.delay_secs, Some(p));
    }

    /// Starts the preset a script names (`--preset <name>`, `--capture preset:<name>`): by its name
    /// or its number in the list. One that isn't there is said.
    pub fn run_preset_named(&mut self, name: &str) {
        match screengrabcraft_model::settings::preset_named(&self.settings.presets, name) {
            Some(i) => self.run_preset(i),
            None => {
                let name: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
                log::warn!("no capture preset is called {name:?}");
                self.notify(
                    "No such capture preset",
                    format!("None is called “{name}”. Presets are named in Settings › Capture presets (or give its number)."),
                    None,
                    None,
                    true,
                );
            }
        }
    }

    /// The same from the service's own window, which goes first so it isn't in the picture.
    pub fn run_preset_soon(&mut self, i: usize) {
        let Some(p) = self.settings.presets.get(i).cloned() else { return };
        if p.delay_secs > 0 {
            self.start_with(p.area.mode(), p.delay_secs, Some(p));
        } else {
            self.after_countdown = Some((p.area.mode(), Instant::now() + Duration::from_millis(300)));
            self.preset = Some(p);
        }
    }

    /// Starts a capture of `mode` after `delay` seconds, from `preset` if it's one.
    fn start_with(&mut self, mode: CaptureMode, delay: u32, preset: Option<CapturePreset>) {
        if self.overlay.is_some()
            || self.freezing.is_some()
            || self.countdown.is_some()
            || self.after_countdown.is_some()
            || self.chosen.is_some()
            || self.record_countdown.is_some()
        {
            return;
        }
        // While recording, still pictures can be taken (the recording goes on); not another recording.
        if (self.recording.is_some() || self.restarting.is_some()) && !mode.is_still() {
            self.notify(
                "A recording is running",
                "Stop it first (the tray icon, or its shortcut). Pictures can be taken meanwhile.",
                None,
                None,
                true,
            );
            return;
        }
        // Another recording asked for: not Record More's (that one is set again after this).
        if !mode.is_still() {
            self.add_to = None;
        }
        self.preset = preset;
        // Video Production starts at its Recorder, where the area and the inputs are chosen.
        if mode == CaptureMode::Production {
            self.open_recorder();
            return;
        }
        // A still from the camera: no screen to choose from (after a wait, if one was asked for).
        if mode == CaptureMode::Camera && delay == 0 {
            self.camera_still();
            return;
        }
        if screengrabcraft_capture::permission() == screengrabcraft_capture::Permission::Denied {
            screengrabcraft_capture::request_permission();
            self.notify(
                "ScreenGrabCraft may not record the screen yet",
                "Allow it in System Settings › Privacy & Security › Screen & System Audio Recording, then capture again.",
                None,
                None,
                true,
            );
            return;
        }
        if mode == CaptureMode::Repeat {
            match self.settings.last_region {
                Some(r) => self.repeat(r),
                None => {
                    let preset = self.preset.take();
                    self.start_with(CaptureMode::Region, delay, preset);
                }
            }
            return;
        }
        if delay > 0 {
            let on = screengrabcraft_capture::monitors().ok().and_then(|ms| {
                let p = screengrabcraft_capture::pointer();
                ms.iter().find(|m| p.is_some_and(|(x, y)| m.rect.contains(i64::from(x), i64::from(y)))).or(ms.first()).map(|m| (m.rect, m.scale))
            });
            self.countdown = Some(Countdown { mode, until: Instant::now() + Duration::from_secs(u64::from(delay)), on });
            return;
        }
        // The service's own windows go first, so they aren't in the picture.
        if self.home.is_some() || self.recorder.is_some() || self.notice.is_some() || self.updates.notice_up() {
            self.home = None;
            self.recorder = None;
            self.notice = None;
            self.updates.close_notice();
            self.after_countdown = Some((mode, Instant::now() + Duration::from_millis(300)));
            return;
        }
        self.freeze(mode);
    }

    /// Whether a capture starting now is to take the editor out of the picture first.
    fn editor_goes_aside(&mut self) -> bool {
        self.editor_aside = self.settings.hide_editor;
        self.editor_aside
    }

    fn freeze(&mut self, mode: CaptureMode) {
        self.freezing = Some(mode);
        let asked = Instant::now();
        self.asked = Some(asked);
        let hide = self.editor_goes_aside();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("freeze".into()).spawn(move || {
            if step_aside(hide) {
                log::info!("capture: the editor stepped aside in {} ms", asked.elapsed().as_millis());
            }
            let r = screengrabcraft_capture::freeze().map_err(|e| e.to_string());
            let _ = tx.send(Msg::Frozen(mode, r));
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.freezing = None;
            self.notify("The screen could not be captured", e.to_string(), None, None, true);
        }
    }

    fn repeat(&mut self, desktop: IRect) {
        self.keeping = true;
        let hide = self.editor_goes_aside();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("repeat".into()).spawn(move || {
            step_aside(hide);
            let result = (|| -> Result<Raster, String> {
                let monitors = screengrabcraft_capture::monitors().map_err(|e| e.to_string())?;
                let cx = i64::from(desktop.x) + i64::from(desktop.w / 2);
                let cy = i64::from(desktop.y) + i64::from(desktop.h / 2);
                let m = monitors.iter().find(|m| m.rect.contains(cx, cy)).ok_or("the last area is on no monitor now")?;
                let (info, pic) = screengrabcraft_capture::grab_monitor(m.id).map_err(|e| e.to_string())?;
                let px = info.to_pixels(desktop, pic.width(), pic.height()).ok_or("the last area is on no monitor now")?;
                pic.crop(px.x.max(0) as u32, px.y.max(0) as u32, px.w, px.h).ok_or_else(|| "the area is empty".to_string())
            })();
            match result {
                Ok(pic) => {
                    let _ = tx.send(Msg::Picture(pic, "Repeat".to_string()));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Saved(Err(e)));
                }
            }
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.keeping = false;
            self.notify("The screen could not be captured", e.to_string(), None, None, true);
        }
    }

    /// The screen is frozen: show the overlay, or keep a whole screen at once.
    fn frozen(&mut self, mode: CaptureMode, frozen: Frozen) {
        match mode {
            CaptureMode::Screen => {
                let Some((m, pic)) = frozen.current_monitor() else { return };
                let pic = self.with_pointer(pic, m, (pic.width(), pic.height()), (0, 0), frozen.pointer);
                self.settings.last_region = Some(m.rect);
                store::save_settings(&self.settings);
                self.finish(pic, &m.name, Action::Default);
            }
            CaptureMode::AllScreens => {
                let desktop = frozen.desktop();
                let pic = if frozen.monitors.len() == 1 {
                    frozen.monitors.first().map(|(m, p)| self.with_pointer(p, m, (p.width(), p.height()), (0, 0), frozen.pointer))
                } else {
                    frozen.crop(desktop)
                };
                match pic {
                    Some(p) => self.finish(p, "All screens", Action::Default),
                    None => self.notify("The screens could not be put together", "", None, None, true),
                }
            }
            _ => {
                // A preset's area of a set size.
                let fixed = match self.preset.as_ref().map(|p| p.area) {
                    Some(PresetArea::Fixed { w, h }) => Some((w, h)),
                    _ => None,
                };
                let purpose = match mode {
                    CaptureMode::Window => Purpose::Window,
                    CaptureMode::Gif => Purpose::Gif,
                    CaptureMode::Scrolling => Purpose::Scrolling,
                    CaptureMode::Video => Purpose::Video,
                    CaptureMode::Production => production_purpose(&self.settings.recorder),
                    CaptureMode::Freehand => Purpose::Freehand,
                    _ => fixed.map_or(Purpose::Picture, |(w, h)| Purpose::PictureFixed(w, h)),
                };
                let monitors: Vec<Monitor> = frozen.monitors.iter().map(|(m, _)| m.clone()).collect();
                let pointer = frozen.pointer;
                let om = frozen.monitors.into_iter().map(|(m, picture)| OverlayMonitor { rect: m.rect, picture, name: m.name }).collect();
                let programs = frozen.windows.iter().map(|w| (shown_title(w), w.app.clone())).collect();
                let ow = frozen.windows.into_iter().map(|w| OverlayWindow { rect: w.rect, title: shown_title(&w) }).collect();
                let mut overlay = Overlay::new(om, ow, purpose);
                let after = &self.after();
                // Grab Text reads the area at once: there is nothing to choose on a bar.
                overlay.preview = after.show_bar && mode != CaptureMode::Text;
                if mode == CaptureMode::Adjust {
                    // The area stays to be adjusted, starting from the last one.
                    overlay.preview = true;
                    if let Some(last) = self.settings.last_region {
                        overlay.preselect_desktop(last);
                    }
                }
                overlay.enter = enter_button(after);
                overlay.magnifier = self.settings.magnifier;
                overlay.crosshair = self.settings.crosshair;
                // A scrolling capture's bar asks which way the page goes.
                if mode == CaptureMode::Scrolling {
                    overlay.scroll_direction = Some(self.settings.scroll_direction);
                }
                // A preset's shape: every area dragged out is held to it.
                if let Some(PresetArea::Shape { w, h }) = self.preset.as_ref().map(|p| p.area) {
                    overlay.shape = Some((w, h));
                }
                let opening = graphics::Opening::start();
                self.overlay = Some(OverlayRun { overlay, mode, monitors, pointer, frames: 0, seen: false, opening, programs });
            }
        }
    }

    /// The mouse pointer drawn into a capture of (part of) a monitor, when the settings ask for
    /// it. `pic` is cut from the monitor's picture (`full` its size) at `origin`.
    fn with_pointer(&mut self, pic: &Raster, m: &Monitor, full: (u32, u32), origin: (u32, u32), pointer: Option<(i32, i32)>) -> Raster {
        self.pointer_doc = None;
        let (Some((x, y)), true) = (pointer, self.settings.include_cursor) else { return pic.clone() };
        if !m.rect.contains(i64::from(x), i64::from(y)) {
            return pic.clone();
        }
        let rx = full.0 as f32 / m.rect.w.max(1) as f32;
        let ry = full.1 as f32 / m.rect.h.max(1) as f32;
        let px = (x - m.rect.x) as f32 * rx - origin.0 as f32;
        let py = (y - m.rect.y) as f32 * ry - origin.1 as f32;
        // Pointers grow with the display's scale (on a Retina display the picture's own pixels say so).
        let size = if rx > 1.01 { rx } else { m.scale.max(1.0) };
        self.pointer_doc = screengrabcraft_render::pointer::as_document(pic, px, py, size);
        screengrabcraft_render::pointer::draw(pic, px, py, size).unwrap_or_else(|| pic.clone())
    }

    /// The overlay has an answer.
    fn overlay_done(&mut self) {
        let Some(mut run) = self.overlay.take() else { return };
        run.opening.opened();
        let Outcome::Chosen { monitor, area, desktop, action, title, shape } = run.overlay.outcome().clone() else {
            self.preset = None;
            // Choosing the area for Video Production was cancelled: back to the Recorder, as it was.
            if run.mode == CaptureMode::Production {
                self.open_recorder();
            }
            return;
        };
        let Some(m) = run.monitors.get(monitor).cloned() else { return };
        match run.mode {
            CaptureMode::Gif | CaptureMode::Scrolling => {
                // The way chosen on the bar is kept for the next time (and Restart).
                if let Some(way) = run.overlay.scroll_direction
                    && way != self.settings.scroll_direction
                {
                    self.settings.scroll_direction = way;
                    store::save_settings(&self.settings);
                }
                let kind = if run.mode == CaptureMode::Gif { record::Kind::Gif } else { record::Kind::Scrolling };
                self.begin_recording(Again::Area { kind, monitor: m.id, area, desktop });
            }
            CaptureMode::Video | CaptureMode::Production => {
                self.begin_recording(Again::Video { mode: run.mode, screen: record::Screen::Part { monitor: m.id, area }, desktop });
            }
            _ => {
                let Some(mon) = run.overlay.monitors.get(monitor) else { return };
                let origin = (area.x.max(0) as u32, area.y.max(0) as u32);
                let Some(pic) = mon.picture.crop(origin.0, origin.1, area.w, area.h) else { return };
                if run.mode == CaptureMode::Text {
                    self.settings.last_region = Some(desktop);
                    store::save_settings(&self.settings);
                    self.read_text(pic);
                    return;
                }
                let pic = self.with_pointer(&pic, &m, (mon.picture.width(), mon.picture.height()), origin, run.pointer);
                // Several areas, or a freehand one: what's outside them is see-through. The last
                // area (for Repeat and Adjust First) stays a box, so it's left as it was.
                let (pic, source) = match &shape {
                    Some(s) => {
                        (keep_inside(&pic, &s.moved(-area.x, -area.y)), if matches!(s, AreaShape::Freehand(_)) { "Freehand" } else { "Areas" })
                    }
                    None => {
                        self.settings.last_region = Some(desktop);
                        store::save_settings(&self.settings);
                        (pic, "Region")
                    }
                };
                // A window clicked: the program it belongs to, for the captures' library.
                let window = title
                    .as_ref()
                    .and_then(|t| run.programs.iter().find(|(shown, _)| shown == t))
                    .map(|(shown, app)| Window { program: app.clone(), title: shown.clone() });
                // Kept on the next frame, when the frozen screen has gone.
                self.chosen = Some((pic, title.unwrap_or_else(|| source.to_string()), action, window));
                self.ctx.request_repaint();
            }
        }
    }

    /// Grab Text: reads the text off the area on a worker thread (the system's own reader, on
    /// this computer); [`App::text_read`] copies it.
    fn read_text(&mut self, pic: Raster) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("grab-text".into()).spawn(move || {
            let read = std::panic::catch_unwind(|| screengrabcraft_desktop::text::read(&pic))
                .unwrap_or_else(|_| Err("the text reader failed unexpectedly".to_string()));
            let _ = tx.send(Msg::TextRead(read.map(|lines| screengrabcraft_desktop::text::joined(&lines))));
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.notify("The text could not be read", e.to_string(), None, None, true);
        }
    }

    /// Grab Text's answer: the text goes on the clipboard, and the notice shows how it begins.
    fn text_read(&mut self, read: Result<String, String>) {
        match read {
            Ok(text) if text.trim().is_empty() => self.notify("No text was found in the area", "", None, None, false),
            Ok(text) => match screengrabcraft_desktop::clipboard::copy_text(&text) {
                Ok(()) => {
                    log::info!("grab text: {} lines copied", text.lines().count());
                    self.notify("Text copied", text_preview(&text), None, None, false);
                }
                Err(e) => self.notify("The text could not be copied", e, None, None, true),
            },
            Err(e) => self.notify("The text could not be read", e, None, None, true),
        }
    }

    /// What happens to the capture going on: as its preset says, else the default.
    fn after(&self) -> AfterCapture {
        self.preset.as_ref().map_or(self.settings.after_capture, |p| p.after)
    }

    /// Keeps a capture: saved, copied and/or opened in the editor, as the action and the
    /// settings say. The file work is done on a worker thread.
    pub fn finish(&mut self, pic: Raster, source: &str, action: Action) {
        self.finish_from(pic, source, None, action);
    }

    /// [`Service::finish`] for a capture of a window (`window`), whose program the captures'
    /// library notes.
    pub fn finish_from(&mut self, pic: Raster, source: &str, window: Option<Window>, action: Action) {
        let after = self.after();
        // A preset's capture: its effects added now, kept in its own folder and format.
        let preset = self.preset.take();
        // The pointer as an annotation, for this very picture only: not once a preset's effects
        // have changed it (the pointer is drawn into it either way).
        let unchanged = preset.as_ref().is_none_or(|p| p.effects.steps().is_empty());
        let pointer_doc = self.pointer_doc.take().filter(|d| unchanged && d.width() == pic.width() && d.height() == pic.height());
        let pic = match &preset {
            Some(p) => with_effects(pic, &p.effects),
            None => pic,
        };
        let (save, copy, edit) = what_to_keep(action, &after);
        // While recording, nothing comes up over the screen being recorded: the capture is saved
        // (and copied, if it's to be), and opened in the editor once the recording is over.
        let (save, edit, held) = held_while_recording(save, edit, self.recording.is_some() || self.restarting.is_some());
        self.keeping_held = held;
        self.keeping = true;
        let settings = preset.as_ref().map_or_else(|| self.settings.clone(), |p| p.keep_with(&self.settings));
        // A preset's own folder is remembered, so its captures are in the Recent strip and All
        // captures even after the preset changes folder.
        if save
            && let Some(f) = preset.as_ref().and_then(|p| p.folder.as_deref())
            && self.settings.note_folder(f)
        {
            store::save_settings(&self.settings);
        }
        let source = source.to_string();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        // On Windows the picture goes to the clipboard on a worker, while the file is written and
        // handed to the editor (a big picture takes a moment to copy, and the clipboard may be
        // waited for while another program has it). Elsewhere it's copied here, on the window's
        // thread, which some systems want.
        let copy_later = copy && cfg!(target_os = "windows");
        let copied = (copy && !copy_later).then(|| copy_to_clipboard(&pic));
        let spawned = std::thread::Builder::new().name("keep".into()).spawn(move || {
            let r = keep(&pic, &source, window.as_ref(), &settings, (save, edit), copied, copy_later, pointer_doc.as_ref());
            let _ = tx.send(Msg::Saved(r));
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.keeping = false;
            self.notify("The capture could not be kept", e.to_string(), None, None, true);
        }
    }

    /// Starts a recording as `again` says, after its countdown (the settings' seconds, shown over
    /// the area; a scrolling capture has none).
    fn begin_recording(&mut self, again: Again) {
        let secs = self.settings.record_countdown.min(screengrabcraft_model::settings::RECORD_COUNTDOWN_MAX);
        if !counts_down(&again, secs) {
            self.start_again(again);
            return;
        }
        let desktop = match &again {
            Again::Area { desktop, .. } | Again::Video { desktop, .. } => *desktop,
        };
        let (cx, cy) = (i64::from(desktop.x) + i64::from(desktop.w / 2), i64::from(desktop.y) + i64::from(desktop.h / 2));
        let scale = screengrabcraft_capture::monitors().ok().and_then(|ms| ms.into_iter().find(|m| m.rect.contains(cx, cy)).map(|m| m.scale));
        let until = Instant::now() + Duration::from_secs(u64::from(secs));
        self.record_countdown = Some(RecordCountdown { again, until, on: Some((desktop, scale.unwrap_or(1.0))) });
        self.ctx.request_repaint();
    }

    /// A still from Video Production's camera (else the first), on a worker thread: the camera
    /// is started, given a moment to settle, and let go; [`Msg::CameraStill`] keeps the picture.
    fn camera_still(&mut self) {
        if self.camera_busy {
            return;
        }
        self.camera_busy = true;
        let index = self.settings.production.camera_index;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("camera-still".into()).spawn(move || {
            let r = std::panic::catch_unwind(|| camera_picture(index)).unwrap_or_else(|_| Err("the camera failed unexpectedly".to_string()));
            let _ = tx.send(Msg::CameraStill(r));
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.camera_busy = false;
            self.notify("No picture came from the camera", e.to_string(), None, None, true);
        }
    }

    /// Starts a recording now, as `again` says (the first time once its countdown is over, or
    /// again for Restart).
    fn start_again(&mut self, again: Again) {
        let started = match &again {
            Again::Area { kind, monitor, area, desktop } => {
                let s = &self.settings;
                let scroll = record::ScrollPlan { by_itself: s.scroll_by_itself, longest: s.scrolling_longest, direction: s.scroll_direction };
                record::start(*kind, *monitor, *area, *desktop, s.gif_frame_rate, s.gif_max_secs, scroll, self.ctx.clone())
            }
            Again::Video { mode, screen, desktop } => self.start_video(*mode, screen.clone(), *desktop),
        };
        match started {
            Ok(r) => self.recording_began(r, again),
            Err(e) => self.notify("The recording could not start", e, None, None, true),
        }
    }

    /// A recording has begun: its shortcuts are taken, the tray shows its menu, and its controls
    /// are shown (where they can be kept out of the recording; else they wait in the tray).
    fn recording_began(&mut self, r: Recording, again: Again) {
        // The video editor is started out of sight meanwhile, as the picture editor is kept ready:
        // the recording opens in it at once when it's over.
        if self.ready_wanted && matches!(again, Again::Video { mode: CaptureMode::Production, .. }) {
            let _ = std::thread::Builder::new().name("video-editor".into()).spawn(|| {
                if let Err(e) = launch::ready_video_editor() {
                    log::warn!("keeping the video editor ready: {e}");
                }
            });
        }
        self.recording = Some(r);
        self.again = Some(again);
        self.controls_hidden = !crate::popups::controls_fit(self);
        if let Some(t) = &mut self.tray {
            t.set_recording(true);
        }
        self.keys.while_recording(true, &self.settings.hotkeys);
        self.sync_tray();
    }

    /// The recording is over (kept, thrown away, or failed): the shortcuts are given back and the
    /// tray shows the captures again.
    fn recording_over(&mut self) {
        self.recording = None;
        self.drawing = false;
        if let Some(t) = &mut self.tray {
            t.set_recording(false);
            t.show_recording(None);
        }
        if self.restarting.is_none() {
            self.keys.while_recording(false, &self.settings.hotkeys);
            // The next recording's controls go beside its area (Restart keeps them where they are).
            self.controls_at = None;
        }
        self.controls_drag = None;
        self.controls_hidden = false;
        // The pictures taken while it ran: the last one opens in the editor now (each is saved,
        // and in its Recent Captures).
        if self.restarting.is_none()
            && let Some(last) = self.held.drain(..).next_back()
        {
            match launch::open_editor(&launch::capture_args(&[last.to_string_lossy().to_string()])) {
                Ok(()) => self.editor_aside = false,
                Err(e) => log::warn!("opening the editor: {e}"),
            }
        }
    }

    /// The tray's recording menu as things are now.
    /// The tray's menu says whether steps are being recorded.
    pub fn sync_steps(&mut self) {
        self.sync_timed();
    }

    /// The tray's menu says whether captures on a timer are running.
    pub fn sync_timed(&mut self) {
        let running = crate::tray::Running { timed: self.timed.running(), steps: self.steps.running() };
        if let Some(t) = &mut self.tray
            && t.running != running
        {
            t.running = running;
            t.rebuild(&self.settings, &self.keys);
        }
    }

    fn sync_tray(&mut self) {
        let state = self.recording.as_ref().map(|r| crate::tray::RecordingState {
            paused: r.is_paused(),
            can_pause: r.can_pause() && !r.stopping(),
            controls: !self.controls_hidden,
            border: self.settings.recording_border,
            pause_key: crate::hotkeys::Registered::recording_label(&self.settings.hotkeys, Target::Pause),
            stop_key: crate::hotkeys::Registered::recording_label(&self.settings.hotkeys, Target::Stop),
            drawing: self.drawing,
            can_draw: r.drawable && !r.stopping(),
            draw_key: crate::hotkeys::Registered::recording_label(&self.settings.hotkeys, Target::Draw),
            camera_full: r.camera_full.load(std::sync::atomic::Ordering::SeqCst),
            can_swap: r.swappable(),
            camera_full_key: crate::hotkeys::Registered::recording_label(&self.settings.hotkeys, Target::CameraFull),
            shot_key: self.keys.label(&self.settings.hotkeys, CaptureMode::Region),
        });
        if let Some(t) = &mut self.tray {
            t.show_recording(state);
        }
    }

    /// Pauses the recording, or goes on with it.
    pub fn toggle_pause(&mut self) {
        if let Some(r) = &mut self.recording {
            let paused = r.is_paused();
            r.set_paused(!paused);
        }
        self.sync_tray();
    }

    /// Drawing on the screen over the area being recorded, on or off. Where it can't be (not
    /// Windows, every screen at once, no screen), the owner is told why.
    pub fn toggle_drawing(&mut self) {
        let Some((drawable, stopping, ink)) = self.recording.as_ref().map(|r| (r.drawable, r.stopping(), r.ink.clone())) else { return };
        if !drawable {
            let why = if cfg!(target_os = "windows") {
                "It works on a recording of an area, a window or one screen."
            } else {
                "It works on Windows for now: elsewhere the drawing would be recorded twice."
            };
            self.notify("You can't draw on this recording", why, None, None, true);
            return;
        }
        self.drawing = !self.drawing && !stopping;
        if let Ok(mut ink) = ink.lock() {
            ink.on = self.drawing;
            if !self.drawing {
                ink.latest = None;
            }
        }
        log::info!("drawing on the screen: {}", if self.drawing { "on" } else { "off" });
        self.sync_tray();
    }

    /// The camera full screen with the screen in its corner, or back, from now on in the
    /// recording. Where there's no camera or no screen, the owner is told why.
    pub fn toggle_camera_full(&mut self) {
        let Some(r) = self.recording.as_ref() else { return };
        if r.stopping() {
            return;
        }
        if !r.swappable() {
            let why = if r.can_swap {
                "The camera couldn't be had for this recording."
            } else {
                "It works on a video of the screen with the camera on (the Recorder's Camera)."
            };
            self.notify("The camera can't fill this recording", why, None, None, true);
            return;
        }
        let on = !r.camera_full.load(std::sync::atomic::Ordering::SeqCst);
        r.camera_full.store(on, std::sync::atomic::Ordering::SeqCst);
        log::info!("the camera full screen: {}", if on { "on" } else { "off" });
        self.sync_tray();
    }

    /// The red border round the area, off or on (and so for the next recordings too).
    pub fn toggle_border(&mut self) {
        self.settings.recording_border = !self.settings.recording_border;
        store::save_settings(&self.settings);
        self.sync_tray();
    }

    /// Throws the recording away and starts the same again, once it has let go of its devices.
    pub fn restart_recording(&mut self) {
        let (Some(mut r), Some(again)) = (self.recording.take(), self.again.clone()) else { return };
        r.cancel();
        self.restarting = Some((r, again));
        self.recording_over();
    }

    /// Starts recording a video of `screen`; its control window is placed by `desktop`.
    fn start_video(&mut self, mode: CaptureMode, screen: record::Screen, desktop: IRect) -> Result<Recording, String> {
        let production = mode == CaptureMode::Production;
        let dir = paths::captures_dir(&self.settings);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let now = screengrabcraft_desktop::time::now();
        let source = if production { "Video Production" } else { "Video" };
        let name = screengrabcraft_model::settings::expand_name(&self.settings.file_name, now, source, 1);
        let ext = if production { screengrabcraft_media::recording::EXT } else { "mp4" };
        let s = &self.settings;
        let mut options = if production { s.production.clone() } else { s.video.clone() };
        // Where a camera can't be recorded the Recorder shows it off; it isn't tried either.
        options.camera &= cfg!(any(target_os = "windows", target_os = "macos"));
        let plan = record::VideoPlan {
            kind: if production { record::Kind::Production } else { record::Kind::Video },
            screen,
            desktop,
            fps: s.video_frame_rate,
            max_secs: s.video_max_mins.saturating_mul(60),
            options,
            out: free_path(&dir, &name, ext),
            max_size: if s.video_full_size { (7680, 4320) } else { (1920, 1080) },
            created: format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", now.year, now.month, now.day, now.hour, now.minute, now.second),
        };
        record::start_video(plan, self.ctx.clone())
    }

    pub fn stop_recording(&mut self, cancel: bool) {
        let Some(r) = self.recording.as_mut() else { return };
        if !cancel {
            r.stop();
            // Its controls come back to show it finishing (a video is made after).
            self.controls_hidden = !crate::popups::controls_fit(self);
            self.sync_tray();
            return;
        }
        r.cancel();
        // Nothing is kept, so nothing is waited for: the control goes at once, and the recording
        // ends on its own and throws its file away.
        self.recording_over();
    }

    fn poll_recording(&mut self) {
        // Restart: the new recording starts once the old one has let go of its devices.
        if self.restarting.as_ref().is_some_and(|(r, _)| r.finished())
            && let Some((mut old, again)) = self.restarting.take()
        {
            let _ = old.take();
            self.start_again(again);
            if self.recording.is_none() {
                self.keys.while_recording(false, &self.settings.hotkeys);
            }
        }
        let Some(rec) = self.recording.as_mut() else { return };
        let Some(result) = rec.take() else {
            self.sync_tray();
            return;
        };
        // A camera or a microphone asked for and not had is said plainly once the recording is
        // over (during it, only a mark on its controls says so).
        let missing = matches!(result, Ok(record::Output::Video(..) | record::Output::Production(_))).then(|| record::missing_after(rec)).flatten();
        self.recording_over();
        match result {
            Ok(record::Output::Gif(tmp, frames)) => {
                let dir = paths::captures_dir(&self.settings);
                let name =
                    screengrabcraft_model::settings::expand_name(&self.settings.file_name, screengrabcraft_desktop::time::now(), "Recording", 1);
                match place(&tmp, &dir, &name, "gif") {
                    // Like any capture it goes to the editor, where it plays. That brings the editor back
                    // (unless the owner minimized it).
                    Ok(path)
                        if self.settings.after_capture.open_editor
                            && launch::open_editor(&launch::capture_args(&[path.to_string_lossy().to_string()])).is_ok() =>
                    {
                        self.editor_aside = false;
                    }
                    Ok(path) => self.notify("GIF saved", format!("{frames} frames — {}", file_name(&path)), Some(path), None, false),
                    Err(e) => self.notify("The GIF could not be saved", e, None, None, true),
                }
            }
            Ok(record::Output::Picture(p)) => self.finish(p, "Scrolling capture", Action::Default),
            Ok(record::Output::Video(path, us)) => {
                let secs = us / 1_000_000;
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let detail = format!("{}:{:02}, {:.1} MB — {}", secs / 60, secs % 60, size as f64 / 1e6, file_name(&path));
                self.notify("Video saved", detail, Some(path), None, false);
            }
            Ok(record::Output::Production(path)) => {
                // Its captions are made after it (the editor shows them when they come).
                let mut args = vec![path.to_string_lossy().to_string()];
                let add_to = self.add_to.take();
                if self.settings.production.captions && (self.settings.production.microphone || self.settings.production.system_sound) {
                    self.captions.push(path.clone(), false);
                    if add_to.is_none() {
                        args.insert(0, launch::CAPTIONS_COMING.to_string());
                    }
                }
                // Record More's: for the video that asked, to be added to it there.
                if let Some(video) = add_to {
                    args.splice(0..0, [launch::ADD_TO.to_string(), video]);
                }
                // In the video editor, a window of its own: the picture editor comes back as it was.
                if launch::open_video_editor(&launch::capture_args(&args)).is_err() {
                    self.notify("Recording saved", file_name(&path), Some(path), None, false);
                }
            }
            Ok(record::Output::Cancelled) => {}
            Err(e) => self.notify("The recording failed", e, None, None, true),
        }
        // Record More's ask is for this recording only.
        self.add_to = None;
        if let Some((text, detail)) = missing {
            self.notify(text, detail, None, None, true);
        }
    }

    // ---- the frame ----

    pub fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        for args in self.guard.handed() {
            self.handle_args(&args);
        }
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg);
        }
        // The overlay went at the end of the last frame: the picture chosen in it is kept now.
        if self.overlay.is_none()
            && let Some((pic, source, action, window)) = self.chosen.take()
        {
            self.finish_from(pic, &source, window, action);
        }
        if let Some(c) = &self.countdown
            && Instant::now() >= c.until
        {
            let mode = c.mode;
            self.countdown = None;
            self.after_countdown = Some((mode, Instant::now() + Duration::from_millis(250)));
        }
        if let Some((mode, at)) = self.after_countdown
            && Instant::now() >= at
        {
            self.after_countdown = None;
            // A preset's capture goes on as the preset says.
            let preset = self.preset.take();
            self.start_with(mode, 0, preset);
        }
        // A recording's countdown is over and its window has gone: it starts.
        if self.record_countdown.as_ref().is_some_and(|c| Instant::now() >= c.until + RECORD_GAP)
            && let Some(c) = self.record_countdown.take()
        {
            self.start_again(c.again);
        }
        if let Some((at, aside)) = self.production_at
            && Instant::now() >= at
        {
            self.production_at = None;
            self.begin_production(aside);
        }
        if self.overlay.as_ref().is_some_and(|o| *o.overlay.outcome() != Outcome::Pending) {
            self.overlay_done();
        }
        crate::timed::tick(self, ctx);
        self.poll_recording();
        self.captions.tick(self.recording.is_some());
        if let Some(t) = &mut self.tray {
            t.set_transcribing(self.captions.now_hearing());
        }
        if self.captions.busy() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // However the capture ended, the editor doesn't stay aside.
        if self.editor_aside
            && self.freezing.is_none()
            && self.overlay.is_none()
            && self.chosen.is_none()
            && self.recording.is_none()
            && self.production_at.is_none()
            && self.record_countdown.is_none()
            && !self.keeping
        {
            self.editor_aside = false;
            editor_back();
        }
        if self.notice.as_ref().is_some_and(|n| Instant::now() >= n.until) {
            self.notice = None;
        }
        self.keep_editor_ready(ctx);
        crate::update::tick(self, ctx);
        if self.overlay.is_some() && self.screens.is_empty() {
            self.screens = winit_screens(frame);
        }
        if self.overlay.is_none() {
            self.screens.clear();
        }
        // The anchor window is shown while anything else is. On Windows and macOS it stays shown
        // once it has been: Windows shows a window without activating it only the first time, so
        // showing it again would take the keyboard from the program the owner is typing in.
        let busy = self.home.is_some() || self.overlay.is_some() || self.countdown.is_some() || self.notice.is_some() || self.recording.is_some();
        let busy = busy || self.restarting.is_some() || self.record_countdown.is_some();
        let busy = busy || self.recorder.is_some() || self.updates.notice_up();
        let busy = busy || self.steps.busy();
        let need = busy || (KEEP_ANCHOR && self.root_shown);
        if need != self.root_shown {
            if need {
                // Cloaked from the start (see `main`); again, in case Windows let go of it.
                cloak::cloak(frame, true);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(need));
            self.root_shown = need;
            ctx.request_repaint();
        }
        // No window of the service's opens or closes with Windows' animation (the popups' are
        // turned off once they're made: they may still be seen opening).
        cloak::calm_windows();
        // Timers: countdown seconds, notices and recordings tick without input.
        if self.countdown.is_some()
            || self.recording.is_some()
            || self.restarting.is_some()
            || self.after_countdown.is_some()
            || self.record_countdown.is_some()
            || self.production_at.is_some()
            || self.freezing.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if let Some(n) = &self.notice {
            ctx.request_repaint_after(n.until.saturating_duration_since(Instant::now()));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            // The system asks the service to close (signing out, an installer updating it).
            self.quit = true;
        }
        if self.quit {
            if let Some(r) = &mut self.recording {
                r.stop();
            }
            // An editor kept ready ends with the service (an editor the owner has open stays).
            if self.ready_wanted {
                launch::tell_editor(launch::EDITOR_UNREADY);
                launch::tell_video_editor(launch::EDITOR_UNREADY);
            }
            self.guard.close();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Keeps an editor ready out of sight, as the settings say: started a little after the service
    /// (not to slow down signing in), and looked for now and then (it may have been ended); ended
    /// when the owner turns it off.
    fn keep_editor_ready(&mut self, ctx: &egui::Context) {
        let wanted = cfg!(target_os = "windows") && self.settings.keep_editor_ready && !paths::no_prefs();
        let now = Instant::now();
        if wanted != self.ready_wanted {
            self.ready_wanted = wanted;
            if wanted {
                self.ready_at = Some(now + READY_FIRST);
            } else {
                self.ready_at = None;
                let _ = std::thread::Builder::new().name("editor".into()).spawn(|| {
                    launch::tell_editor(launch::EDITOR_UNREADY);
                    launch::tell_video_editor(launch::EDITOR_UNREADY);
                });
            }
        }
        let Some(at) = self.ready_at else { return };
        if now >= at && !self.capturing() {
            self.ready_at = Some(now + READY_AGAIN);
            if let Err(e) = launch::ready_editor() {
                log::warn!("keeping the editor ready: {e}");
            }
        }
        if let Some(at) = self.ready_at {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(run) = self.overlay.as_mut() {
            // On Windows the windows are made hidden, Windows' animations are turned off for them,
            // and they're shown on the next frame: so they neither fade in nor fade out.
            let shown = run.frames > 0 || !cfg!(target_os = "windows");
            for i in 0..run.monitors.len() {
                let Some(m) = run.monitors.get(i) else { continue };
                let builder = overlay_builder(m, &self.screens, run.frames > 0).with_visible(shown);
                ctx.show_viewport_immediate(ViewportId::from_hash_of(("overlay", i)), builder, |ui, _| run.overlay.show_monitor(ui, i));
            }
            cloak::calm_windows();
            run.frames = run.frames.saturating_add(1);
            if shown
                && !run.seen
                && let Some(t) = self.asked
            {
                log::info!("capture: the overlay was shown {} ms after the capture began", t.elapsed().as_millis());
            }
            run.seen = shown;
            if run.frames >= 3 {
                // Drawn, and drawn again after being raised.
                run.opening.opened();
            } else {
                ctx.request_repaint();
            }
        }
        crate::steps::show(self, &ctx);
        crate::popups::countdown(self, &ctx);
        crate::popups::record_countdown(self, &ctx);
        crate::popups::recording(self, &ctx);
        crate::popups::recording_frame(self, &ctx);
        crate::popups::drawing(self, &ctx);
        crate::popups::notice(self, &ctx);
        crate::update::show(self, &ctx);
        crate::home::show(self, &ctx);
        crate::recorder::show(self, &ctx);
        // While recording, a picture taken meanwhile stays out of the video: the screen frozen to
        // choose it, its countdown and what it says once it's kept (Windows; see `cloak`).
        if self.recording.is_some() {
            for title in [OVERLAY_TITLE, crate::popups::COUNTDOWN_TITLE, crate::popups::NOTICE_TITLE] {
                cloak::keep_out_of_captures(title);
            }
        }
        // The steps bar stays out of the steps' pictures.
        if self.steps.running() {
            cloak::keep_out_of_captures(crate::steps::BAR_TITLE);
        }
    }
}

/// The overlay's windows' title (kept out of a recording going on by it).
const OVERLAY_TITLE: &str = "ScreenGrabCraft capture";

/// The overlay's purpose for a Video Production area chosen on the screen.
fn production_purpose(r: &RecorderOptions) -> Purpose {
    match r.area {
        RecordArea::Window => Purpose::VideoWindow,
        RecordArea::Fixed => Purpose::VideoFixed(r.width, r.height),
        RecordArea::Region | RecordArea::Screen | RecordArea::AllScreens => Purpose::Video,
    }
}

/// The monitors as winit has them (for borderless full screen on the right one).
fn winit_screens(frame: &eframe::Frame) -> Vec<((i32, i32), (u32, u32), String)> {
    let Some(w) = frame.winit_window() else { return Vec::new() };
    w.available_monitors().map(|m| ((m.position().x, m.position().y), (m.size().width, m.size().height), m.name().unwrap_or_default())).collect()
}

/// A window covering one monitor exactly, above everything once `raised`.
///
/// On Windows the window is made always-on-top only after its first frame: DirectX 12 can't
/// make the drawing surface of a window that is created full screen and always-on-top at once
/// (`CreateSwapChainForHwnd` answers `DXGI_ERROR_INVALID_CALL`, and wgpu treats that as fatal),
/// while raising the window once the surface exists works.
fn overlay_builder(m: &Monitor, screens: &[((i32, i32), (u32, u32), String)], raised: bool) -> ViewportBuilder {
    let mut b = ViewportBuilder::default()
        .with_title(OVERLAY_TITLE)
        .with_app_id(APP_ID)
        .with_decorations(false)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(true);
    if raised || !cfg!(target_os = "windows") {
        b = b.with_window_level(egui::WindowLevel::AlwaysOnTop);
    }
    if cfg!(target_os = "macos") {
        // Desktop units are points there, as egui's are; full screen would slide to a Space.
        return b.with_position(pos2(m.rect.x as f32, m.rect.y as f32)).with_inner_size(fixed_size(vec2(m.rect.w as f32, m.rect.h as f32)));
    }
    let by_place = screens.iter().position(|((x, y), (w, h), _)| *x == m.rect.x && *y == m.rect.y && *w == m.rect.w && *h == m.rect.h);
    let by_name = screens.iter().position(|(_, _, n)| !n.is_empty() && *n == m.name);
    match by_place.or(by_name) {
        Some(i) => b.with_monitor(i),
        None => {
            let s = m.scale.max(0.5);
            b.with_position(pos2(m.rect.x as f32 / s, m.rect.y as f32 / s))
                .with_inner_size(fixed_size(vec2(m.rect.w as f32 / s, m.rect.h as f32 / s)))
        }
    }
}

/// A window's title as the overlay shows it: its program's name when it has none.
fn shown_title(w: &screengrabcraft_capture::WindowInfo) -> String {
    if w.title.is_empty() { w.app.clone() } else { w.title.clone() }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// A free name in `dir`: `name.ext`, else `name (2).ext`, …
pub fn free_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{name}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let p = dir.join(format!("{name} ({n}).{ext}"));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{name} {}.{ext}", std::process::id()))
}

/// Moves a finished temporary file into the captures folder.
fn place(tmp: &Path, dir: &Path, name: &str, ext: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = free_path(dir, name, ext);
    if std::fs::rename(tmp, &dest).is_err() {
        std::fs::copy(tmp, &dest).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(tmp);
    }
    Ok(dest)
}

/// Takes the editor out of the picture, if it's there (on a capture's worker thread). True when
/// an editor was asked.
fn step_aside(hide: bool) -> bool {
    let told = hide && launch::tell_editor(launch::EDITOR_HIDE);
    if told {
        std::thread::sleep(EDITOR_ASIDE);
    }
    told
}

/// Puts the editor back if it's aside (from a thread of its own: it may not answer at once).
fn editor_back() {
    let _ = std::thread::Builder::new().name("editor".into()).spawn(|| launch::tell_editor(launch::EDITOR_SHOW));
}

/// How text read by Grab Text begins, for its notice: its first three lines, each cut short.
fn text_preview(text: &str) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(3)
        .map(|l| {
            let l = l.trim();
            if l.chars().count() > 60 { format!("{}\u{2026}", l.chars().take(59).collect::<String>()) } else { l.to_string() }
        })
        .collect();
    let more = text.lines().filter(|l| !l.trim().is_empty()).count().saturating_sub(3);
    if more > 0 {
        lines.push(format!("and {more} more line{}", if more == 1 { "" } else { "s" }));
    }
    lines.join("\n")
}

/// What a capture taken while recording comes to (`recording`): saved rather than opened in the
/// editor now, and held to open once the recording is over. (save, edit, held)
fn held_while_recording(save: bool, edit: bool, recording: bool) -> (bool, bool, bool) {
    if recording && edit { (true, false, true) } else { (save, edit, false) }
}

/// What a capture comes to: whether it's saved, copied and opened in the editor.
fn what_to_keep(action: Action, a: &AfterCapture) -> (bool, bool, bool) {
    match action {
        Action::Default | Action::Start => {
            let none = !a.save && !a.copy && !a.open_editor;
            (a.save, a.copy, a.open_editor || none)
        }
        Action::Edit => (a.save, false, true),
        Action::Copy => (a.save, true, false),
        Action::Save => (true, false, false),
    }
}

/// The capture bar's button that comes to the same as the default, or [`Action::Default`] when
/// none does and the default needs a button of its own.
fn enter_button(a: &AfterCapture) -> Action {
    [Action::Edit, Action::Copy, Action::Save]
        .into_iter()
        .find(|b| what_to_keep(*b, a) == what_to_keep(Action::Default, a))
        .unwrap_or(Action::Default)
}

/// A shortcut pressed, in the log with what it's for and the program in front then (a press that
/// never reaches here is another program's, or Windows'). Gives the id back.
fn log_press(keys: &Registered, id: u32) -> u32 {
    let what = keys.target(id).map_or_else(|| "nothing here".to_string(), |t| format!("{t:?}"));
    log::info!("shortcut pressed: {what}; in front: {}", clipboard::front_program());
    id
}

/// Puts a capture on the clipboard, waiting a few seconds for it while another program has it
/// open; why not (and a line in the log) when it can't. What then happens to it on the
/// clipboard is watched for a while and logged (`clipboard::watch_after_copy`).
fn copy_to_clipboard(pic: &Raster) -> Result<(), String> {
    let t = Instant::now();
    let r = clipboard::copy_image(pic);
    match &r {
        Ok(()) => {
            let after = clipboard::state();
            let how = after.map_or_else(String::new, |s| format!(" (a picture on it: {}, {} formats)", s.picture, s.formats));
            log::info!("capture: copied in {} ms{how}", t.elapsed().as_millis());
            if let Some(s) = after {
                clipboard::watch_after_copy(s);
            }
        }
        Err(e) => log::warn!("copying the capture: {e}; in front: {}", clipboard::front_program()),
    }
    r
}

/// What the notice says of a kept capture, `None` when the editor shows it and nothing went
/// wrong: (text, error). One that wasn't copied, when it was to be, is said plainly.
fn kept_notice(done: &Done) -> Option<(&'static str, bool)> {
    match (done.not_copied.is_some(), done.edited, done.saved.is_some()) {
        (false, true, _) => None,
        (true, false, true) => Some(("Saved, but not copied", true)),
        (true, _, _) => Some(("The capture could not be copied", true)),
        (false, false, true) => Some((if done.copied { "Saved and copied" } else { "Saved" }, false)),
        (false, false, false) => Some((if done.copied { "Copied to the clipboard" } else { "Captured" }, false)),
    }
}

/// The file work of keeping a capture (on a worker thread): written and handed to the editor,
/// and meanwhile copied to the clipboard if that's left to do (`copy_later`; `copied`, what came
/// of copying it already), whether the file could be written or not. A capture that was only to
/// be copied and couldn't be is saved in the captures folder instead, not lost.
fn keep(
    pic: &Raster,
    source: &str,
    window: Option<&Window>,
    s: &Settings,
    (save, edit): (bool, bool),
    copied: Option<Result<(), String>>,
    copy_later: bool,
    side: Option<&screengrabcraft_model::Document>,
) -> Result<Done, String> {
    std::thread::scope(|scope| {
        // Copied on a thread of its own: the clipboard has it as soon as it can, and a clipboard
        // another program holds for a moment holds up neither the file nor the editor.
        let copying = copy_later.then(|| std::thread::Builder::new().name("copy".into()).spawn_scoped(scope, || copy_to_clipboard(pic)));
        let (file, edited) = write_and_hand(pic, source, window, s, (save, edit), side);
        let copy = match copying {
            Some(Ok(t)) => Some(t.join().unwrap_or_else(|_| Err("the copy failed unexpectedly".to_string()))),
            // No thread for it: copied here.
            Some(Err(_)) => Some(copy_to_clipboard(pic)),
            None => copied,
        };
        let not_copied = copy.as_ref().and_then(|r| r.as_ref().err().cloned());
        let file = if not_copied.is_some() && !save && !edited { write_capture(pic, source, s, true, false) } else { file };
        let (saved, _) = file?;
        let thumb = {
            let f = (96.0 / pic.width() as f32).min(64.0 / pic.height() as f32).min(1.0);
            screengrabcraft_render::effects::resize(pic, ((pic.width() as f32 * f) as u32).max(1), ((pic.height() as f32 * f) as u32).max(1)).ok()
        };
        Ok(Done { saved, copied: matches!(copy, Some(Ok(()))), not_copied, edited, thumb })
    })
}

/// A capture written (where it was saved, and the file for the editor) and handed to the editor
/// if it goes there (whether it went).
fn write_and_hand(
    pic: &Raster,
    source: &str,
    window: Option<&Window>,
    s: &Settings,
    (save, edit): (bool, bool),
    side: Option<&screengrabcraft_model::Document>,
) -> (Result<(Option<PathBuf>, Option<PathBuf>), String>, bool) {
    let file = write_capture(pic, source, s, save, edit);
    // A window's capture kept in the captures folder: the library notes its program and title.
    if let (Ok((Some(saved), _)), Some(w)) = (&file, window) {
        screengrabcraft_desktop::library::taken_from(saved, &w.program, &w.title);
    }
    // The pointer as an annotation of its own, in the side file the editor opens the capture with.
    if let (Ok((_, Some(p))), Some(doc)) = (&file, side) {
        write_pointer_side(p, doc);
    }
    let mut edited = false;
    if edit && let Ok((_, Some(p))) = &file {
        let t = Instant::now();
        match launch::open_editor(&launch::capture_args(&[p.to_string_lossy().to_string()])) {
            Ok(()) => {
                edited = true;
                log::info!("capture: handed to the editor in {} ms", t.elapsed().as_millis());
            }
            Err(e) => log::warn!("opening the editor: {e}"),
        }
    }
    (file, edited)
}

/// A preset's effects added to its capture, by the editor's own commands (as Batch Changes adds
/// them); the capture as it was if they can't be.
fn with_effects(pic: Raster, effects: &screengrabcraft_model::settings::PresetEffects) -> Raster {
    let steps = effects.steps();
    if steps.is_empty() {
        return pic;
    }
    let t = Instant::now();
    match screengrabcraft_engine::batch::apply(pic.clone(), &steps) {
        Ok(done) => {
            log::info!("capture: the preset's effects added in {} ms", t.elapsed().as_millis());
            done
        }
        Err(e) => {
            log::warn!("capture: the preset's effects couldn't be added: {e}");
            pic
        }
    }
}

/// The side file of the capture at `picture`: the capture as a document with the pointer as an
/// annotation, and the picture without it as the original. A failure only loses that.
fn write_pointer_side(picture: &std::path::Path, doc: &screengrabcraft_model::Document) {
    let side = picture.with_extension(screengrabcraft_model::PROJECT_EXT);
    match screengrabcraft_render::project::save_with_original(doc, Some(&doc.base)) {
        Ok(bytes) => {
            if let Err(e) = store::write_atomic(&side, &bytes) {
                log::warn!("the pointer's side file {}: {e}", side.display());
            }
        }
        Err(e) => log::warn!("the pointer's side file: {e}"),
    }
}

/// The capture written: where it was saved (if it was), and the file for the editor (if it goes
/// there).
pub(crate) fn write_capture(pic: &Raster, source: &str, s: &Settings, save: bool, edit: bool) -> Result<(Option<PathBuf>, Option<PathBuf>), String> {
    let name = screengrabcraft_model::settings::expand_name(&s.file_name, screengrabcraft_desktop::time::now(), source, 1);
    let format = if s.format == ImageFormat::Gif || s.format == ImageFormat::Pdf && edit { ImageFormat::Png } else { s.format };
    let mut saved = None;
    let mut path_for_editor = None;
    if save || edit {
        let dir = if save { paths::captures_dir(s) } else { std::env::temp_dir().join("ScreenGrabCraft") };
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // The editor opens pictures, not PDFs.
        let fmt = if edit && format == ImageFormat::Pdf { ImageFormat::Png } else { format };
        let t = Instant::now();
        let bytes = screengrabcraft_render::encode(pic, fmt, s.jpeg_quality).map_err(|e| e.to_string())?;
        let encoded = t.elapsed().as_millis();
        let path = free_path(&dir, &name, fmt.extension());
        store::write_atomic(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        log::info!(
            "capture {}x{} kept as {} (made in {encoded} ms, written in {} ms)",
            pic.width(),
            pic.height(),
            path.display(),
            t.elapsed().as_millis().saturating_sub(encoded)
        );
        if save {
            saved = Some(path.clone());
        }
        path_for_editor = Some(path);
    }
    Ok((saved, path_for_editor))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The capture overlay of a monitor that says it has no size is still a window Wayland takes.
    #[test]
    fn an_overlay_on_a_monitor_of_no_size_is_one_wayland_takes() {
        let empty = Monitor { id: 1, name: String::new(), rect: IRect { x: 0, y: 0, w: 0, h: 0 }, scale: 3.0, primary: true };
        assert!(wayland_accepts(&overlay_builder(&empty, &[], false)));
        assert!(wayland_accepts(&overlay_builder(&empty, &[], true)));
    }

    /// A capture with the pointer in it gets a side file beside it with the pointer as an
    /// annotation of its own, over the picture without it (a made-up picture, in a folder of the
    /// test's own).
    #[test]
    fn the_pointer_is_kept_as_an_annotation_beside_the_capture() {
        let dir = std::env::temp_dir().join(format!("sgc-pointer-side-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = Raster::filled(80, 60, screengrabcraft_model::Color::rgb(30, 90, 200)).unwrap();
        let doc = screengrabcraft_render::pointer::as_document(&plain, 40.0, 30.0, 1.0).unwrap();
        let picture = dir.join("capture.png");
        write_pointer_side(&picture, &doc);
        let bytes = std::fs::read(dir.join("capture.sgcraft")).unwrap();
        let p = screengrabcraft_render::project::read(&bytes).unwrap();
        assert_eq!(p.doc.objects.len(), 1, "the pointer");
        assert!(p.doc.base == plain && p.original == Some(plain), "under it, and as the original, the screen alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A capture that was only to be copied, when another program kept the clipboard busy: saved
    /// in the captures folder instead (a made-up picture, in a folder of the test's own), and the
    /// notice says it wasn't copied. Before, it was lost without a word.
    #[test]
    fn a_capture_that_could_not_be_copied_is_saved_instead_and_said() {
        let dir = std::env::temp_dir().join(format!("sgc-not-copied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Settings { folder: Some(dir.to_string_lossy().to_string()), format: ImageFormat::Png, ..Settings::default() };
        let pic = Raster::filled(40, 30, screengrabcraft_model::Color::rgb(200, 60, 20)).unwrap();
        let done = keep(&pic, "Region", None, &s, (false, false), Some(Err(clipboard::BUSY.to_string())), false, None).unwrap();
        let saved = done.saved.clone().expect("saved instead");
        assert!(saved.starts_with(&dir), "{}", saved.display());
        let back = screengrabcraft_render::decode(&std::fs::read(&saved).unwrap()).unwrap();
        assert!(back == pic, "the capture itself");
        assert!(!done.copied && done.not_copied.as_deref() == Some(clipboard::BUSY));
        assert_eq!(kept_notice(&done), Some(("Saved, but not copied", true)));
        // Copied: nothing more is written.
        let copied = keep(&pic, "Region", None, &s, (false, false), Some(Ok(())), false, None).unwrap();
        assert!(copied.copied && copied.saved.is_none() && copied.not_copied.is_none());
        assert_eq!(kept_notice(&copied), Some(("Copied to the clipboard", false)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Windows' way, on the real clipboard: the capture copied on a thread of its own while it's
    /// saved (a made-up picture, in a folder of the test's own).
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "uses this computer's clipboard: leaves a small made-up picture on it"]
    fn live_a_capture_is_copied_while_it_is_saved() {
        let dir = std::env::temp_dir().join(format!("sgc-copied-meanwhile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Settings { folder: Some(dir.to_string_lossy().to_string()), format: ImageFormat::Png, ..Settings::default() };
        let pic = Raster::filled(120, 80, screengrabcraft_model::Color::rgb(20, 160, 90)).unwrap();
        let done = keep(&pic, "Region", None, &s, (true, false), None, true, None).unwrap();
        assert!(done.copied && done.not_copied.is_none() && done.saved.is_some());
        assert_eq!(kept_notice(&done), Some(("Saved and copied", false)));
        assert!(clipboard::paste_image().is_some_and(|p| p == pic), "the capture is on the clipboard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_capture_not_copied_is_said_even_when_the_editor_shows_it() {
        let done = |copied, not_copied: Option<&str>, edited, saved: bool| Done {
            saved: saved.then(|| PathBuf::from("capture.png")),
            copied,
            not_copied: not_copied.map(str::to_string),
            edited,
            thumb: None,
        };
        assert_eq!(kept_notice(&done(true, None, true, true)), None, "the editor shows it, nothing to say");
        assert_eq!(kept_notice(&done(false, Some(clipboard::BUSY), true, true)), Some(("The capture could not be copied", true)));
        assert_eq!(kept_notice(&done(false, Some(clipboard::BUSY), true, false)), Some(("The capture could not be copied", true)));
        assert_eq!(kept_notice(&done(false, Some(clipboard::BUSY), false, true)), Some(("Saved, but not copied", true)));
        assert_eq!(kept_notice(&done(true, None, false, true)), Some(("Saved and copied", false)));
        assert_eq!(kept_notice(&done(false, None, false, true)), Some(("Saved", false)));
        assert_eq!(kept_notice(&done(true, None, false, false)), Some(("Copied to the clipboard", false)));
        assert_eq!(kept_notice(&done(false, None, false, false)), Some(("Captured", false)));
    }

    #[test]
    fn a_presets_effects_are_added_to_its_capture() {
        use screengrabcraft_model::settings::PresetEffects;
        let pic = Raster::filled(40, 30, screengrabcraft_model::Color::WHITE).unwrap();
        let same = with_effects(pic.clone(), &PresetEffects::default());
        assert!(same.same_pixels(&pic), "none: as it was, not even copied");
        let red = screengrabcraft_model::Color::rgb(200, 0, 0);
        let framed = with_effects(pic.clone(), &PresetEffects { border: 5, border_color: red, grayscale: true, ..PresetEffects::default() });
        assert_eq!((framed.width(), framed.height()), (50, 40));
        assert_eq!(framed.pixel(1, 1), Some(red), "the border after the grey, in its colour");
        // With a shadow it grows more, and its corners are see-through where rounded.
        let soft = with_effects(pic, &PresetEffects { round_corners: 8, shadow: true, ..PresetEffects::default() });
        assert!(soft.width() > 40 && soft.height() > 30);
        assert!(soft.pixel(0, 0).is_some_and(|c| c.a < 255));
    }

    #[test]
    fn grab_texts_notice_shows_how_the_text_begins() {
        assert_eq!(text_preview("one\n\ntwo\n"), "one\ntwo");
        let long = "x".repeat(80);
        let p = text_preview(&format!("{long}\nb\nc\nd\ne"));
        assert!(p.starts_with(&"x".repeat(59)) && p.contains('\u{2026}'), "{p}");
        assert!(p.ends_with("and 2 more lines"), "{p}");
        assert!(text_preview("a\nb\nc\nd").ends_with("and 1 more line"));
        assert_eq!(text_preview(""), "");
    }

    #[test]
    fn a_picture_taken_while_recording_is_saved_and_held_for_the_editor() {
        // To open in the editor: saved instead, and opened once the recording is over.
        assert_eq!(held_while_recording(false, true, true), (true, false, true));
        assert_eq!(held_while_recording(true, true, true), (true, false, true));
        // Only saved or copied: as it would be.
        assert_eq!(held_while_recording(true, false, true), (true, false, false));
        assert_eq!(held_while_recording(false, false, true), (false, false, false));
        // Not recording: nothing held.
        assert_eq!(held_while_recording(false, true, false), (false, true, false));
    }

    #[test]
    fn a_capture_is_copied_and_opened_in_the_editor_unless_told_otherwise() {
        let (save, copy, edit) = what_to_keep(Action::Default, &AfterCapture::default());
        assert!(copy && edit);
        assert!(save, "a capture can't be taken again, so it's kept on disk too");
    }

    #[test]
    fn the_default_can_be_anything_and_nothing_at_all_still_opens_the_editor() {
        let a = |open_editor, copy, save| AfterCapture { show_bar: false, open_editor, copy, save };
        assert_eq!(what_to_keep(Action::Default, &a(false, true, false)), (false, true, false));
        assert_eq!(what_to_keep(Action::Default, &a(false, false, true)), (true, false, false));
        assert_eq!(what_to_keep(Action::Default, &a(false, false, false)), (false, false, true));
        // The bar's buttons don't change with the default, only with where captures are kept.
        assert_eq!(what_to_keep(Action::Copy, &a(true, false, true)), (true, true, false));
        assert_eq!(what_to_keep(Action::Edit, &a(false, true, false)), (false, false, true));
    }

    #[test]
    fn enter_is_shown_on_the_button_that_does_the_same() {
        let a = |open_editor, copy, save| AfterCapture { show_bar: true, open_editor, copy, save };
        assert_eq!(enter_button(&AfterCapture::default()), Action::Default, "Copy & Edit, a button of its own");
        assert_eq!(enter_button(&a(true, true, false)), Action::Default);
        assert_eq!(enter_button(&a(true, false, true)), Action::Edit);
        assert_eq!(enter_button(&a(false, true, true)), Action::Copy);
        assert_eq!(enter_button(&a(false, false, true)), Action::Save);
        assert_eq!(enter_button(&a(false, false, false)), Action::Edit);
    }

    #[test]
    fn a_gif_or_a_video_counts_down_first_and_a_scrolling_capture_does_not() {
        let area = IRect::new(10, 20, 300, 200);
        let gif = Again::Area { kind: record::Kind::Gif, monitor: 1, area, desktop: area };
        let scrolling = Again::Area { kind: record::Kind::Scrolling, monitor: 1, area, desktop: area };
        let video = Again::Video { mode: CaptureMode::Production, screen: record::Screen::Part { monitor: 1, area }, desktop: area };
        assert!(counts_down(&gif, 3) && counts_down(&video, 1));
        assert!(!counts_down(&scrolling, 3), "a scrolling capture starts at once");
        assert!(!counts_down(&gif, 0) && !counts_down(&video, 0), "turned off");
    }

    #[test]
    fn video_production_chooses_on_the_overlay_as_its_recorder_says() {
        let r = |area| RecorderOptions { area, width: 1080, height: 1920, ..RecorderOptions::default() };
        assert_eq!(production_purpose(&r(RecordArea::Region)), Purpose::Video);
        assert_eq!(production_purpose(&r(RecordArea::Window)), Purpose::VideoWindow);
        assert_eq!(production_purpose(&r(RecordArea::Fixed)), Purpose::VideoFixed(1080, 1920));
        // Only these three are chosen on the overlay; the others record at once.
        for a in RecordArea::ALL {
            assert_eq!(a.chosen_on_screen(), matches!(a, RecordArea::Region | RecordArea::Window | RecordArea::Fixed));
        }
    }

    #[test]
    fn the_overlay_is_raised_after_its_first_frame_on_windows() {
        // Created full screen and always-on-top at once, its DirectX 12 surface can't be made and
        // the service went down with the frozen screen (0.1.0).
        let m = Monitor { id: 1, name: "DISPLAY1".into(), rect: IRect { x: 0, y: 0, w: 2560, h: 1440 }, scale: 1.0, primary: true };
        let screens = vec![((0, 0), (2560, 1440), "DISPLAY1".to_string())];
        let first = overlay_builder(&m, &screens, false);
        let later = overlay_builder(&m, &screens, true);
        assert_eq!(later.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        if cfg!(target_os = "windows") {
            assert_eq!(first.window_level, None);
            assert_eq!(first.monitor, Some(0));
        } else {
            assert_eq!(first.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        }
        // Raising it changes nothing else, so egui raises the same window rather than making another.
        let mut patched = first.clone();
        let (_, recreate) = patched.patch(later);
        assert!(!recreate);
    }
}

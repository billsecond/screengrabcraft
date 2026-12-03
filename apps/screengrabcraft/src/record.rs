//! Captures that run for a while: an area recorded as an animated GIF, an area captured as its
//! content scrolls and joined into one long picture, and video: a small MP4 (Record Video) or
//! a recording with a track for each source to edit (Video Production). Each runs on a thread of
//! its own and is stopped from the tray, its small control window or its shortcut.

use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use screengrabcraft_capture::Monitor;
use screengrabcraft_capture::audio::{self, AudioCapture, AudioSource, SoundBlock};
use screengrabcraft_capture::camera::{self, CameraCapture};
use screengrabcraft_capture::mouse;
use screengrabcraft_media::compose;
use screengrabcraft_media::export::{self, Codec, ExportSettings, Exporter};
use screengrabcraft_media::pointer;
use screengrabcraft_media::recording::{self, FileSource, Header, RecordingWriter, StreamInfo, StreamKind};
use screengrabcraft_media::timeline::Timeline;
use screengrabcraft_model::settings::VideoOptions;
use screengrabcraft_model::{IRect, MonitorChoice, Raster, RecordArea, RecorderOptions, ScrollDirection};
use screengrabcraft_render::anim::GifWriter;
use screengrabcraft_render::stitch::{Next, Pacer, Step, Stitcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gif,
    Scrolling,
    Video,
    Production,
}

/// What a finished recording made.
pub enum Output {
    /// A GIF written to this file (in the temporary folder), with this many frames.
    Gif(PathBuf, u32),
    /// The joined scrolling picture.
    Picture(Raster),
    /// A video made: the MP4 and how long it is (µs).
    Video(PathBuf, u64),
    /// A Video Production recording, to open in the editor.
    Production(PathBuf),
    Cancelled,
}

pub struct Recording {
    pub kind: Kind,
    /// When it really began (a video waits for its camera's first picture first); None until
    /// then.
    begun: Arc<Mutex<Option<Instant>>>,
    /// Where on the desktop (for placing the control window).
    pub desktop: IRect,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    /// Paused: nothing is recorded meanwhile, and the recording runs on after it without a gap.
    paused: Arc<AtomicBool>,
    /// Time spent paused before the pause now, and when the pause now began.
    paused_before: Duration,
    paused_at: Option<Instant>,
    /// Frames so far (GIF), or the joined picture's height (scrolling).
    pub progress: Arc<AtomicU32>,
    /// Frames that could not be joined lately (scrolling): the owner scrolled too fast.
    pub lost: Arc<AtomicU32>,
    /// A scrolling capture is scrolling by itself (else the owner scrolls it).
    pub by_itself: Arc<AtomicBool>,
    /// Which way a scrolling capture's page goes.
    pub direction: ScrollDirection,
    /// What the owner draws on the screen while it records, drawn into its frames.
    pub ink: crate::ink::SharedInk,
    /// Whether it can be drawn on: one area or one monitor, on Windows (which keeps the drawing
    /// window out of the recording).
    pub drawable: bool,
    /// The camera fills the picture just now, the screen in its corner (the owner's switch).
    pub camera_full: Arc<AtomicBool>,
    /// Whether that can be: a video of the screen with the camera asked for.
    pub can_swap: bool,
    /// Making the video after the recording stopped: 0 not yet, then 1 to 1001 (its progress + 1).
    pub saving: Arc<AtomicU32>,
    /// How loud the computer's sound and the microphone are just now (`f32` bits, 0 to 1).
    pub levels: Arc<[AtomicU32; 2]>,
    /// What the recording takes in, or couldn't, for the owner (`Computer sound`, `No camera`…).
    pub sources: Arc<Mutex<Vec<String>>>,
    /// When it was asked to stop.
    stopped: Option<Instant>,
    handle: Option<JoinHandle<Result<Output, String>>>,
}

impl Recording {
    /// How long it has recorded: up to now, or to when it was asked to stop (nothing before it
    /// really began).
    pub fn elapsed(&self) -> Duration {
        let Some(from) = self.begun.lock().ok().and_then(|b| *b) else { return Duration::ZERO };
        let until = self.stopped.unwrap_or_else(Instant::now);
        let paused = self.paused_before + self.paused_at.map_or(Duration::ZERO, |p| until.saturating_duration_since(p.max(from)));
        until.saturating_duration_since(from).saturating_sub(paused)
    }

    /// Whether it can be paused (a scrolling capture can't).
    pub fn can_pause(&self) -> bool {
        self.kind != Kind::Scrolling
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Pauses it, or goes on recording.
    pub fn set_paused(&mut self, paused: bool) {
        if !self.can_pause() || self.stopping() || paused == self.is_paused() {
            return;
        }
        if paused {
            self.paused_at = Some(Instant::now());
        } else if let Some(at) = self.paused_at.take() {
            self.paused_before += at.elapsed();
        }
        self.paused.store(paused, Ordering::SeqCst);
    }

    /// Whether the camera can fill the picture now: a video of the screen whose camera started
    /// and wasn't let go.
    pub fn swappable(&self) -> bool {
        let sources = self.sources.lock().map(|s| s.clone()).unwrap_or_default();
        self.can_swap
            && !self.stopping()
            && sources.iter().any(|s| s.starts_with("Camera:"))
            && !sources.iter().any(|s| s.starts_with("No camera:") || s.starts_with("No camera was found"))
    }

    /// Whether it has been asked to stop and is finishing.
    pub fn stopping(&self) -> bool {
        self.stopped.is_some()
    }

    /// Asks it to stop and keep what it has.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.stopped.get_or_insert_with(Instant::now);
    }

    /// Asks it to stop and throw away what it has.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.stop();
    }

    pub fn finished(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Its result, once it has finished.
    pub fn take(&mut self) -> Option<Result<Output, String>> {
        if !self.finished() {
            return None;
        }
        let h = self.handle.take()?;
        Some(h.join().unwrap_or_else(|_| Err("the recording stopped unexpectedly".to_string())))
    }
}

/// How a scrolling capture goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollPlan {
    /// The service turns the wheel over the area (where the system lets it); else the owner
    /// scrolls.
    pub by_itself: bool,
    /// The longest the picture gets, in its pixels (its longer side, when the page goes any way).
    pub longest: u32,
    /// Which way the page goes: by itself it turns the wheel that way (any way: down, then the
    /// owner scrolls on).
    pub direction: ScrollDirection,
}

/// Starts recording part of a monitor (`area` in its pixels; `desktop` the same on the desktop).
pub fn start(
    kind: Kind,
    monitor: u32,
    area: IRect,
    desktop: IRect,
    fps: u32,
    max_secs: u32,
    scroll: ScrollPlan,
    wake: egui::Context,
) -> Result<Recording, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(AtomicU32::new(0));
    let lost = Arc::new(AtomicU32::new(0));
    let paused = Arc::new(AtomicBool::new(false));
    let scroll = ScrollPlan { by_itself: scroll.by_itself && screengrabcraft_capture::scroll::supported(), ..scroll };
    let by_itself = Arc::new(AtomicBool::new(kind == Kind::Scrolling && scroll.by_itself));
    let ink = crate::ink::SharedInk::default();
    let marks = ink.clone();
    let (s, c, p, l, z, b) = (stop.clone(), cancel.clone(), progress.clone(), lost.clone(), paused.clone(), by_itself.clone());
    let handle = std::thread::Builder::new()
        .name(format!("{kind:?}").to_lowercase())
        .spawn(move || {
            let out = match kind {
                Kind::Gif => gif(monitor, area, fps, max_secs, &s, &c, &z, &p, &marks, &wake),
                Kind::Scrolling => {
                    let flags = Flags { stop: &s, progress: &p, lost: &l, by_itself: &b };
                    scrolling(monitor, area, middle(desktop), scroll, &c, &flags, &wake)
                }
                Kind::Video | Kind::Production => Err("a video is started with start_video".to_string()),
            };
            wake.request_repaint();
            out
        })
        .map_err(|e| e.to_string())?;
    Ok(Recording {
        kind,
        begun: Arc::new(Mutex::new(Some(Instant::now()))),
        desktop,
        stop,
        cancel,
        paused,
        paused_before: Duration::ZERO,
        paused_at: None,
        progress,
        lost,
        by_itself,
        direction: scroll.direction,
        drawable: kind == Kind::Gif && cfg!(target_os = "windows"),
        camera_full: Arc::default(),
        can_swap: false,
        ink,
        saving: Arc::default(),
        levels: Arc::default(),
        sources: Arc::default(),
        stopped: None,
        handle: Some(handle),
    })
}

/// The middle of an area of the desktop.
fn middle(r: IRect) -> (i32, i32) {
    (r.x.saturating_add((r.w / 2).min(i32::MAX as u32) as i32), r.y.saturating_add((r.h / 2).min(i32::MAX as u32) as i32))
}

fn gif(
    monitor: u32,
    area: IRect,
    fps: u32,
    max_secs: u32,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    paused: &AtomicBool,
    progress: &AtomicU32,
    ink: &crate::ink::SharedInk,
    wake: &egui::Context,
) -> Result<Output, String> {
    let dir = std::env::temp_dir().join("ScreenGrabCraft");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("recording-{}.gif", std::process::id()));
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut writer = GifWriter::new(BufWriter::new(file), area.w, area.h).map_err(|e| e.to_string())?;
    let mut grab = screengrabcraft_capture::grabber(monitor, area).map_err(|e| e.to_string())?;
    let tick = Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 30)));
    let started = Instant::now();
    let mut last = Instant::now();
    let mut due = Instant::now();
    let mut frames = 0u32;
    let limit = Duration::from_secs(u64::from(max_secs.clamp(1, 600)));
    // Paused: no frames are taken and the time doesn't count (the frame before a pause lasts as
    // long as it would have without it).
    let (mut paused_since, mut paused_total): (Option<Instant>, Duration) = (None, Duration::ZERO);
    let recorded = |since: Option<Instant>, total: Duration| started.elapsed().saturating_sub(total + since.map_or(Duration::ZERO, |p| p.elapsed()));
    while !stop.load(Ordering::SeqCst) && recorded(paused_since, paused_total) < limit {
        match (paused.load(Ordering::SeqCst), paused_since) {
            (true, None) => paused_since = Some(Instant::now()),
            (false, Some(p)) => {
                let d = p.elapsed();
                paused_total += d;
                last += d;
                paused_since = None;
            }
            _ => {}
        }
        if paused_since.is_some() {
            std::thread::sleep(tick);
            due = Instant::now();
            continue;
        }
        let at = Instant::now();
        match grab() {
            Ok(frame) if frame.width() == area.w && frame.height() == area.h => {
                let frame = crate::ink::mark_frame(ink, frame);
                let delay = at.duration_since(last).as_millis().min(u128::from(u32::MAX)) as u32;
                // A frame left out only makes the one before last longer.
                if writer.offer(frame, if frames == 0 { 0 } else { delay }).map_err(|e| e.to_string())? {
                    last = at;
                    frames += 1;
                    progress.store(frames, Ordering::SeqCst);
                    wake.request_repaint();
                }
            }
            Ok(_) => log::warn!("a frame of the wrong size was left out"),
            Err(e) => log::warn!("a frame could not be captured: {e}"),
        }
        // On a steady beat: what a frame took comes off the wait for the next.
        due = (due + tick).max(Instant::now());
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    // Stopped while paused: the pause doesn't count either.
    if let Some(p) = paused_since {
        last += p.elapsed();
    }
    let (_, n) = writer.finish(at_least(last.elapsed()).as_millis().min(u128::from(u32::MAX)) as u32).map_err(|e| e.to_string())?;
    if cancel.load(Ordering::SeqCst) || n == 0 {
        let _ = std::fs::remove_file(&path);
        return Ok(Output::Cancelled);
    }
    Ok(Output::Gif(path, n))
}

fn at_least(d: Duration) -> Duration {
    d.max(Duration::from_millis(100))
}

/// What a scrolling capture tells the service as it goes, and is told.
struct Flags<'a> {
    stop: &'a AtomicBool,
    /// The picture's height so far.
    progress: &'a AtomicU32,
    /// Frames in a row that could not be joined.
    lost: &'a AtomicU32,
    /// Whether it's scrolling by itself just now.
    by_itself: &'a AtomicBool,
}

/// How often a scrolling capture takes a frame.
const SCROLL_TICK: Duration = Duration::from_millis(120);
/// How long scrolling by itself waits before the first turn of the wheel: the overlay gone, the
/// controls up.
const SCROLL_SETTLE: Duration = Duration::from_millis(400);

fn scrolling(
    monitor: u32,
    area: IRect,
    over: (i32, i32),
    plan: ScrollPlan,
    cancel: &AtomicBool,
    flags: &Flags,
    wake: &egui::Context,
) -> Result<Output, String> {
    let mut grabber = screengrabcraft_capture::grabber(monitor, area).map_err(|e| e.to_string())?;
    let mut grab = move || grabber().map_err(|e| e.to_string());
    let mut turn = move |t: i32, across: bool| {
        if across { screengrabcraft_capture::scroll::sideways(over, t) } else { screengrabcraft_capture::scroll::wheel(over, t) }
    };
    log::info!("scrolling capture {:?}: {}×{} px, at most {} px long", plan.direction, area.w, area.h, plan.longest);
    if plan.by_itself {
        std::thread::sleep(SCROLL_SETTLE);
    }
    let wheel: Option<&mut dyn FnMut(i32, bool) -> Result<(), String>> = if plan.by_itself { Some(&mut turn) } else { None };
    let s = scroll_frames(&mut grab, wheel, plan.direction, plan.longest, SCROLL_TICK, flags, &|| wake.request_repaint());
    if cancel.load(Ordering::SeqCst) {
        return Ok(Output::Cancelled);
    }
    s.finish().map(Output::Picture).ok_or_else(|| "nothing was captured".to_string())
}

/// A scrolling capture's frames of a page that goes `direction`: one from `grab` every `tick`,
/// joined to the picture, until it's stopped, `longest` long, or as long as a picture gets. With a
/// `wheel` (a turn, and whether it's the sideways wheel) it scrolls by itself as [`Pacer`] says,
/// and stops at the end of the page; where the page doesn't move (or the wheel can't be turned,
/// or a page that goes any way is at its end) it's left to the owner, and `by_itself` says so.
fn scroll_frames(
    grab: &mut dyn FnMut() -> Result<Raster, String>,
    mut wheel: Option<&mut dyn FnMut(i32, bool) -> Result<(), String>>,
    direction: ScrollDirection,
    longest: u32,
    tick: Duration,
    flags: &Flags,
    wake: &dyn Fn(),
) -> Stitcher {
    let mut s = Stitcher::toward(direction, longest);
    let mut pacer = Pacer::toward(direction, longest);
    let by_hand = |pacer: &mut Pacer, why: &str| {
        log::info!("scrolling by hand: {why}");
        pacer.hand_over();
        flags.by_itself.store(false, Ordering::SeqCst);
        wake();
    };
    if wheel.is_none() {
        pacer.hand_over();
        flags.by_itself.store(false, Ordering::SeqCst);
    }
    while !flags.stop.load(Ordering::SeqCst) {
        let at = Instant::now();
        match grab() {
            Ok(frame) => {
                let step = s.push(frame);
                match step {
                    Step::Scrolled(_) | Step::Started => {
                        flags.progress.store(s.length(), Ordering::SeqCst);
                        flags.lost.store(0, Ordering::SeqCst);
                        wake();
                    }
                    Step::Lost => {
                        flags.lost.fetch_add(1, Ordering::SeqCst);
                        wake();
                    }
                    Step::Full | Step::Unchanged | Step::WrongSize => {}
                }
                match pacer.after(step, s.length()) {
                    Next::Wheel(t) => {
                        let across = pacer.sideways();
                        if let Some(turn) = wheel.as_mut()
                            && let Err(e) = turn(t, across)
                        {
                            by_hand(&mut pacer, &e);
                            wheel = None;
                        }
                    }
                    Next::Wait => {}
                    Next::ByHand if pacer.has_moved() => by_hand(&mut pacer, "the end of the page: the owner scrolls on, any way"),
                    Next::ByHand => by_hand(&mut pacer, "the wheel doesn't move the area"),
                    Next::Stop(end) => {
                        log::info!("scrolling capture done ({end:?}): {} px", s.length());
                        break;
                    }
                }
            }
            Err(e) => log::warn!("a frame could not be captured: {e}"),
        }
        if let Some(rest) = tick.checked_sub(at.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    s
}

/// What of the screen a video recording shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Part of one monitor, in its pixels (an area dragged out, a window, a fixed size).
    Part { monitor: u32, area: IRect },
    /// One monitor, whole.
    Monitor { monitor: u32 },
    /// Every monitor (by id, and where it is on the desktop), put together in one picture of
    /// `size`.
    All { monitors: Vec<(u32, IRect)>, size: (u32, u32) },
    /// None: the camera and the sound only.
    Off,
}

/// The largest an all-screens recording is: the monitors' pictures are made smaller to fit, so
/// each frame is put together and written in time.
pub const ALL_SCREENS_MAX: (u32, u32) = (3840, 2160);

/// The desktop that holds every monitor, and the size an all-screens recording of it is made at.
pub fn all_screens_size(rects: &[IRect]) -> Option<(IRect, (u32, u32))> {
    let desktop = rects.iter().copied().reduce(IRect::union)?;
    if desktop.is_empty() {
        return None;
    }
    Some((desktop, compose::fit(desktop.w, desktop.h, ALL_SCREENS_MAX.0, ALL_SCREENS_MAX.1)))
}

/// Which of the monitors the Recorder means: see [`MonitorChoice::pick`]; the main one when it
/// names none or none like it is connected.
pub fn chosen_monitor<'a>(choice: Option<&MonitorChoice>, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    let main = monitors.iter().find(|m| m.primary).or(monitors.first());
    let Some(c) = choice else { return main };
    let list: Vec<(&str, i32, i32)> = monitors.iter().map(|m| (m.name.as_str(), m.rect.x, m.rect.y)).collect();
    c.pick(&list).and_then(|i| monitors.get(i)).or(main)
}

/// What a Video Production recording is of, from the Recorder's choices, and the part of the
/// desktop its control window is placed by. `chosen` is the overlay's answer for an area chosen on
/// the screen (Region, Window, Fixed size): the monitor, the area in its pixels and on the desktop.
pub fn production_screen(r: &RecorderOptions, monitors: &[Monitor], chosen: Option<(u32, IRect, IRect)>) -> Result<(Screen, IRect), String> {
    let main = monitors.iter().find(|m| m.primary).or(monitors.first()).map(|m| m.rect).unwrap_or_default();
    if !r.screen {
        return Ok((Screen::Off, main));
    }
    match r.area {
        RecordArea::Region | RecordArea::Window | RecordArea::Fixed => {
            let (monitor, area, desktop) = chosen.ok_or("no area was chosen")?;
            if area.is_empty() {
                return Err("the area is empty".to_string());
            }
            Ok((Screen::Part { monitor, area }, desktop))
        }
        RecordArea::Screen => {
            let m = chosen_monitor(r.monitor.as_ref(), monitors).ok_or("no monitor was found")?;
            Ok((Screen::Monitor { monitor: m.id }, m.rect))
        }
        RecordArea::AllScreens => match monitors {
            [] => Err("no monitor was found".to_string()),
            [one] => Ok((Screen::Monitor { monitor: one.id }, one.rect)),
            _ => {
                let rects: Vec<IRect> = monitors.iter().map(|m| m.rect).collect();
                let (_, size) = all_screens_size(&rects).ok_or("the monitors cover nothing")?;
                Ok((Screen::All { monitors: monitors.iter().map(|m| (m.id, m.rect)).collect(), size }, main))
            }
        },
    }
}

/// Every monitor's picture put together in one picture of `size`, each where it is on `desktop`
/// (made smaller or larger to fit its place). What no monitor covers is black. None for an
/// empty or too large size.
pub fn compose_screens(parts: &[(IRect, &Raster)], desktop: IRect, size: (u32, u32)) -> Option<Raster> {
    let (w, h) = size;
    if w == 0 || h == 0 || desktop.is_empty() {
        return None;
    }
    let len = screengrabcraft_model::raster::checked_len(w, h).ok()?;
    let mut out = [0u8, 0, 0, 255].repeat(len / 4);
    let fx = f64::from(w) / f64::from(desktop.w.max(1));
    let fy = f64::from(h) / f64::from(desktop.h.max(1));
    let place = |v: f64, from: i32, f: f64, max: u32| ((v - f64::from(from)) * f).round().clamp(0.0, f64::from(max));
    let row_bytes = w as usize * 4;
    for (rect, pic) in parts {
        let x0 = place(f64::from(rect.x), desktop.x, fx, w);
        let y0 = place(f64::from(rect.y), desktop.y, fy, h);
        let x1 = place(rect.right() as f64, desktop.x, fx, w);
        let y1 = place(rect.bottom() as f64, desktop.y, fy, h);
        if x1 <= x0 || y1 <= y0 || pic.width() == 0 || pic.height() == 0 {
            continue;
        }
        let (tw, th) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let resized;
        let src: &Raster = if (pic.width(), pic.height()) == (tw, th) {
            pic
        } else {
            let Some(r) = compose::scale(pic, tw, th) else { continue };
            resized = r;
            &resized
        };
        let (x0, y0) = (x0 as usize, y0 as usize);
        for (y, row) in src.pixels().chunks_exact(tw as usize * 4).enumerate() {
            let at = (y0 + y) * row_bytes + x0 * 4;
            if let Some(dst) = out.get_mut(at..at + row.len()) {
                dst.copy_from_slice(row);
            }
        }
    }
    Raster::new(w, h, out).ok()
}

/// What a video recording is to do.
pub struct VideoPlan {
    pub kind: Kind,
    pub screen: Screen,
    /// The part of the desktop the control window is placed by.
    pub desktop: IRect,
    pub fps: u32,
    pub max_secs: u32,
    pub options: VideoOptions,
    /// Record Video: the MP4 to make (the recording itself goes to the temporary folder).
    /// Video Production: the recording file, which the editor opens.
    pub out: PathBuf,
    /// Record Video: the largest the MP4 is made.
    pub max_size: (u32, u32),
    /// When it was started, in local time, for the recording file.
    pub created: String,
}

/// Starts a video recording.
pub fn start_video(plan: VideoPlan, wake: egui::Context) -> Result<Recording, String> {
    let r = Recording {
        kind: plan.kind,
        begun: Arc::default(),
        desktop: plan.desktop,
        stop: Arc::default(),
        cancel: Arc::default(),
        paused: Arc::default(),
        paused_before: Duration::ZERO,
        paused_at: None,
        progress: Arc::default(),
        lost: Arc::default(),
        by_itself: Arc::default(),
        direction: ScrollDirection::default(),
        ink: crate::ink::SharedInk::default(),
        drawable: cfg!(target_os = "windows") && matches!(plan.screen, Screen::Part { .. } | Screen::Monitor { .. }),
        camera_full: Arc::default(),
        can_swap: plan.options.camera && !matches!(plan.screen, Screen::Off),
        saving: Arc::default(),
        levels: Arc::default(),
        sources: Arc::default(),
        stopped: None,
        handle: None,
    };
    let (stop, cancel, progress, saving, levels, sources, begun) =
        (r.stop.clone(), r.cancel.clone(), r.progress.clone(), r.saving.clone(), r.levels.clone(), r.sources.clone(), r.begun.clone());
    let paused = r.paused.clone();
    let ink = r.ink.clone();
    let camera_full = r.camera_full.clone();
    let handle = std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            let swaps = Mutex::new(Swaps::default());
            let shared = Shared {
                stop: &stop,
                cancel: &cancel,
                paused: &paused,
                progress: &progress,
                saving: &saving,
                levels: &levels,
                sources: &sources,
                begun: &begun,
                ink: &ink,
                camera_full: &camera_full,
                swaps: &swaps,
                wake: &wake,
            };
            let out = video(&plan, &shared);
            wake.request_repaint();
            out
        })
        .map_err(|e| e.to_string())?;
    Ok(Recording { handle: Some(handle), ..r })
}

struct Shared<'a> {
    stop: &'a AtomicBool,
    cancel: &'a AtomicBool,
    paused: &'a AtomicBool,
    progress: &'a AtomicU32,
    saving: &'a AtomicU32,
    levels: &'a [AtomicU32; 2],
    sources: &'a Mutex<Vec<String>>,
    /// When the recording really began.
    begun: &'a Mutex<Option<Instant>>,
    /// What the owner draws on the screen, drawn into the screen's frames.
    ink: &'a crate::ink::SharedInk,
    /// The owner's switch for the camera full screen, and the stretches it was on.
    camera_full: &'a AtomicBool,
    swaps: &'a Mutex<Swaps>,
    wake: &'a egui::Context,
}

/// The stretches the camera filled the picture (the owner's switch on), in the recording's time
/// (µs, the pauses left out, as the camera's pictures are placed): they become the recording's
/// edits, which the video editor can change.
#[derive(Clone, Debug, Default, PartialEq)]
struct Swaps {
    done: Vec<[u64; 2]>,
    /// The one going on, since when.
    since: Option<u64>,
}

impl Swaps {
    /// Follows the switch, at `now` in the recording.
    fn follow(&mut self, on: bool, now: u64) {
        match (on, self.since) {
            (true, None) => self.since = Some(now),
            (false, Some(from)) => {
                if now > from && self.done.len() < screengrabcraft_media::timeline::MAX_CAMERA_FULL {
                    self.done.push([from, now]);
                }
                self.since = None;
            }
            _ => {}
        }
    }

    /// Those so far, the one going on to the end of the recording.
    fn so_far(&self) -> Vec<[u64; 2]> {
        let mut v = self.done.clone();
        v.extend(self.since.map(|s| [s, u64::MAX]));
        v
    }

    /// All of them, the one going on ended at `end`.
    fn end(&mut self, end: u64) -> Vec<[u64; 2]> {
        self.follow(false, end);
        std::mem::take(&mut self.done)
    }
}

/// The note left in the settings folder while a video records: its recording's file. A
/// recording that ends (kept, thrown away, or failed) takes it away; one cut short (the service
/// or the computer went down) leaves it, and the service finds the recording when it starts again
/// ([`cut_short`]).
const UNDER_WAY: &str = "recording-under-way.txt";

/// The largest note read back.
const UNDER_WAY_MAX: u64 = 64 * 1024;

fn under_way_note() -> Option<PathBuf> {
    if screengrabcraft_desktop::paths::no_prefs() {
        return None;
    }
    screengrabcraft_desktop::paths::settings_dir().map(|d| d.join(UNDER_WAY))
}

/// The recording under way, noted for as long as this lives.
struct UnderWay(Option<PathBuf>);

impl UnderWay {
    fn note(file: &std::path::Path, created: &str) -> UnderWay {
        UnderWay::note_at(under_way_note().filter(|_| screengrabcraft_desktop::paths::ensure_settings_dir().is_some()), file, created)
    }

    /// [`UnderWay::note`] in the note `note` (none: nowhere).
    fn note_at(note: Option<PathBuf>, file: &std::path::Path, created: &str) -> UnderWay {
        if let Some(n) = &note {
            // Its file, and when it was started (for its name if it's kept), a line each.
            let text = format!("{}\n{}\n", file.to_string_lossy(), created.replace(char::is_control, " "));
            if let Err(e) = screengrabcraft_desktop::store::write_atomic(n, text.as_bytes()) {
                log::warn!("the recording couldn't be noted as under way: {e}");
            }
        }
        UnderWay(note)
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        if let Some(n) = &self.0 {
            let _ = std::fs::remove_file(n);
        }
    }
}

/// The recording a crash cut short, if the last one was (its note is read and taken away):
/// Record Video's, in the temporary folder, is moved to `captures` (as "Recording cut short …"),
/// so what was recorded is kept; Video Production's is where it was. None when there's none.
pub fn cut_short(captures: &std::path::Path) -> Option<PathBuf> {
    cut_short_from(&under_way_note()?, &std::env::temp_dir().join("ScreenGrabCraft"), captures)
}

/// [`cut_short`] from the note `note`, Record Video's recordings being kept in `temp`.
fn cut_short_from(note: &std::path::Path, temp: &std::path::Path, captures: &std::path::Path) -> Option<PathBuf> {
    let size = std::fs::metadata(note).ok()?.len();
    let text = (size <= UNDER_WAY_MAX).then(|| std::fs::read_to_string(note).ok()).flatten();
    let _ = std::fs::remove_file(note);
    let text = text?;
    let mut lines = text.lines();
    let file = PathBuf::from(lines.next()?.trim());
    let is_recording = file.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(recording::EXT));
    if !is_recording || !file.is_file() {
        return None;
    }
    if file.parent() != Some(temp) {
        return Some(file);
    }
    // Its name: when it was started, as far as it's safe in a file name.
    let created: String = lines
        .next()
        .unwrap_or_default()
        .chars()
        .take(40)
        .map(|c| match c {
            ':' => '.',
            'T' => ' ',
            c => c,
        })
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ' '))
        .collect();
    let name = if created.is_empty() { "Recording cut short".to_string() } else { format!("Recording cut short {created}") };
    std::fs::create_dir_all(captures).ok()?;
    let to = crate::app::free_path(captures, &name, recording::EXT);
    if std::fs::rename(&file, &to).is_err() {
        std::fs::copy(&file, &to).ok()?;
        let _ = std::fs::remove_file(&file);
    }
    Some(to)
}

/// The edits Record Video's MP4 is made with: every track whole, the camera full screen where
/// it was switched on.
fn made_with(rec: &recording::Recording, full: Vec<[u64; 2]>) -> Timeline {
    let mut tl = Timeline::new(rec);
    tl.camera_full = full;
    tl
}

impl Shared<'_> {
    fn note(&self, text: String) {
        if let Ok(mut s) = self.sources.lock() {
            s.push(text);
        }
    }

    fn begin(&self, at: Instant) {
        if let Ok(mut b) = self.begun.lock() {
            *b = Some(at);
        }
        self.wake.request_repaint();
    }
}

/// The stretches a recording was paused, as times since it began: what fell in them is left out,
/// and what came after is moved back by them, so the recording runs on without a gap.
#[derive(Clone, Debug, Default, PartialEq)]
struct Pauses {
    done: Vec<(Duration, Duration)>,
    /// The pause going on, since when.
    since: Option<Duration>,
}

/// A time as sound samples (per channel) at the recording's rate.
fn to_samples(d: Duration) -> u64 {
    (d.as_micros() as u64).saturating_mul(u64::from(audio::RATE)) / 1_000_000
}

impl Pauses {
    /// Follows the pause switch, at `now` (since the recording began).
    fn follow(&mut self, paused: bool, now: Duration) {
        match (paused, self.since) {
            (true, None) => self.since = Some(now),
            (false, Some(from)) => {
                self.done.push((from, now.max(from)));
                self.since = None;
            }
            _ => {}
        }
    }

    /// Time paused up to `now`.
    fn total(&self, now: Duration) -> Duration {
        let done: Duration = self.done.iter().map(|(a, b)| b.saturating_sub(*a)).sum();
        done + self.since.map_or(Duration::ZERO, |s| now.saturating_sub(s))
    }

    /// Where something from `t` goes in the recording; None if it came while paused.
    fn place(&self, t: Duration) -> Option<Duration> {
        let mut before = Duration::ZERO;
        for &(a, b) in &self.done {
            if t >= b {
                before += b.saturating_sub(a);
            } else if t >= a {
                return None;
            }
        }
        if self.since.is_some_and(|s| t >= s) {
            return None;
        }
        Some(t.saturating_sub(before))
    }

    /// Sound from sample `first` (`channels` interleaved) with what came while paused left out,
    /// in pieces, each where it goes in the recording.
    fn place_sound(&self, first: u64, samples: &[i16], channels: usize) -> Vec<(u64, Vec<i16>)> {
        let ch = channels.max(1);
        let end = first.saturating_add((samples.len() / ch) as u64);
        let mut spans: Vec<(u64, u64)> = self.done.iter().map(|&(a, b)| (to_samples(a), to_samples(b))).collect();
        if let Some(s) = self.since {
            spans.push((to_samples(s), u64::MAX));
        }
        let piece = |from: u64, to: u64| -> Vec<i16> {
            let (a, b) = (((from - first) as usize).saturating_mul(ch), ((to - first) as usize).saturating_mul(ch));
            samples.get(a..b.min(samples.len())).map(<[i16]>::to_vec).unwrap_or_default()
        };
        let (mut out, mut cursor, mut shift) = (Vec::new(), first, 0u64);
        for (a, b) in spans {
            if b <= cursor {
                shift = shift.saturating_add(b.saturating_sub(a));
                continue;
            }
            if a >= end {
                break;
            }
            if a > cursor {
                out.push((cursor.saturating_sub(shift), piece(cursor, a)));
            }
            shift = shift.saturating_add(b.saturating_sub(a));
            cursor = b.max(cursor);
            if cursor >= end {
                break;
            }
        }
        if cursor < end {
            out.push((cursor.saturating_sub(shift), piece(cursor, end)));
        }
        out.retain(|(_, s)| !s.is_empty());
        out
    }
}

/// What the writer thread is handed.
enum Item {
    Screen(u64, Raster),
    /// A camera's picture: its track, when, the JPEG.
    Camera(u8, u64, Vec<u8>),
    Sound(u8, SoundBlock),
    Pointer(pointer::Sample),
    PointerShape(Box<pointer::Shape>),
    Key(screengrabcraft_media::keys::Press),
}

/// How often the keys are looked at while recording: often enough that no shortcut is missed.
const KEYS_EVERY: Duration = Duration::from_millis(12);
/// The most shortcuts waiting to be written.
const KEYS_WAITING: usize = 10_000;

/// The shortcuts pressed while a Video Production recording runs (only shortcuts, never what's
/// typed: see `screengrabcraft_capture::keys`), watched on a thread of their own, kept in the
/// recording and nowhere else (nothing of them is logged).
struct KeysFeed {
    seen: Arc<Mutex<Vec<(Duration, String)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl KeysFeed {
    /// Starts watching the keys; none where the system can't say which are down.
    fn start(started: Instant) -> Option<KeysFeed> {
        if !screengrabcraft_capture::keys::available() {
            return None;
        }
        let seen: Arc<Mutex<Vec<(Duration, String)>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (out, halt) = (seen.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("keys".into())
            .spawn(move || {
                let mut watch = screengrabcraft_capture::keys::Watch::default();
                while !halt.load(Ordering::SeqCst) {
                    if let Some(held) = screengrabcraft_capture::keys::held() {
                        let made = watch.step(&held);
                        if !made.is_empty()
                            && let Ok(mut v) = out.lock()
                        {
                            let at = started.elapsed();
                            for keys in made {
                                if v.len() < KEYS_WAITING {
                                    v.push((at, keys));
                                }
                            }
                        }
                    }
                    std::thread::sleep(KEYS_EVERY);
                }
            })
            .ok()?;
        Some(KeysFeed { seen, stop, thread: Some(thread) })
    }

    /// What was pressed since the last look, handed to the writer (what came while paused left
    /// out).
    fn pass_on(&mut self, tx: &std::sync::mpsc::Sender<Item>, pauses: &Pauses) {
        let seen = self.seen.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
        for (at, keys) in seen {
            if let Some(pts) = pauses.place(at) {
                let _ = tx.send(Item::Key(screengrabcraft_media::keys::Press { t: pts.as_micros() as u64, keys }));
            }
        }
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for KeysFeed {
    /// However the recording ends, the watcher does.
    fn drop(&mut self) {
        self.end();
    }
}

/// How often the pointer is looked at while recording: often enough that no click is missed.
const POINTER_EVERY: Duration = Duration::from_millis(16);
/// A pointer that isn't moving is still written this often.
const POINTER_IDLE: Duration = Duration::from_millis(250);

/// What the pointer's watcher has seen, each with when (since the recording began).
type Seen = Arc<Mutex<Vec<(Duration, mouse::PointerState)>>>;

/// The mouse pointer while a recording runs: watched on a thread of its own, its place worked
/// out in the video's pixels, its pictures handed over the first time each shows.
struct PointerFeed {
    seen: Seen,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    place: PointerPlace,
    shapes: mouse::Shapes,
    /// The pointers seen: each one's number in the recording (0: no picture, an arrow is drawn).
    known: std::collections::HashMap<u64, u16>,
}

/// Desktop pixels to the video's: `(x - origin) * scale - shift`; and how much larger than its
/// file's size the system draws a pointer there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PointerPlace {
    origin: (f64, f64),
    scale: (f64, f64),
    shift: (f64, f64),
    grown: f32,
}

impl PointerPlace {
    /// For a recording of `screen` (made `size` large); none if the screen isn't recorded, or
    /// its monitor isn't among `monitors`.
    fn of(screen: &Screen, size: (u32, u32), monitors: &[Monitor]) -> Option<PointerPlace> {
        let find = |id: &u32| monitors.iter().find(|m| m.id == *id);
        let corner = |r: IRect| (f64::from(r.x), f64::from(r.y));
        let ratio = |r: IRect, size: (u32, u32)| (f64::from(size.0) / f64::from(r.w.max(1)), f64::from(size.1) / f64::from(r.h.max(1)));
        match screen {
            Screen::Off => None,
            Screen::Part { monitor, area } => {
                let m = find(monitor)?;
                // A Retina display's picture has more pixels than the desktop has points.
                let d = if cfg!(target_os = "macos") { f64::from(m.scale.max(1.0)) } else { 1.0 };
                Some(PointerPlace { origin: corner(m.rect), scale: (d, d), shift: (f64::from(area.x), f64::from(area.y)), grown: m.scale.max(1.0) })
            }
            Screen::Monitor { monitor } => {
                let m = find(monitor)?;
                Some(PointerPlace { origin: corner(m.rect), scale: ratio(m.rect, size), shift: (0.0, 0.0), grown: m.scale.max(1.0) })
            }
            Screen::All { monitors: all, size } => {
                let rects: Vec<IRect> = all.iter().map(|(_, r)| *r).collect();
                let (desktop, _) = all_screens_size(&rects)?;
                let s = ratio(desktop, *size);
                let dpi = monitors.iter().find(|m| m.primary).map_or(1.0, |m| m.scale.max(1.0));
                Some(PointerPlace { origin: corner(desktop), scale: s, shift: (0.0, 0.0), grown: dpi * s.0 as f32 })
            }
        }
    }

    /// A place on the desktop, in the video's pixels.
    fn video(&self, x: i32, y: i32) -> (f32, f32) {
        let vx = (f64::from(x) - self.origin.0) * self.scale.0 - self.shift.0;
        let vy = (f64::from(y) - self.origin.1) * self.scale.1 - self.shift.1;
        (vx as f32, vy as f32)
    }
}

impl PointerFeed {
    /// Starts watching the pointer for a recording of `screen` (none if it isn't recorded).
    fn start(screen: &Screen, size: (u32, u32), started: Instant) -> Option<PointerFeed> {
        let place = PointerPlace::of(screen, size, &screengrabcraft_capture::monitors().ok()?)?;
        let seen: Seen = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (out, halt) = (seen.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("pointer".into())
            .spawn(move || {
                let mut last: Option<(Duration, mouse::PointerState)> = None;
                while !halt.load(Ordering::SeqCst) {
                    let at = started.elapsed();
                    if let Some(now) = mouse::state() {
                        // Only what changed, and now and then while it's still.
                        let news = last.is_none_or(|(t, was)| was != now || at.saturating_sub(t) >= POINTER_IDLE);
                        if news {
                            last = Some((at, now));
                            if let Ok(mut v) = out.lock()
                                && v.len() < 100_000
                            {
                                v.push((at, now));
                            }
                        }
                    }
                    std::thread::sleep(POINTER_EVERY);
                }
            })
            .ok()?;
        Some(PointerFeed { seen, stop, thread: Some(thread), place, shapes: mouse::Shapes::find(), known: Default::default() })
    }

    /// What was seen since the last look, handed to the writer: what came while paused left
    /// out, a pointer's picture before the first sample that shows it.
    fn pass_on(&mut self, tx: &std::sync::mpsc::Sender<Item>, pauses: &Pauses) {
        let seen = self.seen.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
        for (at, st) in seen {
            let Some(pts) = pauses.place(at) else { continue };
            let shape = match self.known.get(&st.shape) {
                Some(id) => *id,
                None => {
                    let next = (self.known.values().filter(|id| **id != 0).count() + 1) as u16;
                    let id = match self.shapes.picture(st.shape).and_then(|p| shape_of(&p, next, self.place.grown)) {
                        Some(s) if usize::from(next) < pointer::MAX_SHAPES => {
                            let id = s.id;
                            let _ = tx.send(Item::PointerShape(Box::new(s)));
                            id
                        }
                        _ => 0,
                    };
                    if self.known.len() < 4096 {
                        self.known.insert(st.shape, id);
                    }
                    id
                }
            };
            let (x, y) = self.place.video(st.x, st.y);
            let mut flags = 0u8;
            for (on, bit) in [(st.visible, pointer::SHOWING), (st.left, pointer::LEFT), (st.right, pointer::RIGHT), (st.middle, pointer::MIDDLE)] {
                if on {
                    flags |= bit;
                }
            }
            let _ = tx.send(Item::Pointer(pointer::Sample { t: pts.as_micros() as u64, x, y, flags, shape }));
        }
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PointerFeed {
    /// However the recording ends, the watcher does.
    fn drop(&mut self) {
        self.end();
    }
}

/// A pointer's picture as the recording keeps it, drawn `grown` times its file's size.
fn shape_of(p: &mouse::PointerPicture, id: u16, grown: f32) -> Option<pointer::Shape> {
    let pic = Raster::new(p.width, p.height, p.rgba.clone()).ok()?;
    // The picture may be larger than it's drawn (to stay sharp): its hot spot is in its pixels.
    let nominal = (p.nominal as f32 * grown.clamp(0.25, 8.0)).round().clamp(8.0, 256.0) as u16;
    Some(pointer::Shape { id, hot: (p.hot.0 as u16, p.hot.1 as u16), nominal, pic })
}

/// Screen pictures waiting to be written, at most (a slow disk loses pictures, not memory).
const WAITING: usize = 8;

/// How long a camera may send nothing before the owner is told.
const CAMERA_SILENT: Duration = Duration::from_secs(5);
/// How long a camera may send nothing while its own microphone records before it's let go: some
/// cameras send no video while their own microphone records (Windows' own camera reader gets none
/// either). The voice is kept; the camera is let go of, so it isn't held.
const OWN_MIC_SILENT: Duration = Duration::from_secs(4);
/// What the note about such a camera says, to know it again.
const BLOCKED_BY_ITS_MIC: &str = "sends no video while its own microphone records";
/// What the note about a microphone that heard nothing at all says.
const MIC_SILENT: &str =
    "recorded only silence. In Windows Settings, Privacy & security, Microphone, let desktop apps use the microphone, and check it isn't muted";

/// The sound devices and the cameras a recording asked for, those that started.
struct Devices {
    system: Option<AudioCapture>,
    /// Each microphone and its track, the first one first.
    mics: Vec<Mic>,
    /// Each camera and its track, the first one first.
    cameras: Vec<Cam>,
    /// How long before the recording began the cameras were started (their pictures' times count
    /// from then).
    camera_lead: Duration,
}

/// A microphone being recorded: its track, and how much it has heard.
struct Mic {
    id: u8,
    capture: AudioCapture,
    heard: Heard,
}

/// A camera being recorded: its track, and when its last picture came.
struct Cam {
    id: u8,
    capture: CameraCapture,
    /// Pictures since the recording began.
    pictures: u32,
    /// When its last picture came (it started before the recording did).
    last_picture: Duration,
    /// Whether the owner was told it sends nothing.
    told: bool,
}

/// The tracks of a recording: the screen, the computer's sound, the first microphone and the first
/// camera as they always were, then each further microphone and camera.
const SCREEN_TRACK: u8 = 0;
const SYSTEM_TRACK: u8 = 1;
const MIC_TRACKS: [u8; screengrabcraft_model::settings::MOST_MICROPHONES] = [2, 4, 5, 6];
const CAMERA_TRACKS: [u8; screengrabcraft_model::settings::MOST_CAMERAS] = [3, 7, 8, 9];

/// How long the camera's first picture is waited for before a recording begins: a camera takes
/// a second or two to start sending, and a recording begun meanwhile has none at its start.
const CAMERA_WARM_UP: Duration = Duration::from_secs(5);

/// What to tell the owner, once a recording is over, about a camera or a microphone it asked for
/// and didn't get (during it, only a mark on its controls says so): a title and a line.
pub fn missing_after(r: &Recording) -> Option<(String, String)> {
    missing_from(&r.sources.lock().ok()?.clone())
}

fn missing_from(notes: &[String]) -> Option<(String, String)> {
    if notes.iter().any(|n| n.contains(BLOCKED_BY_ITS_MIC)) {
        return Some((
            "The camera sent no video".to_string(),
            "It sends none while its own microphone records. Choose another microphone.".to_string(),
        ));
    }
    let why = |prefix: &str| notes.iter().find(|n| n.starts_with(prefix)).map(|n| n.split_once(": ").map_or(n.as_str(), |(_, w)| w).to_string());
    if let Some(m) = notes.iter().find(|n| n.contains(MIC_SILENT))
        && why("No camera").is_none()
    {
        return Some(("The microphone heard nothing".to_string(), m.split_once(": ").map_or(m.as_str(), |(_, w)| w).to_string()));
    }
    match (why("No camera"), why("No microphone")) {
        (Some(c), Some(m)) => Some(("No camera or microphone was recorded".to_string(), format!("Camera: {c}. Microphone: {m}"))),
        (Some(c), None) => Some(("The camera sent no pictures".to_string(), c)),
        (None, Some(m)) => Some(("No microphone was recorded".to_string(), m)),
        (None, None) => None,
    }
}

/// The cameras the recording asked for, by number (none: the first camera found), each once:
/// those found, in order.
fn camera_numbers(asked: &[Option<u32>], found: &[(u32, String)]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for a in asked {
        if let Some(i) = a.or_else(|| found.first().map(|c| c.0))
            && !out.contains(&i)
        {
            out.push(i);
        }
    }
    out
}

/// The recording's cameras, those it asked for, started (their pictures timed from `from`), each
/// in a helper program of its own (so ending it lets that camera go), with its track.
fn open_cameras(o: &VideoOptions, from: Instant, s: &Shared) -> Vec<Cam> {
    let asked = o.cameras();
    if asked.is_empty() {
        return Vec::new();
    }
    let numbers = camera_numbers(&asked, &camera::cameras());
    if numbers.is_empty() {
        s.note("No camera was found".to_string());
    }
    let mut out = Vec::new();
    for (i, id) in numbers.into_iter().zip(CAMERA_TRACKS) {
        match CameraCapture::start(i, from) {
            Ok(c) => {
                log::info!("recording the camera {}", c.name);
                out.push(Cam { id, capture: c, pictures: 0, last_picture: Duration::ZERO, told: false });
            }
            Err(e) => {
                log::warn!("no camera: {e}");
                s.note(format!("No camera: {e}"));
            }
        }
    }
    out
}

/// The sound devices a recording asked for, started (their sound numbered from `started`), with
/// its cameras, started already. A microphone that turns out to be one already started (the
/// system's default, chosen again by name) is recorded once.
fn open_devices(o: &VideoOptions, started: Instant, s: &Shared, cameras: Vec<Cam>, camera_lead: Duration) -> Devices {
    let system = if o.system_sound && audio::system_sound_supported() {
        AudioCapture::start(AudioSource::SystemSound(o.system_sound_name.clone()), started)
            .inspect(|c| log::info!("recording the computer's sound from {}", c.name))
            .map_err(|e| s.note(format!("No computer sound: {e}")))
            .ok()
    } else {
        None
    };
    let mut mics: Vec<Mic> = Vec::new();
    let mut ids = MIC_TRACKS.into_iter();
    for name in o.microphones() {
        match AudioCapture::start(AudioSource::Microphone(name), started) {
            Ok(c) if mics.iter().any(|m| m.capture.name == c.name) => {
                log::info!("the microphone {} was chosen twice: it's recorded once", c.name);
                let _ = c.stop();
            }
            Ok(c) => {
                let Some(id) = ids.next() else {
                    let _ = c.stop();
                    break;
                };
                log::info!("recording the microphone {}", c.name);
                mics.push(Mic { id, capture: c, heard: Heard::default() });
            }
            Err(e) => s.note(format!("No microphone: {e}")),
        }
    }
    Devices { system, mics, cameras, camera_lead }
}

/// When in the recording a camera picture belongs (its time counts from before the recording
/// began, by `lead`); None for one from before it began, or from while it was paused.
fn camera_pts(f: &camera::CameraFrame, lead: Duration, pauses: &Pauses) -> Option<u64> {
    f.at.checked_sub(lead).and_then(|t| pauses.place(t)).map(|t| t.as_micros() as u64)
}

fn video(plan: &VideoPlan, s: &Shared) -> Result<Output, String> {
    let file_path = match plan.kind {
        Kind::Production => plan.out.clone(),
        _ => {
            let dir = std::env::temp_dir().join("ScreenGrabCraft");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir.join(format!("recording-{}.{}", std::process::id(), recording::EXT))
        }
    };
    // The cameras first, and their first pictures waited for: a camera takes a second or two to
    // start sending, and a recording begun meanwhile has no camera at its start.
    let warming = Instant::now();
    let cameras = open_cameras(&plan.options, warming, s);
    let warm = first_frames(&cameras, s.stop, CAMERA_WARM_UP);
    for (c, w) in cameras.iter().zip(&warm) {
        match w {
            Some(_) => log::info!("the camera {} sent its first picture after {} ms", c.capture.name, warming.elapsed().as_millis()),
            None => log::warn!("the camera {} sent no picture in {} s; recording without waiting longer", c.capture.name, CAMERA_WARM_UP.as_secs()),
        }
    }
    // The recording begins now: its clock, the sound (placed by the clock), the screen.
    let started = Instant::now();
    s.begin(started);
    let mut d = open_devices(&plan.options, started, s, cameras, started.saturating_duration_since(warming));
    let mut screen = ScreenSource::open(&plan.screen)?;
    if screen.is_none() && d.system.is_none() && d.mics.is_empty() && d.cameras.is_empty() {
        let why = s.sources.lock().map(|v| v.join("; ")).unwrap_or_default();
        return Err(if why.is_empty() { "nothing was chosen to record".to_string() } else { format!("nothing could be recorded: {why}") });
    }
    let mut streams = Vec::with_capacity(2 + d.mics.len() + d.cameras.len());
    if let Some(src) = &screen {
        let (width, height) = src.size;
        streams.push(StreamInfo { id: SCREEN_TRACK, kind: StreamKind::Screen, name: String::new(), width, height, channels: 0 });
    }
    if let Some(a) = &d.system {
        streams.push(StreamInfo { id: SYSTEM_TRACK, kind: StreamKind::SystemSound, name: a.name.clone(), width: 0, height: 0, channels: a.channels });
        s.note("Computer sound".to_string());
    }
    for m in &d.mics {
        let a = &m.capture;
        streams.push(StreamInfo { id: m.id, kind: StreamKind::Microphone, name: a.name.clone(), width: 0, height: 0, channels: a.channels });
        s.note(format!("Microphone: {}", a.name));
    }
    // Each camera's latest picture from before the recording began opens its track; its size is
    // its pictures' (without the screen, the first camera's is the video's).
    for (c, first) in d.cameras.iter().zip(&warm) {
        let (width, height) = first.as_ref().map_or((640, 480), |f| (f.width.max(2), f.height.max(2)));
        streams.push(StreamInfo { id: c.id, kind: StreamKind::Camera, name: c.capture.name.clone(), width, height, channels: 0 });
        s.note(format!("Camera: {}", c.capture.name));
    }
    let header = Header { version: 1, created: plan.created.clone(), fps: plan.fps, streams };
    let file = std::fs::File::create(&file_path).map_err(|e| format!("{}: {e}", file_path.display()))?;
    // Noted until it ends here, so a crash doesn't lose it (see `cut_short`).
    let _under_way = UnderWay::note(&file_path, &plan.created);
    let mut writer = RecordingWriter::new(BufWriter::new(file), &header).map_err(|e| e.to_string())?;
    // The cameras' look chosen in the Recorder (mirrored, a border): the recording starts with it
    // as its edits, which the video editor can change.
    let camera_ids: Vec<u8> = d.cameras.iter().map(|c| c.id).collect();
    if let Some(look) = camera_look(&plan.options, &camera_ids) {
        writer.edit(&look).map_err(|e| e.to_string())?;
    }
    let (tx, rx) = std::sync::mpsc::channel::<Item>();
    let waiting = Arc::new(AtomicUsize::new(0));
    let w = waiting.clone();
    let write_thread = std::thread::Builder::new()
        .name("video-writer".into())
        .spawn(move || -> Result<RecordingWriter<BufWriter<std::fs::File>>, String> {
            let mut writer = writer;
            for item in rx {
                let r = match item {
                    Item::Screen(pts, pic) => {
                        w.fetch_sub(1, Ordering::SeqCst);
                        writer.video_frame(0, pts, &pic)
                    }
                    Item::Camera(id, pts, jpeg) => writer.jpeg_frame(id, pts, &jpeg),
                    Item::Sound(stream, b) => writer.audio(stream, b.first, &b.samples),
                    Item::Pointer(s) => writer.pointer(&s),
                    Item::PointerShape(s) => writer.pointer_shape(&s),
                    Item::Key(p) => writer.key_press(&p),
                };
                r.map_err(|e| e.to_string())?;
            }
            Ok(writer)
        })
        .map_err(|e| e.to_string())?;
    for (c, first) in d.cameras.iter().zip(warm) {
        if let Some(f) = first {
            let _ = tx.send(Item::Camera(c.id, 0, f.jpeg));
        }
    }
    // Record Video: the MP4 is made as the recording goes, two seconds at a time.
    let live = match (&screen, plan.kind) {
        (Some(src), Kind::Video) => start_live(plan, src.size, &d),
        _ => None,
    };
    let feeding = AtomicBool::new(true);
    let mut pauses = Pauses::default();
    // The mouse pointer, kept apart from the pictures (drawn on the video after).
    let mut pointer_feed = screen.as_ref().and_then(|src| PointerFeed::start(&plan.screen, src.size, started));
    // The shortcuts pressed, to show on the video (Video Production, when asked for).
    let mut keys_feed = (plan.kind == Kind::Production && plan.options.keys && screen.is_some()).then(|| KeysFeed::start(started)).flatten();
    let camera_recorded = !d.cameras.is_empty();
    let (frames, live) = std::thread::scope(|scope| {
        let feeder = live.map(|(ex, cancel)| scope.spawn(|| feed_live(ex, cancel, &file_path, &feeding, s.swaps)));
        let feeds = Feeds { pointer: pointer_feed.as_mut(), keys: keys_feed.as_mut() };
        let frames = record_screen(plan, s, &mut d, &tx, &waiting, started, screen.as_mut(), &mut pauses, feeds);
        feeding.store(false, Ordering::SeqCst);
        let live = feeder.and_then(|h| h.join().ok()).flatten();
        (frames, live)
    });
    // Stopped while paused: the pause ends where the recording does.
    let end = started.elapsed();
    pauses.follow(false, end);
    let duration = end.saturating_sub(pauses.total(end)).as_micros() as u64;
    // The camera full screen switched on and off: its stretches, the last one ended here.
    let full = if camera_recorded { s.swaps.lock().map(|mut w| w.end(duration)).unwrap_or_default() } else { Vec::new() };
    if let Some(p) = &mut pointer_feed {
        p.end();
        p.pass_on(&tx, &pauses);
    }
    if let Some(k) = &mut keys_feed {
        k.end();
        k.pass_on(&tx, &pauses);
    }
    // What the devices still hold, then they're let go (each camera's light goes off).
    if let Some(a) = d.system {
        let ch = a.channels;
        send_sound(&tx, SYSTEM_TRACK, a.stop(), &pauses, ch);
    }
    for m in d.mics {
        let ch = m.capture.channels;
        send_sound(&tx, m.id, m.capture.stop(), &pauses, ch);
    }
    for c in d.cameras {
        for f in c.capture.stop() {
            if let Some(pts) = camera_pts(&f, d.camera_lead, &pauses) {
                let _ = tx.send(Item::Camera(c.id, pts, f.jpeg));
            }
        }
    }
    drop(tx);
    let mut writer = write_thread.join().map_err(|_| "the recording stopped unexpectedly".to_string())??;
    // The stretches the camera filled the picture become its edits, with the cameras' look.
    if !full.is_empty() {
        let mut edits = camera_look(&plan.options, &camera_ids).unwrap_or_default();
        edits.camera_full = full.clone();
        writer.edit(&edits).map_err(|e| e.to_string())?;
        log::info!("the camera filled the picture {} time(s)", full.len());
    }
    writer.finish(duration).map_err(|e| e.to_string())?;
    if s.cancel.load(Ordering::SeqCst) || frames.is_err() {
        let _ = std::fs::remove_file(&file_path);
        return frames.map(|_| Output::Cancelled);
    }
    if plan.kind == Kind::Production {
        return Ok(Output::Production(file_path));
    }
    // Record Video: the rest of the MP4 is made, then the recording goes.
    s.saving.store(1, Ordering::SeqCst);
    s.wake.request_repaint();
    let made = match live {
        Some((ex, cancel)) => finish_live(ex, &cancel, &file_path, s, full),
        None => make_mp4(plan, &file_path, s, full),
    };
    let _ = std::fs::remove_file(&file_path);
    if s.cancel.load(Ordering::SeqCst) {
        return Ok(Output::Cancelled);
    }
    made.map(|d| Output::Video(plan.out.clone(), d))
}

/// The edits a recording of the cameras `cameras` (their tracks, the first one first) starts with
/// for the look the owner chose (mirrored, a border), every camera alike, each other one in a
/// corner of its own; none when they're as the cameras send them. Only the cameras' places are in
/// them: the tracks are filled in whole when the recording is opened.
fn camera_look(o: &VideoOptions, cameras: &[u8]) -> Option<Timeline> {
    let border = o.camera_border.min(screengrabcraft_model::settings::CAMERA_BORDER_MAX);
    if cameras.is_empty() || (!o.camera_mirror && border == 0) {
        return None;
    }
    let look = |mut c: screengrabcraft_media::timeline::CameraLayout| {
        c.mirror = o.camera_mirror;
        c.border = f32::from(border) / 100.0;
        c.border_color = o.camera_border_color;
        c
    };
    let mut tl = Timeline::default();
    tl.camera = look(tl.camera);
    tl.cameras = cameras
        .iter()
        .skip(1)
        .enumerate()
        .map(|(rank, &stream)| screengrabcraft_media::timeline::OtherCamera {
            source: 0,
            stream,
            layout: look(screengrabcraft_media::timeline::other_camera_layout(rank)),
        })
        .collect();
    Some(tl)
}

/// How much sound came, for the log and to tell a microphone that heard nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Heard {
    /// Samples (all channels).
    samples: usize,
    /// The loudest, 0 to 32767.
    peak: u16,
}

impl Heard {
    fn add(&mut self, other: Heard) {
        self.samples = self.samples.saturating_add(other.samples);
        self.peak = self.peak.max(other.peak);
    }

    /// Seconds of it, at `channels`.
    fn secs(&self, channels: u8) -> f64 {
        self.samples as f64 / f64::from(channels.max(1)) / f64::from(audio::RATE)
    }

    /// Only silence: nothing at all, not even the hiss every microphone hears (Windows hands
    /// silence to programs it doesn't let use the microphone).
    fn silent(&self) -> bool {
        self.samples > 0 && self.peak <= 1
    }
}

/// Hands sound to the writer, what came while paused left out; how much came.
fn send_sound(tx: &std::sync::mpsc::Sender<Item>, id: u8, blocks: Vec<SoundBlock>, pauses: &Pauses, channels: u8) -> Heard {
    let mut h = Heard::default();
    for b in blocks {
        h.samples = h.samples.saturating_add(b.samples.len());
        h.peak = h.peak.max(b.samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0));
        for (first, samples) in pauses.place_sound(b.first, &b.samples, usize::from(channels)) {
            let _ = tx.send(Item::Sound(id, SoundBlock { first, samples }));
        }
    }
    h
}

/// Each camera's latest picture once every one has sent one, waited for up to `wait` (so their
/// sizes are known before the recording file is begun); none for a camera that sent none by then.
fn first_frames(cameras: &[Cam], stop: &AtomicBool, wait: Duration) -> Vec<Option<camera::CameraFrame>> {
    let until = Instant::now() + wait;
    let mut got: Vec<Option<camera::CameraFrame>> = vec![None; cameras.len()];
    loop {
        for (c, g) in cameras.iter().zip(got.iter_mut()) {
            if let Some(f) = c.capture.take().pop() {
                *g = Some(f);
            }
        }
        if got.iter().all(Option::is_some) || Instant::now() >= until || stop.load(Ordering::SeqCst) {
            return got;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Where a recording's screen pictures come from, and their size.
struct ScreenSource {
    grab: Grab,
    size: (u32, u32),
    /// Pictures that couldn't be had, lately (so the log isn't flooded).
    failures: u32,
}

enum Grab {
    /// Part of a monitor, or all of one.
    One(screengrabcraft_capture::Grabber),
    /// Every monitor: each one's grabber, where it is on the desktop and its last picture, and
    /// the desktop they make up.
    All(Vec<(screengrabcraft_capture::Grabber, IRect, Option<Raster>)>, IRect),
}

impl ScreenSource {
    /// None when the screen isn't recorded.
    fn open(screen: &Screen) -> Result<Option<ScreenSource>, String> {
        let source = |grab, size| Some(ScreenSource { grab, size, failures: 0 });
        match screen {
            Screen::Off => Ok(None),
            Screen::Part { monitor, area } => {
                let g = screengrabcraft_capture::grabber(*monitor, *area).map_err(|e| e.to_string())?;
                Ok(source(Grab::One(g), (area.w, area.h)))
            }
            Screen::Monitor { monitor } => {
                let mut g = screengrabcraft_capture::monitor_grabber(*monitor).map_err(|e| e.to_string())?;
                // Its size is its picture's (a Retina display has more pixels than points).
                let first = g().map_err(|e| e.to_string())?;
                Ok(source(Grab::One(g), (first.width(), first.height())))
            }
            Screen::All { monitors, size } => {
                let rects: Vec<IRect> = monitors.iter().map(|(_, r)| *r).collect();
                let (desktop, _) = all_screens_size(&rects).ok_or("the monitors cover nothing")?;
                let mut parts = Vec::with_capacity(monitors.len());
                for (id, rect) in monitors {
                    match screengrabcraft_capture::monitor_grabber(*id) {
                        Ok(g) => parts.push((g, *rect, None)),
                        Err(e) => log::warn!("a monitor is left out of the recording: {e}"),
                    }
                }
                if parts.is_empty() {
                    return Err("no monitor could be recorded".to_string());
                }
                Ok(source(Grab::All(parts, desktop), *size))
            }
        }
    }

    /// The next picture, at its size; none when there's none this time.
    fn grab(&mut self) -> Option<Raster> {
        let size = self.size;
        let mut failed = Vec::new();
        let pic = match &mut self.grab {
            Grab::One(g) => match g() {
                Ok(pic) if (pic.width(), pic.height()) == size => Some(pic),
                // The monitor changed its resolution: the picture is fitted to the video.
                Ok(pic) => compose::scale(&pic, size.0, size.1),
                Err(e) => {
                    failed.push(e.to_string());
                    None
                }
            },
            Grab::All(parts, desktop) => {
                // A monitor that can't be had this time shows what it showed last.
                for (g, _, last) in parts.iter_mut() {
                    match g() {
                        Ok(pic) => *last = Some(pic),
                        Err(e) => failed.push(e.to_string()),
                    }
                }
                let pics: Vec<(IRect, &Raster)> = parts.iter().filter_map(|(_, r, last)| last.as_ref().map(|p| (*r, p))).collect();
                if pics.is_empty() { None } else { compose_screens(&pics, *desktop, size) }
            }
        };
        if let Some(e) = failed.first() {
            if self.failures.is_multiple_of(100) {
                log::warn!("a picture could not be captured: {e}");
            }
            self.failures = self.failures.saturating_add(1);
        } else {
            self.failures = 0;
        }
        pic
    }
}

/// What's watched beside the screen while recording: the pointer, and the shortcuts pressed.
struct Feeds<'a> {
    pointer: Option<&'a mut PointerFeed>,
    keys: Option<&'a mut KeysFeed>,
}

/// The screen on a steady beat (if it's recorded), with the devices' sound and pictures passed on
/// as they come, the pause switch followed (`pauses`). The number of screen pictures taken, or
/// why there were none.
#[allow(clippy::too_many_arguments)]
fn record_screen(
    plan: &VideoPlan,
    s: &Shared,
    d: &mut Devices,
    tx: &std::sync::mpsc::Sender<Item>,
    waiting: &AtomicUsize,
    started: Instant,
    mut screen: Option<&mut ScreenSource>,
    pauses: &mut Pauses,
    mut feeds: Feeds<'_>,
) -> Result<u32, String> {
    let tick = Duration::from_secs_f64(1.0 / f64::from(plan.fps.clamp(5, 30)));
    let limit = Duration::from_secs(u64::from(plan.max_secs.max(1)));
    let mut due = Instant::now();
    let mut frames = 0u32;
    // How much sound came, and how loud, for the log and to tell a microphone that heard nothing.
    let mut system = Heard::default();
    let system_ch = d.system.as_ref().map_or(1, |a| a.channels);
    // The time recorded (pauses don't count) is what the limit is on.
    while !s.stop.load(Ordering::SeqCst) && started.elapsed().saturating_sub(pauses.total(started.elapsed())) < limit {
        let at = started.elapsed();
        pauses.follow(s.paused.load(Ordering::SeqCst), at);
        // While paused the screen isn't taken; the devices go on, and what they send is left out.
        let place = pauses.place(at);
        // The camera full screen, switched on or off now (nothing changes while paused).
        if let Some(pts) = place
            && let Ok(mut w) = s.swaps.lock()
        {
            w.follow(s.camera_full.load(Ordering::SeqCst), pts.as_micros() as u64);
        }
        if let Some(p) = feeds.pointer.as_deref_mut() {
            p.pass_on(tx, pauses);
        }
        if let Some(k) = feeds.keys.as_deref_mut() {
            k.pass_on(tx, pauses);
        }
        if let Some(pts) = place
            && let Some(pic) = screen.as_deref_mut().and_then(ScreenSource::grab)
        {
            let pic = crate::ink::mark_frame(s.ink, pic);
            if waiting.load(Ordering::SeqCst) < WAITING {
                waiting.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(Item::Screen(pts.as_micros() as u64, pic));
                frames += 1;
                s.progress.store(frames, Ordering::SeqCst);
            } else {
                log::warn!("a video picture was left out: the disk is behind");
            }
        }
        if let Some(a) = &d.system {
            system.add(send_sound(tx, SYSTEM_TRACK, a.take(), pauses, system_ch));
            s.levels[0].store(a.level().to_bits(), Ordering::Relaxed);
        }
        // The controls show the loudest microphone.
        let mut loudest = 0f32;
        for m in &mut d.mics {
            let ch = m.capture.channels;
            m.heard.add(send_sound(tx, m.id, m.capture.take(), pauses, ch));
            loudest = loudest.max(m.capture.level());
        }
        if !d.mics.is_empty() {
            s.levels[1].store(loudest.to_bits(), Ordering::Relaxed);
        }
        // Each camera's pictures; one that started but sends nothing is said so, once; one held
        // up by its own microphone is let go of (the voice matters more), and said so.
        let mut let_go = Vec::new();
        for (k, c) in d.cameras.iter_mut().enumerate() {
            for f in c.capture.take() {
                // Any still on their way from before the recording began are left out, and any
                // from while it's paused.
                if f.at >= d.camera_lead {
                    c.pictures = c.pictures.saturating_add(1);
                    c.last_picture = at;
                }
                if let Some(pts) = camera_pts(&f, d.camera_lead, pauses) {
                    let _ = tx.send(Item::Camera(c.id, pts, f.jpeg));
                }
            }
            let silent = at.saturating_sub(c.last_picture);
            let name = &c.capture.name;
            let own_mic = d.mics.iter().any(|m| camera::is_own_microphone(&m.capture.name, name));
            if own_mic && silent >= OWN_MIC_SILENT {
                // Some cameras stop sending video once their own microphone records (Windows' own
                // camera reader gets none either). The voice is kept: the camera is let go of
                // (its own program ended, so it isn't held), and the owner is told.
                log::warn!("the camera {name} sends no pictures while its own microphone records: the voice is kept and the camera let go of");
                s.note(format!("No camera: {name} {BLOCKED_BY_ITS_MIC}. Choose another microphone to record both"));
                let_go.push(k);
            } else if !c.told && silent >= CAMERA_SILENT {
                c.told = true;
                log::warn!("the camera {name} has sent no pictures for {} s ({} before)", silent.as_secs(), c.pictures);
                match c.capture.trouble() {
                    Some(why) => s.note(format!("No camera pictures from {name}: {why}")),
                    None if c.pictures > 0 => s.note(format!("No camera pictures: {name} stopped sending them")),
                    None => s.note(format!("No camera pictures: {name} has sent none (is another program using it?)")),
                }
            }
        }
        for k in let_go.into_iter().rev() {
            if k < d.cameras.len() {
                let old = d.cameras.remove(k);
                let _ = std::thread::Builder::new().name("camera let go".into()).spawn(move || old.capture.abandon());
            }
        }
        s.wake.request_repaint_after(Duration::from_millis(250));
        due = (due + tick).max(Instant::now());
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    // What came, so a recording missing its camera or its sound can be told from the log.
    let loud = |h: &Heard| f64::from(h.peak) / 32767.0;
    let cameras: Vec<String> = d.cameras.iter().map(|c| c.pictures.to_string()).collect();
    let mics: Vec<String> = d.mics.iter().map(|m| format!("{:.1} s (loudest {:.3})", m.heard.secs(m.capture.channels), loud(&m.heard))).collect();
    log::info!(
        "recorded {:.1} s: {frames} screen pictures, camera pictures [{}], microphones [{}], {:.1} s of computer sound (loudest {:.3})",
        started.elapsed().as_secs_f64(),
        cameras.join(", "),
        mics.join(", "),
        system.secs(system_ch),
        loud(&system)
    );
    // A microphone that heard nothing at all: Windows hands programs silence when it doesn't let
    // them use the microphone.
    for m in &d.mics {
        if m.heard.silent() && m.heard.secs(m.capture.channels) >= 2.0 {
            log::warn!("the microphone {} recorded only silence", m.capture.name);
            s.note(format!("No microphone sound: {} {MIC_SILENT}", m.capture.name));
        }
    }
    if screen.is_some() && frames == 0 {
        return Err("nothing could be recorded".to_string());
    }
    Ok(frames)
}

/// The MP4 started as the recording starts (none if it can't be: it's then made after).
fn start_live(plan: &VideoPlan, size: (u32, u32), d: &Devices) -> Option<(Exporter, Arc<AtomicBool>)> {
    let settings = ExportSettings { max_width: plan.max_size.0, max_height: plan.max_size.1, fps: plan.fps, ..ExportSettings::default() };
    // Only AV1 is made as it's recorded; an MP4 every player opens (H.264, on Windows) is made
    // from the recording when it stops.
    if settings.codec != Codec::Av1 {
        return None;
    }
    let (w, h) = compose::fit(size.0, size.1, settings.max_width, settings.max_height);
    let with_sound = d.system.is_some() || !d.mics.is_empty();
    let cancel = Arc::new(AtomicBool::new(false));
    match Exporter::new(&plan.out, w, h, with_sound, settings, cancel.clone()) {
        Ok(ex) => Some((ex, cancel)),
        Err(e) => {
            log::warn!("the video will be made after the recording: {e}");
            None
        }
    }
}

/// While recording: every second, what's been written is read again and every stretch it
/// has got past is made. None if that went wrong (the video is then made after).
fn feed_live(
    mut ex: Exporter,
    cancel: Arc<AtomicBool>,
    file: &std::path::Path,
    feeding: &AtomicBool,
    swaps: &Mutex<Swaps>,
) -> Option<(Exporter, Arc<AtomicBool>)> {
    let mut next = Instant::now() + Duration::from_secs(1);
    while feeding.load(Ordering::SeqCst) {
        if Instant::now() < next {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        next = Instant::now() + Duration::from_secs(1);
        let Ok(rec) =
            FileSource::open(file).map_err(|e| e.to_string()).and_then(|f| recording::Recording::open(Box::new(f)).map_err(|e| e.to_string()))
        else {
            continue;
        };
        let rec = Arc::new(rec);
        let full = swaps.lock().map(|w| w.so_far()).unwrap_or_default();
        let tl = Arc::new(made_with(&rec, full));
        // Half a second's margin: the sound comes in a little after the pictures.
        let ready = rec.duration_us.saturating_sub(500_000);
        if let Err(e) = ex.feed(rec, tl, ready) {
            log::warn!("the video will be made after the recording: {e}");
            return None;
        }
    }
    Some((ex, cancel))
}

/// The recording is over: the stretches not made yet are made, and the MP4 is put in place.
fn finish_live(ex: Exporter, cancel: &AtomicBool, file: &std::path::Path, s: &Shared, full: Vec<[u64; 2]>) -> Result<u64, String> {
    let source = FileSource::open(file).map_err(|e| e.to_string())?;
    let rec = Arc::new(recording::Recording::open(Box::new(source)).map_err(|e| e.to_string())?);
    let tl = Arc::new(made_with(&rec, full));
    let progress = AtomicU32::new(0);
    let done = std::thread::scope(|scope| {
        let relay = scope.spawn(|| {
            while s.saving.load(Ordering::SeqCst) != 0 {
                if s.cancel.load(Ordering::SeqCst) {
                    cancel.store(true, Ordering::SeqCst);
                    break;
                }
                let p = progress.load(Ordering::SeqCst);
                if p >= 1000 {
                    break;
                }
                s.saving.store(p + 1, Ordering::SeqCst);
                s.wake.request_repaint();
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let r = ex.finish(rec, tl, &progress);
        progress.store(1000, Ordering::SeqCst);
        let _ = relay.join();
        r
    })
    .map_err(|e| e.to_string())?;
    Ok(done.duration_us)
}

/// Record Video's MP4, made from the recording file. How long it is, in µs.
fn make_mp4(plan: &VideoPlan, file_path: &std::path::Path, s: &Shared, full: Vec<[u64; 2]>) -> Result<u64, String> {
    let source = FileSource::open(file_path).map_err(|e| e.to_string())?;
    let rec = Arc::new(recording::Recording::open(Box::new(source)).map_err(|e| e.to_string())?);
    let tl = made_with(&rec, full);
    let settings = ExportSettings { max_width: plan.max_size.0, max_height: plan.max_size.1, fps: plan.fps, ..ExportSettings::default() };
    // The export counts 0 to 1000; the control window reads it + 1 (0 is "not saving").
    let progress = AtomicU32::new(0);
    let done = std::thread::scope(|scope| {
        let relay = scope.spawn(|| {
            while s.saving.load(Ordering::SeqCst) != 0 && !s.cancel.load(Ordering::SeqCst) {
                let p = progress.load(Ordering::SeqCst);
                if p >= 1000 {
                    break;
                }
                s.saving.store(p + 1, Ordering::SeqCst);
                s.wake.request_repaint();
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let r = export::export(rec, &tl, &plan.out, settings, &progress, s.cancel);
        progress.store(1000, Ordering::SeqCst);
        let _ = relay.join();
        r
    })
    .map_err(|e| e.to_string())?;
    Ok(done.duration_us)
}

#[cfg(test)]
mod tests {
    use screengrabcraft_model::Color;

    use super::*;

    /// A made-up page `rows` long, every row its own, seen through an area of 64 × 90 from `top`.
    fn page_view(top: u32) -> Raster {
        let (w, h) = (64u32, 90u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = top + y;
                px.extend_from_slice(&[(r.wrapping_mul(2_654_435_761) >> 9) as u8, (r * 3 + x * 5) as u8, (x * 11) as u8, 255]);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    fn flags<'a>(stop: &'a AtomicBool, progress: &'a AtomicU32, lost: &'a AtomicU32, by_itself: &'a AtomicBool) -> Flags<'a> {
        Flags { stop, progress, lost, by_itself }
    }

    /// The scrolling capture's loop on a made-up page the wheel scrolls (never the owner's
    /// windows): it turns the wheel, joins the frames and stops by itself at the end of the page.
    #[test]
    fn a_scrolling_capture_scrolls_a_page_by_itself_to_its_end() {
        let top = std::cell::Cell::new(0u32);
        let end = 700u32;
        let turns = std::cell::Cell::new(0u32);
        let mut grab = || -> Result<Raster, String> { Ok(page_view(top.get())) };
        let mut wheel = |t: i32, across: bool| -> Result<(), String> {
            assert!(!across, "the wheel down the page");
            turns.set(turns.get() + 1);
            // 45 rows a notch, as a browser might.
            let moved = (i64::from(top.get()) + i64::from(t) * 45 / 120).clamp(0, i64::from(end));
            top.set(moved as u32);
            Ok(())
        };
        let (stop, progress, lost, by_itself) = (AtomicBool::new(false), AtomicU32::new(0), AtomicU32::new(0), AtomicBool::new(true));
        let f = flags(&stop, &progress, &lost, &by_itself);
        let s = scroll_frames(&mut grab, Some(&mut wheel), ScrollDirection::Down, 60_000, Duration::ZERO, &f, &|| {});
        let out = s.finish().unwrap();
        assert_eq!(out.height(), 90 + end, "the whole page");
        assert_eq!(progress.load(Ordering::SeqCst), 90 + end);
        assert!(by_itself.load(Ordering::SeqCst), "it scrolled by itself all the way");
        assert!(turns.get() > end / 45, "{} turns", turns.get());
        for y in [0, 345, 789] {
            let p = out.pixel(7, y).unwrap();
            let want = page_view(y).pixel(7, 0).unwrap();
            assert_eq!(p, want, "row {y}");
        }
    }

    /// A page the wheel doesn't move is left to the owner, who scrolls it; the longest picture
    /// still stops it.
    #[test]
    fn a_page_the_wheel_doesnt_move_is_scrolled_by_hand() {
        let frame = std::cell::Cell::new(0u32);
        // Nothing moves for a while, whatever the wheel does; then the owner scrolls 30 rows a frame.
        let mut grab = || -> Result<Raster, String> {
            frame.set(frame.get() + 1);
            Ok(page_view(frame.get().saturating_sub(20) * 30))
        };
        let mut wheel = |_t: i32, _across: bool| -> Result<(), String> { Ok(()) };
        let (stop, progress, lost, by_itself) = (AtomicBool::new(false), AtomicU32::new(0), AtomicU32::new(0), AtomicBool::new(true));
        let f = flags(&stop, &progress, &lost, &by_itself);
        let s = scroll_frames(&mut grab, Some(&mut wheel), ScrollDirection::Down, 400, Duration::ZERO, &f, &|| {});
        assert!(!by_itself.load(Ordering::SeqCst), "handed over to the owner");
        assert!((400..430).contains(&s.length()), "stopped at the longest: {}", s.length());
        // A wheel that can't be turned hands over too, and Done stops it.
        let mut broken = |_t: i32, _across: bool| -> Result<(), String> { Err("no wheel here".to_string()) };
        let mut still = || -> Result<Raster, String> { Ok(page_view(0)) };
        by_itself.store(true, Ordering::SeqCst);
        let stopper = std::thread::scope(|sc| {
            sc.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::SeqCst);
            });
            scroll_frames(&mut still, Some(&mut broken), ScrollDirection::Right, 400, Duration::from_millis(1), &f, &|| {})
        });
        assert!(!by_itself.load(Ordering::SeqCst));
        assert_eq!(stopper.length(), 64, "across: as wide as the area");
    }

    /// A made-up wide page, every column its own, seen through an area of 64 × 90 from `left`.
    fn wide_view(left: u32) -> Raster {
        let (w, h) = (64u32, 90u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let c = left + x;
                px.extend_from_slice(&[(c.wrapping_mul(2_654_435_761) >> 9) as u8, (c * 3 + y * 5) as u8, (y * 11) as u8, 255]);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    /// Right and left across a made-up page (never the owner's windows): it turns the sideways
    /// wheel the way the page goes and stops at its edge, the picture reading straight across.
    #[test]
    fn a_scrolling_capture_scrolls_a_wide_page_right_or_left_by_itself() {
        let end = 500u32;
        for (direction, start, way) in [(ScrollDirection::Right, 0, 1), (ScrollDirection::Left, end, -1)] {
            let left = std::cell::Cell::new(start);
            let mut grab = || -> Result<Raster, String> { Ok(wide_view(left.get())) };
            let mut wheel = |t: i32, across: bool| -> Result<(), String> {
                assert!(across, "{direction:?}: the sideways wheel");
                assert_eq!(t.signum(), way, "{direction:?}: {t}");
                // 40 columns a notch.
                left.set((i64::from(left.get()) + i64::from(t) * 40 / 120).clamp(0, i64::from(end)) as u32);
                Ok(())
            };
            let (stop, progress, lost, by_itself) = (AtomicBool::new(false), AtomicU32::new(0), AtomicU32::new(0), AtomicBool::new(true));
            let f = flags(&stop, &progress, &lost, &by_itself);
            let s = scroll_frames(&mut grab, Some(&mut wheel), direction, 60_000, Duration::ZERO, &f, &|| {});
            assert!(by_itself.load(Ordering::SeqCst), "{direction:?}: by itself all the way");
            assert_eq!(progress.load(Ordering::SeqCst), 64 + end, "{direction:?}");
            let out = s.finish().unwrap();
            assert_eq!((out.width(), out.height()), (64 + end, 90), "{direction:?}");
            for x in [0, 300, 563] {
                assert_eq!(out.pixel(x, 7), wide_view(x).pixel(0, 7), "{direction:?} column {x}");
            }
        }
    }

    /// A page that goes any way is scrolled down by itself to its end, then the owner scrolls it
    /// across, and the picture grows that way too.
    #[test]
    fn a_page_that_goes_any_way_is_scrolled_down_then_by_hand() {
        let (w, h) = (64u32, 90u32);
        let pos = std::cell::Cell::new((0u32, 0u32));
        let frames = std::cell::Cell::new(0u32);
        let at_end = std::cell::Cell::new(None::<u32>);
        // A page 300 rows down, as wide as you like: every pixel its own.
        let view = |x0: u32, y0: u32| {
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let v = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519)).rotate_left(13).wrapping_mul(3_266_489_917);
                    px.extend_from_slice(&[v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]);
                }
            }
            Raster::new(w, h, px).unwrap()
        };
        let (stop, progress, lost, by_itself) = (AtomicBool::new(false), AtomicU32::new(0), AtomicU32::new(0), AtomicBool::new(true));
        let mut grab = || -> Result<Raster, String> {
            frames.set(frames.get() + 1);
            // Once it hands over, the owner scrolls right 30 columns a frame, then presses Done.
            if !by_itself.load(Ordering::SeqCst) {
                let start = at_end.get().unwrap_or(frames.get());
                at_end.set(Some(start));
                let since = frames.get() - start;
                pos.set(((since * 30).min(120), pos.get().1));
                if since > 8 {
                    stop.store(true, Ordering::SeqCst);
                }
            }
            let (x, y) = pos.get();
            Ok(view(x, y))
        };
        let mut wheel = |t: i32, across: bool| -> Result<(), String> {
            assert!(!across && t > 0, "down the page by itself");
            let (x, y) = pos.get();
            pos.set((x, (i64::from(y) + i64::from(t) * 40 / 120).clamp(0, 300) as u32));
            Ok(())
        };
        let f = flags(&stop, &progress, &lost, &by_itself);
        let s = scroll_frames(&mut grab, Some(&mut wheel), ScrollDirection::Any, 60_000, Duration::ZERO, &f, &|| {});
        assert!(!by_itself.load(Ordering::SeqCst), "left to the owner at the end of the page");
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (w + 120, h + 300));
        assert_eq!(out.pixel(5, 5), view(5, 5).pixel(0, 0), "the top of the page");
        assert_eq!(out.pixel(w + 119, h + 299), view(w + 119, h + 299).pixel(0, 0), "the far corner");
        assert_eq!(out.pixel(w + 100, 10).map(|c| c.a), Some(0), "never seen: see-through");
    }

    fn mon(id: u32, name: &str, rect: IRect, primary: bool) -> Monitor {
        Monitor { id, name: name.into(), rect, scale: 1.0, primary }
    }

    /// A laptop on the left of a main monitor, lower down, and a second one of the same make.
    fn desk() -> Vec<Monitor> {
        vec![
            mon(7, "DELL", IRect::new(0, 0, 2560, 1440), true),
            mon(8, "Laptop", IRect::new(-1920, 360, 1920, 1080), false),
            mon(9, "DELL", IRect::new(2560, 0, 2560, 1440), false),
        ]
    }

    #[test]
    fn the_pointer_is_placed_in_the_videos_pixels() {
        let desk = desk();
        let second = desk.iter().find(|m| !m.primary).unwrap().clone();
        // A part of the second monitor: from its corner, less where the part starts.
        let part = Screen::Part { monitor: second.id, area: IRect::new(100, 50, 640, 360) };
        let p = PointerPlace::of(&part, (640, 360), &desk).unwrap();
        assert_eq!(p.video(second.rect.x + 100, second.rect.y + 50), (0.0, 0.0));
        assert_eq!(p.video(second.rect.x + 420, second.rect.y + 230), (320.0, 180.0));
        // A whole monitor recorded at half its size: half the way along.
        let whole = Screen::Monitor { monitor: second.id };
        let p = PointerPlace::of(&whole, (second.rect.w / 2, second.rect.h / 2), &desk).unwrap();
        assert_eq!(p.video(second.rect.x + 200, second.rect.y + 100), (100.0, 50.0));
        // Every monitor: from the desktop's corner (left of the primary's, here or not).
        let all: Vec<(u32, IRect)> = desk.iter().map(|m| (m.id, m.rect)).collect();
        let rects: Vec<IRect> = all.iter().map(|(_, r)| *r).collect();
        let (desktop, size) = all_screens_size(&rects).unwrap();
        let p = PointerPlace::of(&Screen::All { monitors: all, size }, size, &desk).unwrap();
        assert_eq!(p.video(desktop.x, desktop.y), (0.0, 0.0));
        let (x, y) = p.video(desktop.x + desktop.w as i32, desktop.y + desktop.h as i32);
        assert!((x - size.0 as f32).abs() < 1.0 && (y - size.1 as f32).abs() < 1.0);
        // No screen recorded, or a monitor that's gone: no pointer.
        assert!(PointerPlace::of(&Screen::Off, (1, 1), &desk).is_none());
        assert!(PointerPlace::of(&Screen::Monitor { monitor: 999 }, (1, 1), &desk).is_none());
        // A pointer's picture drawn half as large again where the display is scaled 150 %.
        let pic = mouse::PointerPicture { width: 64, height: 64, rgba: vec![0; 64 * 64 * 4], hot: (3, 5), nominal: 32 };
        let s = shape_of(&pic, 4, 1.5).unwrap();
        assert_eq!((s.id, s.hot, s.nominal), (4, (3, 5), 48));
    }

    #[test]
    fn each_area_comes_to_its_own_plan() {
        let m = desk();
        let r = |area| RecorderOptions { area, ..RecorderOptions::default() };
        let chosen = Some((8, IRect::new(10, 20, 300, 200), IRect::new(-1910, 380, 300, 200)));
        // Chosen on the overlay: that part of that monitor.
        for area in [RecordArea::Region, RecordArea::Window, RecordArea::Fixed] {
            assert_eq!(
                production_screen(&r(area), &m, chosen),
                Ok((Screen::Part { monitor: 8, area: IRect::new(10, 20, 300, 200) }, IRect::new(-1910, 380, 300, 200))),
                "{area:?}"
            );
            assert!(production_screen(&r(area), &m, None).is_err(), "{area:?} without an area");
        }
        assert!(production_screen(&r(RecordArea::Region), &m, Some((8, IRect::new(0, 0, 0, 5), IRect::default()))).is_err());
        // Full screen: the monitor remembered, else the main one.
        let main = production_screen(&r(RecordArea::Screen), &m, None);
        assert_eq!(main, Ok((Screen::Monitor { monitor: 7 }, IRect::new(0, 0, 2560, 1440))));
        let second = RecorderOptions { monitor: Some(MonitorChoice { name: "DELL".into(), x: 2560, y: 0 }), ..r(RecordArea::Screen) };
        assert_eq!(production_screen(&second, &m, None).map(|p| p.0), Ok(Screen::Monitor { monitor: 9 }));
        let gone = RecorderOptions { monitor: Some(MonitorChoice { name: "Projector".into(), x: 9000, y: 0 }), ..r(RecordArea::Screen) };
        assert_eq!(production_screen(&gone, &m, None).map(|p| p.0), Ok(Screen::Monitor { monitor: 7 }));
        // All screens: every monitor, the desktop made to fit 3840 × 2160; its control on the main one.
        let (screen, place) = production_screen(&r(RecordArea::AllScreens), &m, None).unwrap();
        let Screen::All { monitors, size } = screen else { panic!("{screen:?}") };
        assert_eq!(monitors.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![7, 8, 9]);
        // 7040 × 1440 made 3840 × 784 (even sides).
        assert_eq!(size, (3840, 784));
        assert_eq!(place, IRect::new(0, 0, 2560, 1440));
        // One monitor: all screens is that one, whole.
        let one = vec![mon(3, "Only", IRect::new(0, 0, 1366, 768), false)];
        assert_eq!(production_screen(&r(RecordArea::AllScreens), &one, None).map(|p| p.0), Ok(Screen::Monitor { monitor: 3 }));
        assert!(production_screen(&r(RecordArea::AllScreens), &[], None).is_err());
        assert!(production_screen(&r(RecordArea::Screen), &[], None).is_err());
        // The screen off: no screen, whatever the area; the control on the main monitor.
        for area in RecordArea::ALL {
            let off = RecorderOptions { screen: false, ..r(area) };
            assert_eq!(production_screen(&off, &m, None), Ok((Screen::Off, IRect::new(0, 0, 2560, 1440))), "{area:?}");
        }
        assert_eq!(production_screen(&RecorderOptions { screen: false, ..RecorderOptions::default() }, &[], None).map(|p| p.0), Ok(Screen::Off));
    }

    #[test]
    fn all_screens_are_put_together_where_they_are() {
        let left = Raster::filled(4, 2, Color::RED).unwrap();
        let main = Raster::filled(4, 4, Color::WHITE).unwrap();
        let (l, m) = (IRect::new(-4, 2, 4, 2), IRect::new(0, 0, 4, 4));
        let (desktop, size) = all_screens_size(&[l, m]).unwrap();
        assert_eq!((desktop, size), (IRect::new(-4, 0, 8, 4), (16, 16)), "never smaller than 16 a side");
        let out = compose_screens(&[(l, &left), (m, &main)], desktop, (8, 4)).unwrap();
        assert_eq!(out.pixel(0, 2), Some(Color::RED));
        assert_eq!(out.pixel(7, 0), Some(Color::WHITE));
        assert_eq!(out.pixel(0, 0), Some(Color::BLACK), "no monitor there");
        // Made smaller: half the size, each monitor in its half.
        let out = compose_screens(&[(l, &left), (m, &main)], desktop, (4, 2)).unwrap();
        assert_eq!(out.pixel(0, 1), Some(Color::RED));
        assert_eq!(out.pixel(3, 0), Some(Color::WHITE));
        // A Retina monitor's picture (twice its points) is fitted to its place.
        let retina = Raster::filled(8, 8, Color::WHITE).unwrap();
        let out = compose_screens(&[(m, &retina)], m, (4, 4)).unwrap();
        assert!(out.pixels().as_chunks::<4>().0.iter().all(|p| *p == [255, 255, 255, 255]));
        // Nothing to make, or nonsense: none, never a panic.
        assert!(compose_screens(&[(m, &main)], m, (0, 4)).is_none());
        assert!(compose_screens(&[(m, &main)], IRect::new(0, 0, 0, 0), (4, 4)).is_none());
        assert!(compose_screens(&[(m, &main)], m, (70_000, 70_000)).is_none());
        let far = compose_screens(&[(IRect::new(9_000, 9_000, 4, 4), &main), (IRect::new(i32::MIN, 0, u32::MAX, 4), &left)], m, (4, 4));
        assert!(far.is_some());
        assert!(all_screens_size(&[]).is_none());
        let big = all_screens_size(&[IRect::new(0, 0, 3840, 2160), IRect::new(3840, 0, 3840, 2160)]).unwrap().1;
        assert!(big.0 <= ALL_SCREENS_MAX.0 && big.1 <= ALL_SCREENS_MAX.1, "{big:?}");
    }

    #[test]
    fn shortcuts_pressed_while_paused_are_left_out_and_the_rest_move_back() {
        let ms = Duration::from_millis;
        let mut p = Pauses::default();
        p.follow(true, ms(1000));
        p.follow(false, ms(3000));
        let seen: Arc<Mutex<Vec<(Duration, String)>>> = Arc::default();
        seen.lock().unwrap().extend([(ms(500), "Ctrl+C".to_string()), (ms(2000), "Enter".to_string()), (ms(3500), "Ctrl+V".to_string())]);
        let mut feed = KeysFeed { seen, stop: Arc::default(), thread: None };
        let (tx, rx) = std::sync::mpsc::channel();
        feed.pass_on(&tx, &p);
        drop(tx);
        let got: Vec<(u64, String)> = rx
            .into_iter()
            .filter_map(|i| match i {
                Item::Key(k) => Some((k.t, k.keys)),
                _ => None,
            })
            .collect();
        assert_eq!(got, vec![(500_000, "Ctrl+C".to_string()), (1_500_000, "Ctrl+V".to_string())]);
        assert!(feed.seen.lock().unwrap().is_empty(), "handed over once");
    }

    #[test]
    fn what_comes_while_paused_is_left_out_and_the_rest_moves_back() {
        let ms = Duration::from_millis;
        let mut p = Pauses::default();
        p.follow(false, ms(500));
        p.follow(true, ms(1000));
        assert_eq!(p.place(ms(900)), Some(ms(900)));
        assert_eq!(p.place(ms(1200)), None, "while paused");
        p.follow(false, ms(3000));
        assert_eq!(p.place(ms(3500)), Some(ms(1500)), "two seconds back");
        assert_eq!(p.total(ms(4000)), ms(2000));
        // Sound across the pause (mono, 0.99 s to 3.01 s): the part before it, and the part after
        // it right where the first ends.
        let (first, end) = (to_samples(ms(990)), to_samples(ms(3010)));
        let samples: Vec<i16> = (0..end - first).map(|i| (i % 1000) as i16).collect();
        let pieces = p.place_sound(first, &samples, 1);
        assert_eq!(pieces.len(), 2);
        assert_eq!((pieces[0].0, pieces[0].1.len() as u64), (first, to_samples(ms(1000)) - first));
        assert_eq!((pieces[1].0, pieces[1].1.len() as u64), (to_samples(ms(1000)), end - to_samples(ms(3000))));
        assert_eq!(pieces[1].1.first(), samples.get((to_samples(ms(3000)) - first) as usize));
        // Stereo keeps its pairs; sound wholly inside the pause is left out.
        assert!(p.place_sound(to_samples(ms(1500)), &[1, 2, 3, 4], 2).is_empty());
        assert_eq!(p.place_sound(to_samples(ms(3500)), &[1, 2, 3, 4], 2), vec![(to_samples(ms(1500)), vec![1, 2, 3, 4])]);
        // Paused again until it stops: everything from then on is left out.
        p.follow(true, ms(5000));
        assert_eq!(p.place(ms(5100)), None);
        assert_eq!(p.total(ms(6000)), ms(3000));
        assert!(p.place_sound(to_samples(ms(5500)), &[1, 2], 1).is_empty());
    }

    #[test]
    fn the_clock_stands_still_while_paused_and_scrolling_cant_be() {
        // Scrolled by hand: a test never turns the wheel over the owner's windows.
        let by_hand = ScrollPlan { by_itself: false, longest: 1000, direction: ScrollDirection::Right };
        let mut rec =
            start(Kind::Scrolling, u32::MAX, IRect::new(0, 0, 10, 10), IRect::new(0, 0, 10, 10), 10, 1, by_hand, egui::Context::default()).unwrap();
        rec.set_paused(true);
        assert!(!rec.is_paused(), "a scrolling capture isn't paused");
        assert_eq!(rec.direction, ScrollDirection::Right, "the way it goes, for its controls");
        rec.cancel();
        let off = VideoOptions {
            system_sound: false,
            system_sound_name: None,
            microphone: false,
            microphone_name: None,
            camera: false,
            camera_index: None,
            captions: false,
            keys: false,
            ..VideoOptions::default()
        };
        let plan = VideoPlan {
            kind: Kind::Production,
            screen: Screen::Off,
            desktop: IRect::new(0, 0, 10, 10),
            fps: 30,
            max_secs: 60,
            options: off,
            out: std::env::temp_dir().join(format!("sgc-paused-{}.sgvideo", std::process::id())),
            max_size: (1920, 1080),
            created: String::new(),
        };
        let mut rec = start_video(plan, egui::Context::default()).unwrap();
        // Its own start, however long a busy machine takes to get to it (set by hand, the
        // recording's worker could set it again later, under the pause).
        let asked = Instant::now();
        while rec.begun.lock().map(|b| b.is_none()).unwrap_or(true) && asked.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(rec.begun.lock().map(|b| b.is_some()).unwrap_or(false), "the recording began");
        rec.set_paused(true);
        assert!(rec.is_paused());
        let at = rec.elapsed();
        std::thread::sleep(Duration::from_millis(60));
        // Nothing moves the clock while paused, however long the sleep took.
        assert_eq!(rec.elapsed(), at, "the time shown stands still while paused");
        let before = Instant::now();
        rec.set_paused(false);
        std::thread::sleep(Duration::from_millis(40));
        // At least the time slept since it went on (a busy machine only sleeps longer), and no
        // more than the time since it was asked to.
        let gone = rec.elapsed().saturating_sub(at);
        assert!(gone >= Duration::from_millis(40) && gone <= before.elapsed(), "and goes on after: {gone:?}");
        rec.cancel();
        assert!(!rec.is_paused() || rec.stopping());
    }

    #[test]
    fn stopping_stops_the_clock_at_once() {
        let off = VideoOptions {
            system_sound: false,
            system_sound_name: None,
            microphone: false,
            microphone_name: None,
            camera: false,
            camera_index: None,
            captions: false,
            keys: false,
            ..VideoOptions::default()
        };
        let plan = VideoPlan {
            kind: Kind::Production,
            screen: Screen::Off,
            desktop: IRect::new(0, 0, 10, 10),
            fps: 30,
            max_secs: 60,
            options: off,
            out: std::env::temp_dir().join(format!("sgc-nothing-{}.sgvideo", std::process::id())),
            max_size: (1920, 1080),
            created: String::new(),
        };
        let mut rec = start_video(plan, egui::Context::default()).unwrap();
        assert!(!rec.stopping());
        rec.stop();
        let at = rec.elapsed();
        std::thread::sleep(Duration::from_millis(30));
        assert!(rec.stopping());
        assert_eq!(rec.elapsed(), at, "the time shown stays where Stop was pressed");
        // Nothing was chosen, so it ends with that.
        let result = loop {
            if let Some(r) = rec.take() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(result.is_err());
    }

    /// A recording under way is noted, and the note goes when it ends; one a crash left is kept
    /// when the service starts again.
    #[test]
    fn a_recording_cut_short_by_a_crash_is_kept_and_said() {
        let base = std::env::temp_dir().join(format!("sgc-cut-short-{}", std::process::id()));
        let (temp, captures, elsewhere) = (base.join("ScreenGrabCraft"), base.join("Captures"), base.join("Videos"));
        for d in [&temp, &captures, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let note = base.join(UNDER_WAY);
        // Record Video's, in the temporary folder: moved to the captures folder, named for when.
        let file = temp.join(format!("recording-1.{}", recording::EXT));
        std::fs::write(&file, b"SGVIDEO\x01 what was written").unwrap();
        let crashed = UnderWay::note_at(Some(note.clone()), &file, "2026-11-21T10:05:00");
        assert!(note.is_file(), "noted while it records");
        std::mem::forget(crashed);
        let kept = cut_short_from(&note, &temp, &captures).unwrap();
        assert_eq!(kept, captures.join(format!("Recording cut short 2026-11-21 10.05.00.{}", recording::EXT)));
        assert!(kept.is_file() && !file.exists() && !note.exists());
        assert_eq!(std::fs::read(&kept).unwrap(), b"SGVIDEO\x01 what was written");
        // Video Production's: where it was, said.
        let production = elsewhere.join(format!("Production.{}", recording::EXT));
        std::fs::write(&production, b"SGVIDEO\x01").unwrap();
        std::mem::forget(UnderWay::note_at(Some(note.clone()), &production, "x"));
        assert_eq!(cut_short_from(&note, &temp, &captures), Some(production.clone()));
        assert!(production.is_file());
        // One that ended takes its note away: nothing to find.
        drop(UnderWay::note_at(Some(note.clone()), &production, "x"));
        assert!(!note.exists() && cut_short_from(&note, &temp, &captures).is_none());
        // A note of a file that isn't there or isn't a recording, or junk: nothing, the note gone.
        for text in [
            format!("{}\n", elsewhere.join("gone.sgvideo").display()),
            format!("{}\n", production.with_extension("png").display()),
            "\u{0}\u{1}junk".to_string(),
            "x".repeat(UNDER_WAY_MAX as usize + 10),
            String::new(),
        ] {
            std::fs::write(&note, &text).unwrap();
            assert!(cut_short_from(&note, &temp, &captures).is_none());
            assert!(!note.exists());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_camera_full_screen_switch_makes_stretches_of_the_recording() {
        let mut w = Swaps::default();
        w.follow(false, 100);
        w.follow(true, 1_000);
        w.follow(true, 1_500);
        assert_eq!(w.so_far(), vec![[1_000, u64::MAX]], "going on: to the end for now");
        w.follow(false, 3_000);
        w.follow(true, 5_000);
        w.follow(true, 5_000);
        // Stopped with it on: it ends where the recording does.
        assert_eq!(w.end(8_000), vec![[1_000, 3_000], [5_000, 8_000]]);
        // On and off at once: nothing.
        let mut w = Swaps::default();
        w.follow(true, 10);
        assert!(w.end(10).is_empty());
        // Written as the recording's edits at its end, with the camera's look: read back so.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 64, height: 48, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let o = VideoOptions { camera_mirror: true, ..VideoOptions::production() };
        w.edit(&camera_look(&o, &[3]).unwrap()).unwrap();
        w.video_frame(0, 0, &Raster::filled(64, 48, Color::BLACK).unwrap()).unwrap();
        let mut edits = camera_look(&o, &[3]).unwrap();
        edits.camera_full = vec![[200_000, 600_000]];
        w.edit(&edits).unwrap();
        let rec = recording::Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap();
        let tl = rec.timeline.clone().unwrap();
        assert!(tl.camera.mirror);
        assert_eq!(tl.camera_full, vec![[200_000, 600_000]]);
        assert_eq!(made_with(&rec, vec![[1, 2]]).camera_full, vec![[1, 2]]);
    }

    #[test]
    fn a_recording_starts_with_the_cameras_chosen_look() {
        assert!(camera_look(&VideoOptions::production(), &[3]).is_none(), "as the camera sends it: no edits");
        let o = VideoOptions { camera_mirror: true, camera_border: 50, camera_border_color: Color::rgb(0, 120, 255), ..VideoOptions::production() };
        let look = camera_look(&o, &[3]).unwrap();
        // Written first, as the recorder does, then the pictures: opened, every track is whole.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 64, height: 48, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.edit(&look).unwrap();
        let jpeg =
            screengrabcraft_render::encode(&Raster::filled(16, 12, Color::WHITE).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 80).unwrap();
        for t in 0..10u64 {
            w.video_frame(0, t * 100_000, &Raster::filled(64, 48, Color::BLACK).unwrap()).unwrap();
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let rec = recording::Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap();
        let tl = rec.timeline.clone().unwrap();
        assert!(tl.camera.mirror);
        assert_eq!(tl.camera.border, 0.1, "at most the widest");
        assert_eq!(tl.camera.border_color, Color::rgb(0, 120, 255));
        assert_eq!(tl.tracks, Timeline::new(&rec).tracks);
    }

    #[test]
    fn several_cameras_each_get_the_chosen_look_in_a_corner_of_their_own() {
        use screengrabcraft_media::timeline::Corner;
        assert!(camera_look(&VideoOptions { camera_mirror: true, ..VideoOptions::production() }, &[]).is_none(), "no camera: no look");
        let o = VideoOptions { camera_mirror: true, camera_border: 4, ..VideoOptions::production() };
        let look = camera_look(&o, &[CAMERA_TRACKS[0], CAMERA_TRACKS[1], CAMERA_TRACKS[2]]).unwrap();
        assert_eq!(look.cameras.iter().map(|c| c.stream).collect::<Vec<_>>(), vec![CAMERA_TRACKS[1], CAMERA_TRACKS[2]]);
        assert!(look.cameras.iter().all(|c| c.layout.mirror && c.layout.border == 0.04));
        assert_eq!(look.cameras.iter().map(|c| c.layout.corner).collect::<Vec<_>>(), vec![Corner::BottomLeft, Corner::TopRight]);
        assert_eq!(look.camera.corner, Corner::BottomRight, "the first in its own corner");
    }

    #[test]
    fn the_cameras_asked_for_are_found_each_once() {
        let found = vec![(0, "Webcam".to_string()), (1, "Desk camera".to_string())];
        assert_eq!(camera_numbers(&[None, Some(1)], &found), vec![0, 1]);
        assert_eq!(camera_numbers(&[None, Some(0)], &found), vec![0], "the first found, chosen again by number: once");
        assert_eq!(camera_numbers(&[Some(1), Some(1), Some(5)], &found), vec![1, 5], "a number not found now is still tried");
        assert!(camera_numbers(&[None], &[]).is_empty(), "no camera at all");
        // Every camera and microphone has a track of its own, apart from the others'.
        let mut all: Vec<u8> = [SCREEN_TRACK, SYSTEM_TRACK].into_iter().chain(MIC_TRACKS).chain(CAMERA_TRACKS).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 2 + MIC_TRACKS.len() + CAMERA_TRACKS.len());
        assert_eq!((MIC_TRACKS[0], CAMERA_TRACKS[0]), (2, 3), "the first microphone and camera where they always were");
    }

    /// A recording as the recorder writes one of the screen, two microphones and two cameras: each
    /// on a track of its own, the second camera in a corner of its own, both voices in the sound.
    #[test]
    fn a_recording_of_two_microphones_and_two_cameras_keeps_each_apart() {
        use screengrabcraft_media::timeline::Corner;
        let (mic2, cam2) = (MIC_TRACKS[1], CAMERA_TRACKS[1]);
        let streams = vec![
            StreamInfo { id: SCREEN_TRACK, kind: StreamKind::Screen, name: String::new(), width: 160, height: 120, channels: 0 },
            StreamInfo { id: MIC_TRACKS[0], kind: StreamKind::Microphone, name: "Headset".into(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: mic2, kind: StreamKind::Microphone, name: "Desk mic".into(), width: 0, height: 0, channels: 2 },
            StreamInfo { id: CAMERA_TRACKS[0], kind: StreamKind::Camera, name: "Webcam".into(), width: 32, height: 24, channels: 0 },
            StreamInfo { id: cam2, kind: StreamKind::Camera, name: "Desk camera".into(), width: 32, height: 24, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let jpeg =
            |c: Color| screengrabcraft_render::encode(&Raster::filled(32, 24, c).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 95).unwrap();
        let (red, blue) = (jpeg(Color::rgb(230, 20, 20)), jpeg(Color::rgb(20, 20, 230)));
        for t in 0..10u64 {
            w.video_frame(SCREEN_TRACK, t * 100_000, &Raster::filled(160, 120, Color::WHITE).unwrap()).unwrap();
            w.jpeg_frame(CAMERA_TRACKS[0], t * 100_000, &red).unwrap();
            w.jpeg_frame(cam2, t * 100_000, &blue).unwrap();
            // The headset says 1000, the desk microphone 2000 (both sides).
            w.audio(MIC_TRACKS[0], t * 4800, &[1000i16; 4800]).unwrap();
            w.audio(mic2, t * 4800, &[2000i16; 9600]).unwrap();
        }
        let rec = Arc::new(recording::Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap());
        let tl = Timeline::new(&rec);
        let kinds: Vec<(u8, StreamKind)> = tl.tracks.iter().map(|t| (t.stream, t.kind)).collect();
        assert_eq!(kinds.len(), 5, "a track each: {kinds:?}");
        assert_eq!(tl.main_camera().map(|i| tl.tracks[i].stream), Some(CAMERA_TRACKS[0]));
        let second = tl.tracks.iter().position(|t| t.stream == cam2).unwrap();
        assert_eq!(tl.camera_layout(second).unwrap().corner, Corner::BottomLeft);
        // The picture: the screen, the first camera bottom right, the second bottom left.
        let mut c = compose::Composer::new(rec.clone(), &tl, 160, 120);
        let pic = c.frame(&tl, 500_000);
        let px = |x, y| pic.pixel(x, y).unwrap();
        assert!(px(138, 103).r > 150 && px(138, 103).b < 100, "the first camera: {:?}", px(138, 103));
        assert!(px(21, 103).b > 150 && px(21, 103).r < 100, "the second camera: {:?}", px(21, 103));
        assert_eq!(px(80, 20), Color::WHITE, "the screen between them");
        // The sound: both voices, each muted on its own.
        let both = compose::mix(&rec, &tl, 24_000, 4);
        assert!((both[0] - 3000.0 / 32768.0).abs() < 1e-3, "{both:?}");
        let mut one = tl.clone();
        let headset = one.tracks.iter().position(|t| t.stream == MIC_TRACKS[0]).unwrap();
        one.set_muted(headset, true).unwrap();
        let desk = compose::mix(&rec, &one, 24_000, 4);
        assert!((desk[0] - 2000.0 / 32768.0).abs() < 1e-3, "{desk:?}");
    }

    #[test]
    fn what_a_recording_didnt_get_is_said_after_it() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(missing_from(&n(&["Computer sound", "Microphone: Headset", "Camera: Cam"])), None);
        let (title, why) = missing_from(&n(&["No microphone: there is no microphone", "Camera: Cam"])).unwrap();
        assert_eq!((title.as_str(), why.as_str()), ("No microphone was recorded", "there is no microphone"));
        let (title, _) = missing_from(&n(&["Microphone: Mic (Cam)", "No camera pictures: Cam has sent none"])).unwrap();
        assert_eq!(title, "The camera sent no pictures");
        let (title, why) = missing_from(&n(&["No camera: it's in use", "No microphone: there is no microphone"])).unwrap();
        assert_eq!(title, "No camera or microphone was recorded");
        assert!(why.contains("in use") && why.contains("no microphone"));
        let blocked = format!("No camera: Cam {BLOCKED_BY_ITS_MIC}. Choose another microphone to record both");
        let (title, why) = missing_from(&n(&["Microphone: Mic (Cam)", &blocked])).unwrap();
        assert_eq!(title, "The camera sent no video");
        assert!(why.contains("its own microphone"));
        let silent = format!("No microphone sound: Headset {MIC_SILENT}");
        let (title, why) = missing_from(&n(&["Microphone: Headset", "Camera: Cam", &silent])).unwrap();
        assert_eq!(title, "The microphone heard nothing");
        assert!(why.contains("Privacy"));
    }

    #[test]
    fn a_microphone_that_heard_only_silence_is_known() {
        let (tx, rx) = std::sync::mpsc::channel();
        let block = |v: i16| SoundBlock { first: 0, samples: vec![v; 4800] };
        let mut h = Heard::default();
        h.add(send_sound(&tx, 2, vec![block(0), block(0)], &Pauses::default(), 1));
        assert!(h.silent(), "nothing at all");
        assert!((h.secs(1) - 0.2).abs() < 1e-9);
        h.add(send_sound(&tx, 2, vec![block(-40)], &Pauses::default(), 1));
        assert!(!h.silent(), "a little hiss is a microphone that hears");
        assert_eq!(h.peak, 40);
        assert!(!Heard::default().silent(), "no sound at all isn't silence heard");
        assert_eq!(rx.try_iter().count(), 3);
    }

    /// The whole path, end to end, with the real camera and microphone and a small area of the
    /// real screen (`SGC_SCREEN=0` leaves the screen out): a Video Production recording of
    /// `SGC_SECS` seconds (6), the camera run in its own program as the service runs it
    /// (`SGC_HELPER`, else this workspace's release `screengrabcraft.exe`), the microphone
    /// `SGC_MIC` (else the system's default). Then, as the editor and Export Video do it: the
    /// picture composed at moments through it (the camera must be in it from the start), the
    /// camera hidden (it must be gone), and the MP4 made. Only counts are printed; nothing of the
    /// pictures or the sound is looked at; the files are deleted, unless `SGC_KEEP` names where to
    /// keep the recording (for the editor's own live test). Run by hand only:
    /// `cargo test --release -p screengrabcraft live_camera_and_microphone -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_camera_and_microphone() {
        use screengrabcraft_media::compose::Composer;
        use screengrabcraft_media::export::{ExportSettings, export};
        use screengrabcraft_media::recording::{FileSource, Recording as File, StreamKind};
        use screengrabcraft_media::timeline::Timeline;
        let helper = std::env::var("SGC_HELPER")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release/screengrabcraft.exe"));
        if helper.exists() {
            screengrabcraft_capture::camera::use_helper(helper);
        }
        let secs = std::env::var("SGC_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(6u64);
        let with_screen = !std::env::var("SGC_SCREEN").is_ok_and(|v| v == "0");
        let screen = if with_screen {
            let m = screengrabcraft_capture::monitors().unwrap().into_iter().find(|m| m.primary).unwrap();
            Screen::Part { monitor: m.id, area: IRect { x: 0, y: 0, w: 320, h: 200 } }
        } else {
            Screen::Off
        };
        let out = std::env::temp_dir().join(format!("sgc-camera-{}.sgvideo", std::process::id()));
        let plan = VideoPlan {
            kind: Kind::Production,
            screen,
            desktop: IRect::new(0, 0, 320, 200),
            fps: 30,
            max_secs: 60,
            options: VideoOptions {
                system_sound: true,
                system_sound_name: None,
                microphone: true,
                microphone_name: std::env::var("SGC_MIC").ok(),
                camera: true,
                camera_index: None,
                captions: false,
                keys: false,
                ..VideoOptions::default()
            },
            out: out.clone(),
            max_size: (1920, 1080),
            created: String::new(),
        };
        let pressed = Instant::now();
        let mut rec = start_video(plan, egui::Context::default()).unwrap();
        // As the owner sees it: the clock on the controls starts once the recording has begun.
        while rec.elapsed().is_zero() && pressed.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("began {} ms after Record", pressed.elapsed().as_millis());
        std::thread::sleep(Duration::from_secs(secs));
        rec.stop();
        let result = loop {
            if let Some(r) = rec.take() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let notes = rec.sources.lock().unwrap().clone();
        println!("notes: {notes:?}");
        let path = match result {
            Ok(Output::Production(path)) => path,
            other => panic!("{:?}", other.err()),
        };
        let file = Arc::new(File::open(Box::new(FileSource::open(&path).unwrap())).unwrap());
        let length = file.duration_us;
        println!("length {:.2} s", length as f64 / 1e6);
        let mut camera = None;
        let mut mic_us = 0;
        for s in &file.header.streams {
            match s.kind {
                StreamKind::Camera => {
                    let f = file.frames(s.id);
                    let (first, last) = (f.first().map(|f| f.pts), f.last().map(|f| f.pts));
                    println!("camera \"{}\": {} pictures, from {first:?} to {last:?} us", s.name, f.len());
                    camera = Some((f.len(), first, last));
                }
                StreamKind::Microphone => {
                    mic_us = file.stream_duration(s.id);
                    println!("microphone \"{}\": sound to {:.2} s", s.name, mic_us as f64 / 1e6);
                }
                StreamKind::Screen => println!("screen {}x{}: {} pictures", s.width, s.height, file.frames(s.id).len()),
                _ => println!("{:?} \"{}\": sound to {:.2} s", s.kind, s.name, file.stream_duration(s.id) as f64 / 1e6),
            }
        }
        let blocked = notes.iter().any(|n| n.contains(BLOCKED_BY_ITS_MIC));
        let has_mic = notes.iter().any(|n| n.starts_with("Microphone:"));
        if has_mic {
            assert!(mic_us + 1_500_000 >= secs * 1_000_000, "the voice is kept to the end");
        }
        // The computer's sound runs the whole recording (silence is played to keep it coming),
        // and with `SGC_TONE` (something played meanwhile) it has that in it, in the mix the
        // editor plays and the MP4 has too.
        if let Some(sys) = file.header.streams.iter().find(|s| s.kind == StreamKind::SystemSound) {
            let until = file.stream_duration(sys.id);
            assert!(until + 1_000_000 >= length, "the computer's sound to the end: {until} of {length} us");
            let n = (screengrabcraft_media::compose::to_samples(length)) as usize;
            let peak = file.sound(sys.id, 0, n).iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            let tl = Timeline::new(&file);
            let mixed = screengrabcraft_media::compose::mix(&file, &tl, 0, n).iter().fold(0f32, |m, s| m.max(s.abs()));
            println!("computer sound: loudest {peak} of 32767; the editor's mix, loudest {mixed:.3}");
            if std::env::var("SGC_TONE").is_ok() {
                assert!(peak > 300 && mixed > 0.01, "what played is in the recording and the mix");
            }
        }
        if !blocked {
            let (pictures, first, last) = camera.expect("a camera track");
            assert!(pictures as u64 >= secs * 10, "the camera sent {pictures} pictures");
            assert!(first.is_some_and(|f| f <= 300_000), "the camera is there from the start: {first:?}");
            assert!(last.is_some_and(|l| l + 1_000_000 >= length), "and to the end: {last:?}");
            // The picture as the editor shows it and the MP4 has it: the camera in it at the
            // start, the middle and the end; hidden, gone.
            let mut tl = Timeline::new(&file);
            let cam = tl.find(StreamKind::Camera).expect("its track");
            let (w, h) = screengrabcraft_media::export::video_size(&file, &ExportSettings::default());
            let mut c = Composer::new(file.clone(), &tl, w, h);
            for t in [100_000, length / 2, length.saturating_sub(300_000)] {
                let shown = c.frame(&tl, t);
                tl.set_muted(cam, true).unwrap();
                let hidden = c.frame(&tl, t);
                tl.set_muted(cam, false).unwrap();
                let differ = shown.pixels().as_chunks::<4>().0.iter().zip(hidden.pixels().as_chunks::<4>().0).filter(|(a, b)| a != b).count();
                println!("at {:.2} s: {differ} of {} pixels are the camera's", t as f64 / 1e6, w * h);
                assert!(differ > (w * h / 50) as usize, "the camera is in the picture at {t} us");
            }
            // Export Video, as the editor runs it.
            let mp4 = std::env::temp_dir().join(format!("sgc-camera-{}.mp4", std::process::id()));
            let (progress, cancel) = (AtomicU32::new(0), AtomicBool::new(false));
            let made = Instant::now();
            let r = export(file.clone(), &tl, &mp4, ExportSettings::default(), &progress, &cancel);
            let size = std::fs::metadata(&mp4).map(|m| m.len()).unwrap_or(0);
            println!("MP4: {:?}, {size} bytes, made in {:.1} s", r.as_ref().map(|_| "made").map_err(|e| e.to_string()), made.elapsed().as_secs_f64());
            let _ = std::fs::remove_file(&mp4);
            assert!(r.is_ok() && size > 10_000, "the MP4 is made");
        }
        drop(file);
        match std::env::var("SGC_KEEP") {
            Ok(keep) => {
                std::fs::rename(&path, &keep).unwrap();
                println!("kept for the editor's test: {keep}");
            }
            Err(_) => std::fs::remove_file(&path).unwrap(),
        }
    }

    /// The real pointer through the real path: 2 s of a small area of the screen recorded for
    /// editing, then opened to see that the pointer was followed and its picture kept; the
    /// recording is deleted unshown. Run by hand only: `cargo test -p screengrabcraft
    /// live_pointer -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_pointer() {
        let monitor = screengrabcraft_capture::monitors().unwrap().into_iter().next().unwrap();
        let area = IRect { x: 0, y: 0, w: 320, h: 200 };
        let out = std::env::temp_dir().join(format!("sgc-pointer-{}.{}", std::process::id(), recording::EXT));
        let plan = VideoPlan {
            kind: Kind::Production,
            screen: Screen::Part { monitor: monitor.id, area },
            desktop: area,
            fps: 30,
            max_secs: 60,
            options: VideoOptions {
                system_sound: false,
                system_sound_name: None,
                microphone: false,
                microphone_name: None,
                camera: false,
                camera_index: None,
                captions: false,
                keys: false,
                ..VideoOptions::default()
            },
            out: out.clone(),
            max_size: (1920, 1080),
            created: String::new(),
        };
        let mut rec = start_video(plan, egui::Context::default()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        rec.stop();
        let result = loop {
            if let Some(r) = rec.take() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(matches!(result, Ok(Output::Production(_))), "{:?}", result.err());
        let r = screengrabcraft_media::recording::Recording::open(Box::new(FileSource::open(&out).unwrap())).unwrap();
        let p = &r.pointer;
        println!("{} pointer samples, {} clicks", p.samples().len(), p.clicks().len());
        for s in p.shapes() {
            println!("  pointer picture {}: {} × {}, drawn {} wide, points at {:?}", s.id, s.pic.width(), s.pic.height(), s.nominal, s.hot);
        }
        if let Some(s) = p.samples().first() {
            println!("  first at ({:.0}, {:.0}), picture {}, showing {}", s.x, s.y, s.shape, s.flags & pointer::SHOWING != 0);
        }
        let followed = !p.is_empty();
        drop(r);
        std::fs::remove_file(&out).unwrap();
        assert!(followed, "the pointer was followed");
    }

    /// The real path on the real screen: 3 s of a small area and the computer's sound, made into
    /// an MP4, then deleted unopened. Run by hand only: `cargo test -p screengrabcraft live_video
    /// -- --ignored`.
    #[test]
    #[ignore]
    fn live_video() {
        let monitor = screengrabcraft_capture::monitors().unwrap().into_iter().next().unwrap();
        let size = |k: &str, d: u32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let area = IRect { x: 0, y: 0, w: size("SGC_W", 320), h: size("SGC_H", 200) };
        let secs = u64::from(size("SGC_SECS", 3));
        let out = std::env::temp_dir().join(format!("sgc-live-{}.mp4", std::process::id()));
        let plan = VideoPlan {
            kind: Kind::Video,
            screen: Screen::Part { monitor: monitor.id, area },
            desktop: area,
            fps: 30,
            max_secs: 60,
            options: VideoOptions {
                system_sound: true,
                system_sound_name: None,
                microphone: false,
                microphone_name: None,
                camera: false,
                camera_index: None,
                captions: false,
                keys: false,
                ..VideoOptions::default()
            },
            out: out.clone(),
            max_size: (1920, 1080),
            created: String::new(),
        };
        let mut rec = start_video(plan, egui::Context::default()).unwrap();
        std::thread::sleep(Duration::from_secs(secs));
        rec.stop();
        let started = Instant::now();
        let result = loop {
            if let Some(r) = rec.take() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let frames = rec.progress.load(Ordering::SeqCst);
        let sources = rec.sources.lock().unwrap().clone();
        match result {
            Ok(Output::Video(path, us)) => {
                let size = std::fs::metadata(&path).unwrap().len();
                println!(
                    "{frames} frames in 3 s, {} µs long, {size} bytes, made {:.2} s after stopping, sources {sources:?}",
                    us,
                    started.elapsed().as_secs_f64()
                );
                std::fs::remove_file(&path).unwrap();
                assert!(u64::from(frames) >= secs * 25, "{frames} frames");
            }
            other => panic!("{:?}", other.err()),
        }
    }
}

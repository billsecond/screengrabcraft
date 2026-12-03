//! Several recordings in one video, as the editor works them:
//!
//! - Recordings added to the video open (File › Add a Recording…, a recording dropped on it, one
//!   just made with Record More): each read on a thread of its own, its sound's waves drawn, then
//!   a small window lists its sources (the screen, each camera, each microphone, the computer's
//!   sound, by their devices' names where it kept them), all ticked, with All and None. Those left
//!   unticked are tracks hidden or muted, shown again from their headers. A dropped recording can
//!   go in the media bin instead, as it always could.
//! - The video's other recordings read again when it's opened (from its own folder where they
//!   were kept so): one that isn't found is black and silent, and the editor says so.
//! - The first time a new recording of several cameras, microphones or screens opens, the same
//!   window picks which of its sources are in the video.

use std::sync::{Arc, Mutex};

use egui::RichText;
use screengrabcraft_media::recording::{Recording, Source, StreamInfo, StreamKind};
use serde_json::json;

use super::{VideoView, Waves};
use crate::editor::{Editor, file_name};
use crate::theme::Tokens;
use crate::widgets::{self, FooterButton, Role};

/// A recording being read (and its sound's waves drawn): it, or why not.
pub(crate) type ReadJob = Arc<Mutex<Option<Result<(Recording, Waves), String>>>>;

/// The most recordings added at once.
const MOST_AT_ONCE: usize = 8;

/// A recording to be added to the video, and how it came.
#[derive(Clone, Debug)]
pub(crate) struct Coming {
    /// Its file, and the path it's kept by (from the video's folder where it's in it).
    path: String,
    key: String,
    /// Dropped on the window: the picker offers the media bin too.
    dropped: bool,
    /// Fresh from the capture service (Record More): it follows the pointer by itself once it's
    /// added, as a new recording does (Settings, Recording).
    fresh: bool,
}

/// A recording being read to be added to the video.
pub(crate) struct Reading {
    coming: Coming,
    job: ReadJob,
}

/// What the picker picks for.
pub(crate) enum PickFor {
    /// A recording being added: it as read, its waves, and how it came.
    Add { coming: Coming, rec: Arc<Recording>, waves: Waves },
    /// The video's own recording, the first time it's opened.
    Own,
}

/// One of a recording's sources in the picker: its stream, what it is, and whether it's in.
pub(crate) struct Row {
    pub stream: u8,
    pub label: String,
    pub on: bool,
}

/// The window that picks which of a recording's sources are in the video.
pub(crate) struct Picker {
    pub what: PickFor,
    /// The recording's name.
    pub name: String,
    pub rows: Vec<Row>,
}

/// A source as people know it: what it is, and its device's name where the recording kept one.
pub(crate) fn source_label(s: &StreamInfo) -> String {
    let device = screengrabcraft_media::timeline::clean_name(&s.name);
    match device {
        Some(d) if d != s.kind.label() => format!("{}: {d}", s.kind.label()),
        _ => s.kind.label().to_string(),
    }
}

/// Whether a recording has more than one of a kind of source to pick from: cameras, microphones,
/// screens.
pub(crate) fn several_sources(rec: &Recording) -> bool {
    let count = |k: StreamKind| rec.header.streams.iter().filter(|s| s.kind == k).count();
    count(StreamKind::Camera) > 1 || count(StreamKind::Microphone) > 1 || count(StreamKind::Screen) > 1
}

/// The picker's rows for a recording: every source it has, ticked.
fn rows_of(rec: &Recording) -> Vec<Row> {
    rec.header.streams.iter().map(|s| Row { stream: s.id, label: source_label(s), on: true }).collect()
}

/// Reads a recording and its sound's waves: on a thread of its own (it can be long), or at once
/// in a browser.
fn read_job(source: Box<dyn Source>, wake: &egui::Context) -> ReadJob {
    let job: ReadJob = Arc::default();
    let read = move || -> Result<(Recording, Waves), String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let rec = Recording::open(source).map_err(|e| e.to_string())?;
            let waves = super::waves(&rec, &|_| {});
            Ok((rec, waves))
        }))
        .unwrap_or_else(|_| Err("the recording couldn't be read".to_string()))
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (done, wake) = (job.clone(), wake.clone());
        let spawned = std::thread::Builder::new().name("read-recording".into()).spawn(move || {
            let r = read();
            if let Ok(mut d) = done.lock() {
                *d = Some(r);
            }
            wake.request_repaint();
        });
        if let Err(e) = spawned
            && let Ok(mut d) = job.lock()
        {
            *d = Some(Err(e.to_string()));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = wake;
        if let Ok(mut d) = job.lock() {
            *d = Some(read());
        }
    }
    job
}

impl VideoView {
    /// Recordings to add to the video as tracks of their own: each read, then its sources picked.
    /// `dropped`: dropped on the window (the media bin is offered too).
    pub fn add_recording_files(&mut self, ed: &mut Editor, ctx: &egui::Context, paths: &[String], dropped: bool) {
        self.add_files(ed, ctx, paths, dropped, false);
    }

    /// Recordings fresh from the capture service (Record More's) to add to the video: as
    /// [`VideoView::add_recording_files`], and each follows the pointer by itself once it's added
    /// (when Settings, Recording says so), over its own stretch.
    pub fn add_new_recordings(&mut self, ed: &mut Editor, ctx: &egui::Context, paths: &[String]) {
        self.add_files(ed, ctx, paths, false, true);
    }

    fn add_files(&mut self, ed: &mut Editor, ctx: &egui::Context, paths: &[String], dropped: bool, fresh: bool) {
        for path in paths.iter().take(MOST_AT_ONCE) {
            let name = file_name(path);
            if !crate::editor::is_recording_path(path) {
                ed.error(ctx, format!("{name}: only a video recording (.sgvideo) is added as tracks"));
                continue;
            }
            if self.path.as_deref() == Some(path.as_str()) {
                ed.error(ctx, format!("{name} is this video's own recording"));
                continue;
            }
            if self.adding.iter().any(|r| &r.coming.path == path) {
                continue;
            }
            let key = screengrabcraft_media::sources::stored_path(self.path.as_deref(), path);
            let coming = Coming { path: path.clone(), key, dropped, fresh };
            match ed.services.open_recording(path) {
                Ok(source) => self.adding.push(Reading { coming, job: read_job(source, ctx) }),
                Err(e) => ed.error(ctx, format!("{name}: {e}")),
            }
        }
    }

    /// A recording read to be added: the window to pick its sources, or why it can't be.
    fn recording_read(&mut self, ed: &mut Editor, ctx: &egui::Context, coming: Coming, read: Result<(Recording, Waves), String>) {
        let name = screengrabcraft_media::sources::file_stem(&coming.path);
        match read {
            Ok((rec, waves)) => {
                let rows = rows_of(&rec);
                if rows.is_empty() {
                    ed.error(ctx, format!("{name} has nothing recorded to add"));
                    return;
                }
                self.pickers.push(Picker { what: PickFor::Add { coming, rec: Arc::new(rec), waves }, name, rows });
            }
            Err(e) => ed.error(ctx, format!("{name}: {e}")),
        }
    }

    /// The video's other recordings, read again (when it's opened): where they were kept, from its
    /// own folder where they were kept so. One that can't be opened is said, its tracks black and
    /// silent.
    pub fn read_sources(&mut self, ed: &mut Editor, ctx: &egui::Context) {
        let unread: Vec<(u32, String)> = self.session.timeline.sources.unread().into_iter().map(|s| (s.id, s.path.clone())).collect();
        let mut missing = Vec::new();
        for (id, kept) in unread {
            if self.sources_reading.iter().any(|(k, _)| *k == id) {
                continue;
            }
            let path = screengrabcraft_media::sources::resolved_path(self.path.as_deref(), &kept);
            match ed.services.open_recording(&path) {
                Ok(source) => self.sources_reading.push((id, read_job(source, ctx))),
                Err(e) => {
                    log::warn!("a recording the video uses couldn't be opened ({}): {e}", file_name(&path));
                    missing.push(screengrabcraft_media::sources::file_stem(&kept));
                }
            }
        }
        self.say_missing(ed, ctx, missing);
    }

    /// Says which of the video's recordings weren't found.
    fn say_missing(&mut self, ed: &mut Editor, ctx: &egui::Context, missing: Vec<String>) {
        if missing.is_empty() {
            return;
        }
        let which = missing.join(", ");
        ed.error(ctx, format!("Not found: {which}. Its tracks are black and silent until it's back where it was."));
        self.missing.extend(missing);
    }

    /// The recordings being read: those added go to the picker, the video's own others play.
    pub(super) fn poll_sources(&mut self, ed: &mut Editor, ctx: &egui::Context) {
        let mut done = Vec::new();
        self.adding.retain(|r| match r.job.lock().ok().and_then(|mut d| d.take()) {
            Some(read) => {
                done.push((r.coming.clone(), read));
                false
            }
            None => true,
        });
        for (coming, read) in done {
            self.recording_read(ed, ctx, coming, read);
        }
        let mut arrived = Vec::new();
        self.sources_reading.retain(|(id, job)| match job.lock().ok().and_then(|mut d| d.take()) {
            Some(read) => {
                arrived.push((*id, read));
                false
            }
            None => true,
        });
        let mut missing = Vec::new();
        for (id, read) in arrived {
            match read {
                Ok((rec, waves)) => {
                    self.session.attach_source(id, Arc::new(rec));
                    self.source_waves.insert(id, waves);
                    self.shown = None;
                }
                Err(e) => {
                    log::warn!("a recording the video uses couldn't be read: {e}");
                    missing.push(self.session.timeline.sources.name(id).unwrap_or_else(|| "A recording".to_string()));
                }
            }
        }
        self.say_missing(ed, ctx, missing);
        if !self.adding.is_empty() || !self.sources_reading.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }

    /// The first time a new recording of several cameras, microphones or screens opens: the window
    /// to pick which of its sources are in the video.
    pub(crate) fn pick_own_sources(&mut self) {
        if several_sources(&self.rec) && !self.pickers.iter().any(|p| matches!(p.what, PickFor::Own)) {
            let name = self.name.clone();
            self.pickers.push(Picker { what: PickFor::Own, name, rows: rows_of(&self.rec) });
        }
    }

    /// Record More: a new Video Production recording, through the capture service; when it stops
    /// the service hands it back to be added to this video (see [`Editor::add_recordings_to`]).
    pub fn record_more(&mut self, ed: &mut Editor, ctx: &egui::Context) {
        let Some(path) = self.path.clone() else {
            ed.error(ctx, "Only a video saved in a file can have more recorded into it");
            return;
        };
        self.save_now(ed, ctx);
        match ed.services.record_more(&path) {
            Ok(()) => ed.toast(ctx, "Recording more: when it stops, it's added to this video"),
            Err(e) => ed.error(ctx, e),
        }
    }

    /// Whether the window picking a recording's sources is up.
    pub fn picking(&self) -> bool {
        !self.pickers.is_empty()
    }

    /// What the window picking sources lists (each source as it's said, and whether it's ticked),
    /// if it's up.
    pub fn picker_rows(&self) -> Option<Vec<(String, bool)>> {
        self.pickers.first().map(|p| p.rows.iter().map(|r| (r.label.clone(), r.on)).collect())
    }

    /// Recordings still being read, to be added or to play.
    pub fn reading_recordings(&self) -> bool {
        !self.adding.is_empty() || !self.sources_reading.is_empty()
    }

    /// The window picking a recording's sources (the first of those waiting).
    pub(super) fn sources_window(&mut self, ed: &mut Editor, ctx: &egui::Context) {
        let Some(mut p) = (!self.pickers.is_empty()).then(|| self.pickers.remove(0)) else { return };
        let t = Tokens::get(ctx);
        let frame = widgets::window_frame(&ctx.global_style());
        let adding = matches!(p.what, PickFor::Add { .. });
        let dropped = matches!(&p.what, PickFor::Add { coming, .. } if coming.dropped);
        let title = if adding { "Add a Recording" } else { "Pick the Sources" };
        let mut answer = None;
        egui::Modal::new(egui::Id::new("pick-sources")).frame(frame).show(ctx, |ui| {
            ui.set_width(440.0);
            let closed = widgets::title_bar(ui, title);
            widgets::content(ui, |ui| {
                let intro = if adding {
                    format!("{} goes in at the end of the video. Untick what to leave out: it's hidden or muted, and can be shown again from its track.", p.name)
                } else {
                    format!("{} recorded several sources. Untick what to leave out of the video: it's hidden or muted, and can be shown again from its track.", p.name)
                };
                ui.add(widgets::wrapped(&intro, egui::FontId::proportional(13.0), t.muted, 4));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("All").on_hover_text("Every source in").clicked() {
                        p.rows.iter_mut().for_each(|r| r.on = true);
                    }
                    if ui.button("None").on_hover_text("Every source left out").clicked() {
                        p.rows.iter_mut().for_each(|r| r.on = false);
                    }
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    for r in &mut p.rows {
                        // A long device name wraps inside the window.
                        let words = RichText::new(r.label.as_str()).color(t.text);
                        ui.add(egui::Checkbox::new(&mut r.on, words));
                    }
                });
            });
            let any = p.rows.iter().any(|r| r.on);
            let ok = if adding { "Add" } else { "Done" };
            let mut buttons = vec![FooterButton::primary(ok).enabled(any || !adding)];
            if dropped {
                buttons.push(FooterButton::aside("Put It in the Media Bin").tip("As one picture with its sound, to place over the video"));
            }
            buttons.push(FooterButton::cancel(if adding { "Cancel" } else { "Keep All" }));
            answer = widgets::dialog_footer(ui, &buttons).and_then(|i| buttons.get(i)).map(|b| b.role);
            if closed {
                answer = Some(Role::Cancel);
            }
        });
        match answer {
            None => self.pickers.insert(0, p),
            Some(role) => self.picked(ed, ctx, p, role),
        }
    }

    /// Follow the Pointer done by itself over what recording `source` (added from `at`) plays, as
    /// for a new recording: only when its screen kept the pointer and nothing there is zoomed yet.
    /// Why not, for the log.
    fn follow_added(&mut self, source: u32, at: u64) {
        let tl = &self.session.timeline;
        let end = tl.tracks.iter().filter(|t| t.source == source).filter_map(|t| t.clips.last()).map(|c| c.end()).max().unwrap_or(at);
        let zoomed = tl
            .layers
            .iter()
            .flat_map(|l| &l.items)
            .any(|it| matches!(it.what, screengrabcraft_media::layers::What::Zoom) && it.at < end && at < it.end());
        let r = if end <= at || zoomed {
            Err("it has zooms already, or nothing to follow".to_string())
        } else {
            let p = json!({"zoom": self.follow_close, "smooth": self.follow_smooth, "from": at, "to": end});
            self.session.execute("video.followPointer", &p).map(|_| ()).map_err(|e| e.to_string())
        };
        match r {
            Ok(()) => log::info!("the recording added follows the pointer by itself"),
            Err(why) => log::info!("the recording added doesn't follow the pointer by itself: {why}"),
        }
    }

    /// The picker answered: `Default` with what's ticked, `Aside` into the media bin, `Cancel`
    /// (adding nothing; for the video's own, keeping all).
    fn picked(&mut self, ed: &mut Editor, ctx: &egui::Context, p: Picker, role: Role) {
        let on: Vec<u8> = p.rows.iter().filter(|r| r.on).map(|r| r.stream).collect();
        let off: Vec<u8> = p.rows.iter().filter(|r| !r.on).map(|r| r.stream).collect();
        match (p.what, role) {
            (PickFor::Add { coming, rec, waves }, Role::Default) => {
                self.session.offer_recording(&coming.key, rec);
                match self.session.execute("video.addRecording", &json!({"path": coming.key, "off": off})) {
                    Ok(v) => {
                        let id = v.get("source").and_then(serde_json::Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
                        self.source_waves.insert(id, waves);
                        self.selected = None;
                        self.fix_selection();
                        self.shown = None;
                        // The whole video in view, the playhead where it starts.
                        let at = v.get("at").and_then(serde_json::Value::as_u64).unwrap_or(0);
                        self.playhead = at.min(self.session.timeline.length());
                        self.pps = 0.0;
                        ed.toast(ctx, format!("{} added at {}", p.name, super::clock(at)));
                        // Fresh from recording: it follows the pointer by itself over its own stretch,
                        // as a new recording does (what was made elsewhere kept).
                        if coming.fresh && ed.services.auto_follow() {
                            self.follow_added(id, at);
                        }
                    }
                    Err(e) => ed.error(ctx, format!("{}: {e}", file_name(&coming.path))),
                }
            }
            (PickFor::Add { coming, .. }, Role::Aside) => self.import_paths(ed, ctx, &[coming.path]),
            (PickFor::Add { .. }, _) => {}
            (PickFor::Own, Role::Default) if !off.is_empty() => {
                if let Err(e) = self.session.execute("video.showSources", &json!({"on": on})) {
                    ed.error(ctx, e.to_string());
                }
            }
            (PickFor::Own, _) => {
                // Picked (all kept): written down, so it isn't asked again.
                self.saved = u64::MAX;
            }
        }
    }
}

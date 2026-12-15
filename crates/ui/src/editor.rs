//! The editor window: menus, the tool bar, the canvas, the properties, the strip of recent
//! captures and the status bar, and the file handling behind them.

use egui::{Color32, Key, KeyboardShortcut, Modifiers, Ui, vec2};
use screengrabcraft_engine::Session;
use screengrabcraft_model::{
    CaptureMode, Document, EditorSettings, ImageFormat, Kind, ObjectId, PROJECT_EXT, Raster, Rect, ShapeOptions, StampKind, Style,
};
use screengrabcraft_render::anim::Player;
use screengrabcraft_render::{Renderer, project};
use serde_json::{Value, json};

use crate::autosave::Status;
use crate::canvas::{Drag, View};
use crate::dialogs::Dialog;
use crate::icons::{self, Icon};
use crate::services::{DialogResult, OpenedFile, Services};
use crate::theme::Tokens;

/// What the pointer does on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Selects and moves annotations (the Move tool).
    Select,
    /// Moves the picture round in the window, as Space or the middle button does with any tool.
    Hand,
    Draw(Kind),
    /// Fills an area of the picture, or a shape, with a colour.
    Fill,
    /// Rubs out what it passes over: see-through, or a colour.
    Eraser,
    Crop,
    /// Takes a strip out of the picture, all the way across, and joins the rest.
    CutOut,
    /// Selects an area of the picture itself, to move, copy, cut, delete or crop to.
    Area,
    /// Measures a distance on the picture: a line and its length, kept on it or not.
    Measure,
    /// The starred quick styles of every tool in the panel; the canvas selects and moves, as
    /// the Move tool does, until one is picked.
    Favorites,
}

impl Tool {
    /// Every tool with a key: the tool, its icon, its name and its key.
    pub const ALL: [(Tool, Icon, &'static str, Key); 22] = [
        (Tool::Select, Icon::Move, "Move", Key::V),
        (Tool::Hand, Icon::Hand, "Hand", Key::D),
        (Tool::Area, Icon::Marquee, "Selection", Key::Q),
        (Tool::Draw(Kind::Arrow), Icon::Arrow, "Arrow", Key::A),
        (Tool::Draw(Kind::Line), Icon::Line, "Line", Key::L),
        (Tool::Draw(Kind::Rect), Icon::Rect, "Rectangle", Key::R),
        (Tool::Draw(Kind::Ellipse), Icon::Ellipse, "Ellipse", Key::O),
        (Tool::Draw(Kind::Text), Icon::Text, "Text", Key::T),
        (Tool::Draw(Kind::Callout), Icon::Callout, "Callout", Key::C),
        (Tool::Draw(Kind::Step), Icon::Step, "Step number", Key::N),
        (Tool::Draw(Kind::Pen), Icon::Pen, "Pen", Key::P),
        (Tool::Draw(Kind::Highlight), Icon::Highlight, "Highlighter", Key::H),
        (Tool::Draw(Kind::Blur), Icon::Blur, "Blur", Key::B),
        (Tool::Draw(Kind::Pixelate), Icon::Pixelate, "Pixelate", Key::X),
        (Tool::Draw(Kind::Spotlight), Icon::Spotlight, "Spotlight", Key::S),
        (Tool::Draw(Kind::Magnify), Icon::Magnify, "Magnify", Key::M),
        (Tool::Draw(Kind::Stamp), Icon::Stamp, "Stamp", Key::G),
        (Tool::Fill, Icon::Fill, "Fill", Key::F),
        (Tool::Eraser, Icon::Eraser, "Eraser", Key::E),
        (Tool::Crop, Icon::Crop, "Crop", Key::K),
        (Tool::CutOut, Icon::CutOut, "Cut Out", Key::U),
        (Tool::Measure, Icon::Measure, "Measure", Key::I),
    ];

    /// The tool bar's tools after Favorites, in groups with a gap between them: moving and
    /// selecting (annotations, the picture in the window, an area of the picture, the crop); annotations; freehand and paint;
    /// hiding and pointing out. Each has its own button, at full size. The Shape button stands for
    /// the rectangle and the ellipse.
    pub const BAR_GROUPS: [&'static [Tool]; 4] = [
        &[Tool::Select, Tool::Hand, Tool::Area, Tool::Crop, Tool::CutOut, Tool::Measure],
        &[
            Tool::Draw(Kind::Arrow),
            Tool::Draw(Kind::Line),
            Tool::Draw(Kind::Text),
            Tool::Draw(Kind::Callout),
            Tool::Draw(Kind::Rect),
            Tool::Draw(Kind::Stamp),
            Tool::Draw(Kind::Step),
        ],
        &[Tool::Draw(Kind::Pen), Tool::Draw(Kind::Highlight), Tool::Fill, Tool::Eraser],
        &[Tool::Draw(Kind::Blur), Tool::Draw(Kind::Pixelate), Tool::Draw(Kind::Spotlight), Tool::Draw(Kind::Magnify)],
    ];

    /// Every tool on the tool bar after Favorites, in order.
    pub const BAR: [Tool; 21] = [
        Tool::Select,
        Tool::Hand,
        Tool::Area,
        Tool::Crop,
        Tool::CutOut,
        Tool::Measure,
        Tool::Draw(Kind::Arrow),
        Tool::Draw(Kind::Line),
        Tool::Draw(Kind::Text),
        Tool::Draw(Kind::Callout),
        Tool::Draw(Kind::Rect),
        Tool::Draw(Kind::Stamp),
        Tool::Draw(Kind::Step),
        Tool::Draw(Kind::Pen),
        Tool::Draw(Kind::Highlight),
        Tool::Fill,
        Tool::Eraser,
        Tool::Draw(Kind::Blur),
        Tool::Draw(Kind::Pixelate),
        Tool::Draw(Kind::Spotlight),
        Tool::Draw(Kind::Magnify),
    ];

    pub fn kind(self) -> Option<Kind> {
        match self {
            Tool::Draw(k) => Some(k),
            _ => None,
        }
    }

    /// The tool's icon, name and key, if it has a key.
    pub fn info(self) -> Option<(Icon, &'static str, Key)> {
        Tool::ALL.iter().find(|(t, ..)| *t == self).map(|(_, i, n, k)| (*i, *n, *k))
    }

    /// Whether the canvas selects and moves with it.
    pub fn selects(self) -> bool {
        matches!(self, Tool::Select | Tool::Favorites)
    }

    /// Whether it is the Shape button's (a rectangle, an ellipse or a polygon).
    pub fn is_shape(self) -> bool {
        matches!(self, Tool::Draw(Kind::Rect | Kind::Ellipse | Kind::Polygon))
    }

    /// What the tool bar's button for it is kept as in the settings (the Shape button's for the
    /// rectangle, the ellipse and the polygon).
    pub fn id(self) -> &'static str {
        match self {
            Tool::Select => "move",
            Tool::Hand => "hand",
            Tool::Area => "selection",
            Tool::Crop => "crop",
            Tool::CutOut => "cutOut",
            Tool::Measure => "measure",
            Tool::Fill => "fill",
            Tool::Eraser => "eraser",
            Tool::Favorites => "favorites",
            Tool::Draw(k) if Tool::Draw(k).is_shape() => "shape",
            Tool::Draw(Kind::Arrow) => "arrow",
            Tool::Draw(Kind::Line) => "line",
            Tool::Draw(Kind::Text) => "text",
            Tool::Draw(Kind::Callout) => "callout",
            Tool::Draw(Kind::Stamp) => "stamp",
            Tool::Draw(Kind::Step) => "step",
            Tool::Draw(Kind::Pen) => "pen",
            Tool::Draw(Kind::Highlight) => "highlighter",
            Tool::Draw(Kind::Blur) => "blur",
            Tool::Draw(Kind::Pixelate) => "pixelate",
            Tool::Draw(Kind::Spotlight) => "spotlight",
            Tool::Draw(Kind::Magnify) => "magnify",
            Tool::Draw(_) => "other",
        }
    }

    /// The tool bar's tool kept as `id`, if one is.
    pub fn from_id(id: &str) -> Option<Tool> {
        Tool::BAR.into_iter().find(|t| t.id() == id)
    }

    /// The default group of the tool bar a tool is in.
    fn bar_group(self) -> usize {
        Tool::BAR_GROUPS.iter().position(|g| g.iter().any(|t| t.id() == self.id())).unwrap_or(0)
    }

    /// The tool bar's tools after Favorites, as the owner chose them (View › Customize Tool Bar)
    /// or the usual ones: each with whether a gap goes before it (where it starts another of the
    /// usual groups than the tool before it).
    pub fn bar_of(chosen: &[String]) -> Vec<(Tool, bool)> {
        let mut tools: Vec<Tool> = Vec::new();
        for t in chosen.iter().filter_map(|id| Tool::from_id(id)) {
            if !tools.contains(&t) {
                tools.push(t);
            }
        }
        if chosen.is_empty() {
            tools = Tool::BAR.to_vec();
        }
        let mut out = Vec::with_capacity(tools.len());
        let mut last = None;
        for t in tools {
            let g = t.bar_group();
            out.push((t, last != Some(g)));
            last = Some(g);
        }
        out
    }
}

/// What waits for the document to be saved (or, in a browser, for the owner to answer)
/// before it goes ahead.
#[derive(Clone, Debug)]
pub enum Pending {
    Open(OpenedFile),
    Picture(Raster, Option<String>),
    Quit,
}

/// The two editors: one window for pictures (captures, projects), one for recordings. The same
/// program and the same look; each opens its own kind of file and hands the other kind to the
/// other window, so a capture never takes the place of the video being edited, nor a recording
/// that of the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorKind {
    #[default]
    Pictures,
    Video,
}

impl EditorKind {
    /// Its name, as the window's title and About say it.
    pub fn name(self) -> &'static str {
        match self {
            EditorKind::Pictures => screengrabcraft_model::EDITOR_NAME,
            EditorKind::Video => screengrabcraft_model::VIDEO_EDITOR_NAME,
        }
    }
}

pub struct Editor {
    pub session: Session,
    pub settings: EditorSettings,
    /// The project file the document was opened from or saved to.
    pub project_path: Option<String>,
    /// The picture file it was opened from (a capture), if any.
    pub picture_path: Option<String>,
    /// The picture as first captured or opened, before any change; none when it isn't known.
    pub original: Option<Raster>,
    /// When the files are written as the owner works.
    pub saver: crate::autosave::Saver,
    /// Captures waiting to go to the Recycle Bin once nothing is being written.
    pub(crate) trashing: Vec<String>,
    /// Why a save something waited on failed (the owner is asked what to do).
    pub(crate) save_problem: Option<String>,
    /// The name shown in the title.
    pub name: String,
    pub tool: Tool,
    /// The quick styles' pictures, drawn once each.
    pub(crate) previews: std::collections::HashMap<String, egui::TextureHandle>,
    /// A change made in the properties panel is under way (one undo step until let go).
    pub(crate) props_editing: bool,
    /// The last Ctrl+V was handled when it was pressed (its release is not a second paste).
    pasted_on_press: bool,
    pub view: View,
    pub(crate) renderer: Renderer,
    pub(crate) tiles: Vec<crate::canvas::Tile>,
    /// The picture as last drawn on the canvas (width, height, its pixels with the colour
    /// multiplied by alpha), for the eyedropper.
    pub(crate) shown: Option<(u32, u32, Vec<u8>)>,
    pub(crate) texture_key: (u64, Option<ObjectId>),
    pub(crate) checker: Option<egui::TextureHandle>,
    pub(crate) drag: Option<Drag>,
    /// The animated GIF the document came from, to play.
    pub playback: Option<crate::playback::Playback>,
    /// A video recording, when one is open (the window shows the video editor instead).
    pub video: Option<crate::video::VideoView>,
    /// Which editor this window is: the picture editor, or the video editor (a window of its own
    /// for recordings, the same program). Each hands the other kind of file to the other.
    pub kind: EditorKind,
    /// The file of the video open, if one is (the strip marks it, not the picture open before it).
    pub(crate) video_path: Option<String>,
    /// Counts what was opened, so the video editor knows when it has been replaced.
    pub(crate) video_epoch: u64,
    /// The text annotation being typed into, and its text as typed.
    pub(crate) editing: Option<ObjectId>,
    /// The annotation whose box is being reshaped while it was typed into: typing goes on once
    /// the handle is let go.
    pub(crate) resume_editing: Option<ObjectId>,
    pub(crate) edit_buffer: String,
    /// The words of the text being typed that the word list doesn't know, and the spelling menu.
    pub(crate) spell: crate::spell::State,
    last_dark: Option<bool>,
    pub(crate) crop: Option<Rect>,
    /// The area of the picture selected with the Selection tool.
    pub(crate) area: Option<Rect>,
    /// How the Selection tool chooses: a box, an ellipse, freehand, or by colour (the wand).
    pub(crate) area_mode: crate::selection::AreaMode,
    /// The wand's tolerance (0 to 255 a channel), and whether it takes only what joins the pixel.
    pub(crate) wand_tolerance: u8,
    pub(crate) wand_contiguous: bool,
    /// The shape of the area selected, when it isn't its box (it belongs to `area` while that is its box).
    pub(crate) chosen: Option<crate::selection::Chosen>,
    /// The tint over a shaped area, drawn once for each shape.
    pub(crate) area_tint: Option<(String, egui::TextureHandle)>,
    /// How wide the eraser is (in the picture's pixels), and its colour (none: see-through).
    pub(crate) eraser_width: f32,
    pub(crate) eraser_colour: Option<screengrabcraft_model::Color>,
    /// What Select All selected: while that is still the selection, everything is selected, and
    /// Copy takes the whole picture as shown.
    pub(crate) everything: Option<Vec<ObjectId>>,
    pub(crate) dialog: Option<Dialog>,
    /// The settings in the Effects pane, under Properties.
    pub(crate) effects: crate::effects::Effects,
    pub(crate) pending: Option<Pending>,
    /// What a save dialog that is open will save as.
    pub(crate) saving: Option<ImageFormat>,
    pub(crate) saving_project: bool,
    /// While annotations are dragged off the picture and it grows to hold them: the picture as
    /// it was before, in the grown one (what it is cut back to if the growth is not needed).
    pub(crate) grown: Option<Rect>,
    /// How wide the tool bar must be for its tools to have their names under them, on a row of
    /// their own if need be (as last measured): the video editor's bar goes by the same, so the
    /// two are alike.
    pub(crate) named_bar_width: f32,
    /// Nothing has been opened or drawn yet, and the ways to start are offered on the canvas.
    pub welcome: bool,
    /// The window is over the whole screen, for the video's preview.
    pub(crate) window_full: bool,
    /// Export Transcript's save dialog is open, for this kind of file.
    pub(crate) saving_transcript: Option<crate::video::TranscriptFormat>,
    /// Export Video's Change… save dialog is open.
    pub(crate) saving_video: bool,
    /// The Video Editor's Save As dialog is open (a video, or the frame as a picture).
    pub(crate) saving_video_as: bool,
    /// Save as a Video: the picture made into a short video of it.
    pub(crate) still: Option<crate::save_as::StillStep>,
    /// How long the last picture's video was (seconds): the next one's to begin with.
    pub(crate) still_seconds: u32,
    /// The stamp library's search.
    pub(crate) stamp_query: String,
    /// A theme of your own being made under the Quick Styles heading.
    pub(crate) theme_draft: Option<crate::quick::ThemeDraft>,
    /// The guides dragged out of the rulers, in the picture's pixels.
    pub(crate) guides: Vec<crate::guides::Guide>,
    /// The last distance measured with the Measure tool, not kept on the picture.
    pub(crate) measured: Option<(screengrabcraft_model::Pt, screengrabcraft_model::Pt)>,
    /// View › Customize Tool Bar, while its window is open.
    pub(crate) customizing_bar: Option<crate::toolbar::BarDraft>,
    /// The guide being dragged.
    pub(crate) guide_drag: Option<usize>,
    /// A move of annotations under way, for snapping.
    pub(crate) snap: Option<crate::guides::SnapState>,
    /// The lines what is being moved has snapped to.
    pub(crate) snap_lines: Vec<crate::guides::Guide>,
    /// A picture of your own the Stamp tool places (by its name), instead of a drawn stamp.
    pub(crate) own_stamp: Option<String>,
    /// The names of the pictures kept as stamps, as last asked of the host.
    pub(crate) own_stamps: Option<Vec<String>>,
    /// Those pictures, as read (a few at most).
    pub(crate) own_stamp_pictures: std::collections::HashMap<String, Raster>,
    /// The open dialog picks a picture to keep as a stamp (not one to open).
    pub(crate) adding_stamp: bool,
    /// The open dialog picks the watermark's picture (not one to open).
    pub(crate) choosing_watermark: bool,
    /// Combine Pictures or Template, while it is open.
    pub(crate) compose: Option<crate::compose::Compose>,
    /// The open dialog picks pictures to put with this one (not one to open).
    pub(crate) adding_pictures: bool,
    /// The picture chosen for a watermark, and its name: lent to the session when one is applied.
    pub(crate) watermark_picture: Option<(String, Raster)>,
    /// The font menu's search.
    pub(crate) font_query: String,
    /// The fonts on the computer, as last asked (none until the font menu is first opened).
    pub(crate) font_list: Option<Vec<String>>,
    /// The computer's fonts handed to egui, so text being typed is shown in them.
    pub(crate) egui_fonts: std::collections::HashSet<String>,
    /// Files being transcribed (Transcribe a Video or Sound File…).
    pub transcripts: crate::transcribe::Transcripts,
    /// A recording being read on a thread of its own.
    pub(crate) opening_video: Option<OpeningVideo>,
    /// The recording being read is fresh from the service: it follows the pointer by itself once
    /// it's shown (Settings, Recording).
    pub(crate) follow_pending: bool,
    /// Recordings to add to a video once it's open (Record More's, handed back for a video that
    /// wasn't open then): the video's file, and theirs.
    pub(crate) add_after_open: Option<(String, Vec<String>)>,
    pub(crate) toast: Option<(String, f64, bool)>,
    /// The last file of the editor's kind, to be opened again once the window is up.
    pub(crate) reopen: crate::reopen::Reopen,
    /// The strip's thumbnails, with the time of the picture each was made from.
    pub(crate) thumbs: std::collections::HashMap<String, (u64, egui::TextureHandle)>,
    pub(crate) recent: Vec<crate::services::RecentItem>,
    pub(crate) recent_at: f64,
    /// What All captures shows: favourites, a program's, a tag's, what's searched for.
    pub(crate) capture_filter: screengrabcraft_model::library::Filter,
    /// The listed captures' tags, favourites and programs, as the host last said.
    pub(crate) library: screengrabcraft_model::Library,
    /// The capture whose tags are being changed in All captures, and the tag being typed.
    pub(crate) tagging: Option<String>,
    pub(crate) new_tag: String,
    /// The captures chosen in All captures (Ctrl+click), for Batch Changes or a PDF.
    pub(crate) chosen_captures: Vec<String>,
    pub services: Box<dyn Services>,
    /// Set when the window should close (the host closes it).
    pub quit_requested: bool,
    /// Whether the window may close now (everything saved, or the owner said so).
    pub close_confirmed: bool,
    fonts_installed: bool,
    theme_applied: Option<screengrabcraft_model::Theme>,
    pub(crate) pointer_px: Option<(i32, i32)>,
    /// Remove Background at work, and the Make a Colour Transparent window.
    pub(crate) background: crate::background::State,
    /// Grab Text at work, and the text it read.
    pub(crate) grab_text: crate::grab_text::State,
    /// QR codes read, or one being made, in their window.
    pub(crate) qr: crate::qr::State,
    /// Batch Changes, while its window is open.
    pub(crate) batch: Option<crate::batch::Batch>,
    /// Hide Personal Details: its window, and the reader at work for it.
    pub(crate) details: crate::details::State,
    /// Simplify, while it reads the text.
    pub(crate) simplify: crate::simplify::State,
    /// Edit Text in the Picture: the reader at work, and the lines offered to pick from.
    pub(crate) edit_text: crate::edit_text::State,
    /// The Shape tool draws a polygon of points clicked one by one (its "Points clicked").
    pub(crate) polygon_points: bool,
    /// The corners of that polygon clicked so far.
    pub(crate) polygon_draft: Vec<screengrabcraft_model::Pt>,
}

const TOAST_SECS: f64 = 3.5;

/// A recording being read on a thread of its own (a long one takes a while).
pub(crate) struct OpeningVideo {
    pub name: String,
    pub path: String,
    /// How far: 0 to 1000 (reading it is the first tenth, its sound's waves the rest).
    pub progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// The recording and its sound's waves, or why not, once read.
    #[allow(clippy::type_complexity)]
    pub done: std::sync::Arc<std::sync::Mutex<Option<Result<(screengrabcraft_media::recording::Recording, crate::video::Waves), String>>>>,
    /// The service said captions are being made for it.
    pub captions_coming: bool,
    /// Opened again as the editor started: if it can't be read, nothing is said and the next of
    /// these is tried (see `reopen.rs`).
    pub next: Option<Vec<String>>,
}

impl Editor {
    pub fn new(services: Box<dyn Services>, settings: EditorSettings) -> Editor {
        let blank = blank_picture();
        // The drawing tool last picked, if it is still one of the tools.
        let tool =
            settings.tool.map(Tool::Draw).filter(|t| t.is_shape() || Tool::ALL.iter().any(|(b, ..)| b == t)).unwrap_or(Tool::Draw(Kind::Arrow));
        Editor {
            session: Session::new(Document::new(blank.clone())),
            settings,
            project_path: None,
            picture_path: None,
            original: Some(blank),
            saver: crate::autosave::Saver::default(),
            trashing: Vec::new(),
            save_problem: None,
            name: "Untitled".to_string(),
            tool,
            previews: std::collections::HashMap::new(),
            props_editing: false,
            pasted_on_press: false,
            view: View::default(),
            renderer: Renderer::new(),
            tiles: Vec::new(),
            shown: None,
            texture_key: (0, None),
            checker: None,
            drag: None,
            playback: None,
            video: None,
            kind: EditorKind::Pictures,
            video_path: None,
            video_epoch: 0,
            editing: None,
            resume_editing: None,
            edit_buffer: String::new(),
            spell: crate::spell::State::default(),
            last_dark: None,
            crop: None,
            area: None,
            area_mode: crate::selection::AreaMode::default(),
            wand_tolerance: 32,
            wand_contiguous: true,
            chosen: None,
            area_tint: None,
            eraser_width: 20.0,
            eraser_colour: None,
            everything: None,
            dialog: None,
            effects: crate::effects::Effects::default(),
            pending: None,
            saving: None,
            saving_project: false,
            grown: None,
            named_bar_width: NAMED_BAR_WIDTH,
            welcome: false,
            window_full: false,
            saving_transcript: None,
            transcripts: Default::default(),
            saving_video: false,
            saving_video_as: false,
            still: None,
            still_seconds: crate::save_as::DEFAULT_STILL_SECONDS,
            stamp_query: String::new(),
            own_stamp: None,
            theme_draft: None,
            guides: Vec::new(),
            guide_drag: None,
            customizing_bar: None,
            measured: None,
            snap: None,
            snap_lines: Vec::new(),
            own_stamps: None,
            own_stamp_pictures: std::collections::HashMap::new(),
            adding_stamp: false,
            choosing_watermark: false,
            compose: None,
            adding_pictures: false,
            watermark_picture: None,
            font_query: String::new(),
            font_list: None,
            egui_fonts: std::collections::HashSet::new(),
            opening_video: None,
            follow_pending: false,
            add_after_open: None,
            toast: None,
            reopen: Default::default(),
            thumbs: std::collections::HashMap::new(),
            recent: Vec::new(),
            recent_at: f64::NEG_INFINITY,
            capture_filter: Default::default(),
            library: Default::default(),
            tagging: None,
            new_tag: String::new(),
            chosen_captures: Vec::new(),
            services,
            quit_requested: false,
            close_confirmed: false,
            fonts_installed: false,
            theme_applied: None,
            pointer_px: None,
            background: crate::background::State::default(),
            grab_text: crate::grab_text::State::default(),
            qr: crate::qr::State::default(),
            batch: None,
            details: crate::details::State::default(),
            simplify: crate::simplify::State::default(),
            edit_text: crate::edit_text::State::default(),
            polygon_points: false,
            polygon_draft: Vec::new(),
        }
    }

    /// Whether the look changed since the last frame (the canvas's checks are redrawn).
    pub(crate) fn theme_changed(&mut self, ctx: &egui::Context) -> bool {
        let dark = ctx.global_style().visuals.dark_mode;
        let changed = self.last_dark.is_some_and(|d| d != dark);
        self.last_dark = Some(dark);
        changed
    }

    // ---- messages ----

    /// The picture grew or was cut at its left or top, everything on it moving by `shift`: the view
    /// stays on what it showed, and what is marked on the picture (an area, a crop) moves along.
    pub(crate) fn picture_moved(&mut self, shift: screengrabcraft_model::Pt) {
        self.view.grew(shift, &self.session.doc.base);
        self.area = self.area.map(|a| a.translate(shift));
        if let Some(c) = &mut self.chosen {
            c.translate(shift);
        }
        self.crop = self.crop.map(|c| c.translate(shift));
        for g in &mut self.guides {
            g.at += if g.across { shift.y } else { shift.x };
        }
        if let Some(st) = &mut self.snap {
            st.origin = st.origin.translate(shift);
        }
    }

    /// The notice showing at the bottom, if any (for tests).
    pub fn toast_text(&self) -> Option<&str> {
        self.toast.as_ref().map(|(t, ..)| t.as_str())
    }

    pub fn toast(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.toast = Some((text.into(), ctx.input(|i| i.time), false));
    }

    pub fn error(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let text = text.into();
        log::warn!("{text}");
        self.toast = Some((text, ctx.input(|i| i.time), true));
    }

    // ---- documents ----

    /// Runs an engine command and reports a failure.
    pub fn run(&mut self, ctx: &egui::Context, id: &str, params: Value) -> Option<Value> {
        match self.session.execute(id, &params) {
            Ok(v) => Some(v),
            Err(e) => {
                self.error(ctx, e.to_string());
                None
            }
        }
    }

    fn replace_document(&mut self, doc: Document, name: String, project: Option<String>, picture: Option<String>, original: Option<Raster>) {
        self.video = None;
        self.video_path = None;
        self.video_epoch += 1;
        self.welcome = false;
        // Something else is open now (a capture, a paste, a new picture): not the last file.
        self.reopen = crate::reopen::Reopen::Off;
        self.session.replace(doc);
        self.name = name;
        self.guides.clear();
        self.guide_drag = None;
        self.project_path = project;
        self.picture_path = picture;
        self.original = original;
        self.saver.reset();
        self.save_problem = None;
        self.drag = None;
        self.playback = None;
        self.editing = None;
        self.props_editing = false;
        self.crop = None;
        // An area or Select All of the last picture means nothing in this one.
        self.area = None;
        self.everything = None;
        self.view.fit_pending = true;
        if self.tool == Tool::Crop {
            self.tool = Tool::Select;
        }
    }

    /// An empty picture with no file (it gets one on its first change).
    pub(crate) fn blank_document(&mut self) {
        let blank = blank_picture();
        self.replace_document(Document::new(blank.clone()), "Untitled".to_string(), None, None, Some(blank));
    }

    /// As a newly started editor: an empty picture, no dialog, nothing waiting to happen. For a
    /// window closed (once everything was saved) while the program stays ready out of sight.
    pub fn start_over(&mut self) {
        self.blank_document();
        self.welcome = true;
        self.dialog = None;
        self.pending = None;
        self.save_problem = None;
        self.quit_requested = false;
        self.close_confirmed = false;
    }

    /// Offers the ways to start, on the canvas, while the picture is the empty one the window
    /// started with (the host says so when it was started with nothing to open).
    pub fn offer_welcome(&mut self) {
        self.welcome = self.video.is_none() && self.picture_path.is_none() && self.project_path.is_none() && !self.session.can_undo();
    }

    /// The ways to start, in the middle of the canvas, until something is opened or drawn (or it
    /// is put away): a capture, a recording, a file, the clipboard.
    fn welcome_card(&mut self, ctx: &egui::Context) {
        if !self.welcome {
            return;
        }
        // Anything done to the picture, and it's a picture being worked on.
        if self.session.can_undo() || !self.session.doc.objects.is_empty() || self.editing.is_some() {
            self.welcome = false;
            return;
        }
        // Nor while the last picture is about to be opened again (a frame or two).
        if self.dialog.is_some() || self.opening_video.is_some() || self.reopen != crate::reopen::Reopen::Off {
            return;
        }
        let t = Tokens::get(ctx);
        let canvas = self.view.canvas;
        if canvas.width() < 380.0 || canvas.height() < 300.0 {
            return;
        }
        let can_capture = self.services.can_capture();
        let mut chosen = None;
        egui::Area::new(egui::Id::new("welcome-card")).order(egui::Order::Middle).pivot(egui::Align2::CENTER_CENTER).fixed_pos(canvas.center()).show(
            ctx,
            |ui| {
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(egui::Stroke::new(1.0, t.border))
                    .corner_radius(crate::widgets::WINDOW_RADIUS)
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 24,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(if t.dark { 110 } else { 40 }),
                    })
                    .inner_margin(egui::Margin::same(20))
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.label(egui::RichText::new("Nothing open yet").font(crate::widgets::strong_font(ctx, 18.0)).color(t.text));
                        ui.add_space(2.0);
                        let how = if can_capture {
                            "Start with one of these, or drop a picture or a video on the window."
                        } else {
                            "Open a picture, paste one, or drop one on the window."
                        };
                        ui.label(egui::RichText::new(how).size(12.5).color(t.muted));
                        ui.add_space(12.0);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let mut rows = Vec::new();
                        if can_capture {
                            rows.push((Icon::Capture, "Capture an Area", "Ctrl+Shift+N", Welcome::Capture));
                            rows.push((Icon::Record, "Record a Video", "", Welcome::Record));
                        }
                        rows.push((Icon::Open, "Open a Picture or a Video…", "Ctrl+O", Welcome::Open));
                        rows.push((Icon::Copy, "Paste from the Clipboard", "Ctrl+V", Welcome::Paste));
                        for (icon, label, key, what) in rows {
                            if welcome_row(ui, icon, label, key).clicked() {
                                chosen = Some(what);
                            }
                        }
                        ui.add_space(8.0);
                        let link =
                            ui.add(egui::Button::new(egui::RichText::new("Or draw on this blank picture").size(12.5).color(t.accent)).frame(false));
                        if link.on_hover_text("Puts this away: the white picture behind it is yours to draw on").clicked() {
                            chosen = Some(Welcome::Blank);
                        }
                    });
            },
        );
        match chosen {
            Some(Welcome::Capture) => {
                if let Err(e) = self.services.new_capture(CaptureMode::Region) {
                    self.error(ctx, e);
                }
            }
            Some(Welcome::Record) => {
                if let Err(e) = self.services.new_capture(CaptureMode::Production) {
                    self.error(ctx, e);
                }
            }
            Some(Welcome::Open) => self.services.request_open(),
            Some(Welcome::Paste) => self.paste(ctx, true),
            Some(Welcome::Blank) => self.welcome = false,
            None => {}
        }
    }

    /// Opens a picture or project from its bytes, once the document open now is saved. A file of
    /// the other editor's kind with a path goes to that editor's window instead, where there is
    /// one, and nothing here changes.
    pub fn open_file(&mut self, ctx: &egui::Context, file: OpenedFile) {
        if self.hand_over(ctx, &file) {
            return;
        }
        if self.ready_to_leave() {
            self.open_now(ctx, file);
        } else {
            self.pending = Some(Pending::Open(file));
        }
    }

    /// A file for the other editor, handed to its window: true when it took it.
    fn hand_over(&mut self, ctx: &egui::Context, file: &OpenedFile) -> bool {
        let Some(path) = file.path.as_deref() else { return false };
        let recording = screengrabcraft_media::recording::sniff(&file.bytes) || (file.bytes.is_empty() && is_recording_path(path));
        if recording == (self.kind == EditorKind::Video) || !self.services.open_in_other_editor(path, recording) {
            return false;
        }
        let other = if recording { EditorKind::Video } else { EditorKind::Pictures };
        self.toast(ctx, format!("{} opened in the {}", file_name(path), other.name().trim_start_matches("ScreenGrabCraft ")));
        true
    }

    /// Offers to play the document's file, if it's an animated GIF.
    fn offer_playback(&mut self, player: Option<Player>) {
        self.playback = player.map(|p| crate::playback::Playback::new(p, self.session.revision()));
    }

    pub(crate) fn open_now(&mut self, ctx: &egui::Context, mut file: OpenedFile) {
        // A video recording: read where it is (they can be large), or from its bytes.
        if screengrabcraft_media::recording::sniff(&file.bytes) {
            let name = file.name.clone();
            self.open_video(ctx, Box::new(std::mem::take(&mut file.bytes)), file.path.clone(), name);
            return;
        }
        if file.bytes.is_empty()
            && let Some(p) = file.path.as_deref().filter(|p| is_recording_path(p))
        {
            let p = p.to_string();
            self.open_video_path(ctx, &p);
            return;
        }
        let stem = std::path::Path::new(&file.name).file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_string();
        if project::sniff(&file.bytes) {
            match project::read(&file.bytes) {
                Ok(p) => {
                    self.replace_document(p.doc, stem, file.path.clone(), None, p.original);
                    self.session.restore_history(p.history);
                    if p.skipped > 0 {
                        self.error(ctx, format!("{} annotation(s) in the file could not be read and were left out", p.skipped));
                    }
                }
                Err(e) => self.error(ctx, format!("{}: {e}", file.name)),
            }
        } else {
            match screengrabcraft_render::decode(&file.bytes) {
                Ok(r) => {
                    let player = Player::open(std::mem::take(&mut file.bytes));
                    // A capture's annotations are kept beside it, if they were saved before.
                    let side = file.path.as_ref().map(|p| sibling_project(p));
                    let saved = match side.as_ref().map(|s| self.services.read_file(s)) {
                        Some(Ok(bytes)) => match project::read(&bytes) {
                            Ok(p) => Some(p),
                            Err(e) => {
                                let side = side.as_deref().map(file_name).unwrap_or_default();
                                self.error(ctx, format!("{side} could not be read, so the annotations in it were left out: {e}"));
                                None
                            }
                        },
                        _ => None,
                    };
                    match saved {
                        Some(p) => {
                            // A side file from before the original was kept in it: the picture
                            // beside it was never written again, so it still is the original.
                            let original = if p.tells_original { p.original } else { Some(r) };
                            self.replace_document(p.doc, stem, side, file.path.clone(), original);
                            // Undo goes on back through what was done before it was closed.
                            self.session.restore_history(p.history);
                            self.offer_playback(player);
                            self.toast(ctx, "Opened with the annotations saved for it");
                        }
                        None => {
                            let mut doc = Document::new(r.clone());
                            doc.meta.source = Some(file.name.clone());
                            self.replace_document(doc, stem, None, file.path.clone(), Some(r));
                            self.offer_playback(player);
                        }
                    }
                }
                Err(e) => self.error(ctx, format!("{}: {e}", file.name)),
            }
        }
        // Only a file that opened is one to open again.
        if let Some(p) = &file.path
            && (self.picture_path.as_deref() == Some(p.as_str()) || self.project_path.as_deref() == Some(p.as_str()))
        {
            self.remember_file(p);
            self.services.save_settings(&self.settings);
        }
    }

    /// Opens a video recording: the window becomes the video editor.
    pub fn open_video(&mut self, ctx: &egui::Context, source: Box<dyn screengrabcraft_media::recording::Source>, path: Option<String>, name: String) {
        match screengrabcraft_media::recording::Recording::open(source) {
            Ok(rec) => {
                let waves = crate::video::waves(&rec, &|_| {});
                self.show_video(ctx, rec, waves, path, &name, false);
            }
            Err(e) => self.error(ctx, format!("{name}: {e}")),
        }
    }

    /// A recording read: the window becomes its video editor.
    fn show_video(
        &mut self,
        ctx: &egui::Context,
        rec: screengrabcraft_media::recording::Recording,
        waves: crate::video::Waves,
        path: Option<String>,
        name: &str,
        captions_coming: bool,
    ) {
        if let Some(mut old) = self.video.take() {
            old.save_now(self, ctx);
        }
        // Never edited: opened for the first time.
        let fresh = rec.timeline.is_none();
        let stem = std::path::Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or("Video").to_string();
        let mut view = crate::video::VideoView::with_waves(rec, waves, path.clone(), stem);
        if captions_coming {
            view.expect_captions(ctx.input(|i| i.time));
        }
        // The other recordings it plays from, read again; the first time a new recording of
        // several cameras or microphones opens, which of them are in the video is asked.
        view.read_sources(self, ctx);
        if fresh && path.is_some() {
            view.pick_own_sources();
        }
        // Recordings waiting to be added to it (Record More's, handed back while it wasn't open).
        if let Some((project, files)) = self.add_after_open.take() {
            if path.as_deref().is_some_and(|p| same_path(p, &project)) {
                view.add_new_recordings(self, ctx, &files);
            } else {
                self.add_after_open = Some((project, files));
            }
        }
        self.video = Some(view);
        self.video_path = path.clone();
        self.video_epoch += 1;
        self.reopen = crate::reopen::Reopen::Off;
        if let Some(p) = &path {
            self.remember_file(p);
            self.services.save_settings(&self.settings);
        }
        if std::mem::take(&mut self.follow_pending) {
            self.follow_by_itself();
        }
    }

    /// The recording just handed over by the service, fresh from recording, follows the pointer by
    /// itself when Settings, Recording says so: the video zooms in where the pointer works and
    /// back out, as Follow the Pointer does (one step to undo). Being read still, once it's shown.
    pub fn follow_new_recording(&mut self) {
        if self.opening_video.is_some() {
            self.follow_pending = true;
        } else {
            self.follow_by_itself();
        }
    }

    fn follow_by_itself(&mut self) {
        if !self.services.auto_follow() {
            return;
        }
        if let Some(v) = self.video.as_mut() {
            match v.follow_by_itself() {
                Ok(()) => log::info!("the new recording follows the pointer by itself"),
                Err(why) => log::info!("the new recording doesn't follow the pointer by itself: {why}"),
            }
        }
    }

    /// Recordings handed back to be added to the video `project` (Record More's): added to it if
    /// it's open (through the window that picks their sources), else it's opened first (what's
    /// open saved) and they're added once it is. A project that isn't a recording, or isn't there
    /// any more, leaves them to open on their own.
    pub fn add_recordings_to(&mut self, ctx: &egui::Context, project: &str, files: &[String]) {
        let files: Vec<String> = files.iter().take(8).cloned().collect();
        if files.is_empty() {
            return;
        }
        let open = self.video.as_ref().and_then(|v| v.path.as_deref()).is_some_and(|p| same_path(p, project));
        if open {
            if let Some(mut v) = self.video.take() {
                v.add_new_recordings(self, ctx, &files);
                self.video = Some(v);
            }
            return;
        }
        if !is_recording_path(project) || !self.services.file_exists(project) {
            self.error(ctx, format!("{} isn't there any more: the new recording opens on its own", file_name(project)));
            for f in &files {
                self.open_path(ctx, f);
            }
            return;
        }
        self.add_after_open = Some((project.to_string(), files));
        self.open_path(ctx, project);
    }

    /// The service says captions are being made for the recording just handed over: the video
    /// editor waits for them (once it's open, if it's still being read).
    pub fn expect_captions(&mut self, now: f64) {
        if let Some(o) = &mut self.opening_video {
            o.captions_coming = true;
        } else if let Some(v) = self.video.as_mut() {
            v.expect_captions(now);
        }
    }

    fn open_video_path(&mut self, ctx: &egui::Context, path: &str) {
        match self.services.open_recording(path) {
            // A long recording takes a while to read: on a thread of its own, the window saying so
            // meanwhile. (In a browser, at once.)
            #[cfg(not(target_arch = "wasm32"))]
            Ok(source) => self.open_video_in_background(ctx, source, path),
            #[cfg(target_arch = "wasm32")]
            Ok(source) => self.open_video(ctx, source, Some(path.to_string()), file_name(path)),
            Err(e) => self.error(ctx, format!("{path}: {e}")),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_video_in_background(&mut self, ctx: &egui::Context, source: Box<dyn screengrabcraft_media::recording::Source>, path: &str) {
        use std::sync::atomic::Ordering;
        let opening = OpeningVideo {
            name: file_name(path),
            path: path.to_string(),
            progress: Default::default(),
            done: Default::default(),
            captions_coming: false,
            next: None,
        };
        let (progress, done, wake) = (opening.progress.clone(), opening.done.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("open-recording".into()).spawn(move || {
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let rec = screengrabcraft_media::recording::Recording::open(source).map_err(|e| e.to_string())?;
                // Reading it is the first tenth; its sound's waves the rest.
                progress.store(100, Ordering::Relaxed);
                wake.request_repaint();
                let all = crate::video::wave_work(&rec).max(1);
                let waves = crate::video::waves(&rec, &|n| {
                    progress.store(100 + (n.saturating_mul(900) / all).min(900) as u32, Ordering::Relaxed);
                });
                Ok((rec, waves))
            }))
            .unwrap_or_else(|_| Err("the recording couldn't be read".to_string()));
            if let Ok(mut d) = done.lock() {
                *d = Some(read);
            }
            wake.request_repaint();
        });
        match spawned {
            Ok(_) => self.opening_video = Some(opening),
            Err(e) => self.error(ctx, format!("{path}: {e}")),
        }
    }

    /// A recording being read has been: its video editor, or why not.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn poll_opening(&mut self, ctx: &egui::Context) {
        let Some(o) = &self.opening_video else { return };
        let done = o.done.lock().ok().and_then(|mut d| d.take());
        let Some(read) = done else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let Some(o) = self.opening_video.take() else { return };
        match (read, o.next) {
            (Ok((rec, waves)), _) => self.show_video(ctx, rec, waves, Some(o.path), &o.name, o.captions_coming),
            // The last recording, opened again at the start: the one before it is tried instead.
            (Err(e), Some(next)) => {
                log::info!("start: the last recording ({}) couldn't be read: {e}", o.name);
                self.reopen_first(ctx, next);
            }
            (Err(e), None) => self.error(ctx, format!("{}: {e}", o.name)),
        }
    }

    /// While a recording is being read: a window saying so, with how far it has got.
    fn opening_window(&self, ctx: &egui::Context) {
        let Some(o) = &self.opening_video else { return };
        let t = crate::theme::Tokens::get(ctx);
        let p = o.progress.load(std::sync::atomic::Ordering::Relaxed).min(1000);
        egui::Modal::new(egui::Id::new("opening-recording")).frame(crate::widgets::window_frame(&ctx.global_style())).show(ctx, |ui| {
            ui.set_width(420.0);
            crate::widgets::title_bar(ui, "Opening the Recording");
            crate::widgets::content(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(t.accent));
                    ui.label(egui::RichText::new(&o.name).strong().color(t.text));
                });
                ui.add_space(8.0);
                let what = if p < 100 { "Reading the recording…" } else { "Drawing its sound…" };
                ui.label(egui::RichText::new(what).color(t.muted));
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(p as f32 / 1000.0).show_percentage().animate(true));
            });
        });
    }

    /// Opens a file by path through the host.
    pub fn open_path(&mut self, ctx: &egui::Context, path: &str) {
        // A made video plays in the system's own player.
        if std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            self.services.open_with_system(path);
            return;
        }
        if is_recording_path(path) {
            let file = OpenedFile { name: file_name(path), path: Some(path.to_string()), bytes: Vec::new() };
            self.open_file(ctx, file);
            return;
        }
        match self.services.read_file(path) {
            Ok(bytes) => {
                let name = std::path::Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path).to_string();
                self.open_file(ctx, OpenedFile { name, path: Some(path.to_string()), bytes });
            }
            Err(e) => self.error(ctx, format!("{path}: {e}")),
        }
    }

    /// Starts editing a fresh picture (a paste, or a capture handed over without a file), once
    /// the document open now is saved. It gets a file of its own on its first change.
    pub fn open_picture(&mut self, raster: Raster, name: Option<String>) {
        if self.ready_to_leave() {
            self.open_picture_now(raster, name);
        } else {
            self.pending = Some(Pending::Picture(raster, name));
        }
    }

    fn open_picture_now(&mut self, raster: Raster, name: Option<String>) {
        let n = name.unwrap_or_else(|| "Pasted picture".to_string());
        self.replace_document(Document::new(raster.clone()), n, None, None, Some(raster));
    }

    /// Pasted text becomes a text box in the middle of the view.
    fn paste_text(&mut self, ctx: &egui::Context, text: &str) {
        let text: String = text.chars().take(4000).collect();
        let style = self.tool_style(Kind::Text);
        let (dw, dh) = (self.session.doc.width() as f32, self.session.doc.height() as f32);
        let width = (dw * 0.4).clamp(160.0, 520.0).min(dw);
        let c = self.view.to_image(self.view.canvas.center());
        let at = screengrabcraft_model::Pt::new((c.x - width / 2.0).clamp(0.0, (dw - width).max(0.0)), c.y.clamp(0.0, (dh - 40.0).max(0.0)));
        let rect = screengrabcraft_render::text::fit_box(&text, &style, at, Some(width));
        self.session.begin("Paste Text");
        match self.session.doc.add(screengrabcraft_model::Shape::Text { rect, text }, style) {
            Ok(id) => {
                self.session.doc.bring_inside(id);
                self.session.selection = vec![id];
                self.session.commit();
                self.tool = Tool::Select;
            }
            Err(e) => {
                self.session.cancel();
                self.error(ctx, e.to_string());
            }
        }
    }

    pub(crate) fn paste(&mut self, ctx: &egui::Context, as_new: bool) {
        let Some(pic) = self.services.paste_image() else {
            let text = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(t) if !t.trim().is_empty() => Some(t.clone()),
                    _ => None,
                })
            });
            match text {
                Some(t) if !as_new => self.paste_text(ctx, &t),
                _ => self.error(ctx, "There is no picture on the clipboard"),
            }
            return;
        };
        if as_new {
            self.open_picture(pic, None);
            return;
        }
        // Into the picture, as a placed picture no larger than most of it.
        let (dw, dh) = (self.session.doc.width() as f32, self.session.doc.height() as f32);
        let (pw, ph) = (pic.width() as f32, pic.height() as f32);
        let f = (dw * 0.8 / pw).min(dh * 0.8 / ph).min(1.0);
        let (w, h) = (pw * f, ph * f);
        let rect = Rect::new((dw - w) / 2.0, (dh - h) / 2.0, w, h);
        self.session.begin("Paste");
        let key = match self.session.doc.add_image(pic) {
            Ok(k) => k,
            Err(e) => {
                self.session.cancel();
                self.error(ctx, e.to_string());
                return;
            }
        };
        match self.session.doc.add(screengrabcraft_model::Shape::Image { rect, image: key }, Kind::Image.default_style()) {
            Ok(id) => {
                self.session.selection = vec![id];
                self.session.commit();
                self.tool = Tool::Select;
            }
            Err(e) => {
                self.session.cancel();
                self.error(ctx, e.to_string());
            }
        }
    }

    /// The document flattened.
    pub fn flattened(&mut self) -> Option<Raster> {
        screengrabcraft_render::render(&self.session.doc)
    }

    /// Copy: the area selected with the Selection tool, else the annotations selected (alone,
    /// on see-through, cut to what they cover), else the whole picture as shown. After Select
    /// All, everything is selected: the whole picture as shown.
    pub fn copy(&mut self, ctx: &egui::Context) {
        if self.area.is_none() && !self.session.selected().is_empty() && !self.everything_selected() {
            let n = self.session.selected().len();
            let Some(pic) = self.selection_picture() else { return };
            match self.services.copy_image(&pic) {
                Ok(()) => self.toast(ctx, if n == 1 { "Copied the selected annotation" } else { "Copied the selected annotations" }),
                Err(e) => self.error(ctx, e),
            }
            return;
        }
        let Some(pic) = self.flattened() else { return };
        // An area: just it, see-through outside its shape.
        let pic = match self.area_region() {
            Some(reg) => match screengrabcraft_render::region::piece(&pic, &reg) {
                Some(p) => p,
                None => return,
            },
            None => pic,
        };
        match self.services.copy_image(&pic) {
            Ok(()) => self.toast(ctx, if self.area.is_some() { "Copied the selected area" } else { "Copied to the clipboard" }),
            Err(e) => self.error(ctx, e),
        }
    }

    /// Copy Picture: the whole picture as shown, whatever is selected.
    /// Print: the picture as shown, with its annotations, to the system's printing window.
    pub fn print(&mut self, ctx: &egui::Context) {
        if let Err(why) = self.services.can_print() {
            self.error(ctx, why);
            return;
        }
        let Some(picture) = self.flattened() else {
            self.error(ctx, "The picture could not be drawn to print it");
            return;
        };
        match self.services.print(&picture, &self.name) {
            Ok(()) => self.toast(ctx, "Sent to the printer: choose the printer and the paper in its window"),
            Err(e) => self.error(ctx, e),
        }
    }

    /// Open With: the picture as shown, with its annotations, handed to a program the owner chooses
    /// in the system's own window for choosing one.
    pub fn open_with(&mut self, ctx: &egui::Context) {
        if let Err(why) = self.services.can_open_with() {
            self.error(ctx, why);
            return;
        }
        let Some(picture) = self.flattened() else {
            self.error(ctx, "The picture could not be drawn to open it elsewhere");
            return;
        };
        if let Err(e) = self.services.open_picture_with(&picture, &self.name) {
            self.error(ctx, e);
        }
    }

    pub fn copy_whole(&mut self, ctx: &egui::Context) {
        let Some(pic) = self.flattened() else { return };
        match self.services.copy_image(&pic) {
            Ok(()) => self.toast(ctx, "Copied the picture"),
            Err(e) => self.error(ctx, e),
        }
    }

    /// Cut: the annotations selected copied, then taken away.
    pub fn cut_selection(&mut self, ctx: &egui::Context) {
        if self.session.selected().is_empty() {
            return;
        }
        let Some(pic) = self.selection_picture() else { return };
        match self.services.copy_image(&pic) {
            Ok(()) => {
                self.run(ctx, "edit.delete", json!({}));
                self.toast(ctx, "Cut to the clipboard");
            }
            Err(e) => self.error(ctx, e),
        }
    }

    /// The annotations selected, drawn as they are and cut to the pixels they cover: on a
    /// see-through picture, or over the picture itself for those that change it (blur,
    /// pixelate, spotlight, magnify), which are nothing without it.
    pub(crate) fn selection_picture(&self) -> Option<Raster> {
        let sel = self.session.selected();
        let doc = &self.session.doc;
        let chosen: Vec<&screengrabcraft_model::Object> = doc.objects.iter().filter(|o| sel.contains(&o.id)).collect();
        if chosen.is_empty() {
            return None;
        }
        let over_picture = chosen.iter().any(|o| matches!(o.shape.kind(), Kind::Blur | Kind::Pixelate | Kind::Spotlight | Kind::Magnify));
        let mut d = doc.clone();
        if !over_picture {
            d.base = Raster::filled(doc.width(), doc.height(), screengrabcraft_model::Color::TRANSPARENT).ok()?;
        }
        d.objects.retain(|o| sel.contains(&o.id));
        let pic = screengrabcraft_render::render(&d)?;
        // Where they are (with room for a shadow), then, on see-through, the pixels drawn.
        let mut around = chosen.iter().map(|o| o.shape.bounds(&o.style)).reduce(|a, b| a.union(b))?;
        if !over_picture {
            around = around.inflate(32.0);
        }
        let (x, y, w, h) = around.pixel_bounds(pic.width(), pic.height())?;
        let piece = pic.crop(x, y, w, h)?;
        if over_picture {
            return Some(piece);
        }
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
        for py in 0..h {
            for px in 0..w {
                if piece.pixel(px, py).is_some_and(|c| c.a > 0) {
                    x0 = x0.min(px);
                    y0 = y0.min(py);
                    x1 = x1.max(px);
                    y1 = y1.max(py);
                }
            }
        }
        if x1 < x0 || y1 < y0 {
            return None;
        }
        piece.crop(x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    }

    /// Cut: the selected area to the clipboard (as shown), and see-through in the picture.
    pub fn cut_area(&mut self, ctx: &egui::Context) {
        let Some(params) = self.area_params() else { return };
        self.copy(ctx);
        if self.run(ctx, "image.erase", params).is_some() {
            self.toast(ctx, "Cut the selected area");
        }
    }

    /// Delete: the selected area made see-through.
    pub fn erase_area(&mut self, ctx: &egui::Context) {
        let Some(params) = self.area_params() else { return };
        self.run(ctx, "image.erase", params);
    }

    /// Fill from Round It: what is in the selected area is taken out of the picture, the colours
    /// round it closing over where it was.
    pub fn fill_area_from_round(&mut self, ctx: &egui::Context) {
        let Some(mut params) = self.area_params() else { return };
        params["fill"] = json!(true);
        self.run(ctx, "image.erase", params);
    }

    /// Crop to Selection: only the selected area is kept.
    pub fn crop_to_area(&mut self, ctx: &egui::Context) {
        let Some(params) = self.area_params() else { return };
        if self.run(ctx, "image.crop", params).is_some() {
            self.area = None;
            self.view.fit_pending = true;
        }
    }

    /// Select All: every annotation, and with them the picture (an area chosen before is let go
    /// of), so that Copy then takes the whole picture as shown.
    pub fn select_all(&mut self, ctx: &egui::Context) {
        self.set_tool(Tool::Select);
        self.area = None;
        // A picture without annotations is still all selected: Select All (the command, which
        // has nothing to select then) isn't asked, so no error is shown.
        if !self.session.doc.objects.is_empty() {
            self.run(ctx, "edit.selectAll", json!({}));
        }
        self.everything = Some(self.session.selected());
    }

    /// Whether what Select All selected is still the selection.
    pub(crate) fn everything_selected(&self) -> bool {
        self.everything.as_ref().is_some_and(|all| *all == self.session.selected())
    }

    /// The whole picture selected with the Selection tool.
    pub fn select_whole_area(&mut self) {
        self.set_tool(Tool::Area);
        self.area = Some(self.session.doc.bounds());
    }

    /// Flatten: the selected annotations drawn into the picture for good, or every one when
    /// none is selected.
    pub fn flatten(&mut self, ctx: &egui::Context, all: bool) {
        let sel = self.session.selected();
        let params = if all || sel.is_empty() { json!({}) } else { json!({"ids": sel.iter().map(|i| i.0).collect::<Vec<_>>()}) };
        if self.run(ctx, "object.flatten", params).is_some() {
            self.toast(ctx, if all || sel.is_empty() { "Flattened every annotation into the picture" } else { "Flattened into the picture" });
        }
    }

    /// Save As…: asks where, and as what: the project, a picture, or a short video of the picture
    /// (see [`crate::save_as`]). In a browser, downloads the project.
    pub fn save_as(&mut self) {
        self.saving = None;
        self.saving_transcript = None;
        self.saving_video = false;
        self.saving_video_as = false;
        let name = format!("{}.{PROJECT_EXT}", self.name);
        if self.services.has_paths() {
            self.saving_project = true;
            let kinds = crate::save_as::image_kinds(&self.services.picture_video_formats());
            self.services.request_save(&name, &crate::save_as::filters(&kinds));
        } else if let Ok(bytes) = project::save_full(&self.session.doc, self.original.as_ref(), Some(&self.session.history())) {
            let _ = self.services.download(&name, &bytes);
            self.session.dirty = false;
        }
    }

    pub fn export(&mut self, format: ImageFormat) {
        self.saving = Some(format);
        self.saving_project = false;
        self.saving_transcript = None;
        self.saving_video = false;
        self.saving_video_as = false;
        let name = format!("{}.{}", self.name, format.extension());
        if self.services.has_paths() {
            self.services.request_save(&name, &[(format.label(), crate::save_as::picture_extensions(format))]);
        } else if let Some(pic) = self.flattened()
            && let Ok(bytes) = screengrabcraft_render::encode(&pic, format, 92)
        {
            let _ = self.services.download(&name, &bytes);
        }
    }

    /// Save As… to a project: from now on the document is that project, saved as it changes.
    fn write_project(&mut self, ctx: &egui::Context, path: &str) {
        match project::save_full(&self.session.doc, self.original.as_ref(), Some(&self.session.history())) {
            Ok(bytes) => match self.services.write_file(path, &bytes) {
                Ok(()) => {
                    // Saved somewhere else, it leaves the picture it came from as it is.
                    if self.picture_path.as_deref().map(sibling_project).as_deref() != Some(path) {
                        self.picture_path = None;
                        self.name = crate::autosave::stem(path);
                    }
                    self.project_path = Some(path.to_string());
                    self.session.dirty = false;
                    self.saver.saved_elsewhere();
                    self.remember_file(path);
                    self.services.save_settings(&self.settings);
                    self.toast(ctx, format!("Saved {}", file_name(path)));
                }
                Err(e) => self.error(ctx, format!("{path}: {e}")),
            },
            Err(e) => self.error(ctx, e.to_string()),
        }
    }

    fn write_export(&mut self, ctx: &egui::Context, path: &str, format: ImageFormat) {
        let format = std::path::Path::new(path).extension().and_then(|e| e.to_str()).and_then(ImageFormat::from_extension).unwrap_or(format);
        let Some(pic) = self.flattened() else { return };
        match screengrabcraft_render::encode(&pic, format, 92) {
            Ok(bytes) => match self.services.write_file(path, &bytes) {
                Ok(()) => {
                    self.settings.export_format = format;
                    self.services.save_settings(&self.settings);
                    self.toast(ctx, format!("Exported {}", file_name(path)));
                }
                Err(e) => self.error(ctx, format!("{path}: {e}")),
            },
            Err(e) => self.error(ctx, e.to_string()),
        }
    }

    /// Export Transcript's file: what was said in the video as edited, as a transcript or as
    /// subtitles by the name's extension (else as asked; a name with none is given that one's).
    fn write_transcript(&mut self, ctx: &egui::Context, path: &str, asked: crate::video::TranscriptFormat) {
        let Some(cues) = self.video.as_ref().map(|v| v.named_lines()).filter(|c| !c.is_empty()) else {
            self.error(ctx, "There are no captions to export");
            return;
        };
        let format = crate::video::TranscriptFormat::of_path(path).unwrap_or(asked);
        let path = match std::path::Path::new(path).extension() {
            Some(_) => path.to_string(),
            None => format!("{path}.{}", format.extension()),
        };
        match self.services.write_file(&path, format.write(&cues).as_bytes()) {
            Ok(()) => {
                self.toast(ctx, format!("Exported {}", file_name(&path)));
                // Where it went: its folder, with it selected.
                self.services.open_folder(Some(&path));
            }
            Err(e) => self.error(ctx, format!("{path}: {e}")),
        }
    }

    fn poll_dialogs(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.services.poll_dialog() else { return };
        match answer {
            DialogResult::Opened(files) => {
                let adding = std::mem::take(&mut self.adding_stamp);
                if std::mem::take(&mut self.adding_pictures) {
                    self.compose_files(ctx, files);
                    return;
                }
                let watermark = std::mem::take(&mut self.choosing_watermark);
                if let Some(f) = files.into_iter().next() {
                    if watermark {
                        self.watermark_file(ctx, &f);
                    } else if adding {
                        crate::stamps::add_file(self, ctx, &f);
                    } else {
                        self.open_file(ctx, f);
                    }
                }
            }
            DialogResult::Transcribe(paths) => self.transcribe_files(ctx, &paths),
            // Into the video editor, as its captions.
            DialogResult::Subtitles(files) => {
                if let Some(mut v) = self.video.take() {
                    v.import_subtitles(self, ctx, files);
                    self.video = Some(v);
                }
            }
            // Made into videos together, from the video editor.
            DialogResult::Batch(paths) => {
                if let Some(mut v) = self.video.take() {
                    v.open_batch(self, ctx, &paths);
                    self.video = Some(v);
                }
            }
            // A new video of them, opened here.
            DialogResult::PicturesVideo(paths) => crate::video::new_video_from_pictures(self, ctx, &paths),
            DialogResult::Pictures(paths) => self.open_batch(paths),
            // Into the video editor's media bin.
            DialogResult::Import(paths) => {
                if let Some(mut v) = self.video.take() {
                    v.import_paths(self, ctx, &paths);
                    self.video = Some(v);
                }
            }
            // Into the video open, as tracks of their own.
            DialogResult::AddRecordings(paths) => {
                if let Some(mut v) = self.video.take() {
                    v.add_recording_files(self, ctx, &paths, false);
                    self.video = Some(v);
                }
            }
            // Where Batch Changes' one PDF goes: the batch starts.
            DialogResult::SaveTo(path) if self.batch.as_ref().is_some_and(|b| b.asking) => self.batch_pdf_to(ctx, Some(path)),
            DialogResult::Cancelled if self.batch.as_ref().is_some_and(|b| b.asking) => self.batch_pdf_to(ctx, None),
            DialogResult::SaveTo(path) => {
                if std::mem::take(&mut self.saving_video) {
                    if let Some(v) = self.video.as_mut() {
                        v.export_saved_to(&path);
                    }
                } else if std::mem::take(&mut self.saving_video_as) {
                    // The Video Editor's Save As: a video, or the frame as a picture.
                    if let Some(mut v) = self.video.take() {
                        v.save_as_to(self, ctx, &path);
                        self.video = Some(v);
                    }
                } else if let Some(format) = self.saving_transcript.take() {
                    self.write_transcript(ctx, &path, format);
                } else if self.saving_project && !path.to_ascii_lowercase().ends_with(&format!(".{PROJECT_EXT}")) {
                    // Saved under a picture's name: that is an export; under a video's, a video
                    // of the picture (Save as a Video says how long).
                    let f = std::path::Path::new(&path).extension().and_then(|e| e.to_str()).and_then(ImageFormat::from_extension);
                    let video = match crate::save_as::kind_of(&path, &crate::save_as::image_kinds(&self.services.picture_video_formats())) {
                        Some(crate::save_as::SaveKind::Video(v)) => Some(v),
                        _ => None,
                    };
                    match (f, video) {
                        (Some(f), _) => self.write_export(ctx, &path, f),
                        (None, Some(v)) => crate::save_as::choose_still(self, &path, v),
                        (None, None) => self.write_project(ctx, &format!("{path}.{PROJECT_EXT}")),
                    }
                } else if self.saving_project {
                    self.write_project(ctx, &path);
                } else {
                    let f = self.saving.unwrap_or(ImageFormat::Png);
                    self.write_export(ctx, &path, f);
                }
                self.saving = None;
                self.saving_project = false;
            }
            DialogResult::Cancelled => {
                self.adding_stamp = false;
                self.choosing_watermark = false;
                self.adding_pictures = false;
                self.saving = None;
                self.saving_project = false;
                self.saving_transcript = None;
                self.saving_video = false;
                self.saving_video_as = false;
            }
        }
    }

    /// Asked to close the window: true when it may close now. Otherwise the last changes are
    /// being saved, and the window closes once they are (`quit_requested`).
    pub fn close_requested(&mut self) -> bool {
        // A video's edits are written at once (they're small).
        if let Some(mut v) = self.video.take() {
            v.save_now(self, &egui::Context::default());
            self.video = Some(v);
        }
        if self.close_confirmed || self.ready_to_leave() {
            return true;
        }
        self.pending = Some(Pending::Quit);
        false
    }

    // ---- frame ----

    /// Work done every frame, shown or not: dialogs that answered, files dropped on the window.
    pub fn logic(&mut self, ctx: &egui::Context) {
        if !self.fonts_installed {
            crate::install_fonts(ctx);
            crate::wheel_speed(ctx);
            self.fonts_installed = true;
        }
        if self.theme_applied != Some(self.settings.theme) {
            crate::theme::apply(ctx, self.settings.theme);
            self.theme_applied = Some(self.settings.theme);
        }
        self.poll_dialogs(ctx);
        self.poll_opening(ctx);
        self.reopen_step(ctx);
        self.poll_transcripts(ctx);
        let mut dropped: Vec<egui::DroppedFileHandle> = ctx.input(|i| i.raw.dropped_files.clone());
        // Onto the video editor: into its media bin, every one of them; a recording is offered as
        // tracks of their own (or the media bin, as before).
        if !dropped.is_empty()
            && let Some(mut v) = self.video.take()
        {
            let paths: Vec<String> = dropped.iter().filter(|f| f.path().is_absolute()).map(|f| f.path().to_string_lossy().to_string()).collect();
            if !paths.is_empty() {
                let (recordings, media): (Vec<String>, Vec<String>) = paths.into_iter().partition(|p| is_recording_path(p));
                if !media.is_empty() {
                    v.import_paths(self, ctx, &media);
                }
                if !recordings.is_empty() {
                    v.add_recording_files(self, ctx, &recordings, true);
                }
                dropped.clear();
            }
            self.video = Some(v);
        }
        for f in dropped.into_iter().take(1) {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Dropped picture".to_string());
            #[cfg(not(target_arch = "wasm32"))]
            match f.bytes() {
                Ok(bytes) => {
                    let path = f.path().is_absolute().then(|| f.path().to_string_lossy().to_string());
                    self.open_file(ctx, OpenedFile { name, path, bytes });
                }
                Err(e) => self.error(ctx, format!("{name}: {e}")),
            }
            // A browser reads it later; the host hands it over as an opened file.
            #[cfg(target_arch = "wasm32")]
            {
                let _ = name;
                self.services.read_dropped(f);
            }
        }
        self.autosave(ctx);
        let now = ctx.input(|i| i.time);
        if now - self.recent_at > 3.0 {
            self.recent = self.services.recent();
            let paths: Vec<String> = self.recent.iter().map(|r| r.path.clone()).collect();
            self.library = self.services.library(&paths);
            self.recent_at = now;
        }
        // The dot while changes are still to be written.
        let unsaved = self.session.dirty || self.saver.writing();
        let title = match (&self.video, self.kind) {
            (Some(v), _) => format!("{}{} — {}", if v.session.dirty { "• " } else { "" }, v.name, self.kind.name()),
            (None, EditorKind::Video) => self.kind.name().to_string(),
            (None, EditorKind::Pictures) => format!("{}{} — {}", if unsaved { "• " } else { "" }, self.name, self.kind.name()),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    /// The window's contents.
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.reopen_drawn(&ctx);
        // The window is over the whole screen while a video's preview is, and no longer: whatever
        // ends the preview (Esc, the video closed, another capture opened) gives the window back.
        let full = self.video.as_ref().is_some_and(|v| v.full_screen);
        if self.window_full != full {
            self.window_full = full;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(full));
        }
        if self.video.is_some() {
            crate::video::show(self, ui);
            crate::dialogs::show(self, &ctx);
            self.opening_window(&ctx);
            self.paint_toast(&ctx);
            return;
        }
        // The video editor with nothing open: its own start, never a picture to draw on.
        if self.kind == EditorKind::Video {
            crate::video::start_page(self, ui);
            crate::dialogs::show(self, &ctx);
            self.opening_window(&ctx);
            self.paint_toast(&ctx);
            return;
        }
        self.shortcuts(&ctx);
        self.menu_bar(ui);
        self.tool_bar(ui);
        self.status_bar(ui);
        if self.settings.show_tray {
            crate::strip::show(self, ui);
        }
        crate::props::panel(self, ui);
        crate::canvas::show(self, ui);
        self.welcome_card(&ctx);
        crate::dialogs::show(self, &ctx);
        crate::toolbar::show(self, &ctx);
        self.opening_window(&ctx);
        crate::background::show(self, &ctx);
        crate::batch::show(self, &ctx);
        crate::compose::show(self, &ctx);
        crate::grab_text::show(self, &ctx);
        crate::qr::show(self, &ctx);
        crate::details::show(self, &ctx);
        crate::simplify::show(self, &ctx);
        crate::edit_text::show(self, &ctx);
        crate::save_as::show(self, &ctx);
        self.confirm(&ctx);
        self.save_problem_modal(&ctx);
        self.paint_toast(&ctx);
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some()
            || self.compose.is_some()
            || self.still.is_some()
            || self.save_problem.is_some()
            || (self.pending.is_some() && !self.autosaves())
            || self.background.busy()
            || self.grab_text.busy()
            || self.qr.busy()
            || self.batch.is_some()
            || self.details.busy()
            || self.simplify.busy()
            || self.edit_text.busy()
        {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input() || self.editing.is_some();
        let cmd = |k: Key| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let cmd_shift = |k: Key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        if pressed(cmd(Key::O)) {
            self.services.request_open();
        }
        if pressed(cmd_shift(Key::S)) {
            self.save_as();
        } else if pressed(cmd(Key::S)) {
            self.save(ctx);
        }
        if pressed(cmd(Key::E)) {
            self.export(self.settings.export_format);
        }
        if pressed(cmd(Key::P)) {
            self.print(ctx);
        }
        if pressed(cmd_shift(Key::N)) {
            let _ = self.services.new_capture(CaptureMode::Region);
        }
        if pressed(cmd_shift(Key::T)) {
            crate::grab_text::start(self, ctx);
        }
        if typing {
            return;
        }
        if pressed(cmd_shift(Key::Z)) || pressed(cmd(Key::Y)) {
            self.run(ctx, "edit.redo", json!({}));
        } else if pressed(cmd(Key::Z)) {
            self.run(ctx, "edit.undo", json!({}));
        }
        if pressed(cmd(Key::A)) {
            if self.tool == Tool::Area {
                // With the Selection tool, all of the picture.
                self.select_whole_area();
            } else {
                self.select_all(ctx);
            }
        }
        if pressed(cmd(Key::D)) && !self.session.selected().is_empty() {
            self.run(ctx, "edit.duplicate", json!({}));
        }
        if pressed(cmd_shift(Key::I)) && self.area.is_some() {
            self.invert_area();
        }
        if pressed(cmd_shift(Key::G)) && !self.session.selected().is_empty() {
            self.run(ctx, "object.ungroup", json!({}));
        } else if pressed(cmd(Key::G)) && self.session.selected().len() >= 2 {
            self.run(ctx, "object.group", json!({}));
        }
        // Flatten: the selected annotations, or every one when none is selected.
        if pressed(cmd_shift(Key::F)) && !self.session.doc.objects.is_empty() {
            self.flatten(ctx, false);
        }
        // egui hands Ctrl+V over as a Paste event only when the clipboard holds text; with a
        // picture alone there is nothing but the V key's release, so that is the cue then.
        let (paste_event, v_release, shift) = ctx.input(|i| {
            let p = i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
            let r = i.events.iter().find_map(|e| match e {
                egui::Event::Key { key: Key::V, pressed: false, modifiers, .. } if modifiers.command => Some(modifiers.shift),
                _ => None,
            });
            (p, r, i.modifiers.shift)
        });
        if paste_event {
            self.pasted_on_press = true;
            self.paste(ctx, shift);
        } else if let Some(shift) = v_release {
            if self.pasted_on_press {
                self.pasted_on_press = false;
            } else {
                self.paste(ctx, shift);
            }
        }
        // Copy and cut go to text being typed into (or a search box) when there is some.
        let typing = self.editing.is_some() || ctx.egui_wants_keyboard_input();
        if !typing && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy(ctx);
        }
        // Cut: the area selected with the Selection tool, else the annotations selected.
        if !typing && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Cut))) {
            if self.area.is_some() {
                self.cut_area(ctx);
            } else {
                self.cut_selection(ctx);
            }
        }
        if pressed(cmd(Key::Num0)) {
            self.view.fit_pending = true;
        }
        if pressed(cmd(Key::Num1)) {
            self.view.set_zoom(1.0, None);
        }
        if pressed(cmd(Key::Plus)) || pressed(cmd(Key::Equals)) {
            self.view.zoom_by(1.25, None);
        }
        if pressed(cmd(Key::Minus)) {
            self.view.zoom_by(0.8, None);
        }
        let plain = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if plain(Key::Delete) || plain(Key::Backspace) {
            if !self.polygon_draft.is_empty() {
                self.polygon_draft.pop();
            } else if self.area.is_some() {
                self.erase_area(ctx);
            } else if !self.session.selected().is_empty() {
                self.run(ctx, "edit.delete", json!({}));
            }
        }
        if plain(Key::Escape) {
            if !self.polygon_draft.is_empty() {
                self.polygon_draft.clear();
            } else if self.edit_text.picking() {
                self.edit_text.stop();
            } else if crate::eyedropper::active(ctx) {
                // Only the eyedropper goes: the selection it was taking a colour for stays.
                crate::eyedropper::cancel(ctx);
            } else if self.area.is_some() {
                self.area = None;
            } else if self.crop.is_some() {
                self.crop = None;
            } else if self.drag.is_some() {
                self.session.cancel();
                self.drag = None;
            } else {
                self.everything = None;
                self.run(ctx, "edit.selectNone", json!({}));
            }
        }
        if plain(Key::Enter) {
            if self.crop.is_some() {
                self.apply_crop(ctx);
            } else if !self.polygon_draft.is_empty() {
                crate::canvas::close_polygon(self, ctx);
            }
        }
        for (key, dx, dy) in [(Key::ArrowLeft, -1.0, 0.0), (Key::ArrowRight, 1.0, 0.0), (Key::ArrowUp, 0.0, -1.0), (Key::ArrowDown, 0.0, 1.0)] {
            let big = ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key));
            let small = !big && plain(key);
            if (big || small) && !self.session.selected().is_empty() {
                let f = if big { 10.0 } else { 1.0 };
                self.run(ctx, "edit.nudge", json!({"dx": dx * f, "dy": dy * f}));
            }
        }
        for (tool, _, _, key) in Tool::ALL {
            if plain(key) {
                self.set_tool(tool);
            }
        }
    }

    pub fn set_tool(&mut self, tool: Tool) {
        if tool != Tool::Draw(Kind::Polygon) {
            self.polygon_draft.clear();
        }
        if self.tool == Tool::Crop && tool != Tool::Crop {
            self.crop = None;
        }
        if tool != Tool::Area {
            self.area = None;
        }
        self.tool = tool;
        // The Shape button remembers which of its three it draws: round for an ellipse, corners
        // for a polygon (a triangle unless it had some).
        if tool.is_shape() {
            let o = self.settings.options.entry(Kind::Rect).or_default();
            o.round = Some(tool == Tool::Draw(Kind::Ellipse));
            o.sides = if tool == Tool::Draw(Kind::Polygon) { Some(o.sides.unwrap_or(screengrabcraft_model::object::MIN_SIDES)) } else { None };
        }
        // A drawing tool picked is the one the editor starts with next time.
        if let Tool::Draw(kind) = tool
            && self.settings.tool != Some(kind)
        {
            self.settings.tool = Some(kind);
            self.services.save_settings(&self.settings);
        }
        if tool == Tool::Crop {
            self.crop = Some(self.session.doc.bounds());
        }
        // These act on the picture, not on a selection, and the panel shows their own settings.
        if matches!(tool, Tool::Crop | Tool::CutOut | Tool::Fill | Tool::Area) {
            self.session.select(Vec::new());
        }
    }

    pub fn apply_crop(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.crop.take() {
            let r = r.finite();
            if r.w >= 1.0 && r.h >= 1.0 && r != self.session.doc.bounds() {
                self.run(ctx, "image.crop", json!({"x": r.x.round(), "y": r.y.round(), "w": r.w.round(), "h": r.h.round()}));
                self.view.fit_pending = true;
            }
        }
        self.tool = Tool::Select;
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let ctx = ui.ctx().clone();
        egui::Panel::top("menu_bar").frame(egui::Frame::NONE.fill(t.toolbar).inner_margin(egui::Margin::symmetric(8, 3))).show(ui, |ui| {
            egui::MenuBar::new().config(crate::widgets::menu_config()).ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.add(egui::Button::new("New Capture").shortcut_text("Ctrl+Shift+N")).clicked() {
                        if let Err(e) = self.services.new_capture(CaptureMode::Region) {
                            self.error(&ctx, e);
                        }
                        ui.close();
                    }
                    if ui.button("New from Clipboard").clicked() {
                        self.paste(&ctx, true);
                        ui.close();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Open…").shortcut_text("Ctrl+O")).clicked() {
                        self.services.request_open();
                        ui.close();
                    }
                    if self.services.has_paths()
                        && ui
                            .button("Transcribe a Video or Sound File…")
                            .on_hover_text("What's said in it, written down on this computer: a transcript and subtitles beside it")
                            .clicked()
                    {
                        self.services.request_transcribe();
                        ui.close();
                    }
                    let recent = self.settings.recent.clone();
                    ui.add_enabled_ui(!recent.is_empty() && self.services.has_paths(), |ui| {
                        ui.menu_button("Open Recent", |ui| {
                            for p in recent.iter().take(12) {
                                if ui.button(file_name(p)).on_hover_text(p).clicked() {
                                    self.open_path(&ctx, p);
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.separator();
                    if ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S")).clicked() {
                        self.save(&ctx);
                        ui.close();
                    }
                    if ui
                        .add(egui::Button::new("Save As…").shortcut_text("Ctrl+Shift+S"))
                        .on_hover_text("The project, a picture, or a short video of the picture: pick the type in the dialog")
                        .clicked()
                    {
                        self.save_as();
                        ui.close();
                    }
                    if ui
                        .add_enabled(self.can_revert(), egui::Button::new("Revert to Original"))
                        .on_hover_text("The picture as it was captured, with no annotations (Undo brings the changes back)")
                        .clicked()
                    {
                        self.revert_to_original();
                        ui.close();
                    }
                    ui.menu_button("Export As", |ui| {
                        for f in ImageFormat::ALL {
                            if ui.button(f.label()).clicked() {
                                self.export(f);
                                ui.close();
                            }
                        }
                    });
                    if ui.add(egui::Button::new("Copy Picture").shortcut_text("Ctrl+C")).clicked() {
                        self.copy(&ctx);
                        ui.close();
                    }
                    let can_print = self.services.can_print();
                    let print = ui.add_enabled(can_print.is_ok(), egui::Button::new("Print…").shortcut_text("Ctrl+P"));
                    let print = match &can_print {
                        Ok(()) => print.on_hover_text("The picture as shown, with its annotations, to a printer"),
                        Err(why) => print.on_disabled_hover_text(why),
                    };
                    if print.clicked() {
                        self.print(&ctx);
                        ui.close();
                    }
                    let can_open = self.services.can_open_with();
                    let open_with = ui.add_enabled(can_open.is_ok(), egui::Button::new("Open With\u{2026}"));
                    let open_with = match &can_open {
                        Ok(()) => open_with.on_hover_text("The picture as shown, in a program you choose"),
                        Err(why) => open_with.on_disabled_hover_text(why),
                    };
                    if open_with.clicked() {
                        self.open_with(&ctx);
                        ui.close();
                    }
                    if self.services.has_paths()
                        && ui
                            .button("Batch Changes…")
                            .on_hover_text("The same changes (a size, effects, a format, a name) made to many pictures at once")
                            .clicked()
                    {
                        self.open_batch(Vec::new());
                        ui.close();
                    }
                    if self.services.has_paths() {
                        ui.separator();
                        if ui.button("Show Captures Folder").clicked() {
                            self.services.open_folder(None);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Close Window").clicked() {
                        self.quit_requested = true;
                        ui.close();
                    }
                });
                ui.menu_button("Edit", |ui| {
                    let undo = format!("Undo {}", self.session.undo_label().unwrap_or(""));
                    if ui.add_enabled(self.session.can_undo(), egui::Button::new(undo.trim()).shortcut_text("Ctrl+Z")).clicked() {
                        self.run(&ctx, "edit.undo", json!({}));
                        ui.close();
                    }
                    let redo = format!("Redo {}", self.session.redo_label().unwrap_or(""));
                    if ui.add_enabled(self.session.can_redo(), egui::Button::new(redo.trim()).shortcut_text("Ctrl+Y")).clicked() {
                        self.run(&ctx, "edit.redo", json!({}));
                        ui.close();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Paste").shortcut_text("Ctrl+V")).clicked() {
                        self.paste(&ctx, false);
                        ui.close();
                    }
                    let any = !self.session.selected().is_empty();
                    if ui.add_enabled(any, egui::Button::new("Duplicate").shortcut_text("Ctrl+D")).clicked() {
                        self.run(&ctx, "edit.duplicate", json!({}));
                        ui.close();
                    }
                    if ui.add_enabled(any, egui::Button::new("Delete").shortcut_text("Del")).clicked() {
                        self.run(&ctx, "edit.delete", json!({}));
                        ui.close();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Select All").shortcut_text("Ctrl+A")).clicked() {
                        self.select_all(&ctx);
                        ui.close();
                    }
                    ui.separator();
                    for (label, to) in
                        [("Bring to Front", "front"), ("Bring Forward", "forward"), ("Send Backward", "backward"), ("Send to Back", "back")]
                    {
                        if ui.add_enabled(any, egui::Button::new(label)).clicked() {
                            self.run(&ctx, "object.order", json!({"to": to}));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if crate::arrange::items(self, ui) {
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(any, egui::Button::new("Flatten Selected").shortcut_text("Ctrl+Shift+F"))
                        .on_hover_text("Draw the selected annotations into the picture for good")
                        .clicked()
                    {
                        self.flatten(&ctx, false);
                        ui.close();
                    }
                    if ui
                        .add_enabled(!self.session.doc.objects.is_empty(), egui::Button::new("Flatten All"))
                        .on_hover_text("Draw every annotation into the picture for good")
                        .clicked()
                    {
                        self.flatten(&ctx, true);
                        ui.close();
                    }
                    ui.separator();
                    let mut spelling = !self.settings.no_spell_check;
                    if ui
                        .checkbox(&mut spelling, crate::spell::CHECK_SPELLING)
                        .on_hover_text("Words the English word list doesn't know are underlined in red while text and callouts are typed; right-click one for suggestions")
                        .changed()
                    {
                        self.settings.no_spell_check = !spelling;
                        self.services.save_settings(&self.settings);
                    }
                });
                ui.menu_button("Image", |ui| {
                    if ui.add(egui::Button::new("Crop").shortcut_text("K")).clicked() {
                        self.set_tool(Tool::Crop);
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Select an Area").shortcut_text("Q")).clicked() {
                        self.set_tool(Tool::Area);
                        ui.close();
                    }
                    // What is done to the area selected, in a menu of its own (the Image menu
                    // stays short enough for a small screen).
                    let area = self.area.is_some();
                    ui.menu_button("Selected Area", |ui| {
                        if ui.add_enabled(area, egui::Button::new("Cut Area").shortcut_text("Ctrl+X")).clicked() {
                            self.cut_area(&ctx);
                            ui.close();
                        }
                        if ui.add_enabled(area, egui::Button::new("Delete Area").shortcut_text("Del")).clicked() {
                            self.erase_area(&ctx);
                            ui.close();
                        }
                        if ui
                            .add_enabled(area, egui::Button::new("Fill Area from Round It"))
                            .on_hover_text("Takes what is in the area out of the picture: the colours round it close over it")
                            .clicked()
                        {
                            self.fill_area_from_round(&ctx);
                            ui.close();
                        }
                        if ui.add_enabled(area, egui::Button::new("Crop to Selection")).clicked() {
                            self.crop_to_area(&ctx);
                            ui.close();
                        }
                        if ui.add_enabled(area, egui::Button::new("Invert Selection").shortcut_text("Ctrl+Shift+I")).clicked() {
                            self.invert_area();
                            ui.close();
                        }
                    });
                    if ui.add(egui::Button::new("Magic Wand")).on_hover_text("Select the pixels of a colour with a click").clicked() {
                        self.set_tool(Tool::Area);
                        self.area_mode = crate::selection::AreaMode::Wand;
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Eraser").shortcut_text("E")).clicked() {
                        self.set_tool(Tool::Eraser);
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Fill").shortcut_text("F")).clicked() {
                        self.set_tool(Tool::Fill);
                        ui.close();
                    }
                    if ui.button("Trim Borders").clicked() {
                        self.run(&ctx, "image.trim", json!({}));
                        self.view.fit_pending = true;
                        ui.close();
                    }
                    if ui.button("Resize Image…").clicked() {
                        self.dialog = Some(Dialog::resize(&self.session.doc));
                        ui.close();
                    }
                    if ui.button("Canvas Size…").clicked() {
                        self.dialog = Some(Dialog::canvas());
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button("Rotate and Flip", |ui| {
                        for (label, deg) in [("Rotate Right", 90), ("Rotate Left", 270), ("Rotate 180°", 180)] {
                            if ui.button(label).clicked() {
                                self.run(&ctx, "image.rotate", json!({"degrees": deg}));
                                self.view.fit_pending = true;
                                ui.close();
                            }
                        }
                        if ui.button("Rotate by an Angle…").on_hover_text("Turn the picture by any angle; the annotations turn with it").clicked() {
                            self.dialog = Some(Dialog::rotate_any());
                            ui.close();
                        }
                        if ui.button("Flip Horizontal").clicked() {
                            self.run(&ctx, "image.flip", json!({"horizontal": true}));
                            ui.close();
                        }
                        if ui.button("Flip Vertical").clicked() {
                            self.run(&ctx, "image.flip", json!({"horizontal": false}));
                            ui.close();
                        }
                    });
                    ui.separator();
                    if ui.button("Combine Pictures…").on_hover_text("This picture and others side by side, stacked or in a grid").clicked() {
                        self.open_compose(crate::compose::ComposeKind::Combine);
                        ui.close();
                    }
                    if ui.button("Template…").on_hover_text("Pictures laid out on a page with a title and the words of each step").clicked() {
                        self.open_compose(crate::compose::ComposeKind::Template);
                        ui.close();
                    }
                    ui.separator();
                    crate::background::menu(self, ui);
                    ui.separator();
                    crate::grab_text::item(self, ui);
                    crate::qr::read_item(self, ui);
                    crate::qr::make_item(self, ui);
                    crate::details::item(self, ui);
                    crate::edit_text::item(self, ui);
                    ui.separator();
                    crate::simplify::item(self, ui);
                });
                ui.menu_button("Effects", |ui| self.effects_menu(ui));
                ui.menu_button("View", |ui| {
                    if ui.add(egui::Button::new("Zoom to Fit").shortcut_text("Ctrl+0")).clicked() {
                        self.view.fit_pending = true;
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Actual Size").shortcut_text("Ctrl+1")).clicked() {
                        self.view.set_zoom(1.0, None);
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Zoom In").shortcut_text("Ctrl++")).clicked() {
                        self.view.zoom_by(1.25, None);
                        ui.close();
                    }
                    if ui.add(egui::Button::new("Zoom Out").shortcut_text("Ctrl+-")).clicked() {
                        self.view.zoom_by(0.8, None);
                        ui.close();
                    }
                    ui.separator();
                    if ui.checkbox(&mut self.settings.show_tray, "Recent Captures").changed() {
                        self.services.save_settings(&self.settings);
                    }
                    ui.separator();
                    if ui
                        .checkbox(&mut self.settings.show_rulers, "Rulers and Guides")
                        .on_hover_text("Rulers along the top and the left; drag a guide out of one")
                        .changed()
                    {
                        self.services.save_settings(&self.settings);
                    }
                    let mut snap = !self.settings.no_snap;
                    if ui
                        .checkbox(&mut snap, "Snap to Guides")
                        .on_hover_text("What is moved snaps its edges and middle to the guides and to the picture's edges and middle")
                        .changed()
                    {
                        self.settings.no_snap = !snap;
                        self.services.save_settings(&self.settings);
                    }
                    if ui.button("Guides at the Middle").on_hover_text("A guide across and one down the middle of the picture").clicked() {
                        crate::guides::add_middle(self);
                        self.services.save_settings(&self.settings);
                        ui.close();
                    }
                    if ui.add_enabled(!self.guides.is_empty(), egui::Button::new("Clear Guides")).clicked() {
                        self.guides.clear();
                        ui.close();
                    }
                    ui.separator();
                    let mut names = !self.settings.hide_tool_names;
                    if ui
                        .checkbox(&mut names, "Tool Names")
                        .on_hover_text("Each tool's name under its icon, when the window has room for them")
                        .changed()
                    {
                        self.settings.hide_tool_names = !names;
                        self.services.save_settings(&self.settings);
                    }
                    if ui.button("Customize Tool Bar…").on_hover_text("Which tools the tool bar shows, and in what order").clicked() {
                        self.customizing_bar = Some(crate::toolbar::BarDraft::of(&self.settings.tool_bar));
                        ui.close();
                    }
                    ui.menu_button("Theme", |ui| {
                        for (label, th) in [
                            ("Follow the system", screengrabcraft_model::Theme::System),
                            ("Light", screengrabcraft_model::Theme::Light),
                            ("Dark", screengrabcraft_model::Theme::Dark),
                        ] {
                            if ui.radio(self.settings.theme == th, label).clicked() {
                                self.settings.theme = th;
                                self.services.save_settings(&self.settings);
                                ui.close();
                            }
                        }
                    });
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Keyboard Shortcuts").clicked() {
                        self.dialog = Some(Dialog::Shortcuts);
                        ui.close();
                    }
                    if ui.button(format!("About {}", screengrabcraft_model::EDITOR_NAME)).clicked() {
                        self.dialog = Some(Dialog::About);
                        ui.close();
                    }
                });
            });
        });
    }

    /// The Effects menu's items (in the menu bar; the Effects pane has them too, with their settings).
    pub(crate) fn effects_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let groups: [&[(&str, fn() -> Dialog)]; 3] = [
            &[
                ("Brightness and Contrast…", Dialog::brightness),
                ("Hue, Saturation and Gamma…", Dialog::hue),
                ("Replace a Colour…", Dialog::replace),
                ("Sharpen…", Dialog::sharpen),
                ("Blur…", Dialog::blur),
            ],
            &[
                ("Border…", Dialog::border),
                ("Drop Shadow…", Dialog::shadow),
                ("Round Corners…", Dialog::round),
                ("Torn Edge…", Dialog::torn),
                ("Wavy Edge…", Dialog::wavy),
                ("Faded Edge…", Dialog::faded),
                ("Bevel…", Dialog::bevel),
                ("Perspective…", Dialog::perspective),
                ("Page Curl…", Dialog::curl),
                ("Reflection…", Dialog::reflection),
            ],
            &[("Watermark…", Dialog::watermark), ("Capture Details…", Dialog::details)],
        ];
        for (i, group) in groups.into_iter().enumerate() {
            for (label, make) in group {
                if ui.button(*label).clicked() {
                    let mut d = make();
                    if let (Dialog::Watermark { picture, words, .. }, Some((name, _))) = (&mut d, &self.watermark_picture) {
                        *picture = Some(name.clone());
                        *words = false;
                    }
                    self.dialog = Some(d);
                    ui.close();
                }
            }
            if i == 0 {
                ui.separator();
                for (label, id) in [("Grayscale", "effect.grayscale"), ("Sepia", "effect.sepia"), ("Invert Colors", "effect.invert")] {
                    if ui.button(label).clicked() {
                        self.apply_effect(&ctx, id, json!({}));
                        ui.close();
                    }
                }
            }
            ui.separator();
        }
        let area = if self.area.is_some() { "the selected area" } else { "the whole picture" };
        ui.label(egui::RichText::new(format!("Colour changes, Sharpen and Blur: {area}")).small().color(Tokens::get(ui.ctx()).muted));
    }

    /// Runs an effect's command: the colour changes kept to the selected area if there is one,
    /// a watermark's picture lent, the capture's details filled in from what is known of it.
    /// Whether it worked.
    pub(crate) fn apply_effect(&mut self, ctx: &egui::Context, id: &str, params: Value) -> bool {
        let Some(params) = self.effect_params(ctx, id, params) else { return false };
        let done = self.run(ctx, id, params).is_some();
        self.session.lent.clear();
        if done {
            // A border, a shadow, a reflection or a tilt changes the picture's size.
            self.view.fit_pending = true;
        }
        done
    }

    /// An effect's parameters as it is run here: the colour changes kept to the selected area if
    /// there is one, a watermark's picture lent, the capture's details filled in from what is
    /// known of it. None (and the owner told why) when it can't be run.
    fn effect_params(&mut self, ctx: &egui::Context, id: &str, mut params: Value) -> Option<Value> {
        if !params.is_object() {
            params = json!({});
        }
        if Dialog::takes_area(id)
            && let Some(area) = self.area_params()
        {
            params["area"] = area;
        }
        if id == "effect.watermark" && params.get("picture").is_some() {
            match &self.watermark_picture {
                Some((_, pic)) => self.session.lent = vec![pic.clone()],
                None => {
                    self.error(ctx, "Choose a picture for the watermark first");
                    return None;
                }
            }
        }
        if id == "effect.captureDetails" {
            if params.get("time") == Some(&Value::Bool(true)) {
                params["time"] = self.capture_time().map_or(Value::Bool(true), Value::String);
            }
            if params.get("program") == Some(&Value::Bool(true)) {
                params["program"] = self.capture_source().map_or(Value::Bool(false), Value::String);
            }
        }
        Some(params)
    }

    /// Runs an effect preset's effects one after another, as one undo step (the command
    /// `effect.preset`), each as [`Editor::apply_effect`] would. Whether it worked.
    pub(crate) fn apply_preset(&mut self, ctx: &egui::Context, preset: &screengrabcraft_model::presets::EffectPreset) -> bool {
        let mut steps = Vec::with_capacity(preset.steps.len());
        for step in &preset.steps {
            let Some(params) = self.effect_params(ctx, &step.effect, step.params.clone()) else {
                self.session.lent.clear();
                return false;
            };
            steps.push(json!({ "effect": step.effect, "params": params }));
        }
        let done = self.run(ctx, "effect.preset", json!({ "steps": steps })).is_some();
        self.session.lent.clear();
        if done {
            // A border, a shadow, a reflection or a tilt changes the picture's size.
            self.view.fit_pending = true;
        }
        done
    }

    /// Asks for the watermark's picture (it comes back through the open dialog).
    pub(crate) fn choose_watermark(&mut self) {
        self.choosing_watermark = true;
        self.services.request_open();
    }

    /// A picture file picked for the watermark.
    pub(crate) fn watermark_file(&mut self, ctx: &egui::Context, f: &OpenedFile) {
        match screengrabcraft_render::decode(&f.bytes) {
            Ok(pic) => {
                self.effects.watermark_chosen(&f.name);
                if let Some(Dialog::Watermark { picture, words, .. }) = &mut self.dialog {
                    *picture = Some(f.name.clone());
                    *words = false;
                }
                self.watermark_picture = Some((f.name.clone(), pic));
            }
            Err(e) => self.error(ctx, format!("{} can't be used as a watermark: {e}", f.name)),
        }
    }

    /// When the picture was captured, as far as is known: what the document says, else the time
    /// of its file in the captures.
    pub(crate) fn capture_time(&self) -> Option<String> {
        if let Some(t) = &self.session.doc.meta.captured {
            return Some(screengrabcraft_render::marks::readable_time(t));
        }
        let path = self.picture_path.as_deref()?;
        let item = self.recent.iter().find(|r| r.path == path)?;
        let when = format!("{} {}", item.day, item.time);
        (!when.trim().is_empty()).then(|| when.trim().to_string())
    }

    /// What the picture is of (a window's or a program's name), if that is known: not merely the
    /// name of the file it was opened from.
    pub(crate) fn capture_source(&self) -> Option<String> {
        let source = self.session.doc.meta.source.clone()?;
        let file = self.picture_path.as_deref().map(file_name);
        (Some(source.as_str()) != file.as_deref() && !source.trim().is_empty()).then_some(source)
    }

    fn tool_bar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let ctx = ui.ctx().clone();
        egui::Panel::top("tool_bar")
            .frame(egui::Frame::NONE.fill(t.toolbar).inner_margin(egui::Margin::symmetric(8, 4)))
            .show_separator_line(true)
            .show(ui, |ui| {
                let side = BAR_BUTTON;
                // The buttons at the two sides, for their names under them when the bar has room.
                let sides: std::cell::RefCell<Vec<(egui::Rect, &'static str)>> = std::cell::RefCell::new(Vec::new());
                let bar = egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), side));
                let row = |layout: egui::Layout| egui::UiBuilder::new().max_rect(bar).layout(layout);
                // At the left: the files and undo.
                let left = ui
                    .scope_builder(row(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                        ui.spacing_mut().item_spacing = vec2(BAR_GAP, 0.0);
                        if named_button(ui, &sides, side, Icon::Capture, "New capture (Ctrl+Shift+N)", false, true).clicked()
                            && let Err(e) = self.services.new_capture(CaptureMode::Region)
                        {
                            self.error(&ctx, e);
                        }
                        if named_button(ui, &sides, side, Icon::Open, "Open (Ctrl+O)", false, true).clicked() {
                            self.services.request_open();
                        }
                        if named_button(ui, &sides, side, Icon::Save, "Save (Ctrl+S)", false, true).clicked() {
                            self.save(&ctx);
                        }
                        let tip = "Save As: the project, a picture, or a short video of it (Ctrl+Shift+S)";
                        if named_button(ui, &sides, side, Icon::SaveAs, tip, false, true).clicked() {
                            self.save_as();
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        let undo_tip = format!("Undo {} (Ctrl+Z)", self.session.undo_label().unwrap_or(""));
                        if named_button(ui, &sides, side, Icon::Undo, &undo_tip, false, self.session.can_undo()).clicked() {
                            self.run(&ctx, "edit.undo", json!({}));
                        }
                        let redo_tip = format!("Redo {} (Ctrl+Y)", self.session.redo_label().unwrap_or(""));
                        if named_button(ui, &sides, side, Icon::Redo, &redo_tip, false, self.session.can_redo()).clicked() {
                            self.run(&ctx, "edit.redo", json!({}));
                        }
                        let any = !self.session.selected().is_empty();
                        if named_button(ui, &sides, side, Icon::Delete, "Delete the selection (Del)", false, any).clicked() {
                            self.run(&ctx, "edit.delete", json!({}));
                        }
                    })
                    .response
                    .rect;
                // At the right: copying, and the zoom.
                let right = ui
                    .scope_builder(row(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                        ui.spacing_mut().item_spacing = vec2(BAR_GAP, 0.0);
                        if named_button(ui, &sides, side, Icon::Fit, "Zoom to fit (Ctrl+0)", false, true).clicked() {
                            self.view.fit_pending = true;
                        }
                        if named_button(ui, &sides, side, Icon::ZoomIn, "Zoom in (Ctrl++)", false, true).clicked() {
                            self.view.zoom_by(1.25, None);
                        }
                        let pct = format!("{:.0}%", self.view.zoom * 100.0);
                        let actual = ui.add(egui::Button::new(pct).frame(false).min_size(vec2(52.0, side))).on_hover_text("Actual size (Ctrl+1)");
                        sides.borrow_mut().push((actual.rect, "Zoom"));
                        if actual.clicked() {
                            self.view.set_zoom(1.0, None);
                        }
                        if named_button(ui, &sides, side, Icon::ZoomOut, "Zoom out (Ctrl+-)", false, true).clicked() {
                            self.view.zoom_by(0.8, None);
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if named_button(ui, &sides, side, Icon::Copy, "Copy the picture (Ctrl+C)", false, true).clicked() {
                            self.copy(&ctx);
                        }
                    })
                    .response
                    .rect;
                // The tools: in the middle (as near it as the two sides leave room for) when they
                // fit there, else on a row of their own below, never smaller. With room to spare
                // each has its name under it.
                let mut tools: Vec<BarTool> = vec![BarTool {
                    tool: Tool::Favorites,
                    icon: Icon::Favorites,
                    tip: "Favorites".to_string(),
                    name: "Favorites",
                    on: self.tool == Tool::Favorites,
                    leads: false,
                }];
                // The tools the owner chose, in their order (View › Customize Tool Bar), or the usual ones.
                for (tool, leads) in Tool::bar_of(&self.settings.tool_bar) {
                    let Some((icon, label, key)) = tool.info() else { continue };
                    tools.push(if tool.is_shape() {
                        // The Shape button draws whichever of the two was picked last.
                        BarTool {
                            tool: self.shape_tool(),
                            icon: Icon::Shape,
                            tip: "Shape (R, O)".to_string(),
                            name: "Shape",
                            on: self.tool.is_shape(),
                            leads,
                        }
                    } else {
                        let name = if label == "Step number" { "Step" } else { label };
                        BarTool { tool, icon, tip: format!("{label} ({})", key.name()), name, on: self.tool == tool, leads }
                    });
                }
                let gaps = tools.iter().filter(|b| b.leads).count() as f32;
                let name_font = egui::FontId::proportional(NAME_TEXT);
                let cells: Vec<f32> = tools
                    .iter()
                    .map(|b| (ui.painter().layout_no_wrap(b.name.to_string(), name_font.clone(), t.text).size().x + 8.0).max(side))
                    .collect();
                let named_width = cells.iter().sum::<f32>() + tools.len().saturating_sub(1) as f32 * BAR_GAP + gaps * BAR_GROUP_GAP;
                let mut picked = None;
                self.named_bar_width = named_width;
                // In a row with the sides when all of it fits; in a window too narrow for that (the
                // one the editor opens in is), on a row of their own under the sides, still named.
                let one_row = left.right() + BAR_SPACE + named_width + BAR_SPACE <= right.left();
                if !self.settings.hide_tool_names && (one_row || named_width <= bar.width()) {
                    let top = if one_row { bar.top() } else { bar.bottom() + NAME_ROOM + 2.0 * BAR_GAP };
                    let mut x = if one_row {
                        (bar.center().x - named_width / 2.0).min(right.left() - BAR_SPACE - named_width).max(left.right() + BAR_SPACE)
                    } else {
                        (bar.center().x - named_width / 2.0).max(bar.left())
                    };
                    for (b, cell) in tools.iter().zip(&cells) {
                        if b.leads {
                            // A gap, with a faint line in it, between groups.
                            let gx = x - BAR_GAP + BAR_GROUP_GAP / 2.0;
                            ui.painter()
                                .line_segment([egui::pos2(gx, top + side * 0.2), egui::pos2(gx, top + side * 0.8)], egui::Stroke::new(1.0, t.border));
                            x += BAR_GROUP_GAP;
                        }
                        let button = egui::Rect::from_min_size(egui::pos2(x + (cell - side) / 2.0, top), vec2(side, side));
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        let pressed = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(button).layout(layout), |ui| {
                                bar_button(ui, side, b.icon, &b.tip, b.on, true)
                            })
                            .inner
                            .clicked();
                        // Its name under it, which picks it too.
                        let under = egui::Rect::from_min_size(egui::pos2(x, top + side), vec2(*cell, NAME_ROOM));
                        let on_name = ui.interact(under, ui.id().with(("tool-name", b.name)), egui::Sense::click());
                        let colour = if b.on {
                            t.accent
                        } else if on_name.hovered() {
                            t.text
                        } else {
                            t.muted
                        };
                        ui.painter().text(under.center(), egui::Align2::CENTER_CENTER, b.name, name_font.clone(), colour);
                        if pressed || on_name.clicked() {
                            picked = Some(b.tool);
                        }
                        x += cell + BAR_GAP;
                    }
                    // The sides' buttons are named as well.
                    for (r, name) in sides.borrow().iter() {
                        let at = egui::pos2(r.center().x, bar.bottom() + NAME_ROOM / 2.0);
                        ui.painter().text(at, egui::Align2::CENTER_CENTER, *name, name_font.clone(), t.muted);
                    }
                    // The bar is that much taller.
                    ui.allocate_rect(egui::Rect::from_min_max(bar.min, egui::pos2(bar.max.x, top + side + NAME_ROOM)), egui::Sense::hover());
                } else {
                    let n = tools.len() as f32;
                    let width = n * side + (n - 1.0).max(0.0) * BAR_GAP + gaps * BAR_GROUP_GAP;
                    let middle = if left.right() + BAR_SPACE + width + BAR_SPACE <= right.left() {
                        let x = (bar.center().x - width / 2.0).min(right.left() - BAR_SPACE - width).max(left.right() + BAR_SPACE);
                        egui::Rect::from_min_size(egui::pos2(x, bar.top()), vec2(width, side))
                    } else {
                        // Too narrow even for a row of its own, the row goes on to another.
                        let w = width.min(bar.width());
                        let x = (bar.center().x - w / 2.0).max(bar.left());
                        let rows = (width / bar.width().max(side)).ceil().clamp(1.0, 4.0);
                        egui::Rect::from_min_size(egui::pos2(x, bar.bottom() + 2.0 * BAR_GAP), vec2(w, rows * side + (rows - 1.0) * BAR_GAP))
                    };
                    let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(middle).layout(layout), |ui| {
                        ui.spacing_mut().item_spacing = vec2(BAR_GAP, BAR_GAP);
                        for b in &tools {
                            if b.leads {
                                // A gap, with a faint line in it, between groups.
                                let (gap, _) = ui.allocate_exact_size(vec2(BAR_GROUP_GAP - BAR_GAP, side), egui::Sense::hover());
                                ui.painter().line_segment(
                                    [egui::pos2(gap.center().x, gap.top() + side * 0.2), egui::pos2(gap.center().x, gap.bottom() - side * 0.2)],
                                    egui::Stroke::new(1.0, t.border),
                                );
                            }
                            if bar_button(ui, side, b.icon, &b.tip, b.on, true).clicked() {
                                picked = Some(b.tool);
                            }
                        }
                    });
                }
                if let Some(tool) = picked {
                    self.set_tool(tool);
                }
            });
    }

    /// The tool the Shape button draws with: the rectangle, the ellipse or the polygon, whichever
    /// was used last.
    pub fn shape_tool(&self) -> Tool {
        if self.tool.is_shape() {
            return self.tool;
        }
        let kept = self.settings.options.get(&Kind::Rect);
        let round = kept.and_then(|o| o.round) == Some(true);
        let corners = kept.and_then(|o| o.sides).is_some();
        Tool::Draw(if round {
            Kind::Ellipse
        } else if corners {
            Kind::Polygon
        } else {
            Kind::Rect
        })
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        egui::Panel::bottom("status_bar")
            .exact_size(24.0)
            .frame(egui::Frame::NONE.fill(t.toolbar).inner_margin(egui::Margin::symmetric(10, 0)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 0.0);
                    let small = |s: String| egui::RichText::new(s).size(12.0).color(t.muted);
                    ui.label(small(format!("{} × {} px", self.session.doc.width(), self.session.doc.height())));
                    ui.label(small(format!("{:.0}%", self.view.zoom * 100.0)));
                    if let Some((x, y)) = self.pointer_px {
                        let c = u32::try_from(x).ok().zip(u32::try_from(y).ok()).and_then(|(x, y)| self.session.doc.base.pixel(x, y));
                        let colour = c.map(|c| format!("  {}", c.to_hex())).unwrap_or_default();
                        ui.label(small(format!("{x}, {y}{colour}")));
                    }
                    let n = self.session.doc.objects.len();
                    if n > 0 {
                        ui.label(small(format!("{n} annotation{}", if n == 1 { "" } else { "s" })));
                    }
                    if let Some(c) = self.crop {
                        ui.label(small(format!("Crop to {:.0} × {:.0} — Enter to apply, Esc to cancel", c.w, c.h)));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let said = match &self.saver.status {
                            Status::Idle => None,
                            Status::Saving => Some(small("Saving…".to_string())),
                            Status::Saved => Some(small(self.saver.note.clone().unwrap_or_else(|| "Saved".to_string()))),
                            Status::Failed(e) => Some(egui::RichText::new(format!("Not saved: {e}")).size(12.0).color(t.danger)),
                        };
                        if let Some((text, progress)) = self.transcripts.status() {
                            crate::transcribe::indicator(ui, &text, progress);
                        }
                        if let Some(text) = said {
                            ui.add(egui::Label::new(text).truncate());
                        }
                    });
                });
            });
    }

    /// In a browser, where nothing is saved by itself: asks before unsaved work is replaced.
    fn confirm(&mut self, ctx: &egui::Context) {
        if self.autosaves() {
            return;
        }
        let Some(pending) = self.pending.clone() else { return };
        let what = match &pending {
            Pending::Quit => "before closing",
            _ => "before opening another picture",
        };
        let mut choice: Option<u8> = None;
        egui::Modal::new(egui::Id::new("unsaved")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Save your changes?");
            ui.add_space(4.0);
            ui.label(format!("“{}” has changes that aren't saved. Save them {what}?", self.name));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(0);
                }
                if ui.button("Don't Save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(2);
                }
            });
        });
        match choice {
            Some(0) => {
                // A download: done at once.
                self.save_as();
                self.pending = None;
                if !self.session.dirty {
                    self.go_on(ctx, pending);
                }
            }
            Some(1) => {
                self.pending = None;
                self.session.dirty = false;
                self.go_on(ctx, pending);
            }
            Some(2) => self.pending = None,
            _ => {}
        }
    }

    /// Does what waited for the document to be saved.
    pub(crate) fn go_on(&mut self, ctx: &egui::Context, pending: Pending) {
        match pending {
            Pending::Open(f) => self.open_now(ctx, f),
            Pending::Picture(r, n) => self.open_picture_now(r, n),
            Pending::Quit => {
                self.close_confirmed = true;
                self.quit_requested = true;
            }
        }
    }

    fn paint_toast(&mut self, ctx: &egui::Context) {
        let Some((text, at, bad)) = self.toast.clone() else { return };
        let now = ctx.input(|i| i.time);
        if now - at > TOAST_SECS {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let t = Tokens::get(ctx);
        egui::Area::new(egui::Id::new("toast")).anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -48.0)).interactable(false).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(if bad { t.danger } else { t.panel }).show(ui, |ui| {
                ui.label(egui::RichText::new(text).color(if bad { Color32::WHITE } else { t.text }));
            });
        });
    }

    /// The style the current tool draws with.
    pub fn tool_style(&self, kind: Kind) -> Style {
        let mut s = self.settings.style(kind);
        if kind == Kind::Stamp && !self.settings.styles.contains_key(&Kind::Stamp) {
            s.fill = screengrabcraft_render::stamp::default_fill(self.stamp());
        }
        s
    }

    /// What the tool for `kind` sets about the shapes it draws besides their style: arrow heads,
    /// corners, a callout's form and tail, the stamp, a round spotlight.
    pub fn tool_options(&self, kind: Kind) -> ShapeOptions {
        self.settings.options(kind)
    }

    /// The stamp the stamp tool places.
    pub fn stamp(&self) -> StampKind {
        self.tool_options(Kind::Stamp).stamp.unwrap_or_default()
    }

    /// Sets what `o` says of the tool for `kind`'s options (saved with the settings later).
    pub fn set_tool_options(&mut self, kind: Kind, o: ShapeOptions) {
        let key = kind.family();
        let kept = self.settings.options.get(&key).copied().unwrap_or_default().merged(o).clamped();
        self.settings.options.insert(key, kept);
        if let Some(s) = o.stamp {
            self.settings.stamp = Some(s);
        }
    }
}

/// How big the tool bar's buttons are, in points (always: a narrow window puts the tools on a
/// row of their own rather than make them smaller).
pub const BAR_BUTTON: f32 = 40.0;
/// The room between the tool bar's buttons.
const BAR_GAP: f32 = 2.0;
/// The room between groups of tools on the tool bar (a faint line in the middle).
const BAR_GROUP_GAP: f32 = 14.0;
/// The least room between the tools in the middle and the buttons at either side.
const BAR_SPACE: f32 = 16.0;
/// The size of a tool's name under its icon, and the room the names take under the bar.
const NAME_TEXT: f32 = icons::NAME_TEXT;
const NAME_ROOM: f32 = icons::NAME_ROOM;
/// How wide a window the named tool bar needs, until one has been measured.
pub(crate) const NAMED_BAR_WIDTH: f32 = 880.0;

/// A tool's button on the tool bar: what it picks, how it is drawn and named, whether it is the
/// tool in hand, and whether it leads a group (a gap before it).
struct BarTool {
    tool: Tool,
    icon: Icon,
    tip: String,
    name: &'static str,
    on: bool,
    leads: bool,
}

/// A button at one of the bar's sides: [`bar_button`], remembered with its name.
fn named_button(
    ui: &mut Ui,
    sides: &std::cell::RefCell<Vec<(egui::Rect, &'static str)>>,
    side: f32,
    icon: Icon,
    tip: &str,
    on: bool,
    enabled: bool,
) -> egui::Response {
    let resp = bar_button(ui, side, icon, tip, on, enabled);
    let name = match icon {
        Icon::Capture => "Capture",
        Icon::Open => "Open",
        Icon::Save => "Save",
        Icon::SaveAs => "Save As",
        Icon::Undo => "Undo",
        Icon::Redo => "Redo",
        Icon::Delete => "Delete",
        Icon::Copy => "Copy",
        Icon::ZoomOut => "Out",
        Icon::ZoomIn => "In",
        Icon::Fit => "Fit",
        _ => "",
    };
    sides.borrow_mut().push((resp.rect, name));
    resp
}

/// What the welcome card offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Welcome {
    Capture,
    Record,
    Open,
    Paste,
    Blank,
}

/// One of the welcome card's ways to start: its icon, its name, its key at the right.
pub(crate) fn welcome_row(ui: &mut Ui, icon: Icon, label: &str, key: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let fill = if resp.hovered() { t.hover } else { t.control };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().rect_stroke(rect, 8.0, egui::Stroke::new(1.0, if resp.hovered() { t.accent } else { t.control_border }), egui::StrokeKind::Inside);
    icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.min.x + 24.0, rect.center().y), vec2(20.0, 20.0)), icon, t.accent);
    ui.painter().text(egui::pos2(rect.min.x + 46.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), t.text);
    if !key.is_empty() {
        ui.painter().text(egui::pos2(rect.max.x - 12.0, rect.center().y), egui::Align2::RIGHT_CENTER, key, egui::FontId::proportional(12.0), t.muted);
    }
    resp
}

/// A button on the tool bar, `side` points square, named by its tooltip.
fn bar_button(ui: &mut Ui, side: f32, icon: Icon, tip: &str, on: bool, enabled: bool) -> egui::Response {
    let resp = icons::button_sized(ui, icon, tip, on, enabled, side);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tip));
    resp
}

/// The empty picture a new window starts with.
fn blank_picture() -> Raster {
    Raster::filled(800, 500, screengrabcraft_model::Color::WHITE).unwrap_or_else(|_| Raster::single(screengrabcraft_model::Color::WHITE))
}

/// `capture.png` → `capture.sgcraft`, beside it.
pub fn sibling_project(picture: &str) -> String {
    let p = std::path::Path::new(picture);
    p.with_extension(PROJECT_EXT).to_string_lossy().to_string()
}

pub fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path).to_string()
}

/// Whether two paths name the same file, as written: either way of slash, and (a Windows path,
/// with its drive) whatever the case of its letters.
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let p = p.trim().replace('\\', "/");
        if p.as_bytes().get(1) == Some(&b':') { p.to_lowercase() } else { p }
    };
    norm(a) == norm(b)
}

/// Whether a path is a video recording (`.sgvideo`).
pub fn is_recording_path(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(screengrabcraft_media::recording::EXT))
}

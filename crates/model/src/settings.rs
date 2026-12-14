//! What the owner chose: the capture service's settings (shortcuts, what happens after a
//! capture, where captures go) and the editor's. Both programs read `settings.json`; the
//! capture service writes it, the editor writes `editor.json`.
//!
//! Everything has a default, and a file from another version (or hand-edited) is read with
//! whatever it gets wrong replaced by the default: a bad settings file never stops a program
//! from starting.

use serde::{Deserialize, Serialize};

use crate::geom::IRect;
use crate::object::{Kind, ShapeOptions, Style};
use crate::quick::QuickStyle;

/// A keyboard shortcut that works anywhere on the desktop: modifiers and a key, written the way
/// people say it (`Ctrl+Shift+PrintScreen`, `Alt+F9`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows key, Command on a Mac.
    pub logo: bool,
    /// The key's name, as [`KEYS`] spells it.
    pub key: String,
}

/// The keys a shortcut can be on, by the name shortcuts are written with.
pub const KEYS: &[&str] = &[
    "PrintScreen",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Pause",
    "ScrollLock",
    "Space",
];

impl Hotkey {
    pub fn new(ctrl: bool, alt: bool, shift: bool, logo: bool, key: &str) -> Hotkey {
        Hotkey { ctrl, alt, shift, logo, key: key.to_string() }
    }

    /// Reads `Ctrl+Shift+X`. Modifier names are taken in any case and order (`Control`, `Cmd`,
    /// `Win`, `Super`, `Option` too); the key must be one of [`KEYS`].
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut h = Hotkey::default();
        let parts: Vec<&str> = text.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
        let (key, mods) = parts.split_last()?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => h.ctrl = true,
                "alt" | "option" => h.alt = true,
                "shift" => h.shift = true,
                "win" | "super" | "cmd" | "command" | "meta" | "logo" => h.logo = true,
                _ => return None,
            }
        }
        let key = KEYS.iter().find(|k| k.eq_ignore_ascii_case(key)).or_else(|| match key.to_ascii_lowercase().as_str() {
            "prtsc" | "prtscn" | "print" | "printscr" => Some(&"PrintScreen"),
            _ => None,
        })?;
        h.key = (*key).to_string();
        Some(h)
    }

    /// `Ctrl+Alt+Shift+Win+Key`, in that order; `logo_name` says what the logo key is called
    /// on this system (`Win`, `Cmd`, `Super`).
    pub fn display(&self, logo_name: &str) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.logo {
            parts.push(logo_name);
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

impl Serialize for Hotkey {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.display("Super"))
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Hotkey, D::Error> {
        let text = String::deserialize(d)?;
        Hotkey::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("not a shortcut: {text:?}")))
    }
}

/// What a capture is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptureMode {
    /// Drag out an area (or click a window).
    Region,
    /// Drag out an area (or click a window), then adjust it before it's kept, starting from the
    /// last area: its handles, a drag inside it, the arrow keys; Enter or a button keeps it.
    Adjust,
    /// Click a window.
    Window,
    /// The monitor under the pointer.
    Screen,
    /// Every monitor in one picture.
    AllScreens,
    /// The same area as last time.
    Repeat,
    /// An area recorded as an animated GIF.
    Gif,
    /// An area captured while it scrolls, stitched into one long picture.
    Scrolling,
    /// An area recorded as a small video (MP4).
    Video,
    /// An area recorded with the computer's sound, the microphone and the camera, each on a
    /// track of its own, to edit in the editor.
    Production,
    /// An area whose text is read and put on the clipboard (Grab Text).
    Text,
    /// An area drawn round freehand: what's outside the outline is see-through.
    Freehand,
    /// A still picture from the camera (Video Production's camera).
    Camera,
}

impl CaptureMode {
    pub const ALL: [CaptureMode; 13] = [
        CaptureMode::Region,
        CaptureMode::Adjust,
        CaptureMode::Freehand,
        CaptureMode::Window,
        CaptureMode::Screen,
        CaptureMode::AllScreens,
        CaptureMode::Repeat,
        CaptureMode::Scrolling,
        CaptureMode::Gif,
        CaptureMode::Video,
        CaptureMode::Production,
        CaptureMode::Text,
        CaptureMode::Camera,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CaptureMode::Region => "Capture Region",
            CaptureMode::Adjust => "Capture Region, Adjust First",
            CaptureMode::Window => "Capture Window",
            CaptureMode::Screen => "Capture Full Screen",
            CaptureMode::AllScreens => "Capture All Screens",
            CaptureMode::Repeat => "Repeat Last Capture",
            CaptureMode::Gif => "Record GIF",
            CaptureMode::Scrolling => "Scrolling Capture",
            CaptureMode::Video => "Record Video",
            CaptureMode::Production => "Video Production",
            CaptureMode::Text => "Grab Text",
            CaptureMode::Freehand => "Capture Freehand Area",
            CaptureMode::Camera => "Picture from the Camera",
        }
    }

    /// The word used on the command line (`--capture region`).
    pub fn arg(self) -> &'static str {
        match self {
            CaptureMode::Region => "region",
            CaptureMode::Adjust => "adjust",
            CaptureMode::Window => "window",
            CaptureMode::Screen => "screen",
            CaptureMode::AllScreens => "all",
            CaptureMode::Repeat => "repeat",
            CaptureMode::Gif => "gif",
            CaptureMode::Scrolling => "scrolling",
            CaptureMode::Video => "video",
            CaptureMode::Production => "production",
            CaptureMode::Text => "text",
            CaptureMode::Freehand => "freehand",
            CaptureMode::Camera => "camera",
        }
    }

    /// Whether it makes a still picture there and then (no recording, no scrolling): these can be
    /// taken while a recording runs.
    pub fn is_still(self) -> bool {
        matches!(
            self,
            CaptureMode::Region
                | CaptureMode::Adjust
                | CaptureMode::Freehand
                | CaptureMode::Window
                | CaptureMode::Screen
                | CaptureMode::AllScreens
                | CaptureMode::Repeat
        )
    }

    pub fn from_arg(text: &str) -> Option<CaptureMode> {
        CaptureMode::ALL.into_iter().find(|m| m.arg().eq_ignore_ascii_case(text.trim()))
    }
}

/// One shortcut per kind of capture, and one for the editor; `None` is no shortcut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hotkeys {
    pub region: Option<Hotkey>,
    /// None by default: Print Screen and its variants are taken.
    pub adjust: Option<Hotkey>,
    pub window: Option<Hotkey>,
    pub screen: Option<Hotkey>,
    pub all_screens: Option<Hotkey>,
    pub repeat: Option<Hotkey>,
    pub scrolling: Option<Hotkey>,
    pub gif: Option<Hotkey>,
    pub video: Option<Hotkey>,
    pub production: Option<Hotkey>,
    /// Grab Text: none by default (Print Screen and its variants are taken; macOS has no reader yet).
    pub text: Option<Hotkey>,
    /// An area drawn round freehand: none by default.
    pub freehand: Option<Hotkey>,
    /// A still from the camera: none by default.
    pub camera: Option<Hotkey>,
    pub editor: Option<Hotkey>,
    /// While a recording runs (only then are they taken from other programs): pause it or go on,
    /// and stop it. F9 and F10, as screen recorders have them.
    pub pause: Option<Hotkey>,
    pub stop: Option<Hotkey>,
    /// While a recording runs: draw on the screen, or stop drawing. F8 by default.
    pub draw: Option<Hotkey>,
    /// While a recording runs: the camera full screen with the screen in its corner, or back.
    /// F7 by default.
    pub camera_full: Option<Hotkey>,
}

impl Hotkeys {
    /// The shortcuts a new installation starts with. Print Screen where keyboards have it;
    /// Control+Shift and a letter on a Mac, whose keyboards don't (and whose own screenshot
    /// shortcuts are Command+Shift and a number).
    pub fn defaults_for(mac: bool) -> Hotkeys {
        if mac {
            let k = |key: &str| Some(Hotkey::new(true, false, true, false, key));
            Hotkeys {
                region: k("C"),
                adjust: None,
                window: k("W"),
                screen: k("F"),
                all_screens: None,
                repeat: k("R"),
                scrolling: k("S"),
                gif: k("G"),
                video: k("V"),
                production: k("P"),
                text: None,
                freehand: None,
                camera: None,
                editor: k("E"),
                // A Mac's top row is its media keys, so with Control and Shift there.
                pause: k("F9"),
                stop: k("F10"),
                draw: k("F8"),
                camera_full: k("F7"),
            }
        } else {
            Hotkeys {
                region: Some(Hotkey::new(false, false, false, false, "PrintScreen")),
                adjust: None,
                window: Some(Hotkey::new(false, true, false, false, "PrintScreen")),
                screen: Some(Hotkey::new(true, false, false, false, "PrintScreen")),
                // Ctrl+Shift+Print Screen is Windows' own; every other Print Screen key is taken.
                all_screens: None,
                repeat: Some(Hotkey::new(false, false, true, false, "PrintScreen")),
                scrolling: Some(Hotkey::new(false, true, true, false, "PrintScreen")),
                gif: Some(Hotkey::new(true, true, false, false, "PrintScreen")),
                video: Some(Hotkey::new(true, true, true, false, "PrintScreen")),
                production: None,
                text: None,
                freehand: None,
                camera: None,
                editor: None,
                pause: Some(Hotkey::new(false, false, false, false, "F9")),
                stop: Some(Hotkey::new(false, false, false, false, "F10")),
                draw: Some(Hotkey::new(false, false, false, false, "F8")),
                camera_full: Some(Hotkey::new(false, false, false, false, "F7")),
            }
        }
    }

    pub fn get(&self, mode: CaptureMode) -> Option<&Hotkey> {
        match mode {
            CaptureMode::Region => self.region.as_ref(),
            CaptureMode::Adjust => self.adjust.as_ref(),
            CaptureMode::Window => self.window.as_ref(),
            CaptureMode::Screen => self.screen.as_ref(),
            CaptureMode::AllScreens => self.all_screens.as_ref(),
            CaptureMode::Repeat => self.repeat.as_ref(),
            CaptureMode::Gif => self.gif.as_ref(),
            CaptureMode::Scrolling => self.scrolling.as_ref(),
            CaptureMode::Video => self.video.as_ref(),
            CaptureMode::Production => self.production.as_ref(),
            CaptureMode::Text => self.text.as_ref(),
            CaptureMode::Freehand => self.freehand.as_ref(),
            CaptureMode::Camera => self.camera.as_ref(),
        }
    }

    /// The 0.1.9 changes, each only where the shortcut still is what it was by default before,
    /// so nothing the owner chose is lost: Record GIF moved to Ctrl+Alt+Print Screen and
    /// Scrolling Capture to Alt+Shift+Print Screen (they swapped), and Capture All Screens lost
    /// Ctrl+Shift+Print Screen, which Windows uses itself.
    fn bring_up_to_0_1_9(&mut self) {
        let old_gif = Some(Hotkey::new(false, true, true, false, "PrintScreen"));
        let old_scrolling = Some(Hotkey::new(true, true, false, false, "PrintScreen"));
        if self.gif == old_gif && self.scrolling == old_scrolling {
            std::mem::swap(&mut self.gif, &mut self.scrolling);
        }
        if self.all_screens == Some(Hotkey::new(true, false, true, false, "PrintScreen")) {
            self.all_screens = None;
        }
    }

    pub fn set(&mut self, mode: CaptureMode, key: Option<Hotkey>) {
        let slot = match mode {
            CaptureMode::Region => &mut self.region,
            CaptureMode::Adjust => &mut self.adjust,
            CaptureMode::Window => &mut self.window,
            CaptureMode::Screen => &mut self.screen,
            CaptureMode::AllScreens => &mut self.all_screens,
            CaptureMode::Repeat => &mut self.repeat,
            CaptureMode::Gif => &mut self.gif,
            CaptureMode::Scrolling => &mut self.scrolling,
            CaptureMode::Video => &mut self.video,
            CaptureMode::Production => &mut self.production,
            CaptureMode::Text => &mut self.text,
            CaptureMode::Freehand => &mut self.freehand,
            CaptureMode::Camera => &mut self.camera,
        };
        *slot = key;
    }

    /// Pairs of actions that share a shortcut (only one of each pair can have it).
    pub fn clashes(&self) -> Vec<(String, String)> {
        let mut named: Vec<(&str, &Hotkey)> = CaptureMode::ALL.iter().filter_map(|m| self.get(*m).map(|k| (m.label(), k))).collect();
        if let Some(k) = &self.editor {
            named.push(("Open the Image Editor", k));
        }
        if let Some(k) = &self.pause {
            named.push(("Pause or Resume Recording", k));
        }
        if let Some(k) = &self.stop {
            named.push(("Stop Recording", k));
        }
        if let Some(k) = &self.draw {
            named.push(("Draw on the Screen While Recording", k));
        }
        if let Some(k) = &self.camera_full {
            named.push((CAMERA_FULL_LABEL, k));
        }
        let mut out = Vec::new();
        for (i, (a, ka)) in named.iter().enumerate() {
            for (b, kb) in named.iter().skip(i + 1) {
                if ka == kb {
                    out.push(((*a).to_string(), (*b).to_string()));
                }
            }
        }
        out
    }
}

/// The camera full screen shortcut's name, in Settings and where shortcuts clash.
pub const CAMERA_FULL_LABEL: &str = "Camera Full Screen While Recording";

impl Default for Hotkeys {
    fn default() -> Hotkeys {
        Hotkeys::defaults_for(cfg!(target_os = "macos"))
    }
}

/// The file format captures are saved in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Bmp,
    Gif,
    Pdf,
    Tiff,
}

impl ImageFormat {
    pub const ALL: [ImageFormat; 7] =
        [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp, ImageFormat::Bmp, ImageFormat::Tiff, ImageFormat::Gif, ImageFormat::Pdf];

    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Gif => "gif",
            ImageFormat::Pdf => "pdf",
            ImageFormat::Tiff => "tif",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Webp => "WebP (lossless)",
            ImageFormat::Bmp => "BMP",
            ImageFormat::Gif => "GIF",
            ImageFormat::Pdf => "PDF",
            ImageFormat::Tiff => "TIFF",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Webp => "image/webp",
            ImageFormat::Bmp => "image/bmp",
            ImageFormat::Gif => "image/gif",
            ImageFormat::Pdf => "application/pdf",
            ImageFormat::Tiff => "image/tiff",
        }
    }

    /// The format a file name's extension names.
    pub fn from_extension(ext: &str) -> Option<ImageFormat> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "png" => Some(ImageFormat::Png),
            "jpg" | "jpeg" | "jpe" => Some(ImageFormat::Jpeg),
            "webp" => Some(ImageFormat::Webp),
            "bmp" => Some(ImageFormat::Bmp),
            "gif" => Some(ImageFormat::Gif),
            "pdf" => Some(ImageFormat::Pdf),
            "tif" | "tiff" => Some(ImageFormat::Tiff),
            _ => None,
        }
    }
}

/// What happens once a picture is captured: the default action, of which several parts may be
/// on; with none, the editor opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AfterCapture {
    /// Stop with the capture's handles and its bar of actions on screen, so the area can be
    /// adjusted and an action picked (Edit, Copy, Save); Enter takes the default. Off, the default
    /// runs as soon as the area is chosen.
    pub show_bar: bool,
    pub open_editor: bool,
    pub copy: bool,
    pub save: bool,
}

impl Default for AfterCapture {
    fn default() -> AfterCapture {
        AfterCapture { show_bar: false, open_editor: true, copy: true, save: true }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// What a video recording takes in besides the screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VideoOptions {
    /// What the computer plays (Windows only).
    pub system_sound: bool,
    /// The speaker whose sound is recorded, by name; `None` is the system's default one.
    pub system_sound_name: Option<String>,
    pub microphone: bool,
    /// The microphone by name; `None` is the system's default one.
    pub microphone_name: Option<String>,
    pub camera: bool,
    /// The camera by number; `None` is the first one.
    pub camera_index: Option<u32>,
    /// The camera flipped left to right in the video, as in a mirror (the recording starts with
    /// it so; the video editor can change it).
    pub camera_mirror: bool,
    /// A line round the camera in the video: its width in hundredths of the picture's shorter
    /// side, 0 (none) to 10.
    pub camera_border: u8,
    /// The line's colour.
    pub camera_border_color: crate::Color,
    /// Video Production: captions of what's said, made on this computer after the recording.
    pub captions: bool,
    /// Video Production: the recording opens in the Video Editor following the pointer, zooming
    /// in where it works and back out (Follow the Pointer, done by itself).
    pub follow_pointer: bool,
    /// Video Production: the shortcuts pressed while recording kept, to show them on the video
    /// (never what's typed; Windows only for now).
    pub keys: bool,
    /// Video Production: more microphones (or other sound inputs) recorded with the first, each
    /// on a track of its own, by name. Only while the microphone is.
    pub more_microphones: Vec<String>,
    /// Video Production: more cameras recorded with the first, each on a track of its own, by
    /// number. Only while the camera is.
    pub more_cameras: Vec<u32>,
}

/// The most microphones, and the most cameras, a recording takes in at once.
pub const MOST_MICROPHONES: usize = 4;
pub const MOST_CAMERAS: usize = 4;

/// The widest border round the camera, in hundredths of its picture's shorter side.
pub const CAMERA_BORDER_MAX: u8 = 10;

impl Default for VideoOptions {
    /// A quick video: the screen and what the computer plays.
    fn default() -> VideoOptions {
        VideoOptions {
            system_sound: true,
            system_sound_name: None,
            microphone: false,
            microphone_name: None,
            camera: false,
            camera_index: None,
            camera_mirror: false,
            camera_border: 0,
            camera_border_color: crate::Color::WHITE,
            captions: true,
            follow_pointer: true,
            keys: true,
            more_microphones: Vec::new(),
            more_cameras: Vec::new(),
        }
    }
}

impl VideoOptions {
    /// The microphones to record, the first one first (none: the system's default), each once and
    /// no more than [`MOST_MICROPHONES`]; none while the microphone is off.
    pub fn microphones(&self) -> Vec<Option<String>> {
        if !self.microphone {
            return Vec::new();
        }
        let mut out = vec![self.microphone_name.clone()];
        for m in &self.more_microphones {
            let m = Some(m.clone());
            if out.len() < MOST_MICROPHONES && !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    /// The cameras to record by number, the first one first (none: the first camera found), each
    /// once and no more than [`MOST_CAMERAS`]; none while the camera is off.
    pub fn cameras(&self) -> Vec<Option<u32>> {
        if !self.camera {
            return Vec::new();
        }
        let mut out = vec![self.camera_index];
        for c in &self.more_cameras {
            if out.len() < MOST_CAMERAS && !out.contains(&Some(*c)) {
                out.push(Some(*c));
            }
        }
        out
    }

    /// Video Production: everything, each on its own track.
    pub fn production() -> VideoOptions {
        VideoOptions {
            system_sound: true,
            system_sound_name: None,
            microphone: true,
            microphone_name: None,
            camera: true,
            camera_index: None,
            camera_mirror: false,
            camera_border: 0,
            camera_border_color: crate::Color::WHITE,
            captions: true,
            follow_pointer: true,
            keys: true,
            more_microphones: Vec::new(),
            more_cameras: Vec::new(),
        }
    }
}

/// What a Video Production recording shows of the screen: the Recorder's Area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordArea {
    /// An area dragged out on the overlay.
    #[default]
    Region,
    /// A window clicked on the overlay: where it was then (it isn't followed if it moves).
    Window,
    /// One monitor, whole ([`RecorderOptions::monitor`]).
    Screen,
    /// Every monitor in one picture.
    AllScreens,
    /// A frame of a set size ([`RecorderOptions::width`] × [`RecorderOptions::height`] pixels),
    /// placed with a click on the overlay.
    Fixed,
}

impl RecordArea {
    pub const ALL: [RecordArea; 5] = [RecordArea::Region, RecordArea::Window, RecordArea::Screen, RecordArea::AllScreens, RecordArea::Fixed];

    pub fn label(self) -> &'static str {
        match self {
            RecordArea::Region => "Region",
            RecordArea::Window => "Window",
            RecordArea::Screen => "Full screen",
            RecordArea::AllScreens => "All screens",
            RecordArea::Fixed => "Fixed size",
        }
    }

    /// Whether the area is chosen on the overlay once Record is pressed.
    pub fn chosen_on_screen(self) -> bool {
        matches!(self, RecordArea::Region | RecordArea::Window | RecordArea::Fixed)
    }
}

/// A monitor as the Recorder remembers it: its name, and where its top left corner is on the
/// desktop (two monitors of the same model have the same name).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonitorChoice {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

impl MonitorChoice {
    /// Which of `monitors` (each its name and top left corner) this is: the one with its name
    /// where it was, else one with its name (moved), else one where it was (renamed); none when
    /// no monitor is like it.
    pub fn pick(&self, monitors: &[(&str, i32, i32)]) -> Option<usize> {
        let at = |m: &(&str, i32, i32)| m.1 == self.x && m.2 == self.y;
        let named = |m: &(&str, i32, i32)| m.0 == self.name;
        monitors.iter().position(|m| named(m) && at(m)).or_else(|| monitors.iter().position(named)).or_else(|| monitors.iter().position(at))
    }
}

/// The fixed sizes the Recorder offers, in pixels, and what each is: the usual monitor and video
/// sizes, landscape, portrait and square, each largest first. The Recorder lists those that fit
/// on one of the owner's monitors.
pub const FIXED_SIZES: &[(u32, u32, &str)] = &[
    (5120, 2880, "5K"),
    (3840, 2160, "4K"),
    (3440, 1440, "ultrawide 1440p"),
    (2560, 1600, "16:10"),
    (2560, 1440, "1440p"),
    (2560, 1080, "ultrawide 1080p"),
    (1920, 1200, "16:10"),
    (1920, 1080, "Full HD"),
    (1680, 1050, "16:10"),
    (1600, 900, "HD+"),
    (1440, 900, "16:10"),
    (1366, 768, "laptop"),
    (1280, 720, "HD"),
    (854, 480, "480p"),
    (640, 360, "360p"),
    (2160, 3840, "4K, on end"),
    (1600, 2560, "16:10, on end"),
    (1440, 2560, "1440p, on end"),
    (1200, 1920, "16:10, on end"),
    (1080, 1920, "Full HD, for phones"),
    (1080, 1350, "4:5, for posts"),
    (900, 1600, "HD+, on end"),
    (768, 1366, "laptop, on end"),
    (720, 1280, "HD, for phones"),
    (540, 960, "540p, for phones"),
    (480, 854, "480p, for phones"),
    (360, 640, "360p, for phones"),
    (2160, 2160, "square, 4K"),
    (1440, 1440, "square, 1440p"),
    (1080, 1080, "square"),
    (720, 720, "square, small"),
];

/// The smallest and largest side of a fixed-size recording.
pub const FIXED_MIN: u32 = 64;
pub const FIXED_MAX: u32 = 7680;

/// The Recorder's choices for a Video Production recording: the area, and whether the screen is
/// recorded at all. What it takes in besides is [`Settings::production`] (the computer's sound,
/// the microphone and the camera).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RecorderOptions {
    pub area: RecordArea,
    /// Full screen: the monitor; none is the main one.
    pub monitor: Option<MonitorChoice>,
    /// Fixed size, in the monitor's pixels.
    pub width: u32,
    pub height: u32,
    /// Record the screen (off: only the camera and the sound).
    pub screen: bool,
}

impl Default for RecorderOptions {
    fn default() -> RecorderOptions {
        RecorderOptions { area: RecordArea::Region, monitor: None, width: 1920, height: 1080, screen: true }
    }
}

impl RecorderOptions {
    /// Every number in its range.
    pub fn clamped(mut self) -> RecorderOptions {
        self.width = self.width.clamp(FIXED_MIN, FIXED_MAX);
        self.height = self.height.clamp(FIXED_MIN, FIXED_MAX);
        self
    }

    /// Whether anything at all is recorded: the screen, or one of `sources`. What this system
    /// can't record (the computer's sound where `system_sound` is false, the camera where `camera`
    /// is) doesn't count.
    pub fn records_anything(&self, sources: &VideoOptions, system_sound: bool, camera: bool) -> bool {
        self.screen || (sources.camera && camera) || sources.microphone || (sources.system_sound && system_sound)
    }
}

/// The shortcuts' defaults as of this version: 1 is 0.1.9 (Record GIF on Ctrl+Alt+Print Screen, no
/// default for Capture All Screens).
pub const HOTKEYS_VERSION: u32 = 1;

/// The longest a scrolling capture's picture gets unless the owner says otherwise, and the least
/// they can make it.
pub const SCROLLING_LONGEST: u32 = 30_000;
pub const SCROLLING_SHORTEST: u32 = 1_000;

/// Which way the page of a scrolling capture goes: one way all along, or any way, the picture
/// following however it's scrolled (down, then right across a wide sheet, and back again).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScrollDirection {
    /// Down the page: what a scrolling capture always did.
    #[default]
    Down,
    /// Up the page, from its bottom.
    Up,
    /// Right across a wide page, from its left edge.
    Right,
    /// Left across a wide page, from its right edge.
    Left,
    /// Whichever way it's scrolled, one way at a time.
    Any,
}

impl ScrollDirection {
    /// In the order they're offered.
    pub const ALL: [ScrollDirection; 5] =
        [ScrollDirection::Down, ScrollDirection::Up, ScrollDirection::Right, ScrollDirection::Left, ScrollDirection::Any];

    /// As a choice shows it.
    pub fn label(self) -> &'static str {
        match self {
            ScrollDirection::Down => "Down",
            ScrollDirection::Up => "Up",
            ScrollDirection::Right => "Right",
            ScrollDirection::Left => "Left",
            ScrollDirection::Any => "Any way",
        }
    }

    /// As it's written on a command line (`down`, `up`, `right`, `left`, `any`).
    pub fn word(self) -> &'static str {
        match self {
            ScrollDirection::Down => "down",
            ScrollDirection::Up => "up",
            ScrollDirection::Right => "right",
            ScrollDirection::Left => "left",
            ScrollDirection::Any => "any",
        }
    }

    /// From its [`word`](ScrollDirection::word), any case, or none.
    pub fn from_word(word: &str) -> Option<ScrollDirection> {
        let w = word.trim();
        ScrollDirection::ALL.into_iter().find(|d| d.word().eq_ignore_ascii_case(w))
    }

    /// Whether it goes across the page (right or left) rather than along it.
    pub fn sideways(self) -> bool {
        matches!(self, ScrollDirection::Right | ScrollDirection::Left)
    }
}
/// The longest countdown before a recording, in seconds.
pub const RECORD_COUNTDOWN_MAX: u32 = 10;

/// The shapes an area can be held to (`w` wide for every `h` tall), as presets offer them.
pub const SHAPES: [(u32, u32); 7] = [(1, 1), (4, 3), (3, 2), (16, 10), (16, 9), (21, 9), (9, 16)];
/// The largest number either side of a shape.
pub const SHAPE_MAX: u32 = 100;

/// What a capture preset takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresetArea {
    /// Drag out an area (or click a window).
    #[default]
    Region,
    /// Drag out an area held to a shape: `w` wide for every `h` tall.
    Shape { w: u32, h: u32 },
    /// An area of a set size in pixels, placed with a click.
    Fixed { w: u32, h: u32 },
    /// Click a window.
    Window,
    /// The monitor under the pointer.
    Screen,
    /// Every monitor in one picture.
    AllScreens,
    /// A long page joined into one picture.
    Scrolling,
    /// An area drawn round freehand.
    Freehand,
}

impl PresetArea {
    /// One of each kind, as the preset's list offers them.
    pub const KINDS: [PresetArea; 8] = [
        PresetArea::Region,
        PresetArea::Shape { w: 16, h: 9 },
        PresetArea::Fixed { w: 1280, h: 720 },
        PresetArea::Freehand,
        PresetArea::Window,
        PresetArea::Screen,
        PresetArea::AllScreens,
        PresetArea::Scrolling,
    ];

    /// The capture it starts.
    pub fn mode(self) -> CaptureMode {
        match self {
            PresetArea::Region | PresetArea::Shape { .. } | PresetArea::Fixed { .. } => CaptureMode::Region,
            PresetArea::Window => CaptureMode::Window,
            PresetArea::Screen => CaptureMode::Screen,
            PresetArea::AllScreens => CaptureMode::AllScreens,
            PresetArea::Scrolling => CaptureMode::Scrolling,
            PresetArea::Freehand => CaptureMode::Freehand,
        }
    }

    /// Its kind, as the list says it.
    pub fn label(self) -> &'static str {
        match self {
            PresetArea::Region => "Region",
            PresetArea::Shape { .. } => "Region of a set shape",
            PresetArea::Fixed { .. } => "Region of a set size",
            PresetArea::Window => "Window",
            PresetArea::Screen => "Full screen",
            PresetArea::AllScreens => "All screens",
            PresetArea::Scrolling => "Scrolling",
            PresetArea::Freehand => "Freehand area",
        }
    }

    /// Whether it's the same kind as `other`, whatever its numbers.
    pub fn same_kind(self, other: PresetArea) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    /// What it takes, in a few words (`Region, 16:9`, `800 × 600`).
    pub fn describe(self) -> String {
        match self {
            PresetArea::Shape { w, h } => format!("Region, {w}:{h}"),
            PresetArea::Fixed { w, h } => format!("{w} × {h}"),
            other => other.label().to_string(),
        }
    }

    /// Its numbers in their ranges.
    pub fn clamped(self) -> PresetArea {
        match self {
            PresetArea::Shape { w, h } => PresetArea::Shape { w: w.clamp(1, SHAPE_MAX), h: h.clamp(1, SHAPE_MAX) },
            PresetArea::Fixed { w, h } => PresetArea::Fixed { w: w.clamp(FIXED_MIN, FIXED_MAX), h: h.clamp(FIXED_MIN, FIXED_MAX) },
            other => other,
        }
    }
}

/// The most presets kept, and the longest name one has.
pub const PRESETS_MAX: usize = 30;
pub const PRESET_NAME_MAX: usize = 60;

/// A capture of the owner's own making: what it takes, after how long, what happens to it, and a
/// shortcut of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CapturePreset {
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub area: PresetArea,
    /// Seconds to wait first (a countdown shows them); 0 is at once.
    pub delay_secs: u32,
    /// What happens to the picture (instead of the default in After a capture).
    #[serde(deserialize_with = "or_default")]
    pub after: AfterCapture,
    /// Its own shortcut, if it has one.
    #[serde(deserialize_with = "or_none")]
    pub hotkey: Option<Hotkey>,
    /// Effects added to the picture as it's taken.
    #[serde(deserialize_with = "or_default")]
    pub effects: PresetEffects,
    /// Where its captures are saved, instead of the captures folder (none: the captures folder).
    #[serde(deserialize_with = "or_none")]
    pub folder: Option<String>,
    /// The file format its captures are saved in, instead of the settings' (none: the settings').
    #[serde(deserialize_with = "or_none")]
    pub format: Option<ImageFormat>,
}

impl Default for CapturePreset {
    fn default() -> CapturePreset {
        CapturePreset {
            name: "New preset".to_string(),
            area: PresetArea::Region,
            delay_secs: 0,
            after: AfterCapture::default(),
            hotkey: None,
            effects: PresetEffects::default(),
            folder: None,
            format: None,
        }
    }
}

/// The widest border and the largest corner a preset's effects have, in pixels.
pub const PRESET_BORDER_MAX: u32 = 100;
pub const PRESET_RADIUS_MAX: u32 = 200;

/// Effects a capture preset adds to its picture as it's taken, made by the editor's own commands
/// (as Batch Changes makes them), in this order: grey, the border, the round corners, the torn
/// edge, the shadow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresetEffects {
    /// In shades of grey.
    pub grayscale: bool,
    /// A border this many pixels wide; 0 is none.
    pub border: u32,
    pub border_color: crate::Color,
    /// Corners rounded to this radius in pixels; 0 is square.
    pub round_corners: u32,
    /// The bottom edge torn off.
    pub torn_edge: bool,
    /// A soft shadow under it.
    pub shadow: bool,
}

impl Default for PresetEffects {
    fn default() -> PresetEffects {
        PresetEffects { grayscale: false, border: 0, border_color: crate::Color::BLACK, round_corners: 0, torn_edge: false, shadow: false }
    }
}

impl PresetEffects {
    /// Whether there are any.
    pub fn any(&self) -> bool {
        !self.steps().is_empty()
    }

    /// The commands that make them (the id and its parameters), in order.
    pub fn steps(&self) -> Vec<(String, serde_json::Value)> {
        use serde_json::json;
        let mut steps = Vec::new();
        if self.grayscale {
            steps.push(("effect.grayscale".to_string(), json!({})));
        }
        if self.border > 0 {
            steps.push(("effect.border".to_string(), json!({"width": self.border.min(PRESET_BORDER_MAX), "color": self.border_color.to_hex()})));
        }
        if self.round_corners > 0 {
            steps.push(("effect.roundCorners".to_string(), json!({"radius": self.round_corners.min(PRESET_RADIUS_MAX)})));
        }
        if self.torn_edge {
            steps.push(("effect.tornEdge".to_string(), json!({"bottom": true})));
        }
        if self.shadow {
            steps.push(("effect.shadow".to_string(), json!({})));
        }
        steps
    }

    /// What they are, in a few words ("Border, Shadow"), or none.
    pub fn describe(&self) -> Option<String> {
        let names: Vec<&str> = [
            (self.grayscale, "Grey"),
            (self.border > 0, "Border"),
            (self.round_corners > 0, "Round corners"),
            (self.torn_edge, "Torn edge"),
            (self.shadow, "Shadow"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

impl CapturePreset {
    /// Every number in its range, and a name of one line no longer than [`PRESET_NAME_MAX`] (left
    /// as typed otherwise: it's kept as it's being typed).
    pub fn clamped(mut self) -> CapturePreset {
        self.name = self.name.chars().filter(|c| !c.is_control()).take(PRESET_NAME_MAX).collect();
        self.area = self.area.clamped();
        self.delay_secs = self.delay_secs.min(60);
        self.effects.border = self.effects.border.min(PRESET_BORDER_MAX);
        self.effects.round_corners = self.effects.round_corners.min(PRESET_RADIUS_MAX);
        self.folder = self.folder.map(|f| f.trim().to_string()).filter(|f| !f.is_empty() && !f.chars().any(char::is_control));
        self
    }

    /// The settings its capture is kept with: its own folder and file format, where it has them.
    pub fn keep_with(&self, s: &Settings) -> Settings {
        let mut s = s.clone();
        if let Some(f) = self.folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            s.folder = Some(f.to_string());
        }
        if let Some(format) = self.format {
            s.format = format;
        }
        s
    }

    /// Its name as menus show it, the `n`th of the list: `Preset n` when it has none.
    pub fn title(&self, n: usize) -> String {
        let name = self.name.trim();
        if name.is_empty() { format!("Preset {n}") } else { name.to_string() }
    }
}

/// The preset a script names (`--preset "Docs shot"`): by its name as menus show it, in any case,
/// or by its number in the list (from 1).
pub fn preset_named(presets: &[CapturePreset], name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    presets
        .iter()
        .enumerate()
        .position(|(i, p)| p.title(i + 1).to_lowercase() == name)
        .or_else(|| name.parse::<usize>().ok().filter(|n| (1..=presets.len()).contains(n)).map(|n| n - 1))
}

/// The capture service's settings (`settings.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub hotkeys: Hotkeys,
    /// Which defaults the shortcuts were last brought up to (see [`Settings::from_json`]).
    pub hotkeys_version: u32,
    pub after_capture: AfterCapture,
    /// Where captures are saved; `None` is `Pictures/ScreenGrabCraft`.
    pub folder: Option<String>,
    /// The name of a saved capture, before its extension; see [`expand_name`].
    pub file_name: String,
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    /// Draw the mouse pointer into captures of a screen or a window.
    pub include_cursor: bool,
    /// Seconds to wait before a capture starts when it is asked for with a delay.
    pub delay_secs: u32,
    /// The magnifying loupe next to the pointer while choosing an area.
    pub magnifier: bool,
    /// Lines across the screen through the pointer while choosing an area.
    pub crosshair: bool,
    /// Start the capture service when the owner signs in (and restart it if it stops). `None`
    /// until the first run has decided (it turns it on and says so).
    pub start_at_login: Option<bool>,
    /// Frames a second of a GIF recording. It's `gifFrameRate` in the file: the old `gifFps` was
    /// written at every save, so it says nothing of what the owner chose, and is left behind.
    pub gif_frame_rate: u32,
    pub gif_max_secs: u32,
    /// A quick video (Record Video).
    pub video: VideoOptions,
    /// A Video Production recording: what it takes in besides the screen.
    pub production: VideoOptions,
    /// A Video Production recording: the Recorder's area, and whether the screen is in it.
    pub recorder: RecorderOptions,
    /// Frames a second of a video recording.
    pub video_frame_rate: u32,
    /// The longest a video recording runs, in minutes.
    pub video_max_mins: u32,
    /// Keep a quick video at the size recorded (else it is made no larger than 1920 × 1080).
    pub video_full_size: bool,
    pub theme: Theme,
    /// The area of the last region capture, for Repeat Last Capture.
    pub last_region: Option<IRect>,
    /// Whether the first-run window has been seen.
    pub welcomed: bool,
    /// Play a short sound when a capture is taken.
    pub sound: bool,
    /// Take an open editor out of the picture before a capture.
    pub hide_editor: bool,
    /// Ask GitHub for a newer release now and then (the only network request ScreenGrabCraft
    /// makes). A file from before it existed gets the default, on.
    #[serde(default = "on")]
    pub check_updates: bool,
    /// Keep the editor running out of sight while the service runs (started soon after it, and
    /// hidden rather than closed), so a capture opens in it at once instead of waiting for it to
    /// start. A file from before it existed gets the default, on.
    #[serde(default = "on")]
    pub keep_editor_ready: bool,
    /// A red border round the area while it's recorded (turned off and on from the recording's
    /// controls and the tray). On by default.
    #[serde(default = "on")]
    pub recording_border: bool,
    /// Seconds counted down on the screen before a recording (a GIF, a video, Video Production)
    /// starts; 0: none. 3 by default.
    pub record_countdown: u32,
    /// A scrolling capture turns the mouse wheel over the area by itself and stops at the end of
    /// the page (where the system lets it: elsewhere, or off, the owner scrolls). On by default.
    #[serde(default = "on")]
    pub scroll_by_itself: bool,
    /// The longest a scrolling capture's picture gets, in pixels (its longer side, when it goes
    /// any way).
    pub scrolling_longest: u32,
    /// Which way a scrolling capture's page goes. A file from before it existed (or with a way
    /// this version doesn't know) gets the default, down: what it always did.
    pub scroll_direction: ScrollDirection,
    /// Captures of the owner's own making, in the order they're listed. One that can't be read is
    /// let go, not the others.
    #[serde(deserialize_with = "readable")]
    pub presets: Vec<CapturePreset>,
    /// Captures on a timer and at a set time (the Capture page).
    pub timed: crate::timed::TimedCaptures,
    /// Folders captures were kept in besides the captures folder (a capture preset's own), the
    /// latest first: the Recent strip and All captures list theirs too, after the preset
    /// changes folder. See [`Settings::note_folder`].
    pub other_folders: Vec<String>,
}

/// The most other folders remembered (see [`Settings::other_folders`]).
pub const OTHER_FOLDERS_MAX: usize = 20;
/// The longest folder remembered, in characters.
const FOLDER_CHARS_MAX: usize = 1000;

fn on() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            hotkeys: Hotkeys::default(),
            hotkeys_version: HOTKEYS_VERSION,
            after_capture: AfterCapture::default(),
            folder: None,
            file_name: "Capture {date} {time}".to_string(),
            format: ImageFormat::Png,
            jpeg_quality: 90,
            include_cursor: false,
            delay_secs: 3,
            magnifier: true,
            crosshair: true,
            start_at_login: None,
            gif_frame_rate: 30,
            gif_max_secs: 60,
            video: VideoOptions::default(),
            production: VideoOptions::production(),
            recorder: RecorderOptions::default(),
            video_frame_rate: 30,
            video_max_mins: 60,
            video_full_size: false,
            theme: Theme::System,
            last_region: None,
            welcomed: false,
            sound: false,
            hide_editor: true,
            check_updates: true,
            keep_editor_ready: true,
            recording_border: true,
            record_countdown: 3,
            scroll_by_itself: true,
            scrolling_longest: SCROLLING_LONGEST,
            scroll_direction: ScrollDirection::Down,
            presets: Vec::new(),
            timed: crate::timed::TimedCaptures::default(),
            other_folders: Vec::new(),
        }
    }
}

impl Settings {
    /// Reads settings, replacing what can't be read with defaults (field by field where the
    /// JSON is an object, wholesale where it isn't JSON at all).
    ///
    /// Every shortcut is written at every save, so a changed default wouldn't reach anyone who
    /// has a settings file. A file from before the defaults changed is brought up to them where
    /// it still has the old ones; a shortcut the owner chose is left as it is.
    pub fn from_json(text: &str) -> Settings {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text) else {
            return Settings::default();
        };
        let version = map.get("hotkeysVersion").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let mut s = Settings::from_map(map);
        if version < 1 {
            s.hotkeys.bring_up_to_0_1_9();
        }
        s.hotkeys_version = HOTKEYS_VERSION;
        s
    }

    fn from_map(map: serde_json::Map<String, serde_json::Value>) -> Settings {
        let mut out = serde_json::Map::new();
        let defaults = serde_json::to_value(Settings::default()).unwrap_or_default();
        for (k, v) in map {
            // A field that doesn't read on its own is dropped, so the rest still count.
            let mut probe = serde_json::Map::new();
            probe.insert(k.clone(), v.clone());
            if serde_json::from_value::<Settings>(serde_json::Value::Object(probe)).is_ok() && defaults.get(&k).is_some() {
                out.insert(k, v);
            }
        }
        serde_json::from_value::<Settings>(serde_json::Value::Object(out)).unwrap_or_default().clamped()
    }

    /// Every number in its range.
    pub fn clamped(mut self) -> Settings {
        self.jpeg_quality = self.jpeg_quality.clamp(10, 100);
        self.delay_secs = self.delay_secs.min(60);
        self.record_countdown = self.record_countdown.min(RECORD_COUNTDOWN_MAX);
        self.gif_frame_rate = self.gif_frame_rate.clamp(1, 30);
        self.gif_max_secs = self.gif_max_secs.clamp(1, 600);
        self.video_frame_rate = self.video_frame_rate.clamp(5, 30);
        self.video_max_mins = self.video_max_mins.clamp(1, 240);
        self.recorder = self.recorder.clamped();
        self.scrolling_longest = self.scrolling_longest.clamp(SCROLLING_SHORTEST, crate::MAX_SIDE);
        self.presets.truncate(PRESETS_MAX);
        self.presets = std::mem::take(&mut self.presets).into_iter().map(CapturePreset::clamped).collect();
        self.timed = std::mem::take(&mut self.timed).clamped();
        let folders = std::mem::take(&mut self.other_folders);
        for f in folders.iter().take(OTHER_FOLDERS_MAX * 4).rev() {
            self.note_folder(f);
        }
        if self.file_name.trim().is_empty() || self.file_name.len() > 200 {
            self.file_name = Settings::default().file_name;
        }
        self
    }

    /// Notes a folder a capture was just kept in (a capture preset's own), first among
    /// [`Settings::other_folders`]. False when nothing changed: it's the captures folder, it's
    /// first already, or it's no folder.
    pub fn note_folder(&mut self, folder: &str) -> bool {
        let f = folder.trim();
        let same = |a: &str, b: &str| a.trim_end_matches(['/', '\\']).eq_ignore_ascii_case(b.trim_end_matches(['/', '\\']));
        if f.is_empty() || f.chars().count() > FOLDER_CHARS_MAX || f.chars().any(char::is_control) {
            return false;
        }
        if self.folder.as_deref().is_some_and(|c| same(c.trim(), f)) || self.other_folders.first().is_some_and(|o| same(o, f)) {
            return false;
        }
        self.other_folders.retain(|o| !same(o, f));
        self.other_folders.insert(0, f.to_string());
        self.other_folders.truncate(OTHER_FOLDERS_MAX);
        true
    }

    /// Pairs of actions that share a shortcut (only one of each pair can have it), the presets'
    /// among them.
    pub fn clashes(&self) -> Vec<(String, String)> {
        let mut out = self.hotkeys.clashes();
        let keys = &self.hotkeys;
        let presets: Vec<(String, &Hotkey)> =
            self.presets.iter().enumerate().filter_map(|(i, p)| p.hotkey.as_ref().map(|k| (p.title(i + 1), k))).collect();
        let others = [
            ("Open the Image Editor", &keys.editor),
            ("Pause or Resume Recording", &keys.pause),
            ("Stop Recording", &keys.stop),
            ("Draw on the Screen While Recording", &keys.draw),
            (CAMERA_FULL_LABEL, &keys.camera_full),
        ];
        for (i, (a, ka)) in presets.iter().enumerate() {
            for m in CaptureMode::ALL {
                if keys.get(m) == Some(*ka) {
                    out.push((m.label().to_string(), a.clone()));
                }
            }
            for (name, k) in others {
                if k.as_ref() == Some(*ka) {
                    out.push((name.to_string(), a.clone()));
                }
            }
            for (b, kb) in presets.iter().skip(i + 1) {
                if ka == kb {
                    out.push(((*a).to_string(), (*b).to_string()));
                }
            }
        }
        out
    }
}

/// The editor's settings (`editor.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EditorSettings {
    /// The style each tool last drew with.
    pub styles: std::collections::BTreeMap<Kind, Style>,
    /// Files opened or saved lately, newest first.
    pub recent: Vec<String>,
    pub theme: Theme,
    /// Show the strip of recent captures along the bottom.
    pub show_tray: bool,
    /// The format Export proposes.
    pub export_format: ImageFormat,
    /// The drawing tool last picked, which the editor starts with. One that can't be read is
    /// let go, not the rest of the settings with it.
    #[serde(deserialize_with = "or_none")]
    pub tool: Option<Kind>,
    /// The stamp last picked.
    #[serde(deserialize_with = "or_none")]
    pub stamp: Option<crate::object::StampKind>,
    /// What the Fill tool fills with.
    #[serde(deserialize_with = "or_default")]
    pub fill: FillTool,
    /// Whether the Measure tool keeps each measurement on the picture, and its colour.
    #[serde(deserialize_with = "or_default")]
    pub measure: MeasureTool,
    /// What the Cut Out tool takes out (columns or rows) and how the parts meet.
    #[serde(deserialize_with = "or_default")]
    pub cut_out: CutOutTool,
    /// What each tool sets about the shapes it draws besides their style (arrow heads, corners,
    /// a callout's form and tail, the stamp, round or square).
    #[serde(deserialize_with = "or_default")]
    pub options: std::collections::BTreeMap<Kind, ShapeOptions>,
    /// The quick styles' theme, by name (the first theme when it isn't one).
    pub quick_theme: String,
    /// Themes of the owner's own, shown after the built-in ones. One that can't be read is let
    /// go, not the others.
    #[serde(deserialize_with = "readable", skip_serializing_if = "Vec::is_empty")]
    pub own_themes: Vec<crate::quick::OwnTheme>,
    /// Effect presets of the owner's own, shown after the ready-made ones. One that can't be read
    /// is let go, not the others.
    #[serde(deserialize_with = "readable", skip_serializing_if = "Vec::is_empty")]
    pub effect_presets: Vec<crate::presets::EffectPreset>,
    /// The looks starred as favourites, in the order they were starred. One that can't be read
    /// is let go, not the others.
    #[serde(deserialize_with = "readable")]
    pub favorites: Vec<QuickStyle>,
    /// How wide the panes at the right (Properties over Effects) are, in points, as their left
    /// edge was dragged; none for their usual width. Kept in bounds where it's used.
    #[serde(deserialize_with = "or_none")]
    pub side_width: Option<f32>,
    /// The share of those panes' height that Properties has over Effects, as the bar between
    /// them was dragged; none for the usual share. Kept in bounds where it's used.
    #[serde(deserialize_with = "or_none")]
    pub properties_share: Option<f32>,
    /// How tall the Recent strip's thumbnails are, in points, as the strip's top edge was
    /// dragged; none for their usual size. Kept in bounds where it's used.
    #[serde(deserialize_with = "or_none", skip_serializing_if = "Option::is_none")]
    pub strip_thumb: Option<f32>,
    /// The tools' names left off the tool bar (they are under the icons when there is room).
    pub hide_tool_names: bool,
    /// The video editor's theme, by name, for the titles, lower thirds and callouts added from
    /// its Library (empty: each as it was made).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub video_theme: String,
    /// The tool bar's tools after Favorites, in order, by name (View › Customize Tool Bar); none
    /// for the usual ones. A tool left off is still picked by its key.
    #[serde(deserialize_with = "or_default", skip_serializing_if = "Vec::is_empty")]
    pub tool_bar: Vec<String>,
    /// Rulers along the top and the left of the picture, and the guides dragged out of them.
    #[serde(deserialize_with = "or_default")]
    pub show_rulers: bool,
    /// What is moved doesn't snap to the guides and to the picture's edges and middle.
    #[serde(deserialize_with = "or_default")]
    pub no_snap: bool,
    /// Where a part of the picture moved with the Selection tool was is filled from round it
    /// (rather than left see-through).
    #[serde(deserialize_with = "or_default")]
    pub fill_lifted: bool,
    /// Spelling isn't checked while text and callouts are typed (Edit › Check Spelling).
    #[serde(deserialize_with = "or_default")]
    pub no_spell_check: bool,
    /// The words added to the dictionary (Add to Dictionary), as they were typed.
    #[serde(deserialize_with = "readable", skip_serializing_if = "Vec::is_empty")]
    pub own_words: Vec<String>,
    /// The picture or project the Image Editor last had open: opened again when it starts with
    /// nothing to open. Each editor has its own, so that neither writes over the other's.
    #[serde(deserialize_with = "or_none", skip_serializing_if = "Option::is_none")]
    pub last_picture: Option<String>,
    /// The recording the Video Editor last had open, as [`EditorSettings::last_picture`].
    #[serde(deserialize_with = "or_none", skip_serializing_if = "Option::is_none")]
    pub last_video: Option<String>,
}

/// The Fill tool's settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FillTool {
    /// The colour it fills with; a transparent one clears the area.
    pub color: crate::color::Color,
    /// How close (0 to 255 a channel) a colour must be to the one clicked to be filled too.
    pub tolerance: u8,
    /// The colour going on to a second one across what is filled (none for one colour).
    #[serde(skip_serializing_if = "crate::object::Gradient::is_none")]
    pub gradient: crate::object::Gradient,
}

impl Default for FillTool {
    fn default() -> FillTool {
        FillTool { color: crate::color::Color::RED, tolerance: 32, gradient: crate::object::Gradient::default() }
    }
}

/// The Measure tool's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeasureTool {
    /// Each measurement kept on the picture as a dimension line and its length (otherwise it
    /// is shown until the next one).
    pub keep: bool,
    pub color: crate::color::Color,
}

impl Default for MeasureTool {
    fn default() -> MeasureTool {
        MeasureTool { keep: false, color: crate::color::Color::RED }
    }
}

/// How the two parts of a picture meet after Cut Out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CutEdge {
    #[default]
    Straight,
    /// Teeth, as a saw's, with a thin see-through gap.
    Saw,
    /// A gentle wave, with a thin see-through gap.
    Wave,
}

impl CutEdge {
    pub const ALL: [CutEdge; 3] = [CutEdge::Straight, CutEdge::Saw, CutEdge::Wave];

    /// Its name in commands.
    pub fn name(self) -> &'static str {
        match self {
            CutEdge::Straight => "straight",
            CutEdge::Saw => "saw",
            CutEdge::Wave => "wave",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CutEdge::Straight => "Straight",
            CutEdge::Saw => "Saw",
            CutEdge::Wave => "Wave",
        }
    }

    pub fn from_name(s: &str) -> Option<CutEdge> {
        CutEdge::ALL.into_iter().find(|e| e.name().eq_ignore_ascii_case(s.trim()))
    }
}

/// The Cut Out tool's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CutOutTool {
    /// Rows (a strip from side to side) rather than columns (one from top to bottom).
    pub rows: bool,
    pub edge: CutEdge,
}

/// A setting that can't be read is its default.
fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// A list of which only the entries that can be read are kept.
fn readable<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|i| serde_json::from_value(i).ok()).collect(),
        _ => Vec::new(),
    })
}

/// A word fit for the dictionary of the owner's own: trimmed, one word (no spaces or control
/// characters), with a letter in it, at most 48 characters.
fn own_word(word: &str) -> Option<String> {
    let w = word.trim();
    let fits = (1..=48).contains(&w.chars().count()) && w.chars().any(char::is_alphabetic) && !w.chars().any(|c| c.is_whitespace() || c.is_control());
    fits.then(|| w.to_string())
}

/// A setting that can't be read is none.
fn or_none<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

impl EditorSettings {
    pub const MAX_RECENT: usize = 20;
    /// The longest path kept as the last file open (Windows' longest, in bytes to spare).
    pub const MAX_PATH: usize = 32_767;

    pub fn from_json(text: &str) -> EditorSettings {
        serde_json::from_str::<EditorSettings>(text).unwrap_or_default().clamped()
    }

    pub fn clamped(mut self) -> EditorSettings {
        for s in self.styles.values_mut() {
            *s = s.clamped();
        }
        for o in self.options.values_mut() {
            *o = o.clamped();
        }
        self.recent.truncate(EditorSettings::MAX_RECENT);
        self.favorites = self.favorites.iter().map(|f| f.clamped()).collect();
        self.favorites.dedup();
        self.favorites.truncate(crate::quick::MAX_FAVORITES);
        if self.quick_theme.len() > 64 {
            self.quick_theme.clear();
        }
        // Own themes with a name to keep, none named as a built-in one or as one before it.
        let mut kept: Vec<crate::quick::OwnTheme> = Vec::new();
        for t in std::mem::take(&mut self.own_themes) {
            let Some(name) = crate::quick::theme_name(&t.name) else { continue };
            if crate::quick::is_built_in(&name) || kept.iter().any(|k| k.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            if kept.len() < crate::quick::MAX_OWN_THEMES {
                kept.push(crate::quick::OwnTheme { name, colors: t.colors });
            }
        }
        self.own_themes = kept;
        // Presets fit to keep, none named as a ready-made one or as one before it.
        let mut presets: Vec<crate::presets::EffectPreset> = Vec::new();
        for p in std::mem::take(&mut self.effect_presets).into_iter().filter_map(crate::presets::EffectPreset::clamped) {
            if crate::presets::is_ready_made(&p.name) || presets.iter().any(|k| k.name.eq_ignore_ascii_case(&p.name)) {
                continue;
            }
            if presets.len() < crate::presets::MAX_PRESETS {
                presets.push(p);
            }
        }
        self.effect_presets = presets;
        self.tool_bar.retain(|t| !t.is_empty() && t.len() <= 32);
        self.tool_bar.truncate(64);
        let mut words: Vec<String> = Vec::new();
        for w in std::mem::take(&mut self.own_words) {
            if let Some(w) = own_word(&w)
                && !words.iter().any(|k| k.to_lowercase() == w.to_lowercase())
                && words.len() < EditorSettings::MAX_OWN_WORDS
            {
                words.push(w);
            }
        }
        self.own_words = words;
        // A path no system has (empty, too long, with a nul in it) isn't one to open again.
        let path = |p: Option<String>| p.filter(|p| !p.trim().is_empty() && p.len() <= EditorSettings::MAX_PATH && !p.contains('\0'));
        self.last_picture = path(self.last_picture.take());
        self.last_video = path(self.last_video.take());
        self
    }

    /// The most words added to the dictionary that are kept.
    pub const MAX_OWN_WORDS: usize = 5_000;

    /// Adds a word to the dictionary of the owner's own; whether it was added (not one already
    /// there, nor anything but a word, nor one more than are kept).
    pub fn add_word(&mut self, word: &str) -> bool {
        let Some(w) = own_word(word) else { return false };
        if self.own_words.len() >= EditorSettings::MAX_OWN_WORDS || self.own_words.iter().any(|k| k.to_lowercase() == w.to_lowercase()) {
            return false;
        }
        self.own_words.push(w);
        true
    }

    /// Keeps an effect preset of the owner's own (one of the same name is replaced); its name as
    /// kept, or why it can't be.
    pub fn keep_preset(&mut self, name: &str, steps: Vec<crate::presets::EffectStep>) -> Result<String, String> {
        let name = crate::presets::preset_name(name).ok_or_else(|| "Give the preset a name.".to_string())?;
        if crate::presets::is_ready_made(&name) {
            return Err(format!("{name} is a ready-made preset's name."));
        }
        let preset = crate::presets::EffectPreset { name: name.clone(), steps }
            .clamped()
            .ok_or_else(|| "A preset holds the picture's effects only.".to_string())?;
        if let Some(p) = self.effect_presets.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)) {
            *p = preset;
        } else if self.effect_presets.len() >= crate::presets::MAX_PRESETS {
            return Err(format!("{} presets of your own are kept at most; delete one first.", crate::presets::MAX_PRESETS));
        } else {
            self.effect_presets.push(preset);
        }
        Ok(name)
    }

    /// Lets an effect preset of the owner's own go.
    pub fn forget_preset(&mut self, name: &str) {
        self.effect_presets.retain(|p| !p.name.eq_ignore_ascii_case(name));
    }

    /// The quick styles' theme in use.
    pub fn quick_theme(&self) -> crate::quick::QuickTheme {
        crate::quick::theme(&self.quick_theme, &self.own_themes)
    }

    /// Keeps a theme of the owner's own (one of the same name is replaced) and puts it in use;
    /// its name as kept, or why it can't be.
    pub fn keep_theme(&mut self, name: &str, colors: [crate::color::Color; 4]) -> Result<String, String> {
        let name = crate::quick::theme_name(name).ok_or_else(|| "Give the theme a name.".to_string())?;
        if crate::quick::is_built_in(&name) {
            return Err(format!("{name} is a built-in theme's name."));
        }
        let theme = crate::quick::OwnTheme { name: name.clone(), colors };
        if let Some(t) = self.own_themes.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&name)) {
            *t = theme;
        } else if self.own_themes.len() >= crate::quick::MAX_OWN_THEMES {
            return Err(format!("{} themes of your own are kept at most; delete one first.", crate::quick::MAX_OWN_THEMES));
        } else {
            self.own_themes.push(theme);
        }
        self.quick_theme = name.clone();
        Ok(name)
    }

    /// Lets a theme of the owner's own go; the first built-in one is used if it was in use.
    pub fn forget_theme(&mut self, name: &str) {
        self.own_themes.retain(|t| !t.name.eq_ignore_ascii_case(name));
        if self.quick_theme.eq_ignore_ascii_case(name) {
            self.quick_theme.clear();
        }
    }

    /// What a tool sets about the shapes it draws: what it was last given, over its defaults.
    pub fn options(&self, kind: Kind) -> ShapeOptions {
        let defaults = match kind {
            Kind::Arrow => ShapeOptions { heads: Some(crate::object::ArrowHeads::End), ..ShapeOptions::default() },
            Kind::Rect => ShapeOptions { radius: Some(0.0), ..ShapeOptions::default() },
            Kind::Callout => ShapeOptions {
                form: Some(crate::object::CalloutForm::Rounded),
                tail: Some(crate::object::TailSpot::DownLeft),
                ..ShapeOptions::default()
            },
            Kind::Stamp => ShapeOptions { stamp: Some(self.stamp.unwrap_or_default()), ..ShapeOptions::default() },
            Kind::Spotlight => ShapeOptions { round: Some(false), ..ShapeOptions::default() },
            Kind::Polygon => ShapeOptions { sides: Some(crate::object::MIN_SIDES), star: Some(false), ..ShapeOptions::default() },
            Kind::Step => ShapeOptions {
                labels: Some(crate::object::StepLabels::Numbers),
                badge: Some(crate::object::BadgeShape::Circle),
                ..ShapeOptions::default()
            },
            _ => ShapeOptions::default(),
        };
        // A rectangle's and an ellipse's are kept as one, the Shape tool's; which of the two it
        // draws is the tool itself.
        let mut kept = self.options.get(&kind.family()).copied().unwrap_or_default();
        if kind.family() == Kind::Rect {
            kept.round = None;
            // A polygon's corners say nothing of a rectangle or an ellipse.
            if kind != Kind::Polygon {
                kept.sides = None;
                kept.star = None;
            }
        }
        defaults.merged(kept)
    }

    /// Whether `look` is starred.
    pub fn is_favorite(&self, look: &QuickStyle) -> bool {
        let look = look.clamped();
        self.favorites.contains(&look)
    }

    /// Stars `look`, or takes its star away; true when it is starred now.
    pub fn toggle_favorite(&mut self, look: &QuickStyle) -> bool {
        let look = look.clamped();
        if let Some(i) = self.favorites.iter().position(|f| *f == look) {
            self.favorites.remove(i);
            false
        } else {
            if self.favorites.len() >= crate::quick::MAX_FAVORITES {
                self.favorites.remove(0);
            }
            self.favorites.push(look);
            true
        }
    }

    /// The style a tool draws with: the last one used, or the kind's default.
    pub fn style(&self, kind: Kind) -> Style {
        // Polygons look as the Shape tool's rectangles did until they have a look of their own.
        let shared = || if kind == Kind::Polygon { self.styles.get(&Kind::Rect).copied() } else { None };
        self.styles.get(&kind).copied().or_else(shared).unwrap_or_else(|| kind.default_style())
    }

    /// Puts `path` first in the recent files.
    pub fn remember(&mut self, path: &str) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_string());
        self.recent.truncate(EditorSettings::MAX_RECENT);
    }
}

/// A moment in local time, for naming captures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The name a capture is saved under: `template` with `{date}` (2026-10-14), `{time}` (14.05.09),
/// `{year}`, `{month}`, `{day}`, `{hour}`, `{minute}`, `{second}`, `{source}` (the window or
/// screen captured) and `{n}` (a number that makes the name unique, given by the caller)
/// replaced. Characters no file system takes are replaced by `-`, and the result is never empty.
pub fn expand_name(template: &str, at: Stamp, source: &str, n: u32) -> String {
    let date = format!("{:04}-{:02}-{:02}", at.year, at.month, at.day);
    let time = format!("{:02}.{:02}.{:02}", at.hour, at.minute, at.second);
    let mut out = template.to_string();
    for (key, value) in [
        ("{date}", date),
        ("{time}", time),
        ("{year}", format!("{:04}", at.year)),
        ("{month}", format!("{:02}", at.month)),
        ("{day}", format!("{:02}", at.day)),
        ("{hour}", format!("{:02}", at.hour)),
        ("{minute}", format!("{:02}", at.minute)),
        ("{second}", format!("{:02}", at.second)),
        ("{source}", source.chars().take(60).collect()),
        ("{n}", n.to_string()),
    ] {
        out = out.replace(key, &value);
    }
    let cleaned: String =
        out.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c }).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().chars().take(180).collect::<String>();
    if cleaned.is_empty() { "Capture".to_string() } else { cleaned }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_kept_and_read_back_and_a_bad_one_is_let_go() {
        let mut s = Settings::default();
        assert!(s.presets.is_empty(), "none to start with");
        s.presets = vec![
            CapturePreset {
                name: "Docs shot".into(),
                area: PresetArea::Fixed { w: 800, h: 600 },
                delay_secs: 3,
                after: AfterCapture { show_bar: false, open_editor: false, copy: true, save: false },
                hotkey: Some(Hotkey::new(true, true, false, false, "D")),
                effects: PresetEffects { border: 3, shadow: true, ..PresetEffects::default() },
                folder: Some("D:/Docs/Shots".into()),
                format: Some(ImageFormat::Jpeg),
            },
            CapturePreset { name: "Wide".into(), area: PresetArea::Shape { w: 16, h: 9 }, ..CapturePreset::default() },
            CapturePreset { name: "Page".into(), area: PresetArea::Scrolling, ..CapturePreset::default() },
        ];
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(Settings::from_json(&text).presets, s.presets);
        // One that can't be read is let go; one with a bad part keeps the rest.
        let text = text.replacen(r#""name":"Wide""#, r#""name":12"#, 1).replacen(r#""area":"scrolling""#, r#""area":"teleport""#, 1);
        let back = Settings::from_json(&text).presets;
        assert_eq!(back.len(), 2, "{back:?}");
        assert_eq!(back[0].name, "Docs shot");
        assert_eq!((back[1].name.as_str(), back[1].area), ("Page", PresetArea::Region), "an area that can't be read is a region");
    }

    #[test]
    fn presets_are_brought_into_range() {
        let wild =
            CapturePreset { name: "  \u{7}".into(), area: PresetArea::Fixed { w: 0, h: u32::MAX }, delay_secs: 9999, ..CapturePreset::default() };
        let mut s = Settings { presets: vec![wild; PRESETS_MAX + 5], ..Settings::default() };
        s.presets[1].area = PresetArea::Shape { w: 0, h: 500 };
        s.presets[2].name = "x".repeat(500);
        let s = s.clamped();
        assert_eq!(s.presets.len(), PRESETS_MAX);
        assert_eq!(s.presets[0].name, "  ", "kept as typed, but on one line");
        assert_eq!(s.presets[0].title(1), "Preset 1", "a name to show");
        assert_eq!(CapturePreset { name: " Wide ".into(), ..CapturePreset::default() }.title(4), "Wide");
        assert_eq!(s.presets[0].area, PresetArea::Fixed { w: FIXED_MIN, h: FIXED_MAX });
        assert_eq!(s.presets[0].delay_secs, 60);
        assert_eq!(s.presets[1].area, PresetArea::Shape { w: 1, h: SHAPE_MAX });
        assert_eq!(s.presets[2].name.chars().count(), PRESET_NAME_MAX);
    }

    #[test]
    fn folders_captures_were_kept_in_are_remembered_latest_first() {
        let mut s = Settings { folder: Some("C:/Captures".into()), ..Settings::default() };
        assert!(s.note_folder("D:/Docs/Shots"));
        assert!(s.note_folder(" E:/Bugs "));
        assert!(!s.note_folder("E:/Bugs/"), "first already");
        assert!(!s.note_folder("c:/captures"), "the captures folder is listed anyway");
        assert!(!s.note_folder("  ") && !s.note_folder("D:/\u{7}"));
        assert!(s.note_folder("d:/docs/shots"));
        assert_eq!(s.other_folders, ["d:/docs/shots", "E:/Bugs"]);
        for i in 0..50 {
            s.note_folder(&format!("F:/{i}"));
        }
        assert_eq!(s.other_folders.len(), OTHER_FOLDERS_MAX);
        assert_eq!(s.other_folders.first().map(String::as_str), Some("F:/49"));
        // Kept through a settings file, cleaned as it's read; one from before has none.
        let back = Settings::from_json(&serde_json::to_string(&s).unwrap());
        assert_eq!(back.other_folders, s.other_folders);
        let odd = Settings::from_json(r#"{"otherFolders": ["G:/A", "", "G:/A", "\u0007", "H:/B"]}"#);
        assert_eq!(odd.other_folders, ["G:/A", "H:/B"]);
        assert!(Settings::from_json(r#"{"otherFolders": 5}"#).other_folders.is_empty());
        assert!(Settings::from_json("{}").other_folders.is_empty());
    }

    #[test]
    fn a_presets_effects_are_its_commands_in_order_and_its_folder_and_format_its_own() {
        let none = PresetEffects::default();
        assert!(!none.any() && none.describe().is_none());
        let all = PresetEffects { grayscale: true, border: 500, border_color: crate::Color::WHITE, round_corners: 12, torn_edge: true, shadow: true };
        let ids: Vec<String> = all.steps().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["effect.grayscale", "effect.border", "effect.roundCorners", "effect.tornEdge", "effect.shadow"]);
        assert_eq!(all.steps()[1].1, serde_json::json!({"width": PRESET_BORDER_MAX, "color": "#FFFFFF"}), "at most the widest");
        assert_eq!(all.describe().as_deref(), Some("Grey, Border, Round corners, Torn edge, Shadow"));
        // Its folder and format, else the settings'.
        let s = Settings { folder: Some("C:/Captures".into()), format: ImageFormat::Png, ..Settings::default() };
        let own = CapturePreset { folder: Some(" D:/Docs ".into()), format: Some(ImageFormat::Jpeg), ..CapturePreset::default() };
        let kept = own.keep_with(&s);
        assert_eq!((kept.folder.as_deref(), kept.format), (Some("D:/Docs"), ImageFormat::Jpeg));
        let kept = CapturePreset::default().keep_with(&s);
        assert_eq!((kept.folder.as_deref(), kept.format), (Some("C:/Captures"), ImageFormat::Png));
        // A blank or broken folder is none; one from an older version has none of these.
        let p =
            CapturePreset { folder: Some("  ".into()), effects: PresetEffects { round_corners: 9999, ..none }, ..CapturePreset::default() }.clamped();
        assert_eq!((p.folder, p.effects.round_corners), (None, PRESET_RADIUS_MAX));
        let old: CapturePreset = serde_json::from_str(r#"{"name": "Old", "area": "window"}"#).unwrap();
        assert_eq!((old.effects, old.folder, old.format), (none, None, None));
        let odd: CapturePreset = serde_json::from_str(r#"{"name": "Odd", "effects": 5, "folder": [1], "format": "heif"}"#).unwrap();
        assert_eq!((odd.name.as_str(), odd.effects, odd.folder, odd.format), ("Odd", none, None, None));
        // TIFF is one of the formats a preset can keep its captures in.
        let tiff: CapturePreset = serde_json::from_str(r#"{"name": "Scans", "format": "tiff"}"#).unwrap();
        assert_eq!(tiff.format, Some(ImageFormat::Tiff));
    }

    #[test]
    fn a_preset_is_found_by_its_name_or_its_number() {
        let presets = vec![
            CapturePreset { name: "Docs shot".into(), ..CapturePreset::default() },
            CapturePreset { name: " ".into(), ..CapturePreset::default() },
            CapturePreset { name: "3".into(), ..CapturePreset::default() },
        ];
        assert_eq!(preset_named(&presets, "docs SHOT "), Some(0));
        assert_eq!(preset_named(&presets, "Preset 2"), Some(1), "as menus name it");
        assert_eq!(preset_named(&presets, "2"), Some(1));
        assert_eq!(preset_named(&presets, "3"), Some(2), "its name first");
        assert_eq!(preset_named(&presets, "4"), None);
        assert_eq!(preset_named(&presets, "0"), None);
        assert_eq!(preset_named(&presets, ""), None);
        assert_eq!(preset_named(&presets, "Nothing"), None);
    }

    #[test]
    fn a_preset_starts_the_capture_of_its_kind() {
        let modes: Vec<CaptureMode> = PresetArea::KINDS.iter().map(|a| a.mode()).collect();
        assert_eq!(
            modes,
            [
                CaptureMode::Region,
                CaptureMode::Region,
                CaptureMode::Region,
                CaptureMode::Freehand,
                CaptureMode::Window,
                CaptureMode::Screen,
                CaptureMode::AllScreens,
                CaptureMode::Scrolling
            ]
        );
        assert!(PresetArea::Shape { w: 1, h: 1 }.same_kind(PresetArea::Shape { w: 16, h: 9 }));
        assert!(!PresetArea::Shape { w: 1, h: 1 }.same_kind(PresetArea::Fixed { w: 1, h: 1 }));
        assert_eq!(PresetArea::Fixed { w: 800, h: 600 }.describe(), "800 × 600");
        assert_eq!(PresetArea::Shape { w: 16, h: 9 }.describe(), "Region, 16:9");
    }

    #[test]
    fn a_presets_shortcut_that_another_has_is_said() {
        let mut s = Settings::default();
        let region = s.hotkeys.region.clone();
        let own = Some(Hotkey::new(true, true, false, false, "D"));
        s.presets = vec![
            CapturePreset { name: "A".into(), hotkey: region, ..CapturePreset::default() },
            CapturePreset { name: "B".into(), hotkey: own.clone(), ..CapturePreset::default() },
            CapturePreset { name: "C".into(), hotkey: own, ..CapturePreset::default() },
            CapturePreset { name: "D".into(), hotkey: None, ..CapturePreset::default() },
        ];
        s.hotkeys.editor = Some(Hotkey::new(true, true, false, false, "D"));
        let clashes = s.clashes();
        assert!(clashes.contains(&("Capture Region".to_string(), "A".to_string())), "{clashes:?}");
        assert!(clashes.contains(&("Open the Image Editor".to_string(), "B".to_string())), "{clashes:?}");
        assert!(clashes.contains(&("B".to_string(), "C".to_string())), "{clashes:?}");
        assert!(!clashes.iter().any(|(a, b)| a == "D" || b == "D"));
    }

    #[test]
    fn only_still_pictures_are_taken_while_recording() {
        let still: Vec<CaptureMode> = CaptureMode::ALL.into_iter().filter(|m| m.is_still()).collect();
        assert_eq!(
            still,
            vec![
                CaptureMode::Region,
                CaptureMode::Adjust,
                CaptureMode::Freehand,
                CaptureMode::Window,
                CaptureMode::Screen,
                CaptureMode::AllScreens,
                CaptureMode::Repeat
            ]
        );
    }

    #[test]
    fn a_recording_counts_down_three_seconds_unless_told_otherwise() {
        assert_eq!(Settings::from_json("{}").record_countdown, 3, "a file from before it existed");
        assert_eq!(Settings::from_json(r#"{"recordCountdown": 0}"#).record_countdown, 0, "turned off");
        assert_eq!(Settings::from_json(r#"{"recordCountdown": 99}"#).clamped().record_countdown, RECORD_COUNTDOWN_MAX);
        assert_eq!(CaptureMode::from_arg("camera"), Some(CaptureMode::Camera));
        assert!(!CaptureMode::Camera.is_still(), "the camera isn't taken from while a recording has it");
    }

    #[test]
    fn hotkeys_parse_and_print() {
        let h = Hotkey::parse("ctrl + shift + prtsc").unwrap();
        assert_eq!(h, Hotkey::new(true, false, true, false, "PrintScreen"));
        assert_eq!(h.display("Win"), "Ctrl+Shift+PrintScreen");
        assert_eq!(Hotkey::parse("Cmd+Option+f9").unwrap().display("Cmd"), "Alt+Cmd+F9");
        for bad in ["", "Ctrl+", "Hyper+A", "Ctrl+Banana", "+"] {
            assert_eq!(Hotkey::parse(bad), None, "{bad}");
        }
        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<Hotkey>(&json).unwrap(), h);
    }

    #[test]
    fn gif_is_ctrl_alt_print_screen_and_all_screens_leaves_windows_its_key() {
        let k = Hotkeys::defaults_for(false);
        assert_eq!(k.gif, Some(Hotkey::new(true, true, false, false, "PrintScreen")));
        assert_eq!(k.scrolling, Some(Hotkey::new(false, true, true, false, "PrintScreen")));
        assert_eq!(k.all_screens, None);
        assert_eq!(Settings::default().hotkeys_version, HOTKEYS_VERSION);
    }

    /// A settings file written before 0.1.9, with every shortcut as it was by default then.
    fn file_before_0_1_9(gif: &str) -> String {
        format!(
            r#"{{"hotkeys":{{"region":"PrintScreen","window":"Alt+PrintScreen","screen":"Ctrl+PrintScreen","allScreens":"Ctrl+Shift+PrintScreen","repeat":"Shift+PrintScreen","scrolling":"Ctrl+Alt+PrintScreen","gif":"{gif}"}},"delaySecs":5}}"#
        )
    }

    #[test]
    fn a_file_from_before_gets_the_new_shortcuts_where_they_were_the_old_defaults() {
        let s = Settings::from_json(&file_before_0_1_9("Alt+Shift+PrintScreen"));
        if cfg!(target_os = "macos") {
            return;
        }
        assert_eq!(s.hotkeys.gif, Some(Hotkey::new(true, true, false, false, "PrintScreen")));
        assert_eq!(s.hotkeys.scrolling, Some(Hotkey::new(false, true, true, false, "PrintScreen")));
        assert_eq!(s.hotkeys.all_screens, None);
        assert_eq!(s.delay_secs, 5);
        assert_eq!(s.hotkeys_version, HOTKEYS_VERSION);
        assert!(s.hotkeys.clashes().is_empty());
    }

    #[test]
    fn a_shortcut_the_owner_chose_is_kept() {
        // GIF on a key of the owner's own: neither GIF nor Scrolling moves.
        let s = Settings::from_json(&file_before_0_1_9("Ctrl+Shift+G"));
        assert_eq!(s.hotkeys.gif, Some(Hotkey::new(true, false, true, false, "G")));
        assert_eq!(s.hotkeys.scrolling, Some(Hotkey::new(true, true, false, false, "PrintScreen")));
        // Once brought up to date, the file's shortcuts are the owner's: nothing moves again.
        let text = serde_json::to_string(&Settings { hotkeys: Hotkeys::defaults_for(false), ..Settings::default() }).unwrap();
        let mut again = Settings::from_json(&text);
        again.hotkeys.all_screens = Some(Hotkey::new(true, false, true, false, "PrintScreen"));
        let text = serde_json::to_string(&again).unwrap();
        assert_eq!(Settings::from_json(&text).hotkeys.all_screens, Some(Hotkey::new(true, false, true, false, "PrintScreen")));
    }

    #[test]
    fn default_hotkeys_do_not_clash() {
        for mac in [false, true] {
            assert!(Hotkeys::defaults_for(mac).clashes().is_empty());
        }
        let mut h = Hotkeys::defaults_for(false);
        h.set(CaptureMode::Gif, h.region.clone());
        assert_eq!(h.clashes(), vec![("Capture Region".to_string(), "Record GIF".to_string())]);
    }

    #[test]
    fn bad_settings_fall_back_field_by_field() {
        assert_eq!(Settings::from_json("not json"), Settings::default());
        assert_eq!(Settings::from_json("[1,2]"), Settings::default());
        let s = Settings::from_json(r#"{"format":"jpeg","jpegQuality":5,"delaySecs":"soon","hotkeys":{"region":"Nope+Q"},"unknown":1}"#);
        assert_eq!(s.format, ImageFormat::Jpeg);
        assert_eq!(s.jpeg_quality, 10, "clamped");
        assert_eq!(s.delay_secs, 3, "unreadable: the default");
        assert_eq!(s.hotkeys, Hotkeys::default(), "unreadable: the default");
        let round = Settings::from_json(&serde_json::to_string(&s).unwrap());
        assert_eq!(round, s);
    }

    #[test]
    fn the_default_copies_and_opens_the_editor_without_stopping() {
        let s = Settings::default();
        assert!(s.after_capture.copy && s.after_capture.open_editor);
        assert!(!s.after_capture.show_bar);
        assert!(s.hide_editor);
    }

    #[test]
    fn the_editor_is_kept_ready_unless_the_owner_says_not_and_adjusting_has_no_shortcut() {
        assert!(Settings::default().keep_editor_ready);
        assert!(Settings::from_json(r#"{"hideEditor":true}"#).keep_editor_ready, "a file from before it existed");
        assert!(!Settings::from_json(r#"{"keepEditorReady":false}"#).keep_editor_ready);
        for mac in [false, true] {
            let keys = Hotkeys::defaults_for(mac);
            assert_eq!(keys.get(CaptureMode::Adjust), None);
        }
        assert_eq!(CaptureMode::from_arg("adjust"), Some(CaptureMode::Adjust));
        let mut keys = Hotkeys::default();
        let k = Hotkey::new(true, true, false, false, "A");
        keys.set(CaptureMode::Adjust, Some(k.clone()));
        assert_eq!(keys.get(CaptureMode::Adjust), Some(&k));
    }

    #[test]
    fn a_file_from_before_the_default_ran_at_once_gets_it() {
        // Every start used to write `preview: true`, the old default, so it says nothing of what
        // the owner chose.
        let s = Settings::from_json(r#"{"afterCapture":{"preview":true,"openEditor":true,"copy":false,"save":true}}"#);
        assert!(!s.after_capture.show_bar);
        assert!(!s.after_capture.copy, "the rest stays as chosen");
        let s = Settings::from_json(r#"{"afterCapture":{"showBar":true}}"#);
        assert!(s.after_capture.show_bar);
        assert_eq!(Settings::from_json(&serde_json::to_string(&s).unwrap()), s);
    }

    #[test]
    fn a_file_from_before_smooth_recordings_gets_them() {
        assert_eq!(Settings::default().gif_frame_rate, 30);
        assert_eq!(Settings::from_json(r#"{"gifFps":12}"#).gif_frame_rate, 30);
        let s = Settings::from_json(r#"{"gifFrameRate":15}"#);
        assert_eq!(s.gif_frame_rate, 15, "a rate of its own is kept");
        assert_eq!(Settings::from_json(&serde_json::to_string(&s).unwrap()), s);
        assert_eq!(Settings::from_json(r#"{"gifFrameRate":500}"#).gif_frame_rate, 30);
    }

    #[test]
    fn update_checks_are_on_unless_turned_off() {
        assert!(Settings::default().check_updates);
        // A file from before the setting existed.
        assert!(Settings::from_json(r#"{"format":"jpeg","welcomed":true}"#).check_updates);
        assert!(serde_json::from_str::<Settings>(r#"{"welcomed":true}"#).unwrap().check_updates);
        let off = Settings::from_json(r#"{"checkUpdates":false}"#);
        assert!(!off.check_updates);
        assert_eq!(Settings::from_json(&serde_json::to_string(&off).unwrap()), off);
        assert!(Settings::from_json(r#"{"checkUpdates":"sometimes"}"#).check_updates, "unreadable: the default");
    }

    #[test]
    fn a_scrolling_capture_goes_down_unless_the_owner_chose_another_way() {
        assert_eq!(Settings::default().scroll_direction, ScrollDirection::Down);
        // A file from before the setting existed reads as before, the rest of it kept.
        let old = r#"{"scrollByItself":false,"scrollingLongest":5000,"welcomed":true}"#;
        let s = Settings::from_json(old);
        assert_eq!(s.scroll_direction, ScrollDirection::Down);
        assert!(!s.scroll_by_itself && s.welcomed);
        assert_eq!(s.scrolling_longest, 5000);
        assert_eq!(serde_json::from_str::<Settings>(old).unwrap().scroll_direction, ScrollDirection::Down);
        // Each way is kept, and read back.
        for d in ScrollDirection::ALL {
            let s = Settings { scroll_direction: d, ..Settings::default() };
            let text = serde_json::to_string(&s).unwrap();
            assert!(text.contains(&format!(r#""scrollDirection":"{}""#, d.word())), "{text}");
            assert_eq!(Settings::from_json(&text).scroll_direction, d);
            assert_eq!(ScrollDirection::from_word(d.word()), Some(d));
            assert_eq!(ScrollDirection::from_word(&d.word().to_uppercase()), Some(d));
        }
        // A way this version doesn't know, or not a way at all: down, and nothing else lost.
        for bad in [r#""diagonal""#, "7", "null", r#"{"up":true}"#] {
            let s = Settings::from_json(&format!(r#"{{"scrollDirection":{bad},"scrollingLongest":4000}}"#));
            assert_eq!(s.scroll_direction, ScrollDirection::Down, "{bad}");
            assert_eq!(s.scrolling_longest, 4000, "{bad}");
        }
        for word in ["", "sideways", "down-ish", "\u{0}"] {
            assert_eq!(ScrollDirection::from_word(word), None, "{word:?}");
        }
        assert!(ScrollDirection::Right.sideways() && ScrollDirection::Left.sideways());
        assert!(!ScrollDirection::Down.sideways() && !ScrollDirection::Up.sideways() && !ScrollDirection::Any.sideways());
    }

    #[test]
    fn the_recorders_choices_are_kept_and_a_file_from_before_gets_the_defaults() {
        // A file from before the Recorder: the screen, an area dragged out, 1920 × 1080 for a fixed size.
        let old = Settings::from_json(r#"{"production":{"systemSound":false,"microphone":true,"camera":false}}"#);
        assert_eq!(old.recorder, RecorderOptions::default());
        assert!(old.recorder.screen && old.recorder.area == RecordArea::Region);
        assert!(old.production.microphone && !old.production.system_sound, "the rest is as chosen");
        let recorder = RecorderOptions {
            area: RecordArea::Fixed,
            monitor: Some(MonitorChoice { name: "DELL U2720Q".into(), x: -2560, y: 0 }),
            width: 1080,
            height: 1920,
            screen: false,
        };
        let s = Settings { recorder, ..Settings::default() };
        let back = Settings::from_json(&serde_json::to_string(&s).unwrap());
        assert_eq!(back.recorder, s.recorder);
        // Sizes are kept in range; an area this version doesn't know leaves the Recorder at its defaults only.
        let s = Settings::from_json(r#"{"recorder":{"area":"fixed","width":0,"height":99999},"delaySecs":7}"#);
        assert_eq!((s.recorder.width, s.recorder.height), (FIXED_MIN, FIXED_MAX));
        let s = Settings::from_json(r#"{"recorder":{"area":"hologram"},"delaySecs":7}"#);
        assert_eq!((s.recorder.clone(), s.delay_secs), (RecorderOptions::default(), 7));
        for a in RecordArea::ALL {
            assert!(!a.label().is_empty());
            assert_eq!(a.chosen_on_screen(), !matches!(a, RecordArea::Screen | RecordArea::AllScreens));
        }
    }

    #[test]
    fn a_remembered_monitor_is_found_again() {
        let c = MonitorChoice { name: "DELL".into(), x: 1920, y: 0 };
        let two_dells = [("DELL", 0, 0), ("DELL", 1920, 0), ("LG", 3840, 0)];
        assert_eq!(c.pick(&two_dells), Some(1), "the one where it was");
        assert_eq!(c.pick(&[("LG", 0, 0), ("DELL", -1920, 0)]), Some(1), "moved");
        assert_eq!(c.pick(&[("LG", 0, 0), ("Generic", 1920, 0)]), Some(1), "renamed");
        assert_eq!(c.pick(&[("LG", 0, 0)]), None);
        assert_eq!(c.pick(&[]), None);
    }

    #[test]
    fn several_microphones_and_cameras_are_each_recorded_once_and_not_too_many() {
        let o = VideoOptions {
            microphone_name: Some("Headset".into()),
            more_microphones: vec!["Desk mic".into(), "Headset".into(), "Desk mic".into(), "Line in".into(), "Fourth".into(), "Fifth".into()],
            camera_index: None,
            more_cameras: vec![2, 2, 5, 6, 7, 8],
            ..VideoOptions::production()
        };
        let mics = o.microphones();
        assert_eq!(mics, vec![Some("Headset".into()), Some("Desk mic".into()), Some("Line in".into()), Some("Fourth".into())]);
        assert_eq!(o.cameras(), vec![None, Some(2), Some(5), Some(6)]);
        assert_eq!((mics.len(), o.cameras().len()), (MOST_MICROPHONES, MOST_CAMERAS));
        // Only while each is on.
        assert!(VideoOptions { microphone: false, ..o.clone() }.microphones().is_empty());
        assert!(VideoOptions { camera: false, ..o.clone() }.cameras().is_empty());
        // Settings from before there were several read as one of each, and come back the same.
        let old: VideoOptions = serde_json::from_str(r#"{"microphone": true, "microphoneName": "Headset", "camera": true}"#).unwrap();
        assert_eq!((old.microphones(), old.cameras()), (vec![Some("Headset".to_string())], vec![None]));
        let back: VideoOptions = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn something_must_be_recorded() {
        let none = VideoOptions {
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
        let off = RecorderOptions { screen: false, ..RecorderOptions::default() };
        assert!(!off.records_anything(&none, true, true));
        assert!(RecordArea::ALL.iter().all(|a| RecorderOptions { area: *a, ..RecorderOptions::default() }.records_anything(&none, true, true)));
        assert!(off.records_anything(&VideoOptions { camera: true, ..none.clone() }, false, true));
        assert!(off.records_anything(&VideoOptions { microphone: true, ..none.clone() }, false, false));
        // The computer's sound and the camera count only where they can be recorded.
        let sound = VideoOptions { system_sound: true, ..none.clone() };
        assert!(off.records_anything(&sound, true, false));
        assert!(!off.records_anything(&sound, false, true));
        assert!(!off.records_anything(&VideoOptions { camera: true, ..none }, true, false));
    }

    #[test]
    fn names_are_expanded_and_safe() {
        let at = Stamp { year: 2026, month: 10, day: 4, hour: 9, minute: 5, second: 7 };
        assert_eq!(expand_name("Capture {date} {time}", at, "", 1), "Capture 2026-10-04 09.05.07");
        assert_eq!(expand_name("{source} {n}", at, "C:\\Notes: <draft>?", 3), "C--Notes- -draft-- 3");
        assert_eq!(expand_name("  ...  ", at, "", 1), "Capture");
        assert_eq!(expand_name("{year}{month}{day}-{hour}{minute}{second}", at, "", 1), "20261004-090507");
    }

    #[test]
    fn formats_and_modes() {
        for f in ImageFormat::ALL {
            assert_eq!(ImageFormat::from_extension(f.extension()), Some(f));
        }
        assert_eq!(ImageFormat::from_extension(".JPEG"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_extension("TIFF"), Some(ImageFormat::Tiff));
        for m in CaptureMode::ALL {
            assert_eq!(CaptureMode::from_arg(m.arg()), Some(m));
        }
        assert_eq!(CaptureMode::from_arg("nope"), None);
    }

    #[test]
    fn editor_settings() {
        let mut e = EditorSettings::from_json("{}");
        assert_eq!(e.style(Kind::Arrow), Kind::Arrow.default_style());
        for i in 0..30 {
            e.remember(&format!("f{i}.png"));
        }
        e.remember("f25.png");
        assert_eq!(e.recent.len(), EditorSettings::MAX_RECENT);
        assert_eq!(e.recent.first().map(String::as_str), Some("f25.png"));
    }

    #[test]
    fn each_editors_last_file_is_kept_and_a_bad_one_is_let_go() {
        let e =
            EditorSettings { last_picture: Some("C:/Captures/a.png".into()), last_video: Some("C:/Captures/b.sgvideo".into()), ..Default::default() };
        let back = EditorSettings::from_json(&serde_json::to_string(&e).unwrap());
        assert_eq!(back.last_picture.as_deref(), Some("C:/Captures/a.png"));
        assert_eq!(back.last_video.as_deref(), Some("C:/Captures/b.sgvideo"));
        // None isn't written at all.
        assert!(!serde_json::to_string(&EditorSettings::default()).unwrap().contains("last"));
        // Junk: let go, the rest of the settings kept.
        let long = "x".repeat(EditorSettings::MAX_PATH + 1);
        for junk in ["5", "[1,2]", "{\"a\":1}", "\"\"", "\"  \"", "\"a\\u0000b\"", &format!("\"{long}\"")] {
            let e = EditorSettings::from_json(&format!("{{\"lastPicture\": {junk}, \"lastVideo\": {junk}, \"showTray\": true}}"));
            assert_eq!((e.last_picture, e.last_video), (None, None), "{}", junk.get(..20).unwrap_or(junk));
            assert!(e.show_tray, "the rest is kept");
        }
    }

    #[test]
    fn the_last_tool_is_remembered_and_a_bad_one_spoils_nothing() {
        assert_eq!(EditorSettings::from_json("{}").tool, None, "a file from before has none");
        let e =
            EditorSettings { tool: Some(Kind::Callout), stamp: Some(crate::object::StampKind::Cross), show_tray: true, ..EditorSettings::default() };
        assert_eq!(EditorSettings::from_json(&serde_json::to_string(&e).unwrap()), e);
        let e = EditorSettings::from_json(r#"{"tool":"teapot","stamp":7,"showTray":true}"#);
        assert_eq!((e.tool, e.stamp), (None, None));
        assert!(e.show_tray, "the rest is still read");
    }

    #[test]
    fn favourites_and_tool_options_are_kept_and_a_bad_one_spoils_nothing() {
        use crate::object::{ArrowHeads, CalloutForm, TailSpot};
        let fresh = EditorSettings::from_json("{}");
        assert!(fresh.favorites.is_empty() && fresh.side_width.is_none() && fresh.properties_share.is_none() && fresh.quick_theme.is_empty());
        // Panes sized by an older version (or a bad file) read as their usual size.
        let odd = EditorSettings::from_json(r#"{"hideProperties":true,"sideWidth":"wide","propertiesShare":0.4}"#);
        assert_eq!((odd.side_width, odd.properties_share), (None, Some(0.4)));
        assert_eq!(fresh.options(Kind::Arrow).heads, Some(ArrowHeads::End));
        assert_eq!(fresh.options(Kind::Callout).tail, Some(TailSpot::DownLeft));
        let look = crate::quick::presets(Kind::Callout, &crate::quick::theme("Bold", &[])).into_iter().nth(8).map(|p| p.look).unwrap();
        let mut e = EditorSettings { quick_theme: "Soft".into(), side_width: Some(320.0), ..EditorSettings::default() };
        assert!(e.toggle_favorite(&look));
        assert!(e.is_favorite(&look));
        e.options.insert(Kind::Callout, ShapeOptions { form: Some(CalloutForm::Arrow), ..ShapeOptions::default() });
        let back = EditorSettings::from_json(&serde_json::to_string(&e).unwrap());
        assert_eq!(back, e);
        assert_eq!(back.options(Kind::Callout).form, Some(CalloutForm::Arrow));
        assert_eq!(back.options(Kind::Callout).tail, Some(TailSpot::DownLeft), "the rest from the defaults");
        assert!(!e.toggle_favorite(&look) && e.favorites.is_empty(), "a second star takes it away");
        // One favourite that can't be read is let go; the others and the rest stay.
        let text = r##"{"favorites":[{"kind":"teapot"},{"kind":"arrow","style":{"stroke":"#00FF00"}},7],"showTray":true}"##;
        let e = EditorSettings::from_json(text);
        assert_eq!(e.favorites.len(), 1);
        assert!(e.show_tray);
        // Never more than the most kept.
        let mut e = EditorSettings::default();
        for i in 0..(crate::quick::MAX_FAVORITES + 5) {
            let look = crate::quick::QuickStyle::new(Kind::Pen, Style { width: i as f32, ..Style::default() }, ShapeOptions::default());
            e.toggle_favorite(&look);
        }
        assert_eq!(e.favorites.len(), crate::quick::MAX_FAVORITES);
        assert_eq!(e.favorites.last().map(|f| f.style.width), Some((crate::quick::MAX_FAVORITES + 4) as f32), "the newest kept");
    }

    #[test]
    fn the_fill_tool_keeps_its_colour_and_a_bad_one_spoils_nothing() {
        assert_eq!(EditorSettings::from_json("{}").fill, FillTool::default(), "a file from before has the default");
        let e = EditorSettings {
            fill: FillTool { color: crate::color::Color::YELLOW, tolerance: 90, ..FillTool::default() },
            ..EditorSettings::default()
        };
        assert_eq!(EditorSettings::from_json(&serde_json::to_string(&e).unwrap()), e);
        for bad in [
            r#"{"fill":{"color":"teapot","tolerance":9},"showTray":true}"#,
            r#"{"fill":{"tolerance":900},"showTray":true}"#,
            r#"{"fill":3,"showTray":true}"#,
        ] {
            let e = EditorSettings::from_json(bad);
            assert_eq!(e.fill, FillTool::default(), "{bad}");
            assert!(e.show_tray, "the rest is still read: {bad}");
        }
        // Its gradient is kept too.
        let g = crate::object::Gradient { kind: crate::object::GradientKind::Radial, to: crate::color::Color::BLACK, angle: 90.0 };
        let e = EditorSettings { fill: FillTool { gradient: g, ..FillTool::default() }, ..EditorSettings::default() };
        assert_eq!(EditorSettings::from_json(&serde_json::to_string(&e).unwrap()).fill.gradient, g);
    }

    /// Themes of your own are kept by name and put in use; a built-in name, an empty one or one
    /// too many isn't; one of the same name is replaced; one that can't be read is let go alone.
    #[test]
    fn own_themes_are_kept_by_name() {
        use crate::color::Color;
        let mut e = EditorSettings::default();
        let colours = [Color::RED, Color::BLACK, Color::WHITE, Color::YELLOW];
        assert_eq!(e.keep_theme("  Brand ", colours), Ok("Brand".to_string()));
        assert_eq!((e.quick_theme.as_str(), e.quick_theme().name.as_ref()), ("Brand", "Brand"));
        assert!(e.keep_theme("mono", colours).is_err(), "a built-in name");
        assert!(e.keep_theme(" ", colours).is_err());
        let other = [Color::BLACK; 4];
        assert!(e.keep_theme("BRAND", other).is_ok());
        assert_eq!((e.own_themes.len(), e.own_themes.first().map(|t| t.colors)), (1, Some(other)), "replaced");
        for i in 1..crate::quick::MAX_OWN_THEMES {
            assert!(e.keep_theme(&format!("Theme {i}"), colours).is_ok());
        }
        assert!(e.keep_theme("One more", colours).is_err(), "too many");
        let back = EditorSettings::from_json(&serde_json::to_string(&e).unwrap());
        assert_eq!(back.own_themes, e.own_themes);
        e.forget_theme(&e.quick_theme.clone());
        assert_eq!((e.own_themes.len(), e.quick_theme().name.as_ref()), (crate::quick::MAX_OWN_THEMES - 1, "Bold"));
        let text = r##"{"ownThemes":[{"name":"Ok","colors":["#FF0000","#00FF00","#0000FF","#FFFFFF"]},{"name":"Bad","colors":["#FF0000"]},{"name":"Vivid","colors":["#FF0000","#00FF00","#0000FF","#FFFFFF"]},{"name":"ok","colors":["#FF0000","#00FF00","#0000FF","#FFFFFF"]},4],"showTray":true}"##;
        let e = EditorSettings::from_json(text);
        assert_eq!(e.own_themes.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Ok"], "short, built-in and twice-named ones let go");
        assert!(e.show_tray);
        assert!(!serde_json::to_string(&EditorSettings::default()).unwrap().contains("ownThemes"));
    }

    /// Effect presets of your own are kept by name; a ready-made name or one without an effect
    /// isn't; one that can't be read is let go alone.
    #[test]
    fn effect_presets_are_kept_by_name() {
        use crate::presets::EffectStep;
        let border = || vec![EffectStep { effect: "effect.border".into(), params: serde_json::json!({"width": 3}) }];
        let mut e = EditorSettings::default();
        assert_eq!(e.keep_preset(" Mine ", border()), Ok("Mine".to_string()));
        assert!(e.keep_preset("Soft shadow", border()).is_err(), "a ready-made name");
        assert!(e.keep_preset("Bad", vec![EffectStep { effect: "image.crop".into(), params: serde_json::json!({}) }]).is_err());
        assert!(e.keep_preset("MINE", border()).is_ok());
        assert_eq!(e.effect_presets.len(), 1, "replaced");
        let back = EditorSettings::from_json(&serde_json::to_string(&e).unwrap());
        assert_eq!(back.effect_presets, e.effect_presets);
        e.forget_preset("mine");
        assert!(e.effect_presets.is_empty());
        let text = r#"{"effectPresets":[{"name":"Ok","steps":[{"effect":"effect.invert"}]},{"name":"No steps","steps":[]},{"name":"Old Photo","steps":[{"effect":"effect.invert"}]},5],"showTray":true}"#;
        let e = EditorSettings::from_json(text);
        assert_eq!(e.effect_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Ok"]);
        assert!(e.show_tray);
    }

    /// Words added to the dictionary are single words, each once whatever its case; spelling is
    /// checked unless turned off; what can't be read is let go alone.
    #[test]
    fn own_words_are_single_words_kept_once() {
        let mut e = EditorSettings::default();
        assert!(!e.no_spell_check, "spelling is checked at first");
        assert!(e.add_word(" ScreenGrabCraft "));
        assert!(!e.add_word("screengrabcraft"), "once, whatever its case");
        for bad in ["", "  ", "two words", "1234", "tab\there", &"x".repeat(49)] {
            assert!(!e.add_word(bad), "{bad:?}");
        }
        assert_eq!(e.own_words, ["ScreenGrabCraft"]);
        e.no_spell_check = true;
        let back = EditorSettings::from_json(&serde_json::to_string(&e).unwrap());
        assert_eq!((back.own_words.clone(), back.no_spell_check), (e.own_words.clone(), true));
        let e = EditorSettings::from_json(r#"{"ownWords":["Ok",5,"ok","no way",null,"Fine"],"noSpellCheck":"yes","showTray":true}"#);
        assert_eq!(e.own_words, ["Ok", "Fine"]);
        assert!(!e.no_spell_check && e.show_tray);
        let mut full = EditorSettings { own_words: (0..EditorSettings::MAX_OWN_WORDS + 5).map(|i| format!("w{i}x")).collect(), ..Default::default() };
        full = full.clamped();
        assert_eq!(full.own_words.len(), EditorSettings::MAX_OWN_WORDS);
        assert!(!full.add_word("another"), "no more than are kept");
    }
}

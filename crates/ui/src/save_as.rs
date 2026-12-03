//! Save As, in both editors: one save dialog whose file types are pictures and videos (and in the
//! Image Editor its project too), what's saved going by the type of the name chosen. The dialog
//! is the system's, which says which type was chosen only by the name's extension, so each type
//! has an extension of its own here: an animated PNG is `.apng` (`.png` is the picture), and in
//! the Image Editor `.gif` is the GIF picture (a picture's animated GIF is chosen in the window
//! that follows).
//!
//! In the Image Editor a video type opens Save as a Video: what it's made as and how long the
//! picture is shown, then the host makes it on a thread of its own ([`Services::export_picture_video`]).
//! In a browser there are no video types.
//!
//! [`Services::export_picture_video`]: crate::services::Services::export_picture_video

use egui::RichText;
use screengrabcraft_model::{ImageFormat, PROJECT_EXT};

use crate::editor::{Editor, file_name};
use crate::services::{Filter, PictureVideoJob, VideoExport, VideoFormat};
use crate::theme::Tokens;
use crate::widgets::{self, FooterButton, Role};

/// What a name chosen in Save As's dialog is saved as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    Project,
    Picture(ImageFormat),
    Video(VideoFormat),
}

/// What the Video Editor saves its frame at the playhead as.
pub const FRAME_PICTURES: [ImageFormat; 5] = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp, ImageFormat::Bmp, ImageFormat::Tiff];

/// A picture format's extensions, the one a name is given first.
pub fn picture_extensions(format: ImageFormat) -> &'static [&'static str] {
    match format {
        ImageFormat::Png => &["png"],
        ImageFormat::Jpeg => &["jpg", "jpeg"],
        ImageFormat::Webp => &["webp"],
        ImageFormat::Bmp => &["bmp"],
        ImageFormat::Gif => &["gif"],
        ImageFormat::Pdf => &["pdf"],
        ImageFormat::Tiff => &["tif", "tiff"],
    }
}

/// A video's extension from Save As (an animated PNG's is `.apng`, so `.png` stays a picture).
pub fn video_extension(format: VideoFormat) -> &'static str {
    match format {
        VideoFormat::Apng => "apng",
        f => f.extension(),
    }
}

/// Its file type in Save As's dialog.
pub fn filter_of(kind: SaveKind) -> Filter {
    match kind {
        SaveKind::Project => ("ScreenGrabCraft project", &[PROJECT_EXT]),
        SaveKind::Picture(f) => (picture_name(f), picture_extensions(f)),
        SaveKind::Video(VideoFormat::Apng) => ("Animated PNG", &["apng"]),
        SaveKind::Video(VideoFormat::Mov) => ("See-through video (MOV)", &["mov"]),
        SaveKind::Video(f) => f.filter(),
    }
}

fn picture_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG picture",
        ImageFormat::Jpeg => "JPEG picture",
        ImageFormat::Webp => "WebP picture (lossless)",
        ImageFormat::Bmp => "BMP picture",
        ImageFormat::Gif => "GIF picture",
        ImageFormat::Pdf => "PDF document",
        ImageFormat::Tiff => "TIFF picture",
    }
}

/// The dialog's file types for `kinds`, in their order, each once.
pub fn filters(kinds: &[SaveKind]) -> Vec<Filter> {
    let mut out: Vec<Filter> = Vec::with_capacity(kinds.len());
    for k in kinds {
        let f = filter_of(*k);
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// A name's extension, in small letters.
fn extension(path: &str) -> Option<String> {
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// What a name chosen saves as, among `kinds`, by its extension (the first kind with it).
pub fn kind_of(path: &str, kinds: &[SaveKind]) -> Option<SaveKind> {
    let ext = extension(path)?;
    kinds.iter().copied().find(|k| filter_of(*k).1.contains(&ext.as_str()))
}

/// `path` with the extension of `kind` if it hasn't one of its own.
pub fn named_as(path: &str, kind: SaveKind) -> String {
    let (_, exts) = filter_of(kind);
    match extension(path) {
        Some(e) if exts.contains(&e.as_str()) => path.to_string(),
        _ => format!("{path}.{}", exts.first().copied().unwrap_or("png")),
    }
}

/// The Image Editor's Save As types: its project, every picture, and the videos a picture is made
/// into here (none in a browser). A picture's animated GIF isn't one of them: `.gif` is the
/// picture (Save as a Video makes one).
pub fn image_kinds(videos: &[VideoFormat]) -> Vec<SaveKind> {
    let mut kinds = vec![SaveKind::Project];
    kinds.extend(ImageFormat::ALL.iter().map(|f| SaveKind::Picture(*f)));
    kinds.extend(videos.iter().copied().filter(|f| *f != VideoFormat::Gif).map(SaveKind::Video));
    kinds
}

/// The Video Editor's Save As types: `first` first (what the dialog names the file as), the other
/// videos and sound made here (one MP4: `first`'s, else the first), then the frame as a picture.
pub fn video_kinds(formats: &[VideoFormat], first: Option<VideoFormat>) -> Vec<SaveKind> {
    let is_mp4 = |f: &VideoFormat| matches!(f, VideoFormat::Mp4 | VideoFormat::Mp4Av1);
    let first = first.filter(|f| formats.contains(f)).or_else(|| formats.first().copied());
    let mp4 = first.filter(is_mp4).or_else(|| formats.iter().copied().find(is_mp4));
    let mut kinds: Vec<SaveKind> = first.into_iter().map(SaveKind::Video).collect();
    for f in formats {
        if Some(*f) != first && (!is_mp4(f) || Some(*f) == mp4) {
            kinds.push(SaveKind::Video(*f));
        }
    }
    kinds.extend(FRAME_PICTURES.iter().map(|f| SaveKind::Picture(*f)));
    kinds
}

// ---- the Image Editor's Save as a Video ----

/// The shortest and longest a picture's video is (seconds).
pub const STILL_SECONDS: std::ops::RangeInclusive<u32> = 1..=60;
/// How long a picture's video is unless the owner says.
pub const DEFAULT_STILL_SECONDS: u32 = 5;

/// What Save as a Video is set to.
#[derive(Clone, Debug, PartialEq)]
pub struct StillChoice {
    pub path: String,
    pub format: VideoFormat,
    pub seconds: u32,
    /// What a picture is made into here.
    pub formats: Vec<VideoFormat>,
}

/// Save as a Video's windows, one at a time.
pub enum StillStep {
    Choose(StillChoice),
    /// Being made, into `path`.
    Making {
        job: VideoExport,
        path: String,
    },
}

/// Words for a picture's video.
fn still_label(format: VideoFormat) -> &'static str {
    match format {
        VideoFormat::Mp4 => "MP4 video (plays everywhere)",
        VideoFormat::Mp4Av1 => "MP4 video (AV1, newer players)",
        VideoFormat::Gif => "Animated GIF",
        VideoFormat::Apng => "Animated PNG (full colour, see-through kept)",
        f => f.label(),
    }
}

/// The save dialog answered with a video's name: Save as a Video opens, set to make that.
pub fn choose_still(ed: &mut Editor, path: &str, format: VideoFormat) {
    let formats = ed.services.picture_video_formats();
    if !formats.contains(&format) {
        return;
    }
    let path = named_as(path, SaveKind::Video(format));
    let seconds = ed.still_seconds.clamp(*STILL_SECONDS.start(), *STILL_SECONDS.end());
    ed.still = Some(StillStep::Choose(StillChoice { path, format, seconds, formats }));
}

/// Starts making the picture's video as chosen.
fn start(ed: &mut Editor, ctx: &egui::Context, c: &StillChoice) {
    ed.still_seconds = c.seconds;
    let Some(picture) = ed.flattened() else {
        ed.still = None;
        ed.error(ctx, "There's no picture to make a video of");
        return;
    };
    let job = PictureVideoJob { picture, format: c.format, length_ms: c.seconds.saturating_mul(1000), out: c.path.clone() };
    match ed.services.export_picture_video(job) {
        Ok(job) => ed.still = Some(StillStep::Making { job, path: c.path.clone() }),
        Err(e) => {
            ed.still = None;
            ed.error(ctx, format!("The video could not be made: {e}"));
        }
    }
}

/// Whether the video being made is done.
fn poll(ed: &mut Editor, ctx: &egui::Context) {
    let Some(StillStep::Making { job, .. }) = &ed.still else { return };
    let done = job.done.lock().ok().and_then(|mut d| d.take());
    let cancelled = job.cancel.load(std::sync::atomic::Ordering::SeqCst);
    match done {
        Some(Ok(path)) => {
            ed.still = None;
            ed.toast(ctx, format!("Saved {}", file_name(&path)));
        }
        Some(Err(e)) => {
            ed.still = None;
            if cancelled {
                ed.toast(ctx, "Cancelled: nothing was saved");
            } else {
                ed.error(ctx, format!("The video could not be made: {e}"));
            }
        }
        None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
    }
}

/// Save as a Video's window, over the editor (which waits meanwhile).
pub fn show(ed: &mut Editor, ctx: &egui::Context) {
    poll(ed, ctx);
    let Some(step) = ed.still.take() else { return };
    let frame = widgets::window_frame(&ctx.global_style());
    let modal = |id: &str| egui::Modal::new(egui::Id::new(id)).frame(frame);
    ed.still = match step {
        StillStep::Choose(mut c) => {
            let mut answer = None;
            modal("save-as-video").show(ctx, |ui| {
                ui.set_width(440.0);
                let closed = widgets::title_bar(ui, "Save as a Video");
                widgets::content(ui, |ui| choose(ui, &mut c));
                let buttons = [FooterButton::primary("Save"), FooterButton::cancel("Cancel")];
                answer = widgets::dialog_footer(ui, &buttons).and_then(|i| buttons.get(i)).map(|b| b.role);
                if closed {
                    answer = Some(Role::Cancel);
                }
            });
            match answer {
                Some(Role::Default) => {
                    start(ed, ctx, &c);
                    return;
                }
                Some(_) => None,
                None => Some(StillStep::Choose(c)),
            }
        }
        StillStep::Making { job, path } => {
            let stopping = job.cancel.load(std::sync::atomic::Ordering::SeqCst);
            let mut stop = false;
            modal("making-still-video").show(ctx, |ui| {
                ui.set_width(440.0);
                stop |= widgets::title_bar(ui, "Saving as a Video");
                widgets::content(ui, |ui| {
                    let t = Tokens::get(ui.ctx());
                    let done = job.progress.load(std::sync::atomic::Ordering::SeqCst).min(1000);
                    // How far along in the words, not on the bar: at the start the bar's filled
                    // part is too small to hold them.
                    let what = if stopping { "Stopping…".to_string() } else { format!("Making “{}”… {}%", file_name(&path), done / 10) };
                    ui.add(widgets::wrapped(&what, egui::FontId::proportional(14.0), t.text, 2));
                    ui.add_space(10.0);
                    ui.add(egui::ProgressBar::new(done as f32 / 1000.0).animate(!stopping));
                });
                let buttons = [FooterButton::cancel("Cancel").enabled(!stopping)];
                stop |= widgets::dialog_footer(ui, &buttons).is_some();
            });
            if stop {
                job.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            Some(StillStep::Making { job, path })
        }
    };
}

/// Save as a Video's settings: the name, what it's made as, how long.
fn choose(ui: &mut egui::Ui, c: &mut StillChoice) {
    let t = Tokens::get(ui.ctx());
    let heading = |ui: &mut egui::Ui, s: &str| {
        ui.label(RichText::new(s).strong().color(t.text));
    };
    heading(ui, "Save as");
    ui.add(widgets::wrapped(&file_name(&c.path), egui::FontId::proportional(14.0), t.text, 2));
    let folder = std::path::Path::new(&c.path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    ui.add(widgets::wrapped(&format!("in {folder}"), egui::FontId::proportional(12.0), t.muted, 2));
    ui.add_space(12.0);

    heading(ui, "Format");
    let before = c.format;
    egui::ComboBox::from_id_salt("still-format").width(ui.available_width()).selected_text(still_label(c.format)).show_ui(ui, |ui| {
        for f in c.formats.clone() {
            ui.selectable_value(&mut c.format, f, still_label(f));
        }
    });
    if c.format != before {
        // The name follows the kind of file.
        c.path = std::path::Path::new(&c.path).with_extension(video_extension(c.format)).to_string_lossy().to_string();
    }
    ui.add_space(12.0);

    heading(ui, "How long");
    ui.horizontal(|ui| {
        ui.add(egui::Slider::new(&mut c.seconds, STILL_SECONDS).suffix(" s").text("seconds the picture is shown"));
    });
    ui.add(widgets::wrapped("The picture as it is, annotations drawn, shown for that long. No sound.", egui::FontId::proportional(12.0), t.muted, 3));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_saves_as_the_type_its_extension_says() {
        let image = image_kinds(&[VideoFormat::Mp4, VideoFormat::Gif, VideoFormat::Apng]);
        assert_eq!(kind_of("C:/a/b.sgcraft", &image), Some(SaveKind::Project));
        assert_eq!(kind_of("C:/a/b.PNG", &image), Some(SaveKind::Picture(ImageFormat::Png)));
        assert_eq!(kind_of("C:/a/b.jpeg", &image), Some(SaveKind::Picture(ImageFormat::Jpeg)));
        assert_eq!(kind_of("C:/a/b.gif", &image), Some(SaveKind::Picture(ImageFormat::Gif)), "the GIF picture");
        assert_eq!(kind_of("C:/a/b.mp4", &image), Some(SaveKind::Video(VideoFormat::Mp4)));
        assert_eq!(kind_of("C:/a/b.apng", &image), Some(SaveKind::Video(VideoFormat::Apng)));
        assert_eq!(kind_of("C:/a/b", &image), None);
        assert_eq!(kind_of("C:/a/b.txt", &image), None);
        // In a browser there are no video types.
        assert_eq!(kind_of("C:/a/b.mp4", &image_kinds(&[])), None);
        assert!(filters(&image_kinds(&[])).iter().all(|f| !f.1.contains(&"mp4")));

        let all = [VideoFormat::Mp4, VideoFormat::Mp4Av1, VideoFormat::Gif, VideoFormat::Apng, VideoFormat::Mov, VideoFormat::Wav];
        let video = video_kinds(&all, Some(VideoFormat::Gif));
        assert_eq!(video.first(), Some(&SaveKind::Video(VideoFormat::Gif)), "the last export's first");
        assert_eq!(kind_of("D:/v/clip.mp4", &video), Some(SaveKind::Video(VideoFormat::Mp4)));
        assert_eq!(kind_of("D:/v/clip.png", &video), Some(SaveKind::Picture(ImageFormat::Png)), "the frame");
        assert_eq!(kind_of("D:/v/clip.apng", &video), Some(SaveKind::Video(VideoFormat::Apng)));
        assert_eq!(kind_of("D:/v/clip.tif", &video), Some(SaveKind::Picture(ImageFormat::Tiff)));
        let av1 = video_kinds(&all, Some(VideoFormat::Mp4Av1));
        assert_eq!(kind_of("D:/v/clip.mp4", &av1), Some(SaveKind::Video(VideoFormat::Mp4Av1)), "the MP4 last made");
        let f = filters(&video);
        assert_eq!(f.iter().filter(|f| f.1.contains(&"mp4")).count(), 1, "one MP4 type");
        assert!(f.iter().all(|f| !f.0.is_empty() && !f.1.is_empty()));
    }

    #[test]
    fn a_name_without_its_extension_gets_it() {
        assert_eq!(named_as("C:/a/clip", SaveKind::Video(VideoFormat::Apng)), "C:/a/clip.apng");
        assert_eq!(named_as("C:/a/clip.apng", SaveKind::Video(VideoFormat::Apng)), "C:/a/clip.apng");
        assert_eq!(named_as("C:/a/clip.JPEG", SaveKind::Picture(ImageFormat::Jpeg)), "C:/a/clip.JPEG");
        assert_eq!(named_as("C:/a/clip.v1", SaveKind::Video(VideoFormat::Mp4)), "C:/a/clip.v1.mp4");
    }
}

//! The desktop's answers to what the editor asks for: native file dialogs (on a worker thread,
//! so the window keeps drawing), files, saving as the owner works (on a thread of its own), the
//! Recycle Bin, the clipboard, the captures folder and its thumbnails, the capture service.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use screengrabcraft_desktop::{clipboard, launch, paths, store};
use screengrabcraft_media::captions::Captions;
use screengrabcraft_media::layer_draw::MediaStore;
use screengrabcraft_media::media_store::MediaJob;
use screengrabcraft_media::recording::{self, FileSource, Recording, Source};
use screengrabcraft_media::timeline::Timeline;
use screengrabcraft_model::{CaptureMode, EditorSettings, ImageFormat, PROJECT_EXT, Raster, Stamp};
use screengrabcraft_render::matte::Matting;
use screengrabcraft_ui::services::{
    DialogResult, Filter, Kept, NarrationTake, OpenedFile, PictureVideoJob, ReadText, RecentItem, SaveJob, Saved, Services, SoundOut, TextLine,
    VideoExport, VideoFormat, VideoJob,
};

/// Files larger than this are not opened.
const MAX_OPEN: u64 = 512 * 1024 * 1024;
const THUMB: u32 = 200;
/// The pictures the video editor brings in (Import Media).
const PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "webp"];
/// The pictures the picture editor opens and lists in its strip: those, and TIFF.
const STILLS: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff"];
/// Videos in the strip too: recordings to edit, and MP4s that play in the system's player.
const VIDEOS: &[&str] = &[REC, "mp4"];
/// The extension of a video recording.
const REC: &str = screengrabcraft_media::recording::EXT;

/// A recording or an MP4 (by its name).
fn is_video(path: &str) -> bool {
    Path::new(path).extension().and_then(|x| x.to_str()).is_some_and(|x| VIDEOS.contains(&x.to_ascii_lowercase().as_str()))
}

/// Thumbnails by path: the time of the picture each is of, and the thumbnail once it's made.
type Thumbs = Arc<Mutex<HashMap<String, (u64, Option<Raster>)>>>;

pub struct DesktopServices {
    ctx: egui::Context,
    tx: Sender<DialogResult>,
    rx: Receiver<DialogResult>,
    thumbs: Thumbs,
    thumb_tx: Sender<(String, u64)>,
    /// The thread that writes saves, and its answers; none if it couldn't start (saves are
    /// then written at once).
    save_tx: Option<Sender<SaveJob>>,
    saved_rx: Receiver<Saved>,
    /// Remove Background's model, looked for once.
    model: OnceLock<Result<Arc<dyn Matting>, String>>,
    /// Whether the system can read text off a picture (Grab Text), or why not, asked once.
    text_ready: OnceLock<Result<(), String>>,
    /// This window is the video editor (else the picture editor).
    video: bool,
    /// The editor's settings, shared with the other editor's window.
    settings_file: Arc<store::SharedEditorSettings>,
}

impl DesktopServices {
    pub fn new(ctx: egui::Context, video: bool, settings_file: Arc<store::SharedEditorSettings>) -> DesktopServices {
        let (tx, rx) = channel();
        let thumbs: Thumbs = Arc::new(Mutex::new(HashMap::new()));
        let (thumb_tx, thumb_rx) = channel::<(String, u64)>();
        let (store_, wake) = (thumbs.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("thumbnails".into()).spawn(move || {
            for (path, modified) in thumb_rx {
                let small = if is_video(&path) {
                    crate::video::thumbnail(Path::new(&path)).and_then(|r| shrink(&r))
                } else {
                    std::fs::read(&path).ok().and_then(|b| screengrabcraft_render::decode(&b).ok()).and_then(|r| shrink(&r))
                };
                let mut map = store_.lock().unwrap_or_else(PoisonError::into_inner);
                // Only if no newer picture has been asked for meanwhile.
                if map.get(&path).is_none_or(|(m, _)| *m == modified) {
                    map.insert(path, (modified, small));
                }
                drop(map);
                wake.request_repaint();
            }
        });
        if let Err(e) = spawned {
            log::warn!("no thumbnail worker: {e}");
        }
        let (save_tx, save_rx) = channel::<SaveJob>();
        let (saved_tx, saved_rx) = channel::<Saved>();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new().name("autosave".into()).spawn(move || {
            for job in save_rx {
                let _ = saved_tx.send(write_save(&job));
                wake.request_repaint();
            }
        });
        let save_tx = match spawned {
            Ok(_) => Some(save_tx),
            Err(e) => {
                log::warn!("no autosave worker, saves are written as they come: {e}");
                None
            }
        };
        DesktopServices {
            ctx,
            tx,
            rx,
            thumbs,
            thumb_tx,
            save_tx,
            saved_rx,
            model: OnceLock::new(),
            text_ready: OnceLock::new(),
            video,
            settings_file,
        }
    }
}

/// Writes a save. Whatever happens in drawing or encoding, an answer comes back: the editor
/// waits for it before it closes.
/// The pictures and videos in these folders (not their folders), newest first, as many as the
/// strip shows. A folder that isn't there, or a file that can't be looked at, is left out.
fn captures_in(dirs: &[PathBuf]) -> Vec<RecentItem> {
    let mut items: Vec<RecentItem> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| {
            e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| {
                let x = x.to_ascii_lowercase();
                STILLS.contains(&x.as_str()) || VIDEOS.contains(&x.as_str())
            })
        })
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            let modified = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
            let path: PathBuf = e.path();
            Some(RecentItem {
                name: e.file_name().to_string_lossy().to_string(),
                path: path.to_string_lossy().to_string(),
                modified,
                ..RecentItem::default()
            })
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.modified));
    items.truncate(screengrabcraft_ui::strip::MAX_SHOWN);
    items
}

fn write_save(job: &SaveJob) -> Saved {
    let write = |path: &str, bytes: &[u8]| store::write_atomic(Path::new(path), bytes).map_err(|e| e.to_string());
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run(&write))) {
        Ok(saved) => {
            if let Err(e) = &saved.result {
                log::warn!("saving failed: {e}");
            }
            saved
        }
        Err(_) => {
            log::error!("saving failed unexpectedly");
            Saved { id: job.id, result: Err("something went wrong while saving".to_string()) }
        }
    }
}

/// `dir/name.ext`, or `dir/name (2).ext` and on if that is taken.
fn free_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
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

/// Moves a file to the Recycle Bin (the Trash). On a thread of its own: the system's bin wants
/// a fresh thread to work on, and nothing that goes wrong there reaches the window.
fn to_trash(path: PathBuf) -> Result<(), String> {
    let worker = std::thread::Builder::new().name("trash".into()).spawn(move || {
        #[allow(unused_mut)]
        let mut bin = trash::TrashContext::default();
        // The Finder way asks for permission to control the Finder; the file manager's doesn't.
        #[cfg(target_os = "macos")]
        {
            use trash::macos::{DeleteMethod, TrashContextExtMacos};
            bin.set_delete_method(DeleteMethod::NsFileManager);
        }
        bin.delete(&path).map_err(|e| e.to_string())
    });
    match worker {
        Ok(handle) => handle.join().unwrap_or_else(|_| Err("the Recycle Bin could not be reached".to_string())),
        Err(e) => Err(e.to_string()),
    }
}

fn shrink(r: &Raster) -> Option<Raster> {
    let f = (THUMB as f32 / r.width() as f32).min(THUMB as f32 / r.height() as f32).min(1.0);
    let (w, h) = (((r.width() as f32 * f).round() as u32).max(1), ((r.height() as f32 * f).round() as u32).max(1));
    screengrabcraft_render::effects::resize(r, w, h).ok()
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_OPEN {
        return Err("the file is too large".to_string());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

impl Services for DesktopServices {
    fn copy_image(&self, picture: &Raster) -> Result<(), String> {
        clipboard::copy_image(picture)
    }

    fn paste_image(&self) -> Option<Raster> {
        clipboard::paste_image()
    }

    fn request_open(&self) {
        let (tx, ctx, video) = (self.tx.clone(), self.ctx.clone(), self.video);
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("open-dialog".into()).spawn(move || {
            // The video editor's own kind first; either opens the other's (handed to its window).
            let dialog = if video {
                rfd::AsyncFileDialog::new()
                    .set_title("Open a Recording")
                    .set_directory(&start)
                    .add_filter("Video recording", &[REC])
                    .add_filter("Pictures, projects and recordings", &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", PROJECT_EXT, REC])
            } else {
                rfd::AsyncFileDialog::new()
                    .set_title("Open")
                    .set_directory(&start)
                    .add_filter("Pictures, projects and recordings", &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", PROJECT_EXT, REC])
                    .add_filter("ScreenGrabCraft project", &[PROJECT_EXT])
                    .add_filter("Video recording", &[REC])
            };
            let picked = pollster::block_on(dialog.add_filter("All files", &["*"]).pick_file());
            let answer = match picked {
                Some(f) => {
                    let path = f.path().to_path_buf();
                    // A recording is read where it is (they can be large).
                    let read = if is_video(&path.to_string_lossy()) { Ok(Vec::new()) } else { read_limited(&path) };
                    match read {
                        Ok(bytes) => {
                            DialogResult::Opened(vec![OpenedFile { name: f.file_name(), path: Some(path.to_string_lossy().to_string()), bytes }])
                        }
                        Err(e) => {
                            log::warn!("{}: {e}", path.display());
                            DialogResult::Cancelled
                        }
                    }
                }
                None => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn request_save(&self, suggested_name: &str, filters: &[Filter]) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let name = suggested_name.to_string();
        let filters: Vec<(String, Vec<String>)> =
            filters.iter().map(|(n, e)| ((*n).to_string(), e.iter().map(|x| (*x).to_string()).collect())).collect();
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("save-dialog".into()).spawn(move || {
            let mut d = rfd::AsyncFileDialog::new().set_title("Save").set_file_name(&name).set_directory(&start);
            for (n, exts) in &filters {
                d = d.add_filter(n, exts);
            }
            let answer = match pollster::block_on(d.save_file()) {
                Some(f) => DialogResult::SaveTo(f.path().to_string_lossy().to_string()),
                None => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn poll_dialog(&self) -> Option<DialogResult> {
        self.rx.try_recv().ok()
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        read_limited(Path::new(path))
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        store::write_atomic(Path::new(path), bytes).map_err(|e| e.to_string())
    }

    fn start_save(&self, job: SaveJob) -> Option<Saved> {
        match &self.save_tx {
            Some(tx) => match tx.send(job) {
                Ok(()) => None,
                Err(back) => Some(write_save(&back.0)),
            },
            None => Some(write_save(&job)),
        }
    }

    fn poll_saved(&self) -> Option<Saved> {
        self.saved_rx.try_recv().ok()
    }

    fn new_picture_path(&self, source: &str) -> Result<String, String> {
        let s = store::load_settings();
        let dir = paths::captures_dir(&s);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = screengrabcraft_model::settings::expand_name(&s.file_name, screengrabcraft_desktop::time::now(), source, 1);
        // The editor writes pictures, not recordings or documents.
        let format = match s.format {
            ImageFormat::Gif | ImageFormat::Pdf => ImageFormat::Png,
            f => f,
        };
        Ok(free_path(&dir, &name, format.extension()).to_string_lossy().to_string())
    }

    fn new_recording_path(&self, source: &str) -> Result<String, String> {
        let s = store::load_settings();
        let dir = paths::captures_dir(&s);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = screengrabcraft_model::settings::expand_name(&s.file_name, screengrabcraft_desktop::time::now(), source, 1);
        Ok(free_path(&dir, &name, REC).to_string_lossy().to_string())
    }

    fn trash(&self, path: &str) -> Result<(), String> {
        let p = PathBuf::from(path);
        if std::fs::symlink_metadata(&p).is_err() {
            return Ok(());
        }
        to_trash(p)?;
        log::info!("moved {} to the bin", Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        Ok(())
    }

    fn recent(&self) -> Vec<RecentItem> {
        let mut items = captures_in(&paths::capture_folders(&store::load_settings()));
        // The local day and time of those kept (All captures groups them by day).
        for i in &mut items {
            (i.day, i.time) = screengrabcraft_desktop::time::local_day_time(i.modified);
        }
        items
    }

    fn request_pictures(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("pictures-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new().set_title("Pictures to Change").set_directory(&start).add_filter("Pictures", STILLS).pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => DialogResult::Pictures(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect()),
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn file_exists(&self, path: &str) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn print(&self, picture: &Raster, name: &str) -> Result<(), String> {
        screengrabcraft_desktop::print::print(picture, name)
    }

    fn can_print(&self) -> Result<(), String> {
        screengrabcraft_desktop::print::available()
    }

    fn can_open_with(&self) -> Result<(), String> {
        screengrabcraft_desktop::open_with::available()
    }

    fn open_picture_with(&self, picture: &Raster, name: &str) -> Result<(), String> {
        screengrabcraft_desktop::open_with::open_picture_with(picture, name)
    }

    fn open_file_with(&self, path: &str) -> Result<(), String> {
        screengrabcraft_desktop::open_with::open_with(std::path::Path::new(path))
    }

    fn library(&self, paths: &[String]) -> screengrabcraft_model::Library {
        screengrabcraft_desktop::library::for_paths(paths)
    }

    fn run_library(&self, id: &str, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        screengrabcraft_desktop::library::run(id, params)
    }

    fn today(&self) -> String {
        screengrabcraft_desktop::time::today()
    }

    fn thumbnail(&self, path: &str, modified: u64) -> Option<Raster> {
        let mut map = self.thumbs.lock().unwrap_or_else(PoisonError::into_inner);
        match map.get(path) {
            Some((m, t)) if *m == modified => t.clone(),
            _ => {
                map.insert(path.to_string(), (modified, None));
                let _ = self.thumb_tx.send((path.to_string(), modified));
                None
            }
        }
    }

    fn open_folder(&self, path: Option<&str>) {
        let target = match path {
            Some(p) => PathBuf::from(p),
            None => {
                let d = paths::captures_dir(&store::load_settings());
                let _ = std::fs::create_dir_all(&d);
                d
            }
        };
        if let Err(e) = launch::reveal(&target) {
            log::warn!("showing {}: {e}", target.display());
        }
    }

    fn can_capture(&self) -> bool {
        true
    }

    fn new_capture(&self, mode: CaptureMode) -> Result<(), String> {
        // The service takes this window out of the picture first, as for any capture.
        launch::ask_service(&["--capture".to_string(), mode.arg().to_string()])
    }

    fn save_settings(&self, settings: &EditorSettings) {
        self.settings_file.save(settings);
    }

    fn can_keep(&self) -> bool {
        !paths::no_prefs()
    }

    fn kept(&self, kind: Kept) -> Vec<(String, Vec<u8>)> {
        store::kept(kind.folder())
    }

    fn keep(&self, kind: Kept, name: &str, bytes: &[u8]) -> Result<(), String> {
        store::keep(kind.folder(), name, bytes)
    }

    fn forget(&self, kind: Kept, name: &str) -> Result<(), String> {
        store::forget(kind.folder(), name)
    }

    fn open_in_other_editor(&self, path: &str, video: bool) -> bool {
        let args = [path.to_string()];
        let opened = if video { launch::open_video_editor(&args) } else { launch::open_editor(&args) };
        match opened {
            Ok(()) => true,
            Err(e) => {
                log::warn!("handing {path} to the other editor: {e}");
                false
            }
        }
    }

    fn now(&self) -> Stamp {
        screengrabcraft_desktop::time::now()
    }

    fn open_url(&self, url: &str) {
        let _ = launch::open_url(url);
    }

    fn open_recording(&self, path: &str) -> Result<Box<dyn Source>, String> {
        Ok(Box::new(FileSource::open(Path::new(path)).map_err(|e| e.to_string())?))
    }

    fn append_file(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(path).map_err(|e| e.to_string())?;
        f.write_all(bytes).and_then(|()| f.sync_data()).map_err(|e| e.to_string())
    }

    fn video_formats(&self) -> Vec<VideoFormat> {
        crate::video::formats()
    }

    fn export_video(&self, job: VideoJob) -> Result<VideoExport, String> {
        crate::video::export(job, self.ctx.clone())
    }

    fn picture_video_formats(&self) -> Vec<VideoFormat> {
        crate::video::picture_formats()
    }

    fn export_picture_video(&self, job: PictureVideoJob) -> Result<VideoExport, String> {
        crate::video::export_picture(job, self.ctx.clone())
    }

    fn request_pictures_video(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("pictures-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new().set_title("New Video from Pictures").set_directory(&start).add_filter("Pictures", PICTURES).pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => {
                    DialogResult::PicturesVideo(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect())
                }
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn request_import(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("import-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new()
                    .set_title("Import Media")
                    .set_directory(&start)
                    .add_filter("Pictures, sound, videos and animations", screengrabcraft_media::media_store::EXTENSIONS)
                    .add_filter("Videos", &["mp4", "m4v", "mov", REC])
                    .add_filter("Sound", &["mp3", "wav", "m4a", "aac", "flac", "ogg", "oga"])
                    .add_filter("Pictures", PICTURES)
                    .add_filter("Animations (Lottie)", &["json"])
                    .add_filter("All files", &["*"])
                    .pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => DialogResult::Import(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect()),
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn load_media(&self, path: &str) -> Result<MediaJob, String> {
        let job: MediaJob = Arc::default();
        let (out, wake, path) = (job.clone(), self.ctx.clone(), PathBuf::from(path));
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::video::read_media(&path)))
                    .unwrap_or_else(|_| Err("something went wrong while reading it".to_string()));
                if let Err(e) = &r {
                    log::warn!("bringing a file into the media bin: {e}");
                }
                *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
                wake.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        Ok(job)
    }

    fn play_sound(
        &self,
        recording: Arc<Recording>,
        timeline: Timeline,
        media: Arc<dyn MediaStore>,
        from_us: u64,
        rate: i32,
    ) -> Option<Box<dyn SoundOut>> {
        match crate::video::Sound::start(recording, timeline, media, from_us, rate) {
            Ok(s) => Some(Box::new(s)),
            Err(e) => {
                log::warn!("playing the sound: {e}");
                None
            }
        }
    }

    fn can_narrate(&self) -> bool {
        cfg!(any(target_os = "windows", target_os = "macos", target_os = "linux"))
    }

    fn microphones(&self) -> Vec<String> {
        screengrabcraft_capture::audio::microphones()
    }

    fn record_narration(&self, mic: Option<&str>, beside: &str) -> Result<Box<dyn NarrationTake>, String> {
        // None: the one Video Production records with, as the Recorder has it.
        let mic = mic.map(str::to_string).or_else(|| store::load_settings().production.microphone_name);
        Ok(Box::new(crate::narration::start(mic, Path::new(beside))?))
    }

    fn open_with_system(&self, path: &str) {
        if let Err(e) = launch::open_file(Path::new(path)) {
            log::warn!("opening a video: {e}");
        }
    }

    fn poll_captions(&self, rec: &str, seen: u64) -> Option<(u64, Option<Captions>)> {
        // The capture service writes the .srt last, once the captions are in the recording.
        let srt = Path::new(rec).with_extension("srt");
        let modified = std::fs::metadata(&srt).and_then(|m| m.modified()).ok()?;
        let ms = modified.duration_since(std::time::UNIX_EPOCH).ok().map_or(1, |d| d.as_millis() as u64).max(1);
        if ms == seen {
            return None;
        }
        let source = FileSource::open(Path::new(rec)).ok()?;
        Some((ms, recording::last_captions(&source, u64::MAX)))
    }

    fn make_captions(&self, path: &str) -> Result<(), String> {
        // What an earlier go said is no longer the news.
        let _ = std::fs::remove_file(paths::captions_progress(Path::new(path)));
        launch::ask_captions(path)
    }

    fn make_captions_again(&self, path: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(paths::captions_progress(Path::new(path)));
        launch::ask_captions_again(path)
    }

    fn captions_progress(&self, path: &str) -> Option<Result<f32, String>> {
        let said = std::fs::read_to_string(paths::captions_progress(Path::new(path))).ok()?;
        let said: String = said.chars().take(400).collect();
        match said.trim().strip_prefix("error:") {
            Some(why) => Some(Err(why.trim().to_string())),
            None => said.trim().parse::<u32>().ok().map(|n| Ok(n.min(1000) as f32 / 1000.0)),
        }
    }

    fn poll_media_captions(&self, path: &str, seen: u64) -> Option<(u64, Vec<screengrabcraft_media::captions::Cue>)> {
        let srt = paths::media_captions(Path::new(path))?;
        let modified = std::fs::metadata(&srt).and_then(|m| m.modified()).ok()?;
        let ms = modified.duration_since(std::time::UNIX_EPOCH).ok().map_or(1, |d| d.as_millis() as u64).max(1);
        if ms == seen {
            return None;
        }
        // Subtitles of at most 64 MB.
        let len = std::fs::metadata(&srt).map(|m| m.len()).ok()?;
        if len > 64 * 1024 * 1024 {
            return None;
        }
        let text = std::fs::read_to_string(&srt).ok()?;
        Some((ms, screengrabcraft_media::captions::from_srt(&text)))
    }

    fn auto_captions(&self) -> bool {
        store::load_settings().production.captions
    }

    fn auto_follow(&self) -> bool {
        store::load_settings().production.follow_pointer
    }

    fn request_transcribe(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("transcribe-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new()
                    .set_title("Transcribe")
                    .set_directory(&start)
                    .add_filter("Videos and sound", &["mp4", "m4v", "mov", REC, "mp3", "wav", "m4a", "aac", "flac", "ogg", "oga"])
                    .add_filter("All files", &["*"])
                    .pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => DialogResult::Transcribe(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect()),
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn request_add_recordings(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("add-recording-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new().set_title("Add a Recording").set_directory(&start).add_filter("Video recordings", &[REC]).pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => {
                    DialogResult::AddRecordings(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect())
                }
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn can_record_more(&self) -> bool {
        true
    }

    fn record_more(&self, into: &str) -> Result<(), String> {
        // As the recorder is normally started; the service hands the recording back for `into`.
        launch::ask_service(&launch::record_more_args(into))
    }

    fn request_batch(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("batch-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new()
                    .set_title("Make Videos of Several Recordings")
                    .set_directory(&start)
                    .add_filter("Video recordings", &[REC])
                    .pick_files(),
            );
            let answer = match picked {
                Some(files) if !files.is_empty() => DialogResult::Batch(files.iter().map(|f| f.path().to_string_lossy().to_string()).collect()),
                _ => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn request_subtitles(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let start = paths::captures_dir(&store::load_settings());
        let _ = std::thread::Builder::new().name("subtitles-dialog".into()).spawn(move || {
            let picked = pollster::block_on(
                rfd::AsyncFileDialog::new()
                    .set_title("Import Subtitles")
                    .set_directory(&start)
                    .add_filter("Subtitles", &["srt", "vtt"])
                    .add_filter("All files", &["*"])
                    .pick_file(),
            );
            let answer = match picked {
                Some(f) => {
                    let path = f.path().to_path_buf();
                    let too_large = std::fs::metadata(&path).map(|m| m.len() > screengrabcraft_ui::services::MAX_SUBTITLES).unwrap_or(true);
                    match std::fs::read(&path) {
                        Ok(bytes) if !too_large => {
                            DialogResult::Subtitles(vec![OpenedFile { name: f.file_name(), path: Some(path.to_string_lossy().to_string()), bytes }])
                        }
                        Ok(_) => {
                            log::warn!("subtitles not brought in: {} is too large", f.file_name());
                            DialogResult::Cancelled
                        }
                        Err(e) => {
                            log::warn!("subtitles not read: {e}");
                            DialogResult::Cancelled
                        }
                    }
                }
                None => DialogResult::Cancelled,
            };
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
    }

    fn background_model(&self) -> Result<Arc<dyn Matting>, String> {
        self.model.get_or_init(screengrabcraft_desktop::models::background_model).clone()
    }

    fn text_reader(&self) -> Result<Arc<dyn ReadText>, String> {
        self.text_ready.get_or_init(screengrabcraft_desktop::text::ready).clone()?;
        Ok(Arc::new(SystemText))
    }

    fn keeps_own_stamps(&self) -> bool {
        stamps_dir().is_some()
    }

    fn own_stamps(&self) -> Vec<String> {
        let Some(dir) = stamps_dir() else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let png = p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("png"));
                if png { p.file_stem().and_then(|s| s.to_str()).map(str::to_string) } else { None }
            })
            .filter(|n| stamp_name_ok(n))
            .collect();
        names.sort();
        names.truncate(screengrabcraft_ui::stamps::MAX_OWN);
        names
    }

    fn own_stamp(&self, name: &str) -> Option<Raster> {
        let bytes = read_limited(&stamp_file(name)?).ok()?;
        screengrabcraft_render::codec::decode(&bytes).ok()
    }

    fn add_own_stamp(&self, png: &[u8]) -> Result<String, String> {
        let dir = stamps_dir().ok_or("this run keeps no settings, so no stamps of your own")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let base = format!("stamp-{ms}");
        let mut name = base.clone();
        for i in 1..1000 {
            if !dir.join(format!("{name}.png")).exists() {
                break;
            }
            name = format!("{base}-{i}");
        }
        store::write_atomic(&dir.join(format!("{name}.png")), png).map_err(|e| e.to_string())?;
        log::info!("kept a picture as a stamp: {name}.png, {} bytes", png.len());
        Ok(name)
    }

    fn remove_own_stamp(&self, name: &str) -> Result<(), String> {
        let file = stamp_file(name).ok_or("there is no such stamp")?;
        std::fs::remove_file(&file).map_err(|e| e.to_string())?;
        log::info!("took {name}.png out of the stamps");
        Ok(())
    }
}

/// The folder pictures of your own are kept in as stamps: `stamps` in the settings folder (none
/// in a run that keeps no settings).
fn stamps_dir() -> Option<PathBuf> {
    if paths::no_prefs() {
        return None;
    }
    Some(paths::settings_dir()?.join("stamps"))
}

/// Whether `name` is one the editor gives a stamp (letters, figures, - and _): nothing that
/// reaches out of the folder.
fn stamp_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A stamp's file, for a name the editor gave it.
fn stamp_file(name: &str) -> Option<PathBuf> {
    if !stamp_name_ok(name) {
        return None;
    }
    Some(stamps_dir()?.join(format!("{name}.png")))
}

/// Grab Text with the system's own text reader ([`screengrabcraft_desktop::text`]).
struct SystemText;

impl ReadText for SystemText {
    fn read(&self, picture: &Raster) -> Result<Vec<TextLine>, String> {
        screengrabcraft_desktop::text::read(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captures kept in a capture preset's own folder are in the strip with the rest, newest first.
    #[test]
    fn the_strip_lists_the_captures_of_every_folder_they_were_kept_in() {
        let base = std::env::temp_dir().join(format!("sgc-strip-{}", std::process::id()));
        let (main, own, gone) = (base.join("Captures"), base.join("Bugs"), base.join("Not there"));
        for d in [&main, &own] {
            std::fs::create_dir_all(d).unwrap();
        }
        let png = screengrabcraft_render::encode(&Raster::filled(4, 4, screengrabcraft_model::Color::WHITE).unwrap(), ImageFormat::Png, 90).unwrap();
        std::fs::write(main.join("Capture 1.png"), &png).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(own.join("Bug 1.png"), &png).unwrap();
        std::fs::write(own.join("notes.txt"), b"not a capture").unwrap();
        std::fs::create_dir_all(own.join("folder.png")).unwrap();
        let items = captures_in(&[main.clone(), own.clone(), gone]);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Bug 1.png", "Capture 1.png"], "newest first, pictures only, from both");
        assert!(items.first().is_some_and(|i| Path::new(&i.path).starts_with(&own)));
        let _ = std::fs::remove_dir_all(&base);
    }
}

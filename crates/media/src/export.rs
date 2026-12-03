//! Making the MP4: the edited video's pictures in AV1 and its sound in Opus.
//!
//! rav1e takes its time over a picture, so the video is made in two-second stretches, each
//! starting with a key frame, several at once (one encoder each, sharing the processor), and
//! written in order as they're done. The sound for each stretch goes in beside it.
//!
//! An [`Exporter`] can be fed while a recording is still going: each stretch is made as soon as
//! the recording has got past it, so a video is ready moments after the recording stops.
//! [`export`] makes one from a finished recording in one go.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;

use screengrabcraft_model::Raster;

use crate::MediaError;
use crate::av1::{Av1Encoder, Av1Settings, Coded};
use crate::captions::Cue;
use crate::compose::{self, Composer};
use crate::layer_draw::MediaStore;
use crate::mp4::{AudioTrack, Mp4Writer, Sample, VideoTrack};
use crate::opus::{self, OpusEncoder};
use crate::recording::{Recording, StreamKind};
use crate::timeline::Timeline;
use crate::yuv::I420;

/// What the MP4's pictures and sound are made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Codec {
    /// H.264 and AAC by the computer's own encoders: every player opens it (on Windows only).
    H264,
    /// AV1 and Opus, written in Rust: smaller, but older players (Windows Media Player among
    /// them) can't open it.
    Av1,
}

impl Codec {
    /// Whether this computer can make it.
    pub fn available(self) -> bool {
        match self {
            Codec::H264 => cfg!(target_os = "windows"),
            Codec::Av1 => true,
        }
    }

    /// The one every player opens, where it can be made.
    pub fn best() -> Codec {
        if Codec::H264.available() { Codec::H264 } else { Codec::Av1 }
    }
}

/// How the video is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportSettings {
    /// The video is made no larger than this (smaller recordings keep their size).
    pub max_width: u32,
    pub max_height: u32,
    pub fps: u32,
    /// AV1 quantizer: higher is smaller.
    pub quantizer: u8,
    /// Sound, bits a second.
    pub audio_bitrate: u32,
    pub codec: Codec,
}

impl Default for ExportSettings {
    fn default() -> ExportSettings {
        ExportSettings { max_width: 1920, max_height: 1080, fps: 30, quantizer: 130, audio_bitrate: 96_000, codec: Codec::best() }
    }
}

/// What was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exported {
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub bytes: u64,
    pub duration_us: u64,
}

/// Pictures in a stretch: two seconds.
const STRETCH_SECS: u64 = 2;

/// Encoders side by side, and threads for each, on this computer.
fn workers() -> (usize, usize) {
    let cores = std::thread::available_parallelism().map(usize::from).unwrap_or(4);
    let n = (cores / 6).clamp(1, 4);
    (n, (cores / n).max(1))
}

/// The size a recording's video is made at.
pub fn video_size(rec: &Recording, s: &ExportSettings) -> (u32, u32) {
    let (sw, sh) = rec
        .header
        .streams
        .iter()
        .find(|st| st.kind == StreamKind::Screen)
        .or_else(|| rec.header.streams.iter().find(|st| st.kind == StreamKind::Camera))
        .map(|st| (st.width, st.height))
        .unwrap_or((1280, 720));
    compose::fit(sw, sh, s.max_width.max(16), s.max_height.max(16))
}

/// A stretch to encode: which, up to which picture, from what.
struct Job {
    k: usize,
    end: u64,
    rec: Arc<Recording>,
    timeline: Arc<Timeline>,
    captions: Option<Arc<Vec<Cue>>>,
    media: Arc<dyn MediaStore>,
}

type Done = (usize, Result<Vec<Coded>, MediaError>);

/// Makes one MP4, stretch by stretch, on a pool of encoders of its own.
pub struct Exporter {
    out: PathBuf,
    part: PathBuf,
    settings: ExportSettings,
    av1: Av1Settings,
    per: u64,
    mp4: Option<Mp4Writer<BufWriter<File>>>,
    sound: Option<OpusEncoder>,
    jobs: Option<mpsc::Sender<Job>>,
    done: mpsc::Receiver<Done>,
    pool: Vec<JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
    waiting: BTreeMap<usize, Vec<Coded>>,
    sent: usize,
    written: usize,
    /// The newest recording and edits it was handed (the sound is mixed from them).
    latest: Option<(Arc<Recording>, Arc<Timeline>)>,
    /// Captions burned into the pictures (timeline time).
    captions: Option<Arc<Vec<Cue>>>,
    /// The media bin, for the layers' pictures and sound.
    media: Arc<dyn MediaStore>,
    finished: bool,
}

impl Exporter {
    /// Starts one: `out` is written beside it (`.mp4.part`) and moved into place at the end.
    /// `width × height` is the video's size (see [`video_size`]); `with_sound` whether it has a
    /// sound track.
    pub fn new(
        out: &Path,
        width: u32,
        height: u32,
        with_sound: bool,
        settings: ExportSettings,
        cancel: Arc<AtomicBool>,
    ) -> Result<Exporter, MediaError> {
        let fps = settings.fps.clamp(1, 60);
        let part = out.with_extension("mp4.part");
        let file = BufWriter::new(File::create(&part)?);
        let video = VideoTrack { width, height, timescale: fps, av1c: Vec::new() };
        let audio = with_sound.then_some(AudioTrack { channels: 2, pre_skip: opus::PRE_SKIP });
        let mp4 = Mp4Writer::new(file, Some(video), audio)?;
        let sound = if with_sound { Some(OpusEncoder::new(2, settings.audio_bitrate)?) } else { None };
        let (n, threads) = workers();
        let av1 = Av1Settings { width, height, fps, quantizer: settings.quantizer, speed: 10, threads };
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let jobs_rx = Arc::new(Mutex::new(jobs_rx));
        let (done_tx, done) = mpsc::channel::<Done>();
        let mut pool = Vec::with_capacity(n);
        for i in 0..n {
            let (jobs, done, cancel) = (jobs_rx.clone(), done_tx.clone(), cancel.clone());
            let handle = std::thread::Builder::new().name(format!("encoder-{i}")).spawn(move || {
                loop {
                    let job = { jobs.lock().unwrap_or_else(PoisonError::into_inner).recv() };
                    let Ok(job) = job else { break };
                    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| encode(&job, av1, fps, &cancel)))
                        .unwrap_or_else(|_| Err(MediaError::Encode("an encoder stopped unexpectedly".to_string())));
                    if done.send((job.k, made)).is_err() {
                        break;
                    }
                }
            });
            match handle {
                Ok(h) => pool.push(h),
                Err(e) => log::warn!("an encoder could not start: {e}"),
            }
        }
        if pool.is_empty() {
            let _ = std::fs::remove_file(&part);
            return Err(MediaError::Encode("no encoder could start".to_string()));
        }
        Ok(Exporter {
            out: out.to_path_buf(),
            part,
            settings,
            av1,
            per: STRETCH_SECS * u64::from(fps),
            mp4: Some(mp4),
            sound,
            jobs: Some(jobs_tx),
            done,
            pool,
            cancel,
            waiting: BTreeMap::new(),
            sent: 0,
            written: 0,
            latest: None,
            captions: None,
            media: Arc::new(crate::layer_draw::NoMedia),
            finished: false,
        })
    }

    fn fps(&self) -> u64 {
        u64::from(self.av1.fps)
    }

    /// Burns these captions (in timeline time) into the pictures of the stretches started from
    /// now on.
    pub fn set_captions(&mut self, cues: Option<Arc<Vec<Cue>>>) {
        self.captions = cues;
    }

    /// The media bin's pictures and sound, for the layers' items.
    pub fn set_media(&mut self, media: Arc<dyn MediaStore>) {
        self.media = media;
    }

    /// Pictures in `length` µs.
    fn frames_in(&self, length: u64) -> u64 {
        length.saturating_mul(self.fps()).div_ceil(1_000_000)
    }

    /// Hands over what's been recorded so far: every whole stretch before `ready` µs is started.
    pub fn feed(&mut self, rec: Arc<Recording>, timeline: Arc<Timeline>, ready: u64) -> Result<(), MediaError> {
        let whole = ready.saturating_mul(self.fps()) / 1_000_000 / self.per;
        while (self.sent as u64) < whole {
            self.send(self.sent, (self.sent as u64 + 1) * self.per, &rec, &timeline)?;
        }
        self.latest = Some((rec, timeline));
        self.collect(false, false)
    }

    fn send(&mut self, k: usize, end: u64, rec: &Arc<Recording>, timeline: &Arc<Timeline>) -> Result<(), MediaError> {
        let job = Job { k, end, rec: rec.clone(), timeline: timeline.clone(), captions: self.captions.clone(), media: self.media.clone() };
        let sent = self.jobs.as_ref().map(|j| j.send(job).is_ok()).unwrap_or(false);
        if !sent {
            return Err(MediaError::Encode("the encoders stopped".to_string()));
        }
        self.sent = k + 1;
        Ok(())
    }

    /// Writes what's done, in order. `wait`: until everything sent is written.
    fn collect(&mut self, wait: bool, last: bool) -> Result<(), MediaError> {
        loop {
            while let Some(coded) = self.waiting.remove(&self.written) {
                self.write(coded, last && self.written + 1 == self.sent)?;
            }
            if self.written >= self.sent {
                return Ok(());
            }
            let next = if wait {
                self.done.recv().map_err(|_| MediaError::Encode("the encoders stopped".to_string()))?
            } else {
                match self.done.try_recv() {
                    Ok(d) => d,
                    Err(_) => return Ok(()),
                }
            };
            match next {
                (k, Ok(coded)) => {
                    self.waiting.insert(k, coded);
                }
                (_, Err(e)) => {
                    self.cancel.store(true, Ordering::SeqCst);
                    return Err(e);
                }
            }
        }
    }

    /// Stretch `self.written` and its sound.
    fn write(&mut self, coded: Vec<Coded>, last: bool) -> Result<(), MediaError> {
        let Some(mp4) = self.mp4.as_mut() else { return Err(MediaError::Encode("the video is already finished".to_string())) };
        if self.written == 0
            && let Some(first) = coded.first()
        {
            mp4.set_av1c(Av1Encoder::new(self.av1)?.config_record(first));
        }
        let samples: Vec<Sample> = coded.into_iter().map(|c| Sample { data: c.data, duration: 1, sync: c.key }).collect();
        mp4.write_video(&samples)?;
        if let (Some(enc), Some((rec, timeline))) = (self.sound.as_mut(), self.latest.as_ref()) {
            let fps = u64::from(self.av1.fps);
            let from = self.written as u64 * self.per * 1_000_000 / fps;
            let mut to = (self.written as u64 + 1) * self.per * 1_000_000 / fps;
            if last {
                to = to.min(timeline.length());
            }
            let (a, b) = (compose::to_samples(from), compose::to_samples(to.max(from)));
            let pcm = compose::mix_with(rec, timeline, self.media.as_ref(), a, (b - a) as usize);
            let mut packets = enc.push(&pcm)?;
            if last {
                packets.extend(enc.finish()?);
            }
            let samples: Vec<Sample> = packets.into_iter().map(|p| Sample { data: p, duration: opus::FRAME as u32, sync: true }).collect();
            mp4.write_audio(&samples)?;
        }
        self.written += 1;
        Ok(())
    }

    /// The recording is over: the rest is made, the file finished and put in place.
    /// `progress` (0 to 1000) is how much of the whole is written as it goes.
    pub fn finish(mut self, rec: Arc<Recording>, timeline: Arc<Timeline>, progress: &AtomicU32) -> Result<Exported, MediaError> {
        let length = timeline.length();
        if length == 0 {
            return Err(MediaError::Encode("there's nothing left to make a video of".to_string()));
        }
        let frames = self.frames_in(length);
        let stretches = frames.div_ceil(self.per) as usize;
        if self.sent > stretches {
            return Err(MediaError::Encode("the recording got shorter while it was being made".to_string()));
        }
        // The last whole stretch sent may have been made before the end was known: the
        // stretches not sent yet are sent now, the last one cut at the end.
        while self.sent < stretches {
            let k = self.sent;
            let end = ((k as u64 + 1) * self.per).min(frames);
            self.send(k, end, &rec, &timeline)?;
        }
        let chapters = timeline.chapters();
        self.latest = Some((rec, timeline));
        self.jobs = None;
        while self.written < self.sent {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(MediaError::Encode("cancelled".to_string()));
            }
            self.collect_one()?;
            progress.store((self.written * 1000 / stretches.max(1)) as u32, Ordering::SeqCst);
        }
        let mut mp4 = self.mp4.take().ok_or_else(|| MediaError::Encode("the video is already finished".to_string()))?;
        // The timeline's markers, as chapters.
        mp4.set_chapters(chapters);
        let file = mp4.finish()?;
        file.into_inner().map_err(|e| MediaError::Io(e.into_error()))?.sync_all()?;
        std::fs::rename(&self.part, &self.out)?;
        self.finished = true;
        progress.store(1000, Ordering::SeqCst);
        let (width, height) = (self.av1.width, self.av1.height);
        let _ = self.settings;
        Ok(Exported { width, height, frames, bytes: std::fs::metadata(&self.out)?.len(), duration_us: length })
    }

    /// Waits for one more stretch and writes what's in order.
    fn collect_one(&mut self) -> Result<(), MediaError> {
        let before = self.written;
        while self.written == before {
            let last = self.written + 1 == self.sent;
            if let Some(coded) = self.waiting.remove(&self.written) {
                self.write(coded, last)?;
                continue;
            }
            match self.done.recv() {
                Ok((k, Ok(coded))) => {
                    self.waiting.insert(k, coded);
                }
                Ok((_, Err(e))) => {
                    self.cancel.store(true, Ordering::SeqCst);
                    return Err(e);
                }
                Err(_) => return Err(MediaError::Encode("the encoders stopped".to_string())),
            }
        }
        Ok(())
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel.store(true, Ordering::SeqCst);
        }
        self.jobs = None;
        for h in self.pool.drain(..) {
            let _ = h.join();
        }
        if !self.finished {
            self.mp4 = None;
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

/// One stretch, from its key frame.
fn encode(job: &Job, av1: Av1Settings, fps: u32, cancel: &AtomicBool) -> Result<Vec<Coded>, MediaError> {
    let per = STRETCH_SECS * u64::from(fps);
    let mut composer = Composer::new(job.rec.clone(), &job.timeline, av1.width, av1.height);
    composer.set_captions(job.captions.clone());
    composer.set_media(job.media.clone());
    let mut enc = Av1Encoder::new(av1)?;
    let mut coded = Vec::with_capacity(per as usize);
    for f in (job.k as u64 * per)..job.end {
        if cancel.load(Ordering::SeqCst) {
            return Err(MediaError::Encode("cancelled".to_string()));
        }
        let pic = composer.frame(&job.timeline, f * 1_000_000 / u64::from(fps));
        let yuv =
            I420::from_rgba(pic.pixels(), pic.width(), pic.height()).ok_or_else(|| MediaError::Encode("a picture of the wrong size".to_string()))?;
        coded.extend(enc.send(&yuv)?);
    }
    coded.extend(enc.finish()?);
    Ok(coded)
}

/// Makes `out` (written beside it first, then put in place) from the recording as edited.
/// `progress` goes from 0 to 1000; setting `cancel` stops it and leaves nothing behind.
pub fn export(
    rec: Arc<Recording>,
    timeline: &Timeline,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    export_with_captions(rec, timeline, None, out, s, progress, cancel)
}

/// [`export`], with captions (in timeline time) burned into the pictures.
pub fn export_with_captions(
    rec: Arc<Recording>,
    timeline: &Timeline,
    captions: Option<Arc<Vec<Cue>>>,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    export_with(rec, timeline, captions, Arc::new(crate::layer_draw::NoMedia), out, s, progress, cancel)
}

/// Whether the video made has sound: a sound track, or media that plays on a layer.
pub fn has_sound(timeline: &Timeline) -> bool {
    use crate::layers::{MediaKind, What};
    let tracks = timeline.tracks.iter().any(|t| !t.kind.is_video() && !t.muted && !t.clips.is_empty());
    let layers = timeline.layers.iter().filter(|l| !l.hidden).flat_map(|l| l.items.iter()).any(|i| match &i.what {
        What::Media { id } => timeline.media.iter().any(|m| m.id == *id && m.kind != MediaKind::Picture),
        _ => false,
    });
    // The pointer's clicks heard, on the screen's clips.
    let clicks = timeline.pointer.show
        && timeline.pointer.click_sound
        && timeline.tracks.iter().any(|t| t.kind == crate::recording::StreamKind::Screen && !t.muted && !t.clips.is_empty());
    tracks || layers || clicks
}

/// [`export_with_captions`], with the media bin's pictures and sound for the layers' items.
#[allow(clippy::too_many_arguments)]
pub fn export_with(
    rec: Arc<Recording>,
    timeline: &Timeline,
    captions: Option<Arc<Vec<Cue>>>,
    media: Arc<dyn MediaStore>,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    if timeline.length() == 0 {
        return Err(MediaError::Encode("there's nothing left to make a video of".to_string()));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(MediaError::Encode("cancelled".to_string()));
    }
    #[cfg(target_os = "windows")]
    if s.codec == Codec::H264 {
        return crate::h264::export(rec, timeline, captions, media, out, s, progress, cancel);
    }
    if !s.codec.available() {
        return Err(MediaError::Encode(format!("{:?} videos can't be made on this computer", s.codec)));
    }
    let (w, h) = video_size(&rec, &s);
    // The caller's cancel is watched here and passed on to the encoders.
    let stop = Arc::new(AtomicBool::new(false));
    let mut exporter = Exporter::new(out, w, h, has_sound(timeline), s, stop.clone())?;
    exporter.set_captions(captions);
    exporter.set_media(media);
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    stop.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        let r = exporter.finish(rec, Arc::new(timeline.clone()), progress);
        stop.store(true, Ordering::SeqCst);
        let _ = watcher.join();
        r
    })
}

/// The longest WAV made: its sizes are 32-bit (about six hours of 48 kHz stereo).
const WAV_MAX_BYTES: u64 = u32::MAX as u64 - 64;

/// The header of a WAV file of `samples` 16-bit stereo samples at 48 kHz.
pub fn wav_header(samples: u64) -> [u8; 44] {
    let data = u32::try_from(samples.saturating_mul(4)).unwrap_or(u32::MAX - 64);
    let mut h = [0u8; 44];
    let mut put = |at: usize, b: &[u8]| {
        if let Some(d) = h.get_mut(at..at + b.len()) {
            d.copy_from_slice(b);
        }
    };
    put(0, b"RIFF");
    put(4, &data.saturating_add(36).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes()); // PCM
    put(22, &2u16.to_le_bytes()); // stereo
    put(24, &(compose::RATE as u32).to_le_bytes());
    put(28, &(compose::RATE as u32 * 4).to_le_bytes());
    put(32, &4u16.to_le_bytes());
    put(34, &16u16.to_le_bytes());
    put(36, b"data");
    put(40, &data.to_le_bytes());
    h
}

/// Just the sound of the recording as edited, as a WAV file: 16-bit stereo at 48 kHz, as it is
/// heard, not compressed (every program opens it). Written beside `out` first, then put in
/// place; `progress` goes from 0 to 1000; setting `cancel` stops it and leaves nothing behind.
pub fn export_wav(
    rec: Arc<Recording>,
    timeline: &Timeline,
    media: Arc<dyn MediaStore>,
    out: &Path,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    use std::io::Write as _;
    let length = timeline.length();
    if length == 0 {
        return Err(MediaError::Encode("there's nothing left to make a sound file of".to_string()));
    }
    let samples = compose::to_samples(length);
    if samples.saturating_mul(4) > WAV_MAX_BYTES {
        return Err(MediaError::Encode("it's too long for a WAV file (about six hours at most): choose M4A, or a stretch of it".to_string()));
    }
    let part = out.with_extension("wav.part");
    let written = (|| -> Result<(), MediaError> {
        let mut f = BufWriter::new(File::create(&part)?);
        f.write_all(&wav_header(samples))?;
        let mut at = 0u64;
        let block = compose::RATE;
        while at < samples {
            if cancel.load(Ordering::SeqCst) {
                return Err(MediaError::Encode("cancelled".to_string()));
            }
            let n = block.min(samples - at);
            let mixed = compose::mix_with(&rec, timeline, media.as_ref(), at, n as usize);
            let mut bytes = Vec::with_capacity(mixed.len() * 2);
            for v in &mixed {
                bytes.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
            }
            f.write_all(&bytes)?;
            at += n;
            progress.store((at.saturating_mul(1000) / samples.max(1)).min(999) as u32, Ordering::SeqCst);
        }
        let file = f.into_inner().map_err(|e| MediaError::Io(e.into_error()))?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, out)?;
    progress.store(1000, Ordering::SeqCst);
    Ok(Exported { width: 0, height: 0, frames: 0, bytes: std::fs::metadata(out)?.len(), duration_us: length })
}

/// Whether an M4A (AAC sound) can be made on this computer: by Windows' own encoder.
pub fn m4a_available() -> bool {
    cfg!(target_os = "windows")
}

/// Just the sound of the recording as edited, as an M4A (AAC, smaller than a WAV), with the
/// markers as its chapters: by Windows' own encoder, so on Windows only (see [`m4a_available`]).
pub fn export_m4a(
    rec: Arc<Recording>,
    timeline: &Timeline,
    media: Arc<dyn MediaStore>,
    out: &Path,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    #[cfg(target_os = "windows")]
    {
        crate::h264::export_m4a(rec, timeline, media, out, progress, cancel)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (rec, timeline, media, out, progress, cancel);
        Err(MediaError::Encode("M4A sound is made by Windows' own encoder: choose WAV here".to_string()))
    }
}

/// An animated GIF is made no larger than this, at this many pictures a second: a bigger or
/// smoother one is slow to make and to open.
pub const GIF_MAX: (u32, u32) = (960, 540);
pub const GIF_FPS: u32 = 10;

/// An animated GIF of the recording as edited (GIFs have no sound), with captions (in timeline
/// time) burned into the pictures if there are some. Written beside `out` first, then put in
/// place; `progress` goes from 0 to 1000; setting `cancel` stops it and leaves nothing behind.
#[allow(clippy::too_many_arguments)]
pub fn export_gif(
    rec: Arc<Recording>,
    timeline: &Timeline,
    captions: Option<Arc<Vec<Cue>>>,
    media: Arc<dyn MediaStore>,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    let length = timeline.length();
    if length == 0 {
        return Err(MediaError::Encode("there's nothing left to make a GIF of".to_string()));
    }
    let small = ExportSettings { max_width: s.max_width.min(GIF_MAX.0), max_height: s.max_height.min(GIF_MAX.1), ..s };
    let (w, h) = video_size(&rec, &small);
    let fps = u64::from(GIF_FPS.min(s.fps.max(1)));
    let delay = (1000 / fps) as u32;
    let frames = length.saturating_mul(fps).div_ceil(1_000_000);
    let part = out.with_extension("gif.part");
    let encode = |e: screengrabcraft_render::anim::GifError| MediaError::Encode(e.to_string());
    let mut gif = screengrabcraft_render::anim::GifWriter::new(BufWriter::new(File::create(&part)?), w, h).map_err(encode)?;
    let mut composer = Composer::new(rec, timeline, w, h);
    composer.set_captions(captions);
    composer.set_media(media);
    let mut stopped = None;
    for f in 0..frames {
        if cancel.load(Ordering::SeqCst) {
            stopped = Some(MediaError::Encode("cancelled".to_string()));
            break;
        }
        let pic = composer.frame(timeline, f.saturating_mul(1_000_000) / fps);
        if let Err(e) = gif.push(pic, if f == 0 { 0 } else { delay }) {
            stopped = Some(encode(e));
            break;
        }
        progress.store((f.saturating_mul(1000) / frames.max(1)).min(999) as u32, Ordering::SeqCst);
    }
    // Finished either way, so its threads let go of the file before it's put in place or removed.
    let written = gif.finish(delay).map_err(encode).and_then(|(file, _)| {
        let file = file.into_inner().map_err(|e| MediaError::Io(e.into_error()))?;
        file.sync_all()?;
        Ok(())
    });
    if let Some(e) = stopped.or(written.err()) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, out)?;
    progress.store(1000, Ordering::SeqCst);
    Ok(Exported { width: w, height: h, frames, bytes: std::fs::metadata(out)?.len(), duration_us: length })
}

/// An animated PNG is made no larger than this, at this many pictures a second: full colour costs
/// more than a GIF's palette, so it's for short clips.
pub const APNG_MAX: (u32, u32) = (960, 540);
pub const APNG_FPS: u32 = 10;

/// An animated PNG of the recording as edited (no sound), in full colour and see-through wherever
/// there's nothing (as [`export_mov`]), with captions (in timeline time) burned into the pictures
/// if there are some. Written beside `out` first, then put in place; `progress` goes from 0 to
/// 1000; setting `cancel` stops it and leaves nothing behind.
#[allow(clippy::too_many_arguments)]
pub fn export_apng(
    rec: Arc<Recording>,
    timeline: &Timeline,
    captions: Option<Arc<Vec<Cue>>>,
    media: Arc<dyn MediaStore>,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    let length = timeline.length();
    if length == 0 {
        return Err(MediaError::Encode("there's nothing left to make an animated PNG of".to_string()));
    }
    let small = ExportSettings { max_width: s.max_width.min(APNG_MAX.0), max_height: s.max_height.min(APNG_MAX.1), ..s };
    let (w, h) = video_size(&rec, &small);
    let fps = u64::from(APNG_FPS.min(s.fps.max(1)));
    let delay = u32::try_from(1000 / fps).unwrap_or(100);
    let frames = length.saturating_mul(fps).div_ceil(1_000_000);
    let part = out.with_extension("png.part");
    let encode = |e: screengrabcraft_render::anim::ApngError| MediaError::Encode(e.to_string());
    let mut apng = screengrabcraft_render::anim::ApngWriter::new(BufWriter::new(File::create(&part)?), w, h).map_err(encode)?;
    let mut composer = Composer::new(rec, timeline, w, h);
    composer.see_through = true;
    composer.set_captions(captions);
    composer.set_media(media);
    let mut stopped = None;
    for f in 0..frames {
        if cancel.load(Ordering::SeqCst) {
            stopped = Some(MediaError::Encode("cancelled".to_string()));
            break;
        }
        let pic = composer.frame(timeline, f.saturating_mul(1_000_000) / fps);
        if let Err(e) = apng.push(pic, if f == 0 { 0 } else { delay }) {
            stopped = Some(encode(e));
            break;
        }
        progress.store(u32::try_from(f.saturating_mul(1000) / frames.max(1)).unwrap_or(0).min(999), Ordering::SeqCst);
    }
    let written = match stopped {
        Some(e) => Err(e),
        None => apng.finish(delay).map_err(encode).and_then(|(file, _)| {
            let file = file.into_inner().map_err(|e| MediaError::Io(e.into_error()))?;
            file.sync_all()?;
            Ok(())
        }),
    };
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, out)?;
    progress.store(1000, Ordering::SeqCst);
    Ok(Exported { width: w, height: h, frames, bytes: std::fs::metadata(out)?.len(), duration_us: length })
}

/// What a still picture is made into: a video of it shown for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StillAs {
    Mp4(Codec),
    Gif,
    Apng,
}

/// A still picture's video is made no larger than this.
pub const STILL_MAX: (u32, u32) = (1920, 1080);
/// Pictures a second in a still picture's MP4 (they're all the same).
const STILL_FPS: u32 = 10;
/// The longest video made of a still picture.
pub const STILL_MAX_US: u64 = 10 * 60 * 1_000_000;

/// The picture on white, for a video (which has nothing see-through).
fn on_white(pic: &Raster) -> Raster {
    let mut out = pic.clone();
    for px in out.pixels_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        for c in &mut px[..3] {
            *c = u8::try_from((u32::from(*c) * a + 255 * (255 - a) + 127) / 255).unwrap_or(255);
        }
        px[3] = 255;
    }
    out
}

/// A video of a still picture (the Image Editor's, annotations drawn), shown for `length_us`: an
/// MP4 (the picture on white), or a GIF or animated PNG of one frame lasting that long (see-through
/// parts kept). Made no larger than [`STILL_MAX`]. Written beside `out` first, then put in place;
/// `progress` goes from 0 to 1000; setting `cancel` stops it and leaves nothing behind.
pub fn export_picture(
    pic: &Raster,
    made: StillAs,
    length_us: u64,
    out: &Path,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    let length_us = length_us.clamp(100_000, STILL_MAX_US);
    if cancel.load(Ordering::SeqCst) {
        return Err(MediaError::Encode("cancelled".to_string()));
    }
    let (w, h) = compose::fit(pic.width(), pic.height(), STILL_MAX.0, STILL_MAX.1);
    let resize = |pic: &Raster| screengrabcraft_render::effects::resize(pic, w, h).map_err(|e| MediaError::Encode(e.to_string()));
    let length_ms = u32::try_from(length_us / 1000).unwrap_or(u32::MAX);
    match made {
        StillAs::Mp4(codec) => {
            // A recording of one frame, made into a video as any recording is.
            let flat = on_white(pic);
            let header = crate::recording::Header {
                version: 1,
                created: String::new(),
                fps: STILL_FPS,
                streams: vec![crate::recording::StreamInfo {
                    id: 0,
                    kind: StreamKind::Screen,
                    name: String::new(),
                    width: flat.width(),
                    height: flat.height(),
                    channels: 0,
                }],
            };
            let recording = |e: crate::recording::RecordingError| MediaError::Encode(e.to_string());
            let mut rec = crate::recording::RecordingWriter::new(Vec::new(), &header).map_err(recording)?;
            rec.video_frame(0, 0, &flat).map_err(recording)?;
            let rec = Arc::new(Recording::open(Box::new(rec.finish(length_us).map_err(recording)?)).map_err(recording)?);
            let timeline = Timeline::new(&rec);
            let s = ExportSettings { max_width: STILL_MAX.0, max_height: STILL_MAX.1, fps: STILL_FPS, codec, ..ExportSettings::default() };
            export_with(rec, &timeline, None, Arc::new(crate::layer_draw::NoMedia), out, s, progress, cancel)
        }
        StillAs::Gif => {
            let part = out.with_extension("gif.part");
            let encode = |e: screengrabcraft_render::anim::GifError| MediaError::Encode(e.to_string());
            let written = File::create(&part).map_err(MediaError::from).and_then(|file| {
                let mut gif = screengrabcraft_render::anim::GifWriter::new(BufWriter::new(file), w, h).map_err(encode)?;
                gif.push(resize(pic)?, 0).map_err(encode)?;
                let (file, _) = gif.finish(length_ms).map_err(encode)?;
                file.into_inner().map_err(|e| MediaError::Io(e.into_error()))?.sync_all()?;
                Ok(())
            });
            put_in_place(written, &part, out, w, h, length_us, progress)
        }
        StillAs::Apng => {
            let part = out.with_extension("png.part");
            let encode = |e: screengrabcraft_render::anim::ApngError| MediaError::Encode(e.to_string());
            let written = File::create(&part).map_err(MediaError::from).and_then(|file| {
                let mut apng = screengrabcraft_render::anim::ApngWriter::new(BufWriter::new(file), w, h).map_err(encode)?;
                apng.push(resize(pic)?, 0).map_err(encode)?;
                let (file, _) = apng.finish(length_ms).map_err(encode)?;
                file.into_inner().map_err(|e| MediaError::Io(e.into_error()))?.sync_all()?;
                Ok(())
            });
            put_in_place(written, &part, out, w, h, length_us, progress)
        }
    }
}

/// A one-frame video written to `part` put in place at `out`, or `part` taken away if it failed.
fn put_in_place(
    written: Result<(), MediaError>,
    part: &Path,
    out: &Path,
    w: u32,
    h: u32,
    length_us: u64,
    progress: &AtomicU32,
) -> Result<Exported, MediaError> {
    if let Err(e) = written {
        let _ = std::fs::remove_file(part);
        return Err(e);
    }
    std::fs::rename(part, out)?;
    progress.store(1000, Ordering::SeqCst);
    Ok(Exported { width: w, height: h, frames: 1, bytes: std::fs::metadata(out)?.len(), duration_us: length_us })
}

/// A see-through video of the recording as edited: a QuickTime movie of PNG pictures (see
/// [`crate::mov`]), see-through wherever there's nothing (the screen hidden, the camera's
/// background taken away, round the titles and callouts), no sound. Captions (in timeline time)
/// are burned in if given. Written beside `out` first, then put in place; `progress` goes from 0
/// to 1000; setting `cancel` stops it and leaves nothing behind.
#[allow(clippy::too_many_arguments)]
pub fn export_mov(
    rec: Arc<Recording>,
    timeline: &Timeline,
    captions: Option<Arc<Vec<Cue>>>,
    media: Arc<dyn MediaStore>,
    out: &Path,
    s: ExportSettings,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Exported, MediaError> {
    let length = timeline.length();
    if length == 0 {
        return Err(MediaError::Encode("there's nothing left to make a video of".to_string()));
    }
    let (w, h) = video_size(&rec, &s);
    let fps = u64::from(s.fps.clamp(1, 60));
    let frames = length.saturating_mul(fps).div_ceil(1_000_000);
    let part = out.with_extension("mov.part");
    let mut mov = crate::mov::MovWriter::new(BufWriter::new(File::create(&part)?), w, h, fps as u32)?;
    let mut composer = Composer::new(rec, timeline, w, h);
    composer.see_through = true;
    composer.set_captions(captions);
    composer.set_media(media);
    let mut stopped = None;
    for f in 0..frames {
        if cancel.load(Ordering::SeqCst) {
            stopped = Some(MediaError::Encode("cancelled".to_string()));
            break;
        }
        let pic = composer.frame(timeline, f.saturating_mul(1_000_000) / fps);
        let png = match screengrabcraft_render::encode(&pic, screengrabcraft_model::ImageFormat::Png, 100) {
            Ok(p) => p,
            Err(e) => {
                stopped = Some(MediaError::Encode(e.to_string()));
                break;
            }
        };
        if let Err(e) = mov.push(&png) {
            stopped = Some(MediaError::Io(e));
            break;
        }
        progress.store((f.saturating_mul(1000) / frames.max(1)).min(999) as u32, Ordering::SeqCst);
    }
    let written = mov.finish().and_then(|file| {
        let file = file.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()
    });
    if let Some(e) = stopped.or(written.err().map(MediaError::Io)) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, out)?;
    progress.store(1000, Ordering::SeqCst);
    Ok(Exported { width: w, height: h, frames, bytes: std::fs::metadata(out)?.len(), duration_us: length })
}

#[cfg(test)]
mod tests {
    use screengrabcraft_model::{Color, Raster};

    use super::*;
    use crate::recording::{Header, RecordingWriter, StreamInfo};

    fn writer() -> RecordingWriter<Vec<u8>> {
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 97, height: 61, channels: 0 },
            StreamInfo { id: 1, kind: StreamKind::Microphone, name: String::new(), width: 0, height: 0, channels: 1 },
        ];
        RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap()
    }

    fn tenth(w: &mut RecordingWriter<Vec<u8>>, t: u64) {
        let mut pic = Raster::filled(97, 61, Color::WHITE).unwrap();
        let x = (t * 3 % 80) as u32;
        for y in 10..30 {
            for xx in x..x + 15 {
                let i = ((y * 97 + xx) * 4) as usize;
                pic.pixels_mut()[i..i + 3].copy_from_slice(&[0x4E, 0x3C, 0xA8]);
            }
        }
        w.video_frame(0, t * 100_000, &pic).unwrap();
        let tone: Vec<i16> = (0..4800).map(|i| (((t * 4800 + i) as f32 * 0.0575).sin() * 8000.0) as i16).collect();
        w.audio(1, t * 4800, &tone).unwrap();
    }

    fn recording(secs: u64) -> Arc<Recording> {
        let mut w = writer();
        for t in 0..secs * 10 {
            tenth(&mut w, t);
        }
        Arc::new(Recording::open(Box::new(w.finish(secs * 1_000_000).unwrap())).unwrap())
    }

    fn top_boxes(b: &[u8]) -> Vec<String> {
        let mut at = 0usize;
        let mut out = Vec::new();
        while at + 16 <= b.len() {
            let s32 = u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
            let size = if s32 == 1 { u64::from_be_bytes(b[at + 8..at + 16].try_into().unwrap()) } else { u64::from(s32) };
            out.push(String::from_utf8_lossy(&b[at + 4..at + 8]).to_string());
            at += size as usize;
        }
        out
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sgc-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Another take of the same screen: all blue, a lower hum.
    fn blue_take(secs: u64) -> Arc<Recording> {
        let mut w = writer();
        for t in 0..secs * 10 {
            w.video_frame(0, t * 100_000, &Raster::filled(97, 61, Color::rgb(20, 40, 220)).unwrap()).unwrap();
            w.audio(1, t * 4800, &[-2000i16; 4800]).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(secs * 1_000_000).unwrap())).unwrap())
    }

    #[test]
    fn a_video_of_two_recordings_is_as_long_as_both_and_shows_each_in_its_turn() {
        let (first, second) = (recording(2), blue_take(1));
        let mut tl = Timeline::new(&first);
        tl.add_recording("Take 2.sgvideo", second, 2_000_000, None, &[]).unwrap();
        let none: Arc<dyn MediaStore> = Arc::new(crate::layer_draw::NoMedia);
        let dir = dir("two-takes");
        // An animated PNG: three seconds at ten a second, the last of them blue.
        let out = dir.join("both.png");
        let s = ExportSettings { fps: 10, ..ExportSettings::default() };
        let done = export_apng(first.clone(), &tl, None, none.clone(), &out, s, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames), (96, 60, 30));
        let (frames, _) = apng_played(&std::fs::read(&out).unwrap());
        assert_eq!(frames.iter().map(|f| u64::from(f.1)).sum::<u64>(), 3_000, "three seconds");
        let blue = |pic: &Raster| pic.pixels().chunks(4).filter(|p| p[2] > 180 && p[0] < 60).count() > 96 * 60 * 9 / 10;
        let last = &frames.last().unwrap().0;
        assert!(blue(last), "the second take at the end");
        assert!(!blue(&frames[0].0) && frames[0].0.pixels().chunks(4).any(|p| p == [0x4E, 0x3C, 0xA8, 255]), "the first at the start");
        // The sound: as long, the second's hum in its last second.
        let wav = dir.join("both.wav");
        let done = export_wav(first.clone(), &tl, none.clone(), &wav, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!(done.duration_us, 3_000_000);
        let bytes = std::fs::read(&wav).unwrap();
        let at = |s: usize| i16::from_le_bytes(bytes[44 + s * 4..44 + s * 4 + 2].try_into().unwrap());
        assert!((i32::from(at(2 * 48_000 + 24_000)) + 2000).abs() < 3, "{}", at(2 * 48_000 + 24_000));
        // A GIF and an MP4 of it are as long.
        let gif = dir.join("both.gif");
        let done = export_gif(first.clone(), &tl, None, none.clone(), &gif, s, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!(done.frames, 30);
        let mp4 = dir.join("both.mp4");
        let done = export(first, &tl, &mp4, ExportSettings { codec: Codec::Av1, ..s }, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!((done.frames, done.duration_us), (30, 3_000_000));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_edited_recording_becomes_an_mp4_of_the_edited_length() {
        let rec = recording(5);
        let mut tl = Timeline::new(&rec);
        tl.cut(1_000_000, 2_000_000).unwrap();
        tl.add_marker(500_000, Some("Intro")).unwrap();
        tl.add_marker(3_000_000, Some("Outro")).unwrap();
        let dir = dir("export");
        let out = dir.join("video.mp4");
        let progress = AtomicU32::new(0);
        let s = ExportSettings { fps: 10, codec: Codec::Av1, ..ExportSettings::default() };
        let done = export(rec, &tl, &out, s, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height), (96, 60));
        assert_eq!(done.frames, 40);
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(top_boxes(&bytes), ["ftyp", "mdat", "moov"]);
        let chapters = vec![(0, "Start".to_string()), (500_000, "Intro".to_string()), (3_000_000, "Outro".to_string())];
        assert_eq!(crate::mp4::chapters_of(&bytes), chapters, "the markers are its chapters");
        assert!(!out.with_extension("mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn made_while_recording_it_comes_out_the_same_as_made_after() {
        let s = ExportSettings { fps: 10, codec: Codec::Av1, ..ExportSettings::default() };
        let dir = dir("live");
        let live = dir.join("live.mp4");
        let mut w = writer();
        let mut ex = Exporter::new(&live, 96, 60, true, s, Arc::default()).unwrap();
        // Fed every second as the recording grows, as the recorder does.
        for t in 0..55u64 {
            tenth(&mut w, t);
            if t % 10 == 9 {
                let rec = Arc::new(Recording::open(Box::new(w.out_bytes())).unwrap());
                let tl = Arc::new(Timeline::new(&rec));
                ex.feed(rec.clone(), tl, rec.duration_us.saturating_sub(500_000)).unwrap();
            }
        }
        let rec = Arc::new(Recording::open(Box::new(w.finish(5_500_000).unwrap())).unwrap());
        let tl = Arc::new(Timeline::new(&rec));
        let done = ex.finish(rec.clone(), tl.clone(), &AtomicU32::new(0)).unwrap();
        assert_eq!(done.frames, 55);
        let after = dir.join("after.mp4");
        export(rec, &tl, &after, s, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read(&live).unwrap(), std::fs::read(&after).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_leaves_nothing_behind() {
        let rec = recording(3);
        let tl = Timeline::new(&rec);
        let dir = dir("cancel");
        let out = dir.join("video.mp4");
        let r = export(rec, &tl, &out, ExportSettings::default(), &AtomicU32::new(0), &AtomicBool::new(true));
        assert!(r.is_err());
        assert!(!out.exists() && !out.with_extension("mp4.part").exists());
        // An exporter dropped halfway leaves nothing either.
        let ex = Exporter::new(&out, 96, 60, false, ExportSettings::default(), Arc::default()).unwrap();
        assert!(out.with_extension("mp4.part").exists());
        drop(ex);
        assert!(!out.with_extension("mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Windows' own encoders: H.264 pictures and AAC sound, which Windows Media Player opens.
    #[cfg(target_os = "windows")]
    #[test]
    fn on_windows_an_h264_mp4_is_made_with_its_own_encoders() {
        let rec = recording(5);
        let mut tl = Timeline::new(&rec);
        tl.cut(1_000_000, 2_000_000).unwrap();
        tl.add_marker(2_000_000, Some("Second half")).unwrap();
        let dir = dir("h264");
        let out = dir.join("video.mp4");
        let progress = AtomicU32::new(0);
        let s = ExportSettings { fps: 10, codec: Codec::H264, ..ExportSettings::default() };
        let done = export(rec, &tl, &out, s, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames), (96, 60, 40));
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        let bytes = std::fs::read(&out).unwrap();
        let top = top_boxes(&bytes);
        assert!(top.iter().any(|b| b == "ftyp") && top.iter().any(|b| b == "moov") && top.iter().any(|b| b == "mdat"), "{top:?}");
        let has = |tag: &[u8]| bytes.windows(4).any(|w| w == tag);
        assert!(has(b"avc1") && has(b"mp4a"), "H.264 pictures and AAC sound");
        assert_eq!(crate::mp4::chapters_of(&bytes), vec![(0, "Start".to_string()), (2_000_000, "Second half".to_string())], "chapters put in");
        assert!(!has(b"av01") && !has(b"Opus"));
        assert!(!out.with_extension("mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_see_through_movie_is_made_of_png_pictures_clear_where_nothing_is() {
        let rec = recording(3);
        let mut tl = Timeline::new(&rec);
        // The screen hidden, a title over nothing.
        tl.set_muted(0, true).unwrap();
        tl.place(crate::layers::template("title-box").unwrap().item, None, 0).unwrap();
        let dir = dir("mov");
        let out = dir.join("title.mov");
        let progress = AtomicU32::new(0);
        let s = ExportSettings { fps: 5, ..ExportSettings::default() };
        let done = export_mov(rec.clone(), &tl, None, Arc::new(crate::layer_draw::NoMedia), &out, s, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames), (96, 60, 20), "to the end of the title");
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        assert!(!out.with_extension("mov.part").exists());
        let bytes = std::fs::read(&out).unwrap();
        let top: Vec<[u8; 4]> = crate::mov::boxes(&bytes).iter().map(|b| b.0).collect();
        assert_eq!(top, vec![*b"ftyp", *b"mdat", *b"moov"]);
        // A picture from the middle: clear round the title, the title solid.
        let (_, at, _) = crate::mov::boxes(&bytes)[1];
        let first = bytes.get(at..).unwrap();
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let pngs: Vec<usize> =
            (0..bytes.len().saturating_sub(8)).filter(|i| bytes[*i..].starts_with(&[0x89, b'P', b'N', b'G', 13, 10, 26, 10])).collect();
        assert_eq!(pngs.len(), 20);
        let mid = screengrabcraft_render::decode(&bytes[pngs[8]..]).unwrap();
        let clear = mid.pixels().chunks(4).filter(|p| p[3] == 0).count();
        let solid = mid.pixels().chunks(4).filter(|p| p[3] == 255).count();
        assert!(clear > 1000 && solid > 50, "{clear} {solid}");
        // Cancelled: nothing left behind.
        let gone = dir.join("gone.mov");
        assert!(export_mov(rec, &tl, None, Arc::new(crate::layer_draw::NoMedia), &gone, s, &AtomicU32::new(0), &AtomicBool::new(true)).is_err());
        assert!(!gone.exists() && !gone.with_extension("mov.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gif_is_made_of_the_edited_pictures_and_cancelling_leaves_nothing() {
        let rec = recording(3);
        let mut tl = Timeline::new(&rec);
        tl.cut(0, 1_000_000).unwrap();
        let dir = dir("gif");
        let out = dir.join("clip.gif");
        let progress = AtomicU32::new(0);
        let done = export_gif(
            rec.clone(),
            &tl,
            None,
            Arc::new(crate::layer_draw::NoMedia),
            &out,
            ExportSettings::default(),
            &progress,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!((done.width, done.height, done.frames), (96, 60, 20));
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        assert!(!out.with_extension("gif.part").exists());
        let gone = dir.join("gone.gif");
        assert!(
            export_gif(
                rec,
                &tl,
                None,
                Arc::new(crate::layer_draw::NoMedia),
                &gone,
                ExportSettings::default(),
                &AtomicU32::new(0),
                &AtomicBool::new(true)
            )
            .is_err()
        );
        assert!(!gone.exists() && !gone.with_extension("gif.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An animated PNG as a decoder plays it: each frame's picture and how long it's shown (ms),
    /// and how many times it plays (0: round and round).
    fn apng_played(bytes: &[u8]) -> (Vec<(Raster, u32)>, u32) {
        use image::AnimationDecoder;
        let plays = {
            // acTL: length, name, frames, plays.
            let at = bytes.windows(4).position(|w| w == b"acTL").unwrap();
            u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap())
        };
        let dec = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).unwrap().apng().unwrap();
        let frames = dec
            .into_frames()
            .map(|f| {
                let f = f.unwrap();
                let (num, den) = f.delay().numer_denom_ms();
                let img = f.into_buffer();
                (Raster::new(img.width(), img.height(), img.into_raw()).unwrap(), num / den.max(1))
            })
            .collect();
        (frames, plays)
    }

    #[test]
    fn an_animated_png_is_made_of_the_edited_pictures_and_cancelling_leaves_nothing() {
        let rec = recording(3);
        let mut tl = Timeline::new(&rec);
        tl.cut(0, 1_000_000).unwrap();
        let dir = dir("apng");
        let out = dir.join("clip.png");
        let progress = AtomicU32::new(0);
        let media: Arc<dyn MediaStore> = Arc::new(crate::layer_draw::NoMedia);
        let s = ExportSettings::default();
        let done = export_apng(rec.clone(), &tl, None, media.clone(), &out, s, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames), (96, 60, 20), "two seconds at ten a second");
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        assert!(!out.with_extension("png.part").exists());
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (frames, plays) = apng_played(&bytes);
        assert_eq!(plays, 0, "it plays round and round");
        assert_eq!(frames.len(), 20, "the box moves in every frame");
        assert!(frames.iter().all(|(_, ms)| *ms == 100), "a tenth of a second each");
        assert_eq!((frames[0].0.width(), frames[0].0.height()), (96, 60));
        // Full colour: the box's own purple, not a palette's nearest.
        assert!(frames[5].0.pixels().chunks(4).any(|p| p == [0x4E, 0x3C, 0xA8, 255]));

        // A still stretch is one frame shown for longer.
        let mut still = Timeline::new(&rec);
        still.set_muted(0, true).unwrap();
        still.place(crate::layers::template("title-box").unwrap().item, None, 0).unwrap();
        let titled = dir.join("title.png");
        let done = export_apng(rec.clone(), &still, None, media.clone(), &titled, s, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        let (frames, _) = apng_played(&std::fs::read(&titled).unwrap());
        assert!(frames.len() < done.frames as usize, "{} of {}", frames.len(), done.frames);
        assert_eq!(frames.iter().map(|f| u64::from(f.1)).sum::<u64>(), done.frames * 100, "no time lost");
        // See-through round the title, as a see-through movie is.
        let mid = &frames[frames.len() / 2].0;
        assert!(mid.pixels().chunks(4).filter(|p| p[3] == 0).count() > 1000);
        assert!(mid.pixels().chunks(4).any(|p| p[3] == 255));

        let gone = dir.join("gone.png");
        assert!(export_apng(rec.clone(), &tl, None, media.clone(), &gone, s, &AtomicU32::new(0), &AtomicBool::new(true)).is_err());
        assert!(!gone.exists() && !gone.with_extension("png.part").exists());
        let nowhere = dir.join("no such folder").join("clip.png");
        assert!(export_apng(rec, &tl, None, media, &nowhere, s, &AtomicU32::new(0), &AtomicBool::new(false)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A made-up screen: a window with a card that slides across and a bar that fills.
    fn showcase(secs: u64) -> Arc<Recording> {
        let (w, h) = (640u32, 360u32);
        let streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: w, height: h, channels: 0 }];
        let mut rec = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let fill = |pic: &mut Raster, x0: u32, y0: u32, x1: u32, y1: u32, c: [u8; 3]| {
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let i = ((y * w + x) * 4) as usize;
                    pic.pixels_mut()[i..i + 3].copy_from_slice(&c);
                }
            }
        };
        for t in 0..secs * 10 {
            let mut pic = Raster::filled(w, h, Color::rgb(0xE8, 0xEC, 0xF2)).unwrap();
            fill(&mut pic, 40, 30, 600, 330, [0xFF, 0xFF, 0xFF]);
            fill(&mut pic, 40, 30, 600, 62, [0x2B, 0x3A, 0x55]);
            for (i, c) in [[0xFF, 0x5F, 0x57], [0xFE, 0xBC, 0x2E], [0x28, 0xC8, 0x40]].into_iter().enumerate() {
                let x = 56 + i as u32 * 22;
                fill(&mut pic, x, 40, x + 12, 52, c);
            }
            let x = 60 + (t * 12 % 380) as u32;
            fill(&mut pic, x, 100, x + 140, 200, [0x4E, 0x3C, 0xA8]);
            fill(&mut pic, x + 16, 120, x + 110, 132, [0xFF, 0xFF, 0xFF]);
            fill(&mut pic, x + 16, 144, x + 80, 152, [0xC9, 0xC2, 0xEE]);
            let bar = 60 + (t * 520 / (secs * 10).max(1)) as u32;
            fill(&mut pic, 60, 270, 580, 290, [0xDD, 0xE2, 0xEA]);
            fill(&mut pic, 60, 270, bar, 290, [0x1F, 0x9D, 0x55]);
            rec.video_frame(0, t * 100_000, &pic).unwrap();
        }
        Arc::new(Recording::open(Box::new(rec.finish(secs * 1_000_000).unwrap())).unwrap())
    }

    /// An animated PNG from a made-up timeline, for the eye (SGC_SHOTS=<folder>).
    #[test]
    fn an_animated_png_for_the_eye() {
        let Ok(shots) = std::env::var("SGC_SHOTS") else { return };
        let rec = showcase(4);
        let mut tl = Timeline::new(&rec);
        tl.place(crate::layers::template("title-box").unwrap().item, None, 0).unwrap();
        let out = PathBuf::from(shots).join("export.apng");
        let s = ExportSettings::default();
        let done = export_apng(rec, &tl, None, Arc::new(crate::layer_draw::NoMedia), &out, s, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height), (640, 360));
        let (frames, plays) = apng_played(&std::fs::read(&out).unwrap());
        assert_eq!((frames.len(), plays), (40, 0));
    }

    /// A made-up picture with annotations' colours and a see-through corner.
    fn picture() -> Raster {
        let mut pic = Raster::filled(200, 120, Color::WHITE).unwrap();
        for y in 0..120usize {
            for x in 0..200usize {
                let i = (y * 200 + x) * 4;
                if (40..160).contains(&x) && (50..56).contains(&y) {
                    pic.pixels_mut()[i..i + 4].copy_from_slice(&[0xE5, 0x39, 0x35, 255]);
                } else if x < 20 && y < 20 {
                    pic.pixels_mut()[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        pic
    }

    #[test]
    fn a_picture_becomes_a_short_video_as_an_animated_png_or_gif() {
        use image::AnimationDecoder;
        let pic = picture();
        let dir = dir("still");

        let out = dir.join("picture.apng");
        let progress = AtomicU32::new(0);
        let done = export_picture(&pic, StillAs::Apng, 5_000_000, &out, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames, done.duration_us), (200, 120, 1, 5_000_000));
        assert_eq!(progress.load(Ordering::SeqCst), 1000);
        let (frames, plays) = apng_played(&std::fs::read(&out).unwrap());
        assert_eq!((frames.len(), plays), (1, 0));
        assert_eq!(frames[0].1, 5000, "shown for five seconds");
        assert_eq!(frames[0].0.pixels(), pic.pixels(), "the picture as it is, see-through corner and all");
        assert!(!out.with_extension("png.part").exists());

        let out = dir.join("picture.gif");
        let done = export_picture(&pic, StillAs::Gif, 3_000_000, &out, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.frames), (200, 120, 1));
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        let frames: Vec<_> = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).unwrap().into_frames().map(|f| f.unwrap()).collect();
        assert_eq!(frames.len(), 1);
        let (num, den) = frames[0].delay().numer_denom_ms();
        assert_eq!(num / den.max(1), 3000, "shown for three seconds");
        assert_eq!((frames[0].buffer().width(), frames[0].buffer().height()), (200, 120));
        assert!(!out.with_extension("gif.part").exists());

        // A big picture is made smaller; a long one shorter.
        let big = Raster::filled(3840, 2160, Color::rgb(0x4E, 0x3C, 0xA8)).unwrap();
        let out = dir.join("big.apng");
        let done = export_picture(&big, StillAs::Apng, u64::MAX, &out, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!((done.width, done.height, done.duration_us), (1920, 1080, STILL_MAX_US));

        // Nowhere to write, or cancelled: an error, never a panic, and nothing left behind.
        for made in [StillAs::Apng, StillAs::Gif, StillAs::Mp4(Codec::Av1)] {
            let nowhere = dir.join("no such folder").join("picture.out");
            assert!(export_picture(&pic, made, 1_000_000, &nowhere, &AtomicU32::new(0), &AtomicBool::new(false)).is_err(), "{made:?}");
            let gone = dir.join("gone.out");
            assert!(export_picture(&pic, made, 1_000_000, &gone, &AtomicU32::new(0), &AtomicBool::new(true)).is_err(), "{made:?}");
            assert!(!gone.exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_becomes_a_short_mp4() {
        let pic = picture();
        let dir = dir("still-mp4");
        let mut codecs = vec![Codec::Av1];
        if Codec::H264.available() {
            codecs.push(Codec::H264);
        }
        for codec in codecs {
            let out = dir.join(format!("picture-{codec:?}.mp4"));
            let progress = AtomicU32::new(0);
            let done = export_picture(&pic, StillAs::Mp4(codec), 2_000_000, &out, &progress, &AtomicBool::new(false)).unwrap();
            assert_eq!((done.width, done.height), (200, 120), "{codec:?}");
            assert_eq!(done.frames, 20, "two seconds at ten a second ({codec:?})");
            assert_eq!(progress.load(Ordering::SeqCst), 1000);
            let bytes = std::fs::read(&out).unwrap();
            let top = top_boxes(&bytes);
            assert!(["ftyp", "moov", "mdat"].iter().all(|b| top.iter().any(|t| t == b)), "{codec:?}: {top:?}");
            let has = |tag: &[u8]| bytes.windows(4).any(|w| w == tag);
            assert!(has(if codec == Codec::H264 { b"avc1" } else { b"av01" }), "{codec:?}");
            assert!(!out.with_extension("mp4.part").exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn just_the_sound_is_a_wav_of_the_edited_mix_and_cancelling_leaves_nothing() {
        let rec = recording(3);
        let mut tl = Timeline::new(&rec);
        tl.cut(0, 1_000_000).unwrap();
        let dir = dir("wav");
        let out = dir.join("sound.wav");
        let progress = AtomicU32::new(0);
        let none: Arc<dyn MediaStore> = Arc::new(crate::layer_draw::NoMedia);
        let done = export_wav(rec.clone(), &tl, none.clone(), &out, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.duration_us, progress.load(Ordering::SeqCst)), (2_000_000, 1000));
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 48_000);
        let data = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
        assert_eq!((data, bytes.len()), (96_000 * 4, 44 + 96_000 * 4), "two seconds of stereo");
        // What's in it is the edited mix: the tone as it was a second in.
        let mix = compose::mix(&rec, &tl, 1000, 1);
        let first = i16::from_le_bytes(bytes[44 + 4000..44 + 4002].try_into().unwrap());
        assert!((f32::from(first) / 32767.0 - mix[0]).abs() < 1e-3, "{first} {mix:?}");
        assert!(!out.with_extension("wav.part").exists());
        // Cancelled: nothing; nothing left to hear: an error.
        let gone = dir.join("gone.wav");
        assert!(export_wav(rec.clone(), &tl, none.clone(), &gone, &AtomicU32::new(0), &AtomicBool::new(true)).is_err());
        assert!(!gone.exists() && !gone.with_extension("wav.part").exists());
        tl.cut(0, 9_000_000).unwrap();
        assert!(export_wav(rec, &tl, none, &gone, &AtomicU32::new(0), &AtomicBool::new(false)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Windows' own AAC encoder: an M4A of just the sound.
    #[cfg(target_os = "windows")]
    #[test]
    fn on_windows_just_the_sound_is_an_m4a_made_with_its_own_encoder() {
        let rec = recording(3);
        let tl = Timeline::new(&rec);
        let dir = dir("m4a");
        let out = dir.join("sound.m4a");
        let progress = AtomicU32::new(0);
        let done = export_m4a(rec, &tl, Arc::new(crate::layer_draw::NoMedia), &out, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!((done.duration_us, progress.load(Ordering::SeqCst)), (3_000_000, 1000));
        let bytes = std::fs::read(&out).unwrap();
        let has = |tag: &[u8]| bytes.windows(4).any(|w| w == tag);
        assert!(has(b"ftyp") && has(b"moov") && has(b"mp4a"), "AAC sound in an MP4 box");
        assert!(!has(b"avc1"), "no pictures");
        assert!(!out.with_extension("m4a.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_best_codec_is_one_this_computer_can_make() {
        assert!(Codec::best().available());
        assert!(Codec::Av1.available());
        assert_eq!(Codec::H264.available(), cfg!(target_os = "windows"));
    }

    #[test]
    fn nothing_left_is_an_error_not_an_empty_file() {
        let rec = recording(1);
        let mut tl = Timeline::new(&rec);
        tl.cut(0, 5_000_000).unwrap();
        let out = std::env::temp_dir().join("sgc-nothing.mp4");
        assert!(export(rec, &tl, &out, ExportSettings::default(), &AtomicU32::new(0), &AtomicBool::new(false)).is_err());
        assert!(!out.exists());
    }
}

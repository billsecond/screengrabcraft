//! Shows the video following the pointer: makes a short made-up recording (a drawn app: a form
//! typed into, a button that opens a dialog across the screen, a menu in the far corner, and a
//! pointer working through it), runs the real `video.followPointer` command on it, and writes
//! what the real composer makes of it as an animated GIF (and, given a second path, an MP4):
//! `cargo run --release -p screengrabcraft-engine --example follow_pointer -- out.gif [out.mp4]`.
//!
//! Nothing here is anyone's real screen: every picture is drawn in code.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};

use screengrabcraft_engine::VideoSession;
use screengrabcraft_media::compose::Composer;
use screengrabcraft_media::pointer::{LEFT, SHOWING, Sample};
use screengrabcraft_media::recording::{Header, Recording, RecordingWriter, StreamInfo, StreamKind};
use screengrabcraft_model::{Color, Document, Kind, Raster, Rect, Shape, Style};
use serde_json::json;

type Error = Box<dyn std::error::Error>;

/// The screen's size, and how long the recording is.
const W: u32 = 960;
const H: u32 = 540;
const LEN: u64 = 19_500_000;
/// The GIF's pictures a second.
const GIF_FPS: u64 = 25;

/// A second, in µs.
const fn s(tenths: u64) -> u64 {
    tenths * 100_000
}

/// Where the pointer goes: it rests, then moves (leaving, arriving, where to), eased.
const MOVES: [(u64, u64, f32, f32); 7] = [
    (s(15), s(22), 330.0, 196.0),   // to the Name box
    (s(48), s(53), 330.0, 256.0),   // down to the Email box
    (s(74), s(79), 262.0, 330.0),   // to Save
    (s(86), s(90), 790.0, 318.0),   // across to the dialog's OK
    (s(150), s(158), 896.0, 64.0),  // up to Share, in the far corner
    (s(164), s(170), 880.0, 108.0), // down its menu
    (s(171), s(176), 880.0, 140.0),
];
/// Where it clicks.
const CLICKS: [u64; 6] = [s(24), s(54), s(81), s(99), s(161), s(178)];
const START: (f32, f32) = (480.0, 300.0);

fn pointer_at(t: u64) -> (f32, f32) {
    let mut at = START;
    for &(a, b, x, y) in &MOVES {
        if t >= b {
            at = (x, y);
            continue;
        }
        if t > a {
            let f = (t - a) as f32 / (b - a) as f32;
            let e = f * f * (3.0 - 2.0 * f);
            at = (at.0 + (x - at.0) * e, at.1 + (y - at.1) * e);
        }
        break;
    }
    // A hand is never quite still.
    let k = t as f32 / 1e6;
    (at.0 + (k * 7.1).sin() * 0.9 + (k * 3.3).cos() * 0.6, at.1 + (k * 5.3).cos() * 0.8)
}

fn fill(px: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3]) {
    for y in y0.max(0)..y1.min(H as i32) {
        for x in x0.max(0)..x1.min(W as i32) {
            let i = (y as usize * W as usize + x as usize) * 4;
            if let Some(p) = px.get_mut(i..i + 4) {
                p.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
}

/// A box with a thin border.
fn boxed(px: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32, inside: [u8; 3], border: [u8; 3]) {
    fill(px, x0, y0, x1, y1, border);
    fill(px, x0 + 1, y0 + 1, x1 - 1, y1 - 1, inside);
}

/// Words on the picture.
fn words(d: &mut Document, x: f32, y: f32, text: &str, size: f32, colour: Color, bold: bool) -> Result<(), Error> {
    if text.is_empty() {
        return Ok(());
    }
    let style = Style { text_color: colour, font_size: size, bold, fill: Color::TRANSPARENT, ..Kind::Text.default_style() };
    d.add(Shape::Text { rect: Rect::new(x, y, 420.0, size * 1.8), text: text.to_string() }, style)?;
    Ok(())
}

/// What's typed by `t`: the letters of `text` from `from` to `to`.
fn typed(text: &str, t: u64, from: u64, to: u64) -> String {
    if t <= from {
        return String::new();
    }
    let n = text.chars().count() as u64;
    let k = ((t - from).saturating_mul(n) / (to - from).max(1)).min(n);
    text.chars().take(k as usize).collect()
}

/// The made-up screen at `t`: a contacts app on a desktop.
fn screen_at(t: u64) -> Result<Raster, Error> {
    let mut px = vec![0u8; (W * H * 4) as usize];
    let (ink, muted, line, white) = ([0x22, 0x26, 0x30], [0x6B, 0x72, 0x80], [0xD5, 0xD9, 0xE0], [0xFF, 0xFF, 0xFF]);
    let blue = [0x2F, 0x6F, 0xEB];
    // The desktop, the window and its title bar, the sidebar and its list.
    fill(&mut px, 0, 0, W as i32, H as i32, [0x9C, 0xB4, 0xCC]);
    fill(&mut px, 24, 20, 936, 520, [0xF6, 0xF7, 0xF9]);
    fill(&mut px, 24, 20, 936, 48, [0x2B, 0x2F, 0x3A]);
    fill(&mut px, 24, 48, 200, 520, [0xEC, 0xEE, 0xF2]);
    for k in 0..8 {
        let y = 70 + k * 40;
        fill(&mut px, 40, y, 68, y + 28, [0xB8, 0xC4, 0xD6]);
        fill(&mut px, 78, y + 6, 176 - (k * 13) % 40, y + 12, [0x9A, 0xA3, 0xB2]);
        fill(&mut px, 78, y + 17, 140 - (k * 7) % 30, y + 22, [0xC3, 0xC9, 0xD3]);
    }
    // The toolbar: Share in the far corner.
    boxed(&mut px, 852, 54, 926, 80, white, line);
    // The form.
    boxed(&mut px, 232, 180, 600, 214, white, if (s(24)..s(54)).contains(&t) { blue } else { line });
    boxed(&mut px, 232, 240, 600, 274, white, if (s(54)..s(81)).contains(&t) { blue } else { line });
    fill(&mut px, 232, 312, 330, 346, blue);
    // A dialog opens across the screen when Save is clicked, until OK is.
    let dialog = (s(82)..s(100)).contains(&t);
    if dialog {
        fill(&mut px, 0, 0, W as i32, H as i32, [0x7E, 0x88, 0x96]);
        boxed(&mut px, 610, 210, 900, 350, white, [0xB0, 0xB6, 0xC0]);
        fill(&mut px, 760, 300, 860, 334, blue);
        fill(&mut px, 640, 236, 668, 264, [0x2E, 0xA0, 0x5A]);
    }
    // Share's menu.
    let menu = t >= s(162);
    if menu {
        boxed(&mut px, 790, 84, 926, 170, white, line);
        if t < s(178) {
            let row = if t < s(170) { 96 } else { 128 };
            fill(&mut px, 792, row, 924, row + 26, [0xE4, 0xEC, 0xFD]);
        }
    }
    let mut d = Document::new(Raster::new(W, H, px)?);
    let white_c = Color::rgb(0xFF, 0xFF, 0xFF);
    let ink_c = Color::rgb(ink[0], ink[1], ink[2]);
    let muted_c = Color::rgb(muted[0], muted[1], muted[2]);
    words(&mut d, 36.0, 22.0, "Contacts", 14.0, white_c, true)?;
    words(&mut d, 226.0, 64.0, "New contact", 22.0, ink_c, true)?;
    words(&mut d, 226.0, 152.0, "Name", 13.0, muted_c, false)?;
    words(&mut d, 226.0, 212.0, "Email", 13.0, muted_c, false)?;
    words(&mut d, 238.0, 184.0, &typed("Ada Lovelace", t, s(26), s(44)), 15.0, ink_c, false)?;
    words(&mut d, 238.0, 244.0, &typed("ada@example.com", t, s(56), s(72)), 15.0, ink_c, false)?;
    words(&mut d, 256.0, 316.0, "Save", 15.0, white_c, true)?;
    words(&mut d, 866.0, 58.0, "Share", 13.0, ink_c, false)?;
    if dialog {
        words(&mut d, 676.0, 234.0, "Contact saved", 17.0, ink_c, true)?;
        words(&mut d, 640.0, 270.0, "Ada Lovelace was added.", 13.0, muted_c, false)?;
        words(&mut d, 795.0, 304.0, "OK", 15.0, white_c, true)?;
    }
    if menu {
        words(&mut d, 800.0, 98.0, "Copy link", 13.0, ink_c, false)?;
        words(&mut d, 800.0, 130.0, "Send by email", 13.0, ink_c, false)?;
    }
    screengrabcraft_render::draw::render(&d).ok_or_else(|| "the screen couldn't be drawn".into())
}

/// The made-up recording: the screen ten times a second, the pointer every 16 ms.
fn recording() -> Result<Recording, Error> {
    let streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: W, height: H, channels: 0 }];
    let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams })?;
    for k in 0..=LEN / 100_000 {
        w.video_frame(0, k * 100_000, &screen_at(k * 100_000)?)?;
    }
    for k in 0..=LEN / 16_000 {
        let t = k * 16_000;
        let (x, y) = pointer_at(t);
        let down = CLICKS.iter().any(|c| (*c..c + 96_000).contains(&t));
        w.pointer(&Sample { t, x, y, flags: SHOWING | if down { LEFT } else { 0 }, shape: 0 })?;
    }
    Ok(Recording::open(Box::new(w.finish(LEN)?))?)
}

fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().collect();
    let gif_path = std::path::PathBuf::from(args.get(1).cloned().unwrap_or_else(|| "follow-pointer.gif".to_string()));
    let rec = Arc::new(recording()?);
    let mut session = VideoSession::new(&rec);
    let made = session.execute("video.followPointer", &json!({}))?;
    println!("video.followPointer: {made}");
    for l in session.timeline.layers.iter() {
        for i in &l.items {
            println!("  {}: {:.2} s to {:.2} s, {} keyframes", l.name, i.at as f64 / 1e6, i.end() as f64 / 1e6, i.keys.len());
        }
    }
    let timeline = session.timeline.clone();
    // Through the composer, as a video is made, a picture every 25th of a second.
    let file = std::io::BufWriter::new(std::fs::File::create(&gif_path)?);
    let mut gif = screengrabcraft_render::anim::GifWriter::new(file, W, H)?;
    let mut composer = Composer::new(rec.clone(), &timeline, W, H);
    let frames = LEN * GIF_FPS / 1_000_000;
    let delay = (1000 / GIF_FPS) as u32;
    for f in 0..frames {
        gif.push(composer.frame(&timeline, f * 1_000_000 / GIF_FPS), if f == 0 { 0 } else { delay })?;
    }
    let (file, _) = gif.finish(delay)?;
    drop(file.into_inner().map_err(|e| e.into_error())?);
    println!("{}: {} pictures, {} bytes", gif_path.display(), frames, std::fs::metadata(&gif_path)?.len());
    if let Some(mp4) = args.get(2) {
        let out = std::path::PathBuf::from(mp4);
        let done = screengrabcraft_media::export::export(
            rec,
            &timeline,
            &out,
            screengrabcraft_media::export::ExportSettings::default(),
            &AtomicU32::new(0),
            &AtomicBool::new(false),
        )?;
        println!("{}: {} x {}, {} pictures, {} bytes", out.display(), done.width, done.height, done.frames, done.bytes);
    }
    Ok(())
}

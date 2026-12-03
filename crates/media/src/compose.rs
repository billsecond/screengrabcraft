//! What the edited video shows and plays at a moment: the screen's picture with the camera's
//! on top in a corner and the captions at the bottom ([`Composer`]), and the sound tracks mixed
//! ([`mix`]).

use std::sync::Arc;

use screengrabcraft_model::Raster;

use crate::captions::{self, Cue, Speaker};
use crate::recording::{FrameEntry, Recording, ScreenDecoder, StreamKind};
use crate::timeline::{Blend, CameraShape, Corner, Timeline};

/// Samples a second.
pub const RATE: u64 = 48_000;

/// A camera picture older than this (µs) isn't shown: the camera had stopped sending, and a
/// picture frozen in a corner would be wrong.
const CAMERA_STALE_US: u64 = 2_000_000;

/// µs to a sample number at 48 kHz.
pub fn to_samples(us: u64) -> u64 {
    us.saturating_mul(6) / 125
}

/// A sample number at 48 kHz to µs.
pub fn to_us(samples: u64) -> u64 {
    samples.saturating_mul(125) / 6
}

/// A track of one of the video's recordings: which recording (0: its own), which track of it.
type TrackKey = (u32, u8);

/// Builds the edited video's pictures, one moment at a time. Playing forward is cheap: only
/// what changed since the last picture is read.
pub struct Composer {
    /// The video's own recording (the others are the timeline's, see
    /// [`crate::timeline::Timeline::sources`]).
    rec: Arc<Recording>,
    /// Each screen's pictures as they're built, by its recording and track.
    screens: std::collections::BTreeMap<TrackKey, ScreenDecoder>,
    /// A screen's other clip while a transition turns one into the other (decoded on its own,
    /// so the one playing goes on forward).
    screen_other: std::collections::BTreeMap<TrackKey, ScreenDecoder>,
    /// A screen decoded on its own again for the moments frozen regions hold (so the one
    /// playing goes on forward), and the pictures of the last few such moments.
    screen_held: std::collections::BTreeMap<TrackKey, ScreenDecoder>,
    held: Vec<(TrackKey, u64, Raster)>,
    /// Each camera's last picture decoded, and which it was (and the other clip's, in a
    /// transition), by its recording and stream.
    camera_frames: std::collections::BTreeMap<(TrackKey, bool), (usize, Raster)>,
    /// Captions drawn on the picture (in timeline time), if any.
    captions: Option<Arc<Vec<Cue>>>,
    /// The media bin's pictures, for the layers' items.
    media: Arc<dyn crate::layer_draw::MediaStore>,
    /// The arrow drawn for a pointer the recording has no picture of.
    arrow: Option<crate::pointer::Shape>,
    /// The pointers of other looks drawn in code, to draw in place of the recorded one.
    looks: Vec<(crate::pointer::Kind, crate::pointer::Shape)>,
    texts: crate::layer_draw::TextCache,
    pictures: crate::layer_draw::PictureCache,
    pub width: u32,
    pub height: u32,
    /// Whether the zooms are shown (they are left out while one is being placed, so the whole
    /// screen shows with its frame).
    pub zoom: bool,
    /// Nothing where there's nothing (no screen shown, the camera's background taken away):
    /// see-through there rather than black, for a see-through video.
    pub see_through: bool,
}

impl Composer {
    /// `width × height` is the video's size (the screen's, or smaller). The timeline's other
    /// recordings are found in the timeline each picture is made with.
    pub fn new(rec: Arc<Recording>, _timeline: &Timeline, width: u32, height: u32) -> Composer {
        Composer {
            rec,
            screens: Default::default(),
            screen_held: Default::default(),
            held: Vec::new(),
            screen_other: Default::default(),
            camera_frames: Default::default(),
            captions: None,
            media: Arc::new(crate::layer_draw::NoMedia),
            arrow: crate::pointer::arrow(),
            looks: crate::pointer::Kind::ALL.iter().filter_map(|k| crate::pointer::drawn(*k).map(|s| (*k, s))).collect(),
            texts: Default::default(),
            pictures: Default::default(),
            width: width.max(2),
            height: height.max(2),
            zoom: true,
            see_through: false,
        }
    }

    /// The media bin's pictures, for the layers' media items (without them, only their words and
    /// transitions are drawn).
    pub fn set_media(&mut self, media: Arc<dyn crate::layer_draw::MediaStore>) {
        self.media = media;
    }

    /// The picture at timeline time `t` µs. A hidden track (`muted`) isn't in it: without the
    /// screen the camera is the picture.
    pub fn frame(&mut self, timeline: &Timeline, t: u64) -> Raster {
        let (w, h) = (self.width, self.height);
        let empty = if self.see_through { screengrabcraft_model::Color::TRANSPARENT } else { screengrabcraft_model::Color::BLACK };
        let black = || Raster::filled(w, h, empty).unwrap_or_else(|_| Raster::single(empty));
        let shown = |i: usize| timeline.tracks.get(i).is_some_and(|tr| !tr.muted);
        // The screen shown: the top-most playing then, from its recording (one not read is black).
        let screen = timeline.shown_screen(t);
        let screen_key: Option<TrackKey> = screen.and_then(|i| timeline.tracks.get(i)).map(|tr| (tr.source, tr.stream));
        let screen_rec = screen_key.and_then(|(s, _)| timeline.recording_arc(&self.rec, s));
        let screen_shown = screen.is_some();
        // The look of the clips playing (their colours, their crops).
        let look_of = |i: usize| -> crate::timeline::ClipLook {
            timeline.clip_at(i, t).and_then(|k| timeline.tracks.get(i)?.clips.get(k)).map(|c| c.look).unwrap_or_default()
        };
        let screen_look = screen.map(look_of).unwrap_or_default();
        // The part of the screen shown: what its clip's crop leaves, and of that a zoom's (unless
        // zooms are left out, one being placed).
        let zoom = if self.zoom { crate::zoom::view_at(timeline, t) } else { crate::zoom::View::WHOLE };
        let view = within(screen_look.view(), zoom);
        // With motion blur, a zoom going in, out or along is the screen shown at each moment of
        // the shutter, the pictures averaged.
        let views: Vec<crate::zoom::View> = if self.zoom && timeline.motion_blur.on {
            let all: Vec<_> =
                timeline.motion_blur.moments(t).into_iter().map(|s| within(screen_look.view(), crate::zoom::view_at(timeline, s))).collect();
            let moving = all.windows(2).any(|p| p.first().zip(p.get(1)).is_some_and(|(a, b)| differs(*a, *b, w, h)));
            if moving { all } else { vec![view] }
        } else {
            vec![view]
        };
        let fit = |pic: Raster| {
            if views.len() > 1 {
                let each: Vec<Raster> = views.iter().filter_map(|v| zoomed(&pic, *v, w, h)).collect();
                average(&each)
            } else if !view.is_whole() {
                zoomed(&pic, view, w, h)
            } else if (pic.width(), pic.height()) == (w, h) {
                Some(pic)
            } else {
                scale(&pic, w, h)
            }
        };
        // The regions frozen now: each the part of the screen it holds, as it was at its start.
        let frozen = if screen_shown { self.frozen(timeline, t, screen, screen_key, screen_rec.as_ref()) } else { Vec::new() };
        let mut out = match (screen, screen_key, &screen_rec) {
            (Some(i), Some(key), Some(rec)) => {
                let dec = self.screens.entry(key).or_insert_with(|| ScreenDecoder::new(key.1));
                let pic = timeline
                    .source_time(i, t)
                    .and_then(|src| dec.frame_at(rec, src))
                    .map(|p| hold_regions(p, &frozen))
                    .and_then(fit)
                    .unwrap_or_else(black);
                // In a transition between two of its clips, the other one's picture with it: the
                // one going before the cut, the one coming after it.
                match timeline.blend_at(i, t) {
                    Some(b) => {
                        let other = self.screen_other.entry(key).or_insert_with(|| ScreenDecoder::new(key.1));
                        let coming_plays = t >= b.cut;
                        let src = if coming_plays { b.going } else { b.coming };
                        match other.frame_at(rec, src).and_then(fit) {
                            Some(o) if coming_plays => blend_pictures(&o, &pic, b.kind, b.p),
                            Some(o) => blend_pictures(&pic, &o, b.kind, b.p),
                            None => pic,
                        }
                    }
                    None => pic,
                }
            }
            _ => black(),
        };
        if screen_shown {
            adjust_colours(&mut out, screen_look);
        }
        // The mouse pointer on the screen, as it was then (larger, smoothed, its clicks ringed),
        // zoomed with it: the pointer of the recording whose screen shows, at its time. (Hidden
        // and redrawn stretches are the video's own recording's.)
        if screen_shown
            && let (Some(i), Some((source, stream)), Some(rec)) = (screen, screen_key, &screen_rec)
            && let Some(src) = timeline.source_time(i, t)
            && !(source == 0 && timeline.pointer_hidden_at(src))
            && let Some(s) = rec.stream(stream)
        {
            let (left, top, vw, _) = view.pixels(s.width, s.height);
            let f = w as f32 / vw.max(1.0);
            let instead = self.looks.iter().find(|(k, _)| *k == timeline.pointer.kind).map(|(_, s)| s);
            let paths: &[crate::pointer::Path] = if source == 0 { &timeline.pointer_paths } else { &[] };
            crate::pointer::draw_view(&mut out, &rec.pointer, timeline.pointer, src, (f, left, top), self.arrow.as_ref(), instead, paths);
        }
        // The screen framed: smaller on its background, rounded, a device round it (not while a
        // zoom is being placed: then the whole screen fills the picture, as its frame is drawn on it).
        if screen_shown && self.zoom && !timeline.frame.is_plain() {
            out = crate::frame::frame_screen(out, &timeline.frame);
        }
        // The cameras over it, the first one first. Without the screen the first camera shown
        // fills the picture, the others over it in their places. The first camera of another
        // recording sits where the first one does.
        let main = timeline.main_camera();
        let mut filled = screen_shown;
        for i in timeline.camera_tracks() {
            let Some(key) = timeline.tracks.get(i).filter(|_| shown(i)).map(|tr| (tr.source, tr.stream)) else { continue };
            let Some(crec) = timeline.recording_arc(&self.rec, key.0) else { continue };
            let Some(src) = timeline.source_time(i, t) else { continue };
            let Some(cam) = self.camera_at(&crec, key, src, false) else { continue };
            let cam = self.camera_blended(timeline, &crec, i, t, key, cam);
            let cam = with_look(cam, look_of(i));
            if !timeline.is_lead_camera(i) {
                // Another camera: in its own place, as it is (mirrored if it's to be).
                let layout = timeline.camera_layout(i).unwrap_or_default();
                let cam = if layout.mirror { screengrabcraft_render::effects::flip(&cam, true).unwrap_or(cam) } else { cam };
                if filled {
                    overlay_picture(&mut out, &cam, &layout);
                } else {
                    fill_camera(&mut out, &cam);
                }
                filled = true;
                continue;
            }
            filled = true;
            // Mirrored: flipped left to right, as the owner sees themself (the background learnt
            // flipped with it, so it still lines up).
            let mirror = timeline.camera.mirror;
            let cam = if mirror { screengrabcraft_render::effects::flip(&cam, true).unwrap_or(cam) } else { cam };
            let plate = crec.plate();
            let plate = if mirror { plate.map(|p| Arc::new(p.flipped())) } else { plate };
            // A picture of the media bin behind the person, if that's what shows there.
            let picture = match timeline.camera.behind {
                crate::timeline::Behind::Picture(id) if timeline.camera.remove != crate::keyer::Remove::Nothing => self.media.picture(id, 0),
                _ => None,
            };
            // (The camera full screen is the first camera's, in its own recording's time.)
            if screen_shown && main == Some(i) && timeline.camera_full_at(src) {
                // Swapped: the camera fills the picture, the screen in the camera's place (what's
                // put behind the person shown there too, if anything is).
                let screen = std::mem::replace(&mut out, black());
                if timeline.camera.behind == crate::timeline::Behind::Screen {
                    fill_camera(&mut out, &cam);
                } else {
                    fill_camera_keyed(&mut out, &cam, &timeline.camera, plate.as_deref(), picture.as_deref());
                }
                let mut layout = timeline.camera;
                if layout.shape == CameraShape::Circle {
                    layout.shape = CameraShape::Rounded;
                }
                overlay_picture(&mut out, &screen, &layout);
            } else if screen_shown {
                overlay_camera_keyed(&mut out, &cam, timeline, plate.as_deref(), picture.as_deref());
            } else {
                // Recorded (or shown) without the screen: the camera is the picture (what's
                // taken away from it is black, unless something's put behind).
                fill_camera_keyed(&mut out, &cam, &timeline.camera, plate.as_deref(), picture.as_deref());
                // For a see-through video, what's taken away (with nothing behind) is see-through.
                if self.see_through && timeline.camera.behind == crate::timeline::Behind::Screen {
                    clear_taken_away(&mut out, &cam, &timeline.camera, plate.as_deref());
                }
            }
        }
        // The layers over it (media, titles, overlays, transitions), the shortcuts pressed, the
        // captions over them.
        let blur = timeline.motion_blur.span();
        crate::layer_draw::draw_layers_at(&mut out, timeline, self.media.as_ref(), t, blur, &mut self.texts, &mut self.pictures);
        if timeline.keys.show
            && let Some((keys, alpha)) = crate::keys::showing(&self.rec.keys, timeline, t)
        {
            crate::keys::draw(&mut out, keys, timeline.keys, alpha);
        }
        if let Some(cues) = &self.captions {
            draw_captions_at(&mut out, &captions::showing(cues, t), timeline.captions.words.then_some(t));
        }
        // The watermark over everything.
        crate::watermark::draw(&mut out, timeline, self.media.as_ref());
        out
    }

    /// Captions to draw on the pictures (in timeline time, see
    /// [`captions::Captions::on_timeline`]), or none.
    pub fn set_captions(&mut self, cues: Option<Arc<Vec<Cue>>>) {
        self.captions = cues;
    }

    /// The frozen regions showing at `t`: for each, where it goes on the screen's own picture (its
    /// pixels) and what it holds there, the screen shown (track `screen`, `key` of recording
    /// `rec`) as it was at the region's start.
    fn frozen(
        &mut self,
        timeline: &Timeline,
        t: u64,
        screen: Option<usize>,
        key: Option<TrackKey>,
        rec: Option<&Arc<Recording>>,
    ) -> Vec<(u32, u32, Raster)> {
        use crate::layers::{LayerKind, What};
        let (Some(i), Some(key), Some(rec)) = (screen, key, rec) else { return Vec::new() };
        let regions: Vec<(u64, screengrabcraft_model::Rect)> = timeline
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Picture && !l.hidden)
            .filter_map(|l| l.items.iter().find(|it| it.at <= t && t < it.end()))
            .filter_map(|it| match it.what {
                What::Freeze { h } => Some((it.at, crate::layer_draw::freeze_rect(it.place_at(t), h))),
                _ => None,
            })
            .take(8)
            .collect();
        let mut out = Vec::new();
        for (at, r) in regions {
            let Some(src) = timeline.source_time(i, at) else { continue };
            if !self.held.iter().any(|(k, s, _)| *k == key && *s == src) {
                let dec = self.screen_held.entry(key).or_insert_with(|| ScreenDecoder::new(key.1));
                let Some(pic) = dec.frame_at(rec, src) else { continue };
                // A few moments kept: regions held from different moments showing together.
                if self.held.len() >= 3 {
                    self.held.remove(0);
                }
                self.held.push((key, src, pic));
            }
            let Some((_, _, pic)) = self.held.iter().find(|(k, s, _)| *k == key && *s == src) else { continue };
            let (pw, ph) = (pic.width() as f32, pic.height() as f32);
            let (x, y) = ((r.x * pw).floor().max(0.0) as u32, (r.y * ph).floor().max(0.0) as u32);
            let (w, h) = ((r.w * pw).ceil().max(1.0) as u32, (r.h * ph).ceil().max(1.0) as u32);
            if let Some(part) = pic.crop(x, y, w, h) {
                out.push((x, y, part));
            }
        }
        out
    }

    /// Camera track `i`'s picture `cam` at `t`, in a transition between two of its clips the other
    /// one's picture blended in.
    fn camera_blended(&mut self, timeline: &Timeline, rec: &Recording, i: usize, t: u64, key: TrackKey, cam: Raster) -> Raster {
        let Some(b) = timeline.blend_at(i, t) else { return cam };
        let coming_plays = t >= b.cut;
        match self.camera_at(rec, key, if coming_plays { b.going } else { b.coming }, true) {
            Some(o) if coming_plays => blend_pictures(&o, &cam, b.kind, b.p),
            Some(o) => blend_pictures(&cam, &o, b.kind, b.p),
            None => cam,
        }
    }

    /// A camera's picture at `src` (track `key`, of recording `rec`): the last one up to then,
    /// unless the camera had stopped sending (none for over two seconds), when there's none.
    fn camera_at(&mut self, rec: &Recording, key: TrackKey, src: u64, other: bool) -> Option<Raster> {
        let frames: &[FrameEntry] = rec.frames(key.1);
        let i = frames.partition_point(|f| f.pts <= src).checked_sub(1)?;
        if frames.get(i).is_some_and(|f| src.saturating_sub(f.pts) > CAMERA_STALE_US) {
            return None;
        }
        if let Some((at, pic)) = self.camera_frames.get(&(key, other))
            && *at == i
        {
            return Some(pic.clone());
        }
        let jpeg = rec.jpeg(frames.get(i)?).ok()?;
        let pic = screengrabcraft_render::decode(&jpeg).ok()?;
        self.camera_frames.insert((key, other), (i, pic.clone()));
        Some(pic)
    }
}

/// A camera's picture with its clip's crop and colours.
fn with_look(cam: Raster, look: crate::timeline::ClipLook) -> Raster {
    if look.is_plain() {
        return cam;
    }
    let mut c = if look.crop == [0; 4] { cam } else { zoomed(&cam, look.view(), cam.width(), cam.height()).unwrap_or(cam) };
    adjust_colours(&mut c, look);
    c
}

/// The screen's picture with each frozen region's part (see [`Composer::frozen`]) laid where it
/// was.
fn hold_regions(mut pic: Raster, frozen: &[(u32, u32, Raster)]) -> Raster {
    for (x, y, part) in frozen {
        paste(&mut pic, part, *x, *y);
    }
    pic
}

/// `part` copied onto `out` with its top left at `(x, y)`, as much of it as fits.
fn paste(out: &mut Raster, part: &Raster, x: u32, y: u32) {
    let (ow, oh) = (out.width() as usize, out.height() as usize);
    let (x, y, pw) = (x as usize, y as usize, part.width() as usize);
    let w = pw.min(ow.saturating_sub(x));
    let h = (part.height() as usize).min(oh.saturating_sub(y));
    let src = part.pixels();
    let dst = out.pixels_mut();
    for row in 0..h {
        let (d, s) = (((y + row) * ow + x) * 4, row * pw * 4);
        if let (Some(d), Some(s)) = (dst.get_mut(d..d + w * 4), src.get(s..s + w * 4)) {
            d.copy_from_slice(s);
        }
    }
}

/// The picture `p` of the way (0 to 1) through a transition from `going` to `coming` (made the
/// size of `going` if it isn't).
pub fn blend_pictures(going: &Raster, coming: &Raster, kind: Blend, p: f32) -> Raster {
    let (w, h) = (going.width(), going.height());
    let resized;
    let coming = if (coming.width(), coming.height()) == (w, h) {
        coming
    } else {
        match scale(coming, w, h) {
            Some(c) => {
                resized = c;
                &resized
            }
            None => return going.clone(),
        }
    };
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 1.0 };
    // Slow at its ends.
    let e = p * p * (3.0 - 2.0 * p);
    let (a, b) = (going.pixels(), coming.pixels());
    let (wf, hf) = (w as f32, h as f32);
    // How much of the coming picture a pixel shows: 0 to 1, soft over a few pixels at an edge.
    let soft = (wf.max(hf) * 0.012).max(1.0);
    let edge = |d: f32| (d / soft + 0.5).clamp(0.0, 1.0);
    let (cx, cy, reach) = (wf / 2.0, hf / 2.0, (wf * wf + hf * hf).sqrt() / 2.0 + soft);
    let mut out = Vec::with_capacity(a.len());
    let pixel = |px: &[u8], x: i64, y: i64| -> [u8; 4] {
        let (x, y) = (x.clamp(0, i64::from(w) - 1) as usize, y.clamp(0, i64::from(h) - 1) as usize);
        let i = (y * w as usize + x) * 4;
        match px.get(i..i + 4) {
            Some(&[r, g, bl, al]) => [r, g, bl, al],
            _ => [0, 0, 0, 255],
        }
    };
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (xi, yi) = (i64::from(x), i64::from(y));
            let mix = |k: f32| -> [u8; 4] {
                let (s, t) = (pixel(a, xi, yi), pixel(b, xi, yi));
                std::array::from_fn(|c| (f32::from(s[c]) * (1.0 - k) + f32::from(t[c]) * k).round() as u8)
            };
            let px = match kind {
                Blend::CrossFade => mix(e),
                Blend::DipBlack => {
                    let (s, k) = if p < 0.5 { (pixel(a, xi, yi), 1.0 - 2.0 * p) } else { (pixel(b, xi, yi), 2.0 * p - 1.0) };
                    [(f32::from(s[0]) * k) as u8, (f32::from(s[1]) * k) as u8, (f32::from(s[2]) * k) as u8, s[3]]
                }
                Blend::WipeLeft => mix(edge(fx - wf * (1.0 - e))),
                Blend::WipeRight => mix(edge(wf * e - fx)),
                Blend::WipeUp => mix(edge(fy - hf * (1.0 - e))),
                Blend::WipeDown => mix(edge(hf * e - fy)),
                Blend::Push => {
                    let shift = (wf * e).round() as i64;
                    let split = i64::from(w) - shift;
                    if xi < split { pixel(a, xi + shift, yi) } else { pixel(b, xi - split, yi) }
                }
                Blend::Circle => {
                    let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                    mix(edge(reach * e - d))
                }
            };
            out.extend_from_slice(&px);
        }
    }
    Raster::new(w, h, out).unwrap_or_else(|_| going.clone())
}

/// The size a video of this picture is made at: no larger than `max_w × max_h`, sides even.
pub fn fit(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let f = (f64::from(max_w) / f64::from(width.max(1))).min(f64::from(max_h) / f64::from(height.max(1))).min(1.0);
    let even = |v: f64| (((v.round() as u32).max(16)) / 2) * 2;
    (even(f64::from(width) * f), even(f64::from(height) * f))
}

/// The part `view` of `src`, made `w × h`: averaged where it's made smaller, smoothly blended
/// between pixels where it's made larger (a close zoom isn't blocky).
pub fn zoomed(src: &Raster, view: crate::zoom::View, w: u32, h: u32) -> Option<Raster> {
    let (sw, sh) = (src.width(), src.height());
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return None;
    }
    let (left, top, vw, vh) = view.pixels(sw, sh);
    if vw >= w as f32 && vh >= h as f32 {
        // Made smaller: each new pixel the average of exactly the part of the view it covers,
        // from where the view begins (not the whole pixel before it), so a zoom easing in or out
        // or gliding along keeps letters even and moves smoothly rather than a pixel at a time.
        return resample(src, (left, top, vw, vh), w as usize, h as usize);
    }
    let px = src.pixels();
    let (fx, fy) = (vw / w as f32, vh / h as f32);
    let at = |x: usize, y: usize| -> [f32; 4] {
        let i = (y * sw as usize + x) * 4;
        match px.get(i..i + 4) {
            Some(&[r, g, b, a]) => [f32::from(r), f32::from(g), f32::from(b), f32::from(a)],
            _ => [0.0; 4],
        }
    };
    let (mx, my) = (sw as usize - 1, sh as usize - 1);
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for oy in 0..h {
        let sy = (top + (oy as f32 + 0.5) * fy - 0.5).clamp(0.0, my as f32);
        let (y0, ty) = (sy.floor() as usize, sy - sy.floor());
        let y1 = (y0 + 1).min(my);
        for ox in 0..w {
            let sx = (left + (ox as f32 + 0.5) * fx - 0.5).clamp(0.0, mx as f32);
            let (x0, tx) = (sx.floor() as usize, sx - sx.floor());
            let x1 = (x0 + 1).min(mx);
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            for k in 0..4 {
                let top_row = a[k] + (b[k] - a[k]) * tx;
                let bottom_row = c[k] + (d[k] - c[k]) * tx;
                out.push((top_row + (bottom_row - top_row) * ty).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    Raster::new(w, h, out).ok()
}

/// Resizes by averaging the pixels each new one covers (sharp text stays readable when made
/// smaller), or by taking the nearest when made larger.
pub fn scale(src: &Raster, w: u32, h: u32) -> Option<Raster> {
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    resample(src, (0.0, 0.0, sw, sh), w as usize, h as usize)
}

/// For one side: which source pixels each of `n` new pixels is made of, and how much of each,
/// when they show `len` source pixels from `from` (of `sn`).
///
/// Made smaller, a new pixel is every source pixel it covers, each weighed by how much of it it
/// covers (the whole ones fully, the two at its ends their part). Averaging whole pixels only
/// (every new pixel one or two of them, unevenly, at most sizes) left some strokes of a letter
/// solid and others half there, and text looked broken up. Made larger, the nearest.
fn taps(from: f32, len: f32, n: usize, sn: usize) -> Vec<(usize, Vec<f32>)> {
    let last = sn.saturating_sub(1);
    let step = len / n.max(1) as f32;
    let fine = from.is_finite() && step.is_finite() && step > 0.0;
    (0..n)
        .map(|i| {
            if !fine {
                return (0, vec![1.0]);
            }
            let a = (from + i as f32 * step).clamp(0.0, sn as f32);
            if step <= 1.0 {
                return ((a.floor() as usize).min(last), vec![1.0]);
            }
            let b = (a + step).clamp(0.0, sn as f32);
            let first = (a.floor() as usize).min(last);
            let end = (b.ceil() as usize).clamp(first + 1, sn.max(first + 1));
            let mut weights: Vec<f32> = (first..end).map(|k| (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0)).collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
            } else {
                weights = vec![1.0];
            }
            (first, weights)
        })
        .collect()
}

/// The part `(left, top, width, height)` (in `src`'s pixels, not necessarily whole ones) of
/// `src`, made `w × h`, through [`taps`] on each side.
fn resample(src: &Raster, part: (f32, f32, f32, f32), w: usize, h: usize) -> Option<Raster> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return None;
    }
    let (left, top, vw, vh) = part;
    let cols = taps(left, vw, w, sw);
    let rows = taps(top, vh, h, sh);
    let px = src.pixels();
    let stride = sw.checked_mul(4)?;
    // One source row made `w` wide; a row shared by two new rows (where one ends and the next
    // begins) is made once.
    let mut line = vec![0.0f32; w.checked_mul(4)?];
    let mut line_of: Option<usize> = None;
    let mut acc = vec![0.0f32; w * 4];
    let mut out = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
    for (first, weights) in &rows {
        acc.iter_mut().for_each(|a| *a = 0.0);
        for (k, wy) in weights.iter().enumerate() {
            let sy = first + k;
            if line_of != Some(sy) {
                let row = px.get(sy * stride..(sy + 1) * stride).unwrap_or_default();
                for ((firstx, wx), dst) in cols.iter().zip(line.as_chunks_mut::<4>().0) {
                    let mut sum = [0.0f32; 4];
                    for (j, weight) in wx.iter().enumerate() {
                        let at = (firstx + j) * 4;
                        if let Some(p) = row.get(at..at + 4) {
                            for (s, v) in sum.iter_mut().zip(p) {
                                *s += f32::from(*v) * weight;
                            }
                        }
                    }
                    *dst = sum;
                }
                line_of = Some(sy);
            }
            for (a, l) in acc.iter_mut().zip(&line) {
                *a += l * wy;
            }
        }
        out.extend(acc.iter().map(|a| a.round().clamp(0.0, 255.0) as u8));
    }
    Raster::new(w as u32, h as u32, out).ok()
}

/// How much of a pixel at `(x, y)` (from the top left of a `w × h` box) the camera's shape
/// covers, 0 to 1, smoothed over a pixel at the edge. `inset` pulls the shape in that far all
/// round (the inside of a border).
fn coverage(shape: CameraShape, x: f32, y: f32, w: f32, h: f32, inset: f32) -> f32 {
    // From the box's middle.
    let (cx, cy) = ((x + 0.5 - w / 2.0).abs(), (y + 0.5 - h / 2.0).abs());
    let (hw, hh) = (w / 2.0 - inset, h / 2.0 - inset);
    if hw <= 0.0 || hh <= 0.0 {
        return 0.0;
    }
    let outside = match shape {
        CameraShape::Rectangle => (cx - hw).max(cy - hh),
        CameraShape::Circle => (cx * cx + cy * cy).sqrt() - (w.min(h) / 2.0 - inset),
        CameraShape::Rounded => {
            let r = (w.min(h) * 0.12 - inset).max(0.0);
            let (qx, qy) = (cx - (hw - r), cy - (hh - r));
            (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
        }
    };
    (0.5 - outside).clamp(0.0, 1.0)
}

/// The colour of a speaker's captions on the picture: the others' white, yours yellow.
pub fn caption_colour(speaker: Speaker) -> screengrabcraft_model::Color {
    match speaker {
        Speaker::Others | Speaker::Media => screengrabcraft_model::Color::WHITE,
        Speaker::You => screengrabcraft_model::Color::rgb(0xFF, 0xE4, 0x5C),
    }
}

/// The most lines of a caption shown on the picture.
const CAPTION_LINES: usize = 3;

/// Draws caption lines near the bottom of the picture, centred, each on a dark band (the
/// others' above yours when both speak).
pub fn draw_captions(out: &mut Raster, lines: &[&Cue]) {
    draw_captions_at(out, lines, None);
}

/// Where a line's words are at `t` while it's said (its time worked out from its line's by each
/// word's length): how many of its letters (not counting spaces) were said before the word being
/// said, and how many by its end.
pub fn words_said(cue: &Cue, t: u64) -> (usize, usize) {
    let words: Vec<usize> = cue.text.split_whitespace().map(|w| w.chars().count()).collect();
    // Each word as long as its letters and a gap after it.
    let total: usize = words.iter().map(|n| n + 1).sum();
    let span = cue.end.saturating_sub(cue.start).max(1);
    let p = (t.saturating_sub(cue.start) as f64 / span as f64).clamp(0.0, 1.0);
    let at = p * total as f64;
    let (mut gone, mut before) = (0usize, 0usize);
    for n in &words {
        let next = gone + n + 1;
        if (next as f64) > at {
            return (before, before + n);
        }
        gone = next;
        before += n;
    }
    (before, before)
}

/// [`draw_captions`]; with `t`, each line's words lit up as they're said (see [`words_said`]):
/// those said in its colour, the one being said in bright blue, those to come faint.
pub fn draw_captions_at(out: &mut Raster, lines: &[&Cue], t: Option<u64>) {
    use screengrabcraft_model::{Pt, Rect, Style, TextAlign};
    use screengrabcraft_render::{draw, text};
    if lines.is_empty() || out.width() < 16 || out.height() < 16 {
        return;
    }
    let (w, h) = (out.width() as f32, out.height() as f32);
    let size = (h * 0.045).clamp(10.0, 96.0);
    let (pad_x, pad_y, gap) = (size * 0.45, size * 0.18, size * 0.3);
    let mut blocks = Vec::with_capacity(lines.len());
    for c in lines.iter().take(2) {
        let style = Style { font_size: size, bold: true, text_color: caption_colour(c.speaker), align: TextAlign::Center, ..Style::default() };
        let mut lay = text::layout(&c.text, &style, Some(w * 0.86 - 2.0 * pad_x));
        lay.lines.truncate(CAPTION_LINES);
        lay.width = lay.lines.iter().map(|l| l.width).fold(0.0, f32::max);
        lay.height = lay.line_height * lay.lines.len() as f32;
        if !lay.lines.is_empty() && lay.width > 0.0 {
            blocks.push((lay, style, *c));
        }
    }
    let total: f32 = blocks.iter().map(|(l, _, _)| l.height + 2.0 * pad_y).sum::<f32>() + gap * blocks.len().saturating_sub(1) as f32;
    let bottom = h - (h * 0.06).max(4.0);
    let top = (bottom - total).max(0.0);
    // Only the rows the captions cover are drawn on.
    let (y0, y1) = (top.floor() as u32, (bottom.ceil() as u32).min(out.height()));
    let row = out.width() as usize * 4;
    let (from, to) = (y0 as usize * row, y1 as usize * row);
    let Some(band) = out.pixels().get(from..to).map(<[u8]>::to_vec) else { return };
    let Some(size_px) = tiny_skia::IntSize::from_wh(out.width(), y1.saturating_sub(y0)) else { return };
    let Some(mut canvas) = tiny_skia::Pixmap::from_vec(band, size_px) else { return };
    let shift = tiny_skia::Transform::from_translate(0.0, -(y0 as f32));
    let mut y = top;
    for (lay, style, cue) in &blocks {
        let bw = lay.width + 2.0 * pad_x;
        let bh = lay.height + 2.0 * pad_y;
        let x = ((w - bw) / 2.0).max(0.0);
        if let Some(back) = draw::rounded_rect(Rect::new(x, y, bw, bh), size * 0.22) {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color(tiny_skia::Color::from_rgba8(0, 0, 0, 165));
            paint.anti_alias = true;
            canvas.fill_path(&back, &paint, tiny_skia::FillRule::Winding, shift, None);
        }
        let at = Pt::new(x + pad_x, y + pad_y);
        let fill = |canvas: &mut tiny_skia::Pixmap, lay: &text::Layout, c: screengrabcraft_model::Color, alpha: f32| {
            if let Some(path) = text::text_path(lay, style, at, lay.width) {
                let mut paint = tiny_skia::Paint::default();
                paint.set_color(draw::skia_color(c, alpha));
                paint.anti_alias = true;
                canvas.fill_path(&path, &paint, tiny_skia::FillRule::Winding, shift, None);
            }
        };
        match t {
            None => fill(&mut canvas, lay, style.text_color, 1.0),
            Some(t) => {
                // Its letters (spaces aren't counted) said, being said and to come, each drawn
                // apart where the whole line has them.
                let (before, through) = words_said(cue, t);
                let space = text::layout(" ", style, None).lines.first().and_then(|l| l.glyphs.first()).map(|g| g.0);
                let part = |from: usize, to: usize| {
                    let mut n = 0usize;
                    let mut l = lay.clone();
                    for line in &mut l.lines {
                        line.glyphs.retain(|g| {
                            if Some(g.0) == space {
                                return false;
                            }
                            n += 1;
                            (from..to).contains(&(n - 1))
                        });
                    }
                    l
                };
                fill(&mut canvas, &part(through, usize::MAX), style.text_color, 0.45);
                fill(&mut canvas, &part(0, before), style.text_color, 1.0);
                fill(&mut canvas, &part(before, through), screengrabcraft_model::Color::rgb(0x4D, 0xE1, 0xF0), 1.0);
            }
        }
        y += bh + gap;
    }
    if let Some(dst) = out.pixels_mut().get_mut(from..to) {
        dst.copy_from_slice(canvas.data());
    }
}

/// Where [`fill_camera_keyed`] took the camera's background away from `out`, made see-through:
/// what's kept of each pixel is how much of it shows.
fn clear_taken_away(out: &mut Raster, cam: &Raster, layout: &crate::timeline::CameraLayout, plate: Option<&crate::keyer::Plate>) {
    let (ow, oh) = (out.width(), out.height());
    let f = (f64::from(ow) / f64::from(cam.width().max(1))).min(f64::from(oh) / f64::from(cam.height().max(1)));
    let cw = ((f64::from(cam.width()) * f).round() as u32).clamp(1, ow.max(1));
    let ch = ((f64::from(cam.height()) * f).round() as u32).clamp(1, oh.max(1));
    let Some(mut small) = (if (cw, ch) == (cam.width(), cam.height()) { Some(cam.clone()) } else { scale(cam, cw, ch) }) else { return };
    let Some(keep) = camera_keep(&mut small, layout, plate) else { return };
    let (x0, y0) = ((ow.saturating_sub(cw) / 2) as usize, (oh.saturating_sub(ch) / 2) as usize);
    let (cw, ow) = (cw as usize, ow as usize);
    let px = out.pixels_mut();
    for (k, a) in keep.iter().enumerate() {
        let (x, y) = (x0 + k % cw.max(1), y0 + k / cw.max(1));
        if let Some(p) = px.get_mut((y * ow + x) * 4..(y * ow + x) * 4 + 4) {
            // The colour as it was before it was darkened towards black, and how much shows.
            let s = f32::from(*a) / 255.0;
            if s > 0.0 {
                for c in p.iter_mut().take(3) {
                    *c = (f32::from(*c) / s).round().min(255.0) as u8;
                }
            }
            p[3] = *a;
        }
    }
}

/// Draws the camera's picture over the whole of `out`, as large as fits, keeping its shape (a
/// recording with no screen).
pub fn fill_camera(out: &mut Raster, cam: &Raster) {
    fill_camera_keyed(out, cam, &crate::timeline::CameraLayout::default(), None, None);
}

/// How much of each pixel of the camera's picture (as drawn, `pic`) is kept: what the layout
/// takes away (a colour, or the background learnt in `plate`) gone; none when nothing is taken
/// away (or the background hasn't been learnt yet). A colour's glow is taken out of `pic`.
pub fn camera_keep(pic: &mut Raster, layout: &crate::timeline::CameraLayout, plate: Option<&crate::keyer::Plate>) -> Option<Vec<u8>> {
    use crate::keyer::{Remove, colour_key, plate_key};
    match layout.remove {
        Remove::Nothing => None,
        Remove::Colour => Some(colour_key(pic, layout.key_colour, layout.key_tolerance)),
        Remove::Background => plate.map(|p| plate_key(pic, p)),
    }
}

/// [`fill_camera`], with what the layout takes away from the camera's picture taken away: black
/// there, or what the layout puts behind (`picture`: the media bin's picture it names).
pub fn fill_camera_keyed(
    out: &mut Raster,
    cam: &Raster,
    layout: &crate::timeline::CameraLayout,
    plate: Option<&crate::keyer::Plate>,
    picture: Option<&Raster>,
) {
    let (ow, oh) = (out.width(), out.height());
    let f = (f64::from(ow) / f64::from(cam.width().max(1))).min(f64::from(oh) / f64::from(cam.height().max(1)));
    let cw = ((f64::from(cam.width()) * f).round() as u32).clamp(1, ow.max(1));
    let ch = ((f64::from(cam.height()) * f).round() as u32).clamp(1, oh.max(1));
    let Some(mut small) = (if (cw, ch) == (cam.width(), cam.height()) { Some(cam.clone()) } else { scale(cam, cw, ch) }) else { return };
    let back = if layout.remove == crate::keyer::Remove::Nothing { None } else { behind_camera(&small, layout.behind, picture) };
    let keep = camera_keep(&mut small, layout, plate);
    let (x0, y0) = ((ow.saturating_sub(cw) / 2) as usize, (oh.saturating_sub(ch) / 2) as usize);
    let (sw, ow_px) = (small.width() as usize, ow as usize);
    if sw == 0 {
        return;
    }
    let dst = out.pixels_mut();
    for (y, row) in small.pixels().chunks_exact(sw * 4).enumerate() {
        let i = ((y0 + y) * ow_px + x0) * 4;
        if let Some(d) = dst.get_mut(i..i + row.len()) {
            d.copy_from_slice(row);
            if let Some(keep) = &keep {
                for (x, p) in d.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let a = f32::from(keep.get(y * sw + x).copied().unwrap_or(255)) / 255.0;
                    let b = back.as_ref().and_then(|b| b.pixels().get((y * sw + x) * 4..(y * sw + x) * 4 + 3));
                    for (k, c) in p.iter_mut().take(3).enumerate() {
                        let under = b.and_then(|b| b.get(k)).map_or(0.0, |v| f32::from(*v));
                        *c = (f32::from(*c) * a + under * (1.0 - a)).round() as u8;
                    }
                }
            }
        }
    }
}

/// Where the camera's picture goes on a `ow × oh` video, for a camera picture of `aspect`
/// (width over height): x, y, width, height in pixels. In its corner, or where it was dragged
/// (kept whole on the picture).
pub fn camera_rect(layout: &crate::timeline::CameraLayout, aspect: f32, ow: f32, oh: f32) -> (f32, f32, f32, f32) {
    let margin = (ow * 0.025).round();
    let mut cw = (ow * layout.size.clamp(0.1, 0.5)).round().max(8.0);
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 4.0 / 3.0 };
    let mut ch = if layout.shape == CameraShape::Circle { cw } else { (cw / aspect.max(0.1)).round() };
    if ch > oh - margin * 2.0 {
        ch = (oh - margin * 2.0).max(8.0);
        cw = if layout.shape == CameraShape::Circle { ch } else { (ch * aspect).round() };
    }
    cw = cw.min(ow).max(1.0);
    ch = ch.min(oh).max(1.0);
    let (x, y) = match layout.at {
        Some([x, y]) => ((x * ow - cw / 2.0).round(), (y * oh - ch / 2.0).round()),
        None => (
            match layout.corner {
                Corner::TopLeft | Corner::BottomLeft => margin,
                Corner::TopRight | Corner::BottomRight => ow - margin - cw,
            },
            match layout.corner {
                Corner::TopLeft | Corner::TopRight => margin,
                Corner::BottomLeft | Corner::BottomRight => oh - margin - ch,
            },
        ),
    };
    // In a corner it stays on the picture; put somewhere by hand it may be part off it, or all.
    if layout.at.is_some() {
        return (x, y, cw, ch);
    }
    (x.clamp(0.0, (ow - cw).max(0.0)), y.clamp(0.0, (oh - ch).max(0.0)), cw, ch)
}

/// Draws the camera's picture in its place on `out`, in its shape.
pub fn overlay_camera(out: &mut Raster, cam: &Raster, timeline: &Timeline) {
    overlay_camera_keyed(out, cam, timeline, None, None);
}

/// [`overlay_camera`], with what the layout takes away from the camera's picture (a colour, or
/// the background learnt in `plate`) showing the screen there, or what the layout puts behind
/// (`picture`: the media bin's picture it names).
pub fn overlay_camera_keyed(out: &mut Raster, cam: &Raster, timeline: &Timeline, plate: Option<&crate::keyer::Plate>, picture: Option<&Raster>) {
    overlay_in_place(out, cam, &timeline.camera, plate, picture);
}

/// Draws a picture (the screen's while the camera fills the picture) in the camera's place on
/// `out`, in its shape, with its border; nothing taken away from it.
pub fn overlay_picture(out: &mut Raster, pic: &Raster, layout: &crate::timeline::CameraLayout) {
    let layout = crate::timeline::CameraLayout { remove: crate::keyer::Remove::Nothing, ..*layout };
    overlay_in_place(out, pic, &layout, None, None);
}

/// Draws `cam` in the camera's place on `out`: in its shape, with its border, what the layout
/// takes away from it showing what's under it (or what `picture` puts behind).
fn overlay_in_place(
    out: &mut Raster,
    cam: &Raster,
    layout: &crate::timeline::CameraLayout,
    plate: Option<&crate::keyer::Plate>,
    picture: Option<&Raster>,
) {
    let layout = *layout;
    let (ow, oh) = (out.width() as f32, out.height() as f32);
    let aspect = cam.width() as f32 / cam.height().max(1) as f32;
    let (x0, y0, cw, ch) = camera_rect(&layout, aspect, ow, oh);
    // A circle shows the middle of the picture, square.
    let source = if layout.shape == CameraShape::Circle {
        let side = cam.width().min(cam.height());
        cam.crop((cam.width() - side) / 2, (cam.height() - side) / 2, side, side)
    } else {
        Some(cam.clone())
    };
    let Some(mut small) = source.and_then(|s| scale(&s, cw as u32, ch as u32)) else { return };
    let back = if layout.remove == crate::keyer::Remove::Nothing { None } else { behind_camera(&small, layout.behind, picture) };
    let keep = camera_keep(&mut small, &layout, plate);
    // The border, inside the shape (at least a pixel wide when there is one), over the picture's
    // edge.
    let border = layout.border.clamp(0.0, crate::timeline::MAX_CAMERA_BORDER);
    let border = if border > 0.0 { (border * cw.min(ch)).max(1.0) } else { 0.0 };
    let line = layout.border_color;
    let line_a = f32::from(line.a) / 255.0;
    // (It may be part off the picture: only what is on it is drawn.)
    let (x0, y0) = (x0 as i64, y0 as i64);
    let (sw, ow_px, oh_px) = (small.width() as usize, out.width() as i64, out.height() as i64);
    let dst = out.pixels_mut();
    for (y, row) in small.pixels().chunks_exact(sw * 4).enumerate() {
        for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
            let a = coverage(layout.shape, x as f32, y as f32, cw, ch, 0.0);
            if a <= 0.0 {
                continue;
            }
            let kept = keep.as_ref().map_or(1.0, |k| f32::from(k.get(y * sw + x).copied().unwrap_or(255)) / 255.0);
            // With something behind the person, what's taken away is that; else the screen.
            let under = back.as_ref().and_then(|b| b.pixels().get((y * sw + x) * 4..(y * sw + x) * 4 + 3));
            let (pic_a, p) = match under {
                Some(u) => {
                    let mix = |k: usize| (f32::from(p[k]) * kept + f32::from(u.get(k).copied().unwrap_or(0)) * (1.0 - kept)).round() as u8;
                    (a, [mix(0), mix(1), mix(2), 255])
                }
                None => (a * kept, *p),
            };
            let (dx, dy) = (x0 + x as i64, y0 + y as i64);
            if dx < 0 || dy < 0 || dx >= ow_px || dy >= oh_px {
                continue;
            }
            // How much of the pixel is the border's rather than the picture's.
            let edge = if border > 0.0 { (1.0 - coverage(layout.shape, x as f32, y as f32, cw, ch, border)) * line_a } else { 0.0 };
            let i = ((dy * ow_px + dx) * 4) as usize;
            if let Some(d) = dst.get_mut(i..i + 3) {
                // The border over the whole shape; the picture where it's kept.
                let (line_w, pic_w) = (a * edge, pic_a * (1.0 - edge));
                for ((dv, sv), lv) in d.iter_mut().zip(p.iter()).zip([line.r, line.g, line.b]) {
                    let v = f32::from(lv) * line_w + f32::from(*sv) * pic_w + f32::from(*dv) * (1.0 - line_w - pic_w);
                    *dv = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// What shows behind the person where the camera's background is taken away, the size of `pic`
/// (the camera's picture as drawn): its own picture blurred (the room out of focus), or `picture`
/// as large as covers it, the middle of it kept. None for the screen, or a picture not read.
fn behind_camera(pic: &Raster, behind: crate::timeline::Behind, picture: Option<&Raster>) -> Option<Raster> {
    use crate::timeline::Behind;
    let (w, h) = (pic.width(), pic.height());
    match behind {
        Behind::Screen => None,
        // A sixteenth as large and back, smoothly: soft all over.
        Behind::Blur => scale(pic, (w / 16).max(1), (h / 16).max(1)).and_then(|s| covering(&s, w, h)),
        Behind::Picture(_) => covering(picture?, w, h),
    }
}

/// `src` drawn smoothly as large as covers `w × h`, its middle kept.
fn covering(src: &Raster, w: u32, h: u32) -> Option<Raster> {
    let from = screengrabcraft_render::canvas::to_pixmap(src)?;
    let mut out = tiny_skia::Pixmap::new(w, h)?;
    let (sw, sh) = (src.width().max(1) as f32, src.height().max(1) as f32);
    let k = (w as f32 / sw).max(h as f32 / sh);
    let place = tiny_skia::Transform::from_scale(k, k).post_translate((w as f32 - sw * k) / 2.0, (h as f32 - sh * k) / 2.0);
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..tiny_skia::PixmapPaint::default() };
    out.draw_pixmap(0, 0, from.as_ref(), &paint, place, None);
    screengrabcraft_render::canvas::from_pixmap(&out)
}

/// Whether two views of the screen differ by about a pixel or more on a `w × h` picture.
fn differs(a: crate::zoom::View, b: crate::zoom::View, w: u32, h: u32) -> bool {
    let (w, h) = (w as f32, h as f32);
    (a.x - b.x).abs() * w > 0.5 || (a.y - b.y).abs() * h > 0.5 || (a.w - b.w).abs() * w > 0.5 || (a.h - b.h).abs() * h > 0.5
}

/// Pictures of one size averaged (the first's size; any of another size left out): none if
/// there are none.
pub fn average(pics: &[Raster]) -> Option<Raster> {
    let first = pics.first()?;
    let same: Vec<&Raster> = pics.iter().filter(|p| (p.width(), p.height()) == (first.width(), first.height())).collect();
    if same.len() == 1 {
        return Some(first.clone());
    }
    let n = same.len() as u32;
    let mut sum = vec![0u32; first.pixels().len()];
    for p in &same {
        for (s, v) in sum.iter_mut().zip(p.pixels()) {
            *s = s.saturating_add(u32::from(*v));
        }
    }
    let px: Vec<u8> = sum.into_iter().map(|s| ((s + n / 2) / n).min(255) as u8).collect();
    Raster::new(first.width(), first.height(), px).ok()
}

/// `inner` (a part of a picture) of the part `outer` of a picture: the part of the whole picture.
/// Where a point of the screen's recording (its pixels, the screen `sw × sh`) shows on the edited
/// video's `w × h` picture at timeline time `t`, as the pointer is drawn there: through its clip's
/// crop, and with `zoom` (as the picture is shown) a zoom and the screen's frame.
pub fn screen_point(timeline: &Timeline, (sw, sh): (u32, u32), t: u64, (x, y): (f32, f32), (w, h): (f32, f32), zoom: bool) -> (f32, f32) {
    let look = timeline
        .shown_screen(t)
        .and_then(|i| timeline.clip_at(i, t).and_then(|k| timeline.tracks.get(i)?.clips.get(k)))
        .map(|c| c.look)
        .unwrap_or_default();
    let z = if zoom { crate::zoom::view_at(timeline, t) } else { crate::zoom::View::WHOLE };
    let (left, top, vw, _) = within(look.view(), z).pixels(sw, sh);
    let f = w / vw.max(1.0);
    let (px, py) = ((x - left) * f, (y - top) * f);
    if zoom && !timeline.frame.is_plain() {
        let r = timeline.frame.screen_rect(w, h);
        (r.x + px * r.w / w.max(1.0), r.y + py * r.h / h.max(1.0))
    } else {
        (px, py)
    }
}

fn within(outer: crate::zoom::View, inner: crate::zoom::View) -> crate::zoom::View {
    crate::zoom::View { x: outer.x + inner.x * outer.w, y: outer.y + inner.y * outer.h, w: inner.w * outer.w, h: inner.h * outer.h }
}

/// A picture's colours changed as a clip's look says: lighter or darker, more or less contrast,
/// more or less colour (down to grey), and tinted towards a colour (its lightness kept).
pub fn adjust_colours(pic: &mut Raster, look: crate::timeline::ClipLook) {
    let look = look.checked();
    if look.colours_plain() {
        return;
    }
    let lift = f32::from(look.brightness) / 100.0 * 128.0;
    let contrast = 1.0 + f32::from(look.contrast) / 100.0;
    let colour = 1.0 + f32::from(look.saturation) / 100.0;
    // The tint: its colour for each grey, as light as that grey.
    let [tr, tg, tb] = look.tint.map(f32::from);
    let tint_grey = (0.299 * tr + 0.587 * tg + 0.114 * tb).max(16.0);
    let tint = [tr / tint_grey, tg / tint_grey, tb / tint_grey];
    let amount = f32::from(look.tint_amount) / 100.0;
    // Brightness and contrast, for each of the 256 values.
    let curve: Vec<f32> = (0..256).map(|v| ((v as f32 - 128.0) * contrast + 128.0 + lift).clamp(0.0, 255.0)).collect();
    let at = |v: u8| curve.get(usize::from(v)).copied().unwrap_or(f32::from(v));
    for p in pic.pixels_mut().as_chunks_mut::<4>().0 {
        let [r, g, b] = [at(p[0]), at(p[1]), at(p[2])];
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        let more = |v: f32, k: f32| {
            let v = (grey + (v - grey) * colour).clamp(0.0, 255.0);
            (v + ((grey * k).min(255.0) - v) * amount).round().clamp(0.0, 255.0) as u8
        };
        p[0] = more(r, tint[0]);
        p[1] = more(g, tint[1]);
        p[2] = more(b, tint[2]);
    }
}

/// The edited sound: `count` stereo samples from timeline sample `first`, every track that
/// isn't muted mixed at its volume, each from its own recording (`rec` the video's own; one of
/// the timeline's others not read is silent). Interleaved, -1 to 1. (The layers' media have no
/// sound here: see [`mix_with`].)
pub fn mix(rec: &Recording, timeline: &Timeline, first: u64, count: usize) -> Vec<f32> {
    mix_with(rec, timeline, &crate::layer_draw::NoMedia, first, count)
}

/// [`mix`], with the sound of the layers' media from `media`.
pub fn mix_with(own: &Recording, timeline: &Timeline, media: &dyn crate::layer_draw::MediaStore, first: u64, count: usize) -> Vec<f32> {
    let mut out = vec![0f32; count * 2];
    // The voice (when the rest is lowered under it) apart from the rest: the layers' media, the
    // computer's sound.
    let voice = voice_tracks(timeline);
    let mut rest = vec![0f32; count * 2];
    // (A track played alone: the layers' sound isn't heard.)
    if !timeline.tracks.iter().any(|t| t.solo && !t.kind.is_video()) {
        crate::layer_draw::mix_layers(&mut rest, timeline, media, first, count);
    }
    let end = first.saturating_add(count as u64);
    for (ti, t) in timeline.tracks.iter().enumerate() {
        if !timeline.heard(ti) || t.kind.is_video() || t.volume <= 0.0 {
            continue;
        }
        // Its own recording's sound (one missing is silent).
        let Some(rec) = timeline.recording(own, t.source) else { continue };
        let into = if voice.is_empty() || voice.contains(&ti) { &mut out } else { &mut rest };
        let shaped = !t.points.is_empty();
        let stereo = rec.stream(t.stream).is_some_and(|s| s.channels >= 2);
        // `n` stereo samples of the track as recorded from sample `from` (-1 to 1); mixed to mono,
        // both sides the same.
        let read = |from: u64, n: usize| -> Vec<[f32; 2]> {
            let src = rec.sound(t.stream, from, n);
            (0..n)
                .map(|k| {
                    let (l, r) = if stereo {
                        (src.get(k * 2).copied().unwrap_or(0), src.get(k * 2 + 1).copied().unwrap_or(0))
                    } else {
                        let v = src.get(k).copied().unwrap_or(0);
                        (v, v)
                    };
                    let (l, r) = (f32::from(l) / 32768.0, f32::from(r) / 32768.0);
                    if t.mono && stereo { [(l + r) / 2.0; 2] } else { [l, r] }
                })
                .collect()
        };
        // The same from any sample (before the recording's start: silence).
        let raw = |start: i64, n: usize| -> Vec<[f32; 2]> {
            let skip = usize::try_from(start.saturating_neg().max(0)).unwrap_or(n).min(n);
            let mut s = vec![[0.0; 2]; skip];
            s.extend(read(u64::try_from(start.max(0)).unwrap_or(0), n - skip));
            s
        };
        // With its background noise taken out, if it's to be.
        let noise = (t.denoise > 0.0).then(|| rec.noise(t.stream));
        let source = |start: i64, n: usize| -> Vec<[f32; 2]> {
            match &noise {
                Some(p) => crate::denoise::cleaned(&raw, p, t.denoise, stereo, start, n),
                None => raw(start, n),
            }
        };
        for (ci, c) in t.clips.iter().enumerate() {
            // Cross-faded with the clip before and the one after where they meet: it plays on
            // into them for half of each cross-fade, coming up as the other goes down.
            let lead = timeline.transition_span(ti, ci).map_or(0, |(s, _, _)| c.at - s);
            let tail = timeline.transition_span(ti, ci + 1).map_or(0, |(_, e, _)| e - c.end());
            let (at, len) = (to_samples(c.at.saturating_sub(lead)), to_samples(c.len + lead + tail));
            let (a, b) = (first.max(at), end.min(at.saturating_add(len)));
            if a >= b {
                continue;
            }
            let n = (b - a) as usize;
            // Where it starts in the recording, the cross-fade's lead in (before the recording's
            // start: silence).
            let lead_src = crate::timeline::Clip { reverse: false, ..*c }.source_at(lead).saturating_sub(c.from);
            let from = i64::try_from(to_samples(c.from)).unwrap_or(i64::MAX / 4) - i64::try_from(to_samples(lead_src)).unwrap_or(0);
            // Played backwards: the same samples as played forwards, mirrored about the clip's
            // middle, and turned round.
            let first_i = if c.reverse {
                let whole = i64::try_from(to_samples(c.len.saturating_add(lead.saturating_mul(2)))).unwrap_or(i64::MAX / 4);
                whole.saturating_sub(i64::try_from((a - at).saturating_add(n as u64)).unwrap_or(0))
            } else {
                i64::try_from(a - at).unwrap_or(i64::MAX / 4)
            };
            let mut sound = if c.speed == crate::timeline::NORMAL_SPEED {
                source(from.saturating_add(first_i), n)
            } else {
                // Faster or slower, at its own pitch.
                crate::stretch::stretched(&|start, n| source(from.saturating_add(start), n), c.rate(), u64::try_from(first_i).unwrap_or(0), n)
            };
            if c.reverse {
                sound.reverse();
            }
            let base = (a - first) as usize * 2;
            let faded = c.fade_in > 0 || c.fade_out > 0 || lead > 0 || tail > 0 || shaped;
            let (cs, ce) = (c.at, c.end());
            for (k, [l, r]) in sound.iter().enumerate() {
                let gain = if faded {
                    let u = to_us(a + k as u64);
                    let x = if u < cs.saturating_add(lead) && lead > 0 {
                        cross_rise((u + lead).saturating_sub(cs) as f32 / (2 * lead) as f32)
                    } else if u >= ce.saturating_sub(tail) && tail > 0 {
                        cross_rise((ce + tail).saturating_sub(u) as f32 / (2 * tail) as f32)
                    } else {
                        1.0
                    };
                    let d = u.saturating_sub(cs).min(c.len);
                    let line = if shaped { t.level_at(c.source_at(d)) } else { 1.0 };
                    t.volume * c.fade_at(d) * x * line
                } else {
                    t.volume
                };
                if let Some(o) = into.get_mut(base + k * 2..base + k * 2 + 2) {
                    o[0] += l * gain;
                    o[1] += r * gain;
                }
            }
        }
    }
    // The rest lowered while the voice is heard.
    let duck = (!voice.is_empty()).then(|| duck_levels(own, timeline, &voice, first, count));
    for (k, pair) in rest.as_chunks::<2>().0.iter().enumerate() {
        let g = duck.as_ref().and_then(|d| d.get(k)).copied().unwrap_or(1.0);
        if let Some(o) = out.get_mut(k * 2..k * 2 + 2) {
            o[0] += pair[0] * g;
            o[1] += pair[1] * g;
        }
    }
    mix_clicks(&mut out, own, timeline, first, count);
    for s in &mut out {
        *s = s.clamp(-1.0, 1.0);
    }
    out
}

/// The edited sound as it's heard playing backwards: the `count` stereo samples before timeline
/// sample `end`, turned round (the last first), interleaved; fewer near the start.
pub fn mix_backwards(rec: &Recording, timeline: &Timeline, media: &dyn crate::layer_draw::MediaStore, end: u64, count: usize) -> Vec<f32> {
    let first = end.saturating_sub(count as u64);
    let n = usize::try_from(end - first).unwrap_or(0);
    let mixed = mix_with(rec, timeline, media, first, n);
    mixed.as_chunks::<2>().0.iter().rev().flatten().copied().collect()
}

/// The edited sound played `rate` times as fast from timeline sample `start` (the playhead), at
/// its own pitch: `count` stereo samples from sample `first` of what's played, interleaved (-1 to
/// 1). Asked for [`crate::stretch::FRESH`] samples at a time from a multiple of it, nothing is
/// mixed twice.
pub fn mix_faster(
    rec: &Recording,
    timeline: &Timeline,
    media: &dyn crate::layer_draw::MediaStore,
    start: u64,
    rate: f64,
    first: u64,
    count: usize,
) -> Vec<f32> {
    let end = to_samples(timeline.length());
    // What's played from: the edited sound as it is (before the video's start, and after its end,
    // silence).
    let read = |s: i64, n: usize| -> Vec<[f32; 2]> {
        let at = i64::try_from(start.min(u64::MAX / 4)).unwrap_or(0).saturating_add(s);
        let skip = usize::try_from(at.saturating_neg().max(0)).unwrap_or(n).min(n);
        let from = u64::try_from(at.max(0)).unwrap_or(0);
        let heard = usize::try_from(end.saturating_sub(from)).unwrap_or(usize::MAX).min(n - skip);
        let mut out = vec![[0.0; 2]; skip];
        if heard > 0 {
            out.extend(mix_with(rec, timeline, media, from, heard).as_chunks::<2>().0.iter().copied());
        }
        out.resize(n, [0.0; 2]);
        out
    };
    crate::stretch::stretched(&read, rate, first, count).into_iter().flatten().collect()
}

/// What one part of the edits plays on its own, wherever it's placed now and whatever its volume
/// (or muting): `count` mono samples at [`crate::align::RATE`] from timeline time `from` (µs). For
/// lining sounds up.
pub fn heard_alone(
    rec: &Recording,
    timeline: &Timeline,
    media: &dyn crate::layer_draw::MediaStore,
    part: crate::align::Part,
    from: u64,
    count: usize,
) -> Vec<f32> {
    use crate::align::Part;
    let mut t = timeline.clone();
    t.ducking.on = false;
    t.pointer.click_sound = false;
    for (k, tr) in t.tracks.iter_mut().enumerate() {
        tr.solo = false;
        if part == Part::Track(k) {
            (tr.muted, tr.volume) = (false, 1.0);
        } else {
            tr.clips.clear();
        }
    }
    match part {
        Part::Track(_) => t.layers.clear(),
        Part::Item { layer, item } => {
            t.layers.retain(|l| l.id == layer);
            for l in &mut t.layers {
                (l.hidden, l.volume, l.mono) = (false, 1.0, false);
                l.items.retain(|i| i.id == item);
            }
        }
    }
    // At 48 kHz, a second at a time, then every six samples (both sides) made one.
    let k = (RATE / crate::align::RATE) as usize;
    let mut out = Vec::with_capacity(count);
    let first = to_samples(from);
    while out.len() < count {
        let n = (count - out.len()).min(crate::align::RATE as usize);
        let at = first.saturating_add((out.len() * k) as u64);
        let mixed = mix_with(rec, &t, media, at, n * k);
        out.extend(mixed.chunks(2 * k).map(|c| c.iter().sum::<f32>() / c.len().max(1) as f32));
        out.resize(out.len().min(count), 0.0);
        if mixed.is_empty() {
            break;
        }
    }
    out.resize(count, 0.0);
    out
}

/// The tracks whose voices lower the rest, when the rest is lowered under the voice: every
/// microphone that's heard (none when the rest isn't lowered).
pub fn voice_tracks(timeline: &Timeline) -> Vec<usize> {
    if !timeline.ducking.on {
        return Vec::new();
    }
    (0..timeline.tracks.len())
        .filter(|&i| timeline.tracks.get(i).is_some_and(|t| t.kind == StreamKind::Microphone && !t.muted && t.volume > 0.0))
        .collect()
}

/// The steps the voice is listened for in (samples: 10 ms), how long the rest stays down after
/// the voice stops and then takes to come back up, and how long before the voice it starts going
/// down (steps).
const DUCK_STEP: u64 = 480;
const DUCK_HOLD: u64 = 30;
const DUCK_RELEASE: u64 = 40;
const DUCK_ATTACK: u64 = 10;
/// How loud the voice must be to be heard (the root of its mean square, -1 to 1): about -34 dB.
const VOICE_LOUD: f32 = 0.02;

/// How loud the rest is at each of `count` samples from timeline sample `first` (1 as it is, down
/// to the ducking's level while any of the tracks `voices` is heard). The same whatever stretch is
/// asked for: it's worked out on steps fixed on the timeline.
fn duck_levels(own: &Recording, timeline: &Timeline, voices: &[usize], first: u64, count: usize) -> Vec<f32> {
    let level = timeline.ducking.level.clamp(0.0, 1.0);
    let voices: Vec<(usize, &Recording, u8)> =
        voices.iter().filter_map(|&v| timeline.tracks.get(v).and_then(|t| Some((v, timeline.recording(own, t.source)?, t.stream)))).collect();
    if voices.is_empty() {
        return vec![1.0; count];
    }
    let g0 = (first / DUCK_STEP).saturating_sub(DUCK_HOLD + DUCK_RELEASE);
    let g1 = first.saturating_add(count as u64) / DUCK_STEP + DUCK_ATTACK + 2;
    let heard: Vec<bool> = (g0..=g1)
        .map(|g| {
            voices.iter().any(|&(voice, rec, stream)| {
                let Some(src) = timeline.source_time(voice, to_us(g * DUCK_STEP)) else { return false };
                let pcm = rec.sound(stream, to_samples(src).saturating_sub(DUCK_STEP / 2), DUCK_STEP as usize);
                let ms = pcm.iter().map(|v| (f32::from(*v) / 32768.0).powi(2)).sum::<f32>() / pcm.len().max(1) as f32;
                ms.sqrt() > VOICE_LOUD
            })
        })
        .collect();
    // How far down the rest is at each step, 0 to 1: all the way while the voice is heard and a
    // moment after, coming back up after that, going down just before it.
    let down: Vec<f32> = (0..heard.len())
        .map(|i| {
            let behind = (0..=(DUCK_HOLD + DUCK_RELEASE) as usize).find(|&d| i.checked_sub(d).and_then(|j| heard.get(j)).copied().unwrap_or(false));
            let after = behind.map_or(0.0, |d| {
                let d = d as f32 - DUCK_HOLD as f32;
                if d <= 0.0 { 1.0 } else { 1.0 - d / DUCK_RELEASE as f32 }
            });
            let ahead = (1..=DUCK_ATTACK as usize).find(|&d| heard.get(i + d).copied().unwrap_or(false));
            let before = ahead.map_or(0.0, |d| 1.0 - d as f32 / DUCK_ATTACK as f32);
            let x = after.max(before).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        })
        .collect();
    (0..count as u64)
        .map(|k| {
            let s = first + k;
            let (g, f) = (s / DUCK_STEP, (s % DUCK_STEP) as f32 / DUCK_STEP as f32);
            let at = |g: u64| down.get(usize::try_from(g.saturating_sub(g0)).unwrap_or(usize::MAX)).copied().unwrap_or(0.0);
            let d = at(g) + (at(g + 1) - at(g)) * f;
            1.0 - d * (1.0 - level)
        })
        .collect()
}

/// How loud what track `track` plays is (dB of the full scale, the root of its mean square over
/// stretches of 0.4 s, near-silent ones left out), before its volume: none for a picture track or
/// one with nothing heard. At most a few hundred stretches are listened to, spread over it.
pub fn loudness(own: &Recording, timeline: &Timeline, track: usize) -> Option<f32> {
    const BLOCK: u64 = 19_200;
    const MOST: u64 = 600;
    let t = timeline.tracks.get(track).filter(|t| !t.kind.is_video())?;
    let rec = timeline.recording(own, t.source)?;
    // The stretches of the recording it plays, in samples.
    let spans: Vec<(u64, u64)> = t.clips.iter().map(|c| (to_samples(c.from), to_samples(c.from.saturating_add(c.source_len())))).collect();
    let total: u64 = spans.iter().map(|(a, b)| b.saturating_sub(*a) / BLOCK).sum();
    let every = (total / MOST).max(1);
    let mut powers = Vec::new();
    let mut n = 0u64;
    for (a, b) in spans {
        let mut s = a;
        while s.saturating_add(BLOCK) <= b && powers.len() < MOST as usize * 2 {
            if n.is_multiple_of(every) {
                let pcm = rec.sound(t.stream, s, BLOCK as usize);
                let ms = pcm.iter().map(|v| f64::from(*v) / 32768.0).map(|v| v * v).sum::<f64>() / pcm.len().max(1) as f64;
                powers.push(ms);
            }
            n += 1;
            s += BLOCK;
        }
    }
    // Near silence (pauses, below -60 dB) left out, then whatever is far quieter than the rest.
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let heard: Vec<f64> = powers.into_iter().filter(|p| *p > 1e-6).collect();
    let rough = mean(&heard)?;
    let loud: Vec<f64> = heard.iter().copied().filter(|p| *p > rough / 100.0).collect();
    let m = mean(&loud).unwrap_or(rough);
    Some((10.0 * m.log10()) as f32)
}

/// How loud a clip is `x` of the way (0 to 1) into a cross-fade it comes up in: the two together
/// keep the same loudness (a quarter of a sine wave).
fn cross_rise(x: f32) -> f32 {
    (x.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

/// The pointer's clicks heard (when its look says so), where the screens' clips play them: each
/// click of a recording that a clip of its screen plays is heard where it is on the timeline
/// (with several screens, while that one is the one shown).
fn mix_clicks(out: &mut [f32], own: &Recording, timeline: &Timeline, first: u64, count: usize) {
    let look = timeline.pointer;
    if !look.show || !look.click_sound {
        return;
    }
    let screens: Vec<usize> = (0..timeline.tracks.len()).filter(|&i| timeline.tracks.get(i).is_some_and(|t| t.kind == StreamKind::Screen)).collect();
    let several = screens.len() > 1;
    let end = first.saturating_add(count as u64);
    let len = crate::pointer::CLICK_SOUND_LEN as u64;
    for ti in screens {
        let Some(track) = timeline.tracks.get(ti).filter(|t| !t.muted) else { continue };
        let Some(rec) = timeline.recording(own, track.source) else { continue };
        let clicks = rec.pointer.clicks();
        if clicks.is_empty() {
            continue;
        }
        let own_screen = track.source == 0;
        for c in &track.clips {
            // The clicks this clip plays, if it plays near the samples asked for.
            let (at, clip_end) = (to_samples(c.at), to_samples(c.end()));
            if clip_end.saturating_add(len) <= first || at >= end {
                continue;
            }
            let (src_a, src_b) = (c.from, c.from.saturating_add(c.source_len()));
            let from = clicks.partition_point(|k| k.t < src_a);
            for k in clicks.iter().skip(from).take_while(|k| k.t < src_b).take(10_000) {
                let Some(at) = c.time_of(k.t) else { continue };
                if (own_screen && timeline.pointer_hidden_at(k.t)) || (several && timeline.screen_at(at) != Some(ti)) {
                    continue;
                }
                let start = to_samples(at);
                if start >= end || start.saturating_add(len) <= first {
                    continue;
                }
                for s in start.max(first)..start.saturating_add(len).min(end) {
                    let v = crate::pointer::click_sound((s - start) as usize);
                    let i = (s - first) as usize * 2;
                    if let Some(o) = out.get_mut(i..i + 2) {
                        o[0] += v;
                        o[1] += v;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use screengrabcraft_model::Color;

    use super::*;
    use crate::recording::{Header, RecordingWriter, StreamInfo};
    use crate::timeline::{Clip, VolumePoint};

    fn rec() -> Arc<Recording> {
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 1, kind: StreamKind::Microphone, name: String::new(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 2, kind: StreamKind::SystemSound, name: String::new(), width: 0, height: 0, channels: 2 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        for t in 0..20u64 {
            let shade = (t * 10) as u8;
            w.video_frame(0, t * 100_000, &Raster::filled(64, 48, Color::rgb(shade, 0, 0)).unwrap()).unwrap();
            w.audio(1, t * 4800, &vec![1000; 4800]).unwrap();
            w.audio(2, t * 4800, &[2000i16, -2000].repeat(4800)).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(2_000_000).unwrap())).unwrap())
    }

    /// A white screen (320 × 240, 3 s) with the pointer moving right along y = 100, a green
    /// square for its picture (its hot spot at its corner), a click at 2 s.
    fn rec_with_pointer() -> Arc<Recording> {
        use crate::pointer::{LEFT, SHOWING, Sample, Shape};
        let streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 320, height: 240, channels: 0 }];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.pointer_shape(&Shape { id: 1, hot: (0, 0), nominal: 16, pic: Raster::filled(16, 16, Color::rgb(0, 200, 0)).unwrap() }).unwrap();
        for t in 0..30u64 {
            w.video_frame(0, t * 100_000, &Raster::filled(320, 240, Color::WHITE).unwrap()).unwrap();
            let flags = SHOWING | if t == 20 { LEFT } else { 0 };
            w.pointer(&Sample { t: t * 100_000, x: 20.0 + t as f32 * 8.0, y: 100.0, flags, shape: 1 }).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(3_000_000).unwrap())).unwrap())
    }

    /// The owner, playing a video back: "it shows the text broken up". Made smaller by 4 to 3 (a
    /// 2560-wide screen shown 1920 wide), a line a pixel thin keeps the same weight wherever it
    /// falls; averaging whole pixels only made it solid in some places and half there in others,
    /// so letters came out uneven. A zoom easing in or out, or panning, shows the same evenness.
    #[test]
    fn text_made_smaller_keeps_every_stroke_the_same_weight() {
        let ink = |out: &Raster| -> f32 { (0..out.width()).map(|x| 255.0 - f32::from(out.pixel(x, 0).map_or(255, |p| p.r))).sum() };
        let line_at = |x0: u32| {
            let px: Vec<u8> = (0..24u32).flat_map(|x| if x == x0 { [0u8, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
            Raster::new(24, 1, px).unwrap()
        };
        let inks: Vec<f32> = (0..24).map(|x0| ink(&scale(&line_at(x0), 18, 1).unwrap())).collect();
        let (lo, hi) = inks.iter().fold((f32::MAX, 0.0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(hi - lo <= 2.0, "the line's weight wherever it falls: {inks:?}");
        assert!((lo - 255.0 * 18.0 / 24.0).abs() <= 2.0, "and its weight is its share: {inks:?}");
        // A zoom part of the way in, starting part of the way into a pixel: the same.
        let view = |x0: f32| crate::zoom::View { x: x0 / 24.0, y: 0.0, w: 20.5 / 24.0, h: 1.0 };
        let zoomed_inks: Vec<f32> = (2..18).map(|x0| ink(&zoomed(&line_at(x0), view(0.3), 15, 1).unwrap())).collect();
        let (lo, hi) = zoomed_inks.iter().fold((f32::MAX, 0.0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(hi - lo <= 2.0, "zoomed: {zoomed_inks:?}");
        // Made larger: the nearest pixel, as before; the same size: the same picture.
        let up = scale(&line_at(1), 48, 1).unwrap();
        assert_eq!((up.pixel(2, 0).unwrap().r, up.pixel(3, 0).unwrap().r, up.pixel(4, 0).unwrap().r), (0, 0, 255));
        assert_eq!(scale(&line_at(5), 24, 1).unwrap(), line_at(5));
    }

    /// Junk sizes and views are an error or an empty picture, never a panic.
    #[test]
    fn scaling_junk_is_said_not_panicked_over() {
        let pic = Raster::filled(7, 5, Color::WHITE).unwrap();
        assert!(scale(&pic, 0, 3).is_none());
        for v in [f32::NAN, f32::INFINITY, -3.0, 1e30, 0.0] {
            let view = crate::zoom::View { x: v, y: v, w: v, h: v };
            let _ = zoomed(&pic, view, 3, 2);
            let _ = resample(&pic, (v, v, v, v), 3, 2);
        }
        assert!(scale(&pic, 9000, 1).is_some());
    }

    #[test]
    fn the_recorded_pointer_is_on_the_video_where_it_was_and_follows_the_edits() {
        let r = rec_with_pointer();
        assert_eq!((r.pointer.samples().len(), r.pointer.shapes().len(), r.pointer.clicks().len()), (30, 1, 1));
        let mut tl = Timeline::new(&r);
        tl.pointer.smooth = 0.0;
        tl.pointer.clicks = false;
        let green = |pic: &Raster| -> Vec<(usize, usize)> {
            let w = pic.width() as usize;
            pic.pixels().chunks(4).enumerate().filter(|(_, p)| p[1] > 150 && p[0] < 80).map(|(i, _)| (i % w, i / w)).collect()
        };
        let mut c = Composer::new(r.clone(), &tl, 320, 240);
        // At 1 s it was at x = 100: its square from there.
        let at = green(&c.frame(&tl, 1_000_000));
        assert_eq!(at.len(), 16 * 16);
        assert_eq!((at[0], at[at.len() - 1]), ((100, 100), (115, 115)));
        // Twice as large: four times the pixels, from the same corner (where it points).
        tl.pointer.size = 2.0;
        let big = green(&c.frame(&tl, 1_000_000));
        assert!(big.len() > 900 && big[0].0 <= 101 && big[0].1 <= 101, "{} {:?}", big.len(), big.first());
        tl.pointer.size = 1.0;
        // Hidden: not on the video.
        tl.pointer.show = false;
        assert!(green(&c.frame(&tl, 1_000_000)).is_empty());
        tl.pointer.show = true;
        // The first second cut: at 0.5 s the video shows 1.5 s of the recording, pointer and all.
        tl.cut(0, 1_000_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 320, 240);
        assert_eq!(green(&c.frame(&tl, 500_000)).first(), Some(&(140, 100)));
        // A video made half the size: it's half the size, at half the place.
        let mut half = Composer::new(r.clone(), &tl, 160, 120);
        let small = green(&half.frame(&tl, 500_000));
        assert_eq!(small.first(), Some(&(70, 50)));
        assert!(small.len() >= 49 && small.len() <= 81, "{}", small.len());
        // A recording without a pointer is as it was.
        let plain = rec();
        let tl = Timeline::new(&plain);
        assert!(plain.pointer.is_empty());
        let _ = Composer::new(plain, &tl, 64, 48).frame(&tl, 0);
    }

    #[test]
    fn the_pointers_clicks_are_heard_where_the_edits_put_them() {
        let r = rec_with_pointer();
        let mut tl = Timeline::new(&r);
        let loud = |tl: &Timeline, us: u64| mix(&r, tl, to_samples(us), 960).iter().fold(0f32, |m, v| m.max(v.abs()));
        assert_eq!(loud(&tl, 2_000_000), 0.0, "not unless asked");
        tl.pointer.click_sound = true;
        assert!(loud(&tl, 2_000_000) > 0.1);
        assert_eq!(loud(&tl, 1_000_000), 0.0);
        // The first second cut: heard at 1 s; then twice as fast: at half a second.
        tl.cut(0, 1_000_000).unwrap();
        assert!(loud(&tl, 1_000_000) > 0.1 && loud(&tl, 2_000_000) == 0.0);
        tl.set_speed(0, 2_000_000, 200, None).unwrap();
        assert!(loud(&tl, 500_000) > 0.1);
        // The pointer or the screen hidden: none.
        tl.pointer.show = false;
        assert_eq!(loud(&tl, 500_000), 0.0);
        tl.pointer.show = true;
        tl.set_muted(0, true).unwrap();
        assert_eq!(loud(&tl, 500_000), 0.0);
    }

    /// A screen 64 × 48 with its right half blue, the rest red, for 2 s.
    fn rec_halves() -> Arc<Recording> {
        let streams = vec![StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 }];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let px: Vec<u8> = (0..48).flat_map(|_| (0..64).flat_map(|x| if x >= 32 { [0, 0, 255, 255] } else { [255, 0, 0, 255] })).collect();
        let pic = Raster::new(64, 48, px).unwrap();
        for t in 0..20u64 {
            w.video_frame(0, t * 100_000, &pic).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(2_000_000).unwrap())).unwrap())
    }

    #[test]
    fn a_zoom_fills_the_video_with_its_frame_and_lets_go_after() {
        use crate::layers::{Anim, AnimKind, Item, Placement, What};
        let r = rec_halves();
        let mut tl = Timeline::new(&r);
        // Into the right half's middle, at once, from 0.5 s to 1.5 s.
        let cut = Anim { kind: AnimKind::None, len: 0 };
        let zoom = Item {
            at: 500_000,
            len: 1_000_000,
            what: What::Zoom,
            place: Placement { x: 0.75, y: 0.5, w: 0.4, opacity: 1.0 },
            intro: cut,
            outro: cut,
            ..Item::default()
        };
        tl.place(zoom, None, 500_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let blue = Color::rgb(0, 0, 255);
        let zoomed = c.frame(&tl, 1_000_000);
        assert_eq!((zoomed.pixel(1, 1).unwrap(), zoomed.pixel(62, 46).unwrap()), (blue, blue), "all of it is the blue half");
        let whole = c.frame(&tl, 1_700_000);
        assert_eq!((whole.pixel(1, 1).unwrap(), whole.pixel(62, 1).unwrap()), (Color::rgb(255, 0, 0), blue), "the whole screen again");
        // Left out while one is being placed.
        c.zoom = false;
        assert_eq!(c.frame(&tl, 1_000_000).pixel(1, 1).unwrap(), Color::rgb(255, 0, 0));
        // A larger video of a zoom is smooth, not blocky: the edge between the halves is blended.
        let big = zoomed_edge();
        assert!(big.0 > 0 && big.1 > 0, "{big:?}");
    }

    #[test]
    fn with_motion_blur_a_zoom_going_in_is_blurred_and_one_held_still_is_not() {
        use crate::layers::{Anim, AnimKind, Item, Placement, What};
        let r = rec_halves();
        let mut tl = Timeline::new(&r);
        // Into the right half's middle, slowly, from 0.2 s to 1.9 s.
        let zoom = Item {
            at: 200_000,
            len: 1_700_000,
            what: What::Zoom,
            place: Placement { x: 0.75, y: 0.5, w: 0.4, opacity: 1.0 },
            intro: Anim { kind: AnimKind::Fade, len: 1_000_000 },
            outro: Anim { kind: AnimKind::None, len: 0 },
            ..Item::default()
        };
        tl.place(zoom, None, 200_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        // The edge between the halves, going in: one row's colours.
        let row = |c: &mut Composer, tl: &Timeline, t: u64| -> Vec<Color> { (0..64).map(|x| c.frame(tl, t).pixel(x, 24).unwrap()).collect() };
        let sharp = row(&mut c, &tl, 700_000);
        tl.motion_blur = crate::timeline::MotionBlur { on: true, amount: 1.0 };
        let soft = row(&mut c, &tl, 700_000);
        assert_ne!(sharp, soft, "going in, it's blurred");
        let between = |r: &[Color]| r.iter().filter(|p| p.r > 20 && p.b > 20).count();
        assert!(between(&soft) >= between(&sharp), "{} {}", between(&soft), between(&sharp));
        // Held in, it's as sharp as without.
        let held = row(&mut c, &tl, 1_600_000);
        tl.motion_blur.on = false;
        assert_eq!(held, row(&mut c, &tl, 1_600_000));
    }

    #[test]
    fn the_pointer_hidden_for_a_stretch_is_neither_seen_nor_heard_there() {
        let r = rec_with_pointer();
        let mut tl = Timeline::new(&r);
        tl.pointer.click_sound = true;
        let green = |pic: &Raster| pic.pixels().chunks(4).filter(|p| p[1] > 150 && p[0] < 80).count();
        let mut c = Composer::new(r.clone(), &tl, 320, 240);
        assert!(green(&c.frame(&tl, 1_000_000)) > 0);
        let loud = |tl: &Timeline| mix(&r, tl, to_samples(2_000_000), 4800).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(loud(&tl) > 0.1, "the click at 2 s is heard");
        tl.hide_pointer(900_000, 2_500_000).unwrap();
        assert_eq!(green(&c.frame(&tl, 1_000_000)), 0, "hidden");
        assert!(green(&c.frame(&tl, 2_700_000)) > 0, "after it, there again");
        assert!(loud(&tl) < 1e-6, "its click isn't heard");
    }

    /// The red and blue of the pixel at the halves' edge when a 4 × 2 picture is zoomed 8 times.
    fn zoomed_edge() -> (u8, u8) {
        let pic = Raster::new(4, 2, [[255u8, 0, 0, 255]; 2].into_iter().chain([[0, 0, 255, 255]; 2]).flatten().cycle().take(32).collect()).unwrap();
        let out = zoomed(&pic, crate::zoom::View { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }, 16, 2).unwrap();
        let p = out.pixel(8, 0).unwrap();
        (p.r, p.b)
    }

    #[test]
    fn the_picture_follows_the_edits() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.cut(500_000, 1_500_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        // At 0.6 s the edited video shows what was recorded at 1.6 s.
        assert_eq!(c.frame(&tl, 600_000).pixel(3, 3).unwrap().r, 160);
        assert_eq!(c.frame(&tl, 100_000).pixel(3, 3).unwrap().r, 10);
        // Past the end, black.
        assert_eq!(c.frame(&tl, 5_000_000).pixel(3, 3).unwrap(), Color::BLACK);
    }

    #[test]
    fn a_frozen_region_holds_the_screen_as_it_was_while_the_rest_plays_on() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        // The right half of the screen held from 0.5 s for a second.
        let freeze = crate::layers::freeze_item(0.75, 0.5, 0.5, 1.0, 1_000_000);
        tl.place(freeze, None, 500_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let at = |c: &mut Composer, tl: &Timeline, t: u64| {
            let f = c.frame(tl, t);
            (f.pixel(10, 20).unwrap().r, f.pixel(50, 20).unwrap().r)
        };
        assert_eq!(at(&mut c, &tl, 300_000), (30, 30), "before it, all of it plays");
        assert_eq!(at(&mut c, &tl, 1_200_000), (120, 50), "the left plays on, the right is as it was at 0.5 s");
        assert_eq!(at(&mut c, &tl, 1_600_000), (160, 160), "after it, all of it plays again");
        // A cut before it moves it, and what it holds with it.
        tl.cut(0, 200_000).unwrap();
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        assert_eq!(at(&mut c, &tl, 1_000_000), (120, 50));
        // Hidden with its layer, nothing's held.
        let l = tl.layers[0].id;
        tl.set_layer(l, Some(true), None, None).unwrap();
        assert_eq!(at(&mut c, &tl, 1_000_000), (120, 120));
    }

    #[test]
    fn a_transition_between_two_clips_blends_them_across_the_cut() {
        use crate::timeline::Blend;
        let r = rec();
        let mut tl = Timeline::new(&r);
        // 0.5 s to 1.5 s cut out: at 0.5 s the picture recorded at 0.5 s turns into that at 1.5 s.
        tl.cut(500_000, 1_500_000).unwrap();
        assert!(tl.set_transition(0, 0, Some(Blend::CrossFade), None).is_err(), "the first clip has none before it");
        tl.set_transition(0, 1, Some(Blend::CrossFade), Some(400_000)).unwrap();
        assert_eq!(tl.transition_span(0, 1).map(|(a, b, _)| (a, b)), Some((300_000, 700_000)));
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let red = |c: &mut Composer, tl: &Timeline, t: u64| c.frame(tl, t).pixel(3, 3).unwrap().r;
        // Before and after it, each clip as it is.
        assert_eq!(red(&mut c, &tl, 200_000), 20);
        assert_eq!(red(&mut c, &tl, 800_000), 180);
        // At the cut, halfway: between the one going (0.5 s: 50) and the one coming (1.5 s: 150).
        let mid = red(&mut c, &tl, 500_000);
        assert!((90..=110).contains(&mid), "{mid}");
        // Played back from before it, each moment is the same picture as asked for on its own.
        let mut fresh = Composer::new(r.clone(), &tl, 64, 48);
        assert_eq!(red(&mut fresh, &tl, 600_000), red(&mut c, &tl, 600_000));
        // A wipe to the right: the coming clip on the left, the going one still on the right.
        tl.set_transition(0, 1, Some(Blend::WipeRight), None).unwrap();
        let f = c.frame(&tl, 500_000);
        assert_eq!((f.pixel(2, 20).unwrap().r, f.pixel(61, 20).unwrap().r), (150, 50));
        // Moved apart, they don't meet: a plain cut again.
        tl.move_clip(0, 1, 600_000).unwrap();
        assert_eq!(tl.transition_span(0, 1), None);
        assert_eq!(red(&mut c, &tl, 450_000), 40);
    }

    #[test]
    fn sound_cross_fades_where_two_clips_meet() {
        use crate::timeline::Blend;
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.set_muted(2, true).unwrap();
        tl.split(1_000_000, Some(1)).unwrap();
        tl.set_transition(1, 1, Some(Blend::Push), Some(400_000)).unwrap();
        assert_eq!(tl.tracks[1].clips[1].transition.map(|x| x.kind), Some(Blend::CrossFade), "sound only cross-fades");
        // Across the cut the microphone's steady sound stays about as loud (the two together).
        let m = 1000.0 / 32768.0;
        for t in [850_000u64, 1_000_000, 1_150_000] {
            let s = mix(&r, &tl, to_samples(t), 1);
            assert!(s[0] > m * 0.95 && s[0] < m * 1.45, "{t}: {}", s[0]);
        }
        // Away from it, as it was.
        assert!((mix(&r, &tl, to_samples(500_000), 1)[0] - m).abs() < 1e-6);
    }

    #[test]
    fn the_volume_line_shapes_a_tracks_sound_and_stays_with_it_through_a_cut() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.set_muted(2, true).unwrap();
        let m = 1000.0 / 32768.0;
        // Silent at 0.5 s, back up by 1.5 s: halfway at 1 s.
        assert_eq!(tl.set_volume_point(1, None, 1_500_000, Some(1.0)).unwrap(), 0);
        assert_eq!(tl.set_volume_point(1, None, 500_000, Some(0.0)).unwrap(), 0);
        assert!(tl.set_volume_point(0, None, 500_000, None).is_err(), "the screen has no volume line");
        assert!(tl.set_volume_point(1, None, 9_000_000, None).is_err(), "not on a clip");
        let at = |tl: &Timeline, t: u64| mix(&r, tl, to_samples(t), 1)[0];
        assert!(at(&tl, 200_000).abs() < 1e-6);
        assert!((at(&tl, 1_000_000) - m * 0.5).abs() < 1e-4);
        assert!((at(&tl, 1_800_000) - m).abs() < 1e-6);
        // A point dragged: moved to 0.3 s, its level kept; one near it changed rather than added.
        assert_eq!(tl.set_volume_point(1, Some(0), 300_000, None).unwrap(), 0);
        tl.set_volume_point(1, None, 305_000, Some(0.5)).unwrap();
        assert_eq!(tl.tracks[1].points, vec![VolumePoint { at: 300_000, level: 0.5 }, VolumePoint { at: 1_500_000, level: 1.0 }]);
        // 0.2 s to 1.2 s cut out: what was heard at 1.5 s is at 0.5 s, and its point with it.
        tl.cut(200_000, 1_200_000).unwrap();
        assert_eq!(tl.volume_points_on_timeline(1), vec![(1, 500_000)]);
        assert!((at(&tl, 600_000) - m).abs() < 1e-6);
        tl.remove_volume_point(1, None).unwrap();
        assert!(tl.tracks[1].points.is_empty());
    }

    #[test]
    fn the_rest_is_lowered_while_the_voice_is_heard() {
        let streams = vec![
            StreamInfo { id: 1, kind: StreamKind::Microphone, name: String::new(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 2, kind: StreamKind::SystemSound, name: String::new(), width: 0, height: 0, channels: 1 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        for t in 0..30u64 {
            // A voice for the first second, then silence; music all along.
            let voice: Vec<i16> = (0..4800).map(|i| if t < 10 { if i % 20 < 10 { 8000 } else { -8000 } } else { 0 }).collect();
            w.audio(1, t * 4800, &voice).unwrap();
            w.audio(2, t * 4800, &vec![2000; 4800]).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(3_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        let music = 2000.0 / 32768.0;
        // What's heard less the voice (a square wave for its first second).
        let rest = |tl: &Timeline, t: u64| {
            let s = to_samples(t);
            let v = if t < 1_000_000 { if s % 20 < 10 { 8000.0 } else { -8000.0 } } else { 0.0 } / 32768.0;
            mix(&r, tl, s, 1)[0] - v
        };
        assert!((rest(&tl, 500_000) - music).abs() < 1e-6, "off: as it is");
        tl.ducking = crate::timeline::Ducking { on: true, level: 0.3 };
        assert!((rest(&tl, 500_000) - music * 0.3).abs() < 1e-4, "{}", rest(&tl, 500_000) / music);
        // A moment after the voice stops it's still down; well after, back up.
        assert!(rest(&tl, 1_200_000) < music * 0.5);
        assert!((rest(&tl, 2_500_000) - music).abs() < 1e-6);
        // The same however the sound is asked for, in one piece or a sample at a time.
        let whole = mix(&r, &tl, to_samples(900_000), 4800);
        let one = mix(&r, &tl, to_samples(900_000) + 3000, 1);
        assert!((whole[6000] - one[0]).abs() < 1e-6);
        // How loud each is.
        let voice = loudness(&r, &tl, 0).unwrap();
        assert!((voice - 20.0 * (8000.0f32 / 32768.0).log10()).abs() < 1.5, "{voice}");
        assert!((loudness(&r, &tl, 1).unwrap() - 20.0 * music.log10()).abs() < 0.5);
    }

    #[test]
    fn every_blend_goes_from_one_picture_to_the_other() {
        use crate::timeline::Blend;
        let a = Raster::filled(40, 30, Color::rgb(200, 0, 0)).unwrap();
        let b = Raster::filled(40, 30, Color::rgb(0, 0, 200)).unwrap();
        for kind in Blend::ALL {
            assert_eq!(blend_pictures(&a, &b, kind, 0.0).pixels(), a.pixels(), "{kind:?} starts on the one going");
            assert_eq!(blend_pictures(&a, &b, kind, 1.0).pixels(), b.pixels(), "{kind:?} ends on the one coming");
            // Of another size, or junk: no panic.
            let small = Raster::filled(7, 3, Color::WHITE).unwrap();
            assert_eq!(blend_pictures(&a, &small, kind, f32::NAN).width(), 40);
        }
    }

    #[test]
    fn a_clips_colours_and_crop_change_its_picture() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        assert_eq!(c.frame(&tl, 1_000_000).pixel(3, 3).unwrap(), Color::rgb(100, 0, 0));
        // Lighter, and grey.
        tl.set_clip_look(0, 0, |l| {
            l.brightness = 50;
            l.saturation = -100;
        })
        .unwrap();
        let p = c.frame(&tl, 1_000_000).pixel(3, 3).unwrap();
        assert!(p.r == p.g && p.g == p.b && (90..=98).contains(&p.r), "{p:?}");
        // More contrast: the dark darker.
        tl.set_clip_look(0, 0, |l| *l = crate::timeline::ClipLook { contrast: 100, ..crate::timeline::ClipLook::PLAIN }).unwrap();
        assert!(c.frame(&tl, 1_000_000).pixel(3, 3).unwrap().r < 100);
        // A sound track's clip has no colours; junk is kept in range.
        assert!(tl.set_clip_look(1, 0, |l| l.contrast = 10).is_err());
        tl.set_clip_look(0, 0, |l| {
            *l = crate::timeline::ClipLook {
                brightness: i8::MIN,
                contrast: i8::MAX,
                saturation: -128,
                crop: [9_999; 4],
                tint: [1, 2, 3],
                tint_amount: 250,
            }
        })
        .unwrap();
        let l = tl.tracks[0].clips[0].look;
        assert_eq!((l.brightness, l.contrast, l.saturation, l.crop), (-100, 100, -100, [450; 4]));
        assert_eq!((l.tint, l.tint_amount), ([1, 2, 3], 100));
        let _ = c.frame(&tl, 1_000_000);
        // A crop of the left fifth: what's left, its shape kept, in the middle of it.
        let v = crate::timeline::ClipLook { crop: [200, 0, 0, 0], ..crate::timeline::ClipLook::PLAIN }.view();
        assert!((v.x - 0.2).abs() < 1e-6 && (v.y - 0.1).abs() < 1e-6 && (v.w - 0.8).abs() < 1e-6 && (v.h - 0.8).abs() < 1e-6, "{v:?}");
    }

    #[test]
    fn the_screen_framed_is_smaller_on_its_background() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let before = c.frame(&tl, 1_000_000);
        tl.frame = crate::frame::ScreenFrame { size: 0.75, background: "#00ff00".into(), ..Default::default() };
        let out = c.frame(&tl, 1_000_000);
        assert_eq!(out.pixel(1, 1).unwrap(), Color::rgb(0, 255, 0), "the background round it");
        assert_eq!(out.pixel(32, 24).unwrap(), before.pixel(32, 24).unwrap(), "the screen in the middle");
        // Hidden, the screen isn't framed: no background either.
        tl.tracks[0].muted = true;
        assert_ne!(c.frame(&tl, 1_000_000).pixel(1, 1).unwrap(), Color::rgb(0, 255, 0));
    }

    #[test]
    fn ready_made_looks_tint_and_change_a_clips_colours() {
        use crate::timeline::{ClipLook, LOOKS};
        let grey = |v: u8| {
            let mut p = Raster::filled(2, 1, Color::rgb(v, v, v)).unwrap();
            p.pixels_mut()[4..7].copy_from_slice(&[200, 40, 40]);
            p
        };
        let look = |key: &str| LOOKS.iter().find(|n| n.key == key).unwrap().look;
        // Every look is different, named, and changes a picture.
        for (k, n) in LOOKS.iter().enumerate() {
            assert!(LOOKS.iter().skip(k + 1).all(|m| m.look != n.look && m.key != n.key), "{}", n.key);
            assert_eq!(ClipLook { crop: [10, 0, 0, 0], ..n.look }.named().map(|m| m.key), Some(n.key));
            let mut p = grey(128);
            adjust_colours(&mut p, n.look);
            assert_ne!(p, grey(128), "{}", n.key);
        }
        assert!(ClipLook::PLAIN.named().is_none());
        // Sepia: grey becomes brown, its lightness about kept; the red pixel too.
        let mut p = grey(128);
        adjust_colours(&mut p, look("sepia"));
        let (a, b) = (p.pixel(0, 0).unwrap(), p.pixel(1, 0).unwrap());
        assert!(a.r > a.g && a.g > a.b && (100..=170).contains(&a.r), "{a:?}");
        assert!(b.r > b.g && b.g > b.b, "{b:?}");
        // Warm reddens grey, cool blues it; black and white is grey.
        let mut w = grey(128);
        adjust_colours(&mut w, look("warm"));
        let mut c = grey(128);
        adjust_colours(&mut c, look("cool"));
        assert!(w.pixel(0, 0).unwrap().r > w.pixel(0, 0).unwrap().b && c.pixel(0, 0).unwrap().b > c.pixel(0, 0).unwrap().r);
        let mut bw = grey(128);
        adjust_colours(&mut bw, look("blackAndWhite"));
        let q = bw.pixel(1, 0).unwrap();
        assert!(q.r == q.g && q.g == q.b, "{q:?}");
        // A tint of nothing does nothing; a full tint of a strong colour stays in range.
        let mut p = grey(128);
        adjust_colours(&mut p, ClipLook { tint: [255, 0, 0], tint_amount: 0, ..ClipLook::PLAIN });
        assert_eq!(p, grey(128));
        let mut p = grey(250);
        adjust_colours(&mut p, ClipLook { tint: [0, 0, 255], tint_amount: 100, ..ClipLook::PLAIN });
        assert_eq!(p.pixel(0, 0).unwrap(), Color::rgb(0, 0, 255));
    }

    #[test]
    fn a_clip_played_backwards_shows_and_sounds_from_its_end() {
        // The microphone rising steadily from silence, a sample at a time.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 1, kind: StreamKind::Microphone, name: String::new(), width: 0, height: 0, channels: 1 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        for t in 0..10u64 {
            let shade = (t * 20) as u8;
            w.video_frame(0, t * 100_000, &Raster::filled(64, 48, Color::rgb(shade, 0, 0)).unwrap()).unwrap();
            w.audio(1, t * 4800, &(0..4800).map(|k| ((t * 4800 + k) / 2) as i16).collect::<Vec<_>>()).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        for track in 0..2 {
            tl.set_reverse(track, 0, true).unwrap();
        }
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        // At 0.05 s the last picture (0.9 s), at 0.95 s the first.
        assert_eq!(c.frame(&tl, 50_000).pixel(3, 3).unwrap().r, 180);
        assert_eq!(c.frame(&tl, 950_000).pixel(3, 3).unwrap().r, 0);
        // The sound falls where it rose: near its loudest at the start, near silence at the end.
        let at = |us: u64| mix(&r, &tl, to_samples(us), 4).iter().step_by(2).copied().collect::<Vec<f32>>();
        let (start, end) = (at(0), at(999_000));
        assert!(start[0] > 23_000.0 / 32768.0 && start.windows(2).all(|p| p[1] <= p[0]), "{start:?}");
        assert!(end[0] < 100.0 / 32768.0, "{end:?}");
    }

    #[test]
    fn sound_is_mixed_at_each_tracks_volume_and_muted_tracks_are_silent() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        let s = mix(&r, &tl, 100, 4);
        let (m, sl, sr) = (1000.0 / 32768.0, 2000.0 / 32768.0, -2000.0 / 32768.0);
        assert!((s[0] - (m + sl)).abs() < 1e-6 && (s[1] - (m + sr)).abs() < 1e-6);
        tl.set_muted(2, true).unwrap();
        tl.set_volume(1, 0.5).unwrap();
        let s = mix(&r, &tl, 100, 1);
        assert!((s[0] - m * 0.5).abs() < 1e-6 && (s[1] - m * 0.5).abs() < 1e-6);
        // The computer's sound played alone (unmuted): only it is heard.
        let mut alone = tl.clone();
        alone.set_muted(2, false).unwrap();
        alone.set_solo(2, true).unwrap();
        let s = mix(&r, &alone, 100, 1);
        assert!((s[0] - sl).abs() < 1e-6 && (s[1] - sr).abs() < 1e-6);
        // Where a clip was taken out there is silence.
        tl.split(1_000_000, Some(1)).unwrap();
        tl.delete_clip(1, 1).unwrap();
        assert!(mix(&r, &tl, to_samples(1_500_000), 10).iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_track_mixed_to_mono_sounds_the_same_from_both_sides() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.set_muted(1, true).unwrap();
        let s = mix(&r, &tl, 100, 1);
        assert!(s[0] > 0.05 && s[1] < -0.05, "its two sides apart: {s:?}");
        tl.set_mono(2, true).unwrap();
        let s = mix(&r, &tl, 100, 1);
        assert!(s[0].abs() < 1e-6 && s[1].abs() < 1e-6, "+ and - mixed into one: {s:?}");
        // The microphone (one side recorded) is the same either way; a picture track has no sound.
        tl.set_muted(1, false).unwrap();
        tl.set_mono(1, true).unwrap();
        let s = mix(&r, &tl, 100, 1);
        assert!((s[0] - 1000.0 / 32768.0).abs() < 1e-6 && s[0] == s[1]);
        assert!(tl.set_mono(0, true).is_err());
        assert!(tl.clone().checked(&r).tracks[2].mono, "kept");
    }

    #[test]
    fn a_part_is_heard_alone_wherever_it_is_and_however_loud() {
        use crate::align::Part;
        let r = rec();
        let mut tl = Timeline::new(&r);
        // Muted and quiet, the microphone is still heard alone, as recorded.
        tl.set_muted(1, true).unwrap();
        tl.set_volume(1, 0.1).unwrap();
        let mic = heard_alone(&r, &tl, &crate::layer_draw::NoMedia, Part::Track(1), 500_000, 4_000);
        assert_eq!(mic.len(), 4_000);
        assert!(mic.iter().all(|v| (v - 1000.0 / 32768.0).abs() < 1e-5), "{:?}", &mic[..4]);
        // Moved along by a second, it's heard from then.
        tl.lift(0, 1_000_000, Some(1)).unwrap();
        let moved = heard_alone(&r, &tl, &crate::layer_draw::NoMedia, Part::Track(1), 500_000, 8_000);
        assert!(moved[..3_900].iter().all(|v| *v == 0.0) && moved[4_100..].iter().all(|v| *v > 0.02));
        // The screen has no sound; an item that isn't there, none either.
        assert!(heard_alone(&r, &tl, &crate::layer_draw::NoMedia, Part::Track(0), 0, 100).iter().all(|v| *v == 0.0));
        assert!(heard_alone(&r, &tl, &crate::layer_draw::NoMedia, Part::Item { layer: 9, item: 9 }, 0, 100).iter().all(|v| *v == 0.0));
        assert!(heard_alone(&r, &tl, &crate::layer_draw::NoMedia, Part::Track(1), u64::MAX, 3).len() == 3);
    }

    #[test]
    fn played_faster_the_sound_is_heard_sooner_and_ends_with_the_video() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        // Only the microphone, and only from 1 s on.
        tl.set_muted(2, true).unwrap();
        tl.lift(0, 1_000_000, Some(1)).unwrap();
        let fast = mix_faster(&r, &tl, &crate::layer_draw::NoMedia, 0, 2.0, 0, 48_000);
        assert_eq!(fast.len(), 96_000);
        let loud = |s: &[f32]| s.iter().fold(0f32, |m, v| m.max(v.abs()));
        // Twice as fast from the start: the second recorded at 1 s is heard at half a second.
        assert!(loud(&fast[..2 * 20_000]) < 1e-4, "silent at first");
        assert!(loud(&fast[2 * 28_000..2 * 44_000]) > 0.02, "then the microphone");
        // From the playhead at 1.5 s: half a second of the video is a quarter, then silence.
        let from = mix_faster(&r, &tl, &crate::layer_draw::NoMedia, to_samples(1_500_000), 2.0, 0, 24_000);
        assert!(loud(&from[..2 * 9_000]) > 0.02 && loud(&from[2 * 14_000..]) < 1e-4);
        // In pieces as asked for while playing: the same as in one go.
        let step = crate::stretch::FRESH;
        let mut parts = mix_faster(&r, &tl, &crate::layer_draw::NoMedia, 0, 4.0, 0, step);
        parts.extend(mix_faster(&r, &tl, &crate::layer_draw::NoMedia, 0, 4.0, step as u64, step));
        assert_eq!(parts, mix_faster(&r, &tl, &crate::layer_draw::NoMedia, 0, 4.0, 0, step * 2));
        // Junk never panics.
        let _ = mix_faster(&r, &tl, &crate::layer_draw::NoMedia, u64::MAX, f64::NAN, u64::MAX / 2, 5);
    }

    #[test]
    fn played_backwards_the_sound_is_turned_round() {
        let r = rec();
        let tl = Timeline::new(&r);
        let ahead = mix_with(&r, &tl, &crate::layer_draw::NoMedia, 30_000, 4_800);
        let back = mix_backwards(&r, &tl, &crate::layer_draw::NoMedia, 34_800, 4_800);
        assert_eq!(back.len(), ahead.len());
        // The last sample first, each side kept on its side.
        assert_eq!(back[..2], ahead[ahead.len() - 2..]);
        assert_eq!(back[back.len() - 2..], ahead[..2]);
        assert!(back.iter().any(|v| v.abs() > 0.01), "there is sound in it");
        // Near the start, only what's before it.
        assert_eq!(mix_backwards(&r, &tl, &crate::layer_draw::NoMedia, 100, 4_800).len(), 200);
        assert!(mix_backwards(&r, &tl, &crate::layer_draw::NoMedia, 0, 4_800).is_empty());
    }

    #[test]
    fn a_sound_clip_fades_in_and_out_and_a_steady_hum_is_taken_out() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.set_muted(2, true).unwrap();
        let m = 1000.0 / 32768.0;
        let at = |tl: &Timeline, us: u64| mix(&r, tl, to_samples(us), 1)[0];
        // A second up from silence, half a second down to it, on the 2 s microphone.
        tl.set_fade(1, 0, Some(1_000_000), Some(500_000)).unwrap();
        assert!(at(&tl, 0).abs() < 1e-6);
        assert!((at(&tl, 500_000) - m * 0.5).abs() < m * 0.02, "half way up: {}", at(&tl, 500_000));
        assert!((at(&tl, 1_200_000) - m).abs() < 1e-6, "all the way up");
        assert!((at(&tl, 1_750_000) - m * 0.5).abs() < m * 0.02, "half way down");
        // Split in the middle: the first piece keeps the fade in, the second the fade out.
        tl.split(1_000_000, Some(1)).unwrap();
        let c = &tl.tracks[1].clips;
        assert_eq!((c[0].fade_in, c[0].fade_out, c[1].fade_in, c[1].fade_out), (1_000_000, 0, 0, 500_000));
        assert!((at(&tl, 1_200_000) - m).abs() < 1e-6);
        // The microphone's steady hum (all it has) is learnt as its noise and taken out.
        let mut tl = Timeline::new(&r);
        tl.set_muted(2, true).unwrap();
        tl.set_denoise(1, 1.0).unwrap();
        let after = at(&tl, 1_000_000);
        assert!(after.abs() < m * 0.3, "{after} of {m}");
        assert!(tl.set_denoise(0, 1.0).is_err(), "the screen has no noise to take out");
    }

    #[test]
    fn scaling_down_averages_and_sizes_fit_and_stay_even() {
        let mut r = Raster::filled(4, 2, Color::WHITE).unwrap();
        for i in [0usize, 4, 16, 20] {
            r.pixels_mut()[i..i + 3].copy_from_slice(&[0, 0, 0]);
        }
        let s = scale(&r, 2, 1).unwrap();
        assert_eq!(s.pixel(0, 0).unwrap().r, 0);
        assert_eq!(s.pixel(1, 0).unwrap().r, 255);
        assert_eq!(fit(3840, 2160, 1920, 1080), (1920, 1080));
        assert_eq!(fit(1201, 961, 1920, 1080), (1200, 960));
        assert_eq!(fit(5000, 100, 1920, 1080), (1920, 38));
    }

    #[test]
    fn without_the_screen_the_camera_is_the_picture() {
        // Recorded with the camera only: its pictures fill the video, as large as fits.
        let streams = vec![StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 64, height: 48, channels: 0 }];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let jpeg =
            screengrabcraft_render::encode(&Raster::filled(32, 18, Color::WHITE).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 90).unwrap();
        for t in 0..10u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap());
        let tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let f = c.frame(&tl, 300_000);
        // 32 × 18 made 64 × 36, in the middle: black above and below, white across.
        assert!(f.pixel(0, 24).unwrap().r > 200 && f.pixel(63, 24).unwrap().r > 200);
        assert_eq!(f.pixel(32, 2).unwrap().r, 0);
        assert_eq!(f.pixel(32, 46).unwrap().r, 0);
        // And on its own: a picture of any shape, into a picture of any size.
        for (cw, ch, ow, oh) in [(1, 1, 7, 3), (640, 480, 2, 2), (3, 900, 1280, 720), (16, 9, 1, 1)] {
            let mut out = Raster::filled(ow, oh, Color::BLACK).unwrap();
            fill_camera(&mut out, &Raster::filled(cw, ch, Color::WHITE).unwrap());
            assert!(out.pixels().as_chunks::<4>().0.iter().any(|p| p[0] == 255), "{cw}x{ch} into {ow}x{oh}");
        }
    }

    #[test]
    fn captions_light_up_word_by_word_as_they_are_said() {
        // Three words of five letters over three seconds: each about a second.
        let cue = Cue { start: 1_000_000, end: 4_000_000, speaker: Speaker::Others, text: "First  later after".into() };
        assert_eq!(words_said(&cue, 0), (0, 5), "before it, the first word");
        assert_eq!(words_said(&cue, 1_500_000), (0, 5));
        assert_eq!(words_said(&cue, 2_500_000), (5, 10));
        assert_eq!(words_said(&cue, 3_900_000), (10, 15));
        assert_eq!(words_said(&cue, 9_000_000), (15, 15), "after it, all of them said");
        let empty = Cue { text: "   ".into(), ..cue.clone() };
        assert_eq!(words_said(&empty, 2_000_000), (0, 0));
        // Drawn: the word being said in bright blue, where it is; the rest white, the words to
        // come fainter.
        let r = rec();
        let mut tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 320, 180);
        c.set_captions(Some(Arc::new(vec![cue])));
        let blue_x = |f: &Raster| -> Vec<u32> {
            (120..180u32)
                .flat_map(|y| (0..320u32).map(move |x| (x, y)))
                .filter(|(x, y)| f.pixel(*x, *y).is_some_and(|p| p.b > 200 && p.g > 180 && p.r < 120))
                .map(|(x, _)| x)
                .collect()
        };
        let f = c.frame(&tl, 1_500_000);
        assert!(blue_x(&f).is_empty(), "not unless asked");
        tl.captions.words = true;
        let (first, last) = (blue_x(&c.frame(&tl, 1_500_000)), blue_x(&c.frame(&tl, 3_500_000)));
        assert!(!first.is_empty() && !last.is_empty());
        let mean = |v: &[u32]| v.iter().sum::<u32>() / v.len().max(1) as u32;
        assert!(mean(&first) + 20 < mean(&last), "the first word, then the last: {} {}", mean(&first), mean(&last));
        let white = |f: &Raster| {
            (120..180u32)
                .flat_map(|y| (0..320u32).map(move |x| (x, y)))
                .filter(|(x, y)| f.pixel(*x, *y).is_some_and(|p| p.r > 230 && p.g > 230 && p.b > 230))
                .count()
        };
        assert!(white(&c.frame(&tl, 3_500_000)) > white(&c.frame(&tl, 1_500_000)), "more of it said, more of it full white");
    }

    #[test]
    fn captions_are_drawn_at_the_bottom_in_each_speakers_colour() {
        let r = rec();
        let tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 320, 180);
        let cues = vec![
            Cue { start: 0, end: 1_000_000, speaker: Speaker::You, text: "Hello there".into() },
            Cue { start: 500_000, end: 1_500_000, speaker: Speaker::Others, text: "Hi".into() },
        ];
        c.set_captions(Some(Arc::new(cues)));
        let bright = |f: &Raster, rows: std::ops::Range<u32>, yellow: bool| {
            rows.flat_map(|y| (0..f.width()).map(move |x| (x, y)))
                .filter_map(|(x, y)| f.pixel(x, y))
                .any(|p| p.r > 200 && p.g > 200 && if yellow { p.b < 150 } else { p.b > 200 })
        };
        // At 0.2 s only your line: yellow, in the bottom third, nothing at the top.
        let f = c.frame(&tl, 200_000);
        assert!(bright(&f, 120..180, true));
        assert!(!bright(&f, 0..100, true) && !bright(&f, 0..180, false));
        // At 0.7 s both: the others' white one too.
        let f = c.frame(&tl, 700_000);
        assert!(bright(&f, 90..180, false) && bright(&f, 90..180, true));
        // Past both, none.
        let f = c.frame(&tl, 1_600_000);
        assert!(!bright(&f, 0..180, true) && !bright(&f, 0..180, false));
        // At a video's size, for the eye (SGC_SHOTS=<folder>).
        if let Ok(dir) = std::env::var("SGC_SHOTS") {
            let mut pic = Raster::filled(1280, 720, Color::rgb(0xE8, 0xEC, 0xF2)).unwrap();
            let you = Cue { start: 0, end: 1, speaker: Speaker::You, text: "Here's the new login page: the button moved to the top right.".into() };
            let them = Cue { start: 0, end: 1, speaker: Speaker::Others, text: "It looks good to me.".into() };
            draw_captions(&mut pic, &[&them, &you]);
            let png = screengrabcraft_render::encode(&pic, screengrabcraft_model::ImageFormat::Png, 90).unwrap();
            std::fs::write(format!("{dir}/burned-captions.png"), png).unwrap();
        }
        // Any size of picture, any text: never a panic.
        for (w, h) in [(1, 1), (16, 16), (17, 3000), (3000, 17)] {
            let mut pic = Raster::filled(w, h, Color::BLACK).unwrap();
            let long = Cue { start: 0, end: 1, speaker: Speaker::Others, text: "word ".repeat(80) };
            draw_captions(&mut pic, &[&long, &long, &long]);
        }
    }

    #[test]
    fn a_camera_that_starts_late_shows_from_its_first_picture_on() {
        // The screen from the start, the camera only from 6 s (it was slow to start).
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 100, height: 60, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 32, height: 24, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.video_frame(0, 0, &Raster::filled(100, 60, Color::BLACK).unwrap()).unwrap();
        let jpeg =
            screengrabcraft_render::encode(&Raster::filled(32, 24, Color::WHITE).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 90).unwrap();
        for t in 60..100u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(10_000_000).unwrap())).unwrap());
        let tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 100, 60);
        let white = |f: &Raster| f.pixels().as_chunks::<4>().0.iter().filter(|p| p[0] > 200).count();
        assert_eq!(white(&c.frame(&tl, 3_000_000)), 0, "no camera before its first picture");
        assert!(white(&c.frame(&tl, 8_000_000)) > 100, "the camera in its corner after");
        assert!(white(&c.frame(&tl, 9_950_000)) > 100, "to the end");
    }

    #[test]
    fn hidden_tracks_are_left_out_and_a_camera_that_stopped_isnt_frozen() {
        // A white screen, and a grey camera that sends pictures for the first second only.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 100, height: 60, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 32, height: 24, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.video_frame(0, 0, &Raster::filled(100, 60, Color::WHITE).unwrap()).unwrap();
        let grey = Color::rgb(128, 128, 128);
        let jpeg = screengrabcraft_render::encode(&Raster::filled(32, 24, grey).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 90).unwrap();
        for t in 0..10u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(10_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        let (screen, camera) = (tl.find(StreamKind::Screen).unwrap(), tl.find(StreamKind::Camera).unwrap());
        let count = |f: &Raster, pick: &dyn Fn(&[u8; 4]) -> bool| f.pixels().as_chunks::<4>().0.iter().filter(|p| pick(p)).count();
        let is_grey = |p: &[u8; 4]| (100..160).contains(&p[0]);
        let is_white = |p: &[u8; 4]| p[0] > 230;
        let mut c = Composer::new(r.clone(), &tl, 100, 60);
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &is_grey) > 100 && count(&f, &is_white) > 1000, "both shown");
        // The camera hidden: the screen alone.
        tl.set_muted(camera, true).unwrap();
        let f = c.frame(&tl, 500_000);
        assert_eq!(count(&f, &is_grey), 0);
        // The screen hidden instead: the camera is the picture.
        tl.set_muted(camera, false).unwrap();
        tl.set_muted(screen, true).unwrap();
        let f = c.frame(&tl, 500_000);
        assert_eq!(count(&f, &is_white), 0);
        assert!(count(&f, &is_grey) > 1000);
        // Long after the camera's last picture: no frozen camera.
        tl.set_muted(screen, false).unwrap();
        let f = c.frame(&tl, 6_000_000);
        assert_eq!(count(&f, &is_grey), 0);
    }

    #[test]
    fn the_cameras_green_screen_or_learnt_background_shows_the_screen_through() {
        use crate::keyer::{GREEN, Remove};
        // A white screen; a camera of a green screen with a red box (the person) in its middle.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 200, height: 100, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 80, height: 60, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.video_frame(0, 0, &Raster::filled(200, 100, Color::WHITE).unwrap()).unwrap();
        let mut cam = Raster::filled(80, 60, Color::rgb(GREEN[0], GREEN[1], GREEN[2])).unwrap();
        for y in 10..60u32 {
            for x in 30..50u32 {
                let i = ((y * 80 + x) * 4) as usize;
                cam.pixels_mut()[i..i + 3].copy_from_slice(&[0xE0, 0x20, 0x20]);
            }
        }
        let jpeg = screengrabcraft_render::encode(&cam, screengrabcraft_model::ImageFormat::Jpeg, 95).unwrap();
        for t in 0..10u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        tl.camera.shape = CameraShape::Rectangle;
        tl.camera.size = 0.5;
        let mut c = Composer::new(r.clone(), &tl, 200, 100);
        let count = |f: &Raster, pick: &dyn Fn(&[u8; 4]) -> bool| f.pixels().as_chunks::<4>().0.iter().filter(|p| pick(p)).count();
        let green = |p: &[u8; 4]| p[1] > 120 && p[0] < 80;
        let red = |p: &[u8; 4]| p[0] > 180 && p[1] < 80;
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &green) > 1000, "the green screen as recorded");
        // Its colour taken away: the screen shows there, the person stays.
        tl.camera.remove = Remove::Colour;
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &green) < 20, "{}", count(&f, &green));
        assert!(count(&f, &red) > 300);
        // The background learnt instead (no plate yet: the camera as it is, until it's learnt).
        tl.camera.remove = Remove::Background;
        assert!(count(&c.frame(&tl, 500_000), &green) > 1000);
        let mut matte = vec![0u8; 80 * 60];
        for y in 10..60usize {
            for x in 30..50usize {
                matte[y * 80 + x] = 255;
            }
        }
        let learnt = crate::keyer::learn(&[(
            screengrabcraft_render::decode(&jpeg).unwrap(),
            screengrabcraft_render::matte::Matte::new(80, 60, matte).unwrap(),
        )]);
        r.set_plate(learnt.unwrap());
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &green) < 60, "{}", count(&f, &green));
        assert!(count(&f, &red) > 300);
        // Without the screen the camera is the picture: what's taken away is black.
        tl.camera.remove = Remove::Colour;
        tl.set_muted(0, true).unwrap();
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &green) < 20 && count(&f, &red) > 300);
        // For a see-through video, see-through there instead (the person solid).
        c.see_through = true;
        let f = c.frame(&tl, 500_000);
        let (clear, solid_red) = (count(&f, &|p| p[3] == 0), count(&f, &|p| p[3] == 255 && p[0] > 180 && p[1] < 80));
        assert!(clear > 5000 && solid_red > 300, "{clear} {solid_red}");
        c.see_through = false;
        // A picture of the media bin behind the person instead (the screen shown or not).
        struct Blue;
        impl crate::layer_draw::MediaStore for Blue {
            fn picture(&self, _id: u32, _t: u64) -> Option<Arc<Raster>> {
                Some(Arc::new(Raster::filled(40, 40, Color::rgb(20, 40, 230)).unwrap()))
            }
            fn sound(&self, _id: u32, _first: u64, count: usize) -> Vec<f32> {
                vec![0.0; count * 2]
            }
        }
        c.set_media(Arc::new(Blue));
        let blue = |p: &[u8; 4]| p[2] > 180 && p[0] < 80 && p[1] < 80;
        tl.camera.behind = crate::timeline::Behind::Picture(7);
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &blue) > 1000 && count(&f, &red) > 300 && count(&f, &green) < 20, "{}", count(&f, &blue));
        tl.set_muted(0, false).unwrap();
        let (f, white) = (c.frame(&tl, 500_000), |p: &[u8; 4]| p[0] > 240 && p[1] > 240 && p[2] > 240);
        assert!(count(&f, &blue) > 1000 && count(&f, &red) > 300, "over the screen too");
        let screen_left = count(&f, &white);
        // Blurred: the room shows behind, soft (its green, washed with the person's red), not the
        // screen; the person sharp in front.
        tl.camera.behind = crate::timeline::Behind::Blur;
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &blue) == 0 && count(&f, &red) > 300);
        assert!(count(&f, &|p: &[u8; 4]| p[1] > 90 && p[0] < 150 && p[2] < 120) > 800, "the room, blurred");
        assert_eq!(count(&f, &white), screen_left, "the screen round the camera as it was");
        // Nothing taken away: nothing behind, whatever's chosen.
        tl.camera.remove = Remove::Nothing;
        assert!(count(&c.frame(&tl, 500_000), &green) > 1000);
    }

    #[test]
    fn the_camera_full_screen_puts_the_screen_in_its_corner() {
        // A white screen and a grey camera for 2 s; the camera full screen for the first second.
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 100, height: 60, channels: 0 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 32, height: 24, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.video_frame(0, 0, &Raster::filled(100, 60, Color::WHITE).unwrap()).unwrap();
        let grey = Color::rgb(128, 128, 128);
        let jpeg = screengrabcraft_render::encode(&Raster::filled(40, 30, grey).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 90).unwrap();
        for t in 0..20u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
        }
        let r = Arc::new(Recording::open(Box::new(w.finish(2_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        tl.set_camera_full(0, 1_000_000, true).unwrap();
        tl.camera.corner = Corner::TopLeft;
        tl.camera.shape = CameraShape::Circle;
        let mut c = Composer::new(r.clone(), &tl, 100, 60);
        let count = |f: &Raster, pick: &dyn Fn(&[u8; 4]) -> bool| f.pixels().as_chunks::<4>().0.iter().filter(|p| pick(p)).count();
        let is_grey = |p: &[u8; 4]| (100..160).contains(&p[0]);
        let is_white = |p: &[u8; 4]| p[0] > 230;
        // Swapped: grey over most of it, the white screen small at the top left (not a circle).
        let f = c.frame(&tl, 500_000);
        assert!(count(&f, &is_grey) > 3000, "{}", count(&f, &is_grey));
        assert!(count(&f, &is_white) > 100 && count(&f, &is_white) < 1000, "{}", count(&f, &is_white));
        assert!(f.pixel(8, 6).is_some_and(|p| p.r > 230) && f.pixel(80, 50).is_some_and(|p| (100..160).contains(&p.r)));
        // After it: the screen again, the camera in its corner.
        let f = c.frame(&tl, 1_500_000);
        assert!(count(&f, &is_white) > 4000 && count(&f, &is_grey) < 1000);
        // Saved and read back, made safe for the recording: kept; off the camera's end, cut short.
        tl.camera_full.push([1_900_000, 9_000_000]);
        let back = serde_json::from_str::<Timeline>(&serde_json::to_string(&tl).unwrap()).unwrap().checked(&r);
        assert_eq!(back.camera_full, vec![[0, 1_000_000], [1_900_000, 2_000_000]]);
        // Junk read from a file: put in order, joined, kept inside, or dropped.
        let mut junk = Timeline::new(&r);
        junk.camera_full = vec![[5, 1], [500_000, 700_000], [0, 600_000], [u64::MAX - 1, u64::MAX], [3, 4]];
        assert_eq!(junk.checked(&r).camera_full, vec![[0, 700_000]]);
        // A recording without a camera keeps none.
        let mut none = Timeline::new(&rec());
        none.camera_full = vec![[0, 1_000_000]];
        assert!(none.checked(&rec()).camera_full.is_empty());
    }

    #[test]
    fn the_camera_lands_in_its_corner_and_a_circle_leaves_the_corners_alone() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.camera.corner = Corner::TopLeft;
        tl.camera.shape = CameraShape::Circle;
        tl.camera.size = 0.5;
        let mut out = Raster::filled(100, 100, Color::BLACK).unwrap();
        overlay_camera(&mut out, &Raster::filled(40, 30, Color::WHITE).unwrap(), &tl);
        // Margin 3 (2.5 %), a 50 px circle: its middle is white, its box's corner isn't.
        assert_eq!(out.pixel(28, 28).unwrap().r, 255);
        assert_eq!(out.pixel(4, 4).unwrap().r, 0);
        assert_eq!(out.pixel(80, 80).unwrap().r, 0);
    }

    #[test]
    fn a_border_goes_round_the_camera_inside_its_shape() {
        let r = rec();
        let mut tl = Timeline::new(&r);
        tl.camera.corner = Corner::TopLeft;
        tl.camera.shape = CameraShape::Rectangle;
        tl.camera.size = 0.5;
        let red = Color::rgb(255, 0, 0);
        let draw = |tl: &Timeline| {
            let mut out = Raster::filled(100, 100, Color::BLACK).unwrap();
            overlay_camera(&mut out, &Raster::filled(40, 30, Color::WHITE).unwrap(), tl);
            out
        };
        // None: white to the edge (the camera is 50 × 38 at 3, 3).
        assert_eq!(draw(&tl).pixel(3, 20).unwrap(), Color::WHITE);
        tl.camera.border = 0.1;
        tl.camera.border_color = red;
        let out = draw(&tl);
        // About 4 px of red at each edge, the picture inside, nothing outside.
        for (x, y) in [(3, 20), (5, 20), (52, 20), (28, 3), (28, 40)] {
            assert_eq!(out.pixel(x, y).unwrap(), red, "{x}, {y}");
        }
        assert_eq!(out.pixel(28, 20).unwrap(), Color::WHITE);
        assert_eq!(out.pixel(1, 20).unwrap(), Color::BLACK);
        // A circle's border is a ring: the box's corners stay as they were.
        tl.camera.shape = CameraShape::Circle;
        let out = draw(&tl);
        assert_eq!(out.pixel(4, 4).unwrap(), Color::BLACK);
        assert_eq!(out.pixel(4, 28).unwrap(), red);
        assert_eq!(out.pixel(28, 28).unwrap(), Color::WHITE);
        // Any width asked for is kept within bounds, and see-through borders let the picture show.
        for border in [f32::NAN, -1.0, 99.0] {
            tl.camera.border = border;
            let _ = draw(&tl);
        }
        tl.camera.shape = CameraShape::Rectangle;
        tl.camera.border = 0.1;
        tl.camera.border_color = Color::rgba(255, 0, 0, 0);
        assert_eq!(draw(&tl).pixel(3, 20).unwrap(), Color::WHITE);
    }

    #[test]
    fn a_mirrored_camera_is_flipped_left_to_right() {
        let streams = vec![StreamInfo { id: 3, kind: StreamKind::Camera, name: "Cam".into(), width: 64, height: 48, channels: 0 }];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        // White on the left, black on the right.
        let px: Vec<u8> = (0..32 * 24).flat_map(|i| if i % 32 < 16 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect();
        let pic = Raster::new(32, 24, px).unwrap();
        let jpeg = screengrabcraft_render::encode(&pic, screengrabcraft_model::ImageFormat::Jpeg, 95).unwrap();
        w.jpeg_frame(3, 0, &jpeg).unwrap();
        let r = Arc::new(Recording::open(Box::new(w.finish(1_000_000).unwrap())).unwrap());
        let mut tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 64, 48);
        let f = c.frame(&tl, 100_000);
        assert!(f.pixel(8, 24).unwrap().r > 200 && f.pixel(56, 24).unwrap().r < 50);
        tl.camera.mirror = true;
        let f = c.frame(&tl, 100_000);
        assert!(f.pixel(8, 24).unwrap().r < 50 && f.pixel(56, 24).unwrap().r > 200);
    }

    /// Two cameras and no screen: a red one (the first) and a blue one; and two microphones, the
    /// first speaking in the second half, the computer's sound throughout.
    fn two_cameras_two_voices() -> Arc<Recording> {
        let streams = vec![
            StreamInfo { id: 1, kind: StreamKind::SystemSound, name: String::new(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 2, kind: StreamKind::Microphone, name: "Headset".into(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 4, kind: StreamKind::Microphone, name: "Desk mic".into(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Red".into(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 7, kind: StreamKind::Camera, name: "Blue".into(), width: 64, height: 48, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        let jpeg =
            |c: Color| screengrabcraft_render::encode(&Raster::filled(64, 48, c).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 95).unwrap();
        for t in 0..20u64 {
            w.jpeg_frame(3, t * 100_000, &jpeg(Color::rgb(220, 20, 20))).unwrap();
            w.jpeg_frame(7, t * 100_000, &jpeg(Color::rgb(20, 20, 220))).unwrap();
            w.audio(1, t * 4800, &[3000i16; 4800]).unwrap();
            w.audio(2, t * 4800, &[0i16; 4800]).unwrap();
            // The desk microphone heard from 1 s on.
            w.audio(4, t * 4800, &[if t >= 10 { 8000i16 } else { 0 }; 4800]).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(2_000_000).unwrap())).unwrap())
    }

    #[test]
    fn without_the_screen_the_first_camera_shown_fills_the_picture_and_the_others_go_over_it() {
        let r = two_cameras_two_voices();
        let mut tl = Timeline::new(&r);
        let mut c = Composer::new(r.clone(), &tl, 160, 120);
        let blueish = |p: Color| p.b > 150 && p.r < 100;
        let reddish = |p: Color| p.r > 150 && p.b < 100;
        // The first fills it, the second in its corner (bottom left) over it.
        let f = c.frame(&tl, 500_000);
        assert!(reddish(f.pixel(120, 30).unwrap()), "{:?}", f.pixel(120, 30));
        assert!(blueish(f.pixel(20, 103).unwrap()), "{:?}", f.pixel(20, 103));
        // The first hidden: the second fills the picture.
        let first = tl.main_camera().unwrap();
        tl.set_muted(first, true).unwrap();
        let f = c.frame(&tl, 500_000);
        assert!(blueish(f.pixel(120, 30).unwrap()) && blueish(f.pixel(20, 103).unwrap()));
        // The second moved to the top right and hidden too: nothing but black.
        let second = tl.camera_tracks()[1];
        tl.camera_layout_mut(Some(second)).unwrap().corner = Corner::TopRight;
        tl.set_muted(first, false).unwrap();
        let f = c.frame(&tl, 500_000);
        assert!(blueish(f.pixel(140, 15).unwrap()) && reddish(f.pixel(20, 103).unwrap()));
        tl.set_muted(first, true).unwrap();
        tl.set_muted(second, true).unwrap();
        assert_eq!(c.frame(&tl, 500_000).pixel(80, 60).unwrap(), Color::BLACK);
    }

    #[test]
    fn the_rest_goes_down_under_any_of_the_microphones() {
        let r = two_cameras_two_voices();
        let mut tl = Timeline::new(&r);
        tl.ducking = crate::timeline::Ducking { on: true, level: 0.25 };
        assert_eq!(voice_tracks(&tl).len(), 2, "both microphones are voices");
        // Before the desk microphone speaks the computer's sound is as it was; while it does, a
        // quarter as loud, under the voice.
        let quiet = mix(&r, &tl, to_samples(300_000), 1);
        assert!((quiet[0] - 3000.0 / 32768.0).abs() < 1e-3, "{quiet:?}");
        let under = mix(&r, &tl, to_samples(1_600_000), 1);
        assert!((under[0] - (8000.0 + 3000.0 * 0.25) / 32768.0).abs() < 2e-3, "{under:?}");
        // The desk microphone muted: only the silent headset is a voice, and nothing goes down.
        let desk = tl.tracks.iter().position(|t| t.stream == 4).unwrap();
        tl.set_muted(desk, true).unwrap();
        assert_eq!(voice_tracks(&tl).len(), 1);
        let back = mix(&r, &tl, to_samples(1_600_000), 1);
        assert!((back[0] - 3000.0 / 32768.0).abs() < 1e-3, "{back:?}");
    }

    // ---- several recordings in one video ----

    /// A made-up take: `secs` of a screen of one colour (its red going up a tenth at a time, so
    /// where it is shows), a microphone humming at `level`, a camera of `cam`; the pointer at
    /// `(x, 20)` all along, clicking at 1 s.
    pub(crate) fn take(secs: u64, screen: Color, level: i16, cam: Color, x: f32) -> Arc<Recording> {
        use crate::pointer::{LEFT, SHOWING, Sample, Shape};
        let streams = vec![
            StreamInfo { id: 0, kind: StreamKind::Screen, name: String::new(), width: 64, height: 48, channels: 0 },
            StreamInfo { id: 1, kind: StreamKind::Microphone, name: "Headset".into(), width: 0, height: 0, channels: 1 },
            StreamInfo { id: 3, kind: StreamKind::Camera, name: "Webcam".into(), width: 32, height: 24, channels: 0 },
        ];
        let mut w = RecordingWriter::new(Vec::new(), &Header { version: 1, created: String::new(), fps: 10, streams }).unwrap();
        w.pointer_shape(&Shape { id: 1, hot: (0, 0), nominal: 4, pic: Raster::filled(4, 4, Color::rgb(0, 250, 0)).unwrap() }).unwrap();
        let jpeg = screengrabcraft_render::encode(&Raster::filled(32, 24, cam).unwrap(), screengrabcraft_model::ImageFormat::Jpeg, 95).unwrap();
        for t in 0..secs * 10 {
            let c = Color::rgb(screen.r.saturating_add(t as u8), screen.g, screen.b);
            w.video_frame(0, t * 100_000, &Raster::filled(64, 48, c).unwrap()).unwrap();
            w.audio(1, t * 4800, &[level; 4800]).unwrap();
            w.jpeg_frame(3, t * 100_000, &jpeg).unwrap();
            let flags = SHOWING | if t == 10 { LEFT } else { 0 };
            w.pointer(&Sample { t: t * 100_000, x, y: 20.0, flags, shape: 1 }).unwrap();
        }
        Arc::new(Recording::open(Box::new(w.finish(secs * 1_000_000).unwrap())).unwrap())
    }

    /// The first take (2 s, red, its hum at 1000) with a second (3 s, blue, its hum at -3000)
    /// added after it.
    pub(crate) fn two_takes() -> (Arc<Recording>, Arc<Recording>, Timeline) {
        let first = take(2, Color::rgb(100, 0, 0), 1000, Color::rgb(250, 250, 0), 10.0);
        let second = take(3, Color::rgb(0, 0, 200), -3000, Color::rgb(0, 250, 250), 50.0);
        let mut tl = Timeline::new(&first);
        // (No rings round the clicks: they'd be on the pictures looked at.)
        tl.pointer.clicks = false;
        let end = tl.length();
        let (id, made) = tl.add_recording("C:/Captures/Take 2.sgvideo", second.clone(), end, None, &[]).unwrap();
        assert_eq!((id, made.len()), (1, 3));
        (first, second, tl)
    }

    /// The colour in the middle of a picture.
    fn middle(pic: &Raster) -> Color {
        pic.pixel(pic.width() / 2, pic.height() / 2).unwrap()
    }

    #[test]
    fn a_recording_added_at_the_end_plays_its_pictures_and_sound_after_the_first() {
        let (first, _, tl) = two_takes();
        assert_eq!(tl.length(), 5_000_000, "both, one after the other");
        // Its tracks above the first's: its screen, its microphone, its camera; each one clip.
        assert_eq!(tl.tracks.iter().map(|t| (t.source, t.stream)).collect::<Vec<_>>()[..3], [(1, 0), (1, 1), (1, 3)]);
        assert!(tl.tracks[..3].iter().all(|t| t.clips == vec![Clip::new(2_000_000, 0, 3_000_000)]));
        let mut c = Composer::new(first.clone(), &tl, 64, 48);
        // The first take's screen for its two seconds (its red 1.5 s in), then the second's (blue,
        // its own 0.5 s in).
        let a = middle(&c.frame(&tl, 1_500_000));
        assert!(a.r >= 110 && a.b < 30, "{a:?}");
        let b = middle(&c.frame(&tl, 2_500_000));
        assert!(b.b > 150 && b.r <= 10, "{b:?}");
        assert_eq!(b.r, 5, "its own time: half a second in");
        // Each camera in the corner in its turn.
        let corner = |pic: &Raster| pic.pixel(55, 42).unwrap();
        assert!(corner(&c.frame(&tl, 1_000_000)).g > 200 && corner(&c.frame(&tl, 1_000_000)).b < 60);
        assert!(corner(&c.frame(&tl, 3_000_000)).b > 200);
        // The sound: each take's hum while it plays.
        let at = |us: u64| mix(&first, &tl, to_samples(us), 1)[0];
        assert!((at(1_000_000) - 1000.0 / 32768.0).abs() < 1e-4, "{}", at(1_000_000));
        assert!((at(3_000_000) + 3000.0 / 32768.0).abs() < 1e-4, "{}", at(3_000_000));
        assert!(at(5_100_000).abs() < 1e-6, "silence after both");
        // The pointer of the screen shown, where it was in its own recording.
        let mut tl = tl;
        tl.pointer.smooth = 0.0;
        tl.pointer.clicks = false;
        let green = |pic: &Raster| pic.pixels().chunks(4).position(|p| p[1] > 200 && p[0] < 80 && p[2] < 80).map(|i| i % 64);
        let (one, two) = (green(&c.frame(&tl, 1_200_000)).unwrap(), green(&c.frame(&tl, 3_200_000)).unwrap());
        assert!((10..=12).contains(&one) && (50..=52).contains(&two), "{one} {two}");
        // The second's screen hidden: black there (the first ends), its camera still on.
        tl.set_muted(0, true).unwrap();
        let hid = c.frame(&tl, 2_500_000);
        assert_eq!(middle(&hid), Color::BLACK);
    }

    #[test]
    fn where_both_play_the_one_added_later_is_on_top_and_hiding_it_shows_the_other() {
        let first = take(2, Color::rgb(100, 0, 0), 1000, Color::rgb(250, 250, 0), 10.0);
        let second = take(1, Color::rgb(0, 0, 200), -3000, Color::rgb(0, 250, 250), 50.0);
        let mut tl = Timeline::new(&first);
        tl.add_recording("Take 2.sgvideo", second, 500_000, None, &[]).unwrap();
        let mut c = Composer::new(first.clone(), &tl, 64, 48);
        assert!(middle(&c.frame(&tl, 200_000)).r >= 100, "the first alone");
        assert!(middle(&c.frame(&tl, 1_000_000)).b > 150, "the second over it");
        assert!(middle(&c.frame(&tl, 1_700_000)).r >= 100, "the first again after the second ends");
        // Both heard together.
        let both = mix(&first, &tl, to_samples(1_000_000), 1)[0];
        assert!((both - (1000.0 - 3000.0) / 32768.0).abs() < 1e-4, "{both}");
        // The second's screen moved under the first's: the first shows.
        tl.move_track(0, 99).unwrap();
        assert!(middle(&c.frame(&tl, 1_000_000)).r >= 100);
    }

    #[test]
    fn cutting_and_splitting_work_across_both_recordings() {
        let (first, _, mut tl) = two_takes();
        // From 1.5 s (the first's) to 3 s (a second into the other's): both close up.
        tl.cut(1_500_000, 3_000_000).unwrap();
        assert_eq!(tl.length(), 3_500_000);
        let mut c = Composer::new(first.clone(), &tl, 64, 48);
        assert_eq!(middle(&c.frame(&tl, 1_400_000)).r, 114, "the first, 1.4 s in");
        let b = middle(&c.frame(&tl, 1_600_000));
        assert_eq!((b.r, b.b > 150), (11, true), "the second, 1.1 s into it");
        assert!((mix(&first, &tl, to_samples(1_600_000), 1)[0] + 3000.0 / 32768.0).abs() < 1e-4);
        // Split across every track and the second half of the other's moved later: a gap.
        tl.split(2_500_000, None).unwrap();
        let k = tl.clip_at(0, 3_000_000).unwrap();
        tl.move_clip(0, k, 4_000_000).unwrap();
        assert_eq!(middle(&c.frame(&tl, 3_000_000)), Color::BLACK, "nothing of either there");
        assert!(middle(&c.frame(&tl, 4_100_000)).b > 150);
        // Faster, backwards, a look: as on the first's tracks.
        let first_clip = tl.clip_at(0, 1_600_000).unwrap();
        tl.set_reverse(0, first_clip, true).unwrap();
        tl.set_clip_look(0, first_clip, |l| l.saturation = -100).unwrap();
        let grey = middle(&c.frame(&tl, 1_600_000));
        assert!(grey.r.abs_diff(grey.b) < 30, "{grey:?}");
        assert!(tl.set_speed(0, 3_000_000, 200, None).is_ok());
    }

    #[test]
    fn a_recording_that_isnt_found_is_black_and_silent_and_nothing_breaks() {
        let (first, _, tl) = two_takes();
        // Saved and read back: the other recording listed but not read (its file is missing).
        let json = serde_json::to_string(&tl).unwrap();
        let back: Timeline = serde_json::from_str(&json).unwrap();
        let back = back.checked(&first);
        assert_eq!(back.sources.unread().len(), 1);
        assert_eq!(back.tracks.len(), 6, "its tracks kept, as saved");
        assert_eq!(back.length(), 5_000_000);
        assert_eq!(back.track_label(0, &first), "Screen · Take 2");
        let mut c = Composer::new(first.clone(), &back, 64, 48);
        assert_eq!(middle(&c.frame(&back, 3_000_000)), Color::BLACK);
        assert!(mix(&first, &back, to_samples(3_000_000), 4800).iter().all(|s| s.abs() < 1e-6), "silent");
        assert!(loudness(&first, &back, 1).is_none());
        // The first is as it was.
        assert!(middle(&c.frame(&back, 1_000_000)).r >= 100);
        // Found again: it plays.
        let mut found = back.clone();
        assert!(found.attach_source(1, take(3, Color::rgb(0, 0, 200), -3000, Color::rgb(0, 250, 250), 50.0)));
        assert!(!found.attach_source(7, first.clone()), "not one of the video's");
        assert!(middle(&c.frame(&found, 3_000_000)).b > 150);
        // A track of a recording that isn't listed goes; junk numbers are safe.
        let mut junk = back.clone();
        junk.tracks[0].source = 42;
        junk.tracks[1].clips = vec![Clip::new(u64::MAX, u64::MAX, u64::MAX)];
        let junk = junk.checked(&first);
        assert_eq!(junk.tracks.len(), 5);
        let _ = Composer::new(first.clone(), &junk, 64, 48).frame(&junk, u64::MAX / 2);
        let _ = mix(&first, &junk, u64::MAX / 8, 100);
    }

    #[test]
    fn edits_saved_before_videos_had_several_recordings_read_and_save_as_they_were() {
        let first = take(2, Color::rgb(100, 0, 0), 1000, Color::rgb(250, 250, 0), 10.0);
        let mut tl = Timeline::new(&first);
        tl.cut(0, 500_000).unwrap();
        let json = serde_json::to_value(&tl).unwrap();
        assert!(json.get("sources").is_none(), "nothing new is written for a video of one recording");
        assert!(json["tracks"].as_array().unwrap().iter().all(|t| t.get("source").is_none()));
        assert!(json["cameras"].as_array().is_none_or(|c| c.iter().all(|c| c.get("source").is_none())));
        // An old file's edits (no sources, no source on a track) read as they were.
        let back: Timeline = serde_json::from_value(json).unwrap();
        assert_eq!(back.clone().checked(&first), tl.clone().checked(&first));
        assert!(back.tracks.iter().all(|t| t.source == 0) && back.sources.is_empty());
    }

    #[test]
    fn zooms_follow_the_clicks_and_the_pointer_of_each_recording_where_it_plays() {
        use crate::zoom::{ClickAt, Follow, PointerAt, Pointing, follow_clicks_of, follow_pointer_of};
        let (first, second, tl) = two_takes();
        // Each take clicked a second in: on the timeline at 1 s and at 3 s.
        let clicks =
            |r: &Recording| -> Vec<ClickAt> { r.pointer.clicks().iter().map(|c| ClickAt { t: c.t, x: c.x / 64.0, y: c.y / 48.0 }).collect() };
        let way =
            |r: &Recording| -> Vec<PointerAt> { r.pointer.samples().iter().map(|p| PointerAt { t: p.t, x: p.x / 64.0, y: p.y / 48.0 }).collect() };
        let (c1, c2, w1, w2) = (clicks(&first), clicks(&second), way(&first), way(&second));
        let both = [Pointing { source: 0, way: &w1, clicks: &c1 }, Pointing { source: 1, way: &w2, clicks: &c2 }];
        let zooms = follow_clicks_of(&tl, &both, 0.5);
        let covers = |at: u64| zooms.iter().any(|z| z.at <= at && at < z.end());
        assert!(covers(1_000_000) && covers(3_000_000), "{:?}", zooms.iter().map(|z| (z.at, z.end())).collect::<Vec<_>>());
        // Only the first's: nothing at 3 s.
        let one = follow_clicks_of(&tl, &both[..1], 0.5);
        assert!(!one.iter().any(|z| z.at <= 3_000_000 && 3_000_000 < z.end()));
        // The pointer followed (over longer takes): in on each take's spot while it plays.
        let (first, second) = (take(6, Color::rgb(100, 0, 0), 0, Color::BLACK, 10.0), take(6, Color::rgb(0, 0, 200), 0, Color::BLACK, 50.0));
        let mut tl = Timeline::new(&first);
        tl.add_recording("Take 2.sgvideo", second.clone(), 6_000_000, None, &[]).unwrap();
        let (c1, c2, w1, w2) = (clicks(&first), clicks(&second), way(&first), way(&second));
        let both = [Pointing { source: 0, way: &w1, clicks: &c1 }, Pointing { source: 1, way: &w2, clicks: &c2 }];
        let follow = follow_pointer_of(&tl, &both, Follow { zoom: 2.0, smooth: 0.5 });
        assert!(!follow.is_empty());
        let mut z = tl.clone();
        let mut layer = None;
        for item in follow {
            let at = item.at;
            layer = Some(z.place(item, layer, at).unwrap().0);
        }
        // The closest it goes in on each take, and where.
        let closest =
            |from: u64, to: u64| (from..to).step_by(50_000).map(|t| crate::zoom::view_at(&z, t)).min_by(|a, b| a.w.total_cmp(&b.w)).unwrap();
        let (a, b) = (closest(0, 6_000_000), closest(6_000_000, 12_000_000));
        assert!(a.w < 0.9 && b.w < 0.9, "{a:?} {b:?}");
        assert!(a.x + a.w / 2.0 < b.x + b.w / 2.0, "the first's pointer is at the left, the second's at the right: {a:?} {b:?}");
    }

    #[test]
    fn picked_streams_are_tracks_and_those_left_out_are_hidden_or_muted() {
        let first = take(2, Color::rgb(100, 0, 0), 1000, Color::rgb(250, 250, 0), 10.0);
        let second = take(1, Color::rgb(0, 0, 200), -3000, Color::rgb(0, 250, 250), 50.0);
        let mut tl = Timeline::new(&first);
        // Only its screen and microphone, the microphone muted.
        let (id, made) = tl.add_recording("Take 2.sgvideo", second.clone(), 2_000_000, Some(&[0, 1]), &[1]).unwrap();
        assert_eq!(made, vec![0, 1]);
        assert!(!tl.tracks[0].muted && tl.tracks[1].muted);
        assert!(mix(&first, &tl, to_samples(2_500_000), 1)[0].abs() < 1e-6, "muted");
        tl.show_streams(id, &[0, 1]).unwrap();
        assert!((mix(&first, &tl, to_samples(2_500_000), 1)[0] + 3000.0 / 32768.0).abs() < 1e-4, "heard once shown");
        assert!(tl.show_streams(9, &[]).is_err());
        // Refused: a track it hasn't, nothing to add.
        assert!(tl.add_recording("x.sgvideo", second.clone(), 0, Some(&[9]), &[]).is_err());
        assert!(tl.add_recording("x.sgvideo", second.clone(), 0, Some(&[]), &[]).is_err());
        assert!(tl.add_recording("   ", second, 0, None, &[]).is_err(), "no path");
    }
}

//! Zoom and pan: an item of a layer that zooms the screen's picture into part of it for as long
//! as it lasts. It eases in from the whole picture and back out again (its entrance and exit say
//! how long; None is a cut), and when one zoom touches the next the picture pans straight from
//! one to the other without going out in between. Only the screen (and the pointer on it) is
//! zoomed: the camera, the layers' items and the captions stay where they are on the video.

use crate::layers::{Anim, AnimKind, Item, Key, LayerKind, MAX_KEYS, Placement, What};
use crate::recording::StreamKind;
use crate::timeline::Timeline;

/// The part of the screen shown, in shares of the picture: its left, top, width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl View {
    /// All of the picture.
    pub const WHOLE: View = View { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    /// Whether it shows (nearly) all of the picture.
    pub fn is_whole(&self) -> bool {
        self.w >= 0.999 && self.h >= 0.999
    }

    fn lerp(a: View, b: View, f: f32) -> View {
        let f = if f.is_finite() { f.clamp(0.0, 1.0) } else { 1.0 };
        let m = |p: f32, q: f32| p + (q - p) * f;
        View { x: m(a.x, b.x), y: m(a.y, b.y), w: m(a.w, b.w), h: m(a.h, b.h) }
    }

    /// The same view on a picture `w × h`: its left, top, width and height in pixels, kept on it.
    /// A view that isn't a number (a damaged project) is the whole picture, not a panic.
    pub fn pixels(&self, w: u32, h: u32) -> (f32, f32, f32, f32) {
        let (fw, fh) = (w.max(1) as f32, h.max(1) as f32);
        let or = |v: f32, whole: f32| if v.is_nan() { whole } else { v };
        let vw = (or(self.w, 1.0) * fw).clamp(1.0, fw);
        let vh = (or(self.h, 1.0) * fh).clamp(1.0, fh);
        ((or(self.x, 0.0) * fw).clamp(0.0, fw - vw), (or(self.y, 0.0) * fh).clamp(0.0, fh - vh), vw, vh)
    }
}

/// The least of the picture a zoom shows: ten times larger.
pub const MIN_SHARE: f32 = 0.1;

/// How long a zoom takes to go in, and out, unless set otherwise.
pub const EASE_US: u64 = 600_000;

/// The share of the picture a zoom of this size shows (its width and height alike, as it keeps
/// the video's shape).
pub fn share(w: f32) -> f32 {
    if w.is_finite() { w.clamp(MIN_SHARE, 1.0) } else { 1.0 }
}

/// What a zoom item shows once it's in: its frame, the video's shape, about its middle and kept
/// on the picture.
pub fn frame(item: &Item) -> View {
    frame_of(item.place)
}

/// The frame a zoom placed so shows.
fn frame_of(place: Placement) -> View {
    let s = share(place.w);
    let mid = |v: f32| if v.is_finite() { v } else { 0.5 };
    let x = (mid(place.x) - s / 2.0).clamp(0.0, 1.0 - s);
    let y = (mid(place.y) - s / 2.0).clamp(0.0, 1.0 - s);
    View { x, y, w: s, h: s }
}

/// Slow at both ends, as a camera moves.
fn ease(f: f32) -> f32 {
    let f = if f.is_finite() { f.clamp(0.0, 1.0) } else { 1.0 };
    f * f * (3.0 - 2.0 * f)
}

/// Every zoom of the shown picture layers, by when it starts.
fn zooms(timeline: &Timeline) -> Vec<&Item> {
    let mut v: Vec<&Item> = timeline
        .layers
        .iter()
        .filter(|l| l.kind == LayerKind::Picture && !l.hidden)
        .flat_map(|l| l.items.iter())
        .filter(|i| matches!(i.what, What::Zoom) && i.len > 0)
        .collect();
    v.sort_by_key(|i| (i.at, i.end()));
    v
}

/// How long a zoom's way in (or out) lasts: none for a cut, at most half the zoom.
fn ease_len(item: &Item, kind: AnimKind, len: u64) -> u64 {
    if kind == AnimKind::None { 0 } else { len.min(item.len / 2) }
}

/// The part of the screen shown at timeline time `t`.
pub fn view_at(timeline: &Timeline, t: u64) -> View {
    let zs = zooms(timeline);
    // The zoom that began last of those under the playhead.
    let Some(i) = zs.iter().rposition(|z| z.at <= t && t < z.end()) else { return View::WHOLE };
    let Some(z) = zs.get(i) else { return View::WHOLE };
    // Where its keyframes have it then (a zoom with them pans along them; one that follows the
    // pointer goes along the camera's way, on into the touching ones that follow it too).
    let along = if z.follow { followed(&zs, i, t) } else { None };
    let target = along.unwrap_or_else(|| frame(&z.placed_at(t)));
    // Touching (or under) the one before, it pans from there; touching the next, it stays in
    // until that one takes over.
    let before = i.checked_sub(1).and_then(|p| zs.get(p)).filter(|p| p.end() >= z.at).map(|p| frame(&p.placed_at(p.end())));
    let after = zs.get(i + 1).is_some_and(|n| n.at <= z.end());
    let (into, left) = (t.saturating_sub(z.at), z.end().saturating_sub(t));
    let len_in = ease_len(z, z.intro.kind, z.intro.len);
    let len_out = ease_len(z, z.outro.kind, z.outro.len);
    if into < len_in {
        return View::lerp(before.unwrap_or(View::WHOLE), target, ease(into as f32 / len_in as f32));
    }
    if !after && left < len_out {
        return View::lerp(View::WHOLE, target, ease(left as f32 / len_out as f32));
    }
    target
}

/// Whether any zoom is on the timeline.
pub fn any(timeline: &Timeline) -> bool {
    !zooms(timeline).is_empty()
}

/// A click of the recording: when (in its own time) and where (shares of the screen).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickAt {
    pub t: u64,
    pub x: f32,
    pub y: f32,
}

/// How long before its first click a zoom that follows the clicks starts going in.
pub const LEAD_US: u64 = 800_000;
/// How long after its last click it stays in.
pub const LINGER_US: u64 = 1_800_000;
/// Clicks further apart than this are zoomed on apart.
pub const APART_US: u64 = 2_500_000;
/// The shortest zoom made.
pub const SHORTEST_US: u64 = 2_400_000;
/// Zooms closer together than this are joined (the picture pans from one to the next).
const JOIN_US: u64 = 1_200_000;
/// The most zooms made at once.
pub const MAX_FOLLOW: usize = 300;

/// Zooms that follow the clicks: ordinary zoom items (each to be placed on a layer, edited or
/// deleted like any), one for each run of clicks near each other in time and place, going in a
/// little before the first and out a while after the last, their frame `share` of the screen
/// about the clicks' middle. Clicks the edits leave out make none, nor do those where a zoom is
/// already. Those close together touch, so the picture pans from one to the next.
pub fn follow_clicks(timeline: &Timeline, clicks: &[ClickAt], share_of: f32) -> Vec<Item> {
    follow_clicks_of(timeline, &[Pointing { source: 0, way: &[], clicks }], share_of)
}

/// One of the video's recordings' pointer, to follow: which recording (0: the video's own), where
/// the pointer went while it showed, and its clicks (its own time, shares of its screen).
#[derive(Clone, Copy, Debug)]
pub struct Pointing<'a> {
    pub source: u32,
    pub way: &'a [PointerAt],
    pub clicks: &'a [ClickAt],
}

/// [`follow_clicks`], with the clicks of every recording the video's screens play from, each
/// where its own screen shows them.
pub fn follow_clicks_of(timeline: &Timeline, pointing: &[Pointing<'_>], share_of: f32) -> Vec<Item> {
    let s = share(share_of);
    let on = clicks_on(timeline, pointing);
    // Runs of clicks: near in time, and inside one frame.
    let mut runs: Vec<Vec<(u64, f32, f32)>> = Vec::new();
    for c in on {
        let joins = runs.last().is_some_and(|run| {
            let (n, sx, sy) = run.iter().fold((0.0f32, 0.0f32, 0.0f32), |(n, x, y), p| (n + 1.0, x + p.1, y + p.2));
            let (mx, my) = (sx / n.max(1.0), sy / n.max(1.0));
            run.last().is_some_and(|l| c.0.saturating_sub(l.0) <= APART_US) && (c.1 - mx).abs() < s * 0.4 && (c.2 - my).abs() < s * 0.4
        });
        match runs.last_mut() {
            Some(run) if joins => run.push(c),
            _ => runs.push(vec![c]),
        }
    }
    let end = timeline.length();
    let taken: Vec<(u64, u64)> = zooms(timeline).iter().map(|z| (z.at, z.end())).collect();
    let mut out: Vec<Item> = Vec::new();
    for run in runs {
        let (Some(first), Some(last)) = (run.first(), run.last()) else { continue };
        let n = run.len() as f32;
        let (x, y) = (run.iter().map(|p| p.1).sum::<f32>() / n, run.iter().map(|p| p.2).sum::<f32>() / n);
        let mut at = first.0.saturating_sub(LEAD_US);
        let stop = last.0.saturating_add(LINGER_US).max(at.saturating_add(SHORTEST_US)).min(end);
        if taken.iter().any(|(a, b)| *a < stop && at < *b) {
            continue;
        }
        if let Some(prev) = out.last_mut()
            && at < prev.end().saturating_add(JOIN_US)
        {
            // Near (or over) the one before: they touch, the picture panning from it to this.
            let meet = at.max(prev.at.saturating_add(SHORTEST_US / 2));
            prev.len = meet - prev.at;
            at = meet;
        }
        if stop < at.saturating_add(SHORTEST_US / 2) {
            continue;
        }
        out.push(Item {
            at,
            len: stop - at,
            what: What::Zoom,
            place: Placement { x, y, w: s, opacity: 1.0 },
            intro: Anim { kind: AnimKind::Fade, len: EASE_US },
            outro: Anim { kind: AnimKind::Fade, len: EASE_US },
            ..Item::default()
        });
        if out.len() >= MAX_FOLLOW {
            break;
        }
    }
    out
}

/// Where each click plays on the timeline (a clip played twice shows it twice), in order, its
/// place kept on the screen: each recording's where its screen's clips play them (with several
/// screens, where that one is the one playing). Clicks the edits leave out, or that aren't
/// numbers, are left out.
fn clicks_on(timeline: &Timeline, pointing: &[Pointing<'_>]) -> Vec<(u64, f32, f32)> {
    let screens: Vec<usize> = (0..timeline.tracks.len()).filter(|&i| timeline.tracks.get(i).is_some_and(|t| t.kind == StreamKind::Screen)).collect();
    let several = screens.len() > 1;
    let mut on: Vec<(u64, f32, f32)> = Vec::new();
    for p in pointing.iter().take(crate::sources::MAX_SOURCES + 1) {
        for &ti in &screens {
            let Some(track) = timeline.tracks.get(ti).filter(|t| t.source == p.source) else { continue };
            for c in track.clips.iter().filter(|c| !c.hold) {
                for k in p.clicks.iter().take(100_000) {
                    if !(k.x.is_finite() && k.y.is_finite()) {
                        continue;
                    }
                    if let Some(at) = c.time_of(k.t)
                        && (!several || timeline.screen_playing_at(at) == Some(ti))
                    {
                        on.push((at, k.x.clamp(0.0, 1.0), k.y.clamp(0.0, 1.0)));
                    }
                }
                if on.len() >= MAX_CLICKS_ON {
                    break;
                }
            }
        }
    }
    on.sort_by_key(|c| c.0);
    on
}

/// The most clicks looked at on the timeline.
const MAX_CLICKS_ON: usize = 400_000;

// ---- A camera that follows the pointer ----
//
// The camera is worked out a moment at a time over the edited video (as the viewer sees it):
//
// 1. What it's after: in on a frame where the pointer settles or clicks, the frame dragged along
//    as the pointer works near its edges (inside, small moves are left alone), out to the whole
//    screen when the pointer goes far or fast (from when it set off: it's all recorded), or
//    nothing happens for a while.
// 2. That tidied: a stay in too short to be worth it is left out, and so is the stretch around
//    another zoom (the owner's own zooms show as they are).
// 3. Then the camera goes after it, a little ahead (so it arrives with the pointer, not after):
//    its place and its size each no faster than a speed, then through a critically damped spring.
//    Both keep a way that only ever goes one way doing so, and the spring is smooth in its speed and
//    its change of speed, so it never jerks, overshoots or wobbles. Its place is where its frame
//    sits in the room the picture leaves it (0 at the left, 1 at the right), so whatever its size,
//    the frame never leaves the picture.
//
// The way is kept as zoom items (ordinary zooms, to move or delete) whose keyframes hold it to
// within `FOLLOW_TOL`. They're marked as following the pointer, and `view_at` goes through them as
// one smooth curve (a cubic, as steep through each keyframe as its neighbours say and never so
// steep that it overshoots them), on through the touching zooms either side. The usual keyframes
// would ease to a stop at each one (or, along a path, stop at the ends of each zoom and turn the
// zoom at its keyframes), so a camera's way kept in them would stutter.

/// Where the pointer was at a moment of the recording (its own time; shares of the screen).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerAt {
    pub t: u64,
    pub x: f32,
    pub y: f32,
}

/// How a camera that follows the pointer goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    /// How close it goes in: the screen shown this many times larger (in [`FOLLOW_ZOOMS`]).
    pub zoom: f32,
    /// How smoothly it moves: 0 brisk, 1 slow and gentle.
    pub smooth: f32,
}

impl Default for Follow {
    fn default() -> Follow {
        Follow { zoom: 1.5, smooth: 0.5 }
    }
}

/// How close a camera that follows the pointer may go in (times larger).
pub const FOLLOW_ZOOMS: std::ops::RangeInclusive<f32> = 1.1..=4.0;
/// How often the camera is worked out: as often as a screen shows a picture.
pub const FOLLOW_HZ: u64 = 60;
/// The most moments it's worked out at (a very long video less often).
const FOLLOW_STEPS: u64 = 400_000;
/// The camera's way is kept by its keyframes to within this (shares of the screen).
pub const FOLLOW_TOL: f32 = 0.0005;
/// The most zoom items it makes.
pub const MAX_FOLLOW_ITEMS: usize = 600;
/// The most keyframes one stretch in is kept with.
const MAX_STRETCH_KEYS: usize = 20_000;
/// The most of the pointer's way looked at.
const MAX_WAY: usize = 1_000_000;
/// The pointer moving no further than this (shares of the screen) is still...
const SETTLE_R: f32 = 0.015;
/// ...and still this long after it moved, it has settled there: the camera goes in.
const SETTLE_US: u64 = 450_000;
/// Nothing moved or clicked for this long, the pointer is idle: the camera goes out.
pub const IDLE_US: u64 = 4_000_000;
/// In for at least this long before going out for being idle.
const MIN_IN_US: u64 = 1_500_000;
/// A stay in shorter than this isn't made: it would only bob in and out.
const SHORT_IN_US: u64 = 1_200_000;
/// The pointer this share of the frame beyond it has gone far: out.
const FAR: f32 = 0.12;
/// The pointer moving this far (shares of the screen) in `FAST_US`, and out of the frame, has
/// gone fast across the screen: out.
const FAST_D: f32 = 0.28;
const FAST_US: u64 = 300_000;
/// Inside the frame, the pointer nearer an edge than this share of it drags the frame along;
/// further in, it's left alone (so small moves don't move the camera).
const MARGIN: f32 = 0.22;
/// The pointer still this long was resting: leaving there, it set off somewhere.
const PAUSE_US: u64 = 150_000;
/// Gone far, the camera goes out from when the pointer set off for there (it's all recorded, so
/// that's known), but from no further back than this.
const BACK_US: u64 = 1_000_000;
/// From this long before another zoom to its end, the camera stays out.
const CLEAR_US: u64 = 5_000_000;
/// Within this of the whole screen (shares), the camera is out.
const WHOLE_EPS: f64 = 0.0005;

/// How the camera goes, from how close and how smoothly it's asked to.
struct Tune {
    /// The share of the screen shown when in.
    share: f64,
    /// How quick the spring is (per second): critically damped, so it never overshoots.
    omega: f64,
    /// The fastest it pans (shares of the screen a second, at its closest).
    pan: f64,
    /// The fastest it zooms (of the log of its size, a second).
    zoom: f64,
    /// How far ahead it looks, so it arrives with the pointer.
    lead: u64,
    /// The least it stays out before going in on another spot (so it's seen to go out).
    min_out: u64,
}

impl Tune {
    fn of(how: Follow) -> Tune {
        let (lo, hi) = (*FOLLOW_ZOOMS.start(), *FOLLOW_ZOOMS.end());
        let zoom = if how.zoom.is_finite() { how.zoom.clamp(lo, hi) } else { 1.5 };
        let k = f64::from(if how.smooth.is_finite() { how.smooth.clamp(0.0, 1.0) } else { 0.5 });
        let mix = |brisk: f64, gentle: f64| brisk + (gentle - brisk) * k;
        Tune {
            share: 1.0 / f64::from(zoom),
            omega: mix(7.0, 2.6),
            pan: mix(0.9, 0.3),
            zoom: mix(1.6, 0.5),
            lead: mix(150_000.0, 450_000.0) as u64,
            min_out: mix(700_000.0, 1_600_000.0) as u64,
        }
    }
}

/// A critically damped spring: where it is, and how fast it goes (a second).
#[derive(Clone, Copy)]
struct Spring {
    x: f64,
    v: f64,
}

impl Spring {
    /// `dt` seconds on toward `to`, as such a spring goes (exactly, whatever the step).
    fn step(&mut self, to: f64, omega: f64, dt: f64) {
        let y = self.x - to;
        let e = (-omega * dt).exp();
        let c = self.v + omega * y;
        self.x = to + (y + c * dt) * e;
        self.v = (self.v - omega * c * dt) * e;
    }
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// `a` moved toward `b`, no further than `most`.
fn toward(a: (f64, f64), b: (f64, f64), most: f64) -> (f64, f64) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let d = dx.hypot(dy);
    if d <= most || d <= 0.0 { b } else { (a.0 + dx / d * most, a.1 + dy / d * most) }
}

/// Where a frame `s` wide starts to have `c` in its middle, kept on the picture.
fn centred(c: f32, s: f32) -> f32 {
    (c - s / 2.0).clamp(0.0, (1.0 - s).max(0.0))
}

/// A frame starting at `at`, `s` wide, dragged along by the pointer at `p` near its edges.
fn leash(at: f32, p: f32, s: f32) -> f32 {
    let m = s * MARGIN;
    let at = if p < at + m {
        p - m
    } else if p > at + s - m {
        p - s + m
    } else {
        at
    };
    at.clamp(0.0, (1.0 - s).max(0.0))
}

/// How far `p` is outside the frame at `(left, top)`, `s` wide (0 inside it).
fn outside(frame: (f32, f32), s: f32, p: (f32, f32)) -> f32 {
    let (l, t) = frame;
    (l - p.0).max(p.0 - (l + s)).max(t - p.1).max(p.1 - (t + s)).max(0.0)
}

/// The pointer's way made safe: numbers only, on the screen, in order, one sample a moment.
fn clean_way(way: &[PointerAt]) -> Vec<PointerAt> {
    let mut v: Vec<PointerAt> = way
        .iter()
        .take(MAX_WAY)
        .filter(|p| p.x.is_finite() && p.y.is_finite() && p.t < u64::MAX / 4)
        .map(|p| PointerAt { t: p.t, x: p.x.clamp(0.0, 1.0), y: p.y.clamp(0.0, 1.0) })
        .collect();
    v.sort_by_key(|p| p.t);
    v.dedup_by_key(|p| p.t);
    v
}

/// Where the pointer was at moment `t` of the recording: on the line between the samples either
/// side, or where it was across a long gap (it was still, or hidden) and after the last; none
/// before the first.
fn pointer_at(way: &[PointerAt], t: u64) -> Option<(f32, f32)> {
    let i = way.partition_point(|p| p.t <= t);
    let a = way.get(i.checked_sub(1)?)?;
    let Some(b) = way.get(i) else { return Some((a.x, a.y)) };
    let span = b.t.saturating_sub(a.t);
    if span == 0 || span > 1_000_000 {
        return Some((a.x, a.y));
    }
    let f = t.saturating_sub(a.t) as f32 / span as f32;
    Some((a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f))
}

/// What the camera is after at each moment (`step` µs apart): in on a frame (its left and top,
/// `tune.share` wide), or out (none). See the notes above.
fn aims(pos: &[Option<(f32, f32)>], taps: &[(u64, f32, f32)], tune: &Tune, step: u64) -> Vec<Option<(f32, f32)>> {
    let s = tune.share as f32;
    let dt = step as f64 / 1e6;
    let fast_back = usize::try_from(FAST_US / step.max(1)).unwrap_or(1).max(1);
    let mut out = Vec::with_capacity(pos.len());
    let mut inside = false;
    // When it last went in or out (none yet: it may go in at once).
    let mut since: Option<u64> = None;
    let mut aim = (centred(0.5, s), centred(0.5, s));
    // The frame as fast as the camera may pan after it: what the pointer is far from.
    let mut held = (f64::from(aim.0), f64::from(aim.1));
    // Where the pointer last came to rest, and since when; whether it has moved at all.
    let mut rest: Option<(f32, f32)> = None;
    let mut rest_since = 0u64;
    let mut moved = false;
    // When it last set off from a rest.
    let mut set_off = 0u64;
    let mut last_click = 0u64;
    // A spot to go in on as soon as the camera has been out long enough.
    let mut pending: Option<(f32, f32)> = None;
    let mut k = 0usize;
    for (i, p) in pos.iter().enumerate() {
        let t = (i as u64).saturating_mul(step);
        let mut click = None;
        while let Some(c) = taps.get(k).filter(|c| c.0 <= t) {
            click = Some((c.1, c.2));
            last_click = t;
            k += 1;
        }
        if let Some(q) = *p {
            match rest {
                Some(r) if dist(r, q) <= SETTLE_R => {}
                Some(_) => {
                    if t.saturating_sub(rest_since) >= PAUSE_US {
                        set_off = t;
                    }
                    (rest, rest_since, moved) = (Some(q), t, true);
                }
                None => (rest, rest_since) = (Some(q), t),
            }
        }
        let busy = rest_since.max(last_click);
        let still = t.saturating_sub(rest_since);
        let settled = p.is_some() && moved && (SETTLE_US..IDLE_US).contains(&still);
        let held_for = since.map_or(u64::MAX, |s| t.saturating_sub(s));
        if inside {
            if let Some(q) = *p {
                aim = (leash(aim.0, q.0, s), leash(aim.1, q.1, s));
            }
            held = toward(held, (f64::from(aim.0), f64::from(aim.1)), tune.pan * dt);
            let frame = (held.0 as f32, held.1 as f32);
            let beyond = p.map_or(0.0, |q| outside(frame, s, q));
            let before = i.checked_sub(fast_back).and_then(|j| pos.get(j)).copied().flatten();
            let fast = p.zip(before).is_some_and(|(a, b)| dist(a, b) > FAST_D);
            let away = click.filter(|c| outside(frame, s, *c) > 0.0);
            let idle = t.saturating_sub(busy) >= IDLE_US && held_for >= MIN_IN_US;
            let gone = beyond > FAR * s || (beyond > 0.0 && fast) || away.is_some();
            if gone || idle {
                // Gone far, it's out from when the pointer set off for there, so the camera is on
                // its way out as the pointer goes, not only once it's got there.
                let from = if gone { set_off.max(since.unwrap_or(0)).max(t.saturating_sub(BACK_US)).min(t) } else { t };
                let j = usize::try_from(from / step.max(1)).unwrap_or(i).min(i);
                for w in out.get_mut(j..).into_iter().flatten() {
                    *w = None;
                }
                (inside, since, pending) = (false, Some(from), away);
            }
        } else {
            if click.is_some() {
                pending = click;
            }
            // A click the pointer has since gone far from isn't what it's doing now.
            if let (Some(c), Some(q)) = (pending, *p)
                && dist(c, q) > s * 0.75
            {
                pending = None;
            }
            let spot = if settled { *p } else { None }.or(pending);
            if let Some(q) = spot
                && held_for >= tune.min_out
            {
                aim = (centred(q.0, s), centred(q.1, s));
                held = (f64::from(aim.0), f64::from(aim.1));
                (inside, since, pending) = (true, Some(t), None);
            }
        }
        out.push(inside.then_some(aim));
    }
    out
}

/// What the camera is after, tidied: a stay in too short to be worth going in for is left out,
/// and so is everything near another zoom (`others`, timeline times).
fn tidy(mut want: Vec<Option<(f32, f32)>>, others: &[(u64, u64)], step: u64) -> Vec<Option<(f32, f32)>> {
    let step = step.max(1);
    let short = usize::try_from(SHORT_IN_US / step).unwrap_or(usize::MAX);
    let mut i = 0;
    while i < want.len() {
        if want.get(i).is_some_and(Option::is_none) {
            i += 1;
            continue;
        }
        let start = i;
        while want.get(i).is_some_and(Option::is_some) {
            i += 1;
        }
        if i - start < short {
            for w in want.get_mut(start..i).into_iter().flatten() {
                *w = None;
            }
        }
    }
    for &(a, b) in others {
        let n = want.len();
        let from = usize::try_from(a.saturating_sub(CLEAR_US) / step).unwrap_or(n).min(n);
        let to = usize::try_from(b / step).unwrap_or(n).saturating_add(1).min(n);
        for w in want.get_mut(from..to.max(from)).into_iter().flatten() {
            *w = None;
        }
    }
    want
}

/// The camera going after what it wants, a little ahead (see the notes above): at each moment,
/// its frame's left, top and size (shares of the screen).
fn chase(want: &[Option<(f32, f32)>], tune: &Tune, step: u64) -> Vec<(u64, [f64; 3])> {
    let s = tune.share;
    let room = (1.0 - s).max(1.0e-6);
    let dt = step as f64 / 1e6;
    let lead = usize::try_from(tune.lead / step.max(1)).unwrap_or(0);
    let last = want.len().saturating_sub(1);
    // Where its frame sits in the room the picture leaves it (0 to 1 each way), and the log of its
    // size: what it's after, that as fast as it may go, and the springs going after that.
    let (mut aim_u, mut held_u, mut held_z) = ((0.5, 0.5), (0.5, 0.5), 0.0);
    let (mut ux, mut uy, mut z) = (Spring { x: 0.5, v: 0.0 }, Spring { x: 0.5, v: 0.0 }, Spring { x: 0.0, v: 0.0 });
    let mut out = Vec::with_capacity(want.len());
    for i in 0..want.len() {
        let aim_z = match want.get(i.saturating_add(lead).min(last)).copied().flatten() {
            Some((l, t)) => {
                aim_u = ((f64::from(l) / room).clamp(0.0, 1.0), (f64::from(t) / room).clamp(0.0, 1.0));
                s.ln()
            }
            // Out: about the spot it was in on.
            None => 0.0,
        };
        // Panned no faster than `pan` across the picture as it is now: hardly held back while it
        // shows (nearly) all of the screen, as then the pan doesn't show.
        let pan = tune.pan / (1.0 - z.x.exp()).max(0.02);
        held_u = toward(held_u, aim_u, pan * dt);
        held_z += (aim_z - held_z).clamp(-tune.zoom * dt, tune.zoom * dt);
        ux.step(held_u.0, tune.omega, dt);
        uy.step(held_u.1, tune.omega, dt);
        z.step(held_z, tune.omega, dt);
        let w = z.x.exp().clamp(s, 1.0);
        out.push(((i as u64).saturating_mul(step), [ux.x.clamp(0.0, 1.0) * (1.0 - w), uy.x.clamp(0.0, 1.0) * (1.0 - w), w]));
    }
    out
}

/// The camera's way over the edited video, a moment every `step` µs: when, and its frame's left,
/// top and size.
fn camera(timeline: &Timeline, pointing: &[Pointing<'_>], how: Follow) -> Vec<(u64, [f64; 3])> {
    if timeline.find(StreamKind::Screen).is_none() {
        return Vec::new();
    }
    let ways: Vec<(u32, Vec<PointerAt>)> =
        pointing.iter().take(crate::sources::MAX_SOURCES + 1).map(|p| (p.source, clean_way(p.way))).filter(|(_, w)| !w.is_empty()).collect();
    let length = timeline.length().min(u64::MAX / 8);
    if ways.is_empty() || length == 0 {
        return Vec::new();
    }
    let tune = Tune::of(how);
    let step = (1_000_000 / FOLLOW_HZ).max(length / FOLLOW_STEPS).max(1);
    let n = usize::try_from(length / step).unwrap_or(0).saturating_add(1);
    // Where the pointer is at each moment, as the video shows it: that of the recording whose
    // screen plays then, at its time; none where no screen plays, or the pointer is hidden.
    let pos: Vec<Option<(f32, f32)>> = (0..n)
        .map(|i| {
            let t = (i as u64).saturating_mul(step);
            let screen = timeline.screen_playing_at(t)?;
            let source = timeline.tracks.get(screen)?.source;
            let src = timeline.source_time(screen, t)?;
            if source == 0 && timeline.pointer_hidden_at(src) {
                return None;
            }
            ways.iter().find(|(s, _)| *s == source).and_then(|(_, way)| pointer_at(way, src))
        })
        .collect();
    let others: Vec<(u64, u64)> = zooms(timeline).iter().map(|z| (z.at, z.end())).collect();
    let want = tidy(aims(&pos, &clicks_on(timeline, pointing), &tune, step), &others, step);
    let mut cam = chase(&want, &tune, step);
    // The last moment is the video's end (a zoom still in then lasts to it).
    if let Some(last) = cam.last_mut() {
        last.0 = last.0.max(length);
    }
    cam
}

fn view_of(v: [f64; 3]) -> View {
    let [l, t, w] = v;
    let w = share(w as f32);
    let on = |v: f64| if v.is_finite() { (v as f32).clamp(0.0, 1.0 - w) } else { (1.0 - w) / 2.0 };
    View { x: on(l), y: on(t), w, h: w }
}

/// The way a camera that follows the pointer goes over the edited video (as [`follow_pointer`]
/// keeps it), [`FOLLOW_HZ`] moments a second: when (timeline time), and what it shows.
pub fn follow_path(timeline: &Timeline, way: &[PointerAt], clicks: &[ClickAt], how: Follow) -> Vec<(u64, View)> {
    camera(timeline, &[Pointing { source: 0, way, clicks }], how).into_iter().map(|(t, v)| (t, view_of(v))).collect()
}

/// Zooms that make the video follow the pointer, as a camera would: in about `how.zoom` times
/// where the pointer settles or clicks, along with it slowly as the work moves on, out to the
/// whole screen when it goes far or fast or rests a while, then in again on the next spot; every
/// change of place and size eased, small moves of the pointer left alone. `way` is where the
/// pointer was while it showed, `clicks` its clicks (the recording's time, shares of the
/// screen). Ordinary zoom items (each to be placed on a layer), marked as following the pointer:
/// one or more for each stretch in, those of a stretch touching (at most [`MAX_KEYS`] keyframes
/// each). Nothing near another zoom; nothing at all from an empty or junk way.
pub fn follow_pointer(timeline: &Timeline, way: &[PointerAt], clicks: &[ClickAt], how: Follow) -> Vec<Item> {
    follow_pointer_of(timeline, &[Pointing { source: 0, way, clicks }], how)
}

/// [`follow_pointer`], following the pointer of every recording the video's screens play from:
/// at each moment that of the one whose screen plays, at its time.
pub fn follow_pointer_of(timeline: &Timeline, pointing: &[Pointing<'_>], how: Follow) -> Vec<Item> {
    let cam = camera(timeline, pointing, how);
    let others: Vec<(u64, u64)> = zooms(timeline).iter().map(|z| (z.at, z.end())).collect();
    let mut out: Vec<Item> = Vec::new();
    for (a, b) in stretches_in(&cam) {
        let Some(part) = cam.get(a..=b) else { continue };
        let mut part = part.to_vec();
        // It starts from (and ends at) the whole screen at rest.
        let ends = [0, part.len().saturating_sub(1)];
        for i in ends {
            if let Some(p) = part.get_mut(i)
                && p.1[2] >= 1.0 - WHOLE_EPS
            {
                p.1 = [0.0, 0.0, 1.0];
            }
        }
        let (Some(t0), Some(t1)) = (part.first().map(|p| p.0), part.last().map(|p| p.0)) else { continue };
        if others.iter().any(|(x, y)| *x < t1 && t0 < *y) {
            continue;
        }
        let keys = thin(&part, f64::from(FOLLOW_TOL));
        let items: Vec<Item> = runs_of(&keys).into_iter().filter_map(|run| zoom_of(&part, run)).collect();
        if out.len() + items.len() > MAX_FOLLOW_ITEMS {
            break;
        }
        out.extend(items);
    }
    out
}

/// The stretches (first and last moment) where the camera is in: each from the moment before
/// it starts going in to the moment it's all the way out again (or the end). Two that would
/// share a moment are one.
fn stretches_in(cam: &[(u64, [f64; 3])]) -> Vec<(usize, usize)> {
    let whole = |i: usize| cam.get(i).is_none_or(|&(_, [_, _, w])| w >= 1.0 - WHOLE_EPS);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < cam.len() {
        if whole(i) {
            i += 1;
            continue;
        }
        let a = i.saturating_sub(1);
        while i < cam.len() && !whole(i) {
            i += 1;
        }
        let b = i.min(cam.len().saturating_sub(1));
        match runs.last_mut() {
            Some(r) if a <= r.1 => r.1 = b,
            _ => runs.push((a, b)),
        }
    }
    runs
}

/// A moment of a camera's way: when (µs), and its frame's left, top and size.
type Mark = (f64, [f64; 3]);

/// `f` of each of three numbers of each of four.
fn each(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], f: impl Fn(f64, f64, f64, f64) -> f64) -> [f64; 3] {
    let ([a0, a1, a2], [b0, b1, b2], [c0, c1, c2], [d0, d1, d2]) = (a, b, c, d);
    [f(a0, b0, c0, d0), f(a1, b1, c1, d1), f(a2, b2, c2, d2)]
}

/// How steeply the way goes through mark `j` (each of its three, per µs): as its neighbours
/// either side say, never so steeply that it overshoots them, and level where it turns back or
/// at an end (the camera starts and stops at rest).
fn slope(m: &[Mark], j: usize) -> [f64; 3] {
    let (Some(p), Some(k), Some(n)) = (j.checked_sub(1).and_then(|i| m.get(i)), m.get(j), m.get(j + 1)) else { return [0.0; 3] };
    let (h0, h1) = (k.0 - p.0, n.0 - k.0);
    if !(h0 > 0.0 && h1 > 0.0) {
        return [0.0; 3];
    }
    each(p.1, k.1, n.1, [0.0; 3], |p, k, n, _| {
        let (d0, d1) = ((k - p) / h0, (n - k) / h1);
        if d0 * d1 <= 0.0 {
            return 0.0;
        }
        let m = (d0 * h1 + d1 * h0) / (h0 + h1);
        m.signum() * m.abs().min(3.0 * d0.abs().min(d1.abs()))
    })
}

/// Where the way between marks `j` and `j + 1` is at `t`: a cubic through both, as steep
/// through each as [`slope`] says (so one going through `m` is smooth in its speed throughout).
fn on_segment(m: &[Mark], j: usize, t: f64) -> Option<[f64; 3]> {
    let (a, b) = (m.get(j)?, m.get(j + 1)?);
    let h = b.0 - a.0;
    if h.is_nan() || h <= 0.0 {
        return Some(b.1);
    }
    let s = ((t - a.0) / h).clamp(0.0, 1.0);
    let (s2, s3) = (s * s, s * s * s);
    let (h00, h10, h01, h11) = (2.0 * s3 - 3.0 * s2 + 1.0, s3 - 2.0 * s2 + s, 3.0 * s2 - 2.0 * s3, s3 - s2);
    Some(each(a.1, b.1, slope(m, j), slope(m, j + 1), |va, vb, ma, mb| h00 * va + h10 * h * ma + h01 * vb + h11 * h * mb))
}

/// The way through marks `from..=to` of `m` at `t` (those either side only say how steeply it
/// goes through the ends): the first mark's before them, the last's after.
fn glide(m: &[Mark], from: usize, to: usize, t: f64) -> Option<[f64; 3]> {
    let (first, last) = (m.get(from)?, m.get(to)?);
    if t <= first.0 || to <= from {
        return Some(first.1);
    }
    if t >= last.0 {
        return Some(last.1);
    }
    let j = m.partition_point(|k| k.0 <= t).saturating_sub(1).clamp(from, to - 1);
    on_segment(m, j, t)
}

/// The fewest moments of `part` (from its first to its last) that, gone through as [`glide`]
/// goes, keep to within `tol` of all of it.
fn thin(part: &[(u64, [f64; 3])], tol: f64) -> Vec<usize> {
    let n = part.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keys = vec![0, n - 1];
    let mut errs = vec![worst(part, &keys, 0)];
    while keys.len() < MAX_STRETCH_KEYS {
        let Some((g, &(e, at))) = errs.iter().enumerate().max_by(|a, b| a.1.0.total_cmp(&b.1.0)) else { break };
        if e <= tol || at == 0 {
            break;
        }
        // A keyframe where it's furthest off; the neighbours' slopes change with it.
        keys.insert(g + 1, at);
        errs.insert(g + 1, (0.0, 0));
        for s in g.saturating_sub(1)..=g + 2 {
            if s + 1 < keys.len() {
                let e = worst(part, &keys, s);
                if let Some(slot) = errs.get_mut(s) {
                    *slot = e;
                }
            }
        }
    }
    keys
}

/// How far off the way between keyframes `g` and `g + 1` is at its worst moment, and which
/// moment that is.
fn worst(part: &[(u64, [f64; 3])], keys: &[usize], g: usize) -> (f64, usize) {
    let mark = |i: usize| -> Option<Mark> { keys.get(i).and_then(|&k| part.get(k)).map(|p| (p.0 as f64, p.1)) };
    let (Some(a), Some(b), Some(&ka), Some(&kb)) = (mark(g), mark(g + 1), keys.get(g), keys.get(g + 1)) else { return (0.0, 0) };
    let mut m: Vec<Mark> = Vec::with_capacity(4);
    let first = match g.checked_sub(1).and_then(mark) {
        Some(p) => {
            m.push(p);
            1
        }
        None => 0,
    };
    m.extend([a, b]);
    m.extend(mark(g + 2));
    let mut most = (0.0, 0);
    for (i, p) in part.iter().enumerate().take(kb).skip(ka + 1) {
        let Some(v) = on_segment(&m, first, p.0 as f64) else { continue };
        let [x, y, w] = each(v, p.1, [0.0; 3], [0.0; 3], |a, b, _, _| (a - b).abs());
        let e = x.max(y).max(w);
        if e > most.0 {
            most = (e, i);
        }
    }
    most
}

/// Keyframes in runs of at most [`MAX_KEYS`], as even as can be, each starting with the one the
/// last ended with (so their zooms touch, and the way goes on through them).
fn runs_of(keys: &[usize]) -> Vec<&[usize]> {
    let gaps = keys.len().saturating_sub(1);
    let pieces = gaps.div_ceil(MAX_KEYS - 1).max(1);
    let each = gaps.div_ceil(pieces).max(1);
    (0..pieces).filter_map(|p| keys.get(p * each..=((p + 1) * each).min(gaps))).filter(|r| r.len() >= 2).collect()
}

/// A zoom that follows the pointer, through moments `run` of the camera's way `part`.
fn zoom_of(part: &[(u64, [f64; 3])], run: &[usize]) -> Option<Item> {
    let at = part.get(*run.first()?)?.0;
    let end = part.get(*run.last()?)?.0;
    if end <= at {
        return None;
    }
    let placed = |v: [f64; 3]| {
        let [l, t, w] = v;
        Placement { x: (l + w / 2.0) as f32, y: (t + w / 2.0) as f32, w: w as f32, opacity: 1.0 }
    };
    let keys: Vec<Key> = run.iter().filter_map(|&k| part.get(k)).map(|p| Key { at: p.0.saturating_sub(at), place: placed(p.1) }).collect();
    let none = Anim { kind: AnimKind::None, len: 0 };
    let place = keys.first()?.place;
    Some(Item { at, len: end - at, what: What::Zoom, place, intro: none, outro: none, keys, follow: true, ..Item::default() })
}

/// A zoom's keyframes as moments of a camera's way (timeline time; its frame then).
fn marks_of(z: &Item) -> Vec<Mark> {
    z.keys
        .iter()
        .map(|k| {
            let v = frame_of(k.place);
            (z.at.saturating_add(k.at) as f64, [f64::from(v.x), f64::from(v.y), f64::from(v.w)])
        })
        .collect()
}

/// Whether a zoom follows the pointer.
fn follows(z: &Item) -> bool {
    z.follow && matches!(z.what, What::Zoom)
}

/// What zoom `i` of `zs` (one that follows the pointer) shows at `t`: the camera's way through
/// its keyframes, gone through as one with the touching zooms either side that follow it too
/// (so where they meet it neither stops nor jumps). None without keyframes.
fn followed(zs: &[&Item], i: usize, t: u64) -> Option<View> {
    let z = *zs.get(i)?;
    let own = marks_of(z);
    let (first, last) = (own.first()?.0, own.last()?.0);
    let before = zs
        .get(..i)
        .and_then(|b| b.iter().rev().find(|p| follows(p) && p.end() == z.at))
        .and_then(|p| marks_of(p).into_iter().rev().find(|m| m.0 < first));
    let after =
        zs.get(i + 1..).and_then(|a| a.iter().find(|n| follows(n) && n.at == z.end())).and_then(|n| marks_of(n).into_iter().find(|m| m.0 > last));
    let from = usize::from(before.is_some());
    let mut marks: Vec<Mark> = Vec::with_capacity(own.len() + 2);
    marks.extend(before);
    marks.extend(own);
    let to = marks.len().saturating_sub(1);
    marks.extend(after);
    glide(&marks, from, to, t as f64).map(view_of)
}

/// Where a zoom that follows the pointer is at `t` on its own (its frame's middle and size), as
/// [`view_at`] shows it away from the zooms it touches. None without keyframes.
pub(crate) fn follow_place(z: &Item, t: u64) -> Option<Placement> {
    let marks = marks_of(z);
    let v = view_of(glide(&marks, 0, marks.len().checked_sub(1)?, t as f64)?);
    Some(Placement { x: v.x + v.w / 2.0, y: v.y + v.h / 2.0, w: v.w, opacity: 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::{Anim, Layer, Placement};

    fn zoom(at: u64, len: u64, x: f32, y: f32, w: f32, ease: u64) -> Item {
        let kind = if ease == 0 { AnimKind::None } else { AnimKind::Fade };
        let a = Anim { kind, len: ease };
        Item { at, len, what: What::Zoom, place: Placement { x, y, w, opacity: 1.0 }, intro: a, outro: a, ..Item::default() }
    }

    fn timeline(items: Vec<Item>) -> Timeline {
        let mut tl = Timeline {
            tracks: Vec::new(),
            camera: Default::default(),
            captions: Default::default(),
            layers: Vec::new(),
            media: Vec::new(),
            pointer: Default::default(),
            corrected: None,
            markers: Vec::new(),
            keys: Default::default(),
            ducking: Default::default(),
            watermark: Default::default(),
            frame: Default::default(),
            motion_blur: Default::default(),
            pointer_hidden: Vec::new(),
            pointer_paths: Vec::new(),
            camera_full: Vec::new(),
            cameras: Vec::new(),
            sources: Default::default(),
        };
        tl.layers.push(Layer { id: 1, name: "Zoom".to_string(), items, ..Layer::default() });
        tl
    }

    #[test]
    fn a_zoom_eases_in_stays_and_eases_out() {
        let tl = timeline(vec![zoom(1_000_000, 3_000_000, 0.5, 0.5, 0.5, 500_000)]);
        assert_eq!(view_at(&tl, 0), View::WHOLE);
        assert_eq!(view_at(&tl, 1_000_000), View::WHOLE, "it starts from the whole picture");
        let half = view_at(&tl, 1_250_000);
        assert!(half.w < 1.0 && half.w > 0.5, "{half:?}");
        assert_eq!(view_at(&tl, 2_000_000), View { x: 0.25, y: 0.25, w: 0.5, h: 0.5 });
        let leaving = view_at(&tl, 3_750_000);
        assert!(leaving.w < 1.0 && leaving.w > 0.5, "{leaving:?}");
        assert_eq!(view_at(&tl, 4_000_000), View::WHOLE);
    }

    fn near(a: View, b: View) -> bool {
        (a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5 && (a.w - b.w).abs() < 1e-5 && (a.h - b.h).abs() < 1e-5
    }

    #[test]
    fn touching_zooms_pan_from_one_to_the_next_without_going_out() {
        let a = zoom(0, 2_000_000, 0.25, 0.25, 0.4, 400_000);
        let b = zoom(2_000_000, 2_000_000, 0.75, 0.75, 0.4, 400_000);
        let tl = timeline(vec![a, b]);
        // The end of the first stays in (no way out), the second starts from it.
        assert!(near(view_at(&tl, 1_900_000), View { x: 0.05, y: 0.05, w: 0.4, h: 0.4 }), "{:?}", view_at(&tl, 1_900_000));
        assert!(near(view_at(&tl, 2_000_000), View { x: 0.05, y: 0.05, w: 0.4, h: 0.4 }), "{:?}", view_at(&tl, 2_000_000));
        let mid = view_at(&tl, 2_200_000);
        assert!(mid.x > 0.05 && mid.x < 0.55 && (mid.w - 0.4).abs() < 1e-6, "{mid:?}");
        assert!(near(view_at(&tl, 3_000_000), View { x: 0.55, y: 0.55, w: 0.4, h: 0.4 }), "{:?}", view_at(&tl, 3_000_000));
    }

    #[test]
    fn a_cut_goes_straight_in_and_frames_stay_on_the_picture() {
        let tl = timeline(vec![zoom(0, 1_000_000, 0.98, 0.02, 0.3, 0)]);
        // Pushed back onto the picture at its corner.
        assert_eq!(view_at(&tl, 0), View { x: 0.7, y: 0.0, w: 0.3, h: 0.3 });
        // Junk: never too close, never off the picture, never NaN.
        let junk = Item { place: Placement { x: f32::NAN, y: f32::INFINITY, w: -4.0, opacity: 1.0 }, ..zoom(0, 1, 0.0, 0.0, 0.0, 0) };
        let v = frame(&junk);
        assert!(v.w >= MIN_SHARE && v.x >= 0.0 && v.y >= 0.0 && v.x + v.w <= 1.0 && v.y + v.h <= 1.0, "{v:?}");
        assert_eq!(View { x: 0.5, y: 0.5, w: 0.5, h: 0.5 }.pixels(100, 50), (50.0, 25.0, 50.0, 25.0));
    }

    #[test]
    fn hidden_layers_dont_zoom() {
        let mut tl = timeline(vec![zoom(0, 1_000_000, 0.5, 0.5, 0.5, 0)]);
        assert!(any(&tl));
        if let Some(l) = tl.layers.first_mut() {
            l.hidden = true;
        }
        assert_eq!(view_at(&tl, 500_000), View::WHOLE);
        assert!(!any(&tl));
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::timeline::{Clip, Track};

    fn screen(clips: Vec<Clip>) -> Timeline {
        let mut tl = Timeline {
            tracks: vec![Track {
                stream: 0,
                kind: crate::recording::StreamKind::Screen,
                muted: false,
                volume: 1.0,
                clips,
                name: None,
                denoise: 0.0,
                points: Vec::new(),
                locked: false,
                solo: false,
                mono: false,
                source: 0,
            }],
            camera: Default::default(),
            captions: Default::default(),
            layers: Vec::new(),
            media: Vec::new(),
            pointer: Default::default(),
            corrected: None,
            markers: Vec::new(),
            keys: Default::default(),
            ducking: Default::default(),
            watermark: Default::default(),
            frame: Default::default(),
            motion_blur: Default::default(),
            pointer_hidden: Vec::new(),
            pointer_paths: Vec::new(),
            camera_full: Vec::new(),
            cameras: Vec::new(),
            sources: Default::default(),
        };
        tl.layers.clear();
        tl
    }

    fn click(t: u64, x: f32, y: f32) -> ClickAt {
        ClickAt { t, x, y }
    }

    #[test]
    fn zooms_follow_runs_of_clicks_touch_when_near_and_skip_what_the_edits_leave_out() {
        let tl = screen(vec![Clip::new(0, 0, 30_000_000)]);
        let clicks = [
            // Two clicks together at the top left; one at the bottom right soon after; one alone later.
            click(3_000_000, 0.2, 0.2),
            click(4_000_000, 0.22, 0.18),
            click(6_000_000, 0.8, 0.8),
            click(20_000_000, 0.5, 0.5),
        ];
        let z = follow_clicks(&tl, &clicks, 0.5);
        assert_eq!(z.len(), 3, "{z:?}");
        let (a, b, c) = (&z[0], &z[1], &z[2]);
        assert!(matches!(a.what, What::Zoom) && (a.place.w - 0.5).abs() < 1e-6);
        assert_eq!(a.at, 3_000_000 - LEAD_US, "in a little before the first click");
        assert!((a.place.x - 0.21).abs() < 1e-4 && (a.place.y - 0.19).abs() < 1e-4, "about the clicks' middle");
        assert_eq!(a.end(), b.at, "near the next: they touch, so it pans");
        assert!(b.place.x > 0.7);
        assert_eq!(c.at, 20_000_000 - LEAD_US);
        assert_eq!(c.end(), 20_000_000 + LINGER_US);
        // The zooms play in turn: in at the first, panned to the second, out after the third.
        let mut tl2 = tl.clone();
        tl2.layers.push(crate::layers::Layer { id: 1, items: z.clone(), ..Default::default() });
        assert!(view_at(&tl2, 3_500_000).w < 1.0 && view_at(&tl2, 15_000_000).is_whole());
        // Where a zoom is already, none is made; a click cut out of the video makes none.
        let again = follow_clicks(&tl2, &clicks, 0.5);
        assert!(again.is_empty(), "{again:?}");
        let cut = screen(vec![Clip::new(0, 0, 10_000_000)]);
        assert_eq!(follow_clicks(&cut, &clicks, 0.5).len(), 2);
        // Junk: none, and nothing made of a click that isn't a number.
        assert!(follow_clicks(&tl, &[click(1, f32::NAN, 0.5)], f32::NAN).is_empty());
        assert!(follow_clicks(&screen(Vec::new()), &clicks, 0.5).is_empty());
    }
}

#[cfg(test)]
mod follow_pointer_tests {
    use super::*;
    use crate::layers::Layer;
    use crate::timeline::{Clip, Track};

    const FRAME: u64 = 1_000_000 / FOLLOW_HZ;

    /// A screen recording `len` long, played as recorded.
    fn screen(len: u64) -> Timeline {
        Timeline {
            tracks: vec![Track {
                stream: 0,
                kind: StreamKind::Screen,
                muted: false,
                volume: 1.0,
                clips: vec![Clip::new(0, 0, len)],
                name: None,
                denoise: 0.0,
                points: Vec::new(),
                locked: false,
                solo: false,
                mono: false,
                source: 0,
            }],
            camera: Default::default(),
            captions: Default::default(),
            layers: Vec::new(),
            media: Vec::new(),
            pointer: Default::default(),
            corrected: None,
            markers: Vec::new(),
            keys: Default::default(),
            ducking: Default::default(),
            watermark: Default::default(),
            frame: Default::default(),
            motion_blur: Default::default(),
            pointer_hidden: Vec::new(),
            pointer_paths: Vec::new(),
            camera_full: Vec::new(),
            cameras: Vec::new(),
            sources: Default::default(),
        }
    }

    /// The pointer resting at `from`, then making each move (leaving, arriving, where to) eased
    /// from where it was; a sample every 16 ms until `end`, a made-up tremor of `shake` on it.
    fn walk(from: (f32, f32), moves: &[(u64, u64, f32, f32)], end: u64, shake: f32) -> Vec<PointerAt> {
        let mut out = Vec::new();
        let mut t = 0u64;
        while t <= end {
            let mut at = from;
            for &(a, b, x, y) in moves {
                if t >= b {
                    at = (x, y);
                } else {
                    if t > a {
                        let f = (t - a) as f32 / (b - a) as f32;
                        let e = f * f * (3.0 - 2.0 * f);
                        at = (at.0 + (x - at.0) * e, at.1 + (y - at.1) * e);
                    }
                    break;
                }
            }
            let k = t as f32 / 16_000.0;
            let j = ((k * 1.7).sin() + (k * 2.9).cos()) * 0.5 * shake;
            out.push(PointerAt { t, x: at.0 + j, y: at.1 - j * 0.7 });
            t += 16_000;
        }
        out
    }

    fn clicks(at: &[(u64, f32, f32)]) -> Vec<ClickAt> {
        at.iter().map(|&(t, x, y)| ClickAt { t, x, y }).collect()
    }

    fn centre(v: View) -> (f32, f32) {
        (v.x + v.w / 2.0, v.y + v.h / 2.0)
    }

    /// The camera at `t` on its way.
    fn at(path: &[(u64, View)], t: u64) -> View {
        let i = path.partition_point(|p| p.0 <= t).saturating_sub(1);
        path[i].1
    }

    fn shows(v: View, p: (f32, f32)) -> bool {
        (v.x..=v.x + v.w).contains(&p.0) && (v.y..=v.y + v.h).contains(&p.1)
    }

    fn on_picture(v: View) -> bool {
        v.x >= 0.0 && v.y >= 0.0 && v.x + v.w <= 1.0 + 1e-6 && v.y + v.h <= 1.0 + 1e-6 && v.w >= MIN_SHARE && v.w <= 1.0
    }

    /// A short made-up session: resting, then to a box and clicked (in), a small move (it stays),
    /// idle (out), to a button where it settles (in), flung across the screen (out), settled in a
    /// corner (in, the frame kept on the picture).
    fn story() -> (Timeline, Vec<PointerAt>, Vec<ClickAt>) {
        let moves = [
            (3_000_000, 3_800_000, 0.25, 0.30),
            (5_000_000, 5_400_000, 0.30, 0.35),
            (12_000_000, 12_600_000, 0.70, 0.60),
            (15_000_000, 15_250_000, 0.10, 0.90),
        ];
        let way = walk((0.5, 0.5), &moves, 20_000_000, 0.002);
        (screen(20_000_000), way, clicks(&[(4_200_000, 0.25, 0.30)]))
    }

    /// The zooms made, on a layer of a copy of the timeline.
    fn placed(tl: &Timeline, zooms: Vec<Item>) -> Timeline {
        let mut tl = tl.clone();
        tl.layers.push(Layer { id: 1, name: "Follows the Pointer".to_string(), items: zooms, ..Layer::default() });
        tl
    }

    #[test]
    fn it_goes_in_where_the_pointer_settles_or_clicks_and_out_when_idle_or_far() {
        let (tl, way, taps) = story();
        let path = follow_path(&tl, &way, &taps, Follow::default());
        assert_eq!(path.len(), 20_000_000 / FRAME as usize + 1, "a moment every 60th of a second");
        // Resting before anything happens: all of the screen.
        assert!(path.iter().take_while(|p| p.0 < 3_000_000).all(|p| p.1.is_whole()));
        // Clicked at a box: in about 1.5 times on it, the box well inside the frame.
        let v = at(&path, 6_000_000);
        assert!((v.w - 1.0 / 1.5).abs() < 0.01 && shows(v, (0.25, 0.30)) && shows(v, (0.30, 0.35)), "{v:?}");
        // The small move after it doesn't move it: it stays where it was.
        let still = at(&path, 7_000_000);
        assert!((still.x - v.x).abs() < 0.002 && (still.y - v.y).abs() < 0.002, "{v:?} {still:?}");
        // Four seconds idle: out to the whole screen.
        assert!(at(&path, 11_500_000).w > 0.99, "{:?}", at(&path, 11_500_000));
        // Settled on a button: in on it.
        let b = at(&path, 14_800_000);
        assert!(b.w < 0.7 && shows(b, (0.70, 0.60)) && (centre(b).0 - 0.7).abs() < 0.05, "{b:?}");
        // Flung across the screen: on its way out as the pointer goes (not only once it's got
        // there), and out nearly all the way before going in on the new spot...
        assert!(at(&path, 15_250_000).w > 0.78, "{:?}", at(&path, 15_250_000));
        let widest = path.iter().filter(|p| (15_000_000..17_500_000).contains(&p.0)).map(|p| p.1.w).fold(0.0, f32::max);
        assert!(widest > 0.95, "{widest}");
        // ...in the corner, the frame kept on the picture...
        let c = at(&path, 18_500_000);
        assert!(c.w < 0.7 && shows(c, (0.10, 0.90)) && c.x < 1e-3 && (c.y + c.h - 1.0).abs() < 1e-3, "{c:?}");
        // ...and out again once it has rested there for a while.
        assert!(at(&path, 20_000_000).w > 0.9, "{:?}", at(&path, 20_000_000));
    }

    #[test]
    fn following_the_pointer_is_the_same_every_time() {
        let (tl, way, taps) = story();
        let a = follow_pointer(&tl, &way, &taps, Follow::default());
        let b = follow_pointer(&tl, &way, &taps, Follow::default());
        assert!(!a.is_empty());
        assert_eq!(a, b);
        assert_eq!(follow_path(&tl, &way, &taps, Follow::default()), follow_path(&tl, &way, &taps, Follow::default()));
    }

    /// The largest change from one moment to the next, and of that change (how sharply it speeds up
    /// or slows down), of the frame's middle and size along a way.
    fn steps(views: &[View]) -> (f32, f32, f32, f32) {
        let (mut move_most, mut size_most, mut move_turn, mut size_turn) = (0f32, 0f32, 0f32, 0f32);
        for w in views.windows(3) {
            let (a, b, c) = (centre(w[0]), centre(w[1]), centre(w[2]));
            move_most = move_most.max(dist(a, b));
            size_most = size_most.max((w[1].w - w[0].w).abs());
            move_turn = move_turn.max(((c.0 - b.0) - (b.0 - a.0)).hypot((c.1 - b.1) - (b.1 - a.1)));
            size_turn = size_turn.max(((w[2].w - w[1].w) - (w[1].w - w[0].w)).abs());
        }
        (move_most, size_most, move_turn, size_turn)
    }

    #[test]
    fn its_way_is_smooth_and_the_pointers_jitter_doesnt_move_it() {
        let (tl, way, taps) = story();
        let path = follow_path(&tl, &way, &taps, Follow::default());
        let views: Vec<View> = path.iter().map(|p| p.1).collect();
        let (move_most, size_most, move_turn, size_turn) = steps(&views);
        // A 60th of a second: never more than about an 80th of the screen, nor of its size (a jerk
        // from rest to its usual speed would be a change of speed of some 0.006 in one moment)...
        assert!(move_most < 0.012 && size_most < 0.012, "{move_most} {size_most}");
        // ...and never a jerk: its speed changes only a little from one moment to the next.
        assert!(move_turn < 0.001 && size_turn < 0.001, "{move_turn} {size_turn}");
        // Settled on the box with the hand shaking: it eases in and then holds, never back and forth.
        let shaking = walk((0.4, 0.4), &[], 8_000_000, 0.04);
        let path = follow_path(&screen(8_000_000), &shaking, &clicks(&[(500_000, 0.4, 0.4)]), Follow::default());
        for k in 0..3 {
            let v: Vec<f32> = path
                .iter()
                .map(|p| match k {
                    0 => centre(p.1).0,
                    1 => centre(p.1).1,
                    _ => p.1.w,
                })
                .collect();
            let turns = v.windows(3).filter(|w| (w[1] - w[0]) * (w[2] - w[1]) < -1e-12).count();
            assert_eq!(turns, 0, "channel {k} went back and forth");
        }
        assert!(at(&path, 3_000_000).w < 0.7, "in on it");
    }

    #[test]
    fn the_frame_never_leaves_the_picture() {
        // Clicked in each corner, and beyond the screen's edges (as on a second monitor).
        let moves = [
            (500_000, 1_000_000, 0.0, 0.0),
            (5_000_000, 5_600_000, 1.0, 1.0),
            (10_000_000, 10_400_000, 1.0, 0.0),
            (15_000_000, 15_300_000, -0.4, 1.7),
        ];
        let taps = clicks(&[(1_200_000, 0.0, 0.0), (5_800_000, 1.0, 1.0), (10_600_000, 1.0, 0.0), (15_500_000, -0.4, 1.7)]);
        let way = walk((0.5, 0.5), &moves, 20_000_000, 0.003);
        for how in [Follow::default(), Follow { zoom: 4.0, smooth: 0.0 }, Follow { zoom: 1.1, smooth: 1.0 }] {
            let tl = screen(20_000_000);
            let path = follow_path(&tl, &way, &taps, how);
            assert!(path.iter().all(|p| on_picture(p.1)), "{how:?}");
            assert!(path.iter().any(|p| !p.1.is_whole()), "{how:?}");
            let shown = placed(&tl, follow_pointer(&tl, &way, &taps, how));
            assert!((0..20_000_000).step_by(4_000).all(|t| on_picture(view_at(&shown, t))), "{how:?}");
        }
    }

    #[test]
    fn its_zooms_hold_the_way_and_long_ones_split_into_touching_zooms_that_join_seamlessly() {
        // Working on for five minutes: the pointer drifting round in a slow circle, clicking every
        // two seconds; the camera in all along, following it.
        let len = 300_000_000u64;
        let mut way = Vec::new();
        let mut taps = Vec::new();
        for k in 0..=len / 16_000 {
            let t = k * 16_000;
            let a = t as f32 / 25_000_000.0 * std::f32::consts::TAU;
            let p = (0.5 + 0.3 * a.cos(), 0.5 + 0.3 * a.sin());
            way.push(PointerAt { t, x: p.0, y: p.1 });
            if t % 2_000_000 == 0 {
                taps.push(ClickAt { t, x: p.0, y: p.1 });
            }
        }
        let tl = screen(len);
        let path = follow_path(&tl, &way, &taps, Follow::default());
        let zooms = follow_pointer(&tl, &way, &taps, Follow::default());
        eprintln!("{} zooms, {} keyframes", zooms.len(), zooms.iter().map(|z| z.keys.len()).sum::<usize>());
        assert!(zooms.len() >= 2, "{}", zooms.len());
        let none = Anim { kind: AnimKind::None, len: 0 };
        for z in &zooms {
            assert!(matches!(z.what, What::Zoom) && z.follow && z.keys.len() <= MAX_KEYS && z.intro == none && z.outro == none);
            assert_eq!((z.keys.first().map(|k| k.at), z.keys.last().map(|k| k.at)), (Some(0), Some(z.len)));
        }
        for p in zooms.windows(2) {
            assert_eq!(p[0].end(), p[1].at, "they touch");
            assert_eq!(p[0].keys.last().map(|k| k.place), p[1].keys.first().map(|k| k.place), "where one ends the next starts");
        }
        // It starts going in from the whole screen.
        assert_eq!(zooms[0].keys[0].place.w, 1.0);
        let shown = placed(&tl, zooms.clone());
        // Played back, the zooms show the camera's way to within a pixel or so...
        let off = path.iter().filter(|p| p.0 < len).map(|p| {
            let v = view_at(&shown, p.0);
            (v.x - p.1.x).abs().max((v.y - p.1.y).abs()).max((v.w - p.1.w).abs())
        });
        let off = off.fold(0.0, f32::max);
        assert!(off < FOLLOW_TOL * 1.5, "{off}");
        // ...and go straight on through each join: no jump, no change of speed there.
        for z in zooms.iter().skip(1) {
            let j = z.at;
            let v: Vec<View> = (0..5u64).map(|k| view_at(&shown, j - 2 * FRAME + k * FRAME)).collect();
            let (_, _, move_turn, size_turn) = steps(&v);
            assert!(move_turn < 2e-4 && size_turn < 2e-4, "at {j}: {move_turn} {size_turn}");
        }
        // Played back at the camera's rate, and at any other (the preview's every 7 ms), it's as
        // smooth as the camera's way.
        let views: Vec<View> = (0..len).step_by(FRAME as usize).map(|t| view_at(&shown, t)).collect();
        let (move_most, size_most, move_turn, size_turn) = steps(&views);
        assert!(move_most < 0.012 && size_most < 0.012 && move_turn < 0.001 && size_turn < 0.001, "{move_most} {size_most} {move_turn} {size_turn}");
        let fine: Vec<View> = (0..len).step_by(7_000).map(|t| view_at(&shown, t)).collect();
        let (_, _, move_turn, size_turn) = steps(&fine);
        assert!(move_turn < 0.001 && size_turn < 0.001, "{move_turn} {size_turn}");
    }

    #[test]
    fn a_story_played_back_from_its_zooms_is_the_cameras_way() {
        let (tl, way, taps) = story();
        let path = follow_path(&tl, &way, &taps, Follow::default());
        let zooms = follow_pointer(&tl, &way, &taps, Follow::default());
        // In at the box, then at the button and (all but out between) in the corner: each stretch
        // in from the whole screen, the first back out to it (the video ends on the second).
        assert_eq!(zooms.len(), 2, "{zooms:#?}");
        assert!(zooms.iter().all(|z| z.keys.first().is_some_and(|k| k.place.w == 1.0)));
        assert_eq!(zooms[0].keys.last().map(|k| k.place.w), Some(1.0));
        assert_eq!(zooms[1].end(), 20_000_000, "on to the end");
        let shown = placed(&tl, zooms);
        for p in path.iter().filter(|p| p.0 < 20_000_000) {
            let v = view_at(&shown, p.0);
            let off = (v.x - p.1.x).abs().max((v.y - p.1.y).abs()).max((v.w - p.1.w).abs());
            assert!(off < FOLLOW_TOL * 1.5, "{} {v:?} {:?}", p.0, p.1);
        }
        // Where the owner has a zoom of their own, the camera stays out of its way.
        let mut own = tl.clone();
        own.layers.push(Layer {
            id: 7,
            items: vec![Item { at: 13_000_000, len: 2_000_000, what: What::Zoom, ..Item::default() }],
            ..Layer::default()
        });
        let around = follow_pointer(&own, &way, &taps, Follow::default());
        assert!(!around.is_empty() && around.iter().all(|z| z.end() <= 13_000_000 || z.at >= 15_000_000), "{around:#?}");
    }

    #[test]
    fn empty_and_junk_ways_make_nothing_and_never_panic() {
        let tl = screen(10_000_000);
        let how = Follow::default();
        assert!(follow_pointer(&tl, &[], &[], how).is_empty());
        assert!(follow_path(&tl, &[], &[], how).is_empty());
        // One sample: nothing happens, so it stays out.
        let one = [PointerAt { t: 1_000_000, x: 0.3, y: 0.3 }];
        assert!(follow_pointer(&tl, &one, &[], how).is_empty());
        // Not numbers: nothing.
        let nan = [PointerAt { t: 0, x: f32::NAN, y: 0.5 }, PointerAt { t: 5, x: 0.5, y: f32::INFINITY }];
        assert!(follow_pointer(&tl, &nan, &[], how).is_empty());
        // No screen, or nothing on the timeline: nothing.
        let (_, way, taps) = story();
        let mut no_screen = tl.clone();
        no_screen.tracks.clear();
        assert!(follow_pointer(&no_screen, &way, &taps, how).is_empty());
        assert!(follow_pointer(&screen(0), &way, &taps, how).is_empty());
        // Junk everywhere: whatever it makes stays on the picture.
        let mut junk: Vec<PointerAt> = way.iter().rev().map(|p| PointerAt { t: p.t, x: p.x * 1e30, y: -p.y }).collect();
        junk.extend([PointerAt { t: u64::MAX, x: 0.5, y: 0.5 }, PointerAt { t: 3, x: f32::NEG_INFINITY, y: 0.0 }]);
        junk.extend(way.iter().copied());
        let junk_taps =
            [ClickAt { t: u64::MAX, x: 0.5, y: 0.5 }, ClickAt { t: 4_000_000, x: f32::NAN, y: 1e30 }, ClickAt { t: 4_100_000, x: -9.0, y: 9.0 }];
        for how in [how, Follow { zoom: f32::NAN, smooth: f32::INFINITY }, Follow { zoom: -5.0, smooth: -1.0 }, Follow { zoom: 1e30, smooth: 1e30 }] {
            let made = follow_pointer(&tl, &junk, &junk_taps, how);
            assert!(made.iter().all(|z| z.keys.len() <= MAX_KEYS && z.len > 0));
            let shown = placed(&tl, made);
            assert!((0..10_000_000).step_by(50_000).all(|t| on_picture(view_at(&shown, t))), "{how:?}");
        }
        // A zoom that says it follows the pointer, with junk keyframes: shown on the picture all the same.
        let bad = Item {
            at: 0,
            len: 1_000_000,
            what: What::Zoom,
            follow: true,
            keys: vec![
                Key { at: 500, place: Placement { x: f32::NAN, y: 2.0, w: -1.0, opacity: 1.0 } },
                Key { at: 500, place: Placement { x: 0.2, y: 0.2, w: 0.5, opacity: 1.0 } },
                Key { at: 10, place: Placement { x: 9.0, y: -9.0, w: f32::INFINITY, opacity: 1.0 } },
                Key { at: u64::MAX, place: Placement::default() },
            ],
            ..Item::default()
        };
        let shown = placed(&tl, vec![bad.clone(), Item { at: 1_000_000, ..bad }]);
        assert!((0..2_000_000).step_by(1_000).all(|t| on_picture(view_at(&shown, t))));
    }
}

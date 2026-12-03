//! Scrolling capture: frames of one area taken while its content scrolls, joined into one long
//! picture.
//!
//! Each new frame is compared with the one before by row fingerprints: rows of the new frame
//! that carry information (not one flat colour) are looked up among the previous frame's rows,
//! and the offset most of them agree on is how far the content scrolled. A frame is only
//! accepted when most of the overlap matches at that offset. Rows that stay put at the top or
//! bottom of the area (a toolbar, a sticky header, a status bar) are recognised and kept once.
//!
//! A page that goes one way (down, up, right or left, [`ScrollDirection`]) is joined as if it
//! went down: each frame is turned first (flipped for up, turned on its side for right, both for
//! left) and the picture turned back at the end, so a sticky header, a footer or a side bar is
//! kept once whichever way the page goes. A page that goes any way is joined on a canvas that
//! grows whichever way it scrolls: between two frames the content moved along the rows or along
//! the columns (a wheel scrolls one way at a time), and each frame is put where it is on the
//! page, so scrolling back over what's there already adds nothing twice.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

use screengrabcraft_model::raster::checked_len;
use screengrabcraft_model::{MAX_PIXELS, MAX_SIDE, Raster, ScrollDirection};

/// What a new frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The first frame.
    Started,
    /// The content moved this many pixels (rows, or columns across), and what it showed was
    /// added.
    Scrolled(u32),
    /// Nothing moved.
    Unchanged,
    /// The frame could not be matched with the one before (it moved too far, or something other
    /// than scrolling changed); it was left out.
    Lost,
    /// The picture is as long as it can get; nothing more is added.
    Full,
    /// The frame is not the size of the others.
    WrongSize,
}

/// Frames joined into one picture as the page goes.
pub struct Stitcher {
    /// How a frame is turned so the page goes down (one way).
    turn: Turn,
    how: How,
}

enum How {
    /// One way: turned frames joined down the page.
    OneWay(Along),
    /// Any way: frames put where they are on a canvas that grows.
    AnyWay(Canvas),
}

impl Stitcher {
    /// Down the page, as long as a picture gets.
    pub fn new() -> Stitcher {
        Stitcher::toward(ScrollDirection::Down, MAX_SIDE)
    }

    /// For a page that goes `direction`. `longest` is the longest side the picture may get when it
    /// goes any way; one way, the [`Pacer`] stops it at its longest.
    pub fn toward(direction: ScrollDirection, longest: u32) -> Stitcher {
        let how = match direction {
            ScrollDirection::Any => How::AnyWay(Canvas::new(longest)),
            ScrollDirection::Down | ScrollDirection::Up | ScrollDirection::Right | ScrollDirection::Left => How::OneWay(Along::new()),
        };
        Stitcher { turn: Turn::of(direction), how }
    }

    /// How long the picture is so far (its longer side, when it goes any way).
    pub fn length(&self) -> u32 {
        match &self.how {
            How::OneWay(a) => a.total_rows,
            How::AnyWay(c) => c.length(),
        }
    }

    pub fn push(&mut self, frame: Raster) -> Step {
        match &mut self.how {
            How::OneWay(a) => match self.turn.apply(frame) {
                Some(f) => a.push(f),
                None => Step::Lost,
            },
            How::AnyWay(c) => c.push(frame),
        }
    }

    /// The picture so far.
    pub fn picture(&self) -> Option<Raster> {
        match &self.how {
            How::OneWay(a) => self.turn.undo(a.picture()?),
            How::AnyWay(c) => c.cut(),
        }
    }

    pub fn finish(self) -> Option<Raster> {
        match self.how {
            How::OneWay(a) => self.turn.undo(a.finish()?),
            How::AnyWay(c) => c.finish(),
        }
    }
}

impl Default for Stitcher {
    fn default() -> Stitcher {
        Stitcher::new()
    }
}

/// How a frame is turned so its page goes down, and the picture turned back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    AsIs,
    /// Upside down: up the page.
    Flip,
    /// Columns made rows: right across the page (its left side bar the header).
    Side,
    /// Columns made rows, then upside down: left across the page.
    SideFlip,
}

impl Turn {
    fn of(d: ScrollDirection) -> Turn {
        match d {
            ScrollDirection::Down | ScrollDirection::Any => Turn::AsIs,
            ScrollDirection::Up => Turn::Flip,
            ScrollDirection::Right => Turn::Side,
            ScrollDirection::Left => Turn::SideFlip,
        }
    }

    fn apply(self, r: Raster) -> Option<Raster> {
        match self {
            Turn::AsIs => Some(r),
            Turn::Flip => flipped(&r),
            Turn::Side => transposed(&r),
            Turn::SideFlip => flipped(&transposed(&r)?),
        }
    }

    fn undo(self, r: Raster) -> Option<Raster> {
        match self {
            Turn::AsIs => Some(r),
            Turn::Flip => flipped(&r),
            Turn::Side => transposed(&r),
            Turn::SideFlip => transposed(&flipped(&r)?),
        }
    }
}

/// A picture upside down.
fn flipped(r: &Raster) -> Option<Raster> {
    let stride = (r.width() as usize * 4).max(4);
    let mut out = Vec::new();
    out.try_reserve_exact(r.pixels().len()).ok()?;
    for row in r.pixels().chunks_exact(stride).rev() {
        out.extend_from_slice(row);
    }
    Raster::new(r.width(), r.height(), out).ok()
}

/// A picture's columns made its rows (and its rows its columns).
fn transposed(r: &Raster) -> Option<Raster> {
    let (w, h) = (r.width() as usize, r.height() as usize);
    let px = r.pixels().as_chunks::<4>().0;
    let mut out = Vec::new();
    out.try_reserve_exact(r.pixels().len()).ok()?;
    for x in 0..w {
        for y in 0..h {
            out.extend_from_slice(px.get(y * w + x)?);
        }
    }
    Raster::new(r.height(), r.width(), out).ok()
}

/// Frames of a page going down, joined: the picture grows at the bottom.
struct Along {
    width: u32,
    height: u32,
    /// The picture so far, rows of `width` RGBA pixels.
    rows: Vec<u8>,
    total_rows: u32,
    started: bool,
    last_hashes: Vec<u64>,
}

/// Columns at the right edge left out of the fingerprints (a scroll bar moves when scrolling), and
/// rows at the bottom edge left out of the columns' (the one across).
const SCROLLBAR: u32 = 24;

fn row_hash(r: &Raster, y: u32) -> (u64, bool) {
    let w = r.width();
    let x1 = if w > SCROLLBAR * 3 { w - SCROLLBAR } else { w };
    let stride = w as usize * 4;
    let start = y as usize * stride;
    let Some(row) = r.pixels().get(start..start + x1 as usize * 4) else { return (0, false) };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let first = row.get(..3);
    let mut flat = true;
    for px in row.as_chunks::<4>().0 {
        for b in &px[..3] {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        if flat && Some(&px[..3]) != first {
            flat = false;
        }
    }
    (h, !flat)
}

impl Along {
    fn new() -> Along {
        Along { width: 0, height: 0, rows: Vec::new(), total_rows: 0, started: false, last_hashes: Vec::new() }
    }

    fn push(&mut self, frame: Raster) -> Step {
        let hashes: Vec<(u64, bool)> = (0..frame.height()).map(|y| row_hash(&frame, y)).collect();
        if !self.started {
            self.width = frame.width();
            self.height = frame.height();
            self.rows = frame.into_pixels();
            self.total_rows = self.height;
            self.last_hashes = hashes.iter().map(|(h, _)| *h).collect();
            self.started = true;
            return Step::Started;
        }
        if frame.width() != self.width || frame.height() != self.height {
            return Step::WrongSize;
        }
        let h = self.height as usize;
        let prev_hashes = &self.last_hashes;
        if hashes.iter().zip(prev_hashes.iter()).all(|((a, _), b)| a == b) {
            return Step::Unchanged;
        }
        // Rows that stayed in place at the top and bottom.
        let header = hashes.iter().zip(prev_hashes.iter()).take_while(|((a, _), b)| a == *b).count();
        let footer = hashes.iter().rev().zip(prev_hashes.iter().rev()).take_while(|((a, _), b)| a == *b).count();
        if header + footer >= h {
            return Step::Unchanged;
        }
        let body = header..h - footer;
        // Where each fingerprint was in the previous frame's body.
        let mut where_prev: HashMap<u64, Vec<usize>> = HashMap::new();
        for y in body.clone() {
            if let Some(hv) = prev_hashes.get(y) {
                where_prev.entry(*hv).or_default().push(y);
            }
        }
        let mut votes: HashMap<usize, u32> = HashMap::new();
        for y in body.clone() {
            let Some((hv, informative)) = hashes.get(y) else { continue };
            if !informative {
                continue;
            }
            if let Some(ys) = where_prev.get(hv) {
                // A row seen many times (a repeated pattern) says little.
                if ys.len() > 4 {
                    continue;
                }
                for py in ys {
                    if *py > y {
                        *votes.entry(py - y).or_default() += 1;
                    }
                }
            }
        }
        let Some((&dy, &count)) = votes.iter().max_by_key(|(dy, n)| (**n, Reverse(**dy))) else { return Step::Lost };
        if count < 3 {
            return Step::Lost;
        }
        // Check the overlap at that offset.
        let (mut informative, mut matching) = (0u32, 0u32);
        for y in body.start..body.end.saturating_sub(dy) {
            if let (Some((hn, inf)), Some(hp)) = (hashes.get(y), prev_hashes.get(y + dy))
                && *inf
            {
                informative += 1;
                if hn == hp {
                    matching += 1;
                }
            }
        }
        if informative == 0 || matching * 10 < informative * 8 {
            return Step::Lost;
        }
        let dy32 = dy as u32;
        // The picture so far ends with the previous frame's bottom rows, the footer among them.
        let footer32 = (footer as u32).min(self.total_rows);
        let new_total = u64::from(self.total_rows) - u64::from(footer32) + u64::from(dy32) + u64::from(footer32);
        if new_total > u64::from(MAX_SIDE) || new_total * u64::from(self.width) > MAX_PIXELS {
            return Step::Full;
        }
        let stride = self.width as usize * 4;
        // Drop the footer, add the new rows and the footer again.
        let keep = (self.total_rows - footer32) as usize * stride;
        self.rows.truncate(keep);
        let from = (h - footer - dy) * stride;
        let to = h * stride;
        if let Some(fresh) = frame.pixels().get(from..to) {
            self.rows.extend_from_slice(fresh);
        }
        self.total_rows = (self.rows.len() / stride.max(1)) as u32;
        self.last_hashes = hashes.iter().map(|(h, _)| *h).collect();
        Step::Scrolled(dy32)
    }

    fn picture(&self) -> Option<Raster> {
        Raster::new(self.width, self.total_rows, self.rows.clone()).ok()
    }

    fn finish(self) -> Option<Raster> {
        Raster::new(self.width, self.total_rows, self.rows).ok()
    }
}

/// A line's fingerprint (rows or columns): FNV-1a of its pixels' colours, and whether it carries
/// information (not one flat colour).
struct Print {
    hash: u64,
    flat: bool,
    first: Option<[u8; 3]>,
}

impl Print {
    fn new() -> Print {
        Print { hash: 0xcbf2_9ce4_8422_2325, flat: true, first: None }
    }

    fn add(&mut self, px: &[u8; 4]) {
        let [r, g, b, _] = *px;
        for v in [r, g, b] {
            self.hash ^= u64::from(v);
            self.hash = self.hash.wrapping_mul(0x0100_0000_01b3);
        }
        match self.first {
            None => self.first = Some([r, g, b]),
            Some(f) if f != [r, g, b] => self.flat = false,
            Some(_) => {}
        }
    }

    fn done(&self) -> (u64, bool) {
        (self.hash, !self.flat)
    }
}

/// Where the fingerprints of a frame `len` pixels long stop: short of the scroll bar at its far
/// edge, where there's room for one.
fn short_of_bar(len: u32) -> usize {
    (if len > SCROLLBAR * 3 { len - SCROLLBAR } else { len }) as usize
}

/// Every row's fingerprint, over the columns `xs`.
fn rows_over(r: &Raster, xs: Range<usize>) -> Vec<(u64, bool)> {
    let w = (r.width() as usize).max(1);
    r.pixels()
        .as_chunks::<4>()
        .0
        .chunks(w)
        .map(|row| {
            let mut p = Print::new();
            for px in row.get(xs.clone()).unwrap_or(&[]) {
                p.add(px);
            }
            p.done()
        })
        .collect()
}

/// Every column's fingerprint, over the rows `ys`.
fn cols_over(r: &Raster, ys: Range<usize>) -> Vec<(u64, bool)> {
    let w = (r.width() as usize).max(1);
    let mut prints: Vec<Print> = (0..w).map(|_| Print::new()).collect();
    for row in r.pixels().as_chunks::<4>().0.chunks(w).skip(ys.start).take(ys.end.saturating_sub(ys.start)) {
        for (p, px) in prints.iter_mut().zip(row) {
            p.add(px);
        }
    }
    prints.iter().map(Print::done).collect()
}

/// How many lines at the start and at the end are as they were.
fn still(new: &[(u64, bool)], old: &[(u64, bool)]) -> (usize, usize) {
    let lead = new.iter().zip(old).take_while(|(a, b)| a.0 == b.0).count();
    let trail = new.iter().rev().zip(old.iter().rev()).take_while(|(a, b)| a.0 == b.0).count();
    (lead, trail)
}

/// How far a frame's lines (rows, or columns) moved since the frame before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shift {
    /// A line now at `i` was at `i + by`: more than 0, the content went toward the start (the
    /// page was scrolled down, or right).
    by: i64,
    /// Lines that agreed on it.
    votes: u32,
    /// Of the lines that carry information in the overlap, those that match.
    matching: u32,
    informative: u32,
}

impl Shift {
    /// Whether this fits better than `other`: more of its overlap matches, else more lines agree.
    fn beats(&self, other: &Shift) -> bool {
        let mine = u64::from(self.matching) * u64::from(other.informative);
        let theirs = u64::from(other.matching) * u64::from(self.informative);
        mine > theirs || (mine == theirs && self.votes > other.votes)
    }
}

fn signed(i: usize) -> i64 {
    i64::try_from(i).unwrap_or(i64::MAX)
}

/// How far the lines moved, from their fingerprints now (`new`) and before (`old`), either way;
/// `lead` and `trail` lines at the ends stayed put and are left out. None when too few lines
/// agree, or the overlap doesn't match at the offset they agree on.
fn moved(new: &[(u64, bool)], old: &[(u64, bool)], lead: usize, trail: usize) -> Option<Shift> {
    let n = new.len().min(old.len());
    if lead.saturating_add(trail) >= n {
        return None;
    }
    let body = lead..n - trail;
    let mut where_old: HashMap<u64, Vec<usize>> = HashMap::new();
    for i in body.clone() {
        if let Some((hv, _)) = old.get(i) {
            where_old.entry(*hv).or_default().push(i);
        }
    }
    let mut votes: HashMap<i64, u32> = HashMap::new();
    for i in body.clone() {
        let Some((hv, true)) = new.get(i) else { continue };
        let Some(was) = where_old.get(hv) else { continue };
        // A line seen many times (a repeated pattern) says little.
        if was.len() > 4 {
            continue;
        }
        for j in was {
            if *j != i {
                *votes.entry(signed(*j) - signed(i)).or_default() += 1;
            }
        }
    }
    // The most votes; then the smaller move; then (never left to the map's order) down or right.
    let (&by, &count) = votes.iter().max_by_key(|(by, n)| (**n, Reverse(by.unsigned_abs()), **by))?;
    if count < 3 {
        return None;
    }
    let (mut informative, mut matching) = (0u32, 0u32);
    for i in body.clone() {
        let j = signed(i).saturating_add(by);
        if !(signed(body.start)..signed(body.end)).contains(&j) {
            continue;
        }
        if let (Some((hn, true)), Some((ho, _))) = (new.get(i), usize::try_from(j).ok().and_then(|j| old.get(j))) {
            informative += 1;
            if hn == ho {
                matching += 1;
            }
        }
    }
    if informative == 0 || u64::from(matching) * 10 < u64::from(informative) * 8 {
        return None;
    }
    Some(Shift { by, votes: count, matching, informative })
}

/// Whether a picture of what's been seen, `seen` (from x0, y0 to x1, y1), may be made: no side
/// longer than `longest` or [`MAX_SIDE`], and no more than [`MAX_PIXELS`].
fn fits(seen: [i64; 4], longest: u32) -> bool {
    let [x0, y0, x1, y1] = seen;
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let side = i64::from(longest.min(MAX_SIDE));
    let (Ok(uw), Ok(uh)) = (u64::try_from(w), u64::try_from(h)) else { return false };
    (1..=side).contains(&w) && (1..=side).contains(&h) && uw.saturating_mul(uh) <= MAX_PIXELS
}

/// Where pixel (`x`, `y`) of the page is in a canvas `w` pixels wide that starts at (`bx`, `by`),
/// in bytes.
fn offset(bx: i64, by: i64, w: u32, x: i64, y: i64) -> Option<usize> {
    let dx = usize::try_from(x.checked_sub(bx)?).ok()?;
    let dy = usize::try_from(y.checked_sub(by)?).ok()?;
    dy.checked_mul(w as usize)?.checked_add(dx)?.checked_mul(4)
}

/// A canvas's range along one side, `old`, grown to take `want` with `spare` more the way it grew,
/// and no longer than `most` (which `want` fits in).
fn span(old: (i64, i64), want: (i64, i64), spare: i64, most: i64) -> (i64, i64) {
    let lo = if want.0 < old.0 { want.0.saturating_sub(spare) } else { old.0.min(want.0) };
    let hi = if want.1 > old.1 { want.1.saturating_add(spare) } else { old.1.max(want.1) };
    if hi.saturating_sub(lo) <= most {
        return (lo, hi);
    }
    // What's wanted, and as much spare as fits the way it grew.
    let room = most.saturating_sub(want.1.saturating_sub(want.0)).max(0);
    if want.0 < old.0 { (want.0.saturating_sub(room), want.1) } else { (want.0, want.1.saturating_add(room)) }
}

/// What a canvas has where nothing has been seen: see-through, and white where it's shown without
/// its see-through parts (a JPEG), as a blank page would be.
const UNSEEN: [u8; 4] = [255, 255, 255, 0];

/// Copies `src`'s pixels into `dst` where `dst` has nothing yet (see-through).
fn fill_unseen(dst: Option<&mut [u8]>, src: Option<&[u8]>) {
    let (Some(dst), Some(src)) = (dst, src) else { return };
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        if d[3] == 0 {
            *d = *s;
        }
    }
}

/// Frames of a page going any way, each put where it is on a canvas that grows whichever way the
/// page goes. Coordinates are the page's: the first frame's top left is (0, 0).
struct Canvas {
    /// The longest side the picture may get.
    longest: u32,
    /// The last frame joined, and its fingerprints over all of it: rows, then columns.
    last: Option<Raster>,
    last_rows: Vec<(u64, bool)>,
    last_cols: Vec<(u64, bool)>,
    /// The pixels: `bw` × `bh` RGBA, the page from (`bx`, `by`) on; see-through where nothing has
    /// been seen. It has room to spare (see [`Canvas::make_room`]).
    buf: Vec<u8>,
    bx: i64,
    by: i64,
    bw: u32,
    bh: u32,
    /// What of the page has been seen: from (x0, y0) to (x1, y1).
    seen: [i64; 4],
    /// Where the last frame is on the page (its top left).
    at: (i64, i64),
}

impl Canvas {
    fn new(longest: u32) -> Canvas {
        Canvas {
            longest: longest.max(1),
            last: None,
            last_rows: Vec::new(),
            last_cols: Vec::new(),
            buf: Vec::new(),
            bx: 0,
            by: 0,
            bw: 0,
            bh: 0,
            seen: [0; 4],
            at: (0, 0),
        }
    }

    fn length(&self) -> u32 {
        let [x0, y0, x1, y1] = self.seen;
        u32::try_from(x1.saturating_sub(x0).max(y1.saturating_sub(y0))).unwrap_or(0)
    }

    fn push(&mut self, frame: Raster) -> Step {
        let (w, h) = (frame.width(), frame.height());
        let rows = rows_over(&frame, 0..short_of_bar(w));
        let cols = cols_over(&frame, 0..short_of_bar(h));
        let Some(last) = self.last.clone() else {
            // The first frame is the canvas.
            self.buf = frame.pixels().to_vec();
            (self.bx, self.by, self.bw, self.bh) = (0, 0, w, h);
            self.seen = [0, 0, i64::from(w), i64::from(h)];
            self.at = (0, 0);
            (self.last_rows, self.last_cols, self.last) = (rows, cols, Some(frame));
            return Step::Started;
        };
        if w != last.width() || h != last.height() {
            return Step::WrongSize;
        }
        let same = |a: &[(u64, bool)], b: &[(u64, bool)]| a.iter().zip(b).all(|(x, y)| x.0 == y.0);
        if same(&rows, &self.last_rows) || same(&cols, &self.last_cols) {
            return Step::Unchanged;
        }
        // What stayed put at the edges: a sticky header and footer, side bars.
        let (top, bottom) = still(&rows, &self.last_rows);
        let (left, right) = still(&cols, &self.last_cols);
        let (wu, hu) = (w as usize, h as usize);
        // Each way fingerprinted without what stays put the other way: rows without the side
        // bars, columns without the header and footer.
        let xs = left..wu.saturating_sub(right).min(short_of_bar(w));
        let ys = top..hu.saturating_sub(bottom).min(short_of_bar(h));
        let down = moved(&rows_over(&frame, xs.clone()), &rows_over(&last, xs), top, bottom);
        let across = moved(&cols_over(&frame, ys.clone()), &cols_over(&last, ys), left, right);
        let (dx, dy) = match (down, across) {
            (Some(d), Some(a)) if a.beats(&d) => (a.by, 0),
            (Some(d), _) => (0, d.by),
            (None, Some(a)) => (a.by, 0),
            (None, None) => return Step::Lost,
        };
        let at = (self.at.0.saturating_add(dx), self.at.1.saturating_add(dy));
        let [x0, y0, x1, y1] = self.seen;
        let seen = [x0.min(at.0), y0.min(at.1), x1.max(at.0.saturating_add(i64::from(w))), y1.max(at.1.saturating_add(i64::from(h)))];
        if !fits(seen, self.longest) || !self.make_room(seen) {
            return Step::Full;
        }
        self.paint(&frame, at, [top, bottom, left, right]);
        self.seen = seen;
        self.at = at;
        (self.last_rows, self.last_cols, self.last) = (rows, cols, Some(frame));
        Step::Scrolled(u32::try_from(dx.unsigned_abs().max(dy.unsigned_abs())).unwrap_or(u32::MAX))
    }

    /// Makes the canvas cover `want` of the page, keeping what's been seen; false when it can't
    /// have the memory. It grows with room to spare the way it grew (half as much again as what's
    /// been seen that way, or a frame), so a page scrolled a little at a time isn't copied each
    /// time; never past the longest side or [`MAX_PIXELS`].
    fn make_room(&mut self, want: [i64; 4]) -> bool {
        let [x0, y0, x1, y1] = want;
        let (bx1, by1) = (self.bx.saturating_add(i64::from(self.bw)), self.by.saturating_add(i64::from(self.bh)));
        if x0 >= self.bx && y0 >= self.by && x1 <= bx1 && y1 <= by1 {
            return true;
        }
        let (ww, wh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let side = i64::from(self.longest.min(MAX_SIDE)).max(ww).max(wh);
        let (fw, fh) = self.last.as_ref().map_or((1, 1), |f| (i64::from(f.width()), i64::from(f.height())));
        let mut xs = span((self.bx, bx1), (x0, x1), (ww / 2).max(fw), side);
        let tallest = |xs: (i64, i64)| (i64::try_from(MAX_PIXELS).unwrap_or(i64::MAX) / xs.1.saturating_sub(xs.0).max(1)).min(side);
        if tallest(xs) < wh {
            xs = (x0, x1);
        }
        let ys = span((self.by, by1), (y0, y1), (wh / 2).max(fh), tallest(xs));
        let (Ok(nw), Ok(nh)) = (u32::try_from(xs.1.saturating_sub(xs.0)), u32::try_from(ys.1.saturating_sub(ys.0))) else { return false };
        let Ok(len) = checked_len(nw, nh) else { return false };
        let mut buf = Vec::new();
        if buf.try_reserve_exact(len).is_err() {
            return false;
        }
        buf.extend(std::iter::repeat_n(UNSEEN, len / 4).flatten());
        // What's been seen, copied across.
        let [sx0, sy0, sx1, sy1] = self.seen;
        let row = usize::try_from(sx1.saturating_sub(sx0)).unwrap_or(0).saturating_mul(4);
        for y in sy0..sy1 {
            let (Some(f), Some(t)) = (offset(self.bx, self.by, self.bw, sx0, y), offset(xs.0, ys.0, nw, sx0, y)) else { continue };
            if let (Some(src), Some(dst)) = (self.buf.get(f..f.saturating_add(row)), buf.get_mut(t..t.saturating_add(row))) {
                dst.copy_from_slice(src);
            }
        }
        (self.buf, self.bx, self.by, self.bw, self.bh) = (buf, xs.0, ys.0, nw, nh);
        true
    }

    /// Puts a frame on the canvas with its top left at `at`: its body over what was there, and
    /// the rows and columns at its edges that stayed put (`still`: top, bottom, left, right; a
    /// sticky header, a footer, side bars) only where nothing has been seen yet, so they're kept
    /// once, at the far ends of what was seen.
    fn paint(&mut self, frame: &Raster, at: (i64, i64), still: [usize; 4]) {
        let (w, h) = (frame.width() as usize, frame.height() as usize);
        let [top, bottom, left, right] = still;
        let body_rows = top..h.saturating_sub(bottom);
        let (b0, b1) = (left.min(w) * 4, w.saturating_sub(right).max(left.min(w)) * 4);
        let row_bytes = w * 4;
        for (y, src) in frame.pixels().chunks_exact(row_bytes.max(4)).enumerate() {
            let Some(start) = offset(self.bx, self.by, self.bw, at.0, at.1.saturating_add(signed(y))) else { continue };
            let Some(dst) = self.buf.get_mut(start..start.saturating_add(row_bytes)) else { continue };
            if body_rows.contains(&y) {
                if let (Some(d), Some(s)) = (dst.get_mut(b0..b1), src.get(b0..b1)) {
                    d.copy_from_slice(s);
                }
                let (before, after) = dst.split_at_mut(b0.min(dst.len()));
                fill_unseen(Some(before), src.get(..b0));
                fill_unseen(after.get_mut(b1.saturating_sub(b0)..), src.get(b1..));
            } else {
                fill_unseen(Some(dst), Some(src));
            }
        }
    }

    /// What's been seen, as a picture: see-through where it never was (beside a page scrolled
    /// down and then across).
    fn cut(&self) -> Option<Raster> {
        let [x0, y0, x1, y1] = self.seen;
        let (w, h) = (u32::try_from(x1.saturating_sub(x0)).ok()?, u32::try_from(y1.saturating_sub(y0)).ok()?);
        let len = checked_len(w, h).ok()?;
        let mut out = Vec::new();
        out.try_reserve_exact(len).ok()?;
        let row = w as usize * 4;
        for y in y0..y1 {
            let start = offset(self.bx, self.by, self.bw, x0, y)?;
            out.extend_from_slice(self.buf.get(start..start.checked_add(row)?)?);
        }
        Raster::new(w, h, out).ok()
    }

    fn finish(self) -> Option<Raster> {
        let [x0, y0, x1, y1] = self.seen;
        if [x0, y0, x1, y1] == [self.bx, self.by, self.bx.saturating_add(i64::from(self.bw)), self.by.saturating_add(i64::from(self.bh))] {
            return Raster::new(self.bw, self.bh, self.buf).ok();
        }
        self.cut()
    }
}

/// One notch of a mouse wheel, as systems count it.
pub const NOTCH: i32 = 120;
/// Frames in a row that didn't move, after the wheel was turned, before the page is taken to be at
/// its end. The wheel is turned again every [`RETRY_EVERY`] of them (the page may be slow, or a
/// turn too small to move it).
pub const QUIET_END: u32 = 6;
pub const RETRY_EVERY: u32 = 2;
/// Frames in a row that could not be joined before scrolling by itself gives up (something other
/// than scrolling keeps changing there).
pub const LOST_END: u32 = 6;
/// The smallest turn it steps down to when a turn went too far.
pub const MIN_TURN: i32 = 40;

/// Scrolling by itself: what to do after each frame, from what the frame did. The wheel is
/// turned a notch whenever the picture moved; the page has reached its end when the picture stops
/// changing; a frame that could not be joined (the turn went further than the area is tall) is
/// undone with the opposite turn and the turns are made smaller. A page that never moves when the
/// wheel turns is left to be scrolled by hand. It does no input itself: the service turns the
/// wheel and takes the frames, and the tests play a page made up.
///
/// Up the page it turns the wheel the other way; right and left it turns the sideways wheel
/// ([`Pacer::sideways`]). A page that goes any way is scrolled down, and at its end left to the
/// owner to scroll on, any way.
#[derive(Clone, Debug)]
pub struct Pacer {
    /// The turn for one step, how far (the way is `sign`).
    turn: i32,
    /// The turn sent last, undone when its frame is lost (0: nothing to undo).
    last: i32,
    /// Frames in a row that didn't move.
    quiet: u32,
    /// Frames in a row that could not be joined.
    lost: u32,
    /// Whether the page has moved at all since it began.
    moved: bool,
    /// Left to the owner: the page didn't move when the wheel turned.
    by_hand: bool,
    /// The longest the picture may get.
    cap: u32,
    /// 1 down or right, -1 up or left.
    sign: i32,
    /// The sideways wheel is turned (right and left).
    sideways: bool,
    /// At the end of the page the owner scrolls on, rather than it stopping (any way).
    then_by_hand: bool,
}

/// What to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Turn the wheel this much: more than 0 goes down the page (or right, with the sideways
    /// wheel: [`Pacer::sideways`]), [`NOTCH`] is one notch.
    Wheel(i32),
    /// Take the next frame.
    Wait,
    /// The wheel moves nothing there, or the page that goes any way is at its end: the owner
    /// scrolls it by hand from now on.
    ByHand,
    /// The picture is done.
    Stop(End),
}

/// Why scrolling by itself stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The page stopped moving: its end (its bottom, top, right or left edge).
    Bottom,
    /// The picture is as long as it may get.
    Long,
    /// The frames could not be joined again.
    Lost,
}

impl Pacer {
    /// Scrolls down until the picture is `cap` rows long at most.
    pub fn new(cap: u32) -> Pacer {
        Pacer::toward(ScrollDirection::Down, cap)
    }

    /// Scrolls the page `direction` until the picture is `cap` long at most (any way: down, then
    /// the owner).
    pub fn toward(direction: ScrollDirection, cap: u32) -> Pacer {
        let (sign, sideways) = match direction {
            ScrollDirection::Down | ScrollDirection::Any => (1, false),
            ScrollDirection::Up => (-1, false),
            ScrollDirection::Right => (1, true),
            ScrollDirection::Left => (-1, true),
        };
        Pacer {
            turn: NOTCH,
            last: 0,
            quiet: 0,
            lost: 0,
            moved: false,
            by_hand: false,
            cap: cap.max(1),
            sign,
            sideways,
            then_by_hand: direction == ScrollDirection::Any,
        }
    }

    /// Whether the owner scrolls from now on.
    pub fn by_hand(&self) -> bool {
        self.by_hand
    }

    /// Whether the wheel it turns is the sideways one (the page goes right or left).
    pub fn sideways(&self) -> bool {
        self.sideways
    }

    /// Whether the page has moved since it began.
    pub fn has_moved(&self) -> bool {
        self.moved
    }

    /// Leaves the scrolling to the owner from now on (the wheel can't be turned there): it only
    /// waits for frames, and still stops at the longest picture.
    pub fn hand_over(&mut self) {
        self.by_hand = true;
    }

    fn send(&mut self, turn: i32) -> Next {
        let turn = turn.saturating_mul(self.sign);
        self.last = turn;
        Next::Wheel(turn)
    }

    /// What to do after a frame that did `step`, the picture now `length` long.
    pub fn after(&mut self, step: Step, length: u32) -> Next {
        if matches!(step, Step::Full) || length >= self.cap {
            return Next::Stop(End::Long);
        }
        if self.by_hand {
            return Next::Wait;
        }
        match step {
            Step::Started | Step::Scrolled(_) => {
                self.moved |= step != Step::Started;
                self.quiet = 0;
                self.lost = 0;
                self.send(self.turn)
            }
            Step::Unchanged => {
                self.quiet = self.quiet.saturating_add(1);
                if self.quiet >= QUIET_END {
                    if self.moved && !self.then_by_hand {
                        return Next::Stop(End::Bottom);
                    }
                    self.by_hand = true;
                    return Next::ByHand;
                }
                if self.quiet.is_multiple_of(RETRY_EVERY) { self.send(self.turn) } else { Next::Wait }
            }
            Step::Lost => {
                self.quiet = 0;
                self.lost = self.lost.saturating_add(1);
                if self.lost >= LOST_END {
                    return Next::Stop(End::Lost);
                }
                // Lost again before the undo shows: nothing more to undo, and the turns stay as
                // they are.
                let undo = self.last.saturating_neg();
                self.last = 0;
                if undo == 0 {
                    return Next::Wait;
                }
                self.turn = (self.turn / 2).max(MIN_TURN);
                Next::Wheel(undo)
            }
            Step::WrongSize | Step::Full => Next::Wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tall "page" whose rows all differ, with a fixed header and footer, seen through a
    /// window of `h` rows scrolled to `top`.
    fn page_row(y: u32, x: u32) -> [u8; 4] {
        let v = (y.wrapping_mul(2_654_435_761) >> 8) as u8;
        let w = ((y * 7 + x * 13) % 251) as u8;
        [v, w, (x % 17) as u8 * 9, 255]
    }

    fn view(top: u32, w: u32, h: u32, header: u32, footer: u32) -> Raster {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = if y < header {
                    [10, 20, (x % 50) as u8 + 30, 255]
                } else if y >= h - footer {
                    [200, (x % 40) as u8, 90, 255]
                } else {
                    page_row(top + y, x)
                };
                px.extend_from_slice(&c);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    #[test]
    fn joins_scrolled_frames_keeping_header_and_footer_once() {
        let (w, h, header, footer) = (120, 80, 6, 5);
        let mut s = Stitcher::new();
        assert_eq!(s.push(view(0, w, h, header, footer)), Step::Started);
        assert_eq!(s.push(view(0, w, h, header, footer)), Step::Unchanged);
        assert_eq!(s.push(view(17, w, h, header, footer)), Step::Scrolled(17));
        assert_eq!(s.push(view(40, w, h, header, footer)), Step::Scrolled(23));
        assert_eq!(s.push(view(41, w, h, header, footer)), Step::Scrolled(1));
        let out = s.finish().unwrap();
        assert_eq!(out.height(), h + 41);
        // The page reads straight through, and the footer is at the very end.
        let body_rows = h - header - footer + 41;
        for y in 0..body_rows {
            let want = page_row(y + header, 3);
            let got = out.pixel(3, header + y).unwrap();
            assert_eq!([got.r, got.g, got.b, got.a], want, "row {y}");
        }
        let foot = out.pixel(3, out.height() - 1).unwrap();
        assert_eq!(foot.r, 200);
    }

    #[test]
    fn refuses_what_is_not_scrolling() {
        let (w, h) = (60, 40);
        let mut s = Stitcher::new();
        s.push(view(0, w, h, 0, 0));
        assert_eq!(s.push(view(1000, w, h, 0, 0)), Step::Lost, "too far: nothing in common");
        assert_eq!(s.push(view(0, w + 1, h, 0, 0)), Step::WrongSize);
        let flat = Raster::filled(w, h, screengrabcraft_model::Color::WHITE).unwrap();
        assert_eq!(s.push(flat), Step::Lost);
        assert_eq!(s.length(), h);
    }

    /// Scrolling by itself, played on a made-up page: its top can go from 0 to `end`, it's seen
    /// through an area `h` rows tall (a header of 6 and a footer of 5 staying put), a notch of the
    /// wheel moves it `per_notch` rows, and a turn shows `lag` frames after it's made. The
    /// picture, how it ended and the turns made.
    fn play(end: u32, h: u32, per_notch: i32, lag: usize, cap: u32) -> (Raster, Next, Vec<i32>) {
        let (w, header, footer) = (90, 6, 5);
        let mut s = Stitcher::new();
        let mut pacer = Pacer::new(cap);
        let mut top = 0i64;
        let mut coming = std::collections::VecDeque::new();
        let mut turns = Vec::new();
        for _ in 0..5000 {
            while coming.len() > lag {
                let turn: i32 = coming.pop_front().unwrap();
                top = (top + i64::from(turn) * i64::from(per_notch) / i64::from(NOTCH)).clamp(0, i64::from(end));
            }
            let step = s.push(view(top as u32, w, h, header, footer));
            match pacer.after(step, s.length()) {
                Next::Wheel(turn) => {
                    turns.push(turn);
                    coming.push_back(turn);
                }
                Next::Wait => coming.push_back(0),
                last @ (Next::Stop(_) | Next::ByHand) => return (s.finish().unwrap(), last, turns),
            }
        }
        panic!("it never stopped");
    }

    /// The page reads straight through the picture, from its top to `rows` rows of it.
    fn reads_straight(out: &Raster, rows: u32) {
        for y in 0..rows {
            let want = page_row(y + 6, 3);
            let got = out.pixel(3, 6 + y).unwrap();
            assert_eq!([got.r, got.g, got.b, got.a], want, "row {y}");
        }
        assert_eq!(out.pixel(3, out.height() - 1).unwrap().r, 200, "the footer is at the very end");
    }

    #[test]
    fn scrolling_by_itself_goes_to_the_end_of_the_page_and_stops() {
        for lag in [0, 1, 2] {
            let (out, end, turns) = play(500, 80, 40, lag, 60_000);
            assert_eq!(end, Next::Stop(End::Bottom), "lag {lag}");
            assert_eq!(out.height(), 80 + 500, "the whole page, lag {lag}");
            reads_straight(&out, 80 + 500 - 11);
            assert!(turns.iter().all(|t| *t == NOTCH), "a notch at a time: {turns:?}");
        }
    }

    #[test]
    fn a_turn_that_goes_too_far_is_undone_and_the_turns_get_smaller() {
        // A notch moves the page 100 rows: more than the 69 that change in the area.
        let (out, end, turns) = play(400, 80, 100, 1, 60_000);
        assert_eq!(end, Next::Stop(End::Bottom));
        assert_eq!(out.height(), 80 + 400);
        reads_straight(&out, 80 + 400 - 11);
        assert_eq!(turns.get(..2), Some(&[NOTCH, -NOTCH][..]), "the first turn is taken back");
        assert!(turns.iter().skip(2).all(|t| *t == NOTCH / 2), "then half a notch: {turns:?}");
    }

    #[test]
    fn scrolling_by_itself_stops_at_the_longest_picture() {
        let (out, end, _) = play(5000, 80, 40, 0, 300);
        assert_eq!(end, Next::Stop(End::Long));
        assert!((300..300 + 40).contains(&out.height()), "{}", out.height());
        reads_straight(&out, out.height() - 11);
    }

    #[test]
    fn a_page_the_wheel_doesnt_move_is_left_to_be_scrolled_by_hand() {
        let (out, end, turns) = play(500, 80, 0, 0, 60_000);
        assert_eq!(end, Next::ByHand);
        assert_eq!(out.height(), 80);
        assert_eq!(turns.len() as u32, 1 + (QUIET_END - 1) / RETRY_EVERY, "tried a few times: {turns:?}");
        // From then on it only waits for the owner, and still stops at the longest picture.
        let mut p = Pacer::new(200);
        for _ in 0..QUIET_END {
            p.after(Step::Unchanged, 80);
        }
        assert!(p.by_hand());
        assert_eq!(p.after(Step::Scrolled(40), 120), Next::Wait);
        assert_eq!(p.after(Step::Unchanged, 120), Next::Wait);
        assert_eq!(p.after(Step::Scrolled(90), 210), Next::Stop(End::Long));
    }

    #[test]
    fn scrolling_by_itself_gives_up_on_an_area_that_changes_of_itself() {
        let (w, h) = (60, 40);
        let mut s = Stitcher::new();
        let mut p = Pacer::new(60_000);
        assert_eq!(p.after(s.push(view(0, w, h, 0, 0)), s.length()), Next::Wheel(NOTCH));
        let mut last = Next::Wait;
        for i in 1..=LOST_END {
            last = p.after(s.push(view(i * 5000, w, h, 0, 0)), s.length());
            if i == 1 {
                assert_eq!(last, Next::Wheel(-NOTCH), "the turn is taken back");
            } else if i < LOST_END {
                assert_eq!(last, Next::Wait, "nothing more to take back");
            }
        }
        assert_eq!(last, Next::Stop(End::Lost));
        assert_eq!(s.length(), h, "what it had is kept");
    }

    #[test]
    fn the_pacer_takes_any_steps_without_fuss() {
        let steps = [Step::Started, Step::Scrolled(0), Step::Scrolled(u32::MAX), Step::Unchanged, Step::Lost, Step::WrongSize, Step::Full];
        for direction in ScrollDirection::ALL {
            for cap in [0, 1, u32::MAX] {
                let mut p = Pacer::toward(direction, cap);
                for i in 0..500usize {
                    let step = steps[(i * 7 + i / 3) % steps.len()];
                    let _ = p.after(step, (i as u32).wrapping_mul(2_654_435_761));
                }
            }
        }
    }

    fn rgba(r: &Raster, x: u32, y: u32) -> [u8; 4] {
        let c = r.pixel(x, y).unwrap();
        [c.r, c.g, c.b, c.a]
    }

    /// A wide page seen through an area `w` columns wide and `h` rows tall, scrolled `left`
    /// columns across, a side bar of `lbar` columns at its left and `rbar` at its right staying
    /// put: [`view`] on its side.
    fn hview(left: u32, w: u32, h: u32, lbar: u32, rbar: u32) -> Raster {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = if x < lbar {
                    [10, 20, (y % 50) as u8 + 30, 255]
                } else if x >= w - rbar {
                    [200, (y % 40) as u8, 90, 255]
                } else {
                    page_row(left + x, y)
                };
                px.extend_from_slice(&c);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    #[test]
    fn a_page_scrolled_up_is_joined_from_its_top_keeping_header_and_footer_once() {
        let (w, h, header, footer) = (120, 80, 6, 5);
        let mut s = Stitcher::toward(ScrollDirection::Up, MAX_SIDE);
        let tops = [300, 300, 283, 260, 259, 200, 140, 80, 20, 0];
        let steps = [Step::Unchanged, Step::Scrolled(17), Step::Scrolled(23), Step::Scrolled(1), Step::Scrolled(59)];
        assert_eq!(s.push(view(tops[0], w, h, header, footer)), Step::Started);
        for (i, top) in tops.iter().enumerate().skip(1) {
            let got = s.push(view(*top, w, h, header, footer));
            let want = steps.get(i - 1).copied().unwrap_or(Step::Scrolled(tops[i - 1] - top));
            assert_eq!(got, want, "to {top}");
        }
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (w, h + 300));
        // The page reads straight down from its top, the header above it and the footer below.
        for y in header..out.height() - footer {
            assert_eq!(rgba(&out, 3, y), page_row(y, 3), "row {y}");
        }
        assert_eq!(rgba(&out, 3, 0)[0], 10, "the header at the top");
        assert_eq!(rgba(&out, 3, out.height() - 1)[0], 200, "the footer at the bottom");
    }

    /// A page scrolled `lefts` across (right or left) with side bars of 7 and 4 columns: the
    /// picture.
    fn across(direction: ScrollDirection, lefts: &[u32]) -> Raster {
        let (w, h, lbar, rbar) = (100, 90, 7, 4);
        let mut s = Stitcher::toward(direction, MAX_SIDE);
        assert_eq!(s.push(hview(lefts[0], w, h, lbar, rbar)), Step::Started);
        for pair in lefts.windows(2) {
            let want = if pair[0] == pair[1] { Step::Unchanged } else { Step::Scrolled(pair[0].abs_diff(pair[1])) };
            assert_eq!(s.push(hview(pair[1], w, h, lbar, rbar)), want, "{direction:?} to {}", pair[1]);
        }
        let out = s.finish().unwrap();
        let far = lefts.iter().max().unwrap();
        assert_eq!((out.width(), out.height()), (w + far, h), "{direction:?}");
        // The page reads straight across, a side bar at each end.
        for x in lbar..out.width() - rbar {
            for y in [0, 3, h - 1] {
                assert_eq!(rgba(&out, x, y), page_row(x, y), "{direction:?} column {x}");
            }
        }
        assert_eq!(rgba(&out, 0, 3)[0], 10, "{direction:?}: the left side bar at the left");
        assert_eq!(rgba(&out, out.width() - 1, 3)[0], 200, "{direction:?}: the right side bar at the right");
        out
    }

    #[test]
    fn a_page_scrolled_right_or_left_is_joined_keeping_its_side_bars_once() {
        across(ScrollDirection::Right, &[0, 0, 23, 50, 51, 120, 190, 250]);
        across(ScrollDirection::Left, &[250, 227, 200, 200, 199, 130, 60, 0]);
    }

    #[test]
    fn a_frame_of_another_size_is_left_out_whichever_way() {
        for d in ScrollDirection::ALL {
            let mut s = Stitcher::toward(d, MAX_SIDE);
            assert_eq!(s.push(view(0, 60, 40, 0, 0)), Step::Started);
            for other in [view(0, 61, 40, 0, 0), view(0, 60, 41, 0, 0), view(0, 40, 60, 0, 0)] {
                assert_eq!(s.push(other), Step::WrongSize, "{d:?}");
            }
            // Along the way it goes; any way, the longer side.
            let along = if d.sideways() || d == ScrollDirection::Any { 60 } else { 40 };
            assert_eq!(s.length(), along, "{d:?}");
            let out = s.finish().unwrap();
            assert_eq!((out.width(), out.height()), (60, 40), "{d:?}: as taken");
        }
    }

    /// Scrolling by itself `direction` on a made-up page whose far edge is 400 away, seen through
    /// an area 80 long the way it goes (a header and footer of 6 and 5, or side bars), a notch
    /// moving it `per_notch`, each turn showing a frame after it's made. The picture, how it
    /// ended, and the turns made with whether each was of the sideways wheel.
    fn play_toward(direction: ScrollDirection, per_notch: i32) -> (Raster, Next, Vec<(i32, bool)>) {
        let end = 400i64;
        let mut s = Stitcher::toward(direction, MAX_SIDE);
        let mut pacer = Pacer::toward(direction, 60_000);
        // Up and left start at the far end.
        let mut pos = if matches!(direction, ScrollDirection::Up | ScrollDirection::Left) { end } else { 0 };
        let across = direction.sideways();
        let mut coming = std::collections::VecDeque::new();
        let mut turns = Vec::new();
        for _ in 0..5000 {
            while coming.len() > 1 {
                let (turn, sideways): (i32, bool) = coming.pop_front().unwrap();
                // A turn of the other wheel moves nothing.
                if sideways == across {
                    pos = (pos + i64::from(turn) * i64::from(per_notch) / i64::from(NOTCH)).clamp(0, end);
                }
            }
            let frame = if across { hview(pos as u32, 80, 90, 6, 5) } else { view(pos as u32, 90, 80, 6, 5) };
            match pacer.after(s.push(frame), s.length()) {
                Next::Wheel(turn) => {
                    turns.push((turn, pacer.sideways()));
                    coming.push_back((turn, pacer.sideways()));
                }
                Next::Wait => coming.push_back((0, across)),
                last @ (Next::Stop(_) | Next::ByHand) => return (s.finish().unwrap(), last, turns),
            }
        }
        panic!("it never stopped");
    }

    #[test]
    fn scrolling_by_itself_turns_the_wheel_the_way_the_page_goes() {
        use ScrollDirection::{Down, Left, Right, Up};
        for (direction, way, sideways) in [(Down, NOTCH, false), (Up, -NOTCH, false), (Right, NOTCH, true), (Left, -NOTCH, true)] {
            assert_eq!(Pacer::toward(direction, 100).sideways(), sideways, "{direction:?}");
            let (out, end, turns) = play_toward(direction, 40);
            assert_eq!(end, Next::Stop(End::Bottom), "{direction:?}");
            assert!(turns.iter().all(|t| *t == (way, sideways)), "{direction:?}: {turns:?}");
            if sideways {
                assert_eq!((out.width(), out.height()), (80 + 400, 90), "{direction:?}");
                for x in 6..80 + 400 - 5 {
                    assert_eq!(rgba(&out, x, 3), page_row(x, 3), "{direction:?} column {x}");
                }
            } else {
                assert_eq!((out.width(), out.height()), (90, 80 + 400), "{direction:?}");
                reads_straight(&out, 80 + 400 - 11);
            }
        }
    }

    #[test]
    fn a_turn_up_that_goes_too_far_is_undone_with_a_turn_down() {
        let (out, end, turns) = play_toward(ScrollDirection::Up, 100);
        assert_eq!(end, Next::Stop(End::Bottom));
        assert_eq!(out.height(), 80 + 400);
        assert_eq!(turns.get(..2), Some(&[(-NOTCH, false), (NOTCH, false)][..]), "the first turn is taken back");
        assert!(turns.iter().skip(2).all(|t| *t == (-NOTCH / 2, false)), "then half a notch up: {turns:?}");
    }

    #[test]
    fn a_page_that_goes_any_way_is_scrolled_down_then_left_to_the_owner() {
        let (out, end, turns) = play_toward(ScrollDirection::Any, 40);
        assert_eq!(end, Next::ByHand, "at the end of the page the owner scrolls on");
        assert!(turns.iter().all(|t| *t == (NOTCH, false)), "down: {turns:?}");
        assert_eq!((out.width(), out.height()), (90, 80 + 400));
        reads_straight(&out, 80 + 400 - 11);
        // Then it only waits, and still stops at the longest picture.
        let mut p = Pacer::toward(ScrollDirection::Any, 1000);
        assert_eq!(p.after(Step::Started, 80), Next::Wheel(NOTCH));
        assert_eq!(p.after(Step::Scrolled(40), 120), Next::Wheel(NOTCH));
        let mut last = Next::Wait;
        for _ in 0..QUIET_END {
            last = p.after(Step::Unchanged, 120);
        }
        assert_eq!(last, Next::ByHand);
        assert!(p.by_hand() && p.has_moved());
        assert_eq!(p.after(Step::Scrolled(30), 150), Next::Wait);
        assert_eq!(p.after(Step::Scrolled(30), 1000), Next::Stop(End::Long));
    }

    /// A made-up page as wide as it's long, every pixel its own (anywhere, the far side of 0 too).
    fn page_px(x: i64, y: i64) -> [u8; 4] {
        let mut v = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        v ^= v >> 29;
        v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        v ^= v >> 32;
        [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]
    }

    /// A sticky header's pixel, and a side bar's: they stay put in the area.
    fn header_px(x: u32, y: u32) -> [u8; 4] {
        [10, 20 + y as u8, (x % 50) as u8 + 30, 255]
    }

    fn bar_px(x: u32) -> [u8; 4] {
        [200, 40 + x as u8, 90, 255]
    }

    /// The page seen through an area `w` × `h` from (`x`, `y`), with a sticky header of `header`
    /// rows and a side bar of `bar` columns at its left staying put.
    fn sheet(x: i64, y: i64, w: u32, h: u32, header: u32, bar: u32) -> Raster {
        let mut px = Vec::new();
        for vy in 0..h {
            for vx in 0..w {
                let c = if vy < header {
                    header_px(vx, vy)
                } else if vx < bar {
                    bar_px(vx)
                } else {
                    page_px(x + i64::from(vx), y + i64::from(vy))
                };
                px.extend_from_slice(&c);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    /// Whether (x, y) of the page is in an area `w` × `h` at any of `views`, below its first
    /// `header` rows and right of its first `bar` columns.
    fn in_view(views: &[(i64, i64)], w: u32, h: u32, header: u32, bar: u32, x: i64, y: i64) -> bool {
        views.iter().any(|(vx, vy)| (vx + i64::from(bar)..vx + i64::from(w)).contains(&x) && (vy + i64::from(header)..vy + i64::from(h)).contains(&y))
    }

    #[test]
    fn any_way_follows_the_page_down_then_right_and_back_without_doubling() {
        let (w, h) = (120u32, 80u32);
        let mut s = Stitcher::toward(ScrollDirection::Any, MAX_SIDE);
        use Step::{Scrolled, Unchanged};
        let path = [
            (0, 0, Step::Started),
            (0, 0, Unchanged),
            (0, 30, Scrolled(30)),
            (0, 75, Scrolled(45)),
            (40, 75, Scrolled(40)),
            (95, 75, Scrolled(55)),
            (150, 75, Scrolled(55)),
            // Back over what's there.
            (100, 75, Scrolled(50)),
            (60, 75, Scrolled(40)),
            (60, 20, Scrolled(55)),
            (60, 50, Scrolled(30)),
            (59, 50, Scrolled(1)),
        ];
        for (i, (x, y, want)) in path.iter().enumerate() {
            assert_eq!(s.push(sheet(*x, *y, w, h, 0, 0)), *want, "at {x}, {y}");
            if i == 6 {
                assert_eq!(s.length(), 150 + w, "its longer side");
            }
        }
        assert_eq!(s.length(), 150 + w, "going back adds nothing");
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (150 + w, 75 + h));
        // Everything seen is where it is on the page, once; what never was is see-through.
        let views: Vec<(i64, i64)> = path.iter().map(|(x, y, _)| (*x, *y)).collect();
        for y in 0..out.height() {
            for x in 0..out.width() {
                let (px, py) = (i64::from(x), i64::from(y));
                let got = rgba(&out, x, y);
                if in_view(&views, w, h, 0, 0, px, py) {
                    assert_eq!(got, page_px(px, py), "{x}, {y}");
                } else {
                    assert_eq!(got[3], 0, "{x}, {y} was never seen");
                }
            }
        }
    }

    #[test]
    fn any_way_grows_up_and_left_too() {
        let (w, h) = (100u32, 70u32);
        let mut s = Stitcher::toward(ScrollDirection::Any, MAX_SIDE);
        // From the middle of the page: up, left, a pixel at a time and more, then back.
        let path: [(i64, i64); 10] =
            [(500, 500), (500, 499), (500, 470), (500, 430), (499, 430), (460, 430), (400, 430), (430, 430), (430, 480), (430, 500)];
        assert_eq!(s.push(sheet(500, 500, w, h, 0, 0)), Step::Started);
        for pair in path.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let by = (a.0 - b.0).unsigned_abs().max((a.1 - b.1).unsigned_abs()) as u32;
            assert_eq!(s.push(sheet(b.0, b.1, w, h, 0, 0)), Step::Scrolled(by), "to {b:?}");
        }
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (100 + w, 70 + h));
        // The picture's top left is the page's (400, 430).
        for y in 0..out.height() {
            for x in 0..out.width() {
                let (px, py) = (400 + i64::from(x), 430 + i64::from(y));
                let got = rgba(&out, x, y);
                if in_view(&path, w, h, 0, 0, px, py) {
                    assert_eq!(got, page_px(px, py), "{x}, {y}");
                } else {
                    assert_eq!(got[3], 0, "{x}, {y} was never seen");
                }
            }
        }
    }

    #[test]
    fn any_way_keeps_a_sticky_header_and_a_side_bar_once() {
        let (w, h, header, bar) = (120u32, 80u32, 8u32, 10u32);
        let mut s = Stitcher::toward(ScrollDirection::Any, MAX_SIDE);
        let path = [(0, 0), (0, 30), (0, 60), (45, 60), (90, 60), (90, 25)];
        for (x, y) in path {
            assert!(matches!(s.push(sheet(x, y, w, h, header, bar)), Step::Started | Step::Scrolled(_)), "at {x}, {y}");
        }
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (90 + w, 60 + h));
        for y in 0..out.height() {
            for x in 0..out.width() {
                let (px, py) = (i64::from(x), i64::from(y));
                let got = rgba(&out, x, y);
                if in_view(&path, w, h, header, bar, px, py) {
                    // The page wherever it was seen: never a header or a side bar over it.
                    assert_eq!(got, page_px(px, py), "{x}, {y}");
                } else if y < header && x < w {
                    assert_eq!(got, header_px(x, y), "the header once at the top, {x}, {y}");
                } else if x < bar {
                    assert_eq!(got, bar_px(x), "the side bar down the left, {x}, {y}");
                } else if !in_view(&path, w, h, 0, 0, px, py) {
                    assert_eq!(got[3], 0, "{x}, {y} was never seen");
                }
            }
        }
    }

    /// What was never on screen (beside a page scrolled down and then across) is see-through, in
    /// the picture and in its PNG, so the editor shows its checkerboard there; everything seen is
    /// solid.
    #[test]
    fn what_was_never_on_screen_is_see_through() {
        let (w, h) = (60u32, 40u32);
        let mut s = Stitcher::toward(ScrollDirection::Any, MAX_SIDE);
        let path = [(0, 0), (0, 25), (0, 50), (30, 50), (60, 50)];
        for (x, y) in path {
            assert!(matches!(s.push(sheet(x, y, w, h, 0, 0)), Step::Started | Step::Scrolled(_)), "at {x}, {y}");
        }
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (60 + w, 50 + h));
        let png = crate::codec::encode(&out, screengrabcraft_model::ImageFormat::Png, 100).unwrap();
        let back = crate::codec::decode(&png).unwrap();
        for picture in [&out, &back] {
            let (mut clear, mut solid) = (0, 0);
            for y in 0..picture.height() {
                for x in 0..picture.width() {
                    let a = rgba(picture, x, y)[3];
                    if in_view(&path, w, h, 0, 0, i64::from(x), i64::from(y)) {
                        assert_eq!(a, 255, "seen at {x}, {y}: solid");
                        solid += 1;
                    } else {
                        assert_eq!(a, 0, "never on screen at {x}, {y}: see-through");
                        clear += 1;
                    }
                }
            }
            // The top right, beside the strip scrolled down, never was.
            assert_eq!(clear, 60 * 50, "{picture:?}");
            assert_eq!(solid, picture.width() * picture.height() - 60 * 50);
        }
    }

    #[test]
    fn junk_frames_and_odd_sizes_never_panic_whichever_way() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for d in ScrollDirection::ALL {
            let mut s = Stitcher::toward(d, 2000);
            for i in 0..300u32 {
                // Mostly one size, now and then another, some of them strips a pixel thin.
                let (w, h) = match i % 9 {
                    0 => (1 + (next() % 40) as u32, 1 + (next() % 40) as u32),
                    1 => (1, 1 + (next() % 300) as u32),
                    2 => (1 + (next() % 300) as u32, 1),
                    _ => (23, 31),
                };
                let px: Vec<u8> = match i % 5 {
                    // Flat, or one colour with a little noise.
                    0 => vec![77; (w * h * 4) as usize],
                    1 => (0..w * h * 4).map(|_| 120 + (next() % 3) as u8).collect(),
                    _ => (0..w * h * 4).map(|_| next() as u8).collect(),
                };
                let _ = s.push(Raster::new(w, h, px).unwrap());
                assert!(s.length() <= MAX_SIDE, "{d:?}: {}", s.length());
            }
            // Frames of the first size made from shifted copies of one another, some of them.
            let base: Vec<u8> = (0..23 * 31 * 4 * 3).map(|_| next() as u8).collect();
            for shift in [0usize, 5, 9, 2, 30, 1] {
                let start = shift * 23 * 4;
                let _ = s.push(Raster::new(23, 31, base[start..start + 23 * 31 * 4].to_vec()).unwrap());
            }
            if let Some(p) = s.finish() {
                assert!(p.width() <= MAX_SIDE && p.height() <= MAX_SIDE, "{d:?}");
            }
        }
    }

    #[test]
    fn a_page_longer_than_a_picture_may_be_stops_full() {
        // Any way, down a page 16 pixels wide, 50 rows a frame, until a side would pass MAX_SIDE.
        let mut s = Stitcher::toward(ScrollDirection::Any, u32::MAX);
        assert_eq!(s.push(sheet(0, 0, 16, 64, 0, 0)), Step::Started);
        let mut last = Step::Started;
        for i in 1..2000 {
            last = s.push(sheet(0, i * 50, 16, 64, 0, 0));
            if last != Step::Scrolled(50) {
                break;
            }
        }
        assert_eq!(last, Step::Full);
        assert!((MAX_SIDE - 50..=MAX_SIDE).contains(&s.length()), "{}", s.length());
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (16, MAX_SIDE - MAX_SIDE % 50 + 14));
        assert_eq!(rgba(&out, 5, out.height() - 1), page_px(5, i64::from(out.height()) - 1));
        // Right across, the same.
        let mut s = Stitcher::toward(ScrollDirection::Right, MAX_SIDE);
        let mut last = s.push(sheet(0, 0, 64, 16, 0, 0));
        for i in 1..2000 {
            last = s.push(sheet(i * 50, 0, 64, 16, 0, 0));
            if last != Step::Scrolled(50) {
                break;
            }
        }
        assert_eq!(last, Step::Full);
        let out = s.finish().unwrap();
        assert!(out.width() <= MAX_SIDE && out.width() > MAX_SIDE - 50 && out.height() == 16, "{out:?}");
        assert_eq!(rgba(&out, out.width() - 1, 5), page_px(i64::from(out.width()) - 1, 5));
        // Any way, no longer than the longest asked for.
        let mut s = Stitcher::toward(ScrollDirection::Any, 500);
        s.push(sheet(0, 0, 100, 60, 0, 0));
        let mut last = Step::Started;
        for i in 1..100 {
            last = s.push(sheet(i * 40, 0, 100, 60, 0, 0));
            if last == Step::Full {
                break;
            }
        }
        assert_eq!(last, Step::Full);
        assert!((460..=500).contains(&s.length()), "{}", s.length());
    }

    #[test]
    fn a_picture_too_large_to_make_is_refused_before_any_memory_is_taken() {
        assert!(fits([0, 0, 1920, 60_000], MAX_SIDE));
        assert!(!fits([0, 0, 20_000, 20_000], MAX_SIDE), "more than MAX_PIXELS");
        assert!(!fits([0, 0, 70_000, 10], u32::MAX), "longer than MAX_SIDE");
        assert!(!fits([0, 0, 600, 10], 500), "longer than the longest asked for");
        assert!(!fits([i64::MIN, 0, i64::MAX, 10], u32::MAX));
        assert!(!fits([0, 0, 0, 0], u32::MAX) && !fits([5, 5, 2, 9], u32::MAX), "empty, or back to front");
        assert_eq!(offset(i64::MIN, 0, 10, i64::MAX, 0), None);
        assert_eq!(offset(0, 0, 10, -1, 0), None);
        assert_eq!(span((0, 100), (-10, 100), 50, 1000), (-60, 100));
        assert_eq!(span((0, 100), (0, 140), 50, 120), (0, 140), "no spare past the most");
    }

    /// A made-up page to look at: cards of colour in rows on a pale sheet, with lines of "text"
    /// in them and a faint grain, so no two rows or columns are alike (as a real page's words make
    /// them).
    fn cards(x: i64, y: i64) -> [u8; 4] {
        const PALETTE: [[i32; 3]; 6] =
            [[0x4F, 0x8A, 0xD9], [0x2E, 0xA8, 0xA4], [0xE0, 0x96, 0x2E], [0xD9, 0x56, 0x63], [0x86, 0x66, 0xCC], [0x52, 0xA8, 0x56]];
        let (col, row) = (x.div_euclid(180), y.div_euclid(110));
        let (cx, cy) = (x.rem_euclid(180), y.rem_euclid(110));
        let mut c = [242, 244, 248];
        if (16..164).contains(&cx) && (14..96).contains(&cy) {
            c = PALETTE[(col * 5 + row * 3).rem_euclid(6) as usize];
            if cy < 32 {
                c = c.map(|v| v + (255 - v) / 4);
            }
            let len = 50 + i64::from(page_px(col, row)[1] % 80);
            for (top, l) in [(42, len), (56, len - 30), (70, len / 2 + 25)] {
                if (top..top + 6).contains(&cy) && (28..28 + l).contains(&cx) {
                    c = [255, 255, 255];
                }
            }
        }
        let g = i32::from(page_px(x, y)[0] % 7) - 3;
        [(c[0] + g).clamp(0, 255) as u8, (c[1] + g).clamp(0, 255) as u8, (c[2] + g).clamp(0, 255) as u8, 255]
    }

    /// The card page seen through `w` × `h` from (`x`, `y`), with a dark side bar of `bar`
    /// columns at its left that stays put.
    fn card_view(x: i64, y: i64, w: u32, h: u32, bar: u32) -> Raster {
        let mut px = Vec::new();
        for vy in 0..h {
            for vx in 0..w {
                let c = if vx < bar {
                    let icon = (24..48).contains(&vx) && (vy % 56) >= 20 && (vy % 56) < 44;
                    if icon { [0x2E, 0xC4, 0xC0, 255] } else { [0x26, 0x2B, 0x36, 255] }
                } else {
                    cards(x + i64::from(vx), y + i64::from(vy))
                };
                px.extend_from_slice(&c);
            }
        }
        Raster::new(w, h, px).unwrap()
    }

    fn keep_for_the_eye(name: &str, picture: &Raster) {
        if let Ok(dir) = std::env::var("SGC_SHOTS") {
            let png = crate::codec::encode(picture, screengrabcraft_model::ImageFormat::Png, 100).unwrap();
            std::fs::write(format!("{dir}/{name}"), png).unwrap();
        }
    }

    /// A wide sheet of cards scrolled right by itself, its side bar staying put: the picture reads
    /// straight across with the side bar once. Kept as `scroll-right.png` when `SGC_SHOTS` names
    /// a folder.
    #[test]
    fn a_wide_page_scrolled_right_by_itself_reads_straight_across() {
        let (w, h, bar, end) = (640u32, 330u32, 72u32, 2000i64);
        let mut s = Stitcher::toward(ScrollDirection::Right, MAX_SIDE);
        let mut pacer = Pacer::toward(ScrollDirection::Right, 60_000);
        let mut left = 0i64;
        let mut finished = None;
        for _ in 0..1000 {
            match pacer.after(s.push(card_view(left, 0, w, h, bar)), s.length()) {
                // 150 pixels a notch, as a browser might.
                Next::Wheel(turn) if pacer.sideways() => left = (left + i64::from(turn) * 150 / i64::from(NOTCH)).clamp(0, end),
                Next::Wheel(_) | Next::Wait => {}
                last => {
                    finished = Some(last);
                    break;
                }
            }
        }
        assert_eq!(finished, Some(Next::Stop(End::Bottom)));
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (w + end as u32, h));
        for x in (bar..out.width()).step_by(7) {
            assert_eq!(rgba(&out, x, 60), cards(i64::from(x), 60), "column {x}");
        }
        assert_eq!(rgba(&out, 5, 5), [0x26, 0x2B, 0x36, 255], "the side bar at the left");
        keep_for_the_eye("scroll-right.png", &out);
    }

    /// A sheet of cards scrolled by hand down, then right, then back left and up over what's
    /// there: one picture of all it showed, nothing twice, see-through where it never went. Kept
    /// as `scroll-any.png` when `SGC_SHOTS` names a folder.
    #[test]
    fn a_sheet_scrolled_down_then_right_and_back_reads_as_one() {
        let (w, h) = (560u32, 380u32);
        let mut path: Vec<(i64, i64)> = (0..=5).map(|i| (0, i * 120)).collect();
        path.extend([160, 320, 480, 640, 800, 940].map(|x| (x, 600)));
        path.extend([780, 620, 460, 300, 140, 0].map(|x| (x, 600)));
        path.extend([480, 360, 300].map(|y| (0, y)));
        let mut s = Stitcher::toward(ScrollDirection::Any, 30_000);
        for (x, y) in &path {
            assert!(matches!(s.push(card_view(*x, *y, w, h, 0)), Step::Started | Step::Scrolled(_)), "at {x}, {y}");
        }
        let out = s.finish().unwrap();
        assert_eq!((out.width(), out.height()), (940 + w, 600 + h));
        assert_eq!(rgba(&out, 1200, 100), UNSEEN, "never seen up there");
        for (x, y) in [(10u32, 10u32), (300, 500), (550, 970), (900, 700), (1490, 975)] {
            assert_eq!(rgba(&out, x, y), cards(i64::from(x), i64::from(y)), "{x}, {y}");
        }
        keep_for_the_eye("scroll-any.png", &out);
    }
}

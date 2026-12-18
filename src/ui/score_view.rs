//! The written music: an endless strip gliding under a fixed cursor ("Both") and a page of systems ("Score", sight-reading).
use super::player::{Mode, Phase, Session};
use super::*;
use crate::audio::HALTED;
use crate::model::*;
use crate::practice::Mark;
use crate::progress::Follow;
use crate::score::{self, Engraved, Extras, HEAD_W, Layout, Score, Sym, System};
use std::ops::Range;
use std::sync::Arc;

/// Engraved music of the open song and where it stands on the screen. Made again when the song or a setting changes.
#[derive(Default)]
pub struct Sheet {
    music: Option<(Arc<Song>, Engraved)>,
    strip: Option<Strip>,
    page: Option<Page>,
    at: Option<f32>,    // strip: x under the cursor in the last frame; page: the height it had
    slide: Glide,       // strip: how far it still is from there after a jump
    scroll: Glide,      // page: DIPs above the visible part
    wheel: (usize, f32), // page: moved by hand this far from this system
    follow: Follow,     // what the strip and the page were made for
}
struct Strip {
    made: (Fingering, Region, f32), // with this fingering and loop, for paper this high
    fingers: Vec<bool>,             // and with the finger numbers of these notes besides (`Session::fingered`)
    score: Score,
    starts: Vec<(u32, System)>, // what stands at the left end from which tick on
}
struct Page {
    width: f32,
    fit: f32, // height it was made to fit, or 0
    room: f32, // height each system was made to fit, or 0
    fingering: Fingering,
    fingers: Vec<bool>,
    region: Region,
    s: f32, // DIPs per staff space
    score: Score,
    tops: Vec<f32>,  // y of each system, and the end of the last one
    done: Vec<f64>,  // per system: when its last notes begin
}

type Region = Option<(u32, u32)>; // the loop: bars a..b, with repeat signs

const CURSOR_X: f32 = 276.0;
const LEFT_X: f32 = 24.0; // left end of the staves in the strip; the brace stands before it
const PAD: f32 = 14.0; // above and below the page
pub const WORDS_H: f32 = 52.0; // the line of words between the page and the piano
const GAP: f32 = 1.2; // staff spaces between two systems
const MIN_PAGE: f32 = 7.0; // DIPs per staff space a page to read may shrink to

/// What every engraved score on the screens adds to the music. The one place that decides whether dynamics read off an
/// imported file are drawn: while dynamics are followed. Written marks always are, as in print. `fingers`: notes whose
/// finger numbers show besides those of the setting (by NoteId; where mistakes were made).
pub fn extras(repeat: Region, dip: f32, follow: Follow, fingers: &[bool]) -> Extras<'_> {
    Extras { repeat, dip, inferred: follow.dynamics(), fingers }
}

impl Sheet {
    fn music(&mut self, song: &Arc<Song>) -> &Engraved {
        if self.music.as_ref().is_none_or(|m| !Arc::ptr_eq(&m.0, song)) {
            *self = Sheet { music: Some((song.clone(), score::engrave(song))), ..Default::default() };
        }
        &self.music.as_ref().unwrap().1
    }
    /// Made again when what is followed changes: it decides whether the marks read off an imported file are drawn.
    fn follow(&mut self, follow: Follow) {
        if self.follow != follow {
            (self.strip, self.page, self.follow) = (None, None, follow);
        }
    }
    /// `height`: of the paper; the staves are made as large as fits, within reason.
    fn make_strip(&mut self, song: &Arc<Song>, fingering: Fingering, fingers: &[bool], region: Region, height: f32) {
        let follow = self.follow;
        let music = self.music(song);
        let mut dip = MAX_STRIP;
        let mut strip = Score::default();
        for _ in 0..3 {
            // numbers do not shrink with the staves: they take more room when the staves are small
            strip = score::layout_with(music, song, Layout::Strip, 0..usize::MAX, fingering, extras(region, dip, follow, fingers));
            let Some(sys) = strip.systems.first() else { return };
            let fits = strip_scale(sys, height);
            if fits >= dip - 0.05 {
                break;
            }
            dip = fits;
        }
        let all = |bars: Range<usize>| score::layout_with(music, song, Layout::Strip, bars, fingering, extras(None, dip, follow, fingers));
        let Some(whole) = strip.systems.first_mut() else { return };
        // Clefs, key and time in force stay put at the left end, so the music itself starts without a time signature.
        let time = |sys: &System| sys.glyphs.partition_point(|g| g.x < sys.anchors[0].1 - 1.5);
        whole.glyphs.drain(..time(whole)).filter(|g| matches!(g.sym, Sym::BarNo | Sym::Dot | Sym::Dyn | Sym::Ped)).collect::<Vec<_>>().into_iter().for_each(|g| whole.glyphs.insert(0, g));
        let mut ticks: Vec<u32> = song.key_sigs.iter().map(|k| k.tick).chain(song.time_sigs.iter().map(|t| t.tick)).collect();
        ticks.sort_unstable();
        ticks.dedup();
        let starts = ticks.into_iter().map(|tick| {
            let bar = song.bars.partition_point(|b| b.tick < tick).min(song.bars.len() - 2);
            let mut sys = all(bar..bar + 1).systems.remove(0);
            let n = time(&sys);
            sys.prefix.extend(sys.glyphs.drain(..n).filter(|g| g.sym == Sym::Digit));
            sys.prefix_w = sys.anchors[0].1 - HEAD_W / 2.0 - 1.0;
            for g in sys.prefix.iter_mut().filter(|g| g.y >= sys.bass_y - 1.0) {
                g.y += whole.bass_y - sys.bass_y;
            }
            sys.bass_y = whole.bass_y;
            (tick, sys)
        });
        let starts = starts.collect();
        self.strip = Some(Strip { made: (fingering, region, height), fingers: fingers.to_vec(), score: strip, starts });
    }
    /// `fit`: make the staves smaller, within reason, until everything is this high; 0 = do not.
    /// `room`: the same until each system is this high (with the paper's margins), so none is cut off; 0 = do not.
    /// `fingering`: the setting, and the notes whose finger numbers show besides.
    fn make_page(&mut self, song: &Arc<Song>, width: f32, fit: f32, room: f32, (fingering, fingers): (Fingering, &[bool]), region: Region) {
        let follow = self.follow;
        let music = self.music(song);
        let make = |s: f32, dip: f32| {
            let score = score::layout_with(music, song, Layout::Page { width: width / s }, 0..usize::MAX, fingering, extras(region, dip, follow, fingers));
            let mut y = PAD;
            let mut tops = vec![y];
            for sys in &score.systems {
                y += (sys.bottom - sys.top + GAP) * s;
                tops.push(y);
            }
            let tallest = score.systems.iter().map(|y| y.bottom - y.top).fold(0.0, f32::max);
            let fits = (y - GAP * s + PAD <= fit || fit == 0.0) && (tallest * s + 2.0 * PAD <= room || room == 0.0);
            (score, tops, fits)
        };
        // The whole piece to read in view: smaller staves, and at the smallest smaller numbers, down to about their
        // usual size. If even that is too much, the numbers keep their size and the page scrolls.
        let mut s = (width / 86.0).clamp(9.0, 14.0);
        let mut page = make(s, s);
        while !page.2 && s > MIN_PAGE {
            s = (s - 0.5).max(MIN_PAGE);
            page = make(s, s);
        }
        let (score, tops, _) = if page.2 { page } else { (1..=3).map(|k| make(s, s * (1.0 + 0.15 * k as f32))).find(|p| p.2).unwrap_or(page) };
        let mut done = vec![f64::INFINITY; score.systems.len()];
        for (n, h) in song.notes.iter().zip(&score.heads).filter(|(_, h)| h.system != u32::MAX) {
            let t = &mut done[h.system as usize];
            *t = if t.is_finite() { t.max(n.t0) } else { n.t0 };
        }
        self.page = Some(Page { width, fit, room, fingering, fingers: fingers.to_vec(), region, s, score, tops, done });
    }
}

/// Cursor x in a system. Music is not spaced evenly, so the plain position speeds up and slows down at every note;
/// the mean over one beat around it moves calmly and is never more than half a notehead or so away.
fn glide_x(score: &Score, i: usize, tick: f64) -> f32 {
    const N: i32 = 16;
    let sys = &score.systems[i];
    let (a, b) = (sys.tick0 as f64, sys.tick1 as f64 - 1.0);
    let tick = tick.clamp(a, b);
    let half = (PPQ as f64 / 2.0).min(tick - a).min(b - tick);
    (0..N).map(|k| score.locate(tick + half * ((2 * k + 1) as f64 / N as f64 - 1.0)).1).sum::<f32>() / N as f32
}

/// Notes the person should play right now: marked in the score.
fn due(app: &App, s: &Session) -> Vec<NoteId> {
    if s.phase != Phase::Playing {
        return if matches!(s.phase, Phase::Ended { .. }) { vec![] } else { s.first.clone() };
    }
    if s.mode == Mode::Reading {
        return s.reading.hint.clone();
    }
    if app.snap.flags & HALTED == 0 { vec![] } else { s.wanted_ids() }
}

/// One system with everything on it that depends on how the practice goes.
/// `view` in staff spaces, `clefs`: with brace, clefs and key.
#[allow(clippy::too_many_arguments)]
fn music(ui: &mut Ui, s: &Session, due: &[NoteId], score: &Score, i: usize, o: Pt, scale: f32, view: (f32, f32)) {
    let (sys, song) = (&score.systems[i], &s.song);
    let edge = |bar: u32| match sys.bar_x.iter().find(|b| b.0 == bar) {
        Some(b) => b.1,
        None => if song.bars[bar as usize].tick < sys.tick1 { 0.0 } else { f32::INFINITY },
    };
    let inside = s.region.map_or((0.0, f32::INFINITY), |(a, b)| (edge(a), edge(b)));
    let dim = |x: f32, c: u32| if x < sys.prefix_w || (x >= inside.0 && x < inside.1) { c } else { fade(c, 0.25) };
    let color = |note: NoteId, x: f32| {
        let c = match song.notes.get(note as usize) {
            None => INK,
            Some(n) => {
                let hand = if n.hand == Hand::Left { PAPER_LEFT } else { PAPER_RIGHT };
                // Every note lights at its written time, whoever plays it: both hands light together on the beat.
                // A press only decides what it turns into afterwards.
                match s.practice.marks[note as usize] {
                    Mark::Missed => WRONG,
                    _ if due.contains(&note) => hand,
                    _ if s.pos < s.count_to || s.pos < n.t0 => INK,
                    Mark::Pending => hand, // its time has come; red if it is missed
                    _ if s.pos < n.t1 => hand,
                    _ => mix(hand, PAPER, 0.35), // done: steps back, the notes to come stand out
                }
            }
        };
        dim(x, c)
    };
    let missed = |n: NoteId| s.practice.marks.get(n as usize) == Some(&Mark::Missed);
    ui.g.system(sys, o, scale, view, true, &score.clear_rings(i, missed), &color);

    let g = &*ui.g;
    let p = |x: f32, y: f32| pt(o.x + x * scale, o.y + y * scale);
    let seen = |x: f32| x > view.0 - 1.0 && x < view.1 + 1.0;
    // missed: ringed in red, as a teacher would
    for (h, _) in score.heads.iter().zip(&s.practice.marks).filter(|(h, m)| **m == Mark::Missed && h.system == i as u32 && seen(h.x)) {
        let (x, y, radius) = h.ring();
        g.ring(p(x, y), radius * scale, 0.17 * scale, dim(h.x, WRONG));
    }
    // played instead: a small cross where that key is written, just right of the beat
    for w in &s.practice.wrong {
        let tick = song.sec_to_tick(w.pos.max(0.0));
        let (at, x) = score.locate(tick);
        if at != i || !seen(x) {
            continue;
        }
        let near = song.notes.iter().filter(|n| (n.t0 - w.pos).abs() < 2.0).min_by_key(|n| n.key.abs_diff(w.key));
        let hand = near.map_or(if w.key < 60 { Hand::Left } else { Hand::Right }, |n| n.hand);
        let sig = song.key_sigs[song.key_sigs.partition_point(|k| k.tick as f64 <= tick).max(1) - 1];
        let (c, d) = (p(x + 1.4, score.staff_y(i, tick, w.key, hand, sig)), 0.4 * scale);
        for k in [-1.0, 1.0] {
            g.line(pt(c.x - d, c.y - k * d), pt(c.x + d, c.y + k * d), 0.22 * scale, dim(x, WRONG));
        }
    }
}

/// A click at x in system i: the written note or rest nearest to it.
fn seek_to(app: &mut App, s: &mut Session, score: &Score, i: usize, x: f32) {
    let anchors = &score.systems[i].anchors;
    let Some(a) = anchors[..anchors.len() - 1].iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())) else { return };
    // A recorded performance is not exactly on the beat: start with the first note that is written there.
    let written = s.song.notes.iter().filter(|n| n.tick0.abs_diff(a.0) <= 60).map(|n| n.t0).fold(f64::INFINITY, f64::min);
    let t = if written.is_finite() { written } else { s.song.tick_to_sec(a.0 as f64) };
    s.seek(app, t);
}

/// Beats in the bar counted in.
pub fn beat_count(s: &Session) -> u32 {
    let b = s.song.bars[s.song.bar_at(s.count_to + 1e-6)];
    (if b.den == 8 && b.num.is_multiple_of(3) { b.num / 3 } else { b.num }) as u32
}
/// One bar of count-in as a row of numbers, below a page: nothing may cover the notes to be read first.
pub fn beats(ui: &mut Ui, s: &Session, r: RectF, now: u32) {
    let n = beat_count(s);
    for i in 1..=n {
        let x = r.center().x + (i as f32 - (n + 1) as f32 / 2.0) * 64.0;
        let (size, c) = if i == now { (40.0, TEXT) } else { (24.0, if i < now { FAINT } else { MUTED }) };
        ui.g.text(&i.to_string(), size, i == now, Align::Center, RectF { l: x - 30.0, r: x + 30.0, ..r }, c);
    }
}

const AIR: f32 = 16.0; // strip: at least this much paper above and below the music
const MAX_STRIP: f32 = 11.5; // DIPs per staff space
fn strip_scale(sys: &System, height: f32) -> f32 {
    ((height - 2.0 * AIR) / (sys.bottom - sys.top)).min(MAX_STRIP)
}

/// One endless line of music under a fixed cursor band ("Both").
pub fn strip(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    let mut sheet = std::mem::take(&mut s.sheet);
    sheet.music(&s.song);
    sheet.follow(app.settings.follow);
    if sheet.strip.as_ref().is_none_or(|x| x.made != (app.settings.fingering, s.region, r.h()) || x.fingers != s.fingered) {
        sheet.make_strip(&s.song, app.settings.fingering, &s.fingered, s.region, r.h());
    }
    let Sheet { strip: Some(Strip { score, starts, .. }), at, slide, .. } = &mut sheet else { return };
    ui.g.clip(r);
    ui.g.rect(r, PAPER);
    if let Some(sys) = score.systems.first() {
        let scale = strip_scale(sys, r.h());
        // the staves in the middle, as far as the highest and lowest ink of the whole piece leave room
        let mid = r.t + r.h() / 2.0 - (sys.bass_y + 4.0) / 2.0 * scale;
        let y = ui.g.snap(mid.min(r.b - AIR - sys.bottom * scale).max(r.t + AIR - sys.top * scale));

        let tick = s.song.sec_to_tick(s.pos);
        let x = glide_x(score, 0, tick);
        let calm = s.phase != Phase::Playing || s.pos < s.count_to; // nobody is reading at this moment
        if let Some(before) = *at
            && (before - x).abs() > 3.0
        {
            let far = r.w() / scale;
            *slide = Glide::rest(if calm { (before + slide.at(app.now) - x).clamp(-far, far) } else { 0.0 });
            slide.go(0.0, app.now, 0.4);
        }
        *at = Some(x);
        if !slide.done(app.now) {
            app.animate();
        }
        let o = pt(CURSOR_X - (x + slide.at(app.now)) * scale, y);

        if ui.clicked(r) {
            seek_to(app, s, score, 0, (ui.input.mouse.x - o.x) / scale);
        }
        ui.g.rrect(rect(CURSOR_X - 20.0, r.t + 8.0, 40.0, r.h() - 16.0), 8.0, CURSOR_BAND);
        let left = pt(LEFT_X, y);
        ui.g.staff(sys, left, scale, (0.0, (r.r.min(o.x + sys.width * scale) - left.x) / scale));
        let view = (((r.l - o.x) / scale).max(sys.prefix_w), (r.r - o.x) / scale);
        music(ui, s, &due(app, s), score, 0, o, scale, view);

        // Clefs and key stay; the music disappears softly before them.
        let (_, start) = &starts[starts.partition_point(|k| k.0 as f64 <= tick.max(0.0)).max(1) - 1];
        let end = ui.g.snap(left.x + start.prefix_w * scale);
        ui.g.rect(RectF { r: end, ..r }, PAPER);
        let px = 1.0 / ui.g.scale;
        for i in 0..(16.0 / px) as i32 {
            ui.g.rect(rect(end + i as f32 * px, r.t, px, r.h()), fade(PAPER, 1.0 - i as f32 * px / 16.0));
        }
        ui.g.staff(start, left, scale, (0.0, start.prefix_w + 16.0 / scale));
        ui.g.system(start, left, scale, (0.0, start.prefix_w), false, &[], &|_, _| INK);
    }
    ui.g.unclip();
    s.sheet = sheet;
}

/// Left end of the systems on a page.
fn x0(r: RectF, width: f32) -> f32 {
    r.l + (r.w() - width) / 2.0
}
/// Width and bottom of the corner of the paper the player's status takes (it can be as wide as a practice loop's).
const CORNER: (f32, f32) = (520.0, 52.0);
/// Highest ink of a system right of x (staff spaces), roughly: notes, numbers, stems and beams.
fn corner_top(sys: &System, x: f32) -> f32 {
    let glyphs = sys.glyphs[sys.glyphs.partition_point(|g| g.x < x - 1.0)..].iter().map(|g| match g.sym {
        Sym::Digit | Sym::Finger | Sym::BarNo => g.y - 0.75 * g.size,
        Sym::Sharp | Sym::Natural | Sym::Flat | Sym::DoubleFlat => g.y - 1.8,
        _ => g.y - 0.6,
    });
    let lines = sys.lines.iter().filter(|l| l.x1 >= x).map(|l| l.y0.min(l.y1));
    let beams = sys.beams.iter().filter(|b| b.x1 >= x).map(|b| b.y0.min(b.y1));
    glyphs.chain(lines).chain(beams).fold(0.0, f32::min)
}

/// Wrapped systems ("Score" and sight-reading). `r` is the paper; a piece to read stands still in `area` while `r` changes.
pub fn page(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF, area: RectF) {
    let reading = s.mode == Mode::Reading;
    let mut sheet = std::mem::take(&mut s.sheet);
    sheet.music(&s.song);
    sheet.follow(app.settings.follow);
    let width = (r.w() * 0.92).min(1200.0).floor();
    // a piece to read fits whole; a song at least one system at a time (dynamics and the pedal make systems taller)
    let (fit, room, fingering) = if reading { (area.h(), 0.0, app.settings.fingering) } else { (0.0, area.h(), app.settings.fingering) };
    if sheet.page.as_ref().is_none_or(|p| (p.width, p.fit, p.room, p.fingering, p.region) != (width, fit, room, fingering, s.region) || p.fingers != s.fingered) {
        sheet.make_page(&s.song, width, fit, room, (fingering, &s.fingered), s.region);
        sheet.at = None;
    }
    let Sheet { page: Some(Page { s: scale, score, tops, done, .. }), at, scroll, wheel, .. } = &mut sheet else { return };
    let (scale, n) = (*scale, score.systems.len());
    ui.g.clip(r);
    ui.g.rect(r, PAPER);
    if n > 0 {
        let playing = s.phase == Phase::Playing;
        let now = s.pos.max(s.count_to).clamp(0.0, s.song.len);
        let tick = s.song.sec_to_tick(now);
        let (here, _) = score.locate(tick);
        // The current system stands at the top. Once its last notes are struck there is nothing left to read in it.
        // A loop that fits stays where it is.
        let of_bar = |i: u32| score.locate(s.song.bars[i as usize].tick as f64).0;
        let lines = s.region.map(|(a, b)| (of_bar(a), of_bar(b - 1)));
        let top = match lines {
            Some((a, b)) if (a..=b).contains(&here) && tops[b + 1] - tops[a] - GAP * scale + 2.0 * PAD <= area.h() => a,
            Some((_, b)) if b == here => here,
            _ if playing && here + 1 < n && s.pos > done[here] + 0.05 => here + 1,
            _ => here,
        };
        // Whole systems only, the scroll goes from one to the next; the last screenful ends with the last system.
        let height = tops[n] - GAP * scale + PAD;
        let last = (0..n).find(|&f| height - (tops[f] - PAD) <= area.h()).unwrap_or(n - 1);
        if playing || wheel.0 != top {
            *wheel = (top, 0.0);
        }
        if ui.input.wheel != 0.0 && !playing && ui.hover(r) {
            wheel.1 = (top as f32 + wheel.1 - ui.input.wheel.signum()).clamp(0.0, last as f32) - top as f32;
        }
        let first = ((top as f32 + wheel.1) as usize).min(last);
        // The systems that fit stand in the middle of the paper, clear of the status in the top right corner.
        let shown = (first..n).take_while(|&j| tops[j + 1] - GAP * scale - tops[first] <= area.h() - 2.0 * PAD).last().unwrap_or(first);
        let slack = (area.h() - 2.0 * PAD - (tops[shown + 1] - GAP * scale - tops[first])).max(0.0);
        let sys = &score.systems[first];
        let corner = if reading { 0.0 } else { r.t + CORNER.1 + 16.0 - area.t - PAD - (corner_top(sys, (r.r - CORNER.0 - 16.0 - x0(r, width)) / scale) - sys.top) * scale };
        let target = tops[first] - PAD - (slack / 2.0).max(corner).min(slack);
        // a new page, or the paper grew or shrank while the page stood still: it stands still at its new place
        if at.replace(area.h()).is_none_or(|h| h != area.h() && scroll.done(app.now)) {
            *scroll = Glide::rest(target);
        }
        scroll.go(target, app.now, if wheel.1 != 0.0 { 0.2 } else { 0.6 });
        if !scroll.done(app.now) {
            app.animate();
        }
        let (above, moving) = (scroll.at(app.now), !scroll.done(app.now));
        let x = ui.g.snap(x0(r, width));
        // staff lines keep their distance while they move: whole pixels only
        let y_of = |g: &Gfx, i: usize| g.snap(area.t - above + tops[i] - score.systems[i].top * scale);

        if ui.clicked(r) {
            let y = ui.input.mouse.y - area.t + above;
            seek_to(app, s, score, tops[1..n].partition_point(|t| *t < y), (ui.input.mouse.x - x) / scale);
        }
        let due = due(app, s);
        for (i, sys) in score.systems.iter().enumerate() {
            let o = pt(x, y_of(ui.g, i));
            let (t, b) = (o.y + sys.top * scale, o.y + sys.bottom * scale);
            // the systems that fit whole where the page comes to rest; one leaving upwards slides out
            if b < r.t || t > r.b || !((first..=shown).contains(&i) || (i < first && moving)) {
                continue;
            }
            if i == here && !matches!(s.phase, Phase::Ended { .. }) {
                let bar = s.song.bar_at(now + 1e-6) as u32;
                if let Some(k) = sys.bar_x.iter().position(|b| b.0 == bar) {
                    let to = sys.bar_x.get(k + 1).map_or(sys.width, |b| b.1);
                    ui.g.rrect(RectF { l: x + sys.bar_x[k].1 * scale, t, r: x + to * scale, b }, 8.0, CURRENT_BAR);
                }
                if !reading {
                    let c = x + glide_x(score, i, tick) * scale;
                    ui.g.rrect(rect(c - 11.0, t, 22.0, b - t), 8.0, CURSOR_BAND);
                }
            }
            music(ui, s, &due, score, i, o, scale, (0.0, sys.width));
        }
    }
    ui.g.unclip();
    s.sheet = sheet;
}

//! Dynamics, hairpins and the pedal line of one system, placed as on a printed grand staff: dynamics and hairpins
//! between the staves on one baseline, centred under the note they start on; the pedal as "Ped." and a bracket line
//! below the bass staff, under everything else, with a notch at each change and a hook where the foot comes up.
use super::engrave::Ink;
use super::*;
use crate::pedal;

/// Font size of a dynamic (Times New Roman Bold Italic): its x-height is about one staff space.
pub const DYN: f32 = 2.4;
/// Per letter p, m, f, as a fraction of the font size: advance; the ink's left and right end, the tails of p and f
/// included; and the left and right end of its x-height body, by which a dynamic is centred under its note.
const LETTERS: [(f32, f32, f32, f32, f32); 3] = [(0.500, -0.122, 0.474, 0.02, 0.474), (0.778, 0.010, 0.724, 0.010, 0.724), (0.333, -0.160, 0.507, -0.06, 0.42)];
/// Ink of the letters above and below the baseline, as a fraction of the font size: x-height, f's ascender, p's and f's tail.
const X_HEIGHT: f32 = 0.453;
const ASCENDER: f32 = 0.677;
const TAIL: f32 = 0.216;
/// Font size of the "Ped." sign and its ink (Segoe UI Symbol U+1D1AE), in staff spaces.
pub const PED_EM: f32 = 6.7;
pub const PED_W: f32 = 0.387 * PED_EM;
pub const PED_H: f32 = 0.259 * PED_EM;
/// Thickness of hairpins and of the pedal line, and how wide a hairpin opens.
pub const THIN: f32 = 0.13;
pub const OPEN: f32 = 1.1;
/// A hairpin continued from the system before begins this open (a crescendo), or one continued on the next system
/// ends this open (a diminuendo), so neither reads as a new one.
const AJAR: f32 = 0.35;
/// The pedal's notch at a change (width, height) and the hook where the foot comes up.
pub const NOTCH: (f32, f32) = (1.0, 0.8);
const HOOK: f32 = 0.9;
/// Air between a mark and the notes, numbers, ties and beams around it.
pub const AIR: f32 = 0.5;
/// Between a mark and the staff lines: a long hairpin close to a staff would read as more staff lines.
const STAFF_AIR: f32 = 1.0;
/// Between a dynamic and the hairpin that leaves from it or arrives at it.
const BESIDE: f32 = 0.45;
/// Between a mark and a bar line.
const BAR_AIR: f32 = 0.4;
/// In the strip, marks further apart than this need not share a baseline.
const RUN_GAP: f32 = 6.0;
/// A hairpin over more bars than this is written "cresc." or "dim." with dashes, as printed editions do: a long wedge
/// between the staves reads as more staff lines.
const LONG: usize = 2;
/// Font size of "cresc." and "dim." (Times New Roman Italic, x-height a little under a staff space), and per letter of
/// `WORD_LETTERS` its advance as a fraction of the size; the ink's top for c r e s m, and for d and i.
pub const WORD: f32 = 2.2;
const WORD_ADV: [f32; 8] = [0.444, 0.389, 0.444, 0.389, 0.500, 0.278, 0.722, 0.250];
const WORD_X: f32 = 0.442;
const WORD_UP: f32 = 0.694;
/// The dashes after the word, at the middle of its x-height: length and period.
const DASH: (f32, f32) = (0.7, 2.5);
const CRESC: [u8; 6] = [0, 1, 2, 3, 0, 7];
const DIM: [u8; 4] = [4, 5, 6, 7];

/// Where the music of one system stands, for placing the marks: x of each column, and per staff (0 upper, 1 lower)
/// its ink by column and what is drawn between columns, y from that staff's top line.
pub(super) struct Room<'a> {
    pub tick0: u32,
    pub tick1: u32,
    pub start: f32, // where the music starts: after the clefs and key
    pub width: f32,
    pub last: bool, // the end of the song: the final bar line stands at the right
    pub strip: bool,
    pub xs: &'a [f32],
    pub bars: &'a [f32], // x of the bar lines between the bars
    pub anchors: &'a [(u32, f32)],
    pub ink: [&'a [Ink]; 2],
    pub acc: [&'a [Ink]; 2],
    pub lines: [&'a [Line]; 2],
    pub beams: [&'a [Beam]; 2],
    pub ties: [&'a [Tie]; 2],
}

/// What `place` adds: glyphs and lines with y from the top line of the treble staff, and the distance of the bass staff.
pub(super) struct Marks {
    pub glyphs: Vec<Glyph>,
    pub lines: Vec<Line>,
    pub bass_y: f32,
    pub bottom: f32, // lowest ink of the pedal line, or MIN
}

/// Whether the dynamics and hairpins of `song` are drawn. Written marks always are, as in print; marks read off an
/// imported file only when asked for (`Extras::inferred`, while dynamics are followed).
pub(super) fn dynamics_shown(song: &Song, inferred: bool) -> bool {
    !song.marks_inferred || inferred
}

impl Room<'_> {
    /// x for a musical time: the middle of the heads of the column there, or between columns.
    fn x(&self, tick: u32) -> f32 {
        let a = self.anchors;
        let j = a.partition_point(|p| p.0 <= tick);
        match (j.checked_sub(1).map(|j| a[j]), a.get(j)) {
            (Some(p), Some(q)) => p.1 + (q.1 - p.1) * (tick - p.0) as f32 / (q.0 - p.0) as f32,
            (Some(p), None) => p.1,
            (None, q) => q.map_or(self.start, |q| q.1),
        }
    }
    /// Lowest (`low`) or highest ink of staff `s` between x0 and x1, from its top line; None if there is none.
    fn ink(&self, s: usize, x0: f32, x1: f32, low: bool) -> Option<f32> {
        let pick = |a: Option<f32>, b: f32| Some(a.map_or(b, |a| if low { a.max(b) } else { a.min(b) }));
        let mut out = None;
        for (c, &x) in self.xs.iter().enumerate() {
            let ink = self.ink[s].get(c).filter(|_| x - 0.6 < x1 && x + HEAD_W + 0.4 > x0);
            let acc = self.acc[s].get(c).filter(|_| x - 2.2 < x1 && x > x0);
            for i in ink.into_iter().chain(acc).filter(|i| i.top <= i.bottom) {
                out = pick(out, if low { i.bottom } else { i.top });
            }
        }
        for l in self.lines[s].iter().filter(|l| l.x0.min(l.x1) < x1 && l.x0.max(l.x1) > x0) {
            out = pick(out, if low { l.y0.max(l.y1) + l.w / 2.0 } else { l.y0.min(l.y1) - l.w / 2.0 });
        }
        for b in self.beams[s].iter().filter(|b| b.x0 < x1 && b.x1 > x0) {
            let y = |x: f32| b.y0 + (b.y1 - b.y0) * (x.clamp(b.x0, b.x1) - b.x0) / (b.x1 - b.x0).max(1e-3);
            let (a, z) = (y(x0), y(x1));
            out = pick(out, if low { a.max(z) + BEAM_T } else { a.min(z) });
        }
        for t in self.ties[s].iter().filter(|t| t.x0 < x1 && t.x1 > x0) {
            out = pick(out, if t.up == low { t.y } else if low { t.y + 0.75 } else { t.y - 0.75 });
        }
        out
    }
}

/// One dynamic: its letters (indices into LETTERS), where its origin stands and the x range of its ink.
struct Sign {
    tick: u32,
    letters: Vec<u8>,
    x: f32,
    left: f32,
    right: f32,
    up: f32,   // ink above the baseline
    down: f32, // and below it
}
fn sign(level: Level, tick: u32, centre: f32) -> Sign {
    let letters: Vec<u8> = level.sign().bytes().map(|b| match b { b'p' => 0, b'm' => 1, _ => 2 }).collect();
    let adv: f32 = letters[..letters.len() - 1].iter().map(|&l| LETTERS[l as usize].0).sum();
    let (first, last) = (LETTERS[letters[0] as usize], LETTERS[letters[letters.len() - 1] as usize]);
    let x = centre - (first.3 + adv + last.4) / 2.0 * DYN;
    let up = if letters.contains(&2) { ASCENDER } else { X_HEIGHT } * DYN;
    let down = if letters.iter().any(|&l| l != 1) { TAIL * DYN } else { 0.0 };
    Sign { tick, x, left: x + first.1 * DYN, right: x + (adv + last.2) * DYN, up, down, letters }
}

/// A dynamic set alone, as the falling notes show it: its glyphs with the x-height body centred on x = 0 and the
/// baseline at y = 0, in units of the font size (draw with `Gfx::signs` at the size in DIPs), and its ink left, right,
/// above and below the baseline in the same units.
pub fn lone_dynamic(level: Level) -> (Vec<Glyph>, [f32; 4]) {
    let s = sign(level, 0, 0.0);
    let mut x = s.x;
    let glyphs = s.letters.iter().map(|&l| {
        let g = Glyph { x: x / DYN, y: 0.0, sym: Sym::Dyn, arg: l, flip: false, size: 1.0, note: NO_NOTE };
        x += LETTERS[l as usize].0 * DYN;
        g
    });
    (glyphs.collect(), [s.left / DYN, s.right / DYN, s.up / DYN, s.down / DYN])
}
/// "cresc." or "dim." set alone from x = 0 on the baseline, in units of the font size, with its advance and x-height.
pub fn lone_word(cresc: bool) -> (Vec<Glyph>, f32, f32) {
    let mut x = 0.0;
    let glyphs = if cresc { &CRESC[..] } else { &DIM[..] }.iter().map(|&l| {
        let g = Glyph { x, y: 0.0, sym: Sym::Word, arg: l, flip: false, size: 1.0, note: NO_NOTE };
        x += WORD_ADV[l as usize];
        g
    });
    (glyphs.collect(), x, WORD_X)
}

/// A dynamic or hairpin to set on the baseline: x0, x1, ink above the baseline, ink below it, sign or wedge index.
type Item = (f32, f32, f32, f32, usize);

/// A hairpin's part on this system: x range and opening at each end; or, for a long one, the word and its dashes.
struct Wedge {
    x0: f32,
    x1: f32,
    open0: f32,
    open1: f32,
    long: bool,
    cresc: bool,
    word: bool, // the word stands at the start; a long one continued from the system before goes on with dashes only
}
impl Wedge {
    fn letters(&self) -> &'static [u8] {
        match (self.word, self.cresc) {
            (false, _) => &[],
            (true, true) => &CRESC,
            (true, false) => &DIM,
        }
    }
    fn word_w(&self) -> f32 {
        self.letters().iter().map(|&l| WORD_ADV[l as usize]).sum::<f32>() * WORD
    }
}

/// Places the marks of one system. `bass_y`: the distance of the bass staff the notes alone need.
pub(super) fn place(song: &Song, room: &Room, bass_y: f32, dynamics: bool) -> Marks {
    let mut out = Marks { glyphs: vec![], lines: vec![], bass_y, bottom: f32::MIN };
    let (marks, pins) = if dynamics { (&song.dynamics[..], &song.hairpins[..]) } else { (&[][..], &[][..]) };
    let inside = |t: u32| (room.tick0..room.tick1).contains(&t);
    // a dynamic under the first note of a bar keeps clear of the bar line before it
    let clear = |mut s: Sign| {
        if let Some(&b) = room.bars.iter().find(|&&b| b < s.x + 1.0 && b > s.left - BAR_AIR) {
            let dx = b + BAR_AIR - s.left;
            (s.x, s.left, s.right) = (s.x + dx, s.left + dx, s.right + dx);
        }
        s
    };
    let signs: Vec<Sign> = marks.iter().filter(|m| inside(m.tick)).map(|m| clear(sign(m.level, m.tick, room.x(m.tick)))).collect();
    // the last bar line within `reach` before x, which a hairpin ending there stops short of
    let bar_before = |x: f32, reach: f32| room.bars.iter().rev().find(|&&b| b <= x && b > x - reach).copied();
    let mut wedges = vec![];
    let bar_of = |t: u32| song.bars.partition_point(|b| b.tick <= t);
    for h in pins.iter().filter(|h| h.tick0 < room.tick1 && h.tick1 > room.tick0 && h.tick1 > h.tick0) {
        let before = h.tick0 < room.tick0; // continued from the system before
        let after = h.tick1 > room.tick1; // continued on the next one
        let from = signs.iter().find(|s| s.tick == h.tick0);
        let x0 = if before { (room.x(room.tick0) - 1.6).max(room.start + 0.3) } else { from.map_or(room.x(h.tick0) - HEAD_W / 2.0, |s| s.right + BESIDE) };
        // before the next dynamic, whether it is the one the hairpin arrives at or one inside it
        let next = signs.iter().find(|s| s.tick > h.tick0 && s.tick <= h.tick1);
        let end = if h.tick1 >= room.tick1 { room.width - if room.last { 1.4 } else { 0.6 } } else { room.x(h.tick1) - HEAD_W / 2.0 - 0.4 };
        let end = next.map_or(end, |s| end.min(s.left - BESIDE));
        let x1 = bar_before(end + BAR_AIR, 3.0).map_or(end, |b| end.min(b - BAR_AIR)).max(x0 + 1.5);
        let (open0, open1) = match h.cresc {
            true => (if before { AJAR * OPEN } else { 0.0 }, OPEN),
            false => (OPEN, if after { AJAR * OPEN } else { 0.0 }),
        };
        let long = bar_of(h.tick1 - 1) + 1 - bar_of(h.tick0) > LONG;
        let mut w = Wedge { x0, x1, open0, open1, long, cresc: h.cresc, word: long && !before };
        w.x1 = w.x1.max(w.x0 + w.word_w());
        wedges.push(w);
    }

    // one baseline for every dynamic and hairpin of the system: as near the middle between the staves as the notes
    // above and below allow, and the staves further apart where that is not enough. The strip is one endless system
    // of which a few bars are seen at a time: there each run of marks that follow closely shares a baseline.
    let mid = X_HEIGHT * DYN / 2.0; // from the baseline up to the middle of the letters, where a hairpin's axis runs
    let mut items: Vec<Item> = signs.iter().enumerate().map(|(i, s)| (s.left - 0.15, s.right + 0.15, s.up, s.down, i)).collect();
    for (i, w) in wedges.iter().enumerate() {
        let half = w.open0.max(w.open1) / 2.0 + THIN / 2.0;
        let (up, down) = match (w.long, w.cresc) {
            (false, _) => (mid + half, half - mid),
            _ if !w.word => ((WORD_X * WORD + THIN) / 2.0, 0.0),
            (true, true) => (WORD_X * WORD, 0.012 * WORD),
            (true, false) => (WORD_UP * WORD, 0.012 * WORD),
        };
        items.push((w.x0, w.x1, up, down, signs.len() + i));
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut runs: Vec<Vec<Item>> = vec![];
    for it in items {
        match runs.last_mut() {
            Some(run) if !room.strip || it.0 < run.iter().map(|r| r.1).fold(f32::MIN, f32::max) + RUN_GAP => run.push(it),
            _ => runs.push(vec![it]),
        }
    }
    let low = |&(x0, x1, up, ..): &Item| (room.ink(0, x0, x1, true).unwrap_or(0.0) + AIR).max(4.0 + STAFF_AIR) + up;
    let high = |&(x0, x1, _, down, _): &Item| down + (AIR - room.ink(1, x0, x1, false).unwrap_or(4.0)).max(STAFF_AIR);
    // per run: the highest baseline the notes above allow, and how far above the bass staff it must stay
    let need: Vec<(f32, f32)> = runs.iter().map(|r| (r.iter().map(low).fold(f32::MIN, f32::max), r.iter().map(high).fold(f32::MIN, f32::max))).collect();
    out.bass_y = need.iter().map(|n| n.0 + n.1).fold(bass_y, f32::max);
    for (run, (least, below)) in runs.iter().zip(need) {
        let base = ((4.0 + out.bass_y) / 2.0 + mid).min(out.bass_y - below).max(least);
        for &(.., i) in run {
            if let Some(s) = signs.get(i) {
                let mut x = s.x;
                for &l in &s.letters {
                    out.glyphs.push(Glyph { x, y: base, sym: Sym::Dyn, arg: l, flip: false, size: DYN, note: NO_NOTE });
                    x += LETTERS[l as usize].0 * DYN;
                }
            } else {
                let w = &wedges[i - signs.len()];
                if w.long {
                    let mut x = w.x0;
                    for &l in w.letters() {
                        out.glyphs.push(Glyph { x, y: base, sym: Sym::Word, arg: l, flip: false, size: WORD, note: NO_NOTE });
                        x += WORD_ADV[l as usize] * WORD;
                    }
                    x += if w.word { 0.8 } else { 0.0 };
                    let y = base - WORD_X * WORD / 2.0;
                    while x + DASH.0 <= w.x1 {
                        out.lines.push(Line { x0: x, y0: y, x1: x + DASH.0, y1: y, w: THIN, note: NO_NOTE });
                        x += DASH.1;
                    }
                    continue;
                }
                for side in [-0.5, 0.5] {
                    out.lines.push(Line { x0: w.x0, y0: base - mid + side * w.open0, x1: w.x1, y1: base - mid + side * w.open1, w: THIN, note: NO_NOTE });
                }
            }
        }
    }
    pedal_line(song, room, &mut out);
    out
}

/// The pedal of this system on one line below the bass staff, clear of everything above it.
fn pedal_line(song: &Song, room: &Room, out: &mut Marks) {
    let spans = pedal::spans(&song.pedal, song.len);
    if spans.is_empty() || pedal::flutter(song) {
        return; // a file's continuous half-pedalling would be a forest of notches: played, not drawn
    }
    let tick = |t: f64| song.sec_to_tick(t).round().max(0.0) as u32;
    let changes = pedal::changes(song);
    // passages: (down, up, the ticks of the notches)
    let mut passages: Vec<(u32, u32, Vec<u32>)> = vec![];
    for (i, s) in spans.iter().enumerate() {
        let joined = i > 0 && changes.iter().any(|c| c.up == spans[i - 1].1 && c.down == s.0);
        match passages.last_mut() {
            Some(p) if joined => {
                let c = pedal::Change { up: spans[i - 1].1, down: s.0 };
                let at = pedal::anchor(song, &c).first().map_or(tick(c.up), |&n| song.notes[n as usize].tick0);
                p.2.push(at);
                p.1 = tick(s.1);
            }
            _ => passages.push((tick(s.0), tick(s.1), vec![])),
        }
    }
    // what is drawn: (Ped. at x, or None when continued), line from x0 to x1, notch tips, hook at x1 or open
    struct Part {
        ped: Option<f32>,
        x0: f32,
        x1: f32,
        tips: Vec<f32>,
        hook: bool,
    }
    let mut parts = vec![];
    for (down, up, notches) in passages.iter().filter(|p| p.0 < room.tick1 && p.1 > room.tick0) {
        let ped = (*down >= room.tick0).then(|| room.x(*down) - HEAD_W / 2.0);
        // continued from the system before: from where the music starts, after a time signature too
        let x0 = ped.map_or((room.x(room.tick0) - 2.2).max(room.start), |x| x + PED_W + 0.3);
        let hook = *up <= room.tick1;
        let end = room.width - if room.last { 1.4 } else { 0.5 };
        let x1 = if hook { (room.x(*up) - HEAD_W / 2.0 - 0.2).min(end) } else { room.width };
        let tips: Vec<f32> = notches.iter().filter(|&&t| (room.tick0..room.tick1).contains(&t)).map(|&t| room.x(t)).collect();
        parts.push(Part { ped, x0, x1: x1.max(x0 + 0.5), tips, hook });
    }
    if parts.is_empty() {
        return;
    }
    // one line for the whole system, under the lowest ink above each piece of it
    let below = |x0: f32, x1: f32| out.bass_y + room.ink(1, x0, x1, true).unwrap_or(4.0).max(4.0) + AIR;
    let mut y = f32::MIN;
    for p in &parts {
        y = y.max(below(p.x0, p.x1) + THIN / 2.0);
        if let Some(x) = p.ped {
            y = y.max(below(x - 0.1, x + PED_W + 0.1) + PED_H);
        }
        for &t in &p.tips {
            y = y.max(below(t - NOTCH.0 / 2.0, t + NOTCH.0 / 2.0) + NOTCH.1 + THIN);
        }
        if p.hook {
            y = y.max(below(p.x1 - 0.3, p.x1 + 0.3) + HOOK);
        }
    }
    let mut seg = |x0: f32, y0: f32, x1: f32, y1: f32| out.lines.push(Line { x0, y0, x1, y1, w: THIN, note: NO_NOTE });
    for p in &parts {
        if let Some(x) = p.ped {
            out.glyphs.push(Glyph { x, y: y + THIN / 2.0, sym: Sym::Ped, arg: 0, flip: false, size: 1.0, note: NO_NOTE });
        }
        // strokes that meet run on by half their thickness, so the corners close
        let (half, top, e) = (NOTCH.0 / 2.0, y - NOTCH.1, THIN / 2.0);
        let mut x = p.x0;
        for &t in &p.tips {
            let a = (t - half).max(x);
            if a > x {
                seg(x, y, a + e, y);
            }
            let (dx, dy) = (t - a, NOTCH.1);
            let k = e / dx.hypot(dy);
            seg(a - dx * k, y + dy * k, t + dx * k, top - dy * k);
            let k = e / half.hypot(dy);
            seg(t - half * k, top - dy * k, t + half + half * k, y + dy * k);
            x = t + half;
        }
        if p.x1 > x {
            seg(x - e, y, p.x1 + if p.hook { e } else { 0.0 }, y);
        }
        if p.hook {
            seg(p.x1, y + e, p.x1, y - HOOK);
        }
    }
    out.bottom = y + THIN / 2.0;
}

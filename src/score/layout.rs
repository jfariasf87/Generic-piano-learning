//! Engraved bars -> systems: places columns, then adds what depends on their distance (beams, ties, triplets)
//! and on settings (finger numbers).
use super::engrave::*;
use super::marks::{self, Room};
use super::*;

/// Cheap: run again whenever the width, the bar range or the fingering setting changes.
/// `bars`: first..last bar to lay out (`0..usize::MAX` = all); the first system always gets clefs, key and time signature.
pub fn layout(e: &Engraved, song: &Song, mode: Layout, bars: Range<usize>, fingering: Fingering) -> Score {
    layout_with(e, song, mode, bars, fingering, Extras::default())
}
/// What a screen adds to the music.
#[derive(Clone, Copy)]
pub struct Extras<'a> {
    pub repeat: Option<(u32, u32)>, // repeat signs round bars a..b (indices), with room for them
    pub dip: f32,                   // DIPs per staff space: finger and bar numbers do not shrink below a readable size
    pub inferred: bool,             // also draw dynamics read off an imported file (`Song::marks_inferred`)
    pub fingers: &'a [bool],        // by NoteId: also the finger number of these notes, whatever `fingering` says
}
impl Default for Extras<'_> {
    fn default() -> Self {
        Extras { repeat: None, dip: f32::INFINITY, inferred: false, fingers: &[] }
    }
}
/// Which finger numbers are printed: those of the setting, and the notes a screen asks for besides.
#[derive(Clone, Copy)]
struct Shown<'a> {
    setting: Fingering,
    also: &'a [bool],
}
impl Shown<'_> {
    fn note(&self, song: &Song, id: NoteId) -> bool {
        let n = &song.notes[id as usize];
        (1..=5).contains(&n.finger) && (self.setting == Fingering::All || (self.setting == Fingering::Moves && n.finger_print) || self.also.get(id as usize) == Some(&true))
    }
}
/// The same with what the screen adds.
pub fn layout_with(e: &Engraved, song: &Song, mode: Layout, bars: Range<usize>, fingering: Fingering, extras: Extras) -> Score {
    let Extras { repeat, dip, inferred, fingers } = extras;
    let fingering = Shown { setting: fingering, also: fingers };
    let dynamics = marks::dynamics_shown(song, inferred);
    let (finger, bar_no) = (FINGER.max(FINGER_DIP / dip), BAR_NO.max(BAR_NO_DIP / dip));
    let bars = clamp_range(bars, e.bars.len());
    let rooms: Vec<Vec<f32>> = (0..e.bars.len()).map(|i| if bars.contains(&i) { finger_room(song, &e.bars[i], fingering, finger) } else { vec![] }).collect();
    let mut score = Score { systems: vec![], heads: vec![Head { system: u32::MAX, x: 0.0, y: 0.0, w: HEAD_W }; song.notes.len()] };
    let mut ties: [Vec<TieEnd>; 2] = Default::default(); // open at the end of the previous system
    let mut from = bars.start;
    for (to, stretch) in lines(e, mode, bars.clone(), repeat, &rooms) {
        let place = Place { first: from == bars.start, prefix_w: prefix_width(e.bars[from].key), stretch, mode, fingering, repeat, finger, bar_no, rooms: &rooms, dynamics };
        let index = score.systems.len() as u32;
        let s = system(e, song, from..to, &place, &mut ties, &mut |note, x, y, w| {
            let h = &mut score.heads[note as usize];
            if h.system == u32::MAX {
                *h = Head { system: index, x, y, w };
            }
        });
        score.systems.push(s);
        from = to;
    }
    score
}

/// Breaks the bars into as few systems as possible, then as evenly as possible: as many bars in each, the system with
/// fewer at the end, and as evenly filled. All are spread to the width of the page, the last one if it is more than
/// 60 % full or has as many bars as the others.
/// Returns the end of each system and how much its columns are spread.
fn lines(e: &Engraved, mode: Layout, bars: Range<usize>, repeat: Option<(u32, u32)>, rooms: &[Vec<f32>]) -> Vec<(usize, f32)> {
    let Layout::Page { width } = mode else {
        return if bars.is_empty() { vec![] } else { vec![(bars.end, 1.0)] };
    };
    let n = bars.len();
    let space: Vec<f32> = bars.clone().map(|i| e.bars[i].cols.iter().zip(&rooms[i]).map(|(c, r)| c.advance.max(*r)).sum::<f32>().max(MIN_BAR)).collect();
    // best way to set the first `i` bars: (cost, start of the last system, its spread); `cost(bars, fill, last)` of a system
    let best = |cost: &dyn Fn(usize, f32, bool) -> f32, mean: f32| {
        let mut best = vec![(f32::MAX, 0, 1.0); n + 1];
        best[0].0 = 0.0;
        for from in 0..n {
            let bar = |i: usize| &e.bars[bars.start + i];
            let (mut fixed, mut free) = (prefix_width(bar(from).key), 0.0);
            for to in from + 1..=n {
                let room = repeat_room(bars.start + to - 1, bar(to - 1), to - 1 == from, repeat);
                fixed += lead(bar(to - 1), to - 1 == from, to == 1) + room.0 + room.1;
                free += space[to - 1];
                if to > from + 1 && fixed + free > width {
                    break;
                }
                let (fill, spread) = ((fixed + free) / width, (width - fixed) / free);
                let c = best[from].0 + cost(to - from, fill, to == n);
                if c < best[to].0 {
                    let ragged = to == n && fill < 0.6 && ((to - from) as f32) < mean.ceil();
                    best[to] = (c, from, if ragged { 1.0 } else { spread.clamp(0.6, 2.0) });
                }
            }
        }
        best
    };
    let fewest = best(&|_, _, _| 1.0, 0.0)[n].0;
    let mean = n as f32 / fewest;
    let best = best(&|bars, fill, last| 100.0 + (bars as f32 - mean).powi(2) * if last { 0.9 } else { 1.0 } + 4.0 * (1.0 - fill).max(0.0).powi(2), mean);
    let (mut out, mut to) = (vec![], n);
    while to > 0 {
        out.push((bars.start + to, best[to].2));
        to = best[to].1;
    }
    out.reverse();
    out
}

const MIN_BAR: f32 = 5.0; // without the space after the bar line
const KEY_X: f32 = 4.2;
const KEY_STEP: f32 = 1.1;
const FINGER: f32 = 1.4; // font size
const FINGER_DIP: f32 = 16.0; // the smallest font size of a finger number on the screen
const BAR_NO: f32 = 1.05;
const BAR_NO_DIP: f32 = 11.0;
const CAP: f32 = 0.71; // ink height of a digit of size 1
const TIME: f32 = 2.84; // font size of a time signature: 2 staff spaces high
const FINGER_GAP: f32 = 0.45; // between the notes and the first finger number

/// Least distance from each column of a bar to the next, so that finger numbers side by side do not touch.
fn finger_room(song: &Song, b: &EBar, show: Shown, size: f32) -> Vec<f32> {
    let mut room = vec![0.0; b.cols.len()];
    for st in &b.staff {
        let mut has = vec![false; b.cols.len() + 1];
        for h in st.heads.iter().filter(|h| show.note(song, h.note)) {
            has[h.col] = true;
        }
        for c in 0..b.cols.len() {
            if has[c] && has[c + 1] {
                room[c] = 0.75 * size; // the widest digit and a fifth of it
            }
        }
    }
    room
}
struct Place<'a> {
    first: bool, // first system of the score
    prefix_w: f32,
    stretch: f32,
    mode: Layout,
    fingering: Shown<'a>,
    repeat: Option<(u32, u32)>,
    finger: f32, // font sizes
    bar_no: f32,
    rooms: &'a [Vec<f32>], // per bar of the song: finger_room
    dynamics: bool,        // dynamics and hairpins are drawn
}

fn prefix_width(key: KeySig) -> f32 {
    KEY_X + KEY_STEP * key.sharps.unsigned_abs() as f32 + 0.8
}
fn number_width(v: u32, size: f32) -> f32 {
    v.to_string().bytes().map(|d| BLACK_ADV[(d - b'0') as usize] * size).sum()
}
/// Width of the new key signature at the start of a bar; a change to no sharps or flats shows naturals.
fn key_change(b: &EBar) -> Option<(i8, bool)> {
    b.old_key.map(|old| if b.key.sharps == 0 { (old.sharps, true) } else { (b.key.sharps, false) })
}
fn time_zone(b: &EBar) -> f32 {
    (number_width(b.time.0 as u32, TIME).max(number_width(b.time.1 as u32, TIME)) + 1.0).max(2.6)
}
/// Space between the bar line and the first column: signatures and the accidentals of that column.
fn lead(b: &EBar, system_start: bool, score_start: bool) -> f32 {
    let key = key_change(b).filter(|_| !system_start).map_or(0.0, |(n, _)| KEY_STEP * n.unsigned_abs() as f32 + 0.8);
    let time = if b.new_time || score_start { time_zone(b) } else { 0.0 };
    1.0 + key + time + b.cols.first().map_or(0.0, |c| c.left)
}

/// Repeat sign from its outer edge inwards: thick line, thin line, dots (centres), and the room it takes.
const REPEAT: [f32; 4] = [0.25, 0.88, 1.46, 1.8];
/// Extra room for repeat signs at bar `g` (index in the song): in front of its first column, and before its closing
/// bar line. 1 staff space stays clear of the dots, 1.5 after the thick line of an end repeat.
fn repeat_room(g: usize, b: &EBar, system_start: bool, repeat: Option<(u32, u32)>) -> (f32, f32) {
    let Some((a, z)) = repeat else { return (0.0, 0.0) };
    let g = g as u32;
    let front = if g == a { REPEAT[3] + if signs(b, system_start) { 0.5 } else { 0.0 } } else if g == z && !system_start { 0.58 } else { 0.0 };
    (front, if g + 1 == z { 1.96 } else { 0.0 })
}

/// Clef, key or time signature in front of the bar's notes.
fn signs(b: &EBar, system_start: bool) -> bool {
    system_start || b.new_time || key_change(b).is_some()
}

/// Draws a number with its left end at x, baseline y.
fn number(out: &mut Vec<Glyph>, v: u32, sym: Sym, size: f32, mut x: f32, y: f32) {
    for d in v.to_string().bytes().map(|d| d - b'0') {
        out.push(Glyph { x, y, sym, arg: d, flip: false, size, note: NO_NOTE });
        x += size * match sym {
            Sym::BarNo => 0.539,
            Sym::Digit => BLACK_ADV[d as usize],
            _ => DIGIT_ADV[d as usize],
        };
    }
}
fn signature(out: &mut Vec<Glyph>, (sharps, natural): (i8, bool), x: f32, treble: [bool; 2], bass_y: f32) {
    let (order, sym) = if sharps > 0 { ([8, 5, 9, 6, 3, 7, 4], Sym::Sharp) } else { ([4, 7, 3, 6, 2, 5, 1], Sym::Flat) };
    let sym = if natural { Sym::Natural } else { sym };
    for (i, p) in order.into_iter().take(sharps.unsigned_abs() as usize).enumerate() {
        for (treble, staff_y) in [(treble[0], 0.0), (treble[1], bass_y)] {
            let y = staff_y + pos_y(if treble { p } else { p - 2 });
            out.push(Glyph { x: x + i as f32 * KEY_STEP, y, sym, arg: 0, flip: false, size: 1.0, note: NO_NOTE });
        }
    }
}

/// What is drawn on one staff, y relative to its top line.
#[derive(Default)]
struct Drawn {
    glyphs: Vec<Glyph>,
    lines: Vec<Line>,
    beams: Vec<Beam>,
    ties: Vec<Tie>,
    blocks: Vec<Block>,
    ink: Vec<Ink>,     // per column of the system; numbers are stacked outside it
    acc_ink: Vec<Ink>, // the same for accidentals
}

fn system(e: &Engraved, song: &Song, range: Range<usize>, place: &Place, ties: &mut [Vec<TieEnd>; 2], head: &mut dyn FnMut(NoteId, f32, f32, f32)) -> System {
    let bars = &e.bars[range.clone()];
    let mut sys = System { tick0: bars[0].tick, tick1: bars[bars.len() - 1].end, prefix_w: place.prefix_w, ..Default::default() };
    // columns
    let mut xs: Vec<f32> = vec![];
    let mut starts = vec![]; // per bar: (x, first column)
    let mut x = place.prefix_w;
    let (mut repeat_start, mut repeat_end) = (None, None); // outer edges of the repeat signs
    for (i, b) in bars.iter().enumerate() {
        starts.push((x, xs.len()));
        sys.bar_x.push(((range.start + i) as u32, x));
        let bar_x = x;
        let room = repeat_room(range.start + i, b, i == 0, place.repeat);
        let lead = lead(b, i == 0, i == 0 && place.first);
        if place.repeat.is_some_and(|r| r.0 as usize == range.start + i) {
            // after the signatures, or in place of the bar line
            let after = x + lead - 1.0 - b.cols.first().map_or(0.0, |c| c.left) + 0.5;
            repeat_start = Some(if signs(b, i == 0) { after } else { x - 0.08 });
        }
        x += lead + room.0;
        let x0 = x;
        for (c, room) in b.cols.iter().zip(&place.rooms[range.start + i]) {
            if xs.len() == starts[i].1 && c.tick > b.tick {
                anchor(&mut sys.anchors, b.tick, bar_x + 1.0);
            }
            anchor(&mut sys.anchors, c.tick, x + HEAD_W / 2.0);
            xs.push(x);
            x += (c.advance * place.stretch).max(*room);
        }
        if b.cols.is_empty() {
            anchor(&mut sys.anchors, b.tick, x0);
        }
        x = x.max(x0 + MIN_BAR * place.stretch) + room.1;
        if room.1 > 0.0 {
            repeat_end = Some(i);
        }
    }
    starts.push((x, xs.len()));
    let repeat_end = repeat_end.map(|i| if i + 1 == bars.len() { x } else { starts[i + 1].0 + 0.08 });
    let last = range.end == e.bars.len();
    sys.width = x;
    anchor(&mut sys.anchors, sys.tick1, x);

    let mut staves = [0, 1].map(|s| staff(song, bars, s, &xs, &starts, x, place, &mut ties[s]));

    // distance between the staves: from what is above and below each other
    let mut gap = 5f32;
    for c in 0..xs.len() {
        let near = c.saturating_sub(1)..(c + 2).min(xs.len());
        let low = staves[0].ink[c].bottom.max(staves[0].acc_ink[c].bottom);
        let high = near.map(|c| staves[1].ink[c].top.min(staves[1].acc_ink[c].top)).fold(0.0, f32::min);
        gap = gap.max(low.max(4.0) - 4.0 - high + 1.0);
    }
    // dynamics and hairpins between the staves, which may move them apart, and the pedal below
    let bar_lines: Vec<f32> = starts[1..bars.len()].iter().map(|s| s.0).collect();
    let room = Room {
        tick0: sys.tick0,
        tick1: sys.tick1,
        start: place.prefix_w,
        width: x,
        last,
        strip: place.mode == Layout::Strip,
        xs: &xs,
        bars: &bar_lines,
        anchors: &sys.anchors,
        ink: [&staves[0].ink, &staves[1].ink],
        acc: [&staves[0].acc_ink, &staves[1].acc_ink],
        lines: [&staves[0].lines, &staves[1].lines],
        beams: [&staves[0].beams, &staves[1].beams],
        ties: [&staves[0].ties, &staves[1].ties],
    };
    let marks = marks::place(song, &room, 4.0 + gap.min(16.0), place.dynamics);
    let bass_y = marks.bass_y;
    sys.bass_y = bass_y;

    // bar numbers stay outside the finger numbers
    let mut numbers = vec![];
    for (i, &(x, c)) in starts[..bars.len()].iter().enumerate() {
        if i > 0 && place.mode != Layout::Strip {
            break;
        }
        if range.start + i == 0 {
            continue; // print never numbers the first bar
        }
        let strip = place.mode == Layout::Strip;
        let ink = |c: usize| staves[0].ink.get(c).map_or(0.0, |i| i.top).min(staves[0].acc_ink.get(c).map_or(0.0, |i| i.top));
        let y = if strip { ink(c).min(if c > 0 { ink(c - 1) } else { 0.0 }) - 0.5 } else { -2.0 };
        number(&mut numbers, range.start as u32 + i as u32 + 1, Sym::BarNo, place.bar_no, if strip { x + 0.3 } else { 0.0 }, y.min(if strip { -3.1 } else { 0.0 }));
    }
    sys.glyphs = numbers;

    (sys.top, sys.bottom) = (-2.5, bass_y + 4.0);
    for (s, st) in staves.iter_mut().enumerate() {
        let dy = s as f32 * bass_y;
        for i in st.ink.iter().chain(&st.acc_ink) {
            sys.top = sys.top.min(i.top + dy);
            sys.bottom = sys.bottom.max(i.bottom + dy);
        }
        sys.glyphs.extend(st.glyphs.iter().map(|g| Glyph { y: g.y + dy, ..*g }));
        sys.lines.extend(st.lines.iter().map(|l| Line { y0: l.y0 + dy, y1: l.y1 + dy, ..*l }));
        sys.beams.extend(st.beams.iter().map(|b| Beam { y0: b.y0 + dy, y1: b.y1 + dy, ..*b }));
        sys.ties.extend(st.ties.iter().map(|t| Tie { y: t.y + dy, ..*t }));
        sys.blocks.extend(st.blocks.iter().map(|b| Block { y: b.y + dy, ..*b }));
        for (b, &(_, c0)) in bars.iter().zip(&starts) {
            for h in &b.staff[s].heads {
                head(h.note, xs[c0 + h.col] + h.x, h.y + dy, h.w);
            }
        }
    }
    for g in sys.glyphs.iter().filter(|g| g.sym == Sym::BarNo) {
        sys.top = sys.top.min(g.y - 0.76 * g.size);
    }
    sys.bottom = sys.bottom.max(marks.bottom);
    sys.glyphs.extend(marks.glyphs);
    sys.lines.extend(marks.lines);
    sys.top -= 0.5;
    sys.bottom += 0.5;

    // clefs, signatures, bar lines
    let clef = |treble, staff_y: f32| {
        let (sym, y) = if treble { (Sym::ClefG, 3.0) } else { (Sym::ClefF, 1.0) };
        Glyph { x: 0.6, y: staff_y + y, sym, arg: 0, flip: false, size: 1.0, note: NO_NOTE }
    };
    sys.treble = e.treble;
    sys.octaves = bars.iter().map(|b| (b.tick, [b.staff[0].octave, b.staff[1].octave])).collect();
    sys.prefix = vec![clef(e.treble[0], 0.0), clef(e.treble[1], bass_y)];
    signature(&mut sys.prefix, (bars[0].key.sharps, false), KEY_X, e.treble, bass_y);
    let mut bar_line = |x: f32, w: f32| sys.lines.push(Line { x0: x, y0: 0.0, x1: x, y1: bass_y + 4.0, w, note: NO_NOTE });
    bar_line(0.08, 0.16);
    for (i, (b, &(mut x, _))) in bars.iter().zip(&starts).enumerate() {
        if i > 0 {
            bar_line(x, 0.16);
            if let Some(change) = key_change(b) {
                signature(&mut sys.glyphs, change, x + 0.7, e.treble, bass_y);
                x += KEY_STEP * change.0.unsigned_abs() as f32 + 0.8;
            }
        }
        if b.new_time || (i == 0 && place.first) {
            let mid = x + if i > 0 { 0.4 } else { 0.0 } + time_zone(b) / 2.0;
            for (v, y) in [(b.time.0 as u32, 2.0), (b.time.1 as u32, 4.0)] {
                for y in [y, y + bass_y] {
                    number(&mut sys.glyphs, v, Sym::Digit, TIME, mid - number_width(v, TIME) / 2.0, y);
                }
            }
        }
    }
    for (edge, dir) in repeat_start.map(|z| (z, 1.0)).into_iter().chain(repeat_end.map(|r| (r, -1.0))) {
        bar_line(edge + dir * REPEAT[0], 0.5);
        bar_line(edge + dir * REPEAT[1], 0.16);
        for y in [1.5, 2.5, bass_y + 1.5, bass_y + 2.5] {
            sys.glyphs.push(Glyph { x: edge + dir * REPEAT[2], y, sym: Sym::Dot, arg: 0, flip: false, size: 1.0, note: NO_NOTE });
        }
    }
    let closed = repeat_end == Some(x); // by the end repeat
    if last && !closed {
        bar_line(x - 0.95, 0.16);
        bar_line(x - 0.25, 0.5);
    } else if !closed {
        bar_line(x - 0.08, 0.16);
    }

    sys.prefix.sort_by(|a, b| a.x.total_cmp(&b.x));
    sys.glyphs.sort_by(|a, b| a.x.total_cmp(&b.x));
    sys.lines.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    sys.beams.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    sys.ties.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    sys.blocks.sort_by(|a, b| a.x.total_cmp(&b.x));
    let wide = sys.lines.iter().map(|l| l.x1 - l.x0).chain(sys.beams.iter().map(|b| b.x1 - b.x0)).chain(sys.ties.iter().map(|t| t.x1 - t.x0));
    sys.span = wide.fold(0.0, f32::max);
    sys
}

fn anchor(a: &mut Vec<(u32, f32)>, tick: u32, x: f32) {
    if a.last().is_none_or(|l| l.0 < tick && l.1 < x) {
        a.push((tick, x));
    }
}

#[allow(clippy::too_many_arguments)]
fn staff(song: &Song, bars: &[EBar], s: usize, xs: &[f32], starts: &[(f32, usize)], end: f32, place: &Place, open: &mut Vec<TieEnd>) -> Drawn {
    let mut o = Drawn::default();
    let right = s == 0;
    for t in open.iter_mut() {
        t.x = place.prefix_w - 0.6; // continues from the previous system
    }
    if place.first {
        open.clear();
    }
    for (b, &(bar_x, c0)) in bars.iter().zip(starts) {
        let st = &b.staff[s];
        let at = |c: usize| xs[c0 + c];
        o.ink.extend(&st.ink);
        o.acc_ink.extend(&st.acc_ink);
        o.glyphs.extend(st.glyphs.iter().map(|(c, g)| Glyph { x: at(*c) + g.x, ..*g }));
        o.lines.extend(st.lines.iter().map(|(c, l)| Line { x0: at(*c) + l.x0, x1: at(*c) + l.x1, ..*l }));
        o.blocks.extend(st.blocks.iter().map(|(c, k)| Block { x: at(*c) + k.x, ..*k }));
        if st.empty {
            let next = starts[starts.partition_point(|s| s.0 <= bar_x).min(starts.len() - 1)].0;
            let from = if bar_x == starts[0].0 { bar_x + lead(b, true, place.first) - 1.0 } else { bar_x };
            o.blocks.push(Block { x: (from + next) / 2.0 - 0.6, y: 1.0, w: 1.2, h: 0.5 });
        }
        let mut outs = st.ties_out.iter().map(|t| TieEnd { x: at(t.col) + t.x, ..*t }).peekable();
        for t in &st.ties_in {
            while let Some(o) = outs.next_if(|o| o.col < t.col) {
                open.push(o);
            }
            let to = at(t.col) + t.x;
            // without an open end the tie comes from before the first bar shown
            let (from, up) = open.iter().position(|p| p.note == t.note).map_or((bar_x.min(to - 1.0), t.up), |i| {
                let o = open.swap_remove(i);
                (o.x, o.up || t.up) // stems in different directions: the tie goes above
            });
            o.ties.push(Tie { x0: from.min(to - 0.5), x1: to, y: if up == t.up { t.y } else { t.y - 1.1 }, up });
        }
        open.extend(outs);
        for g in &st.groups {
            beams(&mut o, g, at, c0);
        }
        let bare: Vec<Ink> = st.triplets.iter().map(|t| outline(&o.ink[c0 + t.from..c0 + t.to + 1])).collect();
        fingers(&mut o, song, st, right, at, c0, place.fingering, place.finger);
        for (t, bare) in st.triplets.iter().zip(bare) {
            triplet(&mut o, t, bare, at, c0);
        }
    }
    o.ties.extend(open.iter().map(|t| Tie { x0: t.x.min(end - 1.0), x1: end - 0.2, y: t.y, up: t.up }));
    octave_lines(&mut o, bars, s, xs, starts);
    o
}

fn beams(o: &mut Drawn, g: &Group, at: impl Fn(usize) -> f32, c0: usize) {
    let dir = if g.up { -1.0 } else { 1.0 }; // from the heads to the beam
    let x = |s: &Stem| at(s.col) + s.x;
    let (a, b) = (&g.stems[0], &g.stems[g.stems.len() - 1]);
    let width = (x(b) - x(a)).max(0.5); // a page much too narrow can squeeze stems past each other
    // half the slope of the notes, flat if an inner note stands out
    let hump = g.stems.iter().any(|s| s.tip * dir > a.tip.max(b.tip) * dir && s.tip * dir > a.tip.min(b.tip) * dir);
    let dy = if hump { 0.0 } else { ((b.tip - a.tip) * 0.5).clamp(-1.0, 1.0).clamp(-0.3 * width, 0.3 * width) };
    let line = |s: &Stem| a.tip + dy * (x(s) - x(a)) / width;
    let least = if g.stems.iter().any(|s| s.two) { 3.0 } else { 2.75 };
    let mut push = g.stems.iter().map(|s| (s.near + dir * least - line(s)) * dir).fold(0.0, f32::max);
    if dy == 0.0 {
        push = (((a.tip + dir * push) * dir * 2.0).ceil() / 2.0 - a.tip * dir).max(push); // on a line or between two
    }
    let tip = |s: &Stem| line(s) + dir * push;
    let k = dy / width;
    let mut bar = |x0: f32, x1: f32, inset: f32| {
        let x1 = x1.max(x0 + 0.5);
        let y = |at: f32| a.tip + dir * push + k * (at - x(a)) - dir * inset - if g.up { 0.0 } else { BEAM_T };
        o.beams.push(Beam { x0, y0: y(x0), x1, y1: y(x1) });
    };
    bar(x(a) - 0.06, x(b) + 0.06, 0.0);
    let mut i = 0;
    for run in g.stems.chunk_by(|a, b| a.two == b.two) {
        let (p, q) = (&run[0], &run[run.len() - 1]);
        if p.two && run.len() > 1 {
            bar(x(p) - 0.06, x(q) + 0.06, 0.75);
        } else if p.two && i == 0 {
            bar(x(p) - 0.06, x(p) + 1.0, 0.75);
        } else if p.two {
            bar(x(p) - 1.0, x(p) + 0.06, 0.75);
        }
        i += run.len();
    }
    for s in &g.stems {
        let t = tip(s) - dir * 0.1; // ends inside the beam
        o.lines.push(Line { x0: x(s), y0: s.root.min(t), x1: x(s), y1: s.root.max(t), w: 0.12, note: s.note });
        o.ink[c0 + s.col].add(tip(s), tip(s));
    }
}

#[allow(clippy::too_many_arguments)]
fn fingers(o: &mut Drawn, song: &Song, st: &Staff, above: bool, at: impl Fn(usize) -> f32, c0: usize, show: Shown, size: f32) {
    for chord in st.heads.chunk_by(|a, b| a.col == b.col) {
        let shown = |h: &&StaffHead| show.note(song, h.note);
        let ink = &mut o.ink[c0 + chord[0].col];
        // in pitch order, the number nearest to the staff belongs to the note nearest to it
        let mut v: Vec<&StaffHead> = chord.iter().filter(shown).collect();
        if !above {
            v.reverse();
        }
        let first = o.glyphs.len();
        for (i, h) in v.into_iter().enumerate() {
            let arg = song.notes[h.note as usize].finger;
            let gap = if i == 0 { FINGER_GAP } else { (1.25 / FINGER - CAP) * size }; // one number every 1.25 at the usual size
            let y = if above { ink.top.min(0.0) - gap } else { ink.bottom.max(4.0) + gap + CAP * size };
            o.glyphs.push(Glyph { x: at(h.col) + chord[0].x.max(0.0) + (chord[0].w - DIGIT_ADV[arg as usize] * size) / 2.0, y, sym: Sym::Finger, arg, flip: false, size, note: h.note });
            ink.add(y - CAP * size, y);
        }
        // room for the numbers to move when the notes are ringed (Score::clear_rings), so nothing beyond them touches
        let rings = chord.iter().map(|h| Head { system: 0, x: at(h.col) + h.x, y: h.y, w: h.w }.ring());
        let shift = o.glyphs[first..].iter().map(|g| lift(g, above, rings.clone())).fold(0.0, f32::max);
        if above { ink.top -= shift } else { ink.bottom += shift }
    }
}

/// How far a finger number must move away from the staff (up if `up`) to keep its usual air from these rings.
pub(super) fn lift(g: &Glyph, up: bool, rings: impl Iterator<Item = (f32, f32, f32)>) -> f32 {
    let (x0, x1, top) = (g.x, g.x + DIGIT_ADV[g.arg as usize] * g.size, g.y - CAP * g.size);
    rings
        .filter(|&(x, y, r)| x1 > x - r && x0 < x + r && if up { y > top } else { y < g.y })
        .map(|(_, y, r)| if up { g.y + FINGER_GAP - (y - r) } else { y + r + FINGER_GAP - top })
        .fold(0.0, f32::max)
}

fn outline(v: &[Ink]) -> Ink {
    v.iter().fold(Ink::NONE, |mut a, i| {
        a.add(i.top, i.bottom);
        a
    })
}

/// `bare`: the notes' ink without finger numbers.
fn triplet(o: &mut Drawn, t: &Triplet, bare: Ink, at: impl Fn(usize) -> f32, c0: usize) {
    const SIZE: f32 = 1.5;
    let cols = c0 + t.from..c0 + t.to + 1;
    let (x0, x1) = (at(t.from), at(t.to) + HEAD_W);
    let side = if t.bracket { 0.0 } else if t.up { HEAD_W / 2.0 } else { -HEAD_W / 2.0 }; // a beam starts and ends at the stems
    let mid = (x0 + x1) / 2.0 + side;
    // outside the finger numbers it would touch
    let touched = cols.clone().filter(|c| t.bracket || (at(c - c0) + HEAD_W / 2.0 - mid).abs() < 1.5);
    let ink = touched.fold(bare, |a, c| outline(&[a, o.ink[c]]));
    // y = middle of the number
    let y = if t.up { ink.top.min(0.0) - 0.5 - CAP * SIZE / 2.0 } else { ink.bottom.max(4.0) + 0.5 + CAP * SIZE / 2.0 };
    let w = BLACK_ADV[3] * SIZE;
    o.glyphs.push(Glyph { x: mid - w / 2.0, y: y + CAP * SIZE / 2.0, sym: Sym::Digit, arg: 3, flip: false, size: SIZE, note: NO_NOTE });
    if t.bracket {
        let hook = if t.up { 0.5 } else { -0.5 };
        for (a, b, end) in [(x0, mid - w / 2.0 - 0.25, x0), (mid + w / 2.0 + 0.25, x1, x1)] {
            o.lines.push(Line { x0: a, y0: y, x1: b.max(a), y1: y, w: 0.1, note: NO_NOTE });
            o.lines.push(Line { x0: end, y0: y, x1: end, y1: y + hook, w: 0.1, note: NO_NOTE });
        }
    }
    for i in &mut o.ink[cols] {
        i.add(y - CAP * SIZE / 2.0, y + CAP * SIZE / 2.0);
    }
}

/// "8 - - -" over bars written an octave lower than they sound, under bars written an octave higher.
fn octave_lines(o: &mut Drawn, bars: &[EBar], s: usize, xs: &[f32], starts: &[(f32, usize)]) {
    const SIZE: f32 = 1.6;
    let ids: Vec<usize> = (0..bars.len()).collect();
    for run in ids.chunk_by(|&a, &b| bars[a].staff[s].octave == bars[b].staff[s].octave) {
        let octave = bars[run[0]].staff[s].octave;
        let cols = starts[run[0]].1..starts[run[run.len() - 1] + 1].1;
        if octave == 0 || cols.is_empty() {
            continue;
        }
        let up = octave > 0;
        let ink = outline(&[outline(&o.ink[cols.clone()]), outline(&o.acc_ink[cols.clone()])]);
        let half = CAP * SIZE / 2.0;
        let y = if up { ink.top.min(0.0) - 0.5 - half } else { ink.bottom.max(4.0) + 0.5 + half };
        let (x0, x1) = (xs[cols.start], xs[cols.end - 1] + HEAD_W + 0.2);
        o.glyphs.push(Glyph { x: x0, y: y + half, sym: Sym::Digit, arg: 8, flip: false, size: SIZE, note: NO_NOTE });
        let mut x = x0 + BLACK_ADV[8] * SIZE + 0.35;
        while x < x1 - 0.3 {
            o.lines.push(Line { x0: x, y0: y, x1: (x + 0.8).min(x1), y1: y, w: 0.1, note: NO_NOTE });
            x += 1.4;
        }
        o.lines.push(Line { x0: x1, y0: y, x1, y1: y + if up { 0.8 } else { -0.8 }, w: 0.1, note: NO_NOTE });
        for i in &mut o.ink[cols] {
            i.add(y - half, y + half);
        }
    }
}

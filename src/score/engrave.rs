//! Written values -> engraved bars. Everything that does not depend on where a column ends up is finished here,
//! with x relative to the column and y relative to the top line of the staff.
use super::quant::{Chord, Meter, chords};
use super::*;

/// Quantised, voiced, spelled and engraved bars; independent of the page width. Opaque to other modules.
pub struct Engraved {
    pub(super) treble: [bool; 2], // clef of each staff
    pub(super) bars: Vec<EBar>,
}
pub(super) struct EBar {
    pub tick: u32,
    pub end: u32,
    pub key: KeySig,
    pub old_key: Option<KeySig>, // set where the key changes
    pub time: (u8, u8),
    pub new_time: bool,
    pub cols: Vec<Col>,
    pub staff: [Staff; 2], // upper (right hand), lower (left hand)
}
/// Everything that starts at one moment, on both staves.
pub(super) struct Col {
    pub tick: u32,
    pub left: f32,    // room for accidentals before the column
    pub advance: f32, // to the next column (its accidentals included) or the bar line
}
/// Highest and lowest ink of one column on one staff.
#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub top: f32,
    pub bottom: f32,
}
impl Ink {
    pub const NONE: Ink = Ink { top: f32::MAX, bottom: f32::MIN };
    pub fn add(&mut self, top: f32, bottom: f32) {
        self.top = self.top.min(top);
        self.bottom = self.bottom.max(bottom);
    }
}
#[derive(Default)]
pub(super) struct Staff {
    pub octave: i8, // 1: drawn an octave lower than it sounds (8 above the staff), -1: the reverse
    pub empty: bool,
    pub ink: Vec<Ink>,    // per column: heads, stems, rests
    pub acc_ink: Vec<Ink>, // per column: accidentals
    pub glyphs: Vec<(usize, Glyph)>, // (column, ...)
    pub lines: Vec<(usize, Line)>,
    pub blocks: Vec<(usize, Block)>,
    pub groups: Vec<Group>,
    pub triplets: Vec<Triplet>,
    pub heads: Vec<StaffHead>, // first head of every note, by column and key
    pub ties_in: Vec<TieEnd>,
    pub ties_out: Vec<TieEnd>,
}
pub(super) struct StaffHead {
    pub col: usize,
    pub key: u8,
    pub note: NoteId,
    pub x: f32,
    pub y: f32,
    pub w: f32,
}
#[derive(Clone, Copy)]
pub(super) struct TieEnd {
    pub col: usize,
    pub note: NoteId,
    pub x: f32,
    pub y: f32,
    pub up: bool,
}
/// Notes under one beam.
pub(super) struct Group {
    pub up: bool,
    pub stems: Vec<Stem>,
}
pub(super) struct Stem {
    pub col: usize,
    pub x: f32,
    pub root: f32, // the stem's end at the heads
    pub tip: f32,  // where it would end without a beam
    pub near: f32, // y of the head closest to the beam
    pub two: bool, // sixteenth
    pub note: NoteId,
}
pub(super) struct Triplet {
    pub from: usize, // columns, inclusive
    pub to: usize,
    pub up: bool,
    pub bracket: bool, // not all under one beam
}

/// Space between an accidental and its note.
pub(super) const ACC_GAP: f32 = 0.3;
const STEM: f32 = 3.5;

/// A note, chord or rest inside one bar.
struct Piece {
    at: u32,
    value: u32,
    triplet: bool,
    up: bool,
    two_voices: bool,
    beamed: bool,
    col: usize,
    heads: Vec<HeadAt>, // ascending; empty = rest
}
#[derive(Clone, Copy)]
struct HeadAt {
    key: u8,
    note: NoteId,
    p: i32,
    dn: i32, // 7 * octave + letter
    alter: i8,
    tied_in: bool,
    tied_out: bool,
    dx: f32,
}
impl Piece {
    fn beams(&self) -> u32 {
        match (self.triplet, self.value) {
            _ if self.heads.is_empty() => 0,
            (true, 160) | (false, 240 | 360) => 1,
            (false, 120) => 2,
            _ => 0,
        }
    }
    fn dotted(&self) -> bool {
        matches!(self.value, 360 | 720 | 1440 | 2880)
    }
    fn head(&self) -> (Sym, f32) {
        match self.value {
            1920.. => (Sym::HeadWhole, WHOLE_W),
            960.. => (Sym::HeadVoid, HEAD_W),
            _ => (Sym::HeadBlack, HEAD_W),
        }
    }
    fn bot(&self) -> i32 {
        self.heads[0].p
    }
    fn top(&self) -> i32 {
        self.heads[self.heads.len() - 1].p
    }
    fn stem(&self) -> Stem {
        let (near, far, dir) = if self.up { (self.top(), self.bot(), -1.0) } else { (self.bot(), self.top(), 1.0) };
        let tip = pos_y(near) + dir * STEM;
        Stem {
            col: self.col,
            x: if self.up { HEAD_W - 0.06 } else { 0.06 },
            root: pos_y(far) + dir * 0.17,
            tip: if self.up { tip.min(2.0) } else { tip.max(2.0) },
            near: pos_y(near),
            two: self.beams() == 2,
            note: self.heads[0].note,
        }
    }
}

/// Once per song (a few milliseconds).
pub fn engrave(song: &Song) -> Engraved {
    if song.bars.len() < 2 {
        return Engraved { treble: [true, false], bars: vec![] };
    }
    let n = song.bars.len() - 1;
    let key_at = |tick: u32| song.key_sigs[song.key_sigs.partition_point(|k| k.tick <= tick).max(1) - 1];
    let mut bars: Vec<EBar> = (0..n)
        .map(|i| {
            let (b, key) = (song.bars[i], key_at(song.bars[i].tick));
            let prev = i.checked_sub(1).map(|i| song.bars[i]);
            let old_key = prev.map(|p| key_at(p.tick)).filter(|k| k.sharps != key.sharps);
            let new_time = prev.is_none_or(|p| (p.num, p.den) != (b.num, b.den));
            EBar { tick: b.tick, end: song.bars[i + 1].tick, key, old_key, time: (b.num, b.den), new_time, cols: vec![], staff: Default::default() }
        })
        .collect();
    let treble = [Hand::Right, Hand::Left].map(|hand| treble_clef(song, hand, &key_at));
    let mut pieces: [Vec<Vec<Piece>>; 2] = [(Hand::Right, treble[0]), (Hand::Left, treble[1])].map(|(hand, treble)| {
        let (chords, triplets) = chords(song, hand);
        let mut p = cut_at_bars(song, &chords, &triplets);
        for (pieces, bar) in p.iter_mut().zip(&bars) {
            spell_bar(pieces, treble, bar.key);
        }
        p
    });
    for (s, p) in pieces.iter_mut().enumerate() {
        for (i, o) in octave_signs(p).into_iter().enumerate() {
            bars[i].staff[s].octave = o;
            for h in p[i].iter_mut().flat_map(|p| &mut p.heads) {
                h.p -= 7 * o as i32;
            }
        }
    }
    let [right, left] = pieces;
    for ((bar, r), l) in bars.iter_mut().zip(right).zip(left) {
        engrave_bar(bar, [r, l]);
    }
    Engraved { treble, bars }
}

/// Treble clef for the right hand and bass clef for the left, unless the other one saves at least
/// half a ledger line per note: then the hand lies mostly on the other side of middle C.
fn treble_clef(song: &Song, hand: Hand, key_at: &dyn Fn(u32) -> KeySig) -> bool {
    let (mut notes, mut saved) = (0, 0); // `saved`: ledger lines by using a treble instead of a bass clef
    for n in song.notes.iter().filter(|n| n.hand == hand) {
        let (step, _, octave) = spell(n.key, key_at(n.tick0));
        let ledgers = |treble| {
            let p = staff_pos(step, octave, treble);
            (-p / 2).max((p - 8) / 2).max(0)
        };
        notes += 1;
        saved += ledgers(false) - ledgers(true);
    }
    if hand == Hand::Right { 2 * saved >= -notes } else { 2 * saved > notes }
}

/// Every bar's pieces of one hand, voice by voice, with rests; empty for a bar without notes.
fn cut_at_bars(song: &Song, chords: &[Chord], triplets: &[u32]) -> Vec<Vec<Piece>> {
    let n = song.bars.len() - 1;
    let mut parts: Vec<Vec<(&Chord, u32, u32)>> = (0..n).map(|_| vec![]).collect(); // (chord, from, to), ticks in the bar
    for c in chords {
        let first = (song.bars.partition_point(|b| b.tick <= c.on).max(1) - 1).min(n - 1);
        for i in first..n {
            let (a, b) = (song.bars[i].tick, song.bars[i + 1].tick);
            if a >= c.off {
                break;
            }
            if b > a && c.on < b {
                parts[i].push((c, c.on.max(a) - a, c.off.min(b) - a));
            }
        }
    }
    parts.iter().enumerate().map(|(i, v)| bar_pieces(&song.bars[i], song.bars[i + 1].tick, v, triplets)).collect()
}

fn bar_pieces(bar: &Bar, end: u32, parts: &[(&Chord, u32, u32)], triplets: &[u32]) -> Vec<Piece> {
    let len = end.saturating_sub(bar.tick);
    let meter = Meter::new(bar, len);
    let mean = |v: usize| {
        let keys = || parts.iter().filter(|p| p.0.voice == v).flat_map(|p| p.0.notes.iter().map(|n| n.0 as f32));
        keys().sum::<f32>() / keys().count() as f32 // NaN: this voice is silent
    };
    let (m0, m1) = (mean(0), mean(1));
    let two_voices = !m0.is_nan() && !m1.is_nan();
    let upper = if m0.is_nan() || m1 > m0 { 1 } else { 0 };
    let range = triplets.partition_point(|&t| t < bar.tick)..triplets.partition_point(|&t| t < end);
    let cells: Vec<u32> = triplets[range].iter().map(|t| t - bar.tick).collect();
    let mut out = vec![];
    for voice in [upper, 1 - upper] {
        let up = two_voices && voice == upper;
        let mut add = |from: u32, to: u32, chord: Option<&Chord>| {
            for (at, value, triplet) in split(&meter, from, to, &cells, chord.is_none()) {
                let heads = chord.map_or(vec![], |c| {
                    let (t0, t1) = (bar.tick + at, bar.tick + at + value);
                    let h = |&(key, note): &(u8, NoteId)| HeadAt { key, note, p: 0, dn: 0, alter: 0, tied_in: t0 > c.on, tied_out: t1 < c.off, dx: 0.0 };
                    c.notes.iter().map(h).collect()
                });
                out.push(Piece { at, value, triplet, up, two_voices, beamed: false, col: 0, heads });
            }
        };
        let mut pos = 0;
        let rests = voice == upper; // the lower of two voices is written without rests
        for &(c, a, b) in parts.iter().filter(|p| p.0.voice == voice) {
            if rests && a > pos {
                add(pos, a, None);
            }
            add(a, b, Some(c));
            pos = b;
        }
        if rests && pos > 0 && pos < len {
            add(pos, len, None);
        }
    }
    out
}

/// `[a, b)` as (start, value, part of a triplet).
fn split(meter: &Meter, a: u32, b: u32, triplets: &[u32], rest: bool) -> Vec<(u32, u32, bool)> {
    let (mut out, mut plain, mut pos) = (vec![], vec![], a);
    let mut emit = |a, b, out: &mut Vec<_>| {
        meter.emit(a, b, rest, &mut plain);
        out.extend(plain.drain(..).map(|(at, v)| (at, v, false)));
    };
    for &c in triplets {
        if c >= b || c + 480 <= pos || (pos <= c && b >= c + 480) {
            continue; // beside the triplet, or as long as the whole of it
        }
        if pos < c {
            emit(pos, c, &mut out);
            pos = c;
        }
        let to = b.min(c + 480);
        out.push((pos, if to - pos <= 160 { 160 } else { 320 }, true));
        pos = to;
    }
    if pos < b {
        emit(pos, b, &mut out);
    }
    out
}

fn spell_bar(pieces: &mut [Piece], treble: bool, sig: KeySig) {
    for p in pieces {
        for h in &mut p.heads {
            let (step, alter, octave) = spell(h.key, sig);
            (h.dn, h.alter, h.p) = (7 * octave as i32 + step as i32, alter, staff_pos(step, octave, treble));
        }
        p.heads.sort_by_key(|h| (h.p, h.key));
    }
}

/// Bars far above or below the staff move by an octave, together with neighbours that are outside it too.
fn octave_signs(bars: &[Vec<Piece>]) -> Vec<i8> {
    let range = |b: &Vec<Piece>| {
        let p = || b.iter().flat_map(|p| p.heads.iter().map(|h| h.p));
        Some((p().min()?, p().max()?))
    };
    let (strong, weak): (Vec<i8>, Vec<Option<i8>>) = bars
        .iter()
        .map(|b| match range(b) {
            None => (0, None),
            Some((lo, hi)) => (
                (lo >= 11 && hi >= 15) as i8 - (hi <= -3 && lo <= -9) as i8, // print has four ledger lines below the bass staff
                Some((lo >= 9) as i8 - (hi <= -1) as i8),
            ),
        })
        .unzip();
    let mut out = vec![0; bars.len()];
    for i in 0..bars.len() {
        if strong[i] != 0 && out[i] == 0 {
            let joins = |j: &usize| weak[*j].is_none_or(|w| w == strong[i]);
            let from = (0..=i).rev().take_while(|j| joins(j) && out[*j] == 0).filter(|&j| weak[j].is_some()).last().unwrap_or(i);
            let to = (i..bars.len()).take_while(joins).filter(|&j| weak[j].is_some()).last().unwrap_or(i);
            out[from..=to].fill(strong[i]);
        }
    }
    out
}

fn engrave_bar(bar: &mut EBar, mut pieces: [Vec<Piece>; 2]) {
    let mut ticks: Vec<u32> = pieces.iter().flatten().map(|p| p.at).collect();
    ticks.sort_unstable();
    ticks.dedup();
    let n = ticks.len();
    let mut room: Vec<[(f32, f32); 2]> = vec![[(0.0, 0.0); 2]; n]; // (left, right) of the column's x, per staff
    for (s, pieces) in pieces.iter_mut().enumerate() {
        for p in pieces.iter_mut() {
            p.col = ticks.partition_point(|&t| t < p.at);
        }
        let groups = beam(pieces, bar.time);
        let staff = &mut bar.staff[s];
        staff.empty = pieces.is_empty();
        staff.ink = vec![Ink::NONE; n];
        staff.acc_ink = vec![Ink::NONE; n];
        let accidentals = accidentals(pieces, bar.key);
        let mut by_col: Vec<Vec<usize>> = vec![vec![]; n];
        for (i, p) in pieces.iter().enumerate() {
            by_col[p.col].push(i);
        }
        let mut shift = vec![0.0; pieces.len()];
        for (c, ids) in by_col.iter().enumerate() {
            room[c][s] = draw_column(staff, c, ids, pieces, &mut shift, &accidentals);
        }
        for g in groups {
            let stems = g.iter().map(|&i| Stem { x: pieces[i].stem().x + shift[i], ..pieces[i].stem() }).collect();
            staff.groups.push(Group { up: pieces[g[0]].up, stems });
        }
        triplet_marks(staff, pieces);
        staff.heads.sort_by_key(|h| (h.col, h.key));
    }
    for c in 0..n {
        let until = ticks.get(c + 1).copied().unwrap_or(bar.end - bar.tick).saturating_sub(ticks[c]).max(1);
        let ideal = (2.22 + 1.3 * (until as f32 / 120.0).log2()).max(2.2);
        let advance = (0..2).map(|s| room[c][s].1 + if c + 1 < n { 0.4 + room[c + 1][s].0 } else { 0.7 }).fold(ideal, f32::max);
        bar.cols.push(Col { tick: bar.tick + ticks[c], left: room[c][0].0.max(room[c][1].0), advance });
    }
}

/// Finds the beamed groups and gives every chord of a one-voice bar its stem direction.
fn beam(pieces: &mut [Piece], (num, den): (u8, u8)) -> Vec<Vec<usize>> {
    let voice_eighths = |from: u32, to: u32, up: bool| {
        let v = || pieces.iter().filter(|p| p.up == up && p.at < to && p.at + p.value > from);
        v().all(|p| p.value == 240 && !p.triplet && !p.heads.is_empty()) && v().count() as u32 * 240 == to - from
    };
    // plain eighths are beamed by the half bar in 4/4 and 2/4 and through the whole bar in 3/4, everything else by the beat
    let wide = match (num, den) {
        (4 | 2, 4) => 960,
        (3, 4) => 1440,
        _ => 480,
    };
    let cell = |p: &Piece| match (num, den) {
        (n, 8) if n % 3 == 0 => p.at / 720,
        (n, 8) if n > 3 && n % 2 == 1 => (p.at / 480).min(n as u32 / 2 - 1), // 2 + 3, 2 + 2 + 3
        _ => {
            let from = p.at / wide * wide;
            if wide > 480 && voice_eighths(from, from + wide, p.up) { 1000 + from } else { p.at / 480 }
        }
    };
    let cells: Vec<u32> = pieces.iter().map(cell).collect();
    let together = |a: usize, b: usize, p: &[Piece]| {
        p[a].beams() > 0 && p[b].beams() > 0 && cells[a] == cells[b] && p[a].up == p[b].up && p[a].triplet == p[b].triplet && p[a].at + p[a].value == p[b].at
    };
    let ids: Vec<usize> = (0..pieces.len()).collect();
    let mut groups: Vec<Vec<usize>> = ids.chunk_by(|&a, &b| together(a, b, pieces)).map(<[_]>::to_vec).collect();
    for g in &groups {
        if pieces[g[0]].heads.is_empty() {
            continue;
        }
        let top = g.iter().map(|&i| pieces[i].top()).max().unwrap_or(4);
        let bot = g.iter().map(|&i| pieces[i].bot()).min().unwrap_or(4);
        for &i in g {
            if !pieces[i].two_voices {
                pieces[i].up = top - 4 < 4 - bot;
            }
            pieces[i].beamed = g.len() > 1;
        }
    }
    groups.retain(|g| g.len() > 1);
    groups
}

/// The accidental in front of every head, in the order of `pieces` and their heads.
fn accidentals(pieces: &[Piece], sig: KeySig) -> Vec<Vec<Option<Sym>>> {
    const LOW: i32 = 14; // letters below C0 that can still occur
    let mut state: [i8; 100] = std::array::from_fn(|i| signature(i % 7, sig.sharps));
    let mut out: Vec<Vec<Option<Sym>>> = pieces.iter().map(|p| vec![None; p.heads.len()]).collect();
    let mut order: Vec<(u32, i32, usize, usize)> = pieces.iter().enumerate().flat_map(|(i, p)| p.heads.iter().enumerate().map(move |(j, h)| (p.at, h.dn, i, j))).collect();
    order.sort_unstable();
    for same in order.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        for &(_, dn, i, j) in same {
            let h = &pieces[i].heads[j];
            let state = &mut state[(dn + LOW).clamp(0, 99) as usize];
            // two notes on one line (F and F sharp together) both say which they are
            if !h.tied_in && (h.alter != *state || same.len() > 1) {
                *state = h.alter;
                out[i][j] = Some([Sym::DoubleFlat, Sym::Flat, Sym::Natural, Sym::Sharp, Sym::DoubleSharp][(h.alter + 2).clamp(0, 4) as usize]);
            }
        }
    }
    out
}
/// What the key signature does to a letter (0 = C).
fn signature(step: usize, sharps: i8) -> i8 {
    let order = [1, 3, 5, 0, 2, 4, 6][step]; // place of F C G D A E B among the sharps
    (order < sharps) as i8 - (6 - order < -sharps) as i8
}

/// Emits all that stands in one column of one staff; returns the room it needs left and right of the column's x.
fn draw_column(out: &mut Staff, col: usize, ids: &[usize], pieces: &mut [Piece], shift: &mut [f32], accidentals: &[Vec<Option<Sym>>]) -> (f32, f32) {
    let g = |x: f32, y: f32, sym: Sym, note: NoteId| (col, Glyph { x, y, sym, arg: 0, flip: false, size: 1.0, note });
    let (mut left, mut right) = (0f32, 0f32);

    // heads a step apart stand on both sides of the stem
    for &i in ids {
        let w = pieces[i].head().1 - 0.12;
        let up = pieces[i].up;
        let h = &mut pieces[i].heads;
        let mut free = None; // position of the previous head that kept its place
        for k in 0..h.len() {
            let k = if up { k } else { h.len() - 1 - k };
            if free.is_some_and(|f: i32| (h[k].p - f).abs() <= 1) {
                h[k].dx = if up { w } else { -w };
                free = None;
            } else {
                free = Some(h[k].p);
            }
        }
    }
    let chord = |up: bool| ids.iter().copied().find(|&i| pieces[i].two_voices && pieces[i].up == up && !pieces[i].heads.is_empty());
    if let (Some(u), Some(d)) = (chord(true), chord(false)) {
        let gap = pieces[u].heads.iter().flat_map(|a| pieces[d].heads.iter().map(move |b| a.p - b.p)).min_by_key(|g| g.abs()).unwrap_or(9);
        if gap.abs() <= 1 || pieces[u].bot() < pieces[d].top() {
            let wide = pieces[u].heads.iter().map(|h| h.dx).fold(0.0, f32::max) + pieces[u].head().1;
            let back = pieces[d].heads.iter().map(|h| h.dx).fold(0.0, f32::min);
            shift[d] = wide - back + if pieces[u].bot() > pieces[d].top() { -0.12 } else { 0.3 };
            for h in &mut pieces[d].heads {
                h.dx += shift[d];
            }
        }
    }
    let heads = || ids.iter().flat_map(|&i| pieces[i].heads.iter().map(move |h| (i, h)));
    let first = heads().map(|(_, h)| h.dx).fold(0.0, f32::min);
    let edge = heads().map(|(i, h)| h.dx + pieces[i].head().1).fold(0.0, f32::max);
    left = left.max(-first);
    right = right.max(edge);

    // accidentals: top to bottom, each as close to the notes as the ones above it allow
    let mut acc: Vec<(i32, Sym, NoteId)> = ids.iter().flat_map(|&i| pieces[i].heads.iter().zip(&accidentals[i]).filter_map(|(h, a)| Some((h.p, (*a)?, h.note)))).collect();
    acc.sort_by_key(|a| std::cmp::Reverse(a.0));
    let ledger = if acc.is_empty() { 0.3 } else { 0.15 }; // shorter, so that it does not run into the accidental
    let mut stacks: Vec<i32> = vec![]; // lowest accidental in each
    for (p, sym, note) in acc {
        let s = stacks.iter().position(|&low| low - p >= 6).unwrap_or(stacks.len());
        stacks.resize(stacks.len().max(s + 1), p);
        stacks[s] = p;
        let x = first - ACC_GAP - 1.6 * s as f32 - width(sym);
        out.glyphs.push(g(x, pos_y(p), sym, note));
        out.acc_ink[col].add(pos_y(p) - 1.5, pos_y(p) + 1.5);
        left = left.max(-x);
    }

    for &i in ids {
        let p = &pieces[i];
        if p.heads.is_empty() {
            let above = heads().map(|(_, h)| pos_y(h.p) - 0.5).fold(f32::MAX, f32::min);
            right = right.max(rest(out, col, p, above));
            continue;
        }
        let ink = &mut out.ink[col];
        ink.add(pos_y(p.top()) - 0.5, pos_y(p.bot()) + 0.5);
        let (sym, w) = p.head();
        // a flag hangs where the dot would be
        let dot_x = edge + if p.up && !p.beamed && p.beams() > 0 { 0.75 } else { 0.45 };
        for (k, h) in p.heads.iter().enumerate() {
            let y = pos_y(h.p);
            out.glyphs.push(g(h.dx, y, sym, h.note));
            // single notes: ties curve away from the stem; chords: outwards; two voices: away from each other
            let up = if p.two_voices || 2 * k + 1 == p.heads.len() { p.up == p.two_voices } else { 2 * k + 1 > p.heads.len() };
            let end = |x| TieEnd { col, note: h.note, x, y: y + if up { -0.55 } else { 0.55 }, up };
            if h.tied_in {
                out.ties_in.push(end(h.dx - 0.1));
            } else {
                out.heads.push(StaffHead { col, key: h.key, note: h.note, x: h.dx, y, w });
            }
            if h.tied_out {
                out.ties_out.push(end(if p.dotted() { dot_x + 0.35 } else { h.dx + w + 0.1 }));
            }
        }
        if p.dotted() {
            let mut dots: Vec<i32> = vec![];
            for h in p.heads.iter().rev() {
                let line = h.p % 2 == 0;
                let mut at = if !line { h.p } else if p.up || !p.two_voices { h.p + 1 } else { h.p - 1 };
                if dots.contains(&at) {
                    at = h.p - if line { 1 } else { 2 };
                }
                if !dots.contains(&at) {
                    dots.push(at);
                    out.glyphs.push(g(dot_x, pos_y(at), Sym::Dot, h.note));
                }
            }
            right = right.max(dot_x + 0.35);
        }
        // ledger lines, only as wide as the heads that need them
        let lows = (p.bot() + 1).div_euclid(2) * 2..=-2;
        let highs = 10..=p.top().div_euclid(2) * 2;
        for l in lows.chain(highs).filter(|l| l % 2 == 0) {
            let dx = || p.heads.iter().filter(|h| if l < 0 { h.p <= l } else { h.p >= l }).map(|h| h.dx);
            let (x0, x1) = (dx().fold(f32::MAX, f32::min) - ledger, dx().fold(f32::MIN, f32::max) + w + 0.3);
            out.lines.push((col, Line { x0, y0: pos_y(l), x1, y1: pos_y(l), w: 0.14, note: NO_NOTE }));
            left = left.max(-x0);
            right = right.max(x1 - 0.1);
        }
        if p.value < 1920 {
            let s = p.stem();
            let x = s.x + shift[i];
            if !p.beamed {
                ink.add(s.tip, s.tip);
                out.lines.push((col, Line { x0: x, y0: s.root.min(s.tip), x1: x, y1: s.root.max(s.tip), w: 0.12, note: s.note }));
                if p.beams() > 0 {
                    let sym = if p.beams() == 2 { Sym::Flag16 } else { Sym::Flag8 };
                    out.glyphs.push((col, Glyph { flip: !p.up, ..g(x, s.tip, sym, p.heads[0].note).1 }));
                    right = right.max(x + 0.85);
                }
            }
        }
    }
    (left, right)
}

/// `above`: highest head of the other voice in the column, which the rest must clear. Returns the rest's width.
fn rest(out: &mut Staff, col: usize, p: &Piece, above: f32) -> f32 {
    let (sym, w, up, down) = match (p.value, p.triplet) {
        (120, _) => (Some(Sym::Rest16), 1.63, 0.9, 1.75),
        (160 | 240, _) => (Some(Sym::Rest8), 1.26, 0.9, 0.9),
        (320 | 480 | 720, _) => (Some(Sym::Rest4), 1.11, 1.55, 1.55),
        (960, _) => (None, 1.2, 0.5, 0.1),
        _ => (None, 1.2, 1.0, 0.0),
    };
    let y = if p.two_voices { (above - 0.3 - down).floor().min(0.0) } else { 2.0 };
    out.ink[col].add(y - up, y + down);
    match sym {
        Some(sym) => out.glyphs.push((col, Glyph { x: 0.0, y, sym, arg: 0, flip: false, size: 1.0, note: NO_NOTE })),
        None => {
            out.blocks.push((col, Block { x: 0.0, y: y - up, w, h: 0.5 }));
            if y < 0.0 {
                out.lines.push((col, Line { x0: -0.3, y0: y, x1: w + 0.3, y1: y, w: 0.14, note: NO_NOTE }));
            }
        }
    }
    if p.value == 720 {
        out.glyphs.push((col, Glyph { x: w + 0.45, y: y - 0.5, sym: Sym::Dot, arg: 0, flip: false, size: 1.0, note: NO_NOTE }));
        return w + 0.8;
    }
    w
}

fn triplet_marks(staff: &mut Staff, pieces: &[Piece]) {
    let ids: Vec<&Piece> = pieces.iter().filter(|p| p.triplet).collect();
    for t in ids.chunk_by(|a, b| a.at / 480 == b.at / 480 && a.at < b.at) {
        let notes = || t.iter().filter(|p| !p.heads.is_empty());
        let ups = notes().filter(|p| p.up).count();
        staff.triplets.push(Triplet {
            from: t[0].col,
            to: t[t.len() - 1].col,
            up: 2 * ups >= notes().count(),
            bracket: t.len() < 3 || !t.iter().all(|p| p.beamed),
        });
    }
}

/// Ink width of an accidental.
pub(super) fn width(sym: Sym) -> f32 {
    match sym {
        Sym::Sharp => 1.54,
        Sym::Natural => 0.91,
        Sym::Flat => 1.04,
        Sym::DoubleFlat => 1.91,
        _ => 1.0,
    }
}

//! Notes -> engraved grand staff as a flat display list. Pure logic: no drawing, no FFI.
//! Unit: 1.0 = distance between two staff lines. y grows downwards. Per system the origin is the
//! left end of the TOP line of the treble staff.
use crate::model::*;
use std::ops::Range;

mod engrave;
mod layout;
mod marks;
mod quant;
#[cfg(test)]
mod tests;

pub use engrave::{Engraved, engrave};
pub use layout::{Extras, layout, layout_with};
pub use marks::{PED_EM, PED_W, lone_dynamic, lone_word};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sym {
    HeadBlack,
    HeadVoid,
    HeadWhole,
    Flag8,
    Flag16,
    ClefG,
    ClefF,
    Sharp,
    Natural,
    Flat,
    DoubleSharp,
    DoubleFlat,
    Rest4,
    Rest8,
    Rest16,
    Dot,
    Ped,    // the pedal sign "Ped." of Segoe UI Symbol; (x, y) = left and lower end of its ink, which sits on the pedal line
    Digit,  // `arg` = 0..=9, Segoe UI Black: time signature, tuplet 3, octave 8; `size` = font size in staff spaces
    Finger, // `arg` = 1..=5, Bahnschrift regular; `note` is set
    BarNo,  // `arg` = 0..=9, Segoe UI italic, grey
    Dyn,    // `arg` = 0, 1, 2 for the letters p, m, f of a dynamic, Times New Roman Bold Italic; (x, y) = origin on the baseline
    Word,   // `arg` = index into `WORD_LETTERS` ("cresc.", "dim."), Times New Roman Italic; (x, y) = origin on the baseline
}
/// The letters of the words "cresc." and "dim.", in the order of `Sym::Word`'s `arg`.
pub const WORD_LETTERS: [char; 8] = ['c', 'r', 'e', 's', 'd', 'i', 'm', '.'];
/// Advance of each Bahnschrift digit as a fraction of the font size (ink height 0.71). Segoe UI italic digits: 0.539 each.
pub const DIGIT_ADV: [f32; 10] = [0.552, 0.333, 0.517, 0.529, 0.569, 0.544, 0.513, 0.503, 0.562, 0.513];
/// The same for Segoe UI Black (ink height 0.70).
pub const BLACK_ADV: [f32; 10] = [0.599, 0.483, 0.599, 0.599, 0.621, 0.599, 0.599, 0.599, 0.599, 0.599];
/// (x, y) is the symbol's reference point, see the placement table in the architecture document.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub x: f32,
    pub y: f32,
    pub sym: Sym,
    pub arg: u8,
    pub flip: bool,   // Flag8 / Flag16 on a down stem: mirrored top to bottom
    pub size: f32,    // 1.0 for music symbols; Digit, Finger, BarNo: font size in staff spaces
    pub note: NoteId, // the song note this belongs to (heads, their accidentals and dots), else NO_NOTE
}
/// Straight stroke with flat ends: stems, ledger lines, bar lines.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub w: f32,
    pub note: NoteId, // stems: a note of their chord; else NO_NOTE
}
/// Beam: its upper edge runs from (x0, y0) to (x1, y1); thickness BEAM_T downwards; both ends vertical.
#[derive(Clone, Copy, Debug)]
pub struct Beam {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}
/// Tie from (x0, y) to (x1, y), bulging TIE_H up or down.
#[derive(Clone, Copy, Debug)]
pub struct Tie {
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub up: bool,
}
/// Filled rectangle: whole and half rests.
#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub const BEAM_T: f32 = 0.5;
pub const TIE_H: f32 = 0.7;
pub const HEAD_W: f32 = 1.22;
pub const WHOLE_W: f32 = 1.76;

/// One grand-staff line of music. Treble staff lines at y = 0..=4, bass staff lines at bass_y..=bass_y + 4.
#[derive(Default, Debug)]
pub struct System {
    pub tick0: u32,
    pub tick1: u32, // exclusive
    pub width: f32,
    pub top: f32,    // highest ink, <= 0
    pub bottom: f32, // lowest ink, >= bass_y + 4
    pub bass_y: f32,
    pub treble: [bool; 2],   // clef of the upper and the lower staff: treble or bass
    pub octaves: Vec<(u32, [i8; 2])>, // (first tick of a bar, octaves each staff is written lower than it sounds)
    pub prefix_w: f32,       // width of the clef + key signature zone at the left
    pub prefix: Vec<Glyph>,  // clefs and key signature, x in 0..prefix_w
    pub glyphs: Vec<Glyph>,  // everything else; each list is sorted by x (x0)
    pub lines: Vec<Line>,
    pub beams: Vec<Beam>,
    pub ties: Vec<Tie>,
    pub blocks: Vec<Block>,
    pub span: f32,              // longest (x1 - x0) of any line, beam or tie: how far left of the view a visible one can start
    pub anchors: Vec<(u32, f32)>, // (tick, x) strictly increasing in both; the cursor is interpolated between them
    pub bar_x: Vec<(u32, f32)>, // (bar index, x of its left bar line)
}
impl System {
    /// The stems a beam joins.
    pub fn stems<'a>(&'a self, beam: &'a Beam) -> impl Iterator<Item = &'a Line> {
        let k = (beam.y1 - beam.y0) / (beam.x1 - beam.x0);
        let lines = &self.lines[self.lines.partition_point(|l| l.x0 < beam.x0 - 0.1)..];
        lines.iter().take_while(move |l| l.x0 <= beam.x1 + 0.1).filter(move |l| {
            let y = beam.y0 + k * (l.x0 - beam.x0) + BEAM_T / 2.0;
            l.note != NO_NOTE && l.x0 == l.x1 && (l.y0.min(l.y1) - 0.6..=l.y0.max(l.y1) + 0.6).contains(&y)
        })
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Head {
    pub system: u32, // u32::MAX: this note has no head (merged by the quantiser)
    pub x: f32,      // left edge of the first head of the note
    pub y: f32,
    pub w: f32,      // width of that head
}
/// A missed note is ringed: the ring's outer edge stands this far beyond the sides of the head.
pub const RING: f32 = 0.34;
impl Head {
    /// Centre and outer radius of the ring round this head.
    pub fn ring(&self) -> (f32, f32, f32) {
        (self.x + self.w / 2.0, self.y, self.w / 2.0 + RING)
    }
}
#[derive(Default, Debug)]
pub struct Score {
    pub systems: Vec<System>,
    pub heads: Vec<Head>, // indexed by NoteId
}
impl Score {
    /// System index and cursor x for a musical time. Clamps to the first / last system.
    pub fn locate(&self, tick: f64) -> (usize, f32) {
        let i = self.systems.partition_point(|s| s.tick0 as f64 <= tick).max(1) - 1;
        let a = self.systems.get(i).map_or(&[][..], |s| &s.anchors);
        let j = a.partition_point(|p| p.0 as f64 <= tick);
        match (j.checked_sub(1).map(|j| a[j]), a.get(j)) {
            (Some(p), Some(q)) => (i, p.1 + (q.1 - p.1) * ((tick - p.0 as f64) / (q.0 - p.0) as f64) as f32),
            (Some(p), None) => (i, p.1),
            (None, q) => (i, q.map_or(0.0, |q| q.1)),
        }
    }
    /// Inverse of `locate` within one system (for clicking in the score).
    pub fn tick_at(&self, system: usize, x: f32) -> f64 {
        let a = self.systems.get(system).map_or(&[][..], |s| &s.anchors);
        let j = a.partition_point(|p| p.1 <= x);
        match (j.checked_sub(1).map(|j| a[j]), a.get(j)) {
            (Some(p), Some(q)) => p.0 as f64 + (q.0 - p.0) as f64 * ((x - p.1) / (q.1 - p.1)) as f64,
            (Some(p), None) => p.0 as f64,
            (None, q) => q.map_or(0.0, |q| q.0 as f64),
        }
    }
    /// Finger numbers of system `i` as they stand when the notes `ringed` have rings: a number the rings would come
    /// too close to moves away from the staff, the numbers stacked beyond it with it, and a ringed note's own number
    /// stays in ink (`note` = NO_NOTE). Returns (index in `glyphs`, glyph as drawn), sorted, only those that change.
    pub fn clear_rings(&self, i: usize, ringed: impl Fn(NoteId) -> bool) -> Vec<(usize, Glyph)> {
        let sys = &self.systems[i];
        let rings: Vec<_> = (0..).zip(&self.heads).filter(|(id, h)| h.system == i as u32 && ringed(*id)).map(|(_, h)| h.ring()).collect();
        if rings.is_empty() {
            return vec![];
        }
        let up = |g: &Glyph| g.y < sys.bass_y;
        let mid = |g: &Glyph| ((g.x + DIGIT_ADV[g.arg as usize] * g.size / 2.0) * 64.0).round() as i32;
        let mut fingers: Vec<(usize, Glyph)> = sys.glyphs.iter().copied().enumerate().filter(|(_, g)| g.sym == Sym::Finger).collect();
        // the numbers of one chord, nearest to the staff first
        let far = |g: &Glyph| if up(g) { -g.y } else { g.y };
        fingers.sort_by(|(_, a), (_, b)| (up(a), mid(a)).cmp(&(up(b), mid(b))).then(far(a).total_cmp(&far(b))));
        let mut out = vec![];
        for stack in fingers.chunk_by(|a, b| (up(&a.1), mid(&a.1)) == (up(&b.1), mid(&b.1))) {
            let mut shift = 0f32;
            for &(k, g) in stack {
                shift = shift.max(layout::lift(&g, up(&g), rings.iter().copied()));
                let own = g.note != NO_NOTE && ringed(g.note);
                if shift > 0.0 || own {
                    out.push((k, Glyph { y: g.y + if up(&g) { -shift } else { shift }, note: if own { NO_NOTE } else { g.note }, ..g }));
                }
            }
        }
        out.sort_unstable_by_key(|x| x.0);
        out
    }
    /// y at which a pitch is written in this system at this time, for marks the UI adds such as wrongly played notes.
    pub fn staff_y(&self, system: usize, tick: f64, key: u8, hand: Hand, sig: KeySig) -> f32 {
        let Some(s) = self.systems.get(system) else { return 0.0 };
        let staff = (hand == Hand::Left) as usize;
        let bar = s.octaves.partition_point(|b| b.0 as f64 <= tick).max(1) - 1;
        let lower = s.octaves.get(bar).map_or(0, |b| b.1[staff]);
        let (step, _, octave) = spell(key, sig);
        pos_y(staff_pos(step, octave - lower, s.treble[staff])) + staff as f32 * s.bass_y
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Layout {
    Strip,                // one endless system
    Page { width: f32 },  // wrapped; width in staff spaces
}
/// `bars` as given by the caller, cut to what exists.
fn clamp_range(r: Range<usize>, len: usize) -> Range<usize> {
    let end = r.end.min(len);
    r.start.min(end)..end
}

/// Pitch -> letter (0 = C ..= 6 = B), alteration (-2 ..= 2, flats negative) and octave, spelled for a key. Used for names too (`text::note`).
pub fn spell(key: u8, sig: KeySig) -> (u8, i8, i8) {
    // `f` = place on the line of fifths (F -1, C 0, G 1 ...): the twelve places around the key, minor leaning to the sharp side
    let lo = sig.sharps as i32 - if sig.minor { 2 } else { 3 };
    let f = lo + (7 * key as i32 - lo).rem_euclid(12);
    let step = [3, 0, 4, 1, 5, 2, 6][(f + 1).rem_euclid(7) as usize];
    let alter = (f + 1).div_euclid(7);
    let octave = (key as i32 - alter - [0, 2, 4, 5, 7, 9, 11][step as usize]).div_euclid(12) - 1;
    (step, alter as i8, octave as i8)
}
/// Staff position in half spaces above the bottom line of a staff with a treble or bass clef.
fn staff_pos(step: u8, octave: i8, treble: bool) -> i32 {
    7 * octave as i32 + step as i32 - if treble { 30 } else { 18 }
}
/// y of a staff position below the top line of its staff.
fn pos_y(p: i32) -> f32 {
    (8 - p) as f32 * 0.5
}

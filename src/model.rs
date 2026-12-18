//! Song data shared by every module. Plain data; the only behaviour is time conversion and the two small helpers at the end.
//! Built by `song.rs`, read by everyone, never mutated after construction (lives in an `Arc<Song>`).

/// Musical time is in ticks, always normalised to 480 per quarter note whatever the file used.
pub const PPQ: u32 = 480;
/// Index into `Song::notes`.
pub type NoteId = u32;
pub const NO_NOTE: NoteId = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hand {
    Left = 0,
    Right = 1,
}

/// A piano note. Seconds are at 100 % speed with the file's tempo map applied.
#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub t0: f64,
    pub t1: f64,
    pub tick0: u32,
    pub tick1: u32,
    pub key: u8, // MIDI number, 21 = A0, 60 = C4, 108 = C8
    pub vel: u8, // 1..=127
    pub hand: Hand,
    pub finger: u8,        // 1 = thumb ..= 5, 0 = not fingered (set by finger::assign)
    pub finger_print: bool, // the score prints this number: start, after a rest, hand moves, finger crosses
}

/// A note of another instrument: heard, never shown, never graded.
#[derive(Clone, Copy, Debug)]
pub struct BackNote {
    pub t0: f64,
    pub t1: f64,
    pub key: u8,
    pub vel: u8,
    pub ch: u8, // original MIDI channel 0..=15 (9 = drums)
}

#[derive(Clone, Copy, Debug)]
pub struct Tempo {
    pub tick: u32,
    pub t: f64, // seconds at `tick`
    pub us_per_quarter: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct TimeSig {
    pub tick: u32,
    pub num: u8,
    pub den: u8, // 2, 4, 8 or 16
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct KeySig {
    pub tick: u32,
    pub sharps: i8, // -7..=7, negative = flats
    pub minor: bool,
}
/// Start of a bar. `Song::bars` ends with one extra entry: the end of the last bar.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    pub tick: u32,
    pub t: f64,
    pub num: u8,
    pub den: u8,
}

#[derive(Debug)]
pub struct Song {
    pub title: String,
    pub notes: Vec<Note>,        // sorted by (t0, key); the index is the NoteId
    pub backing: Vec<BackNote>,  // sorted by t0
    pub programs: [u8; 16],      // instrument per original channel, for `backing`
    pub pedal: Vec<(f64, bool)>, // sustain pedal of the piano part: (seconds, down)
    pub tempo: Vec<Tempo>,       // never empty, first at tick 0
    pub time_sigs: Vec<TimeSig>, // never empty, first at tick 0 (4/4 if the file has none)
    pub key_sigs: Vec<KeySig>,   // never empty, first at tick 0 (detected if the file has none)
    pub key_detected: bool,
    pub bars: Vec<Bar>,          // at least 2 entries
    pub len: f64,                // seconds: end of the last bar
    pub metric: bool,            // false: SMPTE-timed file, ticks are not musical and the score is a guess
    pub hash: u64,               // FNV-1a over (hand, key, tick0, tick1) of the notes as loaded: names the progress file
    pub shift: i8,               // octaves this copy was moved by "fit to my keys" (0 = as written)
    pub dynamics: Vec<DynMark>,  // sorted by tick; empty = none written (see `dynamics.rs`)
    pub hairpins: Vec<Hairpin>,  // sorted, never overlapping
    pub marks_inferred: bool,    // the marks were read off an imported file's velocities, not written by us
}

/// A dynamic level as printed. The order is the loudness order; `as usize` is the dynamic step (pp 0 ..= ff 5).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Pp,
    P,
    Mp,
    Mf,
    F,
    Ff,
}
/// A dynamic mark at the start of a note (for the built-ins and inferred marks: at a bar line).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DynMark {
    pub tick: u32,
    pub level: Level,
}
/// A crescendo (`cresc`) or diminuendo wedge from `tick0` to `tick1`; the mark at or after `tick1` is where it arrives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hairpin {
    pub tick0: u32,
    pub tick1: u32,
    pub cresc: bool,
}

impl Song {
    /// Piecewise linear through `tempo`. Accepts ticks past the end (last tempo continues).
    pub fn tick_to_sec(&self, tick: f64) -> f64 {
        let i = self.tempo.partition_point(|t| (t.tick as f64) <= tick).max(1) - 1;
        let t = &self.tempo[i];
        t.t + (tick - t.tick as f64) * t.us_per_quarter as f64 / (PPQ as f64 * 1e6)
    }
    pub fn sec_to_tick(&self, sec: f64) -> f64 {
        let i = self.tempo.partition_point(|t| t.t <= sec).max(1) - 1;
        let t = &self.tempo[i];
        t.tick as f64 + (sec - t.t) * (PPQ as f64 * 1e6) / t.us_per_quarter as f64
    }
    /// Index of the bar containing `sec`, clamped to the real bars (never the end entry).
    pub fn bar_at(&self, sec: f64) -> usize {
        (self.bars.partition_point(|b| b.t <= sec).max(1) - 1).min(self.bars.len() - 2)
    }
}

/// Which notes the person at the keyboard is expected to play. Everything else is played by the app.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Player {
    pub left: bool,
    pub right: bool,
    pub lo: u8, // attached keys, inclusive: 21..=108 full, 21..=64 left half, 65..=108 right half
    pub hi: u8,
}
impl Player {
    pub fn plays(&self, hand: Hand, key: u8) -> bool {
        (if hand == Hand::Left { self.left } else { self.right }) && key >= self.lo && key <= self.hi
    }
}

/// Which part of the split piano is attached.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Attached {
    All,   // 21..=108
    Left,  // 21..=64  (A0..E4)
    Right, // 65..=108 (F4..C8)
}
impl Attached {
    pub fn range(self) -> (u8, u8) {
        match self {
            Attached::All => (21, 108),
            Attached::Left => (21, 64),
            Attached::Right => (65, 108),
        }
    }
}
/// What a falling note carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteTag {
    Name,   // "C4", always with the octave: smaller text on narrow notes, none if even that does not fit
    Finger, // the finger number alone, in a dark circle
    Off,
}
/// Finger numbers on the score.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fingering {
    Off,
    Moves, // only notes with `finger_print`
    All,
}

/// How a song sits on the attached keys (result of `song::fit`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fit {
    pub shift: i8,          // best octave shift, -3..=3 (for `only`'s hand if that is set)
    pub outside: u32,       // notes of the judged hands still outside after that shift
    pub only: Option<Hand>, // both hands do not fit, but this one alone does
}

/// A note before it becomes part of a Song (generator, recorded take, built-in piece).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DraftNote {
    pub tick0: u32,
    pub tick1: u32,
    pub key: u8,
    pub vel: u8,
    pub hand: Hand,
}
/// Input of `song::build`: one tempo, one time signature.
#[derive(Clone, PartialEq, Debug)]
pub struct Draft {
    pub title: String,
    pub notes: Vec<DraftNote>,
    pub bpm: f64,              // quarter notes per minute
    pub time: (u8, u8),
    pub key: Option<KeySig>,   // None: detect
}

/// What happened in one traversal of some bars.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Pass {
    pub hit: u32,
    pub missed: u32,
    pub wrong: u32,
    pub mean_abs_ms: f32, // over the hits; 0 in wait mode
    pub hes: f32,         // wait mode: seconds the song stood still, per note hit; 0 otherwise
}

/// How well one bar is known by the hands being practised.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mastery {
    Rest,       // these hands have no notes in the bar
    New,        // never practised
    Known(f32), // 0..=1, already reduced for the days since the last pass
}
impl Mastery {
    /// For comparing and averaging: New counts as 0.3, Rest as 1.
    pub fn level(self) -> f32 {
        match self {
            Mastery::Rest => 1.0,
            Mastery::New => 0.3,
            Mastery::Known(m) => m,
        }
    }
}
pub const WEAK: f32 = 0.65; // below: needs practice (grey in the mastery strip)
pub const VERY_WEAK: f32 = 0.3; // below: red in the mastery strip

/// The weakest passage: the weakest bar that is not skipped, if it is below WEAK, grown over
/// neighbours with a level below 0.5 to at most 4 bars. Returns from..to, `to` exclusive.
pub fn weakest(m: &[Mastery], skip: &[bool]) -> Option<(u32, u32)> {
    let ok = |i: usize| m[i] != Mastery::Rest && !skip.get(i).copied().unwrap_or(false);
    let mut seed: Option<usize> = None;
    for i in 0..m.len() {
        if ok(i) && m[i].level() < WEAK && seed.is_none_or(|s| m[i].level() < m[s].level()) {
            seed = Some(i);
        }
    }
    let (mut a, mut b) = (seed?, seed? + 1);
    while b - a < 4 {
        let l = (a > 0 && ok(a - 1) && m[a - 1].level() < 0.5).then(|| m[a - 1].level());
        let r = (b < m.len() && ok(b) && m[b].level() < 0.5).then(|| m[b].level());
        match (l, r) {
            (Some(x), Some(y)) if x < y => a -= 1,
            (_, Some(_)) => b += 1,
            (Some(_), None) => a -= 1,
            (None, None) => break,
        }
    }
    Some((a as u32, b as u32))
}
/// Speed at which to begin practising bars with this mean level: 0.5..=0.8 in steps of 0.05 (never practised: 0.6).
pub fn start_speed(mean_level: f32) -> f32 {
    ((0.45 + 0.5 * mean_level).clamp(0.5, 0.8) * 20.0).round() / 20.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weakest_passage() {
        let k = |v: &[f32]| v.iter().map(|&x| Mastery::Known(x)).collect::<Vec<_>>();
        let m = k(&[0.9, 0.95, 0.8, 0.6, 0.9, 0.9, 0.85, 0.7, 0.45, 0.15, 0.2, 0.1, 0.75, 0.6, 0.4, 0.35]);
        assert_eq!(weakest(&m, &[]), Some((8, 12)));
        let mut skip = vec![false; 16];
        skip[8..12].fill(true);
        assert_eq!(weakest(&m, &skip), Some((14, 16)));
        assert_eq!(weakest(&[Mastery::New; 8], &[]), Some((0, 4)));
        assert_eq!(weakest(&k(&[0.9, 0.7]), &[]), None);
        assert_eq!(weakest(&[Mastery::Rest, Mastery::New, Mastery::Rest], &[]), Some((1, 2)));
        assert_eq!(weakest(&[], &[]), None);
        assert_eq!(start_speed(0.3), 0.6);
        assert_eq!(start_speed(0.0), 0.5);
        assert_eq!(start_speed(1.0), 0.8);
    }
}

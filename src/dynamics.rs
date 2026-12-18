//! Dynamics as song data: the one table between marks and velocities, the level written at any tick, and marks read
//! off an imported file's velocities. Also the player's touch (their soft and loud, learnt from normal playing, and the
//! curve the keyboard sounds through) and `judge`, which follows their dynamics for the advanced mode. Pure functions.
//! Practice, progress and the coach never read any of it.
use crate::model::*;

/// The velocity we write and play for each level, pp ..= ff. All 50 or above: the sound font's layer below 50 is
/// brighter than the ones above it. mf stays at 80, what every built-in note had before.
pub const VEL: [u8; 6] = [52, 60, 70, 80, 96, 112];
pub const LEVELS: [Level; 6] = [Level::Pp, Level::P, Level::Mp, Level::Mf, Level::F, Level::Ff];
/// A file's bar levels must span at least this many velocity units before its velocities are read as dynamics.
const SPAN: u8 = 12;
/// What a new mark and a hairpin cost in the inference, in squared steps of misfit: higher means fewer marks.
const MARK: f32 = 1.6;
const RAMP: f32 = 0.3;
/// Longest hairpin the inference looks for, in bars.
const LONGEST: usize = 16;
/// Bar levels that stray further than this from the fitted marks, as a root mean square in steps, follow no passages:
/// the file's velocities are not read as dynamics.
const STRAY: f32 = 0.75;

impl Level {
    pub fn vel(self) -> u8 {
        VEL[self as usize]
    }
    /// The nearest level to a step (0 = pp ..= 5 = ff).
    pub fn from_step(step: f32) -> Level {
        LEVELS[step.round().clamp(0.0, 5.0) as usize]
    }
    /// The level a velocity reads as: the bands lie halfway between the velocities of `VEL`
    /// (pp up to 55, p 56–64, mp 65–74, mf 75–87, f 88–103, ff from 104).
    pub fn read(vel: u8) -> Level {
        Level::from_step(step(vel as f32))
    }
    /// "pp" ... "ff": music signs, the same in every language.
    pub fn sign(self) -> &'static str {
        ["pp", "p", "mp", "mf", "f", "ff"][self as usize]
    }
}

/// A velocity as a dynamic step, straight between the velocities of `VEL` and clamped to 0..=5.
pub fn step(vel: f32) -> f32 {
    // the segment VEL[i]..VEL[i + 1]; plain comparisons, as the inference calls this many thousand times per file
    let mut i = 0;
    while i < 4 && (VEL[i + 1] as f32) < vel {
        i += 1;
    }
    let (a, b) = (VEL[i] as f32, VEL[i + 1] as f32);
    (i as f32 + (vel - a) / (b - a)).clamp(0.0, 5.0)
}
/// The velocity of a step: the inverse of `step` inside 0..=5.
pub fn vel_at(step: f32) -> f32 {
    let s = step.clamp(0.0, 5.0);
    let i = (s.floor() as usize).min(4);
    VEL[i] as f32 + (s - i as f32) * (VEL[i + 1] - VEL[i]) as f32
}

/// The velocity written at `tick`: the mark in force (the first one before any mark), or inside a hairpin a straight
/// line in velocity from the level where it starts to the mark where it arrives. None when nothing is written.
pub fn written(marks: &[DynMark], pins: &[Hairpin], tick: u32) -> Option<f32> {
    let at = |tick: u32| {
        let i = marks.partition_point(|m| m.tick <= tick);
        marks.get(i.max(1) - 1).map(|m| m.level.vel() as f32)
    };
    let here = at(tick)?;
    let j = pins.partition_point(|h| h.tick0 <= tick);
    match pins.get(j.max(1) - 1).filter(|h| j > 0 && tick < h.tick1) {
        Some(h) => {
            let from = at(h.tick0).unwrap_or(here);
            // a hairpin that arrives nowhere keeps its level
            let to = marks.iter().find(|m| m.tick >= h.tick1).map_or(from, |m| m.level.vel() as f32);
            Some(from + (to - from) * (tick - h.tick0) as f32 / (h.tick1 - h.tick0) as f32)
        }
        None => Some(here),
    }
}
/// The step written at `tick`, None when the song has no marks.
pub fn target(song: &Song, tick: u32) -> Option<f32> {
    written(&song.dynamics, &song.hairpins, tick).map(step)
}
/// The passages between marks: cut at every mark and at both ends of every hairpin, up to the end of the last bar.
/// Empty when the song has no marks.
pub fn sections(song: &Song) -> Vec<(u32, u32)> {
    if song.dynamics.is_empty() {
        return vec![];
    }
    let end = song.bars.last().map_or(0, |b| b.tick);
    let mut cuts: Vec<u32> = song.dynamics.iter().map(|m| m.tick).chain(song.hairpins.iter().flat_map(|h| [h.tick0, h.tick1])).collect();
    cuts.push(end);
    cuts.retain(|&c| c <= end);
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Sets the velocities of written notes from the marks. `lead`: this hand at the written level and the other one step
/// under it (the melody over its accompaniment); None: both hands at the written level. Never under pp.
pub fn apply(notes: &mut [DraftNote], marks: &[DynMark], pins: &[Hairpin], lead: Option<Hand>) {
    for n in notes {
        let Some(v) = written(marks, pins, n.tick0) else { continue };
        let v = if lead.is_some_and(|h| h != n.hand) { vel_at(step(v) - 1.0) } else { v };
        n.vel = v.round().clamp(VEL[0] as f32, 127.0) as u8;
    }
}

/// The hand that leads in `tick0..tick1`, by the median velocity of the notes that start there: the louder one when
/// they differ by half a step or more and each hand has at least four notes. None otherwise.
pub fn lead(song: &Song, tick0: u32, tick1: u32) -> Option<Hand> {
    let level = |hand| {
        let v: Vec<u32> = song.notes.iter().filter(|n| n.hand == hand && (tick0..tick1).contains(&n.tick0)).map(|n| n.vel as u32).collect();
        (v.len() >= 4).then(|| step(median(v)))
    };
    let (l, r) = (level(Hand::Left)?, level(Hand::Right)?);
    match r - l {
        d if d >= 0.5 => Some(Hand::Right),
        d if d <= -0.5 => Some(Hand::Left),
        _ => None,
    }
}

/// Marks read off the velocities of a file, or None when they carry no dynamics: every note alike, only accents, two
/// values that never settle, or changes too small and short to be meant. Conservative: a mark only where the level
/// settles at least two bars, a hairpin only for a steady rise or fall of two bars or more that arrives at a mark, never
/// two marks closer than two bars. The level of a bar is the median velocity of its louder hand, read through `VEL`.
pub fn infer(song: &Song) -> Option<(Vec<DynMark>, Vec<Hairpin>)> {
    let n = song.bars.len().saturating_sub(1);
    // per bar: the louder hand's median velocity, and where in the bar its median note starts (0..1)
    let mut bars: Vec<Option<(f32, f32)>> = vec![None; n];
    let mut i = 0;
    for (b, slot) in bars.iter_mut().enumerate() {
        let (start, end) = (song.bars[b].tick, song.bars[b + 1].tick);
        let mut hands: [Vec<&Note>; 2] = [vec![], vec![]];
        while i < song.notes.len() && song.notes[i].tick0 < end {
            hands[song.notes[i].hand as usize].push(&song.notes[i]);
            i += 1;
        }
        let level = |h: &Vec<&Note>| {
            let onsets: Vec<u32> = h.iter().map(|n| n.tick0.saturating_sub(start)).collect();
            (median(h.iter().map(|n| n.vel as u32).collect()), median(onsets) / (end - start).max(1) as f32)
        };
        *slot = hands.iter().filter(|h| !h.is_empty()).map(level).reduce(|a, b| if b.0 > a.0 { b } else { a });
    }
    let voiced: Vec<f32> = bars.iter().flatten().map(|b| b.0).collect();
    let lo = voiced.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = voiced.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if voiced.len() < 2 || hi - lo < SPAN as f32 {
        return None;
    }
    // Only the bars from the first note to the last; a file that is mostly empty bars in between (a damaged length, a
    // stray event far away) follows no passages.
    let first = bars.iter().position(Option::is_some)?;
    let last = bars.iter().rposition(Option::is_some)?;
    if last + 1 - first > 4 * voiced.len() {
        return None;
    }
    let (marks, pins) = segment(&song.bars[first..], &bars[first..=last]);
    (marks.len() >= 2).then_some((marks, pins))
}

/// How a stretch of bars was explained, for walking the best path back.
#[derive(Clone, Copy, PartialEq)]
enum Seg {
    None,
    Plateau, // the same level goes on
    Mark,    // a new level, the first one included
    Ramp,    // a hairpin to a new level
}
/// How a state was reached: the stretch, and the state before it (bar, level, arrived from a hairpin).
type Back = (Seg, usize, usize, usize);
/// Fits the bar levels with plateaus (a mark) and straight hairpins between them, at least cost: the misfit in squared
/// steps plus `MARK` per mark and `RAMP` per hairpin. Plateaus last two bars or more (the last one may be a single bar
/// that ends the song); a hairpin always starts on a plateau and arrives at a different one. Nothing when even the best
/// fit leaves the bars straying more than `STRAY`.
fn segment(lines: &[Bar], bars: &[Option<(f32, f32)>]) -> (Vec<DynMark>, Vec<Hairpin>) {
    let n = bars.len();
    let steps: Vec<Option<f32>> = bars.iter().map(|v| v.map(|b| step(b.0))).collect();
    let mid: Vec<f32> = bars.iter().map(|v| v.map_or(0.5, |b| b.1)).collect();
    // prefix sums of count, step and step squared over the voiced bars: the misfit of a plateau in O(1)
    let mut pre = vec![[0f32; 3]; n + 1];
    for (b, s) in steps.iter().enumerate() {
        let x = s.unwrap_or(0.0);
        let c = s.is_some() as u8 as f32;
        pre[b + 1] = [pre[b][0] + c, pre[b][1] + c * x, pre[b][2] + c * x * x];
    }
    let flat = |a: usize, b: usize, l: usize| {
        let [c, s1, s2] = [0, 1, 2].map(|k| pre[b][k] - pre[a][k]);
        (s2 - 2.0 * l as f32 * s1 + (l * l) as f32 * c).max(0.0)
    };
    // state (bar, level, just arrived from a hairpin): cost and how it was reached
    const INF: f32 = f32::INFINITY;
    let mut cost = vec![[[INF; 2]; 6]; n + 1];
    let mut back: Vec<[[Back; 2]; 6]> = vec![[[(Seg::None, 0, 0, 0); 2]; 6]; n + 1];
    let mut relax = |cost: &mut Vec<[[f32; 2]; 6]>, to: usize, l: usize, k: usize, c: f32, from: Back| {
        if c < cost[to][l][k] {
            cost[to][l][k] = c;
            back[to][l][k] = from;
        }
    };
    let first = n.min(2);
    for l in 0..6 {
        relax(&mut cost, first, l, 0, MARK + flat(0, first, l), (Seg::Mark, 0, l, 0));
    }
    for b in 0..n {
        // The hairpins that can start here: (length, rising, falling). Worked out once per bar, and no longer than the
        // stretch that keeps one direction, so noisy or damaged files cost little.
        let mut ramps = vec![];
        let (mut rising, mut falling, mut last, mut heard) = (true, true, None::<f32>, 0);
        for len in 1..=LONGEST.min(n - b) {
            if let Some(s) = steps[b + len - 1] {
                if let Some(p) = last {
                    rising &= s >= p - 0.15;
                    falling &= s <= p + 0.15;
                }
                (last, heard) = (Some(s), heard + 1);
            }
            if !rising && !falling {
                break;
            }
            if len >= 2 && heard >= 2 {
                ramps.push((len, rising, falling));
            }
        }
        for a in 0..6 {
            for k in 0..2 {
                let here = cost[b][a][k];
                if here == INF {
                    continue;
                }
                if k == 1 {
                    // after a hairpin: a plateau of two bars, or the one bar that ends the song
                    let to = (b + 2).min(n);
                    relax(&mut cost, to, a, 0, here + flat(b, to, a), (Seg::Plateau, b, a, 1));
                    continue;
                }
                relax(&mut cost, b + 1, a, 0, here + flat(b, b + 1, a), (Seg::Plateau, b, a, 0));
                for l in (0..6).filter(|&l| l != a && b + 2 <= n) {
                    relax(&mut cost, b + 2, l, 0, here + MARK + flat(b, b + 2, l), (Seg::Mark, b, a, 0));
                }
                for &(len, rising, falling) in &ramps {
                    let part = &steps[b..b + len];
                    for l in (0..6).filter(|&l| if l > a { rising } else { l < a && falling }) {
                        let (va, vb) = (VEL[a] as f32, VEL[l] as f32);
                        // a straight line in velocity, read where the bar's median note starts
                        let mut miss = 0.0;
                        for (j, s) in part.iter().enumerate() {
                            if let Some(s) = s {
                                let d = s - step(va + (vb - va) * (j as f32 + mid[b + j]) / len as f32);
                                miss += d * d;
                            }
                        }
                        relax(&mut cost, b + len, l, 1, here + MARK + RAMP + miss, (Seg::Ramp, b, a, 0));
                    }
                }
            }
        }
    }
    let Some(mut l) = (0..6).min_by(|&x, &y| cost[n][x][0].total_cmp(&cost[n][y][0])).filter(|&l| cost[n][l][0] < INF) else {
        return (vec![], vec![]);
    };
    let best = cost[n][l][0];
    let (mut b, mut k) = (n, 0);
    let (mut marks, mut pins) = (vec![], vec![]);
    let tick = |b: usize| lines[b].tick;
    while b > 0 {
        let (seg, start, from, fk) = back[b][l][k];
        match seg {
            Seg::None => break,
            Seg::Plateau => {}
            Seg::Mark => marks.push(DynMark { tick: tick(start), level: LEVELS[l] }),
            Seg::Ramp => {
                marks.push(DynMark { tick: tick(b), level: LEVELS[l] });
                pins.push(Hairpin { tick0: tick(start), tick1: tick(b), cresc: l > from });
            }
        }
        (b, l, k) = (start, from, fk);
    }
    let misfit = best - MARK * marks.len() as f32 - RAMP * pins.len() as f32;
    if misfit > STRAY * STRAY * pre[n][0] {
        return (vec![], vec![]);
    }
    marks.reverse();
    pins.reverse();
    // the first mark stands where the music starts
    if let (Some(m), Some(f)) = (marks.first_mut(), bars.iter().position(|v| v.is_some())) {
        m.tick = m.tick.max(tick(f));
    }
    (marks, pins)
}

fn median(mut v: Vec<u32>) -> f32 {
    v.sort_unstable();
    let n = v.len();
    if n == 0 { 0.0 } else { (v[(n - 1) / 2] as f32 + v[n / 2] as f32) / 2.0 }
}

// ---------------------------------------------------------------- the player's touch

/// The decayed number of notes the learnt range must rest on before it shapes the sound: a few hundred presses.
pub const LEARN: u32 = 300;
/// The range forgets: each note weighs 1 − 1/MEMORY less after every new one, so it rests on the last several hundred
/// notes and one loud passage moves it only a little.
const MEMORY: f32 = 800.0;
/// Below this many notes the range says nothing yet; the judging then reads the standard MIDI bands.
const SOME: f32 = 24.0;
/// The low and high percentiles that stand for the player's soft and loud.
const SOFT_Q: f32 = 0.10;
const LOUD_Q: f32 = 0.90;
/// A learnt range narrower than this many raw units: the keys hardly tell soft from loud.
pub const NARROW: u8 = 12;

/// Where a player sits on their keyboard in raw velocities: `soft` and `loud` (low and high percentiles of their notes)
/// and `floor`, the lowest value their keys send for many notes. Cheap keys often read one minimum value for every soft press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Range {
    pub soft: u8,
    pub loud: u8,
    pub floor: u8,
}
impl Range {
    /// An unknown keyboard and player: the standard MIDI bands (pp about 16–33 … ff 96–127).
    pub const STANDARD: Range = Range { soft: 24, loud: 104, floor: 1 };
    pub fn narrow(self) -> bool {
        self.loud.saturating_sub(self.soft) < NARROW
    }
    /// The form `curve` reads from `Shared::touch`: never 0, which means "not learnt yet".
    pub fn packed(self) -> u32 {
        1 << 16 | (self.loud as u32) << 8 | self.soft as u32
    }
    /// A raw velocity as this player's dynamic step: their soft is pp (0), their loud ff (5), straight between and
    /// beyond. Judged in their own range even on narrow keys (the margins are then wider instead); keys that send one
    /// value for everything sit in the middle.
    pub fn step(self, raw: u8) -> f32 {
        let span = (self.loud as f32 - self.soft as f32).max(4.0);
        let mid = (self.soft as f32 + self.loud as f32) / 2.0;
        (2.5 + (raw as f32 - mid) * 5.0 / span).clamp(-1.0, 6.0)
    }
}

/// The velocity a key of the piano keyboard sounds at. Called in the MIDI callback, the latency path: integers only.
/// `touch` is `Range::packed` of the learnt range, or 0 before enough notes were learnt. Then a gentle curve that
/// keeps everyone at 50 or above: the sound font's layer below 50 is oddly bright, and below about 13 silent.
/// Learnt: the player's soft sounds 52 (pp) and their loud 112 (ff), straight on to 127, never under 50. Keys whose
/// range is narrower than `NARROW` are spread over `NARROW` units around its middle, so a keyboard that always sends
/// one value sounds mf, not pp.
pub fn curve(raw: u8, touch: u32) -> u8 {
    let raw = raw.min(127) as i32;
    if touch == 0 {
        return (50 + raw * 77 / 127) as u8;
    }
    let (soft, loud) = ((touch & 0xFF) as i32, (touch >> 8 & 0xFF) as i32);
    let span = (loud - soft).max(NARROW as i32);
    (82 + (2 * raw - soft - loud) * 30 / span).clamp(50, 127) as u8
}

/// The player's soft and loud, learnt from the raw velocities of their notes on the piano keyboard: a histogram that
/// slowly forgets. The computer keyboard and the mouse have no touch and never reach it.
#[derive(Clone, Debug, PartialEq)]
pub struct Touch {
    hist: [f32; 128],
    weight: f32,
}
impl Default for Touch {
    fn default() -> Touch {
        Touch { hist: [0.0; 128], weight: 0.0 }
    }
}
impl Touch {
    /// A range saved before (`Settings::touch_*`), as a histogram with the same soft and loud resting on `notes`.
    pub fn seeded(soft: u8, loud: u8, notes: u32) -> Touch {
        let mut t = Touch::default();
        let (soft, loud) = (soft.clamp(1, 127), loud.clamp(1, 127).max(soft.clamp(1, 127)));
        let w = (notes as f32).min(MEMORY);
        if w <= 0.0 {
            return t;
        }
        // an eighth at each end, the rest spread between: the percentiles come back exactly
        let inner = (soft + 1..loud).count();
        let ends = if inner == 0 { 0.5 } else { 0.125 };
        t.hist[soft as usize] += ends * w;
        t.hist[loud as usize] += ends * w;
        for v in soft + 1..loud {
            t.hist[v as usize] += (1.0 - 2.0 * ends) * w / inner as f32;
        }
        t.weight = w;
        t
    }
    pub fn learn(&mut self, raw: u8) {
        if raw == 0 || raw > 127 {
            return;
        }
        let keep = 1.0 - 1.0 / MEMORY;
        self.hist.iter_mut().for_each(|h| *h *= keep);
        self.hist[raw as usize] += 1.0;
        self.weight = self.weight * keep + 1.0;
    }
    /// How many notes it rests on, decayed.
    pub fn notes(&self) -> u32 {
        self.weight.round() as u32
    }
    fn percentile(&self, q: f32) -> u8 {
        let mut sum = 0.0;
        for (v, h) in self.hist.iter().enumerate() {
            sum += h;
            if sum >= q * self.weight - 1e-3 && sum > 0.0 {
                return v as u8;
            }
        }
        127
    }
    /// The range so far, once a few notes were played.
    pub fn range(&self) -> Option<Range> {
        (self.weight >= SOME).then(|| Range { soft: self.percentile(SOFT_Q), loud: self.percentile(LOUD_Q), floor: self.percentile(0.01) })
    }
    /// The range once it rests on enough notes to shape the sound.
    pub fn learnt(&self) -> Option<Range> {
        self.range().filter(|_| self.notes() >= LEARN)
    }
}

// ---------------------------------------------------------------- following the player's dynamics

/// A note of the song the player hit on the piano keyboard, with the raw velocity of the press.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Touched {
    pub note: NoteId,
    pub raw: u8,
}

/// Starting values, in the player's own steps (their soft to loud is five), loose on purpose and fitted to no keyboard.
/// A passage with fewer notes than this is not judged.
const FEWEST: usize = 4;
/// A hairpin needs this many notes of one hand: its first and last thirds are compared.
const HAIRPIN_FEWEST: usize = 6;
/// A marked change must move the right way by this share of the written change, but at least the first and at most
/// the second number of steps.
const CHANGE: (f32, f32, f32) = (0.3, 0.5, 1.0);
/// The melody's hand at least this far above the other one.
const BALANCE: f32 = 0.3;
/// Where the written passages span `WRITTEN_SPAN` steps or more, the played ones must span at least `FLAT`.
const FLAT: f32 = 0.5;
const WRITTEN_SPAN: f32 = 1.5;
/// On keys that hardly tell soft from loud, every margin is this many times larger, and hairpins are not judged.
const LOOSE: f32 = 2.0;
/// Keys with a floor read many soft presses as one value: a passage at the floor cannot be softer. There the share of
/// notes above the floor also tells loudness: this many steps for all of them against none.
const SHARE: f32 = 2.5;

/// The one thing to say about the dynamics of a take. Bars are counted from 0, `to` exclusive.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Remark {
    Flat,                                     // everything came out at one loudness
    Covered { melody: Hand, from: usize, to: usize }, // the other hand covers the melody
    Softer { from: usize, to: usize, level: Level },
    Louder { from: usize, to: usize, level: Level },
    NoCresc { from: usize, to: usize },
    NoDim { from: usize, to: usize },
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judgement {
    pub judged: bool,  // some check had enough notes
    pub loose: bool,   // the keys hardly tell soft from loud
    pub remark: Option<Remark>,
    pub bars: Vec<[Option<f32>; 2]>, // per bar and hand (left, right): the played step, for the chart
}

/// How loud a group of notes was: the mean of the middle half of their steps (one thumped note does not decide, and
/// a floor that swallows half the notes still counts the rest), and the share of them above the keys' floor.
#[derive(Clone, Copy, Debug)]
struct Loud {
    step: f32,
    share: f32,
}
fn loud(raws: &[u8], range: Range, fewest: usize) -> Option<Loud> {
    if raws.len() < fewest.max(1) {
        return None;
    }
    let mut steps: Vec<f32> = raws.iter().map(|&r| range.step(r)).collect();
    steps.sort_by(f32::total_cmp);
    let cut = steps.len() / 4;
    let middle = &steps[cut..steps.len() - cut];
    let share = raws.iter().filter(|&&r| r > range.floor).count() as f32 / raws.len() as f32;
    Some(Loud { step: middle.iter().sum::<f32>() / middle.len() as f32, share })
}
/// How much louder `b` came out than `a`, in steps: by level, or where the floor flattens the levels, by how many more
/// notes rose above it.
fn louder(a: Loud, b: Loud) -> f32 {
    (b.step - a.step).max((b.share - a.share) * SHARE)
}

/// Follows the player's dynamics over the notes they hit, against the written marks, by comparison only: a marked
/// change, a hairpin, the balance of the hands and any difference at all, each over a passage. Absolute loudness is
/// never judged. Gives at most one remark, from the first failed check in the order: no difference, balance, marked
/// change, hairpin. Nothing here touches accuracy, results or progress.
pub fn judge(song: &Song, played: &[Touched], range: Range) -> Judgement {
    let nbars = song.bars.len().saturating_sub(1);
    let mut out = Judgement { loose: range.narrow(), bars: vec![[None; 2]; nbars], ..Default::default() };
    let margin = if out.loose { LOOSE } else { 1.0 };
    let note = |t: &Touched| song.notes.get(t.note as usize);
    let bar_of = |tick: u32| song.bars.partition_point(|b| b.tick <= tick).max(1) - 1;
    let bar_end = |tick: u32| song.bars.partition_point(|b| b.tick < tick).min(nbars);
    let raws = |a: u32, b: u32, hand: Option<Hand>| -> Vec<u8> {
        played.iter().filter(|t| note(t).is_some_and(|n| (a..b).contains(&n.tick0) && hand.is_none_or(|h| n.hand == h))).map(|t| t.raw).collect()
    };
    for (b, slot) in out.bars.iter_mut().enumerate() {
        for hand in [Hand::Left, Hand::Right] {
            slot[hand as usize] = loud(&raws(song.bars[b].tick, song.bars[b + 1].tick, Some(hand)), range, 1).map(|l| l.step);
        }
    }
    let sections = sections(song);
    if sections.is_empty() {
        return out;
    }
    let in_pin = |tick: u32| song.hairpins.iter().any(|h| (h.tick0..h.tick1).contains(&tick));
    let written = |tick: u32| target(song, tick).unwrap_or(0.0);
    let heard: Vec<Option<Loud>> = sections.iter().map(|&(a, b)| loud(&raws(a, b, None), range, FEWEST)).collect();
    let mut remarks: [Option<Remark>; 4] = [None; 4];

    // any difference at all
    let judged: Vec<usize> = (0..sections.len()).filter(|&i| heard[i].is_some()).collect();
    if judged.len() >= 2 {
        out.judged = true;
        let w: Vec<f32> = judged.iter().map(|&i| written(sections[i].0)).collect();
        let span = w.iter().copied().fold(f32::NEG_INFINITY, f32::max) - w.iter().copied().fold(f32::INFINITY, f32::min);
        let mut most = 0.0f32;
        for &i in &judged {
            for &j in &judged {
                most = most.max(louder(heard[i].unwrap(), heard[j].unwrap()));
            }
        }
        if span >= WRITTEN_SPAN && most < FLAT * margin {
            remarks[0] = Some(Remark::Flat);
        }
    }
    // the balance of the hands, where one is written at least half a step above the other; not inside hairpins, where
    // the hands' written velocities differ by when their notes start
    let mut covered: Option<(Hand, usize, usize)> = None;
    for &(a, b) in sections.iter().filter(|s| !in_pin(s.0)) {
        let Some(melody) = lead(song, a, b) else { continue };
        let other = if melody == Hand::Left { Hand::Right } else { Hand::Left };
        let (Some(m), Some(o)) = (loud(&raws(a, b, Some(melody)), range, FEWEST), loud(&raws(a, b, Some(other)), range, FEWEST)) else { continue };
        out.judged = true;
        if louder(o, m) < BALANCE * margin {
            covered = Some(match covered {
                Some((h, from, _)) if h == melody => (h, from, bar_end(b)),
                Some(c) => c,
                None => (melody, bar_of(a), bar_end(b)),
            });
        }
    }
    remarks[1] = covered.map(|(melody, from, to)| Remark::Covered { melody, from, to });
    // marked changes: each passage that begins at a mark, against the one of the mark before it
    let mut before: Option<(f32, Option<Loud>)> = None;
    for (i, &(a, b)) in sections.iter().enumerate() {
        if in_pin(a) {
            continue;
        }
        let w = written(a);
        if let Some((pw, Some(p))) = before
            && let Some(h) = heard[i]
            && (w - pw).abs() >= 0.5
        {
            out.judged = true;
            let need = (CHANGE.0 * (w - pw).abs()).clamp(CHANGE.1, CHANGE.2) * margin;
            let got = if w < pw { louder(h, p) } else { louder(p, h) };
            if got < need && remarks[2].is_none() {
                let level = Level::from_step(w);
                let (from, to) = (bar_of(a), bar_end(b));
                remarks[2] = Some(if w < pw { Remark::Softer { from, to, level } } else { Remark::Louder { from, to, level } });
            }
        }
        before = Some((w, heard[i]));
    }
    // hairpins: the last third of one hand's notes against the first third
    for h in song.hairpins.iter().filter(|_| !out.loose) {
        let mut best: Vec<(u32, u8)> = vec![];
        for hand in [Hand::Left, Hand::Right] {
            let mut v: Vec<(u32, u8)> = played.iter().filter_map(|t| note(t).filter(|n| n.hand == hand && (h.tick0..h.tick1).contains(&n.tick0)).map(|n| (n.tick0, t.raw))).collect();
            if v.len() > best.len() {
                v.sort_by_key(|x| x.0);
                best = v;
            }
        }
        if best.len() < HAIRPIN_FEWEST {
            continue;
        }
        out.judged = true;
        let third = best.len().div_ceil(3);
        let part = |p: &[(u32, u8)]| loud(&p.iter().map(|x| x.1).collect::<Vec<_>>(), range, 1).unwrap();
        let (first, last) = (part(&best[..third]), part(&best[best.len() - third..]));
        // the middles of the two thirds lie about two thirds of the hairpin apart
        let change = (written(h.tick1) - written(h.tick0)).abs() * 2.0 / 3.0;
        let need = (CHANGE.0 * change).clamp(CHANGE.1, CHANGE.2);
        let got = if h.cresc { louder(first, last) } else { louder(last, first) };
        if got < need && remarks[3].is_none() {
            let (from, to) = (bar_of(h.tick0), bar_end(h.tick1));
            remarks[3] = Some(if h.cresc { Remark::NoCresc { from, to } } else { Remark::NoDim { from, to } });
        }
    }
    out.remark = remarks.into_iter().flatten().next();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smf::{self, RawNote, Smf, Track};
    use crate::song::{builtin, from_smf};

    #[test]
    fn one_table() {
        for (i, l) in LEVELS.into_iter().enumerate() {
            assert_eq!((l as usize, Level::read(l.vel()), step(l.vel() as f32), vel_at(i as f32)), (i, l, i as f32, VEL[i] as f32));
        }
        let bands: Vec<Level> = [1, 55, 56, 64, 65, 74, 75, 87, 88, 103, 104, 127].map(Level::read).into();
        use Level::*;
        assert_eq!(bands, [Pp, Pp, P, P, Mp, Mp, Mf, Mf, F, F, Ff, Ff]);
        assert!(VEL.iter().all(|&v| v >= 50)); // the sound font's softest layer is brighter than the ones above it
        for v in 0..=127 {
            assert!((vel_at(step(v as f32)) - (v as f32).clamp(52.0, 112.0)).abs() < 1e-3, "{v}");
        }
    }

    #[test]
    fn written_levels() {
        let marks = [DynMark { tick: 0, level: Level::Mf }, DynMark { tick: 1920, level: Level::P }, DynMark { tick: 5760, level: Level::F }];
        let pins = [Hairpin { tick0: 3840, tick1: 5760, cresc: true }];
        let at = |t| written(&marks, &pins, t);
        assert_eq!([at(0), at(1919), at(1920), at(3840), at(4800), at(5760), at(99999)], [80.0, 80.0, 60.0, 60.0, 78.0, 96.0, 96.0].map(Some));
        assert_eq!(written(&[], &pins, 0), None);
        assert_eq!(written(&marks[..2], &pins, 4800), Some(60.0)); // a hairpin that arrives nowhere keeps its level
    }

    #[test]
    fn built_in_marks() {
        let [ode, prelude] = &builtin()[..] else { panic!() };
        // the names of the progress files: written dynamics and pedal must never change them
        assert_eq!((ode.hash, prelude.hash), (0x7bf7882db9bb1125, 0x327ba2d4c5d301f7));
        let bar = |b: u32| (b - 1) * 1920;
        assert_eq!(sections(ode), [(0, bar(9)), (bar(9), bar(11)), (bar(11), bar(13)), (bar(13), bar(17))]);
        assert_eq!(sections(prelude).len(), 9);
        for s in [ode, prelude] {
            assert!(!s.marks_inferred && s.dynamics.is_sorted_by_key(|m| m.tick) && s.hairpins.is_sorted_by_key(|h| h.tick0));
            assert!(s.notes.iter().all(|n| (50..=112).contains(&n.vel)), "{}", s.title);
            let leader = if s.title == "Ode to Joy" { Some(Hand::Right) } else { None };
            assert_eq!(lead(s, 0, bar(9)), leader);
            for n in &s.notes {
                if let Some(m) = s.dynamics.iter().find(|m| m.tick == n.tick0) {
                    let under = leader.is_some_and(|h| h != n.hand) as usize;
                    assert_eq!(n.vel, LEVELS[(m.level as usize).saturating_sub(under)].vel().max(VEL[0]), "{} {n:?}", s.title);
                }
            }
            for h in &s.hairpins {
                for hand in [Hand::Left, Hand::Right] {
                    let v: Vec<u8> = s.notes.iter().filter(|n| n.hand == hand && (h.tick0..h.tick1).contains(&n.tick0)).map(|n| n.vel).collect();
                    assert!(v.len() >= 2 && v.windows(2).all(|w| if h.cresc { w[1] >= w[0] } else { w[1] <= w[0] }), "{} {h:?}", s.title);
                    assert_ne!(v.first(), v.last());
                }
            }
        }
        assert_eq!(target(ode, bar(12)).map(|s| (s * 100.0).round()), Some(280.0)); // halfway from p (60) to f (96) in velocity: 78
        // what each bar of the Prelude is written at, rounded
        let arch: Vec<&str> = (1..=35).map(|b| Level::from_step(target(prelude, bar(b)).unwrap()).sign()).collect();
        assert_eq!(arch.join(" "), "p p p p p p mp mp mp mf mf mf mf mf mp mp mp p p p p p mp mp mf mf mf f f f f f mf mp p");
    }

    /// The song read back from a written file, through everything a file goes through.
    fn round_trip(s: &Song) -> Song {
        from_smf(&smf::parse(&smf::write(s)).unwrap(), &s.title).unwrap()
    }
    #[test]
    fn written_marks_read_back() {
        for s in builtin() {
            let back = round_trip(&s);
            assert!(back.marks_inferred, "{}", s.title);
            assert_eq!((&back.dynamics, &back.hairpins), (&s.dynamics, &s.hairpins), "{}", s.title);
        }
    }

    /// A file of one right-hand track: four quarter notes per bar, with the velocities given per note.
    fn file(bars: usize, vel: impl Fn(usize) -> u8) -> Song {
        let note = |i: usize| RawNote { tick0: i as u32 * 480, tick1: i as u32 * 480 + 480, key: 60 + (i % 5) as u8, vel: vel(i), ch: 0 };
        let t = Track { name: "Right".into(), notes: (0..4 * bars).map(note).collect(), program: [0; 16], pedal: vec![] };
        from_smf(&Smf { tracks: vec![t], metric: true, ..Default::default() }, "").unwrap()
    }
    #[test]
    fn inferred_from_files() {
        let marks = |s: &Song| s.dynamics.iter().map(|m| (m.tick / 1920 + 1, m.level)).collect::<Vec<_>>();
        use Level::*;
        // every note alike, or accents only: nothing to follow
        for flat in [file(16, |_| 64), file(16, |_| 100), file(16, |i| if i % 4 == 0 { 110 } else { 70 })] {
            assert!(flat.dynamics.is_empty() && flat.hairpins.is_empty() && !flat.marks_inferred);
        }
        // two values that never settle into passages
        let s = file(16, |i| if i % 8 < 4 { 50 } else { 100 });
        assert!(s.dynamics.is_empty(), "{:?} {:?}", marks(&s), s.hairpins);
        // two plateaus: two marks, at the bars where the level changed
        let s = file(16, |i| if i < 32 { 49 } else { 96 });
        assert_eq!((marks(&s), s.hairpins.len(), s.marks_inferred), (vec![(1, Pp), (9, F)], 0, true));
        // a ramp between two plateaus: a hairpin over it
        let s = file(16, |i| match i / 4 {
            0..4 => 60,
            4..8 => (60 + (i - 16) * 36 / 16) as u8,
            _ => 96,
        });
        assert_eq!(marks(&s), [(1, P), (9, F)]);
        assert_eq!(s.hairpins, [Hairpin { tick0: 4 * 1920, tick1: 8 * 1920, cresc: true }]);
        // a performance: one level with noise of about a step, and one real change. Few marks, never two closer than two bars.
        let mut x = 7u32;
        let mut noise = || {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as i32 % 25 - 12
        };
        let vels: Vec<u8> = (0..4 * 64).map(|i| ((if i < 4 * 40 { 72 } else { 98 }) + noise()) as u8).collect();
        let s = file(64, |i| vels[i]);
        let at: Vec<u32> = s.dynamics.iter().map(|m| m.tick / 1920).collect();
        assert!(!at.is_empty() && at.len() <= 4 && at.windows(2).all(|w| w[1] - w[0] >= 2), "{:?}", marks(&s));
        assert!(s.dynamics.iter().any(|m| m.level >= F && (38..=42).contains(&(m.tick / 1920))), "{:?}", marks(&s));
        // short files and silence do not break it
        assert!(file(1, |i| [40, 100, 40, 100][i]).dynamics.is_empty());
        // empty bars after the music are not read; a file that is mostly empty bars follows nothing
        let with_gap = |gap: u32| {
            let note = |i: u32, vel| RawNote { tick0: i * 480, tick1: i * 480 + 480, key: 60, vel, ch: 0 };
            let mut notes: Vec<RawNote> = (0..64).map(|i| note(i, if i < 32 { 49 } else { 96 })).collect();
            notes.push(note(64 + 4 * gap, 96)); // one note `gap` bars after the rest
            let t = Track { name: "Right".into(), notes, program: [0; 16], pedal: vec![] };
            from_smf(&Smf { tracks: vec![t], metric: true, ..Default::default() }, "").unwrap()
        };
        assert_eq!(marks(&with_gap(0)), [(1, Pp), (9, F)]);
        assert!(with_gap(5000).dynamics.is_empty());
    }

    #[test]
    fn the_touch_is_learnt_slowly() {
        // a player whose notes spread evenly over 20..=60
        let even = |i: usize, lo: usize, hi: usize| (lo + i * 7 % (hi - lo + 1)) as u8;
        let mut t = Touch::default();
        for i in 0..100 {
            t.learn(even(i, 20, 60));
        }
        assert!(t.range().is_some() && t.learnt().is_none()); // a few notes say something, not yet enough to sound by
        for i in 100..1000 {
            t.learn(even(i, 20, 60));
        }
        let r = t.learnt().unwrap();
        assert!((r.soft as i32 - 24).abs() <= 1 && (r.loud as i32 - 56).abs() <= 1, "{r:?}");
        // one loud passage of forty notes hardly moves it
        for _ in 0..40 {
            t.learn(127);
        }
        let after = t.learnt().unwrap();
        assert!(after.soft == r.soft && after.loud - r.loud <= 4, "{r:?} {after:?}");
        // a new way of playing (or a new keyboard) takes over within a thousand or two notes
        for i in 0..1500 {
            t.learn(even(i, 40, 100));
        }
        let new = t.learnt().unwrap();
        assert!((40..=48).contains(&new.soft) && (new.loud as i32 - 94).abs() <= 3, "{new:?}");
        // the computer keyboard never reaches it (App::learn_touch filters it); 0 and nonsense say nothing
        let before = t.clone();
        t.learn(0);
        t.learn(200);
        assert_eq!(t, before);
        // what is saved comes back
        for (soft, loud) in [(10, 73), (24, 56), (64, 64), (30, 31)] {
            let back = Touch::seeded(soft, loud, 412);
            assert_eq!(back.learnt().map(|r| (r.soft, r.loud)), Some((soft, loud)));
        }
        assert!(Touch::seeded(10, 73, 120).learnt().is_none() && Touch::seeded(0, 0, 0).range().is_none());
    }

    #[test]
    fn the_curve_before_and_after_learning() {
        // before: the gentle curve, unchanged byte for byte
        let before: Vec<u8> = (0..=127).map(|r| curve(r, 0)).collect();
        assert_eq!(before, (0..=127u32).map(|r| (50 + r * 77 / 127) as u8).collect::<Vec<_>>());
        assert_eq!([1, 10, 13, 64, 100, 127].map(|r| curve(r, 0)), [50, 56, 57, 88, 110, 127]);
        // learnt: soft sounds pp (52), loud ff (112), on to 127, never under 50, and never down as the touch goes up
        for (soft, loud) in [(10, 73), (30, 100), (20, 40), (10, 22), (1, 127)] {
            let t = Range { soft, loud, floor: soft }.packed();
            assert_eq!((curve(soft, t), curve(loud, t)), (52, 112), "{soft} {loud}");
            let all: Vec<u8> = (1..=127).map(|r| curve(r, t)).collect();
            assert!(all.iter().all(|&v| (50..=127).contains(&v)) && all.is_sorted(), "{soft} {loud}");
        }
        assert_eq!(curve(127, Range { soft: 10, loud: 73, floor: 10 }.packed()), 127);
        // keys that always send one value sound mf, not pp; narrow keys are spread around their middle
        assert_eq!(curve(64, Range { soft: 64, loud: 64, floor: 64 }.packed()), 82);
        let narrow = Range { soft: 10, loud: 16, floor: 10 }.packed();
        assert!(curve(10, narrow) > 60 && curve(16, narrow) < 100);
    }

    /// The Ode as a player in `range` might strike it: each hit note at the step `how` gives it, from its written step.
    fn ode_played(range: Range, how: impl Fn(usize, &Note, f32) -> Option<f32>) -> (Song, Vec<Touched>) {
        let ode = builtin().remove(0);
        let raw = |step: f32| (range.soft as f32 + step / 5.0 * (range.loud as f32 - range.soft as f32)).round().clamp(1.0, 127.0) as u8;
        let touched = ode.notes.iter().enumerate().filter_map(|(i, n)| how(i, n, step(n.vel as f32)).map(|s| Touched { note: i as NoteId, raw: raw(s) })).collect();
        (ode, touched)
    }
    #[test]
    fn dynamics_are_judged_by_comparison() {
        let range = Range { soft: 20, loud: 90, floor: 20 };
        let noise = |i: usize| [0.0, 0.2, -0.15, 0.1, -0.2, 0.05][i % 6];
        let judged = |how: &dyn Fn(usize, &Note, f32) -> Option<f32>| {
            let (ode, t) = ode_played(range, how);
            judge(&ode, &t, range)
        };
        let bar = |n: &Note| n.tick0 / 1920; // from 0
        // as written, with a little unevenness
        let clean = judged(&|i, _, w| Some(w + noise(i)));
        assert!(clean.judged && !clean.loose && clean.remark.is_none(), "{:?}", clean.remark);
        assert_eq!(clean.bars.len(), 16);
        assert!(clean.bars[0][1].unwrap() > clean.bars[0][0].unwrap()); // the melody over its accompaniment
        // the same notes in another order (as "Wait for me" may bring them): strength does not depend on time
        let (ode, mut t) = ode_played(range, |i, _, w| Some(w + noise(i)));
        t.reverse();
        assert_eq!(judge(&ode, &t, range).remark, None);
        // everything at one loudness
        assert_eq!(judged(&|i, _, _| Some(2.5 + noise(i))).remark, Some(Remark::Flat));
        // the left hand as loud as the melody
        let covered = judged(&|i, n, w| Some(w + noise(i) + if n.hand == Hand::Left { 1.2 } else { 0.0 }));
        assert_eq!(covered.remark, Some(Remark::Covered { melody: Hand::Right, from: 0, to: 16 }));
        // the p of bar 9 played at mf
        let loud_p = judged(&|i, n, w| Some(w + noise(i) + if (8..10).contains(&bar(n)) { 2.0 } else { 0.0 }));
        assert_eq!(loud_p.remark, Some(Remark::Softer { from: 8, to: 10, level: Level::P }));
        // the crescendo of bars 11 and 12 kept at p
        let no_cresc = judged(&|i, n, w| Some(if (10..12).contains(&bar(n)) { 1.0 - (n.hand == Hand::Left) as u8 as f32 } else { w } + noise(i)));
        assert_eq!(no_cresc.remark, Some(Remark::NoCresc { from: 10, to: 12 }));
        // one thumped note in every passage does not matter
        let thumped = judged(&|i, n, w| Some(if n.hand == Hand::Right && n.tick0 % 3840 == 960 { 6.0 } else { w + noise(i) }));
        assert_eq!(thumped.remark, None);
        // only three notes hit in bars 9 and 10 (the rest missed or from the computer keyboard): not judged there
        let few = judged(&|i, n, w| match bar(n) {
            8 | 9 if i % 4 != 0 => None,
            8 | 9 => Some(4.0),
            _ => Some(w + noise(i)),
        });
        assert!(!matches!(few.remark, Some(Remark::Softer { .. })), "{:?}", few.remark);
        let (ode, t) = ode_played(range, |i, n, _| (matches!(bar(n), 8 | 9) && i % 4 == 0).then_some(0.0));
        assert!(t.len() < FEWEST && !judge(&ode, &t, range).judged);
        // nothing from the piano keyboard: nothing judged
        let ode = &builtin()[0];
        assert_eq!(judge(ode, &[], range), Judgement { bars: vec![[None; 2]; 16], ..Default::default() });
        // keys that hardly tell soft from loud: followed loosely, and hairpins are not judged
        let narrow = Range { soft: 10, loud: 16, floor: 10 };
        let (ode, t) = ode_played(narrow, |_, n, w| Some(if (10..12).contains(&bar(n)) { 1.0 } else { w }));
        let loose = judge(&ode, &t, narrow);
        assert!(loose.loose && loose.judged && loose.remark.is_none(), "{:?}", loose.remark);
        // a song without marks is not judged
        let mut bare = builtin().remove(0);
        bare.dynamics.clear();
        assert!(!judge(&bare, &t, narrow).judged);
    }

    #[test]
    fn keys_with_a_floor_are_judged_fairly() {
        // a cheap keyboard measured with one player: half of all presses read its minimum of 10, the rest is coarse
        const COARSE: [u8; 9] = [45, 53, 61, 64, 73, 76, 92, 110, 127];
        let mut touch = Touch::default();
        for i in 0..600usize {
            touch.learn(match i % 100 {
                0..48 => 10,
                48..58 => 11 + (i % 5) as u8,
                58..88 => 16 + (i * 7 % 25) as u8,
                _ => COARSE[i % 9],
            });
        }
        let range = touch.learnt().unwrap();
        assert_eq!((range.soft, range.floor), (10, 10));
        assert!(!range.narrow());
        let ode = builtin().remove(0);
        // the Ode as written, as such keys read it: everything soft at the floor, mf mostly at the floor too
        let level = |i: usize, w: f32| match w {
            w if w <= 1.2 => 10,
            w if w <= 2.5 => [10, 17][i % 2],
            w if w <= 3.5 => [10, 20, 24, 28][i % 4],
            _ => [40, 53, 61, 45][i % 4],
        };
        let played: Vec<Touched> = ode.notes.iter().enumerate().map(|(i, n)| Touched { note: i as NoteId, raw: level(i, step(n.vel as f32)) }).collect();
        let j = judge(&ode, &played, range);
        assert!(j.judged && j.remark.is_none(), "{:?} {range:?}", j.remark);
        // the p passage reads the floor for every note: never "flat" or "should be softer" for that alone
        assert!(played.iter().filter(|t| (8..10).contains(&(ode.notes[t.note as usize].tick0 / 1920))).all(|t| t.raw == 10));
        // truly one loudness, all at the floor, is still said
        let flat: Vec<Touched> = played.iter().map(|t| Touched { raw: 10, ..*t }).collect();
        assert_eq!(judge(&ode, &flat, range).remark, Some(Remark::Flat));
    }
}

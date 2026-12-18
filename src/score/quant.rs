//! Played times -> written values: the grid, two voices per hand, note values inside a bar.
use crate::model::*;

/// A chord as written: one voice, one start, one end (song ticks on the grid).
#[derive(Debug)]
pub(super) struct Chord {
    pub voice: usize,
    pub on: u32,
    pub off: u32,
    pub notes: Vec<(u8, NoteId)>, // (key, id), keys ascending
}

fn compound(b: &Bar) -> bool {
    b.den == 8 && b.num.is_multiple_of(3)
}

/// The quantiser's cells: one beat each (a dotted quarter in 6/8). Beats in `triplets` have three slots, the others four.
pub(super) struct Grid<'a> {
    bars: &'a [Bar],
    pub triplets: Vec<u32>, // start ticks, ascending
}
impl Grid<'_> {
    /// Start and length of the cell containing `tick`.
    fn cell(&self, tick: u32) -> (u32, u32) {
        let i = (self.bars.partition_point(|b| b.tick <= tick).max(1) - 1).min(self.bars.len() - 2);
        let (b, end) = (&self.bars[i], self.bars[i + 1].tick);
        let len = if compound(b) { 720 } else { 480 };
        let start = b.tick + tick.saturating_sub(b.tick) / len * len;
        (start, len.min(end.saturating_sub(start)))
    }
    fn step(&self, cell: u32) -> u32 {
        if self.triplets.binary_search(&cell).is_ok() { 160 } else { 120 }
    }
    /// Nearest slot for `tick`, looked up in the cell that contains `probe`.
    fn snap(&self, tick: u32, probe: u32) -> u32 {
        let (start, len) = self.cell(probe);
        start + slot(tick.saturating_sub(start), self.step(start)).min(len)
    }
}
fn slot(t: u32, step: u32) -> u32 {
    (t + step / 2) / step * step
}

/// All chords of one hand, in order of `on`. Notes that merge into another one (same key, same slot) are left out.
pub(super) fn chords(song: &Song, hand: Hand) -> (Vec<Chord>, Vec<u32>) {
    let mut grid = Grid { bars: &song.bars, triplets: vec![] };
    let end = song.bars[song.bars.len() - 1].tick;
    const EARLY: u32 = 40; // a note this much before a beat still belongs to it
    let mut ids: Vec<NoteId> = (0..song.notes.len() as u32).filter(|&i| song.notes[i as usize].hand == hand && song.notes[i as usize].tick0 < end).collect();
    ids.sort_by_key(|&i| song.notes[i as usize].tick0);
    let at = |i: &NoteId| song.notes[*i as usize].tick0;
    let home = |g: &Grid, t: u32| g.cell((t + EARLY).min(end - 1));
    for c in ids.chunk_by(|a, b| home(&grid, at(a)).0 == home(&grid, at(b)).0).collect::<Vec<_>>() {
        let (start, len) = home(&grid, at(&c[0]));
        let t = |i| at(i).saturating_sub(start);
        let err = |step| c.iter().map(|i| t(i).abs_diff(slot(t(i), step))).sum::<u32>();
        // a lone note is written as part of a triplet only if it is exact
        if len == 480 && err(160) + 12 * (c.len() as u32) < err(120) && c.iter().any(|i| matches!(slot(t(i), 160), 160 | 320)) && (c.len() > 1 || err(160) < 6) {
            grid.triplets.push(start);
        }
    }
    struct Q {
        id: NoteId,
        key: u8,
        on: u32,
        off: u32,
        exact: bool, // the file says how long this note is written
    }
    let mut q: Vec<Q> = ids
        .iter()
        .map(|&id| {
            let n = &song.notes[id as usize];
            let probe = (n.tick0 + EARLY).min(end - 1);
            let on = grid.snap(n.tick0, probe).min(end - 1);
            let step = grid.step(grid.cell(on).0);
            let len = n.tick1.saturating_sub(n.tick0).clamp(1, 1 << 20);
            let t1 = n.tick1.clamp(on + 1, end.max(on + 1));
            let nearest = grid.snap(t1, t1 - 1);
            // a file that starts notes exactly also knows how long they are, or holds them for 90 to 100 % of it
            let values = [120, 160, 240, 320, 480, 720, 960, 1440, 1920];
            let written = if nearest == n.tick1 { Some(nearest) } else { values.into_iter().find(|v| v % step == 0 && len * 10 >= v * 9 && len <= *v).map(|v| on + v) };
            let written = written.filter(|_| n.tick0 == on);
            let off = written.unwrap_or(nearest).max(on + step).min(end);
            Q { id, key: n.key, on, off, exact: written.is_some() }
        })
        .collect();
    q.sort_by_key(|n| (n.on, n.key, std::cmp::Reverse(n.off)));
    q.dedup_by(|b, a| (a.on, a.key) == (b.on, b.key));
    let mut next = None;
    for i in (0..q.len()).rev() {
        if i + 1 < q.len() && q[i + 1].on > q[i].on {
            next = Some(q[i + 1].on);
        }
        let n = &mut q[i];
        if n.exact {
            continue;
        }
        match next {
            Some(x) if n.off > x && (n.off - x) * 2 <= x - n.on => n.off = x, // fingers overlap a little
            Some(x) if n.off < x && x - n.off <= n.off - n.on && x - n.on <= 1920 => n.off = x, // detached playing
            Some(x) if n.off >= x => {}
            // the last note before a long silence: a little short of the bar line means up to it
            _ => {
                let i = song.bars.partition_point(|b| b.tick < n.off).min(song.bars.len() - 1);
                if (song.bars[i].tick - n.off) * 2 <= n.off - n.on {
                    n.off = song.bars[i].tick;
                }
            }
        }
    }

    let mut out: Vec<Chord> = vec![];
    let mut last: [Option<usize>; 2] = [None; 2]; // newest chord of each voice
    for group in q.chunk_by(|a, b| a.on == b.on) {
        let on = group[0].on;
        let (low, high) = (group[0].off, group[group.len() - 1].off);
        let (a, b): (Vec<&Q>, Vec<&Q>) = group.iter().partition(|n| n.off == high);
        let notes = |v: &[&Q]| v.iter().map(|n| (n.key, n.id)).collect::<Vec<_>>();
        let top = |n: &[(u8, NoteId)]| n[n.len() - 1].0;
        let parts = if b.is_empty() {
            let busy = |v: usize| last[v].is_some_and(|l| out[l].off > on);
            let far = |v: usize| last[v].map_or(0, |l| top(&out[l].notes).abs_diff(group[group.len() - 1].key));
            let voice = if !busy(0) { 0 } else if !busy(1) { 1 } else { (far(1) < far(0)) as usize };
            vec![(voice, high, notes(&a))]
        } else {
            vec![(0, high, notes(&a)), (1, if low == high { b[0].off } else { low }, notes(&b))]
        };
        for (voice, off, notes) in parts {
            if let Some(l) = last[voice] {
                out[l].off = out[l].off.min(on);
            }
            last[voice] = Some(out.len());
            out.push(Chord { voice, on, off, notes });
        }
    }
    (out, grid.triplets)
}

/// How a bar divides: strongest positions first.
pub(super) struct Meter {
    levels: [u32; 5],
    pub compound: bool,
}
const VALUES: [u32; 9] = [2880, 1920, 1440, 960, 720, 480, 360, 240, 120];

impl Meter {
    pub fn new(b: &Bar, len: u32) -> Meter {
        let levels = match (b.num, b.den) {
            (4, 4) | (2, 2) => [1920, 960, 480, 240, 120],
            (12, 8) => [2880, 1440, 720, 240, 120],
            _ if compound(b) => [len, 720, 240, 120, 120],
            (_, 2) => [len, 960, 480, 240, 120],
            (_, 8) => [len, 240, 120, 120, 120],
            (_, 16) => [len, 120, 120, 120, 120],
            _ => [len, 480, 240, 120, 120],
        };
        Meter { levels: levels.map(|l| l.max(1)), compound: compound(b) }
    }
    /// The strongest level with a boundary at `x`.
    fn unit(&self, x: u32) -> u32 {
        *self.levels.iter().find(|&&l| x.is_multiple_of(l)).unwrap_or(&120)
    }
    fn inside(a: u32, d: u32) -> impl DoubleEndedIterator<Item = u32> {
        (a / 120 + 1..(a + d).div_ceil(120)).map(|i| i * 120)
    }
    pub fn note_ok(&self, a: u32, d: u32) -> bool {
        let s = self.unit(a);
        let crosses = |n: u32| a / n != (a + d - 1) / n;
        VALUES.contains(&d)
            && (d <= 2 * s || (d == 3 * s && (a + d).is_multiple_of(4 * s)))
            && Self::inside(a, d).all(|m| self.unit(m) <= 2 * s)
            && if self.compound { !crosses(720) || (a.is_multiple_of(720) && d.is_multiple_of(720)) } else { d >= 480 || !crosses(480) }
    }
    fn rest_ok(&self, a: u32, d: u32) -> bool {
        let level = matches!(d, 120 | 240 | 480 | 960 | 1920) || (self.compound && d == 720);
        (level && self.levels.contains(&d) && a.is_multiple_of(d)) || (self.compound && d == 480 && a.is_multiple_of(720))
    }
    /// Writes `[a, b)` (ticks in the bar) as as few readable values as possible: (start, value).
    pub fn emit(&self, a: u32, b: u32, rest: bool, out: &mut Vec<(u32, u32)>) {
        let ok = |a, d| if rest { self.rest_ok(a, d) } else { self.note_ok(a, d) };
        if ok(a, b - a) {
            return out.push((a, b - a));
        }
        let Some(u) = Self::inside(a, b - a).map(|m| self.unit(m)).max() else {
            // less than a sixteenth left, only in a bar cut off by a new time signature
            return if !rest { out.push((a, 120)) };
        };
        let cuts = || Self::inside(a, b - a).filter(|&m| self.unit(m) == u);
        let Some(m) = cuts().rev().find(|&m| ok(a, m - a)).or(cuts().next()) else { return };
        self.emit(a, m, rest, out);
        self.emit(m, b, rest, out);
    }
}

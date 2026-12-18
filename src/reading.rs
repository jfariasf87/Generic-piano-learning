//! "Read something new": an original 8-bar piece from a seed. Pure and deterministic.
use crate::model::{Draft, DraftNote, Hand, KeySig};
use crate::text::tf;

/// splitmix64. The order of the draws is part of the result: the same seed must always give the same piece.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let z = self.0;
        let z = (z ^ z >> 30).wrapping_mul(0xBF58476D1CE4E5B9);
        let z = (z ^ z >> 27).wrapping_mul(0x94D049BB133111EB);
        z ^ z >> 31
    }
    fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[(self.next() % items.len() as u64) as usize]
    }
    fn weighted<T: Copy>(&mut self, items: &[(T, u64)]) -> T {
        let mut r = self.next() % items.iter().map(|i| i.1).sum::<u64>();
        for &(v, w) in items {
            if r < w {
                return v;
            }
            r -= w;
        }
        unreachable!()
    }
}

/// Note lengths in ticks; negative = a rest. A cell fills one beat, or two if it is 960 long.
type Cell = &'static [i32];
const Q: Cell = &[480];
const H: Cell = &[960];
const E: Cell = &[240, 240];
const D: Cell = &[720, 240];
const R: Cell = &[-480];
const S: Cell = &[240, 120, 120];
const T: Cell = &[120, 120, 240];
const X: Cell = &[120, 120, 120, 120];
const SIX_EIGHT: [(Cell, u64); 4] = [(&[720], 4), (&[480, 240], 4), (&[240, 240, 240], 3), (&[240, 480], 1)];

/// (pitch class, sharps, minor). Level 4 uses the first 5, level 5 the first 8, level 6 the first 12, level 8 all.
const KEYS: [(i32, i8, bool); 16] = [
    (0, 0, false),
    (7, 1, false),
    (5, -1, false),
    (2, 2, false),
    (10, -2, false),
    (9, 0, true),
    (4, 1, true),
    (2, -1, true),
    (9, 3, false),
    (3, -3, false),
    (11, 2, true),
    (7, -2, true),
    (4, 4, false),
    (8, -4, false),
    (6, 3, true),
    (0, -3, true),
];
const METERS: [(u8, u8); 3] = [(4, 4), (3, 4), (6, 8)];
const MAJOR: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
const MINOR: [i32; 7] = [0, 2, 3, 5, 7, 8, 10];
/// Chord per bar (1 = tonic) and the level it starts at. The last one is for major keys only.
const PLANS: [(u8, [i32; 8]); 4] = [(1, [1, 1, 5, 5, 1, 4, 5, 1]), (1, [1, 4, 1, 5, 1, 4, 5, 1]), (4, [1, 6, 4, 5, 1, 6, 5, 1]), (5, [1, 4, 2, 5, 6, 4, 5, 1])];

#[derive(Clone, Copy, PartialEq)]
enum Left {
    Whole,
    Halves,
    Fifth,
    Quarters,
    Eighths,
    Triads,
}

struct Level {
    keys: usize,
    meters: usize,
    cells: &'static [(Cell, u64)],
    range: (i32, i32), // scale steps from the tonic
    leap: i32,
    left: &'static [Left],
    bpm: f64,
}
#[rustfmt::skip]
const LEVELS: [Level; 8] = {
    use Left::*;
    const C4: &[(Cell, u64)] = &[(Q, 5), (H, 2), (E, 4), (D, 2), (R, 1)];
    const C7: &[(Cell, u64)] = &[(Q, 4), (H, 1), (E, 5), (D, 3), (R, 1), (S, 2), (T, 2)];
    [
        Level { keys: 1, meters: 1, cells: &[(Q, 6), (H, 3)], range: (0, 4), leap: 1, left: &[], bpm: 60.0 },
        Level { keys: 3, meters: 1, cells: &[(Q, 6), (H, 3)], range: (0, 4), leap: 2, left: &[Whole], bpm: 66.0 },
        Level { keys: 3, meters: 2, cells: &[(Q, 5), (H, 2), (E, 3), (R, 1)], range: (0, 4), leap: 2, left: &[Whole, Halves], bpm: 72.0 },
        Level { keys: 5, meters: 2, cells: C4, range: (0, 7), leap: 3, left: &[Halves, Fifth], bpm: 76.0 },
        Level { keys: 8, meters: 2, cells: C4, range: (0, 7), leap: 4, left: &[Fifth, Quarters], bpm: 80.0 },
        Level { keys: 12, meters: 2, cells: &[(Q, 4), (H, 1), (E, 5), (D, 3), (R, 1)], range: (-1, 8), leap: 5, left: &[Quarters, Eighths], bpm: 84.0 },
        Level { keys: 12, meters: 3, cells: C7, range: (-1, 8), leap: 5, left: &[Eighths, Triads], bpm: 88.0 },
        Level { keys: 16, meters: 3, cells: &[(Q, 4), (H, 1), (E, 5), (D, 3), (R, 1), (S, 2), (T, 2), (X, 1)], range: (-1, 9), leap: 7, left: &[Quarters, Eighths, Triads], bpm: 92.0 },
    ]
};

/// One bar of melody rhythm before the cadences are put in.
fn rhythm(rng: &mut Rng, cells: &[(Cell, u64)], time: (u8, u8), first_bar: bool) -> Vec<Cell> {
    if time == (6, 8) {
        return vec![rng.weighted(&SIX_EIGHT), rng.weighted(&SIX_EIGHT)];
    }
    let (beats, mut beat, mut bar) = (time.0, 0, vec![]);
    while beat < beats {
        let fits = |c: Cell| match c {
            _ if c == H || c == D => beat + 2 <= beats && if beats == 4 { beat % 2 == 0 } else { beat == 0 },
            _ if c == R => bar.last() != Some(&R) && !(first_bar && beat == 0),
            _ => true,
        };
        let options: Vec<_> = cells.iter().copied().filter(|c| fits(c.0)).collect();
        let cell = rng.weighted(&options);
        beat += if cell == H || cell == D { 2 } else { 1 };
        bar.push(cell);
    }
    bar
}

/// `level` 1..=8. `attached`: usable keys, inclusive. The same arguments always give the same piece.
/// The caller turns it into a Song with `song::build`.
pub fn generate(seed: u64, level: u8, attached: (u8, u8)) -> Draft {
    let level = level.clamp(1, 8);
    let l = &LEVELS[level as usize - 1];
    let mut rng = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15).wrapping_add(level as u64));
    let (lo, hi) = (attached.0 as i32, attached.1 as i32);

    // Register: the left hand's roots lie in rw..rw + 12 and its highest note below `floor`.
    let both = !l.left.is_empty() && hi - lo >= 30;
    let rw = 40.clamp(lo, lo.max(hi - 35));
    // The right hand alone starts near middle C, or as high as a left half allows.
    let floor = if both { rw + 19 } else { 60.min(hi - 24).max(lo) };
    let (dlo, mut dhi) = l.range;
    let offset = |d: i32, minor: bool| 12 * d.div_euclid(7) + if minor { MINOR } else { MAJOR }[d.rem_euclid(7) as usize];
    let tonic_of = |pc: i32, minor: bool| {
        let lowest = floor - offset(dlo, minor);
        lowest + (pc - lowest).rem_euclid(12)
    };
    // Is step `d` still on the keyboard, also when a minor key raises its seventh?
    let reaches = |d: i32, pc: i32, minor: bool| tonic_of(pc, minor) + offset(d, minor) + minor as i32 <= hi;

    // Only keys that leave the melody at least five notes.
    let keys: Vec<_> = KEYS[..l.keys].iter().copied().filter(|&(pc, _, minor)| reaches(dlo + 4, pc, minor)).collect();
    let (pc, sharps, minor) = rng.of(&keys);
    let scale = if minor { MINOR } else { MAJOR };
    let tonic = tonic_of(pc, minor);
    while !reaches(dhi, pc, minor) {
        dhi -= 1;
    }
    let time = rng.of(&METERS[..l.meters]);
    let six = time == (6, 8);
    let bar_len = time.0 as i32 * 1920 / time.1 as i32;
    let plans: Vec<_> = PLANS.iter().enumerate().filter(|(i, p)| level >= p.0 && !(minor && *i == 3)).map(|(_, p)| p.1).collect();
    let plan = rng.of(&plans);
    let left = both.then(|| rng.of(l.left));

    // Minor keys raise the seventh step where the chord is V.
    let pitch = |d: i32, bar: usize| tonic + offset(d, minor) + (minor && plan[bar] == 5 && d.rem_euclid(7) == 6) as i32;

    // Draw rhythm and melody until no pitch comes four times in a row.
    let mut notes = loop {
        let mut bars: Vec<Vec<Cell>> = vec![];
        for b in 0..8 {
            let bar = match b {
                4 | 5 => bars[b - 4].clone(),
                7 => vec![if bar_len == 1920 { &[1920][..] } else { &[1440] }],
                _ => {
                    let mut bar = rhythm(&mut rng, l.cells, time, b == 0);
                    if b == 3 {
                        // the first phrase ends on a long note
                        match time {
                            (6, 8) => bar[1] = &[720],
                            (3, 4) => bar = vec![Q, H],
                            _ => {
                                let mut t = 0;
                                bar.retain(|c| {
                                    t += c.iter().map(|x| x.abs()).sum::<i32>();
                                    t <= 960
                                });
                                bar.push(H);
                            }
                        }
                    }
                    bar
                }
            };
            bars.push(bar);
        }

        // Melody, as scale steps `d` from the tonic.
        let mut notes: Vec<(DraftNote, i32, bool)> = vec![]; // with: step, on a strong beat?
        let mut steps: Vec<Vec<i32>> = vec![];
        let (mut last, mut last_move, mut run) = (None::<i32>, 0i32, 0);
        for (b, bar) in bars.iter().enumerate() {
            let (mut pos, mut line) = (0, vec![]);
            let values: Vec<i32> = bar.iter().copied().flatten().copied().collect();
            for (i, &len) in values.iter().enumerate() {
                if len < 0 {
                    pos -= len;
                    continue;
                }
                let strong = pos == 0 || time == (4, 4) && pos == 960 || six && pos == 720;
                let at_end = i == values.len() - 1;
                let in_chord = |v: i32| [0, 2, 4].contains(&(v - (plan[b] - 1)).rem_euclid(7));
                let d = match last {
                    None => rng.of(if dhi >= 4 { &[0, 2, 4] } else { &[0, 2] }),
                    Some(d) => {
                        let nearest = |ok: &dyn Fn(i32) -> bool| (dlo..=dhi).filter(|&v| ok(v)).min_by_key(|v| (v - d).abs()).unwrap_or(d);
                        let copied = if level <= 4 && (b == 4 || b == 5) { steps[b - 4].get(line.len()) } else { None };
                        if let Some(&c) = copied {
                            c
                        } else if b == 7 {
                            nearest(&|v| v.rem_euclid(7) == 0)
                        } else if b == 6 && at_end {
                            nearest(&|v| [1, 6].contains(&v.rem_euclid(7)))
                        } else if b == 3 && at_end {
                            nearest(&in_chord)
                        } else if strong {
                            let weight = |v: i32| match (v - d).abs() {
                                0 | 3 => 2,
                                1 => 6,
                                2 => 5,
                                _ => 1,
                            };
                            let ok = |v: &i32| in_chord(*v) && (v - d).abs() <= l.leap && !(*v == d && run >= 3);
                            let options: Vec<_> = (dlo..=dhi).filter(ok).map(|v| (v, weight(v))).collect();
                            if options.is_empty() { nearest(&in_chord) } else { rng.weighted(&options) }
                        } else {
                            let ok = |m: &i32| (dlo..=dhi).contains(&(d + m)) && !(m.abs() == 2 && l.leap < 2) && !(*m == 0 && run >= 3);
                            let weight = |m: i32| match m {
                                _ if last_move.abs() >= 3 && m == -last_move.signum() => 20, // after a leap, step back
                                -1 | 1 => if m * last_move > 0 { 9 } else { 6 },
                                _ => 2,
                            };
                            let options: Vec<_> = (-2..=2).filter(ok).map(|m| (d + m, weight(m))).collect();
                            rng.weighted(&options)
                        }
                    }
                };
                let moved = d - last.unwrap_or(d);
                run = if moved == 0 { run + 1 } else { 1 };
                last_move = if moved == 0 { last_move } else { moved };
                last = Some(d);
                line.push(d);
                let tick0 = (b as i32 * bar_len + pos) as u32;
                notes.push((DraftNote { tick0, tick1: tick0 + len as u32, key: pitch(d, b) as u8, vel: 80, hand: Hand::Right }, d, strong));
                pos += len;
            }
            steps.push(line);
        }
        if level == 8 {
            // An eighth before a strong beat may become the semitone below the note it leads to, if that is near.
            for i in 0..notes.len() - 1 {
                let (next, (n, d, _)) = (notes[i + 1], &mut notes[i]);
                let leads = n.tick1 - n.tick0 == 240 && n.tick0 % 480 == 240 && next.2 && next.0.key as i32 > floor;
                if leads && rng.next().is_multiple_of(6) && (*d - next.1).abs() <= 2 {
                    n.key = next.0.key - 1;
                }
            }
        }
        let melody: Vec<DraftNote> = notes.into_iter().map(|n| n.0).collect();
        if !melody.windows(4).any(|w| w.iter().all(|n| n.key == w[0].key)) {
            break melody;
        }
    };

    if let Some(pattern) = left {
        // Near the bottom of the piano, single notes can sit an octave-wide window higher: C2..B2, at most two ledger lines.
        let high = rw < 36 && matches!(pattern, Left::Whole | Left::Halves);
        let rw = if high { 36 } else { rw };
        for (b, chord) in plan.iter().enumerate() {
            let root = rw + (pc + scale[*chord as usize - 1] - rw).rem_euclid(12);
            let above = |k: i32| root + (pitch(chord - 1 + k, b) - root).rem_euclid(12);
            let (third, mut fifth) = (above(2), above(4));
            if high && fifth >= floor {
                fifth -= 12; // below the root instead of in the melody's range
            }
            let (one, two, triad) = ([root], [root, fifth], [root, third, fifth]);
            let single = |ks: &[i32]| ks.iter().map(|&k| vec![k]).collect::<Vec<_>>();
            let pattern = if b < 7 { pattern } else if level >= 4 && !high { Left::Fifth } else { Left::Whole };
            // equal slices of the bar, each with the keys that start there
            let slices = match (pattern, time.0) {
                (Left::Whole, _) | (Left::Halves, 3) => single(&one),
                (Left::Halves, _) | (Left::Quarters, 6) => single(&two),
                (Left::Fifth, _) => vec![two.to_vec()],
                (Left::Quarters, 4) => single(&[root, fifth, third, fifth]),
                (Left::Quarters, _) => single(&triad),
                (Left::Eighths, 4) => single(&[root, fifth, third, fifth, root, fifth, third, fifth]),
                (Left::Eighths, 6) => single(&[root, third, fifth, root, third, fifth]),
                (Left::Eighths, _) => single(&[root, fifth, third, fifth, third, fifth]),
                (Left::Triads, 3) => vec![triad.to_vec()],
                (Left::Triads, _) => vec![triad.to_vec(); 2],
            };
            let len = bar_len / slices.len() as i32;
            for (i, keys) in slices.iter().enumerate() {
                let tick0 = (b as i32 * bar_len + i as i32 * len) as u32;
                notes.extend(keys.iter().map(|&k| DraftNote { tick0, tick1: tick0 + len as u32, key: k as u8, vel: 64, hand: Hand::Left }));
            }
        }
    }
    Draft {
        title: tf("reading.piece", &[("level", &level)]),
        notes,
        bpm: l.bpm * if six { 1.5 } else { 1.0 },
        time,
        key: Some(KeySig { tick: 0, sharps, minor }),
    }
}

/// The level for the next piece: up after two results >= 0.9 in a row, down after one < 0.6.
pub fn next_level(level: u8, streak: &mut u8, accuracy: f32) -> u8 {
    *streak = if accuracy >= 0.9 { *streak + 1 } else { 0 };
    if *streak >= 2 {
        *streak = 0;
        return (level + 1).min(8);
    }
    if accuracy < 0.6 { level.saturating_sub(1).max(1) } else { level }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(att: (u8, u8), level: u8, seed: u64) -> String {
        let g = generate(seed, level, att);
        let k = g.key.unwrap();
        let notes: Vec<_> = g.notes.iter().map(|n| format!("{}-{}:{}:{}{}", n.tick0, n.tick1, n.key, n.vel, if n.hand == Hand::Left { 'L' } else { 'R' })).collect();
        format!("{att:?} {level} {seed} {} {} {:?} {:?} {}\n", k.sharps, k.minor as u8, g.time, g.bpm, notes.join(" "))
    }
    const RANGES: [(u8, u8); 3] = [(21, 108), (21, 64), (65, 108)];

    /// Expected values written by tools/reading_check.py, with register, level 8 neighbours
    /// and repeated pitches as in `generate`.
    #[test]
    fn same_as_the_reference() {
        assert_eq!(
            line((65, 108), 4, 6),
            "(65, 108) 4 6 -2 0 (4, 4) 76.0 0-240:94:80R 240-480:96:80R 480-720:98:80R 720-960:96:80R 960-1920:94:80R 1920-2400:98:80R 2880-3360:98:80R 3360-3840:99:80R 3840-4320:103:80R 4320-4560:101:80R 4560-4800:98:80R 4800-5280:94:80R 5280-5520:98:80R 5520-5760:99:80R 6240-6720:101:80R 6720-7680:101:80R 7680-7920:94:80R 7920-8160:96:80R 8160-8400:98:80R 8400-8640:96:80R 8640-9600:94:80R 9600-10080:98:80R 10560-11040:98:80R 11040-11520:99:80R 11520-12480:96:80R 12480-12960:96:80R 12960-13440:96:80R 13440-15360:94:80R 0-1920:70:64L 0-1920:77:64L 1920-3840:67:64L 1920-3840:74:64L 3840-5760:75:64L 3840-5760:82:64L 5760-7680:65:64L 5760-7680:72:64L 7680-9600:70:64L 7680-9600:77:64L 9600-11520:67:64L 9600-11520:74:64L 11520-13440:65:64L 11520-13440:72:64L 13440-15360:70:64L 13440-15360:77:64L\n"
        );
        // FNV-1a over 4824 pieces in this form
        let mut hash = 0xcbf29ce484222325u64;
        for (att, level) in RANGES.iter().flat_map(|&r| (1..=8).map(move |l| (r, l))) {
            for seed in (0..200).chain([(1 << 63) + 12345]) {
                line(att, level, seed).bytes().for_each(|b| hash = (hash ^ b as u64).wrapping_mul(0x100000001b3));
            }
        }
        assert_eq!(hash, 0x75bd34b744bde051);
    }

    #[test]
    fn musical_rules() {
        for (att, level) in RANGES.iter().flat_map(|&r| (1..=8).map(move |l| (r, l))) {
            for seed in 0..200 {
                let g = generate(seed, level, att);
                let key = g.key.unwrap();
                let tonic = (key.sharps as i32 * 7 + if key.minor { 9 } else { 0 }).rem_euclid(12);
                let scale = if key.minor { MINOR } else { MAJOR };
                let bar = g.time.0 as u32 * 1920 / g.time.1 as u32;
                let (left, right): (Vec<DraftNote>, Vec<DraftNote>) = g.notes.iter().partition(|n| n.hand == Hand::Left);
                let at = (att, level, seed);

                assert!(g.notes.iter().all(|n| (att.0..=att.1).contains(&n.key)), "{at:?}");
                assert_eq!(left.is_empty(), level == 1);
                assert!(left.iter().all(|l| right.iter().all(|r| l.key < r.key)), "{at:?}");
                assert_eq!(right.last().unwrap().key as i32 % 12, tonic, "{at:?}");
                for n in g.notes.iter().filter(|_| level < 8) {
                    let pc = (n.key as i32 - tonic).rem_euclid(12);
                    assert!(scale.contains(&pc) || key.minor && pc == 11, "{at:?}");
                }
                // Every bar is full: the left hand has no gaps, the right hand only quarter rests (two when one ends a bar
                // and one starts the next), and no note crosses a bar line.
                assert!(g.notes.iter().all(|n| n.tick0 / bar == (n.tick1 - 1) / bar && n.tick1 <= 8 * bar), "{at:?}");
                let mut end = 0;
                for n in &left {
                    assert!(n.tick0 == end || n.tick1 == end, "{at:?}");
                    end = n.tick1;
                }
                assert!(level == 1 || end == 8 * bar);
                let gaps = right.windows(2).map(|w| w[1].tick0 - w[0].tick1).chain([right[0].tick0, 8 * bar - right.last().unwrap().tick1]);
                assert!(gaps.into_iter().all(|g| g == 0 || (g == 480 || g == 960) && level >= 3), "{at:?}");

                let step = |k: u8| {
                    let p = k as i32 - tonic;
                    7 * p.div_euclid(12) + scale.iter().rposition(|&s| s <= p.rem_euclid(12)).unwrap() as i32
                };
                assert!(!right.windows(4).any(|w| w.iter().all(|n| n.key == w[0].key)), "{at:?}");
                let (low, high) = (right.iter().map(|n| n.key).min(), left.iter().map(|n| n.key).min());
                assert!(att != (21, 64) || low >= Some(48) && high.is_none_or(|k| k >= if level < 4 { 36 } else { 29 }), "{at:?}");
                for w in right.windows(2) {
                    // joins of phrases may leap further: the copy in bar 5 and the cadence notes of bars 4, 7 and 8
                    let cadence = w[1].tick0 == 4 * bar || [4, 7, 8].contains(&(w[1].tick1 / bar)) && w[1].tick1 % bar == 0;
                    let limit = LEVELS[level as usize - 1].leap;
                    assert!(cadence || (step(w[1].key) - step(w[0].key)).abs() <= limit, "{at:?}");
                }
            }
        }
        assert_ne!(generate(1, 5, (21, 108)).notes, generate(2, 5, (21, 108)).notes);
    }

    #[test]
    fn levels_move_with_results() {
        let (mut level, mut streak) = (3, 0);
        let mut next = |a| {
            level = next_level(level, &mut streak, a);
            level
        };
        assert_eq!([0.95, 0.9, 0.95, 0.8, 0.95, 0.59, 0.95, 1.0].map(&mut next), [3, 4, 4, 4, 4, 3, 3, 4]);
        assert_eq!((next_level(1, &mut 0, 0.1), next_level(8, &mut 1, 1.0)), (1, 8));
    }
}

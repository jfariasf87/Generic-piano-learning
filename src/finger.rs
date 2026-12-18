//! Finger numbers for any notes: dynamic programming per hand. Also the drawn hands' pose.
use crate::keys::{Keyboard, is_black};
use crate::model::*;
use std::collections::HashMap;

/// Semitones from finger a to finger b: possible, comfortable, relaxed (min), relaxed, comfortable, possible (max).
/// Rows: 1-2, 1-3, 1-4, 1-5, 2-3, 2-4, 2-5, 3-4, 3-5, 4-5.
const SPAN: [[i32; 6]; 10] = [
    [-5, -3, 1, 5, 8, 10],
    [-4, -2, 3, 7, 10, 12],
    [-3, -1, 5, 9, 12, 14],
    [-1, 1, 7, 10, 13, 15],
    [1, 1, 1, 2, 3, 5],
    [1, 1, 3, 4, 5, 7],
    [2, 2, 5, 6, 8, 10],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 3, 4, 5, 7],
    [1, 1, 1, 2, 3, 5],
];
fn row(a: u8, b: u8) -> &'static [i32; 6] {
    &SPAN[[0, 4, 7, 9][a as usize - 1] + (b - a) as usize - 1]
}
/// Where each finger lies in the five-finger position, semitones above the thumb.
const OFF: [i32; 5] = [0, 2, 4, 5, 7];
/// Most a thumb pass can cost for its distance, and what it costs on top, by the finger that crosses (2..=5).
const CAP: [i32; 4] = [6, 6, 8, 14];
const PASS: [i32; 4] = [8, 5, 5, 5];
/// Onsets this close (ticks) are one chord.
const CHORD: u32 = 30;
/// A silence this long (ticks) frees the hand.
const REST: u32 = PPQ;
/// A key played by the same finger this recently (ticks, a bar of 4/4) does not get its number again.
const FRESH: u32 = 1920;
/// The hand has moved when its position is this many semitones from where it was at the last printed number.
const MOVED: i32 = 3;
/// Fingers decided per event before the cheapest way is sought, None where it decides.
type Fixed = Vec<Option<[u8; 5]>>;
/// The widest a resting hand may be, in semitones.
const NINTH: i32 = 14;
/// What a crossing costs that a beginner is not taught, and the thumb twice in a row on different keys of one position.
const UNTAUGHT: i32 = 40;
const THUMBS: f64 = 15.0;
/// What it costs to play a figure otherwise than a teacher writes it, per event: enough to keep it, unless
/// a melody needs another finger to go on.
const FIGURE: f64 = 4.0;
/// How many events, summed over its searches, the choice between the fingers of recurring bars may go through:
/// a short piece is searched fully, a long one stays quick.
const SEARCHED: usize = 100_000;

/// A finger on a key. Left-hand keys are negated, so that finger numbers always rise with the key.
type At = (u8, i32);

/// Ordered by finger: (lower finger, higher finger, semitones from one to the other).
fn pair(x: At, y: At) -> (At, At, i32) {
    let (a, b) = if x.0 < y.0 { (x, y) } else { (y, x) };
    (a, b, b.1 - a.1)
}
fn span(a: u8, b: u8, s: i32) -> i32 {
    let [p0, c0, r0, r1, c1, p1] = *row(a, b);
    let out = |lo: i32, hi: i32| (lo - s).max(0) + (s - hi).max(0);
    (if a == 1 { 1 } else { 2 }) * out(r0, r1) + 2 * out(c0, c1) + 10 * out(p0, p1)
}
/// Where the thumb would lie in a five-finger position with this finger on this key.
fn position(x: At) -> i32 {
    x.1 - OFF[x.0 as usize - 1]
}
/// How far the hand's position moves, as a cost. Dearer than a weak finger, so that the hand
/// stays in a five-finger position: C down to G is 1-4 on the left, not 1-3.
fn shift(x: At, y: At) -> f64 {
    let d = (position(y) - position(x)).abs();
    (0.6 * d as f64).min(3.0)
}
fn step(x: At, y: At) -> f64 {
    if x.1 == y.1 {
        // Never worth it just to save a little on the way here: only what follows can call for another finger.
        return if x.0 == y.0 { 0.0 } else { 9.0 };
    }
    if x.0 == y.0 {
        return 8.0 + (y.1 - x.1).abs() as f64;
    }
    let (a, b, s) = pair(x, y);
    let mut c = span(a.0, b.0, s);
    if s < 0 && a.0 == 1 {
        let i = b.0 as usize - 2;
        c = c.min(CAP[i]) + PASS[i] + 2 * is_black(a.1.unsigned_abs() as u8) as i32;
    }
    // Only the thumb passes under 2, 3 or 4 (or they over it): no other crossing is taught to a beginner.
    if s < 0 && (a.0 != 1 || b.0 == 5) {
        c += UNTAUGHT;
    }
    c as f64 + shift(x, y)
}

/// The piano's first and last key for a hand, mirrored like its keys.
fn ends(hand: Hand) -> (i32, i32) {
    let Keyboard { lo, hi } = Keyboard::FULL;
    if hand == Hand::Right { (lo as i32, hi as i32) } else { (-(hi as i32), -(lo as i32)) }
}
/// With finger f (1..=5) on this key every other finger still has a white key of the piano to itself.
fn has_room(f: u8, key: i32, (lo, hi): (i32, i32)) -> bool {
    let whites = |r: std::ops::Range<i32>, n: usize| r.filter(|k| !is_black(k.unsigned_abs() as u8)).take(n).count() == n;
    whites(lo..key, f as usize - 1) && whites(key + 1..hi + 1, 5 - f as usize)
}

/// The notes one hand starts together, at most five, mirrored keys ascending.
#[derive(Clone, Copy)]
struct Event {
    tick: u32,
    end: u32,     // latest tick1
    low_end: u32, // tick1 of the first key
    n: usize,
    id: [NoteId; 5],
    key: [i32; 5],
}
impl Event {
    fn at(&self, fingers: &[u8], i: usize) -> At {
        (fingers[i], self.key[i])
    }
    fn inside(&self, fingers: &[u8], ends: (i32, i32)) -> f64 {
        let mut c = 0.0;
        for i in 0..self.n {
            let (f, k) = self.at(fingers, i);
            c += if has_room(f, k, ends) { 0.0 } else { 20.0 }; // the lowest A is for the left little finger
            let black = is_black(k.unsigned_abs() as u8);
            c += match f {
                1 if black => 4.0,
                4 => 0.5,
                5 => black as i32 as f64 + if self.n == 1 { 0.6 } else { 0.0 },
                _ => 0.0,
            };
            if i > 0 {
                let (g, s) = (fingers[i - 1], k - self.key[i - 1]);
                let r = row(g, f);
                // The last term only breaks ties: a fifth is 1-5, a triad 1-3-5.
                c += span(g, f, s) as f64 + 0.1 * (s as f64 - (r[2] + r[3]) as f64 / 2.0).abs();
            }
        }
        c
    }
    /// The hand rested before `next`.
    fn rest_before(&self, next: &Event) -> bool {
        next.tick >= self.end.saturating_add(REST)
    }
    /// The thumb plays this single short note and then a different one within a hand's reach.
    fn thumbs(&self, f1: &[u8], next: &Event, f2: &[u8]) -> bool {
        let (a, b) = (self.key[0], next.key[0]);
        self.n == 1 && next.n == 1 && f1[0] == 1 && f2[0] == 1 && a != b && (a - b).abs() <= 7 && self.end - self.tick < 960 && next.tick < self.end + 1920
    }
    fn to(&self, f1: &[u8], next: &Event, f2: &[u8]) -> f64 {
        let thumbs = if self.thumbs(f1, next, f2) { THUMBS } else { 0.0 };
        if self.rest_before(next) {
            return thumbs;
        }
        let (x, y) = (self.at(f1, 0), next.at(f2, 0));
        if self.low_end > next.tick + CHORD {
            // Held under the next notes: two voices in one hand.
            return if x.0 == y.0 { 30.0 } else { pair_cost(x, y) + shift(x, y) };
        }
        thumbs + (step(x, y) + step(self.at(f1, self.n - 1), next.at(f2, next.n - 1))) / 2.0
    }
}
fn pair_cost(x: At, y: At) -> f64 {
    let (a, b, s) = pair(x, y);
    span(a.0, b.0, s) as f64
}

/// Groups one hand's notes into events. Of more than five notes the lowest two and the highest three are kept.
fn events(notes: &[Note], hand: Hand) -> Vec<Event> {
    let mut out = vec![];
    let mut it = notes.iter().enumerate().filter(|(_, n)| n.hand == hand).peekable();
    let mut group: Vec<(i32, NoteId)> = vec![];
    while let Some(&(_, first)) = it.peek() {
        let tick = first.tick0;
        group.clear();
        while let Some((i, n)) = it.next_if(|(_, n)| n.tick0 - tick <= CHORD) {
            group.push((if hand == Hand::Left { -(n.key as i32) } else { n.key as i32 }, i as NoteId));
        }
        group.sort_unstable();
        let end = group.iter().map(|g| notes[g.1 as usize].tick1).max().unwrap_or(tick);
        if group.len() > 5 {
            group.drain(2..group.len() - 3);
        }
        let mut e = Event { tick, end, low_end: notes[group[0].1 as usize].tick1, n: group.len(), id: [0; 5], key: [0; 5] };
        for (i, &(k, id)) in group.iter().enumerate() {
            (e.key[i], e.id[i]) = (k, id);
        }
        out.push(e);
    }
    out
}

/// All rising choices of n fingers, in lexicographic order.
fn states(n: usize) -> Vec<[u8; 5]> {
    let mut v = vec![];
    for m in 1u8..32 {
        if m.count_ones() as usize == n {
            let (mut s, mut i) = ([0; 5], 0);
            for f in 1..=5 {
                if m & 1 << (f - 1) != 0 {
                    s[i] = f;
                    i += 1;
                }
            }
            v.push(s);
        }
    }
    v.sort_unstable();
    v
}

/// The key signature's seven pitch classes, as bits 0 (C) to 11 (B).
fn scale(key: KeySig) -> u16 {
    let tonic = (7 * key.sharps as i32).rem_euclid(12);
    [0, 2, 4, 5, 7, 9, 11].iter().fold(0, |m, d| m | 1 << ((tonic + d) % 12))
}
fn in_scale(scale: u16, key: u8) -> bool {
    scale & 1 << (key % 12) != 0
}
/// Scale steps from the bottom of MIDI to this key (a key off the scale counts as the step below it).
fn degree(scale: u16, key: u8) -> i32 {
    (key / 12) as i32 * 7 + (scale & ((1 << (key % 12)) - 1)).count_ones() as i32
}

/// A beginner's hand that starts with steps and small skips (not a broken chord) on the scale and stays within five
/// scale steps plays it all from one five-finger position: one finger per scale step, nothing moves. Returns, for each place the thumb could
/// take (in mirrored scale steps), the fingers of the events played in that position. Empty if the hand's first phrase
/// (up to its first rest) does not fit.
fn five_finger(ev: &[Event], key: KeySig, hand: Hand) -> Vec<Vec<[u8; 5]>> {
    let scale = scale(key);
    let step = |k: i32| if hand == Hand::Right { degree(scale, k as u8) } else { -degree(scale, k.unsigned_abs() as u8) };
    let (mut lo, mut hi, mut n) = (i32::MAX, i32::MIN, 0);
    for (i, e) in ev.iter().enumerate() {
        let keys = &e.key[..e.n];
        let (a, b) = (step(keys[0]), step(keys[e.n - 1]));
        let near = i == 0 || i > 3 || { let p = &ev[i - 1]; (a - step(p.key[0])).abs() <= 2 && (b - step(p.key[p.n - 1])).abs() <= 2 };
        let apart = keys.windows(2).all(|w| step(w[0]) < step(w[1])); // one finger per key
        if !near || !apart || !keys.iter().all(|k| in_scale(scale, k.unsigned_abs() as u8)) || hi.max(b) - lo.min(a) > 4 {
            break;
        }
        (lo, hi, n) = (lo.min(a), hi.max(b), i + 1);
    }
    let phrase = (1..ev.len()).find(|&i| ev[i - 1].rest_before(&ev[i])).unwrap_or(ev.len());
    if n < phrase {
        return vec![];
    }
    // The last note before the hand must leave the position may take another finger to get ready for the move.
    if n < ev.len() && !ev[n - 1].rest_before(&ev[n]) {
        n -= 1;
    }
    // On a tie the thumb takes the lowest note.
    (hi - 4..=lo).rev()
        .map(|thumb| {
            ev[..n].iter().map(|e| std::array::from_fn(|j| if j < e.n { (step(e.key[j]) - thumb + 1) as u8 } else { 0 })).collect()
        })
        .collect()
}

/// A teacher's fingers for the distinct keys of a figure (mirrored, ascending): a triad in any inversion within an
/// octave, with or without its lowest note on top again. Thumb and 5 take the outer keys. Of three, the middle key
/// takes 2 where the gap next to the thumb is a third and the other a fourth (right hand first inversion 1-2-5,
/// left hand second inversion 5-2-1), else 3. Of four, the key below 5 takes 4 where the gap to 5 is a third, else 3.
fn chord_fingers(keys: &[i32]) -> Option<Vec<u8>> {
    let gaps: Vec<i32> = keys.windows(2).map(|w| w[1] - w[0]).collect();
    let third = |g: i32| g == 3 || g == 4;
    let triad = |a: i32, b: i32| third(a) && (third(b) || b == 5) || a == 5 && third(b) || (a, b) == (3, 6) || (a, b) == (6, 3);
    match *gaps.as_slice() {
        [a, b] if triad(a, b) => Some(vec![1, if a <= 4 && b >= 5 { 2 } else { 3 }, 5]),
        [a, b, c] if a + b + c == 12 && triad(a, b) => Some(vec![1, 2, if c <= 4 { 4 } else { 3 }, 5]),
        _ => None,
    }
}

/// Fingers a teacher writes without thinking, per event, None where the cheapest way decides alone: the triad figures
/// of a bar (broken, Alberti or blocked, within an octave), and a blocked fifth to octave on thumb and 5.
/// A broken chord that runs on beyond the bar in the same direction is an arpeggio: the thumb passes, it is no figure.
/// Returns them as rules, and as wishes where a melody of three notes may need other fingers to go on.
fn figures(ev: &[Event], bar_of: &[usize]) -> (Fixed, Fixed) {
    let (mut fixed, mut wish) = (vec![None; ev.len()], vec![None; ev.len()]);
    let mut i = 0;
    while i < ev.len() {
        let end = i + bar_of[i..].iter().take_while(|&&b| b == bar_of[i]).count();
        let mut keys: Vec<i32> = ev[i..end].iter().flat_map(|e| e.key[..e.n].to_vec()).collect();
        keys.sort_unstable();
        keys.dedup();
        let line: Vec<i32> = ev[i..end].iter().map(|e| e.key[0]).collect();
        let single = ev[i..end].iter().all(|e| e.n == 1);
        let rising = line.windows(2).all(|w| w[0] < w[1]);
        let falling = line.windows(2).all(|w| w[0] > w[1]);
        let goes_on = |j: usize, k: usize| ev.get(j).zip(ev.get(k)).is_some_and(|(a, b)| !a.rest_before(b));
        let runs_on = single && line.len() >= 3 && (rising && (end < ev.len() && goes_on(end - 1, end) && ev[end].key[0] > keys[keys.len() - 1] || i > 0 && goes_on(i - 1, i) && ev[i - 1].key[0] < keys[0])
            || falling && (end < ev.len() && goes_on(end - 1, end) && ev[end].key[0] < keys[0] || i > 0 && goes_on(i - 1, i) && ev[i - 1].key[0] > keys[keys.len() - 1]));
        if let Some(fingers) = chord_fingers(&keys).filter(|_| !runs_on) {
            // Notes of one length one after the other are an accompaniment; anything else of three notes may be a melody.
            let even = ev[i..end].windows(2).all(|w| w[1].tick == w[0].end && w[1].end - w[1].tick == w[0].end - w[0].tick);
            let out = if single && end - i < 4 && !even { &mut wish } else { &mut fixed };
            for (e, f) in ev[i..end].iter().zip(&mut out[i..end]) {
                *f = Some(std::array::from_fn(|j| if j < e.n { fingers[keys.iter().position(|&k| k == e.key[j]).unwrap()] } else { 0 }));
            }
        }
        i = end;
    }
    for (e, f) in ev.iter().zip(&mut fixed) {
        if f.is_none() && e.n == 2 && (7..=12).contains(&(e.key[1] - e.key[0])) {
            *f = Some([1, 5, 0, 0, 0]);
        }
    }
    (fixed, wish)
}

/// The cheapest fingering of one hand's events, as state indices, and its cost.
/// Events with fingers in `fixed` must have those; other fingers than those in `prefer` cost `FIGURE`.
fn solve(ev: &[Event], table: &[Vec<[u8; 5]>; 6], ends: (i32, i32), fixed: &[Option<[u8; 5]>], prefer: &[Option<[u8; 5]>]) -> (f64, Vec<usize>) {
    // best[s]: cheapest way to play everything so far and end in state s; back: the state before it.
    let mut best = [0.0; 10];
    let mut back: Vec<[u8; 10]> = Vec::with_capacity(ev.len());
    for (i, e) in ev.iter().enumerate() {
        let (mut cost, mut from) = ([f64::INFINITY; 10], [0; 10]);
        for (s, f) in table[e.n].iter().enumerate() {
            if fixed[i].is_some_and(|x| x != *f) {
                continue;
            }
            if i == 0 {
                cost[s] = 0.0;
            } else {
                let prev = &ev[i - 1];
                for (p, g) in table[prev.n].iter().enumerate() {
                    let c = best[p] + prev.to(g, e, f);
                    if c < cost[s] {
                        (cost[s], from[s]) = (c, p as u8);
                    }
                }
            }
            cost[s] += e.inside(f, ends) + if prefer[i].is_some_and(|x| x != *f) { FIGURE } else { 0.0 };
        }
        best = cost;
        back.push(from);
    }
    let last = ev.last().map_or(1, |e| e.n);
    let mut s = (0..table[last].len()).fold(0, |m, i| if best[i] < best[m] { i } else { m });
    let total = best[s];
    let mut chosen = vec![0; ev.len()];
    for i in (0..ev.len()).rev() {
        chosen[i] = s;
        s = back[i][s] as usize;
    }
    (total, chosen)
}

/// Fills `finger` and `finger_print` of every note. Notes must be sorted by (tick0, key).
/// `key`: the key signature at the start; `bars`: the song's bars.
pub fn assign(notes: &mut [Note], key: KeySig, bars: &[Bar]) {
    for n in notes.iter_mut() {
        (n.finger, n.finger_print) = (0, false);
    }
    let table: [Vec<[u8; 5]>; 6] = std::array::from_fn(states);
    for hand in [Hand::Left, Hand::Right] {
        let ev = events(notes, hand);
        if ev.is_empty() {
            continue;
        }
        let bar_of: Vec<usize> = ev.iter().map(|e| bars.partition_point(|b| b.tick <= e.tick).saturating_sub(1)).collect();
        let (rules, prefer) = figures(&ev, &bar_of);
        let solve = |fixed: &[Option<[u8; 5]>]| solve(&ev, &table, ends(hand), fixed, &prefer);
        // A beginner's opening in one position, where it agrees with the figures.
        let tries = five_finger(&ev, key, hand).into_iter().filter_map(|t| {
            let mut f = rules.clone();
            for (x, y) in t.into_iter().zip(&mut f) {
                if y.is_some_and(|y| y != x) {
                    return None;
                }
                *y = Some(x);
            }
            Some(f)
        });
        let best = tries.map(|f| (solve(&f), f)).reduce(|m, x| if x.0 .0 < m.0 .0 { x } else { m });
        let ((_, first), mut fixed) = best.unwrap_or_else(|| (solve(&rules), rules));
        // The same figure again keeps its fingers: repeated at once within a bar, and the same bar anywhere.
        let finger = |k: usize| table[ev[k].n][first[k]];
        repeat_figures(&ev, &mut fixed, finger);
        let mut groups: HashMap<_, Vec<std::ops::Range<usize>>> = HashMap::new();
        let mut i = 0;
        while i < ev.len() {
            let end = i + bar_of[i..].iter().take_while(|&&b| b == bar_of[i]).count();
            let at = bars[bar_of[i]].tick;
            groups.entry(ev[i..end].iter().map(|e| (e.tick - at, e.end - e.tick, e.key)).collect::<Vec<_>>()).or_default().push(i..end);
            i = end;
        }
        let mut groups: Vec<_> = groups.into_values().filter(|g| g.len() > 1).collect();
        groups.sort_by_key(|g| g[0].start);
        // Fixing the fingers the path already takes changes nothing: no new search then.
        let mut chosen = if (0..ev.len()).all(|k| fixed[k].is_none_or(|f| f == finger(k))) { first.clone() } else { solve(&fixed).1 };
        // Each search goes over the whole piece: a long one gets fewer, then the first time a bar comes decides.
        let (mut searches, mut stale) = ((SEARCHED / ev.len()).max(4), false);
        for group in groups {
            // Each time the bar comes, the fingers it got there are a candidate for all of them; the cheapest wins.
            // Most bars come with the same fingers each time: one candidate, which the path already takes, needs no new search.
            let mut candidates: Vec<Vec<[u8; 5]>> = vec![];
            for r in &group {
                let fingers: Vec<_> = r.clone().map(|k| fixed[k].unwrap_or(table[ev[k].n][chosen[k]])).collect();
                if !candidates.contains(&fingers) {
                    candidates.push(fingers);
                }
            }
            let taken = |f: &Vec<[u8; 5]>| group.iter().all(|r| r.clone().zip(f).all(|(k, x)| table[ev[k].n][chosen[k]] == *x));
            let set = |fixed: &mut Fixed, fingers: &Vec<[u8; 5]>| {
                for r in &group {
                    for (k, &x) in r.clone().zip(fingers) {
                        fixed[k] = Some(x);
                    }
                }
            };
            if candidates.len() == 1 && taken(&candidates[0]) || searches < candidates.len() {
                stale |= !taken(&candidates[0]);
                set(&mut fixed, &candidates[0]);
                continue;
            }
            searches -= candidates.len();
            let mut best: Option<(f64, Fixed, Vec<usize>)> = None;
            for fingers in &candidates {
                let mut f = fixed.clone();
                set(&mut f, fingers);
                let (c, ch) = solve(&f);
                if best.as_ref().is_none_or(|b| c < b.0) {
                    best = Some((c, f, ch));
                }
            }
            (_, fixed, chosen) = best.unwrap();
        }
        if stale {
            chosen = solve(&fixed).1;
        }
        let fingers: Vec<_> = chosen.iter().zip(&ev).map(|(&c, e)| table[e.n][c]).collect();
        let sequence = sequence(&ev, &fingers, &bar_of, bars, scale(key));
        let mut home = 0; // the hand's position at the last number
        let mut last = [(0, 0); 128]; // per key: the finger that played it last, and when
        for (i, e) in ev.iter().enumerate() {
            let f = &fingers[i];
            let (low, high) = (position(e.at(f, 0)), position(e.at(f, e.n - 1)));
            // Printed where the hand moves, and where it has crept away from its last number; not where a sequence goes on.
            let print = !sequence[i] && (i == 0 || (low - home).abs().min((high - home).abs()) >= MOVED || {
                let prev = &ev[i - 1];
                let g = &table[prev.n][chosen[i - 1]];
                prev.rest_before(e) || moved(prev.at(g, 0), e.at(f, 0)) || moved(prev.at(g, prev.n - 1), e.at(f, e.n - 1))
            });
            if print {
                home = low;
            }
            for j in 0..e.n {
                let n = &mut notes[e.id[j] as usize];
                let seen = &mut last[n.key as usize & 127];
                // The same finger on the same key as a moment ago is no news.
                (n.finger, n.finger_print) = (f[j], print && !(seen.0 == f[j] && e.tick - seen.1 <= FRESH));
                *seen = (f[j], e.tick);
            }
        }
    }
}
/// Per event: it goes on a sequence, the figure just before with the same fingers and the same shape moved to
/// another place, so a teacher prints nothing. The figure is a bar of chords or a broken chord, or one chord; a rest
/// longer than a bar ends it. A melody moved is no sequence: there the thumb passes and is printed.
fn sequence(ev: &[Event], fingers: &[[u8; 5]], bar_of: &[usize], bars: &[Bar], scale: u16) -> Vec<bool> {
    // In scale steps: C-G-E-G and D-A-F-A are the same figure.
    let step = |k: i32| k.signum() * degree(scale, k.unsigned_abs() as u8);
    let shape = |r: std::ops::Range<usize>| -> Vec<_> {
        let (k0, t0) = (step(ev[r.start].key[0]), bars[bar_of[r.start]].tick);
        r.map(|k| (ev[k].tick - t0, ev[k].end - ev[k].tick, ev[k].key[..ev[k].n].iter().map(|&x| step(x) - k0).collect::<Vec<_>>(), fingers[k])).collect()
    };
    let close = |a: usize, b: usize| ev[b].tick.saturating_sub(ev[a].end) <= bars.get(bar_of[b] + 1).map_or(1920, |n| n.tick - bars[bar_of[b]].tick);
    let mut out = vec![false; ev.len()];
    let (mut i, mut prev) = (0, None);
    while i < ev.len() {
        let end = i + bar_of[i..].iter().take_while(|&&b| b == bar_of[i]).count();
        let figure = || {
            let mut keys: Vec<i32> = ev[i..end].iter().flat_map(|e| e.key[..e.n].to_vec()).collect();
            keys.sort_unstable();
            keys.dedup();
            ev[i..end].iter().any(|e| e.n > 1) || chord_fingers(&keys).is_some()
        };
        if prev.is_some_and(|p: std::ops::Range<usize>| bar_of[p.start] + 1 == bar_of[i] && close(p.end - 1, i) && shape(p) == shape(i..end)) && figure() {
            out[i..end].fill(true);
        }
        prev = Some(i..end);
        i = end;
    }
    for k in 1..ev.len() {
        let (a, b) = (&ev[k - 1], &ev[k]);
        let shape = |e: &Event| e.key[..e.n].iter().map(|&x| step(x) - step(e.key[0])).collect::<Vec<_>>();
        out[k] |= a.n > 1 && a.n == b.n && fingers[k - 1] == fingers[k] && shape(a) == shape(b) && close(k - 1, k);
    }
    out
}
/// A figure of two or more events, at most a bar long, that is repeated at once with the same keys and rhythm
/// keeps its fingers: the repeat is fixed to the fingers of the first time.
fn repeat_figures(ev: &[Event], fixed: &mut [Option<[u8; 5]>], finger: impl Fn(usize) -> [u8; 5]) {
    let same = |a: &Event, b: &Event, d: u32| a.key == b.key && a.n == b.n && b.tick - a.tick == d && b.end - b.tick == a.end - a.tick;
    let mut i = 2;
    while i < ev.len() {
        let mut lengths = (2..=i.min(ev.len() - i)).take_while(|n| ev[i].tick - ev[i - n].tick <= 1920);
        let figure = lengths.find(|n| (i..i + n).all(|k| same(&ev[k - n], &ev[k], ev[i].tick - ev[i - n].tick)));
        if let Some(n) = figure {
            for k in i - n..i {
                let f = fixed[k].unwrap_or_else(|| finger(k));
                if fixed[k + n].is_none_or(|g| g == f) {
                    (fixed[k], fixed[k + n]) = (Some(f), Some(f));
                }
            }
        }
        i += figure.unwrap_or(1);
    }
}
fn moved(x: At, y: At) -> bool {
    if x.0 == y.0 {
        return x.1 != y.1;
    }
    let (a, b, s) = pair(x, y);
    !(row(a.0, b.0)[2]..=row(a.0, b.0)[3]).contains(&s)
}

/// Where the five fingers of one hand rest. Index 0 = thumb.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub keys: [u8; 5],
    pub plays: [bool; 5],  // this finger presses one of the hand's very next notes (the chord to start with)
    pub marked: [bool; 5], // false: no sensible key for this resting finger; `keys` only keeps the drawn hand in order
}
/// The pose for the notes of `hand` from note index `from` on, in key signature `key`: fingers used soon sit on their keys,
/// the others rest on the neighbouring keys of the scale, never on a key another finger plays soon, and the hand never
/// spans more than a ninth. None if the hand has no more notes. Also None in the odd case that the five fingers do not fit on the piano side by side and in order.
pub fn pose(notes: &[Note], hand: Hand, from: usize, key: KeySig) -> Option<Pose> {
    let mut next = notes.get(from..)?.iter().filter(|n| n.hand == hand).peekable();
    let tick = next.peek()?.tick0;
    let mut keys = [None; 5];
    let mut plays = [false; 5];
    let mut taken = vec![];
    while let Some(n) = next.next_if(|n| n.tick0 - tick <= CHORD) {
        if n.finger > 0 {
            keys[n.finger as usize - 1] = Some(n.key);
            plays[n.finger as usize - 1] = true;
        }
        taken.push(n.key);
    }
    // From here on in mirrored keys (left hand negated): they rise with the finger.
    let sign = if hand == Hand::Right { 1 } else { -1 };
    let mut keys = keys.map(|k: Option<u8>| k.map(|k| sign * k as i32));
    for n in next.take(8).take_while(|n| !n.finger_print) {
        let (f, k) = (n.finger as i32 - 1, sign * n.key as i32);
        // A finger again on another key: the hand has moved on, though a sequence prints no number there.
        if f >= 0 && keys[f as usize].is_some_and(|p| p != k) {
            break;
        }
        taken.push(n.key);
        if f < 0 || keys[f as usize].is_some() {
            continue;
        }
        // Stop where the hand has moved on (not every move is printed): the key no longer lies between its neighbours,
        // with room for the fingers between, or is out of comfortable reach.
        let moved_on = |(g, p): (i32, &Option<i32>)| {
            p.is_some_and(|p| {
                let reach = row(f.min(g) as u8 + 1, f.max(g) as u8 + 1)[4];
                !((f - g).abs()..=reach).contains(&((f - g).signum() * (k - p)))
            })
        };
        let (low, high) = keys.iter().flatten().fold((k, k), |(a, b), &p| (a.min(p), b.max(p)));
        if (0..).zip(&keys).any(moved_on) || high - low > NINTH {
            taken.pop();
            break;
        }
        keys[f as usize] = Some(k);
    }
    let (placed, (lo, hi), scale) = (keys, ends(hand), scale(key));
    let mut marked = keys.map(|k| k.is_some());
    // Resting fingers, those next to a placed finger first: one free scale tone on from their nearest finger already
    // down, between their neighbours and within a ninth. Where there is none the finger stays unmarked.
    let near = |f: usize, keys: &[Option<i32>; 5]| (0..5).filter(|&g| keys[g].is_some()).min_by_key(|&g| g.abs_diff(f));
    let mut order: Vec<usize> = (0..5).filter(|&f| keys[f].is_none()).collect();
    order.sort_by_key(|&f| near(f, &placed).map(|g| g.abs_diff(f)));
    for f in order {
        let g = near(f, &keys)?;
        let dir = if f > g { 1 } else { -1 };
        let mut k = keys[g]? + dir;
        let free = |k: i32| in_scale(scale, k.unsigned_abs() as u8) && !taken.contains(&(k.unsigned_abs() as u8));
        while !free(k) && (lo..=hi).contains(&k) {
            k += dir;
        }
        let between = keys[..f].iter().flatten().all(|&p| p < k) && keys[f + 1..].iter().flatten().all(|&p| p > k);
        let (low, high) = keys.iter().flatten().fold((k, k), |(a, b), &p| (a.min(p), b.max(p)));
        if between && high - low <= NINTH && (lo..=hi).contains(&k) {
            (keys[f], marked[f]) = (Some(k), true);
        }
    }
    // An unmarked finger still needs a place in the drawn hand: next to its neighbour, in order.
    for f in (0..5).filter(|&f| keys[f].is_none() && keys[..f].iter().any(Option::is_some)).collect::<Vec<_>>() {
        keys[f] = keys[f - 1].map(|k| k + 1);
    }
    for f in (0..4).rev() {
        if keys[f].is_none() {
            keys[f] = keys[f + 1].map(|k| k - 1);
        }
    }
    let keys = keys.map(|k| k.unwrap_or(i32::MAX));
    let fits = keys.is_sorted_by(|a, b| a < b) && keys[0] >= lo && keys[4] <= hi;
    fits.then(|| Pose { keys: keys.map(|k| k.unsigned_abs() as u8), plays, marked })
}

#[cfg(test)]
mod tests {
    use super::*;
    const C: KeySig = KeySig { tick: 0, sharps: 0, minor: false };
    /// Bars of 4/4 over the notes.
    fn bars(notes: &[Note]) -> Vec<Bar> {
        let end = notes.iter().map(|n| n.tick1).max().unwrap_or(0);
        (0..=end.div_ceil(1920)).map(|i| Bar { tick: i * 1920, t: 0.0, num: 4, den: 4 }).collect()
    }

    /// (tick0, tick1, key) -> fingers of each note and P / . for printed, after `assign`.
    fn run(hand: Hand, notes: &[(u32, u32, u8)]) -> (Vec<Note>, String, String) {
        let mut v: Vec<Note> = notes
            .iter()
            .map(|&(tick0, tick1, key)| Note { t0: 0.0, t1: 0.0, tick0, tick1, key, vel: 80, hand, finger: 0, finger_print: false })
            .collect();
        let b = bars(&v);
        assign(&mut v, C, &b);
        let f = v.iter().map(|n| n.finger.to_string()).collect();
        let p = v.iter().map(|n| if n.finger_print { 'P' } else { '.' }).collect();
        (v, f, p)
    }
    fn line(hand: Hand, dur: u32, keys: &[u8]) -> (String, String) {
        let notes: Vec<_> = keys.iter().zip(0..).map(|(&k, i)| (i * dur, (i + 1) * dur, k)).collect();
        let (_, f, p) = run(hand, &notes);
        (f, p)
    }

    #[test]
    fn melodies() {
        let up = [60, 62, 64, 65, 67, 69, 71, 72];
        let down = [72, 71, 69, 67, 65, 64, 62, 60];
        let two = [60, 62, 64, 65, 67, 69, 71, 72, 74, 76, 77, 79, 81, 83, 84];
        let alberti = [48, 55, 52, 55, 48, 55, 52, 55];
        use Hand::*;
        let cases: [(&str, Hand, &[u8], &str, &str); 18] = [
            ("C up", Right, &up, "12312345", "P..P...."),
            ("C down", Right, &down, "54321321", "P....P.."),
            ("C up, left", Left, &up.map(|k| k - 12), "54321321", "P....P.."),
            ("two octaves", Right, &two, "123123412312345", "P..P...P..P...."),
            ("F major", Right, &[65, 67, 69, 70, 72, 74, 76, 77], "12341234", "P...P..."),
            ("F major, two octaves", Right, &[65, 67, 69, 70, 72, 74, 76, 77, 79, 81, 82, 84, 86, 88, 89], "123412312341234", "P...P..P...P..."),
            ("E major", Right, &[64, 66, 68, 69, 71, 73, 75, 76], "12312345", "P..P...."),
            ("G major, left", Left, &[43, 45, 47, 48, 50, 52, 54, 55], "54321321", "P....P.."),
            ("two octaves, left", Left, &two.map(|k| k - 24), "543214321321321", "P....P...P..P.."),
            ("Fur Elise", Right, &[76, 75, 76, 75, 76, 71, 74, 72, 69], "434341321", "P........"),
            ("repeated", Right, &[60, 60, 60, 60, 62, 62, 64], "1111223", "P......"),
            ("Alberti, left", Left, &alberti, "51315131", "P......."),
            ("five fingers, left", Left, &[48, 50, 52, 53, 55, 53, 52, 50, 48], "543212345", "P........"),
            ("C arpeggio", Right, &[60, 64, 67, 72, 76, 79, 84], "1241235", "P..P.PP"),
            ("C and G, left", Left, &[48, 43, 48, 43], "1414", "P..."),
            ("A minor arpeggio", Right, &[57, 60, 64, 69, 72, 76, 81], "1241235", "P..P.PP"),
            ("Ode, bars 1 to 3", Right, &[64, 64, 65, 67, 67, 65, 64, 62, 60, 60, 62, 64], "334554321123", "P..........."),
            ("bass jumps, left", Left, &[36, 43, 48, 43, 36, 43, 48, 43], "52125212", "PPP....."),
        ];
        for (name, hand, keys, fingers, print) in cases {
            assert_eq!(line(hand, 480, keys), (fingers.into(), print.into()), "{name}");
        }
    }
    #[test]
    fn chords_held_notes_and_rests() {
        use Hand::*;
        let chord = |hand, keys: &[u8]| run(hand, &keys.iter().map(|&k| (0, 480, k)).collect::<Vec<_>>()).1;
        assert_eq!(chord(Right, &[60, 64, 67]), "135");
        assert_eq!(chord(Left, &[48, 52, 55]), "531");
        assert_eq!(chord(Left, &[48, 55]), "51");
        assert_eq!(chord(Right, &[60, 72]), "15");
        assert_eq!(chord(Right, &[60, 62, 64, 65, 67]), "12345");
        assert_eq!(chord(Right, &[60, 62, 64, 65, 67, 69, 71]), "1200345");
        // a rest of two beats: the hand starts afresh
        let (_, f, p) = run(Right, &[(0, 480, 60), (480, 960, 62), (1920, 2400, 72), (2400, 2880, 74)]);
        assert_eq!((&*f, &*p), ("1212", "P.P."));
        // Prelude in C: C4 is still down when E4 comes
        let (_, f, p) = run(Left, &[(0, 960, 60), (120, 960, 64), (960, 1920, 60), (1080, 1920, 64)]);
        assert_eq!((&*f, &*p), ("3131", "P..."));
    }
    #[test]
    fn poses() {
        let scale: Vec<_> = [60, 62, 64, 65, 67].iter().zip(0..).map(|(&k, i)| (i * 480, i * 480 + 480, k)).collect();
        let (v, ..) = run(Hand::Right, &scale);
        assert_eq!(pose(&v, Hand::Right, 0, C), Some(Pose { keys: [60, 62, 64, 65, 67], plays: [true, false, false, false, false], marked: [true; 5] }));
        assert_eq!((pose(&v, Hand::Left, 0, C), pose(&v, Hand::Right, 5, C), pose(&v, Hand::Right, 9, C)), (None, None, None));
        let (v, ..) = run(Hand::Left, &[(0, 480, 48), (0, 480, 55)]);
        assert_eq!(pose(&v, Hand::Left, 0, C), Some(Pose { keys: [55, 53, 52, 50, 48], plays: [true, false, false, false, true], marked: [true; 5] }));
        let (v, ..) = run(Hand::Right, &[(0, 480, 60), (0, 480, 72)]);
        assert_eq!(pose(&v, Hand::Right, 0, C).unwrap().keys, [60, 62, 64, 71, 72]);
        // at the ends of the piano
        let alone = |hand, key| pose(&run(hand, &[(0, 480, key)]).0, hand, 0, C).unwrap().keys;
        assert_eq!((alone(Hand::Left, 21), alone(Hand::Left, 24)), ([28, 26, 24, 23, 21], [28, 26, 24, 23, 21]));
        assert_eq!((alone(Hand::Right, 21), alone(Hand::Right, 108)), ([21, 23, 24, 26, 28], [101, 103, 105, 107, 108]));
        for key in 21..=108 {
            alone(Hand::Left, key);
            alone(Hand::Right, key);
        }
        for s in crate::song::builtin() {
            for i in 0..s.notes.len() {
                for hand in [Hand::Left, Hand::Right] {
                    let Some(p) = pose(&s.notes, hand, i, C) else { continue };
                    let ordered = p.keys.is_sorted_by(|a, b| if hand == Hand::Right { a < b } else { a > b });
                    assert!(ordered && p.plays.contains(&true), "{} {i} {p:?}", s.title);
                }
            }
        }
        let first = |i: usize| pose(&crate::song::builtin()[i].notes, Hand::Left, 0, C).unwrap().keys;
        assert_eq!((first(0), first(1)), ([48, 47, 45, 43, 41], [64, 62, 60, 59, 57]));
    }
    #[test]
    fn beginners_stay_in_one_position() {
        // Level 3 in G major: the right hand plays G4 to D5 only, so 1 on G4 ... 5 on D5, and nothing moves.
        let s = crate::song::build(&crate::reading::generate(5, 3, (21, 108)));
        let key = s.key_sigs[0];
        let right: Vec<_> = s.notes.iter().filter(|n| n.hand == Hand::Right).map(|n| (n.key, n.finger)).collect();
        assert!(right.iter().all(|&(k, f)| k == [67, 69, 71, 72, 74][f as usize - 1]), "{right:?}");
        assert_eq!(pose(&s.notes, Hand::Right, 0, key), Some(Pose { keys: [67, 69, 71, 72, 74], plays: [false, false, false, false, true], marked: [true; 5] }));
        assert_eq!(pose(&s.notes, Hand::Left, 0, key).unwrap().keys, [50, 48, 47, 45, 43]);
        // Fingers that do not play rest on the scale: B flat in F major, F sharp in G major.
        let alone = |key, sharps| pose(&run(Hand::Right, &[(0, 480, key)]).0, Hand::Right, 0, KeySig { tick: 0, sharps, minor: false }).unwrap().keys;
        assert_eq!((alone(65, -1), alone(62, 1)), ([65, 67, 69, 70, 72], [62, 64, 66, 67, 69]));
    }
    /// Rules 2 to 4 over generated pieces: counts of what breaks them, per level.
    #[test]
    fn triads_as_a_teacher_writes_them() {
        let r = |keys: &[i32]| chord_fingers(keys).map(|f| f.iter().map(|d| d.to_string()).collect::<String>());
        // Right hand: root position, first and second inversion, and with the octave.
        assert_eq!(r(&[60, 64, 67]).as_deref(), Some("135"));
        assert_eq!(r(&[64, 67, 72]).as_deref(), Some("125"));
        assert_eq!(r(&[67, 72, 76]).as_deref(), Some("135"));
        assert_eq!(r(&[60, 64, 67, 72]).as_deref(), Some("1235"));
        // Left hand, read from the thumb down: C3 E3 G3 is 5-3-1, E3 G3 C4 5-3-1, G2 C3 E3 5-2-1.
        assert_eq!(r(&[-55, -52, -48]).as_deref(), Some("135"));
        assert_eq!(r(&[-60, -55, -52]).as_deref(), Some("135"));
        assert_eq!(r(&[-52, -48, -43]).as_deref(), Some("125"));
        assert_eq!(r(&[-60, -55, -52, -48]).as_deref(), Some("1245"));
        // Not a triad: a scale fragment, and wider than an octave.
        assert_eq!(r(&[60, 62, 64]), None);
        assert_eq!(r(&[60, 67, 76]), None);
        // Broken and blocked, in both hands.
        assert_eq!(line(Hand::Left, 240, &[48, 55, 52, 55, 48, 55, 52, 55]).0, "51315131");
        assert_eq!(line(Hand::Right, 240, &[60, 67, 64, 67, 60, 67, 64, 67]).0, "15351535");
        assert_eq!(line(Hand::Left, 480, &[48, 52, 55, 52]).0, "5313");
        assert_eq!(line(Hand::Right, 480, &[60, 64, 67, 64]).0, "1353");
        let (v, _, _) = run(Hand::Left, &[(0, 960, 48), (0, 960, 52), (0, 960, 55)]);
        assert_eq!(v.iter().map(|n| n.finger).collect::<Vec<_>>(), [5, 3, 1]);
    }

    /// The pieces the critic drew: E major at level 8 (bar 1 and bar 5 had other fingers), D major at level 6,
    /// and D minor at level 5, whose resting hand reached more than an octave.
    #[test]
    fn the_critics_pieces() {
        let piece = |seed, level| crate::song::build(&crate::reading::generate(seed, level, (21, 108)));
        let bar = |s: &Song, hand: Hand, b: usize| -> String {
            let (a, z) = (s.bars[b].tick, s.bars[b + 1].tick);
            s.notes.iter().filter(|n| n.hand == hand && (a..z).contains(&n.tick0)).map(|n| n.finger.to_string()).collect()
        };
        let s = piece(9, 8);
        for b in [0, 1, 4] {
            assert_eq!(bar(&s, Hand::Left, b), "5131", "E-B-G#-B in bar {}", b + 1);
        }
        assert_eq!(bar(&s, Hand::Left, 2), bar(&s, Hand::Left, 6));
        let s = piece(4, 6);
        for b in [0, 1, 4] {
            assert_eq!(bar(&s, Hand::Left, b), "5131", "D-A-F#-A in bar {}", b + 1);
        }
        for (seed, level) in [(9, 8), (4, 6), (2, 5)] {
            let s = piece(seed, level);
            let sc = scale(s.key_sigs[0]);
            for hand in [Hand::Left, Hand::Right] {
                let ev = events(&s.notes, hand);
                let f = |e: &Event| -> Vec<u8> { e.id[..e.n].iter().map(|&i| s.notes[i as usize].finger).collect() };
                assert!(ev.windows(2).all(|w| !w[0].thumbs(&f(&w[0]), &w[1], &f(&w[1]))), "{seed}:{level} {hand:?}");
                let p = pose(&s.notes, hand, 0, s.key_sigs[0]).unwrap();
                assert!(p.keys.iter().all(|&k| in_scale(sc, k)), "{seed}:{level} {hand:?} {p:?}");
                assert!(p.keys[4].abs_diff(p.keys[0]) <= NINTH as u8, "{seed}:{level} {hand:?} {p:?}");
            }
        }
    }

    #[test]
    fn the_thumb_once_and_repeated_notes_keep_their_finger() {
        // C D C E: not thumb, thumb.
        assert_eq!(line(Hand::Right, 480, &[60, 62, 60, 64, 65, 64, 62, 60]).0, "12134321");
        assert_eq!(line(Hand::Right, 480, &[64, 64, 65, 67, 67, 65, 64, 62]).0, "33455432");
        // At a beginner's level no finger passes over another but the thumb under 2 to 4.
        let (f, _) = line(Hand::Right, 480, &[60, 62, 64, 65, 67, 69, 71, 72]);
        assert!(f.as_bytes().windows(2).all(|w| w[1] > w[0] || w[1] == b'1'), "{f}");
    }

    /// The same figure with the same fingers moved elsewhere is printed the first time, and again where it changes.
    #[test]
    fn a_sequence_is_printed_once() {
        // Broken chords C-G-E-G, D-A-F-A, E-B-G-B, then C-E-G-C: the third bar goes on the sequence, the fourth breaks it.
        let keys = [48, 55, 52, 55, 50, 57, 53, 57, 52, 59, 55, 59, 48, 52, 55, 60];
        let (f, p) = line(Hand::Left, 480, &keys);
        assert_eq!(f, "5131513151315421");
        let bar = |b: usize| p[b * 4..b * 4 + 4].to_string();
        assert_eq!((bar(0), bar(1), bar(2)), ("P...".into(), "....".into(), "....".into()));
        assert!(bar(3).starts_with('P'), "{p}");
        // Fifths held a bar each, after a whole rest bar the numbers come back.
        let mut notes = vec![];
        for (b, root) in [(0, 50), (1, 43), (2, 50), (4, 45)] {
            notes.extend([(b * 1920, b * 1920 + 1440, root), (b * 1920, b * 1920 + 1440, root + 7)]);
        }
        let (_, f, p) = run(Hand::Left, &notes);
        assert_eq!((&*f, &*p), ("51515151", "PP....PP"));
        // The critic's piece in D minor: the left hand's fifths are numbered in bar 1 only.
        let s = crate::song::build(&crate::reading::generate(2, 5, (21, 108)));
        let printed: Vec<_> = s.notes.iter().filter(|n| n.hand == Hand::Left && n.finger_print).map(|n| (n.tick0 / 1440, n.finger)).collect();
        assert_eq!(printed, [(0, 5), (0, 1)]);
    }

    /// A long piece must not freeze the app: every bar recurs many times, as in a long MIDI file.
    #[test]
    fn a_long_piece_is_fingered_quickly() {
        let mut notes = vec![];
        for (i, piece) in (0..250u32).map(|i| (i, crate::song::build(&crate::reading::generate(i as u64 % 25, 4 + (i % 5) as u8, (21, 108))))) {
            notes.extend(piece.notes.iter().filter(|n| n.tick1 <= 8 * 1920).map(|n| Note { tick0: n.tick0 + i * 8 * 1920, tick1: n.tick1 + i * 8 * 1920, ..*n }));
        }
        notes.sort_by_key(|n| (n.tick0, n.key));
        let b = bars(&notes);
        let t = std::time::Instant::now();
        assign(&mut notes, C, &b);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        println!("{} notes, {} bars: {ms:.0} ms", notes.len(), b.len());
        // About 45 ms in release, 500 ms in a debug build; before the search was bounded it took seconds.
        let limit = if cfg!(debug_assertions) { 3000.0 } else { 300.0 };
        assert!(notes.len() > 15_000 && ms < limit, "{} notes, {ms:.0} ms", notes.len());
    }

    #[test]
    fn sweep_of_reading_pieces() {
        let mut total = [[0u32; 7]; 8]; // per level: figure, repeat bar, thumbs, crossing, changed repeat, outside scale, wide
        let mut unmarked = 0;
        for level in 1..=8u8 {
            for seed in 0..200 {
                for att in [(21, 108), (21, 64), (60, 108)] {
                    let s = crate::song::build(&crate::reading::generate(seed, level, att));
                    let c = &mut total[level as usize - 1];
                    let sc = scale(s.key_sigs[0]);
                    for hand in [Hand::Left, Hand::Right] {
                        let ev = events(&s.notes, hand);
                        let fingers = |e: &Event| -> Vec<u8> { e.id[..e.n].iter().map(|&i| s.notes[i as usize].finger).collect() };
                        let bar = |e: &Event| s.bar_at(s.tick_to_sec(e.tick as f64));
                        // 1: figures of four events or chords have the teacher's fingers
                        let mut bars: Vec<Vec<&Event>> = vec![vec![]; s.bars.len()];
                        for e in &ev {
                            bars[bar(e)].push(e);
                        }
                        for (b, list) in bars.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
                            let mut keys: Vec<i32> = list.iter().flat_map(|e| e.key[..e.n].to_vec()).collect();
                            keys.sort_unstable();
                            keys.dedup();
                            if let Some(want) = chord_fingers(&keys).filter(|_| list.len() >= 4 || list.iter().any(|e| e.n > 1)) {
                                let ok = list.iter().all(|e| (0..e.n).all(|j| s.notes[e.id[j] as usize].finger == want[keys.iter().position(|&k| k == e.key[j]).unwrap()]));
                                c[0] += !ok as u32;
                            }
                            // 2: the same bar again has the same fingers
                            let sig = |l: &Vec<&Event>, at: u32| l.iter().map(|e| (e.tick - at, e.end - e.tick, e.key)).collect::<Vec<_>>();
                            if let Some(first) = (0..b).find(|&a| sig(&bars[a], s.bars[a].tick) == sig(list, s.bars[b].tick)) {
                                c[1] += (bars[first].iter().map(|e| fingers(e)).collect::<Vec<_>>() != list.iter().map(|e| fingers(e)).collect::<Vec<_>>()) as u32;
                            }
                        }
                        // 3: no thumb twice on different keys, no crossing a beginner is not taught, repeated notes keep the finger
                        // Into a new figure the hand moves to a new position: that is no crossing and no changed finger.
                        let figure_bar = |b: usize| {
                            let mut keys: Vec<i32> = bars[b].iter().flat_map(|e| e.key[..e.n].to_vec()).collect();
                            keys.sort_unstable();
                            keys.dedup();
                            chord_fingers(&keys).is_some()
                        };
                        for (i, w) in ev.windows(2).enumerate().filter(|(_, w)| bar(&w[0]) == bar(&w[1]) || !figure_bar(bar(&w[1]))) {
                            let (a, b) = (&w[0], &w[1]);
                            // A repeated note may change finger to move the hand: one of the next notes lies outside the old position.
                            let old = a.key[0] - OFF[fingers(a)[0] as usize - 1];
                            let moves = ev[(i + 2).min(ev.len())..(i + 5).min(ev.len())].iter().any(|z| !(old - 1..=old + 8).contains(&z.key[0]));
                            let (f, g) = (fingers(a), fingers(b));
                            c[2] += a.thumbs(&f, b, &g) as u32;
                            if a.n == 1 && b.n == 1 && !a.rest_before(b) {
                                let (x, y) = ((f[0], a.key[0]), (g[0], b.key[0]));
                                let crossed = x.0 != y.0 && (y.0 > x.0) != (y.1 > x.1) && x.1 != y.1;
                                let taught = (x.0 == 1 || y.0 == 1) && x.0.max(y.0) <= 4;
                                c[3] += (crossed && !taught) as u32;
                                c[4] += (x.1 == y.1 && x.0 != y.0 && !moves) as u32;
                            }
                        }
                        // 4: the resting fingers of the start position are on the scale and the hand spans at most a ninth
                        if let Some(p) = pose(&s.notes, hand, 0, s.key_sigs[0]) {
                            let marked: Vec<u8> = (0..5).filter(|&f| p.marked[f]).map(|f| p.keys[f]).collect();
                            let played = |k: u8| s.notes.iter().any(|n| n.hand == hand && n.key == k && n.tick0 < 3840);
                            c[5] += (0..5).filter(|&f| p.marked[f] && !in_scale(sc, p.keys[f]) && !played(p.keys[f])).count() as u32;
                            c[6] += (marked.iter().max().unwrap() - marked.iter().min().unwrap() > NINTH as u8) as u32;
                            unmarked += p.marked.iter().filter(|m| !**m).count();
                        }
                    }
                }
            }
        }
        for (l, c) in total.iter().enumerate() {
            println!("level {}: figure {} repeated bar {} thumbs {} crossing {} changed repeat {} off the scale {} wider than a ninth {}", l + 1, c[0], c[1], c[2], c[3], c[4], c[5], c[6]);
        }
        println!("unmarked resting fingers: {unmarked}");
        assert!(total.iter().all(|c| c[0] == 0 && c[1] == 0 && c[2] == 0 && c[5] == 0 && c[6] == 0), "{total:?}");
        assert!(total[..4].iter().all(|c| c[3] == 0), "{total:?}");
    }
    #[test]
    fn anything_goes() {
        let mut x = 1u32;
        let mut rnd = |n| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 8) % n
        };
        let mut v: Vec<Note> = (0..10_000)
            .map(|_| {
                let (tick0, hand) = (rnd(200_000), if rnd(2) == 0 { Hand::Left } else { Hand::Right });
                Note { t0: 0.0, t1: 0.0, tick0, tick1: tick0 + 1 + rnd(4000), key: rnd(128) as u8, vel: 1, hand, finger: 9, finger_print: true }
            })
            .collect();
        v.sort_by_key(|n| (n.tick0, n.key));
        let t = std::time::Instant::now();
        let b = bars(&v);
        assign(&mut v, C, &b);
        println!("10,000 notes fingered in {:?}", t.elapsed());
        for hand in [Hand::Left, Hand::Right] {
            for e in events(&v, hand) {
                let f: Vec<_> = e.id[..e.n].iter().map(|&i| v[i as usize].finger).collect();
                assert!(f.iter().all(|f| (1..=5).contains(f)) && f.is_sorted_by(|a, b| a < b), "{f:?}");
            }
        }
        for i in 0..v.len() {
            for hand in [Hand::Left, Hand::Right] {
                let Some(p) = pose(&v, hand, i, C) else { continue };
                assert!(p.keys.iter().all(|k| (21..=108).contains(k)));
                assert!(p.keys.is_sorted_by(|a, b| if hand == Hand::Right { a < b } else { a > b }), "{p:?}");
            }
        }
        assign(&mut [], C, &[]);
    }
    #[test]
    fn a_number_is_printed_once_per_figure() {
        let prelude = &crate::song::builtin()[1];
        let printed = |bar: u32, hand| -> Vec<u8> {
            let here = |n: &&Note| n.tick0 / 1920 == bar - 1 && n.hand == hand && n.finger_print;
            prelude.notes.iter().filter(here).map(|n| n.key).collect()
        };
        assert_eq!((printed(13, Hand::Right), printed(15, Hand::Right), printed(21, Hand::Left)), (vec![62, 69], vec![60, 67], vec![41, 53]));
        // the hand drops by a fifth, though no single step is out of reach
        assert_eq!((printed(10, Hand::Left), printed(11, Hand::Left)), (vec![50], vec![]));
        let count = prelude.notes.iter().filter(|n| n.finger_print).count();
        assert!((35..=45).contains(&count), "{count}");
        // bar 11, left: the same figure twice, the same fingers twice
        let fingers: Vec<u8> = prelude.notes.iter().filter(|n| n.tick0 / 1920 == 10 && n.hand == Hand::Left).map(|n| n.finger).collect();
        assert_eq!(fingers, [2, 1, 2, 1]);
        // G3 was last the thumb's in bar 27: after more than a bar it is printed again
        assert_eq!((printed(29, Hand::Right), printed(30, Hand::Right)), (vec![55, 67], vec![]));
    }
    #[test]
    fn ode_to_joy_right_hand() {
        for s in &crate::song::builtin()[..1] {
            let bar = |b: u32| -> String { s.notes.iter().filter(|n| n.hand == Hand::Right && n.tick0 / 1920 == b - 1).map(|n| n.finger.to_string()).collect() };
            assert_eq!([1, 2, 3, 4].map(bar), ["3345", "5432", "1123", "322"]);
            assert_eq!([9, 10, 11, 12, 13].map(bar), ["2231", "23431", "23432", "131", "3345"]);
            // printed: the start, the way down to the low G, and the way back
            let printed: Vec<_> = s.notes.iter().filter(|n| n.hand == Hand::Right && n.finger_print).map(|n| (n.tick0 / 480, n.finger)).collect();
            assert_eq!(printed, [(0, 3), (45, 3), (46, 1), (48, 3)]);
        }
    }
}

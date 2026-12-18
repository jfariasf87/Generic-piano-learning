//! Grading: matches what was played against what the song expects. Pure logic, UI thread.
use crate::model::*;
use crate::text::{t, tf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mark {
    Auto,     // played by the app: other hand, or outside the attached keys
    Pending,  // expected from the player, not yet due / not yet judged
    Hit(i16), // milliseconds of real time, negative = early, positive = late
    Missed,
}
#[derive(Clone, Copy, Debug)]
pub struct Wrong {
    pub key: u8,
    pub pos: f64,     // song seconds
    pub octave: bool, // right note name, wrong octave
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub expected: u32, // judged notes: hit + missed
    pub hit: u32,
    pub perfect: u32, // |dt| <= PERFECT_MS
    pub early: u32,
    pub late: u32,
    pub missed: u32,
    pub wrong: u32,
    pub accuracy: f32,    // hit / (expected + wrong), 0 when nothing was judged
    pub mean_ms: f32,     // signed average of the hits: > 0 means the player drags
    pub mean_abs_ms: f32,
    pub best_streak: u32,
    pub lean_ms: f32, // median signed error: negative = ahead of the beat
}
/// Bars over which the player's own tempo changed by more than 5 %.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drift {
    pub from: u32, // bars, `to` exclusive
    pub to: u32,
    pub faster: bool,
}
/// What one hand did in one bar during the current traversal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub hit: u32,
    pub missed: u32,
    pub wrong: u32,
    pub sum_abs_ms: f32,
    pub sum_ms: f32,
    pub halted: f32, // seconds the song stood still in this bar (wait mode)
}
pub const PERFECT_MS: f64 = 80.0;
pub const WINDOW_MS: f64 = 250.0;
/// In wait mode a key opens the gate up to this early (`EARLY` of the audio thread's gate), so it must count here too.
const WAIT_WINDOW_MS: f64 = 300.0;
/// Song seconds within which notes belong to one chord, as in `Seq::compile`.
const CHORD: f64 = 0.035;

pub struct Practice {
    pub marks: Vec<Mark>, // one per Song note
    pub wrong: Vec<Wrong>,
    pub player: Player,
    pub wait: bool,
    pub speed: f32,
    from: f64,   // where the current run started: nothing before it is judged
    next: usize, // first note not yet finally judged
    tally: Vec<[Tally; 2]>, // per bar, [left, right]
    hits: Vec<(NoteId, i16)>, // in playing order, for lean and drift; none from wait mode
    // What crosses the seam of a loop: (key, song seconds relative to the loop's end).
    seam: f64,             // start of the loop whose pass was just closed
    tail: Vec<(u8, f64)>,  // notes still due at the end: pressing them late, in the next pass, is not wrong
    early: Vec<(u8, f64)>, // presses just before the end that were meant for the first notes of the next pass
}
impl Practice {
    pub fn new(song: &Song, player: Player, wait: bool, speed: f32) -> Practice {
        let mark = |n: &Note| if player.plays(n.hand, n.key) { Mark::Pending } else { Mark::Auto };
        Practice {
            marks: song.notes.iter().map(mark).collect(),
            wrong: vec![],
            player,
            wait,
            speed,
            from: 0.0,
            next: 0,
            tally: vec![Default::default(); song.bars.len() - 1],
            hits: vec![],
            seam: f64::NAN,
            tail: vec![],
            early: vec![],
        }
    }
    /// Settings changed mid-song: notes at or after `pos` are re-classified, earlier marks stay.
    pub fn configure(&mut self, song: &Song, player: Player, wait: bool, speed: f32, pos: f64) {
        (self.player, self.wait, self.speed) = (player, wait, speed);
        for (i, n) in song.notes.iter().enumerate() {
            let mine = player.plays(n.hand, n.key);
            match self.marks[i] {
                Mark::Auto if mine && n.t0 >= pos => self.marks[i] = Mark::Pending,
                Mark::Auto => {}
                // A note just passed and not judged yet is no longer asked for either.
                m if !mine && (n.t0 >= pos || m == Mark::Pending) => self.set(song, i, Mark::Auto),
                _ => {}
            }
        }
    }
    /// After a seek, loop wrap or restart: notes with t0 >= pos go back to Pending, wrong presses from pos on are dropped,
    /// tallies of the bar containing pos and of all later bars are cleared.
    /// The clock has usually moved on a little when this is called: just after a bar line means at the bar line.
    pub fn rewind(&mut self, song: &Song, pos: f64) {
        let bar = song.bar_at(pos);
        let pos = if (0.0..0.1).contains(&(pos - song.bars[bar].t)) { song.bars[bar].t } else { pos };
        self.from = pos;
        self.next = song.notes.partition_point(|n| n.t0 < pos);
        for m in self.marks[self.next..].iter_mut().filter(|m| **m != Mark::Auto) {
            *m = Mark::Pending;
        }
        self.wrong.retain(|w| w.pos < pos);
        self.hits.retain(|h| (h.0 as usize) < self.next);
        self.tally[bar..].fill(Default::default());
        if self.seam != pos {
            self.tail.clear();
            self.early.clear();
        }
        self.seam = f64::NAN;
    }
    /// Song seconds around a note in which a press can belong to it.
    /// How far from its time a press still counts for a note, in song seconds.
    pub fn window(&self) -> f64 {
        (if self.wait { WAIT_WINDOW_MS } else { WINDOW_MS }) / 1000.0 * self.speed as f64
    }
    /// The judged notes that a press at `pos` can belong to.
    fn near(&self, song: &Song, pos: f64) -> std::ops::Range<usize> {
        let w = self.window();
        let a = song.notes.partition_point(|n| n.t0 < (pos - w).max(self.from));
        a..song.notes.partition_point(|n| n.t0 <= pos + w).max(a)
    }
    /// The only place where a judged note changes its mark: keeps tallies and hits in step.
    fn set(&mut self, song: &Song, id: usize, mark: Mark) {
        let n = &song.notes[id];
        let t = &mut self.tally[song.bar_at(n.t0)][n.hand as usize];
        match self.marks[id] {
            Mark::Hit(ms) => {
                // (the tally may have been cleared since)
                if t.hit > 0 {
                    t.hit -= 1;
                    t.sum_ms -= ms as f32;
                    t.sum_abs_ms -= ms.abs() as f32;
                }
                if let Some(i) = self.hits.iter().rposition(|h| h.0 == id as NoteId) {
                    self.hits.remove(i);
                }
            }
            Mark::Missed => t.missed = t.missed.saturating_sub(1),
            _ => {}
        }
        match mark {
            Mark::Hit(ms) => {
                t.hit += 1;
                t.sum_ms += ms as f32;
                t.sum_abs_ms += ms.abs() as f32;
                if !self.wait {
                    self.hits.push((id as NoteId, ms));
                }
            }
            Mark::Missed => t.missed += 1,
            _ => {}
        }
        self.marks[id] = mark;
    }
    fn hit(&mut self, song: &Song, id: usize, pos: f64) {
        let ms = if self.wait { 0.0 } else { (pos - song.notes[id].t0) / self.speed as f64 * 1000.0 };
        self.set(song, id, Mark::Hit(ms.round() as i16));
    }
    /// A key press at song position `pos` (LiveEv::pos). `halted`: in wait mode the song stood at a chord, so only
    /// that chord's keys can be right (the engine ignores every other press too). Returns the matched note.
    pub fn key_down(&mut self, song: &Song, key: u8, pos: f64, halted: bool) -> Option<NoteId> {
        let near = self.near(song, pos);
        let same = |i: &usize| song.notes[*i].key == key;
        if self.wait && halted && pos >= self.from {
            let chord: Vec<usize> = self.awaited(song).collect();
            if let Some(&id) = chord.iter().find(|&&i| same(&i) && self.marks[i] == Mark::Pending) {
                // the same key written twice in the chord (both hands, doubled voices) is one press
                for i in chord.into_iter().filter(|i| same(i)) {
                    if self.marks[i] == Mark::Pending {
                        self.hit(song, i, pos);
                    }
                }
                return Some(id as NoteId);
            }
            if chord.iter().any(same) {
                return None; // struck again while looking for the other keys
            }
            return self.wrong_key(song, key, pos);
        }
        let away = |i: &usize| (song.notes[*i].t0 - pos).abs();
        let found = near
            .clone()
            .filter(|i| same(i) && self.marks[*i] == Mark::Pending)
            .min_by(|a, b| away(a).total_cmp(&away(b)));
        let last_hit = near.clone().rev().find(|i| same(i) && matches!(self.marks[*i], Mark::Hit(_)));
        // "Nearest" goes wrong when someone plays fast repeated notes evenly but late: each press takes the next note,
        // and the last one finds nothing left. So if a later note of this key is already taken, or none is free,
        // try to hand the presses out again in order.
        if let Some(last) = last_hit.filter(|&l| !self.wait && found.is_none_or(|f| f < l))
            && self.reassign(song, last, pos)
        {
            return Some(last as NoteId);
        }
        if let Some(id) = found {
            self.hit(song, id, pos);
            // The same key written twice at once (both hands, doubled voices) is one press.
            for i in near.filter(same) {
                if self.marks[i] == Mark::Pending && (song.notes[i].t0 - song.notes[id].t0).abs() <= CHORD {
                    self.hit(song, i, pos);
                }
            }
            return Some(id as NoteId);
        }
        // Not asked for. Left unpunished: anything during a count-in, the last note of the previous loop pass pressed late,
        // and in wait mode the keys of the chord that comes next (too early, or struck again while looking for the others).
        if pos < self.from {
            return None;
        }
        let w = self.window();
        if let Some(i) = self.tail.iter().position(|&(k, d)| k == key && pos - self.from - d <= w) {
            self.tail.remove(i);
            return None;
        }
        if self.wait && self.awaited(song).any(|i| song.notes[i].key == key) {
            return None;
        }
        self.wrong_key(song, key, pos)
    }
    fn wrong_key(&mut self, song: &Song, key: u8, pos: f64) -> Option<NoteId> {
        let octave = self.near(song, pos).any(|i| self.marks[i] == Mark::Pending && song.notes[i].key % 12 == key % 12);
        self.wrong.push(Wrong { key, pos, octave });
        let (bar, hand) = self.place(song, key, pos);
        self.tally[bar][hand as usize].wrong += 1;
        None
    }
    /// Gives the press at `pos` to note `last` and shifts the earlier presses of this key back by one note each,
    /// down to a note that has none. Changes nothing and returns false if that does not work out.
    fn reassign(&mut self, song: &Song, last: usize, pos: f64) -> bool {
        let w = self.window();
        let first = song.notes.partition_point(|n| n.t0 < self.from);
        let mut press = pos;
        let mut moves = vec![];
        for i in (first..=last).rev() {
            let n = &song.notes[i];
            if n.t0 < press - w {
                return false;
            }
            if n.key != song.notes[last].key || self.marks[i] == Mark::Auto {
                continue;
            }
            if n.t0 > press + w {
                return false;
            }
            moves.push((i, press));
            if let Mark::Hit(ms) = self.marks[i] {
                press = n.t0 + ms as f64 / 1000.0 * self.speed as f64;
            } else {
                for (i, press) in moves.into_iter().rev() {
                    self.hit(song, i, press);
                }
                return true;
            }
        }
        false
    }
    /// The notes of the first chord with a key still to be pressed, pressed ones included.
    fn awaited(&self, song: &Song) -> impl Iterator<Item = usize> {
        let first = (self.next..song.notes.len()).find(|&i| self.marks[i] == Mark::Pending);
        let t = first.map_or(f64::INFINITY, |i| song.notes[i].t0);
        let a = song.notes.partition_point(|n| n.t0 < t - CHORD);
        let b = song.notes.partition_point(|n| n.t0 <= t + CHORD);
        (a..b).filter(|&i| self.marks[i] != Mark::Auto)
    }
    /// The bar and hand a wrong press is charged to: those of the note it was most likely meant for.
    fn place(&self, song: &Song, key: u8, pos: f64) -> (usize, Hand) {
        let w = self.window();
        let bar = song.bar_at(pos);
        let far = |i: &usize| {
            let n = &song.notes[*i];
            n.key.abs_diff(key) as f64 + 12.0 * (n.t0 - pos).abs() / w
        };
        let best = |r: std::ops::Range<usize>| r.filter(|&i| self.marks[i] != Mark::Auto).min_by(|a, b| far(a).total_cmp(&far(b)));
        // In a place without notes: the bar of the press, and its note nearest in key.
        let in_bar = || {
            let a = song.notes.partition_point(|n| n.t0 < song.bars[bar].t);
            let r = a..song.notes.partition_point(|n| n.t0 < song.bars[bar + 1].t).max(a);
            r.filter(|&i| self.marks[i] != Mark::Auto).min_by_key(|&i| song.notes[i].key.abs_diff(key))
        };
        if let Some(i) = best(self.near(song, pos)) {
            return (song.bar_at(song.notes[i].t0), song.notes[i].hand);
        }
        let hand = match (in_bar(), self.player.left, self.player.right) {
            (Some(i), ..) => song.notes[i].hand,
            (_, true, false) => Hand::Left,
            (_, false, true) => Hand::Right,
            _ if key < 60 => Hand::Left,
            _ => Hand::Right,
        };
        (bar, hand)
    }
    /// Call once per frame with the current position: turns overdue Pending notes into Missed.
    pub fn advance(&mut self, song: &Song, pos: f64) {
        while let Some(n) = song.notes.get(self.next).filter(|n| n.t0 < pos - self.window()) {
            if self.marks[self.next] == Mark::Pending && !self.wait {
                match self.early.iter().position(|e| e.0 == n.key && self.from + e.1 >= n.t0 - self.window()) {
                    Some(i) => {
                        let (_, d) = self.early.remove(i);
                        self.hit(song, self.next, self.from + d);
                    }
                    None => self.set(song, self.next, Mark::Missed),
                }
            }
            self.next += 1;
        }
    }
    pub fn summary(&self) -> Summary {
        let mut s = Summary { wrong: self.wrong.len() as u32, ..Default::default() };
        let mut streak = 0;
        let mut all = vec![];
        for m in &self.marks {
            match *m {
                Mark::Hit(ms) => {
                    s.hit += 1;
                    streak += 1;
                    s.best_streak = s.best_streak.max(streak);
                    if (ms as f64).abs() <= PERFECT_MS {
                        s.perfect += 1;
                    } else if ms < 0 {
                        s.early += 1;
                    } else {
                        s.late += 1;
                    }
                    s.mean_ms += ms as f32;
                    s.mean_abs_ms += ms.abs() as f32;
                    all.push(ms);
                }
                Mark::Missed => {
                    s.missed += 1;
                    streak = 0;
                }
                _ => {}
            }
        }
        s.expected = s.hit + s.missed;
        // wrong keys count too: pressing every key would otherwise find every note
        s.accuracy = s.hit as f32 / (s.expected + s.wrong).max(1) as f32;
        s.mean_ms /= s.hit.max(1) as f32;
        s.mean_abs_ms /= s.hit.max(1) as f32;
        s.lean_ms = median(all);
        s
    }
    /// True when every note the person plays was judged: hit or missed, none skipped or left pending.
    pub fn whole(&self, song: &Song) -> bool {
        song.notes.iter().zip(&self.marks).all(|(n, m)| !self.player.plays(n.hand, n.key) || matches!(m, Mark::Hit(_) | Mark::Missed))
    }
    /// The bar where the take began when it was taken over in the middle: notes of the person's before it were not judged.
    pub fn taken_over_at(&self, song: &Song) -> Option<usize> {
        let first = self.marks.iter().position(|m| matches!(m, Mark::Hit(_) | Mark::Missed))?;
        song.notes[..first].iter().any(|n| self.player.plays(n.hand, n.key)).then(|| song.bar_at(song.notes[first].t0))
    }
    /// Wait mode: the song stood still for `dt` seconds at `pos`. Charged to the hands it is waiting for.
    pub fn waited(&mut self, song: &Song, pos: f64, dt: f64) {
        let mut hands = [false; 2];
        for i in self.awaited(song).filter(|&i| self.marks[i] == Mark::Pending) {
            hands[song.notes[i].hand as usize] = true;
        }
        for (t, waiting) in self.tally[song.bar_at(pos)].iter_mut().zip(hands) {
            t.halted += if waiting { dt as f32 } else { 0.0 };
        }
    }
    /// What happened in one bar since it was last rewound: [left, right].
    pub fn tally(&self, bar: usize) -> [Tally; 2] {
        self.tally[bar]
    }
    /// End of a loop pass over song seconds a..b: still-pending notes in it count as missed (not those in the last 80 ms).
    /// Returns the sum over the bars of a..b. Call before `rewind`.
    pub fn close_pass(&mut self, song: &Song, a: f64, b: f64) -> Pass {
        let (w, speed) = (self.window(), self.speed as f64);
        let sure = b - PERFECT_MS / 1000.0 * speed;
        let at = |t: f64| song.notes.partition_point(|n| n.t0 < t);
        (self.seam, self.tail, self.early) = (a, vec![], vec![]);
        for i in at(a.max(self.from))..at(b) {
            let n = &song.notes[i];
            if self.marks[i] == Mark::Pending {
                if n.t0 >= b - w {
                    self.tail.push((n.key, n.t0 - b));
                }
                if n.t0 < sure && !self.wait {
                    self.set(song, i, Mark::Missed);
                }
            }
        }
        // A press just before the end that belongs to the first notes of the next pass was not wrong.
        let opening: Vec<(u8, f64)> =
            (at(a)..at(a + w)).filter(|&i| self.marks[i] != Mark::Auto).map(|i| (song.notes[i].key, song.notes[i].t0 - a)).collect();
        let is_early = |key, pos: f64| pos < b && opening.iter().any(|&(k, d)| k == key && b - pos + d <= w);
        let (early, wrong) = std::mem::take(&mut self.wrong).into_iter().partition::<Vec<_>, _>(|x| is_early(x.key, x.pos));
        self.wrong = wrong;
        for x in early {
            let (bar, hand) = self.place(song, x.key, x.pos);
            let t = &mut self.tally[bar][hand as usize];
            t.wrong = t.wrong.saturating_sub(1);
            self.early.push((x.key, x.pos - b));
        }
        // The same when the bar after the loop begins with that key too and has taken the press.
        for i in at(b)..at(b + w) {
            let Mark::Hit(ms) = self.marks[i] else { continue };
            let (key, pos) = (song.notes[i].key, song.notes[i].t0 + ms as f64 / 1000.0 * speed);
            if is_early(key, pos) {
                self.early.push((key, pos - b));
            }
        }
        let mut p = Pass::default();
        let (mut abs, mut halted) = (0.0, 0.0f32);
        for (bar, hands) in song.bars.iter().zip(&self.tally).skip(song.bar_at(a)) {
            if bar.t >= b {
                break;
            }
            for t in hands {
                (p.hit, p.missed, p.wrong, abs) = (p.hit + t.hit, p.missed + t.missed, p.wrong + t.wrong, abs + t.sum_abs_ms);
            }
            halted += hands[0].halted.max(hands[1].halted); // one stop is charged to both hands when both are awaited
        }
        p.mean_abs_ms = abs / p.hit.max(1) as f32;
        p.hes = halted / p.hit.max(1) as f32;
        p
    }
    /// Median signed error of the last 16 hits in ms; None with fewer than 6 hits or in wait mode.
    pub fn lean_ms(&self) -> Option<f32> {
        let last = &self.hits[self.hits.len().saturating_sub(16)..];
        (last.len() >= 6 && !self.wait).then(|| median(last.iter().map(|h| h.1).collect()))
    }
    /// Runs of bars where the player sped up or slowed down. Empty in wait mode.
    pub fn drift(&self, song: &Song) -> Vec<Drift> {
        let mut out: Vec<Drift> = vec![];
        if self.wait {
            return out;
        }
        let bars = self.tally.len();
        let speed = self.speed as f64;
        let mut per_bar = vec![vec![]; bars];
        for &(id, ms) in &self.hits {
            let t = song.notes[id as usize].t0;
            per_bar[song.bar_at(t)].push((t / speed, ms as f64 / 1000.0));
        }
        let mut before = 0; // sign of the previous bar's drift
        for i in 0..bars {
            let len = (song.bars[i + 1].t - song.bars[i].t) / speed;
            let h: Vec<(f64, f64)> = per_bar[i..bars.min(i + 2)].concat();
            let span = h.iter().map(|p| p.0).fold(f64::MIN, f64::max) - h.iter().map(|p| p.0).fold(f64::MAX, f64::min);
            let mut sign = 0;
            if h.len() >= 4 && span >= len - 1e-9 {
                // Relative change of the player's own beat: the median slope between hits at least half a bar apart,
                // so that a single late note does not look like a change of tempo.
                let mut slopes: Vec<f64> = h
                    .iter()
                    .flat_map(|p| h.iter().filter(|q| q.0 - p.0 >= len / 2.0).map(|q| (q.1 - p.1) / (q.0 - p.0)))
                    .collect();
                slopes.sort_by(f64::total_cmp);
                let slope = slopes[slopes.len() / 2];
                sign = (slope > 0.05) as i32 - (slope < -0.05) as i32;
            }
            let to = bars.min(i + 2) as u32;
            match out.last_mut() {
                Some(d) if sign != 0 && sign == before => d.to = to,
                _ if sign != 0 => out.push(Drift { from: i as u32, to, faster: sign < 0 }),
                _ => {}
            }
            before = sign;
        }
        out
    }
    /// The one sentence for the review card: "Steady tempo", "You speed up in bars 9 to 12", "Your notes land about 60 ms early".
    pub fn timing_sentence(&self, song: &Song) -> String {
        if self.wait || self.hits.len() < 8 {
            return String::new();
        }
        // max_by_key keeps the last of equals
        if let Some(d) = self.drift(song).iter().rev().max_by_key(|d| d.to - d.from) {
            let key = match (d.faster, d.to - d.from) {
                (true, 2) => "timing.faster_two",
                (true, _) => "timing.faster",
                (false, 2) => "timing.slower_two",
                (false, _) => "timing.slower",
            };
            return tf(key, &[("from", &(d.from + 1)), ("to", &d.to)]);
        }
        let lean = median(self.hits.iter().map(|h| h.1).collect());
        if lean.abs() > 50.0 {
            return tf(if lean < 0.0 { "timing.early" } else { "timing.late" }, &[("ms", &((lean.abs() / 10.0).round() * 10.0))]);
        }
        t("timing.steady").into()
    }
    /// The keys missed most often, worst first, at most `n` (lit on the idle piano after a song).
    pub fn worst_keys(&self, song: &Song, n: usize) -> Vec<u8> {
        let mut missed = [0; 128];
        for (note, _) in song.notes.iter().zip(&self.marks).filter(|x| *x.1 == Mark::Missed) {
            missed[note.key as usize & 127] += 1;
        }
        let mut keys: Vec<u8> = (0..128).filter(|&k| missed[k as usize] >= 2).collect();
        keys.sort_by_key(|&k| std::cmp::Reverse(missed[k as usize]));
        keys.truncate(n);
        keys
    }
}
fn median(mut v: Vec<i16>) -> f32 {
    v.sort_unstable();
    match v.len() {
        0 => 0.0,
        n => (v[(n - 1) / 2] as f32 + v[n / 2] as f32) / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::build;

    const RIGHT: Player = Player { left: false, right: true, lo: 21, hi: 108 };
    const BOTH: Player = Player { left: true, ..RIGHT };
    /// (quarter, key, hand) at 120 bpm in 4/4: a quarter is 0.5 s, a bar 2 s.
    fn song(notes: &[(f64, u8, Hand)]) -> Song {
        let note = |&(q, key, hand): &(f64, u8, Hand)| {
            let tick0 = (q * 480.0) as u32;
            DraftNote { tick0, tick1: tick0 + 60, key, vel: 80, hand }
        };
        build(&Draft { title: String::new(), notes: notes.iter().map(note).collect(), bpm: 120.0, time: (4, 4), key: None })
    }
    fn melody(keys: &[u8], step: f64) -> Song {
        song(&(0..).zip(keys).map(|(i, &k)| (i as f64 * step, k, Hand::Right)).collect::<Vec<_>>())
    }
    fn start(s: &Song) -> Practice {
        Practice::new(s, BOTH, false, 1.0)
    }
    use Mark::*;

    #[test]
    fn matching() {
        let s = melody(&[60, 62, 64, 65], 1.0);
        let mut p = start(&s);
        assert_eq!(p.key_down(&s, 60, 0.05, false), Some(0));
        assert_eq!(p.key_down(&s, 62, 0.4, false), Some(1));
        assert_eq!(p.key_down(&s, 76, 1.0, false), None); // E5 instead of E4
        assert_eq!(p.key_down(&s, 61, 1.0, false), None);
        p.advance(&s, 1.2);
        assert_eq!(p.marks[2], Pending);
        p.advance(&s, 1.3);
        assert_eq!(p.marks, [Hit(50), Hit(-100), Missed, Pending]);
        assert_eq!(p.wrong.iter().map(|w| (w.key, w.octave)).collect::<Vec<_>>(), [(76, true), (61, false)]);
        let sum = p.summary();
        assert_eq!((sum.expected, sum.hit, sum.perfect, sum.early, sum.late, sum.missed, sum.wrong, sum.best_streak), (3, 2, 1, 1, 0, 1, 2, 2));
        assert_eq!((sum.accuracy, sum.mean_ms, sum.mean_abs_ms, sum.lean_ms), (2.0 / 5.0, -25.0, 75.0, -25.0)); // the 2 wrong keys count
        // half speed: the window is 250 ms of real time
        let mut p = Practice::new(&s, BOTH, false, 0.5);
        assert_eq!((p.key_down(&s, 60, 0.12, false), p.marks[0]), (Some(0), Hit(240)));
        assert_eq!(p.key_down(&s, 62, 0.37, false), None);
        assert_eq!(start(&melody(&[], 1.0)).summary().accuracy, 0.0);
    }
    #[test]
    fn repeated_notes() {
        let s = melody(&[60; 8], 0.25); // sixteenths, 125 ms apart
        for (late, speed) in [(0.0, 1.0), (0.06, 1.0), (0.09, 1.0), (0.11, 1.0), (-0.1, 1.0), (0.1, 0.5)] {
            let mut p = Practice::new(&s, BOTH, false, speed);
            for n in &s.notes {
                p.advance(&s, n.t0 + late);
                assert!(p.key_down(&s, 60, n.t0 + late, false).is_some());
            }
            p.advance(&s, 10.0);
            let sum = p.summary();
            assert_eq!((sum.hit, sum.missed, sum.wrong), (8, 0, 0), "{late}");
            let ms = late as f32 * 1000.0 / speed;
            assert!((sum.lean_ms - ms).abs() <= 2.0, "{late}: {:?}", p.marks);
            let t = p.tally(0)[1];
            assert!(t.hit == 8 && (t.sum_ms - 8.0 * ms).abs() < 16.0);
            // one press too many stays one too many
            p.key_down(&s, 60, s.notes[7].t0 + late + 0.05, false);
            assert_eq!((p.summary().hit, p.summary().wrong), (8, 1));
        }
        // a press left out is one miss, not more
        let mut p = start(&s);
        for n in s.notes.iter().skip(1) {
            p.key_down(&s, 60, n.t0, false);
        }
        p.advance(&s, 10.0);
        assert_eq!((p.summary().hit, p.summary().missed, p.summary().wrong), (7, 1, 0));
    }
    #[test]
    fn chords_and_unisons() {
        // a rolled chord, and middle C written for both hands at once
        let s = song(&[(0.0, 60, Hand::Left), (0.0, 60, Hand::Right), (0.0, 64, Hand::Right), (0.0, 67, Hand::Right)]);
        let mut p = start(&s);
        for (i, k) in [67, 60, 64].into_iter().enumerate() {
            p.key_down(&s, k, i as f64 * 0.04, false);
        }
        p.advance(&s, 1.0);
        assert_eq!((p.summary().hit, p.summary().missed, p.summary().wrong), (4, 0, 0));
    }
    #[test]
    fn tallies_and_rewinding() {
        let s = song(&[(0.0, 72, Hand::Right), (0.0, 48, Hand::Left), (4.0, 74, Hand::Right), (4.0, 50, Hand::Left), (8.0, 76, Hand::Right)]);
        let mut p = start(&s);
        for (k, t) in [(72, 0.0), (48, 0.02), (49, 0.5), (73, 1.9), (74, 2.0)] {
            p.key_down(&s, k, t, false);
        }
        p.advance(&s, 2.3);
        let count = |p: &Practice, bar: usize| p.tally(bar).map(|t| (t.hit, t.missed, t.wrong));
        assert_eq!(count(&p, 0), [(1, 0, 1), (1, 0, 0)]);
        assert_eq!(count(&p, 1), [(0, 1, 0), (1, 0, 1)]); // the wrong key just before the bar line was meant for bar 2
        // back to bar 2, the clock a moment past the bar line
        p.rewind(&s, 2.004);
        assert_eq!(count(&p, 0), [(1, 0, 1), (1, 0, 0)]);
        assert_eq!(count(&p, 1), [(0, 0, 0); 2]);
        assert_eq!(p.marks, [Hit(20), Hit(0), Pending, Pending, Pending]);
        // the count-in plays over bar 1 again: nothing there is judged
        assert_eq!((p.key_down(&s, 72, 1.0, false), p.key_down(&s, 48, 0.0, false)), (None, None));
        assert_eq!(p.wrong.len(), 2);
        assert_eq!(p.key_down(&s, 50, 1.9, false), Some(2));
        // skipping ahead does not count what was skipped as missed
        p.rewind(&s, 4.0);
        p.advance(&s, 9.0);
        assert_eq!((p.marks[3], p.marks[4]), (Pending, Missed));
        // the left hand is switched off: its notes are the app's
        let mut p = start(&s);
        p.key_down(&s, 48, 0.0, false);
        p.configure(&s, RIGHT, false, 1.0, 1.0);
        assert_eq!(p.marks, [Hit(0), Pending, Auto, Pending, Pending]);
        p.configure(&s, BOTH, false, 1.0, 1.0);
        assert_eq!(p.marks[2], Pending);
    }
    #[test]
    fn loop_passes() {
        // bar 1 is the loop; bar 2 begins with the same key as bar 1
        let s = melody(&[60, 62, 64, 65, 60, 62, 64, 65], 1.0);
        let mut p = start(&s);
        for (k, t) in [(60, 0.0), (64, 1.04)] {
            p.key_down(&s, k, t, false);
        }
        p.advance(&s, 1.6);
        // the first note of the next pass comes early; F4, due at 1.5, has not come yet
        p.key_down(&s, 60, 1.95, false);
        assert_eq!(p.close_pass(&s, 0.0, 2.0), Pass { hit: 2, missed: 2, wrong: 0, mean_abs_ms: 20.0, hes: 0.0 });
        p.rewind(&s, 0.003);
        p.advance(&s, 0.3);
        assert_eq!(p.marks[0], Hit(-50));
        // a last note a hair late: neither missed in one pass nor wrong in the next
        let s = melody(&[60, 62, 64, 65, 67, 69, 71, 72, 74, 76, 77, 79, 81, 83, 84, 86, 60], 0.25);
        let mut p = start(&s);
        s.notes[..14].iter().for_each(|n| assert!(p.key_down(&s, n.key, n.t0, false).is_some()));
        p.key_down(&s, 84, 1.75, false);
        let pass = p.close_pass(&s, 0.0, 1.9);
        assert_eq!((pass.hit, pass.missed, pass.wrong), (15, 0, 0));
        p.rewind(&s, 0.0);
        assert_eq!((p.key_down(&s, 86, 0.02, false), p.wrong.len()), (None, 0));
        assert_eq!((p.key_down(&s, 86, 0.03, false), p.wrong.len()), (None, 1));
    }
    #[test]
    fn a_waiting_song_takes_only_the_keys_of_its_chord() {
        // C4 E4 G4 as eighths. The song stands at C4 and the person presses E4: wrong, although E4 comes next.
        let s = song(&[(0.0, 60, Hand::Right), (0.25, 64, Hand::Right), (0.5, 67, Hand::Right)]);
        let mut p = Practice::new(&s, BOTH, true, 1.0);
        assert_eq!((p.key_down(&s, 64, 0.0, true), p.wrong.len()), (None, 1));
        assert_eq!(p.key_down(&s, 60, 0.0, true), Some(0));
        p.advance(&s, 0.25);
        // now it waits for E4, and E4 as asked is right
        assert_eq!((p.key_down(&s, 64, 0.25, true), p.marks[1], p.wrong.len()), (Some(1), Hit(0), 1));
        assert_eq!((p.whole(&s), p.taken_over_at(&s)), (false, None)); // G4 not played yet
        assert_eq!(p.key_down(&s, 67, 0.5, true), Some(2));
        assert!(p.whole(&s));
        // taken over at E4: C4 was never judged
        let mut q = Practice::new(&s, BOTH, true, 1.0);
        q.rewind(&s, 0.25);
        q.key_down(&s, 64, 0.25, true);
        q.key_down(&s, 67, 0.5, true);
        assert_eq!((q.whole(&s), q.taken_over_at(&s)), (false, Some(0)));
    }
    #[test]
    fn waiting() {
        let s = song(&[(0.0, 60, Hand::Right), (0.0, 64, Hand::Right), (4.0, 62, Hand::Right), (4.0, 43, Hand::Left)]);
        let mut p = Practice::new(&s, BOTH, true, 1.0);
        p.waited(&s, 0.0, 0.5);
        p.key_down(&s, 60, 0.0, false);
        p.key_down(&s, 60, 0.0, false); // struck again while looking for E4
        p.key_down(&s, 63, 0.0, false);
        p.key_down(&s, 64, 0.0, false);
        assert_eq!((p.marks[0], p.marks[1], p.wrong.len()), (Hit(0), Hit(0), 1));
        p.advance(&s, 1.9);
        p.key_down(&s, 43, 1.2, false); // the right key, but far too early: to be pressed again
        assert_eq!((p.wrong.len(), p.marks[2]), (1, Pending));
        assert_eq!(p.key_down(&s, 43, 1.72, false), Some(2)); // the gate takes it 280 ms early
        p.waited(&s, 2.0, 1.0);
        p.advance(&s, 60.0);
        assert!(!p.marks.contains(&Missed));
        assert_eq!((p.tally(0)[0].halted, p.tally(0)[1].halted, p.tally(1)[0].halted, p.tally(1)[1].halted), (0.0, 0.5, 0.0, 1.0));
        assert_eq!((p.lean_ms(), p.timing_sentence(&s)), (None, String::new()));
    }
    #[test]
    fn timing() {
        crate::text::with(crate::text::Lang::En, crate::text::Names::Letters, timing_in_english);
    }
    fn timing_in_english() {
        let s = melody(&[60, 62, 64, 65].repeat(8), 1.0); // 8 bars, 16 s
        let played = |error: &dyn Fn(f64) -> f64| {
            let mut p = start(&s);
            for n in &s.notes {
                assert!(p.key_down(&s, n.key, n.t0 + error(n.t0), false).is_some());
            }
            p
        };
        let p = played(&|_| -0.08);
        assert_eq!((p.lean_ms(), p.drift(&s).len()), (Some(-80.0), 0));
        assert_eq!(p.timing_sentence(&s), "Your notes land about 80 ms early");
        assert_eq!(played(&|t| if t == 5.0 { 0.2 } else { 0.01 }).timing_sentence(&s), "Steady tempo");
        // from second 8 on (bar 5) the player gains 60 ms every second, until the end of bar 6
        let rush = |t: f64| -0.06 * (t - 8.0).clamp(0.0, 4.0);
        let d = played(&rush).drift(&s);
        assert!(d.len() == 1 && d[0].faster && d[0].from.abs_diff(4) <= 1 && d[0].to.abs_diff(6) <= 1, "{d:?}");
        assert!(played(&rush).timing_sentence(&s).starts_with("You speed up in bars "));
        assert!(played(&|t| -rush(t)).timing_sentence(&s).starts_with("You slow down in bars "));
        let mut p = start(&s);
        p.advance(&s, 5.0);
        p.key_down(&s, 60, 5.95, false);
        assert_eq!((p.lean_ms(), p.worst_keys(&s, 2)), (None, vec![60, 62]));
    }
}

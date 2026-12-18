//! The practice loop: a pure state machine. The UI applies what it returns and reports every pass.
//! It runs on a `Plan` (bars, a starting tempo, a goal tempo, clean plays per tempo); "Practise my mistakes" is one way
//! to fill a plan in, and then goes on from passage to passage. Tempi are whole ♩ values, as the person types them.
use crate::model::{Mastery, Pass, start_speed, weakest};
use crate::text::tf;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Stay,                                            // same loop, same tempo
    Set { from: u32, to: u32, bpm: u32, up: bool }, // new loop (bars from..to, `to` exclusive) and/or tempo; `up`: say "Clean. Now at ♩ = 75"
    Done,                                            // the goal is reached (with "my mistakes": nothing is left): leave practice
}
/// What to practise. Bars are indices, `to` exclusive; tempi in quarter notes per minute.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Plan {
    pub from: u32,
    pub to: u32,
    pub start: u32, // the tempo to begin at
    pub goal: u32,  // the tempo to reach
    pub need: u8,   // clean plays at one tempo before the next one
    pub mistakes: bool, // filled in from the mistakes: once these bars are done, on to the next ones with mistakes
}
pub const NEED: u8 = 3;
pub const MOST_NEED: u8 = 9;
const HESITANT: f32 = 0.4; // wait mode: seconds of standing still per note above which a pass is not clean

impl Plan {
    /// The bars with mistakes that need practice most (`model::weakest`), from the tempo their level calls for up to
    /// `goal`. None when no bar needs it. `written`: the song's tempo as written.
    pub fn mistakes(mastery: &[Mastery], goal: u32, need: u8, written: f64) -> Option<Plan> {
        let (from, to) = weakest(mastery, &[])?;
        let start = start_bpm(level(mastery, from, to), written).min(goal);
        Some(Plan { from, to, start, goal, need, mistakes: true })
    }
    /// Kept sensible whatever was typed: bars inside the song (`bars` of them) and in order, the goal not below the
    /// start, at least one clean play.
    pub fn tidy(self, bars: u32) -> Plan {
        let from = self.from.min(bars.saturating_sub(1));
        let to = self.to.clamp(from + 1, bars.max(from + 1));
        Plan { from, to, start: self.start.max(1), goal: self.goal.max(self.start.max(1)), need: self.need.clamp(1, MOST_NEED), ..self }
    }
}
/// Mean level of bars from..to.
fn level(mastery: &[Mastery], from: u32, to: u32) -> f32 {
    let bars = &mastery[from as usize..to as usize];
    bars.iter().map(|m| m.level()).sum::<f32>() / bars.len().max(1) as f32
}
/// The tempo to begin practising bars of this mean level at (`model::start_speed` of the tempo as written), whole.
pub fn start_bpm(level: f32, written: f64) -> u32 {
    (start_speed(level) as f64 * written).round().max(1.0) as u32
}
/// One tempo up: to the next multiple of 5, as the + beside the tempo does (73 → 75 → 80).
fn up(bpm: u32) -> u32 {
    (bpm / 5 + 1) * 5
}
/// One tempo down: to the multiple of 5 below (73 → 70 → 65).
fn down(bpm: u32) -> u32 {
    bpm.saturating_sub(1) / 5 * 5
}

#[derive(Clone, PartialEq, Debug)]
pub struct Coach {
    pub plan: Plan,  // `from`, `to` and (with "my mistakes") `start`: of the passage being practised now
    pub bpm: u32,    // the tempo now
    pub clean: u8,   // clean plays so far at this tempo (the pips); the plan's `need`-th moves on
    written: f64,
    widened: bool,
    done: Vec<bool>, // bars finished in this session
}
impl Coach {
    /// Practises `plan` in a song of `bars` bars written at `written` ♩. The coach and the first `Step::Set` to apply.
    pub fn new(plan: Plan, bars: usize, written: f64) -> (Coach, Step) {
        let plan = plan.tidy(bars as u32);
        let mut c = Coach { plan, bpm: 0, clean: 0, written, widened: false, done: vec![false; bars] };
        let step = c.set(plan.start, false);
        (c, step)
    }
    /// "Practise my mistakes": passage after passage of `mastery`, each up to `goal`. None when no bar needs practice.
    pub fn mistakes(mastery: &[Mastery], goal: u32, need: u8, written: f64) -> Option<(Coach, Step)> {
        Plan::mistakes(mastery, goal, need, written).map(|plan| Coach::new(plan, mastery.len(), written))
    }
    /// One pass through the loop was played. `mastery` already includes it.
    pub fn pass(&mut self, p: Pass, mastery: &[Mastery]) -> Step {
        let errors = p.missed + p.wrong;
        if errors * 4 > p.hit + errors {
            self.clean = 0; // more than a quarter went wrong: a tempo down, not below 40 % of the written one
            let floor = ((0.4 * self.written).round() as u32).min(self.plan.start).max(1);
            return if self.bpm > floor { self.set(down(self.bpm).max(floor), false) } else { Step::Stay };
        }
        if p.hit == 0 || errors * 20 > p.hit || p.mean_abs_ms > 90.0 || p.hes > HESITANT {
            // not clean, not bad: the pips stay. One slip in 20 notes is still clean. When the song waits for the
            // person, every note is played in the end: only a pass without long stops is clean.
            return Step::Stay;
        }
        self.clean += 1;
        if self.clean < self.plan.need {
            return Step::Stay;
        }
        self.clean = 0;
        if self.bpm < self.plan.goal {
            // timing well inside the beat: two tempi up at once
            return self.set(if p.mean_abs_ms <= 50.0 { up(up(self.bpm)) } else { up(self.bpm) }, true);
        }
        if !self.plan.mistakes {
            return Step::Done; // the person's own bars, clean at the goal
        }
        let (a, b) = (self.plan.from as usize, self.plan.to as usize);
        if !self.widened && b - a < 5 {
            // Back into context: add one neighbouring bar, the weaker one.
            let level = |i: Option<usize>| i.and_then(|i| mastery.get(i)).filter(|m| **m != Mastery::Rest).map(|m| m.level());
            let (before, after) = (level(a.checked_sub(1)), level(Some(b)));
            if before.is_some() || after.is_some() {
                if after.is_none() || before.is_some_and(|x| x < after.unwrap()) { self.plan.from -= 1 } else { self.plan.to += 1 }
                self.widened = true;
                let half = (0.5 * self.written).round() as u32;
                return self.set(down(down(self.plan.goal)).max(half).min(self.plan.goal), false);
            }
        }
        self.done[a..b].fill(true);
        self.next_passage(mastery)
    }
    /// The goal or the clean plays changed while practising: kept from now on, the tempo no faster than the new goal.
    pub fn retune(&mut self, goal: u32, need: u8) -> Step {
        (self.plan.goal, self.plan.need) = (goal.max(self.plan.start), need.clamp(1, MOST_NEED));
        self.clean = self.clean.min(self.plan.need - 1);
        if self.bpm > self.plan.goal { self.set(self.plan.goal, false) } else { Step::Stay }
    }
    /// "Bars 10–12 at ♩ = 65", "Bar 7 at ♩ = 50" (shown 1-based, inclusive).
    /// The pips and "2 of 3 clean" come from `clean` and the plan's `need`.
    pub fn status(&self) -> String {
        let tempo = tf("tempo.bpm", &[("bpm", &self.bpm)]);
        if self.plan.to - self.plan.from == 1 {
            tf("coach.bar", &[("bar", &self.plan.to), ("tempo", &tempo)])
        } else {
            tf("coach.bars", &[("from", &(self.plan.from + 1)), ("to", &self.plan.to), ("tempo", &tempo)])
        }
    }

    fn next_passage(&mut self, mastery: &[Mastery]) -> Step {
        let Some((from, to)) = weakest(mastery, &self.done) else { return Step::Done };
        let start = start_bpm(level(mastery, from, to), self.written).min(self.plan.goal);
        (self.plan.from, self.plan.to, self.plan.start, self.widened) = (from, to, start, false);
        self.set(start, false)
    }
    fn set(&mut self, bpm: u32, up: bool) -> Step {
        self.bpm = bpm.min(self.plan.goal);
        Step::Set { from: self.plan.from, to: self.plan.to, bpm: self.bpm, up }
    }
}

/// One passage that needs practice: bars from..to (`to` exclusive) and the wrong and missed notes in it in this take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Trouble {
    pub from: u32,
    pub to: u32,
    pub mistakes: u32,
}
/// The bars of a take that need practice most, most first, at most `most` passages. Each grows like `model::weakest`
/// from the lowest bar that this take (`take`: its share of right notes per bar, Rest where nothing was judged) and the
/// saved records (`record`: mastery, this take included) put below the line, half each: a slip in a bar that has long
/// gone well weighs less than in one that keeps going wrong. Bars the take did not play are left out.
/// A passage that touches one found before joins it while the two together stay within 4 bars.
/// `mistakes`: wrong and missed notes per bar in this take.
pub fn trouble(take: &[Mastery], record: &[Mastery], mistakes: &[u32], most: usize) -> Vec<Trouble> {
    let both: Vec<Mastery> = take
        .iter()
        .zip(record)
        .map(|pair| match pair {
            (Mastery::Known(x), Mastery::Known(y)) => Mastery::Known((x + y) / 2.0),
            (Mastery::Known(x), _) => Mastery::Known(*x), // no record for these hands: this take alone
            _ => Mastery::Rest,
        })
        .collect();
    let mut skip = vec![false; both.len()];
    let mut out: Vec<Trouble> = vec![];
    while out.len() < most
        && let Some((a, b)) = weakest(&both, &skip)
    {
        skip[a as usize..b as usize].fill(true);
        let m = mistakes.get(a as usize..b as usize).map_or(0, |m| m.iter().sum());
        match out.iter_mut().find(|t| (t.to == a || t.from == b) && t.to.max(b) - t.from.min(a) <= 4) {
            Some(t) => (t.from, t.to, t.mistakes) = (t.from.min(a), t.to.max(b), t.mistakes + m),
            None => out.push(Trouble { from: a, to: b, mistakes: m }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn known(v: &[f32]) -> Vec<Mastery> {
        v.iter().map(|&x| Mastery::Known(x)).collect()
    }
    const CLEAN: Pass = Pass { hit: 20, missed: 1, wrong: 0, mean_abs_ms: 60.0, hes: 0.0 };
    const TIGHT: Pass = Pass { mean_abs_ms: 40.0, ..CLEAN };
    const SO_SO: Pass = Pass { hit: 20, missed: 2, wrong: 1, mean_abs_ms: 60.0, hes: 0.0 };
    const LOOSE: Pass = Pass { mean_abs_ms: 91.0, ..CLEAN };
    const BAD: Pass = Pass { hit: 8, missed: 2, wrong: 1, mean_abs_ms: 60.0, hes: 0.0 };

    #[test]
    fn one_passage() {
        crate::text::with(crate::text::Lang::En, crate::text::Names::Letters, one_passage_in_english);
        let (c, _) = Coach::mistakes(&known(&[0.9, 0.2]), 100, NEED, 100.0).unwrap();
        crate::text::with(crate::text::Lang::Es, crate::text::Names::Solfege, || assert_eq!(c.status(), "Compás 2 a ♩ = 55"));
    }
    fn one_passage_in_english() {
        let m = known(&[0.9, 0.95, 0.8, 0.6, 0.9, 0.9, 0.85, 0.7, 0.45, 0.15, 0.2, 0.1, 0.75, 0.6, 0.4, 0.35]);
        let (mut c, first) = Coach::mistakes(&m, 100, NEED, 100.0).unwrap();
        assert_eq!(first, Step::Set { from: 8, to: 12, bpm: 55, up: false });
        assert_eq!(c.status(), "Bars 9–12 at ♩ = 55");
        assert_eq!((c.pass(CLEAN, &m), c.pass(SO_SO, &m), c.pass(LOOSE, &m), c.pass(CLEAN, &m), c.clean), (Step::Stay, Step::Stay, Step::Stay, Step::Stay, 2));
        assert_eq!(c.pass(CLEAN, &m), Step::Set { from: 8, to: 12, bpm: 60, up: true });
        assert_eq!((c.pass(CLEAN, &m), c.clean), (Step::Stay, 1));
        assert_eq!((c.pass(BAD, &m), c.clean), (Step::Set { from: 8, to: 12, bpm: 55, up: false }, 0));
        for _ in 0..5 {
            c.pass(BAD, &m);
        }
        assert_eq!((c.bpm, c.pass(BAD, &m)), (40, Step::Stay));
        assert_eq!(c.pass(Pass::default(), &m), Step::Stay); // nothing played at all
        assert_eq!((c.pass(Pass { hes: 0.5, ..TIGHT }, &m), c.clean), (Step::Stay, 0)); // the song waited long: not clean
        assert_eq!((c.pass(TIGHT, &m), c.pass(TIGHT, &m)), (Step::Stay, Step::Stay));
        assert_eq!(c.pass(TIGHT, &m), Step::Set { from: 8, to: 12, bpm: 50, up: true });
    }

    #[test]
    fn widen_then_next_then_done() {
        crate::text::with(crate::text::Lang::En, crate::text::Names::Letters, widen_in_english);
    }
    fn widen_in_english() {
        let m = [known(&[0.9, 0.2, 0.7, 0.9]), vec![Mastery::Rest, Mastery::New]].concat();
        let (mut c, first) = Coach::mistakes(&m, 72, NEED, 120.0).unwrap();
        assert_eq!((first, c.status()), (Step::Set { from: 1, to: 2, bpm: 66, up: false }, "Bar 2 at ♩ = 66".into()));
        let mut three = || (0..3).map(|_| c.pass(TIGHT, &m)).last().unwrap();
        assert_eq!(three(), Step::Set { from: 1, to: 2, bpm: 72, up: true }); // never above the goal
        assert_eq!(three(), Step::Set { from: 1, to: 3, bpm: 65, up: false }); // bar 3 is weaker than bar 1; two tempi down
        assert_eq!(three(), Step::Set { from: 1, to: 3, bpm: 72, up: true });
        assert_eq!(three(), Step::Set { from: 5, to: 6, bpm: 72, up: false });
        assert_eq!(three(), Step::Done); // a rest on one side, the end on the other: no widening
        assert_eq!(Coach::mistakes(&known(&[0.9, 0.7]), 100, NEED, 100.0), None);
    }

    #[test]
    fn a_plan_runs_from_its_start_to_its_goal() {
        // Bars 3 to 5 of a song written at ♩ = 100: from ♩ = 62 to ♩ = 80, two clean plays at each tempo.
        let m = known(&[0.9; 8]); // nothing weak: the person's own choice needs no mistakes
        let plan = Plan { from: 2, to: 5, start: 62, goal: 80, need: 2, mistakes: false };
        let (mut c, first) = Coach::new(plan, 8, 100.0);
        assert_eq!((first, c.bpm, c.clean), (Step::Set { from: 2, to: 5, bpm: 62, up: false }, 62, 0));
        let mut two = |p: Pass| (0..2).map(|_| c.pass(p, &m)).collect::<Vec<_>>();
        assert_eq!(two(CLEAN), [Step::Stay, Step::Set { from: 2, to: 5, bpm: 65, up: true }]); // to the next multiple of 5
        assert_eq!(two(TIGHT), [Step::Stay, Step::Set { from: 2, to: 5, bpm: 75, up: true }]); // tight: two tempi
        assert_eq!(two(CLEAN), [Step::Stay, Step::Set { from: 2, to: 5, bpm: 80, up: true }]);
        assert_eq!(two(TIGHT), [Step::Stay, Step::Done]); // clean at the goal: done, no widening, no other bars
        // a bad pass goes down, never below the start when that is under 40 % of the written tempo
        let (mut c, _) = Coach::new(Plan { start: 30, goal: 50, ..plan }, 8, 100.0);
        assert_eq!((c.pass(BAD, &m), c.bpm), (Step::Stay, 30));
        // one clean play is enough when asked for; the goal and clean plays can change on the way
        let (mut c, _) = Coach::new(Plan { need: 1, ..plan }, 8, 100.0);
        assert_eq!(c.pass(CLEAN, &m), Step::Set { from: 2, to: 5, bpm: 65, up: true });
        assert_eq!(c.retune(60, 4), Step::Set { from: 2, to: 5, bpm: 62, up: false }); // a goal below the start: the start
        assert_eq!((c.plan.goal, c.plan.need, c.retune(90, 3)), (62, 4, Step::Stay));
        // whatever is typed: bars inside the song and in order, the goal not below the start
        let odd = Plan { from: 9, to: 3, start: 90, goal: 70, need: 0, mistakes: false }.tidy(8);
        assert_eq!((odd.from, odd.to, odd.start, odd.goal, odd.need), (7, 8, 90, 90, 1));
    }

    #[test]
    fn trouble_bars_are_ranked_from_this_take_and_the_records() {
        let (r, n) = (Mastery::Rest, Mastery::New);
        // this take: bars 10-12 went badly, bar 3 a little; bar 6 was not played in it
        let mut take = known(&[1.0, 1.0, 0.7, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.4, 0.2, 0.5, 1.0, 1.0, 1.0, 1.0]);
        take[5] = r;
        // the records: bar 15 has been very weak for days although it went well now, bar 6 is weak, bar 8 never played
        let mut record = known(&[0.9, 0.9, 0.8, 0.9, 0.9, 0.3, 0.9, 0.9, 0.5, 0.5, 0.5, 0.4, 0.9, 0.9, 0.2, 0.9]);
        record[7] = n;
        let mistakes = [0, 0, 1, 0, 0, 0, 0, 0, 0, 5, 6, 3, 0, 0, 0, 0];
        let t = trouble(&take, &record, &mistakes, 4);
        // bar 11 (0.35) first, grown over 12 and 10 (0.45); then bar 15 (0.6). Bar 3 (0.75) is fine, bar 6 not played.
        let found: Vec<(u32, u32, u32)> = t.iter().map(|t| (t.from, t.to, t.mistakes)).collect();
        assert_eq!(found, [(9, 12, 14), (14, 15, 0)]);
        assert_eq!(trouble(&take, &record, &mistakes, 1).len(), 1); // at most what is asked for
        // bar 9 below the line (0.6) but not low enough to grow into: it joins 10-12, four bars together at most
        record[8] = Mastery::Known(0.2);
        let t = trouble(&take, &record, &mistakes, 4);
        assert_eq!((t[0].from, t[0].to, t[0].mistakes, t.len()), (8, 12, 14, 2));
        // nothing weak, or nothing played: nothing to practise
        assert!(trouble(&known(&[1.0; 4]), &known(&[0.9; 4]), &[0; 4], 4).is_empty());
        assert!(trouble(&[r, r], &[n, r], &[0, 0], 4).is_empty());
    }
}

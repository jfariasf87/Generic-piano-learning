//! The written sustain pedal read as a pianist reads it: spans from down to up, and legato changes where the foot comes
//! up as a new harmony sounds and goes down again just after. Pure functions over `Song::pedal`, and `judge`, which
//! follows the player's own foot against them for the advanced mode. Practice, progress and the coach never read it.
use crate::model::*;

/// A lift shorter than this is not a lift: switch bounce, or a file's flutter.
const BOUNCE: f64 = 0.04;
/// Song seconds within which notes belong to one chord, as in `Seq::compile`.
const CHORD: f64 = 0.035;
/// How far from a lift the chord it belongs to may start, in song seconds.
const NEAR: f64 = 0.15;
/// More changes per beat than this, on average over the pedalled time, is continuous half-pedalling: played as written,
/// never followed.
const MOST_PER_BEAT: f64 = 2.0;

/// A legato change: the foot comes up at `up` and goes down again at `down`, within one beat.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Change {
    pub up: f64,
    pub down: f64,
}

/// The times the pedal is down, (from, to) in song seconds, in order and apart. Lifts shorter than `BOUNCE` are joined
/// over; a pedal still down at the end comes up at `len`.
pub fn spans(pedal: &[(f64, bool)], len: f64) -> Vec<(f64, f64)> {
    let mut sorted: Vec<(f64, bool)> = pedal.iter().filter(|p| p.0.is_finite()).copied().collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = vec![];
    let mut open: Option<f64> = None;
    for (t, down) in sorted {
        match (down, open) {
            (true, None) => match out.last() {
                Some(&(from, to)) if t - to < BOUNCE => {
                    out.pop();
                    open = Some(from);
                }
                _ => open = Some(t),
            },
            (false, Some(from)) => {
                out.push((from, t));
                open = None;
            }
            _ => {} // a press while down or a lift while up says nothing
        }
    }
    if let Some(from) = open {
        out.push((from, len.max(from)));
    }
    out.retain(|s| s.1 > s.0);
    out
}

/// One beat (a quarter note) of song time from `t`.
fn beat_after(song: &Song, t: f64) -> f64 {
    song.tick_to_sec(song.sec_to_tick(t) + PPQ as f64) - t
}

/// The legato changes of the written pedal: a span that begins within one beat after the previous one ends.
pub fn changes(song: &Song) -> Vec<Change> {
    let s = spans(&song.pedal, song.len);
    s.windows(2).filter(|w| w[1].0 - w[0].1 <= beat_after(song, w[0].1) + 1e-9).map(|w| Change { up: w[0].1, down: w[1].0 }).collect()
}

/// The chord written where the pedal comes up at a change: the notes that start together nearest the lift, within
/// `NEAR`. Empty when there is none (the change then has the lift's written time as its anchor).
pub fn anchor(song: &Song, c: &Change) -> Vec<NoteId> {
    let lo = song.notes.partition_point(|n| n.t0 < c.up - NEAR);
    let hi = song.notes.partition_point(|n| n.t0 <= c.up + NEAR);
    let Some(first) = (lo..hi).min_by(|&a, &b| (song.notes[a].t0 - c.up).abs().total_cmp(&(song.notes[b].t0 - c.up).abs())) else {
        return vec![];
    };
    // the chord's first note, then every note that starts with it
    let t = song.notes[first].t0;
    let start = (lo..=first).find(|&i| t - song.notes[i].t0 <= CHORD).unwrap_or(first);
    let t = song.notes[start].t0;
    (start..hi).filter(|&i| song.notes[i].t0 - t <= CHORD).map(|i| i as NoteId).collect()
}

/// Whether the written pedal can be followed: it has at least one change, and is not a flutter of more than two
/// changes per beat. A single press held to the end, or no pedal at all, is played as written but not followed.
pub fn present(song: &Song) -> bool {
    !changes(song).is_empty() && !flutter(song)
}

/// Whether the written pedal changes more than twice per beat on average over the pedalled time: a file's continuous
/// half-pedalling. It is played as written, but neither followed nor drawn in the score.
pub fn flutter(song: &Song) -> bool {
    let s = spans(&song.pedal, song.len);
    let (Some(first), Some(last)) = (s.first(), s.last()) else { return false };
    let beats = (song.sec_to_tick(last.1) - song.sec_to_tick(first.0)) / PPQ as f64;
    changes(song).len() as f64 > MOST_PER_BEAT * beats
}

/// The spans as the falling notes draw them, each with whether it begins a passage (true) or is the second half of a
/// legato change (false). Empty where the score draws no pedal either: none written, or a file's flutter. One pass
/// over the spans, as it is asked for every frame.
pub fn bands(song: &Song) -> Vec<(f64, f64, bool)> {
    let s = spans(&song.pedal, song.len);
    let joined: Vec<bool> = (0..s.len()).map(|i| i > 0 && s[i].0 - s[i - 1].1 <= beat_after(song, s[i - 1].1) + 1e-9).collect();
    let (Some(first), Some(last)) = (s.first(), s.last()) else { return vec![] };
    let beats = (song.sec_to_tick(last.1) - song.sec_to_tick(first.0)) / PPQ as f64;
    if joined.iter().filter(|&&j| j).count() as f64 > MOST_PER_BEAT * beats {
        return vec![]; // the same test as `flutter`
    }
    s.iter().zip(joined).map(|(&(a, b), j)| (a, b, !j)).collect()
}

// ---------------------------------------------------------------- following the player's foot

/// The windows for following the pedal, in real seconds at any practice tempo. Starting values from what is known of
/// legato pedalling (the foot comes up with the new chord and goes down again 0.1 to 0.25 s later), loose on purpose:
/// they are not fitted to any keyboard or player. Kept here, in one place.
pub const LIFT_BEFORE: f64 = 0.070; // a lift this far before the new chord is still on time
pub const LIFT_AFTER: f64 = 0.250; // ... and this far after it
pub const PRESS_WITHIN: f64 = 0.700; // the press after a change, counted from the new chord
pub const END_BEFORE: f64 = 0.300; // the lift at the end of a passage: from this far before the written lift ...
pub const END_AFTER: f64 = 0.500; // ... to this far after it
/// Pedal messages closer than this are one event: switch bounce.
pub const FOOT_BOUNCE: f64 = 0.030;
/// The same fault this many changes in a row gives the live hint.
pub const HINT_AFTER: u32 = 3;
/// How long after a change it is judged while playing, in real seconds: the press after it must have had its chance.
pub const SETTLE: f64 = 1.0;

/// A change of the player's sustain pedal: `pos` the song position heard then, `t` real seconds, `halted` as
/// `FootEv::halted`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Foot {
    pub down: bool,
    pub pos: f64,
    pub t: f64,
    pub halted: bool,
}
/// A note of the song the player hit: real seconds of the press and of the key's release (infinity while held).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hit {
    pub note: NoteId,
    pub t: f64,
    pub up: f64,
}
/// What went wrong with the foot at one place. In the order the review prefers when two are as frequent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    Held,      // not changed: the foot stayed down through the new chord
    Late,      // lifted late: the harmonies run together
    Early,     // lifted early: a gap before the chord
    DownLate,  // went down late: the chord was not caught
    NotLifted, // not lifted where the written pedal ends
    Up,        // no pedal where it is written
}
/// One judged place: a change (`change`), or the first press or the last lift of a pedalled passage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Verdict {
    pub at: f64, // song seconds
    pub bar: usize,
    pub change: bool,
    pub fault: Option<Fault>,
    pub lift: Option<f64>, // at a change: real seconds from the new chord to the lift, negative = before it
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judgement {
    pub verdicts: Vec<Verdict>, // in song order
}
impl Judgement {
    /// (changes on time, changes judged).
    pub fn changes(&self) -> (u32, u32) {
        let c = self.verdicts.iter().filter(|v| v.change);
        let all = c.clone().count() as u32;
        (c.filter(|v| v.fault.is_none()).count() as u32, all)
    }
    /// The one thing to say: the most frequent fault and the first and last bar it happened in. None when all was well.
    pub fn remark(&self) -> Option<(Fault, usize, usize)> {
        const ORDER: [Fault; 6] = [Fault::Held, Fault::Late, Fault::Early, Fault::DownLate, Fault::NotLifted, Fault::Up];
        let with = |f: Fault| self.verdicts.iter().filter(move |v| v.fault == Some(f));
        let most = ORDER.into_iter().max_by_key(|&f| (with(f).count(), std::cmp::Reverse(ORDER.iter().position(|&o| o == f))))?;
        let first = with(most).next()?.bar;
        Some((most, first, with(most).next_back()?.bar))
    }
}

/// Bounces out: two opposite messages closer than `FOOT_BOUNCE` vanish together, repeats say nothing. In time order.
fn clean(feet: &[Foot]) -> Vec<Foot> {
    let mut sorted = feet.to_vec();
    sorted.sort_by(|a, b| a.t.total_cmp(&b.t));
    let mut out: Vec<Foot> = vec![];
    for f in sorted {
        match out.last() {
            Some(l) if l.down != f.down && f.t - l.t < FOOT_BOUNCE => _ = out.pop(),
            Some(l) if l.down == f.down => {}
            None if !f.down => {} // up at the start says nothing
            _ => out.push(f),
        }
    }
    out
}

/// Follows the player's foot against the written pedal over the song seconds `from..to` of one traversal.
/// `feet` and `hits` are those of the traversal, `speed` the practice speed. Places later than `settle` real seconds
/// before `to` are left for later (0 once the take is over). Only for songs whose pedal is `present`.
///
/// A change is timed against the player's own chord where the pedal comes up: the press of the first of its notes they
/// hit; otherwise (the app's hand, or missed) against the written time. So a chord played late with a correct change
/// is correct pedalling, and "Wait for me" works: a lift while the song stands at the app's chord is never late.
/// At `from` (a loop pass, a take begun midway) the first press counts as the start of a passage.
pub fn judge(song: &Song, (from, to): (f64, f64), feet: &[Foot], hits: &[Hit], speed: f64, settle: f64) -> Judgement {
    const EPS: f64 = 1e-6;
    let mut out = Judgement::default();
    if !present(song) {
        return out;
    }
    let speed = speed.max(0.1);
    let last = to - settle * speed;
    let feet = clean(feet);
    let s = spans(&song.pedal, song.len);
    let joined: Vec<bool> = (0..s.len()).map(|i| i > 0 && s[i].0 - s[i - 1].1 <= beat_after(song, s[i - 1].1) + 1e-9).collect();
    let music_end = song.notes.iter().map(|n| n.t1).fold(0.0, f64::max);
    // the foot just after the song reached `p`, and just after real time `t`
    let down_at = |p: f64| feet.iter().rfind(|f| f.pos <= p).is_some_and(|f| f.down);
    let down_then = |t: f64| feet.iter().rfind(|f| f.t <= t).is_some_and(|f| f.down);
    let hit_of = |chord: &[NoteId]| hits.iter().filter(|h| chord.contains(&h.note)).min_by(|a, b| a.t.total_cmp(&b.t)).copied();
    let verdict = |at: f64, change: bool, fault: Option<Fault>, lift: Option<f64>| Verdict { at, bar: song.bar_at(at), change, fault, lift };

    let mut k = 0;
    while k < s.len() {
        let mut end = k; // the passage: spans k..=end, joined by changes
        while end + 1 < s.len() && joined[end + 1] {
            end += 1;
        }
        let (start, stop) = (s[k].0, s[end].1);
        // the first press: at the start of the passage, or where the traversal began inside it
        let p = if start >= from - EPS { Some(start) } else { (from < stop - EPS).then_some(from) };
        if let Some(p) = p.filter(|&p| p < last) {
            let chord = anchor(song, &Change { up: p, down: p });
            let ok = match hit_of(&chord) {
                Some(h) if h.up.is_finite() => down_then(h.up),
                _ => {
                    let end = chord.iter().map(|&i| song.notes[i as usize].t1).fold(f64::INFINITY, f64::min);
                    down_at(if end.is_finite() { end } else { p + beat_after(song, p) })
                }
            };
            let any = feet.iter().any(|f| f.down && f.pos >= p - beat_after(song, p) && f.pos < stop);
            out.verdicts.push(verdict(p, false, (!ok).then_some(if any { Fault::DownLate } else { Fault::Up }), None));
        }
        for j in k..end {
            let c = Change { up: s[j].1, down: s[j + 1].0 };
            if c.up <= from + EPS || c.up >= last {
                continue; // at `from` the first press stands for it
            }
            let (lo, hi) = ((s[j].0 + c.up) / 2.0, (c.up + s[j + 1].1) / 2.0);
            let chord = anchor(song, &c);
            let hit = hit_of(&chord);
            // real seconds from the new chord: the player's own press of it, else its written time
            let off = |f: &Foot| match hit {
                Some(h) => f.t - h.t,
                None if f.halted => ((f.pos - c.up) / speed).min(0.0), // the song stood at the app's chord: never late
                None => (f.pos - c.up) / speed,
            };
            let lift = feet.iter().enumerate().filter(|(_, f)| !f.down && f.pos >= lo && f.pos < hi).min_by(|a, b| off(a.1).abs().total_cmp(&off(b.1).abs()));
            let (fault, at) = match lift {
                None if down_at(c.up) => (Some(Fault::Held), None),
                None if feet.iter().any(|f| f.down && f.pos >= lo && f.pos < hi) => (Some(Fault::Early), None),
                None => (Some(Fault::Up), None),
                Some((i, l)) => {
                    let d = off(l);
                    let fault = if d < -LIFT_BEFORE {
                        Some(Fault::Early)
                    } else if d > LIFT_AFTER {
                        Some(Fault::Late)
                    } else {
                        // down again after the lift, in time, and while the chord is still held
                        let written_end = chord.iter().map(|&n| song.notes[n as usize].t1).fold(f64::INFINITY, f64::min);
                        let written_end = if written_end.is_finite() { written_end } else { c.down + beat_after(song, c.down) };
                        let caught = feet[i + 1..].iter().find(|f| f.down).filter(|f| f.pos < hi).is_some_and(|f| {
                            let held = match hit {
                                Some(h) => f.t <= h.up,
                                None => f.halted || f.pos <= written_end + EPS,
                            };
                            held && off(f) <= PRESS_WITHIN
                        });
                        (!caught).then_some(Fault::DownLate)
                    };
                    (fault, Some(d))
                }
            };
            out.verdicts.push(verdict(c.up, true, fault, at));
        }
        // the last lift, unless the music is over there (or the traversal ends there: a loop pass needs none)
        if stop < music_end - EPS && stop > from + EPS && stop < last {
            let (a, b) = (stop - END_BEFORE * speed, stop + END_AFTER * speed);
            let lifted = feet.iter().any(|f| !f.down && f.pos >= a && (f.pos <= b || f.halted)) || !down_at(b);
            out.verdicts.push(verdict(stop, false, (!lifted).then_some(Fault::NotLifted), None));
        }
        k = end + 1;
    }
    out.verdicts.sort_by(|a, b| a.at.total_cmp(&b.at));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{build, builtin};

    #[test]
    fn spans_are_cleaned() {
        let p = [(1.0, true), (2.0, false), (2.02, true), (3.0, false), (2.5, true), (4.0, true), (5.0, false), (5.5, false)];
        assert_eq!(spans(&p, 10.0), [(1.0, 3.0), (4.0, 5.0)]); // 20 ms up is a bounce; a press while down says nothing
        assert_eq!(spans(&[(6.0, true)], 10.0), [(6.0, 10.0)]);
        assert_eq!(spans(&[(0.0, false), (f64::NAN, true), (2.0, true), (2.0, false)], 5.0), []);
    }

    #[test]
    fn the_prelude_changes_once_per_bar() {
        let [ode, prelude] = &builtin()[..] else { panic!() };
        assert!(ode.pedal.is_empty() && !present(ode) && changes(ode).is_empty());
        let p = &prelude.pedal;
        assert!(p.windows(2).all(|w| w[0].1 != w[1].1 && w[0].0 < w[1].0) && p[0] == (0.0, true) && p.last() == Some(&(prelude.len, false)));
        let c = changes(prelude);
        assert_eq!(c.len(), 34);
        assert!(present(prelude));
        // drawn in the falling notes as one passage of 35 bands
        let b = bands(prelude);
        assert_eq!((b.len(), b.iter().filter(|b| b.2).count(), b[0].2), (35, 1, true));
        assert!(bands(ode).is_empty());
        let sixteenth = prelude.tick_to_sec(120.0);
        for (bar, c) in (1..).zip(&c) {
            assert!((c.up - prelude.bars[bar].t).abs() < 1e-9 && (c.down - c.up - sixteenth).abs() < 1e-9);
            // the anchor is what sounds on the bar line, which the foot comes up with: the bass note (the last chord at 35)
            let a: Vec<&Note> = anchor(prelude, c).iter().map(|&i| &prelude.notes[i as usize]).collect();
            assert_eq!(a.len(), if bar == 34 { 5 } else { 1 });
            assert!(a.iter().all(|n| n.tick0 == prelude.bars[bar].tick) && a[0].hand == Hand::Left, "{bar} {a:?}");
        }
        // played through the same engine as everything else: the Seq carries the pedal on both piano channels
        let seq = crate::audio::Seq::compile(prelude);
        assert_eq!(seq.ev.iter().filter(|e| e.kind == crate::audio::Kind::Pedal).count(), p.len());
    }

    #[test]
    fn pedal_that_cannot_be_followed() {
        let notes = (0..32).map(|i| DraftNote { tick0: i * 480, tick1: i * 480 + 480, key: 60, vel: 80, hand: Hand::Right }).collect();
        let mut s = build(&Draft { title: String::new(), notes, bpm: 120.0, time: (4, 4), key: None });
        assert!(!present(&s)); // none
        s.pedal = vec![(0.0, true)];
        assert!(!present(&s)); // one press held to the end
        // a flutter: a change every eighth of a second (four per beat at 120)
        s.pedal = (0..64).flat_map(|i| [(i as f64 * 0.125, true), (i as f64 * 0.125 + 0.075, false)]).collect();
        assert_eq!((changes(&s).len(), present(&s), bands(&s).len()), (63, false, 0));
        // a change every bar can be followed; a lift longer than a beat starts a new passage, not a change
        s.pedal = vec![(0.0, true), (2.0, false), (2.1, true), (4.0, false), (6.0, true), (8.0, false)];
        assert_eq!(changes(&s), [Change { up: 2.0, down: 2.1 }]);
        assert!(present(&s));
        assert_eq!(bands(&s), [(0.0, 2.0, true), (2.1, 4.0, false), (6.0, 8.0, true)]);
        assert_eq!(anchor(&s, &changes(&s)[0]), [4]);
        assert!(anchor(&s, &Change { up: 100.0, down: 100.1 }).is_empty());
    }

    /// The Prelude played as written at its tempo, both hands: every note hit on time and held for its length.
    fn played(prelude: &Song, late: f64) -> Vec<Hit> {
        prelude.notes.iter().enumerate().map(|(i, n)| Hit { note: i as NoteId, t: n.t0 + late, up: n.t1 }).collect()
    }
    fn foot(down: bool, t: f64) -> Foot {
        Foot { down, pos: t, t, halted: false }
    }
    /// A down at the start, then at every change a lift `up` and a press `down` seconds after it (as written, speed 1).
    fn legato(prelude: &Song, up: f64, down: f64) -> Vec<Foot> {
        let mut f = vec![foot(true, 0.01)];
        for c in changes(prelude) {
            f.extend([foot(false, c.up + up), foot(true, c.up + down)]);
        }
        f
    }
    fn faults(j: &Judgement) -> Vec<Option<Fault>> {
        j.verdicts.iter().map(|v| v.fault).collect()
    }

    #[test]
    fn the_foot_is_followed_against_the_hands() {
        let prelude = &builtin()[1];
        let all = (0.0, f64::INFINITY);
        let hits = played(prelude, 0.0);
        let judge = |feet: &[Foot], hits: &[Hit]| judge(prelude, all, feet, hits, 1.0, 0.0);
        // clean legato: the first press and 34 changes, no lift needed at the end of the music
        let clean = judge(&legato(prelude, 0.03, 0.15), &hits);
        assert_eq!((clean.verdicts.len(), clean.changes(), clean.remark()), (35, (34, 34), None));
        assert!(clean.verdicts[0].at == 0.0 && !clean.verdicts[0].change && clean.verdicts.iter().all(|v| v.fault.is_none()));
        // every lift 300 ms late, every lift 150 ms early, never changed
        let late = judge(&legato(prelude, 0.30, 0.40), &hits);
        assert_eq!((late.changes(), late.remark()), ((0, 34), Some((Fault::Late, 1, 34))));
        assert!(late.verdicts.iter().filter(|v| v.change).all(|v| v.lift.is_some_and(|l| (l - 0.3).abs() < 1e-9)));
        let early = judge(&legato(prelude, -0.15, 0.10), &hits);
        assert_eq!(early.remark(), Some((Fault::Early, 1, 34)));
        let held = judge(&[foot(true, 0.01)], &hits);
        assert_eq!((held.changes(), held.remark()), ((0, 34), Some((Fault::Held, 1, 34))));
        assert_eq!(judge(&[], &hits).remark(), Some((Fault::Up, 0, 34)));
        // pressed again only after the bass note was let go, or more than 0.7 s after the chord
        let after: Vec<Foot> = std::iter::once(foot(true, 0.01))
            .chain(changes(prelude).iter().zip(1..).flat_map(|(c, bar)| {
                let bass = prelude.notes.iter().find(|n| n.tick0 == prelude.bars[bar].tick && n.hand == Hand::Left).unwrap();
                [foot(false, c.up + 0.03), foot(true, bass.t1.min(c.up + PRESS_WITHIN) + 0.05)]
            }))
            .collect();
        assert_eq!(judge(&after, &hits).remark(), Some((Fault::DownLate, 1, 34)));
        // the first press after the first chord was let go
        let first = prelude.notes[0].t1 + 0.05;
        let j = judge(&[&[foot(true, first)], &legato(prelude, 0.03, 0.15)[1..]].concat(), &hits);
        assert_eq!(faults(&j)[..2], [Some(Fault::DownLate), None]);
        // the chords 120 ms late and the foot with them (300 ms after the written time): on time, as the anchor is
        // the player's own chord; without their hits the same foot is late
        let behind = judge(&legato(prelude, 0.30, 0.42), &played(prelude, 0.12));
        assert_eq!((behind.changes(), behind.remark()), ((34, 34), None));
        assert_eq!(judge(&legato(prelude, 0.30, 0.42), &[]).remark().map(|r| r.0), Some(Fault::Late));
        // switch bounce of 10 ms at every press and lift is one event
        let mut bouncy = legato(prelude, 0.03, 0.15);
        for c in changes(prelude) {
            bouncy.extend([foot(true, c.up + 0.035), foot(false, c.up + 0.045), foot(false, c.up + 0.16), foot(true, c.up + 0.17)]);
        }
        assert_eq!(judge(&bouncy, &hits).remark(), None);
        // live: the changes of the last second are not judged yet
        let feet = legato(prelude, 0.30, 0.40);
        let now = prelude.bars[10].t + 0.5;
        let early_on = super::judge(prelude, (0.0, now), &feet, &hits, 1.0, SETTLE);
        assert_eq!((early_on.changes(), early_on.verdicts.last().map(|v| v.bar)), ((0, 9), Some(9)));
    }

    #[test]
    fn the_foot_in_wait_mode_and_in_a_loop() {
        let prelude = &builtin()[1];
        // "Wait for me" with both hands and long stops: the song stands 2 s at every bar line until the bass note comes
        let mut feet = vec![Foot { down: true, pos: 0.0, t: 0.5, halted: true }];
        let mut hits = vec![];
        let mut stood = 0.0;
        for (i, n) in prelude.notes.iter().enumerate() {
            if n.t0 > 0.0 && prelude.bars.iter().any(|b| (b.t - n.t0).abs() < 1e-9) && n.hand == Hand::Left && n.tick0 % 1920 == 0 {
                stood += 2.0;
                let t = n.t0 + stood; // the bass note, pressed after the stop; the foot changes with it
                feet.extend([Foot { down: false, pos: n.t0 + 0.01, t: t + 0.05, halted: false }, Foot { down: true, pos: n.t0 + 0.1, t: t + 0.2, halted: false }]);
            }
            hits.push(Hit { note: i as NoteId, t: n.t0 + stood, up: n.t1 + stood });
        }
        let j = judge(prelude, (0.0, f64::INFINITY), &feet, &hits, 1.0, 0.0);
        assert_eq!((j.changes(), j.remark()), ((34, 34), None));
        // the right hand alone: the bass note is the app's, so the song stands at the right hand's next note; a lift
        // made while it stands there, 0.4 s of song after the bar line, is not late
        let mut feet = vec![Foot { down: true, pos: 0.0, t: 0.0, halted: false }];
        for (c, k) in changes(prelude).iter().zip(1..) {
            let t = 10.0 * k as f64;
            feet.extend([Foot { down: false, pos: c.up + 0.4, t, halted: true }, Foot { down: true, pos: c.up + 0.4, t: t + 0.1, halted: true }]);
        }
        let j = judge(prelude, (0.0, f64::INFINITY), &feet, &[], 0.5, 0.0);
        assert_eq!((j.changes(), j.remark()), ((34, 34), None));

        // a loop over bars 4 and 5: the change at the loop's start is its first press, the one at its end is not judged
        let (a, b) = (prelude.bars[3].t, prelude.bars[5].t);
        let c = changes(prelude)[3];
        let pass = [foot(true, a + 0.02), foot(false, c.up + 0.03), foot(true, c.up + 0.15)];
        let j = judge(prelude, (a, b), &pass, &played(prelude, 0.0), 1.0, 0.0);
        assert_eq!(j.verdicts.iter().map(|v| (v.bar, v.change, v.fault)).collect::<Vec<_>>(), [(3, false, None), (4, true, None)]);
        // a passage that ends before the music does: its lift is judged
        let mut s = crate::song::transposed(prelude, 0);
        s.pedal = vec![(0.0, true), (prelude.bars[1].t, false), (prelude.bars[1].t + 0.1, true), (prelude.bars[2].t, false)];
        let mut feet = vec![foot(true, 0.01), foot(false, prelude.bars[1].t + 0.02), foot(true, prelude.bars[1].t + 0.12)];
        assert_eq!(faults(&judge(&s, (0.0, f64::INFINITY), &feet, &played(&s, 0.0), 1.0, 0.0)), [None, None, Some(Fault::NotLifted)]);
        feet.push(foot(false, prelude.bars[2].t + 0.2));
        assert_eq!(faults(&judge(&s, (0.0, f64::INFINITY), &feet, &played(&s, 0.0), 1.0, 0.0)), [None, None, None]);
    }
}

//! Smf -> Song (tempo map, bars, hands, key), built-in pieces, the library folder.
use crate::model::*;
use crate::progress::write_safely;
use crate::smf::{self, Smf};
use crate::text::{self, t, tf, tn};
use std::cmp::Reverse;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const MAX_FILE: u64 = 16 << 20;
/// Longest file accepted, in ticks: about 11 hours at 120 bpm. Keeps the bar list of a broken file small.
const MAX_TICKS: u32 = 20_000 * 1920;
/// Most bars accepted (a two-hour piece at 120 bpm has 3,600): the score of a file with more takes too long to make.
const MAX_BARS: usize = 10_000;

/// Fails only if there is no playable note or the file is absurdly long.
pub fn from_smf(smf: &Smf, title: &str) -> Result<Song, String> {
    struct Group {
        track: usize,
        ch: u8,
        mean: f64,
        piano: bool,
        hand: Option<Hand>,
    }
    // A channel's instrument may be set in another track than its notes.
    let program = |track: usize, ch: usize| {
        let own = smf.tracks[track].program[ch];
        if own != 255 { own } else { smf.tracks.iter().map(|t| t.program[ch]).find(|&p| p != 255).unwrap_or(255) }
    };
    let mut groups = vec![];
    for (track, t) in smf.tracks.iter().enumerate() {
        let mut sums = [(0u64, 0u64); 16];
        for n in &t.notes {
            let s = &mut sums[n.ch as usize & 15];
            *s = (s.0 + 1, s.1 + n.key as u64);
        }
        for (ch, (count, sum)) in sums.into_iter().enumerate().filter(|(_, s)| s.0 > 0) {
            let p = program(track, ch);
            let piano = ch != 9 && (p < 8 || p == 255);
            groups.push(Group { track, ch: ch as u8, mean: sum as f64 / count as f64, piano, hand: hand_in(&t.name) });
        }
    }
    if !groups.iter().any(|g| g.piano) {
        groups.iter_mut().for_each(|g| g.piano = g.ch != 9);
    }
    let mut piano: Vec<&mut Group> = groups.iter_mut().filter(|g| g.piano).collect();
    let mut split = false;
    match &mut piano[..] {
        [] => return Err(t("error.no_piano").into()),
        [g] => split = g.hand.is_none(),
        [a, b] => {
            (a.hand, b.hand) = match (a.hand, b.hand) {
                (Some(x), Some(y)) if x != y => (Some(x), Some(y)),
                (Some(x), None) => (Some(x), Some(other(x))),
                (None, Some(y)) => (Some(other(y)), Some(y)),
                _ if b.mean > a.mean => (Some(Hand::Left), Some(Hand::Right)),
                _ => (Some(Hand::Right), Some(Hand::Left)),
            }
        }
        many => {
            for g in many.iter_mut() {
                g.hand = g.hand.or(Some(by_key(g.mean)));
            }
            split = many.iter().all(|g| g.hand == many[0].hand);
        }
    }
    let mut notes = vec![];
    for g in groups.iter().filter(|g| g.piano) {
        let own = smf.tracks[g.track].notes.iter().filter(|n| n.ch == g.ch);
        notes.extend(own.map(|n| DraftNote { tick0: n.tick0, tick1: n.tick1, key: n.key, vel: n.vel, hand: g.hand.unwrap_or(Hand::Right) }));
    }
    if notes.iter().any(|n| n.tick1 > MAX_TICKS) {
        return Err(t("error.too_long").into());
    }
    let mut song = finish(title, notes, &smf.tempo, &smf.time_sigs, smf.key_sigs.clone(), split);
    if song.bars.len() > MAX_BARS + 1 {
        return Err(t("error.too_many_bars").into());
    }
    song.metric = smf.metric;
    let sec = |tick: u32| song.tick_to_sec(tick as f64);
    let (mut backing, mut programs) = (vec![], [0; 16]);
    for g in groups.iter().filter(|g| !g.piano) {
        let p = program(g.track, g.ch as usize);
        programs[g.ch as usize] = if p == 255 { 0 } else { p };
        let own = smf.tracks[g.track].notes.iter().filter(|n| n.ch == g.ch);
        backing.extend(own.map(|n| BackNote { t0: sec(n.tick0), t1: sec(n.tick1), key: n.key, vel: n.vel, ch: n.ch }));
    }
    backing.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    let ours = |ch: u8| groups.iter().any(|g| g.piano && g.ch == ch);
    let mut pedal: Vec<(f64, bool)> =
        smf.tracks.iter().flat_map(|t| &t.pedal).filter(|p| ours(p.1)).map(|p| (sec(p.0), p.2)).collect();
    pedal.sort_by(|a, b| a.0.total_cmp(&b.0));
    pedal.dedup_by_key(|p| p.1);
    (song.backing, song.programs, song.pedal) = (backing, programs, pedal);
    // dynamics only where the file's velocities really carry them; the pedal is played as written either way
    if let Some((marks, pins)) = crate::dynamics::infer(&song) {
        (song.dynamics, song.hairpins, song.marks_inferred) = (marks, pins, true);
    }
    Ok(song)
}
fn other(h: Hand) -> Hand {
    if h == Hand::Left { Hand::Right } else { Hand::Left }
}
fn by_key(key: f64) -> Hand {
    if key < 60.0 { Hand::Left } else { Hand::Right }
}
/// The hand a track is named after. Whole words only: "rh" must not match "Rhodes".
fn hand_in(track: &str) -> Option<Hand> {
    const LEFT: [&str; 10] = ["left", "lh", "l", "links", "linke", "izquierda", "gauche", "mg", "bass", "lower"];
    const RIGHT: [&str; 10] = ["right", "rh", "r", "rechts", "rechte", "derecha", "droite", "md", "treble", "upper"];
    let name = track.to_lowercase();
    let has = |list: [&str; 10]| name.split(|c: char| !c.is_alphanumeric()).any(|w| list.contains(&w));
    match (has(LEFT), has(RIGHT)) {
        (true, false) => Some(Hand::Left),
        (false, true) => Some(Hand::Right),
        _ => None,
    }
}

/// The one place a simple Song is finished: sorts, seconds from the tempo, bars, key (detected if None), fingers, hash.
/// Used by `builtin`, `from_take` and for `reading::generate`'s result. `from_smf` shares its last steps (fingers, hash).
pub fn build(d: &Draft) -> Song {
    let us = (60e6 / d.bpm).clamp(10_000.0, 10_000_000.0).round() as u32;
    let sig = TimeSig { tick: 0, num: d.time.0, den: d.time.1 };
    finish(&d.title, d.notes.clone(), &[(0, us)], &[sig], d.key.into_iter().collect(), false)
}

/// `split`: the notes' hands are unknown.
fn finish(title: &str, notes: Vec<DraftNote>, tempo: &[(u32, u32)], sigs: &[TimeSig], mut key_sigs: Vec<KeySig>, split: bool) -> Song {
    let mut s = Song {
        title: title.into(),
        notes: vec![],
        backing: vec![],
        programs: [0; 16],
        pedal: vec![],
        tempo: vec![Tempo { tick: 0, t: 0.0, us_per_quarter: 500_000 }],
        time_sigs: vec![],
        key_sigs: vec![],
        key_detected: key_sigs.is_empty(),
        bars: vec![],
        len: 0.0,
        metric: true,
        hash: 0,
        shift: 0,
        dynamics: vec![],
        hairpins: vec![],
        marks_inferred: false,
    };
    for &(tick, us_per_quarter) in tempo {
        let t = s.tick_to_sec(tick as f64);
        if tick == 0 {
            s.tempo.clear();
        }
        s.tempo.push(Tempo { tick, t, us_per_quarter });
    }
    let end = notes.iter().map(|n| n.tick1).max().unwrap_or(0);
    for (tick, num, den) in bars(sigs, end) {
        if s.time_sigs.last().is_none_or(|l| (l.num, l.den) != (num, den)) {
            s.time_sigs.push(TimeSig { tick, num, den });
        }
        s.bars.push(Bar { tick, t: s.tick_to_sec(tick as f64), num, den });
    }
    s.len = s.bars[s.bars.len() - 1].t;
    s.notes = notes
        .iter()
        .map(|n| Note {
            t0: s.tick_to_sec(n.tick0 as f64),
            t1: s.tick_to_sec(n.tick1 as f64),
            tick0: n.tick0,
            tick1: n.tick1,
            key: n.key,
            vel: n.vel,
            hand: n.hand,
            finger: 0,
            finger_print: false,
        })
        .collect();
    if split {
        split_hands(&mut s.notes);
    }
    // Of notes that start together on one key only the longest stays.
    s.notes.sort_by_key(|n| (n.tick0, n.key, n.hand as u8, Reverse(n.tick1)));
    s.notes.dedup_by_key(|n| (n.tick0, n.key, n.hand as u8));
    match key_sigs.first_mut() {
        Some(first) => first.tick = 0,
        None => key_sigs.push(detect_key(&s.notes)),
    }
    s.key_sigs = key_sigs;
    crate::finger::assign(&mut s.notes, s.key_sigs[0], &s.bars);
    s.hash = hash(&s.notes);
    s
}
fn hash(notes: &[Note]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for n in notes {
        for b in [n.hand as u8, n.key].into_iter().chain(n.tick0.to_le_bytes()).chain(n.tick1.to_le_bytes()) {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    h.max(1)
}
/// Bar starts up to `end`, then the end of the last bar, each with its time signature. At least one bar.
fn bars(sigs: &[TimeSig], end: u32) -> Vec<(u32, u8, u8)> {
    let mut sigs = sigs.iter().map(|s| (s.tick.saturating_add(60) / 120 * 120, s.num, s.den)).peekable();
    let (mut tick, mut num, mut den) = (0, 4, 4);
    let mut out = vec![];
    loop {
        while let Some(s) = sigs.next_if(|s| s.0 <= tick) {
            (num, den) = (s.1, s.2);
        }
        if tick >= end && !out.is_empty() {
            if let Some(&(_, n, d)) = out.last() {
                out.push((tick, n, d));
            }
            return out;
        }
        out.push((tick, num, den));
        let next = tick + num as u32 * 1920 / den as u32;
        // A signature in mid-bar starts a new bar there. Right after a bar line it waits for the next one.
        tick = match sigs.peek() {
            Some(s) if s.0 < next && s.0 - tick >= 240 => s.0,
            _ => next,
        };
    }
}

/// Deals the notes of one track out to two hands, chord by chord: each hand stays near where it was,
/// reaches at most a ninth and does not cross the other.
fn split_hands(notes: &mut [Note]) {
    const HOME: [f64; 2] = [48.0, 72.0];
    notes.sort_by_key(|n| (n.tick0, n.key));
    let mut centre = HOME;
    let mut played = [0.0f64; 2];
    let mut until = [[0u32; 128]; 2]; // per hand and key: the tick it is held to
    let mut i = 0;
    while i < notes.len() {
        let (tick, t) = (notes[i].tick0, notes[i].t0);
        let n = notes[i..].partition_point(|n| n.tick0 - tick <= 30);
        let chord = &mut notes[i..i + n];
        i += n;
        chord.sort_by_key(|n| n.key);
        // Lowest and highest key each hand still holds, (128, -1) when none, and how many.
        let held = until.map(|u| {
            let down = |k: &i32| u[*k as usize] > tick + 30;
            ((0..128).find(down).unwrap_or(128), (0..128).rev().find(down).unwrap_or(-1), (0..128).filter(down).count())
        });
        for h in 0..2 {
            centre[h] += (HOME[h] - centre[h]) * ((t - played[h]) / 4.0).min(1.0);
        }
        let (first, last) = (chord[0].key as i32, chord[n - 1].key as i32);
        let far = |lo: i32, hi: i32| 50.0 * (hi - lo - 14).max(0) as f64;
        let left = |k: i32| (k as f64 - centre[0]).abs() + 2.0 * (k - 60).max(0) as f64;
        let right = |k: i32| (k as f64 - centre[1]).abs() + 2.0 * (60 - k).max(0) as f64;
        // s notes go to the left hand; the two sums are moved over one note at a time.
        let mut sum: f64 = chord.iter().map(|n| right(n.key as i32)).sum();
        let mut best = (f64::INFINITY, 0);
        for s in 0..=n {
            let (mut l, mut r) = (held[0], held[1]);
            if s > 0 {
                let k = chord[s - 1].key as i32;
                sum += left(k) - right(k);
                (l.0, l.1) = (l.0.min(first), l.1.max(k));
            }
            if s < n {
                (r.0, r.1) = (r.0.min(chord[s].key as i32), r.1.max(last));
            }
            let cost = sum + far(l.0, l.1) + far(r.0, r.1) + if l.1 >= r.0 { 100.0 } else { 0.0 };
            // A hand that holds keys down is less free than one that does not.
            let cost = cost + 8.0 * (s * l.2 + (n - s) * r.2) as f64;
            if cost < best.0 {
                best = (cost, s);
            }
        }
        let (l, r) = chord.split_at_mut(best.1);
        for (h, hand, part) in [(0, Hand::Left, l), (1, Hand::Right, r)] {
            if part.is_empty() {
                continue;
            }
            let mean = part.iter().map(|n| n.key as f64).sum::<f64>() / part.len() as f64;
            centre[h] = (centre[h] + mean) / 2.0;
            played[h] = t;
            for n in part {
                n.hand = hand;
                until[h][n.key as usize & 127] = n.tick1;
            }
        }
    }
}

/// Reads (max 16 MiB), parses, converts. Title = file name without extension.
pub fn load(path: &Path) -> Result<Song, String> {
    let mut data = vec![];
    let file = std::fs::File::open(path).map_err(|e| tf("error.open", &[("why", &e)]))?;
    file.take(MAX_FILE + 1).read_to_end(&mut data).map_err(|e| tf("error.read", &[("why", &e)]))?;
    if data.len() as u64 > MAX_FILE {
        return Err(t("error.too_big").into());
    }
    let title = path.file_stem().unwrap_or_default().to_string_lossy();
    from_smf(&smf::parse(&data)?, &title)
}
/// Krumhansl-Schmuckler on duration-weighted pitch classes.
pub fn detect_key(notes: &[Note]) -> KeySig {
    const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    const SHARPS: [i8; 12] = [0, -5, 2, -3, 4, -1, 6, 1, -4, 3, -2, 5];
    let mut hist = [0.0; 12];
    for n in notes {
        hist[n.key as usize % 12] += (n.tick1 - n.tick0) as f64;
    }
    let mean = |v: &[f64; 12]| v.iter().sum::<f64>() / 12.0;
    let mut best = (0.0, KeySig { tick: 0, sharps: 0, minor: false });
    for (minor, profile) in [(false, MAJOR), (true, MINOR)] {
        for tonic in 0..12 {
            let (mh, mp) = (mean(&hist), mean(&profile));
            let (mut hp, mut hh, mut pp) = (0.0, 0.0, 0.0);
            for i in 0..12 {
                let (h, p) = (hist[(tonic + i) % 12] - mh, profile[i] - mp);
                (hp, hh, pp) = (hp + h * p, hh + h * h, pp + p * p);
            }
            let r = hp / (hh * pp).sqrt(); // NaN without notes: never better
            if r > best.0 {
                best = (r, KeySig { tick: 0, sharps: SHARPS[if minor { tonic + 3 } else { tonic } % 12], minor });
            }
        }
    }
    best.1
}
/// "C major", "F♯ minor", "Si♭ mayor" ...
pub fn key_name(k: KeySig) -> String {
    let tonic = 60 + (7 * k.sharps as i32 + if k.minor { 9 } else { 0 }).rem_euclid(12) as u8;
    let root = text::note(tonic, k, false);
    tf(if k.minor { "key.minor" } else { "key.major" }, &[("root", &root)])
}
/// Which of the built-in pieces this is.
fn own(s: &Song) -> Option<usize> {
    static HASHES: OnceLock<Vec<u64>> = OnceLock::new();
    HASHES.get_or_init(|| builtin().iter().map(|s| s.hash).collect()).iter().position(|&h| h == s.hash)
}
/// The tempo as written at the start, in quarter notes per minute.
pub fn base_bpm(s: &Song) -> f64 {
    // the tempo the music starts in: files often put a default 120 at the very start and the real tempo later
    let first = s.notes.first().map_or(0, |n| n.tick0);
    s.tempo.iter().rfind(|t| t.tick <= first).or(s.tempo.first()).map_or(120.0, |t| 60e6 / t.us_per_quarter as f64)
}
/// "♩ = 80": the tempo the song is played at with `speed` (1.0 = as written), whole numbers only.
pub fn tempo_text(s: &Song, speed: f32) -> String {
    tf("tempo.bpm", &[("bpm", &(base_bpm(s) * speed as f64).round())])
}
/// The title to show: the built-in pieces in the current language, everything else as written.
pub fn title(s: &Song) -> &str {
    own(s).map_or(&s.title, |i| t(["song.ode", "song.prelude"][i]))
}
/// The composer of a built-in piece.
pub fn composer(s: &Song) -> Option<&'static str> {
    own(s).map(|i| ["Beethoven", "Bach"][i])
}

/// Ode to Joy and the Prelude in C BWV 846, both hands each. A half keyboard gets them moved by "fit my keys".
/// Their dynamics and pedalling are a teacher's reading (the composers wrote none for these versions). Velocities and
/// pedal are not part of `Song::hash`, so progress kept before they were written still belongs to them.
pub fn builtin() -> Vec<Song> {
    // key:quarters, one quarter if not given
    const RIGHT: &str = "64 64 65 67 | 67 65 64 62 | 60 60 62 64 | 64:1.5 62:.5 62:2 | 64 64 65 67 | 67 65 64 62 | 60 60 62 64 | 62:1.5 60:.5 60:2 \
        | 62 62 64 60 | 62 64:.5 65:.5 64 60 | 62 64:.5 65:.5 64 62 | 60 62 55:2 | 64 64 65 67 | 67 65 64 62 | 60 60 62 64 | 62:1.5 60:.5 60:2";
    const LEFT: &str = "48:4 | 43:4 | 48:4 | 43:4 | 48:4 | 43:4 | 48:4 | 43:2 48:2 | 43:4 | 48:4 | 43:4 | 48:2 43:2 | 48:4 | 43:4 | 48:4 | 43:2 48:2";
    let ode = || {
        let mut notes = vec![];
        for (text, hand) in [(RIGHT, Hand::Right), (LEFT, Hand::Left)] {
            let mut tick = 0;
            for word in text.split_whitespace().filter(|w| *w != "|") {
                let (key, quarters) = word.split_once(':').unwrap_or((word, "1"));
                let len = (quarters.parse::<f64>().unwrap() * PPQ as f64) as u32;
                notes.push(DraftNote { tick0: tick, tick1: tick + len, key: key.parse().unwrap(), vel: 80, hand });
                tick += len;
            }
        }
        // mf; p for the repeat of the opening phrase at bar 9; growing through bars 11-12 into f at 13.
        // The melody leads: the left hand one step under it. No pedal: a stepwise tune smears in one pedal.
        let marks = vec![mark(1, Level::Mf), mark(9, Level::P), mark(13, Level::F)];
        let pins = vec![pin(11, 12, true)];
        crate::dynamics::apply(&mut notes, &marks, &pins, Some(Hand::Right));
        let mut s = c_major("Ode to Joy", 100.0, notes);
        (s.dynamics, s.hairpins) = (marks, pins);
        s
    };
    vec![ode(), prelude()]
}
/// A mark at the start of `bar` (counted from 1, as printed).
fn mark(bar: u32, level: Level) -> DynMark {
    DynMark { tick: (bar - 1) * 4 * PPQ, level }
}
/// A hairpin over bars `from..=to` (counted from 1), arriving at the start of the bar after `to`.
fn pin(from: u32, to: u32, cresc: bool) -> Hairpin {
    Hairpin { tick0: (from - 1) * 4 * PPQ, tick1: to * 4 * PPQ, cresc }
}
fn c_major(title: &str, bpm: f64, notes: Vec<DraftNote>) -> Song {
    build(&Draft { title: title.into(), notes, bpm, time: (4, 4), key: Some(KeySig { tick: 0, sharps: 0, minor: false }) })
}
fn prelude() -> Song {
    /// Bars 1 to 32: five keys, broken the same way twice per bar.
    const CHORDS: [[u8; 5]; 32] = [
        [60, 64, 67, 72, 76], [60, 62, 69, 74, 77], [59, 62, 67, 74, 77], [60, 64, 67, 72, 76],
        [60, 64, 69, 76, 81], [60, 62, 66, 69, 74], [59, 62, 67, 74, 79], [59, 60, 64, 67, 72],
        [57, 60, 64, 67, 72], [50, 57, 62, 66, 72], [55, 59, 62, 67, 71], [55, 58, 64, 67, 73],
        [53, 57, 62, 69, 74], [53, 56, 62, 65, 71], [52, 55, 60, 67, 72], [52, 53, 57, 60, 65],
        [50, 53, 57, 60, 65], [43, 50, 55, 59, 65], [48, 52, 55, 60, 64], [48, 55, 58, 60, 64],
        [41, 53, 57, 60, 64], [42, 48, 57, 60, 63], [44, 53, 59, 60, 62], [43, 53, 55, 59, 62],
        [43, 52, 55, 60, 64], [43, 50, 55, 60, 65], [43, 50, 55, 59, 65], [43, 51, 57, 60, 66],
        [43, 52, 55, 60, 67], [43, 50, 55, 60, 65], [43, 50, 55, 59, 65], [36, 48, 55, 58, 64],
    ];
    /// Bars 33 and 34: two held keys on the left, fourteen sixteenths on the right.
    const CLOSE: [([u8; 2], [u8; 14]); 2] = [
        ([36, 48], [53, 57, 60, 65, 60, 57, 60, 57, 53, 57, 53, 50, 53, 50]),
        ([36, 47], [67, 71, 74, 77, 74, 71, 74, 71, 67, 71, 62, 65, 64, 62]),
    ];
    const S: u32 = PPQ / 4;
    const BAR: u32 = 4 * PPQ;
    let mut notes = vec![];
    let mut put = |tick0, len, key, hand| notes.push(DraftNote { tick0, tick1: tick0 + len, key, vel: 80, hand });
    for (i, [a, b, c, d, e]) in (0..).zip(CHORDS) {
        for t in [i * BAR, i * BAR + 8 * S] {
            put(t, 8 * S, a, Hand::Left);
            put(t + S, 7 * S, b, Hand::Left);
            for (j, key) in (2..).zip([c, d, e, c, d, e]) {
                put(t + j * S, S, key, Hand::Right);
            }
        }
    }
    for (i, ([a, b], run)) in (32..).zip(CLOSE) {
        put(i * BAR, BAR, a, Hand::Left);
        put(i * BAR + S, BAR - S, b, Hand::Left);
        for (j, key) in (2..).zip(run) {
            put(i * BAR + j * S, S, key, Hand::Right);
        }
    }
    for key in [36, 48, 64, 67, 72] {
        put(34 * BAR, BAR, key, if key < 60 { Hand::Left } else { Hand::Right });
    }
    // One arch: p; growing to mf at the arrival in G (bar 11); fading back to p as the sequence returns to C (bar 19);
    // one long crescendo from bar 21 over the bass G to f at the six-four chord (bar 29); fading to p for the last chord.
    // Both hands at one level: there is no melody to bring out. Every plateau lasts two bars or more (the last chord
    // excepted), so the marks read back from a written file as they are.
    let marks = vec![mark(1, Level::P), mark(11, Level::Mf), mark(19, Level::P), mark(29, Level::F), mark(35, Level::P)];
    let pins = vec![pin(5, 10, true), pin(13, 18, false), pin(21, 28, true), pin(32, 34, false)];
    crate::dynamics::apply(&mut notes, &marks, &pins, None);
    let mut s = c_major("Prelude in C", 66.0, notes);
    // Legato pedal, one change per bar as the harmony changes once per bar: down with the first note; at every bar
    // line up with the bass note and down again a sixteenth later, with the next note; up at the end.
    let sec = |tick: u32| s.tick_to_sec(tick as f64);
    let mut pedal = vec![(0.0, true)];
    for bar in 1..35 {
        pedal.extend([(sec(bar * BAR), false), (sec(bar * BAR + S), true)]);
    }
    pedal.push((s.len, false));
    (s.dynamics, s.hairpins, s.pedal) = (marks, pins, pedal);
    s
}

pub struct Entry {
    pub song: Arc<Song>,       // as written (never shifted)
    pub path: Option<PathBuf>, // None: built in
}
/// `songs` next to the program if it exists; else in the project when running from its build folder; else a new
/// `songs` next to the program (the downloaded program keeps everything beside itself).
/// Everything the app writes lives here: kept takes (*.mid), `settings.txt`, `progress/<hash>.txt`.
pub fn songs_dir() -> PathBuf {
    let near = crate::program_dir().join("songs");
    if near.is_dir() {
        return near;
    }
    let dir = crate::project_dir().map_or(near, |p| p.join("songs"));
    let _ = std::fs::create_dir_all(&dir); // if this fails, so does every later write, and those report it
    dir
}
/// Built-ins first, then every readable *.mid / *.midi of `songs_dir()` by title. Unreadable files are skipped.
pub fn library() -> Vec<Entry> {
    library_in(&songs_dir())
}
fn library_in(dir: &Path) -> Vec<Entry> {
    let mut files: Vec<(String, Entry)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            let ext = path.extension()?.to_ascii_lowercase();
            let song = (ext == "mid" || ext == "midi").then(|| load(&path).ok())??;
            Some((song.title.to_lowercase(), Entry { song: Arc::new(song), path: Some(path) }))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let own = builtin().into_iter().map(|s| Entry { song: Arc::new(s), path: None });
    own.chain(files.into_iter().map(|f| f.1)).collect()
}

/// Tries 0, -1, +1, -2, +2, -3, +3 octaves for the hands selected in `player` (both when neither is) inside player.lo..=player.hi.
pub fn fit(song: &Song, player: Player) -> Fit {
    let best = |left: bool, right: bool| {
        let mut count = [0u32; 128];
        for n in song.notes.iter().filter(|n| if n.hand == Hand::Left { left } else { right }) {
            count[n.key as usize & 127] += 1;
        }
        let outside = |o: i32| -> u32 {
            let off = |k: &i32| !(player.lo as i32..=player.hi as i32).contains(&(k + 12 * o));
            (0..128).filter(off).map(|k| count[k as usize]).sum()
        };
        // min_by_key keeps the first of equals
        [0, -1, 1, -2, 2, -3, 3].map(|o| (outside(o), o as i8)).into_iter().min_by_key(|x| x.0).unwrap_or_default()
    };
    let both = player.left == player.right;
    let (outside, shift) = best(player.left || both, player.right || both);
    if both && outside > 0 {
        for hand in [Hand::Left, Hand::Right] {
            let (o, shift) = best(hand == Hand::Left, hand == Hand::Right);
            if o == 0 {
                return Fit { shift, outside, only: Some(hand) };
            }
        }
    }
    Fit { shift, outside, only: None }
}
/// "Yes", "An octave lower", "Two octaves higher", "Left hand only", "12 notes outside".
pub fn fit_text(f: Fit) -> String {
    match f {
        Fit { outside: 0, shift: 0, .. } => t("fit.yes").into(),
        Fit { outside: 0, shift, .. } => {
            let s = octaves(shift);
            s.chars().take(1).flat_map(char::to_uppercase).chain(s.chars().skip(1)).collect()
        }
        Fit { only: Some(Hand::Left), .. } => t("fit.left_only").into(),
        Fit { only: Some(Hand::Right), .. } => t("fit.right_only").into(),
        Fit { outside, .. } => tn("fit.outside", outside, &[]),
    }
}
/// "an octave lower", "two octaves higher", ...
pub(crate) fn octaves(shift: i8) -> &'static str {
    const DOWN: [&str; 3] = ["shift.down1", "shift.down2", "shift.down3"];
    const UP: [&str; 3] = ["shift.up1", "shift.up2", "shift.up3"];
    t((if shift < 0 { DOWN } else { UP })[(shift.unsigned_abs() as usize).clamp(1, 3) - 1])
}
fn copy(s: &Song) -> Song {
    Song {
        title: s.title.clone(),
        notes: s.notes.clone(),
        backing: s.backing.clone(),
        programs: s.programs,
        pedal: s.pedal.clone(),
        tempo: s.tempo.clone(),
        time_sigs: s.time_sigs.clone(),
        key_sigs: s.key_sigs.clone(),
        bars: s.bars.clone(),
        dynamics: s.dynamics.clone(),
        hairpins: s.hairpins.clone(),
        ..*s
    }
}
/// A copy moved by whole octaves: notes and backing (not drums), `shift` set. Fingers, hands, times and `hash` stay.
pub fn transposed(song: &Song, octaves: i8) -> Song {
    let moved = |key: u8| {
        let mut k = key as i32 + 12 * octaves as i32;
        while k < 21 {
            k += 12;
        }
        while k > 108 {
            k -= 12;
        }
        k as u8
    };
    let mut s = copy(song);
    s.shift += octaves;
    s.notes.iter_mut().for_each(|n| n.key = moved(n.key));
    s.backing.iter_mut().filter(|n| n.ch != 9).for_each(|n| n.key = moved(n.key));
    s.notes.sort_by_key(|n| (n.tick0, n.key)); // only changes something where a key was folded back
    s
}

/// One key press or release of the person.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TakeEv {
    pub t: f64, // over a song: song seconds (LiveEv::pos). Free play: seconds since the first press.
    pub key: u8,
    pub vel: u8,
    pub on: bool,
}
/// A recorded performance.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Take {
    pub ev: Vec<TakeEv>,          // at most 40_000; later events are dropped
    pub pedal: Vec<(f64, bool)>, // the sustain pedal: (time as in `TakeEv::t`, down), changes only, starting with a press
}
impl Take {
    pub fn push(&mut self, e: TakeEv) {
        if self.ev.len() < 40_000 {
            self.ev.push(e);
        }
    }
    /// The pedal is down (or up) from `t` on. Only a change is kept.
    pub fn foot(&mut self, t: f64, down: bool) {
        if self.pedal.last().map_or(down, |p| p.1 != down) && self.pedal.len() < 40_000 {
            self.pedal.push((t, down));
        }
    }
    /// Forgets everything from `t` on (a new traversal starts there); the pedal stands as it is now, `down`.
    pub fn cut(&mut self, t: f64, down: bool) {
        self.ev.retain(|e| e.t < t);
        self.pedal.retain(|p| p.0 < t);
        self.foot(t, down);
    }
    /// (press, release) pairs in the order of the presses.
    fn presses(&self) -> Vec<(TakeEv, f64)> {
        let mut out: Vec<(TakeEv, f64)> = vec![];
        let mut open = [None; 128];
        for e in &self.ev {
            let slot = &mut open[e.key as usize & 127];
            if let Some(i) = slot.take() {
                let (press, end): &mut (TakeEv, f64) = &mut out[i];
                // Long enough to be heard even if press and release carry the same position (the song stood still).
                *end = e.t.max(press.t + 0.05);
            }
            if e.on {
                *slot = Some(out.len());
                out.push((*e, e.t + 0.5));
            }
        }
        out
    }
}
/// The tempo whose eighth-note grid fits the presses best, 60..=160; 120 when nothing fits well.
pub fn estimate_bpm(take: &Take) -> f64 {
    let presses: Vec<f64> = take.ev.iter().filter(|e| e.on).map(|e| e.t).collect();
    let error = |bpm: i32| {
        let off = |t: &f64| {
            let x = t * bpm as f64 / 30.0;
            (x - x.round()).abs()
        };
        presses.iter().map(off).sum::<f64>() / presses.len() as f64
    };
    let all: Vec<(i32, f64)> = (60..=160).map(|b| (b, error(b))).collect();
    let least = all.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
    if presses.len() < 2 || least > 0.18 {
        return 120.0;
    }
    all.iter().filter(|x| x.1 <= least + 0.02).min_by_key(|x| (x.0 - 100).abs()).map_or(120.0, |x| x.0 as f64)
}
/// A recorded pedal as a song's: in order, within 0..=len, alternating from a press, and up again at the end.
fn pedal_within(pedal: &[(f64, bool)], shift: f64, len: f64) -> Vec<(f64, bool)> {
    let mut sorted = pedal.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut take = Take::default();
    for (t, down) in sorted {
        take.foot((t + shift).clamp(0.0, len), down);
    }
    if take.pedal.last().is_some_and(|p| p.1) {
        take.pedal.push((len, false));
    }
    take.pedal
}
/// Free play as a song: notes at their played times on a `bpm` grid in 4/4, whole empty bars before the first note removed.
/// Hands: below C4 left, else right.
pub fn from_take(take: &Take, title: &str, bpm: f64) -> Song {
    let tick = |t: f64| (t * bpm / 60.0 * PPQ as f64).round() as u32;
    let presses = take.presses();
    let skip = presses.iter().map(|p| tick(p.0.t)).min().unwrap_or(0) / 1920 * 1920;
    let notes = presses.iter().map(|&(p, end)| {
        let tick0 = tick(p.t) - skip;
        DraftNote { tick0, tick1: (tick(end) - skip).max(tick0 + 30), key: p.key, vel: p.vel.max(1), hand: by_key(p.key as f64) }
    });
    let mut s = build(&Draft { title: title.into(), notes: notes.collect(), bpm, time: (4, 4), key: None });
    s.pedal = pedal_within(&take.pedal, -(skip as f64) * 60.0 / (bpm * PPQ as f64), s.len);
    s
}
/// The song as it was played: the notes of the person's hands are replaced by the take, everything else stays. `hash` = 0.
/// If the person used the pedal, theirs replaces the written one: it is what sustained their notes.
pub fn with_take(song: &Song, take: &Take, player: Player) -> Song {
    let mut s = copy(song);
    s.hash = 0;
    if !take.pedal.is_empty() {
        s.pedal = pedal_within(&take.pedal, 0.0, song.len);
    }
    s.notes.retain(|n| !player.plays(n.hand, n.key));
    for (p, end) in take.presses() {
        if p.t < 0.0 || p.t >= song.len {
            continue;
        }
        let near = &song.notes[song.notes.partition_point(|n| n.t0 < p.t - 0.5)..song.notes.partition_point(|n| n.t0 <= p.t + 0.5)];
        let written = near
            .iter()
            .filter(|n| n.key == p.key && player.plays(n.hand, n.key))
            .min_by(|a, b| (a.t0 - p.t).abs().total_cmp(&(b.t0 - p.t).abs()));
        let hand = match (written, player.left, player.right) {
            (Some(n), ..) => n.hand,
            (_, true, false) => Hand::Left,
            (_, false, true) => Hand::Right,
            _ => by_key(p.key as f64),
        };
        let (t0, t1) = (p.t, end.min(song.len));
        let tick0 = song.sec_to_tick(t0).round() as u32;
        let tick1 = (song.sec_to_tick(t1).round() as u32).max(tick0 + 1);
        s.notes.push(Note { t0, t1, tick0, tick1, key: p.key, vel: p.vel.max(1), hand, finger: 0, finger_print: false });
    }
    s.notes.sort_by(|a, b| a.t0.total_cmp(&b.t0).then(a.key.cmp(&b.key)));
    s
}
/// Writes `smf::write(song)` to `songs_dir()/<name>.mid` and returns the path.
/// `replace` false: if the file exists, " 2", " 3" ... is appended to the name.
pub fn keep(song: &Song, name: &str, replace: bool) -> std::io::Result<PathBuf> {
    keep_in(&songs_dir(), song, name, replace)
}
fn keep_in(dir: &Path, song: &Song, name: &str, replace: bool) -> std::io::Result<PathBuf> {
    let mut path = dir.join(format!("{name}.mid"));
    let mut n = 2;
    while !replace && path.exists() {
        path = dir.join(format!("{name} {n}.mid"));
        n += 1;
    }
    write_safely(&path, &smf::write(song))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_pieces() {
        let [ode, prelude] = &builtin()[..] else { panic!() };
        assert_eq!((ode.bars.len(), prelude.bars.len()), (17, 36));
        assert_eq!((ode.len, ode.notes.len()), (16.0 * 2.4, 62 + 19));
        assert_eq!(prelude.notes.len(), 32 * 16 + 2 * 16 + 5);
        for s in [ode, prelude] {
            assert!(s.notes.iter().all(|n| (1..=5).contains(&n.finger)), "{}", s.title);
            let k = detect_key(&s.notes);
            assert_eq!((k.sharps, k.minor), (0, false), "{}", s.title);
            // every hand fills every bar
            for hand in [Hand::Left, Hand::Right] {
                let end = s.notes.iter().filter(|n| n.hand == hand).map(|n| n.tick1).max();
                assert_eq!(end, Some(s.bars[s.bars.len() - 1].tick));
            }
        }
        let keys = |bar: u32| -> Vec<u8> { prelude.notes.iter().filter(|n| n.tick0 / 1920 == bar).map(|n| n.key).collect() };
        assert_eq!(keys(0), [60, 64, 67, 72, 76, 67, 72, 76, 60, 64, 67, 72, 76, 67, 72, 76]);
        assert_eq!(keys(33), [36, 47, 67, 71, 74, 77, 74, 71, 74, 71, 67, 71, 62, 65, 64, 62]);
        assert_eq!(keys(34), [36, 48, 64, 67, 72]);
    }

    use crate::smf::{RawNote, Track};

    const ALL: Player = Player { left: true, right: true, lo: 21, hi: 108 };
    fn track(name: &str, ch: u8, program: u8, keys: &[u8]) -> Track {
        let note = |(i, &key): (u32, &u8)| RawNote { tick0: i * 480, tick1: i * 480 + 480, key, vel: 80, ch };
        Track { name: name.into(), notes: (0..).zip(keys).map(note).collect(), program: [program; 16], pedal: vec![(480, ch, true)] }
    }
    /// The hand of each track's first note, None if the track became backing.
    fn hands(tracks: Vec<Track>) -> Vec<Option<Hand>> {
        let first: Vec<_> = tracks.iter().map(|t| t.notes[0].key).collect();
        let s = from_smf(&Smf { tracks, metric: true, ..Default::default() }, "").unwrap();
        first.iter().map(|k| s.notes.iter().find(|n| n.key == *k).map(|n| n.hand)).collect()
    }
    #[test]
    fn hands_from_tracks() {
        const L: Option<Hand> = Some(Hand::Left);
        const R: Option<Hand> = Some(Hand::Right);
        assert_eq!(hands(vec![track("a", 0, 255, &[72]), track("b", 1, 0, &[48])]), [R, L]);
        assert_eq!(hands(vec![track("Piano LH", 0, 0, &[72]), track("Piano RH", 0, 0, &[48])]), [L, R]);
        assert_eq!(hands(vec![track("Piano", 0, 0, &[72]), track("Rhodes right", 0, 0, &[48])]), [L, R]);
        assert_eq!(hands(vec![track("Rhodes", 0, 0, &[48]), track("Lead", 0, 0, &[72])]), [L, R]);
        assert_eq!(hands(vec![track("x", 0, 0, &[72]), track("y", 1, 0, &[48]), track("left", 2, 0, &[65])]), [R, L, L]);
        assert_eq!(hands(vec![track("Left hand", 0, 0, &[72])]), [L]);
        // violin and drums are backing; alone, the violin is what there is to play
        assert_eq!(hands(vec![track("", 0, 0, &[72]), track("", 1, 40, &[50]), track("", 9, 0, &[36])]), [R, None, None]);
        assert_eq!(hands(vec![track("", 1, 40, &[80]), track("", 9, 0, &[36])]), [R, None]);
        assert!(from_smf(&Smf { tracks: vec![track("", 9, 0, &[36])], ..Default::default() }, "").is_err());
        let smf = Smf { tracks: vec![track("", 0, 0, &[72]), track("", 1, 40, &[50])], metric: true, ..Default::default() };
        let s = from_smf(&smf, "").unwrap();
        assert_eq!((s.programs[1], s.backing.len(), &s.pedal[..]), (40, 1, &[(0.5, true)][..]));
    }
    #[test]
    fn splitting_one_track() {
        let merged = |notes: &[(u32, u32, u8, Hand)]| {
            let raw = |&(tick0, tick1, key, _): &(u32, u32, u8, Hand)| RawNote { tick0, tick1, key, vel: 80, ch: 0 };
            let t = Track { notes: notes.iter().map(raw).collect(), program: [0; 16], ..Default::default() };
            let s = from_smf(&Smf { tracks: vec![t], metric: true, ..Default::default() }, "").unwrap();
            let right = |n: &&(u32, u32, u8, Hand)| s.notes.iter().any(|m| (m.tick0, m.key, m.hand) == (n.0, n.2, n.3));
            notes.iter().filter(right).count() as f64 / notes.len() as f64
        };
        let mut scales = vec![];
        for (i, k) in (0..).zip([0, 2, 4, 5, 7, 9, 11, 12, 11, 9, 7, 5, 4, 2, 0]) {
            scales.push((i * 240, i * 240 + 240, 48 + k, Hand::Left));
            scales.push((i * 240, i * 240 + 240, 72 + k, Hand::Right));
        }
        assert_eq!(merged(&scales), 1.0);
        for (s, least) in builtin().iter().zip([0.95, 0.95]) {
            let share = merged(&s.notes.iter().map(|n| (n.tick0, n.tick1, n.key, n.hand)).collect::<Vec<_>>());
            assert!(share >= least, "{}: {share}", s.title);
        }
    }
    #[test]
    fn bar_lines() {
        let sig = |tick, num, den| TimeSig { tick, num, den };
        let ticks = |sigs: &[TimeSig], end| bars(sigs, end).iter().map(|b| b.0).collect::<Vec<_>>();
        assert_eq!(ticks(&[], 0), [0, 1920]);
        assert_eq!(ticks(&[sig(0, 3, 4), sig(2880, 6, 8), sig(4320, 2, 4)], 5000), [0, 1440, 2880, 4320, 5280]);
        assert_eq!(ticks(&[sig(0, 4, 4), sig(485, 3, 4)], 2000), [0, 480, 1920, 3360]); // a pickup beat
        assert_eq!(ticks(&[sig(0, 4, 4), sig(100, 3, 4)], 2000), [0, 1920, 3360]); // no bar of a sixteenth
    }
    #[test]
    fn keys() {
        text::with(text::Lang::En, text::Names::Letters, keys_in_english);
        text::with(text::Lang::Es, text::Names::Solfege, || {
            assert_eq!([0, -2, 3].map(|sharps| key_name(KeySig { tick: 0, sharps, minor: sharps > 0 })), ["Do mayor", "Si♭ mayor", "Fa♯ menor"]);
        });
    }
    fn keys_in_english() {
        let name = |sharps, minor| key_name(KeySig { tick: 0, sharps, minor });
        assert_eq!([name(0, false), name(0, true), name(3, true), name(-2, false), name(-7, true)], ["C major", "A minor", "F♯ minor", "B♭ major", "A♭ minor"]);
        let scale = |keys: &[u8]| {
            let n = (0..).zip(keys).map(|(i, &key)| DraftNote { tick0: i * 480, tick1: i * 480 + 480, key, vel: 1, hand: Hand::Right });
            let s = build(&Draft { title: String::new(), notes: n.collect(), bpm: 120.0, time: (4, 4), key: None });
            key_name(s.key_sigs[0])
        };
        assert_eq!(scale(&[69, 71, 72, 74, 76, 77, 80, 81, 76, 72, 69]), "A minor");
        assert_eq!(scale(&[65, 67, 69, 70, 72, 74, 76, 77, 72, 69, 65]), "F major");
        assert_eq!(scale(&[66, 70, 73, 78]), "F♯ major");
        assert_eq!(scale(&[]), "C major");
    }
    #[test]
    fn fitting() {
        text::with(text::Lang::En, text::Names::Letters, fitting_in_english);
        text::with(text::Lang::Es, text::Names::Solfege, || {
            let ode = &builtin()[0];
            let low = &transposed(ode, -1);
            assert_eq!([fit_text(fit(ode, Player { hi: 64, ..ALL })), fit_text(fit(low, Player { lo: 65, ..ALL }))], ["Una octava más abajo", "Tres octavas más arriba"]);
            assert_eq!((fit_text(Fit { shift: 0, outside: 1, only: None }), title(ode)), ("1 nota fuera".into(), "Himno a la alegría"));
        });
    }
    fn fitting_in_english() {
        let [ode, prelude] = &builtin()[..] else { panic!() };
        let low = &transposed(ode, -1);
        let left_half = Player { hi: 64, ..ALL };
        let text = |s, p| fit_text(fit(s, p));
        assert_eq!(fit(ode, left_half), Fit { shift: -1, outside: 0, only: None });
        assert_eq!([text(ode, ALL), text(ode, left_half), text(low, left_half)], ["Yes", "An octave lower", "Yes"]);
        let f = fit(prelude, left_half);
        assert!(f.outside > 0 && f.only == Some(Hand::Left) && f.shift == 0);
        assert_eq!(fit_text(f), "Left hand only");
        assert_eq!(text(low, Player { lo: 65, ..ALL }), "Three octaves higher");
        assert_eq!(fit(ode, Player { lo: 65, left: false, ..ALL }).shift, 1);
        assert_eq!(fit_text(Fit { shift: 0, outside: 12, only: None }), "12 notes outside");
        let t = transposed(ode, -1);
        assert_eq!((t.hash, t.shift, t.notes[0].key + 12), (ode.hash, -1, ode.notes[0].key));
        assert!(transposed(prelude, 3).notes.iter().all(|n| (21..=108).contains(&n.key)));
    }
    /// The song's notes of `player`, played `late` seconds late.
    fn perform(s: &Song, player: Player, late: f64) -> Take {
        let mut ev: Vec<TakeEv> = s
            .notes
            .iter()
            .filter(|n| player.plays(n.hand, n.key))
            .flat_map(|n| [(n.t0, true), (n.t1 - 0.01, false)].map(|(t, on)| TakeEv { t: t + late, key: n.key, vel: 10, on }))
            .collect();
        ev.sort_by(|a, b| a.t.total_cmp(&b.t));
        Take { ev, ..Default::default() }
    }
    /// Judging never reads velocities or the pedal: a take is judged exactly the same against the built-ins with their
    /// dynamics and pedal as against the same notes all at 80 with no pedal, as they were before.
    #[test]
    fn dynamics_never_change_the_judging() {
        use crate::practice::Practice;
        for s in builtin() {
            let mut flat = copy(&s);
            flat.notes.iter_mut().for_each(|n| n.vel = 80);
            (flat.dynamics, flat.hairpins, flat.pedal) = (vec![], vec![], vec![]);
            assert!(s.notes.iter().any(|n| n.vel != 80) && !s.dynamics.is_empty());
            let judge = |song: &Song| {
                let mut p = Practice::new(song, ALL, false, 1.0);
                // every third note missed, every fifth 60 ms late, the others 20 ms early, a wrong key after every seventh
                for (i, n) in song.notes.iter().enumerate().filter(|(i, _)| i % 3 != 0) {
                    let pos = n.t0 + if i % 5 == 0 { 0.06 } else { -0.02 };
                    p.advance(song, pos);
                    p.key_down(song, n.key, pos, false);
                    if i % 7 == 0 {
                        p.key_down(song, n.key + 1, pos + 0.01, false);
                    }
                }
                p.advance(song, song.len + 1.0);
                let tallies: Vec<_> = (0..song.bars.len() - 1).map(|b| p.tally(b)).collect();
                let pass = p.close_pass(song, 0.0, song.len);
                (p.marks.clone(), p.summary(), tallies, pass, p.worst_keys(song, 5), p.lean_ms(), p.drift(song))
            };
            let (a, b) = (judge(&s), judge(&flat));
            assert!(a.1.hit > 0 && a.1.missed > 0 && a.1.wrong > 0);
            assert!(a == b, "{}", s.title);
        }
    }
    #[test]
    fn a_take_keeps_its_pedal() {
        let mut take = Take::default();
        take.foot(0.2, false); // up before any press says nothing
        take.foot(0.5, true);
        take.foot(0.6, true); // still down
        take.foot(2.0, false);
        take.foot(2.1, true);
        assert_eq!(take.pedal, [(0.5, true), (2.0, false), (2.1, true)]);
        // a rewind to 2.05 with the foot up: the press after it goes, and the foot is up there
        let mut cut = take.clone();
        cut.cut(2.05, false);
        assert_eq!(cut.pedal, [(0.5, true), (2.0, false)]);
        cut.cut(1.0, true);
        assert_eq!(cut.pedal, [(0.5, true)]);

        let [ode, prelude] = &builtin()[..] else { panic!() };
        let mut played = perform(ode, ALL, 0.0);
        played.pedal = take.pedal.clone();
        // replayed with the person's pedal, which ends up again; the written pedal stays when they used none
        let w = with_take(ode, &played, ALL);
        assert_eq!(w.pedal, [(0.5, true), (2.0, false), (2.1, true), (ode.len, false)]);
        let mut written = copy(prelude);
        written.pedal = vec![(1.0, true), (3.0, false)];
        assert_eq!(with_take(&written, &perform(prelude, ALL, 0.0), ALL).pedal, written.pedal);
        // free play: the pedal moves with the notes when empty bars before them are removed
        let mut free = perform(ode, ALL, 1.5 * ode.bars[1].t);
        free.pedal = vec![(1.0, true), (1.5 * ode.bars[1].t + 0.3, false), (1.5 * ode.bars[1].t + 0.5, true)];
        let back = from_take(&free, "t", 60e6 / ode.tempo[0].us_per_quarter as f64);
        let bar = ode.bars[1].t;
        assert_eq!(back.pedal.len(), 4);
        for (got, want) in back.pedal.iter().zip([(0.0, true), (0.5 * bar + 0.3, false), (0.5 * bar + 0.5, true), (back.len, false)]) {
            assert!((got.0 - want.0).abs() < 1e-9 && got.1 == want.1, "{got:?} {want:?}");
        }
    }
    #[test]
    fn takes() {
        for s in builtin() {
            // free play: a bar and a half of silence first
            let back = from_take(&perform(&s, ALL, 1.5 * s.bars[1].t), "t", 60e6 / s.tempo[0].us_per_quarter as f64);
            assert_eq!(back.notes.len(), s.notes.len());
            for (a, b) in back.notes.iter().zip(&s.notes) {
                assert!(a.key == b.key && a.tick0.abs_diff(b.tick0 + 960) <= 10, "{a:?} {b:?}");
            }
            let right = Player { left: false, ..ALL };
            let take = perform(&s, right, 0.1);
            let w = with_take(&s, &take, right);
            let part = |s: &Song, h| s.notes.iter().filter(|n| n.hand == h).map(|n| (n.t0, n.t1, n.key)).collect::<Vec<_>>();
            assert_eq!(part(&w, Hand::Left), part(&s, Hand::Left));
            assert!(part(&w, Hand::Right).iter().zip(part(&s, Hand::Right)).all(|(a, b)| a.2 == b.2 && (a.0 - b.0 - 0.1).abs() < 1e-9));
            assert!(w.hash == 0 && w.notes.len() == s.notes.len() && w.notes.is_sorted_by_key(|n| n.t0));
            // both hands: each press finds the hand it was written for
            let w = with_take(&s, &perform(&s, ALL, 0.0), ALL);
            assert!(w.notes.iter().zip(&s.notes).all(|(a, b)| (a.key, a.hand) == (b.key, b.hand)));
        }
        let key = |t, on| TakeEv { t, key: 60, vel: 9, on };
        let t = Take { ev: vec![key(0.0, true), key(0.0, false), key(1.0, true), key(2.0, true)], ..Default::default() };
        assert_eq!(t.presses().iter().map(|p| (p.0.t, p.1)).collect::<Vec<_>>(), [(0.0, 0.05), (1.0, 2.0), (2.0, 2.5)]);
    }
    #[test]
    fn tempo_of_a_take() {
        let bpm = |t: &mut dyn Iterator<Item = f64>| estimate_bpm(&Take { ev: t.map(|t| TakeEv { t, key: 60, vel: 1, on: true }).collect(), ..Default::default() });
        assert_eq!(bpm(&mut (0..40).map(|i| i as f64 / 3.0)), 90.0);
        assert_eq!(bpm(&mut (0..40).map(|i| i as f64 / 2.0)), 120.0);
        let mut x = 1u32;
        let random = |_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 8) as f64 / 1e5
        };
        assert_eq!(bpm(&mut (0..300).map(random)), 120.0);
        assert_eq!(bpm(&mut std::iter::empty()), 120.0);
    }
    #[test]
    fn library_folder() {
        let dir = std::env::temp_dir().join(format!("piano-learning-songs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ode = &builtin()[0];
        let names: Vec<_> = (0..3)
            .map(|i| keep_in(&dir, ode, "Free play", i == 2).unwrap().file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        std::fs::write(dir.join("broken.mid"), b"no music").unwrap();
        assert_eq!(names, ["Free play.mid", "Free play 2.mid", "Free play.mid"]);
        let titles: Vec<_> = library_in(&dir).iter().map(|e| e.song.title.clone()).collect();
        assert_eq!(titles[1..], ["Prelude in C", "Free play", "Free play 2"]);
        assert!(load(&dir.join("broken.mid")).is_err() && load(&dir.join("absent.mid")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

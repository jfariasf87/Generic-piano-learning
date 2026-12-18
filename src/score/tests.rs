use super::quant::*;
use super::*;

const C: KeySig = KeySig { tick: 0, sharps: 0, minor: false };
const ALL: Range<usize> = 0..usize::MAX;

fn note(tick0: u32, len: u32, key: u8, hand: Hand) -> Note {
    Note { t0: tick0 as f64, t1: (tick0 + len) as f64, tick0, tick1: tick0 + len, key, vel: 80, hand, finger: 0, finger_print: false }
}
/// (start, length, key) in the right hand, one time signature.
fn song(time: (u8, u8), right: &[(u32, u32, u8)], left: &[(u32, u32, u8)]) -> Song {
    let mut notes: Vec<Note> = right.iter().map(|n| note(n.0, n.1, n.2, Hand::Right)).chain(left.iter().map(|n| note(n.0, n.1, n.2, Hand::Left))).collect();
    notes.sort_by_key(|n| (n.tick0, n.key));
    let len = time.0 as u32 * 1920 / time.1 as u32;
    let n = notes.iter().map(|n| n.tick1).max().unwrap_or(1).div_ceil(len);
    Song {
        title: String::new(),
        notes,
        backing: vec![],
        programs: [0; 16],
        pedal: vec![],
        tempo: vec![Tempo { tick: 0, t: 0.0, us_per_quarter: 500_000 }],
        time_sigs: vec![],
        key_sigs: vec![C],
        key_detected: false,
        bars: (0..=n).map(|i| Bar { tick: i * len, t: (i * len) as f64, num: time.0, den: time.1 }).collect(),
        len: 0.0,
        metric: true,
        hash: 0,
        shift: 0,
        dynamics: vec![],
        hairpins: vec![],
        marks_inferred: false,
    }
}
fn page(s: &Song, width: f32, fingering: Fingering) -> Score {
    layout(&engrave(s), s, Layout::Page { width }, ALL, fingering)
}
fn count(s: &Score, sym: Sym) -> usize {
    s.systems.iter().flat_map(|y| &y.glyphs).filter(|g| g.sym == sym).count()
}
fn stems(s: &Score) -> Vec<Line> {
    s.systems.iter().flat_map(|y| &y.lines).filter(|l| l.w == 0.12).copied().collect()
}
const ODE: [(u32, u32, u8); 15] = [
    (0, 480, 64), (480, 480, 64), (960, 480, 65), (1440, 480, 67), (1920, 480, 67), (2400, 480, 65), (2880, 480, 64), (3360, 480, 62),
    (3840, 480, 60), (4320, 480, 60), (4800, 480, 62), (5280, 480, 64), (5760, 720, 64), (6480, 240, 62), (6720, 960, 62),
];

#[test]
fn quantiser() {
    let on_off = |notes: &[(u32, u32, u8)]| {
        let (c, triplets) = chords(&song((4, 4), notes, &[]), Hand::Right);
        (c.iter().map(|c| (c.on, c.off)).collect::<Vec<_>>(), triplets)
    };
    assert_eq!(on_off(&[(0, 120, 60), (120, 120, 62), (240, 120, 64), (360, 120, 65)]), (vec![(0, 120), (120, 240), (240, 360), (360, 480)], vec![]));
    assert_eq!(on_off(&[(480, 160, 60), (640, 160, 62), (800, 160, 64)]), (vec![(480, 640), (640, 800), (800, 960)], vec![480]));
    // swung eighths are a long and a short triplet
    assert_eq!(on_off(&[(0, 300, 60), (310, 160, 62), (480, 480, 64)]), (vec![(0, 320), (320, 480), (480, 960)], vec![0]));
    // early, held over the next note, let go early
    assert_eq!(on_off(&[(0, 470, 60), (450, 520, 62), (962, 390, 64), (1438, 400, 65)]).0, [(0, 480), (480, 960), (960, 1440), (1440, 1920)]);
    // written rests and held notes survive
    assert_eq!(on_off(&[(0, 480, 60), (960, 456, 62)]).0, [(0, 480), (960, 1440)]);
    assert_eq!(on_off(&[(120, 1800, 60), (1920, 480, 60)]).0, [(120, 1920), (1920, 2400)]);
    assert_eq!(on_off(&[(0, 720, 60), (480, 480, 67)]).0, [(0, 720), (480, 960)]);
}

#[test]
fn values() {
    let emit = |time: (u8, u8), len, a, b, rest| {
        let mut v = vec![];
        Meter::new(&Bar { tick: 0, t: 0.0, num: time.0, den: time.1 }, len).emit(a, b, rest, &mut v);
        v
    };
    assert_eq!(emit((4, 4), 1920, 240, 720, false), [(240, 480)]);
    assert_eq!(emit((4, 4), 1920, 720, 1200, false), [(720, 240), (960, 240)]);
    assert_eq!(emit((4, 4), 1920, 120, 960, false), [(120, 360), (480, 480)]);
    assert_eq!(emit((6, 8), 1440, 480, 960, false), [(480, 240), (720, 240)]);
    assert_eq!(emit((3, 4), 1440, 0, 960, true), [(0, 480), (480, 480)]); // no half rest in 3/4
    assert_eq!(emit((5, 4), 2400, 0, 2400, false).len(), 2);
    for (time, len) in [((4, 4), 1920), ((3, 4), 1440), ((6, 8), 1440), ((12, 8), 2880), ((7, 8), 1680), ((5, 4), 2400)] {
        let m = Meter::new(&Bar { tick: 0, t: 0.0, num: time.0, den: time.1 }, len);
        for a in (0..len).step_by(120) {
            for b in (a + 120..=len).step_by(120) {
                for rest in [false, true] {
                    let v = emit(time, len, a, b, rest);
                    assert!(v.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0) && v[0].0 == a, "{time:?} {a}..{b} {v:?}");
                    assert_eq!(v.iter().map(|p| p.1).sum::<u32>(), b - a);
                    assert!(rest || v.iter().all(|p| m.note_ok(p.0, p.1)), "{time:?} {a}..{b} {v:?}");
                }
            }
        }
    }
}

#[test]
fn spelling() {
    let key = |sharps, minor| KeySig { tick: 0, sharps, minor };
    let note = |k, sig, octave| crate::text::with(crate::text::Lang::En, crate::text::Names::Letters, || crate::text::note(k, sig, octave));
    let name = |k, sig| note(k, sig, true);
    assert_eq!((name(60, C), name(21, C), name(108, C)), ("C4".into(), "A0".into(), "C8".into()));
    assert_eq!(note(66, C, false), "F\u{266F}");
    assert_eq!((name(75, key(0, true)), name(68, key(0, true))), ("D\u{266F}5".into(), "G\u{266F}4".into()));
    assert_eq!(name(58, key(-1, false)), "B\u{266D}3");
    assert_eq!((name(71, key(-7, false)), name(60, key(7, false))), ("C\u{266D}5".into(), "B\u{266F}3".into()));
    for k in 0..=127 {
        for sharps in -7..=7 {
            for minor in [false, true] {
                let (step, alter, octave) = spell(k, key(sharps, minor));
                assert_eq!([0, 2, 4, 5, 7, 9, 11][step as usize] + alter as i32 + 12 * (octave as i32 + 1), k as i32);
            }
        }
    }
}

/// Marks land on the line of the note itself, under every clef and octave line.
#[test]
fn clefs_and_marks() {
    let clefs = |right: &[(u32, u32, u8)], left: &[(u32, u32, u8)]| {
        let s = song((4, 4), right, left);
        let p = page(&s, 86.0, Fingering::Off);
        for (n, h) in s.notes.iter().zip(&p.heads) {
            assert_eq!(p.staff_y(h.system as usize, n.tick0 as f64, n.key, n.hand, C), h.y, "{n:?}");
        }
        let y = &p.systems[0];
        assert_eq!(y.prefix.iter().filter(|g| g.sym == Sym::ClefG).count(), y.treble.iter().filter(|t| **t).count());
        (y.treble, y.octaves.iter().map(|o| o.1).collect::<Vec<_>>())
    };
    let moved = |by: i32| ODE.map(|n| (n.0, n.1, (n.2 as i32 + by) as u8));
    assert_eq!(clefs(&ODE, &moved(-24)), ([true, false], vec![[0, 0]; 4]));
    assert_eq!(clefs(&moved(-12), &moved(-24)), ([false, false], vec![[0, 0]; 4]));
    assert_eq!(clefs(&moved(24), &moved(7)), ([true, true], vec![[1, 0]; 4]));
    assert_eq!(clefs(&moved(-3), &moved(-12)).0, [true, false]); // around middle C nothing changes
    assert_eq!(clefs(&[], &[(0, 1920, 31)]), ([true, false], vec![[0, 0]])); // G1: ledger lines
    assert_eq!(clefs(&[], &[(0, 1920, 21)]), ([true, false], vec![[0, -1]]));
}

#[test]
fn accidentals_last_until_the_bar_line() {
    // F sharp, F sharp, F natural, F | F sharp tied over the bar line, then a new one
    let s = page(&song((4, 4), &[(0, 480, 66), (480, 480, 66), (960, 480, 65), (1440, 480, 65)], &[]), 90.0, Fingering::Off);
    assert_eq!((count(&s, Sym::Sharp), count(&s, Sym::Natural)), (1, 1));
    let s = page(&song((4, 4), &[(0, 960, 60), (960, 1440, 66), (2400, 480, 66), (2880, 960, 60)], &[]), 90.0, Fingering::Off);
    assert_eq!((count(&s, Sym::Sharp), s.systems[0].ties.len()), (2, 1));
}

#[test]
fn stems_beams_and_seconds() {
    // A4 up, B4 down; the tip of a ledger line note reaches the middle line
    let s = stems(&page(&song((4, 4), &[(0, 480, 69), (480, 480, 71), (960, 480, 96), (1440, 480, 60)], &[]), 90.0, Fingering::Off));
    assert!(s[0].y0 < 0.0 && s[0].y1 < 2.5 && s[1].y1 > 5.0, "{s:?}");
    assert_eq!((s[2].y1, s[3].y0), (2.0, 1.5));
    // no head closer than 2.75 to the beam, all stems end on it
    for keys in [[60, 72, 60, 72], [84, 60, 62, 64], [67, 69, 71, 72], [77, 60, 84, 61]] {
        let n: Vec<_> = keys.iter().enumerate().map(|(i, &k)| (i as u32 * 120, 120, k)).collect();
        let s = page(&song((4, 4), &n, &[]), 90.0, Fingering::Off);
        assert_eq!(s.systems[0].beams.len(), 2);
        assert!(stems(&s).iter().all(|l| l.y1 - l.y0 > 2.4), "{keys:?} {:?}", stems(&s));
        let y = &s.systems[0];
        assert!(y.beams.iter().all(|b| y.stems(b).map(|l| l.note).eq(0..4)), "{keys:?}"); // each beam joins the four
    }
    // C D: the D stands right of the stem; D5 E5: the D left of it
    let s = page(&song((4, 4), &[(0, 480, 60), (0, 480, 62), (480, 480, 74), (480, 480, 76)], &[]), 90.0, Fingering::Off);
    let h = &s.heads;
    assert!((h[1].x - h[0].x - 1.1).abs() < 0.01 && (h[3].x - h[2].x - 1.1).abs() < 0.01);
}

#[test]
fn known_bars() {
    // Prelude in C, bar 1, left hand: half notes under rest, dotted eighth, quarter
    let left = [(0, 960, 60), (120, 840, 64), (960, 960, 60), (1080, 840, 64)];
    let right: Vec<_> = (0..12).map(|i| (240 + i * 120 + i / 6 * 240, 120, [67, 72, 76][i as usize % 3])).collect();
    let s = page(&song((4, 4), &right, &left), 90.0, Fingering::Off);
    let y = &s.systems[0];
    assert_eq!([Sym::Rest16, Sym::Rest8, Sym::HeadVoid, Sym::Dot, Sym::Flag8].map(|g| count(&s, g)), [2, 2, 2, 2, 2]);
    assert_eq!((y.ties.len(), y.beams.len()), (2, 8));
    // Ode to Joy bar 4: dotted quarter, eighth, half
    let s = page(&song((4, 4), &ODE, &[]), 200.0, Fingering::Off);
    assert_eq!([Sym::Dot, Sym::Flag8, Sym::HeadVoid, Sym::HeadBlack].map(|g| count(&s, g)), [1, 1, 1, 14]);
    assert_eq!(s.systems[0].blocks.len(), 4); // the silent left hand
}

#[test]
fn pages_ranges_and_cursor() {
    let notes: Vec<_> = (0..300).map(|i| (i * 240, 240, 60 + (i * 7 % 20) as u8)).collect();
    let s = song((4, 4), &notes, &[]);
    let e = engrave(&s);
    for width in [10.0, 40.0, 86.0, 300.0] {
        let p = layout(&e, &s, Layout::Page { width }, ALL, Fingering::Off);
        assert!(width < 40.0 || p.systems.iter().all(|y| y.width <= width + 0.01));
        let bars: Vec<u32> = p.systems.iter().flat_map(|y| y.bar_x.iter().map(|b| b.0)).collect();
        assert_eq!(bars, (0..s.bars.len() as u32 - 1).collect::<Vec<_>>());
        for tick in (0..72000).step_by(77) {
            let (i, x) = p.locate(tick as f64);
            assert!((p.tick_at(i, x) - tick as f64).abs() < 1.0, "{tick}");
        }
    }
    let p = layout(&e, &s, Layout::Strip, 5..9, Fingering::Off);
    assert_eq!(p.systems[0].bar_x.iter().map(|b| b.0).collect::<Vec<_>>(), [5, 6, 7, 8]);
    assert_eq!((p.systems[0].tick0, p.systems[0].tick1), (5 * 1920, 9 * 1920));
    assert_eq!(p.heads.iter().filter(|h| h.system == 0).count(), 32);
    assert_eq!(count(&p, Sym::Digit), 4); // time signature
    assert!(layout(&e, &s, Layout::Strip, 900..901, Fingering::Off).systems.is_empty());
}

#[test]
fn finger_numbers() {
    let mut s = song((4, 4), &[(0, 960, 60), (0, 960, 64), (0, 960, 79), (960, 240, 72), (1200, 240, 74), (1440, 480, 76)], &[(0, 960, 36), (0, 960, 43), (960, 960, 48)]);
    for (i, n) in s.notes.iter_mut().enumerate() {
        (n.finger, n.finger_print) = (i as u8 % 5 + 1, n.tick0 == 0);
    }
    assert_eq!(count(&page(&s, 90.0, Fingering::Off), Sym::Finger), 0);
    assert_eq!(count(&page(&s, 90.0, Fingering::All), Sym::Finger), 9);
    let p = layout(&engrave(&s), &s, Layout::Strip, ALL, Fingering::Moves);
    let y = &p.systems[0];
    let f: Vec<&Glyph> = y.glyphs.iter().filter(|g| g.sym == Sym::Finger).collect();
    assert_eq!(f.len(), 5);
    let of = |hand: Hand| {
        let mut v: Vec<(u8, f32)> = f.iter().filter(|g| s.notes[g.note as usize].hand == hand).map(|g| (s.notes[g.note as usize].key, g.y)).collect();
        v.sort_by_key(|k| k.0);
        assert!(v.windows(2).all(|w| (w[0].1 - w[1].1 - 1.25).abs() < 0.001), "{v:?}"); // higher notes higher up
        v
    };
    let (right, left) = (of(Hand::Right), of(Hand::Left));
    let tip = stems(&p).iter().filter(|l| l.y1 < 6.0).map(|l| l.y0).fold(f32::MAX, f32::min);
    assert!(right.iter().all(|k| k.1 < 0.0 && k.1 < tip));
    assert!(left.iter().all(|k| k.1 - 1.0 > y.bass_y + 4.0));
    assert!(y.glyphs.iter().all(|g| g.sym != Sym::BarNo) && y.bottom > left[0].1); // bar 1 has no number
}

/// Any song gives a valid score: no panic, finite numbers, rising anchors, sorted lists, a head for every note.
#[test]
fn random_songs() {
    let mut seed = 1u64;
    let mut r = |n: u32| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) % n as u64) as u32
    };
    for round in 0..4000 {
        let mut s = song((4, 4), &[(0, 1920, 60)], &[]);
        (s.notes, s.bars, s.key_sigs) = (vec![], vec![], vec![]);
        let mut tick = 0;
        for i in 0..=r(6) + 1 {
            let (num, den) = [(4, 4), (3, 4), (2, 4), (6, 8), (12, 8), (3, 8), (5, 8), (7, 16), (5, 4), (2, 2), (4, 2), (1, 16), (0, 0), (32, 4)][r(14) as usize];
            s.bars.push(Bar { tick, t: tick as f64, num, den });
            if i == 0 || r(4) == 0 {
                s.key_sigs.push(KeySig { tick, sharps: r(15) as i8 - 7, minor: r(2) == 0 });
            }
            // now and then a bar that ends early, or at once
            tick += if r(6) == 0 { r(2000) } else { num as u32 * 1920 / den.max(1) as u32 };
        }
        let end = s.bars[s.bars.len() - 1].tick;
        let grid = [1, 40, 120, 160, 240][r(5) as usize];
        for _ in 0..r(80) {
            let tick0 = r(end / grid + 3) * grid;
            let hand = if r(2) == 0 { Hand::Left } else { Hand::Right };
            let mut n = note(tick0, [0, 1, grid, grid * 2, 480, 7000, 4_000_000_000][r(7) as usize].min(u32::MAX - tick0), if r(9) == 0 { r(128) } else { 40 + r(40) } as u8, hand);
            (n.finger, n.finger_print) = (r(7) as u8, r(3) == 0);
            s.notes.push(n);
        }
        s.notes.sort_by_key(|n| (n.tick0, n.key));
        let e = engrave(&s);
        let from = r(4) as usize;
        for (mode, range, fingering) in [(Layout::Strip, ALL, Fingering::All), (Layout::Page { width: 5.0 + r(120) as f32 }, ALL, Fingering::Moves), (Layout::Page { width: 80.0 }, from..from + 2, Fingering::Off)] {
            let p = layout_with(&e, &s, mode, range.clone(), fingering, Extras { repeat: Some((1, 2 + r(3))), dip: 6.0 + r(10) as f32, inferred: false, fingers: &[] });
            assert_eq!(p.heads.len(), s.notes.len());
            for y in &p.systems {
                let mut v: Vec<f32> = vec![y.width, y.top, y.bottom, y.bass_y, y.prefix_w, y.span];
                v.extend(y.prefix.iter().chain(&y.glyphs).flat_map(|g| [g.x, g.y, g.size]));
                v.extend(y.lines.iter().flat_map(|l| [l.x0, l.y0, l.x1, l.y1]));
                v.extend(y.beams.iter().flat_map(|l| [l.x0, l.y0, l.x1, l.y1]));
                v.extend(y.ties.iter().flat_map(|t| [t.x0, t.x1, t.y]).chain(y.blocks.iter().flat_map(|b| [b.x, b.y])));
                assert!(v.iter().all(|v| v.is_finite() && v.abs() < 1e5), "round {round}: {y:?}");
                assert!(y.anchors.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1), "round {round}: {:?}", y.anchors);
                assert!(y.glyphs.is_sorted_by(|a, b| a.x <= b.x) && y.lines.is_sorted_by(|a, b| a.x0 <= b.x0) && y.ties.iter().all(|t| t.x0 < t.x1) && y.beams.iter().all(|b| b.x0 < b.x1));
            }
            let shown = |n: &Note| s.notes.iter().filter(|o| o.hand == n.hand && o.key == n.key).count() == 1;
            for (n, h) in s.notes.iter().zip(&p.heads) {
                assert!(range.start > 0 || range.end < 99 || !shown(n) || n.tick0 >= end || h.system != u32::MAX, "round {round}: {n:?} has no head");
            }
            p.locate(r(5000) as f64 - 100.0);
            p.tick_at(0, r(100) as f32);
        }
    }
}

/// cargo test --release big_song -- --nocapture
#[test]
fn big_song() {
    let notes: Vec<_> = (0..5000).map(|i| (i * 120, 120 + i % 3 * 120, 60 + (i * 7 % 24) as u8)).collect();
    let left: Vec<_> = (0..5000).map(|i| (i / 2 * 240, 240, 36 + (i * 5 % 24) as u8)).collect();
    let s = song((4, 4), &notes, &left);
    let t = std::time::Instant::now();
    let e = engrave(&s);
    let t1 = t.elapsed();
    let p = layout(&e, &s, Layout::Page { width: 86.0 }, ALL, Fingering::All);
    let t2 = t.elapsed();
    layout(&e, &s, Layout::Strip, ALL, Fingering::All);
    println!("10000 notes, {} bars, {} systems: engrave {t1:.1?}, page {:.1?}, strip {:.1?}", s.bars.len() - 1, p.systems.len(), t2 - t1, t.elapsed() - t2);
}

#[test]
fn finger_numbers_clear_of_rings() {
    // every note ringed: numbers keep their usual 0.45 of air from every ring and from each other, stay inside the
    // system, and a ringed note's own number is drawn in ink
    let right: Vec<_> = (0..64u32).map(|i| (i * 240, if i % 9 == 8 { 1920 } else { 240 }, [60, 67, 72, 79, 84, 88][i as usize % 6])).collect();
    let left: Vec<_> = (0..16u32).flat_map(|i| [(i * 960, 960, 36 + (i % 5) as u8), (i * 960, 960, 43 + (i % 5) as u8)]).collect();
    let mut s = song((4, 4), &right, &left);
    for (i, n) in s.notes.iter_mut().enumerate() {
        n.finger = 1 + (i % 5) as u8;
    }
    for p in [page(&s, 60.0, Fingering::All), layout(&engrave(&s), &s, Layout::Strip, ALL, Fingering::All)] {
        for (i, sys) in p.systems.iter().enumerate() {
            let moved = p.clear_rings(i, |_| true);
            let mut glyphs = sys.glyphs.clone();
            for (k, g) in &moved {
                assert_eq!(g.note, NO_NOTE);
                glyphs[*k] = *g;
            }
            let boxes: Vec<(f32, f32, f32, f32)> = glyphs.iter().filter(|g| g.sym == Sym::Finger).map(|g| (g.x, g.x + DIGIT_ADV[g.arg as usize] * g.size, g.y - 0.71 * g.size, g.y)).collect();
            assert!(!boxes.is_empty() && moved.len() == boxes.len());
            for &(l, r, t, b) in &boxes {
                assert!(t >= sys.top && b <= sys.bottom, "{t} {b} outside {} {}", sys.top, sys.bottom);
                for (x, y, radius) in p.heads.iter().filter(|h| h.system == i as u32).map(|h| h.ring()) {
                    let (dx, dy) = (x.clamp(l, r) - x, y.clamp(t, b) - y);
                    assert!(dx.hypot(dy) >= radius + 0.44, "number at {l} {t} touches the ring at {x} {y}");
                }
                for &(l2, r2, t2, b2) in boxes.iter().filter(|o| **o != (l, r, t, b)) {
                    assert!(r <= l2 || r2 <= l || b <= t2 || b2 <= t, "numbers collide");
                }
            }
        }
    }
}

#[test]
fn repeat_signs_keep_their_distance() {
    // sixteenths up to the bar lines: 1 staff space clear of the dots, 1.5 after the thick line of the end repeat
    let right: Vec<_> = (0..64u32).map(|i| (i * 120, 120, [64, 67, 72, 76][i as usize % 4])).collect();
    let s = song((4, 4), &right, &[(0, 7680, 48)]);
    let e = engrave(&s);
    for mode in [Layout::Strip, Layout::Page { width: 40.0 }, Layout::Page { width: 60.0 }] {
        let p = layout_with(&e, &s, mode, ALL, Fingering::Off, Extras { repeat: Some((1, 3)), ..Default::default() });
        assert_eq!(p.systems.iter().flat_map(|y| &y.glyphs).filter(|g| g.sym == Sym::Dot).count(), 8);
        for h in &p.heads {
            let sys = &p.systems[h.system as usize];
            for g in sys.glyphs.iter().filter(|g| g.sym == Sym::Dot) {
                assert!(h.x + h.w <= g.x - 1.22 || h.x >= g.x + 1.22, "{mode:?}: head at {} near a dot at {}", h.x, g.x);
            }
            // the thick line of an end repeat has its dots on the left
            let ends = sys.lines.iter().filter(|l| l.w == 0.5 && sys.glyphs.iter().any(|g| g.sym == Sym::Dot && (g.x - l.x0 + 1.21).abs() < 0.01));
            for l in ends {
                assert!(h.x < l.x0 || h.x >= l.x0 + 1.75, "{mode:?}: head at {} near the thick line at {}", h.x, l.x0);
            }
        }
    }
}

#[test]
fn systems_are_balanced() {
    // 8 bars of quarters: as many in each system as can be, the last one too; as wide as the page, the last one if it
    // is more than 60 % full
    let right: Vec<_> = (0..32u32).map(|i| (i * 480, 480, [60, 64, 67, 72][i as usize % 4])).collect();
    let s = song((4, 4), &right, &[]);
    for width in (50..=200).step_by(10).map(|w| w as f32) {
        let p = page(&s, width, Fingering::Off);
        let bars: Vec<usize> = p.systems.iter().map(|y| y.bar_x.len()).collect();
        assert!(bars.iter().max().unwrap() - bars.iter().min().unwrap() <= 1, "{width}: {bars:?}");
        let widths: Vec<f32> = p.systems.iter().map(|y| y.width).collect();
        let (last, full) = widths.split_last().unwrap();
        assert!(full.iter().all(|w| *w > 0.95 * width && *w < width + 0.01), "{width}: {bars:?} {widths:?}");
        assert!(*last > 0.5 * width || full.is_empty(), "{width}: {bars:?} {widths:?}");
    }
}

// ---------------------------------------------------------------- dynamics, hairpins, pedal

use super::marks::{AIR, DYN, NOTCH, THIN};

/// The two built-in pieces, as page and strip, with every finger number (the most crowded case).
fn builtin_layouts() -> Vec<(Song, Vec<Score>)> {
    let modes = [Layout::Page { width: 60.0 }, Layout::Page { width: 110.0 }, Layout::Strip];
    crate::song::builtin()
        .into_iter()
        .map(|s| {
            let e = engrave(&s);
            let scores = modes.iter().map(|&mode| layout(&e, &s, mode, ALL, Fingering::All)).collect();
            (s, scores)
        })
        .collect()
}
/// Dynamics of a system as (left x, right x, baseline, whether it has an f).
fn signs(sys: &System) -> Vec<(f32, f32, f32, bool)> {
    let mut out: Vec<(f32, f32, f32, bool)> = vec![];
    for g in sys.glyphs.iter().filter(|g| g.sym == Sym::Dyn) {
        let w = [0.5, 0.778, 0.333][g.arg as usize] * g.size;
        match out.last_mut() {
            Some(s) if (g.x - s.1).abs() < 0.01 && g.y == s.2 => (s.1, s.3) = (g.x + w, s.3 || g.arg == 2),
            _ => out.push((g.x, g.x + w, g.y, g.arg == 2)),
        }
    }
    out
}
/// Lines of the pedal: thin lines below the bass staff.
fn pedal_lines(sys: &System) -> Vec<Line> {
    sys.lines.iter().filter(|l| l.w == THIN && l.y0.min(l.y1) > sys.bass_y + 4.0 - 0.01 - NOTCH.1 - 0.3 && l.y0.max(l.y1) > sys.bass_y + 4.0).copied().collect()
}

#[test]
fn dynamics_stand_between_the_staves_under_their_notes() {
    for (song, sc) in builtin_layouts().iter().flat_map(|(s, v)| v.iter().map(move |sc| (s, sc))) {
        let strip = sc.systems.len() == 1;
        let mut seen = 0;
        for (i, sys) in sc.systems.iter().enumerate() {
            let signs = signs(sys);
            seen += signs.len();
            if !strip {
                assert!(signs.windows(2).all(|w| w[0].2 == w[1].2), "{}: one baseline per system", song.title);
            }
            for &(l, r, y, f) in &signs {
                let (top, bottom) = (y - if f { 0.677 } else { 0.453 } * DYN, y + 0.216 * DYN);
                assert!(top >= 4.0 + 0.99 && bottom <= sys.bass_y - 0.99, "{}: a mark at {l} leaves the gap: {top} {bottom} {}", song.title, sys.bass_y);
                // under the note it starts on: the mark of this tick
                let m = song.dynamics.iter().find(|m| (sc.locate(m.tick as f64).1 - (l + r) / 2.0).abs() < 1.6 && sc.locate(m.tick as f64).0 == i);
                assert!(m.is_some(), "{}: a mark at {l} under no note", song.title);
                // clear of heads, stems and numbers
                let (l, r, top, bottom) = (l - 0.1, r + 0.1, top - 0.3, bottom + 0.3);
                for h in sc.heads.iter().filter(|h| h.system == i as u32) {
                    assert!(h.x + h.w <= l || h.x >= r || h.y + 0.5 <= top || h.y - 0.5 >= bottom, "{}: mark at {l} touches a head", song.title);
                }
                for s in sys.lines.iter().filter(|s| s.w == 0.12) {
                    assert!(s.x0 <= l || s.x0 >= r || s.y1 <= top || s.y0 >= bottom, "{}: mark at {l} touches a stem", song.title);
                }
                for g in sys.glyphs.iter().filter(|g| g.sym == Sym::Finger) {
                    let w = DIGIT_ADV[g.arg as usize] * g.size;
                    assert!(g.x + w <= l || g.x >= r || g.y <= top || g.y - 0.71 * g.size >= bottom, "{}: mark at {l} touches a number", song.title);
                }
            }
        }
        assert_eq!(seen, song.dynamics.len(), "{}", song.title);
    }
}

#[test]
fn hairpins_end_before_the_next_mark_and_split_at_a_system_break() {
    // p in bar 1, a crescendo over bars 5 and 6, f in bar 7; then a diminuendo over bars 7 to 8, p in bar 9
    let right: Vec<_> = (0..40u32).map(|i| (i * 480, 480, [60, 64, 67, 72][i as usize % 4])).collect();
    let mut s = song((4, 4), &right, &[]);
    let bar = |b: u32| (b - 1) * 1920;
    s.dynamics = vec![DynMark { tick: bar(1), level: Level::P }, DynMark { tick: bar(7), level: Level::F }, DynMark { tick: bar(9), level: Level::P }];
    s.hairpins = vec![Hairpin { tick0: bar(5), tick1: bar(7), cresc: true }, Hairpin { tick0: bar(7), tick1: bar(9), cresc: false }];
    let mut crossed = false;
    for width in [30.0, 40.0, 60.0, 90.0, 400.0] {
        let p = page(&s, width, Fingering::Off);
        let mut parts = 0;
        for (i, sys) in p.systems.iter().enumerate() {
            let pins: Vec<&Line> = sys.lines.iter().filter(|l| l.w == THIN && l.y0 != l.y1).collect();
            assert_eq!(pins.len() % 2, 0);
            for pair in pins.chunks(2) {
                let (a, b) = (pair[0], pair[1]);
                assert_eq!((a.x0, a.x1), (b.x0, b.x1));
                parts += 1;
                let open0 = (a.y0 - b.y0).abs();
                let open1 = (a.y1 - b.y1).abs();
                let cresc = open1 > open0;
                // a part that goes on from the system before begins ajar, else closed
                let first = p.systems[..i].iter().all(|y| y.tick1 <= if cresc { bar(5) } else { bar(7) });
                if cresc {
                    assert!(if first { open0 < 0.01 } else { open0 > 0.2 && open0 < 0.6 }, "{width}: crescendo starts {open0}");
                } else {
                    let last = sys.tick1 >= bar(9);
                    assert!(open0 > 1.0 && if last { open1 < 0.01 } else { open1 > 0.2 }, "{width}: diminuendo {open0} {open1}");
                }
                // on the baseline of the marks, and short of them on both sides
                for (l, r, y, _) in signs(sys) {
                    assert!((a.y0 + b.y0) / 2.0 > y - DYN * 0.45 && (a.y0 + b.y0) / 2.0 < y, "{width}: hairpin off the baseline");
                    assert!(r < a.x0 || l > a.x1, "{width}: hairpin through a mark");
                    assert!(l - a.x1 > 0.3 || a.x0 - r > 0.3 || r < a.x0 - 0.3, "{width}: hairpin touches a mark");
                }
            }
        }
        let systems_crossed = |a: u32, b: u32| p.systems.iter().filter(|y| y.tick0 < b && y.tick1 > a).count();
        assert_eq!(parts, systems_crossed(bar(5), bar(7)) + systems_crossed(bar(7), bar(9)), "{width}");
        crossed |= systems_crossed(bar(5), bar(7)) > 1;
    }
    assert!(crossed, "the test should cross a system break");
}

#[test]
fn long_hairpins_are_written_as_words_with_dashes() {
    // p in bar 1, a crescendo over bars 2 to 6 (too long for a wedge), f in bar 7
    let right: Vec<_> = (0..32u32).map(|i| (i * 480, 480, [60, 64, 67, 72][i as usize % 4])).collect();
    let mut s = song((4, 4), &right, &[]);
    let bar = |b: u32| (b - 1) * 1920;
    s.dynamics = vec![DynMark { tick: bar(1), level: Level::P }, DynMark { tick: bar(7), level: Level::F }];
    s.hairpins = vec![Hairpin { tick0: bar(2), tick1: bar(7), cresc: true }];
    for width in [40.0, 60.0, 90.0, 400.0] {
        let p = page(&s, width, Fingering::Off);
        let mut words = 0;
        for sys in p.systems.iter().filter(|y| y.tick0 < bar(7) && y.tick1 > bar(2)) {
            assert!(!sys.lines.iter().any(|l| l.w == THIN && l.y0 != l.y1), "{width}: no wedge");
            let dashes: Vec<&Line> = sys.lines.iter().filter(|l| l.w == THIN && l.y0 == l.y1 && l.x1 - l.x0 < 1.0).collect();
            let letters: Vec<&Glyph> = sys.glyphs.iter().filter(|g| g.sym == Sym::Word).collect();
            if !letters.is_empty() {
                words += 1;
                let text: String = letters.iter().map(|g| WORD_LETTERS[g.arg as usize]).collect();
                assert_eq!(text, "cresc.", "{width}");
                assert!(sys.tick0 <= bar(2) && sys.tick1 > bar(2), "{width}: the word stands where the crescendo starts");
                assert!(dashes.iter().all(|d| d.x0 > letters.last().unwrap().x), "{width}: dashes follow the word");
            }
            // dashes on every system the crescendo crosses, all short of the f
            assert!(!dashes.is_empty(), "{width}: dashes");
            for (l, ..) in signs(sys).into_iter().filter(|_| sys.tick1 > bar(7)) {
                assert!(dashes.iter().all(|d| d.x1 < l - 0.3 || d.x0 > l + 3.0), "{width}: dashes run into the f");
            }
        }
        assert_eq!(words, 1, "{width}: the word once, then dashes only");
    }
}

#[test]
fn pedal_notches_stand_under_the_new_harmony_below_everything() {
    for (song, sc) in builtin_layouts().iter().flat_map(|(s, v)| v.iter().map(move |sc| (s, sc))) {
        let changes = crate::pedal::changes(song);
        let mut tips = 0;
        for (i, sys) in sc.systems.iter().enumerate() {
            let ped = pedal_lines(sys);
            if song.pedal.is_empty() {
                assert!(ped.is_empty() && !sys.glyphs.iter().any(|g| g.sym == Sym::Ped));
                continue;
            }
            let y = ped.iter().map(|l| l.y0.max(l.y1)).fold(f32::MIN, f32::max) - THIN / 2.0; // the line
            assert!(ped.iter().all(|l| l.y0.max(l.y1) <= y + THIN / 2.0 + 1e-4));
            // below every glyph and line of the music
            for g in sys.glyphs.iter().filter(|g| !matches!(g.sym, Sym::Ped | Sym::Dyn)) {
                assert!(g.y + 0.5 <= y - AIR + 0.02, "{}: glyph {:?} at {} {} near the pedal line {y}", song.title, g.sym, g.x, g.y);
            }
            for l in sys.lines.iter().filter(|l| l.w != THIN) {
                assert!(l.y0.max(l.y1) <= y - AIR + 0.02, "{}: line at {} near the pedal line", song.title, l.x0);
            }
            // notches: their tip under the note the foot comes up with
            for l in ped.iter().filter(|l| l.y1 < l.y0 - 0.5 && l.x1 > l.x0) {
                tips += 1;
                let near = changes.iter().any(|c| {
                    let a = crate::pedal::anchor(song, c);
                    let h = &sc.heads[a[0] as usize];
                    h.system == i as u32 && (h.x + h.w / 2.0 - l.x1).abs() < 0.25
                });
                assert!(near, "{}: notch at {} under no new harmony", song.title, l.x1);
                assert!((l.y0 - l.y1 - NOTCH.1).abs() < 0.2);
            }
        }
        assert_eq!(tips, changes.len(), "{}", song.title);
        let peds = sc.systems.iter().flat_map(|y| &y.glyphs).filter(|g| g.sym == Sym::Ped).count();
        assert_eq!(peds, if song.pedal.is_empty() { 0 } else { 1 }, "{}", song.title);
    }
}

#[test]
fn a_song_without_marks_lays_out_as_before() {
    // a fingerprint of the whole layout of songs with no dynamics and no pedal, taken before marks existed
    fn fnv(s: &str) -> u64 {
        s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    }
    let mut v = crate::song::builtin();
    for s in &mut v {
        (s.dynamics, s.hairpins, s.pedal) = (vec![], vec![], vec![]);
    }
    let right: Vec<_> = (0..64u32).map(|i| (i * 240, if i % 9 == 8 { 1920 } else { 240 }, [60, 67, 72, 79, 84, 88][i as usize % 6])).collect();
    v.push(song((4, 4), &right, &[(0, 7680, 48)]));
    let mut prints = vec![];
    for s in &v {
        let e = engrave(s);
        for mode in [Layout::Page { width: 60.0 }, Layout::Strip] {
            prints.push(fnv(&format!("{:?}", layout(&e, s, mode, ALL, Fingering::All))));
        }
    }
    // inferred marks are not drawn unless asked for, so they lay out as no marks
    let mut s = crate::song::builtin().remove(0);
    s.marks_inferred = true;
    let e = engrave(&s);
    prints.push(fnv(&format!("{:?}", layout(&e, &s, Layout::Page { width: 60.0 }, ALL, Fingering::All))));
    assert_eq!(prints[6], prints[0]);
    assert_eq!(prints[..6], PRINTS);
}
const PRINTS: [u64; 6] = [0xd54338b707c07b5d, 0xf6d369068b5ede19, 0xe479c1468864c2da, 0x96e89fbdba96339f, 0x61b5a307e459c0ea, 0xe5ae51b05164fce2];

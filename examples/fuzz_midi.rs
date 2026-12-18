//! Damaged and unusual MIDI files through everything the app does with a file. Run it in a dev build, so that
//! debug assertions and overflow checks are on too:
//!   cargo run --offline --example fuzz_midi --config profile.dev.opt-level=2 -- [rounds, default 1] [only cases named ...]
//! Prints every distinct panic with its smallest reproduction, the number of variants and the slowest ones.
use generic_piano_learning::model::*;
use generic_piano_learning::practice::Practice;
use generic_piano_learning::progress::Progress;
use generic_piano_learning::score::{self, Layout};
use generic_piano_learning::{audio::Seq, finger, reading, smf, song};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

static WHERE: Mutex<String> = Mutex::new(String::new());

/// splitmix64
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Everything the app does with a file. Some(ms): time for load + engrave + layout; None: refused.
fn run(data: &[u8], dir: &Path) -> Option<f64> {
    let start = Instant::now();
    let song = smf::parse(data).and_then(|smf| song::from_smf(&smf, "fuzz")).ok()?;
    let engraved = score::engrave(&song);
    score::layout(&engraved, &song, Layout::Page { width: 80.0 }, 0..usize::MAX, Fingering::Moves);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    for fingering in [Fingering::Off, Fingering::Moves, Fingering::All] {
        for mode in [Layout::Strip, Layout::Page { width: 80.0 }, Layout::Page { width: 12.0 }] {
            let sc = score::layout(&engraved, &song, mode, 0..usize::MAX, fingering);
            for i in 0..sc.systems.len().min(50) {
                sc.clear_rings(i, |n| n % 2 == 0);
                sc.locate(sc.systems[i].tick0 as f64);
            }
        }
        score::layout(&engraved, &song, Layout::Strip, 1..2, fingering);
        let bars = song.bars.len() as u32 - 1;
        score::layout_with(&engraved, &song, Layout::Page { width: 30.0 }, 0..usize::MAX, fingering, score::Extras { repeat: Some((bars / 3, bars)), dip: 7.0, inferred: true, fingers: &[] });
    }
    let mut notes = song.notes.clone();
    finger::assign(&mut notes, song.key_sigs[0], &song.bars);
    Seq::compile(&song);
    for (left, right, lo, hi) in [(true, true, 21, 108), (true, false, 21, 64), (false, true, 65, 108), (false, false, 21, 108)] {
        let player = Player { left, right, lo, hi };
        let fit = song::fit(&song, player);
        song::fit_text(fit);
        let moved = song::transposed(&song, fit.shift);
        for hand in [Hand::Left, Hand::Right] {
            finger::pose(&moved.notes, hand, 0, moved.key_sigs[0]);
            finger::pose(&moved.notes, hand, moved.notes.len() / 2, moved.key_sigs[0]);
        }
        for wait in [false, true] {
            let mut p = Practice::new(&moved, player, wait, 0.8);
            for n in moved.notes.iter().take(6) {
                p.key_down(&moved, n.key, n.t0 + 0.01, false);
                p.key_down(&moved, n.key.saturating_add(1), n.t0, false);
            }
            p.advance(&moved, moved.len / 2.0);
            p.waited(&moved, moved.len / 2.0, 3.0);
            p.advance(&moved, f64::INFINITY);
            let pass = p.close_pass(&moved, 0.0, moved.len);
            let _ = (p.drift(&moved), p.timing_sentence(&moved), p.worst_keys(&moved, 3));
            let mut progress = Progress::load(dir, &moved);
            progress.record(moved.bar_at(0.0), Hand::Right, pass, -20.0, 0.1, 0.8, wait, 20_000);
            progress.finished(p.summary().accuracy, 0.8, player, 20_000, false);
            if left && right && !wait {
                progress.save(dir).expect("progress not saved");
                Progress::load(dir, &moved);
            }
        }
    }
    Some(ms)
}

/// Runs one file and catches a panic: Err(where and what).
fn check(data: &[u8], dir: &Path) -> Result<Option<f64>, String> {
    catch_unwind(AssertUnwindSafe(|| run(data, dir))).map_err(|_| WHERE.lock().unwrap().clone())
}

/// The shortest input found by cutting pieces out that still panics at the same place.
fn shrink(mut data: Vec<u8>, at: &str, dir: &Path) -> Vec<u8> {
    let mut size = data.len() / 2;
    while size > 0 {
        let mut i = 0;
        while i + size <= data.len() {
            let mut shorter = data.clone();
            shorter.drain(i..i + size);
            if check(&shorter, dir).err().as_deref() == Some(at) { data = shorter } else { i += size }
        }
        size /= 2;
    }
    data
}

fn var(mut v: u32, out: &mut Vec<u8>) {
    let mut bytes = vec![(v & 0x7F) as u8];
    while v > 0x7F {
        v >>= 7;
        bytes.push((v & 0x7F) as u8 | 0x80);
    }
    out.extend(bytes.iter().rev());
}
fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
    [id, &(body.len() as u32).to_be_bytes(), body].concat()
}
fn file(format: u16, division: u16, tracks: &[Vec<u8>]) -> Vec<u8> {
    let head = [format.to_be_bytes(), (tracks.len() as u16).to_be_bytes(), division.to_be_bytes()].concat();
    tracks.iter().fold(chunk(b"MThd", &head), |f, t| [f, chunk(b"MTrk", t)].concat())
}

/// A track of random events: odd deltas, running status used and misused, notes without ends or starts,
/// strange tempos and signatures, sysex, unknown bytes.
fn random_track(r: &mut Rng, most: usize) -> Vec<u8> {
    let mut t = vec![];
    for _ in 0..1 + r.below(most) {
        let delta = match r.below(20) { 0 => 0x0FFF_FFFF, 1 => r.below(1 << 21) as u32, 2..=9 => 0, _ => r.below(500) as u32 };
        var(delta, &mut t);
        let (ch, key) = (r.below(16) as u8, r.below(128) as u8);
        match r.below(16) {
            0..=4 => t.extend([0x90 | ch, key, r.below(128) as u8]),
            5..=6 => t.extend([0x80 | ch, key, 64]),
            7 => t.extend([key, r.below(128) as u8]), // running status, or none yet
            8 => t.extend([0xFF, 0x51, 3, r.next() as u8, r.next() as u8, r.next() as u8]),
            9 => t.extend([0xFF, 0x58, 4, [0, 255, 7, 1][r.below(4)], [0, 1, 4, 255][r.below(4)], 24, 8]),
            10 => t.extend([0xFF, 0x59, 2, r.next() as u8, r.next() as u8]),
            11 => t.extend([0xF0, 3, 1, 2, 0xF7]),
            12 => t.extend([0xC0 | ch, r.below(128) as u8]),
            13 => t.extend([0xB0 | ch, 64, r.below(128) as u8]),
            14 => t.extend([0xFF, 0x03, 5, b'L', b'e', b'f', b't', 0xFF]),
            _ => t.push([0xF1, 0xF4, 0xFE, 0xFF, 0x0A][r.below(5)]),
        }
    }
    t
}

fn main() {
    let rounds: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("fuzz-progress");
    std::panic::set_hook(Box::new(|info| {
        let what = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned());
        *WHERE.lock().unwrap() = format!("{}: {}", info.location().map_or("?".into(), |l| l.to_string()), what.unwrap_or_default());
    }));

    let mut seeds: Vec<Song> = song::builtin();
    let ranges = [(21, 108), (21, 64), (65, 108), (40, 70)].into_iter().enumerate();
    seeds.extend((1..=8).flat_map(|level| ranges.clone().map(move |(i, r)| song::build(&reading::generate(level as u64 * 7 + i as u64, level, r)))));
    let seeds: Vec<Vec<u8>> = seeds.iter().map(smf::write).collect();
    let mut cases: Vec<(String, Vec<u8>)> = vec![];
    let mut r = Rng(1);
    for round in 0..rounds {
        for (s, f) in seeds.iter().enumerate() {
            if s < 3 && round == 0 {
                cases.extend((0..f.len()).map(|n| (format!("seed {s} cut at {n}"), f[..n].to_vec())));
            }
            for k in 0..120 {
                let mut g = f.clone();
                for _ in 0..1 + k % 8 {
                    let i = r.below(g.len());
                    g[i] = if k % 3 == 0 { r.next() as u8 } else { g[i] ^ 1 << r.below(8) };
                }
                cases.push((format!("seed {s} flips {k}"), g));
            }
            let chunks: Vec<usize> = (0..f.len().saturating_sub(4)).filter(|&i| &f[i..i + 4] == b"MTrk" || &f[i..i + 4] == b"MThd").collect();
            for &at in &chunks {
                for len in [0, 1, 5, 6, 0x7FFF_FFFF, u32::MAX, r.next() as u32 % 4096] {
                    let mut g = f.clone();
                    g[at + 4..at + 8].copy_from_slice(&len.to_be_bytes());
                    cases.push((format!("seed {s} chunk at {at} length {len}"), g));
                }
            }
            let divisions = [0u16, 1, 96, 0x7FFF, 0x8000, 0xE728, 0xE250, 0xE300, 0xFF01, 0x8001].map(|v| ("division", 12, v));
            for (what, at, v) in divisions.into_iter().chain([0, 2, 3, 0xFFFF].map(|v| ("format", 8, v))) {
                let mut g = f.clone();
                g[at..at + 2].copy_from_slice(&v.to_be_bytes());
                cases.push((format!("seed {s} {what} {v:#x}"), g));
            }
        }
        for k in 0..2000 {
            let n = [0, 1, 2, 3, 16, 200][r.below(6)];
            let tracks: Vec<Vec<u8>> = (0..n).map(|_| random_track(&mut r, if n > 16 { 20 } else { 300 })).collect();
            let division = [480u16, 1, 24, 0x7FFF, 0xE728, 0xE250, 0xE100][r.below(7)];
            cases.push((format!("random {k}"), file(r.below(4) as u16, division, &tracks)));
        }
    }
    // the named unusual cases
    let notes = |ch: u8, keys: &[u8], len: u32| -> Vec<u8> {
        keys.iter().flat_map(|&k| [vec![0, 0x90 | ch, k, 80], { let mut d = vec![]; var(len, &mut d); d }, vec![0x80 | ch, k, 0]].concat()).collect()
    };
    cases.push(("no tracks".into(), file(1, 480, &[])));
    cases.push(("200 tracks".into(), file(1, 480, &(0..200).map(|i| notes((i % 16) as u8, &[i as u8 % 88 + 21], 240)).collect::<Vec<_>>())));
    cases.push(("16 channels".into(), file(0, 480, &[(0..16).flat_map(|c| notes(c, &[30 + 4 * c, 60, 90], 120)).collect()])));
    cases.push(("one chord of 2048 notes".into(), file(0, 480, &[(0..16).flat_map(|c| (0..128).flat_map(move |k| [0, 0x90 | c, k, 80])).chain([0x83, 0x60, 0xFF, 0x2F, 0]).collect()])));
    let fast = |hand: Hand| (0..8000u32).map(move |i| DraftNote { tick0: i * 30, tick1: i * 30 + 30, key: if hand == Hand::Left { 36 + (i % 24) as u8 } else { 60 + (i * 7 % 36) as u8 }, vel: 80, hand });
    let dense = Draft { title: "Dense".into(), notes: fast(Hand::Left).chain(fast(Hand::Right)).collect(), bpm: 60.0, time: (4, 4), key: None };
    cases.push(("16,000 sixty-fourth notes".into(), smf::write(&song::build(&dense))));
    cases.push(("same key overlaps".into(), file(0, 480, &[vec![0, 0x90, 60, 80, 10, 0x90, 60, 80, 10, 0x90, 60, 80, 0, 0x80, 60, 0, 5, 0x80, 60, 0]])));
    cases.push(("offs without ons".into(), file(0, 480, &[vec![0, 0x80, 60, 0, 10, 0x80, 61, 0, 0, 0x90, 62, 80, 0x60, 0x80, 62, 0]])));
    cases.push(("ons without offs".into(), file(0, 480, &[vec![0, 0x90, 60, 80, 0x83, 0x60, 0x90, 64, 80, 0, 0xFF, 0x2F, 0]])));
    for (tempo, sig) in [([0u8, 0, 0], [0u8, 0]), ([0xFF, 0xFF, 0xFF], [255, 0]), ([0, 0, 1], [7, 4]), ([7, 0xA1, 0x20], [3, 3])] {
        let head = [vec![0, 0xFF, 0x51, 3], tempo.to_vec(), vec![0, 0xFF, 0x58, 4, sig[0], sig[1], 24, 8]].concat();
        cases.push((format!("tempo {tempo:?} time {sig:?}"), file(1, 480, &[head, notes(0, &[60, 62, 64, 65, 67], 480)])));
    }
    let long = (0..14_400u32).flat_map(|q| [(q, 60 + (q % 12) as u8, Hand::Right), (q, 48 - (q % 5) as u8, Hand::Left)]);
    let long = long.map(|(q, key, hand)| DraftNote { tick0: q * 480, tick1: q * 480 + 470, key, vel: 80, hand }).collect();
    cases.push(("2-hour song".into(), smf::write(&song::build(&Draft { title: "Long".into(), notes: long, bpm: 120.0, time: (4, 4), key: None }))));

    let only = std::env::args().nth(2).unwrap_or_default();
    cases.retain(|c| c.0.contains(&only));
    let start = Instant::now();
    let (mut panicked, mut found) = (0, Vec::<(String, String, Vec<u8>)>::new());
    let mut slow: Vec<(f64, String, usize)> = vec![];
    for (i, (name, data)) in cases.iter().enumerate() {
        if i % 1000 == 0 {
            eprintln!("{i} of {} ...", cases.len());
        }
        match check(data, &dir) {
            Ok(Some(ms)) => slow.push((ms, name.clone(), data.len())),
            Ok(None) => {}
            Err(at) => {
                panicked += 1;
                if !found.iter().any(|f| f.0 == at) {
                    eprintln!("PANIC in {name}: {at}");
                    found.push((at.clone(), name.clone(), shrink(data.clone(), &at, &dir)));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    slow.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (n, loaded) = (cases.len(), slow.len());
    println!("{n} variants: {loaded} loaded, {} refused, {panicked} panicked ({} distinct), {:.1} s", n - loaded - panicked, found.len(), start.elapsed().as_secs_f64());
    for (ms, name, len) in slow.iter().take(5) {
        println!("slowest: {ms:.1} ms load + engrave + layout, {name} ({len} bytes)");
    }
    for (at, name, data) in &found {
        let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
        println!("\nPANIC {at}\n  first seen in: {name}\n  smallest file ({} bytes): {}", data.len(), hex.join(" "));
    }
}

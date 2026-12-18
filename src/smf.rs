//! Standard MIDI File reader and writer. The reader never panics on any input.
use crate::model::{Hand, KeySig, PPQ, Song, TimeSig};
use crate::text;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawNote {
    pub tick0: u32, // already normalised to 480 per quarter
    pub tick1: u32, // > tick0
    pub key: u8,
    pub vel: u8,
    pub ch: u8,
}
#[derive(Default, Debug)]
pub struct Track {
    pub name: String,
    pub notes: Vec<RawNote>,          // sorted by tick0
    pub program: [u8; 16],            // first program change per channel, 255 = none
    pub pedal: Vec<(u32, u8, bool)>,  // (tick, channel, down): controller 64, down = value >= 64
}
#[derive(Default, Debug)]
pub struct Smf {
    pub tracks: Vec<Track>,       // tracks without notes, pedal and instrument are dropped (their tempo/meta events are kept below)
    pub tempo: Vec<(u32, u32)>,   // (tick, microseconds per quarter), sorted, deduplicated; may be empty
    pub time_sigs: Vec<TimeSig>,  // may be empty
    pub key_sigs: Vec<KeySig>,    // may be empty
    pub metric: bool,             // false for SMPTE time division
    pub end_tick: u32,
}

const MAX_NOTES: usize = 1_000_000;
const MAX_TRACKS: usize = 1024;

/// What is left to read. Every read past the end is `None`.
struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn be16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn be32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// Variable-length number, at most four bytes.
    fn var(&mut self) -> Option<u32> {
        let mut v = 0;
        for _ in 0..4 {
            let b = self.u8()?;
            v = v << 7 | (b & 0x7F) as u32;
            if b < 0x80 {
                break;
            }
        }
        Some(v)
    }
}

/// File ticks -> 480 per quarter.
#[derive(Clone, Copy)]
struct Scale {
    mul: u128,
    div: u128,
    start: u32, // where this track begins (format 2)
}
impl Scale {
    fn tick(self, raw: u64) -> Result<u32, String> {
        let t = (raw as u128 * self.mul + self.div / 2) / self.div + self.start as u128;
        if t > u32::MAX as u128 / 4 { Err(text::t("error.too_long").into()) } else { Ok(t as u32) }
    }
}

pub fn parse(data: &[u8]) -> Result<Smf, String> {
    let start = match data.starts_with(b"RIFF") {
        true => data[..data.len().min(1 << 16)].windows(4).position(|w| w == b"MThd"),
        false => data.starts_with(b"MThd").then_some(0),
    };
    let mut c = Cursor(&data[start.ok_or(text::t("error.not_midi"))? + 4..]);
    let head = c.be32().and_then(|len| c.take(len as usize)).ok_or(text::t("error.cut_off"))?;
    let mut h = Cursor(head);
    let (Some(format), Some(_), Some(division)) = (h.be16(), h.be16(), h.be16()) else {
        return Err(text::t("error.header").into());
    };
    let mut smf = Smf { metric: division < 0x8000, ..Default::default() };
    let mut scale = match division.to_be_bytes() {
        _ if smf.metric => Scale { mul: PPQ as u128, div: division as u128, start: 0 },
        // SMPTE: frames per second (29 means 29.97) times ticks per frame, read as 120 quarters per minute.
        [fps, sub] => {
            let (frames, seconds) = match 256 - fps as u128 {
                29 => (30_000, 1001),
                f => (f, 1),
            };
            Scale { mul: 2 * PPQ as u128 * seconds, div: frames * sub as u128, start: 0 }
        }
    };
    if scale.div == 0 {
        return Err(text::t("error.header").into());
    }
    let mut notes = 0;
    let mut tracks = 0;
    while let (Some(id), Some(len)) = (c.take(4), c.be32()) {
        // A track cut off by the end of the file still plays up to there.
        let body = c.take((len as usize).min(c.0.len())).unwrap_or_default();
        if id != b"MTrk" {
            continue;
        }
        tracks += 1;
        if tracks > MAX_TRACKS {
            break;
        }
        let (track, end) = read_track(body, scale, &mut smf, &mut notes)?;
        smf.end_tick = smf.end_tick.max(end);
        if format == 2 {
            scale.start = end;
        }
        if !track.notes.is_empty() || !track.pedal.is_empty() || track.program != [255; 16] {
            smf.tracks.push(track);
        }
    }
    if !smf.metric {
        smf.tempo.clear();
    }
    // In tick order; of several at one tick the last one counts.
    smf.tempo.sort_by_key(|t| t.0);
    smf.tempo.dedup_by(|b, a| a.0 == b.0 && { *a = *b; true });
    smf.time_sigs.sort_by_key(|t| t.tick);
    smf.time_sigs.dedup_by(|b, a| a.tick == b.tick && { *a = *b; true });
    smf.key_sigs.sort_by_key(|t| t.tick);
    smf.key_sigs.dedup_by(|b, a| a.tick == b.tick && { *a = *b; true });
    Ok(smf)
}

/// Returns the track and its end tick. Tempo and signatures go to `smf`. `count`: notes of the whole file so far.
fn read_track(body: &[u8], scale: Scale, smf: &mut Smf, count: &mut usize) -> Result<(Track, u32), String> {
    let mut t = Track { program: [255; 16], ..Default::default() };
    let mut open: Vec<Option<(u32, u8)>> = vec![None; 16 * 128]; // per channel and key: start and velocity
    let mut c = Cursor(body);
    let (mut raw, mut status) = (0u64, 0u8);
    let mut close = |t: &mut Track, slot: &mut Option<(u32, u8)>, ch: u8, key: u8, now: u32| {
        if let Some((tick0, vel)) = slot.take() {
            *count += 1;
            t.notes.push(RawNote { tick0, tick1: now.max(tick0 + 1), key, vel, ch });
        }
        if *count > MAX_NOTES { Err(text::t("error.too_many").to_string()) } else { Ok(()) }
    };
    // Running out of bytes anywhere ends the track.
    while let Some(delta) = c.var() {
        raw += delta as u64;
        let now = scale.tick(raw)?;
        let Some(first) = c.u8() else { break };
        let mut data = None;
        if first < 0x80 {
            data = Some(first);
        } else if first < 0xF0 {
            status = first;
        }
        if first == 0xFF {
            let (Some(kind), Some(len)) = (c.u8(), c.var()) else { break };
            let Some(m) = c.take(len as usize) else { break };
            match (kind, m) {
                (0x03, _) if t.name.is_empty() => {
                    t.name = String::from_utf8_lossy(&m[..m.len().min(256)]).chars().take(64).collect();
                }
                (0x51, &[a, b, c, ..]) => {
                    smf.tempo.push((now, u32::from_be_bytes([0, a, b, c]).clamp(10_000, 10_000_000)));
                }
                (0x58, &[num @ 1..=32, dd @ 1..=4, ..]) => smf.time_sigs.push(TimeSig { tick: now, num, den: 1 << dd }),
                (0x59, &[sf, mi, ..]) if (-7..=7).contains(&(sf as i8)) => {
                    smf.key_sigs.push(KeySig { tick: now, sharps: sf as i8, minor: mi == 1 });
                }
                (0x2F, _) => break,
                _ => {}
            }
            continue;
        }
        if first == 0xF0 || first == 0xF7 {
            if c.var().and_then(|len| c.take(len as usize)).is_none() {
                break;
            }
            continue;
        }
        if first > 0xF0 || status == 0 {
            return Err(text::t("error.track").into());
        }
        let Some(a) = data.or_else(|| c.u8()) else { break };
        let a = a & 0x7F;
        let ch = status & 15;
        let b = match status & 0xF0 {
            0xC0 | 0xD0 => 0,
            _ => match c.u8() {
                Some(b) => b & 0x7F,
                None => break,
            },
        };
        let slot = &mut open[ch as usize * 128 + a as usize];
        match status & 0xF0 {
            0x90 if b > 0 => {
                close(&mut t, slot, ch, a, now)?;
                *slot = Some((now, b));
            }
            0x80 | 0x90 => close(&mut t, slot, ch, a, now)?,
            0xB0 if a == 64 => t.pedal.push((now, ch, b >= 64)),
            0xC0 if t.program[ch as usize] == 255 => t.program[ch as usize] = a,
            _ => {}
        }
    }
    let end = scale.tick(raw)?;
    for (i, slot) in open.iter_mut().enumerate() {
        close(&mut t, slot, (i / 128) as u8, (i % 128) as u8, end)?;
    }
    t.notes.sort_by_key(|n| n.tick0);
    Ok((t, end))
}

/// Format 1, 480 ticks per quarter: track 0 tempo / time / key, track 1 "Right hand" (channel 0), track 2 "Left hand" (channel 1).
/// `parse(&write(song))` gives the same notes and hands back.
pub fn write(song: &Song) -> Vec<u8> {
    let mut head: Vec<(u32, Vec<u8>)> = vec![(0, text(&song.title))];
    for s in &song.time_sigs {
        head.push((s.tick, vec![0xFF, 0x58, 4, s.num, s.den.trailing_zeros() as u8, 24, 8]));
    }
    for k in &song.key_sigs {
        head.push((k.tick, vec![0xFF, 0x59, 2, k.sharps as u8, k.minor as u8]));
    }
    for t in &song.tempo {
        let [_, a, b, c] = t.us_per_quarter.to_be_bytes();
        head.push((t.tick, vec![0xFF, 0x51, 3, a, b, c]));
    }
    head.sort_by_key(|e| e.0);
    let mut out = b"MThd\0\0\0\x06\0\x01\0\x03".to_vec();
    out.extend((PPQ as u16).to_be_bytes());
    chunk(&mut out, &head);
    for (ch, hand, name) in [(0, Hand::Right, "Right hand"), (1, Hand::Left, "Left hand")] {
        let mut ev = vec![(0, text(name))];
        for n in song.notes.iter().filter(|n| n.hand == hand) {
            ev.push((n.tick0, vec![0x90 | ch, n.key, n.vel.max(1)]));
            ev.push((n.tick1, vec![0x80 | ch, n.key, 64]));
        }
        // the pedal on both hands' channels, as a keyboard sends it: a reader that takes one track still has it
        for &(t, down) in &song.pedal {
            ev.push((song.sec_to_tick(t).round() as u32, vec![0xB0 | ch, 64, if down { 127 } else { 0 }]));
        }
        ev.sort_by_key(|e| (e.0, e.1[0] & 0xF0 == 0x90)); // a repeated key is released before it is pressed again
        chunk(&mut out, &ev);
    }
    out
}
fn text(s: &str) -> Vec<u8> {
    let mut e = vec![0xFF, 0x03];
    put_var(&mut e, s.len() as u32);
    e.extend(s.bytes());
    e
}
fn put_var(out: &mut Vec<u8>, v: u32) {
    for shift in [21, 14, 7] {
        if v >> shift > 0 {
            out.push((v >> shift) as u8 | 0x80);
        }
    }
    out.push(v as u8 & 0x7F);
}
fn chunk(out: &mut Vec<u8>, events: &[(u32, Vec<u8>)]) {
    out.extend(b"MTrk\0\0\0\0");
    let start = out.len();
    let mut now = 0;
    for (tick, bytes) in events {
        put_var(out, tick - now);
        out.extend(bytes);
        now = *tick;
    }
    out.extend([0, 0xFF, 0x2F, 0]);
    let len = (out.len() - start) as u32;
    out[start - 4..start].copy_from_slice(&len.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{builtin, from_smf};

    fn file(format: u16, division: u16, tracks: &[&[u8]]) -> Vec<u8> {
        let mut f = b"MThd\0\0\0\x06".to_vec();
        for v in [format, tracks.len() as u16, division] {
            f.extend(v.to_be_bytes());
        }
        for t in tracks {
            f.extend(b"MTrk");
            f.extend((t.len() as u32).to_be_bytes());
            f.extend(*t);
        }
        f
    }
    fn notes(s: &Smf) -> Vec<(u32, u32, u8)> {
        s.tracks.iter().flat_map(|t| &t.notes).map(|n| (n.tick0, n.tick1, n.key)).collect()
    }

    #[test]
    fn events() {
        // running status, velocity 0 as release, running status kept over a text event, a note left open, sysex, program, pedal
        let t = [
            0, 0xC2, 5, 0, 0xB2, 64, 127, 0, 0x92, 60, 80, 48, 60, 0, 0, 0xFF, 1, 1, b'x', 0, 62, 70, 0x81, 0x00, 62, 0, 0, 0xF0, 2, 1, 0xF7,
            0, 0x92, 64, 1, 96, 0xFF, 0x2F, 0, 0x55,
        ];
        let s = parse(&file(0, 96, &[&t])).unwrap();
        assert_eq!(notes(&s), [(0, 240, 60), (240, 880, 62), (880, 1360, 64)]);
        assert_eq!((s.tracks[0].program[2], s.tracks[0].program[0], s.end_tick), (5, 255, 1360));
        assert_eq!(s.tracks[0].pedal, [(0, 2, true)]);
        // pressing an open note again ends it there
        assert_eq!(notes(&parse(&file(0, 480, &[&[0, 0x90, 60, 9, 100, 60, 9, 100, 60, 0]])).unwrap()), [(0, 100, 60), (100, 200, 60)]);
    }
    #[test]
    fn formats_and_wrappers() {
        let note = [0, 0x90, 60, 80, 96, 60, 0];
        let tempo = [0, 0xFF, 0x51, 3, 0x0F, 0x42, 0x40, 96, 0xFF, 0x51, 3, 0x03, 0xD0, 0x90];
        let s = parse(&file(1, 96, &[&tempo, &note, &note])).unwrap();
        assert_eq!((notes(&s).len(), s.tempo.clone()), (2, vec![(0, 1_000_000), (480, 250_000)]));
        let song = from_smf(&parse(&file(1, 96, &[&tempo, &[96, 0x90, 60, 80, 96, 60, 0]])).unwrap(), "").unwrap();
        assert_eq!((song.notes[0].t0, song.notes[0].t1), (1.0, 1.25));
        for t in [0.0, 200.0, 480.0, 700.0, 5000.0] {
            assert!((song.sec_to_tick(song.tick_to_sec(t)) - t).abs() < 1e-6);
        }
        // format 2: one track after the other
        assert_eq!(notes(&parse(&file(2, 96, &[&note, &note])).unwrap()), [(0, 480, 60), (480, 960, 60)]);
        // SMPTE, 25 frames of 40: 1000 ticks per second
        let s = parse(&file(0, 0xE728, &[&[0, 0x90, 60, 80, 0x87, 0x68, 60, 0]])).unwrap();
        assert!(!s.metric && (from_smf(&s, "").unwrap().notes[0].t1 - 1.0).abs() < 1e-9);
        let plain = file(0, 96, &[&note]);
        let riff = [b"RIFF\x2A\0\0\0RMIDdata\x22\0\0\0", &plain[..]].concat();
        assert_eq!(notes(&parse(&riff).unwrap()), [(0, 480, 60)]);
        // a track cut off by the end of the file plays up to there
        assert_eq!(notes(&parse(&plain[..plain.len() - 3]).unwrap()), [(0, 1, 60)]);
        for bad in [&b""[..], b"RIFF", b"MThd", b"hello", &file(0, 0, &[&note]), &file(0, 96, &[&[0, 60, 80]]), &file(0, 96, &[&[0, 0xF4]])] {
            assert!(parse(bad).is_err());
        }
        // a million notes is the limit: 3 bytes each
        let many = [[0, 0x90, 60, 80].as_slice(), &[1, 60, 80].repeat(MAX_NOTES + 1)].concat();
        assert!(parse(&file(0, 96, &[&many])).is_err());
    }
    /// The whole way a stranger's file goes.
    fn swallow(data: &[u8]) {
        if let Ok(song) = parse(data).and_then(|s| from_smf(&s, "x")) {
            assert!(song.bars.len() >= 2 && song.len.is_finite() && song.notes.iter().all(|n| n.t1 > n.t0 && n.tick1 > n.tick0 && n.t1 <= song.len + 1e-9));
        }
    }
    #[test]
    fn damaged_files() {
        let ode = write(&builtin()[0]);
        for n in 0..ode.len() {
            swallow(&ode[..n]);
        }
        let mut x = 7u32;
        let mut rnd = || {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 8) as usize
        };
        for _ in 0..3000 {
            let mut d = ode.clone();
            for _ in 0..1 + rnd() % 8 {
                let i = rnd() % d.len();
                d[i] = rnd() as u8;
            }
            swallow(&d);
            let noise: Vec<u8> = (0..200).map(|_| rnd() as u8).collect();
            swallow(&file(rnd() as u16 % 3, rnd() as u16, &[&noise, &noise[50..]]));
        }
    }
    /// The slowest inputs found for each stage: they must end in a moment, not in minutes.
    #[test]
    fn hostile_files() {
        let t = std::time::Instant::now();
        // half a million notes on every key with hardly any time between them
        let mut dense = vec![];
        for i in 0..500_000u32 {
            dense.extend([(i % 64 == 0) as u8, 0x90 | (i % 9) as u8, (i * 37 % 128) as u8, 80]);
        }
        swallow(&file(0, 480, &[&dense]));
        // the same on every channel, held for ever
        swallow(&file(1, 32767, &[&dense, &dense[..1_000_000]]));
        // 1/16 bars as long as a file may be, then far longer
        for top in [[0x91, 0xFF, 0xFF, 0x7F], [0xFF, 0xFF, 0xFF, 0x7F]] {
            swallow(&file(0, 480, &[&[&[0, 0xFF, 0x58, 4, 1, 4, 24, 8, 0, 0x90, 60, 80], &top[..], &[60, 0]].concat()]));
        }
        println!("hostile files: {:?}", t.elapsed());
        assert!(t.elapsed().as_secs() < 30);
    }
    #[test]
    fn written_files_come_back_the_same() {
        let mut songs = builtin();
        let own = songs.len();
        songs.extend(builtin().into_iter().map(|mut s| {
            s.notes.retain(|n| n.hand == Hand::Right);
            s
        }));
        // a kept take with the pedal: up and down again within a sixteenth, as at a change
        let bar = |s: &Song, i: usize| s.bars[i].t;
        songs[0].pedal = vec![(0.0, true), (bar(&songs[0], 1), false), (bar(&songs[0], 1) + 0.15, true), (bar(&songs[0], 2), false)];
        songs[own].pedal = songs[0].pedal.clone();
        for (i, s) in songs.iter().enumerate() {
            let back = from_smf(&parse(&write(s)).unwrap(), &s.title).unwrap();
            let list = |s: &Song| s.notes.iter().map(|n| (n.tick0, n.tick1, n.key, n.hand, n.vel)).collect::<Vec<_>>();
            assert_eq!(list(&back), list(s));
            assert!(i >= own || (back.hash == s.hash && back.bars.len() == s.bars.len() && (back.len - s.len).abs() < 1e-3));
            assert!(!back.key_detected && back.key_sigs == s.key_sigs);
            assert_eq!(back.pedal.len(), s.pedal.len(), "{}", s.title);
            assert!(back.pedal.iter().zip(&s.pedal).all(|(a, b)| a.1 == b.1 && (a.0 - b.0).abs() < 1e-3));
        }
        let mut v = vec![];
        [0, 127, 128, 16383, 16384, 0x0FFF_FFFF].iter().for_each(|&n| put_var(&mut v, n));
        let mut c = Cursor(&v);
        assert_eq!([(); 6].map(|_| c.var().unwrap()), [0, 127, 128, 16383, 16384, 0x0FFF_FFFF]);
    }
}

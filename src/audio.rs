//! Realtime engine: WASAPI stream + synth + song sequencer on the audio thread.
//! The audio thread is the master clock and owns the song position.
use crate::ffi;
use crate::model::*;
use rtrb::{Consumer, Producer, RingBuffer};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU8, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(name: *const u16, index: *mut u32) -> isize;
}

#[derive(Clone)]
pub struct Opts {
    pub shared: bool,
    pub bench: bool,
    pub probe: Option<usize>,
    pub raw: bool, // console program: every MIDI message goes straight to the synth, with the greeting on connect
    pub period_ms: f64,
    pub gain: f32, // 0 = silent run: the synth plays, the device gets zeros, and midi_in skips the keyboard's wake-up note
    pub sf2: std::path::PathBuf,
}

/// A message from the piano keyboard, stamped in the MIDI callback. `t`: QPC time in 100 ns units. A press carries
/// the sounding velocity in `msg` (through `dynamics::curve`) and the keyboard's own in `raw`.
#[derive(Clone, Copy)]
pub struct Ev {
    pub msg: [u8; 3],
    pub t: i64,
    pub raw: u8,
}

// Synth channels. Backing notes keep their file channel; those on file channels 13..=15 move to a free one.
pub const CH_LEFT: u8 = 13;
pub const CH_RIGHT: u8 = 14;
pub const CH_LIVE: u8 = 15; // everything the person plays: piano keyboard, computer keyboard, mouse
pub const CH_CLICK: u8 = 16; // metronome: not a synth channel; the audio thread makes the click itself (76 strong, 77 weak)
const WIDTH: f32 = 0.3; // stereo width of the synth: its piano pans each key up to 12 dB to one side, one ear on headphones

const ALL_OFF: u8 = 0xFF; // internal message of `bench` and `probe`: silence everything now
const CHORD: f64 = 0.035; // piano onsets this close to the first one are one chord
const EARLY: f64 = 0.30; // a key pressed up to this long (real seconds) before its wait gate counts
const TAIL: f64 = 0.6; // real seconds after the last bar before the song counts as ended (more than the judging window)
const EPS: f64 = 1e-6; // song times closer than this are the same moment
const HOLD: i64 = 30 * 10_000_000; // without a keyboard, keep the sound card this long after the last sound
const STALE: i64 = 2_000_000; // a key pressed longer ago than this (device down) is shown but not sounded
const NEVER: f64 = f64::NEG_INFINITY;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Off = 0,
    Pedal = 1, // key = 0, vel = 127 down / 0 up; sent to CH_LEFT and CH_RIGHT
    On = 2,
}
/// One sequencer event. `Seq::ev` is sorted by (t, kind).
#[derive(Clone, Copy, Debug)]
pub struct SeqEv {
    pub t: f64,       // song seconds
    pub note: NoteId, // NO_NOTE for backing and pedal
    pub group: u32,   // chord id: piano note-ons whose onsets lie within 35 ms share one
    pub kind: Kind,
    pub ch: u8, // CH_LEFT / CH_RIGHT for piano notes
    pub key: u8,
    pub vel: u8,
}
/// A song compiled for the audio thread. Immutable, shared through `Arc`.
pub struct Seq {
    pub ev: Vec<SeqEv>,
    pub beats: Vec<(f64, bool)>, // (song seconds, first beat of a bar); covers the whole song
    pub bars: Vec<f64>,          // bar starts + end, from Song::bars
    pub programs: [u8; 16],
    pub len: f64,
}
impl Seq {
    pub fn compile(song: &Song) -> Seq {
        let mut ev = Vec::with_capacity(2 * (song.notes.len() + song.backing.len()) + song.pedal.len());
        // An end at or before its start would sort first and leave the note sounding.
        let end = |t0: f64, t1: f64| t1.max(t0 + 0.01);
        let (mut group, mut first) = (0, NEVER);
        for (i, n) in song.notes.iter().enumerate() {
            if n.t0 - first > CHORD {
                (group, first) = (group + 1, n.t0);
            }
            let ch = if n.hand == Hand::Left { CH_LEFT } else { CH_RIGHT };
            let on = SeqEv { t: n.t0, note: i as NoteId, group, kind: Kind::On, ch, key: n.key, vel: n.vel };
            ev.extend([on, SeqEv { t: end(n.t0, n.t1), kind: Kind::Off, vel: 0, ..on }]);
        }
        // 13..=15 are the app's own: an instrument there moves to a channel the file leaves free (not the drums')
        let used = song.backing.iter().fold(0u16, |m, n| m | 1 << n.ch);
        let mut free = (0..CH_LEFT).filter(|&c| c != 9 && used >> c & 1 == 0);
        let (mut to, mut programs) = ([None::<u8>; 16], song.programs);
        for c in (CH_LEFT..16).filter(|&c| used >> c & 1 == 1) {
            to[c as usize] = free.next();
            if let Some(f) = to[c as usize] {
                programs[f as usize] = song.programs[c as usize];
            }
        }
        for n in &song.backing {
            let Some(ch) = (if n.ch < CH_LEFT { Some(n.ch) } else { to[n.ch as usize & 15] }) else { continue };
            let on = SeqEv { t: n.t0, note: NO_NOTE, group: 0, kind: Kind::On, ch, key: n.key, vel: n.vel };
            ev.extend([on, SeqEv { t: end(n.t0, n.t1), kind: Kind::Off, vel: 0, ..on }]);
        }
        let pedal = |&(t, down): &(f64, bool)| SeqEv { t, note: NO_NOTE, group: 0, kind: Kind::Pedal, ch: CH_LEFT, key: 0, vel: if down { 127 } else { 0 } };
        ev.extend(song.pedal.iter().map(pedal));
        ev.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.kind.cmp(&b.kind)));

        let mut beats = vec![];
        for w in song.bars.windows(2) {
            let unit = PPQ * 4 / w[0].den as u32 * if w[0].den == 8 && w[0].num % 3 == 0 { 3 } else { 1 };
            beats.push((w[0].t, true));
            beats.extend((w[0].tick + unit..w[1].tick).step_by(unit as usize).map(|t| (song.tick_to_sec(t as f64), false)));
        }
        Seq { ev, beats, bars: song.bars.iter().map(|b| b.t).collect(), programs, len: song.len }
    }
    /// Beat number `i`. Negative: the first bar's beats continued to the left, for a count-in before the song.
    fn beat(&self, i: i64) -> Option<(f64, bool)> {
        if i >= 0 {
            return self.beats.get(i as usize).copied();
        }
        let per_bar = 1 + self.beats.iter().skip(1).take_while(|b| !b.1).count() as i64;
        Some((i as f64 * self.first_beat(), i % per_bar == 0))
    }
    fn first_beat(&self) -> f64 {
        self.beats.get(1).map_or(self.bars[1], |b| b.0)
    }
    /// Length of the beat at `t` (song seconds).
    fn beat_at(&self, t: f64) -> f64 {
        let i = self.beat_from(t.max(0.0)).max(0) as usize;
        match (self.beats.get(i), self.beats.get(i + 1)) {
            (Some(a), Some(b)) if b.0 > a.0 => b.0 - a.0,
            _ => self.first_beat(),
        }
    }
    /// For the bar containing `t`: which of its beats is the next one (0 = its first), and how many it has.
    fn bar_beats(&self, t: f64) -> (i64, i64) {
        let t = t.max(0.0);
        let i = self.bars.partition_point(|&b| b <= t + EPS).clamp(1, self.bars.len().max(2) - 1);
        let (a, b) = (self.bars[i - 1], self.bars.get(i).copied().unwrap_or(f64::INFINITY));
        let first = self.beats.partition_point(|x| x.0 < a - EPS);
        let n = self.beats.partition_point(|x| x.0 < b - EPS).saturating_sub(first).max(1) as i64;
        ((self.beat_from(t) - first as i64).clamp(0, n - 1) % n, n)
    }
    /// The first beat at or after `t`.
    fn beat_from(&self, t: f64) -> i64 {
        if t < -EPS { ((t - EPS) / self.first_beat()).ceil() as i64 } else { self.beats.partition_point(|b| b.0 < t - EPS) as i64 }
    }
    /// Length of the bar containing `t`.
    fn bar_len(&self, t: f64) -> f64 {
        let i = self.bars.partition_point(|&b| b <= t + EPS).clamp(1, self.bars.len() - 1);
        self.bars[i] - self.bars[i - 1]
    }
}

/// UI -> audio thread. Applied at the next audio wake-up (<= one period, ~3 ms).
pub enum Cmd {
    Load(Arc<Seq>), // replaces the song: position 0, paused
    Unload,
    /// from: seek there first, in the same step. count_in: one bar of clicks before the position.
    /// Without it, keys held right now count for the first chord (wait mode).
    Play { from: Option<f64>, count_in: bool },
    CountIn(bool), // one bar of clicks before every loop pass too (never in wait mode)
    Pause,
    Seek(f64), // song seconds; keeps playing if it was
    Speed(f32), // 0.25..=1.5
    Loop(Option<(f64, f64)>), // song seconds, bar aligned by the UI
    Silent(Option<u8>), // this key makes no sound and opens no gate (the "hold to restart" key)
    Wait(bool),
    Player(Player),
    Metronome(bool),
    Standing(bool), // whether the metronome also clicks while the song stands still (off for sight-reading)
    Others(bool), // false: the hand the person does not play is silent (unless they play neither: listening)
    /// Advanced mode follows the pedal: while the person plays a hand, their pedal sustains both piano hands and the
    /// song's written pedal is not played. Listening, the written pedal plays as always.
    OwnPedal(bool),
    Note { key: u8, vel: u8, on: bool, t: i64 }, // computer keyboard and mouse
    Shared(bool), // audio mode; reopens the device
    Gain(f32),
    Quit,
}

/// Audio thread -> UI: every key press and release of the person, with the song position they heard at that moment.
#[derive(Clone, Copy, Debug)]
pub struct LiveEv {
    pub key: u8,
    pub vel: u8,
    pub on: bool,
    pub piano: bool, // true: from the piano keyboard; false: computer keyboard or mouse (Cmd::Note)
    pub raw: u8,     // a press of the piano keyboard: its velocity before the curve, for learning the touch; else 0
    pub pos: f64,    // song seconds; meaningless when nothing is loaded
    pub t: i64,      // QPC, 100 ns
    pub halted: bool, // wait mode: the song stood at a chord when the key went down; only that chord's keys count
}

/// Audio thread -> UI: the sustain pedal of the piano keyboard went down or up, with the song position heard then.
/// Only changes are sent. The keyboard cannot say that a pedal is plugged in: the first event is the first sign of one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FootEv {
    pub down: bool,
    pub pos: f64,     // song seconds, as `LiveEv::pos`
    pub t: i64,       // QPC, 100 ns
    pub halted: bool, // wait mode: the song stood at a chord
}

pub const PLAYING: u32 = 1; // the position moves (or would, see HALTED)
pub const HALTED: u32 = 2; // wait mode: stopped at `pos`, waiting for keys
pub const ENDED: u32 = 4; // reached the end; cleared by Seek/Play
pub const LOADED: u32 = 8;

/// A consistent copy of the song clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    pub pos: f64,   // song seconds that are HEARD at time `at`
    pub at: i64,    // QPC, 100 ns
    pub rate: f32,  // song seconds per second right now: speed, or 0 when paused / halted / device closed
    pub limit: f64, // the position cannot pass this until the player acts (wait gate); f64::INFINITY otherwise
    pub epoch: u32, // +1 at every jump: load, seek, loop wrap, count-in start
    pub flags: u32,
    pub count_to: f64, // a count-in is running until the position reaches this; f64::NEG_INFINITY otherwise
    pub passes: u32,   // loop wraps since the last Load: the UI closes a practice pass when it changes
}

/// See `Shared::sound`. `state` as in `Shared::audio`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sound {
    pub state: u8,
    pub mean_ms: Option<f64>,
    pub keys: u64,
}
#[derive(Default)]
pub struct Stats {
    pub notes: AtomicU64,
    pub sum: AtomicI64,
    pub max: AtomicI64,
    pub late: AtomicU64,
    pub last_rx: AtomicI64,
}

/// Everything the threads share. Only atomics; the song clock fields form a seqlock written by the audio thread.
#[derive(Default)]
pub struct Shared {
    seq: AtomicU32, // odd while the audio thread is writing the eight fields below
    pos: AtomicU64,
    at: AtomicI64,
    rate: AtomicU32,
    limit: AtomicU64,
    epoch: AtomicU32,
    flags: AtomicU32,
    count_to: AtomicU64,
    passes: AtomicU32,
    pub kbd: AtomicBool,     // piano keyboard connected (midi_in)
    pub reopen: AtomicBool,  // default output device changed (midi_in); audio thread reopens and clears it
    pub audio: AtomicU8,     // 0 closed, 1 direct (exclusive), 2 shared, 3 failed (see `error`)
    pub hwnd: AtomicIsize,   // window to wake, 0 = none
    pub ui_idle: AtomicBool, // UI is blocked in GetMessage and wants a WM_APP when something happens
    pub stats: Stats,
    pub touch: AtomicU32, // the learnt range as `Range::packed`, 0 until learnt: read by the curve in the MIDI callback
    pub error: Mutex<String>, // written outside the realtime loop only
}
impl Shared {
    /// The output as it is now and, if keys were played on it, their mean delay from key to sound in ms and how many.
    pub fn sound(&self) -> Sound {
        let n = self.stats.notes.load(Relaxed);
        let mean = (n > 0).then(|| self.stats.sum.load(Relaxed) as f64 / n as f64 / 1e4);
        Sound { state: self.audio.load(SeqCst), mean_ms: mean, keys: n }
    }
    pub fn snapshot(&self) -> Snapshot {
        loop {
            let seq = self.seq.load(SeqCst);
            let s = Snapshot {
                pos: f64::from_bits(self.pos.load(SeqCst)),
                at: self.at.load(SeqCst),
                rate: f32::from_bits(self.rate.load(SeqCst)),
                limit: f64::from_bits(self.limit.load(SeqCst)),
                epoch: self.epoch.load(SeqCst),
                flags: self.flags.load(SeqCst),
                count_to: f64::from_bits(self.count_to.load(SeqCst)),
                passes: self.passes.load(SeqCst),
            };
            if seq.is_multiple_of(2) && self.seq.load(SeqCst) == seq {
                return s;
            }
            std::hint::spin_loop();
        }
    }
    /// Audio thread only.
    fn publish(&self, s: Snapshot) {
        self.seq.fetch_add(1, SeqCst);
        self.pos.store(s.pos.to_bits(), SeqCst);
        self.at.store(s.at, SeqCst);
        self.rate.store(s.rate.to_bits(), SeqCst);
        self.limit.store(s.limit.to_bits(), SeqCst);
        self.epoch.store(s.epoch, SeqCst);
        self.flags.store(s.flags, SeqCst);
        self.count_to.store(s.count_to.to_bits(), SeqCst);
        self.passes.store(s.passes, SeqCst);
        self.seq.fetch_add(1, SeqCst);
    }
    /// Any thread except the audio thread's realtime loop.
    pub fn wake_ui(&self) {
        let hwnd = self.hwnd.load(SeqCst);
        if hwnd != 0 && self.ui_idle.swap(false, SeqCst) {
            unsafe { ffi::PostMessageW(hwnd, ffi::WM_APP, 0, 0) };
        }
    }
}

/// In wait mode the song cannot pass `t` before the keys in `need` were pressed.
#[derive(Clone, Copy)]
struct Gate {
    t: f64,
    need: u128, // bit = key
    group: u32,
}

/// Is this a note the person is expected to play?
fn theirs(p: &Player, e: &SeqEv) -> bool {
    let hand = match e.ch {
        CH_LEFT => Hand::Left,
        CH_RIGHT => Hand::Right,
        _ => return false,
    };
    e.kind == Kind::On && p.plays(hand, e.key)
}

/// The sequencer without any audio API: testable. `emit(channel, command, data1, data2)` goes to
/// `Synthesizer::process_midi_message`. Never allocates, locks or blocks.
pub struct Core {
    seq: Option<Arc<Seq>>,
    pos: f64,
    cursor: usize, // first event not yet fired
    beat: i64,     // next beat, see Seq::beat
    playing: bool,
    halted: bool,
    ended: bool,
    speed: f64,
    wait: bool,
    metronome: bool,
    others: bool,
    standing: bool,
    idle: f64,   // stopped with the metronome on: real seconds to its next click; NaN = one beat from now
    idle_n: i64, // clicks since it began, for the strong beat
    loop_count_in: bool,
    player: Player,
    span: Option<(f64, f64)>, // the loop
    silent: Option<u8>,
    count_to: f64, // position where the count-in ends, or NEVER
    epoch: u32,
    passes: u32,
    gate: Option<Gate>, // always None without wait mode
    min_group: u32,     // chords before this one were already let through
    fresh: [f64; 128],  // position heard when the key was last pressed, until a gate uses it; NEVER = none
    held: u128,
    prepaid: u128, // keys held when the song was started: they count for the first gate
    foot: bool,    // the person's sustain pedal is down
    own_pedal: bool, // Cmd::OwnPedal
}

impl Default for Core {
    fn default() -> Core {
        Core::new()
    }
}

impl Core {
    pub fn new() -> Core {
        Core {
            seq: None,
            pos: 0.0,
            cursor: 0,
            beat: 0,
            playing: false,
            halted: false,
            ended: false,
            speed: 1.0,
            wait: false,
            metronome: false,
            others: true,
            standing: true,
            idle: f64::NAN,
            idle_n: 0,
            loop_count_in: false,
            player: Player { left: false, right: false, lo: 21, hi: 108 },
            span: None,
            silent: None,
            count_to: NEVER,
            epoch: 0,
            passes: 0,
            gate: None,
            min_group: 0,
            fresh: [NEVER; 128],
            held: 0,
            prepaid: 0,
            foot: false,
            own_pedal: false,
        }
    }
    /// For a freshly created synth (every time the device is opened): instruments of all channels.
    pub fn init_synth(&self, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        for ch in 0..16 {
            let program = self.seq.as_ref().filter(|_| ch < CH_LEFT).map_or(0, |s| s.programs[ch as usize]);
            emit(ch as i32, 0xC0, program as i32, 0);
        }
        // a new synth (the sound card was reopened) must not forget a foot that is still down
        if self.foot {
            emit(CH_LIVE as i32, 0xB0, 64, 127);
            if self.owns() {
                [CH_LEFT, CH_RIGHT].into_iter().for_each(|ch| emit(ch as i32, 0xB0, 64, 127));
            }
        }
    }
    /// `Note`, `Shared`, `Gain` and `Quit` are the audio thread's business and do nothing here.
    /// Returns a replaced song so the caller can send it back to the UI thread to be freed there.
    pub fn command(&mut self, c: Cmd, emit: &mut impl FnMut(i32, i32, i32, i32)) -> Option<Arc<Seq>> {
        match c {
            Cmd::Load(seq) => return self.replace(Some(seq), emit),
            Cmd::Unload => return self.replace(None, emit),
            Cmd::Play { from, count_in } if self.seq.is_some() => {
                // the metronome was clicking with the song standing: the song's clicks go on in its pulse
                let due = Some(self.idle).filter(|i| self.ticking() && i.is_finite());
                if let Some(t) = from {
                    self.seek(t, emit);
                } else if self.ended {
                    self.jump(0.0, 0.0);
                }
                self.fresh.fill(NEVER);
                if count_in {
                    self.silence(emit);
                    let start = self.pos.max(self.count_to); // a count-in that was paused starts over
                    // its first click where the next standing click was due
                    self.jump(start - self.bar_len(start) - due.unwrap_or(0.0) * self.speed, start);
                } else {
                    self.prepaid = self.held;
                    if let Some(s) = self.seq.as_ref()
                        && due.is_some_and(|d| d > 0.5 * s.beat_at(self.pos) / self.speed)
                    {
                        // a click has just sounded: the song's click on this very spot would be a flam
                        while s.beat(self.beat).is_some_and(|b| b.0 <= self.pos + EPS) {
                            self.beat += 1;
                        }
                    }
                }
                self.repedal(emit);
                (self.playing, self.halted) = (true, false);
            }
            Cmd::CountIn(on) => self.loop_count_in = on,
            Cmd::Pause => {
                (self.playing, self.halted) = (false, false);
                (self.idle, self.idle_n) = (f64::NAN, 0);
                self.silence(emit);
            }
            Cmd::Seek(t) => {
                self.seek(t, emit);
                self.repedal(emit);
            }
            Cmd::Speed(s) => self.speed = s.clamp(0.25, 1.5) as f64,
            Cmd::Loop(span) => self.span = span.filter(|(a, b)| b > a),
            Cmd::Silent(key) => self.silent = key,
            Cmd::Wait(on) => {
                (self.wait, self.halted) = (on, false);
                self.find_gate();
            }
            Cmd::Player(p) if p != self.player => {
                self.silence(emit);
                (self.player, self.halted) = (p, false);
                self.repedal(emit); // whose pedal sounds may have changed with the hands
                self.find_gate();
            }
            Cmd::Standing(on) => self.standing = on,
            Cmd::Metronome(on) => {
                self.metronome = on;
                (self.idle, self.idle_n) = (0.0, 0); // the first click at once: it was switched on
            }
            Cmd::Others(on) => self.others = on,
            Cmd::OwnPedal(on) => {
                let before = self.owns();
                self.own_pedal = on;
                if self.owns() != before {
                    [CH_LEFT, CH_RIGHT].into_iter().for_each(|ch| emit(ch as i32, 0xB0, 64, 0));
                    self.repedal(emit);
                }
            }
            _ => {}
        }
        None
    }
    /// A key of the person. `piano` is only copied into the result. `lag`: seconds between the key event and the moment the frame now being written is heard.
    #[allow(clippy::too_many_arguments)]
    pub fn live(&mut self, key: u8, vel: u8, on: bool, piano: bool, lag: f64, t: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) -> LiveEv {
        let (key, bit) = (key & 127, 1u128 << (key & 127));
        let pos = self.pos - lag * self.rate();
        let halted = self.halted;
        if on {
            self.held |= bit;
            if self.silent != Some(key) {
                emit(CH_LIVE as i32, 0x90, key as i32, vel as i32);
                // While halted the position stands still: a wrong key would count for a later chord.
                if !self.halted || self.gate.is_some_and(|g| g.need & bit != 0) {
                    self.fresh[key as usize] = pos;
                }
                if let Some(g) = self.gate.filter(|g| self.halted && self.is_open(g)) {
                    self.consume(g);
                    self.halted = false;
                }
            }
        } else {
            self.held &= !bit;
            self.prepaid &= !bit;
            emit(CH_LIVE as i32, 0x80, key as i32, 0); // also for the silent key: it may have sounded before it became silent
        }
        LiveEv { key, vel, on, piano, raw: 0, pos, t, halted }
    }
    /// The person's sustain pedal, which sustains their own notes, and with `Cmd::OwnPedal` the app's too.
    /// `lag` as in `live`. None when nothing changed.
    pub fn foot(&mut self, down: bool, lag: f64, t: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) -> Option<FootEv> {
        if down == self.foot {
            return None;
        }
        self.foot = down;
        let chs: &[u8] = if self.owns() { &[CH_LIVE, CH_LEFT, CH_RIGHT] } else { &[CH_LIVE] };
        chs.iter().for_each(|&ch| emit(ch as i32, 0xB0, 64, if down { 127 } else { 0 }));
        Some(FootEv { down, pos: self.pos - lag * self.rate(), t, halted: self.halted })
    }
    /// Advances the song by `dt` seconds of real time (one synth block: 16 / sample rate).
    pub fn step(&mut self, dt: f64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        if !self.playing {
            return self.idle_click(dt, emit);
        }
        if self.halted {
            return; // waiting for the person: no time pressure, not even a click
        }
        let mut end = self.pos + dt * self.speed;
        let (a, b) = self.span.unwrap_or((0.0, f64::INFINITY));
        while let Some(g) = self.gate.filter(|g| g.t < end && g.t < b) {
            if !self.is_open(&g) {
                (end, self.halted) = (g.t, true);
                // A key pressed before the song stopped belongs to nothing now; only the chord's own keys stay pressed.
                (0..128).filter(|k| g.need >> k & 1 == 0).for_each(|k| self.fresh[k] = NEVER);
                break;
            }
            self.consume(g); // pressed early: the song does not stop at all
        }
        if end >= b {
            self.fire(b, emit);
            self.silence(emit);
            if self.pos < b {
                self.passes += 1;
                // A key pressed just before the wrap is meant for the first chord of the next pass.
                self.fresh.iter_mut().for_each(|f| *f += a - b);
            } else {
                self.fresh.fill(NEVER); // the loop was set behind the position: this is a jump, not a pass
            }
            let lead = if self.loop_count_in && !self.wait { self.bar_len(a) } else { 0.0 };
            self.jump(a - lead, a);
            return self.repedal(emit);
        }
        self.fire(end, emit);
        self.pos = end;
        if self.seq.as_ref().is_some_and(|s| end >= s.len + TAIL * self.speed) {
            (self.playing, self.ended) = (false, true);
            self.idle = f64::NAN;
            self.silence(emit);
        }
    }
    /// The metronome while the song stands still: it keeps the song's beat at the current position and speed,
    /// so that the person hears the tempo before starting.
    fn idle_click(&mut self, dt: f64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let Some(s) = self.seq.as_ref().filter(|_| self.ticking()) else { return };
        let beat = s.beat_at(self.pos) / self.speed;
        if self.idle.is_nan() {
            (self.idle, self.idle_n) = (beat, 0);
        }
        self.idle -= dt;
        if self.idle <= 0.0 {
            // the beats of the bar the song stands in, counted from the next one
            let (first, per_bar) = s.bar_beats(self.pos);
            let key = if (first + self.idle_n) % per_bar == 0 { 76 } else { 77 };
            emit(CH_CLICK as i32, 0x90, key, 100);
            emit(CH_CLICK as i32, 0x80, key, 0);
            self.idle_n += 1;
            self.idle = (self.idle + beat).max(0.0);
        }
    }
    /// True while the metronome clicks with the song standing still: the sound card must stay open.
    pub fn ticking(&self) -> bool {
        self.metronome && self.standing && !self.playing && !self.ended && self.seq.is_some() // after the end the results are on screen
    }
    /// The clock at the end of the last step; `at` is left 0 for the caller to fill in.
    pub fn clock(&self) -> Snapshot {
        let flag = |on: bool, f: u32| if on { f } else { 0 };
        Snapshot {
            pos: self.pos,
            at: 0,
            rate: self.rate() as f32,
            limit: self.gate.filter(|g| !self.is_open(g)).map_or(f64::INFINITY, |g| g.t),
            epoch: self.epoch,
            flags: flag(self.playing, PLAYING) | flag(self.halted, HALTED) | flag(self.ended, ENDED) | flag(self.seq.is_some(), LOADED),
            count_to: if self.pos < self.count_to { self.count_to } else { NEVER },
            passes: self.passes,
        }
    }

    /// The person's pedal sounds for the app's hands instead of the written one: followed, and a hand is theirs.
    fn owns(&self) -> bool {
        self.own_pedal && (self.player.left || self.player.right)
    }
    fn rate(&self) -> f64 {
        if self.playing && !self.halted { self.speed } else { 0.0 }
    }
    fn bar_len(&self, t: f64) -> f64 {
        self.seq.as_ref().map_or(0.0, |s| s.bar_len(t))
    }
    fn replace(&mut self, seq: Option<Arc<Seq>>, emit: &mut impl FnMut(i32, i32, i32, i32)) -> Option<Arc<Seq>> {
        self.silence(emit);
        let old = std::mem::replace(&mut self.seq, seq);
        (self.playing, self.passes, self.span, self.silent) = (false, 0, None, None);
        self.fresh.fill(NEVER);
        self.jump(0.0, 0.0);
        self.init_synth(emit);
        old
    }
    /// After the app's notes were cut: the song's pedal goes down again if it was down at the cursor, or the person's
    /// if it is theirs and down.
    fn repedal(&self, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let Some(s) = &self.seq else { return };
        if self.owns() {
            if self.foot {
                [CH_LEFT, CH_RIGHT].into_iter().for_each(|ch| emit(ch as i32, 0xB0, 64, 127));
            }
        } else if s.ev[..self.cursor].iter().rev().find(|e| e.kind == Kind::Pedal).is_some_and(|e| e.vel > 0) {
            [CH_LEFT, CH_RIGHT].into_iter().for_each(|ch| emit(ch as i32, 0xB0, 64, 127));
        }
    }
    fn seek(&mut self, t: f64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        self.silence(emit);
        self.fresh.fill(NEVER);
        let t = t.clamp(0.0, self.seq.as_ref().map_or(0.0, |s| s.len));
        self.jump(t, t);
    }
    /// Moves the song to `pos`; its notes sound from `start` on, with a count-in between the two.
    fn jump(&mut self, pos: f64, start: f64) {
        (self.pos, self.count_to) = (pos, if pos < start { start } else { NEVER });
        (self.cursor, self.beat) = match &self.seq {
            Some(s) => (s.ev.partition_point(|e| e.t < start - EPS), s.beat_from(pos)),
            None => (0, 0),
        };
        (self.halted, self.ended, self.prepaid, self.min_group) = (false, false, 0, 0);
        self.epoch += 1;
        self.find_gate();
    }
    /// Plays everything before `end` that has not been played yet.
    fn fire(&mut self, end: f64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let Some(s) = &self.seq else { return };
        while let Some(e) = s.ev.get(self.cursor).filter(|e| e.t < end) {
            match e.kind {
                Kind::Off => emit(e.ch as i32, 0x80, e.key as i32, 0),
                Kind::Pedal if self.owns() => {} // the person's pedal sounds instead
                Kind::Pedal => [CH_LEFT, CH_RIGHT].into_iter().for_each(|ch| emit(ch as i32, 0xB0, 64, e.vel as i32)),
                Kind::On if theirs(&self.player, e) => {}
                // "hear the other hand" off: silent only the hand the person does not play (theirs, out of reach, still sounds)
                Kind::On if !self.others && (self.player.left || self.player.right) && [CH_LEFT, CH_RIGHT].contains(&e.ch) && !(if e.ch == CH_LEFT { self.player.left } else { self.player.right }) => {}
                Kind::On => emit(e.ch as i32, 0x90, e.key as i32, e.vel as i32),
            }
            self.cursor += 1;
        }
        while let Some((t, strong)) = s.beat(self.beat).filter(|b| b.0 < end) {
            if self.metronome || t < self.count_to - EPS {
                let key = if strong { 76 } else { 77 };
                emit(CH_CLICK as i32, 0x90, key, 100);
                emit(CH_CLICK as i32, 0x80, key, 0);
            }
            self.beat += 1;
        }
    }
    /// Ends every note of the app. The person's own notes live on CH_LIVE and are never cut.
    fn silence(&self, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        for ch in (0..16).filter(|&ch| ch != CH_LIVE as i32) {
            emit(ch, 0xB0, 123, 0);
            emit(ch, 0xB0, 64, 0);
        }
    }
    /// The next chord the person has to play, at or after the cursor.
    fn find_gate(&mut self) {
        self.gate = None;
        let Some(s) = self.seq.as_ref().filter(|_| self.wait) else { return };
        for e in &s.ev[self.cursor..] {
            if self.gate.is_some_and(|g| e.t > g.t + CHORD + EPS) {
                break;
            }
            if e.group >= self.min_group && theirs(&self.player, e) {
                let g = self.gate.get_or_insert(Gate { t: e.t, need: 0, group: e.group });
                if g.group == e.group {
                    g.need |= 1 << e.key;
                }
            }
        }
    }
    fn is_open(&self, g: &Gate) -> bool {
        let need = g.need & !self.prepaid;
        (0..128).all(|k| need >> k & 1 == 0 || self.fresh[k] >= g.t - EARLY * self.speed)
    }
    fn consume(&mut self, g: Gate) {
        (0..128).filter(|k| g.need >> k & 1 == 1).for_each(|k| self.fresh[k] = NEVER);
        (self.prepaid, self.min_group) = (0, g.group + 1);
        self.find_gate();
    }
}

/// The metronome's click, made here rather than by the sound font: its wood blocks sit hard right, and the drum
/// channel belongs to the song. A short dry tone in the middle, higher and louder on the first beat of a bar.
#[derive(Default)]
struct Click {
    n: u32, // samples since it began
    strong: bool,
    on: bool,
}
impl Click {
    fn start(&mut self, msg: i32, key: i32) {
        if msg == 0x90 {
            *self = Click { n: 0, strong: key == 76, on: true };
        }
    }
    fn add(&mut self, l: &mut [f32], r: &mut [f32], rate: f32, master: f32) {
        if !self.on {
            return;
        }
        let (hz, amp) = if self.strong { (1760.0, 0.20) } else { (1320.0, 0.14) };
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            let t = self.n as f32 / rate;
            let v = amp * master / 0.8 * (std::f32::consts::TAU * hz * t).sin() * (-t / 0.012).exp() * (t / 0.0005).min(1.0);
            (*l, *r) = (*l + v, *r + v);
            self.n += 1;
        }
        self.on = self.n < rate as u32 / 10; // below -60 dB after about 70 ms
    }
}

/// UI-side handle.
pub struct Engine {
    cmd: Producer<Cmd>,
    pub live: Consumer<LiveEv>,
    pub foot: Consumer<FootEv>,
    trash: Consumer<Arc<Seq>>,
    pub shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}
/// What the keyboard thread needs. The one MIDI queue lives for the whole process.
pub struct MidiSide {
    pub tx: Producer<Ev>,
    pub shared: Arc<Shared>,
    pub quiet: bool, // gain 0: never send the keyboard an audible note
    pub raw: bool,   // console program: greeting on connect (played by the audio thread, see `stream`)
    pub audio_thread: std::thread::Thread, // unpark after pushing while `shared.audio` is 0
}
impl Engine {
    pub fn start(o: Opts, font: Arc<SoundFont>) -> (Engine, MidiSide) {
        let (quiet, raw) = (o.gain == 0.0, o.raw);
        let (side, mut engine, tx) = wire(o);
        let thread = std::thread::spawn(move || run(side, &font));
        let midi = MidiSide { tx, shared: engine.shared.clone(), quiet, raw, audio_thread: thread.thread().clone() };
        engine.thread = Some(thread);
        (engine, midi)
    }
    /// Queues a command and unparks the audio thread. Also drops songs the audio thread handed back.
    /// If the queue is full (audio thread stuck opening a device), `Quit` and note-offs wait for room; others are dropped.
    pub fn send(&mut self, mut c: Cmd) {
        while self.trash.pop().is_ok() {}
        let thread = self.thread.as_ref().map(|t| t.thread().clone());
        while let Err(rtrb::PushError::Full(back)) = self.cmd.push(c) {
            if !matches!(back, Cmd::Quit | Cmd::Note { on: false, .. }) {
                break;
            }
            c = back;
            thread.iter().for_each(|t| t.unpark());
            std::thread::sleep(Duration::from_millis(1));
        }
        thread.iter().for_each(|t| t.unpark());
    }
    pub fn snapshot(&self) -> Snapshot {
        self.shared.snapshot()
    }
    /// Quit + join.
    pub fn stop(mut self) {
        self.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The audio thread's ends of the queues. The song lives here too, so it survives reopening the device.
struct Side {
    o: Opts,
    shared: Arc<Shared>,
    core: Core,
    cmd: Consumer<Cmd>,
    midi: Consumer<Ev>,
    live: Producer<LiveEv>,
    foot: Producer<FootEv>,
    trash: Producer<Arc<Seq>>,
    kbd: bool,  // piano keyboard connected, as last seen here
    until: i64, // without a keyboard the sound card is released at this time
}

#[derive(PartialEq)]
enum Next {
    Go,
    Reopen,
    Quit,
}

fn wire(o: Opts) -> (Side, Engine, Producer<Ev>) {
    let shared = Arc::new(Shared::default());
    let (cmd, cmd_rx) = RingBuffer::new(256);
    let (midi_tx, midi) = RingBuffer::new(1024);
    let (live_tx, live) = RingBuffer::new(1024);
    let (foot_tx, foot) = RingBuffer::new(256);
    let (trash_tx, trash) = RingBuffer::new(8);
    let side = Side { o, shared: shared.clone(), core: Core::new(), cmd: cmd_rx, midi, live: live_tx, foot: foot_tx, trash: trash_tx, kbd: false, until: 0 };
    (side, Engine { cmd, live, foot, trash, shared, thread: None }, midi_tx)
}

impl Side {
    /// `heard`: when the next frame to be written reaches the speaker.
    fn command(&mut self, c: Cmd, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) -> Next {
        match c {
            Cmd::Quit => return Next::Quit,
            Cmd::Shared(on) if on != self.o.shared => {
                self.o.shared = on;
                return Next::Reopen;
            }
            Cmd::Gain(g) => self.o.gain = g,
            Cmd::Note { key, vel, on, t } => {
                self.until = now_hns() + HOLD;
                self.key(key, vel, on, false, t, heard, emit);
            }
            c => {
                if let Some(old) = self.core.command(c, emit)
                    && let Err(full) = self.trash.push(old)
                {
                    std::mem::forget(full); // freeing a song here could cost a buffer
                }
            }
        }
        Next::Go
    }
    #[allow(clippy::too_many_arguments)]
    fn key(&mut self, key: u8, vel: u8, on: bool, piano: bool, t: i64, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        self.key_raw(key, vel, 0, on, piano, t, heard, emit);
    }
    #[allow(clippy::too_many_arguments)]
    fn key_raw(&mut self, key: u8, vel: u8, raw: u8, on: bool, piano: bool, t: i64, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let lag = (heard - t).max(0) as f64 * 1e-7;
        let ev = self.core.live(key, vel, on, piano, lag, t, emit);
        let _ = self.live.push(LiveEv { raw: if on { raw } else { 0 }, ..ev });
    }
    fn pedal(&mut self, down: bool, t: i64, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let lag = (heard - t).max(0) as f64 * 1e-7;
        if let Some(e) = self.core.foot(down, lag, t, emit) {
            let _ = self.foot.push(e);
        }
    }
    /// One message from the piano keyboard. Returns whether it was a press that was played.
    fn midi(&mut self, e: Ev, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) -> bool {
        let [m, a, b] = e.msg;
        let press = m & 0xF0 == 0x90 && b > 0;
        match m {
            _ if self.o.raw => emit((m & 15) as i32, (m & 0xF0) as i32, a as i32, b as i32),
            0x80 | 0x90 => self.key_raw(a, b, e.raw, press, true, e.t, heard, emit),
            0xB0 if a == 64 => self.pedal(b >= 64, e.t, heard, emit),
            _ => return false, // the keyboard's own rhythms arrive on other channels
        }
        press
    }
    /// A keyboard that is unplugged never sends the releases of the keys that were down.
    fn check_keyboard(&mut self, heard: i64, emit: &mut impl FnMut(i32, i32, i32, i32)) {
        let was = std::mem::replace(&mut self.kbd, self.shared.kbd.load(SeqCst));
        if was && !self.kbd {
            while self.midi.pop().is_ok() {}
            self.pedal(false, heard, heard, emit);
            let held = self.core.held;
            for k in (0..128).filter(|k| held >> k & 1 == 1) {
                self.key(k, 0, false, true, heard, heard, emit);
            }
        }
    }
    fn publish_stopped(&self) {
        self.shared.publish(Snapshot { at: now_hns(), rate: 0.0, ..self.core.clock() });
    }
}

/// The audio thread: opens the sound card when something has to sound, releases it when nothing does.
fn run(mut s: Side, font: &Arc<SoundFont>) {
    let _ = wasapi::initialize_mta();
    let mute = &mut |_: i32, _: i32, _: i32, _: i32| {};
    let (mut shared_mode, mut greet, mut open, mut retry) = (s.o.shared, true, false, Instant::now());
    loop {
        // Closed. Commands take effect silently; a note waits in the queue until the card is open.
        loop {
            // After a failure the card is tried again at `retry`; meanwhile keys are shown but not heard.
            let wait = Instant::now() < retry;
            let mut note = false;
            while let Ok(c) = s.cmd.peek() {
                note = !wait && matches!(c, Cmd::Note { on: true, .. });
                if note {
                    break;
                }
                let Ok(c) = s.cmd.pop() else { break };
                match s.command(c, now_hns(), mute) {
                    Next::Go => {}
                    Next::Reopen => shared_mode = s.o.shared,
                    Next::Quit => return,
                }
            }
            s.check_keyboard(now_hns(), mute);
            if wait && !s.midi.is_empty() {
                while let Ok(e) = s.midi.pop() {
                    s.midi(e, e.t, mute); // the position stood still since the press
                }
                s.shared.wake_ui();
            }
            s.publish_stopped();
            if !wait && (s.kbd || s.core.playing || s.core.ticking() || note) {
                break;
            }
            if open && !wait {
                (open, greet, shared_mode) = (false, true, s.o.shared);
                if s.shared.audio.load(SeqCst) != 3 {
                    s.shared.audio.store(0, SeqCst);
                }
                println!("audio: released, other apps can play");
                s.shared.wake_ui();
            }
            std::thread::park_timeout(Duration::from_millis(if wait { 20 } else { 100 }));
        }
        open = true;
        let t = Instant::now();
        match stream(&mut s, shared_mode, greet, font, &mut vec![]) {
            Ok(Next::Quit) => return,
            Ok(Next::Go) => {}
            Ok(Next::Reopen) => (shared_mode, greet) = (s.o.shared, false),
            Err(e) => {
                println!("audio: {e}");
                // A working stream that stops usually means the output changed: retry as is.
                if t.elapsed() < Duration::from_secs(2) && !shared_mode {
                    println!("audio: direct mode unavailable, sharing the output with other apps (more delay)");
                    shared_mode = true;
                }
                (greet, retry) = (false, Instant::now() + Duration::from_millis(500));
                *s.shared.error.lock().unwrap() = e.to_string();
                s.shared.audio.store(3, SeqCst);
                s.publish_stopped();
                s.shared.wake_ui();
            }
        }
    }
}

/// Plays until nobody needs the sound card any more, then returns so other apps get it back.
fn stream(s: &mut Side, shared_mode: bool, greet: bool, font: &Arc<SoundFont>, bench: &mut Vec<f64>) -> Res<Next> {
    let o = s.o.clone();
    s.shared.reopen.store(false, SeqCst);
    let dev = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
    let mut client = dev.get_iaudioclient()?;
    let (fmt, bits, label);
    let mut queue = usize::MAX;
    if shared_mode {
        let rate = client.get_mixformat()?.get_samplespersec() as usize;
        fmt = WaveFormat::new(32, 32, SampleType::Float, rate, 2, None);
        bits = 0;
        let (def, _) = client.get_device_period()?;
        client.initialize_client(&fmt, Direction::Render, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: def }, None)?;
        label = "shared";
        queue = (rate as f64 * def as f64 / 1e7 * 1.25) as usize;
    } else {
        let mut found = None;
        let d = dev.get_device_format()?;
        let own = (d.get_bitspersample() as usize, d.get_validbitspersample() as usize, d.get_samplespersec() as usize);
        let list = [own, (16, 16, own.2), (16, 16, 48000), (32, 24, 48000), (24, 24, 48000), (16, 16, 44100)];
        let pick = o.probe.map_or(0..list.len(), |i| i..i + 1);
        for &(store, valid, rate) in &list[pick] {
            if let Ok(f) = client.is_supported_exclusive_with_quirks(&WaveFormat::new(store, valid, SampleType::Int, rate, 2, None)) {
                found = Some((f, store));
                break;
            }
        }
        let (f, b) = found.ok_or("no exclusive format supported")?;
        let per = client.calculate_aligned_period_near((o.period_ms * 1e4) as i64, Some(128), &f)?;
        client.initialize_client(&f, Direction::Render, StreamMode::EventsExclusive { period_hns: per }, None)?;
        (fmt, bits, label) = (f, b, "exclusive");
    }
    let rate = fmt.get_samplespersec() as i64;
    let event = client.set_get_eventhandle()?;
    let render = client.get_audiorenderclient()?;
    let clock = client.get_audioclock()?;
    let freq = clock.get_frequency()? as f64;
    let cap = client.get_buffer_size()? as usize;

    let mut cfg = SynthesizerSettings::new(rate as i32);
    cfg.block_size = 16;
    cfg.maximum_polyphony = 128;
    // off: this synth's reverb only starts above velocity ~90, so loud notes had a tail and soft ones none
    cfg.enable_reverb_and_chorus = false;
    let mut synth = Synthesizer::new(font, &cfg)?;

    // Everything is allocated before the stream starts; the loop below never allocates.
    let align = fmt.get_blockalign() as usize;
    let (mut l, mut r, mut bytes) = (vec![0f32; cap], vec![0f32; cap], vec![0u8; cap * align]);
    let mut written = 0i64;
    let mut armed: Option<i64> = None;
    let first = cap.min(queue);
    render.write_to_device(&bytes[..first * align], None)?;
    written += first as i64;
    client.start_stream()?;
    println!("audio: {} {label}, {rate} Hz, {}-bit, buffer {cap} frames = {:.1} ms", dev.get_friendlyname()?, fmt.get_bitspersample(), cap as f64 * 1000.0 / rate as f64);
    let mut idx = 0u32;
    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut idx) };
    s.core.init_synth(&mut |c, m, a, b| synth.process_midi_message(c, m, a, b));
    // the delay shown in the settings is this stream's, not an average over modes
    s.shared.stats.notes.store(0, SeqCst);
    s.shared.stats.sum.store(0, SeqCst);
    s.shared.stats.max.store(0, SeqCst);
    s.shared.audio.store(if shared_mode { 2 } else { 1 }, SeqCst);
    s.shared.wake_ui();

    let mut prev = now_hns();
    let mut chime: &[i32] = if greet && o.raw { &[72, 76, 79] } else { &[] };
    let mut chime_at = written;
    let mut phase = 0; // frames since the synth last began one of its 16-frame blocks
    let mute = &mut |_: i32, _: i32, _: i32, _: i32| {};
    let mut click = Click::default();
    loop {
        event.wait_for_event(100)?;
        if let [k, rest @ ..] = chime
            && written >= chime_at
        {
            synth.note_on(15, *k, 60);
            synth.note_off(15, *k);
            (chime, chime_at) = (rest, written + rate / 8);
        }
        let t = now_hns();
        if (t - prev) as f64 > 1.9 * cap as f64 * 1e7 / rate as f64 && written > 20 * cap as i64 {
            s.shared.stats.late.fetch_add(1, Relaxed);
        }
        prev = t;
        let free = client.get_available_space_in_frames()? as usize;
        let n = free.min(queue.saturating_sub(cap - free));
        if n == 0 {
            continue;
        }
        // when will frame `f` reach the output?
        let (pos, at) = clock.get_position()?;
        let plays_at = |f: i64| at as i64 + ((f as f64 / rate as f64 - pos as f64 / freq) * 1e7) as i64;
        let heard = plays_at(written);

        let mut stop = Next::Go; // anything else: this buffer fades out, then the stream ends
        for _ in 0..64 {
            let Ok(c) = s.cmd.pop() else { break };
            stop = s.command(c, heard, &mut |c, m, a, b| synth.process_midi_message(c, m, a, b));
            if stop != Next::Go {
                break;
            }
        }
        while stop == Next::Go
            && let Ok(e) = s.midi.pop()
        {
            if e.msg[0] == ALL_OFF {
                synth.note_off_all(true);
                armed = None;
                continue;
            }
            // Pressed while the device was down: shown at the position it stood at, not sounded now.
            if t - e.t > STALE && e.msg[0] & 0xF0 == 0x90 {
                s.midi(e, e.t, mute);
                continue;
            }
            if s.midi(e, heard, &mut |c, m, a, b| synth.process_midi_message(c, m, a, b)) {
                armed = Some(e.t);
                let d = heard - e.t;
                s.shared.stats.notes.fetch_add(1, Relaxed);
                s.shared.stats.sum.fetch_add(d, Relaxed);
                s.shared.stats.max.fetch_max(d, Relaxed);
            }
        }
        s.check_keyboard(heard, &mut |c, m, a, b| synth.process_midi_message(c, m, a, b));
        if s.core.playing || s.core.ticking() {
            s.until = t + HOLD;
        }
        if stop == Next::Go && s.shared.reopen.load(SeqCst) {
            stop = Next::Reopen;
        }
        let release = stop == Next::Go && !s.kbd && t >= s.until;

        // A silent run computes the sound at its normal volume, so that it measures the real thing.
        synth.set_master_volume(if s.o.gain == 0.0 { 0.8 } else { s.o.gain });
        let master = if s.o.gain == 0.0 { 0.8 } else { s.o.gain };
        let mut i = 0;
        while i < n {
            if phase == 0 {
                s.core.step(16.0 / rate as f64, &mut |c, m, a, b| {
                    if c == CH_CLICK as i32 {
                        click.start(m, a);
                    } else {
                        synth.process_midi_message(c, m, a, b);
                    }
                });
            }
            let m = (16 - phase).min(n - i);
            let (bl, br) = (&mut l[i..i + m], &mut r[i..i + m]);
            synth.render(bl, br);
            for (l, r) in bl.iter_mut().zip(br.iter_mut()) {
                let (mid, side) = (0.5 * (*l + *r), 0.5 * WIDTH * (*l - *r));
                (*l, *r) = (mid + side, mid - side);
            }
            click.add(bl, br, rate as f32, master);
            (phase, i) = ((phase + m) % 16, i + m);
        }
        if stop != Next::Go || release {
            for (i, (l, r)) in l[..n].iter_mut().zip(&mut r[..n]).enumerate() {
                let g = 1.0 - (i + 1) as f32 / n as f32;
                (*l, *r) = (*l * g, *r * g);
            }
        }
        if (o.bench || o.probe.is_some())
            && let Some(t0) = armed
            && let Some(i) = (0..n).find(|&i| l[i].abs().max(r[i].abs()) > 0.0008)
        {
            bench.push((plays_at(written + i as i64) - t0) as f64 / 1e4);
            armed = None;
            if bench.len() >= 15 {
                return Ok(Next::Go);
            }
        }
        let out = &mut bytes[..n * align];
        for (i, f) in out.chunks_exact_mut(align).enumerate() {
            for (c, s) in f.chunks_exact_mut(align / 2).enumerate() {
                // soft clip so big chords never crackle
                let x = if c == 0 { l[i] } else { r[i] };
                let x = if x.abs() < 0.7 { x } else { x.signum() * (0.7 + 0.3 * ((x.abs() - 0.7) / 0.3).tanh()) };
                match bits {
                    0 => s.copy_from_slice(&x.to_le_bytes()),
                    16 => s.copy_from_slice(&((x * 32767.0) as i16).to_le_bytes()),
                    24 => s.copy_from_slice(&((x * 8_388_607.0) as i32).to_le_bytes()[..3]),
                    _ => s.copy_from_slice(&((x as f64 * 2_147_483_392.0) as i32).to_le_bytes()),
                }
            }
        }
        if s.o.gain == 0.0 {
            out.fill(0);
        }
        render.write_to_device(out, None)?;
        written += n as i64;
        s.shared.publish(Snapshot { at: plays_at(written), ..s.core.clock() });
        if stop != Next::Go || release {
            // Stop only once the fade has been played: stopping earlier clicks.
            for _ in 0..20 {
                event.wait_for_event(100)?;
                if clock.get_position()?.0 as f64 / freq * rate as f64 >= written as f64 {
                    break;
                }
                let free = client.get_available_space_in_frames()? as usize;
                let n = free.min(queue.saturating_sub(cap - free));
                if n > 0 {
                    bytes[..n * align].fill(0);
                    render.write_to_device(&bytes[..n * align], None)?;
                }
            }
            client.stop_stream()?;
            return Ok(stop);
        }
    }
}

/// Times 15 notes from the key event to the first audible sample.
pub fn bench(o: Opts, font: Arc<SoundFont>) -> Res<()> {
    let (h, mut tx, shared) = spawn_test(o, font, vec![]);
    std::thread::sleep(Duration::from_millis(600));
    for i in 0..40u64 {
        if h.is_finished() {
            break;
        }
        let _ = tx.push(Ev { msg: [0x90, 72, 100], t: now_hns(), raw: 100 });
        std::thread::sleep(Duration::from_millis(150));
        let _ = tx.push(Ev { msg: [ALL_OFF, 0, 0], t: 0, raw: 0 });
        std::thread::sleep(Duration::from_micros(250_000 + i * 1_370));
    }
    let mut v = h.join().map_err(|_| "audio thread panicked")??;
    println!("note -> speaker output, ms: {}", v.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" "));
    v.sort_by(f64::total_cmp);
    println!("median {:.1} ms, min {:.1}, max {:.1}; late wakeups {}", v[v.len() / 2], v[0], v[v.len() - 1], shared.stats.late.load(Relaxed));
    Ok(())
}

/// Beeps once, twice, ... through each direct-mode format, to hear which ones work.
pub fn probe(o: Opts, font: Arc<SoundFont>) -> Res<()> {
    for (i, (format, period_ms)) in [(0, 3.0), (1, 3.0), (2, 3.0), (3, 3.0), (2, 10.0)].into_iter().enumerate() {
        println!("--- {} beep(s)", i + 1);
        // the stream returns after 15 detected onsets, which ends it cleanly
        let (h, mut tx, _) = spawn_test(Opts { shared: false, probe: Some(format), period_ms, ..o.clone() }, font.clone(), vec![0.0; 13 - i]);
        std::thread::sleep(Duration::from_millis(700));
        for _ in 0..=i {
            let _ = tx.push(Ev { msg: [0x90, 76, 110], t: now_hns(), raw: 110 });
            std::thread::sleep(Duration::from_millis(350));
            let _ = tx.push(Ev { msg: [ALL_OFF, 0, 0], t: 0, raw: 0 });
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = tx.push(Ev { msg: [0x90, 76, 110], t: now_hns(), raw: 110 });
        std::thread::sleep(Duration::from_millis(900));
        if h.is_finished()
            && let Ok(Err(e)) = h.join()
        {
            println!("    not available: {e}");
        }
    }
    Ok(())
}

type Onsets = std::thread::JoinHandle<Result<Vec<f64>, String>>;

/// One stream on its own thread that takes raw messages and returns the onset times it found.
fn spawn_test(o: Opts, font: Arc<SoundFont>, mut onsets: Vec<f64>) -> (Onsets, Producer<Ev>, Arc<Shared>) {
    let (mut s, engine, tx) = wire(Opts { raw: true, ..o });
    s.shared.kbd.store(true, SeqCst);
    let h = std::thread::spawn(move || {
        let _ = wasapi::initialize_mta();
        let shared_mode = s.o.shared;
        stream(&mut s, shared_mode, false, &font, &mut onsets).map_err(|e| e.to_string())?;
        Ok(onsets)
    });
    (h, tx, engine.shared)
}

/// Current time in 100 ns units, on the same clock WASAPI reports.
pub fn now_hns() -> i64 {
    let (mut c, mut f) = (0i64, 1i64);
    unsafe {
        ffi::QueryPerformanceCounter(&mut c);
        ffi::QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * 10_000_000 / f as i128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    type Midi = (i32, i32, i32, i32);
    const DT: f64 = 16.0 / 48000.0;
    const L: i32 = CH_LEFT as i32;
    const R: i32 = CH_RIGHT as i32;
    const LIVE: i32 = CH_LIVE as i32;
    const BOTH: Player = Player { left: true, right: true, lo: 21, hi: 108 };
    const RIGHT: Player = Player { left: false, ..BOTH };

    /// Four bars of 4/4 at 120 (a bar lasts 2 s). Right: C4 at 0, C4 at 0.5, E4 + G4 at 1, C5 at 2, D5 at 4. Left: C3 at 0 (2 s long), G3 at 1, C3 at 4.
    fn song() -> Song {
        let note = |t0: f64, t1: f64, key, hand| Note { t0, t1, tick0: (t0 * 960.0) as u32, tick1: (t1 * 960.0) as u32, key, vel: 80, hand, finger: 0, finger_print: false };
        let (l, r) = (Hand::Left, Hand::Right);
        Song {
            title: String::new(),
            notes: vec![
                note(0.0, 2.0, 48, l),
                note(0.0, 0.5, 60, r),
                note(0.5, 1.0, 60, r),
                note(1.0, 2.0, 55, l),
                note(1.0, 2.0, 64, r),
                note(1.02, 2.0, 67, r),
                note(2.0, 4.0, 72, r),
                note(4.0, 6.0, 48, l),
                note(4.0, 6.0, 74, r),
            ],
            backing: vec![BackNote { t0: 0.0, t1: 1.0, key: 40, vel: 70, ch: 2 }, BackNote { t0: 0.0, t1: 1.0, key: 41, vel: 70, ch: 14 }],
            programs: [5; 16],
            pedal: vec![(0.5, true), (2.0, false)],
            tempo: vec![Tempo { tick: 0, t: 0.0, us_per_quarter: 500_000 }],
            time_sigs: vec![TimeSig { tick: 0, num: 4, den: 4 }],
            key_sigs: vec![KeySig { tick: 0, sharps: 0, minor: false }],
            key_detected: false,
            bars: (0..5).map(|i| Bar { tick: i * 1920, t: i as f64 * 2.0, num: 4, den: 4 }).collect(),
            len: 8.0,
            metric: true,
            hash: 0,
            shift: 0,
            dynamics: vec![],
            hairpins: vec![],
            marks_inferred: false,
        }
    }

    /// A Core with the song loaded, and everything it emitted with the position it was emitted from.
    struct Rig {
        core: Core,
        out: Vec<(f64, Midi)>,
    }
    impl Rig {
        fn new(setup: Vec<Cmd>) -> Rig {
            let mut r = Rig { core: Core::new(), out: vec![] };
            r.cmd(Cmd::Load(Arc::new(Seq::compile(&song()))));
            setup.into_iter().for_each(|c| r.cmd(c));
            r.out.clear();
            r
        }
        fn cmd(&mut self, c: Cmd) {
            let (pos, out) = (self.core.pos, &mut self.out);
            self.core.command(c, &mut |a, b, c, d| out.push((pos, (a, b, c, d))));
        }
        fn key(&mut self, key: u8, on: bool) -> LiveEv {
            let (pos, out) = (self.core.pos, &mut self.out);
            self.core.live(key, 90, on, true, 0.0, 0, &mut |a, b, c, d| out.push((pos, (a, b, c, d))))
        }
        fn tap(&mut self, key: u8) {
            self.key(key, true);
            self.key(key, false);
        }
        fn run(&mut self, seconds: f64) {
            for _ in 0..(seconds / DT).round() as usize {
                let (pos, out) = (self.core.pos, &mut self.out);
                self.core.step(DT, &mut |a, b, c, d| out.push((pos, (a, b, c, d))));
            }
        }
        fn has(&self, flag: u32) -> bool {
            self.core.clock().flags & flag != 0
        }
        /// (time, key) of the note-ons on a channel.
        fn ons(&self, ch: i32) -> Vec<(f64, i32)> {
            self.out.iter().filter(|(_, m)| m.0 == ch && m.1 == 0x90).map(|&(t, m)| ((t * 100.0).round() / 100.0, m.2)).collect()
        }
    }

    #[test]
    fn compile_sorts_and_groups() {
        let s = Seq::compile(&song());
        assert!(s.ev.windows(2).all(|w| (w[0].t, w[0].kind) <= (w[1].t, w[1].kind)));
        let groups: Vec<_> = s.ev.iter().filter(|e| e.kind == Kind::On && e.note != NO_NOTE).map(|e| (e.key, e.group)).collect();
        assert_eq!(groups, [(48, 1), (60, 1), (60, 2), (55, 3), (64, 3), (67, 3), (72, 4), (48, 5), (74, 5)]);
        assert!(s.ev.iter().filter(|e| e.key == 41).all(|e| e.ch == 0)); // file channel 14 moved to the first free one
        assert_eq!((s.beats.len(), s.beats[4], s.beats[5]), (16, (2.0, true), (2.5, false)));

        let mut six = song();
        six.bars = (0..3).map(|i| Bar { tick: i * 1440, t: i as f64 * 1.5, num: 6, den: 8 }).collect();
        six.notes[0].t1 = 0.0; // a note without length must still end
        let s = Seq::compile(&six);
        assert_eq!(s.beats, [(0.0, true), (0.75, false), (1.5, true), (2.25, false)]);
        let of = |kind| s.ev.iter().position(|e| e.note == 0 && e.kind == kind);
        assert!(of(Kind::On) < of(Kind::Off));
    }

    #[test]
    fn every_event_once_and_in_its_block() {
        let seq = Arc::new(Seq::compile(&song()));
        for (rate, speed) in [(44100.0, 1.0f32), (48000.0, 0.5), (96000.0, 1.5)] {
            let mut core = Core::new();
            let none = &mut |_: i32, _: i32, _: i32, _: i32| {};
            core.command(Cmd::Load(seq.clone()), none);
            core.command(Cmd::Speed(speed), none);
            core.command(Cmd::Play { from: None, count_in: false }, none);
            let (dt, mut steps, mut fired) = (16.0 / rate, 0, vec![]);
            while core.playing {
                let from = core.pos;
                let mut now = vec![];
                core.step(dt, &mut |_, m, k, _| now.push((m, k)));
                steps += 1;
                if core.playing {
                    let (to, mut due) = (core.pos, vec![]);
                    for e in seq.ev.iter().filter(|e| e.t >= from && e.t < to) {
                        match e.kind {
                            Kind::On => due.push((0x90, e.key as i32)),
                            Kind::Off => due.push((0x80, e.key as i32)),
                            Kind::Pedal => due.extend([(0xB0, 64); 2]),
                        }
                    }
                    assert_eq!(now, due);
                    fired.extend(now);
                }
            }
            assert_eq!(fired.len(), seq.ev.len() + 2);
            assert!((steps as f64 * dt - (seq.len / speed as f64 + TAIL)).abs() < 0.001); // the song and its tail (real seconds)
            assert_eq!(core.clock().flags, ENDED | LOADED);
            core.command(Cmd::Play { from: None, count_in: false }, none);
            assert_eq!((core.pos, core.clock().flags), (0.0, PLAYING | LOADED));
        }
    }

    #[test]
    fn seek_cuts_the_apps_notes_only() {
        let mut r = Rig::new(vec![Cmd::Play { from: None, count_in: false }]);
        r.run(0.25);
        r.out.clear();
        let epoch = r.core.clock().epoch;
        r.cmd(Cmd::Seek(4.0));
        let cut: Vec<_> = r.out.iter().filter(|o| o.1.2 == 123).map(|o| o.1.0).collect();
        assert_eq!(cut, (0..15).collect::<Vec<_>>());
        assert!(r.out.iter().all(|o| o.1.0 != LIVE));
        assert_eq!((r.core.clock().pos, r.core.clock().epoch, r.has(PLAYING)), (4.0, epoch + 1, true));
        r.run(0.1);
        assert_eq!((r.ons(L), r.ons(R)), (vec![(4.0, 48)], vec![(4.0, 74)]));
    }

    #[test]
    fn loops_with_and_without_count_in() {
        let mut r = Rig::new(vec![Cmd::Loop(Some((2.0, 4.0))), Cmd::Seek(2.0), Cmd::Play { from: None, count_in: false }]);
        let epoch = r.core.clock().epoch;
        r.run(4.5);
        assert_eq!(r.ons(R), [(2.0, 72); 3]);
        assert!(r.ons(CH_CLICK as i32).is_empty());
        assert_eq!((r.core.clock().passes, r.core.clock().epoch), (2, epoch + 2));

        let mut r = Rig::new(vec![Cmd::CountIn(true), Cmd::Loop(Some((2.0, 4.0))), Cmd::Seek(2.0), Cmd::Play { from: None, count_in: false }]);
        r.run(1.99);
        r.out.clear();
        r.run(0.011);
        assert!(r.core.pos < 0.01);
        assert_eq!((r.core.clock().count_to, r.core.clock().passes), (2.0, 1));
        r.run(1.99);
        assert_eq!(r.ons(CH_CLICK as i32), [(0.0, 76), (0.5, 77), (1.0, 77), (1.5, 77)]);
        assert!(r.ons(R).is_empty());
        r.run(0.1);
        assert_eq!((r.ons(R), r.core.clock().count_to), (vec![(2.0, 72)], NEVER));

        // A loop set behind the position is a jump, not a finished pass.
        r.cmd(Cmd::Loop(Some((0.0, 2.0))));
        r.run(DT);
        assert_eq!((r.core.clock().passes, r.core.pos < 2.0), (1, true));
        // A new song does not inherit the loop.
        r.cmd(Cmd::Load(Arc::new(Seq::compile(&song()))));
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.run(3.0);
        assert!((r.core.pos - 3.0).abs() < 1e-6);
    }

    #[test]
    fn count_in_before_the_song_and_metronome() {
        let mut r = Rig::new(vec![Cmd::Play { from: None, count_in: true }]);
        assert_eq!((r.core.pos, r.core.clock().count_to), (-2.0, 0.0));
        r.run(1.0);
        // Paused and started again in the middle of the count: the whole bar is counted anew.
        r.cmd(Cmd::Pause);
        r.cmd(Cmd::Play { from: None, count_in: true });
        assert_eq!((r.core.pos, r.core.clock().count_to), (-2.0, 0.0));
        r.out.clear();
        r.run(1.9);
        assert_eq!(r.out.len(), 8); // four clicks, on and off, and nothing else
        assert_eq!(r.ons(CH_CLICK as i32), [(-2.0, 76), (-1.5, 77), (-1.0, 77), (-0.5, 77)]);
        r.cmd(Cmd::Metronome(true));
        r.out.clear();
        r.run(0.7);
        assert_eq!((r.ons(R), r.ons(CH_CLICK as i32)), (vec![(0.0, 60), (0.5, 60)], vec![(0.0, 76), (0.5, 77)]));
    }

    #[test]
    fn the_other_hand_can_be_silent() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Others(false), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        assert!(r.ons(L).is_empty() && r.ons(R).is_empty()); // the right hand is the person's, the left is silent
        // listening (no hand of the person's): everything sounds whatever the setting
        let mut r = Rig::new(vec![Cmd::Others(false), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        assert!(!r.ons(L).is_empty() && !r.ons(R).is_empty());
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        assert!(!r.ons(L).is_empty() && r.ons(R).is_empty());
        // the person's own hand out of their reach still sounds: only the other hand is silent
        let mut r = Rig::new(vec![Cmd::Player(Player { lo: 65, ..RIGHT }), Cmd::Others(false), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        assert!(r.ons(L).is_empty() && !r.ons(R).is_empty());
    }
    #[test]
    fn the_click_is_in_the_middle_and_short() {
        let mut c = Click::default();
        c.start(0x90, 76);
        let (mut l, mut r) = (vec![0.0f32; 9600], vec![0.0f32; 9600]);
        c.add(&mut l, &mut r, 96000.0, 0.8);
        let energy = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
        assert!(l == r && energy(&l[..960]) > 0.0); // the same in both ears
        assert!(energy(&l[6720..]) < 1e-4 * energy(&l[..960]) && !c.on); // 40 dB down after 70 ms, over at 100 ms
        let mut weak = Click::default();
        weak.start(0x90, 77);
        let (mut wl, mut wr) = (vec![0.0f32; 960], vec![0.0f32; 960]);
        weak.add(&mut wl, &mut wr, 96000.0, 0.8);
        assert!(energy(&wl) < energy(&l[..960])); // the first beat of a bar is louder
    }
    #[test]
    fn the_song_starts_in_the_pulse_of_the_standing_metronome() {
        // with a count-in: its first click comes where the next standing click was due, not at once
        let mut r = Rig::new(vec![Cmd::Metronome(true)]);
        r.run(0.2); // the click at once, the next one due in 0.3 s
        r.cmd(Cmd::Play { from: None, count_in: true });
        r.out.clear();
        r.run(0.28);
        assert!(r.ons(CH_CLICK as i32).is_empty());
        r.run(0.04);
        assert_eq!(r.ons(CH_CLICK as i32).len(), 1);
        // without: a click 0.2 s ago, so the song's click on its first beat is left out (no flam)
        let mut r = Rig::new(vec![Cmd::Metronome(true)]);
        r.run(0.2);
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.out.clear();
        r.run(0.45);
        assert!(r.ons(CH_CLICK as i32).is_empty());
        r.run(0.1);
        assert_eq!(r.ons(CH_CLICK as i32).len(), 1); // the beat at 0.5
    }
    #[test]
    fn the_pedal_comes_back_after_a_jump() {
        let mut r = Rig::new(vec![Cmd::Play { from: None, count_in: false }]);
        r.run(0.6); // the pedal went down at 0.5
        r.out.clear();
        r.cmd(Cmd::Seek(1.0));
        let pedal: Vec<_> = r.out.iter().filter(|o| o.1.1 == 0xB0 && o.1.2 == 64).map(|o| (o.1.0, o.1.3)).collect();
        assert_eq!(pedal, [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 0), (12, 0), (13, 0), (14, 0), (L, 127), (R, 127)]);
        r.out.clear();
        r.cmd(Cmd::Seek(3.0)); // after it went up at 2.0: stays up
        assert!(r.out.iter().all(|o| !(o.1.1 == 0xB0 && o.1.2 == 64 && o.1.3 > 0)));
    }
    #[test]
    fn the_metronome_also_clicks_while_the_song_stands_still() {
        let mut r = Rig::new(vec![Cmd::Metronome(true)]);
        r.run(1.1);
        let clicks: Vec<i32> = r.out.iter().filter(|o| o.1.0 == CH_CLICK as i32 && o.1.1 == 0x90).map(|o| o.1.2).collect();
        assert_eq!(clicks, [76, 77, 77]); // at once, then every beat of the song (0.5 s here)
        r.cmd(Cmd::Speed(0.5));
        r.out.clear();
        r.run(1.0);
        assert_eq!(r.ons(CH_CLICK as i32).len(), 1); // half the speed, half the clicks
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.cmd(Cmd::Pause);
        r.out.clear();
        r.run(0.9);
        assert!(r.ons(CH_CLICK as i32).is_empty()); // after a pause the next click is a beat (1 s at this speed) away
        r.run(0.2);
        assert_eq!(r.ons(CH_CLICK as i32).len(), 1);
        r.cmd(Cmd::Speed(1.0));
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.run(60.0);
        r.out.clear();
        r.run(2.0);
        assert!(r.has(ENDED) && r.ons(CH_CLICK as i32).is_empty()); // the end of the song: the results are on screen
        r.cmd(Cmd::Seek(0.0));
        r.run(0.6);
        assert_eq!(r.ons(CH_CLICK as i32).len(), 1); // ready to play it again
        r.cmd(Cmd::Metronome(false));
        r.out.clear();
        r.run(2.0);
        assert!(r.ons(CH_CLICK as i32).is_empty() && !r.core.ticking());
    }
    #[test]
    fn wait_mode_stops_on_each_chord() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true), Cmd::Metronome(true), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        let c = r.core.clock();
        assert_eq!((c.pos, c.limit, c.rate, c.flags), (0.0, 0.0, 0.0, PLAYING | HALTED | LOADED));
        assert!(r.ons(L).is_empty()); // the app's part of the chord waits too
        r.tap(62);
        assert!(r.has(HALTED));
        r.key(60, true); // and stays down
        assert!(!r.has(HALTED));
        assert_eq!(r.core.clock().limit, 0.5);
        r.run(0.6);
        assert_eq!((r.core.pos, r.has(HALTED)), (0.5, true)); // the same key again needs a second press
        assert_eq!(r.ons(L), [(0.0, 48)]);
        r.key(60, false);
        r.key(60, true);
        r.run(0.3);
        r.key(64, true); // 0.2 s early
        assert_eq!(r.core.clock().limit, 1.0);
        r.key(67, true);
        assert_eq!(r.core.clock().limit, f64::INFINITY);
        r.run(0.4);
        assert!((r.core.pos - 1.2).abs() < 1e-6); // went straight through
        r.run(2.0);
        // the metronome clicks the beats the song passed, and is quiet while it waits at 2.0
        assert_eq!((r.core.pos, r.ons(R).len(), r.ons(CH_CLICK as i32).len()), (2.0, 0, 4));
        r.cmd(Cmd::Wait(false));
        r.run(0.5);
        assert!((r.core.pos - 2.5).abs() < 1e-6);
    }

    #[test]
    fn wait_mode_needs_every_key_the_person_can_reach() {
        let mut r = Rig::new(vec![Cmd::Player(BOTH), Cmd::Wait(true), Cmd::Seek(1.0), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        for k in [64, 55] {
            r.tap(k);
            assert!(r.has(HALTED));
        }
        r.tap(67); // rolled chords count: every key was struck since the song stopped
        assert!(!r.has(HALTED));

        // Only the right half of the keyboard: the app plays everything below F4 and does not wait for it.
        let mut r = Rig::new(vec![Cmd::Player(Player { lo: 65, ..BOTH }), Cmd::Wait(true), Cmd::Play { from: None, count_in: false }]);
        r.run(1.5);
        assert_eq!((r.core.pos, r.ons(R)), (1.02, vec![(0.0, 60), (0.5, 60), (1.0, 64)]));
        r.tap(67);
        assert!(!r.has(HALTED));
    }

    #[test]
    fn a_wrong_key_while_halted_does_not_count_later() {
        let mut s = song();
        (s.notes[2].t0, s.notes[2].key) = (0.2, 62); // C4 at 0, D4 at 0.2
        let mut r = Rig::new(vec![Cmd::Load(Arc::new(Seq::compile(&s))), Cmd::Player(RIGHT), Cmd::Wait(true), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        r.tap(62); // too early, and not what the song waits for
        r.tap(60);
        r.run(0.3);
        assert_eq!((r.core.pos, r.has(HALTED)), (0.2, true));
    }

    #[test]
    fn play_from_seeks_in_the_same_step() {
        let mut r = Rig::new(vec![Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        r.out.clear();
        r.cmd(Cmd::Play { from: Some(2.0), count_in: true });
        assert_eq!((r.core.pos, r.core.clock().count_to), (0.0, 2.0));
        r.run(2.1);
        assert_eq!(r.ons(CH_CLICK as i32), [(0.0, 76), (0.5, 77), (1.0, 77), (1.5, 77)]);
        assert_eq!(r.ons(R), [(2.0, 72)]); // the first chord is played, not skipped
    }

    #[test]
    fn keys_held_at_the_start_count_once() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true)]);
        r.key(60, true);
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.run(0.6);
        assert_eq!((r.core.pos, r.has(HALTED)), (0.5, true));

        // A key that was only touched before the start does not count.
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true)]);
        r.tap(60);
        r.cmd(Cmd::Play { from: None, count_in: false });
        r.run(0.1);
        assert_eq!((r.core.pos, r.has(HALTED)), (0.0, true));
    }

    #[test]
    fn wait_mode_across_a_loop() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true), Cmd::CountIn(true), Cmd::Loop(Some((2.0, 4.0))), Cmd::Seek(2.0), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        r.tap(72);
        r.run(1.9);
        r.tap(72); // 0.1 s before the wrap, meant for the first chord of the next pass
        r.run(0.2);
        let c = r.core.clock();
        assert_eq!((c.passes, r.has(HALTED), c.count_to), (1, false, NEVER));
        assert!(c.pos > 2.09 && c.pos < 2.11);
        r.run(2.0);
        assert_eq!((r.core.pos, r.core.clock().passes, r.has(HALTED)), (2.0, 2, true));
    }

    #[test]
    fn live_keys() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true), Cmd::Silent(Some(60)), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        r.out.clear();
        let e = r.key(60, true);
        assert_eq!((e.key, e.on, r.ons(LIVE).len(), r.has(HALTED)), (60, true, 0, true));
        r.cmd(Cmd::Silent(None));
        r.key(60, true);
        r.run(0.2);
        // Pressed 10 ms before the frame now being written is heard, at half speed: 5 ms earlier in the song.
        r.cmd(Cmd::Speed(0.5));
        let e = r.core.live(62, 70, true, true, 0.01, 7, &mut |_, _, _, _| {});
        assert!((e.pos - (r.core.pos - 0.005)).abs() < 1e-9 && e.t == 7);
        assert_eq!(r.ons(LIVE), [(0.0, 60)]);
    }

    #[test]
    fn the_foot_is_heard_and_reported() {
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        r.out.clear();
        let foot = |r: &mut Rig, down, lag| {
            let (pos, out) = (r.core.pos, &mut r.out);
            r.core.foot(down, lag, 5, &mut |a, b, c, d| out.push((pos, (a, b, c, d))))
        };
        // Pressed 20 ms before the frame now being written is heard: 20 ms earlier in the song.
        let e = foot(&mut r, true, 0.02).unwrap();
        assert!((e.pos - (r.core.pos - 0.02)).abs() < 1e-9 && e.down && e.t == 5 && !e.halted);
        assert_eq!(foot(&mut r, true, 0.0), None); // no change, nothing to say
        // At half speed the same lag is 10 ms of song.
        r.cmd(Cmd::Speed(0.5));
        let e = foot(&mut r, false, 0.02).unwrap();
        assert!((e.pos - (r.core.pos - 0.01)).abs() < 1e-9 && !e.down);
        // Only the person's channel hears it; the song's pedal stays on the app's channels.
        assert_eq!(r.out.iter().map(|o| o.1).collect::<Vec<_>>(), [(LIVE, 0xB0, 64, 127), (LIVE, 0xB0, 64, 0)]);

        // While the song waits for a chord the position stands still and the event says so.
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Wait(true), Cmd::Play { from: None, count_in: false }]);
        r.run(0.1);
        assert!(r.has(HALTED));
        let e = foot(&mut r, true, 0.3).unwrap();
        assert!(e.halted && e.pos == r.core.pos);
        // A new synth gets the foot back.
        let mut out = vec![];
        r.core.init_synth(&mut |a, b, c, d| out.push((a, b, c, d)));
        assert_eq!(out.last(), Some(&(LIVE, 0xB0, 64, 127)));
    }

    #[test]
    fn a_followed_pedal_is_the_persons_for_both_hands() {
        let pedal = |r: &Rig| r.out.iter().filter(|o| o.1.1 == 0xB0 && o.1.2 == 64 && [L, R, LIVE].contains(&o.1.0)).map(|o| (o.1.0, o.1.3)).collect::<Vec<_>>();
        let foot = |r: &mut Rig, down| {
            let (pos, out) = (r.core.pos, &mut r.out);
            r.core.foot(down, 0.0, 0, &mut |a, b, c, d| out.push((pos, (a, b, c, d))));
        };
        // Followed, playing the right hand: the written pedal (down 0.5 to 2.0) is silent, the foot reaches all three.
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::OwnPedal(true), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        assert_eq!(pedal(&r), []);
        foot(&mut r, true);
        assert_eq!(pedal(&r), [(LIVE, 127), (L, 127), (R, 127)]);
        r.out.clear();
        r.run(1.5);
        assert_eq!(pedal(&r), []);
        // A loop wrap cuts the app's notes, and the foot that is still down comes back on its channels.
        r.cmd(Cmd::Loop(Some((0.0, 4.0))));
        r.run(2.0);
        assert_eq!(pedal(&r).iter().filter(|p| p.0 != LIVE).copied().collect::<Vec<_>>(), [(L, 0), (R, 0), (L, 127), (R, 127)]);
        // So does a seek, and a new synth.
        r.out.clear();
        r.cmd(Cmd::Seek(1.0));
        assert_eq!(pedal(&r).iter().filter(|p| p.1 > 0).copied().collect::<Vec<_>>(), [(L, 127), (R, 127)]);
        let mut out = vec![];
        r.core.init_synth(&mut |a, b, c, d| out.push((a, b, c, d)));
        assert_eq!(out[out.len() - 3..], [(LIVE, 0xB0, 64, 127), (L, 0xB0, 64, 127), (R, 0xB0, 64, 127)]);
        // Switched off while the foot is down: the app's hands go back to the written pedal (down at 1.0).
        r.out.clear();
        r.cmd(Cmd::OwnPedal(false));
        assert_eq!(pedal(&r), [(L, 0), (R, 0), (L, 127), (R, 127)]);
        foot(&mut r, false);
        assert_eq!(pedal(&r)[4..], [(LIVE, 0)]);

        // Not followed: as before, the written pedal on the app's channels and the foot on the person's only.
        let mut r = Rig::new(vec![Cmd::Player(RIGHT), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        foot(&mut r, true);
        assert_eq!(pedal(&r), [(L, 127), (R, 127), (LIVE, 127)]);
        // Listening (no hand of the person's), followed or not: the written pedal plays.
        let mut r = Rig::new(vec![Cmd::OwnPedal(true), Cmd::Play { from: None, count_in: false }]);
        r.run(1.0);
        foot(&mut r, true);
        assert_eq!(pedal(&r), [(L, 127), (R, 127), (LIVE, 127)]);
        // Taking a hand while the foot is down: it takes over at once.
        r.out.clear();
        r.cmd(Cmd::Player(RIGHT));
        assert_eq!(pedal(&r).iter().filter(|p| p.1 > 0).copied().collect::<Vec<_>>(), [(L, 127), (R, 127)]);
        r.out.clear();
        r.run(1.5); // the written lift at 2.0 is not played
        assert_eq!(pedal(&r), []);
    }

    #[test]
    fn unplugging_lifts_the_foot() {
        let (o, _) = crate::options(std::iter::empty()).unwrap();
        let (mut side, mut engine, _tx) = wire(o);
        let mut out = vec![];
        side.shared.kbd.store(true, SeqCst);
        side.check_keyboard(0, &mut |a, b, c, d| out.push((a, b, c, d)));
        side.midi(Ev { msg: [0xB0, 64, 64], t: 10, raw: 0 }, 10, &mut |a, b, c, d| out.push((a, b, c, d)));
        side.midi(Ev { msg: [0xB0, 64, 100], t: 20, raw: 0 }, 20, &mut |a, b, c, d| out.push((a, b, c, d))); // still down
        side.shared.kbd.store(false, SeqCst);
        side.check_keyboard(30, &mut |a, b, c, d| out.push((a, b, c, d)));
        let feet: Vec<_> = std::iter::from_fn(|| engine.foot.pop().ok()).map(|e| (e.down, e.t)).collect();
        assert_eq!(feet, [(true, 10), (false, 30)]);
        assert_eq!(out, [(LIVE, 0xB0, 64, 127), (LIVE, 0xB0, 64, 0)]);
    }

    /// The built-ins rendered offline into memory through the real Core and synth, as Listen plays them (no sound card,
    /// nothing heard): the level of every bar follows the written marks. Prints the levels with `--nocapture`.
    #[test]
    fn built_ins_sound_as_marked() {
        let (o, _) = crate::options(std::iter::empty()).unwrap();
        let font = crate::load_font(&o).unwrap();
        const RATE: i32 = 22050;
        let db = |v: &[(f64, usize)], from: usize, to: usize| {
            let (p, n) = v[from - 1..to].iter().fold((0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            10.0 * (p / n as f64).log10()
        };
        for song in crate::song::builtin() {
            let mut cfg = SynthesizerSettings::new(RATE);
            (cfg.block_size, cfg.maximum_polyphony, cfg.enable_reverb_and_chorus) = (16, 128, false);
            let mut synth = Synthesizer::new(&font, &cfg).unwrap();
            let mut core = Core::new();
            let emit = &mut |c, m, a, b| synth.process_midi_message(c, m, a, b);
            core.command(Cmd::Load(Arc::new(Seq::compile(&song))), emit);
            core.init_synth(emit);
            core.command(Cmd::Play { from: None, count_in: false }, emit);
            // power per bar: (sum of squares, samples)
            let mut bars = vec![(0.0f64, 0usize); song.bars.len() - 1];
            let (mut l, mut r) = ([0f32; 16], [0f32; 16]);
            for _ in 0..(song.len * RATE as f64 / 16.0) as usize {
                let bar = song.bar_at(core.pos);
                core.step(16.0 / RATE as f64, &mut |c, m, a, b| synth.process_midi_message(c, m, a, b));
                synth.render(&mut l, &mut r);
                let e = &mut bars[bar];
                *e = (e.0 + l.iter().chain(&r).map(|x| (*x as f64).powi(2)).sum::<f64>(), e.1 + 32);
            }
            let levels: Vec<String> = (1..=bars.len()).map(|b| format!("{b}:{:.1}", db(&bars, b, b))).collect();
            println!("{}: {}", song.title, levels.join(" "));
            let at = |from, to| db(&bars, from, to);
            if song.title == "Ode to Joy" {
                // mf, p at 9, growing through 11-12 into f at 13
                assert!(at(9, 10) < at(5, 8) - 2.0 && at(13, 16) > at(1, 8) + 1.0, "{levels:?}");
                assert!(at(9, 10) < at(11, 11) && at(11, 11) < at(12, 12) && at(12, 12) < at(13, 13), "{levels:?}");
            } else {
                // p, mf at 11, p at 19, f at 29, p at the end; each crescendo grows
                let (p1, mf, p2, f) = (at(1, 4), at(11, 12), at(19, 20), at(29, 31));
                assert!(p1 < mf - 2.0 && p2 < mf - 2.0 && f > mf + 1.0, "{levels:?}");
                assert!(at(5, 6) < at(9, 10) && at(13, 14) > at(17, 18) && at(21, 23) < at(26, 28) && at(32, 32) > at(34, 34), "{levels:?}");
            }
        }
    }

    /// The real audio thread with a silent shared stream: `cargo test --release silent_stream -- --ignored --nocapture`
    #[test]
    #[ignore = "opens the sound card (silently)"]
    fn silent_stream() {
        let (mut o, _) = crate::options(std::iter::empty()).unwrap();
        (o.gain, o.shared) = (0.0, true);
        let (mut e, mut midi) = Engine::start(o.clone(), crate::load_font(&o).unwrap());
        assert!(midi.quiet);
        let ms = |n| std::thread::sleep(Duration::from_millis(n));
        e.send(Cmd::Load(Arc::new(Seq::compile(&song()))));
        e.send(Cmd::Player(RIGHT));
        ms(50);
        assert_eq!((e.snapshot().flags, e.shared.audio.load(SeqCst)), (LOADED, 0)); // loading does not open the device

        e.send(Cmd::Play { from: None, count_in: false });
        for _ in 0..700 {
            let s = e.snapshot(); // sane from the very first buffer
            assert!(s.rate == 0.0 || (s.at - now_hns()).abs() < 1_000_000, "{s:?}");
            ms(1);
        }
        assert_eq!(e.shared.audio.load(SeqCst), 2);
        // The clock is a straight line: extrapolating any snapshot to one moment gives the same position.
        let line = |s: Snapshot, at: i64| s.pos + (at - s.at) as f64 * 1e-7 * s.rate as f64;
        let (at, mut lo, mut hi) = (now_hns(), f64::INFINITY, NEVER);
        for _ in 0..500 {
            let p = line(e.snapshot(), at);
            (lo, hi) = (lo.min(p), hi.max(p));
            ms(1);
        }
        println!("clock spread {:.3} ms", (hi - lo) * 1e3);
        assert!(hi - lo < 0.002);

        // The person: channel 1 only. The rhythms of the keyboard arrive on other channels.
        for msg in [[0x91, 50, 90], [0x99, 36, 90], [0x90, 64, 90], [0xB0, 64, 127], [0x80, 64, 0]] {
            midi.tx.push(Ev { msg, t: now_hns(), raw: msg[2] }).unwrap();
        }
        ms(100);
        let live: Vec<_> = std::iter::from_fn(|| e.live.pop().ok()).map(|l| (l.key, l.on)).collect();
        assert_eq!((live, e.shared.stats.notes.load(SeqCst)), (vec![(64, true), (64, false)], 1));
        // A press from while the device was down is shown at the position of then, not sounded or timed.
        midi.tx.push(Ev { msg: [0x90, 66, 90], t: now_hns() - 5_000_000, raw: 90 }).unwrap();
        ms(50);
        let l = e.live.pop().unwrap();
        assert_eq!((l.key, l.pos <= e.snapshot().pos, e.shared.stats.notes.load(SeqCst)), (66, true, 1));
        midi.tx.push(Ev { msg: [0x80, 66, 0], t: now_hns(), raw: 0 }).unwrap();
        ms(50);
        e.live.pop().unwrap();

        // Unplugging the keyboard with a key down releases it.
        midi.shared.kbd.store(true, SeqCst);
        midi.tx.push(Ev { msg: [0x90, 65, 90], t: now_hns(), raw: 90 }).unwrap();
        ms(100);
        midi.shared.kbd.store(false, SeqCst);
        ms(100);
        assert_eq!((e.live.pop().unwrap().on, e.live.pop().unwrap().on), (true, false));

        let seq = Arc::new(Seq::compile(&song()));
        e.send(Cmd::Load(seq.clone()));
        e.send(Cmd::Unload);
        ms(50);
        assert_eq!(Arc::strong_count(&seq), 2); // waiting in the trash queue
        e.send(Cmd::Pause);
        assert_eq!((Arc::strong_count(&seq), e.snapshot().flags), (1, 0));
        println!("late {}", e.shared.stats.late.load(SeqCst));
        let t = Instant::now();
        e.stop(); // fades out, waits until the fade was played
        println!("stop took {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
}

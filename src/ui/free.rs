//! Free play: names the chord being held, lets the notes rise from the keys, and remembers everything.
use super::falling::{self, KeyLook};
use super::player::Session;
use super::*;
use crate::audio::Seq;
use crate::chord;
use crate::text::{self, t, tf};
use crate::keys::Keyboard;
use crate::model::*;
use crate::score::{self, Glyph, Head, Layout, Score, Sym, System};
use crate::song::{Take, TakeEv, estimate_bpm, from_take};
use std::sync::Arc;

const RISE: f64 = 300.0; // DIP per second
const PAUSE: f64 = 4.0; // a longer silence is shortened to this
const BAND: f32 = 120.0;
const SPACE: f32 = 6.5; // staff space of the chord's picture, DIP

pub struct Free {
    take: Take,
    start: i64,               // QueryPerformanceCounter time of the take's beginning, 100 ns
    kept: bool,               // it is a song now; the next key starts a new take
    beat: Option<(f64, f64)>, // metronome the take was played to: tempo, and where in the take one of its bars begins
    bpm: f64,
    ticking: bool,
    held: u128,
    foot: bool, // the sustain pedal is down
    trail: Vec<Rising>,
    names: Vec<(f64, u8, String)>, // when the harmony changed, next to which key, to what
    shown: Option<Shown>,
}
struct Rising {
    key: u8,
    on: f64, // seconds, the clock of `App::now`
    off: f64,
}
/// The band above the lanes.
struct Shown {
    title: String,
    symbol: String,
    notes: String,
    score: Score,
    left: NoteId, // notes before this one are the left hand's
}
impl Default for Free {
    fn default() -> Free {
        Free { take: Take::default(), start: 0, kept: false, beat: None, bpm: 100.0, ticking: false, held: 0, foot: false, trail: vec![], names: vec![], shown: None }
    }
}

fn hand_of(key: u8) -> Hand {
    if key < 60 { Hand::Left } else { Hand::Right }
}
fn keys_of(held: u128) -> Vec<u8> {
    (0..128).filter(|k| held >> k & 1 == 1).collect()
}
/// The key signature in which a chord's notes get the names that belong to it: E♭, G♭ and B♭ in E♭ minor.
fn signature(keys: &[u8], root: Option<u8>) -> KeySig {
    const MAJOR: [i8; 12] = [0, -5, 2, -3, 4, -1, 6, 1, -4, 3, -2, 5];
    let Some(root) = root else { return KeySig { tick: 0, sharps: 0, minor: false } };
    let has = |step: u8| keys.iter().any(|k| k % 12 == (root + step) % 12);
    let minor = has(3) && !has(4);
    let sharps = match (root, minor) {
        (3, true) => -6,
        (_, true) => MAJOR[(root as usize + 3) % 12],
        _ => MAJOR[root as usize],
    };
    KeySig { tick: 0, sharps, minor }
}
fn describe(keys: &[u8]) -> Shown {
    let chord = chord::name(keys);
    let sig = signature(keys, chord.as_ref().map(|c| c.root));
    let notes = keys.iter().map(|&k| text::note(k, sig, true)).collect::<Vec<_>>().join(", ");
    let note = |&key: &u8| DraftNote { tick0: 0, tick1: 4 * PPQ, key, vel: 80, hand: hand_of(key) };
    let song = song::build(&Draft { title: String::new(), notes: keys.iter().map(note).collect(), bpm: 100.0, time: (4, 4), key: Some(sig) });
    let mut score = score::layout(&score::engrave(&song), &song, Layout::Strip, 0..1, Fingering::Off);
    // Only the chord: no time signature, no bar number, and room for nothing else.
    let sys = &mut score.systems[0];
    sys.glyphs.retain(|g| !matches!(g.sym, Sym::Digit | Sym::BarNo));
    without_signature(sys, &score.heads, keys, sig);
    let heads = || score.heads.iter().map(|h| h.y);
    sys.top = heads().fold(-1.6, |a, y| a.min(y - 0.9));
    sys.bottom = heads().fold(sys.bass_y + 4.4, |a, y| a.max(y + 0.9));
    let left = keys.iter().filter(|&&k| hand_of(k) == Hand::Left).count() as NoteId;
    match chord {
        // "C 7" says no more than "C7"
        Some(c) if c.name.replace(' ', "") == c.symbol => Shown { title: c.symbol, symbol: String::new(), notes, score, left },
        Some(c) => Shown { title: c.name, symbol: c.symbol, notes, score, left },
        None => Shown { title: notes, symbol: String::new(), notes: String::new(), score, left },
    }
}

/// A chord alone is easier to read with every sharp and flat beside its note: the key signature goes, and the notes
/// it altered get their accidental. `heads` by note, in the order of `keys`.
fn without_signature(sys: &mut System, heads: &[Head], keys: &[u8], sig: KeySig) {
    const ACCIDENTALS: [Sym; 5] = [Sym::DoubleFlat, Sym::Flat, Sym::Natural, Sym::Sharp, Sym::DoubleSharp];
    const CHORD_X: f32 = 6.0; // after the clef, as without a signature
    let width = |s: Sym| match s { Sym::Sharp => 1.54, Sym::Natural => 0.91, Sym::Flat => 1.04, Sym::DoubleFlat => 1.91, _ => 1.0 };
    sys.prefix.retain(|g| !ACCIDENTALS.contains(&g.sym));
    sys.glyphs.retain(|g| !ACCIDENTALS.contains(&g.sym));
    let spelled: Vec<(u8, i8, i8)> = keys.iter().map(|&k| score::spell(k, sig)).collect();
    let mut added = vec![];
    for upper in [true, false] {
        let on_staff = |i: &usize| (heads[*i].y < sys.bass_y - 2.0) == upper;
        let mut ids: Vec<usize> = (0..keys.len()).filter(on_staff).collect();
        ids.sort_by(|&a, &b| heads[a].y.total_cmp(&heads[b].y));
        let first = ids.iter().map(|&i| heads[i].x).fold(f32::INFINITY, f32::min);
        let mut stacks: Vec<f32> = vec![]; // lowest accidental in each, as in the engraver
        for &i in &ids {
            let (step, alter, octave) = spelled[i];
            let shared = ids.iter().any(|&j| j != i && (spelled[j].0, spelled[j].2) == (step, octave)); // F and F sharp
            if alter == 0 && !shared {
                continue;
            }
            let sym = ACCIDENTALS[(alter + 2).clamp(0, 4) as usize];
            let y = heads[i].y;
            let s = stacks.iter().position(|&low| y - low >= 3.0).unwrap_or(stacks.len());
            stacks.resize(stacks.len().max(s + 1), y);
            stacks[s] = y;
            added.push(Glyph { x: first - 0.3 - 1.6 * s as f32 - width(sym), y, sym, arg: 0, flip: false, size: 1.0, note: i as NoteId });
        }
    }
    let left = added.iter().map(|g| g.x).chain(heads.iter().map(|h| h.x)).fold(f32::INFINITY, f32::min);
    let dx = CHORD_X - left;
    sys.glyphs.extend(added);
    for g in &mut sys.glyphs {
        g.x += dx;
    }
    sys.glyphs.sort_by(|a, b| a.x.total_cmp(&b.x));
    sys.lines.retain(|l| l.x0 != l.x1 || l.note != NO_NOTE || (l.y1 - l.y0).abs() < 4.0); // the bar line
    for l in &mut sys.lines {
        (l.x0, l.x1) = (l.x0 + dx, l.x1 + dx);
    }
    for b in &mut sys.blocks {
        b.x += dx;
    }
    sys.width = heads.iter().map(|h| h.x + h.w).fold(0.0, f32::max) + dx + 2.0;
}

impl Free {
    fn listen(&mut self, e: &LiveEv) {
        let now = e.t as f64 * 1e-7;
        if !e.on {
            self.held &= !(1 << e.key);
            self.trail.iter_mut().filter(|r| r.key == e.key && r.off == f64::INFINITY).for_each(|r| r.off = now);
        } else {
            if self.kept || self.take.ev.is_empty() {
                (self.take, self.start, self.kept, self.beat) = (Take::default(), e.t, false, None);
                self.take.foot(0.0, self.foot); // a foot already down sustains the first notes
            }
            let idle = (e.t - self.start) as f64 * 1e-7 - self.seconds();
            if idle > PAUSE && self.held == 0 {
                let bar = if self.beat.is_some() { 240.0 / self.bpm } else { 1e-3 }; // stay on the metronome's grid
                let cut = ((idle - PAUSE) / bar).floor() * bar;
                self.start += (cut * 1e7) as i64;
                // the pedal moved during the silence: it moves with what comes after it, never before what came before
                let last = self.seconds();
                self.take.pedal.iter_mut().filter(|p| p.0 > last).for_each(|p| p.0 = (p.0 - cut).max(last));
            }
            self.held |= 1 << e.key;
            self.trail.push(Rising { key: e.key, on: now, off: f64::INFINITY });
            let keys = keys_of(self.held);
            if let Some(c) = chord::name(&keys) {
                // Fingers never land at the same instant: a name given a moment ago was only on the way to this one.
                self.names.pop_if(|n| n.0 > now - 0.15);
                if self.names.last().is_none_or(|n| n.2 != c.symbol) {
                    self.names.push((now, keys[keys.len() - 1], c.symbol));
                }
            }
            if self.ticking {
                self.beat = Some((self.bpm, (e.t - self.start) as f64 * 1e-7 - e.pos));
            }
        }
        if !self.take.ev.is_empty() || e.on {
            self.take.push(TakeEv { t: (e.t - self.start) as f64 * 1e-7, key: e.key, vel: e.vel, on: e.on });
        }
    }
    fn pedal(&mut self, e: &FootEv) {
        self.foot = e.down;
        if !self.kept && !self.take.ev.is_empty() {
            self.take.foot((e.t - self.start) as f64 * 1e-7, e.down);
        }
    }
    /// Length of the take so far.
    fn seconds(&self) -> f64 {
        self.take.ev.last().map_or(0.0, |e| e.t)
    }
    fn song(&self, title: &str) -> Song {
        let Some((bpm, bar_line)) = self.beat else { return from_take(&self.take, title, estimate_bpm(&self.take)) };
        let shift = (-bar_line).rem_euclid(240.0 / bpm);
        let ev = self.take.ev.iter().map(|e| TakeEv { t: e.t + shift, ..*e }).collect();
        from_take(&Take { ev, pedal: self.take.pedal.iter().map(|&(t, down)| (t + shift, down)).collect() }, title, bpm)
    }
    /// The metronome is a song of empty bars.
    fn tick(&mut self, app: &mut App, on: bool) {
        self.ticking = on;
        if on {
            let mut song = song::build(&Draft { title: String::new(), notes: vec![], bpm: self.bpm, time: (4, 4), key: Some(signature(&[], None)) });
            song.bars = (0..10_000).map(|i| Bar { tick: i * 4 * PPQ, t: i as f64 * 240.0 / self.bpm, num: 4, den: 4 }).collect(); // four hours or more
            song.len = song.bars[song.bars.len() - 1].t;
            for c in [Cmd::Load(Arc::new(Seq::compile(&song))), Cmd::Speed(1.0), Cmd::Wait(false), Cmd::Metronome(true), Cmd::Play { from: None, count_in: false }] {
                app.send(c);
            }
        } else {
            app.send(Cmd::Unload);
        }
    }
}

/// Writes the take into the songs folder and shows it in the library. Returns the name of the new song.
fn keep(app: &mut App, song: &Song, replace: bool) -> Result<String, String> {
    if app.engine.is_none() {
        return Ok(song.title.clone()); // pictures leave no files
    }
    let path = song::keep(song, &song.title, replace).map_err(|e| tf("error.write", &[("why", &e)]))?;
    let saved = song::load(&path)?;
    let (title, progress) = (saved.title.clone(), Progress::load(&app.dir, &saved));
    let entry = Entry { song: saved.into(), path: Some(path) };
    match app.library.iter().position(|e| e.path == entry.path) {
        Some(i) => (app.library[i], app.progress[i]) = (entry, progress),
        None => {
            app.library.push(entry);
            app.progress.push(progress);
        }
    }
    Ok(title)
}
/// Before anything else takes over, or the program ends: what was played becomes "Last session".
pub fn leave(app: &mut App) {
    let mut free = std::mem::take(&mut app.free);
    if free.ticking {
        free.tick(app, false);
    }
    if !free.kept && !free.take.ev.is_empty()
        && let Err(e) = keep(app, &free.song(t("free.last_session")), true)
    {
        app.say(tf("free.lost", &[("why", &e)]), 12.0);
    }
}

pub fn frame(app: &mut App, ui: &mut Ui) {
    let mut free = std::mem::take(&mut app.free);
    // keys and pedal in the order they came: a foot pressed before the first key belongs to the take
    let (mut keys, mut feet) = (app.live.iter().peekable(), app.foot.iter().peekable());
    loop {
        match (keys.peek(), feet.peek()) {
            (Some(k), Some(f)) if f.t < k.t => free.pedal(feet.next().unwrap()),
            (Some(_), _) => free.listen(keys.next().unwrap()),
            (None, Some(_)) => free.pedal(feet.next().unwrap()),
            (None, None) => break,
        }
    }
    if app.live.iter().any(|e| e.on) {
        let keys = if free.held == 0 { vec![app.live.iter().rfind(|e| e.on).unwrap().key] } else { keys_of(free.held) };
        free.shown = Some(describe(&keys));
    }
    let go = draw(app, &mut free, ui);
    let replay = go == Some(Go::Hear);
    if replay && free.ticking {
        free.tick(app, false);
    }
    let song = replay.then(|| free.song(t("free.song")));
    app.free = free;
    if let Some(song) = song {
        app.free.trail.clear();
        app.free.names.clear();
        Session::replay(app, song, 1.0, None);
    } else if go == Some(Go::Songs) {
        leave(app);
        app.screen = Screen::Library;
    }
}
#[derive(PartialEq)]
enum Go {
    Songs,
    Hear,
}

fn draw(app: &mut App, f: &mut Free, ui: &mut Ui) -> Option<Go> {
    let mut looks = [KeyLook::default(); 128];
    for k in keys_of(app.held) {
        looks[k as usize] = KeyLook::lit(k, hand_of(k));
    }
    let w = ui.g.w;
    let gear = rect(w - MARGIN - BUTTON, 10.0, BUTTON, BUTTON);
    let panel = if app.panel { settings::under(gear, ui.g.h) } else { RectF::default() };
    ui.mask = [RectF::default(), panel];
    let piano = falling::idle_piano(app, ui, Keyboard::FULL, looks);
    let band = rect(0.0, 64.0, w, BAND);
    let lanes = RectF { l: 0.0, t: band.b, r: w, b: piano.t };
    trail(app, f, ui.g, lanes);
    chord_band(f, ui.g, band);
    falling::pedal(ui, app, 16.0, piano.t - 10.0 - falling::PEDAL_H / 2.0);

    ui.g.rect(rect(0.0, 0.0, w, 64.0), PANEL);
    let mut row = RectF { l: MARGIN, r: w - MARGIN, t: 10.0, b: 54.0 };
    let mut go = None;
    let width = ui.button_w(t("library.title")) + 16.0;
    if ui.button(row.cut_left(width), Some(Icon::Back), t("library.title"), Look::Plain) || (ui.input.key(VK_ESCAPE) && !app.panel) {
        go = Some(Go::Songs);
    }
    row.cut_left(16.0);
    if ui.input.key(VK_ESCAPE) {
        app.panel = false;
    }
    settings::button(app, ui, row.cut_right(BUTTON));
    row.cut_right(14.0);

    let empty = f.take.ev.is_empty();
    let width = ui.button_w(t("free.keep")).max(ui.button_w(t("free.kept"))) + 8.0;
    if ui.button(row.cut_right(width), None, t(if f.kept { "free.kept" } else { "free.keep" }), if empty || f.kept { Look::Disabled } else { Look::Primary }) {
        match keep(app, &f.song(t("free.song")), false) {
            Ok(title) => {
                f.kept = true;
                app.say(tf("free.kept_as", &[("title", &title)]), 6.0);
            }
            Err(e) => app.say(tf("free.not_kept", &[("why", &e)]), 12.0),
        }
    }
    row.cut_right(10.0);
    let width = ui.button_w(t("free.hear"));
    if ui.button(row.cut_right(width), None, t("free.hear"), if empty { Look::Disabled } else { Look::Plain }) {
        go = Some(Go::Hear);
    }
    row.cut_right(24.0);
    if f.ticking {
        let step = ui.stepper(row.cut_right(Ui::STEPPER_W), &format!("{:.0}", f.bpm));
        if step != 0 {
            f.bpm = (f.bpm + 4.0 * step as f64).clamp(40.0, 200.0);
            f.tick(app, true);
        }
        row.cut_right(14.0);
    }
    let width = ui.switch_w(t("transport.metronome"));
    if ui.switch(row.cut_right(width), t("transport.metronome"), f.ticking, true) {
        f.tick(app, !f.ticking);
    }
    row.cut_right(24.0);
    let secs = f.seconds() as u32;
    let message = app.message().map(str::to_string);
    let under = match message {
        Some(m) => m,
        None if empty => t("free.nothing_yet").into(),
        None => tf("free.played", &[("time", &format!("{}:{:02}", secs / 60, secs % 60))]),
    };
    ui.g.text(t("free.title"), 19.0, true, Align::Left, RectF { b: row.t + 24.0, ..row }, TEXT);
    ui.g.text(&under, 14.0, false, Align::Left, RectF { t: row.t + 25.0, ..row }, MUTED);
    if app.panel && panel.r > 0.0 {
        settings::panel(app, ui, panel);
    }
    go
}

/// What was played rises from the keys and fades.
fn trail(app: &mut App, f: &mut Free, g: &mut Gfx, r: RectF) {
    let now = app.now;
    let height = |t: f64| ((now - t).max(0.0) * RISE) as f32; // above the key line
    let fading = |d: f32| (1.0 - d / r.h()).clamp(0.0, 1.0);
    f.trail.retain(|b| height(b.off.min(now)) < r.h());
    f.names.retain(|n| height(n.0) < r.h());
    if !f.trail.is_empty() {
        app.animate();
    }
    g.clip(r);
    for c in (24..=108).step_by(12) {
        g.vline(falling::key_rect(r, Keyboard::FULL, c).l, r.t, r.b, CONTROL);
    }
    for black in [false, true] {
        for b in f.trail.iter().filter(|b| keys::is_black(b.key) == black) {
            let k = falling::key_rect(r, Keyboard::FULL, b.key);
            let (w, low) = (k.w() * 0.94, height(b.off));
            let (l, bottom) = (g.snap(k.center().x - w / 2.0), r.b - low);
            let body = RectF { l, r: l + g.snap(w), t: (r.b - height(b.on)).min(bottom - 4.0), b: bottom };
            let color = if black { hand_dark(hand_of(b.key)) } else { hand_color(hand_of(b.key)) };
            g.rrect(body, 8.0f32.min(body.h() / 2.0).min(w / 2.0), fade(color, fading(low)));
        }
    }
    g.snap_text = false;
    for (t, key, name) in &f.names {
        let k = falling::key_rect(r, Keyboard::FULL, *key);
        let y = r.b - height(*t);
        g.label(name, 16.0, false, Align::Left, k.r + 8.0, y + 14.0, fade(MUTED, fading(height(*t)).sqrt()));
    }
    g.snap_text = true;
    g.unclip();
    if f.take.ev.is_empty() {
        g.text(t("free.invite"), 28.0, false, Align::Center, r, SECONDARY);
    }
}

fn chord_band(f: &Free, g: &mut Gfx, r: RectF) {
    g.hline(r.l, r.r, r.b - 1.0, HAIRLINE);
    let Some(c) = &f.shown else { return };
    let a = if f.held == 0 { 0.5 } else { 1.0 }; // it was let go: still there to read, but quiet
    let sys = &c.score.systems[0];
    let (t, b) = (r.t + 8.0, r.b - 9.0);
    let s = ((b - t - 6.0) / (sys.bottom - sys.top)).min(SPACE);
    let end = sys.width;
    let paper = g.snap_rect(RectF { l: r.r - MARGIN - end * s - 24.0, r: r.r - MARGIN, t, b });
    let room = paper.l - 2.0 * MARGIN;
    let gap = if c.symbol.is_empty() { 0.0 } else { 20.0 };
    let wide = g.text_w(&c.title, 60.0, true) + g.text_w(&c.symbol, 30.0, false) + gap;
    let k = (room / wide).min(1.0);
    let top = r.t + (r.h() - 96.0) / 2.0; // name and notes stand in the middle of the band
    let line = if c.notes.is_empty() { RectF { l: MARGIN, ..r } } else { RectF { l: MARGIN, t: top + 6.0, b: top + 66.0, ..r } };
    g.text(&c.title, (60.0 * k).floor(), true, Align::Left, line, fade(TEXT, a));
    let x = MARGIN + g.text_w(&c.title, (60.0 * k).floor(), true) + gap * k;
    g.label(&c.symbol, (30.0 * k).floor(), false, Align::Left, x, line.center().y + 21.5 * k, fade(MUTED, a));
    g.text(&c.notes, 18.0, false, Align::Left, RectF { l: MARGIN + 2.0, t: top + 66.0, b: top + 90.0, r: paper.l }, fade(SECONDARY, a));

    g.rrect(paper, 8.0, mix(GROUND, PAPER, a));
    let origin = pt(paper.l + 12.0, paper.center().y - (sys.top + sys.bottom) / 2.0 * s);
    g.system(sys, origin, s, (0.0, end), true, &[], &|n, _| if n == NO_NOTE { INK } else if n < c.left { PAPER_LEFT } else { PAPER_RIGHT });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_play_keeps_the_pedal() {
        let mut f = Free::default();
        let sec = |s: f64| (s * 1e7) as i64;
        let key = |t, on| LiveEv { key: 60, vel: 80, on, piano: true, raw: 0, pos: 0.0, t, halted: false };
        let foot = |t, down| FootEv { down, pos: 0.0, t, halted: false };
        f.pedal(&foot(sec(1.0), true)); // down before the first key: it sustains the first note
        f.listen(&key(sec(2.0), true));
        f.pedal(&foot(sec(3.0), false));
        f.listen(&key(sec(3.5), false));
        // a long silence is shortened; the foot pressed during it comes along, never before the last key
        f.pedal(&foot(sec(10.0), true));
        f.listen(&key(sec(20.0), true));
        f.listen(&key(sec(21.0), false));
        assert_eq!(f.take.pedal[..2], [(0.0, true), (1.0, false)]);
        let (t, down) = f.take.pedal[2];
        assert!(down && t >= 1.5 && t <= f.take.ev[2].t, "{t}");
        let song = f.song("t");
        assert!(song.pedal.len() == 4 && song.pedal[0] == (0.0, true) && song.pedal[3] == (song.len, false));
    }
}

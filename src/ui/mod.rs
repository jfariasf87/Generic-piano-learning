//! The app behind the window: state shared by all screens, theme, and the glue to the engine.
//! Every frame runs `App::frame` once: it reads the engine, then the current screen reacts and draws.
pub mod falling;
pub mod free;
pub mod library;
pub mod player;
pub mod reading;
pub mod review;
pub mod score_view;
pub mod settings;
pub mod widgets;

use crate::audio::{Cmd, Engine, FootEv, LiveEv, Snapshot};
use crate::dynamics::{Range, Touch};
pub use crate::ffi::{Pt, RectF};
pub use crate::gfx::{Align, Gfx, fade, mix, pt, rect};
use crate::model::{Attached, Hand, KeySig};
use crate::progress::{OnOpen, Progress, Settings};
use crate::song::{self, Entry};
use crate::{keys, progress, text};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::SeqCst;
pub use widgets::{BUTTON, Icon, Input, Look, TEXT_SIZE, Ui};

// ---------------------------------------------------------------- theme (ui-spec.md)
pub const GROUND: u32 = 0xFF0F1013;
pub const PANEL: u32 = 0xFF17181D;
pub const CONTROL: u32 = 0xFF24262D;
pub const CONTROL_ON: u32 = 0xFF454955;
pub const HAIRLINE: u32 = 0xFF2A2C33;
pub const TEXT: u32 = 0xFFECEDF0;
pub const SECONDARY: u32 = 0xFFC9CCD3;
pub const MUTED: u32 = 0xFFA3A7B0;
pub const FAINT: u32 = 0xFF6B6F79; // disabled controls, keys that are not attached
pub const RIGHT: u32 = 0xFFFFC14D;
pub const LEFT: u32 = 0xFF6AA8FF;
pub const FELT: u32 = 0xFF9B2335;
pub const WRONG: u32 = 0xFFE0566A;
pub const PAPER: u32 = 0xFFF7F8FA;
pub const INK: u32 = 0xFF15161A;
pub const PAPER_RIGHT: u32 = 0xFFA85F00;
pub const PAPER_LEFT: u32 = 0xFF1F5FC4;
pub const CURSOR_BAND: u32 = 0xFFDCE0E8;
pub const CURRENT_BAR: u32 = 0xFFE9ECF1;
pub const LOOP_REGION: u32 = 0xFF3A3D47;
pub const MARGIN: f32 = 20.0;

pub const fn hand_color(h: Hand) -> u32 {
    match h { Hand::Left => LEFT, Hand::Right => RIGHT }
}
/// Falling notes on black keys.
pub const fn hand_dark(h: Hand) -> u32 {
    match h { Hand::Left => 0xFF3F7FDB, Hand::Right => 0xFFD9962A }
}
/// Keys of the starting position.
pub const fn hand_pale(h: Hand) -> u32 {
    match h { Hand::Left => 0xFFA9CCFF, Hand::Right => 0xFFFFD98F }
}

// Windows virtual keys used as shortcuts. Letters and digits are piano keys.
pub const VK_TAB: u32 = 0x09;
pub const VK_RETURN: u32 = 0x0D;
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_SPACE: u32 = 0x20;
pub const VK_HOME: u32 = 0x24;
pub const VK_LEFT: u32 = 0x25;
pub const VK_UP: u32 = 0x26;
pub const VK_RIGHT: u32 = 0x27;
pub const VK_DOWN: u32 = 0x28;
pub const VK_F5: u32 = 0x74;
pub const VK_F6: u32 = 0x75;
pub const VK_F7: u32 = 0x76;
pub const VK_L: u32 = 0x4C;
pub const VK_F8: u32 = 0x77;
pub const VK_F9: u32 = 0x78;
pub const VK_F11: u32 = 0x7A;

/// A value on its way to a target. `at` is 0 until something moves.
#[derive(Clone, Copy, Debug, Default)]
pub struct Glide {
    from: f32,
    to: f32,
    start: f64,
    secs: f64,
}
impl Glide {
    pub const fn rest(v: f32) -> Glide {
        Glide { from: v, to: v, start: 0.0, secs: 0.0 }
    }
    pub fn go(&mut self, to: f32, now: f64, secs: f64) {
        if to != self.to {
            *self = Glide { from: self.at(now), to, start: now, secs };
        }
    }
    pub fn at(&self, now: f64) -> f32 {
        if self.done(now) {
            return self.to;
        }
        let k = ((now - self.start) / self.secs).max(0.0) as f32;
        self.from + (self.to - self.from) * k * k * (3.0 - 2.0 * k)
    }
    pub fn done(&self, now: f64) -> bool {
        now >= self.start + self.secs
    }
}

/// "92 %", rounded down: only a take without a mistake shows 100.
pub fn percent(x: f32) -> String {
    format!("{:.0} %", (x * 100.0 + 0.001).floor())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Library,
    Player,
    Reading,
    Review,
    Free,
}

pub struct App {
    pub engine: Option<Engine>, // None: pictures
    pub library: Vec<Entry>,
    pub progress: Vec<Progress>, // parallel to `library`
    pub settings: Settings,
    pub dir: PathBuf,
    pub screen: Screen,
    pub player: Option<player::Session>,
    pub panel: bool, // settings panel open
    pub list: library::List,
    pub report: Option<review::Report>, // made when the review opens
    pub free: free::Free,
    /// This frame's time in seconds (QueryPerformanceCounter, smoothed) and the time since the last one.
    pub now: f64,
    pub dt: f64,
    pub snap: Snapshot,
    pub live: Vec<LiveEv>, // key presses and releases that arrived since the last frame
    pub held: u128,        // keys down now, whatever pressed them
    pub foot: Vec<FootEv>, // sustain pedal changes that arrived since the last frame
    pub pedal: bool,       // the sustain pedal is down now
    pub pedal_seen: bool,  // a pedal event came in this run: there is a pedal to show
    pub pedal_asked: bool, // the pedal is followed and none was seen: "press it once" was said in this run
    pub touch: Touch,      // the player's soft and loud, learnt from every press of the piano keyboard
    pub kbd: bool,         // piano keyboard connected
    pub kbd_seen: bool,    // it was connected at some time in this session
    pub title: Option<String>, // new window title for the window to pick up
    shared_audio: bool, // what the engine was last told
    pub ask_file: bool, // set this to show the system's "Open" dialog; the choice arrives like a dropped file
    pub typing: bool,   // a number is being typed: the computer keyboard plays no notes
    message: Option<(String, f64)>,
    scans: Vec<(u16, u8)>, // computer keys down and the note each one started
    mouse_key: Option<u8>,
    wake: f64, // when the next frame is needed
    answer: f64, // until then the engine may still answer a command: keep drawing
}

impl App {
    /// `progress` comes from the same folder as the library; `engine` is None for pictures.
    pub fn new(engine: Option<Engine>, library: Vec<Entry>, progress: Vec<Progress>, settings: Settings, dir: PathBuf) -> App {
        text::set(settings.lang, settings.names);
        let touch = Touch::seeded(settings.touch_soft, settings.touch_loud, settings.touch_notes);
        let app = App {
            shared_audio: settings.shared_audio, engine, library, progress, settings, dir, screen: Screen::Library, player: None, panel: false,
            list: Default::default(), report: None, free: Default::default(),
            now: 0.0, dt: 0.0, snap: Snapshot { limit: f64::INFINITY, count_to: f64::NEG_INFINITY, ..Default::default() },
            live: vec![], held: 0, foot: vec![], pedal: false, pedal_seen: false, pedal_asked: false, kbd: false, kbd_seen: false, title: None, ask_file: false, typing: false, message: None,
            scans: vec![], mouse_key: None, wake: 0.0, answer: 0.0, touch,
        };
        app.publish_touch();
        app
    }
    /// The range the player is judged in: what was learnt so far, or the standard bands before a few notes were played.
    pub fn range(&self) -> Range {
        self.touch.range().unwrap_or(Range::STANDARD)
    }
    /// Learns the touch from this frame's presses of the piano keyboard (never the computer keyboard or the mouse).
    /// Soft and loud move rarely once learnt: the settings are saved when they do, and on closing.
    pub(crate) fn learn_touch(&mut self) {
        let before = self.touch.learnt();
        let mut any = false;
        for e in self.live.iter().filter(|e| e.on && e.piano && e.raw > 0) {
            self.touch.learn(e.raw);
            any = true;
        }
        if !any {
            return;
        }
        let (soft, loud) = self.touch.range().map_or((0, 0), |r| (r.soft, r.loud));
        self.settings.touch_notes = self.touch.notes();
        let moved = (soft, loud) != (self.settings.touch_soft, self.settings.touch_loud);
        (self.settings.touch_soft, self.settings.touch_loud) = (soft, loud);
        if moved || before != self.touch.learnt() {
            if self.engine.is_some() {
                let _ = self.settings.save(&self.dir);
            }
            self.publish_touch();
        }
    }
    /// The learnt range to the curve in the MIDI callback; 0 (the gentle curve) until it is learnt.
    fn publish_touch(&self) {
        if let Some(e) = &self.engine {
            e.shared.touch.store(self.touch.learnt().map_or(0, Range::packed), std::sync::atomic::Ordering::Relaxed);
        }
    }
    pub fn send(&mut self, c: Cmd) {
        if let Some(e) = &mut self.engine {
            e.send(c);
            self.answer = self.now + 0.1; // the answer comes with a snapshot or a key event a few ms later
            self.animate();
        }
    }
    /// The sound output now, for the settings. Nothing without an engine (pictures).
    pub fn sound(&self) -> Option<crate::audio::Sound> {
        self.engine.as_ref().map(|e| e.shared.sound())
    }
    /// The screen moves: draw the next frame as soon as possible.
    pub fn animate(&mut self) {
        self.wake = 0.0;
    }
    /// Something changes at this time (`now` clock): draw a frame then.
    pub fn wake_at(&mut self, t: f64) {
        self.wake = self.wake.min(t);
    }
    /// 0: now; infinity: not before something happens.
    pub fn next_frame(&self) -> f64 {
        self.wake
    }
    /// A short message for the status slot of the current screen.
    pub fn say(&mut self, text: impl Into<String>, secs: f64) {
        self.message = Some((text.into(), self.now + secs));
    }
    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().map(|m| m.0.as_str())
    }
    /// True when an idle window has something new to show. A key on the piano keyboard reaches `live` through the audio
    /// thread, which cannot wake us, a few ms after its WM_APP; so "a key came in the last 0.1 s" counts as news too.
    pub fn changed(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| {
            let s = e.snapshot();
            let key = crate::audio::now_hns() - e.shared.stats.last_rx.load(SeqCst) < 1_000_000;
            key || !e.live.is_empty() || !e.foot.is_empty() || s.epoch != self.snap.epoch || s.flags != self.snap.flags || e.shared.kbd.load(SeqCst) != self.kbd
        })
    }

    /// One frame: input and engine first, then the current screen updates itself and draws. Returns whether to show the resize cursor.
    pub fn frame(&mut self, g: &mut Gfx, input: &Input, now: f64, dt: f64) -> bool {
        (self.now, self.dt) = (now, dt);
        self.wake = if now < self.answer { 0.0 } else { f64::INFINITY };
        if let Some(e) = &mut self.engine {
            self.snap = e.snapshot();
            while let Ok(ev) = e.live.pop() {
                self.live.push(ev);
            }
            while let Ok(ev) = e.foot.pop() {
                self.foot.push(ev);
            }
            self.kbd = e.shared.kbd.load(std::sync::atomic::Ordering::Relaxed);
            self.kbd_seen |= self.kbd;
        }
        self.learn_touch();
        for ev in &self.live {
            let bit = 1u128 << ev.key;
            if ev.on { self.held |= bit } else { self.held &= !bit }
        }
        if let Some(e) = self.foot.last() {
            (self.pedal, self.pedal_seen) = (e.down, true);
        }
        self.find_half();
        self.computer_keys(input);
        match self.message {
            Some((_, until)) if now >= until => self.message = None,
            Some((_, until)) => self.wake_at(until),
            None => {}
        }
        if let Some(path) = input.dropped.last()
            && let Err(e) = self.open_file(path)
        {
            self.say(library::refusal(path, &e), 12.0);
        }
        self.typing = false; // the screen says so again if a number is still being typed
        let before = self.screen;
        let mut ui = Ui { g, input, mask: Default::default(), resize_cursor: false };
        match self.screen {
            Screen::Player => player::frame(self, &mut ui),
            Screen::Reading => reading::frame(self, &mut ui),
            Screen::Library => library::frame(self, &mut ui),
            Screen::Review => review::frame(self, &mut ui),
            Screen::Free => free::frame(self, &mut ui),
        }
        // What these two worked out is made afresh at the next visit.
        if self.screen != Screen::Library {
            self.list = Default::default();
        }
        if self.screen != Screen::Review {
            self.report = None;
        }
        // Another screen (the song ended, say): it has not been drawn yet. A click may have changed what was drawn.
        if self.screen != before || input.pressed || input.released || !input.keys.is_empty() || !input.dropped.is_empty() {
            self.animate();
        }
        self.live.clear();
        self.foot.clear();
        ui.resize_cursor
    }

    /// A key of the half that is supposed to be detached can only mean that it is attached.
    fn find_half(&mut self) {
        let (lo, hi) = self.settings.attached.range();
        if self.live.iter().any(|e| e.on && e.piano && !(lo..=hi).contains(&e.key)) {
            self.say(text::t(if self.settings.attached == Attached::Left { "found.right" } else { "found.left" }), 3.0);
            self.settings.attached = Attached::All;
            self.settings_changed();
        }
    }
    /// Call after every change of `settings`: saves them and lets the open song follow.
    pub fn settings_changed(&mut self) {
        text::set(self.settings.lang, self.settings.names);
        if self.engine.is_some() {
            let _ = self.settings.save(&self.dir);
        }
        if self.settings.shared_audio != self.shared_audio {
            self.shared_audio = self.settings.shared_audio;
            self.send(Cmd::Shared(self.shared_audio));
        }
        if let Some(mut s) = self.player.take() {
            s.configure(self);
            self.player = Some(s);
        }
    }
    /// A note from the mouse or the computer keyboard.
    pub fn note(&mut self, key: u8, on: bool) {
        self.send(Cmd::Note { key, vel: 80, on, t: crate::audio::now_hns() });
    }
    fn computer_keys(&mut self, input: &Input) {
        for k in &input.keys {
            if !k.down {
                if let Some(i) = self.scans.iter().position(|s| s.0 == k.scan) {
                    let key = self.scans.swap_remove(i).1;
                    self.note(key, false);
                }
            } else if !input.ctrl && !self.typing && let Some(key) = keys::from_scancode(k.scan) {
                self.scans.push((k.scan, key));
                self.note(key, true);
            }
        }
    }
    /// The key the mouse holds down on the drawn piano (what `falling::piano` returned).
    pub fn mouse_plays(&mut self, key: Option<u8>) {
        if key != self.mouse_key {
            if let Some(k) = self.mouse_key {
                self.note(k, false);
            }
            if let Some(k) = key {
                self.note(k, true);
            }
            self.mouse_key = key;
        }
    }
    /// The window lost the keyboard: key-up messages will not arrive any more.
    pub fn focus_lost(&mut self) {
        for (_, key) in std::mem::take(&mut self.scans) {
            self.note(key, false);
        }
    }
    /// Adds a MIDI file to the library (a copy goes into its folder) and opens it.
    pub fn open_file(&mut self, path: &Path) -> Result<(), String> {
        let song = song::load(path)?;
        let known = self.library.iter().position(|e| e.song.hash == song.hash);
        let i = known.unwrap_or_else(|| {
            let copy = self.dir.join(path.file_name().unwrap_or_default());
            if !copy.exists() {
                let _ = std::fs::copy(path, &copy); // if this fails the song is here until the app closes
            }
            self.progress.push(Progress::load(&self.dir, &song));
            self.library.push(Entry { song: song.into(), path: Some(copy) });
            self.library.len() - 1
        });
        self.open(i);
        Ok(())
    }
    /// Shows library entry `i` in the player, ready to start.
    pub fn open(&mut self, i: usize) {
        if let Some(mut s) = self.player.take() {
            s.leave(self);
        }
        free::leave(self);
        self.title = Some(song::title(&self.library[i].song).into());
        let mut s = player::Session::new(self.library[i].song.clone(), Some(i), self.progress[i].clone());
        match self.settings.on_open {
            OnOpen::Ask => s.asking = true,
            chosen => s.wait = chosen == OnOpen::Wait,
        }
        s.load(self);
        self.player = Some(s);
        self.screen = Screen::Player;
    }
    /// "Read something new": the sight-reading screen with a fresh piece.
    pub fn read_new(&mut self) {
        if let Some(mut s) = self.player.take() {
            s.leave(self);
        }
        free::leave(self);
        reading::open(self);
    }
    /// Before the program ends.
    pub fn close(&mut self) {
        if self.engine.is_some() {
            let _ = self.settings.save(&self.dir); // the touch learnt in this run
        }
        free::leave(self);
        if let Some(mut s) = self.player.take() {
            s.leave(self);
        }
        if let Some(e) = self.engine.take() {
            e.stop();
        }
    }
    pub fn today(&self) -> u32 {
        progress::today()
    }
}

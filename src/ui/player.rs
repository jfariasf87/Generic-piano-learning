//! The player: one song being practised. Holds the practice state, drives the engine, and draws everything but the score itself.
use super::falling::{self, FELT_H, KeyLook, Looks};
use super::widgets::NoteMap;
use super::*;
use crate::audio::{ENDED, FootEv, HALTED, PLAYING, Seq};
use crate::coach::{self, Coach, NEED, Plan, Step};
use crate::dynamics;
use crate::finger::{self, Pose};
use crate::keys::Keyboard;
use crate::model::*;
use crate::pedal::{self, Fault, Foot, Hit};
use crate::practice::{Mark, Practice, WINDOW_MS};
use crate::progress::OnOpen;
use crate::song::{Take, TakeEv};
use crate::text::{self, t, tf, tn};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Falling,
    Both,
    Score,
}
/// Reading pieces and replayed takes run on the same machinery with less around it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Song,
    Reading,
    Replay,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Ready,  // at the start position, hands shown, the first notes start it
    Paused, // the same in the middle of the song
    Lost,   // the piano was unplugged while playing
    Playing,
    Ended { since: f64 },
}
/// What a key that is down did when it was pressed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Press {
    Neutral,
    Right(Hand),
    Wrong,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    New { from: u32 },  // a loop is being drawn from this bar
    Edge { keep: u32 }, // one end moves, this bar line stays
}

pub struct Session {
    pub entry: Option<usize>, // index in the library
    pub mode: Mode,
    pub source: Arc<Song>, // as written
    pub song: Arc<Song>,   // maybe moved by octaves to fit the keys
    pub view: View,
    pub wait: bool,
    pub left: bool, // hands the person plays; neither = listen
    pub right: bool,
    pub listening: Option<(bool, bool)>, // the Listen button plays every part: the hands to give back when it stops
    pub asking: bool,                    // just opened: asks whether to wait for the person or keep going
    remember: bool,                      // that question's "Remember my choice"
    pub tempo_edit: Option<String>,      // the tempo being typed in, None when it is not
    pub mixed: bool,                     // "Wait for me" changed during this take: it is not kept as a result
    pub kept: bool,                      // the take that just ended was kept as a result (the whole song, one setting)

    pub speed: f32,
    pub metronome: bool,
    pub all_keys: bool,             // show 88 keys instead of those the song uses
    pub fall: f32,                  // falling speed, DIP per song second
    pub region: Option<(u32, u32)>, // loop over these bars, end exclusive
    pub coach: Option<Coach>,       // practising: the loop speeds up with clean plays
    pub plan: Option<Plan>,         // what the practice panel shows; None until it is first opened or practice starts
    pub setup: bool,                // the practice panel is open
    setup_edit: [Option<String>; 5], // what is being typed into its fields
    practice_at: RectF,             // the transport's Practice button in the last frame: the panel hangs under it
    metronome_was: Option<bool>,    // practising: the metronome before practice began, given back when it ends
    pub fingered: Vec<bool>,        // per note: its finger number shows, for a mistake in its bar not yet played clean
    pub phase: Phase,
    pub pos: f64,      // song seconds on screen
    pub count_to: f64, // a count-in runs until here; -infinity otherwise
    pub practice: Practice,
    pub progress: Progress,
    pub mastery: Vec<Mastery>, // per bar, for the hands being practised
    pub take: Take,
    pub kb: Keyboard,
    crop: Keyboard, // the keys the song needs; `kb` may show more of them in a wide window
    pub longest: f64,                 // longest note, for keys::visible
    pub names: Vec<(String, String)>, // per key: "B♭3" and "B♭", spelled for this song
    pub stuck: bool,                  // the song has been waiting for 2 s
    pub sheet: score_view::Sheet,
    pub reading: reading::State,
    pub origin: Option<Box<Session>>, // replay: the finished session to go back to; None = free play
    map: NoteMap,
    epoch: u32,
    passes: u32,
    judged: usize,      // first bar not recorded in this traversal
    ran: bool,          // the engine has reported PLAYING since the last start
    pub first: Vec<NoteId>, // the notes that start the song when held together
    pub poses: [Option<Pose>; 2],
    pressed: [Option<Press>; 128],
    halted_at: Option<f64>,
    restart_at: Option<f64>, // the lowest key is being held: restart then
    big: Glide,              // 1 = tall piano of the starting position
    pub rows: Glide,          // 1 = header and transport in their place, 0 = out of the way
    over: Glide,             // the same rows sliding over the content while playing
    hands: Glide,
    drag: Option<Drag>,
    mouse_at: f64, // last mouse movement
    // Following the pedal (advanced mode): what the foot and the hands did in this traversal, in real time. Kept
    // apart from `practice`, which never sees any of it.
    pedal_written: bool, // the song's pedal can be followed (`pedal::present`)
    pedal_on: bool,      // it was followed at the last `configure`
    pub feet: Vec<Foot>,
    pub hits: Vec<Hit>,
    pub pedal_from: f64, // song seconds where the traversal began
    pedal_to: f64,       // the furthest position reached in it
    pedal_run: (Option<Fault>, u32), // the same fault at this many changes in a row: the live hint
    pedal_counted: usize, // verdicts already counted in `pedal_run`; usize::MAX: recount after a cut
    // Following dynamics (advanced mode): the raw velocity of every note hit from the piano keyboard in this traversal,
    // kept and dropped with the pedal's, and the meter's level of the last few presses. `practice` never sees them.
    pub touches: Vec<dynamics::Touched>,
    pub keyed: bool,        // a key of the piano keyboard was pressed in this traversal
    pub level: Option<f32>, // the player's step lately, eased over presses
    level_shown: f32,       // the meter's dot, eased over time towards `level`
}

pub const ROWS_H: f32 = 124.0;
const TIMELINE_H: f32 = 60.0;
const CHORD: f64 = 0.035; // notes this close together are one chord
/// The meter's level moves this share of the way to each new press: it shows the last few, not the last one.
const METER_EASE: f32 = 0.4;

/// "C major, 4/4, ♩ = 100" (as written), or only the beginning where there is no room.
fn subtitle(g: &mut Gfx, s: &Song, reading: bool, room: f32) -> String {
    let t = s.time_sigs[0];
    if reading {
        return format!("{}, {}, {}/{}", tn("player.bars", s.bars.len() as u32 - 1, &[]), song::key_name(s.key_sigs[0]), t.num, t.den);
    }
    let moved = if s.shift == 0 { String::new() } else { format!(", {}", song::octaves(s.shift)) };
    let short = format!("{}, {}/{}", song::key_name(s.key_sigs[0]), t.num, t.den);
    let long = format!("{short}, {}{moved}", song::tempo_text(s, 1.0));
    if g.text_w(&long, 14.0, false) <= room { long } else { short + &moved }
}

impl Session {
    pub fn new(song: Arc<Song>, entry: Option<usize>, progress: Progress) -> Session {
        let player = Player { left: true, right: true, lo: 21, hi: 108 };
        Session {
            entry,
            mode: Mode::Song,
            source: song.clone(),
            view: View::Both,
            wait: false,
            left: true,
            right: true,
            listening: None,
            asking: false,
            remember: false,
            tempo_edit: None,
            mixed: false,
            kept: false,
            speed: 1.0,
            metronome: false,
            all_keys: false,
            fall: 240.0,
            region: None,
            coach: None,
            plan: None,
            setup: false,
            setup_edit: Default::default(),
            practice_at: RectF::default(),
            metronome_was: None,
            fingered: vec![],
            phase: Phase::Ready,
            pos: 0.0,
            count_to: f64::NEG_INFINITY,
            practice: Practice::new(&song, player, false, 1.0),
            progress,
            mastery: vec![],
            take: Take::default(),
            kb: Keyboard::FULL,
            crop: Keyboard::FULL,
            longest: song.notes.iter().map(|n| n.t1 - n.t0).fold(0.0, f64::max),
            names: vec![],
            stuck: false,
            sheet: Default::default(),
            reading: Default::default(),
            origin: None,
            map: NoteMap::new(&song),
            epoch: 0,
            passes: u32::MAX,
            judged: 0,
            ran: false,
            first: vec![],
            poses: [None; 2],
            pressed: [None; 128],
            halted_at: None,
            restart_at: None,
            big: Glide::rest(1.0),
            rows: Glide::rest(1.0),
            over: Glide::rest(0.0),
            hands: Glide::rest(1.0),
            drag: None,
            mouse_at: f64::NEG_INFINITY,
            pedal_written: pedal::present(&song),
            pedal_on: false,
            feet: vec![],
            hits: vec![],
            pedal_from: 0.0,
            pedal_to: 0.0,
            pedal_run: (None, 0),
            pedal_counted: 0,
            touches: vec![],
            keyed: false,
            level: None,
            level_shown: 0.0,
            song,
        }
    }
    pub fn player(&self, settings: &Settings) -> Player {
        let (lo, hi) = settings.attached.range();
        Player { left: self.left, right: self.right, lo, hi }
    }

    /// Plays a take by itself and goes back to where it came from afterwards.
    pub fn replay(app: &mut App, take: Song, speed: f32, origin: Option<Box<Session>>) {
        let mut s = Session::new(Arc::new(take), None, Progress::default());
        (s.mode, s.view, s.left, s.right, s.speed, s.origin) = (Mode::Replay, View::Falling, false, false, speed, origin);
        s.load(app);
        s.start(app, false);
        (app.player, app.screen) = (Some(s), Screen::Player);
    }

    // ------------------------------------------------------------ commands

    /// Gives the song and all switches to the engine; afterwards it stands ready at the start.
    pub fn load(&mut self, app: &mut App) {
        self.send_song(app);
        app.send(Cmd::Speed(self.speed));
        app.send(Cmd::Metronome(self.metronome));
        // sight-reading: no clicking while the person reads the piece through; the count-in sets the pulse
        app.send(Cmd::Standing(self.mode != Mode::Reading));
        self.configure(app);
        self.ready(app, Phase::Ready);
    }
    fn send_song(&mut self, app: &mut App) {
        app.send(Cmd::Load(Arc::new(Seq::compile(&self.song))));
        app.send(Cmd::Loop(self.region.map(|r| self.seconds(r))));
        self.passes = u32::MAX; // the engine starts counting from 0 again
    }
    /// After a change of hands, wait mode, or any setting.
    pub fn configure(&mut self, app: &mut App) {
        let player = self.player(&app.settings);
        // while listening the hands are off for the engine, but the song stays where it is played
        let fit_for = self.listening.map_or(player, |(left, right)| Player { left, right, ..player });
        let shift = if app.settings.fit && self.mode == Mode::Song { song::fit(&self.source, fit_for).shift } else { 0 };
        if shift != self.song.shift {
            self.song = if shift == 0 { self.source.clone() } else { Arc::new(song::transposed(&self.source, shift)) };
            self.map = NoteMap::new(&self.song);
            self.send_song(app);
            app.send(Cmd::Seek(self.pos));
            if self.phase == Phase::Playing {
                self.ready(app, Phase::Paused);
            }
        }
        let used = self.song.notes.iter().any(|n| n.key == player.lo);
        app.send(Cmd::Silent((!used).then_some(player.lo)));
        app.send(Cmd::Player(player));
        app.send(Cmd::Wait(self.wait));
        app.send(Cmd::CountIn(app.settings.count_in));
        app.send(Cmd::Others(app.settings.hear_other));
        app.send(Cmd::OwnPedal(app.settings.follow.pedal()));
        if self.follows_pedal(app) && !self.pedal_on {
            self.pedal_restart(self.pos, app.pedal); // switched on midway: followed from here
        }
        self.pedal_on = self.follows_pedal(app);
        self.practice.configure(&self.song, player, self.wait, self.speed, self.pos);
        let (lo, hi) = self.song.notes.iter().fold((127, 0), |(a, b), n| (n.key.min(a), n.key.max(b)));
        self.crop = if self.all_keys { Keyboard::FULL } else { Keyboard::crop(lo, hi, (player.lo, player.hi)) };
        self.kb = self.crop;
        self.mastery = self.progress.all(player, app.today());
        self.mark_fingers(app);
        let sig = self.song.key_sigs[0];
        self.names = (0..128).map(|k| (text::note(k, sig, true), text::note(k, sig, false))).collect();
        if self.phase != Phase::Playing {
            self.prepare();
        }
    }
    fn seconds(&self, (a, b): (u32, u32)) -> (f64, f64) {
        (self.song.bars[a as usize].t, self.song.bars[b as usize].t)
    }
    /// Start of the loop, or of the song.
    fn start_pos(&self) -> f64 {
        self.region.map_or(0.0, |r| self.seconds(r).0)
    }
    /// Stands still and shows where the hands go.
    pub fn ready(&mut self, app: &mut App, phase: Phase) {
        app.send(Cmd::Pause);
        self.phase = phase;
        if let Some((left, right)) = self.listening.take() {
            (self.left, self.right) = (left, right);
            self.configure(app);
        }
        self.stuck = false;
        self.save(app);
        self.prepare();
        self.big.go(1.0, app.now, 0.4);
        self.hands.go(1.0, app.now, 0.4);
        self.rows.go(1.0, app.now, 0.2);
        self.over = Glide::rest(0.0);
    }
    /// Finds the next notes to play and the hand positions for them.
    fn prepare(&mut self) {
        let notes = &self.song.notes;
        let from = notes.partition_point(|n| n.t0 < self.pos - 0.02);
        let mine = |i: &usize| self.practice.marks[*i] == Mark::Pending;
        let Some(start) = (from..notes.len()).find(mine) else {
            (self.first, self.poses) = (vec![], [None; 2]);
            return;
        };
        self.first = (start..notes.len()).take_while(|&i| notes[i].t0 <= notes[start].t0 + CHORD).filter(mine).map(|i| i as NoteId).collect();
        let key = self.song.key_sigs.iter().rfind(|k| k.tick <= notes[start].tick0).or(self.song.key_sigs.first());
        self.poses = [(self.left, Hand::Left), (self.right, Hand::Right)].map(|(on, hand)| if on { finger::pose(notes, hand, start, *key?) } else { None });
        // Only the fingers of the notes to play next light up: a hand whose next note comes later only rests.
        for (pose, hand) in self.poses.iter_mut().zip([Hand::Left, Hand::Right]).filter_map(|(p, h)| Some((p.as_mut()?, h))) {
            for (plays, key) in pose.plays.iter_mut().zip(pose.keys) {
                *plays &= self.first.iter().any(|&i| notes[i as usize].key == key && notes[i as usize].hand == hand);
            }
        }
    }
    /// `by_keys`: the person holds the first notes down.
    fn start(&mut self, app: &mut App, by_keys: bool) {
        // a tempo still being typed: kept, except in sight-reading, where a new tempo makes a new piece
        if let Some(typed) = self.tempo_edit.take()
            && self.mode != Mode::Reading
            && let Ok(bpm) = typed.parse()
        {
            self.set_bpm(app, bpm);
        }
        if matches!(self.phase, Phase::Ended { .. }) || (self.phase == Phase::Ready && self.pos <= self.start_pos() + 0.05) {
            self.mixed = false; // from the top: a new take
        }
        let count_in = app.settings.count_in && !self.wait && self.mode != Mode::Replay && self.listening.is_none();
        if matches!(self.phase, Phase::Ended { .. }) {
            self.seek(app, self.start_pos());
        }
        app.send(Cmd::CountIn(app.settings.count_in));
        app.send(Cmd::Play { from: (self.phase != Phase::Paused).then_some(self.pos), count_in });
        if self.phase != Phase::Paused {
            self.pedal_restart(self.pos, app.pedal);
        }
        if self.follows_pedal(app) && !app.pedal_seen && !app.pedal_asked {
            app.pedal_asked = true; // once per run: the keyboard cannot say that a pedal is plugged in
            app.say(t("pedal.press_once"), 4.0);
        }
        self.phase = Phase::Playing;
        (self.setup, self.setup_edit) = (false, Default::default()); // playing: the practice panel makes way
        self.take.foot(self.pos, app.pedal); // the foot may have moved while the song stood
        (self.ran, self.halted_at, self.stuck) = (false, None, false);
        self.judged = self.song.bar_at(self.pos);
        if by_keys && !count_in {
            for i in std::mem::take(&mut self.first) {
                let n = self.song.notes[i as usize];
                self.practice.key_down(&self.song, n.key, n.t0, false);
                self.take.push(TakeEv { t: n.t0, key: n.key, vel: n.vel, on: true });
                self.pressed[n.key as usize] = Some(Press::Right(n.hand));
            }
        }
        self.big.go(0.0, app.now, 0.4);
        self.hands.go(0.0, app.now, 0.4);
        self.rows.go(0.0, app.now, 0.2);
        self.mouse_at = f64::NEG_INFINITY;
    }
    pub fn toggle(&mut self, app: &mut App) {
        if self.phase == Phase::Playing { self.ready(app, Phase::Paused) } else { self.start(app, false) }
    }
    /// The answer to "wait for you or keep going?" when the song opened.
    pub fn answer(&mut self, app: &mut App, wait: bool) {
        self.asking = false;
        if self.remember {
            app.settings.on_open = if wait { OnOpen::Wait } else { OnOpen::Keep };
            app.settings_changed();
        }
        self.set_wait(app, wait);
    }
    pub fn seek(&mut self, app: &mut App, t: f64) {
        app.send(Cmd::Seek(t));
        self.pos = t;
        self.practice.rewind(&self.song, t);
        self.pedal_cut(t, app.pedal, app.now);
        self.judged = self.song.bar_at(t);
        if self.phase != Phase::Playing {
            self.phase = if t <= self.start_pos() { Phase::Ready } else { Phase::Paused };
            self.prepare();
        }
    }
    /// Back to the start of the loop or song. Keeps going in a loop, stands ready otherwise.
    pub fn restart(&mut self, app: &mut App) {
        let again = self.region.is_some() && self.phase == Phase::Playing;
        if again {
            app.send(Cmd::Pause);
        } else {
            self.ready(app, Phase::Ready);
        }
        self.seek(app, self.start_pos());
        if again {
            app.send(Cmd::Play { from: Some(self.pos), count_in: app.settings.count_in && !self.wait });
        }
    }
    /// 1.0 = as written.
    pub fn set_speed(&mut self, app: &mut App, speed: f32) {
        self.speed = speed.clamp(0.25, 1.5);
        let bpm = self.bpm();
        if let Some(c) = &mut self.coach {
            c.bpm = bpm;
        }
        app.send(Cmd::Speed(self.speed));
        self.practice.configure(&self.song, self.player(&app.settings), self.wait, self.speed, self.pos);
    }
    /// Plays the whole song from here, every part sounding, nothing judged; again: stops. Stopping gives back the hands.
    pub fn listen(&mut self, app: &mut App) {
        if self.listening.is_some() {
            self.ready(app, Phase::Paused);
            return;
        }
        self.listening = Some((self.left, self.right));
        (self.left, self.right) = (false, false);
        self.configure(app);
        self.start(app, false);
    }
    /// The tempo played, in quarter notes per minute: as written times the speed, a whole number.
    pub fn bpm(&self) -> u32 {
        (song::base_bpm(&self.song) * self.speed as f64).round() as u32
    }
    /// The tempi the speed allows: a quarter to one and a half times as written.
    pub fn bpm_range(&self) -> (u32, u32) {
        let base = song::base_bpm(&self.song);
        ((base * 0.25).ceil().max(1.0) as u32, (base * 1.5).floor() as u32)
    }
    pub fn set_bpm(&mut self, app: &mut App, bpm: u32) {
        let (lo, hi) = self.bpm_range();
        self.set_speed(app, (bpm.clamp(lo, hi.max(lo)) as f64 / song::base_bpm(&self.song)) as f32);
    }
    pub fn set_hands(&mut self, app: &mut App, left: bool, right: bool) {
        if self.listening.take().is_some() {
            self.ready(app, Phase::Paused);
        }
        (self.left, self.right) = (left, right);
        self.configure(app);
    }
    pub fn set_wait(&mut self, app: &mut App, wait: bool) {
        self.mixed |= wait != self.wait && (matches!(self.phase, Phase::Playing | Phase::Paused) || self.pos > self.start_pos() + 0.05);
        self.wait = wait;
        self.configure(app);
    }
    /// Loop over bars a..b, or not at all.
    pub fn set_region(&mut self, app: &mut App, region: Option<(u32, u32)>) {
        self.region = region;
        app.send(Cmd::Loop(region.map(|r| self.seconds(r))));
        if let Some((a, b)) = region.map(|r| self.seconds(r))
            && !(a..b).contains(&self.pos)
        {
            self.seek(app, a);
        }
    }
    /// "Practise my mistakes" (F7) on, or practice off.
    pub fn toggle_coach(&mut self, app: &mut App) {
        if self.coach.is_some() {
            self.stop_practice(app);
        } else {
            self.practise_mistakes(app);
        }
    }
    /// The song's tempo as written.
    fn written(&self) -> f64 {
        song::base_bpm(&self.song)
    }
    /// The tempo practice works up to unless told otherwise: the one played now, at least 60 % of the written one.
    fn goal(&self) -> u32 {
        self.bpm().max((0.6 * self.written()).round() as u32)
    }
    /// A plan for bars a..b known to `level` so far (this take's share of right notes): from the tempo that level
    /// calls for up to `goal`, with the clean plays set up last time.
    pub fn plan_for(&self, (a, b): (u32, u32), level: f32) -> Plan {
        let goal = self.goal();
        let need = self.plan.or(self.progress.plan).map_or(NEED, |p| p.need);
        Plan { from: a, to: b, start: coach::start_bpm(level.min(0.49), self.written()).min(goal), goal, need, mistakes: false }
    }
    /// Starts practising `plan`: its bars loop from its starting tempo up to its goal, and the metronome clicks (given
    /// back as it was when practice ends; switched off meanwhile, it stays off). Remembered for this song.
    pub fn practise(&mut self, app: &mut App, plan: Plan) {
        let (c, step) = Coach::new(plan, self.song.bars.len() - 1, self.written());
        if self.metronome_was.is_none() {
            self.metronome_was = Some(self.metronome);
            self.set_metronome(app, true);
        }
        self.coach = Some(c);
        self.region = None;
        self.follow(app, step);
        self.remember();
    }
    /// The bars with mistakes, passage after passage, up to the tempo played now. Says so when there are none.
    pub fn practise_mistakes(&mut self, app: &mut App) {
        match self.mistakes_plan() {
            Some(plan) => self.practise(app, plan),
            None => app.say(t("player.nothing_weak"), 3.0),
        }
    }
    /// What "my mistakes" fills the practice panel with: the weakest bars, the goal and clean plays as they are set.
    fn mistakes_plan(&self) -> Option<Plan> {
        let now = self.plan.unwrap_or_else(|| self.draft());
        Plan::mistakes(&self.mastery, now.goal, now.need, self.written())
    }
    /// Practice ends: no loop, the metronome as it was before it began.
    pub fn stop_practice(&mut self, app: &mut App) {
        self.coach = None;
        if let Some(was) = self.metronome_was.take() {
            self.set_metronome(app, was);
        }
        self.set_region(app, None);
    }
    pub fn set_metronome(&mut self, app: &mut App, on: bool) {
        self.metronome = on;
        app.send(Cmd::Metronome(on));
    }
    /// What the practice panel shows: the practice going on, else the last one set up in this session, else the one
    /// remembered for this song, else four bars from here; at the loop's bars when one is drawn.
    pub fn draft(&self) -> Plan {
        let last = self.song.bars.len() as u32 - 1;
        if let Some(p) = self.coach.as_ref().map(|c| c.plan).or(self.plan) {
            return p;
        }
        let mut p = self.progress.plan.unwrap_or_else(|| {
            let a = (self.song.bar_at(self.pos.max(0.0)) as u32).min(last - 1);
            let b = (a + 4).min(last);
            let level = self.mastery.get(a as usize..b as usize).map_or(0.3, |m| m.iter().map(|m| m.level()).sum::<f32>() / m.len().max(1) as f32);
            let goal = self.goal();
            Plan { from: a, to: b, start: coach::start_bpm(level, self.written()).min(goal), goal, need: NEED, mistakes: false }
        });
        if let Some((a, b)) = self.region {
            (p.from, p.to) = (a, b);
        }
        p.tidy(last)
    }
    /// The practice panel changed the plan. While practising it applies at once: other bars or another starting tempo
    /// begin again from there; another goal or number of clean plays carries on where it is. Not practising, a loop
    /// drawn moves to the bars.
    pub fn edit_plan(&mut self, app: &mut App, plan: Plan) {
        let plan = plan.tidy(self.song.bars.len() as u32 - 1);
        self.plan = Some(plan);
        let Some(c) = &mut self.coach else {
            if self.region.is_some_and(|r| r != (plan.from, plan.to)) {
                self.set_region(app, Some((plan.from, plan.to))); // a loop drawn: it follows the bars
            }
            return;
        };
        let same = |p: &Plan| (p.from, p.to, p.start, p.mistakes);
        let step = if same(&c.plan) == same(&plan) { c.retune(plan.goal, plan.need) } else { return self.practise(app, plan) };
        self.follow(app, step);
        self.remember();
    }
    /// The practice going on is the one set up for this song next time.
    fn remember(&mut self) {
        let Some(c) = &self.coach else { return };
        self.plan = Some(c.plan);
        let keep = Some(Plan { mistakes: false, ..c.plan });
        if self.progress.plan != keep {
            (self.progress.plan, self.progress.dirty) = (keep, true);
        }
    }
    fn follow(&mut self, app: &mut App, step: Step) {
        match step {
            Step::Stay => {}
            Step::Set { from, to, bpm, up } => {
                self.set_bpm(app, bpm);
                if up {
                    app.say(tf("player.clean_now", &[("tempo", &tf("tempo.bpm", &[("bpm", &bpm)]))]), 2.0);
                }
                if self.region != Some((from, to)) {
                    app.send(Cmd::Pause);
                    self.region = None; // always begins at the first bar of the new passage
                    self.pos = f64::NEG_INFINITY;
                    self.set_region(app, Some((from, to)));
                    if self.phase == Phase::Playing {
                        app.send(Cmd::Play { from: Some(self.pos), count_in: app.settings.count_in && !self.wait });
                    }
                }
                self.remember();
            }
            Step::Done => {
                // the person's own bars: done at the goal; "my mistakes": none left
                let said = match &self.coach {
                    Some(c) if !c.plan.mistakes => {
                        let tempo = tf("tempo.bpm", &[("bpm", &c.bpm)]);
                        let (a, b) = (c.plan.from, c.plan.to);
                        if b - a == 1 { tf("practice.done_bar", &[("bar", &b), ("tempo", &tempo)]) } else { tf("practice.done_bars", &[("from", &(a + 1)), ("to", &b), ("tempo", &tempo)]) }
                    }
                    _ => t("player.weak_done").into(),
                };
                self.stop_practice(app);
                app.say(&said, 4.0);
            }
        }
    }
    /// Which notes show their finger number for a mistake in their bar: those of the hands played, while the setting
    /// is on (`Progress::unsure`).
    fn mark_fingers(&mut self, app: &App) {
        let player = self.player(&app.settings);
        let on = app.settings.finger_mistakes && self.mode == Mode::Song;
        let (song, progress) = (&self.song, &self.progress);
        self.fingered = song.notes.iter().map(|n| on && player.plays(n.hand, n.key) && progress.unsure(song.bar_at(n.t0), n.hand)).collect();
    }
    fn save(&mut self, app: &mut App) {
        if app.engine.is_some() && self.mode == Mode::Song {
            let _ = self.progress.save(&app.dir); // a full disk must not stop the music
        }
        if let Some(i) = self.entry {
            app.progress[i] = self.progress.clone();
        }
    }
    /// Before another screen takes over.
    pub fn leave(&mut self, app: &mut App) {
        app.send(Cmd::Unload);
        self.save(app);
    }

    // ------------------------------------------------------------ every frame

    /// The position on screen moves by equal steps and only leans towards the audio clock, so no jitter reaches the eye.
    fn track(&mut self, app: &App) {
        let s = &app.snap;
        let rate = s.rate as f64;
        // a frame is seen about one and a half frames after it is drawn
        let target = if rate == 0.0 { s.pos } else { s.pos + (app.now + 1.5 * app.dt - s.at as f64 * 1e-7) * rate };
        if s.epoch != self.epoch || (target - self.pos).abs() > 0.05 {
            self.pos = target;
        } else {
            self.pos += app.dt * rate;
            self.pos += (target - self.pos) * 0.1;
        }
        self.pos = self.pos.min(s.limit);
        self.count_to = s.count_to;
    }
    pub fn update(&mut self, app: &mut App) {
        let live = std::mem::take(&mut app.live);
        let jumped = app.snap.epoch != self.epoch;
        // Presses made before a jump (loop, restart) belong to the traversal that it ends.
        let (old, new): (Vec<LiveEv>, Vec<LiveEv>) = live.iter().partition(|e| jumped && e.pos > app.snap.pos + 0.3);
        let (old_feet, new_feet): (Vec<FootEv>, Vec<FootEv>) = app.foot.iter().partition(|e| jumped && e.pos > app.snap.pos + 0.3);
        self.feet(app, &old_feet);
        self.keys(app, &old);
        if app.engine.is_some() {
            self.track(app);
            if jumped {
                self.jumped(app);
            }
        }
        self.feet(app, &new_feet);
        self.keys(app, &new);
        app.live = live;
        if self.phase == Phase::Playing {
            self.play(app);
        }
        if let Some(t) = self.restart_at {
            app.wake_at(t);
            if app.now >= t {
                self.restart_at = None;
                app.send(Cmd::Pause);
                self.seek(app, self.start_pos());
                self.start(app, false);
            }
        }
        if ![self.big, self.rows, self.over, self.hands].iter().all(|g| g.done(app.now)) {
            app.animate();
        }
        // the meter's dot glides to the level of the last presses
        if let Some(l) = self.level {
            let d = l - self.level_shown;
            self.level_shown += d * (app.dt as f32 * 10.0).min(1.0);
            if d.abs() > 0.01 && self.follows_dynamics(app) {
                app.animate();
            } else {
                self.level_shown = l;
            }
        }
    }
    /// The engine's position jumped: seek, count-in, or the end of a loop pass.
    fn jumped(&mut self, app: &mut App) {
        let wrapped = app.snap.passes > self.passes;
        (self.epoch, self.passes) = (app.snap.epoch, app.snap.passes);
        let mut step = Step::Stay;
        if wrapped && let Some(r) = self.region {
            let (a, b) = self.seconds(r);
            let pass = self.practice.close_pass(&self.song, a, b);
            while self.judged < r.1 as usize {
                self.record(app);
            }
            if let Some(c) = &mut self.coach {
                step = c.pass(pass, &self.mastery);
            }
        }
        let from = app.snap.pos.max(app.snap.count_to);
        self.practice.rewind(&self.song, from);
        self.take.cut(from, app.pedal); // the take is the last traversal, like the marks
        if wrapped && self.region.is_some() {
            self.pedal_restart(from, app.pedal); // each loop pass is followed by itself
        } else {
            self.pedal_cut(from, app.pedal, app.now);
        }
        self.judged = self.song.bar_at(from);
        self.follow(app, step);
        if self.phase != Phase::Playing {
            self.prepare();
        }
    }
    /// The pedal goes into the take like the keys, and is kept for following it, also while the song stands.
    fn feet(&mut self, app: &App, events: &[FootEv]) {
        for e in events.iter().filter(|e| self.phase == Phase::Playing && e.pos >= 0.0) {
            self.take.foot(e.pos, e.down);
        }
        if self.follows_pedal(app) {
            self.feet.extend(events.iter().map(|e| Foot { down: e.down, pos: e.pos, t: e.t as f64 * 1e-7, halted: e.halted }));
        }
    }
    /// Whether the pedal is followed now: chosen, written in a way that can be followed, and a hand being played.
    pub fn follows_pedal(&self, app: &App) -> bool {
        self.follows_pedal_with(app.settings.follow)
    }
    pub fn follows_pedal_with(&self, follow: crate::progress::Follow) -> bool {
        follow.pedal() && self.pedal_written && self.mode == Mode::Song && (self.left || self.right) && self.listening.is_none()
    }
    /// Whether dynamics are followed now: chosen, written (or read off the file), and a hand being played.
    pub fn follows_dynamics(&self, app: &App) -> bool {
        self.follows_dynamics_with(app.settings.follow)
    }
    pub fn follows_dynamics_with(&self, follow: crate::progress::Follow) -> bool {
        follow.dynamics() && !self.song.dynamics.is_empty() && self.mode == Mode::Song && (self.left || self.right) && self.listening.is_none()
    }
    /// The dynamics followed over this traversal, in the player's range.
    pub fn dynamics_judge(&self, range: dynamics::Range) -> dynamics::Judgement {
        dynamics::judge(&self.song, &self.touches, range)
    }
    /// Puts the meter's dot at `step` at once (pictures).
    pub fn set_level(&mut self, step: f32) {
        (self.level, self.level_shown) = (Some(step), step);
    }
    /// For the meter: the step written at the position on screen, and the player's lately.
    pub fn levels_now(&self) -> (Option<f32>, Option<f32>) {
        let written = dynamics::target(&self.song, self.song.sec_to_tick(self.pos.max(0.0)).max(0.0) as u32);
        (written, self.level.map(|_| self.level_shown))
    }
    /// A new traversal begins at `from`: the foot as it is now, `down`, is its first state.
    fn pedal_restart(&mut self, from: f64, down: bool) {
        (self.feet, self.hits, self.touches, self.keyed) = (vec![], vec![], vec![], false);
        (self.pedal_from, self.pedal_to, self.pedal_counted) = (from, from, 0); // the run goes on over loop passes
        if down {
            self.feet.push(Foot { down, pos: from, t: f64::NEG_INFINITY, halted: false });
        }
    }
    /// The traversal goes on from `from`: what was done there and after is forgotten, as in the take. A jump forward,
    /// over bars that were not played, begins a new one.
    fn pedal_cut(&mut self, from: f64, down: bool, now: f64) {
        if from >= self.pedal_to || from < self.pedal_from {
            return self.pedal_restart(from, down);
        }
        self.feet.retain(|f| f.pos < from);
        let song = &self.song;
        self.hits.retain(|h| song.notes[h.note as usize].t0 < from);
        self.touches.retain(|h| song.notes[h.note as usize].t0 < from);
        // the foot as it is now, between what was kept and what comes (a jump takes place within the last frame)
        if self.feet.last().is_some_and(|f| f.down) != down {
            let t = (now - 0.1).max(self.feet.last().map_or(f64::NEG_INFINITY, |f| f.t + pedal::FOOT_BOUNCE));
            self.feet.push(Foot { down, pos: from, t, halted: false });
        }
        (self.pedal_to, self.pedal_counted) = (from, usize::MAX);
    }
    /// The foot followed over this traversal up to the song position `to`; `settle` as in `pedal::judge`.
    pub fn pedal_judge(&self, to: f64, settle: f64) -> pedal::Judgement {
        let to = to.min(self.pedal_to.max(self.pos)); // never past what was played
        let to = self.region.map_or(to, |r| to.min(self.seconds(r).1));
        pedal::judge(&self.song, (self.pedal_from, to), &self.feet, &self.hits, self.speed as f64, settle)
    }
    fn keys(&mut self, app: &mut App, events: &[LiveEv]) {
        let lowest = app.settings.attached.range().0;
        let restarts = !self.song.notes.iter().any(|n| n.key == lowest);
        for e in events {
            if e.key == lowest && restarts {
                self.restart_at = e.on.then_some(app.now + 1.0);
                continue;
            }
            let playing = self.phase == Phase::Playing;
            if playing && e.pos >= 0.0 {
                self.take.push(TakeEv { t: e.pos, key: e.key, vel: e.vel, on: e.on });
            }
            if !e.on && let Some(h) = self.hits.iter_mut().rev().find(|h| h.up.is_infinite() && self.song.notes[h.note as usize].key == e.key) {
                h.up = e.t as f64 * 1e-7;
            }
            if !e.on {
                self.pressed[e.key as usize] = None;
                continue;
            }
            if self.follows_dynamics(app) && e.piano && e.raw > 0 {
                self.keyed |= playing;
                let step = app.range().step(e.raw);
                if self.level.is_none() {
                    self.level_shown = step;
                }
                self.level = Some(self.level.map_or(step, |l| l + (step - l) * METER_EASE));
            }
            let early = self.count_to - WINDOW_MS / 1000.0 * self.speed as f64; // during a count-in nothing is wrong
            let following = self.follows_pedal(app);
            let dynamics = self.follows_dynamics(app) && e.piano && e.raw > 0; // the computer keyboard has no strength
            self.pressed[e.key as usize] = Some(if !playing || e.pos < early || !(self.left || self.right) {
                Press::Neutral
            } else {
                let wrong = self.practice.wrong.len();
                match self.practice.key_down(&self.song, e.key, e.pos, e.halted) {
                    Some(n) => {
                        if following {
                            self.hits.push(Hit { note: n, t: e.t as f64 * 1e-7, up: f64::INFINITY });
                        }
                        if dynamics {
                            self.touches.push(dynamics::Touched { note: n, raw: e.raw });
                        }
                        Press::Right(self.song.notes[n as usize].hand)
                    }
                    None if self.practice.wrong.len() > wrong => Press::Wrong,
                    None => Press::Neutral, // a little early or struck again: no mistake
                }
            });
        }
        // After all events: `held` is already the state after the last one, and no key of the chord may count twice.
        if !self.asking && matches!(self.phase, Phase::Ready | Phase::Paused) && events.iter().any(|e| e.on) && starts(&self.song, &self.first, app.held) {
            self.start(app, true);
        }
    }
    fn play(&mut self, app: &mut App) {
        let snap = app.snap;
        self.ran |= snap.flags & PLAYING != 0;
        if snap.flags & HALTED != 0 {
            let since = *self.halted_at.get_or_insert(app.now);
            self.practice.waited(&self.song, self.pos, app.dt);
            if !self.stuck && app.now >= since + 2.0 {
                self.stuck = true;
                self.prepare();
                self.hands.go(1.0, app.now, 0.3);
            }
            if !self.stuck {
                app.wake_at(since + 2.0);
            }
        } else {
            if app.engine.is_some() {
                app.animate();
            }
            self.halted_at = None;
            if self.stuck {
                self.stuck = false;
                self.hands.go(0.0, app.now, 0.2);
            }
        }
        self.practice.advance(&self.song, self.pos);
        self.follow_pedal(app);
        let judged_to = self.pos - WINDOW_MS / 1000.0 * self.speed as f64;
        while self.judged + 1 < self.song.bars.len() && self.song.bars[self.judged + 1].t < judged_to {
            self.record(app);
        }
        if app.kbd_seen && !app.kbd && (self.left || self.right) {
            self.ready(app, Phase::Lost);
        } else if self.ran && snap.flags & ENDED != 0 {
            self.practice.advance(&self.song, f64::INFINITY);
            while self.judged + 1 < self.song.bars.len() {
                self.record(app);
            }
            let sum = self.practice.summary();
            // Kept as a result only when it says something about the whole song: every note played or missed
            // (not taken over in the middle, after Listen or a jump), with one setting of "Wait for me", and a key
            // pressed at all (a take without one is not a 0 % among the last takes).
            self.kept = (self.left || self.right) && sum.hit + sum.wrong > 0 && self.practice.whole(&self.song) && !self.mixed;
            if self.kept {
                self.progress.finished(sum.accuracy, self.speed, self.player(&app.settings), app.today(), self.wait);
            }
            self.save(app);
            (self.phase, self.stuck) = (Phase::Ended { since: app.now }, false);
        }
    }
    /// Keeps count of the same pedal fault at changes in a row, for the live hint.
    fn follow_pedal(&mut self, app: &App) {
        self.pedal_to = self.pedal_to.max(self.pos);
        if !self.follows_pedal(app) || !app.pedal_seen {
            return;
        }
        let j = self.pedal_judge(self.pos, pedal::SETTLE);
        if self.pedal_counted > j.verdicts.len() {
            self.pedal_counted = j.verdicts.len(); // after a cut: only what comes from now on
        }
        for v in j.verdicts[self.pedal_counted..].iter().filter(|v| v.change) {
            self.pedal_run = match self.pedal_run {
                (f, n) if f == v.fault && f.is_some() => (f, n + 1),
                _ => (v.fault, 1),
            };
        }
        self.pedal_counted = j.verdicts.len();
    }
    /// The quiet line after the same pedal fault at three changes in a row.
    fn pedal_hint(&self, app: &App) -> Option<&'static str> {
        let (Some(fault), n) = self.pedal_run else { return None };
        if n < pedal::HINT_AFTER || !self.follows_pedal(app) {
            return None;
        }
        Some(t(match fault {
            Fault::Late => "pedal.hint_late",
            Fault::Early => "pedal.hint_early",
            Fault::Held => "pedal.hint_held",
            Fault::DownLate => "pedal.hint_down_late",
            Fault::NotLifted | Fault::Up => return None,
        }))
    }
    /// Puts what happened in bar `judged` into the long-term record and moves on.
    fn record(&mut self, app: &App) {
        let tally = self.practice.tally(self.judged);
        for (hand, on) in [(Hand::Left, self.left), (Hand::Right, self.right)] {
            let t = tally[hand as usize];
            if on && self.mode == Mode::Song && t.hit + t.missed + t.wrong > 0 {
                let per_hit = 1.0 / t.hit.max(1) as f32;
                let hesitation = t.halted / (t.hit + t.missed).max(1) as f32;
                let pass = Pass { hit: t.hit, missed: t.missed, wrong: t.wrong, mean_abs_ms: t.sum_abs_ms * per_hit, hes: hesitation };
                self.progress.record(self.judged, hand, pass, t.sum_ms * per_hit, hesitation, self.speed, self.wait, app.today());
            }
        }
        self.judged += 1;
        self.mastery = self.progress.all(self.player(&app.settings), app.today());
        self.mark_fingers(app);
    }
    /// Notes at the current position that are still to be played.
    pub fn wanted_ids(&self) -> Vec<NoteId> {
        let notes = &self.song.notes;
        let i = notes.partition_point(|n| n.t0 < self.pos - 0.001);
        (i..notes.len()).take_while(|&i| notes[i].t0 <= self.pos + CHORD).filter(|&i| self.practice.marks[i] == Mark::Pending).map(|i| i as NoteId).collect()
    }
    /// Notes the song is waiting for.
    fn wanted(&self, app: &App) -> impl Iterator<Item = &Note> {
        let waiting = self.phase == Phase::Playing && app.snap.flags & HALTED != 0;
        let ids = if waiting { self.wanted_ids() } else { vec![] };
        ids.into_iter().map(|i| &self.song.notes[i as usize])
    }

    // ------------------------------------------------------------ what to show

    /// How far header and transport are down, in DIPs. While playing they slide over the content as long as the mouse moves.
    pub fn rows_shown(&mut self, app: &mut App, input: &Input, area: RectF) -> f32 {
        if self.phase == Phase::Playing {
            if input.moved {
                self.mouse_at = app.now;
            }
            let busy = app.panel || self.setup || self.drag.is_some() || (self.over.to > 0.0 && area.contains(input.mouse));
            let show = busy || app.now < self.mouse_at + 2.0;
            self.over.go(show as u8 as f32, app.now, 0.2);
            if !self.over.done(app.now) {
                app.animate();
            } else if show && !busy {
                app.wake_at(self.mouse_at + 2.0);
            }
        }
        ROWS_H * self.rows.at(app.now).max(self.over.at(app.now))
    }

    pub fn looks(&self, app: &App) -> Looks {
        let mut looks = [KeyLook::default(); 128];
        let still = self.standing();
        if !still && self.pos >= self.count_to {
            // The person's notes tint their key from their written time until pressed. A note missed lets its tint
            // fade out over 150 ms and keeps a red outline for a moment.
            let speed = self.speed as f64;
            let (w, fade, outline) = (self.practice.window(), 0.15 * speed, 0.6 * speed);
            let (a, b) = keys::visible(&self.song.notes, self.pos - w - outline, self.pos, self.longest);
            for (n, m) in self.song.notes[a..b].iter().zip(&self.practice.marks[a..b]) {
                let look = &mut looks[n.key as usize];
                let since = self.pos - n.t0 - w; // since it was missed
                match m {
                    Mark::Pending if (0.0..=w).contains(&(self.pos - n.t0)) => *look = KeyLook::tint(n.key, n.hand, 1.0),
                    Mark::Missed if (0.0..outline).contains(&since) => {
                        let k = (1.0 - since / fade).max(0.0) as f32;
                        *look = KeyLook { ring: WRONG, ..if k > 0.0 { KeyLook::tint(n.key, n.hand, k) } else { *look } };
                    }
                    _ => {}
                }
            }
            for (n, m) in self.song.notes[a..b].iter().zip(&self.practice.marks[a..b]) {
                // dark for a moment at the end, so that a repeated note flashes
                if *m == Mark::Auto && self.pos >= n.t0 && self.pos < n.t1 - 0.04 {
                    looks[n.key as usize] = KeyLook::lit(n.key, n.hand);
                }
            }
        }
        // a resting finger with no sensible key marks nothing (0 is no key)
        let posed = |h: Hand| self.poses[h as usize].filter(|_| still || self.stuck).map_or([0; 5], |p| std::array::from_fn(|i| if p.marked[i] { p.keys[i] } else { 0 }));
        for hand in [Hand::Left, Hand::Right] {
            for k in posed(hand) {
                looks[k as usize] = KeyLook { fill: if still { hand_pale(hand) } else { looks[k as usize].fill }, quiet: true, ..Default::default() };
            }
        }
        for n in self.wanted(app) {
            looks[n.key as usize].ring = hand_color(n.hand);
        }
        for (k, p) in (0u8..).zip(&self.pressed) {
            let look = match p {
                None => continue,
                Some(Press::Right(h)) => KeyLook::lit(k, *h),
                Some(Press::Wrong) => KeyLook::wrong(),
                Some(Press::Neutral) => match [Hand::Left, Hand::Right].into_iter().find(|&h| still && posed(h).contains(&k)) {
                    Some(h) => KeyLook::lit(k, h),
                    None => KeyLook { fill: if keys::is_black(k) { MUTED } else { SECONDARY }, ..Default::default() },
                },
            };
            looks[k as usize] = KeyLook { quiet: looks[k as usize].quiet, ..look };
        }
        looks
    }
    fn status(&self, app: &App) -> Status {
        let names: Vec<&str> = self.wanted(app).map(|n| self.names[n.key as usize].0.as_str()).collect();
        let bright = |text: String| Status { text, bright: true, clean: None };
        if let Some(m) = app.message() {
            bright(m.into())
        } else if !names.is_empty() {
            bright(tf("player.waiting", &[("notes", &text::list(&names))]))
        } else if let Some(c) = &self.coach {
            Status { clean: Some((c.clean, c.plan.need)), ..bright(c.status()) }
        } else if self.phase == Phase::Playing && self.listening.is_some() {
            let bar = (self.song.bar_at(self.pos) + 1, self.song.bars.len() - 1);
            Status { text: tf("player.listening", &[("bar", &bar.0), ("bars", &bar.1)]), ..Default::default() }
        } else if self.phase == Phase::Playing {
            // the notes first, as in a lesson; the pedal when they are fine
            let text = match (self.practice.lean_ms().filter(|l| l.abs() > 50.0), self.pedal_hint(app)) {
                (Some(l), _) => tf(if l < 0.0 { "player.early" } else { "player.late" }, &[("ms", &((l.abs() / 10.0).round() * 10.0))]),
                (None, Some(hint)) => hint.into(),
                (None, None) => tf("player.bar_of", &[("bar", &(self.song.bar_at(self.pos.max(self.count_to)) + 1)), ("bars", &(self.song.bars.len() - 1))]),
            };
            Status { text, ..Default::default() }
        } else if self.view == View::Score && matches!(self.phase, Phase::Ready | Phase::Paused) {
            bright(start_words(self).into())
        } else {
            Status::default()
        }
    }
    /// Standing at a place, showing where the hands go. After the last note the playing picture stays until the review.
    fn standing(&self) -> bool {
        matches!(self.phase, Phase::Ready | Phase::Paused | Phase::Lost)
    }
    /// In a window `w` wide whose piano is `piano_h` high, more octaves than the song needs, so that no white key is
    /// wider than 1 / 2.4 of its height: wider keys look squat, nothing like a piano's.
    pub fn fit_keys(&mut self, w: f32, piano_h: f32, (alo, ahi): (u8, u8)) {
        let need = (w * 2.4 / piano_h).ceil() as u32;
        let mut kb = self.crop;
        while kb.whites() < need {
            let (below, above) = (kb.lo.saturating_sub(alo), ahi.saturating_sub(kb.hi));
            if below.max(above) < 12 {
                break; // all whole octaves of the attached keys are shown
            }
            if below >= above { kb.lo -= 12 } else { kb.hi += 12 }
        }
        self.kb = kb;
    }
    /// The beat to show during a count-in: 1, 2, 3, 4.
    pub fn count(&self) -> Option<u32> {
        if self.phase != Phase::Playing || self.pos >= self.count_to {
            return None;
        }
        let bar = self.song.bar_at(self.count_to + 1e-6);
        let (b, next) = (self.song.bars[bar], self.song.bars[bar + 1].t);
        let beats = if b.den == 8 && b.num.is_multiple_of(3) { b.num / 3 } else { b.num } as f64;
        Some((beats - ((self.count_to - self.pos) / ((next - b.t) / beats)).floor()).clamp(1.0, beats) as u32)
    }
}
/// All the first notes are down together; other keys do not matter.
fn starts(song: &Song, first: &[NoteId], held: u128) -> bool {
    !first.is_empty() && first.iter().all(|&i| held >> song.notes[i as usize].key & 1 == 1)
}

/// The status slot: what is worth knowing right now.
#[derive(Default)]
struct Status {
    text: String,
    bright: bool,            // needs attention; otherwise background information
    clean: Option<(u8, u8)>, // practising: clean plays so far, and how many move it on
}
impl Status {
    fn width(&self, g: &mut Gfx) -> f32 {
        let pips = self.clean.map_or(0.0, |(_, need)| 22.0 + need as f32 * 19.0 - 5.0 + g.text_w(&clean_words(need.min(2), need), 18.0, false));
        g.text_w(&self.text, 18.0, false) + pips
    }
    fn draw(&self, ui: &mut Ui, right: f32, cy: f32) {
        let mut x = right - self.width(ui.g);
        let line = |x: f32| RectF { l: x, t: cy - 20.0, r: x + 900.0, b: cy + 20.0 };
        ui.g.text(&self.text, 18.0, false, Align::Left, line(x), if self.bright { TEXT } else { MUTED });
        if let Some((n, need)) = self.clean {
            x += ui.g.text_w(&self.text, 18.0, false) + 12.0;
            x += ui.pips(x, cy, n, need) + 10.0;
            ui.g.text(&clean_words(n, need), 18.0, false, Align::Left, line(x), TEXT);
        }
    }
}

/// "2 of 3 clean"
fn clean_words(n: u8, need: u8) -> String {
    tf("coach.clean", &[("n", &n), ("need", &need)])
}

// ---------------------------------------------------------------- the screen

pub fn frame(app: &mut App, ui: &mut Ui) {
    let Some(mut s) = app.player.take() else {
        app.screen = Screen::Library;
        return;
    };
    s.update(app);
    shortcuts(app, &mut s, ui.input);
    draw(app, &mut s, ui);
    match s.phase {
        Phase::Lost if app.kbd => s.ready(app, Phase::Paused),
        Phase::Ended { since } if app.now < since + 0.5 => app.wake_at(since + 0.5),
        Phase::Ended { .. } if s.mode == Mode::Song && (s.left || s.right) => app.screen = Screen::Review,
        Phase::Ended { .. } => s.restart(app),
        _ => {}
    }
    let origin = s.origin.take_if(|_| app.screen != Screen::Player);
    app.player = Some(origin.map_or(s, |o| *o));
}

/// Back to the list of songs, or to where a replayed take came from.
pub fn back(app: &mut App, s: &mut Session) {
    s.leave(app);
    app.screen = match (s.mode, &s.origin) {
        (Mode::Replay, Some(_)) => Screen::Review,
        (Mode::Replay, None) => Screen::Free,
        _ => {
            app.title = Some("Generic Piano Learning".into());
            Screen::Library
        }
    };
}

fn shortcuts(app: &mut App, s: &mut Session, input: &Input) {
    if s.asking {
        if input.key(VK_ESCAPE) {
            s.asking = false; // as it is: keep going, nothing remembered
        }
        return;
    }
    if s.tempo_edit.is_some() || s.setup_edit.iter().any(Option::is_some) {
        return; // the keys are typing a number
    }
    for k in input.keys.iter().filter(|k| k.down) {
        let bar = s.song.bar_at(s.pos + 0.001);
        match k.vk {
            VK_SPACE => s.toggle(app),
            VK_HOME => s.restart(app),
            VK_L if s.mode == Mode::Song => s.listen(app),
            VK_LEFT => s.seek(app, s.song.bars[if s.pos > s.song.bars[bar].t + 0.5 { bar } else { bar.saturating_sub(1) }].t),
            VK_RIGHT => s.seek(app, s.song.bars[(bar + 1).min(s.song.bars.len() - 2)].t),
            VK_UP => s.set_bpm(app, tempo_step(s.bpm(), 1)),
            VK_DOWN => s.set_bpm(app, tempo_step(s.bpm(), -1)),
            VK_TAB => s.view = VIEWS[(s.view as usize + 1) % 3].0,
            VK_F5 | VK_F7 | VK_F8 if s.mode == Mode::Replay => {} // nothing to practise in it
            VK_F5 => s.set_wait(app, !s.wait),
            VK_F6 => metronome(app, s),
            VK_F7 => s.toggle_coach(app),
            VK_F8 => {
                let (left, right) = match s.listening.unwrap_or((s.left, s.right)) {
                    (true, true) => (false, true),
                    (false, true) => (true, false),
                    (true, false) => (false, false),
                    (false, false) => (true, true),
                };
                s.set_hands(app, left, right);
            }
            VK_F9 => {
                app.settings.tag = match app.settings.tag {
                    NoteTag::Name => NoteTag::Finger,
                    NoteTag::Finger => NoteTag::Off,
                    NoteTag::Off => NoteTag::Name,
                };
                app.settings_changed();
            }
            VK_ESCAPE if app.panel => app.panel = false,
            VK_ESCAPE if s.setup => s.setup = false,
            VK_ESCAPE => back(app, s),
            _ => {}
        }
    }
    if input.wheel != 0.0 && s.view != View::Score {
        s.fall = (s.fall * 1.1f32.powf(input.wheel)).clamp(120.0, 600.0);
    }
}
fn metronome(app: &mut App, s: &mut Session) {
    s.set_metronome(app, !s.metronome);
}

/// Between the paper and the piano in the score view, once there is a pedal or a meter to show.
const PEDAL_ROOM: f32 = falling::PEDAL_H + 20.0;

fn draw(app: &mut App, s: &mut Session, ui: &mut Ui) {
    let (w, h) = (ui.g.w, ui.g.h);
    s.fit_keys(w, falling::piano_h(h), app.settings.attached.range());
    let rows_rect = RectF { l: 0.0, t: 0.0, r: w, b: ROWS_H + TIMELINE_H };
    let slide = s.rows_shown(app, ui.input, rows_rect);
    if slide <= 0.0 {
        s.tempo_edit = None; // the field is gone: what was typed is dropped (starting the song keeps it)
        (s.setup, s.setup_edit) = (false, Default::default());
    }
    if app.panel {
        s.setup = false; // one panel at a time
    }
    // Rows shown by a mouse move lie over the falling notes, but push a score down: they would hide its upper staff.
    let top = ui.g.snap(TIMELINE_H + if s.view == View::Falling { ROWS_H * s.rows.at(app.now) } else { slide });
    let strip_h = (0.36 * h).min(270.0);
    let score_h = match s.view {
        View::Falling => 0.0,
        View::Both => strip_h,
        View::Score => 190.0,
    };
    let low = falling::piano_h(h);
    let tall = (h - ROWS_H - TIMELINE_H - FELT_H - 100.0 - score_h).clamp(150.0, 300.0);
    let ended = matches!(s.phase, Phase::Ended { .. });
    let big = if ended { 0.0 } else { s.big.at(app.now) };
    let piano = RectF { l: 0.0, t: ui.g.snap(h - FELT_H - low - (tall - low) * big), r: w, b: h };
    let content = RectF { l: 0.0, t: top, r: w, b: piano.t };
    // the pedal and, while dynamics are followed, their meter stand in one row above the left end of the piano
    let meter = s.follows_dynamics(app);
    let corner = app.pedal_seen || meter;
    let split = match s.view {
        View::Falling => top,
        View::Both => ui.g.snap(top + (content.h() - 100.0).min(strip_h)),
        // the pedal stands between the paper and the piano, where it covers no music
        View::Score if corner => piano.t - PEDAL_ROOM,
        View::Score => piano.t,
    };
    let (score, lanes) = (RectF { b: split, ..content }, RectF { t: split, ..content });
    let main = if s.view == View::Score { score } else { lanes }; // where messages go

    let cover = RectF { b: slide + TIMELINE_H, ..rows_rect };
    let panel = match () {
        _ if app.panel => panel_rect(w, h),
        _ if s.setup => setup_rect(s.practice_at, w, slide), // where the button stood in the last frame
        _ => RectF::default(),
    };
    let all = rect(0.0, 0.0, w, h);
    ui.mask = if s.asking { [all; 2] } else { [cover, panel] };

    match s.view {
        View::Falling => {}
        View::Both => score_view::strip(app, s, ui, score),
        View::Score => score_view::page(app, s, ui, score, score),
    }
    if s.view != View::Score {
        falling::lanes(ui, lanes, s, &app.settings, 1.0 - big, corner); // the notes fade in while the starting position fades out
        // the names of the keys keep clear of the pedal and the meter, which stand at their height
        let pedal = if app.pedal_seen { falling::pedal_w(ui.g) + 8.0 } else { 0.0 };
        let clear = if corner { 16.0 + pedal + if meter { falling::meter_w() + 8.0 } else { 0.0 } } else { 0.0 };
        start_text(s, ui, lanes, big, clear);
    }
    let status = s.status(app);
    let count = s.count();
    if let Some(n) = count {
        if s.view == View::Score {
            // in the corner, where the status stands: the first notes to read stay uncovered
            let width = 64.0 * score_view::beat_count(s) as f32;
            let r = rect(w - 16.0 - width, main.t.max(cover.b) + 12.0, width, 40.0);
            ui.g.rrect(r, 8.0, fade(PANEL, 0.9));
            score_view::beats(ui, s, r, n);
        } else {
            falling::numeral(ui.g, main, n);
        }
    }
    let pressed = falling::piano(ui, piano, s.kb, app.settings.attached.range(), &s.looks(app));
    app.mouse_plays(pressed);
    let hands = if ended { 0.0 } else { s.hands.at(app.now) };
    if hands > 0.0 {
        let keys = RectF { t: piano.t + FELT_H, ..piano };
        for (pose, hand) in s.poses.iter().zip([Hand::Left, Hand::Right]) {
            if let Some(p) = pose {
                falling::hand(ui.g, keys, s.kb, p, hand, hands);
            }
        }
    }
    if s.view != View::Score && falling::miniature(ui, w - 16.0, piano.t - 10.0, s.kb) {
        s.all_keys = !s.all_keys;
        s.configure(app);
    }
    let row = piano.t - 10.0 - falling::PEDAL_H / 2.0; // level with the miniature on the other side
    let pill = falling::pedal(ui, app, 16.0, row);
    if meter {
        let (written, played) = s.levels_now();
        let x = if pill.w() > 0.0 { pill.r + 8.0 } else { 16.0 };
        // it stands where the lowest notes land: it gives way to them
        let area = rect(x, row - falling::PEDAL_H / 2.0, falling::meter_w(), falling::PEDAL_H);
        let under = s.view != View::Score && s.phase == Phase::Playing && falling::note_under(lanes, s, area);
        falling::meter(ui.g, x, row, written, played, if under { 0.25 } else { 1.0 });
    }
    if s.phase == Phase::Lost {
        ui.banner(main, t("player.lost"));
    }

    ui.mask = if s.asking { [all; 2] } else { [RectF::default(), panel] };
    let mut told = count.is_some() && s.view == View::Score;
    if slide > 0.0 {
        header(app, s, ui, rect(0.0, slide - ROWS_H, w, 64.0));
        told |= transport(app, s, ui, rect(0.0, slide - 60.0, w, 60.0), &status) && slide == ROWS_H;
    }
    let strip = rect(0.0, slide, w, TIMELINE_H);
    timeline(app, s, ui, strip);
    if !told && !status.text.is_empty() && s.phase != Phase::Lost {
        let width = status.width(ui.g) + 28.0;
        let r = rect(w - 16.0 - width, main.t.max(cover.b) + 12.0, width, 40.0);
        // under the practice panel, which says the same, it would only show in part
        let p = if s.setup && slide > 0.0 { setup_rect(s.practice_at, w, slide) } else { RectF::default() };
        if !(r.l < p.r && p.l < r.r && r.t < p.b && p.t < r.b) {
            ui.g.rrect(r, 8.0, PANEL); // opaque: a bright note passing behind must not show through the words
            status.draw(ui, r.r - 14.0, r.center().y);
        }
    }
    if s.setup && slide > 0.0 {
        let r = setup_rect(s.practice_at, w, slide);
        setup_panel(app, s, ui, r, [strip, s.practice_at]);
    }
    if app.panel && panel.r > 0.0 && settings::panel(app, ui, panel) {
        s.configure(app);
    }
    if s.asking {
        ui.mask = Default::default();
        ask(app, s, ui);
    }
}

/// Over a song that has just opened: should it wait for the person's notes or keep going? With "Remember my choice".
fn ask(app: &mut App, s: &mut Session, ui: &mut Ui) {
    let (w, h) = (ui.g.w, ui.g.h);
    ui.g.rect(rect(0.0, 0.0, w, h), fade(GROUND, 0.72));
    let (cw, ch) = ((w - 64.0).min(760.0), 326.0);
    let card = ui.g.snap_rect(rect((w - cw) / 2.0, ((h - ch) / 2.0 - 20.0).max(16.0), cw, ch));
    ui.g.shadow(card, 16.0, 24.0);
    ui.g.rrect(card, 16.0, PANEL);
    ui.g.stroke(card, 16.0, 1.0, CONTROL_ON);
    let inner = card.inset(32.0);
    ui.g.text(song::title(&s.song), 15.0, false, Align::Left, RectF { b: inner.t + 18.0, ..inner }, MUTED);
    ui.g.text(t("ask.title"), 24.0, true, Align::Left, RectF { t: inner.t + 26.0, b: inner.t + 58.0, ..inner }, TEXT);
    let (top, bh, gap) = (inner.t + 82.0, 124.0, 16.0);
    let bw = (inner.w() - gap) / 2.0;
    for (i, (title, help, wait)) in [("ask.wait", "ask.wait_help", true), ("ask.keep", "ask.keep_help", false)].into_iter().enumerate() {
        let r = ui.g.snap_rect(rect(inner.l + i as f32 * (bw + gap), top, bw, bh));
        let bg = match () {
            _ if ui.holding(r) && ui.hover(r) => mix(CONTROL, GROUND, 0.25),
            _ if ui.hover(r) && !ui.input.down => mix(CONTROL, 0xFFFFFFFF, 0.07),
            _ => CONTROL,
        };
        ui.g.rrect(r, 12.0, bg);
        if ui.hover(r) {
            ui.g.stroke(r, 12.0, 1.5, MUTED);
        }
        ui.g.text(t(title), 20.0, true, Align::Left, rect(r.l + 22.0, r.t + 16.0, r.w() - 44.0, 30.0), TEXT);
        ui.g.paragraph(t(help), 15.0, r.l + 22.0, r.t + 56.0, r.w() - 44.0, SECONDARY);
        if ui.clicked(r) {
            s.answer(app, wait);
        }
    }
    let row = RectF { t: top + bh + 22.0, b: top + bh + 54.0, ..inner };
    if ui.checkbox(row, t("ask.remember"), s.remember) {
        s.remember = !s.remember;
    }
    ui.g.text(t("ask.later"), 14.0, false, Align::Right, row, MUTED);
}
/// Where the settings panel opens, under its button.
pub fn panel_rect(w: f32, h: f32) -> RectF {
    settings::under(rect(w - MARGIN - BUTTON, 10.0, BUTTON, BUTTON), h)
}

/// What the person has to do to start.
fn start_words(s: &Session) -> &'static str {
    match (s.pos <= s.start_pos(), s.poses.iter().flatten().count()) {
        (_, 0) => t("player.listen"),
        (true, 1) => t("player.start_hand"),
        (true, _) => t("player.start_hands"),
        (false, _) => t("player.go_on"),
    }
}
/// `start_words` and the names of the keys to find, which stay right of `clear`.
fn start_text(s: &Session, ui: &mut Ui, r: RectF, a: f32, clear: f32) {
    if a <= 0.0 || s.phase == Phase::Lost {
        return;
    }
    ui.g.label(start_words(s), 28.0f32.min(r.w() / 34.0).round(), false, Align::Center, r.center().x, r.b - 50.0, fade(TEXT, a));
    for p in s.poses.iter().flatten() {
        let k = p.keys.iter().copied().find(|k| k % 12 == 0).unwrap_or(p.keys[0].min(p.keys[4]));
        let name = if k == 60 { tf("player.middle_c", &[("note", &s.names[60].0)]) } else { s.names[k as usize].0.clone() };
        let x = falling::key_rect(r, s.kb, k).center().x;
        let half = ui.g.text_w(&name, 18.0, false) / 2.0 + 8.0;
        ui.g.label(&name, 18.0, false, Align::Center, x.clamp(r.l.max(clear) + half, r.r - half), r.b - 14.0, fade(SECONDARY, a));
    }
}

const VIEWS: [(View, &str); 3] = [(View::Falling, "view.falling"), (View::Both, "view.both"), (View::Score, "view.score")];

pub fn header(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    ui.g.rect(r, PANEL);
    let mut row = RectF { l: MARGIN, r: r.r - MARGIN, t: r.t + 10.0, b: r.b - 10.0 };
    let home = t(match (s.mode, &s.origin) { (Mode::Replay, Some(_)) => "review.title", (Mode::Replay, None) => "free.title", _ => "library.title" });
    let w = ui.button_w(home) + 16.0;
    if ui.button(row.cut_left(w), Some(Icon::Back), home, Look::Plain) {
        back(app, s);
    }
    row.cut_left(16.0);
    settings::button(app, ui, row.cut_right(BUTTON));
    row.cut_right(14.0);
    let state = ui.piano_state(row, app.kbd);

    let labels = VIEWS.map(|v| t(v.1));
    let name = song::title(&s.song);
    let short = subtitle(ui.g, &s.song, s.mode == Mode::Reading, 0.0);
    let title_w = ui.g.text_w(name, 19.0, true).max(ui.g.text_w(&short, 14.0, false)).ceil() + 16.0;
    // Centred with equal cells if that leaves the title room, else each cell as wide as its word, moved out of the title's way.
    let even = ui.segmented_w(&labels);
    let words = labels.iter().map(|l| ui.g.text_w(l, TEXT_SIZE, false).ceil() + 32.0).sum::<f32>() + 6.0;
    let w = if (r.w() - even) / 2.0 - row.l >= title_w { even } else { words };
    let x = ((r.w() - w) / 2.0).max(row.l + title_w).min(row.r - state - 24.0 - w);
    let middle = rect(x, row.t, w, BUTTON);
    if s.mode == Mode::Reading {
        ui.g.text(&reading::last(&app.settings).unwrap_or_default(), 15.0, false, Align::Center, middle, MUTED);
    } else if let Some(i) = ui.segmented(middle, &labels, s.view as usize) {
        s.view = VIEWS[i].0;
    }
    let title = RectF { r: middle.l - 16.0, ..row };
    ui.g.text(name, 19.0, true, Align::Left, RectF { b: title.t + 24.0, ..title }, TEXT);
    let under = subtitle(ui.g, &s.song, s.mode == Mode::Reading, title.w());
    ui.g.text(&under, 14.0, false, Align::Left, RectF { t: title.t + 25.0, ..title }, MUTED);
}

/// Returns false if there was no room for the status.
fn transport(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF, status: &Status) -> bool {
    ui.g.rect(r, PANEL);
    ui.g.hline(r.l, r.r, r.t, CONTROL);
    // Long words if they fit next to a status, then shorter ones.
    let (listen, practice) = (t("transport.listen"), t("transport.practise"));
    let words = [
        (24.0, [t("transport.wait"), t("transport.i_play"), t("transport.left"), t("transport.right"), t("transport.tempo"), practice, t("transport.metronome"), listen]),
        (20.0, [t("transport.wait"), "", t("transport.left"), t("transport.right"), "", practice, t("transport.metronome"), listen]),
        (14.0, [t("transport.wait_short"), "", t("transport.left_short"), t("transport.right_short"), "", practice, t("transport.metronome"), listen]),
        (12.0, [t("transport.wait_short"), "", t("transport.left_tiny"), t("transport.right_tiny"), "", practice, t("transport.metronome"), ""]),
    ];
    let mut fit = |(gap, label): (f32, [&'static str; 8])| {
        let caption = |g: &mut Gfx, c: &str| if c.is_empty() { 0.0 } else { g.text_w(c, TEXT_SIZE, false).ceil() + 10.0 };
        let listen_w = if label[7].is_empty() { BUTTON } else { ui.button_w(label[7]) + 22.0 };
        let w = [ui.switch_w(label[0]), caption(ui.g, label[1]), ui.button_w(label[2]), ui.button_w(label[3]), caption(ui.g, label[4]), practice_w(ui.g, label[5]), ui.switch_w(label[6]), listen_w];
        (gap, label, w, r.w() - 2.0 * MARGIN - (BUTTON + 80.0 + 8.0 + Ui::STEPPER_W + 8.0 + 5.0 * gap + w.iter().sum::<f32>()))
    };
    let long = fit(words[0]);
    let mid = Some(fit(words[1])).filter(|f| f.3 >= 240.0);
    let short = || Some(fit(words[2])).filter(|f| f.3 >= 0.0).unwrap_or_else(|| fit(words[3]));
    let (gap, label, w, room) = if long.3 >= 360.0 { long } else { mid.unwrap_or_else(short) };

    let mut row = RectF { l: MARGIN, r: r.r - MARGIN, t: r.t + 8.0, b: r.t + 52.0 };
    if ui.button(row.cut_left(BUTTON), Some(Icon::Restart), "", Look::Plain) {
        s.restart(app);
    }
    row.cut_left(8.0);
    let listening = s.listening.is_some();
    if ui.button(row.cut_left(72.0), Some(if s.phase == Phase::Playing && !listening { Icon::Pause } else { Icon::Play }), "", Look::Primary) {
        s.toggle(app); // while listening: stops, and the person can take over from here
    }
    if s.mode == Mode::Song {
        row.cut_left(8.0);
        let (icon, look) = if listening { (Icon::Pause, Look::Lit(CONTROL_ON)) } else { (Icon::Listen, Look::Plain) };
        if ui.button(row.cut_left(w[7]), Some(icon), label[7], look) {
            s.listen(app);
        }
    }
    row.cut_left(gap);
    if s.mode == Mode::Replay {
        let w = ui.g.text_w(t("transport.tempo"), TEXT_SIZE, false).ceil() + 10.0;
        ui.g.text(t("transport.tempo"), TEXT_SIZE, false, Align::Left, row.cut_left(w), MUTED);
        tempo_field(app, s, ui, row.cut_left(Ui::STEPPER_W));
        status.draw(ui, r.r - MARGIN, row.center().y);
        return true;
    }
    if ui.switch(row.cut_left(w[0]), label[0], s.wait, true) {
        s.set_wait(app, !s.wait);
    }
    row.cut_left(gap);
    ui.g.text(label[1], TEXT_SIZE, false, Align::Left, row.cut_left(w[1]), MUTED);
    let (left, right) = s.listening.unwrap_or((s.left, s.right)); // the hands the person plays, also while listening
    if ui.button(row.cut_left(w[2]), None, label[2], if left { Look::Lit(LEFT) } else { Look::Plain }) {
        s.set_hands(app, !left, right);
    }
    row.cut_left(8.0);
    if ui.button(row.cut_left(w[3]), None, label[3], if right { Look::Lit(RIGHT) } else { Look::Plain }) {
        s.set_hands(app, left, !right);
    }
    row.cut_left(gap);
    ui.g.text(label[4], TEXT_SIZE, false, Align::Left, row.cut_left(w[4]), MUTED);
    tempo_field(app, s, ui, row.cut_left(Ui::STEPPER_W));
    row.cut_left(gap);
    s.practice_at = row.cut_left(w[5]);
    if practice_button(ui, s.practice_at, label[5], s.coach.is_some(), s.setup) {
        s.setup = !s.setup;
        if s.setup {
            (s.plan, app.panel) = (Some(s.draft()), false);
        }
        s.setup_edit = Default::default();
    }
    row.cut_left(gap);
    if ui.switch(row.cut_left(w[6]), label[6], s.metronome, true) {
        metronome(app, s);
    }
    let fits = status.width(ui.g) + gap <= room;
    if fits {
        status.draw(ui, r.r - MARGIN, row.center().y);
    }
    fits
}

/// − ♩ = 80 +: the tempo played, typed in after a click on the number.
fn tempo_field(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    let show = |digits: &str| tf("tempo.bpm", &[("bpm", &digits)]);
    let (bpm, range) = (s.bpm(), s.bpm_range());
    if let Some(bpm) = ui.number(r, bpm, &show, &mut s.tempo_edit, range, &tempo_step) {
        s.set_bpm(app, bpm);
    }
    app.typing |= s.tempo_edit.is_some();
}
/// − and +: to the next multiple of 5 below or above (73 → 70 or 75).
fn tempo_step(bpm: u32, dir: i32) -> u32 {
    if dir > 0 { (bpm / 5 + 1) * 5 } else { bpm.saturating_sub(1) / 5 * 5 }
}
/// − and +: one more or one less.
fn by_one(v: u32, dir: i32) -> u32 {
    if dir > 0 { v + 1 } else { v.saturating_sub(1) }
}

/// Width of the Practice button: its word and the small arrow that says it opens something.
fn practice_w(g: &mut Gfx, label: &str) -> f32 {
    g.text_w(label, TEXT_SIZE, false).ceil() + 50.0
}
/// "Practice ⌄": opens the practice panel. Lit while practising, white while the panel is open, as the settings button.
fn practice_button(ui: &mut Ui, r: RectF, label: &str, on: bool, open: bool) -> bool {
    let look = if open { Look::Lit(TEXT) } else if on { Look::Lit(CONTROL_ON) } else { Look::Plain };
    let clicked = ui.button(r, None, "", look);
    let fg = if open { GROUND } else { TEXT };
    ui.g.text(label, TEXT_SIZE, false, Align::Left, RectF { l: r.l + 16.0, ..r }, fg);
    let c = pt(ui.g.snap(r.r - 19.0), ui.g.snap(r.center().y) + if open { -1.0 } else { 1.0 });
    let d = if open { -1.0 } else { 1.0 }; // pointing up while open
    ui.g.line(pt(c.x - 4.5, c.y - 2.2 * d), pt(c.x, c.y + 2.2 * d), 1.8, fg);
    ui.g.line(pt(c.x, c.y + 2.2 * d), pt(c.x + 4.5, c.y - 2.2 * d), 1.8, fg);
    clicked
}

const SETUP_PAD: f32 = 20.0;
const SETUP_W: f32 = 2.0 * Ui::STEPPER_W + 16.0 + 2.0 * SETUP_PAD;
const SETUP_H: f32 = 16.0 + 32.0 + BUTTON + 22.0 + 10.0 + 26.0 + BUTTON + 14.0 + 26.0 + BUTTON + 18.0;
const BAR_FIELD_W: f32 = 2.0 * BUTTON + 48.0; // − 12 +
/// Under the Practice button `at`, below the bar strip, inside the window (`w` wide); `slide`: where the rows end.
fn setup_rect(at: RectF, w: f32, slide: f32) -> RectF {
    rect(at.l.min(w - MARGIN - SETUP_W).max(MARGIN), slide + TIMELINE_H + 8.0, SETUP_W, SETUP_H)
}

/// The practice panel: which bars, the tempo to begin at and the one to reach, and how many clean plays move it up a
/// tempo. "My mistakes" fills in the bars that need it most; a drag across the bar strip sets the bars too, so the strip
/// and the Practice button (`keep`) leave it open. While practising, a change applies at once.
fn setup_panel(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF, keep: [RectF; 2]) {
    ui.mask = Default::default();
    if ui.input.released && ![r, keep[0], keep[1]].iter().any(|k| k.contains(ui.input.press_at)) {
        (s.setup, s.setup_edit) = (false, Default::default()); // a click anywhere else closes it (and does what it does there)
        return;
    }
    ui.g.shadow(r, 12.0, 18.0);
    ui.g.rrect(r, 12.0, PANEL);
    ui.g.stroke(r, 12.0, 1.0, CONTROL_ON);
    let inner = RectF { l: r.l + SETUP_PAD, r: r.r - SETUP_PAD, t: r.t + 16.0, b: r.b - 18.0 };
    let caption = |ui: &mut Ui, y: f32, part: RectF, words: &str| ui.g.text(words, TEXT_SIZE, false, Align::Left, RectF { t: y, b: y + 24.0, ..part }, MUTED);
    let (before, last, range) = (s.draft(), s.song.bars.len() as u32 - 1, s.bpm_range());
    let mut plan = before;
    let digits = |d: &str| d.to_string();
    let tempo = |d: &str| tf("tempo.bpm", &[("bpm", &d)]);

    // the bars, shown from 1 and both ends included, as in the bar strip
    let mut y = inner.t;
    caption(ui, y, inner, t("practice.bars"));
    let mine = ui.button_w(t("practice.mistakes"));
    if ui.button(rect(inner.r - mine, y - 4.0, mine, 32.0), None, t("practice.mistakes"), Look::Plain) {
        match s.mistakes_plan() {
            Some(p) => plan = p,
            None => app.say(t("player.nothing_weak"), 3.0),
        }
    }
    y += 32.0;
    if let Some(v) = ui.number(rect(inner.l, y, BAR_FIELD_W, BUTTON), plan.from + 1, &digits, &mut s.setup_edit[0], (1, last), &by_one) {
        (plan.from, plan.to, plan.mistakes) = (v - 1, plan.to.max(v), false);
    }
    ui.g.text(t("practice.to"), TEXT_SIZE, false, Align::Center, rect(inner.l + BAR_FIELD_W, y, inner.w() - 2.0 * BAR_FIELD_W, BUTTON), SECONDARY);
    if let Some(v) = ui.number(rect(inner.r - BAR_FIELD_W, y, BAR_FIELD_W, BUTTON), plan.to, &digits, &mut s.setup_edit[1], (1, last), &by_one) {
        (plan.to, plan.from, plan.mistakes) = (v, plan.from.min(v - 1), false);
    }
    y += BUTTON;
    ui.g.text(t("practice.drag"), 14.0, false, Align::Left, RectF { t: y, b: y + 24.0, ..inner }, MUTED);
    y += 32.0;

    // from this tempo up to that one
    let half = (inner.w() - 16.0) / 2.0;
    let (left, right) = (RectF { r: inner.l + half, ..inner }, RectF { l: inner.r - half, ..inner });
    caption(ui, y, left, t("practice.start"));
    caption(ui, y, right, t("practice.goal"));
    y += 26.0;
    if let Some(v) = ui.number(RectF { t: y, b: y + BUTTON, ..left }, plan.start, &tempo, &mut s.setup_edit[2], range, &tempo_step) {
        (plan.start, plan.goal) = (v, plan.goal.max(v));
    }
    if let Some(v) = ui.number(RectF { t: y, b: y + BUTTON, ..right }, plan.goal, &tempo, &mut s.setup_edit[3], range, &tempo_step) {
        (plan.goal, plan.start) = (v, plan.start.min(v));
    }
    y += BUTTON + 14.0;

    // how many clean plays move it on, and the button
    caption(ui, y, inner, t("practice.need"));
    y += 26.0;
    if let Some(v) = ui.number(rect(inner.l, y, BAR_FIELD_W, BUTTON), plan.need as u32, &digits, &mut s.setup_edit[4], (1, coach::MOST_NEED as u32), &by_one) {
        plan.need = v as u8;
    }
    let go = rect(inner.l + BAR_FIELD_W + 16.0, y, inner.w() - BAR_FIELD_W - 16.0, BUTTON);
    let on = s.coach.is_some();
    if on && ui.button(go, None, t("practice.stop"), Look::Plain) {
        s.stop_practice(app);
    } else if !on && ui.button(go, None, t("practice.start_button"), Look::Primary) {
        s.practise(app, plan.tidy(last));
        (s.setup, s.setup_edit) = (false, Default::default());
    } else if plan != before {
        s.edit_plan(app, plan);
    }
    app.typing |= s.setup_edit.iter().any(Option::is_some);
}

/// The whole song: notes, how well each bar is known, position, loop. Click = go there, drag = loop, double click = no loop.
fn timeline(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    let area = RectF { l: MARGIN, r: r.r - MARGIN, t: r.t + 2.0, b: r.t + 42.0 };
    let song = s.song.clone();
    let last = song.bars.len() as u32 - 1;
    let x_of = |t: f64| area.l + (t / song.len) as f32 * area.w();
    let line_x = |i: u32| x_of(song.bars[i as usize].t);
    let t_at = |x: f32| ((x - area.l) / area.w()).clamp(0.0, 1.0) as f64 * song.len;
    let bar_at = |x: f32| song.bar_at(t_at(x)) as u32;

    let region = s.region;
    // Grabbing one end of the loop: the bar line that stays.
    let edge = |x: f32| region.and_then(|(a, b)| [(b, a), (a, b)].into_iter().find(|&(line, _)| (line_x(line) - x).abs() <= 6.0).map(|(_, keep)| keep));
    let hot = RectF { l: area.l - 6.0, r: area.r + 6.0, ..r };
    let (mouse, press) = (ui.input.mouse.x, ui.input.press_at.x);
    if ui.holding(hot) {
        if ui.input.pressed {
            s.drag = edge(press).map(|keep| Drag::Edge { keep });
            if ui.input.double {
                s.stop_practice(app);
            }
        }
        if s.drag.is_none() && (mouse - press).abs() > 6.0 {
            s.drag = Some(Drag::New { from: bar_at(press) });
        }
    }
    let shown = match s.drag {
        Some(Drag::New { from }) => Some((from.min(bar_at(mouse)), from.max(bar_at(mouse)) + 1)),
        Some(Drag::Edge { keep }) => {
            let line = (0..=last).filter(|&i| i != keep).min_by(|&a, &b| (line_x(a) - mouse).abs().total_cmp(&(line_x(b) - mouse).abs())).unwrap();
            Some((line.min(keep), line.max(keep)))
        }
        None => s.region,
    };
    if ui.input.released {
        if s.drag.take().is_some() {
            match shown.filter(|_| s.coach.is_some()) {
                // practising: practice goes on with the bars drawn
                Some((a, b)) => s.edit_plan(app, Plan { from: a, to: b, mistakes: false, ..s.draft() }),
                None if shown != s.region => {
                    s.set_region(app, shown);
                    if let (Some(p), Some((a, b))) = (&mut s.plan, shown) {
                        (p.from, p.to, p.mistakes) = (a, b, false); // the practice panel takes these bars
                    }
                }
                None => {}
            }
        } else if ui.clicked(hot) && !ui.input.double {
            let beat = (4 * PPQ / song.bars[bar_at(press) as usize].den as u32) as f64;
            let t = song.tick_to_sec((song.sec_to_tick(t_at(press)) / beat).round() * beat);
            s.seek(app, t.min(song.bars[last as usize - 1].t));
        }
    }
    ui.resize_cursor |= matches!(s.drag, Some(Drag::Edge { .. })) || (ui.hover(hot) && !ui.input.down && edge(mouse).is_some());

    // the practice panel open: the bars it would practise, as a loop
    let marked = shown.or(s.plan.filter(|_| s.setup).map(|p| (p.from, p.to)));
    let g = &mut *ui.g;
    g.rect(r, PANEL);
    g.hline(r.l, r.r, r.b - 1.0, HAIRLINE);
    if let Some((a, b)) = marked {
        let (l, right) = (g.snap(line_x(a)), g.snap(line_x(b)));
        g.rect(RectF { l, r: right, t: r.t, b: r.t + 44.0 }, LOOP_REGION);
        for x in [l, right - 2.0] {
            g.rect(rect(x, r.t, 2.0, 44.0), MUTED);
        }
    }
    if area.w() / last as f32 > 4.0 {
        for i in 1..last {
            g.vline(line_x(i), r.t, r.t + 44.0, fade(TEXT, 0.12));
        }
    }
    s.map.draw(g, area, 2.0);
    for (i, m) in (0..).zip(&s.mastery) {
        let (height, c) = match m {
            Mastery::Rest => continue,
            Mastery::New => (3.0, HAIRLINE),
            Mastery::Known(x) if *x >= WEAK => (3.0, TEXT),
            Mastery::Known(x) if *x >= VERY_WEAK => (7.0, 0xFF8A8F9B),
            Mastery::Known(_) => (12.0, WRONG),
        };
        let mut cell = g.snap_rect(RectF { l: line_x(i), r: line_x(i + 1), t: r.b - 4.0 - height, b: r.b - 4.0 });
        let wide = cell.w() > 6.0;
        if wide {
            cell.r -= 2.0;
        }
        g.rrect(cell, if wide { 1.5 } else { 0.0 }, c);
    }
    g.rrect(rect(x_of(s.pos.clamp(0.0, song.len)) - 1.5, r.t, 3.0, 44.0), 1.5, TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_notes_start_the_song_in_any_order() {
        let note = |key| Note { t0: 0.0, t1: 1.0, tick0: 0, tick1: 480, key, vel: 80, hand: Hand::Left, finger: 1, finger_print: true };
        let song = Song {
            title: String::new(), notes: vec![note(48), note(55), note(64)], backing: vec![], programs: [0; 16], pedal: vec![], tempo: vec![], time_sigs: vec![],
            key_sigs: vec![], key_detected: false, bars: vec![], len: 1.0, metric: true, hash: 0, shift: 0,
            dynamics: vec![], hairpins: vec![], marks_inferred: false,
        };
        let held = |keys: &[u8]| keys.iter().fold(0u128, |h, k| h | 1 << k);
        assert!(!starts(&song, &[0, 1, 2], held(&[64, 48])));
        assert!(starts(&song, &[0, 1, 2], held(&[64, 48, 55])));
        assert!(starts(&song, &[0, 1, 2], held(&[64, 48, 55, 60]))); // an extra key does not block
        assert!(!starts(&song, &[], held(&[48]))); // listening: nothing to hold
    }

    #[test]
    fn listening_keeps_the_song_in_the_octave_it_is_practised_in() {
        // the right half only, "fit my keys" on: the right hand of the Prelude is moved; Listen must not move it again
        let library = song::library();
        let progress = vec![Progress::default(); library.len()];
        let settings = Settings { on_open: OnOpen::Keep, fit: true, attached: crate::model::Attached::Right, ..Settings::default() };
        let mut app = App::new(None, library, progress, settings, PathBuf::new());
        app.open(1);
        let mut s = app.player.take().unwrap();
        s.set_hands(&mut app, false, true);
        let practised = s.song.shift;
        assert_ne!(practised, 0);
        s.listen(&mut app);
        assert_eq!((s.song.shift, s.listening), (practised, Some((false, true))));
        s.listen(&mut app);
        assert_eq!((s.song.shift, s.left, s.right), (practised, false, true));
    }
    #[test]
    fn listening_plays_every_part_and_gives_the_hands_back() {
        let library = song::library();
        let progress = vec![Progress::default(); library.len()];
        let settings = Settings { on_open: OnOpen::Ask, ..Settings::default() };
        let mut app = App::new(None, library, progress, settings, PathBuf::new());
        app.open(0);
        let mut s = app.player.take().unwrap();
        assert!(s.asking && !s.wait);
        s.remember = true;
        s.answer(&mut app, true);
        assert_eq!((s.asking, s.wait, app.settings.on_open), (false, true, OnOpen::Wait));

        s.set_hands(&mut app, false, true);
        s.listen(&mut app);
        assert_eq!((s.phase, s.left, s.right, s.listening), (Phase::Playing, false, false, Some((false, true))));
        assert!(s.first.is_empty() || s.poses == [None; 2]);
        s.listen(&mut app); // the button again: stops where it is
        assert_eq!((s.phase, s.left, s.right, s.listening), (Phase::Paused, false, true, None));

        // A change of hands while listening stops it and keeps the new hands.
        s.listen(&mut app);
        s.set_hands(&mut app, true, true);
        assert_eq!((s.phase, s.left, s.right, s.listening), (Phase::Paused, true, true, None));

        // Listened to the end: back at the start with the hands, no review.
        s.listen(&mut app);
        s.phase = Phase::Ended { since: -10.0 };
        app.player = Some(s);
        let mut g = Gfx::offscreen(960.0, 600.0, 1.0).unwrap();
        let input = Input::default();
        let mut ui = Ui { g: &mut g, input: &input, mask: Default::default(), resize_cursor: false };
        frame(&mut app, &mut ui);
        let s = app.player.as_ref().unwrap();
        assert_eq!((app.screen, s.phase, s.left, s.right, s.listening), (Screen::Player, Phase::Ready, true, true, None));

        // Played to the end, nothing moving any more: the review is drawn at once, without waiting for a key or a click.
        app.player.as_mut().unwrap().phase = Phase::Ended { since: 90.0 };
        app.frame(&mut g, &input, 95.0, 0.016);
        assert_eq!((app.screen, app.next_frame()), (Screen::Review, 0.0));
        app.screen = Screen::Player;

        // Remembered: the next song opens without asking, waiting.
        app.open(1);
        assert!(app.player.as_ref().is_some_and(|s| !s.asking && s.wait));
    }

    #[test]
    fn the_pedal_shows_after_its_first_event_and_goes_into_the_take() {
        let library = song::library();
        let progress = vec![Progress::default(); library.len()];
        let settings = Settings { on_open: OnOpen::Keep, ..Settings::default() };
        let mut app = App::new(None, library, progress, settings, PathBuf::new());
        let mut g = Gfx::offscreen(960.0, 600.0, 1.0).unwrap();
        let input = Input::default();
        let foot = |down, pos| FootEv { down, pos, t: 0, halted: false };
        // Free play and the player, every view: nothing before the keyboard sends a pedal event, then up and down differ.
        let shots = |app: &mut App, g: &mut Gfx| {
            let mut out = vec![];
            for screen in [Screen::Free, Screen::Player] {
                for view in [View::Falling, View::Both, View::Score] {
                    if let Some(s) = &mut app.player {
                        s.view = view;
                    }
                    app.screen = screen;
                    g.begin(GROUND);
                    app.frame(g, &input, 1.0, 0.016);
                    g.end().unwrap();
                    out.push(g.png().unwrap());
                }
            }
            out
        };
        app.open(0);
        let none = shots(&mut app, &mut g);
        assert!(!app.pedal_seen);
        app.foot.push(foot(false, 0.0));
        let up = shots(&mut app, &mut g);
        assert!(app.pedal_seen && !app.pedal && app.foot.is_empty());
        app.foot.push(foot(true, 0.0));
        let down = shots(&mut app, &mut g);
        assert!(app.pedal);
        let again = shots(&mut app, &mut g); // no news: it stays as it was
        for i in 0..none.len() {
            assert!(none[i] != up[i] && up[i] != down[i] && down[i] == again[i], "picture {i}");
        }

        // Pressed while the song plays: in the take, and in what "Hear my take" plays.
        app.pedal = false; // lifted before the start
        let mut s = app.player.take().unwrap();
        s.toggle(&mut app);
        assert_eq!(s.phase, Phase::Playing);
        app.foot.extend([foot(true, 1.0), foot(false, 2.4), foot(true, 2.5)]);
        s.update(&mut app);
        assert_eq!(s.take.pedal, [(1.0, true), (2.4, false), (2.5, true)]);
        let heard = song::with_take(&s.song, &s.take, s.player(&app.settings));
        assert_eq!(heard.pedal, [(1.0, true), (2.4, false), (2.5, true), (s.song.len, false)]);
    }

    #[test]
    fn the_falling_notes_show_pedal_and_dynamics_only_while_followed() {
        use crate::audio::LOADED;
        use crate::progress::Follow;
        let prelude: Arc<Song> = song::library().swap_remove(1).song;
        let mut bare = song::transposed(&prelude, 0);
        (bare.pedal, bare.dynamics, bare.hairpins) = (vec![], vec![], vec![]);
        let bare = Arc::new(bare);
        let mut g = Gfx::offscreen(960.0, 600.0, 1.0).unwrap();
        // the falling notes alone, playing at a pedal change inside the crescendo of bars 5-10
        let mut shot = |song: &Arc<Song>, follow: Follow| {
            let entry = song::Entry { song: song.clone(), path: None };
            let settings = Settings { on_open: OnOpen::Keep, follow, ..Settings::default() };
            let mut app = App::new(None, vec![entry], vec![Progress::default()], settings, PathBuf::new());
            let mut s = Session::new(song.clone(), Some(0), Progress::default());
            s.view = View::Falling;
            s.load(&mut app);
            s.seek(&mut app, 21.3);
            s.toggle(&mut app);
            app.snap.flags = PLAYING | LOADED;
            (app.player, app.screen) = (Some(s), Screen::Player);
            for t in [0.0, 0.8, 1.2] {
                g.begin(GROUND);
                app.frame(&mut g, &Input::default(), t, 0.005);
                g.end().unwrap();
            }
            g.png().unwrap()
        };
        // Nothing followed, or nothing written: exactly the picture of before
        let before = shot(&bare, Follow::Nothing);
        for follow in Follow::ALL {
            assert!(shot(&bare, follow) == before, "{follow:?}");
        }
        assert!(shot(&prelude, Follow::Nothing) == before);
        let (pedal, dynamics, both) = (shot(&prelude, Follow::Pedal), shot(&prelude, Follow::Dynamics), shot(&prelude, Follow::Both));
        assert!(pedal != before && dynamics != before && both != pedal && both != dynamics);
        // the score draws the marks read off an imported file exactly while dynamics are followed
        assert_eq!(Follow::ALL.map(|f| score_view::extras(None, 1.0, f, &[]).inferred), [false, true, false, true]);
    }

    /// A song open in the player, nothing played yet; `settings` as given, opening as last time.
    fn opened(settings: Settings) -> (App, Session) {
        let library = song::library();
        let progress = library.iter().map(|e| Progress::load(std::path::Path::new("no such folder"), &e.song)).collect();
        let mut app = App::new(None, library, progress, Settings { on_open: OnOpen::Keep, ..settings }, PathBuf::new());
        app.open(0);
        let s = app.player.take().unwrap();
        (app, s)
    }

    #[test]
    fn a_practice_set_up_runs_from_its_tempo_to_its_goal_with_the_metronome() {
        use crate::model::Pass;
        const CLEAN: Pass = Pass { hit: 10, missed: 0, wrong: 0, mean_abs_ms: 70.0, hes: 0.0 };
        let (mut app, mut s) = opened(Settings::default());
        let pass = |s: &mut Session, app: &mut App, p: Pass| {
            let step = s.coach.as_mut().unwrap().pass(p, &s.mastery.clone());
            s.follow(app, step);
        };
        // nothing set up yet: the panel offers four bars from here
        let draft = s.draft();
        assert_eq!((draft.from, draft.to, draft.need, draft.mistakes), (0, 4, NEED, false));

        // bars 3 to 4 from ♩ = 60 up to ♩ = 70, two clean plays a tempo: the loop, the tempo and the metronome are set
        assert!(!s.metronome);
        let plan = Plan { from: 2, to: 4, start: 60, goal: 70, need: 2, mistakes: false };
        s.practise(&mut app, plan);
        assert_eq!((s.region, s.bpm(), s.metronome, s.progress.plan), (Some((2, 4)), 60, true, Some(plan)));
        assert_eq!(s.status(&app).clean, Some((0, 2)));
        pass(&mut s, &mut app, CLEAN);
        assert_eq!((s.bpm(), s.status(&app).clean), (60, Some((1, 2))));
        pass(&mut s, &mut app, CLEAN);
        assert_eq!(s.bpm(), 65);
        // the goal changed on the panel while practising: it goes on where it is, up to the new goal
        s.edit_plan(&mut app, Plan { goal: 75, ..plan });
        assert_eq!((s.bpm(), s.region, s.coach.as_ref().map(|c| c.plan.goal)), (65, Some((2, 4)), Some(75)));
        for _ in 0..4 {
            pass(&mut s, &mut app, CLEAN);
        }
        assert_eq!((s.bpm(), s.metronome), (75, true));
        pass(&mut s, &mut app, CLEAN);
        pass(&mut s, &mut app, CLEAN);
        // clean at the goal: done, said so, the loop gone and the metronome as it was
        assert!(s.coach.is_none() && s.region.is_none() && !s.metronome);
        let tempo = tf("tempo.bpm", &[("bpm", &75)]);
        assert_eq!(app.message().map(String::from), Some(tf("practice.done_bars", &[("from", &3), ("to", &4), ("tempo", &tempo)])));
        // remembered for this song, and what the panel shows next
        assert_eq!((s.progress.plan, s.draft()), (Some(Plan { goal: 75, ..plan }), Plan { goal: 75, ..plan }));

        // switched off while practising: it stays off, also when the bars change; given back as it was before
        s.practise(&mut app, plan);
        s.set_metronome(&mut app, false);
        s.edit_plan(&mut app, Plan { from: 5, to: 7, ..plan });
        assert_eq!((s.metronome, s.region), (false, Some((5, 7))));
        s.stop_practice(&mut app);
        assert!(!s.metronome && s.region.is_none());
        // on before practice: on during it and after it
        s.set_metronome(&mut app, true);
        s.practise(&mut app, plan);
        s.toggle_coach(&mut app);
        assert!(s.coach.is_none() && s.metronome);
        // not practising, a loop drawn: the panel's bars move it, and the panel starts from it
        s.set_region(&mut app, Some((1, 3)));
        s.edit_plan(&mut app, Plan { from: 4, to: 6, ..plan });
        assert_eq!(s.region, Some((4, 6)));
        s.plan = None;
        assert_eq!((s.draft().from, s.draft().to), (4, 6));
    }

    #[test]
    fn the_practice_button_opens_its_panel_and_start_practises() {
        use super::widgets::Key;
        let (mut app, opened_now) = opened(Settings::default());
        (app.player, app.screen) = (Some(opened_now), Screen::Player);
        let mut g = Gfx::offscreen(960.0, 600.0, 1.0).unwrap();
        let mut now = 0.0;
        let mut frame = |app: &mut App, input: Input| {
            now += 1.0;
            g.begin(GROUND);
            app.frame(&mut g, &input, now, 0.016);
            g.end().unwrap();
        };
        let click = |frame: &mut dyn FnMut(&mut App, Input), app: &mut App, at: Pt| {
            frame(app, Input { mouse: at, press_at: at, down: true, pressed: true, ..Default::default() });
            frame(app, Input { mouse: at, press_at: at, released: true, ..Default::default() });
        };
        fn ses(app: &App) -> &Session {
            app.player.as_ref().unwrap()
        }
        frame(&mut app, Input::default());
        let button = ses(&app).practice_at;
        assert!(button.w() > 0.0);
        click(&mut frame, &mut app, button.center());
        let panel = setup_rect(button, 960.0, ROWS_H);
        assert!(ses(&app).setup && ses(&app).plan == Some(ses(&app).draft()) && ses(&app).coach.is_none());
        // Start (beside the clean plays, at the bottom): practising those bars, the metronome on, the panel closed
        click(&mut frame, &mut app, pt(panel.r - SETUP_PAD - 50.0, panel.b - 18.0 - BUTTON / 2.0));
        let plan = ses(&app).draft();
        assert!(ses(&app).coach.is_some() && ses(&app).metronome && !ses(&app).setup);
        assert_eq!(ses(&app).region, Some((plan.from, plan.to)));
        // open again: Esc closes it, and so does a click anywhere else; the practice goes on
        click(&mut frame, &mut app, button.center());
        assert!(ses(&app).setup);
        frame(&mut app, Input { keys: vec![Key { vk: VK_ESCAPE, scan: 0, down: true }], ..Default::default() });
        assert!(!ses(&app).setup);
        click(&mut frame, &mut app, button.center());
        click(&mut frame, &mut app, pt(100.0, 300.0));
        assert!(!ses(&app).setup && ses(&app).coach.is_some());
        // Stop practising, in the panel
        click(&mut frame, &mut app, button.center());
        click(&mut frame, &mut app, pt(panel.r - SETUP_PAD - 50.0, panel.b - 18.0 - BUTTON / 2.0));
        assert!(ses(&app).coach.is_none() && !ses(&app).metronome && ses(&app).region.is_none());
    }

    #[test]
    fn finger_numbers_show_where_mistakes_were_made_until_played_clean() {
        let (mut app, mut s) = opened(Settings::default());
        let song = s.song.clone();
        let bar = |n: &Note| song.bar_at(n.t0);
        let in_bar = |b: usize| (0..song.notes.len()).filter(|&i| song.bar_at(song.notes[i].t0) == b).collect::<Vec<_>>();
        let shown = |s: &Session| (0..song.notes.len()).filter(|&i| s.fingered[i]).collect::<Vec<_>>();
        assert!(shown(&s).is_empty());
        // bar 2 played with every note missed: its notes show their finger numbers; bar 1, played right, does not
        s.toggle(&mut app);
        for i in in_bar(0) {
            s.practice.key_down(&song, song.notes[i].key, song.notes[i].t0, false);
        }
        s.practice.advance(&song, song.bars[2].t);
        s.record(&app);
        s.record(&app);
        assert_eq!(shown(&s), in_bar(1));
        assert!(song.notes.iter().all(|n| bar(n) != 1 || n.finger > 0));
        // the setting off: none
        app.settings.finger_mistakes = false;
        s.configure(&mut app);
        assert!(shown(&s).is_empty());
        app.settings.finger_mistakes = true;
        s.configure(&mut app);
        assert!(!shown(&s).is_empty());
        // three clean plays of the bar: gone
        for round in 0..3 {
            assert!(!shown(&s).is_empty(), "round {round}");
            s.practice.rewind(&song, song.bars[1].t);
            for i in in_bar(1) {
                s.practice.key_down(&song, song.notes[i].key, song.notes[i].t0, false);
            }
            s.practice.advance(&song, song.bars[2].t);
            s.judged = 1;
            s.record(&app);
        }
        assert!(shown(&s).is_empty());
    }

    /// The Prelude played through its first twelve bars with a few slips and the pedal lifted late at every change,
    /// frame by frame through the session as the engine would feed it. Returns the session and the status at bar 8.
    fn pedal_take(follow: crate::progress::Follow) -> (Session, String, App) {
        use crate::audio::{LOADED, LiveEv};
        let library = song::library();
        let progress = library.iter().map(|e| Progress::load(std::path::Path::new("no such folder"), &e.song)).collect();
        let settings = Settings { on_open: OnOpen::Keep, follow, ..Settings::default() };
        let mut app = App::new(None, library, progress, settings, PathBuf::new());
        (app.pedal_seen, app.pedal) = (true, false);
        app.open(1);
        let mut s = app.player.take().unwrap();
        s.toggle(&mut app);
        app.snap.flags = PLAYING | LOADED;
        let song = s.song.clone();
        let end = song.bars[12].t;
        let hns = |t: f64| (t * 1e7) as i64;
        let mut keys = vec![];
        for (i, n) in song.notes.iter().enumerate().filter(|(_, n)| n.t0 < end) {
            let late = [0.0, 0.015, -0.02, 0.03][i % 4];
            if i % 23 == 7 {
                continue; // missed
            }
            let key = if i % 31 == 5 { n.key + 1 } else { n.key }; // wrong
            let raw = [24, 40, 33, 61, 10][i % 5]; // the keyboard's own velocity, as a player's touch varies
            keys.push(LiveEv { key, vel: 80, on: true, piano: true, raw, pos: n.t0 + late, t: hns(n.t0 + late), halted: false });
            keys.push(LiveEv { key, vel: 0, on: false, piano: true, raw: 0, pos: n.t1 - 0.01, t: hns(n.t1 - 0.01), halted: false });
        }
        keys.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        let mut feet = vec![FootEv { down: true, pos: 0.02, t: hns(0.02), halted: false }];
        for c in pedal::changes(&song) {
            feet.extend([FootEv { down: false, pos: c.up + 0.3, t: hns(c.up + 0.3), halted: false }, FootEv { down: true, pos: c.up + 0.4, t: hns(c.up + 0.4), halted: false }]);
        }
        let mut status = String::new();
        let mut pos = 0.0;
        while pos < end + 1.5 {
            let next = pos + 0.016;
            app.live.extend(keys.iter().filter(|e| e.pos >= pos && e.pos < next));
            app.foot.extend(feet.iter().filter(|e| e.pos >= pos && e.pos < next));
            if let Some(e) = app.foot.last() {
                app.pedal = e.down;
            }
            (s.pos, app.now) = (next, next);
            app.learn_touch(); // as `App::frame` does
            s.update(&mut app);
            (app.live, app.foot) = (vec![], vec![]);
            if (pos..next).contains(&song.bars[8].t) {
                status = s.status(&app).text;
            }
            pos = next;
        }
        (s, status, app)
    }

    #[test]
    fn following_the_pedal_never_changes_the_score() {
        use crate::progress::Follow;
        let (plain, said, _) = pedal_take(Follow::Nothing);
        for follow in [Follow::Pedal, Follow::Both] {
            let (s, hint, app) = pedal_take(follow);
            // the promise: marks, wrong notes, summary, tallies of every bar, and the progress (the file's text) as without
            assert_eq!(s.practice.marks, plain.practice.marks);
            assert_eq!(s.practice.summary(), plain.practice.summary());
            assert_eq!(s.practice.wrong.len(), plain.practice.wrong.len());
            for bar in 0..s.song.bars.len() - 1 {
                assert_eq!(s.practice.tally(bar), plain.practice.tally(bar), "bar {bar}");
            }
            assert_eq!(s.progress, plain.progress);
            assert!(s.progress.bars.iter().flatten().any(|b| b.passes > 0));
            // ... while the pedal was followed: late at every change, said quietly once three came in a row
            let j = s.pedal_judge(f64::INFINITY, 0.0);
            assert_eq!((j.remark(), j.changes()), (Some((Fault::Late, 1, 12)), (0, 12)));
            assert_eq!((hint.as_str(), said.as_str()), (t("pedal.hint_late"), tf("player.bar_of", &[("bar", &9), ("bars", &35)]).as_str()));
            assert!(!app.pedal_asked); // the pedal had been seen: nothing to ask
        }
        assert!(plain.feet.is_empty() && plain.hits.is_empty());
    }

    #[test]
    fn following_dynamics_never_changes_the_score() {
        use crate::progress::Follow;
        let (plain, _, plain_app) = pedal_take(Follow::Nothing);
        for follow in [Follow::Dynamics, Follow::Both] {
            let (s, _, app) = pedal_take(follow);
            // the promise again, for dynamics: marks, wrong notes, summary, tallies and the progress as without
            assert_eq!(s.practice.marks, plain.practice.marks);
            assert_eq!(s.practice.summary(), plain.practice.summary());
            assert_eq!(s.practice.wrong.len(), plain.practice.wrong.len());
            for bar in 0..s.song.bars.len() - 1 {
                assert_eq!(s.practice.tally(bar), plain.practice.tally(bar), "bar {bar}");
            }
            assert_eq!(s.progress, plain.progress);
            // ... while every note hit was kept with its strength, judged, and shown on the meter
            let hit = s.practice.marks.iter().filter(|m| matches!(m, Mark::Hit(_))).count();
            assert_eq!(s.touches.len(), hit);
            assert!(s.dynamics_judge(app.range()).judged && s.level.is_some() && s.keyed);
            // the touch is learnt from every press of the piano keyboard, followed or not
            assert_eq!(app.touch, plain_app.touch);
        }
        assert!(plain.touches.is_empty() && plain.level.is_none());
        assert!(plain_app.touch.range().is_some());
    }
}

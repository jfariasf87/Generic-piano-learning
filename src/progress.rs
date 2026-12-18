//! What is kept between sessions: per-bar mastery, settings, the "next up" suggestion. Plain text files.
use crate::coach::Plan;
use crate::model::*;
use crate::text::{Lang, Names, t, tf};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Replaces a file in one step, so that a crash or a full disk leaves the old one intact.
pub(crate) fn write_safely(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}
/// Renames a file that must not be overwritten to the first free of name.bad, name.bad2, ...
fn set_aside(path: &Path) -> std::io::Result<()> {
    let free = (1..).map(|n| path.with_extension(if n == 1 { "bad".into() } else { format!("bad{n}") })).find(|p| !p.exists());
    std::fs::rename(path, free.unwrap_or_default())
}
/// The next word of a line as a value; numbers that are not finite count as damage.
fn next<T: FromStr>(words: &mut std::str::SplitWhitespace) -> Option<T> {
    words.next().filter(|w| !matches!(*w, "NaN" | "inf" | "-inf"))?.parse().ok()
}

/// One bar of one hand.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct BarRec {
    pub passes: u32,
    pub hit: u32,
    pub missed: u32,
    pub wrong: u32,
    pub ok: f32,       // recency-weighted accuracy of the passes, 0..=1
    pub abs_ms: f32,   // recency-weighted mean |timing error|
    pub lean_ms: f32,  // recency-weighted signed error
    pub hes: f32,      // wait mode: recency-weighted seconds needed per chord
    pub speed: f32,    // recency-weighted speed of the passes
    pub day: u32,      // day of the last pass (days since 1970-01-01, UTC)
    pub interval: u32, // days until it should be reviewed: 1, 2, 4 ... 32
    pub timed: bool,   // at least one pass was made without wait mode
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Progress {
    pub hash: u64,
    pub title: String,
    pub bars: Vec<[BarRec; 2]>, // [left, right] per bar
    pub notes: Vec<[u16; 2]>,   // notes per bar and hand, so mastery needs no Song
    pub best: f32,              // best whole-song accuracy, 0 = never finished
    pub takes: Vec<f32>,        // accuracy of the last three songs played to the end, oldest first
    pub completed: bool,        // played to the end with the song waiting for each note: every note is played, no percentage
    pub last_day: u32,          // 0 = never played
    pub last_speed: f32,
    pub last_left: bool, // hands practised last time
    pub last_right: bool,
    // Per bar and hand: clean plays still to come before the finger numbers shown after a mistake there go (0: none).
    pub unsure: Vec<[u8; 2]>,
    pub plan: Option<Plan>, // the last practice set up for this song (`mistakes` is not kept)
    pub dirty: bool, // changed since load / save
}
/// Clean plays of a bar, after a mistake in it, before its finger numbers go again.
pub const FINGERS_UNTIL: u8 = 3;
impl Progress {
    /// `dir/progress/<hash as 16 hex digits>.txt`; a fresh record if missing, unreadable or for another bar count.
    pub fn load(dir: &Path, song: &Song) -> Progress {
        let mut p = Progress { hash: song.hash, title: song.title.clone(), ..Default::default() };
        p.bars = vec![Default::default(); song.bars.len() - 1];
        p.notes = vec![[0; 2]; p.bars.len()];
        p.unsure = vec![[0; 2]; p.bars.len()];
        for n in &song.notes {
            let count = &mut p.notes[song.bar_at(n.t0)][n.hand as usize];
            *count = count.saturating_add(1);
        }
        if song.hash != 0
            && let Some(old) = std::fs::read_to_string(p.path(dir)).ok().and_then(|t| Progress::parse(&t))
            && old.bars.len() == p.bars.len()
        {
            return Progress { hash: p.hash, title: p.title, notes: p.notes, ..old };
        }
        p
    }
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join("progress").join(format!("{:016x}.txt", self.hash))
    }
    /// None if anything in it is damaged. Lines of unknown kinds are skipped. `notes` is left to the caller, who has the song.
    fn parse(text: &str) -> Option<Progress> {
        let mut p = Progress::default();
        let mut lines = text.lines();
        // "lexkeys-progress 1": the same format, written under the app's first name
        if !matches!(lines.next()?, "piano-progress 1" | "lexkeys-progress 1") {
            return None;
        }
        for line in lines {
            let mut w = line.split_whitespace();
            match w.next() {
                Some("song") => {
                    (p.best, p.last_day, p.last_speed) = (next(&mut w)?, next(&mut w)?, next(&mut w)?);
                    (p.last_left, p.last_right) = (next::<u8>(&mut w)? > 0, next::<u8>(&mut w)? > 0);
                }
                Some("takes") => p.takes = w.map(|t| t.parse().ok()).collect::<Option<_>>()?,
                Some("done") => p.completed = true,
                Some("bars") => {
                    p.bars = vec![Default::default(); next::<usize>(&mut w).filter(|n| *n < 1_000_000)?];
                    p.unsure = vec![[0; 2]; p.bars.len()];
                }
                Some("u") => {
                    let bar: usize = next(&mut w)?;
                    *p.unsure.get_mut(bar)? = [next::<u8>(&mut w)?.min(FINGERS_UNTIL), next::<u8>(&mut w)?.min(FINGERS_UNTIL)];
                }
                // a plan that does not fit the song is forgotten, not damage
                Some("plan") => {
                    let v: Vec<u32> = w.map(|x| x.parse().ok()).collect::<Option<_>>()?;
                    if let [from, to, start, goal, need] = v[..]
                        && from < to
                        && (to as usize) <= p.bars.len()
                        && (1..=crate::coach::MOST_NEED as u32).contains(&need)
                        && 0 < start
                        && start <= goal
                        && goal < 1000
                    {
                        p.plan = Some(Plan { from, to, start, goal, need: need as u8, mistakes: false });
                    }
                }
                Some("r") => {
                    let bar: usize = next(&mut w)?;
                    let hand = ["L", "R"].iter().position(|h| Some(*h) == w.clone().next())?;
                    w.next();
                    *p.bars.get_mut(bar)?.get_mut(hand)? = BarRec {
                        passes: next(&mut w)?,
                        hit: next(&mut w)?,
                        missed: next(&mut w)?,
                        wrong: next(&mut w)?,
                        ok: next(&mut w)?,
                        abs_ms: next(&mut w)?,
                        lean_ms: next(&mut w)?,
                        hes: next(&mut w)?,
                        speed: next(&mut w)?,
                        day: next(&mut w)?,
                        interval: next(&mut w)?,
                        timed: next::<u8>(&mut w)? > 0,
                    };
                }
                _ => {}
            }
        }
        (!p.bars.is_empty()).then_some(p)
    }
    fn text(&self) -> String {
        let mut s = format!("piano-progress 1\ntitle {}\n", self.title.replace(['\r', '\n'], " "));
        let (l, r) = (self.last_left as u8, self.last_right as u8);
        s += &format!("song {} {} {} {l} {r}\nbars {}\n", self.best, self.last_day, self.last_speed, self.bars.len());
        if !self.takes.is_empty() {
            s += &format!("takes {}\n", self.takes.iter().map(f32::to_string).collect::<Vec<_>>().join(" "));
        }
        if self.completed {
            s += "done\n";
        }
        // before the bars, so that a file cut short ends in lines that tell (a plan that does not fit is only dropped)
        if let Some(p) = self.plan {
            s += &format!("plan {} {} {} {} {}\n", p.from, p.to, p.start, p.goal, p.need);
        }
        for (i, n) in self.notes.iter().enumerate() {
            s += &format!("n {i} {} {}\n", n[0], n[1]);
        }
        for (i, bar) in self.bars.iter().enumerate() {
            for (r, hand) in bar.iter().zip(["L", "R"]).filter(|x| x.0.passes > 0) {
                s += &format!("r {i} {hand} {} {} {} {} {} {} ", r.passes, r.hit, r.missed, r.wrong, r.ok, r.abs_ms);
                s += &format!("{} {} {} {} {} {}\n", r.lean_ms, r.hes, r.speed, r.day, r.interval, r.timed as u8);
            }
        }
        for (i, [l, r]) in self.unsure.iter().enumerate().filter(|(_, u)| **u != [0, 0]) {
            s += &format!("u {i} {l} {r}\n");
        }
        s
    }
    fn passes(&self) -> u64 {
        self.bars.iter().flatten().map(|r| r.passes as u64).sum()
    }
    /// Writes a temporary file and renames it over the old one. Does nothing unless `dirty`.
    /// A file that cannot be read, or that knows more than this record does, is renamed to `.bad` first, never overwritten.
    pub fn save(&mut self, dir: &Path) -> std::io::Result<()> {
        if !self.dirty || self.hash == 0 {
            return Ok(());
        }
        let path = self.path(dir);
        std::fs::create_dir_all(dir.join("progress"))?;
        if path.exists() {
            let old = std::fs::read_to_string(&path).ok().and_then(|t| Progress::parse(&t));
            if old.is_none_or(|o| o.bars.len() != self.bars.len() || o.passes() > self.passes()) {
                set_aside(&path)?;
            }
        }
        write_safely(&path, self.text().as_bytes())?;
        self.dirty = false;
        Ok(())
    }
    /// One traversal of one bar by one hand. `hes`: seconds halted in the bar per note (0 outside wait mode).
    #[allow(clippy::too_many_arguments)]
    pub fn record(&mut self, bar: usize, hand: Hand, p: Pass, lean_ms: f32, hes: f32, speed: f32, wait: bool, today: u32) {
        let judged = p.hit + p.missed + p.wrong;
        let Some(r) = self.bars.get_mut(bar).map(|b| &mut b[hand as usize]).filter(|_| judged > 0) else { return };
        let acc = p.hit as f32 / judged as f32;
        let tf = (1.0 - (p.mean_abs_ms - 40.0) / 160.0).clamp(0.5, 1.0);
        let hf = (1.0 - (hes - 0.6) / 2.4).clamp(0.3, 1.0);
        let sf = (0.4 + 0.6 * speed).clamp(0.0, 1.0);
        // Wait mode proves the notes, not the rhythm.
        let q = acc * sf * if wait { 0.7 * hf } else { tf };
        let first = r.passes == 0;
        // Recency weighting; the first value of a kind counts in full.
        let lean_in = |old: &mut f32, new: f32, first: bool| *old += if first { new - *old } else { 0.4 * (new - *old) };
        lean_in(&mut r.ok, q, first);
        lean_in(&mut r.speed, speed, first);
        if wait {
            let new = r.hes == 0.0;
            lean_in(&mut r.hes, hes, new);
        } else {
            lean_in(&mut r.abs_ms, p.mean_abs_ms, !r.timed);
            lean_in(&mut r.lean_ms, lean_ms, !r.timed);
        }
        if first || q < 0.5 {
            r.interval = 1;
        } else if q >= 0.8 && today.saturating_sub(r.day) >= r.interval {
            r.interval = (2 * r.interval).min(32); // still known after a gap: ask again later
        }
        r.passes += 1;
        (r.hit, r.missed, r.wrong) = (r.hit + p.hit, r.missed + p.missed, r.wrong + p.wrong);
        r.day = today;
        r.timed |= !wait;
        // A wrong or missed note: perhaps the finger was unsure. Its numbers show here until the bar goes clean again.
        if let Some(u) = self.unsure.get_mut(bar).map(|u| &mut u[hand as usize]) {
            *u = if p.missed + p.wrong > 0 { FINGERS_UNTIL } else { u.saturating_sub(1) };
        }
        // Which hands were practised last, also when no song was played to its end.
        if self.last_day != today {
            (self.last_left, self.last_right) = (false, false);
        }
        *(if hand == Hand::Left { &mut self.last_left } else { &mut self.last_right }) = true;
        (self.last_day, self.last_speed, self.dirty) = (today, speed, true);
    }
    /// A whole song was played to its end.
    /// The song was played to the end. `wait`: it waited for each note, so every note was played and the accuracy
    /// says nothing: it only counts as completed, not among the best and the last takes.
    pub fn finished(&mut self, accuracy: f32, speed: f32, player: Player, today: u32, wait: bool) {
        if wait {
            self.completed = true;
        } else {
            self.best = self.best.max(accuracy);
            self.takes.push(accuracy);
            self.takes.drain(..self.takes.len().saturating_sub(3));
        }
        (self.last_day, self.last_speed, self.dirty) = (today, speed, true);
        (self.last_left, self.last_right) = (player.left, player.right);
    }
    /// Whether the finger numbers of `hand` show in `bar` because of a mistake there.
    pub fn unsure(&self, bar: usize, hand: Hand) -> bool {
        self.unsure.get(bar).is_some_and(|u| u[hand as usize] > 0)
    }
    /// Mastery of one bar for the hands selected in `player` (both when neither is).
    pub fn mastery(&self, bar: usize, player: Player, today: u32) -> Mastery {
        let both = player.left == player.right;
        let mut m = Mastery::Rest;
        for (h, selected) in [player.left || both, player.right || both].into_iter().enumerate() {
            if !selected || self.notes[bar][h] == 0 {
                continue;
            }
            let r = &self.bars[bar][h];
            if r.passes == 0 {
                return Mastery::New;
            }
            let days = today.saturating_sub(r.day) as f32;
            let known = r.ok * 0.5f32.powf(days / (4.0 * r.interval.max(1) as f32));
            m = Mastery::Known(known.min(m.level()));
        }
        m
    }
    pub fn all(&self, player: Player, today: u32) -> Vec<Mastery> {
        (0..self.bars.len()).map(|b| self.mastery(b, player, today)).collect()
    }
}
/// Opacity of a bar's falling notes for "fade out notes I already know".
pub fn fade(m: Mastery) -> f32 {
    match m {
        Mastery::Known(x) => ((0.95 - x) / 0.35).clamp(0.0, 1.0),
        _ => 1.0,
    }
}
/// Days since 1970-01-01 (UTC), from `std::time::SystemTime`.
pub fn today() -> u32 {
    std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| (d.as_secs() / 86400) as u32)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub attached: Attached,
    pub tag: NoteTag,
    pub fingering: Fingering,
    pub finger_mistakes: bool, // finger numbers also on the notes of bars where a mistake was made, until played clean
    pub fit: bool,
    pub fade: bool,
    pub count_in: bool,
    pub shared_audio: bool,
    pub on_open: OnOpen, // what a song does about waiting when it opens
    pub hear_other: bool, // the app plays the hand the person does not; off: that hand is silent
    pub follow: Follow,   // advanced mode: also follow dynamics and/or the pedal (never part of accuracy)
    // The player's soft and loud in raw velocities, learnt from their playing (`dynamics::Touch`), and how many notes
    // that rests on. 0 0 0: nothing learnt yet.
    pub touch_soft: u8,
    pub touch_loud: u8,
    pub touch_notes: u32,
    pub lang: Lang,
    pub names: Names,
    pub reading_level: u8,
    pub reading_streak: u8,
    pub reading_seed: u64,
    pub reading_bpm: u16,       // 0 = the level's own tempo
    pub reading_last: [f32; 3], // accuracy of the last three pieces, newest first; negative = none
}
impl Default for Settings {
    fn default() -> Settings {
        Settings {
            attached: Attached::All,
            tag: NoteTag::Name,
            fingering: Fingering::Moves,
            finger_mistakes: true,
            fit: false,
            fade: false,
            count_in: true,
            shared_audio: false,
            on_open: OnOpen::Ask,
            hear_other: true,
            follow: Follow::Nothing,
            touch_soft: 0,
            touch_loud: 0,
            touch_notes: 0,
            lang: Lang::system(),
            names: if Lang::system() == Lang::Es { Names::Solfege } else { Names::Letters },
            reading_level: 1,
            reading_streak: 0,
            reading_seed: 1,
            reading_bpm: 0,
            reading_last: [-1.0; 3],
        }
    }
}
/// Whether a song waits for the person's notes when it opens, or asks each time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnOpen {
    Ask,
    Wait,
    Keep,
}
/// What the advanced mode follows besides the notes. For training only: it never changes accuracy, kept results,
/// mastery or the coach.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Follow {
    #[default]
    Nothing,
    Dynamics,
    Pedal,
    Both,
}
impl Follow {
    pub const ALL: [Follow; 4] = [Follow::Nothing, Follow::Dynamics, Follow::Pedal, Follow::Both];
    pub fn dynamics(self) -> bool {
        matches!(self, Follow::Dynamics | Follow::Both)
    }
    pub fn pedal(self) -> bool {
        matches!(self, Follow::Pedal | Follow::Both)
    }
}
const FOLLOW: [(&str, Follow); 4] = [("nothing", Follow::Nothing), ("dynamics", Follow::Dynamics), ("pedal", Follow::Pedal), ("both", Follow::Both)];
const ON_OPEN: [(&str, OnOpen); 3] = [("ask", OnOpen::Ask), ("wait", OnOpen::Wait), ("keep", OnOpen::Keep)];
const ATTACHED: [(&str, Attached); 3] = [("all", Attached::All), ("left", Attached::Left), ("right", Attached::Right)];
const TAGS: [(&str, NoteTag); 3] = [("name", NoteTag::Name), ("finger", NoteTag::Finger), ("off", NoteTag::Off)];
const FINGERS: [(&str, Fingering); 3] = [("moves", Fingering::Moves), ("all", Fingering::All), ("off", Fingering::Off)];
const LANGS: [(&str, Lang); 2] = [("en", Lang::En), ("es", Lang::Es)];
const NAMES: [(&str, Names); 2] = [("letters", Names::Letters), ("solfege", Names::Solfege)];
fn word<T: PartialEq>(list: &[(&'static str, T)], value: &T) -> &'static str {
    list.iter().find(|x| x.1 == *value).map_or("", |x| x.0)
}
fn value<T: Copy>(list: &[(&str, T)], word: &str) -> Option<T> {
    list.iter().find(|x| x.0 == word).map(|x| x.1)
}
impl Settings {
    /// `dir/settings.txt`. Defaults: All, Name, Moves, finger numbers where mistakes were made, fit off, fade off, count-in on, shared off, ask on open, follow nothing, level 1;
    /// language from Windows, and Do Re Mi for Spanish, letters otherwise.
    pub fn load(dir: &Path) -> Settings {
        Settings::parse(&std::fs::read_to_string(dir.join("settings.txt")).unwrap_or_default())
    }
    /// `name value` lines. What is missing, unknown or damaged keeps its default.
    fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        fn put<T>(to: &mut T, v: Option<T>) {
            if let Some(v) = v {
                *to = v;
            }
        }
        for line in text.lines() {
            let (name, v) = line.split_once(' ').unwrap_or((line, ""));
            let (v, flag) = (v.trim(), v.trim().parse::<u8>().ok().map(|x| x > 0));
            match name {
                "attached" => put(&mut s.attached, value(&ATTACHED, v)),
                "tag" => put(&mut s.tag, value(&TAGS, v)),
                "fingering" => put(&mut s.fingering, value(&FINGERS, v)),
                "finger_mistakes" => put(&mut s.finger_mistakes, flag),
                "fit" => put(&mut s.fit, flag),
                "fade" => put(&mut s.fade, flag),
                "count_in" => put(&mut s.count_in, flag),
                "shared_audio" => put(&mut s.shared_audio, flag),
                "on_open" => put(&mut s.on_open, value(&ON_OPEN, v)),
                "hear_other" => put(&mut s.hear_other, flag),
                "follow" => put(&mut s.follow, value(&FOLLOW, v)),
                "touch_soft" => put(&mut s.touch_soft, v.parse().ok().filter(|&v| v <= 127)),
                "touch_loud" => put(&mut s.touch_loud, v.parse().ok().filter(|&v| v <= 127)),
                "touch_notes" => put(&mut s.touch_notes, v.parse().ok()),
                "lang" => put(&mut s.lang, value(&LANGS, v)),
                "names" => put(&mut s.names, value(&NAMES, v)),
                "reading_level" => put(&mut s.reading_level, v.parse().ok().filter(|l| (1..=8).contains(l))),
                "reading_streak" => put(&mut s.reading_streak, v.parse().ok()),
                "reading_seed" => put(&mut s.reading_seed, v.parse().ok()),
                "reading_bpm" => put(&mut s.reading_bpm, v.parse().ok()),
                "reading_last" => {
                    let mut w = v.split_whitespace();
                    s.reading_last = [0; 3].map(|_| next(&mut w).unwrap_or(-1.0));
                }
                _ => {}
            }
        }
        s
    }
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let path = dir.join("settings.txt");
        if path.exists() && std::fs::read_to_string(&path).is_err() {
            set_aside(&path)?;
        }
        let [a, b, c] = self.reading_last;
        let text = format!(
            "attached {}\ntag {}\nfingering {}\nfinger_mistakes {}\nfit {}\nfade {}\ncount_in {}\nshared_audio {}\non_open {}\nhear_other {}\nfollow {}\ntouch_soft {}\ntouch_loud {}\ntouch_notes {}\nlang {}\nnames {}\n\
             reading_level {}\nreading_streak {}\nreading_seed {}\nreading_bpm {}\nreading_last {a} {b} {c}\n",
            word(&ATTACHED, &self.attached),
            word(&TAGS, &self.tag),
            word(&FINGERS, &self.fingering),
            self.finger_mistakes as u8,
            self.fit as u8,
            self.fade as u8,
            self.count_in as u8,
            self.shared_audio as u8,
            word(&ON_OPEN, &self.on_open),
            self.hear_other as u8,
            word(&FOLLOW, &self.follow),
            self.touch_soft,
            self.touch_loud,
            self.touch_notes,
            word(&LANGS, &self.lang),
            word(&NAMES, &self.names),
            self.reading_level,
            self.reading_streak,
            self.reading_seed,
            self.reading_bpm,
        );
        write_safely(&path, text.as_bytes())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct NextUp {
    pub entry: usize,              // index into the library
    pub bars: Option<(u32, u32)>,  // from..to, exclusive; None = whole song
    pub speed: f32,
    pub left: bool,
    pub right: bool,
    pub shift: i8,
    pub text: String, // "Ode to Joy, bars 10 to 12, at ♩ = 65, an octave lower" / "Start here: Ode to Joy, right hand only, at ♩ = 60"
}
/// `titles[i]`, `bpms[i]` (its tempo as written) and `progress[i]` belong to library entry i. `fit(i, player)` = `song::fit` of that entry
/// (a closure, so this module and its tests need nothing from song.rs).
pub fn next_up(titles: &[String], bpms: &[f64], progress: &[Progress], fit: &dyn Fn(usize, Player) -> Fit, settings: &Settings, today: u32) -> Option<NextUp> {
    let (lo, hi) = settings.attached.range();
    let hands = |left: bool, right: bool| Player { left, right, lo, hi };
    // A list of short phrases, each one whole in every language.
    let suggest = |entry: usize, head: String, bars: Option<(u32, u32)>, speed: f32, p: Player, shift: i8| {
        let mut parts = vec![head];
        match bars {
            Some((a, b)) if b - a == 1 => parts.push(tf("next.bar", &[("bar", &b)])),
            Some((a, b)) => parts.push(tf("next.bars", &[("from", &(a + 1)), ("to", &b)])),
            None if p.left != p.right => parts.push(t(if p.left { "next.left_only" } else { "next.right_only" }).into()),
            None => {}
        }
        let tempo = tf("tempo.bpm", &[("bpm", &(bpms.get(entry).copied().unwrap_or(120.0) * speed as f64).round())]);
        parts.push(tf("next.tempo", &[("tempo", &tempo)]));
        if shift != 0 {
            parts.push(crate::song::octaves(shift).into());
        }
        Some(NextUp { entry, bars, speed, left: p.left, right: p.right, shift, text: parts.join(", ") })
    };
    let title = |key: &'static str, i: usize| tf(key, &[("title", &titles[i])]);
    // Moving a song by octaves is only on offer when that setting is on.
    let shift = |i: usize, p: Player| if settings.fit { fit(i, p).shift } else { 0 };
    let fits = |i: usize, p: Player| fit(i, p).outside == 0 && (settings.fit || fit(i, p).shift == 0);
    let (left, right, both) = (hands(true, false), hands(false, true), hands(true, true));

    if progress.iter().all(|p| p.last_day == 0) {
        let i = (0..titles.len()).find(|&i| fits(i, right));
        // Nothing fits as written: better a moved song than no suggestion.
        let i = i.or_else(|| (0..titles.len()).find(|&i| fit(i, right).outside == 0))?;
        return suggest(i, title("next.start", i), None, 0.6, right, fit(i, right).shift);
    }
    let last_hands = |p: &Progress| if p.last_left == p.last_right { both } else { hands(p.last_left, p.last_right) };
    // Finish what was started, then what is slipping away.
    let weak = progress.iter().enumerate().filter(|(_, p)| p.last_day > 0).filter_map(|(i, p)| {
        let m = p.all(last_hands(p), today);
        let (a, b) = weakest(&m, &[])?;
        let level = m[a as usize..b as usize].iter().map(|m| m.level()).sum::<f32>() / (b - a) as f32;
        let recent = today.saturating_sub(p.last_day) <= 7;
        Some((1.0 - level + if recent { 0.1 } else { 0.0 }, p.last_day, i, (a, b), level))
    });
    if let Some((_, _, i, bars, level)) = weak.max_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1))) {
        let p = last_hands(&progress[i]);
        return suggest(i, titles[i].clone(), Some(bars), start_speed(level), p, shift(i, p));
    }
    for i in (0..titles.len()).filter(|&i| progress[i].last_day == 0) {
        if let Some(p) = [both, right, left].into_iter().find(|&p| fits(i, p)) {
            return suggest(i, title("next.new", i), None, 0.6, p, shift(i, p));
        }
    }
    let i = (0..titles.len()).filter(|&i| progress[i].last_day > 0).min_by_key(|&i| progress[i].last_day)?;
    let p = last_hands(&progress[i]);
    let text = title("next.again", i);
    suggest(i, String::new(), None, progress[i].last_speed, p, shift(i, p)).map(|n| NextUp { text, ..n })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song;

    const BOTH: Player = Player { left: true, right: true, lo: 21, hi: 108 };
    const RIGHT: Player = Player { left: false, ..BOTH };
    const CLEAN: Pass = Pass { hit: 10, missed: 0, wrong: 0, mean_abs_ms: 40.0, hes: 0.0 };
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("piano-learning-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn history_survives() {
        let dir = folder("progress");
        let ode = &song::builtin()[0];
        let mut p = Progress::load(&dir, ode);
        assert_eq!((p.bars.len(), p.notes[7], p.dirty), (16, [2, 3], false));
        p.save(&dir).unwrap();
        assert!(!p.path(&dir).exists()); // nothing to save
        p.record(3, Hand::Right, Pass { hit: 7, missed: 1, wrong: 2, mean_abs_ms: 33.3, hes: 0.0 }, -12.7, 0.0, 0.65, false, 20000);
        p.record(3, Hand::Left, CLEAN, 0.0, 1.1, 0.8, true, 20001);
        p.finished(0.87, 0.9, RIGHT, 20001, false);
        p.finished(1.0, 0.5, RIGHT, 20001, true);
        assert_eq!((p.best, p.takes.len(), p.completed), (0.87, 1, true)); // waited for: no percentage kept
        p.plan = Some(Plan { from: 9, to: 12, start: 55, goal: 100, need: 4, mistakes: false });
        assert!(p.unsure(3, Hand::Right) && !p.unsure(3, Hand::Left)); // the right hand went wrong in bar 4
        p.save(&dir).unwrap();
        assert_eq!((Progress::load(&dir, ode), p.dirty), (p.clone(), false));

        let path = p.path(&dir);
        let bad = |n: &str| std::fs::read_to_string(path.with_extension(n)).unwrap();
        let good = std::fs::read_to_string(&path).unwrap();
        assert!(Progress::parse(&good.replace("\nbars", "\nfuture stuff\nbars")).is_some());
        // a plan that does not fit the song is forgotten; the rest is kept
        for odd in ["plan 9 12 55 100 0", "plan 12 9 55 100 4", "plan 9 99 55 100 4", "plan 9 12 100 55 4"] {
            assert_eq!(Progress::parse(&good.replace("plan 9 12 55 100 4", odd)).map(|p| (p.plan, p.bars.len())), Some((None, 16)));
        }
        for damage in [good.replace("33.3", "NaN"), good.replace("33.3", "x"), good.replace("r 3 R", "r 16 R"), good[..good.len() - 12].into()] {
            assert_eq!(Progress::parse(&damage), None);
        }
        // a damaged file: start afresh, but keep it
        std::fs::write(&path, &good[..good.len() - 12]).unwrap();
        let mut fresh = Progress::load(&dir, ode);
        assert_eq!((fresh.last_day, fresh.passes()), (0, 0));
        fresh.record(0, Hand::Right, CLEAN, 0.0, 0.0, 1.0, false, 20002);
        fresh.save(&dir).unwrap();
        assert_eq!(bad("bad"), good[..good.len() - 12]);
        assert_eq!(Progress::load(&dir, ode), fresh);
        // a good file that could not be read for a moment knows more than the new record
        std::fs::write(&path, &good).unwrap();
        fresh.dirty = true;
        fresh.save(&dir).unwrap();
        assert_eq!(bad("bad2"), good);
        // saving fails: the old file is still there and the record still wants saving
        let before = std::fs::read_to_string(&path).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        fresh.record(0, Hand::Right, CLEAN, 0.0, 0.0, 1.0, false, 20002);
        assert!(fresh.save(&dir).is_err() && fresh.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // a replayed take leaves no trace
        let take = song::with_take(ode, &song::Take::default(), BOTH);
        let mut p = Progress::load(&dir, &take);
        p.dirty = true;
        p.save(&dir).unwrap();
        assert!(!p.path(&dir).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn recording_and_forgetting() {
        let ode = &song::builtin()[0];
        let mut p = Progress::load(Path::new("no such folder"), ode);
        let mut rec = |pass, hes, speed, wait, day| {
            p.record(0, Hand::Right, pass, 10.0, hes, speed, wait, day);
            p.clone()
        };
        let r = |p: &Progress| p.bars[0][1];
        let p1 = rec(CLEAN, 0.0, 0.5, false, 100);
        assert!(near(r(&p1).ok, 0.7) && r(&p1).interval == 1 && r(&p1).timed);
        let p2 = rec(CLEAN, 0.0, 1.0, false, 100);
        assert!(near(r(&p2).ok, 0.82) && r(&p2).interval == 1); // the same day proves nothing
        let p3 = rec(Pass { hit: 8, missed: 1, wrong: 1, mean_abs_ms: 120.0, hes: 0.0 }, 0.0, 1.0, false, 101);
        assert!(near(r(&p3).ok, 0.82 + 0.4 * (0.4 - 0.82)) && near(r(&p3).abs_ms, 72.0) && near(r(&p3).speed, 0.5 + 0.2 + 0.4 * 0.3));
        let p4 = rec(CLEAN, 0.0, 1.0, false, 102);
        assert_eq!((r(&p4).interval, r(&p4).passes, r(&p4).hit), (2, 4, 38));
        assert_eq!(r(&rec(CLEAN, 0.0, 1.0, false, 103)).interval, 2);
        assert_eq!(r(&rec(CLEAN, 0.0, 1.0, false, 105)).interval, 4);
        // nothing judged: nothing recorded
        assert_eq!(r(&rec(Pass::default(), 0.0, 1.0, false, 106)).passes, 6);
        // a wrong or missed note shows the finger numbers of that hand there, until three clean plays of the bar
        let unsure = |p: &Progress| (p.unsure(0, Hand::Right), p.unsure[0][1]);
        assert_eq!((unsure(&p2), unsure(&p3), unsure(&p4)), ((false, 0), (true, FINGERS_UNTIL), (true, 2)));

        // wait mode never proves more than 0.7
        p.record(0, Hand::Left, CLEAN, 0.0, 0.2, 1.0, true, 105);
        assert!(near(p.bars[0][0].ok, 0.7) && !p.bars[0][0].timed);
        let known = |player, day| p.mastery(0, player, day).level();
        assert!(near(known(BOTH, 105), 0.7) && known(RIGHT, 105) > 0.8);
        assert!(near(known(RIGHT, 105 + 16), known(RIGHT, 105) / 2.0)); // half-life: four intervals of four days
        assert_eq!((p.mastery(1, BOTH, 105), p.mastery(0, RIGHT, 0)), (Mastery::New, Mastery::Known(p.bars[0][1].ok)));
        p.notes[1] = [0, 0];
        assert_eq!(p.all(BOTH, 105)[1], Mastery::Rest);

        let mut q = Progress::load(Path::new("no such folder"), ode);
        let mut rec = |pass| {
            q.record(0, Hand::Right, pass, 10.0, 0.0, 1.0, false, 107);
            (q.unsure(0, Hand::Right), q.unsure[0][1])
        };
        assert_eq!(rec(Pass { hit: 9, missed: 0, wrong: 1, ..CLEAN }), (true, FINGERS_UNTIL));
        assert_eq!([rec(CLEAN), rec(CLEAN), rec(Pass::default()), rec(CLEAN)], [(true, 2), (true, 1), (true, 1), (false, 0)]);
        assert!(!q.unsure(0, Hand::Left) && !q.unsure(99, Hand::Right));

        assert_eq!([Mastery::Rest, Mastery::New, Mastery::Known(0.6), Mastery::Known(0.95), Mastery::Known(1.0)].map(fade).map(|f| (f * 100.0).round()), [100.0, 100.0, 100.0, 0.0, 0.0]);
    }
    #[test]
    fn settings_file() {
        let dir = folder("settings");
        assert_eq!(Settings::load(&dir), Settings::default());
        let s = Settings { attached: Attached::Left, tag: NoteTag::Finger, lang: Lang::Es, names: Names::Letters, fingering: Fingering::All, finger_mistakes: false, fit: true, count_in: false, on_open: OnOpen::Keep, hear_other: false, follow: Follow::Pedal, touch_soft: 10, touch_loud: 73, touch_notes: 412, reading_level: 8, reading_seed: u64::MAX, reading_last: [0.91, 0.5, -1.0], ..Settings::default() };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        assert_eq!(Settings::parse("tag finger\nfit maybe\nreading_level 99\nnonsense\n"), Settings { tag: NoteTag::Finger, ..Settings::default() });
        // not text at all: kept aside
        std::fs::write(dir.join("settings.txt"), [0xFF, 0xFE, 0]).unwrap();
        s.save(&dir).unwrap();
        assert_eq!((Settings::load(&dir), std::fs::read(dir.join("settings.bad")).unwrap()), (s, vec![0xFF, 0xFE, 0]));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn next_suggestion() {
        crate::text::with(Lang::En, Names::Letters, next_suggestion_in_english);
        crate::text::with(Lang::Es, Names::Solfege, || {
            let songs = song::builtin();
            let titles: Vec<String> = songs.iter().map(|s| song::title(s).into()).collect();
            let progress: Vec<Progress> = songs.iter().map(|s| Progress::load(Path::new("no such folder"), s)).collect();
            let set = Settings { attached: Attached::Right, ..Settings::default() };
            let bpms: Vec<f64> = songs.iter().map(song::base_bpm).collect();
            let n = next_up(&titles, &bpms, &progress, &|i, p| song::fit(&songs[i], p), &set, 1000).unwrap();
            assert_eq!(n.text, "Empieza por aquí: Himno a la alegría, solo mano derecha, a ♩ = 60, una octava más arriba");
        });
    }
    fn next_suggestion_in_english() {
        let songs = song::builtin();
        let titles: Vec<String> = songs.iter().map(|s| s.title.clone()).collect();
        let mut progress: Vec<Progress> = songs.iter().map(|s| Progress::load(Path::new("no such folder"), s)).collect();
        let fit = |i: usize, p: Player| song::fit(&songs[i], p);
        let mut set = Settings::default();
        let bpms: Vec<f64> = songs.iter().map(song::base_bpm).collect();
        let next = |p: &[Progress], s: &Settings| next_up(&titles, &bpms, p, &fit, s, 1000).unwrap();
        // 1. first run, also with half a piano
        let n = next(&progress, &set);
        assert_eq!((&*n.text, n.entry, n.left, n.right, n.bars), ("Start here: Ode to Joy, right hand only, at ♩ = 60", 0, false, true, None));
        set.attached = Attached::Left;
        assert_eq!(next(&progress, &set).text, "Start here: Ode to Joy, right hand only, at ♩ = 60, an octave lower");
        set.attached = Attached::Right;
        assert_eq!(next(&progress, &set).text, "Start here: Ode to Joy, right hand only, at ♩ = 60, an octave higher");
        // 2. bars 10 to 12 of a song known otherwise
        (set.attached, set.fit) = (Attached::Left, true);
        let know = |p: &mut Progress, ok: &dyn Fn(usize) -> f32| {
            for (i, b) in p.bars.iter_mut().enumerate() {
                *b = [BarRec { passes: 1, ok: ok(i), day: 1000, interval: 32, ..Default::default() }; 2];
            }
            (p.last_day, p.last_speed) = (1000, 0.8);
        };
        know(&mut progress[0], &|i| if (9..12).contains(&i) { 0.4 } else { 0.9 });
        let n = next(&progress, &set);
        assert_eq!((&*n.text, n.bars, n.left && n.right), ("Ode to Joy, bars 10 to 12, at ♩ = 65, an octave lower", Some((9, 12)), true));
        // the weaker passage wins, unless the other song is the one being worked on
        know(&mut progress[1], &|i| if i == 4 { 0.35 } else { 0.9 });
        assert_eq!(next(&progress, &set).text, "Prelude in C, bar 5, at ♩ = 43");
        progress[1].last_day = 900;
        assert_eq!(next(&progress, &set).entry, 0);
        // 3. nothing weak, nothing new: the one played longest ago, again
        know(&mut progress[0], &|_| 0.9);
        know(&mut progress[1], &|_| 0.9);
        progress[1].last_day = 999;
        let n = next(&progress, &set);
        assert_eq!((&*n.text, n.speed, n.bars), ("Play it again: Prelude in C", 0.8, None));
        // 4. nothing weak: something new, with the hand that fits
        progress[1] = Progress::load(Path::new("no such folder"), &songs[1]);
        assert_eq!(next(&progress, &set).text, "New: Prelude in C, right hand only, at ♩ = 40, two octaves lower");
        assert_eq!(next_up(&[], &[], &[], &fit, &set, 1000), None);
    }
}

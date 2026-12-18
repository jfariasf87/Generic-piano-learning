//! `console --shot out.png [options]`: renders one state of the app to a picture. No window, no sound, no MIDI, nothing saved.
//!   --size 1440x900  --scale 1.5
//!   --screen library|player|review|reading|free
//!   --song <file.mid>|builtin:<index>|reading:<seed>:<level>
//!   --view falling|both|score   --hands both|left|right|listen   --attached all|left|right   --keys crop|full
//!   --tag name|finger|off   --fingering off|moves|all   --fade   --fit   --settings   --ask (the question on opening)
//!   --listening      with --at: the Listen button is playing the song
//!   --lang en|es       (default en)   --names letters|solfege   (default: Do Re Mi for es, letters for en)
//!   --at <seconds>     playing at this position; without it the song stands ready at the start
//!   --paused           with --at: paused there       --speed 0.8
//!   --count <beats>    this many beats before the position, counting in
//!   --wait, --stuck    waiting for the next chord; --stuck: for more than 2 s
//!   --coach, --loop 9-12, --lost
//!   --plan 3-6,55,80,3 practising bars 3 to 6 from ♩ = 55 up to ♩ = 80, 3 clean plays a tempo (the metronome on)
//!   --setup            the practice panel open (with --plan: while practising)
//!   --unsure 10-12     mistakes were made in these bars lately: their finger numbers show (unless --no-mistake-fingers)
//!   --screen reading   with --song reading:<seed>:<level>, the options above, and --end: the piece is over
//!   --demo             made-up results so far and knowledge of the bars
//!   --down 60,64,67    keys held down
//!   --pedal up|down    a pedal was seen; it is up or down now
//!   --follow nothing|dynamics|pedal|both   what the advanced mode also follows (default nothing)
//!   --foot clean|late|early|none   with --follow pedal: how the foot went at every change of the written pedal, up to
//!                      --at (player: three late changes give the live hint) or over the whole take (review);
//!                      none: no pedal was seen (with --pedal up: seen, but never pressed)
//!   --touch clean|flat|covered|nocresc   with --follow dynamics: how hard the notes that were hit were struck (review,
//!                      or up to --at): as written, all alike, the left hand as loud as the melody, or no crescendo
//!   --range 20-90      the player's learnt soft and loud in raw velocities (default 20-90; 10-16: keys that hardly
//!                      tell soft from loud)   --level 3.2   the meter's dot (pp = 0 ... ff = 5) while playing
//!   --take weak|clean|rush|none   review: what the person played   --partial: not kept (taken over midway)
//!   --songs <n>        library: this many more songs, some of them played
//!   --again            library: everything is known well, last played long ago
//!   --drop <file>      a file dropped on the window     --say "text"   a message
//!   --trail            free play: the last two seconds before the held keys
//!   --wheel <notches>  --click 700,30;80,30   clicks one after the other
//!   --mouse 700,30     the mouse just moved here
//!   --time <frames>    also prints the mean CPU time of a frame
use crate::audio::{FootEv, HALTED, LOADED, LiveEv, PLAYING, Res};
use crate::gfx::{Gfx, pt};
use crate::model::*;
use crate::pedal::{self, Foot, Hit};
use crate::practice::{Mark, Wrong};
use crate::progress::{BarRec, Follow, Progress, Settings};
use crate::song::{Entry, TakeEv};
use crate::ui::player::{Phase, Session, View};
use crate::ui::widgets::Key;
use crate::ui::{App, GROUND, Input, Screen, reading as sight};
use crate::text::{Lang, Names};
use crate::{progress, reading, song};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const LEVELS: [f32; 16] = [0.9, 0.95, 0.8, 0.6, 0.9, 0.9, 0.85, 0.7, 0.45, 0.15, 0.2, 0.1, 0.75, 0.6, 0.4, 0.35];

pub fn run(args: &[String]) -> Res<()> {
    let (out, rest) = args.split_first().ok_or("--shot needs a file name")?;
    let value = |name: &str| rest.iter().position(|a| a == name).and_then(|i| rest.get(i + 1)).map(String::as_str);
    let flag = |name: &str| rest.iter().any(|a| a == name);
    let number = |name: &str| value(name).map(str::parse::<f64>).transpose();
    let pair = |name: &str, sep: char| value(name).map(|v| v.split_once(sep).and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?))).ok_or(format!("{name}: two numbers with {sep:?} between"))).transpose();

    let mut settings = Settings::load(Path::new("no such folder"));
    settings.attached = match value("--attached") { Some("left") => Attached::Left, Some("right") => Attached::Right, _ => Attached::All };
    settings.tag = match value("--tag") { Some("finger") => NoteTag::Finger, Some("off") => NoteTag::Off, _ => NoteTag::Name };
    settings.fingering = match value("--fingering") { Some("off") => Fingering::Off, Some("all") => Fingering::All, _ => Fingering::Moves };
    (settings.fade, settings.fit, settings.finger_mistakes) = (flag("--fade"), flag("--fit"), !flag("--no-mistake-fingers"));
    settings.follow = match value("--follow") {
        None | Some("nothing") => Follow::Nothing,
        Some("dynamics") => Follow::Dynamics,
        Some("pedal") => Follow::Pedal,
        Some("both") => Follow::Both,
        Some(_) => return Err("--follow: nothing, dynamics, pedal or both".into()),
    };
    settings.lang = match value("--lang") { Some(code) => Lang::from_code(code).ok_or("--lang: en or es")?, None => Lang::En };
    settings.names = match value("--names") {
        Some("letters") => Names::Letters,
        Some("solfege") => Names::Solfege,
        Some(_) => return Err("--names: letters or solfege".into()),
        None if settings.lang == Lang::Es => Names::Solfege,
        None => Names::Letters,
    };

    let mut library: Vec<Entry> = song::builtin().into_iter().map(|s| Entry { song: s.into(), path: None }).collect();
    let pick = match value("--song").map(|v| v.split(':').collect::<Vec<_>>()).as_deref() {
        None => 0,
        Some(["builtin", i]) => i.parse()?,
        Some(["reading", seed, level]) => {
            let draft = reading::generate(seed.parse()?, level.parse()?, settings.attached.range());
            library.push(Entry { song: song::build(&draft).into(), path: None });
            library.len() - 1
        }
        Some(_) => {
            let path = PathBuf::from(value("--song").unwrap());
            library.push(Entry { song: song::load(&path)?.into(), path: Some(path) });
            library.len() - 1
        }
    };
    for i in 0..number("--songs")?.unwrap_or(0.0) as u64 {
        const NAMES: [&str; 12] = ["Amazing Grace", "Autumn Evening", "Canon in D", "Clair de lune", "Gymnopédie No. 1", "Invention No. 4 in D minor", "Minuet in G", "Moonlight Sonata, first movement", "Nocturne in E flat, Op. 9 No. 2", "Rondo alla turca", "The Entertainer", "Twinkle, Twinkle, Little Star"];
        let mut draft = reading::generate(i + 3, 1 + (i * 5 % 8) as u8, (21, 108));
        let part = draft.notes.clone();
        let len = part.iter().map(|n| n.tick1).max().unwrap_or(0).next_multiple_of(1920);
        for k in 1..1 + i as u32 % 9 {
            draft.notes.extend(part.iter().map(|n| DraftNote { tick0: n.tick0 + k * len, tick1: n.tick1 + k * len, ..*n }));
        }
        draft.title = NAMES[i as usize % 12].into();
        let path = PathBuf::from(format!("{}.mid", draft.title.to_lowercase().replace([',', '.'], "")));
        library.push(Entry { song: song::build(&draft).into(), path: Some(path) });
    }
    let mut known: Vec<Progress> = library.iter().map(|e| Progress::load(Path::new("no such folder"), &e.song)).collect();
    if flag("--demo") {
        for (i, bar) in known[pick].bars.iter_mut().enumerate() {
            *bar = [BarRec { passes: 3, hit: 20, ok: LEVELS[i % 16], speed: 0.8, day: progress::today(), interval: 1, timed: true, ..Default::default() }; 2];
        }
        (known[pick].best, known[pick].last_day, known[pick].last_speed, known[pick].last_left, known[pick].last_right) = (0.92, progress::today(), 0.8, true, true);
    }

    for (i, p) in known.iter_mut().enumerate().skip(2).filter(|(i, _)| flag("--songs") && i % 3 != 2) {
        (p.best, p.last_day, p.last_speed) = (if i % 4 == 1 { 0.0 } else { 0.97 - 0.031 * (i % 9) as f32 }, progress::today() - i as u32, 0.8);
        p.bars.fill([BarRec { passes: 3, hit: 20, ok: 0.95, speed: 0.8, day: progress::today(), interval: 32, timed: true, ..Default::default() }; 2]);
    }
    if let Some((a, b)) = pair("--unsure", '-')? {
        for u in known[pick].unsure.iter_mut().take(b as usize).skip(a as usize - 1) {
            *u = [progress::FINGERS_UNTIL; 2];
        }
    }
    if flag("--again") {
        for (i, p) in known.iter_mut().enumerate() {
            (p.best, p.last_day, p.last_speed) = (0.96, progress::today() - 12 - i as u32, 0.9);
            p.bars.fill([BarRec { passes: 9, hit: 20, ok: 0.95, speed: 0.9, day: progress::today(), interval: 32, timed: true, ..Default::default() }; 2]);
        }
    }

    let mut app = App::new(None, library, known, settings, PathBuf::new());
    app.kbd = true;
    let (soft, loud) = pair("--range", '-')?.unwrap_or((20.0, 90.0));
    app.touch = crate::dynamics::Touch::seeded(soft as u8, loud as u8, 400);
    app.pedal_seen = value("--foot").is_some_and(|f| f != "none"); // before the song starts: nothing to ask
    app.screen = match value("--screen") { Some("library") => Screen::Library, Some("review") => Screen::Review, Some("free") => Screen::Free, Some("reading") => Screen::Reading, _ => Screen::Player };
    app.panel = flag("--settings");
    if matches!(app.screen, Screen::Player | Screen::Review | Screen::Reading) {
        let reading = app.screen == Screen::Reading;
        let mut s = if reading {
            if let Some((seed, level)) = value("--song").and_then(|v| v.strip_prefix("reading:")?.split_once(':')) {
                (app.settings.reading_seed, app.settings.reading_level) = (seed.parse()?, level.parse()?);
            }
            app.settings.reading_last = [0.91, 0.95, 0.88];
            sight::open(&mut app);
            app.player.take().unwrap()
        } else {
            Session::new(app.library[pick].song.clone(), Some(pick), app.progress[pick].clone())
        };
        s.view = match value("--view") { Some("falling") => View::Falling, Some("score") => View::Score, _ => View::Both };
        (s.left, s.right) = match value("--hands") { Some("left") => (true, false), Some("right") => (false, true), Some("listen") => (false, false), _ => (true, true) };
        s.all_keys = value("--keys") == Some("full");
        s.wait = flag("--wait") || flag("--stuck");
        s.asking = flag("--ask");
        s.load(&mut app);
        s.set_speed(&mut app, number("--speed")?.unwrap_or(1.0) as f32);
        if flag("--coach") {
            s.toggle_coach(&mut app);
        }
        if let Some((a, b)) = pair("--loop", '-')? {
            s.set_region(&mut app, Some((a as u32 - 1, b as u32)));
        }
        if let Some(v) = value("--plan") {
            let n: Vec<u32> = v.split([',', '-']).map(str::parse).collect::<Result<_, _>>().map_err(|_| "--plan: 3-6,55,80,3")?;
            let [from, to, start, goal, need] = n[..] else { return Err("--plan: 3-6,55,80,3".into()) };
            s.practise(&mut app, crate::coach::Plan { from: from - 1, to, start, goal, need: need as u8, mistakes: false });
        }
        if flag("--setup") {
            (s.setup, s.plan) = (true, Some(s.draft()));
        }
        if let Some(at) = number("--at")? {
            s.seek(&mut app, at);
            if flag("--listening") {
                s.listen(&mut app);
            } else if !flag("--paused") {
                s.toggle(&mut app);
            }
            app.snap.flags = PLAYING | LOADED;
            if s.wait {
                s.pos = s.song.notes.iter().map(|n| n.t0).find(|&t| t >= at).unwrap_or(at);
                app.snap.flags |= HALTED;
            }
            if let Some(beats) = number("--count")? {
                s.count_to = s.pos;
                s.pos -= beats * s.song.tempo[0].us_per_quarter as f64 * 1e-6;
            }
            if flag("--demo") {
                for (i, n) in s.song.notes.iter().enumerate().filter(|(_, n)| n.t0 < s.pos) {
                    if s.practice.marks[i] == Mark::Pending {
                        s.practice.marks[i] = if i % 5 == 4 { Mark::Missed } else if i % 3 == 2 { Mark::Hit(120) } else { Mark::Hit(0) };
                    }
                    if i == 7 {
                        s.practice.wrong.push(Wrong { key: n.key + 1, pos: n.t0, octave: false });
                    }
                }
            }
        }
        if flag("--end") {
            s.practice.advance(&s.song, f64::INFINITY);
            s.pos = s.song.len;
            s.phase = Phase::Ended { since: 0.0 };
        }
        if let Some(how) = value("--foot") {
            let until = if app.screen == Screen::Review { f64::INFINITY } else { s.pos };
            s.pedal_from = 0.0; // as if played from the start
            foot(&mut s, how, until)?;
        }
        if app.screen == Screen::Review {
            perform(&mut s, value("--take").unwrap_or("weak"));
            let sum = s.practice.summary();
            s.kept = sum.hit + sum.wrong > 0 && !flag("--partial"); // a take with nothing played is not kept
            s.progress.takes = [0.84, 0.92].into_iter().chain(s.kept.then_some(sum.accuracy)).collect();
        }
        if let Some(how) = value("--touch") {
            touch(&mut s, how, app.range())?;
        }
        if let Some(level) = number("--level")? {
            s.set_level(level as f32);
        }
        if flag("--lost") {
            s.ready(&mut app, Phase::Lost);
            app.kbd = false;
        }
        app.player = Some(s);
    }
    let pos = app.player.as_ref().map_or(0.0, |s| s.pos);
    for key in value("--down").into_iter().flat_map(|v| v.split(',')) {
        let key = key.parse()?;
        app.live.push(LiveEv { key, vel: 80, on: true, piano: true, raw: 0, pos, t: if flag("--trail") { 7_800_000 } else { 0 }, halted: false });
    }

    match value("--pedal") {
        Some(state @ ("up" | "down")) => app.foot.push(FootEv { down: state == "down", pos, t: 0, halted: false }),
        Some(_) => return Err("--pedal: up or down".into()),
        None => {}
    }

    if flag("--trail") {
        // a ii V I, then the held keys
        for (i, chord) in [[38u8, 57, 60, 65, 72], [43, 55, 59, 65, 74], [48, 55, 59, 64, 76]].iter().enumerate() {
            for (j, &key) in chord.iter().enumerate() {
                let (from, to) = (-1.0 + 0.6 * i as f64 + 0.02 * j as f64, -0.5 + 0.6 * i as f64 - 0.1 * (j % 3) as f64);
                for (t, on) in [(from, true), (to, false)] {
                    app.live.push(LiveEv { key, vel: 80, on, piano: true, raw: 0, pos: 0.0, t: (t * 1e7) as i64, halted: false });
                }
            }
        }
        app.live.sort_by_key(|e| e.t);
    }
    if let Some(m) = value("--say") {
        app.say(m, 9.0);
    }

    let (w, h) = pair("--size", 'x')?.unwrap_or((1440.0, 900.0));
    let mut g = Gfx::offscreen(w, h, number("--scale")?.unwrap_or(1.5) as f32)?;
    let mut input = Input { mouse: pt(-1.0, -1.0), press_at: pt(-1.0, -1.0), ..Default::default() };
    if let Some((x, y)) = pair("--mouse", ',')? {
        (input.mouse, input.moved) = (pt(x, y), true);
    }
    let still = input.clone();
    for c in value("--click").into_iter().flat_map(|v| v.split(';')) {
        let (x, y) = c.split_once(',').ok_or("--click: x,y;x,y")?;
        let at = pt(x.parse()?, y.parse()?);
        for (down, pressed, released) in [(true, true, false), (false, false, true)] {
            g.begin(GROUND);
            app.frame(&mut g, &Input { mouse: at, press_at: at, down, pressed, released, ..Default::default() }, 0.0, 0.005);
            g.end()?;
        }
    }
    if let Some(n) = number("--wheel")? {
        input.wheel = n as f32;
    }
    input.dropped.extend(value("--drop").map(PathBuf::from));
    if let Some(vk) = number("--key")? {
        input.keys.push(Key { vk: vk as u32, scan: 0, down: true });
    }
    // The first frame takes the events in, the second shows everything after it has come to rest.
    let rest = if flag("--stuck") { [0.0, 2.5, 4.0] } else { [0.0, 0.8, 1.2] };
    for t in rest {
        g.begin(GROUND);
        app.frame(&mut g, &input, t, 0.005);
        g.end()?;
        input = still.clone();
    }
    if let Some(n) = number("--time")? {
        let start = std::time::Instant::now();
        for _ in 0..n as u32 {
            g.begin(GROUND);
            app.frame(&mut g, &input, rest[2], 0.005);
            g.end()?;
        }
        println!("{:.3} ms per frame", start.elapsed().as_secs_f64() * 1000.0 / n);
    }
    std::fs::write(out, g.png()?)?;
    Ok(())
}

/// `--foot`: the sustain pedal as a player might press it, up to song second `until`: down with the first note, then
/// at every written change a lift and a press this many real seconds after the new chord.
fn foot(s: &mut Session, how: &str, until: f64) -> Res<()> {
    let (up, down) = match how {
        "clean" => (0.03, 0.15),
        "late" => (0.30, 0.40),
        "early" => (-0.15, 0.10),
        "none" => return Ok(()),
        _ => return Err("--foot: clean, late, early or none".into()),
    };
    let speed = s.speed as f64;
    let mut feet = vec![(true, 0.01 * speed)];
    for c in pedal::changes(&s.song) {
        feet.extend([(false, c.up + up * speed), (true, c.up + down * speed)]);
    }
    let wait = s.wait;
    s.feet.extend(feet.into_iter().filter(|f| f.1 < until).map(|(down, pos)| Foot { down, pos, t: pos / speed, halted: wait }));
    Ok(())
}

/// `--touch`: the raw velocity of every note hit before the position, as a player in `range` might strike it.
fn touch(s: &mut Session, how: &str, range: crate::dynamics::Range) -> Res<()> {
    use crate::dynamics::{self, Touched};
    if !["clean", "flat", "covered", "nocresc"].contains(&how) {
        return Err("--touch: clean, flat, covered or nocresc".into());
    }
    let song = Arc::clone(&s.song);
    let raw = |step: f32| (range.soft as f32 + step / 5.0 * (range.loud as f32 - range.soft as f32)).round().clamp(1.0, 127.0) as u8;
    for (i, n) in song.notes.iter().enumerate().filter(|(i, n)| n.t0 < s.pos && matches!(s.practice.marks[*i], Mark::Hit(_))) {
        let written = dynamics::step(n.vel as f32); // the marks, the hands' balance and the hairpins, as written
        let noise = [0.0, 0.25, -0.2, 0.1, -0.15][i % 5];
        let step = match how {
            "flat" => 2.5,
            "covered" if n.hand == Hand::Left => written + 1.3,
            "nocresc" => {
                let start = song.hairpins.iter().find(|h| (h.tick0..h.tick1).contains(&n.tick0)).map(|h| h.tick0);
                let before = start.and_then(|t| song.notes.iter().find(|m| m.tick0 >= t && m.hand == n.hand));
                before.map_or(written, |m| dynamics::step(m.vel as f32))
            }
            _ => written,
        };
        s.touches.push(Touched { note: i as NoteId, raw: raw(step + noise) });
    }
    s.keyed = true;
    Ok(())
}

/// Plays the whole song the way a person might, through the real grading.
fn perform(s: &mut Session, how: &str) {
    let song = Arc::clone(&s.song);
    let mut seed = 7u32;
    let mut chance = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16 & 0x7FFF) as f64 / 32768.0
    };
    let mut presses = vec![];
    for (i, n) in song.notes.iter().enumerate().filter(|(i, _)| s.practice.marks[*i] == Mark::Pending) {
        let bar = song.bar_at(n.t0);
        let weak = how == "weak" && (9..12).contains(&bar);
        let (luck, noise) = (chance(), (chance() + chance() - 1.0) * if weak { 110.0 } else { 45.0 });
        let lean = match how {
            "weak" => -62.0,
            "rush" if (4..6).contains(&bar) => 150.0 - (n.t0 - song.bars[4].t) * 70.0,
            _ => -8.0,
        };
        if how == "none" || luck < if weak { 0.42 } else if how == "weak" { 0.04 } else { 0.012 } {
            if weak && i % 3 != 0 {
                presses.push((n.t0 + if s.wait { 0.0 } else { 0.03 }, n.key + 2 - 3 * (i % 2) as u8, 0.2));
            }
            if !s.wait {
                continue; // a waiting song gets every note in the end
            }
        }
        let late = if s.wait { 0.0 } else { (lean + noise) / 1000.0 * s.speed as f64 };
        presses.push((n.t0 + late, n.key, (n.t1 - n.t0) * 0.9));
    }
    if how == "none" {
        presses.clear();
    }
    presses.sort_by(|a, b| a.0.total_cmp(&b.0));
    for &(t, key, len) in &presses {
        s.practice.advance(&song, t);
        if s.wait && song.bar_at(t) == 6 {
            s.practice.waited(&song, t, 2.4);
        }
        if let Some(note) = s.practice.key_down(&song, key, t, false) {
            s.hits.push(Hit { note, t: t / s.speed as f64, up: (t + len) / s.speed as f64 });
        }
        s.take.push(TakeEv { t, key, vel: 80, on: true });
        s.take.push(TakeEv { t: t + len, key, vel: 0, on: false });
    }
    s.take.ev.sort_by(|a, b| a.t.total_cmp(&b.t));
    s.practice.advance(&song, f64::INFINITY);
    (s.phase, s.pos) = (Phase::Ended { since: 0.0 }, song.len);
}

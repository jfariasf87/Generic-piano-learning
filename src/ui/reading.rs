//! "Read something new": a piece nobody has seen before, on paper only. It runs on the player's `Session`
//! (mode `Reading`); this file makes the pieces, draws the screen around the page and decides what comes next.
use super::falling::{self, FELT_H};
use super::player::{self, Mode, Phase, ROWS_H, Session, View};
use super::widgets::finger_badge;
use super::*;
use crate::audio::HALTED;
use crate::model::*;
use crate::practice::{Mark, Summary};
use crate::reading::{generate, next_level};
use crate::text::{self, t, tf, tn};

/// What a session knows about the piece it shows.
pub struct State {
    seed: u64,
    pub help: bool,        // show the key if I get stuck
    pub hint: Vec<NoteId>, // the notes to show right now
    scored: bool,          // it counts once: the second time is not sight-reading any more
    result: String,        // how the last time through went
}
impl Default for State {
    fn default() -> State {
        State { seed: 0, help: true, hint: vec![], scored: false, result: String::new() }
    }
}

/// Opens the screen with a new piece.
pub fn open(app: &mut App) {
    app.title = Some(t("library.read").into());
    app.screen = Screen::Reading;
    let s = new_piece(app, None);
    app.player = Some(s);
}
/// A piece of the current level that was never shown before.
fn new_piece(app: &mut App, old: Option<&Session>) -> Session {
    let seed = app.settings.reading_seed;
    app.settings.reading_seed += 1;
    app.settings_changed();
    piece(app, old, seed)
}
/// `old`: what is on the screen now; its switches stay as they are.
fn piece(app: &mut App, old: Option<&Session>, seed: u64) -> Session {
    let mut draft = generate(seed, app.settings.reading_level, app.settings.attached.range());
    draft.title = t("library.read").into();
    if app.settings.reading_bpm > 0 {
        draft.bpm = app.settings.reading_bpm as f64 * beat(draft.time);
    }
    let song = song::build(&draft);
    let progress = Progress::load(&app.dir, &song);
    let mut s = Session::new(song.into(), None, progress);
    (s.mode, s.view, s.metronome) = (Mode::Reading, View::Score, true);
    s.reading.seed = seed;
    if let Some(old) = old {
        (s.wait, s.metronome, s.reading.help) = (old.wait, old.metronome, old.reading.help);
    }
    s.load(app);
    s
}
/// Length of a beat in quarter notes: three eighths in 6/8.
fn beat((num, den): (u8, u8)) -> f64 {
    if den == 8 && num.is_multiple_of(3) { 1.5 } else { 4.0 / den as f64 }
}
fn bpm(song: &Song) -> u16 {
    let t = song.time_sigs[0];
    (60e6 / song.tempo[0].us_per_quarter as f64 / beat((t.num, t.den))).round() as u16
}

pub fn frame(app: &mut App, ui: &mut Ui) {
    let Some(mut s) = app.player.take() else {
        app.screen = Screen::Library;
        return;
    };
    s.update(app);
    shortcuts(app, &mut s, ui.input);
    match s.phase {
        Phase::Lost if app.kbd => s.ready(app, Phase::Paused),
        Phase::Ended { .. } if s.reading.result.is_empty() => finished(app, &mut s),
        Phase::Ended { .. } => {}
        _ => s.reading.result.clear(),
    }
    // The half it was written for may not be the half that is attached.
    let (lo, hi) = app.settings.attached.range();
    if s.song.notes.iter().any(|n| !(lo..=hi).contains(&n.key)) {
        s = piece(app, Some(&s), s.reading.seed);
    }
    s.reading.hint = hint(app, &s);
    draw(app, &mut s, ui);
    app.player = Some(s);
}

fn shortcuts(app: &mut App, s: &mut Session, input: &Input) {
    if s.tempo_edit.is_some() {
        return; // the keys are typing the tempo
    }
    for k in input.keys.iter().filter(|k| k.down) {
        match k.vk {
            VK_SPACE => s.toggle(app),
            VK_HOME => s.restart(app),
            VK_RETURN => *s = new_piece(app, Some(s)),
            VK_UP => tempo(app, s, bpm(&s.song) as u32 + 4),
            VK_DOWN => tempo(app, s, (bpm(&s.song) as u32).saturating_sub(4)),
            VK_F5 => s.set_wait(app, !s.wait),
            VK_F6 => metronome(app, s),
            VK_ESCAPE if app.panel => app.panel = false,
            VK_ESCAPE => player::back(app, s),
            _ => {}
        }
    }
}
fn metronome(app: &mut App, s: &mut Session) {
    s.metronome = !s.metronome;
    app.send(Cmd::Metronome(s.metronome));
}
/// The same piece from the start at another tempo. It stays for the pieces to come.
fn tempo(app: &mut App, s: &mut Session, bpm: u32) {
    app.settings.reading_bpm = bpm.clamp(30, 160) as u16;
    app.settings_changed();
    let scored = s.reading.scored;
    *s = piece(app, Some(s), s.reading.seed);
    s.reading.scored = scored;
}
fn level(app: &mut App, s: &mut Session, step: i32) {
    let to = (app.settings.reading_level as i32 + step).clamp(1, 8) as u8;
    if to != app.settings.reading_level {
        (app.settings.reading_level, app.settings.reading_streak) = (to, 0);
        *s = new_piece(app, Some(s));
    }
}

/// The piece is over: says how it went and picks the level of the next one.
fn finished(app: &mut App, s: &mut Session) {
    s.rows.go(1.0, app.now, 0.3);
    let sum = s.practice.summary();
    let set = &mut app.settings;
    let level = set.reading_level;
    // it counts once, and only from the start: the second time is not sight-reading any more
    let (shown, strict) = scores(&sum);
    let next = (!std::mem::replace(&mut s.reading.scored, true) && sum.expected as usize >= s.song.notes.len()).then(|| {
        set.reading_level = next_level(level, &mut set.reading_streak, strict);
        set.reading_last = [shown, set.reading_last[0], set.reading_last[1]];
        (set.reading_level, set.reading_streak)
    });
    s.reading.result = verdict(&sum, level, next);
    if next.is_some() {
        app.settings_changed();
    }
}
/// Notes right of notes written, as the review shows it, and the score the level goes by, which also counts the
/// wrong keys, so that pressing extra keys can never move anyone up.
fn scores(sum: &Summary) -> (f32, f32) {
    let right = |of: u32| if of == 0 { 0.0 } else { sum.hit as f32 / of as f32 };
    (right(sum.expected), right(sum.expected + sum.wrong))
}
/// "54 % right, 32 notes missed and 1 wrong key. Next piece: level 6, a little easier." `next`: the level and streak
/// the next piece gets, when this one counted. Nothing about moving where the level cannot move.
fn verdict(sum: &Summary, level: u8, next: Option<(u8, u8)>) -> String {
    let slips: Vec<String> = [(sum.missed, "reading.missed"), (sum.wrong, "reading.wrong")].into_iter().filter(|c| c.0 > 0).map(|(n, key)| tn(key, n, &[])).collect();
    let how = if slips.is_empty() {
        t("reading.all_right").into()
    } else {
        tf("reading.result", &[("percent", &format!("{:.0} %", (scores(sum).0 * 100.0).floor())), ("slips", &text::list(&slips))])
    };
    let then = match next {
        Some((l, _)) if l > level => tf("reading.level_up", &[("level", &l)]),
        Some((l, _)) if l < level => tf("reading.level_down", &[("level", &l)]),
        Some((_, 1)) if level < 8 => tf("reading.one_more", &[("level", &(level + 1))]),
        _ => return how,
    };
    format!("{how} {then}")
}

/// Waiting: the notes to play, once the reader has been stuck for 2 s. Otherwise: the next ones, if the last two
/// notes were both missed, so that a lost reader finds the way back in.
fn hint(app: &App, s: &Session) -> Vec<NoteId> {
    if !s.reading.help || s.phase != Phase::Playing || s.pos < s.count_to {
        return vec![];
    }
    if app.snap.flags & HALTED != 0 {
        return if s.stuck { s.wanted_ids() } else { vec![] };
    }
    let (notes, marks) = (&s.song.notes, &s.practice.marks);
    let next = marks.iter().position(|m| *m == Mark::Pending).unwrap_or(0);
    if next < 2 || marks[next - 2..next] != [Mark::Missed; 2] {
        return vec![];
    }
    (next..notes.len()).take_while(|&i| notes[i].tick0 == notes[next].tick0).map(|i| i as NoteId).collect()
}

fn draw(app: &mut App, s: &mut Session, ui: &mut Ui) {
    let (w, h) = (ui.g.w, ui.g.h);
    s.fit_keys(w, falling::piano_h(h), app.settings.attached.range()); // keys keep a piano's proportions on wide screens
    let piano = RectF { l: 0.0, t: ui.g.snap(h - FELT_H - falling::piano_h(h)), r: w, b: h };
    let words = RectF { t: piano.t - score_view::WORDS_H, b: piano.t, ..piano };
    // The paper grows when the rows leave, but the music on it stays where it is.
    let paper = RectF { t: ui.g.snap(ROWS_H * s.rows.at(app.now)), b: words.t, ..piano };
    let area = RectF { t: ROWS_H, ..paper };
    let slide = s.rows_shown(app, ui.input, RectF { l: 0.0, t: 0.0, r: w, b: ROWS_H });
    if slide <= 0.0 {
        s.tempo_edit = None;
    }
    let panel = if app.panel { player::panel_rect(w, ui.g.h) } else { RectF::default() };
    ui.mask = [RectF { l: 0.0, t: 0.0, r: w, b: slide }, panel];

    score_view::page(app, s, ui, paper, area);
    if s.phase == Phase::Lost {
        ui.banner(area, t("player.lost"));
    }
    ui.g.rect(words, PANEL);
    // the pedal at the left end of the line; the words keep to the middle, clear of it
    let pedal = falling::pedal(ui, app, 16.0, words.center().y);
    let side = if pedal.r > 0.0 { pedal.r + 16.0 } else { MARGIN };
    match s.count() {
        Some(n) => score_view::beats(ui, s, words, n),
        None => {
            let (text, color) = line(app, s);
            let size = if ui.g.text_w(&text, 20.0, false) > w - 2.0 * side { 17.0 } else { 20.0 };
            ui.g.text(&text, size, false, Align::Center, RectF { l: side, r: w - side, ..words }, color);
        }
    }
    keys(app, s, ui, piano);

    ui.mask = [RectF::default(), panel];
    if slide > 0.0 {
        player::header(app, s, ui, rect(0.0, slide - ROWS_H, w, 64.0));
        controls(app, s, ui, rect(0.0, slide - 60.0, w, 60.0));
    }
    if app.panel && panel.r > 0.0 && settings::panel(app, ui, panel) {
        s.configure(app);
    }
}

/// What the line above the piano says, and its colour.
fn line(app: &App, s: &Session) -> (String, u32) {
    if let Some(m) = app.message() {
        return (m.into(), TEXT);
    }
    let two = s.poses.iter().flatten().count() > 1;
    match s.phase {
        Phase::Ready => (t(if two { "reading.ready_hands" } else { "reading.ready_hand" }).into(), TEXT),
        Phase::Paused => (t(if two { "reading.paused_hands" } else { "reading.paused_hand" }).into(), TEXT),
        Phase::Lost => (t("reading.lost").into(), TEXT),
        Phase::Ended { .. } => (s.reading.result.clone(), TEXT),
        Phase::Playing if !s.reading.hint.is_empty() => {
            let names: Vec<&str> = s.reading.hint.iter().map(|&i| s.names[s.song.notes[i as usize].key as usize].0.as_str()).collect();
            (tf("reading.next", &[("notes", &text::list(&names))]), TEXT)
        }
        Phase::Playing => (tf("player.bar_of", &[("bar", &(s.song.bar_at(s.pos) + 1)), ("bars", &(s.song.bars.len() - 1))]), MUTED),
    }
}

/// The piano, with the starting position marked by finger numbers.
fn keys(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    let mut looks = s.looks(app);
    let marked = matches!(s.phase, Phase::Ready | Phase::Paused | Phase::Lost);
    for (k, look) in (0u8..).zip(&mut looks) {
        look.ring = 0; // which key it is, is what the reader has to find out
        if !marked && look.quiet {
            *look = falling::KeyLook { quiet: false, fill: if matches!(s.phase, Phase::Ended { .. }) && app.held >> k & 1 == 0 { 0 } else { look.fill }, ..*look };
        }
    }
    for n in s.reading.hint.iter().map(|&i| &s.song.notes[i as usize]) {
        looks[n.key as usize].ring = hand_color(n.hand);
    }
    let pressed = falling::piano(ui, r, s.kb, app.settings.attached.range(), &looks);
    app.mouse_plays(pressed);
    if marked {
        let area = RectF { t: r.t + FELT_H, ..r };
        // as in the player: the finger that plays first in the hand's colour, a resting finger with no sensible key unmarked
        for (pose, hand) in s.poses.iter().zip([Hand::Left, Hand::Right]).filter_map(|(p, h)| Some((p.as_ref()?, h))) {
            for i in (0..5).filter(|&i| pose.marked[i]) {
                let k = falling::key_rect(area, s.kb, pose.keys[i]);
                let (bg, fg) = if pose.plays[i] { (hand_color(hand), GROUND) } else { (INK, PAPER) };
                finger_badge(ui.g, pt(k.center().x, k.b - 24.0), (k.w() * 0.34).min(14.0), i as u8 + 1, bg, fg);
            }
        }
    }
}

fn controls(app: &mut App, s: &mut Session, ui: &mut Ui, r: RectF) {
    ui.g.rect(r, PANEL);
    ui.g.hline(r.l, r.r, r.t, CONTROL);
    ui.g.hline(r.l, r.r, r.b - 1.0, HAIRLINE);
    // The longest words that fit.
    let tiers = [
        (28.0, 12.0, [t("transport.metronome"), t("reading.show_key"), t("transport.wait")]),
        (16.0, 8.0, [t("transport.metronome"), t("reading.show_key_short"), t("transport.wait_short")]),
        (16.0, 8.0, [t("transport.metronome"), t("reading.show_key_tiny"), t("transport.wait_short")]),
    ];
    let new_w = ui.button_w(t("reading.new"));
    let width = |ui: &mut Ui, (gap, near, labels): (f32, f32, [&str; 3])| new_w + 2.0 * near + 56.0 + gap + 336.0 + labels.iter().map(|l| gap + ui.switch_w(l)).sum::<f32>();
    let (gap, near, labels) = tiers.into_iter().find(|&tier| width(ui, tier) <= r.w() - 2.0 * MARGIN).unwrap_or(tiers[2]);
    let mut row = RectF { l: MARGIN, r: r.r - MARGIN, t: r.t + 8.0, b: r.t + 52.0 };
    if ui.button(row.cut_left(new_w), None, t("reading.new"), Look::Primary) {
        *s = new_piece(app, Some(s));
    }
    row.cut_left(near);
    let icon = if s.phase == Phase::Playing { Icon::Pause } else { Icon::Play };
    if ui.button(row.cut_left(56.0), Some(icon), "", Look::Plain) {
        s.toggle(app);
    }
    row.cut_left(gap);
    let step = ui.stepper(row.cut_left(160.0), &tf("reading.level", &[("level", &app.settings.reading_level)]));
    if step != 0 {
        level(app, s, step);
    }
    row.cut_left(near);
    // The piece counts dotted quarters in 6/8 (see `beat`), and sheet music writes that as ♩. = 60.
    let t = s.song.time_sigs[0];
    let key = if beat((t.num, t.den)) == 1.5 { "tempo.bpm_dotted" } else { "tempo.bpm" };
    let show = |digits: &str| tf(key, &[("bpm", &digits)]);
    let step = |v: u32, dir: i32| (v as i32 + 4 * dir).max(0) as u32;
    if let Some(v) = ui.number(row.cut_left(176.0), bpm(&s.song) as u32, &show, &mut s.tempo_edit, (30, 160), &step) {
        tempo(app, s, v);
    }
    app.typing |= s.tempo_edit.is_some();
    let on = [s.metronome, s.reading.help, s.wait];
    for (i, label) in labels.into_iter().enumerate() {
        row.cut_left(gap);
        let w = ui.switch_w(label);
        if ui.switch(row.cut_left(w), label, on[i], true) {
            match i {
                0 => metronome(app, s),
                1 => s.reading.help = !s.reading.help,
                _ => s.set_wait(app, !s.wait),
            }
        }
    }
}
/// For the header: "Last pieces: 88 %, 95 %, 91 %", newest last.
pub fn last(settings: &Settings) -> Option<String> {
    let v: Vec<String> = settings.reading_last.iter().rev().filter(|a| **a >= 0.0).map(|a| format!("{:.0} %", (a * 100.0).floor())).collect();
    (!v.is_empty()).then(|| tf("reading.last", &[("list", &v.join(", "))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_agrees_with_the_level_shown() {
        text::with(text::Lang::En, text::Names::Letters, verdict_in_english);
        let sum = Summary { expected: 70, hit: 38, missed: 32, wrong: 1, accuracy: 38.0 / 71.0, ..Default::default() };
        text::with(text::Lang::Es, text::Names::Solfege, || {
            assert_eq!(verdict(&sum, 6, Some((5, 0))), "54 % de acierto, 32 notas falladas y 1 tecla equivocada. Siguiente pieza: nivel 5, un poco más fácil.");
        });
    }
    fn verdict_in_english() {
        let sum = |hit: u32, missed: u32, wrong: u32| Summary { expected: hit + missed, hit, missed, wrong, accuracy: hit as f32 / (hit + missed + wrong) as f32, ..Default::default() };
        let (bad, good) = (sum(38, 32, 1), sum(70, 0, 0));
        assert_eq!(verdict(&bad, 6, Some((5, 0))), "54 % right, 32 notes missed and 1 wrong key. Next piece: level 5, a little easier.");
        assert_eq!(verdict(&good, 6, Some((7, 0))), "Every note right. Next piece: level 7, a little harder.");
        assert_eq!(verdict(&good, 6, Some((6, 1))), "Every note right. One more like this and you move up to level 7.");
        assert_eq!(verdict(&sum(69, 1, 0), 3, Some((3, 0))), "98 % right, 1 note missed.");
        // at the ends, and when the piece did not count, nothing about moving
        assert_eq!(verdict(&bad, 1, Some((1, 0))), "54 % right, 32 notes missed and 1 wrong key.");
        assert_eq!(verdict(&good, 8, Some((8, 1))), "Every note right.");
        assert_eq!(verdict(&good, 8, Some((8, 0))), "Every note right.");
        assert_eq!(verdict(&bad, 6, None), "54 % right, 32 notes missed and 1 wrong key.");
        // whatever the result, a level named is the level the next piece gets
        let mut levels = vec![];
        for level in 1..=8 {
            for streak in 0..2 {
                for a in [0.0, 0.59, 0.6, 0.89, 0.9, 1.0] {
                    let (mut st, hit) = (streak, (a * 100.0) as u32);
                    let next = next_level(level, &mut st, a);
                    let text = verdict(&sum(hit, 100 - hit, 0), level, Some((next, st)));
                    if let Some(i) = text.find("level ") {
                        let named: u8 = text[i + 6..i + 7].parse().unwrap();
                        assert!(named == next || (text.contains("One more") && named == level + 1 && next == level), "{text}");
                        levels.push(named);
                    }
                    assert_eq!(text.contains("harder"), next > level, "{text}");
                    assert_eq!(text.contains("easier"), next < level, "{text}");
                }
            }
        }
        assert!(!levels.is_empty());
        // extra keys show in the sentence but keep the level from going up
        let (shown, strict) = scores(&sum(100, 0, 15));
        assert_eq!((shown, next_level(6, &mut 1, strict)), (1.0, 6));
    }
}

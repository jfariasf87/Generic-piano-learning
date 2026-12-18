//! After a song: what to do next, what happened, and the bars that went worst.
use super::falling::{self, KeyLook};
use super::player::{self, Session};
use super::*;
use crate::coach::{self, Trouble};
use crate::model::*;
use crate::practice::Mark;
use crate::dynamics::Range;
use crate::progress::Follow;
use crate::score::{self, HEAD_W, Layout, Score};
use crate::song::{self, with_take};
use crate::text::{self, t, tf, tn};

/// What the white button does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Next {
    Practise(u32, u32), // these bars, `to` exclusive
    InTime,             // the same without waiting
    Faster(f32),
    BothHands,
    Again,
}
/// Everything worked out once from the finished session.
pub struct Report {
    result: String,     // "97 %"; when the song waited for every note: "with 3 wrong notes" under "Completed"
    completed: bool,
    label: String,  // under the result: "accuracy", "accuracy from bar 9"; for a waited take its big word
    next: Next,
    advice: String,
    facts: String,
    levels: Vec<Mastery>,    // of this take alone
    troubles: Vec<Trouble>,  // the bars that need practice most, most first (this take and the records)
    pick: Option<(u32, u32)>, // the bars chosen to practise: the first of `troubles`, a chip, or bars on the chart
    drag: Option<u32>,       // bars are being chosen on the chart from this one
    score: Option<Score>,    // the bars picked, on paper
    crosses: Vec<(f32, f32, f32)>, // in it: keys that were not asked for, with their half size
    missed_keys: Vec<u8>,
    pedal: Option<PedalLine>, // the pedal was followed (advanced mode): never part of the accuracy above
    dynamics: Option<DynLine>, // the same for dynamics
}
/// How the dynamics went, in one line under its own caption, and the levels for the small chart.
struct DynLine {
    said: String, // "Bars 9 to 10 should be softer (p)."
    more: String, // "These keys hardly tell soft from loud. …", when it fits after it
    played: Vec<[Option<f32>; 2]>, // per bar and hand, in the player's steps
}
/// How the foot went, in one line under its own caption, and the places for the small chart.
struct PedalLine {
    said: String,  // "Lifted late in bars 3 to 4: the harmonies run together."
    more: String,  // "13 of 16 changes on time.", when it fits after it
    verdicts: Vec<crate::pedal::Verdict>,
}
#[derive(Clone, Copy)]
enum Act {
    Next,
    Hear,
    Again,
    Bar(u32),
    Songs,
}
/// At most this many passages are named as the bars to practise.
const TROUBLES: usize = 4;
const SLOW: f32 = 0.6; // speed for something new

/// The text of `one` for a single bar, else of `many`, for bars a..b.
fn bars((a, b): (u32, u32), one: &'static str, many: &'static str) -> String {
    if b - a == 1 { tf(one, &[("bar", &b)]) } else { tf(many, &[("from", &(a + 1)), ("to", &b)]) }
}

/// The share of right notes per bar, for the hands that played. Bars where nothing was judged count as rests.
fn levels(s: &Session) -> Vec<Mastery> {
    (0..s.song.bars.len() - 1).map(|i| {
        let [l, r] = s.practice.tally(i);
        let (hit, all) = (l.hit + r.hit, l.hit + l.missed + l.wrong + r.hit + r.missed + r.wrong);
        if all == 0 { Mastery::Rest } else { Mastery::Known(hit as f32 / all as f32) }
    }).collect()
}
/// The pedal line of the review, when the pedal was followed in a take that was played.
fn pedal_line(s: &Session, follow: Follow, seen: bool) -> Option<PedalLine> {
    use crate::pedal::Fault;
    if !s.follows_pedal_with(follow) {
        return None;
    }
    if !seen {
        return Some(PedalLine { said: t("pedal.unseen").into(), more: String::new(), verdicts: vec![] });
    }
    let j = s.pedal_judge(f64::INFINITY, 0.0);
    if j.verdicts.is_empty() {
        return None;
    }
    let (ok, all) = j.changes();
    let (said, more) = match j.remark() {
        None => (t("pedal.fine").into(), String::new()),
        Some((fault, a, b)) => {
            let (one, many) = match fault {
                Fault::Held => ("pedal.held_one", "pedal.held"),
                Fault::Late => ("pedal.late_one", "pedal.late"),
                Fault::Early => ("pedal.early_one", "pedal.early"),
                Fault::DownLate => ("pedal.down_late_one", "pedal.down_late"),
                Fault::NotLifted => ("pedal.not_lifted_one", "pedal.not_lifted"),
                Fault::Up => ("pedal.none_one", "pedal.none"),
            };
            // how many changes went well, where that adds something
            let counted = all > 0 && !matches!(fault, Fault::Up | Fault::NotLifted);
            let more = if counted { tn("pedal.on_time", all, &[("right", &ok)]) } else { String::new() };
            (bars((a as u32, b as u32 + 1), one, many), more)
        }
    };
    Some(PedalLine { said, more, verdicts: j.verdicts })
}
/// The text of `one` for a single bar, else of `many`, for bars a..b, with a dynamic mark.
fn bars_mark((a, b): (u32, u32), one: &'static str, many: &'static str, mark: &str) -> String {
    if b - a == 1 { tf(one, &[("bar", &b), ("mark", &mark)]) } else { tf(many, &[("from", &(a + 1)), ("to", &b), ("mark", &mark)]) }
}
/// The dynamics line of the review, when dynamics were followed in a take that was played.
fn dynamics_line(s: &Session, follow: Follow, range: Range) -> Option<DynLine> {
    use crate::dynamics::Remark;
    if !s.follows_dynamics_with(follow) {
        return None;
    }
    if s.touches.is_empty() {
        // nothing from the piano keyboard: the computer keyboard and the mouse have no strength
        return (!s.keyed).then(|| DynLine { said: t("dynamics.unheard").into(), more: String::new(), played: vec![] });
    }
    let j = s.dynamics_judge(range);
    if !j.judged {
        return None;
    }
    let span = |a: usize, b: usize| (a as u32, b as u32);
    let narrow = if j.loose { t("dynamics.narrow").to_string() } else { String::new() };
    let said = match j.remark {
        None if j.loose => return Some(DynLine { said: narrow, more: String::new(), played: j.bars }),
        None => t("dynamics.fine").into(),
        Some(Remark::Flat) => t("dynamics.flat").into(),
        Some(Remark::Covered { melody: Hand::Right, from, to }) => bars(span(from, to), "dynamics.covered_left_one", "dynamics.covered_left"),
        Some(Remark::Covered { from, to, .. }) => bars(span(from, to), "dynamics.covered_right_one", "dynamics.covered_right"),
        Some(Remark::Softer { from, to, level }) => bars_mark(span(from, to), "dynamics.softer_one", "dynamics.softer", level.sign()),
        Some(Remark::Louder { from, to, level }) => bars_mark(span(from, to), "dynamics.louder_one", "dynamics.louder", level.sign()),
        Some(Remark::NoCresc { from, to }) => bars(span(from, to), "dynamics.no_cresc_one", "dynamics.no_cresc"),
        Some(Remark::NoDim { from, to }) => bars(span(from, to), "dynamics.no_dim_one", "dynamics.no_dim"),
    };
    // on such keys the warning comes first, and the remark after it where it fits
    let (said, more) = if j.loose { (narrow, said) } else { (said, narrow) };
    Some(DynLine { said, more, played: j.bars })
}
/// What to do next, and why; true when the why is the tempo (then the facts need not say it again).
fn advise(s: &Session, levels: &[Mastery], troubles: &[Trouble]) -> (Next, String, bool) {
    let (next, why) = advise_on_notes(s, levels, troubles);
    let timing = s.practice.timing_sentence(&s.song);
    let sum = s.practice.summary();
    // With no bar weak, a tempo that ran away or notes that land well off the beat matter most.
    let unsteady = !s.practice.drift(&s.song).is_empty() || sum.lean_ms.abs() > 50.0;
    if unsteady && !timing.is_empty() && matches!(next, Next::Again | Next::Faster(_) | Next::BothHands) {
        return (Next::Again, tf("review.advice_tempo", &[("timing", &timing)]), true);
    }
    (next, why, false)
}
fn advise_on_notes(s: &Session, levels: &[Mastery], troubles: &[Trouble]) -> (Next, String) {
    let sum = s.practice.summary();
    if sum.hit + sum.wrong == 0 {
        return (Next::Again, t("review.silent").into());
    }
    if let Some(&Trouble { from: a, to: b, .. }) = troubles.first() {
        let errors = |r: std::ops::Range<usize>| r.map(|i| s.practice.tally(i).iter().map(|t| t.missed + t.wrong).sum::<u32>()).sum::<u32>();
        let most = 2 * errors(a as usize..b as usize) > errors(0..levels.len());
        let why = t(match (most, b - a) {
            (true, 1) => "review.why_mistakes_one",
            (true, _) => "review.why_mistakes",
            (false, 1) => "review.why_weakest_one",
            (false, _) => "review.why_weakest",
        });
        return (Next::Practise(a, b), format!("{} {why}", bars((a, b), "review.next_bar", "review.next_bars")));
    }
    if s.wait {
        (Next::InTime, t("review.advice_in_time").into())
    } else if sum.accuracy < 0.9 || sum.mean_abs_ms > 90.0 {
        (Next::Again, t("review.advice_again").into())
    } else if s.speed < 0.995 {
        let speed = (s.speed + 0.1).min(1.0);
        (Next::Faster(speed), tf("review.advice_faster", &[("tempo", &song::tempo_text(&s.song, speed))]))
    } else if s.left != s.right {
        (Next::BothHands, t("review.advice_both").into())
    } else {
        (Next::Again, t("review.advice_done").into())
    }
}
fn facts(s: &Session, missed_keys: &[u8], tempo_told: bool) -> String {
    let sum = s.practice.summary();
    let counts: [(&str, &dyn std::fmt::Display); 2] = [("right", &sum.hit), ("extra", &sum.wrong)];
    let mut lines = vec![];
    if !s.wait {
        // waiting for each note, every one is played: the headline says so, with the wrong notes
        lines.push(tn(if sum.wrong > 0 { "review.right_extra" } else { "review.right" }, sum.expected, &counts));
    }
    if !s.kept {
        lines.push(t(if s.mixed { "review.not_kept_wait" } else { "review.not_kept_part" }).into());
    }
    // the keys ringed on the piano below need their explanation more than the rest
    let names: Vec<&str> = missed_keys.iter().map(|&k| s.names[k as usize].0.as_str()).collect();
    if !names.is_empty() {
        lines.push(tf("review.missed_keys", &[("notes", &text::list(&names))]));
    }
    let timing = s.practice.timing_sentence(&s.song);
    if !timing.is_empty() && !tempo_told {
        lines.push(format!("{timing}."));
    }
    if s.wait {
        let halted = |i: usize| s.practice.tally(i).iter().map(|t| t.halted).fold(0.0, f32::max);
        let longest = (0..s.song.bars.len() - 1).max_by(|&a, &b| halted(a).total_cmp(&halted(b))).filter(|&i| halted(i) >= 2.0);
        if let Some(i) = longest {
            lines.push(tf("review.waited", &[("bar", &(i + 1)), ("secs", &halted(i).round())]));
        }
    }
    if !s.wait && s.progress.best > sum.accuracy + 0.005 {
        lines.push(tf("review.best", &[("best", &percent(s.progress.best))]));
    }
    lines.join("\n")
}

impl Report {
    fn new(s: &Session, follow: Follow, pedal_seen: bool, range: Range) -> Report {
        let levels = levels(s);
        let mistakes: Vec<u32> = (0..levels.len()).map(|i| s.practice.tally(i).iter().map(|t| t.missed + t.wrong).sum()).collect();
        let troubles = coach::trouble(&levels, &s.mastery, &mistakes, TROUBLES);
        let (next, advice, tempo_told) = advise(s, &levels, &troubles);
        let sum = s.practice.summary();
        let played = sum.hit + sum.wrong > 0;
        let missed_keys = if played { s.practice.worst_keys(&s.song, 3) } else { vec![] };
        let result = match sum.wrong {
            _ if !s.wait => percent(sum.accuracy),
            0 => t("review.no_wrong_notes").into(),
            n => tn("review.wrong_notes", n, &[]),
        };
        // taken over in the middle: the result is for the bars played
        let from = s.practice.taken_over_at(&s.song).map(|b| b + 1);
        let label = match (s.wait, from) {
            (true, Some(bar)) => tf("review.from_bar", &[("bar", &bar)]),
            (true, None) => t("review.completed").into(),
            (false, Some(bar)) => tf("review.of_notes_from", &[("bar", &bar)]),
            (false, None) => t("review.of_notes").into(),
        };
        let pedal = if played { pedal_line(s, follow, pedal_seen) } else { None };
        let dynamics = if played { dynamics_line(s, follow, range) } else { None };
        let facts = if played { facts(s, &missed_keys, tempo_told) } else { String::new() };
        let mut r = Report { result, completed: s.wait, label, facts, next, advice, levels, troubles, pick: None, drag: None, score: None, crosses: vec![], missed_keys, pedal, dynamics };
        if let Next::Practise(a, b) = next {
            r.choose(s, (a, b), follow);
        }
        r
    }
    /// These bars are the ones to practise: they are shown on paper, the mistakes in them marked.
    fn choose(&mut self, s: &Session, (a, b): (u32, u32), follow: Follow) {
        if self.pick == Some((a, b)) {
            return;
        }
        let song = &s.song;
        let sc = score::layout_with(&score::engrave(song), song, Layout::Strip, a as usize..b as usize, Fingering::Off, super::score_view::extras(None, f32::INFINITY, follow, &s.fingered));
        let mut crosses = vec![];
        for w in s.practice.wrong.iter().filter(|w| (song.bars[a as usize].t..song.bars[b as usize].t).contains(&w.pos)) {
            // on the staff of the note it was most likely meant for
            let far = |n: &Note| (n.t0 - w.pos).abs() * 48.0 + n.key.abs_diff(w.key) as f64;
            let mine = (0..song.notes.len()).filter(|&i| s.practice.marks[i] != Mark::Auto);
            let Some(i) = mine.min_by(|&x, &y| far(&song.notes[x]).total_cmp(&far(&song.notes[y]))) else { continue };
            let (n, head) = (&song.notes[i], &sc.heads[i]);
            let tick = song.sec_to_tick(w.pos);
            let sig = song.key_sigs[song.key_sigs.partition_point(|k| k.tick as f64 <= tick).max(1) - 1];
            let y = sc.staff_y(0, tick, w.key, n.hand, sig);
            let (x, half) = if head.system == 0 && (n.t0 - w.pos).abs() < 0.3 && (y - head.y).abs() < 1.6 {
                // beside that note, where they would lie on top of each other: clear of its ring and 1 staff space
                // from the other notes on these lines, smaller where the notes stand close
                let (c, ring) = (head.x + head.w / 2.0, head.w / 2.0 + score::RING + 0.25);
                let near = || sc.heads.iter().enumerate().filter(|(j, h)| *j != i && h.system == 0 && (h.y - y).abs() < 2.0).map(|(_, h)| h);
                let right = near().map(|h| h.x).filter(|&x| x > c).fold(f32::INFINITY, f32::min) - 1.0 - (c + ring);
                let left = c - ring - near().map(|h| h.x + h.w).filter(|&x| x < c).fold(f32::NEG_INFINITY, f32::max) - 1.0;
                let (side, room) = if right >= 0.7 || right >= left { (1.0, right) } else { (-1.0, left) };
                let half = (room / 2.0).clamp(0.35, 0.5);
                (c + side * (ring + half), half)
            } else if head.system == 0 && (n.t0 - w.pos).abs() < 0.3 {
                (head.x + head.w / 2.0, 0.5) // in the column of that note
            } else {
                (sc.locate(tick).1 + HEAD_W / 2.0, 0.5)
            };
            crosses.push((x, y, half));
        }
        (self.pick, self.score, self.crosses) = (Some((a, b)), Some(sc), crosses);
    }
}

pub fn frame(app: &mut App, ui: &mut Ui) {
    let Some(mut s) = app.player.take() else {
        app.screen = Screen::Library;
        return;
    };
    s.fit_keys(ui.g.w, falling::piano_h(ui.g.h), app.settings.attached.range());
    let mut report = app.report.take().unwrap_or_else(|| Report::new(&s, app.settings.follow, app.pedal_seen, app.range()));
    let act = draw(app, &s, &mut report, ui);
    match act {
        None => {}
        Some(Act::Songs) => player::back(app, &mut s),
        Some(Act::Hear) => {
            let mut take = with_take(&s.song, &s.take, s.player(&app.settings));
            (take.title, take.shift) = (tf("review.take_of", &[("title", &song::title(&s.song))]), 0);
            let speed = s.speed;
            return Session::replay(app, take, speed, Some(Box::new(s)));
        }
        Some(act) => {
            s.load(app); // a replay may have taken its place in the engine
            s.restart(app);
            let level = |(a, b): (u32, u32)| report.levels[a as usize..b as usize].iter().map(|m| m.level()).sum::<f32>() / (b - a) as f32;
            // the bars picked, or the bar clicked, practised at once; the practice panel shows how, to change if wanted
            let bars = match (act, report.pick) {
                (Act::Bar(i), _) => Some((i, i + 1)),
                (Act::Next, pick) => pick,
                _ => None,
            };
            match (act, bars, report.next) {
                (_, Some(bars), _) => {
                    let plan = s.plan_for(bars, level(bars));
                    s.practise(app, plan);
                    s.setup = true;
                }
                (Act::Next, _, Next::InTime) => {
                    s.set_wait(app, false);
                    s.set_speed(app, s.speed.min(SLOW));
                }
                (Act::Next, _, Next::Faster(speed)) => s.set_speed(app, speed),
                (Act::Next, _, Next::BothHands) => {
                    s.set_hands(app, true, true);
                    s.set_speed(app, SLOW);
                }
                _ => {}
            }
            app.screen = Screen::Player;
        }
    }
    app.player = Some(s);
    app.report = Some(report);
}

fn draw(app: &mut App, s: &Session, r: &mut Report, ui: &mut Ui) -> Option<Act> {
    let mut looks = [KeyLook::default(); 128];
    for &k in &r.missed_keys {
        looks[k as usize].ring = WRONG;
    }
    let piano = falling::idle_piano(app, ui, s.kb, looks);
    let mut act = None;

    let head = rect(0.0, 0.0, ui.g.w, 64.0);
    ui.g.rect(head, PANEL);
    let mut row = RectF { l: MARGIN, r: head.r - MARGIN, t: 10.0, b: 54.0 };
    let w = ui.button_w(t("library.title")) + 16.0;
    if ui.button(row.cut_left(w), Some(Icon::Back), t("library.title"), Look::Plain) || ui.input.key(VK_ESCAPE) {
        act = Some(Act::Songs);
    }
    row.cut_left(16.0);
    match app.message() {
        Some(m) => ui.g.text(m, 18.0, false, Align::Right, row, TEXT),
        None => _ = ui.piano_state(row, app.kbd),
    }
    row.cut_right(170.0);
    ui.g.text(song::title(&s.song), 19.0, true, Align::Left, RectF { b: row.t + 24.0, ..row }, TEXT);
    let hands = t(match (s.left, s.right) { (true, false) => "review.left", (false, true) => "review.right_hand", _ => "review.both" });
    let args: [(&str, &dyn std::fmt::Display); 3] = [("key", &song::key_name(s.song.key_sigs[0])), ("hands", &hands), ("tempo", &song::tempo_text(&s.song, s.speed))];
    let under = tf(if s.wait { "review.sub_wait" } else { "review.sub" }, &args);
    ui.g.text(&under, 14.0, false, Align::Left, RectF { t: row.t + 25.0, ..row }, MUTED);

    let free = RectF { l: 0.0, t: head.b, r: ui.g.w, b: piano.t };
    let roomy = free.h() > 500.0;
    let w = (ui.g.w - 64.0).min(1500.0);
    let h = (free.h() - if roomy { 64.0 } else { 32.0 }).min(860.0);
    let mut area = rect((ui.g.w - w) / 2.0, ui.g.snap(free.center().y - h / 2.0), w, h);
    let left = area.cut_left(if roomy { 330.0 } else { 290.0 });
    area.cut_left(if roomy { 64.0 } else { 52.0 }); // "Early" and "Late" stand in this gap
    let follow = app.settings.follow;
    summary(s, r, ui, left, roomy).or_else(|| details(s, r, ui, area, left.r, follow)).or(act)
}

/// The left column: result, advice, buttons, facts.
fn summary(s: &Session, r: &Report, ui: &mut Ui, area: RectF, roomy: bool) -> Option<Act> {
    let mut act = None;
    let size = if roomy { 104.0 } else { 72.0 };
    let mut y = area.t;
    let cap = size * 0.72;
    if r.completed {
        // a word, not a hero number: as large as fits the column
        let word = r.label.as_str();
        let size = (0.62f32 * size).min(0.98 * area.w() / (ui.g.text_w(word, 100.0, true) / 100.0));
        let cap = size * 0.72;
        let baseline = y + cap - 0.5 * (cap - size * 0.71);
        ui.g.label(word, size, true, Align::Left, area.l - size * 0.03, baseline, TEXT);
        y += cap + 12.0;
        ui.g.text(&r.result, 20.0, false, Align::Left, RectF { t: y, b: y + 24.0, ..area }, SECONDARY);
    } else {
        // the per cent sign smaller than the digits, on their baseline
        let (number, sign) = r.result.rsplit_once(' ').unwrap_or((&r.result, ""));
        let x = area.l - size * 0.03;
        let baseline = y + cap - 0.5 * (cap - size * 0.71); // as `text` centres the capitals in the line
        ui.g.label(number, size, true, Align::Left, x, baseline, TEXT);
        let after = x + ui.g.text_w(number, size, true) + 0.1 * size;
        ui.g.label(sign, 0.6 * size, true, Align::Left, after, baseline, TEXT);
        y += cap + 12.0;
        ui.g.text(&r.label, 20.0, false, Align::Left, RectF { t: y, b: y + 24.0, ..area }, SECONDARY);
    }
    y += 24.0 + if roomy { 28.0 } else { 14.0 };
    y += ui.g.paragraph(&r.advice, 20.0, area.l, y, area.w(), TEXT) + if roomy { 20.0 } else { 12.0 };

    let label = match (r.pick, r.next) {
        (Some(pick), _) => bars(pick, "review.do_bar", "review.do_bars"),
        (_, Next::Practise(a, b)) => bars((a, b), "review.do_bar", "review.do_bars"),
        (_, Next::InTime) => t("review.do_in_time").into(),
        (_, Next::Faster(v)) => tf("review.do_faster", &[("tempo", &song::tempo_text(&s.song, v))]),
        (_, Next::BothHands) => t("review.do_both").into(),
        (_, Next::Again) => t("review.again").into(),
    };
    if ui.button(RectF { t: y, b: y + 48.0, ..area }, None, &label, Look::Primary) || ui.input.key(VK_SPACE) {
        act = Some(Act::Next);
    }
    y += 58.0;
    let mut row = RectF { t: y, b: y + BUTTON, ..area };
    if r.next != Next::Again || r.pick.is_some() {
        let half = row.cut_right((area.w() - 10.0) / 2.0);
        if ui.button(half, None, t("review.again"), Look::Plain) {
            act = Some(Act::Again);
        }
        row.cut_right(10.0);
    }
    if ui.button(row, None, t("review.hear"), if s.take.ev.is_empty() { Look::Disabled } else { Look::Plain }) {
        act = Some(Act::Hear);
    }
    y += BUTTON + if roomy { 24.0 } else { 14.0 };
    let size = if roomy { 16.0 } else { 14.0 };
    // in order of importance, as many lines as fit above the piano
    let mut facts = String::new();
    for line in r.facts.lines() {
        let more = if facts.is_empty() { line.to_string() } else { format!("{facts}\n{line}") };
        if y + ui.g.paragraph_h(&more, size, area.w()) <= area.b {
            facts = more;
        }
    }
    ui.g.paragraph(&facts, size, area.l, y, area.w(), MUTED);
    act
}

/// The right side: every note and its timing, the bars to practise, and the bars picked as music. A click on a bar
/// practises it; a drag across bars picks them. `left_end`: where the left column ends; the axis labels stand between it
/// and `area`.
fn details(s: &Session, r: &mut Report, ui: &mut Ui, area: RectF, left_end: f32, follow: Follow) -> Option<Act> {
    let song = &s.song;
    let mut rest = area;
    let mut cut = |h: f32| {
        let r = RectF { b: rest.t + h, ..rest };
        rest.t += h;
        r
    };
    let title = cut(26.0);
    let mut music = if r.score.is_some() { (area.h() * 0.37).min(300.0) } else { 0.0 };
    let gap = if r.score.is_some() { if area.h() > 450.0 { 24.0 } else { 10.0 } } else { 0.0 };
    let mut takes = !s.wait && s.progress.takes.len() > 1; // a line under the bar numbers, or under the music
    let mut takes_h = match (takes, r.score.is_some()) { (false, _) => 0.0, (true, true) => 36.0, (true, false) => 56.0 };
    // dynamics and the pedal: a line each, and a chart above it where the music leaves room
    let pedal_h = if r.pedal.is_some() { 30.0 } else { 0.0 };
    let dyn_h = if r.dynamics.is_some() { 30.0 } else { 0.0 };
    // more than one passage to practise: they are named on a row of their own, to pick from, over the music
    let chips_h = if r.troubles.len() > 1 { CHIP_H + 10.0 } else { 0.0 };
    // the notes and their timing keep at least this much: the last takes give way first, then the music shrinks a little
    const NOTES_MIN: f32 = 96.0;
    let short = NOTES_MIN - (area.h() - 26.0 - 32.0 - music - gap - takes_h - pedal_h - dyn_h - chips_h);
    if short > 0.0 && pedal_h + dyn_h + chips_h > 0.0 {
        if takes {
            (takes, takes_h) = (false, 0.0);
        }
        let still = NOTES_MIN - (area.h() - 26.0 - 32.0 - music - gap - pedal_h - dyn_h - chips_h);
        if still > 0.0 && music > 0.0 {
            music = (music - still).max(90.0);
        }
    }
    let changes = r.pedal.as_ref().is_some_and(|p| p.verdicts.iter().any(|v| v.change));
    let levels = r.dynamics.as_ref().is_some_and(|d| d.played.iter().flatten().any(Option::is_some));
    let mut maps = area.h() - 26.0 - 32.0 - music - gap - takes_h - pedal_h - dyn_h - chips_h;
    let roomy = r.score.is_none() || area.h() > 560.0;
    let mut chart = |wanted: bool| {
        let h = if wanted && roomy && maps - 60.0 >= 150.0 { 60.0 } else { 0.0 };
        maps -= h;
        h
    };
    let dyn_chart_h = chart(levels);
    let chart_h = chart(changes);
    let timed = !s.wait && s.practice.summary().hit > 0;
    let map = cut(if timed { maps * 0.62 } else { maps }.min(330.0));
    let dots = cut(if timed { (maps * 0.38).min(200.0) } else { 0.0 });
    let labels = cut(32.0);
    let dyn_chart = cut(dyn_chart_h);
    let dyn_row = cut(dyn_h);
    let chart = cut(chart_h);
    let pedal_row = cut(pedal_h);
    cut(gap);
    let chips = cut(chips_h);
    let music = cut(music);
    let takes_line = RectF { t: rest.t + takes_h - 26.0, b: rest.t + takes_h - 2.0, ..map };

    legend(ui.g, title, s);

    let x_of = |t: f64| map.l + (t / song.len) as f32 * map.w();
    let line_x = |i: u32| x_of(song.bars[i as usize].t);
    let columns = RectF { b: labels.b, ..map };
    let last = song.bars.len() as u32 - 1;
    let rests: Vec<bool> = r.levels.iter().map(|m| *m == Mastery::Rest).collect();
    let judged = |i: u32| !rests[i as usize];
    let column = |i: u32| RectF { l: line_x(i), r: line_x(i + 1), t: map.t, b: dots.b };
    let bar_at = |x: f32| song.bar_at(((x - map.l) / map.w()).clamp(0.0, 1.0) as f64 * song.len) as u32;
    // A click on a bar where something was played practises it; a drag across bars from where the button went down
    // picks them.
    if ui.holding(columns) && ui.input.pressed {
        r.drag = Some(bar_at(ui.input.press_at.x));
    }
    let span = |a: u32, b: u32| (a.min(b), a.max(b) + 1);
    let dragging = r.drag.filter(|&a| ui.input.down && bar_at(ui.input.mouse.x) != a).map(|a| span(a, bar_at(ui.input.mouse.x)));
    let mut act = None;
    if ui.input.released
        && let Some(a) = r.drag.take()
    {
        match span(a, bar_at(ui.input.mouse.x)) {
            (from, to) if to - from > 1 => r.choose(s, (from, to), follow),
            (i, _) if judged(i) => act = Some(Act::Bar(i)),
            _ => {}
        }
    }
    let hot = Some(bar_at(ui.input.mouse.x)).filter(|&i| ui.hover(columns) && judged(i) && dragging.is_none());

    let g = &mut *ui.g;
    g.rect(RectF { b: dots.b, ..map }, PANEL);
    if let Some((a, b)) = dragging.or(r.pick) {
        g.rect(RectF { r: line_x(b), ..column(a) }, CONTROL);
    }
    if let Some(i) = hot {
        g.rect(column(i), fade(TEXT, 0.1));
    }
    let wide = map.w() / last as f32;
    if wide > 5.0 {
        for i in 1..last {
            g.vline(line_x(i), map.t, dots.b, if wide > 14.0 { CONTROL_ON } else { CONTROL });
        }
    }
    // notes
    let keys = song.notes.iter().map(|n| n.key).chain(s.practice.wrong.iter().map(|w| w.key));
    let (lo, hi) = keys.fold((127u8, 0u8), |(a, b), k| (a.min(k), b.max(k)));
    let inner = RectF { t: map.t + 12.0, b: map.b - 12.0, ..map };
    let step = inner.h() / (hi - lo).max(12) as f32;
    let thick = (step * 1.5).clamp(3.0, 8.0);
    let y_of = |key: u8| inner.center().y + ((hi as f32 + lo as f32) / 2.0 - key as f32) * step;
    for (n, m) in song.notes.iter().zip(&s.practice.marks) {
        let body = rect(x_of(n.t0) + 1.0, y_of(n.key) - thick / 2.0, ((n.t1 - n.t0) / song.len) as f32 * map.w() - 2.5, thick);
        let body = RectF { r: body.r.max(body.l + 2.0), ..body };
        match m {
            Mark::Missed => g.stroke(RectF { r: body.r.max(body.l + thick), ..body }.inset(-0.5), 2.5, 2.0, WRONG),
            Mark::Hit(_) => g.rrect(body, 2.0, hand_color(n.hand)),
            _ => g.rrect(body, 2.0, fade(hand_color(n.hand), 0.28)),
        }
    }
    for w in &s.practice.wrong {
        cross(g, pt(x_of(w.pos).clamp(map.l + 6.0, map.r - 6.0), y_of(w.key)), 4.5, 2.2);
    }
    // timing: every note against its beat
    if timed {
        let mid = dots.center().y;
        g.hline(map.l, map.r, dots.t, GROUND);
        g.hline(map.l, map.r, mid, MUTED);
        let reach = dots.h() / 2.0 - 8.0;
        let small = (wide / 8.0).clamp(1.8, 3.6);
        for (n, m) in song.notes.iter().zip(&s.practice.marks) {
            if let Mark::Hit(ms) = m {
                g.circle(pt(x_of(n.t0) + small + 1.0, mid + (*ms as f32 / 200.0).clamp(-1.0, 1.0) * reach), small, hand_color(n.hand));
            }
        }
        for (text, y) in [(t("review.early"), dots.t + 8.0), (t("review.late"), dots.b - 8.0)] {
            g.text(text, 14.0, false, Align::Right, RectF { l: left_end + 4.0, r: map.l - 8.0, t: y - 8.0, b: y + 8.0 }, MUTED);
        }
    }
    // left out rather than cut short where the gap is too narrow for the word
    if g.text_w(t("review.bar"), 14.0, false) <= map.l - 12.0 - left_end {
        g.text(t("review.bar"), 14.0, false, Align::Right, RectF { l: left_end + 4.0, r: map.l - 8.0, ..labels }, MUTED);
    }
    let every = [1, 2, 4, 8, 16, 32, 64].into_iter().find(|&n| n as f32 * wide >= 34.0).unwrap_or(128);
    for i in (0..last).filter(|i| (i + 1) % every == 0) {
        let x = column(i).center().x;
        g.text(&(i + 1).to_string(), 14.0, false, Align::Center, RectF { l: x - 30.0, r: x + 30.0, ..labels }, MUTED);
    }
    // what a click or the drag picks, under the bars
    let tip = match (dragging, hot) {
        (Some(span), _) => Some((bars(span, "review.choose_bar", "review.choose_bars"), column(span.0).l, line_x(span.1))),
        (None, Some(i)) => Some((tf("review.do_bar", &[("bar", &(i + 1))]), column(i).l, column(i).r)),
        _ => None,
    };
    if let Some((text, l, right)) = tip {
        let w = ui.button_w(&text);
        let x = ((l + right) / 2.0 - w / 2.0).clamp(map.l, map.r - w);
        let chip = ui.g.snap_rect(rect(x, labels.t + 2.0, w, 30.0));
        ui.g.rrect(chip, 8.0, CONTROL_ON);
        ui.g.text(&text, TEXT_SIZE, false, Align::Center, chip, TEXT);
    }
    if chips.h() > 0.0 {
        trouble_chips(s, r, ui, RectF { b: chips.t + CHIP_H, ..chips }, follow);
    }
    // the caption beside the chart when there is one, else beside the line; the sentence, and more of it if it fits
    // where the gap is too narrow for a caption, both start their lines, and the sentences after them line up
    let captions = [r.dynamics.as_ref().map(|_| t("review.dynamics")), r.pedal.as_ref().map(|_| t("review.pedal"))];
    let widest = captions.iter().flatten().map(|c| ui.g.text_w(c, 14.0, false)).fold(0.0, f32::max);
    let inline = widest > map.l - 12.0 - left_end;
    let expression = |g: &mut Gfx, caption: &str, chart: RectF, row: RectF, said: &str, more: &str| {
        let beside = if chart.h() > 0.0 { chart } else { row };
        let mut row = row;
        if inline {
            g.text(caption, 14.0, false, Align::Left, row, MUTED);
            row.l += widest + 12.0;
        } else {
            g.text(caption, 14.0, false, Align::Right, RectF { l: left_end + 4.0, r: map.l - 8.0, ..beside }, MUTED);
        }
        let both = format!("{said} {more}");
        let line = if !more.is_empty() && g.text_w(&both, 16.0, false) <= row.w() { both } else { said.to_string() };
        let size = if g.text_w(&line, 16.0, false) <= row.w() { 16.0 } else { 14.0 };
        g.text(&line, size, false, Align::Left, row, SECONDARY);
    };
    if let Some(d) = &r.dynamics {
        dynamics_chart(ui.g, song, d, dyn_chart, &x_of, inline);
        expression(ui.g, t("review.dynamics"), dyn_chart, dyn_row, &d.said, &d.more);
    }
    if let Some(p) = &r.pedal {
        pedal_chart(ui.g, p, chart, &x_of);
        expression(ui.g, t("review.pedal"), chart, pedal_row, &p.said, &p.more);
    }
    if let Some(sc) = &r.score {
        passage(s, r, sc, ui.g, music);
    }
    if takes {
        let takes: Vec<String> = s.progress.takes.iter().map(|&a| percent(a)).collect();
        ui.g.text(&tf("review.takes", &[("list", &takes.join(", "))]), 18.0, false, Align::Left, takes_line, SECONDARY);
    }
    act
}
const CHIP_H: f32 = 36.0;
/// "Bars to practise  [10–12] [15–16] [4]": the passages that need practice most, most first, to pick from. The one
/// picked is white, as the chosen part of a segmented control. As many as fit.
fn trouble_chips(s: &Session, r: &mut Report, ui: &mut Ui, row: RectF, follow: Follow) {
    let caption = t("review.to_practise");
    let mut row = row;
    let w = ui.g.text_w(caption, TEXT_SIZE, false).ceil() + 14.0;
    ui.g.text(caption, TEXT_SIZE, false, Align::Left, row.cut_left(w), SECONDARY);
    for tr in r.troubles.clone() {
        let label = if tr.to - tr.from == 1 { (tr.to).to_string() } else { tf("review.span", &[("from", &(tr.from + 1)), ("to", &tr.to)]) };
        let w = ui.button_w(&label).max(CHIP_H + 8.0);
        if w > row.w() {
            break;
        }
        let picked = r.pick == Some((tr.from, tr.to));
        if ui.button(row.cut_left(w), None, &label, if picked { Look::Lit(TEXT) } else { Look::Plain }) {
            r.choose(s, (tr.from, tr.to), follow);
        }
        row.cut_left(8.0);
    }
}
/// The level written as a thin grey line over the bars, and the level played in each bar as a dot in the hand's colour,
/// pp at the bottom and ff at the top, in the player's own soft and loud. Never red: it is not the score.
/// `outside`: the gap at its left is free (the caption starts the line), and the letters stand there, clear of the dots.
fn dynamics_chart(g: &mut Gfx, song: &Song, d: &DynLine, r: RectF, x_of: &dyn Fn(f64) -> f32, outside: bool) {
    if r.h() <= 0.0 {
        return;
    }
    let inner = RectF { t: r.t + 6.0, b: r.b - 6.0, ..r };
    g.rect(inner, PANEL);
    let y = |step: f32| inner.b - 5.0 - (step.clamp(-0.3, 5.3) + 0.3) / 5.6 * (inner.h() - 10.0);
    for level in [Level::P, Level::F] {
        g.hline(inner.l, inner.r, g.snap(y(level as usize as f32)), fade(TEXT, 0.06));
    }
    // the written level, four points per bar so hairpins slope
    let mut last: Option<Pt> = None;
    for b in 0..song.bars.len() - 1 {
        let (t0, t1) = (song.bars[b].tick, song.bars[b + 1].tick);
        for k in 0..=4 {
            let tick = t0 + (t1 - t0) * k / 4;
            let Some(w) = crate::dynamics::target(song, tick.min(t1 - 1)) else { continue };
            let p = pt(x_of(song.tick_to_sec(tick as f64)), y(w));
            if let Some(q) = last {
                g.line(q, p, 1.5, MUTED);
            }
            last = Some(p);
        }
    }
    for (b, hands) in d.played.iter().enumerate() {
        let (a, z) = (x_of(song.bars[b].t), x_of(song.bars[b + 1].t));
        for (h, step) in hands.iter().enumerate() {
            if let Some(step) = step {
                let x = a + (z - a) * if h == 0 { 0.4 } else { 0.6 };
                g.circle(pt(x, y(*step)), 3.2, hand_color(if h == 0 { Hand::Left } else { Hand::Right }));
            }
        }
    }
    // which way is loud, in the music's own letters
    for (level, at) in [(Level::P, inner.b - 12.0), (Level::F, inner.t + 12.0)] {
        let (glyphs, [l, right, ..]) = score::lone_dynamic(level);
        let x = if outside { inner.l - 8.0 - right * 13.0 } else { inner.l + 6.0 - l * 13.0 };
        g.signs(&glyphs, pt(x, at + 4.0), 13.0, MUTED);
    }
}
/// One dot per change: above the middle line lifted before the chord, below it after, the band where it is on time.
/// A change where the foot did not come up at all sits on the lower edge as a ring. Never red: it is not the score.
fn pedal_chart(g: &mut Gfx, p: &PedalLine, r: RectF, x_of: &dyn Fn(f64) -> f32) {
    use crate::pedal::{LIFT_AFTER, LIFT_BEFORE};
    if r.h() <= 0.0 {
        return;
    }
    const REACH: f64 = 0.4; // seconds from the chord at the edges
    let inner = RectF { t: r.t + 6.0, b: r.b - 6.0, ..r };
    let (mid, reach) = (inner.center().y, inner.h() / 2.0 - 5.0);
    let y = |secs: f64| mid + (secs / REACH).clamp(-1.0, 1.0) as f32 * reach;
    g.rect(inner, PANEL);
    g.rect(RectF { t: y(-LIFT_BEFORE), b: y(LIFT_AFTER), ..inner }, fade(TEXT, 0.07));
    g.hline(inner.l, inner.r, mid, MUTED);
    for v in p.verdicts.iter().filter(|v| v.change) {
        let x = x_of(v.at);
        match v.lift {
            Some(l) => {
                let c = if v.fault.is_some() { TEXT } else { MUTED };
                g.vline(x, mid.min(y(l)), mid.max(y(l)), c);
                g.circle(pt(x, y(l)), 3.2, c);
            }
            None => g.ring(pt(x, inner.b - 5.0), 3.2, 1.5, TEXT),
        }
    }
}
fn cross(g: &Gfx, c: Pt, d: f32, w: f32) {
    g.line(pt(c.x - d, c.y - d), pt(c.x + d, c.y + d), w, WRONG);
    g.line(pt(c.x - d, c.y + d), pt(c.x + d, c.y - d), w, WRONG);
}
/// "Notes you played" at the left of `r` and what the marks that are really there mean, from its right end.
/// Where they do not fit side by side: shorter names for the hands, then no heading.
fn legend(g: &mut Gfx, r: RectF, s: &Session) {
    let sum = s.practice.summary();
    let mut row = r;
    let names = |right, left| [(t("review.extra"), sum.wrong > 0), (t("review.missed"), sum.missed > 0), (t(right), s.right), (t(left), s.left)];
    let width = |g: &mut Gfx, n: &[(&str, bool)]| n.iter().filter(|x| x.1).map(|x| g.text_w(x.0, 14.0, false) + 44.0).sum::<f32>();
    let room = r.w() - g.text_w(t("review.notes"), TEXT_SIZE, false) - 24.0;
    let long = names("transport.right", "transport.left");
    let shown = if width(g, &long) <= room { long } else { names("transport.right_short", "transport.left_short") };
    if width(g, &shown) <= room {
        g.text(t("review.notes"), TEXT_SIZE, false, Align::Left, r, SECONDARY);
    }
    for (i, (text, _)) in shown.into_iter().enumerate().filter(|x| x.1.1) {
        let w = g.text_w(text, 14.0, false);
        g.text(text, 14.0, false, Align::Left, row.cut_right(w), SECONDARY);
        let c = pt(row.r - 16.0, r.center().y);
        match i {
            0 => cross(g, c, 4.5, 2.2),
            1 => g.stroke(rect(c.x - 8.0, c.y - 4.5, 16.0, 9.0), 2.5, 2.0, WRONG),
            _ => g.rrect(rect(c.x - 8.0, c.y - 4.0, 16.0, 8.0), 2.0, if i == 2 { RIGHT } else { LEFT }),
        }
        row.cut_right(44.0);
    }
}
/// The weakest bars on paper: missed notes red and circled, what was played instead as a small cross.
fn passage(s: &Session, r: &Report, sc: &Score, g: &mut Gfx, area: RectF) {
    let sys = &sc.systems[0];
    g.rrect(area, 14.0, PAPER);
    let room = area.inset(14.0);
    let scale = ((room.h() - 4.0) / (sys.bottom - sys.top)).min((room.w() - 24.0) / sys.width).min(13.0);
    let x = room.l + 16.0 + (room.w() - 24.0 - sys.width * scale).max(0.0) / 2.0;
    let origin = pt(x, room.center().y - (sys.top + sys.bottom) / 2.0 * scale);
    let missed = |n: NoteId| n != NO_NOTE && s.practice.marks[n as usize] == Mark::Missed;
    g.system(sys, origin, scale, (0.0, sys.width), true, &sc.clear_rings(0, missed), &|n, _| if missed(n) { WRONG } else { INK });
    for h in (0..).zip(&sc.heads).filter(|(i, h)| h.system == 0 && missed(*i)).map(|(_, h)| h) {
        let (x, y, radius) = h.ring();
        g.ring(pt(origin.x + x * scale, origin.y + y * scale), radius * scale, 0.17 * scale, WRONG);
    }
    for &(x, y, half) in &r.crosses {
        cross(g, pt(origin.x + x * scale, origin.y + y * scale), half * scale, 0.22 * scale);
    }
}

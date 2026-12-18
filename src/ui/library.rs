//! The start screen: one suggestion, then every song in a table.
use super::falling;
use super::widgets::NoteMap;
use super::*;
use crate::keys::Keyboard;
use crate::model::Player;
use crate::progress::NextUp;
use crate::text::{Lang, Names, t, tf};

const ROW: f32 = 66.0;
const COLUMNS: [(&str, f32); 5] = [("library.song", 0.29), ("library.map", 0.30), ("library.length", 0.09), ("library.fits", 0.18), ("library.best", 0.14)];
const HALVES: [(Attached, &str); 3] = [(Attached::All, "attached.all"), (Attached::Left, "attached.left"), (Attached::Right, "attached.right")];

/// What the screen shows, worked out when it opens and when the attached keys change.
#[derive(Default)]
pub struct List {
    made_for: Option<(Attached, Lang, Names, bool)>, // its words are in the language of the moment
    rows: Vec<Row>,
    next: Option<(NextUp, String)>, // and why
    scroll: Glide,
    grab: Option<f32>, // the scroll bar is held: where the list was then
}
struct Row {
    map: NoteMap,
    about: String,
    length: String,
    fits: String,
    best: String,
    played: bool,
}
enum Go {
    Next,
    Song(usize),
    Free,
    Read,
    File,
}

/// One plain sentence about a file that cannot be used.
pub fn refusal(path: &Path, reason: &str) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let short = if name.chars().count() > 40 { name.chars().take(37).chain("...".chars()).collect() } else { name.to_string() };
    tf("library.refusal", &[("name", &short), ("why", &reason)])
}

impl List {
    fn fill(&mut self, app: &App) {
        let (lo, hi) = app.settings.attached.range();
        let row = |(e, p): (&Entry, &Progress)| {
            let secs = e.song.len.round() as u32;
            let who = match (&e.path, song::composer(&e.song)) {
                (Some(p), _) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                (None, who) => who.unwrap_or_default().into(),
            };
            Row {
                map: NoteMap::new(&e.song),
                about: format!("{who}, {}", song::key_name(e.song.key_sigs[0])),
                length: format!("{}:{:02}", secs / 60, secs % 60),
                fits: song::fit_text(song::fit(&e.song, Player { left: true, right: true, lo, hi })),
                best: match (p.best > 0.0, p.completed, p.last_day > 0) {
                    (true, ..) => percent(p.best),
                    (false, true, _) => t("library.completed").into(),
                    (false, false, true) => t("library.unfinished").into(),
                    (false, false, false) => t("library.unplayed").into(),
                },
                played: p.best > 0.0 || p.completed,
            }
        };
        self.rows = app.library.iter().zip(&app.progress).map(row).collect();
        let titles: Vec<String> = app.library.iter().map(|e| song::title(&e.song).into()).collect();
        let bpms: Vec<f64> = app.library.iter().map(|e| song::base_bpm(&e.song)).collect();
        let next = progress::next_up(&titles, &bpms, &app.progress, &|i, p| song::fit(&app.library[i].song, p), &app.settings, app.today());
        self.next = next.map(|n| {
            let why = why(&n, &app.progress, app.today(), app.settings.hear_other);
            (n, why)
        });
        self.made_for = Some(made_for(&app.settings));
    }
}
fn made_for(s: &Settings) -> (Attached, Lang, Names, bool) {
    (s.attached, s.lang, s.names, s.hear_other)
}
fn why(n: &NextUp, progress: &[Progress], today: u32, others: bool) -> String {
    let helper = match (n.left, n.right, others) {
        (true, false, true) => t("library.app_right"),
        (false, true, true) => t("library.app_left"),
        (true, false, false) => t("library.quiet_right"),
        (false, true, false) => t("library.quiet_left"),
        _ => "",
    };
    let last = progress[n.entry].last_day;
    let reason = match today.saturating_sub(last) {
        _ if n.bars.is_some() => t("library.least_known").into(),
        _ if progress.iter().all(|p| p.last_day == 0) => return helper.into(),
        _ if last == 0 => t("library.none_weak").into(),
        0 => t("library.today").into(),
        1 => t("library.yesterday").into(),
        days => tf("library.days_ago", &[("days", &days)]),
    };
    if helper.is_empty() { reason } else { format!("{reason} {helper}") }
}

pub fn frame(app: &mut App, ui: &mut Ui) {
    let mut list = std::mem::take(&mut app.list);
    if list.made_for != Some(made_for(&app.settings)) {
        list.fill(app);
    }
    let go = draw(app, &mut list, ui);
    match go {
        None => {}
        Some(Go::Next) => {
            if let Some((n, _)) = &list.next {
                start(app, n);
            }
        }
        Some(Go::Song(i)) => app.open(i),
        Some(Go::Free) => app.screen = Screen::Free,
        Some(Go::Read) => app.read_new(),
        Some(Go::File) => app.ask_file = true,
    }
    app.list = list;
}
/// Opens the player exactly as the suggestion says.
fn start(app: &mut App, n: &NextUp) {
    if n.shift != 0 && !app.settings.fit {
        app.settings.fit = true; // nothing fits as it is written
        app.settings_changed();
    }
    app.open(n.entry);
    let Some(mut s) = app.player.take() else { return };
    s.set_hands(app, n.left, n.right);
    if n.bars.is_some() {
        s.toggle_coach(app); // finds the same bars and speed
    } else {
        s.set_speed(app, n.speed);
    }
    app.player = Some(s);
}

fn draw(app: &mut App, list: &mut List, ui: &mut Ui) -> Option<Go> {
    let piano = falling::idle_piano(app, ui, Keyboard::FULL, [Default::default(); 128]);
    let mut go = None;
    let gap = if ui.g.h < 760.0 { 16.0 } else { 26.0 };
    let w = (ui.g.w - 64.0).min(1240.0);
    let x = ui.g.snap((ui.g.w - w) / 2.0);
    let line = |y: f32, h: f32| rect(x, y, w, h);

    let mut y = gap + 2.0;
    let mut row = line(y, BUTTON);
    let gear = row.cut_right(BUTTON);
    let panel = if app.panel { settings::under(gear, ui.g.h) } else { RectF::default() };
    ui.mask = [RectF::default(), panel];
    if ui.input.key(VK_ESCAPE) {
        app.panel = false;
    }
    settings::button(app, ui, gear);
    row.cut_right(14.0);
    for (label, to) in [(t("library.open"), Go::File), (t("library.read"), Go::Read), (t("library.free"), Go::Free)] {
        let width = ui.button_w(label) + 8.0;
        if ui.button(row.cut_right(width), None, label, Look::Plain) {
            go = Some(to);
        }
        row.cut_right(10.0);
    }
    ui.g.text(t("library.title"), 40.0, true, Align::Left, row, TEXT);
    if ui.input.ctrl && ui.input.key(b'O' as u32) {
        go = Some(Go::File);
    }

    y += BUTTON + 14.0;
    let mut row = line(y, BUTTON);
    let width = ui.g.text_w(t("settings.attached"), TEXT_SIZE, false).ceil() + 14.0;
    ui.g.text(t("settings.attached"), TEXT_SIZE, false, Align::Left, row.cut_left(width), SECONDARY);
    let labels = HALVES.map(|h| t(h.1));
    let width = ui.segmented_w(&labels);
    let chosen = HALVES.iter().position(|h| h.0 == app.settings.attached).unwrap_or(0);
    let control = row.cut_left(width);
    ui.g.rrect(control.inset(-1.0), 11.0, CONTROL); // an edge, because the control is as dark as the ground
    if let Some(i) = ui.segmented(control, &labels, chosen) {
        app.settings.attached = HALVES[i].0;
        app.settings_changed();
    }
    row.cut_left(18.0);
    // "Right half found" goes next to the control; a longer message gets a place of its own further down.
    let message = app.message().map(str::to_string);
    let (beside, below) = if message.as_ref().is_some_and(|m| m.chars().count() < 30) { (message, None) } else { (None, message) };
    if let Some(m) = beside {
        ui.g.text(&m, TEXT_SIZE, false, Align::Left, row, TEXT);
    }
    ui.piano_state(row, app.kbd);

    y += BUTTON + gap - 2.0;
    if let Some((n, why)) = &list.next {
        let card = line(y, 78.0);
        ui.g.rrect(card, 14.0, if ui.hover(card) && !ui.input.down { 0xFF1D1F25 } else { PANEL });
        let mut inner = RectF { l: card.l + 24.0, r: card.r - 20.0, ..card };
        let width = ui.button_w(t("library.practise")) + 24.0;
        let button = RectF { t: card.t + 15.0, b: card.t + 63.0, ..inner.cut_right(width) };
        if ui.button(button, None, t("library.practise"), Look::Primary) || ui.clicked(card) || ui.input.key(VK_SPACE) {
            go = Some(Go::Next);
        }
        inner.cut_right(20.0);
        let title = if n.bars.is_some() { tf("library.next_up", &[("text", &n.text)]) } else { n.text.clone() };
        let size = [21.0, 19.0, 17.0].into_iter().find(|&s| ui.g.text_w(&title, s, true) <= inner.w()).unwrap_or(17.0);
        ui.g.text(&title, size, true, Align::Left, RectF { t: card.t + 12.0, b: card.t + 42.0, ..inner }, TEXT);
        ui.g.text(why, TEXT_SIZE, false, Align::Left, RectF { t: card.t + 42.0, b: card.t + 66.0, ..inner }, SECONDARY);
        y += 78.0 + gap;
    }
    if let Some(i) = table(app, list, ui, RectF { t: y, b: piano.t, ..line(0.0, 0.0) }) {
        go = Some(if i < app.library.len() { Go::Song(i) } else { Go::File });
    }
    if let Some(m) = below {
        let width = (ui.g.text_w(&m, TEXT_SIZE, false) + 48.0).min(w);
        let r = rect((ui.g.w - width) / 2.0, piano.t - 64.0, width, 48.0);
        ui.g.shadow(r, 8.0, 12.0);
        ui.g.rrect(r, 8.0, CONTROL_ON);
        ui.g.text(&m, TEXT_SIZE, false, Align::Center, RectF { l: r.l + 16.0, r: r.r - 16.0, ..r }, TEXT);
    }
    if app.panel && panel.r > 0.0 {
        settings::panel(app, ui, panel);
    }
    go
}

/// The column rectangles of a table line.
fn cells(r: RectF) -> [RectF; 5] {
    let mut rest = r;
    COLUMNS.map(|(_, share)| {
        let cell = rest.cut_left(share * r.w());
        RectF { r: cell.r - 16.0, ..cell }
    })
}
/// Returns the row that was clicked; one past the songs is "Your MIDI files".
fn table(app: &mut App, list: &mut List, ui: &mut Ui, r: RectF) -> Option<usize> {
    for (cell, (name, _)) in cells(RectF { b: r.t + 20.0, ..r }).into_iter().zip(COLUMNS) {
        ui.g.text(t(name), 14.0, false, Align::Left, cell, MUTED);
    }
    let view = RectF { t: r.t + 30.0, ..r };
    ui.g.hline(r.l, r.r, view.t - 1.0, LOOP_REGION);

    let own = app.library.iter().any(|e| e.path.is_some());
    let count = list.rows.len() + !own as usize;
    let total = count as f32 * ROW + 12.0;
    // Rounded up to a whole row, so that every scroll position starts with a whole row.
    let most = ((total - view.h()).max(0.0) / ROW).ceil() * ROW;
    let bar = rect(r.r + 8.0, view.t, 16.0, view.h());
    let thumb = (view.h() * view.h() / total).max(32.0);
    if most > 0.0 && ui.holding(bar) {
        let from = *list.grab.get_or_insert(list.scroll.to);
        let to = from + (ui.input.mouse.y - ui.input.press_at.y) / (view.h() - thumb) * most;
        list.scroll = Glide::rest(to.clamp(0.0, most));
    } else {
        list.grab = None;
        // Two rows a notch; a touchpad's small turns move one row.
        let notches = ui.input.wheel * 2.0;
        let rows = if notches != 0.0 && notches.abs() < 0.5 { notches.signum() } else { notches.round() };
        let to = ((list.scroll.to / ROW).round() - rows) * ROW;
        list.scroll.go(to.clamp(0.0, most), app.now, 0.15);
    }
    if !list.scroll.done(app.now) {
        app.animate();
    }
    let scroll = ui.g.snap(list.scroll.at(app.now));

    let mut click = None;
    ui.g.clip(RectF { l: r.l - 16.0, r: r.r + 16.0, ..view });
    let first = (scroll / ROW) as usize;
    for i in (first..count).take_while(|&i| i as f32 * ROW - scroll < view.h()) {
        let line = rect(r.l, view.t + i as f32 * ROW - scroll, r.w(), ROW);
        let wide = RectF { l: line.l - 16.0, r: line.r + 8.0, ..line };
        let seen = RectF { t: wide.t.max(view.t), b: wide.b.min(view.b), ..wide };
        if ui.hover(seen) && list.grab.is_none() {
            ui.g.rrect(RectF { b: wide.b - 1.0, ..wide }, 8.0, if ui.holding(seen) { CONTROL } else { PANEL });
        }
        ui.g.hline(line.l, line.r, line.b - 1.0, CONTROL);
        if ui.clicked(seen) {
            click = Some(i);
        }
        let [name, map, length, fits, best] = cells(line);
        let (title, about, name) = match list.rows.get(i) {
            Some(row) => (song::title(&app.library[i].song), row.about.as_str(), name),
            None => (t("library.own_files"), t("library.drop"), line),
        };
        ui.g.text(title, 19.0, true, Align::Left, RectF { t: line.t + 11.0, b: line.t + 35.0, ..name }, TEXT);
        ui.g.text(about, 14.0, false, Align::Left, RectF { t: line.t + 35.0, b: line.t + 55.0, ..name }, MUTED);
        if let Some(row) = list.rows.get(i) {
            row.map.draw(ui.g, RectF { t: map.t + 13.0, b: map.b - 14.0, ..map }, 2.0);
            ui.g.text(&row.length, TEXT_SIZE, false, Align::Left, length, TEXT);
            ui.g.text(&row.fits, TEXT_SIZE, false, Align::Left, fits, TEXT);
            ui.g.text(&row.best, TEXT_SIZE, false, Align::Left, best, if row.played { TEXT } else { MUTED });
        }
    }
    ui.g.unclip();
    // The list fades out above the piano instead of being cut through a row.
    for i in 0..16 {
        let y = view.b - 32.0 + 2.0 * i as f32;
        ui.g.rect(RectF { l: r.l - 16.0, t: y, r: r.r + 16.0, b: y + 2.0 }, fade(GROUND, (i + 1) as f32 / 16.0));
    }
    if most > 0.0 {
        let t = view.t + 4.0 + scroll / most * (view.h() - thumb - 8.0);
        let hot = ui.hover(bar) || list.grab.is_some();
        ui.g.rrect(rect(bar.l + 5.0, t, 6.0, thumb), 3.0, if hot { MUTED } else { CONTROL_ON });
    }
    click
}

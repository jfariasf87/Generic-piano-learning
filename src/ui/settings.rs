//! The settings panel under the button at the right end of the header.
use super::*;
use crate::model::{Fingering, NoteTag};
use crate::progress::{Follow, OnOpen};
use crate::text::{self, Lang, Names, t, tf, tn};

const COLUMN: f32 = 360.0;
pub const WIDTH: f32 = 2.0 * COLUMN + 3.0 * 20.0;
// The taller column: language, tags and their help, finger numbers and where mistakes were made, fading, what is
// also followed and up to four lines of help.
pub const HEIGHT: f32 = 2.0 * PAD + 4.0 * CHOICE + 5.0 * HELP + 2.0 * SWITCH;
const PAD: f32 = 16.0;
const CHOICE: f32 = 76.0; // a caption, its segmented control, and the space after it
const HELP: f32 = 22.0;
const SWITCH: f32 = 42.0;
// Typical delay from key to sound in each mode, measured on a Windows 11 PC: 4.2 ms direct, 28 ms shared.
const DIRECT_MS: u32 = 4;
const SHARED_MS: u32 = 28;

/// The button that opens and closes the panel. Returns where the panel goes, under the button, or nothing when it is closed.
pub fn button(app: &mut App, ui: &mut Ui, r: RectF) -> RectF {
    if ui.button(r, Some(Icon::Settings), "", if app.panel { Look::Lit(TEXT) } else { Look::Plain }) {
        app.panel = !app.panel;
    }
    if app.panel { under(r, ui.g.h) } else { RectF::default() }
}
/// Where the panel opens below the button `r`, moved up if the window (`h` high) is too short for it.
pub fn under(r: RectF, h: f32) -> RectF {
    rect(r.r - WIDTH, (r.b + 14.0).min(h - HEIGHT - 6.0).max(0.0), WIDTH, HEIGHT)
}

/// Draws the panel in `r` (`player::panel_rect`) and applies what is clicked. True if a setting changed:
/// a song that is open but not in `app.player` at this moment must then be configured again.
pub fn panel(app: &mut App, ui: &mut Ui, r: RectF) -> bool {
    ui.mask = Default::default();
    if ui.input.released && !r.contains(ui.input.press_at) {
        app.panel = false; // a click anywhere else closes it (and does what it does there)
    }
    ui.g.shadow(r, 12.0, 18.0);
    ui.g.rrect(r, 12.0, PANEL);
    ui.g.stroke(r, 12.0, 1.0, CONTROL_ON);
    let before = app.settings.clone();
    let sound = app.sound();
    let set = &mut app.settings;
    // Two columns: how notes and the score look on the left; playing and sound on the right.
    let left_col = RectF { l: r.l + 20.0, r: r.l + 20.0 + COLUMN, t: r.t + PAD, b: r.t + PAD };
    let right_col = RectF { l: left_col.r + 20.0, r: r.r - 20.0, ..left_col };
    ui.g.vline(left_col.r + 10.0, r.t + 20.0, r.b - 20.0, HAIRLINE);

    let choice = |ui: &mut Ui, top: f32, part: RectF, caption: &str, labels: &[&str], chosen: usize| {
        ui.g.text(caption, TEXT_SIZE, false, Align::Left, RectF { t: top, b: top + 24.0, ..part }, MUTED);
        ui.segmented(RectF { t: top + 26.0, b: top + 26.0 + BUTTON, ..part }, labels, chosen)
    };
    let help = |ui: &mut Ui, top: f32, part: RectF, words: &str| {
        ui.g.text(words, 14.0, false, Align::Left, RectF { t: top - 10.0, b: top + 10.0, ..part }, MUTED);
    };

    // ---- left: language and note names side by side, tags, finger numbers, fading, the advanced mode
    let inner = left_col;
    let mut y = inner.t;
    let (mut half_l, mut half_r) = (inner, inner);
    half_l.r = inner.l + (inner.w() - 16.0) / 2.0;
    half_r.l = half_l.r + 16.0;
    let langs = Lang::all().map(Lang::name);
    if let Some(i) = choice(ui, y, half_l, t("settings.language"), &langs, set.lang as usize) {
        set.lang = Lang::all()[i];
    }
    if let Some(i) = choice(ui, y, half_r, t("settings.names"), &[t("settings.letters"), t("settings.solfege")], set.names as usize) {
        set.names = [Names::Letters, Names::Solfege][i];
    }
    y += CHOICE;
    if let Some(i) = choice(ui, y, inner, t("settings.tags"), &[t("settings.tag_note"), t("settings.tag_finger"), t("settings.tag_off")], set.tag as usize) {
        set.tag = [NoteTag::Name, NoteTag::Finger, NoteTag::Off][i];
    }
    y += CHOICE;
    let middle_c = KeySig { tick: 0, sharps: 0, minor: false };
    let tag_help = match set.tag {
        NoteTag::Name => tf("settings.help_note", &[("c4", &text::note(60, middle_c, true)), ("c", &text::note(60, middle_c, false))]),
        NoteTag::Finger => t("settings.help_finger").into(),
        NoteTag::Off => t("settings.help_off").into(),
    };
    help(ui, y, inner, &tag_help);
    y += HELP;
    let shown = [Fingering::Off, Fingering::Moves, Fingering::All];
    let at = shown.iter().position(|f| *f == set.fingering).unwrap_or(1);
    if let Some(i) = choice(ui, y, inner, t("settings.fingering"), &[t("settings.finger_off"), t("settings.finger_moves"), t("settings.finger_all")], at) {
        set.fingering = shown[i];
    }
    y += CHOICE;
    for (label, on) in [(t("settings.finger_mistakes"), &mut set.finger_mistakes), (t("settings.fade"), &mut set.fade)] {
        *on ^= ui.switch(RectF { t: y, b: y + SWITCH, ..inner }, label, *on, false);
        y += SWITCH;
    }
    let follow = [t("settings.follow_off"), t("settings.follow_dynamics"), t("settings.follow_pedal"), t("settings.follow_both")];
    if let Some(i) = choice(ui, y, inner, t("settings.follow"), &follow, set.follow as usize) {
        set.follow = Follow::ALL[i];
    }
    y += CHOICE;
    // what following does, in plain words
    let follow_help: &[&str] = match set.follow {
        Follow::Nothing => &[t("settings.follow_help"), t("settings.follow_accuracy")],
        Follow::Dynamics => &[t("settings.follow_help_pedal"), t("settings.follow_dynamics_touch"), t("settings.follow_accuracy")],
        Follow::Pedal => &[t("settings.follow_help_pedal"), t("settings.follow_pedal_sound"), t("settings.follow_accuracy")],
        Follow::Both => &[t("settings.follow_help_pedal"), t("settings.follow_dynamics_touch"), t("settings.follow_pedal_sound"), t("settings.follow_accuracy")],
    };
    for words in follow_help {
        help(ui, y, inner, words);
        y += HELP;
    }

    // ---- right: keys attached and fitting songs to them, what a song does when it opens, sound, count-in
    let inner = right_col;
    let mut y = inner.t;
    if let Some(i) = choice(ui, y, inner, t("settings.attached"), &[t("attached.all"), t("attached.left"), t("attached.right")], set.attached as usize) {
        set.attached = [Attached::All, Attached::Left, Attached::Right][i];
    }
    y += CHOICE;
    set.fit ^= ui.switch(RectF { t: y - 8.0, b: y - 8.0 + SWITCH, ..inner }, t("settings.fit"), set.fit, false);
    y += SWITCH;
    let opens = [OnOpen::Ask, OnOpen::Wait, OnOpen::Keep];
    let at = opens.iter().position(|o| *o == set.on_open).unwrap_or(0);
    if let Some(i) = choice(ui, y, inner, t("settings.on_open"), &[t("settings.open_ask"), t("settings.open_wait"), t("settings.open_keep")], at) {
        set.on_open = opens[i];
    }
    y += CHOICE;
    let direct = tf("settings.direct", &[("ms", &DIRECT_MS)]);
    let shared = tf("settings.shared", &[("ms", &SHARED_MS)]);
    if let Some(i) = choice(ui, y, inner, t("settings.sound"), &[&direct, &shared], set.shared_audio as usize) {
        set.shared_audio = i == 1;
    }
    y += CHOICE;
    help(ui, y, inner, t(if set.shared_audio { "settings.shared_help" } else { "settings.direct_help" }));
    y += HELP;
    // What is measured on the keys played since the output opened, or why there is nothing to measure.
    let measured = match sound {
        Some(s) if s.state == 3 => t("settings.sound_failed").into(),
        Some(s) if s.state == 2 && !set.shared_audio => t("settings.no_direct").into(),
        Some(s) if s.state != 0 && s.mean_ms.is_some() => tn("settings.measured", s.keys as u32, &[("ms", &format!("{:.1}", s.mean_ms.unwrap_or(0.0)))]),
        _ => t("settings.measure_hint").into(),
    };
    help(ui, y, inner, &measured);
    y += HELP;
    for (label, on) in [(t("settings.hear_other"), &mut set.hear_other), (t("settings.count_in"), &mut set.count_in)] {
        *on ^= ui.switch(RectF { t: y, b: y + SWITCH, ..inner }, label, *on, false);
        y += SWITCH;
    }
    let changed = app.settings != before;
    if changed {
        app.settings_changed();
    }
    changed
}

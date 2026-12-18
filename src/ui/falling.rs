//! Falling notes, the drawn piano, and the two hands that rest on it.
use super::player::Session;
use super::widgets::finger_badge;
use super::*;
use crate::finger::Pose;
use crate::keys::{self, Keyboard};
use crate::model::{Hand, KeySig, Level, Mastery, Note, NoteTag};
use crate::score::{self, Glyph, PED_EM, Sym};
use crate::text;
use crate::practice::Mark;
use crate::pedal;

pub const FELT_H: f32 = 5.0;
const PLAIN_WHITE: u32 = 0xFFF2F3F5;
const PLAIN_BLACK: u32 = 0xFF1B1C21;
const BLACK_H: f32 = 0.62;

/// How one key looks. The default is an untouched key.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct KeyLook {
    pub fill: u32, // 0 = the key's own colour
    pub ring: u32, // 0 = none; "press this"
    pub cross: bool, // wrong
    pub quiet: bool, // no "C4" label: something else is drawn there
}
impl KeyLook {
    /// Pressed or sounding, in the colour of the note's hand.
    pub fn lit(key: u8, hand: Hand) -> KeyLook {
        KeyLook { fill: if keys::is_black(key) { hand_dark(hand) } else { hand_color(hand) }, ..Default::default() }
    }
    /// "Press this now": the hand's pale colour, on a black key a darker shade of it; `k` < 1 fades it into the key's own.
    pub fn tint(key: u8, hand: Hand, k: f32) -> KeyLook {
        let (own, pale) = if keys::is_black(key) { (PLAIN_BLACK, mix(hand_pale(hand), PLAIN_BLACK, 0.45)) } else { (PLAIN_WHITE, hand_pale(hand)) };
        KeyLook { fill: mix(own, pale, k), ..Default::default() }
    }
    pub fn wrong() -> KeyLook {
        KeyLook { fill: WRONG, cross: true, ..Default::default() }
    }
}
pub type Looks = [KeyLook; 128];

/// Height of the piano while playing and on every screen without the big starting position.
pub fn piano_h(window_h: f32) -> f32 {
    (window_h * 0.18).clamp(120.0, 220.0)
}
/// Area of a key in the piano drawn in `r`.
pub fn key_rect(r: RectF, kb: Keyboard, key: u8) -> RectF {
    let (x, w) = kb.span(key);
    RectF { l: r.l + x * r.w(), t: r.t, r: r.l + (x + w) * r.w(), b: if keys::is_black(key) { r.t + r.h() * BLACK_H } else { r.b } }
}

/// The felt line and the keys below it, in `r`. Returns the key the mouse holds down: pass it to `App::mouse_plays`.
pub fn piano(ui: &mut Ui, r: RectF, kb: Keyboard, attached: (u8, u8), looks: &Looks) -> Option<u8> {
    let keys = RectF { t: r.t + FELT_H, ..r };
    let g = &mut *ui.g;
    g.rect(r, GROUND);
    for black in [false, true] {
        for key in (kb.lo..=kb.hi).filter(|&k| keys::is_black(k) == black) {
            let look = looks[key as usize];
            let mut k = g.snap_rect(key_rect(keys, kb, key));
            let free = key < attached.0 || key > attached.1;
            let own = match (black, free) { (false, false) => PLAIN_WHITE, (false, true) => FAINT, (true, false) => PLAIN_BLACK, (true, true) => 0xFF2E3037 };
            let px = 1.0 / g.scale;
            let round = |r: RectF, radius: f32, c: u32| g.rrect(RectF { t: r.t - FELT_H, ..r }, radius, c); // the felt covers the upper corners
            if black {
                round(k, 4.0, GROUND);
                k = RectF { l: k.l + px, r: k.r - px, b: k.b - px, ..k };
            } else {
                round(k, 5.0, 0xFF8B8F99);
                k.r -= px;
            }
            let fill = if look.fill == 0 { own } else { look.fill };
            round(k, if black { 4.0 } else { 5.0 }, fill);
            if look.ring != 0 && black {
                g.stroke(k, 4.0, 4.0, look.ring);
            }
            let c = pt(k.center().x, if black { k.b - 22.0 } else { k.b - 24.0 });
            if look.cross {
                let d = (k.w() * 0.22).min(9.0);
                for s in [-1.0, 1.0] {
                    g.line(pt(c.x - d, c.y - s * d), pt(c.x + d, c.y + s * d), (d * 0.4).max(2.0), 0xFFFFFFFF);
                }
            } else if key % 12 == 0 && !look.quiet {
                let ink = if look.fill != 0 { INK } else if free { SECONDARY } else { 0xFF4A4E58 };
                let name = text::note(key, KeySig { tick: 0, sharps: 0, minor: false }, true);
                // In proportion to the key, and 2 dip clear of its sides: "Do4" is wider than "C4".
                let size = (0.42 * k.w()).min(12.0);
                let size = size * ((k.w() - 4.0) / g.text_w(&name, size, true)).min(1.0);
                let c = k.center().x;
                g.text(&name, size, true, Align::Center, RectF { l: c - 30.0, r: c + 30.0, t: k.b - 36.0, b: k.b - 8.0 }, ink);
            }
        }
    }
    for key in (kb.lo..=kb.hi).filter(|&k| !keys::is_black(k) && looks[k as usize].ring != 0) {
        white_ring(g, keys, kb, key, looks[key as usize].ring);
    }
    ui.g.rect(RectF { b: r.t + FELT_H, ..r }, FELT);
    let m = ui.input.mouse;
    if ui.holding(keys) && keys.contains(m) { kb.at((m.x - keys.l) / keys.w(), (m.y - keys.t) / keys.h()) } else { None }
}

/// A 4 dip ring just inside the part of a white key that shows between the black keys.
fn white_ring(g: &Gfx, keys: RectF, kb: Keyboard, key: u8, c: u32) {
    let k = g.snap_rect(key_rect(keys, kb, key));
    let black = |n: u8| (kb.lo..=kb.hi).contains(&n) && keys::is_black(n);
    let (d, rad) = (2.0, 3.0); // half the line, and the key's corner radius less that
    let left = if black(key - 1) { let b = g.snap_rect(key_rect(keys, kb, key - 1)); (b.r, b.b) } else { (k.l, k.t) };
    let right = if black(key + 1) { let b = g.snap_rect(key_rect(keys, kb, key + 1)); (b.l, b.b) } else { (k.r, k.t) };
    let (l, r, t, b) = (k.l + d, k.r - 1.0 / g.scale - d, k.t + d, k.b - d);
    let line = |x: f32, y: f32| [(x, y), (x, y), (x, y)];
    let bend = 0.45 * rad; // a quarter circle as one cubic: control points a little short of the corner
    let path = [
        line(right.0 - d, t),
        line(right.0 - d, right.1 + d),
        line(r, right.1 + d),
        line(r, b - rad),
        [(r, b - rad + bend), (r - rad + bend, b), (r - rad, b)],
        line(l + rad, b),
        [(l + rad - bend, b), (l, b - rad + bend), (l, b - rad)],
        line(l, left.1 + d),
        line(left.0 + d, left.1 + d),
        line(left.0 + d, t),
    ];
    g.outline(&g.path(pt(left.0 + d, t), &path), 2.0 * d, c);
}

/// The piano at the bottom of a screen without a running song. Keys that are down look pressed where `looks` has no colour. Returns its area.
pub fn idle_piano(app: &mut App, ui: &mut Ui, kb: Keyboard, mut looks: Looks) -> RectF {
    let h = ui.g.h;
    let r = RectF { l: 0.0, t: ui.g.snap(h - FELT_H - piano_h(h)), r: ui.g.w, b: h };
    for (k, look) in (0u8..).zip(&mut looks).filter(|(k, l)| app.held >> k & 1 == 1 && l.fill == 0) {
        look.fill = if keys::is_black(k) { MUTED } else { SECONDARY };
    }
    let pressed = piano(ui, r, kb, app.settings.attached.range(), &looks);
    app.mouse_plays(pressed);
    r
}

pub const PEDAL_H: f32 = 28.0;
pub fn pedal_w(g: &mut Gfx) -> f32 {
    g.text_w(text::t("widgets.pedal"), 15.0, true).ceil() + 24.0
}
/// "Pedal" with its left end at `x` and its middle at `cy`, once the keyboard has sent a pedal event in this run (it cannot
/// say that one is plugged in). Lit while the foot is down. Returns its area; empty when there is nothing to show.
pub fn pedal(ui: &mut Ui, app: &App, x: f32, cy: f32) -> RectF {
    if !app.pedal_seen {
        return RectF::default();
    }
    let word = text::t("widgets.pedal");
    let w = pedal_w(ui.g);
    let r = ui.g.snap_rect(rect(x, cy - PEDAL_H / 2.0, w, PEDAL_H));
    let (bg, fg) = if app.pedal { (TEXT, GROUND) } else { (CONTROL, MUTED) };
    ui.g.rrect(r, 6.0, bg);
    ui.g.text(word, 15.0, true, Align::Center, r, fg);
    r
}

/// The dynamics meter, beside the "Pedal" pill while dynamics are followed: `pp` and `ff` at the ends of a faint track
/// with a tick per level, the level written now as a hollow ring and the player's last few presses as a dot. Quiet on
/// purpose: no red and no words while playing.
const METER_TRACK: f32 = 120.0;
const METER_SIZE: f32 = 17.0; // the dynamics letters, as on the rail
const METER_PAD: f32 = 10.0;
/// The ink of `pp` and of `ff` from their origins, in DIPs: (left, width).
fn meter_signs() -> ((f32, f32), (f32, f32)) {
    let (_, [pl, pr, ..]) = score::lone_dynamic(Level::Pp);
    let (_, [fl, fr, ..]) = score::lone_dynamic(Level::Ff);
    ((pl * METER_SIZE, (pr - pl) * METER_SIZE), (fl * METER_SIZE, (fr - fl) * METER_SIZE))
}
pub fn meter_w() -> f32 {
    let ((_, pp), (_, ff)) = meter_signs();
    (4.0 * METER_PAD + pp + ff + METER_TRACK).ceil()
}
/// The meter with its left end at `x` and its middle at `cy`. `written` and `played` are steps, pp = 0 to ff = 5.
/// `alpha` below 1 lets a note landing under it show through.
pub fn meter(g: &mut Gfx, x: f32, cy: f32, written: Option<f32>, played: Option<f32>, alpha: f32) -> RectF {
    let ((pl, pw), (fl, fw)) = meter_signs();
    let r = g.snap_rect(rect(x, cy - PEDAL_H / 2.0, meter_w(), PEDAL_H));
    g.rrect(r, 6.0, fade(CONTROL, alpha));
    let base = r.center().y + 0.23 * METER_SIZE; // the letters' ink in the middle, as on the rail's pills
    g.signs(&score::lone_dynamic(Level::Pp).0, pt(r.l + METER_PAD - pl, base), METER_SIZE, fade(MUTED, alpha));
    g.signs(&score::lone_dynamic(Level::Ff).0, pt(r.r - METER_PAD - fw - fl, base), METER_SIZE, fade(MUTED, alpha));
    let a = r.l + 2.0 * METER_PAD + pw;
    let x_of = |step: f32| a + step.clamp(-0.3, 5.3) / 5.0 * METER_TRACK;
    let y = r.center().y;
    g.hline(a, a + METER_TRACK, y, fade(TEXT, 0.14 * alpha));
    for i in 0..6 {
        g.vline(g.snap(x_of(i as f32)), y - 4.0, y + 4.0, fade(TEXT, 0.22 * alpha));
    }
    if let Some(w) = written {
        g.ring(pt(x_of(w), y), 6.0, 1.5, fade(SECONDARY, alpha));
    }
    if let Some(p) = played {
        g.circle(pt(x_of(p), y), 4.0, fade(TEXT, alpha));
    }
    r
}
/// Whether a note falls through `area` (in the lanes `r`) now: then what stands there gives way to it.
pub fn note_under(r: RectF, s: &Session, area: RectF) -> bool {
    let pos = s.pos;
    let (a, b) = (pos + ((r.b - area.b) / s.fall) as f64, pos + ((r.b - area.t) / s.fall) as f64);
    let (i0, i1) = keys::visible(&s.song.notes, pos, b, s.longest);
    s.song.notes[i0..i1].iter().any(|n| {
        let k = key_rect(r, s.kb, n.key);
        n.t1 > a && n.t0 < b && k.r > area.l && k.l < area.r
    })
}

/// The 88 keys in small, bright where the big piano shows them. Its right bottom corner is (x, y). True when clicked.
pub fn miniature(ui: &mut Ui, x: f32, y: f32, kb: Keyboard) -> bool {
    let r = ui.g.snap_rect(rect(x - 176.0, y - 28.0, 176.0, 28.0));
    let bg = if ui.hover(r) { CONTROL_ON } else { CONTROL };
    ui.g.rrect(r, 5.0, bg);
    let small = r.inset(4.0);
    for black in [false, true] {
        for key in (21..=108).filter(|&k| keys::is_black(k) == black) {
            let k = key_rect(small, Keyboard::FULL, key);
            let c = match ((kb.lo..=kb.hi).contains(&key), black) { (true, false) => TEXT, (true, true) => INK, (false, false) => 0xFF5A5E69, (false, true) => CONTROL };
            ui.g.rect(RectF { r: k.r - if black { 0.0 } else { 0.5 }, ..k }, c);
        }
    }
    ui.clicked(r)
}

/// The notes on their way to the keys. `show` 0..=1: opacity of everything that falls. `pedal_shown`: the "Pedal" pill
/// or the dynamics meter stands at the lower left corner, which the rail of dynamics keeps clear of.
pub fn lanes(ui: &mut Ui, r: RectF, s: &Session, settings: &Settings, show: f32, pedal_shown: bool) {
    let g = &mut *ui.g;
    g.clip(r);
    for c in (s.kb.lo + 1..=s.kb.hi).filter(|k| k % 12 == 0) {
        g.vline(key_rect(r, s.kb, c).l, r.t, r.b, fade(CONTROL, show));
    }
    if show > 0.0 {
        let bar = |i: u32| s.song.bars[i as usize].t;
        let (from, until) = s.region.map_or((f64::NEG_INFINITY, f64::INFINITY), |(a, b)| (bar(a), bar(b)));
        // Without a count-in between the passes the next one follows at once: show it coming instead of what comes after the loop.
        let seamless = s.region.is_some() && (s.wait || !settings.count_in);
        let passes: &[(f64, bool)] = if seamless { &[(0.0, true), (until - from, true)] } else { &[(0.0, false)] };
        g.snap_text = false;
        // The written pedal and dynamics only for what the person follows: the score shows them always, as in print,
        // but here they are a training aid, and a band in every bar would clutter the notes of someone without a pedal.
        if settings.follow.pedal() {
            let bands = pedal::bands(&s.song);
            for &(shift, cut) in passes.iter().filter(|_| !bands.is_empty()) {
                band_pass(g, r, s, &bands, show, (from, until), shift, cut);
            }
        }
        if settings.follow.dynamics() && !s.song.dynamics.is_empty() {
            let floor = r.b - 10.0 - if pedal_shown { PEDAL_H + 8.0 } else { 0.0 };
            rail(g, r, s, show, (from, until), passes, floor);
        }
        let tags = Tags::new(g, r, s, settings.tag);
        for &(shift, cut) in passes {
            note_pass(g, r, s, &tags, settings, show, (from, until), shift, cut);
        }
        g.snap_text = true;
    }
    g.unclip();
}

/// The pedal band: a very faint tint across the lanes from press to lift, with crisp edges a little stronger, so that
/// the foot reads its "note" like the hands read theirs. A legato change is the narrow gap between two bands.
const BAND: f32 = 0.05;
const BAND_EDGE: f32 = 0.10; // under a bar line's contrast, which a band's edge must not be taken for
/// Font size of the "Ped." on the first band of a passage, which says what the bands are.
const PED_SIZE: f32 = 56.0;

/// The pedal bands of one pass, as `note_pass` draws its notes: `shift` seconds later, dim outside from..until.
#[allow(clippy::too_many_arguments)]
fn band_pass(g: &mut Gfx, r: RectF, s: &Session, bands: &[(f64, f64, bool)], show: f32, (from, until): (f64, f64), shift: f64, cut: bool) {
    let pos = s.pos - shift;
    let y_of = |t: f64| r.b - ((t - pos) * s.fall as f64) as f32;
    let far = pos + (r.h() / s.fall) as f64;
    let (lo, hi) = (if shift > 0.0 { from } else { f64::NEG_INFINITY }, if cut { until } else { f64::INFINITY });
    let lit = from.max(s.count_to); // as the notes: dim before a count-in ends and outside the loop
    let k = |t: f64| show * if t < lit || t >= until { 0.25 } else { 1.0 };
    let edge = g.snap(1.0).max(1.0 / g.scale);
    for &(a0, b, first) in bands {
        let (a, b) = (a0.max(lo), b.min(hi));
        if a >= b || b < pos || a > far {
            continue;
        }
        for (p, q) in [(a, b.min(lit)), (a.max(lit), b.min(until)), (a.max(until).max(lit), b)] {
            if p < q {
                g.rect(RectF { l: r.l, t: g.snap(y_of(q)), r: r.r, b: g.snap(y_of(p)) }, fade(TEXT, BAND * k(p)));
            }
        }
        // the lower edge is the press, the upper one the lift; both inside the band, so a change keeps its gap
        let (down, up) = (g.snap(y_of(a)), g.snap(y_of(b)));
        g.rect(RectF { l: r.l, t: down - edge, r: r.r, b: down }, fade(TEXT, BAND_EDGE * k(a)));
        g.rect(RectF { l: r.l, t: up, r: r.r, b: up + edge }, fade(TEXT, BAND_EDGE * k(b - 1e-6)));
        if first && a == a0 {
            let ped = Glyph { x: 0.0, y: 0.0, sym: Sym::Ped, arg: 0, flip: false, size: 1.0 / PED_EM, note: crate::model::NO_NOTE };
            let w = score::PED_W / PED_EM * PED_SIZE;
            g.signs(&[ped], pt(r.r - 18.0 - w, down - edge - 5.0), PED_SIZE, fade(TEXT, 0.4 * k(a)));
        }
    }
}

/// The dynamics rail at the left edge: marks on small pills, left-aligned with the "Pedal" pill below them.
const RAIL_X: f32 = 16.0;
const PILL_H: f32 = 22.0;
const PILL_GAP: f32 = 4.0;
const PILL_PAD: f32 = 7.0;
const DYN_SIZE: f32 = 19.0; // Times New Roman Bold Italic, as in the score
const WORD_SIZE: f32 = 16.0;
/// A hairpin's widest opening, the longest one drawn as a wedge (song seconds), and the dashes after "cresc." and
/// "dim.": length and period.
const WEDGE: f32 = 12.0;
const WEDGE_LONGEST: f64 = 1.25;
const DASH: (f32, f32) = (5.0, 11.0);

enum Sign {
    Level(Level),
    Word(bool), // "cresc." (true) or "dim."
}
struct Pill {
    y: f32, // lower edge
    sign: Sign,
    a: f32,
}
/// A hairpin, or the dashes after a long one's word: from y0 (lower, earlier) to y1, opening `open` there (None: dashes).
struct Trail {
    y0: f32,
    y1: f32,
    open: Option<(f32, f32)>,
    a: f32,
}

/// The written dynamics riding down at the left edge. A mark's pill reaches the floor when it begins and waits there,
/// like the name on a held note, so the level in force is always in view, until the next one pushes it out.
/// A short hairpin is a thin wedge along time, opening upwards for a crescendo. A longer one is written "cresc." or
/// "dim." with dashes up to where it arrives: along time even two bars of a slow piece run far past the lanes' height,
/// and a wedge that long shows as two parallel lines. The word reads at a glance, and while it waits at the floor it
/// says what to do now.
fn rail(g: &mut Gfx, r: RectF, s: &Session, show: f32, (from, until): (f64, f64), passes: &[(f64, bool)], floor: f32) {
    let song = &s.song;
    let sec = |tick: u32| song.tick_to_sec(tick as f64);
    let lit = from.max(s.count_to);
    let k = |t: f64| show * if t < lit || t >= until { 0.25 } else { 1.0 };
    let (mut pills, mut trails) = (vec![], vec![]);
    for &(shift, cut) in passes {
        let pos = s.pos - shift;
        let y_of = |t: f64| r.b - ((t - pos) * s.fall as f64) as f32;
        let (lo, hi) = (if shift > 0.0 { from } else { f64::NEG_INFINITY }, if cut { until } else { f64::INFINITY });
        let mut marks: Vec<(f64, Level)> = song.dynamics.iter().map(|m| (sec(m.tick), m.level)).filter(|m| (lo..hi).contains(&m.0)).collect();
        // the next pass begins with the level in force where the loop starts
        let in_force = song.dynamics.iter().rev().find(|m| sec(m.tick) <= from);
        if let Some(m) = in_force.filter(|_| shift > 0.0 && marks.first().is_none_or(|m| m.0 > from + 1e-6)) {
            marks.insert(0, (from, m.level));
        }
        let marked = |t: f64| marks.iter().any(|m| (m.0 - t).abs() < 1e-6);
        // a pill waiting at the floor stands for the level now
        pills.extend(marks.iter().map(|&(t, level)| Pill { y: y_of(t), sign: Sign::Level(level), a: k(t.max(pos)) }));
        for h in &song.hairpins {
            let (t0, t1) = (sec(h.tick0), sec(h.tick1));
            let (a, b) = (t0.max(lo), t1.min(hi));
            if a >= b {
                continue;
            }
            let low = y_of(a) - if marked(a) { PILL_H + PILL_GAP } else { 0.0 };
            let high = y_of(b) + if marked(b) { PILL_GAP } else { 0.0 };
            if t1 - t0 > WEDGE_LONGEST {
                pills.push(Pill { y: low, sign: Sign::Word(h.cresc), a: k(a.max(pos)) });
                trails.push(Trail { y0: low - PILL_H - PILL_GAP, y1: high, open: None, a: k(a) });
            } else {
                let open = |t: f64| WEDGE * if h.cresc { (t - t0) / (t1 - t0) } else { (t1 - t) / (t1 - t0) } as f32;
                trails.push(Trail { y0: low, y1: high, open: Some((open(a), open(b))), a: k(a) });
            }
        }
    }
    // the earliest lowest; each waits at the floor, and the one after it pushes it down under the floor's edge
    pills.sort_by(|a, b| b.y.total_cmp(&a.y));
    for p in &mut pills {
        p.y = p.y.min(floor);
    }
    for i in (1..pills.len()).rev() {
        pills[i - 1].y = pills[i - 1].y.max(pills[i].y + PILL_GAP + PILL_H);
    }
    for p in pills.iter_mut().filter(|p| p.y > floor) {
        p.a *= (1.0 - (p.y - floor) / PILL_H).max(0.0); // and fades as it goes
    }
    g.clip(RectF { b: floor, ..r });
    let x = RAIL_X + (PILL_H + 6.0) / 2.0; // the middle of the narrowest pill
    for t in trails.iter().filter(|t| t.y1 < floor && t.y0 > r.t) {
        let c = fade(MUTED, 0.7 * t.a);
        match t.open {
            Some((o0, o1)) => {
                for side in [-0.5, 0.5] {
                    g.line(pt(x + side * o0, t.y0), pt(x + side * o1, t.y1), 1.25, c);
                }
            }
            None => {
                let mut y = t.y0;
                while y - DASH.0 >= t.y1 {
                    g.line(pt(x, y), pt(x, y - DASH.0), 1.5, c);
                    y -= DASH.1;
                }
            }
        }
    }
    for p in pills.iter().filter(|p| p.y > r.t && p.y - PILL_H < floor) {
        let (glyphs, ink, size, left) = match p.sign {
            Sign::Level(level) => {
                let (glyphs, [l, r, ..]) = score::lone_dynamic(level);
                (glyphs, (r - l) * DYN_SIZE, DYN_SIZE, l * DYN_SIZE)
            }
            Sign::Word(cresc) => {
                let (glyphs, adv, _) = score::lone_word(cresc);
                (glyphs, adv * WORD_SIZE, WORD_SIZE, 0.0)
            }
        };
        let w = (ink + 2.0 * PILL_PAD).max(PILL_H + 6.0);
        let pill = g.snap_rect(rect(RAIL_X, p.y - PILL_H, w, PILL_H));
        g.rrect(pill, 6.0, fade(CONTROL, p.a));
        // the letters' ink (x-height and ascender above the baseline, tails below) in the middle of the pill
        let base = pill.center().y + if matches!(p.sign, Sign::Level(_)) { 0.23 * DYN_SIZE } else { 0.22 * WORD_SIZE };
        g.signs(&glyphs, pt(pill.center().x - ink / 2.0 - left, base), size, fade(TEXT, p.a));
    }
    g.unclip();
}

/// The notes as they fall, `shift` seconds later than written. Those outside from..until are dim; `cut`: none after `until`.
#[allow(clippy::too_many_arguments)]
fn note_pass(g: &mut Gfx, r: RectF, s: &Session, tags: &Tags, settings: &Settings, show: f32, (from, until): (f64, f64), shift: f64, cut: bool) {
    let pos = s.pos - shift;
    let y_of = |t: f64| r.b - ((t - pos) * s.fall as f64) as f32;
    let far = pos + (r.h() / s.fall) as f64;
    let px = 1.0 / g.scale;
    for b in s.song.bars.iter().filter(|b| b.t >= pos && b.t <= far && (!cut || b.t <= until) && (shift == 0.0 || b.t >= from)) {
        let y = y_of(b.t);
        g.rect(RectF { l: r.l, t: y - px, r: r.r, b: y }, fade(0xFF2F323B, show));
    }
    let nobody = !s.left && !s.right;
    let (i0, i1) = keys::visible(&s.song.notes, pos, far, s.longest);
    for black in [false, true] {
        for i in i0..i1 {
            let n = &s.song.notes[i];
            if keys::is_black(n.key) != black || n.t1 <= pos || (cut && n.t0 >= until) || (shift > 0.0 && n.t0 < from) {
                continue;
            }
            let mark = if shift > 0.0 && s.practice.marks[i] != Mark::Auto { Mark::Pending } else { s.practice.marks[i] };
            let bar = s.song.bar_at(n.t0);
            let a = show * if n.t0 < from.max(s.count_to) || n.t0 >= until { 0.25 }
                else if mark == Mark::Auto && !nobody { 0.45 }
                else if settings.fade && mark != Mark::Missed && mark != Mark::Auto && s.coach.is_none() && !s.stuck { progress::fade(s.mastery.get(bar).copied().unwrap_or(Mastery::New)) }
                else { 1.0 };
            if a <= 0.004 {
                continue;
            }
            let fingered = s.fingered.get(i).copied().unwrap_or(false);
            note(g, r, s, tags, n, y_of(n.t0), y_of(n.t1), a, mark, nobody, fingered);
        }
    }
}

/// Width of the falling note of `key`: narrower than a white key when the piano is cropped (its keys are wide).
fn note_w(r: RectF, kb: Keyboard, key: u8) -> f32 {
    key_rect(r, kb, key).w() * if kb.whites() <= 30 && !keys::is_black(key) { 0.74 } else { 0.94 }
}

/// How the tags look, decided once for all the notes on screen from the widest name and the narrowest note of the song,
/// so that they do not change size or style from one note to the next.
enum TagLook {
    None,
    Finger(f32),     // circle diameter
    Inside(f32),     // name in the note, this size
    Pill,            // name on a dark pill over the note
}
struct Tags {
    look: TagLook,
    size: f32, // the height the tag needs on the note
}
impl Tags {
    fn new(g: &mut Gfx, r: RectF, s: &Session, tag: NoteTag) -> Tags {
        let used = s.song.notes.iter().fold(0u128, |m, n| m | 1 << n.key);
        let keys = || (0..128u8).filter(move |k| used >> k & 1 == 1);
        let narrow = keys().map(|k| note_w(r, s.kb, k)).fold(f32::INFINITY, f32::min);
        let size = 28.0f32.min(narrow - 4.0);
        let look = match tag {
            NoteTag::Finger if size >= 12.0 => TagLook::Finger(size),
            NoteTag::Name => {
                // 3 dip clear of the note's sides; then the pill, which may stand out over the sides like the finger circle
                let widest = keys().map(|k| s.names[k as usize].0.as_str()).max_by(|a, b| g.text_w(a, 18.0, true).total_cmp(&g.text_w(b, 18.0, true))).unwrap_or("");
                match [18.0, 16.0, 14.5, 13.0, 11.5].into_iter().find(|&size| g.text_w(widest, size, true) <= narrow - 6.0) {
                    Some(size) => TagLook::Inside(size),
                    None if narrow >= 14.0 => TagLook::Pill,
                    None => TagLook::None,
                }
            }
            _ => TagLook::None,
        };
        Tags { look, size }
    }
}

/// `fingered`: a mistake was made in its bar: its finger number shows whatever the tags are, the name above it if
/// there is room.
#[allow(clippy::too_many_arguments)]
fn note(g: &mut Gfx, r: RectF, s: &Session, tags: &Tags, n: &Note, bottom: f32, top: f32, a: f32, mark: Mark, nobody: bool, fingered: bool) {
    let black = keys::is_black(n.key);
    let k = key_rect(r, s.kb, n.key);
    let w = note_w(r, s.kb, n.key);
    let (l, w) = (g.snap(k.center().x - w / 2.0), g.snap(w));
    let body = RectF { l, t: (top + 4.0).min(bottom - 6.0), r: l + w, b: bottom };
    let radius = 8.0f32.min(body.h() / 2.0).min(w / 2.0);
    let color = if black { hand_dark(n.hand) } else { hand_color(n.hand) };
    if mark == Mark::Missed {
        g.rrect(body, radius, fade(color, 0.2 * a));
        g.stroke(body, radius, 2.5, fade(WRONG, a));
        return;
    }
    g.rrect(body, radius, fade(color, a));
    if mark == Mark::Auto && !nobody {
        return; // the app's own notes: nothing to read on them
    }
    // The tag rides on the lower end of the note, then waits just above the key line until the note is over.
    let size = tags.size;
    let y = (body.b.min(r.b) - 4.0 - size / 2.0).max(body.t + 2.0 + size / 2.0);
    if body.h() < size || y - size / 2.0 > r.b {
        return;
    }
    let mut c = pt(body.center().x, y);
    let name = &s.names[n.key as usize].0;
    if fingered && n.finger > 0 && size >= 12.0 && !matches!(tags.look, TagLook::Finger(_)) {
        finger_badge(g, c, size / 2.0, n.finger, fade(INK, a), fade(PAPER, a));
        c.y -= size + 4.0; // the name, if any, one place up
        if c.y - size / 2.0 < body.t + 2.0 {
            return;
        }
    }
    match tags.look {
        TagLook::Finger(d) if n.finger > 0 => finger_badge(g, c, d / 2.0, n.finger, fade(INK, a), fade(PAPER, a)),
        TagLook::Inside(size) => g.text(name, size, true, Align::Center, rect(c.x - 40.0, c.y - 20.0, 80.0, 40.0), fade(GROUND, a)),
        TagLook::Pill => {
            let half = g.text_w(name, 16.0, true) / 2.0 + 6.0;
            let pill = g.snap_rect(rect(c.x - half, c.y - 11.0, 2.0 * half, 22.0));
            g.rrect(pill, 6.0, fade(INK, a));
            g.text(name, 16.0, true, Align::Center, pill, fade(hand_pale(n.hand), a));
        }
        _ => {}
    }
}

/// A big number over `r`, readable on top of falling notes.
pub fn numeral(g: &mut Gfx, r: RectF, n: u32) {
    let (c, size) = (r.center(), 96.0f32.min(r.h() * 0.8));
    for i in 0..8 {
        g.circle(c, size * (0.85 - 0.06 * i as f32), fade(GROUND, 0.16));
    }
    g.text(&n.to_string(), size, true, Align::Center, RectF { l: c.x - 200.0, r: c.x + 200.0, ..r }, TEXT);
}

/// Where the fingertips of a pose touch the piano drawn in `r`. Index 0 = thumb.
fn tips(r: RectF, kb: Keyboard, pose: &Pose) -> [Pt; 5] {
    let h = r.h();
    std::array::from_fn(|i| {
        let k = key_rect(r, kb, pose.keys[i]);
        let y = if keys::is_black(pose.keys[i]) { BLACK_H * h - 24.0 } else { [0.86, 0.745, 0.71, 0.735, 0.79][i] * h };
        pt(k.center().x, r.t + y)
    })
}

/// A relaxed hand seen from above, reaching in over the near edge of the keys. One closed outline, so it has one even tone.
pub fn hand(g: &mut Gfx, r: RectF, kb: Keyboard, pose: &Pose, hand: Hand, alpha: f32) {
    let tips = tips(r, kb, pose);
    let key = r.w() / kb.whites() as f32;
    let width = (key * 0.58).clamp(33.0, 58.0).min(key * 1.2); // of a finger; neighbours' badges must not overlap
    let m = if hand == Hand::Right { 1.0 } else { -1.0 }; // the left hand is the mirror image
    let shape = g.smooth(&outline(&tips, width, r.b, m));
    g.clip(r);
    g.fill(&shape, fade(INK, 0.58 * alpha));
    g.unclip();
    for (i, t) in tips.iter().enumerate().filter(|(i, _)| pose.marked[*i]) {
        let (bg, fg) = if pose.plays[i] { (hand_color(hand), GROUND) } else { (INK, PAPER) };
        finger_badge(g, *t, width * 0.4, i as u8 + 1, fade(bg, alpha), fade(fg, alpha));
    }
}

/// Points around the hand, thumb side first. Proportions are in finger widths (`f`).
fn outline(tips: &[Pt; 5], f: f32, floor: f32, m: f32) -> Vec<Pt> {
    let mid = (tips[1].x + tips[2].x + tips[3].x + tips[4].x) / 4.0;
    // Knuckles: evenly spaced, pulled part of the way towards where each finger points.
    let root = |i: usize| {
        let even = mid + m * (i as f32 - 2.5) * f * 1.2;
        pt(even + (tips[i].x - even) * 0.4, tips[i].y + f * 2.7)
    };
    // Side outline of a finger at `along` widths below the tip's centre; `side` -1 = thumb side.
    let edge = |tip: Pt, root: Pt, along: f32, half: f32, side: f32| {
        let len = (root.x - tip.x).hypot(root.y - tip.y);
        let (dx, dy) = ((root.x - tip.x) / len, (root.y - tip.y) / len);
        pt(tip.x + dx * along * f + m * side * dy * half * f, tip.y + dy * along * f - m * side * dx * half * f)
    };
    let mut p = vec![];
    // (distance from the tip, half width): nail, last joint, middle bone, knuckle joint
    let finger: [(f32, f32); 4] = [(0.2, 0.47), (0.6, 0.47), (1.0, 0.51), (1.4, 0.56)];
    let cap = |p: &mut Vec<Pt>, tip: Pt, root: Pt, w: f32| {
        for a in [-65f32, -35.0, 0.0, 35.0, 65.0] {
            let (s, c) = a.to_radians().sin_cos();
            p.push(edge(tip, root, -0.5 * w * c, 0.47 * w * s.abs(), if a < 0.0 { -1.0 } else { 1.0 }));
        }
    };
    // thumb: shorter, wider, coming in from the side
    let thumb = tips[0];
    let heel = pt(thumb.x + (root(1).x - thumb.x) * 0.62, thumb.y + f * 3.0);
    p.push(pt(heel.x - m * 0.9 * f, floor + 4.0 * f));
    let joints = [(1.9, 0.68), (1.35, 0.6), (0.8, 0.54), (0.3, 0.55)];
    p.extend(joints.iter().map(|&(d, h)| edge(thumb, heel, d, h, -1.0)));
    cap(&mut p, thumb, heel, 1.12);
    p.extend(joints.iter().rev().take(3).map(|&(d, h)| edge(thumb, heel, d, h, 1.0)));
    let first = edge(tips[1], root(1), 1.95, 0.52, -1.0);
    p.push(pt((p[p.len() - 1].x + first.x) / 2.0, (first.y + 0.9 * f).max(thumb.y + 1.7 * f)));
    for i in 1..5 {
        let (tip, root_i) = (tips[i], root(i));
        p.extend(finger.iter().rev().map(|&(d, h)| edge(tip, root_i, d, h, -1.0)));
        cap(&mut p, tip, root_i, 1.0);
        p.extend(finger.iter().map(|&(d, h)| edge(tip, root_i, d, h, 1.0)));
        if i < 4 {
            // the web of skin between two fingers: deeper the wider they are spread
            let (a, b) = (edge(tip, root_i, 1.5, 0.57, 1.0), edge(tips[i + 1], root(i + 1), 1.5, 0.57, -1.0));
            p.push(pt((a.x + b.x) / 2.0, a.y.max(b.y) + (0.7 * (b.x - a.x).abs()).min(2.0 * f)));
        }
    }
    let last = root(4);
    p.push(pt(last.x + m * 0.75 * f, last.y + 0.6 * f));
    p.push(pt(last.x + m * 0.5 * f, floor + 4.0 * f));
    p
}

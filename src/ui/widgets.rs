//! Immediate-mode controls: each call draws itself and reports what the mouse did to it. Nothing is kept between frames.
use super::*;
use crate::model::{Hand, Song};

/// What the window collected since the last frame.
#[derive(Default, Clone)]
pub struct Input {
    pub mouse: Pt, // outside the window: (-1, -1)
    pub moved: bool,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub double: bool,
    pub press_at: Pt, // where the button went down; a click starts and ends in the same control
    pub wheel: f32,   // notches, positive = away from the person
    pub keys: Vec<Key>,
    pub dropped: Vec<PathBuf>,
    pub ctrl: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub vk: u32,
    pub scan: u16,
    pub down: bool, // auto-repeat is already filtered out
}
impl Input {
    /// A virtual key went down.
    pub fn key(&self, vk: u32) -> bool {
        self.keys.iter().any(|k| k.down && k.vk == vk)
    }
}

/// Handed to everything that draws. `mask`: areas covered by something drawn later, where the mouse does not reach what is below.
pub struct Ui<'a> {
    pub g: &'a mut Gfx,
    pub input: &'a Input,
    pub mask: [RectF; 2],
    pub resize_cursor: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Plain,
    Primary,   // the one white button of a screen
    Lit(u32),  // switched on, in this colour
    Disabled,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Back,
    Restart,
    Play,
    Pause,
    Settings,
    Minus,
    Plus,
    Listen, // a loudspeaker with two waves
}
pub const BUTTON: f32 = 44.0; // height of every control
pub const TEXT_SIZE: f32 = 16.0;

impl Ui<'_> {
    pub fn hover(&self, r: RectF) -> bool {
        let m = self.input.mouse;
        r.contains(m) && !self.mask.iter().any(|k| k.contains(m))
    }
    /// The button went down in `r` and is still down, wherever the mouse is now.
    pub fn holding(&self, r: RectF) -> bool {
        let p = self.input.press_at;
        self.input.down && r.contains(p) && !self.mask.iter().any(|k| k.contains(p))
    }
    pub fn clicked(&self, r: RectF) -> bool {
        self.input.released && r.contains(self.input.press_at) && self.hover(r)
    }

    pub fn button_w(&mut self, label: &str) -> f32 {
        self.g.text_w(label, TEXT_SIZE, false).ceil() + 32.0
    }
    pub fn button(&mut self, r: RectF, icon: Option<Icon>, label: &str, look: Look) -> bool {
        let on = look != Look::Disabled;
        let (bg, fg) = match look {
            Look::Plain => (CONTROL, TEXT),
            Look::Primary => (TEXT, GROUND),
            Look::Lit(c) => (c, if c == CONTROL_ON { TEXT } else { GROUND }),
            Look::Disabled => (CONTROL, FAINT),
        };
        let bg = match () {
            _ if on && self.holding(r) && self.hover(r) => mix(bg, GROUND, 0.25),
            _ if on && self.hover(r) && !self.input.down => mix(bg, 0xFFFFFFFF, if look == Look::Plain { 0.07 } else { 0.3 }),
            _ => bg,
        };
        let r = self.g.snap_rect(r);
        self.g.rrect(r, 8.0, bg);
        let mut inner = r.inset(0.0);
        if let Some(i) = icon {
            let x = if label.is_empty() { r.center().x } else { r.l + 21.0 };
            self.icon(i, pt(x, r.center().y), fg);
            inner.l += if label.is_empty() { 0.0 } else { 20.0 };
        }
        self.g.text(label, TEXT_SIZE, false, Align::Center, inner, fg);
        on && self.clicked(r)
    }
    /// 18 x 18 around `c`.
    pub fn icon(&mut self, icon: Icon, c: Pt, color: u32) {
        let c = pt(self.g.snap(c.x), self.g.snap(c.y));
        let p = |x: f32, y: f32| pt(c.x + x, c.y + y);
        let g = &self.g;
        match icon {
            Icon::Back => [4.8, -4.8].iter().for_each(|&y| g.line(p(2.2, y), p(-2.6, 0.0), 1.8, color)),
            Icon::Restart => {
                g.rect(RectF { l: c.x - 6.0, t: c.y - 6.0, r: c.x - 4.0, b: c.y + 6.0 }, color);
                g.poly(&[p(6.0, -6.0), p(6.0, 6.0), p(-3.0, 0.0)], color);
            }
            Icon::Play => g.poly(&[p(-4.5, -7.0), p(7.5, 0.0), p(-4.5, 7.0)], color),
            Icon::Pause => [-5.0, 1.0].iter().for_each(|&x| g.rect(rect(c.x + x, c.y - 7.0, 4.0, 14.0), color)),
            Icon::Settings => {
                for (y, x, (a, b)) in [(-4.0, 2.0, (0.0, 4.0)), (4.0, -2.0, (-4.0, 0.0))] {
                    g.line(p(-7.0, y), p(a - 0.6, y), 1.7, color);
                    g.line(p(b + 0.6, y), p(7.0, y), 1.7, color);
                    g.ring(p(x, y), 2.85, 1.7, color);
                }
            }
            Icon::Listen => {
                g.poly(&[p(-7.0, -2.5), p(-3.5, -2.5), p(1.0, -6.5), p(1.0, 6.5), p(-3.5, 2.5), p(-7.0, 2.5)], color);
                for (r, k) in [(3.5f32, 0.55f32), (7.0, 0.62)] {
                    // a wave: an arc of `k` radians either side of the horizontal, around (0.5, 0)
                    let at = |a: f32| p(0.5 + r * a.cos(), r * a.sin());
                    let steps: Vec<Pt> = (0..=6).map(|i| at(-k + 2.0 * k * i as f32 / 6.0)).collect();
                    steps.windows(2).for_each(|w| g.line(w[0], w[1], 1.7, color));
                }
            }
            Icon::Minus | Icon::Plus => {
                g.line(p(-5.0, 0.0), p(5.0, 0.0), 1.8, color);
                if icon == Icon::Plus {
                    g.line(p(0.0, -5.0), p(0.0, 5.0), 1.8, color);
                }
            }
        }
    }
    /// A box to tick before `label`, at the left of `r`. The box and the words can be clicked.
    pub fn checkbox(&mut self, r: RectF, label: &str, on: bool) -> bool {
        let b = rect(self.g.snap(r.l), self.g.snap(r.center().y - 11.0), 22.0, 22.0);
        let hot_r = RectF { r: b.r + 12.0 + self.g.text_w(label, TEXT_SIZE, false), ..r };
        let hot = self.hover(hot_r);
        if on {
            self.g.rrect(b, 5.0, if hot { mix(TEXT, 0xFFFFFFFF, 0.3) } else { TEXT });
            let p = |x: f32, y: f32| pt(b.l + x, b.t + y);
            self.g.line(p(5.5, 11.5), p(9.5, 15.5), 2.2, GROUND);
            self.g.line(p(9.5, 15.5), p(16.5, 6.5), 2.2, GROUND);
        } else {
            self.g.rrect(b, 5.0, if hot { CONTROL_ON } else { CONTROL });
            self.g.stroke(b, 5.0, 1.5, if hot { MUTED } else { FAINT });
        }
        self.g.text(label, TEXT_SIZE, false, Align::Left, RectF { l: b.r + 12.0, ..r }, TEXT);
        self.clicked(hot_r)
    }
    pub fn switch_w(&mut self, label: &str) -> f32 {
        self.g.text_w(label, TEXT_SIZE, false).ceil() + 52.0
    }
    /// On/off. `knob_first`: the small switch before the label (toolbars); otherwise at the right end of the row (panels).
    /// The whole of `r` can be clicked.
    pub fn switch(&mut self, r: RectF, label: &str, on: bool, knob_first: bool) -> bool {
        let y = self.g.snap(r.center().y - 12.0);
        let track = rect(self.g.snap(if knob_first { r.l } else { r.r - 42.0 }), y, 42.0, 24.0);
        let hot = self.hover(r);
        let bg = if on { TEXT } else if hot { mix(0xFF4A4E58, TEXT, 0.15) } else { 0xFF4A4E58 };
        self.g.rrect(track, 12.0, bg);
        self.g.circle(pt(if on { track.r - 12.0 } else { track.l + 12.0 }, y + 12.0), 9.0, if on { GROUND } else { TEXT });
        let text = if knob_first { RectF { l: track.r + 10.0, r: r.r + 4.0, ..r } } else { RectF { r: track.l - 8.0, ..r } };
        self.g.text(label, TEXT_SIZE, false, Align::Left, text, if on || hot { TEXT } else { SECONDARY });
        self.clicked(r)
    }
    pub fn segmented_w(&mut self, labels: &[&str]) -> f32 {
        let widest = labels.iter().map(|l| self.g.text_w(l, TEXT_SIZE, false)).fold(0.0, f32::max).ceil();
        (widest + 32.0) * labels.len() as f32 + 6.0
    }
    /// Choose one. Returns the index that was clicked.
    pub fn segmented(&mut self, r: RectF, labels: &[&str], chosen: usize) -> Option<usize> {
        let r = self.g.snap_rect(r);
        self.g.rrect(r, 10.0, GROUND);
        let mut inner = r.inset(3.0);
        // equal cells, or equal space around the words if one of them is too long for that
        let words: Vec<f32> = labels.iter().map(|l| self.g.text_w(l, TEXT_SIZE, false)).collect();
        let (even, n) = (inner.w() / labels.len() as f32, labels.len() as f32);
        let spare = (inner.w() - words.iter().sum::<f32>()) / n;
        let tight = words.iter().any(|w| w + 12.0 > even);
        let mut click = None;
        for (i, label) in labels.iter().enumerate() {
            let cell = inner.cut_left(if tight { words[i] + spare } else { even });
            let shown = self.g.snap_rect(RectF { l: cell.l + 1.0, r: cell.r - 1.0, ..cell });
            let on = i == chosen;
            if on || self.hover(cell) {
                self.g.rrect(shown, 7.0, if on { TEXT } else { CONTROL });
            }
            self.g.text(label, TEXT_SIZE, false, Align::Center, shown, if on { GROUND } else { SECONDARY });
            if self.clicked(cell) {
                click = Some(i);
            }
        }
        click
    }
    pub const STEPPER_W: f32 = 148.0;
    /// [-] value [+]. Returns -1, 0 or 1.
    pub fn stepper(&mut self, r: RectF, value: &str) -> i32 {
        let mut r = r;
        let minus = self.button(r.cut_left(BUTTON), Some(Icon::Minus), "", Look::Plain);
        let plus = self.button(r.cut_right(BUTTON), Some(Icon::Plus), "", Look::Plain);
        self.g.text(value, TEXT_SIZE, true, Align::Center, r, TEXT);
        plus as i32 - minus as i32
    }
    /// − value +, where a click on the value lets it be typed: digits, Backspace, Enter or a click elsewhere keeps it,
    /// Esc drops it. `edit` holds what is typed, None when not typing. `show` writes the value ("♩ = 80"); its digits
    /// come last. Returns the new value, from − and + (`step`) or typed, clamped to `range`.
    pub fn number(&mut self, r: RectF, value: u32, show: &dyn Fn(&str) -> String, edit: &mut Option<String>, range: (u32, u32), step: &dyn Fn(u32, i32) -> u32) -> Option<u32> {
        let mut r = r;
        let minus = self.button(r.cut_left(BUTTON), Some(Icon::Minus), "", Look::Plain);
        let plus = self.button(r.cut_right(BUTTON), Some(Icon::Plus), "", Look::Plain);
        let field = self.g.snap_rect(RectF { l: r.l + 4.0, r: r.r - 4.0, ..r });
        let keep = |v: u32| v.clamp(range.0, range.1.max(range.0));
        let (mut done, mut drop) = (false, false);
        let mut out = None;
        if minus || plus {
            *edit = None;
            out = Some(keep(step(value, if plus { 1 } else { -1 })));
        }
        match edit {
            Some(typed) => {
                for k in self.input.keys.iter().filter(|k| k.down) {
                    match k.vk {
                        0x30..=0x39 if typed.len() < 3 => typed.push(char::from(b'0' + (k.vk - 0x30) as u8)),
                        0x60..=0x69 if typed.len() < 3 => typed.push(char::from(b'0' + (k.vk - 0x60) as u8)),
                        0x08 => {
                            typed.pop();
                        }
                        VK_RETURN => done = true,
                        VK_ESCAPE => drop = true,
                        _ => {}
                    }
                }
                done |= self.input.pressed && !field.contains(self.input.mouse);
            }
            None if self.clicked(field) => *edit = Some(String::new()),
            None => {}
        }
        if drop {
            *edit = None;
        } else if done {
            out = edit.take().and_then(|t| t.parse().ok()).map(keep);
        }
        match edit {
            Some(typed) => {
                self.g.rrect(field, 8.0, CONTROL_ON);
                self.g.stroke(field, 8.0, 1.5, TEXT);
                let digits = if typed.is_empty() { value.to_string() } else { typed.clone() };
                let text = show(&digits);
                let w = self.g.text_w(&text, TEXT_SIZE, true);
                let end = field.center().x + w / 2.0;
                let start = end - self.g.text_w(&digits, TEXT_SIZE, true);
                if typed.is_empty() {
                    // the whole value is selected: the first digit replaces it
                    self.g.rrect(rect(start - 2.0, field.center().y - 11.0, end - start + 4.0, 22.0), 3.0, mix(LEFT, CONTROL_ON, 0.35));
                }
                self.g.text(&text, TEXT_SIZE, true, Align::Center, field, TEXT);
                if !typed.is_empty() {
                    self.g.rect(rect(self.g.snap(end + 2.0), field.center().y - 10.0, 1.5, 20.0), TEXT);
                }
            }
            None => {
                if self.hover(field) {
                    self.g.rrect(field, 8.0, CONTROL); // it can be clicked
                }
                self.g.text(&show(&value.to_string()), TEXT_SIZE, true, Align::Center, field, TEXT);
            }
        }
        out
    }
    /// `done` of `of` small circles filled, starting at `x`. Returns their width.
    pub fn pips(&mut self, x: f32, cy: f32, done: u8, of: u8) -> f32 {
        for i in 0..of {
            let c = pt(x + 7.0 + i as f32 * 19.0, cy);
            if i < done { self.g.circle(c, 7.0, TEXT) } else { self.g.ring(c, 7.0, 2.0, 0xFF8A8F9B) }
        }
        of as f32 * 19.0 - 5.0
    }
    /// "Piano connected" at the right end of `r`. Returns its width.
    pub fn piano_state(&mut self, r: RectF, connected: bool) -> f32 {
        let text = crate::text::t(if connected { "widgets.connected" } else { "widgets.not_found" });
        self.g.text(text, 15.0, false, Align::Right, r, MUTED);
        let dot = pt(r.r - self.g.text_w(text, 15.0, false) - 14.0, r.center().y);
        if connected { self.g.circle(dot, 4.0, TEXT) } else { self.g.ring(dot, 4.0, 1.5, MUTED) }
        r.r - dot.x + 4.0
    }
    /// A 56 high message about the piano across the top of `area`, behind the header's hollow dot.
    pub fn banner(&mut self, area: RectF, text: &str) {
        let r = RectF { b: area.t + 56.0, ..area };
        self.g.rect(r, CONTROL);
        let w = self.g.text_w(text, 20.0, false);
        self.g.ring(pt(r.center().x - w / 2.0 - 4.0, r.center().y), 5.0, 1.8, TEXT);
        self.g.text(text, 20.0, false, Align::Center, RectF { l: r.l + 22.0, ..r }, TEXT);
    }
}
/// A finger number in its circle: the one way a finger is shown outside the score.
pub fn finger_badge(g: &mut Gfx, c: Pt, radius: f32, finger: u8, bg: u32, fg: u32) {
    g.circle(c, radius, bg);
    let digit = ["", "1", "2", "3", "4", "5"][finger.min(5) as usize];
    g.text(digit, (radius * 1.29).round(), true, Align::Center, rect(c.x - 20.0, c.y - 20.0, 40.0, 40.0), fg);
}

/// The whole song as small dashes (timeline, library, review). Made once per song: notes that touch on a 700-column grid are joined.
pub struct NoteMap(Vec<(f32, f32, f32, Hand)>); // x0, x1, y as fractions
impl NoteMap {
    pub fn new(song: &Song) -> NoteMap {
        let (lo, hi) = song.notes.iter().fold((127, 0), |(a, b), n| (n.key.min(a), n.key.max(b)));
        let spread = (24.0 - (hi - lo.min(hi)) as f32).max(0.0) / 2.0; // a tune of five notes must not fill the height
        let (top, range) = (hi as f32 + spread, (hi - lo.min(hi)) as f32 + 2.0 * spread);
        let mut last: [Option<usize>; 256] = [None; 256];
        let mut out: Vec<(f32, f32, f32, Hand)> = vec![];
        for n in &song.notes {
            let (x0, x1) = ((n.t0 / song.len) as f32, (n.t1 / song.len) as f32);
            let slot = n.key as usize + 128 * n.hand as usize;
            match last[slot] {
                Some(i) if x1 - out[i].0 < 1.0 / 700.0 => out[i].1 = x1.max(out[i].1),
                _ => {
                    last[slot] = Some(out.len());
                    out.push((x0, x1, (top - n.key as f32) / range, n.hand));
                }
            }
        }
        NoteMap(out)
    }
    /// `line`: height of a dash.
    pub fn draw(&self, g: &Gfx, r: RectF, line: f32) {
        for &(x0, x1, y, hand) in &self.0 {
            let (l, t) = (r.l + x0 * r.w(), g.snap(r.t + y * (r.h() - line)));
            g.rect(RectF { l, t, r: (r.l + x1 * r.w() - 1.5).max(l + 1.0), b: t + line }, hand_color(hand));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_a_press_and_a_release_on_the_same_thing() {
        let mut g = Gfx::offscreen(100.0, 100.0, 1.0).unwrap();
        let (a, masked) = (rect(0.0, 0.0, 50.0, 100.0), rect(0.0, 50.0, 50.0, 50.0));
        let (on, off, under) = (pt(10.0, 10.0), pt(90.0, 10.0), pt(10.0, 90.0));
        // pressed at, released at, clicked
        for (press_at, mouse, yes) in [(on, on, true), (on, off, false), (off, on, false), (under, under, false), (on, under, false)] {
            for down in [true, false] {
                let input = Input { mouse, press_at, down, released: !down, ..Default::default() };
                let ui = Ui { g: &mut g, input: &input, mask: [masked, RectF::default()], resize_cursor: false };
                assert_eq!(ui.clicked(a), yes && !down);
                assert_eq!(ui.holding(a), press_at == on && down); // a drag goes on outside
            }
        }
    }
}

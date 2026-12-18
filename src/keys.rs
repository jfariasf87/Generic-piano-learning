//! Piano geometry as a value, shared by the piano, the lanes and hit testing; computer-keyboard mapping.
use crate::model::Note;

pub fn is_black(key: u8) -> bool {
    [1, 3, 6, 8, 10].contains(&(key % 12))
}
/// White keys below `key`, counted from MIDI key 0.
fn whites_below(key: u8) -> i32 {
    key as i32 / 12 * 7 + [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6][key as usize % 12]
}

/// The keys shown edge to edge across the piano width. `lo` and `hi` are white keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Keyboard {
    pub lo: u8,
    pub hi: u8,
}
impl Keyboard {
    pub const FULL: Keyboard = Keyboard { lo: 21, hi: 108 };
    /// Whole octaves (C to C) around the song's keys, at least three octaves, clipped to the attached keys.
    pub fn crop(song_lo: u8, song_hi: u8, attached: (u8, u8)) -> Keyboard {
        let (alo, ahi) = (attached.0 as i32, attached.1 as i32);
        let mut lo = (song_lo as i32).clamp(alo, ahi) / 12 * 12;
        let mut hi = ((song_hi as i32).clamp(alo, ahi) + 11) / 12 * 12;
        while hi.min(ahi) - lo.max(alo) < 36 {
            let (below, above) = (lo - alo, ahi - hi);
            if below.max(above) <= 0 {
                break;
            }
            if below >= above { lo -= 12 } else { hi += 12 }
        }
        let (mut lo, mut hi) = (lo.max(alo) as u8, hi.min(ahi) as u8);
        lo += is_black(lo) as u8;
        hi -= is_black(hi) as u8;
        Keyboard { lo, hi }
    }
    pub fn whites(&self) -> u32 {
        (whites_below(self.hi) - whites_below(self.lo) + 1) as u32
    }
    /// Left edge and width of a key as fractions of the piano width. White: 1 / whites. Black: 0.6 of that, centred on the gap.
    /// Keys outside lo..=hi return positions outside 0..1 (so notes slide off the side, never wrap).
    pub fn span(&self, key: u8) -> (f32, f32) {
        let w = 1.0 / self.whites() as f32;
        let x = (whites_below(key) - whites_below(self.lo)) as f32 * w;
        if is_black(key) { (x - 0.3 * w, 0.6 * w) } else { (x, w) }
    }
    /// Key under a point: x as a fraction of the width, y as a fraction of the key height (black keys cover the top 62 %).
    pub fn at(&self, x: f32, y: f32) -> Option<u8> {
        if !(0.0..1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return None;
        }
        let under = |black| {
            (self.lo..=self.hi).find(|&k| {
                let (left, w) = self.span(k);
                is_black(k) == black && x >= left && x < left + w
            })
        };
        // The last white key also takes what rounding leaves over at the right edge.
        (y < 0.62).then(|| under(true)).flatten().or_else(|| under(false)).or(Some(self.hi))
    }
}
/// Computer keyboard scan code -> key. Row Z S X D C V G B H N J M , L . ; / = 48..=64; row Q 2 W 3 E R 5 T 6 Y 7 U I 9 O 0 P = 60..=76.
pub fn from_scancode(scan: u16) -> Option<u8> {
    const LOW: [u16; 17] = [0x2C, 0x1F, 0x2D, 0x20, 0x2E, 0x2F, 0x22, 0x30, 0x23, 0x31, 0x24, 0x32, 0x33, 0x26, 0x34, 0x27, 0x35];
    const HIGH: [u16; 17] = [0x10, 0x03, 0x11, 0x04, 0x12, 0x13, 0x06, 0x14, 0x07, 0x15, 0x08, 0x16, 0x17, 0x0A, 0x18, 0x0B, 0x19];
    let find = |row: [u16; 17], first| row.iter().position(|&s| s == scan).map(|i| first + i as u8);
    find(LOW, 48).or_else(|| find(HIGH, 60))
}
/// Indices of the first and one past the last note that can be visible between two song times.
/// `longest` = the longest note of the song in seconds (notes are sorted by t0, not by t1).
pub fn visible(notes: &[Note], t_from: f64, t_to: f64, longest: f64) -> (usize, usize) {
    let a = notes.partition_point(|n| n.t0 < t_from - longest);
    (a, notes.partition_point(|n| n.t0 <= t_to).max(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry() {
        for kb in [Keyboard::FULL, Keyboard { lo: 36, hi: 72 }, Keyboard { lo: 21, hi: 64 }, Keyboard { lo: 65, hi: 108 }] {
            let mut x = 0.0;
            for k in (kb.lo..=kb.hi).filter(|&k| !is_black(k)) {
                let (left, w) = kb.span(k);
                assert!((left - x).abs() < 1e-5);
                x = left + w;
            }
            assert!((x - 1.0).abs() < 1e-5);
            for k in kb.lo..=kb.hi {
                let (left, w) = kb.span(k);
                assert_eq!(kb.at(left + w / 2.0, if is_black(k) { 0.3 } else { 0.9 }), Some(k));
            }
            assert_eq!(kb.at(0.99999994, 0.9), Some(kb.hi));
            assert_eq!((kb.at(1.0, 0.5), kb.at(-0.01, 0.5)), (None, None));
        }
        assert_eq!(Keyboard::FULL.whites(), 52);
        let kb = Keyboard { lo: 48, hi: 72 };
        assert!(kb.span(47).0 < 0.0 && kb.span(0).0 < kb.span(47).0 && kb.span(74).0 >= 1.0);
        // C#4 straddles the line between C4 and D4
        let ((c, w), (d, _), (cs, bw)) = (kb.span(60), kb.span(62), kb.span(61));
        assert!((cs + bw / 2.0 - d).abs() < 1e-6 && (c + w - d).abs() < 1e-6);
    }
    #[test]
    fn crops() {
        let crop = |lo, hi, att| {
            let k = Keyboard::crop(lo, hi, att);
            (k.lo, k.hi)
        };
        assert_eq!(crop(43, 67, (21, 108)), (36, 72)); // Ode to Joy
        assert_eq!(crop(43, 67, (21, 64)), (24, 64));
        assert_eq!(crop(31, 55, (21, 64)), (24, 60));
        assert_eq!(crop(60, 72, (21, 108)), (48, 84)); // one octave still gets three
        assert_eq!(crop(90, 100, (21, 64)), (24, 64)); // nothing of it is attached
        assert_eq!(crop(21, 108, (21, 108)), (21, 108));
        for lo in 0..=127 {
            for hi in lo..=127 {
                for (a, b) in [(21, 108), (21, 64), (65, 108)] {
                    let k = Keyboard::crop(lo, hi, (a, b));
                    assert!(k.lo >= a && k.hi <= b && k.hi - k.lo >= 35 && !is_black(k.lo) && !is_black(k.hi), "{lo} {hi} {k:?}");
                }
            }
        }
    }
    #[test]
    fn computer_keys() {
        // Z, /, Q, 2, P, and A, which is no piano key
        assert_eq!([0x2C, 0x35, 0x10, 0x03, 0x19, 0x1E].map(from_scancode), [Some(48), Some(64), Some(60), Some(61), Some(76), None]);
    }
}

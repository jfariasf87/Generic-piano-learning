//! Names the chord being held in free play.
use crate::text::{step_name, tf};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Chord {
    pub name: String,   // "A minor 7", "C major over E"
    pub symbol: String, // "Am7", "C/E"
    pub root: u8,       // pitch class 0..=11
}
/// Semitones above the root, name (a key of the text tables), symbol. No two sets are equal.
const CHORDS: [(&[u8], &str, &str); 21] = [
    (&[0, 4, 7], "chord.major", ""),
    (&[0, 3, 7], "chord.minor", "m"),
    (&[0, 4, 7, 10], "chord.dom7", "7"),
    (&[0, 4, 7, 11], "chord.maj7", "maj7"),
    (&[0, 3, 7, 10], "chord.m7", "m7"),
    (&[0, 3, 6], "chord.dim", "dim"),
    (&[0, 4, 8], "chord.aug", "aug"),
    (&[0, 5, 7], "chord.sus4", "sus4"),
    (&[0, 2, 7], "chord.sus2", "sus2"),
    (&[0, 3, 7, 11], "chord.m_maj7", "m(maj7)"),
    (&[0, 3, 6, 10], "chord.m7b5", "m7♭5"),
    (&[0, 3, 6, 9], "chord.dim7", "dim7"),
    (&[0, 4, 7, 9], "chord.6", "6"),
    (&[0, 3, 7, 9], "chord.m6", "m6"),
    (&[0, 2, 4, 7], "chord.add9", "add9"),
    (&[0, 2, 4, 7, 10], "chord.9", "9"),
    (&[0, 2, 4, 7, 11], "chord.maj9", "maj9"),
    (&[0, 2, 3, 7, 10], "chord.m9", "m9"),
    (&[0, 4, 10], "chord.dom7", "7"),
    (&[0, 4, 11], "chord.maj7", "maj7"),
    (&[0, 3, 10], "chord.m7", "m7"),
];
/// (step, alteration) of each pitch class as a root: C, D♭, D, E♭, E, F, F♯, G, A♭, A, B♭, B.
const ROOTS: [(u8, i8); 12] = [(0, 0), (1, -1), (1, 0), (2, -1), (2, 0), (3, 0), (3, 1), (4, 0), (5, -1), (5, 0), (6, -1), (6, 0)];

fn root_step(root: u8, steps: &[u8]) -> (u8, i8) {
    match root {
        1 if steps.contains(&3) => (0, 1), // C♯ minor rather than D♭ minor
        8 if steps.contains(&3) => (4, 1),
        _ => ROOTS[root as usize],
    }
}

/// Spelled as a step of the chord: A major over C♯, but B♭ minor over D♭.
fn bass_step(root: (u8, i8), interval: u8, bass: u8, steps: &[u8]) -> (u8, i8) {
    const PITCH: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
    let step = match interval {
        2 => 1,
        3 | 4 => 2,
        5 => 3,
        6..=8 => 4,
        9 if !steps.contains(&6) => 5,
        _ => 6,
    };
    let letter = (root.0 + step) % 7;
    match (bass + 12 - PITCH[letter as usize]) % 12 {
        0 => (letter, 0),
        1 => (letter, 1),
        11 => (letter, -1),
        _ => ROOTS[bass as usize], // would need a double accidental
    }
}

/// `keys`: the MIDI keys held, any order, duplicates allowed. None for fewer than three pitch classes or an unknown set.
pub fn name(keys: &[u8]) -> Option<Chord> {
    let bass = keys.iter().min()? % 12;
    let held = keys.iter().fold(0u16, |m, k| m | 1 << (k % 12));
    // The bass as root first: C E G A is C 6 over C and A minor 7 over A.
    for root in std::iter::once(bass).chain(0..12).filter(|r| held >> r & 1 == 1) {
        let set = |steps: &[u8]| steps.iter().fold(0u16, |m, i| m | 1 << ((root + i) % 12));
        if let Some((steps, name, symbol)) = CHORDS.iter().find(|c| set(c.0) == held) {
            let r = root_step(root, steps);
            let rn = step_name(r.0, r.1);
            let mut chord = Chord { name: tf(name, &[("root", &rn)]), symbol: format!("{rn}{symbol}"), root };
            if bass != root {
                let (step, alter) = bass_step(r, (bass + 12 - root) % 12, bass, steps);
                let b = step_name(step, alter);
                chord.name = tf("chord.over", &[("chord", &chord.name), ("bass", &b)]);
                chord.symbol += &format!("/{b}");
            }
            return Some(chord);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{Lang, Names, with};
    #[test]
    fn every_template_on_two_roots() {
        with(Lang::En, Names::Letters, || {
            for (steps, _, s) in CHORDS {
                for (root, letter) in [(48, "C"), (54, "F♯")] {
                    let keys: Vec<u8> = steps.iter().map(|i| root + i).collect();
                    let c = name(&keys).unwrap();
                    assert!(c.name.starts_with(&format!("{letter} ")) && !c.name.contains('.'), "{}", c.name);
                    assert_eq!((c.symbol, c.root), (format!("{letter}{s}"), root % 12));
                }
            }
        });
    }
    #[test]
    fn inversions_spelling_and_ambiguity() {
        let both = |keys: &[u8]| name(keys).map(|c| (c.name, c.symbol)).unwrap();
        with(Lang::En, Names::Letters, || {
            for (keys, n, s) in [
                (&[48, 52, 55, 57][..], "C 6", "C6"),
                (&[57, 60, 64, 67], "A minor 7", "Am7"),
                (&[48, 50, 55], "C sus 2", "Csus2"),
                (&[55, 60, 62], "G sus 4", "Gsus4"),
                (&[67, 52, 60, 64, 52], "C major over E", "C/E"),
                (&[61, 64, 69], "A major over C♯", "A/C♯"),
                (&[56, 59, 64], "E major over G♯", "E/G♯"),
                (&[61, 65, 70], "B♭ minor over D♭", "B♭m/D♭"),
                (&[58, 60, 64, 67], "C 7 over B♭", "C7/B♭"),
                (&[61, 65, 68], "D♭ major", "D♭"),
                (&[61, 64, 68], "C♯ minor", "C♯m"),
            ] {
                assert_eq!(both(keys), (n.into(), s.into()));
            }
        });
        with(Lang::Es, Names::Solfege, || {
            assert_eq!(both(&[57, 60, 64, 67]), ("La menor 7".into(), "Lam7".into()));
            assert_eq!(both(&[61, 64, 69]), ("La mayor con bajo en Do♯".into(), "La/Do♯".into()));
        });
        assert_eq!((name(&[]), name(&[60, 64, 72]), name(&[60, 61, 62])), (None, None, None));
    }
}

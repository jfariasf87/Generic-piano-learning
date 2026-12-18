//! Shows every raw message the keyboard sends, so we can learn what its keys, buttons and pedal do.
use generic_piano_learning::midi_in::{inputs, pick};
use midir::MidiInput;
use std::time::{Duration, Instant};

fn describe(m: &[u8]) -> String {
    const N: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let (a, b) = (m.get(1).copied().unwrap_or(0), m.get(2).copied().unwrap_or(0));
    let ch = (m[0] & 15) + 1;
    let note = || format!("{}{}", N[a as usize % 12], a as i32 / 12 - 1);
    match m[0] & 0xF0 {
        0x90 if b > 0 => format!("ch{ch} press   {} strength {b}", note()),
        0x80 | 0x90 => format!("ch{ch} release {}", note()),
        0xA0 => format!("ch{ch} *** KEY PRESSURE {} {b}", note()),
        0xB0 => format!("ch{ch} *** CONTROL {a} = {b}{}", match a { 64 => " (sustain pedal)", 7 => " (volume)", 1 => " (modulation)", 0 | 32 => " (bank)", _ => "" }),
        0xC0 => format!("ch{ch} *** INSTRUMENT {a}"),
        0xD0 => format!("ch{ch} *** CHANNEL PRESSURE {a}"),
        0xE0 => format!("ch{ch} *** PITCH BEND {}", (b as i32 * 128 + a as i32) - 8192),
        _ if m[0] == 0xF0 => format!("*** SYSEX {} bytes", m.len()),
        _ => format!("*** SYSTEM {:#04x}", m[0]),
    }
}

fn main() {
    let start = Instant::now();
    loop {
        let Ok(mi) = MidiInput::new("explore") else { return };
        let ports = mi.ports();
        let names: Vec<String> = ports.iter().map(|p| mi.port_name(p).unwrap_or_default()).collect();
        if let Some(i) = pick(&names, None) {
            let (p, name) = (&ports[i], names[i].clone());
            let t = move || start.elapsed().as_secs_f64();
            if let Ok(_c) = mi.connect(p, "in", move |_, m, _| if !m.is_empty() {
                let hex: Vec<_> = m.iter().take(48).map(|b| format!("{b:02x}")).collect();
                println!("{:8.2} {:42} [{}]", t(), describe(m), hex.join(" "));
            }, ()) {
                println!("{:8.2} logging {name}", start.elapsed().as_secs_f64());
                while inputs().contains(&name) {
                    std::thread::sleep(Duration::from_millis(500));
                }
                println!("{:8.2} keyboard gone", start.elapsed().as_secs_f64());
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

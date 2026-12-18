//! Piano keyboard supervisor: the connect / wake / retry loop of the old `main`, on its own thread.
use crate::audio::{Ev, MidiSide, Res, Shared, now_hns};
use crate::dynamics::curve;
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use rtrb::Producer;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Ports that pass messages between programs rather than come from a keyboard of their own.
const VIRTUAL: [&str; 4] = ["loopmidi", "loopbe", "virtual", "rtpmidi"];

/// Which MIDI input to play from: the one in use while it is still there, else the first that is not a virtual port,
/// else the first. A USB MIDI keyboard shows up as an input named by its maker, whatever the brand on the case.
pub fn pick(names: &[String], current: Option<&str>) -> Option<usize> {
    if let Some(i) = current.and_then(|c| names.iter().position(|n| n == c)) {
        return Some(i);
    }
    let real = |n: &&String| !VIRTUAL.iter().any(|v| n.to_lowercase().contains(v));
    names.iter().position(|n| real(&n)).or((!names.is_empty()).then_some(0))
}

/// The names of the MIDI inputs there are now.
pub fn inputs() -> Vec<String> {
    let Ok(mi) = MidiInput::new("Generic Piano Learning scan") else { return vec![] };
    mi.ports().iter().filter_map(|p| mi.port_name(p).ok()).collect()
}

/// The output that belongs to the same keyboard, for waking it: Windows names both sides alike.
fn same_device(out: &str, input: &str) -> bool {
    out == input || out.replacen("MIDIOUT", "MIDIIN", 1) == input
}

struct Link {
    name: String,
    _input: MidiInputConnection<()>,
    out: Option<MidiOutputConnection>,
    since: Instant,
    opened: i64,
    step: usize,
}

/// A failed `MidiInput::connect` destroys what it was given, so the callback shares the queue instead of owning it.
/// Only one connection is ever open: nobody waits for the lock.
fn connect(tx: &Arc<Mutex<Producer<Ev>>>, shared: &Arc<Shared>, audio: &std::thread::Thread) -> Res<Link> {
    let mi = MidiInput::new("Generic Piano Learning")?;
    let ports = mi.ports();
    let names: Vec<String> = ports.iter().map(|p| mi.port_name(p).unwrap_or_default()).collect();
    let i = pick(&names, None).ok_or("no MIDI input")?;
    let name = names[i].clone();
    let (tx, sh, audio) = (tx.clone(), shared.clone(), audio.clone());
    let on_midi = move |_: u64, m: &[u8], _: &mut ()| {
        if m.is_empty() || m[0] >= 0xF0 {
            return;
        }
        let t = now_hns();
        let (a, b) = (m.get(1).copied().unwrap_or(0), m.get(2).copied().unwrap_or(0));
        // a press sounds through the player's learnt range (dynamics::curve); the raw value goes along for learning it
        let raw = b;
        let b = if m[0] & 0xF0 == 0x90 && b > 0 { curve(b, sh.touch.load(Relaxed)) } else { b };
        let _ = tx.lock().unwrap().push(Ev { msg: [m[0], a, b], t, raw });
        sh.stats.last_rx.store(t, SeqCst); // ordered with `ui_idle`: the interface either gets WM_APP or sees this (App::changed)
        sh.wake_ui();
        if sh.audio.load(SeqCst) == 0 {
            audio.unpark();
        }
    };
    let input = mi.connect(&ports[i], "in", on_midi, ()).map_err(|e| e.to_string())?;
    shared.kbd.store(true, SeqCst);
    let out = MidiOutput::new("Generic Piano Learning").ok().and_then(|mo| {
        let p = mo.ports().into_iter().find(|p| mo.port_name(p).is_ok_and(|n| same_device(&n, &name)))?;
        mo.connect(&p, "out").ok()
    });
    Ok(Link { name, _input: input, out, since: Instant::now(), opened: now_hns(), step: 0 })
}

impl Link {
    /// The keyboard can stay mute after connecting until the PC sends it something.
    /// Send silent note-offs every 3 s until the first note arrives, then leave it alone.
    /// One soft, full-length note at 21 s is the fallback: cut-off notes click on its speaker.
    fn wake(&mut self, last_rx: i64, quiet: bool) {
        const FALLBACK: usize = 7;
        if last_rx > self.opened || self.since.elapsed().as_secs() < 3 * self.step as u64 {
            return;
        }
        if let Some(o) = &mut self.out {
            if self.step == FALLBACK && !quiet {
                let _ = o.send(&[0x90, 60, 20]);
                std::thread::sleep(Duration::from_millis(300));
            }
            let _ = o.send(&[0x80, 60, 0]);
        }
        self.step += 1;
    }
}

fn default_output() -> Option<String> {
    wasapi::DeviceEnumerator::new().ok()?.get_default_device(wasapi::Direction::Render).ok()?.get_id().ok()
}

/// Runs for the life of the process. `log` gets the same lines the console program printed.
pub fn spawn(side: MidiSide, log: impl Fn(String) + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = wasapi::initialize_mta();
        let MidiSide { tx, shared, quiet, audio_thread, .. } = side;
        let tx = Arc::new(Mutex::new(tx));
        let mut output = default_output();
        let mut link: Option<Link> = None;
        let (mut tick, mut err) = (0u64, String::new());
        loop {
            std::thread::sleep(Duration::from_millis(100));
            tick += 1;
            if let Some(l) = &mut link {
                l.wake(shared.stats.last_rx.load(Relaxed), quiet);
                if tick.is_multiple_of(5) && !inputs().contains(&l.name) {
                    log(format!("{} disconnected after {} s", l.name, l.since.elapsed().as_secs()));
                    link = None;
                    shared.kbd.store(false, SeqCst);
                    shared.wake_ui();
                }
            } else if tick.is_multiple_of(3) && !inputs().is_empty() {
                match connect(&tx, &shared, &audio_thread) {
                    Ok(l) => {
                        audio_thread.unpark();
                        shared.wake_ui();
                        log(format!("{} connected (wake-up channel: {})", l.name, if l.out.is_some() { "ok" } else { "missing" }));
                        link = Some(l);
                    }
                    Err(e) if e.to_string() != err => {
                        err = e.to_string();
                        log(format!("keyboard found but not ready: {err}"));
                    }
                    Err(_) => {}
                }
            }
            // Sound follows the default output, for example when headphones are plugged in.
            if tick.is_multiple_of(10)
                && let Some(now) = default_output()
                && output.as_ref() != Some(&now)
                && output.replace(now).is_some()
            {
                shared.reopen.store(true, SeqCst);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn any_keyboard_is_picked_and_kept_while_it_is_there() {
        assert_eq!(pick(&names(&[]), None), None);
        assert_eq!(pick(&names(&["GENERAL"]), None), Some(0));
        assert_eq!(pick(&names(&["Digital Piano"]), None), Some(0));
        // virtual ports come last, but are used when they are all there is
        assert_eq!(pick(&names(&["loopMIDI Port", "USB MIDI Interface"]), None), Some(1));
        assert_eq!(pick(&names(&["loopMIDI Port"]), None), Some(0));
        // the keyboard in use stays chosen when another one is plugged in before it
        assert_eq!(pick(&names(&["Other Keys", "GENERAL"]), Some("GENERAL")), Some(1));
        assert_eq!(pick(&names(&["Other Keys"]), Some("GENERAL")), Some(0));
        assert!(same_device("GENERAL", "GENERAL") && same_device("MIDIOUT2 (Keys)", "MIDIIN2 (Keys)"));
        assert!(!same_device("Microsoft GS Wavetable Synth", "GENERAL"));
    }
}

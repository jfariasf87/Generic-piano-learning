//! The old terminal program on top of the same engine (called by src/bin/console.rs).
use crate::audio::{Engine, Opts, Res};
use crate::midi_in;
use rustysynth::SoundFont;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

pub fn run(o: Opts, font: Arc<SoundFont>) -> Res<()> {
    let (engine, side) = Engine::start(o, font);
    let start = Instant::now();
    let log = move |m: String| println!("[{:7.1}s] {m}", start.elapsed().as_secs_f64());
    log("waiting for the keyboard (Ctrl+C to quit)".into());
    midi_in::spawn(side, log);
    let (st, mut told) = (&engine.shared.stats, 0);
    loop {
        std::thread::sleep(Duration::from_secs(10));
        let n = st.notes.load(Relaxed);
        if n != told {
            told = n;
            log(format!(
                "{n} notes, key-data to speaker: average {:.1} ms, worst {:.1} ms, late audio buffers {}",
                st.sum.load(Relaxed) as f64 / n as f64 / 1e4,
                st.max.load(Relaxed) as f64 / 1e4,
                st.late.load(Relaxed)
            ));
        }
    }
}

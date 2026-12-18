//! Generic Piano Learning: a piano-learning app for Windows that listens to a MIDI keyboard.
//! `main.rs` is the window app, `bin/console.rs` the terminal program; both are thin.
#![allow(unsafe_op_in_unsafe_fn)]
pub mod audio;
pub mod chord;
pub mod coach;
pub mod console;
pub mod dynamics;
pub mod ffi;
pub mod finger;
pub mod gfx;
pub mod keys;
pub mod midi_in;
pub mod model;
pub mod pedal;
pub mod png;
pub mod practice;
pub mod progress;
pub mod reading;
pub mod score;
pub mod shot;
pub mod smf;
pub mod song;
pub mod text;
pub mod ui;
pub mod win;

use std::path::PathBuf;
use std::sync::Arc;

/// Options both programs understand. Returns what is left, in order.
pub fn options(args: impl Iterator<Item = String>) -> audio::Res<(audio::Opts, Vec<String>)> {
    let mut o = audio::Opts { shared: false, probe: None, bench: false, raw: false, period_ms: 3.0, gain: 0.8, sf2: sound_font() };
    let (mut rest, mut args) = (vec![], args);
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--shared" => o.shared = true,
            "--period-ms" => o.period_ms = val()?.parse()?,
            "--gain" => o.gain = val()?.parse()?,
            "--sf2" => o.sf2 = val()?.into(),
            _ => rest.push(a),
        }
    }
    Ok((o, rest))
}

/// The folder of the program.
pub fn program_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())).unwrap_or_default()
}

/// The project folder when the program runs from its build folder (`target\release` and the like), else None.
/// Found from where the program is rather than written in at build time, so a copied program never looks for the
/// folder it was built in.
pub fn project_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.ancestors().find(|a| a.file_name().is_some_and(|n| n == "target"))?.parent()?;
    dir.join("Cargo.toml").is_file().then(|| dir.to_path_buf())
}

/// Next to the program if it was copied somewhere with it, else in the project. The release program carries it inside
/// (feature `embed-sound`), used when neither exists.
fn sound_font() -> PathBuf {
    const NAME: &str = "assets/GeneralUser-GS.sf2";
    let near = program_dir().join(NAME);
    if near.exists() {
        return near;
    }
    project_dir().map(|d| d.join(NAME)).filter(|p| p.exists()).unwrap_or(near)
}

#[cfg(feature = "embed-sound")]
static SOUND: &[u8] = include_bytes!("../assets/GeneralUser-GS.sf2");

pub fn load_font(o: &audio::Opts) -> audio::Res<Arc<rustysynth::SoundFont>> {
    #[cfg(feature = "embed-sound")]
    if !o.sf2.exists() {
        return Ok(Arc::new(rustysynth::SoundFont::new(&mut std::io::Cursor::new(SOUND))?));
    }
    let f = std::fs::File::open(&o.sf2).map_err(|e| format!("{}: {e}", o.sf2.display()))?;
    Ok(Arc::new(rustysynth::SoundFont::new(&mut std::io::BufReader::new(f))?))
}

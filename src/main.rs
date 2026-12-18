//! The window app. `generic-piano-learning [song.mid] [--shared] [--gain 0.8] [--period-ms 3] [--sf2 file]`
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // debug builds keep a terminal so panics can be read
use generic_piano_learning::{audio::Res, ffi, load_font, options, progress::Settings, song, text, win};

fn run(args: Vec<String>) -> Res<()> {
    let (o, rest) = options(args.into_iter())?;
    let font = load_font(&o)?;
    win::run(o, font, rest.into_iter().next().map(Into::into))
}

/// In the language of the settings, which may not have been read yet.
fn error_title() -> String {
    let s = Settings::load(&song::songs_dir());
    text::with(s.lang, s.names, || text::t("main.error").into())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A message box plays the system error sound, so a silent run (--gain 0) only prints.
    let quiet = args.windows(2).any(|w| w[0] == "--gain" && w[1].parse() == Ok(0.0));
    if let Err(e) = run(args) {
        eprintln!("{e}");
        if !quiet {
            let (text, title) = (ffi::wide(&e.to_string()), ffi::wide(&error_title()));
            unsafe { ffi::MessageBoxW(0 as _, text.as_ptr(), title.as_ptr(), 0x10) };
        }
        std::process::exit(1);
    }
}

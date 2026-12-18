//! The terminal program: live piano without a window, measurements, and pictures of the app's screens.
use generic_piano_learning::{audio, console, load_font, options, shot};

const USAGE: &str = "usage: console [--shared] [--probe] [--bench] [--period-ms 3] [--gain 0.8] [--sf2 file]\n       console --shot out.png [options, see shot.rs]";

fn main() -> audio::Res<()> {
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().is_some_and(|a| a == "--shot") {
        return shot::run(&all[1..]);
    }
    let (mut o, rest) = options(all.into_iter())?;
    let font = load_font(&o)?;
    match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            o.raw = true;
            console::run(o, font)
        }
        ["--bench"] => {
            o.bench = true;
            audio::bench(o, font)
        }
        ["--probe"] => audio::probe(o, font),
        _ => Err(USAGE.into()),
    }
}

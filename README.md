# Generic Piano Learning

Likely compatible with the generic Chinese keyboards that have MIDI over a USB-C port, like most of the split and
foldable keyboards you find on Amazon today, sold as Lexington, under many other names or with no name at all. It was
developed on one of them, and any keyboard that connects to a computer by USB as a MIDI device should work too.

Learn piano with the MIDI keyboard you already have. Generic Piano Learning listens to your keys and shows the music
two ways at once: notes falling onto a piano, and a real score with finger numbers. After every take it tells you in
plain words what went wrong and which bars to practise.

![Prelude in C: the score with finger numbers above the piano, which shows where to put each hand](docs/screenshot-play.png)

## What it does

- **Falling notes and a real score**, together or apart. Notes are named C4, D4, E4 or Do, Re, Mi, and finger numbers
  are worked out for any song.
- **Your keys sound right away** through its own piano sound, about 4 ms after you press them
  ([Sound and delay](#sound-and-delay)).
- **Waits for you** if you like: the song stops at each chord until you play it.
- **Results after every take**: accuracy, the notes you missed or got wrong, whether you play early or late, and the
  bars that need practice.
- **Practice loops**: choose the bars, a starting tempo and a goal tempo. The tempo goes up after the number of clean
  plays you choose, with the metronome on.
- **Finger numbers where you slip**: bars where you made mistakes show their fingering until you play them clean.
- **Dynamics and the sustain pedal**, if you want: it can also follow how loud you play and when you use the pedal,
  with its own comments. It never changes your accuracy.
- **Your own MIDI files**: open or drop any `.mid` file. Two pieces are built in: Beethoven's *Ode to Joy* and Bach's
  *Prelude in C*.
- **Sight-reading**: short new pieces to read at first sight, at your level.
- **Free play**, with the name of the chord you are holding.
- In English and Spanish.

![The results after a take: 77 % accuracy, a chart of every note, and bars 10 to 12 suggested for practice](docs/screenshot-results.png)

## Keyboards

It was developed on a foldable 88-key keyboard sold as Lexington. Before buying one, check that it says MIDI: on some
keyboards the USB-C port only charges the battery.

- Connect the keyboard with its USB cable. The app finds it on its own, and again after you unplug it and plug it back.
- Playing with only one half of a foldable keyboard? Tell it which keys you have, and songs that need more are moved
  to fit.
- A sustain pedal plugged into the keyboard works.
- Soft and loud are learnt from your normal playing, so each keyboard sounds right whatever its keys send.
- No keyboard at hand? The Z and Q rows of the computer keyboard play two octaves, without soft and loud.

## Build and run

The easiest way: download `generic-piano-learning.exe` from the
[latest release](https://github.com/jfariasf87/Generic-keyboard/releases/latest) and run it. It is a single file with
the piano sound inside. Windows may warn that it does not know the program: choose *More info*, then *Run anyway*.

To build it yourself, you need Windows (it was developed on Windows 11) and
[Rust](https://www.rust-lang.org/tools/install) with the MSVC toolchain.

```
cargo build --release
target\release\generic-piano-learning.exe
```

To open a MIDI file straight away: `generic-piano-learning.exe song.mid`.

Your settings, progress and kept takes are saved in a `songs` folder next to the program (or in the project folder when
it runs from its build folder). MIDI files you put in that folder appear in the song list.

To build the single-file program of the releases, with the piano sound inside:
`cargo build --release --features embed-sound`.

## Sound and delay

The delay between pressing a key and hearing it decides whether playing feels right. Under Sound in the settings there
are two choices, each showing its delay:

- **Direct** (the default): the app has the sound card to itself. Fastest, but other programs cannot play sound
  while it is open.
- **Shared**: other programs can play sound at the same time, at the cost of a longer delay. You can also start the app
  with `--shared`.

While you play, the settings show the delay measured from your own key presses.

For comparison, the piano that Windows itself offers MIDI keyboards, the *Microsoft GS Wavetable Synth*, takes about a
quarter of a second to answer, enough to hear every note late. Measured on the development PC:

| Played through | Delay from key to sound |
|---|---|
| Generic Piano Learning, Direct | about 4 ms (4.2 ms on average over 115 notes, 5.6 ms at worst) |
| Generic Piano Learning, Shared | about 28 ms |
| Microsoft GS Wavetable Synth | about 232 ms |

Your numbers will differ a little with the sound card and the headphones or speakers.

## Credits

- Piano sound: [GeneralUser GS](https://schristiancollins.com/generaluser.php) by S. Christian Collins, free to use in
  software projects (its licence is inside the file, `assets/GeneralUser-GS.sf2`).
- [rustysynth](https://github.com/sinshu/rustysynth) (MIT) plays the sound,
  [midir](https://github.com/Boddlnagg/midir) (MIT) reads the keyboard,
  [wasapi](https://github.com/HEnquist/wasapi-rs) (MIT) talks to the sound card, and
  [rtrb](https://github.com/mgeier/rtrb) (MIT or Apache-2.0) passes messages between threads.

## Licence

Generic Piano Learning is free software: you may use, study, share and change it under the terms of the
[GNU General Public License](LICENSE), version 3 or (at your option) any later version. If you share a changed
version, share its source under the same licence. It comes with no warranty.

The piano sound (`assets/GeneralUser-GS.sf2`) keeps its own licence, which is inside the file.

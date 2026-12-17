//! lexkeys: low-latency piano for the Lexington split keyboard (USB MIDI "GENERAL").
//! MIDI callback -> lock-free queue -> SoundFont synth -> WASAPI, on a real-time audio thread.
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use rtrb::{Consumer, Producer, RingBuffer};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use std::error::Error;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

type Res<T> = Result<T, Box<dyn Error>>;
const PORT: &str = "GENERAL";
const ALL_OFF: u8 = 0xFF; // internal message: silence everything now

#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(name: *const u16, index: *mut u32) -> isize;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
}

/// Current time in 100 ns units, on the same clock WASAPI reports.
fn now_hns() -> i64 {
    let (mut c, mut f) = (0i64, 1i64);
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * 10_000_000 / f as i128) as i64
}

#[derive(Clone, Copy)]
struct Ev {
    msg: [u8; 3],
    t: i64,
}

#[derive(Default)]
struct Stats {
    notes: AtomicU64,
    sum: AtomicI64,
    max: AtomicI64,
    late: AtomicU64,
    last_rx: AtomicI64,
}

#[derive(Clone)]
struct Opts {
    shared: bool,
    bench: bool,
    probe: Option<usize>, // force the n-th exclusive format candidate
    period_ms: f64,
    gain: f32,
    sf2: std::path::PathBuf,
}

/// The keyboard reports most presses at its floor (10) and rarely exceeds ~60: spread that out.
fn curve(v: u8) -> i32 {
    (55 + (v as i32 - 10) * 72 / 50).clamp(1, 127)
}

/// Plays until the MIDI connection goes away (`live`), then returns so other apps get the sound card back.
fn audio(rx: &mut Consumer<Ev>, live: bool, greet: bool, font: &Arc<SoundFont>, o: &Opts, st: &Stats, bench: &mut Vec<f64>) -> Res<()> {
    let dev = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
    let mut client = dev.get_iaudioclient()?;
    let (fmt, bits, label);
    let mut queue = usize::MAX;
    if o.shared {
        let rate = client.get_mixformat()?.get_samplespersec() as usize;
        fmt = WaveFormat::new(32, 32, SampleType::Float, rate, 2, None);
        bits = 0;
        let (def, _) = client.get_device_period()?;
        client.initialize_client(&fmt, Direction::Render, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: def }, None)?;
        label = "shared";
        queue = (rate as f64 * def as f64 / 1e7 * 1.25) as usize;
    } else {
        let mut found = None;
        let d = dev.get_device_format()?;
        let own = (d.get_bitspersample() as usize, d.get_validbitspersample() as usize, d.get_samplespersec() as usize);
        let list = [own, (16, 16, own.2), (16, 16, 48000), (32, 24, 48000), (24, 24, 48000), (16, 16, 44100)];
        let pick = o.probe.map_or(0..list.len(), |i| i..i + 1);
        for &(store, valid, rate) in &list[pick] {
            if let Ok(f) = client.is_supported_exclusive_with_quirks(&WaveFormat::new(store, valid, SampleType::Int, rate, 2, None)) {
                found = Some((f, store));
                break;
            }
        }
        let (f, b) = found.ok_or("no exclusive format supported")?;
        let per = client.calculate_aligned_period_near((o.period_ms * 1e4) as i64, Some(128), &f)?;
        client.initialize_client(&f, Direction::Render, StreamMode::EventsExclusive { period_hns: per }, None)?;
        (fmt, bits, label) = (f, b, "exclusive");
    }
    let rate = fmt.get_samplespersec() as i64;
    let event = client.set_get_eventhandle()?;
    let render = client.get_audiorenderclient()?;
    let clock = client.get_audioclock()?;
    let freq = clock.get_frequency()? as f64;
    let cap = client.get_buffer_size()? as usize;

    let mut cfg = SynthesizerSettings::new(rate as i32);
    cfg.block_size = 16;
    cfg.maximum_polyphony = 128;
    cfg.enable_reverb_and_chorus = !o.bench && o.probe.is_none();
    let mut synth = Synthesizer::new(font, &cfg)?;
    synth.set_master_volume(o.gain);

    // Everything is allocated before the stream starts; the loop below never allocates.
    let align = fmt.get_blockalign() as usize;
    let (mut l, mut r, mut bytes) = (vec![0f32; cap], vec![0f32; cap], vec![0u8; cap * align]);
    let mut written = 0i64;
    let mut armed: Option<i64> = None;
    let first = cap.min(queue);
    render.write_to_device(&bytes[..first * align], None)?;
    written += first as i64;
    client.start_stream()?;
    println!("audio: {} {label}, {rate} Hz, {}-bit, buffer {cap} frames = {:.1} ms", dev.get_friendlyname()?, fmt.get_bitspersample(), cap as f64 * 1000.0 / rate as f64);
    let mut idx = 0u32;
    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut idx) };

    let mut prev = now_hns();
    let mut chime: &[i32] = if greet { &[72, 76, 79] } else { &[] };
    let mut chime_at = written;
    loop {
        event.wait_for_event(1000)?;
        if live && rx.is_abandoned() && rx.is_empty() {
            client.stop_stream()?;
            return Ok(());
        }
        if let [k, rest @ ..] = chime {
            if written >= chime_at {
                synth.note_on(15, *k, 60);
                synth.note_off(15, *k);
                (chime, chime_at) = (rest, written + rate / 8);
            }
        }
        let t = now_hns();
        if (t - prev) as f64 > 1.9 * cap as f64 * 1e7 / rate as f64 && written > 20 * cap as i64 {
            st.late.fetch_add(1, Relaxed);
        }
        prev = t;
        let free = client.get_available_space_in_frames()? as usize;
        let n = free.min(queue.saturating_sub(cap - free));
        if n == 0 {
            continue;
        }
        // when will frame `f` reach the output?
        let (pos, at) = clock.get_position()?;
        let plays_at = |f: i64| at as i64 + ((f as f64 / rate as f64 - pos as f64 / freq) * 1e7) as i64;
        while let Ok(e) = rx.pop() {
            let [s, a, b] = e.msg;
            if s == ALL_OFF {
                synth.note_off_all(true);
                armed = None;
                continue;
            }
            synth.process_midi_message((s & 15) as i32, (s & 0xF0) as i32, a as i32, b as i32);
            if s & 0xF0 == 0x90 && b > 0 {
                armed = Some(e.t);
                let d = plays_at(written) - e.t;
                st.notes.fetch_add(1, Relaxed);
                st.sum.fetch_add(d, Relaxed);
                st.max.fetch_max(d, Relaxed);
            }
        }
        synth.render(&mut l[..n], &mut r[..n]);
        if o.bench || o.probe.is_some() {
            if let Some(t0) = armed {
                if let Some(i) = (0..n).find(|&i| l[i].abs().max(r[i].abs()) > 0.0008) {
                    bench.push((plays_at(written + i as i64) - t0) as f64 / 1e4);
                    armed = None;
                    if bench.len() >= 15 {
                        return Ok(());
                    }
                }
            }
        }
        let out = &mut bytes[..n * align];
        for (i, f) in out.chunks_exact_mut(align).enumerate() {
            for (c, s) in f.chunks_exact_mut(align / 2).enumerate() {
                // soft clip so big chords never crackle
                let x = if c == 0 { l[i] } else { r[i] };
                let x = if x.abs() < 0.7 { x } else { x.signum() * (0.7 + 0.3 * ((x.abs() - 0.7) / 0.3).tanh()) };
                match bits {
                    0 => s.copy_from_slice(&x.to_le_bytes()),
                    16 => s.copy_from_slice(&((x * 32767.0) as i16).to_le_bytes()),
                    24 => s.copy_from_slice(&((x * 8_388_607.0) as i32).to_le_bytes()[..3]),
                    _ => s.copy_from_slice(&((x as f64 * 2_147_483_392.0) as i32).to_le_bytes()),
                }
            }
        }
        render.write_to_device(out, None)?;
        written += n as i64;
    }
}

struct Link {
    _input: MidiInputConnection<Producer<Ev>>,
    out: Option<MidiOutputConnection>,
    since: Instant,
    opened: i64,
    step: usize,
}

fn port_present() -> bool {
    MidiInput::new("lexkeys-scan").is_ok_and(|m| m.ports().iter().any(|p| m.port_name(p).is_ok_and(|n| n.contains(PORT))))
}

fn connect(st: &Arc<Stats>) -> Res<(Link, Consumer<Ev>)> {
    let mi = MidiInput::new("lexkeys")?;
    let p = mi.ports().into_iter().find(|p| mi.port_name(p).is_ok_and(|n| n.contains(PORT))).ok_or("port not found")?;
    let (tx, rx) = RingBuffer::new(1024);
    let st = st.clone();
    let on_midi = move |_: u64, m: &[u8], tx: &mut Producer<Ev>| {
        if m.is_empty() || m[0] >= 0xF0 {
            return;
        }
        let t = now_hns();
        let (a, b) = (m.get(1).copied().unwrap_or(0), m.get(2).copied().unwrap_or(0));
        let b = if m[0] & 0xF0 == 0x90 && b > 0 { curve(b) as u8 } else { b };
        let _ = tx.push(Ev { msg: [m[0], a, b], t });
        st.last_rx.store(t, Relaxed);
    };
    let input = mi.connect(&p, "in", on_midi, tx).map_err(|e| e.to_string())?;
    let out = MidiOutput::new("lexkeys").ok().and_then(|mo| {
        let p = mo.ports().into_iter().find(|p| mo.port_name(p).is_ok_and(|n| n.contains(PORT)))?;
        mo.connect(&p, "out").ok()
    });
    let now = Instant::now();
    Ok((Link { _input: input, out, since: now, opened: now_hns(), step: 0 }, rx))
}

impl Link {
    /// The keyboard can stay mute after connecting until the PC sends it something.
    /// Send silent note-offs every 3 s until the first note arrives, then leave it alone.
    /// One soft, full-length note at 21 s is the fallback: cut-off notes click on its speaker.
    fn wake(&mut self, last_rx: i64) {
        const FALLBACK: usize = 7;
        if last_rx > self.opened || self.since.elapsed().as_secs() < 3 * self.step as u64 {
            return;
        }
        if let Some(o) = &mut self.out {
            if self.step == FALLBACK {
                let _ = o.send(&[0x90, 60, 20]);
                std::thread::sleep(Duration::from_millis(300));
            }
            let _ = o.send(&[0x80, 60, 0]);
        }
        self.step += 1;
    }
}

fn main() -> Res<()> {
    let mut o = Opts {
        shared: false,
        probe: None,
        bench: false,
        period_ms: 3.0,
        gain: 0.8,
        sf2: concat!(env!("CARGO_MANIFEST_DIR"), "/assets/GeneralUser-GS.sf2").into(),
    };
    let mut probe = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--shared" => o.shared = true,
            "--probe" => probe = true,
            "--bench" => o.bench = true,
            "--period-ms" => o.period_ms = val()?.parse()?,
            "--gain" => o.gain = val()?.parse()?,
            "--sf2" => o.sf2 = val()?.into(),
            _ => return Err("usage: lexkeys [--shared] [--probe] [--bench] [--period-ms 3] [--gain 0.8] [--sf2 file]".into()),
        }
    }
    let font = Arc::new(SoundFont::new(&mut std::io::BufReader::new(std::fs::File::open(&o.sf2)?))?);
    let st = Arc::new(Stats::default());

    if probe {
        for (i, ms) in [(0, 3.0), (1, 3.0), (2, 3.0), (3, 3.0), (2, 10.0)].into_iter().enumerate() {
            let po = Opts { shared: false, probe: Some(ms.0), period_ms: ms.1, ..o.clone() };
            println!("--- {} beep(s)", i + 1);
            let (mut tx, mut rx) = RingBuffer::new(256);
            let (f2, st2) = (font.clone(), st.clone());
            let h = std::thread::spawn(move || {
                let _ = wasapi::initialize_mta();
                // bench mode returns after a fixed number of detected onsets, which ends the stream cleanly
                audio(&mut rx, false, false, &f2, &po, &st2, &mut vec![0.0; 13 - i]).map_err(|e| e.to_string())
            });
            std::thread::sleep(Duration::from_millis(700));
            for _ in 0..=i {
                let _ = tx.push(Ev { msg: [0x90, 76, 110], t: now_hns() });
                std::thread::sleep(Duration::from_millis(350));
                let _ = tx.push(Ev { msg: [ALL_OFF, 0, 0], t: 0 });
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = tx.push(Ev { msg: [0x90, 76, 110], t: now_hns() });
            std::thread::sleep(Duration::from_millis(900));
            if h.is_finished() {
                if let Ok(Err(e)) = h.join() {
                    println!("    not available: {e}");
                }
            }
        }
        return Ok(());
    }

    if o.bench {
        let (mut tx, mut rx) = RingBuffer::new(256);
        let (o2, st2) = (o.clone(), st.clone());
        let h = std::thread::spawn(move || {
            let _ = wasapi::initialize_mta();
            let mut v = vec![];
            let r = audio(&mut rx, false, false, &font, &o2, &st2, &mut v).map_err(|e| e.to_string());
            (r, v)
        });
        std::thread::sleep(Duration::from_millis(600));
        for i in 0..40u64 {
            if h.is_finished() {
                break;
            }
            let _ = tx.push(Ev { msg: [0x90, 72, 100], t: now_hns() });
            std::thread::sleep(Duration::from_millis(150));
            let _ = tx.push(Ev { msg: [ALL_OFF, 0, 0], t: 0 });
            std::thread::sleep(Duration::from_micros(250_000 + i * 1_370));
        }
        let (r, mut v) = h.join().map_err(|_| "audio thread panicked")?;
        r?;
        println!("note -> speaker output, ms: {}", v.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" "));
        v.sort_by(f64::total_cmp);
        println!("median {:.1} ms, min {:.1}, max {:.1}; late wakeups {}", v[v.len() / 2], v[0], v[v.len() - 1], st.late.load(Relaxed));
        return Ok(());
    }

    // The audio thread owns the synth; each MIDI connection hands it a fresh lock-free queue.
    let (qtx, qrx) = std::sync::mpsc::channel::<Consumer<Ev>>();
    let (mut o2, st2) = (o.clone(), st.clone());
    std::thread::spawn(move || {
        let _ = wasapi::initialize_mta();
        // Sleeps here, without holding the sound card, until a keyboard connects.
        while let Ok(mut rx) = qrx.recv() {
            o2.shared = o.shared;
            let mut greet = true;
            loop {
                let t = Instant::now();
                match audio(&mut rx, true, greet, &font, &o2, &st2, &mut vec![]) {
                    Ok(()) => break,
                    Err(e) => println!("audio: {e}"),
                }
                // A working stream that stops usually means the output changed: retry as is.
                if t.elapsed() < Duration::from_secs(2) && !o2.shared {
                    println!("audio: direct mode unavailable, sharing the output with other apps (more delay)");
                    o2.shared = true;
                }
                greet = false;
                std::thread::sleep(Duration::from_millis(500));
                if rx.is_abandoned() {
                    break;
                }
            }
            println!("audio: released, other apps can play");
        }
    });

    let start = Instant::now();
    let log = |m: String| println!("[{:7.1}s] {m}", start.elapsed().as_secs_f64());
    log("waiting for the keyboard (Ctrl+C to quit)".into());
    let mut link: Option<Link> = None;
    let (mut tick, mut told, mut err) = (0u64, 0u64, String::new());
    loop {
        std::thread::sleep(Duration::from_millis(100));
        tick += 1;
        if let Some(l) = &mut link {
            l.wake(st.last_rx.load(Relaxed));
            if tick % 5 == 0 && !port_present() {
                log(format!("keyboard disconnected after {} s", l.since.elapsed().as_secs()));
                link = None;
            }
        } else if tick % 3 == 0 && port_present() {
            match connect(&st) {
                Ok((l, rx)) => {
                    let _ = qtx.send(rx);
                    log(format!("keyboard connected (wake-up channel: {})", if l.out.is_some() { "ok" } else { "missing" }));
                    link = Some(l);
                }
                Err(e) if e.to_string() != err => {
                    err = e.to_string();
                    log(format!("keyboard found but not ready: {err}"));
                }
                Err(_) => {}
            }
        }
        let n = st.notes.load(Relaxed);
        if tick % 100 == 0 && n != told {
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

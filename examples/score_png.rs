//! Draws test pieces as sheet music into PNG files, offscreen: no window, no sound.
//!   cargo run --release --example score_png -- <folder> [file.mid]
//! `Painter::system` is the complete drawing code for a `score::System` and can move into the app.
#![allow(unsafe_op_in_unsafe_fn)]
use generic_piano_learning::ffi::*;
use generic_piano_learning::model::*;
use generic_piano_learning::png;
use generic_piano_learning::score::*;
use generic_piano_learning::song::{build, builtin, load, transposed};
use std::collections::HashMap;
use std::ptr::{null, null_mut};

// ---------------------------------------------------------------- drawing

const PAPER: u32 = 0xF7F8FA;
const INK: u32 = 0x15161A;
const STAFF_LINE: u32 = 0x6E727B;
const GREY: u32 = 0x6B707C;

/// Code point, font size and offset of the font's origin from the reference point, in staff spaces.
fn place(sym: Sym) -> (u32, f32, f32, f32) {
    match sym {
        Sym::HeadBlack => (0x1D158, 4.5, -0.430, 0.452),
        Sym::HeadVoid => (0x1D157, 4.5, -0.430, 0.452),
        Sym::HeadWhole => (0x1D15D, 4.5, -0.234, 0.500),
        Sym::Flag8 => (0x1D16E, 4.5, -0.06, 3.15),
        Sym::Flag16 => (0x1D16F, 4.5, -0.06, 3.15),
        Sym::ClefG => (0x1D11E, 6.6, -0.29, 1.25),
        Sym::ClefF => (0x1D122, 4.63, -0.22, 2.07),
        Sym::Sharp => (0x266F, 4.0, -0.09, 1.40),
        Sym::Natural => (0x266E, 4.0, -0.37, 1.40),
        Sym::Flat => (0x266D, 3.58, -0.33, 0.573),
        Sym::DoubleSharp => (0x1D12A, 4.0, -0.18, 2.30),
        Sym::DoubleFlat => (0x1D12B, 3.58, -0.33, 0.573),
        Sym::Rest4 => (0x1D13D, 4.2, -0.18, 1.47),
        Sym::Rest8 => (0x1D13E, 4.5, -0.20, 2.33),
        Sym::Rest16 => (0x1D13F, 4.5, -0.20, 2.33),
        Sym::Dot => (0x1D16D, 4.0, 0.0, 1.40),
        Sym::Ped => (0x1D1AE, PED_EM, -0.029 * PED_EM, 0.498 * PED_EM),
        Sym::Digit | Sym::Finger | Sym::BarNo | Sym::Dyn | Sym::Word => (0, 1.0, 0.0, 0.0),
    }
}
const HEAD_STRETCH: f32 = 1.18; // the font's noteheads are too round

fn rgb(c: u32) -> ColorF {
    ColorF { r: (c >> 16 & 255) as f32 / 255.0, g: (c >> 8 & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a: 1.0 }
}

struct Painter {
    factory: Com,
    dc: Com,
    brush: Com,
    faces: [Com; 6],      // music, digits, fingers, bar numbers, dynamics, words
    ids: [Vec<u16>; 6],   // glyph indices: one per `Sym` for music, 0..=9 for the numbers, p m f for the dynamics
    _d3d: Com,
}
const MUSIC: [Sym; 17] = [
    Sym::HeadBlack, Sym::HeadVoid, Sym::HeadWhole, Sym::Flag8, Sym::Flag16, Sym::ClefG, Sym::ClefF, Sym::Sharp, Sym::Natural, Sym::Flat,
    Sym::DoubleSharp, Sym::DoubleFlat, Sym::Rest4, Sym::Rest8, Sym::Rest16, Sym::Dot, Sym::Ped,
];

/// Glyphs that fit into one DrawGlyphRun.
#[derive(Default)]
struct Run {
    ids: Vec<u16>,
    offsets: Vec<GlyphOffset>,
}
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct RunKey {
    face: usize,
    em: u32, // f32 bits
    color: u32,
    head: bool,
    flip: bool,
}

impl Painter {
    unsafe fn new() -> Result<Painter, String> {
        let mut d3d = Com::null();
        let mut r = -1;
        for driver in [1, 5] {
            r = D3D11CreateDevice(null_mut(), driver, 0, 0x20, null(), 0, 7, d3d.out(), null_mut(), null_mut());
            if r >= 0 {
                break;
            }
        }
        hr(r, "D3D11CreateDevice")?;
        let mut factory = Com::null();
        hr(D2D1CreateFactory(0, &IID_ID2D1Factory1, null(), factory.out()), "D2D1CreateFactory")?;
        let dc = d2d::create_device_context(&d2d::create_device(&factory, &d3d.cast(&IID_IDXGIDevice1)?)?)?;
        let mut dwrite = Com::null();
        hr(DWriteCreateFactory(0, &IID_IDWriteFactory, dwrite.out()), "DWriteCreateFactory")?;
        let fonts = dw::system_fonts(&dwrite)?;
        let faces = [
            dw::font_face(&fonts, "Segoe UI Symbol", 400, false)?,
            dw::font_face(&fonts, "Segoe UI", 900, false)?,
            dw::font_face(&fonts, "Bahnschrift", 400, false)?,
            dw::font_face(&fonts, "Segoe UI", 400, true)?,
            dw::font_face(&fonts, "Times New Roman", 700, true)?,
            dw::font_face(&fonts, "Times New Roman", 400, true)?,
        ];
        let ids = std::array::from_fn(|i| {
            let chars: Vec<u32> = match i {
                0 => MUSIC.map(|s| place(s).0).to_vec(),
                4 => ['p', 'm', 'f'].map(|c| c as u32).to_vec(),
                5 => WORD_LETTERS.map(|c| c as u32).to_vec(),
                _ => (48..58).collect(),
            };
            let mut ids = vec![0; chars.len()];
            dw::face_glyph_indices(&faces[i], &chars, &mut ids);
            ids
        });
        let brush = dc::create_solid_color_brush(&dc, &rgb(0))?;
        Ok(Painter { factory, dc, brush, faces, ids, _d3d: d3d })
    }
    unsafe fn color(&self, c: u32) -> &Com {
        d2d::brush_set_color(&self.brush, &rgb(c));
        &self.brush
    }

    /// One system with its origin (top line of the treble staff, left end) at (x, y); `s` = DIPs per staff space.
    unsafe fn system(&self, sys: &System, x: f32, y: f32, s: f32, color: &dyn Fn(NoteId) -> u32) {
        let dc = &self.dc;
        let base = [s, 0.0, 0.0, s, x, y];
        dc::set_transform(dc, &base);
        for i in 0..10 {
            let y = if i < 5 { i as f32 } else { sys.bass_y + i as f32 - 5.0 };
            dc::draw_line(dc, Pt { x: 0.0, y }, Pt { x: sys.width, y }, self.color(STAFF_LINE), 0.1, null_mut());
        }
        self.brace(sys.bass_y + 4.0);
        for l in &sys.lines {
            dc::draw_line(dc, Pt { x: l.x0, y: l.y0 }, Pt { x: l.x1, y: l.y1 }, self.color(INK), l.w, null_mut());
        }
        for b in &sys.blocks {
            dc::fill_rectangle(dc, &RectF { l: b.x, t: b.y, r: b.x + b.w, b: b.y + b.h }, self.color(INK));
        }
        for t in &sys.ties {
            self.tie(t);
        }
        for b in &sys.beams {
            let k = (b.y1 - b.y0) / (b.x1 - b.x0); // a shear keeps both ends vertical
            dc::set_transform(dc, &[s, k * s, 0.0, s, x, y - k * b.x0 * s]);
            dc::fill_rectangle(dc, &RectF { l: b.x0, t: b.y0, r: b.x1, b: b.y0 + BEAM_T }, self.color(INK));
        }
        let mut runs: HashMap<RunKey, Run> = HashMap::new();
        for g in sys.prefix.iter().chain(&sys.glyphs) {
            let (_, em, dx, dy) = place(g.sym);
            let (face, id) = match g.sym {
                Sym::Digit => (1, g.arg as usize),
                Sym::Finger => (2, g.arg as usize),
                Sym::BarNo => (3, g.arg as usize),
                Sym::Dyn => (4, g.arg as usize),
                Sym::Word => (5, g.arg as usize),
                _ => (0, MUSIC.iter().position(|&m| m == g.sym).unwrap_or(0)),
            };
            let head = matches!(g.sym, Sym::HeadBlack | Sym::HeadVoid | Sym::HeadWhole);
            let c = if g.sym == Sym::BarNo { GREY } else if g.note == NO_NOTE { INK } else { color(g.note) };
            let run = runs.entry(RunKey { face, em: (em * g.size).to_bits(), color: c, head, flip: g.flip }).or_default();
            run.ids.push(self.ids[face][id]);
            let y = if g.flip { -g.y } else { g.y };
            run.offsets.push(GlyphOffset { advance: (g.x + dx * g.size) / if head { HEAD_STRETCH } else { 1.0 }, ascender: -(y + dy * g.size) });
        }
        for (k, r) in &runs {
            let sx = if k.head { HEAD_STRETCH } else { 1.0 };
            dc::set_transform(dc, &[s * sx, 0.0, 0.0, if k.flip { -s } else { s }, x, y]);
            let zero = vec![0f32; r.ids.len()];
            let run = GlyphRun { face: self.faces[k.face].0, em: f32::from_bits(k.em), count: r.ids.len() as u32, indices: r.ids.as_ptr(), advances: zero.as_ptr(), offsets: r.offsets.as_ptr(), sideways: 0, bidi: 0 };
            dc::draw_glyph_run(dc, Pt { x: 0.0, y: 0.0 }, &run, self.color(k.color));
        }
        dc::set_transform(dc, &IDENTITY);
    }

    /// Fills a closed outline of Bezier curves in the current transform.
    unsafe fn shape(&self, from: Pt, curves: &[Bezier]) {
        let geo = d2d::create_path_geometry(&self.factory).unwrap();
        let sink = d2d::path_open(&geo).unwrap();
        d2d::sink_begin_figure(&sink, from, 0);
        d2d::sink_add_beziers(&sink, curves);
        d2d::sink_end_figure(&sink, 1);
        d2d::sink_close(&sink);
        dc::fill_geometry(&self.dc, &geo, self.color(INK));
    }
    unsafe fn tie(&self, t: &Tie) {
        let len = t.x1 - t.x0;
        let h = TIE_H.min(0.3 + 0.12 * len); // short ties are flatter
        let (h, h2) = if t.up { (-h, -h - 0.22) } else { (h, h + 0.22) };
        let (a, b, q) = (Pt { x: t.x0, y: t.y }, Pt { x: t.x1, y: t.y }, len * 0.25);
        let at = |x: f32, dy: f32| Pt { x, y: t.y + dy };
        self.shape(a, &[Bezier { c1: at(t.x0 + q, h), c2: at(t.x1 - q, h), end: b }, Bezier { c1: at(t.x1 - q, h2), c2: at(t.x0 + q, h2), end: a }]);
    }
    /// The curly bracket left of both staves, from y = 0 to `h`: the mockup's outline in its 14 x 131 box, scaled.
    unsafe fn brace(&self, h: f32) {
        let p = |x: f32, y: f32| Pt { x: -1.4 + (x - 1.0) * 1.2 / 14.0, y: (y - 45.0) * h / 131.0 };
        let b = |c1, c2, end| Bezier { c1, c2, end };
        self.shape(p(9.0, 45.0), &[
            b(p(1.0, 70.0), p(12.0, 92.0), p(3.0, 110.5)),
            b(p(12.0, 129.0), p(1.0, 151.0), p(9.0, 176.0)),
            b(p(6.0, 151.0), p(15.0, 129.0), p(7.0, 110.5)),
            b(p(15.0, 92.0), p(6.0, 70.0), p(9.0, 45.0)),
        ]);
    }
}

/// Draws the systems of `score` below each other. Returns the PNG.
unsafe fn picture(p: &Painter, score: &Score, s: f32, scale: f32, color: &dyn Fn(NoteId) -> u32) -> Result<Vec<u8>, String> {
    const MARGIN: f32 = 30.0;
    const GAP: f32 = 1.5;
    let w = score.systems.iter().map(|y| y.width).fold(0.0, f32::max) * s + 2.0 * MARGIN;
    let h = score.systems.iter().map(|y| (y.bottom - y.top + GAP) * s).sum::<f32>() + 2.0 * MARGIN;
    let size = SizeU { w: (w * scale) as u32, h: (h * scale) as u32 };
    let mut props = BitmapProps1 { format: FMT_BGRA, alpha: 1, dpi_x: 96.0 * scale, dpi_y: 96.0 * scale, options: 1, color_context: null_mut() };
    let target = dc::create_bitmap(&p.dc, size, &props)?;
    dc::set_target(&p.dc, target.0);
    dc::set_dpi(&p.dc, 96.0 * scale, 96.0 * scale);
    dc::set_text_antialias_mode(&p.dc, 2);
    dc::begin_draw(&p.dc);
    dc::clear(&p.dc, &rgb(PAPER));
    let mut y = MARGIN;
    for sys in &score.systems {
        p.system(sys, MARGIN, y - sys.top * s, s, color);
        y += (sys.bottom - sys.top + GAP) * s;
    }
    hr(dc::end_draw(&p.dc), "EndDraw")?;
    dc::set_target(&p.dc, null_mut());
    props.options = 2 | 4; // cannot draw, CPU can read
    let copy = dc::create_bitmap(&p.dc, size, &props)?;
    hr(d2d::bitmap_copy_from_bitmap(&copy, &target), "CopyFromBitmap")?;
    let m = d2d::bitmap_map(&copy)?;
    let px = std::slice::from_raw_parts(m.bits, m.pitch as usize * size.h as usize);
    let file = png::encode(size.w as usize, size.h as usize, px, m.pitch as usize);
    d2d::bitmap_unmap(&copy);
    Ok(file)
}

// ---------------------------------------------------------------- test pieces

/// Reads "60 64:.5 r 60+64+67:2 |": key, chord or rest, then its length in quarters (default 1).
fn part(text: &str, hand: Hand, notes: &mut Vec<DraftNote>) {
    let mut tick = 0.0;
    for word in text.split_whitespace().filter(|w| *w != "|") {
        let (keys, len) = word.split_once(':').map_or((word, 1.0), |(k, l)| (k, l.parse::<f64>().unwrap()));
        let end = tick + len * PPQ as f64;
        for k in keys.split('+').filter(|k| *k != "r") {
            notes.push(DraftNote { tick0: tick.round() as u32, tick1: end.round() as u32, key: k.parse().unwrap(), vel: 80, hand });
        }
        tick = end;
    }
}
fn song(time: (u8, u8), sharps: i8, minor: bool, notes: Vec<DraftNote>) -> Song {
    build(&Draft { title: String::new(), notes, bpm: 120.0, time, key: Some(KeySig { tick: 0, sharps, minor }) })
}
fn two_hands(time: (u8, u8), sharps: i8, minor: bool, right: &str, left: &str) -> Song {
    let mut notes = vec![];
    part(right, Hand::Right, &mut notes);
    part(left, Hand::Left, &mut notes);
    song(time, sharps, minor, notes)
}

/// Ode to Joy as a person plays it: early, late, uneven, notes let go early or held over.
fn sloppy(s: &Song) -> Song {
    let mut seed = 7u32;
    let mut r = |n: i32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as i32 % (2 * n + 1) - n
    };
    let notes = s.notes.iter().map(|n| {
        let len = (n.tick1 - n.tick0) as i32;
        let t0 = (n.tick0 as i32 + r(35)).max(0);
        DraftNote { tick0: t0 as u32, tick1: (t0 + (len * 85 / 100 + r(len / 6)).max(40)) as u32, key: n.key, vel: n.vel, hand: n.hand }
    });
    song((4, 4), 0, false, notes.collect())
}

fn pieces() -> Vec<(&'static str, Song)> {
    let mut own = builtin().into_iter();
    let (ode, prelude) = (own.next().unwrap(), own.next().unwrap());
    let low = transposed(&ode, -1);
    vec![
        ("messy", sloppy(&ode)),
        ("ode", ode),
        ("ode_low", low),
        ("prelude_low", transposed(&prelude, -1)),
        ("prelude", prelude),
        ("reading_low", build(&generic_piano_learning::reading::generate(1, 3, (21, 64)))),
        ("high", transposed(&two_hands((3, 4), 3, false, "69 73 76 | 80:2 78 | 76 74 73 | 73:3", "64:1.5 61:1.5 | 62:3 | 64 68 64 | 57+64:3"), 1)),
        ("f_major", two_hands((3, 4), -1, false,
            "72 70:.5 69:.5 67:.5 65:.5 | 69 67:2 | 70:.5 69:.5 67:.5 65:.5 64:.5 62:.5 | 65:3 | 65+69+72:2 71:.5 72:.5 | 74:1.5 72:.5 70 | 64+67+72 r 64+67+70 | 65+69:3",
            "41 53+57 53+57 | 48 52+58 52+58 | 43 50+58 50+58 | 41:2 r | 53+57:3 | 46:2 49 | 48:2 48 | 41+53:3")),
        ("a_minor", two_hands((3, 8), 0, true,
            "r:1 76:.25 75:.25 | 76:.25 75:.25 76:.25 71:.25 74:.25 72:.25 | 69:.5 r:.25 60:.25 64:.25 69:.25 | 71:.5 r:.25 64:.25 68:.25 71:.25 | 72:.5 r:.25 64:.25 76:.25 75:.25 | 76:.25 75:.25 76:.25 71:.25 74:.25 72:.25 | 69:.5 r:.25 60:.25 64:.25 69:.25 | 71:.5 r:.25 64:.25 72:.25 71:.25 | 69:.75 70:.25 69:.25 68:.25 | 69:1.5",
            "r:1.5 | r:1.5 | 45:.25 52:.25 57:.25 r:.75 | 40:.25 52:.25 56:.25 r:.75 | 45:.25 52:.25 57:.25 r:.75 | r:1.5 | 45:.25 52:.25 57:.25 r:.75 | 40:.25 52:.25 56:.25 r:.75 | 45:1 44:.5 | 45+52:1.5")),
        ("six_eight", two_hands((6, 8), 1, false,
            "67:.5 69:.5 71:.5 74:1 71:.5 | 72:.75 71:.25 69:.5 67:1.5 | 69:.25 71:.25 72:.5 74:.5 76:1 74:.5 | 79:3 | 74:.5 r:1 r:1.5 | r:.5 71:1 69:1 66:.5 | 67:3",
            "55:1.5 50:1.5 | 48:1.5 43:1 50:.5 | 42:1.5 50:1.5 | 43+50:3 | r:3 | 50:1 48:.5 45:1.5 | 43:3")),
        ("triplets", two_hands((4, 4), 2, false,
            "66:.33333 67:.33333 69:.33334 74:1 73:.66667 71:.33333 69:1 | 67:.5 69:.5 71:.5 73:.5 74:.33333 r:.33333 78:.33334 76:1 | 78:.75 76:.25 74:.25 73:.5 71:.25 69:.25 71:.25 73:.25 74:.25 73:.5 69:.25 67:.25 | 85:.33333 83:.33333 81:.33334 80:.33333 79:.33333 78:.33334 66:2",
            "50:.33333 54:.33333 57:.33334 50:.33333 54:.33333 57:.33334 45:2 | r:2 43:1 45:1 | 38:.5 50:.5 r:.5 50:1 49:.5 47:1 | 50+57:4")),
        ("chords", two_hands((4, 4), -3, false,
            "60+62+65+67:2 63+67+68+72:2 | 72+73+75+77+78 71+72+74 60+66 60+61+64:.5 59+62+65:.5 | 72:1.5 70:.5 68+69:2 | 74+75:4",
            "48+50+55+57:1 51+55+58 44+45+49+51:2 | 36+43+48:2 39+46+51:1.5 38:.5 | 53+54+56:4 | 48+55:4")),
        ("extremes", two_hands((4, 4), 0, false,
            "84 86 88 89 | 91 93 95 96 | 98 100 101 103 | 105 106 107 108 | 60 57 55 53 | 52 50 48 47 | 45+57:4 | 72 96 60 84 | 72:4",
            "36 33 31 29 | 28 26 24 23 | 21 22 24 21+33 | 36:4 | 60 62 64 65 | 67 69 71 72 | 74:4 | 36 60 64 43 | 48:4")),
        ("two_voices", voices()),
        ("changes", changes()),
    ]
}

/// D major to C major to A flat major, 4/4 to 3/4, notes tied over bar lines.
fn changes() -> Song {
    let right = "66 67 69 73 | 74:6 | 72 71 69 | 67:4 65 64 | 63 61 60 | 68:3 | 67:2 65:4 | 60+63+68:3";
    let left = "50:4 | 45:4 | 48:3 | 43:6 | 44:3 | 51:3 | 49:3 | 51:3 | 44:3";
    let mut s = two_hands((3, 4), 2, false, right, left);
    let end = s.bars[s.bars.len() - 1];
    s.bars = [0, 1920].map(|tick| Bar { tick, num: 4, t: s.tick_to_sec(tick as f64), ..end }).into_iter().collect();
    while s.bars[s.bars.len() - 1].tick < end.tick {
        let tick = 3840 + (s.bars.len() as u32 - 2) * 1440;
        s.bars.push(Bar { tick, t: s.tick_to_sec(tick as f64), ..end });
    }
    s.key_sigs.push(KeySig { tick: 3840, sharps: 0, minor: false });
    s.key_sigs.push(KeySig { tick: 3840 + 3 * 1440, sharps: -4, minor: false });
    s
}

/// Held notes under and over moving ones, in both hands.
fn voices() -> Song {
    let mut notes = vec![];
    part("79 77 76 74 | 76:1.5 77:.5 79:2 | 72 74 75 76 | 77:3 r | 74:2 72:2 | 72:4", Hand::Right, &mut notes);
    part("72:2 71:2 | 72:4 | 69:2 67:1.5 70:.5 | r 72 71 72 | 72:2 72+64:2", Hand::Right, &mut notes);
    part("r:.5 55:.5 52:.5 55:.5 r:.5 55:.5 53:.5 55:.5 | 52:4 | r 57 r 55 | 57:3 56 | 57:3 58 | 55:4", Hand::Left, &mut notes);
    part("48:2 43:2 | 48:1 50:1 48:2 | 41:2 43:2 | 41:4 | 43:4 | 36:4", Hand::Left, &mut notes);
    song((4, 4), 0, false, notes)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().unwrap_or("target/score".into()));
    std::fs::create_dir_all(&dir).unwrap();
    let show = |name: &str, s: &Song| unsafe {
        let p = Painter::new().unwrap();
        let color = |_| INK;
        let t = std::time::Instant::now();
        let e = engrave(s);
        let t1 = t.elapsed();
        let page = layout(&e, s, Layout::Page { width: 86.0 }, 0..usize::MAX, Fingering::Moves);
        println!("{name}: {} notes, {} systems, engrave {:.2?}, layout {:.2?}", s.notes.len(), page.systems.len(), t1, t.elapsed() - t1);
        std::fs::write(dir.join(format!("{name}.png")), picture(&p, &page, 11.0, 1.5, &color).unwrap()).unwrap();
        let strip = layout(&e, s, Layout::Strip, 0..6, Fingering::All);
        std::fs::write(dir.join(format!("{name}_strip.png")), picture(&p, &strip, 11.0, 1.5, &color).unwrap()).unwrap();
    };
    match args.next() {
        Some(f) => show("file", &load(f.as_ref()).unwrap()),
        None => pieces().iter().for_each(|(name, s)| show(name, s)),
    }
}

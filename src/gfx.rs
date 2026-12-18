//! Drawing. Owns every COM object. All units are DIPs (1/96 inch at 100 %), colours are 0xAARRGGBB.
use crate::ffi::*;
use crate::model::{NO_NOTE, NoteId};
use crate::png;
use crate::vcall;
use crate::score::{BEAM_T, Glyph, PED_EM, Sym, System, TIE_H};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ptr::{null, null_mut};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF { l: x, t: y, r: x + w, b: y + h }
}
pub const fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}
impl RectF {
    pub fn w(&self) -> f32 {
        self.r - self.l
    }
    pub fn h(&self) -> f32 {
        self.b - self.t
    }
    pub fn center(&self) -> Pt {
        pt((self.l + self.r) / 2.0, (self.t + self.b) / 2.0)
    }
    pub fn inset(&self, d: f32) -> RectF {
        RectF { l: self.l + d, t: self.t + d, r: self.r - d, b: self.b - d }
    }
    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.l && p.x < self.r && p.y >= self.t && p.y < self.b
    }
    /// Takes `w` off the left / right side of `self` and returns it: the way rows are laid out.
    pub fn cut_left(&mut self, w: f32) -> RectF {
        let r = RectF { r: self.l + w, ..*self };
        self.l += w;
        r
    }
    pub fn cut_right(&mut self, w: f32) -> RectF {
        let r = RectF { l: self.r - w, ..*self };
        self.r -= w;
        r
    }
}
/// `c` with its opacity multiplied by `a`.
pub fn fade(c: u32, a: f32) -> u32 {
    let a = (c >> 24) as f32 * a.clamp(0.0, 1.0);
    (c & 0xFF_FFFF) | ((a + 0.5) as u32) << 24
}
/// Blend from `a` to `b`.
pub fn mix(a: u32, b: u32, k: f32) -> u32 {
    [24, 16, 8, 0].iter().fold(0, |out, &s| {
        let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
        out | ((x + (y - x) * k.clamp(0.0, 1.0) + 0.5) as u32) << s
    })
}
fn color_f(c: u32) -> ColorF {
    let f = |s: u32| (c >> s & 255) as f32 / 255.0;
    ColorF { r: f(16), g: f(8), b: f(0), a: f(24) }
}

struct Text {
    layout: Com,
    w: f32,
    h: f32,
}
/// Music glyphs that share font, size, stretch and colour: one DrawGlyphRun.
struct Run {
    key: (usize, u32, u8, u32), // face, em bits, transform (0 plain, 1 heads, 2 upside-down flags), colour
    ids: Vec<u16>,
    offs: Vec<GlyphOffset>,
}

pub struct Gfx {
    pub w: f32,
    pub h: f32,
    pub scale: f32, // physical pixels per DIP
    /// Text baselines land on whole pixels (crisp). Switch off for text that moves smoothly.
    pub snap_text: bool,
    pub frame_handle: HANDLE, // signalled when the next frame may be drawn; 0 offscreen
    swap: Com,
    target: Com,
    dc: Com,
    brush: Com,
    round: Com,
    brace: Com,
    tie: Com,
    factory: Com,
    dwrite: Com,
    formats: HashMap<(u32, bool, bool), Com>,
    texts: HashMap<u64, Text>,
    ascent: f32, // top of a line to its baseline (Bahnschrift, as a fraction of the font size)
    cap: f32,
    faces: [Com; 6], // Segoe UI Symbol, Segoe UI Black, Bahnschrift 400, Segoe UI italic, Times New Roman bold italic, Times New Roman italic
    symbols: [u16; 17],
    digits: [[u16; 10]; 4],
    letters: [u16; 3], // p, m, f of the dynamics
    words: [u16; 8],   // the letters of "cresc." and "dim." (`WORD_LETTERS`)
    runs: Vec<Run>,
    zeros: Vec<f32>,
}

/// Sym -> code point, em, dx, dy (architecture A.6), in the order of `enum Sym`.
const SYMBOLS: [(u32, f32, f32, f32); 17] = [
    (0x1D158, 4.5, -0.430, 0.452),
    (0x1D157, 4.5, -0.430, 0.452),
    (0x1D15D, 4.5, -0.234, 0.500),
    (0x1D16E, 4.5, -0.06, 3.15),
    (0x1D16F, 4.5, -0.06, 3.15),
    (0x1D11E, 6.6, -0.29, 1.25),
    (0x1D122, 4.63, -0.22, 2.07),
    (0x266F, 4.0, -0.09, 1.40),
    (0x266E, 4.0, -0.37, 1.40),
    (0x266D, 3.58, -0.33, 0.573),
    (0x1D12A, 4.0, -0.18, 2.30),
    (0x1D12B, 3.58, -0.33, 0.573),
    (0x1D13D, 4.2, -0.18, 1.47),
    (0x1D13E, 4.5, -0.20, 2.33),
    (0x1D13F, 4.5, -0.20, 2.33),
    (0x1D16D, 4.0, 0.0, 1.40),
    (0x1D1AE, PED_EM, -0.029 * PED_EM, 0.498 * PED_EM), // the ink starts 0.029 em right of the origin and 0.498 em above it
];
const HEAD_SX: f32 = 1.18; // the font's noteheads are too round
pub const STAFF: u32 = 0xFF7A7F8A;
const BAR_NO: u32 = 0x6B707C;

impl Gfx {
    /// For a window: flip-model swap chain, one frame of latency.
    pub fn new(hwnd: HWND, w_px: u32, h_px: u32, dpi: f32) -> Result<Gfx, String> {
        unsafe {
            let (mut g, d3d) = Gfx::device()?;
            let dxgi_dev = d3d.cast(&IID_IDXGIDevice1)?;
            let factory = dxgi::get_parent(&dxgi::device_get_adapter(&dxgi_dev)?, &IID_IDXGIFactory2)?;
            let desc = SwapChainDesc1 { width: w_px.max(1), height: h_px.max(1), format: FMT_BGRA, sample_count: 1, buffer_usage: 0x20, buffer_count: 2, scaling: 1, swap_effect: 4, alpha_mode: 3, flags: SWAP_FLAGS, ..Default::default() };
            g.swap = dxgi::factory_create_swap_chain_for_hwnd(&factory, &d3d, hwnd, &desc)?;
            dxgi::factory_make_window_association(&factory, hwnd, 3);
            dxgi::device_set_max_latency(&dxgi_dev, 1);
            let sc2 = g.swap.cast(&IID_IDXGISwapChain2)?;
            hr(dxgi::set_max_latency(&sc2, 1), "SetMaximumFrameLatency")?;
            g.frame_handle = dxgi::waitable(&sc2);
            g.bind(w_px, h_px, dpi)?;
            Ok(g)
        }
    }
    /// For pictures (`--shot`, the window icon). `w`, `h` in DIPs.
    pub fn offscreen(w: f32, h: f32, scale: f32) -> Result<Gfx, String> {
        unsafe {
            let (mut g, _) = Gfx::device()?;
            (g.w, g.h, g.scale) = (w, h, scale);
            g.target = g.bitmap(1)?;
            dc::set_target(&g.dc, g.target.0);
            dc::set_dpi(&g.dc, 96.0 * scale, 96.0 * scale);
            Ok(g)
        }
    }
    unsafe fn device() -> Result<(Gfx, Com), String> {
        let (mut d3d, mut factory, mut dwrite) = (Com::null(), Com::null(), Com::null());
        // 1 = graphics card, 5 = software renderer
        let code = [1, 5].iter().map(|&driver| D3D11CreateDevice(null_mut(), driver, 0, 0x20, null(), 0, 7, d3d.out(), null_mut(), null_mut())).find(|&r| r >= 0);
        code.ok_or("D3D11CreateDevice failed")?;
        hr(D2D1CreateFactory(0, &IID_ID2D1Factory1, null(), factory.out()), "D2D1CreateFactory")?;
        hr(DWriteCreateFactory(0, &IID_IDWriteFactory, dwrite.out()), "DWriteCreateFactory")?;
        let dc = d2d::create_device_context(&d2d::create_device(&factory, &d3d.cast(&IID_IDXGIDevice1)?)?)?;
        dc::set_text_antialias_mode(&dc, 2);
        let brush = dc::create_solid_color_brush(&dc, &ColorF::default())?;
        let round = d2d::create_stroke_style(&factory, &StrokeProps { start_cap: 2, end_cap: 2, dash_cap: 0, line_join: 2, miter_limit: 10.0, dash_style: 0, dash_offset: 0.0 })?;
        let fonts = dw::system_fonts(&dwrite)?;
        let face = |family, weight, italic| dw::font_face(&fonts, family, weight, italic);
        // dynamics in the engraved style: Times New Roman Bold Italic, else the plain letters of the music font
        let (serif, letters) = match face("Times New Roman", 700, true) {
            Ok(f) => (f, ['p', 'm', 'f'].map(|c| c as u32)),
            Err(_) => (face("Segoe UI Symbol", 400, false)?, [0x1D18F, 0x1D190, 0x1D191]),
        };
        // "cresc." and "dim." in Times New Roman Italic, else Segoe UI italic
        let words_face = face("Times New Roman", 400, true).or_else(|_| face("Segoe UI", 400, true))?;
        let faces = [face("Segoe UI Symbol", 400, false)?, face("Segoe UI", 900, false)?, face("Bahnschrift", 400, false)?, face("Segoe UI", 400, true)?, serif, words_face];
        let (mut symbols, mut digits, mut ids, mut words) = ([0; 17], [[0; 10]; 4], [0; 3], [0; 8]);
        dw::face_glyph_indices(&faces[4], &letters, &mut ids);
        dw::face_glyph_indices(&faces[5], &crate::score::WORD_LETTERS.map(|c| c as u32), &mut words);
        dw::face_glyph_indices(&faces[0], &SYMBOLS.map(|s| s.0), &mut symbols);
        for (face, ids) in faces.iter().zip(&mut digits) {
            dw::face_glyph_indices(face, &std::array::from_fn::<u32, 10, _>(|d| '0' as u32 + d as u32), ids);
        }
        let m = dw::face_metrics(&faces[2]);
        let em = m.units_per_em as f32;
        let mut g = Gfx {
            w: 0.0, h: 0.0, scale: 1.0, snap_text: true, frame_handle: 0,
            swap: Com::null(), target: Com::null(), dc, brush, round, brace: Com::null(), tie: Com::null(), factory, dwrite,
            formats: HashMap::new(), texts: HashMap::new(), ascent: (m.ascent as f32 + m.line_gap as f32) / em, cap: m.cap_height as f32 / em,
            faces, symbols, digits, letters: ids, words, runs: vec![], zeros: vec![],
        };
        // unit height, x in staff spaces
        g.brace = g.path(pt(-0.35, 0.0), &[
            [(-1.15, 0.19), (-0.05, 0.36), (-0.95, 0.5)], [(-0.05, 0.64), (-1.15, 0.81), (-0.35, 1.0)],
            [(-0.65, 0.81), (0.25, 0.64), (-0.55, 0.5)], [(0.25, 0.36), (-0.65, 0.19), (-0.35, 0.0)],
        ]);
        let t = TIE_H + 0.22;
        g.tie = g.path(pt(0.0, 0.0), &[[(0.25, TIE_H), (0.75, TIE_H), (1.0, 0.0)], [(0.75, t), (0.25, t), (0.0, 0.0)]]);
        Ok((g, d3d))
    }
    unsafe fn bind(&mut self, w_px: u32, h_px: u32, dpi: f32) -> Result<(), String> {
        let surface = dxgi::get_buffer(&self.swap, 0, &IID_IDXGISurface)?;
        self.target = dc::create_bitmap_from_dxgi_surface(&self.dc, &surface, &BitmapProps1 { format: FMT_BGRA, alpha: 3, dpi_x: dpi, dpi_y: dpi, options: 1 | 2, color_context: null_mut() })?;
        dc::set_target(&self.dc, self.target.0);
        dc::set_dpi(&self.dc, dpi, dpi);
        self.scale = dpi / 96.0;
        (self.w, self.h) = (w_px as f32 / self.scale, h_px as f32 / self.scale);
        Ok(())
    }
    unsafe fn bitmap(&self, options: u32) -> Result<Com, String> {
        let size = SizeU { w: (self.w * self.scale).round() as u32, h: (self.h * self.scale).round() as u32 };
        dc::create_bitmap(&self.dc, size, &BitmapProps1 { format: FMT_BGRA, alpha: 1, dpi_x: 96.0 * self.scale, dpi_y: 96.0 * self.scale, options, color_context: null_mut() })
    }
    pub fn resize(&mut self, w_px: u32, h_px: u32, dpi: f32) -> Result<(), String> {
        unsafe {
            dc::set_target(&self.dc, null_mut());
            self.target = Com::null(); // ResizeBuffers fails while anything refers to the old buffers
            hr(dxgi::resize_buffers(&self.swap, w_px.max(1), h_px.max(1), SWAP_FLAGS), "ResizeBuffers")?;
            self.bind(w_px, h_px, dpi)
        }
    }
    pub fn begin(&mut self, clear: u32) {
        if self.texts.len() > 1024 {
            self.texts.clear();
        }
        unsafe {
            dc::begin_draw(&self.dc);
            dc::set_transform(&self.dc, &IDENTITY);
            dc::clear(&self.dc, &color_f(clear));
        }
    }
    /// Finishes the frame and shows it. An error means the graphics device is gone: build a new Gfx.
    pub fn end(&mut self) -> Result<(), String> {
        self.end_unseen()?;
        if self.swap.is_null() { Ok(()) } else { hr(unsafe { dxgi::present(&self.swap, 1, 0) }, "Present") }
    }
    /// Finishes the frame without showing it (minimised window).
    pub fn end_unseen(&mut self) -> Result<(), String> {
        hr(unsafe { dc::end_draw(&self.dc) }, "EndDraw")
    }
    /// The offscreen picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        unsafe {
            let copy = self.bitmap(2 | 4)?;
            hr(d2d::bitmap_copy_from_bitmap(&copy, &self.target), "CopyFromBitmap")?;
            let m = d2d::bitmap_map(&copy)?;
            let (w, h) = ((self.w * self.scale).round() as usize, (self.h * self.scale).round() as usize);
            let file = png::encode(w, h, std::slice::from_raw_parts(m.bits, m.pitch as usize * h), m.pitch as usize);
            d2d::bitmap_unmap(&copy);
            Ok(file)
        }
    }

    // ------------------------------------------------------------ shapes

    /// Nearest whole physical pixel. For edges that stand still; never for things that glide.
    pub fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }
    pub fn snap_rect(&self, r: RectF) -> RectF {
        RectF { l: self.snap(r.l), t: self.snap(r.t), r: self.snap(r.r), b: self.snap(r.b) }
    }
    fn ink(&self, c: u32) -> &Com {
        unsafe { d2d::brush_set_color(&self.brush, &color_f(c)) };
        &self.brush
    }
    pub fn rect(&self, r: RectF, c: u32) {
        unsafe { dc::fill_rectangle(&self.dc, &r, self.ink(c)) }
    }
    /// Filled rectangle with rounded corners.
    pub fn rrect(&self, r: RectF, radius: f32, c: u32) {
        unsafe { dc::fill_rounded_rectangle(&self.dc, &RoundedRect { rect: r, rx: radius, ry: radius }, self.ink(c)) }
    }
    /// Outline of width `w` that lies inside `r`.
    pub fn stroke(&self, r: RectF, radius: f32, w: f32, c: u32) {
        let rad = (radius - w / 2.0).max(0.0);
        unsafe { dc::draw_rounded_rectangle(&self.dc, &RoundedRect { rect: r.inset(w / 2.0), rx: rad, ry: rad }, self.ink(c), w) }
    }
    /// Straight line with round ends.
    pub fn line(&self, a: Pt, b: Pt, w: f32, c: u32) {
        unsafe { dc::draw_line(&self.dc, a, b, self.ink(c), w, self.round.0) }
    }
    /// One physical pixel (two at 200 %) wide, crisp.
    pub fn hline(&self, x0: f32, x1: f32, y: f32, c: u32) {
        let (y, t) = (self.snap(y), self.scale.floor().max(1.0) / self.scale);
        self.rect(RectF { l: x0, t: y, r: x1, b: y + t }, c);
    }
    pub fn vline(&self, x: f32, y0: f32, y1: f32, c: u32) {
        let (x, t) = (self.snap(x), self.scale.floor().max(1.0) / self.scale);
        self.rect(RectF { l: x, t: y0, r: x + t, b: y1 }, c);
    }
    pub fn circle(&self, center: Pt, r: f32, c: u32) {
        unsafe { dc::fill_ellipse(&self.dc, &Ellipse { center, rx: r, ry: r }, self.ink(c)) }
    }
    /// Circle outline of width `w` inside radius `r`.
    pub fn ring(&self, center: Pt, r: f32, w: f32, c: u32) {
        let r = r - w / 2.0;
        unsafe { dc::draw_ellipse(&self.dc, &Ellipse { center, rx: r, ry: r }, self.ink(c), w) }
    }
    /// Soft dark edge around something that floats above the rest.
    pub fn shadow(&self, r: RectF, radius: f32, blur: f32) {
        let n = 10;
        for i in 0..n {
            let d = blur * (1.0 - i as f32 / n as f32);
            self.rrect(RectF { l: r.l - d, t: r.t - d + blur * 0.3, r: r.r + d, b: r.b + d + blur * 0.3 }, radius + d, 0x0E000000);
        }
    }
    /// Filled polygon.
    pub fn poly(&self, p: &[Pt], c: u32) {
        self.fill(&self.figure(p[0], |sink| unsafe { d2d::sink_add_lines(sink, &p[1..]) }), c);
    }
    /// A shape to keep and `fill` or `outline` every frame. Belongs to this Gfx.
    pub fn path(&self, start: Pt, curves: &[[(f32, f32); 3]]) -> Com {
        let b: Vec<Bezier> = curves.iter().map(|c| Bezier { c1: pt(c[0].0, c[0].1), c2: pt(c[1].0, c[1].1), end: pt(c[2].0, c[2].1) }).collect();
        self.figure(start, |sink| unsafe { d2d::sink_add_beziers(sink, &b) })
    }
    /// Closed shape through `p` with no corners (centripetal Catmull-Rom).
    pub fn smooth(&self, p: &[Pt]) -> Com {
        let n = p.len();
        let root = |a: Pt, b: Pt| ((a.x - b.x).hypot(a.y - b.y)).sqrt().max(1e-3);
        let curves: Vec<_> = (0..n)
            .map(|i| {
                let (p0, p1, p2, p3) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n], p[(i + 2) % n]);
                let (a, b, c) = (root(p0, p1), root(p1, p2), root(p2, p3));
                let mid = |before: f32, at: f32, after: f32, d: f32| (d * d * after - b * b * before + (2.0 * d * d + 3.0 * d * b + b * b) * at) / (3.0 * d * (d + b));
                [(mid(p0.x, p1.x, p2.x, a), mid(p0.y, p1.y, p2.y, a)), (mid(p3.x, p2.x, p1.x, c), mid(p3.y, p2.y, p1.y, c)), (p2.x, p2.y)]
            })
            .collect();
        self.path(p[0], &curves)
    }
    fn figure(&self, start: Pt, add: impl FnOnce(&Com)) -> Com {
        unsafe {
            let shape = d2d::create_path_geometry(&self.factory).expect("CreatePathGeometry");
            let sink = d2d::path_open(&shape).expect("Open");
            d2d::sink_set_fill_mode(&sink, 1);
            d2d::sink_begin_figure(&sink, start, 0);
            add(&sink);
            d2d::sink_end_figure(&sink, 1);
            d2d::sink_close(&sink);
            shape
        }
    }
    pub fn fill(&self, shape: &Com, c: u32) {
        unsafe { dc::fill_geometry(&self.dc, shape, self.ink(c)) }
    }
    pub fn outline(&self, shape: &Com, w: f32, c: u32) {
        unsafe { dc::draw_geometry(&self.dc, shape, self.ink(c), w, null_mut()) }
    }
    pub fn clip(&self, r: RectF) {
        unsafe { dc::push_clip(&self.dc, &r) }
    }
    pub fn unclip(&self) {
        unsafe { dc::pop_clip(&self.dc) }
    }

    // ------------------------------------------------------------ text (Bahnschrift 400 and 600)

    /// One line, its capitals centred vertically in `r`. Text wider than `r` ends in "...".
    pub fn text(&mut self, s: &str, size: f32, bold: bool, align: Align, r: RectF, c: u32) {
        let w = self.text_w(s, size, bold);
        let (x, limit) = match align {
            _ if w > r.w() + 0.5 => (r.l, r.w()),
            Align::Left => (r.l, 0.0),
            Align::Center => ((r.l + r.r - w) / 2.0, 0.0),
            Align::Right => (r.r - w, 0.0),
        };
        let y = (r.t + r.b) / 2.0 + (self.cap / 2.0 - self.ascent) * size;
        self.draw(s, size, bold, limit, false, pt(x, y), c);
    }
    /// `text` with its first baseline at `y`, starting (Left), centred or ending at `x`. For text over a picture.
    #[allow(clippy::too_many_arguments)]
    pub fn label(&mut self, s: &str, size: f32, bold: bool, align: Align, x: f32, y: f32, c: u32) {
        let w = self.text_w(s, size, bold);
        let x = x - match align { Align::Left => 0.0, Align::Center => w / 2.0, Align::Right => w };
        self.draw(s, size, bold, 0.0, false, pt(x, y - self.ascent * size), c);
    }
    /// Wrapped text from the top left corner; returns its height.
    pub fn paragraph(&mut self, s: &str, size: f32, x: f32, y: f32, width: f32, c: u32) -> f32 {
        self.draw(s, size, false, width, true, pt(x, y), c)
    }
    /// The height `paragraph` would take.
    pub fn paragraph_h(&mut self, s: &str, size: f32, width: f32) -> f32 {
        self.layout(s, size, false, width, true).h
    }
    pub fn text_w(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        self.layout(s, size, bold, 0.0, false).w
    }
    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, s: &str, size: f32, bold: bool, width: f32, wrap: bool, at: Pt, c: u32) -> f32 {
        self.ink(c);
        let at = if self.snap_text { pt(self.snap(at.x), at.y) } else { at };
        let (dc, brush, options) = (self.dc.0, self.brush.0, !self.snap_text as u32);
        let t = self.layout(s, size, bold, width, wrap);
        unsafe { vcall!(dc, 28, fn(Pt, Raw, Raw, u32), at, t.layout.0, brush, options) };
        t.h
    }
    /// `width` 0: as wide as it wants to be.
    fn layout(&mut self, s: &str, size: f32, bold: bool, width: f32, wrap: bool) -> &Text {
        let mut h = DefaultHasher::new();
        (s, size.to_bits(), bold, width.to_bits(), wrap).hash(&mut h);
        let Gfx { texts, formats, dwrite, .. } = self;
        texts.entry(h.finish()).or_insert_with(|| unsafe {
            let format = formats.entry((size.to_bits(), bold, wrap)).or_insert_with(|| {
                let f = dw::create_text_format(dwrite, "Bahnschrift", if bold { 600 } else { 400 }, size).expect("CreateTextFormat");
                dw::format_set_word_wrapping(&f, !wrap as u32);
                if !wrap {
                    let _ = dw::format_set_ellipsis(dwrite, &f);
                }
                f
            });
            let utf16: Vec<u16> = s.encode_utf16().collect();
            let layout = dw::create_text_layout(dwrite, &utf16, format, if width > 0.0 { width } else { 1e5 }, 1e5).expect("CreateTextLayout");
            let m = dw::layout_metrics(&layout);
            Text { layout, w: m.width_trailing, h: m.height }
        })
    }

    // ------------------------------------------------------------ music

    /// The ten staff lines of `sys` from x0 to x1 (staff spaces): at least one pixel thick, all equal.
    pub fn staff(&self, sys: &System, origin: Pt, s: f32, (x0, x1): (f32, f32)) {
        let px = (0.1 * s * self.scale).round().max(1.0);
        for y in (0..5).map(|i| i as f32).flat_map(|i| [i, sys.bass_y + i]) {
            let y = self.snap(origin.y + y * s) - (px / 2.0).floor() / self.scale;
            self.rect(RectF { l: origin.x + x0 * s, t: y, r: origin.x + x1 * s, b: y + px / self.scale }, STAFF);
        }
    }
    /// Draws one line of music. `origin`: left end of the treble staff's top line; `s`: DIPs between two staff lines;
    /// `view`: the visible part in staff spaces; brace, clefs and key signature belong to a view that starts at 0. `color(note, x)`: symbols without a note get `NO_NOTE`; x allows dimming a passage.
    /// `body` false draws only brace, clefs and key signature (the part that stays put while a strip slides under it).
    /// `moved`: glyphs drawn in place of some of `sys.glyphs`, as (index, glyph) sorted by index.
    #[allow(clippy::too_many_arguments)]
    pub fn system(&mut self, sys: &System, origin: Pt, s: f32, view: (f32, f32), body: bool, moved: &[(usize, Glyph)], color: &dyn Fn(NoteId, f32) -> u32) {
        let base = [s, 0.0, 0.0, s, origin.x, origin.y];
        let (a, b) = (view.0.max(0.0), view.1.min(sys.width));
        let part = |x: f32| color(NO_NOTE, x);
        self.staff(sys, origin, s, (a, if body { b } else { sys.prefix_w }));
        if a == 0.0 {
            let (y0, y1) = (self.snap(origin.y), self.snap(origin.y + (sys.bass_y + 4.0) * s));
            self.rect(RectF { l: origin.x - 0.1 * s, t: y0, r: origin.x + 0.08 * s, b: y1 + 1.0 / self.scale }, part(0.0));
            self.place([s, 0.0, 0.0, y1 - y0, origin.x - 0.25 * s, y0]);
            self.fill(&self.brace, part(0.0));
        }
        self.place(base);
        let mut runs = std::mem::take(&mut self.runs);
        let mut used = 0;
        let first = sys.glyphs.partition_point(|g| g.x < a - 4.0);
        let glyphs = if body { &sys.glyphs[first..] } else { &[] };
        let prefix = if a == 0.0 { &sys.prefix[..] } else { &[] };
        let glyphs = glyphs.iter().enumerate().take_while(|(_, g)| g.x < b + 1.0);
        for g in prefix.iter().chain(glyphs.map(|(k, g)| moved.binary_search_by_key(&(first + k), |m| m.0).map_or(g, |j| &moved[j].1))) {
            let i = g.sym as usize;
            let (face, id, em, dx, dy, kind) = match g.sym {
                Sym::Digit => (1, self.digits[1][g.arg as usize], g.size, 0.0, 0.0, 0),
                Sym::Finger => (2, self.digits[2][g.arg as usize], g.size, 0.0, 0.0, 0),
                Sym::BarNo => (3, self.digits[3][g.arg as usize], g.size, 0.0, 0.0, 0),
                Sym::Dyn => (4, self.letters[g.arg as usize % 3], g.size, 0.0, 0.0, 0),
                Sym::Word => (5, self.words[g.arg as usize % 8], g.size, 0.0, 0.0, 0),
                _ => {
                    let (_, em, dx, dy) = SYMBOLS[i];
                    (0, self.symbols[i], em * g.size, dx * g.size, dy * g.size, if i < 3 { 1 } else { g.flip as u8 * 2 })
                }
            };
            let c = color(g.note, g.x);
            let key = (face, em.to_bits(), kind, if g.sym == Sym::BarNo { c & 0xFF00_0000 | BAR_NO } else { c });
            let n = runs[..used].iter().position(|r| r.key == key).unwrap_or_else(|| {
                if used == runs.len() {
                    runs.push(Run { key, ids: vec![], offs: vec![] });
                }
                runs[used].key = key;
                runs[used].ids.clear();
                runs[used].offs.clear();
                used += 1;
                used - 1
            });
            runs[n].ids.push(id);
            runs[n].offs.push(match kind {
                1 => GlyphOffset { advance: (g.x + dx) / HEAD_SX, ascender: -(g.y + dy) },
                2 => GlyphOffset { advance: g.x + dx, ascender: g.y - dy },
                _ => GlyphOffset { advance: g.x + dx, ascender: -(g.y + dy) },
            });
        }
        for r in &runs[..used] {
            let (face, em, kind, c) = r.key;
            self.place(match kind { 1 => [s * HEAD_SX, 0.0, 0.0, s, origin.x, origin.y], 2 => [s, 0.0, 0.0, -s, origin.x, origin.y], _ => base });
            self.zeros.resize(self.zeros.len().max(r.ids.len()), 0.0);
            let run = GlyphRun { face: self.faces[face].0, em: f32::from_bits(em), count: r.ids.len() as u32, indices: r.ids.as_ptr(), advances: self.zeros.as_ptr(), offsets: r.offs.as_ptr(), sideways: 0, bidi: 0 };
            unsafe { dc::draw_glyph_run(&self.dc, pt(0.0, 0.0), &run, self.ink(c)) };
        }
        self.runs = runs;
        if body {
            self.place(base);
            let left = a - sys.span;
            for l in sys.lines[sys.lines.partition_point(|l| l.x0 < left)..].iter().take_while(|l| l.x0 < b + 0.5).filter(|l| l.x1 >= a) {
                unsafe { dc::draw_line(&self.dc, pt(l.x0, l.y0), pt(l.x1, l.y1), self.ink(color(l.note, l.x0)), l.w, null_mut()) };
            }
            for k in sys.blocks[sys.blocks.partition_point(|k| k.x < a - 4.0)..].iter().take_while(|k| k.x < b) {
                self.rect(rect(k.x, k.y, k.w, k.h), part(k.x));
            }
            for m in sys.beams[sys.beams.partition_point(|m| m.x0 < left)..].iter().take_while(|m| m.x0 < b) {
                let k = (m.y1 - m.y0) / (m.x1 - m.x0);
                // the colour its stems share (all of them missed: red), else ink
                let mut colours = sys.stems(m).map(|l| color(l.note, l.x0));
                let first = colours.next();
                let c = first.filter(|&c| colours.all(|d| d == c)).unwrap_or_else(|| part(m.x0));
                self.place([s, k * s, 0.0, s, origin.x, origin.y - k * m.x0 * s]); // a shear keeps the ends vertical
                self.rect(RectF { l: m.x0, t: m.y0, r: m.x1, b: m.y0 + BEAM_T }, c);
            }
            for t in sys.ties[sys.ties.partition_point(|t| t.x0 < left)..].iter().take_while(|t| t.x0 < b) {
                let h = s * (0.45 + 0.17 * (t.x1 - t.x0)).min(1.0); // short ties are flatter
                self.place([s * (t.x1 - t.x0), 0.0, 0.0, if t.up { -h } else { h }, origin.x + t.x0 * s, origin.y + t.y * s]);
                self.fill(&self.tie, part(t.x0));
            }
        }
        self.place(IDENTITY);
    }
    /// A few music signs outside a staff (the marks in the falling notes), all in colour `c`: each glyph at
    /// `origin` + (x, y) × `s`. Dynamics, words and the symbols that are not noteheads.
    pub fn signs(&mut self, glyphs: &[Glyph], origin: Pt, s: f32, c: u32) {
        self.place([s, 0.0, 0.0, s, origin.x, origin.y]);
        for g in glyphs {
            let i = g.sym as usize;
            let (face, id, em, dx, dy) = match g.sym {
                Sym::Dyn => (4, self.letters[g.arg as usize % 3], g.size, 0.0, 0.0),
                Sym::Word => (5, self.words[g.arg as usize % 8], g.size, 0.0, 0.0),
                Sym::HeadBlack | Sym::HeadVoid | Sym::HeadWhole | Sym::Digit | Sym::Finger | Sym::BarNo => continue,
                _ => {
                    let (_, em, dx, dy) = SYMBOLS[i];
                    (0, self.symbols[i], em * g.size, dx * g.size, dy * g.size)
                }
            };
            let (zero, off) = (0.0f32, GlyphOffset { advance: g.x + dx, ascender: -(g.y + dy) });
            let run = GlyphRun { face: self.faces[face].0, em, count: 1, indices: &id, advances: &zero, offsets: &off, sideways: 0, bidi: 0 };
            unsafe { dc::draw_glyph_run(&self.dc, pt(0.0, 0.0), &run, self.ink(c)) };
        }
        self.place(IDENTITY);
    }
    fn place(&self, m: Mat) {
        unsafe { dc::set_transform(&self.dc, &m) }
    }
}
impl Drop for Gfx {
    fn drop(&mut self) {
        if self.frame_handle != 0 {
            unsafe { CloseHandle(self.frame_handle) };
        }
    }
}

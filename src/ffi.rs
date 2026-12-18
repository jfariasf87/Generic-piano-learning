//! Hand-written Win32 / COM bindings: only what the app uses.
//! Vtable slot numbers count from 0 = QueryInterface and include every inherited method.
//! They were taken from the vtable structs in windows-0.62.2 (generated from the SDK metadata, so
//! overloads are already in real vtable order) and proven by running the spike.
#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals, dead_code, clippy::too_many_arguments, clippy::missing_safety_doc)]
use core::ffi::c_void;
use core::ptr::{null, null_mut};

pub type HRESULT = i32;
pub type BOOL = i32;
pub type HANDLE = isize;
pub type HWND = isize;
pub type Raw = *mut c_void;

// ---------------------------------------------------------------- COM plumbing

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GUID(pub u32, pub u16, pub u16, pub [u8; 8]);

pub const fn guid(v: u128) -> GUID {
    GUID((v >> 96) as u32, (v >> 80) as u16, (v >> 64) as u16, (v as u64).to_be_bytes())
}

/// Calls method number `$slot` of the COM object `$this` (a `*mut c_void`).
/// `vcall!(p, 17, fn(*const RectF, Raw), &r, brush.0)`; add `-> T` for a return value.
#[macro_export]
macro_rules! vcall {
    ($this:expr, $slot:literal, fn($($ty:ty),*) $(-> $ret:ty)? $(, $arg:expr)* $(,)?) => {{
        let this: *mut core::ffi::c_void = $this;
        let vt = *(this as *const *const usize);
        let f: unsafe extern "system" fn(*mut core::ffi::c_void $(, $ty)*) $(-> $ret)? = core::mem::transmute(*vt.add($slot));
        f(this $(, $arg)*)
    }};
}

/// Owning COM pointer: Release on drop, AddRef on clone. May be null.
#[repr(transparent)]
pub struct Com(pub Raw);

impl Com {
    pub const fn null() -> Com {
        Com(null_mut())
    }
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }
    /// For `*mut *mut c_void` out parameters. Releases what was held.
    pub fn out(&mut self) -> *mut Raw {
        *self = Com::null();
        &mut self.0
    }
    pub unsafe fn cast(&self, iid: &GUID) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(self.0, 0, fn(*const GUID, *mut Raw) -> HRESULT, iid, o.out()), "QueryInterface")?;
        Ok(o)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { vcall!(self.0, 2, fn() -> u32) };
        }
    }
}
impl Clone for Com {
    fn clone(&self) -> Com {
        if !self.0.is_null() {
            unsafe { vcall!(self.0, 1, fn() -> u32) };
        }
        Com(self.0)
    }
}

pub fn hr(code: HRESULT, what: &str) -> Result<(), String> {
    if code >= 0 { Ok(()) } else { Err(format!("{what} failed: {:#010x}", code as u32)) }
}

/// UTF-16, zero terminated.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// ---------------------------------------------------------------- IIDs

pub const IID_IDXGIDevice1: GUID = guid(0x77db970f_6276_48ba_ba28_070143b4392c);
pub const IID_IDXGIFactory2: GUID = guid(0x50c83a1c_e072_4c48_87b0_3630fa36a6d0);
pub const IID_IDXGISwapChain2: GUID = guid(0xa8be2ac4_199f_4946_b331_79599fb98de7);
pub const IID_IDXGISurface: GUID = guid(0xcafcb56c_6ac3_4889_bf47_9e23bbd260ec);
pub const IID_ID2D1Factory1: GUID = guid(0xbb12d362_daee_4b9a_aa1d_14ba401cfa1f);
pub const IID_IDWriteFactory: GUID = guid(0xb859ee5a_d838_4b5b_a2e8_1adc7d93db48);

// ---------------------------------------------------------------- structs (all #[repr(C)], sizes asserted in the spike)

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct RectF {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct ColorF {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RoundedRect {
    pub rect: RectF,
    pub rx: f32,
    pub ry: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Ellipse {
    pub center: Pt,
    pub rx: f32,
    pub ry: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bezier {
    pub c1: Pt,
    pub c2: Pt,
    pub end: Pt,
}
/// D2D1_MATRIX_3X2_F, row vectors: x' = x*m[0] + y*m[2] + m[4]; y' = x*m[1] + y*m[3] + m[5].
pub type Mat = [f32; 6];
pub const IDENTITY: Mat = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SizeU {
    pub w: u32,
    pub h: u32,
}
#[repr(C)]
pub struct BitmapProps1 {
    pub format: u32,     // DXGI_FORMAT_B8G8R8A8_UNORM = 87
    pub alpha: u32,      // D2D1_ALPHA_MODE: 1 premultiplied, 3 ignore
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub options: u32,    // D2D1_BITMAP_OPTIONS: 1 TARGET, 2 CANNOT_DRAW, 4 CPU_READ
    pub color_context: Raw,
}
#[repr(C)]
pub struct MappedRect {
    pub pitch: u32,
    pub bits: *mut u8,
}
#[repr(C)]
pub struct StrokeProps {
    pub start_cap: u32, // 0 flat, 1 square, 2 round
    pub end_cap: u32,
    pub dash_cap: u32,
    pub line_join: u32, // 0 miter, 1 bevel, 2 round
    pub miter_limit: f32,
    pub dash_style: u32,
    pub dash_offset: f32,
}
#[repr(C)]
#[derive(Default)]
pub struct SwapChainDesc1 {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub stereo: BOOL,
    pub sample_count: u32,
    pub sample_quality: u32,
    pub buffer_usage: u32,
    pub buffer_count: u32,
    pub scaling: u32,
    pub swap_effect: u32,
    pub alpha_mode: u32,
    pub flags: u32,
}
#[repr(C)]
pub struct GlyphRun {
    pub face: Raw,
    pub em: f32,
    pub count: u32,
    pub indices: *const u16,
    pub advances: *const f32,
    pub offsets: *const GlyphOffset,
    pub sideways: BOOL,
    pub bidi: u32,
}
/// advance: to the right; ascender: UP (towards the top of the screen).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GlyphOffset {
    pub advance: f32,
    pub ascender: f32,
}
/// Design units. Ink box of the glyph relative to its origin (y up):
/// x from `left` to `advance - right`; y from `vorg - height + bottom` (bottom edge) to `vorg - top` (top edge).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct GlyphMetrics {
    pub left: i32,
    pub advance: u32,
    pub right: i32,
    pub top: i32,
    pub height: u32,
    pub bottom: i32,
    pub vorg: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct FontMetrics {
    pub units_per_em: u16,
    pub ascent: u16,
    pub descent: u16,
    pub line_gap: i16,
    pub cap_height: u16,
    pub x_height: u16,
    pub underline_pos: i16,
    pub underline_thick: u16,
    pub strike_pos: i16,
    pub strike_thick: u16,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct TextMetrics {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub width_trailing: f32,
    pub height: f32,
    pub layout_width: f32,
    pub layout_height: f32,
    pub max_bidi_depth: u32,
    pub line_count: u32,
}

pub const FMT_BGRA: u32 = 87;
pub const SWAP_FLAGS: u32 = 0x40; // DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT

// ---------------------------------------------------------------- flat functions

#[link(name = "d3d11")]
unsafe extern "system" {
    /// driver_type: 1 hardware, 5 WARP. flags: 0x20 BGRA_SUPPORT (required by Direct2D). sdk_version: 7.
    pub fn D3D11CreateDevice(adapter: Raw, driver_type: u32, software: isize, flags: u32, levels: *const u32, n_levels: u32, sdk_version: u32, device: *mut Raw, level: *mut u32, context: *mut Raw) -> HRESULT;
}
#[link(name = "d2d1")]
unsafe extern "system" {
    /// factory_type: 0 single threaded. options: null.
    pub fn D2D1CreateFactory(factory_type: u32, iid: *const GUID, options: *const u32, factory: *mut Raw) -> HRESULT;
}
#[link(name = "dwrite")]
unsafe extern "system" {
    /// factory_type: 0 shared.
    pub fn DWriteCreateFactory(factory_type: u32, iid: *const GUID, factory: *mut Raw) -> HRESULT;
}

// ---------------------------------------------------------------- methods, grouped by interface
// Every function takes the interface pointer first. Names follow the COM method.

/// IUnknown-derived DXGI objects
pub mod dxgi {
    use super::*;
    /// IDXGIDevice::GetAdapter (7)
    pub unsafe fn device_get_adapter(dev: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(dev.0, 7, fn(*mut Raw) -> HRESULT, o.out()), "GetAdapter")?;
        Ok(o)
    }
    /// IDXGIDevice1::SetMaximumFrameLatency (12)
    pub unsafe fn device_set_max_latency(dev: &Com, n: u32) -> HRESULT {
        vcall!(dev.0, 12, fn(u32) -> HRESULT, n)
    }
    /// IDXGIObject::GetParent (6): adapter -> IDXGIFactory2
    pub unsafe fn get_parent(obj: &Com, iid: &GUID) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(obj.0, 6, fn(*const GUID, *mut Raw) -> HRESULT, iid, o.out()), "GetParent")?;
        Ok(o)
    }
    /// IDXGIFactory::MakeWindowAssociation (8). flags 1|2 = no window changes, no Alt+Enter.
    pub unsafe fn factory_make_window_association(f: &Com, hwnd: HWND, flags: u32) -> HRESULT {
        vcall!(f.0, 8, fn(HWND, u32) -> HRESULT, hwnd, flags)
    }
    /// IDXGIFactory2::CreateSwapChainForHwnd (15). `device` is the ID3D11Device.
    pub unsafe fn factory_create_swap_chain_for_hwnd(f: &Com, device: &Com, hwnd: HWND, desc: &SwapChainDesc1) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 15, fn(Raw, HWND, *const SwapChainDesc1, *const c_void, Raw, *mut Raw) -> HRESULT, device.0, hwnd, desc, null(), null_mut(), o.out()), "CreateSwapChainForHwnd")?;
        Ok(o)
    }
    /// IDXGISwapChain::Present (8)
    pub unsafe fn present(sc: &Com, sync: u32, flags: u32) -> HRESULT {
        vcall!(sc.0, 8, fn(u32, u32) -> HRESULT, sync, flags)
    }
    /// IDXGISwapChain::GetBuffer (9)
    pub unsafe fn get_buffer(sc: &Com, index: u32, iid: &GUID) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(sc.0, 9, fn(u32, *const GUID, *mut Raw) -> HRESULT, index, iid, o.out()), "GetBuffer")?;
        Ok(o)
    }
    /// IDXGISwapChain::ResizeBuffers (13). Pass count 0 and format 0 to keep them; flags must repeat SWAP_FLAGS.
    pub unsafe fn resize_buffers(sc: &Com, w: u32, h: u32, flags: u32) -> HRESULT {
        vcall!(sc.0, 13, fn(u32, u32, u32, u32, u32) -> HRESULT, 0, w, h, 0, flags)
    }
    /// IDXGISwapChain2::SetMaximumFrameLatency (31)
    pub unsafe fn set_max_latency(sc2: &Com, n: u32) -> HRESULT {
        vcall!(sc2.0, 31, fn(u32) -> HRESULT, n)
    }
    /// IDXGISwapChain2::GetFrameLatencyWaitableObject (33). Close the handle with CloseHandle.
    pub unsafe fn waitable(sc2: &Com) -> HANDLE {
        vcall!(sc2.0, 33, fn() -> HANDLE)
    }
}

/// ID2D1Factory1 and the geometry objects
pub mod d2d {
    use super::*;
    /// ID2D1Factory::CreateStrokeStyle (11), no dashes
    pub unsafe fn create_stroke_style(f: &Com, p: &StrokeProps) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 11, fn(*const StrokeProps, *const f32, u32, *mut Raw) -> HRESULT, p, null(), 0, o.out()), "CreateStrokeStyle")?;
        Ok(o)
    }
    /// ID2D1Factory::CreatePathGeometry (10)
    pub unsafe fn create_path_geometry(f: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 10, fn(*mut Raw) -> HRESULT, o.out()), "CreatePathGeometry")?;
        Ok(o)
    }
    /// ID2D1Factory1::CreateDevice (17). `dxgi_device` is the IDXGIDevice of the D3D11 device.
    pub unsafe fn create_device(f: &Com, dxgi_device: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 17, fn(Raw, *mut Raw) -> HRESULT, dxgi_device.0, o.out()), "ID2D1Factory1::CreateDevice")?;
        Ok(o)
    }
    /// ID2D1Device::CreateDeviceContext (4), options 0
    pub unsafe fn create_device_context(dev: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(dev.0, 4, fn(u32, *mut Raw) -> HRESULT, 0, o.out()), "CreateDeviceContext")?;
        Ok(o)
    }
    /// ID2D1Geometry::GetBounds (4)
    pub unsafe fn geometry_bounds(g: &Com) -> RectF {
        let mut r = RectF::default();
        vcall!(g.0, 4, fn(*const Mat, *mut RectF) -> HRESULT, null(), &mut r);
        r
    }
    /// ID2D1PathGeometry::Open (17) -> ID2D1GeometrySink
    pub unsafe fn path_open(g: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(g.0, 17, fn(*mut Raw) -> HRESULT, o.out()), "ID2D1PathGeometry::Open")?;
        Ok(o)
    }
    /// ID2D1SimplifiedGeometrySink::SetFillMode (3): 0 alternate, 1 winding
    pub unsafe fn sink_set_fill_mode(s: &Com, mode: u32) {
        vcall!(s.0, 3, fn(u32), mode)
    }
    /// ID2D1SimplifiedGeometrySink::BeginFigure (5): begin 0 filled, 1 hollow
    pub unsafe fn sink_begin_figure(s: &Com, p: Pt, begin: u32) {
        vcall!(s.0, 5, fn(Pt, u32), p, begin)
    }
    /// ID2D1SimplifiedGeometrySink::AddLines (6)
    pub unsafe fn sink_add_lines(s: &Com, p: &[Pt]) {
        vcall!(s.0, 6, fn(*const Pt, u32), p.as_ptr(), p.len() as u32)
    }
    /// ID2D1SimplifiedGeometrySink::AddBeziers (7)
    pub unsafe fn sink_add_beziers(s: &Com, b: &[Bezier]) {
        vcall!(s.0, 7, fn(*const Bezier, u32), b.as_ptr(), b.len() as u32)
    }
    /// ID2D1SimplifiedGeometrySink::EndFigure (8): end 0 open, 1 closed
    pub unsafe fn sink_end_figure(s: &Com, end: u32) {
        vcall!(s.0, 8, fn(u32), end)
    }
    /// ID2D1SimplifiedGeometrySink::Close (9)
    pub unsafe fn sink_close(s: &Com) -> HRESULT {
        vcall!(s.0, 9, fn() -> HRESULT)
    }
    /// ID2D1Brush::SetOpacity (4)
    pub unsafe fn brush_set_opacity(b: &Com, a: f32) {
        vcall!(b.0, 4, fn(f32), a)
    }
    /// ID2D1SolidColorBrush::SetColor (8)
    pub unsafe fn brush_set_color(b: &Com, c: &ColorF) {
        vcall!(b.0, 8, fn(*const ColorF), c)
    }
    /// ID2D1Bitmap::CopyFromBitmap (8), whole bitmap
    pub unsafe fn bitmap_copy_from_bitmap(dst: &Com, src: &Com) -> HRESULT {
        vcall!(dst.0, 8, fn(*const c_void, Raw, *const c_void) -> HRESULT, null(), src.0, null())
    }
    /// ID2D1Bitmap1::Map (14), read only
    pub unsafe fn bitmap_map(b: &Com) -> Result<MappedRect, String> {
        let mut m = MappedRect { pitch: 0, bits: null_mut() };
        hr(vcall!(b.0, 14, fn(u32, *mut MappedRect) -> HRESULT, 1, &mut m), "ID2D1Bitmap1::Map")?;
        Ok(m)
    }
    /// ID2D1Bitmap1::Unmap (15)
    pub unsafe fn bitmap_unmap(b: &Com) -> HRESULT {
        vcall!(b.0, 15, fn() -> HRESULT)
    }
}

/// ID2D1DeviceContext (ID2D1RenderTarget slots 4..=56, own slots from 57)
pub mod dc {
    use super::*;
    /// ID2D1RenderTarget::CreateSolidColorBrush (8)
    pub unsafe fn create_solid_color_brush(dc: &Com, c: &ColorF) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(dc.0, 8, fn(*const ColorF, *const c_void, *mut Raw) -> HRESULT, c, null(), o.out()), "CreateSolidColorBrush")?;
        Ok(o)
    }
    /// ID2D1RenderTarget::DrawLine (15). Points are passed BY VALUE.
    pub unsafe fn draw_line(dc: &Com, a: Pt, b: Pt, brush: &Com, width: f32, style: Raw) {
        vcall!(dc.0, 15, fn(Pt, Pt, Raw, f32, Raw), a, b, brush.0, width, style)
    }
    /// ID2D1RenderTarget::DrawRectangle (16)
    pub unsafe fn draw_rectangle(dc: &Com, r: &RectF, brush: &Com, width: f32) {
        vcall!(dc.0, 16, fn(*const RectF, Raw, f32, Raw), r, brush.0, width, null_mut())
    }
    /// ID2D1RenderTarget::FillRectangle (17)
    pub unsafe fn fill_rectangle(dc: &Com, r: &RectF, brush: &Com) {
        vcall!(dc.0, 17, fn(*const RectF, Raw), r, brush.0)
    }
    /// ID2D1RenderTarget::DrawRoundedRectangle (18)
    pub unsafe fn draw_rounded_rectangle(dc: &Com, r: &RoundedRect, brush: &Com, width: f32) {
        vcall!(dc.0, 18, fn(*const RoundedRect, Raw, f32, Raw), r, brush.0, width, null_mut())
    }
    /// ID2D1RenderTarget::FillRoundedRectangle (19)
    pub unsafe fn fill_rounded_rectangle(dc: &Com, r: &RoundedRect, brush: &Com) {
        vcall!(dc.0, 19, fn(*const RoundedRect, Raw), r, brush.0)
    }
    /// ID2D1RenderTarget::DrawEllipse (20)
    pub unsafe fn draw_ellipse(dc: &Com, e: &Ellipse, brush: &Com, width: f32) {
        vcall!(dc.0, 20, fn(*const Ellipse, Raw, f32, Raw), e, brush.0, width, null_mut())
    }
    /// ID2D1RenderTarget::FillEllipse (21)
    pub unsafe fn fill_ellipse(dc: &Com, e: &Ellipse, brush: &Com) {
        vcall!(dc.0, 21, fn(*const Ellipse, Raw), e, brush.0)
    }
    /// ID2D1RenderTarget::DrawGeometry (22)
    pub unsafe fn draw_geometry(dc: &Com, g: &Com, brush: &Com, width: f32, style: Raw) {
        vcall!(dc.0, 22, fn(Raw, Raw, f32, Raw), g.0, brush.0, width, style)
    }
    /// ID2D1RenderTarget::FillGeometry (23)
    pub unsafe fn fill_geometry(dc: &Com, g: &Com, brush: &Com) {
        vcall!(dc.0, 23, fn(Raw, Raw, Raw), g.0, brush.0, null_mut())
    }
    /// ID2D1RenderTarget::DrawText (27). `text` is UTF-16 without terminator. options 0, measuring 0.
    pub unsafe fn draw_text(dc: &Com, text: &[u16], format: &Com, r: &RectF, brush: &Com) {
        vcall!(dc.0, 27, fn(*const u16, u32, Raw, *const RectF, Raw, u32, u32), text.as_ptr(), text.len() as u32, format.0, r, brush.0, 0, 0)
    }
    /// ID2D1RenderTarget::DrawTextLayout (28). Origin BY VALUE. options: 0 baseline on whole pixels, 1 anywhere (moving text)
    pub unsafe fn draw_text_layout(dc: &Com, origin: Pt, layout: &Com, brush: &Com, options: u32) {
        vcall!(dc.0, 28, fn(Pt, Raw, Raw, u32), origin, layout.0, brush.0, options)
    }
    /// ID2D1RenderTarget::DrawGlyphRun (29). Baseline origin BY VALUE.
    pub unsafe fn draw_glyph_run(dc: &Com, origin: Pt, run: &GlyphRun, brush: &Com) {
        vcall!(dc.0, 29, fn(Pt, *const GlyphRun, Raw, u32), origin, run, brush.0, 0)
    }
    /// ID2D1RenderTarget::SetTransform (30)
    pub unsafe fn set_transform(dc: &Com, m: &Mat) {
        vcall!(dc.0, 30, fn(*const Mat), m)
    }
    /// ID2D1RenderTarget::SetAntialiasMode (32): 0 per primitive, 1 aliased
    pub unsafe fn set_antialias_mode(dc: &Com, mode: u32) {
        vcall!(dc.0, 32, fn(u32), mode)
    }
    /// ID2D1RenderTarget::SetTextAntialiasMode (34): 0 default, 1 ClearType, 2 grayscale, 3 aliased
    pub unsafe fn set_text_antialias_mode(dc: &Com, mode: u32) {
        vcall!(dc.0, 34, fn(u32), mode)
    }
    /// ID2D1RenderTarget::PushAxisAlignedClip (45)
    pub unsafe fn push_clip(dc: &Com, r: &RectF) {
        vcall!(dc.0, 45, fn(*const RectF, u32), r, 1)
    }
    /// ID2D1RenderTarget::PopAxisAlignedClip (46)
    pub unsafe fn pop_clip(dc: &Com) {
        vcall!(dc.0, 46, fn())
    }
    /// ID2D1RenderTarget::Clear (47)
    pub unsafe fn clear(dc: &Com, c: &ColorF) {
        vcall!(dc.0, 47, fn(*const ColorF), c)
    }
    /// ID2D1RenderTarget::BeginDraw (48)
    pub unsafe fn begin_draw(dc: &Com) {
        vcall!(dc.0, 48, fn())
    }
    /// ID2D1RenderTarget::EndDraw (49). D2DERR_RECREATE_TARGET = 0x8899000C means: rebuild the device.
    pub unsafe fn end_draw(dc: &Com) -> HRESULT {
        vcall!(dc.0, 49, fn(*mut u64, *mut u64) -> HRESULT, null_mut(), null_mut())
    }
    /// ID2D1RenderTarget::SetDpi (51)
    pub unsafe fn set_dpi(dc: &Com, x: f32, y: f32) {
        vcall!(dc.0, 51, fn(f32, f32), x, y)
    }
    /// ID2D1DeviceContext::CreateBitmap (57): the ID2D1Bitmap1 overload. `size` BY VALUE (8 bytes).
    pub unsafe fn create_bitmap(dc: &Com, size: SizeU, props: &BitmapProps1) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(dc.0, 57, fn(SizeU, *const c_void, u32, *const BitmapProps1, *mut Raw) -> HRESULT, size, null(), 0, props, o.out()), "CreateBitmap")?;
        Ok(o)
    }
    /// ID2D1DeviceContext::CreateBitmapFromDxgiSurface (62)
    pub unsafe fn create_bitmap_from_dxgi_surface(dc: &Com, surface: &Com, props: &BitmapProps1) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(dc.0, 62, fn(Raw, *const BitmapProps1, *mut Raw) -> HRESULT, surface.0, props, o.out()), "CreateBitmapFromDxgiSurface")?;
        Ok(o)
    }
    /// ID2D1DeviceContext::SetTarget (74). Pass null before ResizeBuffers.
    pub unsafe fn set_target(dc: &Com, bitmap: Raw) {
        vcall!(dc.0, 74, fn(Raw), bitmap)
    }
}

/// DirectWrite
pub mod dw {
    use super::*;
    /// IDWriteFactory::GetSystemFontCollection (3)
    pub unsafe fn system_fonts(f: &Com) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 3, fn(*mut Raw, BOOL) -> HRESULT, o.out(), 0), "GetSystemFontCollection")?;
        Ok(o)
    }
    /// IDWriteFactory::CreateTextFormat (15). weight 400 regular, 600 semibold, 700 bold. Size in DIPs.
    pub unsafe fn create_text_format(f: &Com, family: &str, weight: u32, size: f32) -> Result<Com, String> {
        let mut o = Com::null();
        let (fam, loc) = (wide(family), wide("en-us"));
        hr(vcall!(f.0, 15, fn(*const u16, Raw, u32, u32, u32, f32, *const u16, *mut Raw) -> HRESULT, fam.as_ptr(), null_mut(), weight, 0, 5, size, loc.as_ptr(), o.out()), "CreateTextFormat")?;
        Ok(o)
    }
    /// IDWriteFactory::CreateTextLayout (18)
    pub unsafe fn create_text_layout(f: &Com, text: &[u16], format: &Com, max_w: f32, max_h: f32) -> Result<Com, String> {
        let mut o = Com::null();
        hr(vcall!(f.0, 18, fn(*const u16, u32, Raw, f32, f32, *mut Raw) -> HRESULT, text.as_ptr(), text.len() as u32, format.0, max_w, max_h, o.out()), "CreateTextLayout")?;
        Ok(o)
    }
    /// IDWriteTextFormat::SetTextAlignment (3): 0 leading, 1 trailing, 2 center
    pub unsafe fn format_set_text_alignment(t: &Com, a: u32) -> HRESULT {
        vcall!(t.0, 3, fn(u32) -> HRESULT, a)
    }
    /// IDWriteTextFormat::SetParagraphAlignment (4): 0 near (top), 1 far, 2 center
    pub unsafe fn format_set_paragraph_alignment(t: &Com, a: u32) -> HRESULT {
        vcall!(t.0, 4, fn(u32) -> HRESULT, a)
    }
    /// IDWriteTextFormat::SetWordWrapping (5): 0 wrap, 1 no wrap
    pub unsafe fn format_set_word_wrapping(t: &Com, w: u32) -> HRESULT {
        vcall!(t.0, 5, fn(u32) -> HRESULT, w)
    }
    /// IDWriteTextFormat::SetTrimming (9) with the sign of IDWriteFactory::CreateEllipsisTrimmingSign (20): cut off long text with "..."
    pub unsafe fn format_set_ellipsis(f: &Com, t: &Com) -> Result<(), String> {
        let (mut sign, by_character) = (Com::null(), [1u32, 0, 0]);
        hr(vcall!(f.0, 20, fn(Raw, *mut Raw) -> HRESULT, t.0, sign.out()), "CreateEllipsisTrimmingSign")?;
        hr(vcall!(t.0, 9, fn(*const u32, Raw) -> HRESULT, by_character.as_ptr(), sign.0), "SetTrimming")
    }
    /// IDWriteTextLayout::GetMetrics (60)
    pub unsafe fn layout_metrics(l: &Com) -> TextMetrics {
        let mut m = TextMetrics::default();
        vcall!(l.0, 60, fn(*mut TextMetrics) -> HRESULT, &mut m);
        m
    }
    /// IDWriteFontCollection::FindFamilyName (5) + GetFontFamily (4) + IDWriteFontFamily::GetFirstMatchingFont (7)
    /// + IDWriteFont::CreateFontFace (13)
    pub unsafe fn font_face(fonts: &Com, family: &str, weight: u32, italic: bool) -> Result<Com, String> {
        let (name, mut index, mut exists) = (wide(family), 0u32, 0);
        hr(vcall!(fonts.0, 5, fn(*const u16, *mut u32, *mut BOOL) -> HRESULT, name.as_ptr(), &mut index, &mut exists), "FindFamilyName")?;
        if exists == 0 {
            return Err(format!("font {family} is not installed"));
        }
        let (mut fam, mut font, mut face) = (Com::null(), Com::null(), Com::null());
        hr(vcall!(fonts.0, 4, fn(u32, *mut Raw) -> HRESULT, index, fam.out()), "GetFontFamily")?;
        hr(vcall!(fam.0, 7, fn(u32, u32, u32, *mut Raw) -> HRESULT, weight, 5, if italic { 2 } else { 0 }, font.out()), "GetFirstMatchingFont")?;
        hr(vcall!(font.0, 13, fn(*mut Raw) -> HRESULT, face.out()), "CreateFontFace")?;
        Ok(face)
    }
    /// IDWriteFontFace::GetMetrics (8)
    pub unsafe fn face_metrics(face: &Com) -> FontMetrics {
        let mut m = FontMetrics::default();
        vcall!(face.0, 8, fn(*mut FontMetrics), &mut m);
        m
    }
    /// IDWriteFontFace::GetDesignGlyphMetrics (10)
    pub unsafe fn face_glyph_metrics(face: &Com, glyphs: &[u16], out: &mut [GlyphMetrics]) -> HRESULT {
        vcall!(face.0, 10, fn(*const u16, u32, *mut GlyphMetrics, BOOL) -> HRESULT, glyphs.as_ptr(), glyphs.len() as u32, out.as_mut_ptr(), 0)
    }
    /// IDWriteFontFace::GetGlyphIndices (11). Takes full code points (no surrogates). 0 = not in the font.
    pub unsafe fn face_glyph_indices(face: &Com, chars: &[u32], out: &mut [u16]) -> HRESULT {
        vcall!(face.0, 11, fn(*const u32, u32, *mut u16) -> HRESULT, chars.as_ptr(), chars.len() as u32, out.as_mut_ptr())
    }
    /// IDWriteFontFace::GetGlyphRunOutline (14) into an ID2D1GeometrySink. Origin (0,0) is the baseline start, y down.
    pub unsafe fn face_outline(face: &Com, em: f32, glyphs: &[u16], sink: &Com) -> HRESULT {
        vcall!(face.0, 14, fn(f32, *const u16, *const f32, *const GlyphOffset, u32, BOOL, BOOL, Raw) -> HRESULT, em, glyphs.as_ptr(), null(), null(), glyphs.len() as u32, 0, 0, sink.0)
    }
}

// ---------------------------------------------------------------- windowing

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}
#[repr(C)]
#[derive(Default)]
pub struct MSG {
    pub hwnd: HWND,
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub time: u32,
    pub pt: POINT,
}
pub type WndProc = unsafe extern "system" fn(HWND, u32, usize, isize) -> isize;
#[repr(C)]
pub struct WNDCLASSEXW {
    pub size: u32,
    pub style: u32,
    pub wnd_proc: WndProc,
    pub cls_extra: i32,
    pub wnd_extra: i32,
    pub instance: isize,
    pub icon: isize,
    pub cursor: isize,
    pub background: isize,
    pub menu_name: *const u16,
    pub class_name: *const u16,
    pub icon_sm: isize,
}
/// lParam of WM_GETMINMAXINFO
#[repr(C)]
pub struct MINMAXINFO {
    pub reserved: POINT,
    pub max_size: POINT,
    pub max_position: POINT,
    pub min_track: POINT,
    pub max_track: POINT,
}
#[repr(C)]
#[derive(Default)]
pub struct WINDOWPLACEMENT {
    pub length: u32,
    pub flags: u32,
    pub show_cmd: u32,
    pub min_pos: POINT,
    pub max_pos: POINT,
    pub normal: RECT,
}
#[repr(C)]
#[derive(Default)]
pub struct MONITORINFO {
    pub size: u32,
    pub monitor: RECT,
    pub work: RECT,
    pub flags: u32,
}
#[repr(C)]
pub struct TRACKMOUSEEVENT {
    pub size: u32,
    pub flags: u32, // TME_LEAVE = 2
    pub hwnd: HWND,
    pub hover_ms: u32,
}
/// For GetOpenFileNameW. Zero it, set `size`, `owner`, `filter`, `file`, `max_file`, `flags`.
#[repr(C)]
pub struct OPENFILENAMEW {
    pub size: u32,
    pub owner: HWND,
    pub instance: isize,
    pub filter: *const u16, // "MIDI files\0*.mid;*.midi\0\0"
    pub custom_filter: *mut u16,
    pub max_custom_filter: u32,
    pub filter_index: u32,
    pub file: *mut u16, // in/out buffer, first u16 must be 0
    pub max_file: u32,
    pub file_title: *mut u16,
    pub max_file_title: u32,
    pub initial_dir: *const u16,
    pub title: *const u16,
    pub flags: u32, // OFN_FILEMUSTEXIST 0x1000 | OFN_PATHMUSTEXIST 0x800 | OFN_EXPLORER 0x80000 | OFN_NOCHANGEDIR 0x8
    pub file_offset: u16,
    pub file_extension: u16,
    pub def_ext: *const u16,
    pub cust_data: isize,
    pub hook: isize,
    pub template_name: *const u16,
    pub reserved1: *mut c_void,
    pub reserved2: u32,
    pub flags_ex: u32,
}

pub const WM_DESTROY: u32 = 0x0002;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_PAINT: u32 = 0x000F;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_ERASEBKGND: u32 = 0x0014;
pub const WM_GETMINMAXINFO: u32 = 0x0024;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_SETICON: u32 = 0x0080;
pub const WM_SETCURSOR: u32 = 0x0020;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203; // only for classes with CS_DBLCLKS (8); replaces the second WM_LBUTTONDOWN
pub const WM_CAPTURECHANGED: u32 = 0x0215;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_TIMER: u32 = 0x0113;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_ENTERSIZEMOVE: u32 = 0x0231;
pub const WM_EXITSIZEMOVE: u32 = 0x0232;
pub const WM_DROPFILES: u32 = 0x0233;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_DPICHANGED: u32 = 0x02E0;
pub const WM_APP: u32 = 0x8000;
pub const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
pub const WS_POPUP: u32 = 0x8000_0000;
pub const WS_VISIBLE: u32 = 0x1000_0000;
pub const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
pub const CW_USEDEFAULT: i32 = i32::MIN;
pub const QS_ALLINPUT: u32 = 0x04FF;
pub const IDC_ARROW: *const u16 = 32512 as *const u16;
pub const IDC_SIZEWE: *const u16 = 32644 as *const u16;

#[link(name = "user32")]
unsafe extern "system" {
    /// Call first thing in main with -4 (per monitor aware v2).
    pub fn SetProcessDpiAwarenessContext(value: isize) -> BOOL;
    pub fn RegisterClassExW(c: *const WNDCLASSEXW) -> u16;
    pub fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: isize, instance: isize, param: *mut c_void) -> HWND;
    pub fn DefWindowProcW(h: HWND, m: u32, w: usize, l: isize) -> isize;
    pub fn DestroyWindow(h: HWND) -> BOOL;
    /// flags 0x10: error icon, OK button. Plays the system error sound.
    pub fn MessageBoxW(h: HWND, text: *const u16, title: *const u16, flags: u32) -> i32;
    /// 1 normal, 3 maximized, 4 show without activating, 5 show
    pub fn ShowWindow(h: HWND, cmd: i32) -> BOOL;
    pub fn PeekMessageW(m: *mut MSG, h: HWND, min: u32, max: u32, remove: u32) -> BOOL;
    pub fn GetMessageW(m: *mut MSG, h: HWND, min: u32, max: u32) -> BOOL;
    pub fn TranslateMessage(m: *const MSG) -> BOOL;
    pub fn DispatchMessageW(m: *const MSG) -> isize;
    pub fn PostQuitMessage(code: i32);
    /// Thread safe: other threads use it to wake the UI (WM_APP).
    pub fn PostMessageW(h: HWND, m: u32, w: usize, l: isize) -> BOOL;
    /// flags: MWMO_INPUTAVAILABLE = 4. Returns 0..n-1 for a handle, n for input, 258 for timeout.
    pub fn MsgWaitForMultipleObjectsEx(n: u32, handles: *const HANDLE, ms: u32, wake: u32, flags: u32) -> u32;
    pub fn GetClientRect(h: HWND, r: *mut RECT) -> BOOL;
    pub fn GetDpiForWindow(h: HWND) -> u32;
    pub fn LoadCursorW(instance: isize, name: *const u16) -> isize;
    pub fn SetCursor(cursor: isize) -> isize;
    /// flags: SWP_NOZORDER 4 | SWP_NOACTIVATE 0x10 | SWP_FRAMECHANGED 0x20
    pub fn SetWindowPos(h: HWND, after: HWND, x: i32, y: i32, w: i32, hgt: i32, flags: u32) -> BOOL;
    /// index: GWL_STYLE = -16, GWLP_USERDATA = -21
    pub fn GetWindowLongPtrW(h: HWND, index: i32) -> isize;
    pub fn SetWindowLongPtrW(h: HWND, index: i32, value: isize) -> isize;
    pub fn GetWindowPlacement(h: HWND, p: *mut WINDOWPLACEMENT) -> BOOL;
    pub fn SetWindowPlacement(h: HWND, p: *const WINDOWPLACEMENT) -> BOOL;
    /// flags: MONITOR_DEFAULTTONEAREST = 2
    pub fn MonitorFromWindow(h: HWND, flags: u32) -> isize;
    pub fn GetMonitorInfoW(monitor: isize, info: *mut MONITORINFO) -> BOOL;
    pub fn SetCapture(h: HWND) -> HWND;
    pub fn ReleaseCapture() -> BOOL;
    pub fn SetTimer(h: HWND, id: usize, ms: u32, f: isize) -> usize;
    pub fn KillTimer(h: HWND, id: usize) -> BOOL;
    pub fn ValidateRect(h: HWND, r: *const RECT) -> BOOL;
    /// High bit set (negative) = key is down.
    pub fn GetKeyState(vk: i32) -> i16;
    pub fn SetWindowTextW(h: HWND, text: *const u16) -> BOOL;
    pub fn SendMessageW(h: HWND, m: u32, w: usize, l: isize) -> isize;
    /// `bits`: a PNG file is accepted. version 0x00030000. Returns an HICON.
    pub fn CreateIconFromResourceEx(bits: *const u8, size: u32, icon: BOOL, version: u32, cx: i32, cy: i32, flags: u32) -> isize;
    /// Without this WM_MOUSELEAVE never comes. One shot: ask again after every leave.
    pub fn TrackMouseEvent(t: *mut TRACKMOUSEEVENT) -> BOOL;
    pub fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    pub fn DestroyIcon(icon: isize) -> BOOL;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetModuleHandleW(name: *const u16) -> isize;
    pub fn QueryPerformanceCounter(v: *mut i64) -> BOOL;
    pub fn QueryPerformanceFrequency(v: *mut i64) -> BOOL;
    pub fn WaitForSingleObject(h: HANDLE, ms: u32) -> u32;
    pub fn CloseHandle(h: HANDLE) -> BOOL;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    /// attr 20 = DWMWA_USE_IMMERSIVE_DARK_MODE (BOOL), 35 = DWMWA_CAPTION_COLOR (COLORREF 0x00BBGGRR)
    pub fn DwmSetWindowAttribute(h: HWND, attr: u32, value: *const c_void, size: u32) -> HRESULT;
}
#[link(name = "comdlg32")]
unsafe extern "system" {
    pub fn GetOpenFileNameW(o: *mut OPENFILENAMEW) -> BOOL;
}
#[link(name = "shell32")]
unsafe extern "system" {
    pub fn DragAcceptFiles(h: HWND, accept: BOOL);
    /// index 0xFFFFFFFF returns the number of files.
    pub fn DragQueryFileW(drop: isize, index: u32, buf: *mut u16, len: u32) -> u32;
    pub fn DragFinish(drop: isize);
}

//! Window, message loop, frame pacing. Messages only fill an `Input`; everything else happens in `Window::frame`.
use crate::audio::{Engine, Opts, Res};
use crate::ffi::*;
use crate::gfx::{Gfx, pt, rect};
use crate::progress::{Progress, Settings};
use crate::ui::widgets::{Input, Key};
use crate::ui::{App, GROUND, LEFT, RIGHT, TEXT, VK_F11};
use crate::{midi_in, song};
use rustysynth::SoundFont;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

const MK_CONTROL: i32 = 0x11; // VK_CONTROL
const MIN_SIZE: (f32, f32) = (960.0, 600.0);

fn seconds() -> f64 {
    let (mut c, mut f) = (0, 1);
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    c as f64 / f as f64
}

/// Turns jittery wake-up times into evenly spaced frame times.
struct FrameClock {
    time: f64,
    period: f64,
}
impl FrameClock {
    /// Returns the time of this frame and the seconds since the last one.
    fn tick(&mut self, now: f64) -> (f64, f64) {
        let before = self.time;
        let predicted = self.time + self.period;
        let error = now - predicted;
        if error.abs() > 0.5 * self.period {
            self.time = now; // missed frames, or the first one after a rest
            self.period += (0.02 * error).clamp(-0.1 * self.period, 0.0);
        } else {
            self.time = predicted + 0.1 * error;
            self.period += 0.02 * error;
        }
        (self.time, (self.time - before).clamp(0.0, 0.05))
    }
}

struct Window {
    hwnd: HWND,
    gfx: Option<Gfx>, // None: the graphics device was lost, build a new one
    app: App,
    input: Input,
    clock: FrameClock,
    dirty: bool,
    stay: f64, // keep looking for news until this time
    size: (u32, u32),
    minimised: bool,
    busy: bool, // in a frame: Windows may call back into the window procedure from there
    resizing: bool, // cursor
    restore: Option<WINDOWPLACEMENT>, // full screen: how to go back
}

impl Window {
    fn dpi(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) as f32 }
    }
    fn frame(&mut self) {
        if self.busy || self.size.0 == 0 {
            return;
        }
        self.busy = true;
        self.dirty = false;
        let start = seconds();
        if self.gfx.is_none() {
            self.gfx = Gfx::new(self.hwnd, self.size.0, self.size.1, self.dpi()).ok();
        }
        if let Some(g) = &mut self.gfx {
            let (now, dt) = self.clock.tick(start);
            g.begin(GROUND);
            self.resizing = self.app.frame(g, &self.input, now, dt);
            if let Some(t) = self.app.title.take() {
                unsafe { SetWindowTextW(self.hwnd, wide(&t).as_ptr()) };
            }
            if (if self.minimised { g.end_unseen() } else { g.end() }).is_err() {
                self.gfx = None;
                self.dirty = true;
            }
        }
        let i = &mut self.input;
        (i.moved, i.pressed, i.released, i.double, i.wheel) = (false, false, false, false, 0.0);
        i.keys.clear();
        i.dropped.clear();
        self.busy = false;
    }
    fn resize(&mut self) {
        let dpi = self.dpi();
        if let Some(g) = &mut self.gfx
            && g.resize(self.size.0, self.size.1, dpi).is_err()
        {
            self.gfx = None;
        }
        self.dirty = true;
    }
    /// Returns the message's result, or None for the default handling.
    fn message(&mut self, m: u32, w: usize, l: isize) -> Option<isize> {
        let (lo, hi) = (l as i16, (l >> 16) as i16);
        let scale = self.dpi() / 96.0;
        match m {
            WM_MOUSEMOVE => {
                let to = pt(lo as f32 / scale, hi as f32 / scale);
                if to == self.input.mouse {
                    return Some(0); // Windows repeats the position when windows change
                }
                if self.input.mouse.x < 0.0 && !self.input.down {
                    unsafe { TrackMouseEvent(&mut TRACKMOUSEEVENT { size: size_of::<TRACKMOUSEEVENT>() as u32, flags: 2, hwnd: self.hwnd, hover_ms: 0 }) };
                }
                (self.input.mouse, self.input.moved) = (to, true);
            }
            WM_MOUSELEAVE => self.input.mouse = pt(-1.0, -1.0),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let at = pt(lo as f32 / scale, hi as f32 / scale);
                unsafe { SetCapture(self.hwnd) };
                let i = &mut self.input;
                (i.mouse, i.press_at, i.down, i.pressed, i.double) = (at, at, true, true, m == WM_LBUTTONDBLCLK);
            }
            WM_LBUTTONUP => {
                self.input.mouse = pt(lo as f32 / scale, hi as f32 / scale);
                self.input.released |= self.input.down;
                self.input.down = false;
                if self.input.pressed {
                    self.frame(); // press and release within one frame: show the press first
                    self.input.released = true;
                }
                unsafe { ReleaseCapture() };
            }
            WM_CAPTURECHANGED => self.input.down = false,
            WM_MOUSEWHEEL => self.input.wheel += (w >> 16) as i16 as f32 / 120.0,
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                let down = matches!(m, WM_KEYDOWN | WM_SYSKEYDOWN);
                if down && l >> 30 & 1 == 1 {
                    return Some(0); // auto-repeat
                }
                self.input.ctrl = unsafe { GetKeyState(MK_CONTROL) } < 0;
                self.input.keys.push(Key { vk: w as u32, scan: (l >> 16 & 0xFF) as u16 | if l >> 24 & 1 == 1 { 0xE000 } else { 0 }, down });
                if matches!(m, WM_SYSKEYDOWN | WM_SYSKEYUP) {
                    self.dirty = true;
                    return None; // Alt+F4, Alt+Space
                }
            }
            WM_KILLFOCUS => {
                self.input.keys.retain(|k| !k.down); // a key-down not yet played would never see its key-up
                self.app.focus_lost();
            }
            WM_DROPFILES => {
                let drop = w as isize;
                for i in 0..unsafe { DragQueryFileW(drop, u32::MAX, null_mut(), 0) } {
                    let mut name = [0u16; 1024];
                    let n = unsafe { DragQueryFileW(drop, i, name.as_mut_ptr(), 1024) } as usize;
                    self.input.dropped.push(PathBuf::from(String::from_utf16_lossy(&name[..n])));
                }
                unsafe { DragFinish(drop) };
            }
            WM_SETCURSOR if l & 0xFFFF == 1 && self.resizing => {
                unsafe { SetCursor(LoadCursorW(0, IDC_SIZEWE)) };
                return Some(1);
            }
            WM_SIZE => {
                self.minimised = w == 1;
                if !self.minimised {
                    self.size = (lo as u16 as u32, hi as u16 as u32);
                    self.resize();
                }
            }
            // Moving or resizing runs its own message loop inside Windows; a timer keeps the picture alive there.
            WM_ENTERSIZEMOVE => drop(unsafe { SetTimer(self.hwnd, 1, 8, 0) }),
            WM_EXITSIZEMOVE => drop(unsafe { KillTimer(self.hwnd, 1) }),
            WM_TIMER => self.frame(),
            WM_DPICHANGED => {
                let r = unsafe { &*(l as *const RECT) };
                unsafe { SetWindowPos(self.hwnd, 0, r.left, r.top, r.right - r.left, r.bottom - r.top, 4 | 0x10) };
                set_icons(self.hwnd, w as u32 & 0xFFFF);
                self.resize(); // the size in pixels may be the same, the scale is not
            }
            WM_GETMINMAXINFO => {
                let i = unsafe { &mut *(l as *mut MINMAXINFO) };
                // the frame around the content: title bar and borders, close enough
                i.min_track = POINT { x: ((MIN_SIZE.0 + 16.0) * scale) as i32, y: ((MIN_SIZE.1 + 39.0) * scale) as i32 };
            }
            WM_PAINT => {
                unsafe { ValidateRect(self.hwnd, null()) };
            }
            WM_ERASEBKGND => return Some(1),
            WM_APP => self.stay = seconds() + 0.1, // another thread has news, which may reach us a moment after this
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            _ => return None,
        }
        self.dirty = true;
        Some(0)
    }
}

/// The main loop: every frame waits for its slot on the display while something moves, and for a message while nothing does.
/// `w` stays a raw pointer because dispatched messages come back through `procedure` and change the window.
unsafe fn main_loop(w: *mut Window) {
    loop {
        while let Some(m) = peek() {
            if m.message == WM_QUIT {
                return;
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if (*w).input.key(VK_F11) {
            (*w).input.keys.retain(|k| k.vk != VK_F11);
            full_screen(w);
        }
        if std::mem::take(&mut (*w).app.ask_file)
            && let Some(path) = ask_file(w)
        {
            (*w).input.dropped.push(path);
            (*w).dirty = true;
        }
        let now = seconds();
        let due = (*w).dirty || (*w).stay > now || (*w).app.next_frame() <= now;
        if due && !(*w).minimised {
            let slot = (*w).gfx.as_ref().map(|g| g.frame_handle);
            // the result 1 (0 without a device) means input: it must be in the frame
            let input = slot.is_some() as u32;
            if MsgWaitForMultipleObjectsEx(input, slot.as_ref().map_or(null(), |s| s), 100, QS_ALLINPUT, 4) != input {
                (*w).frame();
            }
            continue;
        }
        // Asleep. Other threads wake us with WM_APP while `ui_idle` is set; twice a second we look for ourselves.
        // Minimised, nothing is shown, but the song goes on: its events are read and judged ten times a second.
        let idle = |on| if let Some(e) = &(*w).app.engine { e.shared.ui_idle.store(on, SeqCst) };
        idle(true);
        if (*w).minimised || !(*w).app.changed() {
            let ms = if (*w).minimised { 100.0 } else { (((*w).app.next_frame() - now) * 1000.0).clamp(1.0, 500.0) };
            MsgWaitForMultipleObjectsEx(0, null(), ms as u32, QS_ALLINPUT, 4);
        }
        idle(false);
        (*w).dirty |= (*w).app.changed();
        if (*w).minimised && ((*w).dirty || (*w).app.next_frame() <= seconds()) {
            (*w).frame();
        }
    }
}
unsafe fn full_screen(w: *mut Window) {
    let h = (*w).hwnd;
    if let Some(p) = (*w).restore.take() {
        SetWindowLongPtrW(h, -16, (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as isize);
        SetWindowPlacement(h, &p);
        SetWindowPos(h, 0, 0, 0, 0, 0, 1 | 2 | 4 | 0x20); // same place and size, new frame
    } else {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        GetWindowPlacement(h, &mut p);
        (*w).restore = Some(p);
        let r = monitor(h).monitor;
        SetWindowLongPtrW(h, -16, (WS_POPUP | WS_VISIBLE) as isize);
        SetWindowPos(h, 0, r.left, r.top, r.right - r.left, r.bottom - r.top, 4 | 0x20);
    }
}
fn monitor(h: HWND) -> MONITORINFO {
    let mut m = MONITORINFO { size: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(MonitorFromWindow(h, 2), &mut m) };
    m
}
/// The system's "Open" dialog. Its own message loop runs meanwhile; a timer keeps the picture moving there.
unsafe fn ask_file(w: *mut Window) -> Option<PathBuf> {
    let filter = wide(&format!("{}\0*.mid;*.midi\0", crate::text::t("win.filter")));
    let mut name = [0u16; 1024];
    let flags = 0x1000 | 0x800 | 0x80000 | 0x8; // the file must exist; do not change the current folder
    let mut o: OPENFILENAMEW = std::mem::zeroed();
    (o.size, o.owner, o.filter, o.file, o.max_file, o.flags) = (size_of::<OPENFILENAMEW>() as u32, (*w).hwnd, filter.as_ptr(), name.as_mut_ptr(), 1024, flags);
    SetTimer((*w).hwnd, 1, 8, 0);
    let chosen = GetOpenFileNameW(&mut o);
    KillTimer((*w).hwnd, 1);
    if chosen == 0 {
        return None;
    }
    let n = name.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&name[..n]).into())
}
fn peek() -> Option<MSG> {
    let mut m = MSG::default();
    (unsafe { PeekMessageW(&mut m, 0, 0, 0, 1) } != 0).then_some(m)
}

unsafe extern "system" fn procedure(h: HWND, m: u32, w: usize, l: isize) -> isize {
    let this = GetWindowLongPtrW(h, -21) as *mut Window;
    // Null until the window is complete, and again after the main loop.
    let done = if this.is_null() { None } else { (*this).message(m, w, l) };
    done.unwrap_or_else(|| DefWindowProcW(h, m, w, l))
}

/// The icon, drawn on a 32-unit grid so that edges fall on whole pixels at 16 and 32 px: two notes falling onto three keys.
fn icon_png(px: i32) -> Result<Vec<u8>, String> {
    let mut g = Gfx::offscreen(32.0, 32.0, px as f32 / 32.0)?;
    g.begin(GROUND);
    g.rrect(rect(4.0, 4.0, 4.0, 10.0), 2.0, LEFT);
    g.rrect(rect(24.0, 0.0, 4.0, 8.0), 2.0, RIGHT);
    for x in [2.0, 12.0, 22.0] {
        g.rrect(rect(x, 16.0, 8.0, 14.0), 1.5, TEXT);
    }
    for x in [8.0, 18.0] {
        g.rect(rect(x, 14.0, 6.0, 10.0), GROUND); // black keys: a gap cut into the white ones
    }
    g.end()?;
    g.png()
}
fn set_icons(h: HWND, dpi: u32) {
    for (which, metric) in [(1, 11), (0, 49)] {
        let px = unsafe { GetSystemMetricsForDpi(metric, dpi) };
        if let Ok(png) = icon_png(px) {
            let icon = unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, px, px, 0) };
            let old = unsafe { SendMessageW(h, WM_SETICON, which, icon) };
            if old != 0 {
                unsafe { DestroyIcon(old) };
            }
        }
    }
}

pub fn run(o: Opts, font: Arc<SoundFont>, open: Option<PathBuf>) -> Res<()> {
    let dir = song::songs_dir();
    let library = song::library();
    let progress = library.iter().map(|e| Progress::load(&dir, &e.song)).collect();
    let settings = Settings::load(&dir);
    let o = Opts { shared: o.shared || settings.shared_audio, ..o };

    let hwnd = unsafe {
        SetProcessDpiAwarenessContext(-4);
        let (instance, class) = (GetModuleHandleW(null()), wide("GenericPianoLearning"));
        let c = WNDCLASSEXW {
            size: size_of::<WNDCLASSEXW>() as u32, style: 8, wnd_proc: procedure, cls_extra: 0, wnd_extra: 0, instance, icon: 0,
            cursor: LoadCursorW(0, IDC_ARROW), background: 0, menu_name: null(), class_name: class.as_ptr(), icon_sm: 0,
        };
        if RegisterClassExW(&c) == 0 {
            return Err("RegisterClassExW failed".into());
        }
        let h = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, class.as_ptr(), wide("Generic Piano Learning").as_ptr(), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1280, 800, 0, 0, instance, null_mut());
        if h == 0 {
            return Err("CreateWindowExW failed".into());
        }
        let (dark, caption, dpi) = (1i32, 0x0013100Fu32, GetDpiForWindow(h));
        DwmSetWindowAttribute(h, 20, (&raw const dark).cast(), 4);
        DwmSetWindowAttribute(h, 35, (&raw const caption).cast(), 4);
        // 1440 x 900 if the screen has room for it
        let m = monitor(h);
        let (sw, sh) = (m.work.right - m.work.left, m.work.bottom - m.work.top);
        let (w, hgt) = ((1440 * dpi as i32 / 96).min(sw * 9 / 10), (930 * dpi as i32 / 96).min(sh * 9 / 10));
        SetWindowPos(h, 0, m.work.left + (sw - w) / 2, m.work.top + (sh - hgt) / 2, w, hgt, 4 | 0x10);
        set_icons(h, dpi);
        DragAcceptFiles(h, 1);
        h
    };
    let mut r = RECT::default();
    unsafe { GetClientRect(hwnd, &mut r) };
    let size = (r.right as u32, r.bottom as u32);
    let gfx = Gfx::new(hwnd, size.0, size.1, unsafe { GetDpiForWindow(hwnd) } as f32)?;

    let (engine, side) = Engine::start(o, font);
    engine.shared.hwnd.store(hwnd, SeqCst);
    midi_in::spawn(side, |_| {});
    let mut app = App::new(Some(engine), library, progress, settings, dir);
    if let Some(path) = open
        && let Err(e) = app.open_file(&path)
    {
        app.say(crate::ui::library::refusal(&path, &e), 12.0);
    }
    let mut window = Box::new(Window {
        hwnd, gfx: Some(gfx), app, input: Input { mouse: pt(-1.0, -1.0), press_at: pt(-1.0, -1.0), ..Default::default() },
        clock: FrameClock { time: 0.0, period: 1.0 / 60.0 }, dirty: true, stay: 0.0, size, minimised: false, busy: false, resizing: false, restore: None,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, -21, &raw mut *window as isize);
        ShowWindow(hwnd, 5);
    }
    unsafe {
        main_loop(&raw mut *window);
        SetWindowLongPtrW(hwnd, -21, 0);
    }
    window.app.close();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_clock_finds_the_period_and_survives_a_gap() {
        let (mut c, p) = (FrameClock { time: 0.0, period: 1.0 / 60.0 }, 1.0 / 180.0);
        let mut steps = vec![];
        let mut now = 100.0;
        for i in 0..1000 {
            now += p;
            steps.push(c.tick(now + if i % 2 == 0 { 2e-4 } else { -2e-4 }).1); // wake-ups jitter by 0.2 ms
        }
        assert!((c.period - p).abs() < 1e-4, "{}", c.period);
        assert!(steps[500..].iter().all(|s| (s - p).abs() < 6e-5));
        now += 3.0 * p;
        assert!((c.tick(now).0 - now).abs() < 1e-9); // jumps to the truth instead of drifting there
        now += p;
        assert!((c.tick(now).1 - p).abs() < 1e-4);
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, n: usize) -> isize;
        fn GlobalLock(h: isize) -> *mut u8;
        fn GlobalUnlock(h: isize) -> BOOL;
    }
    /// What the shell hands over with WM_DROPFILES: a DROPFILES header, then the paths, wide, each ending in 0, and one more 0.
    fn hdrop(paths: &[&std::path::Path]) -> usize {
        let text: Vec<u16> = paths.iter().flat_map(|p| wide(&p.to_string_lossy())).chain([0]).collect();
        unsafe {
            let h = GlobalAlloc(0x42, 20 + 2 * text.len());
            let p = GlobalLock(h);
            p.cast::<[u32; 5]>().write_unaligned([20, 0, 0, 0, 1]); // offset of the paths, point, nonclient, wide
            std::ptr::copy_nonoverlapping(text.as_ptr().cast::<u8>(), p.add(20), 2 * text.len());
            GlobalUnlock(h);
            h as usize
        }
    }

    /// A hidden window, no sound: sizes, a DPI change, a lost graphics device, dropped files, focus loss.
    #[test]
    fn window_survives_what_windows_does_to_it() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/window-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("piece.mid");
        std::fs::write(&good, crate::smf::write(&song::build(&crate::reading::generate(7, 3, (21, 108))))).unwrap();
        let broken = dir.join("broken.mid");
        std::fs::write(&broken, b"MThd\0\0\0\x06\0\x01").unwrap();
        let text = dir.join("notes.txt");
        std::fs::write(&text, "not music").unwrap();

        let library: Vec<song::Entry> = song::builtin().into_iter().map(|s| song::Entry { song: s.into(), path: None }).collect();
        let progress = library.iter().map(|e| Progress::load(&dir, &e.song)).collect();
        // English, so that the messages below can be checked (App::new sets the language for every thread)
        let settings = Settings { lang: crate::text::Lang::En, names: crate::text::Names::Letters, ..Settings::load(&dir) };
        let app = App::new(None, library, progress, settings, dir.clone());
        unsafe {
            let (instance, class) = (GetModuleHandleW(null()), wide("GenericPianoLearning test"));
            let c = WNDCLASSEXW { size: size_of::<WNDCLASSEXW>() as u32, style: 8, wnd_proc: procedure, cls_extra: 0, wnd_extra: 0, instance, icon: 0, cursor: 0, background: 0, menu_name: null(), class_name: class.as_ptr(), icon_sm: 0 };
            RegisterClassExW(&c);
            let h = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 1100, 760, 0, 0, instance, null_mut());
            assert_ne!(h, 0);
            let mut r = RECT::default();
            GetClientRect(h, &mut r);
            let size = (r.right as u32, r.bottom as u32);
            let w = Box::into_raw(Box::new(Window {
                hwnd: h, gfx: Gfx::new(h, size.0, size.1, 96.0).ok(), app, input: Input { mouse: pt(-1.0, -1.0), ..Default::default() },
                clock: FrameClock { time: 0.0, period: 1.0 / 60.0 }, dirty: true, stay: 0.0, size, minimised: false, busy: false, resizing: false, restore: None,
            }));
            SetWindowLongPtrW(h, -21, w as isize);
            let send = |m: u32, wp: usize, lp: isize| SendMessageW(h, m, wp, lp);
            let frame = move || {
                (*w).frame();
                (*w).gfx.as_ref().map(|g| (g.w, g.h))
            };
            assert!(frame().is_some());

            send(WM_SIZE, 0, 980 | 640 << 16);
            assert_eq!(frame(), Some((980.0, 640.0)));
            send(WM_SIZE, 1, 0); // minimised: no frame, the device stays
            assert!((*w).minimised);
            send(WM_SIZE, 2, 1200 | 800 << 16); // maximised
            assert_eq!(frame(), Some((1200.0, 800.0)));

            let dpi = GetDpiForWindow(h);
            let suggested = RECT { left: 10, top: 10, right: 1010, bottom: 710 };
            send(WM_DPICHANGED, (dpi | dpi << 16) as usize, &raw const suggested as isize);
            GetClientRect(h, &mut r);
            let scale = dpi as f32 / 96.0;
            assert_eq!(frame(), Some((r.right as f32 / scale, r.bottom as f32 / scale)));

            (*w).gfx = None; // what EndDraw or Present failing does
            assert!(frame().is_some());

            let opened = move |path: &std::path::Path| {
                send(WM_DROPFILES, hdrop(&[path]), 0);
                frame();
                ((*w).app.player.as_ref().map(|s| s.song.title.clone()), (*w).app.message().map(str::to_owned))
            };
            for bad in [broken.as_path(), dir.as_path(), text.as_path()] {
                let (song, message) = opened(bad);
                assert!(song.is_none() && message.as_ref().is_some_and(|m| m.contains("could not be opened")), "{bad:?}: {message:?}");
            }
            assert_eq!(opened(&good).0.as_deref(), Some("piece")); // named after the file
            assert_eq!(((*w).app.screen, (*w).app.library.len()), (crate::ui::Screen::Player, song::builtin().len() + 1));
            assert!(dir.join("piece.mid").exists());

            // a key that went down but was not played yet when the focus went: never played, so never left hanging
            send(WM_KEYDOWN, 0x5A, 1 | 0x2C << 16);
            send(WM_KILLFOCUS, 0, 0);
            assert!((*w).input.keys.is_empty());

            SetWindowLongPtrW(h, -21, 0);
            drop(Box::from_raw(w));
            DestroyWindow(h);
        }
    }

    #[test]
    fn icon_draws_at_every_size() {
        for px in [16, 20, 24, 32, 48, 256] {
            let png = icon_png(px).unwrap();
            assert_eq!(png[16..24], [(px as u32).to_be_bytes(), (px as u32).to_be_bytes()].concat()); // IHDR width, height
            if [16, 32, 256].contains(&px) {
                std::fs::write(format!("{}/target/icon-{px}.png", env!("CARGO_MANIFEST_DIR")), png).unwrap();
            }
        }
    }
}

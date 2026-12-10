//! Win32 host: borderless window, message loop, worker threads and the merged wake.

mod fs;
mod preview;
mod render;
mod text;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, ValidateRect};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F5, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IsZoomed, KillTimer,
    LoadCursorW, LoadIconW, MB_ICONERROR, MB_OK, MINMAXINFO, MSG, MessageBoxW, NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage,
    RegisterClassExW, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CXSCREEN, SM_CYFRAME, SM_CYSCREEN, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WM_XBUTTONUP, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_EX_NOREDIRECTIONBITMAP, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::scene::{Hit, Pixels, Scene};
use crate::ui::{App, Effect, Key, Mods, PreviewResult};
use render::Renderer;
use text::TextSystem;

const WM_WAKE: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_THEMECHANGED: u32 = 0x031A;
const WM_DWMCOMPOSITIONCHANGED: u32 = 0x031E;
/// Handlers slower than this are written to the log, to catch UI-thread stalls.
const SLOW_MESSAGE_MS: u128 = 200;
const TIMER_RETRY_RENDERER: usize = 1;
static NEXT_PIXELS_ID: AtomicU64 = AtomicU64::new(1);

/// Messages from worker threads to the UI thread.
pub enum Msg {
    Listing(crate::ui::Listing),
    Drives(Vec<crate::ui::Drive>),
    Preview(preview::Done),
}

/// Merged wake: workers set the flag and post one WM_WAKE; the UI clears it and drains every
/// queue once per frame, so a burst of results never floods the message queue.
#[derive(Clone)]
pub struct Wake {
    hwnd: isize,
    pending: Arc<AtomicBool>,
}

impl Wake {
    pub fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct State {
    hwnd: HWND,
    app: App,
    text: TextSystem,
    renderer: Option<Renderer>,
    scene: Scene,
    dpi: u32,
    results_tx: Sender<Msg>,
    results_rx: Receiver<Msg>,
    previews: preview::Previews,
    wake: Wake,
    tracking_mouse: bool,
    high_surrogate: Option<u16>,
    started: Instant,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `f` on the window state. Returns `None` when there is no state yet or when called
/// re-entrantly (a Win32 call made inside a handler that sends another message).
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

pub fn fatal(message: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(message), w!("looked"), MB_OK | MB_ICONERROR);
    }
}

fn lo(l: isize) -> i32 {
    i32::from((l & 0xffff) as u16 as i16)
}

fn hi(l: isize) -> i32 {
    i32::from(((l >> 16) & 0xffff) as u16 as i16)
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
}

fn mods() -> Mods {
    Mods { ctrl: key_down(VK_CONTROL), shift: key_down(VK_SHIFT), alt: key_down(VK_MENU) }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Live acrylic behind the window (Windows 11 22H2+), unless the user turned transparency
/// effects off. The swap chain is premultiplied and the scene leaves its background partly
/// transparent, so DWM's blur of whatever is behind the window shows through.
/// Returns whether the backdrop is active; otherwise the UI draws an opaque background.
fn update_backdrop(hwnd: HWND) -> bool {
    let want = transparency_enabled();
    let kind = if want { DWMSBT_TRANSIENTWINDOW } else { DWMSBT_NONE };
    unsafe {
        let ok = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, (&raw const kind).cast(), size_of_val(&kind) as u32).is_ok();
        let active = want && ok;
        // -1 margins extend the DWM frame (and its backdrop) over the whole window; otherwise
        // a 1px margin just keeps the shadow on the borderless window.
        let margins = if active {
            MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
        } else {
            MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 }
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        active
    }
}

/// Settings › Personalization › Colors › Transparency effects.
fn transparency_enabled() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        );
    }
    value != 0
}

/// Appends a line to `%LOCALAPPDATA%\looked\looked.log`.
pub fn log(line: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("looked")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("looked.log")) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {line}");
    }
}

pub fn run() -> Result<()> {
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
            lpszClassName: w!("looked.main"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        // Start at 1280×800 DIPs, centred, no larger than 90% of the screen.
        let scale = GetDpiForSystem() as f32 / 96.0;
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let width = ((1280.0 * scale) as i32).min(sw * 9 / 10);
        let height = ((800.0 * scale) as i32).min(sh * 9 / 10);
        let (x, y) = if sw > 0 { ((sw - width) / 2, (sh - height) / 2) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            w!("looked.main"),
            w!("looked"),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), size_of_val(&corner) as u32);
        let backdrop = update_backdrop(hwnd);

        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc)?;
        let (pw, ph) = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);

        let text = TextSystem::new()?;
        let renderer = Renderer::new(hwnd, pw, ph, dpi as f32).ok();

        let (results_tx, results_rx) = mpsc::channel();
        let wake = Wake { hwnd: hwnd.0 as isize, pending: Arc::new(AtomicBool::new(false)) };
        let previews = preview::Previews::new(results_tx.clone(), wake.clone());

        let mut app = App::new(fs::places(), fs::today());
        let scale = dpi as f32 / 96.0;
        app.scale = scale;
        app.backdrop = backdrop;
        app.size = (pw as f32 / scale, ph as f32 / scale);
        let first = app.navigate(fs::home());

        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd,
                app,
                text,
                renderer,
                scene: Scene::default(),
                dpi,
                results_tx: results_tx.clone(),
                results_rx,
                previews,
                wake: wake.clone(),
                tracking_mouse: false,
                high_surrogate: None,
                started: Instant::now(),
            })
        });

        {
            let tx = results_tx.clone();
            let wake = wake.clone();
            std::thread::Builder::new()
                .name("looked-drives".into())
                .spawn(move || {
                    let _ = tx.send(Msg::Drives(fs::drives()));
                    wake.wake();
                })
                .ok();
        }
        apply(hwnd, first);

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// Carries out UI effects. Must run without the state borrowed, because window calls such as
/// ShowWindow send messages back into the window procedure synchronously.
fn apply(hwnd: HWND, effects: Vec<Effect>) {
    for fx in effects {
        match fx {
            Effect::List { generation, path, sort } => {
                if let Some((tx, wake)) = with_state(|s| (s.results_tx.clone(), s.wake.clone())) {
                    std::thread::Builder::new()
                        .name("looked-list".into())
                        .spawn(move || {
                            let _ = tx.send(Msg::Listing(fs::list_dir(generation, path, sort)));
                            wake.wake();
                        })
                        .ok();
                }
            }
            Effect::Open(path) => fs::open(path),
            Effect::Preview { id, path, kind } => {
                with_state(|s| s.previews.request(preview::Request { id, path, kind }));
            }
            Effect::Minimize => unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            },
            Effect::ToggleMaximize => unsafe {
                let zoomed = IsZoomed(hwnd).as_bool();
                let _ = ShowWindow(hwnd, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
            },
            Effect::Close => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
        }
    }
    invalidate(hwnd);
}

fn map_key(vk: u16) -> Option<Key> {
    let vk = VIRTUAL_KEY(vk);
    Some(match vk {
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_RETURN => Key::Enter,
        VK_BACK => Key::Backspace,
        VK_ESCAPE => Key::Escape,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_F5 => Key::F5,
        VIRTUAL_KEY(0x41) => Key::A,
        VIRTUAL_KEY(0x48) => Key::H,
        VIRTUAL_KEY(0x50) => Key::P,
        _ => return None,
    })
}

/// Client-area pixel coordinates → DIPs and the scene region under them.
fn hit_at(s: &State, px: i32, py: i32) -> Option<Hit> {
    let k = s.dpi as f32 / 96.0;
    s.scene.hit_test(px as f32 / k, py as f32 / k)
}

fn paint(s: &mut State) {
    if s.renderer.is_none() {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(s.hwnd, &mut rc);
        }
        match Renderer::new(s.hwnd, (rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32, s.dpi as f32) {
            Ok(r) => s.renderer = Some(r),
            Err(_) => {
                unsafe { SetTimer(Some(s.hwnd), TIMER_RETRY_RENDERER, 250, None) };
                return;
            }
        }
    }
    s.scene = s.app.build(&s.text);
    if let Some(r) = s.renderer.as_mut()
        && r.render(&s.scene, &s.text).is_err()
    {
        // Device lost: rebuild the whole pipeline shortly.
        s.renderer = None;
        unsafe { SetTimer(Some(s.hwnd), TIMER_RETRY_RENDERER, 250, None) };
    }
}

fn drain(s: &mut State) -> Vec<Effect> {
    s.wake.pending.store(false, Ordering::Release);
    let mut fx = Vec::new();
    while let Ok(msg) = s.results_rx.try_recv() {
        match msg {
            Msg::Listing(l) => {
                s.app.today = fs::today();
                fx.extend(s.app.listing_done(l));
            }
            Msg::Drives(d) => s.app.drives = d,
            Msg::Preview(done) => {
                let pixels = done.pixels.map(|(width, height, bgra)| {
                    Rc::new(Pixels { id: NEXT_PIXELS_ID.fetch_add(1, Ordering::Relaxed), width, height, bgra })
                });
                s.app.preview_done(PreviewResult { id: done.id, pixels, dimensions: done.dimensions });
            }
        }
    }
    fx
}

fn resize_border_hit(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, dpi: u32) -> Option<u32> {
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        return None;
    }
    let b = (6 * dpi / 96) as i32;
    let (left, right, top, bottom) = (x < b, x >= w - b, y < b, y >= h - b);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ => return None,
    })
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let start = Instant::now();
    let result = handle(hwnd, msg, wparam, lparam);
    let ms = start.elapsed().as_millis();
    if ms > SLOW_MESSAGE_MS {
        let path = with_state(|s| s.app.path.clone()).unwrap_or_default();
        log(&format!("ui thread busy: message 0x{msg:04x} took {ms} ms (folder: {path})"));
    }
    result
}

fn handle(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => {
                // The whole window is client area. When maximized, Windows places the window
                // past the monitor edge by the frame size; pull the client rect back in.
                if IsZoomed(hwnd).as_bool() {
                    let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let fx = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + pad;
                    let fy = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + pad;
                    let r = &mut params.rgrc[0];
                    r.left += fx;
                    r.right -= fx;
                    r.top += fy;
                    r.bottom -= fy;
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let mut pt = POINT { x: lo(lparam.0), y: hi(lparam.0) };
                let _ = ScreenToClient(hwnd, &mut pt);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let dpi = GetDpiForWindow(hwnd).max(96);
                if let Some(ht) = resize_border_hit(hwnd, pt.x, pt.y, rc.right, rc.bottom, dpi) {
                    return LRESULT(ht as isize);
                }
                let hit = with_state(|s| hit_at(s, pt.x, pt.y)).flatten();
                LRESULT(if hit == Some(Hit::Caption) { HTCAPTION } else { HTCLIENT } as isize)
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                info.ptMinTrackSize = POINT { x: 760 * dpi / 96, y: 480 * dpi / 96 };
                LRESULT(0)
            }
            WM_PAINT => {
                with_state(paint);
                let _ = ValidateRect(Some(hwnd), None);
                LRESULT(0)
            }
            WM_SIZE => {
                let (w, h) = ((lparam.0 & 0xffff) as u32, ((lparam.0 >> 16) & 0xffff) as u32);
                with_state(|s| {
                    let k = s.dpi as f32 / 96.0;
                    s.app.size = (w as f32 / k, h as f32 / k);
                    s.app.maximized = IsZoomed(hwnd).as_bool();
                    if w > 0 && h > 0 {
                        if let Some(r) = s.renderer.as_mut()
                            && r.resize(w, h).is_err()
                        {
                            s.renderer = None;
                        }
                        paint(s);
                    }
                });
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xffff) as u32;
                with_state(|s| {
                    s.dpi = dpi;
                    s.app.scale = dpi as f32 / 96.0;
                    if let Some(r) = s.renderer.as_mut() {
                        r.set_dpi(dpi as f32);
                    }
                });
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                invalidate(hwnd);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                let redraw = with_state(|s| {
                    if !s.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        s.tracking_mouse = TrackMouseEvent(&mut tme).is_ok();
                    }
                    let hit = hit_at(s, x, y);
                    s.app.hover(hit)
                });
                if redraw == Some(true) {
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if with_state(|s| {
                    s.tracking_mouse = false;
                    s.app.hover(None)
                }) == Some(true)
                {
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                let m = mods();
                let fx = with_state(|s| {
                    let hit = hit_at(s, x, y);
                    s.app.mouse_down(hit, m)
                });
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                let m = mods();
                let fx = with_state(|s| {
                    let hit = hit_at(s, x, y);
                    s.app.mouse_up(hit, m)
                });
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                let fx = with_state(|s| {
                    let hit = hit_at(s, x, y);
                    s.app.double_click(hit)
                });
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_XBUTTONUP => {
                let forward = ((wparam.0 >> 16) & 0xffff) == 2;
                let fx = with_state(|s| s.app.x_button(forward));
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(1)
            }
            WM_MOUSEWHEEL => {
                let delta = f32::from(((wparam.0 >> 16) & 0xffff) as u16 as i16);
                with_state(|s| s.app.wheel(-delta / 120.0 * 3.0));
                invalidate(hwnd);
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let m = mods();
                let key = map_key(wparam.0 as u16);
                // Leave system keys (Alt+F4, Alt+Space…) to Windows unless we use them.
                let ours = match (msg, key) {
                    (WM_SYSKEYDOWN, Some(Key::Left | Key::Right | Key::Up)) => true,
                    (WM_SYSKEYDOWN, _) => false,
                    (_, k) => k.is_some(),
                };
                if !ours {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let fx = with_state(|s| s.app.key(key.unwrap(), m));
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_CHAR => {
                let unit = wparam.0 as u16;
                let fx = with_state(|s| {
                    let c = match (s.high_surrogate.take(), unit) {
                        (_, 0xD800..=0xDBFF) => {
                            s.high_surrogate = Some(unit);
                            None
                        }
                        (Some(h), 0xDC00..=0xDFFF) => char::decode_utf16([h, unit]).next().and_then(|r| r.ok()),
                        (_, u) => char::from_u32(u32::from(u)),
                    };
                    if mods().ctrl {
                        return vec![];
                    }
                    let now = s.started.elapsed().as_millis() as u64;
                    c.map(|c| s.app.char_input(c, now)).unwrap_or_default()
                });
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_WAKE => {
                let fx = with_state(drain);
                apply(hwnd, fx.unwrap_or_default());
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_RETRY_RENDERER => {
                let _ = KillTimer(Some(hwnd), TIMER_RETRY_RENDERER);
                invalidate(hwnd);
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED => {
                let active = update_backdrop(hwnd);
                with_state(|s| s.app.backdrop = active);
                invalidate(hwnd);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

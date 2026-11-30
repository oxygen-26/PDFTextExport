//! Native window chrome for the undecorated main window (Windows).
//!
//! winit keeps WS_CAPTION | WS_SIZEBOX on undecorated windows and only extends the client
//! area over the frame, so Windows can still run its own caption and border logic once the
//! window tells it where they are. WM_NCHITTEST reports the app's top bar (minus its
//! controls) as HTCAPTION and the window edges as resize borders, so moving, Aero Snap,
//! double-click maximize, the system menu and edge resizing are all handled by the OS from
//! the first mouse-down; egui never sees those presses.
//!
//! While the OS moves the window (the SC_MOVE modal loop) the content does not change, so
//! nothing is repainted: pure position changes skip winit (no `Moved` event, so no egui
//! repaint) and WM_PAINT gets only the default handler. A repaint inside the loop runs a full
//! frame plus a vsync-blocked present between two mouse moves, which made dragging stutter
//! whenever anything (an animation, a tooltip, a worker event) asked for a frame. Real size
//! changes during the loop (restoring a maximized window, snapping, moving to a monitor with
//! another DPI) still reach winit and repaint. When the loop ends, winit gets the final
//! position once and the window repaints.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{RDW_INTERNALPAINT, RedrawWindow, ScreenToClient};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetClientRect, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, IsZoomed, SC_MOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WINDOWPOS, WM_DPICHANGED,
    WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_SYSCOMMAND, WM_WINDOWPOSCHANGED,
};

const SUBCLASS_ID: usize = 0x5044_4654; // "PDFT"
/// Resize border and corner sizes, in points
const BORDER: f32 = 5.0;
const CORNER: f32 = 10.0;

/// Rectangle in physical client pixels
#[derive(Clone, Copy)]
struct PxRect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

impl PxRect {
    fn from_points(r: egui::Rect, ppp: f32) -> Self {
        Self {
            l: (r.left() * ppp).floor() as i32,
            t: (r.top() * ppp).floor() as i32,
            r: (r.right() * ppp).ceil() as i32,
            b: (r.bottom() * ppp).ceil() as i32,
        }
    }

    fn contains(&self, p: POINT) -> bool {
        p.x >= self.l && p.x < self.r && p.y >= self.t && p.y < self.b
    }
}

/// Where the caption is, published by the UI every frame and read by WM_NCHITTEST
struct Layout {
    caption: Option<PxRect>,
    /// Interactive parts of the caption (buttons, tabs): stay client area
    holes: Vec<PxRect>,
    border: i32,
    corner: i32,
}

static LAYOUT: Mutex<Layout> = Mutex::new(Layout { caption: None, holes: Vec::new(), border: 5, corner: 10 });
/// Inside the OS move loop (only the root window is subclassed)
static MOVING: AtomicBool = AtomicBool::new(false);
/// A position change was kept from winit during the current move loop
static MOVED: AtomicBool = AtomicBool::new(false);
/// A DPI or size change occurred during the move loop, so the next WM_PAINT must draw
static NEEDS_PAINT: AtomicBool = AtomicBool::new(false);

/// The subclass is in place; otherwise the app falls back to egui-driven drag and resize
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn install(cc: &eframe::CreationContext<'_>) {
    let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut _),
        Ok(other) => return eprintln!("chrome: unexpected window handle {other:?}, using egui fallback"),
        Err(e) => return eprintln!("chrome: no window handle ({e}), using egui fallback"),
    };
    // SAFETY: the window belongs to this thread and outlives the subclass (removed on WM_NCDESTROY).
    let ok = unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) }.as_bool();
    if !ok {
        eprintln!("chrome: SetWindowSubclass failed, using egui fallback");
    }
    ACTIVE.store(ok, Ordering::Relaxed);
}

/// Native hit-testing is installed (drag, snap and resize are handled by Windows)
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Set the draggable caption (`None` while a popup or modal needs every click) and the
/// interactive rectangles inside it, in egui points.
pub fn set_caption(ctx: &egui::Context, caption: Option<egui::Rect>, holes: &[egui::Rect]) {
    let ppp = ctx.pixels_per_point();
    let Ok(mut l) = LAYOUT.lock() else { return };
    l.caption = caption.map(|r| PxRect::from_points(r, ppp));
    l.holes.clear();
    l.holes.extend(holes.iter().map(|r| PxRect::from_points(*r, ppp)));
    l.border = (BORDER * ppp).round() as i32;
    l.corner = (CORNER * ppp).round() as i32;
}

unsafe fn hit_test(hwnd: HWND, lp: LPARAM) -> Option<u32> {
    // Screen coordinates, signed (multi-monitor setups can be negative)
    let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
    let layout = LAYOUT.lock().ok()?;
    let caption = layout.caption?;
    unsafe {
        if !ScreenToClient(hwnd, &mut p).as_bool() {
            return None;
        }
        if !IsZoomed(hwnd).as_bool() {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc).ok()?;
            let (b, c) = (layout.border, layout.corner);
            let (left, right, top, bottom) = (p.x < rc.left + b, p.x >= rc.right - b, p.y < rc.top + b, p.y >= rc.bottom - b);
            let (near_l, near_r, near_t, near_b) = (p.x < rc.left + c, p.x >= rc.right - c, p.y < rc.top + c, p.y >= rc.bottom - c);
            let edge = if (top && near_l) || (left && near_t) {
                Some(HTTOPLEFT)
            } else if (top && near_r) || (right && near_t) {
                Some(HTTOPRIGHT)
            } else if (bottom && near_l) || (left && near_b) {
                Some(HTBOTTOMLEFT)
            } else if (bottom && near_r) || (right && near_b) {
                Some(HTBOTTOMRIGHT)
            } else if left {
                Some(HTLEFT)
            } else if right {
                Some(HTRIGHT)
            } else if top {
                Some(HTTOP)
            } else if bottom {
                Some(HTBOTTOM)
            } else {
                None
            };
            if edge.is_some() {
                return edge;
            }
        }
    }
    (caption.contains(p) && !layout.holes.iter().any(|h| h.contains(p))).then_some(HTCAPTION)
}

/// Report the window's current position to winit as a single move
unsafe fn report_position(hwnd: HWND) {
    let mut rect = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            let pos = WINDOWPOS {
                hwnd,
                x: rect.left,
                y: rect.top,
                cx: rect.right - rect.left,
                cy: rect.bottom - rect.top,
                flags: SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                ..Default::default()
            };
            DefSubclassProc(hwnd, WM_WINDOWPOSCHANGED, WPARAM(0), LPARAM(&pos as *const WINDOWPOS as isize));
        }
    }
}

unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => {
                if let Some(hit) = hit_test(hwnd, lp) {
                    return LRESULT(hit as isize);
                }
            }
            WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_MOVE => {
                MOVING.store(true, Ordering::Relaxed);
                NEEDS_PAINT.store(false, Ordering::Relaxed);
                // The whole modal move loop runs inside this call
                let r = DefSubclassProc(hwnd, msg, wp, lp);
                MOVING.store(false, Ordering::Relaxed);
                NEEDS_PAINT.store(false, Ordering::Relaxed);
                if MOVED.swap(false, Ordering::Relaxed) {
                    report_position(hwnd);
                }
                // Catch up on anything that wanted a frame during the move
                let _ = RedrawWindow(Some(hwnd), None, None, RDW_INTERNALPAINT);
                return r;
            }
            WM_DPICHANGED => {
                if MOVING.load(Ordering::Relaxed) {
                    NEEDS_PAINT.store(true, Ordering::Relaxed);
                }
            }
            WM_WINDOWPOSCHANGED if MOVING.load(Ordering::Relaxed) => {
                if let Some(pos) = (lp.0 as *const WINDOWPOS).as_ref() {
                    if pos.flags.contains(SWP_NOSIZE) {
                        MOVED.store(true, Ordering::Relaxed);
                        return DefWindowProcW(hwnd, msg, wp, lp);
                    }
                    // Size changed (e.g. snapped or moved to another DPI monitor): let winit repaint
                    NEEDS_PAINT.store(true, Ordering::Relaxed);
                }
            }
            // Validate without drawing for pure position moves; allow drawing after a DPI/size change
            WM_PAINT if MOVING.load(Ordering::Relaxed) && !NEEDS_PAINT.swap(false, Ordering::Relaxed) => {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

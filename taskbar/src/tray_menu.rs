//! Observe only a new popup near this click or the original Explorer icon.
//! Never broadcast cancellation or close a third-party application window.
use super::*;
use std::time::{Duration, Instant};

pub const TIMER: usize = 43;

pub struct Context {
    anchor: POINT,
    origin: POINT,
    previous: Vec<HWND>,
    started: Instant,
    menu: Option<Popup>,
}
#[derive(Clone, Copy)]
struct Popup {
    window: HWND,
    thread: u32,
    owner: HWND,
    custom: bool,
}

fn popup_class(name: &str) -> bool {
    name == "Chrome_WidgetWin_2" || (name.starts_with("Qt") && name.contains("QWindowPopup"))
}
unsafe fn candidates() -> Vec<(HWND, bool)> {
    let mut list = Vec::new();
    let mut h = null_mut();
    loop {
        h = FindWindowExW(null_mut(), h, w!("#32768"), null());
        if h.is_null() {
            break;
        }
        if IsWindowVisible(h) != 0 {
            list.push((h, false));
        }
    }
    // Qt reuses a hidden popup. It takes mouse capture instead of entering
    // the system menu loop. Inspect the active thread, not every app window.
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as _,
        ..Default::default()
    };
    GetGUIThreadInfo(0, &mut info);
    for h in [
        info.hwndCapture,
        info.hwndActive,
        FindWindowW(w!("Chrome_WidgetWin_2"), null()),
    ] {
        if h.is_null()
            || IsWindowVisible(h) == 0
            || (h != info.hwndCapture
                && h != info.hwndActive
                && GetWindowLongW(h, GWL_STYLE) as u32 & WS_POPUP == 0)
            || list.iter().any(|v| v.0 == h)
        {
            continue;
        }
        let mut buf = [0u16; 96];
        let len = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32);
        if popup_class(&String::from_utf16_lossy(&buf[..len as usize])) {
            list.push((h, true));
        }
    }
    list
}
unsafe fn owner(tid: u32) -> HWND {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as _,
        ..Default::default()
    };
    if GetGUIThreadInfo(tid, &mut info) != 0 {
        info.hwndMenuOwner
    } else {
        null_mut()
    }
}
fn near(r: RECT, p: POINT) -> bool {
    p.x >= r.left - 64 && p.x <= r.right + 64 && p.y >= r.top - 64 && p.y <= r.bottom + 64
}
fn position(a: POINT, work: RECT, w: i32, h: i32) -> (i32, i32) {
    let x = if a.x + w <= work.right { a.x } else { a.x - w };
    let y = if a.y - h - 5 >= work.top {
        a.y - h - 5
    } else {
        a.y + 5
    };
    (
        x.clamp(work.left, (work.right - w).max(work.left)),
        y.clamp(work.top, (work.bottom - h).max(work.top)),
    )
}
impl Context {
    pub unsafe fn new(panel: HWND, anchor: POINT, origin: POINT) -> Self {
        SetTimer(panel, TIMER, 20, None);
        Self {
            anchor,
            origin,
            previous: candidates().into_iter().map(|v| v.0).collect(),
            started: Instant::now(),
            menu: None,
        }
    }
    unsafe fn detect(&mut self) {
        if self.menu.is_some() || self.started.elapsed() > Duration::from_secs(1) {
            return;
        }
        for (window, custom) in candidates() {
            if self.previous.contains(&window) {
                continue;
            }
            let mut r = RECT::default();
            if GetWindowRect(window, &mut r) == 0
                || r.right <= r.left
                || r.bottom <= r.top
                || !(near(r, self.anchor) || near(r, self.origin))
            {
                continue;
            }
            let thread = GetWindowThreadProcessId(window, null_mut());
            let owner = owner(thread);
            if !custom && owner.is_null() {
                continue;
            }
            self.menu = Some(Popup {
                window,
                thread,
                owner,
                custom,
            });
            if !near(r, self.anchor) {
                let mut m = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as _,
                    ..Default::default()
                };
                if GetMonitorInfoW(
                    MonitorFromPoint(self.anchor, MONITOR_DEFAULTTONEAREST),
                    &mut m,
                ) != 0
                {
                    let (x, y) =
                        position(self.anchor, m.rcWork, r.right - r.left, r.bottom - r.top);
                    SetWindowPos(
                        window,
                        null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_ASYNCWINDOWPOS
                            | SWP_NOSIZE
                            | SWP_NOACTIVATE
                            | SWP_NOZORDER
                            | SWP_NOOWNERZORDER,
                    );
                }
            }
            break;
        }
    }
    pub unsafe fn poll(&mut self, panel: HWND) {
        self.detect();
        if self.menu.is_some() || self.started.elapsed() >= Duration::from_secs(1) {
            KillTimer(panel, TIMER);
        }
    }
    pub unsafe fn contains(&mut self, h: HWND) -> bool {
        self.detect();
        self.menu.is_some_and(|p| {
            p.window == h
                || (GetWindowThreadProcessId(h, null_mut()) == p.thread
                    && candidates().iter().any(|v| v.0 == h))
        })
    }
    pub unsafe fn cancel(&mut self, panel: HWND) {
        KillTimer(panel, TIMER);
        self.detect();
        let Some(p) = self.menu else { return };
        if IsWindowVisible(p.window) == 0
            || GetWindowThreadProcessId(p.window, null_mut()) != p.thread
        {
            return;
        }
        if !p.owner.is_null() && owner(p.thread) == p.owner {
            PostMessageW(p.owner, WM_CANCELMODE, 0, 0);
        } else if p.custom {
            let mut buf = [0u16; 96];
            let len = GetClassNameW(p.window, buf.as_mut_ptr(), buf.len() as i32);
            let class = String::from_utf16_lossy(&buf[..len as usize]);
            // Only a verified Qt transient popup, never the owning app.
            if class.starts_with("Qt") && popup_class(&class) {
                PostMessageW(p.window, WM_CLOSE, 0, 0);
            } else if GetForegroundWindow() == p.window && popup_class(&class) {
                PostMessageW(p.window, WM_CANCELMODE, 0, 0);
                SetForegroundWindow(panel);
            }
        }
    }
}

#[test]
fn recognizes_qt_popups_but_not_app_windows() {
    assert!(popup_class("Qt51514QWindowPopupSaveBits"));
    assert!(popup_class("Qt6QWindowPopup"));
    assert!(!popup_class("Qt51514QWindowIcon"));
    assert!(!popup_class("Chrome_WidgetWin_1"));
}
#[test]
fn place_menu_on_clicked_monitor() {
    let work = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    assert_eq!(
        position(POINT { x: -100, y: 950 }, work, 200, 300),
        (-300, 645)
    );
    assert_eq!(
        position(POINT { x: -1800, y: 10 }, work, 200, 300),
        (-1800, 15)
    );
    assert_eq!(
        position(POINT { x: -1800, y: 10 }, work, 2100, 1200),
        (-1920, 0)
    );
}
#[test]
fn reject_unrelated_popups() {
    let r = RECT {
        left: 3100,
        top: 1190,
        right: 3440,
        bottom: 1440,
    };
    assert!(near(r, POINT { x: 3200, y: 1463 }));
    assert!(!near(r, POINT { x: 100, y: 250 }));
}

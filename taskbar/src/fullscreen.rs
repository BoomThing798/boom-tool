//! Follow the visible application under the primary Dock, even behind a smaller window.
use super::*;
use std::time::{Duration, Instant};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
pub const CHECK: usize = 10;
pub const RECHECK: usize = 13;
pub const TICK: usize = 11;
const SLIDE_MS: f32 = 185.;
const LEAVE: Duration = Duration::from_millis(430);

fn near_edge(pt: POINT, width: i32, height: i32, dpi: u32) -> bool {
    let band = (6 * dpi as i32 / 96).max(6);
    (0..width).contains(&pt.x) && (height - band..height).contains(&pt.y)
}

pub unsafe fn lost_topmost(h: HWND) -> bool {
    GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0
}

#[derive(Default)]
pub struct Slide {
    full: bool,
    reveal: bool,
    last_inside: Option<Instant>,
    progress: f32,
    last_tick: Option<Instant>,
    interval: u32,
}

fn covers(rect: RECT, w: i32, h: i32, maximized: bool) -> bool {
    // Ignore a thin DWM border and the auto-hide activation strip.
    rect.left <= 2
        && rect.top <= 2
        && rect.right >= w - 2
        && (rect.bottom >= h - 2 || (maximized && rect.bottom >= h / 2))
}

struct Probe {
    point: POINT,
    width: i32,
    height: i32,
    full: bool,
}
unsafe fn shell(hwnd: HWND) -> bool {
    let mut name = [0u16; 64];
    let n = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
    matches!(
        String::from_utf16_lossy(&name[..n.max(0) as usize]).as_str(),
        "WorkerW" | "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}
unsafe extern "system" fn visible_at_dock(hwnd: HWND, data: LPARAM) -> i32 {
    let probe = &mut *(data as *mut Probe);
    if IsWindowVisible(hwnd) == 0
        || IsIconic(hwnd) != 0
        || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
    {
        return 1;
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect) == 0 || PtInRect(&rect, probe.point) == 0 {
        return 1;
    }
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as _,
        (&mut cloaked as *mut u32).cast(),
        4,
    );
    if cloaked != 0 {
        return 1;
    }
    if !shell(hwnd) {
        probe.full = covers(rect, probe.width, probe.height, IsZoomed(hwnd) != 0);
    }
    0
}
unsafe fn dock_covered(fg: HWND, top: i32) -> bool {
    if fg == GetShellWindow() || fg == GetDesktopWindow() || shell(fg) {
        return false;
    }
    let width = GetSystemMetrics(SM_CXSCREEN);
    let height = GetSystemMetrics(SM_CYSCREEN);
    let mut probe = Probe {
        point: POINT {
            x: width / 2,
            y: (top + height) / 2,
        },
        width,
        height,
        full: false,
    };
    EnumWindows(Some(visible_at_dock), (&mut probe as *mut Probe) as LPARAM);
    probe.full
}
impl Slide {
    pub fn y(&self, top: i32, bottom: i32) -> i32 {
        let t = self.progress;
        top + ((bottom - top) as f32 * t * t * (3. - 2. * t)).round() as i32
    }
    pub fn hiding(&self) -> bool {
        self.full && !self.reveal
    }
    fn update(&mut self, now: Instant, full: bool, edge: bool, inside: bool, busy: bool) {
        if !full {
            self.reveal = false;
            self.last_inside = None;
        } else if busy || edge || (self.reveal && inside) {
            self.reveal = true;
            self.last_inside = Some(now);
        } else if self
            .last_inside
            .is_none_or(|t| now.duration_since(t) >= LEAVE)
        {
            self.reveal = false;
        }
        self.full = full;
        let elapsed = self
            .last_tick
            .map_or(0., |t| now.duration_since(t).as_secs_f32() * 1000.);
        let delta = elapsed / SLIDE_MS;
        self.progress = (self.progress + if self.hiding() { delta } else { -delta }).clamp(0., 1.);
        let moving = if self.hiding() {
            self.progress < 1.
        } else {
            self.progress > 0.
        };
        self.last_tick = moving.then_some(now);
        self.interval = if moving {
            16
        } else if full {
            40
        } else {
            0
        };
    }
}

impl State {
    pub unsafe fn check_fullscreen(&mut self, h: HWND, check_window: bool) {
        let fg = GetForegroundWindow();
        let full = if !self.settings.hide_full {
            false
        } else if check_window && !fg.is_null() && self.panel.as_ref().is_none_or(|p| p.hwnd != fg)
        {
            dock_covered(fg, self.area.top)
        } else {
            self.slide.full
        };
        // Windows can demote an unchanged layered window when an application
        // maximizes. Restore its Z order even when auto-hide is disabled.
        if !full && self.slide.interval == 0 && !self.slide.full {
            if lost_topmost(h) || IsWindowVisible(h) == 0 {
                SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            return;
        }
        let mut pt = POINT::default();
        let valid = GetCursorPos(&mut pt) != 0;
        let bottom = GetSystemMetrics(SM_CYSCREEN);
        let edge = valid
            && near_edge(
                pt,
                GetSystemMetrics(SM_CXSCREEN),
                bottom,
                GetDpiForWindow(h),
            );
        let mut rect = RECT::default();
        GetWindowRect(h, &mut rect);
        let inside = valid
            && (rect.left..rect.right).contains(&pt.x)
            && (self.area.top..bottom).contains(&pt.y);
        let previous = self.slide.interval;
        let previous_progress = self.slide.progress;
        let hiding = self.slide.hiding();
        self.slide.update(
            Instant::now(),
            full,
            edge,
            inside,
            self.drag >= 0 || self.panel.is_some(),
        );
        if self.slide.hiding() && !hiding {
            self.hover(h, -1);
            self.tip.cancel(h);
        }
        if previous != self.slide.interval {
            if self.slide.interval == 0 {
                KillTimer(h, TICK);
            } else {
                SetTimer(h, TICK, self.slide.interval, None);
            }
        }
        if self.slide.progress == 1. && self.slide.hiding() {
            if IsWindowVisible(h) != 0 {
                ShowWindow(h, SW_HIDE);
            }
        } else if previous_progress != self.slide.progress
            || IsWindowVisible(h) == 0
            || (!self.slide.hiding() && lost_topmost(h))
        {
            let y = self.slide.y(self.area.top, bottom);
            SetWindowPos(
                h,
                HWND_TOPMOST,
                rect.left,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bottom_band_follows_dpi_and_stays_on_primary() {
        let edge = |x, y, dpi| near_edge(POINT { x, y }, 3440, 1440, dpi);
        assert!(edge(0, 1439, 96));
        assert!(edge(3439, 1433, 120));
        assert!(edge(1720, 1428, 192));
        assert!(!edge(1720, 1427, 192));
        assert!(!edge(3440, 1439, 120));
        assert!(!edge(1720, 1440, 120));
    }
    #[test]
    fn primary_fullscreen_and_maximized_bounds() {
        let full = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(covers(full, 1920, 1080, false));
        assert!(covers(
            RECT {
                bottom: 1078,
                ..full
            },
            1920,
            1080,
            false
        ));
        assert!(covers(
            RECT {
                top: -8,
                left: -8,
                bottom: 1032,
                ..full
            },
            1920,
            1080,
            true
        ));
        assert!(!covers(RECT { right: 960, ..full }, 1920, 1080, true));
        assert!(!covers(
            RECT {
                top: 32,
                bottom: 980,
                ..full
            },
            1920,
            1080,
            false
        ));
        assert!(!covers(
            RECT {
                left: 1920,
                right: 3840,
                ..full
            },
            1920,
            1080,
            false
        ));
    }
    #[test]
    fn edge_reveal_grace_and_fullscreen_exit() {
        let t = Instant::now();
        let mut s = Slide::default();
        let at = |ms| t + Duration::from_millis(ms);
        s.update(t, true, false, false, false);
        s.update(at(95), true, false, false, false);
        assert!((951..1080).contains(&s.y(950, 1080)));
        s.update(at(200), true, false, false, false);
        assert_eq!(s.progress, 1.);
        s.update(at(300), true, true, false, false);
        s.update(at(500), true, false, true, false);
        assert_eq!(s.progress, 0.);
        s.update(at(750), true, false, false, false);
        assert!(s.reveal);
        s.update(at(1200), true, false, false, true);
        assert!(s.reveal);
        s.update(at(1700), true, false, false, false);
        s.update(at(1900), true, false, false, false);
        assert_eq!(s.progress, 1.);
        s.update(at(2000), false, false, false, false);
        s.update(at(2200), false, false, false, false);
        assert_eq!((s.progress, s.interval), (0., 0));
    }
}

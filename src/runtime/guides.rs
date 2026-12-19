//! Two temporary, click-through guide windows; no changes to the desktop or its wallpaper.
use crate::layout::Rect;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};
#[derive(Default)]
pub(super) struct Guides([Option<Line>; 2]);
struct Line(HWND);
impl Drop for Line {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Line {
    fn new() -> Option<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_NOACTIVATE,
                w!("STATIC"),
                null(),
                WS_POPUP | 6,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let line = Self(hwnd);
            (SetLayeredWindowAttributes(hwnd, 0, 210, LWA_ALPHA) != 0).then_some(line)
        }
    }
}

fn lines((x, y, w, h): Rect, areas: &[Rect], others: &[Rect], gap: i32) -> [Option<Rect>; 2] {
    let mut v = None;
    let mut t = None;
    for (list, pad) in [(others, gap), (areas, 0)] {
        for &(a, b, c, d) in list {
            let top = y.min(b);
            let left = x.min(a);
            let near = if pad > 0 { pad * 2 + 4 } else { 0 };
            if v.is_none() && (y + h).min(b + d) + near > y.max(b) {
                let col = if x == a || (pad > 0 && x == a + c + pad) {
                    Some(x)
                } else if x + w == a + c || (pad > 0 && x + w + pad == a) {
                    Some(x + w - 1)
                } else {
                    None
                };
                v = col.map(|px| (px, top, 1, (y + h).max(b + d) - top));
            }
            if t.is_none() && (x + w).min(a + c) + near > x.max(a) {
                let row = if y == b || (pad > 0 && y == b + d + pad) {
                    Some(y)
                } else if y + h == b + d || (pad > 0 && y + h + pad == b) {
                    Some(y + h - 1)
                } else {
                    None
                };
                t = row.map(|py| (left, py, (x + w).max(a + c) - left, 1));
            }
        }
    }
    [v, t]
}

impl Guides {
    pub fn update(&mut self, rect: Rect, areas: &[Rect], others: &[Rect], gap: i32) {
        for (line, bounds) in self.0.iter_mut().zip(lines(rect, areas, others, gap)) {
            let Some((x, y, w, h)) = bounds else {
                *line = None;
                continue;
            };
            if line.is_none() {
                *line = Line::new();
            }
            if let Some(line) = line {
                unsafe {
                    SetWindowPos(
                        line.0,
                        HWND_TOPMOST,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
        }
    }
}
#[test]
fn guides_match_spacing_and_negative_screen_edges() {
    let screens = [(-1440, 0, 1440, 900)];
    assert_eq!(
        lines((-1440, 40, 280, 200), &screens, &[], 12),
        [Some((-1440, 0, 1, 900)), None]
    );
    assert_eq!(
        lines((312, 50, 300, 200), &[], &[(0, 50, 300, 200)], 12),
        [Some((312, 50, 1, 200)), Some((0, 50, 612, 1))]
    );
    assert_eq!(lines((123, 45, 300, 200), &[], &[], 12), [None, None]);
}

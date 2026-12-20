use super::*;
pub const CALLBACK: u32 = WM_APP + 1;
fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as _,
        hWnd: hwnd,
        uCallbackMessage: CALLBACK,
        uEdge: ABE_BOTTOM,
        ..Default::default()
    }
}
pub unsafe fn attach(hwnd: HWND, replace: bool, dir: &std::path::Path) -> bool {
    if replace {
        return native::hide(dir);
    }
    SHAppBarMessage(ABM_NEW, &mut data(hwnd)) != 0
}
pub unsafe fn remove(hwnd: HWND) {
    SHAppBarMessage(ABM_REMOVE, &mut data(hwnd));
}

// Only coexistence reserves a strip. A floating replacement must leave the work area intact.
pub unsafe fn reserve(hwnd: HWND, height: i32, preview: bool, replace: bool) -> Option<RECT> {
    let mut d = data(hwnd);
    let h = GetSystemMetrics(SM_CYSCREEN);
    d.rc = RECT {
        left: 0,
        right: GetSystemMetrics(SM_CXSCREEN),
        top: h - height,
        bottom: h,
    };
    if replace {
        return Some(d.rc);
    }
    if preview {
        d.rc.bottom -= 120;
    } else if SHAppBarMessage(ABM_QUERYPOS, &mut d) == 0 {
        return None;
    }
    d.rc.top = d.rc.bottom - height;
    if !preview && SHAppBarMessage(ABM_SETPOS, &mut d) == 0 {
        return None;
    }
    Some(d.rc)
}
pub fn layout(available: i32, unit: i32, apps: i32) -> (i32, i32) {
    let slots = ((available - unit / 2) / unit).max(3);
    let overflow = i32::from(apps > slots - 2);
    let visible = apps.min(slots - 2 - overflow);
    ((visible + 2 + overflow) * unit + unit / 2, visible)
}
impl State {
    pub fn body_height(&self) -> i32 {
        draw::height(self.unit) * self.settings.height_percent / 100
    }
    pub fn visible_apps(&self) -> std::ops::Range<usize> {
        self.offset as usize..(self.offset + self.visible) as usize
    }
    pub unsafe fn place(&mut self, h: HWND, delta: i32) {
        let u = self.unit;
        let count = self.apps.list.len() as i32;
        let margin = draw::margin(u);
        let limit = (GetSystemMetrics(SM_CXSCREEN) * self.settings.max_width / 100)
            .min(self.area.right - self.area.left);
        let (width, visible) = layout(limit - 2 * margin, u, count);
        self.visible = visible;
        self.offset = (self.offset + delta).clamp(0, count - visible);
        if self
            .panel
            .as_ref()
            .is_some_and(|p| p.stale_apps(&self.apps, self.visible_apps()))
        {
            self.close_panel(h);
        }
        let w = width + margin * 2;
        let height = self.body_height() + 2 * margin;
        let x = self.area.left + (self.area.right - self.area.left - w) / 2;
        let y = self.slide.y(self.area.top, GetSystemMetrics(SM_CYSCREEN));
        let mut old = RECT::default();
        GetWindowRect(h, &mut old);
        if old.left != x || old.top != y || old.right - x != w || old.bottom - y != height {
            self.tip.cancel(h);
            SetWindowPos(h, HWND_TOPMOST, x, y, w, height, SWP_NOACTIVATE);
        }
        self.width = width;
        let radius =
            (self.settings.radius * GetDpiForWindow(h) as i32 / 96).min(self.body_height() / 2);
        let key = (
            width,
            u,
            radius,
            self.settings.opacity,
            self.palette,
            self.body_height(),
        );
        if self.canvas.as_ref().is_none_or(|c| c.key != key) {
            self.canvas = draw::Canvas::new(key);
            if self.canvas.is_none() {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
        }
        PostMessageW(h, draw::REDRAW, 0, 0);
    }
}
#[test]
fn overflow_keeps_both_controls_visible() {
    assert_eq!(layout(1920, 60, 5), (450, 5));
    assert_eq!(layout(600, 60, 30), (570, 6));
    assert_eq!(layout(570, 60, 7), (570, 7));
    assert_eq!(layout(570, 60, 8), (570, 6));
    assert_eq!(layout(600, 60, 0), (150, 0));
}

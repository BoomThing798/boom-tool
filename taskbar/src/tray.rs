//! Read the actual Explorer notification toolbar on demand, including the
//! overflow toolbar. No process memory, injected hooks or simulated Win+B.
use super::*;
use tiny_skia::Pixmap;
use windows::{
    core::Interface,
    Win32::{
        System::Variant::VARIANT,
        UI::Accessibility::{AccessibleObjectFromWindow, IAccessible},
    },
};
use windows_sys::Win32::Storage::Xps::{PrintWindow, PW_CLIENTONLY};

#[derive(Clone)]
pub struct Item {
    pub name: String,
    pub image: Pixmap,
    toolbar: HWND,
    index: i32,
    point: POINT,
    count: usize,
}
unsafe fn accessible(toolbar: HWND) -> Option<IAccessible> {
    let mut raw = null_mut();
    AccessibleObjectFromWindow(
        windows::Win32::Foundation::HWND(toolbar),
        OBJID_CLIENT as u32,
        &IAccessible::IID,
        &mut raw,
    )
    .ok()?;
    (!raw.is_null()).then(|| IAccessible::from_raw(raw))
}
unsafe fn count(toolbar: HWND) -> usize {
    let mut value = 0;
    if SendMessageTimeoutW(
        toolbar,
        WM_USER + 24,
        0,
        0,
        SMTO_ABORTIFHUNG,
        180,
        &mut value,
    ) == 0
    {
        return 0;
    }
    value.min(256)
}
unsafe fn label(a: &IAccessible, index: i32) -> String {
    a.get_accName(&VARIANT::from(index))
        .map(|s| s.to_string())
        .unwrap_or_default()
}
unsafe fn capture(toolbar: HWND, out: &mut Vec<Item>, cached: &[Item]) {
    if toolbar.is_null() {
        return;
    }
    let n = count(toolbar);
    let mut r = RECT::default();
    if n == 0
        || GetClientRect(toolbar, &mut r) == 0
        || !(1..=12000).contains(&r.right)
        || !(1..=2000).contains(&r.bottom)
    {
        return;
    }
    let Some(mut frame) = surface::Surface::new(r.right, r.bottom) else {
        return;
    };
    frame.bytes().fill(0);
    PrintWindow(toolbar, frame.dc, PW_CLIENTONLY);
    GdiFlush();
    // A second matte is useful only if Explorer left the DC background untouched.
    let mut light = if frame.bytes()[..4] == [0; 4] && r.right * r.bottom <= 1_000_000 {
        surface::Surface::new(r.right, r.bottom)
    } else {
        None
    };
    if let Some(second) = &mut light {
        second.bytes().fill(255);
        if PrintWindow(toolbar, second.dc, PW_CLIENTONLY) == 0 {
            light = None;
        }
        GdiFlush();
    }
    let a = accessible(toolbar);
    let mut size = 0;
    SendMessageTimeoutW(
        toolbar,
        WM_USER + 58,
        0,
        0,
        SMTO_ABORTIFHUNG,
        180,
        &mut size,
    );
    let w = (size & 65535) as i32;
    let h = (size >> 16) as i32;
    let cols = r.right.checked_div(w).unwrap_or(0).max(1);
    for i in 0..n as i32 {
        let mut pt = POINT::default();
        let (mut width, mut height) = (0, 0);
        let index = i + 1;
        let located = IsWindowVisible(toolbar) != 0
            && a.as_ref().is_some_and(|v| {
                v.accLocation(
                    &mut pt.x,
                    &mut pt.y,
                    &mut width,
                    &mut height,
                    &VARIANT::from(index),
                )
                .is_ok()
                    && width > 0
                    && height > 0
            });
        if located {
            ScreenToClient(toolbar, &mut pt);
        } else {
            width = w;
            height = h;
            pt.x = (i % cols) * w;
            pt.y = (i / cols) * h;
        }
        if width < 8 || height < 8 || width > 256 || height > 256 {
            continue;
        }
        pt.x += width / 2;
        pt.y += height / 2;
        let side = width.min(height);
        let x = pt.x - side / 2;
        let y = pt.y - side / 2;
        if x < 0 || y < 0 || x + side > r.right || y + side > r.bottom {
            continue;
        }
        let offset = ((y * r.right + x) * 4) as usize;
        let name = a.as_ref().map(|v| label(v, index)).unwrap_or_default();
        let Some(img) = tray_pixels::extract(
            &frame.bytes()[offset..],
            light.as_mut().map(|s| &s.bytes()[offset..]),
            r.right as usize * 4,
            side as usize,
        )
        .or_else(|| {
            cached
                .iter()
                .find(|v| {
                    v.toolbar == toolbar
                        && cache_matches(&v.name, &name, v.index == index && v.count == n)
                })
                .map(|old| old.image.clone())
        }) else {
            continue;
        };
        out.push(Item {
            name,
            image: img,
            toolbar,
            index,
            point: pt,
            count: n,
        });
    }
}
pub unsafe fn icons(cached: &[Item]) -> Vec<Item> {
    let mut items = vec![];
    let root = FindWindowW(w!("Shell_TrayWnd"), null());
    if !root.is_null() {
        let notify = FindWindowExW(root, null_mut(), w!("TrayNotifyWnd"), null());
        if !notify.is_null() {
            let pager = FindWindowExW(notify, null_mut(), w!("SysPager"), null());
            let parent = if pager.is_null() { notify } else { pager };
            capture(
                FindWindowExW(parent, null_mut(), w!("ToolbarWindow32"), null()),
                &mut items,
                cached,
            );
        }
    }
    let overflow = FindWindowW(w!("NotifyIconOverflowWindow"), null());
    if !overflow.is_null() {
        capture(
            FindWindowExW(overflow, null_mut(), w!("ToolbarWindow32"), null()),
            &mut items,
            cached,
        );
    }
    items
}
impl Item {
    pub unsafe fn click(&self, right: bool, double: bool) {
        if IsWindow(self.toolbar) == 0 || count(self.toolbar) != self.count {
            return;
        }
        if !self.name.is_empty()
            && accessible(self.toolbar).is_none_or(|a| label(&a, self.index) != self.name)
        {
            return;
        }
        let l = (self.point.y as isize) << 16 | self.point.x as isize;
        let (down, up, button) = if right {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, 2)
        } else {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, 1)
        };
        PostMessageW(self.toolbar, WM_MOUSEMOVE, 0, l);
        PostMessageW(
            self.toolbar,
            if double { WM_LBUTTONDBLCLK } else { down },
            button,
            l,
        );
        PostMessageW(self.toolbar, up, 0, l);
    }
}
fn cache_matches(old: &str, current: &str, same_slot: bool) -> bool {
    if old.is_empty() || current.is_empty() {
        return same_slot && old == current;
    }
    old == current
}
#[test]
fn cache_rejects_replaced_icons() {
    assert!(!cache_matches("WeChat", "QQ", true));
    assert!(cache_matches("WeChat", "WeChat", false));
    assert!(!cache_matches("", "", false));
}
pub unsafe fn incomplete(items: &[Item], cached: &[Item]) -> bool {
    if items.is_empty() {
        return true;
    }
    let mut checked = std::collections::HashSet::new();
    cached.iter().chain(items).any(|entry| {
        checked.insert(entry.toolbar)
            && IsWindow(entry.toolbar) != 0
            && count(entry.toolbar) > items.iter().filter(|x| x.toolbar == entry.toolbar).count()
    })
}

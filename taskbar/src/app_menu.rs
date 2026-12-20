//! Native popup for one Dock app. Keep Dock preferences out of this menu.
use super::*;
use tiny_skia::{FilterQuality, PixmapMut, PixmapPaint, Transform};

const LAUNCH: usize = 1;
const PIN: usize = 2;
const CLOSE: usize = 3;
const FIRST_WINDOW: usize = 10;

fn literal(s: &str) -> Vec<u16> {
    apps::wide(
        s.replace('&', "&&")
            .replace(['\t', '\r', '\n'], " ")
            .as_ref(),
    )
}

unsafe fn bitmap(owner: HWND, image: &tiny_skia::Pixmap) -> Option<surface::Surface> {
    let side = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(owner)).max(16);
    let mut bmp = surface::Surface::new(side, side)?;
    bmp.bytes().fill(0);
    let mut p = PixmapMut::from_bytes(bmp.bytes(), side as _, side as _)?;
    let k = side as f32 / image.width() as f32;
    p.draw_pixmap(
        0,
        0,
        image.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        },
        Transform::from_scale(k, k),
        None,
    );
    Some(bmp)
}

impl State {
    pub unsafe fn app_menu(&mut self, owner: HWND, index: usize) {
        let Some(app) = self.apps.list.get(index) else {
            return;
        };
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let path = app.path.clone();
        let en = self.english;
        let label = |zh, eng| if en { eng } else { zh };
        let name = tooltip::display_name(&path, en);
        let mut windows = Vec::new();
        if let Some(group) = self.apps.groups.get(&path) {
            for &hwnd in group {
                let mut pid = 0;
                if GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
                    continue;
                }
                let mut buf = [0u16; 256];
                let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as _);
                let mut title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                if title.is_empty() {
                    title.clone_from(&name);
                }
                if title.chars().count() > 48 {
                    title = title.chars().take(47).collect();
                    title.push('…');
                }
                AppendMenuW(
                    menu,
                    MF_STRING,
                    FIRST_WINDOW + windows.len(),
                    literal(&title).as_ptr(),
                );
                windows.push((hwnd, pid));
            }
        }
        if !windows.is_empty() {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        AppendMenuW(menu, MF_STRING, LAUNCH, literal(&name).as_ptr());
        let mut icon = self
            .apps
            .icons
            .get(&path)
            .and_then(|img| bitmap(owner, img));
        if let Some(icon) = &mut icon {
            let info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as _,
                fMask: MIIM_BITMAP,
                hbmpItem: icon.menu_bitmap(),
                ..Default::default()
            };
            SetMenuItemInfoW(menu, LAUNCH as _, 0, &info);
        }
        let pinned = index < self.apps.pins.len();
        AppendMenuW(
            menu,
            MF_STRING,
            PIN,
            if pinned {
                label(w!("从 Dock 取消固定"), w!("Unpin from Dock"))
            } else {
                label(w!("固定到 Dock"), w!("Pin to Dock"))
            },
        );
        if !windows.is_empty() {
            AppendMenuW(
                menu,
                MF_STRING,
                CLOSE,
                if windows.len() > 1 {
                    label(w!("关闭所有窗口"), w!("Close all windows"))
                } else {
                    label(w!("关闭窗口"), w!("Close window"))
                },
            );
        }
        let mut r = RECT::default();
        GetWindowRect(owner, &mut r);
        let x = r.left
            + draw::margin(self.unit)
            + self.unit / 4
            + (index as i32 - self.offset + 1) * self.unit
            + self.unit / 2;
        SetForegroundWindow(owner);
        let action = TrackPopupMenu(
            menu,
            TPM_BOTTOMALIGN | TPM_CENTERALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            r.top,
            0,
            owner,
            null(),
        ) as usize;
        DestroyMenu(menu);
        PostMessageW(owner, WM_NULL, 0, 0);
        // A window may have closed during TrackPopupMenu's nested message loop.
        let current = |(wnd, pid): (HWND, u32)| {
            let mut now = 0;
            GetWindowThreadProcessId(wnd, &mut now) != 0 && now == pid
        };
        match action {
            LAUNCH => {
                ShellExecuteW(
                    owner,
                    null(),
                    apps::wide(path.as_os_str()).as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                );
            }
            PIN => {
                if pinned {
                    self.apps.pins.remove(index);
                    self.apps.save();
                } else {
                    self.apps.pin(path, self.apps.pins.len());
                }
                self.refresh(owner);
            }
            CLOSE => {
                for (wnd, _) in windows.into_iter().filter(|w| current(*w)) {
                    PostMessageW(wnd, WM_SYSCOMMAND, SC_CLOSE as _, 0);
                }
            }
            id if id >= FIRST_WINDOW => {
                if let Some((wnd, _)) = windows
                    .get(id - FIRST_WINDOW)
                    .copied()
                    .filter(|w| current(*w))
                {
                    if IsIconic(wnd) != 0 {
                        ShowWindowAsync(wnd, SW_RESTORE);
                    }
                    SetForegroundWindow(wnd);
                }
            }
            _ => {}
        }
    }
}

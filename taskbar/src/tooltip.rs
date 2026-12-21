use super::*;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::*;
pub const TIMER: usize = 12;
#[derive(Default)]
pub struct Tip(Option<HWND>);
impl Drop for Tip {
    fn drop(&mut self) {
        if let Some(hwnd) = self.0 {
            unsafe {
                DestroyWindow(hwnd);
            }
        }
    }
}
impl Tip {
    pub unsafe fn cancel(&mut self, owner: HWND) {
        KillTimer(owner, TIMER);
        if let Some(h) = self.0 {
            ShowWindow(h, SW_HIDE);
        }
    }
    pub(crate) unsafe fn show(
        &mut self,
        owner: HWND,
        title: &str,
        center: i32,
        top: i32,
        palette: style::Palette,
    ) {
        let h = *self.0.get_or_insert_with(|| {
            CreateWindowExW(
                WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Boom Dock Tooltip"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        });
        if h.is_null() {
            return;
        }
        let scale = GetDpiForWindow(owner) as i32;
        let pad = (10 * scale / 96).max(6);
        let mut buf = apps::wide(title.as_ref());
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER | DT_CENTER;
        let dc = GetDC(owner);
        let font = CreateFontW(
            -13 * scale / 96,
            0,
            0,
            0,
            FW_NORMAL as _,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            ANTIALIASED_QUALITY as _,
            0,
            w!("Microsoft YaHei UI"),
        );
        let old = SelectObject(dc, font);
        let mut rect = RECT::default();
        DrawTextW(dc, buf.as_mut_ptr(), -1, &mut rect, flags | DT_CALCRECT);
        SelectObject(dc, old);
        ReleaseDC(owner, dc);
        let w = rect.right.min(330 * scale / 96) + 2 * pad;
        let height = rect.bottom + pad;
        if let Some(mut image) = surface::Surface::new(w, height) {
            let mut p =
                tiny_skia::PixmapMut::from_bytes(image.bytes(), w as _, height as _).unwrap();
            let bounds = draw::rounded(
                0.5,
                0.5,
                w as f32 - 1.,
                height as f32 - 1.,
                pad as f32 * 0.82,
            );
            draw::fill(&mut p, &bounds, draw::color(palette.middle, 254));
            draw::edge(&mut p, &bounds, draw::color(palette.ink, 60), 1.);
            let dc = image.dc;
            let old = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, style::bgr(palette.ink));
            DrawTextW(
                dc,
                buf.as_mut_ptr(),
                -1,
                &mut RECT {
                    left: pad,
                    top: 0,
                    right: w - pad,
                    bottom: height,
                },
                flags | DT_END_ELLIPSIS,
            );
            GdiFlush();
            SelectObject(dc, old);
            let bytes = image.bytes();
            for y in pad / 2..height - pad / 2 {
                for a in bytes[((y * w + pad) * 4 + 3) as usize..((y * w + w - pad) * 4) as usize]
                    .iter_mut()
                    .step_by(4)
                {
                    *a = 255;
                }
            }
            let x = (center - w / 2).clamp(0, (GetSystemMetrics(SM_CXSCREEN) - w).max(0));
            image.show(h);
            SetWindowPos(
                h,
                HWND_TOPMOST,
                x,
                (top - height + pad / 2).max(0),
                w,
                height,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
        }
        DeleteObject(font);
    }
}
impl State {
    pub unsafe fn tooltip(&mut self, h: HWND) {
        KillTimer(h, TIMER);
        if !self.settings.tips
            || self.hover == -1
            || self.drag >= 0
            || self.panel.is_some()
            || self.slide.hiding()
        {
            return;
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt) == 0
            || ScreenToClient(h, &mut pt) == 0
            || !self.inside(pt.x, pt.y)
            || self.hit(pt.x) != self.hover
        {
            return;
        }
        let text = match self.hover {
            0 => if self.english { "Start" } else { "开始" }.to_owned(),
            draw::MORE => if self.english {
                "More apps"
            } else {
                "更多应用"
            }
            .to_owned(),
            draw::TRAY => if self.english {
                "Notification area"
            } else {
                "通知区域"
            }
            .to_owned(),
            i => {
                let Some(app) = self.apps.list.get((i - 2) as usize) else {
                    return;
                };
                display_name(&app.path, self.english)
            }
        };
        let mut r = RECT::default();
        GetWindowRect(h, &mut r);
        let u = self.unit;
        let base = draw::margin(u) + u / 4;
        let center = r.left + base + (pt.x - base) / u * u + u / 2;
        if self.hover >= 2 {
            if let Some(picker) =
                window_picker::Picker::new(&self.apps, (self.hover - 2) as usize, center, &text)
            {
                self.show_picker(h, picker);
                return;
            }
        }
        self.tip.show(h, &text, center, r.top, self.palette);
    }
}
pub(crate) fn display_name(path: &Path, en: bool) -> String {
    if path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("explorer.exe"))
    {
        return if en {
            "File Explorer"
        } else {
            "文件资源管理器"
        }
        .to_string();
    }
    let ext = path.extension().unwrap_or_default();
    let exe = ext.eq_ignore_ascii_case("exe");
    if exe {
        if let Some(name) = unsafe { description(path) } {
            return name;
        }
    }
    (if exe || ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url") {
        path.file_stem()
    } else {
        path.file_name()
    })
    .unwrap_or_default()
    .to_string_lossy()
    .into_owned()
}
// Read only the hovered executable's localized file description.
unsafe fn description(path: &Path) -> Option<String> {
    let file = apps::wide(path.as_os_str());
    let len = GetFileVersionInfoSizeW(file.as_ptr(), null_mut());
    if !(1..=2_000_000).contains(&len) {
        return None;
    }
    let mut data = vec![0u32; len.div_ceil(4) as usize];
    if GetFileVersionInfoW(file.as_ptr(), 0, len, data.as_mut_ptr().cast()) == 0 {
        return None;
    }
    let mut ptr = null_mut();
    let mut size = 0;
    if VerQueryValueW(
        data.as_ptr().cast(),
        w!("\\VarFileInfo\\Translation"),
        &mut ptr,
        &mut size,
    ) == 0
        || size < 4
        || ptr.is_null()
    {
        return None;
    }
    let code = ptr.cast::<u16>();
    let query = format!(
        "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
        *code,
        *code.add(1)
    );
    if VerQueryValueW(
        data.as_ptr().cast(),
        apps::wide(query.as_ref()).as_ptr(),
        &mut ptr,
        &mut size,
    ) == 0
        || ptr.is_null()
        || !(2..=512).contains(&size)
    {
        return None;
    }
    let name = String::from_utf16_lossy(std::slice::from_raw_parts(
        ptr.cast::<u16>(),
        size as usize - 1,
    ));
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}
#[test]
fn names_do_not_use_window_titles() {
    assert_eq!(
        display_name(Path::new("Visual Studio Code.lnk"), false),
        "Visual Studio Code"
    );
    assert_eq!(
        display_name(Path::new("explorer.exe"), false),
        "文件资源管理器"
    );
    assert_eq!(display_name(Path::new("notes.txt"), true), "notes.txt");
}

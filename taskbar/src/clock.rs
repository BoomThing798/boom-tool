use super::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

pub struct Clock(pub HWND, bool);
impl Drop for Clock {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Clock {
    pub unsafe fn new(preview: bool) -> Self {
        Self(
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Boom Desktop Clock"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ),
            preview,
        )
    }
    // Render antialiased white glyphs to a premultiplied alpha bitmap. All pointer events
    // pass through the entire window, including text, to Explorer.
    pub unsafe fn update(
        &self,
        owner: HWND,
        settings: &settings::Settings,
        english: bool,
    ) -> Option<RECT> {
        KillTimer(owner, 4);
        if self.0.is_null() {
            return None;
        }
        if !settings.clock {
            ShowWindow(self.0, SW_HIDE);
            return None;
        }
        let mut t = SYSTEMTIME::default();
        GetLocalTime(&mut t);
        SetTimer(
            owner,
            4,
            60020 - (t.wSecond as u32 * 1000 + t.wMilliseconds as u32),
            None,
        );
        let time = format!("{:02}:{:02}", t.wHour, t.wMinute);
        let date = if english {
            let day = [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ][t.wDayOfWeek as usize];
            format!("{:02}/{:02}   {day}", t.wMonth, t.wDay)
        } else {
            let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize];
            format!("{}月{}日  星期{day}", t.wMonth, t.wDay)
        };
        let font = (settings.font * GetDpiForWindow(owner) as i32 / 96)
            .min(GetSystemMetrics(SM_CYSCREEN) / 6)
            .max(32);
        let width = font * 3;
        let height = font * 8 / 5;
        let dst = POINT {
            x: (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            y: GetSystemMetrics(SM_CYSCREEN) / 14,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as _,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
        pixels.fill(0);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0xffffff);
        for (text, size, y, face) in [
            (time, font, 0, w!("Segoe UI Light")),
            (
                date,
                font / 4,
                font * 6 / 5,
                if english {
                    w!("Segoe UI")
                } else {
                    w!("Microsoft YaHei UI")
                },
            ),
        ] {
            let f = CreateFontW(
                -size,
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
                face,
            );
            let prev = SelectObject(dc, f);
            let mut r = RECT {
                left: 0,
                top: y,
                right: width,
                bottom: height,
            };
            let mut buf = apps::wide(text.as_ref());
            DrawTextW(
                dc,
                buf.as_mut_ptr(),
                -1,
                &mut r,
                DT_CENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, prev);
            DeleteObject(f);
        }
        GdiFlush();
        // A small downwards shadow preserves legibility on light wallpaper.
        for i in (0..pixels.len()).rev() {
            let a = pixels[i] & 255;
            let shade = if i >= width as usize * 2 {
                (pixels[i - width as usize * 2] & 255) * (255 - a) / 600
            } else {
                0
            };
            pixels[i] = ((a + shade) << 24) | (a * 0x010101);
        }
        let ok = UpdateLayeredWindow(
            self.0,
            null_mut(),
            &dst,
            &SIZE {
                cx: width,
                cy: height,
            },
            dc,
            &POINT::default(),
            0,
            &BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as _,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as _,
            },
            ULW_ALPHA,
        );
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        if ok == 0 {
            return None;
        }
        SetWindowPos(
            self.0,
            if self.1 { HWND_TOPMOST } else { HWND_BOTTOM },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        Some(RECT {
            left: dst.x,
            top: dst.y,
            right: dst.x + width,
            bottom: dst.y + height,
        })
    }
}

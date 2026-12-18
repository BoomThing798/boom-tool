//! 独立的鼠标穿透层。只在拖动开始时上传一次图标，后续移动只修改窗口坐标。
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, SIZE},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

pub struct Preview(HWND);
impl Drop for Preview {
    fn drop(&mut self) {
        // 窗口属于当前 UI 线程，销毁发生在松手、取消或源格子关闭时。
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Preview {
    pub fn new(icon: &slint::Image, scale: f32) -> Option<Self> {
        let pixels = icon.to_rgba8_premultiplied()?;
        let (w, h) = (pixels.width(), pixels.height());
        if w == 0 || h == 0 {
            return None;
        }
        let side = (32. * scale).round().clamp(16., 128.) as u32;
        let source = image::RgbaImage::from_raw(w, h, pixels.as_bytes().to_vec())?;
        let mut scaled =
            image::imageops::resize(&source, side, side, image::imageops::FilterType::Triangle);
        for pixel in scaled.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        let size = SIZE {
            cx: side as i32,
            cy: side as i32,
        };
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size.cx;
        info.bmiHeader.biHeight = -size.cy;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        // SAFETY: 使用系统 STATIC 窗口类，无输入、无激活。DIB 为顶向下的预乘 BGRA。
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                size.cx,
                size.cy,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let preview = Self(hwnd);
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 210,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ok = if bits.is_null() {
                false
            } else {
                std::ptr::copy_nonoverlapping(
                    scaled.as_raw().as_ptr(),
                    bits.cast(),
                    scaled.as_raw().len(),
                );
                UpdateLayeredWindow(
                    hwnd,
                    null_mut(),
                    null(),
                    &size,
                    dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ) != 0
            };
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ok.then_some(preview)
        }
    }
    pub fn follow(&self, (x, y): (i32, i32)) {
        unsafe {
            SetWindowPos(
                self.0,
                null_mut(),
                x + 9,
                y + 9,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
    }
}

//! A reusable top-down BGRA buffer. GDI, the vector painter and the compositor
//! share the same premultiplied byte order (see draw::color).
use super::*;
use tiny_skia::Pixmap;

pub struct Surface {
    pub(crate) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    size: SIZE,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}
impl Surface {
    pub unsafe fn new(width: i32, height: i32) -> Option<Self> {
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
        Some(Self {
            dc,
            bmp,
            old,
            bits: bits.cast(),
            size: SIZE {
                cx: width,
                cy: height,
            },
        })
    }
    pub fn bytes(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(
                self.bits,
                self.size.cx as usize * self.size.cy as usize * 4,
            )
        }
    }
    // User32 selects menu artwork into its own DC. A bitmap can only be
    // selected into one DC at a time. The surface still owns its lifetime.
    pub unsafe fn menu_bitmap(&mut self) -> HBITMAP {
        if !self.old.is_null() {
            SelectObject(self.dc, self.old);
            self.old = null_mut();
        }
        self.bmp
    }
    pub unsafe fn show(&self, hwnd: HWND) -> bool {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as _,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as _,
        };
        UpdateLayeredWindow(
            hwnd,
            null_mut(),
            null(),
            &self.size,
            self.dc,
            &POINT::default(),
            0,
            &blend,
            ULW_ALPHA,
        ) != 0
    }
}
pub unsafe fn load_icon(path: &std::path::Path) -> Option<Pixmap> {
    use windows::Win32::UI::{Controls::IImageList, Shell::SHGetImageList};
    let mut info = SHFILEINFOW::default();
    let result = SHGetFileInfoW(
        apps::wide(path.as_os_str()).as_ptr(),
        0,
        &mut info,
        size_of::<SHFILEINFOW>() as _,
        SHGFI_SYSICONINDEX | SHGFI_ICON | SHGFI_LARGEICON,
    );
    let fallback = apps::Icon(info.hIcon);
    if result != 0 {
        if let Ok(list) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
            if let Ok(h) = list.GetIcon(info.iIcon, 1) {
                let icon = apps::Icon(h.0);
                let mut w = 0;
                let mut h = 0;
                if list.GetIconSize(&mut w, &mut h).is_ok() && w == h && (32..=256).contains(&w) {
                    if let Some(image) = raster(icon.0, w) {
                        return Some(image);
                    }
                }
            }
        }
    }
    raster(fallback.0, GetSystemMetrics(SM_CXICON).max(32))
}
// Recover alpha from two mattes. This also handles legacy monochrome masks
// where DrawIconEx does not populate the alpha channel.
unsafe fn raster(icon: HICON, n: i32) -> Option<Pixmap> {
    if icon.is_null() {
        return None;
    }
    let mut surface = Surface::new(n, n)?;
    let mut image = Pixmap::new(n as _, n as _)?;
    surface.bytes().fill(0);
    if DrawIconEx(surface.dc, 0, 0, icon, n, n, 0, null_mut(), DI_NORMAL) == 0 {
        return None;
    }
    GdiFlush();
    image.data_mut().copy_from_slice(surface.bytes());
    surface.bytes().fill(255);
    if DrawIconEx(surface.dc, 0, 0, icon, n, n, 0, null_mut(), DI_NORMAL) == 0 {
        return None;
    }
    GdiFlush();
    for (pixel, white) in image
        .data_mut()
        .chunks_exact_mut(4)
        .zip(surface.bytes().chunks_exact(4))
    {
        pixel[3] = (255 - white[0].saturating_sub(pixel[0]))
            .max(pixel[0])
            .max(pixel[1])
            .max(pixel[2]);
    }
    Some(image)
}

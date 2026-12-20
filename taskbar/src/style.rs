use super::*;
use windows_sys::Win32::{System::Registry::*, UI::Controls::Dialogs::*};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub top: u32,
    pub middle: u32,
    pub bottom: u32,
    pub ink: u32,
    pub accent: u32,
}
pub const DARK: Palette = Palette {
    top: 0x35465f,
    middle: 0x25354e,
    bottom: 0x16243b,
    ink: 0xf5fbff,
    accent: 0x46e6ff,
};
const LIGHT: Palette = Palette {
    top: 0xffffff,
    middle: 0xf1f6ff,
    bottom: 0xd7e2f1,
    ink: 0x162337,
    accent: 0x0064cc,
};
fn mix(rgb: u32, target: u32) -> u32 {
    let mut value = 0;
    for shift in [0, 8, 16] {
        let v = (rgb >> shift) & 255;
        value |= ((v * 7 + target) / 8) << shift;
    }
    value
}
fn system_light() -> bool {
    let mut value = 0u32;
    let mut len = 4;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut len,
        ) == 0
            && value != 0
    }
}
pub fn palette(style: u8, rgb: u32) -> Palette {
    match style {
        0 if system_light() => LIGHT,
        2 => LIGHT,
        3 => {
            let luma = (rgb >> 16) * 299 + ((rgb >> 8) & 255) * 587 + (rgb & 255) * 114;
            let contrast = if luma > 145000 { LIGHT } else { DARK };
            Palette {
                top: mix(rgb, 255),
                middle: rgb,
                bottom: mix(rgb, 0),
                ..contrast
            }
        }
        _ => DARK,
    }
}
pub fn bgr(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}
pub unsafe fn pick(owner: HWND, current: u32) -> Option<u32> {
    let mut colors = [0x00ffffff; 16];
    let mut dialog = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as _,
        hwndOwner: owner,
        rgbResult: bgr(current),
        lpCustColors: colors.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    (ChooseColorW(&mut dialog) != 0).then(|| bgr(dialog.rgbResult))
}
#[test]
fn custom_contrast() {
    assert_eq!(palette(3, 0xffffff).ink, LIGHT.ink);
    assert_eq!(palette(3, 0x101010).ink, DARK.ink);
    assert_eq!(bgr(bgr(0x1d2345)), 0x1d2345);
}

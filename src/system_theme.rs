//! 只读取 Windows 应用主题。缺失、读取失败或值不规范时使用浅色。

#[cfg(any(windows, test))]
fn parse_dark(value: Option<&[u8]>) -> bool {
    // AppsUseLightTheme 仅在值为完整的 DWORD 0 时表示深色。
    matches!(value, Some([0, 0, 0, 0]))
}

#[cfg(windows)]
pub fn dark() -> bool {
    use windows_sys::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW},
        },
        core::w,
    };

    let mut data = [0u8; 4];
    let mut size = data.len() as u32;
    let mut kind = 0;
    // SAFETY: 两个只读名称均以 NUL 结尾，缓冲区容量以字节传入。
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    result == ERROR_SUCCESS && kind == REG_DWORD && parse_dark(data.get(..size as usize))
}

#[cfg(not(windows))]
pub fn dark() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::parse_dark;

    #[test]
    fn only_zero_dword_selects_dark_mode() {
        assert!(parse_dark(Some(&0u32.to_le_bytes())));
        assert!(!parse_dark(Some(&1u32.to_le_bytes())));
        assert!(!parse_dark(Some(&2u32.to_le_bytes())));
        assert!(!parse_dark(None));
        assert!(!parse_dark(Some(&[0; 3])));
        assert!(!parse_dark(Some(&[0; 5])));
    }
}

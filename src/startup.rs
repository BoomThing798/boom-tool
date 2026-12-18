//! 只有用户明确修改“登录时启动”时才写入。独立数据目录不访问真实注册表。
#[cfg(any(windows, test))]
use std::path::Path;

#[cfg(any(windows, test))]
const CONFLICT: &str = "当前用户已有同名的“Boom 桌面”启动项，无法确认属于本应用，已保留原设置。";

#[cfg(any(windows, test))]
fn command(exe: &Path) -> Result<String, String> {
    let path = exe.to_str().ok_or("无法无损读取程序路径")?;
    if !exe.is_absolute() || path.contains('"') || path.chars().any(char::is_control) {
        return Err("登录启动需要有效的程序绝对路径".into());
    }
    let value = format!("\"{path}\" --boom-tool-login");
    if value.encode_utf16().count() >= 260 {
        return Err("登录启动命令过长，请将程序移至较短的目录后重新开启".into());
    }
    Ok(value)
}

// 只有专用启动参数和程序名同时匹配时才接管旧路径，其他值一律不写入、不删除。
#[cfg(any(windows, test))]
fn owned(existing: Option<&str>, current: &Path) -> Result<bool, String> {
    let Some(value) = existing else {
        return Ok(false);
    };
    let path = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix("\" --boom-tool-login"))
        .map(Path::new)
        .ok_or(CONFLICT)?;
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(CONFLICT)?;
    let same_name = current
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(name));
    let standard_name = ["Boom桌面.exe", "boom-tool.exe"]
        .iter()
        .any(|n| n.eq_ignore_ascii_case(name));
    if (!same_name && !standard_name) || command(path).as_deref() != Ok(value) {
        return Err(CONFLICT.into());
    }
    Ok(true)
}

#[cfg(windows)]
mod registry {
    use super::{CONFLICT, command, owned};
    use std::{
        env, io,
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Win32::{
            Foundation::{
                ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
            },
            System::Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
                REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW,
                RegQueryValueExW, RegSetValueExW,
            },
        },
        core::{PCWSTR, w},
    };

    const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const NAME: PCWSTR = w!("Boom 桌面");

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: Key 只持有成功打开的非预定义注册表句柄。
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn check(code: u32, action: &str) -> Result<(), String> {
        if code == ERROR_SUCCESS {
            return Ok(());
        }
        Err(format!(
            "无法{action}当前用户的登录启动项（{}）",
            io::Error::from_raw_os_error(code as i32)
        ))
    }

    impl Key {
        // None 仅查询，Some(true) 允许在缺失时创建 Run，关闭时不创建任何项。
        fn open(change: Option<bool>) -> Result<Option<Self>, String> {
            let access = KEY_QUERY_VALUE | if change.is_some() { KEY_SET_VALUE } else { 0 };
            let mut handle = null_mut();
            // SAFETY: 固定的 UTF-16 子键名，输出句柄仅在返回成功时交给 Key。
            let code = unsafe {
                if change == Some(true) {
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        RUN,
                        0,
                        null(),
                        REG_OPTION_NON_VOLATILE,
                        access,
                        null(),
                        &mut handle,
                        null_mut(),
                    )
                } else {
                    RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, access, &mut handle)
                }
            };
            if change != Some(true) && matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                return Ok(None);
            }
            check(code, "打开")?;
            Ok(Some(Self(handle)))
        }

        fn read(&self) -> Result<Option<String>, String> {
            let mut words = [0u16; 260];
            let mut bytes = size_of_val(&words) as u32;
            let mut kind = 0;
            // SAFETY: 缓冲区按 UTF-16 对齐，传入的是实际字节容量。
            let result = unsafe {
                RegQueryValueExW(
                    self.0,
                    NAME,
                    null(),
                    &mut kind,
                    words.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            match result {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => return Err(CONFLICT.into()),
                code => check(code, "读取")?,
            }
            if kind != REG_SZ || bytes < 2 || !bytes.is_multiple_of(2) {
                return Err(CONFLICT.into());
            }
            let data = &words[..bytes as usize / 2];
            let text = data.strip_suffix(&[0]).ok_or(CONFLICT)?;
            String::from_utf16(text)
                .map(Some)
                .map_err(|_| CONFLICT.to_owned())
        }

        fn apply(&self, value: Option<&str>) -> Result<(), String> {
            let result = if let Some(value) = value {
                let words: Vec<_> = value.encode_utf16().chain([0]).collect();
                // SAFETY: 仅写入本应用的 REG_SZ，长度包含终止符。
                unsafe {
                    RegSetValueExW(
                        self.0,
                        NAME,
                        0,
                        REG_SZ,
                        words.as_ptr().cast(),
                        size_of_val(words.as_slice()) as u32,
                    )
                }
            } else {
                // SAFETY: 删除前已检查同名值归属，绝不删除整个 Run 键。
                unsafe { RegDeleteValueW(self.0, NAME) }
            };
            check(result, "修改")?;
            if self.read()?.as_deref() != value {
                return Err("登录启动项读回校验失败，请检查 Windows 启动设置".into());
            }
            Ok(())
        }
    }

    pub(super) fn configure(change: Option<bool>) -> Result<bool, String> {
        let exe = env::current_exe().map_err(|e| format!("无法获取 Boom 桌面的程序路径（{e}）"))?;
        let Some(key) = Key::open(change)? else {
            return Ok(false);
        };
        let current = key.read()?;
        let active = owned(current.as_deref(), &exe)?;
        let Some(enable) = change else {
            return Ok(active);
        };
        let desired = if enable { Some(command(&exe)?) } else { None };
        if current != desired {
            key.apply(desired.as_deref())?;
        }
        Ok(enable)
    }
}

pub fn enabled() -> Result<bool, String> {
    if std::env::var_os("BOOM_TOOL_DATA_DIR").is_some() {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        registry::configure(None)
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

pub fn set(enabled: bool) -> Result<(), String> {
    if std::env::var_os("BOOM_TOOL_DATA_DIR").is_some() {
        return Err("独立数据目录模式下不能修改 Windows 登录启动项".into());
    }
    #[cfg(windows)]
    {
        registry::configure(Some(enabled)).map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("登录启动仅支持 Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_unicode_and_spaces_and_recognizes_previous_app_location() {
        let base = Path::new(if cfg!(windows) { "D:/" } else { "/" });
        let old = base.join("旧目录 有空格").join("Boom桌面.exe");
        let new = base.join("工具").join("Boom桌面.exe");
        let value = command(&old).unwrap();
        assert_eq!(value, format!("\"{}\" --boom-tool-login", old.display()));
        assert_eq!(owned(Some(&value), &old), Ok(true));
        assert_eq!(owned(Some(&value), &new), Ok(true));
        assert_eq!(owned(None, &new), Ok(false));
    }

    #[test]
    fn rejects_foreign_or_ambiguous_run_values() {
        let base = Path::new(if cfg!(windows) { "D:/" } else { "/" });
        let current = base.join("Boom桌面.exe");
        let valid = command(&current).unwrap();
        for other in [
            command(&base.join("other.exe")).unwrap(),
            format!("\"{}\"", current.display()),
            format!("{valid} --quit"),
            format!("\"other.exe\" \"{}\" --boom-tool-login", current.display()),
            "\"Boom桌面.exe\" --boom-tool-login".into(),
            "unrelated".into(),
        ] {
            assert_eq!(owned(Some(&other), &current), Err(CONFLICT.to_owned()));
        }
        assert!(command(&base.join("很长".repeat(140)).join("Boom桌面.exe")).is_err());
    }
}

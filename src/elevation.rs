//! Keep the entry point launchable by the previous updater and the login
//! startup entry. Request elevation before creating any UI, lock or worker.
use std::{env, ffi::OsStr, os::windows::ffi::OsStrExt};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_CANCELLED, GetLastError},
        UI::{
            Shell::{
                IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::w,
};

fn forwarded(args: impl Iterator<Item = impl AsRef<OsStr>>) -> Option<String> {
    let mut options = String::from("--boom-elevated");
    for arg in args {
        let Some(arg) = arg.as_ref().to_str() else {
            continue;
        };
        match arg {
            "--standard" | "--check-desktop" | "--boom-elevated" => return None,
            "--quit" | "--manage" | "--boom-tool-login" => (),
            _ if arg
                .strip_prefix("--after-update=")
                .is_some_and(|id| id.parse::<u32>().is_ok()) =>
            {
                ()
            }
            _ => continue,
        }
        options.push(' ');
        options.push_str(arg);
    }
    Some(options)
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

pub fn handoff() -> Result<bool, String> {
    let Some(args) = forwarded(env::args_os().skip(1)) else {
        return Ok(false);
    };
    // SAFETY: All UTF-16 strings remain alive through the synchronous shell call.
    unsafe {
        if IsUserAnAdmin() != 0 {
            return Ok(false);
        }
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let path = wide(exe.as_os_str());
        let dir = wide(exe.parent().ok_or("无法获取程序目录")?.as_os_str());
        let params = wide(OsStr::new(&args));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as _,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: path.as_ptr(),
            lpParameters: params.as_ptr(),
            lpDirectory: dir.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        if ShellExecuteExW(&mut info) != 0 {
            return Ok(true);
        }
        let error = GetLastError();
        if error == ERROR_CANCELLED {
            // No privilege change on cancellation. Keep update cleanup and
            // desktop recovery available to the original user.
            return Ok(false);
        }
        Err(format!(
            "无法请求管理员权限，可使用 --standard 启动 / Try --standard ({error})"
        ))
    }
}

#[test]
fn only_forward_recognized_arguments() {
    assert_eq!(
        forwarded(["--manage", "--after-update=42", "--unknown"].into_iter()).as_deref(),
        Some("--boom-elevated --manage --after-update=42")
    );
    for skip in ["--standard", "--check-desktop", "--boom-elevated"] {
        assert!(forwarded([skip].into_iter()).is_none());
    }
    assert_eq!(
        forwarded(["--after-update=2 --quit"].into_iter()).as_deref(),
        Some("--boom-elevated")
    );
}

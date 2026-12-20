//! Shared with the host. Persist the previous state before changing the shell.
use std::{fs, path::Path};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindowVisible, ShowWindowAsync, SW_HIDE, SW_SHOWNOACTIVATE,
};
fn tray() -> windows_sys::Win32::Foundation::HWND {
    unsafe { FindWindowW(windows_sys::w!("Shell_TrayWnd"), std::ptr::null()) }
}

fn request(msg: u32, value: u32) -> u32 {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as _,
        lParam: value as _,
        hWnd: tray(),
        ..Default::default()
    };
    unsafe { SHAppBarMessage(msg, &mut data) as u32 }
}

pub fn restore(dir: &Path) -> bool {
    let visible = dir.join("restore-visibility");
    if visible.exists() {
        let h = tray();
        if h.is_null() {
            return false;
        }
        unsafe {
            ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            for _ in 0..20 {
                if IsWindowVisible(h) != 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if IsWindowVisible(h) == 0 || fs::remove_file(visible).is_err() {
                return false;
            }
        }
    }
    restore_with(dir, request, || !tray().is_null())
}

fn restore_with(
    dir: &Path,
    mut send: impl FnMut(u32, u32) -> u32,
    ready: impl Fn() -> bool,
) -> bool {
    let file = dir.join("original-state");
    if !file.exists() {
        return true;
    }
    if !ready() {
        return false;
    }
    let Ok(bytes) = fs::read(&file) else {
        return false;
    };
    let [old] = bytes.as_slice() else {
        return false;
    };
    let state = send(ABM_GETSTATE, 0);
    let previous = *old as u32 & ABS_AUTOHIDE;
    if state & ABS_AUTOHIDE != previous {
        send(ABM_SETSTATE, state & !ABS_AUTOHIDE | previous);
        if send(ABM_GETSTATE, 0) & ABS_AUTOHIDE != previous {
            return false;
        }
    }
    fs::remove_file(file).is_ok()
}
// Hiding Shell_TrayWnd alone does not release its AppBar reservation.
// Keep the first snapshot across Explorer restarts until restore_with succeeds.
#[allow(dead_code)]
fn release_strip(dir: &Path, mut send: impl FnMut(u32, u32) -> u32) -> bool {
    let state = send(ABM_GETSTATE, 0);
    if state & ABS_AUTOHIDE != 0 {
        return true;
    }
    let file = dir.join("original-state");
    if !file.exists() && fs::write(&file, [(state & ABS_AUTOHIDE) as u8]).is_err() {
        return false;
    }
    send(ABM_SETSTATE, state | ABS_AUTOHIDE);
    send(ABM_GETSTATE, 0) & ABS_AUTOHIDE != 0
}
#[allow(dead_code)]
pub fn hide(dir: &Path) -> bool {
    if tray().is_null() {
        return false;
    }
    let marker = dir.join("restore-visibility");
    if unsafe { IsWindowVisible(tray()) } != 0
        && !marker.exists()
        && fs::write(&marker, b"1").is_err()
    {
        return false;
    }

    if !release_strip(dir, request) {
        return false;
    }
    if marker.exists() {
        suppress();
    }
    true
}
#[allow(dead_code)]
pub fn suppress() {
    unsafe {
        let h = tray();
        if !h.is_null() && IsWindowVisible(h) != 0 {
            ShowWindowAsync(h, SW_HIDE);
        }
    }
}
#[test]
fn release_only_changes_autohide_and_restores_original() {
    let dir = std::env::temp_dir().join(format!("boom-strip-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut state = ABS_ALWAYSONTOP;
    let mut shell = |op, value| {
        if op == ABM_SETSTATE {
            assert!(dir.join("original-state").exists());
            state = value;
        }
        state
    };
    assert!(release_strip(&dir, &mut shell));
    assert_eq!(shell(ABM_GETSTATE, 0), ABS_ALWAYSONTOP | ABS_AUTOHIDE);
    assert!(release_strip(&dir, &mut shell));
    assert!(restore_with(&dir, &mut shell, || true));
    assert_eq!(state, ABS_ALWAYSONTOP);
    assert!(release_strip(&dir, |_, _| ABS_AUTOHIDE));
    assert!(!dir.join("original-state").exists());
    fs::remove_dir(dir).unwrap();
}
#[test]
fn recover_legacy_autohide_and_retry_after_shell_failure() {
    let dir = std::env::temp_dir().join(format!("boom-shell-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("original-state");
    // Previous versions changed the global auto-hide preference.
    fs::write(&file, [ABS_ALWAYSONTOP as u8]).unwrap();
    let mut state = ABS_ALWAYSONTOP | ABS_AUTOHIDE;
    let mut shell = |op, value| {
        if op == ABM_SETSTATE {
            assert!(file.exists());
            state = value;
        }
        state
    };

    assert!(!restore_with(&dir, &mut shell, || false));
    assert!(!restore_with(&dir, |_, _| ABS_AUTOHIDE, || true));
    assert!(restore_with(&dir, &mut shell, || true));
    assert_eq!(state, ABS_ALWAYSONTOP);
    assert!(!file.exists());
    fs::remove_dir(dir).unwrap();
}

#[allow(dead_code)]
pub fn reveal() {
    unsafe {
        let h = tray();
        if !h.is_null() {
            ShowWindowAsync(h, SW_SHOWNOACTIVATE);
        }
    }
}
#[allow(dead_code)]
pub fn visible() -> bool {
    unsafe { IsWindowVisible(tray()) != 0 }
}

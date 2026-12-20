//! All Dock entry points use the same restore and retry policy.
use super::*;
use std::path::Path;

pub unsafe fn launch(owner: HWND, path: &Path, en: bool) {
    let result = ShellExecuteW(
        owner,
        null(),
        apps::wide(path.as_os_str()).as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    ) as isize;
    if result <= 32 {
        MessageBoxW(
            owner,
            if en {
                w!("Windows did not open the app. Check the shortcut or authorization prompt.")
            } else {
                w!("Windows 未打开应用，请检查快捷方式或授权提示。")
            },
            w!("Boom Desktop"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub unsafe fn activate(owner: HWND, window: HWND, path: &Path, en: bool) {
    if IsWindow(window) == 0 {
        return;
    }
    let minimized = IsIconic(window) != 0;
    let restoring = minimized && ShowWindowAsync(window, SW_RESTORE) != 0;
    let foreground = SetForegroundWindow(window) != 0;
    if restoring
        || (foreground && !minimized)
        || (IsIconic(window) == 0 && GetForegroundWindow() == window)
    {
        return;
    }
    if IsWindow(window) == 0 {
        return;
    }
    let name = tooltip::display_name(path, en);
    let msg = if en {
        format!("Windows could not bring {name} to the foreground. Open it again? This may start a second instance or request administrator permission.")
    } else {
        format!("Windows 未能切换到「{name}」。是否按原方式重新打开？可能会启动另一个实例或弹出管理员授权提示。")
    };
    if MessageBoxW(
        owner,
        apps::wide(msg.as_ref()).as_ptr(),
        w!("Boom Desktop"),
        MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND,
    ) == IDYES
    {
        launch(owner, path, en);
    }
}

//! Both entry points use the same fixed set of system commands.
use super::*;
use windows_sys::Win32::System::{
    Shutdown::{ExitWindowsEx, EWX_LOGOFF},
    SystemInformation::GetSystemDirectoryW,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    TaskManager,
    Management,
    Settings,
    SignOut,
    Power,
    Sleep,
    Shutdown,
    Restart,
}
pub const COMMANDS: [Command; 5] = [
    Command::TaskManager,
    Command::Management,
    Command::Settings,
    Command::SignOut,
    Command::Power,
];
pub const POWER_ACTIONS: [Command; 3] = [Command::Sleep, Command::Shutdown, Command::Restart];
pub const POWER_BASE: usize = 110;
pub const MENU_BASE: usize = 100;
impl Command {
    pub fn label(self, en: bool) -> &'static str {
        let (zh, english) = match self {
            Self::TaskManager => ("任务管理器", "Task Manager"),
            Self::Management => ("计算机管理", "Management"),
            Self::Settings => ("设置", "Settings"),
            Self::SignOut => ("注销", "Sign out"),
            Self::Power => ("电源", "Power"),
            Self::Sleep => ("睡眠", "Sleep"),
            Self::Shutdown => ("关机", "Shut down"),
            Self::Restart => ("重启", "Restart"),
        };
        if en {
            english
        } else {
            zh
        }
    }
    pub unsafe fn run(self, h: HWND, en: bool) {
        let success = match self {
            Self::Power => return,
            Self::Sleep | Self::Shutdown | Self::Restart => {
                let name = self.label(en);
                let message = if en {
                    format!("{name} now? Save your work first.")
                } else {
                    format!("确定要{name}吗？请先保存工作。")
                };
                if MessageBoxW(
                    h,
                    apps::wide(message.as_ref()).as_ptr(),
                    w!("Boom Desktop"),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
                ) != IDYES
                {
                    return;
                }
                if self == Self::Sleep {
                    windows_sys::Win32::System::Power::SetSuspendState(false, false, false)
                } else {
                    use std::os::windows::process::CommandExt;
                    system_file("shutdown.exe").is_some_and(|file| {
                        std::process::Command::new(file)
                            .args([if self == Self::Restart { "/r" } else { "/s" }, "/t", "0"])
                            .creation_flags(0x08000000)
                            .status()
                            .is_ok_and(|s| s.success())
                    })
                }
            }
            Self::SignOut => {
                let body = if en {
                    w!("Sign out of Windows? Open applications will close. Save your work first.")
                } else {
                    w!("确定注销当前 Windows 账户吗？打开的应用将关闭，请先保存工作。")
                };
                if MessageBoxW(
                    h,
                    body,
                    if en {
                        w!("Sign out of Windows")
                    } else {
                        w!("注销 Windows")
                    },
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
                ) != IDYES
                {
                    return;
                }
                ExitWindowsEx(EWX_LOGOFF, 0) != 0
            }
            Self::Settings => open(h, w!("ms-settings:")),
            Self::Management | Self::TaskManager => system_file(if self == Self::TaskManager {
                "Taskmgr.exe"
            } else {
                "compmgmt.msc"
            })
            .is_some_and(|target| open(h, apps::wide(target.as_os_str()).as_ptr())),
        };
        if !success {
            MessageBoxW(
                h,
                if en {
                    w!("Windows could not complete this action.")
                } else {
                    w!("Windows 未能完成此操作。")
                },
                w!("Boom Desktop"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
unsafe fn system_file(name: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut path = [0u16; 1024];
    let len = GetSystemDirectoryW(path.as_mut_ptr(), path.len() as _) as usize;
    (0 < len && len < path.len())
        .then(|| PathBuf::from(std::ffi::OsString::from_wide(&path[..len])).join(name))
}
unsafe fn open(h: HWND, target: *const u16) -> bool {
    ShellExecuteW(h, null(), target, null(), null(), SW_SHOWNORMAL) as isize > 32
}
pub unsafe fn append(menu: HMENU, en: bool, enabled: [bool; COMMANDS.len()]) {
    for (index, command) in COMMANDS.iter().enumerate() {
        if !enabled[index] {
            continue;
        }
        if *command == Command::Power {
            let sub = CreatePopupMenu();
            for (i, action) in POWER_ACTIONS.iter().enumerate() {
                AppendMenuW(
                    sub,
                    0,
                    POWER_BASE + i,
                    apps::wide(action.label(en).as_ref()).as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                sub as usize,
                apps::wide(command.label(en).as_ref()).as_ptr(),
            );
            continue;
        }
        AppendMenuW(
            menu,
            0,
            MENU_BASE + index,
            apps::wide(command.label(en).as_ref()).as_ptr(),
        );
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
}

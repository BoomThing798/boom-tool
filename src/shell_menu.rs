//! Windows Shell 负责构造和执行文件菜单，应用命令使用单独的 ID 范围。
use std::{path::Path, ptr::null};
use windows::{
    Win32::{
        Foundation::{HWND as Owner, LPARAM as L, LRESULT, WPARAM as W},
        UI::Shell::{
            BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IContextMenu2,
            IContextMenu3, IShellItem, SHCreateItemFromParsingName,
        },
    },
    core::{HSTRING, Interface, PCSTR},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const APP: u32 = 0x7000;
struct Menu(HMENU);
impl Menu {
    fn new() -> Result<Self, String> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            Err("无法创建系统菜单".into())
        } else {
            Ok(Self(handle))
        }
    }
    fn append(&self, flags: u32, id: usize, label: &str) -> Result<(), String> {
        let text = HSTRING::from(label);
        if unsafe { AppendMenuW(self.0, flags, id, text.as_ptr()) } == 0 {
            return Err("无法添加菜单项".into());
        }
        Ok(())
    }
}
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
struct Extensions(Option<IContextMenu3>, Option<IContextMenu2>);
// 仅在 TrackPopupMenu 的同步调用期间转发扩展菜单的延迟加载和自绘消息。
unsafe extern "system" fn forward(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    data: usize,
) -> isize {
    if matches!(msg, WM_INITMENUPOPUP | WM_MENUCHAR)
        || (wp == 0 && matches!(msg, WM_DRAWITEM | WM_MEASUREITEM))
    {
        let ext = unsafe { &*(data as *const Extensions) };
        if let Some(third) = &ext.0 {
            let mut result = LRESULT(0);
            if unsafe { third.HandleMenuMsg2(msg, W(wp), L(lp), Some(&mut result)) }.is_ok() {
                return result.0;
            }
        } else if let Some(second) = &ext.1
            && msg != WM_MENUCHAR
            && unsafe { second.HandleMenuMsg(msg, W(wp), L(lp)) }.is_ok()
        {
            return isize::from(msg != WM_INITMENUPOPUP);
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

fn build(path: &Path, starred: bool, managed: bool) -> Result<(IContextMenu, Menu), String> {
    let menu = Menu::new()?;
    let name = HSTRING::from(path);
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&name, None) }
        .map_err(|e| format!("找不到该项目，{e}"))?;
    let shell: IContextMenu = unsafe { item.BindToHandler(None, &BHID_SFUIObject) }
        .map_err(|e| format!("无法获取系统右键菜单，{e}"))?;
    unsafe {
        shell.QueryContextMenu(
            windows::Win32::UI::WindowsAndMessaging::HMENU(menu.0),
            0,
            1,
            APP - 1,
            CMF_NORMAL,
        )
    }
    .ok()
    .map_err(|e| format!("读取系统菜单失败，{e}"))?;
    let extra = Menu::new()?;
    extra.append(
        MF_STRING,
        (APP + 2) as usize,
        crate::i18n::choose("在资源管理器中显示", "Show in Explorer"),
    )?;
    extra.append(
        MF_STRING,
        (APP + 3) as usize,
        if starred {
            crate::i18n::choose("取消收藏", "Remove from favorites")
        } else {
            crate::i18n::choose("添加收藏", "Add to favorites")
        },
    )?;
    if managed {
        extra.append(
            MF_STRING,
            (APP + 4) as usize,
            crate::i18n::choose("移到其他格子…", "Move to another box…"),
        )?;
        extra.append(
            MF_STRING,
            (APP + 5) as usize,
            crate::i18n::choose("移回原位置", "Restore original location"),
        )?;
    }
    menu.append(MF_SEPARATOR, 0, "")?;
    menu.append(
        MF_POPUP,
        extra.0 as usize,
        crate::i18n::choose("Boom 桌面", "Boom Desktop"),
    )?;
    std::mem::forget(extra); // 父菜单接管子菜单的所有权。
    Ok((shell, menu))
}

pub fn show(hwnd: HWND, path: &Path, starred: bool, managed: bool) -> Result<Option<u32>, String> {
    let _com = crate::shell::Apartment::enter()?;
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return Ok(None);
    }
    let (shell, menu) = build(path, starred, managed)?;
    let ext = Extensions(shell.cast().ok(), shell.cast().ok());
    let key = (&raw const ext) as usize;
    // 只挂到应用自己的托盘窗口；返回前先卸载转发器，再释放 COM 接口。
    let cmd = unsafe {
        if SetWindowSubclass(hwnd, Some(forward), key, key) == 0 {
            return Err("系统菜单初始化失败".into());
        }
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        ) as u32;
        RemoveWindowSubclass(hwnd, Some(forward), key);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        cmd
    };
    if cmd == 0 {
        return Ok(None);
    }
    if cmd >= APP {
        return Ok(Some(cmd - APP));
    }
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd: Owner(hwnd),
        lpVerb: PCSTR((cmd - 1) as usize as *const u8),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    unsafe { shell.InvokeCommand(&info) }.map_err(|e| format!("系统菜单操作失败，{e}"))?;
    Ok(Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_menu_for_file_and_folder_preserves_shell_commands() {
        let _com = crate::shell::Apartment::enter().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("测试 文档.txt");
        std::fs::write(&file, b"test").unwrap();
        for path in [dir.path(), file.as_path()] {
            let (_shell, menu) = build(path, false, true).unwrap();
            unsafe {
                let n = GetMenuItemCount(menu.0);
                assert!(n > 3);
                assert!((0..n - 2).any(|i| (1..APP).contains(&GetMenuItemID(menu.0, i))));
                assert_eq!(GetMenuItemCount(GetSubMenu(menu.0, n - 1)), 4);
            }
        }
    }
}

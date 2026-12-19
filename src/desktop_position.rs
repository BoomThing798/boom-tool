//! 只查询指定桌面项。保存 IFolderView 的网格坐标，原样传回同一视图坐标系。
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, S_FALSE, S_OK},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IServiceProvider,
            },
            Variant::VARIANT,
        },
        UI::Shell::{
            CSIDL_DESKTOP, Common::ITEMIDLIST, FOLDERID_Desktop, FOLDERID_PublicDesktop,
            IFolderView, ILFindLastID, IShellBrowser, IShellFolder, IShellItem, IShellWindows,
            KF_FLAG_DEFAULT, SHCreateItemWithParent, SHGetKnownFolderPath, SID_STopLevelBrowser,
            SIGDN_FILESYSPATH, SVSI_NOTAKEFOCUS, SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH,
            ShellWindows,
        },
    },
    core::{HSTRING, Interface, PWSTR},
};

fn take_path(raw: PWSTR) -> Option<PathBuf> {
    if raw.is_null() {
        return None;
    }
    unsafe {
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        path.is_absolute().then_some(path)
    }
}

pub fn is_public(parent: &Path) -> bool {
    unsafe { SHGetKnownFolderPath(&FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, None) }
        .ok()
        .and_then(take_path)
        .is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(parent.as_os_str()))
}

pub fn roots() -> Vec<PathBuf> {
    [FOLDERID_Desktop, FOLDERID_PublicDesktop]
        .iter()
        .filter_map(|id| {
            unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
                .ok()
                .and_then(take_path)
        })
        .collect()
}

pub fn public() -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(&FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, None) }
        .ok()
        .and_then(take_path)
}

pub fn personal() -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }
        .ok()
        .and_then(take_path)
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Child(*mut ITEMIDLIST);
impl Drop for Child {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

pub(crate) struct Desktop {
    view: IFolderView,
    folder: IShellFolder,
    _apartment: Apartment, // 先释放接口，再平衡本次 COM 初始化。
}

impl Desktop {
    pub(crate) fn open() -> Option<Self> {
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return None;
            }
            let apartment = Apartment;
            let windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
            let mut hwnd = 0;
            let desktop = windows
                .FindWindowSW(
                    &VARIANT::from(CSIDL_DESKTOP as i32),
                    &VARIANT::default(),
                    SWC_DESKTOP,
                    &mut hwnd,
                    SWFO_NEEDDISPATCH,
                )
                .ok()?;
            let provider: IServiceProvider = desktop.cast().ok()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
            let view: IFolderView = browser.QueryActiveShellView().ok()?.cast().ok()?;
            let folder = view.GetFolder().ok()?;
            Some(Self {
                view,
                folder,
                _apartment: apartment,
            })
        }
    }

    pub(crate) fn position(&self, path: &Path) -> Option<(i32, i32)> {
        let (_, pt) = self.item(path)?;
        Some((pt.x, pt.y))
    }

    fn manual(&self) -> bool {
        // windows-rs 将 S_OK 和 S_FALSE 都映射到 Ok(())，这里必须区分。
        unsafe { (self.view.vtable().GetAutoArrange)(self.view.as_raw()) == S_FALSE }
    }

    fn item(&self, path: &Path) -> Option<(Child, POINT)> {
        // 在合并的桌面命名空间内直接解析叶名称，不枚举其他桌面图标。
        let name = HSTRING::from(path.file_name()?);
        let mut child = Child(null_mut());
        unsafe {
            self.folder
                .ParseDisplayName(HWND::default(), None, &name, None, &mut child.0, null_mut())
                .ok()?;
            if child.0.is_null() || ILFindLastID(child.0) != child.0 {
                return None;
            }
            // 个人和公共桌面可能同名。必须将 PIDL 反解成文件系统绝对路径再核对。
            let item: IShellItem = SHCreateItemWithParent(None, &self.folder, child.0).ok()?;
            let resolved = take_path(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?)?;
            if !resolved.as_os_str().eq_ignore_ascii_case(path.as_os_str()) {
                return None;
            }
            let mut pos = POINT::default();
            let hr = (self.view.vtable().GetItemPosition)(self.view.as_raw(), child.0, &mut pos);
            (hr == S_OK).then_some((child, pos))
        }
    }
}

pub fn capture(path: &Path) -> Option<(i32, i32)> {
    Desktop::open()?.position(path)
}

pub fn restore(items: &[(PathBuf, (i32, i32))]) {
    if items.is_empty() {
        return;
    }
    let Some(desktop) = Desktop::open() else {
        return;
    };
    // 退出时也要完成本次调用。等待 Shell 文件通知的总间隔为 250ms，不按项目累加。
    let mut pending: Vec<_> = items.iter().collect();
    for delay in [0, 35, 75, 140] {
        if pending.is_empty() || !desktop.manual() {
            break;
        }
        thread::sleep(Duration::from_millis(delay));
        let mut ready = Vec::new();
        let mut points = Vec::new();
        pending.retain(|&entry| {
            let Some((child, current)) = desktop.item(&entry.0) else {
                return true;
            };
            let (x, y) = entry.1;
            if (current.x, current.y) != (x, y) {
                ready.push((entry, child));
                points.push(POINT { x, y });
            }
            false
        });
        if ready.is_empty() || !desktop.manual() {
            continue;
        }
        let ids: Vec<_> = ready
            .iter()
            .map(|(_, child)| child.0.cast_const())
            .collect();
        let placed = unsafe {
            desktop.view.SelectAndPositionItems(
                ids.len() as u32,
                ids.as_ptr(),
                Some(points.as_ptr()),
                (SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0) as u32,
            )
        };
        if placed.is_err() {
            pending.extend(ready.into_iter().map(|(entry, _)| entry));
        }
    }
}

use super::*;
use std::{
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{Graphics::Dwm::*, System::Threading::*};

pub fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}
pub struct Icon(pub HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
pub struct App {
    pub hwnd: HWND,
    pub path: PathBuf,
    pub title: String,
}
pub struct Apps {
    pub pins: Vec<PathBuf>,
    pub list: Vec<App>,
    pub icons: HashMap<PathBuf, tiny_skia::Pixmap>,
    file: PathBuf,
    pub groups: HashMap<PathBuf, Vec<HWND>>,
    targets: HashMap<PathBuf, PathBuf>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_are_unique_ordered_and_persistent() {
        let root = std::env::temp_dir().join(format!("boom-pins-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut apps = Apps::load(&root);
        apps.pins.clear();
        apps.pin("a.exe".into(), 0);
        apps.pin("b.exe".into(), 4);
        apps.pin("b.exe".into(), 0);
        assert_eq!(
            Apps::load(&root).pins,
            vec![PathBuf::from("b.exe"), PathBuf::from("a.exe")]
        );
        std::fs::remove_file(root.join("pins.json")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> i32 {
    let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if IsWindowVisible(hwnd) == 0
        || style & WS_EX_TOOLWINDOW != 0
        || (!GetWindow(hwnd, GW_OWNER).is_null() && style & WS_EX_APPWINDOW == 0)
    {
        return 1;
    }
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as _,
        (&mut cloaked as *mut u32).cast(),
        4,
    );
    if cloaked != 0 {
        return 1;
    }
    let mut name = [0u16; 512];
    let n = GetWindowTextW(hwnd, name.as_mut_ptr(), 512);
    if n <= 0 {
        return 1;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == GetCurrentProcessId() {
        return 1;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    let mut path = [0u16; 1024];
    let mut len = 1024;
    if handle.is_null() {
        return 1;
    }
    let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
    CloseHandle(handle);
    if ok == 0 {
        return 1;
    }
    let path = PathBuf::from(OsString::from_wide(&path[..len as usize]));
    let title = String::from_utf16_lossy(&name[..n as usize]);
    if hwnd != GetShellWindow() && title != "Program Manager" {
        (*(param as *mut Vec<App>)).push(App { hwnd, path, title });
    }
    1
}
impl Apps {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("pins.json");
        let pins = std::fs::read(&file)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_else(|| {
                vec![
                    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
                        .join("explorer.exe"),
                ]
            });
        Self {
            file,
            pins,
            list: vec![],
            icons: HashMap::new(),
            groups: HashMap::new(),
            targets: HashMap::new(),
        }
    }
    pub fn save(&self) {
        if let Ok(data) = serde_json::to_vec(&self.pins) {
            let _ = std::fs::write(&self.file, data);
        }
    }
    pub fn pin(&mut self, path: PathBuf, index: usize) {
        self.pins.retain(|p| p != &path);
        self.pins.insert(index.min(self.pins.len()), path);
        self.save()
    }
    fn group(&mut self, mut running: Vec<App>) {
        // Keep window order independent of Z order so three or more windows
        // cycle predictably even after an activation brings one to the front.
        let mut order = HashMap::new();
        for (index, slot) in self.list.iter().enumerate() {
            if let Some(group) = self.groups.get(&slot.path) {
                for (n, h) in group.iter().enumerate() {
                    order.insert(*h, (index, n));
                }
            }
        }
        running.sort_by_key(|a| {
            order
                .get(&a.hwnd)
                .copied()
                .unwrap_or((usize::MAX, usize::MAX))
        });
        self.groups.clear();
        self.targets.retain(|p, _| self.pins.contains(p));
        self.list = self
            .pins
            .iter()
            .map(|path| App {
                path: path.clone(),
                hwnd: null_mut(),
                title: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
            })
            .collect();
        let mut slots = HashMap::new();
        for (index, pin) in self.pins.iter().enumerate() {
            let target = self
                .targets
                .entry(pin.clone())
                .or_insert_with(|| link_target(pin).unwrap_or_else(|| pin.clone()));
            slots.entry(key(target)).or_insert(index);
        }
        for app in running {
            let i = *slots.entry(key(&app.path)).or_insert(self.list.len());
            if i == self.list.len() {
                self.list.push(App {
                    path: app.path.clone(),
                    hwnd: app.hwnd,
                    title: app.title.clone(),
                });
            }
            let slot = &mut self.list[i];
            if slot.hwnd.is_null() || app.hwnd == unsafe { GetForegroundWindow() } {
                slot.hwnd = app.hwnd;
                slot.title = app.title;
            }
            self.groups
                .entry(slot.path.clone())
                .or_default()
                .push(app.hwnd);
        }
    }
    pub unsafe fn refresh(&mut self) {
        let mut running: Vec<App> = vec![];
        EnumWindows(Some(collect), (&mut running as *mut Vec<App>) as _);
        self.group(running);
        self.icons
            .retain(|p, _| self.list.iter().any(|a| a.path == *p));
        for app in &self.list {
            if !self.icons.contains_key(&app.path) {
                if let Some(icon) = surface::load_icon(&app.path) {
                    self.icons.insert(app.path.clone(), icon);
                }
            }
        }
    }
    pub unsafe fn click(&self, i: usize) {
        let Some(app) = self.list.get(i) else { return };
        let mut hwnd = app.hwnd;
        if hwnd == GetForegroundWindow() {
            if let Some(group) = self.groups.get(&app.path).filter(|g| g.len() > 1) {
                let i = group.iter().position(|h| *h == hwnd).unwrap_or(0);
                hwnd = group[(i + 1) % group.len()];
            }
        }
        if hwnd.is_null() {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                wide(app.path.as_os_str()).as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        } else if GetForegroundWindow() == hwnd {
            ShowWindowAsync(hwnd, SW_MINIMIZE);
        } else {
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}
fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}
fn link_target(path: &Path) -> Option<PathBuf> {
    use windows::{
        core::{Interface, HSTRING},
        Win32::{
            System::Com::*,
            UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH},
        },
    };
    if !path.extension()?.eq_ignore_ascii_case("lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buf = vec![0; 32768];
        link.GetPath(&mut buf, null_mut(), SLGP_RAWPATH.0 as _)
            .ok()?;
        let path = PathBuf::from(OsString::from_wide(
            &buf[..buf.iter().position(|v| *v == 0)?],
        ));
        path.is_absolute().then_some(path)
    }
}
#[test]
fn shortcut_and_running_windows_share_one_slot() {
    let mut a = Apps::load(&std::env::temp_dir().join("boom-dummy-dock"));
    a.pins = vec!["Edge.lnk".into()];
    a.targets
        .insert("Edge.lnk".into(), "C:/Apps/Edge.exe".into());
    a.group(
        (1..=3)
            .map(|n| App {
                path: "c:/apps/edge.exe".into(),
                title: n.to_string(),
                hwnd: n as HWND,
            })
            .collect(),
    );
    assert_eq!(a.list.len(), 1);
    assert_eq!(a.groups[&a.pins[0]].len(), 3);
    assert_eq!(a.list[0].path, a.pins[0]);
    let before = a.groups[&a.pins[0]].clone();
    a.group(
        (1..=3)
            .rev()
            .map(|n| App {
                path: "c:/apps/edge.exe".into(),
                title: n.to_string(),
                hwnd: n as HWND,
            })
            .collect(),
    );
    assert_eq!(a.groups[&a.pins[0]], before);
}

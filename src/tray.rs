//! 托盘窗口由 Slint 所在线程创建和销毁，共用该线程的 Win32 消息循环。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Toggle,
    Desktop,
    New,
    Map,
    Manage,
    Settings,
    Collapse,
    Expand,
    Reset,
    Refresh,
    RestoreAll,
    Quit,
}

mod clicks;
use clicks::Clicks;

#[cfg(windows)]
pub use win::{Tray, is_running, request_exit, widget_owner};

#[cfg(windows)]
mod win {
    use super::{Action, Clicks};
    use std::time::{Duration, Instant};
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
        ffi::OsStr,
        os::windows::ffi::OsStrExt,
        path::PathBuf,
        ptr::{null, null_mut},
        rc::{Rc, Weak},
    };
    use windows_sys::{
        Win32::{
            Foundation::{
                CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WAIT_ABANDONED,
                WAIT_OBJECT_0, WPARAM,
            },
            System::{
                LibraryLoader::GetModuleHandleW,
                Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
            },
            UI::{
                Shell::{
                    ExtractIconExW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
                    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY,
                    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
                },
                WindowsAndMessaging::*,
            },
        },
        core::w,
    };

    const ICON_EVENT: u32 = WM_APP + 310;
    const SHOW_MANAGER: u32 = WM_APP + 311;
    const ICON_ID: u32 = 1;
    fn double_interval() -> Duration {
        Duration::from_millis(unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
        } as u64)
    }
    const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
    const COMMANDS: &[(&str, Option<Action>)] = &[
        ("显示 / 隐藏格子", Some(Action::Toggle)),
        ("", None),
        ("新建格子", Some(Action::New)),
        ("映射文件夹", Some(Action::Map)),
        ("管理图标", Some(Action::Manage)),
        ("设置…", Some(Action::Settings)),
        ("", None),
        ("全部收起", Some(Action::Collapse)),
        ("全部展开", Some(Action::Expand)),
        ("重置布局", Some(Action::Reset)),
        ("刷新桌面", Some(Action::Refresh)),
        ("", None),
        ("还原全部图标…", Some(Action::RestoreAll)),
        ("退出 Boom 桌面", Some(Action::Quit)),
    ];

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    // 测试数据目录各用独立的类名与互斥量，不影响用户日常运行的实例。
    fn namespace() -> String {
        let mut name = "Boom.Desktop.Tray.17E7F342-13AA-402A-B908-A9CEAF880820".to_owned();
        if let Some(dir) = std::env::var_os("BOOM_TOOL_DATA_DIR") {
            let path: PathBuf = PathBuf::from(dir).components().collect();
            let key = path
                .as_os_str()
                .encode_wide()
                .fold(0xcbf29ce484222325u64, |h, c| {
                    (h ^ u64::from(c)).wrapping_mul(0x100000001b3)
                });
            name.push_str(&format!(".{key:016X}"));
        }
        name
    }

    // 仅串行化“检查旧实例 → 创建隐藏窗口”这段启动过程。后续由窗口本身标识实例。
    struct Startup(HANDLE);

    impl Startup {
        fn acquire() -> Result<Self, String> {
            let name = wide(OsStr::new(&format!("Local\\{}.Startup", namespace())));
            // SAFETY: 在互斥量创建时传入有效的 UTF-16 名称，等待成功后由本线程释放。
            unsafe {
                let handle = CreateMutexW(null(), 0, name.as_ptr());
                if handle.is_null() {
                    return Err(format!(
                        "无法创建启动锁（{}）",
                        std::io::Error::last_os_error()
                    ));
                }
                match WaitForSingleObject(handle, 5000) {
                    WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
                    _ => {
                        CloseHandle(handle);
                        Err("另一个 Boom 桌面实例仍在启动，请稍后重试".into())
                    }
                }
            }
        }
    }

    impl Drop for Startup {
        fn drop(&mut self) {
            // SAFETY: 仅持有本线程已经成功取得所有权的互斥量。
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }

    thread_local! {
        static STARTING: RefCell<Option<Startup>> = const { RefCell::new(None) };
        static CURRENT: RefCell<Weak<Inner>> = const { RefCell::new(Weak::new()) };
    }

    fn notify_existing() -> bool {
        let class = wide(OsStr::new(&namespace()));
        // SAFETY: 仅查找同时匹配本应用专有类名、标题和数据目录的隐藏窗口。
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), class.as_ptr());
            if hwnd.is_null() {
                return false;
            }
            PostMessageW(hwnd, SHOW_MANAGER, 0, 0);
            true
        }
    }

    pub fn widget_owner() -> Option<isize> {
        CURRENT.with(|slot| slot.borrow().upgrade().map(|tray| tray.hwnd as isize))
    }

    pub fn is_running() -> Result<bool, String> {
        let startup = Startup::acquire()?;
        if notify_existing() {
            return Ok(true);
        }
        STARTING.set(Some(startup));
        Ok(false)
    }

    // 复用托盘菜单的正常退出路径，只向本应用、同一数据目录的托盘实例发送请求。
    pub fn request_exit() -> Result<(), String> {
        let _guard = Startup::acquire()?;
        let class = wide(OsStr::new(&namespace()));
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), class.as_ptr());
            if !hwnd.is_null() && PostMessageW(hwnd, WM_CLOSE, 0, 0) == 0 {
                return Err(format!(
                    "无法通知 Boom 桌面退出（{}）",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(())
    }

    pub struct Tray(Rc<Inner>);

    struct Inner {
        class: Vec<u16>,
        instance: HINSTANCE,
        hwnd: HWND,
        icon: HICON,
        taskbar_created: u32,
        actions: RefCell<VecDeque<Action>>,
        in_menu: Cell<bool>,
        clicks: RefCell<Clicks>,
    }

    impl Tray {
        pub fn new() -> Result<Self, String> {
            let _startup = match STARTING.take() {
                Some(lock) => lock,
                None => Startup::acquire()?,
            };
            if notify_existing() {
                return Err("Boom 桌面已在运行".into());
            }
            let exe = std::env::current_exe().map_err(|e| format!("无法定位程序图标（{e}）"))?;
            let exe = wide(exe.as_os_str());
            let class = wide(OsStr::new(&namespace()));
            // SAFETY: 类名、窗口标题和模块均在窗口存活时有效。使用隐藏的顶层窗口
            // 而非 HWND_MESSAGE，以接收 Explorer 重建任务栏时的 TaskbarCreated 广播。
            unsafe {
                let instance = GetModuleHandleW(null());
                let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
                if instance.is_null() || taskbar_created == 0 {
                    return Err(format!(
                        "无法初始化托盘消息（{}）",
                        std::io::Error::last_os_error()
                    ));
                }
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance,
                    lpszClassName: class.as_ptr(),
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    return Err(format!(
                        "无法注册托盘窗口（{}）",
                        std::io::Error::last_os_error()
                    ));
                }
                let mut inner = Inner {
                    class,
                    instance,
                    taskbar_created,
                    hwnd: null_mut(),
                    icon: null_mut(),
                    actions: RefCell::new(VecDeque::new()),
                    in_menu: Cell::new(false),
                    clicks: Default::default(),
                };
                ExtractIconExW(exe.as_ptr(), 0, null_mut(), &mut inner.icon, 1);
                if inner.icon.is_null() {
                    return Err("无法提取 Boom 桌面的程序图标".into());
                }
                inner.hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    inner.class.as_ptr(),
                    inner.class.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                );
                if inner.hwnd.is_null() {
                    return Err(format!(
                        "无法创建托盘窗口（{}）",
                        std::io::Error::last_os_error()
                    ));
                }
                let inner = Rc::new(inner);
                CURRENT.set(Rc::downgrade(&inner));
                if !inner.install() {
                    return Err("无法添加托盘图标，请确认 Windows 资源管理器正在运行".into());
                }
                Ok(Self(inner))
            }
        }

        pub fn next(&self) -> Option<Action> {
            self.0.actions.borrow_mut().pop_front()
        }

        pub fn file_menu(
            &self,
            path: &std::path::Path,
            starred: bool,
            managed: bool,
        ) -> Result<Option<u32>, String> {
            if self.0.in_menu.replace(true) {
                return Ok(None);
            }
            let result = crate::shell_menu::show(self.0.hwnd, path, starred, managed);
            self.0.in_menu.set(false);
            result
        }
        pub fn popup(&self, items: &[(u32, String, bool)]) -> Option<u32> {
            self.0.popup(items)
        }
    }

    impl Inner {
        fn notification(&self) -> NOTIFYICONDATAW {
            let mut tip = [0u16; 128];
            for (slot, ch) in tip.iter_mut().zip(
                crate::i18n::choose(
                    "Boom 桌面 · 双击显示桌面，右键打开菜单",
                    "Boom Desktop · Double-click to show desktop, right-click for menu",
                )
                .encode_utf16(),
            ) {
                *slot = ch;
            }
            NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: ICON_ID,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: ICON_EVENT,
                hIcon: self.icon,
                szTip: tip,
                ..Default::default()
            }
        }

        fn install(&self) -> bool {
            let mut data = self.notification();
            // SAFETY: 只注册或更新本窗口拥有的图标。Explorer 重启后需重新声明通知版本。
            unsafe {
                if Shell_NotifyIconW(NIM_ADD, &data) == 0
                    && Shell_NotifyIconW(NIM_MODIFY, &data) == 0
                {
                    return false;
                }
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            true
        }

        fn popup(&self, items: &[(u32, String, bool)]) -> Option<u32> {
            if items.is_empty() || self.in_menu.replace(true) {
                return None;
            }
            let result = self.track(items);
            self.in_menu.set(false);
            result
        }

        fn track(&self, items: &[(u32, String, bool)]) -> Option<u32> {
            let mut point = POINT::default();
            // SAFETY: 所有字符串在 AppendMenuW 期间有效。菜单只关联自己的隐藏窗口。
            unsafe {
                if GetCursorPos(&mut point) == 0 {
                    return None;
                }
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    return None;
                }
                for (id, text, checked) in items {
                    let added = if *id == 0 {
                        AppendMenuW(menu, MF_SEPARATOR, 0, null())
                    } else {
                        let title = wide(OsStr::new(&text.replace('&', "&&").replace('\0', "")));
                        let flags = if *checked {
                            MF_STRING | MF_CHECKED
                        } else {
                            MF_STRING
                        };
                        AppendMenuW(menu, flags, *id as usize, title.as_ptr())
                    };
                    if added == 0 {
                        DestroyMenu(menu);
                        return None;
                    }
                }
                SetForegroundWindow(self.hwnd);
                // Keep the notification grid visible below its context menu.
                let panel = WindowFromPoint(point);
                let mut class = [0u16; 32];
                let len = GetClassNameW(panel, class.as_mut_ptr(), class.len() as i32);
                let mut bounds = windows_sys::Win32::Foundation::RECT::default();
                if class[..len as usize].iter().copied().eq("Boom.Dock.Panel".encode_utf16())
                    && GetWindowRect(panel, &mut bounds) != 0
                {
                    point.y = bounds.top - 4;
                }
                let choice = TrackPopupMenu(
                    menu,
                    TPM_NONOTIFY | TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                    point.x,
                    point.y,
                    0,
                    self.hwnd,
                    null(),
                ) as u32;
                DestroyMenu(menu);
                PostMessageW(self.hwnd, WM_NULL, 0, 0);
                (choice != 0).then_some(choice)
            }
        }

        fn context_menu(&self) -> Option<Action> {
            self.clicks.replace(Clicks::default());
            let items: Vec<_> = COMMANDS
                .iter()
                .enumerate()
                .map(|(i, (title, command))| {
                    let id = if command.is_some() { i as u32 + 1 } else { 0 };
                    (
                        id,
                        crate::i18n::choose(
                            title,
                            match *title {
                                "显示 / 隐藏格子" => "Show / hide boxes",
                                "新建格子" => "New box",
                                "映射文件夹" => "Link folder",
                                "管理图标" => "Manage icons",
                                "设置…" => "Settings…",
                                "全部收起" => "Collapse all",
                                "全部展开" => "Expand all",
                                "重置布局" => "Reset layout",
                                "刷新桌面" => "Refresh desktop",
                                "还原全部图标…" => "Restore all icons…",
                                "退出 Boom 桌面" => "Quit Boom Desktop",
                                _ => title,
                            },
                        )
                        .to_string(),
                        false,
                    )
                })
                .collect();
            let id = self.popup(&items)?;
            COMMANDS.get(id as usize - 1)?.1
        }
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // 原生菜单会运行嵌套消息循环。回调期间只保留 Rc，不跨 Win32 调用持有 RefCell 借用。
        let state = CURRENT
            .try_with(|slot| slot.borrow().upgrade())
            .ok()
            .flatten();
        if let Some(app) = state.filter(|s| s.hwnd == hwnd) {
            let event = match msg {
                SHOW_MANAGER => Some(Action::Manage),
                WM_CLOSE => Some(Action::Quit),
                ICON_EVENT => {
                    let code = lp as u32 & 0xffff;
                    let id = lp as u32 >> 16;
                    let legacy = id == 0 && wp == ICON_ID as usize;
                    let modern = id == ICON_ID;
                    match code {
                        WM_LBUTTONDOWN if legacy || modern => {
                            app.clicks.borrow_mut().down();
                            None
                        }
                        WM_LBUTTONDBLCLK if legacy || modern => {
                            Some(app.clicks.borrow_mut().double())
                        }
                        NIN_SELECT if modern => app
                            .clicks
                            .borrow_mut()
                            .select(Instant::now(), double_interval()),
                        WM_LBUTTONUP if legacy => app
                            .clicks
                            .borrow_mut()
                            .select(Instant::now(), double_interval()),
                        KEY_SELECT if modern => Some(Action::Toggle),
                        WM_CONTEXTMENU if modern => app.context_menu(),
                        WM_RBUTTONUP if legacy => app.context_menu(),
                        _ => None,
                    }
                }
                m if m == app.taskbar_created => {
                    app.install();
                    None
                }
                // SAFETY: 将未处理消息原样传回当前窗口的默认过程。
                _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
            };
            if let Some(event) = event {
                app.actions.borrow_mut().push_back(event);
                crate::scheduler::wake();
            }
            return 0;
        }
        // SAFETY: 创建早期和销毁期间尚无可用状态，由默认过程处理。
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            // SAFETY: 此对象由 Rc 限定在创建窗口的线程，且仅释放自己的资源。
            unsafe {
                if !self.hwnd.is_null() {
                    Shell_NotifyIconW(NIM_DELETE, &self.notification());
                    DestroyWindow(self.hwnd);
                }
                if !self.icon.is_null() {
                    DestroyIcon(self.icon);
                }
                UnregisterClassW(self.class.as_ptr(), self.instance);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn is_running() -> Result<bool, String> {
    Ok(false)
}
#[cfg(not(windows))]
pub fn request_exit() -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn new() -> Result<Self, String> {
        Err("桌面托盘仅支持 Windows".into())
    }
    pub fn next(&self) -> Option<Action> {
        None
    }
    pub fn popup(&self, _: &[(u32, String, bool)]) -> Option<u32> {
        None
    }
}

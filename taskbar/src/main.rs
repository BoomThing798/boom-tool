#![windows_subsystem = "windows"]
use std::{
    cell::RefCell,
    mem::size_of,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicIsize, Ordering},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Accessibility::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
            WindowsAndMessaging::*,
        },
    },
};
mod activation;
mod app_menu;
mod apps;
mod avoid;
mod bar;
mod clock;
mod commands;
mod dismiss;
mod draw;
mod fullscreen;
mod glyphs;
mod launcher;
mod native;
mod panel;
mod settings;
mod style;
mod surface;
mod tooltip;
mod tray;
mod tray_menu;
mod tray_pixels;
mod window_picker;
const RESET: u32 = WM_APP + 28;
const PREFERENCES: u32 = WM_APP + 29;
struct State {
    slide: fullscreen::Slide,
    tip: tooltip::Tip,
    palette: style::Palette,
    apps: apps::Apps,
    settings: settings::Settings,
    clock: clock::Clock,
    zone: Option<RECT>,
    avoid: avoid::Worker,
    expanded: bool,
    panel: Option<panel::Panel>,
    zoomed: i32,
    growth: i32,
    area: RECT,
    canvas: Option<draw::Canvas>,
    unit: i32,
    width: i32,
    visible: i32,
    offset: i32,
    hover: i32,
    drag: i32,
    preview: bool,
    created: u32,
    english: bool,
    tray_cache: Vec<tray::Item>,
    tray_dispatch: tray::Dispatch,
    native_open: bool,
    replace: bool,
    dir: PathBuf,
}
thread_local! {static STATE:RefCell<Option<State>>=const{RefCell::new(None)};}
static DESKTOP_LIST: AtomicIsize = AtomicIsize::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    event: u32,
    source: HWND,
    obj: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    let hwnd = WINDOW.load(Ordering::Relaxed) as HWND;
    if hwnd.is_null() {
        return;
    }
    // Explorer may slide an already visible taskbar without a second SHOW.
    if obj == 0
        && matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_LOCATIONCHANGE)
        && !source.is_null()
        && source == FindWindowW(w!("Shell_TrayWnd"), null())
    {
        STATE.with(|cell| {
            if let Ok(state) = cell.try_borrow() {
                if let Some(s) = state.as_ref() {
                    s.tray_dispatch.shell_shown(s.replace, s.native_open);
                }
            } else {
                // During icon dispatch the UI may be inside a nested message loop.
                PostMessageW(hwnd, tray::SHELL_SHOWN, 0, 0);
            }
        });
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND
        || (event == EVENT_OBJECT_LOCATIONCHANGE && obj == 0 && source == GetForegroundWindow())
    {
        SetTimer(hwnd, fullscreen::CHECK, 55, None);
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE
        || event == EVENT_OBJECT_REORDER
        || event == EVENT_OBJECT_CREATE
    {
        if obj == OBJID_CLIENT
            && !source.is_null()
            && source as isize == DESKTOP_LIST.load(Ordering::Relaxed)
        {
            SetTimer(hwnd, 6, 400, None);
        }
        return;
    }
    if obj == 0 {
        SetTimer(hwnd, 1, 85, None);
        if event == EVENT_SYSTEM_FOREGROUND
            && (source == GetShellWindow()
                || source == GetAncestor(DESKTOP_LIST.load(Ordering::Relaxed) as HWND, GA_ROOT))
        {
            SetTimer(hwnd, 7, 150, None);
        }
    }
}
unsafe fn shortcut(key: u8) {
    keybd_event(VK_LWIN as u8, 0, 0, 0);
    if key != 0 {
        keybd_event(key, 0, 0, 0);
        keybd_event(key, 0, KEYEVENTF_KEYUP, 0);
    }
    keybd_event(VK_LWIN as u8, 0, KEYEVENTF_KEYUP, 0);
}
impl State {
    unsafe fn changed_settings(&mut self, h: HWND) {
        self.tip.cancel(h);
        self.settings.save(&self.dir);
        self.palette = style::palette(self.settings.theme, self.settings.tint);
        self.growth = 0;
        self.arrange(h);
        self.check_fullscreen(h, true);
    }
    unsafe fn arrange(&mut self, hwnd: HWND) {
        self.unit = (self.settings.size * GetDpiForWindow(hwnd) as i32 / 96).max(40);
        // Four slots (Start, one app, More, tray), side padding and shadow.
        let limit = GetSystemMetrics(SM_CXSCREEN) * self.settings.max_width / 100;
        self.unit = self.unit.min((limit * 10 / 49).max(1));
        let reserve = self.unit * 17 / 10 + self.body_height() - draw::height(self.unit);
        let Some(area) = bar::reserve(hwnd, reserve, self.preview, self.replace) else {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
            return;
        };
        self.area = area;
        // Missed or coalesced window events must not leave the Dock stuck.
        SetTimer(
            hwnd,
            fullscreen::RECHECK,
            if self.settings.hide_full { 750 } else { 1500 },
            None,
        );
        DESKTOP_LIST.store(
            if !self.preview && self.settings.clock {
                avoid::list() as isize
            } else {
                0
            },
            Ordering::Relaxed,
        );
        self.place(hwnd, 0);
        self.zone = self.clock.update(hwnd, &self.settings, self.english);
        SetTimer(hwnd, 6, 500, None);
    }
    unsafe fn refresh(&mut self, hwnd: HWND) {
        let before = self
            .apps
            .list
            .get(self.hover.wrapping_sub(2) as usize)
            .map(|a| a.path.clone());
        self.apps.refresh();
        self.check_fullscreen(hwnd, true);
        if before.as_ref()
            != self
                .apps
                .list
                .get(self.hover.wrapping_sub(2) as usize)
                .map(|a| &a.path)
        {
            self.hover(hwnd, -1);
        }
        self.place(hwnd, 0);
    }
    unsafe fn hover(&mut self, h: HWND, i: i32) {
        if i != -1
            && self
                .panel
                .as_ref()
                .and_then(|p| p.picker_index())
                .is_some_and(|idx| i != idx as i32 + 2)
        {
            self.close_panel(h);
        }
        if self.hover == i {
            return;
        }
        self.tip.cancel(h);
        self.hover = i;
        if i != -1 && self.settings.tips && self.drag < 0 && self.panel.is_none() {
            SetTimer(h, tooltip::TIMER, 330, None);
        }
        if self.settings.zoom {
            if i >= 0 && i != draw::TRAY {
                self.zoomed = i;
                self.growth = 0;
            }
            SetTimer(h, 5, 16, None);
        }
        PostMessageW(h, draw::REDRAW, 0, 0);
    }
    unsafe fn menu(&mut self, hwnd: HWND, target: i32) {
        match target {
            draw::TRAY => return self.toggle_panel(hwnd, true),
            draw::MORE => return self.toggle_more(hwnd),
            _ => {}
        }
        self.tip.cancel(hwnd);
        self.close_panel(hwnd);
        if target >= 2 {
            return self.app_menu(hwnd, (target - 2) as usize);
        }
        let menu = CreatePopupMenu();
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        let label = |zh, en| if self.english { en } else { zh };
        if target == 0 {
            commands::append(menu, self.english, self.settings.commands);
        }
        AppendMenuW(menu, 0, 4, label(w!("Windows 搜索"), w!("Windows Search")));
        AppendMenuW(
            menu,
            0,
            5,
            label(w!("系统通知区域"), w!("Notification area")),
        );
        if target == -1 {
            self.settings.menu(menu, self.english);
            AppendMenuW(
                menu,
                0,
                3,
                label(
                    w!("停止任务栏并恢复系统"),
                    w!("Stop and restore Windows taskbar"),
                ),
            );
        }
        SetForegroundWindow(hwnd);
        let action = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        match action {
            3 => {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            4 => shortcut(b'S'),
            5 => self.toggle_panel(hwnd, true),
            34 => self.open_opacity(hwnd),
            63 => {
                if let Some(rgb) = style::pick(hwnd, self.settings.tint) {
                    self.settings.tint = rgb;
                    self.settings.theme = 3;
                    self.changed_settings(hwnd);
                }
            }
            80 => {
                if MessageBoxW(
                    hwnd,
                    label(
                        w!("恢复 Dock 默认设置？固定应用、顺序和任务栏模式将保留。"),
                        w!("Reset Dock preferences? Pins, order and taskbar mode will be kept."),
                    ),
                    label(w!("恢复默认设置"), w!("Restore defaults")),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                ) == IDYES
                {
                    PostMessageW(hwnd, RESET, 0, 0);
                }
            }
            110..=112 => commands::POWER_ACTIONS[action as usize - commands::POWER_BASE]
                .run(hwnd, self.english),
            100..=103 => {
                commands::COMMANDS[action as usize - commands::MENU_BASE].run(hwnd, self.english)
            }
            id if self.settings.change(id) => self.changed_settings(hwnd),
            _ => {}
        }
    }
    unsafe fn handle(&mut self, h: HWND, m: u32, p: usize, l: isize) -> Option<isize> {
        let x = l as i16 as i32;
        match m {
            WM_MOUSEACTIVATE => return Some(MA_NOACTIVATE as _),
            draw::REDRAW => self.paint(h),
            RESET => {
                self.close_panel(h);
                self.settings = settings::Settings::defaults();
                self.changed_settings(h);
            }
            PREFERENCES => self.menu(h, -1),
            WM_WINDOWPOSCHANGED if !self.slide.hiding() && fullscreen::lost_topmost(h) => {
                // Defer until the shell has completed its Z-order change.
                SetTimer(h, fullscreen::CHECK, 65, None);
                return None;
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED if self.settings.theme == 0 => {
                self.palette = style::palette(0, self.settings.tint);
                self.close_panel(h);
                self.tip.cancel(h);
                self.place(h, 0);
            }
            WM_TIMER if p == fullscreen::CHECK => {
                KillTimer(h, p);
                self.check_fullscreen(h, true);
            }
            WM_TIMER if p == fullscreen::RECHECK => self.check_fullscreen(h, true),
            WM_TIMER if p == fullscreen::TICK => self.check_fullscreen(h, false),
            WM_TIMER if p == tooltip::TIMER => self.tooltip(h),
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x,
                    y: (l >> 16) as i16 as i32,
                };
                ScreenToClient(h, &mut pt);
                if !self.inside(pt.x, pt.y) {
                    return Some(HTTRANSPARENT as _);
                }
                return Some(HTCLIENT as _);
            }
            WM_TIMER if p == 1 => {
                KillTimer(h, 1);
                if self.drag < 0 {
                    self.refresh(h)
                }
            }
            WM_TIMER if p == 7 => {
                KillTimer(h, 7);
                if self.settings.clock && !self.preview && !self.clock.0.is_null() {
                    SetWindowPos(
                        self.clock.0,
                        HWND_BOTTOM,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
            WM_TIMER if p == 2 => {
                KillTimer(h, 2);
                self.arrange(h)
            }
            panel::CLOSE => {
                if self
                    .panel
                    .as_ref()
                    .is_some_and(|v| v.hwnd as usize == p && (l == 0 || !v.context_open()))
                {
                    self.close_panel(h);
                }
            }
            tray::SHELL_SHOWN => {
                self.tray_dispatch
                    .shell_shown(self.replace, self.native_open);
            }
            WM_TIMER if p == tray::RESTORE => {
                KillTimer(h, tray::RESTORE);
                self.tray_dispatch.finish();
                if self.replace && !self.native_open {
                    native::suppress();
                }
            }
            WM_TIMER if p == 9 => {
                self.native_open = false;
                KillTimer(h, 9);
                if self.replace {
                    native::suppress();
                }
            }
            WM_TIMER | WM_TIMECHANGE if p == 4 || m == WM_TIMECHANGE => {
                self.zone = self.clock.update(h, &self.settings, self.english);
            }
            WM_TIMER if p == 5 => {
                if self.zoomed == self.hover && self.hover >= 0 && self.settings.zoom {
                    self.growth += 1
                } else {
                    self.growth -= 1
                }
                if self.growth <= 0 || self.growth >= 6 {
                    self.growth = self.growth.clamp(0, 6);
                    KillTimer(h, 5);
                }
                PostMessageW(h, draw::REDRAW, 0, 0);
            }
            WM_TIMER if p == 6 => {
                if GetAsyncKeyState(VK_LBUTTON as _) >= 0 {
                    KillTimer(h, 6);
                    if !self.preview {
                        self.avoid.request(self.zone);
                    }
                }
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.close_panel(h);
                SetTimer(h, 2, 100, None);
            }
            bar::CALLBACK if p == ABN_POSCHANGED as usize => {
                SetTimer(h, 2, 100, None);
            }
            bar::CALLBACK if p == ABN_FULLSCREENAPP as usize => {
                SetTimer(h, fullscreen::CHECK, 50, None);
            }
            WM_MOUSEMOVE => {
                let hit = self.hit(x);
                self.hover(h, hit);
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tracking);
            }
            WM_MOUSEWHEEL => {
                self.hover(h, -1);
                self.place(h, -((p >> 16) as i16).signum() as i32);
            }
            0x02A3 => {
                self.hover(h, -1);
            }
            WM_LBUTTONDOWN => {
                self.tip.cancel(h);
                self.drag = self.hit(x);
                if self.panel.as_ref().is_some_and(|p| {
                    p.picker_index().is_some()
                        || (p.tray() && self.drag != draw::TRAY)
                        || (p.more() && self.drag != draw::MORE)
                }) {
                    self.close_panel(h);
                }
                SetCapture(h);
            }
            WM_LBUTTONUP => {
                let start = std::mem::replace(&mut self.drag, -1);
                ReleaseCapture();
                let end = self.hit(x);
                if self.inside(x, (l >> 16) as i16 as i32) {
                    if start == end {
                        match end {
                            0 => self.toggle_panel(h, false),
                            draw::TRAY => self.toggle_panel(h, true),
                            draw::MORE => self.toggle_more(h),
                            2.. => self.apps.click((end - 2) as usize, h, self.english),
                            _ => {}
                        }
                    } else if start >= 2 && end >= 2 {
                        if let Some(app) = self.apps.list.get((start - 2) as usize) {
                            self.apps.pin(app.path.clone(), (end - 2) as usize);
                        }
                    }
                }
                self.refresh(h);
            }
            WM_CAPTURECHANGED => {
                self.drag = -1;
            }
            WM_RBUTTONUP => self.menu(h, self.context_target(x, (l >> 16) as i16 as i32)),
            WM_DROPFILES => {
                let drop = p as HDROP;
                for n in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0).min(64) {
                    let mut buf = [0u16; 4096];
                    let len = DragQueryFileW(drop, n, buf.as_mut_ptr(), 4096);
                    if len > 0 && len < 4095 {
                        use std::os::windows::ffi::OsStringExt;
                        let path =
                            PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
                        if path.is_absolute() {
                            self.apps.pin(path, self.apps.pins.len());
                        }
                    }
                }
                DragFinish(drop);
                self.refresh(h);
            }
            WM_HOTKEY | WM_CLOSE => {
                PostQuitMessage(0);
            }
            WM_ENDSESSION if p != 0 => {
                PostQuitMessage(0);
            }
            _ if m == self.created && !self.preview => {
                if self.replace {
                    self.tray_cache = tray::icons(&[]);
                }
                if !bar::attach(h, self.replace, &self.dir) {
                    PostQuitMessage(1)
                } else {
                    self.arrange(h)
                }
            }
            _ => return None,
        }
        Some(0)
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, p: usize, l: isize) -> isize {
    if m == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as _;
    }
    let result = STATE.with(|s| s.try_borrow_mut().ok()?.as_mut()?.handle(h, m, p, l));
    result.unwrap_or_else(|| DefWindowProcW(h, m, p, l))
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(dir) = args
        .next()
        .map(PathBuf::from)
        .filter(|d| d.is_absolute() && d.is_dir())
    else {
        return;
    };
    let Some(mode) = args.next() else { return };
    if mode != "preview" && mode != "replace" && mode != "coexist" {
        return;
    }
    let preview = mode == "preview";
    let replace = mode == "replace";
    let english = args.next().is_some_and(|v| v == "en");
    use windows::Win32::System::Com::*;
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let ok = unsafe { run(dir.clone(), replace, preview, english) };
    if com {
        unsafe { CoUninitialize() }
    }
    if replace {
        native::restore(&dir);
    }
    if !ok {
        std::process::exit(1)
    }
}
unsafe fn run(dir: PathBuf, replace: bool, preview: bool, english: bool) -> bool {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let class = w!("Boom.Taskbar.1");
    let module = GetModuleHandleW(null());
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: module,
        lpszClassName: class,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return false;
    }
    let popup = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(panel::proc),
        hInstance: module,
        lpszClassName: w!("Boom.Dock.Panel"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    if RegisterClassW(&popup) == 0 {
        return false;
    }
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        class,
        w!("Boom Taskbar"),
        WS_POPUP,
        0,
        0,
        1,
        1,
        null_mut(),
        null_mut(),
        module,
        null(),
    );
    if h.is_null() {
        return false;
    }
    let settings = settings::Settings::load(&dir);
    let mut s = State {
        tip: Default::default(),
        slide: Default::default(),
        palette: style::palette(settings.theme, settings.tint),
        dir: dir.clone(),
        apps: apps::Apps::load(&dir),
        settings,
        clock: clock::Clock::new(preview),
        zone: None,
        avoid: avoid::Worker::default(),
        expanded: false,
        panel: None,
        zoomed: -1,
        growth: 0,
        area: RECT::default(),
        canvas: None,
        unit: 48,
        width: 1,
        visible: 0,
        offset: 0,
        hover: -1,
        drag: -1,
        preview,
        created: RegisterWindowMessageW(w!("TaskbarCreated")),
        tray_cache: if replace { tray::icons(&[]) } else { vec![] },
        tray_dispatch: tray::Dispatch::default(),
        native_open: false,
        replace,
        english,
    };
    if !preview {
        if !bar::attach(h, replace, &dir) {
            return false;
        }
        RegisterHotKey(h, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_ESCAPE as _);
    }
    if replace {
        SetTimer(h, tray::RESTORE, 450, None);
    }
    s.arrange(h);
    s.refresh(h);
    s.paint(h);
    STATE.with(|cell| *cell.borrow_mut() = Some(s));
    WINDOW.store(h as isize, Ordering::Relaxed);
    let hooks = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_REORDER, EVENT_OBJECT_REORDER),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_CREATE),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    ]
    .map(|(lo, hi)| {
        SetWinEventHook(
            lo,
            hi,
            null_mut(),
            Some(changed),
            0,
            0,
            WINEVENT_SKIPOWNPROCESS,
        )
    });
    DragAcceptFiles(h, 1);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    SetTimer(h, fullscreen::CHECK, 50, None);
    std::thread::spawn(|| {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            let msg = match line.as_str() {
                "reset" => RESET,
                "settings" => PREFERENCES,
                _ => break,
            };
            unsafe {
                PostMessageW(WINDOW.load(Ordering::Relaxed) as HWND, msg, 0, 0);
            }
        }
        unsafe {
            let h = WINDOW.load(Ordering::Relaxed) as HWND;
            PostMessageW(h, WM_CANCELMODE, 0, 0);
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    });
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    for hook in hooks {
        if !hook.is_null() {
            UnhookWinEvent(hook);
        }
    }
    if !preview {
        UnregisterHotKey(h, 1);
        if !replace {
            bar::remove(h);
        }
    }
    WINDOW.store(0, Ordering::Relaxed);
    STATE.with(|s| s.borrow_mut().take());
    DestroyWindow(h);
    msg.wParam == 0
}

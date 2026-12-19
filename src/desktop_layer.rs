//! 每个桌面分组只占用自己的小窗口。坐标和尺寸为屏幕物理像素，圆角半径为 Slint 逻辑像素。
#[cfg(windows)]
pub use native::{
    Layer, cursor, cursor_area, desktop_drop, window_appearance, window_bounds, with_desktop_dpi,
    work_areas,
};

#[cfg(windows)]
mod native {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{
        cell::Cell,
        io,
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Win32::{
            Foundation::{GetLastError, HWND, POINT, RECT, SetLastError},
            Graphics::{
                Dwm::{
                    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
                    DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
                },
                Gdi::{
                    CreateRoundRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC,
                    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
                    ScreenToClient, SetWindowRgn,
                },
            },
            System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
            UI::{
                HiDpi::*,
                Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
                WindowsAndMessaging::*,
            },
        },
        core::w,
    };

    type Bounds = (i32, i32, i32, i32);

    fn owned(hwnd: HWND) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid) == GetCurrentThreadId()
                && pid == GetCurrentProcessId()
        }
    }

    fn error(action: &str) -> String {
        format!("{action}失败（{}）", io::Error::last_os_error())
    }

    fn top_level(window: &slint::Window) -> Option<HWND> {
        let handle = window.window_handle();
        let raw = handle.window_handle().ok()?;
        let RawWindowHandle::Win32(win) = raw.as_raw() else {
            return None;
        };
        let hwnd = win.hwnd.get() as HWND;
        (owned(hwnd) && unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 } & WS_CHILD == 0)
            .then_some(hwnd)
    }
    pub fn window_bounds(window: &slint::Window) -> Option<Bounds> {
        screen_rect(top_level(window)?).ok()
    }
    pub fn cursor_area() -> Option<Bounds> {
        let (x, y) = cursor();
        with_dpi(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, || unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            (GetMonitorInfoW(monitor, &mut info) != 0).then(|| bounds(info.rcWork))
        })
    }

    /// 由 DWM 控制普通窗口的标题栏明暗和外角。旧版 Windows 不支持的属性保持默认。
    pub fn window_appearance(window: &slint::Window, radius: i32, dark: bool) {
        let Some(hwnd) = top_level(window) else {
            return;
        };
        let preference = if radius > 0 {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        let dark_mode = dark as i32; // DWM 使用 32 位 BOOL。
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark_mode).cast(),
                size_of_val(&dark_mode) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const preference).cast(),
                size_of_val(&preference) as u32,
            );
        }
    }

    fn diameter(radius: i32, dpi: u32, width: i32, height: i32) -> i32 {
        if radius <= 0 {
            return 0;
        }
        let dpi = if dpi == 0 { 96 } else { dpi };
        let pixels = (2 * i64::from(radius.min(24)) * i64::from(dpi) + 48) / 96;
        pixels.min(i64::from(width.min(height))) as i32
    }

    // 对 Explorer 仅作查询。不向其他进程发送消息，不创建 WorkerW。
    fn desktop_view() -> Option<HWND> {
        unsafe {
            let shell = GetShellWindow();
            let mut shell_pid = 0;
            if shell.is_null() || GetWindowThreadProcessId(shell, &mut shell_pid) == 0 {
                return None;
            }
            let mut worker = null_mut();
            let mut container = shell;
            for _ in 0..128 {
                let view = FindWindowExW(container, null_mut(), w!("SHELLDLL_DefView"), null());
                let mut pid = 0;
                if !view.is_null()
                    && IsWindowVisible(view) != 0
                    && GetWindowThreadProcessId(view, &mut pid) != 0
                    && pid == shell_pid
                {
                    return Some(view);
                }
                worker = FindWindowExW(null_mut(), worker, w!("WorkerW"), null());
                if worker.is_null() {
                    break;
                }
                container = worker;
            }
        }
        None
    }

    // 窗口 DPI 上下文在创建 HWND 时确定。只临时切换当前线程，异常退出也恢复。
    fn with_dpi<T>(context: DPI_AWARENESS_CONTEXT, f: impl FnOnce() -> T) -> T {
        struct Restore(DPI_AWARENESS_CONTEXT);
        impl Drop for Restore {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { SetThreadDpiAwarenessContext(self.0) };
                }
            }
        }
        if context.is_null()
            || unsafe { AreDpiAwarenessContextsEqual(context, GetThreadDpiAwarenessContext()) != 0 }
        {
            return f();
        }
        let _restore = Restore(unsafe { SetThreadDpiAwarenessContext(context) });
        f()
    }

    /// 调用方将小窗 new 和首次 show 放在此闭包内。
    pub fn with_desktop_dpi<T>(create: impl FnOnce() -> T) -> T {
        let context =
            desktop_view().map_or(null_mut(), |v| unsafe { GetWindowDpiAwarenessContext(v) });
        with_dpi(context, create)
    }

    pub fn cursor() -> (i32, i32) {
        let mut pt = POINT::default();
        unsafe { GetPhysicalCursorPos(&mut pt) };
        (pt.x, pt.y)
    }

    /// 只接受资源管理器的桌面视图。任务栏、普通窗口或其他组件都不算桌面。
    pub fn desktop_drop((x, y): (i32, i32)) -> Option<(i32, i32)> {
        let view = desktop_view()?;
        with_dpi(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, || unsafe {
            let list = FindWindowExW(view, null_mut(), w!("SysListView32"), null());
            let mut pt = POINT { x, y };
            let hit = WindowFromPhysicalPoint(pt);
            if list.is_null() || (hit != list && hit != view) || ScreenToClient(list, &mut pt) == 0
            {
                return None;
            }
            Some((pt.x, pt.y))
        })
    }

    fn bounds(rect: RECT) -> Bounds {
        (
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        )
    }

    pub fn work_areas() -> Vec<Bounds> {
        unsafe extern "system" fn visit(mon: HMONITOR, _: HDC, _: *mut RECT, data: isize) -> i32 {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(mon, &mut info) } != 0 {
                // EnumDisplayMonitors 在返回前同步调用，data 指向本次枚举专用的 Vec。
                let items = unsafe { &mut *(data as *mut Vec<Bounds>) };
                let r = bounds(info.rcWork);
                if r.2 > 0 && r.3 > 0 {
                    if info.dwFlags & MONITORINFOF_PRIMARY != 0 {
                        items.insert(0, r);
                    } else {
                        items.push(r);
                    }
                }
            }
            1
        }
        with_dpi(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, || unsafe {
            let mut items = Vec::<Bounds>::new();
            EnumDisplayMonitors(null_mut(), null(), Some(visit), &raw mut items as isize);
            if items.is_empty() {
                let mut r = RECT::default();
                if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) != 0 {
                    items.push(bounds(r));
                } else {
                    items.push((
                        0,
                        0,
                        GetSystemMetrics(SM_CXSCREEN),
                        GetSystemMetrics(SM_CYSCREEN),
                    ));
                }
            }
            items
        })
    }

    fn screen_rect(hwnd: HWND) -> Result<Bounds, String> {
        with_dpi(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, || {
            let mut r = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
                return Err(error("读取分组位置"));
            }
            Ok(bounds(r))
        })
    }

    fn set_style(hwnd: HWND, index: i32, value: u32) -> Result<(), String> {
        unsafe {
            SetLastError(0);
            if SetWindowLongW(hwnd, index, value as i32) == 0 && GetLastError() != 0 {
                return Err(error("设置分组窗口样式"));
            }
        }
        Ok(())
    }

    pub struct Layer {
        hwnd: HWND,
        host: HWND,
        shell: HWND,
        style: u32,
        extended: u32,
        region: Cell<Option<(i32, i32, i32)>>,
        pub topmost: bool,
    }

    // 格子的整个 HWND 都是 Slint 客户区。桌面宿主切换激活状态或更新
    // 区域时，禁止系统在分层窗口的客户区上叠画非客户区标题。
    const BOX_FRAME: usize = 1;
    unsafe extern "system" fn box_frame(
        hwnd: HWND,
        msg: u32,
        wp: usize,
        lp: isize,
        id: usize,
        _: usize,
    ) -> isize {
        match msg {
            WM_NCPAINT => return 0,
            WM_NCACTIVATE => return 1,
            WM_NCDESTROY => unsafe {
                RemoveWindowSubclass(hwnd, Some(box_frame), id);
            },
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }

    impl Layer {
        pub fn attach(window: &slint::Window, topmost: bool) -> Result<Self, String> {
            let handle = window.window_handle();
            let raw = handle
                .window_handle()
                .map_err(|e| format!("分组窗口尚未就绪（{e}）"))?;
            let RawWindowHandle::Win32(win) = raw.as_raw() else {
                return Err("桌面分组需要 Win32 窗口".into());
            };
            let hwnd = win.hwnd.get() as HWND;
            if !owned(hwnd) || unsafe { !GetWindow(hwnd, GW_OWNER).is_null() } {
                return Err("仅允许操作本应用独立创建的分组窗口".into());
            }
            let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 };
            if style & (WS_CHILD | WS_MAXIMIZE | WS_MINIMIZE) != 0 || window.is_fullscreen() {
                return Err("分组需要独立的普通小窗口".into());
            }
            let initial = screen_rect(hwnd)?;
            let extended = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 };
            let mut layer = Self {
                hwnd,
                host: null_mut(),
                shell: unsafe { GetShellWindow() },
                style,
                extended,
                region: Cell::default(),
                topmost,
            };
            if unsafe { SetWindowSubclass(hwnd, Some(box_frame), BOX_FRAME, 0) } == 0 {
                return Err(error("设置格子无边框模式"));
            }
            let basic = (style & !(WS_OVERLAPPEDWINDOW | WS_POPUP)) | WS_CLIPSIBLINGS;
            let ext = extended
                & !(WS_EX_APPWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_WINDOWEDGE
                    | WS_EX_CLIENTEDGE
                    | WS_EX_DLGMODALFRAME
                    | WS_EX_TOOLWINDOW);
            set_style(hwnd, GWL_EXSTYLE, ext)?;
            if !topmost && let Some(view) = desktop_view() {
                // 严格复核两个已创建窗口的 DPI 模式，避免跨进程 SetParent 重置进程 DPI。
                let a = unsafe { GetWindowDpiAwarenessContext(hwnd) };
                let b = unsafe { GetWindowDpiAwarenessContext(view) };
                if !a.is_null()
                    && !b.is_null()
                    && unsafe { AreDpiAwarenessContextsEqual(a, b) } != 0
                {
                    set_style(hwnd, GWL_STYLE, basic | WS_CHILD)?;
                    unsafe { SetParent(hwnd, view) };
                    if unsafe { GetParent(hwnd) } == view {
                        layer.host = view;
                    }
                }
            }
            if !layer.embedded() {
                set_style(hwnd, GWL_EXSTYLE, ext | WS_EX_TOOLWINDOW)?;
                set_style(hwnd, GWL_STYLE, basic | WS_POPUP)?;
            }

            layer.set_opacity(91);
            // 首次定位时格子尚未读取用户设置，由第一次 set_rect 应用实际半径。
            layer.place(initial, true, 0)?;
            window.request_redraw();
            Ok(layer)
        }

        pub fn embedded(&self) -> bool {
            !self.host.is_null()
        }
        pub fn hwnd(&self) -> isize {
            self.hwnd as isize
        }

        /// Explorer 重启会销毁或替换桌面窗口。最小化和暂时隐藏不视为失效。
        pub fn valid(&self) -> bool {
            if !owned(self.hwnd) {
                return false;
            }
            unsafe {
                let shell = GetShellWindow();
                if !shell.is_null() && shell != self.shell {
                    return false;
                }
                !self.embedded() || (IsWindow(self.host) != 0 && GetParent(self.hwnd) == self.host)
            }
        }

        /// 百分比表示不透明度，100 为不透光。失败时去掉分层样式以免留下不可见窗口。
        pub fn set_opacity(&self, percent: i32) {
            if !self.valid() {
                return;
            }
            let alpha = ((percent.clamp(60, 100) * 255 + 50) / 100) as u8;
            let ext = unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 };
            if ext & WS_EX_LAYERED == 0
                && set_style(self.hwnd, GWL_EXSTYLE, ext | WS_EX_LAYERED).is_err()
            {
                return;
            }
            if unsafe { SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA) } == 0 {
                let _ = set_style(self.hwnd, GWL_EXSTYLE, ext & !WS_EX_LAYERED);
            }
        }

        pub fn rect(&self) -> Bounds {
            screen_rect(self.hwnd).unwrap_or_default()
        }

        pub fn set_rect(
            &self,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            radius: i32,
        ) -> Result<(), String> {
            self.place((x, y, width, height), false, radius)
        }

        fn place(&self, (x, y, w, h): Bounds, first: bool, radius: i32) -> Result<(), String> {
            if !owned(self.hwnd) || w <= 0 || h <= 0 || w > 65535 || h > 65535 {
                return Err("分组窗口已关闭或尺寸无效".into());
            }
            with_dpi(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, || unsafe {
                let mut p = POINT { x, y };
                let order = if self.embedded() {
                    if GetParent(self.hwnd) != self.host || ScreenToClient(self.host, &mut p) == 0 {
                        return Err("桌面图标层已更换，请重新打开分组".into());
                    }
                    HWND_TOP
                } else if self.topmost {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                };
                let flags = SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | if first {
                        SWP_FRAMECHANGED
                    } else {
                        SWP_NOZORDER
                    };
                if SetWindowPos(self.hwnd, order, p.x, p.y, w, h, flags) == 0 {
                    return Err(error("调整分组位置"));
                }

                // 跨屏定位后取新 DPI，折叠状态直接以当前窗口高度限幅。
                self.clip(w, h, diameter(radius, GetDpiForWindow(self.hwnd), w, h))
            })
        }

        pub fn reveal_region(&self, (x, y, w, h): Bounds) -> Result<(), String> {
            unsafe {
                let region = windows_sys::Win32::Graphics::Gdi::CreateRectRgn(x, y, x + w, y + h);
                if region.is_null() {
                    return Err(error("创建格子可见区域"));
                }
                if SetWindowRgn(self.hwnd, region, 1) == 0 {
                    DeleteObject(region);
                    return Err(error("更新格子可见区域"));
                }
            }
            // Invalidate the rounded-region cache so even radius zero can be restored.
            self.region.set(Some((-1, -1, -1)));
            Ok(())
        }

        fn clip(&self, w: i32, h: i32, diameter: i32) -> Result<(), String> {
            let next = (diameter > 0).then_some((w, h, diameter));
            if self.region.get() == next {
                return Ok(());
            }
            unsafe {
                let rgn = if diameter == 0 {
                    null_mut() // 删除旧裁剪，同时恢复四角命中区域。
                } else {
                    let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter);
                    if rgn.is_null() {
                        return Err(error("创建格子圆角"));
                    }
                    rgn
                };
                // 成功后系统拥有新区并回收旧区。失败时仅销毁尚未交给系统的区域。
                if SetWindowRgn(self.hwnd, rgn, 1) == 0 {
                    let reason = error("更新格子圆角");
                    if !rgn.is_null() {
                        DeleteObject(rgn);
                    }
                    return Err(reason);
                }
            }
            self.region.set(next);
            Ok(())
        }

        pub fn raise(&self) {
            if !self.valid() {
                return;
            }
            unsafe {
                let mut after = HWND_TOP;
                if self.topmost {
                    after = HWND_TOPMOST;
                } else if !self.embedded() {
                    // 只跨过本应用相邻的工具窗，不盖住排在它们前面的其他程序。
                    let first = GetWindow(self.hwnd, GW_HWNDPREV);
                    after = first;
                    while !after.is_null()
                        && owned(after)
                        && GetWindowLongW(after, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
                    {
                        after = GetWindow(after, GW_HWNDPREV);
                    }
                    if first == after {
                        return;
                    }
                    if !after.is_null()
                        && GetWindowLongW(after, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0
                    {
                        after = HWND_TOP;
                    }
                }
                SetWindowPos(
                    self.hwnd,
                    after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }

    impl Drop for Layer {
        fn drop(&mut self) {
            if !owned(self.hwnd) {
                return;
            }
            unsafe {
                RemoveWindowSubclass(self.hwnd, Some(box_frame), BOX_FRAME);
                let visible = GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_VISIBLE;
                if self.region.get().is_some() {
                    SetWindowRgn(self.hwnd, null_mut(), 0);
                }
                if self.embedded() && GetParent(self.hwnd) == self.host {
                    SetParent(self.hwnd, null_mut());
                    if GetParent(self.hwnd) == self.host {
                        return;
                    }
                }
                let _ = set_style(self.hwnd, GWL_STYLE, (self.style & !WS_VISIBLE) | visible);
                let _ = set_style(self.hwnd, GWL_EXSTYLE, self.extended);
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::diameter;

        #[test]
        fn corner_diameter_respects_dpi_and_folded_size() {
            assert_eq!(diameter(0, 144, 320, 44), 0);
            assert_eq!(diameter(-1, 96, 320, 44), 0);
            assert_eq!(diameter(12, 144, 320, 200), 36);
            assert_eq!(diameter(24, 120, 300, 55), 55);
            assert_eq!(diameter(24, 192, 35, 120), 35);
            assert_eq!(diameter(100, 96, 320, 200), 48);
        }
    }
}

#[cfg(not(windows))]
pub use unsupported::*;

#[cfg(not(windows))]
mod unsupported {
    pub fn cursor_area() -> Option<(i32, i32, i32, i32)> {
        None
    }
    pub fn window_bounds(_: &slint::Window) -> Option<(i32, i32, i32, i32)> {
        None
    }
    pub fn window_appearance(_: &slint::Window, _: i32, _: bool) {}
    pub fn with_desktop_dpi<T>(create: impl FnOnce() -> T) -> T {
        create()
    }
    pub fn cursor() -> (i32, i32) {
        (0, 0)
    }
    pub fn work_areas() -> Vec<(i32, i32, i32, i32)> {
        Vec::new()
    }
    pub struct Layer;
    impl Layer {
        pub fn attach(_: &slint::Window) -> Result<Self, String> {
            Err("仅 Windows 支持桌面分组".into())
        }
        pub fn set_rect(&self, _: i32, _: i32, _: i32, _: i32, _: i32) -> Result<(), String> {
            Err("仅 Windows 支持桌面分组".into())
        }
        pub fn reveal_region(&self, _: (i32, i32, i32, i32)) -> Result<(), String> {
            Ok(())
        }
        pub fn raise(&self) {}
        pub fn set_opacity(&self, _: i32) {}
        pub fn valid(&self) -> bool {
            false
        }
        pub fn rect(&self) -> (i32, i32, i32, i32) {
            (0, 0, 0, 0)
        }
        pub fn embedded(&self) -> bool {
            false
        }
        pub fn hwnd(&self) -> isize {
            0
        }
    }
}

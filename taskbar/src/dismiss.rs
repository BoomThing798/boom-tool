//! Explorer forwards tray clicks to another process. Its popup can own focus,
//! so WA_INACTIVE alone cannot distinguish a menu from an outside click.
use super::*;
use windows_sys::Win32::UI::Input::*;

pub struct Watch {
    host: HWND,
    pub context: Option<tray_menu::Context>,
    panel: HWND,
}

unsafe fn register(target: HWND) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if target.is_null() {
            RIDEV_REMOVE
        } else {
            RIDEV_INPUTSINK
        },
        hwndTarget: target,
    };
    RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as _) != 0
}
impl Watch {
    pub unsafe fn start(panel: HWND) -> Option<Self> {
        if !register(panel) {
            return None;
        }
        let host = std::env::var("BOOM_DOCK_HOST")
            .ok()
            .and_then(|v| v.parse::<isize>().ok())
            .unwrap_or_default() as HWND;
        Some(Self {
            host,
            context: None,
            panel,
        })
    }
    pub unsafe fn cancel(&mut self) {
        if let Some(mut c) = self.context.take() {
            c.cancel(self.panel);
        }
    }
    pub unsafe fn begin(&mut self, item: &tray::Item, anchor: POINT) {
        self.cancel();
        self.context = Some(tray_menu::Context::new(self.panel, anchor, item.origin()));
        self.allow_host(item);
    }
    pub unsafe fn allow_host(&self, item: &tray::Item) {
        if self.host.is_null() {
            return;
        }
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
            hWnd: self.host,
            uID: 1,
            ..Default::default()
        };
        let mut rect = RECT::default();
        let pt = item.origin();
        if item.name.starts_with("Boom 桌面")
            || item.name.starts_with("Boom Desktop")
            || (Shell_NotifyIconGetRect(&id, &mut rect) == 0 && PtInRect(&rect, pt) != 0)
        {
            let mut pid = 0;
            if GetWindowThreadProcessId(self.host, &mut pid) != 0 && pid != 0 {
                AllowSetForegroundWindow(pid);
            }
        }
    }
    pub unsafe fn outside(&mut self, panel: HWND, dock: HWND, input: isize) -> bool {
        let mut event = RAWINPUT::default();
        let mut len = size_of::<RAWINPUT>() as u32;
        if GetRawInputData(
            input as _,
            RID_INPUT,
            (&mut event as *mut RAWINPUT).cast(),
            &mut len,
            size_of::<RAWINPUTHEADER>() as _,
        ) == u32::MAX
            || event.header.dwType != RIM_TYPEMOUSE
            || event.data.mouse.Anonymous.Anonymous.usButtonFlags as u32
                & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN)
                == 0
        {
            return false;
        }
        let pos = GetMessagePos();
        let point = POINT {
            x: pos as i16 as i32,
            y: (pos >> 16) as i16 as i32,
        };
        self.dismiss_at(panel, dock, WindowFromPoint(point))
    }
    pub(super) unsafe fn dismiss_at(&mut self, panel: HWND, dock: HWND, target: HWND) -> bool {
        if self.context.as_mut().is_some_and(|c| c.contains(target)) {
            return false;
        }
        self.cancel();
        if target == panel {
            return false;
        }
        // The Dock handles its own toggle on button-up.
        target != dock
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            self.cancel();
            register(null_mut());
        }
    }
}

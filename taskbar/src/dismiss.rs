//! Explorer forwards tray clicks to another process. Its popup can own focus,
//! so WA_INACTIVE alone cannot distinguish a menu from an outside click.
use super::*;
use windows_sys::Win32::UI::Input::*;

pub struct Watch {
    host: HWND,
    pub context: bool,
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
            context: false,
        })
    }
    pub unsafe fn begin(&mut self, name: &str) {
        self.context = true;
        // Only delegate foreground access to our own tray owner, never all processes.
        if name.starts_with("Boom 桌面") || name.starts_with("Boom Desktop") {
            let mut pid = 0;
            if GetWindowThreadProcessId(self.host, &mut pid) != 0 && pid != 0 {
                AllowSetForegroundWindow(pid);
            }
        }
    }
    pub unsafe fn outside(&self, panel: HWND, dock: HWND, input: isize) -> bool {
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
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            return false;
        }
        let target = WindowFromPoint(point);
        if target == panel {
            return false;
        }
        // Leave native menu selections and submenus to their own menu loop.
        let mut class = [0u16; 16];
        let n = GetClassNameW(target, class.as_mut_ptr(), class.len() as i32);
        if n == 6 && class[..6].iter().copied().eq("#32768".encode_utf16()) {
            return false;
        }
        if self.context && !self.host.is_null() {
            let tid = GetWindowThreadProcessId(self.host, null_mut());
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as _,
                ..Default::default()
            };
            if tid != 0 && GetGUIThreadInfo(tid, &mut info) != 0 && info.hwndMenuOwner == self.host
            {
                PostMessageW(self.host, WM_CANCELMODE, 0, 0);
            }
        }
        // The Dock handles its own toggle on button-up.
        target != dock
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            register(null_mut());
        }
    }
}

//! Non-activating window list for a single running Dock app.
use super::*;
use std::time::{Duration, Instant};

pub const TIMER: usize = 44;
const LEAVE: Duration = Duration::from_millis(220);
pub struct Entry {
    pub hwnd: HWND,
    pub pid: u32,
    pub title: String,
}
impl Entry {
    pub unsafe fn valid(&self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.hwnd, &mut pid) != 0
            && pid == self.pid
            && IsWindowVisible(self.hwnd) != 0
    }
}
pub unsafe fn entries(group: &[HWND], fallback: &str) -> Vec<Entry> {
    group
        .iter()
        .filter_map(|&hwnd| {
            let mut pid = 0;
            if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || IsWindowVisible(hwnd) == 0 {
                return None;
            }
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as _);
            let title = if n > 0 {
                String::from_utf16_lossy(&buf[..n as usize])
            } else {
                fallback.to_owned()
            };
            Some(Entry { hwnd, pid, title })
        })
        .collect()
}

pub struct Picker {
    pub index: usize,
    pub center: i32,
    pub path: PathBuf,
    pub windows: Vec<Entry>,
    pub icon: Option<tiny_skia::Pixmap>,
    pub top: usize,
    last_inside: Instant,
}
impl Picker {
    pub unsafe fn new(apps: &apps::Apps, index: usize, center: i32, name: &str) -> Option<Self> {
        let path = &apps.list.get(index)?.path;
        let group = apps.groups.get(path)?;
        if group.len() < 2 {
            return None;
        }
        let windows = entries(group, name);
        if windows.len() < 2 {
            return None;
        }
        let active = GetForegroundWindow();
        let top = windows
            .iter()
            .position(|w| w.hwnd == active)
            .unwrap_or(0)
            .saturating_sub(launcher::ROWS - 1);
        Some(Self {
            index,
            center,
            path: path.clone(),
            windows,
            icon: apps.icons.get(path).cloned(),
            top,
            last_inside: Instant::now(),
        })
    }
    pub fn rows(&self) -> usize {
        self.windows.len().min(launcher::ROWS)
    }
    pub fn scroll(&mut self, delta: isize) {
        self.top = self
            .top
            .saturating_add_signed(delta)
            .min(self.windows.len() - self.rows());
    }
    pub fn stale(&self, apps: &apps::Apps, visible: std::ops::Range<usize>) -> bool {
        !visible.contains(&self.index)
            || apps
                .list
                .get(self.index)
                .is_none_or(|a| a.path != self.path)
            || apps.groups.get(&self.path).is_none_or(|group| {
                !self
                    .windows
                    .iter()
                    .map(|w| w.hwnd)
                    .eq(group.iter().copied())
            })
    }
    pub fn expired(&mut self, inside: bool, now: Instant) -> bool {
        if inside {
            self.last_inside = now;
        }
        now.duration_since(self.last_inside) >= LEAVE
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crossing_gap_and_scrolling() {
        let t = Instant::now();
        let mut picker = Picker {
            index: 0,
            center: 100,
            path: "test".into(),
            icon: None,
            top: 0,
            last_inside: t,
            windows: (1..=10)
                .map(|i| Entry {
                    hwnd: i as HWND,
                    pid: 1,
                    title: i.to_string(),
                })
                .collect(),
        };
        assert!(!picker.expired(false, t + Duration::from_millis(150)));
        assert!(!picker.expired(true, t + Duration::from_millis(200)));
        assert!(picker.expired(false, t + Duration::from_millis(450)));
        picker.scroll(20);
        assert_eq!(picker.windows[picker.top + picker.rows() - 1].title, "10");
        picker.scroll(-20);
        assert_eq!(picker.top, 0);
    }
}

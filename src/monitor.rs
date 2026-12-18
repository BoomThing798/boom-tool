//! 整机 CPU 使用率取相邻两次系统计数之差，内存取当前物理内存。
use crate::{AppWindow, Usage};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::GetSystemTimes,
    },
};

// 收纳格子使用 SQLite 自增的正整数，组件只借用独立窗口和布局。
pub const ID: i64 = -1;
pub fn panel() -> crate::Partition {
    crate::Partition {
        id: ID as i32,
        title: crate::i18n::choose("系统监控", "System monitor").into(),
        mapped: true,
        pinned: true,
        ..Default::default()
    }
}

fn times() -> Option<(u64, u64)> {
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let value = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    Some((value(idle), value(kernel) + value(user)))
}
fn percent((idle, total): (u64, u64), (next_idle, next_total): (u64, u64)) -> Option<i32> {
    let span = next_total.checked_sub(total)?;
    let busy = span.checked_sub(next_idle.checked_sub(idle)?)?;
    (span > 0).then(|| (busy as f64 * 100. / span as f64).round() as i32)
}

#[derive(Default)]
pub struct Meter {
    last: Option<(u64, u64)>,
    next: Option<Instant>,
}
impl Meter {
    pub fn sample(&mut self, w: &AppWindow) -> bool {
        if !w.get_options().monitor && !(w.get_modal() == 6 && w.get_settings_page() == 4) {
            *self = Self::default();
            return false;
        }
        let now = Instant::now();
        if self.next.is_some_and(|t| now < t) {
            return false;
        }
        self.next = Some(now + Duration::from_secs(1));
        let reading = times();
        let cpu = self
            .last
            .zip(reading)
            .and_then(|(a, b)| percent(a, b))
            .unwrap_or(-1);
        self.last = reading;
        let mut usage = Usage {
            cpu,
            ram: -1,
            memory: "".into(),
        };
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 && mem.ullTotalPhys > 0 {
            let used = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys);
            usage.ram = (used as f64 * 100. / mem.ullTotalPhys as f64).round() as i32;
            let gib = 1073741824.;
            usage.memory = format!(
                "{:.1} / {:.1} GB",
                used as f64 / gib,
                mem.ullTotalPhys as f64 / gib
            )
            .into();
        }
        w.set_usage(usage);
        true
    }
}
#[test]
fn cpu_uses_deltas_and_ignores_invalid_samples() {
    assert_eq!(percent((50, 200), (80, 300)), Some(70));
    assert_eq!(percent((50, 200), (50, 200)), None);
    assert_eq!(percent((50, 200), (51, 199)), None);
    assert_eq!(percent((50, 200), (70, 210)), None);
}

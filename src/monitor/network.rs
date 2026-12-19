use std::{collections::HashMap, time::Instant};
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2};
type Counters = HashMap<u64, (u64, u64)>;
fn counters() -> Option<Counters> {
    let mut table = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return None;
    }
    // IP Helper returns a variable-length array owned by the caller.
    let rows = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).Table)
                .cast::<windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let stats = rows
        .iter()
        .filter(|r| r.OperStatus == 1 && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0)
        .map(|r| (unsafe { r.InterfaceLuid.Value }, (r.InOctets, r.OutOctets)))
        .collect();
    unsafe {
        FreeMibTable(table.cast());
    }
    Some(stats)
}
#[derive(Default)]
pub struct Network(Option<(Instant, Counters)>);
impl Network {
    pub fn sample(&mut self) -> Option<(f64, f64)> {
        let current = counters()?;
        let now = Instant::now();
        let previous = self.0.replace((now, current));
        let (then, old) = previous?;
        let elapsed = now.duration_since(then).as_secs_f64();
        if elapsed < 0.01 {
            return None;
        }
        let (down, up) = delta(&old, &self.0.as_ref()?.1);
        Some((down as f64 / elapsed, up as f64 / elapsed))
    }
}
fn delta(old: &Counters, new: &Counters) -> (u64, u64) {
    new.iter()
        .filter_map(|(id, (a, b))| {
            old.get(id)
                .map(|(x, y)| (a.saturating_sub(*x), b.saturating_sub(*y)))
        })
        .fold((0, 0), |(d, u), (a, b)| (d + a, u + b))
}
pub fn rate(n: f64) -> String {
    if n >= 1048576. {
        format!("{:.1} MB/s", n / 1048576.)
    } else {
        format!("{:.0} KB/s", n / 1024.)
    }
}
#[test]
fn reset_and_new_adapters_do_not_spike() {
    let a = Counters::from([(1, (100, 300)), (2, (900, 800))]);
    let b = Counters::from([(1, (142, 3)), (3, (1000000, 2000000))]);
    assert_eq!(delta(&a, &b), (42, 0));
    assert_eq!(rate(1572864.), "1.5 MB/s");
}

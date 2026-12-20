//! Desktop coordinates belong to Explorer. Only adjust overlapping icons in manual
//! arrangement mode. Restore only if both the item and our last placement still match.
use super::{
    null, null_mut, w, FindWindowExW, GetShellWindow, GetSystemMetrics, IsWindowVisible,
    ScreenToClient, HWND, RECT, SM_CXSCREEN, SM_CYSCREEN,
};
use std::{collections::HashMap, sync::mpsc, thread};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{POINT, S_FALSE},
        System::{Com::*, Variant::VARIANT},
        UI::Shell::*,
    },
};

pub unsafe fn desktop_view() -> Option<HWND> {
    let mut container = GetShellWindow();
    let mut worker = null_mut();
    for _ in 0..64 {
        if container.is_null() {
            break;
        }
        let view = FindWindowExW(container, null_mut(), w!("SHELLDLL_DefView"), null());
        if !view.is_null() && IsWindowVisible(view) != 0 {
            return Some(view);
        }
        worker = FindWindowExW(null_mut(), worker, w!("WorkerW"), null());
        container = worker;
    }
    None
}
pub unsafe fn list() -> HWND {
    desktop_view().map_or(null_mut(), |view| {
        FindWindowExW(view, null_mut(), w!("SysListView32"), null())
    })
}
type Pos = (i32, i32);
type Moves = HashMap<Vec<u8>, (Pos, Pos)>;
#[derive(Default)]
pub struct Worker(Option<(mpsc::Sender<Option<RECT>>, thread::JoinHandle<()>)>);
impl Worker {
    pub fn request(&mut self, zone: Option<RECT>) {
        if self.0.is_none() && zone.is_none() {
            return;
        }
        let (tx, _) = self.0.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let handle = thread::spawn(move || unsafe {
                if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                    return;
                }
                let mut moved = Moves::new();
                while let Ok(zone) = rx.recv() {
                    let latest = rx.try_iter().last().unwrap_or(zone);
                    adjust(latest, &mut moved);
                }
                if !moved.is_empty() {
                    adjust(None, &mut moved);
                }
                CoUninitialize();
            });
            (tx, handle)
        });
        let _ = tx.send(zone);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some((tx, h)) = self.0.take() {
            drop(tx);
            let _ = h.join();
        }
    }
}
unsafe fn desktop() -> Option<IFolderView> {
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
    let mut hwnd = 0;
    let d = windows
        .FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )
        .ok()?;
    let p: IServiceProvider = d.cast().ok()?;
    let b: IShellBrowser = p.QueryService(&SID_STopLevelBrowser).ok()?;
    b.QueryActiveShellView().ok()?.cast().ok()
}
struct Item(*mut Common::ITEMIDLIST);
impl Drop for Item {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}
struct Grid {
    zone: Option<RECT>,
    step: Pos,
    screen: RECT,
}
impl Grid {
    fn overlaps(&self, (x, y): Pos) -> bool {
        let (w, h) = self.step;
        self.zone
            .is_some_and(|r| x < r.right + w / 3 && x + w > r.left && y < r.bottom && y + h > r.top)
    }
    fn free(&self, (x, y): Pos, occupied: &[Pos]) -> bool {
        let (w, h) = self.step;
        x >= self.screen.left
            && y >= self.screen.top
            && x + w <= self.screen.right
            && y + h <= self.screen.bottom
            && !self.overlaps((x, y))
            && !occupied
                .iter()
                .any(|&(a, b)| (a - x).abs() < w * 3 / 4 && (b - y).abs() < h * 3 / 4)
    }
    fn nearest(&self, (x, y): Pos, occupied: &[Pos]) -> Option<Pos> {
        let (w, h) = self.step;
        for radius in 1i32..=10 {
            for dx in -radius..=radius {
                let dy = radius - dx.abs();
                for new in [(x + dx * w, y + dy * h), (x + dx * w, y - dy * h)] {
                    if self.free(new, occupied) {
                        return Some(new);
                    }
                }
            }
        }
        None
    }
}
unsafe fn adjust(mut zone: Option<RECT>, moved: &mut Moves) -> Option<()> {
    if zone.is_none() && moved.is_empty() {
        return Some(());
    }
    let list = list();
    if list.is_null() {
        return None;
    }
    let mut origin = super::POINT::default();
    if ScreenToClient(list, &mut origin) == 0 {
        return None;
    }
    let view = desktop()?;
    let manual = || (view.vtable().GetAutoArrange)(view.as_raw()) == S_FALSE;
    if !manual() {
        return None;
    }
    let mut spacing = POINT::default();
    view.GetSpacing(&mut spacing).ok()?;
    if !(20..=1024).contains(&spacing.x) || !(20..=1024).contains(&spacing.y) {
        return None;
    }
    if let Some(r) = &mut zone {
        r.left += origin.x;
        r.right += origin.x;
        r.top += origin.y;
        r.bottom += origin.y;
    }
    let mut work = RECT::default();
    if super::SystemParametersInfoW(
        super::SPI_GETWORKAREA,
        0,
        (&mut work as *mut RECT).cast(),
        0,
    ) == 0
    {
        work.right = GetSystemMetrics(SM_CXSCREEN);
        work.bottom = GetSystemMetrics(SM_CYSCREEN);
    }
    let grid = Grid {
        zone,
        step: (spacing.x, spacing.y),
        screen: RECT {
            left: origin.x + work.left,
            top: origin.y + work.top,
            right: origin.x + work.right,
            bottom: origin.y + work.bottom,
        },
    };
    let mut items = vec![];
    let mut positions = vec![];
    let count = view.ItemCount(SVGIO_ALLVIEW).ok()?;
    for i in 0..count {
        let item = Item(view.Item(i).ok()?);
        if item.0.is_null() {
            return None;
        }
        let pt = view.GetItemPosition(item.0).ok()?;
        items.push(item);
        positions.push((pt.x, pt.y));
    }
    let mut ids = vec![];
    let mut points = vec![];
    let mut previous = vec![];
    let mut next = Moves::new();
    for (i, item) in items.iter().enumerate() {
        let pos = positions[i];
        if moved.is_empty() && !grid.overlaps(pos) {
            continue;
        }
        let key = std::slice::from_raw_parts(item.0.cast::<u8>(), ILGetSize(Some(item.0)) as usize);
        let original = moved
            .get(key)
            .filter(|(_, last)| *last == pos)
            .map(|(old, _)| *old);
        let new = if let Some(old) = original.filter(|old| grid.free(*old, &positions)) {
            old
        } else if grid.overlaps(pos) {
            grid.nearest(pos, &positions).unwrap_or(pos)
        } else {
            pos
        };
        let old = original.unwrap_or(pos);
        if new != old {
            next.insert(key.to_vec(), (old, new));
        }
        if new != pos {
            previous.push(pos);
            ids.push(item.0.cast_const());
            points.push(POINT { x: new.0, y: new.1 });
            positions[i] = new;
        }
    }
    if !ids.is_empty() {
        if !manual() || view.ItemCount(SVGIO_ALLVIEW).ok()? != count {
            return None;
        }
        // A drag can complete while COM is enumerating the folder.
        for (item, before) in ids.iter().zip(previous) {
            let current = view.GetItemPosition(*item).ok()?;
            if (current.x, current.y) != before {
                return None;
            }
        }
        view.SelectAndPositionItems(
            ids.len() as _,
            ids.as_ptr(),
            Some(points.as_ptr()),
            (SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0) as _,
        )
        .ok()?;
    }
    *moved = next;
    Some(())
}
#[test]
fn moves_only_into_free_cells() {
    let g = Grid {
        zone: Some(RECT {
            left: 300,
            right: 600,
            top: 50,
            bottom: 200,
        }),
        step: (100, 100),
        screen: RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        },
    };
    assert!(g.overlaps((400, 100)));
    assert!(!g.overlaps((100, 100)));
    let occupied = [(400, 100), (400, 200)];
    let dest = g.nearest((400, 100), &occupied).unwrap();
    assert!(!g.overlaps(dest) && !occupied.contains(&dest));
}

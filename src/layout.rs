//! 格子位置使用虚拟桌面物理像素。工作区变更时仅切换坐标，保留外观与交互设置。
use crate::storage::Storage;

/// 左、上、宽、高。主显示器左侧或上方的工作区可以有负坐标。
pub type Rect = (i32, i32, i32, i32);

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub area: Rect,
    pub folded: bool,
    pub theme: Option<bool>,
    pub list: bool,
    pub locked: bool,
    pub opacity: i32,
}

pub fn default_layout(n: usize, screen: Rect, scale: f32) -> Layout {
    let (x, y, sw, sh) = screen;
    let scale = if scale.is_finite() && scale > 0.0 {
        scale.min(16.0)
    } else {
        1.0
    };
    let px = |v: f32| ((v * scale).round() as i32).max(1);
    let margin = px(20.).min(sw.max(1) / 8).min(sh.max(1) / 10);
    let gap = px(14.).min(sh.max(1) / 10);
    let width = px(375.).min(sw.max(1) - 2 * margin);
    let height = px(235.).min(((sh.max(1) - 2 * margin - 2 * gap) / 3).max(1));
    let rows = ((sh.max(1) - 2 * margin + gap) / (height + gap)).max(1) as usize;
    let cols = ((sw.max(1) - 2 * margin + gap) / (width + gap)).max(1) as usize;
    // 第一列从右上方往下排列。工作区放满后错开标题栏，仍能拖动下一层格子。
    let col = (n / rows % cols) as i32;
    let row = (n % rows) as i32;
    let offset = (n / rows / cols % 7) as i32 * px(22.);
    let left = x.saturating_add(sw.max(1) - margin - width - col * (width + gap) - offset);
    let top = y
        .saturating_add(margin + row * (height + gap))
        .saturating_add(offset);
    Layout {
        area: fit((left, top, width, height), &[screen]),
        folded: false,
        theme: None,
        list: false,
        locked: false,
        opacity: 90,
    }
}

fn edges((x, y, w, h): Rect) -> (i64, i64, i64, i64) {
    let (x, y) = (i64::from(x), i64::from(y));
    (x, y, x + i64::from(w), y + i64::from(h))
}

/// 优先取相交面积最大的工作区，其次取最近的。
pub(crate) fn work_area(rect: Rect, areas: &[Rect]) -> Option<Rect> {
    let (left, top, right, bottom) = edges(rect);
    areas
        .iter()
        .copied()
        .filter(|a| a.2 > 0 && a.3 > 0)
        .min_by_key(|&area| {
            let (l, t, r, b) = edges(area);
            let dx = right.min(r) - left.max(l);
            let dy = bottom.min(b) - top.max(t);
            (-(dx.max(0) * dy.max(0)), -dx.min(0) - dy.min(0))
        })
}

pub fn fit((x, y, width, height): Rect, areas: &[Rect]) -> Rect {
    let rect = (x, y, width.max(1), height.max(1));
    let best = work_area(rect, areas);
    let Some((ax, ay, aw, ah)) = best else {
        return rect;
    };
    let w = rect.2.min(aw);
    let h = rect.3.min(ah);
    (
        x.clamp(ax, ax.saturating_add(aw - w)),
        y.clamp(ay, ay.saturating_add(ah - h)),
        w,
        h,
    )
}

/// 只移动抓住的边。以按下时的显示器为界，避免跨屏后对边跳动。
pub fn resize(
    initial: Rect,
    minimum: (i32, i32),
    edge: i32,
    delta: (i32, i32),
    scale: f32,
    areas: &[Rect],
) -> Rect {
    let Some((ax, ay, aw, ah)) = work_area(initial, areas) else {
        return initial;
    };
    let (x, y, w, h) = initial;
    let axis = |pos: i32, size: i32, shift: i32, lo: i32, hi: i32, min: i32, dir: i32| {
        let end = pos + size;
        let min = ((min as f32 * scale).round() as i32).min(size);
        match dir {
            1 => {
                let start = (pos + shift).clamp(lo.min(pos), end - min);
                (start, end - start)
            }
            2 => (pos, (size + shift).clamp(min, (hi - pos).max(size))),
            _ => (pos, size),
        }
    };
    let (x, w) = axis(x, w, delta.0, ax, ax + aw, minimum.0, edge & 3);
    let (y, h) = axis(y, h, delta.1, ay, ay + ah, minimum.1, (edge >> 2) & 3);
    (x, y, w, h)
}

pub fn spacing(scale: f32) -> i32 {
    (10. * scale).round().max(1.) as i32
}

/// 拖动途中独立比较两轴上的最近边缘。平行边对齐，相向边留白。
pub fn snap(rect: Rect, areas: &[Rect], others: &[Rect], space: i32) -> Rect {
    let space = i64::from(space);
    let (left, top, right, bottom) = edges(rect);
    let mut dx = None;
    let mut dy = None;
    let consider = |best: &mut Option<i64>, delta: i64, distance: i64| {
        if delta.abs() <= distance && best.is_none_or(|old| delta.abs() < old.abs()) {
            *best = Some(delta);
        }
    };
    for (targets, boxes) in [(areas, false), (others, true)] {
        for &target in targets {
            if target.2 <= 0 || target.3 <= 0 {
                continue;
            }
            let (l, t, r, b) = edges(target);
            // 相邻格子之间通常有十几像素间距，允许隔着这段间距对齐同一边。
            let gap = if boxes { space * 2 + 4 } else { 0 };
            if bottom.min(b) + gap > top.max(t) {
                consider(&mut dx, l - left, space);
                consider(&mut dx, r - right, space);
                if boxes {
                    consider(&mut dx, l - right - space, space + 3);
                    consider(&mut dx, r - left + space, space + 3);
                }
            }
            if right.min(r) + gap > left.max(l) {
                consider(&mut dy, t - top, space);
                consider(&mut dy, b - bottom, space);
                if boxes {
                    consider(&mut dy, t - bottom - space, space + 3);
                    consider(&mut dy, b - top + space, space + 3);
                }
            }
        }
    }
    (
        rect.0.saturating_add(dx.unwrap_or(0) as i32),
        rect.1.saturating_add(dy.unwrap_or(0) as i32),
        rect.2,
        rect.3,
    )
}

/// 只修复已贴边的一列或一行。先往下/右让位，边界空间不足时反向调整。
/// 重叠摆放、已锁定和原本留有足够间隔的格子不主动重排。
pub fn separate(rects: &mut [Rect], locked: &[bool], areas: &[Rect], space: i32) {
    for vertical in [true, false] {
        let project = |(x, y, w, h): Rect| if vertical { (y, h, x, w) } else { (x, w, y, h) };
        let mut order: Vec<_> = (0..rects.len()).collect();
        order.sort_by_key(|&i| project(rects[i]).0);
        let mut pairs = vec![];
        for (n, &a) in order.iter().enumerate() {
            let (start, size, cross, width) = project(rects[a]);
            for &b in &order[n + 1..] {
                let (pos, _, other, len) = project(rects[b]);
                let gap = pos - (start + size);
                if gap >= space {
                    break;
                }
                if gap >= -2 && other + len > cross && cross + width > other {
                    pairs.push((a, b));
                }
            }
        }
        for reverse in [false, true] {
            if reverse {
                pairs.reverse();
            }
            for &(a, b) in &pairs {
                let (start, size, ..) = project(rects[a]);
                let missing = start + size + space - project(rects[b]).0;
                if missing <= 0 {
                    continue;
                }
                let (i, delta) = if reverse { (a, -missing) } else { (b, missing) };
                if locked[i] {
                    continue;
                }
                let mut next = rects[i];
                if vertical {
                    next.1 += delta;
                } else {
                    next.0 += delta;
                }
                if fit(next, areas) == next {
                    rects[i] = next;
                }
            }
        }
    }
}

fn position_key(id: i64, areas: &[Rect]) -> String {
    use std::fmt::Write;
    let mut displays = areas.to_vec();
    displays.sort_unstable();
    displays.dedup();
    let mut key = format!("grid.{id}.position");
    for (x, y, w, h) in displays {
        let _ = write!(key, "/{x},{y},{w},{h}");
    }
    key
}

fn numbers<const N: usize>(text: &str) -> Option<[i32; N]> {
    let mut parts = text.split(',');
    let mut parsed = [0; N];
    for n in &mut parsed {
        *n = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(parsed)
}

pub fn list_view(db: &Storage, id: i64) -> Result<bool, String> {
    match db.get(&format!("grid.{id}.view"))?.as_deref() {
        Some(v) => Ok(v == "list"),
        None => saved_list(db, id),
    }
}

pub fn saved_list(db: &Storage, id: i64) -> Result<bool, String> {
    Ok(db
        .get(&format!("grid.{id}.style"))?
        .as_deref()
        .and_then(numbers::<5>)
        .is_some_and(|s| s[2] == 1))
}

// Preserve screen affinity and relative travel, so a right-aligned box stays right-aligned.
fn adapt(old: Rect, new: Rect, rect: Rect) -> Rect {
    let axis = |a: i32, b: i32, p: i32, len: i32, from: i32, to: i32| {
        let span = (from - len).max(1);
        let pos = (p as i64 - a as i64).clamp(0, span as i64);
        b.saturating_add(((pos * (to - len).max(0) as i64 + span as i64 / 2) / span as i64) as i32)
    };
    (
        axis(old.0, new.0, rect.0, rect.2, old.2, new.2),
        axis(old.1, new.1, rect.1, rect.3, old.3, new.3),
        rect.2.min(new.2),
        rect.3.min(new.3),
    )
}

pub fn load(db: &Storage, id: i64, areas: &[Rect], fallback: Layout) -> Result<Layout, String> {
    let mut value = fallback;
    value.opacity = crate::catalog::pref(db, "opacity", fallback.opacity, 100)?.max(60);
    if let Some([x, y, w, h]) = db
        .get(&position_key(id, areas))?
        .as_deref()
        .and_then(numbers)
        && w > 0
        && h > 0
    {
        value.area = (x, y, w, h);
    } else if let Some([ax, ay, aw, ah, x, y, w, h]) = db
        .get(&format!("grid.{id}.anchor"))?
        .as_deref()
        .and_then(numbers)
        && aw > 0
        && ah > 0
        && w > 0
        && h > 0
        && let Some(&new) = areas.iter().find(|a| a.0 == ax && a.1 == ay).or_else(|| {
            areas
                .iter()
                .find(|a| ax < 0 && a.0 < 0 && a.1 == ay && a.0 + a.2 == ax + aw)
        })
    {
        value.area = adapt((ax, ay, aw, ah), new, (x, y, w, h));
    }
    value.area = fit(value.area, areas);
    if let Some([folded, dark, list, locked, opacity]) = db
        .get(&format!("grid.{id}.style"))?
        .as_deref()
        .and_then(numbers)
        && (0..=3).contains(&dark)
        && [folded, list, locked]
            .into_iter()
            .all(|flag| matches!(flag, 0 | 1))
        && (0..=100).contains(&opacity)
    {
        value.folded = folded != 0;
        // 0.4 的 0/1 为固定明暗，升级后默认跟随统一风格。
        value.theme = match dark {
            2 => Some(false),
            3 => Some(true),
            _ => None,
        };
        value.list = list != 0;
        value.locked = locked != 0;
        value.opacity = opacity;
    }
    Ok(value)
}

pub fn save(db: &Storage, id: i64, areas: &[Rect], layout: Layout) -> Result<(), String> {
    let (x, y, w, h) = layout.area;
    let style = format!(
        "{},{},{},{},{}",
        layout.folded as u8,
        match layout.theme {
            None => 0,
            Some(false) => 2,
            Some(true) => 3,
        },
        layout.list as u8,
        layout.locked as u8,
        layout.opacity.clamp(0, 100)
    );
    let mut keys = vec![
        (position_key(id, areas), format!("{x},{y},{w},{h}")),
        (format!("grid.{id}.style"), style),
    ];
    if let Some((ax, ay, aw, ah)) = work_area(layout.area, areas) {
        keys.push((
            format!("grid.{id}.anchor"),
            format!("{ax},{ay},{aw},{ah},{x},{y},{w},{h}"),
        ));
    }
    // Opening an unchanged desktop should never flush one transaction per widget.
    for (key, value) in &keys {
        if db.get(key)?.as_ref() != Some(value) {
            return db.set_many(&keys);
        }
    }
    Ok(())
}

/// 只更新每个格子保存的不透明度，保持布局、锁定与单格主题。
pub fn all_opacity(db: &Storage, value: i32) -> Result<(), String> {
    let mut changes = vec![("opacity".to_string(), value.to_string())];
    for group in db.groups()? {
        let key = format!("grid.{}.style", group.id);
        if let Some([f, d, l, k, _]) = db.get(&key)?.as_deref().and_then(numbers) {
            changes.push((key, format!("{f},{d},{l},{k},{value}")));
        }
    }
    db.set_many(&changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: Rect = (0, 0, 1920, 1040);
    const LEFT: Rect = (-1600, -80, 1600, 900);

    #[test]
    fn resize_all_edges_and_corners_keep_opposite_edges_fixed() {
        let start = (100, 100, 400, 300);
        for (edge, expected) in [
            (1, (120, 100, 380, 300)),
            (2, (100, 100, 420, 300)),
            (4, (100, 130, 400, 270)),
            (8, (100, 100, 400, 330)),
            (5, (120, 130, 380, 270)),
            (6, (100, 130, 420, 270)),
            (9, (120, 100, 380, 330)),
            (10, (100, 100, 420, 330)),
        ] {
            assert_eq!(
                resize(start, (210, 140), edge, (20, 30), 1., &[PRIMARY]),
                expected
            );
        }
    }
    #[test]
    fn resize_against_screen_edges_and_minimum_size() {
        let start = (-400, 520, 400, 300);
        assert_eq!(
            resize(start, (210, 140), 5, (-2000, -1000), 1.25, &[PRIMARY, LEFT]),
            LEFT
        );
        assert_eq!(
            resize(start, (210, 140), 5, (999, 999), 1.25, &[PRIMARY, LEFT]),
            (-263, 645, 263, 175)
        );
        assert_eq!(
            resize(start, (210, 140), 10, (999, 999), 1.25, &[PRIMARY, LEFT]),
            start
        );
        assert_eq!(
            resize(
                (1520, 0, 400, 300),
                (210, 140),
                1,
                (-125, 100),
                1.25,
                &[PRIMARY]
            ),
            (1395, 0, 525, 300)
        );
    }

    #[test]
    fn first_three_fit_a_short_work_area_and_the_fourth_starts_a_new_column() {
        let area = (-1200, 30, 1200, 640);
        let [first, second, third, fourth] =
            [0, 1, 2, 3].map(|n| default_layout(n, area, 1.25).area);
        assert!(first.0 < 0 && first.1 > area.1);
        assert_eq!(first.0, third.0);
        assert_eq!(second.1 - first.1, third.1 - second.1);
        assert!(third.1 + third.3 <= area.1 + area.3);
        assert_eq!(first.1, fourth.1);
        assert!(fourth.0 + fourth.2 < first.0);
    }

    #[test]
    fn fit_uses_largest_overlap_then_nearest_work_area() {
        let displays = [PRIMARY, LEFT];
        assert_eq!(fit((-300, 100, 400, 200), &displays), (-400, 100, 400, 200));
        assert_eq!(fit((-50, 100, 400, 200), &displays), (0, 100, 400, 200));
        assert_eq!(
            fit((-4000, -90, 300, 1000), &displays),
            (-1600, -80, 300, 900)
        );
        assert_eq!(fit((10, 20, 3000, 2000), &[PRIMARY]), PRIMARY);
    }

    #[test]
    fn drag_can_span_screens_and_align_with_neighbors() {
        let displays = [PRIMARY, LEFT];
        let across = (-85, 120, 300, 200);
        assert_eq!(snap(across, &displays, &[], 10), across);
        assert_eq!(
            snap((-1595, -73, 300, 200), &displays, &[], 10),
            (-1600, -80, 300, 200)
        );
        assert_eq!(
            snap((403, 106, 100, 200), &displays, &[(200, 100, 200, 300)], 10),
            (410, 100, 100, 200)
        );
    }

    #[test]
    fn snap_leaves_space_in_both_axes_and_repairs_existing_stack() {
        let area = [(0, 0, 3440, 1390)];
        let gap = spacing(1.25);
        let mut stack = [
            (2169, 624, 433, 55),
            (2169, 679, 365, 332),
            (2169, 1011, 369, 299),
        ];
        separate(&mut stack, &[false; 3], &area, gap);
        assert_eq!(stack[1].1, 679 + gap);
        assert_eq!(stack[2].1, 1011 + 2 * gap);
        let original = stack;
        separate(&mut stack, &[false; 3], &area, gap);
        assert_eq!(original, stack);
        let neighbor = [(400, 400, 300, 200)];
        for (x, y, tx, ty) in [
            (400, 200, 400, 187),
            (400, 600, 400, 613),
            (100, 400, 87, 400),
            (700, 400, 713, 400),
        ] {
            assert_eq!(
                snap((x, y, 300, 200), &area, &neighbor, gap),
                (tx, ty, 300, 200)
            );
        }
        let mut edge = [(30, 1190, 200, 100), (30, 1290, 200, 100)];
        separate(&mut edge, &[false, true], &area, 10);
        assert_eq!(edge[0].1, 1180);
        assert_eq!(edge[1].1, 1290);
    }

    #[test]
    fn global_opacity_preserves_individual_theme_and_legacy_boxes_follow_system() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let first = db.create_group("旧格子", 1).unwrap();
        let second = db.create_group("新格子", 2).unwrap();
        db.set(&format!("grid.{first}.style"), "1,1,1,0,70")
            .unwrap();
        db.set(&format!("grid.{second}.style"), "0,3,0,1,90")
            .unwrap();
        all_opacity(&db, 85).unwrap();
        let read = |id| load(&db, id, &[PRIMARY], default_layout(0, PRIMARY, 1.)).unwrap();
        let old = read(first);
        assert!(old.theme.is_none() && old.folded && old.list && old.opacity == 85);
        let new = read(second);
        assert!(new.theme == Some(true) && new.locked && new.opacity == 85);
        assert_eq!(read(second + 1).opacity, 85);
    }

    #[test]
    fn resolution_change_preserves_right_edge_and_original_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(tmp.path()).unwrap();
        let mut l = default_layout(0, PRIMARY, 1.);
        l.area = (1520, 780, 400, 300);
        save(&db, 8, &[(0, 0, 1920, 1080)], l).unwrap();
        let scaled = load(&db, 8, &[(0, 0, 1280, 720)], l).unwrap();
        assert_eq!(scaled.area, (880, 420, 400, 300));
        save(&db, 8, &[(0, 0, 1280, 720)], scaled).unwrap();
        assert_eq!(
            load(&db, 8, &[(0, 0, 1920, 1080)], scaled).unwrap().area,
            l.area
        );
    }
    #[test]
    fn position_is_per_display_combination_while_preferences_are_shared() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let fallback = default_layout(0, PRIMARY, 1.);
        let mut saved = Layout {
            area: (-1300, 240, 386, 290),
            folded: true,
            theme: Some(false),
            list: true,
            locked: true,
            opacity: 72,
        };
        save(&db, 4, &[PRIMARY, LEFT], saved).unwrap();
        drop(db);
        let db = Storage::open(dir.path()).unwrap();
        let other = load(&db, 4, &[PRIMARY], fallback).unwrap();
        assert_eq!(other.area, fallback.area);
        assert!(other.folded && other.theme == Some(false) && other.list && other.locked);
        assert_eq!(other.opacity, 72);
        assert_eq!(load(&db, 5, &[PRIMARY], fallback).unwrap().opacity, 90);
        let previous = saved.area;
        saved.area = (100, 200, 300, 400);
        saved.opacity = 60;
        save(&db, 4, &[PRIMARY], saved).unwrap();
        let both = load(&db, 4, &[LEFT, PRIMARY], fallback).unwrap();
        assert_eq!(both.area, previous);
        assert_eq!(both.opacity, 60);
    }
}

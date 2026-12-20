//! 标签只引用分组 ID。首项提供窗口布局，切换标签不会搬动文件。
use crate::storage::Storage;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub struct Stack {
    pub active: i64,
    pub ids: Vec<i64>,
    // 显示顺序与布局归属、撤销合并的分界独立。
    pub order: Vec<i64>,
    // 合并前的两个活动页和分界标签。只保留最近一次合并。
    undo: Option<(i64, i64, i64)>,
}

#[derive(Default, Debug, PartialEq)]
pub struct Tabs(Vec<Stack>);

impl Tabs {
    pub fn load(db: &Storage, live: impl Iterator<Item = i64>) -> Result<Self, String> {
        let mut available: HashSet<_> = live.collect();
        let mut stacks = vec![];
        for row in db.get("tab-stacks")?.unwrap_or_default().split(';') {
            let Some((selected, items)) = row.split_once(':') else {
                continue;
            };
            let ids: Vec<_> = items
                .split(',')
                .filter_map(|s| s.parse::<i64>().ok())
                .filter(|id| available.remove(id))
                .collect();
            if ids.len() > 1 {
                let (selected, sorted) = selected.split_once('|').unwrap_or((selected, ""));
                let mut remaining: HashSet<_> = ids.iter().copied().collect();
                let mut order: Vec<_> = sorted
                    .split(',')
                    .filter_map(|s| s.parse::<i64>().ok())
                    .filter(|id| remaining.remove(id))
                    .collect();
                order.extend(ids.iter().copied().filter(|i| remaining.contains(i)));
                let mut fields = selected.split('/');
                let active = fields
                    .next()
                    .unwrap_or_default()
                    .parse()
                    .ok()
                    .filter(|id| ids.contains(id))
                    .unwrap_or(ids[0]);
                let undo = (|| {
                    if ids.len() != items.split(',').count() {
                        return None;
                    }
                    let left = fields.next()?.parse().ok()?;
                    let first = fields.next()?.parse().ok()?;
                    let right = fields.next()?.parse().ok()?;
                    let cut = ids.iter().position(|i| *i == first)?;
                    (ids[..cut].contains(&left) && ids[cut..].contains(&right))
                        .then_some((left, first, right))
                })();
                stacks.push(Stack {
                    active,
                    ids,
                    order,
                    undo,
                });
            }
        }
        Ok(Self(stacks))
    }
    pub fn save(&self, db: &Storage) -> Result<(), String> {
        let value = self
            .0
            .iter()
            .map(|s| {
                format!(
                    "{}{}{}:{}",
                    s.active,
                    s.undo
                        .map(|(a, b, c)| format!("/{a}/{b}/{c}"))
                        .unwrap_or_default(),
                    if s.order == s.ids {
                        String::new()
                    } else {
                        format!(
                            "|{}",
                            s.order
                                .iter()
                                .map(i64::to_string)
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    },
                    s.ids
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .collect::<Vec<_>>()
            .join(";");
        db.set("tab-stacks", &value)
    }
    pub fn stack(&self, id: i64) -> Option<&Stack> {
        self.0.iter().find(|s| s.ids.contains(&id))
    }
    pub fn host(&self, id: i64) -> i64 {
        self.stack(id).map_or(id, |s| s.ids[0])
    }
    pub fn active(&self, id: i64, pinned: &HashSet<i64>) -> bool {
        pinned.contains(&id)
            && self.stack(id).is_none_or(|s| {
                if pinned.contains(&s.active) {
                    s.active == id
                } else {
                    s.order.iter().find(|i| pinned.contains(i)) == Some(&id)
                }
            })
    }
    pub fn select(&mut self, id: i64) {
        if let Some(s) = self.0.iter_mut().find(|s| s.ids.contains(&id)) {
            s.active = id;
        }
    }
    pub fn reorder(&mut self, id: i64, anchor: i64, after: bool) -> bool {
        let Some(s) = self.0.iter_mut().find(|s| s.ids.contains(&id)) else {
            return false;
        };
        let Some(from) = s.order.iter().position(|v| *v == id) else {
            return false;
        };
        let Some(to) = s.order.iter().position(|v| *v == anchor) else {
            return false;
        };
        let slot = to + usize::from(after);
        let dest = slot - usize::from(slot > from);
        if from == dest {
            return false;
        }
        s.order.remove(from);
        s.order.insert(dest, id);
        true
    }
    pub fn join(&mut self, base: i64, id: i64) {
        if base == id || self.stack(id).is_some() {
            return;
        }
        if let Some(s) = self.0.iter_mut().find(|s| s.ids.contains(&base)) {
            s.undo = None;
            s.ids.push(id);
            s.order.push(id);
            s.active = id;
        } else {
            self.0.push(Stack {
                active: id,
                ids: vec![base, id],
                order: vec![base, id],
                undo: None,
            });
        }
    }
    pub fn merge(&mut self, dest: i64, source: i64) -> bool {
        if self.host(dest) == self.host(source) {
            return false;
        }
        let take = |stacks: &mut Vec<Stack>, id| {
            stacks
                .iter()
                .position(|s| s.ids.contains(&id))
                .map(|i| {
                    let s = stacks.remove(i);
                    (s.ids, s.order)
                })
                .unwrap_or_else(|| (vec![id], vec![id]))
        };
        let (mut ids, mut order) = take(&mut self.0, dest);
        let (incoming, more) = take(&mut self.0, source);
        let undo = Some((dest, incoming[0], source));
        ids.extend(incoming);
        order.extend(more);
        self.0.push(Stack {
            active: source,
            order,
            ids,
            undo,
        });
        true
    }
    pub fn can_undo(&self, id: i64) -> bool {
        self.stack(id).is_some_and(|s| s.undo.is_some())
    }
    pub fn undo_merge(&mut self, id: i64) -> bool {
        let Some((left, first, right)) = self.stack(id).and_then(|s| s.undo) else {
            return false;
        };
        let i = self.0.iter().position(|s| s.ids.contains(&id)).unwrap();
        let Stack { mut ids, order, .. } = self.0.remove(i);
        let incoming = ids.split_off(ids.iter().position(|v| *v == first).unwrap());
        for (active, ids) in [(left, ids), (right, incoming)] {
            if ids.len() > 1 {
                self.0.push(Stack {
                    active,
                    order: order
                        .iter()
                        .copied()
                        .filter(|id| ids.contains(id))
                        .collect(),
                    ids,
                    undo: None,
                });
            }
        }
        true
    }
    pub fn detach(&mut self, id: i64) {
        self.0.retain_mut(|s| {
            if s.ids.contains(&id) {
                s.undo = None;
            }
            s.ids.retain(|i| *i != id);
            s.order.retain(|i| *i != id);
            if s.active == id {
                s.active = s.order[0];
            }
            s.ids.len() > 1
        });
    }
}

/// Slint 提供按字体实测的宽度。绘制和拖放都使用同一组边界。
pub fn arrange(
    widths: slint::ModelRc<f32>,
    available: f32,
    active: i32,
    inset_trim: f32,
) -> slint::ModelRc<crate::TabSpan> {
    use slint::Model;
    let widths: Vec<_> = widths.iter().map(|width| width - 2. * inset_trim).collect();
    let mut spans = vec![crate::TabSpan::default(); widths.len()];
    let mut start = active.max(0) as usize;
    if let Some(&current) = widths.get(start) {
        let mut used = current;
        while start > 0 && used + 3. + widths[start - 1] <= available {
            start -= 1;
            used += 3. + widths[start];
        }
        let mut x = 0.;
        for i in start..widths.len() {
            let size = widths[i].min(available - x);
            if i != start && size < widths[i] {
                break;
            }
            spans[i] = crate::TabSpan {
                left: 7. + x,
                size: size.max(0.),
            };
            x += size + 3.;
        }
    }
    slint::ModelRc::new(slint::VecModel::from(spans))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorder_keeps_window_and_merge_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let mut t = Tabs::default();
        t.join(1, 2);
        t.join(3, 4);
        assert!(t.reorder(2, 1, false));
        assert!(!t.reorder(2, 4, true));
        assert!(t.merge(1, 4));
        assert!(t.reorder(4, 2, false));
        assert!(t.reorder(2, 3, true));
        assert!(!t.reorder(2, 2, false));
        t.save(&db).unwrap();
        let mut t = Tabs::load(&db, 1..=4).unwrap();
        assert_eq!(t.host(4), 1);
        assert_eq!(t.stack(1).unwrap().order, [4, 1, 3, 2]);
        assert_eq!(t.stack(1).unwrap().active, 4);
        assert!(t.undo_merge(4));
        assert_eq!(t.stack(3).unwrap().order, [4, 3]);
        t.detach(3);
        assert_eq!(t.host(4), 4);
    }

    #[test]
    fn undo_restores_whole_stacks_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let mut t = Tabs::default();
        t.join(1, 2);
        t.join(3, 4);
        assert!(t.merge(2, 4));
        assert!(!t.merge(1, 4));
        assert_eq!(t.stack(1).unwrap().ids, [1, 2, 3, 4]);
        t.select(1);
        t.save(&db).unwrap();
        assert!(!Tabs::load(&db, 2..=4).unwrap().can_undo(4));
        let mut t = Tabs::load(&db, 1..=4).unwrap();
        assert!(t.undo_merge(1));
        assert_eq!(t.stack(1).unwrap().active, 2);
        assert_eq!(t.stack(3).unwrap().active, 4);
        assert_eq!(t.host(4), 3);
        assert!(t.merge(4, 2));
        t.detach(2);
        assert!(!t.can_undo(4));
    }

    #[test]
    fn compact_tabs_keep_both_drag_targets_after_rename() {
        use slint::Model;
        for active in [0, 1] {
            let widths = slint::ModelRc::new(slint::VecModel::from(vec![113., 127.]));
            let spans = arrange(widths, 242.2, active, 2.);
            let a = spans.row_data(0).unwrap();
            let b = spans.row_data(1).unwrap();
            assert_eq!((a.left, a.size), (7., 109.));
            assert_eq!((b.left, b.size), (119., 123.));
            assert!(b.left + b.size <= 7. + 242.2);
        }
    }

    #[test]
    fn fit_tabs_to_text_and_keep_active_visible() {
        use slint::Model;
        let widths = slint::ModelRc::new(slint::VecModel::from(vec![52., 102., 83.]));
        let spans = arrange(widths.clone(), 200., 0, 0.);
        assert_eq!(spans.row_data(1).unwrap().left, 62.);
        assert_eq!(spans.row_data(1).unwrap().size, 102.);
        let narrow = arrange(widths.clone(), 90., 1, 0.);
        assert_eq!(narrow.row_data(1).unwrap().size, 90.);
        assert_eq!(narrow.row_data(0).unwrap().size, 0.);
        let last = arrange(widths, 200., 2, 0.);
        assert_eq!(last.row_data(1).unwrap().left, 7.);
        assert_eq!(last.row_data(2).unwrap().size, 83.);
    }

    #[test]
    fn tabs_survive_restart_hide_delete_and_detach() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let mut tabs = Tabs::default();
        tabs.join(1, 2);
        tabs.join(2, 3);
        tabs.join(4, 3);
        tabs.select(2);
        tabs.save(&db).unwrap();
        assert_eq!(Tabs::load(&db, 1..=4).unwrap(), tabs);
        assert!(tabs.active(1, &HashSet::from([1, 3])));
        assert!(!tabs.active(3, &HashSet::from([1, 2, 3])));
        let mut remaining = Tabs::load(&db, 2..=4).unwrap();
        assert_eq!(remaining.host(3), 2);
        remaining.detach(2);
        assert!(remaining.stack(3).is_none());
    }
}

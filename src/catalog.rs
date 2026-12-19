//! 格子目录决定图标归属，搜索、收藏和排序只改变显示。
use crate::{
    desktop::Entry,
    storage::{Group, Storage},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

pub const COLORS: [u32; 8] = [
    0x5265df, 0xe59a2d, 0x199c87, 0x9860db, 0xf47939, 0x70869f, 0xe05979, 0x3486da,
];

pub struct Catalog {
    pub entries: Vec<Entry>,
    pub groups: Vec<Group>,
    pub mapped: HashMap<PathBuf, i64>,
    pub pinned: HashSet<i64>,
    pub stars: HashSet<PathBuf>,
    pub selected: HashSet<usize>,
    pub search: String,
    pub filter: i32,
    pub sort: i32,
    manual_base: i32,
    manual: HashMap<i64, HashMap<String, usize>>,
    pub focused: Option<i64>,
    pub show_empty: bool,
    pub only_stars: bool,
}

pub struct Section {
    pub group: Group,
    pub ids: Vec<usize>,
}

fn batch_order(ids: &[usize], items: &[usize], slot: usize) -> Vec<usize> {
    let set = items
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    let (front, back) = ids.split_at(slot.min(ids.len()));
    front
        .iter()
        .filter(|id| !set.contains(*id))
        .chain(ids.iter().filter(|id| set.contains(*id)))
        .chain(back.iter().filter(|id| !set.contains(*id)))
        .copied()
        .collect()
}

#[test]
fn non_contiguous_selection_keeps_visual_order() {
    let ids = [4, 1, 3, 2, 0];
    assert_eq!(batch_order(&ids, &[2, 1], 0), [1, 2, 4, 3, 0]);
    assert_eq!(batch_order(&ids, &[2, 1], 4), [4, 3, 1, 2, 0]);
    assert_eq!(batch_order(&ids, &[2, 1], 5), [4, 3, 0, 1, 2]);
}
impl Catalog {
    pub fn load(db: &Storage, entries: Vec<Entry>) -> Result<Self, String> {
        let mut groups = db.groups()?;
        let mut manual = HashMap::new();
        for g in &groups {
            if let Some(names) = db.get(&format!("grid.{}.order", g.id))? {
                manual.insert(
                    g.id,
                    names
                        .lines()
                        .enumerate()
                        .map(|(i, n)| (n.to_owned(), i))
                        .collect(),
                );
            }
        }
        let order: Vec<i64> = db
            .get("order")?
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.parse().ok())
            .collect();
        groups.sort_by_key(|g| {
            order
                .iter()
                .position(|&id| id == g.id)
                .unwrap_or(order.len())
        });
        Ok(Self {
            entries,
            groups,
            mapped: HashMap::new(),
            pinned: HashSet::new(),
            stars: db.favorites()?,
            selected: HashSet::new(),
            search: String::new(),
            filter: 0,
            sort: pref(db, "sort", 0, 3)?,
            manual_base: pref(db, "manual-base", 0, 2)?,
            manual,
            focused: None,
            show_empty: pref(db, "show_empty", 0, 1)? == 1,
            only_stars: false,
        })
    }

    pub fn group(&self, id: usize) -> i64 {
        let e = &self.entries[id];
        self.mapped[&e.path]
    }

    fn filename(&self, i: usize) -> &str {
        self.entries[i]
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    }

    fn sort_items(&self, group: i64, ids: &mut [usize]) {
        if self.sort == 3
            && let Some(ranks) = self.manual.get(&group)
        {
            ids.sort_by_key(|&i| ranks.get(self.filename(i)).copied().unwrap_or(usize::MAX));
            return;
        }
        match if self.sort == 3 {
            self.manual_base
        } else {
            self.sort
        } {
            1 => ids.sort_by_key(|&i| std::cmp::Reverse(self.entries[i].modified)),
            2 => ids.sort_by_key(|&i| !self.stars.contains(&self.entries[i].path)),
            _ => {}
        }
    }

    pub fn reload_order(&mut self, saved: &Self) {
        self.manual.clone_from(&saved.manual);
        self.manual_base = saved.manual_base;
    }
    pub fn ordered(&self, group: i64) -> Vec<usize> {
        let mut ids = (0..self.entries.len())
            .filter(|&i| self.group(i) == group)
            .collect::<Vec<_>>();
        self.sort_items(group, &mut ids);
        ids
    }

    /// 插入点按完整格子计算。仅保存实际文件名，显示名可能隐藏扩展名。
    pub fn reorder_many(
        &mut self,
        db: &Storage,
        group: i64,
        items: &[usize],
        slot: usize,
    ) -> Result<bool, String> {
        if items.len() == 1 {
            return self.reorder(db, group, items[0], slot);
        }
        let ids = self.ordered(group);
        let new = batch_order(&ids, items, slot);
        if new == ids {
            return Ok(false);
        }
        self.persist_order(
            db,
            group,
            new.into_iter()
                .map(|i| self.filename(i).to_owned())
                .collect(),
        )?;
        Ok(true)
    }

    pub fn reorder(
        &mut self,
        db: &Storage,
        group: i64,
        item: usize,
        slot: usize,
    ) -> Result<bool, String> {
        let mut ids = self.ordered(group);
        let Some(old) = ids.iter().position(|&i| i == item) else {
            return Ok(false);
        };
        let dest = slot.min(ids.len()) - usize::from(slot > old);
        if dest == old {
            return Ok(false);
        }
        ids.remove(old);
        ids.insert(dest, item);
        let names: Vec<_> = ids.iter().map(|&i| self.filename(i).to_owned()).collect();
        self.persist_order(db, group, names)?;
        Ok(true)
    }

    pub fn insert_moved(
        &mut self,
        db: &Storage,
        group: i64,
        path: &std::path::Path,
        slot: usize,
    ) -> Result<(), String> {
        self.insert_batch(db, group, &[path.to_owned()], slot)
    }

    pub fn insert_batch(
        &mut self,
        db: &Storage,
        group: i64,
        paths: &[std::path::PathBuf],
        slot: usize,
    ) -> Result<(), String> {
        // 使用移动后的实际名称，处理目标标签已有同名文件的情况。此时目录快照尚未刷新。
        let mut names: Vec<_> = self
            .ordered(group)
            .into_iter()
            .map(|i| self.filename(i).to_owned())
            .collect();
        let at = slot.min(names.len());
        for (n, path) in paths.iter().enumerate() {
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or("无法读取移动后的文件名")?;
            names.insert(at + n, name.to_owned());
        }
        self.persist_order(db, group, names)
    }

    fn persist_order(
        &mut self,
        db: &Storage,
        group: i64,
        names: Vec<String>,
    ) -> Result<(), String> {
        let base = if self.sort == 3 {
            self.manual_base
        } else {
            self.sort
        };
        db.set_many(&[
            (format!("grid.{group}.order"), names.join("\n")),
            ("sort".into(), "3".into()),
            ("manual-base".into(), base.to_string()),
        ])?;
        self.manual.insert(
            group,
            names.into_iter().enumerate().map(|(i, n)| (n, i)).collect(),
        );
        self.manual_base = base;
        self.sort = 3;
        Ok(())
    }

    pub fn sections(&self) -> Vec<Section> {
        let needle = self.search.trim().to_lowercase();
        let mut buckets: HashMap<i64, Vec<usize>> = HashMap::new();
        for (i, e) in self.entries.iter().enumerate() {
            if self.only_stars && !self.stars.contains(&e.path) {
                continue;
            }
            if !match self.filter {
                1 => e.shortcut,
                2 => e.folder,
                3 => !e.folder && !e.shortcut,
                4 => self
                    .groups
                    .iter()
                    .any(|g| g.id == self.group(i) && g.mapped),
                _ => true,
            } {
                continue;
            }
            if !needle.is_empty()
                && !e.name.to_lowercase().contains(&needle)
                && !e.kind.to_lowercase().contains(&needle)
                && !e.category.contains(&needle)
            {
                continue;
            }
            buckets.entry(self.group(i)).or_default().push(i);
        }
        self.groups
            .iter()
            .filter_map(|g| {
                if self.focused.is_some_and(|id| id != g.id) {
                    return None;
                }
                let mut ids = buckets.remove(&g.id).unwrap_or_default();
                if ids.is_empty()
                    && (self.only_stars
                        || !needle.is_empty()
                        || self.filter != 0
                        || (!self.pinned.contains(&g.id)
                            && !self.show_empty
                            && self.focused.is_none()))
                {
                    return None;
                }
                self.sort_items(g.id, &mut ids);
                Some(Section {
                    group: g.clone(),
                    ids,
                })
            })
            .collect()
    }

    pub fn save_order(&self, db: &Storage) -> Result<(), String> {
        db.set(
            "order",
            &self
                .groups
                .iter()
                .map(|g| g.id.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| e.path.clone())
            .collect()
    }
}

pub fn pref(db: &Storage, key: &str, default: i32, max: i32) -> Result<i32, String> {
    Ok(db
        .get(key)?
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(default)
        .clamp(0, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn insert_moved_uses_real_collision_name_and_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(&tmp.path().join("app")).unwrap();
        let a = crate::collection::create(&db, "来源", 0).unwrap();
        let b = crate::collection::create(&db, "目标", 1).unwrap();
        let path = tmp.path().join("a.txt");
        std::fs::write(&path, "from").unwrap();
        crate::collection::move_items(&db, std::slice::from_ref(&path), Some(a)).unwrap();
        let target = crate::collection::directory(&db, b).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(target.join(name), "existing").unwrap();
        }
        let load = || {
            let mut cat = Catalog::load(&db, vec![]).unwrap();
            (cat.entries, cat.mapped) = crate::sources::entries(&db, &cat.groups).unwrap();
            cat
        };
        let mut cat = load();
        let to =
            crate::collection::move_to_tab(&db, &cat.entries[cat.ordered(a)[0]].path, b).unwrap();
        cat.insert_moved(&db, b, &to, 1).unwrap();
        let cat = load();
        assert_eq!(cat.entries[cat.ordered(b)[1]].path, to);
        assert_eq!(db.origin(&to).unwrap(), Some(path));
        assert_eq!(
            std::fs::read_to_string(target.join("a.txt")).unwrap(),
            "existing"
        );
    }

    #[test]
    fn reorder_first_last_persists_and_does_not_move_files() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(&tmp.path().join("app")).unwrap();
        let id = crate::collection::create(&db, "测试", 0).unwrap();
        let dir = crate::collection::directory(&db, id).unwrap();
        for name in ["A.lnk", "A.txt", "B.txt", "C.txt"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let load = || {
            let mut cat = Catalog::load(&db, vec![]).unwrap();
            (cat.entries, cat.mapped) = crate::sources::entries(&db, &cat.groups).unwrap();
            cat
        };
        let mut cat = load();
        assert!(cat.reorder(&db, id, 3, 0).unwrap());
        assert_eq!(cat.ordered(id), [3, 0, 1, 2]);
        assert!(cat.reorder(&db, id, 0, 4).unwrap());
        assert!(!cat.reorder(&db, id, 0, 4).unwrap());
        let mut fresh = load();
        assert_eq!(fresh.ordered(id), [3, 1, 2, 0]);
        assert_eq!(fresh.sections()[0].ids, [3, 1, 2, 0]);
        fresh.sort = 0;
        assert_eq!(fresh.ordered(id), [0, 1, 2, 3]);
        assert!(fresh.entries.iter().all(|e| e.path.exists()));
    }
    #[test]
    fn new_catalog_is_empty_and_only_lists_collected_files() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(&tmp.path().join("app")).unwrap();
        let link = tmp.path().join("Steam.lnk");
        std::fs::write(&link, "link").unwrap();
        let mut cat = Catalog::load(&db, vec![]).unwrap();
        assert!(cat.sections().is_empty() && cat.groups.is_empty());
        let id = crate::collection::create(&db, "娱乐", 0).unwrap();
        cat.groups = db.groups().unwrap();
        cat.pinned.insert(id);
        assert!(cat.sections()[0].ids.is_empty());
        crate::collection::move_items(&db, &[link], Some(id)).unwrap();
        (cat.entries, cat.mapped) = crate::sources::entries(&db, &cat.groups).unwrap();
        assert_eq!(cat.sections()[0].ids.len(), 1);
        cat.search = "steam".into();
        assert_eq!(cat.sections()[0].ids.len(), 1);
        cat.search = "other".into();
        assert!(cat.sections().is_empty());
    }
}

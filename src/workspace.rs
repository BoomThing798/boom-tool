//! 将目录快照、分组与用户偏好转换为 Slint 模型。图标像素只驻留内存。
use crate::{
    AppWindow, IconData, Partition,
    catalog::{COLORS, Catalog, pref},
    loader::Loader,
    preferences, session, sources,
    storage::{Group, Storage},
};
use slint::{Color, Image, Model, ModelRc, SharedPixelBuffer, VecModel};
use std::{
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

pub type Outcome = Result<(), String>;
fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(items)).into()
}
fn tint(i: i32) -> Color {
    Color::from_argb_encoded(COLORS[i as usize] | 0xff000000)
}
fn board(badge: crate::Badge, group: &Group, ids: Vec<usize>, pinned: bool) -> Partition {
    Partition {
        badge,
        id: group.id as i32,
        title: group.name.as_str().into(),
        tone: tint(group.color),
        mapped: group.mapped,
        pinned,
        entries: model(ids.into_iter().map(|i| i as i32).collect()),
    }
}

pub struct Workspace {
    pub backdrop: crate::backdrop::Backdrop,
    pub plugins: crate::plugins::Plugins,
    pub data: PathBuf,
    pub db: Rc<Storage>,
    pub cat: Catalog,

    pub badges: std::collections::HashMap<i64, crate::Badge>,
    pub tab_parent: Option<i64>,
    pub editing: Option<i64>,
    pub context: Option<usize>,
    pub menu_request: Option<usize>,
    pub picked: Option<usize>,
    pub picks: Vec<usize>,
    pub icons: Rc<VecModel<IconData>>,
    pub last_open: Option<(usize, Instant)>,
    loader: Loader,
    pub(crate) next_scan: Instant,
    notice_until: Instant,
}

impl Workspace {
    pub fn new(w: &AppWindow, storage: Storage) -> Result<Self, String> {
        let data = storage.root().to_owned();
        let db = Rc::new(storage);
        let snapshot = db.start_session();
        let recovery = session::enter(&db).and_then(|_| {
            snapshot.map(|_| ()).map_err(|e| {
                format!(
                    "{} {e}",
                    crate::i18n::choose("数据库自动备份失败", "Database backup failed")
                )
            })
        });
        let mut cat = Catalog::load(&db, vec![])?;
        (cat.entries, cat.mapped) = sources::entries(&db, &cat.groups)?;
        let mut badges = std::collections::HashMap::new();
        for g in &cat.groups {
            badges.insert(g.id, crate::group_icon::load(&db, g.id, g.mapped)?);
            if db.get(&format!("pinned/{}", g.id))?.as_deref() != Some("0") {
                cat.pinned.insert(g.id);
            }
        }
        crate::report(w, recovery);
        preferences::init(&db, w)?;
        w.set_boxes_visible(true);
        w.set_data_path(data.to_string_lossy().as_ref().into());
        w.set_colors(model((0..8).map(tint).collect()));
        w.set_scale(pref(&db, "scale", 1, 3)?);
        w.set_auto_refresh(pref(&db, "refresh", 1, 1)? == 1);

        let icons = Rc::new(VecModel::default());
        w.set_icons(icons.clone().into());
        let now = Instant::now();
        let mut plugins = crate::plugins::Plugins::open(&db)?;
        plugins.sync(w);
        let mut app = Self {
            backdrop: Default::default(),
            plugins,
            db,
            data,
            cat,
            icons,

            badges,
            tab_parent: None,
            editing: None,
            context: None,
            menu_request: None,
            picked: None,
            picks: Vec::new(),
            last_open: None,
            loader: Loader::new(),
            next_scan: now + preferences::period(&w.get_options()),
            notice_until: now,
        };
        app.backdrop.request(w, &app.db)?;
        app.reload_icons(w, &[], false);
        Ok(app)
    }

    pub fn notify(&mut self, w: &AppWindow, notice: impl Into<slint::SharedString>) {
        w.set_notice(notice.into());
        self.notice_until = Instant::now() + Duration::from_secs(4);
    }

    fn reload_icons(
        &mut self,
        w: &AppWindow,
        previous: &[crate::desktop::Entry],
        check_links: bool,
    ) {
        let cached = previous
            .iter()
            .enumerate()
            .filter_map(|(index, e)| {
                let icon = self.icons.row_data(index)?.icon;
                (icon.size().width > 0).then_some(((&e.path, e.modified, e.folder), icon))
            })
            .collect::<std::collections::HashMap<_, _>>();
        let extensions = w.get_options().extensions;
        self.context = None;
        self.picked = None;
        self.picks.clear();
        self.menu_request = None;
        self.cat.selected.clear();
        w.set_multi(false);
        self.icons.set_vec(
            self.cat
                .entries
                .iter()
                .map(|e| IconData {
                    title: display_name(e, extensions),
                    filename: e
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref()
                        .into(),
                    details: e.path.to_string_lossy().as_ref().into(),
                    folder: e.folder,
                    mapped: self
                        .cat
                        .groups
                        .iter()
                        .any(|g| g.mapped && self.cat.mapped.get(&e.path) == Some(&g.id)),
                    starred: self.cat.stars.contains(&e.path),
                    selected: false,
                    picked: false,
                    icon: cached
                        .get(&(&e.path, e.modified, e.folder))
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect::<Vec<_>>(),
        );
        self.loader.request(&self.cat.entries, |e| {
            (check_links && e.shortcut) || !cached.contains_key(&(&e.path, e.modified, e.folder))
        });
        self.render(w);
    }

    /// 工作线程已检查落盘后的真实路径。将同帧的移动合并，避免重新枚举映射目录。
    pub fn apply_drops(
        &mut self,
        w: &AppWindow,
        updates: Vec<(i64, Vec<crate::drop_jobs::Change>)>,
    ) -> Outcome {
        if updates
            .iter()
            .any(|(id, _)| !self.cat.groups.iter().any(|g| g.id == *id))
        {
            return self.refresh(w, true);
        }
        let mut previous = std::mem::take(&mut self.cat.entries);
        let mut by_path = previous
            .iter()
            .map(|e| (e.path.clone(), e.clone()))
            .collect::<std::collections::HashMap<_, _>>();
        for (id, changes) in updates {
            for change in changes {
                self.cat.mapped.remove(&change.from);
                by_path.remove(&change.from);
                let starred = self.cat.stars.remove(&change.from);
                if let Some(entry) = change.entry {
                    if starred {
                        self.cat.stars.insert(entry.path.clone());
                    }
                    self.cat.mapped.insert(entry.path.clone(), id);
                    // 跨组移动时沿用已有图标，不必再次解析快捷方式。
                    if let Some(old) = previous.iter_mut().find(|e| e.path == change.from) {
                        old.path = entry.path.clone();
                    }
                    by_path.insert(entry.path.clone(), entry);
                }
            }
        }
        self.cat.entries = by_path.into_values().collect();
        self.cat
            .entries
            .sort_by_cached_key(|e| (e.name.to_lowercase(), e.path.clone()));
        self.next_scan = Instant::now() + preferences::period(&w.get_options());
        self.reload_icons(w, &previous, false);
        Ok(())
    }

    /// Keep the current image visible while refreshing shortcut targets. A file move also
    /// requests a catalog refresh, but should not cause every Shell icon to be decoded again.
    pub fn manual_refresh(&mut self, w: &AppWindow) -> Outcome {
        self.scan(w, true, true)
    }

    pub fn refresh(&mut self, w: &AppWindow, force: bool) -> Outcome {
        self.scan(w, force, false)
    }

    fn scan(&mut self, w: &AppWindow, force: bool, check_links: bool) -> Outcome {
        self.next_scan = Instant::now() + preferences::period(&w.get_options());
        let (entries, mappings) = sources::entries(&self.db, &self.cat.groups)?;
        let old = &self.cat.entries;
        if force
            || entries.len() != old.len()
            || entries
                .iter()
                .zip(old)
                .any(|(a, b)| a.path != b.path || a.modified != b.modified || a.folder != b.folder)
        {
            let cleaned = session::prune_missing_links(
                &self.db,
                &crate::desktop_position::roots(),
                &mappings,
            )?;
            if force || cleaned {
                let saved = Catalog::load(&self.db, Vec::new())?;
                self.cat.reload_order(&saved);
                self.cat.groups = saved.groups;
                self.cat.stars = saved.stars;
                self.cat.focused = None;
            }
            let previous = std::mem::replace(&mut self.cat.entries, entries);
            self.cat.mapped = mappings;
            self.reload_icons(w, &previous, check_links);
            if force {
                self.notify(
                    w,
                    if crate::i18n::en() {
                        format!("Refreshed · {} icons", self.cat.entries.len())
                    } else {
                        format!("已刷新，共 {} 个图标", self.cat.entries.len())
                    },
                );
            }
        }
        Ok(())
    }

    pub fn badge(&self, g: &Group) -> crate::Badge {
        self.badges
            .get(&g.id)
            .cloned()
            .unwrap_or_else(|| crate::Badge {
                kind: i32::from(g.mapped),
                ..Default::default()
            })
    }

    pub fn render(&self, w: &AppWindow) {
        let board = |g: &Group, ids, pinned| board(self.badge(g), g, ids, pinned);
        w.set_revision(w.get_revision().wrapping_add(1));
        let sections = self.cat.sections();
        let count = sections.iter().map(|s| s.ids.len()).sum::<usize>();
        w.set_destinations(model(
            self.cat
                .groups
                .iter()
                .filter(|g| !g.mapped)
                .map(|g| board(g, vec![], false))
                .collect(),
        ));
        w.set_groups(model(
            self.cat
                .groups
                .iter()
                .map(|g| {
                    let ids = self.cat.ordered(g.id);
                    board(g, ids, self.cat.pinned.contains(&g.id))
                })
                .collect(),
        ));
        w.set_sections(model(
            sections
                .into_iter()
                .map(|s| board(&s.group, s.ids, self.cat.pinned.contains(&s.group.id)))
                .collect(),
        ));
        w.set_total(self.cat.entries.len() as i32);
        w.set_matching(count as i32);
        w.set_single(self.cat.focused.is_some());
        w.set_show_empty(self.cat.show_empty);
        w.set_filter_by(self.cat.filter);
        w.set_sort_by(self.cat.sort);
        w.set_only_stars(self.cat.only_stars);
        w.set_selected(self.cat.selected.len() as i32);
        let max_page = (w.get_sections().row_count() as i32 - 1).max(0) / w.get_capacity().max(1);
        w.set_page(w.get_page().min(max_page));
    }

    pub fn update_names(&self, w: &AppWindow) {
        let extensions = w.get_options().extensions;
        for (i, e) in self.cat.entries.iter().enumerate() {
            if let Some(mut item) = self.icons.row_data(i) {
                item.title = display_name(e, extensions);
                self.icons.set_row_data(i, item);
            }
        }
    }

    pub fn drag_items(&self, group: i64, item: usize) -> Vec<usize> {
        if self.picks.len() < 2 || !self.picks.contains(&item) {
            return vec![item];
        }
        let picked = self
            .picks
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        self.cat
            .ordered(group)
            .into_iter()
            .filter(|i| picked.contains(i))
            .collect()
    }

    pub fn pick(&mut self, next: Option<usize>) {
        self.pick_many(next.into_iter().collect());
    }
    pub fn pick_many(&mut self, ids: Vec<usize>) {
        if self.picks == ids {
            return;
        }
        self.picked = ids.first().copied();
        let old = std::mem::replace(&mut self.picks, ids);
        for (indices, on) in [(&old, false), (&self.picks, true)] {
            for &index in indices {
                if let Some(mut row) = self.icons.row_data(index) {
                    row.picked = on;
                    self.icons.set_row_data(index, row);
                }
            }
        }
    }

    pub fn sync_selection(&self, w: &AppWindow) {
        for (i, e) in self.cat.entries.iter().enumerate() {
            if let Some(mut item) = self.icons.row_data(i) {
                let starred = self.cat.stars.contains(&e.path);
                let selected = self.cat.selected.contains(&i);
                if item.starred != starred || item.selected != selected {
                    item.starred = starred;
                    item.selected = selected;
                    self.icons.set_row_data(i, item);
                }
            }
        }
        w.set_selected(self.cat.selected.len() as i32);
    }

    pub fn clear(&mut self, w: &AppWindow) {
        self.context = None;
        self.cat.selected.clear();
        w.set_multi(false);
        self.sync_selection(w);
    }

    pub fn reset_filters(&mut self, w: &AppWindow) {
        self.clear(w);
        self.cat.focused = None;
        self.cat.only_stars = false;
        self.cat.filter = 0;
        self.cat.search.clear();
        w.set_search("".into());
        w.set_page(0);
    }

    pub fn tick(&mut self, w: &AppWindow) -> Outcome {
        self.backdrop.poll(w)?;
        for _ in 0..24 {
            let Some((id, image)) = self.loader.next() else {
                break;
            };
            if let Some(mut item) = self.icons.row_data(id) {
                item.icon = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                ));
                self.icons.set_row_data(id, item);
            }
        }
        let now = Instant::now();
        if now > self.notice_until && !w.get_notice().is_empty() {
            w.set_notice("".into());
        }
        if w.get_auto_refresh()
            && now > self.next_scan
            && !w.get_multi()
            && w.get_modal() == 0
            && !w.get_dragging()
        {
            self.refresh(w, false)?;
        }
        Ok(())
    }
}

fn display_name(e: &crate::desktop::Entry, extensions: bool) -> slint::SharedString {
    if extensions || e.shortcut || e.folder {
        return e.name.as_str().into();
    }
    e.path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&e.name)
        .into()
}

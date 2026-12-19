//! 窗口操作。只有用户发出的打开、定位命令才调用 Shell 执行。
use crate::{
    AppWindow,
    catalog::Catalog,
    collection, desktop, preferences, shell, sources,
    workspace::{Outcome, Workspace},
};
use slint::ComponentHandle;
use std::time::{Duration, Instant};

impl Workspace {
    pub fn launch(&mut self, w: &AppWindow, i: usize, locate: bool) -> Outcome {
        let Some(e) = self.cat.entries.get(i) else {
            return Ok(());
        };
        let current = desktop::inspect(&e.path)?;
        if current.folder != e.folder || current.shortcut != e.shortcut {
            return Err(crate::i18n::choose(
                "项目类型已经改变，请刷新桌面。",
                "Item type changed. Refresh the desktop.",
            )
            .into());
        }
        w.set_modal(0);
        if locate {
            return shell::reveal(&e.path);
        }
        if self
            .last_open
            .is_some_and(|(prev, t)| prev == i && t.elapsed() < Duration::from_millis(600))
        {
            return Ok(());
        }
        if shell::broken_link(&e.path) {
            return Err(format!(
                "{}\n{}",
                crate::i18n::choose(
                    "快捷方式的本地目标已不存在。原快捷方式已保留，可右键查看属性。",
                    "Local target missing. The shortcut was kept. Right-click to inspect properties."
                ),
                e.path.display()
            ));
        }
        self.last_open = Some((i, Instant::now()));
        shell::open(&e.path)
    }

    pub fn item(&mut self, w: &AppWindow, id: i32, action: &str) -> Outcome {
        let i = id as usize;
        if i >= self.cat.entries.len() || w.get_modal() != 0 {
            return Ok(());
        }
        match action {
            "open" => self.launch(w, i, false)?,
            "pick" => self.pick(Some(i)),
            "context" => self.menu_request = Some(i),
            "select" => {
                self.pick(None);
                w.set_multi(true);
                if !self.cat.selected.insert(i) {
                    self.cat.selected.remove(&i);
                }
                self.sync_selection(w);
            }
            _ => {}
        }
        Ok(())
    }

    fn affected(&self, w: &AppWindow) -> Vec<std::path::PathBuf> {
        if let Some(id) = self.context.filter(|_| w.get_modal() == 5)
            && let Some(e) = self.cat.entries.get(id)
        {
            return vec![e.path.clone()];
        }
        self.cat.selected_paths()
    }

    pub fn move_selection(
        &mut self,
        w: &AppWindow,
        paths: &[std::path::PathBuf],
        target: Option<i64>,
    ) -> Outcome {
        if paths.is_empty() {
            return Ok(());
        }
        for path in paths {
            if !collection::managed(&self.db, path)? {
                return Err(crate::i18n::choose(
                    "映射格子只用于查看原文件夹，无法在这里移动映射的文件。",
                    "Linked folders are read-only.",
                )
                .into());
            }
        }
        let result = collection::move_items(&self.db, paths, target);
        self.finish_move(w, result, target.is_none())?;
        Ok(())
    }

    pub fn finish_move(
        &mut self,
        w: &AppWindow,
        result: Result<usize, String>,
        restore: bool,
    ) -> Result<String, String> {
        w.set_modal(0);
        self.clear(w);
        self.refresh(w, true)?;
        let count = result?;
        let msg = if count == 0 {
            crate::i18n::choose("图标已在这个格子里", "Already in this box").into()
        } else if restore {
            if crate::i18n::en() {
                format!("Restored {count} item(s)")
            } else {
                format!("已移回原位置，共 {count} 项")
            }
        } else {
            if crate::i18n::en() {
                format!("Moved {count} item(s) into box")
            } else {
                format!("已移入收纳文件夹，共 {count} 项")
            }
        };
        self.notify(w, msg.clone());
        Ok(msg)
    }

    pub fn assign(&mut self, w: &AppWindow, id: i32) -> Outcome {
        let paths = self.affected(w);
        self.move_selection(w, &paths, (id > 0).then_some(id as i64))
    }

    pub fn drop_on(&mut self, w: &AppWindow, item: i32, source: i32, target: i32) -> Outcome {
        if source > 0 {
            if source == target {
                return Ok(());
            }
            let find = |id: i32| self.cat.groups.iter().position(|g| g.id == id as i64);
            if let (Some(a), Some(b)) = (find(source), find(target)) {
                self.cat.groups.swap(a, b);
                self.cat.save_order(&self.db)?;
                self.render(w);
            }
        } else if let Some(e) = self.cat.entries.get(item as usize) {
            let paths = if self.cat.selected.contains(&(item as usize)) {
                self.cat.selected_paths()
            } else {
                vec![e.path.clone()]
            };
            self.move_selection(w, &paths, Some(target as i64))?;
        }
        Ok(())
    }

    pub fn group(&mut self, w: &AppWindow, id: i32, action: &str) -> Outcome {
        let id = id as i64;
        let Some(g) = self.cat.groups.iter().find(|g| g.id == id) else {
            return Ok(());
        };
        if action == "pin" {
            return self.pin(w, id, !self.cat.pinned.contains(&id));
        }
        if action == "edit" {
            self.editing = Some(id);
            w.set_draft(g.name.as_str().into());
            w.set_tone(g.color);
            w.set_badge(self.badge(g));
            w.set_edit_mapped(g.mapped);
            w.set_modal(2);
        } else if action == "focus" {
            let focused = self.cat.focused.is_none();
            self.cat.focused = focused.then_some(id);
            self.clear(w);
            w.set_page(0);
            self.render(w);
        }
        Ok(())
    }

    fn save_group(&mut self, w: &AppWindow) -> Outcome {
        let draft = w.get_draft();
        let badge = w.get_badge();
        let encoded = crate::group_icon::encode(&badge)?;
        if let Some(id) = self.editing {
            self.db
                .edit_with_badge(id, draft.as_str(), w.get_tone(), &encoded)?;
            self.badges.insert(id, badge);
            if let Some(g) = self.cat.groups.iter_mut().find(|g| g.id == id) {
                g.name = draft.trim().to_owned();
                g.color = w.get_tone();
            }
        } else {
            let id = collection::create(&self.db, draft.as_str(), w.get_tone())?;
            if let Err(e) = self.db.set(&format!("grid.{id}.badge"), &encoded) {
                collection::remove(&self.db, id)?;
                return Err(e);
            }
            self.badges.insert(id, badge);
            let group = self
                .db
                .groups()?
                .into_iter()
                .find(|g| g.id == id)
                .ok_or("找不到新分组")?;
            self.cat.groups.insert(0, group);
            if let Some(parent) = self
                .tab_parent
                .take()
                .filter(|p| self.cat.pinned.contains(p))
            {
                let mut tabs =
                    crate::tabs::Tabs::load(&self.db, self.cat.groups.iter().map(|g| g.id))?;
                tabs.join(parent, id);
                tabs.save(&self.db)?;
            }
            self.pin(w, id, true)?;
            self.cat.save_order(&self.db)?;
            self.reset_filters(w);
        }
        self.editing = None;
        w.set_modal(0);
        self.render(w);
        Ok(())
    }

    pub fn pin(&mut self, w: &AppWindow, id: i64, pin: bool) -> Outcome {
        self.db
            .set(&format!("pinned/{id}"), if pin { "1" } else { "0" })?;
        if pin {
            self.cat.pinned.insert(id);
            w.set_boxes_visible(true);
        } else {
            self.cat.pinned.remove(&id);
        }
        self.render(w);
        Ok(())
    }

    pub fn map(&mut self, w: &AppWindow) -> Outcome {
        let mut dialog = rfd::FileDialog::new().set_title(crate::i18n::choose(
            "映射已有文件夹到桌面（保留原路径）",
            "Link folder without moving files",
        ));
        if w.window().is_visible() {
            dialog = dialog.set_parent(&w.window().window_handle());
        }
        if let Some(path) = dialog.pick_folder() {
            self.map_path(w, &path)?;
        }
        Ok(())
    }

    pub fn map_path(&mut self, w: &AppWindow, path: &std::path::Path) -> Outcome {
        let id = sources::map_folder(&self.db, path)?;
        self.reset_filters(w);
        self.cat.groups = Catalog::load(&self.db, vec![])?.groups;
        self.cat.groups.sort_by_key(|g| g.id != id);
        self.cat.save_order(&self.db)?;
        self.refresh(w, true)?;
        self.pin(w, id, true)?;
        Ok(())
    }

    pub fn preference(&mut self, w: &AppWindow, key: &str, value: i32) -> Outcome {
        match key {
            "monitor" | "todo" => {
                self.plugins.toggle(
                    &self.db,
                    if key == "monitor" { -1 } else { -2 },
                    value != 0,
                )?;
                self.plugins.sync(w);
            }
            "scale" => {
                self.db.set(key, &value.to_string())?;
                w.set_scale(value);
            }
            "sort" => {
                self.db.set(key, &value.to_string())?;
                self.cat.sort = value;
                self.render(w);
            }
            "filter" => {
                self.cat.filter = value;
                self.clear(w);
                w.set_page(0);
                self.render(w);
            }
            _ => {
                if key == "backdrop" && value >= 2 {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("Image", &["jpg", "jpeg", "png", "webp", "bmp"])
                        .pick_file()
                    else {
                        return Ok(());
                    };
                    self.db
                        .set("backdrop.file", path.to_str().ok_or("Invalid image path")?)?;
                }
                preferences::change(&self.db, w, key, value)?;
                if key == "backdrop" {
                    self.backdrop.request(w, &self.db)?;
                }
                if key == "language" {
                    self.plugins.sync(w);
                }
                if key == "extensions" {
                    self.update_names(w);
                }
                if key == "interval" {
                    self.next_scan = Instant::now() + preferences::period(&w.get_options());
                }
                w.set_revision(w.get_revision().wrapping_add(1));
            }
        }
        Ok(())
    }

    pub fn command(&mut self, w: &AppWindow, action: &str) -> Outcome {
        match action {
            cmd if cmd.starts_with("plugin/") => {
                if let Err(error) = self.plugins.command(&self.db, w, &cmd[7..]) {
                    w.set_plugin_status(error.into());
                }
            }
            "check-update" => w.set_update_request(1),
            "install-update" => w.set_update_request(2),
            "release-notes" => crate::shell::releases()?,
            "back" | "stars" => {
                self.reset_filters(w);
                self.cat.only_stars = action == "stars";
                self.render(w);
            }
            "settings" => {
                w.set_settings_page(0);
                w.set_modal(6);
            }
            "desktop" => w.set_boxes_visible(!w.get_boxes_visible()),
            "map" => self.map(w)?,
            "refresh" => self.manual_refresh(w)?,
            "data" => shell::open(&self.data)?,
            "directory" => {
                if let Some(id) = self.editing {
                    let dir = match sources::mapped_path(&self.db, id)? {
                        Some(dir) => dir,
                        None => collection::directory(&self.db, id)?,
                    };
                    shell::open(&dir)?;
                }
            }
            "open" | "reveal" => {
                if let Some(i) = self.context {
                    self.launch(w, i, action == "reveal")?;
                }
            }
            "new" => {
                self.tab_parent = None;
                self.editing = None;
                w.set_edit_mapped(false);
                w.set_draft("".into());
                w.set_tone(0);
                w.set_badge(Default::default());
                w.set_modal(1);
            }
            "import-icon" => {
                if let Some(icon) = crate::group_icon::choose(w.window()) {
                    w.set_badge(icon);
                }
            }
            "save" => self.save_group(w)?,
            "delete" => {
                if let Some(id) = self.editing {
                    collection::remove(&self.db, id)?;
                    self.badges.remove(&id);
                    self.cat.groups.retain(|g| g.id != id);
                    self.cat.pinned.remove(&id);
                    self.refresh(w, true)?;
                    self.cat.focused = None;
                    self.editing = None;
                    self.clear(w);
                    w.set_modal(0);
                    self.render(w);
                }
            }
            "cancel" => self.clear(w),
            "all" => {
                let set = self
                    .cat
                    .sections()
                    .into_iter()
                    .flat_map(|g| g.ids)
                    .collect();
                if self.cat.selected == set {
                    self.cat.selected.clear();
                } else {
                    self.cat.selected = set;
                }
                w.set_multi(true);
                self.sync_selection(w);
            }
            "star" => {
                let paths = self.affected(w);
                let yes = paths.iter().any(|p| !self.cat.stars.contains(p));
                self.db.favorite(&paths, yes)?;
                self.cat.stars = self.db.favorites()?;
                self.clear(w);
                w.set_modal(0);
                self.render(w);
                self.notify(
                    w,
                    if yes {
                        crate::i18n::choose("已添加收藏", "Added to favorites")
                    } else {
                        crate::i18n::choose("已取消收藏", "Removed from favorites")
                    },
                );
            }
            "empty" => {
                let value = !self.cat.show_empty;
                self.db.set("show_empty", if value { "1" } else { "0" })?;
                self.cat.show_empty = value;
                self.render(w);
            }
            "refresh-pref" => {
                let v = !w.get_auto_refresh();
                self.db.set("refresh", if v { "1" } else { "0" })?;
                w.set_auto_refresh(v);
                self.next_scan = Instant::now() + preferences::period(&w.get_options());
            }
            _ => {}
        }
        Ok(())
    }
}

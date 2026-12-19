use super::*;

impl Runtime {
    pub(super) fn icon_menu(
        &mut self,
        w: &AppWindow,
        app: &mut Workspace,
        group: i64,
        id: usize,
    ) -> Outcome {
        let Some(entry) = app.cat.entries.get(id) else {
            return Ok(());
        };
        let path = entry.path.clone();
        app.pick(Some(id));
        let starred = app.cat.stars.contains(&path);
        let managed = collection::managed(&app.db, &path)?;
        match self.tray.file_menu(&path, starred, managed)? {
            Some(0) => app.refresh(w, false)?,
            Some(2) => app.launch(w, id, true)?,
            Some(3) => {
                app.db.favorite(std::slice::from_ref(&path), !starred)?;
                app.cat.stars = app.db.favorites()?;
                app.sync_selection(w);
                app.render(w);
            }
            Some(4) => {
                app.clear(w);
                app.context = Some(id);
                w.set_detached(group != 0);
                w.set_modal(5);
            }
            Some(5) => {
                app.move_selection(w, &[path], None)?;
                if let Some(b) = self.boxes.iter_mut().find(|b| b.id == group) {
                    b.toast(crate::i18n::choose(
                        "已移回原位置",
                        "Restored to original location",
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn action(
        &mut self,
        w: &AppWindow,
        app: &mut Workspace,
        id: i64,
        cmd: &str,
        item: i32,
    ) -> Outcome {
        let Some(index) = self.boxes.iter().position(|b| b.id == id) else {
            return Ok(());
        };
        let (left, top, width, visible_height) = self.boxes[index].visible_rect();
        let space = layout::spacing(self.boxes[index].ui.window().scale_factor());
        let expand_up = self.boxes[index].layout.folded
            && !self.boxes[index].layout.locked
            && w.get_options().snap
            && self.boxes.iter().any(|other| {
                let (x, y, w, _) = other.visible_rect();
                other.id != id
                    && left < x + w
                    && left + width > x
                    && (0..=space + 2).contains(&(y - top - visible_height))
            });
        let b = &mut self.boxes[index];
        match cmd {
            "focus-name" => {
                #[cfg(windows)]
                if b.layer.valid() {
                    unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(
                            b.layer.hwnd() as _
                        );
                    }
                }
                return Ok(());
            }
            "rename" => {
                if item as i64 != id || b.ui.get_editing_id() != item {
                    return Ok(());
                }
                let draft = b.ui.get_draft();
                let Some(g) = app.cat.groups.iter_mut().find(|g| g.id == id) else {
                    return Ok(());
                };
                if let Err(msg) = app.db.edit_group(id, draft.as_str(), g.color) {
                    b.toast(msg);
                    return Ok(());
                }
                g.name = draft.trim().to_owned();
                b.ui.set_editing_id(-1);
                app.render(w);
                return Ok(());
            }
            "tab" | "add-tab" | "detach-tab" | "new-tab" | "undo-merge" => {
                let mut tabs =
                    crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                match cmd {
                    "tab" => {
                        if item as i64 == id {
                            return Ok(());
                        }
                        if !app.cat.pinned.contains(&(item as i64))
                            || tabs.host(item as i64) != b.host
                        {
                            return Ok(());
                        }
                        tabs.select(item as i64);
                    }
                    "undo-merge" => {
                        if !tabs.undo_merge(id) {
                            return Ok(());
                        }
                    }
                    "detach-tab" => {
                        if tabs.stack(id).is_none() {
                            return Ok(());
                        }
                        let other = *tabs
                            .stack(id)
                            .unwrap()
                            .ids
                            .iter()
                            .find(|&&i| i != id)
                            .unwrap();
                        tabs.detach(id);
                        let mut remaining = b.layout;
                        remaining.list = layout::saved_list(&app.db, tabs.host(other))?;
                        layout::save(&app.db, tabs.host(other), &self.areas, remaining)?;
                        let mut separate = b.layout;
                        let (x, y, width, height) = separate.area;
                        separate.area = [
                            (x + width + space, y),
                            (x - width - space, y),
                            (x, y + height + space),
                            (x, y - height - space),
                        ]
                        .map(|(a, b)| (a, b, width, height))
                        .into_iter()
                        .find(|rect| layout::fit(*rect, &self.areas) == *rect)
                        .unwrap_or_else(|| {
                            layout::fit((x + 42, y + 52, width, height), &self.areas)
                        });
                        layout::save(&app.db, id, &self.areas, separate)?;
                        if id == b.host {
                            b.layout = separate;
                            b.apply()?;
                        }
                    }
                    _ => {
                        let candidates: Vec<_> = app
                            .cat
                            .groups
                            .iter()
                            .filter(|g| {
                                g.id != id
                                    && app.cat.pinned.contains(&g.id)
                                    && tabs.stack(g.id).is_none()
                            })
                            .collect();
                        let mut rows = vec![(
                            1,
                            crate::i18n::choose("新建标签页…", "New tab…").to_string(),
                            false,
                        )];
                        if !candidates.is_empty() {
                            rows.push((0, String::new(), false));
                        }
                        for (i, g) in candidates.iter().enumerate() {
                            rows.push((
                                100 + i as u32,
                                format!(
                                    "{} · {}",
                                    crate::i18n::choose("加入已有格子", "Join box"),
                                    g.name
                                ),
                                false,
                            ));
                        }
                        let choice = if cmd == "new-tab" || candidates.is_empty() {
                            Some(1)
                        } else {
                            self.tray.popup(&rows)
                        };
                        match choice {
                            Some(1) => {
                                w.set_detached(true);
                                app.command(w, "new")?;
                                app.tab_parent = Some(id);
                                return Ok(());
                            }
                            Some(n) if n >= 100 => tabs.join(id, candidates[(n - 100) as usize].id),
                            _ => return Ok(()),
                        }
                    }
                }
                tabs.save(&app.db)?;
                app.render(w);
                return Ok(());
            }
            "open" => return app.launch(w, item as usize, false),
            "topmost" if id > 0 => {
                app.db.set(
                    &format!("grid.{}.topmost", b.host),
                    if b.layer.topmost { "0" } else { "1" },
                )?;
                // Recreate only this host. A child of Explorer cannot be a topmost window.
                self.boxes.remove(index);
                w.set_revision(w.get_revision().wrapping_add(1));
                return Ok(());
            }
            "pick" => {
                app.pick((item >= 0).then_some(item as usize));
                return Ok(());
            }
            "item" => return self.icon_menu(w, app, id, item as usize),
            "metrics" if id == crate::monitor::ID => {
                let meter = &mut app.plugins.meter;
                if let Some(bit) = self.tray.popup(&meter.menu()) {
                    meter.toggle(&app.db, bit)?;
                }
                return Ok(());
            }
            "lock" if id < 0 => b.layout.locked = !b.layout.locked,
            cmd if id < 0
                && (cmd == "hide" || cmd == "plugin-click" || cmd.starts_with("clip-")) =>
            {
                return app.panel_command(w, b, cmd, item);
            }
            "hide" => return app.pin(w, id, false),
            "edit" => {
                w.set_detached(true);
                return app.group(w, id as i32, "edit");
            }
            "expand-hover" => {
                b.layout.folded = false;
            }
            "view" => {
                app.db.set(
                    &format!("grid.{id}.view"),
                    if b.layout.list { "grid" } else { "list" },
                )?;
                b.layout.list = !b.layout.list;
                b.ui.invoke_reset_scroll();
            }
            "fold" => {
                b.layout.folded = !b.layout.folded;
                b.layer.raise();
            }
            "menu" => {
                let mut rows = vec![
                    (
                        1,
                        if b.layout.list {
                            crate::i18n::choose("图标视图", "Grid view")
                        } else {
                            crate::i18n::choose("文件名列表", "File list")
                        }
                        .into(),
                        false,
                    ),
                    (
                        2,
                        if b.ui.get_palette().dark {
                            crate::i18n::choose("切换为浅色", "Light mode")
                        } else {
                            crate::i18n::choose("切换为深色", "Dark mode")
                        }
                        .into(),
                        false,
                    ),
                    (
                        3,
                        crate::i18n::choose("锁定位置和大小", "Lock position and size").into(),
                        b.layout.locked,
                    ),
                    (
                        20,
                        crate::i18n::choose("格子置顶", "Always on top").into(),
                        b.layer.topmost,
                    ),
                    (0, String::new(), false),
                    (
                        4,
                        crate::i18n::choose("不透明度  65%", "Opacity  65%").into(),
                        b.layout.opacity == 65,
                    ),
                    (
                        5,
                        crate::i18n::choose("不透明度  90%", "Opacity  90%").into(),
                        b.layout.opacity == 90,
                    ),
                    (
                        6,
                        crate::i18n::choose("不透明度  100%", "Opacity  100%").into(),
                        b.layout.opacity == 100,
                    ),
                    (0, String::new(), false),
                ];
                if b.layout.theme.is_some() {
                    rows.insert(
                        2,
                        (
                            14,
                            crate::i18n::choose("跟随应用风格", "Use app theme").into(),
                            false,
                        ),
                    );
                }
                let dir = sources::mapped_path(&app.db, id)?;
                rows.push((
                    7,
                    if dir.is_some() {
                        crate::i18n::choose("打开映射目录", "Open linked folder")
                    } else {
                        crate::i18n::choose("打开收纳文件夹", "Open box folder")
                    }
                    .into(),
                    false,
                ));
                rows.extend([
                    (
                        8,
                        crate::i18n::choose("编辑格子…", "Edit box…").into(),
                        false,
                    ),
                    (
                        9,
                        crate::i18n::choose("从桌面隐藏此格子", "Hide this box").into(),
                        false,
                    ),
                    (0, String::new(), false),
                    (
                        10,
                        crate::i18n::choose("新建格子…", "New box…").into(),
                        false,
                    ),
                    (
                        11,
                        crate::i18n::choose("映射文件夹…", "Link folder…").into(),
                        false,
                    ),
                    (
                        12,
                        crate::i18n::choose("管理图标…", "Manage icons…").into(),
                        false,
                    ),
                    (
                        15,
                        crate::i18n::choose("外观设置…", "Appearance…").into(),
                        false,
                    ),
                    (
                        18,
                        crate::i18n::choose("还原全部图标…", "Restore all icons…").into(),
                        false,
                    ),
                    (
                        13,
                        crate::i18n::choose("退出 Boom 桌面", "Quit Boom Desktop").into(),
                        false,
                    ),
                ]);
                rows.insert(
                    1,
                    (
                        16,
                        crate::i18n::choose("添加标签页…", "Add tab…").into(),
                        false,
                    ),
                );
                if b.ui.get_tabs().row_count() > 1 {
                    rows.insert(
                        2,
                        (
                            17,
                            crate::i18n::choose("将当前标签拆为独立格子", "Detach current tab")
                                .into(),
                            false,
                        ),
                    );
                }
                if crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?
                    .can_undo(id)
                {
                    rows.insert(
                        2,
                        (
                            19,
                            crate::i18n::choose("撤销上次合并", "Undo last merge").into(),
                            false,
                        ),
                    );
                }
                match self.tray.popup(&rows) {
                    Some(20) => return self.action(w, app, id, "topmost", -1),
                    Some(19) => return self.action(w, app, id, "undo-merge", -1),
                    Some(16) => return self.action(w, app, id, "add-tab", -1),
                    Some(17) => return self.action(w, app, id, "detach-tab", -1),
                    Some(1) => return self.action(w, app, id, "view", -1),
                    Some(2) => {
                        let dark = !b.ui.get_palette().dark;
                        b.layout.theme = Some(dark);
                        b.ui.set_palette(crate::preferences::standard(dark));
                    }
                    Some(14) => {
                        b.layout.theme = None;
                        b.ui.set_palette(w.get_palette());
                    }
                    Some(15) => {
                        w.set_detached(true);
                        w.set_settings_page(1);
                        w.set_modal(6);
                        return Ok(());
                    }
                    Some(3) => b.layout.locked = !b.layout.locked,
                    Some(i @ 4..=6) => b.layout.opacity = [65, 90, 100][(i - 4) as usize],
                    Some(7) => {
                        let path = match dir {
                            Some(path) => path,
                            None => collection::directory(&app.db, id)?,
                        };
                        return shell::open(&path);
                    }
                    Some(8) => {
                        w.set_detached(true);
                        return app.group(w, id as i32, "edit");
                    }
                    Some(9) => return app.pin(w, id, false),
                    Some(10) => return self.tray_command(w, app, Action::New),
                    Some(11) => return app.map(w),
                    Some(12) => return Self::manage(w),
                    Some(18) => return self.tray_command(w, app, Action::RestoreAll),
                    Some(13) => return self.tray_command(w, app, Action::Quit),
                    _ => return Ok(()),
                }
            }
            _ => return Ok(()),
        }
        if expand_up && !b.layout.folded {
            let height = b.layout.area.3;
            let above = (left, top + visible_height - height, width, height);
            if layout::fit(above, &self.areas) == above {
                b.layout.area = above;
            }
        }
        if matches!(cmd, "fold" | "expand-hover") {
            b.transition()?;
        } else {
            b.apply()?;
        }
        b.save(&app.db, &self.areas)?;
        if w.get_options().snap && matches!(cmd, "fold" | "expand-hover") {
            self.space_boxes(app, None)?;
        }
        Ok(())
    }
}

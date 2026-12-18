//! 托盘和桌面窗口的生命周期。管理器仅在需要时打开。
use crate::{
    AppWindow, collection, desktop_layer as native,
    layout::{self, Rect},
    shell, sources,
    tray::{Action, Tray},
    widgets::{self, Event, Gesture, Queue, Widget},
    workspace::{Outcome, Workspace},
};
use slint::{ComponentHandle, Model};
use std::time::{Duration, Instant};

pub struct Runtime {
    meter: crate::monitor::Meter,
    pub reminders: crate::todo::Reminders,
    pub jobs: std::rc::Rc<crate::drop_jobs::Jobs>,
    quitting: bool,
    pub boxes: Vec<Widget>,
    pending: std::collections::HashMap<i64, crate::BoxWindow>,
    pub tray: Tray,
    pub queue: Queue,
    deferred: Option<Action>,
    areas: Vec<Rect>,
    gesture: Option<Gesture>,
    merging: Option<(i64, Instant)>,
    next_tab_scroll: Instant,
    target: Option<i64>,
    last_state: (i32, bool, i32),
    next_check: Instant,
}

impl Runtime {
    pub fn new(tray: Tray, root: std::path::PathBuf) -> Result<Self, String> {
        let areas = native::work_areas();
        if areas.is_empty() {
            return Err("找不到可用显示器".into());
        }
        Ok(Self {
            meter: Default::default(),
            reminders: Default::default(),
            jobs: std::rc::Rc::new(crate::drop_jobs::Jobs::new(root)?),
            quitting: false,
            boxes: vec![],
            pending: Default::default(),
            tray,
            queue: Queue::default(),
            deferred: None,
            areas,
            gesture: None,
            merging: None,
            next_tab_scroll: Instant::now(),
            target: None,
            last_state: (-1, false, -1),
            next_check: Instant::now() + Duration::from_secs(2),
        })
    }

    pub fn sync(&mut self, w: &AppWindow, app: &Workspace) -> Outcome {
        let state = (w.get_revision(), w.get_boxes_visible(), w.get_scale());
        let mut changed = false;
        if Instant::now() >= self.next_check {
            self.next_check = Instant::now() + Duration::from_secs(2);
            let areas = native::work_areas();
            if !areas.is_empty() && areas != self.areas {
                self.areas = areas;
                self.boxes.clear();
                changed = true;
            }
            let n = self.boxes.len();
            self.boxes.retain(|b| b.layer.valid());
            changed |= n != self.boxes.len();
        }
        if !changed && self.last_state == state && self.pending.is_empty() {
            return Ok(());
        }
        self.last_state = state;
        let monitor = w.get_options().monitor;
        let todo = w.get_options().todo;
        let tabs = crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
        let visible = |id: i64| {
            if id == crate::monitor::ID {
                monitor
            } else if id == crate::todo::ID {
                todo
            } else {
                state.1 && tabs.active(id, &app.cat.pinned)
            }
        };
        self.pending.retain(|id, ui| {
            if visible(*id) {
                return true;
            }
            let _ = ui.hide();
            false
        });
        self.boxes.retain(|b| {
            (tabs.host(b.host) == b.host && visible(b.host))
                || (state.1
                    && tabs.stack(b.host).is_some_and(|s| {
                        s.ids[0] == b.host && s.ids.iter().any(|id| app.cat.pinned.contains(id))
                    }))
        });
        let previous_count = self.boxes.len();
        for group in w
            .get_groups()
            .iter()
            .filter(|g| visible(g.id as i64))
            .chain(monitor.then(crate::monitor::panel))
            .chain(todo.then(crate::todo::panel))
        {
            let id = group.id as i64;
            let host = tabs.host(id);
            if let Some(b) = self.boxes.iter_mut().find(|b| b.host == host) {
                if b.id != id {
                    b.bind(&group, &self.queue, self.jobs.clone(), &app.db)?;
                }
                b.update(w, group)?;
            } else if let Some(ui) = self.pending.remove(&(group.id as i64)) {
                let areas = self
                    .boxes
                    .iter()
                    .map(Widget::visible_rect)
                    .collect::<Vec<_>>();
                self.boxes.push(Widget::create(
                    ui,
                    group,
                    host,
                    w,
                    &self.queue,
                    self.jobs.clone(),
                    &app.db,
                    &self.areas,
                    &areas,
                )?);
            } else {
                // Winit 在事件循环中创建 HWND，下一次刷新再绑定到桌面。
                self.pending
                    .insert(group.id as i64, Widget::prepare(&group, w)?);
            }
        }
        for b in &self.boxes {
            let pages: Vec<_> = tabs
                .stack(b.id)
                .into_iter()
                .flat_map(|s| s.order.iter())
                .filter_map(|id| {
                    w.get_groups()
                        .iter()
                        .find(|g| g.pinned && g.id as i64 == *id)
                })
                .collect();
            b.set_tabs(pages);
        }
        if previous_count != self.boxes.len() && w.get_options().snap {
            self.space_boxes(app, None)?;
        }
        Ok(())
    }

    fn space_boxes(&mut self, app: &Workspace, fixed: Option<i64>) -> Outcome {
        let mut rects = self
            .boxes
            .iter()
            .map(Widget::visible_rect)
            .collect::<Vec<_>>();
        let locked = self
            .boxes
            .iter()
            .map(|b| b.layout.locked || b.id == crate::monitor::ID || Some(b.id) == fixed)
            .collect::<Vec<_>>();
        let Some(first) = self.boxes.first() else {
            return Ok(());
        };
        layout::separate(
            &mut rects,
            &locked,
            &self.areas,
            layout::spacing(first.ui.window().scale_factor()),
        );
        for (b, (x, y, _, _)) in self.boxes.iter_mut().zip(rects) {
            if (x, y) != (b.layout.area.0, b.layout.area.1) {
                b.layout.area.0 = x;
                b.layout.area.1 = y;
                b.apply()?;
                b.save(&app.db, &self.areas)?;
            }
        }
        Ok(())
    }

    pub fn manage(w: &AppWindow) -> Outcome {
        if w.window().is_minimized() {
            w.window().set_minimized(false);
        }
        w.show().map_err(|e| e.to_string())?;
        crate::manager_paint::redraw(w.window());
        Ok(())
    }

    pub fn tray_command(&mut self, w: &AppWindow, app: &mut Workspace, cmd: Action) -> Outcome {
        match cmd {
            Action::Expand | Action::Reset | Action::Collapse
                if self.boxes.is_empty() && !app.cat.pinned.is_empty() =>
            {
                w.set_boxes_visible(true);
                self.sync(w, app)?;
                self.deferred = Some(cmd);
            }
            Action::Toggle => {
                if app.cat.pinned.is_empty() {
                    Self::manage(w)?;
                } else {
                    w.set_boxes_visible(!w.get_boxes_visible());
                }
            }
            Action::Manage => Self::manage(w)?,
            Action::Settings => {
                w.set_detached(!w.window().is_visible());
                app.command(w, "settings")?;
            }
            Action::New => {
                w.set_detached(true);
                app.command(w, "new")?;
            }
            Action::Map => app.map(w)?,
            Action::Refresh => app.refresh(w, true)?,
            Action::Collapse | Action::Expand | Action::Reset => {
                w.set_boxes_visible(true);
                self.sync(w, app)?;
                for (n, b) in self.boxes.iter_mut().enumerate() {
                    if b.id < 0 {
                        continue;
                    }
                    if cmd == Action::Reset {
                        b.layout =
                            layout::default_layout(n, self.areas[0], b.ui.window().scale_factor());
                    } else {
                        b.layout.folded = cmd == Action::Collapse;
                    }
                    b.apply()?;
                    b.save(&app.db, &self.areas)?;
                }
            }
            Action::RestoreAll => {
                if self.jobs.busy() || self.gesture.is_some() {
                    return Err("正在移动图标，请稍后再还原。".into());
                }
                let count = app.db.tracked()?.len();
                let dialog = || rfd::MessageDialog::new().set_title("还原全部图标");
                if count == 0 {
                    dialog()
                        .set_description("没有需要还原的收纳记录。映射文件夹保持不变。")
                        .show();
                    return Ok(());
                }
                let confirm=dialog().set_description(format!("将 {count} 个收纳项目移回各自的原位置？\n\n已还原的项目下次启动不再收纳。格子、布局和映射文件夹会保留。写回公共桌面时，Windows 可能要求管理员授权。"))
                    .set_buttons(rfd::MessageButtons::OkCancel).show();
                if confirm != rfd::MessageDialogResult::Ok {
                    return Ok(());
                }
                let result = crate::session::restore_all(&app.db);
                app.refresh(w, true)?;
                result?;
                dialog()
                    .set_description("已还原全部收纳项目，格子和布局已保留。")
                    .show();
            }
            Action::Quit => {
                if self.jobs.busy() {
                    self.quitting = true;
                    return Ok(());
                }
                slint::quit_event_loop().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn received(
        &mut self,
        w: &AppWindow,
        app: &mut Workspace,
        group: i64,
        result: Result<usize, String>,
    ) -> Outcome {
        let msg = app.finish_move(w, result, false)?;
        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == group) {
            b.toast(msg);
        }
        Ok(())
    }

    fn icon_menu(&mut self, w: &AppWindow, app: &mut Workspace, group: i64, id: usize) -> Outcome {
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
                    b.toast("已移回原位置");
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn action(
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
                        let mut rows = vec![(1, "新建标签页…".to_string(), false)];
                        if !candidates.is_empty() {
                            rows.push((0, String::new(), false));
                        }
                        for (i, g) in candidates.iter().enumerate() {
                            rows.push((
                                100 + i as u32,
                                format!("加入已有格子 · {}", g.name),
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
            "pick" => {
                app.pick((item >= 0).then_some(item as usize));
                return Ok(());
            }
            "item" => return self.icon_menu(w, app, id, item as usize),
            "hide" if id == crate::todo::ID => return app.preference(w, "todo", 0),
            "hide" if id == crate::monitor::ID => return app.preference(w, "monitor", 0),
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
                            "图标视图"
                        } else {
                            "文件名列表"
                        }
                        .into(),
                        false,
                    ),
                    (
                        2,
                        if b.ui.get_palette().dark {
                            "切换为浅色"
                        } else {
                            "切换为深色"
                        }
                        .into(),
                        false,
                    ),
                    (3, "锁定位置和大小".into(), b.layout.locked),
                    (0, String::new(), false),
                    (4, "不透明度  65%".into(), b.layout.opacity == 65),
                    (5, "不透明度  90%".into(), b.layout.opacity == 90),
                    (6, "不透明度  100%".into(), b.layout.opacity == 100),
                    (0, String::new(), false),
                ];
                if b.layout.theme.is_some() {
                    rows.insert(2, (14, "跟随应用风格".into(), false));
                }
                let dir = sources::mapped_path(&app.db, id)?;
                rows.push((
                    7,
                    if dir.is_some() {
                        "打开映射目录"
                    } else {
                        "打开收纳文件夹"
                    }
                    .into(),
                    false,
                ));
                rows.extend([
                    (8, "编辑格子…".into(), false),
                    (9, "从桌面隐藏此格子".into(), false),
                    (0, String::new(), false),
                    (10, "新建格子…".into(), false),
                    (11, "映射文件夹…".into(), false),
                    (12, "管理图标…".into(), false),
                    (15, "外观设置…".into(), false),
                    (18, "还原全部图标…".into(), false),
                    (13, "退出 Boom 桌面".into(), false),
                ]);
                rows.insert(1, (16, "添加标签页…".into(), false));
                if b.ui.get_tabs().row_count() > 1 {
                    rows.insert(2, (17, "将当前标签拆为独立格子".into(), false));
                }
                if crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?
                    .can_undo(id)
                {
                    rows.insert(2, (19, "撤销上次合并".into(), false));
                }
                match self.tray.popup(&rows) {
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
        b.apply()?;
        b.save(&app.db, &self.areas)?;
        if w.get_options().snap && matches!(cmd, "fold" | "expand-hover") {
            self.space_boxes(app, None)?;
        }
        Ok(())
    }

    fn clear_merge(&mut self) {
        if self.merging.take().is_some() {
            for b in &self.boxes {
                b.ui.set_merge_progress(0.);
                b.ui.set_merge_target(false);
                b.ui.set_merge_name("".into());
            }
        }
    }

    fn cancel_move(&mut self, start: Gesture) -> Outcome {
        self.clear_merge();
        self.gesture = None;
        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == start.group) {
            b.stop_sort();
            if b.layout.area == start.initial {
                return Ok(());
            }
            b.layout.area = start.initial;
            b.apply()?;
        }
        Ok(())
    }

    fn preview_merge(&mut self, source: i64, (x, y): (i32, i32), begin: bool) -> Option<i64> {
        let hit = self
            .boxes
            .iter()
            .rev()
            .find(|b| {
                if b.id == source || b.id < 0 || b.layout.locked {
                    return false;
                }
                let (a, t, w, h) = b.visible_rect();
                let inset = ((12. * b.ui.window().scale_factor()) as i32).min(h / 5);
                (a + inset..a + w - inset).contains(&x) && (t + inset..t + h - inset).contains(&y)
            })
            .map(|b| b.id);
        if hit != self.merging.map(|v| v.0) {
            self.clear_merge();
            if begin && let Some(id) = hit {
                self.merging = Some((id, Instant::now()));
                let target = self.boxes.iter().find(|b| b.id == id)?;
                target.ui.set_merge_target(true);
                let dragged = self.boxes.iter().find(|b| b.id == source)?;
                dragged.ui.set_merge_name(target.ui.get_group().title);
                self.animate_merge(source);
            }
        }
        hit.filter(|_| {
            self.boxes
                .iter()
                .any(|b| b.id == source && b.ui.get_merge_progress() >= 1.)
        })
    }

    fn animate_merge(&self, source: i64) {
        if let Some((_, since)) = self.merging
            && let Some(b) = self.boxes.iter().find(|b| b.id == source)
        {
            b.ui.set_merge_progress((since.elapsed().as_secs_f32() / 0.4).clamp(0.01, 1.));
        }
    }

    fn pointer(&mut self, w: &AppWindow, app: &mut Workspace, ev: Event) -> Outcome {
        let Event::Pointer {
            group,
            kind,
            phase,
            item,
            point: (x, y),
        } = ev
        else {
            return Ok(());
        };
        let Some(i) = self.boxes.iter().position(|b| b.id == group) else {
            return Ok(());
        };
        if phase == 0 {
            self.clear_merge();
            let b = &self.boxes[i];
            b.layer.raise();
            self.gesture = Some(Gesture {
                kind,
                initial: b.layout.area,
                origin: (x, y),
                group,
            });
            return Ok(());
        }
        let Some(start) = self.gesture.filter(|g| g.group == group) else {
            return Ok(());
        };
        // 横拖调整标签，先上下拖动仍可移动整个格子。首次越过阈值后固定手势。
        let mut kind = kind;
        if kind == 3 {
            if phase == 3 {
                return self.cancel_move(start);
            }
            if start.kind == 0
                || (start.kind == 3 && (y - start.origin.1).abs() > (x - start.origin.0).abs())
            {
                self.gesture.as_mut().unwrap().kind = 0;
                kind = 0;
            } else {
                let b = &self.boxes[i];
                let Some(source) = b.ui.get_tabs().iter().position(|t| t.id == item) else {
                    return self.cancel_move(start);
                };
                let scale = b.ui.window().scale_factor();
                let px = (x - start.initial.0) as f32 / scale;
                let py = (y - start.initial.1) as f32 / scale;
                let inside =
                    px >= -8. && px <= b.ui.get_strip_end() + 12. && (-12. ..=55.).contains(&py);
                if start.kind == 3 {
                    self.gesture.as_mut().unwrap().kind = 4;
                    self.next_tab_scroll = Instant::now() + Duration::from_millis(350);
                }
                if !inside {
                    b.stop_sort();
                    if phase == 2 {
                        self.gesture = None;
                    }
                    return Ok(());
                }
                b.ui.set_sorting(source as i32);
                let target = b.sort_target(source, px, false);
                if phase == 2 {
                    b.stop_sort();
                    self.gesture = None;
                    if let Some((anchor, after)) = target {
                        let mut tabs =
                            crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                        if tabs.reorder(item as i64, anchor, after) {
                            tabs.save(&app.db)?;
                            app.render(w);
                        }
                    }
                }
                return Ok(());
            }
        }
        if matches!(kind, 0 | 1) && phase == 3 {
            return self.cancel_move(start);
        }
        if kind == 0 && group > 0 && !self.boxes[i].layout.locked {
            let dest = self.preview_merge(group, (x, y), phase == 1);
            if phase == 2 {
                self.clear_merge();
                if let Some(dest) = dest {
                    self.cancel_move(start)?;
                    let mut tabs =
                        crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                    if tabs.merge(dest, group) {
                        tabs.save(&app.db)?;
                        app.render(w);
                        self.sync(w, app)?;
                        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == group) {
                            b.toast("已合并 · 在「…」中可撤销");
                        }
                    }
                    return Ok(());
                }
            }
        }
        if phase >= 2 {
            self.gesture = None;
            self.target = None;
            self.boxes[i].ui.set_drag_index(-1);
        }
        if phase == 3 {
            if self.boxes[i].ui.get_preview_tab() >= 0 {
                self.boxes[i].ui.invoke_preview(-1, false);
            }
            return Ok(());
        }
        if kind == 2 {
            let b = &self.boxes[i];
            if b.ui.get_mapped()
                || app
                    .cat
                    .entries
                    .get(item as usize)
                    .is_none_or(|e| app.cat.mapped.get(&e.path) != Some(&group))
            {
                return Ok(());
            }
            let (left, top, width, height) = b.visible_rect();
            if x >= left && x < left + width && y >= top && y < top + height {
                let scale = b.ui.window().scale_factor();
                b.ui.set_drag_x((x - left) as f32 / scale);
                b.ui.set_drag_y((y - top) as f32 / scale);
                self.target = None;
                let hover = if b.ui.get_drag_y() < 43. {
                    let x = b.ui.get_drag_x();
                    b.ui.get_spans()
                        .iter()
                        .position(|span| x >= span.left && x < span.left + span.size)
                        .map_or(-1, |i| i as i32)
                } else {
                    -1
                };
                let pages = b.ui.get_tabs();
                if hover >= 0
                    && hover != b.ui.get_preview_tab()
                    && let Some(tab) = pages.row_data(hover as usize)
                {
                    if tab.id as i64 == group {
                        if b.ui.get_preview_tab() >= 0 {
                            b.ui.invoke_preview(-1, false);
                        }
                    } else {
                        b.ui.invoke_preview(hover, layout::list_view(&app.db, tab.id as i64)?);
                    }
                }
                if phase != 2 {
                    b.ui.set_drag_index(item);
                    return Ok(());
                }
                let slot = b.ui.get_drop_slot() as usize;
                if b.ui.get_preview_tab() >= 0 {
                    let tab = pages.row_data(b.ui.get_preview_tab() as usize);
                    b.ui.invoke_preview(-1, false);
                    let Some(tab) = tab else { return Ok(()) };
                    if tab.mapped {
                        self.boxes[i].toast("映射文件夹只读，未移动");
                        return Ok(());
                    }
                    let dest = tab.id as i64;
                    let mut tabs =
                        crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                    if tabs.host(dest) != b.host || !app.cat.pinned.contains(&dest) {
                        return Ok(());
                    }
                    let path = &app.cat.entries[item as usize].path;
                    let result = collection::move_to_tab(&app.db, path, dest).and_then(|to| {
                        app.cat.insert_moved(&app.db, dest, &to, slot)?;
                        tabs.select(dest);
                        tabs.save(&app.db)?;
                        Ok(1)
                    });
                    app.finish_move(w, result, false)?;
                } else if app.cat.reorder(&app.db, group, item as usize, slot)? {
                    app.render(w);
                }
                return Ok(());
            }
            if b.ui.get_preview_tab() >= 0 {
                b.ui.invoke_preview(-1, false);
            }
            b.ui.set_drag_index(-1);
            let hit = widgets::over(&self.boxes, (x, y), group);
            if phase == 2 {
                if let Some(dest) = hit
                    && let Some(e) = app.cat.entries.get(item as usize)
                {
                    self.jobs.move_icon(dest, &e.path, None)?;
                } else if let Some(point) = native::desktop_drop((x, y)) {
                    self.jobs.move_icon(
                        group,
                        &app.cat.entries[item as usize].path,
                        Some(point),
                    )?;
                }
            } else {
                self.target = hit;
            }
            return Ok(());
        }
        if self.boxes[i].layout.locked {
            return Ok(());
        }
        let (left, top, width, height) = start.initial;
        let (dx, dy) = (x - start.origin.0, y - start.origin.1);
        let mut rect = if kind == 1 {
            layout::resize(
                start.initial,
                item,
                (dx, dy),
                self.boxes[i].ui.window().scale_factor(),
                &self.areas,
            )
        } else {
            let others = self
                .boxes
                .iter()
                .filter(|b| b.id != group)
                .map(Widget::visible_rect)
                .collect::<Vec<_>>();
            let next = (left + dx, top + dy, width, self.boxes[i].visible_rect().3);
            if w.get_options().snap {
                layout::snap(
                    next,
                    &self.areas,
                    &others,
                    layout::spacing(self.boxes[i].ui.window().scale_factor()),
                )
            } else {
                next
            }
        };
        if phase == 2 && kind != 1 {
            rect = layout::fit(rect, &self.areas);
        }
        if self.boxes[i].layout.folded {
            rect.3 = height;
        }
        let b = &mut self.boxes[i];
        b.layout.area = rect;
        b.apply()?;
        if phase == 2 {
            b.save(&app.db, &self.areas)?;
            if w.get_options().snap {
                self.space_boxes(app, (kind == 1).then_some(group))?;
            }
        }
        Ok(())
    }

    pub fn tick(&mut self, w: &AppWindow, app: &mut Workspace) -> Outcome {
        if !self.boxes.is_empty()
            && let Some(cmd) = self.deferred.take()
        {
            self.tray_command(w, app, cmd)?;
        }
        while let Some(cmd) = self.tray.next() {
            self.tray_command(w, app, cmd)?;
        }
        if let Some(id) = app.menu_request.take() {
            self.icon_menu(w, app, 0, id)?;
        }
        if let Some(start) = self.gesture.filter(|g| matches!(g.kind, 0 | 1 | 3 | 4)) {
            #[cfg(windows)]
            let escape = unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x1b) < 0
            };
            #[cfg(not(windows))]
            let escape = false;
            if escape || !self.boxes.iter().any(|b| b.id == start.group) {
                self.cancel_move(start)?;
            } else {
                self.animate_merge(start.group);
                if start.kind == 4
                    && Instant::now() >= self.next_tab_scroll
                    && let Some(b) = self
                        .boxes
                        .iter()
                        .find(|b| b.id == start.group && b.ui.get_sorting() >= 0)
                {
                    b.sort_target(b.ui.get_sorting() as usize, b.ui.get_sort_x(), true);
                    self.next_tab_scroll = Instant::now() + Duration::from_millis(320);
                }
            }
        }
        let actions = std::mem::take(&mut *self.queue.borrow_mut());
        for event in actions {
            match event {
                Event::Pointer { .. } => self.pointer(w, app, event)?,
                Event::Action(g, cmd, item) => self.action(w, app, g, &cmd, item)?,
            }
        }
        let hovering = self
            .boxes
            .iter()
            .any(|b| b.target.as_ref().is_some_and(|t| t.hovering()));
        if self.gesture.is_none() && !hovering && !self.jobs.busy() {
            app.tick(w)?;
        }
        let mut drops = vec![];
        // 捕获期间不替换图标模型，避免正在拖动的单元格被销毁或下标改变。
        if self.gesture.is_none() {
            let mut updates = Vec::new();
            while let Some((id, result)) = self.jobs.next(false) {
                match result {
                    Ok(changes) => updates.push((id, changes)),
                    Err(err) => drops.push((id, Err(err))),
                }
            }
            if !updates.is_empty() && drops.is_empty() {
                app.apply_drops(w, updates)?;
            }
        }
        for b in &self.boxes {
            b.tick(self.target == Some(b.id));
            b.ui.set_collecting(self.jobs.active(b.id));
            if self.gesture.is_none()
                && let Some(target) = &b.target
            {
                while let Some(result) = target.next() {
                    drops.push((b.id, result));
                }
            }
        }
        for (id, result) in drops {
            self.received(w, app, id, result)?;
        }
        if self.quitting && !self.jobs.busy() {
            return self.tray_command(w, app, Action::Quit);
        }
        if self.meter.sample(w)
            && let Some(b) = self.boxes.iter().find(|b| b.id == crate::monitor::ID)
        {
            b.ui.set_usage(w.get_usage());
        }
        self.reminders.tick(
            w,
            &app.db,
            self.boxes
                .iter()
                .find(|b| b.id == crate::todo::ID)
                .map(|b| &b.ui),
        )?;
        self.sync(w, app)?;
        Ok(())
    }
}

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

mod commands;
mod gestures;
mod windows;

pub struct Runtime {
    meter: crate::monitor::Meter,
    pub reminders: crate::todo::Reminders,
    pub jobs: std::rc::Rc<crate::drop_jobs::Jobs>,
    quitting: bool,
    pub boxes: Vec<Widget>,
    pending: std::collections::HashMap<i64, windows::PendingWindow>,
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

    pub fn manage(w: &AppWindow) -> Outcome {
        if w.window().is_minimized() {
            w.window().set_minimized(false);
        }
        w.show().map_err(|e| e.to_string())?;
        crate::window_paint::redraw(w.window());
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
            Action::Desktop => {
                shell::show_desktop()?;
                w.set_boxes_visible(true);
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
                let dialog = || {
                    rfd::MessageDialog::new()
                        .set_title(crate::i18n::choose("还原全部图标", "Restore all icons"))
                };
                if count == 0 {
                    dialog()
                        .set_description(crate::i18n::choose(
                            "没有需要还原的收纳记录。映射文件夹保持不变。",
                            "No icons to restore. Linked folders are unchanged.",
                        ))
                        .show();
                    return Ok(());
                }
                let confirm=dialog().set_description(if crate::i18n::en(){format!("Restore {count} items to their original locations permanently? Boxes and links will remain. Windows may ask for permission to write to the public desktop.")}else{format!("将 {count} 个收纳项目移回各自的原位置？\n\n已还原的项目下次启动不再收纳。格子、布局和映射文件夹会保留。写回公共桌面时，Windows 可能要求管理员授权。")})
                    .set_buttons(rfd::MessageButtons::OkCancel).show();
                if confirm != rfd::MessageDialogResult::Ok {
                    return Ok(());
                }
                let result = crate::session::restore_all(&app.db);
                app.refresh(w, true)?;
                result?;
                dialog()
                    .set_description(crate::i18n::choose(
                        "已还原全部收纳项目，格子和布局已保留。",
                        "Restored all icons and kept your boxes and layout.",
                    ))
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
        app.plugins.tick(w, &self.boxes);
        Ok(())
    }
}

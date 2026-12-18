//! 独立的待办面板与提醒窗口。关闭组件时不轮询、不修改未处理提醒。
use crate::{AppWindow, BoxWindow, ReminderWindow, storage::Storage, workspace::Outcome};
use slint::{CloseRequestResponse, ComponentHandle};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

pub const ID: i64 = -2;
pub fn panel() -> crate::Partition {
    crate::Partition {
        id: ID as i32,
        title: crate::i18n::choose("待办事件", "Tasks").into(),
        mapped: true,
        pinned: true,
        ..Default::default()
    }
}

fn refresh(ui: &BoxWindow, db: &Storage) -> Outcome {
    let rows = db.todos(ui.get_todo_filter(), ui.get_todo_query().as_str())?;
    ui.set_todos(slint::ModelRc::new(slint::VecModel::from(rows)));
    Ok(())
}
pub fn bind(ui: &BoxWindow, db: &Rc<Storage>) -> Outcome {
    refresh(ui, db)?;
    let clock = db.clone();
    ui.on_todo_time(move |mins| clock.todo_time(mins).unwrap_or_default().into());
    let db = db.clone();
    let weak = ui.as_weak();
    ui.on_todo_command(move |cmd, item| {
        let Some(ui) = weak.upgrade() else {
            return "".into();
        };
        if cmd != "query" {
            if let Err(err) = db.change_todo(cmd.as_str(), &item) {
                return err.into();
            }
            ui.set_todo_revision(ui.get_todo_revision().wrapping_add(1));
        }
        refresh(&ui, &db).err().unwrap_or_default().into()
    });
    Ok(())
}

#[derive(Default)]
pub struct Reminders {
    pub window: Option<ReminderWindow>,
    response: Rc<Cell<Option<&'static str>>>,
    next: Option<Instant>,
    revision: i32,
}
impl Reminders {
    fn close(&mut self) {
        if let Some(ui) = self.window.take() {
            let _ = ui.hide();
        }
        self.response.set(None);
    }
    pub fn tick(&mut self, w: &AppWindow, db: &Storage, panel: Option<&BoxWindow>) -> Outcome {
        if !w.get_options().todo {
            if self.window.is_some() {
                self.close();
            }
            self.next = None;
            return Ok(());
        }
        let rev = panel.map_or(0, |b| b.get_todo_revision());
        if let Some(cmd) = self.response.take()
            && let Some(ui) = self.window.as_ref()
        {
            let item = ui.get_event();
            if let Err(err) = db.change_todo(cmd, &item) {
                ui.set_message(err.into());
                self.next = None;
            } else {
                self.close();
                self.next = None;
                if let Some(panel) = panel {
                    refresh(panel, db)?;
                }
            }
        }
        let now = Instant::now();
        if self.next.is_some_and(|next| now < next) && self.revision == rev {
            return Ok(());
        }
        self.next = Some(now + Duration::from_secs(3));
        self.revision = rev;
        let Some(item) = db.next_todo()? else {
            self.close();
            return Ok(());
        };
        if let Some(ui) = &self.window {
            ui.set_palette(w.get_palette());
            let old = ui.get_event();
            if old.id == item.id && old.alarm == item.alarm {
                if old.title != item.title || old.note != item.note || old.due != item.due {
                    ui.set_event(item)
                }
                return Ok(());
            }
            self.close();
        }
        let ui = ReminderWindow::new().map_err(|e| e.to_string())?;
        ui.set_palette(w.get_palette());
        ui.set_event(item);
        let response = self.response.clone();
        ui.on_respond(move |action| {
            response.set(Some(match action {
                1 => "later",
                2 => "finish",
                _ => "dismiss",
            }))
        });
        let response = self.response.clone();
        ui.window().on_close_requested(move || {
            response.set(Some("dismiss"));
            CloseRequestResponse::KeepWindowShown
        });
        if let Some(area) = crate::desktop_layer::cursor_area() {
            let scale = ui.window().scale_factor();
            ui.window().set_position(crate::tool::centered(
                area,
                (410. * scale) as i32,
                (245. * scale) as i32,
            ));
        }
        ui.show().map_err(|e| e.to_string())?;
        self.window = Some(ui);
        Ok(())
    }
}

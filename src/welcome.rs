//! 空库首次启动只显示创建入口，用户确认后才写入格子。
use crate::{
    AppWindow, WelcomeWindow,
    workspace::{Outcome, Workspace},
};
use slint::ComponentHandle;
use std::{cell::RefCell, rc::Rc};

pub fn create(app: &mut Workspace, w: &AppWindow, name: slint::SharedString) -> Outcome {
    app.command(w, "new")?;
    w.set_draft(name);
    let result = app.command(w, "save");
    w.set_modal(0);
    result
}

pub fn show(manager: &AppWindow, state: &Rc<RefCell<Workspace>>) -> Result<WelcomeWindow, String> {
    let ui = WelcomeWindow::new().map_err(|e| e.to_string())?;
    crate::window_paint::watch(ui.window());
    ui.set_palette(manager.get_palette());
    ui.set_radius(manager.get_radius());
    let weak = ui.as_weak();
    let app = state.clone();
    let main = manager.as_weak();
    ui.on_create(move |name| {
        let (Some(w), Some(main), Ok(mut app)) =
            (weak.upgrade(), main.upgrade(), app.try_borrow_mut())
        else {
            return;
        };
        match create(&mut app, &main, name) {
            Ok(()) => {
                let _ = w.hide();
            }
            Err(e) => w.set_error(e.into()),
        }
    });
    let weak = ui.as_weak();
    let main = manager.as_weak();
    let app = state.clone();
    ui.on_map(move || {
        let (Some(w), Some(main), Ok(mut app)) =
            (weak.upgrade(), main.upgrade(), app.try_borrow_mut())
        else {
            return;
        };
        let picker = rfd::FileDialog::new()
            .set_title(crate::i18n::choose(
                "映射文件夹，保留原位置",
                "Link folder without moving files",
            ))
            .set_parent(&w.window().window_handle());
        if let Some(path) = picker.pick_folder() {
            match app.map_path(&main, &path) {
                Ok(()) => {
                    let _ = w.hide();
                }
                Err(e) => w.set_error(e.into()),
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_dismiss(move || {
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
    ui.show().map_err(|e| e.to_string())?;
    crate::window_paint::redraw(ui.window());
    Ok(ui)
}

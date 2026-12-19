//! 桌面和托盘可独立打开表单，所有数据操作仍由管理器的同一组回调完成。
use crate::{AppWindow, ToolWindow, desktop_layer, workspace::Outcome};
use slint::{CloseRequestResponse, ComponentHandle};

#[derive(Default)]
pub struct Tools {
    pub window: Option<ToolWindow>,
    last: Option<(i32, bool)>,
    editing: Option<i64>,
    pending_center: Option<crate::layout::Rect>,
}

pub(crate) fn centered(
    (x, y, w, h): crate::layout::Rect,
    width: i32,
    height: i32,
) -> slint::PhysicalPosition {
    slint::PhysicalPosition::new(x + (w - width).max(0) / 2, y + (h - height).max(0) / 2)
}

fn close(w: &AppWindow) {
    w.set_modal(0);
    w.set_detached(false);
}
fn create(w: &AppWindow) -> Result<ToolWindow, String> {
    let ui = ToolWindow::new().map_err(|e| e.to_string())?;
    crate::icon_library::bind(&ui);
    crate::window_paint::watch(ui.window());
    ui.set_colors(w.get_colors());
    ui.set_data_path(w.get_data_path());
    ui.set_edit_mapped(w.get_edit_mapped());
    ui.set_draft(w.get_draft());
    ui.set_tone(w.get_tone());
    ui.set_badge(w.get_badge());
    ui.set_groups(w.get_destinations());
    ui.set_tab(w.get_settings_page());
    ui.set_page(w.get_modal());
    let main = w.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(w) = main.upgrade() {
            close(&w);
        }
        CloseRequestResponse::HideWindow
    });
    let main = w.as_weak();
    ui.on_navigate(move |page| {
        if let Some(w) = main.upgrade()
            && w.get_detached()
        {
            if page == 0 {
                close(&w)
            } else if page == 3 && w.get_modal() == 2 {
                w.set_modal(3);
            }
        }
    });
    let main = w.as_weak();
    ui.on_switch_tab(move |tab| {
        if let Some(w) = main.upgrade()
            && w.get_modal() == 6
        {
            w.set_settings_page(tab)
        }
    });
    let main = w.as_weak();
    let weak = ui.as_weak();
    ui.on_command(move |cmd| {
        if let (Some(w), Some(form)) = (main.upgrade(), weak.upgrade()) {
            if cmd == "import-icon" {
                if let Some(icon) = crate::group_icon::choose(form.window()) {
                    form.set_badge(icon);
                }
                return;
            }
            w.set_badge(form.get_badge());
            w.set_draft(form.get_draft());
            w.set_tone(form.get_tone());
            if cmd == "new" {
                w.set_detached(true);
            }
            w.invoke_command(cmd);
        }
    });
    let main = w.as_weak();
    ui.on_assign(move |id| {
        if let Some(w) = main.upgrade() {
            w.invoke_assign(id)
        }
    });
    let main = w.as_weak();
    ui.on_preference(move |key, value| {
        if let Some(w) = main.upgrade() {
            w.invoke_preference(key, value)
        }
    });
    let main = w.as_weak();
    ui.on_change_color(move |key, value| {
        if let Some(w) = main.upgrade() {
            w.invoke_change_color(key, value)
        }
    });
    Ok(ui)
}

impl Tools {
    pub fn sync(&mut self, w: &AppWindow, editing: Option<i64>, adding_tab: bool) -> Outcome {
        let page = w.get_modal();
        if page == 0 {
            w.set_detached(false);
        }
        if !w.get_detached() {
            if let Some(old) = self.window.take() {
                let _ = old.hide();
            }
            self.last = None;
            return Ok(());
        }
        if self
            .window
            .as_ref()
            .is_some_and(|ui| ui.get_page() != page || (page == 2 && self.editing != editing))
        {
            if let Some(old) = self.window.take() {
                let _ = old.hide();
            }
            self.last = None;
        }
        let fresh = self.window.is_none();
        if fresh {
            self.window = Some(create(w)?);
            self.editing = editing;
        }
        let ui = self.window.as_ref().unwrap();
        ui.set_adding_tab(page == 1 && adding_tab);
        ui.set_radius(w.get_radius());
        ui.set_palette(w.get_palette());
        if page == 7 {
            ui.set_message(w.get_message());
        }
        if page == 6 {
            ui.set_options(w.get_options());
            ui.set_plugins(w.get_plugins());
            ui.set_plugin_status(w.get_plugin_status());
            ui.set_reminder_minutes(w.get_reminder_minutes());
            ui.set_version(w.get_version());
            ui.set_update_status(w.get_update_status());
            ui.set_update_ready(w.get_update_ready());
            ui.set_custom_palette(w.get_custom_palette());
            ui.set_scale(w.get_scale());
            ui.set_color_error(w.get_color_error());
            ui.set_show_empty(w.get_show_empty());
            ui.set_auto_refresh(w.get_auto_refresh());
            ui.set_usage(w.get_usage());
        }
        if fresh {
            // 先指定创建窗口的显示器，避免 Windows 在左上角级联放置。
            self.pending_center = desktop_layer::cursor_area();
            if let Some(area) = self.pending_center {
                let scale = ui.window().scale_factor();
                ui.window().set_position(centered(
                    area,
                    (ui.get_form_width() * scale).round() as i32,
                    (ui.get_form_height() * scale).round() as i32,
                ));
            }
            ui.show().map_err(|e| e.to_string())?;
            crate::window_paint::redraw(ui.window());
        } else {
            let state = (w.get_radius(), w.get_palette().dark);
            if self.last != Some(state) {
                desktop_layer::window_appearance(ui.window(), state.0, state.1);
                self.last = Some(state);
            }
        }
        // HWND 就绪后按包含标题栏的实际尺寸校正一次，此后允许用户自由移动。
        if let Some(area) = self.pending_center
            && let Some((_, _, width, height)) = desktop_layer::window_bounds(ui.window())
            && width > 0
            && height > 0
        {
            ui.window().set_position(centered(area, width, height));
            self.pending_center = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn center_uses_work_area_offset_and_keeps_title_accessible() {
        let p = centered((-1920, 40, 1920, 1040), 526, 405);
        assert_eq!((p.x, p.y), (-1223, 357));
        let p = centered((40, -900, 450, 300), 526, 405);
        assert_eq!((p.x, p.y), (40, -900));
    }
}

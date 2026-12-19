use crate::{
    AppWindow, WelcomeWindow, desktop_layer, diagnostics, preferences, report,
    scheduler::Scheduler, system_theme, tool, update, workspace::Workspace,
};
use slint::ComponentHandle;
use std::{cell::RefCell, rc::Rc, time::Duration};

pub fn start(
    ui: &AppWindow,
    shared: Rc<RefCell<Workspace>>,
    mut layers: super::Runtime,
    mut welcome: Option<WelcomeWindow>,
) -> Rc<Scheduler> {
    let mut check = diagnostics::Check::requested();
    let mut tool = tool::Tools::default();
    let mut updater = update::Updater::new();
    let mut last_window = None;
    let mut next_system_check = std::time::Instant::now();
    let weak = ui.as_weak();
    Scheduler::start(move || {
        if let Some(w) = weak.upgrade()
            && let Ok(mut app) = shared.try_borrow_mut()
        {
            if (w.window().is_visible() || w.get_detached() || !app.cat.groups.is_empty())
                && let Some(first) = welcome.take()
            {
                let _ = first.hide();
            }
            if std::time::Instant::now() >= next_system_check {
                next_system_check = std::time::Instant::now() + Duration::from_millis(1500);
                if w.get_options().mode == 0 {
                    let dark = system_theme::dark();
                    if w.get_palette().dark != dark {
                        w.set_palette(preferences::standard(dark));
                        w.set_revision(w.get_revision().wrapping_add(1));
                    }
                }
            }
            let appearance = (
                w.window().is_visible(),
                w.get_radius(),
                w.get_palette().dark,
                welcome.is_some(),
            );
            if last_window != Some(appearance) {
                if appearance.0 {
                    desktop_layer::window_appearance(w.window(), appearance.1, appearance.2);
                }
                if let Some(first) = welcome.as_ref() {
                    first.set_palette(w.get_palette());
                    first.set_radius(w.get_radius());
                    desktop_layer::window_appearance(first.window(), appearance.1, appearance.2);
                }
                last_window = Some(appearance);
            }
            if w.get_modal() == 0 {
                app.context = None;
            }
            if let Err(error) =
                layers
                    .tick(&w, &mut app)
                    .and(tool.sync(&w, app.editing, app.tab_parent.is_some()))
            {
                eprintln!("桌面格子错误 {error}");
                if !w.window().is_visible() {
                    w.set_detached(true);
                }
                report(&w, Err(error));
            }
            if layers.quitting {
                return false;
            }
            if check.is_none() {
                updater.tick(&w, layers.jobs.busy());
            }
            if let Some(c) = check.as_mut() {
                c.tick(
                    &w,
                    &mut layers,
                    &mut app,
                    welcome.as_ref(),
                    tool.window.as_ref(),
                );
            }
            return layers.active() || w.get_dragging();
        }
        false
    })
}

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod catalog;
mod clipboard;
mod collection;
mod desktop;
mod desktop_layer;
mod desktop_position;
mod diagnostics;
mod download;
mod drag_preview;
mod drop_jobs;
mod drop_target;
mod group_icon;
mod i18n;
mod identity;
mod layout;
mod loader;
mod monitor;
mod panels;
mod plugins;
mod preferences;
mod public_restore;
mod relocate;
mod runtime;
mod session;
mod shell;
mod shell_menu;
mod sources;
mod startup;
mod storage;
mod system_theme;
mod tabs;
mod todo;
mod tool;
mod tray;
mod update;
mod welcome;
mod widgets;
mod window_paint;
mod workspace;

use slint::{ComponentHandle, Timer, TimerMode};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};
use workspace::{Outcome, Workspace};
slint::include_modules!();

fn data_dir() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("BOOM_TOOL_DATA_DIR") {
        let dir = PathBuf::from(value);
        if dir.is_absolute() {
            return Ok(dir);
        }
        return Err("BOOM_TOOL_DATA_DIR 应为绝对路径".into());
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("BoomTool"))
        .ok_or_else(|| "无法获取本地应用数据目录".into())
}

fn report(w: &AppWindow, result: Outcome) {
    if let Err(e) = result {
        w.set_message(e.into());
        w.set_modal(7);
    }
}

fn run() -> Outcome {
    if std::env::args_os().any(|a| a == "--quit") {
        return tray::request_exit();
    }
    update::finish().map_err(|e| e.to_string())?;
    if tray::is_running()? {
        return Ok(());
    }
    let ui = window_paint::create()?;
    ui.window().set_size(slint::LogicalSize::new(1260., 798.));
    // 先取得托盘单实例所有权，避免两个进程同时恢复分组。
    let mut layers = runtime::Runtime::new(tray::Tray::new()?, data_dir()?)?;
    let jobs = layers.jobs.clone();
    let state = Rc::new(RefCell::new(Workspace::new(&ui, data_dir()?)?));
    macro_rules! bind {
        ($cb:ident,|$a:ident,$w:ident $(,$arg:ident)*| $method:expr) => {{
            let weak=ui.as_weak();
            let shared=state.clone();
            ui.$cb(move |$($arg),*|{
                let Some(handle)=weak.upgrade() else {return};
                let Ok(mut guard)=shared.try_borrow_mut() else {return};
                let $a=&mut *guard;
                let $w=&handle;
                report($w,$method);
            });
        }};
    }
    bind!(on_change_color, |a, w, key, value| {
        preferences::color(&a.db, w, key.as_str(), value.as_str())
    });
    bind!(on_command, |a, w, c| a.command(w, c.as_str()));
    bind!(on_item_action, |a, w, id, c| a.item(w, id, c.as_str()));
    bind!(on_group_action, |a, w, id, c| a.group(w, id, c.as_str()));
    bind!(on_dropped, |a, w, i, from, to| a.drop_on(w, i, from, to));
    bind!(on_assign, |a, w, id| a.assign(w, id));
    bind!(on_preference, |a, w, key, value| a.preference(
        w,
        key.as_str(),
        value
    ));
    bind!(on_query, |a, w, query| {
        a.clear(w);
        a.cat.search = query.to_string();
        a.cat.focused = None;
        w.set_page(0);
        a.render(w);
        Ok(())
    });
    let mut welcome = None;
    if std::env::args_os().any(|a| a == "--manage")
        || ui.get_modal() != 0
        || ui.get_options().manage
    {
        runtime::Runtime::manage(&ui)?;
    } else if state.borrow().cat.groups.is_empty() {
        welcome = Some(welcome::show(&ui, &state)?);
    } else if state.borrow().cat.pinned.is_empty() {
        runtime::Runtime::manage(&ui)?;
    }
    let mut check = diagnostics::Check::requested();
    let mut tool = tool::Tools::default();
    let mut updater = update::Updater::new();
    let timer = Timer::default();
    let mut last_window = None;
    let mut next_system_check = std::time::Instant::now();
    let weak = ui.as_weak();
    let shared = state.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(20), move || {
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
            if let Err(error) = layers
                .tick(&w, &mut app)
                .and_then(|_| tool.sync(&w, app.editing, app.tab_parent.is_some()))
            {
                eprintln!("桌面格子错误 {error}");
                if !w.window().is_visible() {
                    w.set_detached(true);
                }
                report(&w, Err(error));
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
        }
    });
    let result = slint::run_event_loop_until_quit().map_err(|e| e.to_string());
    timer.stop();
    while let Some((_, result)) = jobs.next(true) {
        if let Err(e) = result {
            eprintln!("{e}");
        }
    }
    // 关管理窗口或隐藏格子不会结束事件循环。默认保留收纳，仅在用户开启选项时归还桌面原件。
    session::leave(&state.borrow().db)?;
    result
}

fn main() {
    if let Err(message) = run() {
        eprintln!("{message}");
        if diagnostics::Check::requested().is_some() {
            std::process::exit(1);
        }
        rfd::MessageDialog::new()
            .set_title("Boom 桌面")
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}

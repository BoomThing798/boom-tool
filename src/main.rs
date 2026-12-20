#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod backdrop;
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
#[cfg(windows)]
mod elevation;
mod group_icon;
mod i18n;
mod icon_library;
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
mod scheduler;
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

use slint::ComponentHandle;
use std::{cell::RefCell, path::PathBuf, rc::Rc};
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
    #[cfg(windows)]
    if elevation::handoff()? {
        return Ok(());
    }
    if std::env::args_os().any(|a| a == "--quit") {
        return tray::request_exit();
    }
    update::finish().map_err(|e| e.to_string())?;
    if tray::is_running()? {
        return Ok(());
    }
    let ui = window_paint::create()?;
    icon_library::bind(&ui);
    ui.window().set_size(slint::LogicalSize::new(1260., 798.));
    // 先取得托盘单实例所有权，避免两个进程同时恢复分组。
    let layers = runtime::Runtime::new(tray::Tray::new()?, data_dir()?)?;
    let jobs = layers.jobs.clone();
    let (_lease, db) = session::watch::start(&data_dir()?)?;
    let state = Rc::new(RefCell::new(Workspace::new(&ui, db)?));
    macro_rules! bind {
        ($cb:ident,|$a:ident,$w:ident $(,$arg:ident)*| $method:expr) => {{
            let weak=ui.as_weak();
            let shared=state.clone();
            ui.$cb(move |$($arg),*|{
                scheduler::wake();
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
    let timer = runtime::driver::start(&ui, state.clone(), layers, welcome);
    let result = slint::run_event_loop_until_quit().map_err(|e| e.to_string());
    timer.stop();
    if let Err(error) = state.borrow_mut().plugins.shutdown() {
        eprintln!("{error}");
    }
    while let Some((_, result)) = jobs.next(true) {
        if let Err(e) = result {
            eprintln!("{e}");
        }
    }
    session::watch::finish(&state.borrow().db, update::restarting())?;
    result
}

fn main() {
    if let Some(token) = std::env::args_os().find_map(|arg| {
        arg.to_str()?
            .strip_prefix("--watch-parent=")
            .map(str::to_owned)
    }) {
        if let Err(e) = data_dir().and_then(|root| session::watch::run(&root, &token)) {
            eprintln!("{e}");
        }
        return;
    }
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

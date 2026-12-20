//! 仅在显式指定独立数据目录和 --check-desktop 时运行窗口自检。
use crate::{
    AppWindow, WelcomeWindow,
    runtime::Runtime,
    tray::Action,
    workspace::{Outcome, Workspace},
};
use slint::{ComponentHandle, Model};
use std::{
    fs::File,
    io::Write,
    time::{Duration, Instant},
};

pub struct Check {
    start: Instant,
    phase: usize,
    fixture: Option<std::path::PathBuf>,
}
impl Check {
    pub fn requested() -> Option<Self> {
        (std::env::var_os("BOOM_TOOL_DATA_DIR").is_some()
            && std::env::args_os().any(|a| a == "--check-desktop"))
        .then(|| Self {
            start: Instant::now(),
            phase: 0,
            fixture: None,
        })
    }
    pub fn tick(
        &mut self,
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        welcome: Option<&WelcomeWindow>,
        tool: Option<&crate::ToolWindow>,
    ) {
        if self.phase >= 45
            || self.start.elapsed()
                < Duration::from_millis(
                    [
                        900, 950, 1100, 400, 450, 450, 600, 900, 500, 500, 500, 500, 500, 500, 500,
                        500, 600, 600, 3400, 600, 450, 450, 450, 650, 650, 450, 650, 350, 950, 450,
                        450, 450, 700, 400, 700, 500, 750, 750, 900, 1400, 650, 1300, 1200, 900,
                        900,
                    ][self.phase],
                )
        {
            return;
        }
        let result = self.step(w, r, app, welcome, tool);
        if let Err(e) = result {
            if let Ok(mut log) = File::options()
                .create(true)
                .append(true)
                .open(app.data.join("check.log"))
            {
                let _ = writeln!(log, "check failed: {e}");
            }
            eprintln!("check failed: {e}");
            let _ = slint::quit_event_loop();
        }
        self.phase += 1;
        self.start = Instant::now();
    }
    // 通过真实 Slint 命中测试和鼠标捕获，注入独立窗口坐标，不移动系统鼠标。
    fn send_pointer(
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        phase: u8,
        x: f32,
        y: f32,
    ) -> Outcome {
        use slint::platform::{PointerEventButton, WindowEvent};
        let b = &r.boxes[0];
        let (left, top, _, _) = b.visible_rect();
        let window = b.ui.window();
        let scale = window.scale_factor();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        window.dispatch_event(match phase {
            0 => WindowEvent::PointerPressed { position, button },
            2 => WindowEvent::PointerReleased { position, button },
            _ => WindowEvent::PointerMoved { position },
        });
        for event in r.queue.borrow_mut().iter_mut() {
            if let crate::widgets::Event::Pointer { point, .. } = event {
                *point = (
                    left + (x * scale).round() as i32,
                    top + (y * scale).round() as i32,
                );
            }
        }
        r.tick(w, app)
    }
    // 通过 Slint 命中测试点击锁，再从左下角拖动，覆盖贴右边的组件。
    fn check_panel(
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        id: i64,
        file: &mut File,
    ) -> Outcome {
        use slint::platform::{PointerEventButton, WindowEvent};
        let panel = |r: &Runtime| r.boxes.iter().position(|b| b.id == id).ok_or("找不到组件");
        let initial = r.boxes[panel(r)?].layout;
        let send = |r: &mut Runtime, app: &mut Workspace, drag: bool| -> Outcome {
            let b = &r.boxes[panel(r)?];
            let window = b.ui.window();
            let scale = window.scale_factor();
            let size = window.size().to_logical(scale);
            let (x, y) = if drag {
                (4., size.height - 4.)
            } else {
                (
                    size.width - if id == crate::monitor::ID { 58. } else { 98. },
                    22.,
                )
            };
            let button = PointerEventButton::Left;
            let mut position = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            if drag {
                position.x -= 30.;
                position.y += 24.;
                window.dispatch_event(WindowEvent::PointerMoved { position });
            }
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            for ev in r.queue.borrow_mut().iter_mut() {
                if let crate::widgets::Event::Pointer {
                    group,
                    phase,
                    point,
                    ..
                } = ev
                    && *group == id
                {
                    *point = if *phase == 0 { (100, 100) } else { (70, 124) };
                }
            }
            r.tick(w, app)
        };
        for lock in [true, false] {
            send(r, app, false)?;
            let b = &r.boxes[panel(r)?];
            let saved =
                crate::layout::load(&app.db, id, &crate::desktop_layer::work_areas(), initial)?;
            if b.ui.get_locked() != lock || saved.locked != lock {
                return Err(format!("组件 {id} 锁定状态错误 {lock}"));
            }
            let before = b.layout.area;
            send(r, app, true)?;
            let after = r.boxes[panel(r)?].layout.area;
            let _ = writeln!(file, "panel {id} locked={lock} {before:?} -> {after:?}");
            if (lock && after != before) || (!lock && (after.2 <= before.2 || after.3 <= before.3))
            {
                return Err(format!("组件 {id} 缩放异常"));
            }
        }
        let index = panel(r)?;
        let panel = &mut r.boxes[index];
        panel.layout = initial;
        panel.apply()?;
        panel.save(&app.db, &crate::desktop_layer::work_areas())?;
        Ok(())
    }
    fn batch_start(
        &self,
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        file: &mut File,
    ) -> Outcome {
        let base = self.fixture.as_ref().ok_or("No fixture")?;
        let paths = [
            base.with_file_name("batch-a.txt"),
            base.with_file_name("batch-b.txt"),
        ];
        for p in &paths {
            File::create_new(p).map_err(|e| e.to_string())?;
        }
        let i = r
            .boxes
            .iter()
            .position(|b| app.cat.ordered(b.id).is_empty())
            .ok_or("No empty box")?;
        r.boxes.swap(0, i);
        crate::collection::move_items(&app.db, &paths, Some(r.boxes[0].id))?;
        app.refresh(w, true)?;
        r.sync(w, app)?;
        let ui = &r.boxes[0].ui;
        ui.set_list(false);
        ui.window().take_snapshot().map_err(|e| e.to_string())?;
        Self::send_pointer(w, r, app, 0, 9., 45.)?;
        Self::send_pointer(w, r, app, 1, 165., 98.)?;
        let img = r.boxes[0]
            .ui
            .window()
            .take_snapshot()
            .map_err(|e| e.to_string())?;
        image::save_buffer(
            app.data.join("marquee.png"),
            img.as_bytes(),
            img.width(),
            img.height(),
            image::ColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
        Self::send_pointer(w, r, app, 2, 165., 98.)?;
        let _ = writeln!(file, "marquee picked {:?}", app.picks);
        if app.picks.len() != 2 {
            return Err("Marquee failed".into());
        }
        let (x, y, _, _) = r.boxes[0].visible_rect();
        let (a, b, _, _) = r.boxes[1].visible_rect();
        let scale = r.boxes[0].ui.window().scale_factor();
        Self::send_pointer(w, r, app, 0, 40., 64.)?;
        for phase in [1, 2] {
            Self::send_pointer(
                w,
                r,
                app,
                phase,
                (a + 45 - x) as f32 / scale,
                (b + 60 - y) as f32 / scale,
            )?;
        }
        Ok(())
    }
    fn drag_between_tabs(
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        dest: i64,
        file: &mut File,
    ) -> Outcome {
        use slint::platform::WindowEvent;
        let dir = crate::collection::directory(&app.db, dest)?;
        for name in ["a.txt", "b.txt"] {
            File::create_new(dir.join(name)).map_err(|e| e.to_string())?;
        }
        app.refresh(w, true)?;
        r.sync(w, app)?;
        let spans = r.boxes[0].ui.get_spans();
        let a = spans.row_data(0).ok_or("缺少首标签")?;
        let b = spans.row_data(1).ok_or("缺少第二标签")?;
        let _ = writeln!(file, "tab widths {} {}", a.size, b.size);
        if a.size + 25. >= b.size || a.left + a.size >= b.left {
            return Err("标签宽度未适应文字".into());
        }
        let x = a.left + a.size * 0.5;
        for _ in 0..2 {
            Self::send_pointer(w, r, app, 0, x, 21.)?;
            Self::send_pointer(w, r, app, 2, x, 21.)?;
        }
        let ui = &r.boxes[0].ui;
        let img = ui.window().take_snapshot().map_err(|e| e.to_string())?;
        image::save_buffer(
            app.data.join("inline-title.png"),
            img.as_bytes(),
            img.width(),
            img.height(),
            image::ColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
        if ui.get_editing_id() != r.boxes[0].id as i32 {
            return Err("双击未进入重命名".into());
        }
        for text in [
            slint::SharedString::from("设计工具"),
            slint::platform::Key::Return.into(),
        ] {
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
        r.tick(w, app)?;
        if r.boxes[0].ui.get_editing_id() != -1
            || r.boxes[0].ui.get_group().title != "设计工具"
            || !app.db.groups()?.iter().any(|g| g.name == "设计工具")
        {
            return Err(format!(
                "回车保存失败，当前输入 {}",
                r.boxes[0].ui.get_draft()
            ));
        }
        let _ = writeln!(
            file,
            "inline double click, selection, enter and saved title verified"
        );
        let spans = r.boxes[0].ui.get_spans();
        let a = spans.row_data(0).unwrap();
        let b = spans.row_data(1).unwrap();
        if a.size <= 0. || b.size <= 0. || a.left + a.size > b.left {
            return Err(format!(
                "改名后标签拖放区域不可用，宽度为 {}、{}",
                a.size, b.size
            ));
        }
        let from_x = a.left + a.size * 0.5;
        let to_x = b.left + b.size * 0.5;
        Self::send_pointer(w, r, app, 0, 42., 60.)?;
        Self::send_pointer(w, r, app, 1, to_x, 21.)?;
        let native = r.boxes[0].ui.get_native_preview();
        let _ = writeln!(file, "native drag preview={native}");
        if !native {
            return Err("未显示跨窗口拖动图标".into());
        }
        if r.boxes[0].ui.get_preview_tab() != 1 || app.cat.ordered(dest).len() != 2 {
            return Err("未预览第二个标签".into());
        }
        Self::send_pointer(w, r, app, 1, from_x, 20.)?;
        if r.boxes[0].ui.get_preview_tab() != -1 {
            return Err("未返回原标签".into());
        }
        Self::send_pointer(w, r, app, 1, to_x, 21.)?;
        Self::send_pointer(w, r, app, 1, 96., 80.)?;
        if r.boxes[0].ui.get_drop_slot() != 1 {
            return Err("标签插入线不在第二位".into());
        }
        let img = r.boxes[0]
            .ui
            .window()
            .take_snapshot()
            .map_err(|e| e.to_string())?;
        image::save_buffer(
            app.data.join("tab-drop.png"),
            img.as_bytes(),
            img.width(),
            img.height(),
            image::ColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
        Self::send_pointer(w, r, app, 2, 96., 80.)?;
        if r.boxes[0].ui.get_native_preview() {
            return Err("松手后预览未关闭".into());
        }
        let ids = app.cat.ordered(dest);
        if r.boxes[0].id != dest
            || ids.len() != 3
            || !app.cat.entries[ids[1]].path.ends_with("会议记录.txt")
        {
            return Err("跨标签插入失败".into());
        }
        for name in ["a.txt", "b.txt"] {
            std::fs::remove_file(dir.join(name)).map_err(|e| e.to_string())?;
        }
        app.refresh(w, true)?;
        r.sync(w, app)?;
        let _ = writeln!(file, "tab drag hover, return, capture and insert verified");
        Ok(())
    }
    // 捕获打开和菜单请求，避免自检实际启动文件或弹出阻塞式系统菜单。
    fn check_clicks(
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        file: &mut File,
    ) -> Outcome {
        use slint::platform::{PointerEventButton, WindowEvent};
        let click = |button| {
            let win = r.boxes[0].ui.window();
            let position = slint::LogicalPosition::new(42., 62.);
            win.dispatch_event(WindowEvent::PointerPressed { position, button });
            win.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        click(PointerEventButton::Left);
        let mut actions = std::mem::take(&mut *r.queue.borrow_mut());
        if !actions
            .iter()
            .any(|e| matches!(e,crate::widgets::Event::Action(_,op,_) if op=="pick"))
            || actions
                .iter()
                .any(|e| matches!(e,crate::widgets::Event::Action(_,op,_) if op=="open"))
        {
            return Err("单击行为异常".into());
        }
        click(PointerEventButton::Left);
        let double = std::mem::take(&mut *r.queue.borrow_mut());
        if double
            .iter()
            .filter(|e| matches!(e,crate::widgets::Event::Action(_,op,_) if op=="open"))
            .count()
            != 1
        {
            return Err("双击未产生唯一打开请求".into());
        }
        click(PointerEventButton::Right);
        let right = std::mem::take(&mut *r.queue.borrow_mut());
        if !right
            .iter()
            .any(|e| matches!(e,crate::widgets::Event::Action(_,op,_) if op=="item"))
            || right
                .iter()
                .any(|e| matches!(e,crate::widgets::Event::Action(_,op,_) if op=="open"))
        {
            return Err("右键菜单请求异常".into());
        }
        r.queue.borrow_mut().append(&mut actions);
        r.tick(w, app)?;
        if app.picked != Some(0) || !app.icons.row_data(0).unwrap().picked {
            return Err("单击选中状态异常".into());
        }
        let _ = writeln!(file, "single select, double open, right context verified");
        app.pick(None);
        Ok(())
    }

    fn check_library(form: &crate::ToolWindow, data: &std::path::Path) -> Outcome {
        use slint::platform::{PointerEventButton, WindowEvent};
        let window = form.window();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        let snapshot = |name: &str| -> Outcome {
            let img = window.take_snapshot().map_err(|e| e.to_string())?;
            image::save_buffer(
                data.join(name),
                img.as_bytes(),
                img.width(),
                img.height(),
                image::ColorType::Rgba8,
            )
            .map_err(|e| e.to_string())
        };
        snapshot("icon-picker.png")?;
        click(356., 266.);
        snapshot("icon-library.png")?;
        click(387., 29.);
        snapshot("icon-license.png")?;
        click(39., 30.);
        snapshot("icon-return.png")?;
        click(88., 73.);
        for ch in "music".chars() {
            let text = slint::SharedString::from(ch.to_string());
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }
        snapshot("icon-search.png")?;
        click(44., 126.);
        if form.get_badge().symbol != "music" {
            return Err("图标库搜索或选择失败".into());
        }
        snapshot("icon-selection.png")
    }

    // 读取实际 HWND 客户区，避免仅验证离屏快照而漏掉窗口表面丢失。
    // 仅在隔离自检中破坏独立设置窗口边缘的一点，模拟旧帧像素丢失。
    // 切换标签只会使中部控件失效，下一阶段检查边缘是否也恢复。
    fn damage_margin(window: &slint::Window) -> Outcome {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC, SetPixel};
        let handle = window.window_handle();
        let RawWindowHandle::Win32(raw) =
            handle.window_handle().map_err(|e| e.to_string())?.as_raw()
        else {
            return Err("无法获取设置窗口".into());
        };
        let hwnd = raw.hwnd.get() as _;
        let y = window.size().height as i32 / 2;
        unsafe {
            let dc = GetDC(hwnd);
            if dc.is_null() {
                return Err("无法获取设置客户区".into());
            }
            let result = SetPixel(dc, 10, y, 0xff00ff);
            ReleaseDC(hwnd, dc);
            if result == u32::MAX {
                return Err("无法模拟绘制丢失".into());
            }
        }
        Ok(())
    }
    fn check_manager_frame(w: &AppWindow, file: &mut File) -> Outcome {
        Self::check_frame(w.window(), w.get_palette().canvas, "manager", file)
    }
    fn check_frame(
        window: &slint::Window,
        bg: slint::Color,
        label: &str,
        file: &mut File,
    ) -> Outcome {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
        let handle = window.window_handle();
        let RawWindowHandle::Win32(raw) =
            handle.window_handle().map_err(|e| e.to_string())?.as_raw()
        else {
            return Err("无法获取窗口".into());
        };
        let hwnd = raw.hwnd.get() as _;
        let size = window.size();
        let (x, y) = (size.width as i32, size.height as i32);
        let expected = u32::from_le_bytes([bg.red(), bg.green(), bg.blue(), 0]);
        let samples = unsafe {
            let dc = GetDC(hwnd);
            if dc.is_null() {
                return Err("无法读取窗口画面".into());
            }
            // 圆角随逻辑像素缩放。侧边仍要命中 damage_margin 写入的物理坐标。
            let inset = (10. * window.scale_factor()).ceil() as i32;
            let pixels = [
                (inset, inset),
                (x - inset, inset),
                (10, y / 2),
                (x - 10, y / 2),
                (inset, y - inset),
                (x - inset, y - inset),
            ]
            .map(|(a, b)| GetPixel(dc, a, b));
            ReleaseDC(hwnd, dc);
            pixels
        };
        let _ = writeln!(
            file,
            "{label} native frame {x}x{y} expected={expected:x} pixels={samples:x?}"
        );
        if samples.iter().any(|p| *p != expected) {
            return Err(format!("{label} 背景未完整绘制"));
        }
        Ok(())
    }

    fn step(
        &mut self,
        w: &AppWindow,
        r: &mut Runtime,
        app: &mut Workspace,
        welcome: Option<&WelcomeWindow>,
        tool: Option<&crate::ToolWindow>,
    ) -> Outcome {
        let mut file = File::options()
            .append(true)
            .create(true)
            .open(app.data.join("check.log"))
            .map_err(|e| e.to_string())?;
        let _ = writeln!(
            file,
            "phase {}  widgets={} manager={} entries={}",
            self.phase,
            r.boxes.len(),
            w.window().is_visible(),
            app.cat.entries.len()
        );
        if (32..=44).contains(&self.phase) {
            match self.phase {
                32 => {
                    Self::check_manager_frame(w, &mut file)?;
                    w.hide().map_err(|e| e.to_string())?;
                }
                33 | 35 => Runtime::manage(w)?,
                34 => {
                    Self::check_manager_frame(w, &mut file)?;
                    w.window().set_minimized(true);
                }
                36 => {
                    Self::check_manager_frame(w, &mut file)?;
                    w.window().set_size(slint::LogicalSize::new(1040., 680.));
                }
                37 => {
                    Self::check_manager_frame(w, &mut file)?;
                    let _ = writeln!(
                        file,
                        "manager reopen, minimize, restore and resize verified"
                    );
                }
                _ => {}
            }
            if self.phase == 37 {
                app.preference(w, "language", 1)?;
                w.set_settings_page(6);
                w.set_modal(6);
            }
            if self.phase == 38 {
                if !crate::i18n::en() {
                    return Err("language switch".into());
                }
                let img = w.window().take_snapshot().map_err(|e| e.to_string())?;
                image::save_buffer(
                    app.data.join("english.png"),
                    img.as_bytes(),
                    img.width(),
                    img.height(),
                    image::ColorType::Rgba8,
                )
                .map_err(|e| e.to_string())?;
                w.set_modal(0);
                app.preference(w, "language", 0)?;
            }
            if self.phase == 38 {
                {
                    if !w
                        .get_plugins()
                        .row_data(0)
                        .is_some_and(|p| p.key == "boom-taskbar" && p.installed && !p.enabled)
                    {
                        return Err("Built-in taskbar must start disabled".into());
                    }
                    app.command(w, "plugin/toggle/boom-taskbar")?;
                }
                for id in ["clock", "clipboard"] {
                    app.command(w, &format!("plugin/install/{id}"))?;
                    app.command(w, &format!("plugin/toggle/{id}"))?;
                }
                app.plugins.sample_history();
                w.set_settings_page(4);
                w.set_modal(6);
            }
            if self.phase == 39 {
                let ui = &r
                    .boxes
                    .iter()
                    .find(|p| p.id == -3)
                    .ok_or("剪贴板未加载")?
                    .ui;
                if ui.get_clip_rows().row_count() != 2 || !ui.get_clip_paused() {
                    return Err("剪贴板数据错误".into());
                }
                let clock = &r.boxes.iter().find(|p| p.id < -3).ok_or("时钟未加载")?.ui;
                if clock.get_plugin_value().len() != 8 {
                    return Err("时钟插件未运行".into());
                }
                for (name, window) in [
                    ("plugins", w.window()),
                    ("clipboard", ui.window()),
                    ("clock", clock.window()),
                ] {
                    let img = window.take_snapshot().map_err(|e| e.to_string())?;
                    image::save_buffer(
                        app.data.join(format!("{name}.png")),
                        img.as_bytes(),
                        img.width(),
                        img.height(),
                        image::ColorType::Rgba8,
                    )
                    .map_err(|e| e.to_string())?;
                }
                ui.set_clip_query("采购".into());
                ui.invoke_action("clip-query".into(), 0);
                r.tick(w, app)?;
                if r.boxes
                    .iter()
                    .find(|p| p.id == -3)
                    .unwrap()
                    .ui
                    .get_clip_rows()
                    .row_count()
                    != 1
                {
                    return Err("剪贴板搜索失败".into());
                }
                for id in ["clock", "clipboard"] {
                    app.command(w, &format!("plugin/remove/{id}"))?;
                }
                {
                    if !w.get_plugins().row_data(0).is_some_and(|p| p.enabled) {
                        return Err("Taskbar process stopped unexpectedly".into());
                    }
                    app.command(w, "plugin/toggle/boom-taskbar")?;
                    if w.get_plugins()
                        .row_data(0)
                        .is_none_or(|p| !p.installed || p.enabled)
                    {
                        return Err("Taskbar disable failed".into());
                    }
                    let _ = writeln!(file, "standalone taskbar lifecycle verified");
                }
                w.set_modal(0);
            }
            if self.phase == 40 {
                if r.boxes.iter().any(|p| p.id <= -3) {
                    return Err("卸载后残留窗口".into());
                }
                let _ = writeln!(
                    file,
                    "plugin install, activation, render, search and unload verified"
                );
                let path = app.data.join("test-wallpaper.png");
                image::RgbaImage::from_pixel(400, 240, image::Rgba([12, 72, 189, 255]))
                    .save(&path)
                    .map_err(|e| e.to_string())?;
                app.db.set("backdrop.file", path.to_str().unwrap())?;
                crate::preferences::change(&app.db, w, "backdrop", 3)?;
                app.backdrop.request(w, &app.db)?;
            }
            if self.phase == 41 {
                let b = r
                    .boxes
                    .iter()
                    .find(|b| b.id > 0)
                    .ok_or("No box for edge test")?;
                if b.ui.get_backdrop().size().width != 320 {
                    return Err("Blurred background not applied".into());
                }
                b.check_edge()?;
                let _ = writeln!(
                    file,
                    "blurred background, edge hide and hover reveal verified"
                );
            }
            if self.phase == 41 {
                self.batch_start(w, r, app, &mut file)?;
            }
            if self.phase == 42 {
                let paths = app
                    .cat
                    .entries
                    .iter()
                    .filter(|e| {
                        e.path
                            .file_name()
                            .is_some_and(|s| s == "batch-a.txt" || s == "batch-b.txt")
                    })
                    .map(|e| e.path.clone())
                    .collect::<Vec<_>>();
                if r.jobs.busy()
                    || paths.len() != 2
                    || paths
                        .iter()
                        .any(|p| app.cat.mapped.get(p) != Some(&r.boxes[1].id))
                {
                    return Err("Batch move failed".into());
                }
                app.move_selection(w, &paths, None)?;
                for name in ["batch-a.txt", "batch-b.txt"] {
                    if !self.fixture.as_ref().unwrap().with_file_name(name).exists() {
                        return Err("Missing restored fixture".into());
                    }
                }
                let _ = writeln!(
                    file,
                    "marquee, batch drag to another box and restore verified"
                );
                r.queue
                    .borrow_mut()
                    .push_back(crate::widgets::Event::Action(
                        r.boxes[0].id,
                        "topmost".into(),
                        -1,
                    ));
            }
            if self.phase == 43 {
                use windows_sys::Win32::UI::WindowsAndMessaging::*;
                let pinned = r
                    .boxes
                    .iter()
                    .find(|b| b.layer.topmost)
                    .ok_or("Topmost box missing")?;
                if pinned.layer.embedded()
                    || unsafe { GetWindowLongW(pinned.layer.hwnd() as _, GWL_EXSTYLE) } as u32
                        & WS_EX_TOPMOST
                        == 0
                {
                    return Err("Topmost style missing".into());
                }
                r.queue
                    .borrow_mut()
                    .push_back(crate::widgets::Event::Action(
                        pinned.id,
                        "topmost".into(),
                        -1,
                    ));
            }
            if self.phase == 44 {
                if r.boxes.len() != 2 || r.boxes.iter().any(|b| b.layer.topmost) {
                    return Err("Unpin failed".into());
                }
                let _ = writeln!(file, "topmost and return to desktop verified");
            }
            if self.phase != 44 {
                return Ok(());
            }
        }
        for b in &r.boxes {
            use windows_sys::Win32::{
                Foundation::{HWND, POINT},
                Graphics::Gdi::ScreenToClient,
                UI::WindowsAndMessaging::*,
            };
            let hwnd = b.layer.hwnd() as HWND;
            let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 };
            if ex & WS_EX_APPWINDOW != 0 || (!b.layer.embedded() && ex & WS_EX_TOOLWINDOW == 0) {
                return Err("格子不应作为独立应用出现在任务栏".into());
            }
            let (left, top, _, _) = b.layer.rect();
            let mut pt = POINT {
                x: left + 30,
                y: top + 20,
            };
            // 核对格子可见，并且桌面父窗口的命中测试会找到这个格子。
            unsafe {
                let parent = GetParent(hwnd);
                let visible = IsWindowVisible(hwnd) != 0;
                let hit = if !parent.is_null() {
                    ScreenToClient(parent, &mut pt);
                    ChildWindowFromPointEx(
                        parent,
                        pt,
                        CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
                    ) == hwnd
                } else {
                    false
                };
                let _ = writeln!(file, "visible={visible} hit={hit}");
            }
            let _ = writeln!(
                file,
                "id={}  embedded={} valid={} drop={} rect={:?} client={:?} items={} folded={}",
                b.id,
                b.layer.embedded(),
                b.layer.valid(),
                b.target.is_some(),
                b.layer.rect(),
                b.ui.window().size(),
                b.ui.get_group().entries.row_count(),
                b.ui.get_folded()
            );
            if matches!(self.phase, 1 | 2 | 3 | 7 | 9 | 10 | 11 | 12) {
                // 临时重复测试图标，仅用于检查两种滚动条。真实文件和管理器模型不变。
                let original = b.ui.get_group();
                let preview = self.fixture.is_some()
                    && matches!(self.phase, 9 | 12)
                    && original.entries.row_count() == 1;
                if preview {
                    if self.phase == 9 {
                        // 四列、不到两行的高度。第 5、6 项必须在不滚动时就可见。
                        let scale = b.ui.get_scale();
                        b.ui.set_scale(3);
                        let snapshot = |count| {
                            let mut group = original.clone();
                            group.entries =
                                std::rc::Rc::new(slint::VecModel::from(vec![0; count])).into();
                            b.ui.set_group(group);
                            b.ui.window().take_snapshot().map_err(|e| e.to_string())
                        };
                        let first = snapshot(4)?;
                        let six = snapshot(6)?;
                        b.ui.set_scale(scale);
                        let changed = first
                            .as_bytes()
                            .chunks_exact(4)
                            .zip(six.as_bytes().chunks_exact(4))
                            .enumerate()
                            .filter(|(i, (a, b))| {
                                i / six.width() as usize > six.height() as usize * 3 / 5 && a != b
                            })
                            .count();
                        if changed < 100 {
                            return Err("第二行被挤出格子".into());
                        }
                        image::save_buffer(
                            app.data.join("six-icons.png"),
                            six.as_bytes(),
                            six.width(),
                            six.height(),
                            image::ColorType::Rgba8,
                        )
                        .map_err(|e| e.to_string())?;
                        let _ = writeln!(file, "partial second row verified: {changed} pixels");
                    }
                    let mut many = original.clone();
                    many.entries = std::rc::Rc::new(slint::VecModel::from(vec![0; 35])).into();
                    b.ui.set_group(many);
                    b.ui.set_list(self.phase == 12);
                    use slint::platform::WindowEvent;
                    b.ui.window().dispatch_event(WindowEvent::PointerExited);
                    let idle = b.ui.window().take_snapshot().map_err(|e| e.to_string())?;
                    b.ui.window().dispatch_event(WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(40., 78.),
                    });
                    let hovered = b.ui.window().take_snapshot().map_err(|e| e.to_string())?;
                    let strip = |img: &slint::SharedPixelBuffer<slint::Rgba8Pixel>| {
                        img.as_bytes()
                            .chunks_exact(img.width() as usize * 4)
                            .skip(80)
                            .take(80)
                            .flat_map(|row| row[row.len() - 80..].iter().copied())
                            .collect::<Vec<_>>()
                    };
                    b.ui.window().dispatch_event(WindowEvent::PointerExited);
                    let left = b.ui.window().take_snapshot().map_err(|e| e.to_string())?;
                    if strip(&idle) == strip(&hovered) || strip(&idle) != strip(&left) {
                        return Err("滚动条悬停显隐失败".into());
                    }
                    let _ = writeln!(file, "hover verified list={}", b.ui.get_list());
                    b.ui.window().dispatch_event(WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(40., 78.),
                    });
                    b.ui.set_drag_x(15.);
                    b.ui.set_drag_y(51.);
                    if b.ui.get_drop_slot() != 0 {
                        return Err("首位插入点无效".into());
                    }
                    b.ui.set_drag_index(0);
                }
                match b.ui.window().take_snapshot() {
                    Ok(img) => {
                        let _ = image::save_buffer(
                            app.data.join(format!("box-{}-{}.png", self.phase, b.id)),
                            img.as_bytes(),
                            img.width(),
                            img.height(),
                            image::ColorType::Rgba8,
                        );
                    }
                    Err(e) => {
                        let _ = writeln!(file, "snapshot failed: {e}");
                    }
                }
                if preview {
                    b.ui.set_drag_index(-1);
                    b.ui.window()
                        .dispatch_event(slint::platform::WindowEvent::PointerExited);
                    b.ui.set_group(original);
                    b.ui.set_list(b.layout.list);
                }
            }
        }
        match self.phase {
            0 => {
                if let Some(first) = welcome {
                    if !app.cat.entries.is_empty()
                        || !app.cat.groups.is_empty()
                        || !r.boxes.is_empty()
                    {
                        return Err("非空初始状态".into());
                    }
                    let img = first.window().take_snapshot().map_err(|e| e.to_string())?;
                    image::save_buffer(
                        app.data.join("welcome.png"),
                        img.as_bytes(),
                        img.width(),
                        img.height(),
                        image::ColorType::Rgba8,
                    )
                    .map_err(|e| e.to_string())?;
                    let _ = writeln!(file, "empty startup verified");
                    let dir = app
                        .data
                        .with_file_name(format!("check-source-{}", std::process::id()));
                    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
                    let path = dir.join("会议记录.txt");
                    File::create_new(&path)
                        .and_then(|mut f| f.write_all(b"check"))
                        .map_err(|e| e.to_string())?;
                    self.fixture = Some(path);
                    crate::welcome::create(app, w, "AI".into())?;
                    app.command(w, "new")?;
                    app.tab_parent = Some(app.cat.groups[0].id);
                    w.set_draft("代码编辑器".into());
                    w.set_badge(crate::Badge {
                        kind: 3,
                        ..Default::default()
                    });
                    app.command(w, "save")?;
                }
            }
            1 => {
                if let Some(path) = &self.fixture {
                    use windows::{
                        Win32::{
                            Foundation::POINTL,
                            System::{
                                Com::IDataObject, Ole::DROPEFFECT_MOVE,
                                SystemServices::MODIFIERKEYS_FLAGS,
                            },
                            UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
                        },
                        core::HSTRING,
                    };
                    let b = r.boxes.first().ok_or("未创建格子")?;
                    let first = b.ui.get_tabs().row_data(0).ok_or("没有标签")?;
                    if b.id == first.id as i64 {
                        return Err("新标签未激活".into());
                    }
                    b.ui.invoke_action("tab".into(), first.id);
                    r.tick(w, app)?;
                    let b = r.boxes.first().ok_or("切换后没有格子")?;
                    if b.id != first.id as i64 {
                        return Err("未切换到首个标签".into());
                    }
                    if !app.cat.entries.is_empty() {
                        return Err("收纳前已有数据".into());
                    }
                    let sink = &b.target.as_ref().ok_or("没有注册拖放")?.sink;
                    let mut effect = DROPEFFECT_MOVE;
                    // 只向当前测试格子已注册的 OLE 接收器投递本次新建的文件。
                    unsafe {
                        let item: IShellItem =
                            SHCreateItemFromParsingName(&HSTRING::from(path.as_path()), None)
                                .map_err(|e| e.to_string())?;
                        let data: IDataObject = item
                            .BindToHandler(None, &BHID_DataObject)
                            .map_err(|e| e.to_string())?;
                        use windows::{
                            Win32::UI::Shell::IDataObjectAsyncCapability, core::Interface,
                        };
                        let op = data
                            .cast::<IDataObjectAsyncCapability>()
                            .map_err(|e| e.to_string())?;
                        op.SetAsyncMode(true).map_err(|e| e.to_string())?;
                        sink.DragEnter(
                            &data,
                            MODIFIERKEYS_FLAGS(0),
                            POINTL::default(),
                            &mut effect,
                        )
                        .map_err(|e| e.to_string())?;
                        if effect != DROPEFFECT_MOVE {
                            return Err("未接受移动".into());
                        }
                        let start = Instant::now();
                        sink.Drop(&data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
                            .map_err(|e| e.to_string())?;
                        let _ = writeln!(
                            file,
                            "OLE drop callback {:?}, async={}",
                            start.elapsed(),
                            r.jobs.busy()
                        );
                        if !r.jobs.busy() || effect.0 != 0 {
                            return Err("异步收纳未启动".into());
                        }
                    }
                }
            }
            2 => {
                if let Some(path) = &self.fixture {
                    let entry = app.cat.entries.first().ok_or("格子内容未刷新")?;
                    if r.boxes[0].ui.get_group().entries.row_count() != 1
                        || path.exists()
                        || r.jobs.busy()
                        || app.db.origin(&entry.path)?.as_ref() != Some(path)
                        || std::fs::read(&entry.path).ok().as_deref() != Some(b"check")
                    {
                        return Err("收纳或原路径记录失败".into());
                    }
                    let _ = writeln!(file, "collection content and origin verified");
                    Self::check_clicks(w, r, app, &mut file)?;
                    let x = r.boxes[0]
                        .ui
                        .window()
                        .size()
                        .to_logical(r.boxes[0].ui.window().scale_factor())
                        .width
                        - 81.;
                    for locked in [true, false] {
                        Self::send_pointer(w, r, app, 0, x, 21.)?;
                        Self::send_pointer(w, r, app, 2, x, 21.)?;
                        let b = &r.boxes[0];
                        if b.ui.get_locked() != locked
                            || crate::layout::load(
                                &app.db,
                                b.host,
                                &crate::desktop_layer::work_areas(),
                                b.layout,
                            )?
                            .locked
                                != locked
                        {
                            return Err("Box header lock state mismatch".into());
                        }
                    }
                    let _ = writeln!(file, "box header lock and unlock verified");
                }
                r.tray_command(w, app, Action::Collapse)?;
            }
            3 => r.tray_command(w, app, Action::Expand)?,
            4 => {
                if let Some(b) = r.boxes.first() {
                    use crate::widgets::Event;
                    use slint::platform::{PointerEventButton, WindowEvent};
                    let window = b.ui.window();
                    let scale = window.scale_factor();
                    let (x, y, width, height) = b.visible_rect();
                    let (ww, hh) = (width as f32 / scale, height as f32 / scale);
                    for (edge, px, py) in [
                        (1, 3., hh / 2.),
                        (2, ww - 3., hh / 2.),
                        (4, ww / 2., 3.),
                        (8, ww / 2., hh - 3.),
                        (5, 10., 10.),
                        (6, ww - 10., 10.),
                        (9, 10., hh - 10.),
                        (10, ww - 10., hh - 10.),
                    ] {
                        let position = slint::LogicalPosition::new(px, py);
                        let button = PointerEventButton::Left;
                        window.dispatch_event(WindowEvent::PointerPressed { position, button });
                        if !matches!(r.queue.borrow().back(),Some(Event::Pointer{kind:1,phase:0,item,..}) if *item==edge)
                        {
                            return Err(format!("格子缩放热区未命中 {edge}"));
                        }
                        window.dispatch_event(WindowEvent::PointerReleased { position, button });
                    }
                    let group = b.id;
                    let resize = |phase, point| Event::Pointer {
                        group,
                        kind: 1,
                        phase,
                        item: 1,
                        point,
                    };
                    r.queue.borrow_mut().extend([
                        resize(0, (x, y)),
                        resize(1, (x - 60, y + 20)),
                        resize(2, (x - 60, y + 20)),
                    ]);
                    r.tick(w, app)?;
                    if r.boxes[0].visible_rect() != (x - 60, y, width + 60, height)
                        || r.boxes[0].layer.rect() != (x - 60, y, width + 60, height)
                    {
                        return Err("拖动左边时右边未固定".into());
                    }
                    r.queue.borrow_mut().extend([
                        resize(0, (x - 60, y)),
                        resize(1, (x, y)),
                        resize(2, (x, y)),
                    ]);
                    let _ = writeln!(
                        file,
                        "all eight resize handles and native left edge anchoring verified"
                    );
                    let b = &r.boxes[0];
                    for kind in [0, 1] {
                        for (phase, point) in [
                            (0, (500, 500)),
                            (1, (459, 500)),
                            (2, (440, 500)),
                            (0, (440, 500)),
                            (1, (480, 500)),
                            (2, (500, 500)),
                        ] {
                            r.queue.borrow_mut().push_back(Event::Pointer {
                                group: b.id,
                                kind,
                                phase,
                                item: if kind == 1 { 10 } else { -1 },
                                point,
                            });
                        }
                    }
                }
                r.tick(w, app)?;
                r.tray_command(w, app, Action::Toggle)?;
            }
            5 => {
                r.tray_command(w, app, Action::Toggle)?;
                // 同一轮事件循环里连续刷新，第二次不能假定新建窗口已有 HWND。
                r.sync(w, app)?;
                r.sync(w, app)?;
            }
            6 => r.tray_command(w, app, Action::Manage)?,
            phase => {
                if matches!(phase, 16 | 17 | 18) {
                    let (x, y, width, height) = tool
                        .and_then(|t| crate::desktop_layer::window_bounds(t.window()))
                        .ok_or("无法读取小窗位置")?;
                    let centered =
                        crate::desktop_layer::work_areas()
                            .iter()
                            .any(|&(l, t, w, h)| {
                                (2 * (x - l) - (w - width).max(0)).abs() <= 1
                                    && (2 * (y - t) - (h - height).max(0)).abs() <= 1
                            });
                    let _ = writeln!(
                        file,
                        "form center={centered} rect={x},{y},{width},{height} areas={:?}",
                        crate::desktop_layer::work_areas()
                    );
                    if !centered {
                        return Err("小窗未居中".into());
                    }
                }
                if (16..=19).contains(&phase) && w.window().is_visible() {
                    return Err("意外弹出管理窗口".into());
                }
                if matches!(phase, 18 | 19) {
                    let form = tool.ok_or("独立设置窗口丢失")?;
                    Self::check_frame(
                        form.window(),
                        form.get_palette().surface,
                        "settings",
                        &mut file,
                    )?;
                    if phase == 19
                        && (!form.get_update_ready()
                            || form.get_tab() != 6
                            || form.get_update_status() != "模拟更新已下载并校验")
                    {
                        return Err("设置页未刷新更新状态".into());
                    }
                }
                if let Ok(img) = tool
                    .map(|t| t.window())
                    .unwrap_or(w.window())
                    .take_snapshot()
                {
                    let _ = image::save_buffer(
                        app.data.join(if phase == 7 {
                            "manager.png".into()
                        } else {
                            format!("view-{phase}.png")
                        }),
                        img.as_bytes(),
                        img.width(),
                        img.height(),
                        image::ColorType::Rgba8,
                    );
                }
                if self.fixture.is_some() {
                    let b = r.boxes.first().ok_or("找不到格子")?;
                    if b.ui.get_radius() != w.get_radius()
                        || b.ui.get_palette().dark != w.get_palette().dark
                    {
                        return Err("格子未跟随全局外观".into());
                    }
                    let _ = writeln!(
                        file,
                        "appearance mode={} dark={} radius={} opacity={} settings={} tab={}",
                        w.get_options().mode,
                        w.get_palette().dark,
                        w.get_radius(),
                        b.layout.opacity,
                        w.get_modal(),
                        w.get_settings_page()
                    );
                    match phase {
                        7 => {
                            app.preference(w, "mode", 1)?;
                            r.tray_command(w, app, Action::Settings)?;
                            return Ok(());
                        }
                        8 => {
                            if !w.get_options().restore_on_exit
                                || !b.ui.get_restore_on_exit()
                                || w.get_options().exit_mode != 0
                                || !w.get_options().recovery
                            {
                                return Err("默认应智能恢复".into());
                            }
                            let settings = tool
                                .map(|form| form.window())
                                .unwrap_or_else(|| w.window())
                                .take_snapshot()
                                .map_err(|e| e.to_string())?;
                            image::save_buffer(
                                app.data.join("smart-settings.png"),
                                settings.as_bytes(),
                                settings.width(),
                                settings.height(),
                                image::ColorType::Rgba8,
                            )
                            .map_err(|e| e.to_string())?;
                            app.preference(w, crate::session::GUARD, 0)?;
                            if w.get_options().recovery {
                                return Err("异常恢复开关未生效".into());
                            }
                            app.preference(w, crate::session::GUARD, 1)?;
                            app.preference(w, crate::session::EXIT_MODE, 1)?;
                            if !w.get_options().restore_on_exit
                                || app.db.get(crate::session::EXIT_MODE)?.as_deref() != Some("1")
                            {
                                return Err("退出恢复设置未保存".into());
                            }
                            app.preference(w, crate::session::EXIT_MODE, 2)?;
                            if w.get_options().restore_on_exit
                                || app.db.get(crate::session::EXIT_MODE)?.as_deref() != Some("2")
                            {
                                return Err("保留收纳设置未保存".into());
                            }
                            let _ = writeln!(file, "smart default and exit modes verified");
                            w.set_settings_page(1);
                            app.preference(w, "radius", 0)?;
                            app.preference(w, "opacity", 85)?;
                            app.preference(w, "mode", 2)?;
                            return Ok(());
                        }
                        9 => {
                            w.set_settings_page(2);
                            app.preference(w, "radius", 22)?;
                            crate::preferences::color(&app.db, w, "bg", "#102D2B")?;
                            crate::preferences::color(&app.db, w, "accent", "#5CD9BB")?;
                            return Ok(());
                        }
                        10 => {
                            w.set_settings_page(3);
                            app.preference(w, "title-icon", 0)?;
                            app.preference(w, "counts", 0)?;
                            app.preference(w, "extensions", 0)?;
                            app.preference(w, "text-size", 15)?;
                            app.preference(w, "scale", 2)?;
                            return Ok(());
                        }
                        11 => {
                            w.set_settings_page(5);
                            app.preference(w, "mode", 1)?;
                            return Ok(());
                        }
                        12 => {
                            w.set_settings_page(2);
                            return Ok(());
                        }
                        13 => {
                            if w.get_options().mode != 1 || !w.get_custom_palette().dark {
                                return Err("预览配色改变了应用风格".into());
                            }
                            crate::preferences::color(&app.db, w, "ink", "#102D2B")?;
                            if w.get_color_error().is_empty() || w.get_options().mode != 1 {
                                return Err("未拦截无法辨认的文字颜色".into());
                            }
                            app.preference(w, "mode", 3)?;
                            if w.get_palette().surface != w.get_custom_palette().surface {
                                return Err("重新选择自定义配色失败".into());
                            }
                            app.preference(w, "mode", 0)?;
                            w.set_settings_page(1);
                            return Ok(());
                        }
                        14 => {
                            if w.get_palette().dark != crate::system_theme::dark() {
                                return Err("切换回系统风格失败".into());
                            }
                            w.set_modal(0);
                            app.preference(w, "mode", 2)?;
                            return Ok(());
                        }
                        15 => {
                            w.hide().map_err(|e| e.to_string())?;
                            b.ui.invoke_action("add-tab".into(), -1);
                            return Ok(());
                        }
                        16 => {
                            if tool.map(|t| (t.get_page(), t.get_adding_tab())) != Some((1, true)) {
                                return Err("没有新建小窗".into());
                            }
                            r.queue
                                .borrow_mut()
                                .push_back(crate::widgets::Event::Action(b.id, "edit".into(), -1));
                            return Ok(());
                        }
                        17 => {
                            if tool.map(|t| t.get_page()) != Some(2) {
                                return Err("没有编辑小窗".into());
                            }
                            let form = tool.unwrap();
                            Self::check_library(form, &app.data)?;
                            w.set_badge(form.get_badge());
                            app.command(w, "save")?;
                            if crate::group_icon::load(&app.db, b.id, false)?.symbol != "music" {
                                return Err("格子图标未保存".into());
                            }
                            app.preference(w, "title-icon", 1)?;
                            let _ = writeln!(file, "group icon saved and loaded");
                            r.tray_command(w, app, Action::Settings)?;
                            w.set_settings_page(4);
                            app.preference(w, "monitor", 1)?;
                            return Ok(());
                        }
                        18 => {
                            Self::damage_margin(tool.unwrap().window())?;
                            tool.unwrap().set_tab(6);
                            w.set_update_ready(true);
                            w.set_update_status("模拟更新已下载并校验".into());
                            tool.unwrap().window().request_redraw();
                            Self::check_panel(w, r, app, crate::monitor::ID, &mut file)?;
                            let panel = r
                                .boxes
                                .iter()
                                .find(|b| b.id == crate::monitor::ID)
                                .ok_or("组件未显示")?;
                            let u = panel.ui.get_usage();
                            let _ = writeln!(
                                file,
                                "monitor {:?}",
                                u.metrics
                                    .iter()
                                    .map(|v| format!("{} {}", v.label, v.value))
                                    .collect::<Vec<_>>()
                            );
                            if u.metrics.row_count() != 8 || u.temperatures != 2 || u.primary != 4 {
                                return Err("Missing monitor metrics".into());
                            }
                            if !(0..=100).contains(&u.cpu)
                                || !(0..=100).contains(&u.ram)
                                || panel.target.is_some()
                            {
                                return Err("监控数据异常".into());
                            }
                            let img = panel
                                .ui
                                .window()
                                .take_snapshot()
                                .map_err(|e| e.to_string())?;
                            image::save_buffer(
                                app.data.join("monitor.png"),
                                img.as_bytes(),
                                img.width(),
                                img.height(),
                                image::ColorType::Rgba8,
                            )
                            .map_err(|e| e.to_string())?;
                            let _ = writeln!(file, "CPU {} RAM {} {}", u.cpu, u.ram, u.memory);
                            r.queue
                                .borrow_mut()
                                .push_back(crate::widgets::Event::Action(
                                    panel.id,
                                    "hide".into(),
                                    -1,
                                ));
                            return Ok(());
                        }
                        19 => {
                            w.set_update_ready(false);
                            w.set_update_status("".into());
                            if w.get_options().monitor
                                || r.boxes.len() != 1
                                || app.db.get("monitor")?.as_deref() != Some("0")
                            {
                                return Err("隐藏组件失败".into());
                            }
                            let _ = writeln!(file, "standalone forms and monitor hidden verified");
                            b.ui.invoke_action(
                                "tab".into(),
                                b.ui.get_tabs().row_data(1).ok_or("未找到第二个标签")?.id,
                            );
                            return Ok(());
                        }
                        20..=22 => {
                            let pages = b.ui.get_tabs();
                            if r.boxes.len() != 1 || pages.row_count() != 2 || b.target.is_none() {
                                return Err("标签窗口或拖放注册错误".into());
                            }
                            let first = pages.row_data(0).unwrap();
                            let second = pages.row_data(1).unwrap();
                            if phase == 20 {
                                if b.id != second.id as i64
                                    || b.ui.get_group().entries.row_count() != 0
                                {
                                    return Err("未激活新标签".into());
                                }
                                if b.ui.get_counts() {
                                    return Err("关闭数量后标签仍显示徽标".into());
                                }
                                b.ui.invoke_action("tab".into(), first.id);
                                app.preference(w, "counts", 1)?;
                            } else if phase == 21 {
                                if !b.ui.get_counts()
                                    || first.entries.row_count() != 1
                                    || second.entries.row_count() != 0
                                {
                                    return Err("标签数量未同步".into());
                                }
                                if b.id != first.id as i64
                                    || b.ui.get_group().entries.row_count() != 1
                                {
                                    return Err("原标签切换失败".into());
                                }
                                if !b.ui.get_list() {
                                    b.ui.invoke_action("view".into(), -1);
                                }
                            } else {
                                if !b.ui.get_list()
                                    || !b
                                        .ui
                                        .get_icons()
                                        .row_data(0)
                                        .unwrap()
                                        .filename
                                        .ends_with(".txt")
                                {
                                    return Err("文件名列表错误".into());
                                }
                                let img =
                                    b.ui.window().take_snapshot().map_err(|e| e.to_string())?;
                                image::save_buffer(
                                    app.data.join("tabs-list.png"),
                                    img.as_bytes(),
                                    img.width(),
                                    img.height(),
                                    image::ColorType::Rgba8,
                                )
                                .map_err(|e| e.to_string())?;
                                Self::drag_between_tabs(w, r, app, second.id as i64, &mut file)?;
                                r.boxes[0].ui.invoke_action("detach-tab".into(), -1);
                            }
                            return Ok(());
                        }
                        23 => {
                            if r.boxes.len() != 2
                                || r.boxes
                                    .iter()
                                    .any(|b| b.ui.get_tabs().row_count() > 1 || b.target.is_none())
                            {
                                return Err("标签拆分失败".into());
                            }
                            let _ = writeln!(
                                file,
                                "tab creation, switching, file names and detach verified"
                            );
                            let (x, y, _, _) = b.visible_rect();
                            let (a, t, width, height) = r.boxes[1].visible_rect();
                            let origin = (x + 20, y + 20);
                            let hit = (a + width / 2, t + height / 2);
                            let original = b.layout.area;
                            let group = b.id;
                            let send = |phase, point| crate::widgets::Event::Pointer {
                                group,
                                kind: 0,
                                phase,
                                item: -1,
                                point,
                            };
                            r.queue.borrow_mut().extend([
                                send(0, origin),
                                send(1, hit),
                                send(1, origin),
                                send(3, origin),
                            ]);
                            r.tick(w, app)?;
                            if r.boxes[0].layout.area != original
                                || r.boxes[1].ui.get_merge_target()
                            {
                                return Err("取消合并失败".into());
                            }
                            r.queue.borrow_mut().extend([send(0, origin), send(1, hit)]);
                            return Ok(());
                        }
                        24 => {
                            if b.ui.get_merge_progress() != 1. || !r.boxes[1].ui.get_merge_target()
                            {
                                return Err("合并预览未就绪".into());
                            }
                            let img = b.ui.window().take_snapshot().map_err(|e| e.to_string())?;
                            image::save_buffer(
                                app.data.join("merge.png"),
                                img.as_bytes(),
                                img.width(),
                                img.height(),
                                image::ColorType::Rgba8,
                            )
                            .map_err(|e| e.to_string())?;
                            let (a, t, width, height) = r.boxes[1].visible_rect();
                            r.queue
                                .borrow_mut()
                                .push_back(crate::widgets::Event::Pointer {
                                    group: b.id,
                                    kind: 0,
                                    phase: 2,
                                    item: -1,
                                    point: (a + width / 2, t + height / 2),
                                });
                            return Ok(());
                        }
                        25 => {
                            if r.boxes.len() != 1
                                || b.ui.get_tabs().row_count() != 2
                                || b.target.is_none()
                            {
                                return Err("拖动合并失败".into());
                            }
                            let spans = b.ui.get_spans();
                            let left = spans.row_data(0).ok_or("首标签缺失")?;
                            let right = spans.row_data(1).ok_or("末标签缺失")?;
                            let source = right.left + right.size / 2.;
                            let dest = left.left + 5.;
                            let initial = (b.id, b.host, b.layout.area);
                            let moved = b.ui.get_tabs().row_data(1).unwrap().id;
                            for cancel in [true, false] {
                                Self::send_pointer(w, r, app, 0, source, 21.)?;
                                Self::send_pointer(w, r, app, 1, dest, 21.)?;
                                let ui = &r.boxes[0].ui;
                                if ui.get_sort_line() < 0. || ui.get_sorting() != 1 {
                                    return Err("未显示标签插入线".into());
                                }
                                if cancel {
                                    let img =
                                        ui.window().take_snapshot().map_err(|e| e.to_string())?;
                                    image::save_buffer(
                                        app.data.join("tab-sort.png"),
                                        img.as_bytes(),
                                        img.width(),
                                        img.height(),
                                        image::ColorType::Rgba8,
                                    )
                                    .map_err(|e| e.to_string())?;
                                }
                                Self::send_pointer(
                                    w,
                                    r,
                                    app,
                                    2,
                                    dest,
                                    if cancel { 95. } else { 21. },
                                )?;
                                let b = &r.boxes[0];
                                if (b.id, b.host, b.layout.area) != initial
                                    || b.ui
                                        .get_tabs()
                                        .row_data(if cancel { 1 } else { 0 })
                                        .unwrap()
                                        .id
                                        != moved
                                    || b.ui.get_sorting() != -1
                                {
                                    return Err("标签排序或取消失败".into());
                                }
                            }
                            let _ = writeln!(
                                file,
                                "drag existing tab to first, cancel and preserve layout verified"
                            );
                            r.boxes[0].ui.invoke_action("undo-merge".into(), -1);
                            return Ok(());
                        }
                        26 => {
                            if r.boxes.len() != 2
                                || r.boxes.iter().any(|b| {
                                    b.id != b.host || b.target.is_none() || b.ui.get_merge_target()
                                })
                            {
                                return Err("撤销合并失败".into());
                            }
                            let _ = writeln!(file, "merge preview, cancel, drop and undo verified");
                            for (title, note, important, due) in [
                                ("整理项目资料", "归档设计稿和会议记录", false, String::new()),
                                (
                                    "确认周会安排",
                                    "与团队确认会议时间",
                                    true,
                                    app.db.todo_time(-2)?,
                                ),
                                ("检查发布清单", "", false, app.db.todo_time(120)?),
                            ] {
                                app.db.change_todo(
                                    "save",
                                    &crate::TodoItem {
                                        title: title.into(),
                                        note: note.into(),
                                        important,
                                        due: due.into(),
                                        lead: 10,
                                        ..Default::default()
                                    },
                                )?;
                            }
                            return Ok(());
                        }
                        27 => {
                            if app.plugins.reminder_window().is_some() || w.get_options().todo {
                                return Err("关闭待办时不应提醒".into());
                            }
                            app.preference(w, "todo", 1)?;
                            return Ok(());
                        }
                        28 => {
                            Self::check_panel(w, r, app, crate::todo::ID, &mut file)?;
                            let panel = r
                                .boxes
                                .iter()
                                .find(|b| b.id == crate::todo::ID)
                                .ok_or("待办组件未显示")?;
                            let alarm = app.plugins.reminder_window().ok_or("已启用但未提醒")?;
                            if panel.ui.get_todos().row_count() != 3
                                || panel.target.is_some()
                                || alarm.get_event().title != "确认周会安排"
                            {
                                return Err("待办数据异常".into());
                            }
                            for (name, window) in
                                [("todo", panel.ui.window()), ("reminder", alarm.window())]
                            {
                                let img = window.take_snapshot().map_err(|e| e.to_string())?;
                                image::save_buffer(
                                    app.data.join(format!("{name}.png")),
                                    img.as_bytes(),
                                    img.width(),
                                    img.height(),
                                    image::ColorType::Rgba8,
                                )
                                .map_err(|e| e.to_string())?;
                            }
                            alarm.invoke_respond(1);
                            return Ok(());
                        }
                        29 => {
                            if app.plugins.reminder_window().is_some()
                                || app.db.next_todo()?.is_some()
                            {
                                return Err("延后提醒失败".into());
                            }
                            let ui = &r.boxes.iter().find(|b| b.id == crate::todo::ID).unwrap().ui;
                            let position = slint::LogicalPosition::new(90., 146.);
                            let button = slint::platform::PointerEventButton::Left;
                            ui.window().dispatch_event(
                                slint::platform::WindowEvent::PointerPressed { position, button },
                            );
                            ui.window().dispatch_event(
                                slint::platform::WindowEvent::PointerReleased { position, button },
                            );
                            return Ok(());
                        }
                        30 => {
                            let ui = &r.boxes.iter().find(|b| b.id == crate::todo::ID).unwrap().ui;
                            let img = ui.window().take_snapshot().map_err(|e| e.to_string())?;
                            image::save_buffer(
                                app.data.join("todo-edit.png"),
                                img.as_bytes(),
                                img.width(),
                                img.height(),
                                image::ColorType::Rgba8,
                            )
                            .map_err(|e| e.to_string())?;
                            use slint::platform::{PointerEventButton, WindowEvent};
                            let window = ui.window();
                            let click = |x, y| {
                                let position = slint::LogicalPosition::new(x, y);
                                let button = PointerEventButton::Left;
                                window.dispatch_event(WindowEvent::PointerPressed {
                                    position,
                                    button,
                                });
                                window.dispatch_event(WindowEvent::PointerReleased {
                                    position,
                                    button,
                                });
                            };
                            let type_text = |value: &str| {
                                window
                                    .dispatch_event(WindowEvent::KeyPressed { text: value.into() });
                                window.dispatch_event(WindowEvent::KeyReleased {
                                    text: value.into(),
                                });
                            };
                            type_text("核对会议室");
                            click(310., 335.);
                            if app.db.todos(0, "核对会议室")?.len() != 1
                                || app.db.next_todo()?.is_some()
                            {
                                return Err("待办编辑或延后状态异常".into());
                            }
                            click(312., 22.);
                            type_text("测试采购");
                            click(310., 335.);
                            if ui.get_todos().row_count() != 4 {
                                return Err("新增待办失败".into());
                            }
                            click(66., 60.);
                            type_text("采购");
                            if ui.get_todos().row_count() != 1 {
                                return Err("待办搜索失败".into());
                            }
                            click(28., 147.);
                            click(226., 101.);
                            if !ui
                                .get_todos()
                                .row_data(0)
                                .is_some_and(|t| t.done && t.title == "测试采购")
                            {
                                return Err("待办完成筛选失败".into());
                            }
                            click(90., 146.);
                            click(43., 335.);
                            if app.db.todos(0, "采购")?.len() != 1 {
                                return Err("待办未经确认删除".into());
                            }
                            click(310., 335.);
                            if !app.db.todos(0, "采购")?.is_empty() {
                                return Err("待办确认删除失败".into());
                            }
                            let _ = writeln!(
                                file,
                                "todo UI create, search, edit, complete, filter and confirmed delete verified"
                            );
                            ui.invoke_action("hide".into(), -1);
                            return Ok(());
                        }
                        31 => {
                            if app.plugins.reminder_window().is_some()
                                || w.get_options().todo
                                || r.boxes.len() != 2
                                || app.db.todos(0, "")?.len() != 3
                            {
                                return Err("待办隐藏或持久化失败".into());
                            }
                            let _ = writeln!(
                                file,
                                "todo disabled, enabled, reminder, snooze and hide verified"
                            );
                            Runtime::manage(w)?;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
                if let Some(path) = &self.fixture {
                    let entry = app.cat.entries.first().ok_or("找不到测试项目")?;
                    if app.db.origin(&entry.path)?.as_ref() != Some(path) {
                        return Err("测试来源已经改变".into());
                    }
                    app.move_selection(w, &[entry.path.clone()], None)?;
                    if std::fs::read(path).ok().as_deref() != Some(b"check")
                        || !app.cat.entries.is_empty()
                    {
                        return Err("还原失败".into());
                    }
                    let _ = writeln!(file, "original restored, collection empty");
                }
                let _ = writeln!(file, "finished");
                r.tray_command(w, app, Action::Quit)?;
            }
        }
        Ok(())
    }
}

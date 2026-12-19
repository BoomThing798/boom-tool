//! 普通窗口需要完整的不透明客户区，只有桌面格子需要透明合成。
use crate::AppWindow;
use i_slint_core::{lengths::LogicalRect, window::WindowInner};
use slint::{
    ComponentHandle,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::cell::Cell;

thread_local! {
    static DESKTOP: Cell<bool> = const {Cell::new(false)};
}

pub fn desktop<T>(create: impl FnOnce() -> T) -> T {
    let previous = DESKTOP.replace(true);
    let result = create();
    DESKTOP.set(previous);
    result
}

pub fn create() -> Result<AppWindow, String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(|attrs| {
            let desktop = DESKTOP.get();
            let attrs = attrs.with_transparent(desktop);
            #[cfg(windows)]
            if desktop {
                use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
                // An owned popup has no taskbar entry even before winit calls DeleteTab.
                let attrs = attrs.with_active(false).with_skip_taskbar(true);
                return match crate::tray::widget_owner() {
                    Some(hwnd) => attrs.with_owner_window(hwnd),
                    None => attrs,
                };
            }
            attrs
        })
        .select()
        .map_err(|e| e.to_string())?;
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    watch(ui.window());
    Ok(ui)
}

pub fn watch(window: &slint::Window) {
    window.on_winit_window_event(|window, event| {
        match event {
            // Windows 可在表面失效时发出重绘请求，Slint 此时可能只记录了控件的局部变化。
            // 在当前帧提交前扩大脏区，不再请求下一帧，避免空闲窗口持续绘制。
            WindowEvent::RedrawRequested => mark_full(window),
            WindowEvent::Focused(_)
            | WindowEvent::Occluded(false)
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => redraw(window),
            _ => {}
        }
        EventResult::Propagate
    });
}

pub fn redraw(window: &slint::Window) {
    mark_full(window);
    window.request_redraw();
}

fn mark_full(window: &slint::Window) {
    let size = window.size().to_logical(window.scale_factor());
    if size.width > 0. && size.height > 0. {
        let area = LogicalRect::from_size((size.width.ceil(), size.height.ceil()).into());
        WindowInner::from_pub(window)
            .window_adapter()
            .renderer()
            .mark_dirty_region(area.into());
    }
}

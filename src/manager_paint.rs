//! 管理窗口不需要桌面格子的透明合成。Windows 恢复窗口时未必保留旧的客户区像素。
use crate::AppWindow;
use i_slint_core::{lengths::LogicalRect, window::WindowInner};
use slint::{
    ComponentHandle,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::{cell::Cell, rc::Rc};

pub fn create() -> Result<AppWindow, String> {
    // 仅在创建管理器的 WindowAdapter 时关闭透明，其余窗口保留各自的样式。
    let creating = Rc::new(Cell::new(true));
    let manager = creating.clone();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(move |attrs| {
            if manager.get() {
                attrs.with_transparent(false)
            } else {
                attrs
            }
        })
        .select()
        .map_err(|e| e.to_string())?;
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    creating.set(false);
    ui.window().on_winit_window_event(|window, event| {
        match event {
            WindowEvent::Focused(true)
            | WindowEvent::Occluded(false)
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => redraw(window),
            _ => {}
        }
        EventResult::Propagate
    });
    Ok(ui)
}

// request_redraw 单独使用仍会复用旧帧，只提交有变化的局部区域。
// 显式标记整个逻辑客户区，日常悬停、搜索等仍走局部刷新。
pub fn redraw(window: &slint::Window) {
    let size = window.size().to_logical(window.scale_factor());
    if size.width > 0. && size.height > 0. {
        let area = LogicalRect::from_size((size.width.ceil(), size.height.ceil()).into());
        WindowInner::from_pub(window)
            .window_adapter()
            .renderer()
            .mark_dirty_region(area.into());
    }
    window.request_redraw();
}

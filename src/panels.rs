//! 组件的默认大小和缩放限制。位置、锁定状态和尺寸与格子共用布局存储。
use crate::{
    layout::{self, Rect},
    monitor, todo,
};

pub fn minimum(id: i64) -> (i32, i32) {
    match id {
        monitor::ID => (270, 128),
        todo::ID => (346, 350),
        -3 => (335, 245),
        n if n < 0 => (245, 160),
        _ => (210, 140),
    }
}
pub fn size(id: i64, rect: Rect, scale: f32, areas: &[Rect], fresh: bool) -> Rect {
    let (x, y, w, h) = rect;
    let (min_w, min_h) = minimum(id);
    let px = |n: i32| (n as f32 * scale).round() as i32;
    let (width, height) = match id {
        monitor::ID if fresh => (px(300), px(138)),
        todo::ID if fresh => (px(375), px(365)),
        -3 if fresh => (px(375), px(360)),
        n if n < 0 && fresh => (px(300), px(180)),
        _ => (w.max(px(min_w)), h.max(px(min_h))),
    };
    layout::fit((x + w - width, y, width, height), areas)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_widgets_keep_custom_size_and_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::storage::Storage::open(tmp.path()).unwrap();
        let screen = (0, 0, 1920, 1080);
        for id in [monitor::ID, todo::ID] {
            let mut layout = layout::default_layout(0, screen, 1.);
            layout.area = size(id, layout.area, 1., &[screen], true);
            let right = layout.area.0 + layout.area.2;
            layout.area = layout::resize(layout.area, minimum(id), 9, (-70, 60), 1., &[screen]);
            assert_eq!(layout.area.0 + layout.area.2, right);
            layout.locked = true;
            layout::save(&db, id, &[screen], layout).unwrap();
            let restored =
                layout::load(&db, id, &[screen], layout::default_layout(1, screen, 1.)).unwrap();
            assert!(restored.locked);
            assert_eq!(size(id, restored.area, 1., &[screen], false), layout.area);
        }
    }
}

//! Visible regions are transient. Never persist the collapsed strip or intermediate frames.
use super::*;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct Motion {
    pub(super) fold: Cell<Option<(Instant, bool)>>,
    pub(super) outside: Cell<Option<Instant>>,
}
fn edge((x, y, w, h): Rect, (a, b, width, height): Rect, margin: i32) -> i32 {
    let distances = [
        (x - a).abs(),
        (x + w - a - width).abs(),
        (y - b).abs(),
        (y + h - b - height).abs(),
    ];
    distances
        .into_iter()
        .enumerate()
        .min_by_key(|(_, d)| *d)
        .filter(|(_, d)| *d <= margin)
        .map_or(0, |(i, _)| i as i32 + 1)
}
fn strip(edge: i32, w: i32, h: i32, t: i32) -> Rect {
    match edge {
        1 => (0, 0, t, h),
        2 => (w - t, 0, t, h),
        3 => (0, 0, w, t),
        _ => (0, h - t, w, t),
    }
}
fn contains((x, y, w, h): Rect, (a, b): Point) -> bool {
    (x..x + w).contains(&a) && (y..y + h).contains(&b)
}
impl Widget {
    pub fn animating(&self) -> bool {
        self.motion.fold.get().is_some()
    }

    pub fn transition(&self) -> Outcome {
        if self.id <= 0 || self.ui.get_folded() == self.layout.folded || self.animating() {
            return self.apply();
        }
        let (x, y, w, h) = self.layout.area;
        self.ui.set_folded(false);
        self.layer.set_rect(x, y, w, h, self.ui.get_radius())?;
        self.motion
            .fold
            .set(Some((Instant::now(), self.layout.folded)));
        self.fold_frame()
    }

    fn fold_frame(&self) -> Outcome {
        let Some((start, closing)) = self.motion.fold.get() else {
            return Ok(());
        };
        let t = start.elapsed().as_secs_f32() / 0.16;
        if t >= 1.0 {
            return self.apply();
        }
        let (_, _, w, h) = self.layout.area;
        let header = (44. * self.ui.window().scale_factor()).round() as i32;
        let amount = if closing {
            (1. - t).powi(3)
        } else {
            1. - (1. - t).powi(3)
        };
        let shown = header + ((h - header) as f32 * amount).round() as i32;
        self.layer.reveal_region((0, 0, w, shown))?;
        crate::window_paint::redraw(self.ui.window());
        Ok(())
    }

    pub(crate) fn check_edge(&self) -> Outcome {
        let rect = self.visible_rect();
        let area = (rect.0, rect.1 - 100, rect.2 + 200, rect.3 + 200);
        self.motion
            .outside
            .set(Some(Instant::now() - Duration::from_secs(1)));
        self.motion_tick(&[area], Some((rect.0 - 50, rect.1)), false)?;
        if self.ui.get_edge() != 1 {
            return Err("Edge did not hide".into());
        }
        self.motion_tick(&[area], Some((rect.0 + 1, rect.1 + 20)), false)?;
        if self.ui.get_edge() != 0 || self.layer.rect() != rect {
            return Err("Edge reveal changed layout".into());
        }
        Ok(())
    }

    pub fn motion_tick(&self, areas: &[Rect], cursor: Option<Point>, busy: bool) -> Outcome {
        if self.id <= 0 {
            return Ok(());
        }
        if !self.ui.get_settled() {
            self.ui.set_settled(true);
        }
        if self.animating() {
            return self.fold_frame();
        }
        let hidden = self.ui.get_edge();
        if cursor.is_none() && hidden == 0 {
            self.motion.outside.set(None);
            return Ok(());
        }
        let rect @ (x, y, w, h) = self.visible_rect();
        let scale = self.ui.window().scale_factor();
        let side = layout::work_area(rect, areas)
            .map_or(0, |a| edge(rect, a, (8. * scale).round() as i32));
        if hidden != 0 {
            let region = strip(hidden, w, h, (6. * scale).ceil() as i32);
            if side != hidden || cursor.is_none_or(|(px, py)| contains(region, (px - x, py - y))) {
                self.apply()?;
                crate::scheduler::wake();
            }
            return Ok(());
        }
        if side == 0
            || self.layout.folded
            || busy
            || self.ui.get_editing_id() >= 0
            || cursor.is_some_and(|pos| contains(rect, pos))
        {
            self.motion.outside.set(None);
        } else if let Some(since) = self.motion.outside.get() {
            if since.elapsed() >= Duration::from_millis(700) {
                self.layer
                    .reveal_region(strip(side, w, h, (6. * scale).ceil() as i32))?;
                self.ui.set_edge(side);
                self.motion.outside.set(None);
            }
        } else {
            self.motion.outside.set(Some(Instant::now()));
        }
        Ok(())
    }
}

#[test]
fn strip_is_on_the_edge_even_on_negative_screens() {
    let screen = (-1920, 0, 1920, 1080);
    for (r, side) in [
        ((-1920, 300, 400, 300), 1),
        ((-400, 300, 400, 300), 2),
        ((-1200, 1, 400, 300), 3),
        ((-1200, 780, 400, 300), 4),
        ((-1200, 200, 400, 300), 0),
    ] {
        assert_eq!(edge(r, screen, 8), side);
    }
    assert!(contains(strip(2, 400, 300, 6), (399, 20)));
    assert!(!contains(strip(2, 400, 300, 6), (393, 20)));
}

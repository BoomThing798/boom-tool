//! 每个格子单独拥有一个 Slint 组件和原生 HWND。UI 回调排队，避免在回调里销毁当前窗口。
use crate::{
    AppWindow, BoxWindow, Partition, collection,
    desktop_layer::{self as native, Layer},
    drop_target::DropTarget,
    layout::{self, Layout, Rect},
    storage::Storage,
    workspace::Outcome,
};
use slint::{CloseRequestResponse, ComponentHandle, Model};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

mod motion;
pub type Queue = Rc<RefCell<VecDeque<Event>>>;
pub type Point = (i32, i32);
pub enum Event {
    Action(i64, String, i32),
    Marquee(i64, Vec<usize>),
    Pointer {
        group: i64,
        kind: i32,
        phase: i32,
        item: i32,
        point: Point,
    },
}

fn motion(event: &Event) -> Option<(i64, i32, i32)> {
    match event {
        Event::Pointer {
            group,
            kind: kind @ (0 | 1),
            phase: 1,
            item,
            ..
        } => Some((*group, *kind, *item)),
        _ => None,
    }
}

fn enqueue(queue: &Queue, event: Event) {
    crate::scheduler::wake();
    let mut events = queue.borrow_mut();
    // Move and resize use absolute coordinates. Icon and tab drags need intermediate hits.
    if let Some(key) = motion(&event)
        && events.back().and_then(motion) == Some(key)
    {
        events.pop_back();
    }
    events.push_back(event);
}

#[test]
fn only_consecutive_motion_on_the_same_edge_is_coalesced() {
    let q = Queue::default();
    for (kind, phase, item, x) in [
        (1, 0, 0, 0),
        (1, 1, 0, 1),
        (1, 1, 0, 2),
        (1, 1, 1, 3),
        (1, 2, 1, 4),
        (2, 1, 0, 5),
        (2, 1, 0, 6),
    ] {
        enqueue(
            &q,
            Event::Pointer {
                group: 1,
                kind,
                phase,
                item,
                point: (x, 0),
            },
        );
    }
    let points = q
        .borrow()
        .iter()
        .filter_map(|e| match e {
            Event::Pointer { point, .. } => Some(point.0),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(points, [0, 2, 3, 4, 5, 6]);
}

pub struct Widget {
    pub id: i64,
    pub host: i64,
    // 析构顺序须先撤销 OLE 注册，再释放父子窗口关系，最后释放 Slint 窗口。
    pub target: Option<DropTarget>,
    pub layer: Layer,
    pub ui: BoxWindow,
    pub layout: Layout,
    motion: motion::Motion,
    toast_until: Instant,
    global_opacity: i32,
}

impl Widget {
    pub fn prepare(g: &Partition, manager: &AppWindow) -> Result<BoxWindow, String> {
        native::with_desktop_dpi(|| -> Result<_, slint::PlatformError> {
            let ui = crate::window_paint::desktop(BoxWindow::new)?;
            crate::window_paint::watch(ui.window());
            ui.on_arrange(crate::tabs::arrange);
            // Keep the off-screen HWND cheap until we know its final bounds.
            ui.set_group(Partition {
                id: g.id,
                title: g.title.clone(),
                ..Default::default()
            });
            ui.set_radius(manager.get_radius());
            ui.set_palette(manager.get_palette());
            ui.window()
                .set_position(slint::PhysicalPosition::new(-30000, -30000));
            ui.show()?;
            Ok(ui)
        })
        .map_err(|e| e.to_string())
    }
    pub fn create(
        ui: BoxWindow,
        g: Partition,
        host: i64,
        manager: &AppWindow,
        queue: &Queue,
        jobs: Rc<crate::drop_jobs::Jobs>,
        db: &Rc<Storage>,
        areas: &[Rect],
        others: &[Rect],
    ) -> Result<Self, String> {
        let id = g.id as i64;
        let topmost = db.get(&format!("grid.{host}.topmost"))?.as_deref() == Some("1");
        let layer = Layer::attach(ui.window(), topmost).inspect_err(|_| {
            let _ = ui.hide();
        })?;
        let scale = ui.window().scale_factor();
        let candidate = |i| {
            let mut l = layout::default_layout(i, areas[0], scale);
            if id < 0 {
                l.area = crate::panels::size(id, l.area, scale, areas, true);
            }
            l
        };
        let fallback = (0..others.len() + 1)
            .map(candidate)
            .find(|l| {
                !others.iter().any(|&(x, y, w, h)| {
                    let (a, b, c, d) = l.area;
                    (a + c).min(x + w) > x.max(a) && (b + d).min(y + h) > y.max(b)
                })
            })
            .unwrap_or_else(|| candidate(others.len()));
        let mut layout = layout::load(db, host, areas, fallback)?;
        if id < 0 {
            layout.area = crate::panels::size(id, layout.area, scale, areas, false);
        }
        if id == crate::todo::ID {
            crate::todo::bind(&ui, db)?;
        }
        if id == crate::monitor::ID {
            ui.set_usage(manager.get_usage());
        }
        let mut result = Self {
            id,
            layer,
            ui,
            layout,
            host,
            target: None,
            motion: Default::default(),
            toast_until: Instant::now(),
            global_opacity: manager.get_options().opacity,
        };
        result.bind(&g, queue, jobs, db)?;
        result.update(manager, g)?;
        result.apply()?;
        result.save(db, areas)?;
        Ok(result)
    }

    pub fn bind(
        &mut self,
        g: &Partition,
        queue: &Queue,
        jobs: Rc<crate::drop_jobs::Jobs>,
        db: &Rc<Storage>,
    ) -> Outcome {
        let id = g.id as i64;
        self.layout.list = layout::list_view(db, id)?;
        self.ui.set_list(self.layout.list);
        self.ui.invoke_reset_scroll();
        self.ui.set_toast("".into());
        self.id = id;
        self.target.take();
        let (target, error) = if g.mapped {
            (None, None)
        } else {
            let store = Rc::clone(db);
            match DropTarget::attach(self.layer.hwnd(), id, jobs, move |paths| {
                collection::move_items(&store, &paths, Some(id))
            }) {
                Ok(t) => (Some(t), None),
                Err(e) => (None, Some(e)),
            }
        };
        self.target = target;
        if let Some(e) = error {
            self.toast(format!("拖放不可用，{e}"));
        }
        let q = queue.clone();
        let weak = self.ui.as_weak();
        self.ui
            .on_marquee(move |columns, left, right, top, bottom| {
                let Some(ui) = weak.upgrade() else { return };
                if columns < 1 || ui.get_mapped() {
                    return;
                }
                let ids = ui
                    .get_group()
                    .entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, key)| {
                        let index = i as i32;
                        ((left..=right).contains(&(index % columns))
                            && (top..=bottom).contains(&(index / columns)))
                        .then_some(key as usize)
                    })
                    .collect();
                enqueue(&q, Event::Marquee(id, ids));
            });
        let q = queue.clone();
        self.ui.on_action(move |cmd, item| {
            enqueue(&q, Event::Action(id, cmd.to_string(), item));
        });
        let q = queue.clone();
        let weak = self.ui.as_weak();
        let preview = RefCell::new(None);
        self.ui.on_gesture(move |kind, phase, item| {
            let point = native::cursor();
            if kind == 2
                && let Some(ui) = weak.upgrade()
            {
                let mut image = preview.borrow_mut();
                if phase == 1 && !ui.get_mapped() {
                    if image.is_none()
                        && let Some(entry) = ui.get_icons().row_data(item as usize)
                    {
                        *image = crate::drag_preview::Preview::new(
                            &entry.icon,
                            ui.window().scale_factor(),
                        );
                        ui.set_native_preview(image.is_some());
                    }
                    if let Some(overlay) = image.as_ref() {
                        overlay.follow(point);
                    }
                } else {
                    image.take();
                    ui.set_native_preview(false);
                }
            }
            enqueue(
                &q,
                Event::Pointer {
                    group: id,
                    kind,
                    phase,
                    item,
                    point,
                },
            );
        });
        let q = queue.clone();
        self.ui.window().on_close_requested(move || {
            enqueue(&q, Event::Action(id, "hide".into(), -1));
            CloseRequestResponse::KeepWindowShown
        });
        Ok(())
    }

    pub fn set_tabs(&self, pages: Vec<Partition>) {
        if pages.len() != self.ui.get_tabs().row_count() {
            self.ui.set_settled(false);
        }
        let widths: Vec<_> = pages
            .iter()
            .map(|tab| {
                self.ui.set_sample(tab.title.clone());
                self.ui.set_sample_count(tab.entries.row_count() as i32);
                self.ui.get_measured()
            })
            .collect();
        self.ui.set_strip_width(
            widths.iter().sum::<f32>() + 3. * widths.len().saturating_sub(1) as f32,
        );
        self.ui
            .set_tab_widths(slint::ModelRc::new(slint::VecModel::from(widths)));
        self.ui.set_active_tab(
            pages
                .iter()
                .position(|g| g.id as i64 == self.id)
                .unwrap_or(0) as i32,
        );
        self.ui
            .set_tabs(slint::ModelRc::new(slint::VecModel::from(pages)));
    }
    pub fn update(&mut self, manager: &AppWindow, g: Partition) -> Outcome {
        let p = manager.get_options();
        let geometry_changed =
            self.ui.get_radius() != manager.get_radius() || self.global_opacity != p.opacity;
        if self.global_opacity != p.opacity {
            self.layout.opacity = p.opacity;
            self.global_opacity = p.opacity;
        }
        self.ui.set_palette(
            self.layout
                .theme
                .map(crate::preferences::standard)
                .unwrap_or_else(|| manager.get_palette()),
        );
        self.ui.set_radius(manager.get_radius());
        self.ui.set_title_icon(p.title_icon);
        self.ui.set_counts(p.counts);
        self.ui.set_todo_default(p.todo_default);
        if self.id == crate::todo::ID {
            self.ui.set_reminder_minutes(manager.get_reminder_minutes());
        }
        self.ui.set_text_size(p.text_size);
        self.ui.set_restore_on_exit(p.restore_on_exit);
        self.ui.set_hover_expand(p.hover_expand);
        self.ui.set_mapped(g.mapped);
        self.ui.set_group(g);
        self.ui.set_icons(manager.get_icons());
        self.ui.set_scale(manager.get_scale());
        if geometry_changed {
            self.apply()?;
        }
        Ok(())
    }

    pub fn visible_rect(&self) -> Rect {
        let (x, y, w, h) = self.layout.area;
        let height = if self.layout.folded {
            (44. * self.ui.window().scale_factor()).round() as i32
        } else {
            h
        };
        (x, y, w, height)
    }

    pub fn apply(&self) -> Outcome {
        self.motion.fold.set(None);
        self.motion.outside.set(None);
        self.ui.set_edge(0);
        let (x, y, width, height) = self.visible_rect();
        self.ui.set_folded(self.layout.folded);
        self.ui.set_locked(self.layout.locked);
        self.ui.set_list(self.layout.list);
        self.layer.set_opacity(self.layout.opacity);
        self.layer
            .set_rect(x, y, width, height, self.ui.get_radius())?;
        crate::window_paint::redraw(self.ui.window());
        Ok(())
    }

    pub fn save(&self, db: &Storage, areas: &[Rect]) -> Outcome {
        let mut layout = self.layout;
        if self.id != self.host {
            layout.list = layout::saved_list(db, self.host)?;
        }
        layout::save(db, self.host, areas, layout)
    }

    pub fn stop_sort(&self) {
        self.ui.set_sorting(-1);
        self.ui.set_sort_page(-1);
        self.ui.set_sort_line(-1.);
    }

    // 使用实测标签宽度，鼠标越过相邻标签的中点后，插入线切换到另一侧。
    pub fn sort_target(&self, source: usize, x: f32, scroll: bool) -> Option<(i64, bool)> {
        let ui = &self.ui;
        ui.set_sort_x(x);
        let spans = ui.get_spans();
        let mut visible = spans.iter().enumerate().filter(|(_, s)| s.size > 0.);
        let (first, _) = visible.next()?;
        let last = visible.last().map_or(first, |(i, _)| i);
        if scroll {
            let next = if x <= 18. && first > 0 {
                Some(first - 1)
            } else if x >= ui.get_strip_end() - 14. && last + 1 < spans.row_count() {
                Some(last + 1)
            } else {
                None
            };
            if let Some(next) = next {
                ui.set_sort_page(next as i32);
            }
        }
        let spans = ui.get_spans();
        for (i, s) in spans.iter().enumerate().filter(|(_, s)| s.size > 0.) {
            let after = if i > source {
                x >= s.left + s.size / 2. - 1.
            } else {
                x > s.left + s.size / 2. + 1.
            };
            if after && spans.row_data(i + 1).is_some_and(|n| n.size > 0.) {
                continue;
            }
            let slot = i + usize::from(after);
            if slot == source || slot == source + 1 {
                ui.set_sort_line(-1.);
                return None;
            }
            ui.set_sort_line(if after {
                s.left + s.size + 1.5
            } else {
                s.left - 1.5
            });
            return Some((ui.get_tabs().row_data(i)?.id as i64, after));
        }
        None
    }

    pub fn toast(&mut self, msg: impl Into<slint::SharedString>) {
        self.toast_until = Instant::now() + Duration::from_secs(3);
        self.ui.set_toast(msg.into());
    }

    pub fn tick(&self, active: bool) {
        let highlight = active || self.target.as_ref().is_some_and(DropTarget::hovering);
        if self.ui.get_highlight() != highlight {
            self.ui.set_highlight(highlight);
        }
        if !self.ui.get_toast().is_empty() && Instant::now() > self.toast_until {
            self.ui.set_toast("".into());
        }
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        self.target.take();
        let _ = self.ui.hide();
    }
}

#[derive(Clone, Copy)]
pub struct Gesture {
    pub kind: i32,
    pub origin: Point,
    pub initial: Rect,
    pub group: i64,
}

pub fn over(widgets: &[Widget], (x, y): Point, origin: i64) -> Option<i64> {
    widgets
        .iter()
        .rev()
        .filter(|b| b.id != origin && b.ui.get_edge() == 0 && !b.ui.get_mapped())
        .find_map(|b| {
            let (a, bottom, w, h) = b.layer.rect();
            (x >= a && x < a + w && y >= bottom && y < bottom + h).then_some(b.id)
        })
}

//! 托盘和桌面窗口的生命周期。管理器仅在需要时打开。
use crate::{
    AppWindow, collection, desktop_layer as native,
    layout::{self, Rect},
    shell, sources,
    tray::{Action, Tray},
    widgets::{self, Event, Gesture, Queue, Widget},
    workspace::{Outcome, Workspace},
};
use slint::{ComponentHandle, Model};
use std::time::{Duration, Instant};

mod commands;
pub mod driver;
mod events;
mod gestures;
mod guides;
mod transfers;
mod windows;

pub struct Runtime {
    pub jobs: std::rc::Rc<crate::drop_jobs::Jobs>,
    quitting: bool,
    pub boxes: Vec<Widget>,
    pending: std::collections::HashMap<i64, windows::PendingWindow>,
    pub tray: Tray,
    pub queue: Queue,
    deferred: Option<Action>,
    areas: Vec<Rect>,
    gesture: Option<Gesture>,
    guides: guides::Guides,
    merging: Option<(i64, Instant)>,
    next_tab_scroll: Instant,
    target: Option<i64>,
    sync_state: windows::SyncState,
    next_check: Instant,
}

impl Runtime {
    pub fn new(tray: Tray, root: std::path::PathBuf) -> Result<Self, String> {
        let areas = native::work_areas();
        if areas.is_empty() {
            return Err("找不到可用显示器".into());
        }
        Ok(Self {
            jobs: std::rc::Rc::new(crate::drop_jobs::Jobs::new(root)?),
            quitting: false,
            boxes: vec![],
            pending: Default::default(),
            tray,
            queue: Queue::default(),
            deferred: None,
            areas,
            gesture: None,
            guides: Default::default(),
            merging: None,
            next_tab_scroll: Instant::now(),
            target: None,
            sync_state: Default::default(),
            next_check: Instant::now() + Duration::from_secs(2),
        })
    }

    pub fn active(&self) -> bool {
        self.gesture.is_some()
            || self.jobs.busy()
            || !self.queue.borrow().is_empty()
            || self.boxes.iter().any(Widget::animating)
            || self.deferred.is_some()
            || self.hovering()
            || !self.pending.is_empty()
    }
    fn hovering(&self) -> bool {
        self.boxes
            .iter()
            .any(|b| b.target.as_ref().is_some_and(|t| t.hovering()))
    }
    pub fn tick(&mut self, w: &AppWindow, app: &mut Workspace) -> Outcome {
        self.dispatch(w, app)?;
        if self.quitting {
            // Keep the tray instance alive during restore but stop all scans and window creation.
            if self.jobs.busy() {
                return self.transfers(w, app);
            }
            self.boxes.clear();
            self.pending.clear();
            let _ = w.hide();
            return slint::quit_event_loop().map_err(|e| e.to_string());
        }
        if self.gesture.is_none() && !self.hovering() && !self.jobs.busy() {
            app.tick(w)?;
        }
        self.transfers(w, app)?;
        let windows = self.sync(w, app);
        let services = app.plugins.tick(w, &app.db, &self.boxes);
        windows.and(services)
    }
}

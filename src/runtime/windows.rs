use super::*;

type Revision = (i32, bool, i32);
#[derive(Default)]
pub(super) struct SyncState {
    applied: Option<Revision>,
    failed: Option<(Revision, Instant)>,
}

impl SyncState {
    fn due(&self, revision: Revision, now: Instant) -> bool {
        !self
            .failed
            .is_some_and(|(key, retry)| key == revision && now < retry)
    }

    fn finish(&mut self, revision: Revision, now: Instant, result: Outcome) -> Outcome {
        if result.is_ok() {
            self.applied = Some(revision);
            self.failed = None;
            return Ok(());
        }
        self.applied = None;
        let repeated = self.failed.is_some_and(|(key, _)| key == revision);
        self.failed = Some((revision, now + Duration::from_secs(1)));
        if repeated { Ok(()) } else { result }
    }
}

#[test]
fn failed_sync_retries_without_marking_the_revision_complete() {
    let mut state = SyncState::default();
    let key = (3, true, 1);
    let now = Instant::now();
    state.finish(key, now, Ok(())).unwrap();
    assert!(state.finish(key, now, Err("window".into())).is_err());
    assert_eq!(state.applied, None);
    assert!(!state.due(key, now));
    assert!(state.due((3, false, 1), now));
    assert!(state.due(key, now + Duration::from_secs(1)));
    state.finish(key, now, Ok(())).unwrap();
    assert_eq!(state.applied, Some(key));
    assert!(state.failed.is_none());
}

pub(super) struct PendingWindow {
    ui: crate::BoxWindow,
    since: Instant,
}
impl PendingWindow {
    fn prepare(group: &crate::Partition, w: &AppWindow) -> Result<Self, String> {
        Ok(Self {
            ui: Widget::prepare(group, w)?,
            since: Instant::now(),
        })
    }
}
impl Runtime {
    pub fn sync(&mut self, w: &AppWindow, app: &Workspace) -> Outcome {
        let state = (w.get_revision(), w.get_boxes_visible(), w.get_scale());
        let mut changed = false;
        if Instant::now() >= self.next_check {
            self.next_check = Instant::now() + Duration::from_secs(2);
            let areas = native::work_areas();
            if !areas.is_empty() && areas != self.areas {
                self.areas = areas;
                self.boxes.clear();
                for (_, pending) in self.pending.drain() {
                    let _ = pending.ui.hide();
                }
                changed = true;
            }
            let n = self.boxes.len();
            self.boxes.retain(|b| b.layer.valid());
            changed |= n != self.boxes.len();
        }
        if changed {
            self.sync_state = SyncState::default();
        }
        if !self.sync_state.due(state, Instant::now()) {
            return Ok(());
        }
        // A pending HWND alone does not require rebuilding all tabs or re-reading SQLite.
        if self.sync_state.applied == Some(state)
            && !self.pending.values().any(|p| {
                p.since.elapsed() >= Duration::from_secs(3)
                    || native::window_bounds(p.ui.window()).is_some()
            })
        {
            return Ok(());
        }
        let result = self.reconcile(w, app, state);
        self.sync_state.finish(state, Instant::now(), result)
    }

    fn reconcile(&mut self, w: &AppWindow, app: &Workspace, state: Revision) -> Outcome {
        let tabs = crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
        let visible = |id: i64| {
            if id < 0 {
                app.plugins.enabled(id)
            } else {
                state.1 && tabs.active(id, &app.cat.pinned)
            }
        };
        self.pending.retain(|id, pending| {
            if visible(*id) {
                return true;
            }
            let _ = pending.ui.hide();
            false
        });
        self.boxes.retain(|b| {
            (tabs.host(b.host) == b.host && visible(b.host))
                || (state.1
                    && tabs.stack(b.host).is_some_and(|s| {
                        s.ids[0] == b.host && s.ids.iter().any(|id| app.cat.pinned.contains(id))
                    }))
        });
        let previous_count = self.boxes.len();
        for group in w
            .get_groups()
            .iter()
            .filter(|g| visible(g.id as i64))
            .chain(app.plugins.panels())
        {
            let id = group.id as i64;
            let host = tabs.host(id);
            if let Some(b) = self.boxes.iter_mut().find(|b| b.host == host) {
                if b.id != id {
                    b.bind(&group, &self.queue, self.jobs.clone(), &app.db)?;
                }
                b.update(w, group)?;
            } else if let Some(pending) = self.pending.remove(&id) {
                // 多次 sync 可能发生在同一轮消息循环，不能用刷新次数判断 HWND 就绪。
                if native::window_bounds(pending.ui.window()).is_none() {
                    if pending.since.elapsed() < Duration::from_secs(3) {
                        self.pending.insert(id, pending);
                    } else {
                        let _ = pending.ui.hide();
                        self.pending.insert(id, PendingWindow::prepare(&group, w)?);
                    }
                    continue;
                }
                let ui = pending.ui;
                let areas = self
                    .boxes
                    .iter()
                    .map(Widget::visible_rect)
                    .collect::<Vec<_>>();
                self.boxes.push(Widget::create(
                    ui,
                    group,
                    host,
                    w,
                    &self.queue,
                    self.jobs.clone(),
                    &app.db,
                    &self.areas,
                    &areas,
                )?);
            } else {
                // Winit 在事件循环中异步创建 HWND。
                self.pending.insert(id, PendingWindow::prepare(&group, w)?);
            }
        }
        for b in &self.boxes {
            b.ui.set_backdrop(app.backdrop.image.clone());
            let pages: Vec<_> = tabs
                .stack(b.id)
                .into_iter()
                .flat_map(|s| s.order.iter())
                .filter_map(|id| {
                    w.get_groups()
                        .iter()
                        .find(|g| g.pinned && g.id as i64 == *id)
                })
                .collect();
            b.set_tabs(pages);
        }
        if previous_count != self.boxes.len() && w.get_options().snap {
            self.space_boxes(app, None)?;
        }
        Ok(())
    }

    pub(super) fn space_boxes(&mut self, app: &Workspace, fixed: Option<i64>) -> Outcome {
        let mut rects = self
            .boxes
            .iter()
            .map(Widget::visible_rect)
            .collect::<Vec<_>>();
        let locked = self
            .boxes
            .iter()
            .map(|b| b.layout.locked || Some(b.id) == fixed)
            .collect::<Vec<_>>();
        let Some(first) = self.boxes.first() else {
            return Ok(());
        };
        layout::separate(
            &mut rects,
            &locked,
            &self.areas,
            layout::spacing(first.ui.window().scale_factor()),
        );
        for (b, (x, y, _, _)) in self.boxes.iter_mut().zip(rects) {
            if (x, y) != (b.layout.area.0, b.layout.area.1) {
                b.layout.area.0 = x;
                b.layout.area.1 = y;
                b.apply()?;
                b.save(&app.db, &self.areas)?;
            }
        }
        Ok(())
    }
}

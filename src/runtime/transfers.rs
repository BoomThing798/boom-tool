use super::*;
impl Runtime {
    fn received(
        &mut self,
        w: &AppWindow,
        app: &mut Workspace,
        group: i64,
        result: Result<usize, String>,
    ) -> Outcome {
        let msg = app.finish_move(w, result, false)?;
        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == group) {
            b.toast(msg);
        }
        Ok(())
    }

    pub(super) fn transfers(&mut self, w: &AppWindow, app: &mut Workspace) -> Outcome {
        let mut drops = vec![];
        // 捕获期间不替换图标模型，避免正在拖动的单元格被销毁或下标改变。
        if self.gesture.is_none() {
            let mut updates = Vec::new();
            while let Some((id, result)) = self.jobs.next(false) {
                match result {
                    Ok(changes) => updates.push((id, changes)),
                    Err(err) => drops.push((id, Err(err))),
                }
            }
            if !updates.is_empty() && drops.is_empty() {
                app.apply_drops(w, updates)?;
            }
        }
        let cursor = w.get_options().edge_hide.then(native::cursor);
        let busy = self.gesture.is_some() || self.jobs.busy() || self.hovering();
        for b in &self.boxes {
            b.motion_tick(&self.areas, cursor, busy)?;
            let count = if app.picks.len() > 1
                && app
                    .picked
                    .and_then(|i| app.cat.entries.get(i))
                    .and_then(|e| app.cat.mapped.get(&e.path))
                    == Some(&b.id)
            {
                app.picks.len() as i32
            } else {
                0
            };
            if b.ui.get_selected_count() != count {
                b.ui.set_selected_count(count);
            }
            b.tick(self.target == Some(b.id));
            b.ui.set_collecting(self.jobs.active(b.id));
            if self.gesture.is_none()
                && let Some(target) = &b.target
            {
                while let Some(result) = target.next() {
                    drops.push((b.id, result));
                }
            }
        }
        for (id, result) in drops {
            self.received(w, app, id, result)?;
        }
        Ok(())
    }
}

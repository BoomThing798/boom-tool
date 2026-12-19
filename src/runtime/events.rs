use super::*;

impl Runtime {
    pub fn manage(w: &AppWindow) -> Outcome {
        if w.window().is_minimized() {
            w.window().set_minimized(false);
        }
        w.show().map_err(|e| e.to_string())?;
        crate::window_paint::redraw(w.window());
        Ok(())
    }

    pub fn tray_command(&mut self, w: &AppWindow, app: &mut Workspace, cmd: Action) -> Outcome {
        match cmd {
            Action::Expand | Action::Reset | Action::Collapse
                if self.boxes.is_empty() && !app.cat.pinned.is_empty() =>
            {
                w.set_boxes_visible(true);
                self.sync(w, app)?;
                self.deferred = Some(cmd);
            }
            Action::Desktop => {
                shell::show_desktop()?;
                w.set_boxes_visible(true);
            }
            Action::Toggle => {
                if app.cat.pinned.is_empty() {
                    Self::manage(w)?;
                } else {
                    w.set_boxes_visible(!w.get_boxes_visible());
                }
            }
            Action::Manage => Self::manage(w)?,
            Action::Settings => {
                w.set_detached(!w.window().is_visible());
                app.command(w, "settings")?;
            }
            Action::New => {
                w.set_detached(true);
                app.command(w, "new")?;
            }
            Action::Map => app.map(w)?,
            Action::Refresh => app.manual_refresh(w)?,
            Action::Collapse | Action::Expand | Action::Reset => {
                w.set_boxes_visible(true);
                self.sync(w, app)?;
                for (n, b) in self.boxes.iter_mut().enumerate() {
                    if b.id < 0 {
                        continue;
                    }
                    if cmd == Action::Reset {
                        b.layout =
                            layout::default_layout(n, self.areas[0], b.ui.window().scale_factor());
                    } else {
                        b.layout.folded = cmd == Action::Collapse;
                    }
                    b.transition()?;
                    b.save(&app.db, &self.areas)?;
                }
            }
            Action::RestoreAll => {
                if self.jobs.busy() || self.gesture.is_some() {
                    return Err("正在移动图标，请稍后再还原。".into());
                }
                let count = app.db.tracked()?.len();
                let dialog = || {
                    rfd::MessageDialog::new()
                        .set_title(crate::i18n::choose("还原全部图标", "Restore all icons"))
                };
                if count == 0 {
                    dialog()
                        .set_description(crate::i18n::choose(
                            "没有需要还原的收纳记录。映射文件夹保持不变。",
                            "No icons to restore. Linked folders are unchanged.",
                        ))
                        .show();
                    return Ok(());
                }
                let confirm=dialog().set_description(if crate::i18n::en(){format!("Restore {count} items to their original locations permanently? Boxes and links will remain. Windows may ask for permission to write to the public desktop.")}else{format!("将 {count} 个收纳项目移回各自的原位置？\n\n已还原的项目下次启动不再收纳。格子、布局和映射文件夹会保留。写回公共桌面时，Windows 可能要求管理员授权。")})
                    .set_buttons(rfd::MessageButtons::OkCancel).show();
                if confirm != rfd::MessageDialogResult::Ok {
                    return Ok(());
                }
                let result = crate::session::restore_all(&app.db);
                app.refresh(w, true)?;
                result?;
                dialog()
                    .set_description(crate::i18n::choose(
                        "已还原全部收纳项目，格子和布局已保留。",
                        "Restored all icons and kept your boxes and layout.",
                    ))
                    .show();
            }
            Action::Quit => {
                self.quitting = true;
            }
        }
        Ok(())
    }

    pub(super) fn dispatch(&mut self, w: &AppWindow, app: &mut Workspace) -> Outcome {
        if !self.boxes.is_empty()
            && let Some(cmd) = self.deferred.take()
        {
            self.tray_command(w, app, cmd)?;
        }
        while let Some(cmd) = self.tray.next() {
            self.tray_command(w, app, cmd)?;
        }
        if self.quitting {
            // Stop pointer capture so pending drops can finish even during a drag.
            if let Some(start) = self.gesture.take() {
                self.cancel_move(start)?;
            }
            return Ok(());
        }
        if let Some(id) = app.menu_request.take() {
            self.icon_menu(w, app, 0, id)?;
        }
        if let Some(start) = self.gesture.filter(|g| matches!(g.kind, 0 | 1 | 3 | 4)) {
            #[cfg(windows)]
            let escape = unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x1b) < 0
            };
            #[cfg(not(windows))]
            let escape = false;
            if escape || !self.boxes.iter().any(|b| b.id == start.group) {
                self.cancel_move(start)?;
            } else {
                self.animate_merge(start.group);
                if start.kind == 4
                    && Instant::now() >= self.next_tab_scroll
                    && let Some(b) = self
                        .boxes
                        .iter()
                        .find(|b| b.id == start.group && b.ui.get_sorting() >= 0)
                {
                    b.sort_target(b.ui.get_sorting() as usize, b.ui.get_sort_x(), true);
                    self.next_tab_scroll = Instant::now() + Duration::from_millis(320);
                }
            }
        }
        // Bound each batch and release the queue borrow before entering any native callback.
        drain(&self.queue.clone(), |event| match event {
            Event::Pointer { .. } => self.pointer(w, app, event),
            Event::Marquee(g, ids) => {
                if self.boxes.iter().any(|b| b.id == g && !b.ui.get_mapped()) {
                    app.pick_many(
                        ids.into_iter()
                            .filter(|&i| {
                                app.cat
                                    .entries
                                    .get(i)
                                    .is_some_and(|e| app.cat.mapped.get(&e.path) == Some(&g))
                            })
                            .collect(),
                    );
                }
                Ok(())
            }
            Event::Action(g, cmd, item) => self.action(w, app, g, &cmd, item),
        })
    }
}

fn drain(queue: &Queue, mut handle: impl FnMut(Event) -> Outcome) -> Outcome {
    let count = queue.borrow().len();
    for _ in 0..count {
        let Some(event) = queue.borrow_mut().pop_front() else {
            break;
        };
        handle(event)?;
    }
    Ok(())
}

#[test]
fn failed_action_preserves_release_and_reentrant_events() {
    let q = Queue::default();
    q.borrow_mut().extend([
        Event::Action(1, "bad".into(), 0),
        Event::Pointer {
            group: 1,
            kind: 1,
            phase: 2,
            item: 0,
            point: (0, 0),
        },
    ]);
    assert!(drain(&q, |_| Err("failed".into())).is_err());
    drain(&q, |ev| {
        assert!(matches!(ev, Event::Pointer { phase: 2, .. }));
        q.borrow_mut().push_back(Event::Action(2, "hide".into(), 0));
        Ok(())
    })
    .unwrap();
    assert_eq!(q.borrow().len(), 1);
}

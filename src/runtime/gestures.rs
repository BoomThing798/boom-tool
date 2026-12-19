use super::*;

impl Runtime {
    pub(super) fn clear_merge(&mut self) {
        if self.merging.take().is_some() {
            for b in &self.boxes {
                b.ui.set_merge_progress(0.);
                b.ui.set_merge_target(false);
                b.ui.set_merge_name("".into());
            }
        }
    }

    pub(super) fn cancel_move(&mut self, start: Gesture) -> Outcome {
        self.guides = Default::default();
        self.clear_merge();
        self.gesture = None;
        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == start.group) {
            b.stop_sort();
            if b.layout.area == start.initial {
                return Ok(());
            }
            b.layout.area = start.initial;
            b.apply()?;
        }
        Ok(())
    }

    fn preview_merge(&mut self, source: i64, (x, y): (i32, i32), begin: bool) -> Option<i64> {
        let hit = self
            .boxes
            .iter()
            .rev()
            .find(|b| {
                if b.id == source || b.id < 0 || b.layout.locked {
                    return false;
                }
                let (a, t, w, h) = b.visible_rect();
                let inset = ((12. * b.ui.window().scale_factor()) as i32).min(h / 5);
                (a + inset..a + w - inset).contains(&x) && (t + inset..t + h - inset).contains(&y)
            })
            .map(|b| b.id);
        if hit != self.merging.map(|v| v.0) {
            self.clear_merge();
            if begin && let Some(id) = hit {
                self.merging = Some((id, Instant::now()));
                let target = self.boxes.iter().find(|b| b.id == id)?;
                target.ui.set_merge_target(true);
                let dragged = self.boxes.iter().find(|b| b.id == source)?;
                dragged.ui.set_merge_name(target.ui.get_group().title);
                self.animate_merge(source);
            }
        }
        hit.filter(|_| {
            self.boxes
                .iter()
                .any(|b| b.id == source && b.ui.get_merge_progress() >= 1.)
        })
    }

    pub(super) fn animate_merge(&self, source: i64) {
        if let Some((_, since)) = self.merging
            && let Some(b) = self.boxes.iter().find(|b| b.id == source)
        {
            b.ui.set_merge_progress((since.elapsed().as_secs_f32() / 0.4).clamp(0.01, 1.));
        }
    }

    pub(super) fn pointer(&mut self, w: &AppWindow, app: &mut Workspace, ev: Event) -> Outcome {
        let Event::Pointer {
            group,
            kind,
            phase,
            item,
            point: (x, y),
        } = ev
        else {
            return Ok(());
        };
        if phase != 1 {
            self.guides = Default::default();
        }
        let Some(i) = self.boxes.iter().position(|b| b.id == group) else {
            return Ok(());
        };
        if phase == 0 {
            self.clear_merge();
            let b = &self.boxes[i];
            b.layer.raise();
            self.gesture = Some(Gesture {
                kind,
                initial: b.layout.area,
                origin: (x, y),
                group,
            });
            return Ok(());
        }
        let Some(start) = self.gesture.filter(|g| g.group == group) else {
            return Ok(());
        };
        // 横拖调整标签，先上下拖动仍可移动整个格子。首次越过阈值后固定手势。
        let mut kind = kind;
        if kind == 3 {
            if phase == 3 {
                return self.cancel_move(start);
            }
            if start.kind == 0
                || (start.kind == 3 && (y - start.origin.1).abs() > (x - start.origin.0).abs())
            {
                self.gesture.as_mut().unwrap().kind = 0;
                kind = 0;
            } else {
                let b = &self.boxes[i];
                let Some(source) = b.ui.get_tabs().iter().position(|t| t.id == item) else {
                    return self.cancel_move(start);
                };
                let scale = b.ui.window().scale_factor();
                let px = (x - start.initial.0) as f32 / scale;
                let py = (y - start.initial.1) as f32 / scale;
                let inside =
                    px >= -8. && px <= b.ui.get_strip_end() + 12. && (-12. ..=55.).contains(&py);
                if start.kind == 3 {
                    self.gesture.as_mut().unwrap().kind = 4;
                    self.next_tab_scroll = Instant::now() + Duration::from_millis(350);
                }
                if !inside {
                    b.stop_sort();
                    if phase == 2 {
                        self.gesture = None;
                    }
                    return Ok(());
                }
                b.ui.set_sorting(source as i32);
                let target = b.sort_target(source, px, false);
                if phase == 2 {
                    b.stop_sort();
                    self.gesture = None;
                    if let Some((anchor, after)) = target {
                        let mut tabs =
                            crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                        if tabs.reorder(item as i64, anchor, after) {
                            tabs.save(&app.db)?;
                            app.render(w);
                        }
                    }
                }
                return Ok(());
            }
        }
        if matches!(kind, 0 | 1) && phase == 3 {
            return self.cancel_move(start);
        }
        if kind == 0 && group > 0 && !self.boxes[i].layout.locked {
            let dest = self.preview_merge(group, (x, y), phase == 1);
            if phase == 2 {
                self.clear_merge();
                if let Some(dest) = dest {
                    self.cancel_move(start)?;
                    let mut tabs =
                        crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                    if tabs.merge(dest, group) {
                        tabs.save(&app.db)?;
                        app.render(w);
                        self.sync(w, app)?;
                        if let Some(b) = self.boxes.iter_mut().find(|b| b.id == group) {
                            b.toast(crate::i18n::choose(
                                "已合并 · 在「…」中可撤销",
                                "Merged · Undo in …",
                            ));
                        }
                    }
                    return Ok(());
                }
            }
        }
        if phase >= 2 {
            self.gesture = None;
            self.target = None;
            self.boxes[i].ui.set_drag_index(-1);
        }
        if phase == 3 {
            if self.boxes[i].ui.get_preview_tab() >= 0 {
                self.boxes[i].ui.invoke_preview(-1, false);
            }
            return Ok(());
        }
        if kind == 2 {
            if phase == 1 && !app.picks.contains(&(item as usize)) {
                app.pick(Some(item as usize));
            }
            let b = &self.boxes[i];
            if b.ui.get_mapped()
                || app
                    .cat
                    .entries
                    .get(item as usize)
                    .is_none_or(|e| app.cat.mapped.get(&e.path) != Some(&group))
            {
                return Ok(());
            }
            let (left, top, width, height) = b.visible_rect();
            if x >= left && x < left + width && y >= top && y < top + height {
                let scale = b.ui.window().scale_factor();
                b.ui.set_drag_x((x - left) as f32 / scale);
                b.ui.set_drag_y((y - top) as f32 / scale);
                self.target = None;
                let hover = if b.ui.get_drag_y() < 43. {
                    let x = b.ui.get_drag_x();
                    b.ui.get_spans()
                        .iter()
                        .position(|span| x >= span.left && x < span.left + span.size)
                        .map_or(-1, |i| i as i32)
                } else {
                    -1
                };
                let pages = b.ui.get_tabs();
                if hover >= 0
                    && hover != b.ui.get_preview_tab()
                    && let Some(tab) = pages.row_data(hover as usize)
                {
                    if tab.id as i64 == group {
                        if b.ui.get_preview_tab() >= 0 {
                            b.ui.invoke_preview(-1, false);
                        }
                    } else {
                        b.ui.invoke_preview(hover, layout::list_view(&app.db, tab.id as i64)?);
                    }
                }
                if phase != 2 {
                    if b.ui.get_drag_index() != item {
                        b.ui.set_drag_origin(
                            b.ui.get_group()
                                .entries
                                .iter()
                                .position(|id| id == item)
                                .map_or(-1, |i| i as i32),
                        );
                    }
                    b.ui.set_drag_index(item);
                    return Ok(());
                }
                let slot = b.ui.get_drop_slot() as usize;
                let ids = app.drag_items(group, item as usize);
                if b.ui.get_preview_tab() >= 0 {
                    let tab = pages.row_data(b.ui.get_preview_tab() as usize);
                    b.ui.invoke_preview(-1, false);
                    let Some(tab) = tab else { return Ok(()) };
                    if tab.mapped {
                        self.boxes[i].toast(crate::i18n::choose(
                            "映射文件夹只读，未移动",
                            "Linked folders are read-only",
                        ));
                        return Ok(());
                    }
                    let dest = tab.id as i64;
                    let mut tabs =
                        crate::tabs::Tabs::load(&app.db, app.cat.groups.iter().map(|g| g.id))?;
                    if tabs.host(dest) != b.host || !app.cat.pinned.contains(&dest) {
                        return Ok(());
                    }
                    let result = (|| {
                        let paths = ids
                            .iter()
                            .map(|&i| app.cat.entries[i].path.clone())
                            .collect::<Vec<_>>();
                        if paths.len() == 1 {
                            let to = collection::move_to_tab(&app.db, &paths[0], dest)?;
                            app.cat.insert_moved(&app.db, dest, &to, slot)?;
                        } else {
                            let checked = paths
                                .into_iter()
                                .map(|p| crate::identity::key(&p).map(|key| (p, key)))
                                .collect::<Result<Vec<_>, _>>()?;
                            let moved = collection::collect_checked(&app.db, checked, dest)?
                                .into_iter()
                                .map(|(_, to)| to)
                                .collect::<Vec<_>>();
                            app.cat.insert_batch(&app.db, dest, &moved, slot)?;
                        }
                        tabs.select(dest);
                        tabs.save(&app.db)?;
                        Ok(ids.len())
                    })();
                    app.finish_move(w, result, false)?;
                } else if app.cat.reorder_many(&app.db, group, &ids, slot)? {
                    app.render(w);
                }
                return Ok(());
            }
            if b.ui.get_preview_tab() >= 0 {
                b.ui.invoke_preview(-1, false);
            }
            b.ui.set_drag_index(-1);
            let hit = widgets::over(&self.boxes, (x, y), group);
            if phase == 2 {
                let ids = app.drag_items(group, item as usize);
                if let Some(dest) = hit {
                    let paths = ids
                        .iter()
                        .map(|&i| app.cat.entries[i].path.clone())
                        .collect::<Vec<_>>();
                    self.jobs.move_group(dest, &paths)?;
                } else if let Some((px, py)) = native::desktop_drop((x, y)) {
                    for (n, i) in ids.into_iter().enumerate() {
                        let pos = (px + (n as i32 % 4) * 90, py + (n as i32 / 4) * 100);
                        let (x, y, _, _) = layout::fit((pos.0, pos.1, 80, 90), &self.areas);
                        self.jobs
                            .move_icon(group, &app.cat.entries[i].path, Some((x, y)))?;
                    }
                }
            } else {
                self.target = hit;
            }
            return Ok(());
        }
        if self.boxes[i].layout.locked {
            return Ok(());
        }
        let (left, top, width, height) = start.initial;
        let (dx, dy) = (x - start.origin.0, y - start.origin.1);
        let mut rect = if kind == 1 {
            layout::resize(
                start.initial,
                crate::panels::minimum(group),
                item,
                (dx, dy),
                self.boxes[i].ui.window().scale_factor(),
                &self.areas,
            )
        } else {
            let others = self
                .boxes
                .iter()
                .filter(|b| b.id != group)
                .map(Widget::visible_rect)
                .collect::<Vec<_>>();
            let next = (left + dx, top + dy, width, self.boxes[i].visible_rect().3);
            if w.get_options().snap {
                let gap = layout::spacing(self.boxes[i].ui.window().scale_factor());
                let snapped = layout::snap(next, &self.areas, &others, gap);
                if phase == 1 && self.merging.is_none() {
                    self.guides.update(snapped, &self.areas, &others, gap);
                } else {
                    self.guides = Default::default();
                }
                snapped
            } else {
                next
            }
        };
        if phase == 2 && kind != 1 {
            rect = layout::fit(rect, &self.areas);
        }
        if self.boxes[i].layout.folded {
            rect.3 = height;
        }
        let b = &mut self.boxes[i];
        b.layout.area = rect;
        b.apply()?;
        if phase == 2 {
            b.save(&app.db, &self.areas)?;
            if w.get_options().snap {
                self.space_boxes(app, (kind == 1).then_some(group))?;
            }
        }
        Ok(())
    }
}

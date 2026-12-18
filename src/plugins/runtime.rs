use super::*;
use crate::{widgets::Widget, workspace::Workspace};
use std::time::Duration;
impl Plugins {
    pub fn tick(&mut self, w: &AppWindow, boxes: &[Widget]) {
        self.poll(w);
        let draw = Instant::now() >= self.next;
        if draw {
            self.next = Instant::now() + Duration::from_secs(1);
        }
        for b in boxes.iter().filter(|b| b.id < 0) {
            let Some(l) = self
                .loaded
                .values()
                .find(|l| l.enabled && l.package.slot() as i64 == b.id)
            else {
                continue;
            };
            if b.id == CLIP {
                self.clipboard
                    .tick(&b.ui, b.ui.get_clip_limit().clamp(1, 100) as usize);
            }
            if !draw || b.id == -2 {
                continue;
            }
            let mut input = Input {
                clicks: l.clicks,
                ..Default::default()
            };
            if b.id == -1 {
                input.cpu = w.get_usage().cpu as i64;
                input.ram = w.get_usage().ram as i64;
            }
            if b.id < CLIP {
                let mut local = Default::default();
                unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut local) };
                input.time = format!(
                    "{:02}:{:02}:{:02}",
                    local.wHour, local.wMinute, local.wSecond
                );
                input.date = format!("{:04}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay);
            }
            let Ok(out) = package::run(&self.engine, &l.ast, &input) else {
                b.ui.set_plugin_value(choose("插件运行失败", "Plugin error").into());
                continue;
            };
            let number = |key: &str, fallback: i64| {
                out.get(key)
                    .and_then(|v| v.as_int().ok())
                    .unwrap_or(fallback)
                    .clamp(1, 100) as i32
            };
            let label = |key: &str| {
                slint::SharedString::from(
                    out.get(key)
                        .and_then(|v| v.clone().try_cast::<String>())
                        .unwrap_or_default(),
                )
            };
            match b.id {
                -1 => b.ui.set_warning(number("warning", 90)),
                CLIP => b.ui.set_clip_limit(number("limit", 60)),
                _ => {
                    b.ui.set_plugin_value(label("value"));
                    b.ui.set_plugin_detail(label("detail"));
                    b.ui.set_plugin_button(label("button"));
                }
            }
        }
    }
}
impl Workspace {
    pub fn panel_command(&mut self, w: &AppWindow, b: &Widget, cmd: &str, item: i32) -> Outcome {
        if cmd == "hide" {
            self.plugins.toggle(&self.db, b.id, false)?;
            self.plugins.sync(w);
        } else if b.id == CLIP {
            self.plugins
                .clipboard
                .command(&b.ui, cmd.trim_start_matches("clip-"), item);
        } else if cmd == "plugin-click"
            && let Some(l) = self
                .plugins
                .loaded
                .values_mut()
                .find(|l| l.package.slot() as i64 == b.id)
        {
            l.clicks = l.clicks.saturating_add(1);
            self.plugins.next = Instant::now();
        }
        Ok(())
    }
}

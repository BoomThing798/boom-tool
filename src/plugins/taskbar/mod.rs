//! Official native component. Script packages cannot provide executable paths or arguments.
use super::{Outcome, Storage, choose};
use crate::PluginRow;

use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
#[path = "../../../taskbar/src/native.rs"]
mod native;

#[cfg(test)]
mod tests;
const ON: &str = "taskbar.enabled";
const MODE: &str = "taskbar.replace";
const BINARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/boom-taskbar.exe"));
pub(super) struct Taskbar {
    dir: PathBuf,
    replace: bool,
    child: Option<Child>,

    error: Option<String>,
}
impl Taskbar {
    pub fn open(db: &Storage) -> Result<Self, String> {
        let dir = db.root().join("taskbar");
        let mut me = Self {
            dir,
            replace: db.get(MODE)?.as_deref() != Some("0"),
            child: None,

            error: None,
        };
        if !native::restore(&me.dir) {
            me.error = Some("Windows taskbar recovery pending".into())
        } else if db.get(ON)?.as_deref() == Some("1")
            && let Err(e) = me.start()
        {
            me.error = Some(e);
            db.set(ON, "0")?;
        }
        Ok(me)
    }
    pub fn row(&self) -> PluginRow {
        let hint = if let Some(e) = &self.error {
            e.as_str()
        } else if self.replace {
            choose(
                "替换模式 · 仅显示 Dock",
                "Replace · Dock only",
            )
        } else {
            choose(
                "共存模式 · 同时显示系统任务栏",
                "Coexist · Dock and Windows taskbar",
            )
        };
        PluginRow {
            key: "boom-taskbar".into(),
            name: choose("Boom 任务栏", "Boom Taskbar").into(),
            version: choose("内置", "Built-in").into(),
            hint: hint.into(),
            installed: true,
            enabled: self.child.is_some(),
            newer: false,
        }
    }
    fn exe(&self) -> PathBuf {
        self.dir.join("boom-taskbar.exe")
    }
    fn start(&mut self) -> Outcome {
        if self.child.is_some() {
            return Ok(());
        }
        self.prepare().map_err(|e| e.to_string())?;
        let mode = if cfg!(test) || std::env::args_os().any(|a| a == "--check-desktop") {
            "preview"
        } else if self.replace {
            "replace"
        } else {
            "coexist"
        };
        self.child = Some(
            Command::new(self.exe())
                .env("BOOM_DOCK_HOST", crate::tray::widget_owner().unwrap_or_default().to_string())
                .arg(&self.dir)
                .arg(mode)
                .arg(choose("zh", "en"))
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }
    pub fn stop(&mut self) -> Outcome {
        if let Some(child) = self.child.as_mut() {
            drop(child.stdin.take());
            let until = Instant::now() + Duration::from_millis(900);
            while child.try_wait().map_err(|e| e.to_string())?.is_none() {
                if Instant::now() >= until {
                    child.kill().map_err(|e| e.to_string())?;
                    child.wait().map_err(|e| e.to_string())?;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            self.child = None;
        }
        if !native::restore(&self.dir) {
            return Err(choose(
                "任务栏恢复待重试，请重启 Boom 桌面",
                "Restart Boom Desktop to retry taskbar recovery",
            )
            .into());
        }
        Ok(())
    }
    pub fn command(&mut self, db: &Storage, action: &str) -> Outcome {
        self.error = None;
        match action {
            "reset" if self.child.is_none() => {
                match fs::remove_file(self.dir.join("dock.json")) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            "reset" | "settings" => {
                use std::io::Write;
                let pipe = self.child.as_mut().and_then(|p| p.stdin.as_mut())
                    .ok_or_else(|| choose("请先启用 Dock", "Enable the Dock first").to_string())?;
                writeln!(pipe, "{action}").map_err(|e| e.to_string())?;
            }
            "toggle" if self.child.is_none() => {
                self.start()?;
                if let Err(e) = db.set(ON, "1") {
                    let _ = self.stop();
                    return Err(e);
                }
            }
            "toggle" => {
                db.set(ON, "0")?;
                self.stop()?
            }
            "mode" => {
                let running = self.child.is_some();
                self.stop()?;
                db.set(MODE, if self.replace { "0" } else { "1" })?;
                self.replace = !self.replace;
                if running {
                    self.start()?
                }
            }
            _ => return Err("Unknown taskbar command".into()),
        }
        Ok(())
    }
    fn prepare(&self) -> std::io::Result<()> {
        use std::io::Write;
        let exe = self.exe();
        if fs::metadata(&exe).is_ok_and(|m| m.len() == BINARY.len() as u64)
            && fs::read(&exe)?.as_slice() == BINARY
        {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let temp = exe.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = (|| {
            file.write_all(BINARY)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &exe)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
    pub fn poll(&mut self, db: &Storage) -> bool {
        if self
            .child
            .as_mut()
            .is_some_and(|p| matches!(p.try_wait(), Ok(Some(_))))
        {
            self.child = None;
            let _ = db.set(ON, "0");
            self.error = self
                .stop()
                .err()
                .or_else(|| Some(choose("任务栏已退出，可重新启用", "Taskbar stopped").into()));
            return true;
        }
        false
    }
}
impl Drop for Taskbar {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

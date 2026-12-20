use super::*;
use crate::PluginRow;
use slint::{ModelRc, VecModel};

impl Plugins {
    pub fn sync(&mut self, w: &AppWindow) {
        let mut options = w.get_options();
        options.monitor = self.enabled(-1);
        options.todo = self.enabled(-2);
        w.set_options(options);
        if !self.enabled(CLIP) {
            self.clipboard = Default::default();
        }
        let mut rows = vec![self.taskbar.row()];
        for p in self.available.iter().chain(
            self.loaded
                .values()
                .map(|l| &l.package)
                .filter(|p| !self.available.iter().any(|a| a.id == p.id)),
        ) {
            let loaded = self.loaded.get(&p.id);
            let active = loaded.map_or(p, |l| &l.package);
            let newer = p.newer(active);
            rows.push(PluginRow {
                key: p.id.clone().into(),
                name: active.title().into(),
                version: if newer {
                    format!("{} → {}", active.version, p.version)
                } else {
                    active.version.clone()
                }
                .into(),
                hint: choose(&active.description, &active.hint).into(),
                installed: loaded.is_some(),
                enabled: loaded.is_some_and(|l| l.enabled),
                newer,
            });
        }
        w.set_plugins(ModelRc::new(VecModel::from(rows)));
        let minutes = self
            .loaded
            .get("todo")
            .and_then(|l| package::run(&self.engine, &l.ast, &Input::default()).ok())
            .and_then(|m| package::minutes(&m))
            .unwrap_or_else(|| vec![5, 10, 30, 60]);
        w.set_reminder_minutes(ModelRc::new(VecModel::from(
            [vec![-1, 0], minutes].concat(),
        )));
        w.set_revision(w.get_revision().wrapping_add(1));
    }
    pub fn poll(&mut self, w: &AppWindow) {
        let Some(rx) = &self.checking else { return };
        let data = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            _ => Err(()),
        };
        self.checking = None;
        let incoming = data
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| package::catalog(&s, &self.engine).ok());
        if let Some(packages) = incoming {
            for p in packages {
                if let Some(old) = self.available.iter_mut().find(|old| old.id == p.id) {
                    if p.newer(old) {
                        *old = p;
                    }
                } else {
                    self.available.push(p);
                }
            }
            self.sync(w);
            w.set_plugin_status(choose("已检查，按需更新", "Checked for updates").into());
        } else {
            w.set_plugin_status(choose("目录不可用，请重试", "Catalog unavailable").into());
        }
    }
    pub fn command(&mut self, db: &Storage, w: &AppWindow, cmd: &str) -> Outcome {
        if cmd == "check" {
            if self.checking.is_none() {
                let (tx, rx) = mpsc::channel();
                self.checking = Some(rx);
                w.set_plugin_status(choose("正在检查…", "Checking…").into());
                std::thread::spawn(move || {
                    let _=tx.send(crate::download::fetch("https://raw.githubusercontent.com/BoomThing798/boom-tool/main/plugins/catalog.json",package::LIMIT as u64));
                });
            }
            return Ok(());
        }
        if cmd == "import" {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("Boom Plugin", &["boom-plugin"])
                .pick_file()
            else {
                return Ok(());
            };
            use std::io::Read;
            let mut bytes = vec![];
            std::fs::File::open(path)
                .and_then(|f| f.take(32769).read_to_end(&mut bytes))
                .map_err(|e| e.to_string())?;
            if bytes.len() > 32768 {
                return Err("Package too large".into());
            }
            let p: Package = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if p.slot() >= CLIP as i32 || self.available.iter().any(|a| a.id == p.id) {
                return Err(choose(
                    "官方组件请从目录安装",
                    "Use the catalog for official plugins",
                )
                .into());
            }
            let id = p.id.clone();
            self.change(db, &id, Some(p))?;
        } else {
            let (action, id) = cmd.split_once('/').ok_or("Plugin action")?;
            if id == "boom-taskbar" {
                let result = self.taskbar.command(db, action);
                self.sync(w);
                w.set_plugin_status("".into());
                return result;
            }
            match action {
                "install" | "update" => {
                    let p = self
                        .available
                        .iter()
                        .find(|p| p.id == id)
                        .ok_or("Unknown package")?
                        .clone();
                    self.change(db, id, Some(p))?;
                }
                "remove" => self.change(db, id, None)?,
                "toggle" => {
                    let l = self.loaded.get(id).ok_or("Not installed")?;
                    self.toggle(db, l.package.slot() as i64, !l.enabled)?;
                }
                _ => return Err("Invalid request".into()),
            }
        }
        self.sync(w);
        w.set_plugin_status(choose("已应用，无需重启", "Applied immediately").into());
        Ok(())
    }
}

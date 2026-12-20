//! Plugin registry and atomic package changes. Native permissions stay in the host.
mod center;
mod package;
mod runtime;
mod taskbar;
use crate::{AppWindow, i18n::choose, storage::Storage, workspace::Outcome};
use package::{Input, Package};
use rhai::{AST, Engine};
use std::{collections::BTreeMap, sync::mpsc, time::Instant};

mod store;
pub const CLIP: i64 = -3;
struct Loaded {
    package: Package,
    ast: AST,
    enabled: bool,
    clicks: i64,
}
pub struct Plugins {
    taskbar: taskbar::Taskbar,
    engine: Engine,
    loaded: BTreeMap<String, Loaded>,
    available: Vec<Package>,
    checking: Option<mpsc::Receiver<Result<Vec<u8>, ()>>>,
    next: Instant,
    pub(crate) meter: crate::monitor::Meter,
    reminders: crate::todo::Reminders,
    clipboard: crate::clipboard::History,
}
impl Plugins {
    pub fn open(db: &Storage) -> Result<Self, String> {
        let engine = package::engine();
        let available = package::catalog(package::BUNDLED, &engine)?;
        let installed = store::load(db, &available)?;
        let mut loaded = BTreeMap::new();
        for package in installed {
            let enabled = store::enabled(db, &package.id)?;
            let Ok(ast) = package.compile(&engine) else {
                store::backup(db)?;
                continue;
            };
            loaded.insert(
                package.id.clone(),
                Loaded {
                    package,
                    enabled,
                    ast,
                    clicks: 0,
                },
            );
        }
        Ok(Self {
            taskbar: taskbar::Taskbar::open(db)?,
            engine,
            loaded,
            available,
            checking: None,
            next: Instant::now(),
            meter: crate::monitor::Meter::load(db)?,
            reminders: Default::default(),
            clipboard: Default::default(),
        })
    }
    fn change(&mut self, db: &Storage, id: &str, new: Option<Package>) -> Outcome {
        let old = self.loaded.get(id);
        let enabled = old.is_some_and(|p| p.enabled) && new.is_some();
        let replacement = if let Some(package) = new {
            if package.id != id
                || old.is_some_and(|x| !package.newer(&x.package))
                || self
                    .loaded
                    .values()
                    .any(|x| x.package.id != id && x.package.slot() == package.slot())
            {
                return Err(choose("版本未提升或插件标识冲突", "Version or ID conflict").into());
            }
            let ast = package.compile(&self.engine)?;
            Some(Loaded {
                package,
                ast,
                enabled,
                clicks: old.map_or(0, |p| p.clicks),
            })
        } else {
            None
        };
        let packages: Vec<_> = self
            .loaded
            .values()
            .filter(|p| p.package.id != id)
            .chain(replacement.iter())
            .map(|l| &l.package)
            .collect();
        store::commit(db, &packages, id, enabled)?;
        if let Some(plugin) = replacement {
            self.loaded.insert(id.into(), plugin);
        } else {
            self.loaded.remove(id);
        }
        self.next = Instant::now();
        Ok(())
    }
    pub fn sample_history(&mut self) {
        self.clipboard.sample();
    }
    pub fn shutdown(&mut self) -> Outcome {
        self.taskbar.stop()
    }
    pub fn enabled(&self, id: i64) -> bool {
        self.loaded
            .values()
            .any(|l| l.package.slot() as i64 == id && l.enabled)
    }
    pub fn toggle(&mut self, db: &Storage, slot: i64, on: bool) -> Outcome {
        let l = self
            .loaded
            .values_mut()
            .find(|l| l.package.slot() as i64 == slot)
            .ok_or("Plugin not installed")?;
        store::toggle(db, &l.package.id, on)?;
        l.enabled = on;
        self.next = Instant::now();
        Ok(())
    }
    pub fn panels(&self) -> impl Iterator<Item = crate::Partition> + '_ {
        self.loaded
            .values()
            .filter(|p| p.enabled)
            .map(|l| crate::Partition {
                id: l.package.slot(),
                title: l.package.title().into(),
                mapped: true,
                pinned: true,
                ..Default::default()
            })
    }
}
#[cfg(test)]
mod tests;

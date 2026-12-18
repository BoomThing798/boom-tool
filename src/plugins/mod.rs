//! Plugin registry and atomic package changes. Native permissions stay in the host.
mod center;
mod package;
mod runtime;
use crate::{AppWindow, i18n::choose, storage::Storage, workspace::Outcome};
use package::{Input, Package};
use rhai::{AST, Engine};
use std::{collections::BTreeMap, sync::mpsc, time::Instant};

const KEY: &str = "plugins.installed.v1";
pub const CLIP: i64 = -3;
struct Loaded {
    package: Package,
    ast: AST,
    enabled: bool,
    clicks: i64,
}
pub struct Plugins {
    engine: Engine,
    loaded: BTreeMap<String, Loaded>,
    available: Vec<Package>,
    checking: Option<mpsc::Receiver<Result<Vec<u8>, ()>>>,
    next: Instant,
    clipboard: crate::clipboard::History,
}
fn flag(id: &str) -> String {
    match id {
        "monitor" | "todo" => id.into(),
        _ => format!("plugins.enabled.{id}"),
    }
}
impl Plugins {
    pub fn open(db: &Storage) -> Result<Self, String> {
        let engine = package::engine();
        let available = package::catalog(package::BUNDLED, &engine)?;
        let installed = match db.get(KEY)? {
            Some(s) => match serde_json::from_str::<Vec<Package>>(&s) {
                Ok(packages) => packages,
                Err(_) => {
                    // Keep the original for recovery without blocking the desktop.
                    db.set_many(&[("plugins.recovery.v1", s.as_str()), (KEY, "[]")])?;
                    vec![]
                }
            },
            None => {
                let initial: Vec<_> = available
                    .iter()
                    .filter(|p| matches!(p.slot(), -1 | -2))
                    .cloned()
                    .collect();
                db.set(
                    KEY,
                    &serde_json::to_string(&initial).map_err(|e| e.to_string())?,
                )?;
                initial
            }
        };
        let mut loaded = BTreeMap::new();
        for package in installed {
            let enabled = db.get(&flag(&package.id))?.as_deref() == Some("1");
            let Ok(ast) = package.compile(&engine) else {
                db.set("plugins.recovery.v1", &db.get(KEY)?.unwrap_or_default())?;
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
            engine,
            loaded,
            available,
            checking: None,
            next: Instant::now(),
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
        let encoded = serde_json::to_string(&packages).map_err(|e| e.to_string())?;
        if packages.len() > 32 || encoded.len() > package::LIMIT {
            return Err("Plugin limit reached".into());
        }
        db.set_many(&[
            (KEY.to_string(), encoded),
            (flag(id), if enabled { "1" } else { "0" }.into()),
        ])?;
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
        db.set(&flag(&l.package.id), if on { "1" } else { "0" })?;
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

//! Existing SQLite keys and compatibility with pre-plugin installations.
use super::{Outcome, Package, Storage, package};

pub(super) const KEY: &str = "plugins.installed.v1";
fn flag(id: &str) -> String {
    match id {
        "monitor" | "todo" => id.into(),
        _ => format!("plugins.enabled.{id}"),
    }
}

pub(super) fn load(db: &Storage, available: &[Package]) -> Result<Vec<Package>, String> {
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
    Ok(installed)
}

pub(super) fn backup(db: &Storage) -> Outcome {
    db.set("plugins.recovery.v1", &db.get(KEY)?.unwrap_or_default())
}

pub(super) fn enabled(db: &Storage, id: &str) -> Result<bool, String> {
    Ok(db.get(&flag(id))?.as_deref() == Some("1"))
}

pub(super) fn toggle(db: &Storage, id: &str, on: bool) -> Outcome {
    db.set(&flag(id), if on { "1" } else { "0" })
}

pub(super) fn commit(db: &Storage, packages: &[&Package], id: &str, enabled: bool) -> Outcome {
    let encoded = serde_json::to_string(packages).map_err(|e| e.to_string())?;
    if packages.len() > 32 || encoded.len() > package::LIMIT {
        return Err("Plugin limit reached".into());
    }
    db.set_many(&[
        (KEY.to_string(), encoded),
        (flag(id), if enabled { "1" } else { "0" }.into()),
    ])
}

//! Cache only per-session directory decisions. Every file still requires a verified
//! source handle and a non-overwriting rename. Shell and SQLite stay on the caller.
use super::*;
use std::{cell::OnceCell, collections::HashSet};

#[derive(Default)]
pub(super) struct Checks {
    managed: HashSet<PathBuf>,
    writable: HashSet<(PathBuf, bool)>,
    desktop: OnceCell<Option<desktop_position::Desktop>>,
}

pub(super) fn prepare(
    db: &Storage,
    r: &Tracked,
    leaving: bool,
    cache: &mut Checks,
    with_shell: bool,
) -> Result<Option<Tracked>, String> {
    if prune_link(db, r)? {
        return Ok(None);
    }
    let dir = r.path.parent().ok_or("缺少收纳目录")?;
    if !cache.managed.contains(dir) {
        if !collection::managed(db, &r.path)? {
            return Err("原收纳格子已不存在".into());
        }
        cache.managed.insert(dir.to_owned());
    }
    // 0.3 版未记录文件 ID。只认领原收纳目录里的既有项目，绝不从桌面同名文件推断身份。
    let key = match &r.key {
        Some(key) => key.clone(),
        None if r.state == STORED && present(&r.path)? => {
            let key = identity::key(&r.path)?;
            db.mark(&r.path, &key, None, STORED)?;
            key
        }
        None => return Err("缺少原件身份记录，已跳过".into()),
    };
    let state = reconcile(db, r, &key)?;
    let (from, to, staging) = match (leaving, state) {
        (true, STORED) => (&r.path, &r.original, RETURNING),
        (false, ON_DESKTOP) => (&r.original, &r.path, COLLECTING),
        _ => return Ok(None),
    };
    let exists = present(from)?;
    if !exists && from.parent().is_none_or(|dir| fs::read_dir(dir).is_err()) {
        return Err("原目录暂时不可用，已保留收纳记录".into());
    }
    if !exists || identity::key(from)? != key {
        // 用户在程序关闭期间移走、删除或替换了图标，不再接管这个路径。
        db.forget(&r.path)?;
        if leaving {
            return Err("收纳文件已移走或被替换，未移动其他同名文件".into());
        }
        return Ok(None);
    }
    if present(to)? {
        return Err(format!("目标已存在，未覆盖。原件仍在 {}", from.display()));
    }
    if !leaving && let Some(parent) = from.parent() {
        let kind = (parent.to_owned(), from.is_dir());
        if !cache.writable.contains(&kind) {
            if !desktop_position::is_public(parent) {
                identity::can_return(parent, kind.1)
                    .map_err(|e| format!("无法写回该目录，原件已留在桌面。{e}"))?;
            }
            cache.writable.insert(kind);
        }
    }
    let position = if !leaving && with_shell {
        cache
            .desktop
            .get_or_init(desktop_position::Desktop::open)
            .as_ref()
            .and_then(|d| d.position(from))
            .or(r.position)
    } else {
        r.position
    };
    Ok(Some(Tracked {
        key: Some(key),
        state: staging,
        position,
        ..r.clone()
    }))
}

fn transfer(
    files: &mut identity::FileBatch,
    mut row: Tracked,
    leaving: bool,
) -> (Tracked, Outcome) {
    let (from, to, done, original) = if leaving {
        (&row.path, &row.original, ON_DESKTOP, STORED)
    } else {
        (&row.original, &row.path, STORED, ON_DESKTOP)
    };
    let key = row.key.as_deref().expect("已登记原件身份");
    let result = files.transfer(from, to, key);
    if result.is_ok() {
        row.state = done;
    } else if identity::key(from).as_deref() == Ok(key) {
        row.state = original;
    }
    (row, result)
}

pub(super) fn run(items: Vec<Tracked>, leaving: bool) -> Vec<(Tracked, Outcome)> {
    if items.len() < 8 {
        let mut files = identity::FileBatch::default();
        return items
            .into_iter()
            .map(|r| transfer(&mut files, r, leaving))
            .collect();
    }
    // Separate file operations from SQLite commits, preserving input order for diagnostics.
    let chunk = items.len().div_ceil(4);
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        let mut items = items.into_iter();
        while items.len() != 0 {
            let group = items.by_ref().take(chunk).collect::<Vec<_>>();
            workers.push(scope.spawn(move || {
                let mut files = identity::FileBatch::default();
                group
                    .into_iter()
                    .map(|r| transfer(&mut files, r, leaving))
                    .collect::<Vec<_>>()
            }));
        }
        workers
            .into_iter()
            .flat_map(|t| t.join().expect("文件移动线程异常"))
            .collect()
    })
}

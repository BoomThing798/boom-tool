//! 默认智能恢复，个人桌面移动原件，公共桌面显示副本。
mod batch;
mod smart;
#[cfg(test)]
mod smart_tests;
pub mod watch;
use crate::{
    collection, desktop_position, identity,
    storage::{Storage, Tracked},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const STORED: i32 = 0;
const RETURNING: i32 = 1;
const ON_DESKTOP: i32 = 2;
const COLLECTING: i32 = 3;

type Outcome = Result<(), String>;

fn is_desktop_item(roots: &[PathBuf], path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    roots
        .iter()
        .any(|root| root.as_os_str().eq_ignore_ascii_case(parent.as_os_str()))
}

pub fn desktop_item(path: &Path) -> bool {
    is_desktop_item(&desktop_position::roots(), path)
}

fn present(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法核对 {}（{e}）", path.display())),
    }
}

// 卸载器可能直接删除 .lnk。仅检查快捷方式文件本身，不读取或执行它的目标。
// 只接受 ERROR_FILE_NOT_FOUND。目录不可用、无权访问和移动中断必须保留原有诊断。
fn absent_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    let Some(parent) = path.parent() else {
        return false;
    };
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        && fs::symlink_metadata(path).is_err_and(|e| e.raw_os_error() == Some(2))
        && fs::symlink_metadata(parent).is_ok_and(|m| {
            m.is_dir()
                && m.file_attributes()
                    & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                    == 0
        })
        && fs::read_dir(parent).is_ok()
}

fn prune_link(db: &Storage, r: &Tracked) -> Result<bool, String> {
    let (expected, other) = match r.state {
        STORED => (&r.path, &r.original),
        ON_DESKTOP => (&r.original, &r.path),
        _ => return Ok(false),
    };
    if !absent_link(expected) || !absent_link(other) {
        return Ok(false);
    }
    let Some(dir) = r.path.parent() else {
        return Ok(false);
    };
    if dir.parent() != Some(db.root().join("收纳").as_path()) {
        return Ok(false);
    }
    let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
        return Ok(false);
    };
    let Some(group) = name
        .split_once('_')
        .and_then(|(n, _)| n.parse::<i64>().ok())
    else {
        return Ok(false);
    };
    if db.get(&format!("collection/{group}"))?.as_deref() != Some(name) {
        return Ok(false);
    }
    if !db.forget_missing_link(r, group)? {
        return Err("该快捷方式的移动记录已变化，已保留现状".into());
    }
    Ok(true)
}

pub fn prune_missing_links(
    db: &Storage,
    roots: &[PathBuf],
    visible: &crate::sources::Mappings,
) -> Result<bool, String> {
    let mut changed = false;
    for r in db.tracked()? {
        if !visible.contains_key(&r.path) && is_desktop_item(roots, &r.original) {
            changed |= prune_link(db, &r)?;
        }
    }
    Ok(changed)
}

/// 文件移动和数据库提交之间若中断，只信任与原件身份匹配的一端。
fn reconcile(db: &Storage, r: &Tracked, key: &str) -> Result<i32, String> {
    match r.state {
        STORED | ON_DESKTOP => Ok(r.state),
        RETURNING | COLLECTING => {
            let at =
                |p: &Path| -> Result<bool, String> { Ok(present(p)? && identity::key(p)? == key) };
            let state = match (at(&r.path)?, at(&r.original)?) {
                (true, false) => STORED,
                (false, true) => ON_DESKTOP,
                _ => return Err("上次移动中断，无法确认原件位置，已保留两处现状".into()),
            };
            db.mark(&r.path, key, None, state)?;
            Ok(state)
        }
        _ => Err("无法识别这条收纳记录".into()),
    }
}

fn change(db: &Storage, roots: &[PathBuf], leaving: bool, with_shell: bool) -> Outcome {
    let mut permissions = std::collections::HashMap::new();
    change_with(
        db,
        roots,
        leaving,
        with_shell,
        vec![],
        |path, is_dir| {
            with_shell
                && *permissions
                    .entry((path.parent().map(Path::to_owned), is_dir))
                    .or_insert_with(|| crate::public_restore::protected(path, is_dir))
        },
        crate::public_restore::move_batch,
    )
}

fn change_with(
    db: &Storage,
    roots: &[PathBuf],
    leaving: bool,
    with_shell: bool,
    mut positions: Vec<(PathBuf, (i32, i32))>,
    mut protected: impl FnMut(&Path, bool) -> bool,
    perform: impl FnOnce(&Storage, &[Tracked]) -> Outcome,
) -> Outcome {
    let mut errors = vec![];
    let mut batch = vec![];
    let mut planned = Vec::new();
    let mut checks = batch::Checks::default();
    let rows = db
        .tracked()?
        .into_iter()
        .filter(|r| is_desktop_item(roots, &r.original))
        .collect();
    for (r, inspected) in batch::inspect(rows, leaving) {
        match batch::prepare(db, &r, inspected, leaving, &mut checks, with_shell) {
            Ok(Some(row)) => planned.push(row),
            Ok(None) => (),
            Err(e) => errors.push(format!("{}　{e}", r.original.display())),
        }
    }
    drop(checks);
    // A crash anywhere after this commit is reconciled by file ID on next startup.
    db.mark_batch(&planned)?;
    let mut local = Vec::new();
    for row in planned {
        if leaving
            && protected(
                &row.original,
                row.key.as_deref().is_some_and(|k| k.ends_with(":d")),
            )
        {
            batch.push(row);
        } else {
            local.push(row);
        }
    }
    let mut finished = Vec::with_capacity(local.len());
    for (row, result) in batch::run(local, leaving) {
        if let Err(e) = result {
            errors.push(format!("{}　{e}", row.original.display()));
        } else if leaving && let Some(position) = row.position {
            positions.push((row.original.clone(), position));
        }
        if matches!(row.state, STORED | ON_DESKTOP) {
            finished.push(row);
        }
    }
    db.mark_batch(&finished)?;
    let mut reason = String::new();
    if !batch.is_empty() {
        let result = perform(db, &batch);
        let before = errors.len();
        for r in &batch {
            // 不能依赖批次返回值判断单项结果，逐个核验两端的文件 ID。
            match reconcile(db, r, r.key.as_deref().expect("已登记还原身份")) {
                Ok(ON_DESKTOP) => {
                    if let Some(position) = r.position {
                        positions.push((r.original.clone(), position));
                    }
                }
                Ok(_) => errors.push(format!(
                    "{}　原件保留在 {}",
                    r.original.display(),
                    r.path.display()
                )),
                Err(e) => errors.push(format!("{}　{e}", r.original.display())),
            }
        }
        if errors.len() > before
            && let Err(e) = result
        {
            reason = format!("{e}。\n");
        }
    }
    if with_shell && !positions.is_empty() {
        desktop_position::restore(&positions);
    }
    if errors.is_empty() {
        return Ok(());
    }
    let action = if leaving {
        "移回桌面"
    } else {
        "重新收纳"
    };
    let total = errors.len();
    errors.truncate(5);
    Err(format!(
        "{reason}有 {total} 项未能{action}。请检查以下位置。\n{}",
        errors.join("\n")
    ))
}

// New setting separates the smart default from the legacy two-state preference.
pub const EXIT_MODE: &str = "desktop-exit-mode";
pub const GUARD: &str = "desktop-recovery";
pub const SMART: i32 = 0;
pub const ORIGINAL: i32 = 1;
pub const KEEP: i32 = 2;

pub fn mode(db: &Storage) -> Result<i32, String> {
    Ok(match db.get(EXIT_MODE)?.as_deref() {
        Some("1") => ORIGINAL,
        Some("2") => KEEP,
        _ => SMART,
    })
}
fn combined(a: Outcome, b: Outcome) -> Outcome {
    match (a, b) {
        (Err(a), Err(b)) => Err(format!("{a}\n{b}")),
        (x, Ok(())) | (Ok(()), x) => x,
    }
}
pub fn enter(db: &Storage) -> Outcome {
    collection::recover(db)?;
    // An update normally leaves all files stored. Only bypass the full scan
    // when the predecessor closed cleanly and no move remains in flight.
    if std::env::args().any(|a| a.starts_with("--after-update="))
        && db.tracked()?.iter().all(|r| r.state == STORED)
        && db.get("runtime.update-ready")?.as_deref() == Some("1")
    {
        db.set("runtime.update-ready", "0")?;
        return watch::notice(db);
    }
    if db.get("runtime.update-ready")?.as_deref() == Some("1") {
        db.set("runtime.update-ready", "0")?;
    }
    let personal = desktop_position::personal().ok_or("无法定位个人桌面")?;
    let cleanup = smart::sync(db, &personal, false, true).map(|_| ());
    combined(
        combined(cleanup, change(db, &desktop_position::roots(), false, true)),
        watch::notice(db),
    )
}

pub fn leave(db: &Storage, crashed: bool) -> Outcome {
    let selected = mode(db)?;
    if selected == KEEP {
        return Ok(());
    }
    if selected == ORIGINAL && !crashed {
        collection::recover(db)?;
        return change(db, &desktop_position::roots(), true, true);
    }
    let personal = desktop_position::personal().ok_or("无法定位个人桌面")?;
    smart_exit(
        db,
        &personal,
        &desktop_position::public().ok_or("无法定位公共桌面")?,
        true,
    )
}

fn smart_exit(db: &Storage, personal: &Path, public: &Path, shell: bool) -> Outcome {
    collection::recover(db)?;
    let copies = smart::run(db, personal, public, true, shell);
    let (positions, status) = match copies {
        Ok(p) => (p, Ok(())),
        Err(e) => (Vec::new(), Err(e)),
    };
    // This branch only moves originals from the personal desktop. No elevation path.
    let personal_result = change_with(
        db,
        &[personal.to_owned()],
        true,
        shell,
        positions,
        |_, _| false,
        |_, _| unreachable!(),
    );
    combined(personal_result, status)
}

#[cfg(test)]
fn leave_in(db: &Storage, roots: &[PathBuf], with_shell: bool) -> Outcome {
    if mode(db)? == KEEP {
        return Ok(());
    }
    collection::recover(db)?;
    change(db, roots, true, with_shell)
}

/// 主动还原沿用公共桌面批次及身份校验。只有确认完成的记录才解除收纳。
pub fn restore_all(db: &Storage) -> Outcome {
    restore_all_in(db, &desktop_position::roots(), true)
}

fn restore_all_in(db: &Storage, roots: &[PathBuf], with_shell: bool) -> Outcome {
    collection::recover(db)?;
    let mut errors = Vec::new();
    if let Err(e) = change(db, roots, true, with_shell) {
        errors.push(e);
    }
    for r in db.tracked()? {
        if is_desktop_item(roots, &r.original) {
            if r.state == ON_DESKTOP {
                db.forget(&r.path)?;
            }
            continue;
        }
        // 非桌面来源按单项“移回原位置”处理；映射内容没有收纳记录。
        if let Err(e) = collection::move_items(db, std::slice::from_ref(&r.path), None) {
            errors.push(format!("{}　{e}", r.original.display()));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        errors.truncate(5);
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::{create, directory, move_items};
    use tempfile::tempdir;
    #[test]
    #[ignore = "manual performance measurement with isolated files"]
    fn measure_desktop_transitions() {
        let tmp = tempdir().unwrap();
        let desk = tmp.path().join("desktop");
        fs::create_dir(&desk).unwrap();
        let db = Storage::open(&tmp.path().join("data")).unwrap();
        let roots = [desk.clone()];
        for group in 0..8 {
            let id = create(&db, &format!("group-{group}"), 0).unwrap();
            let paths = (0..14)
                .map(|i| desk.join(format!("item-{group}-{i}.lnk")))
                .collect::<Vec<_>>();
            for p in &paths {
                fs::write(p, b"test").unwrap();
            }
            move_items(&db, &paths, Some(id)).unwrap();
        }
        for _ in 0..3 {
            for leaving in [true, false] {
                let start = std::time::Instant::now();
                change(&db, &roots, leaving, false).unwrap();
                println!("112 items leaving={leaving} elapsed={:?}", start.elapsed());
                let tracked = db.tracked().unwrap();
                assert_eq!(tracked.len(), 112);
                for item in tracked {
                    assert_eq!(item.original.exists(), leaving);
                    assert_ne!(item.path.exists(), leaving);
                }
            }
        }
    }

    #[test]
    fn uninstalled_shortcut_is_retired_on_start_refresh_or_exit() {
        for phase in 0..3 {
            let tmp = tempdir().unwrap();
            let desk = tmp.path().join("desktop");
            fs::create_dir(&desk).unwrap();
            let roots = [desk.clone()];
            let db = Storage::open(&tmp.path().join("app")).unwrap();
            let id = create(&db, "AI", 1).unwrap();
            let dir = directory(&db, id).unwrap();
            let icon = desk.join("Qoder CN.lnk");
            let other = desk.join("保留.lnk");
            for p in [&icon, &other] {
                fs::write(p, b"link").unwrap();
            }
            move_items(&db, &[icon.clone(), other.clone()], Some(id)).unwrap();
            let stored = dir.join("Qoder CN.lnk");
            let order = format!("grid.{id}.order");
            db.set(&order, "前.lnk\nQoder CN.lnk\n保留.lnk").unwrap();
            db.favorite(std::slice::from_ref(&stored), true).unwrap();
            if phase == 0 {
                change(&db, &roots, true, false).unwrap();
                fs::remove_file(&icon).unwrap();
                change(&db, &roots, false, false).unwrap();
            } else {
                fs::remove_file(&stored).unwrap();
                if phase == 1 {
                    assert!(prune_missing_links(&db, &roots, &Default::default()).unwrap());
                } else {
                    db.set(EXIT_MODE, "1").unwrap();
                    leave_in(&db, &roots, false).unwrap();
                    assert!(other.exists());
                }
            }
            assert_eq!(db.tracked().unwrap().len(), 1);
            assert_eq!(db.tracked().unwrap()[0].original, other);
            assert!(db.favorites().unwrap().is_empty());
            assert_eq!(db.get(&order).unwrap().unwrap(), "前.lnk\n保留.lnk");
            assert!(!prune_missing_links(&db, &roots, &Default::default()).unwrap());
        }
    }

    #[test]
    fn never_prune_existing_links_incomplete_moves_or_missing_parent_dirs() {
        let tmp = tempdir().unwrap();
        let desk = tmp.path().join("desktop");
        fs::create_dir(&desk).unwrap();
        let db = Storage::open(&tmp.path().join("app")).unwrap();
        let id = create(&db, "工具", 1).unwrap();
        let icon = desk.join("软件.LNK");
        fs::write(&icon, b"broken target").unwrap();
        move_items(&db, std::slice::from_ref(&icon), Some(id)).unwrap();
        let stored = directory(&db, id).unwrap().join("软件.LNK");
        db.mark(&stored, &identity::key(&stored).unwrap(), None, STORED)
            .unwrap();
        let r = db.tracked().unwrap().remove(0);
        assert!(!prune_link(&db, &r).unwrap());
        fs::remove_file(&r.path).unwrap();
        fs::write(&icon, b"replacement").unwrap();
        assert!(!prune_link(&db, &r).unwrap());
        fs::remove_file(&icon).unwrap();
        db.mark(&r.path, r.key.as_deref().unwrap(), None, RETURNING)
            .unwrap();
        assert!(prune_link(&db, &r).is_err());
        assert!(!prune_link(&db, &db.tracked().unwrap()[0]).unwrap());
        db.mark(&r.path, r.key.as_deref().unwrap(), None, STORED)
            .unwrap();
        fs::remove_dir(&desk).unwrap();
        assert!(!prune_link(&db, &r).unwrap());
        assert_eq!(db.tracked().unwrap().len(), 1);
    }

    #[test]
    fn persistent_exit_and_explicit_release_survive_restart() {
        let temp = tempdir().unwrap();
        let desk = temp.path().join("桌面");
        fs::create_dir(&desk).unwrap();
        let roots = vec![desk.clone()];
        let root = temp.path().join("app");
        let db = Storage::open(&root).unwrap();
        let id = create(&db, "保留分组", 0).unwrap();
        let icon = desk.join("测试.lnk");
        let other = temp.path().join("资料.txt");
        for path in [&icon, &other] {
            fs::write(path, b"original").unwrap();
        }
        move_items(&db, &[icon.clone(), other.clone()], Some(id)).unwrap();
        // 模拟旧版退出后升级，仍只接管原件。
        change(&db, &roots, true, false).unwrap();
        assert!(icon.exists());
        change(&db, &roots, false, false).unwrap();
        assert_eq!(mode(&db).unwrap(), SMART);
        db.set(EXIT_MODE, "2").unwrap();
        leave_in(&db, &roots, false).unwrap();
        assert!(!icon.exists() && !other.exists());
        db.set(EXIT_MODE, "1").unwrap();
        leave_in(&db, &roots, false).unwrap();
        assert!(icon.exists() && !other.exists());
        change(&db, &roots, false, false).unwrap();
        db.set(EXIT_MODE, "2").unwrap();
        leave_in(&db, &roots, false).unwrap();
        assert!(!icon.exists() && !other.exists());
        drop(db);
        let db = Storage::open(&root).unwrap();
        change(&db, &roots, false, false).unwrap();
        assert!(db.tracked().unwrap().iter().all(|r| r.path.exists()));
        fs::write(&icon, b"conflict").unwrap();
        assert!(restore_all_in(&db, &roots, false).is_err());
        assert_eq!(fs::read(&icon).unwrap(), b"conflict");
        assert_eq!(fs::read(&other).unwrap(), b"original");
        assert_eq!(db.tracked().unwrap().len(), 1);
        fs::remove_file(&icon).unwrap();
        restore_all_in(&db, &roots, false).unwrap();
        change(&db, &roots, false, false).unwrap();
        assert_eq!(fs::read(&icon).unwrap(), b"original");
        assert!(db.tracked().unwrap().is_empty());
        assert_eq!(db.groups().unwrap().len(), 1);
    }

    #[test]
    fn public_items_share_one_request_even_on_cancel_or_partial_success() {
        for completed in [0, 3, 9] {
            let temp = tempdir().unwrap();
            let public = temp.path().join("公共");
            let personal = temp.path().join("个人");
            fs::create_dir(&public).unwrap();
            fs::create_dir(&personal).unwrap();
            let roots = [public.clone(), personal.clone()];
            let db = Storage::open(&temp.path().join("app")).unwrap();
            let a = create(&db, "办公", 0).unwrap();
            let b = create(&db, "游戏", 1).unwrap();
            for n in 0..10 {
                let icon = if n == 9 { &personal } else { &public }.join(format!("图标{n}.lnk"));
                fs::write(&icon, n.to_string()).unwrap();
                move_items(&db, &[icon], Some(if n % 2 == 0 { a } else { b })).unwrap();
            }
            let mut calls = 0;
            let result = change_with(
                &db,
                &roots,
                true,
                false,
                vec![],
                |path, _| path.parent() == Some(public.as_path()),
                |db, items| {
                    calls += 1;
                    assert_eq!(items.len(), 9);
                    assert_eq!(
                        db.tracked()?
                            .iter()
                            .filter(|r| r.state == RETURNING)
                            .count(),
                        9
                    );
                    for row in items.iter().take(completed) {
                        identity::move_verified(
                            &row.path,
                            &row.original,
                            row.key.as_deref().unwrap(),
                        )?;
                    }
                    if completed < 9 {
                        Err("取消".into())
                    } else {
                        Ok(())
                    }
                },
            );
            assert_eq!(calls, 1);
            assert_eq!(result.is_ok(), completed == 9);
            assert!(personal.join("图标9.lnk").is_file());
            let records = db.tracked().unwrap();
            assert_eq!(
                records.iter().filter(|r| r.state == ON_DESKTOP).count(),
                completed + 1
            );
            for r in records {
                assert_eq!(r.original.is_file(), r.state == ON_DESKTOP);
                assert_eq!(r.path.is_file(), r.state == STORED);
            }
            change(&db, &roots, false, false).unwrap();
            assert!(
                db.tracked()
                    .unwrap()
                    .iter()
                    .all(|r| r.state == STORED && r.path.exists())
            );
        }
    }

    #[test]
    fn repeated_sessions_preserve_exact_membership_and_manual_restore_opts_out() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("app");
        let user = tmp.path().join("个人桌面");
        let public = tmp.path().join("公共桌面");
        let roots = [user.clone(), public.clone()];
        fs::create_dir(&user).unwrap();
        fs::create_dir(&public).unwrap();
        let first = user.join("工具.lnk");
        let other = user.join("不应收纳.txt");
        let second = public.join("资料");
        let extra = tmp.path().join("外部文档.txt");
        fs::write(&first, "link").unwrap();
        fs::write(&other, "unrelated").unwrap();
        fs::write(&extra, "extra").unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(second.join("文档"), "content").unwrap();
        let db = Storage::open(&root).unwrap();
        let a = create(&db, "办公", 0).unwrap();
        let b = create(&db, "创意", 3).unwrap();
        move_items(
            &db,
            &[first.clone(), second.clone(), extra.clone()],
            Some(a),
        )
        .unwrap();
        let bin = directory(&db, a).unwrap();
        let icon = bin.join("工具.lnk");
        db.favorite(std::slice::from_ref(&icon), true).unwrap();
        // 模拟从旧版升级。旧记录无身份，必须从原收纳格子核对。
        change(&db, &roots, false, false).unwrap();
        assert!(!first.exists());
        assert!(
            db.tracked()
                .unwrap()
                .iter()
                .filter(|r| r.original != extra)
                .all(|r| r.key.is_some())
        );
        change(&db, &roots, true, false).unwrap();
        assert!(first.is_file() && second.is_dir() && !icon.exists());
        assert!(bin.join("外部文档.txt").exists() && !extra.exists());
        assert_eq!(fs::read_to_string(second.join("文档")).unwrap(), "content");
        drop(db);
        let db = Storage::open(&root).unwrap();
        change(&db, &roots, false, false).unwrap();
        assert!(!first.exists() && !second.exists() && icon.exists());
        assert!(db.favorites().unwrap().contains(&icon));
        assert!(other.exists());
        move_items(&db, &[icon], Some(b)).unwrap();
        let new_bin = directory(&db, b).unwrap();
        change(&db, &roots, true, false).unwrap();
        assert!(first.exists());
        change(&db, &roots, false, false).unwrap();
        let new_icon = new_bin.join("工具.lnk");
        assert!(new_icon.is_file() && db.favorites().unwrap().contains(&new_icon));
        move_items(&db, &[new_icon], None).unwrap();
        change(&db, &roots, true, false).unwrap();
        change(&db, &roots, false, false).unwrap();
        assert!(first.exists() && other.exists());
        assert!(db.tracked().unwrap().iter().all(|r| r.original != first));
    }

    #[test]
    fn batch_rollback_and_recovery_cover_partial_renames() {
        let tmp = tempdir().unwrap();
        let desk = tmp.path().join("desktop");
        fs::create_dir(&desk).unwrap();
        let db = Storage::open(&tmp.path().join("data")).unwrap();
        let id = create(&db, "test", 0).unwrap();
        let paths = [desk.join("one.lnk"), desk.join("two.lnk")];
        for p in &paths {
            fs::write(p, b"fixture").unwrap();
        }
        move_items(&db, &paths, Some(id)).unwrap();
        let mut rows = db.tracked().unwrap();
        for row in &mut rows {
            // The simulated desktop is a temporary folder. Supply the same identity
            // that collection records on an actual Windows desktop.
            row.key = Some(identity::key(&row.path).unwrap());
            row.state = RETURNING;
        }
        let mut invalid = rows.clone();
        invalid[1].path = desk.join("untracked");
        assert!(db.mark_batch(&invalid).is_err());
        assert!(db.tracked().unwrap().iter().all(|r| r.state == STORED));
        db.mark_batch(&rows).unwrap();
        fs::rename(&rows[0].path, &rows[0].original).unwrap();
        drop(db);
        let db = Storage::open(&tmp.path().join("data")).unwrap();
        change(&db, &[desk], false, false).unwrap();
        for row in db.tracked().unwrap() {
            assert_eq!(row.state, STORED);
            assert!(!row.original.exists());
            assert_eq!(fs::read(row.path).unwrap(), b"fixture");
        }
    }

    #[test]
    fn never_takes_replacement_or_overwrites_desktop_conflict() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("app");
        let db = Storage::open(&root).unwrap();
        let roots = [tmp.path().to_path_buf()];
        let icon = tmp.path().join("工具.lnk");
        let elsewhere = tmp.path().join("另存.lnk");
        fs::write(&icon, "original").unwrap();
        let id = create(&db, "常用", 1).unwrap();
        move_items(&db, std::slice::from_ref(&icon), Some(id)).unwrap();
        let stored = directory(&db, id).unwrap().join("工具.lnk");
        fs::write(&icon, "other").unwrap();
        assert!(change(&db, &roots, true, false).is_err());
        assert_eq!(fs::read_to_string(&stored).unwrap(), "original");
        assert_eq!(fs::read_to_string(&icon).unwrap(), "other");
        fs::remove_file(&icon).unwrap();
        change(&db, &roots, true, false).unwrap();
        fs::rename(&icon, &elsewhere).unwrap();
        fs::write(&icon, "original").unwrap();
        change(&db, &roots, false, false).unwrap();
        assert!(icon.is_file() && elsewhere.is_file() && !stored.exists());
        assert!(db.tracked().unwrap().is_empty());
    }

    #[test]
    fn recovery_completes_both_phases_by_id_and_preserves_coordinates() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("app");
        let db = Storage::open(&root).unwrap();
        let roots = [tmp.path().to_path_buf()];
        let icon = tmp.path().join("笔记.txt");
        fs::write(&icon, "笔记").unwrap();
        let id = create(&db, "常用", 1).unwrap();
        let stored = directory(&db, id).unwrap().join("笔记.txt");
        let key = identity::key(&icon).unwrap();
        db.begin_tracked_move(&icon, &stored, Some(&icon), Some(&key), Some((78, 244)))
            .unwrap();
        identity::move_verified(&icon, &stored, &key).unwrap();
        collection::recover(&db).unwrap();
        db.mark(&stored, &key, None, RETURNING).unwrap();
        identity::move_verified(&stored, &icon, &key).unwrap();
        change(&db, &roots, false, false).unwrap();
        assert!(stored.exists() && !icon.exists());
        db.mark(&stored, &key, None, COLLECTING).unwrap();
        change(&db, &roots, true, false).unwrap();
        assert!(icon.exists() && !stored.exists());
        let tracked = db.tracked().unwrap();
        assert_eq!(tracked[0].position, Some((78, 244)));
        assert_eq!(tracked[0].state, ON_DESKTOP);
    }
}

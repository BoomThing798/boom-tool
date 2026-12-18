//! 默认永久收纳，可选退出时临时归还桌面。始终只遍历用户收纳过的记录。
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
type Position = (i32, i32);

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

fn switch_one(
    db: &Storage,
    r: &Tracked,
    leaving: bool,
    with_shell: bool,
    positions: &mut Vec<(PathBuf, Position)>,
    batch: &mut Vec<Tracked>,
    protected: impl Fn(&Path, bool) -> bool,
) -> Outcome {
    if prune_link(db, r)? {
        return Ok(());
    }
    if !collection::managed(db, &r.path)? {
        return Err("原收纳格子已不存在".into());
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
    let (from, to, staging, done) = match (leaving, state) {
        (true, STORED) => (&r.path, &r.original, RETURNING, ON_DESKTOP),
        (false, ON_DESKTOP) => (&r.original, &r.path, COLLECTING, STORED),
        _ => return Ok(()),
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
        return Ok(());
    }
    if present(to)? {
        return Err(format!("目标已存在，未覆盖。原件仍在 {}", from.display()));
    }
    if !leaving
        && let Some(parent) = from.parent()
        && !desktop_position::is_public(parent)
    {
        identity::can_return(parent, from.is_dir())
            .map_err(|e| format!("无法写回该目录，原件已留在桌面。{e}"))?;
    }
    let position = if !leaving && with_shell {
        desktop_position::capture(from)
    } else {
        None
    };
    db.mark(&r.path, &key, position, staging)?;
    if leaving && protected(to, from.is_dir()) {
        batch.push(Tracked {
            key: Some(key),
            state: RETURNING,
            ..r.clone()
        });
        return Ok(());
    }
    // 不根据路径二次打开要移动的原件，句柄校验与改名由同一次打开完成。
    let moved = identity::move_verified(from, to, &key);
    if let Err(e) = moved {
        if identity::key(from).as_deref() == Ok(key.as_str()) {
            db.mark(&r.path, &key, None, state)?;
        }
        return Err(e);
    }
    db.mark(&r.path, &key, None, done)?;
    if leaving && let Some(position) = r.position {
        positions.push((to.clone(), position));
    }
    Ok(())
}

fn change(db: &Storage, roots: &[PathBuf], leaving: bool, with_shell: bool) -> Outcome {
    change_with(
        db,
        roots,
        leaving,
        with_shell,
        |path, is_dir| with_shell && crate::public_restore::protected(path, is_dir),
        crate::public_restore::move_batch,
    )
}

fn change_with(
    db: &Storage,
    roots: &[PathBuf],
    leaving: bool,
    with_shell: bool,
    protected: impl Fn(&Path, bool) -> bool,
    perform: impl FnOnce(&Storage, &[Tracked]) -> Outcome,
) -> Outcome {
    let mut errors = vec![];
    let mut positions = vec![];
    let mut batch = vec![];
    for r in db.tracked()? {
        if !is_desktop_item(roots, &r.original) {
            continue;
        }
        if let Err(e) = switch_one(
            db,
            &r,
            leaving,
            with_shell,
            &mut positions,
            &mut batch,
            &protected,
        ) {
            errors.push(format!("{}　{e}", r.original.display()));
        }
    }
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

pub fn enter(db: &Storage) -> Outcome {
    collection::recover(db)?;
    change(db, &desktop_position::roots(), false, true)
}

pub const RESTORE_ON_EXIT: &str = "restore-on-exit";

pub fn leave(db: &Storage) -> Outcome {
    leave_in(db, &desktop_position::roots(), true)
}

fn leave_in(db: &Storage, roots: &[PathBuf], with_shell: bool) -> Outcome {
    if db.get(RESTORE_ON_EXIT)?.as_deref() != Some("1") {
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
                    db.set(RESTORE_ON_EXIT, "1").unwrap();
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
        assert_eq!(db.get(RESTORE_ON_EXIT).unwrap(), None);
        leave_in(&db, &roots, false).unwrap();
        assert!(!icon.exists() && !other.exists());
        db.set(RESTORE_ON_EXIT, "1").unwrap();
        leave_in(&db, &roots, false).unwrap();
        assert!(icon.exists() && !other.exists());
        change(&db, &roots, false, false).unwrap();
        db.set(RESTORE_ON_EXIT, "0").unwrap();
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

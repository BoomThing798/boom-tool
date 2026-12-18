//! 每个收纳格子使用独立目录。先记下移动意图，再做文件操作，最后提交来源和收藏。
use crate::{desktop, desktop_position, identity, relocate, session, storage::Storage};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn plain_directory(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("无法读取收纳目录 {}（{e}）", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(format!(
                "收纳目录不能使用目录联接或符号链接（{}）",
                path.display()
            ));
        }
    }
    if !meta.is_dir() {
        return Err(format!("收纳目录不可用（{}）", path.display()));
    }
    Ok(())
}

/// 只保存相对目录名。显示名称变更不影响目录以及曾经记录的原路径。
pub fn directory(db: &Storage, id: i64) -> Result<PathBuf, String> {
    let group = db
        .groups()?
        .into_iter()
        .find(|g| g.id == id)
        .ok_or("格子已经不存在")?;
    for_group(db, &group)
}

pub fn for_group(db: &Storage, group: &crate::storage::Group) -> Result<PathBuf, String> {
    let id = group.id;
    if group.mapped {
        return Err("映射格子只显示原目录，请拖入收纳格子".into());
    }
    let root = db.root().join("收纳");
    let key = format!("collection/{id}");
    if let Some(name) = db.get(&key)? {
        if Path::new(&name).file_name() != Some(name.as_ref())
            || !name.starts_with(&format!("{id}_"))
        {
            return Err("收纳目录配置无效".into());
        }
        let path = root.join(name);
        if !exists(&root)? {
            fs::create_dir(&root).map_err(|e| format!("无法重建收纳目录（{e}）"))?;
        }
        plain_directory(&root)?;
        if !exists(&path)? {
            fs::create_dir(&path).map_err(|e| format!("无法重建收纳格子目录（{e}）"))?;
        }
        plain_directory(&path)?;
        return Ok(path);
    }
    fs::create_dir_all(&root).map_err(|e| format!("无法创建收纳目录（{e}）"))?;
    plain_directory(&root)?;
    let name = format!("{id}_{}", group.name);
    if Path::new(&name).file_name() != Some(name.as_ref()) {
        return Err("格子名称无法用作文件夹名称".into());
    }
    let path = root.join(&name);
    // 同名的遗留目录也不能自动接管。
    fs::create_dir(&path).map_err(|e| format!("无法新建收纳文件夹 {}（{e}）", path.display()))?;
    if let Err(e) = db.set(&key, &name) {
        let _ = fs::remove_dir(&path);
        return Err(e);
    }
    Ok(path)
}

pub fn create(db: &Storage, name: &str, tone: i32) -> Result<i64, String> {
    let id = db.create_group(name, tone)?;
    if let Err(e) = directory(db, id) {
        db.delete_group(id)?;
        return Err(e);
    }
    Ok(id)
}

pub fn remove(db: &Storage, id: i64) -> Result<(), String> {
    if db.get(&format!("directory/{id}"))?.is_some() {
        return db.delete_group(id);
    }
    let dir = directory(db, id)?;
    // 包括隐藏文件和读取失败的项目。绝不递归删除收纳内容。
    if fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .next()
        .is_some()
    {
        return Err(format!(
            "这个格子里还有文件。请先将图标移回原位置、移入其他格子，或打开收纳文件夹检查内容。\n{}",
            dir.display()
        ));
    }
    // 已临时还原但因冲突无法重新收纳的记录，也随用户主动删除空格子解除。
    for record in db.tracked()? {
        if record.path.parent() == Some(dir.as_path()) {
            db.forget(&record.path)?;
        }
    }
    db.delete_group(id)?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法检查路径 {}（{e}）", path.display())),
    }
}

/// 重启只核对文件位置并补记数据库，不重放移动。
pub fn recover(db: &Storage) -> Result<(), String> {
    for (from, to) in db.pending_moves()? {
        match (exists(&from)?, exists(&to)?) {
            (false, true) => {
                if let Some(key) = db.pending_key(&from)?
                    && identity::key(&to)? != key
                {
                    return Err(format!(
                        "待恢复的文件身份不同，已保留现场。\n{}",
                        to.display()
                    ));
                }
                db.finish_move(&from)?
            }
            (true, false) => db.cancel_move(&from)?,
            _ => {
                return Err(format!(
                    "上次移动的结果需要核对。已保留现状，请检查这两个位置。\n{}\n{}",
                    from.display(),
                    to.display()
                ));
            }
        }
    }
    Ok(())
}

fn transfer(db: &Storage, from: &Path, to: &Path, origin: Option<&Path>) -> Result<(), String> {
    let desktop = origin.is_some_and(session::desktop_item);
    let protected = origin.is_none() && crate::public_restore::protected(to, from.is_dir());
    let key = if protected {
        Some(
            db.tracked()?
                .into_iter()
                .find(|r| r.path == from)
                .and_then(|r| r.key)
                .ok_or("缺少原件身份，无法申请公共桌面写回权限")?,
        )
    } else if desktop {
        Some(identity::key(from)?)
    } else {
        None
    };
    let position = if desktop && origin == Some(from) {
        desktop_position::capture(from)
    } else {
        None
    };
    db.begin_tracked_move(from, to, origin, key.as_deref(), position)?;
    let moved = match &key {
        Some(key) if protected => crate::public_restore::move_back(db, from, to, key),
        Some(key) => identity::move_verified(from, to, key),
        None => relocate::move_exact(from, to),
    };
    if let Err(e) = moved {
        if exists(from)? {
            db.cancel_move(from)?;
        }
        return Err(e);
    }
    db.finish_move(from).map_err(|e| {
        format!(
            "项目已移动到 {}。原路径记录尚未提交，请重启核对。\n{e}",
            to.display()
        )
    })
}

/// 只允许从收纳格子内部发起还原或跨格移动，映射目录始终只读。
pub fn managed(db: &Storage, path: &Path) -> Result<bool, String> {
    let Some(dir) = path.parent() else {
        return Ok(false);
    };
    if dir.parent() != Some(db.root().join("收纳").as_path()) {
        return Ok(false);
    }
    let Some(id) = dir
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split_once('_'))
        .and_then(|(s, _)| s.parse::<i64>().ok())
    else {
        return Ok(false);
    };
    Ok(dir == directory(db, id)?)
}

fn collect_one(db: &Storage, from: &Path, dir: &Path) -> Result<bool, String> {
    Ok(collect_path(db, from, dir)?.is_some())
}

pub fn move_to_tab(db: &Storage, from: &Path, id: i64) -> Result<PathBuf, String> {
    let dir = directory(db, id)?;
    collect_path(db, from, &dir)?.ok_or_else(|| "图标已在该标签".into())
}

fn collect_path(db: &Storage, from: &Path, dir: &Path) -> Result<Option<PathBuf>, String> {
    if from.parent() == Some(dir) {
        return Ok(None);
    }
    let name = from.file_name().ok_or("无法移动根目录")?;
    if !from.is_absolute()
        || from
            .components()
            .any(|p| matches!(p, std::path::Component::ParentDir))
    {
        return Err("无效的拖放路径".into());
    }
    if !desktop::visible(from)? {
        return Err("无法收纳隐藏文件或系统文件".into());
    }
    let parent = from
        .parent()
        .ok_or("没有来源目录")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let root = db.root().canonicalize().map_err(|e| e.to_string())?;
    let inside = managed(db, from)?;
    if !inside && parent.starts_with(&root) {
        return Err("不能收纳应用配置或收纳目录本身".into());
    }
    if !inside && session::desktop_item(from) {
        // 公共桌面可允许移出而禁止写回。先核对还原条件，失败就让原件留在桌面。
        let parent = from.parent().ok_or("没有来源目录")?;
        if !desktop_position::is_public(parent)
            && let Err(e) = identity::can_return(parent, from.is_dir())
        {
            return Err(format!("无法保证能写回这个桌面，已保留原件。\n{e}"));
        }
    }
    let original = if inside {
        db.origin(from)?
            .ok_or("此项目没有原位置记录，请在资源管理器中移动")?
    } else {
        from.to_path_buf()
    };
    let to = relocate::destination(from, dir, name)?;
    transfer(db, from, &to, Some(&original))?;
    Ok(Some(to))
}

fn restore_one(db: &Storage, from: &Path) -> Result<bool, String> {
    release(db, from, None)
}

pub fn drop_to_desktop(db: &Storage, from: &Path, position: (i32, i32)) -> Result<usize, String> {
    let desktop = desktop_position::personal().ok_or("找不到个人桌面")?;
    release(db, from, Some((&desktop, position))).map(usize::from)
}

fn release(
    db: &Storage,
    from: &Path,
    desktop: Option<(&Path, (i32, i32))>,
) -> Result<bool, String> {
    if !managed(db, from)? {
        return Err("映射的文件仍在原位置".into());
    }
    let origin = db
        .origin(from)?
        .ok_or("未找到原位置记录，请用资源管理器移出此项目")?;
    let parent = if let Some((folder, _)) = desktop
        && !session::desktop_item(&origin)
    {
        Some(folder)
    } else {
        origin.parent()
    };
    let parent = parent.filter(|p| p.is_dir()).ok_or_else(|| {
        format!(
            "原文件夹已不可用，请打开收纳文件夹手动移出。\n{}",
            origin.display()
        )
    })?;
    let to = relocate::destination(from, parent, origin.file_name().ok_or("没有原文件名")?)?;
    let position = if let Some((_, point)) = desktop {
        Some(point)
    } else if to == origin && session::desktop_item(&origin) {
        db.tracked()?
            .into_iter()
            .find(|r| r.path == from)
            .and_then(|r| r.position)
    } else {
        None
    };
    transfer(db, from, &to, None)?;
    if let Some(pos) = position {
        desktop_position::restore(&[(to, pos)]);
    }
    Ok(true)
}

pub fn collect_checked(
    db: &Storage,
    items: Vec<(PathBuf, String)>,
    id: i64,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let dir = directory(db, id)?;
    let total = items.len();
    let mut moved_paths = Vec::with_capacity(total);
    for (count, (path, key)) in items.into_iter().enumerate() {
        let moved = identity::key(&path).and_then(|current| {
            if current != key {
                return Err("文件已被替换，保留现状".into());
            }
            collect_path(db, &path, &dir)
        });
        match moved {
            Ok(Some(to)) => moved_paths.push((path, to)),
            Ok(None) => return Err(format!("已移动 {count} / {total} 项，图标已在格子中")),
            Err(e) => {
                return Err(format!(
                    "已移动 {count} / {total} 项，操作已停止。\n{}\n{e}",
                    path.display()
                ));
            }
        }
    }
    Ok(moved_paths)
}

pub fn move_items(db: &Storage, items: &[PathBuf], target: Option<i64>) -> Result<usize, String> {
    let dir = target.map(|id| directory(db, id)).transpose()?;
    let mut count = 0;
    for from in items {
        let result = match &dir {
            Some(dir) => collect_one(db, from, dir),
            None => restore_one(db, from),
        };
        match result {
            Ok(true) => count += 1,
            Ok(false) => {}
            Err(e) => {
                return Err(format!(
                    "已移动 {count} / {} 项，操作已停止。\n{}\n{e}",
                    items.len(),
                    from.display()
                ));
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dragging_out_releases_original_without_overwriting_existing_desktop_file() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(&tmp.path().join("app")).unwrap();
        let desk = tmp.path().join("测试桌面");
        fs::create_dir(&desk).unwrap();
        let id = create(&db, "测试", 0).unwrap();
        let from = tmp.path().join("文档.txt");
        fs::write(&from, "original").unwrap();
        fs::write(desk.join("文档.txt"), "existing").unwrap();
        move_items(&db, &[from], Some(id)).unwrap();
        let stored = directory(&db, id).unwrap().join("文档.txt");
        release(&db, &stored, Some((&desk, (0, 0)))).unwrap();
        assert!(!stored.exists() && db.origin(&stored).unwrap().is_none());
        assert_eq!(
            fs::read_to_string(desk.join("文档.txt")).unwrap(),
            "existing"
        );
        assert_eq!(fs::read_dir(&desk).unwrap().count(), 2);
    }

    #[test]
    fn queued_drop_does_not_take_a_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let db = Storage::open(&temp.path().join("db")).unwrap();
        let id = create(&db, "常用", 0).unwrap();
        let path = temp.path().join("原件.txt");
        fs::write(&path, "old").unwrap();
        let key = identity::key(&path).unwrap();
        fs::rename(&path, temp.path().join("moved.txt")).unwrap();
        fs::write(&path, "new").unwrap();
        assert!(collect_checked(&db, vec![(path.clone(), key)], id).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(db.pending_moves().unwrap().is_empty());
    }

    #[test]
    fn only_user_selected_items_are_moved_and_restore_survives_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("data");
        let desktop = tmp.path().join("桌面");
        let folder = desktop.join("资料");
        let target = desktop.join("另一个文件.txt");
        let link = desktop.join("快捷方式.lnk");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("内容.txt"), "原文").unwrap();
        fs::write(&link, "link").unwrap();
        fs::write(&target, "保留").unwrap();
        let db = Storage::open(&home).unwrap();
        let a = create(&db, "常用", 1).unwrap();
        let b = create(&db, "开发", 2).unwrap();
        assert!(link.is_file() && folder.is_dir());
        assert_eq!(
            move_items(&db, &[link.clone(), folder.clone()], Some(a)),
            Ok(2)
        );
        assert!(!link.exists() && !folder.exists());
        assert!(remove(&db, a).is_err());
        let first = directory(&db, a).unwrap();
        let entry = first.join("快捷方式.lnk");
        db.favorite(std::slice::from_ref(&entry), true).unwrap();
        assert_eq!(move_items(&db, &[entry], Some(b)), Ok(1));
        let second = directory(&db, b).unwrap();
        db.edit_group(b, "开发工具", 4).unwrap();
        drop(db);
        let db = Storage::open(&home).unwrap();
        assert_eq!(second, directory(&db, b).unwrap());
        let entry = second.join("快捷方式.lnk");
        assert!(db.favorites().unwrap().contains(&entry));
        assert_eq!(db.origin(&entry).unwrap(), Some(link.clone()));
        fs::write(&link, "新文件").unwrap();
        assert_eq!(move_items(&db, &[entry, first.join("资料")], None), Ok(2));
        assert_eq!(fs::read_to_string(&link).unwrap(), "新文件");
        assert_eq!(
            fs::read_to_string(desktop.join("快捷方式 (2).lnk")).unwrap(),
            "link"
        );
        assert_eq!(fs::read_to_string(folder.join("内容.txt")).unwrap(), "原文");
        assert_eq!(fs::read_to_string(target).unwrap(), "保留");
        assert!(db.favorites().unwrap().is_empty());
        remove(&db, a).unwrap();
        remove(&db, b).unwrap();
        assert!(db.groups().unwrap().is_empty());
    }

    #[test]
    fn interrupted_move_reconciles_once_without_ever_replaying_file_operations() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("state");
        let db = Storage::open(&home).unwrap();
        let id = create(&db, "测试", 2).unwrap();
        let from = tmp.path().join("笔记.txt");
        let to = directory(&db, id).unwrap().join("笔记.txt");
        fs::write(&from, "笔记").unwrap();
        db.begin_move(&from, &to, Some(&from)).unwrap();
        recover(&db).unwrap();
        assert!(from.exists() && !to.exists());
        assert!(db.pending_moves().unwrap().is_empty());
        db.begin_move(&from, &to, Some(&from)).unwrap();
        relocate::move_exact(&from, &to).unwrap();
        drop(db);
        let db = Storage::open(&home).unwrap();
        recover(&db).unwrap();
        assert_eq!(db.origin(&to).unwrap(), Some(from.clone()));
        assert!(to.exists() && !from.exists());
        db.begin_move(&to, &from, None).unwrap();
        fs::write(&from, "保留").unwrap();
        assert!(recover(&db).is_err());
        assert_eq!(fs::read_to_string(to).unwrap(), "笔记");
        assert_eq!(fs::read_to_string(from).unwrap(), "保留");
    }

    #[test]
    fn rejects_writes_to_mappings_and_protects_the_database_and_untracked_items() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("state");
        let db = Storage::open(&home).unwrap();
        let map = tmp.path().join("映射");
        fs::create_dir(&map).unwrap();
        let a = crate::sources::map_folder(&db, &map).unwrap();
        let b = create(&db, "工作", 2).unwrap();
        let file = tmp.path().join("记录.txt");
        fs::write(&file, "原文").unwrap();
        assert!(move_items(&db, std::slice::from_ref(&file), Some(a)).is_err());
        assert!(file.is_file());
        assert!(move_items(&db, &[home.join("library.db")], Some(b)).is_err());
        let untracked = directory(&db, b).unwrap().join("手动放入.txt");
        fs::write(&untracked, "原文").unwrap();
        assert!(move_items(&db, std::slice::from_ref(&untracked), None).is_err());
        assert!(remove(&db, b).is_err());
        remove(&db, a).unwrap();
        assert!(map.is_dir() && untracked.is_file());
    }
}

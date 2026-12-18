//! 枚举已创建的格子，不探测个人或公共桌面。
use crate::{
    collection,
    desktop::{self, Entry},
    storage::{Group, Storage},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub type Mappings = HashMap<PathBuf, i64>;

pub fn mapped_path(db: &Storage, id: i64) -> Result<Option<PathBuf>, String> {
    Ok(db.get(&format!("directory/{id}"))?.map(PathBuf::from))
}

pub fn entries(db: &Storage, groups: &[Group]) -> Result<(Vec<Entry>, Mappings), String> {
    let mut entries = vec![];
    let mut mapped = Mappings::new();
    for g in groups {
        let dir = if g.mapped {
            let Some(path) = mapped_path(db, g.id)? else {
                continue;
            };
            path
        } else {
            // 单个收纳目录权限失效时，其余格子仍可使用。主动打开或移入时显示详细错误。
            let Ok(path) = collection::for_group(db, g) else {
                continue;
            };
            path
        };
        if let Ok(files) = desktop::scan(&dir) {
            for file in files {
                if mapped.insert(file.path.clone(), g.id).is_none() {
                    entries.push(file)
                }
            }
        }
    }
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.path.clone()));
    Ok((entries, mapped))
}

pub fn map_folder(db: &Storage, dir: &Path) -> Result<i64, String> {
    if !dir.is_dir() || !dir.is_absolute() {
        return Err("请选择有效的本地文件夹".into());
    }
    let resolved = dir.canonicalize().map_err(|e| e.to_string())?;
    if resolved.starts_with(db.root().canonicalize().map_err(|e| e.to_string())?) {
        return Err("不能映射应用自己的数据目录或收纳目录".into());
    }
    let path = dir.to_str().ok_or("无法保存该路径")?;
    let groups = db.groups()?;
    for g in &groups {
        if mapped_path(db, g.id)?.as_deref() == Some(dir) {
            return Ok(g.id);
        }
    }
    let raw = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("映射文件夹");
    let base: String = raw.chars().take(13).collect();
    let mut name = base.clone();
    let mut n = 2;
    while groups
        .iter()
        .any(|g| g.name.to_lowercase() == name.to_lowercase())
    {
        name = format!("{base} {n}");
        n += 1;
    }
    let id = db.create_group(&name, 1)?;
    if let Err(e) = db.set(&format!("directory/{id}"), path) {
        let _ = db.delete_group(id);
        return Err(e);
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping_is_read_only_and_follows_changes() {
        let temp = tempfile::tempdir().unwrap();
        let desktop = temp.path().join("桌面");
        let source = temp.path().join("已有资料");
        std::fs::create_dir(&desktop).unwrap();
        std::fs::create_dir(&source).unwrap();
        std::fs::write(desktop.join("未收纳.txt"), "留在桌面").unwrap();
        let db = Storage::open(&temp.path().join("app")).unwrap();
        let id = map_folder(&db, &source).unwrap();
        assert_eq!(map_folder(&db, &source).unwrap(), id);
        let scan = || entries(&db, &db.groups().unwrap()).unwrap();
        assert_eq!(scan().0.len(), 0);
        let file = source.join("子文件.doc");
        std::fs::write(&file, "原内容").unwrap();
        let (items, mapping) = scan();
        assert_eq!(items.len(), 1);
        assert_eq!(mapping[&file], id);
        db.delete_group(id).unwrap();
        assert!(scan().0.is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "原内容");
        assert_eq!(
            std::fs::read_to_string(desktop.join("未收纳.txt")).unwrap(),
            "留在桌面"
        );
    }
}

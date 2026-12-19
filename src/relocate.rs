//! 格子与桌面之间的真实移动。只操作所选目录项，不解析 .lnk 或 .url 的目标。
use std::{
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::ERROR_NOT_SAME_DEVICE,
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    },
};

pub(crate) fn valid_name(name: &OsStr) -> Result<&str, String> {
    let name = name.to_str().ok_or("文件名无法保存为 UTF-8")?;
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s));
    if device
        || name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| c < ' ' || r#"\/:*?"<>|"#.contains(c))
    {
        return Err(format!("无效的文件名「{name}」"));
    }
    Ok(name)
}

pub(crate) fn check_path(path: &Path) -> Result<(), String> {
    let text = path.to_str().ok_or("无法保存此路径")?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("需要完整的 Windows 路径".into());
    };
    if !path.is_absolute()
        || text.contains('\0')
        || text
            .split(['\\', '/'])
            .any(|part| matches!(part, "." | ".."))
        || !matches!(
            prefix.kind(),
            Prefix::Disk(_)
                | Prefix::VerbatimDisk(_)
                | Prefix::UNC(_, _)
                | Prefix::VerbatimUNC(_, _)
        )
    {
        return Err(format!("无效的路径 {}", path.display()));
    }
    Ok(())
}

fn resolved(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|e| format!("无法访问 {}（{e}）", path.display()))
}

// 只解析父目录，保留源项目本身的文件名。目录比较时统一长短路径和盘符大小写。
fn inspect(source: &Path, directory: &Path) -> Result<(PathBuf, PathBuf, bool), String> {
    check_path(source)?;
    check_path(directory)?;
    let name = valid_name(source.file_name().ok_or("不能移动磁盘根目录")?)?;
    let parent = resolved(source.parent().ok_or("找不到原目录")?)?;
    let source = parent.join(name);
    let original = fs::symlink_metadata(&source)
        .map_err(|e| format!("无法读取原项目 {}（{e}）", source.display()))?;
    let folder = fs::symlink_metadata(directory)
        .map_err(|e| format!("无法读取目标目录 {}（{e}）", directory.display()))?;
    if (original.file_attributes() | folder.file_attributes()) & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("为保护数据，暂不支持移动重解析点或将项目移入重解析点".into());
    }
    if !folder.is_dir() || !(original.is_dir() || original.is_file()) {
        return Err("请选择普通文件或文件夹，并指定已存在的目标文件夹".into());
    }
    let directory = resolved(directory)?;
    let key = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let dir_key = key(&directory);
    if dir_key == key(&parent) {
        return Err("项目已在目标文件夹内".into());
    }
    if original.is_dir() && dir_key.starts_with(key(&resolved(&source)?)) {
        return Err("不能把文件夹移入其自身或子目录".into());
    }
    Ok((source, directory, original.is_dir()))
}

fn occupied(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法检查 {}（{e}）", path.display())),
    }
}

/// 只规划文件名，不写入磁盘。返回调用方传入的目录格式，供数据库及 Shell 使用。
pub fn destination(
    source: &Path,
    directory: &Path,
    preferred_name: &OsStr,
) -> Result<PathBuf, String> {
    let name = valid_name(preferred_name)?;
    let (_, target, is_dir) = inspect(source, directory)?;
    if !occupied(&target.join(name))? {
        return Ok(directory.join(name));
    }
    let split = if is_dir {
        name.len()
    } else {
        Path::new(name).file_stem().ok_or("文件名为空")?.len()
    };
    let (stem, extension) = name.split_at(split);
    for n in 2..=u32::MAX {
        let suffix = format!(" ({n}){extension}");
        let keep = 255usize.saturating_sub(suffix.encode_utf16().count());
        let mut base = stem;
        while base.encode_utf16().count() > keep {
            base = &base[..base.char_indices().next_back().unwrap().0];
        }
        if base.is_empty() {
            return Err("文件名过长，无法安全添加重名编号".into());
        }
        let candidate = format!("{base}{suffix}");
        if !occupied(&target.join(&candidate))? {
            return Ok(directory.join(candidate));
        }
    }
    Err("没有可用的目标文件名".into())
}

/// 执行时重新检查并禁止覆盖。跨盘复制和源删除完全交给 Windows，不另行清理用户文件。
pub fn move_exact(source: &Path, destination: &Path) -> Result<(), String> {
    check_path(destination)?;
    let name = valid_name(destination.file_name().ok_or("缺少目标文件名")?)?;
    let (from, directory, is_dir) = inspect(source, destination.parent().ok_or("缺少目标目录")?)?;
    let to = directory.join(name);
    if occupied(&to)? {
        return Err(format!("目标已存在，未覆盖 {}", destination.display()));
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let src = wide(&from);
    let dst = wide(&to);
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if !is_dir {
        flags |= MOVEFILE_COPY_ALLOWED;
    }
    // 两条路径都已校验为绝对路径并以 NUL 结尾。即使检查后目标刚被创建也禁止覆盖。
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), flags) } == 0 {
        let e = io::Error::last_os_error();
        if is_dir
            && (e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE as i32)
                || from.components().next() != to.components().next())
        {
            return Err("文件夹暂不支持跨盘移动，请选择同一磁盘上的格子".into());
        }
        return Err(format!(
            "无法移动 {} 到 {}（{e}）",
            source.display(),
            destination.display()
        ));
    }
    // MOVEFILE_COPY_ALLOWED 在跨盘复制成功、源删除失败时也可能返回成功。
    if !occupied(&to)? {
        return Err(format!(
            "无法确认移动结果，请检查 {}",
            destination.display()
        ));
    }
    if occupied(&from)? {
        return Err(format!(
            "原位置仍有同名项目，已保留两份，请检查 {} 和 {}",
            source.display(),
            destination.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn shortcut_round_trip_keeps_the_original_and_all_conflicting_names() {
        let root = tempdir().unwrap();
        let desktop = root.path().join("桌面");
        let box_dir = root.path().join("办公");
        fs::create_dir(&desktop).unwrap();
        fs::create_dir(&box_dir).unwrap();
        let src = desktop.join("应用.lnk");
        let name = src.file_name().unwrap();
        fs::write(&src, b"shortcut").unwrap();
        fs::write(box_dir.join(name), b"other").unwrap();
        fs::write(box_dir.join("应用 (2).lnk"), b"old").unwrap();
        let dst = destination(&src, &box_dir, name).unwrap();
        assert_eq!(dst, box_dir.join("应用 (3).lnk"));
        move_exact(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"shortcut");
        assert!(destination(&dst, &box_dir, name).is_err());
        let back = destination(&dst, &desktop, name).unwrap();
        move_exact(&dst, &back).unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"shortcut");
        assert!(!dst.exists());
        assert_eq!(fs::read(box_dir.join(name)).unwrap(), b"other");
        assert_eq!(fs::read(box_dir.join("应用 (2).lnk")).unwrap(), b"old");
    }

    #[test]
    fn refuses_overwrite_after_planning_and_unsafe_names() {
        let root = tempdir().unwrap();
        let dir = root.path().join("格子");
        fs::create_dir(&dir).unwrap();
        let src = root.path().join("资料.txt");
        fs::write(&src, b"source").unwrap();
        for bad in [
            "",
            "..",
            "../other",
            r"子目录\文件",
            "NUL.txt",
            "bad:stream",
        ] {
            assert!(destination(&src, &dir, OsStr::new(bad)).is_err());
        }
        let dest = destination(&src, &dir, src.file_name().unwrap()).unwrap();
        fs::write(&dest, b"other").unwrap();
        assert!(move_exact(&src, &dest).is_err());
        assert_eq!(fs::read(&src).unwrap(), b"source");
        assert_eq!(fs::read(&dest).unwrap(), b"other");
    }

    #[test]
    fn moves_directory_tree_without_allowing_nested_moves() {
        let root = tempdir().unwrap();
        let dir = root.path().join("格子");
        fs::create_dir(&dir).unwrap();
        let src = root.path().join("项目.1");
        let nested = src.join("子目录");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("数据"), b"data").unwrap();
        let name = src.file_name().unwrap();
        for invalid in [&src, &nested] {
            assert!(destination(&src, invalid, name).is_err());
            assert!(move_exact(&src, &invalid.join(name)).is_err());
        }
        let dst = destination(&src, &dir, name).unwrap();
        move_exact(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(dst.join("子目录/数据")).unwrap(), b"data");
        move_exact(&dst, &src).unwrap();
        assert_eq!(fs::read(nested.join("数据")).unwrap(), b"data");
    }

    #[test]
    fn cross_volume_file_and_directory_when_two_volumes_available() {
        let left = tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let right = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        if resolved(left.path()).unwrap().components().next()
            == resolved(right.path()).unwrap().components().next()
        {
            return;
        }
        let src = left.path().join("跨盘.txt");
        let dst = right.path().join("跨盘.txt");
        fs::write(&src, b"cross-volume").unwrap();
        move_exact(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"cross-volume");
        move_exact(&dst, &src).unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"cross-volume");
        assert!(!dst.exists());
        let folder = left.path().join("目录");
        fs::create_dir(&folder).unwrap();
        assert!(move_exact(&folder, &right.path().join("目录")).is_err());
        assert!(folder.is_dir());
    }
}

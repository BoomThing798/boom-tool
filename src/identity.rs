//! 重新收纳必须匹配已登记的文件身份。文件名、内容相同均不能代替原件身份。
pub(crate) mod replica;
use crate::relocate;
use std::{
    fs::{self, File},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_NOT_SAME_DEVICE},
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, FileRenameInfo,
        GetFileInformationByHandleEx, SetFileInformationByHandle,
    },
};

fn open(path: &Path, access: u32, share: u32) -> Result<File, String> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("需要完整的 Windows 文件路径".into());
    };
    if !path.is_absolute()
        || !matches!(
            prefix.kind(),
            Prefix::Disk(_)
                | Prefix::VerbatimDisk(_)
                | Prefix::UNC(_, _)
                | Prefix::VerbatimUNC(_, _)
        )
        || path.components().any(|c| match c {
            Component::ParentDir | Component::CurDir => true,
            Component::Normal(s) => s.as_encoded_bytes().contains(&b':'),
            _ => false,
        })
    {
        return Err(format!("无法核验此路径 {}", path.display()));
    }
    // OPEN_REPARSE_POINT 仅覆盖最后一级。上级目录也不能通过符号链接或目录联接重定向。
    for parent in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let meta = fs::symlink_metadata(parent)
            .map_err(|e| format!("无法核验目录 {}（{e}）", parent.display()))?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("目录含重解析点 {}", parent.display()));
        }
    }
    File::options()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| format!("无法打开 {}（{e}）", path.display()))
}

fn identity(file: &File) -> Result<(u64, String), String> {
    let meta = file
        .metadata()
        .map_err(|e| format!("无法读取项目属性（{e}）"))?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(meta.is_file() || meta.is_dir())
    {
        return Err("仅支持普通文件和目录，不能重新收纳重解析点".into());
    }
    let mut info = FILE_ID_INFO::default();
    // SAFETY: 句柄在调用期间有效，结构体与 FileIdInfo 要求的类型和长度一致。
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(format!("无法读取文件 ID（{}）", io::Error::last_os_error()));
    }
    let volume = info.VolumeSerialNumber;
    let id = u128::from_le_bytes(info.FileId.Identifier);
    let created = meta.creation_time();
    if volume == 0 || id == 0 || created == 0 {
        return Err("系统未提供可核验的文件身份".into());
    }
    let kind = if meta.is_dir() { 'd' } else { 'f' };
    Ok((
        volume,
        format!("v1:{volume:016x}:{id:032x}:{created:016x}:{kind}"),
    ))
}

/// 只向目录申请添加项目所需的访问权，不创建探测文件，也不修改目录权限。
pub fn can_return(directory: &Path, is_dir: bool) -> Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY};
    let access = if is_dir {
        FILE_ADD_SUBDIRECTORY
    } else {
        FILE_ADD_FILE
    };
    open(
        directory,
        access,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )
    .map(|_| ())
}

/// 仅读取属性，不读取文件内容，也不要求删除权限。
pub fn key(path: &Path) -> Result<String, String> {
    let file = open(
        path,
        0,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )?;
    identity(&file).map(|(_, key)| key)
}

/// 只操作已核验的句柄。目标冲突或跨卷时失败，禁止回退到按路径复制或删除。
fn rename_locked(file: &File, target: &Path) -> Result<(), String> {
    let name: Vec<u16> = target.as_os_str().encode_wide().collect();
    if name.is_empty() || name.len() >= 32768 || name.contains(&0) {
        return Err("目标路径无效或过长".into());
    }
    let bytes = size_of_val(name.as_slice());
    let size = size_of::<FILE_RENAME_INFO>() + bytes;
    // 按 HANDLE 对齐并清零，确保 ReplaceIfExists=false、RootDirectory=NULL。
    let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: FileName 是变长 UTF-16 数组。预留的尾部空间足够容纳全部路径及结尾零。
    let ok = unsafe {
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            size as u32,
        )
    };
    if ok != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|n| n as u32) {
        Some(ERROR_NOT_SAME_DEVICE) => Err("重新收纳不支持跨卷移动".into()),
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => Err("目标已存在，未覆盖".into()),
        _ => Err(format!("移动已核验的原件失败（{error}）")),
    }
}

pub fn move_verified(from: &Path, to: &Path, expected: &str) -> Result<(), String> {
    let parent = to.parent().ok_or("缺少目标目录")?;
    let name = to.file_name().ok_or("缺少目标文件名")?;
    // 复用普通收纳的路径、重解析点和目录嵌套检查，拒绝其为冲突目标生成的编号。
    if relocate::destination(from, parent, name)? != to {
        return Err(format!("目标已存在，未覆盖 {}", to.display()));
    }
    // 不共享写入或删除权限，从取得身份到内核改名始终使用同一个源句柄。
    let file = open(from, DELETE, FILE_SHARE_READ)?;
    let (volume, actual) = identity(&file)?;
    if expected != actual {
        return Err(format!(
            "此项目已不是之前拖入的原件，已跳过 {}",
            from.display()
        ));
    }
    let folder = open(parent, 0, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
    if identity(&folder)?.0 != volume {
        return Err("重新收纳不支持跨卷移动".into());
    }
    let target = parent
        .canonicalize()
        .map_err(|e| format!("无法核验目标目录（{e}）"))?
        .join(name);
    rename_locked(&file, &target)
}

/// Reuse a verified destination only within one worker's batch. Its open handle
/// denies renames and deletion. Folders still need the full nesting check.
#[derive(Default)]
pub(crate) struct FileBatch {
    targets: std::collections::HashMap<std::path::PathBuf, (File, u64, std::path::PathBuf)>,
}

impl FileBatch {
    pub fn transfer(&mut self, from: &Path, to: &Path, expected: &str) -> Result<(), String> {
        if !expected.ends_with(":f") {
            return move_verified(from, to, expected);
        }
        relocate::check_path(from)?;
        relocate::check_path(to)?;
        relocate::valid_name(from.file_name().ok_or("缺少原文件名")?)?;
        let name = relocate::valid_name(to.file_name().ok_or("缺少目标文件名")?)?;
        let parent = to.parent().ok_or("缺少目标目录")?;
        if !self.targets.contains_key(parent) {
            let folder = open(parent, 0, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
            let (volume, id) = identity(&folder)?;
            if !id.ends_with(":d") {
                return Err("目标不是文件夹".into());
            }
            let path = parent
                .canonicalize()
                .map_err(|e| format!("无法核验目标目录（{e}）"))?;
            self.targets
                .insert(parent.to_owned(), (folder, volume, path));
        }
        let (_, volume, path) = &self.targets[parent];
        let source = from
            .parent()
            .ok_or("缺少原目录")?
            .canonicalize()
            .map_err(|e| format!("无法核验原目录（{e}）"))?;
        if source.as_os_str().eq_ignore_ascii_case(path.as_os_str()) {
            return Err("项目已在目标文件夹内".into());
        }
        let file = open(from, DELETE, FILE_SHARE_READ)?;
        let (actual_volume, actual) = identity(&file)?;
        if expected != actual {
            return Err(format!(
                "此项目已不是之前拖入的原件，已跳过 {}",
                from.display()
            ));
        }
        if *volume != actual_volume {
            return Err("重新收纳不支持跨卷移动".into());
        }
        // Prepare already checked for conflicts. FileRenameInfo refuses any
        // name that appeared after that check, without searching for suffixes.
        rename_locked(&file, &path.join(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn batch_rechecks_source_and_never_overwrites_a_late_conflict() {
        let temp = tempdir().unwrap();
        let dir = temp.path().join("target");
        fs::create_dir(&dir).unwrap();
        let mut batch = FileBatch::default();
        let a = temp.path().join("a.lnk");
        let b = temp.path().join("b.lnk");
        let to = dir.join("a.lnk");
        fs::write(&a, b"first").unwrap();
        fs::write(&b, b"second").unwrap();
        let original = key(&a).unwrap();
        batch.transfer(&a, &to, &original).unwrap();
        assert!(batch.transfer(&b, &dir.join("b.lnk"), &original).is_err());
        assert!(batch.transfer(&b, &to, &key(&b).unwrap()).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"first");
        assert_eq!(fs::read(&b).unwrap(), b"second");
    }

    #[test]
    fn file_identity_survives_rename_and_verified_move() {
        let temp = tempdir().unwrap();
        let src = temp.path().join("启动.lnk");
        let renamed = temp.path().join("快捷方式.lnk");
        let dir = temp.path().join("收纳");
        let dst = dir.join("快捷方式.lnk");
        fs::create_dir(&dir).unwrap();
        fs::write(&src, b"original").unwrap();
        let id = key(&src).unwrap();
        fs::rename(&src, &renamed).unwrap();
        assert_eq!(key(&renamed).unwrap(), id);
        move_verified(&renamed, &dst, &id).unwrap();
        assert!(!renamed.exists());
        assert_eq!(key(&dst).unwrap(), id);
        assert_eq!(fs::read(dst).unwrap(), b"original");
    }

    #[test]
    fn directory_identity_and_children_survive_move() {
        let temp = tempdir().unwrap();
        let src = temp.path().join("目录");
        let dir = temp.path().join("格子");
        let dst = dir.join("目录");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&src).unwrap();
        fs::write(src.join("资料.txt"), b"content").unwrap();
        let id = key(&src).unwrap();
        assert!(move_verified(&src, &src.join("内部"), &id).is_err());
        move_verified(&src, &dst, &id).unwrap();
        assert!(!src.exists());
        assert_eq!(key(&dst).unwrap(), id);
        assert_eq!(fs::read(dst.join("资料.txt")).unwrap(), b"content");
    }

    #[test]
    fn identical_bytes_at_same_name_cannot_replace_original() {
        let temp = tempdir().unwrap();
        let src = temp.path().join("原件.txt");
        let saved = temp.path().join("原件改名.txt");
        let box_dir = temp.path().join("格子");
        fs::create_dir(&box_dir).unwrap();
        let dst = box_dir.join("原件.txt");
        fs::write(&src, b"same").unwrap();
        let id = key(&src).unwrap();
        fs::rename(&src, &saved).unwrap();
        fs::copy(&saved, &src).unwrap();
        assert_ne!(key(&src).unwrap(), id);
        assert!(move_verified(&src, &dst, &id).is_err());
        assert!(!dst.exists());
        assert_eq!(key(&saved).unwrap(), id);
        assert_eq!(fs::read(src).unwrap(), b"same");
    }

    #[test]
    fn no_overwrite_even_when_conflict_arrives_after_validation() {
        let temp = tempdir().unwrap();
        let src = temp.path().join("文档.txt");
        let dir = temp.path().join("格子");
        let dst = dir.join("文档.txt");
        fs::create_dir(&dir).unwrap();
        fs::write(&src, b"source").unwrap();
        let id = key(&src).unwrap();
        let file = open(&src, DELETE, FILE_SHARE_READ).unwrap();
        let target = dir.canonicalize().unwrap().join("文档.txt");
        fs::write(&dst, b"unrelated").unwrap();
        assert!(rename_locked(&file, &target).is_err());
        drop(file);
        assert!(move_verified(&src, &dst, &id).is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"unrelated");
        assert_eq!(fs::read(&src).unwrap(), b"source");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn rejects_cross_volume_without_creating_a_copy_when_available() {
        let source_dir = tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let target_dir = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        let volume = |dir: &Path| {
            identity(
                &open(
                    dir,
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                )
                .unwrap(),
            )
            .unwrap()
            .0
        };
        if volume(source_dir.path()) == volume(target_dir.path()) {
            return;
        }
        let src = source_dir.path().join("原件.txt");
        let dst = target_dir.path().join("原件.txt");
        fs::write(&src, b"only copy").unwrap();
        let id = key(&src).unwrap();
        assert!(move_verified(&src, &dst, &id).unwrap_err().contains("跨卷"));
        assert!(!dst.exists());
        assert_eq!(key(&src).unwrap(), id);
        assert_eq!(fs::read(src).unwrap(), b"only copy");
    }
}

//! Only move copies with their original file ID, timestamp and content.
//! Never follow a shortcut, replace a target or delete an unverified path.
use super::*;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{CopyFileW, FILE_READ_DATA};

fn digest(file: &File) -> Result<String, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
        return Err("无效的快捷方式".into());
    }
    let mut h = Sha256::new();
    io::copy(&mut &*file, &mut h).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", h.finalize()))
}

fn stamp(file: &File) -> Result<String, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    Ok(format!(
        "{}:{}:{}:{}",
        identity(file)?.1,
        meta.last_write_time(),
        meta.file_attributes(),
        digest(file)?
    ))
}

pub(crate) fn create(from: &Path, key: &str, to: &Path) -> Result<(String, File), String> {
    let file = open(from, FILE_READ_DATA, FILE_SHARE_READ)?;
    if identity(&file)?.1 != key {
        return Err("原快捷方式已被替换".into());
    }
    let hash = digest(&file)?;
    let _dir = open(
        to.parent().ok_or("缺少副本目录")?,
        0,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // Preserve Shell metadata and alternate streams. Fail if a file already exists.
    if unsafe { CopyFileW(wide(from).as_ptr(), wide(to).as_ptr(), 1) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let copy = open(to, DELETE | FILE_READ_DATA, FILE_SHARE_READ)?;
    let signature = stamp(&copy)?;
    if !signature.ends_with(&hash) || identity(&copy)?.1 == key {
        return Err("无法核验桌面副本".into());
    }
    Ok((signature, copy))
}

pub(crate) fn verified(path: &Path, expected: &str) -> Result<Option<File>, String> {
    let file = open(path, DELETE | FILE_READ_DATA, FILE_SHARE_READ)?;
    Ok((stamp(&file)? == expected).then_some(file))
}

pub(crate) struct Destination {
    _handle: File,
    canonical: std::path::PathBuf,
}
impl Destination {
    pub fn open(parent: &Path) -> Result<Self, String> {
        let handle = open(parent, 0, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
        let canonical = parent.canonicalize().map_err(|e| e.to_string())?;
        Ok(Self {
            _handle: handle,
            canonical,
        })
    }
    pub fn publish(&self, file: File, dest: &Path) -> Result<(), String> {
        let name = relocate::valid_name(dest.file_name().ok_or("缺少目标名称")?)?;
        rename_locked(&file, &self.canonical.join(name))
    }
}

pub(crate) fn same_content(path: &Path, key: &str, expected: &str) -> Result<bool, String> {
    let file = open(path, FILE_READ_DATA, FILE_SHARE_READ)?;
    Ok(identity(&file)?.1 == key && expected.ends_with(&digest(&file)?))
}

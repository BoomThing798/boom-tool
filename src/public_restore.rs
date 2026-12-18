//! 同一次退出的公共桌面原件共用一个 Shell 操作。主程序始终以普通权限运行。
use crate::{
    collection, identity,
    storage::{Storage, Tracked},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{
            FOF_NO_CONNECTED_ELEMENTS, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOFX_EARLYFAILURE,
            FOFX_REQUIREELEVATION, FOFX_SHOWELEVATIONPROMPT, FileOperation, IFileOperation,
            IShellItem, SHCreateItemFromParsingName,
        },
    },
    core::{HSTRING, Result as WinResult},
};

pub fn protected(path: &Path, is_dir: bool) -> bool {
    path.parent().is_some_and(|parent| {
        crate::desktop_position::is_public(parent) && identity::can_return(parent, is_dir).is_err()
    })
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

type Item = (PathBuf, OsString);

fn shell_move(items: &[Item], folder: &Path, protected: bool) -> WinResult<bool> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dest: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(folder), None)?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        let mut flags =
            FOF_NOERRORUI | FOFX_EARLYFAILURE | FOF_NO_CONNECTED_ELEMENTS | FOF_RENAMEONCOLLISION;
        if protected {
            flags |= FOFX_REQUIREELEVATION | FOFX_SHOWELEVATIONPROMPT;
        }
        op.SetOperationFlags(flags)?;
        // 先登记整批，再提交一次。取消或失败后绝不拆成单项重试。
        for (from, name) in items {
            let source: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(from.as_path()), None)?;
            op.MoveItem(&source, &dest, &HSTRING::from(name.as_os_str()), None)?;
        }
        op.PerformOperations()?;
        Ok(!op.GetAnyOperationsAborted()?.as_bool())
    }
}

fn submit(db: &Storage, items: &[(&Path, &Path, &str)]) -> Result<(), String> {
    let Some((_, first, _)) = items.first() else {
        return Ok(());
    };
    let folder = first.parent().ok_or("没有还原位置")?;
    if !crate::desktop_position::is_public(folder) {
        return Err("目标不是公共桌面".into());
    }
    let mut batch = Vec::with_capacity(items.len());
    for &(from, to, key) in items {
        let name = to.file_name().ok_or("没有原文件名")?;
        if to.parent() != Some(folder)
            || !collection::managed(db, from)?
            || db.origin(from)?.as_deref() != Some(to)
            || identity::key(from)? != key
            || crate::relocate::destination(from, folder, name)? != to
        {
            return Err(format!(
                "无法核对公共桌面原件，已停止写回。{}",
                to.display()
            ));
        }
        batch.push((from.to_owned(), name.to_owned()));
    }
    let folder = folder.to_owned();
    let result = std::thread::Builder::new()
        .name("public-desktop-return".into())
        .spawn(move || shell_move(&batch, &folder, true).map_err(|e| e.to_string()))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "Windows 还原操作未完成")?;
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err("公共桌面还原已取消或中止，未完成的项目保留在收纳目录".into()),
        Err(e) => Err(format!("Windows 未完成公共桌面还原（{e}）")),
    }
}

// Windows 可能在部分成功后中止，调用者仍需逐项核对文件身份。
pub fn move_batch(db: &Storage, rows: &[Tracked]) -> Result<(), String> {
    let items = rows
        .iter()
        .map(|r| {
            Ok((
                r.path.as_path(),
                r.original.as_path(),
                r.key.as_deref().ok_or("缺少原件身份")?,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    submit(db, &items)
}

pub fn move_back(db: &Storage, from: &Path, to: &Path, key: &str) -> Result<(), String> {
    let result = submit(db, &[(from, to, key)]);
    if std::fs::symlink_metadata(from).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && identity::key(to).as_deref() == Ok(key)
    {
        return Ok(());
    }
    result.and(Err(
        "无法确认原件已回到公共桌面，请检查收纳目录和原位置".into()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_batch_moves_nine_items_to_writable_test_directory() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("目标");
        std::fs::create_dir(&folder).unwrap();
        let mut items = Vec::new();
        for n in 0..9 {
            let path = temp.path().join(format!("来源{n}.txt"));
            std::fs::write(&path, n.to_string()).unwrap();
            items.push((path, OsString::from(format!("原名{n}.txt"))));
        }
        assert!(shell_move(&items, &folder, false).unwrap());
        for (n, (from, name)) in items.iter().enumerate() {
            assert!(!from.exists());
            assert_eq!(
                std::fs::read_to_string(folder.join(name)).unwrap(),
                n.to_string()
            );
        }
    }
}

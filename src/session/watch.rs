//! A headless second process waits on the application process handle. Only
//! the owner of the per-data-directory lease can reconcile the shared journal.
use super::*;
use std::{
    fs::File,
    os::windows::process::CommandExt,
    process::{self, Command},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{CREATE_NO_WINDOW, INFINITE, OpenProcess, WaitForSingleObject},
};

const OWNER: &str = "runtime.guard-owner";
const NOTICE: &str = "runtime.guard-error";

pub(super) fn lock(root: &Path) -> Result<File, String> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("session.lock"))
        .map_err(|e| e.to_string())?;
    f.lock().map_err(|e| e.to_string())?;
    Ok(f)
}

pub fn start(root: &Path) -> Result<(File, Storage), String> {
    let lease = lock(root)?;
    let db = Storage::open(root)?;
    let token = format!(
        "{}-{}",
        process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    db.set(OWNER, &token)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = Command::new(exe)
        .arg(format!("--watch-parent={token}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    if let Err(e) = child {
        db.set(NOTICE, &format!("无法启动异常恢复进程（{e}）"))?;
    }
    Ok((lease, db))
}

pub fn finish(db: &Storage, updating: bool) -> Outcome {
    let result = if updating {
        Ok(())
    } else {
        super::leave(db, false)
    };
    // A cancelled explicit restore must never turn into an automatic retry.
    db.set_many(&[
        (OWNER, ""),
        ("runtime.update-ready", if updating { "1" } else { "0" }),
        ("runtime.active", if result.is_ok() { "0" } else { "1" }),
    ])?;
    result
}

pub fn notice(db: &Storage) -> Outcome {
    if let Some(message) = db.get(NOTICE)?.filter(|s| !s.is_empty()) {
        db.set(NOTICE, "")?;
        return Err(message);
    }
    Ok(())
}

fn wait(pid: u32) -> Outcome {
    if pid == 0 || pid == process::id() {
        return Err("无效进程".into());
    }
    unsafe {
        let handle = OpenProcess(0x00100000, 0, pid);
        if handle.is_null() {
            // A very early crash can precede child initialization.
            let e = std::io::Error::last_os_error();
            return if e.raw_os_error() == Some(87) {
                Ok(())
            } else {
                Err(e.to_string())
            };
        }
        let result = WaitForSingleObject(handle, INFINITE);
        CloseHandle(handle);
        if result != WAIT_OBJECT_0 {
            return Err("无法等待主程序".into());
        }
    }
    Ok(())
}

pub fn run(root: &Path, token: &str) -> Outcome {
    observe(root, token, |db| super::leave(db, true))
}
pub(super) fn observe(
    root: &Path,
    token: &str,
    restore: impl FnOnce(&Storage) -> Outcome,
) -> Outcome {
    let pid = token
        .split_once('-')
        .and_then(|(n, _)| n.parse().ok())
        .ok_or("无效的恢复会话")?;
    wait(pid)?;
    if !root.join("library.db").is_file() {
        return Ok(());
    }
    // A newer process may already have the lease. It will recover journals itself.
    let lease = File::options()
        .read(true)
        .write(true)
        .open(root.join("session.lock"))
        .map_err(|e| e.to_string())?;
    if lease.try_lock().is_err() {
        return Ok(());
    }
    let db = Storage::open(root)?;
    recover(&db, token, restore)
}

fn recover(db: &Storage, token: &str, restore: impl FnOnce(&Storage) -> Outcome) -> Outcome {
    if db.get(OWNER)?.as_deref() != Some(token) {
        return Ok(());
    }
    if db.get(GUARD)?.as_deref() == Some("0") || mode(db)? == KEEP {
        return Ok(());
    }
    match restore(db) {
        Ok(()) => db.set_many(&[(OWNER, ""), ("runtime.active", "0")]),
        Err(e) => db.set_many(&[(OWNER, ""), (NOTICE, &e)]),
    }
}

#[cfg(test)]
#[test]
fn stale_or_disabled_observer_does_not_restore() {
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    db.set(OWNER, "new").unwrap();
    recover(&db, "old", |_| panic!("stale session")).unwrap();
    db.set(GUARD, "0").unwrap();
    recover(&db, "new", |_| panic!("disabled guard")).unwrap();
    db.set(GUARD, "1").unwrap();
    db.set(EXIT_MODE, "2").unwrap();
    recover(&db, "new", |_| panic!("keep stored")).unwrap();
    db.set(EXIT_MODE, "1").unwrap();
    recover(&db, "new", |_| Err("conflict".into())).unwrap();
    assert_eq!(notice(&db).unwrap_err(), "conflict");
    notice(&db).unwrap();
}

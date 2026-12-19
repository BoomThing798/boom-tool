//! Keep consistent snapshots of the metadata only. Never roll file operations back to a stale database.
use super::*;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

impl Storage {
    pub fn start_session(&self) -> Result<bool, String> {
        let interrupted = self.get("runtime.active")?.as_deref() == Some("1");
        self.set("runtime.active", "1")?;
        let day = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / 86400;
        if self.get("backup.day")?.as_deref() != Some(&day.to_string()) || interrupted {
            self.snapshot(day, interrupted)?;
            self.set("backup.day", &day.to_string())?;
        }
        Ok(interrupted)
    }
    fn snapshot(&self, day: u64, interrupted: bool) -> Result<(), String> {
        let dir = self.root.join("backups");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = if interrupted {
            "interrupted".to_string()
        } else {
            format!("day-{day}")
        };
        let path = dir.join(format!("{name}.db"));
        let part = dir.join(format!("{name}.tmp"));
        if part.try_exists().map_err(|e| e.to_string())? {
            fs::remove_file(&part).map_err(|e| e.to_string())?;
        }
        self.db
            .execute(
                "VACUUM INTO ?1",
                [part.to_str().ok_or("Invalid backup path")?],
            )
            .map_err(db_error)?;
        {
            let copy =
                Connection::open_with_flags(&part, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(db_error)?;
            let check: String = copy
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .map_err(db_error)?;
            if check != "ok" {
                return Err(check);
            }
        }
        fs::rename(part, path).map_err(|e| e.to_string())?;
        if !interrupted {
            let mut days = fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter_map(|e| {
                    let file = e.file_name();
                    let raw = file.to_str()?.strip_prefix("day-")?.strip_suffix(".db")?;
                    let n = raw.parse::<u64>().ok()?;
                    (n.to_string() == raw && n <= day).then_some((n, e.path()))
                })
                .collect::<Vec<_>>();
            days.sort_unstable();
            for (_, old) in days.iter().rev().skip(5) {
                let _ = fs::remove_file(old);
            }
        }
        Ok(())
    }
}
#[test]
fn crash_keeps_previous_snapshots_and_live_state() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Storage::open(tmp.path()).unwrap();
    for n in 1..=6 {
        db.snapshot(n, false).unwrap();
    }
    assert!(!tmp.path().join("backups/day-1.db").exists());
    assert!(tmp.path().join("backups/day-2.db").exists());
    assert!(!db.start_session().unwrap());
    db.set("test", "latest").unwrap();
    drop(db);
    let db = Storage::open(tmp.path()).unwrap();
    assert!(db.start_session().unwrap());
    assert!(tmp.path().join("backups/interrupted.db").exists());
    assert_eq!(db.get("test").unwrap().as_deref(), Some("latest"));
}

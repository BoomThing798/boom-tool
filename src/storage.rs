//! 桌面格子的设置与移动日志。数据库迁移及日志操作不访问任何被整理的文件。
mod snapshots;
mod todos;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub mapped: bool,
    pub color: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tracked {
    /// 格内路径始终作为记录主键，临时还原时也保留该路径上的收藏。
    pub path: PathBuf,
    pub original: PathBuf,
    pub key: Option<String>,
    pub position: Option<(i32, i32)>,
    /// 0 已收纳，1 正在退出还原，2 已临时还原，3 正在重新收纳。
    pub state: i32,
}

pub struct Storage {
    db: Connection,
    root: PathBuf,
}

fn db_error(error: rusqlite::Error) -> String {
    format!("读写本地数据库失败（{error}）")
}

fn group_error(error: rusqlite::Error) -> String {
    if let rusqlite::Error::SqliteFailure(code, _) = &error
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    {
        return "已有同名分组，请换个名称".into();
    }
    db_error(error)
}

fn group_name(name: &str, color: i32) -> Result<&str, String> {
    if !(0..=7).contains(&color) {
        return Err("分组颜色必须在 0 至 7 之间".into());
    }
    if name.chars().any(char::is_control)
        || name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
    {
        return Err("分组名称不能包含控制字符或 Windows 文件名禁用字符".into());
    }
    let name = name.trim();
    if !(1..=18).contains(&name.chars().count()) {
        return Err("分组名称需为 1 至 18 个字符".into());
    }
    if name.ends_with('.') {
        return Err("分组名称不能以句点结尾".into());
    }
    Ok(name)
}

// 保留快捷方式本身的路径，不能对链接调用 canonicalize 或用有损转换代替原路径。
fn path_text(path: &Path) -> Result<&str, String> {
    let text = path.to_str().ok_or("桌面项目路径无法无损保存为 UTF-8")?;
    if !path.is_absolute()
        || text.contains('\0')
        || path.components().any(|part| part == Component::ParentDir)
    {
        return Err(format!("需要不含上级目录的绝对路径（{text}）"));
    }
    Ok(text)
}

fn stored_path(text: String) -> Result<PathBuf, String> {
    let path = PathBuf::from(text);
    path_text(&path)?;
    Ok(path)
}

fn clear_group_settings(tx: &Transaction<'_>, id: i64) -> Result<(), String> {
    tx.execute(
        "DELETE FROM settings WHERE key IN ('collection/' || ?1, 'directory/' || ?1, 'pinned/' || ?1)
         OR key GLOB ('grid.' || ?1 || '.*')",
        [id],
    ).map_err(db_error)?;
    let order: Option<String> = tx
        .query_row(
            "SELECT value FROM settings WHERE key = 'order'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if let Some(order) = order {
        let kept = order
            .split(',')
            .filter(|s| s.trim().parse::<i64>() != Ok(id))
            .collect::<Vec<_>>()
            .join(",");
        if kept != order {
            tx.execute("UPDATE settings SET value = ?1 WHERE key = 'order'", [kept])
                .map_err(db_error)?;
        }
    }
    Ok(())
}

fn archive_v2(tx: &Transaction<'_>) -> Result<(), String> {
    // 必须先复制到独立表。旧外键会在删除内置分组时级联删除分配记录。
    if tx
        .table_exists(None, "desktop_assignments")
        .map_err(db_error)?
    {
        tx.execute_batch(
            "CREATE TABLE archived_assignments_v2 AS
                SELECT a.path, a.group_id, g.name AS group_name, g.builtin
                FROM desktop_assignments a LEFT JOIN desktop_groups g ON a.group_id = g.id;
             DROP TABLE desktop_assignments;",
        )
        .map_err(db_error)?;
    }
    let mut stmt = tx
        .prepare("SELECT id FROM desktop_groups WHERE builtin = 1")
        .map_err(db_error)?;
    let ids = stmt
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    for id in ids {
        clear_group_settings(tx, id)?;
    }
    // 原表继续使用 AUTOINCREMENT，避免新建格子复用已删除的 ID。
    tx.execute("DELETE FROM desktop_groups WHERE builtin = 1", [])
        .map_err(db_error)?;
    Ok(())
}

impl Storage {
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("无法创建数据目录 {}（{e}）", dir.display()))?;
        let db = Connection::open(dir.join("library.db")).map_err(db_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
        db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA trusted_schema = OFF;")
            .map_err(db_error)?;
        let store = Self {
            db,
            root: dir.to_owned(),
        };
        let tx = store.transaction()?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_error)?;
        if !(0..=4).contains(&version) {
            return Err(format!("不支持本地数据库版本 {version}，请升级应用"));
        }
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS desktop_groups (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 18),
                    name_key TEXT NOT NULL UNIQUE,
                    builtin INTEGER NOT NULL DEFAULT 0 CHECK(builtin IN (0, 1)),
                    color INTEGER NOT NULL CHECK(color BETWEEN 0 AND 7)
                 );
                 CREATE TABLE IF NOT EXISTS desktop_favorites (path TEXT PRIMARY KEY NOT NULL);
                 CREATE TABLE entry_origins (
                    path TEXT PRIMARY KEY NOT NULL,
                    original_path TEXT NOT NULL
                 );
                 CREATE TABLE pending_moves (
                    source TEXT PRIMARY KEY NOT NULL,
                    destination TEXT UNIQUE NOT NULL CHECK(destination <> source),
                    original_path TEXT
                 );",
            )
            .map_err(db_error)?;
            if version == 2 {
                archive_v2(&tx)?;
            }
        }
        if version < 4 {
            // 旧记录的文件身份未知，不能用现在同名的文件自动补齐。
            tx.execute_batch(
                "ALTER TABLE entry_origins ADD COLUMN file_key TEXT;
                 ALTER TABLE entry_origins ADD COLUMN x INTEGER;
                 ALTER TABLE entry_origins ADD COLUMN y INTEGER;
                 ALTER TABLE entry_origins ADD COLUMN state INTEGER NOT NULL DEFAULT 0
                    CHECK(state BETWEEN 0 AND 3);
                 ALTER TABLE pending_moves ADD COLUMN file_key TEXT;
                 ALTER TABLE pending_moves ADD COLUMN x INTEGER;
                 ALTER TABLE pending_moves ADD COLUMN y INTEGER;
                 PRAGMA user_version = 4;",
            )
            .map_err(db_error)?;
        }
        todos::init(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn transaction(&self) -> Result<Transaction<'_>, String> {
        Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate).map_err(db_error)
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(db_error)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.db
            .execute(
                "INSERT OR REPLACE INTO settings(key, value) VALUES (?1, ?2)",
                [key, value],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// 一组互相依赖的偏好必须一起生效，避免只保存了背景色或部分格子的外观。
    pub fn set_many<K: AsRef<str>, V: AsRef<str>>(&self, values: &[(K, V)]) -> Result<(), String> {
        let tx = self.transaction()?;
        for (key, value) in values {
            self.set(key.as_ref(), value.as_ref())?;
        }
        tx.commit().map_err(db_error)
    }

    pub fn groups(&self) -> Result<Vec<Group>, String> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT g.id, g.name,
                       EXISTS(SELECT 1 FROM settings WHERE key = 'directory/' || g.id), g.color
                      FROM desktop_groups g ORDER BY g.id",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Group {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    mapped: row.get(2)?,
                    color: row.get(3)?,
                })
            })
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    pub fn create_group(&self, name: &str, color: i32) -> Result<i64, String> {
        let name = group_name(name, color)?;
        self.db
            .execute(
                "INSERT INTO desktop_groups(name, name_key, color) VALUES (?1, ?2, ?3)",
                params![name, name.to_lowercase(), color],
            )
            .map_err(group_error)?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn edit_group(&self, id: i64, name: &str, color: i32) -> Result<(), String> {
        let name = group_name(name, color)?;
        let count = self
            .db
            .execute(
                "UPDATE desktop_groups SET name = ?1, name_key = ?2, color = ?3 WHERE id = ?4",
                params![name, name.to_lowercase(), color, id],
            )
            .map_err(group_error)?;
        if count == 0 {
            return Err("分组已不存在".into());
        }
        Ok(())
    }

    pub fn edit_with_badge(
        &self,
        id: i64,
        name: &str,
        color: i32,
        icon: &str,
    ) -> Result<(), String> {
        let tx = self.transaction()?;
        self.edit_group(id, name, color)?;
        self.set(&format!("grid.{id}.badge"), icon)?;
        tx.commit().map_err(db_error)
    }

    pub fn delete_group(&self, id: i64) -> Result<(), String> {
        let tx = self.transaction()?;
        let count = tx
            .execute("DELETE FROM desktop_groups WHERE id = ?1", [id])
            .map_err(db_error)?;
        if count == 0 {
            return Err("格子已不存在".into());
        }
        clear_group_settings(&tx, id)?;
        tx.commit().map_err(db_error)
    }

    pub fn origin(&self, path: &Path) -> Result<Option<PathBuf>, String> {
        self.db
            .query_row(
                "SELECT original_path FROM entry_origins WHERE path = ?1",
                [path_text(path)?],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?
            .map(stored_path)
            .transpose()
    }

    pub fn tracked(&self) -> Result<Vec<Tracked>, String> {
        let mut stmt = self.db.prepare(
            "SELECT path, original_path, file_key, x, y, state FROM entry_origins ORDER BY rowid",
        ).map_err(db_error)?;
        let mut rows = stmt.query([]).map_err(db_error)?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let x: Option<i32> = row.get(3).map_err(db_error)?;
            let y: Option<i32> = row.get(4).map_err(db_error)?;
            entries.push(Tracked {
                path: stored_path(row.get(0).map_err(db_error)?)?,
                original: stored_path(row.get(1).map_err(db_error)?)?,
                key: row.get(2).map_err(db_error)?,
                position: x.zip(y),
                state: row.get(5).map_err(db_error)?,
            });
        }
        Ok(entries)
    }

    /// All intents are durable before the first rename. Never hold a database lock during Shell calls.
    pub fn mark_batch(&self, rows: &[Tracked]) -> Result<(), String> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.transaction()?;
        for row in rows {
            self.mark(
                &row.path,
                row.key.as_deref().ok_or("缺少原件身份")?,
                row.position,
                row.state,
            )?;
        }
        tx.commit().map_err(db_error)
    }

    pub fn mark(
        &self,
        path: &Path,
        key: &str,
        position: Option<(i32, i32)>,
        state: i32,
    ) -> Result<(), String> {
        if !(0..=3).contains(&state) {
            return Err("无效的收纳状态".into());
        }
        let (x, y) = position.unzip();
        let count = self
            .db
            .execute(
                "UPDATE entry_origins SET file_key = ?2, x = COALESCE(?3, x), y = COALESCE(?4, y),
             state = ?5 WHERE path = ?1",
                params![path_text(path)?, key, x, y, state],
            )
            .map_err(db_error)?;
        if count == 0 {
            return Err(format!("找不到收纳记录（{}）", path.display()));
        }
        Ok(())
    }

    /// 只清理本次核对的旧记录。若后台已经登记新原件或正在移动，保留现场。
    pub fn forget_missing_link(&self, r: &Tracked, group: i64) -> Result<bool, String> {
        let path = path_text(&r.path)?;
        let original = path_text(&r.original)?;
        let name = r
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("快捷方式名称无效")?;
        let tx = self.transaction()?;
        let changed=tx.execute(
            "DELETE FROM entry_origins WHERE path=?1 AND original_path=?2 AND state=?3 AND file_key IS ?4
             AND NOT EXISTS(SELECT 1 FROM pending_moves WHERE source IN (?1,?2) OR destination IN (?1,?2))",
            params![path,original,r.state,r.key]).map_err(db_error)?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute("DELETE FROM desktop_favorites WHERE path=?1", [path])
            .map_err(db_error)?;
        let key = format!("grid.{group}.order");
        if let Some(order) = self.get(&key)?
            && order.lines().any(|n| n == name)
        {
            let remaining = order
                .lines()
                .filter(|n| *n != name)
                .collect::<Vec<_>>()
                .join("\n");
            tx.execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                params![remaining, key],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(true)
    }

    pub fn forget(&self, path: &Path) -> Result<(), String> {
        let path = path_text(path)?;
        let tx = self.transaction()?;
        tx.execute("DELETE FROM entry_origins WHERE path = ?1", [path])
            .map_err(db_error)?;
        tx.execute("DELETE FROM desktop_favorites WHERE path = ?1", [path])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    // 在执行文件操作之前持久化意图。original_path 为空表示将项目还原出格子。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn begin_move(&self, from: &Path, to: &Path, origin: Option<&Path>) -> Result<(), String> {
        self.begin_tracked_move(from, to, origin, None, None)
    }

    pub fn begin_tracked_move(
        &self,
        from: &Path,
        to: &Path,
        origin: Option<&Path>,
        key: Option<&str>,
        position: Option<(i32, i32)>,
    ) -> Result<(), String> {
        if from == to {
            return Err("移动的源路径和目标路径相同".into());
        }
        let (from, to) = (path_text(from)?, path_text(to)?);
        let original = origin.map(path_text).transpose()?;
        let tx = self.transaction()?;
        let busy: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_moves
              WHERE source IN (?1, ?2) OR destination IN (?1, ?2))",
                [from, to],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if busy {
            return Err("源路径或目标路径涉及尚未完成的移动，请先恢复该操作".into());
        }
        // 跨格移动需在删除旧记录前保留桌面坐标，以便重启后仍能完成提交。
        let (x, y) = position.unzip();
        tx.execute(
            "INSERT INTO pending_moves(source, destination, original_path, file_key, x, y)
             VALUES (?1, ?2, ?3, ?4,
                 COALESCE(?5, (SELECT x FROM entry_origins WHERE path = ?1)),
                 COALESCE(?6, (SELECT y FROM entry_origins WHERE path = ?1)))",
            params![from, to, original, key, x, y],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn pending_key(&self, from: &Path) -> Result<Option<String>, String> {
        self.db
            .query_row(
                "SELECT file_key FROM pending_moves WHERE source = ?1",
                [path_text(from)?],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(db_error)
    }

    pub fn finish_move(&self, from: &Path) -> Result<(), String> {
        let from = path_text(from)?;
        let tx = self.transaction()?;
        let (to, original): (String, Option<String>) = tx
            .query_row(
                "SELECT destination, original_path FROM pending_moves WHERE source = ?1",
                [from],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?
            .ok_or("找不到待完成的移动记录")?;
        path_text(Path::new(&to))?;
        tx.execute(
            "DELETE FROM entry_origins WHERE path IN (?1, ?2)",
            [from, &to],
        )
        .map_err(db_error)?;
        // 只继承源项目的收藏状态，避免同名的历史目标遗留收藏。
        tx.execute("DELETE FROM desktop_favorites WHERE path = ?1", [&to])
            .map_err(db_error)?;
        if let Some(original) = original {
            path_text(Path::new(&original))?;
            tx.execute(
                "INSERT INTO entry_origins(path, original_path, file_key, x, y)
                 SELECT destination, original_path, file_key, x, y FROM pending_moves WHERE source = ?1",
                [from],
            )
            .map_err(db_error)?;
            tx.execute(
                "UPDATE desktop_favorites SET path = ?2 WHERE path = ?1",
                [from, &to],
            )
            .map_err(db_error)?;
        } else {
            tx.execute("DELETE FROM desktop_favorites WHERE path = ?1", [from])
                .map_err(db_error)?;
        }
        tx.execute("DELETE FROM pending_moves WHERE source = ?1", [from])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn cancel_move(&self, from: &Path) -> Result<(), String> {
        self.db
            .execute(
                "DELETE FROM pending_moves WHERE source = ?1",
                [path_text(from)?],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn pending_moves(&self) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        let mut stmt = self
            .db
            .prepare("SELECT source, destination FROM pending_moves ORDER BY rowid")
            .map_err(db_error)?;
        let pairs = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_error)?;
        pairs
            .map(|row| {
                let (from, to) = row.map_err(db_error)?;
                Ok((stored_path(from)?, stored_path(to)?))
            })
            .collect()
    }

    pub fn favorites(&self) -> Result<HashSet<PathBuf>, String> {
        let mut stmt = self
            .db
            .prepare("SELECT path FROM desktop_favorites")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    pub fn favorite(&self, paths: &[PathBuf], yes: bool) -> Result<(), String> {
        let tx = self.transaction()?;
        let sql = if yes {
            "INSERT OR IGNORE INTO desktop_favorites(path) VALUES (?1)"
        } else {
            "DELETE FROM desktop_favorites WHERE path = ?1"
        };
        {
            let mut stmt = tx.prepare(sql).map_err(db_error)?;
            for path in paths {
                stmt.execute([path_text(path)?]).map_err(db_error)?;
            }
        }
        tx.commit().map_err(db_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_library_starts_empty_and_uses_non_recycled_ids() {
        let root = tempfile::tempdir().unwrap();
        let db = Storage::open(root.path()).unwrap();
        assert_eq!(db.root(), root.path());
        assert!(db.groups().unwrap().is_empty());
        assert!(db.favorites().unwrap().is_empty());
        assert!(db.pending_moves().unwrap().is_empty());
        assert!(!db.db.table_exists(None, "desktop_assignments").unwrap());
        let first = db.create_group("应用程序", 1).unwrap();
        assert!(!db.groups().unwrap()[0].mapped);
        db.edit_group(first, "新格子", 6).unwrap();
        db.set(&format!("collection/{first}"), "items").unwrap();
        db.set(&format!("pinned/{first}"), "1").unwrap();
        db.set(&format!("grid.{first}.position/0,0,1920,1080"), "layout")
            .unwrap();
        db.set(&format!("grid.{first}0.style"), "other").unwrap();
        db.delete_group(first).unwrap();
        assert_eq!(db.get(&format!("collection/{first}")).unwrap(), None);
        assert_eq!(db.get(&format!("pinned/{first}")).unwrap(), None);
        assert_eq!(
            db.get(&format!("grid.{first}.position/0,0,1920,1080"))
                .unwrap(),
            None
        );
        assert_eq!(
            db.get(&format!("grid.{first}0.style")).unwrap().as_deref(),
            Some("other")
        );
        assert!(db.create_group("新格子", 7).unwrap() > first);
    }

    #[test]
    fn failed_palette_update_rolls_back_all_related_settings() {
        let root = tempfile::tempdir().unwrap();
        let db = Storage::open(root.path()).unwrap();
        db.set("bg", "#112233").unwrap();
        db.db
            .execute_batch(
                "CREATE TRIGGER block_ink BEFORE INSERT ON settings
            WHEN NEW.key='ink' BEGIN SELECT RAISE(ABORT, 'test'); END;",
            )
            .unwrap();
        assert!(
            db.set_many(&[("bg", "#FFFFFF"), ("ink", "#123456")])
                .is_err()
        );
        assert_eq!(db.get("bg").unwrap().as_deref(), Some("#112233"));
        assert_eq!(db.get("ink").unwrap(), None);
    }

    #[test]
    fn v1_migration_preserves_settings_without_seeding_groups() {
        let root = tempfile::tempdir().unwrap();
        let old = Connection::open(root.path().join("library.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings VALUES ('theme', 'dark');
             PRAGMA user_version = 1;",
        )
        .unwrap();
        drop(old);
        let db = Storage::open(root.path()).unwrap();
        assert!(db.groups().unwrap().is_empty());
        assert_eq!(db.get("theme").unwrap().as_deref(), Some("dark"));
    }

    #[test]
    fn v2_archives_all_virtual_assignments_and_keeps_user_mappings_untouched() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("用户文件.txt");
        std::fs::write(&file, b"intact").unwrap();
        let old = Connection::open(root.path().join("library.db")).unwrap();
        old.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE desktop_groups(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT,
                name_key TEXT UNIQUE, builtin INTEGER DEFAULT 0, color INTEGER);
             INSERT INTO desktop_groups VALUES (1,'应用程序','应用程序',1,0),
                (11,'我的资料','我的资料',0,5), (12,'自建','自建',0,1);
             CREATE TABLE desktop_assignments(path TEXT PRIMARY KEY, group_id INTEGER
                REFERENCES desktop_groups(id) ON DELETE CASCADE);
             CREATE TABLE desktop_favorites(path TEXT PRIMARY KEY);
             INSERT INTO settings VALUES ('pinned/1','1'), ('grid.1.style','remove'),
                ('pinned/11','1'), ('grid.11.style','keep'), ('theme','dark'),
                ('collection/12','path'), ('order','11,1,12');
             PRAGMA user_version = 2;",
        )
        .unwrap();
        old.execute(
            "INSERT INTO desktop_assignments VALUES(?1,1), (?2,11)",
            [path_text(&file).unwrap(), path_text(root.path()).unwrap()],
        )
        .unwrap();
        old.execute(
            "INSERT INTO settings VALUES ('directory/11',?1)",
            [path_text(root.path()).unwrap()],
        )
        .unwrap();
        drop(old);
        let db = Storage::open(root.path()).unwrap();
        let groups = db.groups().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].id, 11);
        assert!(groups[0].mapped);
        assert!(!groups[1].mapped);
        assert!(db.get("grid.1.style").unwrap().is_none());
        assert!(db.get("pinned/1").unwrap().is_none());
        for (key, value) in [
            ("pinned/11", "1"),
            ("grid.11.style", "keep"),
            ("collection/12", "path"),
            ("order", "11,12"),
            ("theme", "dark"),
        ] {
            assert_eq!(db.get(key).unwrap().as_deref(), Some(value));
        }
        assert!(db.origin(&file).unwrap().is_none());
        assert!(db.pending_moves().unwrap().is_empty());
        db.delete_group(11).unwrap();
        assert!(db.get("directory/11").unwrap().is_none());
        assert_eq!(db.get("order").unwrap().as_deref(), Some("12"));
        drop(db);
        let db = Storage::open(root.path()).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"intact");
        assert!(!db.db.table_exists(None, "desktop_assignments").unwrap());
        assert_eq!(
            db.db
                .query_row("SELECT COUNT(*) FROM archived_assignments_v2", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            2
        );
        assert!(db.create_group("应用程序", 1).unwrap() > 12);
    }

    #[test]
    fn v3_records_and_pending_moves_remain_unverified_after_migration() {
        let dir = tempfile::tempdir().unwrap();
        let old = Connection::open(dir.path().join("library.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE entry_origins(path TEXT PRIMARY KEY NOT NULL, original_path TEXT NOT NULL);
             CREATE TABLE pending_moves(source TEXT PRIMARY KEY NOT NULL,
                 destination TEXT UNIQUE NOT NULL CHECK(destination <> source), original_path TEXT);
             CREATE TABLE desktop_favorites(path TEXT PRIMARY KEY NOT NULL);
             PRAGMA user_version = 3;",
        ).unwrap();
        let src = dir.path().join("原文件");
        let path = dir.path().join("格子/原文件");
        let to = dir.path().join("另一个格子/原文件");
        old.execute(
            "INSERT INTO entry_origins VALUES(?1, ?2)",
            [path_text(&path).unwrap(), path_text(&src).unwrap()],
        )
        .unwrap();
        old.execute(
            "INSERT INTO pending_moves VALUES(?1,?2,?3)",
            [
                path_text(&path).unwrap(),
                path_text(&to).unwrap(),
                path_text(&src).unwrap(),
            ],
        )
        .unwrap();
        drop(old);
        let db = Storage::open(dir.path()).unwrap();
        assert_eq!(
            db.tracked().unwrap(),
            [Tracked {
                path: path.clone(),
                original: src.clone(),
                key: None,
                position: None,
                state: 0
            }]
        );
        assert_eq!(db.pending_moves().unwrap(), [(path.clone(), to.clone())]);
        assert_eq!(db.pending_key(&path).unwrap(), None);
        db.finish_move(&path).unwrap();
        assert_eq!(db.origin(&to).unwrap(), Some(src));
        assert!(db.tracked().unwrap()[0].key.is_none());
        assert_eq!(
            db.db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            4
        );
    }

    #[test]
    fn temporary_restoration_preserves_the_record_and_favorite_through_each_restart() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("原图标.lnk");
        let entry = dir.path().join("格子/原图标.lnk");
        let db = Storage::open(dir.path()).unwrap();
        db.begin_tracked_move(&src, &entry, Some(&src), Some("key-1"), Some((-210, 90)))
            .unwrap();
        db.finish_move(&src).unwrap();
        db.favorite(std::slice::from_ref(&entry), true).unwrap();
        assert!(db.mark(&entry, "key-1", None, 4).is_err());
        assert!(db.mark(&src, "key-1", None, 0).is_err());
        drop(db);
        for state in [1, 2, 3, 0] {
            let db = Storage::open(dir.path()).unwrap();
            db.mark(&entry, "key-1", None, state).unwrap();
            drop(db);
            let db = Storage::open(dir.path()).unwrap();
            assert_eq!(
                db.tracked().unwrap(),
                [Tracked {
                    path: entry.clone(),
                    original: src.clone(),
                    key: Some("key-1".into()),
                    position: Some((-210, 90)),
                    state,
                }]
            );
            assert_eq!(db.favorites().unwrap(), HashSet::from([entry.clone()]));
        }
        let db = Storage::open(dir.path()).unwrap();
        db.mark(&entry, "key-2", Some((0, -4)), 0).unwrap();
        let item = db.tracked().unwrap().pop().unwrap();
        assert_eq!(item.position, Some((0, -4)));
        assert_eq!(item.key.as_deref(), Some("key-2"));
        db.forget(&entry).unwrap();
        assert!(db.tracked().unwrap().is_empty());
        assert!(db.favorites().unwrap().is_empty());
    }

    #[test]
    fn tracked_move_keeps_position_across_boxes_until_permanent_restoration() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("项目");
        let a = dir.path().join("工作/项目");
        let b = dir.path().join("常用/项目");
        let db = Storage::open(dir.path()).unwrap();
        db.begin_tracked_move(&src, &a, Some(&src), Some("alpha"), Some((11, 24)))
            .unwrap();
        db.finish_move(&src).unwrap();
        db.favorite(std::slice::from_ref(&a), true).unwrap();
        db.begin_tracked_move(&a, &b, Some(&src), Some("alpha"), None)
            .unwrap();
        drop(db);
        let db = Storage::open(dir.path()).unwrap();
        assert_eq!(db.pending_key(&a).unwrap().as_deref(), Some("alpha"));
        db.finish_move(&a).unwrap();
        assert_eq!(db.pending_key(&a).unwrap(), None);
        assert_eq!(
            db.tracked().unwrap(),
            [Tracked {
                path: b.clone(),
                original: src.clone(),
                key: Some("alpha".into()),
                position: Some((11, 24)),
                state: 0
            }]
        );
        assert_eq!(db.favorites().unwrap(), HashSet::from([b.clone()]));
        db.begin_tracked_move(&b, &src, None, Some("alpha"), None)
            .unwrap();
        db.finish_move(&b).unwrap();
        assert!(db.tracked().unwrap().is_empty());
        assert!(db.favorites().unwrap().is_empty());
    }

    #[test]
    fn move_journal_survives_restart_and_tracks_cross_group_restoration() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("原始.lnk");
        let first = root.path().join("一/原始.lnk");
        let second = root.path().join("二/原始.lnk");
        let db = Storage::open(root.path()).unwrap();
        db.favorite(std::slice::from_ref(&src), true).unwrap();
        db.begin_move(&src, &first, Some(&src)).unwrap();
        assert!(db.origin(&first).unwrap().is_none());
        assert!(db.begin_move(&first, &second, Some(&src)).is_err());
        assert!(db.begin_move(&second, &first, Some(&src)).is_err());
        drop(db);
        let db = Storage::open(root.path()).unwrap();
        assert_eq!(db.pending_moves().unwrap(), [(src.clone(), first.clone())]);
        db.finish_move(&src).unwrap();
        assert_eq!(db.origin(&first).unwrap().as_ref(), Some(&src));
        assert_eq!(db.favorites().unwrap(), HashSet::from([first.clone()]));
        db.begin_move(&first, &second, Some(&src)).unwrap();
        db.cancel_move(&first).unwrap();
        assert!(db.pending_moves().unwrap().is_empty());
        assert_eq!(db.origin(&first).unwrap().as_ref(), Some(&src));
        db.begin_move(&first, &second, Some(&src)).unwrap();
        db.finish_move(&first).unwrap();
        assert!(db.origin(&first).unwrap().is_none());
        assert_eq!(db.origin(&second).unwrap().as_ref(), Some(&src));
        assert_eq!(db.favorites().unwrap(), HashSet::from([second.clone()]));
        db.begin_move(&second, &src, None).unwrap();
        drop(db);
        let db = Storage::open(root.path()).unwrap();
        db.finish_move(&second).unwrap();
        assert!(db.pending_moves().unwrap().is_empty());
        assert!(db.favorites().unwrap().is_empty());
        assert!(db.origin(&src).unwrap().is_none());
        assert!(db.origin(&second).unwrap().is_none());
    }

    #[test]
    fn failed_commit_preserves_all_recovery_information() {
        let root = tempfile::tempdir().unwrap();
        let db = Storage::open(root.path()).unwrap();
        let from = root.path().join("source");
        let to = root.path().join("destination");
        db.favorite(std::slice::from_ref(&from), true).unwrap();
        db.begin_move(&from, &to, Some(&from)).unwrap();
        db.db
            .execute_batch(
                "CREATE TRIGGER reject_cleanup BEFORE DELETE ON pending_moves
            BEGIN SELECT RAISE(ABORT,'simulate failure'); END;",
            )
            .unwrap();
        assert!(db.finish_move(&from).is_err());
        assert!(db.origin(&to).unwrap().is_none());
        assert!(db.favorites().unwrap().contains(&from));
        assert_eq!(db.pending_moves().unwrap(), [(from, to)]);
    }

    #[test]
    fn group_constraints_and_atomic_path_changes() {
        let root = tempfile::tempdir().unwrap();
        let db = Storage::open(root.path()).unwrap();
        let id = db.create_group("  Foo  ", 7).unwrap();
        for name in [
            "",
            " ",
            "FOO",
            "a\\b",
            "a/b",
            "a:b",
            "a*?",
            "..",
            "a\n",
            "a|b",
            "a\"b",
            "a<b>",
            "0123456789012345678",
        ] {
            assert!(db.create_group(name, 1).is_err(), "{name}");
        }
        db.edit_group(id, "fOo", 0).unwrap();
        assert!(db.edit_group(id, "正常", -1).is_err());
        assert!(db.create_group("正常", 8).is_err());
        let paths = [root.path().join("已选"), PathBuf::from("相对路径")];
        assert!(db.favorite(&paths, true).is_err());
        assert!(db.favorites().unwrap().is_empty());
        assert!(db.begin_move(&paths[0], &paths[1], None).is_err());
        assert!(db.begin_move(&paths[0], &paths[0], None).is_err());
        assert!(db.pending_moves().unwrap().is_empty());
    }
}

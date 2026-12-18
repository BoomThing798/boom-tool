use super::{Storage, db_error};
use crate::TodoItem;
use rusqlite::{Connection, OptionalExtension, Row, params};

pub(super) fn init(db: &Connection) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS todos(
        id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, note TEXT NOT NULL,
        important INTEGER NOT NULL, done INTEGER NOT NULL DEFAULT 0,
        due TEXT NOT NULL, lead INTEGER NOT NULL, alarm TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS todo_alarm ON todos(alarm) WHERE done=0 AND alarm<>'';",
    )
    .map_err(db_error)
}
fn row(r: &Row<'_>) -> rusqlite::Result<TodoItem> {
    Ok(TodoItem {
        id: r.get(0)?,
        title: r.get::<_, String>(1)?.into(),
        note: r.get::<_, String>(2)?.into(),
        important: r.get(3)?,
        done: r.get(4)?,
        due: r.get::<_, String>(5)?.into(),
        lead: r.get(6)?,
        alarm: r.get::<_, String>(7)?.into(),
    })
}

impl Storage {
    pub fn todos(&self, filter: i32, text: &str) -> Result<Vec<TodoItem>, String> {
        let mut q = self
            .db
            .prepare(
                "SELECT id,title,note,important,done,due,lead,alarm FROM todos
            WHERE (?1=0 OR (?1=1 AND NOT done) OR (?1=2 AND done) OR (?1=3 AND important))
            ORDER BY done,important DESC,due='',due,id DESC",
            )
            .map_err(db_error)?;
        let query = text.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        q.query_map([filter], row)
            .map_err(db_error)?
            .filter(|item| {
                item.as_ref().is_err()
                    || item.as_ref().is_ok_and(|t| {
                        if terms.is_empty() {
                            return true;
                        }
                        let content = format!("{} {} {}", t.title, t.note, t.due).to_lowercase();
                        terms.iter().all(|word| content.contains(word))
                    })
            })
            .collect::<Result<_, _>>()
            .map_err(db_error)
    }
    pub fn next_todo(&self) -> Result<Option<TodoItem>, String> {
        self.db
            .query_row(
                "SELECT id,title,note,important,done,due,lead,alarm FROM todos
            WHERE done=0 AND alarm<>'' AND alarm<=strftime('%Y-%m-%d %H:%M','now','localtime')
            ORDER BY alarm,id LIMIT 1",
                [],
                row,
            )
            .optional()
            .map_err(db_error)
    }
    pub fn todo_time(&self, mins: i32) -> Result<String, String> {
        self.db
            .query_row(
                "SELECT strftime('%Y-%m-%d %H:%M','now','localtime',?1||' minutes')",
                [mins],
                |r| r.get(0),
            )
            .map_err(db_error)
    }
    pub fn change_todo(&self, cmd: &str, t: &TodoItem) -> Result<(), String> {
        let count=match cmd{
            "save"=>{
                let title=t.title.trim();
                let note=t.note.trim();
                if title.is_empty() || title.chars().count()>120{return Err(crate::i18n::choose("请输入 1 至 120 个字符的事件名称","Enter a title of 1 to 120 characters").into())}
                if note.chars().count()>500{return Err(crate::i18n::choose("备注最多 500 个字符","Notes can have up to 500 characters").into())}
                let due=t.due.trim();
                let lead=if due.is_empty(){-1}else{t.lead};
                if !(-1..=10080).contains(&lead){return Err(crate::i18n::choose("提前分钟数需为 0 至 10080","Enter 0 to 10080 minutes").into())}
                let mut alarm=String::new();
                if !due.is_empty(){
                    let normalized:Option<String>=self.db.query_row("SELECT strftime('%Y-%m-%d %H:%M',?1,'+0 minutes')",[due],|r|r.get(0)).map_err(db_error)?;
                    if normalized.as_deref()!=Some(due){return Err(crate::i18n::choose("时间格式示例  2027-01-05 09:30","Use YYYY-MM-DD HH:MM").into())}
                    if lead>=0{
                        alarm=self.db.query_row("SELECT strftime('%Y-%m-%d %H:%M',?1,?2||' minutes')",params![due,-lead],|r|r.get(0)).map_err(db_error)?;
                    }
                }
                if t.id==0{
                    self.db.execute("INSERT INTO todos(title,note,important,due,lead,alarm) VALUES(?,?,?,?,?,?)",params![title,note,t.important,due,lead,alarm])
                }else{
                    self.db.execute("UPDATE todos SET title=?1,note=?2,important=?3,due=?4,lead=?5,
                        alarm=CASE WHEN due=?4 AND lead=?5 THEN alarm ELSE ?6 END WHERE id=?7",
                        params![title,note,t.important,due,lead,alarm,t.id])
                }
            }
            "delete"=>self.db.execute("DELETE FROM todos WHERE id=?",[t.id]),
            "toggle"=>self.db.execute("UPDATE todos SET done=1-done WHERE id=?",[t.id]),
            "finish"|"dismiss"|"later"=>{
                let next=if cmd=="later"{self.todo_time(10)?}else{String::new()};
                self.db.execute("UPDATE todos SET done=?1,alarm=?2 WHERE id=?3 AND alarm=?4 AND done=0",
                    params![cmd=="finish",next,t.id,t.alarm.as_str()])
            }
            _=>return Err("未知待办操作".into()),
        }.map_err(db_error)?;
        if count == 0 {
            return Err(crate::i18n::choose(
                "事件已变更，请刷新后重试",
                "Task changed. Refresh and retry",
            )
            .into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crud_and_search_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let mut t = TodoItem::default();
        assert!(db.change_todo("save", &t).is_err());
        t.title = "采购".into();
        t.note = "USB 线".into();
        t.important = true;
        db.change_todo("save", &t).unwrap();
        drop(db);
        let db = Storage::open(dir.path()).unwrap();
        assert_eq!(db.todos(3, " usb   采购 ").unwrap().len(), 1);
        assert!(db.todos(1, "采购 不存在").unwrap().is_empty());
        assert!(db.todos(2, "采购").unwrap().is_empty());
        let mut t = db.todos(3, "usb").unwrap().remove(0);
        assert!(db.next_todo().unwrap().is_none());
        t.title = "已下单".into();
        db.change_todo("save", &t).unwrap();
        db.change_todo("toggle", &t).unwrap();
        assert!(db.todos(1, "").unwrap().is_empty());
        assert_eq!(db.todos(2, "下单").unwrap().len(), 1);
        db.change_todo("delete", &t).unwrap();
        assert!(db.todos(0, "").unwrap().is_empty());
    }
    #[test]
    fn alarm_validation_snooze_and_dismiss() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let mut t = TodoItem {
            title: "约会".into(),
            due: "2025-02-29 09:00".into(),
            lead: 30,
            ..Default::default()
        };
        assert!(db.change_todo("save", &t).is_err());
        t.due = "2024-02-29 00:15".into();
        db.change_todo("save", &t).unwrap();
        let mut t = db.next_todo().unwrap().unwrap();
        assert_eq!(t.alarm, "2024-02-28 23:45");
        db.change_todo("later", &t).unwrap();
        assert!(db.next_todo().unwrap().is_none());
        assert!(db.change_todo("dismiss", &t).is_err());
        t.lead = 0;
        db.change_todo("save", &t).unwrap();
        t = db.next_todo().unwrap().unwrap();
        db.change_todo("dismiss", &t).unwrap();
        db.change_todo("save", &t).unwrap();
        assert!(db.next_todo().unwrap().is_none());
        t.lead = 5;
        db.change_todo("save", &t).unwrap();
        db.change_todo("finish", &db.next_todo().unwrap().unwrap())
            .unwrap();
        assert_eq!(db.todos(2, "").unwrap().len(), 1);
        assert!(db.next_todo().unwrap().is_none());
    }
}

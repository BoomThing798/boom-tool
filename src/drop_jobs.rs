//! OLE 的接口留在窗口线程；仅把本地路径和身份发给串行收纳线程。
use crate::{collection, identity, storage::Storage};
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, S_OK},
        System::{Com::IDataObject, Ole::DROPEFFECT_NONE},
        UI::Shell::IDataObjectAsyncCapability,
    },
    core::Interface,
};

pub struct Change {
    pub from: PathBuf,
    pub entry: Option<crate::desktop::Entry>,
}
type Outcome = Result<Vec<Change>, String>;

enum Work {
    Collect(Vec<(PathBuf, String)>),
    Release {
        path: PathBuf,
        key: String,
        point: (i32, i32),
    },
}

impl Work {
    fn run(self, store: &Storage, id: i64) -> Outcome {
        match self {
            Self::Collect(items) => collection::collect_checked(store, items, id)?
                .into_iter()
                .map(|(from, to)| {
                    Ok(Change {
                        from,
                        entry: Some(crate::desktop::inspect(&to)?),
                    })
                })
                .collect(),
            Self::Release { path, key, point } => {
                if identity::key(&path)? != key {
                    return Err("文件已被替换，保留现状".into());
                }
                collection::drop_to_desktop(store, &path, point)?;
                Ok(vec![Change {
                    from: path,
                    entry: None,
                }])
            }
        }
    }
}
struct Job {
    id: i64,
    work: Work,
    done: Sender<Outcome>,
}
struct Pending {
    id: i64,
    outbound: bool,
    operation: Option<(IDataObject, IDataObjectAsyncCapability)>,
    result: Receiver<Outcome>,
}

pub struct Jobs {
    sender: Sender<Job>,
    pending: RefCell<VecDeque<Pending>>,
}

impl Jobs {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        let (sender, rx) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("desktop-drop".into())
            .spawn(move || {
                let mut db = None;
                for job in rx {
                    let outcome = (|| {
                        if db.is_none() {
                            db = Some(Storage::open(&root)?);
                        }
                        let store = db.as_ref().unwrap();
                        job.work.run(store, job.id)
                    })();
                    let _ = job.done.send(outcome);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            sender,
            pending: RefCell::default(),
        })
    }

    pub fn submit(&self, id: i64, data: &IDataObject, paths: &[PathBuf]) -> Result<bool, String> {
        if !paths.iter().all(|path|matches!(path.components().next(),
            Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))) {
            return Ok(false);
        }
        // 在交还控制权前固定原件身份。无法核验的来源保留同步处理。
        let Ok(items) = paths
            .iter()
            .map(|p| identity::key(p).map(|key| (p.clone(), key)))
            .collect::<Result<Vec<_>, _>>()
        else {
            return Ok(false);
        };
        // CF_HDROP 已完整读入。未开启 OLE 异步模式时，返回 NONE，不再访问来源
        // 的 COM 对象；由应用按已核验的本地文件身份自行完成移动。
        let operation = data
            .cast::<IDataObjectAsyncCapability>()
            .ok()
            .filter(|op| unsafe { op.GetAsyncMode() }.is_ok_and(|v| v.as_bool()))
            .filter(|op| unsafe { op.StartOperation(None) }.is_ok())
            .map(|op| (data.clone(), op));
        let (done, result) = mpsc::channel();
        if self
            .sender
            .send(Job {
                id,
                work: Work::Collect(items),
                done,
            })
            .is_err()
        {
            if let Some((_, op)) = operation {
                unsafe {
                    let _ = op.EndOperation(E_FAIL, None, 0);
                }
            }
            return Err("收纳线程不可用，文件仍在原处".into());
        }
        self.pending.borrow_mut().push_back(Pending {
            id,
            outbound: false,
            operation,
            result,
        });
        Ok(true)
    }
    pub fn move_group(&self, id: i64, paths: &[PathBuf]) -> Result<(), String> {
        let items = paths
            .iter()
            .map(|p| identity::key(p).map(|key| (p.clone(), key)))
            .collect::<Result<Vec<_>, _>>()?;
        self.enqueue(id, Work::Collect(items), false)
    }
    pub fn move_icon(
        &self,
        id: i64,
        path: &std::path::Path,
        desktop: Option<(i32, i32)>,
    ) -> Result<(), String> {
        let key = identity::key(path)?;
        let work = match desktop {
            Some(point) => Work::Release {
                path: path.to_owned(),
                key,
                point,
            },
            None => Work::Collect(vec![(path.to_owned(), key)]),
        };
        self.enqueue(id, work, desktop.is_some())
    }
    fn enqueue(&self, id: i64, work: Work, outbound: bool) -> Result<(), String> {
        let (done, result) = mpsc::channel();
        self.sender
            .send(Job { id, work, done })
            .map_err(|_| "移动线程不可用")?;
        self.pending.borrow_mut().push_back(Pending {
            id,
            outbound,
            operation: None,
            result,
        });
        Ok(())
    }
    pub fn busy(&self) -> bool {
        !self.pending.borrow().is_empty()
    }
    pub fn active(&self, id: i64) -> bool {
        self.pending
            .borrow()
            .iter()
            .any(|p| p.id == id && !p.outbound)
    }
    pub fn next(&self, wait: bool) -> Option<(i64, Outcome)> {
        let mut pending = self.pending.borrow_mut();
        let rx = &pending.front()?.result;
        let result = if wait {
            rx.recv().ok()
        } else {
            match rx.try_recv() {
                Ok(v) => Some(v),
                Err(TryRecvError::Empty) => return None,
                Err(_) => None,
            }
        }
        .unwrap_or_else(|| Err("收纳中断，请核对原件位置".into()));
        let item = pending.pop_front()?;
        drop(pending);
        if let Some((source, op)) = item.operation {
            let hr = if result.is_ok() {
                crate::drop_target::completed(&source);
                S_OK
            } else {
                E_FAIL
            };
            // 目标端已移动文件，无论成功与否都不要求来源删除。
            unsafe {
                let _ = op.EndOperation(hr, None, DROPEFFECT_NONE.0);
            }
        }
        Some((item.id, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_icon_moves_return_actual_names_and_preserve_origin() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("db");
        let db = Storage::open(&root).unwrap();
        let a = collection::create(&db, "工具", 0).unwrap();
        let b = collection::create(&db, "测试", 1).unwrap();
        let source = temp.path().join("文档.txt");
        std::fs::write(&source, b"test").unwrap();
        collection::move_items(&db, std::slice::from_ref(&source), Some(a)).unwrap();
        let from = collection::directory(&db, a).unwrap().join("文档.txt");
        let existing = collection::directory(&db, b).unwrap().join("文档.txt");
        std::fs::write(&existing, b"untouched").unwrap();
        let jobs = Jobs::new(root).unwrap();
        jobs.move_icon(b, &from, None).unwrap();
        assert!(jobs.busy() && jobs.active(b));
        let (group, result) = jobs.next(true).unwrap();
        assert_eq!(group, b);
        let changes = result.unwrap();
        assert_eq!(changes[0].from, from);
        let dst = &changes[0].entry.as_ref().unwrap().path;
        assert_ne!(dst, &existing);
        assert_eq!(std::fs::read(&existing).unwrap(), b"untouched");
        assert_eq!(db.origin(dst).unwrap().as_ref(), Some(&source));
        assert!(!jobs.busy());
        collection::move_items(&db, std::slice::from_ref(dst), None).unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"test");
    }
}

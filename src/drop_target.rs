//! OLE 拖动图像和完成通知由窗口线程管理，支持异步操作的来源交给收纳线程。
use std::{
    cell::Cell,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, PathBuf, Prefix},
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};
use windows::Win32::{
    Foundation::POINT,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper},
};
use windows::{
    Win32::{
        Foundation::{DRAGDROP_E_ALREADYREGISTERED, E_POINTER, HANDLE, HWND, POINTL, S_OK},
        System::{
            Com::{
                DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
            },
            DataExchange::RegisterClipboardFormatW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget,
                IDropTarget_Impl, MK_ALT, OleInitialize, OleUninitialize, RegisterDragDrop,
                ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::{MK_CONTROL, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Shell::{
                CFSTR_LOGICALPERFORMEDDROPEFFECT, CFSTR_PERFORMEDDROPEFFECT, DragQueryFileW, HDROP,
            },
            WindowsAndMessaging::{GetPropW, GetWindowThreadProcessId, RemovePropW, SetPropW},
        },
    },
    core::{Error, PCWSTR, Ref, Result as ComResult, implement, w},
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

const MARKER: PCWSTR = w!("BoomTool.BoxDropTarget.1");
static NEXT_TOKEN: AtomicUsize = AtomicUsize::new(1);
type MoveResult = Result<usize, String>;

fn owned(hwnd: HWND) -> bool {
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id() && tid == unsafe { GetCurrentThreadId() }
}

struct OleGuard;
impl Drop for OleGuard {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

pub struct DropTarget {
    hwnd: HWND,
    token: HANDLE,
    hover: Rc<Cell<bool>>,
    incoming: Receiver<MoveResult>,
    pub(crate) sink: IDropTarget,
    _ole: OleGuard,
}

impl DropTarget {
    /// 仅传入自己创建的格子 HWND。在窗口销毁前释放此对象。
    pub fn attach(
        hwnd: isize,
        id: i64,
        jobs: Rc<crate::drop_jobs::Jobs>,
        handler: impl Fn(Vec<PathBuf>) -> MoveResult + 'static,
    ) -> Result<Self, String> {
        let hwnd = HWND(hwnd as *mut _);
        if !owned(hwnd) {
            return Err("仅可为当前线程创建的格子注册拖放".into());
        }
        if !unsafe { GetPropW(hwnd, MARKER) }.is_invalid() {
            return Err("此格子已注册拖放".into());
        }
        unsafe { OleInitialize(None) }.map_err(|e| format!("无法初始化拖放（{e}）"))?;
        let ole = OleGuard;
        let hover = Rc::new(Cell::new(false));
        let helper =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        let (sink, incoming) = make_sink(
            hover.clone(),
            handler,
            Some(Native {
                hwnd,
                id,
                jobs,
                helper,
            }),
        );
        let token = HANDLE(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed) as *mut _);
        unsafe {
            SetPropW(hwnd, MARKER, Some(token)).map_err(|e| format!("无法标记拖放窗口（{e}）"))?;
            // Winit 默认会先注册自己的接收器。只有明确发生冲突时才替换它。
            let result = RegisterDragDrop(hwnd, &sink).or_else(|error| {
                if error.code() != DRAGDROP_E_ALREADYREGISTERED {
                    return Err(error);
                }
                RevokeDragDrop(hwnd)?;
                RegisterDragDrop(hwnd, &sink)
            });
            if let Err(error) = result {
                let _ = RemovePropW(hwnd, MARKER);
                return Err(format!("格子无法接收文件拖放（{error}）"));
            }
        }
        // RegisterDragDrop 持有 sink 的 COM 引用，RevokeDragDrop 时释放。
        Ok(Self {
            hwnd,
            token,
            hover,
            incoming,
            sink,
            _ole: ole,
        })
    }

    pub fn next(&self) -> Option<MoveResult> {
        self.incoming.try_recv().ok()
    }

    pub fn hovering(&self) -> bool {
        self.hover.get()
    }
}

impl Drop for DropTarget {
    fn drop(&mut self) {
        // Winit 可能已经销毁窗口，甚至相同 HWND 已被另一个窗口复用。
        unsafe {
            if owned(self.hwnd) && GetPropW(self.hwnd, MARKER) == self.token {
                let _ = RevokeDragDrop(self.hwnd);
                let _ = RemovePropW(self.hwnd, MARKER);
            }
        }
    }
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        // CF_HDROP 来自 IDataObject，必须遵循 pUnkForRelease 的约定，不能再调用 DragFinish。
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn paths(data: &IDataObject) -> Option<Vec<PathBuf>> {
    let medium = Medium(unsafe { data.GetData(&format()) }.ok()?);
    if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return None;
    }
    let handle = HDROP(unsafe { medium.0.u.hGlobal }.0);
    if handle.is_invalid() {
        return None;
    }
    let count = unsafe { DragQueryFileW(handle, u32::MAX, None) };
    let mut names = Vec::new();
    let mut buf = Vec::new();
    for i in 0..count {
        let length = unsafe { DragQueryFileW(handle, i, None) };
        if !(1..=32767).contains(&length) {
            return None;
        }
        buf.resize(length as usize + 1, 0);
        if unsafe { DragQueryFileW(handle, i, Some(&mut buf)) } != length {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&buf[..length as usize]));
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return None;
        };
        if !path.is_absolute()
            || !matches!(
                prefix.kind(),
                Prefix::Disk(_)
                    | Prefix::UNC(_, _)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::VerbatimUNC(_, _)
            )
        {
            return None;
        }
        names.push(path);
    }
    (!names.is_empty()).then_some(names)
}

// Ctrl、Ctrl+Shift、Alt 或右键拖动均不表示用户明确选择了移动。
fn can_move(allowed: DROPEFFECT, keys: MODIFIERKEYS_FLAGS) -> bool {
    allowed.contains(DROPEFFECT_MOVE) && keys.0 & (MK_CONTROL.0 | MK_ALT | MK_RBUTTON.0) == 0
}

fn shell_format(name: PCWSTR) -> Option<FORMATETC> {
    let id = unsafe { RegisterClipboardFormatW(name) };
    (id != 0).then(|| FORMATETC {
        cfFormat: id as u16,
        ..format()
    })
}

// 可移动的 HGLOBAL 装一个 DWORD。SetData 成功后由来源负责释放，失败时 Medium 释放。
fn notify_source(data: &IDataObject, name: PCWSTR, effect: DROPEFFECT) {
    let Some(fmt) = shell_format(name) else {
        return;
    };
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) else {
            return;
        };
        let medium = Medium(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: mem },
            ..Default::default()
        });
        let ptr = GlobalLock(mem).cast::<u32>();
        if ptr.is_null() {
            return;
        }
        ptr.write(effect.0);
        let _ = GlobalUnlock(mem);
        if data.SetData(&fmt, &medium.0, true).is_ok() {
            std::mem::forget(medium);
        }
    }
}

pub(crate) fn completed(data: &IDataObject) {
    notify_source(data, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE);
    notify_source(data, CFSTR_LOGICALPERFORMEDDROPEFFECT, DROPEFFECT_MOVE);
}

struct Native {
    hwnd: HWND,
    id: i64,
    jobs: Rc<crate::drop_jobs::Jobs>,
    helper: Option<IDropTargetHelper>,
}

#[implement(IDropTarget, Agile = false)]
struct FileSink {
    native: Option<Native>,
    accepts: Cell<bool>,
    hover: Rc<Cell<bool>>,
    handler: Box<dyn Fn(Vec<PathBuf>) -> MoveResult>,
    outgoing: Sender<MoveResult>,
}

#[cfg(test)]
fn file_sink(
    hover: Rc<Cell<bool>>,
    handler: impl Fn(Vec<PathBuf>) -> MoveResult + 'static,
) -> (IDropTarget, Receiver<MoveResult>) {
    make_sink(hover, handler, None)
}

fn make_sink(
    hover: Rc<Cell<bool>>,
    handler: impl Fn(Vec<PathBuf>) -> MoveResult + 'static,
    native: Option<Native>,
) -> (IDropTarget, Receiver<MoveResult>) {
    let (outgoing, incoming) = mpsc::channel();
    let sink = FileSink {
        native,
        accepts: Cell::new(false),
        hover,
        handler: Box::new(handler),
        outgoing,
    };
    (sink.into(), incoming)
}

impl IDropTarget_Impl for FileSink_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        result: *mut DROPEFFECT,
    ) -> ComResult<()> {
        // 悬停只查询格式，不提取列表、不访问文件系统。
        let offered = unsafe { result.as_ref() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let supported = offered.contains(DROPEFFECT_MOVE)
            && !keys.contains(MK_RBUTTON)
            && data
                .as_ref()
                .is_some_and(|d| unsafe { d.QueryGetData(&format()) } == S_OK);
        self.accepts.set(supported);
        if supported {
            crate::scheduler::wake();
        }
        let out = unsafe { result.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        *out = if supported && can_move(*out, keys) {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_NONE
        };
        self.hover.set(*out != DROPEFFECT_NONE);
        if let Some(n) = &self.native
            && let Some(helper) = &n.helper
            && let Some(data) = data.as_ref()
        {
            unsafe {
                let _ = helper.DragEnter(n.hwnd, data, &POINT { x: pt.x, y: pt.y }, *out);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        result: *mut DROPEFFECT,
    ) -> ComResult<()> {
        let out = unsafe { result.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        *out = if self.accepts.get() && can_move(*out, keys) {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_NONE
        };
        self.hover.set(*out != DROPEFFECT_NONE);
        if let Some(helper) = self.native.as_ref().and_then(|n| n.helper.as_ref()) {
            unsafe {
                let _ = helper.DragOver(&POINT { x: pt.x, y: pt.y }, *out);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> ComResult<()> {
        if let Some(helper) = self.native.as_ref().and_then(|n| n.helper.as_ref()) {
            unsafe {
                let _ = helper.DragLeave();
            }
        }
        self.hover.set(false);
        self.accepts.set(false);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        result: *mut DROPEFFECT,
    ) -> ComResult<()> {
        let hovered = self.hover.replace(false);
        let accepted = self.accepts.replace(false);
        let out = unsafe { result.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let moving = accepted && hovered && can_move(*out, keys);
        // Shell 的 optimized move 协议：目标端已负责完整移动，绝不能再返回
        // MOVE 要求来源删除原路径。即使来源不支持 SetData，也保持 NONE。
        // https://learn.microsoft.com/windows/win32/shell/datascenarios#handling-optimized-move-operations
        *out = DROPEFFECT_NONE;
        if let Some(helper) = self.native.as_ref().and_then(|n| n.helper.as_ref()) {
            unsafe {
                if let Some(data) = data.as_ref() {
                    let _ = helper.Drop(
                        data,
                        &POINT { x: pt.x, y: pt.y },
                        if moving {
                            DROPEFFECT_MOVE
                        } else {
                            DROPEFFECT_NONE
                        },
                    );
                } else {
                    let _ = helper.DragLeave();
                }
            }
        }
        if !moving {
            return Ok(());
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let data = data.as_ref().ok_or("未收到拖入的文件")?;
            let files = paths(data).ok_or("无法读取拖入的文件路径")?;
            if let Some(n) = &self.native
                && n.jobs.submit(n.id, data, &files)?
            {
                return Ok(None);
            }
            let total = files.len();
            let count = (self.handler)(files)?;
            if count != total {
                return Err(format!("未完整收纳，已移动 {count} / {total} 项"));
            }
            completed(data);
            Ok(Some(count))
        }))
        .unwrap_or_else(|_| Err("收纳过程中发生异常，请检查原目录和分组目录".into()));
        if let Some(outcome) = outcome.transpose() {
            let _ = self.outgoing.send(outcome);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    use windows::{
        Win32::{
            System::{
                Memory::GlobalSize,
                Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK},
                SystemServices::MK_SHIFT,
            },
            UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
        },
        core::HSTRING,
    };

    // 仅向进程内的 COM 接收器投递临时文件，不注册真实桌面窗口。
    fn ole() -> OleGuard {
        unsafe { OleInitialize(None).unwrap() };
        OleGuard
    }

    fn source(path: &Path) -> IDataObject {
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).unwrap();
            item.BindToHandler(None, &BHID_DataObject).unwrap()
        }
    }

    fn read_effect(data: &IDataObject, name: PCWSTR) -> Option<DROPEFFECT> {
        let fmt = shell_format(name)?;
        unsafe {
            let medium = Medium(data.GetData(&fmt).ok()?);
            if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
                return None;
            }
            let mem = medium.0.u.hGlobal;
            if GlobalSize(mem) < size_of::<u32>() {
                return None;
            }
            let ptr = GlobalLock(mem).cast::<u32>();
            if ptr.is_null() {
                return None;
            }
            let effect = DROPEFFECT(ptr.read());
            let _ = GlobalUnlock(mem);
            Some(effect)
        }
    }

    #[test]
    fn asynchronous_batches_preserve_owner_and_complete_in_order() {
        use windows::{Win32::UI::Shell::IDataObjectAsyncCapability, core::Interface};
        let _ole = ole();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("storage");
        let db = crate::storage::Storage::open(&root).unwrap();
        let group = crate::collection::create(&db, "测试", 0).unwrap();
        let jobs = crate::drop_jobs::Jobs::new(root).unwrap();
        let mut sources = vec![];
        for index in 0..3 {
            let path = temp.path().join(format!("文件{index}.txt"));
            fs::write(&path, b"test").unwrap();
            let object = source(&path);
            let op = object.cast::<IDataObjectAsyncCapability>().unwrap();
            unsafe {
                op.SetAsyncMode(index != 1).unwrap();
            }
            assert!(
                jobs.submit(group, &object, std::slice::from_ref(&path))
                    .unwrap()
            );
            sources.push((path, object, op));
        }
        let dir = crate::collection::directory(&db, group).unwrap();
        for (path, object, op) in sources {
            let (id, result) = jobs.next(true).unwrap();
            assert_eq!(id, group);
            let changes = result.unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].from, path);
            assert_eq!(
                changes[0].entry.as_ref().unwrap().path,
                dir.join(path.file_name().unwrap())
            );
            assert!(!unsafe { op.InOperation().unwrap() }.as_bool());
            assert_ne!(
                read_effect(&object, CFSTR_PERFORMEDDROPEFFECT),
                Some(DROPEFFECT_MOVE)
            );
            let dest = dir.join(path.file_name().unwrap());
            assert!(!path.exists() && dest.exists());
            assert_eq!(db.origin(&dest).unwrap(), Some(path));
        }
        assert!(!jobs.busy());
    }

    #[test]
    fn shell_file_is_moved_before_drop_returns_and_source_must_not_delete() {
        let _ole = ole();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("会议 记录.txt");
        let dst = dir.path().join("工作组").join("会议 记录.txt");
        fs::write(&src, b"real file").unwrap();
        fs::create_dir(dst.parent().unwrap()).unwrap();
        let data = source(&src);
        let hover = Rc::new(Cell::new(false));
        let target = dst.clone();
        let expected = src.canonicalize().unwrap();
        let (sink, incoming) = file_sink(hover.clone(), move |paths| {
            let [file] = paths.as_slice() else {
                return Err("拖放路径数量错误".into());
            };
            if file.canonicalize().map_err(|e| e.to_string())? != expected {
                return Err("拖放路径不正确".into());
            }
            fs::rename(file, &target).map_err(|e| e.to_string())?;
            Ok(1)
        });
        let pt = POINTL::default();
        let all = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
        let mut effect = all;
        unsafe {
            sink.DragEnter(&data, MK_SHIFT, pt, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_MOVE);
            assert!(hover.get());
            sink.DragLeave().unwrap();
            assert!(!hover.get());
            assert!(incoming.try_recv().is_err());
            assert!(src.exists() && !dst.exists());
            effect = all;
            sink.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)
                .unwrap();
            effect = all;
            sink.DragOver(MK_CONTROL, pt, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(!hover.get());
            effect = all;
            sink.DragOver(MK_SHIFT, pt, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_MOVE);
            assert!(src.exists());
            effect = all;
            sink.Drop(&data, MK_SHIFT, pt, &mut effect).unwrap();
        }
        assert!(!hover.get());
        assert_eq!(effect, DROPEFFECT_NONE);
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"real file");
        assert_eq!(incoming.try_recv().unwrap(), Ok(1));
        assert!(incoming.try_recv().is_err());
        assert_eq!(
            read_effect(&data, CFSTR_PERFORMEDDROPEFFECT),
            Some(DROPEFFECT_NONE)
        );
        assert_eq!(
            read_effect(&data, CFSTR_LOGICALPERFORMEDDROPEFFECT),
            Some(DROPEFFECT_MOVE)
        );
    }

    #[test]
    fn native_shortcut_and_folder_move_to_bin_then_restore_without_touching_target() {
        use crate::{collection, storage::Storage};
        use windows::{
            Win32::{
                System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile},
                UI::Shell::{IShellLinkW, ShellLink},
            },
            core::Interface,
        };
        let _ole = ole();
        let tmp = tempfile::tempdir().unwrap();
        let desktop = tmp.path().join("桌面");
        let folder = desktop.join("工程");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("说明.txt"), "内容").unwrap();
        let target = tmp.path().join("程序文档.txt");
        let link = desktop.join("打开文档.lnk");
        fs::write(&target, "只移动链接").unwrap();
        unsafe {
            let shortcut: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shortcut.SetPath(&HSTRING::from(target.as_path())).unwrap();
            let persist: IPersistFile = shortcut.cast().unwrap();
            persist.Save(&HSTRING::from(link.as_path()), true).unwrap();
        }
        let original = fs::read(&link).unwrap();
        let db = Rc::new(Storage::open(&tmp.path().join("data")).unwrap());
        let id = collection::create(&db, "项目", 0).unwrap();
        let bin = collection::directory(&db, id).unwrap();
        let store = db.clone();
        let (sink, results) = file_sink(Rc::new(Cell::new(false)), move |paths| {
            collection::move_items(&store, &paths, Some(id))
        });
        for path in [&link, &folder] {
            let data = source(path);
            let mut effect = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
            unsafe {
                sink.DragEnter(&data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
                    .unwrap();
                assert_eq!(effect, DROPEFFECT_MOVE);
                sink.Drop(&data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
                    .unwrap();
            }
            assert_eq!(results.try_recv().unwrap(), Ok(1));
            assert!(!path.exists());
            assert_eq!(fs::read_to_string(&target).unwrap(), "只移动链接");
        }
        let stored = bin.join("打开文档.lnk");
        assert_eq!(fs::read(&stored).unwrap(), original);
        assert_eq!(
            fs::read_to_string(bin.join("工程/说明.txt")).unwrap(),
            "内容"
        );
        assert_eq!(
            collection::move_items(&db, &[stored, bin.join("工程")], None),
            Ok(2)
        );
        assert_eq!(fs::read(&link).unwrap(), original);
        assert_eq!(fs::read_to_string(folder.join("说明.txt")).unwrap(), "内容");
        assert_eq!(fs::read_to_string(target).unwrap(), "只移动链接");
    }

    #[test]
    fn unsupported_source_and_forced_copy_or_link_do_not_invoke_handler() {
        let _ole = ole();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("保持原位.txt");
        fs::write(&src, b"unchanged").unwrap();
        let data = source(&src);
        let hover = Rc::new(Cell::new(false));
        let calls = Rc::new(Cell::new(0));
        let observed = calls.clone();
        let (sink, incoming) = file_sink(hover.clone(), move |_| {
            observed.set(observed.get() + 1);
            Ok(1)
        });
        let pt = POINTL::default();
        let all = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
        let none = MODIFIERKEYS_FLAGS(0);
        for (offered, start, final_effect, end) in [
            (DROPEFFECT_COPY, none, all, none),
            (DROPEFFECT_LINK, none, all, none),
            (all, none, DROPEFFECT_COPY, none),
            (all, none, all, MK_CONTROL),
            (all, none, all, MK_CONTROL | MK_SHIFT),
            (all, none, all, MODIFIERKEYS_FLAGS(MK_ALT)),
            (all, MK_RBUTTON, all, none),
        ] {
            let mut effect = offered;
            unsafe {
                sink.DragEnter(&data, start, pt, &mut effect).unwrap();
                if offered != all || start == MK_RBUTTON {
                    assert!(!hover.get());
                    assert_eq!(effect, DROPEFFECT_NONE);
                }
                effect = final_effect;
                sink.Drop(&data, end, pt, &mut effect).unwrap();
            }
            assert!(!hover.get());
            assert_eq!(effect, DROPEFFECT_NONE);
        }
        assert_eq!(calls.get(), 0);
        assert!(incoming.try_recv().is_err());
        assert_eq!(fs::read(&src).unwrap(), b"unchanged");
    }

    #[test]
    fn failed_incomplete_and_panicking_handlers_never_report_success() {
        let _ole = ole();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("失败.txt");
        fs::write(&src, b"still present").unwrap();
        for case in 0..3 {
            let data = source(&src);
            let before = read_effect(&data, CFSTR_LOGICALPERFORMEDDROPEFFECT);
            let (sink, incoming) = file_sink(Rc::new(Cell::new(false)), move |_| match case {
                0 => Err("目标不可写".into()),
                1 => Ok(0),
                _ => panic!("模拟外部收纳回调异常"),
            });
            let mut effect = DROPEFFECT_MOVE;
            let pt = POINTL::default();
            unsafe {
                sink.DragEnter(&data, MK_SHIFT, pt, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_MOVE);
                sink.Drop(&data, MK_SHIFT, pt, &mut effect).unwrap();
            }
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(incoming.try_recv().unwrap().is_err());
            assert_eq!(read_effect(&data, CFSTR_LOGICALPERFORMEDDROPEFFECT), before);
            assert_eq!(fs::read(&src).unwrap(), b"still present");
        }
    }
}

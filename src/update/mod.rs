mod install;
use std::sync::atomic::{AtomicBool, Ordering};
static RESTARTING: AtomicBool = AtomicBool::new(false);
pub fn restarting() -> bool {
    RESTARTING.load(Ordering::Acquire)
}
mod release;
use crate::{AppWindow, i18n::choose};
pub use install::finish;
use release::Package;

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
type Download = Result<Option<Package>, ()>;
pub struct Updater {
    next: Instant,
    pending: Option<mpsc::Receiver<Download>>,
    ready: Option<Package>,
    manual: bool,
    prompt: bool,
    confirmation: Option<mpsc::Receiver<bool>>,
    approved: bool,
    status: (&'static str, &'static str),
}
impl Updater {
    pub fn new() -> Self {
        Self {
            next: Instant::now() + Duration::from_secs(5),
            pending: None,
            ready: None,
            manual: false,
            prompt: false,
            confirmation: None,
            approved: false,
            status: ("", ""),
        }
    }
    pub fn tick(&mut self, w: &AppWindow, busy: bool) {
        let request = w.get_update_request();
        if request != 0 {
            w.set_update_request(0);
        }
        let auto = w.get_options().auto_update && std::env::var_os("BOOM_TOOL_DATA_DIR").is_none();
        if !auto && !self.manual {
            if self.pending.take().is_some() {
                self.status = ("", "");
            }
            self.prompt = false;
        }
        if self.ready.is_none()
            && self.pending.is_none()
            && (request == 1 || auto && Instant::now() >= self.next)
        {
            self.next = Instant::now() + Duration::from_secs(21600);
            self.manual = request == 1;
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            self.status = (
                "正在检查并下载更新…",
                "Checking for updates and downloading…",
            );
            std::thread::spawn(move || {
                let _ = tx.send(release::check());
            });
        }
        if let Some(rx) = &self.pending
            && let Ok(result) = rx.try_recv()
        {
            self.pending = None;
            self.status = match result {
                Ok(None) => ("已是最新版本", "Up to date"),
                Err(_) => (
                    "检查、下载或校验失败，请稍后重试",
                    "Check, download or verification failed. Try again later.",
                ),
                Ok(Some(pkg)) => {
                    self.ready = Some(pkg);
                    self.prompt = true;
                    w.set_update_ready(true);
                    (
                        "新版已下载并通过 SHA-256 校验",
                        "Download verified with SHA-256",
                    )
                }
            };
        }
        if request == 2 && self.confirmation.is_none() && !self.approved {
            self.prompt = true;
            self.manual = true;
        }
        if let Some(pkg) = &self.ready {
            if self.prompt && !busy && self.confirmation.is_none() {
                self.prompt = false;
                let message = format!(
                    "v{} {}",
                    pkg.version,
                    choose(
                        "已下载并校验。现在安装并重启？",
                        "is ready. Install and restart now?"
                    )
                );
                // 原生确认框运行自己的消息循环，不能占用 Slint 的事件线程。
                let (tx, rx) = mpsc::channel();
                self.confirmation = Some(rx);
                std::thread::spawn(move || {
                    let answer = rfd::MessageDialog::new()
                        .set_title("Boom Desktop")
                        .set_description(message)
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show();
                    let _ = tx.send(answer == rfd::MessageDialogResult::Yes);
                });
            }
            if let Some(rx) = &self.confirmation {
                match rx.try_recv() {
                    Ok(yes) => {
                        self.approved = yes;
                        self.confirmation = None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => self.confirmation = None,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            // 等待用户确认期间可能又开始了收纳操作。
            if self.approved && !busy {
                self.approved = false;
                match install::restart(&pkg.bytes) {
                    Ok(()) => {
                        if slint::quit_event_loop().is_ok() {
                            RESTARTING.store(true, Ordering::Release);
                        }
                    }
                    Err(_) => {
                        self.status = (
                            "无法替换程序，请从发布页下载安装包",
                            "Cannot replace the app. Download setup from Releases.",
                        )
                    }
                }
            }
        }
        let status = choose(self.status.0, self.status.1);
        if w.get_update_status() != status {
            w.set_update_status(status.into());
        }
    }
}

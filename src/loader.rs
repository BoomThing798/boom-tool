//! 两个工作线程共用当前批次的队列。每次扫描更换结果通道，旧结果不会错配到新下标。
use crate::{desktop::Entry, shell};
use image::RgbaImage;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

type Ready = (usize, RgbaImage);
type Shared = Arc<(Mutex<Option<Batch>>, Condvar)>;

struct Batch {
    jobs: VecDeque<(PathBuf, Vec<usize>)>,
    output: SyncSender<Ready>,
}

pub struct Loader {
    shared: Shared,
    ready: Receiver<Ready>,
}

impl Loader {
    pub fn new() -> Self {
        let (output, ready) = mpsc::sync_channel(32);
        let batch = Batch {
            jobs: VecDeque::new(),
            output,
        };
        let shared = Arc::new((Mutex::new(Some(batch)), Condvar::new()));
        for _ in 0..2 {
            let queue = shared.clone();
            thread::spawn(move || worker(queue));
        }
        Self { shared, ready }
    }

    pub fn request(&mut self, items: &[Entry], missing: impl Fn(&Entry) -> bool) {
        let mut jobs = VecDeque::new();
        let mut slots = HashMap::new();
        for (index, entry) in items.iter().enumerate() {
            if !missing(entry) {
                continue;
            }
            let slot = *slots.entry(&entry.path).or_insert_with(|| {
                jobs.push_back((entry.path.clone(), Vec::new()));
                jobs.len() - 1
            });
            jobs[slot].1.push(index);
        }
        // 限制未显示的图标数量。丢弃旧接收端也会唤醒等待写入的工作线程。
        let (output, ready) = mpsc::sync_channel(32);
        *self.shared.0.lock().unwrap() = Some(Batch { jobs, output });
        self.ready = ready;
        self.shared.1.notify_all();
    }

    pub fn next(&self) -> Option<(usize, RgbaImage)> {
        self.ready.try_recv().ok()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        *self.shared.0.lock().unwrap() = None;
        self.shared.1.notify_all();
    }
}

fn worker(shared: Shared) {
    loop {
        let (path, mut indices, output) = {
            let mut state = shared.0.lock().unwrap();
            loop {
                let Some(batch) = state.as_mut() else { return };
                if let Some((path, indices)) = batch.jobs.pop_front() {
                    break (path, indices, batch.output.clone());
                }
                state = shared.1.wait(state).unwrap();
            }
        };
        // Shell 调用和结果发送均在队列锁之外进行。
        let Ok(icon) = shell::icon(&path, 96) else {
            continue;
        };
        let last = indices.pop().unwrap();
        for index in indices {
            if output.send((index, icon.clone())).is_err() {
                break;
            }
        }
        let _ = output.send((last, icon));
    }
}

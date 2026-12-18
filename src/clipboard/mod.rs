mod windows;
use crate::{BoxWindow, ClipRow, i18n::choose};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
enum Content {
    Text(String),
    Image {
        raw: Vec<u8>,
        width: usize,
        height: usize,
        thumbnail: Vec<u8>,
    },
}
impl Content {
    fn size(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Image { raw, .. } => raw.len(),
        }
    }
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Image { raw: a, .. }, Self::Image { raw: b, .. }) => a == b,
            _ => false,
        }
    }
}
struct Entry {
    id: i32,
    pinned: bool,
    data: Content,
}
type Read = mpsc::Receiver<Result<Option<Content>, ()>>;
#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    next_id: i32,
    sequence: Option<u32>,
    pending: Option<Read>,
    retries: u8,
    next: Option<Instant>,
    paused: bool,
    dirty: bool,
}
impl History {
    pub(crate) fn sample(&mut self) {
        self.paused = true;
        self.push(Content::Text("整理采购清单".into()), 60);
        self.push(Content::Text("周五 14:30 · 产品评审".into()), 60);
        self.entries[0].pinned = true;
    }
    fn push(&mut self, data: Content, limit: usize) {
        let pinned = self
            .entries
            .iter()
            .position(|i| i.data.same(&data))
            .is_some_and(|n| self.entries.remove(n).pinned);
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.insert(
            0,
            Entry {
                id: self.next_id,
                pinned,
                data,
            },
        );
        while self.entries.len() > limit
            || self.entries.iter().map(|e| e.data.size()).sum::<usize>() > 48 * 1024 * 1024
        {
            let index = self
                .entries
                .iter()
                .rposition(|e| !e.pinned)
                .unwrap_or(self.entries.len() - 1);
            self.entries.remove(index);
        }
        self.dirty = true;
    }
    pub fn tick(&mut self, ui: &BoxWindow, limit: usize) {
        if self.dirty {
            self.render(ui)
        }
        if self.paused || self.next.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.next = Some(Instant::now() + Duration::from_millis(150));
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(Some(data))) => {
                    self.retries = 0;
                    self.push(data, limit);
                    self.render(ui);
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(Err(_)) if self.retries < 3 => {
                    self.retries += 1;
                    self.sequence = Some(0);
                }
                _ => {
                    self.retries = 0;
                }
            }
            self.pending = None;
        }
        let seq = windows::sequence();
        if self.sequence.replace(seq).is_none_or(|old| old == seq) || seq == 0 {
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(windows::read(seq));
        });
    }
    pub fn command(&mut self, ui: &BoxWindow, cmd: &str, id: i32) {
        match cmd {
            "pause" | "clear" => {
                self.pending = None;
                self.sequence = Some(windows::sequence());
                if cmd == "pause" {
                    self.paused = !self.paused;
                } else {
                    self.entries.clear();
                }
            }
            "delete" => self.entries.retain(|e| e.id != id),
            "pin" | "copy" => {
                if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
                    if cmd == "pin" {
                        e.pinned = !e.pinned;
                    } else if windows::copy(&e.data) {
                        self.sequence = Some(windows::sequence());
                        ui.set_clip_message(choose("已复制", "Copied").into());
                    } else {
                        ui.set_clip_message(
                            choose("复制失败，请重试", "Copy failed, retry").into(),
                        );
                    }
                }
            }
            _ => {}
        }
        self.render(ui);
    }
    fn render(&mut self, ui: &BoxWindow) {
        let query = ui.get_clip_query().to_lowercase();
        let filter = ui.get_clip_filter();
        let mut rows = vec![];
        for e in &self.entries {
            let image = matches!(e.data, Content::Image { .. });
            if (filter == 1 && image) || (filter == 2 && !image) || (filter == 3 && !e.pinned) {
                continue;
            }
            let (label, picture) = match &e.data {
                Content::Text(t) => {
                    if !query.trim().is_empty() && !t.to_lowercase().contains(query.trim()) {
                        continue;
                    }
                    (
                        t.chars()
                            .take(130)
                            .collect::<String>()
                            .replace(['\n', '\r', '\t'], " "),
                        slint::Image::default(),
                    )
                }
                Content::Image {
                    width,
                    height,
                    thumbnail,
                    ..
                } => {
                    let name = format!("{} · {width} × {height}", choose("图片", "Image"));
                    if !name.to_lowercase().contains(query.trim()) {
                        continue;
                    }
                    (
                        name,
                        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
                            thumbnail, 32, 32,
                        )),
                    )
                }
            };
            rows.push(ClipRow {
                id: e.id,
                pinned: e.pinned,
                label: label.into(),
                picture,
                is_image: image,
            });
        }
        rows.sort_by_key(|r| !r.pinned);
        ui.set_clip_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
        ui.set_clip_paused(self.paused);
        self.dirty = false;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_deduplicates_and_protects_pins() {
        let mut h = History::default();
        h.push(Content::Text("a".into()), 2);
        h.entries[0].pinned = true;
        for s in ["b", "c", "a"] {
            h.push(Content::Text(s.into()), 2);
        }
        assert_eq!(h.entries.len(), 2);
        assert!(h.entries[0].pinned);
        assert!(h.entries[1].data.same(&Content::Text("c".into())));
    }
    #[test]
    fn rejects_truncated_bitmap() {
        let mut d = vec![0; 44];
        d[0] = 40;
        d[4] = 1;
        d[8] = 1;
        d[14] = 24;
        d[40] = 222;
        assert_eq!(windows::thumbnail(&d).unwrap().2[2], 222);
        assert!(windows::thumbnail(&d[..42]).is_none());
    }
}

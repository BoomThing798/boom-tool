use super::Action;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Clicks {
    deadline: Option<Instant>,
    ignore_release: bool,
}
impl Clicks {
    pub fn down(&mut self) {
        self.ignore_release = false;
    }
    pub fn double(&mut self) -> Action {
        self.deadline = None;
        self.ignore_release = true;
        Action::Desktop
    }
    // Explorer 双击后还可能补发一次 NIN_SELECT 或左键抬起。
    pub fn select(&mut self, now: Instant, interval: Duration) -> Option<Action> {
        if std::mem::take(&mut self.ignore_release) {
            return None;
        }
        let expired = self.poll(now);
        if self.deadline.take().is_some() {
            return Some(Action::Desktop);
        }
        self.deadline = Some(now + interval);
        expired
    }
    pub fn poll(&mut self, now: Instant) -> Option<Action> {
        if self.deadline.is_some_and(|end| now >= end) {
            self.deadline = None;
            Some(Action::Toggle)
        } else {
            None
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_cancels_toggle_and_consumes_release() {
        let mut c = Clicks::default();
        let t = Instant::now();
        let d = Duration::from_millis(400);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.double(), Action::Desktop);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.poll(t + d), None);
        c.down();
        assert_eq!(c.select(t + d, d), None);
        assert_eq!(c.poll(t + d + d), Some(Action::Toggle));
        assert_eq!(c.poll(t + d + d), None);
    }
    #[test]
    fn select_only_shell_also_handles_double() {
        let mut c = Clicks::default();
        let t = Instant::now();
        let d = Duration::from_millis(400);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.select(t + d / 2, d), Some(Action::Desktop));
        assert_eq!(c.poll(t + d), None);
    }
}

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
        // 兼容只发送选择通知的外壳。单击只用于识别双击，超时不执行动作。
        if self.deadline.take().is_some_and(|end| now < end) {
            return Some(Action::Desktop);
        }
        self.deadline = Some(now + interval);
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_consumes_extra_release() {
        let mut c = Clicks::default();
        let t = Instant::now();
        let d = Duration::from_millis(400);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.double(), Action::Desktop);
        assert_eq!(c.select(t, d), None);
        c.down();
        assert_eq!(c.select(t + d, d), None);
    }
    #[test]
    fn isolated_clicks_never_toggle_boxes() {
        let mut c = Clicks::default();
        let t = Instant::now();
        let d = Duration::from_millis(400);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.select(t + d, d), None);
        assert_eq!(c.select(t + d * 4, d), None);
    }
    #[test]
    fn select_only_shell_also_handles_double() {
        let mut c = Clicks::default();
        let t = Instant::now();
        let d = Duration::from_millis(400);
        assert_eq!(c.select(t, d), None);
        assert_eq!(c.select(t + d / 2, d), Some(Action::Desktop));
    }
}

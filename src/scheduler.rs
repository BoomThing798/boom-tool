//! One timer per UI event loop. Native and Slint callbacks can wake it without borrowing Workspace.
use slint::{Timer, TimerMode};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

const FAST: Duration = Duration::from_millis(16);
const IDLE: Duration = Duration::from_millis(100);
const GRACE: Duration = Duration::from_millis(350);
thread_local! {
    static CURRENT:RefCell<Weak<Scheduler>>=const {RefCell::new(Weak::new())};
}

pub struct Scheduler {
    timer: Timer,
    last: Cell<Instant>,
}

fn interval(since_input: Duration) -> Duration {
    if since_input < GRACE { FAST } else { IDLE }
}

impl Scheduler {
    pub fn start(mut tick: impl FnMut() -> bool + 'static) -> Rc<Self> {
        let clock = Rc::new(Self {
            timer: Timer::default(),
            last: Cell::new(Instant::now()),
        });
        let weak = Rc::downgrade(&clock);
        CURRENT.with(|c| c.replace(weak.clone()));
        clock.timer.start(TimerMode::Repeated, FAST, move || {
            let Some(clock) = weak.upgrade() else { return };
            if tick() {
                clock.last.set(Instant::now());
            }
            clock.schedule();
        });
        clock
    }
    fn schedule(&self) {
        let next = interval(self.last.get().elapsed());
        // Resetting a running timer on every mouse move would starve dispatch.
        if self.timer.interval() != next {
            self.timer.set_interval(next);
        }
    }
    pub fn stop(&self) {
        self.timer.stop();
    }
}

pub fn wake() {
    let _ = CURRENT.try_with(|c| {
        if let Some(clock) = c.borrow().upgrade() {
            clock.last.set(Instant::now());
            clock.schedule();
        }
    });
}

#[test]
fn grace_keeps_short_pauses_responsive() {
    assert_eq!(interval(Duration::ZERO), FAST);
    assert_eq!(interval(GRACE - Duration::from_millis(1)), FAST);
    assert_eq!(interval(GRACE), IDLE);
}

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::lock;

/// Time outside a session: idle unload, watchdogs, the age of a session.
/// Timeouts *inside* a session are counted in audio samples instead.
pub trait Clock: Send + Sync {
    /// Time since an arbitrary origin. Never goes back, ignores changes of the
    /// system time, and includes the time spent suspended.
    fn now(&self) -> Duration;

    /// Calls `wake` once, as soon as [`now`](Self::now) reaches `deadline`;
    /// right away if it already has.
    ///
    /// `wake` runs on any thread, the calling one included, so it should only
    /// post a message. There is no way to take it back: the receiver ignores
    /// what it no longer needs.
    fn schedule(&self, deadline: Duration, wake: Box<dyn FnOnce() + Send>);
}

/// Longest uninterrupted wait for a timer. The waits of the system do not
/// count the time spent suspended everywhere, so after a suspension a timer
/// can be late by this much.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// The clock of the system.
///
/// `std::time::Instant` is not enough: it stops during suspension on macOS and
/// not on Windows.
///
/// All timers share one thread, which exists only while there are any. Timers
/// still pending when the clock is dropped never fire.
#[derive(Default)]
pub struct SystemClock {
    timers: Arc<Timers>,
}

#[derive(Default)]
struct Timers {
    state: Mutex<TimerState>,
    changed: Condvar,
}

#[derive(Default)]
struct TimerState {
    pending: Vec<(Duration, Box<dyn FnOnce() + Send>)>,
    /// A thread is serving `pending`.
    served: bool,
}

impl SystemClock {
    /// The clock, without timers.
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for SystemClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemClock").finish_non_exhaustive()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        system_now()
    }

    fn schedule(&self, deadline: Duration, wake: Box<dyn FnOnce() + Send>) {
        if deadline <= system_now() {
            wake();
            return;
        }
        let mut state = lock(&self.timers.state);
        state.pending.push((deadline, wake));
        self.timers.changed.notify_all();
        if !state.served {
            state.served = true;
            let timers = self.timers.clone();
            thread::spawn(move || timers.serve());
        }
    }
}

impl Drop for SystemClock {
    fn drop(&mut self) {
        lock(&self.timers.state).pending.clear();
        self.timers.changed.notify_all();
    }
}

impl Timers {
    /// Runs the timers in deadline order until there are none.
    fn serve(&self) {
        let mut state = lock(&self.state);
        loop {
            // `min_by_key` returns the first of equal elements.
            let next = state
                .pending
                .iter()
                .map(|(deadline, _)| *deadline)
                .enumerate()
                .min_by_key(|(_, deadline)| *deadline);
            let Some((index, deadline)) = next else {
                state.served = false;
                return;
            };
            let left = deadline.saturating_sub(system_now());
            if left.is_zero() {
                let (_, wake) = state.pending.remove(index);
                drop(state);
                wake();
                state = lock(&self.state);
            } else {
                state = self
                    .changed
                    .wait_timeout(state, left.min(LONGEST_WAIT))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
    }
}

/// Time since boot, suspensions included.
#[cfg(unix)]
fn system_now() -> Duration {
    use rustix::time::{ClockId, clock_gettime};

    // The monotonic clock counts the suspensions on Apple systems only.
    #[cfg(target_os = "linux")]
    const CLOCK: ClockId = ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    const CLOCK: ClockId = ClockId::Monotonic;

    clock_gettime(CLOCK).try_into().unwrap_or_default()
}

/// Time since the first call. On Windows `Instant` counts the suspensions.
#[cfg(windows)]
fn system_now() -> Duration {
    use std::sync::OnceLock;
    use std::time::Instant;

    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn time_advances() {
        let clock = SystemClock::new();
        let before = clock.now();
        thread::sleep(ms(5));
        assert!(clock.now() >= before + ms(5));
    }

    #[test]
    fn timers_fire_in_deadline_order_and_not_early() {
        let clock = Arc::new(SystemClock::new());
        let start = clock.now();
        let (fired, log) = mpsc::channel();
        for (name, delay) in [("late", 60), ("early", 30), ("past", 0)] {
            let (fired, at) = (fired.clone(), clock.clone());
            clock.schedule(
                start + ms(delay),
                Box::new(move || fired.send((name, at.now())).unwrap()),
            );
        }
        for (name, delay) in [("past", 0), ("early", 30), ("late", 60)] {
            let (fired, at) = log.recv().unwrap();
            assert_eq!(fired, name);
            assert!(at >= start + ms(delay));
        }
    }

    #[test]
    fn dropping_the_clock_drops_its_timers() {
        let clock = SystemClock::new();
        let (fired, log) = mpsc::channel::<()>();
        let deadline = clock.now() + Duration::from_secs(3600);
        clock.schedule(deadline, Box::new(move || fired.send(()).unwrap()));
        drop(clock);
        assert!(log.recv().is_err());
    }

    #[test]
    fn a_timer_can_schedule_another() {
        let clock = Arc::new(SystemClock::new());
        let (fired, log) = mpsc::channel();
        let inner = Arc::downgrade(&clock);
        clock.schedule(
            clock.now() + ms(5),
            Box::new(move || {
                let clock = inner.upgrade().unwrap();
                let deadline = clock.now() + ms(5);
                clock.schedule(deadline, Box::new(move || fired.send(()).unwrap()));
            }),
        );
        assert_eq!(log.recv(), Ok(()));
    }
}

use std::sync::Mutex;
use std::time::Duration;

use crate::{Clock, lock};

/// A clock that moves only when told to.
#[derive(Default)]
pub struct ManualClock {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    now: Duration,
    /// In scheduling order.
    timers: Vec<(Duration, Box<dyn FnOnce() + Send>)>,
}

impl ManualClock {
    /// A clock at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves the time forward. Before returning, runs on this thread every
    /// timer that expires, in deadline order and with `now` at its deadline,
    /// including those scheduled meanwhile.
    pub fn advance(&self, by: Duration) {
        let target = self.now() + by;
        while let Some(wake) = self.next_expired(target) {
            wake();
        }
        let mut state = lock(&self.state);
        state.now = state.now.max(target);
    }

    fn next_expired(&self, target: Duration) -> Option<Box<dyn FnOnce() + Send>> {
        let mut state = lock(&self.state);
        // `min_by_key` returns the first of equal elements.
        let (index, deadline) = state
            .timers
            .iter()
            .map(|(deadline, _)| *deadline)
            .enumerate()
            .min_by_key(|(_, deadline)| *deadline)?;
        if deadline > target {
            return None;
        }
        state.now = state.now.max(deadline);
        Some(state.timers.remove(index).1)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        lock(&self.state).now
    }

    fn schedule(&self, deadline: Duration, wake: Box<dyn FnOnce() + Send>) {
        let mut state = lock(&self.state);
        if deadline > state.now {
            state.timers.push((deadline, wake));
            return;
        }
        drop(state);
        wake();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;

    use super::*;

    const fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn timers_fire_in_deadline_order_at_their_deadline() {
        let clock = Arc::new(ManualClock::new());
        let (fired, log) = mpsc::channel();
        for (name, deadline) in [("late", 30), ("early", 10), ("early too", 10)] {
            let (fired, at) = (fired.clone(), clock.clone());
            clock.schedule(
                secs(deadline),
                Box::new(move || fired.send((name, at.now())).unwrap()),
            );
        }

        clock.advance(secs(9));
        assert_eq!(log.try_iter().count(), 0);

        clock.advance(secs(21));
        assert_eq!(clock.now(), secs(30));
        assert_eq!(
            log.try_iter().collect::<Vec<_>>(),
            [
                ("early", secs(10)),
                ("early too", secs(10)),
                ("late", secs(30))
            ]
        );

        clock.advance(secs(1000));
        assert_eq!(log.try_iter().count(), 0);
    }

    #[test]
    fn past_deadline_fires_at_once() {
        let clock = ManualClock::new();
        clock.advance(secs(5));
        let (fired, log) = mpsc::channel();
        clock.schedule(secs(5), Box::new(move || fired.send(()).unwrap()));
        assert_eq!(log.try_recv(), Ok(()));
    }

    #[test]
    fn timer_scheduled_by_a_timer_fires_in_the_same_advance() {
        let clock = Arc::new(ManualClock::new());
        let (fired, log) = mpsc::channel();
        let inner = clock.clone();
        clock.schedule(
            secs(1),
            Box::new(move || {
                let at = inner.clone();
                inner.schedule(secs(2), Box::new(move || fired.send(at.now()).unwrap()));
            }),
        );
        clock.advance(secs(3));
        assert_eq!(log.try_recv(), Ok(secs(2)));
    }
}

use std::time::Duration;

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

/// The clock of the system.
///
/// `std::time::Instant` is not enough: it stops during suspension on macOS and
/// not on Windows.
#[derive(Debug, Default)]
pub struct SystemClock {}

#[expect(unused_variables, reason = "stub: remove when implementing the clock")]
impl Clock for SystemClock {
    fn now(&self) -> Duration {
        todo!("system clock")
    }

    fn schedule(&self, deadline: Duration, wake: Box<dyn FnOnce() + Send>) {
        todo!("system clock")
    }
}

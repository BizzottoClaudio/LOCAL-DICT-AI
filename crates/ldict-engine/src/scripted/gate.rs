use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crate::{CancelToken, lock};

/// Holds a scripted step until the test lets it go. Starts closed; once open
/// it stays open. Clones share the gate.
#[derive(Debug, Clone, Default)]
pub struct Gate {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    /// A closed gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the gate for everyone who waits, now or later.
    pub fn open(&self) {
        *lock(&self.inner.open) = true;
        self.inner.changed.notify_all();
    }

    /// Blocks until the gate opens or the token is triggered. Returns whether
    /// the gate is open.
    pub fn wait(&self, cancel: &CancelToken) -> bool {
        let inner = self.inner.clone();
        cancel.on_cancel(move || {
            // Taking the lock avoids a wakeup lost between check and wait.
            let _open = lock(&inner.open);
            inner.changed.notify_all();
        });
        let mut open = lock(&self.inner.open);
        while !*open && !cancel.is_cancelled() {
            open = self
                .inner
                .changed
                .wait(open)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *open
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn opens_for_present_and_future_waiters() {
        let gate = Gate::new();
        let waiter = {
            let gate = gate.clone();
            thread::spawn(move || gate.wait(&CancelToken::new()))
        };
        gate.open();
        assert!(waiter.join().unwrap());
        assert!(gate.wait(&CancelToken::new()));
    }

    #[test]
    fn cancellation_releases_the_waiter() {
        let (gate, token) = (Gate::new(), CancelToken::new());
        let waiter = {
            let (gate, token) = (gate.clone(), token.clone());
            thread::spawn(move || gate.wait(&token))
        };
        token.cancel();
        assert!(!waiter.join().unwrap());
        assert!(!gate.wait(&token));
    }
}

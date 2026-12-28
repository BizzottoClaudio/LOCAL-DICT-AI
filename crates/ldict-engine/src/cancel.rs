use std::fmt;
use std::sync::{Arc, Mutex};

use crate::lock;

type Callback = Box<dyn FnOnce() + Send>;

/// A one-way switch that tells a blocking operation to give up. Clones share
/// the switch.
#[derive(Clone)]
pub struct CancelToken {
    /// The callbacks to run on cancellation, or `None` once cancelled.
    pending: Arc<Mutex<Option<Vec<Callback>>>>,
}

impl CancelToken {
    /// A token that has not been triggered.
    pub fn new() -> Self {
        Self {
            pending: Arc::new(Mutex::new(Some(Vec::new()))),
        }
    }

    /// Triggers the token. Only the first call has an effect.
    pub fn cancel(&self) {
        let callbacks = lock(&self.pending).take();
        for callback in callbacks.into_iter().flatten() {
            callback();
        }
    }

    /// Whether the token was triggered.
    pub fn is_cancelled(&self) -> bool {
        lock(&self.pending).is_none()
    }

    /// Runs `callback` when the token is triggered, on the thread that
    /// triggers it, or right away if that already happened.
    ///
    /// It is the way to forward the cancellation to a runtime that has its
    /// own flag, or to a thread that waits on something else.
    pub fn on_cancel(&self, callback: impl FnOnce() + Send + 'static) {
        if let Some(callbacks) = &mut *lock(&self.pending) {
            callbacks.push(Box::new(callback));
            return;
        }
        callback();
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn callbacks_run_once_whether_registered_before_or_after() {
        let token = CancelToken::new();
        let calls = Arc::new(AtomicU32::new(0));
        let count = |calls: &Arc<AtomicU32>| {
            let calls = calls.clone();
            move || {
                calls.fetch_add(1, Ordering::SeqCst);
            }
        };

        token.on_cancel(count(&calls));
        assert!(!token.is_cancelled());
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        token.clone().cancel();
        token.cancel();
        assert!(token.is_cancelled());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        token.on_cancel(count(&calls));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn callback_may_use_the_token() {
        let token = CancelToken::new();
        let same = token.clone();
        token.on_cancel(move || assert!(same.is_cancelled()));
        token.cancel();
    }
}

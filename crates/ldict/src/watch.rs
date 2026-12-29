//! What cancels a `listen` or a `models pull` from the outside: Ctrl+C, a stdout
//! that nobody will read any more and, if asked for, the end of stdin.

use std::error::Error;
use std::io;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use ldict_ipc::ConnectionWriter;
use ldict_proto::ExitCode;

/// How long the main thread has to print the last event. It may be blocked,
/// for example on a stdout that nobody reads.
const GRACE: Duration = Duration::from_millis(500);

/// A request to end, from outside.
#[derive(Default)]
pub struct Cancellation {
    cancelled: AtomicBool,
    /// Shutting it down wakes up the main thread, which is reading.
    connection: Mutex<Option<Box<dyn ConnectionWriter>>>,
}

impl Cancellation {
    /// Starts watching.
    pub fn watch() -> Result<Arc<Self>, Box<dyn Error>> {
        let cancellation = Arc::new(Self::default());
        let same = cancellation.clone();
        // Also SIGTERM and SIGHUP, and the closing of the console.
        ctrlc::set_handler(move || same.exit())?;
        let same = cancellation.clone();
        thread::Builder::new().spawn(move || {
            if stdout::wait_until_closed() {
                same.exit();
            }
        })?;
        Ok(cancellation)
    }

    /// Also cancels at the end of stdin, whose contents are discarded.
    pub fn watch_stdin(self: &Arc<Self>) -> io::Result<()> {
        let same = self.clone();
        // Nobody waits for this thread: the process ends even if it is blocked.
        thread::Builder::new().spawn(move || {
            // After an error nothing would tell that the caller is gone.
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            same.exit();
        })?;
        Ok(())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Hands over the connection to be closed on cancellation.
    pub fn closes(&self, writer: Box<dyn ConnectionWriter>) {
        *self.lock() = Some(writer);
        if self.is_cancelled() {
            self.close();
        }
    }

    fn close(&self) {
        if let Some(writer) = &mut *self.lock() {
            writer.shutdown();
        }
    }

    /// Cancels, then ends the process if the main thread does not.
    fn exit(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.close();
        thread::sleep(GRACE);
        process::exit(ExitCode::Cancelled.code().into());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Box<dyn ConnectionWriter>>> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(windows)]
mod stdout {
    use std::io;
    use std::thread;
    use std::time::Duration;

    use ldict_ipc::windows::reader_is_gone;

    /// The system has no notification.
    const CHECK_INTERVAL: Duration = Duration::from_millis(250);

    /// Blocks until the other end of stdout is closed. Returns false at once
    /// if stdout is not a pipe, or cannot be watched.
    pub fn wait_until_closed() -> bool {
        // Not locked: the main thread writes to it.
        let stdout = io::stdout();
        loop {
            match reader_is_gone(&stdout) {
                Some(false) => thread::sleep(CHECK_INTERVAL),
                Some(true) => return true,
                None => return false,
            }
        }
    }
}

#[cfg(unix)]
mod stdout {
    use std::io;

    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fs::{FileType, fstat};
    use rustix::io::Errno;

    /// macOS does not always wake up a `poll` in progress.
    const CHECK_INTERVAL: Timespec = Timespec {
        tv_sec: 0,
        tv_nsec: 250_000_000,
    };

    /// Blocks until the other end of stdout is closed. Returns false at once
    /// if stdout is something without another end, or that cannot be watched.
    pub fn wait_until_closed() -> bool {
        let stdout = io::stdout();
        let has_a_reader = fstat(&stdout).is_ok_and(|stat| {
            matches!(
                FileType::from_raw_mode(stat.st_mode),
                FileType::Fifo | FileType::Socket
            )
        });
        if !has_a_reader {
            return false;
        }
        loop {
            // macOS reports it only if asked for.
            let mut fds = [PollFd::new(&stdout, PollFlags::HUP)];
            match poll(&mut fds, Some(&CHECK_INTERVAL)) {
                Ok(0) | Err(Errno::INTR) => {}
                Ok(_) => return fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR),
                Err(_) => return false,
            }
        }
    }
}

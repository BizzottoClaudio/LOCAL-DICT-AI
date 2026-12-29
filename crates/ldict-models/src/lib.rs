//! The models the service knows, where they are kept and how they get there.
//!
//! [`CATALOG`] is built into the binary. A [`Store`] is a directory with the
//! downloaded files: it lists, downloads and removes them. Everything blocks;
//! nothing is downloaded unless [`Store::pull`] is called.

mod catalog;
mod http;
mod store;
#[cfg(test)]
mod tests;

pub use catalog::{Backend, CATALOG, Model, SUGGESTED, find};
pub use http::fetch;
pub use store::{Progress, State, Store};

use std::io;

/// Why an operation on the store failed.
///
/// After a failed download the final file does not exist. What was received
/// is kept whenever the next [`Store::pull`] can resume from it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Another thread or process is downloading or removing the same model.
    #[error("another operation on this model is in progress")]
    Busy,
    /// The caller asked to stop.
    #[error("cancelled")]
    Cancelled,
    /// The rest of the file does not fit on the disk. Nothing was requested.
    #[error("not enough disk space: {needed} bytes needed, {available} available")]
    NotEnoughSpace {
        /// Bytes still to be written.
        needed: u64,
        /// Bytes available to this user.
        available: u64,
    },
    /// The address, or one it redirects to, is not HTTPS.
    #[error("refused an address that is not HTTPS")]
    NotHttps,
    /// The server answered with an unusable HTTP status.
    #[error("the server answered with HTTP status {0}")]
    Status(u16),
    /// No connection, a timeout, or a transfer that broke or ended early.
    #[error("the download was interrupted: {0}")]
    Network(String),
    /// The server offers a file of another size.
    #[error("the file on the server does not have the expected size of {expected} bytes")]
    UnexpectedSize {
        /// The size in the catalog.
        expected: u64,
    },
    /// The whole file was received, but it is not the one in the catalog.
    #[error("the downloaded file does not have the expected SHA-256")]
    HashMismatch,
    /// The local file system failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::http::{self, Message, Options};
use crate::{CATALOG, Error, Model};

const BASE_URL: &str = "https://huggingface.co";
/// How long a cancellation can go unnoticed while the network is silent.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// What the store has of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing usable.
    Absent,
    /// An interrupted or running download.
    Partial {
        /// Bytes received so far.
        received: u64,
    },
    /// The whole file. Its hash was checked when it was downloaded.
    Present,
}

/// How far [`Store::pull`] has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Receiving the file. It starts again from zero if what an earlier
    /// attempt left turns out to be unusable.
    Downloading {
        /// Bytes on disk, including those of earlier attempts.
        received: u64,
        /// Size of the file.
        total: u64,
    },
    /// Computing the hash of the whole file.
    Verifying {
        /// Bytes read so far.
        checked: u64,
        /// Size of the file.
        total: u64,
    },
}

/// The file system operations that tests make fail.
#[derive(Debug, Clone)]
pub(crate) struct Disk {
    pub available: fn(&Path) -> io::Result<u64>,
    pub write: fn(&mut File, &[u8]) -> io::Result<()>,
}

/// A directory with the downloaded models.
///
/// Besides the models it holds a `.part` file for each unfinished download
/// and an empty `.lock` file for each model ever pulled.
#[derive(Debug, Clone)]
pub struct Store {
    directory: PathBuf,
    base_url: String,
    catalog: &'static [Model],
    pub(crate) options: Options,
    pub(crate) disk: Disk,
}

impl Store {
    /// The store in `directory`, which is created by the first download.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            base_url: BASE_URL.to_owned(),
            catalog: CATALOG,
            options: Options::default(),
            disk: Disk {
                available: |path| fs4::available_space(path),
                write: |file, bytes| file.write_all(bytes),
            },
        }
    }

    /// Downloads from another server. Meant for tests: with an `http://`
    /// address, plain HTTP is accepted. It must never come from the user.
    #[must_use]
    pub fn with_base_url(mut self, base_url: &str) -> Self {
        self.base_url = base_url.trim_end_matches('/').to_owned();
        self.options.https_only = !self.base_url.starts_with("http://");
        self
    }

    /// Replaces the catalog. Meant for tests, whose models have to be small.
    #[must_use]
    pub fn with_catalog(mut self, catalog: &'static [Model]) -> Self {
        self.catalog = catalog;
        self
    }

    /// The model with this id.
    pub fn find(&self, id: &str) -> Option<&'static Model> {
        self.catalog.iter().find(|model| model.id == id)
    }

    /// The model kept in the file at `path`, even if the path is not written
    /// as [`Store::path`] does. Links with another name are not recognized.
    pub fn model_at(&self, path: &Path) -> Option<&'static Model> {
        let name = path.file_name()?;
        let model = self
            .catalog
            .iter()
            .find(|model| name.eq_ignore_ascii_case(model.file))?;
        let own = self.path(model);
        let same = own == path
            || matches!((own.canonicalize(), path.canonicalize()), (Ok(a), Ok(b)) if a == b);
        same.then_some(model)
    }

    /// Where the file of `model` is, or will be once downloaded.
    pub fn path(&self, model: &Model) -> PathBuf {
        self.directory.join(model.file)
    }

    /// What the store has of `model`. It looks only at the sizes.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the directory cannot be read.
    pub fn state(&self, model: &Model) -> Result<State, Error> {
        if file_size(&self.path(model))? == Some(model.size) {
            return Ok(State::Present);
        }
        Ok(match file_size(&self.part(model))? {
            None | Some(0) => State::Absent,
            Some(received) => State::Partial { received },
        })
    }

    /// The whole catalog with the state of each model.
    ///
    /// # Errors
    ///
    /// See [`Store::state`].
    pub fn list(&self) -> Result<Vec<(&'static Model, State)>, Error> {
        self.catalog
            .iter()
            .map(|model| Ok((model, self.state(model)?)))
            .collect()
    }

    /// Deletes the file of `model` and any unfinished download. Returns
    /// whether there was anything to delete.
    ///
    /// # Errors
    ///
    /// [`Error::Busy`] during a download; [`Error::Io`], on Windows also if
    /// the model is loaded.
    pub fn remove(&self, model: &Model) -> Result<bool, Error> {
        if !self.directory.try_exists()? {
            return Ok(false);
        }
        let _lock = self.lock(model)?;
        let file = remove_if_present(&self.path(model))?;
        let part = remove_if_present(&self.part(model))?;
        Ok(file || part)
    }

    /// Downloads `model`, resuming an earlier attempt, and returns its path.
    ///
    /// The file appears at [`Store::path`] only once its hash is verified. A
    /// file that is already there is verified again, and replaced if it is
    /// damaged.
    ///
    /// `progress` is called at every chunk. `cancelled` is polled, also while
    /// the network is silent.
    ///
    /// # Errors
    ///
    /// See [`Error`]. Calling again resumes the download.
    pub fn pull(
        &self,
        model: &Model,
        progress: &mut dyn FnMut(Progress),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PathBuf, Error> {
        fs::create_dir_all(&self.directory)?;
        let _lock = self.lock(model)?;
        let path = self.path(model);

        if let Some(size) = file_size(&path)? {
            if size == model.size && verify(&mut File::open(&path)?, model, progress, cancelled)? {
                return Ok(path);
            }
            fs::remove_file(&path)?;
        }

        let part_path = self.part(model);
        let mut part = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&part_path)?;
        loop {
            let mut start = part.metadata()?.len();
            if start > model.size {
                part.set_len(0)?;
                start = 0;
            }
            if start < model.size && !self.fetch(model, &mut part, start, progress, cancelled)? {
                part.set_len(0)?;
                continue;
            }
            // Before the rename, or a power cut could leave a final file
            // with missing data.
            part.sync_all()?;
            if verify(&mut part, model, progress, cancelled)? {
                drop(part);
                fs::rename(&part_path, &path)?;
                return Ok(path);
            }
            part.set_len(0)?;
            // What an earlier attempt left may be to blame: try without it.
            if start == 0 {
                drop(part);
                fs::remove_file(&part_path)?;
                return Err(Error::HashMismatch);
            }
        }
    }

    /// Completes `part`, which has `start` bytes. Returns false if the server
    /// cannot continue from there; never when `start` is zero.
    fn fetch(
        &self,
        model: &Model,
        part: &mut File,
        start: u64,
        progress: &mut dyn FnMut(Progress),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let total = model.size;
        let needed = total - start;
        let available = (self.disk.available)(&self.directory)?;
        if available < needed {
            return Err(Error::NotEnoughSpace { needed, available });
        }

        let url = format!("{}/{}", self.base_url, model.url_path);
        let messages = http::get(url, start, &self.options);
        let mut received = start;
        loop {
            match next(&messages, cancelled)? {
                Message::Head(head) => {
                    match head.status {
                        // The whole file, whatever was asked for.
                        200 => {
                            if head.length.is_some_and(|length| length != total) {
                                return Err(Error::UnexpectedSize { expected: total });
                            }
                            part.set_len(0)?;
                            received = 0;
                        }
                        206 if start > 0 && head.range == Some((start, total)) => {}
                        206 | 416 if start > 0 => return Ok(false),
                        status => return Err(Error::Status(status)),
                    }
                    part.seek(SeekFrom::Start(received))?;
                    progress(Progress::Downloading { received, total });
                }
                Message::Data(chunk) => {
                    if chunk.len() as u64 > total - received {
                        return Err(Error::UnexpectedSize { expected: total });
                    }
                    (self.disk.write)(part, &chunk)?;
                    received += chunk.len() as u64;
                    progress(Progress::Downloading { received, total });
                }
                Message::End if received == total => return Ok(true),
                Message::End => {
                    return Err(Error::Network(format!(
                        "the connection closed after {received} bytes of {total}"
                    )));
                }
            }
        }
    }

    fn part(&self, model: &Model) -> PathBuf {
        self.directory.join(format!("{}.part", model.file))
    }

    /// Held until dropped; the system releases it if the process dies. The
    /// file stays: deleting it would let two owners lock two different files
    /// with the same name.
    pub(crate) fn lock(&self, model: &Model) -> Result<Lock, Error> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join(format!("{}.lock", model.file)))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock(file)),
            Err(TryLockError::WouldBlock) => Err(Error::Busy),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

pub(crate) struct Lock(pub File);

impl Drop for Lock {
    /// Closing the file is not enough on Unix: a child process that another
    /// thread is starting shares it for a moment, and with it the lock.
    fn drop(&mut self) {
        // If it fails, closing the file is what is left.
        let _ = self.0.unlock();
    }
}

fn next(
    messages: &Receiver<Result<Message, Error>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Message, Error> {
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match messages.recv_timeout(CANCEL_POLL) {
            Ok(message) => return message,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Network("the transfer thread ended".to_owned()));
            }
        }
    }
}

/// Whether the whole `file` has the hash of `model`.
pub(crate) fn verify(
    file: &mut File,
    model: &Model,
    progress: &mut dyn FnMut(Progress),
    cancelled: &dyn Fn() -> bool,
) -> Result<bool, Error> {
    let total = model.size;
    let mut hash = Sha256::new();
    let mut checked = 0;
    let mut buffer = vec![0; 1024 * 1024];
    file.seek(SeekFrom::Start(0))?;
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        progress(Progress::Verifying { checked, total });
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        checked += read as u64;
    }
    Ok(hex(&hash.finalize()) == model.sha256)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file_size(path: &Path) -> io::Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn remove_if_present(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

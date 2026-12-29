//! The files of the models: what the commands of the clients need to know, and
//! the thread of a download.
//!
//! A download never waits for its client. The steps that it reports are few
//! enough to be left in a queue, so a client that does not read them slows
//! nothing down; one that closes the connection cancels it.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use ldict_core::session::ClientId;
use ldict_models::{Backend, Error, Model, Progress, SUGGESTED, State, Store};
use ldict_proto::names::CLI;
use ldict_proto::{ErrorKind, ModelFile, ModelInfo, PullProgress, Reply, StopReason};

use super::{Message, Panicked, contain, spawn};

/// Progress is reported at most this many times for each phase.
const STEPS: u64 = 1000;

/// Why a request is refused.
#[derive(Debug)]
pub struct Refusal {
    pub error_kind: ErrorKind,
    pub message: String,
}

impl Refusal {
    pub fn new(error_kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            error_kind,
            message: message.into(),
        }
    }

    pub fn not_downloaded(model: &Model) -> Self {
        let id = model.id;
        Self::new(
            ErrorKind::ModelUnavailable,
            format!("the model {id} is not downloaded: run `{CLI} models pull {id}`"),
        )
    }

    /// For what was in progress. What had not started yet is refused as
    /// [`ErrorKind::DaemonUnreachable`].
    pub fn interrupted() -> Self {
        Self::new(ErrorKind::Internal, "the daemon is shutting down")
    }
}

impl From<Refusal> for Reply {
    fn from(refusal: Refusal) -> Self {
        Self::Error {
            error_kind: refusal.error_kind,
            message: refusal.message,
        }
    }
}

impl From<Refusal> for StopReason {
    fn from(refusal: Refusal) -> Self {
        Self::Error {
            error_kind: refusal.error_kind,
            message: refusal.message,
        }
    }
}

/// What to do when no model was ever chosen.
pub fn suggestion() -> String {
    format!(
        "run `{CLI} models pull {SUGGESTED}`, then `{CLI} models default {SUGGESTED}`; \
         `{CLI} models list` shows the others"
    )
}

/// The catalog, as `models list` shows it.
pub fn list(store: &Store, default: Option<&Model>) -> Result<Vec<ModelInfo>, Refusal> {
    let models = store.list().map_err(|error| unreadable(&error))?;
    let describe = |(model, state): (&Model, State)| ModelInfo {
        id: model.id.into(),
        name: model.name.into(),
        size_bytes: model.size,
        license: model.license.into(),
        languages: model.languages.iter().map(|&code| code.into()).collect(),
        needs_gpu: model.min_backend == Backend::Gpu,
        default: default.is_some_and(|default| default.id == model.id),
        file: match state {
            State::Absent => ModelFile::Absent,
            State::Partial { received } => ModelFile::Partial {
                received_bytes: received,
            },
            State::Present => ModelFile::Downloaded,
        },
    };
    Ok(models.into_iter().map(describe).collect())
}

/// The model of the catalog with this id or, if there is none, this path.
pub fn known(store: &Store, model: &str) -> Option<&'static Model> {
    let found = store.find(model);
    found.or_else(|| store.model_at(Path::new(model)))
}

/// Refuses a model that is not there.
pub fn require(store: &Store, model: &Model) -> Result<(), Refusal> {
    match store.state(model) {
        Ok(State::Present) => Ok(()),
        Ok(_) => Err(Refusal::not_downloaded(model)),
        Err(error) => Err(unreadable(&error)),
    }
}

pub fn unreadable(error: &Error) -> Refusal {
    Refusal::new(
        ErrorKind::Internal,
        format!("cannot read the directory of the models: {error}"),
    )
}

/// Deletes a model. The caller makes sure that it is not in memory.
pub fn remove(store: &Store, model: &Model) -> Reply {
    let id = model.id;
    let refusal = match store.remove(model) {
        Ok(true) => {
            log::info!("{id}: removed");
            return Reply::Done;
        }
        Ok(false) => Refusal::new(
            ErrorKind::ModelUnavailable,
            format!("the model {id} is not downloaded"),
        ),
        Err(Error::Busy) => busy(model),
        Err(error) => Refusal::new(
            ErrorKind::Internal,
            format!("cannot remove the model {id}: {error}"),
        ),
    };
    log::warn!("{}", refusal.message);
    refusal.into()
}

pub fn busy(model: &Model) -> Refusal {
    Refusal::new(
        ErrorKind::Busy,
        format!(
            "another operation on the model {} is in progress; try again when it is over",
            model.id
        ),
    )
}

/// A download in progress.
pub struct Pull {
    pub model: &'static Model,
    cancelled: Arc<AtomicBool>,
}

impl Pull {
    /// Starts the thread. It answers with [`Message::Answer`]: any number of
    /// steps, then the outcome.
    pub fn start(
        store: Store,
        model: &'static Model,
        client: ClientId,
        busy: &Sender<()>,
        inbox: Sender<Message>,
    ) -> io::Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let same = cancelled.clone();
        spawn("pull", busy, move || {
            let answer = |reply| {
                let _ = inbox.send(Message::Answer { client, reply });
            };
            let outcome = pull(&store, model, &same, |step| answer(Reply::Pull(step)));
            answer(outcome);
        })?;
        Ok(Self { model, cancelled })
    }

    /// It ends soon, whatever the network does, and keeps what it received.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

fn pull(
    store: &Store,
    model: &Model,
    cancelled: &AtomicBool,
    report: impl Fn(PullProgress),
) -> Reply {
    let id = model.id;
    log::info!("{id}: downloading");
    let mut last = None;
    let mut progress = |progress| {
        let (verifying, bytes, total_bytes) = match progress {
            Progress::Downloading { received, total } => (false, received, total),
            Progress::Verifying { checked, total } => (true, checked, total),
        };
        let step = (verifying, bytes * STEPS / total_bytes.max(1));
        if last.replace(step) != Some(step) {
            report(if verifying {
                PullProgress::Verifying { bytes, total_bytes }
            } else {
                PullProgress::Downloading { bytes, total_bytes }
            });
        }
    };
    let is_cancelled = || cancelled.load(Ordering::SeqCst);
    let refusal = match contain(|| store.pull(model, &mut progress, &is_cancelled)) {
        Ok(Ok(_)) => {
            log::info!("{id}: downloaded");
            return Reply::Done;
        }
        Ok(Err(Error::Cancelled)) => {
            log::info!("{id}: download cancelled");
            // Either the client is gone, and nobody will read this, or the
            // daemon is ending.
            return Refusal::interrupted().into();
        }
        Ok(Err(Error::Busy)) => busy(model),
        Ok(Err(error)) => Refusal::new(
            ErrorKind::ModelUnavailable,
            format!("cannot download the model {id}: {error}"),
        ),
        Err(Panicked) => Refusal::new(
            ErrorKind::Internal,
            format!("cannot download the model {id}: unexpected failure"),
        ),
    };
    log::warn!("{}", refusal.message);
    refusal.into()
}

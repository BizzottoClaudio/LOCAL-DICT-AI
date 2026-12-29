//! What `ldict doctor` cannot find out on its own. The daemon answers for what
//! it is using; `ldictd --examine` for what a daemon started now would use.
//!
//! It opens no microphone, loads no model and writes nothing. Like everything
//! that reaches a client, it never quotes the vocabulary.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ldict_engine::{CPU, DeviceList, Gpu, LoadError};
use ldict_models::{Backend, State, Store};
use ldict_proto::{Check, CheckName, ErrorKind, ProgramInfo};

use super::devices::{self, Choice};
use super::models;
use crate::config::Config;

pub fn this_program() -> ProgramInfo {
    ProgramInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        process: std::process::id(),
    }
}

pub struct Examiner {
    pub devices: Arc<dyn DeviceList>,
    pub models: Store,
    pub config_file: PathBuf,
    /// What the daemon read when it started. `None` if this is not the daemon.
    pub running: Option<Config>,
}

impl Examiner {
    /// Reports each check as soon as it is done, those that may never end last.
    /// `device` tells where the models run.
    pub fn run(
        &self,
        device: impl FnOnce(Gpu) -> Result<String, LoadError>,
        mut report: impl FnMut(Check),
    ) {
        let (config, check) = self.configuration();
        let config = config.as_ref();
        report(check);
        report(self.devices.permission().check());
        report(self.model(config));
        report(self.microphone(config));
        report(self.gpu(config, device));
    }

    /// The configuration in use, if there is one that is valid.
    fn configuration(&self) -> (Option<Config>, Check) {
        const NAME: CheckName = CheckName::Configuration;
        let correct = format!("correct {}", self.config_file.display());
        let check = match (&self.running, Config::load(&self.config_file)) {
            (None, Ok(config)) => {
                let message = if self.config_file.exists() {
                    "valid"
                } else {
                    "there is no file: everything is at its default"
                };
                return (Some(config), Check::ok(NAME, message));
            }
            // It prevents the daemon from starting.
            (None, Err(error)) => Check::problem(
                NAME,
                ErrorKind::DaemonUnreachable,
                error.to_string(),
                correct,
            ),
            (Some(running), Ok(config)) if *running == config => Check::ok(NAME, "valid, in use"),
            (Some(_), Ok(_)) => Check::warning(
                NAME,
                "valid, but changed after the daemon started, which still uses the earlier one",
                "run `ldict service restart`",
            ),
            (Some(_), Err(error)) => Check::warning(
                NAME,
                format!(
                    "{error}\nThe daemon still uses the earlier one, but it will not start again"
                ),
                format!("{correct}, then run `ldict service restart`"),
            ),
        };
        (self.running.clone(), check)
    }

    fn model(&self, config: Option<&Config>) -> Check {
        const NAME: CheckName = CheckName::Model;
        let problem = |message: String, remedy: String| {
            Check::problem(NAME, ErrorKind::ModelUnavailable, message, remedy)
        };
        let Some(config) = config else {
            let models = self.models.list().unwrap_or_default();
            let downloaded = models.iter().filter(|(_, state)| *state == State::Present);
            let ids: Vec<&str> = downloaded.map(|(model, _)| model.id).collect();
            return undecided(NAME, "downloaded", &ids.join(", "));
        };
        let Some(chosen) = &config.model else {
            return problem(
                "there is no default model".into(),
                "choose one from `ldict models list`, then run `ldict models pull <id>` and \
                 `ldict models default <id>`"
                    .into(),
            );
        };
        let Some(model) = models::known(&self.models, chosen) else {
            // The configuration accepts nothing else: it is a path.
            if Path::new(chosen).is_file() {
                return Check::ok(NAME, chosen);
            }
            return problem(
                format!("there is no file {chosen}"),
                format!("correct `model` in {}", self.config_file.display()),
            );
        };
        let id = model.id;
        match self.models.state(model) {
            Ok(State::Present) => Check::ok(NAME, format!("{id}, downloaded")),
            Ok(State::Absent | State::Partial { .. }) => problem(
                format!("{id} is not downloaded"),
                format!("run `ldict models pull {id}`"),
            ),
            Err(error) => {
                let refusal = models::unreadable(&error);
                Check::unknown(NAME, Some(refusal.error_kind), refusal.message)
            }
        }
    }

    fn microphone(&self, config: Option<&Config>) -> Check {
        const NAME: CheckName = CheckName::Microphone;
        let problem = |message: String, remedy: String| {
            Check::problem(NAME, ErrorKind::MicUnavailable, message, remedy)
        };
        let connected = match devices::list(&*self.devices) {
            Ok(connected) => connected,
            Err(refusal) => {
                let remedy = "try again; if it persists, log out and in again";
                return problem(refusal.message, remedy.into());
            }
        };
        let Some(config) = config else {
            return undecided(NAME, "connected", &devices::describe(&connected));
        };
        let correct = format!("correct `device` in {}", self.config_file.display());
        let choice = config.device.clone().map(|wanted| Choice {
            wanted,
            required: false,
        });
        if let Some(choice) = &choice {
            match choice.find(&connected) {
                Ok(Some(device)) => {
                    let message = format!("{:?}, from the configuration", device.name);
                    return Check::ok(NAME, message);
                }
                Ok(None) => {}
                Err(refusal) => return problem(refusal.message, correct),
            }
        }
        let Some(default) = connected.iter().find(|device| device.default) else {
            let message = "the system has no default microphone";
            return problem(message.into(), "connect a microphone".into());
        };
        match choice {
            None => Check::ok(
                NAME,
                format!("{:?}, the default one of the system", default.name),
            ),
            Some(choice) => Check::warning(
                NAME,
                format!(
                    "{:?}, the default one of the system: {:?}, from the configuration, is not \
                     connected",
                    default.name, choice.wanted
                ),
                format!("connect it, or {correct}"),
            ),
        }
    }

    fn gpu(
        &self,
        config: Option<&Config>,
        device: impl FnOnce(Gpu) -> Result<String, LoadError>,
    ) -> Check {
        const NAME: CheckName = CheckName::Gpu;
        let Some(config) = config else {
            let automatic = device(Gpu::Auto).unwrap_or_else(|error| error.to_string());
            return undecided(NAME, "automatic choice", &automatic);
        };
        let device = match device(config.gpu()) {
            Ok(device) => device,
            Err(error) => {
                let remedy = match error {
                    LoadError::NoSuchGpu { .. } => {
                        format!("correct `gpu` in {}", self.config_file.display())
                    }
                    _ => "install a complete build".into(),
                };
                let message = error.to_string();
                return Check::problem(NAME, ErrorKind::ModelUnavailable, message, remedy);
            }
        };
        let model = config.model.as_ref();
        let model = model.and_then(|model| models::known(&self.models, model));
        match model {
            Some(model) if device == CPU && model.min_backend == Backend::Gpu => Check::warning(
                NAME,
                format!("none: {} is too slow on the CPU", model.id),
                "choose a smaller model with `ldict models default`, or another `gpu` in the \
                 configuration",
            ),
            _ if device == CPU => Check::ok(NAME, "none: the models run on the CPU"),
            _ => Check::ok(NAME, device),
        }
    }
}

/// For what depends on a configuration that cannot be read, which is the problem
/// to be solved. The rest is what is known anyway.
fn undecided(check: CheckName, what: &str, found: &str) -> Check {
    let found = if found.is_empty() { "none" } else { found };
    let message = format!("it depends on the configuration; {what}: {found}");
    Check::unknown(check, None, message)
}

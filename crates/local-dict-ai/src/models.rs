//! `local-dict-ai models`.

use std::io::{self, IsTerminal, Write};

use ldict_proto::{ExitCode, ModelFile, ModelInfo, PullProgress, Reply, Request};

use crate::arguments::{ModelsCommand, ReportFormat};
use crate::link::{self, Failure, Start};
use crate::watch::Cancellation;
use crate::{ask, command, diagnose, fail, output_failed, print, print_report};

pub fn run(models: ModelsCommand, start: Start) -> ExitCode {
    match models {
        ModelsCommand::List { format } => list(format, start),
        ModelsCommand::Pull { id, format } => pull(id, format, start),
        ModelsCommand::Rm { id } => command(&Request::RemoveModel { id }, start),
        ModelsCommand::Default { id } => command(&Request::SetDefaultModel { id }, start),
    }
}

fn list(format: ReportFormat, start: Start) -> ExitCode {
    match ask(&Request::ListModels, start) {
        Ok(Reply::Models(models)) => print_report(&models, format, |models| table(models)),
        Ok(_) => fail(&Failure::unexpected_reply()),
        Err(failure) => fail(&failure),
    }
}

/// One line for each model; `*` marks the default one.
fn table(models: &[ModelInfo]) -> String {
    let width = models.iter().map(|model| model.id.len()).max().unwrap_or(0);
    let lines: Vec<String> = models
        .iter()
        .map(|model| {
            let state = match model.file {
                ModelFile::Absent => "not downloaded".to_owned(),
                ModelFile::Partial { received_bytes } => {
                    format!("{}% downloaded", percent(received_bytes, model.size_bytes))
                }
                ModelFile::Downloaded => "downloaded".to_owned(),
            };
            format!(
                "{} {:width$}  {:>5} MB  {state}{}",
                if model.default { '*' } else { ' ' },
                model.id,
                megabytes(model.size_bytes),
                if model.needs_gpu { ", needs a GPU" } else { "" },
            )
        })
        .collect();
    lines.join("\n")
}

/// Closing the connection cancels the download, which can be resumed.
fn pull(id: String, format: ReportFormat, start: Start) -> ExitCode {
    let cancellation = match Cancellation::watch() {
        Ok(cancellation) => cancellation,
        Err(error) => {
            diagnose(error);
            return ExitCode::Internal;
        }
    };
    let (mut replies, writer) = match link::send(&Request::PullModel { id }, start) {
        Ok(link) => link,
        Err(failure) => return fail(&failure),
    };
    cancellation.closes(writer);
    let mut meter = Meter::new(format);
    loop {
        let failure = match replies.next() {
            Ok(Reply::Pull(progress)) => {
                if let Err(error) = meter.report(progress) {
                    return output_failed(&error);
                }
                continue;
            }
            Ok(Reply::Done) => {
                meter.close();
                return ExitCode::Success;
            }
            Ok(Reply::Error {
                error_kind,
                message,
            }) => Failure {
                error_kind,
                message,
            },
            Ok(
                Reply::Event(_)
                | Reply::Warning { .. }
                | Reply::Status(_)
                | Reply::Devices(_)
                | Reply::Models(_)
                | Reply::Program(_)
                | Reply::Check(_),
            ) => Failure::unexpected_reply(),
            Err(_) if cancellation.is_cancelled() => {
                meter.close();
                return ExitCode::Cancelled;
            }
            Err(failure) => failure,
        };
        meter.close();
        return fail(&failure);
    }
}

/// The progress of a download. For a person, on stderr: a line that changes in a
/// terminal, or one line every ten percent elsewhere.
pub struct Meter {
    format: ReportFormat,
    shown: Option<(&'static str, u64)>,
    /// The cursor is at the end of a line that can still change.
    open: bool,
}

impl Meter {
    pub fn new(format: ReportFormat) -> Self {
        Self {
            format,
            shown: None,
            open: false,
        }
    }

    /// Fails only in JSON, which goes to stdout.
    pub fn report(&mut self, progress: PullProgress) -> io::Result<()> {
        match self.format {
            ReportFormat::Text => {
                self.show(progress);
                Ok(())
            }
            ReportFormat::Json => {
                print(&serde_json::to_string(&progress).expect("progress has a JSON form"))
            }
        }
    }

    fn show(&mut self, progress: PullProgress) {
        let (what, bytes, total) = match progress {
            PullProgress::Downloading { bytes, total_bytes } => ("downloading", bytes, total_bytes),
            PullProgress::Verifying { bytes, total_bytes } => ("verifying", bytes, total_bytes),
        };
        let mut stderr = io::stderr().lock();
        let terminal = stderr.is_terminal();
        let percent = percent(bytes, total);
        // In a terminal the megabytes move more often than the percentage.
        let step = if terminal {
            megabytes(bytes)
        } else {
            percent / 10
        };
        if self.shown.replace((what, step)) == Some((what, step)) {
            return;
        }
        let line = format!(
            "{what}: {percent:>3}%, {} of {} MB",
            megabytes(bytes),
            megabytes(total)
        );
        // That nobody can read it is no reason to stop.
        let _ = if terminal {
            self.open = true;
            // Long enough to cover the longest of the previous ones.
            write!(stderr, "\r{line:<50}").and_then(|()| stderr.flush())
        } else {
            writeln!(stderr, "{line}")
        };
    }

    /// Leaves the cursor on a new line.
    pub fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            let _ = writeln!(io::stderr());
        }
    }
}

/// Rounded down: 100 means that nothing is missing.
fn percent(bytes: u64, total: u64) -> u64 {
    bytes * 100 / total.max(1)
}

fn megabytes(bytes: u64) -> u64 {
    bytes / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_marks_the_default_and_tells_the_state() {
        let model = |id: &str, size_bytes, file, default, needs_gpu| ModelInfo {
            id: id.into(),
            name: String::new(),
            size_bytes,
            license: String::new(),
            languages: Vec::new(),
            needs_gpu,
            default,
            file,
        };
        let received_bytes = 1_000_000_000;
        let models = [
            model("small", 270_000_000, ModelFile::Downloaded, true, false),
            model("tiny-model", 1_000_000, ModelFile::Absent, false, false),
            model(
                "large",
                2_185_030_624,
                ModelFile::Partial { received_bytes },
                false,
                true,
            ),
        ];
        assert_eq!(
            table(&models),
            "* small         270 MB  downloaded\n\
             \x20 tiny-model      1 MB  not downloaded\n\
             \x20 large        2185 MB  45% downloaded, needs a GPU"
        );
    }
}

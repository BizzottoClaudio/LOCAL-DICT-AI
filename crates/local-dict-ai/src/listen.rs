//! `local-dict-ai listen`.

use std::io;

use ldict_proto::StopReason;
use ldict_proto::{End, ErrorKind, ExitCode, ListenEvent, ListenRequest, Reply, Request};

use crate::arguments::{ListenArguments, ListenFormat};
use crate::link::{self, Failure, Start};
use crate::watch::Cancellation;
use crate::{diagnose, output_failed, print};

pub fn run(arguments: ListenArguments) -> ExitCode {
    let (format, start) = (arguments.format, arguments.start.into());
    let cancel_on_stdin_eof = arguments.cancel_on_stdin_eof;
    let request = ListenRequest::from(arguments);
    let watched = Cancellation::watch().and_then(|cancellation| {
        if cancel_on_stdin_eof {
            cancellation.watch_stdin()?;
        }
        Ok(cancellation)
    });
    let cancellation = match watched {
        Ok(cancellation) => cancellation,
        Err(error) => {
            diagnose(error);
            return ExitCode::Internal;
        }
    };
    // Nothing is read from the daemon while stdout is blocked: if it stays so,
    // the daemon notices that nobody is reading and cancels the session.
    let outcome = converse(request, start, format, &cancellation).and_then(|end| {
        finish(&end, format)?;
        Ok(end)
    });
    match outcome {
        Ok(end) => {
            if !cancellation.is_cancelled() {
                explain(&end);
            }
            end.exit_code()
        }
        // The end of the process closes the connection, which cancels the
        // session.
        Err(error) => output_failed(&error),
    }
}

/// Forwards the events up to the last one, which is returned. Whatever goes
/// wrong with the daemon becomes an [`End`]; an error is about stdout.
fn converse(
    request: ListenRequest,
    start: Start,
    format: ListenFormat,
    cancellation: &Cancellation,
) -> io::Result<End> {
    let mut segments: Vec<String> = Vec::new();
    let (mut replies, writer) = match link::send(&Request::Listen(request), start) {
        Ok(link) => link,
        Err(failure) => return Ok(end(failure, &segments)),
    };
    cancellation.closes(writer);
    loop {
        let failure = match replies.next() {
            Ok(Reply::Event(ListenEvent::End(end))) => return Ok(end),
            Ok(Reply::Event(event)) => {
                if format == ListenFormat::Jsonl {
                    print_event(&event)?;
                }
                if let ListenEvent::Segment { text, .. } = event {
                    segments.push(text);
                }
                continue;
            }
            Ok(Reply::Warning { message }) => {
                diagnose(message);
                continue;
            }
            Ok(Reply::Error {
                error_kind,
                message,
            }) => Failure {
                error_kind,
                message,
            },
            Ok(
                Reply::Done
                | Reply::Status(_)
                | Reply::Devices(_)
                | Reply::Models(_)
                | Reply::Pull(_)
                | Reply::Program(_)
                | Reply::Check(_),
            ) => Failure::unexpected_reply(),
            Err(_) if cancellation.is_cancelled() => {
                segments.clear();
                Failure {
                    error_kind: ErrorKind::Cancelled,
                    message: "interrupted".into(),
                }
            }
            Err(failure) => failure,
        };
        return Ok(end(failure, &segments));
    }
}

/// The outcome of a session of which the daemon did not tell the end, with
/// the text received so far.
fn end(failure: Failure, segments: &[String]) -> End {
    End {
        text: segments.join(" "),
        reason: StopReason::Error {
            error_kind: failure.error_kind,
            message: failure.message,
        },
    }
}

fn print_event(event: &ListenEvent) -> io::Result<()> {
    print(&serde_json::to_string(event).expect("an event has a JSON form"))
}

fn finish(end: &End, format: ListenFormat) -> io::Result<()> {
    match format {
        ListenFormat::Jsonl => print_event(&ListenEvent::End(end.clone())),
        ListenFormat::Text if end.exit_code().prints_text() && !end.text.is_empty() => {
            print(&end.text)
        }
        ListenFormat::Text => Ok(()),
    }
}

/// Tells a person why the session ended, unless it is what they asked for.
fn explain(end: &End) {
    match &end.reason {
        StopReason::Keyword { .. } | StopReason::Stop | StopReason::Silence => {}
        StopReason::NoSpeech => diagnose("nobody spoke"),
        StopReason::Timeout => diagnose("the maximum duration was reached"),
        StopReason::Error { message, .. } => diagnose(message),
    }
}

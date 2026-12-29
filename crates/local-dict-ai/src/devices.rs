//! `local-dict-ai devices`.

use ldict_proto::{ExitCode, InputDevice, Reply, Request};

use crate::arguments::DevicesCommand;
use crate::link::{Failure, Start};
use crate::{ask, fail, print_report};

pub fn run(DevicesCommand::List { format }: DevicesCommand, start: Start) -> ExitCode {
    match ask(&Request::ListDevices, start) {
        Ok(Reply::Devices(devices)) => print_report(&devices, format, |devices| table(devices)),
        Ok(_) => fail(&Failure::unexpected_reply()),
        Err(failure) => fail(&failure),
    }
}

/// One line for each device; `*` marks the default one.
fn table(devices: &[InputDevice]) -> String {
    if devices.is_empty() {
        return "no microphone is connected".into();
    }
    let names = devices.iter().map(|device| device.name.chars().count());
    let width = names.max().unwrap_or(0);
    let lines: Vec<String> = devices
        .iter()
        .map(|device| {
            let mark = if device.default { '*' } else { ' ' };
            format!("{mark} {:width$}  {}", device.name, device.id)
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_marks_the_default() {
        let device = |id: &str, name: &str, default| InputDevice {
            id: id.into(),
            name: name.into(),
            default,
        };
        let devices = [device("a", "Zoè", false), device("b", "Cuffie", true)];
        assert_eq!(table(&devices), "  Zoè     a\n* Cuffie  b");
        assert_eq!(table(&[]), "no microphone is connected");
    }
}

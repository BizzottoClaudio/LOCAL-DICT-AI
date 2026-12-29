//! The microphones: which one a session uses, and the thread that lists them for
//! the clients.

use std::sync::mpsc::{Receiver, Sender};

use ldict_core::session::ClientId;
use ldict_engine::{DeviceList, OpenError};
use ldict_proto::{ErrorKind, InputDevice, Reply};

use super::models::Refusal;
use super::{Message, Panicked, contain};

/// The microphone that a session asks for.
#[derive(Debug, Clone)]
pub struct Choice {
    /// Its id or, if there is none, its name.
    pub wanted: String,
    /// It comes from the request, not from the configuration: no other
    /// microphone will do.
    pub required: bool,
}

impl Choice {
    /// Finds it among those that are connected. `None` if it is not.
    ///
    /// # Errors
    ///
    /// If the name does not tell which one: even a choice that is not required
    /// is never made in silence.
    pub fn find<'a>(&self, devices: &'a [InputDevice]) -> Result<Option<&'a InputDevice>, Refusal> {
        if let Some(device) = devices.iter().find(|device| device.id == self.wanted) {
            return Ok(Some(device));
        }
        let name = self.wanted.to_lowercase();
        let same = |device: &&InputDevice| device.name.to_lowercase() == name;
        let named: Vec<&InputDevice> = devices.iter().filter(same).collect();
        match named[..] {
            [] => Ok(None),
            [device] => Ok(Some(device)),
            _ => Err(Refusal::new(
                ErrorKind::MicUnavailable,
                format!(
                    "more than one microphone is named {:?}, choose one by its id: {}",
                    self.wanted,
                    describe(named)
                ),
            )),
        }
    }

    /// It is not connected, and these are.
    pub fn missing<'a>(&self, others: impl IntoIterator<Item = &'a InputDevice>) -> Refusal {
        let others = describe(others);
        let others = if others.is_empty() {
            "none is connected".into()
        } else {
            format!("available: {others}")
        };
        Refusal::new(
            ErrorKind::MicUnavailable,
            format!("there is no microphone {:?}; {others}", self.wanted),
        )
    }
}

pub fn describe<'a>(devices: impl IntoIterator<Item = &'a InputDevice>) -> String {
    let devices = devices.into_iter();
    let devices: Vec<String> = devices
        .map(|device| format!("{:?} ({})", device.name, device.id))
        .collect();
    devices.join(", ")
}

impl From<OpenError> for Refusal {
    fn from(error: OpenError) -> Self {
        Self::new(ErrorKind::from(&error), error.to_string())
    }
}

/// Answers the clients that want the list, until their queue is closed. Each
/// gets a list made after its request. If the system does not answer, those
/// that come in the meantime wait for a single attempt.
pub fn answer(devices: &dyn DeviceList, clients: &Receiver<ClientId>, inbox: &Sender<Message>) {
    while let Ok(first) = clients.recv() {
        let waiting: Vec<ClientId> = [first].into_iter().chain(clients.try_iter()).collect();
        let reply = match list(devices) {
            Ok(devices) => Reply::Devices(devices),
            Err(refusal) => {
                log::warn!("{}", refusal.message);
                refusal.into()
            }
        };
        for client in waiting {
            let reply = reply.clone();
            let _ = inbox.send(Message::Answer { client, reply });
        }
    }
}

/// The devices that are connected now.
pub fn list(devices: &dyn DeviceList) -> Result<Vec<InputDevice>, Refusal> {
    let message = match contain(|| devices.list()) {
        Ok(Ok(devices)) => return Ok(devices),
        Ok(Err(error)) => error.to_string(),
        Err(Panicked) => "listing the microphones failed unexpectedly".into(),
    };
    Err(Refusal::new(ErrorKind::MicUnavailable, message))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use ldict_engine::ListError;
    use ldict_proto::Permission;

    use super::*;

    fn devices() -> Vec<InputDevice> {
        let device = |id: &str, name: &str| InputDevice {
            id: id.into(),
            name: name.into(),
            default: false,
        };
        vec![
            device("a", "Cuffie di Zoè"),
            device("b", "USB"),
            device("c", "usb"),
            // As confusing as possible.
            device("d", "a"),
        ]
    }

    fn choice(wanted: &str) -> Choice {
        Choice {
            wanted: wanted.into(),
            required: true,
        }
    }

    #[test]
    fn id_comes_before_name_and_only_the_name_ignores_case() {
        let devices = devices();
        let find = |wanted| {
            let found = choice(wanted).find(&devices).unwrap();
            found.map(|device| device.id.as_str())
        };
        assert_eq!(find("a"), Some("a"));
        assert_eq!(find("A"), Some("d"));
        assert_eq!(find("CUFFIE DI ZOÈ"), Some("a"));
        assert_eq!(find("c"), Some("c"));
        assert_eq!(find("C"), None);
        assert_eq!(find("Cuffie"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn errors_list_the_devices_to_choose_from() {
        let devices = devices();
        // Not even if one has exactly that name.
        let error = choice("USB").find(&devices).unwrap_err();
        assert_eq!(error.error_kind, ErrorKind::MicUnavailable);
        assert_eq!(
            error.message,
            "more than one microphone is named \"USB\", choose one by its id: \
             \"USB\" (b), \"usb\" (c)"
        );
        assert_eq!(
            choice("x").missing(&devices[..2]).message,
            "there is no microphone \"x\"; available: \"Cuffie di Zoè\" (a), \"USB\" (b)"
        );
        assert_eq!(
            choice("x").missing(&[]).message,
            "there is no microphone \"x\"; none is connected"
        );
    }

    /// Breaks at the first call.
    struct Fragile(AtomicUsize);

    impl DeviceList for Fragile {
        fn list(&self) -> Result<Vec<InputDevice>, ListError> {
            assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), 0, "scripted panic");
            Ok(devices())
        }

        fn permission(&self) -> Permission {
            Permission::Authorized
        }
    }

    #[test]
    fn who_waits_shares_an_attempt_and_a_panic_is_an_answer() {
        let system = Fragile(AtomicUsize::new(0));
        let (inbox, messages) = mpsc::channel();
        for is_answered in [false, true] {
            let (queue, clients) = mpsc::channel();
            for number in 0..3 {
                queue.send(ClientId(number)).unwrap();
            }
            drop(queue);
            answer(&system, &clients, &inbox);
            for number in 0..3 {
                let Ok(Message::Answer { client, reply }) = messages.try_recv() else {
                    panic!("no answer");
                };
                assert_eq!(client, ClientId(number));
                assert_eq!(matches!(reply, Reply::Devices(_)), is_answered);
            }
        }
        assert_eq!(system.0.load(Ordering::SeqCst), 2);
    }
}

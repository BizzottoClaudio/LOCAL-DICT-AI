//! What `local-dict-ai devices` tells about the microphones.
//!
//! The JSON form is the public contract of `devices list --format json`, which
//! prints one array:
//!
//! ```json
//! [{"id":"mic0","name":"Built-in","default":true}]
//! ```

use serde::{Deserialize, Serialize};

/// An input device that is connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDevice {
    /// Identifier given by the system.
    pub id: String,
    /// Human-readable name. Two devices can have the same.
    pub name: String,
    /// The one that the system uses when none is chosen.
    pub default: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn device_has_the_documented_json_form() {
        let device = InputDevice {
            id: "mic0".into(),
            name: "Built-in".into(),
            default: true,
        };
        assert_eq!(
            serde_json::to_value(device).unwrap(),
            json!({"id": "mic0", "name": "Built-in", "default": true})
        );
    }
}

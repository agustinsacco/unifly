use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The collections of the Protect API that share list, get, and patch routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectDeviceKind {
    Camera,
    Sensor,
    Light,
    Chime,
    Siren,
    Speaker,
    Relay,
    Viewer,
    Liveview,
    Bridge,
    Fob,
    LinkStation,
    AlarmHub,
}

impl ProtectDeviceKind {
    /// The collection segment in `v1/{collection}`.
    #[must_use]
    pub fn collection(self) -> &'static str {
        match self {
            Self::Camera => "cameras",
            Self::Sensor => "sensors",
            Self::Light => "lights",
            Self::Chime => "chimes",
            Self::Siren => "sirens",
            Self::Speaker => "speakers",
            Self::Relay => "relays",
            Self::Viewer => "viewers",
            Self::Liveview => "liveviews",
            Self::Bridge => "bridges",
            Self::Fob => "fobs",
            Self::LinkStation => "link-stations",
            Self::AlarmHub => "alarm-hubs",
        }
    }

    /// What one record is called in messages.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Sensor => "sensor",
            Self::Light => "light",
            Self::Chime => "chime",
            Self::Siren => "siren",
            Self::Speaker => "speaker",
            Self::Relay => "relay",
            Self::Viewer => "viewer",
            Self::Liveview => "live view",
            Self::Bridge => "bridge",
            Self::Fob => "fob",
            Self::LinkStation => "link station",
            Self::AlarmHub => "alarm hub",
        }
    }
}

/// One Protect record. The fields every kind shares are typed; the rest stay
/// in `extra`, so output carries all the console sent whatever its version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectDevice {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl ProtectDevice {
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.id)
    }

    /// Whether the camera has a second lens aimed at the doorstep.
    #[must_use]
    pub fn has_package_camera(&self) -> bool {
        self.extra
            .get("hasPackageCamera")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

/// What to ask of a camera for a still image.
#[derive(Debug, Clone, Copy, Default)]
pub struct SnapshotOptions {
    /// Ask for 1080p or better. Not every camera supports it.
    pub high_quality: bool,
    /// Use the package camera instead of the main lens.
    pub package_camera: bool,
}

/// Which recording of a camera to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoTrack {
    /// Full resolution.
    #[default]
    High,
    /// The small copy, about a tenth of the size.
    Low,
    /// The package camera of a doorbell that has one.
    Package,
}

impl VideoTrack {
    pub(crate) fn channel(self) -> &'static str {
        match self {
            Self::High => "0",
            Self::Low => "2",
            Self::Package => "3",
        }
    }
}

/// Something a camera noticed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectEvent {
    /// Protect's own name for it, such as `motion` or `ring`.
    pub kind: String,
    pub start: Timestamp,
    pub end: Timestamp,
}

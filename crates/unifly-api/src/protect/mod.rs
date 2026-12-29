//! UniFi Protect Integration API: cameras, sensors, and other Protect devices.

pub mod client;
pub mod types;
mod video;

pub use client::ProtectClient;
pub use types::{ProtectDevice, ProtectDeviceKind, ProtectEvent, SnapshotOptions, VideoTrack};

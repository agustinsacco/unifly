//! UniFi Protect Integration API: cameras, sensors, and other Protect devices.

pub mod client;
pub mod types;

pub use client::ProtectClient;
pub use types::{ProtectDevice, ProtectDeviceKind, SnapshotOptions};

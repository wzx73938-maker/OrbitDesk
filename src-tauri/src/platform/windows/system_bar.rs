// The settings sidecar must use the same takeover and recovery checks as the host.
#[path = "../../../../crates/orbitdesk-native/src/platform/windows/system_bar.rs"]
mod shared;
pub use shared::*;

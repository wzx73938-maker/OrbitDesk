// Share the same safety checks and receipt format with the native desktop engine.
#[path = "../../../../crates/orbitdesk-native/src/platform/windows/recycle_bin.rs"]
mod engine;
pub use engine::*;

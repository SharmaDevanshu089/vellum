//! In-process DX11/DX12 overlay hook DLL skeleton (Milestone 1).

pub use hudhook::Hudhook;
pub use vellum_ipc::VellumSharedPayload;

/// Placeholder initialization check for the overlay hook crate.
pub fn hook_crate_ready() -> bool {
    true
}

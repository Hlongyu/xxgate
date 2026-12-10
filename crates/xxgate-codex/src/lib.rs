pub mod client_source;
pub mod compaction;
pub mod identity_input;
mod identity_trace;
pub mod images;
pub mod ingress;
pub mod provider;
pub mod search;
pub mod wire;

pub const CODEX_VERSION: &str = xxgate_core::accounts::CODEX_PROTOCOL_VERSION;
pub const CODEX_COMMIT: &str = "e238de1bcd1053af0d24da373a37391f5dd4df63";

pub mod model_version;

pub mod routing;

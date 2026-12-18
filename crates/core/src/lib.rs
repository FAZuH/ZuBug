pub mod cvss;
pub mod dirs;
pub mod evidence;
pub mod git;
pub mod price;
pub mod secrets;
pub mod severity;
pub mod stages;
pub mod store;
pub mod util;
pub mod video;

/// zb wire protocol version (MCP `zb_api` handshake + HTTP version
/// endpoints). Unrelated to the MCP `protocolVersion` date string.
pub const PROTOCOL_VERSION: u32 = 1;
pub const MIN_SUPPORTED_PROTOCOL: u32 = 1;
pub const MAX_SUPPORTED_PROTOCOL: u32 = 1;

/// Unified zb API version: the workspace package version, inherited by
/// every workspace crate from `[workspace.package]` in the root
/// Cargo.toml. (tear-model is a separate non-workspace crate and keeps
/// its own package version; it reads these constants instead.)
pub const API_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_constants_are_pinned() {
        assert_eq!(API_VERSION, "0.4.0");
        assert_eq!(PROTOCOL_VERSION, 1);
        assert_eq!(MIN_SUPPORTED_PROTOCOL, 1);
        assert_eq!(MAX_SUPPORTED_PROTOCOL, 1);
    }
}

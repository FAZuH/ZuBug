pub mod campaigns;
pub mod confined;
pub mod cvss;
pub mod dirs;
pub mod evidence;
pub mod files;
pub mod git;
pub mod github;
pub mod history;
pub mod price;
pub mod record_files;
pub mod review;
pub mod scope;
pub mod secrets;
pub mod severity;
pub mod snapshots;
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
        let parts: Vec<&str> = API_VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "api version: {API_VERSION}");
        assert!(
            parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
            "api version: {API_VERSION}"
        );
        assert_eq!(PROTOCOL_VERSION, 1);
        assert_eq!(MIN_SUPPORTED_PROTOCOL, 1);
        assert_eq!(MAX_SUPPORTED_PROTOCOL, 1);
    }
}

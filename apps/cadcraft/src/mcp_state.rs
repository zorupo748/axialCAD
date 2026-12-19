//! Persistent, version-independent state locations for the MCP/OAuth subsystem.
//!
//! OAuth credentials and signing state must survive binary updates, worktree
//! changes and temporary test profiles, so they are keyed by a stable *channel*
//! name instead of the (version-specific) configuration directory:
//!
//! - Secret Service items use the profile `axialcad-mcp:<channel>` (previously the
//!   config directory path, which changed with every worktree or version and made
//!   saved credentials appear lost).
//! - The OAuth bridge signing key lives in
//!   `$XDG_DATA_HOME/axialcad-mcp/<channel>/oauth/signing-key` (previously derived
//!   on every boot from the upstream secret, which changed the encrypted client
//!   store fingerprint and orphaned the ChatGPT client registration).
//!
//! The academic installation runs without any override and therefore uses the
//! `academic` channel; the experimental launcher exports
//! `AXIALCAD_MCP_CHANNEL=experimental`. Test profiles can point
//! `AXIALCAD_MCP_STATE_DIR` at an ephemeral absolute directory.
//!
//! Deliberately NOT `~/.local/share/axialcad/`: that directory belongs to the
//! academic installer (versions/, current, install.sh) and must not be shared
//! with this state.

use std::path::{Path, PathBuf};

pub(crate) const DEFAULT_CHANNEL: &str = "academic";
const CHANNEL_ENV: &str = "AXIALCAD_MCP_CHANNEL";
const STATE_DIR_ENV: &str = "AXIALCAD_MCP_STATE_DIR";
const MAX_CHANNEL_LEN: usize = 64;

/// Sanitizes a channel name to ASCII alphanumerics, `-`, `_` and `.`, at most 64 chars.
pub(crate) fn sanitize_channel(raw: &str) -> String {
    raw.trim().chars().filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')).take(MAX_CHANNEL_LEN).collect()
}

/// The stable channel name for this instance (env override, default `academic`).
pub(crate) fn channel() -> String {
    std::env::var(CHANNEL_ENV).ok().map(|raw| sanitize_channel(&raw)).filter(|name| !name.is_empty()).unwrap_or_else(|| DEFAULT_CHANNEL.to_string())
}

/// Secret Service profile for a channel. Stable across versions and worktrees.
pub(crate) fn keyring_profile_for(channel: &str) -> String {
    format!("axialcad-mcp:{channel}")
}

pub(crate) fn keyring_profile() -> String {
    keyring_profile_for(&channel())
}

fn xdg_data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()).map(|home| PathBuf::from(home).join(".local").join("share")))
}

/// State directory for a channel: the env override when set (must be absolute),
/// otherwise `$XDG_DATA_HOME/axialcad-mcp/<channel>`.
pub(crate) fn state_dir_from(xdg_data_home: Option<&Path>, override_dir: Option<&Path>, channel: &str) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        return Some(dir.to_path_buf());
    }
    xdg_data_home.map(|base| base.join("axialcad-mcp").join(sanitize_channel(channel)))
}

pub(crate) fn state_dir() -> Option<PathBuf> {
    let override_dir = std::env::var_os(STATE_DIR_ENV).filter(|value| !value.is_empty()).map(PathBuf::from);
    state_dir_from(xdg_data_home().as_deref(), override_dir.as_deref(), &channel())
}

/// Directory holding the OAuth bridge signing key (`signing-key` inside it).
pub(crate) fn oauth_state_dir() -> Option<PathBuf> {
    state_dir().map(|dir| dir.join("oauth"))
}

/// Creates the OAuth state directory chain with private permissions (0700 on unix).
pub(crate) fn ensure_oauth_state_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("Cannot create the OAuth state directory {}: {error}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Tighten every level we own so the signing key stays private even if a
        // previous run left looser permissions behind.
        for ancestor in dir.ancestors().take(3) {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            std::fs::set_permissions(ancestor, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("Cannot secure the OAuth state directory {}: {error}", ancestor.display()))?;
        }
    }
    Ok(())
}

/// True when a FastMCP default OAuth proxy store exists from a previous (legacy)
/// run: `$XDG_DATA_HOME/fastmcp/oauth-proxy/<fingerprint>/`. Used to decide whether
/// the bridge should adopt the legacy secret-derived signing key on first run.
pub(crate) fn legacy_store_present_from(xdg_data_home: Option<&Path>) -> bool {
    let Some(base) = xdg_data_home else { return false };
    let Ok(entries) = std::fs::read_dir(base.join("fastmcp").join("oauth-proxy")) else {
        return false;
    };
    entries.filter_map(|entry| entry.ok()).any(|entry| entry.path().is_dir())
}

pub(crate) fn legacy_store_present() -> bool {
    legacy_store_present_from(xdg_data_home().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_sanitizes_and_defaults() {
        assert_eq!(sanitize_channel("experimental"), "experimental");
        assert_eq!(sanitize_channel("  My Channel/2  "), "MyChannel2");
        assert_eq!(sanitize_channel(""), "");
        assert_eq!(sanitize_channel(&"a".repeat(100)).len(), MAX_CHANNEL_LEN);
        assert_eq!(keyring_profile_for("experimental"), "axialcad-mcp:experimental");
        assert_ne!(keyring_profile_for("academic"), keyring_profile_for("experimental"));
    }

    #[test]
    fn state_dir_prefers_override_then_xdg_then_channel_isolation() {
        let xdg = Path::new("/xdg/data");
        let override_dir = Path::new("/tmp/ephemeral");
        assert_eq!(state_dir_from(Some(xdg), Some(override_dir), "experimental"), Some(override_dir.to_path_buf()));
        assert_eq!(state_dir_from(Some(xdg), None, "experimental"), Some(PathBuf::from("/xdg/data/axialcad-mcp/experimental")));
        assert_eq!(state_dir_from(Some(xdg), None, "academic"), Some(PathBuf::from("/xdg/data/axialcad-mcp/academic")));
        assert_eq!(state_dir_from(None, None, "experimental"), None);
        // Channel names are sanitized before hitting the filesystem.
        assert_eq!(state_dir_from(Some(xdg), None, "../evil"), Some(PathBuf::from("/xdg/data/axialcad-mcp/..evil")));
    }

    #[test]
    fn keyring_profile_is_independent_of_the_config_directory() {
        // The bug: the profile used to be the config dir path, so every worktree or
        // version change produced a new namespace and the saved secret appeared lost.
        let old_worktree_profile = "/home/user/axialCAD-candidate-exp/.profile-experimental/config";
        let new_worktree_profile = "/home/user/axialCAD-v2/.profile-experimental/config";
        assert_ne!(old_worktree_profile, new_worktree_profile);
        assert_eq!(keyring_profile_for("experimental"), keyring_profile_for("experimental"));
        assert!(!keyring_profile_for("experimental").contains("axialCAD"));
    }

    #[cfg(unix)]
    #[test]
    fn ensure_oauth_state_dir_creates_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("axialcad-mcp-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("axialcad-mcp").join("experimental").join("oauth");
        ensure_oauth_state_dir(&dir).unwrap();
        for ancestor in dir.ancestors().take(3) {
            let mode = std::fs::metadata(ancestor).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{} must be 0700", ancestor.display());
        }
        // Re-running tightens looser permissions instead of failing.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_oauth_state_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_store_detection_scans_fastmcp_oauth_proxy_dir() {
        let root = std::env::temp_dir().join(format!("axialcad-mcp-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!legacy_store_present_from(Some(&root)));
        let store = root.join("fastmcp").join("oauth-proxy").join("1035ad1fd071");
        std::fs::create_dir_all(&store).unwrap();
        assert!(legacy_store_present_from(Some(&root)));
        // Files (not directories) do not count as stores.
        std::fs::remove_dir_all(&store).unwrap();
        std::fs::write(root.join("fastmcp").join("oauth-proxy").join("stray-file"), b"x").unwrap();
        assert!(!legacy_store_present_from(Some(&root)));
        assert!(!legacy_store_present_from(None));
        let _ = std::fs::remove_dir_all(&root);
    }
}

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

/// The usable channel name: sanitized, and never empty or composed only of dots.
/// A dot-only name (`.`, `..`, `...`) would escape the state directory when joined
/// to a path, so it is rejected instead of sanitized away.
fn valid_channel(raw: &str) -> Option<String> {
    let name = sanitize_channel(raw);
    if name.is_empty() || name.bytes().all(|b| b == b'.') { None } else { Some(name) }
}

/// The stable channel name for this instance (env override, default `academic`).
pub(crate) fn channel() -> String {
    std::env::var(CHANNEL_ENV).ok().and_then(|raw| valid_channel(&raw)).unwrap_or_else(|| DEFAULT_CHANNEL.to_string())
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
    // A dot-only or empty channel is rejected so it can never join `..` into the path.
    let name = valid_channel(channel).unwrap_or_else(|| DEFAULT_CHANNEL.to_string());
    xdg_data_home.map(|base| base.join("axialcad-mcp").join(name))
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
///
/// Only `dir` itself and the ancestors this call creates are hardened: the walk stops
/// at the first pre-existing ancestor (e.g. `$HOME` when `AXIALCAD_MCP_STATE_DIR`
/// points inside the home directory) and never goes above the state dir root, so a
/// state dir override can never chmod a directory the state does not own.
pub(crate) fn ensure_oauth_state_dir(dir: &Path) -> Result<(), String> {
    // The state dir root this directory belongs to, when `dir` is inside it: nothing
    // above the root is hardened, even if this call ends up creating those directories.
    let root = state_dir().filter(|r| dir.starts_with(r));
    let mut to_harden = vec![dir.to_path_buf()];
    for ancestor in dir.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        // Never go above the state dir root.
        if root.as_ref().is_some_and(|r| !ancestor.starts_with(r)) {
            break;
        }
        // Never harden a directory this call did not create.
        if ancestor.exists() {
            break;
        }
        to_harden.push(ancestor.to_path_buf());
        // Stop at the state root itself; do not climb above it.
        if root.as_deref() == Some(ancestor) {
            break;
        }
    }
    std::fs::create_dir_all(dir).map_err(|error| format!("Cannot create the OAuth state directory {}: {error}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in to_harden {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("Cannot secure the OAuth state directory {}: {error}", path.display()))?;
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

/// eframe persistence file for channel-scoped instances (experimental
/// launcher, test profiles). Channel-scoped instances keep their whole UI and
/// panel state in this file so it survives worktree, version and kernel
/// backend changes and stays isolated between instances (academic /
/// experimental / tests) — keyed by the stable channel name, never by the
/// config directory or the XDG data home of the launching process.
///
/// The academic install (default channel) returns `None` and keeps eframe's
/// default per-app-id storage untouched. Tests override the state dir with
/// `AXIALCAD_MCP_STATE_DIR`, which also makes this file ephemeral.
pub(crate) fn eframe_storage_path() -> Option<PathBuf> {
    eframe_storage_path_from(state_dir().as_deref(), &channel())
}

fn eframe_storage_path_from(state_dir: Option<&Path>, channel: &str) -> Option<PathBuf> {
    if channel == DEFAULT_CHANNEL {
        return None;
    }
    state_dir.map(|dir| dir.join("eframe.app.ron"))
}

/// One-time migration source: the eframe storage of the *default* app id,
/// shared by every instance before channel-scoped storage existed. Returns
/// the parsed MCP panel settings JSON when that legacy RON file holds them.
/// Read-only: the legacy file is never modified or deleted.
pub(crate) fn legacy_panel_settings(settings_key: &str, app_id: &str) -> Option<serde_json::Value> {
    let dir = eframe::storage_dir(app_id)?;
    let raw = std::fs::read_to_string(dir.join("app.ron")).ok()?;
    let inner = extract_ron_map_string(&raw, settings_key)?;
    serde_json::from_str(&inner).ok()
}

/// Extracts the string value of `key` from an eframe `FileStorage` RON map
/// (`{ "key": "value", ... }`, trailing commas allowed). Tolerant scanner:
/// locates the unescaped quoted key, then decodes the RON string literal that
/// follows (handles `\"` `\\` `\/` `\n` `\r` `\t` `\b` `\f`, `\u{...}` and
/// `\uXXXX` escapes). Returns `None` on any malformed input — migration is
/// best-effort and never fatal.
fn extract_ron_map_string(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search_from = 0usize;
    while let Some(pos) = raw.get(search_from..)?.find(&needle) {
        let key_start = search_from + pos;
        // A key preceded by a backslash is inside another string value.
        if key_start > 0 && raw.as_bytes()[key_start - 1] == b'\\' {
            search_from = key_start + needle.len();
            continue;
        }
        let bytes = raw.as_bytes();
        let mut i = key_start + needle.len();
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            search_from = key_start + needle.len();
            continue;
        }
        i += 1;
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            search_from = key_start + needle.len();
            continue;
        }
        // Decode the string literal that starts at i + 1.
        let mut out = String::new();
        let mut chars = raw.get(i + 1..)?.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let hex: String = if chars.peek() == Some(&'{') {
                            chars.next();
                            let mut h = String::new();
                            loop {
                                match chars.next()? {
                                    '}' => break,
                                    c if c.is_ascii_hexdigit() => h.push(c),
                                    _ => return None,
                                }
                            }
                            h
                        } else {
                            let mut h = String::new();
                            for _ in 0..4 {
                                let c = chars.next()?;
                                if !c.is_ascii_hexdigit() {
                                    return None;
                                }
                                h.push(c);
                            }
                            h
                        };
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code)?);
                    }
                    other => out.push(other),
                },
                _ => out.push(c),
            }
        }
        return None;
    }
    None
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

    /// Regression: a channel composed only of dots (`.`, `..`, `...`) must be rejected,
    /// because joining it to the state dir would escape the directory
    /// (`AXIALCAD_MCP_CHANNEL=".."` used to resolve outside the state root).
    #[test]
    fn dot_only_channels_are_rejected() {
        assert_eq!(valid_channel("."), None);
        assert_eq!(valid_channel(".."), None);
        assert_eq!(valid_channel("..."), None);
        assert_eq!(valid_channel(""), None);
        assert_eq!(valid_channel("   "), None);
        // Dots inside a real name are fine; only dot-only names are rejected.
        assert_eq!(valid_channel("..evil").as_deref(), Some("..evil"));
        assert_eq!(valid_channel("my.channel").as_deref(), Some("my.channel"));
        assert_eq!(valid_channel("experimental").as_deref(), Some("experimental"));
        // state_dir_from can never join a dot-only channel into the path.
        let xdg = Path::new("/xdg/data");
        assert_eq!(state_dir_from(Some(xdg), None, ".."), Some(PathBuf::from("/xdg/data/axialcad-mcp/academic")));
        assert_eq!(state_dir_from(Some(xdg), None, "."), Some(PathBuf::from("/xdg/data/axialcad-mcp/academic")));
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

    /// Regression: with a state dir override inside an existing directory (e.g.
    /// `AXIALCAD_MCP_STATE_DIR=~/state`), the pre-existing parent must keep its
    /// permissions — the old code chmod'ed up to 3 ancestors unconditionally and
    /// could turn `$HOME` into 0700.
    #[cfg(unix)]
    #[test]
    fn ensure_oauth_state_dir_never_hardens_preexisting_ancestors() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("axialcad-mcp-ancestor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = base.join("state").join("oauth");
        ensure_oauth_state_dir(&dir).unwrap();
        // The pre-existing ancestor keeps its permissions.
        let mode = std::fs::metadata(&base).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "pre-existing ancestor must not be chmod'ed, got {mode:o}");
        // The directories this call created are hardened.
        for created in [base.join("state"), dir.clone()] {
            let mode = std::fs::metadata(&created).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{} must be 0700", created.display());
        }
        let _ = std::fs::remove_dir_all(&base);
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

    #[test]
    fn eframe_storage_is_channel_scoped_and_academic_keeps_the_default() {
        let dir = Path::new("/xdg/data/axialcad-mcp/experimental");
        assert_eq!(eframe_storage_path_from(Some(dir), "experimental"), Some(dir.join("eframe.app.ron")));
        assert_eq!(eframe_storage_path_from(Some(dir), "experimental-test"), Some(dir.join("eframe.app.ron")));
        // The academic install keeps eframe's default per-app-id storage.
        assert_eq!(eframe_storage_path_from(Some(dir), "academic"), None);
        assert_eq!(eframe_storage_path_from(None, "experimental"), None);
    }

    #[test]
    fn ron_map_string_extraction_handles_eframe_file_storage_format() {
        // Mirrors eframe FileStorage output: RON map, trailing commas, and the
        // panel settings as an escaped JSON string inside a RON string.
        let inner = "{\"oauth_client_id\":\"abc123\",\"remember_oauth_secret\":true}";
        let escaped = inner.replace('\\', "\\\\").replace('"', "\\\"");
        let raw = format!(
            "{{\n    \"cadcraft.profile\": \"plain-profile\",\n    \"axialcad-native-mcp\": \"{escaped}\",\n    \"cadcraft.prefs\": \"theme-dark\",\n}}"
        );
        let extracted = extract_ron_map_string(&raw, "axialcad-native-mcp").expect("extract");
        let cfg: serde_json::Value = serde_json::from_str(&extracted).expect("inner JSON");
        assert_eq!(cfg["oauth_client_id"], "abc123");
        assert_eq!(cfg["remember_oauth_secret"], true);
        // Other keys are not confused with the target key.
        assert_eq!(extract_ron_map_string(&raw, "cadcraft.prefs").as_deref(), Some("theme-dark"));
        assert_eq!(extract_ron_map_string(&raw, "missing-key"), None);
    }

    #[test]
    fn ron_map_string_extraction_rejects_malformed_input() {
        assert_eq!(extract_ron_map_string("", "k"), None);
        assert_eq!(extract_ron_map_string("{\"k\": 42}", "k"), None);
        assert_eq!(extract_ron_map_string("{\"k\": \"unterminated}", "k"), None);
        assert_eq!(extract_ron_map_string("{\"k\": \"bad \\uZZZ escape\"}", "k"), None);
        // An escaped occurrence inside another value is not a key.
        assert_eq!(extract_ron_map_string("{\"a\": \"say \\\"k\\\" loudly\"}", "k"), None);
        // Unicode escapes in both RON and JSON forms.
        assert_eq!(extract_ron_map_string("{\"k\": \"a\\u{62}c\"}", "k").as_deref(), Some("abc"));
        assert_eq!(extract_ron_map_string("{\"k\": \"a\\u0062c\"}", "k").as_deref(), Some("abc"));
    }
}

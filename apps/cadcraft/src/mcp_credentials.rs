//! Optional Secret Service integration. Tokens are written on stdin and are never logged.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const MAX_SECRET_BYTES: usize = 4096;

pub(crate) enum Action {
    Lookup,
    Store(String),
    Clear,
}

pub(crate) fn available() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("secret-tool").is_file()))
}

pub(crate) fn run(action: Action, profile: &str) -> Result<Option<String>, String> {
    if let Action::Store(token) = &action
        && token.len() > MAX_SECRET_BYTES
    {
        return Err(format!("Stored credential exceeds the maximum supported length ({MAX_SECRET_BYTES} bytes)."));
    }
    let is_lookup = matches!(action, Action::Lookup);
    let is_clear = matches!(action, Action::Clear);
    let name = match action {
        Action::Lookup => "lookup",
        Action::Store(_) => "store",
        Action::Clear => "clear",
    };
    let mut command = Command::new("secret-tool");
    command.arg(name);
    if matches!(action, Action::Store(_)) {
        command.arg("--label=axialCAD MCP");
    }
    let mut child = command
        .args(["application", "axialCAD", "service", "mcp", "profile", profile])
        .stdin(if matches!(action, Action::Store(_)) { Stdio::piped() } else { Stdio::null() })
        .stdout(if is_lookup { Stdio::piped() } else { Stdio::null() })
        .stderr(if is_lookup || is_clear { Stdio::piped() } else { Stdio::null() })
        .spawn()
        .map_err(|_| "Secret Service is unavailable. Use temporary pairing or install its command-line client.".to_string())?;
    if let Action::Store(token) = action
        && child.stdin.take().is_none_or(|mut stdin| stdin.write_all(token.as_bytes()).is_err())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Secret Service did not accept the credential.".into());
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Secret Service did not respond.".into());
            }
        }
    };
    if is_lookup {
        let stdout = child.stdout.take().ok_or("Secret Service returned no credential.")?;
        let stderr = child.stderr.take().ok_or("Secret Service returned no diagnostic stream.")?;
        let out = read_bounded(stdout, MAX_SECRET_BYTES.saturating_add(2))?;
        let err = read_bounded(stderr, MAX_STDERR_BYTES)?;
        return interpret_lookup(status.code(), &out, &err);
    }
    if is_clear {
        let stderr = child.stderr.take().ok_or("Secret Service returned no diagnostic stream.")?;
        let err = read_bounded(stderr, MAX_STDERR_BYTES)?;
        return interpret_clear(status.code(), &err);
    }
    if status.success() { Ok(None) } else { Err("Secret Service could not complete the request. Check that the keyring is unlocked.".into()) }
}

const MAX_STDERR_BYTES: usize = 1024;

/// Reads at most `max_bytes` from a Secret Service diagnostic stream.
fn read_bounded(reader: impl Read, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "Secret Service returned an unreadable response.".to_string())?;
    if bytes.len() > max_bytes {
        return Err("Secret Service returned an overlong response.".to_string());
    }
    Ok(bytes)
}

/// Interprets a finished `secret-tool lookup`.
///
/// `secret-tool` exits with status 1 and no output at all when no item matches
/// the attributes (verified against the real Secret Service); that is a plain
/// miss, not an error. Any other non-zero exit, or a silent exit 1 accompanied
/// by output on either stream, is a real failure (locked keyring, unreachable
/// service, …) and stays an error.
fn interpret_lookup(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Result<Option<String>, String> {
    match code {
        Some(0) => parse_lookup_output(stdout, MAX_SECRET_BYTES),
        Some(1) if stdout.is_empty() && stderr.is_empty() => Ok(None),
        _ => Err("Secret Service could not complete the request. Check that the keyring is unlocked.".into()),
    }
}

/// Interprets a finished `secret-tool clear`. Clearing a credential that is
/// already absent (silent exit 1) is the desired end state, not an error.
fn interpret_clear(code: Option<i32>, stderr: &[u8]) -> Result<Option<String>, String> {
    match code {
        Some(0) => Ok(None),
        Some(1) if stderr.is_empty() => Ok(None),
        _ => Err("Secret Service could not complete the request. Check that the keyring is unlocked.".into()),
    }
}

/// Reads a `secret-tool lookup` output stream with explicit length bounds.
///
/// Strips at most one trailing CLI line terminator (`\r\n` or `\n`) without trimming
/// spaces from non-empty secrets. Empty or whitespace-only output is treated as missing.
pub(crate) fn parse_lookup_output(reader: impl Read, max_bytes: usize) -> Result<Option<String>, String> {
    let max_with_crlf = max_bytes.saturating_add(2);
    let read_limit = (max_with_crlf as u64).saturating_add(1);
    let mut bytes = Vec::new();
    reader.take(read_limit).read_to_end(&mut bytes).map_err(|_| "Secret Service returned an unreadable credential.".to_string())?;
    if bytes.len() > max_with_crlf {
        return Err(format!("Stored credential exceeds the maximum supported length ({max_bytes} bytes)."));
    }
    let stripped = bytes.strip_suffix(b"\r\n").or_else(|| bytes.strip_suffix(b"\n")).unwrap_or(&bytes);
    let text = std::str::from_utf8(stripped).map_err(|_| "Secret Service returned an unreadable credential.".to_string())?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    if text.len() > max_bytes {
        return Err(format!("Stored credential exceeds the maximum supported length ({max_bytes} bytes)."));
    }
    Ok(Some(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_secrets_longer_than_256_bytes_within_limit() {
        let secret = "k".repeat(512);
        let raw = format!("{secret}\n");
        let parsed = parse_lookup_output(raw.as_bytes(), MAX_SECRET_BYTES).unwrap();
        assert_eq!(parsed.as_deref(), Some(secret.as_str()));
    }

    #[test]
    fn accepts_exact_limit_with_and_without_line_terminators() {
        let exact = "x".repeat(MAX_SECRET_BYTES);
        assert_eq!(parse_lookup_output(exact.as_bytes(), MAX_SECRET_BYTES).unwrap().as_deref(), Some(exact.as_str()));
        let with_lf = format!("{exact}\n");
        assert_eq!(parse_lookup_output(with_lf.as_bytes(), MAX_SECRET_BYTES).unwrap().as_deref(), Some(exact.as_str()));
        let with_crlf = format!("{exact}\r\n");
        assert_eq!(parse_lookup_output(with_crlf.as_bytes(), MAX_SECRET_BYTES).unwrap().as_deref(), Some(exact.as_str()));
    }

    #[test]
    fn rejects_values_over_limit_without_exposing_secret() {
        let marker = "TOPSECRET_MARKER_VALUE";
        let over = format!("{marker}{}", "z".repeat(MAX_SECRET_BYTES + 1 - marker.len()));
        for raw in [over.clone(), format!("{over}\n"), format!("{over}\r\n"), format!("{over}extra\n")] {
            let err = parse_lookup_output(raw.as_bytes(), MAX_SECRET_BYTES).unwrap_err();
            assert!(err.contains("4096"), "error should state the limit: {err}");
            assert!(!err.contains(marker), "error must never expose secret bytes");
        }
    }

    #[test]
    fn treats_empty_and_whitespace_only_output_as_absent() {
        for raw in ["", "\n", "\r\n", "   ", " \t \r\n"] {
            assert_eq!(parse_lookup_output(raw.as_bytes(), MAX_SECRET_BYTES).unwrap(), None);
        }
    }

    #[test]
    fn strips_only_single_output_line_terminator_and_keeps_secret_spaces() {
        assert_eq!(parse_lookup_output(b"  padded-secret  \n".as_slice(), MAX_SECRET_BYTES).unwrap().as_deref(), Some("  padded-secret  "));
        assert_eq!(parse_lookup_output(b"crlf-secret\r\n".as_slice(), MAX_SECRET_BYTES).unwrap().as_deref(), Some("crlf-secret"));
        assert_eq!(parse_lookup_output(b"double-lf\n\n".as_slice(), MAX_SECRET_BYTES).unwrap().as_deref(), Some("double-lf\n"));
        assert_eq!(parse_lookup_output(b"no-terminator".as_slice(), MAX_SECRET_BYTES).unwrap().as_deref(), Some("no-terminator"));
    }

    #[test]
    fn rejects_non_utf8_without_exposing_bytes() {
        let err = parse_lookup_output([0xff, 0xfe, b'\n'].as_slice(), MAX_SECRET_BYTES).unwrap_err();
        assert!(err.contains("unreadable"));
    }

    #[test]
    fn interpret_lookup_distinguishes_a_silent_miss_from_real_errors() {
        // Verified against the real Secret Service: no matching item exits 1
        // with completely empty stdout and stderr.
        assert_eq!(interpret_lookup(Some(1), b"", b"").unwrap(), None);
        // A found secret exits 0 and is parsed normally.
        assert_eq!(interpret_lookup(Some(0), b"s3cret\n", b"").unwrap().as_deref(), Some("s3cret"));
        assert_eq!(interpret_lookup(Some(0), b"", b"").unwrap(), None);
        // Exit 1 with any output on either stream is a real error (e.g. the
        // service is unreachable: "secret-tool: Could not connect: ...").
        assert!(interpret_lookup(Some(1), b"", b"secret-tool: Could not connect").is_err());
        assert!(interpret_lookup(Some(1), b"partial", b"").is_err());
        assert!(interpret_lookup(Some(2), b"", b"").is_err());
        assert!(interpret_lookup(None, b"", b"").is_err());
    }

    #[test]
    fn interpret_clear_treats_an_already_absent_credential_as_success() {
        assert_eq!(interpret_clear(Some(0), b"").unwrap(), None);
        assert_eq!(interpret_clear(Some(1), b"").unwrap(), None);
        assert!(interpret_clear(Some(1), b"secret-tool: Could not connect").is_err());
        assert!(interpret_clear(Some(2), b"").is_err());
        assert!(interpret_clear(None, b"").is_err());
    }

    /// Real Secret Service roundtrip with FICTITIOUS values under a unique probe
    /// profile. Ignored by default (it writes to the developer's real keyring);
    /// run explicitly with `cargo test -p cadcraft -- --ignored real_secret_service`.
    /// Cleans up after itself and never touches real credential profiles.
    #[test]
    #[ignore]
    fn real_secret_service_store_lookup_clear_roundtrip_with_fictitious_values() {
        if !available() {
            eprintln!("skipping: secret-tool is not available");
            return;
        }
        let profile = format!("axialcad-mcp:fictitious-probe-{}", std::process::id());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = run(Action::Clear, &self.0);
            }
        }
        let _cleanup = Cleanup(profile.clone());
        let _ = run(Action::Clear, &profile);
        let value = "fictitious-probe-value-not-a-real-credential";

        // A miss must be Ok(None), never an error: this is the regression for the
        // failed real-world migration (stable namespace empty on first run).
        assert_eq!(run(Action::Lookup, &profile).unwrap(), None);
        run(Action::Store(value.to_string()), &profile).unwrap();
        assert_eq!(run(Action::Lookup, &profile).unwrap(), Some(value.to_string()));
        run(Action::Clear, &profile).unwrap();
        assert_eq!(run(Action::Lookup, &profile).unwrap(), None);
        // Clearing an absent credential is idempotent.
        run(Action::Clear, &profile).unwrap();
    }
}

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
        .stdout(if matches!(action, Action::Lookup) { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null())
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
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err("Secret Service could not complete the request. Check that the keyring is unlocked.".into()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Secret Service did not respond.".into());
            }
        }
    }
    if name != "lookup" {
        return Ok(None);
    }
    let stdout = child.stdout.take().ok_or("Secret Service returned no credential.")?;
    parse_lookup_output(stdout, MAX_SECRET_BYTES)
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
}

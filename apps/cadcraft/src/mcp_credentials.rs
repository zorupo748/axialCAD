//! Optional Secret Service integration. Tokens are written on stdin and are never logged.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
    let mut token = String::new();
    child
        .stdout
        .take()
        .ok_or("Secret Service returned no credential.")?
        .take(256)
        .read_to_string(&mut token)
        .map_err(|_| "Secret Service returned an unreadable credential.")?;
    Ok(Some(token.trim().to_owned()))
}

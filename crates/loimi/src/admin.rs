//! `loimi admin`: break-glass recovery for the single administrator account.
//!
//! Two paths, both required because loimi is normally operated from outside
//! the host:
//!
//! * local (default): edit the management state directory on this host without
//!   any network connection. This still works when the management service is
//!   down or misconfigured.
//! * remote (`--remote`): call `/api/v1/admin/*` over TLS with the management
//!   Bearer token, using `--server`/`--ca` or the configuration.
//!
//! No verb accepts the password on the command line: it is read twice from the
//! terminal without echo, or once from standard input with `--password-stdin`.

use crate::auth::AuthStore;
use crate::cli::{AdminAction, AdminArgs};
use loimi_core::{Error, config::Config};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, IsTerminal, Write},
    os::fd::AsRawFd,
    path::Path,
};

const PASSWORD_MIN: usize = 15;
const PASSWORD_MAX: usize = 128;

/// Run one `loimi admin` action.
///
/// The configuration is loaded here so the caller only forwards the global
/// `-c/--config`, `--server` and `--ca` options.
pub fn run(
    args: &AdminArgs,
    config_path: &Path,
    server: Option<&str>,
    ca: Option<&Path>,
) -> Result<Value, Error> {
    let config = Config::load(config_path)?;
    if args.remote {
        run_remote(args, &config, config_path, server, ca)
    } else {
        run_local(args, &config, config_path)
    }
}

fn run_local(args: &AdminArgs, config: &Config, config_path: &Path) -> Result<Value, Error> {
    let store = AuthStore::existing_for(config, Some(config_path))?;
    match &args.action {
        AdminAction::ResetBootstrap => store
            .reset_bootstrap(None)
            .map_err(|error| error.into_error()),
        AdminAction::ResetPassword {
            password_stdin,
            username,
        } => {
            // Refuse a doomed reset before asking for a password, so a script
            // reading stderr sees only the error envelope.
            match store.username() {
                None => {
                    return Err(Error::new(
                        "auth_admin",
                        "no administrator account exists; run loimi admin reset-bootstrap first",
                    )
                    .with_kind("not_configured"));
                }
                Some(current) => {
                    if let Some(expected) = username
                        && expected.trim().to_ascii_lowercase() != current
                    {
                        return Err(Error::new(
                            "auth_admin",
                            "the configured administrator has a different username",
                        )
                        .with_kind("username_mismatch"));
                    }
                }
            }
            let password = read_new_password(*password_stdin)?;
            // Show how many sessions the reset will invalidate *before* the
            // change is applied, so an operator knows what is about to happen.
            let active = store.session_count().map_err(|error| error.into_error())?;
            eprintln!(
                "Resetting the administrator password will invalidate {active} active session(s) and clear TOTP, recovery codes and failed-login lockout."
            );
            store
                .reset_password(username.as_deref(), &password)
                .map_err(|error| error.into_error())
        }
        AdminAction::RevokeSessions => store
            .revoke_all_sessions()
            .map_err(|error| error.into_error()),
    }
}

fn run_remote(
    args: &AdminArgs,
    config: &Config,
    config_path: &Path,
    server: Option<&str>,
    ca: Option<&Path>,
) -> Result<Value, Error> {
    let target = crate::client::remote_target(config, config_path, server, ca)?;
    let token = &config.management.token;
    let post = |path: &str, body: Value| {
        crate::client::request_target(&target, token, "POST", path, Some(body))
    };
    match &args.action {
        AdminAction::ResetBootstrap => post("/api/v1/admin/reset-bootstrap", json!({})),
        AdminAction::ResetPassword {
            password_stdin,
            username,
        } => {
            let password = read_new_password(*password_stdin)?;
            let mut body = json!({"password": password});
            if let Some(username) = username {
                body["username"] = json!(username);
            }
            post("/api/v1/admin/reset-password", body)
        }
        AdminAction::RevokeSessions => post("/api/v1/admin/revoke-sessions", json!({})),
    }
}

/// Read the replacement password from the terminal (twice, no echo) or from
/// the first line of standard input. Never from argv.
fn read_new_password(from_stdin: bool) -> Result<String, Error> {
    read_new_password_inner(from_stdin).map_err(|error| {
        if error.kind().is_some() {
            error
        } else {
            error.with_kind("password_input")
        }
    })
}

fn read_new_password_inner(from_stdin: bool) -> Result<String, Error> {
    let password = if from_stdin {
        read_stdin_line()?
    } else {
        if !io::stdin().is_terminal() {
            return Err(Error::new(
                "password_input",
                "standard input is not a terminal; pass --password-stdin and send the new password on the first line",
            ));
        }
        prompt_twice()?
    };
    check_new_password(&password)?;
    Ok(password)
}

fn check_new_password(password: &str) -> Result<(), Error> {
    let count = password.chars().count();
    if count < PASSWORD_MIN {
        return Err(Error::new(
            "password_too_short",
            "password must be at least 15 characters",
        )
        .with_kind("password_too_short"));
    }
    if count > PASSWORD_MAX {
        return Err(Error::new(
            "password_too_long",
            "password must be at most 128 characters",
        )
        .with_kind("password_too_long"));
    }
    // The same validation the server applies (NFC, full blocklist compare),
    // including the named refusal reason.
    crate::auth::check_password(password)
        .map(|_| ())
        .map_err(|(kind, message)| Error::new(kind, message).with_kind(kind))
}

fn read_stdin_line() -> Result<String, Error> {
    let mut line = String::new();
    let stdin = io::stdin();
    let mut lock = stdin.lock();
    lock.read_line(&mut line).map_err(|error| {
        Error::new(
            "password_input",
            format!("cannot read the password from standard input: {error}"),
        )
    })?;
    let line = line
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .to_owned();
    if line.is_empty() {
        return Err(Error::new(
            "password_input",
            "standard input contained no password",
        ));
    }
    Ok(line)
}

fn prompt_twice() -> Result<String, Error> {
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|error| {
            Error::new(
                "password_input",
                format!(
                    "cannot open /dev/tty for the password prompt: {error}; use --password-stdin"
                ),
            )
        })?;
    let first = read_hidden(&mut tty, "New administrator password: ")?;
    if first.is_empty() {
        return Err(Error::new("password_input", "no password was entered"));
    }
    let second = read_hidden(&mut tty, "Repeat the new password: ")?;
    if first != second {
        return Err(Error::new(
            "password_mismatch",
            "the two passwords do not match; nothing was changed",
        ));
    }
    Ok(first)
}

/// Prompt on `tty` with terminal echo disabled, returning one line.
fn read_hidden(tty: &mut std::fs::File, prompt: &str) -> Result<String, Error> {
    let fd = tty.as_raw_fd();
    let mut original: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut original) } != 0 {
        return Err(Error::new(
            "password_input",
            "cannot read terminal settings; use --password-stdin",
        ));
    }
    let mut hidden = original;
    hidden.c_lflag &= !libc::ECHO;
    tty.write_all(prompt.as_bytes())
        .and_then(|()| tty.flush())
        .map_err(|error| Error::new("password_input", error.to_string()))?;
    if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &hidden) } != 0 {
        return Err(Error::new(
            "password_input",
            "cannot disable terminal echo; use --password-stdin",
        ));
    }
    let mut line = String::new();
    let read = {
        let mut reader = io::BufReader::new(&mut *tty);
        reader.read_line(&mut line)
    };
    // Restore the terminal before reporting any error.
    unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &original) };
    let _ = tty.write_all(b"\n");
    read.map_err(|error| Error::new("password_input", error.to_string()))?;
    Ok(line
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_validation_matches_the_server_rules() {
        assert!(check_new_password("correct horse battery staple").is_ok());
        assert_eq!(
            check_new_password("short").unwrap_err().stage(),
            "password_too_short"
        );
        let long = "a".repeat(129);
        assert_eq!(
            check_new_password(&long).unwrap_err().stage(),
            "password_too_long"
        );
        let blocked = check_new_password("passwordpassword").unwrap_err();
        assert_eq!(blocked.stage(), "password_blocklisted");
        assert_eq!(blocked.kind(), Some("password_blocklisted"));
    }

    #[test]
    fn local_admin_actions_work_without_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("loimi.kdl");
        let state = dir.path().join("management");
        let config = format!(
            "schema 1\nmanagement {{ listen \"127.0.0.1:8787\"; token \"0123456789abcdef0123456789abcdef\"; state-dir \"{}\"; }}\ndns {{ upstream \"127.0.0.1:53\"; }}\n",
            state.display()
        );
        std::fs::write(&config_path, config).unwrap();
        let args = |action, remote| AdminArgs { action, remote };
        // reset-bootstrap creates a token and a URL without any account.
        let created = run(
            &args(AdminAction::ResetBootstrap, false),
            &config_path,
            None,
            None,
        )
        .unwrap();
        let url = created["bootstrap_url"].as_str().unwrap();
        assert!(url.starts_with("http://127.0.0.1:8787/bootstrap?t="));
        assert_eq!(created["token"].as_str().unwrap().len(), 32);
        // reset-password refuses when no account exists.
        let error = run(
            &args(
                AdminAction::ResetPassword {
                    password_stdin: true,
                    username: None,
                },
                false,
            ),
            &config_path,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(error.kind(), Some("not_configured"));
        // revoke-sessions is a no-op with no sessions.
        let revoked = run(
            &args(AdminAction::RevokeSessions, false),
            &config_path,
            None,
            None,
        )
        .unwrap();
        assert_eq!(revoked["revoked_sessions"], 0);
    }
}

//! `loimi admin` command definitions.
use clap::{Args, Subcommand};
use serde_json::Value;

/// Manage the administrator account, sessions and bootstrap token.
#[derive(Debug, Args)]
#[command(after_help = "Examples
  loimi admin reset-bootstrap -c /etc/loimi/loimi.kdl
  loimi admin reset-password --remote --server https://gw.example:8787
  loimi admin revoke-sessions --remote --server https://gw.example:8787

Without --remote the state directory on this host is edited directly and no
network connection is made. With --remote the running gateway is contacted
over TLS with the management token. No command accepts the password as an
argument: use the interactive prompt or --password-stdin.")]
pub struct AdminArgs {
    #[command(subcommand)]
    pub action: AdminAction,
    /// Call the running gateway instead of local state.
    #[arg(long, global = true)]
    pub remote: bool,
}

#[derive(Debug, Subcommand)]
pub enum AdminAction {
    /// Rotate the one-time bootstrap token when no account exists.
    #[command(after_help = "Example
  loimi admin reset-bootstrap -c /etc/loimi/loimi.kdl

The old token stops working immediately. The new link is printed once; the
plaintext token is never stored, only its SHA-256 hash in bootstrap.json.")]
    ResetBootstrap,
    /// Reset the administrator password and revoke every session.
    #[command(after_help = "Examples
  loimi admin reset-password -c /etc/loimi/loimi.kdl
  printf '%s\n' \"$NEW_PASSWORD\" | loimi admin reset-password --password-stdin
  loimi admin reset-password --remote --server https://gw.example:8787

The new password is read twice from the terminal, or once from standard
input with --password-stdin. The number of sessions that will be invalidated
is shown before the reset. TOTP, recovery codes and failed-login lockout are
cleared as well.")]
    ResetPassword {
        /// Read the new password from standard input.
        #[arg(long)]
        password_stdin: bool,
        /// Administrator username to reset (default: stored).
        #[arg(long)]
        username: Option<String>,
    },
    /// Revoke every administrator session.
    #[command(after_help = "Example
  loimi admin revoke-sessions --remote --server https://gw.example:8787

Every browser session is signed out; the account, password and TOTP stay
unchanged. The management token is not affected.")]
    RevokeSessions,
}

/// Human-readable projection for the admin commands. JSON output uses the
/// response object unchanged.
pub fn text(action: &AdminAction, value: &Value) -> String {
    match action {
        AdminAction::ResetBootstrap => {
            let url = value["bootstrap_url"].as_str().unwrap_or("");
            format!(
                "Administrator setup is not complete. Open:\n  {url}\nThis link stays valid until the first administrator account is created.\nThe token is shown only this once; if it is lost run: loimi admin reset-bootstrap"
            )
        }
        AdminAction::ResetPassword { .. } => {
            let revoked = value["revoked_sessions"].as_u64().unwrap_or(0);
            let username = value["username"].as_str().unwrap_or("administrator");
            format!(
                "Password reset for {username}. {revoked} session(s) were invalidated; TOTP, recovery codes and failed-login lockout were cleared."
            )
        }
        AdminAction::RevokeSessions => {
            let revoked = value["revoked_sessions"].as_u64().unwrap_or(0);
            format!("Revoked {revoked} session(s).")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;

    fn parse(args: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(["loimi"].into_iter().chain(args.split_whitespace()))
    }

    #[test]
    fn admin_commands_parse_and_never_take_a_password_argument() {
        assert!(matches!(
            parse("admin reset-bootstrap").unwrap().command,
            Command::Admin(AdminArgs {
                action: AdminAction::ResetBootstrap,
                remote: false
            })
        ));
        assert!(matches!(
            parse("admin reset-bootstrap --remote").unwrap().command,
            Command::Admin(AdminArgs {
                action: AdminAction::ResetBootstrap,
                remote: true
            })
        ));
        assert!(matches!(
            parse("admin reset-password --password-stdin --username admin")
                .unwrap()
                .command,
            Command::Admin(AdminArgs {
                action: AdminAction::ResetPassword {
                    password_stdin: true,
                    username: Some(_)
                },
                remote: false
            })
        ));
        assert!(matches!(
            parse("admin revoke-sessions --remote").unwrap().command,
            Command::Admin(AdminArgs {
                action: AdminAction::RevokeSessions,
                remote: true
            })
        ));
        // There is no password argument: a stray value is a usage error.
        for args in [
            "admin reset-password secret-password",
            "admin reset-password --password secret-password",
            "admin reset-bootstrap --password secret-password",
            "admin",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
    }
}

//! Administrator account, bootstrap token, sessions, CSRF and TOTP.
//!
//! loimi is normally headless and operated from outside the host, so the
//! management surface authenticates a single administrator with a password
//! (plus optional TOTP and one-time recovery codes), server-side sessions,
//! CSRF and Origin checks. The management token remains a Bearer credential
//! for the CLI and for break-glass recovery; `/api/v1/admin/*` accepts only
//! that token, while `/api/v1/auth/*` also accepts a session cookie.

use crate::api::AppState;
use axum::{
    Extension, Json, Router,
    extract::{Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use icu_normalizer::ComposingNormalizerBorrowed;
use loimi_core::{
    Error,
    config::Config,
    observation::{SOURCE_REVISION, captured_at},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub const SESSION_COOKIE: &str = "loimi_session";
pub const CSRF_COOKIE: &str = "loimi_csrf";
pub const CSRF_HEADER: &str = "x-loimi-csrf";

const SESSION_TTL_SECS: i64 = 12 * 60 * 60;
const SESSION_TOUCH_SECS: i64 = 60;
const PBKDF2_ITERATIONS: u32 = 210_000;
const PASSWORD_MIN_CHARS: usize = 15;
const PASSWORD_MAX_CHARS: usize = 128;
const USERNAME_MAX_CHARS: usize = 64;
const MAX_LOGIN_FAILURES: u32 = 20;
const BACKOFF_START_FAILURES: u32 = 5;
const BACKOFF_BASE_SECS: u64 = 30;
const BACKOFF_MAX_SECS: u64 = 3600;
/// How long the account stays locked after [`MAX_LOGIN_FAILURES`] failed
/// sign-ins. A lockout is a cooling-off window, not a permanent state: a
/// LAN client must not be able to lock the sole administrator out forever.
const LOCKOUT_SECS: u64 = 15 * 60;
const LOGIN_STATE_VERSION: u32 = 2;
const TOTP_STEP_SECS: u64 = 30;
const TOTP_DIGITS: u32 = 6;
const RECOVERY_CODE_COUNT: usize = 10;
const ACCOUNT_FILE: &str = "account.json";
const SESSIONS_FILE: &str = "sessions.json";
const LOGIN_STATE_FILE: &str = "login-state.json";
const BOOTSTRAP_FILE: &str = "bootstrap.json";
const LOCK_FILE: &str = "auth.lock";

/// Breached and trivially guessable passwords. NIST SP 800-63B-4 requires a
/// full comparison against a blocklist and a named rejection reason. The list
/// is deliberately small and embedded: loimi ships as a single binary with no
/// runtime network dependency, so the list cannot be fetched.
const PASSWORD_BLOCKLIST: &[&str] = &[
    "123456789012345",
    "1234567890123456",
    "123456789012345678",
    "12345678901234567890",
    "000000000000000",
    "111111111111111",
    "aaaaaaaaaaaaaaaa",
    "passwordpassword",
    "passwordpassword1",
    "password12345678",
    "password123456789",
    "password1234567890",
    "password!password",
    "passw0rdpassw0rd",
    "p@ssw0rdp@ssw0rd",
    "qwertyuiopasdfgh",
    "qwertyuiop123456",
    "qwerty1234567890",
    "qwertyuiopqwertyuiop",
    "1q2w3e4r5t6y7u8i",
    "1qaz2wsx3edc4rfv",
    "qazwsxedcrfvtgb",
    "asdfghjklzxcvbnm",
    "zxcvbnmasdfghjkl",
    "abcdefghijklmnop",
    "abcdefghijklmnopqrst",
    "1234567890abcdef",
    "0123456789abcdef",
    "aa12345678901234",
    "iloveyouiloveyou",
    "iloveyou123456",
    "letmeinletmein",
    "welcomewelcome",
    "welcome12345678",
    "adminadminadmin",
    "admin123456789",
    "administrator",
    "monkeymonkeymonkey",
    "dragon123456789",
    "sunshinesunshine",
    "princessprincess",
    "footballfootball",
    "baseballbaseball",
    "trustno1trustno1",
    "correcthorsebatterystaple",
    "thisisapassword",
    "thisismypassword",
    "changemechangeme",
    "secretpassword",
    "mypassword123456",
];

/// Settings the store needs from the configuration.
#[derive(Debug, Clone)]
pub struct AuthSettings {
    pub listen: SocketAddr,
    pub token: String,
    pub public_url: Option<String>,
    pub tls: bool,
}

impl AuthSettings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            listen: config.management.listen,
            token: config.management.token.clone(),
            public_url: config.management.public_url.clone(),
            tls: config.management.tls.is_some(),
        }
    }
}

struct StoreInner {
    dir: PathBuf,
    settings: AuthSettings,
    lock: Mutex<()>,
    startup_token: Option<String>,
    clock: Clock,
}

/// Wall-clock source for every auth decision. Injected so lockout and backoff
/// tests advance time instead of sleeping.
#[derive(Clone)]
enum Clock {
    System,
    /// Test-only manual clock: a production binary never constructs it, so the
    /// variant is absent from non-test builds instead of reading as dead code.
    #[cfg(test)]
    Manual(Arc<std::sync::atomic::AtomicI64>),
}

impl Clock {
    #[cfg(test)]
    fn fixed(secs: i64) -> Self {
        Self::Manual(Arc::new(std::sync::atomic::AtomicI64::new(secs)))
    }

    fn now(&self) -> i64 {
        match self {
            Self::System => now_secs(),
            #[cfg(test)]
            Self::Manual(now) => now.load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    #[cfg(test)]
    fn advance(&self, seconds: i64) {
        if let Self::Manual(now) = self {
            now.fetch_add(seconds, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Persistent account, bootstrap, session and lockout state.
///
/// Cloning shares the same in-process lock; every mutation also takes an
/// advisory lock on `auth.lock` so the local CLI and a running server do not
/// overwrite each other. All state is re-read from disk per operation.
#[derive(Clone)]
pub struct AuthStore {
    inner: Arc<StoreInner>,
}

impl AuthStore {
    /// Open the state directory, creating the bootstrap token when no account
    /// and no bootstrap file exist. Call once at startup so the one-time token
    /// can be printed; later calls reuse the stored hash.
    pub fn open(state_dir: &Path, settings: AuthSettings) -> Result<Self, Error> {
        Self::open_inner(state_dir, settings, true).map_err(AuthError::into_error)
    }

    /// Open without creating a bootstrap token (used by local admin commands).
    pub fn open_existing(state_dir: &Path, settings: AuthSettings) -> Result<Self, Error> {
        Self::open_inner(state_dir, settings, false).map_err(AuthError::into_error)
    }

    pub fn load(config: &Config, state_dir: &Path) -> Result<Self, Error> {
        Self::open(state_dir, AuthSettings::from_config(config))
    }

    /// Resolve the management state directory from the configuration and open
    /// it, creating the bootstrap token when setup has not happened yet.
    pub fn load_for(config: &Config, config_path: Option<&Path>) -> Result<Self, Error> {
        let dir = crate::state::management_dir(config, config_path).map_err(|error| {
            Error::new(
                "auth_storage",
                format!("management state directory: {error}"),
            )
        })?;
        Self::open(&dir, AuthSettings::from_config(config))
    }

    /// Like [`load_for`] but never creates a bootstrap token.
    pub fn existing_for(config: &Config, config_path: Option<&Path>) -> Result<Self, Error> {
        let dir = crate::state::management_dir(config, config_path).map_err(|error| {
            Error::new(
                "auth_storage",
                format!("management state directory: {error}"),
            )
        })?;
        Self::open_existing(&dir, AuthSettings::from_config(config))
    }

    fn open_inner(
        state_dir: &Path,
        settings: AuthSettings,
        create_bootstrap: bool,
    ) -> Result<Self, AuthError> {
        Self::open_inner_at(state_dir, settings, create_bootstrap, Clock::System)
    }

    fn open_inner_at(
        state_dir: &Path,
        settings: AuthSettings,
        create_bootstrap: bool,
        clock: Clock,
    ) -> Result<Self, AuthError> {
        crate::state::ensure_private_dir(state_dir).map_err(storage)?;
        let has_account = state_dir.join(ACCOUNT_FILE).is_file();
        let has_bootstrap = state_dir.join(BOOTSTRAP_FILE).is_file();
        let mut startup_token = None;
        if create_bootstrap && !has_account && !has_bootstrap {
            let token = generate_bootstrap_token();
            let file = BootstrapFile {
                schema_version: 1,
                token_hash: bootstrap_token_hash(&token),
                created_at: captured_at(),
            };
            let bytes =
                serde_json::to_vec_pretty(&file).map_err(|error| corrupt(&error.to_string()))?;
            write_private(state_dir, BOOTSTRAP_FILE, &bytes)?;
            startup_token = Some(token);
        }
        Ok(Self {
            inner: Arc::new(StoreInner {
                dir: state_dir.to_path_buf(),
                settings,
                lock: Mutex::new(()),
                startup_token,
                clock,
            }),
        })
    }

    fn now(&self) -> i64 {
        self.inner.clock.now()
    }

    pub fn settings(&self) -> &AuthSettings {
        &self.inner.settings
    }

    pub fn state_dir(&self) -> &Path {
        &self.inner.dir
    }

    /// Constant-time comparison against the configured management token.
    pub fn verify_bearer(&self, token: &str) -> bool {
        ct_eq(token.as_bytes(), self.inner.settings.token.as_bytes())
    }

    pub fn configured(&self) -> bool {
        self.inner.dir.join(ACCOUNT_FILE).is_file()
    }

    pub fn bootstrap_exists(&self) -> bool {
        self.inner.dir.join(BOOTSTRAP_FILE).is_file()
    }

    pub fn username(&self) -> Option<String> {
        self.read_account()
            .ok()
            .flatten()
            .map(|account| account.username)
    }

    /// One-time startup notice: the bootstrap URL when this process generated
    /// the token, otherwise the recovery command when setup is still pending.
    pub fn startup_message(&self) -> Option<String> {
        if self.configured() {
            return None;
        }
        let warning = if self.inner.settings.tls {
            String::new()
        } else {
            "\nWarning: this connection is not encrypted (HTTP). The password will cross the network in clear text.".to_owned()
        };
        Some(match &self.inner.startup_token {
            Some(token) => {
                let url = self.bootstrap_url(token, None);
                format!(
                    "loimi administrator setup is not complete. Open:\n  {url}\nThis link stays valid until the first administrator account is created.\nIf it is lost, run: loimi admin reset-bootstrap{warning}"
                )
            }
            None => format!(
                "loimi administrator setup is not complete, but the bootstrap token cannot be recovered from bootstrap.json.\nRun: loimi admin reset-bootstrap{warning}"
            ),
        })
    }

    fn bootstrap_url(&self, token: &str, host: Option<&str>) -> String {
        let settings = &self.inner.settings;
        let base = if let Some(public) = &settings.public_url {
            public.trim_end_matches('/').to_owned()
        } else {
            let scheme = if settings.tls { "https" } else { "http" };
            let authority = host
                .map(str::to_owned)
                .unwrap_or_else(|| default_authority(settings.listen));
            format!("{scheme}://{authority}")
        };
        format!("{base}/bootstrap?t={token}")
    }

    // ---- persistence -----------------------------------------------------

    fn read_account(&self) -> Result<Option<Account>, AuthError> {
        let Some(bytes) = read_private(&self.inner.dir, ACCOUNT_FILE)? else {
            return Ok(None);
        };
        let account: Account =
            serde_json::from_slice(&bytes).map_err(|error| corrupt(&error.to_string()))?;
        if account.schema_version != 1 {
            return Err(corrupt("unsupported account record version"));
        }
        Ok(Some(account))
    }

    fn write_account(&self, account: &Account) -> Result<(), AuthError> {
        let bytes =
            serde_json::to_vec_pretty(account).map_err(|error| corrupt(&error.to_string()))?;
        write_private(&self.inner.dir, ACCOUNT_FILE, &bytes)
    }

    fn read_sessions(&self) -> Result<SessionsFile, AuthError> {
        let Some(bytes) = read_private(&self.inner.dir, SESSIONS_FILE)? else {
            return Ok(SessionsFile {
                schema_version: 1,
                sessions: Vec::new(),
            });
        };
        let sessions: SessionsFile =
            serde_json::from_slice(&bytes).map_err(|error| corrupt(&error.to_string()))?;
        if sessions.schema_version != 1 {
            return Err(corrupt("unsupported session record version"));
        }
        Ok(sessions)
    }

    fn write_sessions(&self, sessions: &SessionsFile) -> Result<(), AuthError> {
        let bytes =
            serde_json::to_vec_pretty(sessions).map_err(|error| corrupt(&error.to_string()))?;
        write_private(&self.inner.dir, SESSIONS_FILE, &bytes)
    }

    fn read_login_state(&self) -> Result<LoginState, AuthError> {
        let Some(bytes) = read_private(&self.inner.dir, LOGIN_STATE_FILE)? else {
            return Ok(LoginState::default());
        };
        let state: LoginState =
            serde_json::from_slice(&bytes).map_err(|error| corrupt(&error.to_string()))?;
        if state.schema_version > LOGIN_STATE_VERSION {
            return Err(corrupt("unsupported login state version"));
        }
        Ok(state)
    }

    fn write_login_state(&self, state: &LoginState) -> Result<(), AuthError> {
        let state = LoginState {
            schema_version: LOGIN_STATE_VERSION,
            ..state.clone()
        };
        let bytes =
            serde_json::to_vec_pretty(&state).map_err(|error| corrupt(&error.to_string()))?;
        write_private(&self.inner.dir, LOGIN_STATE_FILE, &bytes)
    }

    /// Login state for a recovery operation that overwrites the record.
    ///
    /// An unreadable `login-state.json` must not make the break-glass commands
    /// fail: they replace the record with a clean one, which is exactly the
    /// recovery an operator asked for. Ordinary login keeps failing closed
    /// (`auth_storage`) so corrupted state never silently resets the counter.
    fn login_state_for_recovery(&self) -> LoginState {
        self.read_login_state().unwrap_or_else(|error| {
            tracing::warn!(?error, "replacing unreadable login state during recovery");
            LoginState::default()
        })
    }

    fn lock_store(&self) -> Result<StoreLock<'_>, AuthError> {
        let guard = self
            .inner
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = self.inner.dir.join(LOCK_FILE);
        let file = fs::OpenOptions::new()
            .create(true)
            // The lock file carries no data; never truncate it while another
            // process may hold the lock on the same inode.
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(storage)?;
        file.lock().map_err(storage)?;
        Ok(StoreLock {
            _guard: guard,
            _file: file,
        })
    }

    // ---- sessions --------------------------------------------------------

    fn authenticate_session(&self, cookie: &str) -> Result<Option<SessionRecord>, AuthError> {
        if cookie.len() < 20 || cookie.len() > 128 {
            return Ok(None);
        }
        let hash = sha256_hex(cookie.as_bytes());
        let _lock = self.lock_store()?;
        let mut sessions = self.read_sessions()?;
        let now = self.now();
        let before = sessions.sessions.len();
        sessions.sessions.retain(|session| session.expires_at > now);
        let mut found = None;
        let mut touched = false;
        for record in &mut sessions.sessions {
            if ct_eq(record.id_hash.as_bytes(), hash.as_bytes()) {
                if now - record.last_seen_at >= SESSION_TOUCH_SECS {
                    record.last_seen_at = now;
                    touched = true;
                }
                found = Some(record.clone());
                break;
            }
        }
        if sessions.sessions.len() != before || touched {
            self.write_sessions(&sessions)?;
        }
        Ok(found)
    }

    fn revoke_session_locked(&self, public_id: &str) -> Result<(), AuthError> {
        let mut sessions = self.read_sessions()?;
        let before = sessions.sessions.len();
        sessions
            .sessions
            .retain(|session| session.public_id != public_id);
        if sessions.sessions.len() != before {
            self.write_sessions(&sessions)?;
        }
        Ok(())
    }

    fn revoke_all_sessions_locked(&self) -> Result<usize, AuthError> {
        let now = self.now();
        let mut sessions = self.read_sessions()?;
        sessions.sessions.retain(|session| session.expires_at > now);
        let revoked = sessions.sessions.len();
        sessions.sessions.clear();
        self.write_sessions(&sessions)?;
        Ok(revoked)
    }

    /// Number of active (unexpired) sessions.
    pub fn session_count(&self) -> Result<usize, AuthError> {
        let now = self.now();
        let sessions = self.read_sessions()?;
        Ok(sessions
            .sessions
            .iter()
            .filter(|session| session.expires_at > now)
            .count())
    }

    // ---- login -----------------------------------------------------------

    fn login(&self, request: &LoginRequest, tls: bool) -> Result<(Value, Vec<String>), AuthError> {
        let _lock = self.lock_store()?;
        let now = self.now();
        let mut login_state = self.read_login_state()?;
        if login_state.locked {
            if login_state.locked_until > now {
                return Err(locked_error((login_state.locked_until - now) as u64));
            }
            // The lockout window elapsed: this attempt starts from a clean
            // counter, so a wrong password counts from one again.
            login_state.failures = 0;
            login_state.locked = false;
            login_state.locked_until = 0;
            login_state.backoff_until = 0;
            self.write_login_state(&login_state)?;
        }
        if login_state.backoff_until > now {
            return Err(rate_limited((login_state.backoff_until - now) as u64));
        }
        if request.password.len() > 4096 || request.username.len() > 256 {
            return Err(invalid_credentials());
        }
        let Some(mut account) = self.read_account()? else {
            return Err(invalid_credentials());
        };
        let normalized_password = nfc(&request.password);
        let password_ok = verify_password(&account.password, &normalized_password);
        let username_ok = request.username.trim().to_ascii_lowercase() == account.username;
        let mut account_changed = false;
        let mut failure = !(password_ok && username_ok);
        if !failure && let Some(totp) = account.totp.clone() {
            if request.totp.is_none() && request.recovery_code.is_none() {
                return Err(totp_required());
            }
            let verified = if let Some(recovery) = &request.recovery_code {
                let hash = recovery_hash(recovery);
                match account
                    .recovery_codes
                    .iter()
                    .position(|stored| ct_eq(stored.as_bytes(), hash.as_bytes()))
                {
                    Some(index) => {
                        account.recovery_codes.remove(index);
                        account_changed = true;
                        true
                    }
                    None => false,
                }
            } else if let Some(code) = &request.totp {
                match verify_totp(&totp.secret, code, totp.last_step, true) {
                    Some(step) => {
                        account.totp = Some(TotpRecord {
                            last_step: step,
                            ..totp
                        });
                        account_changed = true;
                        true
                    }
                    None => false,
                }
            } else {
                false
            };
            if !verified {
                failure = true;
            }
        }
        if account_changed {
            self.write_account(&account)?;
        }
        if failure {
            return Err(self.record_failure(&mut login_state, now)?);
        }
        login_state.failures = 0;
        login_state.locked = false;
        login_state.locked_until = 0;
        login_state.backoff_until = 0;
        self.write_login_state(&login_state)?;
        let mut sessions = self.read_sessions()?;
        sessions.sessions.retain(|session| session.expires_at > now);
        let (record, cookie) = new_session(now);
        let csrf = record.csrf_token.clone();
        let expires = record.expires_at;
        sessions.sessions.push(record);
        self.write_sessions(&sessions)?;
        let response = json!({
            "schema_version": 1,
            "status": "authenticated",
            "username": account.username,
            "csrf_token": csrf,
            "expires_at": rfc3339(expires),
            "totp_enabled": account.totp.is_some(),
        });
        let cookies = vec![
            session_cookie(&cookie, tls, SESSION_TTL_SECS),
            csrf_cookie(&csrf, tls, SESSION_TTL_SECS),
        ];
        Ok((response, cookies))
    }

    /// Record one failed sign-in and return the error the caller should answer
    /// with (invalid credentials, exponential backoff, or lockout).
    fn record_failure(&self, state: &mut LoginState, now: i64) -> Result<AuthError, AuthError> {
        state.failures = state.failures.saturating_add(1);
        state.last_failure_at = now;
        if state.failures >= MAX_LOGIN_FAILURES {
            state.locked = true;
            state.locked_until = now + LOCKOUT_SECS as i64;
            state.backoff_until = 0;
            self.write_login_state(state)?;
            return Ok(locked_error(LOCKOUT_SECS));
        }
        if state.failures >= BACKOFF_START_FAILURES {
            let backoff = backoff_seconds(state.failures);
            state.backoff_until = now + backoff as i64;
            self.write_login_state(state)?;
            return Ok(rate_limited(backoff));
        }
        self.write_login_state(state)?;
        Ok(invalid_credentials())
    }

    // ---- bootstrap -------------------------------------------------------

    fn bootstrap(&self, request: &BootstrapRequest) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        if self.configured() {
            return Err(AuthError::new(
                StatusCode::NOT_FOUND,
                "auth_bootstrap",
                Some("bootstrap_unavailable"),
                "administrator setup is already complete",
            ));
        }
        let Some(bytes) = read_private(&self.inner.dir, BOOTSTRAP_FILE)? else {
            return Err(bootstrap_invalid());
        };
        let file: BootstrapFile =
            serde_json::from_slice(&bytes).map_err(|error| corrupt(&error.to_string()))?;
        let token = request.token.trim();
        if token.len() != 32
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(bootstrap_invalid());
        }
        let hash = bootstrap_token_hash(token);
        if !ct_eq(hash.as_bytes(), file.token_hash.as_bytes()) {
            return Err(bootstrap_invalid());
        }
        let username = check_username(&request.username).map_err(|(kind, message)| {
            AuthError::new(
                StatusCode::BAD_REQUEST,
                "auth_bootstrap",
                Some(kind),
                message,
            )
        })?;
        let password = check_password(&request.password).map_err(|(kind, message)| {
            AuthError::new(
                StatusCode::BAD_REQUEST,
                "auth_bootstrap",
                Some(kind),
                message,
            )
        })?;
        let password_record = hash_password(&password)?;
        let account = Account {
            schema_version: 1,
            username: username.clone(),
            password: password_record,
            totp: None,
            pending_totp: None,
            recovery_codes: Vec::new(),
        };
        self.write_account(&account)?;
        let mut login_state = self.login_state_for_recovery();
        login_state.failures = 0;
        login_state.locked = false;
        login_state.locked_until = 0;
        login_state.backoff_until = 0;
        self.write_login_state(&login_state)?;
        Ok(json!({"schema_version": 1, "status": "created", "username": username}))
    }

    // ---- password / TOTP / sessions -------------------------------------

    fn change_password(
        &self,
        context: &AuthContext,
        request: &PasswordChangeRequest,
        tls: bool,
    ) -> Result<(Value, Vec<String>), AuthError> {
        let _lock = self.lock_store()?;
        let Some(mut account) = self.read_account()? else {
            return Err(not_configured());
        };
        if request.current_password.len() > 4096 || request.new_password.len() > 4096 {
            return Err(AuthError::new(
                StatusCode::UNAUTHORIZED,
                "auth_password",
                Some("invalid_credentials"),
                "current password is incorrect",
            ));
        }
        if !verify_password(&account.password, &nfc(&request.current_password)) {
            return Err(AuthError::new(
                StatusCode::UNAUTHORIZED,
                "auth_password",
                Some("invalid_credentials"),
                "current password is incorrect",
            ));
        }
        let new_password = check_password(&request.new_password).map_err(|(kind, message)| {
            AuthError::new(
                StatusCode::BAD_REQUEST,
                "auth_password",
                Some(kind),
                message,
            )
        })?;
        account.password = hash_password(&new_password)?;
        self.write_account(&account)?;
        let now = self.now();
        let mut sessions = self.read_sessions()?;
        sessions.sessions.retain(|session| session.expires_at > now);
        let mut revoked = 0usize;
        let mut cookies = Vec::new();
        match context {
            AuthContext::Session { id, .. } => {
                let new_cookie = random_token::<32>();
                let new_csrf = random_token::<32>();
                let mut kept = false;
                sessions.sessions.retain_mut(|session| {
                    if session.public_id == *id && !kept {
                        session.id_hash = sha256_hex(new_cookie.as_bytes());
                        session.csrf_token = new_csrf.clone();
                        session.expires_at = now + SESSION_TTL_SECS;
                        kept = true;
                        true
                    } else {
                        revoked += 1;
                        false
                    }
                });
                if kept {
                    cookies = vec![
                        session_cookie(&new_cookie, tls, SESSION_TTL_SECS),
                        csrf_cookie(&new_csrf, tls, SESSION_TTL_SECS),
                    ];
                }
            }
            AuthContext::Bearer => {
                revoked = sessions.sessions.len();
                sessions.sessions.clear();
            }
        }
        self.write_sessions(&sessions)?;
        Ok((
            json!({"schema_version": 1, "status": "updated", "revoked_sessions": revoked}),
            cookies,
        ))
    }

    fn totp_setup(&self) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let Some(mut account) = self.read_account()? else {
            return Err(not_configured());
        };
        if account.totp.is_some() {
            return Err(AuthError::new(
                StatusCode::CONFLICT,
                "auth_totp",
                Some("totp_already_enabled"),
                "TOTP is already enabled",
            ));
        }
        let secret = base32_encode(&random_bytes::<20>());
        let uri = otpauth_uri(&account.username, &secret);
        account.pending_totp = Some(secret.clone());
        self.write_account(&account)?;
        Ok(json!({"schema_version": 1, "secret": secret, "otpauth_uri": uri}))
    }

    fn totp_confirm(&self, request: &TotpConfirmRequest) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let Some(mut account) = self.read_account()? else {
            return Err(not_configured());
        };
        if account.totp.is_some() {
            return Err(AuthError::new(
                StatusCode::CONFLICT,
                "auth_totp",
                Some("totp_already_enabled"),
                "TOTP is already enabled",
            ));
        }
        let Some(secret) = account.pending_totp.clone() else {
            return Err(AuthError::new(
                StatusCode::CONFLICT,
                "auth_totp",
                Some("totp_not_pending"),
                "start TOTP setup before confirming a code",
            ));
        };
        let Some(step) = verify_totp(&secret, &request.code, 0, true) else {
            return Err(AuthError::new(
                StatusCode::BAD_REQUEST,
                "auth_totp",
                Some("invalid_totp_code"),
                "the TOTP code is not valid",
            ));
        };
        let recovery_codes = generate_recovery_codes();
        account.recovery_codes = recovery_codes
            .iter()
            .map(|code| recovery_hash(code))
            .collect();
        account.totp = Some(TotpRecord {
            secret,
            last_step: step,
            enabled_at: captured_at(),
        });
        account.pending_totp = None;
        self.write_account(&account)?;
        Ok(json!({"schema_version": 1, "status": "enabled", "recovery_codes": recovery_codes}))
    }

    fn totp_disable(&self, request: &TotpDisableRequest) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let Some(mut account) = self.read_account()? else {
            return Err(not_configured());
        };
        let Some(totp) = account.totp.clone() else {
            return Err(AuthError::new(
                StatusCode::CONFLICT,
                "auth_totp",
                Some("totp_not_enabled"),
                "TOTP is not enabled",
            ));
        };
        if !verify_password(&account.password, &nfc(&request.password)) {
            return Err(AuthError::new(
                StatusCode::UNAUTHORIZED,
                "auth_totp",
                Some("invalid_credentials"),
                "password is incorrect",
            ));
        }
        // Disabling is a re-authentication: the password above is the primary
        // proof, so the current +/-1 window is accepted without the login
        // replay rule (an operator may disable right after signing in).
        if verify_totp(&totp.secret, &request.code, totp.last_step, false).is_none() {
            return Err(AuthError::new(
                StatusCode::BAD_REQUEST,
                "auth_totp",
                Some("invalid_totp_code"),
                "the TOTP code is not valid",
            ));
        }
        account.totp = None;
        account.pending_totp = None;
        account.recovery_codes.clear();
        self.write_account(&account)?;
        Ok(json!({"schema_version": 1, "status": "disabled"}))
    }

    fn sessions_list(&self, context: &AuthContext) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let mut sessions = self.read_sessions()?;
        let now = self.now();
        let before = sessions.sessions.len();
        sessions.sessions.retain(|session| session.expires_at > now);
        if sessions.sessions.len() != before {
            self.write_sessions(&sessions)?;
        }
        let current = match context {
            AuthContext::Session { id, .. } => Some(id.as_str()),
            AuthContext::Bearer => None,
        };
        let list: Vec<Value> = sessions
            .sessions
            .iter()
            .map(|session| {
                json!({
                    "id": session.public_id,
                    "created_at": rfc3339(session.created_at),
                    "last_seen_at": rfc3339(session.last_seen_at),
                    "expires_at": rfc3339(session.expires_at),
                    "current": current == Some(session.public_id.as_str()),
                })
            })
            .collect();
        Ok(json!({"schema_version": 1, "sessions": list}))
    }

    fn sessions_revoke(
        &self,
        context: &AuthContext,
        request: &SessionsRevokeRequest,
        tls: bool,
    ) -> Result<(Value, Vec<String>), AuthError> {
        let _lock = self.lock_store()?;
        let mut sessions = self.read_sessions()?;
        let now = self.now();
        sessions.sessions.retain(|session| session.expires_at > now);
        let (revoked, clear) = match (request.all, request.id.as_deref()) {
            (true, None) => {
                let count = sessions.sessions.len();
                sessions.sessions.clear();
                (count, true)
            }
            (false, Some(id)) if !id.trim().is_empty() => {
                let Some(position) = sessions
                    .sessions
                    .iter()
                    .position(|session| session.public_id == id)
                else {
                    return Err(AuthError::new(
                        StatusCode::NOT_FOUND,
                        "auth_sessions",
                        Some("session_not_found"),
                        "session not found",
                    ));
                };
                sessions.sessions.remove(position);
                let current = matches!(context, AuthContext::Session { id: current, .. } if current.as_str() == id);
                (1, current)
            }
            _ => {
                return Err(AuthError::new(
                    StatusCode::BAD_REQUEST,
                    "auth_sessions",
                    Some("invalid_request"),
                    "send either an id or {\"all\": true}",
                ));
            }
        };
        self.write_sessions(&sessions)?;
        let cookies = if clear {
            clear_cookies(tls)
        } else {
            Vec::new()
        };
        Ok((
            json!({"schema_version": 1, "status": "revoked", "revoked_sessions": revoked}),
            cookies,
        ))
    }

    // ---- break-glass admin (Bearer only) ---------------------------------

    /// Rotate the bootstrap token. Only valid while no administrator exists.
    pub fn reset_bootstrap(&self, host: Option<&str>) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        if self.configured() {
            return Err(AuthError::new(
                StatusCode::CONFLICT,
                "auth_admin",
                Some("already_configured"),
                "an administrator account already exists; run loimi admin reset-password to recover the account",
            ));
        }
        let token = generate_bootstrap_token();
        let file = BootstrapFile {
            schema_version: 1,
            token_hash: bootstrap_token_hash(&token),
            created_at: captured_at(),
        };
        let bytes =
            serde_json::to_vec_pretty(&file).map_err(|error| corrupt(&error.to_string()))?;
        write_private(&self.inner.dir, BOOTSTRAP_FILE, &bytes)?;
        let url = self.bootstrap_url(&token, host);
        Ok(json!({
            "schema_version": 1,
            "status": "created",
            "bootstrap_url": url,
            "token": token,
        }))
    }

    /// Reset the password, clear TOTP/recovery codes and lockouts, and revoke
    /// every session. This is the single-administrator lockout escape hatch.
    pub fn reset_password(
        &self,
        username: Option<&str>,
        password: &str,
    ) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let Some(mut account) = self.read_account()? else {
            return Err(AuthError::new(
                StatusCode::NOT_FOUND,
                "auth_admin",
                Some("not_configured"),
                "no administrator account exists; run loimi admin reset-bootstrap first",
            ));
        };
        if let Some(expected) = username
            && expected.trim().to_ascii_lowercase() != account.username
        {
            return Err(AuthError::new(
                StatusCode::NOT_FOUND,
                "auth_admin",
                Some("username_mismatch"),
                "the configured administrator has a different username",
            ));
        }
        let normalized = check_password(password).map_err(|(kind, message)| {
            AuthError::new(StatusCode::BAD_REQUEST, "auth_admin", Some(kind), message)
        })?;
        account.password = hash_password(&normalized)?;
        account.totp = None;
        account.pending_totp = None;
        account.recovery_codes.clear();
        self.write_account(&account)?;
        let mut login_state = self.login_state_for_recovery();
        login_state.failures = 0;
        login_state.locked = false;
        login_state.locked_until = 0;
        login_state.backoff_until = 0;
        self.write_login_state(&login_state)?;
        let revoked = self.revoke_all_sessions_locked()?;
        Ok(json!({
            "schema_version": 1,
            "status": "reset",
            "username": account.username,
            "revoked_sessions": revoked,
        }))
    }

    /// Clear the failed-sign-in counter, backoff and lockout without touching
    /// the password, TOTP or sessions. A locked-out administrator recovers
    /// either by waiting out the lockout window, by this unlock, or by a full
    /// password reset; all three are reachable locally and over the
    /// Bearer-authenticated admin API.
    pub fn unlock_account(&self, username: Option<&str>) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let Some(account) = self.read_account()? else {
            return Err(AuthError::new(
                StatusCode::NOT_FOUND,
                "auth_admin",
                Some("not_configured"),
                "no administrator account exists; run loimi admin reset-bootstrap first",
            ));
        };
        if let Some(expected) = username
            && expected.trim().to_ascii_lowercase() != account.username
        {
            return Err(AuthError::new(
                StatusCode::NOT_FOUND,
                "auth_admin",
                Some("username_mismatch"),
                "the configured administrator has a different username",
            ));
        }
        let mut login_state = self.login_state_for_recovery();
        let cleared = login_state.locked || login_state.failures > 0;
        login_state.failures = 0;
        login_state.locked = false;
        login_state.locked_until = 0;
        login_state.backoff_until = 0;
        self.write_login_state(&login_state)?;
        Ok(json!({
            "schema_version": 1,
            "status": "unlocked",
            "username": account.username,
            "cleared": cleared,
        }))
    }

    /// Revoke every session without touching the account.
    pub fn revoke_all_sessions(&self) -> Result<Value, AuthError> {
        let _lock = self.lock_store()?;
        let revoked = self.revoke_all_sessions_locked()?;
        Ok(json!({"schema_version": 1, "status": "revoked", "revoked_sessions": revoked}))
    }
}

struct StoreLock<'a> {
    _guard: std::sync::MutexGuard<'a, ()>,
    _file: fs::File,
}

// ---- public helpers ------------------------------------------------------

/// Whether `path` is reachable without authentication.
pub fn is_public(path: &str) -> bool {
    matches!(
        path,
        "/healthz" | "/api/v1/auth/status" | "/api/v1/auth/bootstrap" | "/api/v1/auth/login"
    )
}

/// Generate a 32-character base64url bootstrap token from 24 random bytes.
pub fn generate_bootstrap_token() -> String {
    random_token::<24>()
}

/// sha256 of a bootstrap token, hex encoded. Only this is stored on disk.
pub fn bootstrap_token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Validate a password: NFC, 15-128 characters, full blocklist comparison.
/// Returns the NFC-normalized password or a named (kind, message) refusal.
pub fn check_password(password: &str) -> Result<String, (&'static str, &'static str)> {
    let normalized = nfc(password);
    let chars = normalized.chars().count();
    if chars < PASSWORD_MIN_CHARS {
        return Err((
            "password_too_short",
            "password must be at least 15 characters",
        ));
    }
    if chars > PASSWORD_MAX_CHARS {
        return Err((
            "password_too_long",
            "password must be at most 128 characters",
        ));
    }
    if PASSWORD_BLOCKLIST
        .iter()
        .any(|blocked| blocked.eq_ignore_ascii_case(&normalized))
    {
        return Err((
            "password_blocklisted",
            "this password appears in a known breached-password list; choose a different password",
        ));
    }
    Ok(normalized)
}

/// Validate a username: letters, digits, `.`, `-`, `_`, case-insensitive.
/// Returns the lowercased canonical form.
pub fn check_username(username: &str) -> Result<String, (&'static str, &'static str)> {
    let trimmed = username.trim();
    if trimmed.is_empty() || trimmed.chars().count() > USERNAME_MAX_CHARS {
        return Err(("username_invalid", "username must be 1-64 characters"));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err((
            "username_invalid",
            "username may contain only letters, digits, '.', '-' and '_'",
        ));
    }
    if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err((
            "username_invalid",
            "username must contain at least one letter or digit",
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Seconds of exponential backoff for the given consecutive failure count.
pub fn backoff_seconds(failures: u32) -> u64 {
    if failures < BACKOFF_START_FAILURES {
        return 0;
    }
    let exponent = (failures - BACKOFF_START_FAILURES).min(16);
    BACKOFF_BASE_SECS
        .saturating_mul(1u64 << exponent)
        .min(BACKOFF_MAX_SECS)
}

/// TOTP time step (30-second window).
pub fn totp_step(unix_secs: u64) -> u64 {
    unix_secs / TOTP_STEP_SECS
}

/// Compute the 6-digit TOTP code for a base32 secret at a time step.
pub fn totp_code(secret: &str, step: u64) -> Option<String> {
    let key = base32_decode(secret)?;
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let bytes = tag.as_ref();
    let offset = (bytes[bytes.len() - 1] & 0x0f) as usize;
    let binary = ((u32::from(bytes[offset]) & 0x7f) << 24)
        | (u32::from(bytes[offset + 1]) << 16)
        | (u32::from(bytes[offset + 2]) << 8)
        | u32::from(bytes[offset + 3]);
    Some(format!(
        "{:0width$}",
        binary % 10u32.pow(TOTP_DIGITS),
        width = TOTP_DIGITS as usize
    ))
}

/// Verify a TOTP code against the current step (+/- 1). When `enforce_replay`
/// is set, only a step strictly after `last_step` is accepted.
pub fn verify_totp(secret: &str, code: &str, last_step: u64, enforce_replay: bool) -> Option<u64> {
    let code = code.trim();
    if code.len() != TOTP_DIGITS as usize || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let now = now_secs().max(0) as u64;
    let current = totp_step(now);
    for delta in [-1i64, 0, 1] {
        let Some(step) = current.checked_add_signed(delta) else {
            continue;
        };
        let Some(expected) = totp_code(secret, step) else {
            continue;
        };
        if ct_eq(expected.as_bytes(), code.as_bytes()) {
            if enforce_replay && step <= last_step {
                return None;
            }
            return Some(step);
        }
    }
    None
}

/// RFC 4648 base32 (uppercase, no padding). Hand-written because no base32
/// crate is available offline.
pub fn base32_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut output = String::with_capacity(data.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            output.push(ALPHABET[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        output.push(ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    output
}

pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for ch in text.chars() {
        if matches!(ch, '-' | ' ' | '\t' | '\n' | '\r') {
            continue;
        }
        let value = match ch.to_ascii_uppercase() {
            'A'..='Z' => ch.to_ascii_uppercase() as u32 - u32::from(b'A'),
            '2'..='7' => ch.to_ascii_uppercase() as u32 - u32::from(b'2') + 26,
            '=' => continue,
            _ => return None,
        };
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(output)
}

// ---- records -------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BootstrapFile {
    schema_version: u32,
    token_hash: String,
    created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    schema_version: u32,
    username: String,
    password: PasswordRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totp: Option<TotpRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_totp: Option<String>,
    #[serde(default)]
    recovery_codes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordRecord {
    version: u32,
    algorithm: String,
    iterations: u32,
    salt: String,
    hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TotpRecord {
    secret: String,
    last_step: u64,
    enabled_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionsFile {
    schema_version: u32,
    sessions: Vec<SessionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRecord {
    id_hash: String,
    public_id: String,
    csrf_token: String,
    created_at: i64,
    last_seen_at: i64,
    expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LoginState {
    schema_version: u32,
    failures: u32,
    locked: bool,
    backoff_until: i64,
    last_failure_at: i64,
    /// End of the lockout window. A locked record with no window (a state
    /// file written before lockouts expired) is treated as already expired
    /// rather than locking the sole administrator out forever.
    #[serde(default)]
    locked_until: i64,
}

impl Default for LoginState {
    fn default() -> Self {
        Self {
            schema_version: 1,
            failures: 0,
            locked: false,
            backoff_until: 0,
            last_failure_at: 0,
            locked_until: 0,
        }
    }
}

// ---- auth context and errors --------------------------------------------

/// How the current request proved its identity.
#[derive(Debug, Clone)]
pub enum AuthContext {
    /// The management Bearer token (CLI, break-glass admin API).
    Bearer,
    /// A server-side session cookie. `id` is the public session id.
    Session {
        id: String,
        csrf_token: String,
        expires_at: i64,
    },
}

impl AuthContext {
    pub fn is_bearer(&self) -> bool {
        matches!(self, Self::Bearer)
    }
}

#[derive(Debug)]
pub struct AuthError {
    status: StatusCode,
    stage: &'static str,
    kind: Option<&'static str>,
    message: String,
    details: Option<Value>,
    retry_after: Option<u64>,
}

impl AuthError {
    fn new(
        status: StatusCode,
        stage: &'static str,
        kind: Option<&'static str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            stage,
            kind,
            message: message.into(),
            details: None,
            retry_after: None,
        }
    }

    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    pub fn status_code(&self) -> u16 {
        self.status.as_u16()
    }

    pub fn kind(&self) -> Option<&'static str> {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Convert into the crate error type used by the CLI.
    pub fn into_error(self) -> Error {
        let mut error = Error::new(self.stage, self.message);
        if let Some(kind) = self.kind {
            error = error.with_kind(kind);
        }
        error
    }

    fn envelope(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("schema_version".into(), json!(1));
        map.insert("status".into(), json!("failed"));
        map.insert("stage".into(), json!(self.stage));
        if let Some(kind) = self.kind {
            map.insert("kind".into(), json!(kind));
        }
        if let Some(details) = &self.details {
            map.insert("details".into(), details.clone());
        }
        if let Some(retry_after) = self.retry_after {
            map.insert("retry_after_seconds".into(), json!(retry_after));
        }
        map.insert("captured_at".into(), json!(captured_at()));
        map.insert("source_revision".into(), json!(SOURCE_REVISION));
        map.insert("error".into(), json!(self.message));
        Value::Object(map)
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.envelope())).into_response();
        security_headers(response.headers_mut());
        if let Some(seconds) = self.retry_after {
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_str(&seconds.to_string()).expect("retry-after is numeric"),
            );
        }
        if self.status == StatusCode::UNAUTHORIZED && self.stage == "authentication" {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

// ---- request bodies ------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    username: String,
    password: String,
    #[serde(default)]
    totp: Option<String>,
    #[serde(default)]
    recovery_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BootstrapRequest {
    token: String,
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChangeRequest {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TotpConfirmRequest {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TotpDisableRequest {
    password: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionsRevokeRequest {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminResetPasswordRequest {
    password: String,
    #[serde(default)]
    username: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminUnlockRequest {
    #[serde(default)]
    username: Option<String>,
}

// ---- middleware ----------------------------------------------------------

/// Authentication, CSRF and Origin enforcement for every protected API route.
///
/// * Public paths (`is_public`) pass through; login/bootstrap still reject a
///   foreign `Origin` when one is sent.
/// * Bearer requests are authenticated against the configured management token
///   and never need CSRF; remote plaintext is refused.
/// * Cookie requests need a live session, and unsafe methods additionally need
///   `X-loimi-CSRF` matching the session token plus a same-origin `Origin`.
/// * `/api/v1/admin/*` is Bearer-only.
pub async fn authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let method = request.method().clone();
    let tls = state.tls;
    let auth = &state.auth;
    if !tls && !auth.settings().listen.ip().is_loopback() {
        return AuthError::new(
            StatusCode::FORBIDDEN,
            "authentication",
            Some("tls_required"),
            "remote management requires TLS",
        )
        .into_response();
    }
    if is_public(&path) {
        if matches!(
            method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) && let Some(origin) = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            && !origin_matches(auth.settings(), tls, &headers, origin)
        {
            return origin_invalid();
        }
        return next.run(request).await;
    }
    if let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    {
        if !auth.verify_bearer(token) {
            return unauthorized();
        }
        let mut request = request;
        request.extensions_mut().insert(AuthContext::Bearer);
        return next.run(request).await;
    }
    let Some(cookie) = cookie_value(&headers, SESSION_COOKIE) else {
        return unauthorized();
    };
    let session = match auth.authenticate_session(&cookie) {
        Ok(Some(session)) => session,
        Ok(None) => return unauthorized(),
        Err(error) => return error.into_response(),
    };
    if path.starts_with("/api/v1/admin/") {
        return AuthError::new(
            StatusCode::FORBIDDEN,
            "auth_admin",
            Some("bearer_required"),
            "this endpoint requires the management Bearer token",
        )
        .into_response();
    }
    let unsafe_method = !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS);
    if unsafe_method {
        let header = headers
            .get(CSRF_HEADER)
            .and_then(|value| value.to_str().ok());
        let csrf_cookie = cookie_value(&headers, CSRF_COOKIE);
        let header_ok =
            header.is_some_and(|value| ct_eq(value.as_bytes(), session.csrf_token.as_bytes()));
        let cookie_ok =
            csrf_cookie.is_some_and(|value| ct_eq(value.as_bytes(), session.csrf_token.as_bytes()));
        if !(header_ok && cookie_ok) {
            return AuthError::new(
                StatusCode::FORBIDDEN,
                "auth_csrf",
                Some("csrf_failed"),
                "missing or invalid CSRF token",
            )
            .into_response();
        }
        let origin = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok());
        match origin {
            Some(origin) if origin_matches(auth.settings(), tls, &headers, origin) => {}
            _ => return origin_invalid(),
        }
    }
    let context = AuthContext::Session {
        id: session.public_id.clone(),
        csrf_token: session.csrf_token.clone(),
        expires_at: session.expires_at,
    };
    let mut request = request;
    request.extensions_mut().insert(context);
    next.run(request).await
}

// ---- routes --------------------------------------------------------------

/// `/api/v1/auth/*` and `/api/v1/admin/*`. Merge before the `authorize` layer.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/bootstrap", post(bootstrap_account))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/session", get(session_info))
        .route("/api/v1/auth/password", post(change_password))
        .route("/api/v1/auth/totp/setup", post(totp_setup))
        .route("/api/v1/auth/totp/confirm", post(totp_confirm))
        .route("/api/v1/auth/totp/disable", post(totp_disable))
        .route("/api/v1/auth/sessions", get(sessions_list))
        .route("/api/v1/auth/sessions/revoke", post(sessions_revoke))
        .route("/api/v1/admin/reset-bootstrap", post(admin_reset_bootstrap))
        .route("/api/v1/admin/reset-password", post(admin_reset_password))
        .route("/api/v1/admin/unlock", post(admin_unlock))
        .route("/api/v1/admin/revoke-sessions", post(admin_revoke_sessions))
}

#[derive(Serialize)]
struct StatusResponse {
    schema_version: u32,
    configured: bool,
    setup_required: bool,
    bootstrap_available: bool,
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    tls: bool,
    listen: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_url: Option<String>,
}

async fn auth_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let auth = &state.auth;
    let configured = auth.configured();
    let bootstrap_available = !configured && auth.bootstrap_exists();
    let mut authenticated = false;
    if let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    {
        authenticated = auth.verify_bearer(token);
    }
    if !authenticated
        && let Some(cookie) = cookie_value(&headers, SESSION_COOKIE)
        && matches!(auth.authenticate_session(&cookie), Ok(Some(_)))
    {
        authenticated = true;
    }
    let username = if authenticated { auth.username() } else { None };
    let body = StatusResponse {
        schema_version: 1,
        configured,
        setup_required: !configured,
        bootstrap_available,
        authenticated,
        username,
        tls: state.tls,
        listen: auth.settings().listen.to_string(),
        public_url: auth.settings().public_url.clone(),
    };
    ok_json(serde_json::to_value(body).unwrap_or(Value::Null), &[])
}

async fn bootstrap_account(
    State(state): State<AppState>,
    body: Result<Json<BootstrapRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    match blocking(move || auth.bootstrap(&request)).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn login(
    State(state): State<AppState>,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    let tls = state.tls;
    match blocking(move || auth.login(&request, tls)).await {
        Ok((value, cookies)) => ok_json(value, &cookies),
        Err(error) => error.into_response(),
    }
}

async fn logout(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
) -> Response {
    let auth = state.auth.clone();
    let tls = state.tls;
    let result = blocking(move || {
        if let AuthContext::Session { id, .. } = &context {
            let _lock = auth.lock_store()?;
            auth.revoke_session_locked(id)?;
        }
        Ok(())
    })
    .await;
    match result {
        Ok(()) => ok_json(
            json!({"schema_version": 1, "status": "signed_out"}),
            &clear_cookies(tls),
        ),
        Err(error) => error.into_response(),
    }
}

async fn session_info(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
) -> Response {
    let auth = state.auth.clone();
    let result = blocking(move || {
        let Some(account) = auth.read_account()? else {
            return Err(not_configured());
        };
        let now = auth.now();
        let sessions = auth.read_sessions()?;
        let sessions_count = sessions
            .sessions
            .iter()
            .filter(|session| session.expires_at > now)
            .count();
        let (csrf_token, expires_at) = match &context {
            AuthContext::Session {
                csrf_token,
                expires_at,
                ..
            } => (Some(csrf_token.clone()), Some(rfc3339(*expires_at))),
            AuthContext::Bearer => (None, None),
        };
        Ok(json!({
            "schema_version": 1,
            "username": account.username,
            "csrf_token": csrf_token,
            "expires_at": expires_at,
            "totp_enabled": account.totp.is_some(),
            "sessions_count": sessions_count,
        }))
    })
    .await;
    match result {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn change_password(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    body: Result<Json<PasswordChangeRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    let tls = state.tls;
    match blocking(move || auth.change_password(&context, &request, tls)).await {
        Ok((value, cookies)) => ok_json(value, &cookies),
        Err(error) => error.into_response(),
    }
}

async fn totp_setup(
    State(state): State<AppState>,
    Extension(_context): Extension<AuthContext>,
) -> Response {
    let auth = state.auth.clone();
    match blocking(move || auth.totp_setup()).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn totp_confirm(
    State(state): State<AppState>,
    Extension(_context): Extension<AuthContext>,
    body: Result<Json<TotpConfirmRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    match blocking(move || auth.totp_confirm(&request)).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn totp_disable(
    State(state): State<AppState>,
    Extension(_context): Extension<AuthContext>,
    body: Result<Json<TotpDisableRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    match blocking(move || auth.totp_disable(&request)).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn sessions_list(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
) -> Response {
    let auth = state.auth.clone();
    match blocking(move || auth.sessions_list(&context)).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn sessions_revoke(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    body: Result<Json<SessionsRevokeRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    let tls = state.tls;
    match blocking(move || auth.sessions_revoke(&context, &request, tls)).await {
        Ok((value, cookies)) => ok_json(value, &cookies),
        Err(error) => error.into_response(),
    }
}

async fn admin_reset_bootstrap(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    headers: HeaderMap,
) -> Response {
    if !context.is_bearer() {
        return bearer_required();
    }
    let auth = state.auth.clone();
    let host = host_header(&headers);
    match blocking(move || auth.reset_bootstrap(host.as_deref())).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn admin_reset_password(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    body: Result<Json<AdminResetPasswordRequest>, JsonRejection>,
) -> Response {
    if !context.is_bearer() {
        return bearer_required();
    }
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    match blocking(move || auth.reset_password(request.username.as_deref(), &request.password))
        .await
    {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn admin_revoke_sessions(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    body: axum::body::Bytes,
) -> Response {
    if !context.is_bearer() {
        return bearer_required();
    }
    if let Err(error) = empty_body(&body) {
        return error.into_response();
    }
    let auth = state.auth.clone();
    match blocking(move || auth.revoke_all_sessions()).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

async fn admin_unlock(
    State(state): State<AppState>,
    Extension(context): Extension<AuthContext>,
    body: Result<Json<AdminUnlockRequest>, JsonRejection>,
) -> Response {
    if !context.is_bearer() {
        return bearer_required();
    }
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection(rejection),
    };
    let auth = state.auth.clone();
    match blocking(move || auth.unlock_account(request.username.as_deref())).await {
        Ok(value) => ok_json(value, &[]),
        Err(error) => error.into_response(),
    }
}

// ---- helpers -------------------------------------------------------------

fn unauthorized() -> Response {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "authentication",
        Some("unauthorized"),
        "valid Bearer token required",
    )
    .into_response()
}

fn bearer_required() -> Response {
    AuthError::new(
        StatusCode::FORBIDDEN,
        "auth_admin",
        Some("bearer_required"),
        "this endpoint requires the management Bearer token",
    )
    .into_response()
}

fn origin_invalid() -> Response {
    AuthError::new(
        StatusCode::FORBIDDEN,
        "auth_csrf",
        Some("origin_invalid"),
        "request origin is not allowed",
    )
    .into_response()
}

fn invalid_credentials() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "auth_login",
        Some("invalid_credentials"),
        "invalid username or password",
    )
}

fn totp_required() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "auth_login",
        Some("totp_required"),
        "a TOTP code or recovery code is required",
    )
    .with_details(json!({"totp_enabled": true}))
}

fn rate_limited(seconds: u64) -> AuthError {
    AuthError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "auth_login",
        Some("rate_limited"),
        format!("too many failed sign-in attempts; retry after {seconds} seconds"),
    )
    .with_details(json!({"retry_after_seconds": seconds}))
    .with_retry_after(seconds)
}

fn locked_error(retry_after: u64) -> AuthError {
    AuthError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "auth_login",
        Some("locked"),
        "account locked for 15 minutes after 20 failed sign-in attempts; run 'loimi admin reset-password' on the server (or 'loimi admin reset-password --remote --server <url>' with the management token) to reset the password and unlock immediately",
    )
    .with_details(json!({
        "operator_action": "reset-password",
        "local_command": "loimi admin reset-password",
        "remote_command": "loimi admin reset-password --remote --server <url>",
        "retry_after_seconds": retry_after,
    }))
    .with_retry_after(retry_after)
}

fn bootstrap_invalid() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "auth_bootstrap",
        Some("bootstrap_invalid"),
        "the bootstrap link is invalid or has already been used",
    )
}

fn not_configured() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "authentication",
        Some("not_configured"),
        "no administrator account exists; complete setup first",
    )
}

fn storage(error: io::Error) -> AuthError {
    AuthError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "auth_storage",
        None,
        format!("management state storage: {error}"),
    )
}

fn corrupt(message: &str) -> AuthError {
    AuthError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "auth_storage",
        None,
        format!("management state is unreadable: {message}"),
    )
}

fn json_rejection(rejection: JsonRejection) -> Response {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AuthError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_json",
            Some("payload_too_large"),
            "request body too large",
        )
        .into_response()
    } else {
        AuthError::new(
            StatusCode::BAD_REQUEST,
            "request_json",
            Some("invalid_request"),
            rejection.body_text(),
        )
        .into_response()
    }
}

fn empty_body(body: &[u8]) -> Result<(), AuthError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) if map.is_empty() => Ok(()),
        _ => Err(AuthError::new(
            StatusCode::BAD_REQUEST,
            "request_json",
            Some("invalid_request"),
            "this endpoint accepts no fields; send an empty object",
        )),
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, AuthError> + Send + 'static,
) -> Result<T, AuthError> {
    tokio::task::spawn_blocking(task).await.map_err(|_| {
        AuthError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "auth_storage",
            None,
            "authentication task failed",
        )
    })?
}

fn ok_json(value: Value, cookies: &[String]) -> Response {
    let mut response = (StatusCode::OK, Json(value)).into_response();
    security_headers(response.headers_mut());
    for cookie in cookies {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

fn security_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

fn session_cookie(value: &str, tls: bool, max_age: i64) -> String {
    let mut cookie =
        format!("{SESSION_COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}");
    if tls {
        cookie.push_str("; Secure");
    }
    cookie
}

fn csrf_cookie(value: &str, tls: bool, max_age: i64) -> String {
    let mut cookie = format!("{CSRF_COOKIE}={value}; SameSite=Strict; Path=/; Max-Age={max_age}");
    if tls {
        cookie.push_str("; Secure");
    }
    cookie
}

fn clear_cookies(tls: bool) -> Vec<String> {
    vec![session_cookie("", tls, 0), csrf_cookie("", tls, 0)]
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            let pair = pair.trim();
            if let Some((key, value)) = pair.split_once('=')
                && key.trim() == name
            {
                return Some(value.trim().to_owned());
            }
        }
    }
    None
}

fn host_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn origin_matches(settings: &AuthSettings, tls: bool, headers: &HeaderMap, origin: &str) -> bool {
    let Ok(origin_url) = url::Url::parse(origin) else {
        return false;
    };
    if let Some(public) = &settings.public_url
        && let Ok(public_url) = url::Url::parse(public)
        && origin_url.scheme() == public_url.scheme()
        && origin_url.host_str() == public_url.host_str()
        && origin_url.port_or_known_default() == public_url.port_or_known_default()
    {
        return true;
    }
    let Some(host) = host_header(headers) else {
        return false;
    };
    let scheme = if tls { "https" } else { "http" };
    let Ok(host_url) = url::Url::parse(&format!("{scheme}://{host}")) else {
        return false;
    };
    origin_url.scheme() == scheme
        && origin_url.host_str() == host_url.host_str()
        && origin_url.port_or_known_default() == host_url.port_or_known_default()
}

fn default_authority(listen: SocketAddr) -> String {
    if listen.ip().is_unspecified() {
        match listen {
            SocketAddr::V4(v4) => format!("127.0.0.1:{}", v4.port()),
            SocketAddr::V6(v6) => format!("[::1]:{}", v6.port()),
        }
    } else {
        listen.to_string()
    }
}

fn otpauth_uri(username: &str, secret: &str) -> String {
    let label = format!("loimi:{}", percent_encode(username));
    format!(
        "otpauth://totp/{label}?secret={secret}&issuer=loimi&algorithm=SHA1&digits={TOTP_DIGITS}&period={TOTP_STEP_SECS}"
    )
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

// ---- crypto and storage helpers ------------------------------------------

fn nfc(text: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(text)
        .into_owned()
}

fn hash_password(normalized: &str) -> Result<PasswordRecord, AuthError> {
    let salt = random_bytes::<16>();
    let mut hash = [0u8; 32];
    let iterations = std::num::NonZeroU32::new(PBKDF2_ITERATIONS).expect("iterations are nonzero");
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        normalized.as_bytes(),
        &mut hash,
    );
    Ok(PasswordRecord {
        version: 1,
        algorithm: "pbkdf2-hmac-sha256".into(),
        iterations: PBKDF2_ITERATIONS,
        salt: STANDARD_NO_PAD.encode(salt),
        hash: STANDARD_NO_PAD.encode(hash),
    })
}

fn verify_password(record: &PasswordRecord, normalized: &str) -> bool {
    if record.version != 1 || record.algorithm != "pbkdf2-hmac-sha256" {
        return false;
    }
    let Ok(salt) = STANDARD_NO_PAD.decode(&record.salt) else {
        return false;
    };
    let Ok(expected) = STANDARD_NO_PAD.decode(&record.hash) else {
        return false;
    };
    let Some(iterations) = std::num::NonZeroU32::new(record.iterations) else {
        return false;
    };
    ring::pbkdf2::verify(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        normalized.as_bytes(),
        &expected,
    )
    .is_ok()
}

fn generate_recovery_codes() -> Vec<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    while codes.len() < RECOVERY_CODE_COUNT {
        let bytes = random_bytes::<12>();
        let raw: String = bytes
            .iter()
            .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
            .collect();
        let code = format!("{}-{}-{}", &raw[0..4], &raw[4..8], &raw[8..12]);
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes
}

fn recovery_hash(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    sha256_hex(normalized.as_bytes())
}

fn new_session(now: i64) -> (SessionRecord, String) {
    let cookie = random_token::<32>();
    let csrf = random_token::<32>();
    let public_id = hex(&random_bytes::<8>());
    let record = SessionRecord {
        id_hash: sha256_hex(cookie.as_bytes()),
        public_id,
        csrf_token: csrf,
        created_at: now,
        last_seen_at: now,
        expires_at: now + SESSION_TTL_SECS,
    };
    (record, cookie)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; N];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("system randomness is available");
    bytes
}

fn random_token<const N: usize>() -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    URL_SAFE_NO_PAD.encode(random_bytes::<N>())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn ct_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn rfc3339(secs: i64) -> String {
    OffsetDateTime::from_unix_timestamp(secs)
        .map(|time| time.format(&Rfc3339).unwrap_or_default())
        .unwrap_or_default()
}

fn read_private(dir: &Path, name: &str) -> Result<Option<Vec<u8>>, AuthError> {
    let path = dir.join(name);
    match fs::File::open(&path) {
        Ok(mut file) => {
            let metadata = file.metadata().map_err(storage)?;
            if !metadata.is_file() || metadata.mode() & 0o077 != 0 {
                return Err(corrupt("private state file has unsafe permissions"));
            }
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(storage)?;
            Ok(Some(bytes))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(storage(error)),
    }
}

fn write_private(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), AuthError> {
    let temp = dir.join(format!(".{name}.tmp"));
    let mut file = crate::state::staging_file(&temp).map_err(storage)?;
    file.write_all(bytes).map_err(storage)?;
    file.sync_all().map_err(storage)?;
    drop(file);
    fs::rename(&temp, dir.join(name)).map_err(storage)?;
    fs::File::open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> AuthSettings {
        AuthSettings {
            listen: "127.0.0.1:8787".parse().unwrap(),
            token: "0123456789abcdef0123456789abcdef".into(),
            public_url: None,
            tls: false,
        }
    }

    #[test]
    fn password_rules_are_nfc_length_and_blocklist_checked() {
        let long_enough = "correct horse battery staple";
        assert!(check_password(long_enough).is_ok());
        assert_eq!(check_password("short").unwrap_err().0, "password_too_short");
        assert_eq!(
            check_password(&"a".repeat(129)).unwrap_err().0,
            "password_too_long"
        );
        assert_eq!(
            check_password("passwordpassword").unwrap_err().0,
            "password_blocklisted"
        );
        // NFC: composed and decomposed forms are the same password.
        let composed = "\u{e9}".repeat(15);
        let decomposed = "e\u{301}".repeat(15);
        assert_eq!(decomposed.chars().count(), 30);
        let normalized = check_password(&decomposed).unwrap();
        assert_eq!(normalized, composed);
        assert_eq!(nfc(&composed), composed);
        assert_eq!(normalized.chars().count(), 15);
        assert_eq!(check_username("Admin.User_1").unwrap(), "admin.user_1");
        assert_eq!(
            check_username("bad name").unwrap_err().0,
            "username_invalid"
        );
        assert_eq!(check_username("...").unwrap_err().0, "username_invalid");
    }

    #[test]
    fn backoff_is_exponential_and_capped() {
        assert_eq!(backoff_seconds(0), 0);
        assert_eq!(backoff_seconds(4), 0);
        assert_eq!(backoff_seconds(5), 30);
        assert_eq!(backoff_seconds(6), 60);
        assert_eq!(backoff_seconds(7), 120);
        assert_eq!(backoff_seconds(12), 3600);
        assert_eq!(backoff_seconds(19), 3600);
    }

    #[test]
    fn totp_matches_rfc_6238_and_base32_round_trips() {
        let secret = base32_encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode(&secret).unwrap(), b"12345678901234567890");
        assert_eq!(totp_code(&secret, 1).unwrap(), "287082");
    }

    #[test]
    fn bootstrap_token_is_32_url_safe_chars_and_only_its_hash_is_stored() {
        let token = generate_bootstrap_token();
        assert_eq!(token.len(), 32);
        assert!(
            token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let hash = bootstrap_token_hash(&token);
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains(&token));
    }

    #[test]
    fn store_bootstraps_once_logs_in_and_revokes() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let store = AuthStore::open(&state, settings()).unwrap();
        let message = store.startup_message().unwrap();
        assert!(message.contains("/bootstrap?t="));
        let token = message
            .split("/bootstrap?t=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        // Wrong token and bad password do not create an account.
        let error = store
            .bootstrap(&BootstrapRequest {
                token: "x".repeat(32),
                username: "admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap_err();
        assert_eq!(error.kind(), Some("bootstrap_invalid"));
        let error = store
            .bootstrap(&BootstrapRequest {
                token: token.clone(),
                username: "admin".into(),
                password: "short".into(),
            })
            .unwrap_err();
        assert_eq!(error.kind(), Some("password_too_short"));
        assert!(!store.configured());
        // The same token still works after a rejected attempt.
        let created = store
            .bootstrap(&BootstrapRequest {
                token: token.clone(),
                username: "Admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap();
        assert_eq!(created["username"], "admin");
        assert!(store.configured());
        let error = store
            .bootstrap(&BootstrapRequest {
                token,
                username: "other".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap_err();
        assert_eq!(error.status_code(), 404);
        // Login sets a session and CSRF token.
        let (value, cookies) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(value["status"], "authenticated");
        assert_eq!(cookies.len(), 2);
        assert!(cookies[0].contains("HttpOnly") && cookies[0].contains("SameSite=Strict"));
        assert!(!cookies[1].contains("HttpOnly"));
        assert_eq!(store.session_count().unwrap(), 1);
        // The stored files are private and never contain the password or token.
        for name in [
            ACCOUNT_FILE,
            SESSIONS_FILE,
            BOOTSTRAP_FILE,
            LOGIN_STATE_FILE,
        ] {
            let path = state.join(name);
            let mode = fs::metadata(&path).unwrap().mode() & 0o777;
            assert_eq!(mode, 0o600, "{name}");
            let text = fs::read_to_string(&path).unwrap();
            assert!(!text.contains("correct horse battery staple"), "{name}");
        }
        assert_eq!(fs::metadata(&state).unwrap().mode() & 0o777, 0o700);
        let revoked = store.revoke_all_sessions().unwrap();
        assert_eq!(revoked["revoked_sessions"], 1);
        assert_eq!(store.session_count().unwrap(), 0);
    }

    #[test]
    fn lockout_and_reset_password_clear_everything() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let clock = Clock::fixed(1_700_000_000);
        let store = AuthStore::open_inner_at(&state, settings(), true, clock.clone()).unwrap();
        let message = store.startup_message().unwrap();
        let token = message
            .split("/bootstrap?t=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        store
            .bootstrap(&BootstrapRequest {
                token,
                username: "admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap();
        for attempt in 1..=19 {
            // Simulate the backoff window elapsing instead of sleeping.
            let mut login_state = store.read_login_state().unwrap();
            login_state.backoff_until = 0;
            store.write_login_state(&login_state).unwrap();
            let error = store
                .login(
                    &LoginRequest {
                        username: "admin".into(),
                        password: "wrong password for sure".into(),
                        totp: None,
                        recovery_code: None,
                    },
                    false,
                )
                .unwrap_err();
            if attempt < 5 {
                assert_eq!(
                    error.kind(),
                    Some("invalid_credentials"),
                    "attempt {attempt}"
                );
            } else {
                assert_eq!(error.kind(), Some("rate_limited"), "attempt {attempt}");
            }
        }
        let mut login_state = store.read_login_state().unwrap();
        login_state.backoff_until = 0;
        store.write_login_state(&login_state).unwrap();
        let error = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "wrong password for sure".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(error.kind(), Some("locked"));
        assert!(error.message().contains("reset-password"));
        // The lockout is a 15-minute window, reported in the body and header.
        let state_after_lock = store.read_login_state().unwrap();
        assert!(state_after_lock.locked);
        assert_eq!(
            state_after_lock.locked_until,
            1_700_000_000 + LOCKOUT_SECS as i64
        );
        assert_eq!(error.status_code(), 429);
        // While the window runs even the correct password is refused with the
        // remaining time, never as a plain credential error.
        let locked = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(locked.kind(), Some("locked"));
        assert_eq!(locked.status_code(), 429);
        assert!(locked.message().contains("15 minutes"));
        // One second before the window ends the lock still holds.
        clock.advance(LOCKOUT_SECS as i64 - 1);
        let almost = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(almost.kind(), Some("locked"));
        // After the window the account unlocks itself: a wrong password starts
        // a fresh count and the correct password signs in.
        clock.advance(1);
        let wrong = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "wrong password for sure".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(wrong.kind(), Some("invalid_credentials"));
        let unlocked_state = store.read_login_state().unwrap();
        assert!(!unlocked_state.locked);
        assert_eq!(unlocked_state.locked_until, 0);
        assert_eq!(unlocked_state.failures, 1);
        let (signed_in, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(signed_in["status"], "authenticated");
        assert_eq!(store.read_login_state().unwrap().failures, 0);
        // A fresh lockout can be cleared immediately by break-glass reset.
        for _ in 0..MAX_LOGIN_FAILURES {
            let mut state = store.read_login_state().unwrap();
            state.backoff_until = 0;
            store.write_login_state(&state).unwrap();
            let _ = store.login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "wrong password for sure".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            );
        }
        assert!(store.read_login_state().unwrap().locked);
        let reset = store
            .reset_password(None, "another correct horse battery")
            .unwrap();
        assert_eq!(reset["status"], "reset");
        let state = store.read_login_state().unwrap();
        assert!(!state.locked);
        assert_eq!(state.locked_until, 0);
        assert_eq!(state.failures, 0);
        let (value, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "another correct horse battery".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(value["status"], "authenticated");
    }

    #[test]
    fn legacy_locked_and_corrupt_login_state_recover() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let clock = Clock::fixed(1_700_030_000);
        let store = AuthStore::open_inner_at(&state, settings(), true, clock.clone()).unwrap();
        let token = store
            .startup_message()
            .unwrap()
            .split("/bootstrap?t=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        store
            .bootstrap(&BootstrapRequest {
                token,
                username: "admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap();
        // A state file written by the older permanent-lockout code (locked
        // without a window, and without `locked_until`) must not lock the only
        // administrator out: the missing window reads as already expired.
        let legacy = json!({
            "schema_version": 1,
            "failures": 20,
            "locked": true,
            "backoff_until": 0,
            "last_failure_at": 1_700_020_000i64,
        });
        // The legacy record may even carry fields this build no longer knows.
        let mut legacy_extra = legacy.clone();
        legacy_extra["legacy_field"] = json!(true);
        write_private(
            &state,
            LOGIN_STATE_FILE,
            &serde_json::to_vec(&legacy_extra).unwrap(),
        )
        .unwrap();
        let (signed_in, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(signed_in["status"], "authenticated");
        assert_eq!(store.read_login_state().unwrap().failures, 0);
        // A login state that cannot be parsed fails closed (the counter is not
        // silently reset), but both break-glass paths replace the record.
        write_private(&state, LOGIN_STATE_FILE, b"{not json").unwrap();
        let error = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(error.status_code(), 500);
        assert!(error.message().contains("unreadable"));
        let unlocked = store.unlock_account(Some("admin")).unwrap();
        assert_eq!(unlocked["status"], "unlocked");
        let (signed_in, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(signed_in["status"], "authenticated");
        // A corrupt state file does not stop break-glass reset-password either.
        write_private(&state, LOGIN_STATE_FILE, b"{not json").unwrap();
        let reset = store
            .reset_password(None, "another correct horse battery")
            .unwrap();
        assert_eq!(reset["status"], "reset");
        assert_eq!(store.read_login_state().unwrap().failures, 0);
    }

    #[test]
    fn unlock_clears_lockout_without_changing_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let clock = Clock::fixed(1_700_040_000);
        let store = AuthStore::open_inner_at(&state, settings(), true, clock.clone()).unwrap();
        let token = store
            .startup_message()
            .unwrap()
            .split("/bootstrap?t=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        store
            .bootstrap(&BootstrapRequest {
                token,
                username: "admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap();
        for _ in 0..MAX_LOGIN_FAILURES {
            let mut login_state = store.read_login_state().unwrap();
            login_state.backoff_until = 0;
            store.write_login_state(&login_state).unwrap();
            let _ = store.login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "wrong password for sure".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            );
        }
        assert!(store.read_login_state().unwrap().locked);
        assert_eq!(
            store.unlock_account(Some("other")).unwrap_err().kind(),
            Some("username_mismatch")
        );
        assert!(store.read_login_state().unwrap().locked);
        let unlocked = store.unlock_account(None).unwrap();
        assert_eq!(unlocked["status"], "unlocked");
        assert_eq!(unlocked["username"], "admin");
        assert_eq!(unlocked["cleared"], true);
        let state_after = store.read_login_state().unwrap();
        assert!(!state_after.locked);
        assert_eq!(state_after.locked_until, 0);
        assert_eq!(state_after.failures, 0);
        // The password is unchanged, so the old credential signs in again.
        let (signed_in, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(signed_in["status"], "authenticated");
    }

    #[test]
    fn totp_setup_confirm_login_and_recovery_codes() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let store = AuthStore::open(&state, settings()).unwrap();
        let message = store.startup_message().unwrap();
        let token = message
            .split("/bootstrap?t=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        store
            .bootstrap(&BootstrapRequest {
                token,
                username: "admin".into(),
                password: "correct horse battery staple".into(),
            })
            .unwrap();
        let setup = store.totp_setup().unwrap();
        let secret = setup["secret"].as_str().unwrap().to_owned();
        assert!(
            setup["otpauth_uri"]
                .as_str()
                .unwrap()
                .starts_with("otpauth://totp/loimi:admin?")
        );
        let step = totp_step(now_secs().max(0) as u64);
        let code = totp_code(&secret, step).unwrap();
        let confirmed = store.totp_confirm(&TotpConfirmRequest { code }).unwrap();
        let codes: Vec<String> = confirmed["recovery_codes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(codes.len(), RECOVERY_CODE_COUNT);
        // Replaying the last accepted code at login is refused.
        let last_step = store
            .read_account()
            .unwrap()
            .unwrap()
            .totp
            .unwrap()
            .last_step;
        let error = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: Some(totp_code(&secret, last_step).unwrap()),
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(error.kind(), Some("invalid_credentials"));
        // Missing second factor is named and does not count as a failure.
        let error = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: None,
                },
                false,
            )
            .unwrap_err();
        assert_eq!(error.kind(), Some("totp_required"));
        let mut login_state = store.read_login_state().unwrap();
        assert_eq!(login_state.failures, 1);
        login_state.backoff_until = 0;
        store.write_login_state(&login_state).unwrap();
        // A recovery code works once.
        let (value, _) = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: Some(codes[0].clone()),
                },
                false,
            )
            .unwrap();
        assert_eq!(value["status"], "authenticated");
        let mut login_state = store.read_login_state().unwrap();
        login_state.backoff_until = 0;
        store.write_login_state(&login_state).unwrap();
        let error = store
            .login(
                &LoginRequest {
                    username: "admin".into(),
                    password: "correct horse battery staple".into(),
                    totp: None,
                    recovery_code: Some(codes[0].clone()),
                },
                false,
            )
            .unwrap_err();
        assert_eq!(error.kind(), Some("invalid_credentials"));
    }
}

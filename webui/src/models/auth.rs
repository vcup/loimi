use super::Contract;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AuthStatus {
    pub schema_version: u32,
    pub configured: bool,
    pub setup_required: bool,
    pub bootstrap_available: bool,
    pub authenticated: bool,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub listen: Option<String>,
    #[serde(default)]
    pub public_url: Option<String>,
}

impl Contract for AuthStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SessionInfo {
    pub schema_version: u32,
    pub username: String,
    #[serde(default)]
    pub csrf_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub totp_enabled: bool,
    #[serde(default)]
    pub sessions_count: u64,
}

impl Contract for SessionInfo {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LoginReply {
    pub schema_version: u32,
    pub status: String,
    pub username: String,
    #[serde(default)]
    pub csrf_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub totp_enabled: Option<bool>,
}

impl Contract for LoginReply {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct BootstrapReply {
    pub schema_version: u32,
    pub status: String,
    pub username: String,
}

impl Contract for BootstrapReply {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AckReply {
    pub schema_version: u32,
    pub status: String,
    #[serde(default)]
    pub revoked_sessions: Option<u64>,
}

impl Contract for AckReply {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TotpSetup {
    pub schema_version: u32,
    pub secret: String,
    pub otpauth_uri: String,
}

impl Contract for TotpSetup {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TotpConfirm {
    pub schema_version: u32,
    pub status: String,
    #[serde(default)]
    pub recovery_codes: Vec<String>,
}

impl Contract for TotpConfirm {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SessionRow {
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_seen_at: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default)]
    pub current: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SessionsReply {
    pub schema_version: u32,
    #[serde(default)]
    pub sessions: Vec<SessionRow>,
}

impl Contract for SessionsReply {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LoginRequest<'a> {
    pub username: &'a str,
    pub password: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_code: Option<&'a str>,
}

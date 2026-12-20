use super::Contract;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Effect {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct EffectVector {
    #[serde(default)]
    pub persisted: Option<Effect>,
    #[serde(default)]
    pub applied: Option<Effect>,
    #[serde(default)]
    pub actual: Option<Effect>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Revisions {
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub expected: Option<String>,
    #[serde(default)]
    pub persisted: Option<String>,
    #[serde(default)]
    pub applied: Option<String>,
    #[serde(default)]
    pub observed: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ErrorInfo {
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationStep {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub irreversible_passed: bool,
    #[serde(default)]
    pub error: Option<ErrorInfo>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Compensation {
    #[serde(default)]
    pub attempted: bool,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub residual: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Recovery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub known_effects: Option<Vec<String>>,
    #[serde(default)]
    pub owner_recovery_items: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_actions: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Retention {
    #[serde(default)]
    pub policy: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationRecord {
    #[serde(default)]
    pub queryable: Option<bool>,
    #[serde(default)]
    pub persists_across_restart: Option<bool>,
    #[serde(default)]
    pub retention: Option<Retention>,
    #[serde(default)]
    pub expired: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Target {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Operation {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub installation_id: Option<String>,
    #[serde(default)]
    pub operation_owner: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub target: Option<Target>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub input_digest: Option<String>,
    #[serde(default)]
    pub change: Option<serde_json::Value>,
    #[serde(default)]
    pub revisions: Option<Revisions>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub effect_status: Option<String>,
    #[serde(default)]
    pub effects: Option<EffectVector>,
    #[serde(default)]
    pub steps: Option<Vec<OperationStep>>,
    #[serde(default)]
    pub irreversible_points: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub warnings: Option<Vec<String>>,
    #[serde(default)]
    pub error: Option<ErrorInfo>,
    #[serde(default)]
    pub compensation: Option<Compensation>,
    #[serde(default)]
    pub recovery: Option<Recovery>,
    #[serde(default)]
    pub record: Option<OperationRecord>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub cli_equivalent: Option<String>,
}

impl Contract for Operation {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

impl Operation {
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref().or(self.operation_id.as_deref())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationRow {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub effect_status: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl OperationRow {
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref().or(self.operation_id.as_deref())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationsReply {
    pub schema_version: u32,
    #[serde(default)]
    pub operations: Vec<OperationRow>,
    #[serde(default)]
    pub limit: Option<u64>,
    #[serde(default)]
    pub total: Option<u64>,
}

impl Contract for OperationsReply {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

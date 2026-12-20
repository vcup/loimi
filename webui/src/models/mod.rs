//! Wire models for the v0.8.0 management API. Pure: no browser or Leptos types,
//! so host tests exercise the same decoders the wasm client uses.
//!
//! Every model keeps optional slots as Option / #[serde(default)]: a field the
//! gateway did not report is displayed as 未观察, never filled with a default.
pub mod auth;
pub mod dns;
pub mod lan;
pub mod maintenance;
pub mod network;
pub mod observability;
pub mod operations;
pub mod proxy;
pub mod status;
pub mod wan;

#[allow(unused_imports)]
pub use auth::*;
#[allow(unused_imports)]
pub use dns::*;
#[allow(unused_imports)]
pub use lan::*;
#[allow(unused_imports)]
pub use maintenance::*;
#[allow(unused_imports)]
pub use network::*;
#[allow(unused_imports)]
pub use observability::*;
#[allow(unused_imports)]
pub use operations::*;
#[allow(unused_imports)]
pub use proxy::*;
#[allow(unused_imports)]
pub use status::*;
#[allow(unused_imports)]
pub use wan::*;

/// The only wire schema this client renders. A response carrying another
/// schema_version is rejected before any field reaches a view.
pub const SCHEMA_VERSION: u32 = 1;

pub trait Contract {
    fn schema_version(&self) -> u32;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaMismatch {
    pub found: u32,
    pub expected: u32,
}

pub fn require_schema<T: Contract>(value: &T) -> Result<(), SchemaMismatch> {
    if value.schema_version() == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(SchemaMismatch {
            found: value.schema_version(),
            expected: SCHEMA_VERSION,
        })
    }
}

/// The closed L1 status vocabulary (docs/ui/data-contract.md R3). The UI adds
/// no word of its own; anything outside the list is shown as 未知 with the
/// foreign value named next to it.
pub const L1_WORDS: [&str; 12] = [
    "运行中",
    "已停用",
    "降级",
    "需恢复",
    "未知",
    "未安装",
    "不支持",
    "暂不可用",
    "设计未实现",
    "尚未核查",
    "交接中",
    "等待批准",
];

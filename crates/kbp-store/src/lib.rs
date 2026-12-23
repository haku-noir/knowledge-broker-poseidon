//! 原本のDBを作る所と開く所、場所と設定、変更の鍵を受け持つ部品（docs/detail.md 2章）。
//!
//! 環境変数は読まない。場所は、呼ぶ側が値で渡す。

#![forbid(unsafe_code)]

mod config;
mod error;
mod lock;
mod store;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
mod stop;
#[cfg(test)]
mod tests;

pub use config::{
    ConfigError, CosmosFile, DataRoot, Places, Settings, Space, claim_data_root, data_root,
    settings,
};
pub use error::StoreError;
pub use store::Store;

/// DBの形の版
pub const SCHEMA_VERSION: u32 = 1;

//! 原本のDBを作る所と開く所、場所と設定、一つの変更をまとめて保存する所、控えと、
//! 控えの後の記録、控えから戻す所、変化を読む所（docs/detail.md 2章・3章・9章）。
//!
//! 読む相手に送れるものだけを読む所もある（8章）。環境変数は読まない。場所は、呼ぶ側が値で渡す。

#![forbid(unsafe_code)]

mod after;
mod archive;
mod asked;
mod backup;
mod cause;
mod change;
mod changes;
mod collection;
mod config;
mod documents;
mod entry;
mod erasures;
mod error;
mod examples;
mod export;
mod inbox;
mod index;
mod knowledge;
mod lock;
mod mark;
mod matching;
mod material;
mod proposal;
mod reading;
mod records;
mod redact;
mod restore;
mod review;
mod revs;
mod schema;
mod scopes;
mod search;
mod store;
mod value;
mod view;
mod visible;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
mod stop;
#[cfg(test)]
mod tests;

pub use after::Note;
pub use archive::{CopyError, Damaged, Differ, ORIGINAL, SECOND, Verified, read_copies};
pub use backup::{BackedUp, Backup, Problem};
pub use change::{ChangeError, Done, Reply, Warning};
pub use changes::{Changes, Position, Recorded, Told, Tolds};
pub use config::{
    ConfigError, CosmosFile, DataRoot, Places, Settings, Space, claim_data_root, data_root,
    settings,
};
pub use erasures::Place;
pub use error::StoreError;
pub use examples::{Exampled, Tested};
pub use export::{Exported, Sum};
pub use inbox::{Awaited, Unreviewed};
pub use index::{
    Copied, Documents, Elsewhere, File, Index, Indexed, Listed as ListedDocument, OldRef, Renewed,
    Reported, WmhApplied, WmhFile, WmhHeld, WmhRecord, WmhState, indexing,
};
pub use mark::Noted;
pub use matching::{even, nfc, word};
pub use proposal::{Apart, Cancelled, Decided, Outside, Plan, Proved, Reviewed};
pub use reading::Citing;
pub use records::{Asked, Asking, Followed, Held, Looked, Quoted, Records};
pub use redact::{
    Loose as LooseCopy, Outside as LeftOutside, OutsideKind, Redacted, What as Redacting, words,
};
pub use restore::{Origin, Preview, Restored, Which};
pub use scopes::{Reading, Reads, Reread, Seen};
pub use search::{Texts, evened, mark, mark_text};
pub use store::{Now, Store};
pub use value::GivenAi;
pub use view::{
    Entry, Found, Known, Linked, Listed, Page, Proposed, Shown, Similar, Sourced, View,
};

/// DBの形の版
pub const SCHEMA_VERSION: u32 = 1;

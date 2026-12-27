//! 判断の規則。DB、時刻、ファイル、ほかの製品に触れない（`docs/detail.md` の10章）。
//! 時刻、ID、参照を開いた結果は、呼ぶ側が渡す。

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod actors;
pub mod archive;
pub mod backup;
pub mod cause;
pub mod change;
pub mod collection;
pub mod decision;
pub mod entry;
pub mod ids;
pub mod in_git;
pub mod knowledge;
pub mod mark;
pub mod markdown;
pub mod matching;
pub mod material;
mod names;
pub mod objects;
pub mod proposal;
pub mod quote;
pub mod reading;
pub mod reason;
pub mod record;
pub mod redact;
pub mod refs;
pub mod restore;
pub mod review;
pub mod scope;
pub mod search;
mod secrets;
pub mod setup;
pub mod trial;
pub mod visibility;
pub mod written;

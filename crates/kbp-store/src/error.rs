use std::fmt;

/// 保存の側の断りと失敗。文に、渡された値、パス、記録の中身を入れない（KBP-11）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// 待つ上限までに、鍵かDBが空かなかった（`busy`）
    Busy,
    /// DBがまだない。作れるのは `init` だけ（`unavailable`）
    Missing,
    /// DBはもうある（`init` を断る）
    AlreadyExists,
    /// DBの形が、この実行ファイルより新しい。何も書いていない（`unsupported`）
    NewerSchema { found: i64, known: u32 },
    /// DBかフォルダを開けない、読み書きできない（`unavailable`）
    Unavailable(String),
    /// DBの中身が、壊れているか、KBPのこの領域のものではない（`unavailable`）。控えから戻せる
    Damaged(String),
    /// 索引を開けない、読み書きできない（`unavailable`）。原本は使える
    Index(String),
    /// 起こらないはずの失敗（`internal`）
    Internal(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("ほかの変更、控え、控えから戻す操作のどれかが終わらなかった"),
            Self::Missing => f.write_str("DBがまだない"),
            Self::AlreadyExists => f.write_str("DBはもうある"),
            Self::NewerSchema { found, known } => write!(
                f,
                "DBの形は第{found}版で、このKBPは第{known}版までしか扱えない"
            ),
            Self::Unavailable(why) | Self::Damaged(why) => write!(f, "DBを開けない（{why}）"),
            Self::Index(why) => write!(f, "索引を開けない（{why}）"),
            Self::Internal(why) => write!(f, "保存の中で失敗した（{why}）"),
        }
    }
}

impl std::error::Error for StoreError {}

/// 開けないのが、中の誤りのためか。使用中や、OSの断りなら偽
pub(crate) fn is_damage(error: &StoreError) -> bool {
    !matches!(error, StoreError::Busy | StoreError::Unavailable(_))
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Unavailable(format!("OS: {}", error.kind()))
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode as Code;
        // SQLiteの文にはパスが入ることがあるので、番号だけを残す
        let why = match error.sqlite_extended_error_code() {
            Some(code) => format!("SQLite {code}"),
            None => return Self::Internal("SQLiteの使い方".into()),
        };
        match error.sqlite_error_code() {
            Some(Code::DatabaseBusy | Code::DatabaseLocked) => Self::Busy,
            Some(Code::NotADatabase | Code::DatabaseCorrupt | Code::SystemIoFailure) => {
                Self::Damaged(why)
            }
            Some(
                Code::CannotOpen
                | Code::PermissionDenied
                | Code::ReadOnly
                | Code::DiskFull
                | Code::FileLockingProtocolFailed,
            ) => Self::Unavailable(why),
            _ => Self::Internal(why),
        }
    }
}

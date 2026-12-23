//! 断る理由と、その文。文には、対象の題や中身、渡された値を入れない（KBP-11）。

use kbp_rules::reason::{Reason, Reject};
use kbp_store::{ChangeError, ConfigError, StoreError};

#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    /// `docs/detail.md` の12章の番号
    pub rule: Option<u8>,
    /// 足りない項目の名前と、説明
    pub missing: Vec<(&'static str, &'static str)>,
    pub next: Vec<&'static str>,
    /// 領域が決まる前に断ったか。返事の `space` を `null` にする
    pub before_space: bool,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            rule: None,
            missing: Vec::new(),
            next: Vec::new(),
            before_space: false,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }

    /// 場所か設定が決まらない。直せば、同じ操作IDで送り直せる
    pub fn no_place(message: impl Into<String>) -> Self {
        Self {
            before_space: true,
            ..Self::new("unavailable", message)
        }
    }

    /// 必ず要る項目がない
    pub fn lacking(field: &'static str, message: &str) -> Self {
        let hint = match field {
            "admin_name" => "自分の名前。WMHにつなぐなら、admin と automation",
            "admin" => "WMHの管理者",
            "kind" => "person、agent、automation のどれか",
            "actor" => "同じ人の、WMHのActor",
            "name" => "名前。WMHのActorを足すなら、actor",
            "as" => "--as か KBP_ACTOR が要る",
            "automation" => "WMHを読む自動処理の担当の、WMHのActor",
            _ => "必ず要る",
        };
        Self {
            missing: vec![(field, hint)],
            ..Self::invalid(message)
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self.code {
            "invalid_input" | "unsupported" => 2,
            "busy" | "unavailable" => 3,
            "internal" => 4,
            _ => 1,
        }
    }
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        let own = match reason.missing() {
            Some(field) => Self::lacking(field, reason.message()),
            None => Self::new(reason.code().name(), reason.message()),
        };
        Self {
            rule: reason.rule(),
            ..own
        }
    }
}

impl From<Reject> for Refusal {
    fn from(reject: Reject) -> Self {
        reject.reason.into()
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        let message = error.to_string();
        match error {
            StoreError::Busy => Self::new("busy", message),
            StoreError::Missing => Self {
                next: vec!["init"],
                ..Self::new("unavailable", message)
            },
            StoreError::AlreadyExists => Self::new("blocked", message),
            StoreError::NewerSchema { .. } => {
                Self::new("unsupported", message + "。KBPを更新してください")
            }
            StoreError::Unavailable(_) | StoreError::Damaged(_) => {
                Self::new("unavailable", message)
            }
            StoreError::Internal(_) => Self::new("internal", message),
        }
    }
}

impl From<ChangeError> for Refusal {
    fn from(error: ChangeError) -> Self {
        match error {
            ChangeError::Refused(reject) => reject.into(),
            ChangeError::CopyIncomplete(_) => Reason::CopyIncomplete.into(),
            ChangeError::Store(error) => error.into(),
        }
    }
}

impl From<ConfigError> for Refusal {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::OtherPlace(root) => Self {
                next: vec!["init"],
                ..Self::new(
                    "blocked",
                    format!(
                        "データの根元は、設定ファイルで {} に決まっている。\
                         3製品で同じ場所を使うため、別の場所には作れない",
                        root.display()
                    ),
                )
            },
            ConfigError::BadSpace => Self::invalid(error.to_string()),
            other => Self::no_place(other.to_string()),
        }
    }
}

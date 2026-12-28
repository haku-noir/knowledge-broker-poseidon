//! 断る理由と、その文。文には、対象の題や中身、渡された値を入れない（KBP-11）。

use std::borrow::Cow;

use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Reason, Reject};
use kbp_store::{ChangeError, ConfigError, StoreError};

/// 外れる照合例を示す項目
pub const EXAMPLES: &str = "examples";

#[derive(Debug)]
pub struct Refusal {
    /// 規則が断ったなら、その理由
    pub reason: Option<Reason>,
    pub code: &'static str,
    pub message: String,
    /// `docs/detail.md` の12章の番号
    pub rule: Option<u8>,
    /// 足りない項目の名前と、説明
    pub missing: Vec<(&'static str, Cow<'static, str>)>,
    pub next: Vec<String>,
    /// 断る原因になった対象のうち、返事に示してよいもの
    pub refs: Vec<String>,
    /// 領域が決まる前に断ったか。返事の `space` を `null` にする
    pub before_space: bool,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason: None,
            code,
            message: message.into(),
            rule: None,
            missing: Vec::new(),
            next: Vec::new(),
            refs: Vec::new(),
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
        Self {
            missing: vec![(field, hint(field).into())],
            ..Self::invalid(message)
        }
    }

    /// 本人だけが行う操作を、代わりに記録しようとしたことを、文に足す
    pub fn for_someone(mut self) -> Self {
        if self.code == Reason::NeedsPerson.code().name() {
            self.message += "。判断した人（--decided-by）を付けて、代わりに記録することはできない";
        }
        self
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

/// 足りない項目の、説明
fn hint(field: &str) -> &'static str {
    match field {
        "body" => "投入する本文",
        "source" => "発端の発言",
        "items" => "記録の番号（record）と、confirm か cancel（action）の並び",
        "show" => "その知識が出るべき作業の題。出るべきでない作業なら、hide",
        "expect" => "読んだときの、変更案の rev",
        "reason" => "作成者が直せるように、理由が要る",
        "class" => "tool、skill、paper、video、audio、image、file のどれか",
        "title" => "資料の題か、道具の名前",
        "summary" => "用途か要点",
        "place" => "資料のある場所か、道具の呼び方",
        "to" => "書き出すファイルの絶対パス",
        "admin_name" => "自分の名前。WMHにつなぐなら、admin と automation",
        "admin" => "WMHの管理者",
        "kind" => "person、agent、automation のどれか",
        "actor" => "同じ人の、WMHのActor",
        "name" => "名前。WMHのActorを足すなら、actor",
        "backup" => "控えの番号。ほかの場所へ写した控えなら、place",
        "as" => "--as か KBP_ACTOR が要る",
        "automation" => "WMHを読む自動処理の担当の、WMHのActor",
        "ai" => "どのAIに送ってよいか。allow,codex=deny の形",
        _ => "必ず要る",
    }
}

/// 変更案の、足りない項目の説明
fn proposal_hint(field: &str) -> &'static str {
    match field {
        "kind" => "知見か方法",
        "title" => "知識の題",
        "summary" => "知識の要点",
        "works" | "applies_when" | "not_when" => "方法では要る",
        "checked_scope" => "確認範囲と欠落",
        "body" => "本文",
        "support" => "仮説、確認済み、反証あり のどれか",
        "impact" => "大か通常",
        "target" => "対象の知識と、見ていた版。kbp:knowledge/<ID>@<版>",
        "about" => "何を変えるか",
        "ai" => "緩めた後の値。ai か external",
        "ref" => "根拠の指す先",
        "role" => "由来、裏付け、反例、事例、適用結果 のどれか",
        "depth" => "原文と照合、二次資料、要約だけ、未照合 のどれか",
        "reason" => "変える理由",
        "show" | "hide" => "照合例。方法では、出るべき作業と、出るべきでない作業の文が要る",
        _ => "必ず要る",
    }
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        let own = match reason.missing() {
            Some(field) => Self::lacking(field, reason.message()),
            None => Self::new(reason.code().name(), reason.message()),
        };
        let next = match reason {
            Reason::CannotReapply => vec!["backup restore --accept-loss".into()],
            Reason::BackupsLeft => vec!["backup restore".into()],
            Reason::Resync => vec!["resolve".into(), "changes".into()],
            Reason::MaterialChanged => vec!["show".into()],
            Reason::KnowledgeChanged => vec!["resolve".into()],
            Reason::ProposalChanged => vec!["proposal show".into()],
            Reason::KnowledgeMoved
            | Reason::WordsMoved
            | Reason::WordsGone
            | Reason::QuoteMoved
            | Reason::TextErased
            | Reason::ExternalTightened => {
                vec!["proposal revise".into()]
            }
            Reason::ExamplesFall => vec!["proposal revise".into()],
            Reason::HiddenExamplesFall => vec!["proposal return".into()],
            Reason::NoExamples => vec!["example add".into()],
            Reason::WmhUnread | Reason::OwnNameHit | Reason::NoAutomation => {
                vec!["actor link".into()]
            }
            Reason::CollectionErased => vec!["collection edit".into()],
            Reason::PersonsProposal => vec!["proposal return".into()],
            Reason::OwnJudged => vec!["proposal withdraw".into()],
            Reason::ImpactNeedsPerson
            | Reason::PersonDecides
            | Reason::ScopeNeedsPerson
            | Reason::RestoringNeedsPerson => {
                vec!["inbox".into()]
            }
            Reason::NotLooser => vec!["visibility".into()],
            Reason::AskToLoosen | Reason::LoosenKnowledge => vec!["proposal add".into()],
            _ => Vec::new(),
        };
        Self {
            reason: Some(reason),
            rule: reason.rule(),
            next,
            ..own
        }
    }
}

impl From<Reject> for Refusal {
    fn from(reject: Reject) -> Self {
        let own = Self::from(reject.reason);
        let mut message = match (reject.reason, reject.place) {
            (_, None) => own.message,
            (Reason::SecretFound, Some(place)) => format!("{place}に、{}", own.message),
            (_, Some(place)) => format!("{}（{place}）", own.message),
        };
        let overlap = reject.overlap.unwrap_or_default();
        if let Some(word) = overlap.word {
            message += &format!("。その対象の語は「{word}」");
        }
        let missing = reject.missing.iter();
        let missing = missing.map(|name| (*name, proposal_hint(name).into()));
        let mut missing: Vec<_> = missing.collect();
        let examples = overlap.examples.into_iter();
        missing.extend(examples.map(|own| (EXAMPLES, own.into())));
        missing.extend(own.missing);
        let refs: Vec<_> = reject.shown.iter().filter_map(reference).collect();
        // 件数は示さない。使われている数などが分かるため（KBP-11）
        let message = match reject.refs.iter().filter_map(reference).count() > refs.len() {
            true => format!("{message}（示していない対象がある）"),
            false => message,
        };
        Self {
            missing,
            refs,
            message,
            ..own
        }
    }
}

/// 約束の形で書ける対象の参照。文章と、取り込んだ文書は、件数だけで示す
pub fn reference(own: &Obj) -> Option<String> {
    let shown = own.kind().has_value() && !matches!(own.kind(), Kind::Text | Kind::Document);
    shown.then(|| own.to_string())
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        let message = error.to_string();
        match error {
            StoreError::Busy => Self::new("busy", message),
            StoreError::Missing => Self {
                next: vec!["init".into()],
                ..Self::new("unavailable", message)
            },
            StoreError::AlreadyExists => Self::new("blocked", message),
            StoreError::NewerSchema { .. } => {
                Self::new("unsupported", message + "。KBPを更新してください")
            }
            StoreError::Unavailable(_) | StoreError::Damaged(_) | StoreError::Index(_) => {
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
            ChangeError::Unconfirmed(count) => {
                let mut own = Self::from(Reason::CountNeeded);
                own.message +=
                    &format!("。今は{count}件に当たる。--dry-run で見て、--count で渡す");
                own.next = vec!["redact --dry-run".into()];
                own
            }
            ChangeError::CopyIncomplete(left) => {
                let mut own = Self::from(Reason::CopyIncomplete);
                // KBPが付けた名前だけを示し、渡されたフォルダは出さない
                let names = left.iter().filter_map(|own| own.file_name()?.to_str());
                let names: Vec<_> = names.collect();
                if !names.is_empty() {
                    own.message += &format!("。残っているもの: {}", names.join("、"));
                }
                own
            }
            ChangeError::Again => Self::new("busy", ChangeError::Again.to_string()),
            ChangeError::Store(error) => error.into(),
        }
    }
}

impl From<ConfigError> for Refusal {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::OtherPlace(root) => Self {
                next: vec!["init".into()],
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 足りない項目は、全部をまとめて返す
    #[test]
    fn every_lacking_field_is_listed() {
        let own = Reject {
            missing: vec!["title", "body"],
            ..Reason::Lacking.into()
        };
        let own = Refusal::from(own);
        let names: Vec<_> = own.missing.iter().map(|own| own.0).collect();
        assert_eq!((own.code, names), ("invalid_input", vec!["title", "body"]));
        let one = Refusal::from(Reject::from(Reason::MissingBody));
        assert_eq!(one.missing.len(), 1);
    }
}

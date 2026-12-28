//! 扱える操作の一覧。操作を足すときは、[`OPERATIONS`] に1件を足す。

mod archive;
mod backup;
mod capture;
mod changes;
mod collection;
mod inbox;
mod mark;
mod matching;
mod open;
mod page;
mod plan;
mod proposal;
mod read;
mod redact;
mod review;
mod search;
mod source;
mod sync;
mod visibility;
mod written;

use kbp_rules::actors::{ActorKind, Actors, Name, Origin};
use kbp_rules::change::Change;
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::record::Product;
use kbp_rules::setup::{self, First, Link, NewActor};
use kbp_store::{
    ChangeError, CosmosFile, Done, SCHEMA_VERSION, Store, StoreError, claim_data_root,
};
use serde_json::{Value, json};

use crate::call::Call;
use crate::place::{agree, places};
use crate::refusal::Refusal;
use crate::reply::{CONTRACT, Reply, actor, warnings, wmh_actor};
use crate::stamp::NewIds;

#[derive(Clone, Copy)]
pub enum Run {
    Version,
    Read(fn(&Call) -> Result<Reply, Refusal>),
    Change(fn(&Call) -> Result<Reply, Refusal>),
    /// `--dry-run` も自分で扱う変更
    Restore(fn(&Call) -> Result<Reply, Refusal>),
}

pub struct Operation {
    pub name: &'static str,
    /// `--help` に出す、1行の説明
    pub about: &'static str,
    pub run: Run,
    /// `--input` でなく、引数でも渡せる項目。値は文字
    pub texts: &'static [&'static str],
    /// 同じく、重ねて渡せる項目。値は文字の並び
    pub lists: &'static [&'static str],
    /// 同じく、値は真。付けなければ、渡さなかったものとする
    pub flags: &'static [&'static str],
    /// 指定の名前を付けずに渡す、対象の呼び名
    pub target: Option<&'static str>,
    /// 対象を、並べて渡せるか
    pub many: bool,
    /// 対象を、省けるか
    pub optional: bool,
    /// 本人だけが行うことがあるか。`--decided-by` を、断る理由を示すためだけに受け、`--help` には出さない
    pub alone: bool,
}

/// 何も渡せない操作
const PLAIN: Operation = Operation {
    name: "",
    about: "",
    run: Run::Version,
    texts: &[],
    lists: &[],
    flags: &[],
    target: None,
    many: false,
    optional: false,
    alone: false,
};

/// 資料の、引数でも渡せる項目
const MATERIAL: &[&str] = &[
    "class",
    "title",
    "summary",
    "place",
    "caution",
    "terms",
    "version_check",
    "ai",
    "external",
];

pub const OPERATIONS: &[Operation] = &[
    Operation {
        name: "version",
        about: "KBP、約束、DBの形の版を示す",
        ..PLAIN
    },
    Operation {
        name: "init",
        about: "データの置き場所を決め、最初の人を作る",
        run: Run::Change(init),
        alone: true,
        texts: &["admin", "automation", "admin_name"],
        ..PLAIN
    },
    Operation {
        name: "actor add",
        about: "担当を足す。人だけができる",
        run: Run::Change(actor_add),
        alone: true,
        texts: &["name", "kind", "actor"],
        ..PLAIN
    },
    Operation {
        name: "actor link",
        about: "名前だけの担当を、同じ人のWMHのActorに結ぶ。人だけができる",
        run: Run::Change(actor_link),
        alone: true,
        texts: &["name", "actor", "automation"],
        ..PLAIN
    },
    Operation {
        name: "actor automation",
        about: "WMHを読む自動処理の担当を付け替え、WMHの記録をすべて読み直す。WMHを、担当のいない控えに戻したときに使う。WMHの今の管理者だけができる",
        run: Run::Change(actor_automation),
        alone: true,
        texts: &["actor"],
        ..PLAIN
    },
    Operation {
        name: "actor list",
        about: "担当を並べる",
        run: Run::Read(actor_list),
        ..PLAIN
    },
    Operation {
        name: "capture",
        about: "気づきを投入する",
        run: Run::Change(capture::capture),
        texts: &["body", "ai", "external"],
        lists: &["refs", "basis"],
        ..PLAIN
    },
    Operation {
        name: "entry list",
        about: "投入を並べる。省くと、未処理のもの",
        run: Run::Read(capture::list),
        texts: &["state", "limit", "after"],
        flags: &["show_restricted"],
        ..PLAIN
    },
    Operation {
        name: "entry drop",
        about: "使わないことにした投入を、理由を付けて「不要」にする",
        run: Run::Change(capture::drop),
        texts: &["reason"],
        target: Some(capture::ENTRIES),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "source add",
        about: "資料、道具、スキルを台帳に載せる",
        run: Run::Change(source::add),
        texts: MATERIAL,
        flags: &["own"],
        ..PLAIN
    },
    Operation {
        name: "source version",
        about: "資料の、新しい版を作る。項目は、全部を渡し直す",
        run: Run::Change(source::version),
        alone: true,
        texts: MATERIAL,
        flags: &["own"],
        target: Some(source::REVISED),
        ..PLAIN
    },
    Operation {
        name: "source list",
        about: "台帳の今の版を並べる",
        run: Run::Read(source::list),
        texts: &["class", "limit", "after"],
        flags: &["show_restricted"],
        ..PLAIN
    },
    Operation {
        name: "archive add",
        about: "廃止した製品の記録の写しを、フォルダごと台帳に入れる。公開範囲（--ai）は必ず要り、フォルダの全部に同じ値を付ける。一覧と合わないか、鍵の形の文字列があれば、何も入れない。入っている写しは飛ばし、なくなったファイルは置き直す。人だけができる",
        run: Run::Change(archive::add),
        alone: true,
        texts: &["place", "ai"],
        ..PLAIN
    },
    Operation {
        name: "archive verify",
        about: "台帳の写しのファイルが、ocean/archive と ocean/backups/archive に、そのままあるかを確かめる",
        run: Run::Read(archive::verify),
        ..PLAIN
    },
    Operation {
        name: "proposal template",
        about: "変更案のひな形を返す",
        run: Run::Read(proposal::template),
        texts: &["target", "action"],
        ..PLAIN
    },
    Operation {
        name: "proposal list",
        about: "変更案を並べる。省くと、確認待ちと差し戻し",
        run: Run::Read(proposal::list),
        texts: &["state", "action", "limit", "after"],
        flags: &["show_restricted"],
        ..PLAIN
    },
    Operation {
        name: "proposal show",
        about: "変更案の、前と後、根拠、検査の結果、判断の記録を返す",
        run: Run::Read(plan::show),
        flags: &["show_restricted"],
        target: Some(plan::SHOWN),
        ..PLAIN
    },
    Operation {
        name: "proposal check",
        about: "変更案を検査する。何も保存しない",
        run: Run::Read(proposal::check),
        texts: &["file", "input"],
        flags: &["secret_checked", "show_restricted"],
        ..PLAIN
    },
    Operation {
        name: "proposal add",
        about: "変更案を出す",
        run: Run::Change(proposal::add),
        texts: &["file"],
        flags: &["show_restricted", "accept"],
        ..PLAIN
    },
    Operation {
        name: "proposal revise",
        about: "変更案を直した、新しい版を作る。「元に戻す」変更案は、KBPだけが直す",
        run: Run::Change(proposal::revise),
        texts: &["file"],
        flags: &["show_restricted"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "proposal withdraw",
        about: "変更案を取り下げる。「元に戻す」変更案は、KBPだけが取り下げる",
        run: Run::Change(proposal::withdraw),
        texts: &["reason"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "proposal accept",
        about: "変更案を採用し、知識に反映する",
        run: Run::Change(proposal::accept),
        texts: &["expect", "note", "decided_by"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "proposal return",
        about: "変更案を、理由を付けて差し戻す。「元に戻す」変更案は、採用か却下だけができる",
        run: Run::Change(proposal::send_back),
        texts: &["expect", "reason", "decided_by"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "proposal reject",
        about: "変更案を、理由を付けて却下する",
        run: Run::Change(proposal::reject),
        texts: &["expect", "reason", "decided_by"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "match",
        about: "題や目的の文に当てはまる知識を、理由を付けて並べる",
        run: Run::Read(matching::find),
        texts: &[
            "input", "title", "purpose", "scope", "text", "project", "limit",
        ],
        lists: &["works", "topics", "env"],
        ..PLAIN
    },
    Operation {
        name: "search",
        about: "知識、台帳の資料、取り込み元の文書を、語で探す。空白で区切ると、すべての語を含むものを返す。なければ、語を分けて、一部だけを含むものを返す",
        run: Run::Read(search::find),
        texts: &["in", "class", "collection", "limit", "after"],
        flags: &["all", "show_restricted"],
        target: Some(search::WORDS),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "open",
        about: "知識、台帳の資料、取り込み元の文書を、段ごとに開く。1 見出し、2 要点と目次、3 節、4 根拠、5 原本。省くと2。節は、目次の参照（#sec= か #line=）をそのまま渡す。廃止した製品の参照（wp:、ad:、w-… など）も受ける",
        run: Run::Read(open::open),
        texts: &["level", "after"],
        flags: &["all", "show_restricted"],
        target: Some(open::OPENED),
        ..PLAIN
    },
    Operation {
        name: "kinds",
        about: "作業の種類の一覧を返す",
        run: Run::Read(matching::kinds),
        ..PLAIN
    },
    Operation {
        name: "inbox",
        about: "人の番を並べる。人だけが決める変更案と、自分の判断として記録され、確かめていないもの。人だけができる",
        run: Run::Read(inbox::inbox),
        ..PLAIN
    },
    Operation {
        name: "changes",
        about: "公開範囲、消去、変更案の状態の変化を、古い順に並べる。--after を省くと、今の位置だけを返す",
        run: Run::Read(changes::changes),
        texts: &["after", "type", "limit", "wait"],
        ..PLAIN
    },
    Operation {
        name: "review",
        about: "自分の判断として代わりに記録されたものを、認めるか取り消す。--input に、items（record、action、reason）を渡す",
        run: Run::Change(review::review),
        alone: true,
        ..PLAIN
    },
    Operation {
        name: "evidence add",
        about: "知識に根拠を1件足す。変更案を作り、その場で採用する",
        run: Run::Change(proposal::prove),
        texts: &["ref", "role", "depth", "excerpt", "note", "reason"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "example add",
        about: "知識に照合例を足す。変更案を作り、その場で採用する",
        run: Run::Change(proposal::teach),
        texts: &["reason"],
        lists: &["show", "hide"],
        target: Some(proposal::REVISED),
        ..PLAIN
    },
    Operation {
        name: "example test",
        about: "知識の照合例を試し、結果を返す。省くと、有効な知識の全部のうち、外れているものだけを返す",
        run: Run::Read(proposal::test),
        flags: &["show_restricted"],
        target: Some(proposal::TESTED),
        optional: true,
        ..PLAIN
    },
    Operation {
        name: "mark add",
        about: "知識に、見直しの印（manual）を付ける",
        run: Run::Change(mark::add),
        texts: &["reason"],
        target: Some(mark::MARKED),
        ..PLAIN
    },
    Operation {
        name: "mark clear",
        about: "知識の見直しの印を消す。--kind を省くと、全部",
        run: Run::Change(mark::clear),
        texts: &["kind", "reason"],
        target: Some(mark::MARKED),
        ..PLAIN
    },
    Operation {
        name: "visibility",
        about: "公開範囲を厳しくする。元にしたものへも伝わる。版を省くと、すべての版に効く。知識では、その版を作った変更案にも効く。影響が「大」の知識を伏せると、元に戻すかを人に尋ねる変更案ができる。知識のほかは、人なら緩められ、指した版（省けば今の版）だけが緩む",
        run: Run::Change(visibility::visibility),
        alone: true,
        texts: &["ai", "external", "reason"],
        target: Some(visibility::CHANGED),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "resolve",
        about: "参照の、題と今の状態を返す。廃止した製品の参照は、今の参照を replaced_by に返す",
        run: Run::Read(read::resolve),
        target: Some(read::REFS),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "show",
        about: "参照の、中身の全体を返す。取り込み元の文書の本文は、open で開く",
        run: Run::Read(read::show),
        target: Some(read::REFS),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "links",
        about: "参照を、本文の元、発端、根拠にしているものを返す",
        run: Run::Read(read::links),
        flags: &["same_version", "show_restricted"],
        target: Some(read::REFS),
        many: true,
        ..PLAIN
    },
    Operation {
        name: "export",
        about: "全部の表を、新しいファイルに書き出す。人だけができる",
        run: Run::Change(backup::export),
        alone: true,
        texts: &["to"],
        ..PLAIN
    },
    Operation {
        name: "backup create",
        about: "控えを作る",
        run: Run::Change(backup::create),
        alone: true,
        texts: &["to"],
        ..PLAIN
    },
    Operation {
        name: "backup list",
        about: "控えを並べる",
        run: Run::Read(backup::list),
        ..PLAIN
    },
    Operation {
        name: "backup verify",
        about: "控えが壊れていないかを確かめる",
        run: Run::Read(backup::verify),
        target: Some(backup::ID),
        ..PLAIN
    },
    Operation {
        name: "backup restore",
        about: "控えから戻す。人だけができる",
        run: Run::Restore(backup::restore),
        alone: true,
        texts: &["backup", "place"],
        flags: &["accept_loss"],
        ..PLAIN
    },
    Operation {
        name: "redact",
        about: "誤って書いた本文を消す。文字列で消すなら --match - を付けて標準入力から渡し、対象の本文をまとめて消すなら --target で指す。控え、索引、写しからも消す。先に --dry-run で、消す所を見る。元に戻せない。人だけができる",
        run: Run::Restore(redact::redact),
        alone: true,
        texts: &["match", "count", "target", "reason"],
        ..PLAIN
    },
    Operation {
        name: "collection add",
        about: "Gitのリポジトリの枝を、文書の取り込み元に登録する。公開範囲（--ai）は必ず要る。パスの型は、--input の rules（pattern、class、ai、external）で渡し、省くと、初めに用意したものを使う。人だけができる",
        run: Run::Change(collection::add),
        alone: true,
        texts: &["name", "place", "branch", "ai", "external", "repo_id"],
        ..PLAIN
    },
    Operation {
        name: "collection edit",
        about: "取り込み元の登録を変える。省いた項目は、今のまま。rules は、全部を渡し直す。人だけができる",
        run: Run::Change(collection::edit),
        alone: true,
        texts: &["name", "place", "branch", "ai", "external", "repo_id"],
        target: Some(collection::NAMED),
        ..PLAIN
    },
    Operation {
        name: "collection remove",
        about: "取り込み元を外す。登録の行は残り、同じリポジトリをもう一度登録できる。人だけができる",
        run: Run::Change(collection::remove),
        alone: true,
        target: Some(collection::NAMED),
        ..PLAIN
    },
    Operation {
        name: "collection freeze",
        about: "開発を終えたリポジトリの取り込み元に「凍結」の印を付ける。sync が手元のすべての枝を一度だけ読み、過去の記録に分ける。--undo で外す。人だけができる",
        run: Run::Change(collection::freeze),
        alone: true,
        flags: &["undo"],
        target: Some(collection::NAMED),
        ..PLAIN
    },
    Operation {
        name: "collection list",
        about: "取り込み元を並べる。場所、公開範囲、型は、人が --for human で見るときだけ示す",
        run: Run::Read(collection::list),
        ..PLAIN
    },
    Operation {
        name: "sync",
        about: "取り込み元の文書を読み直し、索引を今のコミットに合わせる。省くと、全部の取り込み元",
        run: Run::Read(sync::sync),
        flags: &["rebuild"],
        target: Some(collection::NAMED),
        many: true,
        optional: true,
        ..PLAIN
    },
];

pub fn version() -> Reply {
    let product = env!("CARGO_PKG_VERSION");
    Reply {
        text: Some(format!(
            "kbp {product}（約束 {CONTRACT}、DBの形 {SCHEMA_VERSION}）"
        )),
        ..Reply::new(json!({"product": product, "contract": CONTRACT, "schema": SCHEMA_VERSION}))
    }
}

/// 領域と最初の人を作る。断るものは、`cosmos.toml` を書く前に、できるだけ確かめる
fn init(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let (admin, automation) = (fields.actor("admin")?, fields.actor("automation")?);
    let name = fields.text("admin_name")?;
    fields.finish()?;
    let nobody = Actors::default();
    let first = match (name, admin, automation) {
        (Some(name), None, None) => First::Name(Name::new(&name)?),
        (None, Some(admin), Some(automation)) => {
            agree(call.args.value("data"))?;
            let asked = [admin, automation];
            let [admin, automation] = call.checked_by(Some(automation), asked, &nobody)?;
            First::Wmh { admin, automation }
        }
        (None, Some(_), None) => {
            return Err(Reason::MissingAutomation.into());
        }
        (None, None, automation) => {
            let field = automation.map_or("admin_name", |_| "admin");
            return Err(Refusal::lacking(field, "最初の人の指定がない"));
        }
        _ => {
            return Err(Refusal::invalid(
                "admin_name は、admin と automation とは一緒に渡せない",
            ));
        }
    };
    let request = call.request(Some(&nobody))?;
    request.given.named()?.for_init()?;
    agree(call.args.value("data"))?;
    let (store, mut ids) = (call.store()?, NewIds::new(request.at)?);
    // DBがもうあれば、同じ操作の送り直しかもしれないので、種別を確かめられなくても進む
    if store.actors() == Err(StoreError::Missing) {
        setup::init(&mut || ids.next(), &request, &first)?;
    }
    let (root, file) = claim_data_root(&places(call.args.value("data"))?)?;
    let generation = ids.next();
    let done = store.init(
        generation,
        &mut || ids.next(),
        &request,
        &input,
        &first,
        file,
    )?;
    let (Done::Applied(own) | Done::Replayed(own)) = done;
    let settings = own.settings.map(|own| match own {
        CosmosFile::Created => "created",
        CosmosFile::Same => "same",
    });
    let actors = store.actors()?;
    let admin = own.items.first().map(|own| actor(&actors, own.obj.id()));
    let root = root.path().to_string_lossy();
    Ok(Reply {
        warnings: warnings(&own.warnings),
        ..Reply::new(json!({"data_root": root, "settings": settings, "admin": admin}))
    })
}

fn actor_add(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let (name, id) = (fields.text("name")?, fields.actor("actor")?);
    let kind = fields.read("kind", |own| ActorKind::from_name(own.as_str()?))?;
    fields.finish()?;
    let store = call.store()?;
    let actors = store.actors()?;
    let new = match (name, kind, id) {
        (Some(name), Some(kind), None) => NewActor::Name(Name::new(&name)?, kind),
        (None, None, Some(id)) => NewActor::Wmh(call.checked(id, &actors)?),
        (Some(_), None, None) => return Err(Refusal::lacking("kind", "担当の種別がない")),
        (None, _, None) => return Err(Refusal::lacking("name", "担当の指定がない")),
        _ => {
            return Err(Refusal::invalid(
                "actor は、name と kind とは一緒に渡せない",
            ));
        }
    };
    let request = call.request(Some(&actors))?;
    let mut ids = NewIds::new(request.at)?;
    let mut made = Vec::new();
    let done = store.change(&request, &input, |now| {
        let own = setup::add(&mut || ids.next(), &request, &now.actors, &now.caller, &new)?;
        made.clone_from(&own.changes);
        Ok::<_, Reject>(own)
    })?;
    changed(&store, done, &made)
}

fn actor_link(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let (name, to) = (fields.text("name")?, fields.actor("actor")?);
    let automation = fields.actor("automation")?;
    fields.finish()?;
    let name = name.ok_or_else(|| Refusal::lacking("name", "結ぶ名前がない"))?;
    let to = to.ok_or_else(|| Refusal::lacking("actor", "結ぶ相手がない"))?;
    let store = call.store()?;
    let actors = store.actors()?;
    let name = Name::new(&name)?;
    let (to, automation) = match automation {
        None => (call.checked(to, &actors)?, None),
        // まだつないでいなければ、渡された自動処理の担当として尋ねる
        Some(own) => {
            let by = actors.automation.or(Some(own));
            let [to, own] = call.checked_by(by, [to, own], &actors)?;
            (to, Some(own))
        }
    };
    let link = Link {
        name,
        to,
        automation,
    };
    let request = call.request(Some(&actors))?;
    let done = store.change(&request, &input, |now| {
        setup::link(&request, &now.actors, &now.caller, &link)
    })?;
    changed(&store, done, &[])
}

fn actor_automation(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let to = fields.actor("actor")?;
    fields.finish()?;
    let to = to.ok_or_else(|| Refusal::lacking("actor", "新しい担当の指定がない"))?;
    let store = call.store()?;
    let (request, to) = call.handover(&store, to)?;
    let done = loop {
        let held = store.held(Product::Wmh, &[])?;
        let from = held.and_then(|own| own.position);
        let at = call.wmh_position(&store, to.id)?;
        let done = store.change(&request, &input, |now| {
            let own = setup::replace(&request, &now.actors, &now.caller, to)?;
            let at = at.ok_or(Reason::KindUnknown)?;
            now.restart(Product::Wmh, from, at)?;
            Ok::<_, ChangeError>(own)
        });
        // 間に別の `kbp` が変化を読んでいれば、位置から控え直す。待つ時間がなくなれば、位置を読めずに断る
        if !matches!(done, Err(ChangeError::Again)) {
            break done?;
        }
    };
    if matches!(done, Done::Applied(_)) && !request.dry_run {
        call.read_again(&store, to.id);
    }
    changed(&store, done, &[])
}

/// 担当の変更の返事。担当には、版も更新番号もない。`made` は、確定しなくても名前を示せるように渡す
fn changed(store: &Store, done: Done, made: &[Change]) -> Result<Reply, Refusal> {
    let (Done::Applied(own) | Done::Replayed(own)) = done;
    let mut actors = store.actors()?;
    actors.apply(made);
    let items = own.items.iter().map(|own| {
        json!({"ref": actor(&actors, own.obj.id()), "state": "active", "version": null,
               "rev": null, "made": own.made})
    });
    Ok(Reply {
        warnings: warnings(&own.warnings),
        ..Reply::new(json!({"items": items.collect::<Vec<_>>()}))
    })
}

fn actor_list(call: &Call) -> Result<Reply, Refusal> {
    let actors = call.store()?.actors()?;
    call.reader(&actors)?;
    let items = actors.all.values().map(|own| {
        let linked = match own.origin {
            Origin::Kbp { linked, .. } => linked.map(wmh_actor),
            Origin::Wmh => None,
        };
        json!({"ref": actor(&actors, own.id), "actor_kind": own.kind.name(), "linked_to": linked,
               "automation": actors.automation == Some(own.id)})
    });
    Ok(Reply::new(json!({"items": items.collect::<Vec<Value>>()})))
}

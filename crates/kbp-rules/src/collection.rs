//! 取り込み元の登録（`docs/detail.md` の7章「対象の決め方」）。パスの型、公開範囲、登録と変更、控えから戻すとき。

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::Caller;
use crate::change::{Change, Field, NewText, Outcome, Request};
use crate::ids::Ulid;
use crate::markdown::RULES_VERSION;
use crate::names::names;
use crate::objects::Obj;
use crate::reason::{Place, Reason, Reject};
use crate::redact::is_marked;
use crate::refs::Repo;
use crate::scope::Wanted;
use crate::secrets;
use crate::visibility::{Reader, Scope};

/// WMHの報告と文書をまとめて呼ぶ名前。取り込み元の名前にはできない
pub const WMH: &str = "WMH";

names! {
    /// 文書の分類
    Class {
        Design = "design",
        Report = "report",
        Document = "document",
    }
    /// 文書を索引に入れない訳
    Skipped {
        Link = "link",
        Submodule = "submodule",
        /// 名前がUTF-8でない
        BadName = "bad_name",
        TooLarge = "too_large",
        /// 中身がUTF-8でない
        NotText = "not_text",
        /// 一部だけの複製などで、手元にない
        Missing = "missing",
        /// 名前を、参照に書けない（[`crate::refs::file`]）
        Unwritable = "unwritable",
    }
}

/// 文字をNFCにそろえるもの。表が要るので、呼ぶ側が渡す
pub type Nfc = for<'a> fn(&'a str) -> Cow<'a, str>;

/// 型の数の上限
const RULES: usize = 50;

/// パスの型と、当たったファイルの扱い。文字は、DBでは `texts` のIDになる
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule<T = String> {
    pub pattern: T,
    pub class: Class,
    /// 省いた所は、取り込み元の全体の値になる
    pub wanted: Wanted,
}

/// 人が決めること
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings<T = String> {
    pub name: T,
    /// フォルダの絶対パス
    pub place: T,
    pub branch: T,
    pub scope: Scope,
    /// 初めに当たったものを使う
    pub rules: Vec<Rule<T>>,
}

/// 取り込み元の、ある時点の登録
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection<T = String> {
    pub id: Ulid,
    /// 変えるたびに増える、行の番号。外へは出さない
    pub version: u64,
    pub repo: Repo,
    /// リポジトリIDを、人が割り当てたか
    pub assigned: bool,
    /// 取り外していないか
    pub active: bool,
    /// 開発を終えたものとして、すべての枝を読み、「過去の記録」に分けるか
    pub frozen: bool,
    pub settings: Settings<T>,
}

/// 取り込み元の文書。版と箇所は含まない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub repo: Repo,
    /// 根元からのパス。コミットの全体なら `None`
    pub path: Option<String>,
}

/// 初めに用意する型
pub fn first_rules() -> Vec<Rule> {
    let all = [
        ("docs/design/**", Class::Design),
        ("docs/ai-context/*/RESULT.md", Class::Report),
        ("README.md", Class::Document),
        ("docs/**", Class::Document),
    ];
    let rule = |(pattern, class): (&str, _)| Rule {
        pattern: pattern.into(),
        class,
        wanted: Wanted::default(),
    };
    all.map(rule).into()
}

/// 名前が、索引に入れるMarkdownのものか
pub fn is_markdown(path: &str) -> bool {
    let end = path.rsplit_once('.').map(|own| own.1);
    end.is_some_and(|own| {
        ["md", "markdown"]
            .iter()
            .any(|it| own.eq_ignore_ascii_case(it))
    })
}

/// 廃止した製品の報告の、旧いID。置いたフォルダの名前の実行のIDと、始めの10行にある
/// `作業: <作業のID> / 実行: <実行のID>` の行のID
pub fn report_ids(path: &str, text: &str) -> BTreeSet<String> {
    let id = |own: &str, head: &str| {
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        let fits = own
            .strip_prefix(head)
            .is_some_and(|own| (8..=32).contains(&own.len()) && own.bytes().all(hex));
        fits.then(|| String::from(own))
    };
    let folder = path.rsplit('/').nth(1);
    let mut all: BTreeSet<String> = folder.and_then(|own| id(own, "x-")).into_iter().collect();
    let line = text.lines().take(10).find_map(|own| {
        let (work, run) = own.strip_prefix("作業: ")?.split_once(" / 実行: ")?;
        Some([id(work, "w-")?, id(run.trim_end(), "x-")?])
    });
    all.extend(line.into_iter().flatten());
    all
}

/// `star` は0個以上に、ほかは一つに当たる型の照合。長さの積より多くは調べない
fn wild<P, T>(
    pattern: &[P],
    all: &[T],
    star: impl Fn(&P) -> bool,
    one: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut p, mut at, mut back) = (0, 0, None);
    while at < all.len() {
        match (pattern.get(p), back) {
            (Some(own), _) if star(own) => {
                back = Some((p, at));
                p += 1;
            }
            (Some(own), _) if one(own, &all[at]) => (p, at) = (p + 1, at + 1),
            // 最後の `star` に、もう一つ当てて、やり直す
            (_, Some((before, from))) => {
                (p, at) = (before + 1, from + 1);
                back = Some((before, at));
            }
            _ => return false,
        }
    }
    pattern[p..].iter().all(star)
}

/// リポジトリの根元からのパスが、型に当たるか。どちらも、NFCにそろえたもの
pub fn matches(pattern: &str, path: &str) -> bool {
    let mut all: Vec<&str> = pattern.split('/').collect();
    if all.last() == Some(&"**") {
        // 終わりの `**` は、その下のファイルに当たる。フォルダの名前そのものには当たらない
        all.push("*");
    }
    let path: Vec<&str> = path.split('/').collect();
    wild(
        &all,
        &path,
        |own| *own == "**",
        |own, part| {
            let [own, part]: [Vec<char>; 2] = [own, part].map(|own| own.chars().collect());
            wild(&own, &part, |c| *c == '*', |a, b| *a == '?' || a == b)
        },
    )
}

/// 型として使えるか。使えないものは、どのファイルにも当たらないか、根元の外を指すように見える
fn is_pattern(own: &str) -> bool {
    let drive = own.as_bytes().get(1) == Some(&b':') && own.as_bytes()[0].is_ascii_alphabetic();
    let part = |own: &str| !matches!(own, "" | "." | "..") && (own == "**" || !own.contains("**"));
    is_line(own, 200) && !drive && !own.contains('\\') && own.split('/').all(part)
}

/// 前後に空白のない1行か
fn is_line(own: &str, most: usize) -> bool {
    // U+2028 と U+2029 は、制御文字ではないが、行を分ける
    let unusable = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    (1..=most).contains(&own.chars().count()) && own.trim() == own && !own.contains(unusable)
}

impl<T> Settings<T> {
    /// 文字だけを置き換える
    pub fn try_map<U, E>(
        self,
        mut text: impl FnMut(Field, T) -> Result<U, E>,
    ) -> Result<Settings<U>, E> {
        Ok(Settings {
            // `name` は、担当の名前だけに使う項目
            name: text(Field::Title, self.name)?,
            place: text(Field::Place, self.place)?,
            branch: text(Field::Branch, self.branch)?,
            scope: self.scope,
            rules: self
                .rules
                .into_iter()
                .map(|own| {
                    Ok(Rule {
                        pattern: text(Field::Pattern, own.pattern)?,
                        class: own.class,
                        wanted: own.wanted,
                    })
                })
                .collect::<Result<_, E>>()?,
        })
    }

    /// 全体の値と、型ごとの値
    fn scopes(&self) -> impl Iterator<Item = Scope> {
        let rules = self.rules.iter().map(|own| own.wanted.on(&self.scope));
        [self.scope.clone()].into_iter().chain(rules)
    }

    /// どのファイルも、`reader` に送れるか。ファイルでなく登録の値で決めるので、送れないファイルが
    /// あるかは、答えからは分からない（KBP-11）
    pub fn is_open_to(&self, reader: &Reader) -> bool {
        // `index` では、取り込み元を1件とみるので、その値で決める
        let item = self.known();
        self.scopes().all(|own| match reader {
            Reader::Index => own.covers(&item),
            _ => own.ai.readable_by(reader),
        })
    }

    /// 取り込み元があることと、名前の値。送れるパスのあり得る相手には、送れる
    pub fn known(&self) -> Scope {
        let rest = self.scopes();
        rest.fold(self.scope.clone(), |sum, own| sum.loosest(&own))
    }

    /// `reader` に、取り込み元があることを示してよいか。送れるパスがあり得なければ、示さない（KBP-11）
    pub fn is_known_to(&self, reader: &Reader) -> bool {
        self.scopes().any(|own| own.ai.readable_by(reader))
    }

    /// 型の分類。重なりを除き、決まった順に並べる
    pub fn classes(&self) -> BTreeSet<Class> {
        self.rules.iter().map(|own| own.class).collect()
    }

    /// `denied` で不可のものを、全体と、すべての型で不可にする
    #[must_use]
    fn tightened(mut self, denied: &Scope) -> Self {
        for own in &mut self.rules {
            own.wanted.ai = own.wanted.ai.as_ref().map(|own| own.combine(&denied.ai));
            let external = own.wanted.external;
            own.wanted.external = external.map(|own| own.min(denied.external));
        }
        self.scope = self.scope.combine(denied);
        self
    }
}

impl Settings {
    /// 初めに当たった型。同じに見える名前には、濁点などの書き方が違っても、同じに当てる
    pub fn rule(&self, path: &str, nfc: Nfc) -> Option<&Rule> {
        let path = nfc(path);
        let mut all = self.rules.iter();
        all.find(|own| matches(&nfc(&own.pattern), &path))
    }

    /// ファイルの公開範囲。型に当たらないものは、全体の値
    pub fn scope_of(&self, path: &str, nfc: Nfc) -> Scope {
        let own = self.rule(path, nfc).map(|own| own.wanted.on(&self.scope));
        own.unwrap_or_else(|| self.scope.clone())
    }

    /// 文書の公開範囲。パスがなければ、どのファイルを含むか分からないので、最も厳しい値にする。登録に消した跡があるときも、
    /// 消えた型の厳しい値が外れないように、同じにする
    pub fn scope_at(&self, path: Option<&str>, nfc: Nfc) -> Scope {
        let path = path.filter(|_| !self.is_erased());
        path.map_or_else(|| self.denied(), |own| self.scope_of(own, nfc))
    }

    /// 索引に入れるなら、その分類
    pub fn indexed(&self, path: &str, nfc: Nfc) -> Option<Class> {
        let own = self.rule(path, nfc).filter(|_| is_markdown(path));
        own.map(|own| own.class)
    }

    /// 同じ文書から同じ索引ができるかを、比べるための文字。公開範囲は、索引に入れないので、含めない
    pub fn indexing(&self) -> String {
        let mut out = format!("{RULES_VERSION}\n");
        for own in &self.rules {
            out += &format!("{} {}\n", own.class.name(), own.pattern);
        }
        out
    }

    /// `before` から変えて、新しく不可になった分。型の並びが変われば、どのファイルの値が変わったかは
    /// 決められないので、不可の全部とする
    fn denied_since(&self, before: &Self) -> Scope {
        let patterns = |own: &Self| {
            let all = own.rules.iter().map(|own| own.pattern.clone());
            all.collect::<Vec<_>>()
        };
        if patterns(self) != patterns(before) {
            return self.denied();
        }
        let pairs = self.scopes().zip(before.scopes());
        let all: Vec<_> = pairs.map(|(now, was)| now.denied_since(&was)).collect();
        Scope::combine_all(&Scope::OPEN, &all)
    }

    /// 消した跡があるか。直すまで、この取り込み元は読まない
    pub fn is_erased(&self) -> bool {
        let rules = self.rules.iter().map(|own| &own.pattern);
        let mut all = [&self.name, &self.place, &self.branch]
            .into_iter()
            .chain(rules);
        all.any(|own| is_marked(own))
    }

    /// 全体と型にある不可のすべて
    fn denied(&self) -> Scope {
        Scope::combine_all(&Scope::OPEN, &self.scopes().collect::<Vec<_>>())
    }

    /// 書き方が正しく、秘密らしい文字列がないか
    fn check(&self, request: &Request) -> Result<(), Reject> {
        let bad = |reason: Reason, place| Reject {
            place: Some(place),
            ..reason.into()
        };
        let own = [
            ("name", &self.name, 80),
            ("place", &self.place, 1000),
            ("branch", &self.branch, 200),
        ];
        if self.name.eq_ignore_ascii_case(WMH) {
            return Err(bad(Reason::BadCollection, Place::Named("name")));
        }
        for (name, text, most) in own {
            let place = Place::Named(name);
            if !is_line(text, most) {
                return Err(bad(Reason::BadCollection, place));
            }
            if !request.secret_checked {
                secrets::text(text, |_| place)?;
            }
        }
        if self.rules.is_empty() || self.rules.len() > RULES {
            return Err(bad(Reason::RuleCount, Place::Named("rules")));
        }
        for (own, at) in self.rules.iter().zip(1..) {
            let place = Place::Nth("rules", at);
            if !is_pattern(&own.pattern) {
                return Err(bad(Reason::BadPattern, place));
            }
            if !request.secret_checked {
                secrets::text(&own.pattern, |_| place)?;
            }
        }
        Ok(())
    }
}

/// 場所と枝を、Gitで調べた結果。変更の鍵を取る前に調べるので、何を調べたかも持つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Looked {
    pub place: String,
    pub branch: String,
    /// 調べられなかったことは、送り直しに最初の返事を返した後で断る
    pub repo: Result<Repo, Reason>,
    /// 人が割り当てたIDか
    pub assigned: bool,
}

fn active<'a>(all: &'a [Collection], name: &str) -> Option<&'a Collection> {
    all.iter()
        .find(|own| own.active && own.settings.name == name)
}

/// 消した跡のある名前が、ほかと重なれば、名指しできるように、後ろに番号を付ける
pub fn told_apart(name: String, is_taken: impl Fn(&str) -> bool) -> String {
    if !is_marked(&name) || !is_taken(&name) {
        return name;
    }
    let mut all = (2_u64..).map(|n| format!("{name}{n}"));
    all.find(|own| !is_taken(own)).unwrap_or_default()
}

/// 新しい取り込み元を登録する。外したものと同じリポジトリなら、同じ行を使う
pub fn add(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    caller: &Caller,
    all: &[Collection],
    new: &Settings,
    looked: &Looked,
) -> Result<(Collection, Outcome), Reject> {
    caller.person()?;
    new.check(request)?;
    let repo = looked.repo.clone()?;
    let before = all.iter().find(|own| own.repo == repo);
    if before.is_some_and(|own| own.active) {
        return Err(Reason::AlreadyCollected.into());
    }
    if active(all, &new.name).is_some() {
        return Err(Reason::CollectionNameTaken.into());
    }
    let own = Collection {
        id: before.map_or_else(&mut *ids, |own| own.id),
        version: before.map_or(1, |own| own.version + 1),
        repo,
        assigned: looked.assigned,
        active: true,
        frozen: false,
        settings: new.clone(),
    };
    Ok(written(ids, before, own))
}

/// 変える項目。省いたものは、今のまま
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub name: Option<String>,
    pub place: Option<String>,
    pub branch: Option<String>,
    pub scope: Wanted,
    pub rules: Option<Vec<Rule>>,
}

impl Edit {
    /// `now` を変えた後
    pub fn on(&self, now: &Settings) -> Settings {
        let own = self.clone();
        let now = now.clone();
        Settings {
            name: own.name.unwrap_or(now.name),
            place: own.place.unwrap_or(now.place),
            branch: own.branch.unwrap_or(now.branch),
            scope: own.scope.on(&now.scope),
            rules: own.rules.unwrap_or(now.rules),
        }
    }
}

/// 登録を変える。場所か枝が変わるなら、調べた結果が要る
pub fn edit(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    caller: &Caller,
    all: &[Collection],
    name: &str,
    to: &Edit,
    looked: Option<&Looked>,
) -> Result<(Collection, Outcome), Reject> {
    caller.person()?;
    let now = active(all, name).ok_or(Reason::NoCollection)?;
    let new = to.on(&now.settings);
    new.check(request)?;
    if new == now.settings {
        return Err(Reason::NoChange.into());
    }
    if (&new.place, &new.branch) != (&now.settings.place, &now.settings.branch) {
        let seen = looked.filter(|own| (&own.place, &own.branch) == (&new.place, &new.branch));
        // 調べた後に、ほかの操作で変わった
        let seen = seen.ok_or(Reason::CollectionMoved)?;
        if (seen.repo.clone()?, seen.assigned) != (now.repo.clone(), now.assigned) {
            return Err(Reason::OtherRepository.into());
        }
    }
    if active(all, &new.name).is_some_and(|own| own.id != now.id) {
        return Err(Reason::CollectionNameTaken.into());
    }
    let own = Collection {
        version: now.version + 1,
        settings: new,
        ..now.clone()
    };
    Ok(written(ids, Some(now), own))
}

/// 取り外す。行は残す
pub fn remove(
    ids: &mut dyn FnMut() -> Ulid,
    caller: &Caller,
    all: &[Collection],
    name: &str,
) -> Result<(Collection, Outcome), Reject> {
    caller.person()?;
    let now = active(all, name).ok_or(Reason::NoCollection)?;
    let own = Collection {
        version: now.version + 1,
        active: false,
        ..now.clone()
    };
    Ok(written(ids, Some(now), own))
}

/// 凍結の印を付けるか、`undo` で外す。値と型は変わらない
pub fn freeze(
    ids: &mut dyn FnMut() -> Ulid,
    caller: &Caller,
    all: &[Collection],
    name: &str,
    undo: bool,
) -> Result<(Collection, Outcome), Reject> {
    caller.person()?;
    let now = active(all, name).ok_or(Reason::NoCollection)?;
    if now.frozen != undo {
        let why = match undo {
            true => Reason::NotFrozen,
            false => Reason::AlreadyFrozen,
        };
        return Err(why.into());
    }
    let own = Collection {
        version: now.version + 1,
        frozen: !undo,
        ..now.clone()
    };
    Ok(written(ids, Some(now), own))
}

/// 文章を置いてから、行を書く
fn written(
    ids: &mut dyn FnMut() -> Ulid,
    before: Option<&Collection>,
    own: Collection,
) -> (Collection, Outcome) {
    let mut outcome = Outcome::default();
    let denied = before.map(|was| own.settings.denied_since(&was.settings));
    let saved = own
        .clone()
        .placed(ids, |text| outcome.changes.push(Change::Text(text)));
    outcome.changes.push(Change::Collection {
        own: Box::new(saved),
        denied: denied.unwrap_or(Scope::OPEN),
    });
    outcome.reply_whole(Obj::collection(own.id), before.is_none());
    (own, outcome)
}

impl Collection {
    /// 文字を一つずつ `text` に渡し、代わりに文章のIDを持つ形にする
    pub fn placed(
        self,
        ids: &mut dyn FnMut() -> Ulid,
        mut text: impl FnMut(NewText),
    ) -> Collection<Ulid> {
        let obj = Obj::collection(self.id);
        let settings = self.settings.try_map(|field, body| {
            let id = ids();
            text(NewText {
                id,
                obj,
                field,
                body,
            });
            Ok::<_, core::convert::Infallible>(id)
        });
        let Ok(settings) = settings;
        Collection {
            id: self.id,
            version: self.version,
            repo: self.repo,
            assigned: self.assigned,
            active: self.active,
            frozen: self.frozen,
            settings,
        }
    }
}

impl<T> Collection<T> {
    /// 文字の持ち方だけを変える
    pub fn worded<U>(self, text: impl Fn(T) -> U) -> Collection<U> {
        let settings = self.settings.try_map(|_, own| Ok(text(own)));
        let Ok::<_, core::convert::Infallible>(settings) = settings;
        Collection {
            id: self.id,
            version: self.version,
            repo: self.repo,
            assigned: self.assigned,
            active: self.active,
            frozen: self.frozen,
            settings,
        }
    }
}

/// 控えから戻した後の、取り込み元一つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Back {
    /// 控えの行から変わるなら、足す行
    pub new: Option<Collection>,
    pub id: Ulid,
    pub name: String,
    /// 控えの後の記録に書く不可。控えの行から新しく不可になる分。今のDBが読めないか古ければ、戻す前にどこまで緩めて
    /// あったか分からないので、残る不可のすべて
    pub denied: Scope,
    /// どの型の分か分からない不可を、全体と、すべての型に当てたか。厳しすぎることがある
    pub spread: bool,
}

/// 控えの登録を、今のものに直す（`docs/detail.md` の9章）。
///
/// 今のDBにあれば、今の登録をそのまま引き継ぐ。なければ、控えの後の記録にある不可 `denied` を当てる。`old` は、今のDBが、
/// 古い写しに替わっているか。そのときは、控えと `denied` の不可も当てる
pub fn restored(
    held: &[Collection],
    current: Option<&[Collection]>,
    denied: &BTreeMap<Obj, Scope>,
    old: bool,
) -> Vec<Back> {
    let current = current.unwrap_or_default();
    let known = |own: &Collection| {
        let none = Scope::OPEN;
        denied
            .get(&Obj::collection(own.id))
            .cloned()
            .unwrap_or(none)
    };
    let mut out = Vec::new();
    let mut names = BTreeSet::new();
    let mut named = |mut own: Settings, active: bool| {
        if active {
            own.name = told_apart(own.name, |one| names.contains(one));
            names.insert(own.name.clone());
        }
        own
    };
    let current: Vec<Collection> = current
        .iter()
        .map(|own| Collection {
            settings: named(own.settings.clone(), own.active),
            ..own.clone()
        })
        .collect();
    let current = &*current;
    let now_of = |repo: &Repo| current.iter().find(|own| own.repo == *repo);
    for was in held {
        let now = now_of(&was.repo);
        let more = match now {
            None => known(was),
            Some(now) if old => {
                let held = was.settings.denied_since(&now.settings);
                held.combine(&known(was)).combine(&known(now))
            }
            Some(_) => Scope::OPEN,
        };
        let base = now.unwrap_or(was);
        let mut settings = base.settings.clone().tightened(&more);
        if now.is_none() {
            settings = named(settings, was.active);
        }
        let spread = settings.scopes().ne(base.settings.scopes());
        // 今のDBにないものの名前が、もう使われていれば、外したものとして残す
        let taken = now.is_none() && active(current, &settings.name).is_some();
        let own = Collection {
            id: was.id,
            version: was.version + 1,
            repo: was.repo.clone(),
            assigned: base.assigned,
            active: base.active && !taken,
            frozen: base.frozen,
            settings,
        };
        let same = Collection {
            version: was.version,
            ..own.clone()
        };
        out.push(Back {
            id: was.id,
            name: own.settings.name.clone(),
            denied: match now {
                Some(_) if !old => own.settings.denied_since(&was.settings),
                _ => own.settings.denied(),
            },
            spread,
            new: (same != *was).then_some(own),
        });
    }
    for now in current {
        if held.iter().any(|own| own.repo == now.repo) {
            continue;
        }
        let more = if old { known(now) } else { Scope::OPEN };
        let settings = now.settings.clone().tightened(&more);
        out.push(Back {
            id: now.id,
            name: settings.name.clone(),
            denied: if old { settings.denied() } else { Scope::OPEN },
            spread: settings != now.settings,
            new: Some(Collection {
                version: 1,
                settings,
                ..now.clone()
            }),
        });
    }
    out
}

/// 索引に入れるファイル。パスごとの、中身の照合値と分類
pub type Files = BTreeMap<String, (String, Class)>;

/// 読み直しの前と今の違い。名前を変えたものは、外して足したとみなす
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Difference {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl Difference {
    pub fn between(before: &Files, now: &Files) -> Self {
        let mut own = Self::default();
        for (path, file) in now {
            match before.get(path) {
                None => own.added.push(path.clone()),
                Some(was) if was != file => own.changed.push(path.clone()),
                Some(_) => {}
            }
        }
        let gone = before.keys().filter(|path| !now.contains_key(*path));
        own.removed = gone.cloned().collect();
        own
    }
}

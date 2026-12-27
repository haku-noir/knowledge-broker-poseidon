//! `--help` で出す、人向けの使い方。操作は、[`OPERATIONS`] と、まだ扱えない操作の一覧から並べる。

use std::ffi::OsString;
use std::fmt::Write;

use crate::args::{self, GLOBAL, long};
use crate::ops::{self, OPERATIONS, Operation, Run};
use crate::unsupported;

/// `--help` があれば、使い方。ほかの引数が誤っていても返す
pub fn asked(args: &[OsString]) -> Option<String> {
    args.iter().any(|own| own == "--help").then(|| {
        let words = words(args);
        let named = |name: &&str| {
            let mut own = words.iter();
            name.split(' ')
                .all(|part| own.next().is_some_and(|word| *word == part))
        };
        let ours = OPERATIONS.iter().find(|own| named(&own.name));
        let later = unsupported::OPERATIONS.iter().find(|own| named(own));
        match (ours, later) {
            (Some(own), _) => one(own),
            (None, Some(name)) => format!("kbp {name}\n  この版では、まだ扱えない。"),
            (None, None) => list(words.first().copied()),
        }
    })
}

/// 指定と、その値を除いた語
fn words(args: &[OsString]) -> Vec<&str> {
    let mut args = args.iter().filter_map(|own| own.to_str());
    let mut words = Vec::new();
    while let Some(own) = args.next() {
        match own.strip_prefix("--") {
            None => words.push(own),
            Some(name) if name.contains('=') || args::is_switch(name) => {}
            Some(_) => drop(args.next()),
        }
    }
    words
}

/// 操作の一覧。`group` で始まる操作があれば、それだけを並べる
fn list(group: Option<&str>) -> String {
    let within = |name: &str| name.split_once(' ').map(|own| own.0) == group;
    let names = OPERATIONS.iter().map(|own| own.name);
    let mut names = names.chain(unsupported::OPERATIONS.iter().copied());
    let narrow = group.is_some() && names.any(within);
    let shown = |name: &str| !narrow || within(name);

    let mut out = String::new();
    if let Some(version) = ops::version().text.filter(|_| !narrow) {
        out += &version;
        out += "\n\n";
    }
    out += "使い方: kbp <操作> [指定]\n\n操作:\n";
    for own in OPERATIONS.iter().filter(|own| shown(own.name)) {
        let _ = writeln!(out, "  {}\n      {}", call(own), own.about);
    }
    let later = unsupported::OPERATIONS.iter().filter(|own| shown(own));
    let later: Vec<_> = later.copied().collect();
    if !later.is_empty() {
        let _ = writeln!(out, "\nまだ扱えない操作:\n  {}", later.join("、"));
    }
    out + "\n操作ごとの指定は、kbp <操作> --help で見る。"
}

/// 呼び方の、操作の名前と、名前を付けずに渡す対象
fn call(own: &Operation) -> String {
    let target = own.target.map(|name| match own.optional {
        true => format!(" [<{}>]", explained(name).0),
        false => format!(" <{}>", explained(name).0),
    });
    let more = if own.many { "..." } else { "" };
    format!("kbp {}{}{more}", own.name, target.unwrap_or_default())
}

fn one(own: &Operation) -> String {
    let mut out = format!("使い方: {} [指定]\n\n{}\n", call(own), own.about);
    let mut section = |title: &str, names: Vec<&str>| {
        if names.is_empty() {
            return;
        }
        let _ = writeln!(out, "\n{title}:");
        for name in names {
            let (value, about) = explained(name);
            let value = match args::is_switch(&long(name)) {
                true => String::new(),
                false => format!(" <{value}>"),
            };
            let _ = writeln!(out, "  --{}{value}\n      {about}", long(name));
        }
    };
    let fields = own.texts.iter().chain(own.lists).chain(own.flags);
    section("この操作の指定", fields.copied().collect());
    let common = args::common(own).chain(GLOBAL);
    section("共通の指定", common.collect());
    let change = matches!(own.run, Run::Change(_) | Run::Restore(_));
    if change {
        out += "\n操作の項目は、--input のJSONでも渡せる。名前の `-` は `_` で書く。\n";
    }
    if !own.lists.is_empty() {
        let lists = own.lists.iter().map(|name| format!("--{}", long(name)));
        let lists: Vec<_> = lists.collect();
        let _ = writeln!(out, "重ねて渡せる指定: {}", lists.join("、"));
    }
    out.trim_end().into()
}

/// 値の呼び名と、説明。値を取らない指定では、呼び名は空
fn explained(name: &str) -> (&'static str, &'static str) {
    match name {
        // 名前を付けずに渡す対象
        "revised" => ("参照@今の版", ""),
        "proposal" => ("変更案", ""),
        "entries" => ("投入", ""),
        "marked" | "tested" => ("知識", ""),
        "words" => ("語", ""),
        "opened" => ("参照", ""),
        "changed" => ("投入か資料か知識か変更案", ""),
        "backup-id" => ("控えの番号", ""),
        // 共通
        "json" => ("", "標準出力に、JSONを一つだけ返す"),
        "space" => ("領域", "データの領域。今は main だけ"),
        "data" => ("フォルダ", "データの根元の絶対パス"),
        "as" => (
            "担当",
            "操作する人。name:<名前>、wmh:actor/<ID>、acz:thread/<ID>",
        ),
        "for" => (
            "相手",
            "読む相手。ai:<プロバイダ>、ai（初めの値）、human、index",
        ),
        "channel" => ("経路", "cli（初めの値）か screen"),
        "source" => ("参照", "発端。@<ファイル> なら、ファイルから読む"),
        "op" => (
            "操作ID",
            "途中で切れたときに、同じIDで送り直す。省くと新しく作る",
        ),
        "input" => (
            "ファイル",
            "操作の項目を、JSONで渡す。- なら、標準入力から読む",
        ),
        "dry-run" => ("", "結果だけを返し、何も保存しない"),
        "secret-checked" | "secret_checked" => ("", "鍵の形をした文字列が、秘密ではないと確かめた"),
        // 操作ごと
        "admin_name" => ("名前", "KBPだけで使うときの、自分の名前"),
        "admin" => ("担当", "WMHの管理者。automation と一緒に渡す"),
        "automation" => ("担当", "WMHを読む自動処理の担当"),
        "name" => ("名前", "担当の、KBPの中だけの名前か、取り込み元の名前"),
        "actor" => ("担当", "WMHのActor。wmh:actor/<ID>"),
        "kind" => (
            "種別",
            "担当なら person、agent、automation、消す印なら manual、scope、counter、conflict などのどれか",
        ),
        "body" => ("文", "本文"),
        "refs" => ("参照", "挙げるだけの参照"),
        "basis" => ("参照", "本文を書く元にした参照。版まで書く"),
        "ai" => ("値", "どのAIに送ってよいか。allow,codex=deny の形"),
        "external" => ("値", "外部に出してよいか。none、limited、public"),
        "class" => (
            "種類",
            "tool、skill、paper、video、audio、image、file のどれか。探すときは、design、report、document、archive も使える",
        ),
        "title" => ("題", "資料の題か、道具の名前。照合では、作業の題"),
        "purpose" => ("文", "作業の目的"),
        "scope" => ("文", "作業の範囲"),
        "text" => ("文", "作業について、ほかに照らす文"),
        "project" => ("参照", "作業の案件。今は、結果を変えない"),
        "works" => ("種類", "作業の種類。kinds で見られる記号か、日本語の名前"),
        "topics" => ("語", "対象の語か、その同義語"),
        "env" => ("文", "作業の環境。今は、結果を変えない"),
        "summary" => ("文", "用途か要点"),
        "place" => (
            "場所",
            "資料のある場所。控えから戻すときは、写した控えの絶対パス。取り込み元では、リポジトリの根元の絶対パス。写しを入れるときは、写しのフォルダの絶対パス",
        ),
        "caution" => ("文", "使うときの注意"),
        "terms" => ("文", "利用条件"),
        "version_check" => ("文", "版の確かめ方"),
        "own" => ("", "自作である"),
        "limit" => ("件数", "一度に返す件数"),
        "after" => ("位置", "続きを読む。前の返事の next を渡す"),
        "type" => (
            "種類",
            "返す変化。visibility、redacted、state を「,」でつなぐ。省くと、全部",
        ),
        "wait" => (
            "秒",
            "変化があるまで待つ秒数。3600まで。--after と一緒に渡す",
        ),
        "show_restricted" => ("", "会話の今の値を厳しくするものも、題を出す"),
        "same_version" => ("", "同じ版に結んだものだけを返す"),
        "target" => (
            "参照@版",
            "対象の知識。消すときは、投入、資料、知識、変更案の版。写しなら、#line= で記録を絞れる",
        ),
        "match" => (
            "-",
            "消す文字列を、標準入力から読む。引数に書くと、命令の履歴に残る",
        ),
        "count" => (
            "件数",
            "--dry-run で見た count の合計。短い文字列を消すときに要る",
        ),
        "action" => ("種類", "new、revise、link、retire、scope、words のどれか"),
        "state" => ("状態", "この状態のものだけを返す"),
        "file" => (
            "ファイル",
            "変更案を書いたMarkdown。書ける項目は、proposal template で見られる。対象の語の同義語は、words に書く。外すときと、作業の種類を拾う語は、種類を words にする",
        ),
        "reason" => ("文", "理由"),
        "expect" => ("更新番号", "見ていた変更案の rev。変わっていれば断る"),
        "decided_by" => (
            "担当",
            "答えた人の判断を、代わりに記録する。--source に、その発言を示す参照を付ける。自分を書けば、本人の判断になる。公開範囲を緩める変更案の採用と、「元に戻す」変更案の採否は、記録できない",
        ),
        "note" => ("文", "採用するときの一言か、根拠に付ける補足"),
        "accept" => (
            "",
            "出した変更案を、その場で採用する。採用できなければ、出しもしない",
        ),
        "ref" => ("参照", "根拠の指す先。版まで書く"),
        "role" => ("役割", "由来、裏付け、反例、事例、適用結果 のどれか"),
        "depth" => (
            "深さ",
            "照合の深さ。原文と照合、二次資料、要約だけ、未照合 のどれか",
        ),
        "show" => ("文", "その知識が出るべき作業の題。1行、240字まで"),
        "hide" => ("文", "その知識が出るべきでない作業の題。1行、240字まで"),
        "excerpt" => ("文", "指す先からの抜粋。行を指せば、省いても写す"),
        "to" => ("場所", "書き出すファイルか、控えを写すフォルダの絶対パス"),
        "backup" => ("控えの番号", "戻す控え"),
        "accept_loss" => ("", "当て直せないものが元に戻ることを、承知する"),
        "collection" => ("取り込み元の名前", "この取り込み元の文書だけを探す"),
        "in" => (
            "欄",
            "探す欄。knowledge、documents、past を「,」でつなぐ。省くと、全部",
        ),
        "all" => (
            "",
            "探すときは、置き換え済みと廃止の知識も返す。開くときは、一度に返す量の上限を付けない",
        ),
        "level" => ("段", "1から5まで。省くと2"),
        "undo" => ("", "凍結の印を外す"),
        "rebuild" => ("", "変わっていないものも含めて、全部を読み直す"),
        "branch" => ("枝", "読む枝。登録で省くと main"),
        "repo_id" => (
            "ID",
            "初めのコミットからリポジトリIDを決められないときに、割り当てる。英小文字、数字、-、_、. の64文字まで",
        ),
        _ => ("", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 操作か指定を足したら、説明も足す
    #[test]
    fn everything_is_explained() {
        for own in OPERATIONS {
            assert!(!own.about.is_empty(), "{}", own.name);
            let fields = own.texts.iter().chain(own.lists).chain(own.flags);
            for name in fields.copied().chain(args::common(own)).chain(GLOBAL) {
                let (value, about) = explained(name);
                assert!(!about.is_empty(), "{name}");
                assert_eq!(value.is_empty(), args::is_switch(&long(name)), "{name}");
            }
            assert!(own.target.is_none_or(|name| !explained(name).0.is_empty()));
        }
    }
}

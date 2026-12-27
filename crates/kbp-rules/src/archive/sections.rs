//! 写しの節の分け方と、節を示す文（`docs/detail.md` の7章「読む」）。

use alloc::string::String;
use alloc::vec::Vec;

use super::{AD_FROM, Record, Unquote, WP_KIND, breaks, read};
use crate::ids::Time;
use crate::reading::MOST;
use crate::redact::is_marked;

/// 写しの一つの節
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// ファイルの行。初めの記録の印の行から、終わりの記録の後の空行まで
    pub lines: (u64, u64),
    /// 節を示す文。記録ごとに、話し手か種類を付ける
    pub text: String,
    /// 話し手と種類を除いた本文。語を探すときは、これを見る
    pub bodies: String,
    /// この節で始まる記録の印
    pub marks: Vec<Mark>,
}

/// 旧い参照を引くための、記録の印
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// 番号（`ad` の `seq`）か、ID（`wp` の `id`）
    pub key: String,
    /// 記録の印の行から、後の空行まで
    pub lines: (u64, u64),
    /// 実行の記録にある、報告の参照
    pub report: Option<String>,
}

/// 目次に出す、節の初めの記録の、始めの一文。120字まで
pub fn opening(bodies: &str) -> String {
    let mut lines = bodies.split('\n').map(str::trim);
    let line = lines.find(|own| !own.is_empty()).unwrap_or_default();
    let end = line
        .char_indices()
        .find(|own| matches!(own.1, '。' | '！' | '？'));
    let line = &line[..end.map_or(line.len(), |(at, own)| at + own.len_utf8())];
    let line: String = line
        .chars()
        .map(|own| if breaks(own) { ' ' } else { own })
        .collect();
    match line.chars().count() {
        0 => String::from("（本文なし）"),
        1..=120 => line,
        _ => line.chars().take(119).chain(['…']).collect(),
    }
}

/// `from` から `to` の行に少しでもかかる記録を、丸ごと。返すのは、行の範囲と、節を示す文。かかる記録がなければ
/// `None`
pub fn records_at(
    text: &str,
    unquote: Unquote,
    (from, to): (u64, u64),
) -> Option<((u64, u64), String)> {
    let records = read(text, unquote).ok()?.records;
    let hit = records
        .iter()
        .filter(|own| lines(own).0 <= to && lines(own).1 >= from);
    let mut found: Option<((u64, u64), String)> = None;
    for own in hit {
        let (lines, shown) = (lines(own), label(own) + &own.body() + "\n");
        match &mut found {
            Some(all) => {
                all.0.1 = lines.1;
                all.1 += &shown;
            }
            None => found = Some((lines, shown)),
        }
    }
    found
}

/// ファイルと同じ行の番号で、記録の本文だけを残した文。引用と抜粋は、これと照らす
pub fn bodies_by_line(text: &str, unquote: Unquote) -> Option<String> {
    let records = read(text, unquote).ok()?.records;
    let mut all = alloc::vec![""; text.split_terminator('\n').count()];
    for own in &records {
        for (line, at) in own.lines().zip(own.start..=own.end) {
            all[at - 1] = line;
        }
    }
    Some(all.join("\n") + "\n")
}

fn lines(own: &Record) -> (u64, u64) {
    (own.start as u64 - 1, own.end as u64 + 1)
}

fn field<'a>(own: &'a Record, name: &str) -> &'a str {
    own.fields.get(name).map_or("", String::as_str)
}

/// 話し手か種類の呼び名を、`［利用者］` のように
fn label(own: &Record) -> String {
    let (names, given): (&[(&str, &str)], _) = match own.product {
        "ad" => (&AD_FROM, field(own, "from")),
        _ => (&WP_KIND, field(own, "kind")),
    };
    let found = names.iter().find(|one| one.0 == given);
    alloc::format!("［{}］", found.map_or("", |one| one.1))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sections {
    pub all: Vec<Section>,
    /// 最後の記録の日時
    pub last_at: Time,
}

/// 調べて通ったファイルを、節に分ける。読めなければ `None`
pub fn sections(text: &str, unquote: Unquote) -> Option<Sections> {
    let records = read(text, unquote).ok()?.records;
    let last_at = time(records.last()?.fields.get("at")?)?;
    let mut all: Vec<Section> = Vec::new();
    for own in &records {
        add(&mut all, own);
    }
    Some(Sections { all, last_at })
}

/// 記録を一つ足す。会話では、利用者の発言か問いへの回答で、節を改める。作業の記録では、記録ごと
fn add(all: &mut Vec<Section>, own: &Record) {
    let ad = own.product == "ad";
    let lines = lines(own);
    let mark = Mark {
        key: field(own, if ad { "seq" } else { "id" }).into(),
        lines,
        // 消した跡は、参照ではない。写しの記録を返す
        report: own
            .fields
            .get("report")
            .filter(|own| !is_marked(own))
            .cloned(),
    };
    let mut text = label(own);
    let size = text.len() + own.lines().map(|line| line.len() + 1).sum::<usize>();
    let begins = !ad || matches!(field(own, "from"), "user" | "answer");
    if size <= MOST {
        let body = own.body() + "\n";
        match all.last_mut() {
            Some(last) if !begins && last.text.len() + size <= MOST => {
                last.lines.1 = lines.1;
                last.text += &text;
                last.text += &body;
                last.bodies += &body;
                last.marks.push(mark);
            }
            _ => all.push(Section {
                lines,
                text: text + &body,
                bodies: body,
                marks: Vec::from([mark]),
            }),
        }
        return;
    }
    // 1つの記録だけで超えるので、行の切れ目で分ける。1行で超えるものは、その行だけの節にする
    let (mut bodies, mut from, mut marks) = (String::new(), lines.0, Vec::from([mark]));
    let mut filled = false;
    for (line, at) in own.lines().zip(own.start as u64..) {
        if filled && text.len() + line.len() + 1 > MOST {
            all.push(Section {
                lines: (from, at - 1),
                text: core::mem::take(&mut text),
                bodies: core::mem::take(&mut bodies),
                marks: core::mem::take(&mut marks),
            });
            from = at;
        }
        for to in [&mut text, &mut bodies] {
            to.push_str(line);
            to.push('\n');
        }
        filled = true;
    }
    all.push(Section {
        lines: (from, lines.1),
        text,
        bodies,
        marks,
    });
}

/// 時刻（`2030-04-01T09:00:00.000Z` の形）
pub fn time(own: &str) -> Option<Time> {
    let number = |from: usize, to: usize| own.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute) = (number(11, 13)?, number(14, 16)?);
    let (second, millis) = (number(17, 19)?, number(20, 23)?);
    // 3月から数える暦で、1970年1月1日からの日数にする
    let year = if month <= 2 { year - 1 } else { year };
    let within = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year.div_euclid(400) * 146_097 + within * 365 + within / 4 - within / 100
        + day_of_year
        - 719_468;
    let all = ((days * 24 + hour) * 60 + minute) * 60 + second;
    u64::try_from(all * 1000 + millis).ok().map(Time)
}

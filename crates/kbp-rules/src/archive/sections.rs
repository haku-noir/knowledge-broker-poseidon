//! 写しの節の分け方と、節を示す文（`docs/detail.md` の7章「読む」）。

use alloc::string::String;
use alloc::vec::Vec;

use super::{AD_FROM, Record, Unquote, WP_KIND, read};
use crate::ids::Time;
use crate::reading::MOST;

/// 写しの一つの節
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// ファイルの行。初めの記録の印の行から、終わりの記録の後の空行まで
    pub lines: (u64, u64),
    /// 節を示す文。記録ごとに、話し手か種類を付ける
    pub text: String,
    /// 話し手と種類を除いた本文。語を探すときは、これを見る
    pub bodies: String,
    /// この節で始まる記録の、番号（`ad` の `seq`）か、ID（`wp` の `id`）
    pub marks: Vec<String>,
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
    let field = |name: &str| own.fields.get(name).map_or("", String::as_str);
    let ad = own.product == "ad";
    let (names, given): (&[(&str, &str)], _) = match ad {
        true => (&AD_FROM, field("from")),
        false => (&WP_KIND, field("kind")),
    };
    let label = names
        .iter()
        .find(|one| one.0 == given)
        .map_or("", |one| one.1);
    let key = String::from(field(if ad { "seq" } else { "id" }));
    let lines = (own.start as u64 - 1, own.end as u64 + 1);
    let mut text = alloc::format!("［{label}］");
    let head = text.len();
    let size = head + own.lines().map(|line| line.len() + 1).sum::<usize>();
    let begins = !ad || matches!(given, "user" | "answer");
    if size <= MOST {
        let body = own.body() + "\n";
        match all.last_mut() {
            Some(last) if !begins && last.text.len() + size <= MOST => {
                last.lines.1 = lines.1;
                last.text += &text;
                last.text += &body;
                last.bodies += &body;
                last.marks.push(key);
            }
            _ => all.push(Section {
                lines,
                text: text + &body,
                bodies: body,
                marks: Vec::from([key]),
            }),
        }
        return;
    }
    // 1つの記録だけで超えるので、行の切れ目で分ける。1行で超えるものは、その行だけの節にする
    let (mut bodies, mut from, mut marks) = (String::new(), lines.0, Vec::from([key]));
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

/// 印の時刻（`2030-04-01T09:00:00.000Z` の形）
fn time(own: &str) -> Option<Time> {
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

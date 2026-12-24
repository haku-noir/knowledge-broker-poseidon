//! 二つの文章の、行ごとの差。

use std::fmt::Write;

/// 比べる行の組の上限。超えれば、始まりと終わりの同じ行だけを除く。とても長い文章でも、すぐに返すため
const PAIRS: usize = 1_000_000;

/// 差を、`@@ -前 +後 @@`、消す行、足す行の順に書く。前後の同じ行は付けない
pub fn unified(old: &str, new: &str) -> String {
    let [old, new]: [Vec<&str>; 2] = [old, new].map(|own| own.split('\n').collect());
    let same = |(a, b): &(&&str, &&str)| a == b;
    let head = old.iter().zip(&new).take_while(same).count();
    let tails = old[head..].iter().rev().zip(new[head..].iter().rev());
    let tail = tails.take_while(same).count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);

    let span = |from: usize, to: usize| match to - from {
        0 => format!("{},0", from + head),
        1 => format!("{}", from + head + 1),
        size => format!("{},{size}", from + head + 1),
    };
    let (mut out, mut at, mut to) = (String::new(), 0, 0);
    let ends = [(a.len(), b.len())];
    for (next, other) in kept(a, b).into_iter().chain(ends) {
        if (at, to) != (next, other) {
            let _ = writeln!(out, "@@ -{} +{} @@", span(at, next), span(to, other));
            for (mark, own) in [('-', &a[at..next]), ('+', &b[to..other])] {
                own.iter().for_each(|own| _ = writeln!(out, "{mark}{own}"));
            }
        }
        (at, to) = (next + 1, other + 1);
    }
    out
}

/// 残す行の、前と後の番号の組。同じ行を、最も多く残す
fn kept(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let mut all = Vec::new();
    if a.len().saturating_mul(b.len()) > PAIRS {
        return all;
    }
    // それぞれの行から後ろに、残せる数
    let width = b.len() + 1;
    let mut most = vec![0_u32; (a.len() + 1) * width];
    for at in (0..a.len()).rev() {
        for to in (0..b.len()).rev() {
            most[at * width + to] = match a[at] == b[to] {
                true => most[(at + 1) * width + to + 1] + 1,
                false => most[(at + 1) * width + to].max(most[at * width + to + 1]),
            };
        }
    }
    let (mut at, mut to) = (0, 0);
    while at < a.len() && to < b.len() {
        if a[at] == b[to] {
            all.push((at, to));
            (at, to) = (at + 1, to + 1);
        } else if most[(at + 1) * width + to] >= most[at * width + to + 1] {
            at += 1;
        } else {
            to += 1;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// 差を、前の文章に当てる
    fn applied(old: &str, diff: &str) -> String {
        let old: Vec<&str> = old.split('\n').collect();
        let (mut out, mut at) = (Vec::new(), 0);
        for line in diff.split_terminator('\n') {
            if let Some(head) = line.strip_prefix("@@ -") {
                let span = head.split(' ').next().unwrap();
                let (from, size) = span.split_once(',').unwrap_or((span, "1"));
                let from: usize = from.parse().unwrap();
                let next = from - usize::from(size != "0");
                out.extend(&old[at..next]);
                at = next;
            } else if let Some(own) = line.strip_prefix('-') {
                assert_eq!(old[at], own);
                at += 1;
            } else {
                out.push(line.strip_prefix('+').unwrap());
            }
        }
        out.extend(&old[at..]);
        out.join("\n")
    }

    /// 差を当てると、いつも後の文章になる。同じ行は、差に出さない
    #[test]
    fn a_difference_leads_from_the_old_text_to_the_new() {
        for (old, new, diff) in [
            ("一\n二\n三", "一\n四\n三", "@@ -2 +2 @@\n-二\n+四\n"),
            (
                "一\n三",
                "一\n二\n三\n",
                "@@ -1,0 +2 @@\n+二\n@@ -2,0 +4 @@\n+\n",
            ),
            ("一\n二\n三", "三", "@@ -1,2 +0,0 @@\n-一\n-二\n"),
            ("一", "一", ""),
        ] {
            assert_eq!(unified(old, new), diff);
        }
        let mut seed = 5_u64;
        let mut text = || {
            let mut line = || {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                ["あ", "い", "-う", ""][(seed >> 40) as usize % 4]
            };
            (0..9).map(|_| line()).collect::<Vec<_>>().join("\n")
        };
        for _ in 0..500 {
            let (old, new) = (text(), text());
            let diff = unified(&old, &new);
            assert_eq!(applied(&old, &diff), new, "{diff}");
        }
    }

    /// 32KBの本文の、どの形でも、1秒かからない
    #[test]
    fn a_long_text_is_compared_at_once() {
        const SIZE: usize = 32 * 1024;
        let lines = |count: usize, mark: &str| {
            let own = (0..count).map(|at| format!("{mark}{at}"));
            own.collect::<Vec<_>>().join("\n")
        };
        let long = |mark: &str| format!("一\n{}\n二", mark.repeat(SIZE));
        for (old, new) in [
            (lines(1000, "a"), lines(1000, "b")),
            (lines(5000, "a"), lines(5000, "b")),
            ("\n".repeat(SIZE), "a\n".repeat(SIZE / 2)),
            ("a\nb\n".repeat(SIZE / 4), "b\na\n".repeat(SIZE / 4)),
            (long("a"), long("b")),
            (lines(5000, "a"), String::new()),
        ] {
            let start = Instant::now();
            let diff = unified(&old, &new);
            assert!(start.elapsed() < Duration::from_secs(1));
            assert_eq!(applied(&old, &diff), new);
        }
    }
}

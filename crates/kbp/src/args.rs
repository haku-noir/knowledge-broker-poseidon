//! 引数の解釈。

use std::ffi::{OsStr, OsString};

use clap::error::{ContextKind, ContextValue};
use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::ops::{OPERATIONS, Operation, Run};
use crate::refusal::Refusal;
use crate::reply::SPACE;
use crate::unsupported;

/// どの操作の前後にも書ける指定
pub const GLOBAL: [&str; 2] = ["json", "space"];
/// 読む操作の指定
const READ: [&str; 3] = ["data", "as", "for"];
/// 値を取る、変更の操作の指定
const CHANGE: [&str; 7] = ["data", "as", "for", "channel", "source", "op", "input"];
/// 値を取らない、変更の操作の指定
const DRY_RUN: &str = "dry-run";
pub const SECRET_CHECKED: &str = "secret-checked";
/// 判断した人の、項目の名前
pub const DECIDED_BY: &str = "decided_by";

/// 解釈した引数
pub struct Args {
    pub operation: &'static Operation,
    own: ArgMatches,
}

impl Args {
    pub fn parse(args: &[OsString]) -> Result<Self, Refusal> {
        // `--` の後ろは指定として読まれないので、受け付けない
        if args.iter().any(|a| a == "--") {
            return Err(Refusal::invalid("`--` は使えない"));
        }
        // 操作名の前後に分けて重ねた指定は、clap では後の値が勝つので、ここで断る
        for name in GLOBAL {
            if args.iter().filter(|a| is_option(a, name)).count() > 1 {
                return Err(Refusal::invalid(format!(
                    "同じ指定が重なっている: --{name}"
                )));
            }
        }
        let own = command().try_get_matches_from(args).map_err(bad_usage)?;
        let (mut words, mut at) = (Vec::new(), own);
        while let Some((word, below)) = at.remove_subcommand() {
            words.push(word);
            // 知らない操作では、続きの語が、名前のない引数に入る
            if let Ok(Some(rest)) = below.try_get_many::<OsString>("") {
                words.extend(rest.filter_map(|own| own.to_str().map(Into::into)));
                break;
            }
            at = below;
        }
        let name = words.join(" ");
        match OPERATIONS.iter().find(|own| own.name == name) {
            Some(operation) => Ok(Self { operation, own: at }),
            None if words.is_empty() => Err(Refusal::invalid("操作を指定する")),
            None => Err(unsupported::operation(&words)),
        }
    }

    /// 指定の値。その操作にない指定も `None`
    pub fn value(&self, name: &str) -> Option<&str> {
        let found = self.own.try_get_one::<String>(name).ok().flatten();
        found.map(String::as_str)
    }

    /// 重ねて渡せる指定か、名前を付けずに渡す対象の、値の並び
    pub fn values(&self, name: &str) -> Vec<String> {
        let found = self.own.try_get_many::<String>(name).ok().flatten();
        found.into_iter().flatten().cloned().collect()
    }

    pub fn has(&self, name: &str) -> bool {
        matches!(self.own.try_get_one::<bool>(name), Ok(Some(true)))
    }

    pub fn dry_run(&self) -> bool {
        self.has(DRY_RUN)
    }

    /// 指定の値を読む。形が違えば断る
    pub fn read<T>(
        &self,
        name: &str,
        read: impl FnOnce(&str) -> Option<T>,
    ) -> Result<Option<T>, Refusal> {
        let bad = || Refusal::invalid(format!("指定の値の形が違う: --{name}"));
        let value = self.value(name);
        value.map(|own| read(own).ok_or_else(bad)).transpose()
    }
}

/// 領域が `main` と決まるか。引数の解釈に失敗したときにも使うので、書かれたままの引数を見る
pub fn names_our_space(args: &[OsString]) -> bool {
    let named = args.iter().enumerate().filter_map(|(at, own)| {
        match own.as_encoded_bytes().strip_prefix(b"--space")? {
            b"" => Some(args.get(at + 1).map(|own| own.as_encoded_bytes())),
            [b'=', own @ ..] => Some(Some(own)),
            _ => None,
        }
    });
    let mut named = named.peekable();
    match named.peek() {
        Some(_) => named.all(|own| own == Some(SPACE.as_bytes())),
        None => std::env::var_os("KBP_SPACE").is_none_or(|own| own == SPACE),
    }
}

/// 引数が、指定 `--name` か `--name=値` の形か
fn is_option(arg: &OsStr, name: &str) -> bool {
    let own = arg.to_str().and_then(|own| own.strip_prefix("--"));
    own.is_some_and(|own| own.split('=').next() == Some(name))
}

fn command() -> Command {
    let base = |name: &'static str| {
        Command::new(name)
            .disable_help_flag(true)
            .disable_help_subcommand(true)
            // 知らない操作は、指定の誤りと分けて `unsupported` にする
            .allow_external_subcommands(true)
    };
    let mut root = base("kbp")
        .no_binary_name(true)
        .arg(switch("json").global(true));
    root = root.arg(Arg::new("space").long("space").global(true));
    for operation in OPERATIONS {
        root = match operation.name.split_once(' ') {
            None => root.subcommand(leaf(operation.name, operation)),
            Some((group, name)) => {
                if root.find_subcommand(group).is_none() {
                    root = root.subcommand(base(group));
                }
                root.mut_subcommand(group, |own| own.subcommand(leaf(name, operation)))
            }
        };
    }
    root
}

/// 操作によらない指定。どの操作にもあるもの（[`GLOBAL`]）は除く
pub fn common(operation: &Operation) -> impl Iterator<Item = &'static str> + use<> {
    let (options, switches): (&[&str], &[&str]) = match operation.run {
        Run::Version => (&[], &[]),
        Run::Read(_) => (&READ, &[]),
        Run::Change(_) | Run::Restore(_) => (&CHANGE, &[DRY_RUN, SECRET_CHECKED]),
    };
    options.iter().chain(switches).copied()
}

/// 値を取らない指定か。`name` は、書かれたままの名前
pub fn is_switch(name: &str) -> bool {
    let mut flags = OPERATIONS.iter().flat_map(|own| own.flags);
    ["json", "help", DRY_RUN, SECRET_CHECKED].contains(&name) || flags.any(|own| long(own) == name)
}

fn switch(name: &'static str) -> Arg {
    Arg::new(name).long(name).action(ArgAction::SetTrue)
}

fn leaf(name: &'static str, operation: &Operation) -> Command {
    let own = Command::new(name).disable_help_flag(true);
    let own = own.args(common(operation).map(|name| match is_switch(name) {
        true => switch(name),
        false => Arg::new(name).long(name),
    }));
    let texts = operation.texts.iter();
    let own = own.args(texts.map(|name| Arg::new(*name).long(long(name))));
    let lists = operation.lists.iter();
    let own = own.args(lists.map(|name| {
        let own = Arg::new(*name).long(long(name));
        own.action(ArgAction::Append)
    }));
    let own = own.args(
        operation
            .flags
            .iter()
            .map(|name| switch(name).long(long(name))),
    );
    let alone = operation
        .alone
        .then(|| Arg::new(DECIDED_BY).long(long(DECIDED_BY)));
    let own = own.args(alone);
    own.args(operation.target.map(|name| {
        let most = if operation.many { usize::MAX } else { 1 };
        let own = Arg::new(name).required(!operation.optional);
        own.num_args(1..=most)
    }))
}

/// 項目の名前を、指定の名前にする
pub fn long(name: &str) -> String {
    name.replace('_', "-")
}

/// clap が返す指定の名前は、渡された値のことがある。知っている名前だけを文に出す（KBP-11）
fn bad_usage(error: clap::Error) -> Refusal {
    let fields = OPERATIONS
        .iter()
        .flat_map(|own| own.texts.iter().chain(own.flags).chain(own.lists));
    let all = GLOBAL
        .iter()
        .chain(&CHANGE)
        .chain([&DRY_RUN, &SECRET_CHECKED])
        .chain(fields);
    let mut all = all.map(|name| format!("--{}", long(name)));
    let known = match error.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(arg)) => {
            let head = arg.split([' ', '=', '[']).next();
            all.find(|name| head == Some(name))
        }
        _ => None,
    };
    Refusal::invalid(match known {
        Some(name) => format!("指定の書き方が合わない: {name}"),
        None => "指定の書き方が合わない".into(),
    })
}

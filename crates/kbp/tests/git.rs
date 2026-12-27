//! Gitの読み取り。架空のリポジトリを一時フォルダに作り、読めるもの、入れない訳、IDの決め方、囲いを確かめる。

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use common::Place;
use kbp::git::*;
use kbp_rules::ids::Time;
use kbp_store::Settings;

const WAIT: Duration = Duration::from_secs(60);

/// リポジトリを作る側の `git`。利用者の設定は使わない
fn command(folder: &Path, args: &[&str]) -> Command {
    let mut own = Command::new("git");
    own.arg("-C").arg(folder).args(args);
    own.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    own
}

fn git(folder: &Path, args: &[&str]) -> String {
    let out = command(folder, args).output().unwrap();
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {told}");
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}

/// `fast-import` に渡す、一つのコミット。枝の2つ目からは、前のコミットが親になる
fn commit(branch: &str, from: &[&str], files: &[(&str, &str, &[u8])]) -> Vec<u8> {
    let who = "架空 <a@example.invalid> 1900000000 +0900";
    let mut own = format!("commit refs/heads/{branch}\ncommitter {who}\ndata 0\n");
    for (at, from) in from.iter().enumerate() {
        let word = if at == 0 { "from" } else { "merge" };
        own += &format!("{word} refs/heads/{from}\n");
    }
    let mut own = own.into_bytes();
    for (mode, path, body) in files {
        let is_link = *mode == "160000";
        let data = if is_link {
            str::from_utf8(body).unwrap()
        } else {
            "inline"
        };
        own.extend(format!("M {mode} {data} {path}\n").bytes());
        if !is_link {
            own.extend(format!("data {}\n", body.len()).bytes());
            own.extend(*body);
            own.push(b'\n');
        }
    }
    own
}

/// コミットを入れたリポジトリ。作業フォルダには、何も取り出さない
fn repository(place: &Place, name: &str, commits: &[Vec<u8>]) -> PathBuf {
    let folder = place.dir.join(name);
    git(&place.dir, &["init", "-q", "-b", "main", name]);
    // Windowsで使えない名前も入れる
    let args = ["-c", "core.protectNTFS=false", "fast-import", "--quiet"];
    let input = place.dir.join("input");
    fs::write(&input, commits.concat()).unwrap();
    let mut import = command(&folder, &args);
    let done = import.stdin(fs::File::open(&input).unwrap()).status();
    assert!(done.unwrap().success());
    folder
}

fn simple(place: &Place, name: &str) -> PathBuf {
    let one = commit("main", &[], &[("100644", "a.md", b"# one\n")]);
    let two = commit("main", &[], &[("100644", "docs/b.md", b"# two\n")]);
    repository(place, name, &[one, two])
}

fn open(folder: &Path) -> Result<Git, Unread> {
    Git::open(&Settings::default(), folder, WAIT)
}

fn url(folder: &Path) -> String {
    let path = folder.to_str().unwrap().replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/'))
}

fn id(folder: &Path, branch: &str) -> Result<Oid, Unread> {
    let own = open(folder)?;
    own.repository(&own.tip(branch)?.commit)
}

/// 名前と、中身か、入れない訳
fn contents(folder: &Path, branch: &str) -> Vec<(String, Result<String, Skipped>)> {
    let own = open(folder).unwrap();
    let files = own.files(&own.tip(branch).unwrap().commit).unwrap();
    let texts = own.read(&files).unwrap();
    assert_eq!(files.len(), texts.len());
    let names = files.iter().map(|own| own.name().into_owned());
    names.zip(texts).collect()
}

#[test]
fn every_file_is_read_as_committed_or_told_why_not() {
    let place = Place::new();
    let limit = usize::try_from(LARGEST_FILE).unwrap();
    let (full, over) = (vec![b'a'; limit], vec![b'a'; limit + 1]);
    let submodule = "1".repeat(40);
    #[rustfmt::skip]
    let files: [(&str, &str, &[u8]); 13] = [
        ("100644", "crlf.md", b"a\r\nb\n"),
        ("100644", ".gitattributes", b"* text eol=crlf ident\n"),
        ("100644", "empty.md", b""),
        ("100755", "\"-a b.md\"", "\u{feff}# $Id$ 🎉\n".as_bytes()),
        ("100644", "\"\\346\\227\\245/\\n\\t\\\".md\"", b"odd\n"),
        ("100644", "full.md", &full),
        ("100644", "over.md", &over),
        ("100644", "bytes.md", b"\xff\xfe#\0"),
        ("100644", "same.md", b"odd\n"),
        ("100644", "\"x\\377.md\"", b"name"),
        ("120000", "link.md", b"crlf.md"),
        ("160000", "module", submodule.as_bytes()),
        ("100644", "missing 1.md", b" missing\n"),
    ];
    let folder = repository(&place, "own", &[commit("main", &[], &files)]);
    git(&folder, &["config", "core.autocrlf", "true"]);
    let mut all: BTreeMap<_, _> = contents(&folder, "main").into_iter().collect();
    assert_eq!(all.len(), files.len());
    assert_eq!(all.remove("full.md").unwrap().unwrap().len(), limit);
    #[rustfmt::skip]
    let expected = [
        ("crlf.md", Ok("a\r\nb\n")),
        (".gitattributes", Ok("* text eol=crlf ident\n")),
        ("empty.md", Ok("")),
        ("-a b.md", Ok("\u{feff}# $Id$ 🎉\n")),
        ("日/\n\t\".md", Ok("odd\n")),
        ("over.md", Err(Skipped::TooLarge)),
        ("bytes.md", Err(Skipped::NotText)),
        ("same.md", Ok("odd\n")),
        ("x\u{fffd}.md", Err(Skipped::BadName)),
        ("link.md", Err(Skipped::Link)),
        ("module", Err(Skipped::Submodule)),
        ("missing 1.md", Ok(" missing\n")),
    ];
    let expected = expected.map(|(name, own)| (name.to_owned(), own.map(String::from)));
    assert_eq!(all, BTreeMap::from(expected));

    // 照合値、大きさ、種類
    let own = open(&folder).unwrap();
    let files = own.files(&own.tip("main").unwrap().commit).unwrap();
    let find = |name| files.iter().find(|own| own.path() == Some(name)).unwrap();
    assert_eq!(find("same.md").id, find("日/\n\t\".md").id);
    assert_eq!(
        (find("same.md").size, find("same.md").kind),
        (Some(4), Kind::File)
    );
    assert_eq!(
        (find("module").size, find("module").kind),
        (None, Kind::Submodule)
    );
    assert_eq!(own.read(&[]).unwrap(), []);
}

#[test]
fn a_branch_is_found_only_by_its_whole_name() {
    let place = Place::new();
    let names = ["main", "-x", "--all", "枝/一"];
    let all = names.map(|own| commit(own, &[], &[("100644", "a", own.as_bytes())]));
    let folder = repository(&place, "own", &all);
    git(&folder, &["tag", "tagged", "main"]);
    let format = "--format=%(objectname) %(refname:lstrip=2)";
    let told = git(&folder, &["for-each-ref", format, "refs/heads"]);
    let own = open(&folder).unwrap();
    for name in names {
        let tip = own.tip(name).unwrap();
        let line = format!("{} {name}", tip.commit.as_str());
        assert!(told.lines().any(|own| own == line), "{told}");
        assert_eq!(tip.at, Some(Time(1_900_000_000_000)));
    }
    for name in [
        "",
        "*",
        "mai",
        "枝",
        "tagged",
        "refs/heads/main",
        "main\n",
        "main^",
        "ma\0in",
    ] {
        assert_eq!(own.tip(name), Err(Unread::NoBranch), "{name:?}");
    }
}

/// `PATH` の `git` と、あれば、Git for Windows の中継ぎ（`cmd/git.exe`）
fn programs() -> Vec<PathBuf> {
    let file = format!("git{}", std::env::consts::EXE_SUFFIX);
    let paths = std::env::var_os("PATH").unwrap();
    let found = std::env::split_paths(&paths).map(|own| own.join(&file));
    let found: Vec<_> = found.filter(|own| own.is_file()).collect();
    let beside = |own: &PathBuf| Some(own.ancestors().nth(3)?.join("cmd").join(&file));
    let beside = found.iter().filter_map(beside).filter(|own| own.is_file());
    let mut all = vec![found[0].clone()];
    all.extend(beside.take(1));
    all
}

/// 一度の起動の確かめで「そのまま」（`open_unless` の `None`）になるのは、`open` と `tip` が同じコミットを返すときだけ
#[test]
fn one_call_says_unmoved_only_where_two_calls_agree() {
    let place = Place::new();
    // 枝の名前に使える記号を含む
    let real = [
        "main", "side", "dup", "-x", "--all", "枝/一", "a{b}", "x@y", "#1", "50%", "(d+e=f)", "!g]",
    ];
    let all = real.map(|own| commit(own, &[], &[("100644", "a", own.as_bytes())]));
    let folder = repository(&place, "own", &all);
    git(
        &folder,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/main"],
    );
    // 枝と同じ名前のタグと、枝のない名前のタグ
    for tag in ["side", "only", "refs/heads/dup", "refs/heads/ghost"] {
        git(&folder, &["tag", tag, "main"]);
    }
    let not = [
        "alias",
        "only",
        "ghost",
        "Main",
        "SIDE",
        "mai",
        "枝",
        "",
        "*",
        "mai*",
        "mai?",
        "mai[n]",
        "ma\\in",
        "ma in",
        "main ",
        "main^",
        "main~0",
        "main^{commit}",
        "main:a",
        "main@{0}",
        "main@{upstream}",
        "main..main",
        "main...side",
        "heads/main",
        "refs/heads/main",
        "main/",
        "main\n",
        "ma\0in",
    ];
    let main = git(&folder, &["rev-parse", "main"]);
    let unmoved = |program: &Path, folder: &Path, name: &str, commit: &str| {
        let settings = Settings {
            git: Some(program.into()),
            ..Settings::default()
        };
        let found = Git::open_unless(&settings, folder, WAIT, Some((name, commit)));
        found.map(|own| own.is_none())
    };
    let programs = programs();
    let check = || {
        std::thread::scope(|scope| {
            for name in real.iter().chain(&not) {
                let (folder, main, programs) = (&folder, &main, &programs);
                scope.spawn(move || {
                    // 名前をゆるく読むと着くコミットを尋ねる。違うものに当たる間違いが、出るようにする
                    let loose = format!("refs/heads/{name}^{{commit}}");
                    let loose = command(folder, &["rev-parse", "--verify", "-q", &loose]).output();
                    let loose = loose
                        .ok()
                        .and_then(|own| String::from_utf8(own.stdout).ok());
                    let loose = loose.and_then(|own| Oid::parse(own.trim_end()));
                    let commit = loose.map_or(main.clone(), |own| own.as_str().into());
                    let tip = open(folder).and_then(|own| own.tip(name));
                    let same = tip.is_ok_and(|own| own.commit.as_str() == commit);
                    for program in programs {
                        let said = unmoved(program, folder, name, &commit) == Ok(true);
                        assert!(!said || same, "{name:?} {program:?}");
                        // 同じ名前のタグがあいまいにするもののほかは、一度で分かる
                        if real.contains(name) && *name != "dup" {
                            assert!(said, "{name:?} {program:?}");
                        }
                    }
                });
            }
        });
    };
    check();
    git(&folder, &["pack-refs", "--all"]);
    check();

    let first = &programs[0];
    fs::create_dir(folder.join("sub")).unwrap();
    let inside = unmoved(first, &folder.join("sub"), "main", &main);
    assert_eq!(inside, Err(Unread::NotRepository));
    let shallow = clone(&place, &folder, "shallow", &["--depth=1"]);
    assert_eq!(unmoved(first, &shallow, "main", &main), Ok(true));
    // コミットがないものと、コミットでないものを指す枝
    let tree = git(&folder, &["rev-parse", "main^{tree}"]);
    let who = ["-c", "user.name=a", "-c", "user.email=a@example.invalid"];
    git(
        &folder,
        &[&who[..], &["tag", "-a", "-m", "m", "note", "main"]].concat(),
    );
    let note = git(&folder, &["rev-parse", "note"]);
    let lost = "1".repeat(40);
    for (name, points, asked) in [
        ("lost", &lost, &lost),
        ("tree", &tree, &tree),
        ("note", &note, &main),
    ] {
        let at = folder.join(".git/refs/heads").join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, format!("{points}\n")).unwrap();
        assert_ne!(unmoved(first, &folder, name, asked), Ok(true), "{name}");
    }
}

fn clone(place: &Place, from: &Path, name: &str, more: &[&str]) -> PathBuf {
    let own = url(from);
    git(
        &place.dir,
        &[&["clone", "-q", "--bare"], more, &[&own, name]].concat(),
    );
    place.dir.join(name)
}

fn root(folder: &Path) -> Result<Oid, Unread> {
    Ok(Oid::parse(&git(folder, &["rev-parse", "main~1"])).unwrap())
}

#[test]
fn a_copy_and_a_worktree_have_the_same_id() {
    let place = Place::new();
    let folder = simple(&place, "own");
    let tree = place.path("tree");
    git(&folder, &["worktree", "add", "-q", "-b", "side", &tree]);
    assert_eq!(id(&folder, "main"), root(&folder));
    assert_eq!(
        id(&clone(&place, &folder, "bare", &[]), "main"),
        root(&folder)
    );
    assert_eq!(id(Path::new(&tree), "side"), root(&folder));
}

#[test]
fn a_shallow_copy_has_no_id() {
    let place = Place::new();
    let folder = simple(&place, "own");
    let shallow = clone(&place, &folder, "shallow", &["--depth=1"]);
    assert_eq!(id(&shallow, "main"), Err(Unread::Shallow));
    assert_eq!(contents(&shallow, "main").len(), 2);
    // 初めのコミットまであれば、浅くない
    let deep = clone(&place, &folder, "deep", &["--depth=2"]);
    assert_eq!(id(&deep, "main"), root(&folder));
}

/// 手元だけで親を消しても、IDは変わらない
#[test]
fn a_local_replacement_does_not_change_the_id() {
    let place = Place::new();
    let folder = simple(&place, "own");
    let (root, tip) = (root(&folder), git(&folder, &["rev-parse", "main"]));
    let first = ["rev-list", "--max-parents=0", "main"];
    fs::create_dir_all(folder.join(".git/info")).unwrap();
    fs::write(folder.join(".git/info/grafts"), &tip).unwrap();
    assert_eq!(git(&folder, &first), tip);
    assert_eq!(id(&folder, "main"), root);
    fs::remove_file(folder.join(".git/info/grafts")).unwrap();
    git(&folder, &["replace", "--graft", "main"]);
    assert_ne!(Oid::parse(&git(&folder, &first)), root.clone().ok());
    assert_eq!(id(&folder, "main"), root);
}

#[test]
fn an_id_is_not_guessed() {
    let place = Place::new();
    let one = |name, body| commit(name, &[], &[("100644", "a", body)]);
    let (main, side) = (one("main", b"1"), one("side", b"2"));
    let both = commit("both", &["main", "side"], &[]);
    let folder = repository(&place, "own", &[main, side, both]);
    assert_eq!(id(&folder, "both"), Err(Unread::ManyRoots));
    // つながっていない別の枝の、初めのコミットは数えない
    assert_eq!(
        id(&folder, "main"),
        Ok(open(&folder).unwrap().tip("main").unwrap().commit)
    );

    git(&place.dir, &["init", "-q", "-b", "main", "empty"]);
    assert_eq!(id(&place.dir.join("empty"), "main"), Err(Unread::NoCommit));
}

#[test]
fn what_cannot_be_read_is_told_apart() {
    let place = Place::new();
    let folder = simple(&place, "own");
    fs::create_dir(folder.join("docs")).unwrap();
    fs::write(place.dir.join("file"), "").unwrap();
    for own in [
        folder.join("docs"),
        place.dir.join("none"),
        place.dir.join("file"),
        "own".into(),
    ] {
        assert_eq!(open(&own).err(), Some(Unread::NotRepository), "{own:?}");
    }
    let read = |git, wait| {
        Git::open(
            &Settings {
                git,
                ..Settings::default()
            },
            &folder,
            wait,
        )
        .err()
    };
    assert_eq!(
        read(Some(place.dir.join("none/git")), WAIT),
        Some(Unread::NoGit)
    );
    assert_eq!(read(None, Duration::ZERO), Some(Unread::TimedOut));

    let own = open(&folder).unwrap();
    let none = Oid::parse(&"1".repeat(40)).unwrap();
    assert_eq!(own.files(&none), Err(Unread::Broken));
    assert_eq!(own.repository(&none), Err(Unread::Broken));
    // 壊れた枝を、ないものとしない
    let commit = own.tip("main").unwrap().commit;
    let (head, rest) = commit.as_str().split_at(2);
    let object = folder.join(".git/objects").join(head).join(rest);
    fs::rename(object, place.dir.join("moved")).unwrap();
    assert_eq!(own.tip("main"), Err(Unread::Broken));

    for bad in ["", "1", &"A".repeat(40), &"-".repeat(40), &"1".repeat(41)] {
        assert_eq!(Oid::parse(bad), None);
    }
}

/// フォルダの中のすべてのファイルの、中身と更新日時
fn state(folder: &Path) -> BTreeMap<PathBuf, (SystemTime, Vec<u8>)> {
    let mut all = BTreeMap::new();
    for own in fs::read_dir(folder).unwrap() {
        let path = own.unwrap().path();
        let time = path.metadata().unwrap().modified().unwrap();
        if path.is_dir() {
            all.extend(state(&path));
            all.insert(path, (time, Vec::new()));
        } else {
            let body = fs::read(&path).unwrap();
            all.insert(path, (time, body));
        }
    }
    all
}

/// 欠けたものを取りに行かない。ほかは読める
#[test]
fn missing_objects_are_not_fetched() {
    let place = Place::new();
    let origin = simple(&place, "origin");
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    let partial = place.dir.join("partial");
    let args = [
        "clone",
        "-q",
        "--bare",
        "--filter=blob:none",
        &url(&origin),
        "partial",
    ];
    git(&place.dir, &args);
    let before = state(&partial);
    let names = ["a.md", "docs/b.md"];
    let none = names.map(|own| (own.into(), Err(Skipped::Missing)));
    assert_eq!(contents(&partial, "main"), none);
    assert!(id(&partial, "main").is_ok());
    assert!(state(&partial) == before);
    // 囲いがなければ、取りに行く
    git(&partial, &["cat-file", "-p", "main:a.md"]);
    assert_eq!(contents(&partial, "main")[0].1, Ok("# one\n".into()));
}

/// KBP-38。設定に書かれたプログラムは、動けば、目印のファイルを残す
#[test]
fn programs_in_the_repository_do_not_run_and_nothing_changes() {
    let place = Place::new();
    let folder = simple(&place, "own");
    git(&folder, &["checkout", "-q", "main"]);
    let marks = place.dir.join("marks");
    fs::create_dir(&marks).unwrap();
    let mark = |name: &str| {
        let path = marks.join(name).to_str().unwrap().replace('\\', "/");
        format!("echo > '{path}'")
    };
    let hooks = folder.join("hooks");
    fs::create_dir(&hooks).unwrap();
    for name in [
        "reference-transaction",
        "post-index-change",
        "post-checkout",
        "pre-auto-gc",
    ] {
        let path = hooks.join(name);
        fs::write(&path, format!("#!/bin/sh\n{}\n", mark(name))).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let attributes = "* filter=own diff=own merge=own\n";
    fs::write(folder.join(".gitattributes"), attributes).unwrap();
    let mut all: Vec<(String, String)> = Vec::new();
    for name in [
        "core.fsmonitor",
        "core.pager",
        "core.editor",
        "core.askPass",
        "core.sshCommand",
        "core.gitProxy",
        "core.alternateRefsCommand",
        "sequence.editor",
        "interactive.diffFilter",
        "gpg.program",
        "gpg.ssh.program",
        "filter.own.clean",
        "filter.own.smudge",
        "filter.own.process",
        "diff.external",
        "diff.own.command",
        "diff.own.textconv",
        "merge.own.driver",
        "uploadpack.packObjectsHook",
        "pager.log",
    ] {
        all.push((name.into(), mark(name)));
    }
    for name in [
        "rev-parse",
        "rev-list",
        "for-each-ref",
        "ls-tree",
        "cat-file",
    ] {
        all.push((format!("pager.{name}"), mark("pager")));
        all.push((format!("alias.{name}"), format!("!{}", mark("alias"))));
    }
    for (name, value) in [
        ("credential.helper", &*format!("!{}", mark("credential"))),
        (
            "core.hooksPath",
            &hooks.to_str().unwrap().replace('\\', "/"),
        ),
        ("log.showSignature", "true"),
        ("protocol.allow", "always"),
        ("protocol.ssh.allow", "always"),
        // 欠けたものを、`core.sshCommand` で取りに行く形
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.url", "ssh://example.invalid/own"),
    ] {
        all.push((name.into(), value.into()));
    }
    let blob = git(&folder, &["rev-parse", "main:a.md"]);
    let config = folder.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    for (name, value) in all {
        let (section, key) = name.rsplit_once('.').unwrap();
        let section = match section.split_once('.') {
            Some((section, own)) => format!("{section} \"{own}\""),
            None => section.into(),
        };
        text += &format!("[{section}]\n{key} = \"{value}\"\n");
    }
    fs::write(config, text).unwrap();
    let (head, rest) = blob.split_at(2);
    let object = folder.join(".git/objects").join(head).join(rest);
    fs::rename(object, place.dir.join("moved")).unwrap();

    let ran = || {
        let all = fs::read_dir(&marks).unwrap();
        let mut all: Vec<_> = all
            .map(|own| own.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    };
    let before = state(&folder);
    let texts = contents(&folder, "main");
    assert_eq!(texts[0], ("a.md".into(), Err(Skipped::Missing)));
    assert_eq!(texts[1], ("docs/b.md".into(), Ok("# two\n".into())));
    id(&folder, "main").unwrap();
    assert_eq!(ran(), [""; 0]);
    assert!(state(&folder) == before);

    // 囲いのない `git` では、動く
    for args in [&["status"][..], &["cat-file", "-p", &blob]] {
        let mut own = command(&folder, args);
        own.stdout(Stdio::null()).stderr(Stdio::null());
        own.status().unwrap();
    }
    let ran = ran();
    for name in ["core.fsmonitor", "core.sshCommand"] {
        assert!(ran.iter().any(|own| own == name), "{ran:?}");
    }
}

/// 自分をもう一度起こし、壊れた設定と、別のリポジトリを指す環境変数を渡す
#[test]
fn settings_of_the_user_and_the_caller_are_not_used() {
    const FOLDER: &str = "KBP_TEST_FOLDER";
    let expected = [("a.md", "# one\n"), ("docs/b.md", "# two\n")];
    let expected = expected.map(|(name, own)| (name.to_owned(), Ok(own.to_owned())));
    if let Some(folder) = std::env::var_os(FOLDER) {
        assert_eq!(contents(Path::new(&folder), "main"), expected);
        assert!(id(Path::new(&folder), "main").is_ok());
        return;
    }
    let place = Place::new();
    let folder = simple(&place, "own");
    let other = repository(&place, "other", &[commit("main", &[], &[])]);
    let home = place.dir.join("HOME");
    fs::create_dir_all(home.join("git")).unwrap();
    fs::write(home.join(".gitconfig"), "[broken").unwrap();
    fs::write(home.join("git/config"), "[broken").unwrap();
    let run = |program: &Path, args: &[&str], env: &[(&str, &Path)]| {
        let mut own = Command::new(program);
        own.args(args)
            .env(FOLDER, &folder)
            .envs(env.iter().copied());
        own.stdout(Stdio::null()).stderr(Stdio::null());
        own.status().unwrap().success()
    };
    let objects = other.join(".git/objects");
    let trace = place.dir.join("trace");
    let dir = other.join(".git");
    let user = [
        ("HOME", &*home),
        ("USERPROFILE", &home),
        ("XDG_CONFIG_HOME", &home),
    ];
    let caller = [
        ("GIT_DIR", &*dir),
        ("GIT_WORK_TREE", &other),
        ("GIT_OBJECT_DIRECTORY", &objects),
        ("GIT_CONFIG_PARAMETERS", Path::new("'broken")),
        ("GIT_EXEC_PATH", &home),
        ("GIT_TRACE", &trace),
        ("GIT_TRACE2", &trace),
    ];
    let name = "settings_of_the_user_and_the_caller_are_not_used";
    let own = std::env::current_exe().unwrap();
    let ask = ["-C", folder.to_str().unwrap(), "rev-parse", "main^{tree}"];
    for env in [&user[..], &caller[..]] {
        assert!(run(&own, &["--exact", name], env));
        assert!(!trace.exists());
        // 囲いのない `git` には効く
        assert!(!run(Path::new("git"), &ask, env));
        let _ = fs::remove_file(&trace);
    }
}

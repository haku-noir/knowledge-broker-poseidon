//! 一時フォルダの本物の Git リポジトリで試す。利用者の Git の設定は使わない。値はすべて架空。

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CONFIG: &str = r#"max_bytes = 65536
extensions = ["md", "rs", "toml"]
files = ["pre-commit", "commit-msg"]
authors = ["Test Author"]
automation_emails = ["noreply@anthropic.com"]
"#;
const BIN: &str = env!("CARGO_BIN_EXE_repo-guard");

/// 見つかるべき絶対パスは、この道具自身に当たらないように実行時に組み立てる。
fn bad() -> String {
    ["C:/Us", "ers/zed/memo"].concat()
}

struct Repo {
    base: PathBuf,
    dir: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

impl Repo {
    fn new() -> Repo {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("repo-guard-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("repo");
        fs::create_dir_all(&dir).unwrap();
        let repo = Repo { base, dir };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "Test Author"]);
        repo.git(&["config", "user.email", "author@host.invalid"]);
        let words = repo.base.join("words.txt");
        fs::write(&words, "# 架空の語\nzorblatt\n").unwrap();
        repo.git(&["config", "repoguard.words", words.to_str().unwrap()]);
        repo.add("repo-guard.toml", CONFIG);
        repo
    }

    /// 終了コードと、標準出力と標準エラーを合わせた文字。
    fn run(&self, program: &str, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
        let mut command = Command::new(program);
        for (key, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
            command.env_remove(key);
        }
        command.env("GIT_CONFIG_GLOBAL", self.base.join("gitconfig"));
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(env.iter().copied());
        let out = command.current_dir(&self.dir).args(args).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }

    fn git(&self, args: &[&str]) -> String {
        let (code, text) = self.run("git", args, &[]);
        assert_eq!(code, 0, "git {args:?}: {text}");
        text.trim().to_string()
    }

    fn guard(&self, args: &[&str]) -> (i32, String) {
        self.run(BIN, args, &[])
    }

    /// 終了コードと、出てほしい言葉を確かめる。見本の文字列は出力に含まれない（G8）。
    fn expect(&self, args: &[&str], code: i32, words: &[&str]) -> String {
        let (got, text) = self.guard(args);
        assert_eq!(got, code, "{args:?}: {text}");
        for word in words {
            assert!(text.contains(word), "{args:?} に {word} がない: {text}");
        }
        assert!(
            !text.contains(&bad()) && !text.to_lowercase().contains("zorblatt"),
            "{text}"
        );
        text
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn add(&self, path: &str, content: &str) {
        self.write(path, content);
        self.git(&["add", "--", path]);
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "--short=7", "HEAD"])
    }

    /// この道具のソースとフックを写す。
    fn copy_tool(&self) {
        let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec!["tools/repo-guard/Cargo.toml".to_string()];
        for entry in fs::read_dir(crate_dir.join("src")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            files.push(format!("tools/repo-guard/src/{name}"));
        }
        files.extend([".githooks/pre-commit".into(), ".githooks/commit-msg".into()]);
        for file in files {
            let to = self.dir.join(&file);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(crate_dir.join("../..").join(&file), to).unwrap();
            self.git(&["add", "--chmod=+x", "--", &file]);
        }
    }
}

#[test]
fn g2_staged_reads_the_index_not_the_working_tree() {
    let r = Repo::new();
    r.add("日本語 の メモ.md", &format!("1\r\n{}\r\n", bad()));
    r.write("日本語 の メモ.md", "直した\n");
    r.expect(&["staged"], 1, &["絶対パス: 日本語 の メモ.md:2"]);
    r.git(&["add", "-A"]);
    r.write("日本語 の メモ.md", &bad());
    r.expect(&["staged"], 0, &["問題なし"]);
}

#[test]
fn g2_symlinks_and_submodules_are_rejected() {
    let r = Repo::new();
    let commit = r.commit("始め");
    let blob = r.git(&["hash-object", "-w", "repo-guard.toml"]);
    for (mode, oid, path) in [("120000", &blob, "link.md"), ("160000", &commit, "sub")] {
        let full = r.git(&["rev-parse", oid]);
        r.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("{mode},{full},{path}"),
        ]);
    }
    r.expect(&["staged"], 1, &["リンク: link.md", "サブモジュール: sub"]);
}

#[test]
fn g5_author_and_committer() {
    let r = Repo::new();
    let env = [
        ("GIT_AUTHOR_NAME", "Somebody"),
        ("GIT_COMMITTER_EMAIL", "other@host.invalid"),
    ];
    let (code, text) = r.run(BIN, &["staged"], &env);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("作者の名前") && text.contains("作者のアドレス"),
        "{text}"
    );
    assert!(
        !text.contains("Somebody") && !text.contains("other@"),
        "{text}"
    );
    r.git(&[
        "commit",
        "-q",
        "-m",
        "始め",
        "--author=Test Author <old@host.invalid>",
    ]);
    r.expect(&["history"], 1, &["作者のアドレス: コミット"]);
    r.expect(
        &["history", "--without-identity"],
        0,
        &["作者のアドレスの照合を省いた"],
    );
    r.git(&["config", "--unset", "user.email"]);
    r.expect(&["history"], 2, &["user.email"]);
}

#[test]
fn g6_word_list_that_cannot_be_used_stops_with_2() {
    let r = Repo::new();
    for content in [Some("# 注記だけ\n\n"), None] {
        let words = r.base.join("words.txt");
        match content {
            Some(c) => fs::write(&words, c).unwrap(),
            None => fs::remove_file(&words).unwrap(),
        }
        r.expect(&["staged"], 2, &["語の一覧"]);
    }
    r.git(&["config", "--unset", "repoguard.words"]);
    r.expect(&["staged"], 2, &["語の一覧"]);
    r.expect(
        &["staged", "--without-words"],
        0,
        &["語の一覧の検査を省いた"],
    );
}

#[test]
fn g6_g8_words_in_file_names_are_hidden() {
    let r = Repo::new();
    r.add("a.md", "本文\n");
    r.commit("始め");
    r.git(&["mv", "a.md", "Zorblatt 計画.md"]);
    r.expect(&["staged"], 1, &["語: ファイル名 (名前を伏せた)"]);
}

#[test]
fn g6_message_drops_only_what_git_drops() {
    let r = Repo::new();
    let file = r.base.join("MSG");
    let path = file.to_str().unwrap();
    let cut = "# ------------------------ >8 ------------------------";
    fs::write(&file, format!("題\n\n# zorblatt\n{cut}\n{}\n", bad())).unwrap();
    r.expect(&["message", path], 0, &[]);
    // -m のように編集しないときは、Git はコメント行を残す。
    let (code, text) = r.run(BIN, &["message", path], &[("GIT_EDITOR", ":")]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("語: コミット文:3") && text.contains("絶対パス: コミット文:5"),
        "{text}"
    );
}

#[test]
fn g8_history_finds_deleted_files_messages_tags_and_refs() {
    let r = Repo::new();
    r.commit("始め");
    r.add("tmp.md", &bad());
    let added = r.commit("途中");
    r.git(&["rm", "-q", "tmp.md"]);
    r.commit("消した");
    r.expect(&["tree"], 0, &[]);
    r.expect(&["tree", &added], 1, &["絶対パス: tmp.md:1"]);
    r.expect(
        &["history"],
        1,
        &[&format!("絶対パス: tmp.md:1 (コミット {added})")],
    );

    let r = Repo::new();
    r.git(&[
        "-c",
        "i18n.commitEncoding=ISO-2022-JP",
        "commit",
        "-q",
        "-m",
        "x",
    ]);
    r.expect(&["history"], 1, &["UTF-8でない: コミット文"]);

    let r = Repo::new();
    let message = r.commit(&format!("zorblatt\n\n{}", bad()));
    r.git(&["tag", "-a", "v1", "-m", &bad()]);
    r.git(&["branch", "zorblatt"]);
    r.expect(
        &["history"],
        1,
        &[
            &format!("語: コミット文:1 (コミット {message})"),
            &format!("絶対パス: コミット文:3 (コミット {message})"),
            "絶対パス: タグの文:1",
            "語: 参照名 (名前を伏せた)",
        ],
    );
}

#[test]
fn g9_reads_only_and_failures_are_2() {
    let r = Repo::new();
    r.commit("始め");
    // 索引を読む命令が監視プログラムを動かすと、印のファイルができる。
    r.git(&["config", "core.fsmonitor", "touch ran; false"]);
    let snapshot = || {
        let mut files = Vec::new();
        let mut stack = vec![r.dir.clone()];
        while let Some(dir) = stack.pop() {
            for path in fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                match path.is_dir() {
                    true => stack.push(path),
                    false => files.push((fs::read(&path).unwrap(), path)),
                }
            }
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        files
    };
    let before = snapshot();
    for args in [
        &["staged"][..],
        &["tree"],
        &["history"],
        &["message", "repo-guard.toml"],
    ] {
        r.expect(args, 0, &[]);
    }
    assert!(before == snapshot(), "調べただけで変わった");
    r.expect(&["nothing"], 2, &[]);
    r.expect(&["tree", "no-such"], 2, &[]);
    fs::write(
        r.dir.join(".git/shallow"),
        r.git(&["rev-parse", "HEAD"]) + "\n",
    )
    .unwrap();
    r.expect(&["history"], 2, &["浅い"]);
    let oid = r.git(&["rev-parse", ":repo-guard.toml"]);
    let object = r.dir.join(".git/objects").join(&oid[..2]).join(&oid[2..]);
    fs::rename(object, r.base.join("lost")).unwrap();
    r.expect(&["staged"], 2, &[]);
}

#[test]
fn g10_hooks_block_until_installed_and_work_in_worktrees() {
    let r = Repo::new();
    r.copy_tool();
    r.git(&["config", "core.hooksPath", ".githooks"]);
    let commit = |r: &Repo, message: &str| r.run("git", &["commit", "-m", message], &[]);
    let (code, text) = commit(&r, "始め");
    assert!(code != 0 && text.contains("install --words"), "{text}");
    assert_eq!(r.run("sh", &[".githooks/pre-commit"], &[]).0, 2);

    r.git(&["config", "--unset", "core.hooksPath"]);
    let words = r.base.join("words.txt");
    r.expect(&["install", "--words", "no-such"], 2, &["語の一覧"]);
    r.expect(&["install", "--words", words.to_str().unwrap()], 0, &[]);
    assert_eq!(r.git(&["config", "core.hooksPath"]), ".githooks");
    let (code, text) = commit(&r, "始め");
    assert_eq!(code, 0, "{text}");
    let author = "--author=Somebody <who@host.invalid>";
    let (code, text) = r.run("git", &["commit", "--allow-empty", "-m", "x", author], &[]);
    assert!(code != 0 && text.contains("作者の名前"), "{text}");
    let (code, text) = r.run("git", &["commit", "--allow-empty", "-m", "zorblatt"], &[]);
    assert!(code != 0 && text.contains("語: コミット文:1"), "{text}");

    // worktree でも、共通の .git の写しが働く。
    r.git(&["worktree", "add", "-q", "../wt", "-b", "other"]);
    let in_wt = |args: &[&str]| r.run("git", &[&["-C", "../wt"], args].concat(), &[]);
    r.write("../wt/a.md", &bad());
    in_wt(&["add", "a.md"]);
    let (code, text) = in_wt(&["commit", "-m", "x"]);
    assert!(code != 0 && text.contains("絶対パス: a.md:1"), "{text}");
    r.write("../wt/a.md", "本文\n");
    in_wt(&["add", "a.md"]);
    let (code, text) = in_wt(&["commit", "-m", "x"]);
    assert_eq!(code, 0, "{text}");

    // 道具のソースが写しと違えば、入れ直すまで止まる。
    let lib = fs::read_to_string(r.dir.join("tools/repo-guard/src/lib.rs")).unwrap();
    r.add("tools/repo-guard/src/lib.rs", &(lib + "// 変更\n"));
    let (code, text) = commit(&r, "道具を変更");
    assert!(
        code != 0 && text.contains("版が") && text.contains("install --words"),
        "{text}"
    );
}

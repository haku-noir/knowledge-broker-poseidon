//! 取り込み元の登録。架空のリポジトリを一時フォルダに作り、コマンドを起動して確かめる。

mod common;

use std::fs;

use common::repos::*;
use common::world::ruin;
use common::{Caller, Place, at_once};
use serde_json::{Value, json};

const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";

/// KBP-11。場所と値と型は人にだけ、分類は、送れないものがあり得なければ示す
#[test]
fn kbp_11_only_a_person_sees_the_place_and_the_rules() {
    let place = place();
    let folder = repository(&place, "甲");
    let own = person(&place);
    let made = run(&own, "collection add", &[], new("甲の記録", &folder));
    let root = git(&place, &["-C", "甲", "rev-parse", "main"]);
    #[rustfmt::skip]
    let expected = json!({
        "ref": "collection:甲の記録", "state": "active", "version": null, "rev": null, "made": true,
        "name": "甲の記録", "form": "git", "branch": "main", "classes": ["design", "report", "document"],
        "frozen": false, "place": folder, "repo_id": root, "repo_id_assigned": false,
        "ai": {"all": "allow", "except": {}}, "external": "none", "first_rules": true,
        "rules": [
            {"pattern": "docs/design/**", "class": "design", "ai": null, "external": null},
            {"pattern": "docs/ai-context/*/RESULT.md", "class": "report", "ai": null, "external": null},
            {"pattern": "README.md", "class": "document", "ai": null, "external": null},
            {"pattern": "docs/**", "class": "document", "ai": null, "external": null},
        ],
    });
    assert_eq!(made, expected);
    let list = |reader: &str| {
        let own = place.with(&[("KBP_FOR", reader)]);
        let me = me();
        let args: &[&str] = if reader == "human" {
            &["--as", &me]
        } else {
            &[]
        };
        own.ok("collection list", args, None)["data"]["items"][0].take()
    };
    #[rustfmt::skip]
    let seen = |classes: Value| json!({
        "name": "甲の記録", "form": "git", "branch": "main", "classes": classes, "frozen": false,
        "commit": null, "commit_at": null, "read_at": null, "checked_at": null, "unread": null,
    });
    assert_eq!(list("human")["place"], json!(folder));
    assert_eq!(
        list("ai:codex"),
        seen(json!(["design", "report", "document"]))
    );
    let rules = json!([{"pattern": "内/**", "class": "report", "ai": {"all": "allow", "except": {"codex": "deny"}}},
                       {"pattern": "**", "class": "document"}]);
    run(
        &own,
        "collection edit",
        &["甲の記録"],
        json!({"rules": rules}),
    );
    assert_eq!(list("ai:claude"), seen(json!(["report", "document"])));
    for reader in ["ai:codex", "ai"] {
        assert_eq!(list(reader), seen(Value::Null), "{reader}");
    }
    // 読む相手を人としなければ、登録した人への返事にも、場所を出さない
    let removed = run(
        &place.with(&[]),
        "collection remove",
        &["甲の記録"],
        Value::Null,
    );
    assert_eq!(
        (&removed["state"], &removed["place"]),
        (&json!("removed"), &Value::Null)
    );
}

/// 凍結の印は、人だけが付けて外す。値と型は変えず、もうその状態なら断る
#[test]
fn only_a_person_freezes_and_thaws_a_collection() {
    let place = place();
    let folder = repository(&place, "甲");
    let own = person(&place);
    let added = run(&own, "collection add", &[], new("一", &folder));
    let freeze = "collection freeze";
    refused(&own, freeze, &["一", "--undo"], json!({}), "blocked");
    refused(&own, freeze, &["二"], json!({}), "not_found");
    let me = me();
    let args = ["--as", &me, "--name", "係", "--kind", "agent"];
    own.ok("actor add", &args, None);
    let agent = place.with(&[("KBP_ACTOR", "name:係"), ("KBP_FOR", "ai:claude")]);
    agent.refused(freeze, &["一"], None, "needs_person");
    let first = run(&own, freeze, &["一", "--op", OP], Value::Null);
    let mut expected = added.clone();
    expected["frozen"] = true.into();
    expected["made"] = false.into();
    expected.as_object_mut().unwrap().remove("first_rules");
    assert_eq!(first, expected);
    // 送り直しは、最初の結果
    assert_eq!(run(&own, freeze, &["一", "--op", OP], Value::Null), first);
    refused(&own, freeze, &["一"], json!({}), "blocked");
    // 登録を変えても、印は残る。登録し直すと、外れる
    let renamed = run(&own, "collection edit", &["一"], json!({"name": "二"}));
    assert_eq!(renamed["frozen"], json!(true));
    let thawed = run(&own, freeze, &["二", "--undo"], Value::Null);
    assert_eq!(thawed["frozen"], json!(false));
    run(&own, freeze, &["二"], Value::Null);
    run(&own, "collection remove", &["二"], Value::Null);
    let again = run(&own, "collection add", &[], new("一", &folder));
    assert_eq!(again["frozen"], json!(false));
}

/// KBP-19、KBP-41
#[test]
fn kbp_41_a_repository_is_registered_once_by_a_person() {
    let place = place();
    let folder = repository(&place, "甲");
    let own = person(&place);
    let add = "collection add";
    let first = run(&own, add, &["--op", OP], new("一", &folder));
    git(&place, &["clone", "-q", "--bare", "甲", "写し"]);
    git(
        &place,
        &["-C", "甲", "worktree", "add", "-q", "-b", "side", "../木"],
    );
    for (copy, branch) in [("写し", "main"), ("木", "side"), ("甲", "side")] {
        let input = with(new("二", &place.path(copy)), json!({"branch": branch}));
        let message = refused(&own, add, &[], input, "blocked");
        assert!(
            message.contains("「一」") && !message.contains(&folder),
            "{message}"
        );
    }
    let other = repository(&place, "乙");
    refused(&own, add, &[], new("一", &other), "blocked");

    // エージェントと代理には、させない。場所を調べもしない
    own.ok(
        "actor add",
        &["--as", &me(), "--name", "係", "--kind", "agent"],
        None,
    );
    let input = new("二", &place.path("ない")).to_string();
    for (env, args) in [
        (&[][..], &["--as", "name:係"][..]),
        (&[("KBP_ACTOR", "name:係"), ("KBP_FOR", "ai:codex")], &[]),
        (
            &[("KBP_FOR", "human")],
            &["--as", &me(), "--decided-by", &me()],
        ),
    ] {
        place
            .with(env)
            .refused(add, args, Some(&input), "needs_person");
    }
    // 外しても行は残り、同じリポジトリなら、同じ行を使う。空いた名前は使える
    run(&own, "collection remove", &["一"], Value::Null);
    refused(&own, "collection remove", &["一"], json!({}), "not_found");
    assert_eq!(run(&own, add, &[], new("一", &other))["made"], true);
    let again = run(&own, add, &[], new("二", &place.path("写し")));
    assert_eq!(
        (&again["made"], &again["repo_id"]),
        (&json!(false), &first["repo_id"])
    );
    // KBP-5。場所がなくなった後の送り直しにも答え、二度は行わない
    fs::rename(&folder, place.path("移した")).unwrap();
    assert_eq!(run(&own, add, &["--op", OP], new("一", &folder)), first);
    refused(&own, add, &["--op", OP], new("三", &folder), "op_mismatch");
}

/// KBP-5。登録の4つの操作の再送は、後で登録を変えても、その操作が書いた内容を返す
#[test]
fn kbp_5_a_resent_registration_returns_what_it_wrote() {
    let place = place();
    let own = person(&place);
    let folder = repository(&place, "甲");
    let sent = [
        ("collection add", vec![], new("一", &folder)),
        ("collection edit", vec!["一"], json!({"name": "二"})),
        ("collection freeze", vec!["二"], Value::Null),
        ("collection remove", vec!["二"], Value::Null),
    ];
    let send = |at: usize| {
        let (op, args, input) = &sent[at];
        let id = format!("01QAP8QZ00YYPN7BZNJT28ZW1{at}");
        let args = [&args[..], &["--op", &id]].concat();
        run(&own, op, &args, input.clone())
    };
    let first = [0, 1, 2, 3].map(send);
    run(&own, "collection add", &[], new("三", &folder));
    for (at, first) in first.iter().enumerate() {
        assert_eq!(&send(at), first, "{}", sent[at].0);
    }
}

/// KBP-5。消した文字は、再送の返事にも戻らない
#[test]
fn kbp_5_a_resent_registration_keeps_erased_words_erased() {
    const LATER: &str = "後で消す架空の名前";
    let place = place();
    let own = person(&place);
    let folder = repository(&place, "甲");
    run(&own, "collection add", &[], new("一", &folder));
    let renamed = || {
        let args = ["一", "--op", "01QAP8QZ00YYPN7BZNJT28ZW20"];
        run(&own, "collection edit", &args, json!({"name": LATER}))
    };
    assert_eq!(renamed()["name"], LATER);
    let me = me();
    let args = ["redact", "--match", "-", "--reason", "貼り間違えた"];
    let args = [&args[..], &["--as", &me, "--json"]].concat();
    let erased = own.reply("redact", &args, Some(LATER));
    assert_eq!(erased["data"]["erased"], true, "{erased}");
    assert_eq!(renamed()["name"], "［消去］");
}

/// 戻す操作の一覧に、`name` が載る場面を作り、その戻す操作を、何度でも送る形で返す。控えの方が厳しいので、戻す操作は、
/// 登録の行を書かない
fn restored<'a>(place: &'a Place, own: &'a Caller, name: &str) -> impl Fn(&str) -> Value + 'a {
    let me = me();
    let folder = repository(place, "甲");
    run(own, "collection add", &[], new(name, &folder));
    let older = place.db().with_extension("older");
    fs::copy(place.db(), &older).unwrap();
    let ai = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    run(own, "collection edit", &[name], ai);
    let made = own.ok("backup create", &["--as", &me], None);
    fs::copy(&older, place.db()).unwrap();
    let id = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    move |op| {
        let args = ["--as", &me, "--backup", &id, "--op", op];
        own.ok("backup restore", &args, None)["data"]["reapplied"]["collections"].take()
    }
}

const RESTORE: &str = "01QAP8QZ00YYPN7BZNJT28ZW30";

/// KBP-5。戻す操作の再送は、後で名前を変えても、戻した時点の名前を返す。消した文字は、消したまま
#[test]
fn kbp_5_a_resent_restore_names_collections_as_they_were() {
    const THEN: &str = "戻した時の架空の名前";
    let place = place();
    let own = person(&place);
    let restore = restored(&place, &own, THEN);
    assert_eq!(restore(RESTORE), json!([THEN]));
    run(
        &own,
        "collection edit",
        &[THEN],
        json!({"name": "後の名前"}),
    );
    assert_eq!(restore(RESTORE), json!([THEN]));
    let me = me();
    let args = ["redact", "--match", "-", "--reason", "貼り間違えた"];
    let args = [&args[..], &["--as", &me, "--json"]].concat();
    let erased = own.reply("redact", &args, Some(THEN));
    assert_eq!(erased["data"]["erased"], true, "{erased}");
    assert_eq!(restore(RESTORE), json!(["［消去］"]));
}

/// KBP-5。前の控えに戻し直して、今のDBから操作がなくなっても、控えにある返事は、戻した時点の名前を返す
#[test]
fn kbp_5_a_restore_resent_after_another_one_names_them_as_they_were() {
    let place = place();
    let own = person(&place);
    let restore = restored(&place, &own, "一");
    assert_eq!(restore(RESTORE), json!(["一"]));
    run(&own, "collection edit", &["一"], json!({"name": "二"}));
    restore("01QAP8QZ00YYPN7BZNJT28ZW31");
    run(&own, "collection edit", &["二"], json!({"name": "三"}));
    assert_eq!(restore(RESTORE), json!(["一"]));
}

#[test]
fn an_id_is_assigned_when_it_cannot_be_decided() {
    let place = place();
    let own = person(&place);
    let add = "collection add";
    repository(&place, "甲");
    git(&place, &["-C", "甲", "checkout", "-q", "--orphan", "other"]);
    git(
        &place,
        &["-C", "甲", "commit", "-q", "--allow-empty", "-m", "別"],
    );
    let merge = [
        "-C",
        "甲",
        "merge",
        "-q",
        "--allow-unrelated-histories",
        "-m",
        "合",
        "main",
    ];
    git(&place, &merge);
    let from = format!(
        "file:///{}",
        place.path("甲").replace('\\', "/").trim_start_matches('/')
    );
    git(
        &place,
        &[
            "clone",
            "-q",
            "--bare",
            "--depth=1",
            "-b",
            "main",
            &from,
            "浅い",
        ],
    );
    let shallow = place.path("浅い");
    git(&place, &["init", "-q", "-b", "main", "空"]);
    // 履歴が一つだけなら、浅く写しても全部ある
    assert_eq!(
        run(&own, add, &[], new("浅い", &shallow))["repo_id_assigned"],
        false
    );
    for (folder, branch, words) in [
        ("甲", "other", "二つ以上"),
        ("空", "main", "コミットがない"),
    ] {
        let input = with(new(folder, &place.path(folder)), json!({"branch": branch}));
        let message = refused(&own, add, &[], input.clone(), "blocked");
        assert!(
            message.contains(words) && message.contains("--repo-id"),
            "{message}"
        );
        let id = if folder == "甲" { "ko" } else { "kara" };
        let made = run(&own, add, &[], with(input, json!({"repo_id": id})));
        assert_eq!(
            (&made["repo_id"], &made["repo_id_assigned"]),
            (&json!(id), &json!(true))
        );
    }
    for (folder, more, code) in [
        ("甲", json!({"repo_id": "ko"}), "blocked"),
        (
            "甲",
            json!({"branch": "none", "repo_id": "x"}),
            "invalid_input",
        ),
        ("ない", json!({"repo_id": "x"}), "invalid_input"),
        ("甲", json!({"repo_id": "大"}), "invalid_input"),
    ] {
        refused(
            &own,
            add,
            &[],
            with(new("新", &place.path(folder)), more),
            code,
        );
    }
    // 割り当てたものは、場所か枝を変えるときに、同じIDをもう一度渡す
    let edit = |more: Value| with(json!({"branch": "main"}), more);
    refused(&own, "collection edit", &["甲"], edit(json!({})), "blocked");
    refused(
        &own,
        "collection edit",
        &["甲"],
        edit(json!({"repo_id": "kara"})),
        "blocked",
    );
    refused(
        &own,
        "collection edit",
        &["甲"],
        json!({"repo_id": "ko"}),
        "invalid_input",
    );
    let done = run(
        &own,
        "collection edit",
        &["甲"],
        edit(json!({"repo_id": "ko"})),
    );
    assert_eq!(done["branch"], "main");
}

#[test]
fn only_what_is_given_is_changed() {
    let place = place();
    let own = person(&place);
    let (one, other) = (repository(&place, "甲"), repository(&place, "乙"));
    let edit = "collection edit";
    let mut now = run(&own, "collection add", &[], new("一", &one));
    now.as_object_mut().unwrap().remove("first_rules");
    run(&own, "collection add", &[], new("二", &other));
    git(&place, &["clone", "-q", "甲", "写し"]);
    for more in [
        json!({"name": "三"}),
        json!({"place": place.path("写し")}),
        json!({"ai": {"all": "deny", "except": {"claude": "allow"}}, "external": "limited"}),
        json!({"rules": [{"pattern": "*.md", "class": "report", "external": "public"}]}),
    ] {
        let name = now["name"].as_str().unwrap().to_owned();
        let done = run(&own, edit, &[&name], more.clone());
        now = with(now, json!({"made": false}));
        now = with(now, more);
        now["ref"] = format!("collection:{}", now["name"].as_str().unwrap()).into();
        if now["rules"].as_array().unwrap().len() == 1 {
            now["rules"][0]["ai"] = Value::Null;
            now["classes"] = json!(["report"]);
        }
        assert_eq!(done, now);
    }
}

#[test]
fn what_cannot_be_registered_is_refused() {
    let place = place();
    let own = person(&place);
    let (one, other) = (repository(&place, "甲"), repository(&place, "乙"));
    let edit = "collection edit";
    run(&own, "collection add", &[], new("三", &one));
    run(&own, "collection add", &[], new("二", &other));
    let rule = |own: &str| json!({"rules": [{"pattern": own, "class": "report"}]});
    #[rustfmt::skip]
    let bad = [
        (json!({"name": "三"}), "invalid_input"),
        (json!({"name": "二"}), "blocked"),
        (json!({"place": other}), "blocked"),
        (json!({"branch": "none"}), "invalid_input"),
        (json!({"place": "relative"}), "invalid_input"),
        (json!({"name": "改\n行"}), "invalid_input"),
        (json!({"name": "字".repeat(81)}), "invalid_input"),
        // WMHの報告と文書の欄の名前
        (json!({"name": "wmh"}), "invalid_input"),
        (json!({"rules": []}), "invalid_input"),
        (json!({"rules": vec![rule("a")["rules"][0].clone(); 51]}), "invalid_input"),
        (json!({"rules": [{"pattern": "a", "class": "tool"}]}), "invalid_input"),
        (json!({"rules": [{"pattern": "a", "class": "report", "size": 1}]}), "invalid_input"),
        (json!({"name": format!("sk-ant-{}", "a".repeat(30))}), "blocked"),
        (rule(&format!("sk-ant-{}/**", "a".repeat(30))), "blocked"),
    ];
    for (input, code) in bad {
        refused(&own, edit, &["三"], input, code);
    }
    for own_rule in [
        "", "/a", "a/", "a//b", "../a", "a/./b", "a**", "C:/a", "a\\b", " a",
    ] {
        let message = refused(&own, edit, &["三"], rule(own_rule), "invalid_input");
        assert!(message.contains("rules の1番目"), "{own_rule}: {message}");
    }
    refused(&own, edit, &["ない"], json!({"name": "四"}), "not_found");
    let mut lacking = new("五", &other);
    lacking.as_object_mut().unwrap().remove("ai");
    let message = refused(&own, "collection add", &[], lacking, "invalid_input");
    assert!(message.contains("公開範囲"));
}

/// 今のDBが読めれば、今の登録のまま。読めなければ、控えの後の不可を広く当て、そのことを、試すときにも示す
#[test]
fn kbp_34_restoring_keeps_registrations_or_tells_it_is_too_strict() {
    let place = place();
    let own = person(&place);
    let me = me();
    let [one, two] = ["甲", "乙"].map(|name| repository(&place, name));
    run(&own, "collection add", &[], new("一", &one));
    let made = own.ok("backup create", &["--as", &me], None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap();
    let mut rules = json!([{"pattern": "内/**", "class": "report", "ai": {"all": "allow", "except": {"codex": "deny"}}},
                           {"pattern": "**", "class": "document"}]);
    run(&own, "collection edit", &["一"], json!({"rules": rules}));
    run(&own, "collection add", &[], new("二", &two));
    let args = ["--as", &me, "--backup", backup];
    let list = || own.ok("collection list", &["--as", &me], None)["data"]["items"].take();
    let restore = |more: &[&str]| {
        let done = own.ok("backup restore", &[&args[..], more].concat(), None);
        let codes: Vec<_> = done["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|own| own["code"].clone())
            .collect();
        let told = codes.contains(&json!("collection_too_strict"));
        (done["data"]["reapplied"]["collections"].clone(), told)
    };
    let before = list();
    assert_eq!(restore(&["--dry-run"]), (Value::Null, false));
    assert_eq!(restore(&[]), (Value::Null, false));
    assert_eq!(list(), before);

    // 今のDBが読めない。控えにある登録に、型の分だった不可を、全体にも当てる
    ruin(&place);
    assert_eq!(restore(&["--dry-run"]), (json!(["一"]), true));
    assert_eq!(restore(&[]), (json!(["一"]), true));
    let now = list();
    assert_eq!(now.as_array().unwrap().len(), 1);
    assert_eq!(
        now[0]["ai"],
        json!({"all": "allow", "except": {"codex": "deny"}})
    );
    assert_eq!(now[0]["rules"].as_array().unwrap().len(), 4);
    // 人が、元の決め方に直せる
    rules[1]["ai"] = json!({"all": "allow"});
    run(
        &own,
        "collection edit",
        &["一"],
        json!({"ai": {"all": "allow"}, "rules": rules}),
    );
}

/// KBP-41。同じリポジトリか同じ名前の登録を同時に行うと、一つだけが通る
#[test]
fn kbp_41_two_registrations_at_once_keep_only_one() {
    let place = place();
    let own = person(&place);
    let me = me();
    let add = |name: &str, folder: &str| {
        let input = new(name, folder).to_string();
        own.call("collection add", &["--as", &me], Some(&input))
    };
    let folders = ["甲", "乙", "丙"].map(|name| repository(&place, name));
    let same_repository = at_once(|| add("一", &folders[0]), || add("二", &folders[0]));
    let same_name = at_once(|| add("三", &folders[1]), || add("三", &folders[2]));
    for done in [same_repository, same_name] {
        let at = usize::from(done[0]["ok"] != true);
        assert_eq!(
            (&done[at]["ok"], &done[1 - at]["error"]["code"]),
            (&json!(true), &json!("blocked")),
            "{done:?}"
        );
    }
}

/// KBP-19。登録を変える、外す、凍結するのは、人だけ。エージェントと代理が行うと断り、登録は変わらない
#[test]
fn kbp_19_an_agent_cannot_change_a_collection() {
    let place = place();
    let folder = repository(&place, "甲");
    let own = person(&place);
    run(&own, "collection add", &[], new("一", &folder));
    let args = ["--as", &me(), "--name", "係", "--kind", "agent"];
    own.ok("actor add", &args, None);
    let agent = place.with(&[("KBP_ACTOR", "name:係"), ("KBP_FOR", "ai:claude")]);
    let kept = own.ok("collection list", &["--as", &me()], None)["data"].take();
    let proxy = ["一", "--as", &me(), "--decided-by", &me()];
    for (op, input) in [
        ("collection edit", Some(r#"{"name":"二"}"#)),
        ("collection remove", None),
        ("collection freeze", None),
    ] {
        agent.refused(op, &["一"], input, "needs_person");
        own.refused(op, &proxy, input, "needs_person");
    }
    assert_eq!(
        own.ok("collection list", &["--as", &me()], None)["data"],
        kept
    );
}

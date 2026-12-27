//! WMHとACZの代役。この試験の実行ファイルを `wmh` と `acz` の名前で置くと、隣の `world.json` から答える。
//! 会話は変わらず、どのTurnも送れる。

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::common::Place;
use crate::common::world::{ADMIN, AUTOMATION};

pub const DOC: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT1";

/// `no` 番目の、失敗した実行の報告
pub fn report(no: u64) -> String {
    format!("wmh:report/01QAP85N20TS9V05PV3PMF{no:04}")
}

pub struct World<'a>(&'a Place);

impl<'a> World<'a> {
    /// 代役と、その場所の設定を置く。報告は100件
    pub fn new(place: &'a Place, doc: (&str, &str)) -> Self {
        let folder = place.dir.join("bin");
        fs::create_dir_all(&folder).unwrap();
        let from = std::env::current_exe().unwrap();
        let [wmh, acz] = ["wmh", "acz"].map(|name| {
            let to = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if fs::hard_link(&from, &to).is_err() {
                fs::copy(&from, &to).unwrap();
            }
            to
        });
        let config = place.root_of("APPDATA");
        fs::create_dir_all(&config).unwrap();
        let text = format!(
            "wmh = {}\nacz = {}\npeer_wait_seconds = 600\nlock_wait_seconds = 600\n",
            json!(wmh),
            json!(acz)
        );
        fs::write(config.join("kbp.toml"), text).unwrap();
        let allow = json!({"all": "allow", "except": {}});
        let record = |state: &str, newest: Option<u64>, title: &str, body: &str| json!({"state": state, "newest": newest, "ai": allow, "title": title, "body": body});
        let mut records = json!({ DOC: record("current", Some(1), doc.0, doc.1) });
        for no in 0..100 {
            records[report(no)] = record("accepted", None, "配る前の失敗", "位置が残っていた。");
        }
        let own = json!({"records": records, "log": []});
        fs::write(folder.join("world.json"), own.to_string()).unwrap();
        Self(place)
    }

    /// WMHの側で、記録の項目を変える。変化にも出る
    pub fn set(&self, id: &str, name: &str, value: Value, kind: &str) {
        let path = self.0.dir.join("bin/world.json");
        let mut own: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        own["records"][id][name] = value;
        own["log"].as_array_mut().unwrap().push(json!([id, kind]));
        fs::write(path, own.to_string()).unwrap();
    }
}

/// 代役として答える
pub fn answer(program: &Path) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = program.with_file_name("world.json");
    let world: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let option = |name: &str| {
        let at = args.iter().position(|own| own == name)?;
        Some(args[at + 1].as_str())
    };
    let wmh = program.file_stem().unwrap() == "wmh";
    let data = match &*args[0] {
        "changes" => {
            let log = world["log"].as_array().unwrap();
            let log = if wmh { &log[..] } else { &[] };
            let after = option("--after").and_then(|own| own.split_once(':'));
            let from = after.map_or(log.len(), |own| own.1.parse().unwrap());
            let items = log[from..].iter();
            let items = items.map(|own| json!({"ref": own[0], "type": own[1], "source": null}));
            let position = format!("01QAP30VM0WSGZ9J9NX2JTGCT9:{}", log.len());
            json!({"position": position, "items": items.collect::<Vec<_>>()})
        }
        "list" => {
            let docs = [json!({"ref": DOC})];
            json!({"items": docs[usize::from(args[1] != "doc")..]})
        }
        op => {
            // 尋ねられた参照。`--as` の担当は除く
            let refs = args
                .windows(2)
                .filter(|own| own[0] != "--as")
                .map(|own| &own[1]);
            let refs = refs.filter(|own| own.starts_with("wmh:") || own.starts_with("acz:thread/"));
            let items: Vec<Value> = refs.map(|own| item(&world, own, op == "show")).collect();
            json!({"items": items})
        }
    };
    let more = json!({"limited": 0, "withheld": 0, "next": null});
    println!(
        "{}",
        json!({"contract": "0.9", "ok": true, "data": data, "more": more})
    );
    ExitCode::SUCCESS
}

fn item(world: &Value, name: &str, whole: bool) -> Value {
    if name.starts_with("wmh:actor/") {
        let kind = match name {
            ADMIN => "person",
            AUTOMATION => "automation",
            _ => "agent",
        };
        return json!({"ref": name, "status": "ok", "actor_kind": kind, "state": "active"});
    }
    let allow = json!({"all": "allow", "except": {}});
    if let Some((_, turn)) = name.split_once("#turn=") {
        let turn: u64 = turn.parse().unwrap();
        let turns = [json!({"no": turn, "state": "completed", "undone": false, "ai": allow})];
        return json!({"ref": name, "status": "ok", "title": "会話", "summary": null, "state": "completed",
                      "version": null, "current_version": null, "ai": allow, "external": "none", "turns": turns});
    }
    let (id, version) = name.split_once('@').unwrap_or((name, ""));
    let own = &world["records"][id];
    let version: Option<u64> = version.parse().ok();
    let mut item = json!({"ref": name, "status": "ok", "title": own["title"], "summary": "要点",
        "state": own["state"], "version": version.or(own["newest"].as_u64().filter(|_| whole)),
        "current_version": own["newest"], "ai": own["ai"], "external": "none",
        "updated_at": "2030-04-01T10:00:00.000Z"});
    if whole {
        item["detail"] = json!({"body": own["body"], "checked": "確かめた", "unchecked": null});
    }
    item
}

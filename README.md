# Knowledge Broker Poseidon（KBP）

[English](README.en.md)

経験や資料から得た知識を、必要な場面で再利用できる形に整えて提供するコマンドのツールです。人だけでも、AIエージェントと一緒でも使えます。今回の作業に当てはまる知識を示し、短い要点から根拠と原本まで順にたどれるようにします。

**開発中です。今動くのは、領域と担当を作り、気づきを投入して片付け、資料・道具・スキルを台帳に載せ、Gitのリポジトリを文書の取り込み元に登録して索引を作り、変更案を書き、中身を見て採否を決めることで知識を作り、人の番を確かめ、作業に当てはまる知識を示し、控えを取って戻す所までです。語で探す操作（`search`）は、まだありません。**

## 今できる操作

```sh
kbp version
kbp init --admin-name "<自分の名前>"
kbp actor add --as "name:<自分の名前>" --name "<担当の名前>" --kind agent
kbp actor list
kbp capture --as "name:<自分の名前>" --body "<気づき>" --basis <元にした投入>
kbp entry list
kbp entry drop <投入>... --reason "<理由>" --as "name:<自分の名前>"
kbp source add --as "name:<自分の名前>" --class tool --title "<名前>" --summary "<用途>" --place "<場所>"
kbp source version <資料@今の版> --as "name:<自分の名前>" --input <ファイル>
kbp source list --class tool
kbp proposal template --target <知識@版>
kbp proposal check --file <変更案のファイル>
kbp proposal add --as "name:<自分の名前>" --file <変更案のファイル>
kbp proposal revise <変更案@今の版> --as "name:<自分の名前>" --file <変更案のファイル>
kbp proposal withdraw <変更案@今の版> --as "name:<自分の名前>"
kbp proposal list
kbp proposal show <変更案>
kbp proposal accept <変更案@今の版> --expect <更新番号> --as "name:<自分の名前>" --for human
kbp proposal return <変更案@今の版> --expect <更新番号> --reason "<理由>" --as "name:<自分の名前>" --for human
kbp proposal reject <変更案@今の版> --expect <更新番号> --reason "<理由>" --as "name:<自分の名前>" --for human
kbp evidence add <知識@今の版> --ref <根拠の参照> --role 裏付け --depth 原文と照合 --as "name:<自分の名前>" --for human
kbp example add <知識@今の版> --show <出るべき作業の題> --as "name:<自分の名前>"
kbp example test
kbp inbox --as "name:<自分の名前>" --for human
kbp mark add <知識> --reason "<理由>" --as "name:<自分の名前>"
kbp mark clear <知識> --reason "<理由>" --as "name:<自分の名前>"
kbp visibility <投入か資料か知識か変更案>... --ai allow,codex=deny --reason "<理由>" --as "name:<自分の名前>" --for human
kbp match --title "<作業の題>" --purpose "<目的>" --scope "<範囲>"
kbp kinds
kbp show <投入か資料か知識か変更案>...
kbp resolve <参照>...
kbp links <参照>...
kbp backup create --as "name:<自分の名前>"
kbp backup list
kbp backup verify <控えの番号>
kbp backup restore --as "name:<自分の名前>" --for human --backup <控えの番号> --dry-run
kbp export --as "name:<自分の名前>" --to <まだないファイルの絶対パス>
kbp collection add --name "<取り込み元の名前>" --place <リポジトリの根元の絶対パス> --branch main --ai allow,codex=deny --as "name:<自分の名前>" --for human
kbp collection edit <取り込み元の名前> --name "<新しい名前>" --as "name:<自分の名前>" --for human
kbp collection remove <取り込み元の名前> --as "name:<自分の名前>" --for human
kbp collection list --as "name:<自分の名前>" --for human
kbp sync
```

- `kbp --help` で操作の一覧を、`kbp <操作> --help` で、その操作の指定を示します。
- `init` は、データの置き場所を決め、最初の人を作ります。置き場所は、`--data`、環境変数 `KBP_DATA`、設定ファイル `cosmos.toml`、OSごとの決まった場所の順に見ます。`cosmos.toml` がなければ、作って場所を書きます。
- `--kind` は `person`、`agent`、`automation` のどれかです。
- `capture` は、本文、挙げる参照（`--refs`）、本文を書く元にした参照（`--basis`）、どのAIに送ってよいか（`--ai allow,codex=deny` の形）を受けます。`--basis` に挙げたものと、環境変数 `KBP_AI` で渡された会話の値より、緩い値にはなりません。元に挙げられるのは、今は、ほかの投入、資料、知識、変更案です。WMH、ACZ、Gitのものは、まだ挙げられません（`unsupported`）。変更案の根拠でも同じです。投入のほかは、`kbp:source/<ID>@2` のように、版まで書きます。
- `entry list` は、まだ変更案に使っていない投入を、新しい順に10件ずつ返します。`--state` で、使用済み（`used`）と不要（`dropped`）も見られます。変更案を採用すると、元か根拠に挙げた投入は使用済みになり、`show` で、どの変更案に使ったかが分かります。使わないことにした投入は、`entry drop` で、理由を付けて不要にします。
- `source add` は、道具（`tool`）、スキル（`skill`）、論文（`paper`）、動画（`video`）、音声（`audio`）、画像（`image`）、ファイル（`file`）を台帳に載せます。種類、題、用途か要点、場所が要ります。注意（`--caution`）、利用条件（`--terms`）、版の確かめ方（`--version-check`）、自作の印（`--own`）は省けます。目次（`toc`）とファイルの照合値（`files`）は、`--input` で渡します。ファイルの中身は読みません。利用者のフォルダは `<home>` と書きます。

  ```json
  {"class": "paper", "title": "…", "summary": "…", "place": "<home>/papers/a.pdf",
   "toc": [{"heading": "1 はじめに", "place": "#page=1"}],
   "files": [{"name": "a.pdf", "sha256": "<64文字の16進>", "bytes": 120000}]}
  ```

- `source version` は、項目の全部を渡し直して、新しい版を作ります。前の版は残り、`<資料>@1` のように版を付ければ開けます。渡した版が今の版でなければ断ります。`--ai` を省くと前の版の値を引き継ぎ、前より緩くできるのは、人が本人として行うとき（`--for human`）だけです。
- `source list` は、今の版を、新しく登録した順に10件ずつ返します。`--limit` で50件まで増やし、続きは `--after` で取ります。`--class` で絞ると、送れない資料の件数を示しません。`entry list` と `proposal list` でも、絞れば同じです。
- 変更案は、[詳細設計の4章](docs/detail.md#書き方)の形のMarkdown（`--file`）か、同じ項目のJSON（`--input`）で書きます。種類は、新規（`new`）、改訂（`revise`）、根拠、関係、照合例の変更（`link`）、廃止（`retire`）、公開範囲を緩めること（`scope`）、辞書の語の変更（`words`）です。
- 新規と改訂では、`topics` に書いた対象の語の同義語（略称、英語名、表記の違い）を、`words` で足せます。`- {"topic": "撮影日", "add": ["撮った日", "EXIF"]}` のように、1語を1行で書きます。採用すると `match` で使われ、採用を取り消すと外れます。一つの同義語は、一つの対象の語だけに結べます。足した変更案を送れない相手には、その同義語は使われず、あることも示しません。
- 同義語を外すか付け替えるときと、作業の種類を拾う語を変えるときは、種類が `words` の変更案を書きます。`words` に、`{"topic": "撮影日", "add": ["撮った日"], "remove": ["日時"]}` か `{"work": "修正", "add": ["治す"], "remove": ["直し"]}` を並べます。外してから足すので、ある語から別の語へ、一度に付け替えられます。別の担当が採用し、影響が「大」の知識が使う対象の語から同義語を外すときは、人だけが採用できます。
- 照合例は、知識が出るべき作業（`show`）と、出るべきでない作業（`hide`）の題です。方法では、新規の変更案に一つ以上ずつ書きます。後から足すときは `example add <知識@今の版> --show <文>` か `--hide <文>` で、エージェントが一人でもできます。外すときは、`show` で分かるIDを `link` の変更案の `remove_examples` に書き、別の担当が採用します。
- 採用のときに、すべての例を試し、通っていた例が一つでも外れれば断ります。どの例が外れるかは `missing` に出ます。送れない例のときは、あることだけを示します。足した時点で外れている例は断らず、知識に見直しの印（`example`）を付けます。`example test` で、外れている例の一覧を見られます。知識を渡すと、その知識の例の全部を試します。
- `proposal check` は、何も保存せずに、機械検査の結果を全部返します。`proposal add` は、一つでも外れれば断ります。どちらも、似た知識を `similar` に5件まで添えます。本文の `[Quote] 「引用文」（参照）` と、根拠の抜粋は、投入、知識、変更案にそのままあるかを確かめます。WMH、ACZ、Gitのものと、台帳にない論文などの中身は、まだ照らせないので、その場所を `not_checked_at` に示します。照合例は、採用したとして試し、作る知識の例が通るかと、今ある知識の通っていた例が外れないかを見ます。直すと新しい版ができ、前の版は残ります。
- `proposal template` は、書き方のひな形を返します。`--target` を付けると、その版の内容が入るので、直して、何を変えるか（`about`）と理由（`reason`）を埋めれば、改訂の変更案になります。`--action words` では `--target` は要りません。`--action link`、`--action retire` では対象だけが、`--action scope` では対象と今の公開範囲が入ります。
- `proposal list` は、確認待ちと差し戻しの変更案を、新しい順に10件ずつ返します。`--state` と `--action` で絞り、続きは `--after` で取ります。
- `proposal show` は、変更案の全体を返します。変わる項目の前と後、理由、根拠、機械検査の結果、似た知識、要る判断（`needed`）、だれがいつなぜ決めたか（`decisions`）が分かります。採否が決まった後も、前の版（`<変更案>@1`）も開けます。読む相手に送れない項目は伏せ、その名前を `hidden` に並べます。題、状態、更新番号（`rev`）だけなら、`resolve` でも分かります。
- `proposal accept` は変更案を採用し、知識を作るか変えます。`proposal return` は差し戻し、`proposal reject` は却下で、どちらも理由が要ります。`--expect` には、見ていた変更案の更新番号を渡します。変更案か対象の知識が、先に変わっていれば断ります。
- `proposal add --accept` は、変更案を出すのと同時に採用します。採用できなければ、変更案も残しません。`evidence add` は、根拠を1件足す変更案を、同じように出して採用します。指す先を `#line=3-5` のように行で示し、抜粋（`--excerpt`）を省くと、その行を写します。
- エージェントは、自分が書いた変更案を採用できません。小さな誤字の直しと、根拠か照合例を足すだけの変更は除きます。影響が「大」の知識を弱める変更と、新しい根拠のない矛盾の決着は、人だけが採用できます。人が決めるときは、`--for human` を付けます。
- 人が会話で答えた採否は、エージェントが代わりに記録できます。`proposal accept`、`return`、`reject` に、判断した人（`--decided-by`）と、その発言を示す参照（`--source`。会話なら `acz:thread/<ID>#turn=<番号>`）を付けます。`proposal show` の `decisions` に、判断した人、記録したエージェント、発言が残り、本人が確かめるまで `proxy` が `unreviewed` になります。人のほかの判断は記録できません。自分を書けば、代理ではなく、本人の判断になります。本人だけが行う操作（`review`、`export` など）と、公開範囲を緩める変更は、代わりに記録できません。
- `review` は、自分の判断として記録されたものを、本人が確かめます。`decisions` の `record` を渡し、認める（`confirm`）か、理由を付けて取り消します（`cancel`）。認めるのは50件までまとめてでき、取り消しは1件ずつ行います。採用を取り消すと、知識を採用の前に戻し、変更案は差し戻しになります。後からほかの変更があって戻せなければ、何も消さずに、何が変わっていたかを `not_restored` で知らせ、知識に見直しの印を付けます（`words` には、印を付ける知識がありません）。

  ```sh
  echo '{"items": [{"record": "<記録の番号>", "action": "cancel", "reason": "<理由>"}]}' |
    kbp review --input - --as "name:<自分の名前>" --for human
  ```

- `inbox` は、人の番を並べます。人だけが採用できる変更案と、自分の判断として記録され、まだ確かめていないものです。影響が「大」の知識が伏せられると、「元に戻す」変更案もここに並びます。採用すれば戻り、却下すれば伏せたままになります。どちらも、本人だけが決められ、代わりには記録できません。知識ごとに一つだけで、KBPが今の状態に合わせて直すか取り下げるので、差し戻し、直し、取り下げはできません。採用で公開範囲が狭まる変更案では、前と後にそのことも出ます。何をするか、前と後、理由を、1件2KB以内で返します。長い文章は、終わりを「…」にして縮めるので、全体は `proposal show` で見ます。
- 見直しの印は、反例（`counter`）か矛盾の関係（`conflict`）が足された知識と、元にしたものの公開範囲が厳しくなった知識（`scope`）、照合例が外れた知識（`example`）に、自動で付きます。気になる知識には、`mark add` で、理由を付けて印（`manual`）を付けられます。`show` の `marks` に種類が、`mark_notes` に理由、付けた人、日時が出ます。直したことを確かめたら、`mark clear` で消します。`--kind` で種類を選べます。改訂しても、自動では消えません。
- `visibility` は、どのAIに送ってよいか（`--ai`）と、外部に出してよいか（`--external`）を厳しくします。だれでも行え、理由は省けます。それを元に書いたものにも伝わり、変わったものを返します。影響が「大」の知識が伏せられたら、元に戻すかを人に尋ねる変更案ができ、`restore_proposed` で知らせます。採用、置き換え、取り消しのどの道でも、本人が認めた範囲より狭まっていれば尋ねます。本人として直に伏せた分、本人として採用した変更案で狭まった分、却下した分は、認めたものとして、もう尋ねません。版を省くと、知識、資料、変更案のすべての版に効き、版を付ければ、その版だけに効きます。投入、資料、変更案は、人が `--for human` を付ければ緩められます。緩むのは、指した版（省けば今の版）だけです。知識を緩めるときは、`scope` の変更案を出し、人が採用します。採用で緩むのは、案を書いたときの値から緩めた分だけで、その後に不可になったものは保たれます。
- だれが決められるかの細かい決まりは、[詳細設計の4章](docs/detail.md#誰が決めるか)にあります。
- 鍵の形をした文字列があれば、場所だけを知らせて断ります。秘密でなければ、`--secret-checked` を付けて送り直します。
- `match` は、題、目的、範囲の文から、対象の語とその同義語などを拾い、当てはまる知識の見出しを、理由を付けて10件まで返します。対象の語と作業の種類が合えば「一致」（`match`）、足りないか分からない所があれば「要確認」（`check`）です。作業の種類（`--works`）と対象の語（`--topics`）は、指定もできます。作業の種類の一覧は `kinds` で見られます。送れない知識は、あることも示しません。
- `show` は投入、資料、知識、変更案の全体を、`resolve` は題と今の状態を、50件まで返します。知識（`kbp:knowledge/<ID>`）では、有効性、置き換え先、関係、役割ごとの根拠の件数も分かります。版を省くと、今の版を開きます。
- `links` は、その参照を、本文の元、発端、根拠にしている投入、知識、変更案を、結び方ごとに返します。知識は、今の版と、取り消していない根拠だけが対象です。変更案は、発端だけは前の版の分も返します。
- 指す先を送れない根拠は、そのリンクだけを伏せ、件数にも入れません。置き換え先や関係など、読めるものの中に出るほかの参照も、指す先を送れなければ伏せ、項目の名前を `hidden` に並べます。送れない対象を `links` に渡すと、使われているかも示さずに断ります。
- 読む相手は `--for` か環境変数 `KBP_FOR` で示し（`ai:claude`、`human` など）、省くと、すべてのAIに送ってよいものだけを返します。`human` には `--as` も要ります。
- `KBP_AI` に `@<ファイル>` を渡すと、AIに返したものの値を、返す前に書き足します。`links`、`source list`、`proposal list`、似た知識では、会話の今の値を厳しくするものは、題を出さずに `restricted` に分けます。`--show-restricted` で題も返します。`match` は分けずに返し、会話がどのAIに送れなくなるかを `conversation_stricter` で知らせます。
- `init` のほかの変更の操作は、`--dry-run` を付けると、結果だけを返し、何も保存しません。
- 控えは、その日の最初の変更の前にも自動で作ります。`backup create --to <フォルダ>` で、ほかの場所へも写せます。写した控えから戻すときは、`--backup` の代わりに `--place <ファイル>` を渡します。
- `backup restore --dry-run` は、戻すと失われるものと、当て直せないものを示すだけで、何も変えません。`--dry-run` を外すと戻します。戻す前の内容は、控えとして残ります。戻して失われた版は、`resolve` と `show` で `lost` になり、その番号を別の内容に使うことはありません。
- `collection add` は、Gitのリポジトリの枝を、文書の取り込み元に登録します。人だけができ、公開範囲（`--ai`）は必ず要ります。パスの型ごとの分類と公開範囲は、`--input` の `rules` で渡します（例：`{"pattern": "docs/design/**", "class": "design", "ai": {"all": "deny"}}`）。省くと、初めに用意した型を使います。複製とworktreeは、同じリポジトリとみなします。
- `sync` は、登録した枝の最新のコミットからMarkdownを読み、索引を合わせます。変わったものだけを読み、足した、変えた、外した件数と、入れなかったものの訳を返します。取り込み元の名前を渡すと、それだけを読みます。読めない取り込み元の文書は、前のまま残ります。`--rebuild` を付けると、全部を読み直します。索引から探す操作は、まだありません。
- `export` は、全部の表の全部の行を、1行に1件のJSONで書き出します。本文も、公開範囲によらずすべて入るので、人が本人として行うときだけ使えます。今あるファイルは上書きしません。
- `--json` を付けると、標準出力にJSONを一つだけ返します。長い入力は `--input <ファイル>` か `--input -` で渡します。
- 変更の操作は、始める前に、標準エラーへ `op: <操作ID>` を出します。途中で切れたら、同じ指定に `--op <操作ID>` を足して送り直せば、二重には行われません。
- Work Manager Hades（WMH）につなぐときは、WMHの管理者と、自動処理の担当を渡します。

  ```sh
  kbp init --admin wmh:actor/<管理者のID> --automation wmh:actor/<自動処理の担当のID>
  ```

  もう名前で始めた領域は、`kbp actor link --as "name:<自分の名前>" --name "<自分の名前>" --actor wmh:actor/<自分のID> --automation wmh:actor/<自動処理の担当のID>` でつなぎます。担当の種別は、`wmh` に尋ねて確かめます。つないだ後は、変更のたびに、操作する人が活動中かも尋ねます。`wmh` は、設定ファイル `kbp.toml` の `wmh = "<絶対パス>"`、なければ `PATH` から探します。返事を待つのは、初めの値で2秒までです（`peer_wait_seconds`）。

## できるようにすること

- 作業の始めに、当てはまる知識を理由と一緒に示す。
- 要点、節、根拠、原本の順に、必要な所まで読む。
- 知識の変更は変更案にし、確かめてから採用する。前の版は残す。
- 各リポジトリの設計文書と過去の報告を横断して探す。
- 「どのAIのプロバイダに送ってよいか」を持ち、それを元にした知識へ引き継ぐ。
- 誤って書いた秘密を、控えの中まで消す。

## 文書

| 場所 | 内容 |
|---|---|
| [docs/design.md](docs/design.md) | 考え方と範囲 |
| [docs/detail.md](docs/detail.md) | 詳細設計。変更案、照合、公開範囲、守る決まり |
| [docs/reasons.md](docs/reasons.md) | 決めた理由 |
| [docs/proof-trial.md](docs/proof-trial.md) | 証明の道具を試した結果 |
| [docs/archive-format.md](docs/archive-format.md) | 廃止した製品の記録の写しの形と、確かめ方 |
| [contracts/KBP-IO.md](contracts/KBP-IO.md) | 命令の入出力の形と例 |

## ほかの製品

単独で使えます。目標と作業を管理する Work Manager Hades、エージェントを動かす Agent Commander Zeus とつなぐこともできます。

## 開発

確認は `python -I -B tools/check.py` で流します（詳しくは [AGENTS.md](AGENTS.md)）。不具合の報告は [CONTRIBUTING.md](CONTRIBUTING.md) を見てください。

## ライセンス

Apache License 2.0。著作権者は haku-noir です。

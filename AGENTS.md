# AGENTS.md

KBPのソースと設計の文書を置くリポジトリです。公開するので、最初のコミットから、公開できる内容だけを入れます。一度公開した内容は取り消せません。

## 守ること

- PCの絶対パス、ユーザー名、個人名、メールアドレス、鍵、実際の記録や会話、実データの件数を入れない。例は `<home>` と架空の値で書く。
- 試験と見本は架空にする。検査で見つかるべき見本は、実行時に組み立てる。
- 文書は今の状態だけを書く。経緯はコミット本文に書く。
- `docs/detail.md` の決まりの番号（KBP-n）は振り直さない。
- `contracts/` は写しなので直さない。直すときは、原本のあるリポジトリ（Integration Guardian Kronos）で直し、新しい番号の束を写す。
- `crates/kbp-rules` は入出力に触れない。時刻、ID、参照を開いた結果は、呼ぶ側が渡す。
- 部品を足すときは、ライセンスが `tools/check.py` の一覧に収まることを確かめる。
- コミット文は日本語で書く。
- `main` に取り込む前と push の前に、`repo-guard history` を流す（`tools/check.py` に含まれる）。

## 使い始め

語の一覧（入れてはいけない語を1行に1語。リポジトリの外に置く）を用意して、フックを有効にします。

```sh
cargo run --manifest-path tools/repo-guard/Cargo.toml -- install --words <語の一覧>
```

## 確認

要るのは Rust と Python 3.12 以上です。リポジトリの根元で流します。Unix では `python3` にします。

```sh
python -I -B tools/check.py
```

書式、clippy、試験、写しの形、約束の写し、部品のライセンス、判断の規則の部品、`repo-guard tree` と `history` を順に流し、一つでも失敗すれば終了コード1です。語の一覧や作者のアドレスがない環境（CI）では、`--without-words` と `--without-identity` を付けます。

## フォルダ

| 場所 | 役割 |
|---|---|
| `docs/` | 設計の文書 |
| `crates/kbp-rules/` | 判断の規則。入出力なし |
| `crates/kbp-store/` | 保存の土台。場所と設定、変更の鍵、原本のDB、変更をまとめて保存する所、控えと、控えの後の記録、控えから戻す所、公開範囲の値、変化を読む所 |
| `crates/kbp/` | `kbp` コマンド。引数、入力、場所、返事の形。WMHに尋ねる所は、実行ファイルから渡す |
| `contracts/` | 製品どうしの約束、入出力の形、例、試験データの写し |
| `archive/` | 廃止した製品の記録の写し：形の部品、検査、架空の見本 |
| `tools/check.py` | 確認を順に流す。試験は `tools/test_check.py` |
| `tools/repo-guard/` | コミットしてはいけないものの検査 |
| `.githooks/` | コミット前とコミット文のフック |

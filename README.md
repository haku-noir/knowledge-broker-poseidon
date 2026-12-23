# Knowledge Broker Poseidon（KBP）

[English](README.en.md)

経験や資料から得た知識を、必要な場面で再利用できる形に整えて提供するコマンドのツールです。人だけでも、AIエージェントと一緒でも使えます。今回の作業に当てはまる知識を示し、短い要点から根拠と原本まで順にたどれるようにします。

**開発中です。まだ使えません。**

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

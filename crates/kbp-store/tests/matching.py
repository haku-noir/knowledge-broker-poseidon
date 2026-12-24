"""照合の参照用の実装（contracts/kbp-io/rules.py）で答える。使い方: python -I -B matching.py <rules.py のフォルダ>
標準入力に、1行に1件の問いを受け、同じ順に答えを返す。"""
import json
import sys

sys.path.insert(0, sys.argv[1])
import rules  # noqa: E402

sys.stdin.reconfigure(encoding="utf-8")
sys.stdout.reconfigure(encoding="utf-8")
for line in sys.stdin:
    own = json.loads(line)
    works, topics, rows = rules.match(own["text"], own["works"], own["topics"], own["knowledge"],
                                      own["given_works"], own["given_topics"])
    rows = [[key, result, [[r["axis"], r["name"], r["word"]] for r in reasons], [u["axis"] for u in unknown]]
            for key, result, reasons, unknown in rows]
    print(json.dumps([works, topics, rows], ensure_ascii=False))

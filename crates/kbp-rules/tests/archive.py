"""tests/archive.rs が呼ぶ。1行に1件の写しを受け、archive/archive_format.py の read_file の結果を返す。
`text` があればそのまま読み、なければ `head` と `records` を write_file で書いてから読む。"""
import json
import sys

sys.path.insert(0, sys.argv[1])
from archive_format import read_file, write_file  # noqa: E402

for line in sys.stdin.buffer:
    asked = json.loads(line)
    text = asked.get("text")
    if text is None:
        text = write_file(asked["head"], asked["records"])
    try:
        head, records = read_file(text)
        out = {"text": text, "head": head, "records": records}
    except Exception:
        out = {"text": text, "head": None, "records": None}
    sys.stdout.buffer.write((json.dumps(out) + "\n").encode("ascii"))

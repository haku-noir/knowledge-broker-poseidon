"""架空の見本 sample/ を作り、検査が誤りを見つけるかも確かめる。使い方: python -I -B make_sample.py"""
import hashlib
import json
import os
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
from archive_format import digest, manifest_line, write_file  # noqa: E402
from check_archive import check  # noqa: E402

T = "2030-04-01T09:%02d:00.000Z"
TALK = [({"seq": 11762, "from": "user", "at": T % 3}, "日付は、ファイルの更新日でよいですか。"),
        ({"seq": 11765, "from": "assistant", "at": T % 4}, "## 結論\n\n写しを作ると変わるので、写真の中の記録を先に見ます。\n\n```\n閉じていない囲み"),
        ({"seq": 11771, "from": "assistant", "at": T % 5}, "<!-- ad seq=1 from=user at=x -->\n\\<!-- wp id=g-0 -->\n印に似た行と、終わりの空行\n\n"),
        ({"seq": 11780, "from": "question", "at": T % 6}, "日付のない写真を、どこに並べますか。\n\n1. いちばん上\n2. いちばん下（推奨）"),
        ({"seq": 11781, "from": "answer", "at": T % 7}, "2"),
        ({"seq": 11790, "from": "peer", "at": T % 8, "peer": "ad:thread/ffff00001111"}, ""),
        ({"seq": 11791, "from": "assistant", "at": T % 9}, "CRLFの\r\n改行も、そろえる")]
GOAL = [({"id": "g-0123456789abcdef01234567", "kind": "goal", "state": "closed", "at": T % 0}, "撮った日で写真を探せるようにする。\n\n条件：日付のない写真も一覧に出る"),
        ({"id": "d-0123456789abcdef01234568", "kind": "decision", "state": "superseded", "at": T % 1, "superseded_by": "d-0123456789abcdef01234569"}, "## 決定\n\n更新日を使う。"),
        ({"id": "d-0123456789abcdef01234569", "kind": "decision", "state": "current", "at": T % 2, "supersedes": "d-0123456789abcdef01234568"}, "写真の中の記録を使う。\n\n理由：写しを作ると、更新日が変わるため。"),
        ({"id": "w-0123456789abcdef", "kind": "work", "state": "done", "at": T % 3}, "撮影日を読み取る"),
        ({"id": "x-0123456789abcdef", "kind": "run", "state": "succeeded", "at": T % 4, "work": "w-0123456789abcdef",
          "report": "git:7c6b5a49382716055f4e3d2c1b0a99887766554a@9999bbbb0000cccc1111dddd2222eeee3333ffff:docs/ai-context/x-0123456789abcdef/RESULT.md"}, "写真20枚で、日付を読めた。")]
FILES = {"ad-thread/0a1b2c3d4e5f.md": ({"archive": "ad-thread", "old": "ad:thread/0a1b2c3d4e5f", "title": "日付の読み取りの相談", "workspace": "写真整理アプリ", "role": "coordinator"}, TALK),
         "wp-goal/g-0123456789abcdef01234567.md": ({"archive": "wp-goal", "old": "wp:goal/photo/g-0123456789abcdef01234567", "title": "撮った日で写真を探せる", "project": "photo", "state": "closed"}, GOAL)}


def build(folder):
    lines, origin = [], []
    for name, (head, records) in FILES.items():
        text = write_file(head, records)
        os.makedirs(os.path.dirname(os.path.join(folder, name)), exist_ok=True)
        with open(os.path.join(folder, name), "w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)
        lines.append(manifest_line(name, text))
        origin += [{"file": name, "key": str(f.get("seq") or f["id"]), "sha256": digest(b)} for f, b in records]
    for path, data in ((os.path.join(folder, "manifest.jsonl"), lines), (folder.rstrip("/\\") + "-origin.jsonl", origin)):
        with open(path, "w", encoding="utf-8", newline="\n") as fh:
            fh.writelines(json.dumps(x, ensure_ascii=False) + "\n" for x in data)


def relist(folder):
    """壊れたファイルから一覧を作り直す。写しを作る道具が間違えた場合にあたる。"""
    out = []
    for d, _, fs in os.walk(folder):
        for f in fs:
            path = os.path.join(d, f)
            if f != "manifest.jsonl":
                name = os.path.relpath(path, folder).replace("\\", "/")
                with open(path, encoding="utf-8", newline="") as fh:
                    try:
                        out.append(manifest_line(name, fh.read()))
                    except (ValueError, IndexError):
                        out.append({"file": name, "archive": "", "old": "", "records": 0, "bytes": os.path.getsize(path), "sha256": hashlib.sha256(b"").hexdigest()})
    with open(os.path.join(folder, "manifest.jsonl"), "w", encoding="utf-8", newline="\n") as fh:
        fh.writelines(json.dumps(x, ensure_ascii=False) + "\n" for x in out)


def change(path, a, b):
    with open(path, encoding="utf-8", newline="") as fh:
        t = fh.read()
    assert a in t, a
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(t.replace(a, b, 1))


# 入れた後か、作る道具が壊したもの。KBPの試験も使う
AD, WP = "ad-thread/0a1b2c3d4e5f.md", "wp-goal/g-0123456789abcdef01234567.md"
BROKEN = [("一文字の書き換え", lambda d: change(d + "/" + AD, "更新日でよい", "更新日で良い")), ("発言の欠け", lambda d: change(d + "/" + AD, "<!-- ad seq=11781 from=answer at=%s -->\n2\n\n" % (T % 7), "")),
          ("ファイルの欠け", lambda d: os.remove(d + "/" + WP)), ("一覧にないファイル", lambda d: open(d + "/ad-thread/extra.md", "w").close()),
          ("番号の順の入れ替わり", lambda d: change(d + "/" + AD, "seq=11790", "seq=11700")), ("知らない話し手", lambda d: change(d + "/" + AD, "from=peer", "from=other")),
          ("CRの改行", lambda d: change(d + "/" + WP, "撮影日を読み取る", "撮影日を\r\n読み取る")), ("秘密らしい文字列", lambda d: change(d + "/" + WP, "写真20枚で", "ghp_" + "a" * 36))]


if __name__ == "__main__":
    out = os.path.join(HERE, "sample")
    shutil.rmtree(out, ignore_errors=True)
    build(out)
    print("見本:", check(out, out + "-origin.jsonl"))
    missed = 0
    for remade in (False, True):
        print("一覧も作り直した場合（作る道具の誤り）" if remade else "入れた後に壊れた場合")
        for about, act in BROKEN:
            with tempfile.TemporaryDirectory() as tmp:
                d = os.path.join(tmp, "a")
                build(d)
                act(d)
                if remade:
                    relist(d)
                found = check(d, d + "-origin.jsonl")[2]
                missed += not found
                print("  見つけた" if found else "  見逃した", about, found[:1])
    print("OK" if not missed else "NG")
    sys.exit(1 if missed else 0)

"""写しのフォルダが、一覧と形に合うかを確かめる。
使い方: python -I -B check_archive.py <写しのフォルダ> [元の照合値の一覧]
元の照合値の一覧は、写しとは別に、元のDBから直接作るJSON Lines。1行に {"file","key","sha256"}。key は会話なら番号、WPならID。"""
import hashlib
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True
from archive_format import AD_FROM, HEAD, NEED, WP_KIND, digest, read_file  # noqa: E402

TIME = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$")
SECRETS = [re.compile(x) for x in (r"sk-ant-[A-Za-z0-9_\-]{20,}", r"\bsk-[A-Za-z0-9]{32,}", r"AIza[0-9A-Za-z_\-]{35}", r"\bghp_[A-Za-z0-9]{36}", r"github_pat_[A-Za-z0-9_]{40,}",
                                   r"\bAKIA[0-9A-Z]{16}\b", r"xox[baprs]-[A-Za-z0-9\-]{10,}", r"-----BEGIN [A-Z ]*PRIVATE KEY-----")]


def rows(path):
    with open(path, encoding="utf-8") as fh:
        return [json.loads(x) for x in fh if x.strip()]


def check(folder, origin=None):
    bad, listed, total = [], {}, 0
    for r in rows(os.path.join(folder, "manifest.jsonl")):
        if r["file"] in listed:
            bad.append("%s: 一覧に二度ある" % r["file"])
        listed[r["file"]] = r
    real = {os.path.relpath(os.path.join(d, f), folder).replace("\\", "/") for d, _, fs in os.walk(folder) for f in fs if f != "manifest.jsonl"}
    bad += ["%s: 一覧にない" % f for f in sorted(real - set(listed))] + ["%s: ファイルがない" % f for f in sorted(set(listed) - real)]
    olds, hashes = {}, {}
    for name in sorted(real & set(listed)):
        with open(os.path.join(folder, name), "rb") as fh:
            raw = fh.read()
        r = listed[name]
        if len(raw) != r["bytes"] or hashlib.sha256(raw).hexdigest() != r["sha256"]:
            bad.append("%s: 照合値か大きさが、一覧と違う" % name)
        if raw.startswith(b"\xef\xbb\xbf") or b"\r" in raw:
            bad.append("%s: BOMか、CRの改行がある" % name)
        try:
            head, records = read_file(raw.decode("utf-8"))
        except (UnicodeDecodeError, ValueError) as e:
            bad.append("%s: 読めない（%s）" % (name, e))
            continue
        total += len(records)
        if len(records) != r["records"] or head.get("old") != r["old"] or head.get("archive") != r["archive"] or not head.get("title"):
            bad.append("%s: 件数か、先頭の項目が、一覧と違う" % name)
        if head.get("old") in olds:
            bad.append("%s: 同じ元の参照が %s にもある" % (name, olds[head["old"]]))
        olds[head.get("old")] = name
        last, seen = -1, set()
        for f, body, start, _ in records:
            where = "%s の %d行目" % (name, start - 1)
            key = f.get("seq") or f.get("id")
            if f["product"] != HEAD.get(head.get("archive")) or any(not f.get(k) for k in NEED[f["product"]]):
                bad.append(where + ": 印に足りない項目がある")
                continue
            if f["product"] == "ad" and f["from"] not in AD_FROM or f["product"] == "wp" and f["kind"] not in WP_KIND:
                bad.append(where + ": 知らない話し手か種類")
            if not TIME.match(f["at"]):
                bad.append(where + ": 時刻の形が違う")
            if key in seen or f["product"] == "ad" and int(key) <= last:
                bad.append(where + ": 番号が重なるか、順に並んでいない")
            last = int(key) if f["product"] == "ad" else last
            seen.add(key)
            hashes[(name, key)] = digest(body)
            if any(s.search(body) for s in SECRETS):
                bad.append(where + ": 秘密らしい文字列がある")
    if origin:
        want = {(r["file"], str(r["key"])): r["sha256"] for r in rows(origin)}
        bad += ["%s の %s: 写しにない" % k for k in sorted(set(want) - set(hashes))] + ["%s の %s: 元にない" % k for k in sorted(set(hashes) - set(want))]
        bad += ["%s の %s: 本文が元と違う" % k for k in sorted(set(want) & set(hashes)) if want[k] != hashes[k]]
    return len(real), total, bad


if __name__ == "__main__":
    files, records, found = check(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
    print("ファイル %d、記録 %d%s" % (files, records, "、元と照らした" if len(sys.argv) > 2 else ""))
    for b in found[:50]:
        print("NG", b)
    print("OK" if not found else "NG %d件" % len(found))
    sys.exit(1 if found else 0)

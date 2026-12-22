"""写しの形を書く・読む参照用の部品。写しを作る側は write_file と manifest_line を使うか、同じ結果になるように作る。"""
import hashlib
import json
import re
from urllib.parse import quote, unquote

MARK = re.compile(r"^<!-- (ad|wp)((?: [a-z_]+=[^\s=]+)+) -->$")
LOOKS_LIKE_MARK = re.compile(r"^\\*<!-- (?:ad|wp) ")
AD_FROM = {"user", "assistant", "coordinator", "peer", "child", "question", "answer"}
WP_KIND = {"goal", "decision", "work", "run", "question"}
NEED = {"ad": ("seq", "from", "at"), "wp": ("id", "kind", "state", "at")}
HEAD = {"ad-thread": "ad", "wp-goal": "wp"}


def even(text):
    """改行をLFにそろえる。照合値は、そろえた後の本文で計算する。"""
    return text.replace("\r\n", "\n").replace("\r", "\n")


def digest(body):
    return hashlib.sha256(even(body).encode("utf-8")).hexdigest()


def mark(product, **fields):
    return "<!-- %s %s -->" % (product, " ".join("%s=%s" % (k, quote(str(v), safe="-_.~:/@#%+,")) for k, v in fields.items() if v is not None))


def write_file(head, records):
    """head は先頭の囲みの項目、records は (印の項目, 本文) の並び。"""
    product = HEAD[head["archive"]]
    out = ["---"] + ["%s: %s" % (k, json.dumps(v, ensure_ascii=False) if isinstance(v, str) and re.search(r'[:#"\[\]]|^\s|\s$', v) else v) for k, v in head.items()] + ["---"]
    for fields, body in records:
        out.append(mark(product, **fields))
        out += ["\\" + x if LOOKS_LIKE_MARK.match(x) else x for x in even(body).split("\n")]
        out.append("")                                  # 本文の後の空行。本文には含めない
    return "\n".join(out) + "\n"


def read_file(text):
    """(先頭の項目, [(印の項目, 本文, 始めの行, 終わりの行)]) を返す。行は本文の範囲で、1から数える。"""
    lines = text.split("\n")
    if lines[0] != "---" or "---" not in lines[1:]:
        raise ValueError("先頭の囲みがない")
    end = lines.index("---", 1)
    head = {}
    for x in lines[1:end]:
        k, _, v = x.partition(": ")
        head[k] = json.loads(v) if v.startswith('"') else v
    marks = [(i, MARK.match(x)) for i, x in enumerate(lines) if MARK.match(x)]
    records = []
    for n, (i, m) in enumerate(marks):
        stop = marks[n + 1][0] if n + 1 < len(marks) else len(lines) - 1          # 最後は、ファイルの終わりの改行の前まで
        if lines[stop - 1] != "":
            raise ValueError("%d行目の印の前に、空行がない" % (stop + 1))
        body = [x[1:] if x.startswith("\\") and LOOKS_LIKE_MARK.match(x) else x for x in lines[i + 1:stop - 1]]
        records.append((dict(product=m[1], **{k: unquote(v) for k, v in (f.split("=", 1) for f in m[2].split())}), "\n".join(body), i + 2, stop - 1))
    return head, records


def manifest_line(name, text):
    raw = text.encode("utf-8")
    head, records = read_file(text)
    return {"file": name, "archive": head["archive"], "old": head["old"], "records": len(records), "bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}

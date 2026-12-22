"""検査を順に流す。使い方: python -I -B tools/check.py
一つでも失敗したら、終了コード1。標準のPythonだけで動く。
語の一覧や作者のアドレスがない環境（CI）では、--without-words と --without-identity を付ける。"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GUARD_FLAGS = ("--without-words", "--without-identity")

# 使っている部品に許すライセンス
ALLOWED_LICENSES = frozenset({
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib",
    "Unicode-3.0", "CC0-1.0", "Unlicense", "0BSD"})

# 判断の規則の部品と、依存してよい部品の名前。DB、時刻、ファイル、ほかの製品に触れないものだけを足す
RULES_CRATE = "kbp-rules"
RULES_DEPENDENCIES = frozenset()

# 注記（1つ目のまとまり）と、文字列と文字（2つ目）
COMMENT_OR_TEXT = re.compile(
    r"""(//[^\n]*|/\*.*?\*/)|(\bb?r(\#*)".*?"\3|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')""", re.S)
# 使ってはいけない標準の機能
BANNED_MODULES = ("fs", "net", "process", "env")
BANNED = [
    ("std::" + name, re.compile(r"\bstd\s*::\s*%s\b" % name)) for name in BANNED_MODULES
] + [
    ("std::time::SystemTime", re.compile(r"\bSystemTime\b")),
    ("Instant::now", re.compile(r"\bInstant\s*::\s*now\b")),
    ("std の別名", re.compile(r"\bextern\s+crate\s+std\s+as\b")),
    ("ファイルの取り込み", re.compile(r"\binclude\s*!|#\s*!?\s*\[\s*path\b")),
]
USE = re.compile(r"\buse\s+([^;]+);")


def code_only(source):
    """注記を除き、文字列と文字の中身を空にする"""
    return COMMENT_OR_TEXT.sub(lambda m: " " if m[1] else '""', source)


def use_paths(tree):
    """`a::{b, c::{d as e}}` を、1本ずつの道に開く"""
    open_at = tree.find("{")
    if open_at < 0:
        return [tree.strip()]
    parts, depth, last = [], 0, open_at + 1
    for i in range(open_at + 1, tree.rfind("}")):
        depth += {"{": 1, "}": -1}.get(tree[i], 0)
        if tree[i] == "," and depth == 0:
            parts.append(tree[last:i])
            last = i + 1
    parts.append(tree[last:tree.rfind("}")])
    prefix = tree[:open_at].strip()
    return [prefix + leaf for part in parts if part.strip() for leaf in use_paths(part)]


def banned_in(source):
    """ソースの中の、使ってはいけない書き方の名前"""
    code = code_only(source.replace("r#", ""))
    found = [name for name, pattern in BANNED if pattern.search(code)]
    for tree in USE.findall(code):
        for path in use_paths(tree):
            path, _, alias = path.partition(" as ")
            parts = [p for p in re.sub(r"\s", "", path).split("::") if p not in ("", "self")]
            if parts[:1] == ["std"]:
                if len(parts) == 1 and alias:
                    found.append("std の別名")
                elif parts[1:] == ["*"]:
                    found.append("std::*")
                elif parts[1:] and parts[1] in BANNED_MODULES:
                    found.append("std::" + parts[1])
            if parts[-1:] == ["Instant"] and alias:
                found.append("Instant の別名")
    return sorted(set(found))


def rules_problems(packages):
    """判断の規則の部品が、入出力に触れられる形になっていないか"""
    package = next((p for p in packages if p["name"] == RULES_CRATE), None)
    if package is None:
        return [RULES_CRATE + " がない"]
    out = ["%s が、許していない部品に依存している: %s" % (RULES_CRATE, d["name"])
           for d in package["dependencies"] if d["name"] not in RULES_DEPENDENCIES]
    if any("custom-build" in t["kind"] for t in package["targets"]):
        out.append(RULES_CRATE + " にビルドスクリプトがある")
    for folder, _, files in os.walk(os.path.dirname(package["manifest_path"])):
        for name in sorted(f for f in files if f.endswith(".rs")):
            with open(os.path.join(folder, name), encoding="utf-8") as fh:
                out += ["%s で使えない: %s（%s）" % (RULES_CRATE, word, name)
                        for word in banned_in(fh.read())]
    return out


def license_ok(expression):
    """SPDX の式が、許す一覧だけで満たせるか。`A/B` は `A OR B` と読む"""
    words = re.findall(r"\(|\)|/|[^\s()/]+", expression or "")
    words = ["OR" if w == "/" else w for w in words]

    def take(word):
        if words[:1] == [word]:
            del words[0]
            return True
        return False

    def one():
        if take("("):
            value = either()
            if not take(")"):
                raise ValueError
            return value
        if not words or words[0] in ("AND", "OR", "WITH", ")"):
            raise ValueError
        name = words.pop(0)
        if take("WITH"):  # 例外条項は一覧にないので、この項は満たせない
            words.pop(0)
            return False
        return name in ALLOWED_LICENSES

    def both():
        value = one()
        while take("AND"):
            value = one() and value
        return value

    def either():
        value = both()
        while take("OR"):
            value = both() or value
        return value

    try:
        value = either()
    except (ValueError, IndexError):
        return False
    return value and not words


def license_problems(packages):
    """ライセンスの記載がないか、許す一覧に収まらない部品"""
    return ["%s %s: ライセンスが許す一覧にない（%s）" % (p["name"], p["version"], p["license"])
            for p in packages if not license_ok(p["license"])]


def packages():
    """使っているすべての部品（cargo metadata の packages）"""
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"],
                         cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout
    return json.loads(out)["packages"]


def command(*args):
    """命令を流し、失敗を誤りにする手順"""
    def step():
        code = subprocess.run(args, cwd=ROOT).returncode
        return [] if code == 0 else ["終了コード %d: %s" % (code, " ".join(args))]
    return step


def script(path, *args):
    return command(sys.executable, "-I", "-B", "-X", "utf8", path, *args)


def archive_problems():
    """写しの形の検査。見本を作る道具は置き場所に書き込むので、写した先で流す"""
    here = os.path.join(ROOT, "archive")
    with tempfile.TemporaryDirectory() as tmp:
        there = os.path.join(tmp, "archive")
        shutil.copytree(here, there)
        out = script(os.path.join(there, "make_sample.py"))()
        names = [os.path.relpath(os.path.join(d, f), there)
                 for d, _, files in os.walk(os.path.join(there, "sample")) for f in files]
        for name in names + ["sample-origin.jsonl"]:
            made, kept = os.path.join(there, name), os.path.join(here, name)
            if not os.path.isfile(kept) or read(made) != read(kept):
                out.append("置いてある見本が、作り直したものと違う: " + name)
    sample = os.path.join(here, "sample")
    return out + script(os.path.join(here, "check_archive.py"), sample, sample + "-origin.jsonl")()


def read(path):
    with open(path, "rb") as fh:
        return fh.read()


def snapshot():
    """Git が追うファイルと、無視していない新しいファイルの照合値"""
    out = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                         cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
    files = {}
    for name in out.decode("utf-8").split("\0"):
        path = os.path.join(ROOT, name)
        if name:
            files[name] = hashlib.sha256(read(path)).hexdigest() if os.path.isfile(path) else None
    return files


def changes(before, after):
    return ["検査の間に変わった: " + name
            for name in sorted(set(before) | set(after)) if before.get(name) != after.get(name)]


def steps(guard_flags):
    guard = ("cargo", "run", "--locked", "-q", "-p", "repo-guard", "--")
    return [
        ("書式", command("cargo", "fmt", "--check")),
        ("clippy", command("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")),
        ("試験", command("cargo", "test", "--locked")),
        ("この検査の試験", script("tools/test_check.py")),
        ("写しの形", archive_problems),
        ("ライセンス", lambda: license_problems(packages())),
        ("判断の規則の部品", lambda: rules_problems(packages())),
        ("repo-guard tree", command(*guard, "tree", *guard_flags)),
        ("repo-guard history", command(*guard, "history", *guard_flags)),
    ]


def run(all_steps):
    """手順を順に流し、終了コードを返す。失敗があっても、残りを流す"""
    failed = []
    before = snapshot()
    for name, step in all_steps + [("ファイルを書き換えていないこと", lambda: changes(before, snapshot()))]:
        print("== " + name, flush=True)
        try:
            problems = step()
        except (OSError, subprocess.CalledProcessError, ValueError) as error:
            problems = [str(error)]
        for problem in problems:
            print("NG", problem, flush=True)
        if problems:
            failed.append(name)
    print("NG: " + "、".join(failed) if failed else "OK", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    unknown = [a for a in sys.argv[1:] if a not in GUARD_FLAGS]
    if unknown:
        sys.exit("使い方: python -I -B tools/check.py [--without-words] [--without-identity]")
    sys.exit(run(steps(sys.argv[1:])))

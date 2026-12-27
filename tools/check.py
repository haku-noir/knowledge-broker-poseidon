"""検査を流す。関係のない手順は、数を限って同時に流す。使い方: python -I -B tools/check.py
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
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GUARD_FLAGS = ("--without-words", "--without-identity")

# 使っている部品に許すライセンス
ALLOWED_LICENSES = frozenset({
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib",
    "Unicode-3.0", "CC0-1.0", "Unlicense", "0BSD"})

# 判断の規則の部品と、依存してよい部品の名前。DB、時刻、ファイル、ほかの製品に触れないものだけを足す
RULES_CRATE = "kbp-rules"
RULES_DEPENDENCIES = frozenset()
RULES_TEST_DEPENDENCIES = frozenset({"proptest", "serde_json"})

# 設計書の確かめ方が試験でない決まり。確かめ方の一覧（docs/checks.md）で、試験の欄を空にしてよいのは、これだけ
UNTESTED_RULES = frozenset({22, 23, 24})
# 一覧の中の試験の名前。`crates/` の下のファイルと関数
NAMED_TEST = re.compile(r"`([\w./-]+\.rs)::(\w+)`")

# 注記（1つ目のまとまり）と、文字列と文字（2つ目）
COMMENT_OR_TEXT = re.compile(
    r"""(//[^\n]*|/\*.*?\*/)|(\bb?r(\#*)".*?"\3|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')""", re.S)
# 判断の規則の部品の根元に、要る指定。no_std なら、入出力のある std は、名前を書かない限り使えない
REQUIRED = ("#![no_std]", "#![forbid(unsafe_code)]")
# 使ってはいけない書き方
BANNED = [
    ("std", re.compile(r"\bstd\b")),
    ("ファイルの取り込み", re.compile(r"\binclude\b|[\[,]\s*(?:r#)?path\s*=")),
]


def code_only(source):
    """注記を除き、文字列と文字の中身を空にする"""
    return COMMENT_OR_TEXT.sub(lambda m: " " if m[1] else '""', source)


def banned_in(source):
    """ソースの中の、使ってはいけない書き方の名前"""
    code = code_only(source)
    return [name for name, pattern in BANNED if pattern.search(code)]


def rules_problems(packages):
    """判断の規則の部品が、入出力に触れられる形になっていないか。試験（tests/）は、触れてもよい"""
    package = next((p for p in packages if p["name"] == RULES_CRATE), None)
    if package is None:
        return [RULES_CRATE + " がない"]
    out = []
    for d in package["dependencies"]:
        allowed = RULES_TEST_DEPENDENCIES if d["kind"] == "dev" else RULES_DEPENDENCIES
        if d["name"] not in allowed:
            out.append("%s が、許していない部品に依存している: %s" % (RULES_CRATE, d["name"]))
    src = os.path.join(os.path.dirname(package["manifest_path"]), "src")
    root = os.path.join(src, "lib.rs")
    # 実行ファイルやビルドスクリプトは、別の根元を持ち、no_std が効かない
    for t in package["targets"]:
        if t["kind"] not in (["lib"], ["test"]):
            out.append("%s に、ライブラリと試験のほかのものがある: %s" % (RULES_CRATE, "、".join(t["kind"])))
        elif t["kind"] == ["lib"] and os.path.normpath(t["src_path"]) != os.path.normpath(root):
            out.append(RULES_CRATE + " の根元が src/lib.rs でない")
    lines = code_only(read(root).decode("utf-8")).splitlines()
    out += ["%s の src/lib.rs に %s がない" % (RULES_CRATE, x) for x in REQUIRED if x not in lines]
    for folder, _, files in os.walk(src):
        for name in sorted(f for f in files if f.endswith(".rs")):
            out += ["%s で使えない: %s（%s）" % (RULES_CRATE, word, name)
                    for word in banned_in(read(os.path.join(folder, name)).decode("utf-8"))]
    return out


def checks_problems(design, checks, root=ROOT):
    """12章のすべての番号が一覧に一つずつあり、一覧の試験が実際にあるか"""
    chapter = design.partition("\n## 12")[2].partition("\n## ")[0]
    rules = [int(n) for n in re.findall(r"^\| KBP-(\d+) \|", chapter, re.M)]
    rows = re.findall(r"^\| KBP-(\d+) \|[^|]*\|([^|]*)\|", checks, re.M)
    listed = [int(n) for n, _ in rows]
    out = [] if rules else ["設計書の12章に、決まりがない"]
    out += ["確かめ方の一覧に、KBP-%d の行が%d個ある" % (n, listed.count(n))
            for n in sorted(set(rules) | set(listed)) if listed.count(n) != 1 or n not in rules]
    out += ["確かめ方の一覧の KBP-%s に、試験がない" % n
            for n, tests in rows if int(n) not in UNTESTED_RULES and not NAMED_TEST.search(tests)]
    for path, name in sorted(set(NAMED_TEST.findall(checks))):
        file = os.path.join(root, "crates", path)
        # マクロで作る試験は、`名前 = 値,` と並ぶ
        defined = r"\bfn %s\b|^\s*%s = \w+,$" % (name, name)
        if not os.path.isfile(file) or not re.search(defined, read(file).decode("utf-8").replace("\r", ""), re.M):
            out.append("確かめ方の一覧の試験がない: %s::%s" % (path, name))
    return out


def document(name):
    return read(os.path.join(ROOT, "docs", name)).decode("utf-8").replace("\r", "")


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


def output(args, cwd=ROOT):
    """命令を流し、終了コードと、標準出力と標準エラーを合わせた文を返す"""
    done = subprocess.run(args, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, encoding="utf-8", errors="replace")
    return done.returncode, done.stdout


def command(*args):
    """命令を流し、失敗を誤りにする手順。手順は、誤りの一覧と、示す文を返す"""
    def step():
        code, text = output(args)
        return ["終了コード %d: %s" % (code, " ".join(args))] if code else [], text
    return step


def quiet(find):
    """誤りの一覧だけを返す関数を、手順にする"""
    return lambda: (find(), "")


def script(path, *args):
    return command(sys.executable, "-I", "-B", "-X", "utf8", path, *args)


def built(text):
    """`cargo --message-format=json` の出力から、試験の実行ファイル（名前、パス、流すフォルダ）と、
    ふつうの実行ファイル（名前からパス）"""
    tests, programs = [], {}
    for line in text.splitlines():
        own = json.loads(line) if line.startswith("{") else {}
        if own.get("reason") != "compiler-artifact" or not own["executable"]:
            continue
        if not own["profile"]["test"]:
            programs[own["target"]["name"]] = own["executable"]
            continue
        folder = os.path.dirname(own["manifest_path"])
        name = "%s %s（%s）" % (os.path.basename(folder), own["target"]["name"], own["target"]["kind"][0])
        tests.append((name, own["executable"], folder))
    return tests, programs


def test_jobs(name, program, folder):
    """実行ファイルの中の試験を、1件ずつ別のプロセスで流す手順。一つのプロセスの中で並べると、
    互いに待って遅くなる。一覧を出さないもの（自分で `main` を持つ試験）は、全体で1件とする"""
    code, text = output([program, "--list"], folder)
    if code:
        return [lambda: (["試験の一覧を出せない: " + name], text)]
    names = [line[:-len(": test")] for line in text.splitlines() if line.endswith(": test")]
    return [one_test(name, program, folder, own) for own in names] or [whole_test(name, program, folder)]


def one_test(name, program, folder, own):
    def step():
        code, text = output([program, "--exact", own], folder)
        # 名前が合わずに0件で終わったものを、通ったとみなさない
        ran = re.search(r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;", text, re.M)
        if code == 0 and ran and int(ran[1]) + int(ran[2]) == 1:
            return [], ""
        return ["試験: %s %s" % (name, own)], text
    return step


def whole_test(name, program, folder):
    def step():
        code, text = output([program], folder)
        return (["試験: " + name], text) if code else ([], "")
    return step


def archive_problems():
    """写しの形の検査。見本を作る道具は置き場所に書き込むので、写した先で流す"""
    here = os.path.join(ROOT, "archive")
    with tempfile.TemporaryDirectory() as tmp:
        there = os.path.join(tmp, "archive")
        shutil.copytree(here, there)
        out, text = script(os.path.join(there, "make_sample.py"))()
        names = [os.path.relpath(os.path.join(d, f), there)
                 for d, _, files in os.walk(os.path.join(there, "sample")) for f in files]
        for name in names + ["sample-origin.jsonl"]:
            made, kept = os.path.join(there, name), os.path.join(here, name)
            if not os.path.isfile(kept) or read(made) != read(kept):
                out.append("置いてある見本が、作り直したものと違う: " + name)
    sample = os.path.join(here, "sample")
    found, more = script(os.path.join(here, "check_archive.py"), sample, sample + "-origin.jsonl")()
    return out + found, text + more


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
    """手順の名前と、その中身。中身は、どれも同時に流してよい。ビルドだけは、先に済ませる"""
    code, text = output(("cargo", "test", "--locked", "--no-run",
                         "--message-format=json-render-diagnostics"))
    tests, programs = built(text)
    shown = "\n".join(line for line in text.splitlines() if not line.startswith("{"))
    build = lambda: (["ビルドできない"] if code else [], shown)
    guard = programs.get("repo-guard", "repo-guard")
    # 長くかかるものを先に始める
    return [
        ("ビルド", [build]),
        ("repo-guard history", [command(guard, "history", *guard_flags)]),
        ("clippy", [command("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")]),
        ("試験", [] if code else [job for own in tests for job in test_jobs(*own)]),
        ("文書の中の試験", [command("cargo", "test", "--locked", "--doc")]),
        ("書式", [command("cargo", "fmt", "--check")]),
        ("この検査の試験", [script("tools/test_check.py")]),
        ("写しの形", [archive_problems]),
        ("約束の写し", [script("contracts/bundle.py", "verify")]),
        ("ライセンス", [quiet(lambda: license_problems(packages()))]),
        ("判断の規則の部品", [quiet(lambda: rules_problems(packages()))]),
        ("確かめ方の一覧", [quiet(lambda: checks_problems(document("detail.md"), document("checks.md")))]),
        ("repo-guard tree", [command(guard, "tree", *guard_flags)]),
    ]


def workers():
    """同時に流す数。PCを埋め尽くさないように、CPUの3分の1、多くても6つにする"""
    return max(2, min(6, (os.cpu_count() or 1) // 3))


def attempt(job):
    try:
        return job()
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        return [str(error)], ""


def run(make_steps, limit):
    """手順を、`limit` 個まで同時に流す。結果は、手順ごとにまとめて、並びの順に出す。
    失敗があっても残りを流し、終了コードを返す"""
    before, failed = snapshot(), []

    def show(name, results):
        print("== " + name, flush=True)
        for problems, text in results:
            for line in [text.rstrip()] * bool(text.strip()) + ["NG " + own for own in problems]:
                print(line, flush=True)
        if any(problems for problems, _ in results):
            failed.append(name)

    with ThreadPoolExecutor(limit) as pool:
        waiting = [(name, [pool.submit(attempt, job) for job in jobs]) for name, jobs in make_steps()]
        for name, jobs in waiting:
            show("%s（%d件）" % (name, len(jobs)) if len(jobs) > 1 else name, [own.result() for own in jobs])
    show("ファイルを書き換えていないこと", [attempt(quiet(lambda: changes(before, snapshot())))])
    print("NG: " + "、".join(failed) if failed else "OK", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    os.environ["PYTHON"] = sys.executable  # 試験の中で使うPythonも、同じものにする
    unknown = [a for a in sys.argv[1:] if a not in GUARD_FLAGS]
    if unknown:
        sys.exit("使い方: python -I -B tools/check.py [--without-words] [--without-identity]")
    sys.exit(run(lambda: steps(sys.argv[1:]), workers()))

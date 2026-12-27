"""tools/check.py の試験。使い方: python -I -B tools/test_check.py"""
import contextlib
import io
import os
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True
import check  # noqa: E402


class Licenses(unittest.TestCase):
    def test_allowed_expressions(self):
        for text in ["MIT", "Apache-2.0", "MIT OR Apache-2.0", "Unlicense OR MIT", "MIT/Apache-2.0",
                     "(MIT OR Apache-2.0) AND Unicode-3.0", "GPL-3.0-only OR MIT",
                     "Apache-2.0 WITH LLVM-exception OR MIT"]:
            self.assertTrue(check.license_ok(text), text)

    def test_rejected_expressions(self):
        for text in [None, "", "GPL-3.0-only", "MIT AND GPL-3.0-only", "Apache-2.0 WITH LLVM-exception",
                     "MPL-2.0", "MIT OR", "(MIT", "MIT Apache-2.0", "mit or apache-2.0",
                     "(GPL-3.0-only OR MIT) AND MPL-2.0"]:
            self.assertFalse(check.license_ok(text), repr(text))

    def test_missing_license_is_a_problem(self):
        packages = [{"name": "a", "version": "1", "license": None, "license_file": "LICENSE"},
                    {"name": "b", "version": "2", "license": "MIT"}]
        found = check.license_problems(packages)
        self.assertEqual(len(found), 1)
        self.assertIn("a 1", found[0])


class Rules(unittest.TestCase):
    def test_banned_standard_features(self):
        for source in [
            "extern crate std;", "extern crate std as s;", "extern crate r#std;", "use std::fs;",
            "fn f() { ::std::env::var(\"A\"); }", "use {core::fmt, std :: net};",
            "include!(\"../outside.rs\");", "#[path = \"../x.rs\"] mod x;",
            "#[cfg_attr(all(), path = \"../x.rs\")] mod x;",
            "#[r#path = \"../tests/helper.rs\"] mod x;", "use core::include as load; load!(\"../x.rs\");",
        ]:
            self.assertTrue(check.banned_in(source), source)

    def test_allowed_code(self):
        for source in [
            "extern crate alloc;", "use alloc::{collections::BTreeMap, vec::Vec};", "#![no_std]",
            "// std::fs は使わない", "/* std::env */", "const A: &str = \"std::process\";",
            "fn f<'a>(x: &'a str) -> &'a str { x }", "mod std_rules; fn f() { let path = 1; }",
        ]:
            self.assertEqual(check.banned_in(source), [], source)

    def rules(self, source, dependencies=(), kinds=("lib", "test"), root="src/lib.rs"):
        """架空の部品を作って調べた結果"""
        with tempfile.TemporaryDirectory() as tmp:
            for folder, text in [("src", source), ("tests", "use std::fs;\n")]:
                os.makedirs(os.path.join(tmp, folder))
                with open(os.path.join(tmp, folder, "lib.rs"), "w", encoding="utf-8") as fh:
                    fh.write(text)
            return check.rules_problems([{
                "name": "kbp-rules", "manifest_path": os.path.join(tmp, "Cargo.toml"),
                "dependencies": [{"name": n, "kind": k} for n, k in dependencies],
                "targets": [{"kind": [k], "src_path": os.path.join(tmp, root)} for k in kinds]}])

    def test_shape_of_the_rules_crate(self):
        good = "#![no_std]\n#![forbid(unsafe_code)]\n"
        self.assertEqual(self.rules(good, [("proptest", "dev"), ("serde_json", "dev")]), [])
        self.assertTrue(check.rules_problems([]))
        for word, found in [
            ("no_std", self.rules("#![forbid(unsafe_code)]\n")),
            ("no_std", self.rules("// #![no_std]\n#![forbid(unsafe_code)]\n")),
            ("no_std", self.rules("#![cfg_attr(test, no_std)]\n#![forbid(unsafe_code)]\n")),
            ("unsafe_code", self.rules("#![no_std]\n")),
            ("使えない: std", self.rules(good + "extern crate std;\n")),
            ("proptest", self.rules(good, [("proptest", None)])),
            ("serde_json", self.rules(good, [("serde_json", "build")])),
            ("tempfile", self.rules(good, [("tempfile", "dev")])),
            ("custom-build", self.rules(good, kinds=("lib", "custom-build"))),
            ("bin", self.rules(good, kinds=("lib", "bin"))),
            ("根元", self.rules(good, root="other/lib.rs")),
        ]:
            self.assertEqual(len(found), 1, found)
            self.assertIn(word, found[0])


class Files(unittest.TestCase):
    def test_changed_added_and_removed_files_are_reported(self):
        before = {"a": "1", "b": "2"}
        self.assertEqual(check.changes(before, dict(before)), [])
        self.assertEqual(len(check.changes(before, {"a": "9", "c": "3"})), 3)


class Checks(unittest.TestCase):
    DESIGN = "## 11\n| KBP-9 | 章の外 |\n## 12　守る決まり\n| KBP-1 | 一 |\n| KBP-22 | 前提 |\n## 13\n"

    def problems(self, *rows):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "crates"))
            with open(os.path.join(root, "crates", "a.rs"), "w", encoding="utf-8") as fh:
                fh.write("fn kbp_1_named() {}\nmade! {\n    kbp_1_made = 3,\n}\n")
            return check.checks_problems(self.DESIGN, "\n".join(rows), root)

    def test_a_complete_list_has_no_problem(self):
        self.assertEqual(self.problems("| KBP-1 | 見る | `a.rs::kbp_1_named`<br>`a.rs::kbp_1_made` | なし |",
                                       "| KBP-22 | 前提 |  | なし |"), [])

    def test_missing_rows_tests_and_names_are_problems(self):
        self.assertEqual(self.problems("| KBP-1 | 見る |  | なし |", "| KBP-1 | 見る | `a.rs::kbp_1` | なし |"), [
            "確かめ方の一覧に、KBP-1 の行が2個ある",
            "確かめ方の一覧に、KBP-22 の行が0個ある",
            "確かめ方の一覧の KBP-1 に、試験がない",
            "確かめ方の一覧の試験がない: a.rs::kbp_1"])


class Running(unittest.TestCase):
    def run_steps(self, make, limit=3):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = check.run(make, limit)
        return code, out.getvalue().splitlines()

    def test_results_are_shown_in_order_whatever_ends_first(self):
        first = threading.Event()

        def slow():
            self.assertTrue(first.wait(10))
            return [], "遅い"

        def quick():
            first.set()
            return [], "速い"

        code, lines = self.run_steps(lambda: [("一", [slow]), ("二", [quick, quick])])
        self.assertEqual((code, lines[:5]), (0, ["== 一", "遅い", "== 二（2件）", "速い", "速い"]))
        self.assertEqual(lines[-1], "OK")

    def test_one_failure_fails_the_whole_and_the_rest_still_runs(self):
        def broken():
            raise OSError("起動できない")

        code, lines = self.run_steps(lambda: [("一", [broken]), ("二", [lambda: (["誤り"], "")]),
                                              ("三", [lambda: ([], "済み")])])
        self.assertEqual(code, 1)
        for line in ["NG 起動できない", "NG 誤り", "済み"]:
            self.assertIn(line, lines)
        self.assertEqual(lines[-1], "NG: 一、二")

    def test_only_so_many_run_at_once(self):
        lock, now, most = threading.Lock(), [0], [0]

        def job():
            with lock:
                now[0] += 1
                most[0] = max(most[0], now[0])
            time.sleep(0.01)
            with lock:
                now[0] -= 1
            return [], ""

        self.assertEqual(self.run_steps(lambda: [("一", [job] * 20)], 3)[0], 0)
        self.assertEqual(most[0], 3)
        self.assertTrue(2 <= check.workers() <= 6)

    def test_a_test_that_did_not_run_is_not_a_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            for text, passed in [("1 passed; 0 failed; 0 ignored;", True), ("0 passed; 0 failed; 1 ignored;", True),
                                 ("0 passed; 0 failed; 0 ignored;", False), ("", False)]:
                path = os.path.join(tmp, "one.py")
                with open(path, "w", encoding="utf-8") as fh:
                    fh.write("print('test result: ok. %s')" % text)
                # 実行ファイルの代わりに、Python に書いた文を流させる
                with mock.patch.object(check, "output", side_effect=lambda args, cwd, real=check.output:
                                       real([sys.executable, "-I", path], cwd)):
                    problems, _ = check.one_test("架空", "program", tmp, "名前")()
                self.assertEqual(problems == [], passed, text)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    unittest.main()

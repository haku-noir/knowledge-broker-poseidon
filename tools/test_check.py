"""tools/check.py の試験。使い方: python -I -B tools/test_check.py"""
import os
import sys
import tempfile
import unittest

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


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    unittest.main()

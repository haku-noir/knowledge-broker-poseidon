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
            "use std::fs;", "fn f() { std::fs::read(\"a\"); }", "use std::{collections::HashMap, net};",
            "use std::{time::{Duration, SystemTime}};", "use std::process::Command;",
            "fn f() { ::std::env::var(\"A\"); }", "use std::fs as files;", "use std as s;",
            "use std::*;", "use std::{self as s};", "use std::{io, env::{self, var}};",
            "fn f() { std::time::Instant::now(); }", "use std::time::Instant as Clock;",
            "use std :: fs :: File;", "use std::r#fs;", "include!(\"../outside.rs\");",
            "#[path = \"../x.rs\"] mod x;", "extern crate std as s;",
        ]:
            self.assertTrue(check.banned_in(source), source)

    def test_allowed_code(self):
        for source in [
            "use std::collections::{BTreeMap, BTreeSet};", "use std::time::Duration;",
            "// std::fs は使わない", "/* Instant::now() */", "const A: &str = \"std::process\";",
            "fn f<'a>(x: &'a str) -> &'a str { x }", "mod env_rules; use crate::fs;",
            "fn f(t: std::time::Instant) {}",
        ]:
            self.assertEqual(check.banned_in(source), [], source)

    def test_dependencies_must_be_listed(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(os.path.join(tmp, "src"))
            with open(os.path.join(tmp, "src", "lib.rs"), "w", encoding="utf-8") as fh:
                fh.write("use std::fs;\n")
            package = {"name": "kbp-rules", "manifest_path": os.path.join(tmp, "Cargo.toml"),
                       "dependencies": [{"name": "serde", "kind": "dev"}],
                       "targets": [{"kind": ["custom-build"]}]}
            found = "\n".join(check.rules_problems([package]))
        for word in ["serde", "ビルドスクリプト", "std::fs"]:
            self.assertIn(word, found)
        self.assertTrue(check.rules_problems([]))


class Files(unittest.TestCase):
    def test_changed_added_and_removed_files_are_reported(self):
        before = {"a": "1", "b": "2"}
        self.assertEqual(check.changes(before, dict(before)), [])
        self.assertEqual(len(check.changes(before, {"a": "9", "c": "3"})), 3)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    unittest.main()

"""The milestone gate and the version bump of packaging/release-pr.py. Run: python3 packaging/test_release_pr.py (not -m unittest: pip's `packaging` module shadows the folder)"""

import importlib.util
import json
import os
import re
import unittest

_spec = importlib.util.spec_from_file_location("release_pr", os.path.join(os.path.dirname(__file__), "release-pr.py"))
rp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rp)


def stone(n, title, state="open"):
    return {"number": n, "title": title, "state": state}


class Pages(unittest.TestCase):
    def test_brackets_inside_strings(self):
        # A task-list line that starts with a link: `][` inside a string, which split the pages.
        a = [{"title": "After the release", "body": "- [ ] [crates.io](https://crates.io)][x]"}]
        b = [{"title": "[a][b]", "body": "]["}]
        text = json.dumps(a) + "\n" + json.dumps(b) + "\n"
        self.assertEqual(rp.pages(text), a + b)
        self.assertEqual(rp.pages(json.dumps(a) + json.dumps(b)), a + b)

    def test_empty(self):
        self.assertEqual(rp.pages(""), [])
        self.assertEqual(rp.pages("[]\n"), [])


class NextVersion(unittest.TestCase):
    fix, feat, major = "| a | [b](b.md) |", "| a | [b](b.md) | <!-- feature -->", "| a | [b](b.md) | <!-- major -->"

    def test_patch_minor_major(self):
        self.assertEqual(rp.next_version("2.40.3", [self.fix]), "2.40.4")
        self.assertEqual(rp.next_version("2.40.3", [self.fix, self.feat]), "2.41.0")
        self.assertEqual(rp.next_version("2.40.3", [self.feat, self.major, self.fix]), "3.0.0")


class Holding(unittest.TestCase):
    stones = [stone(1, "2.37.0", "closed"), stone(2, "2.38.0"), stone(3, "2.39.0"),
              stone(4, "2.37.2"), stone(5, "Later"), stone(6, "2.36.5")]

    def numbers(self, new, was):
        return [m["number"] for m in rp.holding(self.stones, new, was)]

    def test_major_without_milestone_is_held_by_what_it_jumps_over(self):
        self.assertEqual(self.numbers("3.0.0", "2.37.0"), [2, 3, 4])

    def test_own_milestone(self):
        self.assertEqual(self.numbers("2.38.0", "2.37.0"), [2])
        self.assertEqual(self.numbers("2.37.2", "2.37.1"), [4])

    def test_patch_without_milestone_is_held_by_the_next_minor(self):
        self.assertEqual(self.numbers("2.37.1", "2.37.0"), [2, 4])

    def test_closed_and_out_of_range_do_not_hold(self):
        self.assertEqual(self.numbers("2.39.1", "2.39.0"), [])
        self.assertEqual(self.numbers("2.40.0", "2.39.0"), [])


class Bump(unittest.TestCase):
    cargo = '[workspace.package]\nversion = "2.38.0"\n\n[workspace.dependencies]\ncoxswain-core = { path = "x", version = "=2.38.0", default-features = false }\n'
    sdk = '[package]\nname = "coxswain-plugin"\n# a comment\nversion = "2.38.0"\n\n[dependencies]\nwit-bindgen = { version = "0.63" }\n'

    def test_all_three_lines(self):
        cargo, sdk = rp.bump(self.cargo, self.sdk, "2.38.0", "2.39.0")
        self.assertEqual(cargo, self.cargo.replace("2.38.0", "2.39.0"))
        self.assertEqual(sdk, self.sdk.replace("2.38.0", "2.39.0"))

    def test_an_sdk_out_of_step_stops(self):
        with self.assertRaises(SystemExit):
            rp.bump(self.cargo, self.sdk.replace("2.38.0", "0.1.0"), "2.38.0", "2.39.0")

    def test_the_repositorys_sdk_is_in_step(self):
        root = os.path.join(os.path.dirname(__file__), "..")
        with open(os.path.join(root, "Cargo.toml"), encoding="utf-8") as c, open(os.path.join(root, rp.SDK), encoding="utf-8") as s:
            cargo, sdk = c.read(), s.read()
        was = re.search(r'^\[workspace\.package\]\nversion = "(.*)"', cargo, re.M).group(1)
        rp.bump(cargo, sdk, was, "9.9.9")

    def test_the_repositorys_javascript_sdk_is_in_step(self):
        root = os.path.join(os.path.dirname(__file__), "..")
        with open(os.path.join(root, "Cargo.toml"), encoding="utf-8") as c:
            was = re.search(r'^\[workspace\.package\]\nversion = "(.*)"', c.read(), re.M).group(1)
        for f in rp.JS_SDK:
            with open(os.path.join(root, f), encoding="utf-8") as h:
                text = h.read()
            new = rp.bump_js(text, f, was, "9.9.9")
            self.assertEqual(new.count("9.9.9"), 1, f)
            self.assertEqual(len(new), len(text) + len("9.9.9") - len(was), f)


    def test_the_repositorys_python_sdk_is_in_step(self):
        root = os.path.join(os.path.dirname(__file__), "..")
        with open(os.path.join(root, "Cargo.toml"), encoding="utf-8") as c:
            was = re.search(r'^\[workspace\.package\]\nversion = "(.*)"', c.read(), re.M).group(1)
        with open(os.path.join(root, rp.PY_SDK), encoding="utf-8") as h:
            text = h.read()
        new = rp.bump_py(text, was, "9.9.9")
        self.assertEqual(new.count('version = "9.9.9"'), 1)


class DocLines(unittest.TestCase):
    def test_lines_follow_the_version(self):
        self.assertEqual(rp.doc_lines('x\ncoxswain-plugin = "~2.39"\n', "2.40.0"), 'x\ncoxswain-plugin = "~2.40"\n')
        self.assertEqual(rp.doc_lines('# coxswain-plugin = "~2.39.0"', "2.40.1"), '# coxswain-plugin = "~2.40.1"')
        self.assertEqual(rp.doc_lines('coxswain-plugin = "~X.Y.Z"', "2.40.0"), 'coxswain-plugin = "~X.Y.Z"')

    def test_the_files_exist_and_show_a_line(self):
        root = os.path.join(os.path.dirname(__file__), "..")
        for f in rp.SDK_DOCS:
            with open(os.path.join(root, f), encoding="utf-8") as h:
                text = h.read()
            self.assertIn("coxswain-plugin = ", text, f)
            if "X.Y.Z" not in text:  # the first-plugin page shows a placeholder until it uses crates.io
                self.assertNotEqual(rp.doc_lines(text, "99.0.0"), text, f)


class Arguments(unittest.TestCase):
    # A word main() does not know once ran the real release (bumped Cargo.toml, deleted changelog.d/).
    def run_main(self, *args):
        import contextlib, io, sys, tempfile
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            old_argv, old_cwd = sys.argv, os.getcwd()
            sys.argv = ["release-pr.py", *args]
            os.chdir(d)  # an empty folder: anything past the guard would fail or touch nothing real
            try:
                return rp.main(), os.listdir(d)
            finally:
                sys.argv = old_argv
                os.chdir(old_cwd)

    def test_help_changes_nothing(self):
        self.assertEqual(self.run_main("--help"), (0, []))
        self.assertEqual(self.run_main("-h", "--unreleased-ok"), (0, []))

    def test_unknown_word_changes_nothing(self):
        self.assertEqual(self.run_main("--bogus"), (64, []))
        self.assertEqual(self.run_main("--next", "--dry-run"), (64, []))


if __name__ == "__main__":
    unittest.main()

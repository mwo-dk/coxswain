"""What tools/images-pin.py writes, and what its --verify lets the weekly workflow push. Run: python3 -m unittest tools/test_images_pin.py"""

import contextlib
import hashlib
import importlib.util
import io
import os
import subprocess
import tempfile
import unittest
from unittest import mock

_spec = importlib.util.spec_from_file_location("images_pin", os.path.join(os.path.dirname(__file__), "images-pin.py"))
pin = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pin)


def sha(b):
    return "sha256:" + hashlib.sha256(b).hexdigest()


OLD, NEW, OLDEST = sha(b"old"), sha(b"new"), sha(b"oldest")
A, B, C = "docker.io/a/a:1", "ghcr.io/b/b:latest", "docker.io/c/c:3"
FILES = {
    pin.DEFAULTS_RS: f"""pub const IMAGES: &[Image] = &[
    Image {{ key: "one", default: "{A}@{OLD}", download: 1, disk: 2 }},
    Image {{ key: "none", default: "", download: 0, disk: 0 }},
    Image {{ key: "book", default: crate::ebook::IMAGE, download: 1, disk: 2 }},
    Image {{ key: "two", default: "{A}@{OLD}", download: 1, disk: 2 }},
];
""",
    "crates/coxswain-core/src/ebook.rs": f'pub const IMAGE: &str = "{B}@{OLD}";\n',
    pin.IMAGES_RS: f"""pub const EARLIER: &[(&str, &str)] = &[
    ("{A}@{OLDEST}", "one"),
];
""",
    "packaging/images/x/Dockerfile": f"FROM {C}@{OLD} AS build\n",
    "docs/x.md": f"`{A}@{OLD}`, short `{A}@{OLD[:15]}…`\n",
    "other.txt": "x\n",
}


class ImagesPin(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(d.name)
        for f, t in FILES.items():
            self.write(f, t)
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
        for a in (["init", "-q"], ["add", "-A"], ["commit", "-qm", "x"]):
            subprocess.run([*git, *a], check=True)

    def write(self, f, t):
        os.makedirs(os.path.dirname(f) or ".", exist_ok=True)
        with open(f, "w", encoding="utf-8") as o:
            o.write(t)

    def read(self, f):
        with open(f, encoding="utf-8") as o:
            return o.read()

    def run_script(self, digest=NEW, body=b"new", *args):
        """The script against a registry whose every tag has `digest`, and `body` under it."""
        with mock.patch.object(pin, "request", lambda n, r, m: ({"Docker-Content-Digest": digest}, body)):
            with mock.patch("sys.argv", ["images-pin.py", *args]), contextlib.redirect_stdout(io.StringIO()):
                return pin.main()

    def unchanged(self):
        return all(self.read(f) == t for f, t in FILES.items())

    def test_moves_pins_and_keeps_the_old_defaults_in_earlier(self):
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(
            self.read(pin.IMAGES_RS),
            f"""pub const EARLIER: &[(&str, &str)] = &[
    ("{A}@{OLDEST}", "one"),
    ("{A}@{OLD}", "one"),
    ("{B}@{OLD}", "book"),
];
""",
        )
        self.assertEqual(self.read("docs/x.md"), f"`{A}@{NEW}`, short `{A}@{NEW[:15]}…`\n")
        self.assertNotIn(OLD, self.read("packaging/images/x/Dockerfile"))
        pin.verify()

    def test_a_pin_that_is_the_default_again_leaves_earlier(self):
        self.run_script(OLDEST, b"oldest")
        self.assertNotIn(OLDEST, self.read(pin.IMAGES_RS))
        pin.verify()

    def test_check_writes_nothing(self):
        self.run_script(NEW, b"new", "--check")
        self.assertTrue(self.unchanged())

    def test_an_answer_that_is_no_digest_or_not_the_manifests_stops_all(self):
        for digest, body in ((None, b""), ("", b""), (NEW + "\n", b"new"), ("sha256:1\"; evil", b""), (NEW.upper(), b"new"), (NEW, b"other")):
            with self.subTest(digest=digest), self.assertRaises(SystemExit):
                self.run_script(digest, body)
            self.assertTrue(self.unchanged())

    def test_a_token_address_that_is_not_https_is_refused(self):
        headers = {"WWW-Authenticate": 'Bearer realm="file:///etc/x.json",service="x"'}
        with mock.patch.object(pin.urllib.request, "urlopen", side_effect=pin.urllib.error.HTTPError("u", 401, "no", headers, None)) as opened:
            with self.assertRaises(RuntimeError):
                pin.request(A.split(":")[0], "1", "HEAD")
        self.assertEqual(opened.call_count, 1)

    def test_a_default_that_cannot_be_read_stops_all(self):
        self.write("crates/coxswain-core/src/ebook.rs", "")
        with self.assertRaises(SystemExit):
            self.run_script()

    def test_verify_refuses_any_other_change(self):
        rs = pin.IMAGES_RS
        for name, f, change in (
            ("another file", "other.txt", lambda t: t + "y"),
            ("a new file", "new.txt", lambda t: "y"),
            ("a tag", "packaging/images/x/Dockerfile", lambda t: t.replace("c:3", "c:4")),
            ("more text", "docs/x.md", lambda t: t + "more\n"),
            ("a longer digest", "docs/x.md", lambda t: t.replace(NEW, NEW + "a")),
            ("a made-up earlier pin", rs, lambda t: t.replace("];", f'    ("{C}@{OLDEST}", "one"),\n];')),
            ("code in the list", rs, lambda t: t.replace("];", "evil!(),\n];")),
            ("an earlier pin lost", rs, lambda t: t.replace(f'    ("{A}@{OLDEST}", "one"),\n', "")),
            ("the list gone", rs, lambda t: ""),
            ("a list in another file", "docs/x.md", lambda t: t + "pub const EARLIER: x\n];\n"),
        ):
            with self.subTest(name):
                self.run_script()
                pin.verify()
                self.write(f, change(self.read(f) if os.path.exists(f) else ""))
                with self.assertRaises(SystemExit):
                    pin.verify()
                subprocess.run(["git", "checkout", "-q", "."], check=True)
                subprocess.run(["git", "clean", "-qf"], check=True)


if __name__ == "__main__":
    unittest.main()

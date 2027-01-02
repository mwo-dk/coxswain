#!/usr/bin/env python3
"""Tests kits-state.sh against a stand-in registry, and that the pins an author copies are the ones
the kits are tried with. Run: python3 packaging/test_kits.py"""
import http.server
import json
import os
import re
import subprocess
import threading
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
V = "3.5.0"
WHEEL, SDIST = f"coxswain_plugin-{V}-py3-none-any.whl", f"coxswain_plugin-{V}.tar.gz"


def pypi(*files):
    return 200, {"files": [{"filename": f} for f in files]}


def npm(**versions):
    return 200, {"versions": {v.strip("v").replace("_", "."): {"dist": {"attestations": {}} if by_release else {}} for v, by_release in versions.items()}}


class State(unittest.TestCase):
    def setUp(self):
        test = self

        class Registry(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                code, body = test.answer
                self.send_response(code)
                self.end_headers()
                self.wfile.write(json.dumps(body).encode())

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Registry)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def run_it(self, reg, answer, *mode):
        self.answer = answer
        url = f"http://127.0.0.1:{self.server.server_port}"
        r = subprocess.run([ROOT / "packaging/kits-state.sh", reg, V, *mode], capture_output=True, text=True,
                           env=os.environ | {"KITS_PYPI": url, "KITS_NPM": url, "KITS_RETRY": "0"})
        return r.returncode, r.stdout.strip()

    def test_each_state(self):
        cases = [
            # registry, its answer, the state, whether `check` passes
            ("pypi", (404, {}), "absent", True),
            ("pypi", pypi(), "missing", False),  # the project was made, then the upload failed
            ("pypi", pypi("coxswain_plugin-3.4.0.tar.gz"), "missing", False),
            ("pypi", pypi(WHEEL), "missing", False),  # half there
            ("pypi", pypi(WHEEL, SDIST), "published", True),
            ("npm", (404, {}), "absent", True),
            ("npm", npm(v3_4_0=False), "unproven", True),
            ("npm", npm(v3_4_0=False, v3_4_1=True), "missing", False),
            ("npm", npm(v3_5_0=False), "published", True),
            ("npm", npm(v3_5_0=True), "published", True),
        ]
        for reg, answer, state, passes in cases:
            with self.subTest(reg=reg, state=state, answer=answer):
                self.assertEqual(self.run_it(reg, answer), (0, state))
                code, said = self.run_it(reg, answer, "check")
                self.assertEqual(code == 0, passes, said)
                self.assertEqual("::warning" in said, state in ("absent", "unproven"), said)
                code, said = self.run_it(reg, answer, "preflight")
                self.assertEqual((code, "::error" in said), (0, False), said)
                self.assertEqual("not set up yet" in said, state in ("absent", "unproven"), said)

    def test_a_registry_that_does_not_answer(self):
        for reg in ("pypi", "npm"):
            self.assertEqual(self.run_it(reg, (500, {}))[0], 1)
            self.assertEqual(self.run_it(reg, (500, {}), "check")[0], 1)
            self.assertEqual(self.run_it(reg, (500, {}), "preflight")[0], 0)


class Pins(unittest.TestCase):
    def test_the_componentize_py_an_author_installs_is_the_one_tried(self):
        pin = re.search(r"^componentize-py==(\S+)", (ROOT / "plugins/sdk-python/requirements.txt").read_text(), re.M)[1]
        for page in ("plugins/sdk-python/README.md", "docs/plugins/first-plugin-python.md"):
            self.assertEqual(set(re.findall(r"componentize-py(?:==| )(\d+\.\d+\.\d+)", (ROOT / page).read_text())), {pin}, page)


if __name__ == "__main__":
    unittest.main()

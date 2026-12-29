#!/usr/bin/env python3
"""Runs the scripts of release.yml that decide what is published, against a stand-in `gh` that keeps
releases in a file: the steps of `draft` (create), `verify`, `publish`, `rehearse` (its draft check)
and `discard`, over first and second attempts and two runs for one version.

    python3 -m unittest tools/test_release_scripts.py

The scripts, their `env:` and the jobs' `needs` are read from the workflow as it stands, so nothing
here can drift from it: an expression this file does not know fails the test. No network, no token.
What it does not model: `if:`, and which jobs GitHub runs again. Needs bash and jq.
"""
import functools
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TAG = "v9.9.9"
A, B = "11", "22"  # two Release runs

GH = r'''#!/usr/bin/env -S python3 -I -S
import json, os, re, sys
def copy(a, b): open(b, "wb").write(open(a, "rb").read())
D = os.environ["DB"]
db = json.load(open(D + "/db.json"))
a = sys.argv[1:]
def save(): json.dump(db, open(D + "/db.json", "w"))
def die(m): sys.exit(m)
def out(o):
    if "-q" not in a: print(json.dumps(o)); return
    import subprocess
    sys.exit(subprocess.run(["jq", "-r", a[a.index("-q") + 1]], input=json.dumps(o), text=True).returncode)
def tagged(t): return next((r for r in db["rel"] if r["tag_name"] == t), None) or die("release not found")
tag = next((x for x in a[2:] if re.match(r"v\d", x)), None)
cmd = " ".join(a[:2])
for f in db["faults"]:  # [words of the call, how often it still fails, what gh says]
    if f[1] and f[0] in " ".join(a): f[1] -= 1; save(); die(f[2])
if a[0] == "api":
    path = next(x for x in a if re.match(r"repos/|https://uploads\.github\.com/", x))
    if path.startswith("https:"):
        m = re.fullmatch(r"https://uploads\.github\.com/repos/o/r/releases/(\d+)/assets\?name=([\w.-]+)", path) or die("stand-in gh: " + path)
        r = next((r for r in db["rel"] if r["id"] == int(m[1])), None) or die("gh: Not Found (HTTP 404)")
        f, name = a[a.index("--input") + 1], m[2]
        if name == os.environ.get("REFUSE"): die("upload refused")
        if any(x["name"] == name for x in r["assets"]): die("gh: Validation Failed (HTTP 422) already_exists")
        db["n"] += 1
        half = db["half"] == name  # a fault that leaves the file half uploaded, once
        if half: db["half"] = ""
        r["assets"].append({"id": db["n"], "name": name, "state": "starter" if half else "uploaded", "size": os.path.getsize(f)})
        copy(f, f"{D}/{db['n']}")
        save()
        sys.exit("gh: HTTP 502" if half else 0)
    path = path.split("?")[0]
    if "/git/matching-refs/" in path:
        out([{"ref": r} for r in db["refs"] if r.startswith("refs/" + path.split("/git/matching-refs/")[1])]); sys.exit()
    if "/git/refs/" in path: db["refs"].remove(path.split("/git/")[1]); save(); sys.exit()
    if m := re.search(r"/releases/assets/(\d+)$", path):
        for r in db["rel"]:
            for x in r["assets"]:
                if x["id"] == int(m[1]): r["assets"].remove(x); save(); sys.exit()
        die("gh: Not Found (HTTP 404)")
    m = re.search(r"/releases/(\d+)(/assets)?$", path) or die("stand-in gh: " + path)
    r = next((r for r in db["rel"] if r["id"] == int(m[1])), None) or die("gh: Not Found (HTTP 404)")
    out(r["assets"] if m[2] else r)
elif cmd == "run list":
    me = {"number": int(os.environ["GITHUB_RUN_NUMBER"]), "databaseId": int(os.environ["GITHUB_RUN_ID"]), "event": "push",
          "status": "in_progress", "displayTitle": "Release 9.9.9 (#1)", "headSha": os.environ["GITHUB_SHA"]}
    listed = [] if db["hidden"] else db["list"]
    if db["hidden"]: db["hidden"] -= 1; save()
    out(sorted(listed + [me], key=lambda r: -r["number"])[:int(a[a.index("--limit") + 1])])
elif cmd == "run cancel":
    db["cancelled"].append(a[2])
    if db["stops"]: db["runs"][a[2]] = "completed"
    if db["publishes"]: tagged(os.environ["TAG"])["draft"] = False
    save()
elif cmd == "run view": out({"status": db["runs"].get(a[2]) or die("HTTP 404: Not Found")})
elif cmd == "release view":
    r = tagged(tag) if tag else next((r for r in db["rel"] if not r["draft"]), None) or die("release not found")
    out({"isDraft": r["draft"], "body": r["body"], "databaseId": r["id"], "tagName": r["tag_name"]})
elif cmd == "release delete": db["rel"].remove(tagged(tag)); save()
elif cmd == "release create":
    db["n"] += 1
    db["rel"].append({"id": db["n"], "draft": True, "tag_name": tag, "assets": [], "body": open(a[a.index("--notes-file") + 1]).read()})
    save()
elif cmd == "release edit": tagged(tag)["draft"] = False; save()
elif cmd == "release download":
    to = a[a.index("-D") + 1]
    os.makedirs(to, exist_ok=True)
    for x in tagged(tag)["assets"]: copy(f"{D}/{x['id']}", f"{to}/{x['name']}")
else: die("stand-in gh: " + cmd)
'''


def block(lines, indent):
    """{key: (value, lines below)} of the mapping at `indent`, as release.yml is written."""
    found, key = {}, None
    for line in lines:
        m = re.match(rf" {{{indent}}}([\w-]+):(?: (.*))?$", line)
        if m:
            key = m[1]
            found[key] = ((m[2] or "").split(" # ")[0].strip(), [])
        elif key and (not line.strip() or line.startswith(" " * (indent + 1))):
            found[key][1].append(line)
        elif not line.lstrip().startswith("#"):
            key = None
    return found


def env_of(keys, indent):
    return {k: v[0] for k, v in block(keys.get("env", ("", []))[1], indent).items()}


def job(name):
    """A job of release.yml: its env, needs and the steps with a script."""
    text = (ROOT / ".github/workflows/release.yml").read_text().splitlines()
    keys = block(block(block(text, 0)["jobs"][1], 2)[name][1], 4)
    first, more = keys["needs"]
    needs = re.findall(r"[\w-]+", " ".join(re.sub(r"#.*", "", x) for x in [first, *more]))
    steps, cur = [], None
    for line in keys["steps"][1]:
        if line.startswith("      - "):
            cur = []
            steps.append(cur)
            line = line.replace("- ", "  ", 1)
        if cur is not None:
            cur.append(line)
    scripts = []
    for s in (block(s, 8) for s in steps):
        if "run" not in s:
            continue
        one, body = s["run"]
        scripts.append({
            "name": s.get("name", ("",))[0],
            "id": s.get("id", ("",))[0],
            "env": env_of(s, 10),
            "run": "\n".join(x[10:] for x in body) if one == "|" else one,
        })
    return {"env": env_of(keys, 6), "needs": needs, "steps": scripts}


JOBS = {j: job(j) for j in ("draft", "verify", "publish", "rehearse", "discard")}
BUILDS = [j for j in JOBS["verify"]["needs"] if j not in ("version", "draft", "freebsd-start", "macos-sign")]


@functools.cache
def files(*args):
    return subprocess.check_output([ROOT / "packaging/release-assets.sh", TAG, *args], text=True).split()


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


class ReleaseScripts(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        gh = self.tmp / "bin/gh"
        gh.write_text(GH)
        gh.chmod(0o755)
        # No waiting: each `sleep` notes itself.
        nap = self.tmp / "bin/sleep"
        nap.write_text("""#!/usr/bin/env -S python3 -I -S
import json, os, sys
p = os.environ["DB"] + "/db.json"
db = json.load(open(p))
db["naps"].append(sys.argv[1])
json.dump(db, open(p, "w"))
""")
        nap.chmod(0o755)
        few = self.tmp / "bin/seq"  # the wait for a run to stop, cut to five looks
        few.write_text("#!/bin/sh\necho 1 2 3 4 5\n")
        few.chmod(0o755)
        self.db(rel=[], runs={}, n=100, list=[], refs=[], faults=[], half="", naps=[], hidden=0, cancelled=[], stops=True, publishes=False)
        self.checked = ""  # verify's `files` output

    def db(self, **new):
        path = self.tmp / "db.json"
        now = json.loads(path.read_text()) if path.exists() else {}
        if new:
            path.write_text(json.dumps(now | new))
        return now | new

    def rel(self):
        """The one release there is."""
        (r,) = self.db()["rel"]
        return r

    def step(self, name, step, run, needs, cwd=None, **more):
        """Runs one script as GitHub does (bash -e), with its own env from the workflow."""
        github = {"github.token": "x", "github.repository": "o/r", "steps.stage.outputs.sha || needs.version.outputs.sha": "abc"}

        def value(text):
            m = re.fullmatch(r"\$\{\{ (.*) \}\}", text)
            if not m:
                return text
            if m[1] == "toJSON(needs)":
                return json.dumps({j: needs.get(j, {"result": "success", "outputs": {}}) for j in JOBS[name]["needs"]})
            if n := re.fullmatch(r"needs\.([\w-]+)\.outputs\.([\w-]+)", m[1]):
                self.assertIn(n[1], JOBS[name]["needs"], f"{name} reads a job it does not need")
                return needs.get(n[1], {}).get("outputs", {}).get(n[2], "")
            return github[m[1]]

        if cwd is None:
            cwd = Path(tempfile.mkdtemp(dir=self.tmp))
        for d in ("packaging", ".github"):
            if not (cwd / d).exists():
                (cwd / d).symlink_to(ROOT / d)
        out = Path(tempfile.mkstemp(dir=self.tmp)[1])
        env = {k: value(v) for k, v in (JOBS[name]["env"] | step["env"]).items()}
        env |= {"PATH": f"{self.tmp}/bin:{os.environ['PATH']}", "DB": str(self.tmp), "HOME": str(self.tmp),
                "GITHUB_OUTPUT": str(out), "GITHUB_RUN_ID": run, "GITHUB_RUN_NUMBER": run,
                "GITHUB_SHA": "abc", "GITHUB_RUN_ATTEMPT": "1"} | more
        p = subprocess.run(["bash", "-e", "-c", step["run"]], cwd=cwd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return p.returncode == 0, p.stdout, dict(x.split("=", 1) for x in out.read_text().splitlines())

    def needs(self, draft="", rehearsal=False, **outputs):
        return {"version": {"result": "success", "outputs": {"tag": TAG, "rehearsal": str(rehearsal).lower()}},
                "draft": {"result": "success", "outputs": {"tag": TAG, "id": str(draft), "sha": "abc"}}} | {
                    j: {"result": "success", "outputs": o} for j, o in outputs.items()}

    def draft(self, run, rehearsal=False):
        """The draft job's create step: whether it passed, its output, the draft's id."""
        (step,) = [s for s in JOBS["draft"]["steps"] if s["id"] == "create"]
        ok, log, out = self.step("draft", step, run, self.needs(rehearsal=rehearsal))
        return ok, log, out.get("id")

    def made(self, run, rehearsal=False):
        ok, log, i = self.draft(run, rehearsal)
        self.assertTrue(ok and i, log)
        return i

    def verify(self, run, i, seed="1", expired=(), changed=(), signed=False, signed_changed=False, **more):
        """Every script of verify, over the artifacts the build jobs hand on."""
        cwd = Path(tempfile.mkdtemp(dir=self.tmp))
        sums = {}
        for j in BUILDS:
            d = cwd / f"built/files-{j}"
            d.mkdir(parents=True)
            names = files("--job", j)
            text = {n: f"{sha(seed + n[:-7])}  {n[:-7]}\n" if n.endswith(".sha256") else seed + n for n in names}
            sums[j] = {"sums": "".join(f"{sha(t)}  {n}\n" for n, t in text.items())}
            for n, t in text.items():
                (d / n).write_text(t + ("x" if j in changed else ""))
            if j in expired:
                shutil.rmtree(d)
        if signed:
            lines = ""
            for j in ("desktop-macos-arm64", "desktop-macos-x64"):
                (cwd / "signed" / j).mkdir(parents=True)
                for n in files("--job", j):
                    (cwd / "signed" / j / n).write_text("signed" + n + ("x" if signed_changed else ""))
                    lines += f"{sha('signed' + n)}  {j}/{n}\n"
            sums["macos-sign"] = {"signed": "true", "sums": lines}
        log = ""
        for step in JOBS["verify"]["steps"]:
            ok, text, out = self.step("verify", step, run, self.needs(i, **sums), cwd, **more)
            log += text
            if not ok:
                return False, log
        self.checked = out["files"]
        return True, log

    def publish(self, run, i):
        (step,) = JOBS["publish"]["steps"]
        return self.step("publish", step, run, self.needs(i, verify={"files": self.checked}))[:2]

    def newer(self, number, title="A fix (#2)", event="push", status="in_progress", sha="def"):
        return {"number": number, "databaseId": number, "event": event, "status": status, "displayTitle": title, "headSha": sha}

    def discard(self, run, rehearsal=False, passes=True, **results):
        (step,) = JOBS["discard"]["steps"]
        needs = self.needs("1", rehearsal) | {j.replace("_", "-"): {"result": r, "outputs": {}} for j, r in results.items()}
        ok, log, _ = self.step("discard", step, run, needs)
        self.assertEqual(ok, passes, log)
        return log

    def passes(self, result):
        self.assertTrue(result[0], result[1])

    def stops(self, result, says):
        self.assertFalse(result[0], result[1])
        self.assertIn(says, result[1])

    def bytes_of(self, name):
        (x,) = [x for x in self.rel()["assets"] if x["name"] == name]
        return (self.tmp / str(x["id"])).read_text()

    def complete(self):
        self.assertEqual(sorted(x["name"] for x in self.rel()["assets"]), sorted([*files(), "SHA256SUMS"]))

    def test_a_lost_build_carries_on_in_the_same_draft(self):
        i = self.made(A)
        log = self.discard(A, unix_netbsd="cancelled", verify="skipped", publish="skipped", rehearse="skipped", freebsd_port="skipped")
        self.assertIn(f"rerun {A} --failed", log)
        self.assertIn("unix-netbsd (cancelled)", log)
        self.assertNotIn("freebsd-port", log)
        self.assertEqual(str(self.rel()["id"]), i)
        self.passes(self.verify(A, i))
        self.complete()
        self.passes(self.publish(A, i))
        self.assertFalse(self.rel()["draft"])

    def test_verify_again_leaves_nothing_of_the_attempt_before(self):
        i = self.made(A)
        self.stops(self.verify(A, i, REFUSE="SHA256SUMS"), "upload refused")
        self.passes(self.verify(A, i, seed="2"))
        self.complete()
        for n in files():
            if n.endswith(".sha256"):
                self.assertEqual(self.bytes_of(n).split()[0], sha("2" + n[:-7]))
            else:
                self.assertEqual(self.bytes_of(n), "2" + n)
        # An expired artifact is a gap, not the file left from before.
        self.stops(self.verify(A, i, seed="2", expired=["unix-netbsd"]), "missing: coxswain-desktop-v9.9.9-x86_64-unknown-netbsd")

    def test_only_the_bytes_a_job_names(self):
        i = self.made(A)
        self.stops(self.verify(A, i, changed=["freebsd"]), "not the bytes its output names")
        self.assertEqual(self.rel()["assets"], [])

    def test_signed_macos_files_replace_the_desktop_jobs(self):
        i = self.made(A)
        self.stops(self.verify(A, i, signed=True, signed_changed=True), "not the ones macos-sign made")
        self.assertEqual(self.rel()["assets"], [])
        self.passes(self.verify(A, i, signed=True))
        self.complete()
        for j in BUILDS:
            for n in files("--job", j):
                if j.startswith("desktop-macos"):
                    self.assertEqual(self.bytes_of(n), "signed" + n)
                    self.assertEqual(self.bytes_of(n + ".sha256").split()[0], sha("signed" + n))
                elif not n.endswith(".sha256"):
                    self.assertEqual(self.bytes_of(n), "1" + n)

    def test_publish_alone_again(self):
        i = self.made(A)
        self.passes(self.verify(A, i))
        self.assertIn(f"rerun {A} --failed", self.discard(A, publish="failure"))
        self.passes(self.publish(A, i))
        self.complete()
        self.assertFalse(self.rel()["draft"])

    def test_published_but_the_job_failed(self):
        i = self.made(A)
        self.passes(self.verify(A, i))
        self.passes(self.publish(A, i))
        self.assertIn("this run published", self.discard(A, publish="failure"))
        ok, log = self.publish(A, i)
        self.assertTrue(ok, log)
        self.assertIn("published already", log)
        self.stops(self.verify(A, i), "Published already")
        self.complete()

    def test_publish_takes_only_the_files_checked(self):
        i = self.made(A)
        self.passes(self.verify(A, i))
        (step,) = [s for s in JOBS["rehearse"]["steps"] if "draft-check.sh" in s["run"]]
        self.passes(self.step("rehearse", step, A, self.needs(i, verify={"files": self.checked})))
        self.assertFalse(self.verify(A, i, expired=["boms"])[0])
        self.stops(self.publish(A, i), "does not hold the files")
        self.checked = ""
        self.stops(self.publish(A, i), "does not hold the files")
        self.assertTrue(self.rel()["draft"])

    def test_a_newer_run_replaces_the_draft_and_the_older_one_stops(self):
        old = self.made(A)
        self.db(runs={A: "completed"})
        new = self.made(B)
        self.assertNotEqual(old, new)
        self.stops(self.verify(A, old), "No draft")
        self.stops(self.publish(A, old), "No draft")
        self.stops(self.verify(A, new), "Not this run's draft")
        self.assertIn("newest Release run", self.discard(A, publish="failure"))
        self.discard(A, rehearsal=True)
        self.assertEqual((str(self.rel()["id"]), self.rel()["assets"], self.rel()["draft"]), (new, [], True))

    def test_a_newer_releasing_run_stops_an_older_one_started_again(self):
        i = self.made(A)
        self.passes(self.verify(A, i))
        before = self.rel()
        for run in (self.newer(22, "Release", "workflow_dispatch"), self.newer(22, "Release", "workflow_dispatch", "queued"), self.newer(22, "Release 9.9.9 (#3)")):
            self.db(list=[run, *(self.newer(n) for n in range(23, 150))])
            self.stops(self.publish(A, i), "run 22 is newer")
            self.stops(self.verify(A, i), "run 22 is newer")
            self.stops(self.draft(A)[:2], "run 22 is newer")
        self.db(hidden=1)  # one answer without it
        self.stops(self.publish(A, i), "run 22 is newer")
        self.assertEqual(self.rel(), before)

    def test_newer_runs_that_do_not_release_stop_nothing(self):
        i = self.made(A)
        self.db(list=[self.newer(5, "Release", "workflow_dispatch"),  # older
                      self.newer(22, "Release", "workflow_dispatch", "completed"), self.newer(23, "Release 9.9.9 (#3)", status="completed"),
                      self.newer(24, "Release", "schedule"), self.newer(25, "Release 9.9.90 (#4)"), self.newer(26, "Release notes shorter"),
                      self.newer(27, "Rehearsal of the next release", "workflow_dispatch"),
                      self.newer(28, "Release", "workflow_dispatch", sha="abc"),  # the same commit
                      *(self.newer(n) for n in range(29, 250))])
        self.passes(self.verify(A, i))
        self.passes(self.publish(A, i))
        self.assertFalse(self.rel()["draft"])

    def test_an_older_run_does_not_take_the_draft_a_newer_failed_one_left(self):
        self.db(runs={A: "completed"})
        new = self.made(B)
        self.db(runs={B: "completed"}, list=[self.newer(22, "Release", "workflow_dispatch", "completed")])
        self.stops(self.draft(A)[:2], "run 22 is newer")
        self.assertEqual(str(self.rel()["id"]), new)
        self.db(rel=[])  # that one failed before its draft: it stops nothing
        self.made(A)

    def test_newer_runs_unread_stop_after_retries(self):
        i = self.made(A)
        self.passes(self.verify(A, i))
        self.db(faults=[["run list", 99, "gh: HTTP 502"]], naps=[])
        self.stops(self.publish(A, i), "Runs not read")
        self.assertEqual(self.db()["naps"], ["15", "30", "60", "120"])
        self.db(faults=[["run list", 99, "gh: Forbidden (HTTP 403)"]])
        self.stops(self.publish(A, i), "Runs not read")
        self.db(faults=[], list=[self.newer(n) for n in range(12, 400)])  # this run is further down than the list goes
        self.stops(self.publish(A, i), "not in the list")
        self.assertTrue(self.rel()["draft"])
        self.db(faults=[["run list", 2, "gh: HTTP 502"]], list=[])
        self.passes(self.publish(A, i))

    def test_a_rehearsal_asks_but_goes_on(self):
        i = self.made(A, rehearsal=True)
        self.db(list=[self.newer(22, "Release", "workflow_dispatch")])
        self.passes(self.verify(A, i))
        self.db(faults=[["run list", 99, "gh: Forbidden (HTTP 403)"]])
        self.stops(self.verify(A, i), "Runs not read")

    def test_a_newer_run_stops_the_older_one_in_its_builds(self):
        for rehearsal in (False, True):
            old = self.made(A, rehearsal)
            self.db(runs={A: "in_progress"}, cancelled=[])
            self.assertNotEqual(self.made(B), old)
            self.assertEqual(self.db()["cancelled"], [A])
            self.db(rel=[])

    def test_a_newer_run_never_stops_one_that_has_published(self):
        self.made(A)
        self.db(runs={A: "in_progress"}, rel=[self.rel() | {"draft": False}])
        ok, log, i = self.draft(B)
        self.assertTrue(ok, log)
        self.assertIsNone(i)
        self.assertEqual(self.db()["cancelled"], [])
        # It publishes between the look and the stop: the channels are its to complete.
        self.db(rel=[self.rel() | {"draft": True}], publishes=True)
        self.stops(self.draft(B)[:2], f"gh run rerun {A} --failed")
        self.assertFalse(self.rel()["draft"])

    def test_a_newer_run_never_takes_the_draft_of_one_at_work(self):
        i = self.made(A)
        self.db(runs={A: "in_progress"}, stops=False)
        self.stops(self.draft(B)[:2], "did not stop")
        self.db(runs={}, cancelled=[])  # its status cannot be read
        self.stops(self.draft(B)[:2], "could not read the status")
        self.db(runs={A: "in_progress"})
        ok, log, new = self.draft(B, rehearsal=True)  # a rehearsal leaves it to a release
        self.assertTrue(ok, log)
        self.assertIsNone(new)
        self.assertEqual((str(self.rel()["id"]), self.db()["cancelled"]), (i, []))

    def test_uploads_go_to_the_drafts_id(self):
        i = self.made(A)
        name = files("--job", "freebsd")[0]
        self.db(half=name)
        self.passes(self.verify(A, i))
        self.complete()
        (step,) = [s for s in JOBS["verify"]["steps"] if s["name"] == "Every file, uploaded completely"]
        self.passes(self.step("verify", step, A, self.needs(i))[:2])
        # Another draft under the tag: nothing reaches it.
        self.db(rel=[self.rel() | {"id": 999, "assets": []}])
        cwd = Path(tempfile.mkdtemp(dir=self.tmp))
        (cwd / name).write_text("x")
        up = {"run": f"bash .github/draft-upload.sh {name}", "env": {}}
        self.stops(self.step("verify", up, A, self.needs(i), cwd)[:2], "HTTP 404")
        self.assertEqual(self.rel()["assets"], [])

    def test_a_rerun_in_full_starts_a_new_draft(self):
        self.assertNotEqual(self.made(A), self.made(A))
        self.rel()

    def test_a_rehearsal_leaves_nothing(self):
        i = self.made(A, rehearsal=True)
        self.passes(self.verify(A, i))
        self.assertIn("Rehearsal passed", self.discard(A, rehearsal=True, publish="skipped"))
        self.assertEqual(self.db()["rel"], [])
        self.stops(self.verify(A, i), "No draft")

    def test_a_rehearsal_deletes_the_branches_of_all_its_attempts(self):
        ours = [f"refs/heads/rehearsal/{TAG}-{A}-{n}" for n in (1, 2)]
        others = [f"refs/heads/rehearsal/{TAG}-{A}0-1", f"refs/heads/rehearsal/{TAG}-{B}-1"]
        self.db(refs=ours + others)
        self.discard(A, rehearsal=True, publish="skipped")
        self.assertEqual(self.db()["refs"], others)

    def test_a_rehearsals_clean_up_survives_a_fault_and_says_when_it_cannot(self):
        self.made(A, rehearsal=True)
        self.db(refs=[f"refs/heads/rehearsal/{TAG}-{A}-1"], faults=[["release view", 99, "gh: HTTP 502"]])
        self.assertIn("not cleaned up", self.discard(A, rehearsal=True, passes=False, publish="skipped"))
        self.db(faults=[["release view", 1, "gh: HTTP 502"], ["release delete", 1, "gh: HTTP 502"], ["matching-refs", 1, "gh: HTTP 502"]])
        self.discard(A, rehearsal=True, publish="skipped")
        self.assertEqual((self.db()["rel"], self.db()["refs"]), ([], []))


if __name__ == "__main__":
    unittest.main()

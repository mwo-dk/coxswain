#!/usr/bin/env bash
# shellcheck disable=SC2016 # backticks below are markdown, not command substitution
# Build an anonymous demo home folder for screenshots: a few documents and two git
# repositories, one clean and one with every kind of change the git glyphs show.
#
#   docs/screenshots/demo-home.sh DIR
set -euo pipefail
d="${1:?usage: demo-home.sh DIR}"
d="${d%/}" # a symlink given as link/ is still seen as one
here="$(cd "$(dirname "$0")" && pwd)"
# DIR is made again from nothing, so it is removed first, but only when this script made it
# (its marker file is there) or it is empty: a real folder given by mistake is left alone.
marker=.config/coxswain-demo-home # in a folder the demo home has anyway: no new entry in a picture
if [ -e "$d" ] || [ -L "$d" ]; then
  if [ -d "$d" ] && [ ! -L "$d" ] && [ -f "$d/$marker" ]; then
    rm -rf "$d"
  elif [ -d "$d" ] && [ ! -L "$d" ] && [ -z "$(ls -A "$d")" ]; then
    rmdir "$d"
  else
    echo "demo-home.sh: $d exists and is not a demo home made by this script (no $marker in it): nothing removed. A demo home made before the marker: remove it yourself, then run this again" >&2
    exit 1
  fi
fi
mkdir -p "$d"/{Desktop,Documents,Downloads,Music,Pictures,Videos,projects/rocket/src,projects/website}
cd "$d"
mkdir -p .config && : > "$marker"

# Each git call an hour after the last, the last one an hour ago: a history with real dates.
n=0
g() {
  n=$((n + 1))
  local when=$(( $(date +%s) - (40 - n) * 3600 ))
  GIT_AUTHOR_DATE="@$when" GIT_COMMITTER_DATE="@$when" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -c user.name="Demo User" \
    -c user.email=demo@example.com -c commit.gpgsign=false -c init.defaultBranch=master "$@"
}

truncate -s 12K Documents/letter.odt
python3 "$here/demo-docs.py" "$d"
# Local model stores (Ollama, Hugging Face, LM Studio): real headers, sparse weights.
python3 "$here/demo-local-models.py" "$d"
printf '# Notes\n\n- Book the ferry\n- Renew the domain\n- Try `coxswain` on the laptop\n' > Documents/notes.md
# A real ISO with a few files, for the disk image preview; an empty one without bsdtar.
if command -v bsdtar >/dev/null; then
  iso="$(mktemp -d)"
  mkdir -p "$iso/docs"
  printf 'Setup 1.0\n\nRun install.sh, or read docs/install.md.\n' > "$iso/README.txt"
  printf '#!/bin/sh\necho Installing...\n' > "$iso/install.sh"
  printf '# Installing\n\n1. Mount nothing: Coxswain reads it as it is.\n' > "$iso/docs/install.md"
  bsdtar --format=iso9660 --options 'iso9660:volume-id=SETUP_1_0,iso9660:rockridge' -cf Downloads/setup.iso -C "$iso" .
  rm -rf "$iso"
else
  truncate -s 5M Downloads/setup.iso
fi
# Real pictures for the thumbnail view and the preview (ImageMagick draws them).
img() { magick -size 1200x800 "$@"; }
img gradient:'#0b3d91'-'#f4a261' -swirl 60 Pictures/sunset.jpg
img plasma:'#2a9d8f'-'#264653' -blur 0x2 Pictures/lagoon.jpg
img radial-gradient:'#ffd166'-'#ef476f' Pictures/glow.jpg
img plasma:'#8ecae6'-'#023047' Pictures/holiday.jpg
img gradient:'#606c38'-'#fefae0' -wave 60x300 -resize 1200x800! Pictures/hills.png
img xc:'#1d3557' -fill '#e63946' -draw 'circle 600,400 600,150' -fill '#f1faee' -draw 'circle 600,400 600,300' Pictures/target.png
cp Pictures/lagoon.jpg Downloads/wallpaper.jpg
# A one-page PDF for the preview pane.
magick -size 1240x1754 xc:white -font "$(fc-match -f '%{file}' sans)" -fill '#1d3557' -pointsize 64 -annotate +120+220 'Launch report' \
  -fill '#333' -pointsize 34 -annotate +120+320 'Rocket, flight 7: nominal ascent, early engine cut-off.' \
  -fill '#2a9d8f' -draw 'rectangle 120,420 1120,900' -fill white -pointsize 40 -annotate +160+680 'Speed over time' \
  Documents/launch-report.pdf

cd projects/website
cat > package.json <<'EOF'
{
  "name": "website",
  "version": "0.3.0",
  "scripts": { "dev": "vite", "build": "vite build" }
}
EOF
printf '# Website\n\nThe landing page.\n' > README.md
g init -q && g add README.md package.json && g commit -qm "Start the site"
printf '<!doctype html>\n<title>Rocket</title>\n<link rel="stylesheet" href="style.css">\n<h1>Rocket</h1>\n' > index.html
g add index.html && g commit -qm "Add the landing page"
printf 'body { font-family: sans-serif; margin: 2rem; }\nh1 { color: #0a6; }\n' > style.css
g add style.css && g commit -qm "Style the heading"

cd ../rocket
cat > Cargo.toml <<'EOF'
[package]
name = "rocket"
version = "0.1.0"
edition = "2024"
EOF
printf 'target/\n' > .gitignore
printf '# Rocket\n\nA tiny launch simulator.\nRun it with `cargo run`.\n' > README.md
g init -q && g add . && g commit -qm "Cargo project"
cat > src/engine.rs <<'EOF'
pub struct Engine {
    pub thrust: f64,
    pub fuel: f64,
}

impl Engine {
    pub fn new(thrust: f64, fuel: f64) -> Self {
        Engine { thrust, fuel }
    }

    /// Burn for `secs` seconds and return the impulse delivered.
    pub fn burn(&mut self, secs: f64) -> f64 {
        let used = secs.min(self.fuel);
        self.fuel -= used;
        used * self.thrust
    }
}
EOF
g add src/engine.rs && g commit -qm "Add the engine"
cat > src/main.rs <<'EOF'
mod engine;

use engine::Engine;

fn main() {
    let mut engine = Engine::new(9.8, 30.0);
    let mut speed = 0.0;
    for second in 0..10 {
        speed += engine.burn(1.0) - 9.81;
        println!("t={second:>2}s speed={speed:.1} m/s");
    }
}
EOF
g add src/main.rs && g commit -qm "Fly for ten seconds"
mkdir -p target/debug && truncate -s 3M target/debug/rocket
sed -i 's/tiny/small/' README.md && g commit -qam "Reword the readme"
# Another author, a fix and a rename, for the history (Ctrl+G) and the Last commit column.
ada() { g -c user.name=Ada -c user.email=ada@example.com "$@"; }
mkdir -p docs && printf '# Launch plan\n\n1. Fuel the tanks.\n2. Clear the pad.\n3. Arm the igniter.\n4. Count down from ten.\n5. Lift off.\n' > docs/plan.md
g add docs && g commit -qm "Write the launch plan"
sed -i 's|let used = secs.min(self.fuel);|let used = secs.min(self.fuel); // the valve closes on time now|' src/engine.rs
ada commit -qam "Fix the fuel valve"
g mv docs/plan.md docs/launch-plan.md && printf 'Hold at T-10 if the wind is over 12 m/s.\n' >> docs/launch-plan.md
g add docs && ada commit -qm "Rename the plan, add the wind rule"
# A branch merged back, for the graph of the history (Ctrl+G, Alt+A).
g checkout -q -b wind-check HEAD~1 && printf 'pub fn wind_ok(speed: f64) -> bool {\n    speed <= 12.0\n}\n' > src/wind.rs
g add src/wind.rs && ada commit -qm "Check the wind" && g checkout -q master
g merge -q --no-ff -m "Merge the wind check" wind-check && g branch -q -d wind-check

g init -q --bare "$d/.remotes/rocket.git"
g remote add origin "$d/.remotes/rocket.git"
g push -q -u origin master
# A fetch, for the last fetch the git line's tooltip and the info line show.
g fetch -q origin
# The bare repository's real path would show as the remote: a URL of the kind a project has.
g remote set-url origin https://git.example.org/demo/rocket.git
printf '\n## Build\n\n    cargo build --release\n' >> README.md && g commit -qam "Document the build"
# A branch one commit ahead, for the branches folder (Alt+B).
g checkout -q -b feature/engine && printf 'pub fn throttle(level: f64) -> f64 {\n    level.clamp(0.0, 1.0)\n}\n' > src/throttle.rs
g add src/throttle.rs && g commit -qm "Add the throttle" && g checkout -q master

echo "Launch window: Tuesday" >> README.md && g stash -q
sed -i 's/30.0/45.0/' src/main.rs
printf 'pub const TANK: f64 = 45.0;\n' > src/fuel.rs && g add src/fuel.rs
printf 'Add a landing burn\n' > TODO.txt

# Archives, for the preview's contents list, browsing and extracting: a tar.gz, a zip and a 7z,
# and two locked ones (password "rocket"), the 7z with its names locked too.
cd "$d" && tar czf Downloads/website-0.3.0.tar.gz --exclude=.git -C projects website
python3 -c 'import sys, zipfile
d = sys.argv[1]
with zipfile.ZipFile(d + "/Downloads/rocket-src.zip", "w", zipfile.ZIP_DEFLATED) as z:
    for f in ("Cargo.toml", "README.md", "src/main.rs", "src/engine.rs"):
        z.write(d + "/projects/rocket/" + f, "rocket/" + f)' "$d"
if command -v 7z >/dev/null; then
  (cd projects && 7z a -bd -bso0 "$d/Downloads/website-0.3.0.7z" website '-xr!.git')
  (cd Documents && 7z a -bd -bso0 -tzip -procket "$d/Documents/secret.zip" debrief.docx notes.md)
  (cd Documents && 7z a -bd -bso0 -procket -mhe=on "$d/Documents/secret.7z" budget.xlsx notes.md)
fi
# A Parquet table (pyarrow through uv; left out without uv).
if command -v uv >/dev/null; then
  uv run -q --with pyarrow python -c 'import sys, pyarrow as pa, pyarrow.parquet as pq
months = ["January", "February", "March", "April", "May", "June"] * 50
# More columns than a pane shows, for the picture of a table moved sideways (gui-tables.png).
pads = ["LC-39A", "SLC-40", "LC-1"] * 100
pq.write_table(pa.table({"flight": list(range(1, 301)), "month": months,
    "fuel_t": [round(38 + (i * 7) % 23 + 0.5, 1) for i in range(300)],
    "vehicle": ["Rocket 1"] * 300, "pad": pads, "crew": [2 + i % 3 for i in range(300)],
    "apogee_km": [round(180 + (i * 13) % 240, 1) for i in range(300)],
    "max_q_kpa": [round(28 + (i * 5) % 9 + 0.25, 2) for i in range(300)],
    "burn_s": [150 + (i * 11) % 40 for i in range(300)],
    "weather": ["clear", "light wind", "high cloud"] * 100,
    "outcome": ["nominal"] * 299 + ["early cut-off"]}), sys.argv[1] + "/Documents/flights.parquet")' "$d" || true
fi

# Duplicates, the way an old disk has them: a backup of Pictures, a PDF downloaded twice and a
# document kept in two places.
mkdir -p "$d/Backups/old-laptop-2019"
cp -r "$d/Pictures" "$d/Backups/old-laptop-2019/Pictures"
cp "$d/Documents/launch-report.pdf" "$d/Downloads/launch-report (1).pdf"
cp "$d/Documents/debrief.docx" "$d/Backups/old-laptop-2019/debrief.docx"
touch -d "2019-06-01 12:00" "$d/Backups/old-laptop-2019/debrief.docx"

# A folder nothing can be written to, for the picture of a copy that fails.
mkdir -p "$d/Backups/read-only" && chmod 555 "$d/Backups/read-only"

# No "new version" notice in the pictures.
mkdir -p "$d/.config/coxswain" && printf 'check_updates = false\n\n# The name index of the demo home only: / in the sandbox is the host'"'"'s root.\n[search]\nname_roots = ["/home/demo"]\n# Not waiting for an idle machine: the pictures need the files read.\nbackground = "full"\n' > "$d/.config/coxswain/config.toml"
# A git config of the demo user's own, for the Git config view (Alt+C): an include, a password
# it hides, and an email the repository sets again.
printf '[user]\n\tname = Demo User\n\temail = demo@example.com\n[init]\n\tdefaultBranch = master\n[sendemail]\n\tsmtpServer = smtp.example.com\n\tsmtpPass = launch-day-42\n[include]\n\tpath = .gitconfig-aliases\n' > "$d/.gitconfig"
printf '[alias]\n\tst = status --short\n\tlg = log --oneline --graph\n' > "$d/.gitconfig-aliases"
GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C "$d/projects/rocket" config user.email demo@rocket.example.org
# Build provenance for a release in Downloads: built from the commit before HEAD, named in a
# GitHub remote that is never fetched (projects/rocket in the other pane finds the checkout).
# One archive matches, one was changed after the build, one is missing, and an image.
g -C "$d/projects/rocket" remote add github https://github.com/demo/rocket.git
built="$(g -C "$d/projects/rocket" rev-parse HEAD~1)"
mkdir -p "$d/Downloads/rocket-1.4.0"
python3 - "$d/Downloads/rocket-1.4.0" "$built" <<'PY'
import base64, hashlib, json, sys
out, commit = sys.argv[1], sys.argv[2]
files = {"rocket-1.4.0-x86_64-linux.tar.gz": b"rocket 1.4.0 for x86_64\n", "rocket-1.4.0-aarch64-linux.tar.gz": b"rocket 1.4.0 for aarch64\n"}
for name, data in files.items():
    open(f"{out}/{name}", "wb").write(data)
subject = lambda name, data: {"name": name, "digest": {"sha256": hashlib.sha256(data).hexdigest()}}
statement = {
    "_type": "https://in-toto.io/Statement/v1",
    "subject": [subject(n, d) for n, d in files.items()] + [subject("rocket-1.4.0-x86_64.msi", b"msi"), {"name": "ghcr.io/demo/rocket", "digest": {"sha256": hashlib.sha256(b"image").hexdigest()}}],
    "predicateType": "https://slsa.dev/provenance/v1",
    "predicate": {
        "buildDefinition": {
            "buildType": "https://actions.github.io/buildtypes/workflow/v1",
            "externalParameters": {"workflow": {"ref": "refs/tags/v1.4.0", "repository": "https://github.com/demo/rocket", "path": ".github/workflows/release.yml"}},
            "internalParameters": {"github": {"event_name": "push", "repository_id": "1", "repository_owner_id": "2", "runner_environment": "github-hosted"}},
            "resolvedDependencies": [{"uri": "git+https://github.com/demo/rocket@refs/tags/v1.4.0", "digest": {"gitCommit": commit}}],
        },
        "runDetails": {
            "builder": {"id": "https://github.com/actions/runner/github-hosted"},
            "metadata": {"invocationId": "https://github.com/demo/rocket/actions/runs/7/attempts/1", "startedOn": "2026-10-05T09:12:00Z", "finishedOn": "2026-10-05T09:26:00Z"},
        },
    },
}
# Changed after the build: this archive no longer has the digest the provenance names.
open(f"{out}/rocket-1.4.0-aarch64-linux.tar.gz", "ab").write(b"patched\n")
envelope = {"payloadType": "application/vnd.in-toto+json", "payload": base64.b64encode(json.dumps(statement).encode()).decode(), "signatures": []}
open(f"{out}/rocket-1.4.0.intoto.jsonl", "w").write(json.dumps(envelope) + "\n")
PY

# A CBOM next to the source it was scanned from, and an older scan to compare with: CBOMkit's
# real scan of Keycloak (Apache-2.0, from the BOM test fixtures), with a stub for every file it
# names, so "Found in" finds them.
mkdir -p "$d/projects/keycloak" "$d/projects/keycloak-last-month"
cp "$here/../../crates/coxswain-core/src/bom/testdata/cbomkit/keycloak.cdx.json" "$d/projects/keycloak/cbom.cdx.json"
python3 - "$d/projects" <<'PY'
import json, os, sys
projects = sys.argv[1]
doc = json.load(open(f"{projects}/keycloak/cbom.cdx.json"))
for c in doc["components"]:
    for o in c.get("evidence", {}).get("occurrences", []):
        path = os.path.join(projects, "keycloak", o["location"])
        os.makedirs(os.path.dirname(path), exist_ok=True)
        name = os.path.basename(path).rsplit(".", 1)[0]
        open(path, "w").write(f"package org.keycloak;\n\npublic class {name} {{\n}}\n")
# A month earlier: SHA-256 where SHA-1 is now, no DSA yet, and an RC4 that has since gone.
c = doc["components"]
sha1 = next(x for x in c if x["name"] == "SHA1")
sha1["name"] = "SHA256"
sha1["cryptoProperties"]["oid"] = "2.16.840.1.101.3.4.2.1"
sha1["cryptoProperties"].setdefault("algorithmProperties", {})["parameterSetIdentifier"] = "256"
dsa = lambda x: x["name"] == "DSA" or x.get("evidence", {}).get("occurrences", [{}])[0].get("location", "").endswith("DSAKeyValueType.java")
gone = {x["bom-ref"] for x in c if dsa(x)}
doc["components"] = [x for x in c if x["bom-ref"] not in gone]
doc["dependencies"] = [x for x in doc.get("dependencies", []) if x["ref"] not in gone]
doc["components"].append({"type": "cryptographic-asset", "bom-ref": "rc4", "name": "RC4",
    "cryptoProperties": {"assetType": "algorithm", "algorithmProperties": {"primitive": "stream-cipher"}},
    "evidence": {"occurrences": [{"location": "services/src/main/java/org/keycloak/keys/LegacyCipher.java", "line": 40}]}})
json.dump(doc, open(f"{projects}/keycloak-last-month/cbom.cdx.json", "w"), indent=2)
PY

# For the pictures of single features: two scripts for the F2 menu, a script to look at the
# properties of, a draft to delete, a report to move, budgets in two languages for search by
# meaning and Ask, holiday pictures to batch-rename (one name already taken), a photo with EXIF,
# a slide deck and a draw.io diagram with two pages.
mkdir -p "$d/.config/coxswain/scripts" "$d/Pictures/Holiday"
printf '#!/bin/sh\nfor f in "$@"; do magick "$f" -resize 400x "thumb-$(basename "$f")"; done\n' > "$d/.config/coxswain/scripts/Make thumbnails"
printf '#!/bin/sh\nrsync -a "$@" backup:pictures/\n' > "$d/.config/coxswain/scripts/Upload"
chmod +x "$d/.config/coxswain/scripts/"*
printf '#!/bin/sh\n# Deploy the site\nrsync -a --delete dist/ web:/srv/rocket/\n' > "$d/projects/rocket/deploy.sh" && chmod 755 "$d/projects/rocket/deploy.sh"
cp "$d/Documents/debrief.docx" "$d/Documents/old-draft.docx"
cp "$d/Documents/launch-report.pdf" "$d/Documents/report.pdf"
printf 'Fuel budget 2026\n\nThe rocket fuel costs 2,105 kEUR in April and 2,655 kEUR in June: fuel is the largest cost of each launch.\n' > "$d/Documents/budget.txt"
printf 'Brændstofbudget 2026\n\nRaketbrændstoffet koster 2.105 kEUR i april og 2.655 kEUR i juni: brændstof er den største udgift ved hver opsendelse.\n' > "$d/Documents/budget-da.txt"
for i in $(seq -w 1 12); do magick -size 600x400 -seed "$i" plasma:'#8ecae6'-'#023047' "$d/Pictures/Holiday/IMG_00$i.jpg"; done
cp "$d/Pictures/Holiday/IMG_0003.jpg" "$d/Pictures/Holiday/Holiday-0004.jpg"
cat > "$d/projects/paper/launch-pad.drawio" <<'EOF'
<mxfile host="Coxswain demo"><diagram id="p1" name="Pad"><mxGraphModel dx="800" dy="600" grid="1" gridSize="10"><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="Fuel tank" style="shape=cylinder3;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;" vertex="1" parent="1"><mxGeometry x="40" y="60" width="90" height="110" as="geometry"/></mxCell><mxCell id="3" value="Valve" style="rhombus;whiteSpace=wrap;html=1;fillColor=#fff2cc;strokeColor=#d6b656;" vertex="1" parent="1"><mxGeometry x="200" y="80" width="80" height="70" as="geometry"/></mxCell><mxCell id="4" value="Engine" style="rounded=1;whiteSpace=wrap;html=1;fillColor=#f8cecc;strokeColor=#b85450;" vertex="1" parent="1"><mxGeometry x="350" y="85" width="110" height="60" as="geometry"/></mxCell><mxCell id="5" edge="1" parent="1" source="2" target="3" style="endArrow=classic;html=1;"><mxGeometry relative="1" as="geometry"/></mxCell><mxCell id="6" edge="1" parent="1" source="3" target="4" style="endArrow=classic;html=1;"><mxGeometry relative="1" as="geometry"/></mxCell></root></mxGraphModel></diagram><diagram id="p2" name="Countdown"><mxGraphModel dx="800" dy="600" grid="1" gridSize="10"><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="T-10 Hold?" style="rounded=1;whiteSpace=wrap;html=1;" vertex="1" parent="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell><mxCell id="3" value="Lift-off" style="ellipse;whiteSpace=wrap;html=1;fillColor=#d5e8d4;" vertex="1" parent="1"><mxGeometry x="240" y="40" width="120" height="60" as="geometry"/></mxCell><mxCell id="4" edge="1" parent="1" source="2" target="3" style="endArrow=classic;html=1;"><mxGeometry relative="1" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>
EOF
# The photo's EXIF and the deck need Pillow and python-pptx (through uv; left out without it).
if command -v uv >/dev/null; then
  (cd "$d" && uv run -q --with pillow --with python-pptx python "$here/demo-extras.py") || true
fi
# Old files: an Amiga IFF picture, a comic of the pictures above, a dBase table, a tracker
# module and a mailbox (Python's own library only).
(cd "$d" && python3 "$here/demo-old.py")
# Neural network models: ONNX, TensorFlow Lite, Core ML (a file and a package) and Keras.
python3 "$here/demo-models.py" "$d/projects/vision"
# A web page saved from the web: its own stylesheet beside it, its pictures still on the web.
printf 'body { font-family: serif; margin: 2rem; background: #fdf6e3; color: #333; }\nh1 { color: #b58900; }\nimg { width: 240px; height: 140px; border: 1px solid #ccc; }\n' > "$d/Downloads/launch-news.css"
cat > "$d/Downloads/launch-news.html" <<'EOF'
<!doctype html>
<title>Launch news</title>
<link rel="stylesheet" href="launch-news.css">
<h1>Flight 7 lifts off</h1>
<p>The rocket left the pad at 08:00 and flew for 92 seconds.</p>
<img src="https://example.com/images/liftoff.jpg" alt="Lift-off"> <img src="https://example.com/images/crowd.jpg" alt="The crowd">
<p>Pictures: the launch team.</p>
EOF
# A self-contained report with its own script: a search box that filters its rows, which runs
# only with Run this page's scripts (#1565).
cat > "$d/Documents/test-report.html" <<'EOF'
<!doctype html>
<meta charset="utf-8">
<title>Flight 7 test report</title>
<style>
  body { font-family: sans-serif; margin: 1.5rem; color: #222; }
  h1 { font-size: 1.4rem; } input { font-size: 1rem; padding: .3rem; width: 16rem; }
  table { border-collapse: collapse; margin-top: 1rem; } td, th { border: 1px solid #ccc; padding: .3rem .6rem; text-align: left; }
  .pass { color: #2e7d32; } .fail { color: #c62828; font-weight: bold; } #count { color: #666; margin-left: .6rem; }
</style>
<h1>Flight 7 test report</h1>
<p><input id="q" placeholder="Search the tests"><span id="count">Search needs this page's scripts.</span></p>
<table id="t">
  <tr><th>Test</th><th>Result</th><th>Time</th></tr>
  <tr><td>engine ignition</td><td class="pass">passed</td><td>0.8 s</td></tr>
  <tr><td>engine shutdown</td><td class="pass">passed</td><td>0.6 s</td></tr>
  <tr><td>fuel valve opens</td><td class="pass">passed</td><td>0.2 s</td></tr>
  <tr><td>fuel valve closes</td><td class="fail">failed</td><td>1.4 s</td></tr>
  <tr><td>guidance roll</td><td class="pass">passed</td><td>2.1 s</td></tr>
  <tr><td>guidance pitch</td><td class="pass">passed</td><td>2.0 s</td></tr>
  <tr><td>parachute deploy</td><td class="pass">passed</td><td>3.2 s</td></tr>
</table>
<script>
  const q = document.getElementById("q"), rows = [...document.querySelectorAll("#t tr")].slice(1), count = document.getElementById("count");
  const show = () => {
    let n = 0;
    for (const r of rows) n += (r.hidden = !r.textContent.toLowerCase().includes(q.value.toLowerCase())) ? 0 : 1;
    count.textContent = `${n} of ${rows.length} tests`;
  };
  q.addEventListener("input", show);
  show();
</script>
EOF
# Old languages, for the highlighted previews and the terminal app's viewer.
mkdir -p "$d/projects/legacy"
cat > "$d/projects/legacy/PAYROLL.cbl" <<'EOF'
      *> Payroll for the launch crew, as it ran in 1979.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. PAYROLL.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01  CREW-COUNT        PIC 9(3)    VALUE 12.
       01  HOURLY-RATE       PIC 9(3)V99 VALUE 18.50.
       01  HOURS             PIC 9(3)    VALUE 40.
       01  WEEKLY-PAY        PIC 9(6)V99.
       PROCEDURE DIVISION.
       MAIN-PARA.
           MULTIPLY HOURLY-RATE BY HOURS GIVING WEEKLY-PAY.
           DISPLAY "CREW: " CREW-COUNT.
           DISPLAY "WEEKLY PAY EACH: " WEEKLY-PAY.
           IF WEEKLY-PAY > 500
               DISPLAY "OVERTIME REVIEW"
           END-IF.
           STOP RUN.
EOF
cat > "$d/projects/legacy/orbit.f90" <<'EOF'
! Orbital period of a circular orbit, in minutes.
program orbit
  implicit none
  real, parameter :: mu = 398600.4418   ! km^3/s^2, the Earth
  real :: radius, period
  integer :: i
  do i = 1, 5
    radius = 6371.0 + 200.0 * i
    period = 2.0 * 3.14159265 * sqrt(radius**3 / mu) / 60.0
    print '(A, F8.1, A, F6.1, A)', 'r = ', radius, ' km: ', period, ' min'
  end do
end program orbit
EOF
# Chess: three classics of the 1850s (public domain), one with comments and a variation, and a
# few positions, for Chess games (docs/previews/chess.md).
mkdir -p "$d/Documents/Chess"
cat > "$d/Documents/Chess/classics.pgn" <<'EOF'
[Event "Paris"]
[Site "Paris FRA"]
[Date "1858.11.02"]
[Round "?"]
[White "Morphy, Paul"]
[Black "Duke Karl / Count Isouard"]
[Result "1-0"]
[ECO "C41"]

1.e4 e5 2.Nf3 d6 3.d4 Bg4 {A weak move already: the bishop is given for a knight.} 4.dxe5
Bxf3 5.Qxf3 dxe5 6.Bc4 Nf6 7.Qb3 Qe7 8.Nc3 c6 9.Bg5 b5 $2 10.Nxb5! cxb5 11.Bxb5+ Nbd7
12.O-O-O Rd8 13.Rxd7! Rxd7 14.Rd1 Qe6 15.Bxd7+ Nxd7 (15...Qxd7 16.Qb8+ Ke7 17.Qxe5+ Kd8
18.Bxf6+ gxf6 19.Qxf6+ $18) 16.Qb8+!! Nxb8 17.Rd8# {The Opera Game.} 1-0

[Event "London"]
[Site "London ENG"]
[Date "1851.06.21"]
[Round "?"]
[White "Anderssen, Adolf"]
[Black "Kieseritzky, Lionel"]
[Result "1-0"]
[ECO "C33"]

1.e4 e5 2.f4 exf4 3.Bc4 Qh4+ 4.Kf1 b5 5.Bxb5 Nf6 6.Nf3 Qh6 7.d3 Nh5 8.Nh4 Qg5 9.Nf5 c6
10.g4 Nf6 11.Rg1 cxb5 12.h4 Qg6 13.h5 Qg5 14.Qf3 Ng8 15.Bxf4 Qf6 16.Nc3 Bc5 17.Nd5 Qxb2
18.Bd6 Bxg1 19.e5 Qxa1+ 20.Ke2 Na6 21.Nxg7+ Kd8 22.Qf6+ Nxf6 23.Be7# 1-0

[Event "Berlin"]
[Site "Berlin GER"]
[Date "1852.??.??"]
[Round "?"]
[White "Anderssen, Adolf"]
[Black "Dufresne, Jean"]
[Result "1-0"]
[ECO "C52"]

1.e4 e5 2.Nf3 Nc6 3.Bc4 Bc5 4.b4 Bxb4 5.c3 Ba5 6.d4 exd4 7.O-O d3 8.Qb3 Qf6 9.e5 Qg6
10.Re1 Nge7 11.Ba3 b5 12.Qxb5 Rb8 13.Qa4 Bb6 14.Nbd2 Bb7 15.Ne4 Qf5 16.Bxd3 Qh5
17.Nf6+ gxf6 18.exf6 Rg8 19.Rad1 Qxf3 20.Rxe7+ Nxe7 21.Qxd7+ Kxd7 22.Bf5+ Ke8 23.Bd7+ Kf8
24.Bxe7# 1-0
EOF
printf '%s\n' 'r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - bm Qxf7#; id "Scholar'"'"'s mate";' \
  '6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - bm Rd8#; id "Back rank";' > "$d/Documents/Chess/mates.epd"
# The same three games as a SCID database (made by SCID 4.7 from classics.pgn), for SCID
# databases (docs/previews/chess.md#scid-databases): the index, the games and the names.
printf '%s' 'U2NpZC5zaQABkAAAAAAAAAMAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIYAAAAAAAAAAQAAAAAAAAAVIXtUAA6FYgAAAAC7FHVVIQazTFYAAAAAAAAAAIYANgAAAAAAAgADAAABAAEAABAAdzwADnbVAAAAALkGZqUtCrOmxZjhAAAAAAAAvAA4AAAAAAACAAQAAAIAAgAAEACA9QAOeAAAAAAAyhhmhC8Is+3GFAAAAAA=' | base64 -d > "$d/Documents/Chess/club.si4"
printf '%s' 'AADPz2exvz4MsjVDVbBaYUFDdCihNp8LAicLAaJZJAkTHgsBHnNNU2UNRHNPAkFkBj0yRG0LEg5PCwNlfwwPQSB3ZWFrIG1vdmUgYWxyZWFkeTogdGhlIGJpc2hvcCBpcyBnaXZlbiBmb3IgYSBrbmlnaHQuAFRoZSBPcGVyYSBHYW1lLgAAAM/P38BaQ18Fn1lhZ02xZGZHZmWh72V2ot9N0UxDVWg1Rm0oUihFSTtecUFABiFoBE1hNA8AAM/PZyJaUp9RoVi/wgrBQ1FDbcFGdGM4n0wRQVhRJjEoRmVbRyjCwnYTR1V+JkBzAVUIWwU0Dw==' | base64 -d > "$d/Documents/Chess/club.sg4"
printf '%s' 'U2NpZC5zbgAAAAAAAAAFAAADAAADAAABAAACAAABAAABAAADAAICEEFuZGVyc3NlbiwgQWRvbGYABAEOAER1ZnJlc25lLCBKZWFuAAEBGQJrZSBLYXJsIC8gQ291bnQgSXNvdWFyZAADARMAS2llc2VyaXR6a3ksIExpb25lbAAAAQwATW9ycGh5LCBQYXVsAAIBBkJlcmxpbgABAQYATG9uZG9uAAABBQBQYXJpcwACAQpCZXJsaW4gR0VSAAEBCgBMb25kb24gRU5HAAABCQBQYXJpcyBGUkEAAAMBPw==' | base64 -d > "$d/Documents/Chess/club.sn4"
# A tiny Polyglot opening book made for the demo (four positions, weights made up), for Opening
# books (docs/previews/chess.md#opening-books): next to the games, so their board shows its moves.
printf '\x08\x44\x93\x1a\x6e\xf4\xb9\xa0\x01\x5a\x00\x0a\x00\x00\x00\x00\x08\x44\x93\x1a\x6e\xf4\xb9\xa0\x01\x95\x00\x5a\x00\x00\x00\x00\x46\x3b\x96\x18\x16\x91\xfc\x9c\x01\x95\x00\x0c\x00\x00\x00\x00\x46\x3b\x96\x18\x16\x91\xfc\x9c\x02\x9a\x00\x08\x00\x00\x00\x00\x46\x3b\x96\x18\x16\x91\xfc\x9c\x02\xdb\x00\x23\x00\x00\x00\x00\x46\x3b\x96\x18\x16\x91\xfc\x9c\x03\x1c\x00\x2d\x00\x00\x00\x00\x82\x3c\x9b\x50\xfd\x11\x41\x96\x0c\xa2\x00\x2d\x00\x00\x00\x00\x82\x3c\x9b\x50\xfd\x11\x41\x96\x0c\xaa\x00\x05\x00\x00\x00\x00\x82\x3c\x9b\x50\xfd\x11\x41\x96\x0d\x24\x00\x28\x00\x00\x00\x00\x82\x3c\x9b\x50\xfd\x11\x41\x96\x0d\x2c\x00\x0a\x00\x00\x00\x00\x83\x0e\xb9\xb2\x07\x58\xd1\xde\x0c\xe3\x00\x32\x00\x00\x00\x00\x83\x0e\xb9\xb2\x07\x58\xd1\xde\x0f\xad\x00\x32\x00\x00\x00\x00' > "$d/Documents/Chess/openings.bin"
# The same classics as a ChessBase database (docs/previews/chess.md#chessbase-databases), written by
# `BRAGD_CBH_PGN=classics.pgn BRAGD_CBH_OUT=Classics.cbh cargo test --lib write_demo_base -- --ignored` in bragd-gamefiles' source (its `chess::cbh` tests).
printf '%s' 'AAAAAC4AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEAAAAKAAAAAAAAAAAAAQAAAAAAAAAAAA6FYgIAAAAAAAAAeQAAAAAAAAAAABEBAAAAjAAAAAAAAAIAAAMAAAEAAAAAAAAOdtUCAAAAAAAAAHUAAAAAAAAAAAAXAQAAARgAAAAAAAACAAAEAAACAAAAAAAADngAAgAAAAAAAAB+gAAAAAAAAAAAGA==' | base64 -d > "$d/Documents/Chess/Classics.cbh"
printf '%s' 'AAAAAAAAAAAAAAAAAIIpR/wqdxkrt9MstRkttVouvUovfMUwvIExvdIyf8YzZ9M0sIY1RWw2g603a+040W0523s66WQ76os86zQ97NI+x/o/c71AyZhByuJCy7lDywhEkWVFzk/5Rs8sR/Y5SPddSdJbLUrTQUv6PUyZTU2ao07XyE/LPVDMy1HN/DUAAACMKUf8KncZK7fuLLjDLWHNLlhLL7utMN9aMeDGMq6EM7/bNIrQNb3fNozzN2E1ONoUObXyOtNvO8pePLgePcwCPu02P2nDQOIuQZf6QuQtQ8/kROZARdEJRsI0R3v9SOHlSdKZSlqqS9SXTNsOTZqSTs+bT200UHDVUfNqUtvVU8+JVNCmVaJwOQAAAJIpR/wqdxkrt9MsxbEtYc0ux8svP6AwQN0xZVgyUq4zu2A0vMs1xLM2vos3R9g4tGc5hn463Jo7WQo8ibs9vqg+7Wg/7stA75hBwiJC8bBDy5ZE87BFY3JGwjFHzwhInrtJxdpKxsVLx/ZM7i9N1c5O2n5PnEVQnShR2jFS21NTz95UoWlV3m5W0tlXpGQ7' | base64 -d > "$d/Documents/Chess/Classics.cbg"
printf '%s' 'AAAAAAAAAAAAAAAAOgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE1vcnBoeQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFBhdWwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEdWtlIEthcmwgLyBDb3VudCBJc291YXJkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQW5kZXJzc2VuAAAAAAAAAAAAAAAAAAAAAAAAAAAAQWRvbGYAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEtpZXNlcml0emt5AAAAAAAAAAAAAAAAAAAAAAAAAExpb25lbAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEdWZyZXNuZQAAAAAAAAAAAAAAAAAAAAAAAAAAAABKZWFuAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' | base64 -d > "$d/Documents/Chess/Classics.cbp"
printf '%s' 'AAAAAAAAAAAAAAAAWgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFBhcmlzAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABQYXJpcyBGUkEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAExvbmRvbgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABMb25kb24gRU5HAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEJlcmxpbgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABCZXJsaW4gR0VSAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==' | base64 -d > "$d/Documents/Chess/Classics.cbt"
# The Opera Game with ChessBase annotations (docs/previews/chess.md#chessbase-databases), written by
# `BRAGD_CBH_OUT=Opera.cbh cargo test --lib write_annotated_demo -- --ignored` in bragd-gamefiles' source.
printf '%s' 'AAAAAC4AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEAAAAKAAAAGgAAAAAAAQAAAAAAAAAAAA6FYgIAAAAAAAAAeQAAAAAAAAAAABE=' | base64 -d > "$d/Documents/Chess/Opera.cbh"
printf '%s' 'AAAAAAAAAAAAAAAAAGgpR/wqdxkrt9MstRkttVouvUovfMUwvIExvdIyf8YzZ9M0sIY1RWw2g603a+040W0523s66WQ76os86zQ97NI+x/o/c71AyZhByuJCy7lDywhEkWVFzk9GzyxH9jlI911J0lst' | base64 -d > "$d/Documents/Chess/Opera.cbg"
printf '%s' 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAA4OAAASAAABgf///wIATgAqUGFyaXMsIGF0IHRoZSBvcGVyYTogTW9ycGh5IHBsYXlzIHRoZSBEdWtlIGFuZCB0aGUgQ291bnQgaW4gdGhlaXIgYm94LgAABQIAPgAqQSB3ZWFrIG1vdmUgYWxyZWFkeTogdGhlIGJpc2hvcCBpcyBnaXZlbiBmb3IgYSBrbmlnaHQuAAAFAwAJBgAAAAAFBQAJBDQrAAAMAgA9ACpNb3JwaHkgZGV2ZWxvcHMgd2l0aCB0ZW1wbzsgdGhlIHF1ZWVuIGV5ZXMgZjcgYW5kIGI3LgAADAQACgQvBA8AAAwFAAkCCy8AAAwhAAyWAAAAFgAAABEDAAkCAAAAABIDAAkBAAAAABIFAAkCEw0AAB4DAAkDAAAAAB4CAC4AKlRoZSBxdWVlbiBpcyBnaXZlbiB0byBvcGVuIHRoZSBkLWZpbGUuAAAeBQAJAgsQAAAeBQAJBBkgAAAgBAAIBCgAACACAA0AKk1hdGUu' | base64 -d > "$d/Documents/Chess/Opera.cba"
printf '%s' 'AAAAAAAAAAAAAAAAOgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE1vcnBoeQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFBhdWwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABEdWtlIEthcmwgLyBDb3VudCBJc291YXJkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' | base64 -d > "$d/Documents/Chess/Opera.cbp"
printf '%s' 'AAAAAAAAAAAAAAAAWgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFBhcmlzAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABQYXJpcyBPcGVyYQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==' | base64 -d > "$d/Documents/Chess/Opera.cbt"
# The chess folder packed, for What Enter and F3 do (docs/commands/opening-files.md): a database
# inside a zip opens with Enter as on the disk.
(cd "$d/Documents" && python3 -m zipfile -c "$d/Backups/old-laptop-2019/chess-club.zip" Chess)
# Go: the ear-reddening game of 1846 (public domain; its moves as sgf-render's tests have them,
# MIT), a 9×9 study in variations and a life-and-death problem from the same tests, for Go
# games (docs/previews/go.md).
# Draughts: two games made up for the demo (moves played out by Coxswain's own rules), one
# international with a variation and a comment, one of English draughts, for Draughts games
# (docs/previews/draughts.md).
mkdir -p "$d/Documents/Draughts"
cat > "$d/Documents/Draughts/club.pdn" <<'EOF'
[Event "Rocket Club Championship"]
[Site "Hangar 3"]
[Date "2026.03.14"]
[Round "4"]
[White "Ada Vance"]
[Black "Milo Brandt"]
[Result "2-0"]
[GameType "20"]

1. 35-30 20-25 2. 30-24 19x30 3. 31-27 30-35 4. 27-22 17x28 5. 33x22 18x27
6. 32x21 16x27 7. 34-29 15-20 8. 40-34 27-31 9. 37x26 11-17 10. 26-21 17x26
11. 41-37 7-11 12. 36-31 12-17 13. 38-32 17-21 14. 39-33 11-16 (14... 13-18
15. 32-28) 15. 32-27 21x32x41 {Black takes two on the way down.} 16. 46x37 2-7
17. 29-23 14-19 18. 23x14 10x19 19. 31-27 13-18 20. 37-32 8-13 21. 43-39 16-21
22. 27x16 7-12 23. 32-28 35-40 24. 44x35 18-23 25. 49-44 23x32 26. 44-40 32-37
27. 42x31 26x37 28. 16-11 6x17 29. 48-43 1-6 30. 34-30 25x34 31. 40x29 37-41
32. 47x36 17-21 33. 50-44 12-17 34. 29-23 19x28 35. 33x22x11 6x17 2-0

[Event "Rocket Club, checkers night"]
[Date "2026.03.21"]
[White "Ida Kern"]
[Black "Otto Lind"]
[Result "1-0"]
[GameType "21"]

1. 10-14 21-17 2. 14x21 22-17 3. 9-14 17x10 4. 7x14 23-18 5. 14x23 27x18
6. 6-9 24-19 7. 9-14 18x9 8. 5x14 26-22 9. 3-7 31-27 10. 1-6 27-24 11. 11-15
19x10x3 {A king.} 12. 12-16 3x12x19 13. 14-17 22x13 14. 6-9 13x6 15. 2x9 19-16
16. 4-8 32-27 17. 8-12 30-26 18. 12x19 24x15 19. 21x30 28-24 20. 30x23x32 29-25
21. 9-13 24-20 22. 32-27 25-22 23. 27-23 15-10 24. 23-26 20-16 25. 26x17 16-11 1-0
EOF
# Xiangqi: two games made up for the demo, one in Chinese notation with a variation and a
# comment, one in ICCS, for Xiangqi games (docs/previews/xiangqi.md).
mkdir -p "$d/Documents/Xiangqi"
cat > "$d/Documents/Xiangqi/evening.pgn" <<'EOF'
[Game "Chinese Chess"]
[Event "Rocket Club, xiangqi evening"]
[Site "Hangar 3"]
[Date "2026.04.02"]
[Red "Mei Lin"]
[Black "Tomas Berg"]
[Result "1-0"]
[Format "Chinese"]

1. 炮二平五 马８进７ 2. 马二进三 车９平８ 3. 车一平二 马２进３ 4. 兵七进一 卒７进１
5. 车二进六 炮８平９ 6. 车二平三 炮９退１ {Black gives way, ready to swing the cannon across.}
7. 马八进七 士４进５ (7... 象３进５ 8. 马七进六) 8. 马七进六 炮９平７ 9. 车三平四 马７进８
10. 炮八平七 车１平２ 11. 车九平八 炮２进４ 12. 炮五进四 马３进５ 13. 车四平五 1-0

[Game "Chinese Chess"]
[Event "Rocket Club, xiangqi evening"]
[Date "2026.04.02"]
[Red "Tomas Berg"]
[Black "Mei Lin"]
[Result "*"]
[Format "ICCS"]

1. c3c4 h9g7 2. b0c2 g6g5 3. h2e2 b9c7 4. h0g2 h7h3 5. i0h0 i9h9 6. g3g4 g5g4
7. e2e6 {The cannon takes over its own pawn.} g7e6 *
EOF
# Shogi: a game in KIF (UTF-8) with a comment and a variation, and one in CSA, both made up
# for the demo, for Shogi games (docs/previews/shogi.md).
mkdir -p "$d/Documents/Shogi"
cat > "$d/Documents/Shogi/afternoon.kifu" <<'EOF'
# ---- made up for the Coxswain demo ----
開始日時：2026/05/09 13:00
棋戦：Rocket Club shogi afternoon
場所：Hangar 3
手合割：平手
先手：Ada Vance
後手：Kenji Mori
手数----指手---------消費時間--
   1 ７六歩(77)
   2 ３四歩(33)
   3 ２六歩(27)
   4 ８四歩(83)
   5 ２五歩(26)
   6 ８五歩(84)
   7 ７八金(69)
   8 ３二金(41)
   9 ２四歩(25)
  10 同　歩(23)
  11 同　飛(28)
  12 ２三歩打+
*Gote drops the pawn back to stop the rook.
  13 ２六飛(24)
  14 ８六歩(85)
  15 同　歩(87)
  16 同　飛(82)
  17 ８七歩打
  18 ８二飛(86)
  19 中断
まで18手で中断

変化：12手
  12 ８六歩(85)
  13 同　歩(87)
  14 同　飛(82)
EOF
cat > "$d/Documents/Shogi/afternoon.csa" <<'EOF'
'made up for the Coxswain demo
V2.2
N+Kenji Mori
N-Ada Vance
$EVENT:Rocket Club shogi afternoon
$START_TIME:2026/05/09 15:00:00
PI
+
+7776FU
-3334FU
+2726FU
-4132KI
+2625FU
-8384FU
+2524FU
-2324FU
+2824HI
-0023FU
+2426HI
%TORYO
EOF
# Bridge: two deals made up for the demo, one played out trick by trick, for Bridge deals
# (docs/previews/bridge.md).
mkdir -p "$d/Documents/Bridge"
cat > "$d/Documents/Bridge/pairs.pbn" <<'EOF'
% PBN 2.1
% Made up for the Coxswain demo
[Event "Rocket Club pairs"]
[Site "Hangar 3"]
[Date "2026.05.20"]
[Board "1"]
[West "Ada Vance"]
[North "Ben Okafor"]
[East "Cy Lund"]
[South "Di Moreau"]
[Dealer "S"]
[Vulnerable "None"]
[Deal "N:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765"]
[Scoring "MP"]
[Declarer "S"]
[Contract "1NT"]
[Result "6"]
[Auction "S"]
1NT Pass Pass Pass
[Play "W"]
C8 C2 CQ C9
HQ H8 HJ H2
DT D5 D2 DJ
D8 D6 D3 DA
S2 SQ S9 S8
S3 SA ST S6
S4 SK SJ S7
HK HT H5 H3
C7 C3 CK CT
HA H9 H7 H4
C6 C4 CA CJ
C5 S5 H6 DQ
D9 D7 D4 DK
*

[Event "#"]
[Site "#"]
[Date "#"]
[Board "2"]
[West "Ben Okafor"]
[North "Cy Lund"]
[East "Di Moreau"]
[South "Ada Vance"]
[Dealer "E"]
[Vulnerable "NS"]
[Deal "E:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765"]
[Declarer "S"]
[Contract "2D"]
[Result "8"]
[Auction "E"]
Pass 1D Pass 1H
Pass 2D AP
EOF
mkdir -p "$d/Documents/Go"
cat > "$d/Documents/Go/classics.sgf" <<'EOF'
(;GM[1]FF[4]CA[UTF-8]SZ[19]GN[The ear-reddening game]PB[Honinbo Shusaku]BR[4d]PW[Gennan Inseki]WR[8d]DT[1846]KM[0]RE[B+2]
;B[qd];W[dc];B[pq];W[oc];B[cp];W[cf];B[ep];W[qo];B[pe];W[np]
;B[po];W[pp];B[op];W[qp];B[oq];W[oo];B[pn];W[qq];B[nq];W[on]
;B[pm];W[om];B[pl];W[mp];B[mq];W[ol];B[pk];W[lq];B[lr];W[kr]
;B[lp];W[kq];B[qr];W[rr];B[rs];W[mr];B[nr];W[pr];B[ps];W[qs]
;B[no];W[mo];B[qr];W[rm];B[rl];W[qs];B[lo];W[mn];B[qr];W[qm]
;B[or];W[ql];B[qj];W[rj];B[ri];W[rk];B[ln];W[mm];B[qi];W[rq]
;B[jn];W[ls];B[ns];W[gq];B[go];W[ck];B[kc];W[ic];B[pc];W[nj]
;B[ke];W[og];B[oh];W[pb];B[qb];W[ng];B[mi];W[mj];B[nd];W[ph]
;B[qg];W[pg];B[hq];W[hr];B[ir];W[iq];B[hp];W[jr];B[fc];W[lc]
;B[ld];W[mc];B[lb];W[mb];B[md];W[qf];B[pf];W[qh];B[rg];W[rh]
;B[sh];W[rf];B[sg];W[pj];B[pi];W[oi];B[oj];W[ni];B[qk];W[ok]
;B[qe];W[kb];B[jb];W[ka];B[jc];W[ob];B[ja];W[la];B[db];W[cc]
;B[fe];W[cn];B[gr];W[is];B[fq];W[io];B[ji]C[The ear-reddening move. A physician watching the game saw Gennan's ears turn red, and knew he was shaken.];W[eb];B[fb];W[eg]
;B[dj];W[dk];B[ej];W[cj];B[dh];W[ij];B[hm];W[gj];B[eh];W[fl]
;B[fg];W[er];B[dm];W[fn];B[dn];W[gn];B[jj];W[jk];B[kk];W[ii]
;B[ik];W[jl];B[kl];W[il];B[jh];W[co];B[do];W[ih];B[hn];W[hl]
;B[bl];W[dg];B[gh];W[ch];B[ig];W[ec];B[cr];W[fd];B[gd];W[ed]
;B[gc];W[bk];B[cm];W[gs];B[gp];W[li];B[kg];W[in];B[lj];W[lg]
;B[gm];W[jf];B[jg];W[im];B[fm];W[kf];B[lf];W[mf];B[le];W[gf]
;B[hf];W[ff];B[gg];W[lk];B[kj];W[km];B[lm];W[ll];B[jm];W[ge]
;B[he];W[ef];B[ea];W[cb];B[fr];W[fs];B[dr];W[qa];B[ra];W[pa]
;B[rb];W[da];B[gi];W[fj];B[fi];W[fa];B[ga];W[gl];B[ek];W[em]
;B[ho];W[el];B[en];W[jo];B[kn];W[ci];B[lh];W[mh];B[mg];W[di]
;B[ei];W[lg];B[qn];W[rn];B[re];W[sl];B[mg];W[bm];B[am];W[lg]
;B[eq];W[es];B[mg];W[ha];B[gb];W[lg];B[ds];W[hs];B[mg];W[sj]
;B[si];W[lg];B[sr];W[sq];B[mg];W[hd];B[hb];W[lg];B[ro];W[so]
;B[mg];W[ss];B[qs];W[lg];B[sn];W[rp];B[mg];W[cl];B[bn];W[lg]
;B[ml];W[mk];B[mg];W[pj];B[sf];W[lg];B[nn];W[nl];B[mg];W[ib]
;B[ia];W[lg];B[nc];W[nb];B[mg];W[jd];B[kd];W[lg];B[ma];W[na]
;B[mg];W[qc];B[rc];W[lg];B[js];W[ks];B[mg];W[hc];B[id];W[lg]
;B[fk];W[hj];B[mg];W[hh];B[hg];W[lg];B[gk];W[hk];B[mg];W[ak]
;B[lg];W[al];B[bm];W[nf];B[od];W[ki];B[ms];W[kp];B[ip];W[jp]
;B[lr];W[oj];B[mr];W[ea];B[sr])

(;GM[1]FF[4]
CA[UTF-8]
SZ[9]
KM[6.5]
GN[A study in variations]
;B[ee];W[ec]
(;B[eg];W[eh];B[dh]
(;W[cd];B[gd];W[fh])
(;W[gd];B[fh]))
(;B[fc];W[fb]
(;B[fd]
(;W[gb]
(;B[eg])
(;B[dg])
(;B[ce]))
(;W[eg]
(;B[gb])
(;B[fg];W[fh])))
(;B[gc])
(;B[eg]))
)

(;GM[1]FF[4]SZ[19]HA[0]KM[0]GN[Life and death, elementary]AB[ab][bb][db][eb][cc][cd]AW[fa][cb][fb][dc][ec][fc][ad][dd][be][ce]C[Elementary](;B[ca];W[ea];B[bd];W[ac];B[da]C[Correct.])(;B[da]WV[];W[bc];B[ca]C[Wrong.])(;B[bc]WV[];W[ea];B[ca];W[da]C[Wrong.]))
EOF
# Backgammon: a match made up for the demo, in GNU Backgammon's .mat format: one game played
# to a dropped redouble, the next begun, for Backgammon matches (docs/previews/backgammon.md).
mkdir -p "$d/Documents/Backgammon"
cat > "$d/Documents/Backgammon/winter-cup.mat" <<'EOF'
; [Site "Hangar 3"]
; [Event "Rocket Club winter cup"]

 7 point match


 Game 1
 Ada Vance : 0                  Bo Lindqvist : 0
  1) 31: 8/5 6/5                   42: 8/4 6/4
  2) 64: 24/18 13/9                62: 24/18 13/11
  3) 31: 8/7* 8/5                  43: bar/21 11/8
  4)  Doubles => 2                  Takes
  5) 64: 13/7 9/5                  55: 13/8(2) 8/3(2)
  6) 21: 6/4* 5/4                  61: bar/24 13/7*
  7) 32: bar/23 13/10               Doubles => 4
  8)  Takes                        31: 8/5 6/5
  9)  Doubles => 8                  Drops
      Wins 4 points

 Game 2
 Ada Vance : 4                  Bo Lindqvist : 0
  1)                               21: 13/11 6/5
  2) 65: 24/13                     43: 24/20 13/10
EOF
# Geodata, for the maps and facts (docs/previews/geodata.md): a made-up launch range by the sea
# as GeoJSON (its area, the road and the pads) and a walk round it as GPX, with times.
mkdir -p "$d/Documents/Maps"
cat > "$d/Documents/Maps/launch-range.geojson" <<'EOF'
{"type":"FeatureCollection","name":"launch-range","features":[
{"type":"Feature","properties":{"name":"Range","kind":"area"},"geometry":{"type":"Polygon","coordinates":[[[16.000,69.280],[16.030,69.276],[16.052,69.285],[16.058,69.300],[16.040,69.312],[16.012,69.310],[15.995,69.297],[16.000,69.280]],[[16.020,69.292],[16.030,69.292],[16.030,69.298],[16.020,69.298],[16.020,69.292]]]}},
{"type":"Feature","properties":{"name":"Shore","kind":"water"},"geometry":{"type":"Polygon","coordinates":[[[16.058,69.270],[16.090,69.270],[16.090,69.320],[16.050,69.320],[16.062,69.300],[16.058,69.270]]]}},
{"type":"Feature","properties":{"name":"Range road","kind":"road"},"geometry":{"type":"LineString","coordinates":[[15.980,69.274],[15.998,69.283],[16.010,69.288],[16.024,69.290],[16.036,69.294],[16.046,69.302]]}},
{"type":"Feature","properties":{"name":"Pad A","kind":"pad"},"geometry":{"type":"Point","coordinates":[16.046,69.302]}},
{"type":"Feature","properties":{"name":"Pad B","kind":"pad"},"geometry":{"type":"Point","coordinates":[16.038,69.307]}},
{"type":"Feature","properties":{"name":"Control","kind":"building"},"geometry":{"type":"Point","coordinates":[16.010,69.288]}}]}
EOF
python3 - "$d/Documents/Maps/range-walk.gpx" <<'EOF'
import math, sys
pts = []
for i in range(48):
    a = i / 47 * 2 * math.pi
    pts.append((69.293 + 0.009 * math.sin(a) + 0.001 * math.sin(5 * a), 16.024 + 0.022 * math.cos(a)))
head = '<?xml version="1.0" encoding="UTF-8"?>\n<gpx version="1.1" creator="demo" xmlns="http://www.topografix.com/GPX/1/1">\n'
wpt = '<wpt lat="69.302" lon="16.046"><name>Pad A</name></wpt>\n'
trk = "".join(f'<trkpt lat="{la:.5f}" lon="{lo:.5f}"><time>2026-06-21T05:{i:02d}:00Z</time></trkpt>\n' for i, (la, lo) in enumerate(pts))
open(sys.argv[1], "w").write(head + wpt + '<trk><name>Round the range</name><trkseg>\n' + trk + "</trkseg></trk>\n</gpx>\n")
EOF
# An OpenSCAD model, for its picture and Export 3D model (docs/previews/openscad.md): the
# engine's bell on its mount, the bell's sizes in a file of their own.
mkdir -p "$d/Documents/Models"
printf '// The bell, in millimetres.\nthroat = 10;\nexit = 24;\nlength = 40;\nwall = 2;\n' > "$d/Documents/Models/sizes.scad"
cat > "$d/Documents/Models/engine-bell.scad" <<'EOF'
// The engine's bell on its mount, six bolt holes round it.
include <sizes.scad>
$fn = 96;

module bell() {
  difference() {
    cylinder(h = length, r1 = throat + wall, r2 = exit + wall);
    translate([0, 0, -1]) cylinder(h = length + 2, r1 = throat, r2 = exit);
  }
}

module mount() {
  difference() {
    cylinder(h = 8, r = throat + 8);
    translate([0, 0, -1]) cylinder(h = 10, r = throat);
    for (a = [0 : 60 : 300]) rotate(a) translate([throat + 5, 0, -1]) cylinder(h = 10, r = 1.6);
  }
}

mount();
translate([0, 0, 8]) bell();
EOF
# A KiCad schematic and board of the pad's igniter, for their preview and Export from KiCad
# (docs/previews/kicad.md): a battery and the bridge wire, and a small board with two tracks.
mkdir -p "$d/Documents/Electronics"
cat > "$d/Documents/Electronics/igniter.kicad_sch" <<'EOF'
(kicad_sch
	(version 20250114)
	(generator "coxswain-demo")
	(generator_version "9.0")
	(uuid "6f1d2c3a-0000-4000-8000-000000000001")
	(paper "A5")
	(title_block (title "Igniter") (rev "1"))
	(lib_symbols
		(symbol "igniter:R"
			(pin_numbers (hide yes))
			(pin_names (offset 0))
			(exclude_from_sim no) (in_bom yes) (on_board yes)
			(property "Reference" "R" (at 2.032 0 90) (effects (font (size 1.27 1.27))))
			(property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
			(property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(property "Description" "Resistor" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(symbol "R_0_1"
				(rectangle (start -1.016 -2.54) (end 1.016 2.54) (stroke (width 0.254) (type default)) (fill (type none)))
			)
			(symbol "R_1_1"
				(pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
				(pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))
			)
			(embedded_fonts no)
		)
		(symbol "igniter:Battery"
			(pin_numbers (hide yes))
			(pin_names (offset 0))
			(exclude_from_sim no) (in_bom yes) (on_board yes)
			(property "Reference" "BT" (at 2.54 1.27 0) (effects (font (size 1.27 1.27)) (justify left)))
			(property "Value" "Battery" (at 2.54 -1.27 0) (effects (font (size 1.27 1.27)) (justify left)))
			(property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(property "Description" "Battery" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
			(symbol "Battery_0_1"
				(polyline (pts (xy -2.032 0.762) (xy 2.032 0.762)) (stroke (width 0.508) (type default)) (fill (type none)))
				(polyline (pts (xy -1.016 -0.762) (xy 1.016 -0.762)) (stroke (width 0.508) (type default)) (fill (type none)))
			)
			(symbol "Battery_1_1"
				(pin passive line (at 0 3.81 270) (length 3.048) (name "+" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
				(pin passive line (at 0 -3.81 90) (length 3.048) (name "-" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))
			)
			(embedded_fonts no)
		)
	)
	(wire (pts (xy 50.8 40.64) (xy 50.8 35.56)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000101"))
	(wire (pts (xy 50.8 35.56) (xy 76.2 35.56)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000102"))
	(wire (pts (xy 76.2 35.56) (xy 76.2 40.64)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000103"))
	(wire (pts (xy 50.8 48.26) (xy 50.8 53.34)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000104"))
	(wire (pts (xy 50.8 53.34) (xy 76.2 53.34)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000105"))
	(wire (pts (xy 76.2 53.34) (xy 76.2 48.26)) (stroke (width 0) (type default)) (uuid "6f1d2c3a-0000-4000-8000-000000000106"))
	(text "Pad A igniter: 9 V through the bridge wire" (exclude_from_sim no) (at 48.26 30.48 0) (effects (font (size 1.27 1.27)) (justify left)) (uuid "6f1d2c3a-0000-4000-8000-000000000201"))
	(symbol (lib_id "igniter:Battery") (at 50.8 44.45 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
		(uuid "6f1d2c3a-0000-4000-8000-000000000301")
		(property "Reference" "BT1" (at 53.34 43.18 0) (effects (font (size 1.27 1.27)) (justify left)))
		(property "Value" "9V" (at 53.34 45.72 0) (effects (font (size 1.27 1.27)) (justify left)))
		(property "Footprint" "" (at 50.8 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(property "Datasheet" "" (at 50.8 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(property "Description" "" (at 50.8 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(pin "1" (uuid "6f1d2c3a-0000-4000-8000-000000000401"))
		(pin "2" (uuid "6f1d2c3a-0000-4000-8000-000000000402"))
		(instances (project "igniter" (path "/6f1d2c3a-0000-4000-8000-000000000001" (reference "BT1") (unit 1))))
	)
	(symbol (lib_id "igniter:R") (at 76.2 44.45 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
		(uuid "6f1d2c3a-0000-4000-8000-000000000302")
		(property "Reference" "R1" (at 78.74 43.18 0) (effects (font (size 1.27 1.27)) (justify left)))
		(property "Value" "2R2 bridge" (at 78.74 45.72 0) (effects (font (size 1.27 1.27)) (justify left)))
		(property "Footprint" "" (at 76.2 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(property "Datasheet" "" (at 76.2 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(property "Description" "" (at 76.2 44.45 0) (effects (font (size 1.27 1.27)) (hide yes)))
		(pin "1" (uuid "6f1d2c3a-0000-4000-8000-000000000403"))
		(pin "2" (uuid "6f1d2c3a-0000-4000-8000-000000000404"))
		(instances (project "igniter" (path "/6f1d2c3a-0000-4000-8000-000000000001" (reference "R1") (unit 1))))
	)
	(sheet_instances (path "/" (page "1")))
	(embedded_fonts no)
)
EOF
cat > "$d/Documents/Electronics/igniter.kicad_pcb" <<'EOF'
(kicad_pcb
	(version 20241229)
	(generator "coxswain-demo")
	(generator_version "9.0")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A5")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(13 "F.Paste" user)
		(15 "B.Paste" user)
		(5 "F.SilkS" user "F.Silkscreen")
		(7 "B.SilkS" user "B.Silkscreen")
		(1 "F.Mask" user)
		(3 "B.Mask" user)
		(25 "Edge.Cuts" user)
		(31 "F.CrtYd" user "F.Courtyard")
		(29 "B.CrtYd" user "B.Courtyard")
		(35 "F.Fab" user)
		(33 "B.Fab" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(net 1 "FIRE")
	(net 2 "GND")
	(gr_rect (start 100 80) (end 140 105) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "7a1d2c3a-0000-4000-8000-000000000001"))
	(gr_text "IGNITER r1" (at 120 84 0) (layer "F.SilkS") (uuid "7a1d2c3a-0000-4000-8000-000000000002") (effects (font (size 1.5 1.5) (thickness 0.25))))
	(segment (start 108 92) (end 132 92) (width 1) (layer "F.Cu") (net 1) (uuid "7a1d2c3a-0000-4000-8000-000000000011"))
	(segment (start 108 99) (end 132 99) (width 1) (layer "B.Cu") (net 2) (uuid "7a1d2c3a-0000-4000-8000-000000000012"))
	(via (at 108 92) (size 1.6) (drill 0.8) (layers "F.Cu" "B.Cu") (net 1) (uuid "7a1d2c3a-0000-4000-8000-000000000021"))
	(via (at 132 92) (size 1.6) (drill 0.8) (layers "F.Cu" "B.Cu") (net 1) (uuid "7a1d2c3a-0000-4000-8000-000000000022"))
	(via (at 108 99) (size 1.6) (drill 0.8) (layers "F.Cu" "B.Cu") (net 2) (uuid "7a1d2c3a-0000-4000-8000-000000000023"))
	(via (at 132 99) (size 1.6) (drill 0.8) (layers "F.Cu" "B.Cu") (net 2) (uuid "7a1d2c3a-0000-4000-8000-000000000024"))
	(embedded_fonts no)
)
EOF
# For Space (Alt+U): sizes of every kind, so the treemap has something to show. Sparse files:
# they take no room on the disk, and their length is what the folder sizes count. Space counts what
# the disk holds: scenes.py's mk_held gives them their length on the disk while its picture is taken.
mkdir -p "$d/Videos/Flight 7" "$d/Music/Night Drive" "$d/Music/Podcasts" "$d/Pictures/Raw" "$d/VMs" "$d/Documents/Scans" "$d/projects/rocket/target/debug/deps"
truncate -s 1800M "$d/Videos/Flight 7/launch.mp4"
truncate -s 640M "$d/Videos/Flight 7/onboard-camera.mov"
truncate -s 410M "$d/Videos/countdown.mkv"
truncate -s 120M "$d/Videos/pad-tour.webm"
for i in 1 2 3 4 5 6 7 8; do truncate -s "$((28 + i * 3))M" "$d/Music/Night Drive/0$i Track $i.flac"; done
for i in 1 2 3 4 5; do truncate -s "$((50 + i * 7))M" "$d/Music/Podcasts/episode-$i.mp3"; done
for i in $(seq -w 1 24); do truncate -s "$((22 + 10#$i % 7))M" "$d/Pictures/Raw/DSC_00$i.nef"; done
truncate -s 3100M "$d/VMs/freebsd-15.qcow2"
truncate -s 1300M "$d/Downloads/installer.iso"
truncate -s 760M "$d/Backups/old-laptop-2019/photos.zip"
truncate -s 290M "$d/Backups/site-2026.tar.zst"
for n in tax-2025 lease insurance passport; do truncate -s "$(( ${#n} * 2 ))M" "$d/Documents/Scans/$n.pdf"; done
for n in libserde libtokio libregex librocket; do truncate -s "$(( ${#n} * 9 ))M" "$d/projects/rocket/target/debug/deps/$n.rlib"; done
truncate -s 85M "$d/Documents/fuel-log.sqlite"
# Each starts with its own name, so none is taken for a duplicate of another (still sparse).
for f in "$d/Videos/Flight 7"/* "$d/Videos/countdown.mkv" "$d/Videos/pad-tour.webm" "$d/Music/Night Drive"/* "$d/Music/Podcasts"/* \
  "$d/Pictures/Raw"/* "$d/VMs/freebsd-15.qcow2" "$d/Downloads/installer.iso" "$d/Backups/old-laptop-2019/photos.zip" \
  "$d/Backups/site-2026.tar.zst" "$d/Documents/Scans"/* "$d/projects/rocket/target/debug/deps"/* "$d/Documents/fuel-log.sqlite"; do
  printf '%s' "${f#"$d"/}" | dd of="$f" conv=notrunc status=none
done

# An e-book calibre reads (FictionBook is XML, so it is written here), with a cover, for the
# e-book previews (docs/previews/ebooks.md).
mkdir -p "$d/Documents/Books"
magick -size 600x900 gradient:'#0b2545'-'#13315c' -font "$(fc-match -f '%{file}' sans:bold)" -fill '#eef4ed' -pointsize 64 -gravity north \
  -annotate +0+260 'The Rocket' -annotate +0+340 'Garden' -fill '#f4a259' -pointsize 34 -annotate +0+700 'Ada Lovelace' "$d/Documents/Books/cover.png"
python3 - "$d/Documents/Books" <<'PY'
import base64, sys
d = sys.argv[1]
cover = base64.b64encode(open(f"{d}/cover.png", "rb").read()).decode()
chapters = [
    ("Launch window", "The rocket garden lay quiet before the launch window opened. Fuel budgets were checked twice, and the tower crew walked the gantry one last time while the sun came up behind the pad. Nobody spoke much; the countdown clock did the talking, one red second after another, and the engineers watched their screens for the small numbers that mattered."),
    ("Orbit", "In orbit the crew counted stars and wrote letters home about the blue planet below, its oceans bright in the morning light. The capsule turned slowly, and every ninety minutes the sun rose again over a horizon thin as paper."),
    ("Return", "The capsule came home over the sea, its parachutes opening like flowers above the waves. The recovery ship was already there, and the first thing the crew asked for was a cup of real coffee."),
]
body = "".join(f"<section><title><p>Chapter {i + 1}: {t}</p></title><p>{p}</p></section>" for i, (t, p) in enumerate(chapters))
open(f"{d}/the-rocket-garden.fb2", "w").write(f"""<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><genre>sf</genre><author><first-name>Ada</first-name><last-name>Lovelace</last-name></author><book-title>The Rocket Garden</book-title><coverpage><image l:href="#cover.png"/></coverpage><lang>en</lang></title-info></description>
<body>{body}</body>
<binary id="cover.png" content-type="image/png">{cover}</binary>
</FictionBook>
""")
PY
rm "$d/Documents/Books/cover.png"

# For the previews with a button under them (convert-media, searchable-pdf, the d2 diagram):
# a six-second AVI and a WMA (real ffmpeg output, a Mandelbrot zoom and a tone), a scanned page
# (an image-only PDF, no text layer: Make PDF searchable) and a D2 diagram.
if command -v ffmpeg >/dev/null; then
  ffmpeg -v error -y -f lavfi -i "mandelbrot=size=1280x720:rate=25" -f lavfi -i "sine=frequency=440:sample_rate=44100" -t 6 \
    -c:v mpeg4 -q:v 2 -c:a mp2 -ac 1 "$d/Videos/launch.avi" || true
  ffmpeg -v error -y -f lavfi -i "sine=frequency=330:sample_rate=44100" -t 8 -c:a wmav2 "$d/Videos/countdown.wma" || true
fi
magick -size 1240x1754 xc:'#f4f1e8' -attenuate 0.6 +noise Gaussian -font "$(fc-match -f '%{file}' serif)" -fill '#222' -pointsize 30 \
  -annotate +120+260 'The rocket left the pad at 09:14 in a light westerly wind.' \
  -annotate +120+310 'The engine burned for ten seconds, as planned, and the fuel' \
  -annotate +120+360 'valve held. Apogee was 312 m; the parachute opened at 290 m.' \
  -annotate +120+460 'The wind check passed at 4 m/s. Next flight: a longer burn' \
  -annotate +120+510 'with the new throttle.' -background '#f4f1e8' -rotate 0.6 -quality 92 "$d/Documents/scan.pdf"
printf 'Tank -> Valve: fuel\nValve -> Engine: burn\n' > "$d/Documents/launch.d2"

# Two cloud accounts the sidebar and the Left/Right panel lists find (docs/organise/clouds.md):
# Dropbox's info.json and the Nextcloud client's settings, each naming a sync folder.
mkdir -p "$d/.dropbox" "$d/Dropbox/Camera Uploads" "$d/.config/Nextcloud" "$d/Nextcloud/Receipts" "$d/Nextcloud/Shared"
printf '{"personal": {"path": "/home/demo/Dropbox"}}\n' > "$d/.dropbox/info.json"
printf '[Accounts]\n0\\url=https://cloud.example.com\n0\\dav_user=demo@cloud.example.com\n0\\Folders\\1\\localPath=/home/demo/Nextcloud/\n0\\Folders\\1\\targetPath=/\n' > "$d/.config/Nextcloud/nextcloud.cfg"
printf '# Holiday plan\n\n- Ferry on the 3rd\n- Two nights in Skagen\n' > "$d/Nextcloud/Holiday plan.md"

# Two files in the bin (the freedesktop.org trash), for the sidebar's Bin row (docs/files/bin.md).
mkdir -p "$d/.local/share/Trash/files" "$d/.local/share/Trash/info"
printf 'Old notes\n' > "$d/.local/share/Trash/files/old-notes.txt"
cp "$d/Pictures/glow.jpg" "$d/.local/share/Trash/files/draft-poster.jpg"
for f in old-notes.txt:Documents draft-poster.jpg:Pictures; do
  printf '[Trash Info]\nPath=/home/demo/%s/%s\nDeletionDate=%s\n' "${f#*:}" "${f%%:*}" "$(date -d '2 days ago' +%Y-%m-%dT%H:%M:%S)" > "$d/.local/share/Trash/info/${f%%:*}.trashinfo"
done

# Three more version controls for their panel lines (docs/panels/cvs.md, mercurial.md,
# jujutsu.md), each only when its program is installed. The authors are Ada and Bob, never the
# user who builds this.
ago() { date -u -d "@$(( $(date +%s) - $1 * 3600 ))" "+${2:-%s}"; }
# kite: a CVS working copy of a repository in ~/repos/cvsroot, src changed and notes.txt unknown.
if command -v cvs >/dev/null; then
  root="$d/repos/cvsroot" imp="$(mktemp -d)" && mkdir -p "$d/repos"
  cvs -f -Q -d "$root" init
  printf 'A diamond kite.\n' > "$imp/README.txt"; printf 'spar 80 cm\n' > "$imp/frame.txt"; printf 'line 30 m\n' > "$imp/line.txt"
  (cd "$imp" && cvs -f -Q -d "$root" import -m "Start the kite" kite demo start)
  rm -rf "$imp"
  (cd "$d/projects" && cvs -f -Q -d "$root" checkout kite)
  cd "$d/projects/kite" && sleep 1
  printf 'spar 90 cm\n' > frame.txt; printf 'line 30 m, red sail\n' > line.txt
  cvs -f -Q commit -m "Longer spar, red sail" >/dev/null
  sleep 1
  mkdir src && printf 'ash, 6 mm\n' > src/spar.txt && printf 'spar 95 cm\n' > frame.txt
  cvs -f -Q add src && cvs -f -Q add src/spar.txt && cvs -f -Q commit -m "Spar a little longer" >/dev/null
  sleep 1 && printf 'ash, 8 mm\n' > src/spar.txt
  printf 'Try a longer tail.\n' > notes.txt
  # As the sandbox sees it, and by Ada.
  find . -path '*/CVS/Root' -exec sh -c 'echo /home/demo/repos/cvsroot > "$1"' _ {} \;
  find "$root/kite" -name '*,v' -exec sed -i 's/author [^;]*;/author ada;/' {} +
  rm -f "$root/CVSROOT/history"
  cd "$d"
fi
# glider: Mercurial, bookmark main, src changed and NOTES.txt unknown.
if command -v hg >/dev/null; then
  h() { HGRCPATH='' HGPLAIN=1 hg --config ui.username="$1 <${1,,}@example.com>" "${@:2}"; }
  mkdir -p "$d/projects/glider/src" "$d/projects/glider/docs" && cd "$d/projects/glider"
  h Bob init -q && printf '# glider\n' > README.md && h Bob commit -q -A -m "Start the glider" -d "$(ago 400) 0"
  printf 'span 12 m\n' > docs/wing.md && printf 'int span = 12;\n' > src/wing.c
  h Ada commit -q -A -m "Add the wing" -d "$(ago 200) 0" && h Ada bookmark -q main
  printf 'int span = 13;\n' > src/wing.c && printf 'Check the trim.\n' > NOTES.txt
  cd "$d"
fi
# lander: Jujutsu without .git, bookmark main below the working-copy change, which adds a file
# and changes one.
if command -v jj >/dev/null; then
  jc="$(mktemp)" && printf '[user]\nname = "Ada"\nemail = "ada@example.com"\n' > "$jc"
  j() { JJ_CONFIG="$jc" JJ_OP_HOSTNAME=demo JJ_OP_USERNAME=demo JJ_TIMESTAMP="$(ago "$1" '%Y-%m-%dT%H:%M:%S+00:00')" jj "${@:2}"; }
  mkdir -p "$d/projects/lander/src" "$d/projects/lander/docs" && cd "$d/projects/lander"
  j 300 git init --no-colocate --quiet
  printf '# lander\n' > README.md && printf 'fn main() {}\n' > src/main.rs
  j 300 describe --quiet -m "Start the lander" && j 300 new --quiet
  printf 'pub fn thrust() -> f64 { 1.0 }\n' > src/engine.rs && printf 'Descend at 2 m/s.\n' > docs/descent.md
  j 100 describe --quiet -m "Add the engine and the descent notes" && j 100 bookmark set --quiet main -r @ && j 100 new --quiet
  printf 'pub fn thrust() -> f64 { 0.8 }\n' > src/engine.rs && printf 'Softer at the end.\n' > docs/thrust.md
  j 1 describe --quiet -m "Softer thrust"
  rm -f "$jc" && cd "$d"
fi

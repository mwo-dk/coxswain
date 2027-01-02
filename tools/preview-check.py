# /// script
# requires-python = ">=3.10"
# dependencies = ["websockets", "pyarrow", "openpyxl"]
# ///
"""Opens the desktop app's preview of one file of each kind and says how long each took, or
that it showed nothing. It runs the real app (a release build) on a display of its own (GTK's
Broadway, nothing appears on screen), in a home folder of its own, and reads the page through
WebKit's inspector. Linux only.

    cd gui && npm run build && cd .. && cargo build --release -p coxswain-gui
    uv run tools/preview-check.py            # every kind
    uv run tools/preview-check.py tex md     # some
    PREVIEW_CHECK_SLOT=7 uv run tools/preview-check.py   # beside another checkout's run
    uv run tools/preview-check.py --app target/debug/coxswain-gui --at-least 75   # as preview-check.yml

With --terminal, the terminal app's F3 on each kind instead (`TERMINAL`), in a tmux server of its
own (nothing appears on screen), read from the screen tmux keeps; a preview in blocks is checked
like any other, by the text it must show:

    cargo build --release -p coxswain
    uv run tools/preview-check.py --terminal          # every kind
    uv run tools/preview-check.py --terminal md xlsx  # some

A kind that shows nothing fails the run (exit code 1), and so does any error in the page's console.
In the desktop app a kind whose tool is not installed is skipped, by name; with --at-least N the run
fails when fewer than N kinds were checked, so that skipping can never grow unseen. How long each took is printed; the time a
kind is given is only a guard against a hang, at least `HANG` seconds, since a machine busy with
other work (a build, another run) can take many times as long and still be right.
"""

import argparse, asyncio, base64, json, os, random, re, shutil, sqlite3, subprocess, sys, tempfile, time, urllib.request, zipfile, zlib, struct
from pathlib import Path

import websockets

REPO = Path(__file__).resolve().parent.parent
# The least time any kind is given before it counts as hung (see the top).
HANG = 60
APP = REPO / "target/release/coxswain-gui"
TUI = REPO / "target/release/coxswain"
# PREVIEW_CHECK_SLOT=n moves the display and ports by n, so runs from several checkouts do not meet.
SLOT = os.environ.get("PREVIEW_CHECK_SLOT") or "0"
if not SLOT.isdigit() or int(SLOT) > 1000:
    sys.exit(f"PREVIEW_CHECK_SLOT={SLOT}: a whole number from 0 to 1000")
SLOT = int(SLOT)
PORT, DISPLAY, INSPECTOR = 8095 + SLOT, f":{15 + SLOT}", 9395 + SLOT
# What the console says when all is well: WebKit's own PDF viewer about itself, and a page asking
# for the picture beside it before the documents' viewer has handed it over (`html` waits for it).
HARMLESS = re.compile(r"^(webviewerloaded:|Permission policy 'Fullscreen' check failed .*) webkit-pdfjs-viewer://pdfjs/\S*$|status of 404 \(Not Found\) sealed://localhost/[0-9a-f]+/web/h\.png$")
# Kinds that cannot be looked at here, and why (`files`).
SKIPPED = {}
# Broadway has no screen resolution, which WebKitGTK turns into a negative page size (nothing
# that needs one, such as a draw.io diagram, is drawn). As in docs/screenshots/cap.py, the app
# alone is told 96 dpi.
DPI = r"""
#include <stdlib.h>
double gdk_screen_get_resolution(void *screen) { (void)screen; return 96.0; }
__attribute__((constructor)) static void only_here(void) { unsetenv("LD_PRELOAD"); }
"""


def png_bytes(w, h, rgb):
    raw = b"".join(b"\0" + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def png(path):
    raw = b"".join(b"\0" + b"\xff\x00\x00" * 8 for _ in range(8))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 8, 8, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def pdf(path, words=True):
    objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"]
    # Without words: a page with a box drawn on it, as a scan has no text either.
    text = b"BT /F1 18 Tf 20 50 Td (Rocket) Tj ET" if words else b"10 10 100 50 re S"
    objs.append(f"<< /Length {len(text)} >>\nstream\n{text.decode()}\nendstream")
    objs.append("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    out, offsets = b"%PDF-1.4\n", []
    for i, o in enumerate(objs, 1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n{o}\nendobj\n".encode()
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode() + b"".join(f"{o:010} 00000 n \n".encode() for o in offsets)
    out += f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    path.write_bytes(out)


def docx(path, body='<w:p><w:r><w:t>Rocket report</w:t></w:r></w:p>'):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/document.xml", '<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>' + body + '</w:body></w:document>')


def files(d):
    """One file of each kind, and what in the preview shows it was drawn."""
    import pyarrow as pa, pyarrow.parquet as pq, openpyxl
    (d / "a.md").write_text("# Rocket\n\nFuel and *orbits*.\n")
    pq.write_table(pa.table({"id": list(range(300_000)), "city": ["Aarhus", "Odense", "Aalborg"] * 100_000}), d / "b.parquet", compression="zstd")
    db = sqlite3.connect(d / "c.db")
    db.executescript("CREATE TABLE launch(id INTEGER, name TEXT); INSERT INTO launch VALUES (1, 'Tern'), (2, 'Kite');")
    db.commit()
    db.close()
    (d / "d.tex").write_text("\\documentclass{article}\n\\begin{document}\nHello, rockets.\n\\end{document}\n")
    pdf(d / "e.pdf")
    docx(d / "f.docx")
    wb = openpyxl.Workbook()
    wb.active.append(["id", "name"])
    wb.active.append([1, "Tern"])
    wb.save(d / "g.xlsx")
    png(d / "h.png")
    (d / "i.mmd").write_text("flowchart LR\n  A[Fuel] --> B[Lift-off]\n")
    # A Graphviz graph by the ending Word templates share: drawn as a graph (`viewers::detect`).
    (d / "ia.dot").write_text("digraph { Fuel -> Ignition }\n")
    (d / "j.html").write_text('<!doctype html><title>Rocket</title><h1>Rocket page</h1><img src="h.png">')
    # Self-contained pages (#1560): one file each, styles, pictures, data and a script inside (the
    # script never runs). A report of 3 MB (past 4 MB its source is shown, `html_large`): a large inline style sheet whose last rule
    # applies, a large picture as a data: URL, a search box and its data for the script, a long
    # table to its end.
    noise = bytes(random.Random(1560).getrandbits(8) for _ in range(600 * 3 * 400))
    big_png = base64.b64encode(png_bytes(600, 400, noise)).decode()
    filler = "".join(f".unused-{i} {{ color: #{i % 4096:03x}; margin: {i % 9}px }}\n" for i in range(12_000))
    rows = "".join(f"<tr><td>{i}</td><td>launch_check_{i}</td><td class=ok>passed</td></tr>\n" for i in range(20_000))
    data = json.dumps([{"id": i, "name": f"launch_check_{i}"} for i in range(10_000)])
    (d / "ja.html").write_text(f"<!doctype html><title>Report</title><style>{filler}td.ok {{ color: rgb(0, 128, 0) }}</style>"
                               f"<script>const DATA = {data}; function search(q) {{ location.hash = q; }}</script>"
                               f'<h1>Launch report</h1><input type=search placeholder="Search" oninput="search(this.value)">'
                               f'<img alt="chart" src="data:image/png;base64,{big_png}"><table>{rows}</table><p id=end>End of report</p>')
    (d / "jh.html").write_text("<!doctype html><title>Large</title>\n<p>Too large to draw</p>\n" + "<p>Countdown line</p>\n" * 220_000)
    # Wide tables, 14 columns of long words (#1569): their columns keep their words whole.
    cols = range(14)
    (d / "zl.md").write_text("| " + " | ".join(f"Column{j}" for j in cols) + " |\n|" + "---|" * 14 + "\n"
                             + "".join("| " + " | ".join(f"value-{i}-{j}-longish" for j in cols) + " |\n" for i in range(5)))
    (d / "zm.adoc").write_text("= Wide\n\n|===\n" + " ".join(f"|Column{j}" for j in cols) + "\n\n"
                               + "".join(" ".join(f"|value-{i}-{j}-longish" for j in cols) + "\n" for i in range(5)) + "|===\n")
    cell = lambda t: f"<w:tc><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>"
    docx(d / "zn.docx", "<w:tbl>" + "".join("<w:tr>" + "".join(cell(f"value-{i}-{j}-longish") for j in cols) + "</w:tr>" for i in range(5)) + "</w:tbl>")
    frame = "<table><tr>" + "".join(f"<th>Column{j}</th>" for j in cols) + "</tr>" + "".join("<tr>" + "".join(f"<td>value-{i}-{j}-longish</td>" for j in cols) + "</tr>" for i in range(5)) + "</table>"
    (d / "zo.ipynb").write_text(json.dumps({"cells": [{"cell_type": "code", "execution_count": 1, "metadata": {}, "source": ["df"],
                                            "outputs": [{"output_type": "execute_result", "execution_count": 1, "metadata": {}, "data": {"text/html": [frame], "text/plain": ["df"]}}]}],
                                            "metadata": {}, "nbformat": 4, "nbformat_minor": 5}))
    # A body one screen high whose inner box scrolls, held by rules for body's own children.
    (d / "jb.html").write_text("<!doctype html><title>Shell</title><style>html, body { height: 100%; margin: 0; overflow: hidden }"
                               " body > .app { display: flex; height: 100% } .side { width: 8em } .main { flex: 1; overflow: auto }</style>"
                               "<div class=app><nav class=side>Menu</nav><div class=main>" + "<p>Countdown line</p>" * 2_000 + "<p id=end>Lift-off</p></div></div>")
    # An old page's colours on its <body>: green text and yellow links on black.
    (d / "jd.html").write_text('<!doctype html><title>Old</title><body bgcolor="#000000" text="#00ff00" link="#ffff00"><p>Green on black</p><a href="#x">A link</a></body>')
    # A style sheet that imports itself 60 times over: put in place a bounded number of times.
    (d / "je.css").write_text('@import "je.css";\n' * 60 + "h1 { color: rgb(1, 2, 3) }\n")
    (d / "je.html").write_text('<!doctype html><title>Imports</title><link rel="stylesheet" href="je.css"><h1>Imported</h1>')
    # A file of its own for F8 and F6 from its preview, and pages that ask for a dark scheme.
    (d / "zp.md").write_text("# Keep me\n\nF8 from this preview asks first.\n")
    (d / "jf.html").write_text("<!doctype html><title>Dark sheet</title><style>:root { color-scheme: dark }</style><p>Light text on dark</p>")
    (d / "jg.html").write_text('<!doctype html><title>Dark meta</title><meta name="color-scheme" content="dark"><p>Light text on dark</p>')
    # A theme set on <html>: an attribute and a CSS variable.
    (d / "jc.html").write_text('<!doctype html><html data-theme="dark" style="--accent: rgb(1, 2, 3)"><title>Theme</title>'
                               "<style>[data-theme=dark] body { background: rgb(10, 20, 30) } h1 { color: var(--accent) }</style><h1>Night launch</h1></html>")
    # Provenance whose first output is a file here ("foo" has the digest it names).
    (d / "dist").mkdir()
    (d / "dist/rocket-1.4.0.tar.gz").write_text("foo")
    shutil.copy(REPO / "crates/coxswain-core/src/provenance/testdata/made/statement-v1.json", d / "k.provenance.json")
    # A CBOM, in blocks (#1358).
    shutil.copy(REPO / "crates/coxswain-core/src/bom/testdata/cbomkit/keycloak.cdx.json", d / "ka.cdx.json")
    (d / "m.drawio").write_text('<mxfile><diagram id="a" name="Page-1"><mxGraphModel math="1"><root><mxCell id="0"/><mxCell id="1" parent="0"/>'
                                '<mxCell id="2" value="Lift-off $$x^2$$" vertex="1" parent="1"><mxGeometry x="20" y="20" width="120" height="60" as="geometry"/></mxCell>'
                                '</root></mxGraphModel></diagram></mxfile>')
    (d / "l.md").write_text("# Orbit\n\nEnergy: $E = mc^2$\n\n$$\\int_0^1 x\\,dx$$\n")
    # AsciiDoc with a Mermaid block, drawn in the app; a .drawio.svg with two pages in it, as tabs.
    (d / "aa.adoc").write_text("= Guide\n\n[mermaid]\n----\nflowchart LR\n  A[Fuel] --> B[Orbit]\n----\n")
    # Calendars, contacts, mail, data trees and a notebook, on the preview blocks.
    (d / "ad.json").write_text('{"rocket": {"name": "Ada", "stages": [1, 2]}}')
    (d / "ae.ics").write_text("BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Launch window\nDTSTART:20261201T100000Z\nEND:VEVENT\nEND:VCALENDAR\n")
    (d / "af.eml").write_text("Subject: Go for launch\nFrom: ada@example.org\nTo: crew@example.org\n\nAll systems nominal.\n")
    (d / "ag.yaml").write_text("rocket:\n  name: Ada\n  stages: [1, 2]\n")
    (d / "ah.ipynb").write_text('{"cells":[{"cell_type":"markdown","source":["# Telemetry"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}')
    from html import escape
    cell = '<mxCell id="2" value="{}" vertex="1" parent="1"><mxGeometry x="20" y="20" width="120" height="60" as="geometry"/></mxCell>'
    page = lambda name, label: f'<diagram id="{name}" name="{name}"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>' + cell.format(label) + "</root></mxGraphModel></diagram>"
    mx = "<mxfile>" + page("First", "Booster") + page("Second", "Lander") + "</mxfile>"
    (d / "ab.drawio.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" content="{escape(mx)}"><rect width="10" height="10"/></svg>')
    pdf(d / "n.pdf", words=False)
    (d / "o.ps").write_text("%!PS\n/Helvetica findfont 24 scalefont setfont\n72 700 moveto (Rocket) show\nshowpage\n")
    (d / "p.d2").write_text("tank -> valve -> engine\n")
    # Old files, as the demo home has them (docs/screenshots/demo-old.py).
    import importlib.util
    spec = importlib.util.spec_from_file_location("demo_old", REPO / "docs/screenshots/demo-old.py")
    old = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(old)
    old.boing(d / "q.iff")
    old.comic(d / "r.cbz", [d / "h.png", d / "h.png"])
    old.dbf(d / "s.dbf")
    old.module(d / "t.mod")
    old.mailbox(d / "u.mbox")
    # An archive: its tree in blocks (`preview::archive`).
    with zipfile.ZipFile(d / "xa.zip", "w") as z:
        z.writestr("launch/checklist.txt", "fuel, valves, go\n")
    # A TIFF of two pages of 2×1 grey pixels.
    def page(at, nxt, v):
        entries = [(256, 3, 1, 2), (257, 3, 1, 1), (258, 3, 1, 8), (259, 3, 1, 1), (262, 3, 1, 1), (273, 4, 1, at + 2 + 8 * 12 + 4), (278, 3, 1, 1), (279, 4, 1, 2)]
        return struct.pack("<H", 8) + b"".join(struct.pack("<HHII", *e) for e in entries) + struct.pack("<I", nxt) + bytes([v, v])
    second = 8 + len(page(8, 0, 0))
    (d / "v.tif").write_bytes(b"II*\0" + struct.pack("<I", 8) + page(8, second, 40) + page(second, 0, 200))
    (d / "w.fb2").write_text('<?xml version="1.0"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><body><p>Rocket</p></body></FictionBook>')
    # An EPUB, read by the core: its first chapter and all its text.
    with zipfile.ZipFile(d / "wc.epub", "w") as z:
        z.writestr("mimetype", "application/epub+zip")
        z.writestr("META-INF/container.xml", '<container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>')
        z.writestr("content.opf", '<package><metadata><title>The Rocket Garden</title></metadata><manifest><item id="c1" href="c1.xhtml"/></manifest><spine><itemref idref="c1"/></spine></package>')
        z.writestr("c1.xhtml", "<html><body><h1>Launch window</h1><p>" + "The rocket garden lay quiet before the launch window opened. " * 12 + "</p></body></html>")
    # Neural network models, as the demo home has them (docs/screenshots/demo-models.py).
    spec = importlib.util.spec_from_file_location("demo_models", REPO / "docs/screenshots/demo-models.py")
    models = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(models)
    models.write(d)
    # A local model: a GGUF header with one key and one tensor, its facts in place of a hex dump.
    s = lambda t: struct.pack("<Q", len(t)) + t.encode()
    (d / "lm.gguf").write_bytes(b"GGUF" + struct.pack("<IQQ", 3, 1, 1) + s("general.architecture") + struct.pack("<I", 8) + s("llama")
                               + s("token_embd.weight") + struct.pack("<IQQIQ", 2, 64, 100, 1, 0) + bytes(12800))
    # A video no web view plays and a HEIC photo, made by an installed ffmpeg and ImageMagick.
    run = lambda *a: subprocess.run(a, cwd=d, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
    media = {}
    ffmpeg = shutil.which("ffmpeg")
    for kind in () if ffmpeg else ("avi", "webm", "wav"):
        SKIPPED[kind] = "ffmpeg is not installed"
    if not shutil.which("magick"):
        SKIPPED["heic"] = "ImageMagick's magick is not installed"
    if not any(map(shutil.which, ("latexmk", "tectonic", "pdflatex"))):
        SKIPPED["tex"] = "no latexmk, tectonic or pdflatex is installed"
    if not shutil.which("gs"):
        SKIPPED["ps"] = "Ghostscript is not installed"
    if ffmpeg and run("ffmpeg", "-f", "lavfi", "-i", "testsrc2=d=2:s=320x240", "-c:v", "mpeg4", "w.avi"):
        # ffmpeg's frame of it, installed or in its container.
        media["avi"] = ("w.avi", ".blocks .pic img", "", 30)
    # A video the web view plays, with ffmpeg's frame as its poster; a song with its waveform.
    if ffmpeg and run("ffmpeg", "-f", "lavfi", "-i", "testsrc2=d=2:s=320x240", "-pix_fmt", "yuv420p", "wa.webm"):
        # Without GStreamer's good plugins, the line that says so in place of the player.
        media["webm"] = ("wa.webm", ".blocks video[poster], .blocks p.more", "", 30)
    if ffmpeg and run("ffmpeg", "-f", "lavfi", "-i", "sine=d=2", "wb.wav"):
        media["wav"] = ("wb.wav", ".blocks .pic img", "", 30)
    if shutil.which("magick") and run("magick", "-size", "64x48", "plasma:", "x.heic"):
        media["heic"] = ("x.heic", ".blocks .pic img", "", 30)
    # Geodata: a GPX walk, drawn by the core (north to south, so its map is higher than a small pane); a GeoJSON, drawn by an installed GDAL, else the note
    # that says what is missing (its container is never pulled without a click).
    (d / "y.gpx").write_text('<gpx version="1.1" xmlns="http://www.topografix.com/GPX/1/1"><trk><trkseg><trkpt lat="55.0" lon="12.0"/><trkpt lat="56.0" lon="12.1"/></trkseg></trk></gpx>')
    (d / "z.geojson").write_text('{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[12,55],[12.2,55.1]]}}]}')
    media["gpx"] = ("y.gpx", ".pic img", "", 10)
    media["geojson"] = ("z.geojson", ".pic img" if shutil.which("gdalinfo") else ".blocks p", "", 30)
    # An OpenSCAD model: drawn from an installed OpenSCAD's STL, else the note.
    (d / "za.scad").write_text("difference() { cube(20, center = true); sphere(13); }\n")
    media["scad"] = ("za.scad", ".blocks .pic img" if shutil.which("openscad") else ".blocks p", "", 60)
    # A KiCad board with nothing on it but its outline: a PDF by an installed kicad-cli, else the note.
    (d / "zb.kicad_pcb").write_text('(kicad_pcb (version 20241229) (generator "check") (general (thickness 1.6)) (paper "A5") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (net 0 "") (gr_rect (start 0 0) (end 20 10) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts")))\n')
    media["kicad"] = ("zb.kicad_pcb", ".blocks iframe" if shutil.which("kicad-cli") else ".blocks p", "", 60)
    # Logs: a log coloured by level with its trace folded, JSON Lines in columns, and a text too
    # big to read whole, all on the preview blocks' text block, a screen at a time.
    (d / "zc.log").write_text("2026-10-26 10:00:00 INFO countdown\n2026-10-26 10:00:01 ERROR valve stuck\n\tat rocket.Valve.open(Valve.java:12)\n")
    (d / "zd.jsonl").write_text('{"level":"info","msg":"start","user":"ada"}\n{"level":"error","msg":"lost","user":"bob"}\n')
    (d / "zf.csv").write_text("name;n\nTern;1\nKite;2\n")
    (d / "ze.txt").write_text("".join(f"line {i} of the big text\n" for i in range(40_000)))
    # Games: a PGN of two games and a bridge deal, on the preview blocks: the table of games.
    (d / "zf.pgn").write_text('[Event "Paris"]\n[White "Morphy"]\n[Black "Duke Karl"]\n[Result "1-0"]\n\n1. e4 e5 2. Nf3 d6 1-0\n\n[Event "Club"]\n[White "Ann"]\n[Black "Bob"]\n[Result "0-1"]\n\n1. d4 d5 0-1\n')
    (d / "zg.pbn").write_text('[Event "Club pairs"]\n[Board "1"]\n[Dealer "N"]\n[Vulnerable "None"]\n[Deal "N:AKQ.JT9.876.5432 JT9.876.5432.AKQ 876.5432.AKQ.JT9 5432.AKQ.JT9.876"]\n[Contract "3NT"]\n[Declarer "S"]\n[Result "9"]\n')
    # A Go game: one game, so it opens on its board, drawn as a Go board (`preview::go`).
    (d / "zh.sgf").write_text("(;SZ[9]PB[Kim]PW[Lee]KM[6.5];B[ee];W[ec])")
    # Draughts, xiangqi and shogi games: two games each, so the table shows.
    (d / "zi.pdn").write_text('[White "Anna"]\n[Black "Bram"]\n\n1. 32-28 19-23 *\n\n[White "Cleo"]\n[Black "Dirk"]\n\n1. 31-27 *\n')
    (d / "zj.pgn").write_text('[Game "Chinese Chess"]\n[Red "Hu"]\n[Black "Lin"]\n\n1. h2e2 h9g7 *\n\n[Game "Chinese Chess"]\n[Red "Wang"]\n[Black "Zhao"]\n\n1. b2e2 *\n')
    (d / "zk.csa").write_text("V2.2\nN+Sente\nN-Gote\nPI\n+\n+7776FU\n-3334FU\n%TORYO\n/\nV2.2\nN+Kita\nN-Minami\nPI\n+\n+2726FU\n%TORYO\n")
    for kind in ("avi", "webm", "wav", "heic"):
        if kind not in media:
            SKIPPED.setdefault(kind, "its file could not be made")
    return media | {
        "pdn": ("zi.pdn", ".blk.table", "Anna", 10),
        "xiangqi": ("zj.pgn", ".blk.table", "Hu", 10),
        "csa": ("zk.csa", ".blk.table", "Sente", 10),
        "log": ("zc.log", ".blk.text .line .r-error", "valve stuck", 10),
        "jsonl": ("zd.jsonl", ".blk.text .line .pick", "bob", 10),
        "big_text": ("ze.txt", ".blk.text .line", "line 0 of the big text", 10),
        "pgn": ("zf.pgn", ".blk.table", "Morphy", 10),
        "pbn": ("zg.pbn", ".blk.table", "3NT", 10),
        "sgf": ("zh.sgf", ".grid.go .glabel", "J", 10),
        # Rendered documents: drawn in the sealed documents' viewer, which says so by message.
        "md": ("a.md", ".docs[data-shown]", "", 20),
        "parquet": ("b.parquet", ".blk.table .cell", "Aalborg", 10),
        # Tables on the preview blocks: every row by range (`preview::tables`).
        "db": ("c.db", ".blk.table .cell", "Tern", 10),
        "csv": ("zf.csv", ".blk.table .cell", "Tern", 10),
        # A first build may fetch packages (tectonic); a second look is from the cache.
        "tex": ("d.tex", ".blocks iframe", "", 300),
        "pdf": ("e.pdf", ".blocks iframe.pdf", "", 10),
        "docx": ("f.docx", ".docs[data-shown]", "", 20),
        "xlsx": ("g.xlsx", ".blk.table .cell", "Tern", 10),
        "png": ("h.png", ".pic img", "", 10),
        "mmd": ("i.mmd", ".docs[data-shown]", "", 20),
        "dot": ("ia.dot", ".docs[data-shown]", "", 20),
        "html": ("j.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[document.querySelector('img').naturalWidth === 8]")]}),
        # Self-contained pages (#1560): the frame fills the preview's body (`fill`), and inside it
        # (`steps` run in the viewer's frame) the page is whole, in its own <html> and <body>.
        "html_report": ("ja.html", ".docs[data-shown]", "", 30, {"fill": 0.8, "steps": [("frame", "scrollTo(0, 1e9), [document.querySelector('img').naturalWidth === 600, getComputedStyle(document.querySelector('td.ok')).color === 'rgb(0, 128, 0)', document.getElementById('end').getBoundingClientRect().bottom <= innerHeight, scrollY > 0]")]}),
        "html_large": ("jh.html", ".blk.text .line", "Too large to draw", 20),
        "html_shell": ("jb.html", ".docs[data-shown]", "", 20, {"fill": 0.8, "steps": [("frame", "(() => { const m = document.querySelector('body > .app > .main'); m.scrollTop = 1e9; const end = document.getElementById('end').getBoundingClientRect(); return [m.clientHeight >= innerHeight - 1, m.scrollTop > 0, end.top >= 0 && end.bottom <= innerHeight]; })()")]}),
        # On white in a light frame whatever the theme, under a page with no background of its own.
        "html_white": ("j.html", ".docs[data-shown]", "", 20, {"steps": [("page", "[getComputedStyle(document.querySelector('.preview .docs')).backgroundColor === 'rgb(255, 255, 255)', getComputedStyle(document.querySelector('.preview .docs iframe')).colorScheme === 'light']")]}),
        "html_body_attrs": ("jd.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[getComputedStyle(document.body).backgroundColor === 'rgb(0, 0, 0)', getComputedStyle(document.body).color === 'rgb(0, 255, 0)', getComputedStyle(document.querySelector('a')).color === 'rgb(255, 255, 0)']")]}),
        "html_imports": ("je.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[getComputedStyle(document.querySelector('h1')).color === 'rgb(1, 2, 3)']")]}),
        # Wide tables keep their columns and the page scrolls sideways (#1569): a cell breaks
        # only between its words (here at its hyphens), never inside one.
        "md_wide": ("zl.md", ".docs[data-shown]", "", 20, {"steps": [("frame", "(() => { const r = document.createRange(), w = document.createTreeWalker(document.querySelector('table'), NodeFilter.SHOW_TEXT); const lines = []; while (w.nextNode()) if (w.currentNode.textContent.trim()) (r.selectNodeContents(w.currentNode), lines.push(r.getClientRects().length <= w.currentNode.textContent.split('-').length)); return [document.scrollingElement.scrollWidth > innerWidth + 200, lines.length >= 70, lines.every(Boolean)]; })()")]}),
        "adoc_wide": ("zm.adoc", ".docs[data-shown]", "", 20, {"steps": [("frame", "(() => { const r = document.createRange(), w = document.createTreeWalker(document.querySelector('table'), NodeFilter.SHOW_TEXT); const lines = []; while (w.nextNode()) if (w.currentNode.textContent.trim()) (r.selectNodeContents(w.currentNode), lines.push(r.getClientRects().length <= w.currentNode.textContent.split('-').length)); return [document.scrollingElement.scrollWidth > innerWidth + 200, lines.length >= 70, lines.every(Boolean)]; })()")]}),
        "docx_wide": ("zn.docx", ".docs[data-shown]", "", 20, {"steps": [("frame", "(() => { const r = document.createRange(), w = document.createTreeWalker(document.querySelector('table'), NodeFilter.SHOW_TEXT); const lines = []; while (w.nextNode()) if (w.currentNode.textContent.trim()) (r.selectNodeContents(w.currentNode), lines.push(r.getClientRects().length <= w.currentNode.textContent.split('-').length)); return [document.scrollingElement.scrollWidth > innerWidth + 200, lines.length >= 70, lines.every(Boolean)]; })()")]}),
        "ipynb_wide": ("zo.ipynb", ".docs[data-shown]", "", 20, {"steps": [("frame", "(() => { const r = document.createRange(), w = document.createTreeWalker(document.querySelector('table'), NodeFilter.SHOW_TEXT); const lines = []; while (w.nextNode()) if (w.currentNode.textContent.trim()) (r.selectNodeContents(w.currentNode), lines.push(r.getClientRects().length <= w.currentNode.textContent.split('-').length)); return [document.scrollingElement.scrollWidth > innerWidth + 200, lines.length >= 70, lines.every(Boolean)]; })()")]}),
        # The app's keys from a rendered document with the focus (#1570), sent up as `keys.js`
        # sends a key the user pressed (a made-up key event would not count there):
        # F1 opens Help, Esc gives the keys back to the panels and leaves the preview open.
        "md_keys": ("a.md", ".docs[data-shown]", "", 20, {"steps": [
            ("page", "window.esc1 = undefined, document.querySelector('.preview .docs iframe')?.focus(), [document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.f1 ??= parent.postMessage({ sealedKey: { key: 'F1', code: 'F1' } }, '*') ?? 1, [true]"),
            ("page", "[!!document.querySelector('.dialog.help')]"),
            ("page", "window.esc1 ??= dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true })), [!document.querySelector('.dialog.help')]"),
            ("page", "document.querySelector('.preview .docs iframe')?.focus(), [document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.esc ??= parent.postMessage({ sealedKey: { key: 'Escape', code: 'Escape' } }, '*') ?? 1, [true]"),
            ("page", "[!document.activeElement?.matches('iframe'), !!document.querySelector('.preview .docs')]"),
        ]}),
        "html_keys": ("j.html", ".docs[data-shown]", "", 20, {"steps": [
            ("page", "window.esc1 = undefined, document.querySelector('.preview .docs iframe')?.focus(), [document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.f1 ??= parent.postMessage({ sealedKey: { key: 'F1', code: 'F1' } }, '*') ?? 1, [true]"),
            ("page", "[!!document.querySelector('.dialog.help')]"),
            ("page", "window.esc1 ??= dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true })), [!document.querySelector('.dialog.help')]"),
            ("page", "document.querySelector('.preview .docs iframe')?.focus(), [document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.esc ??= parent.postMessage({ sealedKey: { key: 'Escape', code: 'Escape' } }, '*') ?? 1, [true]"),
            ("page", "[!document.activeElement?.matches('iframe'), !!document.querySelector('.preview .docs')]"),
        ]}),
        # F8 and F6 from a document act as from the list: the same question, about the file under
        # the cursor, and nothing deleted or moved without it (`keeps`: still there after).
        "md_f8_f6": ("zp.md", ".docs[data-shown]", "", 20, {"keeps": "zp.md", "steps": [
            ("page", "document.querySelector('.preview .docs iframe')?.focus(), [!document.querySelector('.dialog'), document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.f8 ??= parent.postMessage({ sealedKey: { key: 'F8', code: 'F8' } }, '*') ?? 1, [true]"),
            ("page", "[!!document.querySelector('.dialog.confirm'), (document.querySelector('.dialog.confirm')?.textContent ?? '').includes('zp.md')]"),
            ("page", "window.esc8 ??= dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true })) ?? 1, [!document.querySelector('.dialog')]"),
            ("page", "document.querySelector('.preview .docs iframe')?.focus(), [document.activeElement?.matches('.docs iframe')]"),
            ("frame", "window.f6 ??= parent.postMessage({ sealedKey: { key: 'F6', code: 'F6' } }, '*') ?? 1, [true]"),
            ("page", "[!!document.querySelector('.dialog.input'), (document.querySelector('.dialog.input')?.textContent ?? '').includes('zp.md')]"),
            ("page", "window.esc6 ??= dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true })) ?? 1, [!document.querySelector('.dialog')]"),
        ]}),
        # A dark scheme the page asks for, in a style sheet or by its <meta>, is the page's (#1560).
        "html_dark_sheet": ("jf.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[getComputedStyle(document.documentElement).colorScheme === 'dark', getComputedStyle(document.body).color === 'rgb(255, 255, 255)']")]}),
        "html_dark_meta": ("jg.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[getComputedStyle(document.body).color === 'rgb(255, 255, 255)']")]}),
        "html_theme": ("jc.html", ".docs[data-shown]", "", 20, {"steps": [("frame", "[getComputedStyle(document.body).backgroundColor === 'rgb(10, 20, 30)', getComputedStyle(document.querySelector('h1')).color === 'rgb(1, 2, 3)']")]}),
        "math": ("l.md", ".docs[data-shown]", "", 20),
        # With maths, which draw.io's viewer cannot load here: the diagram must still show.
        "drawio": ("m.drawio", ".drawio[data-shown]", "", 20),
        "adoc": ("aa.adoc", ".docs[data-shown]", "", 20),
        "ipynb": ("ah.ipynb", ".docs[data-shown]", "", 20),
        "json": ("ad.json", ".blocks", "rocket", 10),
        "yaml": ("ag.yaml", ".blocks", "rocket", 10),
        "ics": ("ae.ics", ".blocks", "Launch window", 10),
        "eml": ("af.eml", ".blocks", "Go for launch", 10),
        # The diagram inside a picture, its pages as tabs.
        "drawio_svg": ("ab.drawio.svg", ".drawio[data-shown]", "", 20),
        "drawio_tabs": ("ab.drawio.svg", ".drawio-tabs button", "Second", 20),
        "provenance": ("k.provenance.json", ".blocks .blk.table", "matches the file here", 10),
        "bom": ("ka.cdx.json", ".blocks .blk.tree", "keycloak", 10),
        # A PDF without text: the line that offers Make PDF searchable.
        "scan": ("n.pdf", "p.more", "looks like a scan", 10),
        # Ghostscript, installed (as on the machines this runs on) or in a container.
        "ps": ("o.ps", ".blocks iframe", "", 20),
        # No d2 here and Kroki's image not pulled: its note (the first pull, or what is missing).
        "d2": ("p.d2", ".blocks p", "", 10),
        # Old pictures and files: tiles the core makes (preview blocks); in blocks
        # (`preview::archive`) a comic's page a picture tile, an archive and a mailbox a tree; a
        # dBase table, tracker music's sample names, a TIFF's pages.
        "iff": ("q.iff", ".pic img.tile", "", 10),
        "cbz": ("r.cbz", "img.tile", "", 10),
        "zip": ("xa.zip", ".trow", "launch", 10),
        "dbf": ("s.dbf", ".blk.table .cell", "Vostok", 10),
        "mod": ("t.mod", ".lines .cell", "greetings to the crew", 10),
        "mbox": ("u.mbox", ".trow", "Go for launch", 10),
        "tif": ("v.tif", ".steps span", "2", 10),
        # An e-book: calibre's picture of it, else what would show it (its image is never pulled
        # without a click).
        "fb2": ("w.fb2", ".blocks p", "ebook-convert", 10),
        "epub": ("wc.epub", ".blocks", "Launch window", 10),
        # Models (`preview::Models`): the core's facts, and Netron's graph drawn as the session's web view (it says so
        # by message once it is drawn).
        "onnx_facts": ("rocket-vision.onnx", "dl.facts dd", "float32[batch,3,32,32]", 10),
        "onnx": ("rocket-vision.onnx", ".netron[data-shown]", "", 30),
        "tflite": ("lander.tflite", ".netron[data-shown]", "", 30),
        "mlmodel": ("Thrust.mlmodel", ".netron[data-shown]", "", 30),
        "mlpackage": ("Thrust.mlpackage", ".netron[data-shown]", "", 30),
        "keras": ("lander.keras", ".netron[data-shown]", "", 30),
        "gguf": ("lm.gguf", ".blocks dl", "GGUF v3", 10),
    }


# The terminal app: the file, and a text F3 on it must show, within so many seconds.
TERMINAL = {
    "md": ("a.md", "Fuel and", 10),
    "parquet": ("b.parquet", "Aalborg", 10),
    "db": ("c.db", "launch", 10),
    "csv": ("zf.csv", "Tern", 10),
    "xlsx": ("g.xlsx", "Tern", 10),
    "html": ("j.html", "Rocket page", 10),
    "docx": ("f.docx", "Rocket report", 10),
    "adoc": ("aa.adoc", "Guide", 10),
    "ipynb": ("ah.ipynb", "Telemetry", 10),
    "json": ("ad.json", "rocket {2}", 10),
    "yaml": ("ag.yaml", "rocket {2}", 10),
    "ics": ("ae.ics", "Launch window", 10),
    "eml": ("af.eml", "Go for launch", 10),
    "dbf": ("s.dbf", "Vostok", 10),
    "log": ("zc.log", "valve stuck", 10),
    "jsonl": ("zd.jsonl", "bob", 10),
    "big_text": ("ze.txt", "line 0 of the big text", 10),
    "pgn": ("zf.pgn", "Morphy", 10),
    "pbn": ("zg.pbn", "3NT", 10),
    "pdn": ("zi.pdn", "Anna", 10),
    "xiangqi": ("zj.pgn", "Hu", 10),
    "csa": ("zk.csa", "Sente", 10),
    "sgf": ("zh.sgf", "Kim – Lee", 10),
    "onnx_facts": ("rocket-vision.onnx", "float32", 10),
    "gguf": ("lm.gguf", "GGUF", 10),
    # A PDF's first page, drawn in half blocks (#1354).
    "pdf": ("e.pdf", "▀", 10),
    "zip": ("xa.zip", "launch", 10),
    # An e-book: calibre's book of it, else what would show it; an EPUB, read by the core.
    "fb2": ("w.fb2", "ebook-convert", 10),
    "epub": ("wc.epub", "Launch window", 10),
    "mbox": ("u.mbox", "Go for launch", 10),
    "provenance": ("k.provenance.json", "✓  dist/rocket-1.4.0.tar.gz", 10),
    "bom": ("ka.cdx.json", "Disallowed 3", 10),
    # Pictures and media on the preview blocks: the tab of the file's bytes beside a picture, an
    # old picture's facts, a module's samples, a GPX file's tabs, a TIFF's pages.
    "png": ("h.png", "Bytes", 10),
    "iff": ("q.iff", "Amiga IFF", 10),
    "mod": ("t.mod", "greetings to the crew", 10),
    "gpx": ("y.gpx", "Source", 10),
    "tif": ("v.tif", "Page 1 of 2", 10),
    # Video and geodata on the preview blocks: their facts or source beside the picture.
    "avi": ("w.avi", "Bytes", 20),
    "geojson": ("z.geojson", "Render with", 10),
    # Documents a program makes a PDF of: its text a page at a time, the source a tab away.
    "tex": ("d.tex", "Hello, rockets.", 300),
    "ps": ("o.ps", "Rocket", 20),
    # A draw.io diagram: its XML.
    "drawio": ("m.drawio", "mxGraphModel", 10),
}


def terminal(home, d, wanted):
    """F3 on each kind in the terminal app, each in a tmux session of a server of its own."""
    import shlex
    if not TUI.exists():
        sys.exit(f"{TUI} is missing: build the release first (see the top of this file)")
    server = f"coxswain-preview-check-{os.getpid()}"
    tmux = lambda *a: subprocess.run(["tmux", "-L", server, "-f", "/dev/null", *a], capture_output=True, text=True)
    env = " ".join(f"{k}={shlex.quote(v)}" for k, v in {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"), "XDG_CACHE_HOME": str(home / ".cache"),
                                                      "XDG_DATA_HOME": str(home / ".local/share"), "LANG": "C.UTF-8", "TERM": "xterm-256color",
                                                      # Inside tmux, as it is: pictures in half blocks, which capture-pane reads (a sixel
                                                      # tmux draws itself is no text).
                                                      "TMUX": f"/tmp/{server},0,0"}.items())
    screen = lambda: tmux("capture-pane", "-p", "-t", "check").stdout
    failed = False
    # Held open: a server whose last session ends is on its way out, and may refuse the next one.
    tmux("new-session", "-d", "-s", "keep", "cat")
    try:
        for kind in wanted:
            name, text, limit = TERMINAL[kind]
            limit = max(limit, HANG)
            tmux("new-session", "-d", "-s", "check", "-x", "140", "-y", "40", f"env -i PATH=/usr/bin:/bin {env} {shlex.quote(str(TUI))} {shlex.quote(str(d / name))}")
            # The panels, the cursor on the file.
            end = time.time() + 20
            while time.time() < end and name not in screen():
                time.sleep(0.1)
            # The text must come with F3, not be on the panels already.
            if text in screen():
                failed = True
                print(f"{kind:10} FAILED: shown before F3")
                tmux("kill-session", "-t", "check")
                continue
            t0 = time.time()
            tmux("send-keys", "-t", "check", "F3")
            shown = ""
            while time.time() - t0 < limit:
                shown = screen()
                if text in shown:
                    break
                time.sleep(0.05)
            ok = text in shown
            failed |= not ok
            ms = round((time.time() - t0) * 1000)
            print(f"{kind:10} {f'{ms} ms' if ok else 'FAILED: nothing shown: ' + ' '.join(shown.split())[:200]}")
            tmux("kill-session", "-t", "check")
    finally:
        # Our own server only, by its socket's name.
        tmux("kill-server")
    return failed


MEASURE = """(async () => {
  // `fill`: the share of the preview's body the element must take, beside being shown.
  const [name, ready, text, limit, { fill } = {}] = ARGS;
  const tall = (e) => !fill || e.getBoundingClientRect().height >= fill * document.querySelector(".preview .body").getBoundingClientRect().height;
  const key = (k) => { document.activeElement?.blur?.(); window.dispatchEvent(new KeyboardEvent("keydown", { key: k, code: k, bubbles: true })); };
  const title = () => document.querySelector(".preview header b")?.textContent;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  // The preview pane: F3 shows it.
  if (!document.querySelector(".preview")) { key("F3"); await sleep(500); }
  for (let i = 0; i < 80 && title() !== name; i++) { key("ArrowUp"); await sleep(5); }
  for (let i = 0; i < 80 && title() !== name; i++) { key("ArrowDown"); await sleep(5); }
  if (title() !== name) return "not reached: " + (title() ?? "no preview pane") + " " + document.body.innerText.slice(0, 200);
  key("ArrowUp"); await sleep(300);
  const t0 = performance.now(); key("ArrowDown");
  while (performance.now() - t0 < limit * 1000) {
    if (title() === name && [...document.querySelectorAll(".preview .body " + ready)].some((e) => e.textContent.includes(text) && e.checkVisibility({ visibilityProperty: true }) && tall(e))) {
      const ms = Math.round(performance.now() - t0);
      await sleep(500);
      // Blocks higher than their box are drawn over what is under them, and a body that does not
      // scroll keeps what is under them out of reach (#1998).
      const k = document.querySelector(".preview .body > .blocks"), b = k?.parentElement;
      if (k && k.scrollHeight > k.clientHeight + 1 && getComputedStyle(k).overflowY === "visible") return `blocks ${k.scrollHeight} px high in a box of ${k.clientHeight} px: drawn over what is under them`;
      if (b && b.scrollHeight > b.clientHeight + 1 && getComputedStyle(b).overflowY === "hidden") return `${b.scrollHeight} px of preview in a body of ${b.clientHeight} px that does not scroll`;
      // A board's squares and every button can be brought into sight: none ends outside a box
      // that only clips (#1998).
      for (const el of document.querySelectorAll(".preview .body .gcell, .preview .body button")) {
        if (!el.checkVisibility({ visibilityProperty: true })) continue;
        let { top, bottom } = el.getBoundingClientRect();
        for (let p = el.parentElement; p && !p.matches(".preview"); p = p.parentElement) {
          const how = getComputedStyle(p).overflowY, box = p.getBoundingClientRect();
          if (how === "auto" || how === "scroll") ({ top, bottom } = box);
          else if (how !== "visible" && (top < box.top - 1 || bottom > box.bottom + 1)) return `out of reach: <${el.tagName.toLowerCase()} class="${el.className}"> ${el.textContent.trim().slice(0, 30)} is cut off by <${p.tagName.toLowerCase()} class="${p.className}">`;
        }
      }
      return ms;
    }
    await sleep(20);
  }
  const shown = document.querySelector(".preview .body " + ready);
  if (shown && fill) return `shown ${Math.round(shown.getBoundingClientRect().height)} px high in a body of ${Math.round(document.querySelector(".preview .body").getBoundingClientRect().height)} px`;
  return "nothing shown: " + (document.querySelector(".preview .body")?.innerText ?? "").slice(0, 200);
})()"""


async def evaluate(expr, timeout, steps=()):
    """`expr`'s answer in the app's page; then each of `steps`, ("page" or "frame", an expression
    giving a list of checks) in the app's page or the documents' viewer's frame, in turn, each
    asked again until every check of its list holds."""
    async with websockets.connect(f"ws://127.0.0.1:{INSPECTOR}/socket/1/1/WebPage", max_size=None) as ws:
        target, n, errors, viewer = None, 0, [], None

        async def until(pred, t):
            nonlocal target, viewer
            while True:
                m = json.loads(await asyncio.wait_for(ws.recv(), t))
                if m.get("method") == "Target.targetCreated":
                    info = m["params"]["targetInfo"]
                    # The page, not a frame in it (the PDF viewer has its own).
                    if info.get("type") == "page":
                        target = target or info["targetId"]
                if m.get("method") == "Target.dispatchMessageFromTarget":
                    inner = json.loads(m["params"]["message"])
                    if inner.get("method") == "DOM.setChildNodes":
                        for node in inner["params"]["nodes"]:
                            if node["nodeName"] == "IFRAME" and "contentDocument" in node:
                                viewer = node["contentDocument"]["nodeId"]
                    if inner.get("method") == "Console.messageAdded" and inner["params"]["message"].get("level") == "error":
                        said = inner["params"]["message"]
                        text = " ".join(filter(None, (said.get("text"), said.get("url"))))
                        if not HARMLESS.search(text):
                            errors.append(text)
                    if pred(inner):
                        return inner

        async def send(method, params):
            nonlocal n
            n += 1
            await ws.send(json.dumps({"id": n, "method": "Target.sendMessageToTarget", "params": {"targetId": target, "message": json.dumps({"id": n, "method": method, "params": params})}}))
            return await until(lambda i, m=n: i.get("id") == m, 120)

        async def run_steps(ms):
            # The viewer's frame has no origin, and WebKitGTK 2.52 names no context for it: the
            # inspector reaches its document through the iframe's node, and runs the steps on that.
            await send("DOM.getDocument", {})
            iframe = await send("Runtime.evaluate", {"expression": "document.querySelector('.preview .docs iframe')"})
            frame = None
            if at := iframe["result"]["result"].get("objectId"):
                await send("DOM.requestNode", {"objectId": at})
                if viewer:
                    frame = (await send("DOM.resolveNode", {"nodeId": viewer}))["result"]["object"]["objectId"]
            for i, (where, step) in enumerate(steps, 1):
                if where == "frame" and frame is None:
                    return "no documents' viewer found", errors
                ask = ("Runtime.callFunctionOn", {"objectId": frame, "functionDeclaration": f"function() {{ return ({step}); }}"}) if where == "frame" else ("Runtime.evaluate", {"expression": step})
                # Asked until every check holds (a picture decodes after the page is shown); the
                # time is only a guard against a hang.
                end, got = time.time() + max(30, HANG), None
                while time.time() < end:
                    got = (await send(ask[0], {**ask[1], "returnByValue": True})).get("result", {}).get("result", {}).get("value")
                    if isinstance(got, list) and all(got):
                        break
                    await asyncio.sleep(0.25)
                else:
                    return f"step {i} ({where}): {got}", errors
            return ms, errors

        try:
            await until(lambda i: False, 1.5)
        except asyncio.TimeoutError:
            pass
        # What the page has logged since the kind before comes first: `clear` ends each kind's.
        await send("Console.enable", {})
        await send("Runtime.evaluate", {"expression": f"window.__check = undefined; Promise.resolve({expr}).then(v => window.__check = v, e => window.__check = 'error: ' + e)"})
        end = time.time() + timeout
        while time.time() < end:
            v = (await send("Runtime.evaluate", {"expression": "window.__check", "returnByValue": True}))["result"]["result"]
            if v.get("type") != "undefined":
                got = v.get("value"), errors
                if steps and isinstance(v.get("value"), (int, float)):
                    got = await run_steps(v["value"])
                await send("Console.clearMessages", {})
                return got
            await asyncio.sleep(0.25)
        return "no answer", errors


def main():
    ap = argparse.ArgumentParser(description="Opens a file of each kind in the real app and fails when a preview shows nothing.")
    ap.add_argument("kinds", nargs="*", help="these kinds only (default: every kind)")
    ap.add_argument("--terminal", action="store_true", help="the terminal app's F3 instead of the desktop app")
    ap.add_argument("--app", type=Path, default=APP, help="the desktop app's program (default: the release build)")
    ap.add_argument("--at-least", type=int, default=1, metavar="N", help="fail when fewer kinds were checked (desktop app)")
    ap.add_argument("--stop-after", type=int, default=0, metavar="N", help="stop after so many failures, each of which waits a minute (desktop app)")
    opts = ap.parse_args()
    args, tui, app_path = opts.kinds, opts.terminal, opts.app.resolve()
    if not tui and not app_path.exists():
        sys.exit(f"{app_path} is missing: build it first (see the top of this file)")
    home = Path(tempfile.mkdtemp(prefix="coxswain-preview-check-"))
    d = home / "files"
    d.mkdir()
    kinds = files(d)
    if tui:
        (home / ".config/coxswain").mkdir(parents=True)
        (home / ".config/coxswain/config.toml").write_text(f'[search]\nname_roots = ["{home}"]\ntext = false\n')
        (home / ".local/share/coxswain").mkdir(parents=True)
        (home / ".local/share/coxswain/state.json").write_text('{"guide_seen": true}')
        try:
            failed = terminal(home, d, args or list(TERMINAL))
        finally:
            shutil.rmtree(home, ignore_errors=True)
        sys.exit(1 if failed else 0)
    if unknown := [k for k in args if k not in kinds and k not in SKIPPED]:
        sys.exit(f"no such kind: {', '.join(unknown)}")
    wanted = [k for k in args or kinds if k not in SKIPPED]
    if not wanted:
        sys.exit(f"nothing to check: {SKIPPED}")
    env = {"HOME": str(home), "USER": "demo", "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", str(home)),
           "XDG_CONFIG_HOME": str(home / ".config"), "XDG_CACHE_HOME": str(home / ".cache"), "XDG_DATA_HOME": str(home / ".local/share"),
           "GDK_BACKEND": "broadway", "BROADWAY_DISPLAY": DISPLAY, "WEBKIT_INSPECTOR_HTTP_SERVER": f"127.0.0.1:{INSPECTOR}", "WEBKIT_DISABLE_DMABUF_RENDERER": "1"}
    (home / ".config/coxswain").mkdir(parents=True)
    # Tectonic's packages, as this user has them: a first build need not download them again.
    tectonic = Path.home() / ".cache/tectonic"
    if tectonic.is_dir():
        (home / ".cache").mkdir()
        (home / ".cache/tectonic").symlink_to(tectonic)
    (home / ".config/coxswain/config.toml").write_text(f'[search]\nname_roots = ["{home}"]\ntext = false\n')
    # Not a first start: the first-run guide would cover the preview.
    (home / ".local/share/coxswain").mkdir(parents=True)
    (home / ".local/share/coxswain/state.json").write_text('{"guide_seen": true}')
    dpi = home / "dpi96.so"
    subprocess.run(["cc", "-shared", "-fPIC", "-O2", "-x", "c", "-", "-o", str(dpi)], input=DPI, text=True, check=True)
    said = open(home / "said.txt", "wb") # what the display and the app print, shown when the app does not open
    broadway = subprocess.Popen(["broadwayd", "--address", "127.0.0.1", "--port", str(PORT), DISPLAY], env=env, stdout=said, stderr=said)
    time.sleep(1)
    # Its own D-Bus too: nothing reaches the session of whoever runs this. The cursor on the first
    # file; a folder (a Core ML package) would be opened, so the app starts on the folder above it.
    first = d / kinds[wanted[0]][0]
    app = subprocess.Popen(["dbus-run-session", "--", "env", f"LD_PRELOAD={dpi}", str(app_path), str(d if first.is_dir() else first)], env=env, stdout=said, stderr=said, start_new_session=True)
    failed, checked = [], 0
    try:
        for _ in range(60):
            try:
                if b"tauri://" in urllib.request.urlopen(f"http://127.0.0.1:{INSPECTOR}/", timeout=2).read():
                    break
            except OSError:
                pass
            time.sleep(1)
        else:
            print("FAILED: the app did not open. It and its display said:\n" + (home / "said.txt").read_text(errors="replace")[-4000:])
            sys.exit(1)
        time.sleep(3)
        for kind in wanted:
            if opts.stop_after and len(failed) >= opts.stop_after:
                print(f"stopped after {len(failed)} failures; not looked at: {', '.join(wanted[checked:])}")
                break
            name, ready, text, limit, *more = kinds[kind]
            steps = more[0].get("steps", ()) if more else ()
            limit = max(limit, HANG)
            for look in ("first", "again") if kind == "tex" else ("first",):
                # The inspector's connection can drop on a busy machine: asked once more.
                for _ in range(2):
                    try:
                        ms, errors = asyncio.run(evaluate(MEASURE.replace("ARGS", json.dumps([name, ready, text, limit, *more])), limit + 30, steps))
                        break
                    except (OSError, asyncio.TimeoutError, websockets.WebSocketException) as e:
                        ms, errors = f"the inspector did not answer ({type(e).__name__})", []
                keeps = more[0].get("keeps") if more else None
                if keeps and isinstance(ms, (int, float)) and not (d / keeps).exists():
                    ms = f"{keeps} is gone"
                if errors and isinstance(ms, (int, float)):
                    ms = "shown, but the page logged errors"
                ok = isinstance(ms, (int, float))
                if not ok:
                    failed.append(kind)
                checked += look == "first"
                print(f"{kind:15} {look:6} {f'{ms} ms' if ok else 'FAILED: ' + str(ms)}" + (f"  console: {errors[-3:]}" if errors else ""), flush=True)
        # What the page logged after the last kind was looked at.
        try:
            late = asyncio.run(evaluate("0", 30))[1]
        except (OSError, asyncio.TimeoutError, websockets.WebSocketException) as e:
            late = [f"the inspector did not answer ({type(e).__name__})"]
        if late:
            failed.append("the end")
            print(f"FAILED: at the end  console: {late[-3:]}")
        for kind, why in SKIPPED.items():
            if not args or kind in args:
                print(f"{kind:15} skipped: {why}")
        print(f"{checked} kinds checked, {len(failed)} failed, {sum(not args or k in args for k in SKIPPED)} skipped")
        if checked < opts.at_least:
            failed.append("too few")
            print(f"FAILED: at least {opts.at_least} kinds must be checked")
    finally:
        said.close()
        os.killpg(app.pid, 15)
        broadway.terminate()
        # The search helper leaves the app's session to outlive it: find it by its home folder.
        for p in Path("/proc").glob("[0-9]*"):
            try:
                if f"\0HOME={home}\0".encode() in b"\0" + (p / "environ").read_bytes():
                    os.kill(int(p.name), 15)
            except OSError:
                pass
        shutil.rmtree(home, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()

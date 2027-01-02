// node --test (npm test): the pure helpers of lib.js. lib.js imports the app's state, which
// node cannot load, so each helper is taken out of it by name, with what it uses.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const src = readFileSync(new URL("./lib.js", import.meta.url), "utf8").replaceAll("\r\n", "\n");
/** The top-level declarations `names` of lib.js, as a module: each runs to the next line that
 *  starts at the margin and does not close it. */
async function pick(...names) {
  const lines = src.split("\n");
  const parts = names.map((n) => {
    const at = lines.findIndex((l) => new RegExp(`^(export )?(const|let|function|async function) ${n}\\b`).test(l));
    assert.ok(at >= 0, n);
    let end = at + 1;
    while (end < lines.length && /^(\s|\}|\)|$)/.test(lines[end]) && !/^$/.test(lines[end])) end++;
    return lines.slice(at, end).join("\n").replace(/^export /, "");
  });
  return import("data:text/javascript," + encodeURIComponent(`${parts.join("\n")}\nexport { ${names.join(", ")} };`));
}

test("a folder named at the start is shown, also when a saved tab has it", async () => {
  const { startTab } = await pick("startTab");
  const p = { active: 1, tabs: [{ dir: "/a" }, { dir: "/b" }] };
  assert.equal(startTab(p, "/a", true), 0, "named: its tab");
  assert.equal(startTab(p, "/a", false), 1, "only started there: the tab shown last");
  assert.equal(startTab(p, "/c", true), 2, "no tab has it: a new one");
  assert.equal(startTab(p, "/c", false), 2);
  const twice = { active: 2, tabs: [{ dir: "/a" }, { dir: "/b" }, { dir: "/a" }] };
  assert.equal(startTab(twice, "/a", true), 2, "two tabs have it: the one shown last stays");
});

test("quote: single quotes for a Unix shell, double for Windows' cmd", async () => {
  const { quote } = await pick("quote");
  assert.equal(quote("a.txt"), "a.txt");
  assert.equal(quote("my notes.txt"), "'my notes.txt'");
  assert.equal(quote("it's"), "'it'\\''s'");
  assert.equal(quote("my notes.txt", true), '"my notes.txt"');
  assert.equal(quote('say "hi"', true), '"say ""hi"""');
  assert.equal(quote(""), "''");
});

test("textWindowIn: the editor or Compare open, or under F1 over it; nothing else", async () => {
  const { textWindowIn } = await pick("textWindowIn");
  const editor = { kind: "editor", back: null };
  const compare = { kind: "compare", back: null };
  assert.equal(textWindowIn(editor), editor);
  assert.equal(textWindowIn({ kind: "help", back: compare }), compare);
  assert.equal(textWindowIn({ kind: "help", back: { kind: "search", back: null } }), null);
  assert.equal(textWindowIn(null), null);
});

test("archive endings: the core's lists, the longest ending first", async () => {
  const { setArchiveEndings, isArchive, withEnding, takesPassword } = await pick("archive", "setArchiveEndings", "endingOf", "isArchive", "withEnding", "takesPassword");
  setArchiveEndings([[".tar.gz", ".tgz", ".tar", ".7z", ".zip"], [".7z", ".zip"]]);
  assert.ok(isArchive("A.TAR.GZ") && !isArchive("a.gz"));
  assert.equal(withEnding("b.tar.gz", ".zip"), "b.zip");
  assert.equal(withEnding("my.notes", ".zip"), "my.notes.zip");
  assert.ok(takesPassword("x.ZIP") && !takesPassword("x.tar"));
});

test("disk images: by name, .vhd and .img only once their content says so", async () => {
  const { setDiskEndings, diskName, diskSure } = await pick("endingOf", "disk", "setDiskEndings", "diskName", "diskSure");
  setDiskEndings([".dmg", ".iso", ".chm", ".cbr", ".vhd", ".img"]);
  assert.ok(diskName("Mac.DMG") && diskSure("Mac.DMG") && diskSure("a.cbr"));
  assert.ok(diskName("blink.vhd") && !diskSure("blink.vhd") && !diskSure("sd.IMG"));
  assert.ok(!diskName("notes.txt"));
});

test("old pictures: the core's endings, any case", async () => {
  const { setPictureEndings, isOldPicture } = await pick("OLD", "setPictureEndings", "isOldPicture");
  setPictureEndings(["tif", "iff", "psd"]);
  assert.ok(isOldPicture("Scan.TIF") && isOldPicture("boing.iff") && !isOldPicture("photo.jpg"));
  setPictureEndings(["pcx"]);
  assert.ok(!isOldPicture("a.tif"), "the list replaced");
});

test("keepsOne: a folder marked after files of another group takes that group's last copy", async () => {
  const { keepsOne } = await pick("taken", "keepsOne");
  const groups = [
    { items: [{ path: "/a" }, { path: "/b" }] },
    { items: [{ path: "/a/x" }, { path: "/b/x" }, { path: "/c/x" }] },
  ];
  assert.ok(keepsOne(groups, ["/c/x", "/a/x"], "/"), "b/x stays");
  assert.ok(!keepsOne(groups, ["/c/x", "/a/x", "/b"], "/"), "b took b/x along: no x left");
  assert.ok(!keepsOne(groups, ["/b", "/c/x", "/a/x"], "/"), "the other order too");
  assert.ok(keepsOne(groups, ["/b", "/c/x"], "/"), "a/x stays");
  assert.ok(!keepsOne(groups, ["/a", "/b"], "/"), "a folder group with every copy marked");
  assert.ok(keepsOne(groups, ["/bb"], "/"), "a sibling that starts the same takes nothing");
  assert.ok(!keepsOne([{ items: [{ path: "/" }, { path: "/x" }] }], ["/"], "/"), "the root takes everything");
  const win = [{ items: [{ path: "C:\\p\\x" }, { path: "D:\\x" }] }];
  assert.ok(keepsOne(win, ["C:\\p"], "\\"), "D:\\x stays");
  assert.ok(!keepsOne(win, ["C:\\p", "D:\\"], "\\"), "a drive takes its files");
  assert.ok(!keepsOne([{ items: [{ path: "C:/p/x" }, { path: "D:\\x" }] }], ["C:/p/", "D:\\x"], "\\"), "a folder written with / and a trailing one");
  assert.ok(keepsOne(win, ["C:\\pp", "D:\\x"], "\\"), "a sibling that starts the same");
});

test("inside: the folder itself and below it, not a sibling that starts the same", async () => {
  const { inside } = await pick("inside");
  assert.ok(inside("/a/b", "/a/b", "/"));
  assert.ok(inside("/a/b/c", "/a/b", "/"));
  assert.ok(!inside("/a/bc", "/a/b", "/"));
  assert.ok(inside("/a", "/", "/"));
  assert.ok(inside("C:\\x\\y", "C:\\", "\\"));
  assert.ok(!inside("C:\\xy", "C:\\x", "\\"));
});

test("isModel: model files, and a Core ML package only as a folder", async () => {
  const { isModel } = await pick("isModel");
  assert.ok(isModel({ name: "net.onnx", is_dir: false }));
  assert.ok(isModel({ name: "Lander.TFLITE", is_dir: false }));
  assert.ok(isModel({ name: "Thrust.mlpackage", is_dir: true }));
  assert.ok(!isModel({ name: "Thrust.mlpackage", is_dir: false }));
  assert.ok(!isModel({ name: "weights.pt", is_dir: false }));
  // An HDF5 file is a model only when its bytes say so: Preview asks.
  assert.ok(!isModel({ name: "survey.h5", is_dir: false }));
  assert.ok(!isModel({ name: "onnx", is_dir: true }));
});

test("games files by their names", async () => {
  const { chessFormat } = await pick("chessFormat");
  assert.equal(chessFormat("Games.PGN.zst"), "pgn");
  assert.equal(chessFormat("Club.si4"), "pgn");
  assert.equal(chessFormat("Club.si5"), "pgn");
  assert.equal(chessFormat("mates.fen"), "epd");
  assert.equal(chessFormat("Shusaku.SGF"), "sgf");
  assert.equal(chessFormat("club.PDN"), "pdn");
  assert.equal(chessFormat("meijin.kifu"), "shogi");
  assert.equal(chessFormat("ryuo.CSA"), "shogi");
  assert.equal(chessFormat("club.pbn"), "pbn");
  assert.equal(chessFormat("club.MAT"), "mat");
  // A Polyglot book is known by its bytes, not its name.
  assert.equal(chessFormat("book.bin"), "");
});

test("without: one of two equal entries goes, the other stays", async () => {
  const { without } = await pick("without");
  assert.deepEqual(without(["/a", "/a", "/b"], 0), ["/a", "/b"]);
  assert.deepEqual(without(["*.log"], 0), []);
});

test("sameEntry: a new listing of an unchanged file is the same entry; any change is not", async () => {
  const { sameEntry } = await pick("sameEntry");
  const a = { name: "x.zip", path: "/d/x.zip", is_dir: false, size: 9, modified: 5, icon: { glyph: "z" } };
  assert.ok(sameEntry(a, { ...a, icon: { glyph: "z" } }) && sameEntry(null, null));
  assert.ok(!sameEntry(a, { ...a, icon: { glyph: "y" } }));
  assert.ok(!sameEntry(a, { ...a, size: 10 }) && !sameEntry(a, { ...a, modified: 6 }));
  assert.ok(!sameEntry(a, { ...a, online: true }) && !sameEntry(a, null) && !sameEntry(undefined, a));
});

test("looksLikeDhtml: a DhtmlXQ xiangqi game by its name and first bytes", async () => {
  const { looksLikeDhtml } = await pick("looksLikeDhtml");
  assert.ok(looksLikeDhtml("0001-对兵互进右马局", "﻿[DhtmlXQ]\n[DhtmlXQ_ver]x"));
  assert.ok(looksLikeDhtml("game.che", "  [DhtmlXQ_title]") && looksLikeDhtml("g.TXT", "[dhtmlxq]"));
  assert.ok(!looksLikeDhtml("main.rs", "[DhtmlXQ]") && !looksLikeDhtml("README", "# [DhtmlXQ]"));
  assert.ok(looksLikeDhtml("001-1.古谱的启示", "[DhtmlXQ]") && looksLikeDhtml("002.Opening game", "[DhtmlXQ]") && looksLikeDhtml(".hidden", "[DhtmlXQ]"));
});

test("viewEnd: the move shown keeps its variations and the other moves from its position in view", async () => {
  const { viewEnd } = await pick("viewEnd");
  // 2.O-O Nc6 (2…a5 3.bxa5) 3.Bb2 a6 {Controls b5} (3…g6) 4.Rfd1 1-0
  const m = { t: "move" };
  const L = [m, m, { t: "open" }, m, m, { t: "close" }, m, m, { t: "comment" }, { t: "open" }, m, { t: "close" }, m, { t: "result" }];
  assert.equal(viewEnd(L, 0), 5, "on 2.O-O: 2…Nc6 and its variation 2…a5, not 3.Bb2");
  assert.equal(viewEnd(L, 1), 6, "on 2…Nc6: its variation and 3.Bb2");
  assert.equal(viewEnd(L, 6), 11, "on 3.Bb2: 3…a6, its comment and its variation");
  assert.equal(viewEnd(L, 3), 5, "in a variation: up to its end");
  assert.equal(viewEnd(L, 12), 12, "the last move");
});

test("keyOwner: Esc in a game's list or board gives the keys back to the panels", async () => {
  const { keyOwner } = await pick("keyOwner");
  const inView = { closest: (s) => (s.includes(".chess-keys") ? {} : null) };
  const outside = { closest: () => null };
  // The game list in the preview pane kept every key but F1-F12: arrows and Esc did nothing
  // there with one game, and the panels never got them back.
  assert.equal(keyOwner(inView, "Down"), "view");
  assert.equal(keyOwner(inView, "Esc"), "panels");
  assert.equal(keyOwner(inView, "F3"), "theirs");
  assert.equal(keyOwner(outside, "Down"), "theirs");
  assert.equal(keyOwner(undefined, "Esc"), "theirs");
  const inBlocks = { closest: (s) => (s.includes(".block-keys") ? {} : null) };
  assert.equal(keyOwner(inBlocks, "Left"), "view", "a preview drawn in blocks keeps its keys");
  assert.equal(keyOwner(inBlocks, "Shift+F10"), "theirs", "the action menu opens from a view");
  assert.equal(keyOwner(inView, "Menu"), "theirs");
});

test("browseKey: an engine line stepped through, back to the game, played", async () => {
  const { browseKey } = await pick("browseKey");
  const b = { k: 1, steps: ["c5", "Nf3", "d6"], at: 1 };
  assert.deepEqual(browseKey(b, "ArrowRight"), { browse: { ...b, at: 2 }, used: true });
  assert.equal(browseKey({ ...b, at: 3 }, "ArrowRight").browse.at, 3, "→ stops at its last move");
  assert.equal(browseKey({ ...b, at: 3 }, "ArrowLeft").browse.at, 2);
  assert.deepEqual(browseKey(b, "ArrowLeft"), { browse: null, used: true }, "← on its first move: the game");
  assert.deepEqual(browseKey({ ...b, at: 2 }, "Escape"), { browse: null, used: true });
  assert.deepEqual(browseKey(b, "Enter"), { browse: b, used: "play" });
  // The board's own: kept for flip, notation and another line; ended for the rest.
  assert.deepEqual(browseKey(b, "f"), { browse: b, used: false });
  assert.deepEqual(browseKey(b, "3"), { browse: b, used: false });
  assert.deepEqual(browseKey(b, "Home"), { browse: null, used: false });
  assert.deepEqual(browseKey(b, "b"), { browse: null, used: false });
});

test("keysToBoard: a button clicked in a game's view gives the arrows back to the board", async () => {
  const { keysToBoard } = await pick("keysToBoard");
  const button = { closest: (s) => (s === "button" ? {} : null) };
  const square = { closest: () => null };
  // Engine, Analyse game, Flip, a move: clicked, the focus stayed on the button and ← → were dead.
  assert.equal(keysToBoard(button, 1), true);
  // Enter or Space on a focused button: it stays focused, Tab goes on from there.
  assert.equal(keysToBoard(button, 0), false);
  assert.equal(keysToBoard(square, 1), false);
  assert.equal(keysToBoard(undefined, 1), false);
  // A button that asks for a text keeps the keys for its field.
  const prompt = { closest: (s) => (s === "button" || s === "[data-prompt]" ? {} : null) };
  assert.equal(keysToBoard(prompt, 1), false);
});

test("isLogName: logs by their name, as logs::is_log_name has them", async () => {
  const { isLogName } = await pick("isLogName");
  for (const name of ["app.log", "app.log.3", "syslog", "syslog.1", "events.jsonl", "ACCESS_LOG", "messages", "auth.log.2"]) assert.ok(isLogName(name), name);
  for (const name of ["catalog.txt", "logbook.md", "blog", "messages.txt"]) assert.ok(!isLogName(name), name);
  // The same names in the core (crates/coxswain-core/src/logs.rs), so both apps call the same files logs.
  const core = readFileSync(new URL("../../crates/coxswain-core/src/logs.rs", import.meta.url), "utf8");
  const rust = /Regex::new\(r"\(\?i\)(.*?)"\)\.unwrap\(\)/.exec(core.slice(core.indexOf("pub fn is_log_name")))[1];
  assert.equal(isLogName.toString().match(/return \/(.*)\/i\.test/)[1], rust);
});

test("fkeyAction: pick mode greys out the F-keys of refused actions", async () => {
  const { fkeyAction } = await pick("fkeyAction");
  assert.equal(fkeyAction("copy", { filter: [] }, ["copy", "move"]), undefined);
  assert.equal(fkeyAction("copy", null, ["copy"]), "copy");
  assert.equal(fkeyAction("help", { filter: [] }, ["copy"]), "help");
  assert.equal(fkeyAction(undefined, null, []), undefined);
});

test("the columns view's other folders are watched with the tab's, and only those it lists", async () => {
  const { watchList } = await pick("watchList");
  const git = (t) => (t.git ? [`${t.git}/.git`] : []);
  const tab = { dir: "/p/a", columns: ["/", "/p", "/p/a/new"], git: "/p" };
  assert.deepEqual(watchList([tab, { dir: "/q", columns: [] }], git, ["/bin"]), ["/p/a", "/", "/p", "/p/a/new", "/p/.git", "/q", "/bin"]);
  // The cursor moved on to a file: the peek column, and so its watch, is gone.
  tab.columns = ["/", "/p"];
  assert.ok(!watchList([tab], git, []).includes("/p/a/new"));
});

test("applyTheme: the icon fonts in order, the user's own first and the one the app carries last", async () => {
  const { applyTheme } = await pick("rgb", "lin", "lum", "contrast", "mix", "isHex", "alertFg", "applyTheme");
  const set = new Map();
  const root = { dataset: {}, toggleAttribute() {}, style: { setProperty: (k, v) => set.set(k, v), removeProperty() {} } };
  globalThis.document = { documentElement: root };
  try {
    applyTheme({}, { icon_font: "'Hack Nerd Font', monospace" });
    assert.equal(set.get("--icon-font"), `'Hack Nerd Font', monospace, "Coxswain Nerd Symbols"`);
    applyTheme({}, { icon_font: "" });
    assert.equal(set.get("--icon-font"), '"Coxswain Nerd Symbols"');
  } finally {
    delete globalThis.document;
  }
});

test("inTurn starts a call only once the one before it has ended, also when that failed", async () => {
  const { inTurn } = await pick("inTurn");
  const log = [];
  const ends = [];
  const save = inTurn((n) => {
    log.push(`start ${n}`);
    return new Promise((ok, no) => ends.push({ ok, no }));
  });
  const [one, two, three] = [save(1), save(2), save(3)];
  await new Promise(setImmediate);
  assert.deepEqual(log, ["start 1"]);
  ends[0].no(new Error("held"));
  await assert.rejects(one, /held/);
  await new Promise(setImmediate);
  assert.deepEqual(log, ["start 1", "start 2"]);
  ends[1].ok("b");
  assert.equal(await two, "b");
  await new Promise(setImmediate);
  ends[2].ok("c");
  assert.equal(await three, "c");
  assert.deepEqual(log, ["start 1", "start 2", "start 3"]);
});

test("ageStyle: the accent fading with age, letters readable on every chip, a theme's own colours win", async () => {
  const { ageStyle, contrast } = await pick("H", "D", "rgb", "lin", "lum", "contrast", "mix", "isHex", "ageStyle");
  const now = Date.now() / 1000;
  const bgOf = (css) => css.match(/background:(#[0-9a-f]{6})/)[1];
  const fgOf = (css) => css.match(/color:(#[0-9a-f]{6})/)[1];
  const nord = { panel: { fg: "#d8dee9", bg: "#2e3440" }, accent: { fg: "#2e3440", bg: "#88c0d0" } };
  assert.equal(bgOf(ageStyle(now - 60, nord)), "#88c0d0", "new is the accent");
  assert.notEqual(bgOf(ageStyle(now - 400 * 86400, nord)), "#88c0d0", "old has faded");
  assert.equal(ageStyle(0, nord), "");
  assert.equal(ageStyle(now, {}), "");
  // An accent that is the panel's own colour (the file managers' blue) gives its text colour.
  const nc = { panel: { fg: "#55ffff", bg: "#0000aa" }, accent: { fg: "#ffff55", bg: "#0000aa" } };
  assert.equal(bgOf(ageStyle(now - 60, nc)), "#ffff55");
  // The theme's own colours.
  const own = { ...nord, age_new: { bg: "#ff0000" }, age_old: { bg: "#0000ff" } };
  assert.equal(bgOf(ageStyle(now - 60, own)), "#ff0000");
  assert.equal(bgOf(ageStyle(now - 4000 * 86400, own)), "#0000ff");
  // Black or white letters: at least 4.5 : 1 on whatever colour the chip has.
  for (let r = 0; r < 256; r += 51) for (let g = 0; g < 256; g += 51) for (let b = 0; b < 256; b += 51)
    for (const days of [0.01, 1, 20, 400]) {
      const hex = "#" + [r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("");
      const css = ageStyle(now - days * 86400, { panel: { bg: "#202020" }, accent: { bg: hex } });
      assert.ok(contrast(bgOf(css), fgOf(css)) >= 4.5, css);
    }
});

test("alertFg: a red that reads on any background a theme may have, and its plain one where it can", async () => {
  const { alertFg, contrast } = await pick("rgb", "lin", "lum", "contrast", "mix", "isHex", "alertFg");
  assert.equal(alertFg("#ffffff"), "#dc1e1e");
  for (let r = 0; r < 256; r += 17) for (let g = 0; g < 256; g += 17) for (let b = 0; b < 256; b += 17) {
    const bg = "#" + [r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("");
    assert.ok(contrast(alertFg(bg), bg) >= 4.5, bg);
  }
});

test("a name that is no text stays marked in every path cut from one that goes through it", async () => {
  const { isOdd, parent, crumbs, basename } = await pick("isOdd", "basename", "parent", "crumbs");
  const odd = "/d/a\uFFFDb\0";
  assert.equal(parent(`${odd}/in/x.txt`), `${odd}/in`);
  assert.equal(parent(`${odd}/in`), odd);
  assert.ok(isOdd(parent(`${odd}/in`)) && isOdd(basename(odd)));
  assert.equal(parent(odd), "/d", "the folder it is in is the very one");
  assert.ok(!isOdd("/d/a\uFFFDb") && !isOdd(undefined) && !isOdd(0) && !isOdd(7));
  assert.deepEqual(crumbs(`${odd}/in`, "/home/me").map((c) => isOdd(c.path)), [false, false, true, true]);
});

test("a change of the vectors' model is made at once only when it costs nothing", async () => {
  const { vectorsQuestion } = await pick("vectorsAsked", "vectorsQuestion");
  let made = 0;
  const said = [];
  const go = () => made++;
  const show = (q) => said.push(q.why);
  await vectorsQuestion({}, go, show, async () => null);
  assert.deepEqual([made, said], [1, []]);
  await vectorsQuestion({ meaning_model: "b" }, go, show, async (what, args) => ({ why: `${what} ${args.changes.meaning_model}`, again: true }));
  assert.deepEqual([made, said], [1, ["meaning_change b"]], "asked, not made");
  await assert.rejects(vectorsQuestion({}, go, show, async () => { throw new Error("no"); }));
  assert.equal(made, 1, "not made when the cost could not be asked for");
  // An answer that comes after a newer choice neither saves nor asks.
  let late;
  const older = vectorsQuestion({}, go, show, () => new Promise((done) => (late = done)));
  await vectorsQuestion({}, go, show, async () => ({ why: "newer", again: false }));
  late(null);
  await older;
  assert.deepEqual([made, said.at(-1)], [1, "newer"]);
});

test("the setup guide asks before it changes the vectors' model, with search by meaning off too", () => {
  const guide = readFileSync(new URL("./SetupSearch.svelte", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  for (const name of ["useEmbed", "useBuiltin"]) {
    const body = guide.split(`function ${name}()`)[1].split("\n  }\n")[0];
    assert.match(body, /return choose\(/, name);
    assert.doesNotMatch(body, /s\.search_meaning/, name);
  }
});

test("turning search by meaning on asks where the files' text goes, on every page that can", () => {
  const read = (name) => readFileSync(new URL(`./${name}.svelte`, import.meta.url), "utf8");
  const pages = { Settings: read("Settings"), SetupSearch: read("SetupSearch"), Guide: read("Guide") };
  for (const [name, page] of Object.entries(pages)) {
    assert.match(page, /vectorsQuestion\(/, name);
    assert.doesNotMatch(page, /(?:save|set)\(\{ search_text: true(?:, search_meaning| \}\)\})/, name);
    assert.match(page, /vectorsChange\.again \? "settings\.meaning_change_go" : "common\.apply"/, `${name}: nothing is said to be read again when nothing is`);
  }
  assert.match(pages.Settings, /askVectors\(changes, "level"/);
  assert.match(read("Dialogs"), /if \(!poor\.button \|\| !poor\.ask\) return/, "a better model for the vectors is asked about in Settings");
});

test("deleting a model in use sends what the page said follows", () => {
  const page = readFileSync(new URL("./Settings.svelte", import.meta.url), "utf8");
  // The command refuses to delete it otherwise (`Entry::ask_first`).
  const calls = page.match(/invoke\("models_action", \{[^}]*\}/g);
  assert.equal(calls.length, 3);
  for (const c of calls) assert.match(c, /said: (e\.instead|d\.cost|shown\?\.instead)/);
  // Delete the model under Meaning: the first click shows what follows.
  assert.match(page, /if \(e\?\.instead && !shown\) return/);
  assert.match(page, /\{#if meaningGoes\}<p role="alert">.*meaningGoes\.instead/);
  assert.doesNotMatch(page, /set\("meaning_url"/, "another server is asked about too: the files' text goes there");
  assert.match(page, /\{#if deleting === e\.id\}<p role="alert">.*e\.instead/, "and shows it before the second click");
});

test("only the newest ask's answer is taken, whatever order they come in", async () => {
  const { newestOnly } = await pick("newestOnly");
  const ask = newestOnly();
  const got = [];
  const later = () => {
    let done;
    const p = new Promise((ok, bad) => (done = { ok, bad }));
    return [p, done];
  };
  const take = (p) => ask(p, (v) => got.push(v), (e) => got.push(`error ${e}`));
  const [a, aDone] = later();
  const [b, bDone] = later();
  const [c, cDone] = later();
  const all = [take(a), take(b), take(c)];
  cDone.ok("untrusted");
  await all[2];
  aDone.ok("trusted");
  bDone.bad("late");
  await Promise.all(all);
  assert.deepEqual(got, ["untrusted"]);
});

test("a list taller than WebKit lays out is scrolled to its very end", async () => {
  const { scrollBox } = await pick("MOST_PIXELS", "scrollBox");
  assert.deepEqual(scrollBox(2000, 400), { box: 2000, scale: 1 });
  assert.deepEqual(scrollBox(100, 400), { box: 100, scale: 1 });
  const full = 125e6 * 20;
  const { box, scale } = scrollBox(full, 400);
  assert.ok(box < 2 ** 25);
  assert.ok(Math.abs((box - 400) * scale - (full - 400)) < 1, "the last pixel scrolled to is the list's last");
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { chunksFor, CHUNK, keyAct, goLine, leftToButtons, nextSort, buttonFor, tintClass, isWeb, webLink, symbol, boardOf, cardWords, markClasses, treeList, hexLines, unbase64, htmlLines, userRange, keepNear, PAGES_KEPT, dropTiles, store, rowOf, pickStart, wakes, GESTURE, meant, serial, lineLink, linksOf, widen, COLUMN_MOST, textWidth, columnFlex, wheelColumns, WHEEL_COLUMN, WHEEL_PAUSE, childKeys, rowList, nearRows, keepNearRows, SCREENS_KEPT } from "./blocks.js";
import { readFileSync } from "node:fs";

test("the links of an answer, each once, in their order", () => {
  const s = (href) => ({ k: "text", text: "x", href });
  const blocks = [
    { k: "para", spans: [{ k: "text", text: "a" }, s("https://a/"), s("https://b/")] },
    { k: "code", lang: "", text: "https://no/" },
    { k: "list", start: null, items: [[{ k: "quote", blocks: [{ k: "head", level: 1, spans: [s("https://c/"), s("https://a/")] }] }]] },
    { k: "table", rows: [[[s("https://d/")]]] },
  ];
  assert.deepEqual(linksOf(blocks), ["https://a/", "https://b/", "https://c/", "https://d/"]);
  assert.deepEqual(linksOf([]), []);
});

test("only the chunks around the screen are fetched, once", () => {
  assert.deepEqual(chunksFor(0, 30, 1_000_000, new Map()), [[0, CHUNK]]);
  const far = chunksFor(500_000, 500_030, 1_000_000, new Map());
  assert.ok(far.length <= 2 && far.every(([a]) => a >= 499_800 && a <= 500_200), JSON.stringify(far));
  assert.deepEqual(chunksFor(0, 30, 1_000_000, new Map([[0, CHUNK]])), []);
  assert.deepEqual(chunksFor(0, 10, 50, new Map()), [[0, 50]], "not past the count");
  assert.deepEqual(chunksFor(0, 10, 5000, new Map([[0, 37]])), [[0, CHUNK]], "a list that grew is asked again");
});

test("keys follow the focused block, as in the terminal app", () => {
  assert.deepEqual(keyAct("grid", "Left"), { move: [-1, 0] });
  // A board that steps walks the game; ↑ ↓ go to another variation.
  assert.deepEqual(keyAct("grid", "Left", true), { step: { by: -1 } });
  assert.deepEqual(keyAct("grid", "Down", true), { step: { aside: 1 } });
  assert.deepEqual(keyAct("grid", "End", true), { step: "last" });
  assert.deepEqual(keyAct("tree", "Down"), { move: [0, 1] });
  assert.deepEqual(keyAct("tree", "Right"), { open: true });
  assert.deepEqual(keyAct("table", "Right"), { column: 1 });
  assert.deepEqual(keyAct("timeline", "PageDown"), { step: { by: 10 } });
  assert.deepEqual(keyAct("pager", "PageDown"), { step: { by: 1 } });
  assert.equal(keyAct("table", "s"), "sort");
  assert.equal(keyAct("text", "/"), "filter");
  // Every key a text block takes (`preview_keys::taken_by`) does something there (#1576).
  for (const k of ["g", "l", "w", "p", "/", "n", "Shift+N"]) assert.ok(keyAct("text", k), k);
  assert.equal(keyAct("text", "g"), "goto");
  assert.equal(keyAct("text", "l"), "numbers");
  assert.equal(keyAct("text", "p"), "pager");
  assert.equal(keyAct("table", "g"), null);
  // G's line: within the text, past its end the last, not yet while it is still read.
  assert.equal(goLine("5", { n: 10, exact: true }), 4);
  assert.equal(goLine("0", { n: 10, exact: true }), 0);
  assert.equal(goLine("99", { n: 10, exact: true }), 9);
  assert.equal(goLine("99", { n: 10, exact: false }), "later");
  assert.equal(goLine("5", undefined), "later");
  assert.equal(goLine("five", { n: 10, exact: true }), "no");
  assert.equal(goLine("", { n: 10, exact: true }), "no");
  assert.equal(goLine("3", { n: 0, exact: true }), null);
  assert.deepEqual(keyAct("table", "Shift+N"), { hit: -1 });
  assert.deepEqual(keyAct("fields", "Tab"), { focus: 1 });
  assert.equal(keyAct("fields", "Down"), null);
  assert.deepEqual(nextSort(null, 3), [0, false]);
  assert.deepEqual(nextSort([0, false], 3), [0, true]);
  assert.deepEqual(nextSort([2, true], 3), [0, false]);
  const view = { blocks: [null, { type: "buttons", buttons: [{ id: "a", key: "m", enabled: false }, { id: "b", key: "m", enabled: true }] }] };
  assert.equal(buttonFor(view, "m").id, "b");
  assert.equal(buttonFor(view, "x"), null);
  // A board leaves s to a button; a table that sorts keeps it; f is never a block's.
  const scoped = ["s", "/", "n", "PageDown"];
  assert.ok(leftToButtons({ type: "grid", free: scoped }, "s", scoped));
  assert.ok(!leftToButtons({ type: "table", free: ["/", "n"] }, "s", scoped));
  assert.ok(!leftToButtons({ type: "grid", free: scoped }, "f", scoped));
});

test("a web link shows its ASCII host and opens just what is shown", () => {
  assert.deepEqual(webLink("https://example.org/a?b#c"), { href: "https://example.org/a?b#c", host: "example.org" });
  // Cyrillic a in the host: shown as punycode.
  assert.deepEqual(webLink("https://аpple.com/"), { href: "https://xn--pple-43d.com/", host: "xn--pple-43d.com" });
  // A right-to-left override, a zero-width space and a space after the host: percent-encoded.
  const bidi = webLink("https://example.org/‮gnp.exe​ x");
  assert.equal(bidi.href, "https://example.org/%E2%80%AEgnp.exe%E2%80%8B%20x");
  assert.equal(bidi.host, "example.org");
  assert.equal(webLink("https://example.org/?q=‮#‮").href, "https://example.org/?q=%E2%80%AE#%E2%80%AE");
  assert.ok([...webLink("https://example.org/é\t\u0000").href].every((c) => c > " " && c < "\x7f"));
  // A bidi mark in the host is no host at all.
  assert.equal(webLink("https://exa‮mple.org/"), null);
  // A user name before the host hides where it goes.
  assert.equal(webLink("https://bank.example@evil.example/"), null);
  assert.equal(webLink("https://bank.example:pw@evil.example/"), null);
  for (const l of ["javascript:alert(1)", "data:text/html,<script>alert(1)</script>", "file:///etc/passwd", "ftp://example.org/", "#chapter-2", "https://a b", "https://", "not a url", "mailto:"])
    assert.equal(webLink(l), null, l);
  assert.equal(webLink("https://accounts.example." + "a".repeat(60) + "." + "b".repeat(60) + "." + "c".repeat(60) + "." + "d".repeat(60) + ".evil.example/"), null, "a host over 253");
  assert.equal(webLink("https://accounts.example." + "a".repeat(64) + ".evil.example/"), null, "a label over 63");
  assert.equal(webLink("https://" + "a".repeat(60) + "." + "b".repeat(3000) + ".example/"), null, "a very long host");
  assert.equal(webLink("https://example.org/" + "x".repeat(3000)), null, "a very long address");
  assert.ok(webLink("https://example.org/" + "x".repeat(2000)));
  // A mail address: its recipients stand for the host, a bidi mark encoded.
  assert.deepEqual(webLink("mailto:crew@example.org?subject=Hi"), { href: "mailto:crew@example.org?subject=Hi", host: "crew@example.org" });
  assert.deepEqual(webLink("mailto:a@example.org,b@example.org?Subject=x&body=y%0D%0Az").host, "a@example.org,b@example.org");
  for (const l of [
    "mailto:gro.elpmaxe@‮bank",
    "mailto:good@bank.example?to=evil@x.org",
    "mailto:good@bank.example?cc=c@x.org",
    "mailto:good@bank.example?bcc=d@x.org",
    "mailto:good@bank.example?attach=/etc/passwd",
    "mailto:good@bank.example%2Cevil@x.org",
    "mailto:a@b.org#frag",
    "mailto:a@b.org?subject=x?cc=evil@c.org",
    "mailto:a@b.org?subject=x?&bcc=evil@c.org",
    "mailto:a@b.org?subject=x&bcc=evil@c.org",
    "mailto:a@b.org??bcc=evil@c.org",
    "mailto:a@b.org?subject=x%0D%0ABcc:%20evil@c.org",
    "mailto:a@b.org?subject=x;cc=evil@c.org",
    "mailto:a@b.org?subject=x%26cc=evil@c.org",
    "mailto:a@b.org?body=x%26attach=/etc/passwd",
    "mailto:a@b.org?subject=x%2526cc=evil@c.org",
    "mailto:a@b.org?subject=x%250Abcc:evil@c.org",
    "mailto:a@b.org?body=x%00y",
    "mailto:a@b.org?subject=x%0B%0CBcc:e@c.org",
    "mailto:a@b.org?subject=x%C2%85Bcc:e@c.org",
    "mailto:a@b.org?subject=x%E2%80%A8Bcc:e@c.org",
    "mailto:a@b.org?subject=x%C0%8ABcc:e@c.org",
    "mailto:a@b.org?subject=x#",
    "mailto:--help",
    "mailto:\\\\host\\share",
    "mailto:a@b.org," + "x".repeat(300) + "@evil.org",
  ])
    assert.equal(webLink(l), null, l);
});

test("only web addresses open in the browser; symbols and marks", () => {
  assert.ok(isWeb("https://example.org/a?b") && isWeb("mailto:crew@example.org"));
  assert.ok(!isWeb("javascript:alert(1)") && !isWeb("file:///etc/passwd") && !isWeb("#chapter-2"));
  assert.deepEqual(symbol("chess:wN"), { text: "♘", cls: "piece", src: "vendor/chess-pieces/wN.svg" });
  assert.deepEqual(symbol("go:b").text, "●");
  assert.deepEqual(symbol("text:17"), { text: "17", cls: "code" });
  assert.deepEqual(symbol("hive:wQ"), { text: "wQ", cls: "code" }, "a family not known: its code");
  assert.deepEqual(symbol("Time: 10:30"), { text: "Time: 10:30", cls: "" }, "plain text with a colon stays whole");
  assert.equal(symbol("text:♠AK ♥QJ").text, "♠AK ♥QJ", "a text cell whole, spaces and all");
  assert.equal(symbol("text:").text, "");
});

test("the games' pieces are the app's own pictures, only for codes it knows", () => {
  assert.equal(symbol("chess:bP").src, "vendor/chess-pieces/bP.svg");
  assert.equal(symbol("draughts:wK").src, "vendor/game-pieces/draughts-wk.svg");
  assert.equal(symbol("draughts:bM").src, "vendor/game-pieces/draughts-bm.svg");
  assert.deepEqual(symbol("shogi:K"), { text: "K", cls: "piece", src: "vendor/game-pieces/shogi-K.svg", turn: false, tip: "玉" });
  assert.deepEqual(symbol("shogi:k"), { text: "k", cls: "piece", src: "vendor/game-pieces/shogi-K.svg", turn: true, tip: "王" });
  assert.deepEqual(symbol("shogi:+r"), { text: "+r", cls: "piece", src: "vendor/game-pieces/shogi-pR.svg", turn: true, tip: "龍" });
  assert.equal(symbol("shogi:+P").tip, "と");
  assert.equal(symbol("shogi:+G").src, "vendor/game-pieces/shogi-G.svg", "gold does not promote");
  assert.deepEqual(symbol("xiangqi:rK"), { text: "rK", cls: "piece", src: "vendor/game-pieces/xiangqi-rk.svg", tip: "帥" });
  assert.equal(symbol("xiangqi:bC").tip, "砲");
  // Anything outside the codes stays text: no path a plugin chooses.
  for (const s of ["chess:wX", "chess:w../../x", "draughts:wQ", "shogi:Kk", "shogi:++R", "xiangqi:rk", "xiangqi:gK"]) {
    assert.equal(symbol(s).src, undefined, s);
    assert.equal(symbol(s).cls, "code", s);
  }
  assert.equal(boardOf([["", 0, null], ["text:12", 0, null], ["draughts:wM", 0, null]]), "draughts");
  assert.equal(boardOf([["xiangqi:bK", 0, null]]), "xiangqi");
  assert.equal(boardOf([["text:♠A", 0, null], ["", 0, null]]), "cards");
  assert.equal(boardOf([["go:b", 0, null]]), "go");
  assert.equal(boardOf([["text:13", 0, null], ["backgammon:w", 0, null]]), "backgammon");
  // A Go board with no stone yet is still a Go board: it is on points.
  assert.equal(boardOf([["", 0, null], ["go:+", 0, null]], true), "go");
  assert.equal(boardOf([["", 0, null]], true), "go");
  assert.equal(boardOf([["", 0, null]]), "cards");
  assert.deepEqual(cardWords("♠AKQ5 ♥1098 ♦– ♣432"), {
    words: [{ t: "♠AKQ5", red: false }, { t: "♥1098", red: true }, { t: "♦–", red: true }, { t: "♣432", red: false }],
    lines: true,
  });
  assert.deepEqual(cardWords("1♦"), { words: [{ t: "1♦", red: true }], lines: false });
  assert.deepEqual(cardWords("Pass").lines, false);
  assert.equal(markClasses(1 | 16), "selected hit");
  assert.equal(tintClass("green"), "tint-green");
  assert.equal(tintClass("purple\" onclick=x"), "", "only the four named tints");
});

test("a tree's open branches make one list, without walking its roots", () => {
  const kids = new Map([
    [null, new Map([[1, { id: "a", count: 2 }], [999_998, { id: "z", count: 1 }]])],
    ["a", new Map([[0, { id: "a0" }]])],
  ]);
  const get = (p) => kids.get(p) ?? new Map();
  const open = new Map([["a", 2]]);
  const l = treeList(1_000_000, open, get);
  assert.equal(l.length, 1_000_002);
  assert.deepEqual([l.at(1).node.id, l.at(1).depth], ["a", 0]);
  assert.deepEqual([l.at(2).node.id, l.at(2).depth, l.at(2).parent], ["a0", 1, "a"]);
  assert.deepEqual([l.at(3).parent, l.at(3).index, l.at(3).node], ["a", 1, undefined]);
  assert.deepEqual([l.at(4).parent, l.at(4).index], [null, 2]);
  assert.equal(l.at(1_000_000).node.id, "z");
  assert.ok(l.segs.length <= 3);
  // A child that repeats an open ancestor's id is drawn closed, not walked for ever.
  const loop = new Map([[null, new Map([[0, { id: "7", count: 1 }]])], ["7", new Map([[0, { id: "7", count: 1 }]])]]);
  const ll = treeList(1, new Map([["7", 1]]), (p) => loop.get(p) ?? new Map());
  assert.equal(ll.length, 2);
});

test("hex lines and base64", () => {
  const b = unbase64("AAEC/w==");
  assert.deepEqual([...b], [0, 1, 2, 255]);
  assert.deepEqual(hexLines(new TextEncoder().encode("AB\n"), 32), [["00000020", "41 42 0a", "AB."]]);
});

test("htmlLines: a span over several lines is closed and opened again on each", () => {
  const html = 'a <span class="c">/* one\ntwo */</span>\n<span class="k">fn</span> x';
  assert.deepEqual(htmlLines(html), ['a <span class="c">/* one</span>', '<span class="c">two */</span>', '<span class="k">fn</span> x']);
});

test("only a scroll to another range is the user's; the first draw and the same range are redraws", () => {
  assert.equal(userRange("", "0:30"), false);
  assert.equal(userRange("0:30", "0:30"), false);
  assert.equal(userRange("0:30", "10:40"), true);
});

test("a pager keeps only the pages around the one shown", () => {
  const pages = new Map();
  for (let i = 0; i < 1000; i++) {
    pages.set(i, { page: i });
    keepNear(pages, i);
  }
  assert.deepEqual([...pages.keys()], [997, 998, 999]);
  keepNear(pages, 998);
  assert.ok(pages.size <= 2 * PAGES_KEPT + 1);
  keepNear(pages, 10);
  assert.equal(pages.size, 0, "a jump far away drops them all");
});

test("tiles of another level are dropped and their blobs freed", () => {
  const s = store();
  s.items.set(0, ["a line"]);
  for (const k of ["tile 0/0/0", "tile 1/0/0", "tile 1/1/0"]) {
    s.items.set(k, `blob:${k}`);
    s.asked.set(k, 1);
  }
  const freed = [];
  dropTiles(s, new Set(["tile 1/0/0", "tile 1/1/0"]), (u) => freed.push(u));
  assert.deepEqual(freed, ["blob:tile 0/0/0"]);
  assert.deepEqual([...s.items.keys()], [0, "tile 1/0/0", "tile 1/1/0"]);
  assert.equal(s.asked.has("tile 0/0/0"), false, "asked again when shown again");
  dropTiles(s, new Set(), (u) => freed.push(u));
  assert.equal(freed.length, 3);
  assert.deepEqual([...s.items.keys()], [0], "rows stay");
});

test("a tree's node is found by its parent and index once its branch is open (#1358)", () => {
  const kids = new Map([[null, new Map([[0, { id: 10 }], [1, { id: 11 }]])], [10, new Map([[0, { id: 20 }]])]]);
  const t = treeList(2, new Map([[10, 1]]), (p) => kids.get(p) ?? new Map());
  assert.equal(rowOf(t, null, 1), 2);
  assert.equal(rowOf(t, 10, 0), 1);
  assert.equal(rowOf(t, 11, 0), -1);
});

test("a second file asked for starts as the other pane's file, never a folder or the file itself", () => {
  assert.equal(pickStart({ path: "/a/old.cdx.json", is_dir: false }, "/b/new.cdx.json"), "/a/old.cdx.json");
  assert.equal(pickStart({ path: "/a", is_dir: true }, "/b/new.cdx.json"), "");
  assert.equal(pickStart({ path: "/b/new.cdx.json", is_dir: false }, "/b/new.cdx.json"), "");
  assert.equal(pickStart(null, "/b/new.cdx.json"), "");
});

test("a new file from a file inside an archive is saved where the user chose", async () => {
  const { whereChoices, placeFor } = await import("./blocks.js");
  const rw = { archive: "games.zip", writable: true };
  const ro = { archive: "games.7z", writable: false };
  assert.deepEqual(whereChoices(null), []);
  assert.deepEqual(whereChoices(rw), ["beside", "folder", "inside"]);
  assert.deepEqual(whereChoices(ro), ["beside", "folder"], "inside hidden when it cannot be written");
  assert.equal(placeFor(null, "inside", ""), null, "a file on the disk: no place");
  assert.equal(placeFor(rw, "beside", ""), "beside");
  assert.deepEqual(placeFor(rw, "folder", "~/games"), { folder: "~/games" });
  assert.equal(placeFor(rw, "inside", ""), "inside");
  assert.equal(placeFor(ro, "inside", ""), "beside", "never inside an archive that cannot be written");
});

test("a redraw wakes an idle session only right after the user did something", () => {
  assert.equal(wakes(true, "stopped", Infinity), false, "a view redrawing by itself stays asleep");
  assert.equal(wakes(true, "stopped", GESTURE), false, "nor with a gesture saved up (#1512)");
  assert.equal(wakes(true, "stopped", 10), true);
  assert.equal(wakes(false, "stopped", 10), false, "the user's own fetch needs no waking");
  assert.equal(wakes(true, "stale", 10), false);
});

test("Save is not for the second click of a double click", () => {
  assert.equal(meant(1), true, "a click, or a screen reader's with no press");
  assert.equal(meant(0), true, "Enter or Space");
  assert.equal(meant(2), false, "the second click on the button that opened the compare");
});

test("a session's events are answered in the order they were sent (#1454)", async () => {
  const inOrder = serial();
  const seen = [];
  const wait = (ms, v) => new Promise((ok) => setTimeout(() => (seen.push(`ran ${v}`), ok(v)), ms));
  // The first is slow: the second still starts only after it, and each answer is its own.
  const a = inOrder(() => wait(30, "a"));
  const b = inOrder(() => wait(0, "b"));
  const failed = inOrder(() => Promise.reject(new Error("no")));
  const c = inOrder(() => wait(0, "c"));
  assert.equal(await a, "a");
  assert.equal(await b, "b");
  await assert.rejects(failed);
  assert.equal(await c, "c", "a failed event does not stop the next");
  assert.deepEqual(seen, ["ran a", "ran b", "ran c"]);
});

test("Enter on a text line follows its first link, as in the terminal app (#1463)", () => {
  assert.equal(lineLink([{ t: "see " }, { t: "here", l: "https://example.org" }, { t: "x", l: "b.md" }]), "https://example.org");
  assert.equal(lineLink([{ t: "no link" }]), undefined);
  assert.equal(lineLink({ html: "<b>x</b>" }), undefined);
  assert.equal(lineLink(undefined), undefined);
});

test("a table's columns: as wide as their content within a cap, never narrower again; ← → move by column (#1561)", () => {
  const cell = (t) => [{ t, r: "plain" }];
  let w = widen(null, ["id", "a long column name"], [[cell("1"), cell("x")]]);
  assert.deepEqual(w, [4, 20]);
  w = widen(w, ["id", "a long column name"], [[cell("123456"), cell("y".repeat(100))], null]);
  assert.deepEqual(w, [6, COLUMN_MOST]);
  // Shorter rows later leave the widths as they were.
  assert.deepEqual(widen(w, ["id", "a long column name"], [[cell("1"), cell("")]]), w);
  assert.deepEqual(keyAct("table", "Left"), { column: -1 });
  assert.deepEqual(keyAct("tree", "Right"), { open: true });
});

test("a table's widths count wide characters twice, as the terminal app does, and a column never outgrows the row", () => {
  assert.equal(textWidth("abc"), 3);
  assert.equal(textWidth("東京"), 4);
  assert.equal(textWidth("🚀x"), 3);
  assert.equal(textWidth("e\u0301"), 1);
  assert.deepEqual(widen(null, ["名前"], [[[{ t: "東京都", r: "plain" }]]]), [6]);
  assert.equal(columnFlex([10, 40], 0), "0 0 min(10ch, 100%)");
  assert.equal(columnFlex([10, 40], 1), "1 0 min(40ch, 100%)");
});

test("the wheel over a table: the dominant axis, a column a notch in any unit, a turn back or a pause starts again", () => {
  const ev = (o) => ({ deltaX: 0, deltaY: 0, deltaMode: 0, shiftKey: false, timeStamp: 1000, ...o });
  // Up and down are the rows'.
  assert.equal(wheelColumns(null, ev({ deltaY: 100 })), null);
  // Shift with a diagonal that is mostly vertical stays the rows'; Shift and a plain wheel go sideways.
  assert.equal(wheelColumns(null, ev({ shiftKey: true, deltaX: 5, deltaY: 100 })), null);
  assert.equal(wheelColumns(null, ev({ shiftKey: true, deltaY: WHEEL_COLUMN })).by, 1);
  // Lines (3 a notch) and pages: a column a notch.
  assert.equal(wheelColumns(null, ev({ deltaX: 3, deltaMode: 1 })).by, 1);
  assert.equal(wheelColumns(null, ev({ deltaX: -1, deltaMode: 2 })).by, -1);
  // Pixels: a mouse notch (about 100 to 120) is one column, not two or three.
  assert.equal(wheelColumns(null, ev({ deltaX: 120 })).by, 1);
  // A trackpad's small steps add up.
  let w = wheelColumns(null, ev({ deltaX: 60 }));
  assert.equal(w.by, 0);
  w = wheelColumns(w.carry, ev({ deltaX: 60, timeStamp: 1050 }));
  assert.equal(w.by, 1);
  // A turn the other way drops what was carried.
  w = wheelColumns({ px: 90, at: 1000 }, ev({ deltaX: -20, timeStamp: 1010 }));
  assert.deepEqual([w.by, w.carry.px], [0, -20]);
  // So does a pause.
  w = wheelColumns({ px: 90, at: 1000 }, ev({ deltaX: 20, timeStamp: 1000 + WHEEL_PAUSE + 1 }));
  assert.deepEqual([w.by, w.carry.px], [0, 20]);
});

test("text and bytes: ← → scroll long lines sideways, W wraps a text, as in the terminal app (#1571)", () => {
  assert.deepEqual(keyAct("text", "Right"), { side: 1 });
  assert.deepEqual(keyAct("bytes", "Left"), { side: -1 });
  assert.equal(keyAct("text", "w"), "wrap");
  assert.equal(keyAct("bytes", "w"), null);
  assert.equal(keyAct("table", "w"), null);
});

test("a game's steps list keeps its Block when a block appears before it (#1566)", () => {
  // At a step with a variation the game shows its branches: every block after them moves up
  // one place. Keyed by id, the moves list and the board stay the same Blocks (their focus,
  // so the arrow keys go on past that step, and their rows).
  const before = { blocks: [{ id: 1 }, { id: 7 }, { id: 9 }] };
  const after = { blocks: [{ id: 1 }, { id: 4 }, { id: 7 }, { id: 9 }] };
  const k0 = childKeys(before, [1, 2]);
  const k1 = childKeys(after, [2, 3]);
  assert.deepEqual(k0, k1);
  // A child with no id, or an id a sibling has, keeps a key of its own.
  assert.deepEqual(childKeys({ blocks: [{ id: 3 }, { id: 3 }, {}] }, [0, 1, 2]), [3, "@1", "@2"]);
});

test("a block drawn anew reads its own count, not the last drawing's (#1566)", () => {
  // The store outlives the Block that drew it: a new Block on it gets a list of its own.
  const s = {};
  const first = rowList(new WeakMap(), s, () => 12, (i) => i);
  const again = rowList(new WeakMap(), s, () => 19, (i) => i);
  assert.equal(first.length, 12);
  assert.equal(again.length, 19, "the steps list was blank or short: it read the first Block's count");
  assert.deepEqual(again.slice(17, 30), [17, 18]);
  // One Block, one list per store: a fetch that lands is no new list to Rows.
  const lists = new WeakMap();
  assert.equal(rowList(lists, s, () => 1, (i) => i), rowList(lists, s, () => 1, (i) => i));
});

test("the pieces the side to move can pick are marked, not only given a pointer (#1566)", () => {
  const css = readFileSync(new URL("./Block.svelte", import.meta.url), "utf8");
  const rule = css.match(/\.gcell\.pickable::before \{([^}]*)\}/);
  assert.ok(rule, "a board cell marked pickable draws a mark");
  assert.match(rule[1], /box-shadow: inset[^;]*var\(--accent-bg\)/, "a ring in the theme's accent");
  assert.equal(markClasses(1 << 5), "pickable");
});

// Scrolling through a million lines keeps a few screens of chunks, not every chunk passed; a
// chunk scrolled back to is asked again (#1823). Counted, as the page would fetch and keep them.
test("a block keeps the chunks near the rows drawn, not every chunk passed", () => {
  const s = store();
  const screen = 40;
  let asked = 0;
  let most = 0;
  const draw = (first) => {
    const last = first + screen;
    keepNearRows(s, first, last);
    for (const [a, z] of chunksFor(first, last, 1_000_000, s.asked)) {
      s.asked.set(a, z);
      asked++;
      for (let i = a; i < z; i++) s.items.set(i, [{ t: "line", r: "plain" }]);
    }
    most = Math.max(most, s.asked.size);
  };
  for (let first = 0; first < 1_000_000 - screen; first += screen) draw(first);
  const kept = Math.ceil((2 * Math.max(2 * CHUNK, screen * SCREENS_KEPT) + screen) / CHUNK) + 1;
  assert.ok(most <= kept, `${most} chunks kept at most, not ${kept}`);
  assert.ok(s.items.size <= kept * CHUNK, `${s.items.size} lines kept`);
  assert.equal(asked, 1_000_000 / CHUNK, "each chunk asked once on the way down");
  // Back at the top: its chunk was dropped, so it is asked again.
  assert.deepEqual(chunksFor(0, screen, 1_000_000, s.asked).slice(0, 1), [[0, CHUNK]]);
  // A tile or a tree's chunk (keyed by text) is not a row's: kept.
  s.asked.set("tile 0/0/0", 1);
  keepNearRows(s, 0, screen);
  assert.ok(s.asked.has("tile 0/0/0"));
  // The cursor's chunk stays, far as it is, for Enter on its row.
  s.asked.set(5 * CHUNK, 6 * CHUNK);
  keepNearRows(s, 900_000, 900_040, 5 * CHUNK + 3);
  assert.ok(s.asked.has(5 * CHUNK));
  assert.ok(nearRows(0, CHUNK, 100, 140) && !nearRows(0, CHUNK, 10_000, 10_040));
});

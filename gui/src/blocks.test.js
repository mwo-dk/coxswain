import { test } from "node:test";
import assert from "node:assert/strict";
import { chunksFor, CHUNK, keyAct, focusKind, buttonFor, isWeb, symbol, markClasses, treeList, hexLines, unbase64 } from "./blocks.js";

test("only the chunks around the screen are fetched, once", () => {
  assert.deepEqual(chunksFor(0, 30, 1_000_000, new Set()), [[0, CHUNK]]);
  const far = chunksFor(500_000, 500_030, 1_000_000, new Set());
  assert.ok(far.length <= 2 && far.every(([a]) => a >= 499_800 && a <= 500_200), JSON.stringify(far));
  assert.deepEqual(chunksFor(0, 30, 1_000_000, new Set([0])), []);
  assert.deepEqual(chunksFor(0, 10, 50, new Set()), [[0, 50]], "not past the count");
});

test("keys follow the focused block, as the session gave them", () => {
  const keys = { grid: { Left: { move: [-1, 0] } }, list: { Down: { move: [0, 1] } }, other: { Tab: { focus: 1 } } };
  assert.equal(focusKind("table"), "list");
  assert.deepEqual(keyAct(keys, "grid", "Left"), { move: [-1, 0] });
  assert.deepEqual(keyAct(keys, "tree", "Down"), { move: [0, 1] });
  assert.equal(keyAct(keys, "fields", "Down"), null);
  const view = { blocks: [null, { type: "buttons", buttons: [{ id: "a", key: "n", enabled: false }, { id: "b", key: "n", enabled: true }] }] };
  assert.equal(buttonFor(view, "n").id, "b");
  assert.equal(buttonFor(view, "m"), null);
});

test("only web addresses open in the browser; symbols and marks", () => {
  assert.ok(isWeb("https://example.org/a?b"));
  assert.ok(!isWeb("javascript:alert(1)") && !isWeb("file:///etc/passwd") && !isWeb("#chapter-2") && !isWeb("https://a b"));
  assert.deepEqual(symbol("chess:wN"), { text: "♘", cls: "piece w" });
  assert.deepEqual(symbol("go:b").text, "●");
  assert.deepEqual(symbol("text:17"), { text: "17", cls: "code" });
  assert.deepEqual(symbol("shogi:+R"), { text: "+R", cls: "code" }, "a family not known: its code");
  assert.equal(markClasses(1 | 16), "selected hit");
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
});

test("hex lines and base64", () => {
  const b = unbase64("AAEC/w==");
  assert.deepEqual([...b], [0, 1, 2, 255]);
  assert.deepEqual(hexLines(new TextEncoder().encode("AB\n"), 32), [["00000020", "41 42 0a", "AB."]]);
});

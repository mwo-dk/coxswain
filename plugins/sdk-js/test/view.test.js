// The helpers against the limits, in Node (the host's own check runs in coxswain-core's tests, on
// the JavaScript sample built with them). Also: the package is at Coxswain's version.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import * as L from "../src/limits.js";
import { button, clip, fields, link, note, rowOf, split, tabs, ViewBuilder } from "../src/view.js";

const bytes = (s) => new TextEncoder().encode(s).length;

test("clip cuts at a character, counting UTF-8 bytes", () => {
  assert.equal(clip("abc", 5), "abc");
  assert.equal(clip("aéb", 2), "a");
  assert.equal(clip("aéb", 3), "aé");
  assert.equal(clip("😀😀", 5), "😀");
  assert.equal(bytes(clip("é".repeat(100_000), L.MAX_SPAN)), L.MAX_SPAN);
});

test("a note keeps within 64 KiB and 256 lines", () => {
  assert.equal(note("x\n".repeat(100_000)).val.length, L.MAX_LIST);
  assert.equal(note("y".repeat(100_000)).val[0][0].text.length, L.MAX_SPAN);
});

test("a note splits lines as in every SDK", () => {
  const lines = (t) => note(t).val.map((l) => l[0].text);
  assert.deepEqual(lines(""), []);
  assert.deepEqual(lines("a\r\nb\n"), ["a", "b"]);
  assert.deepEqual(lines("a\n\n"), ["a", ""]);
  assert.deepEqual(lines("\n"), [""]);
  assert.deepEqual(lines("a\rb"), ["a\rb"]);
});

test("containers nest at most MAX_DEPTH deep", () => {
  const v = new ViewBuilder("t");
  let at = v.block(1, 0, split(true));
  for (let i = 0; i < L.MAX_DEPTH; i++) at = v.child(at, "", 10 + i, 0, split(true));
  assert.ok(at !== undefined);
  assert.equal(v.child(at, "", 99, 0, note("x")), undefined);
});

test("children are later and shares add up to 100", () => {
  const v = new ViewBuilder("t");
  const root = v.block(1, 0, split(true));
  for (let id = 2; id < 5; id++) v.child(root, "", id, 0, note("a"));
  const t = v.child(root, "", 5, 0, tabs());
  v.child(t, "First", 6, 0, note("b"));
  const view = v.finish();
  const s = view.blocks[0].block.val;
  assert.deepEqual([...s.children], [1, 2, 3, 4]);
  assert.equal(s.shares.reduce((a, b) => a + b, 0), 100);
  assert.deepEqual([[...view.blocks[4].block.val.children], view.blocks[4].block.val.labels], [[5], ["First"]]);
});

test("a child goes only under a container with room", () => {
  const v = new ViewBuilder("t");
  const root = v.block(1, 0, split(false));
  const n = v.child(root, "", 2, 0, note("a"));
  assert.equal(v.child(n, "", 3, 0, note("b")), undefined);
  for (let id = 4; id < 11; id++) v.child(root, "", id, 0, note("c"));
  assert.equal(v.child(root, "", 11, 0, note("d")), undefined);
  assert.equal(v.finish().blocks.length, 9);
});

test("a row has one cell a column", () => {
  assert.equal(rowOf(["a"], 3).length, 3);
  assert.equal(rowOf(["a", "b", "c"], 2).length, 2);
});

test("texts are cut to their limits; no button passes for the app's own", () => {
  assert.equal(button("i".repeat(5000), "label").id.length, L.MAX_NAME);
  assert.equal(link("x", "y".repeat(5000)).link.length, L.MAX_LINK);
  assert.equal(fields(Array.from({ length: 300 }, (_, i) => [String(i), "v"])).val.length, L.MAX_LIST);
  assert.throws(() => button("app:quit", "Quit"), RangeError);
  assert.throws(() => button("", "Nothing"), RangeError);
});

test("the package is at Coxswain's version, as the Rust SDK is", () => {
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  const cargo = readFileSync(new URL("../../sdk/Cargo.toml", import.meta.url), "utf8");
  assert.equal(pkg.version, cargo.match(/^version = "(.+)"$/m)[1]);
});

test("tabs take at most 256 children; one more is not added", () => {
  const v = new ViewBuilder("t");
  const root = v.block(1, 0, tabs());
  for (let i = 0; i < L.MAX_LIST; i++) assert.notEqual(v.child(root, "t", 10 + i, 0, note("a")), undefined);
  assert.equal(v.child(root, "t", 999, 0, note("a")), undefined);
});

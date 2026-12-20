// A feature tip gives way to all the status line says, a running copy first of all.
import test from "node:test";
import assert from "node:assert/strict";
import { roomForTip } from "./tips.js";
import { readFileSync } from "node:fs";

const idle = { cfg: {}, modal: null, status: "", cmd: "", quick: null, news: { notices: [] } };

test("a tip waits for work, dialogs, messages and typing", () => {
  assert.equal(roomForTip(idle), true);
  for (const busy of [
    { job: { done: 1 } }, { searchable: {} }, { media: {} }, { ebook: {} }, { work: {} }, { remote: {} }, { exporting: {} }, { viruses: {} },
    { modal: { kind: "help" } }, { status: "Copied" }, { cmd: "ls" }, { quick: "" }, { cfg: { pick: {} } },
    { news: { notices: [{ id: "error:x" }] } },
  ]) assert.equal(roomForTip({ ...idle, ...busy }), false, JSON.stringify(busy));
  assert.equal(roomForTip({ ...idle, news: { notices: [{ id: "cloud" }] } }), true);
});

test("every kind of work the status line shows is known to the tips", () => {
  const app = readFileSync(new URL("./App.svelte", import.meta.url), "utf8");
  const shown = [...app.matchAll(/\{#if ui\.(\w+)\}\s*\{@const \w+ = ui\.\1\}/g)].map((m) => m[1]);
  assert.ok(shown.length >= 7, shown.join());
  for (const w of shown) assert.equal(roomForTip({ ...idle, [w]: {} }), false, w);
});

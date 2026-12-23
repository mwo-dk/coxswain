// A virus scan that finds something marks the files (and folders holding one) in the panes. Tabs
// hold their rows as a Paged listing with no filter() and keep marks in the backend (#1671).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const src = readFileSync(new URL("./app.svelte.js", import.meta.url), "utf8").replaceAll("\r\n", "\n");
const at = src.indexOf("async function runViruses");
// Cut at the first "\n}\n" after the function: this breaks if runViruses changes its closing shape.
const body = src.slice(at, src.indexOf("\n}\n", at) + 2);
const make = new Function("ui", "t", "invoke", "visibleTabs", "pick", "mark", "failure", `${body}\nreturn runViruses;`);

test("a scan with a finding marks what holds it and opens the report", async () => {
  const found = [{ path: "/d/a/bad.exe" }];
  const entries = [
    { name: "a", path: "/d/a", is_dir: true },
    { name: "b", path: "/d/b", is_dir: true },
    { name: "bad.exe", path: "/d/bad.exe", is_dir: false },
  ];
  // As a tab is now: `items` is a Paged object without array methods.
  const tab = { items: { total: 3, rows: entries, at: (i) => entries[i] } };
  const marked = [];
  const ui = {};
  const invoke = async (cmd) => ({ viruses_run: { found }, viruses_facts: ["one found", [], null], viruses_progress: "" })[cmd];
  const run = make(ui, (k) => k, invoke, () => [tab], async () => entries, async (_, op) => marked.push(op), (title, err) => ({ failure: String(err) }));
  await run(["/d"]);
  assert.equal(ui.modal?.kind, "viruses", JSON.stringify(ui.modal));
  assert.deepEqual(marked, ["none", { paths: ["/d/a"] }]);
});

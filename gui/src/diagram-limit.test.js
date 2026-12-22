import { test } from "node:test";
import assert from "node:assert/strict";
import { DIAGRAM_MEASURES, PAGE_MEASURES, WORD_LETTERS, limitMeasures, measured, newDiagrams } from "./diagram-limit.js";

// A text element as Mermaid measures one; counted once, for the life of the module.
const proto = { getComputedTextLength: () => 7 };
limitMeasures(proto);
const measure = (n) => {
  for (let i = 0; i < n; i++) proto.getComputedTextLength();
  return "svg";
};

test("a diagram with a word too long is refused before it is drawn", async () => {
  newDiagrams();
  let drawn = false;
  await assert.rejects(measured(`flowchart LR\n  A[" ${"a".repeat(WORD_LETTERS + 1)} "]`, () => (drawn = true), "Too large"), /^Error: Too large$/);
  assert.equal(drawn, false);
  assert.equal(await measured(`flowchart LR\n  A[" ${"a".repeat(WORD_LETTERS)} "]`, () => "svg", "Too large"), "svg");
});

test("a diagram that measures too many texts stops at the bound", async () => {
  newDiagrams();
  assert.equal(await measured("x", () => measure(DIAGRAM_MEASURES), "Too large"), "svg");
  let measures = 0;
  const count = () => {
    for (;;) {
      measures++;
      proto.getComputedTextLength();
    }
  };
  await assert.rejects(measured("x", count, "Too large"), /^Error: Too large$/);
  assert.equal(measures, DIAGRAM_MEASURES + 1);
  // Outside a drawing nothing is counted, and another error stays as it was.
  assert.equal(measure(3 * PAGE_MEASURES), "svg");
  await assert.rejects(measured("x", () => Promise.reject(new Error("Parse error")), "Too large"), /Parse error/);
});

test("the diagrams of one page share a bound", async () => {
  newDiagrams();
  const each = DIAGRAM_MEASURES - 1;
  const fit = Math.floor(PAGE_MEASURES / each);
  for (let i = 0; i < fit; i++) assert.equal(await measured("x", () => measure(each), "Too large"), "svg");
  await assert.rejects(measured("x", () => measure(each), "Too large"), /Too large/);
  newDiagrams();
  assert.equal(await measured("x", () => measure(each), "Too large"), "svg");
});

test("Mermaid still fits its labels by measuring them with getComputedTextLength", async () => {
  const { readdirSync, readFileSync } = await import("node:fs");
  const dir = new URL("./chunks/mermaid.core/", import.meta.resolve("mermaid"));
  const code = readdirSync(dir).filter((f) => f.endsWith(".mjs")).map((f) => readFileSync(new URL(f, dir), "utf8")).join("\n");
  assert.match(code, /function computeWidthOfText\([^]*?getComputedTextLength\(\)[^]*?\n}/);
  assert.match(code, /function splitWordToFitWidthRecursion\(checkFit,/);
});

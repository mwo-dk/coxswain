import { test } from "node:test";
import assert from "node:assert/strict";
import { DIAGRAM_MEASURES, PAGE_MEASURES, SOURCE_LETTERS, WORD_LETTERS, limitMeasures, measured, newDiagrams } from "./diagram-limit.js";

// A text and a shape as Mermaid measures them; counted once, for the life of the module.
const proto = { getComputedTextLength: () => 7 };
const shape = { getBBox: () => ({ width: 7 }) };
limitMeasures(proto, shape);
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
  // Mermaid's Markdown labels split on a space alone: a no-break space, a figure space or a tab
  // leaves one word.
  for (const space of ["\u00a0", "\u2007", "\t", "\u3000"]) {
    const word = Array(WORD_LETTERS / 2 + 1).fill("a").join(space);
    await assert.rejects(measured(`flowchart LR\n  A["\`${word}\`"]`, () => "svg", "Too large"), /Too large/, JSON.stringify(space));
  }
});

test("a diagram longer than Mermaid allows is refused before it is drawn", async () => {
  const words = (n) => "flowchart LR\n" + "a ".repeat(n);
  assert.equal(await measured(words(SOURCE_LETTERS / 2 - 7), () => "svg", "Too large"), "svg");
  await assert.rejects(measured(words(SOURCE_LETTERS / 2), () => "svg", "Too large"), /Too large/);
});

test("the shapes Mermaid measures count with its texts", async () => {
  newDiagrams();
  const both = () => {
    for (let i = 0; i < DIAGRAM_MEASURES / 2; i++) proto.getComputedTextLength(), shape.getBBox();
    return shape.getBBox().width;
  };
  await assert.rejects(measured("x", both, "Too large"), /Too large/);
  newDiagrams();
  assert.equal(await measured("x", () => (measure(DIAGRAM_MEASURES - 1), shape.getBBox().width), "Too large"), 7);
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

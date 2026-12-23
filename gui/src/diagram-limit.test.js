import { test } from "node:test";
import assert from "node:assert/strict";
import { DIAGRAM_LETTER_MEASURES, DIAGRAM_MEASURES, PAGE_MEASURES, SOURCE_LETTERS, limitMeasures, measured, newDiagrams } from "./diagram-limit.js";

// A text, a shape and a segmenter as Mermaid uses them; counted once, for the life of the module.
const text = { getComputedTextLength: () => 7, textContent: "" };
const shape = { getBBox: () => ({ width: 7 }) };
const segmenter = { segment: (s) => [...s] };
limitMeasures(text, shape, segmenter);
const measure = (n) => {
  for (let i = 0; i < n; i++) text.getComputedTextLength();
  return "svg";
};
const turn = () => new Promise((done) => setTimeout(done, 0));

test("a diagram without spaces in its syntax, or with a long address, is drawn", async () => {
  newDiagrams();
  const chain = "flowchart LR\n  " + Array.from({ length: 1200 }, (_, i) => `A${i}-->A${i + 1}`).join(";");
  assert.equal(await measured(chain, () => measure(1201), "Too large"), "svg");
  const click = `flowchart LR\n  A --> B\n  click A "https://example.org/?q=${"x".repeat(5000)}"\n  note "data:image/png;base64,${"QUJD".repeat(2000)}"`;
  assert.equal(await measured(click, () => measure(3), "Too large"), "svg");
});

test("a diagram longer than Mermaid allows is refused before it is drawn", async () => {
  const words = (n) => "flowchart LR\n" + "a ".repeat(n);
  assert.equal(await measured(words(SOURCE_LETTERS / 2 - 7), () => "svg", "Too large"), "svg");
  let drawn = false;
  await assert.rejects(measured(words(SOURCE_LETTERS / 2), () => (drawn = true), "Too large"), /^Error: Too large$/);
  assert.equal(drawn, false);
});

test("a diagram that measures too much stops at the bound, texts and shapes together", async () => {
  newDiagrams();
  assert.equal(await measured("x", () => measure(DIAGRAM_MEASURES), "Too large"), "svg");
  let measures = 0;
  const forever = () => {
    for (;;) {
      measures++;
      if (measures % 2) text.getComputedTextLength();
      else shape.getBBox();
    }
  };
  await assert.rejects(measured("x", forever, "Too large"), /^Error: Too large$/);
  assert.equal(measures, DIAGRAM_MEASURES + 1);
  // Outside a drawing nothing is counted, and another error stays as it was.
  assert.equal(measure(3 * PAGE_MEASURES), "svg");
  await assert.rejects(measured("x", () => Promise.reject(new Error("Parse error")), "Too large"), /Parse error/);
});

test("words split letter by letter stop at the bound, however wide their box", async () => {
  newDiagrams();
  // As Mermaid splits a word too wide for its line: what is left of it into letters, then a
  // measure of each longer start of it, a line at a time, one past what fits.
  let done = 0;
  const split = (word, line) => {
    for (let at = 0; at < word.length; at += line) {
      segmenter.segment(word.slice(at));
      for (let k = 1; k <= Math.min(line + 1, word.length - at); k++) {
        text.textContent = word.slice(at, at + k);
        text.getComputedTextLength();
        done++;
      }
    }
    return "svg";
  };
  const tried = async (words, line) => {
    newDiagrams();
    done = 0;
    const got = await measured("x", () => words.forEach((w) => split(w, line)) ?? "svg", "Too large").catch((e) => e.message);
    return [got, done];
  };
  // A word of 2,500 letters in a box of the usual width, and 70 addresses of 200, draw.
  assert.equal((await tried(["a".repeat(2500)], 25))[0], "svg");
  assert.equal((await tried(Array(70).fill("a".repeat(200)), 25))[0], "svg");
  // One of 49,000 letters stops after a few hundred of its letters; so does one of 10,000 in a
  // box 5,000 letters wide (an `init` directive's `wrappingWidth`), whose lines bound nothing.
  for (const [n, line] of [[49_000, 25], [10_000, 5000]]) {
    const [got, measures] = await tried(["a".repeat(n)], line);
    assert.equal(got, "Too large");
    assert.ok(measures < 1000, `${n} in ${line}: ${measures}`);
  }
  // Words a little too wide for their box: one measure for each of their letters, to the bound.
  assert.deepEqual(await tried(Array(1600).fill("a".repeat(30)), 25), ["Too large", DIAGRAM_LETTER_MEASURES]);
});

test("a bound Mermaid catches still shows as too large", async () => {
  newDiagrams();
  const drawsOn = () => {
    try {
      measure(DIAGRAM_MEASURES + 1);
    } catch {
      // A broken layout, drawn anyway.
    }
    return "svg";
  };
  await assert.rejects(measured("x", drawsOn, "Too large"), /^Error: Too large$/);
  assert.equal(await measured("x", () => measure(1), "Too large"), "svg");
});

test("diagrams drawn at once are counted each on its own", async () => {
  newDiagrams();
  const order = [];
  // The first measures nearly all it may, a little at a time; the second, asked for meanwhile,
  // waits and then gets its own count.
  const slow = async () => {
    for (let i = 0; i < 4; i++) {
      measure(Math.floor((DIAGRAM_MEASURES - 1) / 4));
      await turn();
    }
    order.push("slow");
    return "slow";
  };
  const quick = async () => {
    order.push("quick");
    return measure(DIAGRAM_MEASURES - 1);
  };
  const [a, b] = await Promise.all([measured("x", slow, "Too large"), measured("y", quick, "Too large")]);
  assert.deepEqual([a, b, order], ["slow", "svg", ["slow", "quick"]]);
  // One that fails does not hold up the next.
  const [c, d] = await Promise.allSettled([measured("x", () => measure(DIAGRAM_MEASURES + 1), "Too large"), measured("y", () => measure(1), "Too large")]);
  assert.deepEqual([c.status, d.value], ["rejected", "svg"]);
});

test("a drawing that never ends is given up on, and the next one draws", async () => {
  newDiagrams();
  const never = measured("x", () => new Promise(() => {}), "Too large", "Too long", 20);
  const next = measured("y", () => measure(1), "Too large", "Too long", 20);
  await assert.rejects(never, /^Error: Too long$/);
  assert.equal(await next, "svg");
});

test("diagrams asked for by one page count with it, not with the next", async () => {
  newDiagrams();
  const each = DIAGRAM_MEASURES - 1;
  const fit = Math.floor(PAGE_MEASURES / each);
  // All asked for at once, then the next page: its diagram waits for them but counts alone.
  const before = Array.from({ length: fit }, () => measured("x", () => measure(each), "Too large"));
  newDiagrams();
  const after = measured("y", () => measure(each), "Too large");
  assert.deepEqual(await Promise.all([...before, after]), Array(fit + 1).fill("svg"));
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

test("Mermaid still measures its labels as counted here", async () => {
  const { readdirSync, readFileSync } = await import("node:fs");
  const dir = new URL("./chunks/mermaid.core/", import.meta.resolve("mermaid"));
  const code = readdirSync(dir).filter((f) => f.endsWith(".mjs")).map((f) => readFileSync(new URL(f, dir), "utf8")).join("\n");
  assert.match(code, /function computeWidthOfText\([^]*?getComputedTextLength\(\)[^]*?\n}/);
  assert.match(code, /function splitTextToChars\(text\) {\s*if \(Intl\.Segmenter\) {\s*return \[\.\.\.new Intl\.Segmenter\(\)\.segment\(text\)\]/);
  assert.match(code, /function splitWordToFitWidth\(checkFit, word\) {\s*const characters = splitTextToChars\(word\.content\);/);
});

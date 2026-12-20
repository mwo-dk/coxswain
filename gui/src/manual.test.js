// The full guide's page by section: a translation coming in redraws its section only, and the
// reader stays where they are.
import { test } from "node:test";
import assert from "node:assert/strict";
import { draw, keep, place, sectionOf } from "./manual.js";

test("a word of the translation draws its section, not the page", async () => {
  let drawn = 0;
  const render = async (text) => ((drawn += text.length), `<p>${text}</p>`);
  const page = Array.from({ length: 50 }, (_, i) => `${i} `.padEnd(1000, "x"));
  const english = await draw([], page, render);
  assert.equal(drawn, 50_000);
  drawn = 0;
  let parts = english;
  for (let n = 1; n <= 100; n++) {
    const before = parts;
    parts = await draw(before, page.with(7, "y".repeat(n)), render);
    assert.ok(parts.every((p, i) => i === 7 || p === english[i]));
  }
  assert.equal(drawn, (100 * 101) / 2, "only section 7's own text");
  // English again: one section more.
  assert.deepEqual(await draw(parts, page, render), english);
  assert.equal(drawn, 5050 + 1000);
});

/** An article whose sections have these heights, as the browser lays them out. */
function article(heights) {
  const a = { scrollTop: 0, heights, getBoundingClientRect: () => ({ top: 80 }) };
  const top = (i) => 80 + a.heights.slice(0, i).reduce((x, y) => x + y, 0) - a.scrollTop;
  a.children = heights.map((_, i) => ({ getBoundingClientRect: () => ({ top: top(i), height: a.heights[i] }) }));
  return a;
}

test("the place on the page is kept by section", () => {
  const a = article([100, 200, 300]);
  a.scrollTop = 350;
  const at = place(a);
  assert.deepEqual(at, { i: 2, into: 50 });
  // A section above grows, then one shrinks.
  a.heights = [400, 20, 300];
  keep(a, at);
  assert.equal(a.scrollTop, 470);
  // Its own section begins to be written: at its end, then back where the reader was.
  a.heights = [400, 20, 10];
  keep(a, at);
  assert.equal(a.scrollTop, 429);
  a.heights = [400, 20, 310];
  keep(a, at);
  assert.equal(a.scrollTop, 470);
  a.scrollTop = 0;
  assert.deepEqual(place(a), { i: 0, into: 0 });
  keep(article([]), at);
});

test("a jump that stops a fraction of a pixel short is still at its section", () => {
  const a = article([100.4, 200, 300]);
  a.scrollTop = 100;
  const at = place(a);
  assert.equal(at.i, 1);
  a.heights = [50, 200, 300];
  keep(a, at);
  assert.ok(Math.abs(a.scrollTop - 50) < 1, `${a.scrollTop}`);
});

test("an anchor is found in the English sections, whatever the translation kept", () => {
  const s = [{ anchor: "", text: "id" }, { anchor: "limits", text: '## Limits\n- <a id="cpio"></a>cpio' }, { anchor: "cpio-more", text: "#" }];
  assert.equal(sectionOf(s, "limits"), 1);
  assert.equal(sectionOf(s, "cpio"), 1);
  assert.equal(sectionOf(s, "gone"), -1);
});
